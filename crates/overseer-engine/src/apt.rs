//! Parsers for `apt-get --simulate`, `dpkg-query` and `apt-mark` output (port of `apt.py`).

use crate::host::Host;
use crate::pyutil::splitlines;
use regex::Regex;
use serde_json::{Value, json};
use std::sync::LazyLock;

// Inst base-files [13ubuntu10] (13ubuntu10.1 Ubuntu:24.04/noble-updates [amd64])
// Inst newpkg (1.0 Ubuntu:24.04/noble [amd64])
// Remv linux-image-6.8.0-31 [6.8.0-31.31]
static ACTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(Inst|Remv|Purg|Conf)\s+(\S+)(?:\s+\[([^\]]*)\])?(?:\s+\((\S+))?").unwrap());

// Bootloader residuals are never purged automatically (matches update-clean 2.x).
static BOOT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(grub|grub-.*|grub2.*|shim|shim-.*|systemd-boot.*|lilo|elilo)$").unwrap());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AptAction {
    /// Inst, Remv, Purg or Conf.
    pub kind: String,
    pub package: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

impl AptAction {
    pub fn to_json(&self) -> Value {
        json!({"kind": self.kind, "package": self.package, "old": self.old, "new": self.new})
    }
}

pub fn parse_simulation(text: &str) -> Vec<AptAction> {
    splitlines(text)
        .into_iter()
        .filter_map(|line| {
            let m = ACTION_RE.captures(line)?;
            Some(AptAction {
                kind: m[1].to_string(),
                package: m[2].to_string(),
                old: m.get(3).map(|g| g.as_str().to_string()),
                new: m.get(4).map(|g| g.as_str().to_string()),
            })
        })
        .collect()
}

/// True when the plan installs, removes or purges something (`Conf` lines alone do not).
pub fn changes_system(actions: &[AptAction]) -> bool {
    actions.iter().any(|a| matches!(a.kind.as_str(), "Inst" | "Remv" | "Purg"))
}

/// Parse `dpkg-query -W -f='${db:Status-Abbrev}\t${binary:Package}\n'`.
pub fn parse_dpkg_status(text: &str) -> Vec<(String, String)> {
    splitlines(text)
        .into_iter()
        .filter_map(|line| {
            let (status, package) = line.split_once('\t')?;
            (!package.is_empty()).then(|| (status.trim().to_string(), package.trim().to_string()))
        })
        .collect()
}

pub const DPKG_QUERY_ARGS: [&str; 3] = ["dpkg-query", "-W", r"-f=${db:Status-Abbrev}\t${binary:Package}\n"];

pub fn installed_packages(host: &dyn Host) -> Vec<(String, String)> {
    parse_dpkg_status(&host.run(&DPKG_QUERY_ARGS, &[]).stdout)
}

pub fn residual_config_packages(rows: &[(String, String)]) -> Vec<String> {
    rows.iter().filter(|(s, _)| s == "rc").map(|(_, p)| p.clone()).collect()
}

/// `(eligible, bootloader-protected)`.
pub fn split_boot_protected(packages: &[String]) -> (Vec<String>, Vec<String>) {
    packages.iter().cloned().partition(|p| !BOOT_RE.is_match(p))
}

pub fn held_packages(host: &dyn Host) -> Vec<String> {
    host.run(&["apt-mark", "showhold"], &[]).stdout.split_whitespace().map(String::from).collect()
}

/// Debian version comparison, delegated to dpkg itself (the reference implementation).
pub fn dpkg_compare(host: &dyn Host, left: &str, op: &str, right: &str) -> bool {
    host.run(&["dpkg", "--compare-versions", left, op, right], &[]).code == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixtures captured from the reference's tests/test_parsers.py.
    const SIMULATION: &str = "Reading package lists...\nNOTE: This is only a simulation!\n\
        Inst base-files [13ubuntu10] (13ubuntu10.1 Ubuntu:24.04/noble-updates [amd64])\n\
        Inst brand-new-pkg (1.0 Ubuntu:24.04/noble [amd64])\n\
        Remv linux-image-6.8.0-31-generic [6.8.0-31.31] [linux-image-generic:amd64 ]\n\
        Purg old-thing [2.0]\n\
        Conf base-files (13ubuntu10.1 Ubuntu:24.04/noble-updates [amd64])\n";

    #[test]
    fn simulation_actions() {
        let actions = parse_simulation(SIMULATION);
        assert_eq!(actions.iter().map(|a| a.kind.as_str()).collect::<Vec<_>>(), ["Inst", "Inst", "Remv", "Purg", "Conf"]);
        let (upgrade, fresh, removal) = (&actions[0], &actions[1], &actions[2]);
        assert_eq!(
            (upgrade.package.as_str(), upgrade.old.as_deref(), upgrade.new.as_deref()),
            ("base-files", Some("13ubuntu10"), Some("13ubuntu10.1"))
        );
        assert_eq!((fresh.old.as_deref(), fresh.new.as_deref()), (None, Some("1.0")));
        assert_eq!(
            (removal.package.as_str(), removal.old.as_deref(), removal.new.as_deref()),
            ("linux-image-6.8.0-31-generic", Some("6.8.0-31.31"), None)
        );
        assert_eq!(actions[3].old.as_deref(), Some("2.0"));
        assert_eq!(actions[0].to_json(), json!({"kind": "Inst", "package": "base-files", "old": "13ubuntu10", "new": "13ubuntu10.1"}));
    }

    #[test]
    fn changes_system_ignores_conf_only() {
        assert!(!changes_system(&parse_simulation("Conf pkg (1 repo [amd64])\n")));
        assert!(changes_system(&parse_simulation(SIMULATION)));
        assert!(!changes_system(&[]));
    }

    #[test]
    fn dpkg_status_and_rc() {
        let rows = parse_dpkg_status("ii \tbash\nrc \told-pkg\nrc \tgrub-pc\nhi \theld\n");
        assert_eq!(rows[0], ("ii".to_string(), "bash".to_string()));
        assert_eq!(residual_config_packages(&rows), ["old-pkg", "grub-pc"]);
        assert!(parse_dpkg_status("no tab here\n\tnameless-status\nii \t\n").len() == 1, "a row needs a package");
    }

    #[test]
    fn bootloader_residuals_are_protected() {
        let all: Vec<String> =
            ["old-pkg", "grub-pc", "grub2-common", "shim-signed", "systemd-boot-efi", "lilo", "grubby"].map(String::from).into();
        let (eligible, protected) = split_boot_protected(&all);
        assert_eq!(eligible, ["old-pkg", "grubby"]);
        assert_eq!(protected, ["grub-pc", "grub2-common", "shim-signed", "systemd-boot-efi", "lilo"]);
    }

    #[test]
    fn hostile_or_odd_lines_never_panic_and_are_ignored() {
        assert!(parse_simulation("Inst\nInst \nInstall foo\n  Inst foo\n").is_empty());
        let a = parse_simulation("Inst foo [1] (2 x\n");
        assert_eq!((a[0].old.as_deref(), a[0].new.as_deref()), (Some("1"), Some("2")));
    }
}

//! Per-host rules about when a restart is acceptable: which running programs count as work in progress,
//! how much CPU use counts as busy, whether running VMs or logged-in people count, and whether a busy host
//! blocks a reboot or only warns. Stored in `~/.config/overseer/rules.yaml`, one entry per host. A host with
//! no entry uses the defaults the window shows. The rules only decide what the window warns about or blocks;
//! the daemon and the update engine have their own checks.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const MAX_WATCH: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnBusy {
    /// Show what is running and make the person acknowledge it.
    Warn,
    /// Refuse to start a reboot or a restart while something is running.
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    /// Program names (as `ps` shows them) that mean work is in progress. A trailing `*` matches a prefix.
    pub watch: Vec<String>,
    /// A program using at least this much CPU (100 = one core) counts as busy. 0 turns this off.
    pub cpu_percent: u32,
    /// Running virtual machines count as busy.
    pub vms: bool,
    /// People logged in at a terminal count as busy.
    pub sessions: bool,
    pub on_busy: OnBusy,
}

fn valid_pattern(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 40
        && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '/' | ':' | '*'))
        && !p[..p.len() - 1].contains('*')
}

impl Rules {
    pub fn validate(&self) -> Result<(), String> {
        if self.watch.len() > MAX_WATCH {
            return Err(format!("at most {MAX_WATCH} program names can be watched"));
        }
        if let Some(bad) = self.watch.iter().find(|p| !valid_pattern(p)) {
            return Err(format!("{bad:?} is not a program name (letters, digits and . _ - + / : only; a * is allowed at the end)"));
        }
        if self.cpu_percent > 100_000 {
            return Err("the CPU threshold is too large".into());
        }
        Ok(())
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    hosts: BTreeMap<String, Rules>,
}

fn path() -> std::path::PathBuf {
    crate::registry::config_dir().join("rules.yaml")
}

fn read() -> Result<File, String> {
    match std::fs::read_to_string(path()) {
        Ok(t) => serde_norway::from_str(&t).map_err(|e| format!("rules.yaml could not be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(File::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn write(file: &File) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = crate::registry::config_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let target = path();
    let tmp = target.with_extension("yaml.tmp");
    std::fs::write(&tmp, serde_norway::to_string(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &target).map_err(|e| e.to_string())
}

/// Every host's saved rules. An entry that no longer validates is dropped rather than trusted.
pub fn all() -> Result<BTreeMap<String, Rules>, String> {
    Ok(read()?.hosts.into_iter().filter(|(_, r)| r.validate().is_ok()).collect())
}

pub fn save(host: &str, rules: Rules) -> Result<(), String> {
    rules.validate()?;
    let mut file = read()?;
    file.hosts.insert(host.to_string(), rules);
    write(&file)
}

pub fn reset(host: &str) -> Result<(), String> {
    let mut file = read()?;
    if file.hosts.remove(host).is_some() {
        write(&file)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::with_config;

    fn sample() -> Rules {
        Rules {
            watch: vec!["cargo".into(), "cc1*".into(), "Runner.Worker".into()],
            cpu_percent: 200,
            vms: true,
            sessions: false,
            on_busy: OnBusy::Block,
        }
    }

    #[test]
    fn rules_are_saved_read_back_and_reset() {
        with_config(|dir| {
            assert!(all().unwrap().is_empty());
            save("builder", sample()).unwrap();
            assert_eq!(all().unwrap()["builder"], sample());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(dir.join("rules.yaml")).unwrap().permissions().mode() & 0o777, 0o600);
            }
            reset("builder").unwrap();
            reset("never-saved").unwrap();
            assert!(all().unwrap().is_empty());
        });
    }

    #[test]
    fn bad_rules_are_refused_and_a_hand_edited_bad_entry_is_ignored() {
        let mut r = sample();
        r.watch.push("rm -rf /".into());
        assert!(r.validate().is_err());
        let mut r = sample();
        r.watch = vec!["a*b".into()];
        assert!(r.validate().is_err(), "a * is only allowed at the end");
        let mut r = sample();
        r.watch = (0..=MAX_WATCH).map(|i| format!("p{i}")).collect();
        assert!(r.validate().is_err());
        with_config(|dir| {
            std::fs::write(dir.join("rules.yaml"), "hosts:\n  a:\n    watch: ['ok', 'bad name']\n    cpu_percent: 1\n    vms: true\n    sessions: true\n    on_busy: warn\n  b:\n    watch: ['ok']\n    cpu_percent: 1\n    vms: true\n    sessions: true\n    on_busy: warn\n").unwrap();
            let got = all().unwrap();
            assert!(!got.contains_key("a") && got.contains_key("b"));
        });
    }
}

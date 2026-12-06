//! Is the system healthy? Kernel, DKMS modules, services, GPUs, firmware (port of `health.py`).
//!
//! Everything here is a read-only probe with a parser that is tested against captured output.

use crate::host::Host;
use crate::pyutil::{py_str, splitlines};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::LazyLock;

// ------------------------------------------------------------------------------------------ kernel

pub const KERNEL_QUERY: [&str; 4] = ["dpkg-query", "-W", r"-f=${Package}\t${db:Status-Abbrev}\n", "linux-image-[0-9]*"];

static KERNEL_PKG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^linux-image-(?:unsigned-)?(\d[\w.+~-]*)$").unwrap());
static KERNEL_VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d+)\.(\d+)(?:\.(\d+))?-(\d+)").unwrap());
static KERNEL_FLAVOUR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\d.]+-\d+-(.+)$").unwrap());

/// Sortable form of `7.0.0-44-generic`; an unparsable release sorts first.
pub fn kernel_key(release: &str) -> Vec<u128> {
    let Some(m) = KERNEL_VERSION.captures(release) else { return vec![0] };
    (1..=4).map(|i| m.get(i).map_or(0, |g| g.as_str().parse().unwrap_or(u128::MAX))).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelState {
    pub running: String,
    /// Newest installed kernel image of the running flavour.
    pub newest: Option<String>,
    pub installed: Vec<String>,
}

impl KernelState {
    pub fn reboot_needed(&self) -> bool {
        self.newest.as_deref().is_some_and(|n| !n.is_empty() && kernel_key(n) > kernel_key(&self.running))
    }

    pub fn to_json(&self) -> Value {
        json!({"running": self.running, "newest_installed": self.newest, "reboot_needed": self.reboot_needed()})
    }
}

pub fn parse_installed_kernels(text: &str) -> Vec<String> {
    splitlines(text)
        .into_iter()
        .filter_map(|line| {
            let (package, status) = line.split_once('\t').unwrap_or((line, ""));
            let m = KERNEL_PKG.captures(package.trim())?;
            (status.trim() == "ii").then(|| m[1].to_string())
        })
        .collect()
}

/// The newest installed kernel, preferring the running kernel's flavour (generic, lowlatency...).
pub fn newest_kernel(installed: &[String], running: &str) -> Option<String> {
    let suffix = KERNEL_FLAVOUR.captures(running).map(|m| format!("-{}", &m[1]));
    let same: Vec<&String> = installed.iter().filter(|k| suffix.as_ref().is_some_and(|s| k.ends_with(s.as_str()))).collect();
    let pool: Vec<&String> = if same.is_empty() { installed.iter().collect() } else { same };
    // Python's max() keeps the first of equal keys.
    pool.into_iter()
        .fold(None::<&String>, |best, k| match best {
            Some(b) if kernel_key(k) <= kernel_key(b) => Some(b),
            _ => Some(k),
        })
        .cloned()
}

pub fn kernel_state(host: &dyn Host) -> KernelState {
    let installed = parse_installed_kernels(&host.run(&KERNEL_QUERY, &[]).stdout);
    let running = host.running_kernel();
    KernelState { newest: newest_kernel(&installed, &running), running, installed }
}

// -------------------------------------------------------------------------------------------- DKMS

static DKMS_LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?P<module>[^/,\s]+)[/,]\s*(?P<version>[^,\s]+),\s*(?P<kernel>[^,\s:]+)(?:,\s*(?P<arch>[^:\s]+))?:\s*(?P<state>.*)$")
        .unwrap()
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DkmsEntry {
    pub module: String,
    pub version: String,
    pub kernel: String,
    /// e.g. "installed", "built", "added", "installed (WARNING! ...)".
    pub state: String,
}

impl DkmsEntry {
    pub fn installed(&self) -> bool {
        self.state.starts_with("installed")
    }
}

/// `dkms status` lines in both the old (`nvidia, 535.1, 6.8-generic, x86_64: installed`) and the new
/// (`nvidia/535.1, 6.8-generic, x86_64: installed`) layout.
pub fn parse_dkms_status(text: &str) -> Vec<DkmsEntry> {
    splitlines(text)
        .into_iter()
        .filter_map(|line| {
            let m = DKMS_LINE.captures(line.trim())?;
            Some(DkmsEntry {
                module: m["module"].into(),
                version: m["version"].into(),
                kernel: m["kernel"].into(),
                state: m["state"].trim().into(),
            })
        })
        .collect()
}

/// `(problems, modules checked)`. A module installed for any kernel must also be installed for `kernel`, or the
/// device it drives disappears at the next reboot.
pub fn dkms_problems(entries: &[DkmsEntry], kernel: &str) -> (Vec<String>, Vec<String>) {
    let modules: BTreeSet<&str> = entries.iter().filter(|e| e.installed()).map(|e| e.module.as_str()).collect();
    let mut problems = Vec::new();
    for module in &modules {
        let mine: Vec<&DkmsEntry> = entries.iter().filter(|e| e.module == *module && e.kernel == kernel).collect();
        if mine.iter().any(|e| e.installed()) {
            continue;
        }
        let detail = mine.first().map_or("not built", |e| e.state.as_str());
        problems.push(format!("{module} is not installed for kernel {kernel} ({detail})"));
    }
    (problems, modules.into_iter().map(String::from).collect())
}

pub fn dkms_check(host: &dyn Host, kernel: Option<&str>) -> (Vec<String>, Vec<String>) {
    let Some(kernel) = kernel.filter(|k| !k.is_empty()) else { return (vec![], vec![]) };
    if !host.has_tool("dkms") {
        return (vec![], vec![]);
    }
    let result = host.run(&["dkms", "status"], &[]);
    if result.code != 0 {
        return (vec![], vec![]);
    }
    dkms_problems(&parse_dkms_status(&result.stdout), kernel)
}

// ---------------------------------------------------------------------------------------- services

/// `systemctl is-active` for each unit (it prints one state per line, in order). Units it printed nothing for
/// are "unknown".
pub fn service_states(host: &dyn Host, units: &[String]) -> Vec<(String, String)> {
    if units.is_empty() {
        return vec![];
    }
    let mut args = vec!["systemctl", "is-active"];
    args.extend(units.iter().map(String::as_str));
    let out = host.run(&args, &[]).stdout;
    let mut states = out.split_whitespace();
    units.iter().map(|u| (u.clone(), states.next().unwrap_or("unknown").to_string())).collect()
}

// ------------------------------------------------------------------------------------------- GPUs

const MISMATCH: &str = "version mismatch"; // "Failed to initialize NVML: Driver/library version mismatch"

/// `(GPU count, "")` when `nvidia-smi -L` works, else `(None, its error text)`.
pub fn gpu_state(host: &dyn Host) -> (Option<usize>, String) {
    if !host.has_tool("nvidia-smi") {
        return (None, String::new());
    }
    let r = host.run(&["nvidia-smi", "-L"], &[]);
    if r.code == 0 {
        return (Some(splitlines(&r.stdout).iter().filter(|l| l.starts_with("GPU ")).count()), String::new());
    }
    (None, format!("{}{}", r.stdout, r.stderr).trim().to_string())
}

/// `(problems, reboot reasons)`. A driver userspace newer than the loaded kernel module is not a failure: it is
/// the normal state after a driver upgrade, and a reboot fixes it.
pub fn gpu_findings(before: Option<usize>, after: Option<usize>, error: &str) -> (Vec<String>, Vec<String>) {
    if let Some(after) = after {
        return match before {
            Some(b) if after < b => (vec![format!("GPU count dropped from {b} to {after} after the upgrade")], vec![]),
            _ => (vec![], vec![]),
        };
    }
    if error.is_empty() {
        return (vec![], vec![]); // no nvidia-smi on this host
    }
    if error.to_lowercase().contains(MISMATCH) {
        return (vec![], vec!["NVIDIA driver libraries are newer than the loaded kernel module".to_string()]);
    }
    if before.is_some() {
        let first = splitlines(error).first().copied().unwrap_or("");
        return (vec![format!("nvidia-smi worked before the upgrade and fails now: {first}")], vec![]);
    }
    (vec![], vec![])
}

// ------------------------------------------------------------------------------------- needrestart

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestartReport {
    /// 0 unknown, 1 current, 2 ABI-compatible upgrade pending, 3 upgrade pending.
    pub kernel_status: u32,
    pub kernel_current: String,
    pub kernel_expected: String,
    pub services: Vec<String>,
}

impl RestartReport {
    pub fn kernel_pending(&self) -> bool {
        matches!(self.kernel_status, 2 | 3)
    }
}

pub fn parse_needrestart_batch(text: &str) -> RestartReport {
    let mut report = RestartReport::default();
    for line in splitlines(text) {
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.trim();
        match key {
            "NEEDRESTART-KSTA" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                report.kernel_status = value.parse().unwrap_or(0)
            }
            "NEEDRESTART-KCUR" => report.kernel_current = value.into(),
            "NEEDRESTART-KEXP" => report.kernel_expected = value.into(),
            "NEEDRESTART-SVC" if !value.is_empty() => report.services.push(value.into()),
            _ => {}
        }
    }
    report
}

/// What still runs old code. `-r l` lists and never restarts; it needs root.
pub fn needrestart_report(host: &dyn Host) -> Option<RestartReport> {
    if !host.has_tool("needrestart") || !host.is_root() {
        return None;
    }
    let r = host.run(&["needrestart", "-b", "-r", "l"], &[]);
    (r.code == 0).then(|| parse_needrestart_batch(&r.stdout))
}

// ------------------------------------------------------------------------------------------ firmware

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirmwareUpdate {
    pub device: String,
    pub current: String,
    pub available: String,
}

impl FirmwareUpdate {
    pub fn to_json(&self) -> Value {
        json!({"device": self.device, "current": self.current, "available": self.available})
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FirmwareState {
    /// fwupdmgr is installed.
    pub available: bool,
    pub updates: Vec<FirmwareUpdate>,
    pub error: Option<String>,
}

/// `fwupdmgr` answered with something that is not the document the reference expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirmwareJsonError;

/// `fwupdmgr get-updates --json`: devices that have at least one release. Any shape the reference would trip
/// over is an error here too.
pub fn parse_fwupd_updates(text: &str) -> Result<Vec<FirmwareUpdate>, FirmwareJsonError> {
    let data: Value = serde_json::from_str(text).map_err(|_| FirmwareJsonError)?;
    let obj = data.as_object().ok_or(FirmwareJsonError)?;
    let devices = match obj.get("Devices") {
        None | Some(Value::Null) => return Ok(vec![]),
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => o.keys().map(|k| Value::String(k.clone())).collect(), // iterating a dict yields keys
        Some(Value::Bool(false)) => return Ok(vec![]),
        Some(Value::String(t)) if t.is_empty() => return Ok(vec![]),
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => return Ok(vec![]),
        Some(_) => return Err(FirmwareJsonError),
    };
    let mut updates = Vec::new();
    for device in &devices {
        let device = device.as_object().ok_or(FirmwareJsonError)?;
        let releases = match device.get("Releases") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(a)) => a.clone(),
            Some(_) => return Err(FirmwareJsonError),
        };
        if let Some(first) = releases.first() {
            let first = first.as_object().ok_or(FirmwareJsonError)?;
            let get = |o: &serde_json::Map<String, Value>, k: &str, d: &str| o.get(k).map_or_else(|| d.to_string(), py_str);
            updates.push(FirmwareUpdate {
                device: get(device, "Name", "device"),
                current: get(device, "Version", "?"),
                available: get(first, "Version", "?"),
            });
        }
    }
    Ok(updates)
}

pub fn firmware_state(host: &dyn Host) -> FirmwareState {
    if !host.has_tool("fwupdmgr") {
        return FirmwareState::default();
    }
    let r = host.run(&["fwupdmgr", "get-updates", "--json"], &[]);
    let mut state = FirmwareState { available: true, ..FirmwareState::default() };
    if r.code == 2 {
        return state; // fwupd's "nothing to do": no updatable devices, or no updates
    }
    if r.code != 0 {
        let text = if r.stderr.is_empty() { &r.stdout } else { &r.stderr }.trim();
        state.error = Some(match splitlines(text).first() {
            Some(first) => first.chars().take(120).collect(),
            None => format!("fwupdmgr failed (exit {})", r.code),
        });
        return state;
    }
    match parse_fwupd_updates(&r.stdout) {
        Ok(u) => state.updates = u,
        Err(FirmwareJsonError) => state.error = Some("could not read fwupdmgr's JSON output".into()),
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixtures from the reference's tests/test_unattended_health.py (hosts anonymised there).
    const DKMS_NEW_KERNEL_UNBUILT: &str =
        "nvidia-srv/580.178.04, 7.0.0-43-generic, x86_64: installed\nnvidia-srv/580.178.04, 7.0.0-44-generic, x86_64: built\n";
    const MISMATCH_TEXT: &str = "Failed to initialize NVML: Driver/library version mismatch\n";
    const FWUPD: &str =
        r#"{"Devices":[{"Name":"UEFI dbx","Version":"371","Releases":[{"Version":"459"}]},{"Name":"Fixed device","Version":"1.0"}]}"#;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn kernel_ordering_is_numeric_not_alphabetical() {
        assert!(kernel_key("7.0.0-44-generic") > kernel_key("7.0.0-9-generic"));
        assert!(kernel_key("7.1.0-1-generic") > kernel_key("7.0.0-99-generic"));
        assert_eq!(kernel_key("garbage"), vec![0]);
        assert_eq!(kernel_key("6.8-3-x"), vec![6, 8, 0, 3], "a missing patch level counts as zero");
        assert!(kernel_key("1.0.0-1") > kernel_key("garbage"));
    }

    #[test]
    fn installed_kernels_only_count_fully_installed_images() {
        let text = "linux-image-7.0.0-43-generic \tii \nlinux-image-unsigned-7.0.0-45-generic \tii \nlinux-image-6.8.0-31-generic \trc \nlinux-image-generic \tii \n";
        assert_eq!(parse_installed_kernels(text), ["7.0.0-43-generic", "7.0.0-45-generic"]);
    }

    #[test]
    fn newest_kernel_prefers_the_running_flavour() {
        let installed = s(&["7.0.0-44-generic", "7.0.0-60-lowlatency", "7.0.0-9-generic"]);
        assert_eq!(newest_kernel(&installed, "7.0.0-43-generic").as_deref(), Some("7.0.0-44-generic"));
        assert_eq!(newest_kernel(&installed, "7.0.0-43-lowlatency").as_deref(), Some("7.0.0-60-lowlatency"));
        assert_eq!(newest_kernel(&installed, "weird").as_deref(), Some("7.0.0-60-lowlatency"));
        assert_eq!(newest_kernel(&[], "7.0.0-43-generic"), None);
    }

    #[test]
    fn dkms_status_in_the_new_and_the_old_layout() {
        let text = "nvidia-srv/580.178.04, 7.0.0-44-generic, x86_64: installed\nnvidia, 535.183.01, 6.8.0-45-generic, x86_64: installed\n\
                    virtualbox/7.0.16, 7.0.0-44-generic, x86_64: installed (WARNING! Diff between built and installed module!)\nfoo/1.0: added\n";
        let got: Vec<_> =
            parse_dkms_status(text).into_iter().map(|e| (e.module.clone(), e.version.clone(), e.kernel.clone(), e.installed())).collect();
        assert_eq!(
            got,
            [
                ("nvidia-srv".to_string(), "580.178.04".to_string(), "7.0.0-44-generic".to_string(), true),
                ("nvidia".to_string(), "535.183.01".to_string(), "6.8.0-45-generic".to_string(), true),
                ("virtualbox".to_string(), "7.0.16".to_string(), "7.0.0-44-generic".to_string(), true),
            ]
        );
    }

    #[test]
    fn dkms_flags_a_module_missing_for_the_newest_kernel() {
        let (problems, modules) = dkms_problems(&parse_dkms_status(DKMS_NEW_KERNEL_UNBUILT), "7.0.0-44-generic");
        assert_eq!(modules, ["nvidia-srv"]);
        assert_eq!(problems, ["nvidia-srv is not installed for kernel 7.0.0-44-generic (built)"]);
        let first_line_only = "nvidia-srv/580.178.04, 7.0.0-43-generic, x86_64: installed";
        assert_eq!(
            dkms_problems(&parse_dkms_status(first_line_only), "7.0.0-44-generic").0,
            ["nvidia-srv is not installed for kernel 7.0.0-44-generic (not built)"]
        );
    }

    #[test]
    fn dkms_accepts_a_different_module_version_and_ignores_never_installed_modules() {
        let text = "nvidia-srv/580.100, 7.0.0-43-generic, x86_64: installed\nnvidia-srv/580.178, 7.0.0-44-generic, x86_64: installed\n";
        assert!(dkms_problems(&parse_dkms_status(text), "7.0.0-44-generic").0.is_empty());
        let built_only = parse_dkms_status("old/1.0, 6.8.0-1-generic, x86_64: built");
        assert_eq!(dkms_problems(&built_only, "7.0.0-44-generic"), (vec![], vec![]));
    }

    #[test]
    fn gpu_findings_cases() {
        assert_eq!(gpu_findings(Some(2), Some(2), ""), (vec![], vec![]));
        assert!(gpu_findings(Some(2), Some(1), "").0[0].contains("dropped from 2 to 1"));
        assert_eq!(gpu_findings(None, None, ""), (vec![], vec![]));
        let (problems, reasons) = gpu_findings(Some(2), None, MISMATCH_TEXT);
        assert!(problems.is_empty() && reasons[0].contains("newer than the loaded kernel module"));
        assert!(gpu_findings(Some(2), None, "NVIDIA-SMI has failed").0[0].contains("fails now"));
        assert_eq!(gpu_findings(None, None, "NVIDIA-SMI has failed"), (vec![], vec![]));
        // the verdict only ever uses the "after" half
        assert_eq!(gpu_findings(None, None, MISMATCH_TEXT).1.len(), 1);
    }

    #[test]
    fn needrestart_batch_output() {
        let text = "NEEDRESTART-VER: 3.6\nNEEDRESTART-KCUR: 7.0.0-43-generic\nNEEDRESTART-KEXP: 7.0.0-44-generic\nNEEDRESTART-KSTA: 3\n\
                    NEEDRESTART-SVC: docker.service\nNEEDRESTART-SVC: ssh.service\n";
        let r = parse_needrestart_batch(text);
        assert_eq!((r.kernel_status, r.kernel_expected.as_str()), (3, "7.0.0-44-generic"));
        assert_eq!(r.services, ["docker.service", "ssh.service"]);
        assert!(r.kernel_pending());
        assert!(!parse_needrestart_batch("NEEDRESTART-KSTA: 1\n").kernel_pending());
        assert!(parse_needrestart_batch("NEEDRESTART-SVC:\nNEEDRESTART-KSTA: x\n").services.is_empty());
    }

    #[test]
    fn fwupd_updates_only_list_devices_with_a_release() {
        let u = parse_fwupd_updates(FWUPD).unwrap();
        assert_eq!(u, [FirmwareUpdate { device: "UEFI dbx".into(), current: "371".into(), available: "459".into() }]);
        assert_eq!(parse_fwupd_updates("{}").unwrap(), vec![]);
        // captured on a real host with no updatable devices
        assert_eq!(parse_fwupd_updates("{\n  \"Devices\": [\n  ]\n}\n").unwrap(), vec![]);
        assert!(parse_fwupd_updates("not json").is_err() && parse_fwupd_updates("[]").is_err());
        let odd = parse_fwupd_updates(r#"{"Devices":[{"Name":5,"Releases":[{}]}]}"#).unwrap();
        assert_eq!((odd[0].device.as_str(), odd[0].current.as_str(), odd[0].available.as_str()), ("5", "?", "?"));
    }
}

//! Test doubles for the engine, shared with the crates that drive it in their own tests (feature `testing`).
//!
//! [`ScriptedHost`] answers captures from a script and records every call. An unscripted command panics, so a
//! code path cannot quietly run something nobody expected (the same rule as the reference's `FakeRunner`).
//! [`FixtureHost`] is a scripted host whose answers come from a small `fake.conf` file that a test rewrites
//! between calls; the executor, daemon and CLI tests use it in place of the old stand-in `update-clean` script.

use crate::host::{ApplyHost, Control, Host, Output};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// The command line [`crate::settings::package_states`] runs for these package names.
pub fn package_query(names: &str) -> String {
    format!("dpkg-query -W {} {names}", crate::settings::PACKAGE_STATE_FORMAT)
}

pub const DPKG_QUERY: &str = r"dpkg-query -W -f=${db:Status-Abbrev}\t${binary:Package}\n";
pub const KERNEL_QUERY: &str = r"dpkg-query -W -f=${Package}\t${db:Status-Abbrev}\n linux-image-[0-9]*";

/// One mutating command: `program arg arg`, and the extra environment it was given.
type ExecRecord = (String, Vec<(String, String)>);

#[derive(Debug)]
pub struct ScriptedHost {
    replies: Mutex<HashMap<String, Vec<Output>>>,
    calls: Mutex<Vec<String>>,
    /// What each mutating command prints and returns (default: nothing, 0). A queue, like `replies`.
    exec_replies: Mutex<HashMap<String, Vec<(i32, String)>>>,
    /// Every mutating command, in order: `program arg arg`, with the extra environment it was given.
    execs: Mutex<Vec<ExecRecord>>,
    /// Every capture and mutation in the order they happened (`capture ...` / `mutate ...`).
    events: Mutex<Vec<String>>,
    slept: Mutex<Vec<f64>>,
    inhibited: Mutex<u32>,
    tools: HashSet<String>,
    root: bool,
    kernel: String,
    hostname: String,
    files: HashMap<String, String>,
    mtimes: HashMap<String, SystemTime>,
    now: SystemTime,
}

impl Default for ScriptedHost {
    fn default() -> Self {
        Self::healthy()
    }
}

impl ScriptedHost {
    /// No answers at all: every command is unscripted until the test adds it (conformance scenarios script everything).
    pub fn empty() -> Self {
        let mut h = Self::healthy();
        h.replies = Mutex::default();
        h
    }

    /// A machine with nothing pending: empty simulations, no packages, no kernels, no optional tools, not root.
    pub fn healthy() -> Self {
        let mut h = Self {
            replies: Mutex::default(),
            calls: Mutex::default(),
            exec_replies: Mutex::default(),
            execs: Mutex::default(),
            events: Mutex::default(),
            slept: Mutex::default(),
            inhibited: Mutex::default(),
            tools: HashSet::new(),
            root: false,
            kernel: "7.0.0-43-generic".into(),
            hostname: "testhost".into(),
            files: HashMap::new(),
            mtimes: HashMap::new(),
            now: SystemTime::UNIX_EPOCH + Duration::from_secs(1_796_203_800), // 2026-12-02T09:30:00Z
        };
        for cmd in [
            "apt-get --simulate --fix-broken install",
            "apt-get --simulate full-upgrade",
            "apt-get --simulate upgrade --with-new-pkgs",
            "apt-get --simulate autoremove --purge",
            DPKG_QUERY,
            "apt-mark showhold",
            KERNEL_QUERY,
        ] {
            h = h.on(cmd, Output::ok(""));
        }
        h
    }

    /// Answer `command` (program and arguments joined by single spaces).
    pub fn on(self, command: &str, out: Output) -> Self {
        self.replies.lock().unwrap().insert(command.to_string(), vec![out]);
        self
    }
    pub fn stdout(self, command: &str, text: &str) -> Self {
        self.on(command, Output::ok(text))
    }
    /// Answer `command` with these replies in turn; the last one repeats.
    pub fn on_sequence(self, command: &str, outs: Vec<Output>) -> Self {
        self.replies.lock().unwrap().insert(command.to_string(), outs);
        self
    }
    /// What a mutating command prints and the code it returns, in turn; the last one repeats.
    pub fn exec_on(self, command: &str, replies: Vec<(i32, &str)>) -> Self {
        self.exec_replies.lock().unwrap().insert(command.to_string(), replies.into_iter().map(|(c, t)| (c, t.to_string())).collect());
        self
    }
    pub fn tool(mut self, name: &str) -> Self {
        self.tools.insert(name.to_string());
        self
    }
    /// An installed snapd with nothing to refresh and no old revisions.
    pub fn snap(self) -> Self {
        self.tool("snap")
            .stdout("snap list", "Name Version Rev Tracking Publisher Notes\n")
            .on("snap refresh --list", Output { code: 0, stdout: String::new(), stderr: "All snaps up to date.\n".into() })
            .stdout("snap list --all", "Name Version Rev Tracking Publisher Notes\n")
    }
    pub fn root(mut self, root: bool) -> Self {
        self.root = root;
        self
    }
    pub fn kernel(mut self, running: &str) -> Self {
        self.kernel = running.into();
        self
    }
    pub fn hostname(mut self, name: &str) -> Self {
        self.hostname = name.into();
        self
    }
    pub fn file(mut self, path: &str, content: &str) -> Self {
        self.files.insert(path.into(), content.into());
        self
    }
    pub fn modified_hours_ago(mut self, path: &str, hours: f64) -> Self {
        self.mtimes.insert(path.into(), self.now - Duration::from_secs_f64(hours * 3600.0));
        self
    }
    /// Every command run so far, in order, as `program arg arg`.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
    /// Every mutating command so far, in order.
    pub fn mutations(&self) -> Vec<String> {
        self.execs.lock().unwrap().iter().map(|(c, _)| c.clone()).collect()
    }
    /// The extra environment each mutating command was given, by command (the last time it ran).
    pub fn mutation_env(&self) -> std::collections::BTreeMap<String, Vec<(String, String)>> {
        self.execs.lock().unwrap().iter().cloned().collect()
    }
    /// Captures and mutations interleaved, as `capture <cmd>` and `mutate <cmd>`.
    pub fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }
    /// The waits the run asked for, in seconds.
    pub fn slept(&self) -> Vec<f64> {
        self.slept.lock().unwrap().clone()
    }
    /// How many times the run asked to block shutdown and sleep.
    pub fn inhibitions(&self) -> u32 {
        *self.inhibited.lock().unwrap()
    }
}

impl ApplyHost for ScriptedHost {
    fn exec(&self, args: &[&str], env: &[(&str, &str)], _ctl: &dyn Control, sink: &mut dyn FnMut(&str)) -> i32 {
        let key = args.join(" ");
        self.execs.lock().unwrap().push((key.clone(), env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
        self.events.lock().unwrap().push(format!("mutate {key}"));
        let (code, text) = {
            let mut replies = self.exec_replies.lock().unwrap();
            match replies.get_mut(&key) {
                Some(queue) if queue.len() > 1 => queue.remove(0),
                Some(queue) => queue[0].clone(),
                None => (0, String::new()),
            }
        };
        for line in text.lines() {
            sink(line);
        }
        code
    }
    fn sleep(&self, duration: Duration, _ctl: &dyn Control) {
        self.slept.lock().unwrap().push(duration.as_secs_f64());
    }
    fn inhibit(&self, _why: &str) -> Option<Box<dyn Send>> {
        *self.inhibited.lock().unwrap() += 1;
        Some(Box::new(()))
    }
}

impl Host for ScriptedHost {
    fn run(&self, args: &[&str], _env: &[(&str, &str)]) -> Output {
        let key = args.join(" ");
        self.calls.lock().unwrap().push(key.clone());
        self.events.lock().unwrap().push(format!("capture {key}"));
        if args.len() == 5 && args[..2] == ["dpkg", "--compare-versions"] {
            let ord = debian_compare(args[2], args[4]);
            let holds = match args[3] {
                "lt" => ord == Ordering::Less,
                "le" => ord != Ordering::Greater,
                "eq" => ord == Ordering::Equal,
                "ge" => ord != Ordering::Less,
                "gt" => ord == Ordering::Greater,
                "ne" => ord != Ordering::Equal,
                other => panic!("unknown dpkg operator {other}"),
            };
            return Output { code: i32::from(!holds), ..Output::default() };
        }
        let mut replies = self.replies.lock().unwrap();
        let queue = replies.get_mut(&key).unwrap_or_else(|| panic!("unscripted command: {key}"));
        if queue.len() > 1 { queue.remove(0) } else { queue[0].clone() }
    }
    fn has_tool(&self, name: &str) -> bool {
        self.tools.contains(name)
    }
    fn is_root(&self) -> bool {
        self.root
    }
    fn running_kernel(&self) -> String {
        self.kernel.clone()
    }
    fn hostname(&self) -> String {
        self.hostname.clone()
    }
    fn read_file(&self, path: &str) -> std::io::Result<String> {
        self.files.get(path).cloned().ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }
    fn exists(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }
    fn modified(&self, path: &str) -> std::io::Result<SystemTime> {
        self.mtimes.get(path).copied().ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }
    fn now(&self) -> SystemTime {
        self.now
    }
}

// ---- Debian version ordering (dpkg's algorithm), so tests need no dpkg binary ---------------------------------

fn order(c: Option<u8>) -> i32 {
    match c {
        None => 0,
        Some(b'~') => -1,
        Some(c) if c.is_ascii_digit() => 0,
        Some(c) if c.is_ascii_alphabetic() => i32::from(c),
        Some(c) => i32::from(c) + 256,
    }
}

fn verrevcmp(a: &str, b: &str) -> i32 {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let mut first_diff = 0;
        while (i < a.len() && !a[i].is_ascii_digit()) || (j < b.len() && !b[j].is_ascii_digit()) {
            let (ac, bc) = (order(a.get(i).copied()), order(b.get(j).copied()));
            if ac != bc {
                return ac - bc;
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        while a.get(i).is_some_and(u8::is_ascii_digit) && b.get(j).is_some_and(u8::is_ascii_digit) {
            if first_diff == 0 {
                first_diff = i32::from(a[i]) - i32::from(b[j]);
            }
            i += 1;
            j += 1;
        }
        if a.get(i).is_some_and(u8::is_ascii_digit) {
            return 1;
        }
        if b.get(j).is_some_and(u8::is_ascii_digit) {
            return -1;
        }
        if first_diff != 0 {
            return first_diff;
        }
    }
    0
}

fn split_version(v: &str) -> (u64, &str, &str) {
    let (epoch, rest) = match v.split_once(':') {
        Some((e, r)) if e.bytes().all(|b| b.is_ascii_digit()) && !e.is_empty() => (e.parse().unwrap_or(0), r),
        _ => (0, v),
    };
    match rest.rsplit_once('-') {
        Some((u, r)) => (epoch, u, r),
        None => (epoch, rest, ""),
    }
}

pub fn debian_compare(a: &str, b: &str) -> Ordering {
    let ((ea, ua, ra), (eb, ub, rb)) = (split_version(a), split_version(b));
    ea.cmp(&eb).then_with(|| verrevcmp(ua, ub).cmp(&0)).then_with(|| verrevcmp(ra, rb).cmp(&0))
}

// ---- the fixture host --------------------------------------------------------------------------------------

/// A host whose state is a `fake.conf` next to a test's other fakes, re-read on every call. Keys:
/// `ACTION` (`none` default, `services`, `reboot`), `VIOLATIONS=1` (the plan breaks a `limit` rule),
/// `BLOCKERS=1` (a DKMS module is not built for the newest kernel), `THERMAL=critical|safe|controlled|critical-stale` (the fan controller's status), `BAD_POLICY=1` (the policy file has a typo),
/// `POLICY=<line>` (repeatable: one line of the fleet policy file, for example `POLICY=graceful docker`) and
/// `EXTRA_SERVICES=a.service,b.service` (more services that still run old code), `HELD=a,b` (packages already on hold). The plan always has two pending upgrades.
/// An update run on this host (it implements [`ApplyHost`]) runs no real command: it appends `exec <command>` to
/// `calls.log` next to the conf, and the upgrade command prints `STEPS` stage lines (default 3) `DELAY` seconds apart
/// (default 0.05), stops with `got SIGINT` and 130 when the run is interrupted, and otherwise returns `APPLY_EXIT`
/// (default 0).
#[derive(Debug)]
pub struct FixtureHost {
    conf: PathBuf,
}

impl FixtureHost {
    pub fn new(conf: impl Into<PathBuf>) -> Self {
        Self { conf: conf.into() }
    }

    fn setting(&self, key: &str) -> String {
        let text = std::fs::read_to_string(&self.conf).unwrap_or_default();
        text.lines().filter_map(|l| l.strip_prefix(&format!("{key}="))).next_back().unwrap_or("").trim_matches('\'').to_string()
    }

    /// Every value of a repeatable key, in file order.
    fn settings(&self, key: &str) -> Vec<String> {
        let text = std::fs::read_to_string(&self.conf).unwrap_or_default();
        text.lines().filter_map(|l| l.strip_prefix(&format!("{key}="))).map(|v| v.trim_matches('\'').to_string()).collect()
    }

    fn scripted(&self) -> ScriptedHost {
        let violations = self.setting("VIOLATIONS") == "1";
        let mut upgrade = String::from(
            "Inst libtiff6 [1] (2 Ubuntu:26.04/resolute-updates [amd64])\nInst python3-jwt [1] (2 Ubuntu:26.04/resolute-updates [amd64])\n",
        );
        if violations {
            upgrade.push_str("Inst nvidia-driver-590 [580.1] (590.1 Ubuntu:26.04/resolute-updates [amd64])\n");
        }
        let action = self.setting("ACTION");
        let mut host = ScriptedHost::healthy()
            .root(true)
            .kernel("7.0.0-43-generic")
            .stdout("apt-get --simulate full-upgrade", &upgrade)
            .stdout("apt-get --simulate upgrade --with-new-pkgs", &upgrade)
            .file("/etc/os-release", "PRETTY_NAME=\"Ubuntu 26.04 LTS\"\n")
            .modified_hours_ago("/var/lib/apt/periodic/update-success-stamp", 1.0)
            .tool("needrestart")
            .stdout("apt-get --version", "apt 2.7.14 (amd64)\n")
            .stdout(&package_query("libtiff6"), "ii \tlibtiff6\tamd64\t4.5.1+git230720-1ubuntu2\n")
            .stdout(&package_query("curl"), "ii \tcurl\tamd64\t8.5.0-2ubuntu10\n")
            .stdout(&package_query("openssh-server"), "ii \topenssh-server\tamd64\t1:9.6p1-3ubuntu13\n")
            .on(
                &package_query("libtiff6 curl ghost-pkg removed-pkg"),
                Output {
                    code: 1,
                    stdout: "ii \tlibtiff6\tamd64\t4.5.1+git230720-1ubuntu2\nii \tcurl\tamd64\t8.5.0-2ubuntu10\nrc \tremoved-pkg\tamd64\t1.0-1\n"
                        .into(),
                    stderr: "dpkg-query: no packages found matching ghost-pkg\n".into(),
                },
            )
            .stdout("dpkg --audit", "")
            .stdout("df -hT / /boot /boot/efi", "Filesystem Type Size Used Avail Use% Mounted on\n/dev/sda2 ext4 100G 50G 50G 50% /\n");
        let mut policy_lines = self.settings("POLICY");
        if violations {
            policy_lines.push("limit nvidia-driver-* < 581".into());
        }
        if self.setting("BAD_POLICY") == "1" {
            policy_lines = vec!["hold x".into(), "frobnicate".into()];
        }
        if !policy_lines.is_empty() {
            host = host.file("/etc/update-clean/policy.conf", &format!("{}\n", policy_lines.join("\n")));
        }
        let mut services = String::new();
        if action != "none" && !action.is_empty() {
            services = "NEEDRESTART-SVC: smbd.service\nNEEDRESTART-SVC: dbus.service\nNEEDRESTART-SVC: gdm3\n".into();
            for extra in self.setting("EXTRA_SERVICES").split(',').filter(|u| !u.is_empty()) {
                services.push_str(&format!("NEEDRESTART-SVC: {extra}\n"));
            }
        }
        if action == "reboot" {
            host = host.stdout(KERNEL_QUERY, "linux-image-7.0.0-43-generic \tii \nlinux-image-7.0.0-44-generic \tii \n");
        }
        if self.setting("BLOCKERS") == "1" {
            host = host.tool("dkms").stdout(
                "dkms status",
                "nvidia/580.1, 7.0.0-43-generic, x86_64: installed\nnvidia/580.1, 7.0.0-44-generic, x86_64: built\n",
            );
            if action != "reboot" {
                host = host.stdout(KERNEL_QUERY, "linux-image-7.0.0-43-generic \tii \nlinux-image-7.0.0-44-generic \tii \n");
            }
        }
        // `THERMAL=critical` (or `safe`, `controlled`): the fan controller's status file, stamped now. `THERMAL=critical-stale`
        // is a critical status from two hours ago.
        let thermal = self.setting("THERMAL");
        if !thermal.is_empty() {
            let (mode, age) = thermal.strip_suffix("-stale").map_or((thermal.as_str(), 0), |m| (m, 7200));
            let stamp = crate::utc_timestamp(SystemTime::now() - Duration::from_secs(age));
            host = host.file(
                overseer_proto::thermal::STATUS_PATH,
                &format!(r#"{{"timestamp":"{stamp}","mode":"{mode}","tier":"floor45","racadm_supported":true,"metrics":{{"cpu_c":91,"cpus":[{{"name":"CPU1","temp_c":91}}],"inlet_c":41,"fans":[]}}}}"#),
            );
        }
        // `apt-mark showhold`: what `HELD=a,b` says, then the marks the rig's fake `apt-mark` recorded in `calls.log`
        // (`apt-mark hold X`, `apt-mark unhold X`), in order, so a settings change sees the holds it made earlier.
        let mut held: Vec<String> = self.setting("HELD").split(',').filter(|n| !n.is_empty()).map(String::from).collect();
        let calls = self.conf.parent().map(|d| std::fs::read_to_string(d.join("calls.log")).unwrap_or_default()).unwrap_or_default();
        for line in calls.lines() {
            match line.split_whitespace().collect::<Vec<_>>().as_slice() {
                ["apt-mark", "hold", name] if !held.iter().any(|h| h == name) => held.push((*name).to_string()),
                ["apt-mark", "unhold", name] => held.retain(|h| h != name),
                _ => {}
            }
        }
        host = host.stdout("apt-mark showhold", &held.iter().map(|h| format!("{h}\n")).collect::<String>());
        host.stdout("needrestart -b -r l", &format!("NEEDRESTART-KSTA: 1\n{services}"))
    }

    fn log(&self, line: &str) {
        use std::io::Write;
        if let Some(dir) = self.conf.parent()
            && let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("calls.log"))
        {
            let _ = writeln!(f, "{line}");
        }
    }
}

impl ApplyHost for FixtureHost {
    fn exec(&self, args: &[&str], _env: &[(&str, &str)], ctl: &dyn Control, sink: &mut dyn FnMut(&str)) -> i32 {
        let key = args.join(" ");
        self.log(&format!("exec {key}"));
        if !(key.starts_with("apt-get -y") && (key.ends_with("full-upgrade") || key.ends_with("upgrade --with-new-pkgs"))) {
            return 0;
        }
        let steps: u32 = self.setting("STEPS").parse().unwrap_or(3);
        let delay = Duration::from_secs_f64(self.setting("DELAY").parse().unwrap_or(0.05));
        for i in 1..=steps {
            sink(&format!("stage {i}"));
            let end = std::time::Instant::now() + delay;
            while std::time::Instant::now() < end {
                if ctl.cancelled() {
                    sink("got SIGINT");
                    return 130;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if ctl.cancelled() {
                sink("got SIGINT");
                return 130;
            }
        }
        sink("done");
        self.setting("APPLY_EXIT").parse().unwrap_or(0)
    }
    fn sleep(&self, _duration: Duration, _ctl: &dyn Control) {}
    fn inhibit(&self, _why: &str) -> Option<Box<dyn Send>> {
        Some(Box::new(()))
    }
}

impl Host for FixtureHost {
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        self.scripted().run(args, env)
    }
    fn has_tool(&self, name: &str) -> bool {
        self.scripted().has_tool(name)
    }
    fn is_root(&self) -> bool {
        true
    }
    fn running_kernel(&self) -> String {
        "7.0.0-43-generic".into()
    }
    fn hostname(&self) -> String {
        "fixture".into()
    }
    fn read_file(&self, path: &str) -> std::io::Result<String> {
        self.scripted().read_file(path)
    }
    fn exists(&self, path: &str) -> bool {
        self.scripted().exists(path)
    }
    fn modified(&self, path: &str) -> std::io::Result<SystemTime> {
        self.scripted().modified(path)
    }
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debian_ordering_matches_dpkg() {
        let lt = |a: &str, b: &str| debian_compare(a, b) == Ordering::Less;
        assert!(lt("1.0", "2.0") && lt("580.178.04", "590.1") && lt("1.0~rc1", "1.0") && lt("1.0", "1.0+b1"));
        assert!(lt("1.9", "1.10") && lt("2.0", "1:1.0") && lt("1.0-1", "1.0-2") && lt("1.0a", "1.0b"));
        assert_eq!(debian_compare("1.0-0", "1.0"), Ordering::Equal);
        assert_eq!(debian_compare("580.1", "581"), Ordering::Less);
        assert_eq!(debian_compare("590.1", "581"), Ordering::Greater);
    }

    #[test]
    #[should_panic(expected = "unscripted command")]
    fn an_unscripted_command_fails_the_test() {
        ScriptedHost::healthy().run(&["rm", "-rf", "/"], &[]);
    }
}

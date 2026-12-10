//! A host's policy: what counts as busy, and the ordered tasks to run before and after a reboot.
//!
//! The policy is data the daemon follows, edited by the person in the window or by an agent through the
//! command line. Tasks are a closed set of typed actions, never command text: stop VMs gracefully, stop or
//! start containers, wait until the host is idle, or run a hook *by name*. A hook is an executable that a
//! person put in `/etc/overseer/hooks/` on the host; the protocol can name one but can never create one.

use serde::{Deserialize, Serialize};

use crate::ProtoError;

pub const MAX_WATCH: usize = 60;
pub const MAX_TASKS: usize = 20;
pub const MAX_NAMES_PER_TASK: usize = 32;
pub const MAX_TITLE: usize = 80;
pub const MAX_NOTE: usize = 500;
/// At most this many owner protection rules, a pattern's longest length, and a rule's reason.
pub const MAX_PROTECT_RULES: usize = 64;
pub const MAX_PROTECT_PATTERN: usize = 64;
pub const MAX_PROTECT_WHY: usize = 80;

fn err<T>(msg: impl Into<String>) -> Result<T, ProtoError> {
    Err(ProtoError(msg.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnBusy {
    /// Allow a reboot or restart while busy; the person was shown what is running.
    Warn,
    /// Refuse a reboot or service restart while anything counts as busy.
    Block,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BusyRules {
    /// Program names (as `ps` prints them) that mean work is in progress. A trailing `*` matches a prefix.
    pub watch: Vec<String>,
    /// Any program using at least this much CPU (100 = one core) counts as busy. 0 turns the check off.
    pub cpu_percent: u32,
    pub vms: bool,
    pub sessions: bool,
    pub on_busy: OnBusy,
}

/// Names that mean work is in progress, as a starting list. Each host's saved rules replace it.
pub const DEFAULT_WATCH: &[&str] = &[
    "apt",
    "apt-get",
    "aptitude",
    "dpkg",
    "unattended-upgr*",
    "cargo",
    "rustc",
    "cc1",
    "cc1plus",
    "gcc",
    "g++",
    "clang",
    "clang++",
    "ld",
    "ld.lld",
    "make",
    "ninja",
    "cmake",
    "msbuild",
    "xcodebuild",
    "Runner.Worker",
    "bwrap",
    "qemu-img",
    "rsync",
];

impl Default for BusyRules {
    fn default() -> Self {
        Self {
            watch: DEFAULT_WATCH.iter().map(|s| s.to_string()).collect(),
            cpu_percent: 200,
            vms: true,
            sessions: true,
            on_busy: OnBusy::Warn,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnFailure {
    /// A failed task stops the whole reboot (or the rest of the after-reboot tasks).
    Stop,
    /// Note the failure in the job log and carry on.
    Continue,
}

fn default_true() -> bool {
    true
}

fn default_stop() -> OnFailure {
    OnFailure::Stop
}

/// What a task does. Closed: there is no variant that carries a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TaskKind {
    /// Wait until nothing counts as busy under the host's busy rules, up to a limit. Fails if still busy.
    WaitIdle { max_minutes: u32 },
    /// Ask these virtual machines (none named means every running one) to shut down, and wait until they are
    /// off. Never forced: a machine that does not stop in time fails the task.
    ShutdownVms { names: Vec<String>, timeout_minutes: u32 },
    /// `docker stop` these containers (none named means every running one), waiting up to the limit.
    StopContainers { names: Vec<String>, timeout_secs: u32 },
    /// Start these virtual machines (virsh start).
    StartVms { names: Vec<String> },
    /// Start these containers (docker start).
    StartContainers { names: Vec<String> },
    /// Run `/etc/overseer/hooks/<name>` as root, with no arguments and a clean environment.
    RunHook { name: String, timeout_minutes: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub title: String,
    /// Why this task exists: shown to the person, and read by an agent that edits the policy later.
    #[serde(default)]
    pub note: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_stop")]
    pub on_failure: OnFailure,
    pub action: TaskKind,
    /// A label the author gives themselves ("me", "claude"). Informational only.
    #[serde(default)]
    pub source: String,
    /// Set by the executor: the account that last saved this task, and when. Whatever a client sends is replaced.
    #[serde(default)]
    pub added_by: String,
    #[serde(default)]
    pub added_at: u64,
}

/// One protection rule the owner of a host added (`overseer service protect add`, the Rules tab). It can only add
/// protection or raise a level: the merge with the built-in table takes the stronger one, so no rule removes a built-in entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtectRule {
    /// A unit name pattern: letters, digits and `: _ . @ \\ * -`, ending in `.service`, `.timer`, `.socket`, `.path` or `*`.
    /// `net-*` covers the stem (service, socket, timer and path); `net-*.service` only that kind.
    pub pattern: String,
    pub level: crate::services::ProtectionLevel,
    /// The sentence shown to anyone who is refused or warned (at most 80 plain characters).
    #[serde(default)]
    pub why: String,
}

/// What the owner decided about services on this host. Written to the policy only when non-empty, so a policy without rules
/// is byte-for-byte what an older daemon (which refuses unknown keys) reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct ServiceRules {
    #[serde(default)]
    pub protect: Vec<ProtectRule>,
}

impl ServiceRules {
    pub fn is_empty(&self) -> bool {
        self.protect.is_empty()
    }

    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.protect.len() > MAX_PROTECT_RULES {
            return err(format!("at most {MAX_PROTECT_RULES} protection rules"));
        }
        for (i, r) in self.protect.iter().enumerate() {
            valid_protect_pattern(&r.pattern)?;
            if r.why.chars().count() > MAX_PROTECT_WHY || r.why.chars().any(char::is_control) {
                return err(format!("the reason for {:?} must be at most {MAX_PROTECT_WHY} plain characters", r.pattern));
            }
            if self.protect[..i].iter().any(|o| o.pattern.eq_ignore_ascii_case(&r.pattern)) {
                return err(format!("{:?} is listed twice; keep one rule per pattern", r.pattern));
            }
        }
        Ok(())
    }
}

/// A protection pattern: 1 to 64 bytes of `[A-Za-z0-9:_.@\\*-]`, at most one `*` for every 8 characters, ending in a unit
/// kind or `*`. Anything else is "not a unit name pattern".
pub fn valid_protect_pattern(p: &str) -> Result<(), ProtoError> {
    let ok_chars = p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '@' | '\\' | '*' | '-'));
    let ends = p.ends_with('*') || [".service", ".timer", ".socket", ".path"].iter().any(|k| p.ends_with(k));
    let stars = p.matches('*').count();
    if p.is_empty() || p.len() > MAX_PROTECT_PATTERN || !ok_chars || !ends || stars > p.len().div_ceil(8)
        || p.starts_with('-')
        // `*` or `a*` would protect nearly everything: a rule names a unit, or a family of at least three letters
        || p.chars().filter(|c| *c != '*').count() < 3
    {
        return err("that is not a unit name pattern");
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub busy: BusyRules,
    #[serde(default)]
    pub before_reboot: Vec<Task>,
    #[serde(default)]
    pub after_reboot: Vec<Task>,
    /// The owner's own service rules. Absent unless there is something in it.
    #[serde(default, skip_serializing_if = "ServiceRules::is_empty")]
    pub services: ServiceRules,
}

fn plain(s: &str, allow_newline: bool) -> bool {
    s.chars().all(|c| !c.is_control() || (allow_newline && (c == '\n' || c == '\t')))
}

fn slug(s: &str, max: usize, allow_dot_underscore: bool) -> bool {
    let first = s.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    !s.is_empty()
        && s.len() <= max
        && first
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || (allow_dot_underscore && matches!(c, '.' | '_')))
}

pub fn valid_vm_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn valid_container_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn valid_hook_name(s: &str) -> bool {
    slug(s, 64, true)
}

pub fn valid_watch_pattern(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 40
        && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '/' | ':' | '*'))
        && !p[..p.len() - 1].contains('*')
}

impl BusyRules {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.watch.len() > MAX_WATCH {
            return err(format!("at most {MAX_WATCH} program names can be watched"));
        }
        if let Some(bad) = self.watch.iter().find(|p| !valid_watch_pattern(p)) {
            return err(format!("{bad:?} is not a program name (letters, digits and . _ - + / : only; a * is allowed at the end)"));
        }
        if self.cpu_percent > 100_000 {
            return err("the CPU threshold is too large");
        }
        Ok(())
    }
}

fn names_ok(what: &str, names: &[String], valid: fn(&str) -> bool) -> Result<(), ProtoError> {
    if names.len() > MAX_NAMES_PER_TASK {
        return err(format!("too many {what} in one task"));
    }
    if let Some(bad) = names.iter().find(|n| !valid(n)) {
        return err(format!("{bad:?} is not a valid {what} name"));
    }
    Ok(())
}

fn range(label: &str, v: u32, lo: u32, hi: u32) -> Result<(), ProtoError> {
    if (lo..=hi).contains(&v) { Ok(()) } else { err(format!("{label} must be between {lo} and {hi}")) }
}

impl TaskKind {
    pub fn validate(&self) -> Result<(), ProtoError> {
        match self {
            TaskKind::WaitIdle { max_minutes } => range("the wait", *max_minutes, 1, 240),
            TaskKind::ShutdownVms { names, timeout_minutes } => {
                names_ok("virtual machine", names, valid_vm_name)?;
                range("the shutdown time limit", *timeout_minutes, 1, 60)
            }
            TaskKind::StopContainers { names, timeout_secs } => {
                names_ok("container", names, valid_container_name)?;
                range("the stop time limit", *timeout_secs, 1, 1800)
            }
            TaskKind::StartVms { names } => names_ok("virtual machine", names, valid_vm_name),
            TaskKind::StartContainers { names } => names_ok("container", names, valid_container_name),
            TaskKind::RunHook { name, timeout_minutes } => {
                if !valid_hook_name(name) {
                    return err(format!("{name:?} is not a valid hook name (lowercase letters, digits and . _ - only)"));
                }
                range("the hook time limit", *timeout_minutes, 1, 120)
            }
        }
    }

    /// Tasks that make sense before a reboot.
    fn before_ok(&self) -> bool {
        matches!(
            self,
            TaskKind::WaitIdle { .. } | TaskKind::ShutdownVms { .. } | TaskKind::StopContainers { .. } | TaskKind::RunHook { .. }
        )
    }

    /// Tasks that make sense after a reboot.
    fn after_ok(&self) -> bool {
        matches!(self, TaskKind::WaitIdle { .. } | TaskKind::StartVms { .. } | TaskKind::StartContainers { .. } | TaskKind::RunHook { .. })
    }

    pub fn label(&self) -> &'static str {
        match self {
            TaskKind::WaitIdle { .. } => "wait for idle",
            TaskKind::ShutdownVms { .. } => "shut down VMs",
            TaskKind::StopContainers { .. } => "stop containers",
            TaskKind::StartVms { .. } => "start VMs",
            TaskKind::StartContainers { .. } => "start containers",
            TaskKind::RunHook { .. } => "run hook",
        }
    }
}

impl Task {
    pub fn validate(&self) -> Result<(), ProtoError> {
        if !slug(&self.id, 40, false) {
            return err(format!("{:?} is not a valid task id (lowercase letters, digits and - only, up to 40)", self.id));
        }
        if self.title.trim().is_empty() || self.title.chars().count() > MAX_TITLE || !plain(&self.title, false) {
            return err(format!("task {}: the title must be 1 to {MAX_TITLE} plain characters", self.id));
        }
        if self.note.chars().count() > MAX_NOTE || !plain(&self.note, true) {
            return err(format!("task {}: the note is too long or has control characters", self.id));
        }
        if self.source.len() > 24 || !self.source.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ' ')) {
            return err(format!("task {}: the source label is not valid", self.id));
        }
        if self.added_by.len() > 32 || !self.added_by.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
            return err(format!("task {}: added_by is not valid", self.id));
        }
        self.action.validate().map_err(|e| ProtoError(format!("task {}: {e}", self.id)))
    }
}

impl Policy {
    pub fn validate(&self) -> Result<(), ProtoError> {
        self.busy.validate()?;
        self.services.validate()?;
        for (list, name, fits) in [
            (&self.before_reboot, "before a reboot", TaskKind::before_ok as fn(&TaskKind) -> bool),
            (&self.after_reboot, "after a reboot", TaskKind::after_ok),
        ] {
            if list.len() > MAX_TASKS {
                return err(format!("at most {MAX_TASKS} tasks {name}"));
            }
            for t in list {
                t.validate()?;
                if !fits(&t.action) {
                    return err(format!("task {}: \"{}\" does not belong {name}", t.id, t.action.label()));
                }
            }
        }
        let mut ids: Vec<&str> = self.before_reboot.iter().chain(&self.after_reboot).map(|t| t.id.as_str()).collect();
        ids.sort_unstable();
        if let Some(w) = ids.windows(2).find(|w| w[0] == w[1]) {
            return err(format!("the task id {:?} is used twice", w[0]));
        }
        Ok(())
    }
}

// ---- what is busy ------------------------------------------------------------------------------------------

/// One reason a restart would interrupt something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusyItem {
    /// `job`, `update`, `build`, `cpu`, `vm`, `session` or `load`.
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub detail: Option<String>,
}

/// What the host looks like right now, gathered by the executor from `ps`, `virsh`, `who` and `/proc`.
#[derive(Debug, Clone, Default)]
pub struct Census {
    pub procs: Vec<(String, u32)>,
    pub cpu: Vec<(String, f32)>,
    pub vms_running: Vec<String>,
    pub sessions: Vec<(String, String)>,
    pub load1: Option<f32>,
    pub cores: Option<u32>,
}

/// Whether `name` is matched by one pattern: exact (ignoring case), or a prefix when the pattern ends in `*`.
pub fn matches_watch(name: &str, patterns: &[String]) -> bool {
    let n = name.to_ascii_lowercase();
    patterns.iter().any(|p| {
        let q = p.to_ascii_lowercase();
        match q.strip_suffix('*') {
            Some(prefix) => n.starts_with(prefix),
            None => n == q,
        }
    })
}

const UPDATE_NAMES: &[&str] = &["apt", "apt-get", "aptitude", "dpkg", "unattended-upgr"];

/// `ps` cuts names at 15 characters, so the helper Ubuntu keeps running all day to delay a shutdown while an
/// update runs (`unattended-upgrade-shutdown`) looks exactly like a real run (`unattended-upgrade`). The helper
/// is idle by design and must never count as work. `args_lines` is `ps -eo args=`: one command line per process.
pub fn drop_idle_helpers(procs: &mut Vec<(String, u32)>, args_lines: &str) {
    let idle = args_lines.lines().filter(|l| l.contains("unattended-upgrade-shutdown")).count() as u32;
    if idle == 0 {
        return;
    }
    if let Some(i) = procs.iter().position(|(n, _)| n == "unattended-upgr") {
        procs[i].1 = procs[i].1.saturating_sub(idle);
        if procs[i].1 == 0 {
            procs.remove(i);
        }
    }
}

fn counted(list: &[&(String, u32)]) -> String {
    list.iter().map(|(n, c)| if *c > 1 { format!("{n} ×{c}") } else { n.clone() }).collect::<Vec<_>>().join(", ")
}

/// What is running that a restart would interrupt. The same reading as the window's own check on hosts
/// without the daemon, so the two never disagree about what "busy" means.
pub fn busy_items(c: &Census, rules: &BusyRules, job: Option<&str>) -> Vec<BusyItem> {
    let item = |kind: &str, text: String, detail: Option<String>| BusyItem { kind: kind.into(), text, detail };
    let mut out = Vec::new();
    if let Some(j) = job {
        out.push(item("job", format!("Overseer is running a job: {j}"), None));
    }
    let watched: Vec<&(String, u32)> = c.procs.iter().filter(|(n, _)| matches_watch(n, &rules.watch)).collect();
    let (updating, building): (Vec<_>, Vec<_>) =
        watched.into_iter().partition(|(n, _)| UPDATE_NAMES.iter().any(|u| n.to_ascii_lowercase().starts_with(u)));
    if !updating.is_empty() {
        out.push(item("update", "Packages are being installed or updated".into(), Some(counted(&updating))));
    }
    if !building.is_empty() {
        out.push(item("build", "Work is in progress".into(), Some(counted(&building))));
    }
    if rules.cpu_percent > 0 {
        let mut seen: Vec<&str> = Vec::new();
        for (name, pcpu) in c.cpu.iter().filter(|(_, p)| *p >= rules.cpu_percent as f32) {
            if seen.contains(&name.as_str()) || seen.len() >= 2 {
                continue;
            }
            seen.push(name);
            let cores = pcpu / 100.0;
            let shown = if cores >= 10.0 { format!("{}", cores.round() as u32) } else { format!("{cores:.1}") };
            let of = c.cores.map(|n| format!(" of {n}")).unwrap_or_default();
            out.push(item("cpu", format!("{name} is working hard"), Some(format!("about {shown} cores' worth of CPU{of}"))));
        }
    }
    if let (Some(load), Some(cores)) = (c.load1, c.cores)
        && cores > 0
        && load / cores as f32 >= 0.8
    {
        out.push(item("load", "The machine is heavily loaded".into(), Some(format!("load {load} on {cores} cores"))));
    }
    if rules.vms && !c.vms_running.is_empty() {
        let n = c.vms_running.len();
        out.push(item(
            "vm",
            format!("{n} virtual machine{} running", if n == 1 { " is" } else { "s are" }),
            Some(c.vms_running.join(", ")),
        ));
    }
    if rules.sessions && !c.sessions.is_empty() {
        let (text, detail) = describe_sessions(&c.sessions);
        out.push(item("session", text, Some(detail)));
    }
    out
}

/// Where a login is, in words: `seat0` and `:0` are the desktop, `ttyN` a text console, `pts/N` a terminal window or SSH.
fn where_is(tty: &str) -> &'static str {
    if tty.starts_with("seat") || tty.starts_with(':') {
        "at the desktop"
    } else if tty.starts_with("tty") {
        "on a text console"
    } else {
        "in a terminal or over SSH"
    }
}

/// People, not sessions: one account signed in at the desktop and on a console is one person. Returns the
/// headline and the detail (`alice: at the desktop, on a text console`).
pub fn describe_sessions(sessions: &[(String, String)]) -> (String, String) {
    let mut people: Vec<(&str, Vec<&'static str>)> = Vec::new();
    for (user, tty) in sessions {
        let place = where_is(tty);
        match people.iter_mut().find(|(u, _)| *u == user.as_str()) {
            Some((_, places)) => {
                if !places.contains(&place) {
                    places.push(place);
                }
            }
            None => people.push((user.as_str(), vec![place])),
        }
    }
    let text = if people.len() == 1 { format!("{} is signed in", people[0].0) } else { format!("{} people are signed in", people.len()) };
    let detail = people.iter().take(4).map(|(u, places)| format!("{u}: {}", places.join(", "))).collect::<Vec<_>>().join("; ");
    (text, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, action: TaskKind) -> Task {
        Task {
            id: id.into(),
            title: format!("Task {id}"),
            note: String::new(),
            enabled: true,
            on_failure: OnFailure::Stop,
            action,
            source: String::new(),
            added_by: String::new(),
            added_at: 0,
        }
    }

    fn policy() -> Policy {
        Policy {
            busy: BusyRules::default(),
            before_reboot: vec![
                task("stop-vms", TaskKind::ShutdownVms { names: vec!["macOS".into(), "win-guest".into()], timeout_minutes: 10 }),
                task("calm", TaskKind::WaitIdle { max_minutes: 30 }),
            ],
            after_reboot: vec![task("start-vms", TaskKind::StartVms { names: vec!["macOS".into()] })],
            services: ServiceRules::default(),
        }
    }

    #[test]
    fn the_default_and_a_sensible_policy_are_valid() {
        BusyRules::default().validate().unwrap();
        policy().validate().unwrap();
        Policy { busy: BusyRules::default(), before_reboot: vec![], after_reboot: vec![], services: ServiceRules::default() }
            .validate()
            .unwrap();
    }

    #[test]
    fn json_without_optional_fields_gets_safe_defaults_and_unknown_fields_are_rejected() {
        let p: Policy = serde_json::from_str(r#"{"busy":{"watch":["cargo"],"cpu_percent":0,"vms":false,"sessions":false,"on_busy":"block"},"before_reboot":[{"id":"a","title":"Wait","action":{"kind":"wait_idle","max_minutes":5}}]}"#).unwrap();
        let t = &p.before_reboot[0];
        assert!(t.enabled && t.on_failure == OnFailure::Stop && t.note.is_empty());
        assert!(p.after_reboot.is_empty());
        p.validate().unwrap();
        assert!(
            serde_json::from_str::<Policy>(
                r#"{"busy":{"watch":[],"cpu_percent":0,"vms":false,"sessions":false,"on_busy":"warn"},"extra":1}"#
            )
            .is_err()
        );
        // there is no way to express a command
        assert!(serde_json::from_str::<TaskKind>(r#"{"kind":"run_command","command":"rm -rf /"}"#).is_err());
        assert!(serde_json::from_str::<TaskKind>(r#"{"kind":"run_hook","name":"x","timeout_minutes":1,"args":["-rf"]}"#).is_err());
    }

    #[test]
    fn names_ids_and_limits_are_checked() {
        let bad = |action| Policy { before_reboot: vec![task("t", action)], ..policy_empty() }.validate().is_err();
        assert!(bad(TaskKind::ShutdownVms { names: vec!["a b".into()], timeout_minutes: 5 }));
        assert!(bad(TaskKind::ShutdownVms { names: vec!["-oops".into()], timeout_minutes: 5 }));
        assert!(bad(TaskKind::ShutdownVms { names: vec![], timeout_minutes: 0 }));
        assert!(bad(TaskKind::ShutdownVms { names: vec![], timeout_minutes: 61 }));
        assert!(bad(TaskKind::StopContainers { names: vec!["x;y".into()], timeout_secs: 10 }));
        assert!(bad(TaskKind::RunHook { name: "../../bin/sh".into(), timeout_minutes: 5 }));
        assert!(bad(TaskKind::RunHook { name: "Upper".into(), timeout_minutes: 5 }));
        assert!(bad(TaskKind::WaitIdle { max_minutes: 241 }));
        assert!(!bad(TaskKind::RunHook { name: "flush-caches.sh".into(), timeout_minutes: 5 }));
        let mut t = task("Bad Id", TaskKind::WaitIdle { max_minutes: 1 });
        assert!(t.validate().is_err());
        t.id = "ok".into();
        t.title = "line\nbreak".into();
        assert!(t.validate().is_err());
        t.title = "fine".into();
        t.note = "x".repeat(MAX_NOTE + 1);
        assert!(t.validate().is_err());
        t.note = "multi\nline notes are fine".into();
        t.validate().unwrap();
        t.source = "me; rm".into();
        assert!(t.validate().is_err());
    }

    fn policy_empty() -> Policy {
        Policy { busy: BusyRules::default(), before_reboot: vec![], after_reboot: vec![], services: ServiceRules::default() }
    }

    #[test]
    fn tasks_must_fit_their_place_and_ids_must_be_unique() {
        let mut p = policy();
        p.before_reboot.push(task("late", TaskKind::StartVms { names: vec![] }));
        assert!(p.validate().unwrap_err().0.contains("does not belong before a reboot"));
        let mut p = policy();
        p.after_reboot.push(task("early", TaskKind::ShutdownVms { names: vec![], timeout_minutes: 5 }));
        assert!(p.validate().is_err());
        let mut p = policy();
        p.after_reboot.push(task("stop-vms", TaskKind::WaitIdle { max_minutes: 1 }));
        assert!(p.validate().unwrap_err().0.contains("used twice"));
        let mut p = policy_empty();
        p.before_reboot = (0..=MAX_TASKS).map(|i| task(&format!("t{i}"), TaskKind::WaitIdle { max_minutes: 1 })).collect();
        assert!(p.validate().is_err());
    }

    #[test]
    fn busy_rules_validate_patterns() {
        let mut r = BusyRules::default();
        r.watch.push("rm -rf /".into());
        assert!(r.validate().is_err());
        let r = BusyRules { watch: vec!["a*b".into()], ..Default::default() };
        assert!(r.validate().is_err());
        let r = BusyRules { cpu_percent: 100_001, ..Default::default() };
        assert!(r.validate().is_err());
    }

    #[test]
    fn one_account_on_two_seats_is_one_person() {
        let two = vec![("alice".to_string(), "seat0".to_string()), ("alice".to_string(), "tty2".to_string())];
        let (t, d) = describe_sessions(&two);
        assert_eq!(t, "alice is signed in");
        assert_eq!(d, "alice: at the desktop, on a text console");
        let mixed =
            vec![("a".to_string(), "pts/0".to_string()), ("b".to_string(), "pts/1".to_string()), ("a".to_string(), "pts/2".to_string())];
        assert_eq!(describe_sessions(&mixed).0, "2 people are signed in");
    }

    #[test]
    fn busy_items_follow_the_rules_like_the_window_does() {
        let c = Census {
            procs: vec![("cargo".into(), 3), ("rustc".into(), 1), ("sshd".into(), 9), ("dpkg".into(), 1)],
            cpu: vec![("java".into(), 1367.0), ("java".into(), 421.0), ("qemu-system-x86".into(), 428.0), ("haproxy".into(), 12.0)],
            vms_running: vec!["macOS".into(), "win-guest".into()],
            sessions: vec![("alice".into(), "pts/0".into())],
            load1: Some(70.2),
            cores: Some(80),
        };
        let items = busy_items(&c, &BusyRules::default(), Some("Update 3 packages"));
        let kinds: Vec<&str> = items.iter().map(|i| i.kind.as_str()).collect();
        assert_eq!(kinds, ["job", "update", "build", "cpu", "cpu", "load", "vm", "session"]);
        assert_eq!(items[2].detail.as_deref(), Some("cargo ×3, rustc"));
        assert_eq!(items[3].detail.as_deref(), Some("about 14 cores' worth of CPU of 80"));
        assert_eq!(items[6].detail.as_deref(), Some("macOS, win-guest"));
        assert_eq!(items[7].text, "alice is signed in");
        assert_eq!(items[7].detail.as_deref(), Some("alice: in a terminal or over SSH"));
        let quiet = BusyRules { watch: vec!["mybuild".into()], cpu_percent: 0, vms: false, sessions: false, on_busy: OnBusy::Block };
        assert!(busy_items(&c, &quiet, None).iter().all(|i| i.kind == "load"), "only the load check is left");
        assert!(busy_items(&Census::default(), &BusyRules::default(), None).is_empty());
        assert!(
            matches_watch("Cargo", &["cargo".into()])
                && !matches_watch("cargo-clippy", &["cargo".into()])
                && matches_watch("cc1plus", &["cc1*".into()])
        );
    }

    #[test]
    fn the_idle_update_helper_is_not_counted_but_a_real_run_is() {
        let helper = "/usr/bin/python3 /usr/share/unattended-upgrades/unattended-upgrade-shutdown --wait-for-signal\n/usr/sbin/sshd -D\n";
        let mut idle = vec![("unattended-upgr".to_string(), 1), ("sshd".to_string(), 1)];
        drop_idle_helpers(&mut idle, helper);
        assert_eq!(idle, vec![("sshd".to_string(), 1)]);
        let mut both = vec![("unattended-upgr".to_string(), 2)];
        drop_idle_helpers(&mut both, &format!("{helper}/usr/bin/python3 /usr/bin/unattended-upgrade\n"));
        assert_eq!(both, vec![("unattended-upgr".to_string(), 1)]);
        let mut none = vec![("unattended-upgr".to_string(), 1)];
        drop_idle_helpers(&mut none, "/usr/bin/python3 /usr/bin/unattended-upgrade\n");
        assert_eq!(none.len(), 1);
    }
}

//! The host's policy as the executor sees it: where it is stored, what counts as busy right now, and the
//! typed tasks that run before and after a reboot. Nothing here runs text a client sent: a task is one of a
//! closed set of kinds, its names were validated by the protocol crate, and a hook is only ever a file that a
//! person put in the hooks directory (checked here for ownership and permissions before anything starts).

use super::{Executor, Failure, fail, internal, lock};
use crate::run::{self, Step};
use overseer_proto::{
    BusyItem, BusyRules, Census, ErrorCode, JobId, OnBusy, OnFailure, Policy, Reply, RunOptions, Task, TaskKind, busy_items,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Ask each VM to shut down (never forced), then wait until libvirt says every one is off.
/// Arguments: virsh, time limit in seconds, poll seconds, then the names (none means every running VM).
const SHUTDOWN_VMS: &str = r#"virsh=$1; limit=$2; poll=$3; shift 3
if [ "$#" -eq 0 ]; then set -- $("$virsh" -c qemu:///system list --state-running --name 2>/dev/null); fi
if [ "$#" -eq 0 ]; then echo "no virtual machine is running"; exit 0; fi
for vm in "$@"; do
  if "$virsh" -c qemu:///system shutdown "$vm" >/dev/null 2>&1; then echo "asked $vm to shut down"; else echo "could not ask $vm to shut down (it may already be off)"; fi
done
end=$(( $(date +%s) + limit ))
while :; do
  left=""
  for vm in "$@"; do
    st=$("$virsh" -c qemu:///system domstate "$vm" 2>/dev/null)
    case "$st" in "shut off"|"") ;; *) left="$left $vm" ;; esac
  done
  if [ -z "$left" ]; then echo "all shut off"; exit 0; fi
  if [ "$(date +%s)" -ge "$end" ]; then echo "still running after the time limit:$left (nothing was forced)"; exit 1; fi
  echo "waiting for:$left"; sleep "$poll"
done
"#;

/// `docker stop` with a time limit. Arguments: docker, seconds, then the names (none means every running one).
const STOP_CONTAINERS: &str = r#"docker=$1; secs=$2; shift 2
if [ "$#" -eq 0 ]; then set -- $("$docker" ps -q 2>/dev/null); fi
if [ "$#" -eq 0 ]; then echo "no container is running"; exit 0; fi
"$docker" stop -t "$secs" -- "$@"
"#;

const START_VMS: &str = r#"virsh=$1; shift
if [ "$#" -eq 0 ]; then echo "nothing to start"; exit 0; fi
rc=0
for vm in "$@"; do "$virsh" -c qemu:///system start "$vm" && echo "started $vm" || rc=1; done
exit $rc
"#;

const START_CONTAINERS: &str = r#"docker=$1; shift
if [ "$#" -eq 0 ]; then echo "nothing to start"; exit 0; fi
rc=0
for c in "$@"; do "$docker" start "$c" >/dev/null && echo "started $c" || rc=1; done
exit $rc
"#;

#[derive(Serialize, Deserialize)]
struct StoredPolicy {
    revision: u64,
    policy: Policy,
}

/// Written just before a reboot starts, read by the executor that comes up after it.
#[derive(Serialize, Deserialize)]
struct Marker {
    boot_id: String,
    created: u64,
    tasks: Vec<Task>,
    /// What was running when the reboot began, for "start what was running" tasks.
    vms: Vec<String>,
    containers: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub(super) struct Snapshot {
    vms: Vec<String>,
    containers: Vec<String>,
}

/// Work the executor does itself instead of through a program.
#[derive(Clone, Debug)]
pub(super) enum Builtin {
    /// The update itself, run by the engine in this process.
    EngineApply(RunOptions),
    WaitIdle {
        limit: Duration,
    },
    Snapshot,
    Arm(Vec<Task>),
    /// The second blocker check of a reboot: after the before-tasks (which can take many minutes) and before anything
    /// is stopped by the fleet policy's `graceful` rule, ask the engine again whether a reboot is still safe.
    BlockerCheck,
    /// The fleet policy's `graceful` rule can be honoured on this machine right now (the tools it needs answer).
    GracefulReady {
        libvirt: bool,
        docker: bool,
    },
    /// Restart services natively (see `ops/restart.rs`).
    Services(Arc<super::restart::ServicesPlan>),
    /// One service action decided by the service manager (see `ops/services.rs`).
    Manager(Arc<super::services::ManagerPlan>),
}

/// One step of a job, with the extras a task needs.
#[derive(Clone, Debug)]
pub(super) struct Planned {
    pub step: Step,
    pub builtin: Option<Builtin>,
    pub timeout: Option<Duration>,
    /// A failure is logged and the job carries on (the task's `on_failure` is `continue`).
    pub soft: bool,
}

impl From<Step> for Planned {
    fn from(step: Step) -> Self {
        Planned { step, builtin: None, timeout: None, soft: false }
    }
}

fn sentence(items: &[BusyItem]) -> String {
    items.iter().map(|i| i.detail.as_ref().map_or_else(|| i.text.clone(), |d| format!("{} ({d})", i.text))).collect::<Vec<_>>().join("; ")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&tmp, path)
}

impl Executor {
    fn policy_path(&self) -> PathBuf {
        self.cfg.state_dir.join("policy.json")
    }

    fn marker_path(&self) -> PathBuf {
        self.cfg.state_dir.join("post-reboot.json")
    }

    fn snapshot_path(&self) -> PathBuf {
        self.cfg.state_dir.join("pre-reboot-snapshot.json")
    }

    /// The saved policy and its revision. No file, or one that no longer validates, means the defaults at revision 0.
    pub(super) fn load_policy(&self) -> (u64, Policy) {
        let read = std::fs::read_to_string(self.policy_path())
            .ok()
            .and_then(|t| serde_json::from_str::<StoredPolicy>(&t).ok())
            .filter(|s| s.policy.validate().is_ok());
        read.map_or((0, Policy::default()), |s| (s.revision, s.policy))
    }

    /// The saved policy, or an error when the file exists and cannot be used (unreadable, not valid JSON, or no longer valid). A
    /// missing file is the defaults. For what must not be guessed (the owner's protection rules).
    pub(super) fn load_policy_strict(&self) -> Result<Policy, String> {
        let text = match std::fs::read_to_string(self.policy_path()) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Policy::default()),
            Err(e) => return Err(format!("the saved policy could not be read ({e})")),
        };
        let stored = serde_json::from_str::<StoredPolicy>(&text).map_err(|e| format!("the saved policy is not valid ({e})"))?;
        stored.policy.validate().map_err(|e| format!("the saved policy is not valid ({e})"))?;
        Ok(stored.policy)
    }

    // ---- what is busy ----------------------------------------------------------------------------

    async fn census(&self) -> Census {
        async fn text(program: &std::path::Path, args: &[&str]) -> String {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            run::capture(program, &args, Duration::from_secs(10)).await.ok().filter(|c| c.code == 0).map(|c| c.stdout).unwrap_or_default()
        }
        let mut counts: Vec<(String, u32)> = Vec::new();
        for name in text(&self.cfg.ps, &["-eo", "comm="]).await.lines().map(str::trim).filter(|l| !l.is_empty()) {
            match counts.iter_mut().find(|(n, _)| n == name) {
                Some((_, c)) => *c += 1,
                None => counts.push((name.to_string(), 1)),
            }
        }
        overseer_proto::policy::drop_idle_helpers(&mut counts, &text(&self.cfg.ps, &["-eo", "args="]).await);
        counts.sort_by_key(|c| std::cmp::Reverse(c.1));
        let cpu = text(&self.cfg.ps, &["-eo", "pcpu=,comm=", "--sort=-pcpu"])
            .await
            .lines()
            .take(6)
            .filter_map(|l| {
                let l = l.trim_start();
                let (p, n) = l.split_once(char::is_whitespace)?;
                Some((n.trim().to_string(), p.parse::<f32>().ok()?))
            })
            .collect();
        let vms_running = text(&self.cfg.virsh, &["-c", "qemu:///system", "list", "--state-running", "--name"])
            .await
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        let sessions = text(&self.cfg.who, &[])
            .await
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((login_name(it.next()?), it.next()?.to_string()))
            })
            .collect();
        let load1 =
            std::fs::read_to_string(&self.cfg.loadavg_path).ok().and_then(|t| t.split_whitespace().next().and_then(|v| v.parse().ok()));
        let cores = std::thread::available_parallelism().ok().map(|n| n.get() as u32);
        Census { procs: counts, cpu, vms_running, sessions, load1, cores }
    }

    /// What is running that a reboot would interrupt, and the rules that say what to do about it.
    pub(super) async fn busy_now(&self, job: Option<&str>) -> (Vec<BusyItem>, BusyRules) {
        let (_, policy) = self.load_policy();
        let c = self.census().await;
        (busy_items(&c, &policy.busy, job), policy.busy)
    }

    /// A reboot or a service restart is refused while the host is busy if its rule says to block.
    pub(super) async fn guard_busy(&self) -> Result<(), Failure> {
        let (items, rules) = self.busy_now(None).await;
        if rules.on_busy == OnBusy::Block && !items.is_empty() {
            return Err(fail(
                ErrorCode::Refused,
                format!("blocked by this host's rule while it is busy: {}. Wait for it to finish, or change the rule.", sentence(&items)),
            ));
        }
        Ok(())
    }

    pub(super) async fn busy_reply(&self) -> Reply {
        let running = lock(&self.inner).running.as_ref().map(|r| r.record.summary.clone());
        let (items, rules) = self.busy_now(running.as_deref()).await;
        Reply::Busy { blocking: rules.on_busy == OnBusy::Block && !items.is_empty(), items, on_busy: rules.on_busy }
    }

    // ---- the policy document ---------------------------------------------------------------------

    /// Why a hook cannot be used, or `None` if it is a root-owned executable nobody else can change.
    fn hook_problem(&self, name: &str) -> Option<String> {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = &self.cfg.hooks_dir;
        let safe = |m: &std::fs::Metadata| m.uid() == self.cfg.hook_uid && m.permissions().mode() & 0o022 == 0;
        match std::fs::symlink_metadata(dir) {
            Ok(m) if m.is_dir() && safe(&m) => {}
            Ok(_) => {
                return Some(format!(
                    "the hooks directory {} must be a real directory owned by root that nobody else can write to",
                    dir.display()
                ));
            }
            Err(_) => return Some(format!("there is no hooks directory ({})", dir.display())),
        }
        match std::fs::symlink_metadata(dir.join(name)) {
            Err(_) => Some(format!("is not installed in {}", dir.display())),
            Ok(m) if !m.is_file() => Some("is not a regular file (links are not followed)".into()),
            Ok(m) if !safe(&m) => Some("is not owned by root, or other users can change it".into()),
            Ok(m) if m.permissions().mode() & 0o111 == 0 => Some("is not executable".into()),
            Ok(_) => None,
        }
    }

    fn hooks(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.cfg.hooks_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| overseer_proto::policy::valid_hook_name(n) && self.hook_problem(n).is_none())
            .collect();
        names.sort();
        names
    }

    fn hook_problems(&self, tasks: &[Task]) -> Vec<String> {
        tasks
            .iter()
            .filter(|t| t.enabled)
            .filter_map(|t| match &t.action {
                TaskKind::RunHook { name, .. } => self.hook_problem(name).map(|p| format!("task {}: the hook {name} {p}", t.id)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn get_policy(&self) -> Reply {
        let (revision, policy) = self.load_policy();
        let problems = self.hook_problems(&policy.before_reboot).into_iter().chain(self.hook_problems(&policy.after_reboot)).collect();
        Reply::Policy { revision, hooks: self.hooks(), problems, policy }
    }

    pub(super) fn set_policy(&self, who: &str, expect: u64, mut policy: Policy) -> Result<Reply, Failure> {
        policy.validate().map_err(|e| fail(ErrorCode::Invalid, e.to_string()))?;
        let (revision, old) = self.load_policy();
        if expect != revision {
            return Err(fail(
                ErrorCode::Stale,
                format!("the policy changed since you read it (it is now revision {revision}); read it again and redo your change"),
            ));
        }
        // The author of a task is whoever last saved it: an unchanged task keeps its record, anything else is stamped now.
        let stamp = |list: &mut Vec<Task>, before: &[Task]| {
            for t in list.iter_mut() {
                match before.iter().find(|o| o.id == t.id) {
                    Some(o) if Task { added_by: o.added_by.clone(), added_at: o.added_at, ..t.clone() } == *o => {
                        t.added_by = o.added_by.clone();
                        t.added_at = o.added_at;
                    }
                    _ => {
                        t.added_by = who.to_string();
                        t.added_at = now();
                    }
                }
            }
        };
        stamp(&mut policy.before_reboot, &old.before_reboot);
        stamp(&mut policy.after_reboot, &old.after_reboot);
        let text = serde_json::to_string_pretty(&StoredPolicy { revision: revision + 1, policy }).map_err(internal)?;
        std::fs::create_dir_all(&self.cfg.state_dir).map_err(internal)?;
        write_private(&self.policy_path(), &text).map_err(internal)?;
        Ok(self.get_policy())
    }

    // ---- turning tasks into job steps ------------------------------------------------------------

    pub(super) fn task_planned(&self, t: &Task, was_running: &Snapshot) -> Result<Planned, String> {
        let s = |x: &dyn ToString| x.to_string();
        let minutes = |m: u32| Duration::from_secs(u64::from(m) * self.cfg.minute_secs);
        let (script, args, label, timeout, builtin): (Option<&str>, Vec<String>, String, Option<Duration>, Option<Builtin>) = match &t
            .action
        {
            TaskKind::WaitIdle { max_minutes } => (
                None,
                vec![],
                format!("wait until the host is idle (up to {max_minutes} min)"),
                None,
                Some(Builtin::WaitIdle { limit: minutes(*max_minutes) }),
            ),
            TaskKind::ShutdownVms { names, timeout_minutes } => {
                let mut a = vec![s(&self.cfg.virsh.display()), s(&minutes(*timeout_minutes).as_secs()), s(&self.cfg.poll.as_secs().max(1))];
                a.extend(names.iter().cloned());
                (
                    Some(SHUTDOWN_VMS),
                    a,
                    if names.is_empty() {
                        "shut down every running virtual machine".into()
                    } else {
                        format!("shut down virtual machines: {}", names.join(", "))
                    },
                    Some(minutes(*timeout_minutes) + Duration::from_secs(60)),
                    None,
                )
            }
            TaskKind::StopContainers { names, timeout_secs } => {
                let mut a = vec![s(&self.cfg.docker.display()), s(timeout_secs)];
                a.extend(names.iter().cloned());
                (
                    Some(STOP_CONTAINERS),
                    a,
                    if names.is_empty() { "stop every running container".into() } else { format!("stop containers: {}", names.join(", ")) },
                    Some(Duration::from_secs(u64::from(*timeout_secs) * (names.len().max(8) as u64) + 60)),
                    None,
                )
            }
            TaskKind::StartVms { names } => {
                let list: Vec<String> = if names.is_empty() { was_running.vms.clone() } else { names.clone() };
                let mut a = vec![s(&self.cfg.virsh.display())];
                a.extend(list.iter().cloned());
                (
                    Some(START_VMS),
                    a,
                    if names.is_empty() {
                        "start the virtual machines that were running before the reboot".into()
                    } else {
                        format!("start virtual machines: {}", names.join(", "))
                    },
                    Some(Duration::from_secs(300)),
                    None,
                )
            }
            TaskKind::StartContainers { names } => {
                let list: Vec<String> = if names.is_empty() { was_running.containers.clone() } else { names.clone() };
                let mut a = vec![s(&self.cfg.docker.display())];
                a.extend(list.iter().cloned());
                (
                    Some(START_CONTAINERS),
                    a,
                    if names.is_empty() {
                        "start the containers that were running before the reboot".into()
                    } else {
                        format!("start containers: {}", names.join(", "))
                    },
                    Some(Duration::from_secs(300)),
                    None,
                )
            }
            TaskKind::RunHook { name, timeout_minutes } => {
                if let Some(p) = self.hook_problem(name) {
                    return Err(format!("the hook {name} {p}"));
                }
                let path = self.cfg.hooks_dir.join(name);
                return Ok(Planned {
                    step: Step { program: path, args: vec![], ok_codes: vec![0], label: format!("hook {name}") },
                    builtin: None,
                    timeout: Some(minutes(*timeout_minutes)),
                    soft: t.on_failure == OnFailure::Continue,
                });
            }
        };
        let step = match script {
            Some(body) => Step {
                program: self.cfg.sh.clone(),
                args: [vec!["-c".to_string(), body.to_string(), "sh".to_string()], args].concat(),
                ok_codes: vec![0],
                label: label.clone(),
            },
            None => Step { program: PathBuf::from("(built in)"), args: vec![], ok_codes: vec![0], label },
        };
        Ok(Planned { step, builtin, timeout, soft: t.on_failure == OnFailure::Continue })
    }

    /// The enabled tasks as steps. Everything that can be checked in advance (a hook that is missing or unsafe)
    /// is checked here, so a reboot is refused before the first task runs rather than half done.
    fn plan_tasks(&self, tasks: &[Task], was_running: &Snapshot) -> Result<Vec<Planned>, Failure> {
        let mut steps = Vec::new();
        let mut problems = Vec::new();
        for t in tasks.iter().filter(|t| t.enabled) {
            match self.task_planned(t, was_running) {
                Ok(p) => steps.push(p),
                Err(e) => problems.push(format!("task {}: {e}", t.id)),
            }
        }
        if problems.is_empty() {
            Ok(steps)
        } else {
            Err(fail(ErrorCode::Refused, format!("the reboot tasks cannot run: {}", problems.join("; "))))
        }
    }

    /// The steps of a reboot job: remember what is running, the before tasks, the second blocker check, the fleet policy's
    /// graceful stops, arm the after tasks (just before the reboot, so a refusal or failure above never leaves them armed),
    /// then `systemctl reboot`.
    pub(super) fn reboot_plan(&self, graceful: Vec<Planned>, reboot: Step) -> Result<Vec<Planned>, Failure> {
        let (_, policy) = self.load_policy();
        let before = self.plan_tasks(&policy.before_reboot, &Snapshot::default())?;
        let after: Vec<Task> = policy.after_reboot.iter().filter(|t| t.enabled).cloned().collect();
        self.plan_tasks(&after, &Snapshot::default())?; // refuse now if an after-reboot hook is unusable
        let mut steps: Vec<Planned> = Vec::new();
        let note = |label: &str, b: Builtin| Planned {
            step: Step { program: PathBuf::from("(built in)"), args: vec![], ok_codes: vec![0], label: label.into() },
            builtin: Some(b),
            timeout: None,
            soft: false,
        };
        if !before.is_empty() || !after.is_empty() {
            steps.push(note("note what is running now", Builtin::Snapshot));
        }
        steps.extend(before);
        steps.push(note("check again that a reboot is still safe", Builtin::BlockerCheck));
        steps.extend(graceful);
        if !after.is_empty() {
            steps.push(note("arm the after-reboot tasks", Builtin::Arm(after)));
        }
        steps.push(reboot.into());
        Ok(steps)
    }

    /// Why a power-off must not start now, whatever the busy rules say, or `None`. Both are about not forcing
    /// anything: a package manager stopped half way, or a virtual machine that is not asked to shut down first.
    pub(super) async fn shutdown_refusal(&self) -> Option<String> {
        let c = self.census().await;
        const PACKAGE_TOOLS: &[&str] = &["apt", "apt-get", "aptitude", "dpkg", "unattended-upgr", "snap"];
        if let Some((name, _)) = c.procs.iter().find(|(n, _)| {
            PACKAGE_TOOLS.iter().any(|t| n.eq_ignore_ascii_case(t) || (*t != "snap" && n.to_ascii_lowercase().starts_with(t)))
        }) {
            return Some(format!(
                "{name} is installing or updating packages; powering off now could leave them half installed. Wait for it to finish."
            ));
        }
        let (_, policy) = self.load_policy();
        let shuts_vms = policy.before_reboot.iter().any(|t| t.enabled && matches!(t.action, TaskKind::ShutdownVms { .. }));
        if !c.vms_running.is_empty() && !shuts_vms {
            return Some(format!(
                "virtual machines are running ({}) and no before-restart task shuts them down neatly. Add the task on the Rules tab, or stop them yourself; they are never forced.",
                c.vms_running.join(", ")
            ));
        }
        None
    }

    /// The steps of a power-off: the before tasks, then `systemctl poweroff`. No after tasks are armed.
    pub(super) fn shutdown_plan(&self) -> Result<Vec<Planned>, Failure> {
        let (_, policy) = self.load_policy();
        let mut steps = self.plan_tasks(&policy.before_reboot, &Snapshot::default())?;
        steps.push(
            Step {
                program: self.cfg.systemctl.clone(),
                args: vec!["poweroff".into()],
                ok_codes: vec![0],
                label: "systemctl poweroff".into(),
            }
            .into(),
        );
        Ok(steps)
    }

    pub(super) fn arms_marker(steps: &[Planned]) -> bool {
        steps.iter().any(|p| matches!(p.builtin, Some(Builtin::Arm(_))))
    }

    pub(super) fn disarm(&self) {
        let _ = std::fs::remove_file(self.marker_path());
    }

    fn boot_id(&self) -> String {
        std::fs::read_to_string(&self.cfg.boot_id_path).map(|s| s.trim().to_string()).unwrap_or_default()
    }

    // ---- built-in steps --------------------------------------------------------------------------

    pub(super) async fn run_builtin(self: &Arc<Self>, id: &JobId, b: &Builtin) -> Result<(), String> {
        match b {
            // Run by `run_engine_apply`, which also reports an exit code; it never comes through here.
            Builtin::EngineApply(_) => Err("internal error: the update engine step was routed to the wrong runner".into()),
            Builtin::WaitIdle { limit } => {
                let deadline = Instant::now() + *limit;
                let mut last = String::new();
                loop {
                    let (items, _) = self.busy_now(None).await;
                    if items.is_empty() {
                        self.store.append_log(id, "idle: nothing is running that a reboot would interrupt");
                        return Ok(());
                    }
                    let now_busy = sentence(&items);
                    if now_busy != last {
                        self.store.append_log(id, &format!("[waiting: {now_busy}]"));
                        last = now_busy;
                    }
                    if lock(&self.inner).running.as_ref().is_some_and(|r| r.interrupt) {
                        return Err("interrupted while waiting".into());
                    }
                    if Instant::now() >= deadline {
                        return Err(format!("still busy after the wait: {last}"));
                    }
                    tokio::time::sleep(self.cfg.poll).await;
                }
            }
            Builtin::Snapshot => {
                let c = self.census().await;
                let docker =
                    run::capture(&self.cfg.docker, &["ps".into(), "--format".into(), "{{.Names}}".into()], Duration::from_secs(20))
                        .await
                        .ok()
                        .filter(|c| c.code == 0)
                        .map(|c| c.stdout)
                        .unwrap_or_default();
                let snap = Snapshot {
                    vms: c.vms_running,
                    containers: docker.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect(),
                };
                self.store
                    .append_log(id, &format!("running now: {} virtual machine(s), {} container(s)", snap.vms.len(), snap.containers.len()));
                write_private(&self.snapshot_path(), &serde_json::to_string(&snap).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
            }
            Builtin::BlockerCheck => self.second_blocker_check(id).await,
            Builtin::GracefulReady { libvirt, docker } => self.graceful_step_ready(id, *libvirt, *docker).await,
            Builtin::Services(plan) => self.run_services(id, plan).await,
            Builtin::Manager(plan) => self.run_manager(id, plan).await,
            Builtin::Arm(tasks) => {
                let snap: Snapshot =
                    std::fs::read_to_string(self.snapshot_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
                let marker =
                    Marker { boot_id: self.boot_id(), created: now(), tasks: tasks.clone(), vms: snap.vms, containers: snap.containers };
                write_private(&self.marker_path(), &serde_json::to_string(&marker).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                self.store.append_log(id, &format!("{} task(s) will run after the host is back", tasks.len()));
                Ok(())
            }
        }
    }

    // ---- after the reboot ------------------------------------------------------------------------

    /// Called once when the executor starts. If a reboot armed tasks and the boot id says the host really
    /// restarted, run them as a job. The marker is removed first, so a failure can never make them repeat.
    pub fn resume_after_reboot(self: &Arc<Self>) {
        let Some(marker) = std::fs::read_to_string(self.marker_path()).ok().and_then(|t| serde_json::from_str::<Marker>(&t).ok()) else {
            return;
        };
        if marker.boot_id == self.boot_id() {
            // The same boot: either the reboot has not happened yet or it never will. Forget it after a while.
            if now().saturating_sub(marker.created) > 1800 {
                self.disarm();
            }
            return;
        }
        self.disarm();
        let was = Snapshot { vms: marker.vms, containers: marker.containers };
        let steps = match self.plan_tasks(&marker.tasks, &was) {
            Ok(s) => s,
            Err(f) => {
                eprintln!("overseer-exec: the after-reboot tasks were not started: {}", f.message);
                return;
            }
        };
        let Some(id) = self.begin_internal("post-reboot", "after-reboot tasks".into()) else { return };
        self.store.append_log(&id, &format!("the host restarted; running {} after-reboot task(s)", steps.len()));
        let _ = self.start(id, steps);
    }
}

/// `who` prints a bare number for sessions logind owns on some systems; show the account name instead.
fn login_name(raw: &str) -> String {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return raw.to_string();
    }
    std::fs::read_to_string("/etc/passwd")
        .ok()
        .and_then(|t| {
            t.lines().find_map(|l| {
                let mut f = l.split(':');
                let name = f.next()?;
                (f.nth(1)? == raw).then(|| name.to_string())
            })
        })
        .unwrap_or_else(|| raw.to_string())
}

#[cfg(test)]
mod login_tests {
    use super::login_name;

    #[test]
    fn a_numeric_login_becomes_the_account_name() {
        assert_eq!(login_name("0"), "root");
        assert_eq!(login_name("alice"), "alice");
        assert_eq!(login_name("4294967000"), "4294967000");
    }
}

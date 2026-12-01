//! The operation handlers. Each one re-checks live system state before it acts: the typed request says
//! what the client wants, this module decides whether that is allowed right now.

mod tasks;

use crate::config::Config;
use crate::run::{self, Step};
use crate::store::{self, JobStore};
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use overseer_proto::{
    ApplyScope, ControllableUnit, ErrorCode, JobId, JobLogChunk, JobRecord, JobState, MAX_UNIT_TEXT, OVERRIDE_MARK, Operation, PackageName,
    ProtectionLevel, Reply, ServiceAction, StatusInfo, UnitInfo, UnitName, UnitSetting, allowed_settings, parse_override, protection,
    render_override, verdict_id,
};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tasks::Planned;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

#[derive(Debug)]
pub struct Failure {
    pub code: ErrorCode,
    pub message: String,
}

fn fail(code: ErrorCode, message: impl Into<String>) -> Failure {
    Failure { code, message: message.into() }
}

fn internal(e: impl std::fmt::Display) -> Failure {
    fail(ErrorCode::Internal, e.to_string())
}

struct Running {
    record: JobRecord,
    pgid: Option<i32>,
    interrupt: bool,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    draining: bool,
}

pub struct Executor {
    pub(crate) cfg: Config,
    store: JobStore,
    inner: Mutex<Inner>,
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
}

fn first_line(s: &str) -> String {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or("").chars().take(300).collect()
}

/// Apt simulation lines: `Inst name [old] (new ...)` and `Remv name [old]`.
fn simulated(output: &str, prefix: &str) -> Vec<String> {
    output.lines().filter_map(|l| l.strip_prefix(prefix)).filter_map(|rest| rest.split_whitespace().next()).map(String::from).collect()
}

impl Executor {
    pub fn new(cfg: Config) -> std::io::Result<Arc<Self>> {
        let store = JobStore::open(&cfg.state_dir)?;
        store.recover();
        Ok(Arc::new(Self { cfg, store, inner: Mutex::new(Inner::default()) }))
    }

    pub async fn handle(self: &Arc<Self>, who: &str, op: Operation) -> Result<Reply, Failure> {
        match op {
            Operation::Status {} => Ok(Reply::Status { status: self.status().await }),
            Operation::Plan {} => {
                let (doc, exit) = self.plan_json().await?;
                Ok(Reply::Plan { doc, exit })
            }
            Operation::Verdict {} => {
                let doc = self.verdict_json().await?;
                Ok(Reply::Verdict { verdict_id: verdict_id(&doc), doc })
            }
            Operation::Apply { scope } => self.apply(who, scope).await,
            Operation::RestartServices { units } => self.restart_services(who, units).await,
            Operation::Reboot { verdict_id: wanted } => self.reboot(who, &wanted).await,
            Operation::Shutdown { host } => self.shutdown(who, &host).await,
            Operation::ListJobs { limit } => Ok(Reply::Jobs { jobs: self.store.list(limit.unwrap_or(20).clamp(1, 100) as usize) }),
            Operation::JobLog { job_id, from } => {
                let record = self.store.get(&job_id).ok_or_else(|| fail(ErrorCode::Refused, "unknown job"))?;
                let (lines, next) = self.store.read_log(&job_id, from);
                Ok(Reply::JobLog { chunk: JobLogChunk { lines, next, done: record.state != JobState::Running } })
            }
            Operation::Hold {} => {
                self.store.set_held(true).map_err(internal)?;
                Ok(Reply::Done)
            }
            Operation::Resume {} => {
                self.store.set_held(false).map_err(internal)?;
                Ok(Reply::Done)
            }
            Operation::Interrupt {} => self.interrupt(),
            Operation::ServiceControl { unit, action } => self.service_control(who, unit, action),
            Operation::ReadUnit { unit } => Ok(Reply::Unit { unit: Box::new(self.read_unit(&unit).await?) }),
            Operation::SetOverride { unit, settings } => self.set_override(&unit, &settings).await,
            Operation::RemoveOverride { unit } => self.remove_override(&unit).await,
            Operation::GetPolicy {} => Ok(self.get_policy()),
            Operation::SetPolicy { expect_revision, policy } => self.set_policy(who, expect_revision, policy),
            Operation::Busy {} => Ok(self.busy_reply().await),
        }
    }

    // ---- read-only -------------------------------------------------------------------------------

    async fn status(&self) -> StatusInfo {
        let engine = run::capture(&self.cfg.engine, &["--version".into()], Duration::from_secs(10))
            .await
            .ok()
            .filter(|c| c.code == 0)
            .map(|c| first_line(&c.stdout));
        let running = lock(&self.inner).running.as_ref().map(|r| r.record.clone());
        StatusInfo {
            daemon_version: env!("CARGO_PKG_VERSION").to_string(),
            protocol: overseer_proto::PROTOCOL_VERSION,
            host: host_name(),
            engine,
            held: self.store.held(),
            running,
        }
    }

    async fn engine_json(&self, args: &[&str], ok_codes: &[i32]) -> Result<(Value, i32), Failure> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let out = run::capture(&self.cfg.engine, &args, self.cfg.probe_timeout).await.map_err(|e| fail(ErrorCode::Unavailable, e))?;
        if !ok_codes.contains(&out.code) {
            return Err(fail(ErrorCode::Unavailable, format!("the update engine exited {}: {}", out.code, first_line(&out.stderr))));
        }
        let doc: Value =
            serde_json::from_str(&out.stdout).map_err(|_| fail(ErrorCode::Unavailable, "the update engine did not return JSON"))?;
        Ok((doc, out.code))
    }

    async fn plan_json(&self) -> Result<(Value, i32), Failure> {
        self.engine_json(&["--plan", "--json"], &[0, 10]).await
    }

    async fn verdict_json(&self) -> Result<Value, Failure> {
        Ok(self.engine_json(&["--restart-report", "--json"], &[0, 11, 12]).await?.0)
    }

    // ---- job lifecycle ---------------------------------------------------------------------------

    /// Reserve the single job slot. Fails if the queue is held, draining, or a job is running.
    fn begin(&self, who: &str, summary: String) -> Result<JobId, Failure> {
        let mut inner = lock(&self.inner);
        if inner.draining {
            return Err(fail(ErrorCode::Unavailable, "the executor is shutting down"));
        }
        if self.store.held() {
            return Err(fail(ErrorCode::Held, "the queue is held; resume it to start a job"));
        }
        if inner.running.is_some() {
            return Err(fail(ErrorCode::Busy, "a job is already running"));
        }
        let record = JobRecord {
            id: self.store.new_id(),
            summary,
            state: JobState::Running,
            started: store::now(),
            ended: None,
            exit: None,
            requested_by: who.to_string(),
            note: None,
        };
        self.store.save(&record).map_err(internal)?;
        let id = record.id.clone();
        inner.running = Some(Running { record, pgid: None, interrupt: false });
        Ok(id)
    }

    /// A job the executor starts for itself (after a reboot): it ignores a held queue, which only keeps clients out.
    fn begin_internal(&self, who: &str, summary: String) -> Option<JobId> {
        let mut inner = lock(&self.inner);
        if inner.draining || inner.running.is_some() {
            return None;
        }
        let record = JobRecord {
            id: self.store.new_id(),
            summary,
            state: JobState::Running,
            started: store::now(),
            ended: None,
            exit: None,
            requested_by: who.to_string(),
            note: None,
        };
        self.store.save(&record).ok()?;
        let id = record.id.clone();
        inner.running = Some(Running { record, pgid: None, interrupt: false });
        Some(id)
    }

    /// Give back a reserved slot whose job never started (a refusal).
    fn abort(&self, id: &JobId) {
        let mut inner = lock(&self.inner);
        if inner.running.as_ref().is_some_and(|r| &r.record.id == id) {
            inner.running = None;
        }
        self.store.remove(id);
    }

    fn start<S: Into<Planned>>(self: &Arc<Self>, id: JobId, steps: Vec<S>) -> Reply {
        let steps: Vec<Planned> = steps.into_iter().map(Into::into).collect();
        let me = Arc::clone(self);
        let job = id.clone();
        tokio::spawn(async move { me.execute(job, steps).await });
        Reply::Accepted { job_id: id }
    }

    fn interrupted(&self) -> bool {
        lock(&self.inner).running.as_ref().is_some_and(|r| r.interrupt)
    }

    async fn execute(self: Arc<Self>, id: JobId, steps: Vec<Planned>) {
        let mut last_exit: Option<i32> = None;
        let mut state = JobState::Ok;
        let mut note: Option<String> = None;
        let mut carried_on = 0u32;
        let armed = Self::arms_marker(&steps);
        for planned in &steps {
            if self.interrupted() {
                state = JobState::Interrupted;
                note = Some("interrupted before the next step".into());
                break;
            }
            self.store.append_log(&id, &format!("$ {}", planned.step.label));
            let (code, outcome) = match &planned.builtin {
                Some(b) => (None, self.run_builtin(&id, b).await),
                None => self.run_command(&id, planned).await,
            };
            last_exit = code.or(last_exit);
            if let Err(why) = outcome {
                let interrupted = self.interrupted();
                if planned.soft && !interrupted {
                    carried_on += 1;
                    self.store.append_log(&id, &format!("[{why}; carrying on, because this task is set to continue]"));
                    continue;
                }
                state = if interrupted { JobState::Interrupted } else { JobState::Failed };
                note = Some(format!("{}: {why}", planned.step.label));
                break;
            }
        }
        if state == JobState::Ok && carried_on > 0 {
            note = Some(format!("{carried_on} task(s) failed and were allowed to continue"));
        }
        if armed && state != JobState::Ok {
            self.disarm(); // the reboot did not happen: do not run the after-reboot tasks on some later restart
        }
        self.finish(&id, state, last_exit, note);
    }

    /// Run one program step to the end, logging its output. Returns its exit code and whether that counts as success.
    async fn run_command(self: &Arc<Self>, id: &JobId, planned: &Planned) -> (Option<i32>, Result<(), String>) {
        let step = &planned.step;
        let mut child = match run::spawn_step(step) {
            Ok(c) => c,
            Err(e) => {
                self.store.append_log(id, &format!("[could not start: {e}]"));
                return (None, Err(format!("could not start {}", step.program.display())));
            }
        };
        if let Some(pid) = child.id()
            && let Some(r) = lock(&self.inner).running.as_mut()
        {
            r.pgid = Some(pid as i32);
        }
        let readers: Vec<_> = [
            child.stdout.take().map(|s| tokio::spawn(pump(Arc::clone(self), id.clone(), s))),
            child.stderr.take().map(|s| tokio::spawn(pump(Arc::clone(self), id.clone(), s))),
        ]
        .into_iter()
        .flatten()
        .collect();
        let mut timed_out = false;
        let status = match planned.timeout {
            None => child.wait().await,
            Some(limit) => match tokio::time::timeout(limit, child.wait()).await {
                Ok(s) => s,
                Err(_) => {
                    // Ask politely, never SIGKILL: the same rule as an interrupt.
                    timed_out = true;
                    self.store.append_log(id, "[time limit reached: asking it to stop]");
                    if let Some(pid) = child.id() {
                        let _ = killpg(Pid::from_raw(pid as i32), Signal::SIGTERM);
                    }
                    child.wait().await
                }
            },
        };
        for r in readers {
            let _ = r.await;
        }
        if let Some(r) = lock(&self.inner).running.as_mut() {
            r.pgid = None;
        }
        let code = status.ok().and_then(|s| s.code());
        self.store.append_log(id, &format!("[exit {}]", code.map_or("signal".to_string(), |c| c.to_string())));
        if timed_out {
            return (code, Err("it did not finish in time".into()));
        }
        let ok = code.is_some_and(|c| step.ok_codes.contains(&c));
        (code, if ok { Ok(()) } else { Err("did not succeed".into()) })
    }

    fn finish(&self, id: &JobId, state: JobState, exit: Option<i32>, note: Option<String>) {
        let mut inner = lock(&self.inner);
        if let Some(r) = inner.running.take_if(|r| &r.record.id == id) {
            let mut record = r.record;
            record.state = state;
            record.exit = exit;
            record.ended = Some(store::now());
            record.note = note;
            let _ = self.store.save(&record);
        }
    }

    /// SIGINT to the running job's process group, SIGTERM after the grace period. Never SIGKILL: killing
    /// apt or dpkg outright can leave a package half-configured; the next run's repair stage fixes a
    /// graceful interrupt.
    fn interrupt(self: &Arc<Self>) -> Result<Reply, Failure> {
        let (id, pgid) = {
            let mut inner = lock(&self.inner);
            let r = inner.running.as_mut().ok_or_else(|| fail(ErrorCode::Refused, "no job is running"))?;
            r.interrupt = true;
            (r.record.id.clone(), r.pgid)
        };
        if let Some(pgid) = pgid {
            let _ = killpg(Pid::from_raw(pgid), Signal::SIGINT);
            self.store.append_log(&id, "[interrupt requested: SIGINT sent]");
            let me = Arc::clone(self);
            let grace = self.cfg.grace;
            tokio::spawn(async move {
                tokio::time::sleep(grace).await;
                let still = lock(&me.inner).running.as_ref().filter(|r| r.record.id == id).and_then(|r| r.pgid);
                if let Some(pgid) = still {
                    me.store.append_log(&id, "[still running after the grace period: SIGTERM sent]");
                    let _ = killpg(Pid::from_raw(pgid), Signal::SIGTERM);
                }
            });
        } else {
            self.store.append_log(&id, "[interrupt requested: the next step will not start]");
        }
        Ok(Reply::Done)
    }

    /// Stop accepting jobs and wait for the running one to finish. Used on SIGTERM; nothing is killed.
    pub async fn drain(&self) {
        lock(&self.inner).draining = true;
        while lock(&self.inner).running.is_some() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    // ---- the mutating operations ----------------------------------------------------------------

    async fn apply(self: &Arc<Self>, who: &str, scope: ApplyScope) -> Result<Reply, Failure> {
        let id = self.begin(who, Operation::Apply { scope: scope.clone() }.summary())?;
        let step = match scope {
            ApplyScope::All {} => Ok(Step {
                program: self.cfg.engine.clone(),
                args: vec!["--yes".into()],
                ok_codes: vec![0, 11, 12],
                label: "update-clean --yes".into(),
            }),
            ApplyScope::Packages { names } => self.packages_step(&names).await,
        };
        match step {
            Ok(step) => Ok(self.start(id, vec![step])),
            Err(f) => {
                self.abort(&id);
                Err(f)
            }
        }
    }

    /// An individual update: only packages the current plan already lists, a simulation that removes
    /// nothing and touches nothing outside the plan, then the real install.
    async fn packages_step(&self, names: &[PackageName]) -> Result<Step, Failure> {
        let (plan, _) = self.plan_json().await?;
        let violations = plan.get("violations").and_then(Value::as_array).map_or(0, Vec::len);
        if violations > 0 {
            return Err(fail(ErrorCode::Refused, format!("the plan has {violations} policy violation(s); fix them first")));
        }
        let allowed: HashSet<String> = plan
            .pointer("/apt/upgrade")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.get("package").and_then(Value::as_str)).map(String::from).collect())
            .unwrap_or_default();
        let missing: Vec<&str> = names.iter().map(PackageName::as_str).filter(|n| !allowed.contains(*n)).collect();
        if !missing.is_empty() {
            return Err(fail(ErrorCode::Refused, format!("not in the current plan: {}", missing.join(", "))));
        }
        let mut sim: Vec<String> =
            ["-s", "-o", "Debug::NoLocking=1", "install", "--only-upgrade", "--no-install-recommends"].map(String::from).to_vec();
        sim.extend(names.iter().map(|n| n.to_string()));
        let out = run::capture(&self.cfg.apt_get, &sim, Duration::from_secs(180)).await.map_err(|e| fail(ErrorCode::Unavailable, e))?;
        if out.code != 0 {
            return Err(fail(ErrorCode::Refused, format!("apt cannot plan these packages: {}", first_line(&out.stderr))));
        }
        let removals = simulated(&out.stdout, "Remv ");
        if !removals.is_empty() {
            return Err(fail(ErrorCode::Refused, format!("this would remove {}; use the full update instead", removals.join(", "))));
        }
        let outside: Vec<String> = simulated(&out.stdout, "Inst ").into_iter().filter(|p| !allowed.contains(p)).collect();
        if !outside.is_empty() {
            return Err(fail(ErrorCode::Refused, format!("this would also change packages outside the plan: {}", outside.join(", "))));
        }
        let mut args: Vec<String> = [
            "-y",
            "-o",
            "Dpkg::Options::=--force-confdef",
            "-o",
            "Dpkg::Options::=--force-confold",
            "install",
            "--only-upgrade",
            "--no-install-recommends",
        ]
        .map(String::from)
        .to_vec();
        args.extend(names.iter().map(|n| n.to_string()));
        Ok(Step {
            program: self.cfg.apt_get.clone(),
            args,
            ok_codes: vec![0],
            label: format!("apt-get install --only-upgrade {}", names.iter().map(PackageName::as_str).collect::<Vec<_>>().join(" ")),
        })
    }

    fn restartable(doc: &Value) -> Vec<String> {
        let list = |k: &str| -> Vec<String> {
            doc.pointer(&format!("/restart/{k}"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
                .unwrap_or_default()
        };
        let unsafe_units = list("unsafe_services");
        list("services").into_iter().filter(|u| !unsafe_units.contains(u)).collect()
    }

    async fn restart_services(self: &Arc<Self>, who: &str, units: Vec<UnitName>) -> Result<Reply, Failure> {
        self.guard_busy().await?;
        let id = self.begin(who, Operation::RestartServices { units: units.clone() }.summary())?;
        let step = async {
            let doc = self.verdict_json().await?;
            let restartable = Self::restartable(&doc);
            if restartable.is_empty() {
                return Err(fail(ErrorCode::Refused, "no service needs a restart"));
            }
            if units.is_empty() {
                return Ok(Step {
                    program: self.cfg.engine.clone(),
                    args: vec!["--restart".into(), "services".into(), "--yes".into()],
                    ok_codes: vec![0],
                    label: "update-clean --restart services --yes".into(),
                });
            }
            let not_ok: Vec<&str> = units.iter().map(UnitName::as_str).filter(|u| !restartable.iter().any(|r| r == u)).collect();
            if !not_ok.is_empty() {
                return Err(fail(ErrorCode::Refused, format!("not restartable right now: {}", not_ok.join(", "))));
            }
            let mut args = vec!["try-restart".to_string(), "--".to_string()];
            args.extend(units.iter().map(|u| u.to_string()));
            Ok(Step {
                program: self.cfg.systemctl.clone(),
                args,
                ok_codes: vec![0],
                label: format!("systemctl try-restart {}", units.iter().map(UnitName::as_str).collect::<Vec<_>>().join(" ")),
            })
        }
        .await;
        match step {
            Ok(step) => Ok(self.start(id, vec![step])),
            Err(f) => {
                self.abort(&id);
                Err(f)
            }
        }
    }

    /// One systemd verb on one unit. The blocklist is enforced here, so no client can bypass it.
    fn service_control(self: &Arc<Self>, who: &str, unit: ControllableUnit, action: ServiceAction) -> Result<Reply, Failure> {
        if let Some(p) = protection(unit.as_str())
            && p.level == ProtectionLevel::Blocked
        {
            return Err(fail(ErrorCode::Refused, format!("{unit} cannot be controlled from here. {}", p.text)));
        }
        let id = self.begin(who, Operation::ServiceControl { unit: unit.clone(), action }.summary())?;
        let step = Step {
            program: self.cfg.systemctl.clone(),
            args: vec![action.verb().to_string(), "--".to_string(), unit.to_string()],
            ok_codes: vec![0],
            label: format!("systemctl {} {unit}", action.verb()),
        };
        Ok(self.start(id, vec![step]))
    }

    // ---- reading and overriding units -----------------------------------------------------------

    fn override_path(&self, unit: &ControllableUnit) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = self.cfg.unit_dir.join(format!("{unit}.d"));
        let file = dir.join("overseer.conf");
        (dir, file)
    }

    /// What a service or timer is, as systemd itself reports it. Read-only; works for protected units too,
    /// because looking is harmless.
    async fn read_unit(&self, unit: &ControllableUnit) -> Result<UnitInfo, Failure> {
        const PROPS: &[&str] = &[
            "LoadState",
            "Description",
            "ActiveState",
            "SubState",
            "UnitFileState",
            "FragmentPath",
            "DropInPaths",
            "Documentation",
            "Triggers",
            "TriggeredBy",
            "ActiveEnterTimestamp",
        ];
        let mut args: Vec<String> = vec!["show".into(), "--no-pager".into()];
        for p in PROPS {
            args.push("-p".into());
            args.push((*p).into());
        }
        args.push("--".into());
        args.push(unit.to_string());
        let shown = run::capture(&self.cfg.systemctl, &args, Duration::from_secs(15)).await.map_err(|e| fail(ErrorCode::Unavailable, e))?;
        let prop = |key: &str| -> String {
            shown.stdout.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('='))).unwrap_or("").trim().to_string()
        };
        let words = |key: &str| -> Vec<String> { prop(key).split_whitespace().map(String::from).collect() };
        if shown.code != 0 || prop("LoadState") == "not-found" {
            return Err(fail(ErrorCode::Refused, format!("{unit} does not exist on this host")));
        }
        let cat =
            run::capture(&self.cfg.systemctl, &["cat".into(), "--no-pager".into(), "--".into(), unit.to_string()], Duration::from_secs(15))
                .await
                .map_err(|e| fail(ErrorCode::Unavailable, e))?;
        let (mut text, mut clipped) = (if cat.code == 0 { cat.stdout } else { String::new() }, false);
        if text.len() > MAX_UNIT_TEXT {
            let mut cut = MAX_UNIT_TEXT;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            clipped = true;
        }
        // Who owns the file: a read-only `dpkg -S`. Not finding an owner is an answer, not an error.
        let fragment = prop("FragmentPath");
        let package = if fragment.is_empty() {
            String::new()
        } else {
            match run::capture(&self.cfg.dpkg, &["-S".into(), "--".into(), fragment.clone()], Duration::from_secs(10)).await {
                Ok(o) if o.code == 0 => {
                    o.stdout.lines().next().and_then(|l| l.split_once(": ")).map(|(p, _)| p.trim().to_string()).unwrap_or_default()
                }
                _ => String::new(),
            }
        };
        let (_, file) = self.override_path(unit);
        let ours = std::fs::symlink_metadata(&file).ok().filter(|m| m.is_file()).and_then(|_| std::fs::read_to_string(&file).ok());
        let (override_settings, mut foreign) = ours.as_deref().map(parse_override).unwrap_or_default();
        let mine = ours.as_deref().is_none_or(|t| t.starts_with(OVERRIDE_MARK));
        foreign |= !mine;
        let (editable, edit_note) = if let Some(p) = protection(unit.as_str()).filter(|p| p.level == ProtectionLevel::Blocked) {
            (false, format!("Protected: {}", p.text))
        } else if fragment.is_empty() {
            (false, "This unit is generated or temporary, so there is no unit file to override.".to_string())
        } else if !mine {
            (false, "A drop-in named overseer.conf already exists that this tool did not write, so it will not replace it.".to_string())
        } else {
            (true, String::new())
        };
        Ok(UnitInfo {
            name: unit.to_string(),
            description: prop("Description"),
            active: prop("ActiveState"),
            sub: prop("SubState"),
            enabled: prop("UnitFileState"),
            fragment_path: fragment,
            package,
            dropins: words("DropInPaths"),
            documentation: words("Documentation"),
            triggers: words("Triggers"),
            triggered_by: words("TriggeredBy"),
            since: prop("ActiveEnterTimestamp"),
            text,
            text_clipped: clipped,
            override_path: file.display().to_string(),
            override_settings,
            override_foreign: foreign,
            editable,
            edit_note,
            allowed: allowed_settings(unit.as_str()),
        })
    }

    /// An override is a change to the machine: not while an update runs, and never to a protected unit.
    fn guard_edit(&self, unit: &ControllableUnit) -> Result<(), Failure> {
        if let Some(p) = protection(unit.as_str())
            && p.level == ProtectionLevel::Blocked
        {
            return Err(fail(ErrorCode::Refused, format!("{unit} cannot be changed from here. {}", p.text)));
        }
        let inner = lock(&self.inner);
        if inner.draining {
            return Err(fail(ErrorCode::Unavailable, "the executor is shutting down"));
        }
        if inner.running.is_some() {
            return Err(fail(ErrorCode::Busy, "a job is running; wait for it before changing a unit"));
        }
        Ok(())
    }

    async fn reload(&self) -> Result<(), String> {
        let out = run::capture(&self.cfg.systemctl, &["daemon-reload".into()], Duration::from_secs(60)).await?;
        if out.code == 0 { Ok(()) } else { Err(format!("systemctl daemon-reload failed: {}", first_line(&out.stderr))) }
    }

    /// Put the override file back the way it was (or remove it) and reload, after a failed change.
    async fn restore(&self, dir: &std::path::Path, file: &std::path::Path, previous: Option<&str>) {
        match previous {
            Some(text) => {
                let _ = std::fs::write(file, text);
            }
            None => {
                let _ = std::fs::remove_file(file);
                let _ = std::fs::remove_dir(dir); // only succeeds if empty
            }
        }
        let _ = self.reload().await;
    }

    fn refuse_foreign(&self, dir: &std::path::Path, file: &std::path::Path) -> Result<Option<String>, Failure> {
        for p in [dir, file] {
            if let Ok(m) = std::fs::symlink_metadata(p)
                && m.file_type().is_symlink()
            {
                return Err(fail(ErrorCode::Refused, format!("{} is a symbolic link; it will not be written through", p.display())));
            }
        }
        match std::fs::read_to_string(file) {
            Ok(text) if text.starts_with(OVERRIDE_MARK) => Ok(Some(text)),
            Ok(_) => {
                Err(fail(ErrorCode::Refused, format!("{} was not written by Server Overseer, so it will not be replaced", file.display())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(internal(e)),
        }
    }

    async fn set_override(&self, unit: &ControllableUnit, settings: &[UnitSetting]) -> Result<Reply, Failure> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        self.guard_edit(unit)?;
        let before = self.read_unit(unit).await?; // also proves the unit exists
        if before.fragment_path.is_empty() {
            return Err(fail(ErrorCode::Refused, "this unit is generated or temporary, so there is no unit file to override"));
        }
        let (dir, file) = self.override_path(unit);
        let previous = self.refuse_foreign(&dir, &file)?;
        std::fs::create_dir_all(&dir).map_err(internal)?;
        let tmp = dir.join("overseer.conf.tmp");
        let _ = std::fs::remove_file(&tmp);
        let text = render_override(settings);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp).map_err(internal)?;
        f.write_all(text.as_bytes()).and_then(|_| f.sync_all()).map_err(internal)?;
        std::fs::rename(&tmp, &file).map_err(internal)?;
        let applied = async {
            self.reload().await?;
            let info = self.read_unit(unit).await.map_err(|f| f.message)?;
            if !info.dropins.iter().any(|d| d == &file.display().to_string()) {
                return Err("systemd did not pick the override up; it was undone".to_string());
            }
            Ok(info)
        }
        .await;
        match applied {
            Ok(info) => Ok(Reply::Unit { unit: Box::new(info) }),
            Err(m) => {
                self.restore(&dir, &file, previous.as_deref()).await;
                Err(fail(ErrorCode::Refused, format!("{m}. The unit was left as it was.")))
            }
        }
    }

    async fn remove_override(&self, unit: &ControllableUnit) -> Result<Reply, Failure> {
        self.guard_edit(unit)?;
        let (dir, file) = self.override_path(unit);
        let Some(previous) = self.refuse_foreign(&dir, &file)? else {
            return Err(fail(ErrorCode::Refused, format!("Server Overseer has no override on {unit}")));
        };
        std::fs::remove_file(&file).map_err(internal)?;
        let _ = std::fs::remove_dir(&dir);
        if let Err(m) = self.reload().await {
            self.restore(&dir, &file, Some(&previous)).await;
            return Err(fail(ErrorCode::Refused, format!("{m}. The override was put back.")));
        }
        Ok(Reply::Unit { unit: Box::new(self.read_unit(unit).await?) })
    }

    async fn shutdown(self: &Arc<Self>, who: &str, host: &str) -> Result<Reply, Failure> {
        let own = std::fs::read_to_string(&self.cfg.hostname_path).map(|s| s.trim().to_string()).unwrap_or_default();
        if own.is_empty() || own != host {
            return Err(fail(ErrorCode::Refused, format!("this machine is {own:?}, not {host:?}; nothing was done")));
        }
        self.guard_busy().await?;
        if let Some(why) = self.shutdown_refusal().await {
            return Err(fail(ErrorCode::Refused, why));
        }
        let id = self.begin(who, Operation::Shutdown { host: host.to_string() }.summary())?;
        match self.shutdown_plan() {
            Ok(steps) => {
                // A leftover after-reboot marker would run its tasks at the next boot, which nobody asked for.
                self.disarm();
                Ok(self.start(id, steps))
            }
            Err(f) => {
                self.abort(&id);
                Err(f)
            }
        }
    }

    async fn reboot(self: &Arc<Self>, who: &str, wanted: &str) -> Result<Reply, Failure> {
        self.guard_busy().await?;
        let id = self.begin(who, Operation::Reboot { verdict_id: wanted.to_string() }.summary())?;
        let check = async {
            let doc = self.verdict_json().await?;
            if verdict_id(&doc) != wanted {
                return Err(fail(ErrorCode::Stale, "the restart verdict changed since you looked; review it again"));
            }
            if doc.pointer("/restart/action").and_then(Value::as_str) != Some("reboot") {
                return Err(fail(ErrorCode::Refused, "no reboot is recommended"));
            }
            let blockers = doc.pointer("/restart/blockers").and_then(Value::as_array).map_or(0, Vec::len);
            if blockers > 0 {
                return Err(fail(ErrorCode::Refused, format!("a reboot is not safe: {blockers} blocker(s) in the verdict")));
            }
            Ok(())
        }
        .await;
        match check {
            Ok(()) => {
                let engine = Step {
                    program: self.cfg.engine.clone(),
                    args: vec!["--restart".into(), "reboot".into(), "--yes".into()],
                    ok_codes: vec![0],
                    label: "update-clean --restart reboot --yes".into(),
                };
                match self.reboot_plan(engine) {
                    Ok(steps) => Ok(self.start(id, steps)),
                    Err(f) => {
                        self.abort(&id);
                        Err(f)
                    }
                }
            }
            Err(f) => {
                self.abort(&id);
                Err(f)
            }
        }
    }
}

/// Copy one output stream into the job log, line by line, never holding more than 64 KB at once.
async fn pump<R: tokio::io::AsyncRead + Unpin>(exec: Arc<Executor>, id: JobId, stream: R) {
    let mut reader = BufReader::new(stream);
    loop {
        let mut buf = Vec::new();
        match (&mut reader).take(65_536).read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&buf);
                let line: String = text.trim_end_matches(['\n', '\r']).chars().take(2000).collect();
                exec.store.append_log(&id, &line);
            }
        }
    }
}

//! The service manager, executor side (`docs/SERVICES_MANAGER.md`, phases S0 to S3).
//!
//! * Reads: `ListUnits` (two `systemctl` calls for the whole list), `ReadUnit` (one resolution plus the unit text) and
//!   `ReadJournal` (one fixed `journalctl`, redacted and cleaned). None of them takes the job slot or the run lock, so they
//!   work while a job runs or the queue is held.
//! * Actions: one resolution step (`systemctl show`) decides what may be done, through `overseer_proto::services`, the same
//!   code the screens read. Refusals happen before a job exists. An allowed action is a job whose steps are the verb on the
//!   canonical `Id`, the post-condition read back, and, for the disruptive verbs (`restart`, `stop`, `disable --now`), the
//!   run lock, the busy rules, the fleet policy's `graceful docker` stop, the collateral check on the lifelines and the
//!   `require-service` re-check: the same pipeline the restart verdict uses.
//!
//! The lifelines (`ssh`, `sshd`, `tailscaled`) and the units the owner marked `guarded` allow only start, reload, reset-failed and
//! the guarded restart of `ops/guards.rs`; everything that could cut the host off (stop, disable, edits, a restart of what they
//! depend on) is refused before a job exists.
//!
//! Nothing here sends a signal, runs `kill`, `mask`, `isolate` or anything but the literal verbs of `ServiceAction`, and
//! every verb is followed by `--` and the canonical unit name.

use super::restart::strings_at;
use super::tasks::{Builtin, Planned};
use super::{Executor, Failure, fail, first_line};
use crate::run::{self, Step};
use crate::store;
use overseer_proto::services::{
    ActionKey, ActionState, Dependents, HostRules, JOURNAL_DEFAULT_LINES, JOURNAL_LINE_CHARS, JOURNAL_MAX_BYTES, LIST_DEFAULT, LIST_MAX,
    LIST_MAX_BYTES, Params, PolicyNote, ProtectionLevel, ProtectionNote, RESERVED_PORTS, ReasonCode, Structure, UnitFacts, UnitFilter,
    UnitKind, UnitRow, action_state, allowed_actions, guarded_allows, protection_by_name, reason_words, refusal_for, render,
    resolve_protection, stem_of,
};
use overseer_proto::{
    ControllableUnit, ErrorCode, JobId, JournalLine, MAX_UNIT_TEXT, OVERRIDE_MARK, Operation, Reply, ServiceAction, UnitInfo,
    allowed_settings, parse_override,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

type Block = HashMap<String, String>;

/// Units whose loss would cut the host off or take Overseer down. Before and after a disruptive verb the executor reads which
/// of them are active, and starts any that went down as a side effect (the collateral check).
const LIFELINES: [&str; 7] = [
    "overseerd.service",
    "overseer-exec.service",
    "ssh.service",
    "ssh.socket",
    "tailscaled.service",
    "dbus.service",
    "systemd-logind.service",
];

/// The properties the resolution step reads for one unit.
const RESOLVE_PROPS: &str = "Id,Names,LoadState,UnitFileState,FragmentPath,Transient,CanReload,ActiveState,SubState,Result,Triggers,TriggeredBy,ControlGroup,DropInPaths";
/// The properties the unit list reads for every loaded unit (one call).
const LIST_PROPS: &str = "Id,Names,LoadState,ActiveState,SubState,UnitFileState,Description,FragmentPath,DropInPaths,MainPID,MemoryCurrent,CPUUsageNSec,ActiveEnterTimestampMonotonic,Result,NRestarts,CanReload,Transient,Triggers,TriggeredBy";
/// The properties the closure check reads, one batch per round.
const CLOSURE_PROPS: &str = "Id,RequiredBy,RequisiteOf,BoundBy,ConsistsOf";

/// A disruptive request's plan: the verb, what to check around it, and what the policy asks for.
#[derive(Debug)]
pub(super) struct ManagerPlan {
    /// The name the person used (for messages).
    unit: String,
    /// The canonical `Id`: the verb runs on the unit that was checked.
    id: String,
    action: ServiceAction,
    /// `restart`, `stop` or `disable --now`: lock, busy rules, collateral check, `require-service` re-check.
    disruptive: bool,
    /// The fleet policy's `require-service` units other than the one acted on.
    require: Vec<String>,
    /// `graceful docker` applies: seconds `docker stop` waits.
    docker_stop_secs: Option<u64>,
    /// A guarded restart: its rescue timer was armed for this job before the verb ran; a verified restart cancels it.
    guarded: bool,
}

/// What systemd and the host say about one unit, and what that means for what may be done to it.
struct Assessed {
    id: String,
    names: Vec<String>,
    structure: Structure,
    /// Protection by name, alias, trigger, reserved port and policy (no dependents).
    plain: Option<ProtectionNote>,
    /// The same plus the units a stop would take down with it (for stop-like actions).
    stopping: Option<ProtectionNote>,
    /// The fleet policy requires this unit to be running (`require-service`): every action on it is a critical request.
    required: bool,
}

impl Assessed {
    fn note_for(&self, action: ActionKey) -> Option<&ProtectionNote> {
        match action {
            ActionKey::Stop | ActionKey::Restart | ActionKey::DisableNow => self.stopping.as_ref(),
            _ => self.plain.as_ref(),
        }
    }

    fn state_of(&self, action: ActionKey) -> ActionState {
        action_state(&self.structure, self.note_for(action), action, self.required)
    }
}

fn prop<'a>(b: &'a Block, key: &str) -> &'a str {
    b.get(key).map(String::as_str).unwrap_or("")
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

fn parse_blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut cur = Block::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            cur.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// A number systemd prints, or `None` for `[not set]`, an empty value and the "unlimited" sentinel.
fn number(s: &str) -> Option<u64> {
    s.parse::<u64>().ok().filter(|n| *n != u64::MAX)
}

fn plain_text(s: &str, max: usize) -> String {
    s.chars()
        .filter_map(|c| {
            if c == '\t' {
                Some(' ')
            } else if c.is_control() {
                None
            } else {
                Some(c)
            }
        })
        .take(max)
        .collect::<String>()
        .trim()
        .to_string()
}

/// `name@.service` -> `name@1.service`, for the template refusal.
fn example_instance(unit: &str) -> String {
    match unit.split_once("@.") {
        Some((stem, kind)) => format!("{stem}@1.{kind}"),
        None => format!("{unit}@1"),
    }
}

fn params_for(unit: &str, via: Option<&str>) -> Params {
    Params::new().with("unit", unit).with("via", via.unwrap_or("")).with("example", example_instance(unit))
}

fn refused(unit: &str, reason: ReasonCode, via: Option<&str>, override_edit: bool) -> Failure {
    fail(ErrorCode::Refused, refusal_for(reason, &params_for(unit, via), override_edit))
}

/// The wall-clock unix time a unit last became active, from the monotonic stamp and this machine's uptime.
fn since_from(monotonic_usec: &str, uptime_secs: Option<f64>, now: u64) -> Option<u64> {
    let mono = number(monotonic_usec).filter(|m| *m > 0)? as f64 / 1_000_000.0;
    let up = uptime_secs?;
    if mono > up {
        return None;
    }
    Some(now.saturating_sub((up - mono).round() as u64))
}

// ---- reading the journal -------------------------------------------------------------------------------------------

const SECRET_KEYS: [&str; 12] = [
    "password",
    "passwd",
    "passphrase",
    "token",
    "secret",
    "api key",
    "api_key",
    "api-key",
    "apikey",
    "private key",
    "authorization",
    "bearer",
];

/// Replace the value after `password=`, `token:`, `secret=`, `Authorization:` and the like with `[redacted]`. A heuristic, and
/// the documentation says so: it catches the usual `key=value` and `key: value` shapes, not a secret printed on its own.
fn redact(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let hit = SECRET_KEYS.iter().find(|k| lower[i..].starts_with(*k));
        let Some(key) = hit else {
            let ch = text[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        };
        let mut j = i + key.len();
        out.push_str(&text[i..j]);
        // an optional quote, spaces, then `=` or `:` (a `bearer` may be followed by its token directly)
        let mut k = j;
        while k < bytes.len() && matches!(bytes[k], b'"' | b'\'' | b' ') {
            k += 1;
        }
        let separated = k < bytes.len() && matches!(bytes[k], b'=' | b':');
        if separated {
            k += 1;
        } else if *key != "bearer" {
            i = j;
            continue;
        }
        while k < bytes.len() && bytes[k] == b' ' {
            k += 1;
        }
        // A quoted value runs to its closing quote, so `passphrase="two words"` is redacted whole.
        let quote = bytes.get(k).copied().filter(|b| matches!(b, b'"' | b'\''));
        if quote.is_some() {
            k += 1;
        }
        let through_end = *key == "authorization";
        let mut end = k;
        while end < bytes.len()
            && (through_end
                || match quote {
                    Some(q) => bytes[end] != q,
                    None => !matches!(bytes[end], b' ' | b',' | b';' | b'"' | b'\'' | b'&'),
                })
        {
            end += 1;
        }
        if end == k {
            i = j;
            continue;
        }
        out.push_str(&text[j..k]);
        out.push_str("[redacted]");
        j = end;
        i = j;
    }
    out
}

fn journal_line(v: &serde_json::Value) -> JournalLine {
    let micros = v.get("__REALTIME_TIMESTAMP").and_then(|t| t.as_str()).and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
    let prio = v.get("PRIORITY").and_then(|p| p.as_str()).and_then(|p| p.parse::<u8>().ok()).unwrap_or(6).min(7);
    let ident = plain_text(v.get("SYSLOG_IDENTIFIER").and_then(|x| x.as_str()).unwrap_or(""), 40);
    let pid = plain_text(v.get("_PID").and_then(|x| x.as_str()).unwrap_or(""), 10);
    let who = if pid.is_empty() { ident } else { format!("{ident}[{pid}]") }.chars().take(48).collect();
    let text = match v.get("MESSAGE") {
        Some(serde_json::Value::String(s)) => {
            let one_line = s.replace(['\r', '\n'], " / ");
            plain_text(&redact(&one_line), JOURNAL_LINE_CHARS)
        }
        Some(serde_json::Value::Array(a)) => format!("[binary data, {} bytes]", a.len()),
        _ => String::new(),
    };
    JournalLine { at: micros / 1_000_000, prio, who, text }
}

// ---- reserved ports (a read of /proc, never a command) --------------------------------------------------------------

/// Which of the reserved ports a process in `control_group` listens on. Reads `<proc>/net/tcp{,6}` for LISTEN sockets on a
/// reserved port; only when there is one does it look at which processes hold that socket and whether they belong to the
/// unit's cgroup. A read error means "unknown" (an empty answer): the names and the host's own rules still apply.
fn reserved_ports_of(proc_dir: &std::path::Path, control_group: &str) -> Vec<u16> {
    if control_group.is_empty() || control_group == "/" {
        return vec![];
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut listeners: Vec<(u16, String)> = Vec::new();
    for file in ["net/tcp", "net/tcp6"] {
        let Ok(text) = std::fs::read_to_string(proc_dir.join(file)) else { continue };
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() > 9
                && f[3] == "0A"
                && let Some(port) =
                    f[1].rsplit_once(':').and_then(|(_, p)| u16::from_str_radix(p, 16).ok()).filter(|p| RESERVED_PORTS.contains(p))
            {
                listeners.push((port, f[9].to_string()));
            }
        }
    }
    if listeners.is_empty() {
        return vec![];
    }
    let Ok(dir) = std::fs::read_dir(proc_dir) else { return vec![] };
    let mut found: Vec<u16> = Vec::new();
    let mut in_group = 0;
    for entry in dir.flatten().take(50_000) {
        if Instant::now() >= deadline || in_group >= 512 {
            break;
        }
        let name = entry.file_name();
        let Some(pid) = name.to_str().filter(|n| n.bytes().all(|b| b.is_ascii_digit())) else { continue };
        let Ok(cgroup) = std::fs::read_to_string(proc_dir.join(pid).join("cgroup")) else { continue };
        let mine = cgroup.lines().any(|l| {
            l.rsplit_once(':').is_some_and(|(_, p)| p == control_group || p.strip_prefix(control_group).is_some_and(|r| r.starts_with('/')))
        });
        if !mine {
            continue;
        }
        in_group += 1;
        let Ok(fds) = std::fs::read_dir(proc_dir.join(pid).join("fd")) else { continue };
        for fd in fds.flatten().take(4096) {
            let Ok(target) = std::fs::read_link(fd.path()) else { continue };
            let t = target.to_string_lossy();
            if let Some(inode) = t.strip_prefix("socket:[").and_then(|r| r.strip_suffix(']'))
                && let Some((port, _)) = listeners.iter().find(|(_, i)| i == inode)
                && !found.contains(port)
            {
                found.push(*port);
            }
        }
    }
    found.sort_unstable();
    found
}

impl Executor {
    // ---- one resolution step -----------------------------------------------------------------------------------

    async fn show(&self, props: &str, units: &[String], limit: u64) -> Result<Vec<Block>, Failure> {
        let mut args: Vec<String> = vec!["show".into(), "--no-pager".into(), "-p".into(), props.into(), "--".into()];
        args.extend(units.iter().cloned());
        let out =
            run::capture(&self.cfg.systemctl, &args, Duration::from_secs(limit)).await.map_err(|e| fail(ErrorCode::Unavailable, e))?;
        if out.code != 0 {
            return Err(fail(ErrorCode::Unavailable, format!("systemctl show failed: {}", first_line(&out.stderr))));
        }
        Ok(parse_blocks(&out.stdout))
    }

    /// The units that would be stopped or restarted along with `id`: `RequiredBy`, `RequisiteOf`, `BoundBy` and `ConsistsOf`,
    /// followed for at most 4 rounds and 256 units. Hitting the bound, or failing to read, is reported as incomplete so the
    /// caller fails closed.
    async fn dependents_of(&self, id: &str) -> Dependents {
        let mut seen: HashSet<String> = HashSet::from([id.to_string()]);
        let mut all: Vec<String> = Vec::new();
        let mut frontier = vec![id.to_string()];
        for _ in 0..4 {
            if frontier.is_empty() {
                break;
            }
            let Ok(blocks) = self.show(CLOSURE_PROPS, &frontier, 10).await else {
                return Dependents { units: all, complete: false };
            };
            let mut next = Vec::new();
            for b in &blocks {
                for key in ["RequiredBy", "RequisiteOf", "BoundBy", "ConsistsOf"] {
                    for name in words(prop(b, key)) {
                        if seen.insert(name.clone()) {
                            all.push(name.clone());
                            next.push(name);
                        }
                    }
                }
            }
            if all.len() > 256 {
                return Dependents { units: all, complete: false };
            }
            frontier = next;
        }
        Dependents { units: all, complete: frontier.is_empty() }
    }

    /// What this host's rules add to the built-in protection: the fleet policy's `require-service` units and the owner's
    /// `services.protect` rules (the saved policy). A file that cannot be read stops a disruptive request with the reason: a
    /// rule that cannot be read is never treated as absent.
    async fn host_rules(&self) -> Result<HostRules, Failure> {
        let require_services = self.fleet_policy().await?.require_services;
        let policy = self.load_policy_strict().map_err(|m| fail(ErrorCode::Unavailable, m))?;
        Ok(HostRules { require_services, protect: policy.services.protect })
    }

    /// For reads and gentle verbs: whatever can be read is used, and the rest is left out (a note says so where it is shown).
    async fn host_rules_lenient(&self) -> HostRules {
        let require_services = self.fleet_policy().await.map(|p| p.require_services).unwrap_or_default();
        let protect = self.load_policy_strict().map(|p| p.services.protect).unwrap_or_default();
        HostRules { require_services, protect }
    }

    /// Resolve one unit and decide its protection. `with_dependents` also reads the closure (for stop-like verbs).
    async fn assess(&self, unit: &str, with_dependents: bool, rules: &HostRules) -> Result<Assessed, Failure> {
        let blocks = self.show(RESOLVE_PROPS, &[unit.to_string()], 15).await?;
        let block = blocks.into_iter().next().unwrap_or_default();
        if prop(&block, "LoadState") == "not-found" || block.is_empty() {
            return Err(refused(unit, ReasonCode::NoSuchUnit, None, false));
        }
        let id = Some(prop(&block, "Id")).filter(|i| !i.is_empty()).unwrap_or(unit).to_string();
        let names = words(prop(&block, "Names"));
        let structure = Structure {
            load: prop(&block, "LoadState").to_string(),
            unit_file_state: prop(&block, "UnitFileState").to_string(),
            transient: prop(&block, "Transient") == "yes",
            can_reload: prop(&block, "CanReload") == "yes",
            template: stem_of(unit).ends_with('@'),
        };
        let cgroup = prop(&block, "ControlGroup").to_string();
        let proc_dir = self.cfg.proc_dir.clone();
        let reserved_ports = tokio::task::spawn_blocking(move || reserved_ports_of(&proc_dir, &cgroup)).await.unwrap_or_default();
        let mut facts = UnitFacts {
            id: id.clone(),
            names: names.clone(),
            triggers: words(prop(&block, "Triggers")),
            triggered_by: words(prop(&block, "TriggeredBy")),
            dependents: None,
            reserved_ports,
        };
        let plain = resolve_protection(unit, &facts, rules);
        let required = rules.requires(unit, &facts);
        if with_dependents {
            facts.dependents = Some(self.dependents_of(&id).await);
        }
        let stopping = if with_dependents { resolve_protection(unit, &facts, rules) } else { plain.clone() };
        Ok(Assessed { id, names, structure, plain, stopping, required })
    }

    // ---- the action ---------------------------------------------------------------------------------------------

    pub(super) async fn service_control(
        self: &Arc<Self>,
        who: &str,
        unit: ControllableUnit,
        action: ServiceAction,
    ) -> Result<Reply, Failure> {
        let name = unit.as_str();
        let key = ActionKey::from(action);
        // Protection by name needs no systemctl call at all, so a protected unit is refused before anything is read or run.
        // A guarded one (a lifeline) refuses everything but start, reload, reset-failed and the guarded restart.
        if let Some(n) = protection_by_name(name)
            .filter(|n| n.level == ProtectionLevel::Blocked || (n.level == ProtectionLevel::Guarded && !guarded_allows(key)))
        {
            return Err(refused(name, n.reason, n.via.as_deref(), false));
        }
        let disruptive = matches!(action, ServiceAction::Restart | ServiceAction::Stop | ServiceAction::DisableNow);
        // A policy file with a typo stops a disruptive request here, with file and line, as it stops a restart. For the
        // gentler verbs it only means the required-services warning is not available.
        let rules = if disruptive { self.host_rules().await? } else { self.host_rules_lenient().await };
        let seen = self.assess(name, disruptive, &rules).await?;
        let state = seen.state_of(key);
        if !state.allowed {
            return Err(refused(name, state.reason.unwrap_or(ReasonCode::Unknown), state.via.as_deref(), false));
        }
        // The guarded restart: the checks run now, before a job exists, so a failure changes nothing.
        let guarded = action == ServiceAction::Restart && state.reason == Some(ReasonCode::GuardedRestart);
        if guarded {
            self.guard_preflight(name, &seen.id).await?;
        }
        let run_lock = if disruptive { Some(self.take_run_lock()?) } else { None };
        if disruptive {
            self.guard_busy().await?;
        }
        let job = self.begin(who, Operation::ServiceControl { unit: unit.clone(), action }.summary())?;
        if let Some(l) = run_lock {
            self.hold_run_lock(&job, l);
        }
        // The rescue timer is armed before the restart is allowed to start; if it cannot be, nothing runs.
        if guarded && let Err(f) = self.guard_arm(&job, name, &seen.id).await {
            self.abort(&job);
            return Err(f);
        }
        match self.manager_plan(name, &seen, action, disruptive, &rules, guarded).await {
            Ok(plan) => {
                let label = format!("service {} {name}", action.cli());
                let step = Planned {
                    step: Step { program: std::path::PathBuf::from("(built in)"), args: vec![], ok_codes: vec![0], label },
                    builtin: Some(Builtin::Manager(Arc::new(plan))),
                    timeout: None,
                    soft: false,
                };
                Ok(self.start(job, vec![step]))
            }
            Err(f) => {
                if guarded {
                    self.guard_disarm(&job).await;
                }
                self.abort(&job);
                Err(f)
            }
        }
    }

    async fn manager_plan(
        &self,
        name: &str,
        seen: &Assessed,
        action: ServiceAction,
        disruptive: bool,
        rules: &HostRules,
        guarded: bool,
    ) -> Result<ManagerPlan, Failure> {
        let mut docker_stop_secs = None;
        if disruptive {
            let policy = self.fleet_policy().await?;
            let graceful = super::restart::Graceful::from_policy(&policy);
            let docker_goes_down = super::restart::DOCKER_UNITS.contains(&seen.id.as_str()) || super::restart::DOCKER_UNITS.contains(&name);
            if graceful.docker && docker_goes_down {
                self.graceful_ready(false, true).await.map_err(|m| fail(ErrorCode::Refused, m))?;
                docker_stop_secs = Some(self.graceful_secs(graceful.minutes));
            }
        }
        let own: Vec<&str> = std::iter::once(seen.id.as_str()).chain(seen.names.iter().map(String::as_str)).chain([name]).collect();
        let require = if disruptive {
            rules.require_services.iter().filter(|r| !own.iter().any(|o| o.eq_ignore_ascii_case(r))).cloned().collect()
        } else {
            vec![]
        };
        Ok(ManagerPlan { unit: name.to_string(), id: seen.id.clone(), action, disruptive, require, docker_stop_secs, guarded })
    }

    /// The job: containers (when the rule says so), the verb on the canonical `Id`, the post-condition, the collateral check
    /// and the required-services re-check. Every command is logged and runs in its own process group.
    pub(super) async fn run_manager(self: &Arc<Self>, id: &JobId, plan: &ManagerPlan) -> Result<(), String> {
        let log = |line: String| self.store.append_log(id, &line);
        let lifelines: Vec<String> = if plan.disruptive {
            let all: Vec<String> = LIFELINES.iter().filter(|l| **l != plan.id).map(|l| l.to_string()).collect();
            self.unit_states(&all).await.into_iter().filter(|(_, s)| s == "active").map(|(u, _)| u).collect()
        } else {
            vec![]
        };
        let baseline: Vec<String> = if plan.require.is_empty() {
            vec![]
        } else {
            self.unit_states(&plan.require).await.into_iter().filter(|(_, s)| s == "active").map(|(u, _)| u).collect()
        };
        let stopped = match plan.docker_stop_secs {
            Some(secs) => self.stop_containers_first(id, secs).await?,
            None => vec![],
        };

        let mut args = vec![plan.action.verb().to_string()];
        if plan.action.now() {
            args.push("--now".into());
        }
        args.extend(["--".to_string(), plan.id.clone()]);
        let secs = if matches!(plan.action, ServiceAction::Start | ServiceAction::EnableNow) { 300 } else { 120 };
        let limit = Duration::from_secs(secs * self.cfg.minute_secs / 60);
        let label = format!("systemctl {} {}", args[..args.len() - 2].join(" "), plan.id);
        let verb = self.job_command(id, &self.cfg.systemctl, args, label, limit).await;

        let mut problems: Vec<String> = Vec::new();
        // A restart brings back the containers it stopped; a stop does not (the person asked for it to stay down).
        if plan.action == ServiceAction::Restart && !stopped.is_empty() {
            if self.start_containers_again(id, &stopped).await.is_err() {
                problems.push("the containers this restart stopped could not all be started again".into());
            } else {
                log(format!("started {} container(s) again", stopped.len()));
            }
        }
        let mut unit_ok = false;
        match verb {
            Err(why) => problems.push(format!("{} failed ({why})", plan.action.cli())),
            Ok(()) => match self.verify_action(plan).await {
                Ok(line) => {
                    log(line);
                    unit_ok = true;
                }
                Err(why) => problems.push(why),
            },
        }
        if plan.guarded {
            if unit_ok {
                self.guard_disarm(id).await;
                log("the unit is running again: the safety timer was cancelled".into());
            } else {
                log(format!(
                    "the safety timer stays armed: {} is started again by this host about {} s after the restart began, unless it is already running",
                    plan.unit, self.cfg.guard_rescue_secs
                ));
            }
        }
        if plan.disruptive {
            problems.extend(self.collateral(id, plan, &lifelines).await);
            if !baseline.is_empty() {
                let broken = self.units_that_regressed(&baseline).await;
                if broken.is_empty() {
                    log("required services are running".into());
                }
                problems.extend(broken);
            }
        }
        for p in &problems {
            log(format!("problem: {p}"));
        }
        if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) }
    }

    /// Lifelines that were active before and are not now went down as a side effect: each gets one `start`.
    async fn collateral(self: &Arc<Self>, id: &JobId, plan: &ManagerPlan, before: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        for (unit, state) in self.unit_states(before).await.into_iter().filter(|(_, s)| s != "active") {
            self.store.append_log(id, &format!("{unit} is {state} after the change but was running before: starting it again"));
            let args = vec!["start".to_string(), "--".to_string(), unit.clone()];
            let _ = self
                .job_command(
                    id,
                    &self.cfg.systemctl,
                    args,
                    format!("systemctl start -- {unit}"),
                    Duration::from_secs(120 * self.cfg.minute_secs / 60),
                )
                .await;
            out.push(refusal_for(ReasonCode::Collateral, &params_for(&plan.unit, Some(&unit)), false));
        }
        out
    }

    /// Read the unit back until the verb's post-condition holds or the settling period ends. Returns the line the job logs.
    async fn verify_action(&self, plan: &ManagerPlan) -> Result<String, String> {
        let settle = Duration::from_millis(30_000 * self.cfg.minute_secs / 60);
        let poll = self.cfg.poll.min(Duration::from_secs(2)).max(Duration::from_millis(10));
        let started = Instant::now();
        let props = "Id,ActiveState,SubState,UnitFileState,Result,TriggeredBy,Type";
        loop {
            let block =
                self.show(props, std::slice::from_ref(&plan.id), 15).await.map_err(|f| f.message)?.into_iter().next().unwrap_or_default();
            let (active, sub, boot, result) =
                (prop(&block, "ActiveState"), prop(&block, "SubState"), prop(&block, "UnitFileState"), prop(&block, "Result"));
            let verdict = condition(plan.action, active, boot, result, prop(&block, "Type"));
            let waiting = matches!(active, "activating" | "deactivating" | "reloading");
            if verdict.is_ok() || (!waiting && started.elapsed() >= settle) || started.elapsed() >= settle * 2 {
                return match verdict {
                    Ok(()) => {
                        let mut line = format!("{} is now {active} ({sub}), {}.", plan.unit, boot_words(boot));
                        if matches!(plan.action, ServiceAction::Stop | ServiceAction::DisableNow) {
                            let triggers = words(prop(&block, "TriggeredBy"));
                            let live: Vec<String> =
                                self.unit_states(&triggers).await.into_iter().filter(|(_, s)| s == "active").map(|(u, _)| u).collect();
                            if !live.is_empty() {
                                line.push_str(&format!(
                                    " Its {} {} is still listening and will start it again when something connects.",
                                    if live.len() == 1 { "trigger" } else { "triggers" },
                                    live.join(", ")
                                ));
                            }
                        }
                        Ok(line)
                    }
                    Err(want) => Err(format!(
                        "{} did not reach the wanted state ({want}): it is {active} ({sub}), boot setting {}, result {}",
                        plan.unit,
                        if boot.is_empty() { "unknown" } else { boot },
                        if result.is_empty() { "unknown" } else { result }
                    )),
                };
            }
            tokio::time::sleep(poll).await;
        }
    }

    // ---- ReadUnit ----------------------------------------------------------------------------------------------

    /// What a service, timer, socket or path is, as systemd itself reports it, with what may be done to it. Read-only; works
    /// for protected units too, because looking is harmless.
    pub(super) async fn read_unit(&self, unit: &ControllableUnit) -> Result<UnitInfo, Failure> {
        const PROPS: &str = "Id,Names,LoadState,Description,ActiveState,SubState,UnitFileState,FragmentPath,DropInPaths,Documentation,Triggers,TriggeredBy,ActiveEnterTimestamp,ActiveEnterTimestampMonotonic,MainPID,MemoryCurrent,CPUUsageNSec,NRestarts,Result,CanReload,Transient,NeedDaemonReload,Requires,RequiredBy,WantedBy,ControlGroup,Type";
        let shown = self.show(PROPS, &[unit.to_string()], 15).await.map_err(|f| {
            if f.code == ErrorCode::Unavailable && f.message.starts_with("systemctl show failed") {
                fail(ErrorCode::Refused, format!("{unit} does not exist on this host"))
            } else {
                f
            }
        })?;
        let block = shown.into_iter().next().unwrap_or_default();
        if block.is_empty() || prop(&block, "LoadState") == "not-found" {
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
        let fragment = prop(&block, "FragmentPath").to_string();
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

        let rules = self.host_rules_lenient().await;
        let seen = self.assess(unit.as_str(), true, &rules).await?;
        let blocked = seen.plain.as_ref().filter(|n| n.level >= ProtectionLevel::Guarded);
        let (editable, edit_note) = if let Some(n) = blocked {
            (false, format!("Protected: {}", render(reason_words(n.reason).sentence, &params_for(unit.as_str(), n.via.as_deref()))))
        } else if fragment.is_empty() {
            (false, "This unit is generated or temporary, so there is no unit file to override.".to_string())
        } else if !mine {
            (false, "A drop-in named overseer.conf already exists that this tool did not write, so it will not replace it.".to_string())
        } else {
            (true, String::new())
        };
        let uptime = self.uptime();
        let flags = self.restart_flags().await;
        let actions: Vec<ActionState> = ActionKey::ALL.iter().map(|k| seen.state_of(*k)).collect();
        Ok(UnitInfo {
            name: unit.to_string(),
            description: prop(&block, "Description").to_string(),
            active: prop(&block, "ActiveState").to_string(),
            sub: prop(&block, "SubState").to_string(),
            enabled: prop(&block, "UnitFileState").to_string(),
            fragment_path: fragment,
            package,
            dropins: words(prop(&block, "DropInPaths")),
            documentation: words(prop(&block, "Documentation")),
            triggers: words(prop(&block, "Triggers")),
            triggered_by: words(prop(&block, "TriggeredBy")),
            since: prop(&block, "ActiveEnterTimestamp").to_string(),
            text,
            text_clipped: clipped,
            override_path: file.display().to_string(),
            override_settings,
            override_foreign: foreign,
            editable,
            edit_note,
            allowed: allowed_settings(unit.as_str()),
            kind: UnitKind::from_name(unit.as_str()),
            since_unix: since_from(prop(&block, "ActiveEnterTimestampMonotonic"), uptime, store::now()),
            main_pid: number(prop(&block, "MainPID")).filter(|p| *p > 0).and_then(|p| u32::try_from(p).ok()),
            memory_bytes: number(prop(&block, "MemoryCurrent")),
            cpu_secs: number(prop(&block, "CPUUsageNSec")).map(|n| n / 1_000_000_000),
            n_restarts: number(prop(&block, "NRestarts")).and_then(|n| u32::try_from(n).ok()),
            result: prop(&block, "Result").to_string(),
            aliases: words(prop(&block, "Names")).into_iter().take(32).collect(),
            requires: words(prop(&block, "Requires")).into_iter().take(32).collect(),
            required_by: words(prop(&block, "RequiredBy")).into_iter().take(32).collect(),
            wanted_by: words(prop(&block, "WantedBy")).into_iter().take(32).collect(),
            need_daemon_reload: prop(&block, "NeedDaemonReload") == "yes",
            can_reload: prop(&block, "CanReload") == "yes",
            template: seen.structure.template,
            transient: seen.structure.transient,
            needs_restart: flags.as_ref().ok().map(|set| set.contains(&seen.id) || set.contains(unit.as_str())),
            protection: seen.plain.clone(),
            policy_notes: if seen.required { vec![PolicyNote { reason: ReasonCode::RequiredService, via: None }] } else { vec![] },
            actions,
            service_type: prop(&block, "Type").to_string(),
        })
    }

    fn uptime(&self) -> Option<f64> {
        std::fs::read_to_string(&self.cfg.uptime_path).ok()?.split_whitespace().next()?.parse().ok()
    }

    /// The units the restart verdict lists as running old code. A failure to read it is an error the caller turns into a note.
    async fn restart_flags(&self) -> Result<HashSet<String>, String> {
        let doc = match tokio::time::timeout(Duration::from_secs(60), self.verdict_json()).await {
            Err(_) => return Err("the restart verdict took longer than 60 s".into()),
            Ok(Err(f)) => return Err(first_line(&f.message)),
            Ok(Ok(doc)) => doc,
        };
        Ok(strings_at(&doc, "/restart/services").into_iter().chain(strings_at(&doc, "/restart/unsafe_services")).collect())
    }

    /// Gate an override edit on the same protection the verbs use (aliases and triggers included).
    pub(super) async fn protection_gate(&self, unit: &ControllableUnit) -> Result<(), Failure> {
        // By name first: no command runs for a protected unit.
        if let Some(n) = protection_by_name(unit.as_str()).filter(|n| n.level >= ProtectionLevel::Guarded) {
            return Err(refused(unit.as_str(), n.reason, n.via.as_deref(), true));
        }
        // A rule that cannot be read stops the edit: an override is never saved on a guess about what the owner protected.
        let rules = self.host_rules().await?;
        let seen = match self.assess(unit.as_str(), false, &rules).await {
            Ok(s) => s,
            Err(f) if f.code == ErrorCode::Refused => return Ok(()), // a missing unit is reported by the edit itself
            Err(f) => return Err(f),
        };
        match seen.plain.as_ref().filter(|n| n.level >= ProtectionLevel::Guarded) {
            Some(n) => Err(refused(unit.as_str(), n.reason, n.via.as_deref(), true)),
            None => Ok(()),
        }
    }

    // ---- ListUnits ----------------------------------------------------------------------------------------------

    pub(super) async fn list_units(&self, filter: UnitFilter) -> Result<Reply, Failure> {
        let mut notes: Vec<String> = Vec::new();
        // Both calls always read every kind (two calls for the whole list); `filter.matches` narrows the rows below.
        let mut args: Vec<String> = vec!["show".into(), "--no-pager".into(), "-p".into(), LIST_PROPS.into(), "--".into()];
        args.extend(UnitKind::ALL.iter().map(|k| format!("*{}", k.suffix())));
        let shown = run::capture(&self.cfg.systemctl, &args, Duration::from_secs(30)).await.map_err(|e| fail(ErrorCode::Unavailable, e))?;
        let mut blocks: Vec<Block> = Vec::new();
        if shown.code == 0 {
            blocks = parse_blocks(&shown.stdout);
        } else {
            notes.push(format!(
                "this host's systemd refused the unit list ({}); only the unit files are listed, with fewer columns",
                first_line(&shown.stderr)
            ));
        }
        let files = run::capture(
            &self.cfg.systemctl,
            &[
                "list-unit-files".into(),
                "--type=service,timer,socket,path".into(),
                "--no-legend".into(),
                "--plain".into(),
                "--no-pager".into(),
            ],
            Duration::from_secs(30),
        )
        .await
        .map_err(|e| fail(ErrorCode::Unavailable, e))?;
        let file_states: Vec<(String, String)> = if files.code == 0 {
            files
                .stdout
                .lines()
                .filter_map(|l| {
                    let mut it = l.split_whitespace();
                    Some((it.next()?.to_string(), it.next()?.to_string()))
                })
                .collect()
        } else {
            notes.push(format!("the unit files could not be listed ({})", first_line(&files.stderr)));
            vec![]
        };

        let rules = match self.host_rules().await {
            Ok(r) => r,
            Err(f) => {
                notes.push(format!(
                    "this host's update rules could not be read, so required services are not marked ({})",
                    first_line(&f.message)
                ));
                self.host_rules_lenient().await
            }
        };
        let flags = if filter.wants_restart_flags() {
            match self.restart_flags().await {
                Ok(set) => Some(set),
                Err(why) => {
                    notes.push(format!("restart flags unavailable: {why}"));
                    None
                }
            }
        } else {
            None
        };
        let uptime = self.uptime();
        let now = store::now();
        let unit_dir = self.cfg.unit_dir.clone();
        let mut rows: Vec<UnitRow> = Vec::new();
        let mut known: HashSet<String> = HashSet::new();
        for b in &blocks {
            let name = prop(b, "Id").to_string();
            let Some(kind) = UnitKind::from_name(&name) else { continue };
            known.insert(name.clone());
            known.extend(words(prop(b, "Names")));
            let dropins = words(prop(b, "DropInPaths"));
            let override_file = unit_dir.join(format!("{name}.d")).join("overseer.conf").display().to_string();
            let transient = prop(b, "Transient") == "yes";
            let mut enablement = prop(b, "UnitFileState").to_string();
            if enablement.is_empty() && transient {
                enablement = "transient".into();
            }
            let structure = Structure {
                load: prop(b, "LoadState").to_string(),
                unit_file_state: enablement.clone(),
                transient,
                can_reload: prop(b, "CanReload") == "yes",
                template: stem_of(&name).ends_with('@'),
            };
            let facts = UnitFacts {
                id: name.clone(),
                names: words(prop(b, "Names")),
                triggers: words(prop(b, "Triggers")),
                triggered_by: words(prop(b, "TriggeredBy")),
                ..Default::default()
            };
            let protection = resolve_protection(&name, &facts, &rules);
            rows.push(UnitRow {
                kind,
                load: prop(b, "LoadState").to_string(),
                active: prop(b, "ActiveState").to_string(),
                sub: prop(b, "SubState").to_string(),
                enablement,
                description: plain_text(prop(b, "Description"), 120),
                since: since_from(prop(b, "ActiveEnterTimestampMonotonic"), uptime, now),
                main_pid: number(prop(b, "MainPID")).filter(|p| *p > 0).and_then(|p| u32::try_from(p).ok()),
                memory_bytes: number(prop(b, "MemoryCurrent")),
                cpu_secs: number(prop(b, "CPUUsageNSec")).map(|n| n / 1_000_000_000),
                fragment: prop(b, "FragmentPath").chars().take(160).collect(),
                has_override: dropins.contains(&override_file),
                other_dropins: dropins.iter().any(|d| *d != override_file),
                failed: prop(b, "ActiveState") == "failed",
                result: if prop(b, "ActiveState") == "failed" { prop(b, "Result").to_string() } else { String::new() },
                needs_restart: flags.as_ref().map(|set| set.contains(&name)),
                template: structure.template,
                transient,
                allowed: allowed_actions(&structure, protection.as_ref(), rules.requires(&name, &facts)),
                protection,
                name,
            });
        }
        // Unit files that are not loaded (disabled, or never started), merged by name.
        for (name, state) in file_states {
            let Some(kind) = UnitKind::from_name(&name) else { continue };
            if known.contains(&name) {
                continue;
            }
            known.insert(name.clone());
            let structure = Structure {
                load: if state == "masked" { "masked".into() } else { "not-loaded".into() },
                unit_file_state: state.clone(),
                transient: false,
                can_reload: false,
                template: stem_of(&name).ends_with('@'),
            };
            let facts = UnitFacts { id: name.clone(), names: vec![name.clone()], ..Default::default() };
            let protection = resolve_protection(&name, &facts, &rules);
            let override_file = unit_dir.join(format!("{name}.d")).join("overseer.conf");
            rows.push(UnitRow {
                kind,
                load: structure.load.clone(),
                active: "inactive".into(),
                sub: "dead".into(),
                enablement: state,
                description: String::new(),
                since: None,
                main_pid: None,
                memory_bytes: None,
                cpu_secs: None,
                fragment: String::new(),
                has_override: override_file.is_file(),
                other_dropins: false,
                failed: false,
                result: String::new(),
                needs_restart: flags.as_ref().map(|_| false),
                template: structure.template,
                transient: false,
                allowed: allowed_actions(&structure, protection.as_ref(), rules.requires(&name, &facts)),
                protection,
                name,
            });
        }
        rows.sort_by(|a, b| a.name.cmp(&b.name));
        let matched: Vec<UnitRow> = rows.into_iter().filter(|r| filter.matches(r)).collect();
        let total = u32::try_from(matched.len()).unwrap_or(u32::MAX);
        let limit = if filter.limit == 0 { LIST_DEFAULT } else { usize::from(filter.limit).min(LIST_MAX) };
        let (mut units, mut bytes) = (Vec::new(), 0usize);
        for row in matched {
            let size = serde_json::to_string(&row).map(|s| s.len() + 1).unwrap_or(0);
            if units.len() >= limit || bytes + size > LIST_MAX_BYTES {
                break;
            }
            bytes += size;
            units.push(row);
        }
        let truncated = units.len() < total as usize;
        Ok(Reply::Units { units, total, truncated, notes, taken_at: now })
    }

    // ---- ReadJournal --------------------------------------------------------------------------------------------

    pub(super) async fn read_journal(&self, unit: &ControllableUnit, lines: u16, errors_only: bool) -> Result<Reply, Failure> {
        let n = if lines == 0 { JOURNAL_DEFAULT_LINES } else { lines };
        let mut args: Vec<String> =
            vec!["--no-pager".into(), "-o".into(), "json".into(), "-u".into(), unit.to_string(), "-n".into(), n.to_string()];
        if errors_only {
            args.extend(["-p".to_string(), "warning".to_string()]);
        }
        let out = run::capture(&self.cfg.journalctl, &args, Duration::from_secs(15)).await.map_err(|e| fail(ErrorCode::Unavailable, e))?;
        if out.code != 0 {
            return Err(fail(ErrorCode::Unavailable, format!("the journal could not be read: {}", first_line(&out.stderr))));
        }
        let mut parsed: Vec<JournalLine> =
            out.stdout.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).map(|v| journal_line(&v)).collect();
        // Keep the newest lines when the reply would be too large.
        let (mut bytes, mut keep) = (0usize, parsed.len());
        for (i, l) in parsed.iter().enumerate().rev() {
            bytes += l.text.len() + l.who.len() + 24;
            if bytes > JOURNAL_MAX_BYTES {
                keep = parsed.len() - i - 1;
                break;
            }
        }
        let truncated = keep < parsed.len();
        if truncated {
            parsed.drain(..parsed.len() - keep);
        }
        Ok(Reply::Journal { unit: unit.to_string(), lines: parsed, truncated })
    }
}

/// Does the unit's state satisfy the verb's post-condition? `Err` names what was wanted.
///
/// A unit that is `inactive` with `Result=success` has run and finished. That is a good start for a one-shot, but a daemon
/// that exited cleanly right after the restart did not come back, so it counts only for `Type=oneshot` (or when the host did
/// not report a `Type`, which keeps the older, lenient reading).
fn condition(action: ServiceAction, active: &str, boot: &str, result: &str, unit_type: &str) -> Result<(), &'static str> {
    let finished_ok = active == "inactive" && result == "success" && matches!(unit_type, "" | "oneshot");
    let running = matches!(active, "active" | "activating") || finished_ok;
    let stopped = active == "inactive" || active == "failed";
    let at_boot = matches!(boot, "enabled" | "enabled-runtime");
    let not_at_boot = matches!(boot, "disabled" | "static");
    let ok = match action {
        ServiceAction::Start | ServiceAction::Restart => running,
        ServiceAction::Reload => active == "active" && result != "failed",
        ServiceAction::Stop => stopped,
        ServiceAction::ResetFailed => active != "failed",
        ServiceAction::Enable => at_boot,
        ServiceAction::EnableNow => at_boot && running,
        ServiceAction::Disable => not_at_boot,
        ServiceAction::DisableNow => not_at_boot && stopped,
    };
    if ok {
        return Ok(());
    }
    Err(match action {
        ServiceAction::Start | ServiceAction::Restart => "running",
        ServiceAction::Reload => "still running after the reload",
        ServiceAction::Stop => "stopped",
        ServiceAction::ResetFailed => "no longer failed",
        ServiceAction::Enable => "enabled at boot",
        ServiceAction::EnableNow => "enabled at boot and running",
        ServiceAction::Disable => "disabled at boot",
        ServiceAction::DisableNow => "disabled at boot and stopped",
    })
}

fn boot_words(boot: &str) -> String {
    match boot {
        "enabled" | "enabled-runtime" => "enabled at boot".into(),
        "disabled" => "disabled at boot".into(),
        "static" => "it starts when something else needs it".into(),
        "" => "boot setting unknown".into(),
        other => format!("boot setting {other}"),
    }
}

#[cfg(test)]
mod condition_tests {
    use super::*;

    #[test]
    fn a_clean_exit_is_a_good_start_only_for_a_one_shot_or_an_unknown_type() {
        for action in [ServiceAction::Start, ServiceAction::Restart] {
            assert!(condition(action, "active", "enabled", "success", "simple").is_ok());
            assert!(condition(action, "inactive", "enabled", "success", "oneshot").is_ok());
            // the host did not say: the older, lenient reading
            assert!(condition(action, "inactive", "enabled", "success", "").is_ok());
            // a daemon that exited 0 right after the restart did not come back
            for t in ["simple", "forking", "notify", "exec", "dbus"] {
                assert_eq!(condition(action, "inactive", "enabled", "success", t), Err("running"), "{t}");
            }
            assert!(condition(action, "inactive", "enabled", "exit-code", "oneshot").is_err());
            assert!(condition(action, "failed", "enabled", "success", "oneshot").is_err());
        }
    }
}

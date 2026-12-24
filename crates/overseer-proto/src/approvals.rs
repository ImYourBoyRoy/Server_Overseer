//! Approvals for what an AI agent asks for through the MCP server (`overseer mcp`).
//!
//! The model, stated plainly: the MCP server is a gateway on the person's own computer and the only thing an
//! agent talks to. Anything that changes a host becomes a *request* here instead of an action. A person approves
//! or denies it in the desktop app (or `overseer approvals`), and the approver, never the agent, runs it. The
//! per-host mode says whether a class of request waits (`ask`, the default) or runs at once (`auto`).
//!
//! This protects against an agent that holds only the MCP tools (the usual prompt-injection case): the tools
//! have no way to approve, to edit a policy or a mode, or to hold or interrupt a job. It does **not** protect
//! against an agent with a shell as the same user; that agent could do anything the person can.
//!
//! The book is one JSON file, private to the user (mode 0600), written atomically under a file lock, because the
//! app and the MCP server both use it. It holds no secrets: host ids, typed operations and short sentences.

use crate::Operation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// A request not decided within this long is no longer approvable.
pub const EXPIRY_SECS: u64 = 30 * 60;
/// At most this many requests wait at once, and this many are kept in all.
pub const MAX_PENDING: usize = 50;
/// One agent cannot fill the list for a host: at most this many service requests wait for one host, and at most
/// [`MAX_SERVICE_PER_MINUTE`] are filed for one host in a minute (the executor cannot tell agents apart, so the gateway limits).
pub const MAX_PENDING_SERVICE_PER_HOST: usize = 10;
pub const MAX_SERVICE_PER_MINUTE: usize = 20;
pub const MAX_KEPT: usize = 200;
const MAX_REASON: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// A person approves each request. The default.
    #[default]
    Ask,
    /// Runs at once, still on record.
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Apply,
    /// Start, restart, reload and clear a failure of an ordinary unit; the restart verdict's `RestartServices`, `Reboot`, `Shutdown`.
    Restart,
    /// Who may call the daemon and which account it runs as. Always asks a person: there is no auto mode for it.
    Access,
    /// Stop, enable, disable and their `--now` forms of an ordinary unit. Ask by default, may be `auto`. Added with the
    /// service manager's S2: before it these were `restart`, so a host with `restart = auto` now waits for a person here
    /// unless `service = auto` is set as well.
    Service,
    /// What is not undone by the next update run or reboot: a restart or stop of a careful or guarded unit, anything on a
    /// unit the update rules require, every override edit. Always asks a person: there is no auto mode for it.
    Critical,
}

impl Class {
    /// How strict a class is for the service classes (`restart` < `service` < `critical`), so the gateway can file a
    /// request in the stricter of two answers. Other classes rank by their own order.
    pub fn stricter(self, other: Class) -> Class {
        fn rank(c: Class) -> u8 {
            match c {
                Class::Apply => 0,
                Class::Restart => 1,
                Class::Service => 2,
                Class::Access => 3,
                Class::Critical => 4,
            }
        }
        if rank(other) > rank(self) { other } else { self }
    }

    /// Whether this class has a mode a person can set. `access` and `critical` do not: they always wait.
    pub fn has_mode(self) -> bool {
        !matches!(self, Class::Access | Class::Critical)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Modes {
    #[serde(default)]
    pub apply: Mode,
    #[serde(default)]
    pub restart: Mode,
    /// The mode of the `service` class. A book written before it existed reads as `ask` (an older binary rewriting the book
    /// drops the field, which also resets to `ask`: both fail safe).
    #[serde(default)]
    pub service: Mode,
}

impl Modes {
    pub fn get(&self, class: Class) -> Mode {
        match class {
            Class::Apply => self.apply,
            Class::Restart => self.restart,
            Class::Service => self.service,
            Class::Access | Class::Critical => Mode::Ask,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    /// A person approved it and is running it now.
    Approved,
    /// It ran (by approval, or at once under `auto`). `job_id` names the job when there was one.
    Executed,
    Denied,
    Expired,
    /// Approved or auto, but the host refused or could not be reached. `result` says why.
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub host: String,
    pub class: Class,
    /// The exact typed operation that runs when approved.
    pub op: Operation,
    /// A validated one-line description of the operation.
    pub summary: String,
    /// What the agent said it is for. Untrusted text: show it escaped, never act on it.
    pub reason: String,
    pub requested_at: u64,
    pub expires_at: u64,
    pub state: State,
    #[serde(default)]
    pub decided_at: Option<u64>,
    /// Who decided: `app`, `cli` or `auto`.
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub job_id: Option<String>,
    #[serde(default)]
    pub result: String,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Book {
    #[serde(default)]
    pub modes: BTreeMap<String, Modes>,
    #[serde(default)]
    pub requests: Vec<Request>,
}

/// Which class an agent request is in, or `None` when agents may not ask for it at all (editing a policy, holding, resuming
/// or interrupting the queue, and every read, which needs no approval). For a service action this is the **lower bound from
/// the unit's name alone**: the gateway reads the unit from the host and files the request in the stricter of this and the
/// host's own answer (`ActionState.class`), because the host also knows aliases, owner rules and required services.
pub fn class_of(op: &Operation) -> Option<Class> {
    match op {
        Operation::Apply { .. } => Some(Class::Apply),
        Operation::Reboot { .. } | Operation::Shutdown { .. } => Some(Class::Restart),
        // The verdict's restart list is, by name, restart-class unless a unit on it is careful or protected. An empty list means
        // "everything the verdict calls restartable": the gateway reads the verdict and decides (`RestartServices []` is
        // otherwise a restart of Docker under `restart = auto`).
        Operation::RestartServices { units } => {
            let careful = units.iter().any(|u| crate::services::protection_by_name(u.as_str()).is_some());
            Some(if careful { Class::Critical } else { Class::Restart })
        }
        Operation::ServiceControl { unit, action } => {
            Some(crate::services::class_by_name(unit.as_str(), crate::services::ActionKey::from(*action)))
        }
        Operation::SetOverride { .. } | Operation::RemoveOverride { .. } => Some(Class::Critical),
        Operation::SetAccess { .. } | Operation::SetAccount { .. } => Some(Class::Access),
        _ => None,
    }
}

/// Whether the operation is one of the service manager's changes, which count toward the per-host caps.
fn is_service_change(op: &Operation) -> bool {
    matches!(op, Operation::ServiceControl { .. } | Operation::SetOverride { .. } | Operation::RemoveOverride { .. })
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("OVERSEER_CONFIG_DIR") {
        return PathBuf::from(d);
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(x).join("overseer");
    }
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(".config").join("overseer")
}

pub fn default_path() -> PathBuf {
    config_dir().join("approvals.json")
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || *c == ' ').take(MAX_REASON).collect::<String>().trim().to_string()
}

/// A request id: 48 random bits from the operating system's random source (the same call on every platform). It never
/// falls back to a fixed value: with no random source, the request is refused.
fn random_id() -> Result<String, String> {
    let mut b = [0u8; 6];
    getrandom::fill(&mut b).map_err(|e| format!("the system has no random source for a request id ({e})"))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[derive(Debug, Clone)]
pub struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_file(&self) -> Result<Book, String> {
        match std::fs::read_to_string(&self.path) {
            Ok(t) if t.trim().is_empty() => Ok(Book::default()),
            Ok(t) => serde_json::from_str(&t).map_err(|e| format!("approvals.json could not be read: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Read, change and write the book under an exclusive lock, so the app and the MCP server never overwrite each other.
    pub fn with<T>(&self, f: impl FnOnce(&mut Book) -> T) -> Result<T, String> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            crate::fsperm::private_dir(dir).ok();
        }
        let lock_path = self.path.with_extension("lock");
        let lock = crate::fsperm::create_private(std::fs::OpenOptions::new().create(true).truncate(false).write(true))
            .open(&lock_path)
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let mut book = self.read_file()?;
        let out = f(&mut book);
        let text = serde_json::to_string_pretty(&book).map_err(|e| e.to_string())?;
        // A read (or a change that changed nothing) leaves the file alone: no rewrite, no new modification time, and a
        // store the caller can only read still answers.
        if std::fs::read_to_string(&self.path).is_ok_and(|on_disk| on_disk == text) {
            return Ok(out);
        }
        let tmp = self.path.with_extension("tmp");
        {
            let mut t = crate::fsperm::create_private(std::fs::OpenOptions::new().create(true).truncate(true).write(true))
                .open(&tmp)
                .map_err(|e| e.to_string())?;
            t.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            t.sync_all().map_err(|e| e.to_string())?;
        }
        crate::fsperm::replace_file(&tmp, &self.path).map_err(|e| e.to_string())?;
        Ok(out)
    }

    /// The book, with requests that ran out of time marked `expired`.
    pub fn load(&self, now: u64) -> Result<Book, String> {
        self.with(|b| {
            expire(b, now);
            b.clone()
        })
    }

    pub fn mode(&self, host: &str, class: Class) -> Result<Mode, String> {
        self.with(|b| b.modes.get(host).copied().unwrap_or_default().get(class))
    }

    pub fn set_mode(&self, host: &str, class: Class, mode: Mode) -> Result<(), String> {
        if host.is_empty() || host.len() > 64 {
            return Err("unknown host".into());
        }
        if class == Class::Access {
            return Err("account and access changes always wait for a person; they have no auto mode".into());
        }
        if class == Class::Critical {
            return Err("critical changes (restarting a careful or guarded service, a settings override, anything on a required service) always wait for a person; they have no auto mode".into());
        }
        self.with(|b| {
            let m = b.modes.entry(host.to_string()).or_default();
            match class {
                Class::Apply => m.apply = mode,
                Class::Restart => m.restart = mode,
                Class::Service => m.service = mode,
                Class::Access | Class::Critical => {}
            }
            if *m == Modes::default() {
                b.modes.remove(host);
            }
        })
    }

    /// File a request in the class [`class_of`] gives it. An identical one already waiting is returned instead, so an agent
    /// cannot flood the list.
    pub fn submit(&self, host: &str, op: Operation, reason: &str, now: u64) -> Result<Request, String> {
        let class = class_of(&op).ok_or("agents may not ask for that operation")?;
        self.submit_in(host, op, class, reason, now)
    }

    /// File a request in an explicit class (the gateway's stricter answer for a service action). The class can only be as
    /// strict as, or stricter than, the one [`class_of`] gives: a caller cannot file a request in a lower one.
    pub fn submit_in(&self, host: &str, op: Operation, class: Class, reason: &str, now: u64) -> Result<Request, String> {
        let floor = class_of(&op).ok_or("agents may not ask for that operation")?;
        let class = floor.stricter(class);
        valid_host_name(host)?;
        self.with(|b| {
            expire(b, now);
            if let Some(r) = b.requests.iter().find(|r| r.state == State::Pending && r.host == host && r.op == op) {
                return Ok(r.clone());
            }
            if b.requests.iter().filter(|r| r.state == State::Pending).count() >= MAX_PENDING {
                return Err(format!("{MAX_PENDING} requests are already waiting; a person must decide some first"));
            }
            service_caps(b, host, &op, now, true)?;
            let r = Request {
                id: random_id()?,
                host: host.to_string(),
                class,
                summary: op.summary(),
                op,
                reason: clean(reason),
                requested_at: now,
                expires_at: now + EXPIRY_SECS,
                state: State::Pending,
                decided_at: None,
                decided_by: None,
                job_id: None,
                result: String::new(),
            };
            b.requests.push(r.clone());
            trim(b);
            Ok(r)
        })?
    }

    /// File a request that runs at once (`auto`): recorded as approved by `auto`, and the caller runs it.
    pub fn submit_auto(&self, host: &str, op: Operation, reason: &str, now: u64) -> Result<Request, String> {
        let class = class_of(&op).ok_or("agents may not ask for that operation")?;
        self.submit_auto_in(host, op, class, reason, now)
    }

    /// [`Store::submit_auto`] in an explicit class. Refused for a class that has no auto mode, so a `critical` request can
    /// never be recorded as run without a person.
    pub fn submit_auto_in(&self, host: &str, op: Operation, class: Class, reason: &str, now: u64) -> Result<Request, String> {
        let floor = class_of(&op).ok_or("agents may not ask for that operation")?;
        let class = floor.stricter(class);
        if !class.has_mode() {
            return Err("that request always waits for a person; it cannot run automatically".into());
        }
        valid_host_name(host)?;
        self.with(|b| {
            service_caps(b, host, &op, now, false)?;
            let r = Request {
                id: random_id()?,
                host: host.to_string(),
                class,
                summary: op.summary(),
                op,
                reason: clean(reason),
                requested_at: now,
                expires_at: now,
                state: State::Approved,
                decided_at: Some(now),
                decided_by: Some("auto".into()),
                job_id: None,
                result: String::new(),
            };
            b.requests.push(r.clone());
            trim(b);
            Ok(r)
        })?
    }

    /// Approve or deny a waiting request. Only the caller that sees `Approved` returned may run it; a second
    /// approval, or one after the request expired, is refused.
    pub fn decide(&self, id: &str, approve: bool, by: &str, now: u64) -> Result<Request, String> {
        self.with(|b| {
            expire(b, now);
            let r = b.requests.iter_mut().find(|r| r.id == id).ok_or("no such request")?;
            match r.state {
                State::Pending => {}
                State::Expired => return Err("that request expired; ask the agent to file it again".into()),
                _ => return Err("that request was already decided".into()),
            }
            r.state = if approve { State::Approved } else { State::Denied };
            r.decided_at = Some(now);
            r.decided_by = Some(by.to_string());
            Ok(r.clone())
        })?
    }

    /// Record what happened when an approved (or auto) request was run.
    pub fn record_result(&self, id: &str, outcome: Result<Option<String>, String>) -> Result<(), String> {
        self.with(|b| {
            if let Some(r) = b.requests.iter_mut().find(|r| r.id == id && r.state == State::Approved) {
                match outcome {
                    Ok(job) => {
                        r.state = State::Executed;
                        r.job_id = job;
                    }
                    Err(why) => {
                        r.state = State::Failed;
                        r.result = clean(&why);
                    }
                }
            }
        })
    }

    pub fn get(&self, id: &str, now: u64) -> Result<Option<Request>, String> {
        Ok(self.load(now)?.requests.into_iter().find(|r| r.id == id))
    }
}

/// A host name the request book will hold: non-empty and at most 64 bytes.
fn valid_host_name(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > 64 {
        return Err("unknown host".into());
    }
    Ok(())
}

/// The per-host limits on service requests: how many may wait for one host (only for requests that wait), and how many may be
/// filed for one host in a minute (waiting or automatic alike).
fn service_caps(b: &Book, host: &str, op: &Operation, now: u64, waits: bool) -> Result<(), String> {
    if !is_service_change(op) {
        return Ok(());
    }
    if waits
        && b.requests.iter().filter(|r| r.state == State::Pending && r.host == host && is_service_change(&r.op)).count()
            >= MAX_PENDING_SERVICE_PER_HOST
    {
        return Err(format!(
            "{MAX_PENDING_SERVICE_PER_HOST} service requests are already waiting for this host; a person must decide some first"
        ));
    }
    if b.requests.iter().filter(|r| r.host == host && is_service_change(&r.op) && now < r.requested_at.saturating_add(60)).count()
        >= MAX_SERVICE_PER_MINUTE
    {
        return Err(format!("more than {MAX_SERVICE_PER_MINUTE} service requests for this host in a minute; wait a little"));
    }
    Ok(())
}

fn expire(b: &mut Book, now: u64) {
    for r in b.requests.iter_mut().filter(|r| r.state == State::Pending && now >= r.expires_at) {
        r.state = State::Expired;
    }
}

fn trim(b: &mut Book) {
    if b.requests.len() > MAX_KEPT {
        // Drop the oldest finished ones first; waiting requests stay.
        let mut excess = b.requests.len() - MAX_KEPT;
        b.requests.retain(|r| {
            if excess > 0 && !matches!(r.state, State::Pending | State::Approved) {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApplyScope, ServiceAction};

    fn store() -> (tempfile::TempDir, Store) {
        let d = tempfile::tempdir().unwrap();
        let s = Store::new(d.path().join("approvals.json"));
        (d, s)
    }
    fn apply() -> Operation {
        Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }
    }

    #[test]
    fn a_host_name_the_book_cannot_hold_is_refused_for_waiting_and_automatic_requests_alike() {
        let (_d, s) = store();
        for host in ["", &"h".repeat(65)] {
            assert!(s.submit(host, apply(), "r", 1).is_err());
            assert!(s.submit_auto(host, apply(), "r", 1).is_err());
        }
        assert!(s.submit_auto("builder", apply(), "r", 1).is_ok());
    }

    #[test]
    fn only_changes_that_need_approval_have_a_class_and_nothing_else_may_be_asked_for() {
        assert_eq!(class_of(&apply()), Some(Class::Apply));
        assert_eq!(class_of(&Operation::Reboot { verdict_id: "v".into() }), Some(Class::Restart));
        assert_eq!(class_of(&Operation::Shutdown { host: "h".into() }), Some(Class::Restart));
        for op in [
            Operation::Status {},
            Operation::Plan { options: Default::default() },
            Operation::Hold {},
            Operation::Resume {},
            Operation::Interrupt {},
            Operation::GetPolicy {},
        ] {
            assert_eq!(class_of(&op), None, "{op:?}");
        }
        let _ = ServiceAction::Restart;
    }

    #[test]
    fn account_and_access_changes_always_ask_and_can_never_be_made_automatic() {
        let set = Operation::SetAccess { users: vec!["alice".into()], groups: vec![] };
        let switch = Operation::SetAccount { account: overseer_proto_account_spec() };
        assert_eq!(class_of(&set), Some(Class::Access));
        assert_eq!(class_of(&switch), Some(Class::Access));
        let (_d, s) = store();
        assert_eq!(s.mode("a", Class::Access).unwrap(), Mode::Ask);
        assert!(s.set_mode("a", Class::Access, Mode::Auto).is_err());
        assert_eq!(s.mode("a", Class::Access).unwrap(), Mode::Ask);
    }

    fn overseer_proto_account_spec() -> crate::AccountSpec {
        crate::AccountSpec::Create { name: "overseer".into() }
    }

    #[test]
    fn modes_default_to_ask_and_a_default_entry_is_not_kept() {
        let (_d, s) = store();
        assert_eq!(s.mode("a", Class::Apply).unwrap(), Mode::Ask);
        s.set_mode("a", Class::Apply, Mode::Auto).unwrap();
        assert_eq!(s.mode("a", Class::Apply).unwrap(), Mode::Auto);
        assert_eq!(s.mode("a", Class::Restart).unwrap(), Mode::Ask, "the other class is untouched");
        s.set_mode("a", Class::Apply, Mode::Ask).unwrap();
        assert!(s.load(0).unwrap().modes.is_empty());
    }

    #[test]
    fn reading_does_not_rewrite_the_file() {
        let (_d, s) = store();
        s.set_mode("a", Class::Apply, Mode::Auto).unwrap();
        let path = s.path.clone();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert_eq!(s.mode("a", Class::Apply).unwrap(), Mode::Auto);
        s.load(0).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), before, "a read must not rewrite the book");
    }

    #[test]
    fn a_request_waits_is_approved_once_and_records_its_result() {
        let (_d, s) = store();
        let r = s.submit("a", apply(), "weekly\nupdate\u{7}", 100).unwrap();
        assert_eq!((r.state, r.reason.as_str(), r.expires_at), (State::Pending, "weeklyupdate", 100 + EXPIRY_SECS));
        let again = s.submit("a", apply(), "different words", 110).unwrap();
        assert_eq!(again.id, r.id, "an identical waiting request is not filed twice");
        let ok = s.decide(&r.id, true, "app", 120).unwrap();
        assert_eq!((ok.state, ok.decided_by.as_deref()), (State::Approved, Some("app")));
        assert!(s.decide(&r.id, true, "app", 121).unwrap_err().contains("already decided"), "a second approval must not run it twice");
        s.record_result(&r.id, Ok(Some("J1".into()))).unwrap();
        let done = s.get(&r.id, 130).unwrap().unwrap();
        assert_eq!((done.state, done.job_id.as_deref()), (State::Executed, Some("J1")));
    }

    #[test]
    fn denied_expired_and_failed_requests_say_so() {
        let (_d, s) = store();
        let a = s.submit("a", apply(), "", 0).unwrap();
        assert_eq!(s.decide(&a.id, false, "cli", 5).unwrap().state, State::Denied);
        let b = s.submit("b", apply(), "", 0).unwrap();
        let why = s.decide(&b.id, true, "app", EXPIRY_SECS).unwrap_err();
        assert!(why.contains("expired"), "decide said: {why}");
        assert_eq!(s.get(&b.id, EXPIRY_SECS).unwrap().unwrap().state, State::Expired);
        let c = s.submit("c", apply(), "", 0).unwrap();
        s.decide(&c.id, true, "app", 1).unwrap();
        s.record_result(&c.id, Err("the host refused".into())).unwrap();
        let c = s.get(&c.id, 2).unwrap().unwrap();
        assert_eq!((c.state, c.result.as_str()), (State::Failed, "the host refused"));
        assert!(s.decide("nope", true, "app", 0).unwrap_err().contains("no such request"));
    }

    #[test]
    fn request_ids_are_random_and_never_a_fixed_value() {
        let ids: Vec<String> = (0..20).map(|_| random_id().unwrap()).collect();
        assert!(ids.iter().all(|i| i.len() == 12 && i.chars().all(|c| c.is_ascii_hexdigit())));
        assert!(ids.iter().all(|i| i != "000000000000"), "a failed random source must not yield a fixed id");
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), ids.len(), "20 draws of 48 bits do not collide");
    }

    #[test]
    fn an_auto_request_is_recorded_as_approved_by_auto() {
        let (_d, s) = store();
        let r = s.submit_auto("a", apply(), "x", 50).unwrap();
        assert_eq!((r.state, r.decided_by.as_deref()), (State::Approved, Some("auto")));
        s.record_result(&r.id, Ok(None)).unwrap();
        assert_eq!(s.get(&r.id, 60).unwrap().unwrap().state, State::Executed);
    }

    #[test]
    fn an_operation_agents_may_not_ask_for_is_refused_and_the_list_is_bounded() {
        let (_d, s) = store();
        assert!(s.submit("a", Operation::Hold {}, "", 0).is_err());
        for i in 0..MAX_PENDING {
            s.submit(&format!("h{i}"), apply(), "", 0).unwrap();
        }
        assert!(s.submit("one-more", apply(), "", 0).unwrap_err().contains("already waiting"));
    }

    fn svc(unit: &str, action: ServiceAction) -> Operation {
        Operation::ServiceControl { unit: crate::ControllableUnit::new(unit).unwrap(), action }
    }

    #[test]
    fn service_actions_are_filed_in_the_restart_service_or_critical_class_by_what_they_touch() {
        use ServiceAction::*;
        for a in [Start, Restart, Reload, ResetFailed] {
            assert_eq!(class_of(&svc("cups.service", a)), Some(Class::Restart), "{a:?}");
        }
        for a in [Stop, Enable, EnableNow, Disable, DisableNow] {
            assert_eq!(class_of(&svc("cups.service", a)), Some(Class::Service), "{a:?}");
            assert_eq!(class_of(&svc("docker.service", a)), Some(Class::Critical), "{a:?}: a careful unit");
        }
        assert_eq!(class_of(&svc("docker.service", Restart)), Some(Class::Critical));
        assert_eq!(class_of(&svc("ssh.service", Restart)), Some(Class::Critical), "the guarded restart");
        assert_eq!(class_of(&svc("docker.service", Start)), Some(Class::Restart));
        let set = Operation::SetOverride {
            unit: crate::ControllableUnit::new("cups.service").unwrap(),
            settings: vec![crate::UnitSetting::new(crate::SettingSection::Service, "Nice", "5").unwrap()],
        };
        assert_eq!(class_of(&set), Some(Class::Critical));
        assert_eq!(
            class_of(&Operation::RemoveOverride { unit: crate::ControllableUnit::new("cups.service").unwrap() }),
            Some(Class::Critical)
        );
        // the verdict's restart list is critical when a unit on it is careful (and the empty list is expanded by the gateway)
        let units = |l: &[&str]| Operation::RestartServices { units: l.iter().map(|u| crate::UnitName::new(*u).unwrap()).collect() };
        assert_eq!(class_of(&units(&["cups.service"])), Some(Class::Restart));
        assert_eq!(class_of(&units(&["cups.service", "docker.service"])), Some(Class::Critical));
        assert_eq!(class_of(&units(&[])), Some(Class::Restart));
        // the policy (so the owner's protection rules) is never an agent request
        assert_eq!(class_of(&Operation::GetPolicy {}), None);
    }

    #[test]
    fn critical_has_no_auto_mode_and_service_has_its_own_and_an_older_book_reads_as_ask() {
        let (_d, s) = store();
        assert!(s.set_mode("a", Class::Critical, Mode::Auto).unwrap_err().contains("no auto mode"));
        assert_eq!(s.mode("a", Class::Critical).unwrap(), Mode::Ask);
        // a host set to `restart = auto` before the service class existed: stop and disable now wait for a person
        std::fs::write(s.path(), r#"{"modes":{"a":{"apply":"ask","restart":"auto"}},"requests":[]}"#).unwrap();
        assert_eq!(s.mode("a", Class::Restart).unwrap(), Mode::Auto);
        assert_eq!(s.mode("a", Class::Service).unwrap(), Mode::Ask, "the tightening: service changes ask until chosen");
        s.set_mode("a", Class::Service, Mode::Auto).unwrap();
        assert_eq!((s.mode("a", Class::Service).unwrap(), s.mode("a", Class::Restart).unwrap()), (Mode::Auto, Mode::Auto));
        s.set_mode("a", Class::Restart, Mode::Ask).unwrap();
        s.set_mode("a", Class::Service, Mode::Ask).unwrap();
        assert!(s.load(0).unwrap().modes.is_empty());
        // an `auto` record of a critical request is refused outright
        let set = Operation::RemoveOverride { unit: crate::ControllableUnit::new("cups.service").unwrap() };
        assert!(s.submit_auto("a", set, "x", 0).unwrap_err().contains("always waits for a person"));
    }

    #[test]
    fn a_request_can_be_filed_in_a_stricter_class_but_never_a_looser_one() {
        let (_d, s) = store();
        let r = s.submit_in("a", svc("cups.service", ServiceAction::Stop), Class::Critical, "", 0).unwrap();
        assert_eq!(r.class, Class::Critical, "the host knows the unit is required: the stricter class stands");
        let r = s.submit_in("a", svc("docker.service", ServiceAction::Stop), Class::Restart, "", 0).unwrap();
        assert_eq!(r.class, Class::Critical, "a caller cannot file a careful unit in a looser class");
    }

    #[test]
    fn one_agent_cannot_fill_a_hosts_list_or_flood_it() {
        let (_d, s) = store();
        for i in 0..MAX_PENDING_SERVICE_PER_HOST {
            s.submit("a", svc(format!("u{i}.service").as_str(), ServiceAction::Restart), "", i as u64 * 5).unwrap();
        }
        let err = s.submit("a", svc("one-more.service", ServiceAction::Restart), "", 100).unwrap_err();
        assert!(err.contains("already waiting for this host"), "{err}");
        // another host is not affected, and an apply request is not a service request
        s.submit("b", svc("u.service", ServiceAction::Restart), "", 100).unwrap();
        s.submit("a", apply(), "", 100).unwrap();
        // a decided request frees a place
        let first = s.load(100).unwrap().requests[0].id.clone();
        s.decide(&first, false, "app", 101).unwrap();
        s.submit("a", svc("one-more.service", ServiceAction::Restart), "", 102).unwrap();
    }

    #[test]
    fn at_most_twenty_service_requests_for_a_host_in_a_minute_automatic_ones_included() {
        let (_d, s) = store();
        for i in 0..MAX_SERVICE_PER_MINUTE {
            s.submit_auto("a", svc(&format!("u{i}.service"), ServiceAction::Start), "", 1_000).unwrap();
        }
        let err = s.submit_auto("a", svc("late.service", ServiceAction::Start), "", 1_030).unwrap_err();
        assert!(err.contains("in a minute"), "{err}");
        assert!(s.submit("a", svc("late.service", ServiceAction::Start), "", 1_030).unwrap_err().contains("in a minute"));
        // a minute later it is allowed again, and another host was never affected
        s.submit_auto("a", svc("late.service", ServiceAction::Start), "", 1_061).unwrap();
        s.submit_auto("b", svc("u.service", ServiceAction::Start), "", 1_030).unwrap();
    }

    #[test]
    fn the_book_is_private_and_survives_a_second_store_on_the_same_file() {
        let (d, s) = store();
        s.set_mode("a", Class::Restart, Mode::Auto).unwrap();
        if cfg!(unix) {
            assert_eq!(crate::fsperm::mode_bits(d.path().join("approvals.json")), Some(0o600));
        }
        assert_eq!(Store::new(d.path().join("approvals.json")).mode("a", Class::Restart).unwrap(), Mode::Auto);
    }

    #[test]
    fn many_writers_at_once_do_not_lose_requests() {
        let (d, _s) = store();
        let path = d.path().join("approvals.json");
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let p = path.clone();
                std::thread::spawn(move || {
                    let s = Store::new(p);
                    for j in 0..5 {
                        s.submit(&format!("h{i}-{j}"), Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }, "", 0)
                            .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(Store::new(path).load(0).unwrap().requests.len(), 40);
    }
}

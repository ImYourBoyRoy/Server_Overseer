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
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// A request not decided within this long is no longer approvable.
pub const EXPIRY_SECS: u64 = 30 * 60;
/// At most this many requests wait at once, and this many are kept in all.
pub const MAX_PENDING: usize = 50;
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
    Restart,
    /// Who may call the daemon and which account it runs as. Always asks a person: there is no auto mode for it.
    Access,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Modes {
    #[serde(default)]
    pub apply: Mode,
    #[serde(default)]
    pub restart: Mode,
}

impl Modes {
    pub fn get(&self, class: Class) -> Mode {
        match class {
            Class::Apply => self.apply,
            Class::Restart => self.restart,
            Class::Access => Mode::Ask,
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

/// Which class an agent request is in, or `None` when agents may not ask for it at all (editing a policy or an
/// override, holding, resuming or interrupting the queue, and every read, which needs no approval).
pub fn class_of(op: &Operation) -> Option<Class> {
    match op {
        Operation::Apply { .. } => Some(Class::Apply),
        Operation::RestartServices { .. } | Operation::Reboot { .. } | Operation::Shutdown { .. } | Operation::ServiceControl { .. } => {
            Some(Class::Restart)
        }
        Operation::SetAccess { .. } | Operation::SetAccount { .. } => Some(Class::Access),
        _ => None,
    }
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

fn random_id() -> String {
    let mut b = [0u8; 6];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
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
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).ok();
        }
        let lock_path = self.path.with_extension("lock");
        let lock =
            std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(&lock_path).map_err(|e| e.to_string())?;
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
            let mut t =
                std::fs::OpenOptions::new().create(true).truncate(true).write(true).mode(0o600).open(&tmp).map_err(|e| e.to_string())?;
            t.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            t.sync_all().map_err(|e| e.to_string())?;
        }
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())?;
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
        self.with(|b| {
            let m = b.modes.entry(host.to_string()).or_default();
            match class {
                Class::Apply => m.apply = mode,
                Class::Restart => m.restart = mode,
                Class::Access => {}
            }
            if *m == Modes::default() {
                b.modes.remove(host);
            }
        })
    }

    /// File a request. An identical one already waiting is returned instead, so an agent cannot flood the list.
    pub fn submit(&self, host: &str, op: Operation, reason: &str, now: u64) -> Result<Request, String> {
        let class = class_of(&op).ok_or("agents may not ask for that operation")?;
        if host.is_empty() || host.len() > 64 {
            return Err("unknown host".into());
        }
        self.with(|b| {
            expire(b, now);
            if let Some(r) = b.requests.iter().find(|r| r.state == State::Pending && r.host == host && r.op == op) {
                return Ok(r.clone());
            }
            if b.requests.iter().filter(|r| r.state == State::Pending).count() >= MAX_PENDING {
                return Err(format!("{MAX_PENDING} requests are already waiting; a person must decide some first"));
            }
            let r = Request {
                id: random_id(),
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
        self.with(|b| {
            let r = Request {
                id: random_id(),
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
            r
        })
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
        assert!(s.decide(&b.id, true, "app", EXPIRY_SECS).unwrap_err().contains("expired"));
        assert_eq!(s.get(&b.id, EXPIRY_SECS).unwrap().unwrap().state, State::Expired);
        let c = s.submit("c", apply(), "", 0).unwrap();
        s.decide(&c.id, true, "app", 1).unwrap();
        s.record_result(&c.id, Err("the host refused".into())).unwrap();
        let c = s.get(&c.id, 2).unwrap().unwrap();
        assert_eq!((c.state, c.result.as_str()), (State::Failed, "the host refused"));
        assert!(s.decide("nope", true, "app", 0).unwrap_err().contains("no such request"));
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

    #[test]
    fn the_book_is_private_and_survives_a_second_store_on_the_same_file() {
        let (d, s) = store();
        s.set_mode("a", Class::Restart, Mode::Auto).unwrap();
        assert_eq!(std::fs::metadata(d.path().join("approvals.json")).unwrap().permissions().mode() & 0o777, 0o600);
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

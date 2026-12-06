//! Changing who may call the daemon, and which account it runs as.
//!
//! * **Access** (`SetAccess`) rewrites the access lists in the install record. The daemon reads that record on every
//!   connection, so the change is immediate and nothing restarts. A request that would remove the caller's own access
//!   is refused.
//! * **Account** (`SetAccount`) points both services at another account. An existing account is only named, never
//!   changed. A new account is created only because the caller asked for `create`, and only if neither the user nor a
//!   group of that name exists. The old account is left alone (and recorded as "previous"). The services restart a few
//!   seconds after the reply, and if the daemon does not come back within the time limit the executor, restarting under
//!   the new units, puts the old units and record back and says so in the status.
//!
//! Nothing here runs text a client sent: the only programs are the configured account tools, `systemd-run`, `systemctl`,
//! and the arguments are validated names.

use super::{Executor, Failure, fail, internal, lock};
use crate::run;
use nix::unistd::{Group, User};
use overseer_proto::account::{MAX_ACCESS, valid_account_name};
use overseer_proto::{AccountInfo, AccountSpec, ErrorCode, Reply};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const UNITS: [&str; 2] = ["overseerd.service", "overseer-exec.service"];

/// What a switch needs to undo itself: the text of everything it replaced.
#[derive(Serialize, Deserialize)]
struct Pending {
    to: String,
    at: u64,
    /// `(unit file name, previous text)`; `None` means the file did not exist.
    units: Vec<(String, Option<String>)>,
    record: Option<String>,
}

fn write_atomic(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

fn dedupe(names: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in names {
        if !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// Whether `user` would be allowed by these lists (root always is).
fn admitted(user: &str, users: &[String], groups: &[String]) -> bool {
    if user == "root" || users.iter().any(|u| u == user) {
        return true;
    }
    let Some(u) = User::from_name(user).ok().flatten() else { return false };
    groups.iter().any(|g| Group::from_name(g).ok().flatten().is_some_and(|g| g.gid == u.gid || g.mem.iter().any(|m| m == user)))
}

/// Fill a unit template. Who may call the daemon is read from the install record, so a later access change needs no unit edit.
fn render(template: &str, user: &str, group: &str, record: &Path) -> Result<String, String> {
    let text = template
        .replace("@RUN_USER@", user)
        .replace("@RUN_GROUP@", group)
        .replace("@ALLOW_ARGS@", &format!(" --access-file {}", record.display()));
    if text.contains("@RUN_") || text.contains("@ALLOW_") {
        return Err("the unit template has a placeholder this version does not know".into());
    }
    Ok(text)
}

impl Executor {
    fn switch_dir(&self) -> PathBuf {
        self.cfg.state_dir.join("account-switch")
    }
    fn pending_path(&self) -> PathBuf {
        self.switch_dir().join("pending.json")
    }
    fn note_path(&self) -> PathBuf {
        self.switch_dir().join("note")
    }

    pub(super) fn account_info(&self) -> Option<AccountInfo> {
        crate::account::account_info(&self.cfg.allowed_uids, &self.cfg.account_record, &self.note_path())
    }

    /// The record as a JSON object (an empty one if there is none yet).
    fn record_value(&self) -> Map<String, Value> {
        std::fs::read_to_string(&self.cfg.account_record)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| if let Value::Object(m) = v { Some(m) } else { None })
            .unwrap_or_default()
    }

    /// One line, so the installer's plain-text readers keep working.
    fn write_record(&self, rec: &Map<String, Value>) -> std::io::Result<()> {
        if let Some(dir) = self.cfg.account_record.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_atomic(&self.cfg.account_record, &format!("{}\n", Value::Object(rec.clone())), 0o644)
    }

    /// The account the daemon runs as now: user and primary group names.
    fn current_account(&self) -> Option<(String, String)> {
        let uid = self.cfg.allowed_uids.iter().copied().find(|u| *u != 0)?;
        let user = User::from_uid(nix::unistd::Uid::from_raw(uid)).ok().flatten()?;
        let group = Group::from_gid(user.gid).ok().flatten().map(|g| g.name)?;
        Some((user.name, group))
    }

    // ---- who may call -------------------------------------------------------------------------------------------

    pub(super) fn set_access(&self, who: &str, users: Vec<String>, groups: Vec<String>) -> Result<Reply, Failure> {
        let users: Vec<String> = dedupe(users).into_iter().filter(|u| u != "root").collect();
        let groups = dedupe(groups);
        if users.len() > MAX_ACCESS || groups.len() > MAX_ACCESS {
            return Err(fail(ErrorCode::Invalid, "too many names in the access list"));
        }
        for u in &users {
            if !valid_account_name(u) || User::from_name(u).ok().flatten().is_none() {
                return Err(fail(ErrorCode::Refused, format!("there is no user {u:?} on this host; nothing was changed")));
            }
        }
        for g in &groups {
            if !valid_account_name(g) || Group::from_name(g).ok().flatten().is_none() {
                return Err(fail(ErrorCode::Refused, format!("there is no group {g:?} on this host; nothing was changed")));
            }
        }
        if !admitted(who, &users, &groups) {
            return Err(fail(
                ErrorCode::Refused,
                format!("this would remove your own access ({who}); add yourself or one of your groups first. Nothing was changed."),
            ));
        }
        let mut rec = self.record_value();
        if !rec.contains_key("account")
            && let Some((user, group)) = self.current_account()
        {
            // A host installed before records existed: say what is running, and that its origin is not known.
            rec.insert("schema".into(), json!(1));
            rec.insert(
                "account".into(),
                json!({ "user": user, "group": group, "mode": "unknown", "user_created": false, "group_created": false }),
            );
        }
        rec.insert("access".into(), json!({ "users": users, "groups": groups }));
        let revision = rec.get("access_revision").and_then(Value::as_u64).unwrap_or(0) + 1;
        rec.insert("access_revision".into(), json!(revision));
        self.write_record(&rec).map_err(internal)?;
        eprintln!("overseer-exec: {who} set who may call the daemon: users {users:?} groups {groups:?}");
        let account = self.account_info().ok_or_else(|| internal("the account the daemon runs as is not known"))?;
        Ok(Reply::Account { account: Box::new(account) })
    }

    // ---- which account ------------------------------------------------------------------------------------------

    pub(super) async fn set_account(self: &Arc<Self>, who: &str, spec: AccountSpec) -> Result<Reply, Failure> {
        {
            let inner = lock(&self.inner);
            if inner.draining {
                return Err(fail(ErrorCode::Unavailable, "the executor is shutting down"));
            }
            if inner.running.is_some() {
                return Err(fail(ErrorCode::Busy, "a job is running; the daemon restarts during a switch, so wait for it to finish"));
            }
        }
        if self.pending_path().exists() {
            return Err(fail(ErrorCode::Busy, "an account switch is still being checked; try again in a minute"));
        }
        let (old_user, _old_group) =
            self.current_account().ok_or_else(|| fail(ErrorCode::Unavailable, "the account the daemon runs as is not known"))?;
        if spec.name() == old_user {
            return Err(fail(ErrorCode::Refused, format!("the daemon already runs as {old_user}")));
        }
        let templates = self.read_templates()?;

        // The target. Nothing is created until everything that can be checked first has been.
        let (user, group, mode, creating) = match &spec {
            AccountSpec::Existing { user } => {
                let u = User::from_name(user)
                    .ok()
                    .flatten()
                    .ok_or_else(|| fail(ErrorCode::Refused, format!("there is no user {user:?} on this host; nothing was changed")))?;
                if u.uid.as_raw() == 0 {
                    return Err(fail(ErrorCode::Refused, "the daemon must not run as root"));
                }
                let g = Group::from_gid(u.gid).ok().flatten().map(|g| g.name).filter(|g| valid_account_name(g)).ok_or_else(|| {
                    fail(ErrorCode::Refused, format!("the primary group of {user} has no name this tool will use; nothing was changed"))
                })?;
                (user.clone(), g, "existing", false)
            }
            AccountSpec::Create { name } => {
                if User::from_name(name).ok().flatten().is_some() {
                    return Err(fail(
                        ErrorCode::Refused,
                        format!(
                            "{name:?} already exists and Overseer did not make it here; choose \"existing\" to run as it, or another name"
                        ),
                    ));
                }
                if Group::from_name(name).ok().flatten().is_some() {
                    return Err(fail(ErrorCode::Refused, format!("a group called {name:?} already exists; choose another name")));
                }
                (name.clone(), name.clone(), "created", true)
            }
        };

        // Take the text of everything this will replace, so a failure (now or after the restart) can put it back.
        let unit_path = |n: &str| self.cfg.unit_dir.join(n);
        let pending = Pending {
            to: user.clone(),
            at: crate::store::now(),
            units: UNITS.iter().map(|n| (n.to_string(), std::fs::read_to_string(unit_path(n)).ok())).collect(),
            record: std::fs::read_to_string(&self.cfg.account_record).ok(),
        };
        std::fs::create_dir_all(self.switch_dir()).map_err(internal)?;
        write_atomic(&self.pending_path(), &serde_json::to_string(&pending).map_err(internal)?, 0o600).map_err(internal)?;
        let _ = std::fs::remove_file(self.note_path());

        if creating {
            self.create_account(&user).await.inspect_err(|_| {
                let _ = std::fs::remove_file(self.pending_path());
            })?;
        }

        let apply = async {
            for (name, template) in &templates {
                let text = render(template, &user, &group, &self.cfg.account_record)?;
                write_atomic(&unit_path(name), &text, 0o644).map_err(|e| format!("could not write {name}: {e}"))?;
            }
            let mut rec = self.record_value();
            let was = rec.get("account").and_then(|a| a.get("mode")).and_then(Value::as_str).unwrap_or("unknown").to_string();
            rec.insert("schema".into(), json!(1));
            rec.insert(
                "account".into(),
                json!({ "user": user, "group": group, "mode": mode, "user_created": creating, "group_created": creating }),
            );
            rec.insert("previous_account".into(), json!(old_user));
            rec.insert("previous_origin".into(), json!(was));
            rec.insert("switched_at".into(), json!(crate::store::now()));
            self.write_record(&rec).map_err(|e| format!("could not write the install record: {e}"))?;
            self.reload().await?;
            let cfg = &self.cfg;
            let args: Vec<String> = [
                format!("--on-active={}", cfg.account.restart_delay.as_secs().max(1)),
                "--unit=overseer-account-switch".into(),
                "--collect".into(),
                cfg.systemctl.display().to_string(),
                "restart".into(),
                "overseerd.service".into(),
                "overseer-exec.service".into(),
            ]
            .into();
            let out = run::capture(&cfg.account.systemd_run, &args, Duration::from_secs(30)).await?;
            if out.code != 0 {
                return Err(format!("could not schedule the restart: {}", super::first_line(&out.stderr)));
            }
            Ok::<(), String>(())
        }
        .await;
        if let Err(m) = apply {
            self.restore_switch(&pending).await;
            let _ = std::fs::remove_file(self.pending_path());
            return Err(fail(
                ErrorCode::Refused,
                format!(
                    "{m}. The units and the install record were put back{}",
                    if creating { "; the new account was left in place" } else { "" }
                ),
            ));
        }
        eprintln!("overseer-exec: {who} switched the daemon from {old_user} to {user} ({mode}); the services restart shortly");
        Ok(Reply::Switching { user, restart_in_secs: self.cfg.account.restart_delay.as_secs().max(1) as u32 })
    }

    fn read_templates(&self) -> Result<Vec<(String, String)>, Failure> {
        UNITS
            .iter()
            .map(|n| {
                let p = self.cfg.account.template_dir.join(format!("{n}.in"));
                std::fs::read_to_string(&p).map(|t| (n.to_string(), t)).map_err(|_| {
                    fail(
                        ErrorCode::Unavailable,
                        format!("{} is missing; install this version of Overseer once (its installer keeps the unit templates) before switching accounts", p.display()),
                    )
                })
            })
            .collect()
    }

    /// `groupadd`, then `useradd`: a dedicated system account with no login and no home. If the second fails the group
    /// made a moment ago is removed again.
    async fn create_account(&self, name: &str) -> Result<(), Failure> {
        let a = &self.cfg.account;
        let g = run::capture(&a.groupadd, &["--system".into(), name.to_string()], Duration::from_secs(30)).await.map_err(internal)?;
        if g.code != 0 {
            return Err(fail(ErrorCode::Refused, format!("could not create the group {name}: {}", super::first_line(&g.stderr))));
        }
        let args: Vec<String> =
            ["--system", "--gid", name, "--home-dir", "/nonexistent", "--no-create-home", "--shell", "/usr/sbin/nologin", name]
                .iter()
                .map(|s| s.to_string())
                .collect();
        let u = run::capture(&a.useradd, &args, Duration::from_secs(30)).await.map_err(internal)?;
        if u.code != 0 {
            let _ = run::capture(&a.groupdel, &[name.to_string()], Duration::from_secs(30)).await;
            return Err(fail(ErrorCode::Refused, format!("could not create the account {name}: {}", super::first_line(&u.stderr))));
        }
        Ok(())
    }

    /// Put the replaced files back, reload, and leave the services as they were.
    async fn restore_switch(&self, p: &Pending) {
        for (name, text) in &p.units {
            let path = self.cfg.unit_dir.join(name);
            match text {
                Some(t) => {
                    let _ = write_atomic(&path, t, 0o644);
                }
                None => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        match &p.record {
            Some(t) => {
                let _ = write_atomic(&self.cfg.account_record, t, 0o644);
            }
            None => {
                let _ = std::fs::remove_file(&self.cfg.account_record);
            }
        }
        let _ = self.reload().await;
    }

    /// Called once when the executor starts. After a switch the new executor is the first thing to run under the new
    /// units; it waits for the daemon to answer, then keeps the change. If the daemon does not come back in time it
    /// restores the old units and record, restarts the services, and leaves a note for the status.
    pub fn resume_account_switch(self: &Arc<Self>) {
        let Some(pending) = std::fs::read_to_string(self.pending_path()).ok().and_then(|t| serde_json::from_str::<Pending>(&t).ok()) else {
            return;
        };
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let started = Instant::now();
            loop {
                if this.daemon_is_back(&pending.to).await {
                    let _ = std::fs::remove_file(this.pending_path());
                    eprintln!("overseer-exec: the daemon is running as {}; the account switch is kept", pending.to);
                    return;
                }
                if started.elapsed() >= this.cfg.account.verify_within {
                    break;
                }
                tokio::time::sleep(this.cfg.account.verify_poll).await;
            }
            let note = format!(
                "The switch to the account {} was undone: the daemon did not answer within {} s, so the previous units and install record were restored.",
                pending.to,
                this.cfg.account.verify_within.as_secs()
            );
            eprintln!("overseer-exec: {note}");
            this.restore_switch(&pending).await;
            let _ = std::fs::remove_file(this.pending_path());
            let _ = write_atomic(&this.note_path(), &note, 0o644);
            let args: Vec<String> =
                ["--no-block", "restart", "overseerd.service", "overseer-exec.service"].iter().map(|s| s.to_string()).collect();
            let _ = run::capture(&this.cfg.systemctl, &args, Duration::from_secs(30)).await;
        });
    }

    /// The new daemon counts as back when its unit is active, its socket exists and the record names the new account.
    async fn daemon_is_back(&self, user: &str) -> bool {
        let named = self.record_value().get("account").and_then(|a| a.get("user")).and_then(Value::as_str) == Some(user);
        if !named || !self.cfg.account.daemon_socket.exists() {
            return false;
        }
        let args: Vec<String> = ["is-active", "--quiet", "overseerd.service"].iter().map(|s| s.to_string()).collect();
        run::capture(&self.cfg.systemctl, &args, Duration::from_secs(15)).await.is_ok_and(|o| o.code == 0)
    }
}

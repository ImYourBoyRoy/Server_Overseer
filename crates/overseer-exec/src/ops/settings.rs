//! A device's update settings: the block this tool owns in the host's fleet policy file (how every run behaves, and
//! which applications are locked at their installed version).
//!
//! The file is root's. A change is refused unless the file is owned by the trusted uid and writable by no one else,
//! quotes the revision it read, leaves the whole file parsing as a policy, and finds no job running. New locks are
//! applied with `apt-mark hold` and released ones with `apt-mark unhold` before the file is replaced, and every mark
//! is undone if a later step fails, so the file and the package manager do not disagree after a failure.
//!
//! The whole change has a bounded time (`SettingsLimits`, 550 s worst case against the daemon's 600 s): planning, the
//! marks together, and the undo each have their own budget, and a change that runs out is refused and undone.

use super::{Executor, Failure, fail, first_line, internal, lock};
use crate::run;
use overseer_engine::settings as block;
use overseer_engine::{EngineError, utc_timestamp};
use overseer_proto::{ErrorCode, PackageLock, PackageName, Reply, UpdateSettings};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const KEEP_BACKUPS: usize = 20;

/// Clears `settings_busy` when dropped, whatever way the change ended.
struct SettingsBusy(Arc<Executor>);

impl Drop for SettingsBusy {
    fn drop(&mut self) {
        lock(&self.0.inner).settings_busy = false;
    }
}

/// A total time shared by several calls: each gets its own limit or what is left, whichever is smaller.
struct Budget {
    end: Instant,
}

impl Budget {
    fn new(total: Duration) -> Self {
        Self { end: Instant::now() + total }
    }

    /// The time the next call may take, or `None` when the budget is already spent.
    fn slice(&self, per_call: Duration) -> Option<Duration> {
        let left = self.end.saturating_duration_since(Instant::now());
        (!left.is_zero()).then(|| left.min(per_call))
    }
}

/// What a change works out before anything is touched.
struct Change {
    text: String,
    hold: Vec<String>,
    unhold: Vec<String>,
}

impl Executor {
    fn read_policy_file(&self) -> Result<Option<String>, Failure> {
        match std::fs::read_to_string(&self.cfg.policy_file) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(fail(ErrorCode::Unavailable, format!("cannot read the policy file {}: {e}", self.cfg.policy_file.display()))),
        }
    }

    /// Can this daemon rewrite the file, and if not, why not.
    fn policy_file_problem(&self) -> Option<String> {
        let p = &self.cfg.policy_file;
        match std::fs::symlink_metadata(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(format!("cannot look at {}: {e}", p.display())),
            Ok(m) if !m.file_type().is_file() => {
                Some(format!("{} is not a plain file (a link or a directory), so it is left alone", p.display()))
            }
            Ok(m) if m.uid() != self.cfg.hook_uid || m.permissions().mode() & 0o022 != 0 => {
                Some(format!("{} is not owned by the trusted account or can be written by others, so it is not changed here", p.display()))
            }
            Ok(_) => None,
        }
    }

    pub(super) async fn get_update_settings(&self) -> Result<Reply, Failure> {
        let text = self.read_policy_file()?;
        let problem = self.policy_file_problem();
        let (path, writable, note) = (self.cfg.policy_file.to_string_lossy().into_owned(), problem.is_none(), problem.unwrap_or_default());
        let info = self
            .native("update settings", move |e| {
                block::describe(e.host().as_ref(), &path, text.as_deref(), writable, &note).map_err(EngineError::Policy)
            })
            .await?;
        Ok(Reply::UpdateSettings { info })
    }

    pub(super) async fn get_package_states(&self, names: Vec<PackageName>) -> Result<Reply, Failure> {
        let states = self.native("package states", move |e| Ok(block::package_states(e.host().as_ref(), &names))).await?;
        Ok(Reply::PackageStates { states })
    }

    pub(super) async fn set_update_settings(self: &Arc<Self>, expect: String, settings: UpdateSettings) -> Result<Reply, Failure> {
        {
            let mut inner = lock(&self.inner);
            if inner.draining {
                return Err(fail(ErrorCode::Unavailable, "the executor is shutting down"));
            }
            if inner.running.is_some() {
                return Err(fail(ErrorCode::Busy, "a job is running; change the update settings when it has finished"));
            }
            if inner.settings_busy {
                return Err(fail(ErrorCode::Busy, "another change to the update settings is in progress"));
            }
            inner.settings_busy = true;
        }
        // A guard, not a plain reset after the call: if the change panics or the request is dropped part-way, the flag must
        // still clear, or every later settings change would be refused as "in progress" until the executor restarts.
        let _busy = SettingsBusy(Arc::clone(self));
        self.apply_settings_change(expect, settings).await
    }

    async fn apply_settings_change(self: &Arc<Self>, expect: String, settings: UpdateSettings) -> Result<Reply, Failure> {
        if let Some(why) = self.policy_file_problem() {
            return Err(fail(ErrorCode::Refused, why));
        }
        let text = self.read_policy_file()?;
        let current = text.clone().unwrap_or_default();
        let revision = overseer_proto::settings::text_revision(&current);
        if revision != expect {
            return Err(fail(
                ErrorCode::Stale,
                format!(
                    "the policy file changed since you read it (it is now revision {revision}); read the settings again and redo your change"
                ),
            ));
        }
        let today = utc_timestamp(std::time::SystemTime::now())[..10].to_string();
        let path = self.cfg.policy_file.to_string_lossy().into_owned();
        let change = {
            let current = current.clone();
            let path = path.clone();
            let plan = self.native("update settings change", move |e| plan_change(e.host().as_ref(), &path, &current, settings, &today));
            match tokio::time::timeout(self.cfg.settings_limits.plan, plan).await {
                Ok(r) => r?,
                Err(_) => {
                    return Err(fail(
                        ErrorCode::Unavailable,
                        format!("reading the machine took longer than {} s; nothing was changed", self.cfg.settings_limits.plan.as_secs()),
                    ));
                }
            }
        };

        // The package manager first, undoing what was done if a later step fails. The calls share one budget, so a slow
        // package manager cannot hold the change past the daemon's own time limit.
        let limits = self.cfg.settings_limits;
        let budget = Budget::new(limits.marks_total);
        let mut undo: Vec<(&str, String)> = Vec::new();
        let marks: Vec<(&str, &String)> =
            change.hold.iter().map(|n| ("hold", n)).chain(change.unhold.iter().map(|n| ("unhold", n))).collect();
        for (i, (verb, name)) in marks.iter().enumerate() {
            let inverse = if *verb == "hold" { "unhold" } else { "hold" };
            let Some(slice) = budget.slice(limits.mark) else {
                let left = marks.len() - i;
                let stuck = self.undo_marks(&undo).await;
                return Err(fail(
                    ErrorCode::Refused,
                    format!(
                        "the package marks did not finish within {} s ({left} of {} not started), so nothing was changed{stuck}",
                        limits.marks_total.as_secs(),
                        marks.len()
                    ),
                ));
            };
            let args = vec![verb.to_string(), name.to_string()];
            let result = match run::capture(&self.cfg.apt_mark, &args, slice).await {
                Ok(out) if out.code == 0 => Ok(()),
                Ok(out) => Err((first_line(&if out.stderr.trim().is_empty() { out.stdout.clone() } else { out.stderr.clone() }), false)),
                Err(e) => Err((e, true)),
            };
            match result {
                Ok(()) => undo.push((inverse, name.to_string())),
                Err((why, ambiguous)) => {
                    // A call that was stopped or never reported may have changed the mark: put it back too (idempotent).
                    if ambiguous {
                        undo.push((inverse, name.to_string()));
                    }
                    let stuck = self.undo_marks(&undo).await;
                    return Err(fail(ErrorCode::Refused, format!("apt-mark {verb} {name} failed, so nothing was changed: {why}{stuck}")));
                }
            }
        }
        if let Err(e) = self.replace_policy_file(text.as_deref(), &revision, &change.text) {
            let stuck = self.undo_marks(&undo).await;
            return Err(internal(format!("could not write the policy file; the settings were not changed: {e}{stuck}")));
        }
        self.get_update_settings().await
    }

    /// Put the package marks back, newest first. Returns text for the error message naming any mark that could not be put
    /// back (empty when all were), because then the package manager and the policy file disagree and the person must know.
    async fn undo_marks(&self, undo: &[(&str, String)]) -> String {
        let limits = self.cfg.settings_limits;
        let budget = Budget::new(limits.undo_total);
        let mut stuck: Vec<String> = Vec::new();
        for (verb, name) in undo.iter().rev() {
            let Some(slice) = budget.slice(limits.mark) else {
                stuck
                    .push(format!("apt-mark {verb} {name} (not attempted: the {} s undo budget was used up)", limits.undo_total.as_secs()));
                continue;
            };
            match run::capture(&self.cfg.apt_mark, &[verb.to_string(), name.clone()], slice).await {
                Ok(out) if out.code == 0 => {}
                _ => stuck.push(format!("apt-mark {verb} {name}")),
            }
        }
        if stuck.is_empty() {
            String::new()
        } else {
            format!(". These could not be put back and must be checked by hand: {}", stuck.join(", "))
        }
    }

    /// Keep the old text under the state directory (the newest few), then replace the file in one step.
    fn replace_policy_file(&self, old: Option<&str>, revision: &str, new: &str) -> std::io::Result<()> {
        let path = &self.cfg.policy_file;
        let dir = path.parent().unwrap_or(Path::new("/"));
        if !dir.exists() {
            std::fs::create_dir_all(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
        }
        let mode = std::fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o777);
        if let Some(old) = old {
            let backups = self.cfg.state_dir.join("policy-backups");
            std::fs::create_dir_all(&backups)?;
            let file = backups.join(format!("policy-{revision}.conf"));
            std::fs::write(&file, old)?;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
            prune(&backups);
        }
        let tmp = dir.join(format!(".{}.overseer-new", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
        // Created new (never through a link someone left at that name), with the final mode from the start.
        let _ = std::fs::remove_file(&tmp);
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
            f.write_all(new.as_bytes())?;
            f.sync_all()?;
        }
        std::fs::rename(&tmp, path)?;
        // Make the rename itself durable; a failure here is not a failure of the change.
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
        Ok(())
    }
}

fn prune(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    files.sort();
    let excess = files.len().saturating_sub(KEEP_BACKUPS);
    for (_, p) in files.into_iter().take(excess) {
        let _ = std::fs::remove_file(p);
    }
}

/// Work out the new file text and which applications to hold and release. Pure but for reads of the machine.
fn plan_change(
    host: &dyn overseer_engine::Host,
    path: &str,
    current: &str,
    mut wanted: UpdateSettings,
    today: &str,
) -> Result<Change, EngineError> {
    let policy_err = |e: String| EngineError::Policy(e);
    let old = block::read_managed(current).map_err(policy_err)?;
    // The file as it is must already be a valid policy: a broken one is reported, not rewritten.
    overseer_engine::policy::parse_policy(current, path, &host.hostname()).map_err(|e| EngineError::Policy(e.to_string()))?;
    // A lock that was already there keeps its record; a new one is stamped from the machine.
    for l in &mut wanted.locks {
        if let Some(o) = old.locks.iter().find(|o| o.package == l.package) {
            *l = PackageLock {
                package: l.package.clone(),
                version: l.version.clone().or(o.version.clone()),
                since: l.since.clone().or(o.since.clone()),
            };
        } else {
            l.version = l.version.clone().or_else(|| block::installed_version(host, l.package.as_str()));
            l.since = l.since.clone().or_else(|| Some(today.to_string()));
        }
    }
    let text = block::write_managed(current, &wanted).map_err(policy_err)?;
    let hostname = host.hostname();
    overseer_engine::policy::parse_policy(&text, path, &hostname)
        .map_err(|e| EngineError::Policy(format!("the new settings do not make a valid policy: {e}")))?;
    let own = block::without_block(current).map_err(EngineError::Policy)?;
    let own_policy = overseer_engine::policy::parse_policy(&own, path, &hostname).map_err(|e| EngineError::Policy(e.to_string()))?;
    // What the package manager holds right now decides which marks are needed at all, and which must never be undone: a
    // package that is already on hold keeps its hold if a later step fails, and one that is not held is not released.
    let held: std::collections::HashSet<String> = overseer_engine::apt::held_packages(host).into_iter().collect();
    let hold = wanted
        .locks
        .iter()
        .filter(|l| !old.locks.iter().any(|o| o.package == l.package))
        .map(|l| l.package.to_string())
        .filter(|p| !block::is_held(&held, p))
        .collect();
    // A release never undoes a hold the owner wrote by hand.
    let unhold = old
        .locks
        .iter()
        .filter(|o| !wanted.locks.iter().any(|l| l.package == o.package))
        .map(|o| o.package.to_string())
        .filter(|p| !own_policy.is_held(p) && block::is_held(&held, p))
        .collect();
    Ok(Change { text, hold, unhold })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_budget_hands_out_the_smaller_of_the_call_limit_and_what_is_left_and_then_nothing() {
        let b = Budget::new(Duration::from_secs(100));
        assert_eq!(b.slice(Duration::from_secs(10)), Some(Duration::from_secs(10)));
        let s = b.slice(Duration::from_secs(500)).unwrap();
        assert!(s <= Duration::from_secs(100) && s > Duration::from_secs(90), "{s:?}");
        let spent = Budget::new(Duration::ZERO);
        assert_eq!(spent.slice(Duration::from_secs(10)), None);
    }
}

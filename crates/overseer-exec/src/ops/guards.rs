//! The guarded restart of a lifeline (`docs/SERVICES_MANAGER.md` section 6): `ssh`, `sshd`, `tailscaled` and the units the host's
//! owner marked `guarded`. A restart there can cut the connection the request came over, so before it runs the executor
//!
//! 1. checks the unit's configuration where there is a check (`sshd -t` for the ssh units; nothing else is run),
//! 2. writes a guard record (`<state dir>/guards/<job id>.json`) and arms a transient `systemd-run` timer that starts the unit
//!    again if it is not running after `guard_rescue_secs` (90 in production), and
//! 3. after the restart reads the unit back; only a verified, running unit cancels the timer and removes the record.
//!
//! A restart that fails leaves the timer armed. If this executor dies or is restarted meanwhile, `resume_service_guards` finishes
//! the rescue at the next start: a record whose unit is not active gets one `start`; the record and the timer are then removed.
//!
//! Nothing here stops or disables anything, sends a signal, or runs a command that was not named in this file.

use super::{Executor, Failure, fail, first_line};
use crate::run;
use overseer_proto::services::{Params, ReasonCode, refusal_for, stem_of};
use overseer_proto::{ControllableUnit, ErrorCode, JobId};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// What the executor writes before arming the timer, so a later start can finish or undo an interrupted restart.
#[derive(Serialize, Deserialize, Debug)]
pub(super) struct GuardRecord {
    /// The job id; the timer is `overseer-guard-<id>.timer`.
    pub id: String,
    /// The canonical unit the timer starts.
    pub unit: String,
    pub armed_at: u64,
    /// How long the timer was set for.
    pub rescue_secs: u64,
}

/// A guard record is a few lines. Anything larger is not ours, and a directory with many entries is not either.
const RECORD_MAX_BYTES: u64 = 4096;
const MAX_RECORDS: usize = 64;

impl Executor {
    fn guards_dir(&self) -> PathBuf {
        self.cfg.state_dir.join("guards")
    }

    fn timer_name(id: &str) -> String {
        format!("overseer-guard-{id}.timer")
    }

    /// Job ids are `j<hex>-<hex>`; only those are ever put into a unit name or a path.
    fn valid_id(id: &str) -> bool {
        id.len() <= 40 && id.starts_with('j') && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-' || b == b'j')
    }

    fn read_records(&self) -> Vec<GuardRecord> {
        let Ok(dir) = std::fs::read_dir(self.guards_dir()) else { return vec![] };
        let mut out = Vec::new();
        for entry in dir.flatten().take(MAX_RECORDS) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if !meta.is_file() || meta.len() > RECORD_MAX_BYTES {
                continue;
            }
            let Some(rec) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<GuardRecord>(&t).ok()).filter(|r| {
                Self::valid_id(&r.id) && ControllableUnit::new(&r.unit).is_ok() && path.file_stem().and_then(|s| s.to_str()) == Some(&r.id)
            }) else {
                continue;
            };
            out.push(rec);
        }
        out
    }

    fn remove_record(&self, id: &str) {
        if Self::valid_id(id) {
            let _ = std::fs::remove_file(self.guards_dir().join(format!("{id}.json")));
        }
    }

    /// A record counts as pending while its timer could still fire (plus a margin). Older ones are leftovers.
    fn record_is_live(&self, rec: &GuardRecord) -> bool {
        crate::store::now() < rec.armed_at.saturating_add(rec.rescue_secs).saturating_add(120)
    }

    /// Whether a guarded restart of this unit is already armed and not yet finished (the second request is refused, so two
    /// jobs never race each other's rescue timers).
    pub(super) fn guard_is_pending(&self, canonical: &str) -> bool {
        self.read_records().iter().any(|r| r.unit.eq_ignore_ascii_case(canonical) && self.record_is_live(r))
    }

    /// The checks that must pass before a guarded restart. They run before the job exists, so a failure changes nothing.
    pub(super) async fn guard_preflight(&self, unit: &str, canonical: &str) -> Result<(), Failure> {
        if self.guard_is_pending(canonical) {
            return Err(fail(
                ErrorCode::Busy,
                format!("a guarded restart of {unit} is already under way (its safety timer is armed); wait for it to finish"),
            ));
        }
        if matches!(stem_of(canonical).as_str(), "ssh" | "sshd") {
            let out = run::capture(&self.cfg.sshd, &["-t".to_string()], Duration::from_secs(20)).await.map_err(|e| {
                fail(
                    ErrorCode::Refused,
                    refusal_for(
                        ReasonCode::PreflightFailed,
                        &Params::new().with("unit", unit).with("first_line", format!("sshd -t could not run: {e}")),
                        false,
                    ),
                )
            })?;
            if out.code != 0 {
                let why = Some(first_line(&out.stderr)).filter(|l| !l.is_empty()).unwrap_or_else(|| format!("sshd -t exited {}", out.code));
                return Err(fail(
                    ErrorCode::Refused,
                    refusal_for(ReasonCode::PreflightFailed, &Params::new().with("unit", unit).with("first_line", why), false),
                ));
            }
        }
        Ok(())
    }

    /// Write the record, then arm the timer. If either fails nothing is armed and the caller must not restart.
    pub(super) async fn guard_arm(&self, job: &JobId, unit: &str, canonical: &str) -> Result<(), Failure> {
        let refused = || fail(ErrorCode::Refused, refusal_for(ReasonCode::GuardFailed, &Params::new().with("unit", unit), false));
        let id = job.to_string();
        if !Self::valid_id(&id) {
            return Err(refused());
        }
        let rec = GuardRecord {
            id: id.clone(),
            unit: canonical.to_string(),
            armed_at: crate::store::now(),
            rescue_secs: self.cfg.guard_rescue_secs,
        };
        let dir = self.guards_dir();
        let written = (|| -> std::io::Result<()> {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            std::fs::create_dir_all(&dir)?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
            let path = dir.join(format!("{id}.json"));
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
            std::io::Write::write_all(&mut f, serde_json::to_string(&rec).map_err(std::io::Error::other)?.as_bytes())?;
            f.sync_all()
        })();
        if let Err(e) = written {
            eprintln!("overseer-exec: could not write the guard record for {unit}: {e}");
            return Err(refused());
        }
        let args: Vec<String> = vec![
            format!("--on-active={}", self.cfg.guard_rescue_secs.max(1)),
            format!("--unit=overseer-guard-{id}"),
            "--collect".into(),
            self.cfg.systemctl.display().to_string(),
            "start".into(),
            "--".into(),
            canonical.to_string(),
        ];
        match run::capture(&self.cfg.account.systemd_run, &args, Duration::from_secs(30)).await {
            Ok(o) if o.code == 0 => Ok(()),
            other => {
                let why = match other {
                    Ok(o) => first_line(&o.stderr),
                    Err(e) => e,
                };
                eprintln!("overseer-exec: could not arm the rescue timer for {unit}: {why}");
                self.remove_record(&id);
                Err(refused())
            }
        }
    }

    /// The restart was read back and the unit is running: cancel the timer and forget the record.
    pub(super) async fn guard_disarm(&self, job: &JobId) {
        let id = job.to_string();
        self.stop_timer(&id).await;
        self.remove_record(&id);
    }

    async fn stop_timer(&self, id: &str) {
        if !Self::valid_id(id) {
            return;
        }
        let args = vec!["stop".to_string(), "--".to_string(), Self::timer_name(id)];
        let _ = run::capture(&self.cfg.systemctl, &args, Duration::from_secs(30)).await;
    }

    /// At start: finish or undo a guarded restart that was interrupted (the executor died or was restarted while its rescue
    /// timer was armed). A unit that is not running gets one `start`; then the timer is cancelled and the record removed.
    /// Awaited before the executor serves, so a request cannot meet a half-finished one. Never blocks for long: each call is
    /// bounded and the number of records is.
    pub async fn resume_service_guards(self: &Arc<Self>) {
        for rec in self.read_records() {
            if !self.record_is_live(&rec) {
                // Long past its timer: whatever the timer did, it did. Tidy up.
                self.stop_timer(&rec.id).await;
                self.remove_record(&rec.id);
                continue;
            }
            let states = self.unit_states(std::slice::from_ref(&rec.unit)).await;
            let running = states.first().is_some_and(|(_, s)| s == "active");
            if running {
                eprintln!("overseer-exec: {} is running; the interrupted guarded restart is closed", rec.unit);
            } else {
                eprintln!("overseer-exec: {} is not running after an interrupted guarded restart: starting it once", rec.unit);
                let args = vec!["start".to_string(), "--".to_string(), rec.unit.clone()];
                let _ = run::capture(&self.cfg.systemctl, &args, Duration::from_secs(120)).await;
            }
            self.stop_timer(&rec.id).await;
            self.remove_record(&rec.id);
        }
    }
}

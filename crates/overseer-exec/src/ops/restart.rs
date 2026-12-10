//! Restarting services and rebooting, natively (stage E3): no `update-clean` process, no version gate.
//!
//! * `Reboot`: verdict-id, action and blocker checks at request time; then the job: before-tasks, the **second blocker
//!   check**, the fleet policy's `graceful` stops, arming the after-reboot tasks, and `systemctl reboot`. If that exits
//!   non-zero the job fails and nothing else is tried (no forced reboot, no power-off).
//! * `RestartServices`: `systemctl try-restart -- <unit>` once per unit (a failure is named, the rest continue; a stopped
//!   unit is never started), the containers of a docker restart stopped first and started again afterwards when the
//!   policy says `graceful docker`, and the policy's `require-service` units checked again after a settling period.
//!
//! Nothing here kills anything: stops are requests (virsh shutdown, docker stop, SIGINT then SIGTERM for a step that
//! overruns), a guest or container that does not stop fails the job, and no virsh verb but list, shutdown, domstate and
//! start is ever used. The defaults for the open owner decisions are listed in `docs/UPDATE_CLEAN_PARITY.md`.

use super::tasks::{Builtin, Planned, Snapshot};
use super::{Executor, Failure, fail, first_line, lock};
use crate::run::{self, Step};
use overseer_proto::{ErrorCode, JobId, OnFailure, Operation, Reply, Task, TaskKind, UnitName, verdict_id};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// `docker stop` for every running container, then proof that none is left. Arguments: docker, seconds. A container that
/// is still running afterwards fails the step: the reference reboots anyway, this does not.
const GRACEFUL_DOCKER: &str = r#"docker=$1; secs=$2
set -f
ids=$("$docker" ps -q 2>/dev/null)
if [ -z "$ids" ]; then echo "no container is running"; exit 0; fi
"$docker" stop -t "$secs" -- $ids
left=$("$docker" ps -q 2>/dev/null)
rc=0
for c in $ids; do
  if printf '%s\n' "$left" | grep -qx -- "$c"; then echo "still running after the time limit: $c (nothing was forced by Overseer)"; rc=1; fi
done
[ "$rc" -eq 0 ] && echo "all containers stopped"
exit $rc
"#;

/// Units whose restart takes their containers down (live-restore off), so the `graceful docker` rule applies to them.
pub(super) const DOCKER_UNITS: [&str; 3] = ["docker.service", "docker.socket", "containerd.service"];

/// What the fleet policy's `graceful` and `graceful-timeout` rules ask for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Graceful {
    pub libvirt: bool,
    pub docker: bool,
    pub minutes: u32,
}

impl Graceful {
    pub(super) fn from_policy(p: &overseer_engine::Policy) -> Self {
        let minutes = p.graceful_timeout.map_or(5, |m| u32::try_from(m).unwrap_or(u32::MAX));
        Self { libvirt: p.graceful.iter().any(|h| h == "libvirt"), docker: p.graceful.iter().any(|h| h == "docker"), minutes }
    }
}

/// What a services restart does, decided when it is requested and re-read from nothing afterwards.
#[derive(Debug)]
pub(super) struct ServicesPlan {
    units: Vec<String>,
    left_for_reboot: Vec<String>,
    /// `require-service` units: the ones active before must be active again after.
    require: Vec<String>,
    /// `graceful docker` applies (a docker unit is being restarted): seconds `docker stop` waits.
    docker_stop_secs: Option<u64>,
}

fn built_in(label: impl Into<String>, builtin: Builtin) -> Planned {
    Planned {
        step: Step { program: PathBuf::from("(built in)"), args: vec![], ok_codes: vec![0], label: label.into() },
        builtin: Some(builtin),
        timeout: None,
        soft: false,
    }
}

/// The blockers of a verdict document, as one sentence (the first three, then a count), or `None` when there are none.
fn blocker_sentence(doc: &Value) -> Option<String> {
    let blockers: Vec<&str> = doc
        .pointer("/restart/blockers")
        .and_then(Value::as_array)
        .map(|b| b.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if blockers.is_empty() {
        return None;
    }
    let shown: Vec<String> = blockers.iter().take(3).map(|b| first_line(b).chars().take(240).collect()).collect();
    let more = if blockers.len() > 3 { format!(" (and {} more)", blockers.len() - 3) } else { String::new() };
    Some(format!("{}{more}", shown.join("; ")))
}

pub(super) fn strings_at(doc: &Value, pointer: &str) -> Vec<String> {
    doc.pointer(pointer)
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default()
}

impl Executor {
    // ---- shared pieces ---------------------------------------------------------------------------

    /// The run lock the update engine uses, so a restart, a reboot and an update never overlap. Refused (no job exists
    /// yet) while another run holds it.
    pub(super) fn take_run_lock(&self) -> Result<overseer_engine::lock::RunLock, Failure> {
        overseer_engine::lock::acquire(self.native.run_lock_path()).map_err(|m| fail(ErrorCode::Busy, m))
    }

    /// Hand the lock to the job: it is released when the job ends (or is given back as a refusal).
    pub(super) fn hold_run_lock(&self, id: &JobId, run_lock: overseer_engine::lock::RunLock) {
        if let Some(r) = lock(&self.inner).running.as_mut().filter(|r| &r.record.id == id) {
            r.run_lock = Some(run_lock);
        }
    }

    /// The fleet policy file's rules as the engine reads them. A typo stops the operation here, with file and line.
    pub(super) async fn fleet_policy(&self) -> Result<overseer_engine::Policy, Failure> {
        self.native("update policy", |e| e.load_policy()).await
    }

    pub(super) fn graceful_secs(&self, minutes: u32) -> u64 {
        u64::from(minutes) * self.cfg.minute_secs
    }

    /// Can the `graceful` rule be honoured right now? A tool that is not installed has nothing to stop (a note); a tool
    /// that is installed but cannot list what runs means the safety net cannot be trusted, which is an error: the caller
    /// stops before anything is stopped. A rule is never silently ignored.
    pub(super) async fn graceful_ready(&self, libvirt: bool, docker: bool) -> Result<Vec<String>, String> {
        let mut notes = Vec::new();
        let strings = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<String>>();
        let probes = [
            (
                libvirt,
                &self.cfg.virsh,
                strings(&["-c", "qemu:///system", "list", "--name"]),
                "graceful libvirt",
                "libvirt could not list the guests",
            ),
            (docker, &self.cfg.docker, strings(&["ps", "-q"]), "graceful docker", "docker could not list the containers"),
        ];
        for (wanted, program, args, rule, what) in probes {
            if !wanted {
                continue;
            }
            if !program.exists() {
                notes.push(format!("{} is not installed, so '{rule}' has nothing to stop", program.display()));
                continue;
            }
            match run::capture(program, &args, Duration::from_secs(20)).await {
                Ok(c) if c.code == 0 => notes.push(format!("'{rule}' can be honoured")),
                Ok(c) => {
                    return Err(format!(
                        "this host's fleet policy says '{rule}', but {what} ({}). Nothing was stopped. Fix that, or remove the rule.",
                        first_line(&c.stderr)
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "this host's fleet policy says '{rule}', but {what} ({e}). Nothing was stopped. Fix that, or remove the rule."
                    ));
                }
            }
        }
        Ok(notes)
    }

    /// The `graceful` rule as job steps for a reboot: a check that it can be honoured, then the stops. The guests are shut
    /// down with the typed `ShutdownVms` task (never destroyed); containers with `docker stop` and a check that none is left.
    fn graceful_steps(&self, g: &Graceful) -> Result<Vec<Planned>, Failure> {
        if !g.libvirt && !g.docker {
            return Ok(vec![]);
        }
        let mut steps = vec![built_in(
            "check that the fleet policy's graceful rule can be honoured",
            Builtin::GracefulReady { libvirt: g.libvirt, docker: g.docker },
        )];
        if g.libvirt {
            let task = Task {
                id: "graceful-libvirt".into(),
                title: "Graceful libvirt shutdown (fleet policy)".into(),
                note: String::new(),
                enabled: true,
                on_failure: OnFailure::Stop,
                action: TaskKind::ShutdownVms { names: vec![], timeout_minutes: g.minutes },
                source: "fleet policy".into(),
                added_by: String::new(),
                added_at: 0,
            };
            let mut planned = self.task_planned(&task, &Snapshot::default()).map_err(|e| fail(ErrorCode::Internal, e))?;
            planned.step.label = "graceful (fleet policy): shut down every running virtual machine".into();
            steps.push(planned);
        }
        if g.docker {
            let secs = self.graceful_secs(g.minutes);
            steps.push(Planned {
                step: Step {
                    program: self.cfg.sh.clone(),
                    args: vec!["-c".into(), GRACEFUL_DOCKER.into(), "sh".into(), self.cfg.docker.display().to_string(), secs.to_string()],
                    ok_codes: vec![0],
                    label: "graceful (fleet policy): stop every running container; one that stays up stops the reboot".into(),
                },
                builtin: None,
                timeout: Some(Duration::from_secs(secs * 8 + 60)),
                soft: false,
            });
        }
        Ok(steps)
    }

    // ---- reboot ----------------------------------------------------------------------------------

    pub(super) async fn reboot(self: &Arc<Self>, who: &str, wanted: &str) -> Result<Reply, Failure> {
        let run_lock = self.take_run_lock()?;
        self.guard_busy().await?;
        let id = self.begin(who, Operation::Reboot { verdict_id: wanted.to_string() }.summary())?;
        self.hold_run_lock(&id, run_lock);
        let plan = async {
            let doc = self.verdict_json().await?;
            if verdict_id(&doc) != wanted {
                return Err(fail(ErrorCode::Stale, "the restart verdict changed since you looked; review it again"));
            }
            if doc.pointer("/restart/action").and_then(Value::as_str) != Some("reboot") {
                return Err(fail(ErrorCode::Refused, "no reboot is recommended"));
            }
            if let Some(why) = blocker_sentence(&doc) {
                return Err(fail(ErrorCode::Refused, format!("a reboot is not safe: {why}")));
            }
            let graceful = Graceful::from_policy(&self.fleet_policy().await?);
            self.graceful_ready(graceful.libvirt, graceful.docker).await.map_err(|m| fail(ErrorCode::Refused, m))?;
            let reboot = Step {
                program: self.cfg.systemctl.clone(),
                args: vec!["reboot".into()],
                ok_codes: vec![0],
                label: "systemctl reboot".into(),
            };
            self.reboot_plan(self.graceful_steps(&graceful)?, reboot)
        }
        .await;
        match plan {
            Ok(steps) => Ok(self.start(id, steps)),
            Err(f) => {
                self.abort(&id);
                Err(f)
            }
        }
    }

    /// The reboot's second blocker check. The first one ran when the reboot was requested; the before-tasks since then (wait
    /// for idle, shut guests down) can take many minutes, in which a thermal alarm or a DKMS state can appear. Blockers
    /// only: the verdict id is allowed to have moved, because the tasks themselves change what is running.
    pub(super) async fn second_blocker_check(self: &Arc<Self>, id: &JobId) -> Result<(), String> {
        let doc = self.verdict_json().await.map_err(|f| format!("could not check the restart verdict again: {}", f.message))?;
        match blocker_sentence(&doc) {
            None => {
                self.store.append_log(id, "no blocker: a reboot is still safe");
                Ok(())
            }
            Some(why) => Err(format!("a reboot is no longer safe: {why}. Nothing more was stopped and nothing was rebooted.")),
        }
    }

    pub(super) async fn graceful_step_ready(self: &Arc<Self>, id: &JobId, libvirt: bool, docker: bool) -> Result<(), String> {
        for note in self.graceful_ready(libvirt, docker).await? {
            self.store.append_log(id, &note);
        }
        Ok(())
    }

    // ---- services --------------------------------------------------------------------------------

    pub(super) async fn restart_services(self: &Arc<Self>, who: &str, units: Vec<UnitName>) -> Result<Reply, Failure> {
        let run_lock = self.take_run_lock()?;
        self.guard_busy().await?;
        let id = self.begin(who, Operation::RestartServices { units: units.clone() }.summary())?;
        self.hold_run_lock(&id, run_lock);
        match self.services_plan(&units).await {
            Ok(step) => Ok(self.start(id, vec![step])),
            Err(f) => {
                self.abort(&id);
                Err(f)
            }
        }
    }

    async fn services_plan(&self, requested: &[UnitName]) -> Result<Planned, Failure> {
        let doc = self.verdict_json().await?;
        let unsafe_units = strings_at(&doc, "/restart/unsafe_services");
        let restartable: Vec<String> = strings_at(&doc, "/restart/services").into_iter().filter(|u| !unsafe_units.contains(u)).collect();
        if restartable.is_empty() {
            return Err(fail(ErrorCode::Refused, "no service needs a restart"));
        }
        let units: Vec<String> = if requested.is_empty() {
            restartable
        } else {
            let not_ok: Vec<&str> = requested.iter().map(UnitName::as_str).filter(|u| !restartable.iter().any(|r| r == u)).collect();
            if !not_ok.is_empty() {
                return Err(fail(ErrorCode::Refused, format!("not restartable right now: {}", not_ok.join(", "))));
            }
            requested.iter().map(UnitName::to_string).collect()
        };
        let policy = self.fleet_policy().await?;
        let graceful = Graceful::from_policy(&policy);
        let docker_goes_down = units.iter().any(|u| DOCKER_UNITS.contains(&u.as_str()));
        let docker_stop_secs = (graceful.docker && docker_goes_down).then(|| self.graceful_secs(graceful.minutes));
        if docker_stop_secs.is_some() {
            self.graceful_ready(false, true).await.map_err(|m| fail(ErrorCode::Refused, m))?;
        }
        let label = format!("restart services: {}", units.join(", "));
        let plan = ServicesPlan { units, left_for_reboot: unsafe_units, require: policy.require_services, docker_stop_secs };
        Ok(built_in(label, Builtin::Services(Arc::new(plan))))
    }

    /// States of `units` as `systemctl is-active` prints them, one per line in order ("unknown" where it printed nothing).
    pub(super) async fn unit_states(&self, units: &[String]) -> Vec<(String, String)> {
        if units.is_empty() {
            return vec![];
        }
        let mut args = vec!["is-active".to_string(), "--".to_string()];
        args.extend(units.iter().cloned());
        let out = run::capture(&self.cfg.systemctl, &args, Duration::from_secs(20)).await.map(|c| c.stdout).unwrap_or_default();
        let mut lines = out.lines().map(str::trim);
        units.iter().map(|u| (u.clone(), lines.next().filter(|l| !l.is_empty()).unwrap_or("unknown").to_string())).collect()
    }

    /// Units that were active before the restart and are not now, after a settling period (30 s, polled; the same as the
    /// update run's check).
    pub(super) async fn units_that_regressed(&self, units: &[String]) -> Vec<String> {
        let settle = Duration::from_millis(30_000 * self.cfg.minute_secs / 60);
        let poll = self.cfg.poll.min(Duration::from_secs(2)).max(Duration::from_millis(10));
        let started = Instant::now();
        loop {
            let broken: Vec<(String, String)> = self.unit_states(units).await.into_iter().filter(|(_, s)| s != "active").collect();
            if broken.is_empty() || started.elapsed() >= settle || self.interrupted() {
                return broken.into_iter().map(|(u, s)| format!("{u} was running before the restart and is now {s}")).collect();
            }
            tokio::time::sleep(poll).await;
        }
    }

    pub(super) async fn running_containers(&self) -> Option<Vec<String>> {
        let out =
            run::capture(&self.cfg.docker, &["ps".into(), "-q".into()], Duration::from_secs(20)).await.ok().filter(|c| c.code == 0)?;
        Some(out.stdout.split_whitespace().filter(|t| !t.starts_with('-')).map(String::from).collect())
    }

    /// One logged command of a job (a process group of its own, so an interrupt reaches it).
    pub(super) async fn job_command(
        self: &Arc<Self>,
        id: &JobId,
        program: &std::path::Path,
        args: Vec<String>,
        label: String,
        limit: Duration,
    ) -> Result<(), String> {
        self.store.append_log(id, &format!("$ {label}"));
        let step = Step { program: program.to_path_buf(), args, ok_codes: vec![0], label };
        self.run_command(id, &Planned { step, builtin: None, timeout: Some(limit), soft: false }).await.1
    }

    pub(super) async fn start_containers_again(self: &Arc<Self>, id: &JobId, containers: &[String]) -> Result<(), String> {
        if containers.is_empty() {
            return Ok(());
        }
        let mut args = vec!["start".to_string()];
        args.extend(containers.iter().cloned());
        let label = format!("docker start {} container(s) that this restart stopped", containers.len());
        self.job_command(id, &self.cfg.docker, args, label, Duration::from_secs(300)).await
    }

    /// `graceful docker`: stop every running container (within `secs`), proving none is left. Returns the containers this
    /// stopped so the caller can start them again; on a refusal they have already been started again.
    pub(super) async fn stop_containers_first(self: &Arc<Self>, id: &JobId, secs: u64) -> Result<Vec<String>, String> {
        let log = |line: String| self.store.append_log(id, &line);
        let mut stopped: Vec<String> = Vec::new();

        let running = self.running_containers().await.ok_or("docker could not list the containers; nothing was stopped or restarted")?;
        if running.is_empty() {
            log("no container is running".into());
        } else {
            let mut args = vec!["stop".to_string(), "-t".to_string(), secs.to_string(), "--".to_string()];
            args.extend(running.iter().cloned());
            let limit = Duration::from_secs(secs * running.len().max(8) as u64 + 60);
            let _ = self
                .job_command(
                    id,
                    &self.cfg.docker,
                    args,
                    format!("docker stop -t {secs} ({} container(s), graceful docker)", running.len()),
                    limit,
                )
                .await;
            let still = self.running_containers().await.unwrap_or_else(|| running.clone());
            stopped = running.iter().filter(|c| !still.contains(c)).cloned().collect();
            let refuse = if self.interrupted() {
                Some("interrupted while the containers were stopping".to_string())
            } else if !still.is_empty() {
                Some(format!("{} container(s) did not stop within {secs} s ({}); no service was restarted", still.len(), still.join(", ")))
            } else {
                None
            };
            if let Some(why) = refuse {
                let back = self.start_containers_again(id, &stopped).await;
                if !stopped.is_empty() {
                    log(format!(
                        "the {} container(s) that had stopped were started again{}",
                        stopped.len(),
                        if back.is_err() { " (that failed)" } else { "" }
                    ));
                }
                return Err(why);
            }
        }
        Ok(stopped)
    }

    /// The services restart itself. Every command is logged and runs in its own process group; an interrupt stops it
    /// before the next unit, and the containers it stopped are started again whatever happened.
    pub(super) async fn run_services(self: &Arc<Self>, id: &JobId, plan: &ServicesPlan) -> Result<(), String> {
        let log = |line: String| self.store.append_log(id, &line);
        let baseline: Vec<String> =
            self.unit_states(&plan.require).await.into_iter().filter(|(_, s)| s == "active").map(|(u, _)| u).collect();

        // Containers first, when a docker restart would take them down uncleanly.
        let mut stopped: Vec<String> = Vec::new();
        if let Some(secs) = plan.docker_stop_secs {
            stopped = self.stop_containers_first(id, secs).await?;
        }

        // Then the units, one call each: a failure is named and the rest continue; `try-restart` never starts a stopped unit.
        let (mut restarted, mut problems) = (Vec::new(), Vec::<String>::new());
        let mut interrupted = false;
        for unit in &plan.units {
            if self.interrupted() {
                interrupted = true;
                break;
            }
            let limit = Duration::from_secs(10 * self.cfg.minute_secs);
            let args = vec!["try-restart".to_string(), "--".to_string(), unit.clone()];
            match self.job_command(id, &self.cfg.systemctl, args, format!("systemctl try-restart -- {unit}"), limit).await {
                Ok(()) => restarted.push(unit.clone()),
                Err(why) => {
                    if self.interrupted() {
                        interrupted = true;
                        break;
                    }
                    problems.push(format!("restarting {unit} failed ({why})"));
                }
            }
        }
        if !restarted.is_empty() {
            log(format!("restarted: {}", restarted.join(", ")));
        }
        if self.start_containers_again(id, &stopped).await.is_err() {
            problems.push("the containers this restart stopped could not all be started again".into());
        } else if !stopped.is_empty() {
            log(format!("started {} container(s) again", stopped.len()));
        }
        if !plan.left_for_reboot.is_empty() {
            log(format!("left for a reboot: {}", plan.left_for_reboot.join(", ")));
        }
        if interrupted {
            return Err(format!("interrupted after {} of {} unit(s)", restarted.len() + problems.len(), plan.units.len()));
        }

        // Verify what the policy requires.
        if !baseline.is_empty() {
            let broken = self.units_that_regressed(&baseline).await;
            if broken.is_empty() {
                log("required services are running".into());
            }
            problems.extend(broken);
        }
        for p in &problems {
            log(format!("problem: {p}"));
        }
        if problems.is_empty() { Ok(()) } else { Err(problems.join("; ")) }
    }
}

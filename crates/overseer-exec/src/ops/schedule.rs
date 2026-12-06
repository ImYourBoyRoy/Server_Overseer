//! `ScheduleDryRun`: what a candidate schedule would do next, answered with this server's own time-zone data and zone.
//!
//! Read-only by construction: it takes no lock on the job slot, never calls `begin`, writes no file, touches no policy
//! and starts no process. It reads the clock once, computes on a blocking thread from the request alone, and replies.
//! The only thing it reads from the machine besides tz data is the saved policy, to say whether a scheduled task exists.

use super::{Executor, Failure, internal};
use overseer_proto::policy::TaskKind;
use overseer_proto::schedule::findings::{Finding, FindingCode, slug_ok};
use overseer_proto::schedule::preview::Computed;
use overseer_proto::schedule::{ScheduleTarget, Step};
use overseer_proto::{Reply, Task};
use overseer_schedule::{PreviewRequest, preview};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

impl Executor {
    /// A step that names a task is only as good as the task: it must exist, be switched on, and be a kind that can run
    /// on its own (not part of a reboot sequence).
    fn task_findings(&self, schedule: &overseer_proto::schedule::Schedule) -> Vec<Finding> {
        let wanted: Vec<(usize, &str)> = schedule
            .steps
            .iter()
            .enumerate()
            .filter_map(|(i, s)| if let Step::Task { id, .. } = s { Some((i, id.as_str())) } else { None })
            .collect();
        if wanted.is_empty() {
            return Vec::new();
        }
        let (_, policy) = self.load_policy();
        let all: Vec<&Task> = policy.before_reboot.iter().chain(policy.after_reboot.iter()).collect();
        let mut out = Vec::new();
        for (i, id) in wanted {
            // A malformed id is already a finding of its own, and nothing user-written is echoed.
            if !slug_ok(id, overseer_proto::schedule::consts::ID_MAX) {
                continue;
            }
            let path = format!("/steps/{i}/id");
            match all.iter().find(|t| t.id == id) {
                None => out.push(Finding::error(FindingCode::TaskMissing, path, format!("this server has no task {id}"))),
                Some(t) if !t.enabled => {
                    out.push(Finding::error(FindingCode::TaskDisabled, path, format!("the task {id} is switched off")))
                }
                Some(t) if !matches!(t.action, TaskKind::RunHook { .. } | TaskKind::StartVms { .. } | TaskKind::StartContainers { .. }) => {
                    out.push(Finding::error(
                        FindingCode::TaskKind,
                        path,
                        format!("only hook, start-VMs and start-containers tasks can be scheduled (task {id} is \"{}\")", t.action.label()),
                    ));
                }
                Some(_) => {}
            }
        }
        out
    }

    pub(super) async fn schedule_dry_run(self: &Arc<Self>, target: ScheduleTarget, count: u8, from: Option<i64>) -> Result<Reply, Failure> {
        let ScheduleTarget::Candidate { schedule } = target;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let extra = self.task_findings(&schedule);
        let zones = self.zones.clone();
        let preview = tokio::task::spawn_blocking(move || {
            preview(
                zones.as_ref(),
                &PreviewRequest { schedule: &schedule, count, from, now, computed_by: Computed::Host, extra_findings: &extra },
            )
        })
        .await
        .map_err(|e| internal(format!("the schedule preview failed: {e}")))?;
        Ok(Reply::SchedulePreview { preview: Box::new(preview) })
    }
}

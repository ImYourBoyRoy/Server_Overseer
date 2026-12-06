//! The schedule preview computed on this computer. The calendar maths is the `overseer-schedule` crate's, the same
//! code the daemon and the CLI run; the app only supplies the time zone data and the clock.

use overseer_proto::schedule::Schedule;
use overseer_proto::schedule::preview::{Computed, SchedulePreview};
use overseer_schedule::{JiffZones, PreviewRequest, ZoneSource, preview};
use std::sync::OnceLock;

/// `now` is a parameter so tests (and the golden vectors) fix the clock.
pub fn preview_local(zones: &dyn ZoneSource, schedule: &Schedule, count: u8, from: Option<i64>, now: i64) -> SchedulePreview {
    preview(zones, &PreviewRequest { schedule, count, from, now, computed_by: Computed::Local, extra_findings: &[] })
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// With the real clock and this computer's zone data, which is read once.
pub fn preview_local_here(schedule: Schedule, count: u8, from: Option<i64>) -> Result<SchedulePreview, String> {
    static ZONES: OnceLock<JiffZones> = OnceLock::new();
    use overseer_proto::schedule::consts::{FROM_MAX, FROM_MIN, PREVIEW_COUNT};
    if !(PREVIEW_COUNT.0..=PREVIEW_COUNT.1).contains(&count) {
        return Err(format!("count must be {} to {}", PREVIEW_COUNT.0, PREVIEW_COUNT.1));
    }
    if from.is_some_and(|f| !(FROM_MIN..=FROM_MAX).contains(&f)) {
        return Err("from must be a time between the years 2000 and 2100".into());
    }
    schedule.check_bounds().map_err(|e| e.to_string())?;
    let zones = ZONES.get_or_init(JiffZones::from_env);
    Ok(preview_local(zones, &schedule, count, from, unix_now()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VECTORS: &str = include_str!("../../../crates/overseer-schedule/tests/golden/schedule_vectors.json");

    /// The same vector file the crate, the CLI (`--local`) and the executor run: the preview in the app equals the CLI's.
    #[test]
    fn the_golden_vectors_hold_through_the_apps_backend() {
        let zones = JiffZones::bundled_only();
        let vectors = overseer_schedule::golden::load(VECTORS);
        assert!(vectors.len() >= 30, "the vector file was read");
        for v in vectors {
            let p = preview_local(&zones, &v.schedule, v.count, Some(v.from_epoch()), v.now_epoch());
            assert_eq!(p.computed_by, Computed::Local);
            v.check(&p).unwrap_or_else(|e| panic!("{e}"));
        }
    }

    #[test]
    fn the_command_refuses_only_out_of_bounds_requests_and_answers_everything_else() {
        let v = overseer_schedule::golden::load(VECTORS).remove(0);
        assert!(preview_local_here(v.schedule.clone(), 0, None).is_err());
        assert!(preview_local_here(v.schedule.clone(), 21, None).is_err());
        assert!(preview_local_here(v.schedule.clone(), 3, Some(5)).is_err());
        let p = preview_local_here(v.schedule.clone(), 3, Some(v.from_epoch())).expect("a valid request is answered");
        assert!(p.valid && p.runs == 3 && p.computed_by == Computed::Local);
        // A document with a mistake is still an answer (findings), not an error.
        let mut bad = v.schedule.clone();
        bad.when.tz = "Mars/Olympus".into();
        let p = preview_local_here(bad, 3, Some(v.now_epoch())).expect("mistakes are findings");
        assert!(!p.valid);
    }
}

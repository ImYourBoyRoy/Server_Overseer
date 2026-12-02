//! The CLI's pieces: connecting, following a job, and turning replies into readable text.

pub mod mcp;

use overseer_proto::client::Client;
use overseer_proto::{BusyItem, JobRecord, JobState, Policy, StatusInfo, Task, TaskKind};
use serde_json::Value;
use std::path::Path;
use tokio::io::BufReader;
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

pub type SocketClient = Client<BufReader<OwnedReadHalf>, OwnedWriteHalf>;

pub async fn connect(socket: &Path) -> std::io::Result<SocketClient> {
    let (r, w) = UnixStream::connect(socket).await?.into_split();
    Ok(Client::new(BufReader::new(r), w))
}

/// `YYYY-MM-DD HH:MM:SSZ` from a unix timestamp (UTC), with no date library.
pub fn time(ts: u64) -> String {
    let (days, rem) = ((ts / 86_400) as i64, ts % 86_400);
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn status(s: &StatusInfo) -> String {
    let mut out = format!(
        "overseerd {} on {}\nengine: {}\nqueue: {}\n",
        s.daemon_version,
        s.host,
        s.engine.as_deref().unwrap_or("not available"),
        if s.held { "HELD (new jobs are refused)" } else { "open" }
    );
    match &s.running {
        Some(j) => out.push_str(&format!("running: {} {} (started {}, by {})\n", j.id, j.summary, time(j.started), j.requested_by)),
        None => out.push_str("running: nothing\n"),
    }
    out
}

pub fn jobs(list: &[JobRecord]) -> String {
    if list.is_empty() {
        return "no jobs yet\n".into();
    }
    let mut out = String::new();
    for j in list {
        let state = match j.state {
            JobState::Running => "running",
            JobState::Ok => "ok",
            JobState::Failed => "FAILED",
            JobState::Interrupted => "interrupted",
        };
        out.push_str(&format!(
            "{}  {:<11} {}  {}{}\n",
            j.id,
            state,
            time(j.started),
            j.summary,
            j.note.as_ref().map(|n| format!("  ({n})")).unwrap_or_default()
        ));
    }
    out
}

pub fn plan(doc: &Value) -> String {
    let arr = |p: &str| doc.pointer(p).and_then(Value::as_array).cloned().unwrap_or_default();
    let upgrades = arr("/apt/upgrade");
    let mut out = String::new();
    let pending = doc.get("pending").and_then(Value::as_bool).unwrap_or(false);
    out.push_str(&format!(
        "Plan: {} ({} package change(s), {} snap refresh(es), {} removal(s), {} snap revision(s) to prune)\n",
        if pending { "changes pending" } else { "nothing to do" },
        upgrades.len(),
        arr("/snap/refresh").len(),
        arr("/apt/autoremove").len(),
        arr("/snap/prune").len()
    ));
    for u in &upgrades {
        let g = |k: &str| u.get(k).and_then(Value::as_str).unwrap_or("");
        out.push_str(&format!("  {:<36} {} -> {}\n", g("package"), if g("old").is_empty() { "(new)" } else { g("old") }, g("new")));
    }
    for v in arr("/violations") {
        out.push_str(&format!("  POLICY VIOLATION: {v}\n"));
    }
    out
}

pub fn verdict(id: &str, doc: &Value) -> String {
    let g = |p: &str| doc.pointer(p).and_then(Value::as_str).unwrap_or("").to_string();
    let list = |p: &str| {
        doc.pointer(p)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    let mut out = format!("Restart verdict {id}: {}\n", g("/restart/action"));
    for r in list("/restart/reasons") {
        out.push_str(&format!("  why: {r}\n"));
    }
    let unsafe_units = list("/restart/unsafe_services");
    for s in list("/restart/services") {
        out.push_str(&format!("  service: {s}{}\n", if unsafe_units.contains(&s) { " (reboot only)" } else { "" }));
    }
    for b in list("/restart/blockers") {
        out.push_str(&format!("  NOT SAFE: {b}\n"));
    }
    out
}

pub fn exit_code(state: JobState) -> i32 {
    match state {
        JobState::Ok | JobState::Running => 0,
        JobState::Failed => 1,
        JobState::Interrupted => 130,
    }
}

fn task_line(t: &Task) -> String {
    let what = match &t.action {
        TaskKind::WaitIdle { max_minutes } => format!("wait until idle, up to {max_minutes} min"),
        TaskKind::ShutdownVms { names, timeout_minutes } => format!(
            "shut down {} (up to {timeout_minutes} min)",
            if names.is_empty() { "every running VM".to_string() } else { names.join(", ") }
        ),
        TaskKind::StopContainers { names, timeout_secs } => format!(
            "stop {} ({timeout_secs} s each)",
            if names.is_empty() { "every running container".to_string() } else { names.join(", ") }
        ),
        TaskKind::StartVms { names } => {
            format!("start {}", if names.is_empty() { "the VMs that were running before".to_string() } else { names.join(", ") })
        }
        TaskKind::StartContainers { names } => {
            format!("start {}", if names.is_empty() { "the containers that were running before".to_string() } else { names.join(", ") })
        }
        TaskKind::RunHook { name, timeout_minutes } => format!("run hook {name} (up to {timeout_minutes} min)"),
    };
    let flags = format!(
        "{}{}",
        if t.enabled { "" } else { " [disabled]" },
        if t.on_failure == overseer_proto::OnFailure::Continue { " [continues on failure]" } else { "" }
    );
    let by = if t.added_by.is_empty() {
        String::new()
    } else {
        format!("  (by {}{})", t.added_by, if t.source.is_empty() { String::new() } else { format!(" / {}", t.source) })
    };
    let note = if t.note.is_empty() { String::new() } else { format!("\n        {}", t.note.replace('\n', "\n        ")) };
    format!("  {:<18} {}: {what}{flags}{by}{note}\n", t.id, t.title)
}

pub fn policy(revision: u64, p: &Policy, hooks: &[String], problems: &[String]) -> String {
    let mut out = format!(
        "policy revision {revision}\nbusy: on busy {:?}; CPU threshold {}%; VMs {}; logins {}\n  watching: {}\n",
        p.busy.on_busy,
        p.busy.cpu_percent,
        if p.busy.vms { "count" } else { "ignored" },
        if p.busy.sessions { "count" } else { "ignored" },
        p.busy.watch.join(", ")
    );
    for (title, list) in [("before a reboot", &p.before_reboot), ("after a reboot", &p.after_reboot)] {
        out.push_str(&format!("{title}:\n"));
        if list.is_empty() {
            out.push_str("  (nothing)\n");
        }
        for t in list {
            out.push_str(&task_line(t));
        }
    }
    out.push_str(&format!("hooks installed: {}\n", if hooks.is_empty() { "none".to_string() } else { hooks.join(", ") }));
    for pr in problems {
        out.push_str(&format!("PROBLEM: {pr}\n"));
    }
    out
}

pub fn busy(items: &[BusyItem], blocking: bool) -> String {
    if items.is_empty() {
        return "idle: nothing is running that a reboot would interrupt\n".into();
    }
    let mut out = String::from(if blocking { "BUSY, and the host's rule blocks reboots and service restarts:\n" } else { "busy:\n" });
    for i in items {
        out.push_str(&format!("  [{}] {}{}\n", i.kind, i.text, i.detail.as_ref().map(|d| format!(": {d}")).unwrap_or_default()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_unix_times_in_utc() {
        assert_eq!(time(0), "1970-01-01 00:00:00Z");
        assert_eq!(time(1_795_932_359), "2026-11-29 06:05:59Z");
        assert_eq!(time(951_782_400), "2000-02-29 00:00:00Z");
    }

    #[test]
    fn plan_text_lists_packages_and_violations() {
        let doc = json!({"pending":true,"apt":{"upgrade":[{"package":"libtiff6","old":"1","new":"2"},{"package":"newdep","old":null,"new":"3"}],"autoremove":[]},"snap":{"refresh":[{}],"prune":[]},"violations":["nvidia-590"]});
        let text = plan(&doc);
        assert!(text.contains("2 package change(s), 1 snap refresh(es)"), "{text}");
        assert!(text.contains("libtiff6") && text.contains("(new)") && text.contains("POLICY VIOLATION"), "{text}");
    }

    #[test]
    fn verdict_text_flags_reboot_only_services_and_blockers() {
        let doc = json!({"restart":{"action":"reboot","reasons":["kernel"],"services":["a.service","dbus.service"],"unsafe_services":["dbus.service"],"blockers":["DKMS"]}});
        let text = verdict("0123456789abcdef", &doc);
        assert!(text.contains("dbus.service (reboot only)") && text.contains("NOT SAFE: DKMS") && text.contains("reboot"), "{text}");
    }

    #[test]
    fn exit_codes_follow_the_job_state() {
        assert_eq!(exit_code(JobState::Ok), 0);
        assert_eq!(exit_code(JobState::Failed), 1);
        assert_eq!(exit_code(JobState::Interrupted), 130);
    }
}

//! The CLI's pieces: connecting, following a job, and turning replies into readable text.

pub mod mcp;
pub mod schedule;

use overseer_proto::client::Client;
use overseer_proto::{BusyItem, JobRecord, JobState, Policy, SettingsInfo, StatusInfo, Task, TaskKind};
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

/// Text from a server for a terminal: package names, descriptions, task notes and job logs are data written by other
/// programs, so a control character in them (an escape sequence that moves the cursor, rewrites a line or sets the window
/// title) is shown as an escape instead of being sent to the terminal. Line breaks and tabs stay as they are.
pub fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() && c != '\n' && c != '\t' { c.escape_default().to_string() } else { c.to_string() }).collect()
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
    let mut out =
        format!("overseerd {} on {}\nqueue: {}\n", s.daemon_version, s.host, if s.held { "HELD (new jobs are refused)" } else { "open" });
    if let Some(a) = &s.account {
        out.push_str(&account(a));
    }
    match &s.running {
        Some(j) => out.push_str(&format!("running: {} {} (started {}, by {})\n", j.id, j.summary, time(j.started), j.requested_by)),
        None => out.push_str("running: nothing\n"),
    }
    out
}

/// The account the daemon runs as, who may call it, what it replaced and anything to know about the last change.
pub fn account(a: &overseer_proto::AccountInfo) -> String {
    use overseer_proto::AccountOrigin;
    let origin_text = |o: &AccountOrigin| match o {
        AccountOrigin::Created => "created by the Overseer installer",
        AccountOrigin::Existing => "an existing account",
        AccountOrigin::Unknown => "origin not recorded",
    };
    let mut out = format!("runs as: {} (uid {}), group {}, {}\n", a.user, a.uid, a.group, origin_text(&a.origin));
    if a.groups.len() > 1 {
        out.push_str(&format!("account groups: {}\n", a.groups.join(", ")));
    }
    let who: Vec<String> = a.allowed_users.iter().cloned().chain(a.allowed_groups.iter().map(|g| format!("group {g}"))).collect();
    out.push_str(&format!("may call it: root{}\n", if who.is_empty() { String::new() } else { format!(", {}", who.join(", ")) }));
    if let Some(p) = &a.previous {
        out.push_str(&format!(
            "previous account: {} ({}); it is still on the host and Overseer does not remove it\n",
            p.user,
            origin_text(&p.origin)
        ));
    }
    if let Some(n) = &a.note {
        out.push_str(&format!("note: {n}\n"));
    }
    out
}

/// The access lists after adding and removing names (order kept, duplicates dropped, a name in both lists is removed).
pub fn adjusted_access(
    current: (&[String], &[String]),
    add: (&[String], &[String]),
    remove: (&[String], &[String]),
) -> (Vec<String>, Vec<String>) {
    let apply = |cur: &[String], add: &[String], rem: &[String]| {
        let mut out: Vec<String> = Vec::new();
        for n in cur.iter().chain(add) {
            if !rem.contains(n) && !out.contains(n) {
                out.push(n.clone());
            }
        }
        out
    };
    (apply(current.0, add.0, remove.0), apply(current.1, add.1, remove.1))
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
    if !p.services.protect.is_empty() {
        out.push_str("owner protection rules:\n");
        for line in protect_rules(p).lines() {
            out.push_str(&format!("  {line}\n"));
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

/// A device's update settings, as `overseer settings show` prints them.
pub fn settings(i: &SettingsInfo) -> String {
    let m = &i.managed;
    let mut out =
        format!("update settings (policy file {}{}, revision {})\n", i.path, if i.exists { "" } else { ", not created yet" }, i.revision);
    out.push_str(&format!(
        "  upgrade:  {}\n  cache:    {}\n",
        match m.upgrade_mode {
            overseer_proto::UpgradeMode::Full => "full-upgrade (may remove packages)",
            overseer_proto::UpgradeMode::Safe => "safe (never removes a package)",
        },
        match m.cache_clean {
            overseer_proto::CacheClean::All => "clean the whole download cache",
            overseer_proto::CacheClean::Obsolete => "clean only obsolete downloads",
        }
    ));
    let skips: Vec<&str> = m.skip.iter().map(|s| s.name()).collect();
    out.push_str(&format!("  skipped stages: {}\n", if skips.is_empty() { "(none)".into() } else { skips.join(", ") }));
    if m.locks.is_empty() {
        out.push_str("  locked applications: (none)\n");
    } else {
        out.push_str("  locked applications:\n");
        for l in &m.locks {
            let held = if i.locks_applied.iter().any(|p| p == l.package.as_str()) { "held" } else { "NOT held by the package manager" };
            out.push_str(&format!(
                "    {}  {}{}  [{held}]\n",
                l.package,
                l.version.as_deref().map(|v| format!("at {v}")).unwrap_or_else(|| "version not recorded".into()),
                l.since.as_deref().map(|d| format!(", since {d}")).unwrap_or_default()
            ));
        }
    }
    let f = &i.file;
    if !f.hold.is_empty() || !f.skip.is_empty() || f.upgrade_mode.is_some() || f.cache_clean.is_some() {
        out.push_str(&format!(
            "  also set by hand in the file (not changed here): hold [{}] skip [{}]{}{}\n",
            f.hold.join(" "),
            f.skip.join(" "),
            f.upgrade_mode.map(|m| format!(" upgrade-mode {}", m.name())).unwrap_or_default(),
            f.cache_clean.map(|m| format!(" cache-clean {}", m.name())).unwrap_or_default()
        ));
    }
    if !i.writable {
        out.push_str(&format!("  READ-ONLY: {}\n", i.note));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn terminal_control_characters_from_a_server_are_shown_not_sent() {
        assert_eq!(printable("plain text\twith a tab\nand a line"), "plain text\twith a tab\nand a line");
        assert_eq!(printable("\u{1b}[2J\u{1b}]0;title\u{7}done\r"), "\\u{1b}[2J\\u{1b}]0;title\\u{7}done\\r");
        assert_eq!(printable("héllo ✓"), "héllo ✓");
        let doc = json!({"pending":true,"apt":{"upgrade":[{"package":"evil\u{1b}[31m","old":"1","new":"2"}]}});
        assert!(!printable(&plan(&doc)).contains('\u{1b}'));
    }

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

#[cfg(test)]
mod access_tests {
    use super::adjusted_access;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn adding_and_removing_keep_order_and_drop_duplicates() {
        let (u, g) = adjusted_access((&v(&["alice", "bob"]), &v(&["ops"])), (&v(&["carol", "alice"]), &v(&["dev"])), (&v(&["bob"]), &[]));
        assert_eq!((u, g), (v(&["alice", "carol"]), v(&["ops", "dev"])));
        let (u, g) = adjusted_access((&v(&["alice"]), &[]), (&[], &[]), (&v(&["alice"]), &[]));
        assert!(u.is_empty() && g.is_empty());
    }
}

// ---- the service manager's text (sections 8 and 11 of docs/SERVICES_MANAGER.md) ----------------------------------------

/// The parameters a protection sentence takes, for a unit and the unit or port it traces to.
fn unit_params(unit: &str, via: Option<&str>) -> overseer_proto::services::Params {
    let p = overseer_proto::services::Params::new().with("unit", unit);
    match via {
        Some(v) => p.with("via", v),
        None => p,
    }
}

/// The host's own sentence for why `action` is not allowed on this unit, or `None` when it is (or the host is too old to
/// say: an older daemon sends no `actions`, and then its own refusal is the answer). Every surface prints this one text.
pub fn service_refusal(info: &overseer_proto::UnitInfo, action: overseer_proto::ServiceAction) -> Option<String> {
    action_refusal(info, overseer_proto::ActionKey::from(action), false)
}

/// [`service_refusal`] for any action key, an override edit included (`override_edit` picks "changed" over "controlled").
pub fn action_refusal(info: &overseer_proto::UnitInfo, key: overseer_proto::ActionKey, override_edit: bool) -> Option<String> {
    use overseer_proto::services::{ReasonCode, refusal_for};
    let a = info.actions.iter().find(|a| a.action == key)?;
    if a.allowed {
        return None;
    }
    let params = unit_params(&info.name, a.via.as_deref());
    Some(match a.reason {
        Some(reason) => refusal_for(reason, &params, override_edit),
        None => refusal_for(ReasonCode::Unknown, &params, override_edit),
    })
}

/// Whether the host would run this action as a guarded restart (a lifeline, or a unit the owner marked guarded).
pub fn service_is_guarded_restart(info: &overseer_proto::UnitInfo, action: overseer_proto::ServiceAction) -> bool {
    info.actions
        .iter()
        .find(|a| a.action == overseer_proto::ActionKey::from(action))
        .is_some_and(|a| a.allowed && a.reason == Some(overseer_proto::ReasonCode::GuardedRestart))
}

/// The owner's protection rules, one per line (`service protect list`).
pub fn protect_rules(p: &Policy) -> String {
    if p.services.protect.is_empty() {
        return "no owner protection rules (the built-in protection always applies)\n".into();
    }
    let mut out = String::new();
    for r in &p.services.protect {
        let level = match r.level {
            overseer_proto::ProtectionLevel::Blocked => "blocked",
            overseer_proto::ProtectionLevel::Guarded => "guarded",
            overseer_proto::ProtectionLevel::Warn => "warn",
        };
        out.push_str(&format!("{:<36} {:<8} {}\n", r.pattern, level, r.why));
    }
    out
}

/// The sentence a person is shown before an allowed action on a unit that needs care (a warning), or `None`.
pub fn service_care(info: &overseer_proto::UnitInfo, action: overseer_proto::ServiceAction) -> Option<String> {
    let a = info.actions.iter().find(|a| a.action == overseer_proto::ActionKey::from(action))?;
    if !a.allowed {
        return None;
    }
    let params = unit_params(&info.name, a.via.as_deref());
    a.reason.map(|reason| overseer_proto::services::refusal_for(reason, &params, false))
}

/// The sentence for a daemon that lacks a feature this command needs.
pub fn old_daemon(feature: &str) -> String {
    use overseer_proto::services::{Params, ReasonCode, refusal};
    refusal(ReasonCode::OldDaemon, &Params::new().with("feature", feature))
}

pub fn has_feature(s: &StatusInfo, feature: &str) -> bool {
    s.features.iter().any(|f| f == feature)
}

/// `5s ago`, `3m ago`, `2h ago`, `2d ago`.
pub fn ago(now: u64, then: u64) -> String {
    let d = now.saturating_sub(then);
    match d {
        0..=59 => format!("{d}s ago"),
        60..=3599 => format!("{}m ago", d / 60),
        3600..=86_399 => format!("{}h ago", d / 3600),
        _ => format!("{}d ago", d / 86_400),
    }
}

/// `900 B`, `14 MB`, `1.5 GB` (binary units, the way `systemctl status` prints them).
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 10.0 { format!("{} {}", v.round() as u64, UNITS[i]) } else { format!("{v:.1} {}", UNITS[i]) }
}

fn state_word(active: &str, sub: &str) -> String {
    match active {
        "inactive" => "stopped".into(),
        "active" if !sub.is_empty() => sub.into(),
        other => other.into(),
    }
}

/// The notes of one row, each from the wording table's short form.
fn row_notes(r: &overseer_proto::UnitRow) -> String {
    use overseer_proto::services::reason_words;
    let mut notes: Vec<String> = Vec::new();
    if let Some(p) = &r.protection {
        notes.push(reason_words(p.reason).short.to_string());
    }
    if r.failed && !r.result.is_empty() {
        notes.push(format!("failed: {}", r.result));
    }
    if r.has_override {
        notes.push("override".into());
    }
    if r.needs_restart == Some(true) {
        notes.push("needs restart".into());
    }
    notes.retain(|n| !n.is_empty());
    notes.join("; ")
}

/// The unit list as a table, then one footer line (`3 of 214 shown`) and the daemon's notes.
pub fn units(rows: &[overseer_proto::UnitRow], total: u32, truncated: bool, notes: &[String], taken_at: u64, filter_words: &str) -> String {
    let width = rows.iter().map(|r| r.name.chars().count()).max().unwrap_or(4).clamp(4, 48);
    let mut out = format!("{:<width$}  {:<10} {:<9} {:<10} {:<8} NOTES\n", "UNIT", "STATE", "AT BOOT", "SINCE", "MEMORY");
    for r in rows {
        let since = r.since.map_or("-".to_string(), |t| ago(taken_at, t));
        let mem = r.memory_bytes.map_or("-".to_string(), bytes);
        out.push_str(&format!(
            "{:<width$}  {:<10} {:<9} {:<10} {:<8} {}\n",
            r.name,
            state_word(&r.active, &r.sub),
            if r.enablement.is_empty() { "-" } else { &r.enablement },
            since,
            mem,
            row_notes(r)
        ));
    }
    let more = if truncated { ", the list was cut" } else { "" };
    out.push_str(&format!("{} of {total} shown{more}{filter_words}\n", rows.len()));
    for n in notes {
        out.push_str(&format!("note: {n}\n"));
    }
    out
}

/// One unit: what it is, its state, what may be done to it and why not, then its unit file.
pub fn unit_detail(i: &overseer_proto::UnitInfo) -> String {
    use overseer_proto::ActionKey;
    use overseer_proto::services::{Params, reason_words, refusal_for};
    let mut out = format!("{}{}\n", i.name, if i.description.is_empty() { String::new() } else { format!(" - {}", i.description) });
    let kind = i.kind.map_or(String::new(), |k| format!("{} ", k.word()));
    out.push_str(&format!("state: {kind}{} ({}), at boot: {}\n", i.active, i.sub, if i.enabled.is_empty() { "-" } else { &i.enabled }));
    if !i.since.is_empty() {
        out.push_str(&format!("since: {}\n", i.since));
    }
    let mut facts: Vec<String> = Vec::new();
    if let Some(p) = i.main_pid.filter(|p| *p > 0) {
        facts.push(format!("pid {p}"));
    }
    if let Some(m) = i.memory_bytes {
        facts.push(format!("memory {}", bytes(m)));
    }
    if let Some(c) = i.cpu_secs {
        facts.push(format!("cpu {c} s"));
    }
    if let Some(n) = i.n_restarts {
        facts.push(format!("{n} restarts"));
    }
    if !facts.is_empty() {
        out.push_str(&format!("{}\n", facts.join(", ")));
    }
    if !i.result.is_empty() && i.result != "success" {
        out.push_str(&format!("last result: {}\n", i.result));
    }
    if let Some(n) = i.needs_restart {
        out.push_str(&format!("needs a restart: {}\n", if n { "yes" } else { "no" }));
    }
    if let Some(p) = &i.protection {
        let params: Params = unit_params(&i.name, p.via.as_deref());
        out.push_str(&format!(
            "{}: {}\n",
            if p.level == overseer_proto::ProtectionLevel::Warn { "caution" } else { "protected" },
            refusal_for_bare(p.reason, &params)
        ));
    }
    for n in &i.policy_notes {
        out.push_str(&format!("note: {}\n", refusal_for_bare(n.reason, &unit_params(&i.name, n.via.as_deref()))));
    }
    let list = |label: &str, v: &[String]| if v.is_empty() { String::new() } else { format!("{label}: {}\n", v.join(" ")) };
    out.push_str(&list("also known as", &i.aliases.iter().filter(|a| **a != i.name).cloned().collect::<Vec<_>>()));
    out.push_str(&list("starts", &i.triggers));
    out.push_str(&list("started by", &i.triggered_by));
    out.push_str(&list("required by", &i.required_by));
    out.push_str(&list("wanted by", &i.wanted_by));
    if !i.fragment_path.is_empty() {
        out.push_str(&format!("file: {}\n", i.fragment_path));
    }
    if !i.package.is_empty() {
        out.push_str(&format!("package: {}\n", i.package));
    }
    if !i.override_settings.is_empty() || i.override_foreign {
        out.push_str(&format!(
            "override: {} ({} setting{}{})\n",
            i.override_path,
            i.override_settings.len(),
            if i.override_settings.len() == 1 { "" } else { "s" },
            if i.override_foreign { ", with hand-written parts" } else { "" }
        ));
    }
    if i.actions.is_empty() {
        out.push_str("what may be done: this host's Overseer does not say (it is older than services/1)\n");
    } else {
        let may: Vec<&str> = i
            .actions
            .iter()
            .filter(|a| a.allowed && a.action.control().is_some_and(|c| !c.now()))
            .map(|a| overseer_proto::services::action_words(a.action.control().unwrap_or(overseer_proto::ServiceAction::Start)).cli)
            .collect();
        out.push_str(&format!("may be done here: {}\n", if may.is_empty() { "nothing (read only)".to_string() } else { may.join(", ") }));
        for a in i.actions.iter().filter(|a| !a.allowed && a.action != ActionKey::OverrideSet && a.action != ActionKey::OverrideRemove) {
            if let (Some(c), Some(reason)) = (a.action.control(), a.reason) {
                if !c.now() && reason_words(reason).protection {
                    continue; // the protection sentence above already says it
                }
                if !c.now() {
                    out.push_str(&format!(
                        "  not {}: {}\n",
                        overseer_proto::services::action_words(c).cli,
                        refusal_for(reason, &unit_params(&i.name, a.via.as_deref()), false)
                    ));
                }
            }
        }
    }
    if !i.text.is_empty() {
        out.push_str(&format!("\nunit file{}:\n{}\n", if i.text_clipped { " (cut)" } else { "" }, i.text.trim_end()));
    }
    out
}

/// The sentence of a reason with no refusal prefix, for a note.
fn refusal_for_bare(reason: overseer_proto::ReasonCode, params: &overseer_proto::services::Params) -> String {
    overseer_proto::services::refusal(reason, params)
}

/// The journal lines, one per line: time, priority word, who, text. Untrusted text: the caller prints it through [`printable`].
pub fn journal(lines: &[overseer_proto::JournalLine], truncated: bool) -> String {
    let mut out = String::new();
    for l in lines {
        let prio = match l.prio {
            0..=2 => "crit",
            3 => "err",
            4 => "warn",
            5 => "notice",
            6 => "info",
            _ => "debug",
        };
        out.push_str(&format!("{} {prio:<6} {}: {}\n", time(l.at), l.who, l.text));
    }
    if lines.is_empty() {
        out.push_str("no journal lines\n");
    }
    if truncated {
        out.push_str("(the reply was cut; ask for fewer lines)\n");
    }
    out
}

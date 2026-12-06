//! `overseer schedule preview`: reading a schedule document, evaluating it on this computer (`--local`) and printing a
//! preview the way a person reads it. The calendar maths is the `overseer-schedule` crate's, the same code the daemon
//! runs, so a local preview and a server preview of one document differ only in whose time zone data was used.

use overseer_proto::schedule::findings::Severity;
use overseer_proto::schedule::preview::{
    Computed, NeverReason, PreviewItem, PreviewRun, PreviewSkip, SchedulePreview, SkipReason, ZoneSourceKind,
};
use overseer_proto::schedule::{Schedule, consts};
use overseer_schedule::{JiffZones, PreviewRequest, ZoneSource, format_utc, parse_instant, preview};
use std::io::Read;
use std::path::Path;

/// The largest document the command reads.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

pub const OLD_DAEMON_HINT: &str =
    "this daemon is older than this command and cannot preview schedules; use --local for a preview computed here";

/// A schedule document from a file, or from standard input for `-`. Refuses more than [`MAX_FILE_BYTES`], and parses
/// with the protocol's own types so a mistyped field or a bad `HH:MM` fails with serde's line and column.
pub fn read_schedule(path: &str, stdin: &mut dyn Read) -> Result<Schedule, String> {
    let mut text = String::new();
    let (what, n) = if path == "-" {
        let n = stdin.take(MAX_FILE_BYTES + 1).read_to_string(&mut text).map_err(|e| format!("cannot read standard input: {e}"))?;
        ("standard input".to_string(), n as u64)
    } else {
        let file = std::fs::File::open(Path::new(path)).map_err(|e| format!("cannot read {path}: {e}"))?;
        let n = file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text).map_err(|e| format!("cannot read {path}: {e}"))?;
        (path.to_string(), n as u64)
    };
    if n > MAX_FILE_BYTES {
        return Err(format!("{what} is larger than {} KiB; a schedule document is never that big", MAX_FILE_BYTES / 1024));
    }
    serde_json::from_str(&text).map_err(|e| format!("{what} is not a valid schedule document: {e}"))
}

/// `--zone` stands in for the zone `tz: "host"` means, so it is an error for any other document.
pub fn check_zone_flag(schedule: &Schedule, zone: Option<&str>) -> Result<(), String> {
    match zone {
        Some(_) if schedule.when.tz != "host" => Err("--zone only applies to a schedule whose tz is \"host\"".into()),
        _ => Ok(()),
    }
}

/// Evaluate on this computer with its own time zone data (or the bundled copy). `zone` pins what `tz: "host"` means.
pub fn preview_local(zones: &dyn ZoneSource, schedule: &Schedule, count: u8, from: Option<i64>, now: i64) -> SchedulePreview {
    preview(zones, &PreviewRequest { schedule, count, from, now, computed_by: Computed::Local, extra_findings: &[] })
}

pub fn local_zones(zone: Option<&str>) -> JiffZones {
    let z = JiffZones::from_env();
    match zone {
        Some(name) => z.with_host_zone(Some(name.to_string())),
        None => z,
    }
}

/// `--from` and the hidden `--now`.
pub fn parse_time_flag(flag: &str, text: &str) -> Result<i64, String> {
    parse_instant(text).map_err(|e| format!("{flag}: {e}"))
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn utc_text(at: i64) -> String {
    format_utc(at).replacen('T', " ", 1)
}

/// The date and the `HH:MM` of `2026-12-08T03:30:00`. A reply comes from another program (a daemon, maybe an older
/// one), so a text that is not that shape is shown as it is instead of being cut at a fixed place and panicking.
fn date_and_hm(local: &str) -> (&str, &str) {
    (local.get(..10).unwrap_or(local), local.get(11..16).unwrap_or(""))
}

/// `Tue 2026-12-08 03:30-03:50 CST`: the time range in the zone, with the zone's own abbreviation or its offset.
fn local_range(r: &PreviewRun) -> String {
    let abbrev = r.zone_abbrev.clone().unwrap_or_else(|| offset_text(r.utc_offset_secs));
    let ((date, start), (end_date, end_hm)) = (date_and_hm(&r.local_due), date_and_hm(&r.local_latest));
    if r.latest == r.due {
        return format!("{} {date} {start} {abbrev}", r.weekday.short_name());
    }
    let end = if end_date == date { end_hm.to_string() } else { format!("{end_date} {end_hm}") };
    format!("{} {date} {start}-{end} {abbrev}", r.weekday.short_name())
}

fn offset_text(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 3600, a / 60 % 60)
}

fn utc_range(r: &PreviewRun) -> String {
    if r.latest == r.due {
        return utc_text(r.due);
    }
    let start = utc_text(r.due);
    let end = utc_text(r.latest);
    match (start.get(..10), end.get(..10), end.get(11..)) {
        (Some(a), Some(b), Some(time)) if a == b => format!("{start} to {time}"),
        _ => format!("{start} to {end}"),
    }
}

fn date_of(key: &str) -> &str {
    key.split('T').next().unwrap_or(key)
}

fn skip_line(s: &PreviewSkip) -> String {
    let why = match s.reason {
        SkipReason::Blackout => "blackout",
        SkipReason::Window => "outside the window",
    };
    let (a, b) = (date_of(&s.first_slot), date_of(&s.last_slot));
    let span = if a == b { a.to_string() } else { format!("{a} to {b}") };
    let n = if s.count == 1 { "1 time".to_string() } else { format!("{} times", s.count) };
    format!("not run ({why}): {span} ({n})")
}

fn zone_line(p: &SchedulePreview) -> Option<String> {
    let z = p.zone.as_ref()?;
    let by = match p.computed_by {
        Computed::Host => "computed by the server",
        Computed::Local => "computed here, not by the server",
    };
    match z.source {
        ZoneSourceKind::None => Some(format!("Time zone data: not needed ({by})")),
        kind => {
            let src = if kind == ZoneSourceKind::System { "system" } else { "bundled" };
            let version = z.tzdata_version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
            Some(format!("Time zone data: {src}{version} ({by})"))
        }
    }
}

/// The preview as text, headed by the document's own title and id. Times are the schedule's local time first, UTC second.
pub fn render(schedule: &Schedule, p: &SchedulePreview) -> String {
    let mut out = format!("{} ({}): {}\n", schedule.title, schedule.id, if p.valid { "valid" } else { "not valid" });
    if let Some(s) = &p.sentence {
        out.push_str(s);
        out.push('\n');
    }
    if let Some(l) = zone_line(p) {
        out.push_str(&l);
        out.push('\n');
    }
    if p.computed_by == Computed::Local {
        out.push_str("This is a local preview. Run it without --local for the server's own answer.\n");
    }
    if p.valid {
        out.push('\n');
        if p.runs == 0 && p.items.is_empty() {
            out.push_str(&format!("No runs after {}\n", utc_text(p.from)));
        } else {
            out.push_str(&format!("Next {} run{} after {}\n", p.runs, if p.runs == 1 { "" } else { "s" }, utc_text(p.from)));
            let width = p
                .items
                .iter()
                .filter_map(|i| if let PreviewItem::Run(r) = i { Some(local_range(r).len()) } else { None })
                .max()
                .unwrap_or(5)
                .max("Local".len());
            out.push_str(&format!("  {:>2}  {:<width$}  {}\n", "#", "Local", "UTC"));
            let mut n = 0;
            for item in &p.items {
                match item {
                    PreviewItem::Run(r) => {
                        n += 1;
                        out.push_str(&format!("  {n:>2}  {:<width$}  {}\n", local_range(r), utc_range(r)));
                    }
                    PreviewItem::Skipped(s) => out.push_str(&format!("  {:>2}  {}\n", "-", skip_line(s))),
                }
            }
            if p.more {
                out.push_str("  (more follow; raise --count to see them)\n");
            }
        }
        if let Some(n) = &p.never_fires {
            let kind = match n.reason {
                NeverReason::RuleEnded => "rule ended",
                NeverReason::Blackouts => "blackouts",
                NeverReason::Window => "window",
                NeverReason::SearchLimit => "search limit",
            };
            out.push_str(&format!("This schedule never fires ({kind}): {}\n", n.message));
        }
    }
    let notes: Vec<_> = p.findings.iter().filter(|f| f.severity == Severity::Info).collect();
    let rest: Vec<_> = p.findings.iter().filter(|f| f.severity != Severity::Info).collect();
    out.push_str("\nNotes\n");
    if notes.is_empty() {
        out.push_str("  (none)\n");
    }
    for f in notes {
        out.push_str(&format!("  info  {}\n", f.message));
    }
    out.push_str("Warnings and errors\n");
    if rest.is_empty() {
        out.push_str("  (none)\n");
    }
    for f in rest {
        let tag = if f.severity == Severity::Error { "error" } else { "warning" };
        out.push_str(&format!("  {tag}  {}  ({})\n", f.message, f.path));
    }
    if let Some(h) = &p.content_hash {
        out.push_str(&format!("\nContent hash {h}\n"));
    }
    out
}

/// What the preview's count and limits are, for the help text.
pub fn count_range() -> (u8, u8) {
    consts::PREVIEW_COUNT
}

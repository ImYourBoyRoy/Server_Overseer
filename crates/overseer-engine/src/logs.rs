//! The run log, its rotation and the run summary `last-run.json` (port of `logs.py`).
//!
//! The daemon's own job log is the screen of a run; this is the file the Python tool wrote beside it: a private log
//! with the full detail, a `.json` summary next to it, and `last-run.json`, the stable path a monitor can poll.

use crate::utc_timestamp;
use regex::Regex;
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

pub const DEFAULT_KEEP: u64 = 30;
pub const DEFAULT_MAX_AGE_DAYS: u64 = 90;
pub const DEFAULT_LOG_DIR: &str = "/var/log/update-clean";
pub const SUMMARY_LATEST: &str = "last-run.json";

/// This tool's names and the v2 Bash names (`YYYYmmdd-HHMMSS[.xxxxxx|-pid].log`), so rotation never touches a file
/// that is not ours.
static LOG_NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{8}-\d{6}([.-][A-Za-z0-9_]+)?\.log$").unwrap());

/// Write `text` to `path` atomically with mode 0600.
pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.tmp"));
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, path)
}

/// The summary next to its log, and `latest` beside both. Keys are sorted and the text is indented by two spaces,
/// as the reference writes it.
pub fn write_summary(log_path: &Path, doc: &Value, latest: &str) -> std::io::Result<PathBuf> {
    let text = sorted_pretty(doc);
    let sibling = log_path.with_extension("json");
    write_private(&sibling, &text)?;
    if let Some(dir) = log_path.parent() {
        write_private(&dir.join(latest), &text)?;
    }
    Ok(sibling)
}

/// `json.dumps(indent=2, sort_keys=True) + "\n"`. serde_json's maps are sorted already (no `preserve_order`).
fn sorted_pretty(doc: &Value) -> String {
    let mut text = serde_json::to_string_pretty(doc).expect("a JSON value always serialises");
    text.push('\n');
    text
}

/// `<dir>/YYYYmmdd-HHMMSS-<pid>.log`, with the directory made private. The time is UTC (the reference used local
/// time, which needs a time-zone database).
pub fn new_log_path(dir: &Path, now: SystemTime) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let stamp: String = utc_timestamp(now).chars().filter(|c| c.is_ascii_digit()).collect(); // 20261202093000
    let (day, time) = stamp.split_at(8);
    Ok(dir.join(format!("{day}-{time}-{}.log", std::process::id())))
}

/// An append-only private log file.
pub struct LogFile {
    file: File,
}

impl LogFile {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        Ok(Self { file: OpenOptions::new().create(true).append(true).mode(0o600).open(path)? })
    }

    pub fn line(&mut self, text: &str) {
        let _ = writeln!(self.file, "{text}");
    }
}

/// Delete the oldest logs beyond `keep` (the current log counts toward it) and any older than `max_age_days`. Returns
/// the number removed.
pub fn rotate_logs(dir: &Path, keep: Option<u64>, max_age_days: Option<u64>, now: SystemTime, current: Option<&Path>) -> usize {
    let Ok(read) = std::fs::read_dir(dir) else { return 0 };
    let mut entries: Vec<(SystemTime, PathBuf)> = read
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| LOG_NAME.is_match(n)))
        .map(|e| e.path())
        .filter(|p| p.is_file() && Some(p.as_path()) != current)
        .filter_map(|p| Some((p.metadata().ok()?.modified().ok()?, p)))
        .collect();
    entries.sort_by_key(|e| std::cmp::Reverse(e.0)); // newest first
    let allowed_others = keep.map(|k| k.saturating_sub(u64::from(current.is_some())) as usize);
    let mut removed = 0;
    for (index, (mtime, path)) in entries.iter().enumerate() {
        let too_many = allowed_others.is_some_and(|a| index >= a);
        let too_old = max_age_days.is_some_and(|d| now.duration_since(*mtime).is_ok_and(|age| age > Duration::from_secs(d * 86_400)));
        if (too_many || too_old) && std::fs::remove_file(path).is_ok() {
            removed += 1;
            let _ = std::fs::remove_file(path.with_extension("json")); // its summary goes with it
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn touch(dir: &Path, name: &str, age_days: u64, now: SystemTime) {
        let p = dir.join(name);
        std::fs::write(&p, "x").unwrap();
        let f = File::options().write(true).open(&p).unwrap();
        f.set_modified(now - Duration::from_secs(age_days * 86_400)).unwrap();
    }

    #[test]
    fn log_names_are_timestamped_in_utc_with_the_pid() {
        let dir = tempfile::tempdir().unwrap();
        let p = new_log_path(&dir.path().join("logs"), UNIX_EPOCH + Duration::from_secs(1_796_203_800)).unwrap();
        assert_eq!(p.file_name().unwrap().to_string_lossy(), format!("20261202-093000-{}.log", std::process::id()));
        assert!(LOG_NAME.is_match(p.file_name().unwrap().to_str().unwrap()));
    }

    #[test]
    fn rotation_keeps_the_newest_and_the_current_counts_and_foreign_files_are_never_touched() {
        let dir = tempfile::tempdir().unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_796_203_800);
        for (i, name) in
            ["20261201-010101-1.log", "20261130-010101-2.log", "20261129-010101-3.log", "20261128-010101-4.log"].iter().enumerate()
        {
            touch(dir.path(), name, i as u64 + 1, now);
            touch(dir.path(), &name.replace(".log", ".json"), i as u64 + 1, now);
        }
        touch(dir.path(), "notes.log", 400, now);
        touch(dir.path(), "last-run.json", 400, now);
        let current = dir.path().join("20261202-093000-9.log");
        std::fs::write(&current, "x").unwrap();
        assert_eq!(rotate_logs(dir.path(), Some(3), None, now, Some(&current)), 2);
        let mut left: Vec<String> =
            std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(
            left,
            [
                "20261130-010101-2.json",
                "20261130-010101-2.log",
                "20261201-010101-1.json",
                "20261201-010101-1.log",
                "20261202-093000-9.log",
                "last-run.json",
                "notes.log"
            ]
        );
    }

    #[test]
    fn old_logs_go_by_age_and_a_missing_directory_is_fine() {
        let dir = tempfile::tempdir().unwrap();
        let now = UNIX_EPOCH + Duration::from_secs(1_796_203_800);
        touch(dir.path(), "20260101-000000.log", 100, now);
        touch(dir.path(), "20261201-000000.log", 1, now);
        assert_eq!(rotate_logs(dir.path(), None, Some(90), now, None), 1);
        assert!(dir.path().join("20261201-000000.log").exists());
        assert_eq!(rotate_logs(&dir.path().join("absent"), Some(1), Some(1), now, None), 0);
    }

    #[test]
    fn the_summary_is_private_sorted_and_refreshes_the_latest_pointer() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("20261202-093000-9.log");
        let doc = serde_json::json!({"zeta": 1, "alpha": {"b": 2, "a": 1}});
        let sibling = write_summary(&log, &doc, SUMMARY_LATEST).unwrap();
        assert_eq!(sibling, dir.path().join("20261202-093000-9.json"));
        let text = std::fs::read_to_string(&sibling).unwrap();
        assert_eq!(text, "{\n  \"alpha\": {\n    \"a\": 1,\n    \"b\": 2\n  },\n  \"zeta\": 1\n}\n");
        assert_eq!(std::fs::read_to_string(dir.path().join("last-run.json")).unwrap(), text);
        assert_eq!(std::fs::metadata(&sibling).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

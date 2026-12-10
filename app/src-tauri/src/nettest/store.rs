//! The last network-test results, kept so the window can show a trend ("94 Mbit/s, was 110"). Not secret and not
//! used for any decision: it is a bounded list in the app's own folder.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The newest records kept, and the most one record may take on disk.
pub const MAX_RECORDS: usize = 200;
const MAX_RECORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    /// `app`, `matrix` or `iperf`.
    pub kind: String,
    /// What was tested, for finding the previous run of the same thing (a host id, or `from>to`).
    pub key: String,
    pub at: u64,
    pub data: Value,
}

fn path() -> PathBuf {
    crate::registry::config_dir().join("nettests.json")
}

pub fn load_from(file: &Path) -> Result<Vec<Record>, String> {
    match std::fs::read_to_string(file) {
        Ok(t) => {
            let all: Vec<Record> = serde_json::from_str(&t).map_err(|e| format!("nettests.json could not be read: {e}"))?;
            Ok(all)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Add a record, newest last, dropping the oldest beyond the limit. A record that is too large is refused.
pub fn append_to(file: &Path, record: Record) -> Result<(), String> {
    if serde_json::to_string(&record).map(|s| s.len()).unwrap_or(usize::MAX) > MAX_RECORD_BYTES {
        return Err("that result is too large to keep".into());
    }
    let mut all = load_from(file).unwrap_or_default();
    all.push(record);
    if all.len() > MAX_RECORDS {
        let drop = all.len() - MAX_RECORDS;
        all.drain(..drop);
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_string(&all).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, file).map_err(|e| e.to_string())
}

pub fn load() -> Result<Vec<Record>, String> {
    load_from(&path())
}

/// Keep a result. A failure to save never fails the test itself.
pub fn keep(kind: &str, key: &str, at: u64, data: &impl Serialize) {
    if let Ok(data) = serde_json::to_value(data) {
        let _ = append_to(&path(), Record { kind: kind.into(), key: key.into(), at, data });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(i: u64) -> Record {
        Record { kind: "app".into(), key: "h".into(), at: i, data: serde_json::json!({ "i": i }) }
    }

    #[test]
    fn records_are_kept_newest_last_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sub").join("nettests.json");
        assert!(load_from(&file).unwrap().is_empty());
        for i in 0..(MAX_RECORDS as u64 + 5) {
            append_to(&file, rec(i)).unwrap();
        }
        let all = load_from(&file).unwrap();
        assert_eq!(all.len(), MAX_RECORDS);
        assert_eq!(all.first().unwrap().at, 5);
        assert_eq!(all.last().unwrap().at, MAX_RECORDS as u64 + 4);
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "private file");
    }

    #[test]
    fn an_oversize_record_is_refused_and_a_broken_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("n.json");
        let big = Record { kind: "app".into(), key: "h".into(), at: 1, data: Value::String("x".repeat(MAX_RECORD_BYTES + 1)) };
        assert!(append_to(&file, big).is_err());
        std::fs::write(&file, "not json").unwrap();
        assert!(load_from(&file).is_err());
    }
}

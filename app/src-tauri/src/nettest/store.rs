//! The last network-test results, kept so the window can show a trend ("94 Mbit/s, was 110"). Not secret and not
//! used for any decision. They live in the app's database (`crate::store`, newest `MAX_RECORDS`); a `nettests.json`
//! from an older version is imported once.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most one record may take.
pub const MAX_RECORD_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Record {
    /// `app`, `matrix` or `iperf`.
    pub kind: String,
    /// What was tested, for finding the previous run of the same thing (a host id, or `from>to`).
    pub key: String,
    pub at: u64,
    pub data: Value,
}

/// Oldest first.
pub fn load() -> Result<Vec<Record>, String> {
    let all = crate::store::with(|db| db.nettests())?;
    Ok(all.into_iter().map(|r| Record { kind: r.kind, key: r.key, at: r.at, data: r.data }).collect())
}

/// Add a record, dropping the oldest beyond the limit. A record that is too large is refused.
pub fn append(record: Record) -> Result<(), String> {
    if serde_json::to_string(&record.data).map(|s| s.len()).unwrap_or(usize::MAX) > MAX_RECORD_BYTES {
        return Err("that result is too large to keep".into());
    }
    crate::store::with(|db| db.add_nettest(&record.kind, &record.key, record.at, &record.data))
}

/// Keep a result. A failure to save never fails the test itself.
pub fn keep(kind: &str, key: &str, at: u64, data: &impl Serialize) {
    if let Ok(data) = serde_json::to_value(data) {
        let _ = append(Record { kind: kind.into(), key: key.into(), at, data });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::with_config;

    fn rec(i: u64) -> Record {
        Record { kind: "app".into(), key: "h".into(), at: i, data: serde_json::json!({ "i": i }) }
    }

    #[test]
    fn records_are_kept_oldest_first_and_an_oversize_one_is_refused() {
        with_config(|_| {
            assert!(load().unwrap().is_empty());
            for i in 0..5 {
                append(rec(i)).unwrap();
            }
            let all = load().unwrap();
            assert_eq!(all.iter().map(|r| r.at).collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
            let big = Record { kind: "app".into(), key: "h".into(), at: 1, data: Value::String("x".repeat(MAX_RECORD_BYTES + 1)) };
            assert!(append(big).is_err());
            keep("iperf", "a>b", 9, &serde_json::json!({ "mbps": 940 }));
            assert_eq!(load().unwrap().last().unwrap().key, "a>b");
        });
    }
}

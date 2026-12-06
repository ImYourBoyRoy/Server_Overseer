//! Parsers for `snap refresh --list` and `snap list --all` (port of `snapctl.py`).

use crate::pyutil::splitlines;
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapRefresh {
    pub name: String,
    pub version: String,
}

impl SnapRefresh {
    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "version": self.version})
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapRevision {
    pub name: String,
    pub revision: String,
}

impl SnapRevision {
    pub fn to_json(&self) -> Value {
        json!({"name": self.name, "revision": self.revision})
    }
}

/// Rows of `snap refresh --list`. "All snaps up to date." and headers yield nothing.
pub fn parse_refresh_list(text: &str) -> Vec<SnapRefresh> {
    splitlines(text)
        .into_iter()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 2 || matches!(f[0], "Name" | "All" | "No") {
                return None;
            }
            Some(SnapRefresh { name: f[0].into(), version: f[1].into() })
        })
        .collect()
}

/// Disabled (superseded, not running) revisions from `snap list --all`. snapd marks only inactive revisions
/// "disabled" in the Notes column (the last field, comma-separated), so the active revision is never returned.
pub fn parse_disabled_revisions(text: &str) -> Vec<SnapRevision> {
    splitlines(text)
        .into_iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if index == 0 || f.len() < 4 || !f[f.len() - 1].split(',').any(|n| n == "disabled") {
                return None;
            }
            Some(SnapRevision { name: f[0].into(), revision: f[2].into() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // From the reference's tests/test_parsers.py.
    const SNAP_LIST_ALL: &str = "Name              Version      Rev    Tracking       Publisher     Notes\n\
        android-studio    2026.2.2.10  252    latest/stable  snapcrafters* disabled,classic\n\
        android-studio    2026.2.2.11  254    latest/stable  snapcrafters* classic\n\
        bare              1.0          5      latest/stable  canonical**   base\n\
        firefox           150.0        9229   latest/stable  mozilla**     disabled\n\
        firefox           150.0.1      9300   latest/stable  mozilla**     -\n";

    fn pairs(rows: &[SnapRevision]) -> Vec<(&str, &str)> {
        rows.iter().map(|r| (r.name.as_str(), r.revision.as_str())).collect()
    }

    #[test]
    fn disabled_revisions_never_include_active() {
        assert_eq!(pairs(&parse_disabled_revisions(SNAP_LIST_ALL)), [("android-studio", "252"), ("firefox", "9229")]);
    }

    #[test]
    fn header_only_and_empty() {
        assert!(parse_disabled_revisions("Name Version Rev Tracking Publisher Notes\n").is_empty());
        assert!(parse_disabled_revisions("").is_empty());
        assert!(parse_disabled_revisions("h\nfoo 1 2 disabled\n").len() == 1, "four fields are enough");
        assert!(parse_disabled_revisions("h\nfoo 1 2\n").is_empty());
    }

    #[test]
    fn refresh_list() {
        let text = "Name  Version  Rev  Size  Publisher  Notes\nfirefox 151.0 9400 280MB mozilla** -\n";
        let rows = parse_refresh_list(text);
        assert_eq!(rows, [SnapRefresh { name: "firefox".into(), version: "151.0".into() }]);
        assert!(parse_refresh_list("All snaps up to date.\n").is_empty());
        assert!(parse_refresh_list("").is_empty());
        assert!(parse_refresh_list("No updates available\n").is_empty());
    }
}

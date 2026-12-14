//! The app's own database: one SQLite file, `overseer.db`, in the app's folder (`~/.config/overseer/`, mode 0600).
//!
//! It keeps what this computer has seen and done: the history of bulk runs, the bulk preferences, network test results,
//! each server's disk, memory and load trend, and a versioned copy of each server's configuration as the app last read
//! it (the daemon's policy, the update settings, the daemon's own facts, and a summary of the system: OS, kernel,
//! enabled services, listening ports, containers, virtual machines).
//!
//! **The server stays the authority.** The copy here is what was observed, with when; it is never pushed back on its
//! own. Restoring an older version goes through the daemon's typed operation with the revision it expects, like any
//! other edit, so a change made on the server meanwhile is refused rather than overwritten.
//!
//! Nothing here is a secret (passwords live only in the system keyring), and nothing here changes a machine. The older
//! JSON files (`history.json`, `bulk.json`, `nettests.json`) are imported once and renamed `*.imported`, never deleted.

pub mod observe;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE_NAME: &str = "overseer.db";
const SCHEMA_VERSION: i64 = 1;

/// Bounds, so the file stays small however long the app is used.
pub const MAX_RUNS: usize = 200;
pub const MAX_NETTESTS: usize = 1000;
/// One sample at most every ten minutes, 30 days per server.
pub const MIN_SAMPLE_GAP: i64 = 600;
pub const MAX_SAMPLES_PER_HOST: usize = 4320;
/// Versions kept per server and kind of configuration.
pub const MAX_VERSIONS: usize = 100;
/// The most one stored document may take.
pub const MAX_BODY_BYTES: usize = 256 * 1024;

/// What a stored configuration version is a copy of.
pub const KINDS: &[&str] = &["policy", "settings", "daemon", "system"];

pub struct Store {
    conn: Connection,
    path: PathBuf,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Sample {
    /// Epoch seconds.
    pub t: i64,
    pub disk: Option<i64>,
    pub mem: Option<i64>,
    /// One-minute load as a percentage of the cores.
    pub load: Option<i64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Version {
    pub id: i64,
    pub host: String,
    pub kind: String,
    /// When this exact content was first and last seen.
    pub first_seen: i64,
    pub last_seen: i64,
    /// The daemon's revision for a policy or settings version, when it reported one.
    pub revision: Option<String>,
    pub body: Value,
    /// The body of the version before it (same server and kind), so the window can say what changed. `None` for the
    /// first version the app ever saw.
    pub previous: Option<Value>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct NetRecord {
    pub kind: String,
    pub key: String,
    pub at: u64,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Info {
    pub path: String,
    pub bytes: u64,
    pub runs: u64,
    pub nettests: u64,
    pub samples: u64,
    pub versions: u64,
    /// Servers with anything stored.
    pub hosts: Vec<String>,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("the app's database: {e}")
}

fn text(v: &Value) -> Result<String, String> {
    let s = serde_json::to_string(v).map_err(err)?;
    if s.len() > MAX_BODY_BYTES {
        return Err("that record is too large to keep".into());
    }
    Ok(s)
}

fn parse(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

impl Store {
    /// Open (creating it, private) and bring the schema up to date, then import any older JSON files beside it.
    pub fn open(path: &Path) -> Result<Store, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
        }
        let conn = Connection::open(path).map_err(err)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(err)?;
        conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(err)?;
        let _: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |r| r.get(0)).map_err(err)?;
        conn.pragma_update(None, "foreign_keys", "ON").map_err(err)?;
        let store = Store { conn, path: path.to_path_buf() };
        store.migrate()?;
        if let Some(dir) = path.parent() {
            store.import_legacy(dir);
        }
        Ok(store)
    }

    fn migrate(&self) -> Result<(), String> {
        let v: i64 = self.conn.pragma_query_value(None, "user_version", |r| r.get(0)).map_err(err)?;
        if v > SCHEMA_VERSION {
            return Err(format!("it was written by a newer version of the app (schema {v}); update the app"));
        }
        if v < 1 {
            self.conn
                .execute_batch(
                    "BEGIN;
                     CREATE TABLE IF NOT EXISTS runs (id TEXT PRIMARY KEY, kind TEXT NOT NULL, started INTEGER NOT NULL, body TEXT NOT NULL);
                     CREATE INDEX IF NOT EXISTS runs_started ON runs (started DESC);
                     CREATE TABLE IF NOT EXISTS prefs (key TEXT PRIMARY KEY, body TEXT NOT NULL);
                     CREATE TABLE IF NOT EXISTS nettests (id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, key TEXT NOT NULL, at INTEGER NOT NULL, body TEXT NOT NULL);
                     CREATE INDEX IF NOT EXISTS nettests_key ON nettests (kind, key, at);
                     CREATE TABLE IF NOT EXISTS samples (host TEXT NOT NULL, t INTEGER NOT NULL, disk INTEGER, mem INTEGER, load INTEGER, PRIMARY KEY (host, t)) WITHOUT ROWID;
                     CREATE TABLE IF NOT EXISTS versions (id INTEGER PRIMARY KEY AUTOINCREMENT, host TEXT NOT NULL, kind TEXT NOT NULL, first_seen INTEGER NOT NULL, last_seen INTEGER NOT NULL, revision TEXT, body TEXT NOT NULL);
                     CREATE INDEX IF NOT EXISTS versions_host ON versions (host, kind, id DESC);
                     CREATE INDEX IF NOT EXISTS versions_seen ON versions (first_seen DESC);
                     CREATE TABLE IF NOT EXISTS imports (name TEXT PRIMARY KEY, at INTEGER NOT NULL);
                     PRAGMA user_version = 1;
                     COMMIT;",
                )
                .map_err(err)?;
        }
        Ok(())
    }

    /// Bring in the JSON files earlier versions of the app wrote, once, and rename them `*.imported` (kept, not
    /// deleted). A file that cannot be read is left exactly where it is and tried again next time.
    fn import_legacy(&self, dir: &Path) {
        let now = now();
        let done = |name: &str| -> bool {
            self.conn.query_row("SELECT 1 FROM imports WHERE name = ?1", [name], |_| Ok(())).optional().ok().flatten().is_some()
        };
        let finish = |name: &str| {
            let _ = self.conn.execute("INSERT OR REPLACE INTO imports (name, at) VALUES (?1, ?2)", params![name, now]);
            let from = dir.join(name);
            let _ = std::fs::rename(&from, dir.join(format!("{name}.imported")));
        };
        for name in ["history.json", "bulk.json", "nettests.json"] {
            let file = dir.join(name);
            if done(name) || !file.is_file() {
                continue;
            }
            let Ok(t) = std::fs::read_to_string(&file) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&t) else { continue };
            let ok = match name {
                "history.json" => {
                    v.as_array().is_some_and(|runs| runs.iter().filter(|r| crate::bulkstate::valid_run(r)).all(|r| self.put_run(r).is_ok()))
                }
                "bulk.json" => self.set_pref("bulk", &v).is_ok(),
                _ => v.as_array().is_some_and(|all| {
                    all.iter().all(|r| {
                        let (Some(kind), Some(key), Some(at)) = (
                            r.get("kind").and_then(Value::as_str),
                            r.get("key").and_then(Value::as_str),
                            r.get("at").and_then(Value::as_u64),
                        ) else {
                            return true;
                        };
                        self.add_nettest(kind, key, at, r.get("data").unwrap_or(&Value::Null)).is_ok()
                    })
                }),
            };
            if ok {
                finish(name);
            }
        }
    }

    // ---- runs ---------------------------------------------------------------------------------------------------

    /// Newest first.
    pub fn runs(&self) -> Result<Vec<Value>, String> {
        let mut st = self.conn.prepare("SELECT body FROM runs ORDER BY started DESC, id").map_err(err)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
        rows.map(|r| r.map(|s| parse(&s)).map_err(err)).collect()
    }

    /// Add a run, or replace the one with the same id, keeping the newest `MAX_RUNS`.
    pub fn put_run(&self, run: &Value) -> Result<(), String> {
        let id = run.get("id").and_then(Value::as_str).ok_or("a run needs an id")?;
        let kind = run.get("kind").and_then(Value::as_str).ok_or("a run needs a kind")?;
        let started = run.get("started").and_then(Value::as_u64).ok_or("a run needs a start time")? as i64;
        self.conn
            .execute(
                "INSERT OR REPLACE INTO runs (id, kind, started, body) VALUES (?1, ?2, ?3, ?4)",
                params![id, kind, started, text(run)?],
            )
            .map_err(err)?;
        self.conn
            .execute("DELETE FROM runs WHERE id NOT IN (SELECT id FROM runs ORDER BY started DESC, id LIMIT ?1)", [MAX_RUNS as i64])
            .map_err(err)?;
        Ok(())
    }

    // ---- preferences --------------------------------------------------------------------------------------------

    pub fn pref(&self, key: &str) -> Result<Option<Value>, String> {
        self.conn
            .query_row("SELECT body FROM prefs WHERE key = ?1", [key], |r| r.get::<_, String>(0))
            .optional()
            .map(|o| o.map(|s| parse(&s)))
            .map_err(err)
    }

    pub fn set_pref(&self, key: &str, value: &Value) -> Result<(), String> {
        self.conn.execute("INSERT OR REPLACE INTO prefs (key, body) VALUES (?1, ?2)", params![key, text(value)?]).map_err(err)?;
        Ok(())
    }

    // ---- network tests ------------------------------------------------------------------------------------------

    /// Oldest first, as the network view expects.
    pub fn nettests(&self) -> Result<Vec<NetRecord>, String> {
        let mut st = self.conn.prepare("SELECT kind, key, at, body FROM nettests ORDER BY at, id").map_err(err)?;
        let rows = st
            .query_map([], |r| {
                Ok(NetRecord { kind: r.get(0)?, key: r.get(1)?, at: r.get::<_, i64>(2)? as u64, data: parse(&r.get::<_, String>(3)?) })
            })
            .map_err(err)?;
        rows.map(|r| r.map_err(err)).collect()
    }

    pub fn add_nettest(&self, kind: &str, key: &str, at: u64, data: &Value) -> Result<(), String> {
        if kind.len() > 32 || key.len() > 256 {
            return Err("that result is not valid".into());
        }
        self.conn
            .execute("INSERT INTO nettests (kind, key, at, body) VALUES (?1, ?2, ?3, ?4)", params![kind, key, at as i64, text(data)?])
            .map_err(err)?;
        self.conn
            .execute(
                "DELETE FROM nettests WHERE id NOT IN (SELECT id FROM nettests ORDER BY at DESC, id DESC LIMIT ?1)",
                [MAX_NETTESTS as i64],
            )
            .map_err(err)?;
        Ok(())
    }

    // ---- trends -------------------------------------------------------------------------------------------------

    /// Keep a sample unless the newest one for that server is less than `MIN_SAMPLE_GAP` older (or newer). Returns
    /// whether it was kept.
    pub fn add_sample(&self, host: &str, s: Sample) -> Result<bool, String> {
        valid_host(host)?;
        let last: Option<i64> = self.conn.query_row("SELECT max(t) FROM samples WHERE host = ?1", [host], |r| r.get(0)).map_err(err)?;
        if last.is_some_and(|l| s.t - l < MIN_SAMPLE_GAP) {
            return Ok(false);
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO samples (host, t, disk, mem, load) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![host, s.t, s.disk, s.mem, s.load],
            )
            .map_err(err)?;
        self.conn
            .execute(
                "DELETE FROM samples WHERE host = ?1 AND t NOT IN (SELECT t FROM samples WHERE host = ?1 ORDER BY t DESC LIMIT ?2)",
                params![host, MAX_SAMPLES_PER_HOST as i64],
            )
            .map_err(err)?;
        Ok(true)
    }

    /// Bring in samples kept elsewhere (the window's old storage). Duplicates are ignored, the gap is not enforced
    /// (they were already spaced), and the per-server bound still applies.
    pub fn import_samples(&self, host: &str, samples: &[Sample]) -> Result<usize, String> {
        valid_host(host)?;
        let mut n = 0;
        for s in samples.iter().take(MAX_SAMPLES_PER_HOST) {
            n += self
                .conn
                .execute(
                    "INSERT OR IGNORE INTO samples (host, t, disk, mem, load) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![host, s.t, s.disk, s.mem, s.load],
                )
                .map_err(err)?;
        }
        self.conn
            .execute(
                "DELETE FROM samples WHERE host = ?1 AND t NOT IN (SELECT t FROM samples WHERE host = ?1 ORDER BY t DESC LIMIT ?2)",
                params![host, MAX_SAMPLES_PER_HOST as i64],
            )
            .map_err(err)?;
        Ok(n)
    }

    /// Oldest first, at most `limit` (the newest ones).
    pub fn samples(&self, host: &str, limit: usize) -> Result<Vec<Sample>, String> {
        let mut st = self
            .conn
            .prepare("SELECT t, disk, mem, load FROM (SELECT * FROM samples WHERE host = ?1 ORDER BY t DESC LIMIT ?2) ORDER BY t")
            .map_err(err)?;
        let rows = st
            .query_map(params![host, limit.min(MAX_SAMPLES_PER_HOST) as i64], |r| {
                Ok(Sample { t: r.get(0)?, disk: r.get(1)?, mem: r.get(2)?, load: r.get(3)? })
            })
            .map_err(err)?;
        rows.map(|r| r.map_err(err)).collect()
    }

    // ---- configuration versions ---------------------------------------------------------------------------------

    /// Record what a server's configuration of one kind looks like now. When it is the same as the newest version
    /// kept, only its "last seen" time moves; otherwise a new version is added. Returns whether a new version was added.
    pub fn observe(&self, host: &str, kind: &str, at: i64, revision: Option<&str>, body: &Value) -> Result<bool, String> {
        valid_host(host)?;
        if !KINDS.contains(&kind) {
            return Err(format!("unknown kind of configuration {kind:?}"));
        }
        let body_text = text(body)?;
        let newest: Option<(i64, String)> = self
            .conn
            .query_row("SELECT id, body FROM versions WHERE host = ?1 AND kind = ?2 ORDER BY id DESC LIMIT 1", params![host, kind], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .map_err(err)?;
        if let Some((id, old)) = &newest
            && *old == body_text
        {
            self.conn
                .execute(
                    "UPDATE versions SET last_seen = max(last_seen, ?1), revision = coalesce(?2, revision) WHERE id = ?3",
                    params![at, revision, id],
                )
                .map_err(err)?;
            return Ok(false);
        }
        self.conn
            .execute(
                "INSERT INTO versions (host, kind, first_seen, last_seen, revision, body) VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
                params![host, kind, at, revision, body_text],
            )
            .map_err(err)?;
        self.conn
            .execute(
                "DELETE FROM versions WHERE host = ?1 AND kind = ?2 AND id NOT IN (SELECT id FROM versions WHERE host = ?1 AND kind = ?2 ORDER BY id DESC LIMIT ?3)",
                params![host, kind, MAX_VERSIONS as i64],
            )
            .map_err(err)?;
        Ok(true)
    }

    fn version_rows(&self, sql: &str, args: impl rusqlite::Params) -> Result<Vec<Version>, String> {
        let mut st = self.conn.prepare(sql).map_err(err)?;
        let rows = st
            .query_map(args, |r| {
                Ok(Version {
                    id: r.get(0)?,
                    host: r.get(1)?,
                    kind: r.get(2)?,
                    first_seen: r.get(3)?,
                    last_seen: r.get(4)?,
                    revision: r.get(5)?,
                    body: parse(&r.get::<_, String>(6)?),
                    previous: r.get::<_, Option<String>>(7)?.map(|s| parse(&s)),
                })
            })
            .map_err(err)?;
        rows.map(|r| r.map_err(err)).collect()
    }

    const VERSION_COLUMNS: &str = "v.id, v.host, v.kind, v.first_seen, v.last_seen, v.revision, v.body,
        (SELECT p.body FROM versions p WHERE p.host = v.host AND p.kind = v.kind AND p.id < v.id ORDER BY p.id DESC LIMIT 1)";

    /// One server's versions, newest first, optionally of one kind.
    pub fn versions(&self, host: &str, kind: Option<&str>, limit: usize) -> Result<Vec<Version>, String> {
        let sql = format!(
            "SELECT {} FROM versions v WHERE v.host = ?1 AND (?2 IS NULL OR v.kind = ?2) ORDER BY v.id DESC LIMIT ?3",
            Self::VERSION_COLUMNS
        );
        self.version_rows(&sql, params![host, kind, limit.min(MAX_VERSIONS * KINDS.len()) as i64])
    }

    /// Changes across the fleet first seen at or after `since`: versions that have an earlier version to compare
    /// with (the very first copy of a server is not a change). Newest first.
    pub fn changes_since(&self, since: i64, limit: usize) -> Result<Vec<Version>, String> {
        let sql = format!(
            "SELECT {} FROM versions v WHERE v.first_seen >= ?1
               AND EXISTS (SELECT 1 FROM versions p WHERE p.host = v.host AND p.kind = v.kind AND p.id < v.id)
             ORDER BY v.first_seen DESC, v.id DESC LIMIT ?2",
            Self::VERSION_COLUMNS
        );
        self.version_rows(&sql, params![since, limit.min(500) as i64])
    }

    /// The newest stored version of one kind for one server.
    #[cfg(test)]
    pub fn latest(&self, host: &str, kind: &str) -> Result<Option<Version>, String> {
        Ok(self.versions(host, Some(kind), 1)?.into_iter().next())
    }

    // ---- storage control ----------------------------------------------------------------------------------------

    pub fn info(&self) -> Result<Info, String> {
        let count = |table: &str| -> Result<u64, String> {
            self.conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get::<_, i64>(0)).map(|n| n as u64).map_err(err)
        };
        let mut st = self.conn.prepare("SELECT host FROM samples UNION SELECT host FROM versions ORDER BY 1").map_err(err)?;
        let hosts = st.query_map([], |r| r.get::<_, String>(0)).map_err(err)?.collect::<Result<Vec<_>, _>>().map_err(err)?;
        let bytes =
            ["", "-wal"].iter().filter_map(|s| std::fs::metadata(format!("{}{s}", self.path.display())).ok()).map(|m| m.len()).sum();
        Ok(Info {
            path: self.path.display().to_string(),
            bytes,
            runs: count("runs")?,
            nettests: count("nettests")?,
            samples: count("samples")?,
            versions: count("versions")?,
            hosts,
        })
    }

    /// Empty one kind of stored data. Preferences are not a category: they are settings, not history.
    pub fn clear(&self, category: &str) -> Result<(), String> {
        let table = match category {
            "runs" => "runs",
            "nettests" => "nettests",
            "samples" => "samples",
            "versions" => "versions",
            _ => return Err(format!("unknown kind of stored data {category:?}")),
        };
        self.conn.execute(&format!("DELETE FROM {table}"), []).map_err(err)?;
        Ok(())
    }

    /// Forget everything kept about one server (its trend and configuration versions). Runs and network results
    /// mention several servers at once and are kept.
    pub fn forget_host(&self, host: &str) -> Result<(), String> {
        self.conn.execute("DELETE FROM samples WHERE host = ?1", [host]).map_err(err)?;
        self.conn.execute("DELETE FROM versions WHERE host = ?1", [host]).map_err(err)?;
        Ok(())
    }

    /// A consistent copy of the whole database at `target` (which must not exist), private.
    pub fn backup_to(&self, target: &Path) -> Result<(), String> {
        let t = target.to_str().ok_or("the backup folder's name is not valid text")?;
        self.conn.execute("VACUUM INTO ?1", [t]).map_err(err)?;
        std::fs::set_permissions(target, std::fs::Permissions::from_mode(0o600)).map_err(err)
    }
}

/// A server id as the app's inventory uses them.
fn valid_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > 64 || !host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err("unknown server".into());
    }
    Ok(())
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ---- the one shared connection --------------------------------------------------------------------------------

static OPEN: Mutex<Option<Store>> = Mutex::new(None);

pub fn default_path() -> PathBuf {
    crate::registry::config_dir().join(FILE_NAME)
}

/// Run `f` with the app's database, opening it on first use (and again if the app's folder changed, which only tests
/// do). The lock is held only for the call; never across an `await`.
pub fn with<T>(f: impl FnOnce(&Store) -> Result<T, String>) -> Result<T, String> {
    let path = default_path();
    let mut guard = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().is_none_or(|s| s.path != path) {
        *guard = Some(Store::open(&path)?);
    }
    f(guard.as_ref().expect("opened above"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("sub").join(FILE_NAME)).unwrap();
        (dir, s)
    }

    #[test]
    fn the_file_and_its_folder_are_private_and_reopening_keeps_the_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join(FILE_NAME);
        {
            let s = Store::open(&path).unwrap();
            s.set_pref("bulk", &json!({ "excluded": ["a"] })).unwrap();
        }
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        let s = Store::open(&path).unwrap();
        assert_eq!(s.pref("bulk").unwrap().unwrap()["excluded"][0], "a");
        assert_eq!(s.pref("other").unwrap(), None);
    }

    #[test]
    fn a_database_from_a_newer_app_is_refused_not_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 9).unwrap();
        let e = Store::open(&path).err().unwrap();
        assert!(e.contains("newer version"), "{e}");
    }

    #[test]
    fn runs_are_replaced_by_id_newest_first_and_bounded() {
        let (_d, s) = store();
        s.put_run(&json!({ "id": "a", "kind": "updates", "started": 10, "state": "done" })).unwrap();
        s.put_run(&json!({ "id": "b", "kind": "updates", "started": 20, "state": "done" })).unwrap();
        s.put_run(&json!({ "id": "a", "kind": "updates", "started": 10, "state": "failed" })).unwrap();
        let got = s.runs().unwrap();
        assert_eq!(got.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(got[1]["state"], "failed");
        for i in 0..(MAX_RUNS + 7) {
            s.put_run(&json!({ "id": format!("r{i}"), "kind": "reboot", "started": 100 + i })).unwrap();
        }
        let got = s.runs().unwrap();
        assert_eq!(got.len(), MAX_RUNS);
        assert_eq!(got[0]["id"], format!("r{}", MAX_RUNS + 6));
    }

    #[test]
    fn samples_keep_their_spacing_and_bound_and_import_ignores_duplicates() {
        let (_d, s) = store();
        let at = |t| Sample { t, disk: Some(50), mem: Some(40), load: None };
        assert!(s.add_sample("builder", at(1000)).unwrap());
        assert!(!s.add_sample("builder", at(1300)).unwrap(), "too soon after the last one");
        assert!(!s.add_sample("builder", at(500)).unwrap(), "older than the last one");
        assert!(s.add_sample("builder", at(1600)).unwrap());
        assert!(s.add_sample("spare", at(1300)).unwrap(), "each server has its own spacing");
        assert_eq!(s.samples("builder", 10).unwrap().iter().map(|x| x.t).collect::<Vec<_>>(), [1000, 1600]);
        assert_eq!(s.import_samples("builder", &[at(1000), at(1100), at(1200)]).unwrap(), 2);
        assert_eq!(s.samples("builder", 2).unwrap().iter().map(|x| x.t).collect::<Vec<_>>(), [1200, 1600], "the newest two, oldest first");
        assert!(s.add_sample("x; DROP TABLE samples", at(1)).is_err());
        let many: Vec<Sample> = (0..(MAX_SAMPLES_PER_HOST as i64 + 50)).map(|i| at(10_000 + i * 600)).collect();
        s.import_samples("bulk", &many).unwrap();
        assert!(s.samples("bulk", usize::MAX).unwrap().len() <= MAX_SAMPLES_PER_HOST);
    }

    #[test]
    fn a_configuration_is_versioned_only_when_it_changes() {
        let (_d, s) = store();
        let a = json!({ "policy": { "busy": [] } });
        let b = json!({ "policy": { "busy": ["docker"] } });
        assert!(s.observe("builder", "policy", 100, Some("1"), &a).unwrap());
        assert!(!s.observe("builder", "policy", 200, Some("1"), &a).unwrap(), "same content: only last seen moves");
        assert!(s.observe("builder", "policy", 300, Some("2"), &b).unwrap());
        assert!(s.observe("builder", "policy", 400, Some("3"), &a).unwrap(), "going back is a change too");
        let v = s.versions("builder", Some("policy"), 10).unwrap();
        assert_eq!(v.len(), 3);
        assert_eq!((v[2].first_seen, v[2].last_seen), (100, 200));
        assert_eq!(v[0].previous.as_ref().unwrap(), &b);
        assert_eq!(v[2].previous, None);
        assert_eq!(v[0].revision.as_deref(), Some("3"));
        assert!(s.observe("builder", "nonsense", 1, None, &a).is_err());
        assert_eq!(s.latest("builder", "policy").unwrap().unwrap().body, a);
        assert_eq!(s.latest("spare", "policy").unwrap(), None);
    }

    #[test]
    fn fleet_changes_leave_out_the_first_copy_and_respect_the_window() {
        let (_d, s) = store();
        s.observe("builder", "system", 100, None, &json!({ "kernel": "1" })).unwrap();
        s.observe("spare", "system", 150, None, &json!({ "kernel": "1" })).unwrap();
        s.observe("builder", "system", 300, None, &json!({ "kernel": "2" })).unwrap();
        let got = s.changes_since(0, 50).unwrap();
        assert_eq!(got.len(), 1, "a server's first copy is not a change");
        assert_eq!((got[0].host.as_str(), got[0].previous.clone().unwrap()), ("builder", json!({ "kernel": "1" })));
        assert!(s.changes_since(301, 50).unwrap().is_empty());
    }

    #[test]
    fn versions_are_bounded_per_server_and_kind() {
        let (_d, s) = store();
        for i in 0..(MAX_VERSIONS as i64 + 10) {
            s.observe("builder", "settings", i, None, &json!({ "n": i })).unwrap();
        }
        s.observe("builder", "policy", 1, None, &json!({})).unwrap();
        assert_eq!(s.versions("builder", Some("settings"), 1000).unwrap().len(), MAX_VERSIONS);
        assert_eq!(s.versions("builder", Some("policy"), 1000).unwrap().len(), 1);
    }

    #[test]
    fn nettests_are_kept_oldest_first_and_bounded() {
        let (_d, s) = store();
        for i in 0..(MAX_NETTESTS as u64 + 5) {
            s.add_nettest("app", "builder", i, &json!({ "i": i })).unwrap();
        }
        let all = s.nettests().unwrap();
        assert_eq!(all.len(), MAX_NETTESTS);
        assert_eq!(all[0].at, 5);
        assert!(s.add_nettest("app", "builder", 1, &json!({ "pad": "z".repeat(MAX_BODY_BYTES) })).is_err());
    }

    #[test]
    fn info_clear_forget_and_backup() {
        let (dir, s) = store();
        s.put_run(&json!({ "id": "a", "kind": "updates", "started": 1 })).unwrap();
        s.add_sample("builder", Sample { t: 1, disk: None, mem: None, load: None }).unwrap();
        s.observe("spare", "daemon", 1, None, &json!({ "v": 1 })).unwrap();
        let i = s.info().unwrap();
        assert_eq!((i.runs, i.samples, i.versions), (1, 1, 1));
        assert_eq!(i.hosts, ["builder", "spare"]);
        assert!(i.bytes > 0);
        let target = dir.path().join("copy.db");
        s.backup_to(&target).unwrap();
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Store::open(&target).unwrap().runs().unwrap().len(), 1);
        s.forget_host("spare").unwrap();
        assert_eq!(s.info().unwrap().versions, 0);
        s.clear("runs").unwrap();
        assert!(s.runs().unwrap().is_empty());
        assert!(s.clear("prefs").is_err(), "preferences are not history");
        assert!(s.clear("runs; DROP TABLE x").is_err());
    }

    #[test]
    fn older_json_files_are_imported_once_and_kept_renamed() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("history.json"),
            r#"[{"id":"a","kind":"updates","started":5,"state":"done"},{"id":"","kind":"x","started":1}]"#,
        )
        .unwrap();
        std::fs::write(dir.path().join("bulk.json"), r#"{"excluded":["spare"],"limits":{}}"#).unwrap();
        std::fs::write(dir.path().join("nettests.json"), r#"[{"kind":"app","key":"builder","at":7,"data":{"ms":3}}]"#).unwrap();
        let path = dir.path().join(FILE_NAME);
        let s = Store::open(&path).unwrap();
        assert_eq!(s.runs().unwrap().len(), 1, "an invalid run is dropped, the valid one kept");
        assert_eq!(s.pref("bulk").unwrap().unwrap()["excluded"][0], "spare");
        assert_eq!(s.nettests().unwrap()[0].data["ms"], 3);
        for n in ["history.json", "bulk.json", "nettests.json"] {
            assert!(!dir.path().join(n).exists() && dir.path().join(format!("{n}.imported")).is_file(), "{n}");
        }
        drop(s);
        // A file that reappears later (an older app wrote it again) is not imported twice.
        std::fs::write(dir.path().join("history.json"), r#"[{"id":"z","kind":"updates","started":9}]"#).unwrap();
        let s = Store::open(&path).unwrap();
        assert_eq!(s.runs().unwrap().len(), 1);
    }

    #[test]
    fn an_unreadable_older_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("bulk.json"), "{ not json").unwrap();
        let s = Store::open(&dir.path().join(FILE_NAME)).unwrap();
        assert_eq!(s.pref("bulk").unwrap(), None);
        assert!(dir.path().join("bulk.json").is_file());
    }
}

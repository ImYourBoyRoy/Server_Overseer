//! What the fleet page remembers between sessions: a bounded history of bulk runs, which servers are left out of
//! bulk actions, the limits chosen for each kind of run, and a backup of the app's own settings. None of it is a
//! secret (passwords live only in the system keyring), and none of it changes a machine.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// The newest runs kept, and the most one run may take on disk.
pub const MAX_RUNS: usize = 200;
const MAX_RUN_BYTES: usize = 96 * 1024;
const MAX_BACKUPS: usize = 10;

fn dir() -> PathBuf {
    crate::registry::config_dir()
}

fn ensure_dir() -> Result<PathBuf, String> {
    let d = dir();
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    Ok(d)
}

fn write_private(target: &std::path::Path, text: &str) -> Result<(), String> {
    let tmp = target.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, target).map_err(|e| e.to_string())
}

// ---- history ------------------------------------------------------------------------------------------------

fn history_path() -> PathBuf {
    dir().join("history.json")
}

fn read_history() -> Result<Vec<Value>, String> {
    match std::fs::read_to_string(history_path()) {
        Ok(t) => {
            let runs: Vec<Value> = serde_json::from_str(&t).map_err(|e| format!("history.json could not be read: {e}"))?;
            Ok(runs.into_iter().filter(valid_run).collect())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// A run is an object with an id, a kind and a start time. The window owns the rest of its shape.
fn valid_run(v: &Value) -> bool {
    v.get("id").and_then(Value::as_str).is_some_and(|s| !s.is_empty() && s.len() <= 64)
        && v.get("kind").and_then(Value::as_str).is_some()
        && v.get("started").and_then(Value::as_u64).is_some()
        && serde_json::to_string(v).map(|s| s.len() <= MAX_RUN_BYTES).unwrap_or(false)
}

/// Newest first. A run still marked `running` that was saved before this launch cannot still be running (the
/// window that tracked it is gone), so it is reported as `interrupted`; the machines it touched were not.
pub fn history_load() -> Result<Vec<Value>, String> {
    let mut runs = read_history()?;
    for r in runs.iter_mut() {
        if r.get("state").and_then(Value::as_str) == Some("running") {
            r["state"] = Value::String("interrupted".into());
            if let Some(steps) = r.get_mut("steps").and_then(Value::as_array_mut) {
                for s in steps.iter_mut() {
                    if matches!(s.get("state").and_then(Value::as_str), Some("running" | "waiting" | "queued")) {
                        s["state"] = Value::String("unknown".into());
                        s["text"] = Value::String("The app was closed while this was in progress. Check the server.".into());
                    }
                }
            }
        }
    }
    runs.sort_by_key(|r| std::cmp::Reverse(r.get("started").and_then(Value::as_u64).unwrap_or(0)));
    Ok(runs)
}

/// Add a run, or replace the one with the same id (the window saves a run as it progresses).
pub fn history_save(run: Value) -> Result<(), String> {
    if !valid_run(&run) {
        return Err("that run record is not valid".into());
    }
    let id = run["id"].as_str().unwrap_or_default().to_string();
    let mut runs = read_history()?;
    match runs.iter().position(|r| r["id"].as_str() == Some(id.as_str())) {
        Some(i) => runs[i] = run,
        None => runs.push(run),
    }
    runs.sort_by_key(|r| std::cmp::Reverse(r.get("started").and_then(Value::as_u64).unwrap_or(0)));
    runs.truncate(MAX_RUNS);
    ensure_dir()?;
    write_private(&history_path(), &serde_json::to_string(&runs).map_err(|e| e.to_string())?)
}

pub fn history_clear() -> Result<(), String> {
    match std::fs::remove_file(history_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

// ---- preferences --------------------------------------------------------------------------------------------

/// Limits for one kind of run.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Limits {
    /// How many servers are worked on at the same time (1 to 8).
    pub max_parallel: u32,
    /// Stop starting new servers after this many failures (0 = never stop).
    pub stop_after: u32,
    /// Run on this many servers first and carry on only if all succeed (0 = off, at most 3).
    #[serde(default)]
    pub canary: u32,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq)]
pub struct Prefs {
    /// Servers left out of bulk actions (still listed and monitored).
    #[serde(default)]
    pub excluded: Vec<String>,
    /// By run kind (`daemon`, `updates`, `reboot`, `shutdown`, `settings`).
    #[serde(default)]
    pub limits: BTreeMap<String, Limits>,
}

fn prefs_path() -> PathBuf {
    dir().join("bulk.json")
}

pub fn prefs_load() -> Result<Prefs, String> {
    match std::fs::read_to_string(prefs_path()) {
        Ok(t) => {
            let mut p: Prefs = serde_json::from_str(&t).map_err(|e| format!("bulk.json could not be read: {e}"))?;
            p.excluded.retain(|id| id.len() <= 64);
            p.excluded.sort();
            p.excluded.dedup();
            p.limits.retain(|k, l| {
                matches!(k.as_str(), "daemon" | "updates" | "reboot" | "shutdown" | "settings")
                    && (1..=8).contains(&l.max_parallel)
                    && l.stop_after <= 50
                    && l.canary <= 3
            });
            Ok(p)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Prefs::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn prefs_write(p: &Prefs) -> Result<(), String> {
    ensure_dir()?;
    write_private(&prefs_path(), &serde_json::to_string_pretty(p).map_err(|e| e.to_string())?)
}

pub fn set_excluded(id: &str, excluded: bool) -> Result<Prefs, String> {
    if id.is_empty() || id.len() > 64 {
        return Err("unknown server".into());
    }
    let mut p = prefs_load()?;
    p.excluded.retain(|x| x != id);
    if excluded {
        p.excluded.push(id.to_string());
        p.excluded.sort();
    }
    prefs_write(&p)?;
    Ok(p)
}

pub fn set_limits(kind: &str, limits: Limits) -> Result<Prefs, String> {
    if !matches!(kind, "daemon" | "updates" | "reboot" | "shutdown" | "settings") {
        return Err("unknown kind of run".into());
    }
    if !(1..=8).contains(&limits.max_parallel) || limits.stop_after > 50 || limits.canary > 3 {
        return Err("parallel must be 1 to 8, the stop count at most 50 and the canary at most 3".into());
    }
    let mut p = prefs_load()?;
    p.limits.insert(kind.to_string(), limits);
    prefs_write(&p)?;
    Ok(p)
}

// ---- backup -------------------------------------------------------------------------------------------------

const BACKUP_FILES: &[&str] = &["hosts.yaml", "rules.yaml", "accounts.json", "bulk.json", "history.json"];

/// Copy the app's own settings into `backups/backup-<unix seconds>/` (private, newest ten kept) and return where.
/// Passwords are not in these files; they are in the system keyring and are not backed up.
pub fn backup() -> Result<String, String> {
    let root = ensure_dir()?.join("backups");
    std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let target = root.join(format!("backup-{secs}"));
    std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    let mut copied = 0;
    for name in BACKUP_FILES {
        let from = dir().join(name);
        if from.is_file() {
            let to = target.join(name);
            std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
            copied += 1;
        }
    }
    if copied == 0 {
        let _ = std::fs::remove_dir(&target);
        return Err("There are no saved settings to back up yet.".into());
    }
    let mut old: Vec<PathBuf> = std::fs::read_dir(&root)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("backup-")))
        .collect();
    old.sort();
    while old.len() > MAX_BACKUPS {
        let _ = std::fs::remove_dir_all(old.remove(0));
    }
    Ok(target.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::tests::with_config;
    use serde_json::json;

    fn run(id: &str, started: u64, state: &str) -> Value {
        json!({ "id": id, "kind": "updates", "started": started, "state": state, "steps": [{ "host": "a", "state": "running", "text": "x" }, { "host": "b", "state": "ok", "text": "y" }] })
    }

    #[test]
    fn runs_are_kept_newest_first_replaced_by_id_and_bounded() {
        with_config(|dir| {
            assert!(history_load().unwrap().is_empty());
            history_save(run("a", 10, "done")).unwrap();
            history_save(run("b", 20, "done")).unwrap();
            history_save(run("a", 10, "failed")).unwrap();
            let got = history_load().unwrap();
            assert_eq!(got.iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["b", "a"]);
            assert_eq!(got[1]["state"], "failed");
            assert_eq!(std::fs::metadata(dir.join("history.json")).unwrap().permissions().mode() & 0o777, 0o600);
            for i in 0..(MAX_RUNS as u64 + 5) {
                history_save(run(&format!("r{i}"), 100 + i, "done")).unwrap();
            }
            assert_eq!(history_load().unwrap().len(), MAX_RUNS);
            history_clear().unwrap();
            history_clear().unwrap();
            assert!(history_load().unwrap().is_empty());
        });
    }

    #[test]
    fn a_run_saved_as_running_comes_back_interrupted_and_its_open_steps_unknown() {
        with_config(|_| {
            history_save(run("a", 10, "running")).unwrap();
            let got = history_load().unwrap();
            assert_eq!(got[0]["state"], "interrupted");
            assert_eq!(got[0]["steps"][0]["state"], "unknown");
            assert_eq!(got[0]["steps"][1]["state"], "ok");
        });
    }

    #[test]
    fn a_malformed_or_oversized_run_is_refused() {
        with_config(|_| {
            assert!(history_save(json!({ "id": "", "kind": "x", "started": 1 })).is_err());
            assert!(history_save(json!({ "id": "a", "kind": "x" })).is_err());
            assert!(history_save(json!({ "id": "a", "kind": "x", "started": 1, "pad": "z".repeat(MAX_RUN_BYTES) })).is_err());
            assert!(history_save(json!("a string")).is_err());
        });
    }

    #[test]
    fn exclusions_and_limits_persist_and_bad_values_are_refused() {
        with_config(|dir| {
            assert_eq!(prefs_load().unwrap(), Prefs::default());
            set_excluded("builder", true).unwrap();
            set_excluded("spare", true).unwrap();
            assert_eq!(prefs_load().unwrap().excluded, ["builder", "spare"]);
            assert_eq!(set_excluded("builder", false).unwrap().excluded, ["spare"]);
            set_limits("updates", Limits { max_parallel: 3, stop_after: 2, canary: 1 }).unwrap();
            assert_eq!(prefs_load().unwrap().limits["updates"], Limits { max_parallel: 3, stop_after: 2, canary: 1 });
            assert!(set_limits("updates", Limits { max_parallel: 0, stop_after: 1, canary: 0 }).is_err());
            assert!(set_limits("updates", Limits { max_parallel: 9, stop_after: 1, canary: 0 }).is_err());
            assert!(set_limits("updates", Limits { max_parallel: 2, stop_after: 1, canary: 4 }).is_err());
            assert!(set_limits("rm", Limits { max_parallel: 1, stop_after: 1, canary: 0 }).is_err());
            // Copying update settings is a kind of run of its own, with its own saved limits.
            set_limits("settings", Limits { max_parallel: 4, stop_after: 2, canary: 1 }).unwrap();
            assert_eq!(prefs_load().unwrap().limits["settings"], Limits { max_parallel: 4, stop_after: 2, canary: 1 });
            assert_eq!(std::fs::metadata(dir.join("bulk.json")).unwrap().permissions().mode() & 0o777, 0o600);
            std::fs::write(dir.join("bulk.json"), r#"{"excluded":["a","a"],"limits":{"reboot":{"max_parallel":99,"stop_after":1},"updates":{"max_parallel":2,"stop_after":0}}}"#).unwrap();
            let p = prefs_load().unwrap();
            assert_eq!(p.excluded, ["a"]);
            assert!(!p.limits.contains_key("reboot"), "a hand-edited out-of-range limit is ignored");
            assert!(p.limits.contains_key("updates"));
        });
    }

    #[test]
    fn a_settings_run_with_an_undo_record_per_step_is_kept_whole() {
        with_config(|_| {
            let step = |h: &str| json!({ "host": h, "name": h, "state": "ok", "text": "Written and verified.", "undo": { "before": { "upgrade_mode": "full", "cache_clean": "all", "skip": [], "locks": [] }, "result": { "upgrade_mode": "safe", "cache_clean": "all", "skip": [], "locks": [{ "package": "libfoo" }] }, "revision_before": "aa", "revision_after": "bb" } });
            let run = json!({ "id": "s1", "kind": "settings", "started": 5, "state": "done", "source": "builder", "steps": [step("alice"), step("spare")] });
            history_save(run.clone()).unwrap();
            let got = history_load().unwrap();
            assert_eq!(got[0]["steps"][1]["undo"]["revision_after"], "bb");
            assert_eq!(got[0]["steps"][0]["undo"]["result"]["locks"][0]["package"], "libfoo");
            assert_eq!(got[0]["source"], "builder");
        });
    }

    #[test]
    fn a_backup_copies_the_settings_files_privately_and_keeps_ten() {
        with_config(|dir| {
            assert!(backup().is_err(), "nothing to back up yet");
            std::fs::write(dir.join("rules.yaml"), "hosts: {}\n").unwrap();
            set_excluded("a", true).unwrap();
            let target = std::path::PathBuf::from(backup().unwrap());
            assert!(target.join("rules.yaml").is_file() && target.join("bulk.json").is_file());
            assert!(!target.join("accounts.json").exists());
            assert_eq!(std::fs::metadata(target.join("bulk.json")).unwrap().permissions().mode() & 0o777, 0o600);
            for i in 0..12 {
                let d = dir.join("backups").join(format!("backup-{}", 1000 + i));
                std::fs::create_dir_all(&d).unwrap();
            }
            backup().unwrap();
            let n = std::fs::read_dir(dir.join("backups")).unwrap().count();
            assert_eq!(n, MAX_BACKUPS);
        });
    }
}

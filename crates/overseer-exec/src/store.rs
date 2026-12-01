//! Job records and logs on disk. Records are small JSON files written atomically; a log is an append-only
//! text file. Nothing in here is trusted input: job ids come from this module only.

use overseer_proto::{JobId, JobRecord, JobState};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A log stops growing at this size and says so; apt output for a normal run is far smaller.
pub const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub struct JobStore {
    dir: PathBuf,
    counter: AtomicU64,
}

impl JobStore {
    pub fn open(state_dir: &Path) -> std::io::Result<Self> {
        let dir = state_dir.join("jobs");
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(state_dir, std::fs::Permissions::from_mode(0o700))?;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { dir, counter: AtomicU64::new(0) })
    }

    pub fn new_id(&self) -> JobId {
        let n = self.counter.fetch_add(1, Ordering::Relaxed);
        JobId::new(format!("j{:x}-{:03x}", now(), n & 0xfff)).expect("generated ids are valid")
    }

    fn record_path(&self, id: &JobId) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn log_path(&self, id: &JobId) -> PathBuf {
        self.dir.join(format!("{id}.log"))
    }

    pub fn save(&self, record: &JobRecord) -> std::io::Result<()> {
        let path = self.record_path(&record.id);
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }

    pub fn remove(&self, id: &JobId) {
        let _ = std::fs::remove_file(self.record_path(id));
        let _ = std::fs::remove_file(self.log_path(id));
    }

    pub fn get(&self, id: &JobId) -> Option<JobRecord> {
        serde_json::from_slice(&std::fs::read(self.record_path(id)).ok()?).ok()
    }

    /// Newest first.
    pub fn list(&self, limit: usize) -> Vec<JobRecord> {
        let mut all: Vec<JobRecord> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok())
            .collect();
        all.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| b.id.as_str().cmp(a.id.as_str())));
        all.truncate(limit);
        all
    }

    pub fn append_log(&self, id: &JobId, line: &str) {
        let path = self.log_path(id);
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if size > MAX_LOG_BYTES {
            return;
        }
        let note = if size + line.len() as u64 + 1 > MAX_LOG_BYTES { "[log truncated: size limit reached]" } else { line };
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{note}");
        }
    }

    /// Lines from index `from`, and the index to continue from.
    pub fn read_log(&self, id: &JobId, from: u64) -> (Vec<String>, u64) {
        let text = std::fs::read_to_string(self.log_path(id)).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let start = (from as usize).min(lines.len());
        let chunk: Vec<String> = lines[start..].iter().take(2000).map(|s| s.to_string()).collect();
        let next = (start + chunk.len()) as u64;
        (chunk, next)
    }

    pub fn held(&self) -> bool {
        self.dir.parent().is_some_and(|p| p.join("held").exists())
    }

    pub fn set_held(&self, held: bool) -> std::io::Result<()> {
        let flag = self.dir.parent().map(|p| p.join("held")).ok_or_else(|| std::io::Error::other("no state dir"))?;
        if held {
            std::fs::write(flag, b"1")
        } else {
            match std::fs::remove_file(flag) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        }
    }

    /// A record still marked Running at startup belongs to a process that no longer exists.
    pub fn recover(&self) {
        for mut record in self.list(usize::MAX) {
            if record.state != JobState::Running {
                continue;
            }
            record.ended = Some(now());
            if record.summary.starts_with("reboot") {
                record.state = JobState::Ok;
                record.note = Some("the host restarted".into());
            } else {
                record.state = JobState::Interrupted;
                record.note = Some("the executor stopped while this job was running".into());
            }
            let _ = self.save(&record);
        }
    }
}

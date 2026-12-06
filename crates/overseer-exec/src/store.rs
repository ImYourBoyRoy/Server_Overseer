//! Job records and logs on disk. Records are small JSON files written atomically; a log is an append-only
//! text file. Nothing in here is trusted input: job ids come from this module only.

use overseer_proto::{JobId, JobRecord, JobState};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// A log stops growing at this size and says so; apt output for a normal run is far smaller.
pub const MAX_LOG_BYTES: u64 = 8 * 1024 * 1024;
/// One stored line is cut at this many bytes (a program that prints a megabyte without a newline is not a line).
pub const MAX_LINE_BYTES: usize = 8 * 1024;
/// One reply carries at most this many lines, and at most this many bytes of them. The reply frame may not exceed
/// `overseer_proto::MAX_FRAME_BYTES`, and JSON can spell one control character in six bytes, so the byte budget is
/// well under a sixth of it: a reply that did not fit used to close the connection, and the log could never be read.
pub const MAX_CHUNK_LINES: usize = 2000;
pub const MAX_CHUNK_BYTES: usize = 128 * 1024;

/// `line`, cut at a character boundary to [`MAX_LINE_BYTES`], with a note when it was cut.
fn clip_line(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() <= MAX_LINE_BYTES {
        return line.into();
    }
    let mut cut = MAX_LINE_BYTES;
    while !line.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{} [line cut at {MAX_LINE_BYTES} bytes]", &line[..cut]).into()
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub struct JobStore {
    dir: PathBuf,
    counter: AtomicU64,
    /// Jobs whose log reached its size limit and already carries the truncation note, so it is written once.
    full: Mutex<HashSet<String>>,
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
        Ok(Self { dir, counter: AtomicU64::new(0), full: Mutex::new(HashSet::new()) })
    }

    /// A job id no record or log on disk uses. The id is the time in seconds and a counter that starts at zero in every
    /// process, so after a restart the same second and counter can come up again; each candidate is therefore checked
    /// against the store and reserved by creating its (empty) log file exclusively, and the counter moves on until one
    /// is free. Without this a new job would overwrite an older job's record.
    pub fn new_id(&self) -> JobId {
        loop {
            let n = self.counter.fetch_add(1, Ordering::Relaxed);
            let id = JobId::new(format!("j{:x}-{:03x}", now(), n)).expect("generated ids are valid");
            if self.record_path(&id).exists() {
                continue;
            }
            match std::fs::OpenOptions::new().write(true).create_new(true).open(self.log_path(&id)) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                // Other errors (a full disk) will surface when the record is saved; the id is still unique as far as is known.
                _ => return id,
            }
        }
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
        self.full.lock().unwrap_or_else(|e| e.into_inner()).remove(id.as_str());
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

    /// Append one line. When the log would pass [`MAX_LOG_BYTES`] it gets one truncation note instead, and nothing after it.
    pub fn append_log(&self, id: &JobId, line: &str) {
        if self.full.lock().unwrap_or_else(|e| e.into_inner()).contains(id.as_str()) {
            return;
        }
        let path = self.log_path(id);
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let line = clip_line(line);
        let truncate = size + line.len() as u64 + 1 > MAX_LOG_BYTES;
        let note = if truncate { "[log truncated: size limit reached]" } else { &line };
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{note}");
        }
        if truncate {
            self.full.lock().unwrap_or_else(|e| e.into_inner()).insert(id.as_str().to_string());
        }
    }

    /// Lines from index `from` (a reply's worth: see [`MAX_CHUNK_LINES`] and [`MAX_CHUNK_BYTES`]), the index to continue
    /// from, and whether more lines follow this chunk.
    pub fn read_log(&self, id: &JobId, from: u64) -> (Vec<String>, u64, bool) {
        let bytes = std::fs::read(self.log_path(id)).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let start = usize::try_from(from).unwrap_or(usize::MAX).min(lines.len());
        let mut chunk: Vec<String> = Vec::new();
        let mut used = 0usize;
        for line in &lines[start..] {
            // A line is always sent (progress is never zero), but not past the byte budget once something is in.
            if chunk.len() >= MAX_CHUNK_LINES || (!chunk.is_empty() && used + line.len() > MAX_CHUNK_BYTES) {
                break;
            }
            used += line.len();
            chunk.push((*line).to_string());
        }
        let next = start + chunk.len();
        (chunk, next as u64, next < lines.len())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, JobStore, JobId) {
        let dir = tempfile::tempdir().unwrap();
        let store = JobStore::open(dir.path()).unwrap();
        let id = store.new_id();
        (dir, store, id)
    }

    #[test]
    fn a_chunk_always_fits_in_one_reply_and_the_rest_follows() {
        let (_d, store, id) = store();
        // 1,500 lines of 1,000 bytes: 1.5 MB, which as one reply would exceed the 1 MiB frame limit.
        for i in 0..1500 {
            store.append_log(&id, &format!("{i:04} {}", "x".repeat(995)));
        }
        let (mut from, mut got, mut rounds) = (0u64, 0usize, 0);
        loop {
            let (lines, next, more) = store.read_log(&id, from);
            let reply = overseer_proto::Frame::Reply {
                id: 1,
                reply: overseer_proto::Reply::JobLog { chunk: overseer_proto::JobLogChunk { lines: lines.clone(), next, done: !more } },
            };
            assert!(overseer_proto::encode_line(&reply).is_ok(), "a chunk of {} lines does not fit in a frame", lines.len());
            got += lines.len();
            from = next;
            rounds += 1;
            if !more {
                break;
            }
        }
        assert_eq!(got, 1500, "every line arrives exactly once");
        assert!(rounds > 1, "the log was split across replies");
    }

    #[test]
    fn a_log_at_its_limit_gets_one_truncation_note_and_nothing_after_it() {
        let (_d, store, id) = store();
        let line = "y".repeat(MAX_LINE_BYTES - 64);
        // Far more than the limit, then a few short lines that would each fit in the room left.
        for _ in 0..(MAX_LOG_BYTES as usize / line.len() + 50) {
            store.append_log(&id, &line);
        }
        for _ in 0..5 {
            store.append_log(&id, "short");
        }
        let text = std::fs::read_to_string(store.log_path(&id)).unwrap();
        assert_eq!(text.matches("[log truncated").count(), 1, "the note appears once");
        assert!(text.trim_end().ends_with("[log truncated: size limit reached]") && !text.contains("short"), "the note is last");
        assert!(text.len() as u64 <= MAX_LOG_BYTES, "{}", text.len());
        // Removing the job forgets the state, so a log of the same name starts fresh.
        store.remove(&id);
        store.append_log(&id, "again");
        assert_eq!(std::fs::read_to_string(store.log_path(&id)).unwrap(), "again\n");
    }

    #[test]
    fn ids_never_collide_even_when_the_counter_restarts_in_the_same_second() {
        let dir = tempfile::tempdir().unwrap();
        let first = JobStore::open(dir.path()).unwrap();
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for _ in 0..20 {
            let id = first.new_id();
            // A saved record, as a real job leaves.
            first
                .save(&JobRecord {
                    id: id.clone(),
                    summary: "x".into(),
                    state: JobState::Ok,
                    started: now(),
                    ended: None,
                    exit: None,
                    requested_by: "t".into(),
                    note: None,
                })
                .unwrap();
            assert!(seen.insert(id.as_str().to_string()));
            ids.push(id);
        }
        // A restart: a new store over the same directory begins its counter at zero again.
        let second = JobStore::open(dir.path()).unwrap();
        for _ in 0..40 {
            let id = second.new_id();
            assert!(seen.insert(id.as_str().to_string()), "{id} was issued before");
        }
        for id in &ids {
            assert_eq!(second.get(id).unwrap().summary, "x", "an earlier job's record is intact");
        }
        // More than the counter's three hex digits in one second still gives distinct, valid ids.
        for _ in 0..5000 {
            assert!(seen.insert(second.new_id().as_str().to_string()));
        }
    }

    #[test]
    fn a_line_without_a_newline_is_cut_and_one_line_is_always_sent() {
        let (_d, store, id) = store();
        store.append_log(&id, &"é".repeat(40_000)); // 80,000 bytes
        let (lines, next, more) = store.read_log(&id, 0);
        assert_eq!((lines.len(), next, more), (1, 1, false));
        assert!(lines[0].len() < MAX_LINE_BYTES + 64 && lines[0].ends_with("[line cut at 8192 bytes]"), "{}", lines[0].len());
        // A position past the end is the end, not a panic, even for absurd numbers.
        assert_eq!(store.read_log(&id, u64::MAX), (vec![], 1, false));
    }
}

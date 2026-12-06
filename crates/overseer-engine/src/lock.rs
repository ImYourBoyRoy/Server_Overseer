//! The single-instance lock, so two maintenance runs can never overlap (port of `lock.py`).
//!
//! It is the same file and the same `flock` the Python tool takes, so a scheduled `update-clean` and a run started by
//! the daemon exclude each other while both exist. The file is never deleted (deleting it races with a waiter); the
//! kernel releases the lock when the process ends, however it ends.

use nix::fcntl::{Flock, FlockArg};
use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

pub const DEFAULT_LOCK: &str = "/run/update-clean.lock";

/// Held while the run is in progress; dropping it releases the lock.
#[derive(Debug)]
pub struct RunLock {
    _lock: Flock<std::fs::File>,
}

/// Take the lock without waiting. `Err` is the plain-language reason (the holder's pid when it is known).
pub fn acquire(path: &Path) -> Result<RunLock, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("cannot open the run lock {}: {e}", path.display()))?;
    match Flock::lock(file, FlockArg::LockExclusiveNonblock) {
        Ok(mut lock) => {
            let file: &mut std::fs::File = &mut lock;
            let _ = file.set_len(0);
            let _ = file.seek(SeekFrom::Start(0));
            let _ = writeln!(file, "{}", std::process::id());
            Ok(RunLock { _lock: lock })
        }
        Err((mut file, nix::errno::Errno::EAGAIN | nix::errno::Errno::EACCES)) => {
            let mut text = String::new();
            let _ = file.seek(SeekFrom::Start(0));
            let _ = (&mut file).take(32).read_to_string(&mut text);
            let holder = text.trim();
            Err(format!(
                "another update-clean run holds {} (pid {}); wait for it to finish",
                path.display(),
                if holder.is_empty() { "unknown" } else { holder }
            ))
        }
        Err((_, errno)) => Err(format!("cannot lock {}: {errno}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_run_is_refused_with_the_holders_pid_until_the_first_ends() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.lock");
        let first = acquire(&path).unwrap();
        let err = acquire(&path).unwrap_err();
        assert!(err.contains(&format!("pid {}", std::process::id())) && err.contains("another update-clean run holds"), "{err}");
        drop(first);
        assert!(acquire(&path).is_ok(), "the file stays; the lock is released");
        assert!(path.exists());
    }

    #[test]
    fn the_lock_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.lock");
        let _l = acquire(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
}

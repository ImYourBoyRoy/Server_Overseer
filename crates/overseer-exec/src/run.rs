//! Running the engine and apt. Every command is a fixed program path with validated arguments, run with a
//! cleared environment, no stdin, and (for jobs) its own process group so an interrupt reaches the whole
//! tree. Nothing is ever SIGKILLed.

use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

pub const MAX_CAPTURE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// One command of a job.
#[derive(Clone, Debug)]
pub struct Step {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Exit codes that count as success for this step.
    pub ok_codes: Vec<i32>,
    /// What the log shows for this step.
    pub label: String,
}

pub fn base_env() -> Vec<(&'static str, &'static str)> {
    vec![
        ("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"),
        ("LC_ALL", "C.UTF-8"),
        ("TERM", "dumb"),
        ("NO_COLOR", "1"),
        ("DEBIAN_FRONTEND", "noninteractive"),
        ("NEEDRESTART_SUSPEND", "1"),
        ("APT_LISTCHANGES_FRONTEND", "none"),
    ]
}

fn command(program: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args).env_clear().envs(base_env()).stdin(Stdio::null());
    cmd
}

/// How long a command that overran its limit gets, after SIGINT and again after SIGTERM, before it is left alone.
pub const CAPTURE_GRACE: Duration = Duration::from_secs(10);

/// Keep at most [`MAX_CAPTURE_BYTES`] of a stream and discard the rest while still reading it, so a program that prints
/// without end can neither fill memory nor block on a full pipe. The buffer is shared so what was read before a stop
/// is still there.
fn drain<R: tokio::io::AsyncRead + Unpin + Send + 'static>(
    stream: Option<R>,
) -> (Arc<Mutex<Vec<u8>>>, Option<tokio::task::JoinHandle<()>>) {
    use tokio::io::AsyncReadExt;
    let buf = Arc::new(Mutex::new(Vec::new()));
    let mut reader = None;
    if let Some(mut stream) = stream {
        let sink = Arc::clone(&buf);
        reader = Some(tokio::spawn(async move {
            let mut chunk = [0u8; 8192];
            while let Ok(n) = stream.read(&mut chunk).await {
                if n == 0 {
                    break;
                }
                let mut b = sink.lock().unwrap_or_else(|e| e.into_inner());
                let room = MAX_CAPTURE_BYTES.saturating_sub(b.len());
                b.extend_from_slice(&chunk[..n.min(room)]);
            }
        }));
    }
    (buf, reader)
}

fn text(buf: &Mutex<Vec<u8>>) -> String {
    String::from_utf8_lossy(&buf.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
}

/// Run a read-only command to completion with a time limit and a bounded capture. A command that overruns is asked to
/// stop with SIGINT, then SIGTERM, and if it still runs it is left running (and collected when it ends): nothing is
/// ever SIGKILLed, because the commands run here include `apt-get` and `apt-mark`.
pub async fn capture(program: &Path, args: &[String], limit: Duration) -> Result<Captured, String> {
    capture_with_grace(program, args, limit, CAPTURE_GRACE).await
}

pub async fn capture_with_grace(program: &Path, args: &[String], limit: Duration, grace: Duration) -> Result<Captured, String> {
    let mut cmd = command(program, args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(false);
    let mut child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", program.display()))?;
    let pgid = child.id().map(|p| Pid::from_raw(p as i32));
    let ((out, out_reader), (err, err_reader)) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let status = match timeout(limit, child.wait()).await {
        Ok(Ok(status)) => status,
        Ok(Err(e)) => return Err(e.to_string()),
        Err(_) => {
            let mut ended = false;
            for signal in [Signal::SIGINT, Signal::SIGTERM] {
                if let Some(p) = pgid {
                    let _ = killpg(p, signal);
                }
                if timeout(grace, child.wait()).await.is_ok() {
                    ended = true;
                    break;
                }
            }
            let name = program.display();
            if ended {
                return Err(format!("{name} did not finish in {} s and was asked to stop", limit.as_secs()));
            }
            // Never kill it; a reaper collects it whenever it does end, so no zombie is left behind.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            return Err(format!("{name} did not finish in {} s and did not stop when asked; it was left running", limit.as_secs()));
        }
    };
    // The program is gone, but a grandchild may still hold the pipes open: give the readers a moment, keep what they have.
    for reader in [out_reader, err_reader].into_iter().flatten() {
        let _ = timeout(Duration::from_secs(2), reader).await;
    }
    Ok(Captured { code: status.code().unwrap_or(-1), stdout: text(&out), stderr: text(&err) })
}

/// Spawn a job step in its own process group with piped output.
pub fn spawn_step(step: &Step) -> std::io::Result<tokio::process::Child> {
    let mut cmd = command(&step.program, &step.args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(false);
    cmd.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A script written moments ago can fail to start with "Text file busy" when another test forks at the same
    /// instant (the child briefly holds the file open for writing). Retry that, and only that, in tests.
    async fn capture_t(program: &Path, args: &[String], limit: Duration) -> Result<Captured, String> {
        capture_with_grace_t(program, args, limit, CAPTURE_GRACE).await
    }

    async fn capture_with_grace_t(program: &Path, args: &[String], limit: Duration, grace: Duration) -> Result<Captured, String> {
        for _ in 0..40 {
            match capture_with_grace(program, args, limit, grace).await {
                Err(e) if e.contains("Text file busy") => tokio::time::sleep(Duration::from_millis(25)).await,
                other => return other,
            }
        }
        capture_with_grace(program, args, limit, grace).await
    }

    fn script(dir: &Path, body: &str) -> PathBuf {
        let p = dir.join("tool.sh");
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[tokio::test]
    async fn output_and_exit_code_come_back_and_a_flood_is_clipped() {
        let dir = tempfile::tempdir().unwrap();
        let tool = script(dir.path(), "#!/bin/sh\necho out; echo err >&2; exit 3\n");
        let r = capture_t(&tool, &[], Duration::from_secs(10)).await.unwrap();
        assert_eq!((r.code, r.stdout.as_str(), r.stderr.as_str()), (3, "out\n", "err\n"));
        // More than the cap is read and thrown away, not buffered and not left blocking the program.
        let flood = script(dir.path(), "#!/bin/sh\nhead -c 6000000 /dev/zero | tr '\\0' 'x'\n");
        let r = capture_t(&flood, &[], Duration::from_secs(30)).await.unwrap();
        assert_eq!((r.code, r.stdout.len()), (0, MAX_CAPTURE_BYTES));
    }

    /// Audit 2026-12-06: a capture that overran used to be SIGKILLed (`kill_on_drop`), including `apt-mark` and `apt-get`.
    #[tokio::test]
    async fn a_command_that_overruns_is_asked_to_stop_and_never_killed() {
        let dir = tempfile::tempdir().unwrap();
        let (pidfile, marker) = (dir.path().join("pid"), dir.path().join("got-int"));
        // Polite: leaves on SIGINT, so the caller sees that it was asked, not killed.
        let polite =
            script(dir.path(), &format!("#!/bin/sh\ntrap 'touch {}; exit 130' INT\nwhile :; do sleep 0.05; done\n", marker.display()));
        let e = capture_with_grace_t(&polite, &[], Duration::from_millis(200), Duration::from_secs(5)).await.unwrap_err();
        assert!(e.contains("was asked to stop"), "{e}");
        assert!(marker.exists(), "it was sent SIGINT");
        // Stubborn: ignores SIGINT and SIGTERM, so it is left running (and still alive afterwards), not killed.
        // It ends by itself after about three seconds, so the test leaves nothing behind.
        let stubborn = script(
            dir.path(),
            &format!(
                "#!/bin/sh\ntrap '' INT TERM\necho $$ > {}\ni=0\nwhile [ $i -lt 60 ]; do sleep 0.05; i=$((i+1)); done\n",
                pidfile.display()
            ),
        );
        let e = capture_with_grace_t(&stubborn, &[], Duration::from_millis(300), Duration::from_millis(300)).await.unwrap_err();
        assert!(e.contains("left running"), "{e}");
        let pid = std::fs::read_to_string(&pidfile).unwrap().trim().to_string();
        assert!(Path::new(&format!("/proc/{pid}")).exists(), "the stubborn command is still running: nothing killed it");
    }
}

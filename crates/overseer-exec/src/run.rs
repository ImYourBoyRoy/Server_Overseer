//! Running the engine and apt. Every command is a fixed program path with validated arguments, run with a
//! cleared environment, no stdin, and (for jobs) its own process group so an interrupt reaches the whole
//! tree. Nothing is ever SIGKILLed.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::time::timeout;

pub const MAX_CAPTURE_BYTES: usize = 4 * 1024 * 1024;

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

/// Run a read-only command to completion with a time limit and a bounded capture.
pub async fn capture(program: &Path, args: &[String], limit: Duration) -> Result<Captured, String> {
    let mut cmd = command(program, args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", program.display()))?;
    let out = match timeout(limit, child.wait_with_output()).await {
        Err(_) => return Err(format!("{} did not finish in {} s", program.display(), limit.as_secs())),
        Ok(Err(e)) => return Err(e.to_string()),
        Ok(Ok(o)) => o,
    };
    let clip = |b: &[u8]| String::from_utf8_lossy(&b[..b.len().min(MAX_CAPTURE_BYTES)]).into_owned();
    Ok(Captured { code: out.status.code().unwrap_or(-1), stdout: clip(&out.stdout), stderr: clip(&out.stderr) })
}

/// Spawn a job step in its own process group with piped output.
pub fn spawn_step(step: &Step) -> std::io::Result<tokio::process::Child> {
    let mut cmd = command(&step.program, &step.args);
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(false);
    cmd.spawn()
}

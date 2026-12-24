//! Runs one fixed script on a host over the system `ssh`, or locally. Read-only by construction: the
//! script text is a compile-time constant, it is passed on stdin (never as an argument), and host-key
//! checking is strict, so an unknown or changed host key is an error, not a prompt.

use serde::Serialize;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Unreachable,
    AuthFailed,
    HostKey,
    Timeout,
    Other,
}

#[derive(Debug, Clone)]
pub struct SshError {
    pub kind: Failure,
    pub message: String,
}

impl SshError {
    pub fn new(kind: Failure, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

pub fn classify(stderr: &str) -> SshError {
    let text = stderr.trim();
    let lower = text.to_lowercase();
    let first = text.lines().next().unwrap_or("ssh failed").to_string();
    let kind = if lower.contains("permission denied") || lower.contains("no more authentication methods") {
        Failure::AuthFailed
    } else if lower.contains("host key verification failed")
        || lower.contains("remote host identification has changed")
        || lower.contains("host key for")
    {
        Failure::HostKey
    } else if lower.contains("timed out") {
        Failure::Timeout
    } else if lower.contains("connection refused") || lower.contains("no route to host") || lower.contains("network is unreachable") {
        Failure::Unreachable
    } else {
        Failure::Other
    };
    let message = match kind {
        Failure::HostKey => "SSH host key is not trusted or has changed. Verify it, then connect once with ssh to record it.".to_string(),
        Failure::AuthFailed => "SSH key was refused.".to_string(),
        _ => first,
    };
    SshError::new(kind, message)
}

async fn feed(mut cmd: Command, script: &str, limit: Duration) -> Result<String, SshError> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| SshError::new(Failure::Other, format!("could not start the command: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(script.as_bytes()).await.map_err(|e| SshError::new(Failure::Other, format!("could not send the script: {e}")))?;
        let _ = stdin.shutdown().await;
    }
    let output = match timeout(limit, child.wait_with_output()).await {
        Err(_) => return Err(SshError::new(Failure::Timeout, "the host did not answer in time")),
        Ok(Err(e)) => return Err(SshError::new(Failure::Other, e.to_string())),
        Ok(Ok(o)) => o,
    };
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(classify(&String::from_utf8_lossy(&output.stderr)))
    }
}

/// The ssh program. `OVERSEER_SSH` replaces it for tests and development only.
pub fn program() -> std::ffi::OsString {
    std::env::var_os("OVERSEER_SSH").unwrap_or_else(|| "ssh".into())
}

/// The one place ssh options are defined: key only, no prompts, strict host keys, bounded connect.
pub fn ssh_command(user: &str, addr: &str, port: u16, key: &Path) -> Command {
    let mut cmd = Command::new(program());
    cmd.arg("-p")
        .arg(port.to_string())
        .arg("-i")
        .arg(key)
        .args(["-o", "IdentitiesOnly=yes"])
        .args(["-o", "BatchMode=yes"])
        .args(["-o", "StrictHostKeyChecking=yes"])
        .args(["-o", "ConnectTimeout=6"])
        .args(["-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"])
        .args(["-o", "ControlMaster=no", "-o", "ControlPath=none"])
        .args(["-o", "LogLevel=ERROR"])
        .arg("--")
        .arg(format!("{user}@{addr}"));
    cmd
}

pub async fn run_remote(user: &str, addr: &str, port: u16, key: &Path, script: &str, limit: Duration) -> Result<String, SshError> {
    let mut cmd = ssh_command(user, addr, port, key);
    cmd.args(["sh", "-s"]);
    feed(cmd, script, limit).await
}

pub async fn run_local(script: &str, limit: Duration) -> Result<String, SshError> {
    let mut cmd = Command::new("sh");
    cmd.arg("-s");
    feed(cmd, script, limit).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_ssh_failures() {
        assert_eq!(classify("user@h: Permission denied (publickey,password).").kind, Failure::AuthFailed);
        assert_eq!(classify("Host key verification failed.").kind, Failure::HostKey);
        assert_eq!(classify("ssh: connect to host 1.2.3.4 port 22: Connection timed out").kind, Failure::Timeout);
        assert_eq!(classify("ssh: connect to host 1.2.3.4 port 22: Connection refused").kind, Failure::Unreachable);
        assert_eq!(classify("something odd").kind, Failure::Other);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_a_script_locally_through_stdin() {
        let out = run_local("echo hello; exit 0", Duration::from_secs(5)).await.unwrap();
        assert_eq!(out.trim(), "hello");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failing_script_is_an_error_not_a_panic() {
        assert!(run_local("echo oops >&2; exit 3", Duration::from_secs(5)).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_slow_script_times_out() {
        let err = run_local("sleep 5", Duration::from_millis(200)).await.unwrap_err();
        assert_eq!(err.kind, Failure::Timeout);
    }
}

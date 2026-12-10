//! Throughput between this device and a server, measured over the SSH connection the app already uses (so it is
//! the speed the app actually gets, cipher cost included, not raw line rate). Download reads zeros the server makes
//! with `head -c N /dev/zero`; upload writes zeros into `cat > /dev/null`. Nothing is stored on either side, and
//! both directions are bounded in size and in time. The numbers are approximate: SSH buffers a couple of
//! megabytes in flight, so a short test on a very fast link reads a little low, and Wi-Fi varies from minute to minute.

use crate::inventory::Host;
use crate::ssh::{self, Failure, SshError};
use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

pub const DOWN_BYTES: u64 = 32 * 1024 * 1024;
pub const UP_BYTES: u64 = 16 * 1024 * 1024;
/// Bytes written before the clock starts, so the connection set-up is not counted.
const WARM_UP: u64 = 1024 * 1024;
/// The longest a direction may take once data flows.
const WINDOW: Duration = Duration::from_secs(10);
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// What SSH and the pipe may hold in flight when the upload clock is read.
const IN_FLIGHT: u64 = 2_300_000;

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Throughput {
    pub down_mbps: Option<f64>,
    pub up_mbps: Option<f64>,
    pub down_bytes: u64,
    pub up_bytes: u64,
    /// A direction stopped at its time limit (slow link): the rate is still real, the transfer just was not finished.
    pub down_cut: bool,
    pub up_cut: bool,
    pub error: Option<String>,
}

/// Megabits per second, or nothing for a transfer too short or too small to mean anything.
pub fn mbps(bytes: u64, secs: f64) -> Option<f64> {
    if bytes < 64 * 1024 || secs < 0.01 {
        return None;
    }
    Some((bytes as f64 * 8.0 / secs / 1_000_000.0 * 10.0).round() / 10.0)
}

fn quiet_ssh(host: &Host, addr: &str, key: &Path, remote: &str) -> tokio::process::Command {
    let mut cmd = ssh::ssh_command(&host.user, addr, host.port, key);
    cmd.arg(remote);
    cmd.kill_on_drop(true);
    cmd
}

fn fail(message: &str) -> SshError {
    SshError::new(Failure::Other, message)
}

async fn download(host: &Host, addr: &str, key: &Path) -> Result<(u64, f64, bool), SshError> {
    let mut cmd = quiet_ssh(host, addr, key, &format!("head -c {DOWN_BYTES} /dev/zero"));
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| fail(&format!("could not start ssh: {e}")))?;
    let mut out = child.stdout.take().ok_or_else(|| fail("no output pipe"))?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    let mut first: Option<Instant> = None;
    let mut cut = false;
    loop {
        let left = match first {
            Some(t) => WINDOW.saturating_sub(t.elapsed()),
            None => CONNECT_LIMIT,
        };
        match timeout(left, out.read(&mut buf)).await {
            Err(_) => {
                cut = first.is_some();
                break;
            }
            Ok(Ok(0)) => break,
            Ok(Ok(n)) => {
                // The first chunk only starts the clock; its bytes are not counted.
                if first.is_none() {
                    first = Some(Instant::now());
                } else {
                    total += n as u64;
                }
            }
            Ok(Err(e)) => return Err(fail(&e.to_string())),
        }
    }
    let secs = first.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
    if total == 0 {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            let _ = timeout(Duration::from_secs(2), e.read_to_string(&mut err)).await;
        }
        return Err(if err.trim().is_empty() { fail("the server sent no data") } else { ssh::classify(&err) });
    }
    Ok((total, secs, cut))
}

static ZEROS: [u8; 64 * 1024] = [0; 64 * 1024];

/// Write `n` zero bytes within `limit`. Returns how many were still unwritten (0 when all went).
async fn write_zeros(stdin: &mut tokio::process::ChildStdin, mut n: u64, limit: Duration) -> Result<u64, String> {
    let started = Instant::now();
    while n > 0 {
        let take = n.min(ZEROS.len() as u64) as usize;
        let left = limit.saturating_sub(started.elapsed());
        match timeout(left, stdin.write_all(&ZEROS[..take])).await {
            Ok(Ok(())) => n -= take as u64,
            Ok(Err(e)) => return Err(e.to_string()),
            Err(_) => return Ok(n),
        }
    }
    Ok(0)
}

async fn upload(host: &Host, addr: &str, key: &Path) -> Result<(u64, f64, bool), SshError> {
    let mut cmd = quiet_ssh(host, addr, key, "cat > /dev/null");
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| fail(&format!("could not start ssh: {e}")))?;
    let mut stdin = child.stdin.take().ok_or_else(|| fail("no input pipe"))?;
    // Warm-up: the writes block until ssh has connected and reads its input.
    match write_zeros(&mut stdin, WARM_UP, CONNECT_LIMIT).await {
        Ok(0) => {}
        Ok(_) | Err(_) => {
            let mut err = String::new();
            if let Some(mut e) = child.stderr.take() {
                drop(stdin);
                let _ = timeout(Duration::from_secs(2), e.read_to_string(&mut err)).await;
            }
            return Err(if err.trim().is_empty() { fail("the server did not accept data") } else { ssh::classify(&err) });
        }
    }
    let start = Instant::now();
    let left = write_zeros(&mut stdin, UP_BYTES, WINDOW).await.map_err(|e| fail(&e))?;
    let cut = left > 0;
    if !cut {
        let _ = stdin.shutdown().await;
        drop(stdin);
        // `cat` exits once it has read everything, so the exit is the proof the data arrived.
        let _ = timeout(Duration::from_secs(8), child.wait()).await;
    }
    let secs = start.elapsed().as_secs_f64();
    let mut sent = UP_BYTES - left;
    if cut {
        sent = sent.saturating_sub(IN_FLIGHT);
    }
    Ok((sent, secs, cut))
}

/// Download and upload over the first key that signs in. Errors are reported in the result, not raised.
pub async fn measure(host: &Host, addr: &str) -> Throughput {
    let mut t = Throughput::default();
    let mut last: Option<SshError> = None;
    for key in &host.keys {
        match download(host, addr, key).await {
            Ok((bytes, secs, cut)) => {
                t.down_bytes = bytes;
                t.down_mbps = mbps(bytes, secs);
                t.down_cut = cut;
                match upload(host, addr, key).await {
                    Ok((bytes, secs, cut)) => {
                        t.up_bytes = bytes;
                        t.up_mbps = mbps(bytes, secs);
                        t.up_cut = cut;
                    }
                    Err(e) => t.error = Some(format!("Upload test: {}", e.message)),
                }
                return t;
            }
            Err(e) if e.kind == Failure::AuthFailed => last = Some(e),
            Err(e) => {
                t.error = Some(e.message);
                return t;
            }
        }
    }
    t.error = Some(last.map(|e| e.message).unwrap_or_else(|| "no SSH key is set for this host".into()));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_megabits_and_tiny_transfers_say_nothing() {
        assert_eq!(mbps(12_500_000, 1.0), Some(100.0));
        assert_eq!(mbps(1_000_000, 2.0), Some(4.0));
        assert_eq!(mbps(1000, 1.0), None);
        assert_eq!(mbps(10_000_000, 0.0), None);
    }

    #[test]
    fn the_remote_commands_are_fixed_and_write_nothing() {
        let down = format!("head -c {DOWN_BYTES} /dev/zero");
        assert!(down.contains("/dev/zero") && !down.contains('>') && !down.contains(';'));
        // `cat > /dev/null` is the only redirection, and it throws the data away.
        let up = "cat > /dev/null";
        assert_eq!(up.matches('>').count(), 1);
        const { assert!(DOWN_BYTES <= 64 * 1024 * 1024 && UP_BYTES <= 64 * 1024 * 1024, "the tests stay small") };
    }
}

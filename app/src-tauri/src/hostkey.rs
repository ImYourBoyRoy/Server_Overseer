//! Trusting a new server's SSH host key, on purpose. The window shows the fingerprint, the person confirms
//! it matches the server, and only then is that exact key appended to `~/.ssh/known_hosts`. A key that
//! differs from one already recorded is never overwritten: that is what an impostor looks like.

use crate::inventory::{home_dir, valid_addr};
use serde::Serialize;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::timeout;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct HostKey {
    pub algorithm: String,
    /// `SHA256:...`, as `ssh-keygen -l` prints it and as the server's own tools show it.
    pub fingerprint: String,
    /// The known_hosts line that would be recorded. Not shown to the person.
    #[serde(skip)]
    pub line: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Scan {
    pub keys: Vec<HostKey>,
    /// A key for this address is already in known_hosts.
    pub known: bool,
    /// Known, and at least one scanned key matches it. `false` with `known` means the key CHANGED.
    pub matches_known: bool,
}

async fn run(program: &str, args: &[&str], stdin: Option<&str>, limit: Duration) -> Result<(i32, String), String> {
    let mut cmd = Command::new(program);
    cmd.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| format!("could not run {program}: {e}"))?;
    if let Some(mut si) = child.stdin.take() {
        if let Some(text) = stdin {
            si.write_all(text.as_bytes()).await.map_err(|e| e.to_string())?;
        }
        let _ = si.shutdown().await;
    }
    let out = timeout(limit, child.wait_with_output()).await.map_err(|_| format!("{program} timed out"))?.map_err(|e| e.to_string())?;
    Ok((out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned()))
}

/// `256 SHA256:xxxx host (ED25519)` -> (`SHA256:xxxx`, `ed25519`)
pub fn parse_fingerprints(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let _bits = f.next()?;
            let fp = f.next().filter(|x| x.starts_with("SHA256:"))?;
            let algo = l.rsplit_once('(').and_then(|(_, r)| r.strip_suffix(')'))?;
            Some((fp.to_string(), algo.to_lowercase()))
        })
        .collect()
}

/// `ssh-keygen -F host -l` prints `# Host ... found: line N` comments, then `host ALGO SHA256:xxxx`.
pub fn parse_known_fingerprints(output: &str) -> Vec<String> {
    output
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_whitespace().nth(2))
        .filter(|f| f.starts_with("SHA256:"))
        .map(String::from)
        .collect()
}

fn known_hosts() -> Result<std::path::PathBuf, String> {
    Ok(home_dir().ok_or("no home directory")?.join(".ssh").join("known_hosts"))
}

/// Ask the server for its keys (hashed host names) and say whether we already trust it.
/// How known_hosts names a host: plain for port 22, `[host]:port` otherwise.
pub fn known_name(addr: &str, port: u16) -> String {
    if port == 22 { addr.to_string() } else { format!("[{addr}]:{port}") }
}

pub async fn scan(addr: &str, port: u16) -> Result<Scan, String> {
    if !valid_addr(addr) || port == 0 {
        return Err("not a valid address".into());
    }
    let port_arg = port.to_string();
    let (_, scanned) =
        run("ssh-keyscan", &["-H", "-T", "6", "-p", &port_arg, "-t", "ed25519,ecdsa,rsa", addr], None, Duration::from_secs(20)).await?;
    let lines: Vec<String> = scanned.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).map(String::from).collect();
    if lines.is_empty() {
        return Err("The server did not offer an SSH host key. Check the address and that SSH is running.".into());
    }
    let (_, fps) = run("ssh-keygen", &["-l", "-f", "-"], Some(&format!("{}\n", lines.join("\n"))), Duration::from_secs(10)).await?;
    let parsed = parse_fingerprints(&fps);
    if parsed.len() != lines.len() {
        return Err("Could not read the fingerprints the server offered.".into());
    }
    let keys: Vec<HostKey> =
        lines.into_iter().zip(parsed).map(|(line, (fingerprint, algorithm))| HostKey { algorithm, fingerprint, line }).collect();

    // What do we already trust for this address?
    let name = known_name(addr, port);
    let (code, found) = run("ssh-keygen", &["-F", &name, "-l"], None, Duration::from_secs(10)).await?;
    let known = code == 0;
    let known_fps = parse_known_fingerprints(&found);
    let matches_known = known && keys.iter().any(|k| known_fps.contains(&k.fingerprint));
    Ok(Scan { keys, known, matches_known })
}

/// Record the key whose fingerprint the person confirmed. Rescans first: the key must still be the one they saw.
pub async fn pin(addr: &str, port: u16, fingerprint: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let scan = scan(addr, port).await?;
    if scan.known && !scan.matches_known {
        return Err("A DIFFERENT host key is already recorded for this address. It was not changed. If the server was reinstalled, remove the old entry yourself with ssh-keygen -R, after checking.".into());
    }
    if scan.known {
        return Ok(()); // already trusted, same key
    }
    let key = scan
        .keys
        .iter()
        .find(|k| k.fingerprint == fingerprint)
        .ok_or("The server now offers a different key than the one you confirmed. Nothing was recorded; scan again and re-check.")?;
    let path = known_hosts()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
    }
    let mut f = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path).map_err(|e| e.to_string())?;
    writeln!(f, "{}", key.line).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_hosts_names_use_brackets_only_for_other_ports() {
        assert_eq!(known_name("10.0.0.1", 22), "10.0.0.1");
        assert_eq!(known_name("10.0.0.1", 2222), "[10.0.0.1]:2222");
    }

    #[test]
    fn parses_ssh_keygen_fingerprint_lines() {
        let out = "256 SHA256:AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExample0 192.168.1.30 (ED25519)\n3072 SHA256:abcDEF+/123 192.168.1.30 (RSA)\n";
        assert_eq!(
            parse_fingerprints(out),
            vec![
                ("SHA256:AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExample0".into(), "ed25519".into()),
                ("SHA256:abcDEF+/123".into(), "rsa".into())
            ]
        );
        assert!(parse_fingerprints("garbage\n# comment\n").is_empty());
    }

    #[test]
    fn parses_the_known_hosts_lookup_format_captured_from_a_real_host() {
        let out = "# Host 192.168.1.30 found: line 19 \n192.168.1.30 ED25519 SHA256:AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExample0\n# Host 192.168.1.30 found: line 22 \n192.168.1.30 RSA SHA256:BBBBC3NzaC1yc2EAAAADAQABAAABgQExampleExampleExample\n";
        assert_eq!(
            parse_known_fingerprints(out),
            vec!["SHA256:AAAAC3NzaC1lZDI1NTE5AAAAIExampleExampleExample0", "SHA256:BBBBC3NzaC1yc2EAAAADAQABAAABgQExampleExampleExample"]
        );
        assert!(parse_known_fingerprints("").is_empty());
    }

    /// Manual check (read-only): scans a host that is already trusted, named by `OVERSEER_TEST_ADDR`.
    #[tokio::test]
    #[ignore]
    async fn scans_a_real_trusted_host() {
        let addr = std::env::var("OVERSEER_TEST_ADDR").expect("set OVERSEER_TEST_ADDR to a host that is already trusted");
        let s = scan(&addr, 22).await.unwrap();
        println!("{:?}", s.keys.iter().map(|k| (&k.algorithm, &k.fingerprint)).collect::<Vec<_>>());
        println!("known={} matches_known={}", s.known, s.matches_known);
        assert!(s.known && s.matches_known, "a trusted host's key must match what is recorded");
    }

    #[tokio::test]
    async fn a_hostile_address_is_refused_before_any_command_runs() {
        for bad in ["-oProxyCommand=x", "a b", "a;b", ""] {
            assert!(scan(bad, 22).await.is_err(), "{bad:?}");
            assert!(pin(bad, 22, "SHA256:x").await.is_err(), "{bad:?}");
        }
    }
}

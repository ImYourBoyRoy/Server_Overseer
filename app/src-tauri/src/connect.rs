//! Testing a host's connection settings address by address: can we reach the SSH port, do we trust the host
//! key, and does the login work. Read-only: it runs `exit 0` and nothing else.

use crate::hostkey;
use crate::inventory::{Host, home_dir};
use crate::probe::test_addresses;
use crate::ssh::{self, Failure};
use serde::Serialize;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum KeyState {
    /// Recorded in known_hosts and the server's key matches it.
    Trusted,
    /// Not recorded yet: the person must verify the fingerprint before the app connects.
    New,
    /// Recorded, but the server now offers a different key. Do not connect.
    Changed,
    /// Could not be checked (no answer, or the scan failed).
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddressReport {
    pub addr: String,
    pub label: String,
    pub enabled: bool,
    pub reachable: bool,
    pub ms: Option<u64>,
    pub host_key: KeyState,
    /// For a new key: what the server offers, so the person can compare fingerprints.
    pub fingerprints: Vec<String>,
    pub login_ok: bool,
    /// One plain sentence about the login.
    pub login: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionReport {
    pub addresses: Vec<AddressReport>,
    /// The address the app would use right now: the first enabled one that logs in.
    pub in_use: Option<String>,
    pub user: String,
    pub port: u16,
    pub key_path: String,
    pub checked_at: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SshKey {
    pub path: String,
    pub name: String,
    pub comment: String,
}

/// Private keys in ~/.ssh that have a matching .pub file.
pub fn ssh_keys() -> Vec<SshKey> {
    let Some(dir) = home_dir().map(|h| h.join(".ssh")) else { return Vec::new() };
    let mut keys: Vec<SshKey> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?.to_string();
            if name.ends_with(".pub") || !path.is_file() {
                return None;
            }
            let public = std::fs::read_to_string(dir.join(format!("{name}.pub"))).ok()?;
            Some(SshKey { path: path.display().to_string(), name, comment: public.split_whitespace().nth(2).unwrap_or("").to_string() })
        })
        .collect();
    keys.sort_by(|a, b| a.name.cmp(&b.name));
    keys
}

/// Try the person's own keys, one at a time, on the first address whose host key is already trusted. A key
/// that signs in is returned; nothing is changed or saved. At most six keys are tried, because every refused
/// key is a failed login the server may count.
pub async fn find_working_key(host: &Host) -> Result<Option<SshKey>, String> {
    let tests = test_addresses(host).await;
    let mut chosen: Option<String> = None;
    for t in tests.iter().filter(|t| t.reachable && t.enabled) {
        if let Ok(scan) = hostkey::scan(&t.addr, host.port).await
            && scan.known
            && scan.matches_known
        {
            chosen = Some(t.addr.clone());
            break;
        }
    }
    let addr = chosen.ok_or("No address with a trusted host key answered. Trust the server's host key first (Connection tab).")?;
    let mut keys = ssh_keys();
    // The key already configured is tried first, then the rest.
    keys.sort_by_key(|k| std::path::Path::new(&k.path) != host.keys.first().map(|p| p.as_path()).unwrap_or(std::path::Path::new("")));
    for key in keys.into_iter().take(6) {
        if ssh::run_remote(&host.user, &addr, host.port, std::path::Path::new(&key.path), "exit 0", Duration::from_secs(15)).await.is_ok() {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

async fn one(host: &Host, addr: String, label: String, enabled: bool, reachable: bool, ms: Option<u64>) -> AddressReport {
    let mut r = AddressReport {
        addr: addr.clone(),
        label,
        enabled,
        reachable,
        ms,
        host_key: KeyState::Unknown,
        fingerprints: Vec::new(),
        login_ok: false,
        login: String::new(),
    };
    if !reachable {
        r.login = format!("Nothing answered on port {}.", host.port);
        return r;
    }
    match hostkey::scan(&addr, host.port).await {
        Err(e) => {
            r.login = format!("Could not read the server's host key: {e}");
            return r;
        }
        Ok(scan) => {
            r.host_key = if scan.known && scan.matches_known {
                KeyState::Trusted
            } else if scan.known {
                KeyState::Changed
            } else {
                KeyState::New
            };
            if r.host_key == KeyState::New {
                r.fingerprints = scan.keys.iter().map(|k| format!("{} {}", k.algorithm, k.fingerprint)).collect();
            }
        }
    }
    match r.host_key {
        KeyState::New => r.login = "Not tested: verify and trust the server's host key first.".into(),
        KeyState::Changed => {
            r.login = "Not tested: the server's host key CHANGED since it was trusted. Do not connect until you know why.".into()
        }
        KeyState::Unknown => {}
        KeyState::Trusted => {
            if host.keys.is_empty() {
                r.login = "No SSH key is set for this host.".into();
                return r;
            }
            let mut refused = false;
            for key in &host.keys {
                match ssh::run_remote(&host.user, &addr, host.port, key, "exit 0", Duration::from_secs(20)).await {
                    Ok(_) => {
                        r.login_ok = true;
                        r.login =
                            format!("Signed in as {} with {}.", host.user, key.file_name().and_then(|n| n.to_str()).unwrap_or("the key"));
                        break;
                    }
                    Err(e) if e.kind == Failure::AuthFailed => refused = true,
                    Err(e) => {
                        r.login = e.message;
                        break;
                    }
                }
            }
            if !r.login_ok && refused && r.login.is_empty() {
                r.login = format!("The server refused the key. Add its public key to {}'s authorized_keys on the server.", host.user);
            }
        }
    }
    r
}

pub async fn test(host: &Host) -> ConnectionReport {
    let tests = test_addresses(host).await;
    let tasks: Vec<_> = tests
        .into_iter()
        .map(|t| {
            let host = host.clone();
            tokio::spawn(async move { one(&host, t.addr, t.label, t.enabled, t.reachable, t.ms).await })
        })
        .collect();
    let mut addresses = Vec::new();
    for t in tasks {
        if let Ok(r) = t.await {
            addresses.push(r);
        }
    }
    let in_use = addresses.iter().find(|a| a.enabled && a.login_ok).map(|a| a.addr.clone());
    let checked_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    ConnectionReport { addresses, in_use, user: host.user.clone(), port: host.port, key_path: host.key_path.clone(), checked_at }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Manual check against the real fleet (read-only): `cargo test --lib -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn tests_every_address_of_the_real_hosts() {
        for host in crate::inventory::load().hosts.into_iter().filter(|h| !h.local) {
            let r = test(&host).await;
            println!("{} (as {} on port {}, key {}) in use: {:?}", host.id, r.user, r.port, r.key_path, r.in_use);
            for a in &r.addresses {
                println!(
                    "    {:<16} {:<10} reach={} {:?} key={:?} login_ok={} | {}",
                    a.addr, a.label, a.reachable, a.ms, a.host_key, a.login_ok, a.login
                );
            }
        }
    }

    /// Manual check (read-only): the configured key is tried first, so a healthy host sees one login.
    /// Name the host with `OVERSEER_TEST_HOST` (an id from your inventory).
    #[tokio::test]
    #[ignore]
    async fn finds_the_working_key_on_a_real_host() {
        let host = crate::inventory::load()
            .hosts
            .into_iter()
            .find(|h| Some(h.id.as_str()) == std::env::var("OVERSEER_TEST_HOST").ok().as_deref())
            .expect("set OVERSEER_TEST_HOST to a host id");
        let k = find_working_key(&host).await.unwrap();
        println!("working key: {:?}", k.map(|k| k.name));
    }

    #[tokio::test]
    async fn an_address_nothing_answers_on_is_reported_not_connected_to() {
        let host = Host {
            id: "x".into(),
            name: "x".into(),
            role: String::new(),
            tags: vec![],
            user: "u".into(),
            local: false,
            source: "app".into(),
            removable: true,
            port: 1,
            monitor: true,
            refresh_minutes: 0,
            key_path: String::new(),
            overridden: false,
            login_account: String::new(),
            addresses: vec![crate::inventory::Address { addr: "127.0.0.1".into(), label: "loop".into(), enabled: true }],
            keys: vec![],
        };
        let r = test(&host).await;
        assert_eq!(r.addresses.len(), 1);
        assert!(!r.addresses[0].reachable && !r.addresses[0].login_ok);
        assert!(r.addresses[0].login.contains("Nothing answered on port 1"));
        assert!(r.in_use.is_none());
    }
}

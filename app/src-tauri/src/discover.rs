//! Finding servers instead of typing them in. Read-only, and only two sources:
//!  * Tailscale's own peer list (`tailscale status --json`);
//!  * SSH ports open on this machine's own *private* IPv4 subnets: a TCP connect to port 22 and a read of the
//!    SSH banner. No login is attempted and nothing is sent. Public addresses are never scanned.

use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::time::timeout;

/// At most this many addresses are probed in one discovery.
const MAX_SCAN: usize = 1024;
const CONNECT: Duration = Duration::from_millis(600);
const BANNER: Duration = Duration::from_millis(900);

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FoundAddress {
    pub addr: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Candidate {
    /// A suggested short name, already valid as a server name.
    pub name: String,
    pub addresses: Vec<FoundAddress>,
    pub os_hint: String,
    pub banner: String,
    /// `tailscale`, or the subnet it was found on.
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Discovery {
    pub candidates: Vec<Candidate>,
    pub subnets: Vec<String>,
    pub scanned: usize,
    pub tailscale: String,
    /// Servers that were found but are already in the app, so they are not offered again.
    pub already_added: Vec<String>,
    /// Tailscale devices that answered nothing on the SSH port (phones, tablets, most desktops).
    pub tailscale_without_ssh: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TsPeer {
    pub name: String,
    pub dns: String,
    pub ips: Vec<String>,
    pub os: String,
    pub online: bool,
}

/// `tailscale status --json`: `Peer` is a map of peers; this machine is `Self` and is skipped.
pub fn parse_tailscale(json: &str) -> Vec<TsPeer> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let Some(peers) = v.get("Peer").and_then(Value::as_object) else { return Vec::new() };
    let mut out: Vec<TsPeer> = peers
        .values()
        .filter_map(|p| {
            let name = p.get("HostName")?.as_str()?.to_string();
            let dns = p.get("DNSName").and_then(Value::as_str).unwrap_or("").trim_end_matches('.').to_string();
            let ips = p
                .get("TailscaleIPs")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
                .unwrap_or_default();
            Some(TsPeer {
                name,
                dns,
                ips,
                os: p.get("OS").and_then(Value::as_str).unwrap_or("").to_string(),
                online: p.get("Online").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn private_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// The addresses to probe for an interface `own/prefix`. Never public. A large network is limited to the /24
/// the machine is on, so a discovery stays small and polite.
pub fn subnet_hosts(own: Ipv4Addr, prefix: u8) -> Vec<Ipv4Addr> {
    if !private_v4(own) || prefix == 0 || prefix > 30 {
        return Vec::new();
    }
    let p = prefix.max(24);
    let mask: u32 = u32::MAX << (32 - p);
    let net = u32::from(own) & mask;
    let size = 1u32 << (32 - p);
    (1..size.saturating_sub(1)).map(|i| Ipv4Addr::from(net + i)).filter(|a| *a != own).take(MAX_SCAN).collect()
}

pub fn os_hint(banner: &str) -> String {
    let b = banner.to_lowercase();
    for (needle, name) in [
        ("ubuntu", "Ubuntu"),
        ("debian", "Debian"),
        ("raspbian", "Raspberry Pi OS"),
        ("openssh_for_windows", "Windows"),
        ("freebsd", "FreeBSD"),
        ("fedora", "Fedora"),
        ("el9", "RHEL-family"),
        ("el8", "RHEL-family"),
    ] {
        if b.contains(needle) {
            return name.into();
        }
    }
    String::new()
}

/// A short name that passes the app's server-name rule: lowercase letters, digits, '-' and '_'.
pub fn sanitize_name(raw: &str, fallback: &str) -> String {
    let first = raw.split('.').next().unwrap_or("");
    let mut s: String = first
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    s = s.trim_matches(|c| c == '-' || c == '_').to_string();
    s.truncate(32);
    if s.is_empty() { fallback.to_string() } else { s }
}

/// Connect to `ip:22` and read the SSH banner. `None` if nothing answers or it is not SSH.
pub async fn probe_ssh(ip: &str, port: u16) -> Option<String> {
    let mut s = timeout(CONNECT, TcpStream::connect((ip, port))).await.ok()?.ok()?;
    let mut buf = [0u8; 128];
    let n = timeout(BANNER, s.read(&mut buf)).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&buf[..n]);
    let line = text.lines().next()?.trim();
    line.starts_with("SSH-").then(|| line.to_string())
}

/// A name from the system resolver (DNS, mDNS or /etc/hosts), if it has one for this address.
async fn reverse_name(ip: &str) -> Option<String> {
    let out = timeout(
        Duration::from_millis(1200),
        Command::new("getent").args(["hosts", ip]).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .ok()?
    .ok()?;
    String::from_utf8_lossy(&out.stdout).split_whitespace().nth(1).map(String::from)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub iface: String,
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

/// `ip -j -4 addr show scope global`. Container and VM bridges are skipped: they are not your network.
pub fn parse_ip_json(json: &str) -> Vec<Local> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let mut out = Vec::new();
    for ifc in v.as_array().into_iter().flatten() {
        let name = ifc.get("ifname").and_then(Value::as_str).unwrap_or("");
        if name.starts_with("docker")
            || name.starts_with("br-")
            || name.starts_with("veth")
            || name.starts_with("virbr")
            || name == "lo"
            || name.starts_with("tailscale")
        {
            continue;
        }
        for a in ifc.get("addr_info").and_then(Value::as_array).into_iter().flatten() {
            let (Some(local), Some(prefix)) = (a.get("local").and_then(Value::as_str), a.get("prefixlen").and_then(Value::as_u64)) else {
                continue;
            };
            if let Ok(addr) = local.parse::<Ipv4Addr>() {
                out.push(Local { iface: name.to_string(), addr, prefix: prefix as u8 });
            }
        }
    }
    out
}

async fn run_text(program: &str, args: &[&str]) -> Option<String> {
    let out = timeout(
        Duration::from_secs(8),
        Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).output(),
    )
    .await
    .ok()?
    .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Combine the sources into one list of unknown servers. Pure, so it can be tested without a network.
pub fn build_candidates(
    ts: &[(TsPeer, Option<String>)],
    found: &[(String, String, Option<String>, String)],
    known: &HashSet<String>,
    known_names: &HashSet<String>,
    own: &HashSet<String>,
) -> (Vec<Candidate>, Vec<String>, usize) {
    let mut by_ip: HashMap<String, Candidate> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut already: Vec<String> = Vec::new();
    let mut no_ssh = 0usize;

    for (p, banner) in ts.iter().filter(|(p, _)| p.online) {
        let Some(banner) = banner else {
            no_ssh += 1;
            continue;
        };
        let mut addresses: Vec<FoundAddress> = Vec::new();
        if !p.dns.is_empty() {
            addresses.push(FoundAddress { addr: p.dns.clone(), label: "tailscale name".into() });
        }
        for ip in &p.ips {
            if !ip.contains(':') {
                addresses.push(FoundAddress { addr: ip.clone(), label: "tailscale".into() });
            }
        }
        if addresses.is_empty() || addresses.iter().any(|a| own.contains(&a.addr)) {
            continue;
        }
        if addresses.iter().any(|a| known.contains(&a.addr)) || known_names.contains(&sanitize_name(&p.name, "")) {
            already.push(p.name.clone());
            continue;
        }
        let key = p.ips.iter().find(|i| !i.contains(':')).cloned().unwrap_or_else(|| p.dns.clone());
        order.push(key.clone());
        by_ip.insert(
            key,
            Candidate {
                name: sanitize_name(&p.name, "server"),
                addresses,
                os_hint: Some(os_hint(banner)).filter(|h| !h.is_empty()).unwrap_or_else(|| p.os.clone()),
                banner: banner.clone(),
                sources: vec!["tailscale".into()],
            },
        );
    }

    for (ip, subnet, name, banner) in found {
        if own.contains(ip) {
            continue;
        }
        if known.contains(ip) {
            already.push(name.clone().unwrap_or_else(|| ip.clone()));
            continue;
        }
        // A server may be both on the LAN and on Tailscale: attach the LAN address to the Tailscale entry
        // when the resolver gave the same name.
        let merged = name.as_ref().and_then(|n| {
            let want = sanitize_name(n, "");
            by_ip.values_mut().find(|c| !want.is_empty() && c.name == want)
        });
        if let Some(c) = merged {
            c.addresses.insert(0, FoundAddress { addr: ip.clone(), label: "lan".into() });
            c.sources.push(subnet.clone());
            continue;
        }
        let nm = name
            .as_deref()
            .map(|n| sanitize_name(n, ""))
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("server-{}", ip.rsplit('.').next().unwrap_or("x")));
        if known_names.contains(&nm) {
            already.push(nm);
            continue;
        }
        order.push(ip.clone());
        by_ip.insert(
            ip.clone(),
            Candidate {
                name: nm,
                addresses: vec![FoundAddress { addr: ip.clone(), label: "lan".into() }],
                os_hint: os_hint(banner),
                banner: banner.clone(),
                sources: vec![subnet.clone()],
            },
        );
    }

    already.sort();
    already.dedup();
    (order.into_iter().filter_map(|k| by_ip.remove(&k)).collect(), already, no_ssh)
}

/// Everything this app can find out about neighbouring servers, within about 15 seconds.
pub async fn discover(known: HashSet<String>, known_names: HashSet<String>) -> Discovery {
    let mut d = Discovery::default();
    let ts_json = run_text("tailscale", &["status", "--json"]).await;
    let ts = match &ts_json {
        Some(j) => {
            let peers = parse_tailscale(j);
            d.tailscale = format!("{} peer(s) on your tailnet", peers.len());
            peers
        }
        None => {
            d.tailscale = "Tailscale is not available on this device, so its peers were not listed.".into();
            Vec::new()
        }
    };

    // A phone or tablet on Tailscale has no SSH server: only peers that answer on port 22 are offered.
    let probes: Vec<_> = ts
        .iter()
        .map(|p| {
            let ip = p.ips.iter().find(|i| !i.contains(':')).cloned();
            let online = p.online;
            tokio::spawn(async move {
                match (online, ip) {
                    (true, Some(ip)) => probe_ssh(&ip, 22).await,
                    _ => None,
                }
            })
        })
        .collect();
    let mut ts_with: Vec<(TsPeer, Option<String>)> = Vec::new();
    for (p, t) in ts.into_iter().zip(probes) {
        ts_with.push((p, t.await.ok().flatten()));
    }

    let locals = match run_text("ip", &["-j", "-4", "addr", "show", "scope", "global"]).await {
        Some(j) => parse_ip_json(&j),
        None => Vec::new(),
    };
    let own: HashSet<String> = locals.iter().map(|l| l.addr.to_string()).collect();
    let mut targets: Vec<(Ipv4Addr, String)> = Vec::new();
    for l in &locals {
        let hosts = subnet_hosts(l.addr, l.prefix);
        if hosts.is_empty() {
            continue;
        }
        let label = format!("{}/{}", Ipv4Addr::from(u32::from(l.addr) & (u32::MAX << (32 - l.prefix.max(24)))), l.prefix.max(24));
        if !d.subnets.contains(&label) {
            d.subnets.push(label.clone());
            targets.extend(hosts.into_iter().map(|h| (h, label.clone())));
        }
    }
    targets.truncate(MAX_SCAN);
    d.scanned = targets.len();

    let gate = Arc::new(Semaphore::new(128));
    let tasks: Vec<_> = targets
        .into_iter()
        .map(|(ip, subnet)| {
            let gate = gate.clone();
            tokio::spawn(async move {
                let _permit = gate.acquire_owned().await.ok()?;
                let banner = probe_ssh(&ip.to_string(), 22).await?;
                let name = reverse_name(&ip.to_string()).await;
                Some((ip.to_string(), subnet, name, banner))
            })
        })
        .collect();
    let mut found: Vec<(String, String, Option<String>, String)> = Vec::new();
    for t in tasks {
        if let Ok(Some(f)) = t.await {
            found.push(f);
        }
    }
    found.sort_by_key(|f| f.0.parse::<Ipv4Addr>().ok());

    let (candidates, already, no_ssh) = build_candidates(&ts_with, &found, &known, &known_names, &own);
    d.candidates = candidates;
    d.already_added = already;
    d.tailscale_without_ssh = no_ssh;
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    const TS: &str = r#"{"Self":{"HostName":"laptop","DNSName":"laptop.tail1234.ts.net.","TailscaleIPs":["100.64.0.10"],"OS":"linux","Online":true},
      "Peer":{"nodekey:a":{"HostName":"builder","DNSName":"builder.tail1234.ts.net.","TailscaleIPs":["100.64.0.20","fd7a::1"],"OS":"linux","Online":true},
              "nodekey:b":{"HostName":"My Phone","DNSName":"my-phone.tail1234.ts.net.","TailscaleIPs":["100.64.0.9"],"OS":"android","Online":false},
              "nodekey:c":{"HostName":"nas1","DNSName":"nas1.tail1234.ts.net.","TailscaleIPs":["100.64.0.21"],"OS":"linux","Online":true}}}"#;

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn tailscale_peers_are_parsed_and_this_machine_is_skipped() {
        let p = parse_tailscale(TS);
        assert_eq!(p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["My Phone", "builder", "nas1"]);
        let t = p.iter().find(|x| x.name == "builder").unwrap();
        assert_eq!((t.dns.as_str(), t.ips.len(), t.online), ("builder.tail1234.ts.net", 2, true));
        assert!(parse_tailscale("not json").is_empty() && parse_tailscale("{}").is_empty());
    }

    #[test]
    fn only_private_addresses_are_ever_scanned() {
        assert!(
            private_v4("10.1.2.3".parse().unwrap())
                && private_v4("172.16.0.1".parse().unwrap())
                && private_v4("172.31.9.9".parse().unwrap())
                && private_v4("192.168.1.5".parse().unwrap())
        );
        for public in ["8.8.8.8", "172.32.0.1", "172.15.0.1", "100.64.0.1", "192.169.0.1", "1.1.1.1"] {
            assert!(!private_v4(public.parse().unwrap()), "{public}");
            assert!(subnet_hosts(public.parse().unwrap(), 24).is_empty(), "{public} must not be scanned");
        }
    }

    #[test]
    fn a_subnet_yields_its_other_hosts_and_a_big_network_is_limited_to_the_local_24() {
        let own: Ipv4Addr = "192.168.1.10".parse().unwrap();
        let h = subnet_hosts(own, 24);
        assert_eq!(h.len(), 253);
        assert!(!h.contains(&own) && !h.contains(&"192.168.1.0".parse().unwrap()) && !h.contains(&"192.168.1.255".parse().unwrap()));
        assert_eq!(subnet_hosts(own, 16).len(), 253, "a /16 is cut down to the /24 the machine is on");
        assert_eq!(subnet_hosts("10.0.0.5".parse().unwrap(), 30).len(), 1);
        assert!(subnet_hosts(own, 0).is_empty() && subnet_hosts(own, 31).is_empty());
    }

    #[test]
    fn names_are_made_valid_and_os_is_read_from_the_banner() {
        assert_eq!(sanitize_name("My-Laptop.local", "x"), "my-laptop");
        assert_eq!(sanitize_name("My Phone", "x"), "my-phone");
        assert_eq!(sanitize_name("---", "fallback"), "fallback");
        assert_eq!(sanitize_name(&"a".repeat(50), "x").len(), 32);
        assert_eq!(os_hint("SSH-2.0-OpenSSH_10.2p1 Ubuntu-2ubuntu3.8"), "Ubuntu");
        assert_eq!(os_hint("SSH-2.0-OpenSSH_for_Windows_9.5"), "Windows");
        assert_eq!(os_hint("SSH-2.0-dropbear"), "");
    }

    #[test]
    fn interfaces_are_read_from_ip_json_skipping_container_and_vm_bridges() {
        let j = r#"[{"ifname":"enp1s0","addr_info":[{"local":"192.168.1.20","prefixlen":24}]},{"ifname":"docker0","addr_info":[{"local":"172.17.0.1","prefixlen":16}]},{"ifname":"virbr0","addr_info":[{"local":"192.168.122.1","prefixlen":24}]},{"ifname":"br-abc","addr_info":[{"local":"172.20.0.1","prefixlen":16}]},{"ifname":"wlan0","addr_info":[{"local":"10.0.0.7","prefixlen":22}]}]"#;
        let l = parse_ip_json(j);
        assert_eq!(l.iter().map(|x| (x.iface.as_str(), x.prefix)).collect::<Vec<_>>(), vec![("enp1s0", 24), ("wlan0", 22)]);
    }

    #[test]
    fn candidates_merge_sources_and_hide_what_is_already_added_or_is_this_machine() {
        let ts: Vec<(TsPeer, Option<String>)> = parse_tailscale(TS)
            .into_iter()
            .map(|p| {
                let b = (p.name == "nas1" || p.name == "builder").then(|| "SSH-2.0-OpenSSH_9.6 Ubuntu".to_string());
                (p, b)
            })
            .collect();
        let found = vec![
            (
                "192.168.1.50".to_string(),
                "192.168.1.0/24".to_string(),
                Some("nas1.lan".to_string()),
                "SSH-2.0-OpenSSH_9.6 Ubuntu".to_string(),
            ),
            ("192.168.1.77".to_string(), "192.168.1.0/24".to_string(), None, "SSH-2.0-dropbear".to_string()),
            ("192.168.1.20".to_string(), "192.168.1.0/24".to_string(), Some("builder".to_string()), "SSH-2.0-OpenSSH".to_string()),
            ("192.168.1.10".to_string(), "192.168.1.0/24".to_string(), None, "SSH-2.0-OpenSSH".to_string()),
        ];
        let known = set(&["192.168.1.20", "100.64.0.20"]);
        let own = set(&["192.168.1.10"]);
        let (c, already, no_ssh) = build_candidates(&ts, &found, &known, &HashSet::new(), &own);
        let names: Vec<&str> = c.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, vec!["nas1", "server-77"], "the offline phone, the known builder, and this machine are all excluded: {names:?}");
        let nas = &c[0];
        assert_eq!(
            nas.addresses.iter().map(|a| (a.addr.as_str(), a.label.as_str())).collect::<Vec<_>>(),
            vec![("192.168.1.50", "lan"), ("nas1.tail1234.ts.net", "tailscale name"), ("100.64.0.21", "tailscale")],
            "the LAN and Tailscale addresses of one server are combined"
        );
        assert_eq!((nas.os_hint.as_str(), nas.sources.len()), ("Ubuntu", 2));
        assert_eq!(no_ssh, 0, "the offline phone is not counted");
        assert!(already.iter().any(|n| n == "builder"));
        assert!(c.iter().all(|x| x.addresses.len() <= 8));
    }

    /// Manual check on the real network (read-only): `cargo test --lib -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn discovers_on_the_real_network() {
        let known: HashSet<String> =
            crate::inventory::load().hosts.into_iter().flat_map(|h| h.addresses.into_iter().map(|a| a.addr)).collect();
        let started = std::time::Instant::now();
        let names: HashSet<String> = crate::inventory::load().hosts.into_iter().map(|h| h.id).collect();
        let d = discover(known, names).await;
        println!(
            "took {:?}; subnets {:?}; scanned {}; tailscale: {} ({} without ssh); already added: {:?}",
            started.elapsed(),
            d.subnets,
            d.scanned,
            d.tailscale,
            d.tailscale_without_ssh,
            d.already_added
        );
        for c in &d.candidates {
            println!(
                "  {:<18} os={:<10} sources={:?} addrs={:?} banner={}",
                c.name,
                c.os_hint,
                c.sources,
                c.addresses.iter().map(|a| a.addr.as_str()).collect::<Vec<_>>(),
                c.banner
            );
        }
    }

    #[test]
    fn tailscale_devices_without_an_ssh_server_are_left_out_and_known_names_are_not_offered_again() {
        let mut ts = parse_tailscale(TS);
        ts.iter_mut().for_each(|p| p.online = true);
        let with: Vec<(TsPeer, Option<String>)> = ts
            .into_iter()
            .map(|p| {
                let b = (p.name == "nas1" || p.name == "builder").then(|| "SSH-2.0-OpenSSH_9.6 Ubuntu".to_string());
                (p, b)
            })
            .collect();
        let (c, already, no_ssh) = build_candidates(&with, &[], &set(&[]), &set(&["nas1"]), &set(&[]));
        assert_eq!(
            c.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            vec!["builder"],
            "no phone, and nas1 is already added under that name"
        );
        assert_eq!(no_ssh, 1, "the phone answered nothing on port 22");
        assert!(already.contains(&"nas1".to_string()));
    }

    #[tokio::test]
    async fn the_banner_probe_recognises_ssh_and_ignores_everything_else() {
        let ssh = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ssh_port = ssh.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = ssh.accept().await {
                let _ = s.write_all(b"SSH-2.0-OpenSSH_9.6 Ubuntu-3\r\n").await;
            }
        });
        assert_eq!(probe_ssh("127.0.0.1", ssh_port).await.as_deref(), Some("SSH-2.0-OpenSSH_9.6 Ubuntu-3"));

        let web = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web_port = web.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = web.accept().await {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
            }
        });
        assert_eq!(probe_ssh("127.0.0.1", web_port).await, None, "a web server is not an SSH server");

        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_port = closed.local_addr().unwrap().port();
        drop(closed);
        assert_eq!(probe_ssh("127.0.0.1", closed_port).await, None);
    }
}

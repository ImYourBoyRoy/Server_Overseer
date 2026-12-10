//! Network tests (requirement N1 to N3): which servers and ports this device can reach and how fast, which servers
//! can reach each other, and, where `iperf3` is already installed, how fast two servers talk. Read-only by
//! construction: the connect tests send nothing, the throughput test moves zeros that are never stored, the one
//! test that opens a listener (`iperf3`) is a one-shot, opt-in and never touches a firewall. Targets are always
//! addresses from the app's own host list, only one test runs at a time, and every test is bounded in size and
//! time. See `docs/NET_TESTS.md`.

mod iperf;
mod matrix;
mod speed;
mod store;
mod tcp;

pub use iperf::{IperfReport, IperfRequest};
pub use matrix::{MatrixReport, MatrixRequest};
pub use store::Record;
pub use tcp::PortState;

use crate::inventory::{self, Host};
use crate::probe::test_addresses;
use crate::ssh::{self, Failure, SshError};
use serde::Serialize;
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The most ports tested on one host, SSH first.
pub const MAX_PORTS_PER_HOST: usize = 24;
/// The most servers one matrix run covers.
pub const MAX_MATRIX_HOSTS: usize = 8;
/// The most addresses of one server used by the matrix.
const MATRIX_ADDRESSES: usize = 3;
/// Few samples, spaced out: see `tcp::series` for why a burst of connects to an SSH port is harmful.
const LATENCY_SAMPLES: u32 = 4;
const LATENCY_GAP: Duration = Duration::from_millis(1100);

/// One test at a time: a speed test competing with another one would measure the other test.
static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn running() -> Result<tokio::sync::MutexGuard<'static, ()>, String> {
    RUNNING.try_lock().map_err(|_| "Another network test is running. Wait for it to finish.".to_string())
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---- reading a failure for a person ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortHint {
    Dropped,
    Refused,
    Unreachable,
}

pub fn hint_for_failure(kind: PortHint, port: u16) -> String {
    match kind {
        PortHint::Dropped => format!(
            "Nothing came back, not even a refusal. That is what a firewall discarding the traffic looks like. Port {port} may need to be allowed from this source; Overseer never changes a firewall."
        ),
        PortHint::Refused => {
            format!("The host answered and refused: nothing is listening on port {port} at this address, or a firewall rule rejects it.")
        }
        PortHint::Unreachable => "There is no route to this address from here.".to_string(),
    }
}

/// The sentence shown next to a failed port. `answers_elsewhere` names another address of the same host that
/// accepted the same port, which tells the person the host is up and the difference is the path.
pub fn port_hint(state: PortState, port: u16, answers_elsewhere: Option<&str>) -> Option<String> {
    let base = match state {
        PortState::Open => return None,
        PortState::Dropped => hint_for_failure(PortHint::Dropped, port),
        PortState::Refused => hint_for_failure(PortHint::Refused, port),
        PortState::Unreachable => hint_for_failure(PortHint::Unreachable, port),
    };
    Some(match answers_elsewhere {
        Some(other) => format!("{base} The same port answers on {other}, so the host is up and the difference is this path."),
        None => base,
    })
}

/// SSH first, then the rest ascending, no duplicates, no zero, at most `MAX_PORTS_PER_HOST`.
pub fn clean_ports(ports: &[u16], ssh_port: u16) -> Vec<u16> {
    let mut rest: Vec<u16> = ports.iter().copied().filter(|p| *p != 0 && *p != ssh_port).collect();
    rest.sort_unstable();
    rest.dedup();
    let mut out = vec![ssh_port];
    out.extend(rest);
    out.truncate(MAX_PORTS_PER_HOST);
    out
}

// ---- Tailscale: direct or relayed? ----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TailscalePath {
    /// `direct`, `relay`, `idle` (no path in use right now) or `offline`.
    pub kind: String,
    pub detail: String,
}

fn is_tailscale_ip(addr: &str) -> bool {
    match addr.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => v4.octets()[0] == 100 && (64..=127).contains(&v4.octets()[1]),
        Ok(std::net::IpAddr::V6(v6)) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
        Err(_) => false,
    }
}

/// From `tailscale status --json` on this device: is the peer with this address reached directly or by relay.
pub fn tailscale_path(status_json: &str, addr: &str) -> Option<TailscalePath> {
    if !is_tailscale_ip(addr) {
        return None;
    }
    let v: Value = serde_json::from_str(status_json).ok()?;
    let peer = v
        .get("Peer")?
        .as_object()?
        .values()
        .find(|p| p.get("TailscaleIPs").and_then(Value::as_array).is_some_and(|ips| ips.iter().any(|i| i.as_str() == Some(addr))))?;
    let text = |k: &str| peer.get(k).and_then(Value::as_str).unwrap_or("");
    let path = if peer.get("Online").and_then(Value::as_bool) == Some(false) {
        TailscalePath { kind: "offline".into(), detail: "Tailscale reports this device offline.".into() }
    } else if !text("CurAddr").is_empty() {
        TailscalePath { kind: "direct".into(), detail: "Connected directly (not through a relay).".into() }
    } else if !text("Relay").is_empty() {
        TailscalePath {
            kind: "relay".into(),
            detail: format!("Going through the {} relay, which is slower than a direct path.", text("Relay")),
        }
    } else {
        TailscalePath { kind: "idle".into(), detail: "No path is in use right now; it is set up when traffic starts.".into() }
    };
    Some(path)
}

async fn local_tailscale_status() -> Option<String> {
    let mut cmd = tokio::process::Command::new("tailscale");
    cmd.args(["status", "--json"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(4), cmd.output()).await.ok()?.ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---- finding hosts and running a script on one -----------------------------------------------------------------

fn find_host(id: &str) -> Result<Host, String> {
    inventory::load().hosts.into_iter().find(|h| h.id == id && !h.local).ok_or_else(|| format!("unknown server {id:?}"))
}

/// The host's enabled addresses that are safe to hand to a test.
fn usable_addresses(host: &Host) -> Vec<&inventory::Address> {
    host.addresses.iter().filter(|a| a.enabled && matrix::valid_address(&a.addr)).collect()
}

/// Run a fixed script on a host over the first reachable address and key that sign in. Returns the address used.
async fn run_script(host: &Host, script: &str, limit: Duration) -> Result<(String, String), SshError> {
    if host.keys.is_empty() {
        return Err(SshError::new(Failure::AuthFailed, "no SSH key was found for this host"));
    }
    let tests = test_addresses(host).await;
    let mut last = SshError::new(Failure::Unreachable, "no address answered on the SSH port");
    for test in tests.iter().filter(|t| t.reachable && t.enabled) {
        for key in &host.keys {
            match ssh::run_remote(&host.user, &test.addr, host.port, key, script, limit).await {
                Ok(out) => return Ok((test.addr.clone(), out)),
                Err(e) => {
                    let next_key = e.kind == Failure::AuthFailed;
                    last = e;
                    if !next_key {
                        break;
                    }
                }
            }
        }
    }
    Err(last)
}

// ---- N1: this device to one server ----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct PortResult {
    pub port: u16,
    pub state: PortState,
    pub ms: Option<f64>,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AddressResult {
    pub addr: String,
    pub label: String,
    pub latency: tcp::Latency,
    pub ports: Vec<PortResult>,
    pub path: Option<TailscalePath>,
    pub throughput: Option<speed::Throughput>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppReport {
    pub host: String,
    pub ssh_port: u16,
    pub ran_at: u64,
    pub addresses: Vec<AddressResult>,
}

/// Fill in each failed port's hint, noting another address of the same host that accepted that port.
fn add_hints(addresses: &mut [AddressResult]) {
    let open: Vec<(String, u16)> =
        addresses.iter().flat_map(|a| a.ports.iter().filter(|p| p.state == PortState::Open).map(|p| (a.addr.clone(), p.port))).collect();
    for a in addresses.iter_mut() {
        for p in a.ports.iter_mut() {
            let other = open.iter().find(|(addr, port)| *port == p.port && *addr != a.addr).map(|(addr, _)| addr.as_str());
            p.hint = port_hint(p.state, p.port, other);
        }
    }
}

/// Fill in each failed cell's hint, noting another address of the same target that accepted that port.
fn add_cell_hints(cells: &mut [matrix::Cell]) {
    let open: Vec<(String, String, u16)> =
        cells.iter().filter(|c| c.state == PortState::Open).map(|c| (c.target.clone(), c.addr.clone(), c.port)).collect();
    for c in cells.iter_mut() {
        let other = open.iter().find(|(t, a, p)| *t == c.target && *p == c.port && *a != c.addr).map(|(_, a, _)| a.as_str());
        c.hint = port_hint(c.state, c.port, other);
    }
}

pub async fn app_test(id: &str, extra_ports: &[u16], with_speed: bool) -> Result<AppReport, String> {
    let _guard = running()?;
    let host = find_host(id)?;
    let ports = clean_ports(extra_ports, host.port);
    let addrs = usable_addresses(&host);
    if addrs.is_empty() {
        return Err("This server has no enabled address to test.".into());
    }
    let tailscale = if addrs.iter().any(|a| is_tailscale_ip(&a.addr)) { local_tailscale_status().await } else { None };
    // One address after another: all of a server's addresses may arrive at its sshd from the same source address,
    // so the SSH-port connects must stay spaced out across addresses too.
    let mut addresses = Vec::new();
    for (n, a) in addrs.iter().enumerate() {
        if n > 0 {
            tokio::time::sleep(LATENCY_GAP).await;
        }
        let series = tcp::series(&a.addr, host.port, LATENCY_SAMPLES, LATENCY_GAP).await;
        // The SSH port is not connected to again: its state is the series' state.
        let mut results = vec![PortResult {
            port: host.port,
            state: series.state,
            ms: series.latency.min_ms.filter(|_| series.state == PortState::Open),
            hint: None,
        }];
        let others: Vec<_> = ports
            .iter()
            .filter(|p| **p != host.port)
            .map(|p| {
                let (addr, p) = (a.addr.clone(), *p);
                tokio::spawn(async move { (p, tcp::connect_state(&addr, p, Duration::from_secs(3)).await) })
            })
            .collect();
        for c in others {
            if let Ok((port, (state, ms))) = c.await {
                results.push(PortResult { port, state, ms, hint: None });
            }
        }
        let path = tailscale.as_deref().and_then(|t| tailscale_path(t, &a.addr));
        addresses.push(AddressResult {
            addr: a.addr.clone(),
            label: a.label.clone(),
            latency: series.latency,
            ports: results,
            path,
            throughput: None,
        });
    }
    add_hints(&mut addresses);
    if with_speed {
        // One at a time, after the connect tests, so the tests do not disturb each other.
        for a in addresses.iter_mut() {
            let ssh_open = a.ports.iter().any(|p| p.port == host.port && p.state == PortState::Open);
            if ssh_open {
                a.throughput = Some(speed::measure(&host, &a.addr).await);
            }
        }
    }
    let report = AppReport { host: host.id.clone(), ssh_port: host.port, ran_at: now_secs(), addresses };
    store::keep("app", &host.id, report.ran_at, &report);
    Ok(report)
}

// ---- N2: server to server ----------------------------------------------------------------------------------------

pub async fn matrix(req: MatrixRequest) -> Result<MatrixReport, String> {
    let _guard = running()?;
    if req.hosts.len() < 2 {
        return Err("Choose at least two servers.".into());
    }
    if req.hosts.len() > MAX_MATRIX_HOSTS {
        return Err(format!("At most {MAX_MATRIX_HOSTS} servers at a time."));
    }
    let mut chosen: Vec<(Host, Vec<u16>)> = Vec::new();
    for h in &req.hosts {
        if chosen.iter().any(|(c, _)| c.id == h.id) {
            return Err(format!("{} is listed twice.", h.id));
        }
        let host = find_host(&h.id)?;
        let ports = clean_ports(&h.ports, host.port);
        chosen.push((host, ports));
    }
    let mut tasks = Vec::new();
    for (source, _) in &chosen {
        let mut asked = Vec::new();
        for (target, ports) in chosen.iter().filter(|(t, _)| t.id != source.id) {
            for addr in usable_addresses(target).into_iter().take(MATRIX_ADDRESSES) {
                for port in ports {
                    asked.push(matrix::Target { id: target.id.clone(), addr: addr.addr.clone(), port: *port });
                }
            }
        }
        asked.truncate(matrix::MAX_TARGETS_PER_SOURCE);
        let source = source.clone();
        tasks.push(tokio::spawn(async move {
            let mut row = matrix::Row { source: source.id.clone(), via: None, error: None, cells: Vec::new() };
            let Some(script) = matrix::build_script(&asked) else {
                row.error = Some("Nothing to test from this server.".into());
                return row;
            };
            match run_script(&source, &script, Duration::from_secs(60)).await {
                Err(e) => row.error = Some(e.message),
                Ok((via, out)) => {
                    row.via = Some(via);
                    match matrix::parse(&out, &asked) {
                        Ok(mut cells) => {
                            add_cell_hints(&mut cells);
                            row.cells = cells;
                        }
                        Err(e) => row.error = Some(e),
                    }
                }
            }
            row
        }));
    }
    let mut rows = Vec::new();
    for t in tasks {
        if let Ok(r) = t.await {
            rows.push(r);
        }
    }
    let report = MatrixReport { rows, ran_at: now_secs() };
    store::keep("matrix", "fleet", report.ran_at, &report);
    Ok(report)
}

// ---- N3: server to server, with iperf3 -------------------------------------------------------------------------

pub async fn iperf(req: IperfRequest) -> Result<IperfReport, String> {
    let ip = iperf::validate(&req)?;
    let _guard = running()?;
    let from = find_host(&req.from)?;
    let to = find_host(&req.to)?;
    if !usable_addresses(&to).iter().any(|a| a.addr == req.addr) {
        return Err(format!("{} is not an enabled address of {}.", req.addr, to.id));
    }
    let report = |state, message: String, hint| IperfReport {
        from: from.id.clone(),
        to: to.id.clone(),
        addr: req.addr.clone(),
        port: req.port,
        seconds: req.seconds,
        state,
        sent_mbps: None,
        received_mbps: None,
        retransmits: None,
        message,
        hint,
        ran_at: now_secs(),
    };
    // Is iperf3 on both? It is never installed here.
    let (a, b) = tokio::join!(
        run_script(&from, iperf::CHECK_SCRIPT, Duration::from_secs(20)),
        run_script(&to, iperf::CHECK_SCRIPT, Duration::from_secs(20))
    );
    for (host, found) in [(&from, a), (&to, b)] {
        match found {
            Err(e) => return Ok(report(iperf::IperfState::Failed, format!("Could not reach {}: {}", host.id, e.message), None)),
            Ok((_, out)) if iperf::parse_check(&out).is_none() => {
                let r = report(
                    iperf::IperfState::Unavailable,
                    format!(
                        "iperf3 is not installed on {}. Overseer does not install it; install it yourself if you want this test.",
                        host.id
                    ),
                    None,
                );
                store::keep("iperf", &format!("{}>{}", from.id, to.id), r.ran_at, &r);
                return Ok(r);
            }
            Ok(_) => {}
        }
    }
    // The one-shot listener on the receiver, then the client on the sender.
    let server = {
        let (to, script) = (to.clone(), iperf::server_script(ip, req.port));
        tokio::spawn(async move { run_script(&to, &script, Duration::from_secs(u64::from(iperf::SERVER_LIFETIME_SECONDS) + 10)).await })
    };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let client =
        run_script(&from, &iperf::client_script(ip, req.port, req.seconds), Duration::from_secs(u64::from(req.seconds) + 20)).await;
    // The listener ends by itself after one test (or within its lifetime limit); do not wait for it on a failure.
    let outcome = match client {
        Err(e) => report(iperf::IperfState::Failed, format!("Could not run the test from {}: {}", from.id, e.message), None),
        Ok((_, out)) => match iperf::parse_client(&out) {
            Ok(c) => {
                let mut r = report(iperf::IperfState::Done, "Done.".into(), None);
                r.sent_mbps = c.sent_mbps;
                r.received_mbps = c.received_mbps;
                r.retransmits = c.retransmits;
                let _ = tokio::time::timeout(Duration::from_secs(5), server).await;
                r
            }
            Err(message) => {
                server.abort();
                let hint = iperf::hint(&message, req.port);
                report(iperf::IperfState::Failed, message, hint)
            }
        },
    };
    store::keep("iperf", &format!("{}>{}", from.id, to.id), outcome.ran_at, &outcome);
    Ok(outcome)
}

pub fn history() -> Result<Vec<Record>, String> {
    store::load()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_port_is_explained_and_names_the_address_that_works() {
        let dropped = port_hint(PortState::Dropped, 22, Some("100.64.0.9")).unwrap();
        assert!(
            dropped.contains("firewall") && dropped.contains("100.64.0.9") && dropped.contains("never changes a firewall"),
            "{dropped}"
        );
        assert!(port_hint(PortState::Refused, 445, None).unwrap().contains("refused"));
        assert!(port_hint(PortState::Unreachable, 1, None).unwrap().contains("no route"));
        assert!(port_hint(PortState::Open, 22, None).is_none());
    }

    #[test]
    fn hints_compare_addresses_of_the_same_host() {
        let mk = |addr: &str, state| AddressResult {
            addr: addr.into(),
            label: String::new(),
            latency: tcp::summarize(&[]),
            ports: vec![PortResult { port: 22, state, ms: None, hint: None }],
            path: None,
            throughput: None,
        };
        let mut a = vec![mk("192.0.2.10", PortState::Dropped), mk("100.64.0.9", PortState::Open)];
        add_hints(&mut a);
        assert!(a[0].ports[0].hint.as_deref().unwrap().contains("100.64.0.9"));
        assert!(a[1].ports[0].hint.is_none());
    }

    #[test]
    fn matrix_cells_get_the_same_hints() {
        let cell = |addr: &str, state| matrix::Cell { target: "fs".into(), addr: addr.into(), port: 22, state, ms: None, hint: None };
        let mut cells =
            vec![cell("192.0.2.10", PortState::Dropped), cell("100.64.0.9", PortState::Open), cell("192.0.2.11", PortState::Refused)];
        add_cell_hints(&mut cells);
        assert!(cells[0].hint.as_deref().unwrap().contains("100.64.0.9"));
        assert!(cells[1].hint.is_none());
        assert!(cells[2].hint.as_deref().unwrap().contains("refused"));
    }

    #[test]
    fn ports_are_cleaned_with_ssh_first() {
        assert_eq!(clean_ports(&[445, 22, 0, 80, 445, 9105], 22), vec![22, 80, 445, 9105]);
        assert_eq!(clean_ports(&[80], 2222), vec![2222, 80]);
        let many: Vec<u16> = (1..=200).collect();
        assert_eq!(clean_ports(&many, 22).len(), MAX_PORTS_PER_HOST);
    }

    #[test]
    fn tailscale_peers_are_read_as_direct_relayed_idle_or_offline() {
        let json = r#"{"Self":{"TailscaleIPs":["100.64.0.1"]},"Peer":{
          "a":{"TailscaleIPs":["100.64.0.2","fd7a:115c:a1e0::2"],"CurAddr":"192.0.2.20:41641","Relay":"nyc","Online":true},
          "b":{"TailscaleIPs":["100.64.0.3"],"CurAddr":"","Relay":"sea","Online":true},
          "c":{"TailscaleIPs":["100.64.0.4"],"CurAddr":"","Relay":"","Online":true},
          "d":{"TailscaleIPs":["100.64.0.5"],"CurAddr":"","Relay":"","Online":false}}}"#;
        let kind = |addr: &str| tailscale_path(json, addr).map(|p| p.kind);
        assert_eq!(kind("100.64.0.2").as_deref(), Some("direct"));
        assert_eq!(kind("100.64.0.3").as_deref(), Some("relay"));
        assert!(tailscale_path(json, "100.64.0.3").unwrap().detail.contains("sea"));
        assert_eq!(kind("100.64.0.4").as_deref(), Some("idle"));
        assert_eq!(kind("100.64.0.5").as_deref(), Some("offline"));
        assert_eq!(kind("100.64.0.99"), None);
        assert_eq!(kind("192.0.2.20"), None, "only tailscale addresses are looked up");
        assert!(tailscale_path("not json", "100.64.0.2").is_none());
    }

    #[test]
    fn the_tailscale_range_is_100_64_to_100_127() {
        assert!(is_tailscale_ip("100.64.0.1") && is_tailscale_ip("100.127.255.254") && is_tailscale_ip("fd7a:115c:a1e0::1"));
        assert!(
            !is_tailscale_ip("100.63.0.1")
                && !is_tailscale_ip("100.128.0.1")
                && !is_tailscale_ip("192.0.2.1")
                && !is_tailscale_ip("host.ts.net")
        );
    }

    /// Manual check against real hosts (read-only; the speed part moves a few MB of zeros over SSH): name the hosts in
    /// `OVERSEER_TEST_HOSTS` (ids from your inventory, comma separated) and run
    /// `cargo test --lib -- --ignored --nocapture nettest::tests::real`.
    fn real_hosts() -> Vec<String> {
        std::env::var("OVERSEER_TEST_HOSTS")
            .expect("set OVERSEER_TEST_HOSTS to host ids")
            .split(',')
            .map(|s| s.trim().to_string())
            .collect()
    }

    #[tokio::test]
    #[ignore]
    async fn real_this_device_to_each_host() {
        let speed = std::env::var("OVERSEER_TEST_SPEED").is_ok();
        for id in real_hosts() {
            match app_test(&id, &[], speed).await {
                Err(e) => println!("{id}: {e}"),
                Ok(r) => {
                    for a in r.addresses {
                        println!(
                            "{id} {} ({}) latency {:?}/{:?}/{:?} lost {} path {:?}",
                            a.addr,
                            a.label,
                            a.latency.min_ms,
                            a.latency.avg_ms,
                            a.latency.max_ms,
                            a.latency.sent - a.latency.received,
                            a.path.map(|p| p.kind)
                        );
                        for p in a.ports {
                            println!("    port {:<6} {:?} {:?} {}", p.port, p.state, p.ms, p.hint.unwrap_or_default());
                        }
                        if let Some(t) = a.throughput {
                            println!(
                                "    speed down {:?} up {:?} cut {}/{} err {:?}",
                                t.down_mbps, t.up_mbps, t.down_cut, t.up_cut, t.error
                            );
                        }
                    }
                }
            }
        }
    }

    #[tokio::test]
    #[ignore]
    async fn real_server_to_server_grid() {
        let hosts = real_hosts().into_iter().map(|id| matrix::MatrixHost { id, ports: vec![445, 9105] }).collect();
        let r = matrix(MatrixRequest { hosts }).await.unwrap();
        for row in r.rows {
            println!("from {} via {:?} error {:?}", row.source, row.via, row.error);
            for c in row.cells {
                println!("    -> {} {}:{} {:?} {:?} {}", c.target, c.addr, c.port, c.state, c.ms, c.hint.unwrap_or_default());
            }
        }
    }

    /// Manual check of the iperf3 test (opens a one-shot listener on the receiver): `OVERSEER_TEST_IPERF=from,to,ip,port`.
    #[tokio::test]
    #[ignore]
    async fn real_iperf_between_two_servers() {
        let spec = std::env::var("OVERSEER_TEST_IPERF").expect("set OVERSEER_TEST_IPERF to from,to,ip,port");
        let f: Vec<&str> = spec.split(',').collect();
        let r = iperf(IperfRequest { from: f[0].into(), to: f[1].into(), addr: f[2].into(), port: f[3].parse().unwrap(), seconds: 5 })
            .await
            .unwrap();
        println!(
            "{:?} sent {:?} received {:?} retrans {:?}\n  {}\n  {}",
            r.state,
            r.sent_mbps,
            r.received_mbps,
            r.retransmits,
            r.message,
            r.hint.unwrap_or_default()
        );
    }
}

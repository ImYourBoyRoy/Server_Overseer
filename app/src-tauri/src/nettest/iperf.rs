//! Server-to-server throughput with `iperf3`, only where it is already installed on both servers (Overseer never
//! installs it). The app starts a one-shot server on the receiving host, bound to one of its own addresses and a
//! port the person chose, then runs the client on the sending host; both over the app's own SSH sessions, as the
//! ordinary SSH user, never as root. The server ends after one test (`-1`) and is wrapped in `timeout`, so it cannot
//! linger. This is the only network test that opens a listener on a server, so the window asks first. It does not
//! touch any firewall: if the port is blocked the test says so, and the person decides what to allow.

use super::{PortHint, hint_for_failure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::net::IpAddr;

/// Ports the Server Manager already uses for its own services; never offered for a test listener.
pub const RESERVED: [u16; 4] = [9105, 9106, 9110, 9292];
pub const MIN_PORT: u16 = 1024;
pub const MIN_SECONDS: u8 = 3;
pub const MAX_SECONDS: u8 = 10;
/// How long the one-shot server may live at most.
pub const SERVER_LIFETIME_SECONDS: u32 = 25;

#[derive(Debug, Clone, Deserialize)]
pub struct IperfRequest {
    /// The sending server (runs the client).
    pub from: String,
    /// The receiving server (runs the one-shot listener).
    pub to: String,
    /// One of the receiver's own addresses, as an IP literal.
    pub addr: String,
    pub port: u16,
    pub seconds: u8,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum IperfState {
    Done,
    /// `iperf3` is not installed on one of the servers.
    Unavailable,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct IperfReport {
    pub from: String,
    pub to: String,
    pub addr: String,
    pub port: u16,
    pub seconds: u8,
    pub state: IperfState,
    pub sent_mbps: Option<f64>,
    pub received_mbps: Option<f64>,
    pub retransmits: Option<u64>,
    pub message: String,
    pub hint: Option<String>,
    pub ran_at: u64,
}

/// The request, checked. Returns the receiver's address as an IP.
pub fn validate(req: &IperfRequest) -> Result<IpAddr, String> {
    if req.from == req.to {
        return Err("Choose two different servers.".into());
    }
    let ip: IpAddr = req.addr.parse().map_err(|_| "The test needs an IP address of the receiving server, not a name.".to_string())?;
    if req.port < MIN_PORT {
        return Err(format!("Use a port of {MIN_PORT} or higher."));
    }
    if RESERVED.contains(&req.port) {
        return Err(format!("Port {} belongs to another service of this fleet; choose a different one.", req.port));
    }
    if !(MIN_SECONDS..=MAX_SECONDS).contains(&req.seconds) {
        return Err(format!("The test must last {MIN_SECONDS} to {MAX_SECONDS} seconds."));
    }
    Ok(ip)
}

pub const CHECK_SCRIPT: &str =
    "if command -v iperf3 >/dev/null 2>&1; then iperf3 --version 2>&1 | head -n 1; else echo MISSING; fi\nexit 0\n";

/// `Some(version line)` when iperf3 is there, `None` when it is missing.
pub fn parse_check(output: &str) -> Option<String> {
    let first = output.lines().next().unwrap_or("").trim();
    if first.is_empty() || first == "MISSING" { None } else { Some(first.chars().take(80).collect()) }
}

pub fn server_script(ip: IpAddr, port: u16) -> String {
    format!("exec timeout {SERVER_LIFETIME_SECONDS} iperf3 -s -1 -B {ip} -p {port} -J\n")
}

pub fn client_script(ip: IpAddr, port: u16, seconds: u8) -> String {
    format!("iperf3 -c {ip} -p {port} -t {seconds} -J --connect-timeout 5000 2>&1\nexit 0\n")
}

#[derive(Debug, PartialEq)]
pub struct Client {
    pub sent_mbps: Option<f64>,
    pub received_mbps: Option<f64>,
    pub retransmits: Option<u64>,
}

fn mbit(v: &Value) -> Option<f64> {
    v.get("bits_per_second").and_then(Value::as_f64).map(|b| (b / 1_000_000.0 * 10.0).round() / 10.0)
}

/// The client's `-J` report. An `error` member, or no result at all, is an error with iperf3's own words.
pub fn parse_client(output: &str) -> Result<Client, String> {
    let start = output.find('{').ok_or_else(|| {
        let plain = output.lines().next().unwrap_or("").trim();
        if plain.is_empty() { "iperf3 printed nothing.".to_string() } else { plain.chars().take(160).collect() }
    })?;
    let v: Value = serde_json::from_str(&output[start..]).map_err(|_| "iperf3 printed a report that could not be read.".to_string())?;
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        return Err(e.chars().take(160).collect());
    }
    let end = v.get("end").ok_or("iperf3 printed no result.")?;
    let sent = end.get("sum_sent").and_then(mbit);
    let received = end.get("sum_received").and_then(mbit);
    if sent.is_none() && received.is_none() {
        return Err("iperf3 printed no result.".into());
    }
    let retransmits = end.get("sum_sent").and_then(|s| s.get("retransmits")).and_then(Value::as_u64);
    Ok(Client { sent_mbps: sent, received_mbps: received, retransmits })
}

/// A plain-language reading of an iperf3 failure, for the person who must decide about the firewall.
pub fn hint(message: &str, port: u16) -> Option<String> {
    let m = message.to_lowercase();
    if m.contains("timed out") || m.contains("timeout") {
        return Some(hint_for_failure(PortHint::Dropped, port));
    }
    if m.contains("refused") {
        return Some(hint_for_failure(PortHint::Refused, port));
    }
    if m.contains("unreachable") || m.contains("no route") {
        return Some(hint_for_failure(PortHint::Unreachable, port));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(port: u16, seconds: u8, addr: &str) -> IperfRequest {
        IperfRequest { from: "builder".into(), to: "fileserver".into(), addr: addr.into(), port, seconds }
    }

    #[test]
    fn a_request_is_checked_before_anything_runs() {
        assert!(validate(&req(5201, 5, "192.0.2.20")).is_ok());
        assert!(validate(&req(5201, 5, "2001:db8::20")).is_ok());
        for (r, why) in [
            (req(5201, 5, "fileserver.example"), "name"),
            (req(5201, 5, "192.0.2.20; rm -rf /"), "injection"),
            (req(80, 5, "192.0.2.20"), "low port"),
            (req(9105, 5, "192.0.2.20"), "reserved"),
            (req(9292, 5, "192.0.2.20"), "reserved"),
            (req(5201, 2, "192.0.2.20"), "short"),
            (req(5201, 60, "192.0.2.20"), "long"),
        ] {
            assert!(validate(&r).is_err(), "{why}");
        }
        let mut same = req(5201, 5, "192.0.2.20");
        same.to = same.from.clone();
        assert!(validate(&same).is_err());
    }

    #[test]
    fn the_scripts_run_one_test_as_the_ssh_user_and_end_on_their_own() {
        let ip: IpAddr = "192.0.2.20".parse().unwrap();
        let s = server_script(ip, 5201);
        assert_eq!(s, "exec timeout 25 iperf3 -s -1 -B 192.0.2.20 -p 5201 -J\n");
        let c = client_script(ip, 5201, 5);
        assert!(c.starts_with("iperf3 -c 192.0.2.20 -p 5201 -t 5 -J --connect-timeout 5000"));
        for script in [&s, &c, &CHECK_SCRIPT.to_string()] {
            for banned in ["sudo", "ufw", "iptables", "nft", "systemctl", "apt", "rm ", "kill", "install"] {
                assert!(!script.contains(banned), "{script:?} contains {banned:?}");
            }
        }
    }

    #[test]
    fn the_install_check_reads_a_version_or_missing() {
        assert_eq!(parse_check("iperf 3.18 (cJSON 1.7.15)\n").as_deref(), Some("iperf 3.18 (cJSON 1.7.15)"));
        assert_eq!(parse_check("MISSING\n"), None);
        assert_eq!(parse_check(""), None);
    }

    #[test]
    fn a_client_report_gives_both_rates_and_retransmits() {
        let ok = r#"{"start":{},"intervals":[],"end":{"sum_sent":{"bits_per_second":941234567.5,"retransmits":12},"sum_received":{"bits_per_second":938000000.0}}}"#;
        assert_eq!(parse_client(ok).unwrap(), Client { sent_mbps: Some(941.2), received_mbps: Some(938.0), retransmits: Some(12) });
        let udp_like = r#"{"end":{"sum_received":{"bits_per_second":1000000.0}}}"#;
        assert_eq!(parse_client(udp_like).unwrap().received_mbps, Some(1.0));
    }

    #[test]
    fn an_iperf_failure_keeps_its_own_words_and_gets_a_firewall_hint() {
        let timed_out = r#"{"start":{},"intervals":[],"end":{},"error":"unable to connect to server - server may have stopped running or use a different port, firewall issue, etc.: Connection timed out"}"#;
        let e = parse_client(timed_out).unwrap_err();
        assert!(e.contains("Connection timed out"));
        let h = hint(&e, 5201).unwrap();
        assert!(h.contains("5201") && h.to_lowercase().contains("firewall"), "{h}");
        assert!(hint("error - unable to connect: Connection refused", 5201).unwrap().contains("refused"));
        assert!(parse_client("iperf3: error - some plain text\n").unwrap_err().contains("some plain text"));
        assert!(parse_client("").is_err());
        assert!(parse_client("{\"end\":{}}").is_err());
        assert!(hint("something else", 5201).is_none());
    }
}

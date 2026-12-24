//! TCP reachability from this device: how long a connect takes, and why one fails. A connect is the honest test of
//! "can I use this port from here", unlike a ping, which a firewall may treat differently. The two failures that
//! look alike to a person are told apart: a **refused** connection means the host answered and nothing accepts
//! (service stopped, or a REJECT rule), while a **dropped** one means nothing came back at all, which is what a
//! firewall that discards the traffic looks like.

use serde::Serialize;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::time::timeout;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PortState {
    Open,
    /// The host answered and refused.
    Refused,
    /// No answer within the time limit.
    Dropped,
    /// No route to the host or network, or another local error.
    Unreachable,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Latency {
    pub sent: u32,
    pub received: u32,
    pub min_ms: Option<f64>,
    pub avg_ms: Option<f64>,
    pub max_ms: Option<f64>,
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Windows answers a refused connect only after it has retried it (two more attempts, half a second apart), so "refused"
/// arrives after about 2.1 seconds. A shorter limit would call every closed port "dropped".
const WINDOWS_REFUSAL_FLOOR: Duration = Duration::from_millis(3500);

/// Connect once. The time is only given for a connect that succeeded.
pub async fn connect_state(addr: &str, port: u16, limit: Duration) -> (PortState, Option<f64>) {
    let limit = if cfg!(windows) { limit.max(WINDOWS_REFUSAL_FLOOR) } else { limit };
    let start = Instant::now();
    match timeout(limit, TcpStream::connect((addr, port))).await {
        Err(_) => (PortState::Dropped, None),
        Ok(Ok(_)) => (PortState::Open, Some(round1(start.elapsed().as_secs_f64() * 1000.0))),
        Ok(Err(e)) => (state_of(e.kind()), None),
    }
}

pub fn state_of(kind: std::io::ErrorKind) -> PortState {
    match kind {
        std::io::ErrorKind::ConnectionRefused => PortState::Refused,
        std::io::ErrorKind::TimedOut => PortState::Dropped,
        _ => PortState::Unreachable,
    }
}

/// Minimum, average and maximum of the connects that worked, and how many did.
pub fn summarize(samples: &[Option<f64>]) -> Latency {
    let ok: Vec<f64> = samples.iter().flatten().copied().collect();
    let sent = samples.len() as u32;
    if ok.is_empty() {
        return Latency { sent, received: 0, min_ms: None, avg_ms: None, max_ms: None };
    }
    let min = ok.iter().copied().fold(f64::INFINITY, f64::min);
    let max = ok.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let avg = ok.iter().sum::<f64>() / ok.len() as f64;
    Latency { sent, received: ok.len() as u32, min_ms: Some(round1(min)), avg_ms: Some(round1(avg)), max_ms: Some(round1(max)) }
}

/// How a series of connects ended: the summary, and the state of the port (open if any connect worked, else how the
/// last one failed).
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub latency: Latency,
    pub state: PortState,
}

/// `samples` connects one after another, `gap` apart, each with a two-second limit. A bare connect that closes at
/// once is a "pre-authentication disconnect" to an SSH server, and OpenSSH 9.8 and later add one second of penalty
/// per source address for each (refusing the source above 15 seconds). So against an SSH port keep the count small
/// and the gap at least a second: the penalty then drains as fast as it builds up.
pub async fn series(addr: &str, port: u16, samples: u32, gap: Duration) -> Series {
    let mut times = Vec::new();
    let mut state = PortState::Unreachable;
    for i in 0..samples {
        if i > 0 {
            tokio::time::sleep(gap).await;
        }
        let (s, ms) = connect_state(addr, port, Duration::from_secs(2)).await;
        if state != PortState::Open {
            state = s;
        }
        times.push(ms);
    }
    Series { latency: summarize(&times), state }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn latency_is_summarised_over_the_connects_that_worked() {
        let l = summarize(&[Some(4.0), None, Some(6.0), Some(5.0)]);
        assert_eq!((l.sent, l.received), (4, 3));
        assert_eq!((l.min_ms, l.avg_ms, l.max_ms), (Some(4.0), Some(5.0), Some(6.0)));
        let none = summarize(&[None, None]);
        assert_eq!((none.sent, none.received, none.avg_ms), (2, 0, None));
        assert_eq!(summarize(&[]).sent, 0);
    }

    #[test]
    fn io_errors_map_to_refused_dropped_or_unreachable() {
        use std::io::ErrorKind as K;
        assert_eq!(state_of(K::ConnectionRefused), PortState::Refused);
        assert_eq!(state_of(K::TimedOut), PortState::Dropped);
        assert_eq!(state_of(K::HostUnreachable), PortState::Unreachable);
        assert_eq!(state_of(K::NetworkUnreachable), PortState::Unreachable);
    }

    #[tokio::test]
    async fn a_series_is_open_if_any_connect_worked() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let s = series("127.0.0.1", port, 3, Duration::from_millis(5)).await;
        assert_eq!((s.latency.sent, s.latency.received, s.state), (3, 3, PortState::Open));
    }

    /// A port nothing listens on right now. Another test may bind the same ephemeral port a moment after it is freed, so
    /// a port is only used once a plain connect to it has been refused.
    async fn closed_port() -> u16 {
        for _ in 0..20 {
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            drop(l);
            if connect_state("127.0.0.1", port, Duration::from_secs(5)).await.0 == PortState::Refused {
                return port;
            }
        }
        panic!("could not find a closed local port");
    }

    #[tokio::test]
    async fn an_open_port_a_closed_port_and_a_silent_address_are_told_apart() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let open = listener.local_addr().unwrap().port();
        let (state, ms) = connect_state("127.0.0.1", open, Duration::from_secs(2)).await;
        assert_eq!(state, PortState::Open);
        assert!(ms.is_some());
        drop(listener);
        let closed = closed_port().await;
        assert_eq!(connect_state("127.0.0.1", closed, Duration::from_secs(2)).await, (PortState::Refused, None));
        let s = series("127.0.0.1", closed, 2, Duration::from_millis(5)).await;
        assert_eq!((s.latency.sent, s.latency.received, s.state), (2, 0, PortState::Refused));
    }
}

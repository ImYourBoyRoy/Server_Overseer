//! Is the thing listening on a port a web page? Found out, not guessed: connect, send a bare HTTP request and read
//! the reply. Only addresses that belong to a configured host are probed, and never more than 64 at a time.

use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

#[derive(Debug, Clone, Deserialize)]
pub struct WebTarget {
    pub addr: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WebKind {
    Http,
    /// The server answered the plain request with an HTTPS-only reply or a TLS alert.
    Https,
    None,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WebResult {
    pub addr: String,
    pub port: u16,
    pub kind: WebKind,
    pub status: Option<u16>,
    pub server: Option<String>,
}

/// Read the first reply bytes and decide what they are.
pub fn classify(reply: &[u8]) -> (WebKind, Option<u16>, Option<String>) {
    // A TLS alert (content type 21, version 3.x) or a handshake record means the port speaks TLS.
    if reply.len() >= 3 && (reply[0] == 0x15 || reply[0] == 0x16) && reply[1] == 0x03 {
        return (WebKind::Https, None, None);
    }
    let text = String::from_utf8_lossy(reply);
    let mut lines = text.lines();
    let Some(first) = lines.next() else { return (WebKind::None, None, None) };
    if !first.starts_with("HTTP/") {
        return (WebKind::None, None, None);
    }
    let status = first.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok());
    let server = lines
        .take_while(|l| !l.is_empty())
        .find_map(|l| l.strip_prefix("Server:").or_else(|| l.strip_prefix("server:")))
        .map(|s| s.trim().to_string());
    if text.to_lowercase().contains("plain http request was sent to https port") {
        return (WebKind::Https, status, server);
    }
    (WebKind::Http, status, server)
}

pub async fn probe(addr: &str, port: u16) -> WebResult {
    let none = WebResult { addr: addr.to_string(), port, kind: WebKind::None, status: None, server: None };
    let Ok(Ok(mut s)) = timeout(Duration::from_millis(900), TcpStream::connect((addr, port))).await else { return none };
    let req = format!("HEAD / HTTP/1.0\r\nHost: {addr}\r\nUser-Agent: server-overseer\r\nConnection: close\r\n\r\n");
    if s.write_all(req.as_bytes()).await.is_err() {
        return none;
    }
    let mut buf = [0u8; 2048];
    let Ok(Ok(n)) = timeout(Duration::from_millis(1200), s.read(&mut buf)).await else { return none };
    let (kind, status, server) = classify(&buf[..n]);
    WebResult { addr: addr.to_string(), port, kind, status, server }
}

pub async fn probe_all(targets: Vec<WebTarget>) -> Vec<WebResult> {
    let tasks: Vec<_> = targets.into_iter().take(64).map(|t| tokio::spawn(async move { probe(&t.addr, t.port).await })).collect();
    let mut out = Vec::new();
    for t in tasks {
        if let Ok(r) = t.await {
            out.push(r);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn replies_are_classified_as_http_https_or_neither() {
        let (k, s, srv) = classify(b"HTTP/1.1 200 OK\r\nServer: nginx/1.27\r\nContent-Length: 0\r\n\r\n");
        assert_eq!((k, s, srv.as_deref()), (WebKind::Http, Some(200), Some("nginx/1.27")));
        assert_eq!(classify(b"HTTP/1.0 401 Unauthorized\r\n\r\n").1, Some(401));
        assert_eq!(classify(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x0a]).0, WebKind::Https);
        assert_eq!(classify(b"HTTP/1.1 400 Bad Request\r\n\r\nThe plain HTTP request was sent to HTTPS port").0, WebKind::Https);
        for other in [&b"SSH-2.0-OpenSSH_9.6\r\n"[..], b"", b"220 smtp ready\r\n", b"\x00\x01\x02"] {
            assert_eq!(classify(other).0, WebKind::None, "{other:?}");
        }
    }

    async fn serve(reply: &'static [u8]) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut b = [0u8; 256];
                let _ = s.read(&mut b).await;
                let _ = s.write_all(reply).await;
            }
        });
        port
    }

    #[tokio::test]
    async fn a_real_listener_is_probed_and_told_apart() {
        let http = serve(b"HTTP/1.1 200 OK\r\nServer: test\r\n\r\n").await;
        let tls = serve(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x46]).await;
        let ssh = serve(b"SSH-2.0-OpenSSH_9.6\r\n").await;
        assert_eq!(probe("127.0.0.1", http).await.kind, WebKind::Http);
        assert_eq!(probe("127.0.0.1", tls).await.kind, WebKind::Https);
        assert_eq!(probe("127.0.0.1", ssh).await.kind, WebKind::None);
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = closed.local_addr().unwrap().port();
        drop(closed);
        assert_eq!(probe("127.0.0.1", p).await.kind, WebKind::None);
    }

    /// Manual check against a real host (read-only), named by `OVERSEER_TEST_ADDR`:
    /// `OVERSEER_TEST_ADDR=host cargo test --lib -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn probes_real_ports_for_web_pages() {
        let addr = std::env::var("OVERSEER_TEST_ADDR").expect("set OVERSEER_TEST_ADDR to a host or address");
        for port in [22, 8080, 3000, 80, 443] {
            let r = probe(&addr, port).await;
            println!("{addr}:{port:<5} {:?} status={:?} server={:?}", r.kind, r.status, r.server);
        }
    }

    #[tokio::test]
    async fn no_more_than_sixty_four_targets_are_probed_at_once() {
        let t: Vec<WebTarget> = (0..200).map(|i| WebTarget { addr: "127.0.0.1".into(), port: 1 + i }).collect();
        assert!(probe_all(t).await.len() <= 64);
    }
}

//! Talking to a host's Overseer daemon: `ssh host overseer bridge` carries the typed protocol, one
//! persistent session per host. The frontend can only send an `Operation` (validated on arrival) for a host
//! id that exists in the inventory; there is no way to send a command string.

use crate::inventory::{self, Host};
use crate::ssh;
use overseer_proto::client::{CallError, Client};
use overseer_proto::{ErrorCode, Operation, Reply};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncRead, AsyncReadExt, AsyncWrite, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::timeout;

/// Constant remote command. The marker lets us tell "daemon not installed" from "daemon not running".
const BRIDGE: &str = "command -v /usr/local/bin/overseer >/dev/null 2>&1 || { echo OVERSEER_NOT_INSTALLED >&2; exit 127; }; exec /usr/local/bin/overseer bridge";

const CALL_LIMIT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CallFailure {
    /// The `overseer` program is not on the host.
    NotInstalled {
        message: String,
    },
    /// The account the app logs in with is not in the `overseer` group (or has not logged in since).
    NotInGroup {
        message: String,
    },
    /// Installed, but the daemon is not running.
    DaemonStopped {
        message: String,
    },
    /// Could not reach the host over SSH.
    Unreachable {
        message: String,
    },
    /// The daemon answered with a refusal or error.
    Remote {
        code: ErrorCode,
        message: String,
    },
    Protocol {
        message: String,
    },
}

/// Turn what `ssh`/the bridge printed into a state the UI can explain.
pub fn classify_bridge_failure(stderr: &str) -> CallFailure {
    let text = stderr.trim();
    if text.contains("OVERSEER_NOT_INSTALLED") {
        return CallFailure::NotInstalled { message: "The Overseer daemon is not installed on this host.".into() };
    }
    if text.contains("cannot connect to") {
        return if text.to_lowercase().contains("permission denied") {
            CallFailure::NotInGroup { message: "This account is not in the host's 'overseer' group yet. Add it with the installer (--admin USER) and start a new login session.".into() }
        } else {
            CallFailure::DaemonStopped {
                message: "The daemon is installed but not running: sudo systemctl start overseer-exec overseerd".into(),
            }
        };
    }
    let e = ssh::classify(text);
    CallFailure::Unreachable { message: e.message }
}

struct Session<R, W> {
    client: Client<R, W>,
    child: Option<Child>,
    stderr: Arc<StdMutex<String>>,
}

type ProcSession = Session<BufReader<tokio::process::ChildStdout>, tokio::process::ChildStdin>;

async fn drain_stderr<R: AsyncRead + Unpin>(mut r: R, into: Arc<StdMutex<String>>) {
    let mut buf = [0u8; 1024];
    while let Ok(n) = r.read(&mut buf).await {
        if n == 0 {
            break;
        }
        let mut s = into.lock().unwrap_or_else(|e| e.into_inner());
        if s.len() < 8192 {
            s.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
    }
}

fn spawn(mut cmd: Command) -> Result<ProcSession, CallFailure> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = cmd.spawn().map_err(|e| CallFailure::Unreachable { message: format!("could not start ssh: {e}") })?;
    let stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    let stderr_buf = Arc::new(StdMutex::new(String::new()));
    if let Some(err) = child.stderr.take() {
        tokio::spawn(drain_stderr(err, Arc::clone(&stderr_buf)));
    }
    Ok(Session { client: Client::new(BufReader::new(stdout), stdin), child: Some(child), stderr: stderr_buf })
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Session<R, W> {
    async fn call(&mut self, op: Operation) -> Result<Reply, CallFailure> {
        match timeout(CALL_LIMIT, self.client.call(op)).await {
            Err(_) => Err(CallFailure::Protocol { message: "the daemon did not answer in time".into() }),
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(CallError::Remote { code, message })) => Err(CallFailure::Remote { code, message }),
            Ok(Err(e)) => Err(self.transport_failure(e).await),
        }
    }

    /// The pipe broke: the bridge's own stderr says why.
    async fn transport_failure(&mut self, e: CallError) -> CallFailure {
        if let Some(child) = self.child.as_mut() {
            let _ = timeout(Duration::from_secs(3), child.wait()).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        let text = self.stderr.lock().unwrap_or_else(|x| x.into_inner()).clone();
        if text.trim().is_empty() { CallFailure::Protocol { message: e.to_string() } } else { classify_bridge_failure(&text) }
    }
}

/// How the app reached a host last time, so the next session tries that first.
#[derive(Clone)]
struct Route {
    addr: String,
    port: u16,
    key: PathBuf,
}

type Slot = Arc<Mutex<Option<ProcSession>>>;

#[derive(Default)]
pub struct Daemons {
    slots: StdMutex<HashMap<String, Slot>>,
    routes: StdMutex<HashMap<String, Route>>,
}

impl Daemons {
    fn slot(&self, id: &str) -> Slot {
        Arc::clone(self.slots.lock().unwrap_or_else(|e| e.into_inner()).entry(id.to_string()).or_default())
    }

    async fn connect(&self, host: &Host) -> Result<ProcSession, CallFailure> {
        if host.local {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", BRIDGE]);
            return spawn(cmd);
        }
        let mut routes: Vec<Route> = Vec::new();
        if let Some(r) = self.routes.lock().unwrap_or_else(|e| e.into_inner()).get(&host.id) {
            routes.push(r.clone());
        }
        let tests = crate::probe::test_addresses(host).await;
        for t in tests.iter().filter(|t| t.reachable && t.enabled) {
            for key in &host.keys {
                if !routes.iter().any(|r| r.addr == t.addr && r.port == host.port && &r.key == key) {
                    routes.push(Route { addr: t.addr.clone(), port: host.port, key: key.clone() });
                }
            }
        }
        if host.keys.is_empty() {
            return Err(CallFailure::Unreachable { message: "no SSH key was found for this host".into() });
        }
        let mut last = CallFailure::Unreachable { message: "no address answered on the SSH port".into() };
        for route in routes {
            let mut cmd = ssh::ssh_command(&host.user, &route.addr, route.port, &route.key);
            cmd.arg(BRIDGE);
            let mut session = spawn(cmd)?;
            // Prove the route works with a cheap read-only call before trusting it.
            match session.call(Operation::Status {}).await {
                Ok(_) | Err(CallFailure::Remote { .. }) => {
                    self.routes.lock().unwrap_or_else(|e| e.into_inner()).insert(host.id.clone(), route);
                    return Ok(session);
                }
                // The daemon side is wrong: another address or key will not help.
                Err(f @ (CallFailure::NotInstalled { .. } | CallFailure::NotInGroup { .. } | CallFailure::DaemonStopped { .. })) => {
                    return Err(f);
                }
                Err(f) => last = f,
            }
        }
        Err(last)
    }

    /// Drop the host's session and remembered route, e.g. after the daemon was installed or removed.
    pub async fn forget(&self, id: &str) {
        let slot = self.slot(id);
        *slot.lock().await = None;
        self.routes.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    }

    /// Drop every host's session and route (an account's user name changed, so sign-ins must be redone).
    pub async fn forget_all(&self) {
        let ids: Vec<String> = self.slots.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
        for id in ids {
            self.forget(&id).await;
        }
    }

    /// Send one typed operation. Reuses the host's session; reconnects once if the pipe broke.
    pub async fn call(&self, id: &str, op: Operation) -> Result<Reply, CallFailure> {
        let fleet = inventory::load();
        let host = fleet
            .hosts
            .into_iter()
            .find(|h| h.id == id)
            .ok_or_else(|| CallFailure::Protocol { message: format!("unknown host {id:?}") })?;
        let slot = self.slot(id);
        let mut guard = slot.lock().await;
        for attempt in 0..2 {
            if guard.is_none() {
                *guard = Some(self.connect(&host).await?);
            }
            let session = guard.as_mut().expect("just connected");
            match session.call(op.clone()).await {
                Err(CallFailure::Protocol { .. } | CallFailure::Unreachable { .. }) if attempt == 0 => *guard = None,
                other => {
                    if matches!(
                        other,
                        Err(CallFailure::Protocol { .. }
                            | CallFailure::Unreachable { .. }
                            | CallFailure::NotInstalled { .. }
                            | CallFailure::NotInGroup { .. }
                            | CallFailure::DaemonStopped { .. })
                    ) {
                        *guard = None;
                    }
                    return other;
                }
            }
        }
        unreachable!("the loop returns on its second attempt")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use overseer_proto::{Frame, decode_request, encode_line, read_frame};
    use tokio::io::{AsyncWriteExt, duplex};

    #[test]
    fn bridge_failures_are_explained_not_dumped() {
        assert!(matches!(classify_bridge_failure("OVERSEER_NOT_INSTALLED\n"), CallFailure::NotInstalled { .. }));
        assert!(matches!(
            classify_bridge_failure("overseer: cannot connect to /run/overseerd/overseerd.sock: Permission denied (os error 13)"),
            CallFailure::NotInGroup { .. }
        ));
        assert!(matches!(
            classify_bridge_failure("overseer: cannot connect to /run/overseerd/overseerd.sock: No such file or directory (os error 2)"),
            CallFailure::DaemonStopped { .. }
        ));
        assert!(matches!(classify_bridge_failure("user@h: Permission denied (publickey)."), CallFailure::Unreachable { .. }));
        assert!(
            matches!(classify_bridge_failure("Host key verification failed."), CallFailure::Unreachable { message } if message.contains("host key"))
        );
    }

    #[test]
    fn the_remote_command_is_constant_and_contains_no_placeholders() {
        assert!(!BRIDGE.contains('{') || BRIDGE.contains("{ echo"), "no format placeholders");
        assert!(BRIDGE.ends_with("overseer bridge"));
    }

    /// A fake daemon on the far end of an in-memory pipe: the session must reuse one connection for many calls.
    #[tokio::test]
    async fn a_session_serves_many_calls_over_one_connection_and_maps_remote_errors() {
        let (a, b) = duplex(8192);
        let (cr, cw) = tokio::io::split(a);
        let (sr, mut sw) = tokio::io::split(b);
        tokio::spawn(async move {
            let mut sr = BufReader::new(sr);
            let mut n = 0;
            while let Ok(Some(line)) = read_frame(&mut sr).await {
                let req = decode_request(&line).unwrap();
                n += 1;
                let frame = if n == 3 {
                    Frame::Error { id: req.id, code: ErrorCode::Held, message: "held".into() }
                } else {
                    Frame::Reply { id: req.id, reply: Reply::Done }
                };
                sw.write_all(&encode_line(&frame).unwrap()).await.unwrap();
            }
        });
        let mut s: Session<_, _> = Session { client: Client::new(BufReader::new(cr), cw), child: None, stderr: Arc::default() };
        assert!(s.call(Operation::Hold {}).await.is_ok());
        assert!(s.call(Operation::Resume {}).await.is_ok());
        assert_eq!(s.call(Operation::Hold {}).await, Err(CallFailure::Remote { code: ErrorCode::Held, message: "held".into() }));
        assert!(s.call(Operation::Resume {}).await.is_ok(), "a refusal does not break the session");
    }

    /// Manual check against the real fleet (read-only): `cargo test --lib -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn reports_the_daemon_state_of_every_real_host() {
        let d = Daemons::default();
        for host in crate::inventory::load().hosts {
            let r = d.call(&host.id, Operation::Status {}).await;
            println!("{:<12} {:?}", host.id, r.map(|r| format!("{r:?}").chars().take(120).collect::<String>()));
        }
    }

    #[tokio::test]
    async fn an_unknown_host_id_is_refused_before_anything_connects() {
        let d = Daemons::default();
        assert!(matches!(d.call("not-in-the-inventory", Operation::Status {}).await, Err(CallFailure::Protocol { .. })));
    }
}

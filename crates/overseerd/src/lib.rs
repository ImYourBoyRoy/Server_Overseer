//! overseerd: the unprivileged front door. It never runs an update itself. It decides who may call,
//! writes the audit log, validates every request again, and forwards typed operations to the root
//! executor with the *authenticated* caller's name (clients cannot claim an identity).

use nix::unistd::{Group, Uid, User};
use overseer_proto::{ErrorCode, ExecRequest, Frame, Operation, PROTOCOL_VERSION, decode_frame, decode_request, encode_line, read_frame};
use serde::Serialize;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;

#[derive(Clone, Debug)]
pub struct Config {
    pub socket: PathBuf,
    pub exec_socket: PathBuf,
    pub audit_log: PathBuf,
    /// Members of this group (and root) may use the daemon.
    pub client_group: Option<String>,
    /// Additional uids that may use it (tests, or a named service account).
    pub extra_uids: Vec<u32>,
    pub max_connections: usize,
    /// Upper bound on one forwarded request; planning on a slow host can take minutes.
    pub exec_timeout: Duration,
}

impl Config {
    pub fn production() -> Self {
        Self {
            socket: PathBuf::from("/run/overseerd/overseerd.sock"),
            exec_socket: PathBuf::from("/run/overseer/exec.sock"),
            audit_log: PathBuf::from("/var/lib/overseerd/audit.jsonl"),
            client_group: Some("overseer".into()),
            extra_uids: Vec::new(),
            max_connections: 32,
            exec_timeout: Duration::from_secs(600),
        }
    }
}

/// Who a connecting uid is, and whether they may use the daemon.
pub struct Caller {
    pub uid: u32,
    pub name: String,
}

pub fn authorize(cfg: &Config, uid: u32) -> Option<Caller> {
    let user = User::from_uid(Uid::from_raw(uid)).ok().flatten();
    let name = user.as_ref().map(|u| u.name.clone()).filter(|n| valid_name(n)).unwrap_or_else(|| format!("uid{uid}"));
    let allowed = uid == 0
        || cfg.extra_uids.contains(&uid)
        || cfg.client_group.as_deref().is_some_and(|g| match (Group::from_name(g).ok().flatten(), user.as_ref()) {
            (Some(group), Some(user)) => user.gid == group.gid || group.mem.iter().any(|m| m == &user.name),
            _ => false,
        });
    allowed.then_some(Caller { uid, name })
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

#[derive(Serialize)]
struct AuditLine<'a> {
    ts: u64,
    uid: u32,
    user: &'a str,
    op: &'a str,
    mutating: bool,
    outcome: &'a str,
}

fn audit(path: &Path, caller: &Caller, op: &Operation, outcome: &str) -> std::io::Result<()> {
    use std::io::Write;
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let summary = op.summary();
    let line = AuditLine { ts, uid: caller.uid, user: &caller.name, op: &summary, mutating: op.is_mutating(), outcome };
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o640)).ok();
    writeln!(f, "{}", serde_json::to_string(&line).map_err(std::io::Error::other)?)
}

/// Whether the audit log can be opened for appending (created if missing). Writes nothing.
pub fn check_audit_log(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new().create(true).append(true).open(path).map(|_| ())
}

pub fn bind(cfg: &Config) -> std::io::Result<UnixListener> {
    if let Some(dir) = cfg.socket.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if let Ok(meta) = std::fs::symlink_metadata(&cfg.socket) {
        use std::os::unix::fs::FileTypeExt;
        if meta.file_type().is_socket() {
            std::fs::remove_file(&cfg.socket)?;
        } else {
            return Err(std::io::Error::other(format!("{} exists and is not a socket", cfg.socket.display())));
        }
    }
    let listener = UnixListener::bind(&cfg.socket)?;
    std::fs::set_permissions(&cfg.socket, std::fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

pub async fn serve(cfg: Config, listener: UnixListener) -> std::io::Result<()> {
    let cfg = Arc::new(cfg);
    let permits = Arc::new(Semaphore::new(cfg.max_connections));
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
            continue; // too many connections: drop this one
        };
        let cfg = Arc::clone(&cfg);
        tokio::spawn(async move {
            let _permit = permit;
            let _ = connection(cfg, stream).await;
        });
    }
}

fn error_frame(id: u64, code: ErrorCode, message: impl Into<String>) -> Frame {
    Frame::Error { id, code, message: message.into() }
}

async fn connection(cfg: Arc<Config>, stream: UnixStream) -> std::io::Result<()> {
    let cred = stream.peer_cred()?;
    let Some(caller) = authorize(&cfg, cred.uid()) else {
        return Ok(()); // not authorized: drop without a reply
    };
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    while let Some(line) = read_frame(&mut reader).await? {
        let frame = match decode_request(&line) {
            Err(e) => error_frame(0, ErrorCode::Invalid, e.to_string()),
            Ok(req) => handle(&cfg, &caller, req.id, req.request).await,
        };
        write.write_all(&encode_line(&frame).map_err(std::io::Error::other)?).await?;
    }
    Ok(())
}

async fn handle(cfg: &Config, caller: &Caller, id: u64, op: Operation) -> Frame {
    // A state-changing request is audited *before* it is forwarded. If the audit log cannot be written,
    // the request is refused: nothing happens that is not on record.
    if op.is_mutating()
        && let Err(e) = audit(&cfg.audit_log, caller, &op, "attempt")
    {
        return error_frame(id, ErrorCode::Unavailable, format!("the audit log is not writable ({e}); refusing to act"));
    }
    let frame = match forward(cfg, caller, id, &op).await {
        Ok(f) => f,
        Err(m) => error_frame(id, ErrorCode::Unavailable, m),
    };
    let outcome = match &frame {
        Frame::Reply { .. } => "ok".to_string(),
        Frame::Error { code, .. } => format!("{code:?}").to_lowercase(),
    };
    if op.is_mutating() {
        let _ = audit(&cfg.audit_log, caller, &op, &outcome);
    }
    frame
}

async fn forward(cfg: &Config, caller: &Caller, id: u64, op: &Operation) -> Result<Frame, String> {
    let exchange = async {
        let stream = UnixStream::connect(&cfg.exec_socket).await.map_err(|e| format!("the executor is not reachable ({e})"))?;
        let (read, mut write) = stream.into_split();
        let req = ExecRequest { v: PROTOCOL_VERSION, id, on_behalf_of: caller.name.clone(), request: op.clone() };
        let dropped = |e: std::io::Error| format!("the executor dropped the connection ({e}); is this daemon's user allowed to use it?");
        write.write_all(&encode_line(&req).map_err(|e| e.0)?).await.map_err(dropped)?;
        let mut reader = BufReader::new(read);
        let line = read_frame(&mut reader)
            .await
            .map_err(dropped)?
            .ok_or("the executor closed the connection without answering (is this daemon's user allowed to use it?)")?;
        decode_frame(&line).map_err(|e| e.0)
    };
    match tokio::time::timeout(cfg.exec_timeout, exchange).await {
        Ok(r) => r,
        Err(_) => Err("the executor did not answer in time".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_audit_log_check_passes_for_a_writable_place_and_names_the_failure_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        assert!(check_audit_log(&dir.path().join("audit.jsonl")).is_ok());
        // the hardened-host case: the directory above the log cannot be reached
        let err = check_audit_log(&dir.path().join("missing-dir").join("audit.jsonl")).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        let sealed = dir.path().join("sealed");
        std::fs::create_dir(&sealed).unwrap();
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000)).unwrap();
        if nix::unistd::geteuid().is_root() {
            return; // root ignores directory permissions
        }
        assert_eq!(check_audit_log(&sealed.join("audit.jsonl")).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}

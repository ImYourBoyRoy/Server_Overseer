//! The executor's unix socket. Only configured uids may connect (overseerd's user and root); everything
//! else is dropped before a byte is read.

use crate::config::Config;
use crate::ops::Executor;
use overseer_proto::{ErrorCode, Frame, decode_exec_request, encode_line, read_frame};
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// Bind the socket: replace a stale socket file, create its directory, set 0660 and the group.
pub fn bind(cfg: &Config) -> std::io::Result<UnixListener> {
    if let Some(dir) = cfg.socket.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o750))?;
        if let Some(gid) = cfg.socket_gid {
            let _ = std::os::unix::fs::chown(dir, None, Some(gid));
        }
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
    if let Some(gid) = cfg.socket_gid {
        let _ = std::os::unix::fs::chown(&cfg.socket, None, Some(gid));
    }
    Ok(listener)
}

pub async fn serve(exec: Arc<Executor>, listener: UnixListener) -> std::io::Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let exec = Arc::clone(&exec);
        tokio::spawn(async move {
            let _ = connection(exec, stream).await;
        });
    }
}

async fn connection(exec: Arc<Executor>, stream: UnixStream) -> std::io::Result<()> {
    let cred = stream.peer_cred()?;
    if !exec.cfg.allowed_uids.contains(&cred.uid()) {
        return Ok(()); // not a configured caller: drop without reading
    }
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    while let Some(line) = read_frame(&mut reader).await? {
        let frame = match decode_exec_request(&line) {
            Err(e) => Frame::Error { id: 0, code: ErrorCode::Invalid, message: e.to_string() },
            Ok(req) => match exec.handle(&req.on_behalf_of, req.request).await {
                Ok(reply) => Frame::Reply { id: req.id, reply },
                Err(f) => Frame::Error { id: req.id, code: f.code, message: f.message },
            },
        };
        let bytes = encode_line(&frame).map_err(std::io::Error::other)?;
        write.write_all(&bytes).await?;
    }
    Ok(())
}

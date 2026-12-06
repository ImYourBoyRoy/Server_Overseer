use anyhow::{Result, bail};
use clap::Parser;
use overseerd::{Config, bind, serve};
use std::path::PathBuf;
use tokio::signal::unix::{SignalKind, signal};

#[derive(Parser)]
#[command(version, about = "Server Overseer daemon (unprivileged)")]
struct Args {
    #[arg(long, default_value = "/run/overseerd/overseerd.sock")]
    socket: PathBuf,
    #[arg(long, default_value = "/run/overseer/exec.sock")]
    exec_socket: PathBuf,
    #[arg(long, default_value = "/var/lib/overseerd/audit.jsonl")]
    audit_log: PathBuf,
    /// An existing user who may use the daemon (repeatable). Root always may.
    #[arg(long = "allow-user")]
    allow_users: Vec<String>,
    /// An existing group whose members may use the daemon (repeatable).
    #[arg(long = "allow-group")]
    allow_groups: Vec<String>,
    /// The installer's record, re-read on every connection for who may call (so a change needs no restart). Names listed
    /// here are added to `--allow-user` / `--allow-group`.
    #[arg(long)]
    access_file: Option<PathBuf>,
    /// Development only: allow running as root.
    #[arg(long)]
    allow_root: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if nix::unistd::geteuid().is_root() && !args.allow_root {
        bail!("overseerd must not run as root; run it as an unprivileged account (the installer sets one)");
    }
    let mut cfg = Config::production();
    cfg.socket = args.socket;
    cfg.exec_socket = args.exec_socket;
    cfg.audit_log = args.audit_log;
    for name in &args.allow_users {
        let user = nix::unistd::User::from_name(name)?.ok_or_else(|| anyhow::anyhow!("--allow-user {name:?}: no such user"))?;
        cfg.extra_uids.push(user.uid.as_raw());
    }
    for name in &args.allow_groups {
        if nix::unistd::Group::from_name(name)?.is_none() {
            bail!("--allow-group {name:?}: no such group");
        }
    }
    cfg.client_groups = args.allow_groups;
    cfg.access_file = args.access_file;
    if cfg.extra_uids.is_empty() && cfg.client_groups.is_empty() && cfg.access_file.is_none() {
        eprintln!("WARNING: no --allow-user, --allow-group or --access-file was given, so only root may use the daemon");
    }
    let listener = bind(&cfg)?;
    // Mutations are refused when the audit log cannot be written, so say so at start-up, in the journal,
    // instead of leaving the first button press to discover it.
    if let Err(e) = overseerd::check_audit_log(&cfg.audit_log) {
        eprintln!("WARNING: the audit log {} is not writable ({e}); every state-changing request will be refused", cfg.audit_log.display());
    }
    eprintln!("overseerd {} listening on {}", env!("CARGO_PKG_VERSION"), cfg.socket.display());
    let mut term = signal(SignalKind::terminate())?;
    tokio::select! {
        r = serve(cfg.clone(), listener) => r?,
        _ = term.recv() => {},
        _ = tokio::signal::ctrl_c() => {},
    }
    let _ = std::fs::remove_file(&cfg.socket);
    Ok(())
}

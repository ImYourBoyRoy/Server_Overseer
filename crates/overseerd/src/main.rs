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
    /// Members of this group may use the daemon.
    #[arg(long, default_value = "overseer")]
    client_group: String,
    /// Development only: allow running as root.
    #[arg(long)]
    allow_root: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if nix::unistd::geteuid().is_root() && !args.allow_root {
        bail!("overseerd must not run as root; run it as the overseer user");
    }
    let mut cfg = Config::production();
    cfg.socket = args.socket;
    cfg.exec_socket = args.exec_socket;
    cfg.audit_log = args.audit_log;
    cfg.client_group = Some(args.client_group);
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

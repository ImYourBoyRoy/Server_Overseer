use anyhow::{Context, Result, bail};
use clap::Parser;
use nix::unistd::{Group, User};
use overseer_exec::{Config, Executor, bind, serve};
use std::path::PathBuf;
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};

#[derive(Parser)]
#[command(version, about = "Server Overseer root executor (typed operations only)")]
struct Args {
    #[arg(long, default_value = "/run/overseer/exec.sock")]
    socket: PathBuf,
    #[arg(long, default_value = "/var/lib/overseer")]
    state_dir: PathBuf,
    #[arg(long, default_value = "/usr/local/bin/update-clean")]
    engine: PathBuf,
    /// The unprivileged user overseerd runs as; only this uid (and root) may connect.
    #[arg(long, default_value = "overseer")]
    service_user: String,
    /// Seconds a job gets after SIGINT before SIGTERM.
    #[arg(long, default_value_t = 120)]
    grace_secs: u64,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    if !nix::unistd::geteuid().is_root() {
        bail!("overseer-exec must run as root");
    }
    let user = User::from_name(&args.service_user)?.with_context(|| format!("user {:?} does not exist", args.service_user))?;
    let group = Group::from_name(&args.service_user)?;
    let mut cfg = Config::production(vec![0, user.uid.as_raw()], group.map(|g| g.gid.as_raw()));
    cfg.socket = args.socket;
    cfg.state_dir = args.state_dir;
    cfg.engine = args.engine;
    cfg.grace = Duration::from_secs(args.grace_secs);

    let listener = bind(&cfg).context("could not create the executor socket")?;
    let exec = Executor::new(cfg.clone()).context("could not open the job store")?;
    eprintln!("overseer-exec {} listening on {}", env!("CARGO_PKG_VERSION"), cfg.socket.display());
    // If a reboot armed after-reboot tasks and the host really restarted, run them now.
    exec.resume_after_reboot();

    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::select! {
        r = serve(exec.clone(), listener) => r?,
        _ = term.recv() => {},
        _ = int.recv() => {},
    }
    eprintln!("overseer-exec: stopping; waiting for a running job to finish (nothing is killed)");
    exec.drain().await;
    let _ = std::fs::remove_file(&cfg.socket);
    Ok(())
}

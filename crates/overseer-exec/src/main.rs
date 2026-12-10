use anyhow::{Context, Result, bail};
use clap::Parser;
use nix::unistd::User;
use overseer_exec::{Config, Executor, bind, serve};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};

#[derive(Parser)]
#[command(version, about = "Server Overseer root executor (typed operations only)")]
struct Args {
    #[arg(long, default_value = "/run/overseer/exec.sock")]
    socket: PathBuf,
    #[arg(long, default_value = "/var/lib/overseer")]
    state_dir: PathBuf,
    /// The fleet policy the plan and the restart verdict follow (missing means no restrictions).
    #[arg(long, default_value = overseer_engine::policy::SYSTEM_POLICY)]
    policy: PathBuf,
    /// The lock an update run holds (also taken by a restart or a reboot, so they never overlap).
    #[arg(long, default_value = overseer_engine::lock::DEFAULT_LOCK)]
    lock_file: PathBuf,
    /// Where an update run keeps its private log, its summary and `last-run.json`.
    #[arg(long, default_value = overseer_engine::logs::DEFAULT_LOG_DIR)]
    run_log_dir: PathBuf,
    /// The existing unprivileged account overseerd runs as; only this uid (and root) may connect. The installer sets it;
    /// Overseer never creates the account itself.
    #[arg(long)]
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
    // The socket belongs to that account's own primary group: no group is looked up by name, none is assumed.
    let mut cfg = Config::production(vec![0, user.uid.as_raw()], Some(user.gid.as_raw()));
    cfg.socket = args.socket;
    cfg.state_dir = args.state_dir;
    cfg.grace = Duration::from_secs(args.grace_secs);
    cfg.policy_file = args.policy.clone();

    let listener = bind(&cfg).context("could not create the executor socket")?;
    let native =
        overseer_engine::Engine::with_executor(Arc::new(overseer_engine::SystemHost::with_timeout(cfg.probe_timeout)), args.policy)
            .with_run_paths(args.lock_file, Some(args.run_log_dir));
    let exec = Executor::with_engine(cfg.clone(), native).context("could not open the job store")?;
    eprintln!("overseer-exec {} listening on {}", env!("CARGO_PKG_VERSION"), cfg.socket.display());
    // If a reboot armed after-reboot tasks and the host really restarted, run them now.
    exec.resume_after_reboot();
    // If an account switch restarted us, check that the daemon came back under the new account, or undo the switch.
    exec.resume_account_switch();
    // If a guarded restart (ssh, tailscaled) was interrupted while its rescue timer was armed, finish or undo it now.
    exec.resume_service_guards().await;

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

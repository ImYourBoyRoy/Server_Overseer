use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use overseer::{SocketClient, busy, connect, exit_code, jobs, plan, policy, status, verdict};
use overseer_proto::client::CallError;
use overseer_proto::{
    ApplyScope, ControllableUnit, ErrorCode, JobId, JobState, OnFailure, Operation, PackageName, Policy, Reply, RunOptions, ServiceAction,
    SkipStage, Task, TaskKind, UnitFilter, UnitName,
};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

#[derive(Parser)]
#[command(version, about = "Server Overseer command line")]
struct Cli {
    /// The overseerd socket. Remote use goes through `overseer bridge` over SSH.
    #[arg(long, env = "OVERSEER_SOCKET", default_value = "/run/overseerd/overseerd.sock", global = true)]
    socket: PathBuf,
    /// Print the raw JSON reply instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

/// What `service list --kind` takes.
#[derive(Clone, Copy, clap::ValueEnum)]
enum KindArg {
    Service,
    Timer,
    Socket,
    Path,
}

/// What `service list --state` takes (`stopped` is the wire word `inactive`).
#[derive(Clone, Copy, clap::ValueEnum)]
enum StateArg {
    Running,
    Active,
    Failed,
    Stopped,
    All,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum EnabledArg {
    Enabled,
    Disabled,
    Masked,
    Static,
}

#[derive(clap::Args)]
struct ListArgs {
    /// Only these kinds (repeatable): service, timer, socket, path.
    #[arg(long = "kind", value_enum)]
    kinds: Vec<KindArg>,
    /// Only units in this state.
    #[arg(long, value_enum, default_value = "all")]
    state: StateArg,
    /// Only units with this boot setting.
    #[arg(long, value_enum)]
    enabled: Option<EnabledArg>,
    /// Only units whose name or description contains this text (not case sensitive).
    #[arg(long)]
    search: Option<String>,
    /// Only units the restart verdict lists as running old code.
    #[arg(long)]
    needs_restart: bool,
    /// Only units with an override this tool wrote.
    #[arg(long)]
    overridden: bool,
    /// Only units with a protection note.
    #[arg(long)]
    protected: bool,
    /// Show at most this many (1 to 1500; the default is 500).
    #[arg(long)]
    limit: Option<u16>,
}

#[derive(clap::Args)]
struct ActionArgs {
    unit: String,
    /// Go ahead with a unit that needs care without asking (needed when there is no terminal to ask on).
    #[arg(long)]
    yes: bool,
    /// Start it and return the job id instead of following the log.
    #[arg(long)]
    detach: bool,
}

#[derive(clap::Args)]
struct NowArgs {
    unit: String,
    /// Also start it now (enable) or stop it now (disable), in the same step.
    #[arg(long)]
    now: bool,
    /// Go ahead with a unit that needs care without asking (needed when there is no terminal to ask on).
    #[arg(long)]
    yes: bool,
    /// Start it and return the job id instead of following the log.
    #[arg(long)]
    detach: bool,
}

/// This tool's own override file for a unit: a few allow-listed settings (timeouts, limits, restart policy).
#[derive(Subcommand)]
enum OverrideCmd {
    /// Save settings.
    Set {
        unit: String,
        /// One or more `SECTION.KEY=VALUE`, for example `Service.Restart=on-failure`. They replace the current override.
        #[arg(required = true, value_name = "SECTION.KEY=VALUE")]
        settings: Vec<String>,
        /// Go ahead without asking (needed when there is no terminal to ask on).
        #[arg(long)]
        yes: bool,
    },
    /// Remove.
    Remove {
        unit: String,
        /// Go ahead without asking (needed when there is no terminal to ask on).
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum LevelArg {
    Blocked,
    Guarded,
    Warn,
}

/// The extra protection this host's owner adds on top of the built-in table (it only adds, never lowers).
#[derive(Subcommand)]
enum ProtectCmd {
    /// List the owner's protection rules.
    List,
    /// Add a rule (or change the level of the rule with the same pattern).
    Add {
        /// A unit name or a pattern with `*`, ending in `.service`, `.timer`, `.socket`, `.path` or `*`.
        pattern: String,
        /// blocked: no action at all; guarded: restart only, with care; warn: a caution before any change.
        #[arg(long, value_enum)]
        level: LevelArg,
        /// Why, in a few words (shown to everyone who is refused).
        #[arg(long)]
        why: Option<String>,
    },
    /// Remove the rule with this pattern.
    Remove { pattern: String },
}

/// The service manager. Each subcommand's one-line help is the capability table's summary (patched in by `command()`).
#[derive(Subcommand)]
enum ServiceCmd {
    /// List the units.
    List(ListArgs),
    /// Show one unit.
    Show {
        unit: String,
        /// Also print the latest journal lines (default 50, at most 200).
        #[arg(long, num_args = 0..=1, default_missing_value = "50", value_name = "N")]
        journal: Option<u16>,
        /// With --journal, only warnings and worse.
        #[arg(long)]
        errors: bool,
    },
    /// Read a unit's journal.
    Journal {
        unit: String,
        /// How many lines, 1 to 200 (the default is 50).
        #[arg(long)]
        lines: Option<u16>,
        /// Only warnings and worse.
        #[arg(long)]
        errors: bool,
    },
    /// Start.
    Start(ActionArgs),
    /// Stop.
    Stop(ActionArgs),
    /// Restart.
    Restart(ActionArgs),
    /// Reload.
    Reload(ActionArgs),
    /// Clear failure.
    ResetFailed(ActionArgs),
    /// Enable.
    Enable(NowArgs),
    /// Disable.
    Disable(NowArgs),
    /// Edit this tool's override file for a unit.
    Override {
        #[command(subcommand)]
        cmd: OverrideCmd,
    },
    /// The owner's own protection rules for this host.
    Protect {
        #[command(subcommand)]
        cmd: ProtectCmd,
    },
}

/// The unit, the confirmation and the detach choice of an action subcommand, whichever flags it has.
struct ActionCall<'a> {
    action: ServiceAction,
    unit: &'a str,
    yes: bool,
    detach: bool,
}

impl ServiceCmd {
    fn action(&self) -> Option<ActionCall<'_>> {
        fn plain(action: ServiceAction, a: &ActionArgs) -> ActionCall<'_> {
            ActionCall { action, unit: &a.unit, yes: a.yes, detach: a.detach }
        }
        Some(match self {
            ServiceCmd::Start(a) => plain(ServiceAction::Start, a),
            ServiceCmd::Stop(a) => plain(ServiceAction::Stop, a),
            ServiceCmd::Restart(a) => plain(ServiceAction::Restart, a),
            ServiceCmd::Reload(a) => plain(ServiceAction::Reload, a),
            ServiceCmd::ResetFailed(a) => plain(ServiceAction::ResetFailed, a),
            ServiceCmd::Enable(a) => ActionCall {
                action: if a.now { ServiceAction::EnableNow } else { ServiceAction::Enable },
                unit: &a.unit,
                yes: a.yes,
                detach: a.detach,
            },
            ServiceCmd::Disable(a) => ActionCall {
                action: if a.now { ServiceAction::DisableNow } else { ServiceAction::Disable },
                unit: &a.unit,
                yes: a.yes,
                detach: a.detach,
            },
            _ => return None,
        })
    }
}

/// The command tree, with every `service` subcommand's about line taken from the capability table (so the CLI, the MCP tool
/// and the app say the same one line, and a test holds them equal).
fn command() -> clap::Command {
    let mut cmd = Cli::command();
    cmd = cmd.mut_subcommand("service", |svc| {
        let mut svc = svc;
        for cap in overseer_proto::services::service_capabilities() {
            let Some(rest) = cap.cli.and_then(|c| c.strip_prefix("service ")) else { continue };
            let words: Vec<&str> = rest.split_whitespace().collect();
            match words.as_slice() {
                [name] if !name.contains('|') && svc.find_subcommand(name).is_some() => {
                    svc = svc.mut_subcommand(name, |s| s.about(cap.summary));
                }
                // a subcommand of a group: `service override set`, `service protect list`
                [group, name] if !name.contains('|') && !name.starts_with("--") && svc.find_subcommand(group).is_some() => {
                    svc = svc.mut_subcommand(group, |g| g.mut_subcommand(name, |s| s.about(cap.summary)));
                }
                _ => {}
            }
        }
        svc
    });
    cmd
}

/// How one update run differs from the default (a full upgrade, every stage the policy allows, the whole cache cleared).
#[derive(clap::Args, Default)]
struct RunFlags {
    /// `upgrade --with-new-pkgs` instead of `full-upgrade`: the upgrade never removes an installed package.
    #[arg(long, alias = "safe")]
    safe_upgrade: bool,
    /// Remove only obsolete download-cache files instead of the whole cache.
    #[arg(long)]
    autoclean: bool,
    /// Leave out a stage: autoremove, rc-purge, snap-refresh, snap-prune or firmware (repeatable).
    #[arg(long, value_name = "STAGE")]
    skip: Vec<String>,
    /// Skip snap refreshes and old-revision cleanup.
    #[arg(long)]
    no_snap: bool,
    /// Refresh snaps but keep disabled old revisions (rollback copies).
    #[arg(long)]
    no_snap_prune: bool,
    /// Skip purging residual `rc` package configuration.
    #[arg(long)]
    no_rc_purge: bool,
    /// Skip `apt autoremove`.
    #[arg(long)]
    no_autoremove: bool,
    /// Skip firmware handling.
    #[arg(long)]
    no_firmware: bool,
}

impl RunFlags {
    fn options(&self) -> Result<RunOptions, Box<dyn std::error::Error>> {
        let mut skip: Vec<SkipStage> = Vec::new();
        let mut add = |s: SkipStage| {
            if !skip.contains(&s) {
                skip.push(s);
            }
        };
        for name in &self.skip {
            let s = SkipStage::parse(name).ok_or_else(|| {
                let known: Vec<_> = SkipStage::ALL.iter().map(|s| s.name()).collect();
                format!("unknown stage {name:?}; the stages that can be skipped are {}", known.join(", "))
            })?;
            add(s);
        }
        for (on, stages) in [
            (self.no_snap, &[SkipStage::SnapRefresh, SkipStage::SnapPrune][..]),
            (self.no_snap_prune, &[SkipStage::SnapPrune][..]),
            (self.no_rc_purge, &[SkipStage::RcPurge][..]),
            (self.no_autoremove, &[SkipStage::Autoremove][..]),
            (self.no_firmware, &[SkipStage::Firmware][..]),
        ] {
            if on {
                stages.iter().for_each(|s| add(*s));
            }
        }
        Ok(RunOptions { safe_upgrade: self.safe_upgrade, autoclean: self.autoclean, skip })
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ApprovalClass {
    Apply,
    Restart,
    /// Stop, enable and disable of an ordinary service. (Critical requests have no mode: they always wait for a person.)
    Service,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ApprovalMode {
    Ask,
    Auto,
}

#[derive(Subcommand)]
enum ApprovalCmd {
    /// What is waiting, and the recent past.
    List,
    /// Approve one waiting request and run it now (through the SSH hosts file, as the MCP server would).
    Approve { id: String },
    /// Refuse one waiting request.
    Deny { id: String },
    /// Say whether a class of agent request waits for a person (ask, the default) or runs at once (auto), for a host.
    Mode { host: String, class: ApprovalClass, mode: ApprovalMode },
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the MCP server on stdio, for an AI agent. Reads are free; changes wait for approval (see `overseer approvals`).
    Mcp {
        /// The hosts the gateway may reach (written by the app's Agents panel).
        #[arg(long, env = "OVERSEER_MCP_HOSTS")]
        hosts: Option<PathBuf>,
        /// The approvals file shared with the app.
        #[arg(long, env = "OVERSEER_APPROVALS")]
        approvals: Option<PathBuf>,
    },
    /// Approvals for what agents ask for. Run on the computer that runs `overseer mcp`.
    Approvals {
        #[arg(long, env = "OVERSEER_MCP_HOSTS")]
        hosts: Option<PathBuf>,
        #[arg(long, env = "OVERSEER_APPROVALS")]
        approvals: Option<PathBuf>,
        #[command(subcommand)]
        cmd: ApprovalCmd,
    },
    /// Daemon, engine and queue state.
    Status,
    /// Schedules: preview when a draft schedule would run. Nothing is saved and nothing runs.
    Schedule {
        #[command(subcommand)]
        cmd: ScheduleCmd,
    },
    /// Read-only simulation of an update run. Takes the same run options as `apply`, so the preview matches the run.
    Plan {
        #[command(flatten)]
        run: RunFlags,
    },
    /// Read-only restart verdict (and the id to confirm a reboot with).
    Verdict,
    /// Run the update. With --packages, only those packages from the current plan.
    Apply {
        #[arg(long, num_args = 1..)]
        packages: Vec<String>,
        #[command(flatten)]
        run: RunFlags,
        /// Start it and return the job id instead of following the log.
        #[arg(long)]
        detach: bool,
    },
    /// Restart services that run old code. With --units, only those.
    Restart {
        #[arg(long, num_args = 1..)]
        units: Vec<String>,
        #[arg(long)]
        detach: bool,
    },
    /// Power the machine off after the before-restart tasks. Name the host to be sure which one you mean.
    Shutdown {
        /// This machine's own host name.
        #[arg(long)]
        host: String,
        #[arg(long)]
        yes: bool,
    },
    /// Reboot, only if the verdict still matches. Use --verdict-id from `verdict`, or --current --yes.
    Reboot {
        #[arg(long)]
        verdict_id: Option<String>,
        /// Use the verdict as it is right now (requires --yes).
        #[arg(long)]
        current: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Recent jobs, newest first.
    Jobs {
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// A job's log.
    Log {
        job: String,
        #[arg(long)]
        follow: bool,
    },
    /// Refuse new jobs (a running job continues). With --json, prints the daemon's reply (`{"kind":"done"}`).
    Hold,
    /// Accept new jobs again after `hold`. With --json, prints the daemon's reply.
    Resume,
    /// Ask the running job to stop (SIGINT, then SIGTERM; never SIGKILL). With --json, prints the daemon's reply.
    Interrupt,
    /// Services, timers, sockets and paths: list, show, journal, start, stop, restart, reload, reset-failed, enable, disable.
    /// Protected units are refused with the host's own sentence.
    Service {
        #[command(subcommand)]
        cmd: ServiceCmd,
    },
    /// What is running that a reboot or restart would interrupt, under this host's busy rules.
    Busy,
    /// The host's policy: busy rules and the tasks that run before and after a reboot.
    Policy {
        #[command(subcommand)]
        cmd: PolicyCmd,
    },
    /// This device's update settings: how every run behaves (unattended ones too) and which applications are locked at their version.
    Settings {
        #[command(subcommand)]
        cmd: SettingsCmd,
    },
    /// Add, remove, enable or disable one before-reboot or after-reboot task.
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    /// The account the daemon runs as: show it, or switch to another (an existing one, or a new dedicated one you ask for).
    Account {
        #[command(subcommand)]
        cmd: AccountCmd,
    },
    /// Who may call the daemon, besides root: show, set, add or remove users and groups. Takes effect at once.
    Access {
        #[command(subcommand)]
        cmd: AccessCmd,
    },
    /// Relay stdin/stdout to the daemon socket; used as `ssh host overseer bridge`.
    Bridge,
}

#[derive(Subcommand)]
enum AccountCmd {
    /// The account the daemon runs as, who may call it, and what it replaced.
    Show,
    /// Run the daemon as another account. Nothing is created unless you give --create. The daemon restarts a few seconds later;
    /// if it does not come back under the new account, the change is undone by itself.
    Switch {
        /// An account that already exists on this host (it is not modified).
        #[arg(long, conflicts_with = "create")]
        run_as: Option<String>,
        /// Create this dedicated system account and a group of the same name (refused if either exists).
        #[arg(long)]
        create: Option<String>,
        /// Confirm the switch.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum AccessCmd {
    /// Who may call the daemon now. With --json, prints the account document (the same shape `set`, `add` and `remove` print).
    Show,
    /// Replace both lists. Use --user/--group once per name; none at all leaves only root (refused if it would lock you out).
    Set {
        #[arg(long = "user")]
        users: Vec<String>,
        #[arg(long = "group")]
        groups: Vec<String>,
    },
    /// Allow more users or groups.
    Add {
        #[arg(long = "user")]
        users: Vec<String>,
        #[arg(long = "group")]
        groups: Vec<String>,
    },
    /// Stop allowing users or groups.
    Remove {
        #[arg(long = "user")]
        users: Vec<String>,
        #[arg(long = "group")]
        groups: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SettingsCmd {
    /// Show the settings and the locked applications.
    Show,
    /// Change settings. Only what you name changes; the rest of the policy file is left alone.
    Set {
        /// `full` (full-upgrade) or `safe` (never removes a package).
        #[arg(long, value_name = "MODE")]
        upgrade_mode: Option<String>,
        /// `all` (clean the whole cache) or `obsolete` (autoclean).
        #[arg(long, value_name = "MODE")]
        cache_clean: Option<String>,
        /// Leave this stage out of every run on this device (repeatable).
        #[arg(long, value_name = "STAGE")]
        skip: Vec<String>,
        /// Run this stage again (repeatable).
        #[arg(long, value_name = "STAGE")]
        unskip: Vec<String>,
        /// Lock this application at its installed version (repeatable).
        #[arg(long, value_name = "PACKAGE")]
        lock: Vec<String>,
        /// Release a lock (repeatable).
        #[arg(long, value_name = "PACKAGE")]
        unlock: Vec<String>,
        /// The revision you read. Default: the current one.
        #[arg(long)]
        expect_revision: Option<String>,
    },
}

#[derive(Subcommand)]
enum PolicyCmd {
    /// Show the policy (add --json for the document an editor or an agent can change and send back).
    Show,
    /// Replace the policy with a JSON document (the shape `policy show --json` prints under "policy").
    Set {
        /// A file, or `-` for stdin.
        #[arg(long)]
        file: String,
        /// The revision you read. Default: the current one (use it only if you just read the policy).
        #[arg(long)]
        expect_revision: Option<u64>,
    },
}

#[derive(Subcommand)]
enum ScheduleCmd {
    /// Show the plain-language meaning of a schedule document and its next runs. Read-only.
    Preview {
        /// The schedule document (JSON), or `-` for standard input. At most 256 KiB.
        #[arg(long)]
        file: String,
        /// How many runs to show (1 to 20).
        #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u8).range(1..=20))]
        count: u8,
        /// Start after this time: RFC 3339 (`2026-12-04T12:00:00Z`, or with an offset) or unix seconds. Default: now.
        #[arg(long)]
        from: Option<String>,
        /// The zone that `tz: "host"` stands for. Only valid for a document whose tz is "host".
        #[arg(long)]
        zone: Option<String>,
        /// Compute on this computer with its own time zone data instead of asking the daemon. Not authoritative for the server.
        #[arg(long)]
        local: bool,
        /// Fix the clock (tests only; needs --local).
        #[arg(long, hide = true)]
        now: Option<String>,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum When {
    Before,
    After,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Kind {
    WaitIdle,
    ShutdownVms,
    StopContainers,
    StartVms,
    StartContainers,
    RunHook,
}

#[derive(Subcommand)]
enum TaskCmd {
    /// Append a task. Tasks are typed actions; there is no way to give a command. Use --hook for your own script.
    Add {
        #[arg(long, value_enum)]
        when: When,
        #[arg(long, value_enum)]
        kind: Kind,
        /// Lowercase letters, digits and dashes, unique across the policy.
        #[arg(long)]
        id: String,
        #[arg(long)]
        title: String,
        /// Why this task exists. Shown in the window and read by whoever edits the policy next.
        #[arg(long, default_value = "")]
        note: String,
        /// Who is adding it, as a label ("me", "claude").
        #[arg(long, default_value = "cli")]
        source: String,
        /// Carry on if this task fails (default: a failed task stops the reboot).
        #[arg(long)]
        continue_on_failure: bool,
        /// VM or container names, comma separated. Leave out for "every running one" (stop) or "what was running before" (start).
        #[arg(long, value_delimiter = ',')]
        names: Vec<String>,
        /// Time limit for wait-idle, shutdown-vms and run-hook, in minutes.
        #[arg(long, default_value_t = 10)]
        minutes: u32,
        /// Time limit per container for stop-containers, in seconds.
        #[arg(long, default_value_t = 30)]
        seconds: u32,
        /// For run-hook: the file name in /etc/overseer/hooks/ (installed by a person, root-owned).
        #[arg(long)]
        hook: Option<String>,
    },
    Remove {
        id: String,
    },
    Enable {
        id: String,
    },
    Disable {
        id: String,
    },
}

fn show(json: bool, reply: &Reply, text: impl FnOnce(&Reply) -> String) {
    if json {
        println!("{}", serde_json::to_string_pretty(reply).unwrap_or_default());
    } else {
        print!("{}", overseer::printable(&text(reply)));
    }
}

/// The result of a command that only acknowledges: `--json` prints the daemon's reply on stdout like every other
/// command; otherwise the sentence goes to stderr, as it always has, so stdout stays empty for scripts.
fn acknowledged(json: bool, reply: &Reply, sentence: &str) {
    if json {
        println!("{}", serde_json::to_string_pretty(reply).unwrap_or_default());
    } else {
        eprintln!("{sentence}");
    }
}

async fn follow(c: &mut SocketClient, id: &JobId, json: bool) -> Result<ExitCode, CallError> {
    let mut from = 0;
    loop {
        let Reply::JobLog { chunk } = c.call(Operation::JobLog { job_id: id.clone(), from }).await? else {
            return Err(CallError::Protocol("unexpected reply".into()));
        };
        if !json {
            for line in &chunk.lines {
                println!("{}", overseer::printable(line));
            }
        }
        from = chunk.next;
        if chunk.done && chunk.lines.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let Reply::Jobs { jobs: list } = c.call(Operation::ListJobs { limit: Some(50) }).await? else {
        return Err(CallError::Protocol("unexpected reply".into()));
    };
    let state = list.iter().find(|j| &j.id == id).map(|j| j.state).unwrap_or(JobState::Failed);
    if json {
        println!("{}", serde_json::to_string_pretty(&list.iter().find(|j| &j.id == id)).unwrap_or_default());
    } else {
        eprintln!("job {id}: {state:?}");
    }
    Ok(ExitCode::from(exit_code(state) as u8))
}

async fn run_approvals(
    hosts: Option<PathBuf>,
    approvals: Option<PathBuf>,
    cmd: ApprovalCmd,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use overseer_proto::approvals as ap;
    let store = ap::Store::new(approvals.unwrap_or_else(ap::default_path));
    let now = overseer::mcp::unix_now();
    match cmd {
        ApprovalCmd::List => {
            let book = store.load(now)?;
            if book.requests.is_empty() {
                println!("no requests");
            }
            for r in book.requests.iter().rev().take(30) {
                println!(
                    "{}  {:<9} {:<12} {}  {}",
                    r.id,
                    format!("{:?}", r.state).to_lowercase(),
                    r.host,
                    r.summary,
                    if r.reason.is_empty() { String::new() } else { format!("(agent says: {:?})", r.reason) }
                );
            }
            for (h, m) in &book.modes {
                println!("mode {h}: apply {:?}, restart {:?}, service {:?}", m.apply, m.restart, m.service);
            }
        }
        ApprovalCmd::Deny { id } => {
            let r = store.decide(&id, false, "cli", now)?;
            println!("denied {} ({})", r.id, r.summary);
        }
        ApprovalCmd::Approve { id } => {
            let hosts = hosts.unwrap_or_else(|| ap::config_dir().join("mcp.json"));
            let transport = overseer::mcp::SshTransport::from_file(&hosts)?;
            let r = store.decide(&id, true, "cli", now)?;
            println!("approved {} ({}): running on {}", r.id, r.summary, r.host);
            match overseer::mcp::execute(&store, &transport, &r).await {
                Ok(Some(job)) => println!("started job {job}"),
                Ok(None) => println!("done"),
                Err(e) => {
                    eprintln!("the host did not accept it: {e}");
                    return Ok(ExitCode::from(1));
                }
            }
        }
        ApprovalCmd::Mode { host, class, mode } => {
            let c = match class {
                ApprovalClass::Apply => ap::Class::Apply,
                ApprovalClass::Restart => ap::Class::Restart,
                ApprovalClass::Service => ap::Class::Service,
            };
            let m = match mode {
                ApprovalMode::Ask => ap::Mode::Ask,
                ApprovalMode::Auto => ap::Mode::Auto,
            };
            store.set_mode(&host, c, m)?;
            println!("{host}: {c:?} requests are now {m:?}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

struct SchedulePreviewArgs {
    file: String,
    count: u8,
    from: Option<String>,
    zone: Option<String>,
    local: bool,
    now: Option<String>,
}

/// `overseer schedule preview`. With `--local` no daemon is contacted. Exit 0 if the document is valid, 1 if it has an
/// error finding (the preview is still printed).
async fn schedule_preview(socket: &std::path::Path, json: bool, a: SchedulePreviewArgs) -> Result<ExitCode, Box<dyn std::error::Error>> {
    use overseer::schedule as sch;
    use overseer_proto::schedule::preview::ScheduleTarget;
    let mut schedule = sch::read_schedule(&a.file, &mut std::io::stdin())?;
    sch::check_zone_flag(&schedule, a.zone.as_deref())?;
    if a.now.is_some() && !a.local {
        return Err("--now only applies with --local".into());
    }
    let from = a.from.as_deref().map(|t| sch::parse_time_flag("--from", t)).transpose()?;
    let preview = if a.local {
        let now = match a.now.as_deref() {
            Some(t) => sch::parse_time_flag("--now", t)?,
            None => sch::unix_now(),
        };
        sch::preview_local(&sch::local_zones(a.zone.as_deref()), &schedule, a.count, from, now)
    } else {
        // The daemon reads its own zone for "host"; --zone asks "as if the server were there", so it is written in.
        if let Some(z) = &a.zone {
            schedule.when.tz = z.clone();
        }
        let mut c = connect(socket).await.map_err(|e| format!("cannot connect to {}: {e}", socket.display()))?;
        let op =
            Operation::ScheduleDryRun { target: ScheduleTarget::Candidate { schedule: Box::new(schedule.clone()) }, count: a.count, from };
        match c.call(op).await {
            Ok(Reply::SchedulePreview { preview }) => *preview,
            Ok(_) => return Err("unexpected reply".into()),
            Err(CallError::Remote { code: ErrorCode::Invalid, message }) if message.contains("schedule_dry_run") => {
                return Err(sch::OLD_DAEMON_HINT.into());
            }
            Err(e) => return Err(e.into()),
        }
    };
    if json {
        let reply = Reply::SchedulePreview { preview: Box::new(preview.clone()) };
        println!("{}", serde_json::to_string_pretty(&reply).unwrap_or_default());
    } else {
        print!("{}", overseer::printable(&sch::render(&schedule, &preview)));
    }
    Ok(ExitCode::from(if preview.valid { 0 } else { 1 }))
}

async fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if let Cmd::Mcp { hosts, approvals } = &cli.cmd {
        use overseer_proto::approvals as ap;
        let transport = overseer::mcp::SshTransport::from_file(&hosts.clone().unwrap_or_else(|| ap::config_dir().join("mcp.json")))?;
        let server = overseer::mcp::Server::new(ap::Store::new(approvals.clone().unwrap_or_else(ap::default_path)), transport);
        overseer::mcp::serve_stdio(&server).await?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Cmd::Approvals { hosts, approvals, cmd } = cli.cmd {
        return run_approvals(hosts, approvals, cmd).await;
    }
    if let Cmd::Schedule { cmd: ScheduleCmd::Preview { file, count, from, zone, local, now } } = cli.cmd {
        return schedule_preview(&cli.socket, cli.json, SchedulePreviewArgs { file, count, from, zone, local, now }).await;
    }
    if matches!(cli.cmd, Cmd::Bridge) {
        let mut stream =
            tokio::net::UnixStream::connect(&cli.socket).await.map_err(|e| format!("cannot connect to {}: {e}", cli.socket.display()))?;
        let mut stdio = tokio::io::join(tokio::io::stdin(), tokio::io::stdout());
        tokio::io::copy_bidirectional(&mut stdio, &mut stream).await?;
        return Ok(ExitCode::SUCCESS);
    }
    let mut c = connect(&cli.socket).await.map_err(|e| format!("cannot connect to {}: {e}", cli.socket.display()))?;
    let json = cli.json;
    match cli.cmd {
        Cmd::Bridge | Cmd::Mcp { .. } | Cmd::Approvals { .. } => unreachable!(),
        Cmd::Schedule { .. } => unreachable!(),
        Cmd::Status => {
            show(
                json,
                &c.call(Operation::Status {}).await?,
                |r| if let Reply::Status { status: s } = r { status(s) } else { String::new() },
            )
        }
        Cmd::Plan { run } => {
            let options = run.options()?;
            show(
                json,
                &c.call(Operation::Plan { options }).await?,
                |r| if let Reply::Plan { doc, .. } = r { plan(doc) } else { String::new() },
            )
        }
        Cmd::Verdict => show(json, &c.call(Operation::Verdict {}).await?, |r| {
            if let Reply::Verdict { verdict_id, doc } = r { verdict(verdict_id, doc) } else { String::new() }
        }),
        Cmd::Apply { packages, run, detach } => {
            let options = run.options()?;
            if !packages.is_empty() && !options.is_default() {
                return Err(
                    "run options (--safe-upgrade, --autoclean, --skip, --no-...) apply to the whole update, not to --packages".into()
                );
            }
            let scope = if packages.is_empty() {
                ApplyScope::All {}
            } else {
                ApplyScope::Packages { names: packages.into_iter().map(PackageName::new).collect::<Result<_, _>>()? }
            };
            let Reply::Accepted { job_id } = c.call(Operation::Apply { scope, options }).await? else {
                return Err("unexpected reply".into());
            };
            return Ok(started(&mut c, job_id, detach, json).await?);
        }
        Cmd::Restart { units, detach } => {
            let units = units.into_iter().map(UnitName::new).collect::<Result<Vec<_>, _>>()?;
            let Reply::Accepted { job_id } = c.call(Operation::RestartServices { units }).await? else {
                return Err("unexpected reply".into());
            };
            return Ok(started(&mut c, job_id, detach, json).await?);
        }
        Cmd::Reboot { verdict_id, current, yes } => {
            let id = match (verdict_id, current) {
                (Some(id), false) => id,
                (None, true) if yes => {
                    let Reply::Verdict { verdict_id, doc } = c.call(Operation::Verdict {}).await? else {
                        return Err("unexpected reply".into());
                    };
                    eprint!("{}", overseer::printable(&verdict(&verdict_id, &doc)));
                    verdict_id
                }
                _ => return Err("use --verdict-id ID (from `overseer verdict`), or --current --yes".into()),
            };
            let Reply::Accepted { job_id } = c.call(Operation::Reboot { verdict_id: id }).await? else {
                return Err("unexpected reply".into());
            };
            eprintln!("reboot accepted as job {job_id}; the host will go down");
            println!("{job_id}");
        }
        Cmd::Shutdown { host, yes } => {
            if !yes {
                return Err("shutting down cannot be undone from here; pass --yes to confirm".into());
            }
            let Reply::Accepted { job_id } = c.call(Operation::Shutdown { host }).await? else { return Err("unexpected reply".into()) };
            eprintln!("shutdown accepted as job {job_id}; the host will power off");
            println!("{job_id}");
        }
        Cmd::Jobs { limit } => show(json, &c.call(Operation::ListJobs { limit: Some(limit) }).await?, |r| {
            if let Reply::Jobs { jobs: l } = r { jobs(l) } else { String::new() }
        }),
        Cmd::Log { job, follow: f } => {
            let id = JobId::new(job)?;
            if f {
                return Ok(follow(&mut c, &id, json).await?);
            }
            // A reply carries a bounded piece of the log, so read on until nothing more comes.
            let mut from = 0;
            loop {
                let Reply::JobLog { chunk } = c.call(Operation::JobLog { job_id: id.clone(), from }).await? else {
                    return Err("unexpected reply".into());
                };
                if json {
                    println!("{}", serde_json::to_string(&Reply::JobLog { chunk: chunk.clone() }).unwrap_or_default());
                } else {
                    for l in &chunk.lines {
                        println!("{}", overseer::printable(l));
                    }
                }
                if chunk.lines.is_empty() {
                    break;
                }
                from = chunk.next;
            }
        }
        Cmd::Service { cmd } => return service(&mut c, json, cmd).await,
        Cmd::Busy => show(json, &c.call(Operation::Busy {}).await?, |r| {
            if let Reply::Busy { items, blocking, .. } = r { busy(items, *blocking) } else { String::new() }
        }),
        Cmd::Settings { cmd: SettingsCmd::Show } => show(json, &c.call(Operation::GetUpdateSettings {}).await?, |r| {
            if let Reply::UpdateSettings { info } = r { overseer::settings(info) } else { String::new() }
        }),
        Cmd::Settings { cmd: SettingsCmd::Set { upgrade_mode, cache_clean, skip, unskip, lock, unlock, expect_revision } } => {
            let Reply::UpdateSettings { info } = c.call(Operation::GetUpdateSettings {}).await? else {
                return Err("unexpected reply".into());
            };
            let mut s = info.managed.clone();
            if let Some(m) = upgrade_mode {
                s.upgrade_mode = overseer_proto::UpgradeMode::parse(&m).ok_or("--upgrade-mode must be full or safe")?;
            }
            if let Some(m) = cache_clean {
                s.cache_clean = overseer_proto::CacheClean::parse(&m).ok_or("--cache-clean must be all or obsolete")?;
            }
            let stage = |n: &str| {
                SkipStage::parse(n).ok_or_else(|| {
                    format!(
                        "unknown stage {n:?}; the stages that can be skipped are {}",
                        SkipStage::ALL.iter().map(|s| s.name()).collect::<Vec<_>>().join(", ")
                    )
                })
            };
            for n in &skip {
                let st = stage(n)?;
                if !s.skip.contains(&st) {
                    s.skip.push(st);
                }
            }
            for n in &unskip {
                let st = stage(n)?;
                s.skip.retain(|x| *x != st);
            }
            for n in lock {
                let package = PackageName::new(n)?;
                if !s.locks.iter().any(|l| l.package == package) {
                    s.locks.push(overseer_proto::PackageLock { package, version: None, since: None });
                }
            }
            for n in unlock {
                let package = PackageName::new(n)?;
                s.locks.retain(|l| l.package != package);
            }
            let op = Operation::SetUpdateSettings { expect_revision: expect_revision.unwrap_or(info.revision), settings: s };
            op.check_limits()?;
            show(
                json,
                &c.call(op).await?,
                |r| if let Reply::UpdateSettings { info } = r { overseer::settings(info) } else { String::new() },
            );
        }
        Cmd::Policy { cmd: PolicyCmd::Show } => show(json, &c.call(Operation::GetPolicy {}).await?, |r| {
            if let Reply::Policy { revision, policy: p, hooks, problems } = r {
                policy(*revision, p, hooks, problems)
            } else {
                String::new()
            }
        }),
        Cmd::Policy { cmd: PolicyCmd::Set { file, expect_revision } } => {
            let text = if file == "-" { std::io::read_to_string(std::io::stdin())? } else { std::fs::read_to_string(&file)? };
            // Accept either a bare policy or the whole `policy show --json` reply.
            let value: serde_json::Value = serde_json::from_str(&text)?;
            let doc = value.get("policy").cloned().unwrap_or(value);
            let new: Policy = serde_json::from_value(doc)?;
            let expect = match expect_revision {
                Some(r) => r,
                None => {
                    let Reply::Policy { revision, .. } = c.call(Operation::GetPolicy {}).await? else {
                        return Err("unexpected reply".into());
                    };
                    revision
                }
            };
            let reply = c.call(Operation::SetPolicy { expect_revision: expect, policy: new }).await?;
            show(json, &reply, |r| {
                if let Reply::Policy { revision, policy: p, hooks, problems } = r {
                    policy(*revision, p, hooks, problems)
                } else {
                    String::new()
                }
            });
        }
        Cmd::Task { cmd } => {
            let Reply::Policy { revision, policy: mut p, .. } = c.call(Operation::GetPolicy {}).await? else {
                return Err("unexpected reply".into());
            };
            match cmd {
                TaskCmd::Add { when, kind, id, title, note, source, continue_on_failure, names, minutes, seconds, hook } => {
                    let action = match kind {
                        Kind::WaitIdle => TaskKind::WaitIdle { max_minutes: minutes },
                        Kind::ShutdownVms => TaskKind::ShutdownVms { names, timeout_minutes: minutes },
                        Kind::StopContainers => TaskKind::StopContainers { names, timeout_secs: seconds },
                        Kind::StartVms => TaskKind::StartVms { names },
                        Kind::StartContainers => TaskKind::StartContainers { names },
                        Kind::RunHook => TaskKind::RunHook { name: hook.ok_or("run-hook needs --hook NAME")?, timeout_minutes: minutes },
                    };
                    let t = Task {
                        id,
                        title,
                        note,
                        enabled: true,
                        on_failure: if continue_on_failure { OnFailure::Continue } else { OnFailure::Stop },
                        action,
                        source,
                        added_by: String::new(),
                        added_at: 0,
                    };
                    match when {
                        When::Before => p.before_reboot.push(t),
                        When::After => p.after_reboot.push(t),
                    }
                }
                TaskCmd::Remove { id } => {
                    let n = p.before_reboot.len() + p.after_reboot.len();
                    p.before_reboot.retain(|t| t.id != id);
                    p.after_reboot.retain(|t| t.id != id);
                    if p.before_reboot.len() + p.after_reboot.len() == n {
                        return Err(format!("there is no task {id:?}").into());
                    }
                }
                TaskCmd::Enable { id } => set_enabled(&mut p, &id, true)?,
                TaskCmd::Disable { id } => set_enabled(&mut p, &id, false)?,
            }
            let reply = c.call(Operation::SetPolicy { expect_revision: revision, policy: p }).await?;
            show(json, &reply, |r| {
                if let Reply::Policy { revision, policy: p, hooks, problems } = r {
                    policy(*revision, p, hooks, problems)
                } else {
                    String::new()
                }
            });
        }
        Cmd::Account { cmd } => match cmd {
            AccountCmd::Show => {
                let Reply::Status { status } = c.call(Operation::Status {}).await? else { return Err("unexpected reply".into()) };
                let Some(a) = status.account else { return Err("this daemon does not report its account".into()) };
                show(json, &Reply::Account { account: a }, |r| {
                    if let Reply::Account { account: a } = r { overseer::account(a) } else { String::new() }
                });
            }
            AccountCmd::Switch { run_as, create, yes } => {
                let account = match (run_as, create) {
                    (Some(user), None) => overseer_proto::AccountSpec::Existing { user },
                    (None, Some(name)) => overseer_proto::AccountSpec::Create { name },
                    _ => return Err("give exactly one of --run-as USER or --create NAME".into()),
                };
                if !yes {
                    return Err(format!(
                        "this restarts the daemon as '{}'{}; add --yes to confirm",
                        account.name(),
                        if matches!(account, overseer_proto::AccountSpec::Create { .. }) {
                            " and creates that account and a group of the same name"
                        } else {
                            ""
                        }
                    )
                    .into());
                }
                let r = c.call(Operation::SetAccount { account }).await?;
                show(json, &r, |r| match r {
                    Reply::Switching { user, restart_in_secs } => format!(
                        "switching: the daemon restarts as {user} in {restart_in_secs} s. Reconnect then; if it does not come back, the change is undone and `overseer account show` says so.\n"
                    ),
                    _ => String::new(),
                });
            }
        },
        Cmd::Access { cmd } => {
            let Reply::Status { status } = c.call(Operation::Status {}).await? else { return Err("unexpected reply".into()) };
            let Some(a) = &status.account else { return Err("this daemon does not report who may call it".into()) };
            let (cur_u, cur_g) = (a.allowed_users.clone(), a.allowed_groups.clone());
            let (users, groups) = match cmd {
                AccessCmd::Show => {
                    if json {
                        // The same document `access set|add|remove --json` and `account show --json` print.
                        let account = status.account.ok_or("this daemon does not report who may call it")?;
                        println!("{}", serde_json::to_string_pretty(&Reply::Account { account }).unwrap_or_default());
                    } else {
                        let who: Vec<String> = cur_u.iter().cloned().chain(cur_g.iter().map(|g| format!("group {g}"))).collect();
                        println!("may call it: root{}", if who.is_empty() { String::new() } else { format!(", {}", who.join(", ")) });
                    }
                    return Ok(ExitCode::SUCCESS);
                }
                AccessCmd::Set { users, groups } => (users, groups),
                AccessCmd::Add { users, groups } => overseer::adjusted_access((&cur_u, &cur_g), (&users, &groups), (&[], &[])),
                AccessCmd::Remove { users, groups } => overseer::adjusted_access((&cur_u, &cur_g), (&[], &[]), (&users, &groups)),
            };
            let r = c.call(Operation::SetAccess { users, groups }).await?;
            show(json, &r, |r| if let Reply::Account { account: a } = r { overseer::account(a) } else { String::new() });
        }
        Cmd::Hold => {
            let r = c.call(Operation::Hold {}).await?;
            acknowledged(json, &r, "queue held");
        }
        Cmd::Resume => {
            let r = c.call(Operation::Resume {}).await?;
            acknowledged(json, &r, "queue resumed");
        }
        Cmd::Interrupt => {
            let r = c.call(Operation::Interrupt {}).await?;
            acknowledged(json, &r, "interrupt requested");
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn set_enabled(p: &mut Policy, id: &str, on: bool) -> Result<(), String> {
    match p.before_reboot.iter_mut().chain(p.after_reboot.iter_mut()).find(|t| t.id == id) {
        Some(t) => {
            t.enabled = on;
            Ok(())
        }
        None => Err(format!("there is no task {id:?}")),
    }
}

/// The daemon's status, for the features it reports.
async fn daemon_status(c: &mut SocketClient) -> Result<overseer_proto::StatusInfo, Box<dyn std::error::Error>> {
    match c.call(Operation::Status {}).await? {
        Reply::Status { status } => Ok(status),
        _ => Err("unexpected reply".into()),
    }
}

async fn read_unit(c: &mut SocketClient, unit: &ControllableUnit) -> Result<Reply, Box<dyn std::error::Error>> {
    Ok(c.call(Operation::ReadUnit { unit: unit.clone() }).await?)
}

/// `service ...`: the reads print the daemon's rows; an action asks the host what it would accept first, prints the host's own
/// sentence when it would not, and otherwise runs the job like every other command.
async fn service(c: &mut SocketClient, json: bool, cmd: ServiceCmd) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if let Some(call) = cmd.action() {
        let (action, args) = (call.action, call);
        let unit = ControllableUnit::new(args.unit.to_string())?;
        if matches!(action, ServiceAction::Reload | ServiceAction::ResetFailed | ServiceAction::EnableNow | ServiceAction::DisableNow)
            && !overseer::has_feature(&daemon_status(c).await?, "services/2")
        {
            return Err(overseer::old_daemon("services/2").into());
        }
        // What the host would accept, from the same function that enforces it. An older daemon sends no answer: its own refusal stands.
        if let Reply::Unit { unit: info } = read_unit(c, &unit).await? {
            if let Some(sentence) = overseer::service_refusal(&info, action) {
                return Err(sentence.into());
            }
            if let Some(care) = overseer::service_care(&info, action) {
                eprintln!("caution: {care}");
                confirm(&care, args.yes)?;
                if overseer::service_is_guarded_restart(&info, action) {
                    eprintln!("note: if this connection drops, the restart carries on at the host and the safety timer still applies.");
                }
            }
        }
        let op = Operation::ServiceControl { unit, action };
        let Reply::Accepted { job_id } = c.call(op).await? else { return Err("unexpected reply".into()) };
        return Ok(started(c, job_id, args.detach, json).await?);
    }
    match cmd {
        ServiceCmd::List(a) => {
            if !overseer::has_feature(&daemon_status(c).await?, "services/1") {
                return Err(overseer::old_daemon("services/1").into());
            }
            let kinds = a
                .kinds
                .iter()
                .map(|k| match k {
                    KindArg::Service => overseer_proto::UnitKind::Service,
                    KindArg::Timer => overseer_proto::UnitKind::Timer,
                    KindArg::Socket => overseer_proto::UnitKind::Socket,
                    KindArg::Path => overseer_proto::UnitKind::Path,
                })
                .collect();
            let state = match a.state {
                StateArg::All => overseer_proto::services::StateFilter::All,
                StateArg::Running => overseer_proto::services::StateFilter::Running,
                StateArg::Active => overseer_proto::services::StateFilter::Active,
                StateArg::Failed => overseer_proto::services::StateFilter::Failed,
                StateArg::Stopped => overseer_proto::services::StateFilter::Inactive,
            };
            let enablement = a.enabled.map(|e| match e {
                EnabledArg::Enabled => overseer_proto::services::EnableFilter::Enabled,
                EnabledArg::Disabled => overseer_proto::services::EnableFilter::Disabled,
                EnabledArg::Masked => overseer_proto::services::EnableFilter::Masked,
                EnabledArg::Static => overseer_proto::services::EnableFilter::Static,
            });
            let filter = UnitFilter {
                kinds,
                state,
                enablement,
                query: a.search.unwrap_or_default(),
                needs_restart: a.needs_restart,
                restart_flags: false,
                overridden: a.overridden,
                protected: a.protected,
                limit: a.limit.unwrap_or(0),
            };
            let op = Operation::ListUnits { filter: filter.clone() };
            op.check_limits()?;
            let words = match filter.describe().strip_prefix("list units") {
                Some(rest) if !rest.is_empty() => format!("  -  filter:{rest}"),
                _ => String::new(),
            };
            show(json, &c.call(op).await?, |r| match r {
                Reply::Units { units, total, truncated, notes, taken_at } => {
                    overseer::units(units, *total, *truncated, notes, *taken_at, &words)
                }
                _ => String::new(),
            });
        }
        ServiceCmd::Show { unit, journal, errors } => {
            let unit = ControllableUnit::new(unit)?;
            let reply = read_unit(c, &unit).await?;
            let journal_reply = match journal {
                Some(lines) => Some(journal_of(c, &unit, lines, errors).await?),
                None => None,
            };
            if json {
                let value = match &journal_reply {
                    Some(j) => serde_json::json!({ "unit": reply, "journal": j }),
                    None => serde_json::to_value(&reply)?,
                };
                println!("{}", serde_json::to_string_pretty(&value).unwrap_or_default());
            } else {
                if let Reply::Unit { unit: info } = &reply {
                    print!("{}", overseer::printable(&overseer::unit_detail(info)));
                }
                if let Some(Reply::Journal { lines, truncated, .. }) = &journal_reply {
                    println!("\njournal:");
                    print!("{}", overseer::printable(&overseer::journal(lines, *truncated)));
                }
            }
        }
        ServiceCmd::Journal { unit, lines, errors } => {
            let unit = ControllableUnit::new(unit)?;
            let reply = journal_of(c, &unit, lines.unwrap_or(0), errors).await?;
            show(json, &reply, |r| match r {
                Reply::Journal { lines, truncated, .. } => overseer::journal(lines, *truncated),
                _ => String::new(),
            });
        }
        ServiceCmd::Override { cmd } => override_edit(c, json, cmd).await?,
        ServiceCmd::Protect { cmd } => protect_rules(c, json, cmd).await?,
        _ => unreachable!("the actions were handled above"),
    }
    Ok(ExitCode::SUCCESS)
}

/// Ask a person before a change that needs care: nothing happens without `--yes` or a yes at the prompt, and with no terminal
/// to ask on it says so in one plain sentence. No phrase is typed anywhere.
fn confirm(text: &str, yes: bool) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{IsTerminal, Write};
    if yes {
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        return Err(format!("{text} There is no terminal to ask on: run it again with --yes to go ahead.").into());
    }
    eprint!("Continue? [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    if !matches!(answer.trim(), "y" | "Y" | "yes" | "Yes") {
        return Err("nothing was done".into());
    }
    Ok(())
}

/// `service override set|remove`: what the host would accept first (its own sentence when not), then the shared confirmation.
async fn override_edit(c: &mut SocketClient, json: bool, cmd: OverrideCmd) -> Result<(), Box<dyn std::error::Error>> {
    use overseer_proto::services::{ActionKey, Params, confirmation, settings_words};
    let (unit, key, yes) = match &cmd {
        OverrideCmd::Set { unit, yes, .. } => (unit.clone(), ActionKey::OverrideSet, *yes),
        OverrideCmd::Remove { unit, yes } => (unit.clone(), ActionKey::OverrideRemove, *yes),
    };
    let unit = ControllableUnit::new(unit)?;
    // Mutations of this kind exist on every daemon; the guarded/critical rules are the host's own (services/3).
    if let Reply::Unit { unit: info } = read_unit(c, &unit).await? {
        if let Some(sentence) = overseer::action_refusal(&info, key, true) {
            return Err(sentence.into());
        }
        if !info.editable && !info.edit_note.is_empty() {
            return Err(info.edit_note.clone().into());
        }
    }
    let op = match cmd {
        OverrideCmd::Set { settings, .. } => {
            let parsed = settings.iter().map(|t| overseer_proto::UnitSetting::parse(t)).collect::<Result<Vec<_>, _>>()?;
            let op = Operation::SetOverride { unit: unit.clone(), settings: parsed.clone() };
            op.check_limits()?;
            let words: Vec<(String, String, String)> =
                parsed.iter().map(|s| (s.section.name().to_string(), s.key.clone(), s.value.clone())).collect();
            let text = confirmation("override_set", &Params::new().with("unit", unit.as_str()).with("settings", settings_words(&words)));
            eprintln!("{text}");
            confirm(&text, yes)?;
            op
        }
        OverrideCmd::Remove { .. } => {
            let text = confirmation("override_remove", &Params::new().with("unit", unit.as_str()));
            eprintln!("{text}");
            confirm(&text, yes)?;
            Operation::RemoveOverride { unit: unit.clone() }
        }
    };
    let reply = c.call(op).await?;
    show(json, &reply, |r| match r {
        Reply::Unit { unit: info } => overseer::printable(&overseer::unit_detail(info)),
        _ => String::new(),
    });
    Ok(())
}

/// `service protect list|add|remove`: the owner's rules are part of the saved policy, edited with its revision check.
async fn protect_rules(c: &mut SocketClient, json: bool, cmd: ProtectCmd) -> Result<(), Box<dyn std::error::Error>> {
    use overseer_proto::{ProtectRule, ProtectionLevel};
    if !overseer::has_feature(&daemon_status(c).await?, "services/3") {
        return Err(overseer::old_daemon("services/3").into());
    }
    let Reply::Policy { revision, policy: mut p, hooks, problems } = c.call(Operation::GetPolicy {}).await? else {
        return Err("unexpected reply".into());
    };
    let changed = match cmd {
        ProtectCmd::List => {
            show(json, &Reply::Policy { revision, policy: p.clone(), hooks, problems }, |r| match r {
                Reply::Policy { policy: p, .. } => overseer::protect_rules(p),
                _ => String::new(),
            });
            return Ok(());
        }
        ProtectCmd::Add { pattern, level, why } => {
            let level = match level {
                LevelArg::Blocked => ProtectionLevel::Blocked,
                LevelArg::Guarded => ProtectionLevel::Guarded,
                LevelArg::Warn => ProtectionLevel::Warn,
            };
            let rule = ProtectRule { pattern: pattern.clone(), level, why: why.unwrap_or_default() };
            match p.services.protect.iter_mut().find(|r| r.pattern.eq_ignore_ascii_case(&pattern)) {
                Some(existing) => *existing = rule,
                None => p.services.protect.push(rule),
            }
            true
        }
        ProtectCmd::Remove { pattern } => {
            let n = p.services.protect.len();
            p.services.protect.retain(|r| !r.pattern.eq_ignore_ascii_case(&pattern));
            if p.services.protect.len() == n {
                return Err(format!("there is no protection rule for {pattern:?}").into());
            }
            true
        }
    };
    debug_assert!(changed);
    let reply = c.call(Operation::SetPolicy { expect_revision: revision, policy: p }).await?;
    show(json, &reply, |r| match r {
        Reply::Policy { policy: p, .. } => overseer::protect_rules(p),
        _ => String::new(),
    });
    Ok(())
}

async fn journal_of(
    c: &mut SocketClient,
    unit: &ControllableUnit,
    lines: u16,
    errors_only: bool,
) -> Result<Reply, Box<dyn std::error::Error>> {
    if !overseer::has_feature(&daemon_status(c).await?, "services/1") {
        return Err(overseer::old_daemon("services/1").into());
    }
    let op = Operation::ReadJournal { unit: unit.clone(), lines, errors_only };
    op.check_limits()?;
    Ok(c.call(op).await?)
}

async fn started(c: &mut SocketClient, id: JobId, detach: bool, json: bool) -> Result<ExitCode, CallError> {
    if detach {
        println!("{id}");
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("job {id} started");
    follow(c, &id, json).await
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::from_arg_matches(&command().get_matches()).unwrap_or_else(|e| e.exit());
    match run(cli).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("overseer: {e}");
            ExitCode::from(1)
        }
    }
}

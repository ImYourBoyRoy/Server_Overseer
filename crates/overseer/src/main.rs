use clap::{Parser, Subcommand};
use overseer::{SocketClient, busy, connect, exit_code, jobs, plan, policy, status, verdict};
use overseer_proto::client::CallError;
use overseer_proto::{
    ApplyScope, ControllableUnit, JobId, JobState, OnFailure, Operation, PackageName, Policy, Reply, ServiceAction, Task, TaskKind,
    UnitName,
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

#[derive(Clone, Copy, clap::ValueEnum)]
enum Act {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

impl From<Act> for ServiceAction {
    fn from(a: Act) -> Self {
        match a {
            Act::Start => ServiceAction::Start,
            Act::Stop => ServiceAction::Stop,
            Act::Restart => ServiceAction::Restart,
            Act::Enable => ServiceAction::Enable,
            Act::Disable => ServiceAction::Disable,
        }
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ApprovalClass {
    Apply,
    Restart,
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
    /// Read-only simulation of an update run.
    Plan,
    /// Read-only restart verdict (and the id to confirm a reboot with).
    Verdict,
    /// Run the update. With --packages, only those packages from the current plan.
    Apply {
        #[arg(long, num_args = 1..)]
        packages: Vec<String>,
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
    /// Refuse new jobs (a running job continues).
    Hold,
    Resume,
    /// Ask the running job to stop (SIGINT, then SIGTERM; never SIGKILL).
    Interrupt,
    /// Start, stop, restart, enable or disable one service or timer (protected units are refused).
    Service {
        #[arg(value_enum)]
        action: Act,
        unit: String,
        #[arg(long)]
        detach: bool,
    },
    /// What is running that a reboot or restart would interrupt, under this host's busy rules.
    Busy,
    /// The host's policy: busy rules and the tasks that run before and after a reboot.
    Policy {
        #[command(subcommand)]
        cmd: PolicyCmd,
    },
    /// Add, remove, enable or disable one before-reboot or after-reboot task.
    Task {
        #[command(subcommand)]
        cmd: TaskCmd,
    },
    /// Relay stdin/stdout to the daemon socket; used as `ssh host overseer bridge`.
    Bridge,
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
        print!("{}", text(reply));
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
                println!("{line}");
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
                println!("mode {h}: apply {:?}, restart {:?}", m.apply, m.restart);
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
        Cmd::Status => {
            show(
                json,
                &c.call(Operation::Status {}).await?,
                |r| if let Reply::Status { status: s } = r { status(s) } else { String::new() },
            )
        }
        Cmd::Plan => {
            show(json, &c.call(Operation::Plan {}).await?, |r| if let Reply::Plan { doc, .. } = r { plan(doc) } else { String::new() })
        }
        Cmd::Verdict => show(json, &c.call(Operation::Verdict {}).await?, |r| {
            if let Reply::Verdict { verdict_id, doc } = r { verdict(verdict_id, doc) } else { String::new() }
        }),
        Cmd::Apply { packages, detach } => {
            let scope = if packages.is_empty() {
                ApplyScope::All {}
            } else {
                ApplyScope::Packages { names: packages.into_iter().map(PackageName::new).collect::<Result<_, _>>()? }
            };
            let Reply::Accepted { job_id } = c.call(Operation::Apply { scope }).await? else { return Err("unexpected reply".into()) };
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
                    eprint!("{}", verdict(&verdict_id, &doc));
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
            let Reply::JobLog { chunk } = c.call(Operation::JobLog { job_id: id, from: 0 }).await? else {
                return Err("unexpected reply".into());
            };
            for l in chunk.lines {
                println!("{l}");
            }
        }
        Cmd::Service { action, unit, detach } => {
            let op = Operation::ServiceControl { unit: ControllableUnit::new(unit)?, action: action.into() };
            let Reply::Accepted { job_id } = c.call(op).await? else { return Err("unexpected reply".into()) };
            return Ok(started(&mut c, job_id, detach, json).await?);
        }
        Cmd::Busy => show(json, &c.call(Operation::Busy {}).await?, |r| {
            if let Reply::Busy { items, blocking, .. } = r { busy(items, *blocking) } else { String::new() }
        }),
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
        Cmd::Hold => {
            c.call(Operation::Hold {}).await?;
            eprintln!("queue held");
        }
        Cmd::Resume => {
            c.call(Operation::Resume {}).await?;
            eprintln!("queue resumed");
        }
        Cmd::Interrupt => {
            c.call(Operation::Interrupt {}).await?;
            eprintln!("interrupt requested");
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
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(e) => {
            eprintln!("overseer: {e}");
            ExitCode::from(1)
        }
    }
}

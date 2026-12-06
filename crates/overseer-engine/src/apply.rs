//! The maintenance run: previews each stage, applies it, audits the result (port of `apply.py` and the apply half of
//! `cli.py`). This is stage E2 of `docs/ENGINE_PORT.md`.
//!
//! The run is unattended: the daemon always asked the reference for `--yes`, so there is no prompt to answer, and every
//! "Apply this plan?" is answered yes after the plan has been checked against the policy. What it never does:
//!
//! * reboot, or restart a service (it reports the verdict; acting on it is a separate operation);
//! * remove a package the policy protects, or install one it forbids or limits (the guard runs on the simulated plan
//!   before anything is applied, and a violation stops the run);
//! * SIGKILL `apt-get`, `dpkg` or `snap`: an interrupt is SIGINT, then SIGTERM, both sent by the caller through the
//!   process group [`Control`] was told about.
//!
//! Every command is named in this file. The only inputs from outside are the policy, the options and what the tools
//! print, and tool output is untrusted data: it is parsed, logged and compared, never run.

use crate::apt::{AptAction, changes_system, dpkg_compare, held_packages, installed_packages};
use crate::guard::{Violation, check_plan};
use crate::health::{FirmwareState, KernelState, dkms_check, firmware_state, gpu_findings, gpu_state, kernel_state, service_states};
use crate::host::{ApplyHost, Control, clean_line};
use crate::logs::{self, LogFile};
use crate::policy::{Policy, STAGES};
use crate::probe::{self, SnapState};
use crate::pyutil::splitlines;
use crate::verdict::{ACTION_REBOOT, RestartAdvice, collect_advice_with};
use crate::{ENGINE_VERSION, EXIT_OK, EXIT_POLICY, lock, utc_timestamp};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Steps a run goes through, as the log numbers them.
pub const STEPS: usize = 13;
/// A run that finished but one or more stages reported a problem.
pub const EXIT_STAGE: i32 = 4;
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
/// Another maintenance run holds the lock (`EX_TEMPFAIL`).
pub const EXIT_LOCKED: i32 = 75;
pub const EXIT_INTERRUPTED: i32 = 130;

const LOCK_POLL: Duration = Duration::from_secs(15);
const SERVICE_SETTLE_SECONDS: u64 = 30; // a restarted service may need a moment before it reports active
const SERVICE_POLL: Duration = Duration::from_secs(2);
const MIN_APT: &str = "2.1.10"; // apt-get --error-on=any
const ROW_CAP: usize = 20;

/// Who owns an apt or dpkg lock right now (`fuser` names the process).
pub const LOCK_FILES: [&str; 4] =
    ["/var/lib/dpkg/lock-frontend", "/var/lib/dpkg/lock", "/var/cache/apt/archives/lock", "/var/lib/apt/lists/lock"];

const APT_YES: [&str; 5] = ["-y", "-o", "Dpkg::Options::=--force-confdef", "-o", "Dpkg::Options::=--force-confold"];
const DPKG_YES: [&str; 2] = ["--force-confdef", "--force-confold"];

/// What a run does. The defaults are what `update-clean --yes` did: a full-upgrade, every stage, the whole download
/// cache cleared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOptions {
    /// `full-upgrade` (true) or `upgrade --with-new-pkgs` (false, which never removes a package).
    pub full: bool,
    /// `apt-get clean` (true) or `autoclean`.
    pub clean_all_cache: bool,
    /// Stages to leave out, besides the ones the policy skips.
    pub skip: Vec<String>,
    /// The single-instance lock; shared with the Python tool so the two exclude each other.
    pub lock_path: PathBuf,
    /// Where the private log, its summary and `last-run.json` go. `None`: the caller keeps the output itself.
    pub log_dir: Option<PathBuf>,
}

impl Default for ApplyOptions {
    fn default() -> Self {
        Self {
            full: true,
            clean_all_cache: true,
            skip: vec![],
            lock_path: PathBuf::from(lock::DEFAULT_LOCK),
            log_dir: Some(PathBuf::from(logs::DEFAULT_LOG_DIR)),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    /// 0 done, 4 done with problems, 3 the policy stopped it, 1 a command failed, 2 it could not start,
    /// 75 another run is active, 130 interrupted (the reference's codes).
    pub exit_code: i32,
    /// Why it stopped, in plain language; `None` when it ran to the end (problems are in the summary).
    pub error: Option<String>,
    /// The record of the run, the document `last-run.json` holds.
    pub summary: Value,
    /// The private log file, when one was written.
    pub log_path: Option<PathBuf>,
}

impl ApplyOutcome {
    pub fn interrupted(&self) -> bool {
        self.exit_code == EXIT_INTERRUPTED
    }

    /// The problems a finished run reported (empty for a run that stopped for another reason).
    pub fn problems(&self) -> Vec<String> {
        self.summary["problems"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(String::from)).collect()).unwrap_or_default()
    }

    /// One plain sentence for a job record: why the job did not end well.
    pub fn failure_note(&self) -> String {
        if let Some(e) = &self.error {
            return e.lines().next().unwrap_or(e).chars().take(300).collect();
        }
        let problems = self.problems();
        match problems.as_slice() {
            [] => format!("the run ended with status {}", self.exit_code),
            [one] => format!("finished with a problem: {one}"),
            [first, rest @ ..] => format!("finished with {} problems; first: {first} (and {} more)", rest.len() + 1, rest.len()),
        }
    }
}

/// Why a run stopped before the end. Each maps to an exit code of the reference.
#[derive(Debug)]
enum Stop {
    /// The policy blocks the run (3).
    Policy(String),
    /// A command or probe failed (1).
    Stage(String),
    /// Another run holds the lock (75).
    Locked(String),
    /// It could not even start (2).
    Usage(String),
    /// Interrupted (130).
    Interrupted,
}

impl Stop {
    fn code(&self) -> i32 {
        match self {
            Stop::Policy(_) => EXIT_POLICY,
            Stop::Stage(_) => EXIT_ERROR,
            Stop::Locked(_) => EXIT_LOCKED,
            Stop::Usage(_) => EXIT_USAGE,
            Stop::Interrupted => EXIT_INTERRUPTED,
        }
    }

    fn message(&self) -> String {
        match self {
            Stop::Policy(m) | Stop::Stage(m) | Stop::Locked(m) | Stop::Usage(m) => m.clone(),
            Stop::Interrupted => "interrupted".into(),
        }
    }
}

type R<T> = Result<T, Stop>;

fn stage(e: crate::EngineError) -> Stop {
    Stop::Stage(e.to_string())
}

/// Where lines of the run go: to the caller (the job log) and, in full, to the private log file.
struct Log<'a> {
    sink: &'a mut dyn FnMut(&str),
    file: Option<LogFile>,
}

impl Log<'_> {
    fn info(&mut self, text: &str) {
        (self.sink)(text);
        if let Some(f) = &mut self.file {
            f.line(text);
        }
    }

    /// To the private log only: raw detail that would only clutter the job log.
    fn detail(&mut self, text: &str) {
        if let Some(f) = &mut self.file {
            for line in splitlines(text) {
                f.line(line);
            }
        }
    }
}

/// The environment of apt and dpkg. Unattended, every known source of a dialog is switched off.
fn apt_env(policy: &Policy) -> Vec<(&'static str, &'static str)> {
    let mut env = vec![
        ("DEBIAN_FRONTEND", "noninteractive"), // debconf never asks
        ("APT_LISTCHANGES_FRONTEND", "none"),  // no changelog pager
        ("APT_LISTBUGS_FRONTEND", "none"),
        ("UCF_FORCE_CONFFOLD", "1"), // ucf keeps the existing config file
    ];
    if policy.needrestart_mode() == "auto" {
        env.push(("NEEDRESTART_MODE", "a")); // the apt hook restarts services itself
    } else {
        // Suspend the hook entirely: no dialog and no surprise restart of docker or libvirt in the middle of a run.
        // The restart check at the end reports what needs it.
        env.push(("NEEDRESTART_MODE", "l"));
        env.push(("NEEDRESTART_SUSPEND", "1"));
    }
    env
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn count_kinds(actions: &[AptAction], kinds: &[&str]) -> usize {
    actions.iter().filter(|a| kinds.contains(&a.kind.as_str())).count()
}

fn names(items: &[String]) -> Vec<&str> {
    items.iter().map(String::as_str).collect()
}

/// A policy file that someone else can write cannot be trusted by a root run: every rule only restricts what is done,
/// so a tampered file cannot run code, but it can switch the guards off.
pub fn insecure_reason(path: &str) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path).ok()?;
    let euid = nix::unistd::geteuid().as_raw();
    if meta.uid() != 0 && meta.uid() != euid {
        return Some(format!("it is owned by uid {}", meta.uid()));
    }
    if meta.mode() & 0o002 != 0 {
        return Some("it is writable by everyone".into());
    }
    None
}

struct Run<'a> {
    host: &'a dyn ApplyHost,
    policy: &'a Policy,
    opts: &'a ApplyOptions,
    ctl: &'a dyn Control,
    log: Log<'a>,
    env: Vec<(&'static str, &'static str)>,
    step: usize,
    problems: Vec<String>,
    /// What the run changed, in the order it happened.
    changes: Vec<(String, usize)>,
    reboot_reasons: Vec<String>,
    reboot_required: bool,
    reboot_packages: Vec<String>,
    restart_services: Vec<String>,
    firmware_pending: Vec<String>,
    services_before: Vec<(String, String)>,
    gpus_before: Option<usize>,
    kernel: Option<KernelState>,
    advice: Option<RestartAdvice>,
    preflight: Vec<String>,
    log_path: Option<PathBuf>,
}

impl<'a> Run<'a> {
    fn skipped(&self, stage: &str) -> bool {
        self.opts.skip.iter().any(|s| s == stage) || self.policy.skip_stages.contains(stage)
    }

    fn check(&self) -> R<()> {
        if self.ctl.cancelled() { Err(Stop::Interrupted) } else { Ok(()) }
    }

    // ---- presentation: every line the run prints goes through these

    fn ok(&mut self, text: &str) {
        self.log.info(&format!("   + {text}"));
    }
    fn note(&mut self, text: &str) {
        self.log.info(&format!("   - {text}"));
    }
    fn warn(&mut self, text: &str) {
        self.log.info(&format!("   ! {text}"));
    }
    fn fail(&mut self, text: &str) {
        self.log.info(&format!("   x {text}"));
    }
    fn problem(&mut self, text: String) {
        self.warn(&text);
        self.problems.push(text);
    }

    /// Unattended, the displayed plan is approved on the spot (and the log says so).
    fn confirm(&mut self, prompt: &str) -> bool {
        self.log.info(&format!("   ? {prompt} y (unattended)"));
        true
    }

    fn begin_step(&mut self, title: &str) {
        self.step += 1;
        self.log.info("");
        self.log.info(&format!(" | {}/{STEPS}  {title}", self.step));
    }

    /// Items packed into lines, capped for the job log; the private log keeps every one.
    fn show_list(&mut self, items: &[String]) {
        self.log.detail(&items.join("\n"));
        let mut line = String::from("  ");
        for item in items.iter().take(ROW_CAP) {
            if line.len() + item.len() + 2 > 100 && !line.trim().is_empty() {
                self.log.info(&format!("   {}", line.trim_end()));
                line = String::from("  ");
            }
            line.push_str(&format!(" {item} "));
        }
        if !line.trim().is_empty() {
            self.log.info(&format!("   {}", line.trim_end()));
        }
        if items.len() > ROW_CAP {
            self.log.info(&format!("   ... and {} more (the whole list is in the log file)", items.len() - ROW_CAP));
        }
    }

    /// The packages a plan would change, worst news first: violations, removals, the rest.
    fn show_actions(&mut self, text: &str, actions: &[AptAction], violations: &[Violation]) {
        self.log.detail(text.trim_end());
        let flagged: BTreeMap<&str, &Violation> = violations.iter().map(|v| (v.package.as_str(), v)).collect();
        let mut ranked: Vec<(u8, usize, String)> = Vec::new();
        for (index, a) in actions.iter().enumerate().filter(|(_, a)| a.kind != "Conf") {
            let violation = flagged.get(a.package.as_str());
            let (verb, detail) = if a.kind == "Inst" {
                (
                    if a.old.is_some() { "upgrade" } else { "install" },
                    format!("{} -> {}", a.old.as_deref().unwrap_or("-"), a.new.as_deref().unwrap_or("?")),
                )
            } else {
                (if a.kind == "Remv" { "remove" } else { "purge" }, a.old.clone().unwrap_or_default())
            };
            let note = violation.map(|v| match v.kind.as_str() {
                "limit" => format!("  <- {}", v.detail.split_once(", ").map_or(v.detail.as_str(), |x| x.1)),
                "forbidden-install" => "  <- forbidden by policy".to_string(),
                _ => "  <- protected".to_string(),
            });
            let priority = if violation.is_some() {
                0
            } else if a.kind != "Inst" {
                1
            } else {
                2
            };
            ranked.push((priority, index, format!("   {verb:<8} {}  {detail}{}", a.package, note.unwrap_or_default())));
        }
        ranked.sort_by_key(|(p, i, _)| (*p, *i));
        for (_, _, row) in ranked.iter().take(ROW_CAP) {
            self.log.info(row);
        }
        if ranked.len() > ROW_CAP {
            self.log.info(&format!("   ... and {} more (the whole plan is in the log file)", ranked.len() - ROW_CAP));
        }
    }

    fn print_violations(&mut self, violations: &[Violation]) {
        self.log.info("");
        self.fail("the plan violates the policy");
        for v in violations {
            self.fail(&format!("{}  {}", v.package, v.detail));
            self.log.info(&format!("     -> {}", v.hint()));
        }
    }

    // ---- running commands

    /// Run a command that changes the system, streaming its output. With `check`, a failure stops the run.
    fn mutate(&mut self, args: &[&str], env: &[(&str, &str)], check: bool, echo: bool) -> R<i32> {
        self.check()?;
        let command = format!("$ {}", args.join(" "));
        if echo {
            self.log.info(&format!("   {command}"));
        } else {
            self.log.detail(&format!("   {command}"));
        }
        let host = self.host;
        let ctl = self.ctl;
        let log = &mut self.log;
        let code = host.exec(args, env, ctl, &mut |line| log.info(&format!("     {line}")));
        self.check()?; // an interrupt ends the run, whatever the command returned
        if check && code != 0 {
            return Err(Stop::Stage(format!("command failed (exit {code}): {}", args.join(" "))));
        }
        Ok(code)
    }

    /// `apt-get` with the unattended options and the unattended environment.
    fn apt(&mut self, rest: &[&str]) -> R<i32> {
        let args: Vec<&str> = [&["apt-get"][..], &APT_YES[..], rest].concat();
        let env = self.env.clone();
        self.mutate(&args, &env, true, true)
    }

    fn sleep(&mut self, duration: Duration) -> R<()> {
        self.host.sleep(duration, self.ctl);
        self.check()
    }

    // ---- before the first change

    fn disk_rows(&self) -> Vec<String> {
        let out = self.host.run(&["df", "-hT", "/", "/boot", "/boot/efi"], &[]);
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for line in splitlines(&out.stdout).into_iter().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() >= 7 && seen.insert(f[f.len() - 1]) {
                rows.push(format!("{:<10} {:>4} used - {} free", f[f.len() - 1], f[5], f[4]));
            }
        }
        rows
    }

    fn banner(&mut self) {
        let host = self.host;
        let upgrade = if self.opts.full {
            "full-upgrade, removals are checked against the policy"
        } else {
            "safe upgrade, the upgrade stage never removes packages"
        };
        let rules = self.policy.summary();
        self.log.info("");
        self.log.info(&format!(
            "overseer-engine {ENGINE_VERSION}  -  apply  -  unattended   {} - {}",
            host.hostname(),
            probe::pretty_os_name(host)
        ));
        self.log.info("");
        let mut pairs: Vec<(String, String)> = vec![
            ("System".into(), format!("{} - kernel {}", std::env::consts::ARCH, host.running_kernel())),
            ("Upgrade".into(), upgrade.into()),
            ("Policy".into(), format!("{} - {} rules", self.policy.source.as_deref().unwrap_or("none"), rules.len())),
        ];
        pairs.extend(rules.iter().take(10).map(|r| (String::new(), r.clone())));
        let mut skipped: Vec<&str> = STAGES.iter().copied().filter(|s| self.skipped(s)).collect();
        skipped.sort_unstable();
        if !skipped.is_empty() {
            pairs.push(("Skipped".into(), skipped.join(", ")));
        }
        for (i, row) in self.disk_rows().into_iter().enumerate() {
            pairs.push((if i == 0 { "Disk" } else { "" }.into(), row));
        }
        let held = held_packages(host);
        if !held.is_empty() {
            let more = if held.len() > 6 { format!(" +{} more", held.len() - 6) } else { String::new() };
            pairs.push(("Held".into(), format!("{}{more}", held.iter().take(6).cloned().collect::<Vec<_>>().join(", "))));
        }
        if let Some(p) = &self.log_path {
            pairs.push(("Log".into(), p.display().to_string()));
        }
        let width = pairs.iter().map(|(k, _)| k.len()).max().unwrap_or(0);
        for (k, v) in pairs {
            self.log.info(&format!("   {k:<width$}  {v}"));
        }
        if !self.preflight.is_empty() {
            self.log.info("");
            for line in std::mem::take(&mut self.preflight) {
                self.log.info(&format!("   ! {line}"));
            }
        }
    }

    /// Who owns an apt or dpkg lock right now. Needs `fuser` (psmisc).
    fn package_lock_holder(&self) -> Option<String> {
        if !self.host.has_tool("fuser") {
            return None;
        }
        let mut args = vec!["fuser", "-v"];
        args.extend(LOCK_FILES);
        let r = self.host.run(&args, &[]);
        if r.code != 0 {
            return None; // fuser exits non-zero when no process holds any file
        }
        let text = if r.stderr.is_empty() { &r.stdout } else { &r.stderr }.trim();
        Some(if text.is_empty() { "an unidentified process".to_string() } else { text.to_string() })
    }

    /// Another package manager (typically unattended-upgrades) may be mid-run: wait for it, up to the policy's
    /// `lock-wait` (10 minutes by default), rather than fail a scheduled run because the daily apt timer got there first.
    fn wait_for_package_lock(&mut self) -> R<()> {
        let Some(mut holder) = self.package_lock_holder() else { return Ok(()) };
        let minutes = self.policy.lock_wait_minutes();
        let limit = minutes * 60;
        let mut waited = 0u64;
        if limit > 0 {
            self.log.info("");
            self.warn(&format!("another package manager is running; waiting up to {minutes} min for it to finish"));
            let last = holder.lines().next_back().unwrap_or("").trim().to_string();
            self.note(&last);
        }
        while waited < limit {
            self.sleep(LOCK_POLL)?;
            waited += LOCK_POLL.as_secs();
            match self.package_lock_holder() {
                Some(h) => holder = h,
                None => {
                    self.ok(&format!("the lock is free after {waited}s"));
                    return Ok(());
                }
            }
        }
        Err(Stop::Locked(format!("another package-management process still owns an apt/dpkg lock after waiting {minutes} min:\n{holder}")))
    }

    fn guard_unattended_full(&self) -> R<()> {
        if self.opts.full
            && let Some(rule) = probe::unattended_full_block(self.host, self.policy)
        {
            return Err(Stop::Policy(format!(
                "refusing unattended full-upgrade: this host matches policy rule block-unattended-full-if-pci '{rule}'. Run interactively or use --safe-upgrade."
            )));
        }
        Ok(())
    }

    /// Record what is healthy now, so the end of the run can tell whether the upgrade broke it.
    fn baseline(&mut self) {
        self.services_before = service_states(self.host, &self.policy.require_services);
        let idle: Vec<&str> = self.services_before.iter().filter(|(_, s)| s != "active").map(|(u, _)| u.as_str()).collect();
        if !idle.is_empty() {
            let text = format!("not running before the run, so not checked after: {}", idle.join(", "));
            self.log.info("");
            self.note(&text);
        }
        self.gpus_before = gpu_state(self.host).0;
    }

    // ---- the run

    fn run(&mut self) -> R<i32> {
        let started = Instant::now();
        let host = self.host;
        let policy = self.policy;
        self.banner();
        self.wait_for_package_lock()?;
        self.guard_unattended_full()?;
        self.baseline();

        self.begin_step("Repairing interrupted package configuration");
        let configure: Vec<&str> = [&["dpkg"][..], &DPKG_YES[..], &["--configure", "-a"][..]].concat();
        let env = self.env.clone();
        self.mutate(&configure, &env, true, true)?;

        self.begin_step("Previewing broken-dependency repair");
        let (text, actions) = probe::simulate_text(host, &["--fix-broken", "install"]).map_err(stage)?;
        let violations = check_plan(policy, "fix-broken", &actions, host);
        self.show_actions(&text, &actions, &violations);
        if !violations.is_empty() {
            self.print_violations(&violations);
            return Err(Stop::Policy("the broken-dependency repair violates the policy; nothing was applied".into()));
        }
        if changes_system(&actions) {
            if count_kinds(&actions, &["Remv", "Purg"]) > 0 {
                self.warn("the repair plan includes package removals");
            }
            self.confirm("Apply this broken-dependency repair plan?");
            self.apt(&["--fix-broken", "install"])?;
        } else {
            self.ok("no repair needed");
        }

        self.begin_step("Enforcing policy holds");
        let wanted = if policy.hold.is_empty() {
            vec![]
        } else {
            let already: HashSet<String> = held_packages(host).into_iter().collect();
            probe::missing_holds_given(policy, &already, &installed_packages(host))
        };
        if wanted.is_empty() {
            self.ok(if policy.hold.is_empty() { "no hold rules in the policy" } else { "all policy holds are in place" });
        } else {
            self.show_list(&wanted);
            let mut args = vec!["apt-mark", "hold"];
            args.extend(names(&wanted));
            self.mutate(&args, &[], true, true)?;
            self.changes.push(("holds_added".into(), wanted.len()));
            self.ok(&format!("held {}", plural(wanted.len(), "package")));
        }

        self.begin_step("Refreshing package indexes");
        self.apt(&["--error-on=any", "update"])?;

        self.begin_step("Previewing package upgrades");
        if self.skipped("upgrade") {
            self.note("skipped by policy or option");
        } else {
            let args = probe::upgrade_args(&crate::PlanOptions { full: self.opts.full, skip: vec![] });
            let (text, actions) = probe::simulate_text(host, &args).map_err(stage)?;
            let violations = check_plan(policy, "upgrade", &actions, host);
            self.show_actions(&text, &actions, &violations);
            let removals = count_kinds(&actions, &["Remv", "Purg"]);
            if removals > 0 {
                self.warn(&format!("the plan removes {}; review them above", plural(removals, "package")));
            }
            if !violations.is_empty() {
                self.print_violations(&violations);
                return Err(Stop::Policy(
                    "the upgrade plan violates the policy; nothing was applied. Add a 'hold' rule for the package or relax its 'limit'"
                        .into(),
                ));
            }
            if !changes_system(&actions) {
                self.ok("no package changes");
            } else {
                self.confirm("Apply this upgrade plan?");
                self.apt(&args)?;
                self.changes.push(("upgrade".into(), count_kinds(&actions, &["Inst", "Remv", "Purg"])));
            }
        }

        self.begin_step("Previewing unused dependency purge");
        if self.skipped("autoremove") {
            self.note("skipped by policy or option");
        } else {
            let (text, actions) = probe::simulate_text(host, &["autoremove", "--purge"]).map_err(stage)?;
            self.log.detail(text.trim_end());
            let unused: Vec<String> =
                actions.iter().filter(|a| matches!(a.kind.as_str(), "Remv" | "Purg")).map(|a| a.package.clone()).collect();
            if unused.is_empty() {
                self.ok("no unused dependencies");
            } else {
                self.show_list(&unused);
                let violations = check_plan(policy, "autoremove", &actions, host);
                if !violations.is_empty() {
                    self.print_violations(&violations);
                    self.note("unused dependency purge skipped because of the policy");
                } else {
                    self.confirm("Remove these unused dependencies and purge their configuration?");
                    self.apt(&["autoremove", "--purge"])?;
                    self.changes.push(("autoremove".into(), unused.len()));
                    self.ok(&format!("purged {}", plural(unused.len(), "package")));
                }
            }
        }

        self.begin_step("Reviewing residual package configurations");
        if self.skipped("rc-purge") {
            self.note("skipped by policy or option");
        } else {
            // Read again: the upgrade and the purge above change what is installed.
            let (eligible, boot, protected) = probe::rc_candidates(policy, &installed_packages(host));
            if !boot.is_empty() || !protected.is_empty() {
                let text = format!("left alone, protected: {}", boot.iter().chain(&protected).cloned().collect::<Vec<_>>().join(", "));
                self.note(&text);
            }
            if eligible.is_empty() {
                self.ok("no residual configurations to purge");
            } else {
                self.show_list(&eligible);
                let mut sim = vec!["purge"];
                sim.extend(names(&eligible));
                let (text, _) = probe::simulate_text(host, &sim).map_err(stage)?;
                self.log.detail(text.trim_end());
                self.confirm("Purge these residual configurations?");
                self.apt(&sim)?;
                self.changes.push(("rc_purge".into(), eligible.len()));
                self.ok(&format!("purged {}", plural(eligible.len(), "residual configuration")));
            }
        }

        self.begin_step("Cleaning the package cache");
        if self.skipped("cache-clean") {
            self.note("skipped by policy or option");
        } else {
            self.mutate(&["apt-get", if self.opts.clean_all_cache { "clean" } else { "autoclean" }], &[], true, true)?;
        }

        self.begin_step("Refreshing snaps and removing disabled old revisions");
        self.snap_stage()?;

        self.begin_step("Checking for firmware updates");
        self.firmware_stage()?;

        self.begin_step("Verifying system health");
        self.verify_health()?;

        self.begin_step("Auditing package state");
        self.mutate(&["apt-get", "check"], &[], true, true)?;
        let audit = host.run(&["dpkg", "--audit"], &[]);
        if audit.code != 0 {
            return Err(Stop::Stage("dpkg --audit failed to run successfully".into()));
        }
        if !audit.stdout.trim().is_empty() {
            self.log.info(audit.stdout.trim_end());
            return Err(Stop::Stage("dpkg reported an inconsistent or incomplete package state".into()));
        }
        self.ok("apt dependency check and dpkg audit passed");

        self.begin_step("Checking reboot and restart requirements");
        self.restart_stage();

        let code = if self.problems.is_empty() { EXIT_OK } else { EXIT_STAGE };
        self.result_lines(code, started.elapsed());
        if let Some(advice) = &self.advice {
            let line = advice.verdict_line();
            self.log.info(&line); // the last line of output, for scripts and agents
        }
        Ok(code)
    }

    fn firmware_stage(&mut self) -> R<()> {
        let mode = self.policy.firmware_mode().to_string();
        if mode == "off" || self.skipped("firmware") {
            self.note("skipped by policy or option");
            return Ok(());
        }
        if !self.host.has_tool("fwupdmgr") {
            self.note("fwupd is not installed");
            return Ok(());
        }
        self.mutate(&["fwupdmgr", "refresh"], &[], false, true)?; // exit 2 just means "already current"
        let state: FirmwareState = firmware_state(self.host);
        if let Some(error) = &state.error {
            self.note(&format!("firmware: {error}")); // most server boards simply have no LVFS support
            return Ok(());
        }
        if state.updates.is_empty() {
            self.ok("no firmware updates available");
            return Ok(());
        }
        for u in &state.updates {
            self.log.info(&format!("   {}  {} -> {}", u.device, u.current, u.available));
        }
        let devices: Vec<String> = state.updates.iter().map(|u| u.device.clone()).collect();
        if mode != "auto" {
            self.firmware_pending = devices;
            self.note("not applied: set 'firmware auto' in the policy to install firmware updates");
            return Ok(());
        }
        self.confirm("Install these firmware updates?");
        let code = self.mutate(&["fwupdmgr", "update", "-y", "--no-reboot-check"], &[], false, true)?;
        if code == 0 || code == 2 {
            self.changes.push(("firmware".into(), state.updates.len()));
            if code == 0 {
                self.reboot_reasons.push("firmware updates are staged and finish at the next reboot".into());
            }
            self.ok("firmware updates installed");
        } else {
            self.problem(format!("fwupdmgr update exited with status {code}"));
        }
        Ok(())
    }

    /// The upgrade is only done when the things that matter are provably still working.
    fn verify_health(&mut self) -> R<()> {
        let kernel = kernel_state(self.host);
        self.kernel = Some(kernel.clone());
        let mut healthy = true;

        let (problems, modules) = dkms_check(self.host, kernel.newest.as_deref());
        for p in &problems {
            healthy = false;
            self.problem(format!("DKMS: {p}; the device it drives will be missing after a reboot"));
        }
        if !modules.is_empty() && problems.is_empty() {
            self.ok(&format!("DKMS modules ({}) are installed for kernel {}", modules.join(", "), kernel.newest.as_deref().unwrap_or("")));
        }

        if !self.services_before.is_empty() {
            let broken = self.services_that_regressed()?;
            for message in &broken {
                healthy = false;
                self.problem(message.clone());
            }
            let running: Vec<String> = self.services_before.iter().filter(|(_, s)| s == "active").map(|(u, _)| u.clone()).collect();
            if !running.is_empty() && broken.is_empty() {
                self.ok(&format!("required services are running: {}", running.join(", ")));
            }
        }

        let (count, error) = gpu_state(self.host);
        let (gpu_problems, gpu_reasons) = gpu_findings(self.gpus_before, count, &error);
        for message in gpu_problems {
            healthy = false;
            self.problem(message);
        }
        for reason in gpu_reasons {
            self.reboot_reasons.push(reason.clone());
            self.warn(&format!("{reason} (a reboot fixes it)"));
        }
        let gpus = count.unwrap_or(0);
        if gpus > 0 {
            self.ok(&format!("{gpus} NVIDIA GPU{} respond to nvidia-smi", if gpus == 1 { "" } else { "s" }));
        }

        if healthy && modules.is_empty() && self.services_before.is_empty() && gpus == 0 {
            self.note("no DKMS modules, required services or GPUs to verify on this host");
        }
        Ok(())
    }

    /// Units that were active before the run and are not now (after a settling period).
    fn services_that_regressed(&mut self) -> R<Vec<String>> {
        let wanted: Vec<String> = self.services_before.iter().filter(|(_, s)| s == "active").map(|(u, _)| u.clone()).collect();
        let mut waited = 0;
        loop {
            let now = service_states(self.host, &wanted);
            let broken: Vec<&(String, String)> = now.iter().filter(|(_, s)| s != "active").collect();
            if broken.is_empty() || waited >= SERVICE_SETTLE_SECONDS {
                return Ok(broken.iter().map(|(u, s)| format!("{u} was running before the upgrade and is now {s}")).collect());
            }
            self.sleep(SERVICE_POLL)?;
            waited += SERVICE_POLL.as_secs();
        }
    }

    /// Report, never act on, what still runs old code: the restart verdict.
    fn restart_stage(&mut self) {
        if !self.host.has_tool("needrestart") {
            self.note("needrestart is not installed; service restarts are not analysed");
        }
        let advice = collect_advice_with(self.host, self.policy, &self.reboot_reasons, false, self.kernel.clone());
        self.reboot_reasons = advice.reasons.clone();
        self.reboot_required = advice.action == ACTION_REBOOT;
        self.reboot_packages = advice.packages.clone();
        self.restart_services = advice.services.clone();

        if self.reboot_required {
            self.warn("a reboot is required");
            for reason in &advice.reasons {
                self.log.info(&format!("     {reason}"));
            }
        } else {
            self.ok("no reboot required");
        }
        if !advice.services.is_empty() {
            let count = advice.services.len();
            let (noun, verb) = if count == 1 { ("service", "runs") } else { ("services", "run") };
            self.warn(&format!("{count} {noun} still {verb} outdated code"));
            self.show_list(&advice.services);
            self.note("a reboot restarts them all; or set 'needrestart auto' in the policy to restart them during the run");
        } else if advice.services_known {
            self.ok("no services need a restart");
        }
        for blocker in &advice.blockers {
            self.warn(blocker);
        }
        self.advice = Some(advice);
    }

    fn snap_stage(&mut self) -> R<()> {
        let want_refresh = !self.skipped("snap-refresh");
        let want_prune = !self.skipped("snap-prune");
        if !(want_refresh || want_prune) {
            self.note("skipped by policy or option");
            return Ok(());
        }
        let host = self.host;
        let policy = self.policy;
        let state: SnapState = probe::snap_state(host, policy, want_refresh, want_prune);
        if !state.available {
            self.note("snap is not installed");
            return Ok(());
        }
        if let Some(error) = &state.error {
            self.problems.push(format!("Snap: {error}"));
            self.warn(error);
            return Ok(());
        }

        if want_refresh && let Some(error) = &state.refresh_error {
            self.problems.push(format!("Snap: {error}"));
            self.warn(error);
        } else if want_refresh {
            for item in &state.refresh_skipped {
                self.note(&format!("{} kept by policy snap-skip", item.name));
            }
            if state.refresh.is_empty() {
                self.ok("all snaps are up to date");
            } else {
                for i in &state.refresh {
                    self.log.info(&format!("   {}  {}", i.name, i.version));
                }
                self.confirm("Refresh these snaps?");
                let wanted: Vec<&str> = state.refresh.iter().map(|i| i.name.as_str()).collect();
                let mut args = vec!["snap", "refresh"];
                args.extend(&wanted);
                let code = self.mutate(&args, &[], false, true)?;
                if code != 0 {
                    // e.g. a running app blocks it; the rest of the run still matters
                    self.problem(format!("snap refresh exited with status {code}"));
                } else {
                    self.changes.push(("snap_refresh".into(), wanted.len()));
                }
                let after = probe::snap_state(host, policy, true, false);
                if let Some(error) = &after.refresh_error {
                    self.problems.push(format!("Snap: could not verify the refresh: {error}"));
                } else if !after.refresh.is_empty() {
                    self.warn("refresh candidates remain (held, or blocked by a running app):");
                    for i in &after.refresh {
                        self.log.info(&format!("   {} {}", i.name, i.version));
                    }
                    let left: Vec<&str> = after.refresh.iter().map(|i| i.name.as_str()).collect();
                    self.problems.push(format!("Snap updates remain pending: {}", left.join(", ")));
                } else {
                    self.ok("all snaps refreshed");
                }
            }
        }

        if want_prune {
            // Re-read after the refresh: it is what creates new disabled revisions.
            let state = probe::snap_state(host, policy, false, true);
            self.log.info("");
            for rev in &state.prune_skipped {
                self.note(&format!("{} r{} kept by policy snap-skip", rev.name, rev.revision));
            }
            if state.prune.is_empty() {
                self.ok("no disabled snap revisions to remove");
                return Ok(());
            }
            self.log.info("   Disabled snap revisions (the active revision is never removed)");
            let items: Vec<String> = state.prune.iter().map(|r| format!("{} r{}", r.name, r.revision)).collect();
            self.show_list(&items);
            self.note("removed revisions can no longer be rolled back to");
            let before = self.snapd_usage();
            self.confirm(&format!(
                "Remove the {} disabled snap revision{} listed above?",
                state.prune.len(),
                if state.prune.len() == 1 { "" } else { "s" }
            ));
            let mut failures = 0;
            for rev in &state.prune {
                // One line per revision would bury the result; the private log keeps every command.
                let revision = format!("--revision={}", rev.revision);
                let code = self.mutate(&["snap", "remove", &rev.name, &revision], &[], false, false)?;
                if code != 0 {
                    failures += 1;
                    self.warn(&format!("could not remove {} r{}", rev.name, rev.revision));
                }
            }
            let removed = state.prune.len() - failures;
            let after = self.snapd_usage();
            self.ok(&format!("removed {} - storage {before} -> {after}", plural(removed, "revision")));
            self.changes.push(("snap_prune".into(), removed));
            if failures > 0 {
                self.problems.push(format!("{failures} disabled snap revision(s) could not be removed"));
            }
        }
        Ok(())
    }

    fn snapd_usage(&self) -> String {
        let r = self.host.run(&["du", "-sh", "/var/lib/snapd"], &[]);
        match r.stdout.split_whitespace().next() {
            Some(first) if r.code == 0 => first.to_string(),
            _ => "unknown".into(),
        }
    }

    // ---- the end

    fn result_lines(&mut self, code: i32, took: Duration) {
        let ok = self.problems.is_empty();
        self.log.info("");
        self.log.info(&"-".repeat(60));
        let text = if ok { "maintenance completed successfully".to_string() } else { plural(self.problems.len(), "problem") };
        let badge = if ok { "[ DONE ]" } else { "[ FINISHED WITH PROBLEMS ]" };
        self.log.info(&format!("{badge}  {text}   ({}s, exit {code})", took.as_secs()));
        let labels: BTreeMap<&str, &str> = BTreeMap::from([
            ("holds_added", "package holds added"),
            ("upgrade", "packages upgraded, installed or removed"),
            ("autoremove", "unused dependencies purged"),
            ("rc_purge", "residual configurations purged"),
            ("snap_refresh", "snaps refreshed"),
            ("snap_prune", "old snap revisions removed"),
            ("firmware", "firmware updates installed"),
        ]);
        let changes: Vec<String> = self
            .changes
            .iter()
            .filter(|(_, n)| *n > 0)
            .map(|(k, n)| format!("{n} {}", labels.get(k.as_str()).copied().unwrap_or(k)))
            .collect();
        let mut pairs: Vec<(&str, String)> = Vec::new();
        if changes.is_empty() {
            pairs.push(("Changes", "nothing needed changing".into()));
        }
        for (i, c) in changes.into_iter().enumerate() {
            pairs.push((if i == 0 { "Changes" } else { "" }, c));
        }
        if self.problems.is_empty() {
            pairs.push(("Problems", "none".into()));
        }
        for (i, p) in self.problems.iter().enumerate() {
            pairs.push((if i == 0 { "Problems" } else { "" }, p.clone()));
        }
        if self.reboot_required {
            let reasons = if self.reboot_reasons.is_empty() { vec!["reboot requested".to_string()] } else { self.reboot_reasons.clone() };
            for (i, r) in reasons.into_iter().enumerate() {
                pairs.push((if i == 0 { "Reboot" } else { "" }, if i == 0 { format!("REQUIRED  {r}") } else { r }));
            }
        } else {
            pairs.push(("Reboot", "not required".into()));
        }
        if !self.restart_services.is_empty() {
            let more = self.restart_services.len().saturating_sub(5);
            let shown = self.restart_services.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            pairs.push((
                "Restart",
                format!("{shown}{}  (still running old code)", if more > 0 { format!(" +{more} more") } else { String::new() }),
            ));
        }
        if let Some(advice) = &self.advice {
            if advice.next_steps().is_empty() {
                pairs.push(("Restart", "none needed".into()));
            } else {
                // The daemon offers the restart as its own operation; the reference's command line is not shown.
                pairs.push(("Next", advice.headline()));
                for note in &advice.notes {
                    pairs.push(("Note", note.clone()));
                }
            }
        }
        if !self.firmware_pending.is_empty() {
            pairs.push((
                "Firmware",
                format!(
                    "{} update{} available, not applied",
                    self.firmware_pending.len(),
                    if self.firmware_pending.len() == 1 { "" } else { "s" }
                ),
            ));
        }
        if let Some(p) = &self.log_path {
            pairs.push(("Log", p.display().to_string()));
        }
        self.log.info("");
        for (k, v) in pairs {
            self.log.info(&format!("   {k:<8}  {v}"));
        }
        self.log.info("");
    }

    fn failure_lines(&mut self, stop: &Stop) {
        let (badge, headline) = match stop {
            Stop::Policy(_) => ("[ BLOCKED ]", "stopped by the policy"),
            Stop::Locked(_) => ("[ BUSY ]", "another run is active"),
            Stop::Interrupted => ("[ INTERRUPTED ]", "the run was interrupted"),
            _ => ("[ FAILED ]", "the run stopped"),
        };
        self.log.info("");
        self.log.info(&"-".repeat(60));
        self.log.info(&format!("{badge}  {headline}   (exit {})", stop.code()));
        self.log.info("");
        for line in stop.message().lines() {
            self.log.info(&format!("   {}", clean_line(line)));
        }
        if let Some(p) = &self.log_path {
            self.log.info("");
            self.log.info(&format!("   Log       {}", p.display()));
        }
    }

    /// The machine-readable record of the run (written next to its log, and `last-run.json`).
    fn summary(&self, code: i32, error: Option<&str>, started: &str, finished: &str) -> Value {
        let mut changes = serde_json::Map::new();
        for (k, n) in &self.changes {
            changes.insert(k.clone(), json!(n));
        }
        json!({
            "schema_version": 1,
            "tool": "overseer-engine",
            "version": ENGINE_VERSION,
            "host": self.host.hostname(),
            "mode": "apply",
            "unattended": true,
            "full_upgrade": self.opts.full,
            "started": started,
            "finished": finished,
            "exit_code": code,
            "ok": code == EXIT_OK,
            "error": error,
            "problems": self.problems,
            "changes": changes,
            "reboot": {"required": self.reboot_required, "packages": self.reboot_packages, "reasons": self.reboot_reasons},
            "kernel": self.kernel.as_ref().map(KernelState::to_json),
            "restart": self.advice.as_ref().map(RestartAdvice::to_json),
            "restart_services": self.restart_services,
            "firmware_pending": self.firmware_pending,
            "policy_source": self.policy.source,
            "log": self.log_path.as_ref().map(|p| p.display().to_string()),
        })
    }
}

/// What the run needs from outside, besides the host: the policy, and where the policy file is on disk (for the
/// "may not be trustworthy" warning).
pub struct ApplyInput<'a> {
    pub host: &'a dyn ApplyHost,
    pub policy: &'a Policy,
    pub opts: &'a ApplyOptions,
    pub ctl: &'a dyn Control,
}

/// Run the maintenance. Always returns: every way it can stop is an exit code and a message, and a summary document
/// describes what happened up to that point.
pub fn run_apply(input: ApplyInput<'_>, sink: &mut dyn FnMut(&str)) -> ApplyOutcome {
    let ApplyInput { host, policy, opts, ctl } = input;
    let started_at = host.now();
    let started = utc_timestamp(started_at);
    let mut run = Run {
        host,
        policy,
        opts,
        ctl,
        log: Log { sink, file: None },
        env: apt_env(policy),
        step: 0,
        problems: vec![],
        changes: vec![],
        reboot_reasons: vec![],
        reboot_required: false,
        reboot_packages: vec![],
        restart_services: vec![],
        firmware_pending: vec![],
        services_before: vec![],
        gpus_before: None,
        kernel: None,
        advice: None,
        preflight: vec![],
        log_path: None,
    };
    let early = |run: &mut Run<'_>, stop: Stop| {
        let message = stop.message();
        run.log.info(&format!("ERROR: {message}"));
        let finished = utc_timestamp(run.host.now());
        ApplyOutcome {
            exit_code: stop.code(),
            error: Some(message.clone()),
            summary: run.summary(stop.code(), Some(&message), &started, &finished),
            log_path: None,
        }
    };

    if !host.is_root() {
        return early(&mut run, Stop::Usage("a maintenance run needs root; use sudo (the plan works without it)".into()));
    }
    // Block sleep and shutdown for the whole run (best effort; the guard releases it when the run ends).
    let inhibitor = host.inhibit("System package maintenance in progress");
    if inhibitor.is_none() {
        run.preflight.push("could not block shutdown and sleep during the run (no systemd inhibitor); nothing else is affected".into());
    }
    let _lock = match lock::acquire(&opts.lock_path) {
        Ok(l) => l,
        Err(message) => return early(&mut run, Stop::Locked(message)),
    };

    let keep = policy.log_keep.filter(|k| *k > 0).unwrap_or(logs::DEFAULT_KEEP);
    let max_age = policy.log_max_age_days.filter(|k| *k > 0).unwrap_or(logs::DEFAULT_MAX_AGE_DAYS);
    if let Some(dir) = &opts.log_dir {
        match logs::new_log_path(dir, started_at).and_then(|p| LogFile::create(&p).map(|f| (p, f))) {
            Ok((path, file)) => {
                let removed = logs::rotate_logs(dir, Some(keep), Some(max_age), started_at, Some(&path));
                if removed > 0 {
                    run.preflight.push(format!("rotated {} old log{}", removed, if removed == 1 { "" } else { "s" }));
                }
                run.log.file = Some(file);
                run.log_path = Some(path);
            }
            Err(e) => run.preflight.push(format!("could not open a log file in {}: {e}; the job log is the only record", dir.display())),
        }
    }
    if let Some(reason) = policy.source.as_deref().and_then(insecure_reason) {
        run.preflight.push(format!("policy file may not be trustworthy: {reason}"));
    }

    let result = check_apt_version(host).and_then(|()| run.run());
    let (code, error) = match result {
        Ok(code) => (code, None),
        Err(stop) => {
            run.failure_lines(&stop);
            (stop.code(), Some(stop.message()))
        }
    };
    let finished = utc_timestamp(host.now());
    let summary = run.summary(code, error.as_deref(), &started, &finished);
    if let Some(path) = run.log_path.clone()
        && let Err(e) = logs::write_summary(&path, &summary, logs::SUMMARY_LATEST)
    {
        run.log.info(&format!("WARNING: could not write the run summary: {e}"));
    }
    ApplyOutcome { exit_code: code, error, summary, log_path: run.log_path.clone() }
}

fn check_apt_version(host: &dyn ApplyHost) -> R<()> {
    let r = host.run(&["apt-get", "--version"], &[]);
    let version = r.stdout.split_whitespace().nth(1).filter(|_| r.code == 0).unwrap_or("");
    if version.is_empty() || !dpkg_compare(host, version, "ge", MIN_APT) {
        return Err(Stop::Usage(format!(
            "APT {} is too old for strict repository-error handling (--error-on=any); update APT first",
            if version.is_empty() { "(not found)" } else { version }
        )));
    }
    Ok(())
}

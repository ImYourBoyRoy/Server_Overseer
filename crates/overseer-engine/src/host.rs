//! Everything the engine learns about a machine goes through this trait, so a test can stand in for the host.
//!
//! The real implementation runs fixed programs, found only in the system directories, with a cleared
//! environment, no stdin, a time limit and bounded output. The engine never builds a command from text a client
//! sent: every call site below names its program and arguments in code.

use std::fmt;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// Output of one captured command. `code` follows the shell's convention: 124 timed out, 126 not allowed,
/// 127 not found (the reference reports the same, so callers treat a missing tool as a failed one).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(stdout: &str) -> Self {
        Self { code: 0, stdout: stdout.into(), stderr: String::new() }
    }
    pub fn fail(code: i32, stderr: &str) -> Self {
        Self { code, stdout: String::new(), stderr: stderr.into() }
    }
}

/// The machine, as the engine sees it. Read-only by construction: there is no method that changes anything.
pub trait Host: Send + Sync + fmt::Debug {
    /// Run a program (looked up by name in the system directories) and capture its output.
    /// `env` is added to the base environment (`PATH`, `HOME`, `LANG`, `LC_ALL`, `TERM`).
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output;
    /// Is this program installed?
    fn has_tool(&self, name: &str) -> bool;
    fn is_root(&self) -> bool;
    /// `uname -r`.
    fn running_kernel(&self) -> String;
    fn hostname(&self) -> String;
    fn read_file(&self, path: &str) -> std::io::Result<String>;
    fn exists(&self, path: &str) -> bool;
    /// Modification time of a file or directory.
    fn modified(&self, path: &str) -> std::io::Result<SystemTime>;
    fn now(&self) -> SystemTime;
}

/// What the caller of a mutating run can ask of it, and what the run tells the caller. The daemon implements this
/// so that an interrupt reaches the command that is running (SIGINT to its process group, then SIGTERM) and so that
/// the run notices it between commands.
pub trait Control: Send + Sync {
    /// An interrupt was requested: stop at the next safe point.
    fn cancelled(&self) -> bool;
    /// A command was started in its own process group, whose id is `pgid`.
    fn child_started(&self, _pgid: i32) {}
    /// The command that was started has ended.
    fn child_finished(&self) {}
}

/// A run nobody can interrupt (tests, and callers with no job around them).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoControl;

impl Control for NoControl {
    fn cancelled(&self) -> bool {
        false
    }
}

/// The part of a machine a maintenance run may change. It is a separate trait from [`Host`], which stays read-only
/// by construction: only [`crate::Engine::apply`] ever holds one of these, and it only ever runs commands named in
/// code.
pub trait ApplyHost: Host {
    /// Run a command that changes the machine, streaming its output (both streams, in order) to `sink` one line at a
    /// time. Returns its exit code, with the shell's conventions for "could not start" (126, 127). The command runs in
    /// its own process group (reported through `ctl`), is only ever asked to stop (SIGTERM), never SIGKILLed, and an
    /// interrupt is the caller's business: this returns when the command ends.
    fn exec(&self, args: &[&str], env: &[(&str, &str)], ctl: &dyn Control, sink: &mut dyn FnMut(&str)) -> i32;
    /// Wait, returning early when `ctl` says the run was interrupted.
    fn sleep(&self, duration: Duration, ctl: &dyn Control);
    /// Ask the system not to sleep or shut down while the returned guard lives. `None` when it cannot (no logind).
    fn inhibit(&self, why: &str) -> Option<Box<dyn Send>>;
}

/// Where programs are looked up. Nothing from the caller's `PATH` is trusted.
pub const SEARCH_PATH: [&str; 6] = ["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin"];

/// The time a single read-only command may take. A hung snapd or apt must not stall the engine forever.
pub const CAPTURE_TIMEOUT: Duration = Duration::from_secs(180);
const MAX_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const TERM_GRACE: Duration = Duration::from_secs(10);

fn find_tool(name: &str) -> Option<PathBuf> {
    if name.is_empty() || name.contains('/') {
        return None;
    }
    SEARCH_PATH.iter().map(|d| Path::new(d).join(name)).find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn drain(mut r: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut kept = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let room = MAX_OUTPUT_BYTES.saturating_sub(kept.len());
                    kept.extend_from_slice(&buf[..n.min(room)]);
                }
            }
        }
        kept
    })
}

/// The real machine.
#[derive(Debug, Default, Clone)]
pub struct SystemHost {
    timeout: Option<Duration>,
}

impl SystemHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// A shorter limit per command (tests, and callers with their own deadline).
    pub fn with_timeout(timeout: Duration) -> Self {
        Self { timeout: Some(timeout) }
    }

    fn home() -> String {
        nix::unistd::User::from_uid(nix::unistd::geteuid())
            .ok()
            .flatten()
            .map(|u| u.dir.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into())
    }
}

impl Host for SystemHost {
    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        let Some(name) = args.first() else { return Output::fail(127, "no command") };
        let Some(program) = find_tool(name) else { return Output::fail(127, &format!("{name}: command not found")) };
        let limit = self.timeout.unwrap_or(CAPTURE_TIMEOUT);
        let mut cmd = Command::new(&program);
        cmd.args(&args[1..])
            .env_clear()
            .env("PATH", SEARCH_PATH.join(":"))
            // The old script died with "HOME: unbound variable" under a cleared environment: set what tools need.
            .env("HOME", Self::home())
            .env("LANG", "C")
            .env("LC_ALL", "C")
            .env("TERM", "dumb")
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return Output::fail(126, &format!("{name}: permission denied")),
            Err(e) => return Output::fail(127, &format!("{name}: {e}")),
        };
        let out = drain(child.stdout.take().expect("piped"));
        let err = drain(child.stderr.take().expect("piped"));
        let started = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if started.elapsed() >= limit => break None,
                Ok(None) => thread::sleep(Duration::from_millis(10)),
                Err(e) => return Output::fail(127, &format!("{name}: {e}")),
            }
        };
        match status {
            Some(s) => {
                let text = |h: thread::JoinHandle<Vec<u8>>| String::from_utf8_lossy(&h.join().unwrap_or_default()).into_owned();
                Output { code: s.code().unwrap_or(-1), stdout: text(out), stderr: text(err) }
            }
            None => {
                // Ask it to stop. It is never SIGKILLed: these are package tools. A reaper thread collects it
                // whenever it does exit, so no zombie is left behind.
                let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(child.id() as i32), nix::sys::signal::Signal::SIGTERM);
                let (tx, rx) = mpsc::channel();
                thread::spawn(move || {
                    let _ = tx.send(child.wait());
                    let _ = (out.join(), err.join());
                });
                let _ = rx.recv_timeout(TERM_GRACE);
                Output::fail(124, &format!("{name}: timed out after {}s", limit.as_secs()))
            }
        }
    }

    fn has_tool(&self, name: &str) -> bool {
        find_tool(name).is_some()
    }

    fn is_root(&self) -> bool {
        nix::unistd::geteuid().is_root()
    }

    fn running_kernel(&self) -> String {
        std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default()
    }

    fn hostname(&self) -> String {
        std::fs::read_to_string("/proc/sys/kernel/hostname").map(|s| s.trim().to_string()).unwrap_or_default()
    }

    fn read_file(&self, path: &str) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn modified(&self, path: &str) -> std::io::Result<SystemTime> {
        std::fs::metadata(path)?.modified()
    }

    fn now(&self) -> SystemTime {
        SystemTime::now()
    }
}

/// The environment every command of the engine runs in: nothing is inherited, and what tools need is set explicitly.
fn command_for(program: &Path, args: &[&str], env: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .env_clear()
        .env("PATH", SEARCH_PATH.join(":"))
        .env("HOME", SystemHost::home())
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .env("TERM", "dumb")
        .envs(env.iter().copied())
        .stdin(Stdio::null());
    cmd
}

/// A longest line kept whole in a log; a longer one is cut (a runaway tool must not fill the log with one line).
const MAX_LINE_CHARS: usize = 2000;

/// What a line of tool output looks like in a log: no carriage returns (a progress meter keeps only its last
/// state), no control characters, bounded.
pub fn clean_line(raw: &str) -> String {
    let last = raw.rsplit('\r').next().unwrap_or(raw);
    last.chars().filter(|c| !c.is_control() || *c == '\t').take(MAX_LINE_CHARS).collect()
}

/// How long to keep reading after the command itself has ended: a daemon it started may still hold the pipe open.
const PIPE_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);

impl ApplyHost for SystemHost {
    fn exec(&self, args: &[&str], env: &[(&str, &str)], ctl: &dyn Control, sink: &mut dyn FnMut(&str)) -> i32 {
        use std::os::unix::process::CommandExt;
        let Some(name) = args.first() else { return 127 };
        let Some(program) = find_tool(name) else {
            sink(&format!("{name}: command not found"));
            return 127;
        };
        let Ok((reader, writer)) = std::io::pipe() else {
            sink("could not create a pipe for the command's output");
            return 127;
        };
        let Ok(writer2) = writer.try_clone() else { return 127 };
        let mut cmd = command_for(&program, &args[1..], env);
        // Its own process group: the daemon's interrupt (SIGINT, then SIGTERM) reaches the command and whatever it
        // started, and never the daemon itself.
        cmd.process_group(0).stdout(writer).stderr(writer2);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                sink(&format!("{name}: {e}"));
                return if e.kind() == std::io::ErrorKind::PermissionDenied { 126 } else { 127 };
            }
        };
        drop(cmd); // the parent's copies of the pipe's write end must close, or reading would never see the end
        ctl.child_started(child.id() as i32);
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        thread::spawn(move || {
            let mut reader = std::io::BufReader::new(reader);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                // Lines, but never more than 64 KB at a time.
                match (&mut reader).take(65_536).read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if tx.send(buf.clone()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let mut emit = |bytes: &[u8]| {
            let text = String::from_utf8_lossy(bytes);
            sink(&clean_line(text.trim_end_matches('\n')));
        };
        let mut exited_at: Option<Instant> = None;
        let mut status = None;
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(bytes) => {
                    emit(&bytes);
                    if exited_at.is_some() {
                        exited_at = Some(Instant::now()); // still flowing: the quiet period starts over
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if status.is_none() {
                status = child.try_wait().ok().flatten();
                if status.is_some() {
                    exited_at = Some(Instant::now());
                }
            }
            if exited_at.is_some_and(|t| t.elapsed() >= PIPE_DRAIN_AFTER_EXIT) {
                break;
            }
        }
        let status = status.or_else(|| child.wait().ok());
        ctl.child_finished();
        status.and_then(|s| s.code()).unwrap_or(-1)
    }

    fn sleep(&self, duration: Duration, ctl: &dyn Control) {
        let end = Instant::now() + duration;
        while !ctl.cancelled() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            thread::sleep(left.min(Duration::from_millis(500)));
        }
    }

    fn inhibit(&self, why: &str) -> Option<Box<dyn Send>> {
        if !Path::new("/run/systemd/system").is_dir() {
            return None;
        }
        let tool = find_tool("systemd-inhibit")?;
        let sleeper = find_tool("sleep")?;
        let sleeper = sleeper.to_string_lossy().into_owned();
        // The lock lives as long as this helper does. `sleep` is only ever a placeholder; the helper is stopped with
        // SIGTERM to its whole group when the guard drops.
        let child = spawn_inhibitor(&tool, why, &sleeper)?;
        Some(Box::new(child))
    }
}

/// `systemd-inhibit` holding a block lock on shutdown and sleep around a long sleep, in its own process group.
fn spawn_inhibitor(tool: &Path, why: &str, sleeper: &str) -> Option<InhibitGuard> {
    spawn_holder(tool, &["--what=shutdown:sleep", "--who=overseer", &format!("--why={why}"), "--mode=block", sleeper, "86400"])
}

fn spawn_holder(program: &Path, args: &[&str]) -> Option<InhibitGuard> {
    use std::os::unix::process::CommandExt;
    let mut cmd = command_for(program, args, &[]);
    cmd.process_group(0).stdout(Stdio::null()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    // A holder that fails at once (no permission, no logind) holds nothing.
    thread::sleep(Duration::from_millis(300));
    if child.try_wait().ok().flatten().is_some() {
        return None;
    }
    Some(InhibitGuard { child: Some(child) })
}

/// Stops the inhibitor helper (and the placeholder it runs) when dropped.
#[derive(Debug)]
pub struct InhibitGuard {
    child: Option<std::process::Child>,
}

impl Drop for InhibitGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(child.id() as i32), nix::sys::signal::Signal::SIGTERM);
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_a_fixed_program_with_a_cleared_environment() {
        let h = SystemHost::new();
        let o = h.run(&["env"], &[("OVERSEER_PROBE", "1")]);
        assert_eq!(o.code, 0);
        let keys: Vec<&str> = o.stdout.lines().filter_map(|l| l.split('=').next()).collect();
        for needed in ["PATH", "HOME", "LANG", "LC_ALL", "OVERSEER_PROBE"] {
            assert!(keys.contains(&needed), "{needed} missing: {keys:?}");
        }
        assert!(!keys.contains(&"USER") && !keys.contains(&"SSH_AUTH_SOCK") && !keys.contains(&"XDG_RUNTIME_DIR"), "{keys:?}");
        assert!(o.stdout.contains("LC_ALL=C\n"));
    }

    #[test]
    fn a_missing_program_is_127_and_a_path_is_never_accepted() {
        let h = SystemHost::new();
        assert_eq!(h.run(&["definitely-not-installed-tool"], &[]).code, 127);
        assert_eq!(h.run(&["/bin/echo", "x"], &[]).code, 127, "only names, looked up in the system directories");
        assert_eq!(h.run(&["../../bin/echo", "x"], &[]).code, 127);
        assert!(!h.has_tool("definitely-not-installed-tool") && !h.has_tool("") && h.has_tool("sh"));
    }

    #[test]
    fn captures_both_streams_and_the_exit_code() {
        let h = SystemHost::new();
        let o = h.run(&["sh", "-c", "echo out; echo err >&2; exit 3"], &[]);
        assert_eq!((o.code, o.stdout.as_str(), o.stderr.as_str()), (3, "out\n", "err\n"));
        assert_eq!(h.run(&["sh", "-c", "cat"], &[]).stdout, "", "stdin is closed, not inherited");
    }

    #[test]
    fn a_hung_command_times_out_with_124_and_is_asked_to_stop_not_killed() {
        let h = SystemHost::with_timeout(Duration::from_millis(300));
        let started = Instant::now();
        let o = h.run(&["sleep", "30"], &[]);
        assert_eq!(o.code, 124);
        assert!(o.stderr.contains("timed out"), "{o:?}");
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn output_is_bounded_and_decoded_lossily() {
        let h = SystemHost::new();
        let o = h.run(&["sh", "-c", "printf 'a\\377b'"], &[]);
        assert_eq!(o.stdout, "a\u{fffd}b");
    }

    // ---- the mutating side: the same discipline, plus streaming and an interrupt path

    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    #[derive(Default)]
    struct Watch {
        pgid: AtomicI32,
        finished: AtomicUsize,
    }
    impl Control for Watch {
        fn cancelled(&self) -> bool {
            false
        }
        fn child_started(&self, pgid: i32) {
            self.pgid.store(pgid, Ordering::SeqCst);
        }
        fn child_finished(&self) {
            self.finished.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn run(args: &[&str]) -> (i32, Vec<String>) {
        let mut lines = Vec::new();
        let code = SystemHost::new().exec(args, &[], &NoControl, &mut |l| lines.push(l.to_string()));
        (code, lines)
    }

    #[test]
    fn exec_streams_both_streams_line_by_line_and_returns_the_exit_code() {
        let (code, lines) = run(&["sh", "-c", "echo one; echo two >&2; echo three; exit 7"]);
        assert_eq!(code, 7);
        assert_eq!(lines, ["one", "two", "three"]);
    }

    #[test]
    fn exec_flushes_a_last_line_with_no_newline_and_keeps_only_the_final_state_of_a_progress_meter() {
        assert_eq!(run(&["sh", "-c", "printf 'no newline'"]).1, ["no newline"]);
        assert_eq!(run(&["sh", "-c", "printf 'a\\rb\\rc\\n'"]).1, ["c"]);
        assert_eq!(run(&["sh", "-c", "printf 'x\\000y\\033[31mz\\n'"]).1, ["xy[31mz"], "control characters never reach a log");
    }

    #[test]
    fn exec_bounds_a_runaway_line_and_decodes_lossily() {
        let (_, lines) = run(&["sh", "-c", "head -c 100000 /dev/zero | tr '\\0' 'a'; echo; printf 'a\\377b\\n'"]);
        assert!(lines[0].len() <= 2000 && lines[0].starts_with("aaaa"), "{}", lines[0].len());
        assert_eq!(lines.last().unwrap(), "a\u{fffd}b");
    }

    #[test]
    fn exec_runs_with_a_cleared_environment_closed_stdin_and_only_what_it_is_given() {
        let h = SystemHost::new();
        let mut lines = Vec::new();
        let code = h.exec(&["env"], &[("DEBIAN_FRONTEND", "noninteractive")], &NoControl, &mut |l| lines.push(l.to_string()));
        assert_eq!(code, 0);
        let keys: Vec<&str> = lines.iter().filter_map(|l| l.split('=').next()).collect();
        for needed in ["PATH", "HOME", "LANG", "LC_ALL", "TERM", "DEBIAN_FRONTEND"] {
            assert!(keys.contains(&needed), "{needed} missing: {keys:?}");
        }
        assert!(!keys.contains(&"USER") && !keys.contains(&"SSH_AUTH_SOCK") && !keys.contains(&"SUDO_PASSWORD"), "{keys:?}");
        assert_eq!(run(&["sh", "-c", "cat; echo end"]).1, ["end"], "stdin is closed, not inherited");
    }

    #[test]
    fn exec_names_only_programs_in_the_system_directories() {
        assert_eq!(run(&["definitely-not-installed-tool"]).0, 127);
        assert_eq!(run(&["/bin/echo", "x"]).0, 127);
        let (code, lines) = run(&["../../bin/echo", "x"]);
        assert_eq!((code, lines.len()), (127, 1));
    }

    #[test]
    fn exec_reports_its_process_group_so_an_interrupt_reaches_the_command_and_its_children() {
        let watch = Watch::default();
        let mut lines = Vec::new();
        // `cat /proc/self/stat` prints cat's own process group (field 5), which is the group the command was put in.
        let code = SystemHost::new().exec(&["sh", "-c", "cat /proc/self/stat"], &[], &watch, &mut |l| lines.push(l.to_string()));
        assert_eq!(code, 0);
        let group: i32 = lines[0].rsplit(") ").next().unwrap().split_whitespace().nth(2).unwrap().parse().unwrap();
        assert_eq!(group, watch.pgid.load(Ordering::SeqCst));
        assert!(group > 1 && group != nix::unistd::getpgrp().as_raw(), "its own group, never the caller's");
        assert_eq!(watch.finished.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_sigterm_to_the_reported_group_ends_the_command_and_exec_returns() {
        struct Stopper(Mutex<Option<std::thread::JoinHandle<()>>>);
        impl Control for Stopper {
            fn cancelled(&self) -> bool {
                false
            }
            fn child_started(&self, pgid: i32) {
                *self.0.lock().unwrap() = Some(thread::spawn(move || {
                    thread::sleep(Duration::from_millis(300));
                    let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(pgid), nix::sys::signal::Signal::SIGTERM);
                }));
            }
        }
        let ctl = Stopper(Mutex::new(None));
        let started = Instant::now();
        let code = SystemHost::new().exec(&["sleep", "30"], &[], &ctl, &mut |_| {});
        assert!(started.elapsed() < Duration::from_secs(8), "returned after {:?}", started.elapsed());
        assert_ne!(code, 0, "a command ended by a signal did not succeed");
    }

    #[test]
    fn a_daemon_a_command_leaves_behind_does_not_keep_exec_waiting() {
        let started = Instant::now();
        let (code, lines) = run(&["sh", "-c", "sleep 6 & echo started"]);
        assert_eq!((code, lines.as_slice()), (0, &["started".to_string()][..]));
        assert!(started.elapsed() < Duration::from_secs(5), "waited {:?} for a lingering child", started.elapsed());
    }

    #[test]
    fn sleep_returns_early_when_the_run_is_interrupted() {
        struct Now;
        impl Control for Now {
            fn cancelled(&self) -> bool {
                true
            }
        }
        let started = Instant::now();
        SystemHost::new().sleep(Duration::from_secs(30), &Now);
        assert!(started.elapsed() < Duration::from_secs(1));
        let started = Instant::now();
        SystemHost::new().sleep(Duration::from_millis(120), &NoControl);
        assert!(started.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn the_inhibitor_holder_and_everything_under_it_stop_when_the_guard_is_dropped() {
        let sleeper = find_tool("sleep").unwrap();
        let guard = spawn_holder(&sleeper, &["30"]).expect("a holder that keeps running holds the lock");
        let pgid = guard.child.as_ref().unwrap().id() as i32;
        assert!(Path::new(&format!("/proc/{pgid}")).exists());
        drop(guard);
        assert!(!Path::new(&format!("/proc/{pgid}")).exists(), "the holder was stopped and collected");
        // A holder that cannot start the lock (it exits at once) holds nothing, and says so.
        assert!(spawn_holder(&find_tool("true").unwrap(), &[]).is_none());
    }
}

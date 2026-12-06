//! What the reference cannot say about the update run: interruption, the lock, privileges, the files it leaves
//! behind, and the promises that hold for every run (nothing is killed, rebooted or restarted).

use overseer_engine::apply::{EXIT_INTERRUPTED, EXIT_LOCKED, EXIT_USAGE};
use overseer_engine::testing::ScriptedHost;
use overseer_engine::{ApplyHost, ApplyOptions, Control, Engine, EngineError, NoControl, Output};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const APT_YES: &str = "apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold";

/// A host that is ready for a run with one pending upgrade.
fn host() -> ScriptedHost {
    ScriptedHost::healthy()
        .root(true)
        .stdout("apt-get --version", "apt 2.7.14 (amd64)\n")
        .stdout("dpkg --audit", "")
        .stdout("df -hT / /boot /boot/efi", "Filesystem Type Size Used Avail Use% Mounted on\n/dev/sda2 ext4 100G 50G 50G 50% /\n")
        .stdout("apt-get --simulate full-upgrade", "Inst foo [1.0] (2.0 repo [amd64])\n")
        .exec_on(&format!("{APT_YES} full-upgrade"), vec![(0, "Unpacking foo (2.0) ...\nSetting up foo (2.0) ...")])
}

fn engine(host: &Arc<ScriptedHost>) -> Engine {
    Engine::with_executor(host.clone() as Arc<dyn ApplyHost>, "/etc/update-clean/policy.conf")
}

fn opts(dir: &Path) -> ApplyOptions {
    ApplyOptions { lock_path: dir.join("run.lock"), log_dir: Some(dir.join("logs")), ..ApplyOptions::default() }
}

/// Says "interrupted" once it has been asked `after` times (the run asks between its commands).
struct CancelAfter {
    asked: AtomicUsize,
    after: usize,
}

impl Control for CancelAfter {
    fn cancelled(&self) -> bool {
        self.asked.fetch_add(1, Ordering::SeqCst) >= self.after
    }
}

#[test]
fn a_run_writes_a_private_log_a_summary_and_last_run_json_and_streams_the_same_lines() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(host());
    let mut lines = Vec::new();
    let outcome = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |l| lines.push(l.to_string())).unwrap();
    assert_eq!(outcome.exit_code, 0, "{:?}", outcome.error);

    let log = outcome.log_path.clone().expect("a log file");
    assert_eq!(log.parent().unwrap(), dir.path().join("logs"));
    let on_disk = std::fs::read_to_string(&log).unwrap();
    for line in &lines {
        assert!(on_disk.contains(line.as_str()), "the file lacks a line the job log has: {line}");
    }
    assert!(on_disk.contains("Inst foo [1.0] (2.0 repo [amd64])"), "the raw simulation goes to the file");
    assert!(lines.iter().any(|l| l == "     Setting up foo (2.0) ..."), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("1/13")) && lines.iter().any(|l| l.contains("13/13")), "{lines:?}");
    assert!(lines.last().unwrap().starts_with("update-clean-restart: action=none"), "the verdict line comes last");

    let summary = std::fs::read_to_string(log.with_extension("json")).unwrap();
    assert_eq!(std::fs::read_to_string(dir.path().join("logs/last-run.json")).unwrap(), summary);
    let parsed: serde_json::Value = serde_json::from_str(&summary).unwrap();
    assert_eq!(parsed["mode"], "apply");
    assert_eq!(parsed["changes"]["upgrade"], 1);
    assert_eq!(parsed["log"], log.display().to_string());
    for p in [&log, &log.with_extension("json"), &dir.path().join("logs/last-run.json")] {
        assert_eq!(std::fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o600, "{}", p.display());
    }
    assert_eq!(std::fs::metadata(dir.path().join("logs")).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn nobody_without_root_can_run_it_and_nothing_is_asked_of_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(host().root(false));
    let outcome = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |_| {}).unwrap();
    assert_eq!(outcome.exit_code, EXIT_USAGE);
    assert!(outcome.error.as_deref().unwrap().contains("needs root"), "{:?}", outcome.error);
    assert!(host.events().is_empty() && host.inhibitions() == 0 && !dir.path().join("logs").exists());
}

#[test]
fn a_second_run_is_turned_away_with_the_lock_holders_pid_and_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let held = overseer_engine::lock::acquire(&dir.path().join("run.lock")).unwrap();
    let host = Arc::new(host());
    let mut lines = Vec::new();
    let outcome = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |l| lines.push(l.to_string())).unwrap();
    assert_eq!(outcome.exit_code, EXIT_LOCKED);
    assert!(outcome.error.as_deref().unwrap().contains(&format!("pid {}", std::process::id())), "{:?}", outcome.error);
    assert!(host.mutations().is_empty(), "{:?}", host.mutations());
    assert!(outcome.log_path.is_none(), "no log is started for a run that never began");
    drop(held);
    let again = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |_| {}).unwrap();
    assert_eq!(again.exit_code, 0, "the lock is released when the run ends: {:?}", again.error);
    let third = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |_| {}).unwrap();
    assert_eq!(third.exit_code, 0, "and again after that run");
}

#[test]
fn an_interrupt_stops_the_run_before_the_next_command_with_130_and_a_summary() {
    let dir = tempfile::tempdir().unwrap();
    for after in [0, 1, 4, 7, 9] {
        let host = Arc::new(host());
        let ctl = CancelAfter { asked: AtomicUsize::new(0), after };
        let mut lines = Vec::new();
        let outcome = engine(&host).apply(&opts(dir.path()), &ctl, &mut |l| lines.push(l.to_string())).unwrap();
        assert!(outcome.interrupted(), "after {after} questions: exit {} {:?}", outcome.exit_code, outcome.error);
        assert_eq!(outcome.exit_code, EXIT_INTERRUPTED);
        assert_eq!(outcome.error.as_deref(), Some("interrupted"));
        assert_eq!(outcome.summary["ok"], false);
        assert!(lines.iter().any(|l| l.contains("INTERRUPTED")), "{lines:?}");
        let all = host.mutations();
        // The run asks before and after each command, so command k starts only if question 2k said "carry on".
        assert!(all.len() <= after.div_ceil(2), "the run kept going after the interrupt (asked {after}): {all:?}");
        let done = std::fs::read_to_string(dir.path().join("logs/last-run.json")).unwrap();
        assert!(done.contains("\"exit_code\": 130"), "{done}");
    }
}

#[test]
fn an_interrupt_during_the_upgrade_command_is_not_reported_as_success_or_as_a_failed_command() {
    // The command comes back non-zero because it was interrupted: that is an interruption, not "command failed".
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(host().exec_on(&format!("{APT_YES} full-upgrade"), vec![(130, "got SIGINT")]));
    struct StopOnUpgrade<'a>(&'a ScriptedHost);
    impl Control for StopOnUpgrade<'_> {
        fn cancelled(&self) -> bool {
            self.0.mutations().iter().any(|m| m.ends_with("full-upgrade"))
        }
    }
    let ctl = StopOnUpgrade(&host);
    let outcome = engine(&host).apply(&opts(dir.path()), &ctl, &mut |_| {}).unwrap();
    assert_eq!(outcome.exit_code, EXIT_INTERRUPTED, "{:?}", outcome.error);
    assert_eq!(host.mutations().last().unwrap(), &format!("{APT_YES} full-upgrade"), "nothing ran after it");
}

#[test]
fn an_unusable_policy_file_stops_before_anything_starts() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(host().file("/etc/update-clean/policy.conf", "hold x\nfrobnicate\n"));
    let err = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |_| {}).unwrap_err();
    assert!(matches!(&err, EngineError::Policy(m) if m.contains("policy.conf:2") && m.contains("frobnicate")), "{err}");
    assert!(host.events().is_empty() && host.inhibitions() == 0);
}

#[test]
fn a_read_only_engine_refuses_to_apply() {
    let host: Arc<dyn overseer_engine::Host> = Arc::new(host());
    let engine = Engine::new(host, "/etc/update-clean/policy.conf");
    assert!(!engine.can_apply());
    let err = engine.apply(&ApplyOptions::default(), &NoControl, &mut |_| {}).unwrap_err();
    assert!(err.to_string().contains("without the ability"), "{err}");
}

#[test]
fn the_failure_note_says_why_in_one_plain_sentence() {
    let dir = tempfile::tempdir().unwrap();
    // A problem found after the run: finished, with problems.
    let host = Arc::new(host().on("dpkg --audit", Output::ok("The following packages are only half configured:\n foo\n")));
    let outcome = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |_| {}).unwrap();
    assert_eq!(outcome.exit_code, 1);
    assert_eq!(outcome.failure_note(), "dpkg reported an inconsistent or incomplete package state");
    // Two problems after a finished run.
    let host = Arc::new(host_with_two_problems());
    let outcome = engine(&host).apply(&opts(dir.path()), &NoControl, &mut |_| {}).unwrap();
    assert_eq!(outcome.exit_code, 4, "{:?}", outcome.error);
    assert!(outcome.failure_note().starts_with("finished with 2 problems; first: "), "{}", outcome.failure_note());
}

fn host_with_two_problems() -> ScriptedHost {
    host()
        .tool("dkms")
        .stdout("dkms status", "nvidia/580, 7.0.0-43-generic, x86_64: installed\nnvidia/580, 7.0.0-44-generic, x86_64: built\nzfs/2.3, 7.0.0-43-generic, x86_64: installed\n")
        .stdout(
            r"dpkg-query -W -f=${Package}\t${db:Status-Abbrev}\n linux-image-[0-9]*",
            "linux-image-7.0.0-43-generic \tii \nlinux-image-7.0.0-44-generic \tii \n",
        )
}

/// A promise that holds by construction, checked against the source: nothing in the engine can SIGKILL a package
/// tool, and the only process-ending signal it sends is SIGTERM (to a command that overran, never SIGKILL).
#[test]
fn the_engine_source_never_sigkills_anything() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(&src).unwrap().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // Strip comments and string literals' worth of prose: look at code lines only.
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            for bad in ["SIGKILL", ".kill()", "kill -9", "libc::kill"] {
                assert!(!code.contains(bad), "{}:{}: {line}", path.display(), n + 1);
            }
        }
    }
}

//! The real `overseer` binary against the real daemon chain (in-process servers, fake engine).

use overseer_exec::{Config as ExecConfig, Executor};
use overseer_proto::client::Client;
use overseer_proto::{Operation, Reply};
use overseerd::Config;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

const APT: &str = include_str!("../../overseer-exec/tests/fixtures/fake-apt.sh");
const SYSTEMCTL: &str = include_str!("../../overseer-exec/tests/fixtures/fake-systemctl.sh");
const DPKG: &str = include_str!("../../overseer-exec/tests/fixtures/fake-dpkg.sh");
const JOURNALCTL: &str = include_str!("../../overseer-exec/tests/fixtures/fake-journalctl.sh");
const APT_MARK: &str = include_str!("../../overseer-exec/tests/fixtures/fake-apt-mark.sh");
const PS: &str = include_str!("../../overseer-exec/tests/fixtures/fake-ps.sh");
const WHO: &str = include_str!("../../overseer-exec/tests/fixtures/fake-who.sh");
const VIRSH: &str = include_str!("../../overseer-exec/tests/fixtures/fake-virsh.sh");
const DOCKER: &str = include_str!("../../overseer-exec/tests/fixtures/fake-docker.sh");

struct Rig {
    _dir: tempfile::TempDir,
    socket: PathBuf,
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

async fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fake.conf"), "STEPS=2\nDELAY=0.02\nACTION=reboot\n").unwrap();
    let me = nix::unistd::getuid().as_raw();
    let ecfg = ExecConfig {
        socket: dir.path().join("e").join("exec.sock"),
        state_dir: dir.path().join("state"),
        apt_get: script(dir.path(), "fake-apt.sh", APT),
        systemctl: script(dir.path(), "fake-systemctl.sh", SYSTEMCTL),
        dpkg: script(dir.path(), "fake-dpkg.sh", DPKG),
        apt_mark: script(dir.path(), "fake-apt-mark.sh", APT_MARK),
        policy_file: dir.path().join("policy.conf"),
        ps: script(dir.path(), "fake-ps.sh", PS),
        who: script(dir.path(), "fake-who.sh", WHO),
        virsh: script(dir.path(), "fake-virsh.sh", VIRSH),
        docker: script(dir.path(), "fake-docker.sh", DOCKER),
        sh: PathBuf::from("/bin/sh"),
        hooks_dir: dir.path().join("hooks"),
        hook_uid: nix::unistd::getuid().as_raw(),
        boot_id_path: dir.path().join("boot_id"),
        hostname_path: dir.path().join("hostname"),
        minute_secs: 1,
        poll: Duration::from_millis(40),
        loadavg_path: dir.path().join("no-loadavg"),
        unit_dir: dir.path().join("units"),
        sshd: dir.path().join("no-sshd"),
        guard_rescue_secs: 90,
        allowed_uids: vec![me],
        socket_gid: None,
        account_record: dir.path().join("install.json"),
        account: overseer_exec::AccountConfig::production(),
        grace: Duration::from_secs(30),
        probe_timeout: Duration::from_secs(20),
        zoneinfo_dir: dir.path().join("no-zoneinfo"),
        host_zone: Some("America/Chicago".into()),
        settings_limits: overseer_exec::SettingsLimits::production(),
        journalctl: script(dir.path(), "fake-journalctl.sh", JOURNALCTL),
        proc_dir: dir.path().join("proc"),
        uptime_path: dir.path().join("uptime"),
    };
    let exec_socket = ecfg.socket.clone();
    let listener = overseer_exec::bind(&ecfg).unwrap();
    let fixture = overseer_engine::testing::FixtureHost::new(dir.path().join("fake.conf"));
    let native = overseer_engine::Engine::with_executor(std::sync::Arc::new(fixture), overseer_engine::policy::SYSTEM_POLICY)
        .with_run_paths(dir.path().join("run.lock"), Some(dir.path().join("run-logs")));
    tokio::spawn(overseer_exec::serve(Executor::with_engine(ecfg, native).unwrap(), listener));
    let cfg = Config {
        socket: dir.path().join("d").join("overseerd.sock"),
        exec_socket,
        audit_log: dir.path().join("audit.jsonl"),
        client_groups: vec![],
        extra_uids: vec![me],
        access_file: None,
        access_owner: 0,
        max_connections: 8,
        exec_timeout: Duration::from_secs(30),
    };
    let socket = cfg.socket.clone();
    let listener = overseerd::bind(&cfg).unwrap();
    tokio::spawn(overseerd::serve(cfg, listener));
    Rig { _dir: dir, socket }
}

fn overseer(r: &Rig, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_overseer")).arg("--socket").arg(&r.socket).args(args).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}
fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn status_plan_and_verdict_print_readable_text_and_json() {
    let r = rig().await;
    let o = overseer(&r, &["status"]);
    assert!(o.status.success() && out(&o).contains("queue: open"), "{}", out(&o));
    let o = overseer(&r, &["plan"]);
    assert!(out(&o).contains("libtiff6") && out(&o).contains("changes pending"), "{}", out(&o));
    let o = overseer(&r, &["--json", "plan"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["kind"], "plan");
    let o = overseer(&r, &["verdict"]);
    assert!(out(&o).contains("Restart verdict") && out(&o).contains("reboot"), "{}", out(&o));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn apply_follows_the_log_and_exits_with_the_jobs_result() {
    let r = rig().await;
    let o = overseer(&r, &["apply", "--packages", "libtiff6"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    assert!(out(&o).contains("apt -y") || out(&o).contains("Setting up packages"), "{}", out(&o));
    let o = overseer(&r, &["apply"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).contains("stage 1"), "{}", out(&o));
    let o = overseer(&r, &["jobs"]);
    assert!(out(&o).contains("apply all") && out(&o).contains("ok"), "{}", out(&o));
}

/// Audit 2026-12-06: a reply that carries a log has a size limit, so `overseer log` has to read on until nothing more
/// comes; before, it printed the first reply's worth and stopped without a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn log_prints_the_whole_log_even_when_it_takes_several_replies() {
    let r = rig().await;
    std::fs::write(r._dir.path().join("fake.conf"), "STEPS=2600\nDELAY=0\nACTION=reboot\n").unwrap();
    let o = overseer(&r, &["apply", "--detach"]);
    assert!(o.status.success(), "{}", err(&o));
    let id = out(&o).trim().to_string();
    // wait until the job is over
    for _ in 0..200 {
        if out(&overseer(&r, &["jobs"])).contains("ok") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let o = overseer(&r, &["log", &id]);
    let text = out(&o);
    assert!(text.lines().count() > 2000, "more than one reply's worth of lines: {}", text.lines().count());
    assert!(text.contains("stage 2600"), "the last stage of the run is in the output");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refusals_exit_nonzero_with_the_reason() {
    let r = rig().await;
    let o = overseer(&r, &["apply", "--packages", "openssh-server"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("not in the current plan"), "{}", err(&o));
    let o = overseer(&r, &["reboot", "--verdict-id", "0000000000000000"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("changed"), "{}", err(&o));
    let o = overseer(&r, &["reboot", "--current"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("--current --yes"), "{}", err(&o));
    // An option-looking name is rejected twice over: clap refuses it as a flag (usage error 2), and when it is
    // forced through as a value, the name validation refuses it (1). Either way no job starts.
    let o = overseer(&r, &["apply", "--packages", "--force-yes"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    let o = overseer(&r, &["apply", "--packages=--force-yes"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("not a valid package name"), "{}", err(&o));
    assert!(out(&overseer(&r, &["jobs"])).contains("no jobs yet"), "a rejected name must not leave a job");
    let o = overseer(&r, &["hold"]);
    assert!(out(&o).is_empty() && err(&o).contains("queue held"), "text mode is unchanged: {}{}", out(&o), err(&o));
    let o = overseer(&r, &["apply"]);
    assert!(err(&o).contains("held"), "{}", err(&o));
    // --json prints the daemon's reply on stdout for hold and resume, and nothing on stderr. `interrupt` takes the same
    // flag through the same helper; with no job running it is refused like every other refusal (exit 1, nothing on stdout).
    let o = overseer(&r, &["--json", "interrupt"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(out(&o).is_empty() && err(&o).contains("no job is running"), "{}{}", out(&o), err(&o));
    for cmd in ["hold", "resume"] {
        let o = overseer(&r, &["--json", cmd]);
        assert!(o.status.success() && err(&o).is_empty(), "{cmd}: {}", err(&o));
        let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap_or_else(|e| panic!("{cmd}: {e}: {}", out(&o)));
        assert_eq!(v["kind"], "done", "{cmd}: {v}");
    }
    overseer(&r, &["resume"]);
    assert_eq!(overseer(&r, &["apply"]).status.code(), Some(0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn service_commands_run_allowed_units_and_refuse_protected_ones() {
    let r = rig().await;
    let o = overseer(&r, &["service", "stop", "cups.service"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    assert!(out(&o).contains("systemctl stop cups.service"), "{}", out(&o));
    let o = overseer(&r, &["service", "stop", "sshd.service"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("cannot be controlled from here"), "{}", err(&o));
    assert_eq!(overseer(&r, &["service", "mask", "cups.service"]).status.code(), Some(2), "unknown actions are a usage error");
    assert_eq!(overseer(&r, &["service", "stop", "not-a-unit"]).status.code(), Some(1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reboot_with_current_and_yes_goes_through() {
    let r = rig().await;
    let o = overseer(&r, &["reboot", "--current", "--yes"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(err(&o).contains("reboot accepted"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_bridge_relays_the_protocol_over_stdio_like_ssh_would() {
    let r = rig().await;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_overseer"))
        .arg("--socket")
        .arg(&r.socket)
        .arg("bridge")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut c = Client::new(tokio::io::BufReader::new(child.stdout.take().unwrap()), child.stdin.take().unwrap());
    let Reply::Status { status } = c.call(Operation::Status {}).await.unwrap() else { panic!() };
    assert!(!status.daemon_version.is_empty() && !status.held);
    let Reply::Plan { exit, .. } = c.call(Operation::Plan { options: Default::default() }).await.unwrap() else { panic!() };
    assert_eq!(exit, 10);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_can_read_and_edit_the_policy_through_typed_commands() {
    let r = rig().await;
    let o = overseer(&r, &["policy", "show"]);
    assert!(
        o.status.success() && out(&o).contains("policy revision 0") && out(&o).contains("before a reboot:\n  (nothing)"),
        "{}",
        out(&o)
    );
    assert!(out(&overseer(&r, &["busy"])).contains("idle:"));
    // add one task of each place, with a note and a label saying who added it
    let o = overseer(
        &r,
        &[
            "task",
            "add",
            "--when",
            "before",
            "--kind",
            "shutdown-vms",
            "--id",
            "stop-vms",
            "--title",
            "Shut the VMs down",
            "--names",
            "macOS,win-guest",
            "--minutes",
            "15",
            "--note",
            "CI guests must stop cleanly first",
            "--source",
            "claude",
        ],
    );
    assert!(o.status.success(), "{} {}", out(&o), err(&o));
    assert!(
        out(&o).contains("stop-vms")
            && out(&o).contains("shut down macOS, win-guest (up to 15 min)")
            && out(&o).contains("CI guests must stop cleanly first"),
        "{}",
        out(&o)
    );
    let o = overseer(
        &r,
        &[
            "task",
            "add",
            "--when",
            "after",
            "--kind",
            "start-vms",
            "--id",
            "start-vms",
            "--title",
            "Bring the VMs back",
            "--continue-on-failure",
        ],
    );
    assert!(
        o.status.success() && out(&o).contains("[continues on failure]") && out(&o).contains("the VMs that were running before"),
        "{}",
        out(&o)
    );
    // the JSON is the document an agent edits and sends back
    let o = overseer(&r, &["--json", "policy", "show"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["revision"], 2);
    assert_eq!(v["policy"]["before_reboot"][0]["source"], "claude");
    assert!(!v["policy"]["before_reboot"][0]["added_by"].as_str().unwrap().is_empty(), "the daemon records who saved it");
    // disable, then remove
    assert!(out(&overseer(&r, &["task", "disable", "stop-vms"])).contains("[disabled]"));
    assert!(overseer(&r, &["task", "enable", "stop-vms"]).status.success());
    let o = overseer(&r, &["task", "remove", "start-vms"]);
    assert!(o.status.success() && !out(&o).contains("start-vms"), "{}", out(&o));
    let o = overseer(&r, &["task", "remove", "nope"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("no task"), "{}", err(&o));
    // there is no way to ask for a command, and bad input is refused before it is saved
    let o = overseer(&r, &["task", "add", "--when", "before", "--kind", "run-hook", "--id", "x", "--title", "x"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("--hook"), "{}", err(&o));
    let o = overseer(&r, &["task", "add", "--when", "before", "--kind", "start-vms", "--id", "late", "--title", "wrong place"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("does not belong before a reboot"), "{}", err(&o));
    let o =
        overseer(&r, &["task", "add", "--when", "before", "--kind", "run-hook", "--id", "evil", "--title", "x", "--hook", "../../bin/sh"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    // a whole document can be sent back, and a stale revision is refused
    let file = r._dir.path().join("p.json");
    std::fs::write(&file, serde_json::to_string(&v["policy"]).unwrap()).unwrap();
    let o = overseer(&r, &["policy", "set", "--file", file.to_str().unwrap()]);
    assert!(o.status.success(), "{} {}", out(&o), err(&o));
    let o = overseer(&r, &["policy", "set", "--file", file.to_str().unwrap(), "--expect-revision", "1"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("changed since you read it"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn who_may_call_and_which_account_runs_it_are_shown_and_changed_by_commands() {
    let r = rig().await;
    let me = nix::unistd::User::from_uid(nix::unistd::getuid()).unwrap().unwrap().name;
    let o = overseer(&r, &["account", "show"]);
    assert!(o.status.success() && out(&o).contains("runs as:") && out(&o).contains("may call it: root"), "{}{}", out(&o), err(&o));
    // add keeps what is there, remove takes only the named one away
    let o = overseer(&r, &["access", "add", "--user", &me]);
    assert!(o.status.success() && out(&o).contains(&format!("may call it: root, {me}")), "{}{}", out(&o), err(&o));
    let o = overseer(&r, &["--json", "access", "show"]);
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["kind"], "account", "the same document `access set --json` prints: {v}");
    assert_eq!(v["account"]["allowed_users"], serde_json::json!([me]));
    let o = overseer(&r, &["--json", "access", "add", "--user", &me]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&out(&o)).unwrap()["kind"], "account");
    let o = overseer(&r, &["access", "remove", "--user", "nobody-else"]);
    assert!(o.status.success(), "removing a name that is not listed is harmless: {}", err(&o));
    // taking away your own last access is refused by the executor, and nothing changes
    let o = overseer(&r, &["access", "remove", "--user", &me]);
    assert!(!o.status.success() && err(&o).contains("remove your own access"), "{}{}", out(&o), err(&o));
    let o = overseer(&r, &["--json", "access", "show"]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&out(&o)).unwrap()["account"]["allowed_users"], serde_json::json!([me]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_switch_needs_exactly_one_choice_and_a_confirmation() {
    let r = rig().await;
    let o = overseer(&r, &["account", "switch", "--run-as", "nobody"]);
    assert!(!o.status.success() && err(&o).contains("add --yes"), "{}", err(&o));
    let o = overseer(&r, &["account", "switch", "--yes"]);
    assert!(!o.status.success() && err(&o).contains("exactly one of"), "{}", err(&o));
    let o = overseer(&r, &["account", "switch", "--run-as", "nobody", "--create", "svc", "--yes"]);
    assert!(!o.status.success(), "the two choices exclude each other");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn run_flags_reach_the_job_and_bad_combinations_start_nothing() {
    let r = rig().await;
    // Nothing is started for an unknown stage, or for options together with a package list.
    let o = overseer(&r, &["apply", "--skip", "upgrade"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("unknown stage") && err(&o).contains("snap-prune"), "{}", err(&o));
    let o = overseer(&r, &["apply", "--packages", "libtiff6", "--safe-upgrade"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("whole update"), "{}", err(&o));
    assert!(out(&overseer(&r, &["jobs"])).contains("no jobs yet"), "a refused combination must not leave a job");
    // The flags become the typed options: the job's summary (what an approver would read) names each one once.
    let o = overseer(&r, &["apply", "--safe", "--autoclean", "--no-snap", "--skip", "snap-prune", "--no-firmware"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    let jobs = out(&overseer(&r, &["jobs"]));
    assert!(jobs.contains("apply all (safe upgrade, autoclean, skip snap-prune snap-refresh firmware)"), "{jobs}");
    // The plan takes the same flags, so the preview matches the run.
    let o = overseer(&r, &["--json", "plan", "--no-rc-purge", "--no-autoremove"]);
    assert!(o.status.code().is_some(), "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    let skipped = v["doc"]["policy"]["skipped_stages"].to_string();
    assert!(skipped.contains("rc-purge") && skipped.contains("autoremove"), "{v}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_show_and_set_edit_only_the_managed_block_and_lock_applications() {
    let r = rig().await;
    let file = r._dir.path().join("policy.conf");
    std::fs::write(&file, "# mine\nprotect linux-image-generic\n").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let o = overseer(&r, &["settings", "show"]);
    assert!(
        o.status.success() && out(&o).contains("locked applications: (none)") && out(&o).contains("full-upgrade"),
        "{} {}",
        out(&o),
        err(&o)
    );
    // Bad input starts nothing.
    for bad in [
        &["settings", "set", "--upgrade-mode", "yolo"][..],
        &["settings", "set", "--skip", "upgrade"],
        &["settings", "set", "--lock", "lib*"],
    ] {
        let o = overseer(&r, bad);
        assert_eq!(o.status.code(), Some(1), "{bad:?}: {}", err(&o));
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# mine\nprotect linux-image-generic\n");
    let o = overseer(
        &r,
        &[
            "settings",
            "set",
            "--upgrade-mode",
            "safe",
            "--cache-clean",
            "obsolete",
            "--skip",
            "snap-prune",
            "--lock",
            "libtiff6",
            "--lock",
            "curl",
        ],
    );
    assert!(o.status.success(), "{} {}", out(&o), err(&o));
    let shown = out(&o);
    assert!(shown.contains("safe (never removes a package)") && shown.contains("only obsolete") && shown.contains("snap-prune"), "{shown}");
    assert!(shown.contains("libtiff6") && shown.contains("curl"), "{shown}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.starts_with("# mine\nprotect linux-image-generic\n")
            && text.contains("hold libtiff6")
            && text.contains("skip-stage snap-prune"),
        "{text}"
    );
    // Unlock one and run the stage again; the rest stays.
    let o = overseer(&r, &["settings", "set", "--unlock", "libtiff6", "--unskip", "snap-prune"]);
    assert!(o.status.success(), "{}", err(&o));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("libtiff6") && !text.contains("skip-stage") && text.contains("hold curl"), "{text}");
    // A stale revision is refused.
    let o = overseer(&r, &["settings", "set", "--expect-revision", "0000000000000000", "--lock", "curl"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("changed since"), "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&overseer(&r, &["--json", "settings", "show"]))).unwrap();
    assert_eq!(v["info"]["managed"]["locks"][0]["package"], "curl");
}

// ---- schedule preview -------------------------------------------------------------------------------------------

const VECTORS: &str = include_str!("../../overseer-schedule/tests/golden/schedule_vectors.json");

const TUE_THU: &str = r#"{
  "id": "nightly-updates", "title": "Nightly updates",
  "when": { "tz": "America/Chicago", "rule": { "kind": "weekly", "on": ["tue", "thu"], "at": ["03:30"] },
            "jitter_secs": 1200, "window": { "from": "02:00", "to": "05:00" },
            "blackouts": [{ "from": "2026-12-24", "to": "2026-12-26", "why": "holiday" }] },
  "steps": [{ "kind": "plan" }]
}"#;

fn schedule_file(dir: &Path, name: &str, body: &str) -> String {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    p.to_string_lossy().into_owned()
}

fn overseer_stdin(r: &Rig, args: &[&str], input: &str) -> Output {
    use std::io::Write;
    let mut child = Command::new(env!("CARGO_BIN_EXE_overseer"))
        .arg("--socket")
        .arg(&r.socket)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The CLI may refuse an oversize input and exit before reading all of it; a broken pipe there is the expected
    // outcome, and the assertions below look at what it printed.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_prints_text_and_the_servers_json_envelope() {
    let r = rig().await;
    let f = schedule_file(r._dir.path(), "tue-thu.json", TUE_THU);
    let o = overseer(&r, &["schedule", "preview", "--file", &f, "--count", "8", "--from", "2026-12-04T12:00:00Z"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    let t = out(&o);
    assert!(t.contains("Nightly updates (nightly-updates): valid"), "{t}");
    assert!(t.contains("Tue 2026-12-08 03:30-03:50 CST"), "{t}");
    assert!(t.contains("2026-12-08 09:30:00Z to 09:50:00Z"), "{t}");
    assert!(t.contains("not run (blackout): 2026-12-24 (1 time)"), "{t}");
    assert!(t.contains("computed by the server"), "{t}");
    assert!(t.contains("Content hash sha256:"), "{t}");

    let o = overseer(&r, &["--json", "schedule", "preview", "--file", &f, "--count", "4", "--from", "2026-12-04T12:00:00Z"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let v: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    assert_eq!(v["kind"], "schedule_preview");
    assert_eq!(v["preview"]["computed_by"], "host");
    assert_eq!(v["preview"]["valid"], true);
    assert_eq!(v["preview"]["runs"], 4);
    // The envelope is the protocol's own reply type.
    let reply: Reply = serde_json::from_str(&out(&o)).unwrap();
    assert!(matches!(reply, Reply::SchedulePreview { .. }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_local_equals_the_golden_vectors_and_never_connects() {
    // `--local` dispatches before connecting: a socket that does not exist does not matter.
    let dir = tempfile::tempdir().unwrap();
    for v in overseer_schedule::golden::load(VECTORS) {
        let f = schedule_file(dir.path(), "v.json", &serde_json::to_string(&v.schedule).unwrap());
        let mut args: Vec<String> = [
            "--socket",
            "/nonexistent/overseer.sock",
            "--json",
            "schedule",
            "preview",
            "--local",
            "--file",
            &f,
            "--now",
            &v.now,
            "--count",
        ]
        .map(String::from)
        .to_vec();
        args.push(v.count.to_string());
        if let Some(from) = &v.from {
            args.push("--from".into());
            args.push(from.clone());
        }
        let o = Command::new(env!("CARGO_BIN_EXE_overseer")).args(&args).output().unwrap();
        let code = o.status.code();
        assert!(matches!(code, Some(0) | Some(1)), "{}: {code:?} {}", v.name, err(&o));
        let Reply::SchedulePreview { preview } = serde_json::from_str(&out(&o)).unwrap() else { panic!("{}: not a preview", v.name) };
        assert_eq!(preview.computed_by, overseer_proto::schedule::preview::Computed::Local, "{}", v.name);
        assert_eq!(code == Some(0), preview.valid, "{}: exit status follows validity", v.name);
        v.check(&preview).unwrap_or_else(|e| panic!("{e}"));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_exits_1_for_an_invalid_document_and_still_prints_it() {
    let r = rig().await;
    let bad = TUE_THU.replace("America/Chicago", "Mars/Olympus");
    let f = schedule_file(r._dir.path(), "bad.json", &bad);
    let o = overseer(&r, &["schedule", "preview", "--file", &f]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    let t = out(&o);
    assert!(t.contains("not valid") && t.contains("error"), "{t}");
    assert!(!t.contains("Next "), "no runs are computed for a document with an error: {t}");
}

/// Audit 2026-12-06: a run whose random delay ends after the last day of 2099 used to panic the printer (it cut a bare
/// number at a fixed place). Both the local and the server previews must print it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_prints_a_run_that_finishes_in_the_year_2100() {
    let r = rig().await;
    let doc = r#"{"id":"late","title":"Late","when":{"tz":"UTC","rule":{"kind":"daily","at":["23:00"]},"jitter_secs":7200},"steps":[{"kind":"plan"}]}"#;
    let f = schedule_file(r._dir.path(), "late.json", doc);
    for local in [true, false] {
        let mut args = vec!["schedule", "preview", "--file", f.as_str(), "--from", "2099-12-30T00:00:00Z", "--count", "3"];
        if local {
            args.push("--local");
        }
        let o = overseer(&r, &args);
        assert_eq!(o.status.code(), Some(0), "local={local}: {}", err(&o));
        let t = out(&o);
        assert!(t.contains("2099-12-31 23:00-2100-01-01 01:00 UTC"), "local={local}: {t}");
        assert!(!err(&o).contains("panicked"), "{}", err(&o));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_zone_flag_only_applies_to_host_documents() {
    let r = rig().await;
    let f = schedule_file(r._dir.path(), "tue-thu.json", TUE_THU);
    let o = overseer(&r, &["schedule", "preview", "--file", &f, "--zone", "Europe/London"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("--zone only applies to a schedule whose tz is \"host\""), "{}", err(&o));

    let host = TUE_THU.replace("America/Chicago", "host");
    let f = schedule_file(r._dir.path(), "host.json", &host);
    let o = overseer(&r, &["schedule", "preview", "--local", "--file", &f, "--zone", "Europe/London", "--now", "2026-12-04T12:00:00Z"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    assert!(out(&o).contains("Tue 2026-12-08 03:30-03:50 GMT"), "{}", out(&o));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_reports_a_bad_time_with_line_and_column() {
    let r = rig().await;
    let bad = TUE_THU.replace("\"03:30\"", "\"3.30\"");
    let f = schedule_file(r._dir.path(), "badtime.json", &bad);
    let o = overseer(&r, &["schedule", "preview", "--file", &f]);
    assert_eq!(o.status.code(), Some(1));
    let e = err(&o);
    assert!(e.contains("not a valid schedule document") && e.contains("line ") && e.contains("column "), "{e}");
    assert!(!out(&o).contains("Next "));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_reads_stdin_and_refuses_an_oversize_file() {
    let r = rig().await;
    let o = overseer_stdin(&r, &["schedule", "preview", "--file", "-", "--from", "2026-12-04T12:00:00Z", "--count", "2"], TUE_THU);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    assert!(out(&o).contains("Tue 2026-12-08"), "{}", out(&o));

    let big = format!("{TUE_THU}{}", " ".repeat(300 * 1024));
    let f = schedule_file(r._dir.path(), "big.json", &big);
    let o = overseer(&r, &["schedule", "preview", "--file", &f]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("larger than 256 KiB"), "{}", err(&o));
    let o = overseer_stdin(&r, &["schedule", "preview", "--file", "-"], &big);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("larger than 256 KiB"), "{}", err(&o));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn schedule_preview_now_needs_local_and_an_old_daemon_gets_the_hint() {
    let r = rig().await;
    let f = schedule_file(r._dir.path(), "tue-thu.json", TUE_THU);
    let o = overseer(&r, &["schedule", "preview", "--file", &f, "--now", "2026-12-04T12:00:00Z"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("--now only applies with --local"), "{}", err(&o));

    // A daemon from before schedules answers an unknown operation with `invalid`, mentioning it.
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("old.sock");
    let listener = tokio::net::UnixListener::bind(&sock).unwrap();
    tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (rd, mut wr) = stream.into_split();
            let mut line = String::new();
            BufReader::new(rd).read_line(&mut line).await.unwrap();
            let frame = serde_json::json!({
                "frame": "error", "id": 0, "code": "invalid",
                "message": "invalid request: unknown variant `schedule_dry_run`, expected one of `status`, `plan`"
            });
            wr.write_all(format!("{frame}\n").as_bytes()).await.unwrap();
        }
    });
    let o = Command::new(env!("CARGO_BIN_EXE_overseer"))
        .arg("--socket")
        .arg(&sock)
        .args(["schedule", "preview", "--file", &f])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("this daemon is older than this command and cannot preview schedules; use --local"), "{}", err(&o));
}

// ---- the service manager (S0 and S1): docs/SERVICES_MANAGER.md ----------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn service_list_json_is_the_daemons_reply_and_text_has_a_footer() {
    let r = rig().await;
    let o = overseer(&r, &["--json", "service", "list", "--limit", "50"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let printed: serde_json::Value = serde_json::from_str(&out(&o)).unwrap();
    let mut c = overseer::connect(&r.socket).await.unwrap();
    let filter = overseer_proto::UnitFilter { limit: 50, ..Default::default() };
    let raw = serde_json::to_value(c.call(Operation::ListUnits { filter }).await.unwrap()).unwrap();
    for key in ["kind", "units", "total", "truncated", "notes"] {
        assert_eq!(printed[key], raw[key], "--json prints the raw reply: {key}");
    }
    assert!(!printed["units"].as_array().unwrap().is_empty(), "the fake host has units");
    let o = overseer(&r, &["service", "list"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    assert!(text.starts_with("UNIT") && text.contains("NOTES"), "{text}");
    assert!(text.contains(" shown"), "a footer says how many of how many: {text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn service_show_prints_the_note_and_what_may_be_done() {
    let r = rig().await;
    let o = overseer(&r, &["service", "show", "ssh.service"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    assert!(text.contains("ssh.service"), "{text}");
    assert!(text.contains("protected:"), "the protection note is shown: {text}");
    assert!(text.contains("may be done here:"), "{text}");
    let o = overseer(&r, &["service", "show", "docker.service"]);
    let text = out(&o);
    assert!(text.contains("caution:"), "a unit that needs care says so: {text}");
    assert!(text.contains("restart"), "restart is among what may be done: {text}");
    assert_eq!(overseer(&r, &["service", "show", "not-a-unit"]).status.code(), Some(1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_unit_that_needs_care_asks_first_and_without_a_terminal_wants_yes() {
    let r = rig().await;
    let o = overseer(&r, &["service", "restart", "docker.service"]);
    assert_eq!(o.status.code(), Some(1), "no terminal and no --yes: {}", err(&o));
    assert!(err(&o).contains("--yes"), "it says how to go ahead: {}", err(&o));
    assert!(
        !std::fs::read_to_string(r._dir.path().join("calls.log")).unwrap_or_default().contains("restart docker.service"),
        "nothing ran"
    );
    let o = overseer(&r, &["service", "restart", "docker.service", "--yes"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    // A protected unit is refused with the host's sentence before anything is asked, --yes or not.
    let o = overseer(&r, &["service", "stop", "ssh.service", "--yes"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("cannot be controlled from here"), "{}", err(&o));
    let o = overseer(&r, &["service", "reload", "cups.service"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    let o = overseer(&r, &["service", "reset-failed", "cups.service", "--detach"]);
    assert_eq!(o.status.code(), Some(0), "{} {}", out(&o), err(&o));
    assert_eq!(overseer(&r, &["service", "mask", "cups.service"]).status.code(), Some(2));
    assert_eq!(overseer(&r, &["service", "stop", "cups.service", "--now"]).status.code(), Some(2), "--now is not built yet");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn service_journal_prints_cleaned_text() {
    let r = rig().await;
    let dir = r._dir.path().join("journal");
    std::fs::create_dir_all(&dir).unwrap();
    let line = |t: u64, prio: u8, msg: &str| {
        serde_json::json!({ "__REALTIME_TIMESTAMP": (t * 1_000_000).to_string(), "PRIORITY": prio.to_string(), "SYSLOG_IDENTIFIER": "cupsd", "_PID": "77", "MESSAGE": msg })
            .to_string()
    };
    let body = [line(1_700_000_000, 6, "started"), line(1_700_000_001, 3, "bad \u{1b}[2Jclear and \u{7}bell")].join("\n");
    std::fs::write(dir.join("cups.service.jsonl"), body + "\n").unwrap();
    let o = overseer(&r, &["service", "journal", "cups.service", "--lines", "10"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    let text = out(&o);
    assert!(text.contains("started") && text.contains("clear and"), "{text}");
    assert!(!text.contains('\u{1b}') && !text.contains('\u{7}'), "control characters never reach the terminal: {text:?}");
    let o = overseer(&r, &["service", "show", "cups.service", "--journal", "5", "--errors"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(out(&o).contains("journal:"), "{}", out(&o));
    assert_eq!(overseer(&r, &["service", "journal", "cups.service", "--lines", "500"]).status.code(), Some(1), "over the limit is refused");
}

/// A daemon that predates the service manager: it answers `status` with no `features`, and nothing else is needed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_daemon_gets_the_old_daemon_sentence_for_the_new_reads() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("old.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let (r, mut w) = stream.into_split();
                let mut lines = BufReader::new(r).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let status = overseer_proto::StatusInfo {
                        daemon_version: "0.1.0".into(),
                        protocol: 3,
                        host: "old".into(),
                        held: false,
                        running: None,
                        account: None,
                        features: vec![],
                    };
                    let id = req["id"].as_u64().unwrap();
                    let reply = serde_json::to_string(&overseer_proto::Frame::Reply { id, reply: Reply::Status { status } }).unwrap();
                    let _ = w.write_all(format!("{reply}\n").as_bytes()).await;
                }
            });
        }
    });
    let r = Rig { _dir: dir, socket };
    for args in [&["service", "list"][..], &["service", "journal", "cups.service"], &["service", "reload", "cups.service"]] {
        let o = overseer(&r, args);
        assert_eq!(o.status.code(), Some(1), "{args:?}: {}{}", out(&o), err(&o));
        assert!(err(&o).contains("older") || err(&o).contains("Update"), "{args:?} prints the old_daemon sentence: {}", err(&o));
        assert!(out(&o).is_empty(), "{args:?}: nothing on stdout");
    }
}

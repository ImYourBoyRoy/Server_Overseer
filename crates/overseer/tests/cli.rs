//! The real `overseer` binary against the real daemon chain (in-process servers, fake engine).

use overseer_exec::{Config as ExecConfig, Executor};
use overseer_proto::client::Client;
use overseer_proto::{Operation, Reply};
use overseerd::Config;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

const ENGINE: &str = include_str!("../../overseer-exec/tests/fixtures/fake-engine.sh");
const APT: &str = include_str!("../../overseer-exec/tests/fixtures/fake-apt.sh");
const SYSTEMCTL: &str = include_str!("../../overseer-exec/tests/fixtures/fake-systemctl.sh");
const DPKG: &str = include_str!("../../overseer-exec/tests/fixtures/fake-dpkg.sh");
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
        engine: script(dir.path(), "fake-engine.sh", ENGINE),
        apt_get: script(dir.path(), "fake-apt.sh", APT),
        systemctl: script(dir.path(), "fake-systemctl.sh", SYSTEMCTL),
        dpkg: script(dir.path(), "fake-dpkg.sh", DPKG),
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
        allowed_uids: vec![me],
        socket_gid: None,
        grace: Duration::from_secs(30),
        probe_timeout: Duration::from_secs(20),
    };
    let exec_socket = ecfg.socket.clone();
    let listener = overseer_exec::bind(&ecfg).unwrap();
    tokio::spawn(overseer_exec::serve(Executor::new(ecfg).unwrap(), listener));
    let cfg = Config {
        socket: dir.path().join("d").join("overseerd.sock"),
        exec_socket,
        audit_log: dir.path().join("audit.jsonl"),
        client_group: None,
        extra_uids: vec![me],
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
    assert!(o.status.success() && out(&o).contains("update-clean 3.0.0a1-fake") && out(&o).contains("queue: open"), "{}", out(&o));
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
    overseer(&r, &["hold"]);
    let o = overseer(&r, &["apply"]);
    assert!(err(&o).contains("held"), "{}", err(&o));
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
    assert_eq!(status.engine.as_deref(), Some("update-clean 3.0.0a1-fake"));
    let Reply::Plan { exit, .. } = c.call(Operation::Plan {}).await.unwrap() else { panic!() };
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

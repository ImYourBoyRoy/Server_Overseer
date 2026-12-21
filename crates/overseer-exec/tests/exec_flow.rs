//! Drives the real executor over its real unix socket against fake apt-get and fake
//! systemctl. Nothing here touches the machine.

use overseer_exec::{Config, Executor, bind, serve, store::JobStore};
use overseer_proto::*;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

const APT: &str = include_str!("fixtures/fake-apt.sh");
const SYSTEMCTL: &str = include_str!("fixtures/fake-systemctl.sh");
const DPKG: &str = include_str!("fixtures/fake-dpkg.sh");
const JOURNALCTL: &str = include_str!("fixtures/fake-journalctl.sh");
const APT_MARK: &str = include_str!("fixtures/fake-apt-mark.sh");
const PS: &str = include_str!("fixtures/fake-ps.sh");
const WHO: &str = include_str!("fixtures/fake-who.sh");
const VIRSH: &str = include_str!("fixtures/fake-virsh.sh");
const DOCKER: &str = include_str!("fixtures/fake-docker.sh");
const SSHD: &str = include_str!("fixtures/fake-sshd.sh");
const ACCOUNT_TOOL: &str = include_str!("fixtures/fake-account-tool.sh");
const OVERSEERD_TEMPLATE: &str = include_str!("../../../deploy/overseerd.service.in");
const EXEC_TEMPLATE: &str = include_str!("../../../deploy/overseer-exec.service.in");

struct Rig {
    dir: tempfile::TempDir,
    socket: PathBuf,
    exec: std::sync::Arc<Executor>,
}

impl Rig {
    fn conf(&self, text: &str) {
        std::fs::write(self.dir.path().join("fake.conf"), text).unwrap();
    }
    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("calls.log")).unwrap_or_default()
    }
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

async fn rig_with(conf: &str, grace: Duration, uids: Option<Vec<u32>>) -> Rig {
    rig_full(conf, grace, uids, overseer_exec::SettingsLimits::production()).await
}

async fn rig_full(conf: &str, grace: Duration, uids: Option<Vec<u32>>, settings_limits: overseer_exec::SettingsLimits) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let apt_get = script(dir.path(), "fake-apt.sh", APT);
    let systemctl = script(dir.path(), "fake-systemctl.sh", SYSTEMCTL);
    let dpkg = script(dir.path(), "fake-dpkg.sh", DPKG);
    std::fs::write(dir.path().join("fake.conf"), conf).unwrap();
    let cfg = Config {
        socket: dir.path().join("run").join("exec.sock"),
        state_dir: dir.path().join("state"),
        apt_get,
        systemctl,
        dpkg,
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
        sshd: script(dir.path(), "fake-sshd.sh", SSHD),
        guard_rescue_secs: 90,
        allowed_uids: uids.unwrap_or_else(|| vec![nix::unistd::getuid().as_raw()]),
        socket_gid: None,
        account_record: dir.path().join("install.json"),
        account: {
            let templates = dir.path().join("templates");
            std::fs::create_dir_all(&templates).unwrap();
            std::fs::create_dir_all(dir.path().join("units")).unwrap();
            std::fs::write(templates.join("overseerd.service.in"), OVERSEERD_TEMPLATE).unwrap();
            std::fs::write(templates.join("overseer-exec.service.in"), EXEC_TEMPLATE).unwrap();
            overseer_exec::AccountConfig {
                useradd: script(dir.path(), "fake-useradd.sh", ACCOUNT_TOOL),
                groupadd: script(dir.path(), "fake-groupadd.sh", ACCOUNT_TOOL),
                groupdel: script(dir.path(), "fake-groupdel.sh", ACCOUNT_TOOL),
                systemd_run: script(dir.path(), "fake-systemd-run.sh", ACCOUNT_TOOL),
                template_dir: templates,
                daemon_socket: dir.path().join("overseerd.sock"),
                restart_delay: Duration::from_secs(1),
                verify_within: Duration::from_millis(1500),
                verify_poll: Duration::from_millis(50),
            }
        },
        grace,
        probe_timeout: Duration::from_secs(20),
        zoneinfo_dir: dir.path().join("no-zoneinfo"),
        host_zone: Some("America/Chicago".into()),
        settings_limits,
        journalctl: script(dir.path(), "fake-journalctl.sh", JOURNALCTL),
        proc_dir: dir.path().join("proc"),
        uptime_path: dir.path().join("uptime"),
    };
    let listener = bind(&cfg).unwrap();
    let socket = cfg.socket.clone();
    // The plan and the verdict come from the Rust engine, reading a fixture host whose state is this rig's fake.conf.
    let host = overseer_engine::testing::FixtureHost::new(dir.path().join("fake.conf"));
    let engine = overseer_engine::Engine::with_executor(std::sync::Arc::new(host), overseer_engine::policy::SYSTEM_POLICY)
        .with_run_paths(dir.path().join("run.lock"), Some(dir.path().join("run-logs")));
    let exec = Executor::with_engine(cfg, engine).unwrap();
    tokio::spawn(serve(exec.clone(), listener));
    Rig { dir, socket, exec }
}

async fn rig(conf: &str) -> Rig {
    rig_with(conf, Duration::from_secs(30), None).await
}

struct Client {
    read: BufReader<OwnedReadHalf>,
    write: OwnedWriteHalf,
    next: u64,
}

impl Client {
    async fn connect(socket: &Path) -> Client {
        let (r, w) = UnixStream::connect(socket).await.unwrap().into_split();
        Client { read: BufReader::new(r), write: w, next: 1 }
    }
    async fn raw(&mut self, line: &str) -> Option<Frame> {
        self.write.write_all(line.as_bytes()).await.unwrap();
        self.write.write_all(b"\n").await.unwrap();
        match tokio::time::timeout(Duration::from_secs(25), read_frame(&mut self.read)).await {
            Ok(Ok(Some(bytes))) => Some(decode_frame(&bytes).unwrap()),
            _ => None,
        }
    }
    async fn call(&mut self, op: Operation) -> Frame {
        self.call_as("tester", op).await
    }
    async fn call_as(&mut self, who: &str, op: Operation) -> Frame {
        let id = self.next;
        self.next += 1;
        let line = serde_json::to_string(&ExecRequest { v: 1, id, on_behalf_of: who.into(), request: op }).unwrap();
        self.raw(&line).await.expect("a reply")
    }
    async fn ok(&mut self, op: Operation) -> Reply {
        match self.call(op).await {
            Frame::Reply { reply, .. } => reply,
            Frame::Error { code, message, .. } => panic!("unexpected error {code:?}: {message}"),
        }
    }
    async fn err(&mut self, op: Operation) -> (ErrorCode, String) {
        match self.call(op).await {
            Frame::Error { code, message, .. } => (code, message),
            Frame::Reply { reply, .. } => panic!("expected an error, got {reply:?}"),
        }
    }
    async fn job(&mut self, op: Operation) -> JobId {
        match self.ok(op).await {
            Reply::Accepted { job_id } => job_id,
            other => panic!("expected Accepted, got {other:?}"),
        }
    }
    async fn finished(&mut self, id: &JobId) -> JobRecord {
        let start = Instant::now();
        loop {
            if let Reply::Jobs { jobs } = self.ok(Operation::ListJobs { limit: Some(50) }).await
                && let Some(j) = jobs.into_iter().find(|j| &j.id == id)
                && j.state != JobState::Running
            {
                return j;
            }
            assert!(start.elapsed() < Duration::from_secs(25), "job did not finish");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    async fn log(&mut self, id: &JobId, from: u64) -> JobLogChunk {
        match self.ok(Operation::JobLog { job_id: id.clone(), from }).await {
            Reply::JobLog { chunk } => chunk,
            other => panic!("{other:?}"),
        }
    }
}

fn pkg(n: &str) -> PackageName {
    PackageName::new(n).unwrap()
}

#[tokio::test]
async fn status_reports_the_daemon_and_an_idle_queue() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert!(!status.held && status.running.is_none());
    assert_eq!(status.protocol, PROTOCOL_VERSION);
}

#[tokio::test]
async fn plan_and_verdict_pass_the_engines_documents_through() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Plan { doc, exit } = c.ok(Operation::Plan { options: Default::default() }).await else { panic!() };
    assert_eq!(exit, 10);
    assert_eq!(doc["apt"]["upgrade"][0]["package"], "libtiff6");
    let Reply::Verdict { verdict_id: id, doc } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_eq!(doc["restart"]["action"], "reboot");
    assert_eq!(id, overseer_proto::verdict_id(&doc));
}

#[tokio::test]
async fn plan_and_verdict_come_from_the_built_in_engine() {
    // The engine is built in: no update tool is needed on the host.
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Plan { doc, exit } = c.ok(Operation::Plan { options: Default::default() }).await else { panic!() };
    assert_eq!(exit, 10);
    assert_eq!(doc["tool"], "overseer-engine");
    assert_eq!(doc["apt"]["upgrade"][1]["package"], "python3-jwt");
    let Reply::Verdict { doc, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_eq!(doc["restart"]["action"], "reboot");
    assert!(r.calls().is_empty(), "no external tool was started: {}", r.calls());
}

#[tokio::test]
async fn the_verdict_id_follows_the_decision_not_the_clock() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Verdict { verdict_id: a, doc: first } = c.ok(Operation::Verdict {}).await else { panic!() };
    tokio::time::sleep(Duration::from_millis(1100)).await; // the document's own timestamp moves on, the id must not
    let Reply::Verdict { verdict_id: b, doc: second } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_ne!(first["generated"], second["generated"]);
    assert_eq!(a, b);
    r.conf("ACTION=reboot\nBLOCKERS=1\n");
    let Reply::Verdict { verdict_id: blocked, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_ne!(a, blocked, "a new blocker is a new verdict");
}

#[tokio::test]
async fn a_policy_file_with_a_typo_stops_the_plan_and_the_verdict_and_the_apply_with_a_plain_reason() {
    let r = rig("BAD_POLICY=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    for op in [Operation::Plan { options: Default::default() }, Operation::Verdict {}] {
        let (code, msg) = c.err(op).await;
        assert_eq!(code, ErrorCode::Unavailable);
        assert!(msg.contains("policy.conf:2") && msg.contains("frobnicate"), "{msg}");
    }
    let (code, msg) =
        c.err(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] }, options: Default::default() }).await;
    assert_eq!(code, ErrorCode::Unavailable, "{msg}");
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty(), "nothing started");
}

#[tokio::test]
async fn the_status_names_the_account_the_daemon_runs_as_and_how_it_came_to_exist() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    let me = status.account.expect("the status names the account");
    assert_eq!(me.uid, nix::unistd::getuid().as_raw());
    assert_eq!(me.origin, overseer_proto::AccountOrigin::Unknown, "no install record: origin is not guessed");
    assert_eq!(me.groups.first(), Some(&me.group));
    std::fs::write(
        r.dir.path().join("install.json"),
        r#"{"schema":1,"account":{"user":"x","mode":"existing"},"access":{"users":["alice"],"groups":["ops"]}}"#,
    )
    .unwrap();
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    let a = status.account.unwrap();
    assert_eq!(
        (a.origin, a.allowed_users, a.allowed_groups),
        (overseer_proto::AccountOrigin::Existing, vec!["alice".to_string()], vec!["ops".to_string()])
    );
}

#[tokio::test]
async fn apply_all_runs_logs_and_finishes() {
    let r = rig("STEPS=3\nDELAY=0.02\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.state, JobState::Ok);
    assert_eq!(rec.exit, Some(0));
    assert_eq!(rec.requested_by, "tester");
    let first = c.log(&id, 0).await;
    assert!(first.done);
    assert!(first.lines.iter().any(|l| l.trim() == "stage 1") && first.lines.iter().any(|l| l == "[exit 0]"), "{:?}", first.lines);
    // The engine's own log shape: step headings, the command, its output, and the closing restart verdict.
    assert!(first.lines.iter().any(|l| l.contains("1/13")), "{:?}", first.lines);
    assert!(first.lines.iter().any(|l| l.trim_start().starts_with("$ apt-get")), "{:?}", first.lines);
    assert!(first.lines.iter().any(|l| l.starts_with("update-clean-restart: action=")), "{:?}", first.lines);
    // incremental reads continue where the last one stopped
    let tail = c.log(&id, first.next - 2).await;
    assert_eq!(tail.lines.len(), 2);
    assert!(c.log(&id, first.next).await.lines.is_empty());
    // It ran in the engine, through its host: the fixture records every mutating command it was handed, and the
    // run never asked for a reboot or a service restart.
    let calls = r.calls();
    assert!(calls.contains("exec dpkg --force-confdef --force-confold --configure -a"), "{calls}");
    assert!(calls.contains("full-upgrade"), "{calls}");
    assert!(!calls.contains("reboot") && !calls.contains("systemctl restart"), "{calls}");
}

#[tokio::test]
async fn a_failing_upgrade_command_fails_the_job_with_the_engines_exit_code_and_a_plain_note() {
    let r = rig("STEPS=1\nDELAY=0.01\nAPPLY_EXIT=100\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    let rec = c.finished(&id).await;
    assert_eq!((rec.state, rec.exit), (JobState::Failed, Some(1)), "{rec:?}");
    let note = rec.note.clone().unwrap_or_default();
    assert!(note.contains("command failed") || note.contains("full-upgrade"), "{note}");
    let log = c.log(&id, 0).await;
    assert!(log.lines.iter().any(|l| l == "[exit 1]"), "{:?}", log.lines);
}

#[tokio::test]
async fn an_update_that_finishes_with_problems_is_a_failed_job_that_lists_them() {
    // A plan that breaks a policy limit and a DKMS module that is not built: the run completes its steps but
    // reports problems (engine exit 4), which the job shows as a failure rather than as success.
    let r = rig("STEPS=1\nDELAY=0.01\nBLOCKERS=1\nACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert_eq!(rec.exit, Some(4), "{rec:?}");
    assert!(rec.note.unwrap_or_default().to_lowercase().contains("dkms"));
}

#[tokio::test]
async fn an_update_runs_twice_in_a_row_inside_the_executor() {
    let r = rig("STEPS=1\nDELAY=0.01\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
}

#[tokio::test]
async fn the_engines_run_leaves_a_private_log_and_last_run_summary() {
    use std::os::unix::fs::PermissionsExt;
    let r = rig("STEPS=1\nDELAY=0.01\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    let dir = r.dir.path().join("run-logs");
    let summary = std::fs::read_to_string(dir.join("last-run.json")).unwrap();
    let v: serde_json::Value = serde_json::from_str(&summary).unwrap();
    assert_eq!(v["exit_code"], 0, "{summary}");
    assert_eq!(std::fs::metadata(dir.join("last-run.json")).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
}

#[tokio::test]
async fn only_one_job_runs_at_a_time() {
    let r = rig("STEPS=100\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    let (code, _) = c.err(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(code, ErrorCode::Busy);
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert_eq!(status.running.map(|j| j.id), Some(id.clone()));
    c.ok(Operation::Interrupt {}).await;
    c.finished(&id).await;
}

#[tokio::test]
async fn hold_refuses_new_jobs_until_resumed() {
    let r = rig("STEPS=1\nDELAY=0.01\n").await;
    let mut c = Client::connect(&r.socket).await;
    c.ok(Operation::Hold {}).await;
    let (code, _) = c.err(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(code, ErrorCode::Held);
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert!(status.held);
    c.ok(Operation::Resume {}).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
}

#[tokio::test]
async fn interrupt_sends_sigint_and_the_job_ends_interrupted() {
    let r = rig("STEPS=200\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    c.ok(Operation::Interrupt {}).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.state, JobState::Interrupted);
    assert_eq!(rec.exit, Some(130));
    let log = c.log(&id, 0).await.lines.join("\n");
    assert!(log.contains("got SIGINT") && log.contains("interrupt requested"), "{log}");
    // the slot is free again
    let id2 = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    c.ok(Operation::Interrupt {}).await;
    c.finished(&id2).await;
}

#[tokio::test]
async fn interrupt_with_nothing_running_is_refused() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    assert_eq!(c.err(Operation::Interrupt {}).await.0, ErrorCode::Refused);
}

#[tokio::test]
async fn individual_package_updates_run_apt_for_exactly_the_chosen_packages() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] }, options: Default::default() }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    let calls = r.calls();
    assert!(calls.contains("install --only-upgrade --no-install-recommends libtiff6"), "{calls}");
    assert!(!calls.contains("python3-jwt"), "{calls}");
}

#[tokio::test]
async fn a_package_that_is_not_in_the_plan_is_refused_and_leaves_no_job_behind() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) = c
        .err(Operation::Apply {
            scope: ApplyScope::Packages { names: vec![pkg("libtiff6"), pkg("openssh-server")] },
            options: Default::default(),
        })
        .await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("openssh-server") && !msg.contains("libtiff6,"), "{msg}");
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty(), "a refused request must not leave a job record");
    assert!(!r.calls().contains("apt "), "apt must not run on a refusal");
    // and the slot is free
    let id = c.job(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] }, options: Default::default() }).await;
    c.finished(&id).await;
}

#[tokio::test]
async fn a_plan_with_policy_violations_blocks_individual_updates() {
    let r = rig("VIOLATIONS=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) =
        c.err(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] }, options: Default::default() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("violation"), "{msg}");
}

#[tokio::test]
async fn a_simulation_that_removes_or_reaches_outside_the_plan_is_refused() {
    let r = rig("SIM_REMOVE=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let op = || Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] }, options: Default::default() };
    let (code, msg) = c.err(op()).await;
    assert!((code, msg.contains("remove")) == (ErrorCode::Refused, true), "{msg}");
    r.conf("SIM_EXTRA=1\n");
    let (code, msg) = c.err(op()).await;
    assert!((code, msg.contains("extradep")) == (ErrorCode::Refused, true), "{msg}");
    assert!(!r.calls().contains("apt "));
}

#[tokio::test]
async fn a_thermal_alarm_refuses_a_reboot_with_the_temperatures_and_a_stale_or_calm_controller_does_not() {
    let r = rig("ACTION=reboot\nTHERMAL=critical\n").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Verdict { verdict_id: hot, doc } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_eq!(doc["restart"]["reboot_safe"], false);
    let (code, msg) = c.err(Operation::Reboot { verdict_id: hot }).await;
    assert_eq!(code, ErrorCode::Refused, "{msg}");
    assert!(msg.contains("Thermal alarm") && msg.contains("CPU 91 C"), "{msg}");
    for conf in ["ACTION=reboot\nTHERMAL=critical-stale\n", "ACTION=reboot\nTHERMAL=controlled\n", "ACTION=reboot\nTHERMAL=safe\n"] {
        r.conf(conf);
        let Reply::Verdict { doc, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
        assert_eq!(doc["restart"]["reboot_safe"], true, "{conf}");
    }
    assert!(!r.calls().contains("reboot"), "a refusal must not start anything: {}", r.calls());
}

#[tokio::test]
async fn reboot_needs_the_current_verdict_id_a_reboot_verdict_and_no_blockers() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Verdict { verdict_id: id, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
    // stale id
    assert_eq!(c.err(Operation::Reboot { verdict_id: "0000000000000000".into() }).await.0, ErrorCode::Stale);
    // blockers
    r.conf("ACTION=reboot\nBLOCKERS=1\n");
    let Reply::Verdict { verdict_id: blocked, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_eq!(c.err(Operation::Reboot { verdict_id: blocked }).await.0, ErrorCode::Refused);
    // no reboot recommended
    r.conf("ACTION=none\n");
    let Reply::Verdict { verdict_id: none_id, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_eq!(c.err(Operation::Reboot { verdict_id: none_id }).await.0, ErrorCode::Refused);
    assert!(!r.calls().contains("systemctl reboot"), "nothing may reboot on a refusal");
    // the matching, safe verdict goes through
    r.conf("ACTION=reboot\n");
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert!(r.calls().contains("systemctl reboot"), "{}", r.calls());
}

#[tokio::test]
async fn service_restarts_only_touch_services_the_verdict_says_are_safe() {
    let r = rig("ACTION=services\n").await;
    let mut c = Client::connect(&r.socket).await;
    let unit = |n: &str| UnitName::new(n).unwrap();
    // reboot-only unit
    assert_eq!(c.err(Operation::RestartServices { units: vec![unit("dbus.service")] }).await.0, ErrorCode::Refused);
    // not in the verdict at all
    assert_eq!(c.err(Operation::RestartServices { units: vec![unit("sshd.service")] }).await.0, ErrorCode::Refused);
    assert!(r.calls().is_empty(), "{}", r.calls());
    let id = c.job(Operation::RestartServices { units: vec![unit("smbd.service")] }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    assert!(r.calls().contains("systemctl try-restart -- smbd.service"), "{}", r.calls());
    // empty list = everything restartable, natively
    let id = c.job(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    assert_eq!(r.calls().matches("systemctl try-restart -- smbd.service").count(), 2, "{}", r.calls());
}

#[tokio::test]
async fn service_control_runs_exactly_one_systemctl_verb_on_the_chosen_unit() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    for (action, verb) in [
        (ServiceAction::Stop, "stop"),
        (ServiceAction::Start, "start"),
        (ServiceAction::Restart, "restart"),
        (ServiceAction::Enable, "enable"),
        (ServiceAction::Disable, "disable"),
    ] {
        let id = c.job(Operation::ServiceControl { unit: ControllableUnit::new("cups.service").unwrap(), action }).await;
        let rec = c.finished(&id).await;
        assert_eq!(rec.state, JobState::Ok, "{verb}");
        assert_eq!(rec.summary, format!("service {verb} cups.service"));
        assert!(r.calls().contains(&format!("systemctl {verb} -- cups.service")), "{}", r.calls());
    }
    // timers are controllable too (this is how Ubuntu's automatic updates are turned off)
    let id =
        c.job(Operation::ServiceControl { unit: ControllableUnit::new("apt-daily.timer").unwrap(), action: ServiceAction::Stop }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    assert!(r.calls().contains("systemctl stop -- apt-daily.timer"));
}

#[tokio::test]
async fn protected_units_are_refused_before_anything_runs_or_is_recorded() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    for unit in ["fan-controller.service", "overseerd.service", "systemd-logind.service", "libvirt-guests.service"] {
        for action in [ServiceAction::Stop, ServiceAction::Restart, ServiceAction::Disable, ServiceAction::Start] {
            let (code, msg) = c.err(Operation::ServiceControl { unit: ControllableUnit::new(unit).unwrap(), action }).await;
            assert_eq!(code, ErrorCode::Refused, "{unit}");
            assert!(msg.contains("cannot be controlled from here"), "{msg}");
        }
    }
    // The lifelines are guarded (owner decision 2026-12-10): everything that could cut the host off stays refused, with no
    // systemctl call and no job. Only the guarded restart, start, reload and reset-failed are allowed (tested below).
    for unit in ["sshd.service", "ssh.service", "ssh.socket", "tailscaled.service"] {
        for action in
            [ServiceAction::Stop, ServiceAction::Disable, ServiceAction::DisableNow, ServiceAction::Enable, ServiceAction::EnableNow]
        {
            let (code, msg) = c.err(Operation::ServiceControl { unit: ControllableUnit::new(unit).unwrap(), action }).await;
            assert_eq!(code, ErrorCode::Refused, "{unit} {action:?}");
            assert!(msg.contains("cannot be controlled from here"), "{msg}");
        }
    }
    // an instance of a lifeline's template is not the lifeline: it stays fully blocked
    let (code, _) =
        c.err(Operation::ServiceControl { unit: ControllableUnit::new("ssh@x.service").unwrap(), action: ServiceAction::Restart }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(r.calls().is_empty(), "no systemctl call may happen for a protected unit: {}", r.calls());
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty());
}

#[tokio::test]
async fn warned_units_are_allowed_because_the_app_asks_the_person_first() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let id =
        c.job(Operation::ServiceControl { unit: ControllableUnit::new("docker.service").unwrap(), action: ServiceAction::Restart }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
}

#[tokio::test]
async fn service_control_respects_hold_and_the_single_job_rule() {
    let r = rig("STEPS=100\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let running = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    let op = || Operation::ServiceControl { unit: ControllableUnit::new("cups.service").unwrap(), action: ServiceAction::Stop };
    assert_eq!(c.err(op()).await.0, ErrorCode::Busy);
    c.ok(Operation::Interrupt {}).await;
    c.finished(&running).await;
    c.ok(Operation::Hold {}).await;
    assert_eq!(c.err(op()).await.0, ErrorCode::Held);
}

#[tokio::test]
async fn nothing_to_restart_is_a_refusal_not_a_job() {
    let r = rig("ACTION=none\nNO_SERVICES=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) = c.err(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("no service needs a restart"), "{msg}");
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty());
    assert!(r.calls().is_empty());
}

#[tokio::test]
async fn malformed_unknown_and_hostile_requests_get_invalid_not_a_crash() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let cases = [
        "not json at all",
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"run","command":"rm -rf /"}}"#,
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"plan","extra":1}}"#,
        r#"{"v":1,"id":1,"on_behalf_of":"t;rm","request":{"op":"plan"}}"#,
        r#"{"v":9,"id":1,"on_behalf_of":"t","request":{"op":"plan"}}"#,
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"apply","scope":{"kind":"packages","names":["--force-yes"]}}}"#,
    ];
    for case in cases {
        match c.raw(case).await {
            Some(Frame::Error { code: ErrorCode::Invalid, .. }) => {}
            other => panic!("{case} -> {other:?}"),
        }
    }
    // the connection and the executor are still healthy
    assert!(matches!(c.ok(Operation::Status {}).await, Reply::Status { .. }));
}

#[tokio::test]
async fn a_caller_that_is_not_allowed_is_dropped_without_a_reply() {
    let me = nix::unistd::getuid().as_raw();
    let r = rig_with("", Duration::from_secs(30), Some(vec![me + 1])).await;
    let mut c = Client::connect(&r.socket).await;
    assert!(c.raw(r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"status"}}"#).await.is_none());
}

#[tokio::test]
async fn stale_running_records_are_recovered_at_startup() {
    let dir = tempfile::tempdir().unwrap();
    let store = JobStore::open(dir.path()).unwrap();
    let mk = |summary: &str| JobRecord {
        id: store.new_id(),
        summary: summary.into(),
        state: JobState::Running,
        started: 1,
        ended: None,
        exit: None,
        requested_by: "t".into(),
        note: None,
    };
    let apply = mk("apply all");
    let reboot = mk("reboot (verdict 0123456789abcdef)");
    store.save(&apply).unwrap();
    store.save(&reboot).unwrap();
    store.recover();
    assert_eq!(store.get(&apply.id).unwrap().state, JobState::Interrupted);
    let r = store.get(&reboot.id).unwrap();
    assert_eq!((r.state, r.note.as_deref()), (JobState::Ok, Some("the host restarted")));
}

// ---- reading and overriding units ----

fn unit(n: &str) -> ControllableUnit {
    ControllableUnit::new(n).unwrap()
}

fn setting(section: SettingSection, key: &str, value: &str) -> UnitSetting {
    UnitSetting::new(section, key, value).unwrap()
}

fn drop_in(r: &Rig, unit: &str) -> PathBuf {
    r.dir.path().join("units").join(format!("{unit}.d")).join("overseer.conf")
}

async fn unit_info(c: &mut Client, name: &str) -> UnitInfo {
    let Reply::Unit { unit: info } = c.ok(Operation::ReadUnit { unit: unit(name) }).await else { panic!("not a unit reply") };
    *info
}

#[tokio::test]
async fn reading_a_unit_returns_what_systemd_reports_and_works_for_protected_units_too() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let info = unit_info(&mut c, "apt-daily.timer").await;
    assert_eq!(info.description, "Fake apt-daily.timer");
    assert!(info.text.contains("[Unit]") && info.text.contains("Description=Fake apt-daily.timer"));
    assert_eq!(info.enabled, "enabled");
    assert_eq!(info.documentation, vec!["man:fake(8)", "https://example.invalid/doc"]);
    assert!(info.editable && info.edit_note.is_empty());
    assert_eq!(info.package, "", "no package owns the fake unit file");
    assert!(info.allowed.iter().any(|s| s.key == "OnCalendar") && !info.allowed.iter().any(|s| s.key == "Nice"));
    // looking at ssh is harmless; changing it is not offered
    let ssh = unit_info(&mut c, "ssh.service").await;
    assert!(!ssh.editable && ssh.edit_note.starts_with("Protected:"), "{}", ssh.edit_note);
    // reading is not a job and records nothing
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty());
}

#[tokio::test]
async fn an_unknown_unit_is_refused() {
    let r = rig("MISSING=nope.service\n").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) = c.err(Operation::ReadUnit { unit: unit("nope.service") }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("does not exist"), "{msg}");
}

#[tokio::test]
async fn an_override_is_written_as_a_drop_in_reloaded_verified_and_readable_back() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let settings = vec![setting(SettingSection::Timer, "OnCalendar", "*-*-* 06:00"), setting(SettingSection::Timer, "Persistent", "yes")];
    let Reply::Unit { unit: info } = c.ok(Operation::SetOverride { unit: unit("apt-daily.timer"), settings: settings.clone() }).await
    else {
        panic!()
    };
    let file = drop_in(&r, "apt-daily.timer");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with(OVERRIDE_MARK) && text.contains("[Timer]\nOnCalendar=\nOnCalendar=*-*-* 06:00\nPersistent=yes\n"), "{text}");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644);
    assert!(!file.with_file_name("overseer.conf.tmp").exists(), "no temporary file is left behind");
    assert!(info.text.contains("OnCalendar=*-*-* 06:00"), "the unit text shows the drop-in");
    assert_eq!(info.override_settings.len(), 2);
    assert!(r.calls().contains("systemctl daemon-reload"));
    // replacing it replaces, it does not add
    c.ok(Operation::SetOverride { unit: unit("apt-daily.timer"), settings: vec![setting(SettingSection::Timer, "Persistent", "no")] })
        .await;
    let again = std::fs::read_to_string(&file).unwrap();
    assert!(again.contains("Persistent=no") && !again.contains("06:00"), "{again}");
}

#[tokio::test]
async fn a_file_this_tool_did_not_write_is_never_replaced() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let file = drop_in(&r, "cups.service");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "[Service]\nExecStart=\nExecStart=/usr/local/bin/mine\n").unwrap();
    let (code, msg) =
        c.err(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("not written by Server Overseer"), "{msg}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[Service]\nExecStart=\nExecStart=/usr/local/bin/mine\n");
    let (code, _) = c.err(Operation::RemoveOverride { unit: unit("cups.service") }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(file.exists());
    let info = unit_info(&mut c, "cups.service").await;
    assert!(!info.editable && info.override_foreign);
}

#[tokio::test]
async fn a_failed_reload_undoes_the_change_and_restores_what_was_there() {
    let r = rig("RELOAD_FAIL=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let file = drop_in(&r, "cups.service");
    let (code, msg) =
        c.err(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("left as it was"), "{msg}");
    assert!(!file.exists() && !file.parent().unwrap().exists(), "nothing is left behind");
    // with an earlier override of ours, that one comes back
    r.conf("");
    c.ok(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "1")] }).await;
    let before = std::fs::read_to_string(&file).unwrap();
    r.conf("RELOAD_FAIL=1\n");
    let (code, _) =
        c.err(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "9")] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
}

#[tokio::test]
async fn an_override_systemd_does_not_pick_up_is_undone() {
    let r = rig("IGNORE_DROPIN=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) =
        c.err(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("did not pick the override up"), "{msg}");
    assert!(!drop_in(&r, "cups.service").exists());
}

#[tokio::test]
async fn removing_an_override_returns_the_unit_to_its_packaged_settings() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) = c.err(Operation::RemoveOverride { unit: unit("cups.service") }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("has no override"), "{msg}");
    c.ok(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await;
    let Reply::Unit { unit: info } = c.ok(Operation::RemoveOverride { unit: unit("cups.service") }).await else { panic!() };
    assert!(info.override_settings.is_empty());
    assert!(!drop_in(&r, "cups.service").exists() && !drop_in(&r, "cups.service").parent().unwrap().exists());
}

#[tokio::test]
async fn protected_units_cannot_be_overridden_and_nothing_is_touched() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    for name in ["ssh.service", "overseerd.service", "systemd-logind.service", "fan-controller.service"] {
        let (code, msg) =
            c.err(Operation::SetOverride { unit: unit(name), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await;
        assert_eq!(code, ErrorCode::Refused, "{name}");
        assert!(msg.contains("cannot be changed from here"), "{msg}");
        assert_eq!(c.err(Operation::RemoveOverride { unit: unit(name) }).await.0, ErrorCode::Refused);
    }
    assert!(r.calls().is_empty(), "{}", r.calls());
    assert!(std::fs::read_dir(r.dir.path().join("units")).unwrap().next().is_none(), "no unit file was written");
}

#[tokio::test]
async fn an_override_waits_for_a_running_job_and_a_symlinked_directory_is_refused() {
    let r = rig("STEPS=100\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let running = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(
        c.err(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await.0,
        ErrorCode::Busy
    );
    c.ok(Operation::Interrupt {}).await;
    c.finished(&running).await;
    let elsewhere = r.dir.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::create_dir_all(r.dir.path().join("units")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.dir.path().join("units").join("cups.service.d")).unwrap();
    let (code, msg) =
        c.err(Operation::SetOverride { unit: unit("cups.service"), settings: vec![setting(SettingSection::Service, "Nice", "5")] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("symbolic link"), "{msg}");
    assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "nothing was written through the link");
}

#[tokio::test]
async fn a_unit_says_which_package_owns_its_file() {
    let r = rig("OWNER=unattended-upgrades\n").await;
    let mut c = Client::connect(&r.socket).await;
    let info = unit_info(&mut c, "unattended-upgrades.service").await;
    assert_eq!(info.package, "unattended-upgrades");
    assert!(r.calls().contains("dpkg -S -- /lib/systemd/system/unattended-upgrades.service"), "{}", r.calls());
    r.conf("");
    assert_eq!(unit_info(&mut c, "cups.service").await.package, "");
}

// ---- policy: busy rules, before and after reboot tasks ----

fn put(r: &Rig, name: &str, text: &str) {
    std::fs::write(r.dir.path().join(name), text).unwrap();
}

fn unput(r: &Rig, name: &str) {
    let _ = std::fs::remove_file(r.dir.path().join(name));
}

fn task(id: &str, action: TaskKind) -> Task {
    Task {
        id: id.into(),
        title: format!("Task {id}"),
        note: String::new(),
        enabled: true,
        on_failure: OnFailure::Stop,
        action,
        source: "test".into(),
        added_by: String::new(),
        added_at: 0,
    }
}

async fn read_policy(c: &mut Client) -> (u64, Policy) {
    let Reply::Policy { revision, policy, .. } = c.ok(Operation::GetPolicy {}).await else { panic!() };
    (revision, policy)
}

async fn save_policy(c: &mut Client, policy: Policy) -> Reply {
    let (revision, _) = read_policy(c).await;
    c.ok(Operation::SetPolicy { expect_revision: revision, policy }).await
}

fn empty_policy() -> Policy {
    Policy {
        busy: BusyRules { watch: vec!["cargo".into()], cpu_percent: 200, vms: true, sessions: true, on_busy: OnBusy::Warn },
        before_reboot: vec![],
        after_reboot: vec![],
        services: Default::default(),
    }
}

async fn reboot_id(c: &mut Client) -> String {
    let Reply::Verdict { verdict_id, .. } = c.ok(Operation::Verdict {}).await else { panic!() };
    verdict_id
}

fn position(calls: &str, needle: &str) -> usize {
    calls.find(needle).unwrap_or_else(|| panic!("{needle:?} is not in:\n{calls}"))
}

#[tokio::test]
async fn the_policy_starts_at_the_defaults_and_two_editors_cannot_overwrite_each_other() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let (rev, p) = read_policy(&mut c).await;
    assert_eq!(rev, 0);
    assert_eq!(p.busy, BusyRules::default());
    assert!(p.before_reboot.is_empty());
    let mut mine = empty_policy();
    mine.before_reboot.push(task("calm", TaskKind::WaitIdle { max_minutes: 5 }));
    let Reply::Policy { revision, policy, .. } = c.ok(Operation::SetPolicy { expect_revision: 0, policy: mine.clone() }).await else {
        panic!()
    };
    assert_eq!(revision, 1);
    assert_eq!(policy.before_reboot[0].added_by, "tester", "the author is the account that saved it, whatever the client claimed");
    assert!(policy.before_reboot[0].added_at > 0);
    // a second editor still holding revision 0 is told to look again
    let (code, msg) = c.err(Operation::SetPolicy { expect_revision: 0, policy: mine.clone() }).await;
    assert_eq!(code, ErrorCode::Stale);
    assert!(msg.contains("revision 1"), "{msg}");
    // re-saving an unchanged task keeps who wrote it and when
    let again = save_policy(&mut c, policy.clone()).await;
    let Reply::Policy { revision, policy: p2, .. } = again else { panic!() };
    assert_eq!(revision, 2);
    assert_eq!(p2.before_reboot[0].added_at, policy.before_reboot[0].added_at);
    // the file is private to root
    let mode = std::fs::metadata(r.dir.path().join("state").join("policy.json")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[tokio::test]
async fn busy_reports_what_is_running_and_what_the_rules_make_of_it() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Busy { items, blocking, .. } = c.ok(Operation::Busy {}).await else { panic!() };
    assert!(items.is_empty() && !blocking);
    put(&r, "ps_comm.txt", "cargo\ncargo\nsshd\n");
    put(&r, "ps_cpu.txt", "450.0 java\n  1.0 sshd\n");
    put(&r, "vms_running.txt", "macOS\n");
    put(&r, "who.txt", "alice pts/0 2026-11-30 10:00 (10.0.0.2)\n");
    save_policy(&mut c, empty_policy()).await;
    let Reply::Busy { items, blocking, on_busy } = c.ok(Operation::Busy {}).await else { panic!() };
    let kinds: Vec<&str> = items.iter().map(|i| i.kind.as_str()).collect();
    assert_eq!(kinds, ["build", "cpu", "vm", "session"], "{items:?}");
    assert_eq!(items[0].detail.as_deref(), Some("cargo ×2"));
    assert!(!blocking && on_busy == OnBusy::Warn);
    let mut quiet = empty_policy();
    quiet.busy = BusyRules { watch: vec![], cpu_percent: 0, vms: false, sessions: false, on_busy: OnBusy::Block };
    save_policy(&mut c, quiet).await;
    let Reply::Busy { items, blocking, .. } = c.ok(Operation::Busy {}).await else { panic!() };
    assert!(items.is_empty() && !blocking, "nothing counts under those rules");
}

#[tokio::test]
async fn a_blocking_rule_refuses_a_reboot_and_a_service_restart_until_the_host_is_idle() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let mut p = empty_policy();
    p.busy.on_busy = OnBusy::Block;
    save_policy(&mut c, p).await;
    put(&r, "ps_comm.txt", "cargo\n");
    let id = reboot_id(&mut c).await;
    let (code, msg) = c.err(Operation::Reboot { verdict_id: id.clone() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("blocked by this host's rule") && msg.contains("cargo"), "{msg}");
    r.conf("ACTION=services\n");
    let (code, _) = c.err(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(r.calls().is_empty(), "nothing ran: {}", r.calls());
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty(), "a refusal leaves no job behind");
    // idle again: it goes through
    unput(&r, "ps_comm.txt");
    r.conf("ACTION=reboot\n");
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    // a warning rule never refuses
    let mut w = empty_policy();
    w.busy.on_busy = OnBusy::Warn;
    save_policy(&mut c, w).await;
    put(&r, "ps_comm.txt", "cargo\n");
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
}

#[tokio::test]
async fn before_reboot_tasks_run_in_order_and_then_the_engine_reboots() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "vms_running.txt", "macOS\nwin-guest\n");
    put(&r, "containers_running.txt", "web\ndb\n");
    let mut p = empty_policy();
    p.busy.vms = false; // the VMs are the very thing the tasks deal with
    p.before_reboot = vec![
        task("stop-vms", TaskKind::ShutdownVms { names: vec![], timeout_minutes: 1 }),
        task("stop-web", TaskKind::StopContainers { names: vec!["web".into()], timeout_secs: 5 }),
    ];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let calls = r.calls();
    assert!(position(&calls, "virsh shutdown macOS") < position(&calls, "virsh shutdown win-guest"), "{calls}");
    assert!(position(&calls, "virsh shutdown win-guest") < position(&calls, "docker stop"), "{calls}");
    assert!(position(&calls, "docker stop") < position(&calls, "systemctl reboot"), "{calls}");
    assert!(calls.contains("docker stop -t 5 -- web"), "{calls}");
    assert_eq!(std::fs::read_to_string(r.dir.path().join("vms_running.txt")).unwrap().trim(), "", "both guests ended up shut off");
    assert_eq!(
        std::fs::read_to_string(r.dir.path().join("containers_running.txt")).unwrap().trim(),
        "db",
        "only the named container was stopped"
    );
    let log = c.log(&job, 0).await.lines.join("\n");
    assert!(log.contains("all shut off") && log.contains("shut down every running virtual machine"), "{log}");
}

#[tokio::test]
async fn a_failed_task_stops_the_reboot_unless_it_is_set_to_continue() {
    let r = rig("ACTION=reboot\nSTUBBORN=macOS\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "vms_running.txt", "macOS\n");
    let mut p = empty_policy();
    p.busy.vms = false;
    p.before_reboot = vec![task("stop-vms", TaskKind::ShutdownVms { names: vec!["macOS".into()], timeout_minutes: 1 })];
    save_policy(&mut c, p.clone()).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id.clone() }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("shut down virtual machines"), "the note says which task failed");
    assert!(!r.calls().contains("systemctl reboot"), "the reboot must not happen after a failed task: {}", r.calls());
    assert!(c.log(&job, 0).await.lines.join("\n").contains("nothing was forced"));
    assert!(!r.calls().contains("virsh destroy"));
    // the same task set to continue lets the reboot go ahead
    p.before_reboot[0].on_failure = OnFailure::Continue;
    save_policy(&mut c, p).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("allowed to continue"));
    assert!(r.calls().contains("systemctl reboot"), "{}", r.calls());
}

#[tokio::test]
async fn waiting_for_idle_proceeds_when_the_work_ends_and_fails_when_it_does_not() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let mut p = empty_policy();
    p.before_reboot = vec![task("calm", TaskKind::WaitIdle { max_minutes: 1 })];
    save_policy(&mut c, p).await;
    // still busy at the end of the wait: the reboot does not happen
    put(&r, "ps_comm.txt", "cargo\n");
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id.clone() }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("still busy"), "the wait says why it gave up");
    assert!(!r.calls().contains("systemctl reboot"));
    // the build ends while it waits
    put(&r, "ps_comm.txt", "cargo\n");
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    // the build ends once the wait has been seen to start (not after a fixed delay: a loaded machine starts the job late)
    let started = Instant::now();
    while !c.log(&job, 0).await.lines.iter().any(|l| l.contains("[waiting:")) {
        assert!(started.elapsed() < Duration::from_secs(20), "the wait never started");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    unput(&r, "ps_comm.txt");
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let log = c.log(&job, 0).await.lines.join("\n");
    assert!(log.contains("[waiting:") && log.contains("idle:"), "{log}");
    assert!(r.calls().contains("systemctl reboot"));
}

#[tokio::test]
async fn a_hook_is_only_run_if_a_person_installed_it_safely_and_that_is_checked_before_anything_starts() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let mut p = empty_policy();
    p.before_reboot = vec![task("flush", TaskKind::RunHook { name: "flush".into(), timeout_minutes: 1 })];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let refused = |msg: String, what: &str| assert!(msg.contains("flush") && msg.contains(what), "{msg}");
    let (code, msg) = c.err(Operation::Reboot { verdict_id: id.clone() }).await;
    assert_eq!(code, ErrorCode::Refused);
    refused(msg, "no hooks directory");
    let hooks = r.dir.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (_, msg) = c.err(Operation::Reboot { verdict_id: id.clone() }).await;
    refused(msg, "is not installed");
    let hook = hooks.join("flush");
    std::fs::write(&hook, "#!/bin/sh\necho hook-ran >> \"$(dirname \"$0\")/../calls.log\"\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (_, msg) = c.err(Operation::Reboot { verdict_id: id.clone() }).await;
    refused(msg, "is not executable");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o777)).unwrap();
    let (_, msg) = c.err(Operation::Reboot { verdict_id: id.clone() }).await;
    refused(msg, "other users can change it");
    let Reply::Policy { problems, hooks: usable, .. } = c.ok(Operation::GetPolicy {}).await else { panic!() };
    assert!(
        problems.iter().any(|p| p.contains("flush")) && usable.is_empty(),
        "the policy view reports the problem before a reboot is attempted"
    );
    assert!(r.calls().is_empty(), "no refusal ran anything: {}", r.calls());
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let Reply::Policy { problems, hooks: usable, .. } = c.ok(Operation::GetPolicy {}).await else { panic!() };
    assert!(problems.is_empty() && usable == vec!["flush".to_string()]);
    let job = c.job(Operation::Reboot { verdict_id: id.clone() }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert!(position(&r.calls(), "hook-ran") < position(&r.calls(), "systemctl reboot"));
    // a link to somewhere else is never followed
    std::fs::remove_file(&hook).unwrap();
    std::os::unix::fs::symlink("/bin/true", &hook).unwrap();
    let (_, msg) = c.err(Operation::Reboot { verdict_id: id }).await;
    refused(msg, "not a regular file");
}

#[tokio::test]
async fn after_reboot_tasks_run_only_once_the_boot_id_has_changed() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "boot_id", "boot-1\n");
    put(&r, "vms_running.txt", "macOS\n");
    put(&r, "containers_running.txt", "web\n");
    let mut p = empty_policy();
    p.busy.vms = false;
    p.before_reboot = vec![
        task("stop-vms", TaskKind::ShutdownVms { names: vec![], timeout_minutes: 1 }),
        task("stop-all", TaskKind::StopContainers { names: vec![], timeout_secs: 5 }),
    ];
    // "start what was running" has no names: it restores what the reboot found running
    p.after_reboot =
        vec![task("start-vms", TaskKind::StartVms { names: vec![] }), task("start-all", TaskKind::StartContainers { names: vec![] })];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    let marker = r.dir.path().join("state").join("post-reboot.json");
    assert!(marker.exists(), "the after-reboot tasks are armed");
    assert!(!r.calls().contains("virsh start"), "nothing starts before the host is back");
    // the executor restarts but it is the same boot: nothing happens, the marker stays
    r.exec.resume_after_reboot();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert_eq!(jobs.len(), 1, "no after-reboot job yet");
    assert!(marker.exists());
    // the host really rebooted
    put(&r, "boot_id", "boot-2\n");
    r.exec.resume_after_reboot();
    let start = Instant::now();
    let after = loop {
        let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
        if let Some(j) = jobs.into_iter().find(|j| j.summary == "after-reboot tasks" && j.state != JobState::Running) {
            break j;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the after-reboot job never finished");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(after.state, JobState::Ok, "{after:?}");
    assert_eq!(after.requested_by, "post-reboot");
    assert!(r.calls().contains("virsh start macOS") && r.calls().contains("docker start web"), "{}", r.calls());
    assert!(!marker.exists(), "the marker is gone, so these tasks can never run twice");
    r.exec.resume_after_reboot();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert_eq!(jobs.len(), 2);
}

#[tokio::test]
async fn a_reboot_that_fails_does_not_leave_after_reboot_tasks_armed() {
    let r = rig("ACTION=reboot\nREBOOT_FAIL=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "boot_id", "boot-1\n");
    let mut p = empty_policy();
    p.after_reboot = vec![task("start-vms", TaskKind::StartVms { names: vec!["macOS".into()] })];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Failed);
    assert!(
        !r.dir.path().join("state").join("post-reboot.json").exists(),
        "a reboot that did not happen must not trigger after-reboot tasks on a later restart"
    );
}

#[tokio::test]
async fn disabled_tasks_are_skipped_and_the_executor_still_works_with_no_policy() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "vms_running.txt", "macOS\n");
    let mut p = empty_policy();
    p.busy.vms = false;
    let mut off = task("stop-vms", TaskKind::ShutdownVms { names: vec![], timeout_minutes: 1 });
    off.enabled = false;
    p.before_reboot = vec![off];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert!(!r.calls().contains("virsh shutdown"), "{}", r.calls());
    assert!(r.calls().contains("systemctl reboot"), "{}", r.calls());
}

#[tokio::test]
async fn an_invalid_policy_is_refused_before_it_is_saved() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let mut p = empty_policy();
    p.before_reboot = vec![task("bad", TaskKind::StartVms { names: vec![] })];
    let (code, msg) = c.err(Operation::SetPolicy { expect_revision: 0, policy: p }).await;
    assert_eq!(code, ErrorCode::Invalid);
    assert!(msg.contains("does not belong before a reboot"), "{msg}");
    assert_eq!(read_policy(&mut c).await.0, 0, "nothing was saved");
}

#[tokio::test]
async fn shutdown_must_name_this_machine_and_does_nothing_otherwise() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "hostname", "thishost\n");
    let (code, msg) = c.err(Operation::Shutdown { host: "otherhost".into() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("thishost") && msg.contains("otherhost"), "{msg}");
    assert!(!r.calls().contains("poweroff"), "{}", r.calls());
    // a machine that cannot say its own name refuses everything
    unput(&r, "hostname");
    assert_eq!(c.err(Operation::Shutdown { host: "thishost".into() }).await.0, ErrorCode::Refused);
}

#[tokio::test]
async fn shutdown_runs_the_before_tasks_then_powers_off_and_arms_nothing() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "hostname", "thishost\n");
    put(&r, "vms_running.txt", "macOS\n");
    let mut p = empty_policy();
    p.busy.vms = false;
    p.before_reboot = vec![task("stop-vms", TaskKind::ShutdownVms { names: vec![], timeout_minutes: 1 })];
    p.after_reboot = vec![task("start-vms", TaskKind::StartVms { names: vec![] })];
    save_policy(&mut c, p).await;
    let job = c.job(Operation::Shutdown { host: "thishost".into() }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let calls = r.calls();
    assert!(position(&calls, "virsh shutdown macOS") < position(&calls, "systemctl poweroff"), "{calls}");
    assert!(!calls.contains("systemctl reboot"), "a shutdown never reboots: {calls}");
    assert!(!r.dir.path().join("state").join("post-reboot.json").exists(), "after-reboot tasks must not be armed for a power-off");
    assert!(rec.summary.contains("shut down thishost"), "{rec:?}");
}

#[tokio::test]
async fn shutdown_is_refused_while_packages_change_or_vms_would_be_cut_off() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "hostname", "thishost\n");
    put(&r, "ps_comm.txt", "unattended-upgr\nsshd\n");
    let (code, msg) = c.err(Operation::Shutdown { host: "thishost".into() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("unattended-upgr") && msg.contains("half installed"), "{msg}");
    put(&r, "ps_comm.txt", "sshd\n");
    put(&r, "vms_running.txt", "macOS\nwin-guest\n");
    let (code, msg) = c.err(Operation::Shutdown { host: "thishost".into() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("macOS, win-guest") && msg.contains("never forced"), "{msg}");
    assert!(!r.calls().contains("poweroff"), "{}", r.calls());
}

#[tokio::test]
async fn the_idle_unattended_upgrades_helper_is_not_work() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "hostname", "thishost\n");
    // ps shows both the idle shutdown helper and a real run as `unattended-upgr`; only the command line tells them apart.
    put(&r, "ps_comm.txt", "unattended-upgr\nsshd\n");
    put(
        &r,
        "ps_args.txt",
        "/usr/bin/python3 /usr/share/unattended-upgrades/unattended-upgrade-shutdown --wait-for-signal\n/usr/sbin/sshd -D\n",
    );
    let job = c.job(Operation::Shutdown { host: "thishost".into() }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    assert!(r.calls().contains("systemctl poweroff"), "{}", r.calls());
}

#[tokio::test]
async fn a_blocking_busy_rule_also_refuses_a_shutdown() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "hostname", "thishost\n");
    put(&r, "ps_comm.txt", "cargo\n");
    let mut p = empty_policy();
    p.busy.on_busy = OnBusy::Block;
    save_policy(&mut c, p).await;
    let (code, msg) = c.err(Operation::Shutdown { host: "thishost".into() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("blocked"), "{msg}");
}

// ---- who may call, and which account the daemon runs as -----------------------------------------------------------------

fn my_name() -> String {
    nix::unistd::User::from_uid(nix::unistd::getuid()).unwrap().unwrap().name
}

fn record(r: &Rig) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(r.dir.path().join("install.json")).unwrap()).unwrap()
}

fn unit_text(r: &Rig, name: &str) -> String {
    std::fs::read_to_string(r.dir.path().join("units").join(name)).unwrap_or_default()
}

async fn ok_as(c: &mut Client, who: &str, op: Operation) -> Reply {
    match c.call_as(who, op).await {
        Frame::Reply { reply, .. } => reply,
        Frame::Error { code, message, .. } => panic!("unexpected error {code:?}: {message}"),
    }
}

async fn err_as(c: &mut Client, who: &str, op: Operation) -> String {
    match c.call_as(who, op).await {
        Frame::Error { message, .. } => message,
        Frame::Reply { reply, .. } => panic!("expected an error, got {reply:?}"),
    }
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn who_may_call_is_changed_in_the_record_and_never_by_creating_anything() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let me = my_name();
    let Reply::Account { account } = ok_as(&mut c, "root", Operation::SetAccess { users: names(&[&me]), groups: names(&["root"]) }).await
    else {
        panic!()
    };
    assert_eq!(account.allowed_users, vec![me.clone()]);
    assert_eq!(account.allowed_groups, vec!["root".to_string()]);
    let rec = record(&r);
    assert_eq!(rec["access"]["users"], serde_json::json!([me]));
    assert_eq!(rec["access_revision"], 1);
    assert_eq!(rec["account"]["mode"], "unknown", "a host with no record is not claimed to be anything it is not known to be");
    // The record stays one line, which is what the installer's plain-text readers expect.
    assert_eq!(std::fs::read_to_string(r.dir.path().join("install.json")).unwrap().lines().count(), 1);
    ok_as(&mut c, "root", Operation::SetAccess { users: names(&[&me, &me, "root"]), groups: vec![] }).await;
    assert_eq!(record(&r)["access"]["users"], serde_json::json!([me]), "duplicates collapse and root is implicit");
    assert_eq!(record(&r)["access_revision"], 2);
    assert!(!r.calls().contains("useradd") && !r.calls().contains("groupadd"), "{}", r.calls());
    // The status shows it.
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert_eq!(status.account.unwrap().allowed_users, vec![me]);
}

#[tokio::test]
async fn an_access_change_that_names_nobody_real_or_locks_the_caller_out_is_refused_and_changes_nothing() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let me = my_name();
    ok_as(&mut c, "root", Operation::SetAccess { users: names(&[&me]), groups: vec![] }).await;
    let before = std::fs::read_to_string(r.dir.path().join("install.json")).unwrap();
    for (op, why) in [
        (Operation::SetAccess { users: names(&["no-such-user-overseer"]), groups: vec![] }, "no user"),
        (Operation::SetAccess { users: vec![], groups: names(&["no-such-group-overseer"]) }, "no group"),
        (Operation::SetAccess { users: vec![], groups: vec![] }, "remove your own access"),
    ] {
        let m = err_as(&mut c, &me, op).await;
        assert!(m.contains(why), "{m}");
    }
    assert_eq!(std::fs::read_to_string(r.dir.path().join("install.json")).unwrap(), before, "a refused change writes nothing");
    // The caller may keep themselves in by group instead of by name.
    let group = nix::unistd::Group::from_gid(nix::unistd::getgid()).unwrap().unwrap().name;
    ok_as(&mut c, &me, Operation::SetAccess { users: vec![], groups: names(&[&group]) }).await;
}

#[tokio::test]
async fn switching_to_an_existing_account_rewrites_the_units_and_record_and_schedules_the_restart() {
    let Some(other) = nix::unistd::User::from_name("nobody").unwrap().filter(|u| u.uid != nix::unistd::getuid()) else { return };
    let r = rig("").await;
    std::fs::create_dir_all(r.dir.path().join("units")).unwrap();
    std::fs::write(r.dir.path().join("units").join("overseerd.service"), "OLD DAEMON UNIT\n").unwrap();
    let mut c = Client::connect(&r.socket).await;
    let Reply::Switching { user, restart_in_secs } =
        c.ok(Operation::SetAccount { account: AccountSpec::Existing { user: other.name.clone() } }).await
    else {
        panic!()
    };
    assert_eq!((user.as_str(), restart_in_secs), ("nobody", 1));
    let unit = unit_text(&r, "overseerd.service");
    assert!(unit.contains("User=nobody\n") && !unit.contains("@RUN_"), "{unit}");
    assert!(
        unit.contains(&format!("--access-file {}", r.dir.path().join("install.json").display())),
        "the daemon reads who may call from the record: {unit}"
    );
    assert!(unit_text(&r, "overseer-exec.service").contains("--service-user nobody"));
    let rec = record(&r);
    assert_eq!(rec["account"]["user"], "nobody");
    assert_eq!(rec["account"]["mode"], "existing");
    assert_eq!(rec["account"]["user_created"], false, "an account that was there is never recorded as ours");
    assert_eq!(rec["previous_account"], my_name());
    let calls = r.calls();
    assert!(!calls.contains("useradd") && !calls.contains("groupadd"), "an existing account is only named: {calls}");
    assert!(calls.contains("systemctl daemon-reload"), "{calls}");
    assert!(calls.contains("systemd-run") || calls.contains("fake-systemd-run"), "{calls}");
    assert!(calls.contains("--on-active=1 --unit=overseer-account-switch --collect"), "{calls}");
    assert!(calls.contains("restart overseerd.service overseer-exec.service"), "{calls}");
    assert!(r.dir.path().join("state/account-switch/pending.json").exists(), "the switch waits to be confirmed");
    assert_eq!(c.err(Operation::SetAccount { account: AccountSpec::Existing { user: "nobody".into() } }).await.0, ErrorCode::Busy);
}

#[tokio::test]
async fn switching_to_a_new_account_creates_only_what_was_asked_with_exact_arguments() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Switching { user, .. } = c.ok(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await
    else {
        panic!()
    };
    assert_eq!(user, "svc-overseer");
    let calls = r.calls();
    assert!(calls.contains("fake-groupadd --system svc-overseer"), "{calls}");
    assert!(
        calls.contains(
            "fake-useradd --system --gid svc-overseer --home-dir /nonexistent --no-create-home --shell /usr/sbin/nologin svc-overseer"
        ),
        "{calls}"
    );
    assert!(unit_text(&r, "overseerd.service").contains("User=svc-overseer\nGroup=svc-overseer\n"));
    let rec = record(&r);
    assert_eq!((rec["account"]["mode"].as_str(), rec["account"]["user_created"].as_bool()), (Some("created"), Some(true)));
    assert!(!calls.contains("usermod") && !calls.contains("gpasswd") && !calls.contains("adduser"), "{calls}");
}

#[tokio::test]
async fn a_switch_that_cannot_start_is_refused_before_anything_is_written_or_undone_completely() {
    let me = my_name();
    // A name that exists is never taken over by "create"; a missing user is not invented by "existing".
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    for (spec, why) in [
        (AccountSpec::Create { name: "nobody".into() }, "already exists"),
        (AccountSpec::Existing { user: "no-such-user-overseer".into() }, "no user"),
        (AccountSpec::Existing { user: me.clone() }, "already runs as"),
    ] {
        let (_, m) = c.err(Operation::SetAccount { account: spec }).await;
        assert!(m.contains(why), "{m}");
    }
    assert!(!r.calls().contains("fake-useradd") && !r.dir.path().join("state/account-switch/pending.json").exists());
    assert!(unit_text(&r, "overseerd.service").is_empty(), "nothing was written");

    // useradd fails: the group made a moment ago is removed again and nothing else changed.
    let r = rig("USERADD_FAIL=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let (_, m) = c.err(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await;
    assert!(m.contains("could not create the account"), "{m}");
    assert!(r.calls().contains("fake-groupdel svc-overseer"), "{}", r.calls());
    assert!(unit_text(&r, "overseerd.service").is_empty() && !r.dir.path().join("state/account-switch/pending.json").exists());

    // The restart cannot be scheduled: the previous units and record come back.
    let r = rig("SYSTEMD_RUN_FAIL=1\n").await;
    std::fs::create_dir_all(r.dir.path().join("units")).unwrap();
    std::fs::write(r.dir.path().join("units/overseerd.service"), "OLD DAEMON UNIT\n").unwrap();
    std::fs::write(r.dir.path().join("install.json"), "{\"old\":true}\n").unwrap();
    let mut c = Client::connect(&r.socket).await;
    let (_, m) = c.err(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await;
    assert!(m.contains("could not schedule the restart") && m.contains("put back") && m.contains("left in place"), "{m}");
    assert_eq!(unit_text(&r, "overseerd.service"), "OLD DAEMON UNIT\n");
    assert!(unit_text(&r, "overseer-exec.service").is_empty(), "a unit that did not exist is removed again");
    assert_eq!(std::fs::read_to_string(r.dir.path().join("install.json")).unwrap(), "{\"old\":true}\n");
    assert!(!r.dir.path().join("state/account-switch/pending.json").exists());

    // The template is missing: a clear refusal, nothing created.
    let r = rig("").await;
    std::fs::remove_file(r.dir.path().join("templates/overseerd.service.in")).unwrap();
    let mut c = Client::connect(&r.socket).await;
    let (code, m) = c.err(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await;
    assert_eq!(code, ErrorCode::Unavailable);
    assert!(m.contains("unit templates") && !r.calls().contains("fake-useradd"), "{m}");
}

#[tokio::test]
async fn a_switch_is_refused_while_a_job_runs() {
    let r = rig("STEPS=100\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    let (code, _) = c.err(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await;
    assert_eq!(code, ErrorCode::Busy);
    assert!(!r.calls().contains("fake-useradd"));
    c.ok(Operation::Interrupt {}).await;
}

#[tokio::test]
async fn a_switch_is_kept_once_the_daemon_answers_under_the_new_account() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    c.ok(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await;
    let pending = r.dir.path().join("state/account-switch/pending.json");
    assert!(pending.exists());
    std::fs::write(r.dir.path().join("overseerd.sock"), "").unwrap(); // the new daemon's socket is there
    r.exec.resume_account_switch(); // what the restarted executor does first
    let start = Instant::now();
    while pending.exists() && start.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!pending.exists(), "the change was confirmed");
    assert!(unit_text(&r, "overseerd.service").contains("User=svc-overseer"), "and kept");
    assert!(!r.dir.path().join("state/account-switch/note").exists());
}

#[tokio::test]
async fn a_switch_whose_daemon_never_comes_back_is_undone_and_the_status_says_so() {
    let r = rig("OVERSEERD_DOWN=1\n").await;
    std::fs::create_dir_all(r.dir.path().join("units")).unwrap();
    std::fs::write(r.dir.path().join("units/overseerd.service"), "OLD DAEMON UNIT\n").unwrap();
    std::fs::write(r.dir.path().join("units/overseer-exec.service"), "OLD EXEC UNIT\n").unwrap();
    let mut c = Client::connect(&r.socket).await;
    c.ok(Operation::SetAccount { account: AccountSpec::Create { name: "svc-overseer".into() } }).await;
    std::fs::write(r.dir.path().join("overseerd.sock"), "").unwrap();
    r.exec.resume_account_switch();
    let note = r.dir.path().join("state/account-switch/note");
    let start = Instant::now();
    while !note.exists() && start.elapsed() < Duration::from_secs(8) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(note.exists(), "the failure was recorded");
    while !r.calls().contains("--no-block restart") && start.elapsed() < Duration::from_secs(8) {
        tokio::time::sleep(Duration::from_millis(50)).await; // the restart follows the note
    }
    assert_eq!(unit_text(&r, "overseerd.service"), "OLD DAEMON UNIT\n");
    assert_eq!(unit_text(&r, "overseer-exec.service"), "OLD EXEC UNIT\n");
    assert!(!r.dir.path().join("state/account-switch/pending.json").exists());
    assert!(r.calls().contains("--no-block restart overseerd.service overseer-exec.service"), "{}", r.calls());
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert!(status.account.unwrap().note.unwrap().contains("was undone"));
}

// ---- E3: native restart and reboot ---------------------------------------------------------------------------------

/// The lines of the call log that are about stopping, rebooting or powering off the machine.
fn power_calls(r: &Rig) -> Vec<String> {
    r.calls()
        .lines()
        .filter(|l| ["reboot", "poweroff", "halt", "kexec", "force", "destroy", "kill"].iter().any(|w| l.contains(w)))
        .map(String::from)
        .collect()
}

async fn log_text(c: &mut Client, job: &JobId) -> String {
    c.log(job, 0).await.lines.join("\n")
}

fn policy_with_vms_not_busy() -> Policy {
    let mut p = empty_policy();
    p.busy.vms = false; // the guests are the very thing these tests stop
    p
}

#[tokio::test]
async fn restart_and_reboot_run_inside_the_executor() {
    let r = rig("ACTION=services\n").await;
    let mut c = Client::connect(&r.socket).await;
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    r.conf("ACTION=reboot\n");
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    let calls = r.calls();
    assert!(calls.contains("systemctl try-restart -- smbd.service") && calls.contains("systemctl reboot"), "{calls}");
}

#[tokio::test]
async fn a_policy_typo_refuses_a_restart_and_a_reboot_before_any_job_exists() {
    let r = rig("BAD_POLICY=1\nACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    for op in [Operation::RestartServices { units: vec![] }, Operation::Reboot { verdict_id: "0000000000000000".into() }] {
        let (code, msg) = c.err(op).await;
        assert_eq!(code, ErrorCode::Unavailable);
        assert!(msg.contains("policy.conf:2") && msg.contains("frobnicate"), "{msg}");
    }
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty() && r.calls().is_empty(), "{}", r.calls());
}

#[tokio::test]
async fn restarting_everything_restarts_each_safe_unit_with_its_own_call_and_leaves_reboot_only_units() {
    let r = rig("ACTION=services\nEXTRA_SERVICES=cups.service\n").await;
    let mut c = Client::connect(&r.socket).await;
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let calls = r.calls();
    // (the fixture's `gdm3` has no `.service` suffix, so the reboot-only pattern does not match it)
    assert!(position(&calls, "try-restart -- smbd.service") < position(&calls, "try-restart -- cups.service"), "{calls}");
    assert!(!calls.contains("dbus"), "reboot-only units are not touched: {calls}");
    assert!(!calls.contains("systemctl restart") && !calls.contains("systemctl start"), "only try-restart: {calls}");
    let log = log_text(&mut c, &job).await;
    assert!(log.contains("restarted: smbd.service, gdm3, cups.service") && log.contains("left for a reboot: dbus.service"), "{log}");
}

#[tokio::test]
async fn one_failing_unit_is_named_and_the_others_still_restart() {
    let r = rig("ACTION=services\nEXTRA_SERVICES=cups.service\nFAIL_RESTART=smbd.service\n").await;
    let mut c = Client::connect(&r.socket).await;
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    let note = rec.note.unwrap_or_default();
    assert!(note.contains("restarting smbd.service failed") && !note.contains("restarting cups"), "{note}");
    assert!(r.calls().contains("try-restart -- cups.service"), "the rest continued: {}", r.calls());
}

#[tokio::test]
async fn a_required_service_that_does_not_come_back_is_a_problem_and_one_that_does_is_not() {
    let r = rig("ACTION=services\nPOLICY='require-service smbd.service'\n").await;
    let mut c = Client::connect(&r.socket).await;
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    assert!(log_text(&mut c, &job).await.contains("required services are running"));
    r.conf("ACTION=services\nPOLICY='require-service smbd.service'\nBREAK_AFTER=smbd.service\n");
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("smbd.service was running before the restart and is now failed"));
    // a unit that was not running before the restart is not required to be running after it
    r.conf("ACTION=services\nPOLICY='require-service smbd.service'\nINACTIVE=smbd.service\n");
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
}

#[tokio::test]
async fn graceful_docker_stops_the_containers_around_a_docker_restart_and_starts_them_again() {
    let r = rig("ACTION=services\nEXTRA_SERVICES=docker.service\nPOLICY='graceful docker'\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "containers_running.txt", "web\ndb\n");
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let calls = r.calls();
    assert!(position(&calls, "docker stop -t 5 -- web db") < position(&calls, "try-restart -- docker.service"), "{calls}");
    assert!(position(&calls, "try-restart -- docker.service") < position(&calls, "docker start web db"), "{calls}");
    assert_eq!(std::fs::read_to_string(r.dir.path().join("containers_running.txt")).unwrap().lines().count(), 2, "both run again");
    // without the rule, a docker restart touches no container itself (they go down with the daemon when live-restore is off)
    r.conf("ACTION=services\nEXTRA_SERVICES=docker.service\n");
    let before = r.calls().matches("docker stop").count();
    let job = c.job(Operation::RestartServices { units: vec![UnitName::new("docker.service").unwrap()] }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert_eq!(r.calls().matches("docker stop").count(), before);
}

#[tokio::test]
async fn a_container_that_will_not_stop_fails_the_restart_before_any_unit_is_touched_and_the_stopped_ones_come_back() {
    let r = rig("ACTION=services\nEXTRA_SERVICES=docker.service\nPOLICY='graceful docker'\nSTUBBORN_CONTAINER=db\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "containers_running.txt", "web\ndb\n");
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("did not stop"), "the note says why");
    let calls = r.calls();
    assert!(!calls.contains("try-restart"), "no unit was restarted: {calls}");
    assert!(calls.contains("docker start web"), "the container that had stopped was started again: {calls}");
    assert!(power_calls(&r).is_empty(), "{calls}");
}

#[tokio::test]
async fn a_graceful_rule_that_cannot_be_honoured_refuses_before_anything_is_stopped() {
    let r = rig("ACTION=reboot\nPOLICY='graceful libvirt'\nVIRSH_LIST_FAIL=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "vms_running.txt", "macOS\n");
    let id = reboot_id(&mut c).await;
    let (code, msg) = c.err(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("graceful libvirt") && msg.contains("Nothing was stopped"), "{msg}");
    r.conf("ACTION=services\nEXTRA_SERVICES=docker.service\nPOLICY='graceful docker'\nDOCKER_PS_FAIL=1\n");
    let (code, msg) = c.err(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("graceful docker"), "{msg}");
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty(), "no job was left behind");
    assert!(r.calls().is_empty(), "nothing ran: {}", r.calls());
}

#[tokio::test]
async fn a_graceful_policy_is_honoured_on_a_reboot_after_the_tasks_and_before_the_reboot() {
    let r = rig("ACTION=reboot\nPOLICY='graceful libvirt docker'\nPOLICY='graceful-timeout 1'\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "vms_running.txt", "macOS\nwin-guest\n");
    put(&r, "containers_running.txt", "web\ndb\n");
    save_policy(&mut c, policy_with_vms_not_busy()).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let calls = r.calls();
    assert!(position(&calls, "virsh shutdown macOS") < position(&calls, "docker stop -t 1 -- web db"), "{calls}");
    assert!(position(&calls, "docker stop") < position(&calls, "systemctl reboot"), "{calls}");
    assert_eq!(std::fs::read_to_string(r.dir.path().join("vms_running.txt")).unwrap().trim(), "");
    assert_eq!(std::fs::read_to_string(r.dir.path().join("containers_running.txt")).unwrap().trim(), "");
    assert!(log_text(&mut c, &job).await.contains("all containers stopped"));
    assert!(!calls.contains("virsh destroy"));
}

#[tokio::test]
async fn graceful_on_a_host_with_nothing_to_stop_is_a_no_op_not_an_error() {
    let r = rig("ACTION=reboot\nPOLICY='graceful libvirt docker'\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    let log = log_text(&mut c, &job).await;
    assert!(log.contains("no virtual machine is running") && log.contains("no container is running"), "{log}");
    // and a host with neither tool installed has nothing for the rule to do
    std::fs::remove_file(r.dir.path().join("fake-virsh.sh")).unwrap();
    std::fs::remove_file(r.dir.path().join("fake-docker.sh")).unwrap();
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert!(log_text(&mut c, &job).await.contains("is not installed, so 'graceful libvirt' has nothing to stop"));
}

#[tokio::test]
async fn a_guest_or_container_that_will_not_stop_fails_the_reboot_and_nothing_is_forced() {
    for (conf, what) in [
        ("ACTION=reboot\nPOLICY='graceful libvirt'\nPOLICY='graceful-timeout 1'\nSTUBBORN=macOS\n", "still running after the time limit"),
        ("ACTION=reboot\nPOLICY='graceful docker'\nSTUBBORN_CONTAINER=db\n", "still running after the time limit: db"),
    ] {
        let r = rig(conf).await;
        let mut c = Client::connect(&r.socket).await;
        put(&r, "boot_id", "boot-1\n");
        put(&r, "vms_running.txt", "macOS\n");
        put(&r, "containers_running.txt", "web\ndb\n");
        let mut p = policy_with_vms_not_busy();
        p.after_reboot = vec![task("start-vms", TaskKind::StartVms { names: vec!["macOS".into()] })];
        save_policy(&mut c, p).await;
        let id = reboot_id(&mut c).await;
        let job = c.job(Operation::Reboot { verdict_id: id }).await;
        let rec = c.finished(&job).await;
        assert_eq!(rec.state, JobState::Failed, "{rec:?}");
        assert!(log_text(&mut c, &job).await.contains(what), "{conf}");
        assert!(power_calls(&r).is_empty(), "nothing was rebooted or forced: {:?}", power_calls(&r));
        assert!(!r.dir.path().join("state").join("post-reboot.json").exists(), "after-reboot tasks were never armed");
    }
}

#[tokio::test]
async fn a_blocker_that_appears_during_a_long_task_refuses_the_reboot_before_graceful_stops_anything() {
    // The before-task is a hook that, while it runs, makes a DKMS module unbuilt for the newest kernel: the check at the
    // start of the request passed, so only the second check, after the tasks, can catch it.
    let r = rig("ACTION=reboot\nPOLICY='graceful docker'\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "boot_id", "boot-1\n");
    put(&r, "containers_running.txt", "web\n");
    let hooks = r.dir.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o755)).unwrap();
    let hook = hooks.join("slow");
    std::fs::write(&hook, "#!/bin/sh\nsleep 0.3\necho BLOCKERS=1 >> \"$(dirname \"$0\")/../fake.conf\"\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut p = empty_policy();
    p.before_reboot = vec![task("slow", TaskKind::RunHook { name: "slow".into(), timeout_minutes: 1 })];
    p.after_reboot = vec![task("start-all", TaskKind::StartContainers { names: vec![] })];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    let note = rec.note.unwrap_or_default();
    assert!(note.contains("no longer safe") && note.contains("DKMS"), "{note}");
    let calls = r.calls();
    assert!(!calls.contains("docker stop"), "graceful must not stop anything after a blocker appeared: {calls}");
    assert!(power_calls(&r).is_empty(), "{calls}");
    assert!(!r.dir.path().join("state").join("post-reboot.json").exists(), "after-reboot tasks were not left armed");
    let log = log_text(&mut c, &job).await;
    assert!(log.find("$ hook slow").unwrap() < log.find("$ check again that a reboot is still safe").unwrap(), "{log}");
}

#[tokio::test]
async fn the_second_check_passes_quietly_when_nothing_changed() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert!(log_text(&mut c, &job).await.contains("no blocker: a reboot is still safe"));
}

#[tokio::test]
async fn systemctl_reboot_is_the_only_way_to_reboot_and_when_it_fails_nothing_else_is_tried() {
    let r = rig("ACTION=reboot\nREBOOT_FAIL=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "boot_id", "boot-1\n");
    let mut p = empty_policy();
    p.after_reboot = vec![task("start-vms", TaskKind::StartVms { names: vec!["macOS".into()] })];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("systemctl reboot"));
    assert_eq!(power_calls(&r), ["systemctl reboot"], "one reboot request, no fallback");
    assert!(!r.dir.path().join("state").join("post-reboot.json").exists(), "the marker is removed");
    assert!(rec.summary.starts_with("reboot"), "recover() relies on this to say the host restarted: {}", rec.summary);
}

#[tokio::test]
async fn a_restart_or_reboot_is_refused_while_another_run_holds_the_run_lock() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = reboot_id(&mut c).await;
    let held = overseer_engine::lock::acquire(&r.dir.path().join("run.lock")).unwrap();
    let (code, msg) = c.err(Operation::Reboot { verdict_id: id.clone() }).await;
    assert_eq!(code, ErrorCode::Busy);
    assert!(msg.contains("holds") && msg.contains(&std::process::id().to_string()), "{msg}");
    r.conf("ACTION=services\n");
    assert_eq!(c.err(Operation::RestartServices { units: vec![] }).await.0, ErrorCode::Busy);
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty() && r.calls().is_empty(), "no job and no side effect: {}", r.calls());
    drop(held);
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    // the lock is released when the job ends, so the next run can take it
    assert!(overseer_engine::lock::acquire(&r.dir.path().join("run.lock")).is_ok());
}

#[tokio::test]
async fn an_interrupt_during_the_graceful_wait_ends_the_job_and_nothing_is_rebooted() {
    let r = rig("ACTION=reboot\nPOLICY='graceful libvirt'\nPOLICY='graceful-timeout 20'\nSTUBBORN=macOS\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "boot_id", "boot-1\n");
    put(&r, "vms_running.txt", "macOS\n");
    let mut p = policy_with_vms_not_busy();
    p.after_reboot = vec![task("start-vms", TaskKind::StartVms { names: vec!["macOS".into()] })];
    save_policy(&mut c, p).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    c.ok(Operation::Interrupt {}).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Interrupted, "{rec:?}");
    assert!(power_calls(&r).is_empty(), "{:?}", power_calls(&r));
    assert!(!r.dir.path().join("state").join("post-reboot.json").exists());
}

#[tokio::test]
async fn an_interrupt_while_containers_stop_for_a_docker_restart_restarts_nothing() {
    let r = rig("ACTION=services\nEXTRA_SERVICES=docker.service\nPOLICY='graceful docker'\nSTOP_DELAY=20\n").await;
    let mut c = Client::connect(&r.socket).await;
    put(&r, "containers_running.txt", "web\n");
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    c.ok(Operation::Interrupt {}).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Interrupted, "{rec:?}");
    assert!(!r.calls().contains("try-restart"), "no unit was restarted after the interrupt: {}", r.calls());
    assert_eq!(std::fs::read_to_string(r.dir.path().join("containers_running.txt")).unwrap().trim(), "web");
}

fn hook_policy(name: &str, minutes: u32) -> Policy {
    let mut p = empty_policy();
    p.before_reboot = vec![task(name, TaskKind::RunHook { name: name.into(), timeout_minutes: minutes })];
    p
}

fn install_hook(r: &Rig, name: &str, body: &str) {
    let hooks = r.dir.path().join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    std::fs::set_permissions(&hooks, std::fs::Permissions::from_mode(0o755)).unwrap();
    let hook = hooks.join(name);
    std::fs::write(&hook, body).unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn a_hook_that_overruns_is_asked_with_sigint_and_a_polite_one_ends_the_job_with_a_note() {
    let r = rig_with("ACTION=reboot\n", Duration::from_millis(400), None).await;
    let mut c = Client::connect(&r.socket).await;
    install_hook(&r, "slow", "#!/bin/sh\nexec sleep 30\n");
    save_policy(&mut c, hook_policy("slow", 1)).await;
    let id = reboot_id(&mut c).await;
    let started = Instant::now();
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("did not finish in time"));
    assert!(started.elapsed() < Duration::from_secs(10), "SIGINT ended it, no waiting for the full 30 s");
    assert!(log_text(&mut c, &job).await.contains("asking it to stop (SIGINT)"));
    assert!(power_calls(&r).is_empty());
}

#[tokio::test]
async fn a_hook_that_ignores_sigint_and_sigterm_is_never_killed_and_the_job_fails_with_a_note() {
    let r = rig_with("ACTION=reboot\n", Duration::from_millis(400), None).await;
    let mut c = Client::connect(&r.socket).await;
    install_hook(&r, "stubborn", "#!/bin/sh\ntrap '' INT TERM\necho $$ > \"$(dirname \"$0\")/../hook.pid\"\nsleep 5\n");
    save_policy(&mut c, hook_policy("stubborn", 1)).await;
    let id = reboot_id(&mut c).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Failed, "{rec:?}");
    let note = rec.note.unwrap_or_default();
    assert!(note.contains("SIGINT and SIGTERM") && note.contains("nothing was killed"), "{note}");
    let log = log_text(&mut c, &job).await;
    assert!(log.contains("(SIGINT)") && log.contains("SIGTERM sent") && log.contains("never kills"), "{log}");
    let pid = std::fs::read_to_string(r.dir.path().join("hook.pid")).unwrap().trim().to_string();
    assert!(Path::new(&format!("/proc/{pid}")).exists(), "the hook is still running: it was left alone, not killed");
    assert!(power_calls(&r).is_empty(), "the reboot did not happen");
    // the executor is free for the next job, so one stuck hook cannot wedge the queue
    r.conf("ACTION=services\n");
    let job = c.job(Operation::RestartServices { units: vec![] }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
}

#[test]
fn the_native_restart_code_has_no_forced_stop_or_power_off_in_it() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    // run.rs spawns every command the executor runs (`capture` for the short ones): it is part of this promise too.
    let mut files = vec![dir.join("ops.rs"), dir.join("run.rs")];
    files.extend(std::fs::read_dir(dir.join("ops")).unwrap().flatten().map(|e| e.path()));
    for path in files.into_iter().filter(|p| p.extension().is_some_and(|x| x == "rs")) {
        let text = std::fs::read_to_string(&path).unwrap();
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap();
            for bad in [
                "SIGKILL",
                ".kill()",
                "start_kill",
                "kill_on_drop(true)",
                "kill -9",
                "destroy",
                "reboot -f",
                "poweroff -f",
                "\"--force\"",
                "\"-f\"",
                "sysrq",
            ] {
                assert!(!code.contains(bad), "{}:{}: {line}", path.display(), n + 1);
            }
        }
    }
}

#[tokio::test]
async fn run_options_change_the_upgrade_the_cache_clean_and_the_skipped_stages() {
    let r = rig("STEPS=1\nDELAY=0.01\n").await;
    let mut c = Client::connect(&r.socket).await;
    let options = RunOptions { safe_upgrade: true, autoclean: true, skip: vec![SkipStage::SnapPrune, SkipStage::Firmware] };
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: options.clone() }).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.state, JobState::Ok);
    // The approver and the audit log see the options, not just "apply all".
    assert_eq!(rec.summary, "apply all (safe upgrade, autoclean, skip snap-prune firmware)");
    let calls = r.calls();
    assert!(calls.contains("upgrade --with-new-pkgs") && !calls.contains("full-upgrade"), "{calls}");
    assert!(calls.contains("autoclean") && !calls.contains(" clean"), "{calls}");
    let log = c.log(&id, 0).await.lines.join("\n");
    assert!(log.contains("snap-prune") && log.contains("firmware"), "the skipped stages are named in the run log: {log}");
}

#[tokio::test]
async fn the_default_options_still_run_a_full_upgrade_and_clean_the_whole_cache() {
    let r = rig("STEPS=1\nDELAY=0.01\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: RunOptions::default() }).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.summary, "apply all");
    let calls = r.calls();
    assert!(calls.contains("full-upgrade") && !calls.contains("with-new-pkgs"), "{calls}");
    assert!(!calls.contains("autoclean"), "{calls}");
}

#[tokio::test]
async fn a_plan_with_options_previews_the_same_run() {
    let r = rig("ACTION=none\n").await;
    let mut c = Client::connect(&r.socket).await;
    let options = RunOptions { safe_upgrade: false, autoclean: false, skip: vec![SkipStage::Autoremove, SkipStage::RcPurge] };
    let Reply::Plan { doc, .. } = c.ok(Operation::Plan { options }).await else { panic!() };
    let skipped: Vec<&str> = doc["policy"]["skipped_stages"].as_array().unwrap().iter().filter_map(|s| s.as_str()).collect();
    assert!(skipped.contains(&"autoremove") && skipped.contains(&"rc-purge"), "{skipped:?}");
    let Reply::Plan { doc, .. } = c.ok(Operation::Plan { options: RunOptions::default() }).await else { panic!() };
    assert!(!doc["policy"]["skipped_stages"].as_array().unwrap().iter().any(|s| s == "autoremove"));
}

#[tokio::test]
async fn options_on_a_package_list_and_unknown_stages_are_refused_before_anything_runs() {
    let r = rig("STEPS=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    for bad in [
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"apply","scope":{"kind":"packages","names":["libtiff6"]},"options":{"safe_upgrade":true}}}"#,
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"apply","scope":{"kind":"all"},"options":{"skip":["upgrade"]}}}"#,
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"apply","scope":{"kind":"all"},"options":{"skip":["snap-prune; reboot"]}}}"#,
        r#"{"v":1,"id":1,"on_behalf_of":"t","request":{"op":"apply","scope":{"kind":"all"},"options":{"command":"id"}}}"#,
    ] {
        match c.raw(bad).await {
            Some(Frame::Error { code: ErrorCode::Invalid, .. }) => {}
            other => panic!("{bad} -> {other:?}"),
        }
    }
    assert!(r.calls().is_empty(), "{}", r.calls());
}

#[tokio::test]
async fn a_policy_that_requires_the_safe_upgrade_and_obsolete_cache_clean_binds_every_run() {
    let r = rig("STEPS=1\nDELAY=0.01\nPOLICY=upgrade-mode safe\nPOLICY=cache-clean obsolete\n").await;
    let mut c = Client::connect(&r.socket).await;
    // The plan previews what the run will do, whatever the request asks for.
    let Reply::Plan { doc, .. } = c.ok(Operation::Plan { options: RunOptions::default() }).await else { panic!() };
    assert_eq!(doc["apt"]["full_upgrade"], false, "{doc}");
    assert!(doc["policy"]["rules"].to_string().contains("upgrade-mode: safe"), "{doc}");
    // An ordinary update, with no options, still obeys the device's settings.
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: RunOptions::default() }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    let calls = r.calls();
    assert!(calls.contains("upgrade --with-new-pkgs") && !calls.contains("full-upgrade"), "{calls}");
    assert!(calls.contains("autoclean"), "{calls}");
}

// ---- update settings (the managed block of the policy file) --------------------------------------------

/// Write a policy file the way root would own it: mode 0644 whatever the test process's umask.
fn put_policy(file: &Path, text: &str) {
    std::fs::write(file, text).unwrap();
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o644)).unwrap();
}

fn lock_of(name: &str) -> PackageLock {
    PackageLock { package: pkg(name), version: None, since: None }
}

async fn read_settings(c: &mut Client) -> SettingsInfo {
    let Reply::UpdateSettings { info } = c.ok(Operation::GetUpdateSettings {}).await else { panic!() };
    info
}

#[tokio::test]
async fn settings_are_written_to_a_block_in_the_policy_file_and_locks_hold_and_release_packages() {
    let r = rig("").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "# mine\nhold nvidia-*\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    assert!(info.exists && info.writable && info.managed == UpdateSettings::default(), "{info:?}");
    assert_eq!(info.file.hold, ["nvidia-*"]);

    let want = UpdateSettings {
        upgrade_mode: UpgradeMode::Safe,
        cache_clean: CacheClean::Obsolete,
        skip: vec![SkipStage::SnapPrune],
        locks: vec![lock_of("libtiff6"), lock_of("curl")],
    };
    let Reply::UpdateSettings { info: after } =
        c.ok(Operation::SetUpdateSettings { expect_revision: info.revision.clone(), settings: want.clone() }).await
    else {
        panic!()
    };
    // The packages were held at once, the owner's text is untouched, and the new block is in the file.
    let calls = r.calls();
    assert!(calls.contains("apt-mark hold libtiff6") && calls.contains("apt-mark hold curl"), "{calls}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("# mine\nhold nvidia-*\n"), "{text}");
    assert!(
        text.contains("upgrade-mode safe") && text.contains("cache-clean obsolete") && text.contains("skip-stage snap-prune"),
        "{text}"
    );
    assert!(text.contains("hold libtiff6") && text.contains("hold curl"), "{text}");
    assert_eq!(after.managed.upgrade_mode, UpgradeMode::Safe);
    assert!(after.managed.locks.iter().all(|l| l.since.is_some()), "a new lock is dated by the machine: {after:?}");
    assert_ne!(after.revision, info.revision);
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o644, "the file keeps its mode");
    assert!(std::fs::read_dir(r.dir.path().join("state/policy-backups")).unwrap().count() == 1, "the old text was kept");

    // A stale revision is refused and changes nothing.
    let (code, msg) =
        c.err(Operation::SetUpdateSettings { expect_revision: info.revision.clone(), settings: UpdateSettings::default() }).await;
    assert_eq!(code, ErrorCode::Stale, "{msg}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);

    // Unlocking releases the package, but never one the owner holds by hand.
    let keep_curl = UpdateSettings { locks: vec![lock_of("curl")], ..want };
    c.ok(Operation::SetUpdateSettings { expect_revision: after.revision.clone(), settings: keep_curl }).await;
    let calls = r.calls();
    assert!(calls.contains("apt-mark unhold libtiff6") && !calls.contains("apt-mark unhold curl"), "{calls}");
}

#[tokio::test]
async fn a_failed_hold_changes_nothing_and_undoes_what_was_done() {
    let r = rig("FAIL_HOLD=openssh-server\n").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("libtiff6"), lock_of("openssh-server")], ..UpdateSettings::default() };
    let (code, msg) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    assert_eq!(code, ErrorCode::Refused, "{msg}");
    assert!(msg.contains("nothing was changed") && msg.contains("openssh-server"), "{msg}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hold x\n");
    let calls = r.calls();
    assert!(calls.contains("apt-mark hold libtiff6") && calls.contains("apt-mark unhold libtiff6"), "the first hold was undone: {calls}");
}

/// Audit 2026-12-06: the undo after a failed change used to `unhold` a package that was already on hold before the change
/// began (a hold the person or another tool had made), and said nothing when a mark could not be put back.
#[tokio::test]
async fn a_failed_change_never_releases_a_hold_that_was_there_before_and_says_what_it_could_not_put_back() {
    // `curl` is already held by something else; `libtiff6` is not. The second lock fails.
    let r = rig("HELD=curl\nFAIL_HOLD=openssh-server\n").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("curl"), lock_of("libtiff6"), lock_of("openssh-server")], ..UpdateSettings::default() };
    let (code, msg) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    assert_eq!(code, ErrorCode::Refused, "{msg}");
    let calls = r.calls();
    assert!(!calls.contains("apt-mark hold curl"), "a package that is already held needs no mark: {calls}");
    assert!(calls.contains("apt-mark hold libtiff6") && calls.contains("apt-mark unhold libtiff6"), "{calls}");
    assert!(!calls.contains("apt-mark unhold curl"), "the earlier hold on curl is not undone: {calls}");
    assert!(!msg.contains("could not be put back"), "{msg}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hold x\n");

    // A mark that cannot be put back is named in the error, so nobody believes the host is as it was.
    let r = rig("FAIL_HOLD=openssh-server\nFAIL_UNHOLD=libtiff6\n").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("libtiff6"), lock_of("openssh-server")], ..UpdateSettings::default() };
    let (code, msg) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    assert_eq!(code, ErrorCode::Refused, "{msg}");
    assert!(msg.contains("could not be put back") && msg.contains("apt-mark unhold libtiff6"), "{msg}");
}

/// Audit round 2: saving settings used to turn a CRLF policy file into an LF one.
#[tokio::test]
async fn saving_settings_keeps_a_crlf_policy_file_crlf() {
    let r = rig("").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "# mine\r\nhold nvidia-*\r\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    assert_eq!(info.file.hold, ["nvidia-*"], "a CRLF file reads cleanly: {info:?}");
    let want = UpdateSettings { upgrade_mode: UpgradeMode::Safe, ..UpdateSettings::default() };
    c.ok(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("# mine\r\nhold nvidia-*\r\n") && text.contains("upgrade-mode safe\r\n"), "{text:?}");
    assert!(!text.replace("\r\n", "").contains('\n'), "no bare LF was introduced: {text:?}");
}

/// Audit round 2: a slow package manager used to be able to hold a settings change far past the daemon's 600 s request
/// limit. The marks now share one budget; a change that runs out is refused and its finished marks are undone.
#[tokio::test]
async fn a_settings_change_that_runs_out_of_time_is_refused_and_undoes_its_marks() {
    let limits = overseer_exec::SettingsLimits {
        plan: Duration::from_secs(20),
        mark: Duration::from_secs(5),
        marks_total: Duration::from_millis(1500),
        undo_total: Duration::from_secs(10),
    };
    let r = rig_full("MARK_DELAY=1\n", Duration::from_secs(30), None, limits).await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("libtiff6"), lock_of("curl"), lock_of("openssh-server")], ..UpdateSettings::default() };
    let started = std::time::Instant::now();
    let (code, msg) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    assert_eq!(code, ErrorCode::Refused, "{msg}");
    assert!(msg.contains("nothing was changed") && !msg.contains("could not be put back"), "{msg}");
    assert!(started.elapsed() < Duration::from_secs(8), "the change stopped at its budget: {:?}", started.elapsed());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hold x\n", "the file is untouched");
    let calls = r.calls();
    assert!(
        calls.contains("apt-mark hold libtiff6") && calls.contains("apt-mark unhold libtiff6"),
        "the finished mark was undone: {calls}"
    );
    assert!(calls.contains("apt-mark unhold curl"), "the mark that was cut short is put back too, as it may have taken effect: {calls}");
    assert!(!calls.contains("openssh-server"), "no mark was started once the budget was spent: {calls}");
}

/// The undo has its own, smaller budget; what it cannot reach is named instead of being claimed undone.
#[tokio::test]
async fn an_undo_that_runs_out_of_time_names_the_marks_it_did_not_put_back() {
    let limits = overseer_exec::SettingsLimits {
        plan: Duration::from_secs(20),
        mark: Duration::from_secs(5),
        marks_total: Duration::from_secs(20),
        undo_total: Duration::from_millis(1500),
    };
    let r = rig_full("MARK_DELAY=1\nFAIL_HOLD=openssh-server\n", Duration::from_secs(30), None, limits).await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("libtiff6"), lock_of("curl"), lock_of("openssh-server")], ..UpdateSettings::default() };
    let (code, msg) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    assert_eq!(code, ErrorCode::Refused, "{msg}");
    // Undo runs newest first: curl gets 1 s, libtiff6 is cut short by the 0.5 s left and is reported.
    assert!(msg.contains("could not be put back") && msg.contains("apt-mark unhold libtiff6"), "{msg}");
    assert!(!msg.contains("apt-mark unhold curl"), "{msg}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hold x\n");
}

/// A release only unholds what the package manager actually holds: a lock whose hold was already removed by hand is
/// dropped from the block without a mark that could fail or surprise.
#[tokio::test]
async fn releasing_a_lock_that_is_no_longer_held_makes_no_package_mark() {
    let r = rig("").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "# mine\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let Reply::UpdateSettings { info } = c
        .ok(Operation::SetUpdateSettings {
            expect_revision: info.revision,
            settings: UpdateSettings { locks: vec![lock_of("curl")], ..Default::default() },
        })
        .await
    else {
        panic!()
    };
    assert!(r.calls().contains("apt-mark hold curl"));
    // someone releases it outside Overseer
    std::fs::write(r.dir.path().join("calls.log"), "").unwrap();
    c.ok(Operation::SetUpdateSettings { expect_revision: info.revision, settings: UpdateSettings::default() }).await;
    assert!(!r.calls().contains("apt-mark"), "nothing to release: {}", r.calls());
    assert!(!std::fs::read_to_string(&file).unwrap().contains("hold curl"));
}

#[tokio::test]
async fn a_broken_or_untrusted_policy_file_is_reported_and_never_rewritten() {
    let r = rig("").await;
    let file = r.dir.path().join("policy.conf");
    let mut c = Client::connect(&r.socket).await;
    // A typo in the owner's part.
    put_policy(&file, "hold x\nfrobnicate\n");
    assert_eq!(c.err(Operation::GetUpdateSettings {}).await.0, ErrorCode::Unavailable);
    let (code, _) = c
        .err(Operation::SetUpdateSettings {
            expect_revision: overseer_proto::settings::text_revision("hold x\nfrobnicate\n"),
            settings: UpdateSettings::default(),
        })
        .await;
    assert_eq!(code, ErrorCode::Unavailable);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hold x\nfrobnicate\n");
    // Writable by others: shown, but not changed.
    put_policy(&file, "hold x\n");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o666)).unwrap();
    let info = read_settings(&mut c).await;
    assert!(!info.writable && info.note.contains("written by others"), "{info:?}");
    let (code, _) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: UpdateSettings::default() }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(r.calls().is_empty(), "no package was touched: {}", r.calls());
}

#[tokio::test]
async fn a_missing_policy_file_is_created_and_a_running_job_blocks_a_change() {
    let r = rig("STEPS=20\nDELAY=0.05\n").await;
    let file = r.dir.path().join("policy.conf");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    assert!(!info.exists && info.writable && info.managed == UpdateSettings::default());
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: RunOptions::default() }).await;
    let (code, _) =
        c.err(Operation::SetUpdateSettings { expect_revision: info.revision.clone(), settings: UpdateSettings::default() }).await;
    assert_eq!(code, ErrorCode::Busy);
    c.ok(Operation::Interrupt {}).await;
    c.finished(&id).await;
    let want = UpdateSettings { skip: vec![SkipStage::Firmware], ..UpdateSettings::default() };
    c.ok(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("skip-stage firmware") && text.lines().count() == 3, "{text}");
}

#[tokio::test]
async fn package_states_say_what_is_installed_and_change_nothing() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let names = ["libtiff6", "curl", "ghost-pkg", "removed-pkg"].map(pkg).to_vec();
    let Reply::PackageStates { states } = c.ok(Operation::GetPackageStates { names }).await else { panic!() };
    let got: Vec<(&str, Option<&str>)> = states.iter().map(|s| (s.package.as_str(), s.installed.as_deref())).collect();
    assert_eq!(
        got,
        [("libtiff6", Some("4.5.1+git230720-1ubuntu2")), ("curl", Some("8.5.0-2ubuntu10")), ("ghost-pkg", None), ("removed-pkg", None)],
        "in the order asked; a package that is unknown, or only has its configuration left, is not installed"
    );
    assert!(!r.calls().contains("apt-mark"), "a read touches nothing: {}", r.calls());
    // Asking about nothing, or about too many, is refused when the request is read.
    assert!(Operation::GetPackageStates { names: vec![] }.check_limits().is_err());
    assert!(Operation::GetPackageStates { names: vec![pkg("curl"); 257] }.check_limits().is_err());
}

#[tokio::test]
async fn an_update_run_cannot_start_while_a_settings_change_is_between_its_package_marks() {
    let r = rig("MARK_DELAY=1\n").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("libtiff6")], ..UpdateSettings::default() };
    let socket = r.socket.clone();
    let writer = tokio::spawn(async move {
        let mut w = Client::connect(&socket).await;
        w.ok(Operation::SetUpdateSettings { expect_revision: info.revision, settings: want }).await;
    });
    // Wait until the first package mark has been made, then ask for an update run.
    for _ in 0..100 {
        if r.calls().contains("apt-mark hold libtiff6") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (code, msg) = c.err(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    assert_eq!(code, ErrorCode::Busy, "{msg}");
    assert!(msg.contains("update settings"), "{msg}");
    writer.await.unwrap();
}

/// Two settings changes never overlap, and the "in progress" mark clears whichever way the first one ends, so the next one
/// is accepted (here: after a normal finish and after one refused at the revision check).
#[tokio::test]
async fn a_second_settings_change_is_refused_while_one_runs_and_accepted_when_it_has_ended() {
    let r = rig("MARK_DELAY=1\n").await;
    let file = r.dir.path().join("policy.conf");
    put_policy(&file, "hold x\n");
    let mut c = Client::connect(&r.socket).await;
    let info = read_settings(&mut c).await;
    let want = UpdateSettings { locks: vec![lock_of("libtiff6")], ..UpdateSettings::default() };
    let socket = r.socket.clone();
    let rev = info.revision.clone();
    let first = tokio::spawn(async move {
        let mut w = Client::connect(&socket).await;
        w.ok(Operation::SetUpdateSettings { expect_revision: rev, settings: want }).await
    });
    for _ in 0..100 {
        if r.calls().contains("apt-mark hold libtiff6") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (code, msg) =
        c.err(Operation::SetUpdateSettings { expect_revision: info.revision.clone(), settings: UpdateSettings::default() }).await;
    assert_eq!(code, ErrorCode::Busy, "{msg}");
    assert!(msg.contains("in progress"), "{msg}");
    let Reply::UpdateSettings { info: after } = first.await.unwrap() else { panic!() };
    // The stale revision is refused (Stale, not Busy), and the next change with the right revision still goes through.
    let (code, _) = c.err(Operation::SetUpdateSettings { expect_revision: info.revision, settings: UpdateSettings::default() }).await;
    assert_eq!(code, ErrorCode::Stale);
    c.ok(Operation::SetUpdateSettings { expect_revision: after.revision, settings: UpdateSettings::default() }).await;
}

// ---- the service manager (S0 reads, S1 actions): docs/SERVICES_MANAGER.md ------------------------------------------------

mod service_manager {
    use super::*;
    use overseer_proto::approvals::Class;
    use overseer_proto::services::{Confirm, Params, ReasonCode, StateFilter, UnitKind, UnitRow, refusal_for};

    async fn list(c: &mut Client, filter: UnitFilter) -> (Vec<UnitRow>, u32, bool, Vec<String>) {
        match c.ok(Operation::ListUnits { filter }).await {
            Reply::Units { units, total, truncated, notes, .. } => (units, total, truncated, notes),
            other => panic!("{other:?}"),
        }
    }

    fn sentence(code: ReasonCode, unit: &str, via: Option<&str>) -> String {
        let p = Params::new().with("unit", unit).with("via", via.unwrap_or(""));
        refusal_for(code, &p, false)
    }

    fn put(r: &Rig, rel: &str, text: &str) {
        let path = r.dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    async fn run(c: &mut Client, name: &str, action: ServiceAction) -> JobRecord {
        let id = c.job(Operation::ServiceControl { unit: unit(name), action }).await;
        c.finished(&id).await
    }

    async fn refused(c: &mut Client, name: &str, action: ServiceAction) -> String {
        let (code, msg) = c.err(Operation::ServiceControl { unit: unit(name), action }).await;
        assert_eq!(code, ErrorCode::Refused, "{name}: {msg}");
        msg
    }

    #[tokio::test]
    async fn the_list_is_two_systemctl_calls_and_each_row_says_what_may_be_done() {
        let r = rig("").await;
        put(
            &r,
            "unit-files.txt",
            "cups.service enabled -\nsmbd.service enabled -\napt-daily.timer enabled -\nspare.service disabled -\nipmidrv.service alias -\nnftables.service disabled -\nsystemd-fsck@.service static -\n",
        );
        let mut c = Client::connect(&r.socket).await;
        let (rows, total, truncated, notes) = list(&mut c, UnitFilter::default()).await;
        assert!(!truncated && notes.is_empty(), "{notes:?}");
        assert_eq!(total as usize, rows.len());
        assert_eq!(r.calls().lines().filter(|l| l.starts_with("systemctl")).count(), 2, "{}", r.calls());
        assert!(r.calls().contains("show") && r.calls().contains("list-unit-files"), "{}", r.calls());
        let by = |n: &str| {
            rows.iter()
                .find(|u| u.name == n)
                .unwrap_or_else(|| panic!("{n} missing from {:?}", rows.iter().map(|u| &u.name).collect::<Vec<_>>()))
        };
        let cups = by("cups.service");
        assert_eq!((cups.kind, cups.active.as_str(), cups.enablement.as_str()), (UnitKind::Service, "active", "enabled"));
        assert!(cups.allowed.contains(&ServiceAction::Restart) && cups.protection.is_none());
        // a unit file that was never loaded is still listed, from list-unit-files
        let spare = by("spare.service");
        assert_eq!((spare.active.as_str(), spare.enablement.as_str()), ("inactive", "disabled"));
        assert_eq!(by("apt-daily.timer").kind, UnitKind::Timer);
        // ufw-like and ipmi units are out of scope: listed, carrying a blocked note and no stop/restart
        let nft = by("nftables.service");
        assert!(nft.protection.as_ref().is_some_and(|n| n.level == ProtectionLevel::Blocked));
        assert!(!nft.allowed.contains(&ServiceAction::Restart) && !nft.allowed.contains(&ServiceAction::Stop));
        assert!(by("ipmidrv.service").protection.is_some(), "an alias state must not panic and stays protected");
        // reading is not a job and records nothing
        let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
        assert!(jobs.is_empty());
    }

    #[tokio::test]
    async fn the_list_filters_by_kind_state_text_and_protection_and_handles_odd_values() {
        let r = rig("NOT_SET_MEMORY=1\nINACTIVE=cups.service\n").await;
        put(&r, "uptime", "7200.50 14000.00\n");
        let mut c = Client::connect(&r.socket).await;
        let only = |f: UnitFilter| async { f };
        let _ = only;
        let (timers, ..) = list(&mut c, UnitFilter { kinds: vec![UnitKind::Timer], ..Default::default() }).await;
        assert!(!timers.is_empty() && timers.iter().all(|u| u.kind == UnitKind::Timer));
        let (failed, ..) = list(&mut c, UnitFilter { state: StateFilter::Failed, ..Default::default() }).await;
        assert_eq!(failed.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), vec!["cups.service"]);
        assert!(failed[0].failed && failed[0].result == "exit-code");
        let (found, ..) = list(&mut c, UnitFilter { query: "SMB".into(), ..Default::default() }).await;
        assert_eq!(found.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), vec!["smbd.service"]);
        let (warned, ..) = list(&mut c, UnitFilter { protected: true, ..Default::default() }).await;
        assert!(warned.iter().all(|u| u.protection.is_some()) && warned.iter().any(|u| u.name == "smbd.service"));
        // `[not set]` memory and the u64::MAX sentinel are unknown, not zero and not a panic
        let (all, ..) = list(&mut c, UnitFilter::default()).await;
        assert!(all.iter().all(|u| u.memory_bytes.is_none() && u.cpu_secs.is_none()));
        // `since` is the wall-clock moment the unit went active: boot (uptime) + 3600 s monotonic
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let since = all.iter().find(|u| u.name == "smbd.service").unwrap().since.expect("since");
        let expected = now - (7200 - 3600);
        assert!(since.abs_diff(expected) <= 5, "{since} vs {expected}");
    }

    #[tokio::test]
    async fn a_huge_list_is_capped_and_says_how_many_there_really_are() {
        let r = rig("").await;
        let mut text = String::new();
        for i in 0..1600 {
            text.push_str(&format!("Id=bulk{i:04}.service\nNames=bulk{i:04}.service\nLoadState=loaded\nDescription=Bulk unit {i}\nActiveState=active\nSubState=running\nUnitFileState=enabled\nFragmentPath=/lib/systemd/system/bulk{i:04}.service\nMainPID=1\nMemoryCurrent=[not set]\n\n"));
        }
        put(&r, "units.show", &text);
        let mut c = Client::connect(&r.socket).await;
        let (rows, total, truncated, _) = list(&mut c, UnitFilter { limit: 1500, ..Default::default() }).await;
        assert_eq!(total, 1600);
        assert!(truncated && rows.len() <= 1500 && !rows.is_empty());
        let (rows, total, truncated, _) = list(&mut c, UnitFilter::default()).await;
        assert!(truncated && rows.len() == 500 && total == 1600, "{} {total}", rows.len());
    }

    #[tokio::test]
    async fn needs_restart_comes_from_the_verdict_and_a_failure_to_read_it_is_a_note() {
        let r = rig("ACTION=services\n").await;
        let mut c = Client::connect(&r.socket).await;
        let (rows, _, _, notes) = list(&mut c, UnitFilter { restart_flags: true, ..Default::default() }).await;
        assert!(notes.is_empty(), "{notes:?}");
        let flagged: Vec<&str> = rows.iter().filter(|u| u.needs_restart == Some(true)).map(|u| u.name.as_str()).collect();
        assert!(flagged.contains(&"smbd.service"), "{flagged:?}");
        let (only, ..) = list(&mut c, UnitFilter { needs_restart: true, ..Default::default() }).await;
        assert!(only.iter().all(|u| u.needs_restart == Some(true)) && only.len() == flagged.len());
        // without the flag the verdict is not read at all
        let (plain, ..) = list(&mut c, UnitFilter::default()).await;
        assert!(plain.iter().all(|u| u.needs_restart.is_none()));
        // a broken policy file makes the verdict unreadable: the list still answers, with a note
        r.conf("ACTION=services\nPOLICY='frobnicate'\n");
        let (rows, _, _, notes) = list(&mut c, UnitFilter { restart_flags: true, ..Default::default() }).await;
        assert!(!rows.is_empty() && !notes.is_empty(), "{notes:?}");
        assert!(rows.iter().all(|u| u.needs_restart.is_none()));
    }

    #[tokio::test]
    async fn the_journal_is_cleaned_redacted_capped_and_needs_no_job() {
        let r = rig("STEPS=100\nDELAY=0.2\n").await;
        let line = |ts: u64, prio: u8, msg: serde_json::Value| {
            serde_json::json!({"__REALTIME_TIMESTAMP": (ts * 1_000_000).to_string(), "PRIORITY": prio.to_string(), "SYSLOG_IDENTIFIER": "cupsd", "_PID": "42", "MESSAGE": msg}).to_string()
        };
        let long = "x".repeat(900);
        let journal = [
            line(1000, 6, "started \u{1b}[31mred\u{1b}[0m and ok".into()),
            line(1001, 3, "login with password=hunter2 and token: abcd1234 failed".into()),
            line(1002, 4, "two\nlines here".into()),
            line(1003, 6, serde_json::json!([1, 2, 3, 4])),
            line(1004, 6, long.into()),
            line(1005, 6, "start api_key=k-9f3a apikey: k-77 passphrase=\"two words\" done".into()),
        ]
        .join("\n");
        put(&r, "journal/cups.service.jsonl", &format!("{journal}\n"));
        let mut c = Client::connect(&r.socket).await;
        // reads work while a job runs and while the queue is held
        let busy = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
        let Reply::Journal { lines, truncated, .. } =
            c.ok(Operation::ReadJournal { unit: unit("cups.service"), lines: 0, errors_only: false }).await
        else {
            panic!()
        };
        assert!(!truncated && lines.len() == 6);
        assert_eq!(lines[0].text, "started [31mred[0m and ok");
        assert!(!lines[0].text.contains('\u{1b}'));
        assert!(
            lines[1].text.contains("password=[redacted]")
                && lines[1].text.contains("token: [redacted]")
                && !lines[1].text.contains("hunter2")
                && !lines[1].text.contains("abcd1234"),
            "{}",
            lines[1].text
        );
        assert!(
            lines[5].text.contains("api_key=[redacted]")
                && lines[5].text.contains("apikey: [redacted]")
                && lines[5].text.contains("passphrase=\"[redacted]\"")
                && !["k-9f3a", "k-77", "two", "words"].iter().any(|w| lines[5].text.contains(w))
                && lines[5].text.ends_with("done"),
            "{}",
            lines[5].text
        );
        assert_eq!(lines[2].text, "two / lines here");
        assert_eq!(lines[3].text, "[binary data, 4 bytes]");
        assert_eq!(lines[4].text.chars().count(), 500);
        assert_eq!((lines[1].prio, lines[1].who.as_str(), lines[1].at), (3, "cupsd[42]", 1001));
        c.ok(Operation::Interrupt {}).await;
        c.finished(&busy).await;
        c.ok(Operation::Hold {}).await;
        let Reply::Journal { lines, .. } = c.ok(Operation::ReadJournal { unit: unit("cups.service"), lines: 2, errors_only: false }).await
        else {
            panic!()
        };
        assert_eq!(lines.len(), 2);
        let Reply::Journal { lines, .. } = c.ok(Operation::ReadJournal { unit: unit("cups.service"), lines: 50, errors_only: true }).await
        else {
            panic!()
        };
        assert!(lines.iter().all(|l| l.prio <= 4) && lines.len() == 2);
        assert!(r.calls().contains("journalctl --no-pager -o json -u cups.service -n 50 -p warning"), "{}", r.calls());
        // a journal that cannot be read is Unavailable with the reason, not a crash; too many lines is invalid
        r.conf("JOURNAL_FAIL=cups.service\n");
        assert_eq!(
            c.err(Operation::ReadJournal { unit: unit("cups.service"), lines: 10, errors_only: false }).await.0,
            ErrorCode::Unavailable
        );
    }

    #[tokio::test]
    async fn a_unit_reads_back_with_what_may_be_done_to_it() {
        let r = rig("ALIAS=sshd.service:ssh.service\nREQUIRED_BY=cups.service:ssh.service\n").await;
        let mut c = Client::connect(&r.socket).await;
        let info = unit_info(&mut c, "cups.service").await;
        assert_eq!(info.kind, Some(UnitKind::Service));
        assert!(info.main_pid.is_some() && info.memory_bytes == Some(1_048_576) && info.cpu_secs == Some(5));
        assert!(info.can_reload && !info.template && !info.transient);
        assert_eq!(info.actions.len(), ActionKey::ALL.len());
        let state = |i: &UnitInfo, k: ActionKey| i.actions.iter().find(|a| a.action == k).cloned().unwrap();
        assert!(state(&info, ActionKey::Start).allowed && state(&info, ActionKey::Reload).allowed);
        // a unit that a lifeline requires may not be stopped or restarted, and the reason names the lifeline
        let stop = state(&info, ActionKey::Stop);
        assert!(!stop.allowed && stop.reason == Some(ReasonCode::ViaDependents) && stop.via.as_deref() == Some("ssh.service"), "{stop:?}");
        assert!(!state(&info, ActionKey::Restart).allowed);
        // the lifeline itself is guarded: restart (with care), start, reload and reset-failed only
        let ssh = unit_info(&mut c, "ssh.service").await;
        assert!(ssh.protection.as_ref().is_some_and(|n| n.level == ProtectionLevel::Guarded));
        for a in &ssh.actions {
            let may = matches!(a.action, ActionKey::Start | ActionKey::Restart | ActionKey::Reload | ActionKey::ResetFailed);
            assert_eq!(a.allowed, may, "{a:?}");
        }
        let restart = state(&ssh, ActionKey::Restart);
        assert_eq!(
            (restart.reason, restart.class, restart.confirm),
            (Some(ReasonCode::GuardedRestart), Class::Critical, Confirm::Explicit)
        );
        assert_eq!(state(&ssh, ActionKey::Start).class, Class::Restart);
        let alias = unit_info(&mut c, "sshd.service").await;
        assert!(alias.aliases.contains(&"ssh.service".to_string()));
    }

    #[tokio::test]
    async fn every_route_to_a_protected_unit_is_refused_with_the_same_words_and_no_job() {
        let r = rig("ALIAS=mydaemon.service:ssh.service\nTRIGGERS=ssh-alt.socket:ssh.service\nREQUIRED_BY=cups.service:ssh.service\nREQUIRED_BY=nmbd.service:ssh-alt.socket\n").await;
        let mut c = Client::connect(&r.socket).await;
        // by name, with case and a template instance
        assert_eq!(refused(&mut c, "SSH.service", ServiceAction::Stop).await, sentence(ReasonCode::Lifeline, "SSH.service", None));
        assert!(refused(&mut c, "ssh@x.service", ServiceAction::Restart).await.contains("cannot be controlled from here"));
        // by alias (the unit's Id is a protected one): the alias is the same unit, so it is guarded the same way
        let m = refused(&mut c, "mydaemon.service", ServiceAction::Stop).await;
        assert_eq!(m, sentence(ReasonCode::ViaAlias, "mydaemon.service", Some("ssh.service")));
        // by trigger (one hop)
        let m = refused(&mut c, "ssh-alt.socket", ServiceAction::Stop).await;
        assert_eq!(m, sentence(ReasonCode::ViaTrigger, "ssh-alt.socket", Some("ssh.service")));
        // by dependents: stopping or restarting cups would take ssh down with it, but starting it harms nothing
        let m = refused(&mut c, "cups.service", ServiceAction::Stop).await;
        assert_eq!(m, sentence(ReasonCode::ViaDependents, "cups.service", Some("ssh.service")));
        refused(&mut c, "cups.service", ServiceAction::Restart).await;
        refused(&mut c, "cups.service", ServiceAction::DisableNow).await;
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Start).await.state, JobState::Ok);
        // no refusal created a job or ran a verb
        let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert!(!r.calls().contains("systemctl stop") && !r.calls().contains("systemctl restart"), "{}", r.calls());
    }

    #[tokio::test]
    async fn the_verb_runs_on_the_canonical_id_and_checks_the_result() {
        let r = rig("ALIAS=cupsd.service:cups.service\n").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "cupsd.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        assert!(
            r.calls().contains("systemctl restart -- cups.service") && !r.calls().contains("restart -- cupsd.service"),
            "{}",
            r.calls()
        );
        let log = c.log(&rec.id, 0).await.lines.join("\n");
        assert!(log.contains("cupsd.service is now active (running), enabled at boot."), "{log}");
        // stop then start: the state really changes, and the post-condition is read back
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Stop).await.state, JobState::Ok);
        assert_eq!(unit_info(&mut c, "cups.service").await.active, "inactive");
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Start).await.state, JobState::Ok);
        assert_eq!(unit_info(&mut c, "cups.service").await.active, "active");
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Disable).await.state, JobState::Ok);
        assert_eq!(unit_info(&mut c, "cups.service").await.enabled, "disabled");
        // a unit that does not come up fails the job and says what was wanted
        r.conf("START_FAILS=cups.service\nALIAS=cupsd.service:cups.service\n");
        let rec = run(&mut c, "cups.service", ServiceAction::Start).await;
        assert_eq!(rec.state, JobState::Failed);
        assert!(rec.note.as_deref().unwrap_or("").contains("did not reach the wanted state"), "{rec:?}");
        // a one-shot that ran and finished is a good start; a daemon that exited 0 right after a start or restart is not
        r.conf("ONESHOT=cups.service\n");
        assert_eq!(unit_info(&mut c, "cups.service").await.service_type, "oneshot");
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Start).await.state, JobState::Ok);
        r.conf("EXITS_CLEAN=cups.service\n");
        assert_eq!(unit_info(&mut c, "cups.service").await.service_type, "simple");
        for action in [ServiceAction::Start, ServiceAction::Restart] {
            let rec = run(&mut c, "cups.service", action).await;
            assert_eq!(rec.state, JobState::Failed, "{action:?} {rec:?}");
            assert!(rec.note.as_deref().unwrap_or("").contains("did not reach the wanted state (running)"), "{rec:?}");
        }
        // a failed verb is a failed job, with the systemd message
        r.conf("FAIL_VERB=restart:cups.service\n");
        let rec = run(&mut c, "cups.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Failed);
    }

    #[tokio::test]
    async fn reload_reset_failed_and_structural_refusals() {
        let r =
            rig("NO_RELOAD=smbd.service\nINACTIVE=nmbd.service\nMASKED=ollama.service\nTRANSIENT=run-u1.service\nMISSING=ghost.service\n")
                .await;
        let mut c = Client::connect(&r.socket).await;
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Reload).await.state, JobState::Ok);
        assert!(r.calls().contains("systemctl reload -- cups.service"));
        assert_eq!(refused(&mut c, "smbd.service", ServiceAction::Reload).await, sentence(ReasonCode::CannotReload, "smbd.service", None));
        // reset-failed clears a failed unit and leaves the rest alone
        assert_eq!(unit_info(&mut c, "nmbd.service").await.active, "failed");
        assert_eq!(run(&mut c, "nmbd.service", ServiceAction::ResetFailed).await.state, JobState::Ok);
        assert_eq!(unit_info(&mut c, "nmbd.service").await.active, "inactive");
        assert_eq!(refused(&mut c, "ollama.service", ServiceAction::Start).await, sentence(ReasonCode::Masked, "ollama.service", None));
        assert_eq!(refused(&mut c, "run-u1.service", ServiceAction::Enable).await, sentence(ReasonCode::Transient, "run-u1.service", None));
        assert_eq!(refused(&mut c, "ghost.service", ServiceAction::Start).await, sentence(ReasonCode::NoSuchUnit, "ghost.service", None));
        assert!(refused(&mut c, "app@.service", ServiceAction::Start).await.contains("app@"), "a template needs an instance");
    }

    #[tokio::test]
    async fn a_unit_that_listens_on_a_reserved_port_is_refused_for_stop_and_restart() {
        let r = rig("").await;
        // 0x2391 = 9105; state 0A = LISTEN; inode 4242 is held by pid 777, which lives in cups.service's cgroup
        put(
            &r,
            "proc/net/tcp",
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:2391 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 4242 1 0000 100 0 0 10 0\n",
        );
        put(&r, "proc/777/cgroup", "0::/system.slice/cups.service\n");
        std::fs::create_dir_all(r.dir.path().join("proc/777/fd")).unwrap();
        std::os::unix::fs::symlink("socket:[4242]", r.dir.path().join("proc/777/fd/3")).unwrap();
        let mut c = Client::connect(&r.socket).await;
        let m = refused(&mut c, "cups.service", ServiceAction::Restart).await;
        assert!(m.contains("9105"), "{m}");
        refused(&mut c, "cups.service", ServiceAction::Stop).await;
        // a unit in another cgroup is untouched by it
        assert_eq!(run(&mut c, "smbd.service", ServiceAction::Restart).await.state, JobState::Ok);
        // blocked is blocked for every verb, as it always was; the read still shows why
        refused(&mut c, "cups.service", ServiceAction::Start).await;
        let info = unit_info(&mut c, "cups.service").await;
        assert_eq!(info.protection.as_ref().map(|n| n.reason), Some(ReasonCode::ReservedPort));
    }

    #[tokio::test]
    async fn collateral_damage_to_a_lifeline_is_repaired_and_fails_the_job() {
        let r = rig("STOPS=cups.service:dbus.service\n").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "cups.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Failed, "{rec:?}");
        let log = c.log(&rec.id, 0).await.lines.join("\n");
        assert!(log.contains("dbus.service") && log.contains("starting it again"), "{log}");
        assert!(r.calls().contains("systemctl start -- dbus.service"), "{}", r.calls());
        assert_eq!(unit_info(&mut c, "dbus.service").await.active, "active");
    }

    #[tokio::test]
    async fn a_restart_goes_through_the_same_pipeline_as_the_verdict_restart() {
        // busy rules and the queue hold, as for every job
        let r = rig("STEPS=100\nDELAY=0.2\n").await;
        let mut c = Client::connect(&r.socket).await;
        let running = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
        assert_eq!(
            c.err(Operation::ServiceControl { unit: unit("cups.service"), action: ServiceAction::Restart }).await.0,
            ErrorCode::Busy
        );
        c.ok(Operation::Interrupt {}).await;
        c.finished(&running).await;
        // the run lock: while another run holds it, a restart is refused and leaves no job
        let held = overseer_engine::lock::acquire(&r.dir.path().join("run.lock")).expect("the test takes the run lock");
        let (code, _) = c.err(Operation::ServiceControl { unit: unit("cups.service"), action: ServiceAction::Restart }).await;
        assert_eq!(code, ErrorCode::Busy);
        drop(held);
        // require-service: a unit that was running and is not afterwards fails the job (the same re-check)
        let r = rig("POLICY='require-service smbd.service'\nSTOPS=cups.service:smbd.service\n").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "cups.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Failed);
        assert!(rec.note.as_deref().unwrap_or("").contains("smbd.service was running before the restart"), "{rec:?}");
    }

    #[tokio::test]
    async fn restarting_docker_stops_the_containers_first_when_the_policy_says_so_and_starts_them_again() {
        let r = rig("POLICY='graceful docker'\n").await;
        put(&r, "containers_running.txt", "db\nweb\n");
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "docker.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        let calls = r.calls();
        let stop = calls.find("docker stop").expect("containers were stopped first");
        let restart = calls.find("systemctl restart -- docker.service").expect("then the unit");
        assert!(stop < restart && calls.contains("docker start"), "{calls}");
        // a stop of docker does not start the containers again: the person asked for it to stay down
        put(&r, "containers_running.txt", "db\n");
        let rec = run(&mut c, "docker.service", ServiceAction::Stop).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        assert_eq!(calls.matches("docker start").count(), r.calls().matches("docker start").count());
    }

    // ---- S2: the guarded restart of the lifelines, the owner's rules and the approval classes ------------------------------

    fn guard_files(r: &Rig) -> Vec<String> {
        std::fs::read_dir(r.dir.path().join("state").join("guards"))
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default()
    }

    fn at(calls: &str, needle: &str) -> usize {
        calls.find(needle).unwrap_or_else(|| panic!("{needle:?} is not in the calls:\n{calls}"))
    }

    #[tokio::test]
    async fn a_guarded_restart_checks_arms_restarts_reads_back_and_then_cancels_the_timer() {
        let r = rig("").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        let calls = r.calls();
        let id = rec.id.to_string();
        let (check, arm, restart, cancel) = (
            at(&calls, "sshd -t"),
            at(&calls, &format!("--on-active=90 --unit=overseer-guard-{id} --collect")),
            at(&calls, "systemctl restart -- ssh.service"),
            at(&calls, &format!("systemctl stop -- overseer-guard-{id}.timer")),
        );
        assert!(check < arm && arm < restart && restart < cancel, "wrong order:\n{calls}");
        // the rescue timer starts the canonical unit, once, with nothing but `start`
        assert!(calls.contains("start -- ssh.service"), "{calls}");
        let log = c.log(&rec.id, 0).await.lines.join("\n");
        assert!(log.contains("ssh.service is now active (running)") && log.contains("the safety timer was cancelled"), "{log}");
        assert!(guard_files(&r).is_empty(), "the record goes with the timer: {:?}", guard_files(&r));
        // the same through its alias: the guard follows the canonical unit
        r.conf("ALIAS=sshd.service:ssh.service\n");
        let rec = run(&mut c, "sshd.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        assert!(r.calls().contains("systemctl restart -- ssh.service") && !r.calls().contains("restart -- sshd.service"), "{}", r.calls());
    }

    #[tokio::test]
    async fn tailscaled_is_guarded_too_but_has_no_configuration_check() {
        let r = rig("").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "tailscaled.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        let calls = r.calls();
        assert!(!calls.contains("sshd -t"), "{calls}");
        assert!(at(&calls, "--unit=overseer-guard-") < at(&calls, "systemctl restart -- tailscaled.service"), "{calls}");
        assert!(calls.contains("overseer-guard-") && calls.contains(".timer"), "{calls}");
    }

    #[tokio::test]
    async fn a_failed_preflight_stops_before_anything_is_armed_restarted_or_recorded() {
        let r = rig("SSHD_T=bad\n").await;
        let mut c = Client::connect(&r.socket).await;
        let msg = refused(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert!(
            msg.contains("configuration has errors") && msg.contains("Bad configuration option") && msg.contains("Nothing was changed"),
            "{msg}"
        );
        let calls = r.calls();
        assert!(calls.contains("sshd -t"), "{calls}");
        assert!(!calls.contains("overseer-guard") && !calls.contains("systemctl restart"), "{calls}");
        assert!(guard_files(&r).is_empty());
        let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
        assert!(jobs.is_empty(), "{jobs:?}");
        // a missing sshd is a failed check as well, not a skipped one
        r.conf("");
        std::fs::remove_file(r.dir.path().join("fake-sshd.sh")).unwrap();
        let msg = refused(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert!(msg.contains("sshd -t could not run"), "{msg}");
        assert!(!r.calls().contains("systemctl restart"));
    }

    #[tokio::test]
    async fn a_timer_that_cannot_be_armed_means_no_restart_and_no_job() {
        let r = rig("SYSTEMD_RUN_FAIL=1\n").await;
        let mut c = Client::connect(&r.socket).await;
        let msg = refused(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert_eq!(msg, refusal_for(ReasonCode::GuardFailed, &Params::new().with("unit", "ssh.service"), false));
        assert!(!r.calls().contains("systemctl restart"), "{}", r.calls());
        assert!(guard_files(&r).is_empty(), "an unarmed guard leaves no record");
        let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
        assert!(jobs.is_empty(), "{jobs:?}");
    }

    #[tokio::test]
    async fn a_restart_that_fails_leaves_the_timer_armed_and_a_second_restart_waits_for_it() {
        let r = rig("FAIL_VERB=restart:ssh.service\n").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Failed, "{rec:?}");
        let calls = r.calls();
        assert!(calls.contains("--unit=overseer-guard-") && !calls.contains("systemctl stop -- overseer-guard-"), "{calls}");
        assert_eq!(guard_files(&r), vec![format!("{}.json", rec.id)]);
        let log = c.log(&rec.id, 0).await.lines.join("\n");
        assert!(log.contains("the safety timer stays armed"), "{log}");
        // while that timer could still fire, another guarded restart of the same unit is refused (Busy), not queued behind it
        let (code, msg) = c.err(Operation::ServiceControl { unit: unit("ssh.service"), action: ServiceAction::Restart }).await;
        assert_eq!(code, ErrorCode::Busy, "{msg}");
        assert!(msg.contains("already under way"), "{msg}");
    }

    #[tokio::test]
    async fn a_restart_that_does_not_bring_the_unit_back_is_a_failed_job_with_the_timer_still_armed() {
        let r = rig("BREAK_AFTER=ssh.service\n").await;
        let mut c = Client::connect(&r.socket).await;
        let rec = run(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Failed, "{rec:?}");
        assert!(rec.note.as_deref().unwrap_or("").contains("did not reach the wanted state"), "{rec:?}");
        assert!(!r.calls().contains("systemctl stop -- overseer-guard-"), "{}", r.calls());
        assert_eq!(guard_files(&r).len(), 1);
    }

    #[tokio::test]
    async fn an_interrupted_guarded_restart_is_finished_at_the_next_start() {
        let r = rig("").await;
        let write = |id: &str, unit: &str, armed_at: u64| {
            let dir = r.dir.path().join("state").join("guards");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(format!("{id}.json")),
                format!(r#"{{"id":"{id}","unit":"{unit}","armed_at":{armed_at},"rescue_secs":90}}"#),
            )
            .unwrap();
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        // the unit is down: it is started once, the timer is cancelled, the record removed
        put(&r, "fakestate/ssh.service/active", "inactive");
        write("j1-001", "ssh.service", now);
        // the unit is up: nothing is started
        write("j1-002", "tailscaled.service", now);
        // an old record whose timer is long gone: tidied, nothing started
        write("j1-003", "cups.service", now - 100_000);
        put(&r, "fakestate/cups.service/active", "inactive");
        // not ours: a name that is not a job id, a unit that is not controllable, a file that is not a record
        write("evil", "ssh.service", now);
        write("j1-004", "../../etc/passwd", now);
        put(&r, "state/guards/j1-005.json", "not json");
        r.exec.resume_service_guards().await;
        let calls = r.calls();
        assert!(calls.contains("systemctl start -- ssh.service"), "{calls}");
        assert!(
            !calls.contains("start -- tailscaled.service") && !calls.contains("start -- cups.service") && !calls.contains("passwd"),
            "{calls}"
        );
        for id in ["j1-001", "j1-002", "j1-003"] {
            assert!(calls.contains(&format!("systemctl stop -- overseer-guard-{id}.timer")), "{id}: {calls}");
        }
        assert!(!calls.contains("overseer-guard-evil"), "{calls}");
        let left = guard_files(&r);
        assert!(!left.iter().any(|f| f.starts_with("j1-00") && f != "j1-005.json" && f != "j1-004.json"), "{left:?}");
        // running it again is harmless
        let before = r.calls();
        r.exec.resume_service_guards().await;
        assert_eq!(r.calls().matches("systemctl start").count(), before.matches("systemctl start").count());
    }

    #[tokio::test]
    async fn the_other_guarded_actions_run_without_a_timer_and_the_rest_stay_refused() {
        let r = rig("").await;
        let mut c = Client::connect(&r.socket).await;
        for a in [ServiceAction::Start, ServiceAction::Reload, ServiceAction::ResetFailed] {
            assert_eq!(run(&mut c, "ssh.service", a).await.state, JobState::Ok, "{a:?}");
        }
        assert!(!r.calls().contains("overseer-guard") && !r.calls().contains("sshd -t"), "{}", r.calls());
        for a in [ServiceAction::Stop, ServiceAction::Disable, ServiceAction::DisableNow, ServiceAction::Enable, ServiceAction::EnableNow] {
            refused(&mut c, "ssh.service", a).await;
        }
        // an override on a lifeline is refused too
        let (code, msg) = c
            .err(Operation::SetOverride {
                unit: unit("ssh.service"),
                settings: vec![UnitSetting::new(SettingSection::Service, "RestartSec", "5").unwrap()],
            })
            .await;
        assert_eq!(code, ErrorCode::Refused, "{msg}");
        assert!(!r.calls().contains("systemctl stop") && !r.calls().contains("systemctl disable"), "{}", r.calls());
    }

    #[tokio::test]
    async fn a_guarded_restart_still_takes_the_run_lock_and_checks_the_collateral() {
        let r = rig("").await;
        let mut c = Client::connect(&r.socket).await;
        let held = overseer_engine::lock::acquire(&r.dir.path().join("run.lock")).expect("the test takes the run lock");
        let (code, _) = c.err(Operation::ServiceControl { unit: unit("ssh.service"), action: ServiceAction::Restart }).await;
        assert_eq!(code, ErrorCode::Busy);
        assert!(!r.calls().contains("overseer-guard"), "refused before the timer is armed: {}", r.calls());
        drop(held);
        // another lifeline that goes down with it is started again, and the job says so
        r.conf("STOPS=ssh.service:tailscaled.service\n");
        let rec = run(&mut c, "ssh.service", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Failed, "{rec:?}");
        assert!(r.calls().contains("systemctl start -- tailscaled.service"), "{}", r.calls());
    }

    #[tokio::test]
    async fn the_owner_s_rules_protect_more_and_only_more() {
        let r = rig("").await;
        let mut c = Client::connect(&r.socket).await;
        let mut policy = empty_policy();
        policy.services.protect = vec![
            ProtectRule { pattern: "cups.service".into(), level: ProtectionLevel::Blocked, why: "the print server is not mine".into() },
            ProtectRule { pattern: "apt-daily.timer".into(), level: ProtectionLevel::Guarded, why: String::new() },
            ProtectRule { pattern: "office-*".into(), level: ProtectionLevel::Warn, why: "shared with the office".into() },
        ];
        save_policy(&mut c, policy).await;
        // blocked: refused for everything, with the owner's words, before a job exists
        let m = refused(&mut c, "cups.service", ServiceAction::Restart).await;
        assert_eq!(m, sentence(ReasonCode::Owner, "cups.service", Some("the print server is not mine")));
        assert!(m.contains("This host's rule: the print server is not mine"), "{m}");
        refused(&mut c, "cups.service", ServiceAction::Start).await;
        let info = unit_info(&mut c, "cups.service").await;
        assert!(info.actions.iter().all(|a| !a.allowed) && !info.editable, "{info:?}");
        // guarded: restart with care, everything else refused; a timer is armed and the unit is not sshd, so no `sshd -t`
        refused(&mut c, "apt-daily.timer", ServiceAction::Stop).await;
        let rec = run(&mut c, "apt-daily.timer", ServiceAction::Restart).await;
        assert_eq!(rec.state, JobState::Ok, "{rec:?}");
        assert!(r.calls().contains("--unit=overseer-guard-") && !r.calls().contains("sshd -t"), "{}", r.calls());
        // warn: allowed, in the critical class (the owner called it careful)
        let info = unit_info(&mut c, "office-share.service").await;
        let restart = info.actions.iter().find(|a| a.action == ActionKey::Restart).unwrap();
        assert!(restart.allowed && restart.reason == Some(ReasonCode::Owner), "{restart:?}");
        assert_eq!((restart.class, restart.confirm), (Class::Critical, Confirm::Explicit));
        assert_eq!(info.actions.iter().find(|a| a.action == ActionKey::Start).unwrap().class, Class::Restart);
        // a rule cannot lower a built-in: asking to warn about ssh leaves it guarded
        let mut policy = empty_policy();
        policy.services.protect = vec![ProtectRule { pattern: "ssh*".into(), level: ProtectionLevel::Warn, why: String::new() }];
        save_policy(&mut c, policy).await;
        refused(&mut c, "ssh.service", ServiceAction::Stop).await;
    }

    #[tokio::test]
    async fn a_policy_with_bad_owner_rules_is_refused_when_saved_and_a_damaged_file_fails_closed() {
        let r = rig("").await;
        let mut c = Client::connect(&r.socket).await;
        let bad = |pattern: &str, why: &str| {
            let mut p = empty_policy();
            p.services.protect = vec![ProtectRule { pattern: pattern.into(), level: ProtectionLevel::Blocked, why: why.into() }];
            p
        };
        for (pattern, why) in
            [("*", ""), ("a b.service", ""), ("../x.service", ""), ("x.mount", ""), ("cups", ""), ("cups.service", "line\nbreak")]
        {
            let (revision, _) = read_policy(&mut c).await;
            let (code, _) = c.err(Operation::SetPolicy { expect_revision: revision, policy: bad(pattern, why) }).await;
            assert_eq!(code, ErrorCode::Invalid, "{pattern:?} {why:?}");
        }
        // a saved policy that was damaged afterwards: a restart stops with the reason instead of guessing there are no rules
        put(&r, "state/policy.json", "{ not json");
        let (code, msg) = c.err(Operation::ServiceControl { unit: unit("cups.service"), action: ServiceAction::Restart }).await;
        assert_eq!(code, ErrorCode::Unavailable, "{msg}");
        assert!(msg.contains("saved policy"), "{msg}");
        // reading still works, and says nothing is protected beyond the built-ins
        assert_eq!(run(&mut c, "cups.service", ServiceAction::Start).await.state, JobState::Ok);
    }

    #[tokio::test]
    async fn the_class_of_each_action_is_in_the_unit_read_back() {
        let r = rig("POLICY='require-service smbd.service'\n").await;
        let mut c = Client::connect(&r.socket).await;
        let class_of = |i: &UnitInfo, k: ActionKey| i.actions.iter().find(|a| a.action == k).map(|a| (a.class, a.confirm)).unwrap();
        let cups = unit_info(&mut c, "cups.service").await;
        assert_eq!(class_of(&cups, ActionKey::Restart), (Class::Restart, Confirm::None));
        assert_eq!(class_of(&cups, ActionKey::Stop), (Class::Service, Confirm::None));
        assert_eq!(class_of(&cups, ActionKey::DisableNow), (Class::Service, Confirm::None));
        let docker = unit_info(&mut c, "docker.service").await;
        assert_eq!(class_of(&docker, ActionKey::Restart), (Class::Critical, Confirm::Explicit));
        assert_eq!(class_of(&docker, ActionKey::Start), (Class::Restart, Confirm::None));
        // a unit the update rules require: every action on it is critical, and the unit says why
        let smbd = unit_info(&mut c, "smbd.service").await;
        assert_eq!(class_of(&smbd, ActionKey::Start), (Class::Critical, Confirm::Explicit));
        assert_eq!(class_of(&smbd, ActionKey::Stop), (Class::Critical, Confirm::Explicit));
        assert_eq!(smbd.policy_notes.len(), 1);
    }
}

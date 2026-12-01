//! Drives the real executor over its real unix socket against a fake engine, fake apt-get and fake
//! systemctl. Nothing here touches the machine.

use overseer_exec::{Config, Executor, bind, serve, store::JobStore};
use overseer_proto::*;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

const ENGINE: &str = include_str!("fixtures/fake-engine.sh");
const APT: &str = include_str!("fixtures/fake-apt.sh");
const SYSTEMCTL: &str = include_str!("fixtures/fake-systemctl.sh");
const DPKG: &str = include_str!("fixtures/fake-dpkg.sh");
const PS: &str = include_str!("fixtures/fake-ps.sh");
const WHO: &str = include_str!("fixtures/fake-who.sh");
const VIRSH: &str = include_str!("fixtures/fake-virsh.sh");
const DOCKER: &str = include_str!("fixtures/fake-docker.sh");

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
    let dir = tempfile::tempdir().unwrap();
    let engine = script(dir.path(), "fake-engine.sh", ENGINE);
    let apt_get = script(dir.path(), "fake-apt.sh", APT);
    let systemctl = script(dir.path(), "fake-systemctl.sh", SYSTEMCTL);
    let dpkg = script(dir.path(), "fake-dpkg.sh", DPKG);
    std::fs::write(dir.path().join("fake.conf"), conf).unwrap();
    let cfg = Config {
        socket: dir.path().join("run").join("exec.sock"),
        state_dir: dir.path().join("state"),
        engine,
        apt_get,
        systemctl,
        dpkg,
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
        allowed_uids: uids.unwrap_or_else(|| vec![nix::unistd::getuid().as_raw()]),
        socket_gid: None,
        grace,
        probe_timeout: Duration::from_secs(20),
    };
    let listener = bind(&cfg).unwrap();
    let socket = cfg.socket.clone();
    let exec = Executor::new(cfg).unwrap();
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
        let id = self.next;
        self.next += 1;
        let line = serde_json::to_string(&ExecRequest { v: 1, id, on_behalf_of: "tester".into(), request: op }).unwrap();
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
async fn status_reports_the_engine_and_an_idle_queue() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert_eq!(status.engine.as_deref(), Some("update-clean 3.0.0a1-fake"));
    assert!(!status.held && status.running.is_none());
    assert_eq!(status.protocol, PROTOCOL_VERSION);
}

#[tokio::test]
async fn plan_and_verdict_pass_the_engines_documents_through() {
    let r = rig("ACTION=reboot\n").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Plan { doc, exit } = c.ok(Operation::Plan {}).await else { panic!() };
    assert_eq!(exit, 10);
    assert_eq!(doc["apt"]["upgrade"][0]["package"], "libtiff6");
    let Reply::Verdict { verdict_id: id, doc } = c.ok(Operation::Verdict {}).await else { panic!() };
    assert_eq!(doc["restart"]["action"], "reboot");
    assert_eq!(id, overseer_proto::verdict_id(&doc));
}

#[tokio::test]
async fn apply_all_runs_logs_and_finishes() {
    let r = rig("STEPS=3\nDELAY=0.02\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.state, JobState::Ok);
    assert_eq!(rec.exit, Some(0));
    assert_eq!(rec.requested_by, "tester");
    let first = c.log(&id, 0).await;
    assert!(first.done);
    assert!(first.lines.iter().any(|l| l == "stage 1") && first.lines.iter().any(|l| l == "[exit 0]"), "{:?}", first.lines);
    assert!(first.lines[0].starts_with("$ update-clean --yes"));
    // incremental reads continue where the last one stopped
    let tail = c.log(&id, first.next - 2).await;
    assert_eq!(tail.lines.len(), 2);
    assert!(c.log(&id, first.next).await.lines.is_empty());
    assert!(r.calls().contains("apply all"));
}

#[tokio::test]
async fn an_engine_exit_of_12_after_apply_still_counts_as_success_but_other_codes_fail() {
    let r = rig("STEPS=1\nDELAY=0.01\nAPPLY_EXIT=12\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    r.conf("STEPS=1\nDELAY=0.01\nAPPLY_EXIT=3\n");
    let id = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
    let rec = c.finished(&id).await;
    assert_eq!((rec.state, rec.exit), (JobState::Failed, Some(3)));
}

#[tokio::test]
async fn only_one_job_runs_at_a_time() {
    let r = rig("STEPS=100\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
    let (code, _) = c.err(Operation::Apply { scope: ApplyScope::All {} }).await;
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
    let (code, _) = c.err(Operation::Apply { scope: ApplyScope::All {} }).await;
    assert_eq!(code, ErrorCode::Held);
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert!(status.held);
    c.ok(Operation::Resume {}).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
}

#[tokio::test]
async fn interrupt_sends_sigint_and_the_job_ends_interrupted() {
    let r = rig("STEPS=200\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    c.ok(Operation::Interrupt {}).await;
    let rec = c.finished(&id).await;
    assert_eq!(rec.state, JobState::Interrupted);
    assert_eq!(rec.exit, Some(130));
    let log = c.log(&id, 0).await.lines.join("\n");
    assert!(log.contains("got SIGINT") && log.contains("interrupt requested"), "{log}");
    // the slot is free again
    let id2 = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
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
    let id = c.job(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] } }).await;
    assert_eq!(c.finished(&id).await.state, JobState::Ok);
    let calls = r.calls();
    assert!(calls.contains("install --only-upgrade --no-install-recommends libtiff6"), "{calls}");
    assert!(!calls.contains("python3-jwt"), "{calls}");
}

#[tokio::test]
async fn a_package_that_is_not_in_the_plan_is_refused_and_leaves_no_job_behind() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) = c.err(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6"), pkg("openssh-server")] } }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("openssh-server") && !msg.contains("libtiff6,"), "{msg}");
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: None }).await else { panic!() };
    assert!(jobs.is_empty(), "a refused request must not leave a job record");
    assert!(!r.calls().contains("apt "), "apt must not run on a refusal");
    // and the slot is free
    let id = c.job(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] } }).await;
    c.finished(&id).await;
}

#[tokio::test]
async fn a_plan_with_policy_violations_blocks_individual_updates() {
    let r = rig("VIOLATIONS=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let (code, msg) = c.err(Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] } }).await;
    assert_eq!(code, ErrorCode::Refused);
    assert!(msg.contains("violation"), "{msg}");
}

#[tokio::test]
async fn a_simulation_that_removes_or_reaches_outside_the_plan_is_refused() {
    let r = rig("SIM_REMOVE=1\n").await;
    let mut c = Client::connect(&r.socket).await;
    let op = || Operation::Apply { scope: ApplyScope::Packages { names: vec![pkg("libtiff6")] } };
    let (code, msg) = c.err(op()).await;
    assert!((code, msg.contains("remove")) == (ErrorCode::Refused, true), "{msg}");
    r.conf("SIM_EXTRA=1\n");
    let (code, msg) = c.err(op()).await;
    assert!((code, msg.contains("extradep")) == (ErrorCode::Refused, true), "{msg}");
    assert!(!r.calls().contains("apt "));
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
    assert!(!r.calls().contains("--restart reboot"), "nothing may reboot on a refusal");
    // the matching, safe verdict goes through
    r.conf("ACTION=reboot\n");
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    assert_eq!(c.finished(&job).await.state, JobState::Ok);
    assert!(r.calls().contains("engine --restart reboot --yes"));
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
    // empty list = the engine restarts everything restartable
    let id = c.job(Operation::RestartServices { units: vec![] }).await;
    c.finished(&id).await;
    assert!(r.calls().contains("engine --restart services --yes"));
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
    for unit in [
        "sshd.service",
        "ssh.service",
        "tailscaled.service",
        "fan-controller.service",
        "overseerd.service",
        "systemd-logind.service",
        "libvirt-guests.service",
    ] {
        for action in [ServiceAction::Stop, ServiceAction::Restart, ServiceAction::Disable] {
            let (code, msg) = c.err(Operation::ServiceControl { unit: ControllableUnit::new(unit).unwrap(), action }).await;
            assert_eq!(code, ErrorCode::Refused, "{unit}");
            assert!(msg.contains("cannot be controlled from here"), "{msg}");
        }
    }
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
    let running = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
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
    assert!(!r.dir.path().join("units").exists());
}

#[tokio::test]
async fn an_override_waits_for_a_running_job_and_a_symlinked_directory_is_refused() {
    let r = rig("STEPS=100\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let running = c.job(Operation::Apply { scope: ApplyScope::All {} }).await;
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
    assert!(position(&calls, "docker stop") < position(&calls, "engine --restart reboot --yes"), "{calls}");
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
    assert!(!r.calls().contains("engine --restart reboot"), "the reboot must not happen after a failed task: {}", r.calls());
    assert!(c.log(&job, 0).await.lines.join("\n").contains("nothing was forced"));
    assert!(!r.calls().contains("virsh destroy"));
    // the same task set to continue lets the reboot go ahead
    p.before_reboot[0].on_failure = OnFailure::Continue;
    save_policy(&mut c, p).await;
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    assert!(rec.note.unwrap_or_default().contains("allowed to continue"));
    assert!(r.calls().contains("engine --restart reboot --yes"));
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
    assert!(!r.calls().contains("engine --restart reboot"));
    // the build ends while it waits
    put(&r, "ps_comm.txt", "cargo\n");
    let dir = r.dir.path().to_path_buf();
    let ender = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let _ = std::fs::remove_file(dir.join("ps_comm.txt"));
    });
    let job = c.job(Operation::Reboot { verdict_id: id }).await;
    let rec = c.finished(&job).await;
    ender.await.unwrap();
    assert_eq!(rec.state, JobState::Ok, "{rec:?}");
    let log = c.log(&job, 0).await.lines.join("\n");
    assert!(log.contains("[waiting:") && log.contains("idle:"), "{log}");
    assert!(r.calls().contains("engine --restart reboot --yes"));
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
    assert!(position(&r.calls(), "hook-ran") < position(&r.calls(), "engine --restart reboot"));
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
    let r = rig("ACTION=reboot\nRESTART_EXIT=1\n").await;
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
    assert!(r.calls().contains("engine --restart reboot --yes"));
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
    assert!(!calls.contains("--restart reboot"), "a shutdown never goes through the reboot engine: {calls}");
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

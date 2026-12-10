//! `ScheduleDryRun` against the real executor over its real unix socket (fake tools, a missing zoneinfo directory so the
//! bundled tz data answers). Nothing here touches the machine.

#![allow(dead_code)]

use overseer_exec::{Config, Executor, bind, serve};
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
        sshd: dir.path().join("no-sshd"),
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
        settings_limits: overseer_exec::SettingsLimits::production(),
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

async fn save_policy(c: &mut Client, policy: Policy) {
    let Reply::Policy { revision, .. } = c.ok(Operation::GetPolicy {}).await else { panic!() };
    c.ok(Operation::SetPolicy { expect_revision: revision, policy }).await;
}

fn empty_policy() -> Policy {
    Policy {
        busy: BusyRules { watch: vec!["cargo".into()], cpu_percent: 200, vms: true, sessions: true, on_busy: OnBusy::Warn },
        before_reboot: vec![],
        after_reboot: vec![],
        services: Default::default(),
    }
}

const VECTORS: &str = include_str!("../../overseer-schedule/tests/golden/schedule_vectors.json");

fn candidate(v: serde_json::Value) -> overseer_proto::schedule::ScheduleTarget {
    serde_json::from_value(serde_json::json!({ "kind": "candidate", "schedule": v })).unwrap()
}

fn chicago() -> serde_json::Value {
    serde_json::json!({
        "id": "nightly-updates", "title": "Nightly updates",
        "when": { "tz": "America/Chicago", "rule": { "kind": "daily", "at": ["02:30"] } },
        "steps": [ { "kind": "plan" } ]
    })
}

async fn preview(c: &mut Client, v: serde_json::Value, count: u8, from: Option<i64>) -> overseer_proto::schedule::SchedulePreview {
    match c.ok(Operation::ScheduleDryRun { target: candidate(v), count, from }).await {
        Reply::SchedulePreview { preview } => *preview,
        other => panic!("expected a preview, got {other:?}"),
    }
}

/// Every file under the state directory with its bytes.
fn snapshot(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn walk(p: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut entries: Vec<_> = std::fs::read_dir(p).unwrap().map(|e| e.unwrap().path()).collect();
        entries.sort();
        for e in entries {
            if e.is_dir() {
                walk(&e, out);
            } else {
                out.push((e.clone(), std::fs::read(&e).unwrap_or_default()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

#[tokio::test]
async fn status_advertises_the_schedule_preview() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    // The list grows with each feature (services/1 and services/2 since the service manager); the preview stays in it.
    assert_eq!(status.features, overseer_proto::FEATURES.iter().map(|f| f.to_string()).collect::<Vec<_>>());
    assert!(status.features.contains(&"schedule-preview/1".to_string()));
}

#[tokio::test]
async fn dry_run_answers_with_the_servers_zone_data() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let p = preview(&mut c, chicago(), 2, Some(1_772_886_000)).await; // 2026-03-07T12:00:00Z
    assert!(p.valid, "{:?}", p.findings);
    assert_eq!(p.computed_by, overseer_proto::schedule::Computed::Host);
    let zone = p.zone.as_ref().unwrap();
    assert_eq!(zone.name, "America/Chicago");
    assert_eq!(zone.host_zone.as_deref(), Some("America/Chicago"), "the server's own zone, from its configuration");
    assert_eq!(
        zone.source,
        overseer_proto::schedule::ZoneSourceKind::Bundled,
        "no zoneinfo directory in the rig, so the bundled data answers"
    );
    let runs: Vec<i64> =
        p.items.iter().filter_map(|i| if let overseer_proto::schedule::PreviewItem::Run(r) = i { Some(r.due) } else { None }).collect();
    assert_eq!(runs, [1_772_956_800, 1_773_041_400], "the spring gap, as in the reference table");
    assert!(p.sentence.as_deref().unwrap().starts_with("Every day at 02:30, America/Chicago."));
}

#[tokio::test]
async fn dry_run_changes_nothing() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    // Make the state directory non-trivial first: a saved policy and a held queue.
    c.ok(Operation::Hold {}).await;
    let before = snapshot(&r.dir.path().join("state"));
    assert!(!before.is_empty());
    for _ in 0..3 {
        let p = preview(&mut c, chicago(), 5, None).await;
        assert!(p.valid);
        // Even a document that is wrong in many ways changes nothing.
        let mut bad = chicago();
        bad["id"] = serde_json::json!("BAD ID");
        bad["steps"] = serde_json::json!([{"kind":"task","id":"ghost"}]);
        assert!(!preview(&mut c, bad, 5, None).await.valid);
    }
    assert_eq!(snapshot(&r.dir.path().join("state")), before, "the state directory is byte-identical");
    let Reply::Jobs { jobs } = c.ok(Operation::ListJobs { limit: Some(50) }).await else { panic!() };
    assert!(jobs.is_empty(), "no job was created");
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert!(status.held && status.running.is_none(), "the hold is untouched");
    assert!(r.calls().is_empty(), "no tool was run: {}", r.calls());
}

#[tokio::test]
async fn dry_run_works_while_a_job_runs_and_while_held() {
    let r = rig("STEPS=200\nDELAY=0.2\n").await;
    let mut c = Client::connect(&r.socket).await;
    let id = c.job(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert!(status.running.is_some(), "the job is running");
    let p = preview(&mut c, chicago(), 3, None).await;
    assert!(p.valid && p.runs == 3);
    c.ok(Operation::Hold {}).await;
    assert!(preview(&mut c, chicago(), 3, None).await.valid, "a hold does not stop a read");
    // The job was not disturbed by any of it.
    let Reply::Status { status } = c.ok(Operation::Status {}).await else { panic!() };
    assert_eq!(status.running.as_ref().map(|j| &j.id), Some(&id));
    c.ok(Operation::Interrupt {}).await;
    c.finished(&id).await;
}

#[tokio::test]
async fn dry_run_reports_task_findings() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let mut p = empty_policy();
    let mut off = task("vms-off", TaskKind::StartVms { names: vec!["builder-vm".into()] });
    off.enabled = false;
    p.before_reboot = vec![task("wait", TaskKind::WaitIdle { max_minutes: 5 })];
    p.after_reboot = vec![task("start-vms", TaskKind::StartVms { names: vec!["builder-vm".into()] }), off];
    save_policy(&mut c, p).await;
    let with = |id: &str| {
        let mut d = chicago();
        d["steps"] = serde_json::json!([{"kind":"task","id":id}]);
        d
    };
    let ok = preview(&mut c, with("start-vms"), 1, None).await;
    assert!(ok.valid, "{:?}", ok.findings);
    let missing = preview(&mut c, with("ghost"), 1, None).await;
    let f = missing.findings.iter().find(|f| f.code == overseer_proto::schedule::FindingCode::TaskMissing).unwrap();
    assert_eq!((f.path.as_str(), f.message.as_str()), ("/steps/0/id", "this server has no task ghost"));
    assert!(!missing.valid && missing.items.is_empty() && missing.sentence.is_none());
    let disabled = preview(&mut c, with("vms-off"), 1, None).await;
    assert_eq!(
        disabled.findings.iter().find(|f| f.code == overseer_proto::schedule::FindingCode::TaskDisabled).unwrap().message,
        "the task vms-off is switched off"
    );
    let kind = preview(&mut c, with("wait"), 1, None).await;
    assert_eq!(
        kind.findings.iter().find(|f| f.code == overseer_proto::schedule::FindingCode::TaskKind).unwrap().message,
        "only hook, start-VMs and start-containers tasks can be scheduled (task wait is \"wait for idle\")"
    );
}

#[tokio::test]
async fn dry_run_rejects_nothing_but_oversize() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let mut bad = chicago();
    bad["id"] = serde_json::json!("NOT A SLUG");
    bad["when"]["jitter_secs"] = serde_json::json!(999_999);
    let p = preview(&mut c, bad, 5, None).await;
    assert!(!p.valid && p.findings.len() >= 2, "an invalid draft is a reply, not an error frame");
    // The daemon-side limits are enforced by the same check the protocol crate runs on every request.
    let (code, _) = c.err(Operation::ScheduleDryRun { target: candidate(chicago()), count: 0, from: None }).await;
    assert_eq!(code, ErrorCode::Invalid);
    let mut huge = chicago();
    huge["id"] = serde_json::json!("x".repeat(500));
    let (code, msg) = c.err(Operation::ScheduleDryRun { target: candidate(huge), count: 5, from: None }).await;
    assert_eq!(code, ErrorCode::Invalid);
    assert!(msg.contains("too large"), "{msg}");
}

#[tokio::test]
async fn dry_run_budget_is_bounded() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let started = Instant::now();
    let mut hourly = serde_json::json!({
        "id": "hostile", "title": "Hostile",
        "when": { "tz": "UTC", "rule": { "kind": "interval", "every_minutes": 60, "anchor": "2000-01-01T00:30" }, "window": { "from": "03:00", "to": "03:30" } },
        "steps": [ { "kind": "plan" } ]
    });
    let p = preview(&mut c, hourly.clone(), 20, None).await;
    assert!(p.search.examined <= 50_000 && p.runs == 0);
    hourly["when"]["rule"] = serde_json::json!({"kind":"daily","at":["01:00","02:00","03:00","04:00"]});
    hourly["when"].as_object_mut().unwrap().remove("window");
    let blackouts: Vec<_> = (0..50)
        .map(|i| {
            let from = overseer_proto::schedule::Date::new(2027, 1, 1).unwrap().add_days(i * 70).unwrap();
            serde_json::json!({"from": from.to_string(), "to": from.add_days(65).unwrap().to_string()})
        })
        .collect();
    hourly["when"]["blackouts"] = serde_json::Value::Array(blackouts);
    let p = preview(&mut c, hourly, 20, None).await;
    assert!(p.search.examined <= 50_000 && p.search.days <= 3660);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
}

#[tokio::test]
async fn the_golden_vectors_through_the_executor_equal_the_crates_results() {
    let r = rig("").await;
    let mut c = Client::connect(&r.socket).await;
    let vectors = overseer_schedule::golden::load(VECTORS);
    let mut checked = 0;
    for v in vectors.iter().filter(|v| !v.needs_now) {
        let p = match c
            .ok(Operation::ScheduleDryRun {
                target: overseer_proto::schedule::ScheduleTarget::Candidate { schedule: Box::new(v.schedule.clone()) },
                count: v.count,
                from: Some(v.from_epoch()),
            })
            .await
        {
            Reply::SchedulePreview { preview } => *preview,
            other => panic!("{other:?}"),
        };
        v.check(&p).unwrap_or_else(|e| panic!("{e}"));
        checked += 1;
    }
    assert!(checked >= 20, "{checked}");
}

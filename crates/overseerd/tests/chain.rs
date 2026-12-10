//! The whole chain over real sockets: client -> overseerd -> overseer-exec -> fake engine.

use overseer_exec::{Config as ExecConfig, Executor};
use overseer_proto::client::{CallError, Client};
use overseer_proto::*;
use overseerd::Config;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

const APT: &str = include_str!("../../overseer-exec/tests/fixtures/fake-apt.sh");
const SYSTEMCTL: &str = include_str!("../../overseer-exec/tests/fixtures/fake-systemctl.sh");
const DPKG: &str = include_str!("../../overseer-exec/tests/fixtures/fake-dpkg.sh");
const JOURNALCTL: &str = include_str!("../../overseer-exec/tests/fixtures/fake-journalctl.sh");
const APT_MARK: &str = include_str!("../../overseer-exec/tests/fixtures/fake-apt-mark.sh");
const PS: &str = include_str!("../../overseer-exec/tests/fixtures/fake-ps.sh");
const WHO: &str = include_str!("../../overseer-exec/tests/fixtures/fake-who.sh");
const VIRSH: &str = include_str!("../../overseer-exec/tests/fixtures/fake-virsh.sh");
const DOCKER: &str = include_str!("../../overseer-exec/tests/fixtures/fake-docker.sh");

type C = Client<BufReader<OwnedReadHalf>, OwnedWriteHalf>;

struct Rig {
    dir: tempfile::TempDir,
    socket: PathBuf,
    audit: PathBuf,
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

fn me() -> u32 {
    nix::unistd::getuid().as_raw()
}

struct Opts {
    exec_up: bool,
    exec_allows_me: bool,
    daemon_allows_me: bool,
    audit_dir_exists: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { exec_up: true, exec_allows_me: true, daemon_allows_me: true, audit_dir_exists: true }
    }
}

async fn rig(opts: Opts) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fake.conf"), "STEPS=2\nDELAY=0.02\nACTION=reboot\n").unwrap();
    let ecfg = ExecConfig {
        socket: dir.path().join("exec").join("exec.sock"),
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
        allowed_uids: if opts.exec_allows_me { vec![me()] } else { vec![me() + 1] },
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
    if opts.exec_up {
        let listener = overseer_exec::bind(&ecfg).unwrap();
        let fixture = overseer_engine::testing::FixtureHost::new(dir.path().join("fake.conf"));
        let native = overseer_engine::Engine::with_executor(std::sync::Arc::new(fixture), overseer_engine::policy::SYSTEM_POLICY)
            .with_run_paths(dir.path().join("run.lock"), Some(dir.path().join("run-logs")));
        let exec = Executor::with_engine(ecfg, native).unwrap();
        tokio::spawn(overseer_exec::serve(exec, listener));
    }
    let audit = if opts.audit_dir_exists { dir.path().join("audit.jsonl") } else { dir.path().join("missing").join("audit.jsonl") };
    let cfg = Config {
        socket: dir.path().join("d").join("overseerd.sock"),
        exec_socket,
        audit_log: audit.clone(),
        client_groups: vec![],
        extra_uids: if opts.daemon_allows_me { vec![me()] } else { vec![] },
        access_file: None,
        access_owner: 0,
        max_connections: 8,
        exec_timeout: Duration::from_secs(30),
    };
    let socket = cfg.socket.clone();
    let listener = overseerd::bind(&cfg).unwrap();
    tokio::spawn(overseerd::serve(cfg, listener));
    Rig { dir, socket, audit }
}

async fn client(socket: &Path) -> C {
    let (r, w) = UnixStream::connect(socket).await.unwrap().into_split();
    Client::new(BufReader::new(r), w)
}

async fn finished(c: &mut C, id: &JobId) -> JobRecord {
    let start = Instant::now();
    loop {
        let Reply::Jobs { jobs } = c.call(Operation::ListJobs { limit: Some(50) }).await.unwrap() else { panic!() };
        if let Some(j) = jobs.into_iter().find(|j| &j.id == id)
            && j.state != JobState::Running
        {
            return j;
        }
        assert!(start.elapsed() < Duration::from_secs(25));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn audit_lines(r: &Rig) -> Vec<serde_json::Value> {
    std::fs::read_to_string(&r.audit).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[tokio::test]
async fn an_update_runs_end_to_end_under_the_callers_real_identity() {
    let r = rig(Opts::default()).await;
    let mut c = client(&r.socket).await;
    let Reply::Status { status } = c.call(Operation::Status {}).await.unwrap() else { panic!() };
    assert!(!status.daemon_version.is_empty() && !status.held);
    let Reply::Accepted { job_id } = c.call(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await.unwrap()
    else {
        panic!()
    };
    let rec = finished(&mut c, &job_id).await;
    assert_eq!(rec.state, JobState::Ok);
    let expected = nix::unistd::User::from_uid(nix::unistd::getuid()).unwrap().unwrap().name;
    assert_eq!(rec.requested_by, expected, "the executor must see the authenticated user, not a client claim");
}

#[tokio::test]
async fn every_state_changing_request_is_audited_before_and_after_and_reads_are_not() {
    let r = rig(Opts::default()).await;
    let mut c = client(&r.socket).await;
    c.call(Operation::Status {}).await.unwrap();
    c.call(Operation::Plan { options: Default::default() }).await.unwrap();
    assert!(audit_lines(&r).is_empty(), "read-only operations are not audited");
    let Reply::Accepted { job_id } = c.call(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await.unwrap()
    else {
        panic!()
    };
    finished(&mut c, &job_id).await;
    let _ = c
        .call(Operation::Apply {
            scope: ApplyScope::Packages { names: vec![PackageName::new("openssh-server").unwrap()] },
            options: Default::default(),
        })
        .await;
    let lines = audit_lines(&r);
    let outcomes: Vec<(&str, &str)> = lines.iter().map(|l| (l["op"].as_str().unwrap(), l["outcome"].as_str().unwrap())).collect();
    assert_eq!(
        outcomes,
        vec![
            ("apply all", "attempt"),
            ("apply all", "ok"),
            ("apply packages [openssh-server]", "attempt"),
            ("apply packages [openssh-server]", "refused")
        ]
    );
    assert!(lines.iter().all(|l| l["mutating"] == true && l["user"].is_string() && l["uid"] == me()));
}

#[tokio::test]
async fn reading_a_journal_is_audited_with_who_and_what_but_never_the_text_and_other_reads_are_not() {
    let r = rig(Opts::default()).await;
    let mut c = client(&r.socket).await;
    c.call(Operation::ListUnits { filter: Default::default() }).await.unwrap();
    c.call(Operation::ReadUnit { unit: overseer_proto::ControllableUnit::new("cups.service").unwrap() }).await.unwrap();
    assert!(audit_lines(&r).is_empty(), "list and unit reads are not audited");
    c.call(Operation::ReadJournal { unit: overseer_proto::ControllableUnit::new("cups.service").unwrap(), lines: 20, errors_only: true })
        .await
        .unwrap();
    let lines = audit_lines(&r);
    let ops: Vec<(&str, &str)> = lines.iter().map(|l| (l["op"].as_str().unwrap(), l["outcome"].as_str().unwrap())).collect();
    assert_eq!(
        ops,
        vec![("read journal cups.service (20 lines, errors only)", "attempt"), ("read journal cups.service (20 lines, errors only)", "ok")]
    );
    assert!(lines.iter().all(|l| l["mutating"] == false && l["user"].is_string()));
}

#[tokio::test]
async fn if_the_audit_log_cannot_be_written_nothing_that_changes_state_happens() {
    let r = rig(Opts { audit_dir_exists: false, ..Opts::default() }).await;
    let mut c = client(&r.socket).await;
    assert!(c.call(Operation::Status {}).await.is_ok(), "reads still work");
    match c.call(Operation::Apply { scope: ApplyScope::All {}, options: Default::default() }).await {
        Err(CallError::Remote { code: ErrorCode::Unavailable, message }) => assert!(message.contains("audit log"), "{message}"),
        other => panic!("{other:?}"),
    }
    let Reply::Jobs { jobs } = c.call(Operation::ListJobs { limit: None }).await.unwrap() else { panic!() };
    assert!(jobs.is_empty(), "no job may start without an audit record");
    assert!(!r.dir.path().join("calls.log").exists());
}

#[tokio::test]
async fn a_caller_who_is_not_authorized_is_dropped_without_an_answer() {
    let r = rig(Opts { daemon_allows_me: false, ..Opts::default() }).await;
    let mut c = client(&r.socket).await;
    assert!(matches!(c.call(Operation::Status {}).await, Err(CallError::Protocol(_) | CallError::Io(_))));
}

#[tokio::test]
async fn hostile_input_gets_invalid_and_oversize_frames_close_the_connection() {
    let r = rig(Opts::default()).await;
    let (rd, mut wr) = UnixStream::connect(&r.socket).await.unwrap().into_split();
    let mut rd = BufReader::new(rd);
    for line in ["garbage", r#"{"v":1,"id":2,"request":{"op":"run","command":"id"}}"#, r#"{"v":1,"id":3,"request":{"op":"plan","x":1}}"#] {
        wr.write_all(line.as_bytes()).await.unwrap();
        wr.write_all(b"\n").await.unwrap();
        let frame = decode_frame(&read_frame(&mut rd).await.unwrap().unwrap()).unwrap();
        assert!(matches!(frame, Frame::Error { code: ErrorCode::Invalid, .. }), "{line}: {frame:?}");
    }
    // still serving
    wr.write_all(br#"{"v":1,"id":4,"request":{"op":"status"}}"#).await.unwrap();
    wr.write_all(b"\n").await.unwrap();
    assert!(matches!(decode_frame(&read_frame(&mut rd).await.unwrap().unwrap()).unwrap(), Frame::Reply { id: 4, .. }));
    // an over-long line ends the connection (the daemon never buffers it)
    let huge = vec![b'x'; MAX_FRAME_BYTES + 100];
    let _ = wr.write_all(&huge).await;
    let _ = wr.write_all(b"\n").await;
    assert!(read_frame(&mut rd).await.map(|o| o.is_none()).unwrap_or(true));
}

#[tokio::test]
async fn when_the_executor_is_down_the_error_says_so() {
    let r = rig(Opts { exec_up: false, ..Opts::default() }).await;
    let mut c = client(&r.socket).await;
    match c.call(Operation::Status {}).await {
        Err(CallError::Remote { code: ErrorCode::Unavailable, message }) => assert!(message.contains("executor"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_executor_that_does_not_trust_overseerds_user_refuses_to_talk() {
    let r = rig(Opts { exec_allows_me: false, ..Opts::default() }).await;
    let mut c = client(&r.socket).await;
    match c.call(Operation::Status {}).await {
        Err(CallError::Remote { code: ErrorCode::Unavailable, message }) => assert!(message.contains("executor"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_reboot_goes_through_the_chain_only_with_the_current_verdict_id() {
    let r = rig(Opts::default()).await;
    let mut c = client(&r.socket).await;
    let Reply::Verdict { verdict_id, .. } = c.call(Operation::Verdict {}).await.unwrap() else { panic!() };
    assert!(matches!(
        c.call(Operation::Reboot { verdict_id: "0000000000000000".into() }).await,
        Err(CallError::Remote { code: ErrorCode::Stale, .. })
    ));
    let Reply::Accepted { job_id } = c.call(Operation::Reboot { verdict_id }).await.unwrap() else { panic!() };
    assert_eq!(finished(&mut c, &job_id).await.state, JobState::Ok);
}

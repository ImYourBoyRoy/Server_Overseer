//! The service manager's surfaces say the same thing (docs/SERVICES_MANAGER.md, sections 12.2 and 17): the CLI's help and the
//! MCP tools are both held to the capability table, and the same unit refused on every surface gets the same sentence.
//! Rows of a phase that is not built yet are skipped (`phase_built`); the table keeps them marked as planned.

use overseer::mcp::{Server, Transport, tools};
use overseer_exec::{Config as ExecConfig, Executor};
use overseer_proto::approvals::{Class, Store};
use overseer_proto::client::CallError;
use overseer_proto::services::{AgentAccess, CapKind, Capability, phase_built, service_capabilities};
use overseer_proto::{ControllableUnit, Operation, Reply, ServiceAction};
use overseerd::Config;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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
const SSHD: &str = include_str!("../../overseer-exec/tests/fixtures/fake-sshd.sh");
const ACCOUNT_TOOL: &str = include_str!("../../overseer-exec/tests/fixtures/fake-account-tool.sh");

fn built_rows() -> Vec<&'static Capability> {
    service_capabilities().iter().filter(|c| phase_built(c.phase)).collect()
}

// ---- the help text ------------------------------------------------------------------------------------------------------

fn overseer_help(args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_overseer")).args(args).arg("--help").output().unwrap();
    assert!(o.status.success(), "{args:?} --help: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// The first paragraph of a help text, on one line.
fn first_paragraph(help: &str) -> String {
    help.lines().take_while(|l| !l.trim().is_empty()).map(str::trim).collect::<Vec<_>>().join(" ")
}

/// The subcommand names listed under `Commands:`.
fn listed_commands(help: &str) -> BTreeSet<String> {
    help.lines()
        .skip_while(|l| !l.starts_with("Commands:"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_whitespace().next())
        .filter(|n| *n != "help")
        .map(String::from)
        .collect()
}

/// The subcommand a row's CLI words name: `service list` is `list`; `service enable --now` is the `enable` subcommand with a flag.
fn subcommand_of(cap: &Capability) -> Option<&'static str> {
    cap.cli?.strip_prefix("service ")?.split_whitespace().next()
}

#[test]
fn every_service_subcommand_is_a_row_and_every_built_row_is_a_subcommand() {
    let group = overseer_help(&["service"]);
    let listed = listed_commands(&group);
    let rows: BTreeSet<&str> = service_capabilities().iter().filter_map(subcommand_of).collect();
    for name in &listed {
        assert!(rows.contains(name.as_str()), "`overseer service {name}` is not a row of the capability table; rows: {rows:?}");
    }
    for cap in built_rows() {
        if let Some(name) = subcommand_of(cap).filter(|_| cap.cli.is_some_and(|c| !c.contains('|'))) {
            assert!(listed.contains(name), "{} is built, so `overseer service {name}` must exist; listed: {listed:?}", cap.id);
        }
    }
    assert!(!listed.contains("mask") && !listed.contains("unmask"), "no mask or unmask: {listed:?}");
}

#[test]
fn each_subcommands_first_help_line_is_the_rows_summary_and_every_flag_is_documented() {
    let group = first_paragraph(&overseer_help(&["service"]));
    assert!(!group.is_empty());
    for cap in built_rows() {
        let Some(cli) = cap.cli else { continue };
        if cli.contains('|') || cli.contains("--") {
            continue; // a row with a flag in its words (`enable --now`) is S2 and shares its subcommand with another row
        }
        let words: Vec<&str> = cli.split_whitespace().collect();
        let help = overseer_help(&words);
        assert_eq!(first_paragraph(&help), cap.summary, "{}: `overseer {cli} --help` must open with the table's summary", cap.id);
        for p in cap.params {
            if let Some(flag) = p.cli_flag {
                assert!(
                    help.contains(flag),
                    "{}: parameter {} has flag {flag}, which `overseer {cli} --help` does not show:\n{help}",
                    cap.id,
                    p.name
                );
            }
        }
    }
}

// ---- the MCP tools ------------------------------------------------------------------------------------------------------

fn tool_named(name: &str) -> Option<Value> {
    tools().into_iter().find(|t| t["name"] == name)
}

#[test]
fn every_built_row_with_an_mcp_name_is_a_generated_tool_that_matches_the_table() {
    let mut checked = 0;
    for cap in built_rows() {
        let Some(name) = cap.mcp else { continue };
        if cap.agents == AgentAccess::Never {
            assert!(tool_named(name).is_none(), "{name} is never an agent tool");
            continue;
        }
        let tool = tool_named(name).unwrap_or_else(|| panic!("{} is built but has no MCP tool {name}", cap.id));
        assert_eq!(tool["description"], cap.description, "{name}: the description is the row's");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["additionalProperties"], false, "{name}");
        let mut want: BTreeSet<String> = ["host".to_string()].into();
        let mut required: BTreeSet<String> = ["host".to_string()].into();
        for p in cap.params.iter().filter(|p| p.agent_visible) {
            want.insert(p.name.to_string());
            if p.required {
                required.insert(p.name.to_string());
            }
        }
        if cap.kind == CapKind::Change {
            want.insert("reason".into());
        }
        let got: BTreeSet<String> = schema["properties"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(got, want, "{name}: the schema's properties are host, the visible parameters and (for a change) reason");
        let got_required: BTreeSet<String> =
            schema["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
        assert_eq!(got_required, required, "{name}: required");
        checked += 1;
    }
    assert!(checked >= 7, "the S0 and S1 tools were all checked: {checked}");
}

#[test]
fn only_rows_an_agent_may_ask_for_have_request_tools_and_nothing_takes_a_confirmation() {
    let all = tools();
    let names: BTreeSet<String> = all.iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
    for cap in service_capabilities() {
        let Some(name) = cap.mcp else { continue };
        if name.starts_with("request_") {
            let built_ask = phase_built(cap.phase) && cap.agents == AgentAccess::Ask;
            if !built_ask {
                assert!(!names.contains(name), "{name}: {} is not an agent-askable built row, so no tool", cap.id);
            }
        }
    }
    // A tool named for the service manager is a row. The legacy `request_service_control` was replaced in S2 by one tool per action.
    let table: BTreeSet<&str> = service_capabilities().iter().filter_map(|c| c.mcp).collect();
    for n in &names {
        if n.starts_with("request_service_") {
            assert!(table.contains(n.as_str()), "{n} is not a table row");
        }
    }
    assert!(names.contains("read_unit"), "the legacy read alias stays");
    assert!(!names.contains("request_service_control"), "the legacy change tool is gone");
    for t in &all {
        let props = t["inputSchema"]["properties"].as_object().unwrap();
        assert!(!props.contains_key("confirm"), "{}: an agent can never supply a typed confirmation", t["name"]);
    }
}

// ---- the same refusal on every surface ----------------------------------------------------------------------------------

struct Rig {
    dir: tempfile::TempDir,
    socket: PathBuf,
}

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// The in-process daemon chain over the fake tools, with `extra` lines appended to the fake systemctl's `fake.conf`.
async fn rig(extra: &str) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("fake.conf"), format!("STEPS=2\nDELAY=0.02\nACTION=reboot\n{extra}")).unwrap();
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
        hook_uid: me,
        boot_id_path: dir.path().join("boot_id"),
        hostname_path: dir.path().join("hostname"),
        minute_secs: 1,
        poll: Duration::from_millis(40),
        loadavg_path: dir.path().join("no-loadavg"),
        unit_dir: dir.path().join("units"),
        sshd: script(dir.path(), "fake-sshd.sh", SSHD),
        guard_rescue_secs: 90,
        allowed_uids: vec![me],
        socket_gid: None,
        account_record: dir.path().join("install.json"),
        // Every tool the account change and the guarded restart's rescue timer run is a fake that only records its call:
        // this test never reaches the real `systemd-run` of the machine it runs on.
        account: overseer_exec::AccountConfig {
            useradd: script(dir.path(), "fake-useradd.sh", ACCOUNT_TOOL),
            groupadd: script(dir.path(), "fake-groupadd.sh", ACCOUNT_TOOL),
            groupdel: script(dir.path(), "fake-groupdel.sh", ACCOUNT_TOOL),
            systemd_run: script(dir.path(), "fake-systemd-run.sh", ACCOUNT_TOOL),
            template_dir: dir.path().join("templates"),
            daemon_socket: dir.path().join("overseerd.sock"),
            restart_delay: Duration::from_secs(1),
            verify_within: Duration::from_millis(1500),
            verify_poll: Duration::from_millis(50),
        },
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
    Rig { dir, socket }
}

fn cli(r: &Rig, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_overseer")).arg("--socket").arg(&r.socket).args(args).output().unwrap()
}

/// An MCP transport that talks to the rig's daemon socket, as the SSH one talks to a real host's.
struct SocketTransport(PathBuf);

impl Transport for SocketTransport {
    fn hosts(&self) -> Vec<String> {
        vec!["builder".into()]
    }
    async fn call(&self, _host: &str, op: Operation) -> Result<Reply, String> {
        let mut c = overseer::connect(&self.0).await.map_err(|e| e.to_string())?;
        c.call(op).await.map_err(|e| match e {
            CallError::Remote { message, .. } => message,
            other => other.to_string(),
        })
    }
}

async fn mcp_call(s: &Server<SocketTransport>, tool: &str, args: Value) -> (Value, bool) {
    let line = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": args } }).to_string();
    let reply: Value = serde_json::from_str(&s.handle_line(&line).await.unwrap()).unwrap();
    let wrapped: Value = serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(wrapped["untrusted_data"], true);
    (wrapped["result"].clone(), reply["result"]["isError"].as_bool().unwrap())
}

enum Expect {
    /// Refused on every surface, with the same sentence.
    Refused,
    /// Allowed, and the host asks for care first (a warning).
    Care,
    /// Allowed without a word.
    Allowed,
}

/// Run one `unit` + `action` through the CLI, the MCP tool and the executor itself, and hold them to one answer.
async fn same_answer(extra: &str, unit: &str, action: ServiceAction, expect: Expect, class: Class) {
    let tool = format!("request_service_{}", action.wire());
    let args = json!({ "host": "builder", "unit": unit, "reason": "test" });
    let r = rig(extra).await;
    let verb = action.cli();
    let u = ControllableUnit::new(unit).unwrap();

    // What the executor itself says (the raw answer), without running anything it would refuse.
    let mut c = overseer::connect(&r.socket).await.unwrap();
    let info = match c.call(Operation::ReadUnit { unit: u.clone() }).await.unwrap() {
        Reply::Unit { unit } => unit,
        other => panic!("{other:?}"),
    };
    let planned = overseer::service_refusal(&info, action);

    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("approvals.json"));
    let server = Server { store, transport: SocketTransport(r.socket.clone()), now: || 1_000 };
    let (mcp, mcp_error) = mcp_call(&server, &tool, args).await;
    let filed = server.store.load(1_000).unwrap().requests;

    // `enable --now` is the `enable` subcommand with a flag
    let mut words: Vec<&str> = vec!["service"];
    words.extend(verb.split_whitespace());
    words.push(unit);
    let o = cli(&r, &words);
    let stderr = String::from_utf8_lossy(&o.stderr).into_owned();
    let raw = c.call(Operation::ServiceControl { unit: u, action }).await;

    match expect {
        Expect::Refused => {
            let sentence = planned.unwrap_or_else(|| panic!("{unit} {verb}: the host should refuse"));
            assert!(sentence.contains("cannot be controlled from here"), "{sentence}");
            assert_eq!(o.status.code(), Some(1), "{unit} {verb}: {stderr}");
            assert_eq!(stderr.trim_end().strip_prefix("overseer: "), Some(sentence.as_str()), "the CLI prints the host's sentence");
            assert!(mcp_error, "{unit} {verb}: {mcp}");
            assert_eq!(mcp["error"], sentence.as_str(), "the MCP error is the host's sentence");
            assert!(filed.is_empty(), "nothing is filed for a refused unit");
            match raw {
                Err(CallError::Remote { message, .. }) => assert_eq!(message, sentence, "the executor's own refusal is the same sentence"),
                other => panic!("{unit} {verb}: the executor must refuse too: {other:?}"),
            }
        }
        Expect::Care | Expect::Allowed => {
            assert!(planned.is_none(), "{unit} {verb}: {planned:?}");
            assert!(!mcp_error, "{unit} {verb}: {mcp}");
            assert_eq!(filed.len(), 1, "one request was filed");
            assert_eq!(filed[0].class, class, "{unit} {verb}: the request is filed in the class the host gives the action");
            assert_eq!(mcp["state"], "pending");
            assert!(matches!(raw, Ok(Reply::Accepted { .. })), "{unit} {verb}: {raw:?}");
            let care = overseer::service_care(&info, action);
            if matches!(expect, Expect::Care) {
                let care = care.unwrap_or_else(|| panic!("{unit}: expected a warning"));
                assert_eq!(o.status.code(), Some(1), "without a terminal and without --yes the CLI stops: {stderr}");
                assert!(stderr.contains(&care), "the CLI shows the host's own warning: {stderr}");
            } else {
                assert!(care.is_none(), "{care:?}");
                assert_eq!(o.status.code(), Some(0), "{stderr}");
            }
        }
    }
    drop(r.dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lifeline_is_refused_with_one_sentence_on_every_surface() {
    same_answer("", "ssh.service", ServiceAction::Stop, Expect::Refused, Class::Critical).await;
    for a in [ServiceAction::Disable, ServiceAction::DisableNow, ServiceAction::Enable] {
        same_answer("", "tailscaled.service", a, Expect::Refused, Class::Critical).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_alias_of_a_lifeline_is_refused_the_same_way() {
    same_answer("ALIAS=sshd.service:ssh.service\n", "sshd.service", ServiceAction::Stop, Expect::Refused, Class::Critical).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_of_a_protected_template_is_refused_the_same_way() {
    same_answer("", "ssh@x.service", ServiceAction::Restart, Expect::Refused, Class::Critical).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_container_runtime_may_be_restarted_but_every_surface_warns() {
    same_answer("", "docker.service", ServiceAction::Restart, Expect::Care, Class::Critical).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_guarded_restart_of_a_lifeline_asks_with_care_on_every_surface_and_is_critical() {
    same_answer("", "ssh.service", ServiceAction::Restart, Expect::Care, Class::Critical).await;
    same_answer("", "tailscaled.service", ServiceAction::Restart, Expect::Care, Class::Critical).await;
    same_answer("ALIAS=sshd.service:ssh.service\n", "sshd.service", ServiceAction::Restart, Expect::Care, Class::Critical).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_an_ordinary_unit_is_a_service_class_request_everywhere() {
    same_answer("", "cups.service", ServiceAction::Stop, Expect::Allowed, Class::Service).await;
    same_answer("", "cups.service", ServiceAction::Disable, Expect::Allowed, Class::Service).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_ordinary_unit_is_allowed_everywhere_without_a_word() {
    same_answer("", "cups.service", ServiceAction::Restart, Expect::Allowed, Class::Restart).await;
}

// ---- S2 and S3 on the command line: one explicit yes, no typed phrase ---------------------------------------------------

fn text(o: &Output) -> (String, String) {
    (String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned())
}

fn calls(r: &Rig) -> String {
    std::fs::read_to_string(r.dir.path().join("calls.log")).unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_guarded_restart_needs_yes_and_then_runs_checked_armed_and_cancelled() {
    let r = rig("").await;
    // no terminal and no --yes: one plain sentence, nothing runs
    let o = cli(&r, &["service", "restart", "ssh.service"]);
    let (_, err) = text(&o);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("may cut your connection for a moment") && err.contains("run it again with --yes"), "{err}");
    assert!(!err.contains("type "), "no phrase is ever asked for: {err}");
    assert!(!calls(&r).contains("restart") && !calls(&r).contains("sshd -t"), "{}", calls(&r));
    // with --yes it runs: configuration check, timer armed, restart, timer cancelled
    let o = cli(&r, &["service", "restart", "ssh.service", "--yes"]);
    let (_, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "{err}");
    let c = calls(&r);
    let at = |n: &str| c.find(n).unwrap_or_else(|| panic!("{n} missing: {c}"));
    assert!(at("sshd -t") < at("--on-active=90") && at("--on-active=90") < at("systemctl restart -- ssh.service"), "{c}");
    assert!(at("systemctl restart -- ssh.service") < at("systemctl stop -- overseer-guard-"), "{c}");
    // a broken configuration stops it before anything is armed, with the check's own words
    r_conf(&r, "SSHD_T=bad\n");
    let before = calls(&r);
    let o = cli(&r, &["service", "restart", "ssh.service", "--yes"]);
    let (_, err) = text(&o);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("configuration has errors") && err.contains("Nothing was changed"), "{err}");
    assert_eq!(calls(&r).matches("--on-active").count(), before.matches("--on-active").count(), "nothing new was armed");
}

fn r_conf(r: &Rig, extra: &str) {
    std::fs::write(r.dir.path().join("fake.conf"), format!("STEPS=2\nDELAY=0.02\nACTION=reboot\n{extra}")).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn enable_and_disable_now_are_flags_of_their_subcommands() {
    let r = rig("").await;
    let o = cli(&r, &["service", "disable", "--now", "cups.service"]);
    let (_, err) = text(&o);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert!(calls(&r).contains("systemctl disable --now -- cups.service"), "{}", calls(&r));
    let o = cli(&r, &["service", "enable", "--now", "cups.service"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    assert!(calls(&r).contains("systemctl enable --now -- cups.service"), "{}", calls(&r));
    // the plain forms leave the running state alone
    let o = cli(&r, &["service", "disable", "cups.service"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    assert!(calls(&r).contains("systemctl disable -- cups.service"), "{}", calls(&r));
    // a lifeline cannot be disabled, with or without --now
    let o = cli(&r, &["service", "disable", "--now", "ssh.service"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).1.contains("cannot be controlled from here"), "{}", text(&o).1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_override_is_confirmed_with_the_shared_sentence_and_one_yes() {
    let r = rig("").await;
    let o = cli(&r, &["service", "override", "set", "cups.service", "Service.Restart=on-failure", "Service.Nice=5"]);
    let (_, err) = text(&o);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(
        err.contains("Save these settings for cups.service: Service.Restart = on-failure, Service.Nice = 5.")
            && err.contains("not restarted now")
            && err.contains("run it again with --yes"),
        "{err}"
    );
    assert!(!r.dir.path().join("units").join("cups.service.d").exists(), "nothing was written");
    let o = cli(&r, &["service", "override", "set", "cups.service", "Service.Restart=on-failure", "Service.Nice=5", "--yes"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    let file = std::fs::read_to_string(r.dir.path().join("units").join("cups.service.d").join("overseer.conf")).unwrap();
    assert!(file.contains("Restart=on-failure") && file.contains("Nice=5"), "{file}");
    // a person may set a timeout to infinity (an agent may not): the command line allows it
    let o = cli(&r, &["service", "override", "set", "cups.service", "Service.TimeoutStopSec=infinity", "--yes"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    // a setting that is not on the allow-list, and a lifeline, are refused before any question
    let o = cli(&r, &["service", "override", "set", "cups.service", "Service.ExecStart=/bin/true", "--yes"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).1.contains("not a setting that can be changed here"), "{}", text(&o).1);
    let o = cli(&r, &["service", "override", "set", "ssh.service", "Service.Nice=5", "--yes"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).1.contains("cannot be changed from here"), "{}", text(&o).1);
    // removing asks the same way
    let o = cli(&r, &["service", "override", "remove", "cups.service"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).1.contains("Remove this tool's override file for cups.service?"), "{}", text(&o).1);
    let o = cli(&r, &["service", "override", "remove", "cups.service", "--yes"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    assert!(!r.dir.path().join("units").join("cups.service.d").join("overseer.conf").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn owner_protection_rules_are_listed_added_and_removed_and_bad_ones_are_refused() {
    let r = rig("").await;
    let o = cli(&r, &["service", "protect", "list"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    assert!(text(&o).0.contains("no owner protection rules"), "{}", text(&o).0);
    let o = cli(&r, &["service", "protect", "add", "cups.service", "--level", "guarded", "--why", "the print server"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    assert!(
        text(&o).0.contains("cups.service") && text(&o).0.contains("guarded") && text(&o).0.contains("the print server"),
        "{}",
        text(&o).0
    );
    // the rule is in force: stop is refused with the owner's words, restart asks with care
    let o = cli(&r, &["service", "stop", "cups.service"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o).1.contains("This host's rule: the print server"), "{}", text(&o).1);
    let o = cli(&r, &["service", "restart", "cups.service"]);
    assert!(text(&o).1.contains("may cut your connection"), "{}", text(&o).1);
    // adding the same pattern again changes it instead of duplicating it
    let o = cli(&r, &["service", "protect", "add", "CUPS.service", "--level", "blocked"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(text(&o).0.matches("cups.service").count() + text(&o).0.matches("CUPS.service").count(), 1, "{}", text(&o).0);
    // the policy view shows them too
    let o = cli(&r, &["policy", "show"]);
    assert!(text(&o).0.contains("owner protection rules"), "{}", text(&o).0);
    for bad in ["*", "cups", "a b.service", "../x.service"] {
        let o = cli(&r, &["service", "protect", "add", bad, "--level", "blocked"]);
        assert_eq!(o.status.code(), Some(1), "{bad}");
    }
    let o = cli(&r, &["service", "protect", "remove", "cups.service"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o).1);
    assert!(text(&o).0.contains("no owner protection rules"), "{}", text(&o).0);
    let o = cli(&r, &["service", "protect", "remove", "cups.service"]);
    assert_eq!(o.status.code(), Some(1), "removing what is not there says so");
    // the policy file only carries the key when there is something in it (an older daemon refuses unknown keys)
    let saved = std::fs::read_to_string(r.dir.path().join("state").join("policy.json")).unwrap();
    assert!(!saved.contains("services"), "{saved}");
}

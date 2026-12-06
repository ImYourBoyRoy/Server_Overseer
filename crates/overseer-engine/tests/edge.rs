//! Cases the reference does not cover: the engine as the daemon uses it (policy file, documents, errors),
//! and hostile or odd tool output.

use overseer_engine::testing::{DPKG_QUERY, ScriptedHost};
use overseer_engine::{Engine, EngineError, Output, PlanOptions, collect_advice, policy::Policy};
use serde_json::{Value, json};
use std::sync::Arc;

const POLICY: &str = "/etc/update-clean/policy.conf";

fn engine(host: ScriptedHost) -> Engine {
    Engine::new(Arc::new(host), POLICY)
}

#[test]
fn a_missing_policy_file_means_no_restrictions_and_says_so() {
    let (doc, exit) = engine(ScriptedHost::healthy()).plan(&PlanOptions::default()).unwrap();
    assert_eq!((exit, &doc["policy"]["source"], &doc["policy"]["rules"]), (0, &Value::Null, &json!([])));
}

#[test]
fn the_policy_file_is_read_through_the_host_and_its_host_rules_use_the_hosts_name() {
    let text = "@builder require-service docker.service\n@other hold foo\nprotect linux-image-generic\n";
    let h = || {
        ScriptedHost::healthy().file(POLICY, text).hostname("builder.example.net").stdout("systemctl is-active docker.service", "failed\n")
    };
    let (doc, _) = engine(h()).plan(&PlanOptions::default()).unwrap();
    assert_eq!(doc["policy"]["source"], POLICY);
    assert_eq!(doc["policy"]["rules"], json!(["protect: linux-image-generic", "require-service: docker.service"]));
    assert_eq!(doc["system"]["required_services_down"], json!(["docker.service"]));
    let (doc, _) = engine(h().hostname("laptop")).plan(&PlanOptions::default()).unwrap();
    assert_eq!(doc["policy"]["rules"], json!(["protect: linux-image-generic"]));
}

#[test]
fn a_broken_policy_file_is_an_error_never_silently_ignored() {
    let e = engine(ScriptedHost::healthy().file(POLICY, "hold x\nfrobnicate\n"));
    let err = e.plan(&PlanOptions::default()).unwrap_err();
    assert_eq!(err, EngineError::Policy("/etc/update-clean/policy.conf:2: unknown directive 'frobnicate'".into()));
    assert!(matches!(e.verdict(), Err(EngineError::Policy(_))), "the verdict refuses too: it would ignore the owner's never-restart rules");
}

#[test]
fn the_plan_document_has_every_field_the_app_reads() {
    let (doc, _) = engine(ScriptedHost::healthy()).plan(&PlanOptions::default()).unwrap();
    for pointer in [
        "/pending",
        "/version",
        "/notes",
        "/violations",
        "/apt/upgrade",
        "/apt/autoremove",
        "/apt/fix_broken",
        "/apt/rc_purge/eligible",
        "/apt/rc_purge/protected",
        "/apt/index_age_hours",
        "/snap/available",
        "/snap/refresh",
        "/snap/prune",
        "/snap/error",
        "/system/dkms_problems",
        "/system/required_services_down",
        "/system/firmware/updates",
        "/policy/rules",
        "/policy/source",
        "/schema_version",
        "/mode",
        "/exit_code",
        "/reboot/required",
        "/generated",
        "/host",
        "/os",
    ] {
        assert!(doc.pointer(pointer).is_some(), "{pointer} is missing from the plan document");
    }
    assert_eq!(
        (doc["tool"].as_str(), doc["mode"].as_str(), doc["schema_version"].as_i64()),
        (Some("overseer-engine"), Some("plan"), Some(1))
    );
    assert_eq!(doc["generated"], "2026-12-02T09:30:00Z");
}

#[test]
fn the_verdict_document_has_every_field_the_app_and_the_daemon_read() {
    let (doc, exit) = engine(
        ScriptedHost::healthy()
            .root(true)
            .tool("needrestart")
            .stdout("needrestart -b -r l", "NEEDRESTART-KSTA: 1\nNEEDRESTART-SVC: ssh.service\n"),
    )
    .verdict()
    .unwrap();
    assert_eq!((exit, doc["exit_code"].as_i64(), doc["restart"]["action"].as_str()), (11, Some(11), Some("restart-services")));
    for key in [
        "action",
        "headline",
        "reasons",
        "services",
        "unsafe_services",
        "services_known",
        "blockers",
        "reboot_safe",
        "guests_stopped_first",
        "notes",
        "packages",
        "kernel",
        "next_steps",
    ] {
        assert!(doc["restart"].get(key).is_some(), "{key}");
    }
    assert_eq!(doc["mode"], "restart-report");
}

#[test]
fn next_steps_name_this_tools_commands_not_the_reference_script() {
    // Deliberate difference from the reference (which says `sudo update-clean --restart ...`): nothing on the host needs that script.
    let (doc, _) = engine(
        ScriptedHost::healthy()
            .root(true)
            .tool("needrestart")
            .stdout("needrestart -b -r l", "NEEDRESTART-KSTA: 1\nNEEDRESTART-SVC: ssh.service\n"),
    )
    .verdict()
    .unwrap();
    let steps = doc["restart"]["next_steps"].to_string();
    assert!(steps.contains("overseer restart") && !steps.contains("update-clean"), "{steps}");
}

#[test]
fn a_blocking_violation_wins_over_pending_and_an_empty_plan_is_zero() {
    let h = ScriptedHost::healthy().file(POLICY, "forbid evil\n").stdout("apt-get --simulate full-upgrade", "Inst evil (1 repo [amd64])\n");
    let (doc, exit) = engine(h).plan(&PlanOptions::default()).unwrap();
    assert_eq!((exit, doc["pending"].as_bool()), (3, Some(true)));
    assert_eq!(doc["violations"][0]["kind"], "forbidden-install");
    assert_eq!(engine(ScriptedHost::healthy()).plan(&PlanOptions::default()).unwrap().1, 0);
}

#[test]
fn a_failed_simulation_is_an_error_not_an_empty_plan() {
    let h = ScriptedHost::healthy().on("apt-get --simulate --fix-broken install", Output::fail(100, "E: dpkg was interrupted\n"));
    match engine(h).plan(&PlanOptions::default()) {
        Err(EngineError::Stage(m)) => assert_eq!(m, "apt-get --simulate --fix-broken install failed:\nE: dpkg was interrupted"),
        other => panic!("{other:?}"),
    }
    // a tool that is not installed at all (127) is the same failure, with its own message
    let h = ScriptedHost::healthy().on("apt-get --simulate autoremove --purge", Output::fail(127, "apt-get: command not found"));
    assert!(matches!(engine(h).plan(&PlanOptions::default()), Err(EngineError::Stage(m)) if m.contains("command not found")));
}

#[test]
fn a_timed_out_probe_is_a_failed_probe() {
    let h = ScriptedHost::healthy().on("snap list", Output::fail(124, "snap: timed out after 180s")).tool("snap");
    let (doc, _) = engine(h).plan(&PlanOptions::default()).unwrap();
    assert_eq!(doc["snap"]["error"], "the snap command is installed, but snapd did not answer");
}

#[test]
fn hostile_tool_output_is_data_never_a_command_or_a_crash() {
    let evil = "Inst $(rm -rf /) [`id`] (; shutdown now repo [amd64])\nInst \u{202e}pkg [1] (2 x [amd64])\nRemv\0nul [1]\nInst \u{0}\n";
    let h = ScriptedHost::healthy().stdout("apt-get --simulate full-upgrade", evil);
    let (doc, _) = engine(h).plan(&PlanOptions::default()).unwrap();
    let names: Vec<&str> = doc["apt"]["upgrade"].as_array().unwrap().iter().map(|a| a["package"].as_str().unwrap()).collect();
    assert!(names.contains(&"$(rm"), "{names:?}");
    // nothing the output said was ever run: only the scripted read-only questions were asked (an unscripted one would panic)
    let cap = "x".repeat(2_000_000);
    let h = ScriptedHost::healthy().stdout(DPKG_QUERY, &format!("ii \t{cap}\n")).file(POLICY, "hold *\n");
    let (doc, _) = engine(h).plan(&PlanOptions::default()).unwrap();
    assert_eq!(doc["apt"]["holds_missing"].as_array().unwrap().len(), 1);
}

#[test]
fn a_stale_service_that_needrestart_names_twice_stays_a_list_in_order() {
    let h = ScriptedHost::healthy()
        .root(true)
        .tool("needrestart")
        .stdout("needrestart -b -r l", "NEEDRESTART-SVC: b.service\nNEEDRESTART-SVC: a.service\nNEEDRESTART-SVC: b.service\n");
    let advice = collect_advice(&h, &Policy::default(), &[]);
    assert_eq!(advice.services, ["b.service", "a.service", "b.service"], "the reference does not de-duplicate services; neither do we");
}

#[test]
fn a_kernel_that_is_newer_than_installed_is_not_a_reboot() {
    let h = ScriptedHost::healthy()
        .kernel("7.1.0-5-generic")
        .stdout(overseer_engine::testing::KERNEL_QUERY, "linux-image-7.0.0-44-generic \tii \n");
    let advice = collect_advice(&h, &Policy::default(), &[]);
    assert_eq!((advice.action, advice.kernel.reboot_needed()), ("none", false));
}

#[test]
fn skipping_every_stage_still_gives_a_valid_document() {
    let opts = PlanOptions {
        full: true,
        skip: ["upgrade", "autoremove", "rc-purge", "snap-refresh", "snap-prune", "firmware"].map(String::from).to_vec(),
    };
    let (doc, exit) = engine(ScriptedHost::healthy()).plan(&opts).unwrap();
    assert_eq!(exit, 0);
    assert_eq!(doc["policy"]["skipped_stages"], json!(["autoremove", "firmware", "rc-purge", "snap-prune", "snap-refresh", "upgrade"]));
    assert_eq!(doc["apt"]["upgrade"], json!([]));
}

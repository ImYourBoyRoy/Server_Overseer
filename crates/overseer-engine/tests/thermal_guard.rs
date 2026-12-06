//! A fresh thermal alarm from the host's fan controller is a reboot blocker in the verdict. Nothing else about the
//! controller changes the verdict: a missing, stale or normal one adds nothing.

use overseer_engine::Engine;
use overseer_engine::testing::ScriptedHost;
use overseer_proto::thermal::STATUS_PATH;
use serde_json::Value;
use std::sync::Arc;

// The scripted host's clock is 2026-12-02T09:30:00Z.
fn status(mode: &str, stamp: &str) -> String {
    format!(
        r#"{{"timestamp":"{stamp}","mode":"{mode}","tier":"floor45","racadm_supported":true,"metrics":{{"cpu_c":91,"cpus":[{{"name":"CPU1","temp_c":91}}],"inlet_c":41,"fans":[{{"name":"F","speed_rpm":9000,"speed_percent":100}}]}}}}"#
    )
}

fn blockers(host: ScriptedHost) -> (Vec<String>, bool) {
    let (doc, _) = Engine::new(Arc::new(host), "/etc/update-clean/policy.conf").verdict().unwrap();
    let list = doc["restart"]["blockers"].as_array().unwrap().iter().map(|b| b.as_str().unwrap().to_string()).collect();
    (list, doc["restart"]["reboot_safe"].as_bool().unwrap())
}

#[test]
fn a_fresh_critical_status_blocks_the_reboot_with_the_temperatures() {
    let (list, safe) = blockers(ScriptedHost::healthy().file(STATUS_PATH, &status("critical", "2026-12-02T09:29:50Z")));
    assert!(!safe);
    assert_eq!(list.len(), 1, "{list:?}");
    assert!(list[0].starts_with("Thermal alarm:") && list[0].contains("CPU 91 C") && list[0].contains("inlet 41 C"), "{}", list[0]);
}

#[test]
fn the_timestamps_timezone_is_honoured() {
    // 03:29:50 at -06:00 is 09:29:50Z: fresh. The same wall time with +00:00 is six hours old: stale.
    let (list, _) = blockers(ScriptedHost::healthy().file(STATUS_PATH, &status("critical", "2026-12-02T03:29:50-06:00")));
    assert_eq!(list.len(), 1);
    let (list, safe) = blockers(ScriptedHost::healthy().file(STATUS_PATH, &status("critical", "2026-12-02T03:29:50+00:00")));
    assert!((list.len(), safe) == (0, true), "{list:?}");
}

#[test]
fn a_normal_safe_stale_or_missing_status_adds_no_blocker() {
    for text in [
        status("controlled", "2026-12-02T09:29:50Z"),
        status("safe", "2026-12-02T09:29:50Z"),
        status("critical", "2026-12-02T08:00:00Z"),
        "not json".to_string(),
        String::new(),
    ] {
        let (list, safe) = blockers(ScriptedHost::healthy().file(STATUS_PATH, &text));
        assert!(list.is_empty() && safe, "{text:.40}: {list:?}");
    }
    let (list, safe) = blockers(ScriptedHost::healthy());
    assert!(list.is_empty() && safe, "a host with no controller is unaffected");
}

#[test]
fn an_alarm_changes_the_verdict_id_inputs_but_never_the_other_fields() {
    let calm: Value = Engine::new(Arc::new(ScriptedHost::healthy()), "/p").verdict().unwrap().0;
    let hot: Value = Engine::new(Arc::new(ScriptedHost::healthy().file(STATUS_PATH, &status("critical", "2026-12-02T09:29:50Z"))), "/p")
        .verdict()
        .unwrap()
        .0;
    for key in ["action", "reasons", "services", "notes", "packages", "kernel"] {
        assert_eq!(calm["restart"][key], hot["restart"][key], "{key}");
    }
    assert_ne!(calm["restart"]["blockers"], hot["restart"]["blockers"]);
}

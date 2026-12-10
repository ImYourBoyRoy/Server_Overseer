//! Parity of the service manager's tables (table-only, no I/O): the capability table, the wording table, the filter and
//! the protection rules. The CLI crate's and the app's tests read the same tables from their side; drift fails CI.

use overseer_proto::approvals::class_of;
use overseer_proto::services::*;
use overseer_proto::*;
use serde_json::{Value, json};
use std::collections::HashSet;

fn golden(name: &str) -> Value {
    let path = format!("{}/tests/golden/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).unwrap()
}

fn op_tag(op: &Operation) -> String {
    serde_json::to_value(op).unwrap()["op"].as_str().unwrap().to_string()
}

#[test]
fn the_set_of_service_operations_is_closed() {
    let samples: Vec<Operation> = service_capabilities().iter().filter_map(capability_op).collect();
    let tags: HashSet<String> = samples.iter().filter(|o| is_service_op(o)).map(op_tag).collect();
    let want: HashSet<String> =
        ["list_units", "read_unit", "read_journal", "service_control", "set_override", "remove_override"].map(String::from).into();
    assert_eq!(tags, want);
    // the policy operations that carry the owner's rules later are not service operations themselves
    for not in [Operation::GetPolicy {}, Operation::Status {}, Operation::Busy {}] {
        assert!(!is_service_op(&not), "{not:?}");
    }
}

#[test]
fn every_action_has_exactly_one_capability() {
    for a in ServiceAction::ALL {
        let rows: Vec<&str> =
            service_capabilities().iter().filter(|c| c.op == "service_control" && c.action == Some(a.wire())).map(|c| c.id).collect();
        assert_eq!(rows.len(), 1, "{a:?}: {rows:?}");
    }
    for c in service_capabilities() {
        if let Some(action) = c.action {
            assert!(ServiceAction::ALL.iter().any(|a| a.wire() == action), "{}: unknown action {action}", c.id);
        }
    }
}

#[test]
fn each_row_builds_its_operation_and_it_round_trips() {
    for c in service_capabilities() {
        let Some(op) = capability_op(c) else {
            assert!(matches!(c.id, "service.protect_set" | "service.bulk"), "{} has no operation", c.id);
            continue;
        };
        let v = serde_json::to_value(&op).unwrap();
        assert_eq!(v["op"], c.op, "{}", c.id);
        if let Some(a) = c.action {
            assert_eq!(v["action"], a, "{}", c.id);
        }
        let line = serde_json::to_vec(&json!({ "v": 1, "id": 1, "request": v })).unwrap();
        let back = decode_request(&line).unwrap_or_else(|e| panic!("{}: {e}", c.id));
        assert_eq!(back.request, op, "{}", c.id);
        assert_eq!(op.is_mutating(), c.kind != CapKind::Read, "{}: is_mutating", c.id);
        if phase_built(c.phase) {
            assert_eq!(class_of(&op), c.class, "{}: the class an agent's request is filed in", c.id);
        }
    }
}

#[test]
fn names_are_unique_and_a_missing_surface_is_explained() {
    let mut ids = HashSet::new();
    let (mut clis, mut mcps, mut apps) = (HashSet::new(), HashSet::new(), HashSet::new());
    for c in service_capabilities() {
        assert!(ids.insert(c.id), "{}", c.id);
        assert!(apps.insert(c.app), "{}", c.app);
        if let Some(cli) = c.cli {
            assert!(clis.insert(cli), "{cli}");
        } else {
            assert!(c.why_not.iter().any(|(s, w)| *s == Surface::Cli && !w.is_empty()), "{}: no CLI and no reason", c.id);
        }
        if let Some(mcp) = c.mcp {
            // get_policy is shared by the read row and the existing tool of that name
            assert!(mcps.insert(mcp), "{mcp}");
        } else {
            assert!(c.why_not.iter().any(|(s, w)| *s == Surface::Mcp && !w.is_empty()), "{}: no MCP tool and no reason", c.id);
        }
        assert_eq!(c.mcp.is_some() && c.agents == AgentAccess::Ask, c.mcp.is_some_and(|m| m.starts_with("request_")), "{}", c.id);
        assert!(c.app.starts_with("service"), "{}", c.app);
        assert!(!c.summary.is_empty(), "{}", c.id);
        if c.mcp.is_some() {
            assert!(!c.description.is_empty(), "{}", c.id);
        }
    }
}

#[test]
fn a_built_row_needs_a_feature_the_daemon_reports() {
    for c in service_capabilities().iter().filter(|c| phase_built(c.phase)) {
        assert!(c.since == "baseline" || FEATURES.contains(&c.since), "{} needs {}, which FEATURES does not list", c.id, c.since);
    }
    for f in ["services/1", "services/2", "services/3"] {
        assert_eq!(FEATURES.iter().filter(|x| **x == f).count(), 1, "{f}");
    }
}

#[test]
fn the_snapshot_the_app_imports_is_current() {
    let path = format!("{}/../../app/src/lib/generated/service-table.json", env!("CARGO_MANIFEST_DIR"));
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    let fresh = serde_json::to_string_pretty(&snapshot()).unwrap() + "\n";
    assert!(committed == fresh, "app/src/lib/generated/service-table.json is out of date: run scripts/gen-service-table.sh and commit it");
}

#[test]
fn every_reason_has_one_sentence_and_its_placeholders_are_declared() {
    let mut ids = HashSet::new();
    for r in REASONS {
        assert!(ids.insert(r.id), "{}", r.id);
        assert_eq!(serde_json::to_value(r.code).unwrap(), json!(r.id), "the wire id of {:?}", r.code);
        assert_eq!(reason_words(r.code).id, r.id);
        let mut names: Vec<&str> = Vec::new();
        let mut rest = r.sentence;
        while let Some(i) = rest.find('{') {
            let end = rest[i..].find('}').expect("a placeholder is closed") + i;
            names.push(&rest[i + 1..end]);
            rest = &rest[end + 1..];
        }
        for n in &names {
            assert!(r.params.contains(n), "{}: {{{n}}} is not declared", r.id);
        }
        for p in r.params {
            assert!(names.contains(p), "{}: {p} is declared but not used", r.id);
        }
    }
    // an id from a newer daemon is read as Unknown, not an error
    assert_eq!(serde_json::from_value::<ReasonCode>(json!("from_the_future")).unwrap(), ReasonCode::Unknown);
}

#[test]
fn the_action_words_keep_the_sentences_people_already_know() {
    let w = |a| action_words(a);
    assert_eq!(w(ServiceAction::Restart).effect, "It stops and starts again, which interrupts anything connected to it.");
    assert_eq!(w(ServiceAction::Enable).label, "Enable at boot");
    assert_eq!(w(ServiceAction::Disable).label, "Disable at boot");
    for a in ServiceAction::ALL {
        let words = w(a);
        assert_eq!(words.action, a);
        assert!(words.cli.starts_with(a.verb()), "{}", words.cli);
        assert_eq!(words.cli.contains("--now"), a.now());
    }
}

#[test]
fn the_wording_golden_vectors_pass() {
    let g = golden("service_wording.json");
    for v in g["refusals"].as_array().unwrap() {
        let mut params = Params::new();
        for (k, val) in v["params"].as_object().unwrap() {
            let key: &'static str = Box::leak(k.clone().into_boxed_str());
            params = params.with(key, val.as_str().unwrap());
        }
        let code: ReasonCode = serde_json::from_value(v["reason"].clone()).unwrap();
        assert_eq!(refusal_for(code, &params, v["override"].as_bool().unwrap()), v["text"].as_str().unwrap(), "{v}");
    }
    assert!(g.get("phrases").is_none(), "no typed confirmation phrase exists for services (owner decision 2026-12-10)");
    for v in g["renders"].as_array().unwrap() {
        let mut params = Params::new();
        for (k, val) in v["params"].as_object().unwrap() {
            let key: &'static str = Box::leak(k.clone().into_boxed_str());
            params = params.with(key, val.as_str().unwrap());
        }
        assert_eq!(render(v["template"].as_str().unwrap(), &params), v["text"].as_str().unwrap(), "{v}");
    }
    for v in g["confirmations"].as_array().unwrap() {
        let settings: Vec<(String, String, String)> = v["settings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t[0].as_str().unwrap().into(), t[1].as_str().unwrap().into(), t[2].as_str().unwrap().into()))
            .collect();
        let params = Params::new().with("unit", v["unit"].as_str().unwrap()).with("settings", settings_words(&settings));
        assert_eq!(confirmation(v["id"].as_str().unwrap(), &params), v["text"].as_str().unwrap(), "{v}");
    }
}

fn full_row(v: &Value) -> UnitRow {
    UnitRow {
        name: v["name"].as_str().unwrap().into(),
        kind: serde_json::from_value(v["kind"].clone()).unwrap(),
        load: "loaded".into(),
        active: v["active"].as_str().unwrap().into(),
        sub: v["sub"].as_str().unwrap().into(),
        enablement: v["enablement"].as_str().unwrap().into(),
        description: v["description"].as_str().unwrap().into(),
        since: None,
        main_pid: None,
        memory_bytes: None,
        cpu_secs: None,
        fragment: String::new(),
        has_override: v["has_override"].as_bool().unwrap(),
        other_dropins: false,
        failed: v["active"] == "failed",
        result: String::new(),
        needs_restart: v["needs_restart"].as_bool(),
        template: false,
        transient: false,
        protection: serde_json::from_value(v["protection"].clone()).unwrap(),
        allowed: vec![],
    }
}

#[test]
fn the_filter_golden_vectors_pass() {
    let g = golden("service_filter.json");
    let rows: Vec<UnitRow> = g["rows"].as_array().unwrap().iter().map(full_row).collect();
    for case in g["cases"].as_array().unwrap() {
        let filter: UnitFilter = serde_json::from_value(case["filter"].clone()).unwrap();
        let got: Vec<&str> = rows.iter().filter(|r| filter.matches(r)).map(|r| r.name.as_str()).collect();
        let want: Vec<&str> = case["expect"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
        assert_eq!(got, want, "{}", case["name"]);
    }
}

#[test]
fn list_and_journal_requests_are_validated_and_audited_by_words_only() {
    let parse = |v: Value| decode_request(&serde_json::to_vec(&json!({"v":1,"id":1,"request":v})).unwrap());
    assert!(parse(json!({"op":"list_units"})).is_ok(), "the filter may be omitted: it then lists everything");
    assert!(parse(json!({"op":"list_units","filter":{}})).is_ok());
    assert!(parse(json!({"op":"list_units","filter":{"limit":1501}})).is_err());
    assert!(parse(json!({"op":"list_units","filter":{"limit":1500}})).is_ok());
    assert!(parse(json!({"op":"list_units","filter":{"query":"x".repeat(65)}})).is_err());
    assert!(parse(json!({"op":"list_units","filter":{"query":"a\nb"}})).is_err());
    assert!(parse(json!({"op":"list_units","filter":{"kinds":["service","service"]}})).is_err());
    assert!(parse(json!({"op":"list_units","filter":{"kinds":["mount"]}})).is_err());
    assert!(parse(json!({"op":"list_units","filter":{"extra":1}})).is_err());
    assert!(parse(json!({"op":"read_journal","unit":"cups.service","lines":201})).is_err());
    assert!(parse(json!({"op":"read_journal","unit":"cups.service","lines":200})).is_ok());
    assert!(parse(json!({"op":"read_journal","unit":"cups.service"})).is_ok());
    assert!(parse(json!({"op":"read_journal","unit":"x.mount"})).is_err());
    let list =
        Operation::ListUnits { filter: UnitFilter { query: "secret text".into(), state: StateFilter::Failed, ..Default::default() } };
    assert_eq!(list.summary(), "list units (failed, search)", "the search text never reaches the audit line");
    assert!(!list.is_mutating() && !list.audits_read());
    let journal = Operation::ReadJournal { unit: ControllableUnit::new("cups.service").unwrap(), lines: 0, errors_only: false };
    assert_eq!(journal.summary(), "read journal cups.service (50 lines)");
    let journal = Operation::ReadJournal { unit: ControllableUnit::new("cups.service").unwrap(), lines: 20, errors_only: true };
    assert_eq!(journal.summary(), "read journal cups.service (20 lines, errors only)");
    assert!(!journal.is_mutating() && journal.audits_read());
    let enable_now = Operation::ServiceControl { unit: ControllableUnit::new("cups.service").unwrap(), action: ServiceAction::EnableNow };
    assert_eq!(enable_now.summary(), "service enable --now cups.service");
    assert_eq!(
        Operation::ServiceControl { unit: ControllableUnit::new("cups.service").unwrap(), action: ServiceAction::ResetFailed }.summary(),
        "service reset-failed cups.service"
    );
}

#[test]
fn sockets_and_paths_are_unit_names_but_other_types_and_paths_are_not() {
    for ok in ["ssh.socket", "cups.path", "a@b.socket"] {
        assert!(ControllableUnit::new(ok).is_ok(), "{ok}");
    }
    for bad in ["x.mount", "x.target", "x.slice", "/etc/x.service", "*.socket", "x y.path", ".path", "-x.socket", "é.path"] {
        assert!(ControllableUnit::new(bad).is_err(), "{bad}");
    }
    assert!(UnitName::new("ssh.socket").is_err(), "RestartServices still takes services only");
}

#[test]
fn an_older_daemons_unit_reply_still_reads() {
    let old = json!({
        "name": "cups.service", "description": "d", "active": "active", "sub": "running", "enabled": "enabled", "fragment_path": "/x",
        "dropins": [], "documentation": [], "triggers": [], "triggered_by": [], "since": "", "text": "", "text_clipped": false,
        "override_path": "", "override_settings": [], "override_foreign": false, "editable": true, "edit_note": "", "allowed": []
    });
    let info: UnitInfo = serde_json::from_value(old).unwrap();
    assert!(info.actions.is_empty() && info.protection.is_none() && info.kind.is_none());
}

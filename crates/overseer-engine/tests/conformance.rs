//! Conformance against the frozen golden vectors (see `tests/golden/README.md`).
//!
//! Each vector scripts a host and records the documents the Python reference produced for it (the reference is removed;
//! the vectors are now the specification). Every vector is replayed here through the Rust engine, which
//! must produce the same documents, the same exit codes, the same errors, and ask the host the same questions.
//! (The machine's name, the clock and the tool identity are not part of the contract, so the vectors omit them.)

use overseer_engine::policy::parse_policy;
use overseer_engine::testing::ScriptedHost;
use overseer_engine::{EngineError, Output, PlanOptions, build_plan, collect_advice};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::PathBuf;

const VOLATILE: [&str; 4] = ["host", "generated", "tool", "version"];

fn vectors() -> Vec<(String, Value)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/vectors");
    let mut out: Vec<(String, Value)> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .map(|p| {
            (p.file_stem().unwrap().to_string_lossy().into_owned(), serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap())
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
}

fn host_for(v: &Value) -> ScriptedHost {
    let mut host = ScriptedHost::empty()
        .root(v["root"].as_bool().unwrap())
        .kernel(v["kernel"].as_str().unwrap())
        .hostname(v["hostname"].as_str().unwrap());
    for t in strings(&v["tools"]) {
        host = host.tool(&t);
    }
    for (path, content) in v["files"].as_object().unwrap() {
        host = host.file(path, content.as_str().unwrap());
    }
    for (path, hours) in v["hours_ago"].as_object().unwrap() {
        host = host.modified_hours_ago(path, hours.as_f64().unwrap());
    }
    for (cmd, r) in v["replies"].as_object().unwrap() {
        host = host.on(
            cmd,
            Output {
                code: r["rc"].as_i64().unwrap() as i32,
                stdout: r["stdout"].as_str().unwrap().into(),
                stderr: r["stderr"].as_str().unwrap().into(),
            },
        );
    }
    host
}

/// The one deliberate difference from the reference: `next_steps` names this tool's commands, not `sudo update-clean --restart`.
/// Both sides are compared without it, and `next_steps_name_this_tools_commands` in `verdict.rs` pins the new text.
fn without_next_steps(v: &mut Value) {
    match v {
        Value::Object(m) => {
            m.remove("next_steps");
            m.values_mut().for_each(without_next_steps);
        }
        Value::Array(a) => a.iter_mut().for_each(without_next_steps),
        _ => {}
    }
}

fn distinct(calls: Vec<String>) -> BTreeSet<String> {
    calls.into_iter().collect()
}

fn expected(v: &Value) -> BTreeSet<String> {
    strings(v).into_iter().collect()
}

/// Both documents of every vector, byte for byte after the volatile fields are dropped.
#[test]
fn the_rust_engine_produces_the_reference_documents_for_every_scenario() {
    let all = vectors();
    assert!(all.len() >= 60, "the vectors are missing: restore tests/golden/vectors ({} found)", all.len());
    for (name, v) in &all {
        let policy = parse_policy(v["policy"].as_str().unwrap(), "test.policy", v["hostname"].as_str().unwrap())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let opts = PlanOptions { full: v["options"]["full"].as_bool().unwrap(), skip: strings(&v["options"]["skip"]) };

        // ---- the plan
        let host = host_for(v);
        let plan = build_plan(&host, &policy, &opts);
        match (&v["plan"]["error"], plan) {
            (Value::String(message), Err(EngineError::Stage(got))) => assert_eq!(&got, message, "{name}: plan error"),
            (Value::Null, Ok(report)) => {
                let mut doc = report.to_json();
                for key in VOLATILE {
                    doc.as_object_mut().unwrap().remove(key).unwrap_or_else(|| panic!("{name}: no {key}"));
                }
                let (mut want, mut got) = (v["plan"]["doc"].clone(), doc.clone());
                without_next_steps(&mut want);
                without_next_steps(&mut got);
                assert_eq!(got, want, "{name}: plan document differs");
                assert_eq!(i64::from(report.exit_code()), v["plan"]["exit"].as_i64().unwrap(), "{name}: plan exit code");
                assert_eq!(doc["exit_code"], v["plan"]["doc"]["exit_code"], "{name}");
                assert_eq!(distinct(host.calls()), expected(&v["plan_commands"]), "{name}: the plan asked the host different questions");
            }
            (want, got) => panic!("{name}: plan expected {want:?}, got {:?}", got.map(|r| r.exit_code())),
        }

        // ---- the verdict
        let host = host_for(v);
        let advice = collect_advice(&host, &policy, &[]);
        let (mut got, mut want) = (advice.to_json(), v["verdict"]["restart"].clone());
        without_next_steps(&mut got);
        without_next_steps(&mut want);
        assert_eq!(got, want, "{name}: verdict differs");
        assert_eq!(i64::from(advice.exit_code()), v["verdict"]["exit"].as_i64().unwrap(), "{name}: verdict exit code");
        assert_eq!(distinct(host.calls()), expected(&v["verdict_commands"]), "{name}: the verdict asked the host different questions");
    }
}

/// A plan never runs anything that could change the machine: every command it issued is a read.
#[test]
fn no_scenario_ever_runs_a_command_outside_the_read_only_set() {
    let reads: [&str; 14] = [
        "apt-get --simulate",
        "dpkg-query",
        "dpkg --compare-versions",
        "apt-mark showhold",
        "snap list",
        "snap refresh --list",
        "dkms status",
        "systemctl is-active",
        "fwupdmgr get-updates",
        "needrestart -b -r l",
        "lspci",
        "nvidia-smi",
        "virsh -c qemu:///system list --name",
        "docker ps --format",
    ];
    for (name, v) in vectors() {
        for key in ["plan_commands", "verdict_commands"] {
            for cmd in strings(&v[key]) {
                assert!(reads.iter().any(|r| cmd.starts_with(r)), "{name}: {cmd} is not a read-only command");
            }
        }
    }
}

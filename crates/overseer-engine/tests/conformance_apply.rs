//! Conformance of the update run (stage E2) against the frozen golden vectors (see `tests/golden/README.md`).
//!
//! Each vector scripts a host and records what the Python reference did (the reference is removed; the vectors are now
//! the specification): every command in order, the environment of each mutating command, the
//! waits it asked for, its exit code, its error and the summary it writes. Every vector is replayed here through the
//! Rust engine, which must do exactly the same. (The machine's name, the clock, the log path and the tool identity are
//! not part of the contract, so the vectors omit them.)

use overseer_engine::apply::{ApplyInput, run_apply};
use overseer_engine::policy::parse_policy;
use overseer_engine::testing::ScriptedHost;
use overseer_engine::{ApplyOptions, NoControl, Output};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

const VOLATILE: [&str; 6] = ["host", "started", "finished", "log", "tool", "version"];

fn vectors() -> Vec<(String, Value)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden/apply_vectors");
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
    for (cmd, queue) in v["replies"].as_object().unwrap() {
        let outs = queue
            .as_array()
            .unwrap()
            .iter()
            .map(|r| Output {
                code: r["rc"].as_i64().unwrap() as i32,
                stdout: r["stdout"].as_str().unwrap().into(),
                stderr: r["stderr"].as_str().unwrap().into(),
            })
            .collect();
        host = host.on_sequence(cmd, outs);
    }
    for (cmd, rc) in v["mutate_rc"].as_object().unwrap() {
        host = host.exec_on(cmd, vec![(rc.as_i64().unwrap() as i32, "")]);
    }
    host
}

#[test]
fn the_rust_run_does_what_the_reference_does_for_every_scenario() {
    let all = vectors();
    assert!(all.len() >= 70, "the vectors are missing: restore tests/golden/apply_vectors ({} found)", all.len());
    let dir = tempfile::tempdir().unwrap();
    for (name, v) in &all {
        let policy = parse_policy(v["policy"].as_str().unwrap(), "test.policy", v["hostname"].as_str().unwrap())
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let opts = ApplyOptions {
            full: v["options"]["full"].as_bool().unwrap(),
            clean_all_cache: v["options"]["clean_all_cache"].as_bool().unwrap(),
            skip: strings(&v["options"]["skip"]),
            lock_path: dir.path().join(format!("{name}.lock")),
            log_dir: None,
        };
        let host = host_for(v);
        let mut lines = Vec::new();
        let outcome =
            run_apply(ApplyInput { host: &host, policy: &policy, opts: &opts, ctl: &NoControl }, &mut |l| lines.push(l.to_string()));

        assert_eq!(host.events(), strings(&v["events"]), "{name}: the run asked the host different questions, or in a different order");
        let env: BTreeMap<String, Value> = host
            .mutation_env()
            .into_iter()
            .map(|(cmd, pairs)| {
                let value = if pairs.is_empty() {
                    Value::Null
                } else {
                    Value::Object(pairs.into_iter().map(|(k, x)| (k, Value::String(x))).collect())
                };
                (cmd, value)
            })
            .collect();
        let want_env: BTreeMap<String, Value> = v["mutation_env"].as_object().unwrap().clone().into_iter().collect();
        assert_eq!(env, want_env, "{name}: a mutating command ran in a different environment");
        assert_eq!(host.slept(), v["slept"].as_array().unwrap().iter().map(|s| s.as_f64().unwrap()).collect::<Vec<_>>(), "{name}: waits");
        assert_eq!(i64::from(outcome.exit_code), v["exit_code"].as_i64().unwrap(), "{name}: exit code ({:?})", outcome.error);
        assert_eq!(outcome.error.as_deref(), v["error"].as_str(), "{name}: error message");
        let mut summary = outcome.summary.clone();
        for key in VOLATILE {
            summary.as_object_mut().unwrap().remove(key).unwrap_or_else(|| panic!("{name}: no {key}"));
        }
        let mut want = v["summary"].clone();
        without_next_steps(&mut summary);
        without_next_steps(&mut want);
        assert_eq!(summary, want, "{name}: summary differs");
        assert_eq!(host.inhibitions(), 1, "{name}: shutdown and sleep were not blocked for the run");
        assert!(!lines.is_empty(), "{name}: the run said nothing");
    }
}

/// Nothing a run does can reboot or restart anything, whatever the scenario.
#[test]
fn no_scenario_ever_reboots_restarts_or_kills() {
    let forbidden =
        ["reboot", "shutdown", "poweroff", "halt", "systemctl", "kill", "pkill", "killall", "virsh", "docker", "init", "telinit"];
    for (name, v) in vectors() {
        for event in strings(&v["events"]).iter().filter_map(|e| e.strip_prefix("mutate ")) {
            let program = event.split_whitespace().next().unwrap();
            assert!(!forbidden.contains(&program), "{name}: {event}");
        }
    }
}

/// The only mutating commands are the ones the reference ran, whatever the host looks like.
#[test]
fn every_mutating_command_is_one_of_a_closed_set() {
    let allowed = [
        "dpkg --force-confdef --force-confold --configure -a",
        "apt-get -y -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold ",
        "apt-mark hold ",
        "apt-get clean",
        "apt-get autoclean",
        "apt-get check",
        "snap refresh ",
        "snap remove ",
        "fwupdmgr refresh",
        "fwupdmgr update -y --no-reboot-check",
    ];
    for (name, v) in vectors() {
        for event in strings(&v["events"]).iter().filter_map(|e| e.strip_prefix("mutate ")) {
            assert!(allowed.iter().any(|a| event.starts_with(a)), "{name}: {event}");
        }
    }
}

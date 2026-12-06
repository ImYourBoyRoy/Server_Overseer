//! `overseer-engine plan | verdict`: print the plan or the restart verdict as JSON, exactly as the daemon computes
//! them. Read-only and unprivileged-safe (as root it also sees what needrestart and the guests report). It is a
//! diagnostic; it is not part of the install bundle.

use overseer_engine::{Engine, EngineError, PlanOptions, SystemHost, policy::SYSTEM_POLICY};
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: overseer-engine <plan [--safe-upgrade] | verdict> [--policy FILE]\n\
exit status follows update-clean: plan 0/3/10, verdict 0/11/12; 1 a probe failed; 2 usage or policy error\n";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut command, mut policy, mut safe) = (None, SYSTEM_POLICY.to_string(), false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "plan" | "verdict" if command.is_none() => command = Some(a),
            "--safe-upgrade" => safe = true,
            "--policy" => match args.next() {
                Some(p) => policy = p,
                None => return usage(),
            },
            "--version" => {
                println!("overseer-engine {}", overseer_engine::ENGINE_VERSION);
                return ExitCode::SUCCESS;
            }
            _ => return usage(),
        }
    }
    let Some(command) = command else { return usage() };
    if safe && command != "plan" {
        return usage();
    }
    let engine = Engine::new(Arc::new(SystemHost::new()), policy);
    let result = if command == "plan" { engine.plan(&PlanOptions { full: !safe, skip: vec![] }) } else { engine.verdict() };
    match result {
        Ok((doc, code)) => {
            println!("{}", serde_json::to_string_pretty(&doc).expect("a JSON value always serialises"));
            ExitCode::from(code as u8)
        }
        Err(e) => {
            eprintln!("ERROR: {e}");
            ExitCode::from(if matches!(e, EngineError::Policy(_)) { 2 } else { 1 })
        }
    }
}

fn usage() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(2)
}

//! The generated, checked-in snapshot the app imports (`app/src/lib/generated/service-table.json`): the capability table,
//! the action words, the reason sentences and the confirmation phrase. A Rust test regenerates it in memory and fails, with
//! the command to run, if the committed file differs; `pnpm test` loads the same file. So the app cannot ship words the
//! Rust side does not have, and the Rust side cannot change a word without the snapshot (and its review) changing too.

use super::capabilities::{AgentAccess, CapKind, Surface, service_capabilities};
use super::wording::{REASONS, all_actions};
use crate::FEATURES;
use serde_json::{Value, json};

fn surface(s: Surface) -> &'static str {
    match s {
        Surface::Cli => "cli",
        Surface::Mcp => "mcp",
        Surface::App => "app",
    }
}

pub fn snapshot() -> Value {
    let capabilities: Vec<Value> = service_capabilities()
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "kind": match c.kind { CapKind::Read => "read", CapKind::Change => "change", CapKind::Admin => "admin" },
                "op": c.op,
                "action": c.action,
                "cli": c.cli,
                "mcp": c.mcp,
                "app": c.app,
                "agents": match c.agents { AgentAccess::Read => "read", AgentAccess::Ask => "ask", AgentAccess::Never => "never" },
                "class": c.class,
                "since": c.since,
                "phase": c.phase,
                "built": super::capabilities::phase_built(c.phase),
                "summary": c.summary,
                "why_not": c.why_not.iter().map(|(s, why)| json!({ "surface": surface(*s), "why": why })).collect::<Vec<_>>(),
                "params": c.params.iter().map(|p| json!({
                    "name": p.name, "shape": p.shape, "required": p.required, "agent_visible": p.agent_visible, "cli_flag": p.cli_flag,
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let actions: Vec<Value> = all_actions()
        .iter()
        .map(|a| json!({ "action": a.action.wire(), "cli": a.cli, "label": a.label, "effect": a.effect, "done": a.done }))
        .collect();
    let reasons: Vec<Value> = REASONS
        .iter()
        .map(|r| json!({ "id": r.id, "sentence": r.sentence, "short": r.short, "protection": r.protection, "params": r.params }))
        .collect();
    json!({
        "generated_by": "cargo run -p overseer-proto --example dump_service_table (scripts/gen-service-table.sh)",
        "features": FEATURES,
        "capabilities": capabilities,
        "actions": actions,
        "reasons": reasons,
        "confirm": { "restart": "restart {unit} on {host}" },
    })
}

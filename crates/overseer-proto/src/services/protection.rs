//! Protection v2: what may not be done to a unit, and why. The built-in table is keyed on the unit's **stem** (its
//! name without the suffix), so a service, its socket, its timer and its path unit share one entry; matching is ASCII
//! case-insensitive; template instances are looked up by their base; aliases, triggers and dependents are followed.
//! [`resolve_protection`] is pure: the executor reads systemd and hands it the facts.
//!
//! Only protection is decided here. Owner rules and the `guarded` restart are a later phase (S2); until then the
//! lifelines (ssh, tailscaled) are `blocked` exactly as before.

use super::wording::{ReasonCode, sentence_of};
use serde::{Deserialize, Serialize};

/// How strictly a unit is held back. Ordered: a stronger level wins when several rules match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionLevel {
    /// Allowed, but the person must be told what it affects first.
    Warn,
    /// Restart only, with a typed confirmation and a rescue timer. Not produced before S2 (the lifelines stay `blocked`).
    Guarded,
    /// Cannot be controlled from here at all (reads only).
    Blocked,
}

impl ProtectionLevel {
    pub fn word(self) -> &'static str {
        match self {
            ProtectionLevel::Warn => "warn",
            ProtectionLevel::Guarded => "guarded",
            ProtectionLevel::Blocked => "blocked",
        }
    }
}

/// The ports other projects own (`AGENTS.md`, hard rule 6).
pub const RESERVED_PORTS: [u16; 4] = [9105, 9106, 9110, 9292];

/// Why a unit is protected: a level, the stable id of its sentence in the wording table, and the unit it traces to when
/// that is another unit (an alias, a trigger, a dependent) or the port for `reserved_port`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectionNote {
    pub level: ProtectionLevel,
    pub reason: ReasonCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// What the app's daemonless probe list and older callers read: the level and the sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Protection {
    pub level: ProtectionLevel,
    pub text: &'static str,
}

#[derive(Clone, Copy)]
enum Match {
    Exact(&'static str),
    Prefix(&'static str),
    Suffix(&'static str),
    /// The modular libvirt daemons: `virtqemud`, `virtlogd`, ... (`virt*d`).
    VirtD,
}

struct Entry {
    how: Match,
    level: ProtectionLevel,
    reason: ReasonCode,
}

const fn e(how: Match, level: ProtectionLevel, reason: ReasonCode) -> Entry {
    Entry { how, level, reason }
}

use Match::{Exact, Prefix, Suffix, VirtD};
use ProtectionLevel::{Blocked, Warn};
use ReasonCode as R;

/// The built-in table. Order matters only for ties between equal levels (the first listed wins).
const TABLE: &[Entry] = &[
    // Server Overseer itself.
    e(Prefix("overseer"), Blocked, R::Itself),
    // The machine's core: restarted only by a reboot.
    e(Exact("dbus"), Blocked, R::CoreBus),
    e(Exact("dbus-broker"), Blocked, R::CoreBus),
    e(Exact("polkit"), Blocked, R::CorePolkit),
    e(Prefix("systemd-"), Blocked, R::Core),
    e(Prefix("user@"), Blocked, R::CoreUser),
    e(Prefix("user-runtime-dir@"), Blocked, R::CoreUserRuntime),
    e(Prefix("getty@"), Blocked, R::CoreLogin),
    e(Prefix("serial-getty@"), Blocked, R::CoreLogin),
    e(Prefix("container-getty@"), Blocked, R::CoreLogin),
    e(Prefix("autovt@"), Blocked, R::CoreLogin),
    e(Prefix("console-getty"), Blocked, R::CoreLogin),
    e(Prefix("debug-shell"), Blocked, R::CoreLogin),
    e(Prefix("emergency"), Blocked, R::CoreEmergency),
    e(Prefix("rescue"), Blocked, R::CoreRescue),
    // How the host is reached (S2 makes these `guarded`; until then they stay blocked, as they always were).
    e(Exact("ssh"), Blocked, R::Lifeline),
    e(Exact("sshd"), Blocked, R::Lifeline),
    e(Exact("tailscaled"), Blocked, R::LifelineTailscale),
    // Networking (the texts that exist today).
    e(Prefix("networkmanager"), Blocked, R::Network),
    e(Exact("networking"), Blocked, R::Network),
    e(Prefix("wpa_supplicant"), Blocked, R::Network),
    // Out of scope here: firewall, networking, fan control, hardware management.
    e(Exact("ufw"), Blocked, R::OutOfScope),
    e(Exact("nftables"), Blocked, R::OutOfScope),
    e(Exact("netfilter-persistent"), Blocked, R::OutOfScope),
    e(Exact("iptables"), Blocked, R::OutOfScope),
    e(Exact("ip6tables"), Blocked, R::OutOfScope),
    e(Exact("networkd-dispatcher"), Blocked, R::OutOfScope),
    e(Prefix("netplan-"), Blocked, R::OutOfScope),
    e(Prefix("ifup@"), Blocked, R::OutOfScope),
    e(Exact("openipmi"), Blocked, R::OutOfScope),
    e(Exact("ipmievd"), Blocked, R::OutOfScope),
    e(Exact("ipmidrv"), Blocked, R::OutOfScope),
    e(Suffix("fan-controller"), Blocked, R::FanController),
    e(Exact("libvirt-guests"), Blocked, R::VmGuests),
    // Allowed, but a person is told first.
    e(Exact("docker"), Warn, R::WarnDocker),
    e(Exact("containerd"), Warn, R::WarnContainerd),
    e(Exact("libvirtd"), Warn, R::WarnLibvirtd),
    e(VirtD, Warn, R::WarnLibvirtd),
    e(Exact("smbd"), Warn, R::WarnSmbd),
    e(Exact("nmbd"), Warn, R::WarnNmbd),
    e(Exact("ollama"), Warn, R::WarnOllama),
    e(Exact("nvidia-persistenced"), Warn, R::WarnNvidia),
];

/// The unit types systemd has; a name ending in one of them has that suffix removed to give its stem.
const SUFFIXES: [&str; 11] =
    [".service", ".timer", ".socket", ".path", ".target", ".mount", ".slice", ".scope", ".device", ".swap", ".automount"];

/// The lowercased name without its unit-type suffix (`SSH.service` is `ssh`).
pub fn stem_of(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for s in SUFFIXES {
        if let Some(stem) = lower.strip_suffix(s) {
            return stem.to_string();
        }
    }
    lower
}

/// The strings a stem is looked up as: itself and, for a template instance (`ssh@x`), its base with and without the `@`
/// (`ssh@`, `ssh`), so `ssh@x.service` is protected as `ssh`. No legitimate service is called `ssh@x`.
fn candidates(stem: &str) -> Vec<String> {
    let mut out = vec![stem.to_string()];
    if let Some(at) = stem.find('@') {
        out.push(stem[..=at].to_string());
        if at > 0 {
            out.push(stem[..at].to_string());
        }
    }
    out
}

fn entry_matches(entry: &Entry, c: &str) -> bool {
    match entry.how {
        Exact(x) => c == x,
        Prefix(p) => c.starts_with(p),
        Suffix(s) => c.ends_with(s),
        VirtD => c.starts_with("virt") && c.ends_with('d') && c.len() > 5,
    }
}

fn table_note(name: &str) -> Option<ProtectionNote> {
    let stem = stem_of(name);
    let cands = candidates(&stem);
    let mut best: Option<&Entry> = None;
    for entry in TABLE {
        if cands.iter().any(|c| entry_matches(entry, c)) && best.is_none_or(|b| entry.level > b.level) {
            best = Some(entry);
        }
    }
    best.map(|b| ProtectionNote { level: b.level, reason: b.reason, via: None })
}

/// Whether the name is a container runtime (docker, containerd, podman): these stay a warning even when they publish a
/// reserved port, because blocking them would make Docker unmanageable on a host that publishes one.
pub fn is_container_runtime(name: &str) -> bool {
    candidates(&stem_of(name)).iter().any(|c| matches!(c.as_str(), "docker" | "containerd" | "podman"))
}

/// The built-in table alone, by the requested name (no systemd facts). What the app's daemonless list and the unit rows
/// use as the quick answer.
pub fn protection_by_name(name: &str) -> Option<ProtectionNote> {
    table_note(name)
}

/// The legacy shape (level plus sentence) for callers that have only a name.
pub fn protection(unit: &str) -> Option<Protection> {
    table_note(unit).map(|n| Protection { level: n.level, text: sentence_of(n.reason) })
}

/// A unit's relationships and listeners, as the executor read them from systemd and `/proc`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnitFacts {
    /// The canonical `Id`, which the verb is later run on.
    pub id: String,
    /// Every name (`Names`): aliases included.
    pub names: Vec<String>,
    pub triggers: Vec<String>,
    pub triggered_by: Vec<String>,
    /// The units that would be stopped or restarted along with this one (stop-like verbs only); `None` when not asked.
    pub dependents: Option<Dependents>,
    /// Reserved ports (`RESERVED_PORTS`) a process in this unit's cgroup listens on.
    pub reserved_ports: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dependents {
    pub units: Vec<String>,
    /// False when the search hit its bound: it then fails closed.
    pub complete: bool,
}

/// What this host's own rules add. Owner rules (`services.protect`) arrive with S2.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostRules {
    /// The fleet policy's `require-service` units.
    pub require_services: Vec<String>,
}

/// The strongest protection that applies to a request, or `None`. The checks, all together (the strongest level wins, ties
/// go to the first reason found): the requested name; the canonical `Id` and every alias; one hop of triggers; the
/// dependents that a stop would take down; the reserved-port net; the fleet policy's required services.
pub fn resolve_protection(request_name: &str, facts: &UnitFacts, rules: &HostRules) -> Option<ProtectionNote> {
    let mut found: Vec<ProtectionNote> = Vec::new();
    if let Some(n) = table_note(request_name) {
        found.push(n);
    }
    for other in std::iter::once(&facts.id).chain(facts.names.iter()).filter(|n| !n.is_empty()) {
        if let Some(n) = table_note(other) {
            // The sentence is the entry's own; `via` says which name it came from.
            found.push(ProtectionNote { level: n.level, reason: ReasonCode::ViaAlias, via: Some(other.clone()) });
        }
    }
    for t in facts.triggers.iter().chain(facts.triggered_by.iter()) {
        if let Some(n) = table_note(t).filter(|n| n.level >= ProtectionLevel::Guarded) {
            found.push(ProtectionNote { level: n.level, reason: ReasonCode::ViaTrigger, via: Some(t.clone()) });
        }
    }
    if let Some(d) = &facts.dependents {
        for u in &d.units {
            if let Some(n) = table_note(u).filter(|n| n.level >= ProtectionLevel::Guarded) {
                found.push(ProtectionNote { level: n.level, reason: ReasonCode::ViaDependents, via: Some(u.clone()) });
            }
        }
        if !d.complete {
            found.push(ProtectionNote { level: ProtectionLevel::Blocked, reason: ReasonCode::ViaDependentsLimit, via: None });
        }
    }
    if let Some(port) = facts.reserved_ports.first() {
        let runtime = std::iter::once(request_name).chain(facts.names.iter().map(String::as_str)).any(is_container_runtime);
        let level = if runtime { ProtectionLevel::Warn } else { ProtectionLevel::Blocked };
        let note = ProtectionNote { level, reason: ReasonCode::ReservedPort, via: Some(port.to_string()) };
        if runtime {
            // A runtime's own warning is replaced by the one that names the port.
            found.retain(|n| n.level != ProtectionLevel::Warn);
            found.insert(0, note);
        } else {
            found.push(note);
        }
    }
    if rules.require_services.iter().any(|r| {
        r.eq_ignore_ascii_case(request_name) || r.eq_ignore_ascii_case(&facts.id) || facts.names.iter().any(|n| r.eq_ignore_ascii_case(n))
    }) {
        found.push(ProtectionNote { level: ProtectionLevel::Warn, reason: ReasonCode::RequiredService, via: None });
    }
    let mut best: Option<ProtectionNote> = None;
    for n in found {
        if best.as_ref().is_none_or(|b| n.level > b.level) {
            best = Some(n);
        }
    }
    best
}

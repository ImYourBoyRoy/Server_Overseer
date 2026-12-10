//! Protection v2: what may not be done to a unit, and why. The built-in table is keyed on the unit's **stem** (its
//! name without the suffix), so a service, its socket, its timer and its path unit share one entry; matching is ASCII
//! case-insensitive; template instances are looked up by their base; aliases, triggers and dependents are followed.
//! [`resolve_protection`] is pure: the executor reads systemd and hands it the facts.
//!
//! Only protection is decided here. Three levels: `blocked` (reads only), `guarded` (the lifelines ssh and tailscaled, and
//! whatever the owner marks so: a restart is allowed with a preflight and a rescue timer, everything else is refused) and
//! `warn` (allowed, the person is told first). The owner extends protection per host (`HostRules::protect`) and can only
//! add to the built-in table, never remove from it.

use super::wording::{ReasonCode, sentence_of};
use crate::policy::ProtectRule;
use serde::{Deserialize, Serialize};

/// How strictly a unit is held back. Ordered: a stronger level wins when several rules match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionLevel {
    /// Allowed, but the person must be told what it affects first.
    Warn,
    /// A restart is allowed, with a preflight, a rescue timer that starts the unit again if it does not come back, and the
    /// person's explicit confirmation; start, reload and clearing a failure are allowed; stop, enable, disable and edits are not.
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
use ProtectionLevel::{Blocked, Guarded, Warn};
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
    // How the host is reached: a guarded restart only (owner decision 2026-12-10). A template instance (`ssh@x`) is not the
    // lifeline itself, and no legitimate service is called that, so it stays fully blocked (the stronger level wins).
    e(Exact("ssh"), Guarded, R::Lifeline),
    e(Exact("sshd"), Guarded, R::Lifeline),
    e(Exact("tailscaled"), Guarded, R::LifelineTailscale),
    e(Prefix("ssh@"), Blocked, R::Lifeline),
    e(Prefix("sshd@"), Blocked, R::Lifeline),
    e(Prefix("tailscaled@"), Blocked, R::LifelineTailscale),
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

/// What this host's own rules add.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostRules {
    /// The fleet policy's `require-service` units.
    pub require_services: Vec<String>,
    /// The owner's protection rules (`Policy.services.protect`). They only add protection or raise a level.
    pub protect: Vec<ProtectRule>,
}

impl HostRules {
    /// Whether the fleet policy requires this unit (by the requested name, the canonical `Id` or any alias).
    pub fn requires(&self, request_name: &str, facts: &UnitFacts) -> bool {
        self.require_services.iter().any(|r| {
            r.eq_ignore_ascii_case(request_name)
                || r.eq_ignore_ascii_case(&facts.id)
                || facts.names.iter().any(|n| r.eq_ignore_ascii_case(n))
        })
    }
}

/// The word an owner rule shows when it has no `why`.
pub const OWNER_DEFAULT_WHY: &str = "the owner of this host chose to protect it";

/// Glob match with `*` for any run of characters (including none); everything else literal. Both sides lowercase.
fn glob(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !text.starts_with(first) || text.len() < first.len() + last.len() || !text.ends_with(last) {
        return false;
    }
    let mut at = first.len();
    let end = text.len() - last.len();
    for mid in &parts[1..parts.len() - 1] {
        match text[at..end].find(mid) {
            Some(i) => at += i + mid.len(),
            None => return false,
        }
    }
    true
}

const KIND_SUFFIXES: [&str; 4] = [".service", ".timer", ".socket", ".path"];

/// Does an owner rule's pattern cover this unit name? A pattern that ends in a kind (`net-*.service`) is matched against
/// the whole name (and, for an instance, its template `net@.service`); any other pattern (`net-*`) is matched against the
/// stem and so covers the service, its socket, its timer and its path unit. ASCII case-insensitive.
pub fn rule_matches(pattern: &str, name: &str) -> bool {
    let pat = pattern.to_ascii_lowercase();
    let lower = name.to_ascii_lowercase();
    if KIND_SUFFIXES.iter().any(|k| pat.ends_with(k)) {
        let mut names = vec![lower.clone()];
        if let (Some(at), Some(dot)) = (lower.find('@'), lower.rfind('.'))
            && at < dot
        {
            names.push(format!("{}{}", &lower[..=at], &lower[dot..]));
        }
        names.iter().any(|n| glob(&pat, n))
    } else {
        candidates(&stem_of(&lower)).iter().any(|c| glob(&pat, c))
    }
}

/// The strongest owner rule that covers any of these names, as a note whose `via` is the owner's own sentence.
fn owner_note<'a>(rules: &[ProtectRule], names: impl Iterator<Item = &'a str> + Clone) -> Option<ProtectionNote> {
    let mut best: Option<&ProtectRule> = None;
    for rule in rules {
        if names.clone().any(|n| rule_matches(&rule.pattern, n)) && best.is_none_or(|b| rule.level > b.level) {
            best = Some(rule);
        }
    }
    best.map(|r| ProtectionNote {
        level: r.level,
        reason: ReasonCode::Owner,
        via: Some(match r.why.trim().trim_end_matches('.').trim() {
            "" => OWNER_DEFAULT_WHY.to_string(),
            why => why.to_string(),
        }),
    })
}

/// The strongest protection that applies to a request, or `None`. The checks, all together (the strongest level wins, ties go
/// to the first reason found): the requested name; the canonical `Id` and every alias; one hop of triggers; the
/// dependents that a stop would take down; the reserved-port net; the owner's rules; the fleet policy's required services.
///
/// A trigger or a dependent that is protected makes this unit `blocked`, never `guarded`: restarting `cups` because `ssh`
/// depends on it is not the guarded restart of `ssh` itself. An alias is the same unit, so it keeps the level.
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
    // A unit's own family (ssh.service with ssh.socket, sshd.service as its alias) is not "another" unit: restarting ssh.service
    // while its socket stays is exactly what the guarded restart is for, so the family never blocks itself.
    let own: Vec<String> = std::iter::once(request_name)
        .chain(std::iter::once(facts.id.as_str()))
        .chain(facts.names.iter().map(String::as_str))
        .filter(|n| !n.is_empty())
        .map(|n| stem_of(n).to_ascii_lowercase())
        .collect();
    let family = |u: &str| own.iter().any(|s| *s == stem_of(u).to_ascii_lowercase());
    for t in facts.triggers.iter().chain(facts.triggered_by.iter()).filter(|t| !family(t)) {
        if table_note(t).is_some_and(|n| n.level >= ProtectionLevel::Guarded) {
            found.push(ProtectionNote { level: ProtectionLevel::Blocked, reason: ReasonCode::ViaTrigger, via: Some(t.clone()) });
        }
    }
    if let Some(d) = &facts.dependents {
        for u in d.units.iter().filter(|u| !family(u)) {
            if table_note(u).is_some_and(|n| n.level >= ProtectionLevel::Guarded) {
                found.push(ProtectionNote { level: ProtectionLevel::Blocked, reason: ReasonCode::ViaDependents, via: Some(u.clone()) });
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
    let all_names = || {
        std::iter::once(request_name)
            .chain(std::iter::once(facts.id.as_str()))
            .chain(facts.names.iter().map(String::as_str))
            .filter(|n| !n.is_empty())
    };
    if let Some(n) = owner_note(&rules.protect, all_names()) {
        found.push(n);
    }
    if rules.requires(request_name, facts) {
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

//! The unit list's rows and the filter the CLI, MCP and app all apply the same way (golden vectors pin it).

use super::protection::ProtectionNote;
use crate::ServiceAction;
use serde::{Deserialize, Serialize};

/// The four kinds that can be started and stopped. Targets, mounts, slices, scopes and devices are not listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitKind {
    Service,
    Timer,
    Socket,
    Path,
}

impl UnitKind {
    pub const ALL: [UnitKind; 4] = [UnitKind::Service, UnitKind::Timer, UnitKind::Socket, UnitKind::Path];

    pub fn suffix(self) -> &'static str {
        match self {
            UnitKind::Service => ".service",
            UnitKind::Timer => ".timer",
            UnitKind::Socket => ".socket",
            UnitKind::Path => ".path",
        }
    }

    pub fn word(self) -> &'static str {
        &self.suffix()[1..]
    }

    pub fn from_name(name: &str) -> Option<UnitKind> {
        Self::ALL.into_iter().find(|k| name.ends_with(k.suffix()))
    }
}

/// The list filters, exactly as the app's chips define them: running is active with sub `running`; active is active;
/// failed is failed; inactive (CLI word `stopped`) is inactive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateFilter {
    #[default]
    All,
    Running,
    Active,
    Failed,
    Inactive,
}

impl StateFilter {
    pub fn word(self) -> &'static str {
        match self {
            StateFilter::All => "all",
            StateFilter::Running => "running",
            StateFilter::Active => "active",
            StateFilter::Failed => "failed",
            StateFilter::Inactive => "inactive",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnableFilter {
    Enabled,
    Disabled,
    Masked,
    Static,
}

impl EnableFilter {
    pub fn word(self) -> &'static str {
        match self {
            EnableFilter::Enabled => "enabled",
            EnableFilter::Disabled => "disabled",
            EnableFilter::Masked => "masked",
            EnableFilter::Static => "static",
        }
    }
}

/// Every field is optional; the default lists everything (the newest 500 rows).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UnitFilter {
    /// Empty means all four kinds.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<UnitKind>,
    #[serde(skip_serializing_if = "is_all")]
    pub state: StateFilter,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enablement: Option<EnableFilter>,
    /// Case-insensitive ASCII substring of the name or the description.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub query: String,
    /// Only units the restart verdict lists (this also reads the verdict).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_restart: bool,
    /// Fill `UnitRow.needs_restart` without filtering (reads the verdict; the app sets it).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub restart_flags: bool,
    /// Only units with this tool's override.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub overridden: bool,
    /// Only units with a protection note.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub protected: bool,
    /// 0 means the default (500); at most 1500.
    #[serde(skip_serializing_if = "is_zero")]
    pub limit: u16,
}

fn is_all(s: &StateFilter) -> bool {
    *s == StateFilter::All
}

fn is_zero(n: &u16) -> bool {
    *n == 0
}

/// One row of the list. About 330 bytes serialised; the executor stops at 1,500 rows or 700 KB.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitRow {
    pub name: String,
    pub kind: UnitKind,
    /// `loaded`, `masked`, `not-found` or `error`.
    pub load: String,
    pub active: String,
    pub sub: String,
    /// systemd's `UnitFileState`: `enabled`, `disabled`, `masked`, `static`, `indirect`, `generated`, `transient`, `alias`, ...
    pub enablement: String,
    /// At most 120 characters, control characters removed.
    pub description: String,
    /// Unix seconds it last became active.
    pub since: Option<u64>,
    pub main_pid: Option<u32>,
    pub memory_bytes: Option<u64>,
    pub cpu_secs: Option<u64>,
    /// The unit file path, at most 160 characters; empty when generated or temporary.
    pub fragment: String,
    pub has_override: bool,
    pub other_dropins: bool,
    pub failed: bool,
    /// systemd's `Result` word when failed (`exit-code`, `timeout`, `signal` ...).
    pub result: String,
    /// `None`: not asked, or the verdict could not be read (a note says which).
    pub needs_restart: Option<bool>,
    pub template: bool,
    pub transient: bool,
    pub protection: Option<ProtectionNote>,
    /// What the host would accept for this unit by name, alias and trigger. The check at run time is stricter
    /// (dependents and reserved ports), so a listed action can still be refused with a sentence.
    pub allowed: Vec<ServiceAction>,
}

impl UnitFilter {
    /// Does this row pass? `limit` is not applied here (the executor cuts the list). The app's instant client-side
    /// filter is the same function in TypeScript, held equal by `tests/golden/service_filter.json`.
    pub fn matches(&self, row: &UnitRow) -> bool {
        if !self.kinds.is_empty() && !self.kinds.contains(&row.kind) {
            return false;
        }
        let state_ok = match self.state {
            StateFilter::All => true,
            StateFilter::Running => row.active == "active" && row.sub == "running",
            StateFilter::Active => row.active == "active",
            StateFilter::Failed => row.active == "failed",
            StateFilter::Inactive => row.active == "inactive",
        };
        if !state_ok {
            return false;
        }
        if let Some(e) = self.enablement {
            let ok = match e {
                EnableFilter::Enabled => row.enablement == "enabled" || row.enablement == "enabled-runtime",
                other => row.enablement == other.word(),
            };
            if !ok {
                return false;
            }
        }
        if !self.query.is_empty() {
            let q = self.query.to_ascii_lowercase();
            if !row.name.to_ascii_lowercase().contains(&q) && !row.description.to_ascii_lowercase().contains(&q) {
                return false;
            }
        }
        if self.needs_restart && row.needs_restart != Some(true) {
            return false;
        }
        if self.overridden && !row.has_override {
            return false;
        }
        if self.protected && row.protection.is_none() {
            return false;
        }
        true
    }

    /// Whether the restart verdict has to be read for this request.
    pub fn wants_restart_flags(&self) -> bool {
        self.needs_restart || self.restart_flags
    }

    /// Enum words only, never the `query` text: this feeds the audit line.
    pub fn describe(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.state != StateFilter::All {
            parts.push(self.state.word().into());
        }
        parts.extend(self.kinds.iter().map(|k| k.word().to_string()));
        if let Some(e) = self.enablement {
            parts.push(e.word().into());
        }
        if !self.query.is_empty() {
            parts.push("search".into());
        }
        for (on, word) in [(self.needs_restart, "needs restart"), (self.overridden, "overridden"), (self.protected, "protected")] {
            if on {
                parts.push(word.into());
            }
        }
        if parts.is_empty() { "list units".into() } else { format!("list units ({})", parts.join(", ")) }
    }
}

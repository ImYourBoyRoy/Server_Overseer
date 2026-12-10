//! The service manager's one vocabulary (`docs/SERVICES_MANAGER.md`): the capability table, the wording table, the
//! protection table and its resolution, and the unit filter. The executor, the CLI, the MCP server and (through a
//! generated, checked-in snapshot) the app all read these, so a word or a rule is written once.
//!
//! No I/O lives here: the executor reads `systemctl` and hands the facts to [`resolve_protection`] and
//! [`action_state`], which are pure.

mod capabilities;
mod filter;
mod protection;
mod resolve;
mod snapshot;
mod wording;

pub use capabilities::{AgentAccess, CapKind, Capability, Param, Surface, capability_op, is_service_op, phase_built, service_capabilities};
pub use filter::{EnableFilter, StateFilter, UnitFilter, UnitKind, UnitRow};
pub use protection::{
    Dependents, HostRules, Protection, ProtectionLevel, ProtectionNote, RESERVED_PORTS, UnitFacts, is_container_runtime, protection,
    protection_by_name, resolve_protection, stem_of,
};
pub use resolve::{ActionKey, ActionState, Confirm, PolicyNote, Structure, action_state, allowed_actions};
pub use snapshot::snapshot;
pub use wording::{
    ActionWords, Params, REASONS, ReasonCode, ReasonWords, action_words, all_actions, confirm_phrase, reason_words, refusal, refusal_for,
    render, sentence_of,
};

/// What this build of the daemon can do, as `StatusInfo.features` reports it. A newer client reads this before it relies
/// on an operation; an older daemon does not list the newer entries.
///
/// * `schedule-preview/1`: `ScheduleDryRun`.
/// * `services/1` (S0): `ListUnits`, `ReadJournal`, the extended `UnitInfo` fields, `.socket` and `.path` names.
/// * `services/2` (S1): the new `ServiceAction` variants, protection v2 (aliases, triggers, dependents, reserved ports),
///   the unified restart pipeline.
pub const FEATURES: &[&str] = &["schedule-preview/1", "services/1", "services/2"];

/// The listing limits of `ListUnits` (section 4.2 of the design).
pub const LIST_DEFAULT: usize = 500;
pub const LIST_MAX: usize = 1500;
/// Rows stop at this many bytes of serialised JSON, well under the frame limit.
pub const LIST_MAX_BYTES: usize = 700 * 1024;
/// The journal limits of `ReadJournal`.
pub const JOURNAL_DEFAULT_LINES: u16 = 50;
pub const JOURNAL_MAX_LINES: u16 = 200;
pub const JOURNAL_LINE_CHARS: usize = 500;
pub const JOURNAL_MAX_BYTES: usize = 64 * 1024;

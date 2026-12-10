//! What may be done to one unit right now: the one function the executor enforces and the screens, the CLI and the
//! gateway read, so what a screen offers and what the host accepts cannot differ.

use super::protection::{ProtectionLevel, ProtectionNote};
use super::wording::ReasonCode;
use crate::ServiceAction;
use crate::approvals::Class;
use serde::{Deserialize, Serialize};

/// The nine control actions plus the two override edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKey {
    Start,
    Stop,
    Restart,
    Reload,
    ResetFailed,
    Enable,
    EnableNow,
    Disable,
    DisableNow,
    OverrideSet,
    OverrideRemove,
}

impl ActionKey {
    pub const ALL: [ActionKey; 11] = [
        ActionKey::Start,
        ActionKey::Stop,
        ActionKey::Restart,
        ActionKey::Reload,
        ActionKey::ResetFailed,
        ActionKey::Enable,
        ActionKey::EnableNow,
        ActionKey::Disable,
        ActionKey::DisableNow,
        ActionKey::OverrideSet,
        ActionKey::OverrideRemove,
    ];

    pub fn control(self) -> Option<ServiceAction> {
        Some(match self {
            ActionKey::Start => ServiceAction::Start,
            ActionKey::Stop => ServiceAction::Stop,
            ActionKey::Restart => ServiceAction::Restart,
            ActionKey::Reload => ServiceAction::Reload,
            ActionKey::ResetFailed => ServiceAction::ResetFailed,
            ActionKey::Enable => ServiceAction::Enable,
            ActionKey::EnableNow => ServiceAction::EnableNow,
            ActionKey::Disable => ServiceAction::Disable,
            ActionKey::DisableNow => ServiceAction::DisableNow,
            ActionKey::OverrideSet | ActionKey::OverrideRemove => return None,
        })
    }
}

impl From<ServiceAction> for ActionKey {
    fn from(a: ServiceAction) -> Self {
        match a {
            ServiceAction::Start => ActionKey::Start,
            ServiceAction::Stop => ActionKey::Stop,
            ServiceAction::Restart => ActionKey::Restart,
            ServiceAction::Reload => ActionKey::Reload,
            ServiceAction::ResetFailed => ActionKey::ResetFailed,
            ServiceAction::Enable => ActionKey::Enable,
            ServiceAction::EnableNow => ActionKey::EnableNow,
            ServiceAction::Disable => ActionKey::Disable,
            ServiceAction::DisableNow => ActionKey::DisableNow,
        }
    }
}

/// Whether the action needs a typed confirmation. Only `none` is produced before S2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Confirm {
    #[default]
    None,
    Phrase,
}

/// One action on one unit: allowed or why not, the approval class, and whether a phrase is needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionState {
    pub action: ActionKey,
    pub allowed: bool,
    pub class: Class,
    pub confirm: Confirm,
    /// Why not allowed, or why it needs care.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<ReasonCode>,
    /// The protected unit (or port) the reason traces to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// A note about the host's own rules for this unit (for example `required_service`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyNote {
    pub reason: ReasonCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// What systemd says about the unit's shape, for the structural refusals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Structure {
    /// `LoadState`: `loaded`, `masked`, `not-found`, `error`.
    pub load: String,
    pub unit_file_state: String,
    pub transient: bool,
    pub can_reload: bool,
    /// The name is a template (`name@.service`): name an instance instead.
    pub template: bool,
}

fn refuse(action: ActionKey, reason: ReasonCode, via: Option<String>) -> ActionState {
    ActionState { action, allowed: false, class: Class::Restart, confirm: Confirm::None, reason: Some(reason), via }
}

/// Decide one action. Protection comes first (a blocked unit is read-only for every action, an override included), then
/// the structural refusals. A `warn` unit is allowed and carries its sentence so a surface shows it first.
///
/// Class: before S2 every service action is `restart`, as it always was; the tighter classes come with S2.
pub fn action_state(structure: &Structure, protection: Option<&ProtectionNote>, action: ActionKey) -> ActionState {
    if structure.load == "not-found" {
        return refuse(action, ReasonCode::NoSuchUnit, None);
    }
    if let Some(p) = protection
        && p.level >= ProtectionLevel::Guarded
    {
        // `guarded` (restart with a typed phrase) is S2: until then it is as closed as `blocked`.
        return refuse(action, p.reason, p.via.clone());
    }
    let masked = structure.load == "masked" || structure.unit_file_state == "masked";
    let static_unit = structure.unit_file_state == "static";
    let refused = match action {
        _ if structure.template => Some(ReasonCode::Template),
        ActionKey::Start | ActionKey::Restart | ActionKey::Reload | ActionKey::Enable | ActionKey::EnableNow if masked => {
            Some(ReasonCode::Masked)
        }
        ActionKey::Reload if !structure.can_reload => Some(ReasonCode::CannotReload),
        ActionKey::Enable | ActionKey::EnableNow | ActionKey::Disable | ActionKey::DisableNow if structure.transient => {
            Some(ReasonCode::Transient)
        }
        ActionKey::OverrideSet | ActionKey::OverrideRemove if structure.transient => Some(ReasonCode::Transient),
        ActionKey::Enable | ActionKey::EnableNow | ActionKey::Disable | ActionKey::DisableNow if static_unit => Some(ReasonCode::Static),
        _ => None,
    };
    if let Some(reason) = refused {
        return refuse(action, reason, None);
    }
    ActionState {
        action,
        allowed: true,
        class: Class::Restart,
        confirm: Confirm::None,
        reason: protection.map(|p| p.reason),
        via: protection.and_then(|p| p.via.clone()),
    }
}

/// The control actions the host would accept for this unit.
pub fn allowed_actions(structure: &Structure, protection: Option<&ProtectionNote>) -> Vec<ServiceAction> {
    ServiceAction::ALL.into_iter().filter(|a| action_state(structure, protection, ActionKey::from(*a)).allowed).collect()
}

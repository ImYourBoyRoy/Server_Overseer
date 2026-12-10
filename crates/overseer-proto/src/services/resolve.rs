//! What may be done to one unit right now: the one function the executor enforces and the screens, the CLI and the
//! gateway read, so what a screen offers and what the host accepts cannot differ.

use super::protection::{ProtectionLevel, ProtectionNote, protection_by_name};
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

/// Whether the person must confirm explicitly before the action runs: a plain dialog in the app, `--yes` (or a yes at the
/// prompt) on the command line, a person's approval for an agent's request. Never a typed phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Confirm {
    #[default]
    None,
    Explicit,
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
    ActionState { action, allowed: false, class: Class::Critical, confirm: Confirm::None, reason: Some(reason), via }
}

/// What a guarded unit (a lifeline, or one the owner marked) still allows: starting it, reloading it, clearing a failure, and the
/// guarded restart. Stop, enable, disable, their `--now` forms and every edit stay refused.
pub fn guarded_allows(action: ActionKey) -> bool {
    matches!(action, ActionKey::Start | ActionKey::Restart | ActionKey::Reload | ActionKey::ResetFailed)
}

/// The approval class of an action, by the unit's protection level and whether the fleet policy requires it:
/// `restart` (start, restart, reload, reset-failed of an ordinary unit, and start, reload, reset-failed of a careful or
/// guarded one), `service` (stop, enable, disable and their `--now` forms of an ordinary unit) and `critical` (a restart
/// or stop of a careful or guarded unit, every action on a unit the update rules require, every override edit). `critical`
/// has no auto mode.
pub fn class_for(action: ActionKey, level: Option<ProtectionLevel>, required: bool) -> Class {
    if required || level == Some(ProtectionLevel::Blocked) {
        return Class::Critical;
    }
    match action {
        ActionKey::OverrideSet | ActionKey::OverrideRemove => Class::Critical,
        ActionKey::Start | ActionKey::Reload | ActionKey::ResetFailed => Class::Restart,
        ActionKey::Restart => {
            if level.is_some() {
                Class::Critical
            } else {
                Class::Restart
            }
        }
        ActionKey::Stop | ActionKey::Enable | ActionKey::EnableNow | ActionKey::Disable | ActionKey::DisableNow => {
            if level.is_some() {
                Class::Critical
            } else {
                Class::Service
            }
        }
    }
}

/// The lower bound an agent's request is filed in, from the unit's name alone (the built-in table). The host knows more
/// (aliases, owner rules, required services); the gateway files in the stricter of the two.
pub fn class_by_name(unit: &str, action: ActionKey) -> Class {
    class_for(action, protection_by_name(unit).map(|n| n.level), false)
}

/// Decide one action. Protection comes first (a blocked unit is read-only for every action, an override included; a guarded
/// unit allows only [`guarded_allows`]), then the structural refusals. A `warn` unit is allowed and carries its sentence so a
/// surface shows it first; a guarded restart carries the `guarded_restart` care sentence. `required` is whether the fleet policy
/// requires the unit to be running.
pub fn action_state(structure: &Structure, protection: Option<&ProtectionNote>, action: ActionKey, required: bool) -> ActionState {
    if structure.load == "not-found" {
        return refuse(action, ReasonCode::NoSuchUnit, None);
    }
    let level = protection.map(|p| p.level);
    if let Some(p) = protection
        && (p.level == ProtectionLevel::Blocked || (p.level == ProtectionLevel::Guarded && !guarded_allows(action)))
    {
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
    let class = class_for(action, level, required);
    let guarded_restart = level == Some(ProtectionLevel::Guarded) && action == ActionKey::Restart;
    let (reason, via) = if guarded_restart {
        (Some(ReasonCode::GuardedRestart), None)
    } else if level == Some(ProtectionLevel::Guarded) {
        (None, None) // starting, reloading or clearing a lifeline needs no warning
    } else if let Some(p) = protection {
        (Some(p.reason), p.via.clone())
    } else if required {
        (Some(ReasonCode::RequiredService), None)
    } else {
        (None, None)
    };
    ActionState {
        action,
        allowed: true,
        class,
        confirm: if class == Class::Critical { Confirm::Explicit } else { Confirm::None },
        reason,
        via,
    }
}

/// The control actions the host would accept for this unit.
pub fn allowed_actions(structure: &Structure, protection: Option<&ProtectionNote>, required: bool) -> Vec<ServiceAction> {
    ServiceAction::ALL.into_iter().filter(|a| action_state(structure, protection, ActionKey::from(*a), required).allowed).collect()
}

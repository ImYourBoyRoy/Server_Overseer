//! The wording table: every sentence a person or an agent reads about a service action, written once. Sentences that
//! existed before the service manager are kept word for word. A row of the unit list carries a [`ReasonCode`], not the
//! sentence, so a list of 1,500 units stays small and every client renders the same text from the same table.

use crate::ServiceAction;
use serde::{Deserialize, Serialize};

/// The stable id of a sentence. An id a client does not know (from a newer daemon) deserialises as `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    #[serde(rename = "self")]
    Itself,
    Core,
    CoreBus,
    CorePolkit,
    CoreUser,
    CoreUserRuntime,
    CoreLogin,
    CoreEmergency,
    CoreRescue,
    Network,
    OutOfScope,
    FanController,
    VmGuests,
    Lifeline,
    LifelineTailscale,
    WarnDocker,
    WarnContainerd,
    WarnLibvirtd,
    WarnSmbd,
    WarnNmbd,
    WarnOllama,
    WarnNvidia,
    RequiredService,
    ReservedPort,
    ViaAlias,
    ViaTrigger,
    ViaDependents,
    ViaDependentsLimit,
    /// The owner's own rule for this host (`Policy.services.protect`); its sentence is the rule's `why`, carried as `via`.
    Owner,
    // Reasons that stand alone (no protection):
    /// The care sentence of a guarded restart (the lifelines, and units the owner marked `guarded`): what it may cost and how
    /// it recovers. There is no typed phrase: the person confirms in a plain dialog or with `--yes`.
    GuardedRestart,
    PreflightFailed,
    GuardFailed,
    NoSuchUnit,
    Masked,
    Template,
    Transient,
    Static,
    CannotReload,
    JobRunning,
    QueueHeld,
    RunLocked,
    BusyRule,
    ForeignDropin,
    Collateral,
    OldDaemon,
    /// A code from a newer daemon this client does not know.
    #[serde(other)]
    Unknown,
}

pub struct ReasonWords {
    pub code: ReasonCode,
    /// The wire id.
    pub id: &'static str,
    /// The sentence, with `{name}` placeholders.
    pub sentence: &'static str,
    /// The short form for a list's notes column.
    pub short: &'static str,
    /// True when the sentence is a protection reason: a refusal is then `"{unit} cannot be controlled from here. {sentence}"`.
    pub protection: bool,
    /// The parameters the sentence needs (checked against the code that fills them).
    pub params: &'static [&'static str],
}

const fn w(
    code: ReasonCode,
    id: &'static str,
    sentence: &'static str,
    short: &'static str,
    protection: bool,
    params: &'static [&'static str],
) -> ReasonWords {
    ReasonWords { code, id, sentence, short, protection, params }
}

use ReasonCode as R;

/// Every reason, in the order the snapshot lists them.
pub const REASONS: &[ReasonWords] = &[
    w(R::Itself, "self", "This is Server Overseer itself.", "protected: Server Overseer", true, &[]),
    w(R::Core, "core", "A core systemd service: it is restarted only by a reboot.", "protected: core service", true, &[]),
    w(R::CoreBus, "core_bus", "The system message bus: stopping it breaks the machine until a reboot.", "protected: system bus", true, &[]),
    w(R::CorePolkit, "core_polkit", "Authorisation for system services.", "protected: authorisation", true, &[]),
    w(R::CoreUser, "core_user", "A logged-in user's session manager.", "protected: user session", true, &[]),
    w(R::CoreUserRuntime, "core_user_runtime", "A logged-in user's session.", "protected: user session", true, &[]),
    w(R::CoreLogin, "core_login", "A login console.", "protected: login console", true, &[]),
    w(R::CoreEmergency, "core_emergency", "Emergency mode.", "protected: emergency mode", true, &[]),
    w(R::CoreRescue, "core_rescue", "Rescue mode.", "protected: rescue mode", true, &[]),
    w(R::Network, "network", "Networking: stopping it can cut the host off.", "protected: networking", true, &[]),
    w(
        R::OutOfScope,
        "out_of_scope",
        "Managed elsewhere and out of scope here: firewall, networking, fan control, hardware management and the virtual machines' shutdown.",
        "protected: managed elsewhere",
        true,
        &[],
    ),
    w(
        R::FanController,
        "fan_controller",
        "The fan controller is managed separately and is out of scope here.",
        "protected: fan controller",
        true,
        &[],
    ),
    w(
        R::VmGuests,
        "vm_guests",
        "Stopping it shuts the virtual machines down. Use the VM shutdown tools instead.",
        "protected: virtual machines",
        true,
        &[],
    ),
    w(R::Lifeline, "lifeline", "This is remote access to the host: stopping it would lock you out.", "protected: remote access", true, &[]),
    w(R::LifelineTailscale, "lifeline_tailscale", "This is remote access over Tailscale.", "protected: remote access", true, &[]),
    w(
        R::WarnDocker,
        "warn_docker",
        "Stopping or restarting Docker stops every container on this host.",
        "caution: containers stop",
        false,
        &[],
    ),
    w(
        R::WarnContainerd,
        "warn_containerd",
        "Stopping or restarting containerd stops the containers it runs.",
        "caution: containers stop",
        false,
        &[],
    ),
    w(
        R::WarnLibvirtd,
        "warn_libvirtd",
        "Management of the virtual machines stops; running guests keep running.",
        "caution: VM management stops",
        false,
        &[],
    ),
    w(R::WarnSmbd, "warn_smbd", "File shares disconnect for everyone using them.", "caution: file shares disconnect", false, &[]),
    w(R::WarnNmbd, "warn_nmbd", "File share name discovery stops.", "caution: share discovery stops", false, &[]),
    w(R::WarnOllama, "warn_ollama", "Models stop answering until it is started again.", "caution: models stop", false, &[]),
    w(R::WarnNvidia, "warn_nvidia", "GPU state is no longer kept loaded.", "caution: GPU state", false, &[]),
    w(
        R::RequiredService,
        "required_service",
        "This host's update rules require {unit} to be running. Stopping or disabling it makes the next update report a failed health check.",
        "caution: the update rules require it",
        false,
        &["unit"],
    ),
    w(
        R::ReservedPort,
        "reserved_port",
        "It serves port {via}, which is reserved for another project.",
        "protected: reserved port",
        true,
        &["via"],
    ),
    w(
        R::ViaAlias,
        "via_alias",
        "{unit} is another name for {via}, which is protected.",
        "protected: another name for a protected unit",
        true,
        &["unit", "via"],
    ),
    w(
        R::ViaTrigger,
        "via_trigger",
        "{unit} starts, or is started by, {via}, which is protected.",
        "protected: linked to a protected unit",
        true,
        &["unit", "via"],
    ),
    w(
        R::ViaDependents,
        "via_dependents",
        "Stopping {unit} would also stop {via}, which is protected.",
        "protected: a protected unit depends on it",
        true,
        &["unit", "via"],
    ),
    w(
        R::ViaDependentsLimit,
        "via_dependents_limit",
        "Too many units depend on {unit} to check them all, so it is not changed from here.",
        "protected: too many dependents to check",
        true,
        &["unit"],
    ),
    // `{via}` is the owner's own sentence (`ProtectRule.why`), carried as the note's `via` like every other "traces to" value.
    w(R::Owner, "owner", "This host's rule: {via}.", "protected: this host's rule", true, &["via"]),
    w(
        R::GuardedRestart,
        "guarded_restart",
        "Restarting {unit} may cut your connection for a moment. Its settings are checked first, and if it does not come back within 90 seconds this host starts it again by itself.",
        "restart is guarded",
        false,
        &["unit"],
    ),
    w(
        R::PreflightFailed,
        "preflight_failed",
        "{unit}'s configuration has errors, so restarting it could lock you out: {first_line}. Nothing was changed.",
        "",
        false,
        &["unit", "first_line"],
    ),
    w(R::GuardFailed, "guard_failed", "The safety timer for {unit} could not be set, so nothing was changed.", "", false, &["unit"]),
    w(R::NoSuchUnit, "no_such_unit", "{unit} does not exist on this host.", "", false, &["unit"]),
    w(
        R::Masked,
        "masked",
        "{unit} is masked, so it cannot be started or enabled. Unmasking is done on the host itself.",
        "masked",
        false,
        &["unit"],
    ),
    w(R::Template, "template", "{unit} is a template. Name an instance, like {example}.", "template", false, &["unit", "example"]),
    w(
        R::Transient,
        "transient",
        "{unit} is a temporary unit with no unit file, so it cannot be enabled, disabled or edited.",
        "temporary",
        false,
        &["unit"],
    ),
    w(
        R::Static,
        "static",
        "{unit} has no install section, so it cannot be enabled or disabled. It starts when something else needs it.",
        "no boot setting",
        false,
        &["unit"],
    ),
    w(R::CannotReload, "cannot_reload", "{unit} does not support reload. Use restart instead.", "", false, &["unit"]),
    w(R::JobRunning, "job_running", "A job is already running on this host. Wait for it to finish, or stop it.", "", false, &[]),
    w(R::QueueHeld, "queue_held", "The queue is held, so no new jobs start. Press Resume first.", "", false, &[]),
    w(R::RunLocked, "run_locked", "An update run is in progress ({message}). Wait for it to finish.", "", false, &["message"]),
    w(
        R::BusyRule,
        "busy_rule",
        "blocked by this host's rule while it is busy: {items}. Wait for it to finish, or change the rule.",
        "",
        false,
        &["items"],
    ),
    w(R::ForeignDropin, "foreign_dropin", "{path} was not written by Server Overseer, so it will not be replaced.", "", false, &["path"]),
    w(R::Collateral, "collateral", "Stopping {unit} also stopped {via}. {via} was started again.", "", false, &["unit", "via"]),
    w(
        R::OldDaemon,
        "old_daemon",
        "This host's Overseer is older than this command ({feature} is missing). Update it, then try again.",
        "",
        false,
        &["feature"],
    ),
    w(R::Unknown, "unknown", "This unit has a restriction this version does not know how to describe.", "restricted", true, &[]),
];

pub fn reason_words(code: ReasonCode) -> &'static ReasonWords {
    REASONS.iter().find(|r| r.code == code).unwrap_or(&REASONS[REASONS.len() - 1])
}

/// The sentence of a reason with no parameters filled (for the legacy `Protection.text` and for sentences that have none).
pub fn sentence_of(code: ReasonCode) -> &'static str {
    reason_words(code).sentence
}

/// The words of one action on every surface: the button, the confirmation sentence, the job's last-line verb.
pub struct ActionWords {
    pub action: ServiceAction,
    /// The CLI form: `enable --now` for `EnableNow`.
    pub cli: &'static str,
    pub label: &'static str,
    pub effect: &'static str,
    pub done: &'static str,
}

const ACTIONS: [ActionWords; 9] = [
    ActionWords {
        action: ServiceAction::Start,
        cli: "start",
        label: "Start",
        effect: "It starts now and keeps whatever boot setting it had.",
        done: "started",
    },
    ActionWords {
        action: ServiceAction::Stop,
        cli: "stop",
        label: "Stop",
        effect: "It stops now. If it is enabled it starts again at the next boot.",
        done: "stopped",
    },
    ActionWords {
        action: ServiceAction::Restart,
        cli: "restart",
        label: "Restart",
        effect: "It stops and starts again, which interrupts anything connected to it.",
        done: "restarted",
    },
    ActionWords {
        action: ServiceAction::Reload,
        cli: "reload",
        label: "Reload",
        effect: "It re-reads its settings without stopping, so connections stay up.",
        done: "reloaded",
    },
    ActionWords {
        action: ServiceAction::ResetFailed,
        cli: "reset-failed",
        label: "Clear failure",
        effect: "It forgets that the unit failed, so it no longer shows as failed. Nothing is started or stopped.",
        done: "cleared",
    },
    ActionWords {
        action: ServiceAction::Enable,
        cli: "enable",
        label: "Enable at boot",
        effect: "It will start at every boot. It is not started now.",
        done: "enabled",
    },
    ActionWords {
        action: ServiceAction::EnableNow,
        cli: "enable --now",
        label: "Enable at boot and start",
        effect: "It will start at every boot, and it starts now.",
        done: "enabled and started",
    },
    ActionWords {
        action: ServiceAction::Disable,
        cli: "disable",
        label: "Disable at boot",
        effect: "It will no longer start at boot. If it is running, it keeps running until stopped.",
        done: "disabled",
    },
    ActionWords {
        action: ServiceAction::DisableNow,
        cli: "disable --now",
        label: "Disable at boot and stop",
        effect: "It will no longer start at boot, and it stops now.",
        done: "disabled and stopped",
    },
];

pub fn action_words(action: ServiceAction) -> &'static ActionWords {
    ACTIONS.iter().find(|a| a.action == action).unwrap_or(&ACTIONS[0])
}

pub fn all_actions() -> &'static [ActionWords] {
    &ACTIONS
}

/// The values a sentence's `{name}` placeholders take.
#[derive(Debug, Clone, Default)]
pub struct Params(Vec<(&'static str, String)>);

impl Params {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.0.push((name, value.into()));
        self
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }
}

/// `{name}` substitution only (no escapes, no nesting); an unknown name is left as it is. Implemented twice (here and in
/// the app's `renderRefusal`) and pinned by the golden vectors.
pub fn render(template: &str, params: &Params) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if !after[..close].is_empty() && after[..close].chars().all(|c| c.is_ascii_lowercase() || c == '_') => {
                match params.get(&after[..close]) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(&rest[open..open + close + 2]),
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The sentence of a reason with its parameters. A protection reason is not prefixed (see [`refusal_for`]).
pub fn refusal(code: ReasonCode, params: &Params) -> String {
    render(reason_words(code).sentence, params)
}

/// The refusal a person reads: protection reasons are `"{unit} cannot be controlled from here. {sentence}"` (an action) or
/// `"... cannot be changed from here. ..."` (an override); every other reason stands alone. `params` must hold `unit`.
pub fn refusal_for(code: ReasonCode, params: &Params, override_edit: bool) -> String {
    let words = reason_words(code);
    let sentence = render(words.sentence, params);
    if words.protection {
        let unit = params.get("unit").unwrap_or("This unit");
        let what = if override_edit { "changed" } else { "controlled" };
        format!("{unit} cannot be {what} from here. {sentence}")
    } else {
        sentence
    }
}

/// A sentence a person reads before a change that is not a refusal (what is about to happen, said once for every surface).
pub struct ConfirmWords {
    pub id: &'static str,
    pub sentence: &'static str,
    pub params: &'static [&'static str],
}

pub const CONFIRMATIONS: &[ConfirmWords] = &[
    ConfirmWords {
        id: "override_set",
        sentence: "Save these settings for {unit}: {settings}. They replace this tool's current override file for it. {unit} is not restarted now; it uses them from its next start.",
        params: &["unit", "settings"],
    },
    ConfirmWords {
        id: "override_remove",
        sentence: "Remove this tool's override file for {unit}? It goes back to its packaged settings. {unit} is not restarted now.",
        params: &["unit"],
    },
];

/// The confirmation sentence `id` with its parameters filled in; an unknown id gives an empty string.
pub fn confirmation(id: &str, params: &Params) -> String {
    CONFIRMATIONS.iter().find(|c| c.id == id).map(|c| render(c.sentence, params)).unwrap_or_default()
}

/// How a list of settings reads inside a confirmation: `Service.Nice = 5, Service.Restart = on-failure`. An empty value is said
/// as a reset.
pub fn settings_words(settings: &[(String, String, String)]) -> String {
    settings
        .iter()
        .map(
            |(section, key, value)| {
                if value.is_empty() { format!("{section}.{key} reset to its default") } else { format!("{section}.{key} = {value}") }
            },
        )
        .collect::<Vec<_>>()
        .join(", ")
}

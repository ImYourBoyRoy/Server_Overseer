//! Fuzz-lite for protection v2 (style of the schedule crate's `fuzz_lite.rs`): whatever case, instance suffix, kind or
//! escape is wrapped around a protected stem, `resolve_protection` never answers "free", and the free list stays free.

use overseer_proto::services::*;

/// A tiny deterministic generator (xorshift), so a failure names its seed and reproduces.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() % items.len() as u64) as usize]
    }
    fn chance(&mut self, n: u64) -> bool {
        self.next().is_multiple_of(n)
    }
}

/// Stems of the built-in table that must never be answered "free", whatever is done to the name.
const PROTECTED: &[(&str, ProtectionLevel)] = &[
    ("overseerd", ProtectionLevel::Blocked),
    ("overseer-exec", ProtectionLevel::Blocked),
    ("dbus", ProtectionLevel::Blocked),
    ("dbus-broker", ProtectionLevel::Blocked),
    ("polkit", ProtectionLevel::Blocked),
    ("systemd-logind", ProtectionLevel::Blocked),
    ("systemd-networkd", ProtectionLevel::Blocked),
    ("systemd-resolved", ProtectionLevel::Blocked),
    ("systemd-journald", ProtectionLevel::Blocked),
    ("ssh", ProtectionLevel::Guarded),
    ("sshd", ProtectionLevel::Guarded),
    ("tailscaled", ProtectionLevel::Guarded),
    ("NetworkManager", ProtectionLevel::Blocked),
    ("networking", ProtectionLevel::Blocked),
    ("wpa_supplicant", ProtectionLevel::Blocked),
    ("ufw", ProtectionLevel::Blocked),
    ("nftables", ProtectionLevel::Blocked),
    ("netfilter-persistent", ProtectionLevel::Blocked),
    ("netplan-configure", ProtectionLevel::Blocked),
    ("openipmi", ProtectionLevel::Blocked),
    ("ipmievd", ProtectionLevel::Blocked),
    ("ipmidrv", ProtectionLevel::Blocked),
    ("libvirt-guests", ProtectionLevel::Blocked),
    ("acme-fan-controller", ProtectionLevel::Blocked),
    ("fan-controller", ProtectionLevel::Blocked),
    ("getty@tty1", ProtectionLevel::Blocked),
    ("user@1000", ProtectionLevel::Blocked),
    ("docker", ProtectionLevel::Warn),
    ("containerd", ProtectionLevel::Warn),
    ("libvirtd", ProtectionLevel::Warn),
    ("virtqemud", ProtectionLevel::Warn),
    ("smbd", ProtectionLevel::Warn),
    ("ollama", ProtectionLevel::Warn),
];

const FREE: &[&str] = &[
    "cups.service",
    "unattended-upgrades.service",
    "apt-daily.timer",
    "apt-daily-upgrade.timer",
    "apport.service",
    "bluetooth.service",
    "cron.service",
    "rsyslog.service",
    "snapd.socket",
    "motd-news.timer",
    "fstrim.path",
    "mysql.service",
    "nginx.service",
];

fn mutate(rng: &mut Rng, stem: &str) -> String {
    let mut s = stem.to_string();
    if rng.chance(2) {
        s = s.chars().map(|c| if rng.chance(2) { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }).collect();
    }
    // an instance suffix on a plain stem: `ssh@x`, but a stem that already is an instance keeps its own
    if !s.contains('@') && rng.chance(3) {
        s.push('@');
        s.push_str(rng.pick(&["x", "tty1", "1000", "a\\x2db", "0", "dev-disk-by\\x2duuid-1"]));
    }
    let kind = *rng.pick(&[".service", ".socket", ".timer", ".path"]);
    s.push_str(kind);
    s
}

#[test]
fn a_protected_stem_is_never_answered_free_whatever_is_done_to_its_name() {
    let cases: u64 = std::env::var("OVERSEER_FUZZ_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let rules = HostRules::default();
    for i in 0..cases {
        let &(stem, level) = rng.pick(PROTECTED);
        let name = mutate(&mut rng, stem);
        let note = resolve_protection(&name, &UnitFacts::default(), &rules)
            .unwrap_or_else(|| panic!("case {i}: {name} (from {stem}) was answered free"));
        assert!(note.level >= level, "case {i}: {name} is {:?}, wanted at least {level:?}", note.level);
        // the by-name shortcut and the full resolution agree when no facts are known
        assert_eq!(protection_by_name(&name).map(|n| n.level), Some(note.level), "case {i}: {name}");
        // an alias that points at a protected unit is protected too, even when the alias itself is unremarkable
        let alias = UnitFacts { id: name.clone(), names: vec![name.clone(), "friendly.service".into()], ..Default::default() };
        assert!(resolve_protection("friendly.service", &alias, &rules).is_some_and(|n| n.level >= level), "case {i}: alias of {name}");
    }
}

#[test]
fn ordinary_units_stay_free_with_no_facts_and_in_every_kind() {
    let rules = HostRules::default();
    for stem in FREE {
        for kind in [".service", ".socket", ".timer", ".path"] {
            let base = stem.rsplit_once('.').map_or(*stem, |(b, _)| b);
            let name = format!("{base}{kind}");
            assert!(resolve_protection(&name, &UnitFacts::default(), &rules).is_none(), "{name}");
            assert!(resolve_protection(&name.to_ascii_uppercase(), &UnitFacts::default(), &rules).is_none(), "{name}");
        }
    }
}

#[test]
fn a_trigger_dependent_port_or_policy_can_protect_an_ordinary_unit() {
    let rules = HostRules { require_services: vec!["cups.service".into()], ..Default::default() };
    let note = |facts: UnitFacts, name: &str| resolve_protection(name, &facts, &rules);
    // a socket whose service is protected
    let n = note(UnitFacts { triggers: vec!["ssh.service".into()], ..Default::default() }, "x.socket").unwrap();
    assert_eq!((n.level, n.reason, n.via.as_deref()), (ProtectionLevel::Blocked, ReasonCode::ViaTrigger, Some("ssh.service")));
    let n = note(UnitFacts { triggered_by: vec!["SSH.socket".into()], ..Default::default() }, "x.service").unwrap();
    assert_eq!(n.reason, ReasonCode::ViaTrigger);
    // an alias
    let n = note(
        UnitFacts { id: "overseerd.service".into(), names: vec!["overseerd.service".into(), "other.service".into()], ..Default::default() },
        "other.service",
    )
    .unwrap();
    assert_eq!((n.level, n.via.as_deref()), (ProtectionLevel::Blocked, Some("overseerd.service")));
    assert_eq!(n.reason, ReasonCode::ViaAlias);
    // an alias of a lifeline is the same unit, so it is guarded like the lifeline (a restart is the guarded restart)
    let n = note(
        UnitFacts { id: "ssh.service".into(), names: vec!["ssh.service".into(), "other.service".into()], ..Default::default() },
        "other.service",
    )
    .unwrap();
    assert_eq!((n.level, n.via.as_deref(), n.reason), (ProtectionLevel::Guarded, Some("ssh.service"), ReasonCode::ViaAlias));
    // dependents: a protected one blocks; a warn one does not; hitting the bound fails closed
    let dep = |units: &[&str], complete| UnitFacts {
        dependents: Some(Dependents { units: units.iter().map(|u| u.to_string()).collect(), complete }),
        ..Default::default()
    };
    let n = note(dep(&["overseerd.service"], true), "plain.service").unwrap();
    assert_eq!((n.level, n.reason), (ProtectionLevel::Blocked, ReasonCode::ViaDependents));
    assert!(note(dep(&["docker.service"], true), "plain.service").is_none());
    assert_eq!(note(dep(&[], false), "plain.service").unwrap().reason, ReasonCode::ViaDependentsLimit);
    // a reserved port: blocked, except for a container runtime, which warns and names the port
    let port = |name: &str| note(UnitFacts { reserved_ports: vec![9106], ..Default::default() }, name).unwrap();
    assert_eq!(
        (port("dash.service").level, port("dash.service").reason, port("dash.service").via),
        (ProtectionLevel::Blocked, ReasonCode::ReservedPort, Some("9106".into()))
    );
    assert_eq!((port("docker.service").level, port("docker.service").reason), (ProtectionLevel::Warn, ReasonCode::ReservedPort));
    // the update rules' required services warn
    let n = note(UnitFacts::default(), "cups.service").unwrap();
    assert_eq!((n.level, n.reason), (ProtectionLevel::Warn, ReasonCode::RequiredService));
    // the strongest level wins: a required service that is also protected stays blocked
    let strong = HostRules { require_services: vec!["overseerd.service".into()], ..Default::default() };
    assert_eq!(resolve_protection("overseerd.service", &UnitFacts::default(), &strong).unwrap().level, ProtectionLevel::Blocked);
    // ... and a required lifeline stays guarded (a restart is still the guarded restart, in the critical class)
    let lifeline = HostRules { require_services: vec!["ssh.service".into()], ..Default::default() };
    assert_eq!(resolve_protection("ssh.service", &UnitFacts::default(), &lifeline).unwrap().level, ProtectionLevel::Guarded);
}

#[test]
fn the_texts_that_existed_before_are_kept_word_for_word() {
    let text = |name: &str| protection(name).unwrap().text;
    assert_eq!(text("ssh.service"), "This is remote access to the host: stopping it would lock you out.");
    assert_eq!(text("tailscaled.service"), "This is remote access over Tailscale.");
    assert_eq!(text("dbus.service"), "The system message bus: stopping it breaks the machine until a reboot.");
    assert_eq!(text("systemd-logind.service"), "A core systemd service: it is restarted only by a reboot.");
    assert_eq!(text("NetworkManager.service"), "Networking: stopping it can cut the host off.");
    assert_eq!(text("libvirt-guests.service"), "Stopping it shuts the virtual machines down. Use the VM shutdown tools instead.");
    assert_eq!(text("acme-fan-controller.service"), "The fan controller is managed separately and is out of scope here.");
    assert_eq!(text("docker.service"), "Stopping or restarting Docker stops every container on this host.");
    assert_eq!(text("smbd.service"), "File shares disconnect for everyone using them.");
    assert_eq!(text("overseerd.service"), "This is Server Overseer itself.");
    // the firewall moves from "careful" to "managed elsewhere" (owner decision 2026-12-08)
    assert_eq!(protection("ufw.service").unwrap().level, ProtectionLevel::Blocked);
}

#[test]
fn what_an_action_may_do_follows_protection_and_the_unit_s_shape() {
    let plain = Structure { load: "loaded".into(), unit_file_state: "enabled".into(), can_reload: true, ..Default::default() };
    let all: Vec<overseer_proto::ServiceAction> = overseer_proto::ServiceAction::ALL.to_vec();
    assert_eq!(allowed_actions(&plain, None, false), all);
    let blocked = protection_by_name("overseerd.service");
    assert!(allowed_actions(&plain, blocked.as_ref(), false).is_empty(), "a blocked unit is read-only, start and reload included");
    assert!(!action_state(&plain, blocked.as_ref(), ActionKey::OverrideSet, false).allowed);
    let warn = protection_by_name("docker.service");
    let s = action_state(&plain, warn.as_ref(), ActionKey::Restart, false);
    assert!(s.allowed && s.reason == Some(ReasonCode::WarnDocker));
    let masked = Structure { load: "masked".into(), unit_file_state: "masked".into(), ..plain.clone() };
    assert_eq!(action_state(&masked, None, ActionKey::Start, false).reason, Some(ReasonCode::Masked));
    assert!(action_state(&masked, None, ActionKey::Stop, false).allowed);
    let no_reload = Structure { can_reload: false, ..plain.clone() };
    assert_eq!(action_state(&no_reload, None, ActionKey::Reload, false).reason, Some(ReasonCode::CannotReload));
    let transient = Structure { transient: true, ..plain.clone() };
    assert_eq!(action_state(&transient, None, ActionKey::Enable, false).reason, Some(ReasonCode::Transient));
    assert!(action_state(&transient, None, ActionKey::Restart, false).allowed);
    let stat = Structure { unit_file_state: "static".into(), ..plain.clone() };
    assert_eq!(action_state(&stat, None, ActionKey::Disable, false).reason, Some(ReasonCode::Static));
    let template = Structure { template: true, ..plain.clone() };
    assert!(allowed_actions(&template, None, false).is_empty());
    let gone = Structure { load: "not-found".into(), ..plain };
    assert_eq!(action_state(&gone, None, ActionKey::Start, false).reason, Some(ReasonCode::NoSuchUnit));
}

// ---- the guarded lifelines and the owner's rules (S2) ----------------------------------------------------------------

const LIFELINES: &[&str] = &["ssh", "sshd", "tailscaled"];

fn structure() -> Structure {
    Structure { load: "loaded".into(), unit_file_state: "enabled".into(), can_reload: true, ..Default::default() }
}

/// For any name made from a lifeline's stem: stop, disable, enable, the `--now` forms and every override are refused whatever
/// the case, kind or suffix; a restart is allowed (with care) only for the bare unit, never for a template instance.
#[test]
fn a_lifeline_may_only_be_restarted_with_care_and_never_stopped_disabled_or_edited() {
    let cases: u64 = std::env::var("OVERSEER_FUZZ_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let rules = HostRules::default();
    let st = structure();
    for i in 0..cases {
        let stem = *rng.pick(LIFELINES);
        let name = mutate(&mut rng, stem);
        let note = resolve_protection(&name, &UnitFacts::default(), &rules).unwrap_or_else(|| panic!("case {i}: {name} was answered free"));
        for action in [
            ActionKey::Stop,
            ActionKey::Enable,
            ActionKey::EnableNow,
            ActionKey::Disable,
            ActionKey::DisableNow,
            ActionKey::OverrideSet,
            ActionKey::OverrideRemove,
        ] {
            assert!(!action_state(&st, Some(&note), action, false).allowed, "case {i}: {name} {action:?} must be refused");
        }
        let restart = action_state(&st, Some(&note), ActionKey::Restart, false);
        if name.contains('@') {
            assert!(!restart.allowed && note.level == ProtectionLevel::Blocked, "case {i}: {name} is an instance, not the lifeline");
        } else {
            assert!(restart.allowed, "case {i}: {name}");
            assert_eq!(restart.reason, Some(ReasonCode::GuardedRestart), "case {i}: {name}");
            assert_eq!((restart.class, restart.confirm), (overseer_proto::approvals::Class::Critical, Confirm::Explicit), "case {i}");
        }
    }
}

#[test]
fn what_stops_with_a_lifeline_never_gets_the_guarded_restart() {
    // cups is required by ssh: restarting cups would restart ssh with it, which is not a guarded restart of ssh
    let rules = HostRules::default();
    let facts = UnitFacts { dependents: Some(Dependents { units: vec!["ssh.service".into()], complete: true }), ..Default::default() };
    let note = resolve_protection("cups.service", &facts, &rules).unwrap();
    assert_eq!((note.level, note.reason), (ProtectionLevel::Blocked, ReasonCode::ViaDependents));
    assert!(!action_state(&structure(), Some(&note), ActionKey::Restart, false).allowed);
    // a socket that triggers a lifeline
    let facts = UnitFacts { triggers: vec!["tailscaled.service".into()], ..Default::default() };
    let note = resolve_protection("x.socket", &facts, &rules).unwrap();
    assert!(!action_state(&structure(), Some(&note), ActionKey::Restart, false).allowed);
}

#[test]
fn the_service_classes_follow_the_design() {
    use overseer_proto::approvals::Class;
    let st = structure();
    let state = |name: &str, a: ActionKey, required: bool| {
        let note = protection_by_name(name);
        action_state(&st, note.as_ref(), a, required)
    };
    for a in [ActionKey::Start, ActionKey::Restart, ActionKey::Reload, ActionKey::ResetFailed] {
        assert_eq!(state("cups.service", a, false).class, Class::Restart, "{a:?}");
    }
    for a in [ActionKey::Stop, ActionKey::Enable, ActionKey::EnableNow, ActionKey::Disable, ActionKey::DisableNow] {
        let s = state("cups.service", a, false);
        assert_eq!((s.class, s.confirm), (Class::Service, Confirm::None), "{a:?}");
        // a careful unit and a required unit are critical for these, and a person is asked explicitly
        assert_eq!(state("docker.service", a, false).class, Class::Critical, "{a:?}");
        assert_eq!(state("cups.service", a, true).class, Class::Critical, "{a:?}");
    }
    assert_eq!(
        state("docker.service", ActionKey::Start, false).class,
        Class::Restart,
        "starting Docker is an ordinary restart-class action"
    );
    let r = state("docker.service", ActionKey::Restart, false);
    assert_eq!((r.class, r.confirm), (Class::Critical, Confirm::Explicit));
    assert_eq!(state("cups.service", ActionKey::Start, true).class, Class::Critical, "every action on a required unit");
    assert_eq!(state("cups.service", ActionKey::Start, true).reason, Some(ReasonCode::RequiredService));
    for a in [ActionKey::OverrideSet, ActionKey::OverrideRemove] {
        assert_eq!(state("cups.service", a, false).class, Class::Critical, "every override edit");
    }
    // the name-only lower bound agrees
    assert_eq!(class_by_name("cups.service", ActionKey::Stop), Class::Service);
    assert_eq!(class_by_name("docker.service", ActionKey::Restart), Class::Critical);
    assert_eq!(class_by_name("ssh.service", ActionKey::Restart), Class::Critical);
    assert_eq!(class_by_name("cups.service", ActionKey::OverrideSet), Class::Critical);
}

fn rule(pattern: &str, level: ProtectionLevel, why: &str) -> overseer_proto::ProtectRule {
    overseer_proto::ProtectRule { pattern: pattern.into(), level, why: why.into() }
}

#[test]
fn an_owner_rule_adds_protection_by_stem_or_by_kind() {
    let rules = HostRules {
        protect: vec![
            rule("net-*", ProtectionLevel::Blocked, "managed by the network team."),
            rule("store.socket", ProtectionLevel::Warn, ""),
        ],
        ..Default::default()
    };
    let note = |name: &str| resolve_protection(name, &UnitFacts::default(), &rules);
    // a pattern without a kind covers the stem: service, socket, timer and path, any case, and instances
    for name in ["net-a.service", "NET-B.socket", "net-c.timer", "net-d@x.service"] {
        let n = note(name).unwrap_or_else(|| panic!("{name}"));
        assert_eq!((n.level, n.reason), (ProtectionLevel::Blocked, ReasonCode::Owner), "{name}");
        assert_eq!(n.via.as_deref(), Some("managed by the network team"), "the trailing full stop is not doubled");
    }
    assert!(note("network-b.service").is_none() && note("net.service").is_none());
    // a pattern with a kind covers that kind only
    let n = note("store.socket").unwrap();
    assert_eq!((n.level, n.via.as_deref()), (ProtectionLevel::Warn, Some(OWNER_DEFAULT_WHY)));
    assert!(note("store.service").is_none());
    // an alias or the canonical id counts as the name
    let facts =
        UnitFacts { id: "net-z.service".into(), names: vec!["net-z.service".into(), "friendly.service".into()], ..Default::default() };
    assert_eq!(resolve_protection("friendly.service", &facts, &rules).unwrap().reason, ReasonCode::Owner);
}

/// An owner rule can only add protection or raise a level: whatever rules are added, a built-in entry keeps at least its level.
#[test]
fn owner_rules_never_lower_a_built_in_level() {
    let cases: u64 = std::env::var("OVERSEER_FUZZ_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(20_000);
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let levels = [ProtectionLevel::Warn, ProtectionLevel::Guarded, ProtectionLevel::Blocked];
    let patterns = ["*", "ssh*", "ssh.service", "docker*", "d*", "*.service", "overseer*", "*d", "dbus.service", "tailscaled*"];
    for i in 0..cases {
        let &(stem, level) = rng.pick(PROTECTED);
        let name = mutate(&mut rng, stem);
        let mut protect = Vec::new();
        for _ in 0..(rng.next() % 4) {
            protect.push(rule(rng.pick(&patterns), *rng.pick(&levels), ""));
        }
        let rules = HostRules { protect, ..Default::default() };
        let n = resolve_protection(&name, &UnitFacts::default(), &rules).unwrap_or_else(|| panic!("case {i}: {name} was answered free"));
        assert!(n.level >= level, "case {i}: {name} fell from {level:?} to {:?} with the rules {:?}", n.level, rules.protect);
    }
}

#[test]
fn an_owner_rule_can_guard_an_ordinary_unit_and_a_restart_then_asks_with_care() {
    let rules = HostRules { protect: vec![rule("cups.service", ProtectionLevel::Guarded, "printing")], ..Default::default() };
    let note = resolve_protection("cups.service", &UnitFacts::default(), &rules).unwrap();
    assert_eq!((note.level, note.reason), (ProtectionLevel::Guarded, ReasonCode::Owner));
    let st = structure();
    assert!(!action_state(&st, Some(&note), ActionKey::Stop, false).allowed);
    let r = action_state(&st, Some(&note), ActionKey::Restart, false);
    assert!(r.allowed && r.reason == Some(ReasonCode::GuardedRestart));
}

#[test]
fn a_lifeline_and_its_own_socket_do_not_block_each_other() {
    // Ubuntu's ssh.service is triggered by ssh.socket, and tailscaled has none: the family is one unit for the guard
    let rules = HostRules::default();
    let facts = UnitFacts {
        id: "ssh.service".into(),
        names: vec!["ssh.service".into(), "sshd.service".into()],
        triggered_by: vec!["ssh.socket".into()],
        dependents: Some(Dependents { units: vec!["ssh.socket".into()], complete: true }),
        ..Default::default()
    };
    for name in ["ssh.service", "sshd.service"] {
        let n = resolve_protection(name, &facts, &rules).unwrap();
        assert_eq!(n.level, ProtectionLevel::Guarded, "{name}");
        assert!(action_state(&structure(), Some(&n), ActionKey::Restart, false).allowed, "{name}");
    }
    let sock =
        UnitFacts { id: "ssh.socket".into(), names: vec!["ssh.socket".into()], triggers: vec!["ssh.service".into()], ..Default::default() };
    assert_eq!(resolve_protection("ssh.socket", &sock, &rules).unwrap().level, ProtectionLevel::Guarded);
}

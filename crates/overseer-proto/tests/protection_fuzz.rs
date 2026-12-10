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
    ("ssh", ProtectionLevel::Blocked),
    ("sshd", ProtectionLevel::Blocked),
    ("tailscaled", ProtectionLevel::Blocked),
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
    let rules = HostRules { require_services: vec!["cups.service".into()] };
    let note = |facts: UnitFacts, name: &str| resolve_protection(name, &facts, &rules);
    // a socket whose service is protected
    let n = note(UnitFacts { triggers: vec!["ssh.service".into()], ..Default::default() }, "x.socket").unwrap();
    assert_eq!((n.level, n.reason, n.via.as_deref()), (ProtectionLevel::Blocked, ReasonCode::ViaTrigger, Some("ssh.service")));
    let n = note(UnitFacts { triggered_by: vec!["SSH.socket".into()], ..Default::default() }, "x.service").unwrap();
    assert_eq!(n.reason, ReasonCode::ViaTrigger);
    // an alias
    let n = note(
        UnitFacts { id: "ssh.service".into(), names: vec!["ssh.service".into(), "other.service".into()], ..Default::default() },
        "other.service",
    )
    .unwrap();
    assert_eq!((n.level, n.via.as_deref()), (ProtectionLevel::Blocked, Some("ssh.service")));
    assert_eq!(n.reason, ReasonCode::ViaAlias);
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
    let strong = HostRules { require_services: vec!["ssh.service".into()] };
    assert_eq!(resolve_protection("ssh.service", &UnitFacts::default(), &strong).unwrap().level, ProtectionLevel::Blocked);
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
    assert_eq!(allowed_actions(&plain, None), all);
    let blocked = protection_by_name("ssh.service");
    assert!(allowed_actions(&plain, blocked.as_ref()).is_empty(), "a blocked unit is read-only, start and reload included");
    assert!(!action_state(&plain, blocked.as_ref(), ActionKey::OverrideSet).allowed);
    let warn = protection_by_name("docker.service");
    let s = action_state(&plain, warn.as_ref(), ActionKey::Restart);
    assert!(s.allowed && s.reason == Some(ReasonCode::WarnDocker));
    let masked = Structure { load: "masked".into(), unit_file_state: "masked".into(), ..plain.clone() };
    assert_eq!(action_state(&masked, None, ActionKey::Start).reason, Some(ReasonCode::Masked));
    assert!(action_state(&masked, None, ActionKey::Stop).allowed);
    let no_reload = Structure { can_reload: false, ..plain.clone() };
    assert_eq!(action_state(&no_reload, None, ActionKey::Reload).reason, Some(ReasonCode::CannotReload));
    let transient = Structure { transient: true, ..plain.clone() };
    assert_eq!(action_state(&transient, None, ActionKey::Enable).reason, Some(ReasonCode::Transient));
    assert!(action_state(&transient, None, ActionKey::Restart).allowed);
    let stat = Structure { unit_file_state: "static".into(), ..plain.clone() };
    assert_eq!(action_state(&stat, None, ActionKey::Disable).reason, Some(ReasonCode::Static));
    let template = Structure { template: true, ..plain.clone() };
    assert!(allowed_actions(&template, None).is_empty());
    let gone = Structure { load: "not-found".into(), ..plain };
    assert_eq!(action_state(&gone, None, ActionKey::Start).reason, Some(ReasonCode::NoSuchUnit));
}

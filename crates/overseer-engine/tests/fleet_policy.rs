//! The example fleet policy must parse for every example host and mean what its comments say it means.
//!
//! The intent: fully unattended full-upgrades everywhere; safety by verification, not refusal. (Ported from the Python
//! `tests/test_fleet_policy.py`, which went away with the Python reference.)

use overseer_engine::policy::{Policy, parse_policy};
use std::collections::BTreeSet;

const TEXT: &str = include_str!("../../../config/fleet.policy.example");
const LAPTOP: &str = "laptop";
const HOSTS: [&str; 4] = ["builder", "fileserver", "spare", LAPTOP];
const PASCAL: [&str; 3] = ["builder", "spare", LAPTOP];

fn policy_for(host: &str) -> Policy {
    parse_policy(TEXT, "fleet.policy.example", host).unwrap_or_else(|e| panic!("{host}: {e}"))
}

fn active_units(host: &str) -> BTreeSet<&'static str> {
    let list: &[&str] = match host {
        "builder" => &[
            "containerd.service",
            "fan-controller.service",
            "docker.service",
            "fwupd.service",
            "libvirt-guests.service",
            "libvirtd.service",
            "nmbd.service",
            "nvidia-persistenced.service",
            "ollama.service",
            "smbd.service",
            "tailscaled.service",
        ],
        "fileserver" => {
            &["containerd.service", "fan-controller.service", "docker.service", "fwupd.service", "smbd.service", "tailscaled.service"]
        }
        "spare" => &["fan-controller.service", "fwupd.service", "nvidia-persistenced.service", "smbd.service"],
        _ => &["fwupd.service", "nvidia-persistenced.service", "tailscaled.service"],
    };
    list.iter().copied().collect()
}

const BUILDER_PACKAGES: &str = "libnvidia-cfg1-580-server libnvidia-common-580-server libnvidia-compute-580-server \
libnvidia-container1 libnvidia-container-tools libnvidia-decode-580-server libnvidia-egl-wayland1 libnvidia-encode-580-server \
libnvidia-extra-580-server libnvidia-fbc1-580-server libnvidia-gl-580-server nvidia-compute-utils-580-server nvidia-container-toolkit \
nvidia-container-toolkit-base nvidia-dkms-580-server nvidia-driver-580-server nvidia-firmware-580-server-580.178.04 \
nvidia-kernel-common-580-server nvidia-kernel-source-580-server nvidia-utils-580-server linux-generic linux-image-generic \
libvirt-daemon-system docker-ce";

const SPARE_PACKAGES: &str =
    "libnvidia-compute-580 nvidia-dkms-580 nvidia-driver-580 nvidia-kernel-source-580 nvidia-utils-580 linux-generic linux-image-generic";

#[test]
fn it_parses_for_every_host_in_the_fleet() {
    for host in HOSTS {
        assert!(!policy_for(host).summary().is_empty(), "{host}");
    }
}

#[test]
fn nothing_refuses_an_unattended_full_upgrade_and_no_hold_is_enabled() {
    for host in HOSTS {
        let p = policy_for(host);
        assert!(p.block_unattended_full_pci.is_empty(), "{host}");
        assert!(p.hold.is_empty(), "{host}: kernels and drivers keep upgrading");
        assert!(p.never_restart.is_empty(), "{host}: no unit is blanket reboot-only");
    }
}

#[test]
fn safe_defaults_are_explicit_fleet_wide() {
    for host in HOSTS {
        let p = policy_for(host);
        assert_eq!(p.needrestart_mode(), "list", "{host}: report, never restart docker mid-run");
        assert_eq!(p.firmware_mode(), "report", "{host}: list, do not flash unasked");
        assert_eq!(p.lock_wait_minutes(), 20, "{host}: outwait unattended-upgrades");
    }
}

#[test]
fn kernels_are_protected_from_removal_but_never_limited() {
    for host in HOSTS {
        let p = policy_for(host);
        for name in ["linux-generic", "linux-image-generic"] {
            assert!(p.is_protected(name), "{host} {name}");
            assert!(p.limits_for(name).is_empty(), "{host} {name}");
        }
    }
}

#[test]
fn pascal_hosts_forbid_open_modules_but_not_opencl() {
    for host in PASCAL {
        let p = policy_for(host);
        for name in ["nvidia-driver-580-open", "nvidia-dkms-580-open", "nvidia-open", "nvidia-driver-580-open-extra"] {
            assert!(p.is_forbidden(name), "{host} {name}");
        }
        for name in ["nvidia-driver-580-server", "nvidia-driver-580", "nvidia-opencl-icd-580-server", "nvidia-utils-580-server"] {
            assert!(!p.is_forbidden(name), "{host} {name}");
        }
    }
}

#[test]
fn the_fileserver_has_no_gpu_rules() {
    let p = policy_for("fileserver");
    assert!(p.forbid.is_empty() && p.limits.is_empty());
    assert!(!p.is_protected("nvidia-driver-580"));
    for name in ["docker-ce", "containerd.io", "samba", "linux-generic"] {
        assert!(p.is_protected(name), "{name}");
    }
}

#[test]
fn branch_limits_catch_another_branch_but_spare_unrelated_nvidia_packages() {
    let p = policy_for("builder");
    let branch: BTreeSet<&str> = p.limits.iter().map(|l| l.pattern.as_str()).collect();
    assert_eq!(branch, BTreeSet::from(["nvidia-driver-*", "nvidia-dkms-*", "nvidia-utils-*", "libnvidia-compute-*"]));
    assert!(!p.limits_for("nvidia-driver-590-server").is_empty());
    // Regression: an epoch "1:" and a separate product's version must never be limited.
    for name in ["libnvidia-egl-wayland1", "nvidia-container-toolkit", "libnvidia-container1"] {
        assert!(p.limits_for(name).is_empty(), "{name}");
    }
}

#[test]
fn builder_protects_exactly_the_services_and_driver_pieces_it_depends_on() {
    let p = policy_for("builder");
    let protected: BTreeSet<&str> = BUILDER_PACKAGES.split_whitespace().filter(|n| p.is_protected(n)).collect();
    let want: BTreeSet<&str> = [
        "nvidia-driver-580-server",
        "nvidia-dkms-580-server",
        "nvidia-utils-580-server",
        "nvidia-kernel-source-580-server",
        "libnvidia-compute-580-server",
        "nvidia-container-toolkit",
        "linux-generic",
        "linux-image-generic",
        "libvirt-daemon-system",
        "docker-ce",
    ]
    .into_iter()
    .collect();
    assert_eq!(protected, want);
    // Other branches are not protected, so autoremove can clean them up.
    for name in ["nvidia-driver-570-server", "nvidia-dkms-535", "libnvidia-compute-550"] {
        assert!(!p.is_protected(name), "{name}");
    }
}

#[test]
fn the_spare_and_laptop_naming_is_covered_by_the_same_globs() {
    for host in ["spare", LAPTOP] {
        let p = policy_for(host);
        assert!(SPARE_PACKAGES.split_whitespace().all(|n| p.is_protected(n)), "{host}");
        assert!(!p.limits_for("nvidia-driver-580").is_empty(), "{host}");
    }
}

#[test]
fn every_required_service_is_a_real_running_unit_on_that_host() {
    for host in HOSTS {
        let required = policy_for(host).require_services;
        assert!(!required.is_empty(), "{host}: every host should verify at least one service");
        let active = active_units(host);
        let missing: Vec<&String> = required.iter().filter(|u| !active.contains(u.as_str())).collect();
        assert!(missing.is_empty(), "{host}: typo or unit not running: {missing:?}");
        assert_eq!(required.len(), required.iter().collect::<BTreeSet<_>>().len(), "{host}: duplicate unit");
    }
}

#[test]
fn graceful_restart_handlers_match_what_each_host_runs() {
    assert_eq!(policy_for("builder").graceful, ["libvirt", "docker"]);
    assert_eq!(policy_for("fileserver").graceful, ["docker"]);
    assert!(policy_for("spare").graceful.is_empty() && policy_for(LAPTOP).graceful.is_empty());
}

#[test]
fn the_builder_verdict_carries_the_vm_shutdown_instruction() {
    let notes = policy_for("builder").restart_notes.join(" ");
    assert!(notes.contains("vm-shutdown --execute") && notes.contains("never forces a guest off"), "{notes}");
    for host in ["fileserver", "spare", LAPTOP] {
        assert!(policy_for(host).restart_notes.is_empty(), "{host}");
    }
}

#[test]
fn the_builder_verifies_everything_it_hosts() {
    let required = policy_for("builder").require_services;
    for unit in [
        "docker.service",
        "containerd.service",
        "libvirtd.service",
        "ollama.service",
        "nvidia-persistenced.service",
        "fan-controller.service",
        "tailscaled.service",
    ] {
        assert!(required.iter().any(|u| u == unit), "{unit}");
    }
}

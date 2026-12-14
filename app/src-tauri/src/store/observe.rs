//! What the app keeps from each thing it reads: a trend sample and a system summary from a probe, and a configuration
//! version from a daemon reply. Only stable facts go into a version (no load, uptime, memory or process ids), so a
//! new version means something on the server really changed.

use super::{Sample, Store};
use crate::probe::HostStatus;
use overseer_proto::Reply;
use serde_json::{Value, json};

/// The trend sample from a probe: the fullest disk, memory in use, and the one-minute load as a share of the cores.
pub fn sample_of(s: &HostStatus) -> Option<Sample> {
    if !s.ok {
        return None;
    }
    let f = s.facts.as_ref()?;
    let mem = match (f.mem_total_mb, f.mem_avail_mb) {
        (Some(t), Some(a)) if t > 0 => Some((((t.saturating_sub(a)) as f64 / t as f64) * 100.0).round() as i64),
        _ => None,
    };
    let load = match (f.cores, f.load.trim().parse::<f64>()) {
        (Some(c), Ok(l)) if c > 0 && l.is_finite() => Some(((l / c as f64) * 100.0).round() as i64),
        _ => None,
    };
    let disk = s.disks.iter().map(|d| d.percent as i64).max();
    Some(Sample { t: s.checked_at as i64, disk, mem, load })
}

/// The stable shape of a server as a probe saw it: OS and kernel, the services and timers with a unit file and their
/// enabled state, the listening ports, the containers and the virtual machines. Sorted, so the same server gives the
/// same document.
pub fn system_of(s: &HostStatus) -> Option<Value> {
    if !s.ok {
        return None;
    }
    let f = s.facts.as_ref()?;
    let mut units: Vec<(String, String)> =
        s.services.iter().chain(s.timers.iter()).filter_map(|u| u.enabled.as_ref().map(|e| (u.unit.clone(), e.clone()))).collect();
    units.sort();
    units.dedup();
    let mut ports: Vec<(String, String, u16, String)> =
        s.ports.iter().map(|p| (p.proto.clone(), p.address.clone(), p.port, p.process.clone().unwrap_or_default())).collect();
    ports.sort();
    ports.dedup();
    let mut containers: Vec<(String, String)> = s.containers.iter().map(|c| (c.name.clone(), c.image.clone())).collect();
    containers.sort();
    let mut vms: Vec<String> = s.vms.iter().map(|v| v.name.clone()).collect();
    vms.sort();
    let mut disks: Vec<(String, u64)> = s.disks.iter().map(|d| (d.mount.clone(), d.size_bytes)).collect();
    disks.sort();
    Some(json!({
        "os": f.os,
        "kernel": f.kernel,
        "cores": f.cores,
        "mem_total_mb": f.mem_total_mb,
        "units": units.into_iter().map(|(u, e)| json!({ "unit": u, "enabled": e })).collect::<Vec<_>>(),
        "ports": ports.into_iter().map(|(proto, address, port, process)| json!({ "proto": proto, "address": address, "port": port, "process": process })).collect::<Vec<_>>(),
        "containers": containers.into_iter().map(|(name, image)| json!({ "name": name, "image": image })).collect::<Vec<_>>(),
        "vms": vms,
        "disks": disks.into_iter().map(|(mount, size)| json!({ "mount": mount, "size_bytes": size })).collect::<Vec<_>>(),
    }))
}

/// Keep what a probe saw. Never fails the probe: the database is a record, not a dependency.
pub fn probe(host: &str, s: &HostStatus) {
    let _ = super::with(|db| record_probe(db, host, s));
}

pub fn record_probe(db: &Store, host: &str, s: &HostStatus) -> Result<(), String> {
    if let Some(sample) = sample_of(s) {
        db.add_sample(host, sample)?;
    }
    if let Some(body) = system_of(s) {
        db.observe(host, "system", s.checked_at as i64, None, &body)?;
    }
    Ok(())
}

/// The configuration version a daemon reply carries, if it carries one: the policy, the update settings, or the
/// daemon's own facts (its version, protocol, account and features; never its running job).
pub fn version_of(reply: &Reply) -> Option<(&'static str, Option<String>, Value)> {
    match reply {
        Reply::Policy { revision, policy, hooks, .. } => {
            Some(("policy", Some(revision.to_string()), json!({ "policy": policy, "hooks": hooks })))
        }
        Reply::UpdateSettings { info } => {
            let mut v = serde_json::to_value(info).ok()?;
            let revision = v.get("revision").map(|r| r.as_str().map(str::to_string).unwrap_or_else(|| r.to_string()));
            if let Some(o) = v.as_object_mut() {
                // The fingerprint, and whether and why this daemon may write, are not the settings themselves.
                for k in ["revision", "writable", "note"] {
                    o.remove(k);
                }
            }
            Some(("settings", revision, v))
        }
        Reply::Status { status } => Some((
            "daemon",
            None,
            json!({ "version": status.daemon_version, "protocol": status.protocol, "account": status.account, "features": status.features }),
        )),
        _ => None,
    }
}

/// Keep the configuration a daemon reply carries. Never fails the call.
pub fn reply(host: &str, reply: &Reply) {
    if let Some((kind, revision, body)) = version_of(reply) {
        let _ = super::with(|db| db.observe(host, kind, super::now(), revision.as_deref(), &body).map(|_| ()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{DiskItem, Facts, PortItem, ServiceItem};

    fn status() -> HostStatus {
        let mut s = HostStatus {
            id: "builder".into(),
            ok: true,
            error: None,
            error_kind: None,
            via: None,
            tests: vec![],
            facts: None,
            updates: vec![],
            services: vec![],
            timers: vec![],
            ports: vec![],
            containers: vec![],
            vms: vec![],
            own_addresses: vec![],
            disks: vec![],
            procs: vec![],
            busy_cpu: vec![],
            sessions: vec![],
            thermal: None,
            checked_at: 5000,
        };
        s.facts = Some(Facts {
            hostname: "builder".into(),
            os: "Ubuntu 26.04".into(),
            kernel: "7.0.0-48".into(),
            load: "2.0".into(),
            mem_total_mb: Some(1000),
            mem_avail_mb: Some(250),
            cores: Some(4),
            ..Default::default()
        });
        s.disks = vec![
            DiskItem {
                device: "/dev/a".into(),
                fstype: "ext4".into(),
                mount: "/".into(),
                size_bytes: 100,
                used_bytes: 40,
                avail_bytes: 60,
                percent: 40,
            },
            DiskItem {
                device: "/dev/b".into(),
                fstype: "ext4".into(),
                mount: "/srv".into(),
                size_bytes: 100,
                used_bytes: 91,
                avail_bytes: 9,
                percent: 91,
            },
        ];
        s.services = vec![
            ServiceItem {
                unit: "ssh.service".into(),
                active: "active".into(),
                sub: "running".into(),
                enabled: Some("enabled".into()),
                description: String::new(),
            },
            ServiceItem {
                unit: "transient.scope".into(),
                active: "active".into(),
                sub: "running".into(),
                enabled: None,
                description: String::new(),
            },
        ];
        s.ports = vec![PortItem { proto: "tcp".into(), address: "0.0.0.0".into(), port: 22, process: Some("sshd".into()), pid: Some(1) }];
        s
    }

    #[test]
    fn a_probe_gives_the_fullest_disk_memory_and_load_share() {
        let got = sample_of(&status()).unwrap();
        assert_eq!(got, Sample { t: 5000, disk: Some(91), mem: Some(75), load: Some(50) });
        let mut down = status();
        down.ok = false;
        assert_eq!(sample_of(&down), None);
    }

    #[test]
    fn the_system_summary_ignores_volatile_facts_and_pids() {
        let a = system_of(&status()).unwrap();
        let mut s = status();
        s.facts.as_mut().unwrap().load = "9.9".into();
        s.facts.as_mut().unwrap().mem_avail_mb = Some(1);
        s.ports[0].pid = Some(999);
        s.checked_at = 9999;
        s.disks[1].used_bytes = 1;
        assert_eq!(system_of(&s).unwrap(), a, "load, memory, pids, time and disk use are not configuration");
        assert_eq!(a["units"], json!([{ "unit": "ssh.service", "enabled": "enabled" }]), "units without a file are left out");
        s.facts.as_mut().unwrap().kernel = "7.0.0-49".into();
        assert_ne!(system_of(&s).unwrap(), a);
    }

    #[test]
    fn a_probe_is_recorded_as_a_sample_and_a_system_version() {
        let dir = tempfile::tempdir().unwrap();
        let db = Store::open(&dir.path().join("o.db")).unwrap();
        record_probe(&db, "builder", &status()).unwrap();
        record_probe(&db, "builder", &status()).unwrap();
        assert_eq!(db.samples("builder", 10).unwrap().len(), 1);
        let v = db.versions("builder", Some("system"), 10).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].body["kernel"], "7.0.0-48");
    }

    #[test]
    fn only_policy_settings_and_status_replies_carry_a_version() {
        let r = Reply::Plan { doc: json!({}), exit: 0 };
        assert!(version_of(&r).is_none());
    }
}

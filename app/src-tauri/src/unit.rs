//! Reading what a service or timer is over plain SSH, for hosts that do not have the Overseer daemon.
//! One fixed read-only command (`systemctl cat`) with a name that has been validated as a unit name. The
//! daemon route (`read_unit`) shows more; this one needs nothing installed.

use crate::inventory::Host;
use crate::ssh::{self, Failure};
use overseer_proto::ControllableUnit;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(20);

/// The script run on the host. The name is single-quoted; `ControllableUnit` cannot contain a quote.
pub fn script(unit: &ControllableUnit) -> String {
    // First a marker line naming the owning package (read-only `dpkg -S`), then the unit as systemd reads it.
    let u = unit.as_str();
    format!(
        "u='{u}'\nf=$(systemctl show -p FragmentPath --value -- \"$u\" 2>/dev/null)\n[ -n \"$f\" ] && echo \"# overseer-package: $(dpkg -S -- \"$f\" 2>/dev/null | head -n 1 | sed 's/: .*//')\"\nsystemctl cat --no-pager -- \"$u\" 2>&1 | head -c 65536\n"
    )
}

pub async fn cat(host: &Host, unit: &str) -> Result<String, String> {
    let unit = ControllableUnit::new(unit).map_err(|e| e.to_string())?;
    let script = script(&unit);
    if host.local {
        return ssh::run_local(&script, LIMIT).await.map_err(|e| e.message);
    }
    if host.keys.is_empty() {
        return Err("no SSH key was found for this host".into());
    }
    let mut last = "no address could be reached".to_string();
    for addr in host.addresses.iter().filter(|a| a.enabled) {
        for key in &host.keys {
            match ssh::run_remote(&host.user, &addr.addr, host.port, key, &script, LIMIT).await {
                Ok(out) => return Ok(out),
                Err(e) => {
                    let next_key = e.kind == Failure::AuthFailed;
                    last = e.message;
                    if !next_key {
                        break;
                    }
                }
            }
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_reads_only_and_quotes_the_name() {
        let s = script(&ControllableUnit::new("apt-daily.timer").unwrap());
        assert!(s.starts_with("u='apt-daily.timer'\n"), "{s}");
        assert!(s.contains("systemctl cat --no-pager -- \"$u\"") && s.contains("dpkg -S --"), "{s}");
        for bad in ["a;rm -rf /.service", "a'b.service", "$(x).service", "-oProxy.service", "a b.service", "ssh"] {
            assert!(ControllableUnit::new(bad).is_err(), "{bad}");
        }
        for word in ["start", "stop", "restart", "enable", "disable", "mask", "edit", "reload", "kill"] {
            assert!(!s.contains(word), "{word}");
        }
    }
}

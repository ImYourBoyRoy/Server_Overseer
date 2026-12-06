//! Thermal and fan health, read only.
//!
//! A host may run a fan controller (a separate service, out of scope for Server Overseer) that publishes its
//! state as JSON: on disk at [`STATUS_PATH`] and, byte for byte the same, from `GET /api/status` on
//! [`STATUS_PORT`]. This module turns that text into a [`ThermalReading`] and decides two things from it: when
//! to *warn* before a long operation ([`ThermalReading::caution`]) and when a reboot is *refused*
//! ([`ThermalReading::blocks_reboot`]). Nothing here reads a file, opens a socket or sends a command to the
//! controller: the callers fetch the text, and the status is untrusted data, so every field is optional.
//!
//! What the controller's `mode` means (from its own documentation): `controlled` is normal operation under its
//! fan tiers, `safe` means a safe threshold was reached and Dell's protective cooling was restored, and
//! `critical` means a critical threshold was reached. `startup` is before its first pass. The status carries no
//! thresholds, so this module never invents one; it reports the controller's own verdict.

use serde::Serialize;
use serde_json::Value;

/// Where the controller writes its status (the API serves this file as it is).
pub const STATUS_PATH: &str = "/run/dell-thermal-controller-fan-controller/status.json";
/// The controller's read-only status API (`GET /api/status`). Its other endpoints change fan behaviour and are
/// never called from here.
pub const STATUS_PORT: u16 = 9105;
/// The controller samples every 10 seconds by default. A reading older than this is not trusted.
pub const STALE_AFTER_SECS: u64 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThermalState {
    /// No fan controller is installed on this host, so there is nothing to watch.
    NotInstalled,
    /// Installed, but its status could not be read or understood.
    Down,
    /// Its last reading is older than [`STALE_AFTER_SECS`].
    Stale,
    /// Running, but it reports no sensor readings.
    NoData,
    /// Started, no pass finished yet.
    Starting,
    /// Controlled normally.
    Ok,
    /// A safe threshold was reached and the controller handed cooling back to the hardware.
    Elevated,
    /// A critical threshold was reached.
    Alarm,
    /// A mode this version does not know.
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Hottest {
    pub gpu_c: Option<u32>,
    pub cpu_c: Option<u32>,
    pub disk_c: Option<u32>,
    pub inlet_c: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Fans {
    pub count: u32,
    pub min_rpm: Option<u32>,
    pub max_rpm: Option<u32>,
    /// The controller's current PWM target, percent.
    pub pwm_percent: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThermalReading {
    pub state: ThermalState,
    pub mode: Option<String>,
    pub tier: Option<String>,
    /// False: the controller cannot set fans on this host (its iDRAC does not accept the commands), so it gives
    /// telemetry only. `None` when the status did not say.
    pub racadm_supported: Option<bool>,
    /// Seconds since the controller's own timestamp, by the clock of the host that was read.
    pub age_secs: Option<u64>,
    pub hottest: Hottest,
    pub fans: Fans,
    /// One plain line for a card or a log.
    pub headline: String,
    /// Why the state is what it is, for the details view.
    pub detail: Vec<String>,
    /// [`ThermalReading::caution`], so a window shows exactly the words the rule produced.
    pub caution: Option<String>,
    /// [`ThermalReading::reboot_blocker`], likewise.
    pub reboot_blocker: Option<String>,
}

impl ThermalReading {
    fn bare(state: ThermalState, headline: &str, detail: Vec<String>) -> Self {
        let mut r = Self {
            state,
            mode: None,
            tier: None,
            racadm_supported: None,
            age_secs: None,
            hottest: Hottest::default(),
            fans: Fans::default(),
            headline: headline.to_string(),
            detail,
            caution: None,
            reboot_blocker: None,
        };
        r.seal();
        r
    }

    /// Fill the fields that are derived from the state.
    fn seal(&mut self) {
        self.caution = self.caution();
        self.reboot_blocker = self.reboot_blocker();
    }

    /// There is no controller on this host.
    pub fn not_installed() -> Self {
        Self::bare(ThermalState::NotInstalled, "No fan controller on this host", vec![])
    }

    /// A controller is installed but its status could not be had.
    pub fn down(why: &str) -> Self {
        Self::bare(ThermalState::Down, "The fan controller is not answering", vec![why.to_string()])
    }

    /// Whether the reading shows live temperatures worth drawing.
    pub fn has_sensors(&self) -> bool {
        matches!(self.state, ThermalState::Ok | ThermalState::Elevated | ThermalState::Alarm | ThermalState::Starting)
            && (self.hottest != Hottest::default() || self.fans.count > 0)
    }

    /// A thermal alarm is active now: the controller is fresh and reports critical mode. A stale `critical` is not
    /// an alarm: nobody knows what the temperatures are now, and the caution covers that.
    pub fn blocks_reboot(&self) -> bool {
        self.state == ThermalState::Alarm
    }

    /// Why a reboot is refused, in the words the verdict's blockers use.
    pub fn reboot_blocker(&self) -> Option<String> {
        self.blocks_reboot().then(|| {
            format!(
                "Thermal alarm: the fan controller is in critical mode ({}); wait for the temperatures to fall before rebooting",
                self.temperatures_text()
            )
        })
    }

    /// A warning to show before a long upgrade or a reboot, or `None` when there is nothing to say. It is advice,
    /// never a refusal; [`ThermalReading::blocks_reboot`] is the refusal.
    pub fn caution(&self) -> Option<String> {
        let age = self.age_secs.map(human_age).unwrap_or_default();
        match self.state {
            ThermalState::Down => Some("The fan controller is installed but not answering, so this host's temperatures are not being watched. A long upgrade or a reboot is safest once it is back.".into()),
            ThermalState::Stale => Some(format!("The fan controller's last reading is {age} old, so this host's temperatures are not being watched right now. A long upgrade or a reboot is safest once it reports again.")),
            ThermalState::NoData => Some("The fan controller is running but reports no sensor readings, so temperatures are not being watched.".into()),
            ThermalState::Unknown => Some(format!("The fan controller reports a mode this version does not know ({}). Check it before a long upgrade or a reboot.", self.mode.as_deref().unwrap_or("none"))),
            ThermalState::Elevated if self.racadm_supported == Some(false) => Some(format!("The fan controller reports temperatures at its safe threshold ({}). It cannot change fans on this host, so cooling is whatever the hardware does by itself. A long upgrade adds heat; consider waiting.", self.temperatures_text())),
            ThermalState::Elevated => Some(format!("The fan controller has put the fans in its protective mode ({}). A long upgrade adds heat; consider waiting.", self.temperatures_text())),
            ThermalState::Alarm => Some(format!("Thermal alarm: the fan controller is in critical mode ({}).{} Do not start a long upgrade.", self.temperatures_text(), if self.racadm_supported == Some(false) { " It cannot change fans on this host." } else { "" })),
            ThermalState::NotInstalled | ThermalState::Starting | ThermalState::Ok => None,
        }
    }

    fn temperatures_text(&self) -> String {
        let h = &self.hottest;
        let parts: Vec<String> = [("GPU", h.gpu_c), ("CPU", h.cpu_c), ("disk", h.disk_c), ("inlet", h.inlet_c)]
            .into_iter()
            .filter_map(|(n, v)| v.map(|v| format!("{n} {v} C")))
            .collect();
        if parts.is_empty() { "no temperatures reported".into() } else { parts.join(", ") }
    }
}

/// Make sense of the controller's status text. `now_epoch` is the clock of the host the text came from (seconds
/// since 1970 UTC), so a skewed clock on the machine doing the reading cannot make a fresh reading look old.
pub fn reading_from_status(text: &str, now_epoch: i64) -> ThermalReading {
    let Ok(v) = serde_json::from_str::<Value>(text.trim()) else {
        return ThermalReading::down("its status was not readable JSON");
    };
    let Some(root) = v.as_object() else {
        return ThermalReading::down("its status was not a JSON object");
    };
    let mode = root.get("mode").and_then(Value::as_str).map(clean);
    let tier = root.get("tier").and_then(Value::as_str).map(clean).filter(|t| t != "none");
    let racadm = root.get("racadm_supported").and_then(Value::as_bool);
    let age = root
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339)
        .map(|t| u64::try_from(now_epoch.saturating_sub(t)).unwrap_or(0));
    let metrics = root.get("metrics").filter(|m| m.is_object());

    let (hottest, fans) = metrics.map(summarise).unwrap_or_default();
    let mut detail = Vec::new();
    if let Some(e) = root.get("error").and_then(Value::as_str) {
        detail.push(format!("the controller said: {}", clean(e)));
    }
    if racadm == Some(false) {
        detail.push("Monitoring only: the controller cannot set fans on this host (its iDRAC does not accept the commands), so it reports temperatures and fan speeds but does not control them.".into());
    }

    let state = if age.is_none() {
        detail.push("its status has no readable timestamp".into());
        ThermalState::Down
    } else if age.is_some_and(|a| a > STALE_AFTER_SECS) {
        ThermalState::Stale
    } else {
        match mode.as_deref() {
            Some("critical") => ThermalState::Alarm,
            Some("safe") => ThermalState::Elevated,
            Some("startup") => ThermalState::Starting,
            Some("controlled") if metrics.is_none() => ThermalState::NoData,
            Some("controlled") => ThermalState::Ok,
            Some("unknown") if metrics.is_none() => ThermalState::Down,
            _ => ThermalState::Unknown,
        }
    };
    if state == ThermalState::Down && detail.len() == usize::from(racadm == Some(false)) {
        detail.push("its status said no mode".into());
    }
    let mut r = ThermalReading {
        state,
        mode,
        tier,
        racadm_supported: racadm,
        age_secs: age,
        hottest,
        fans,
        headline: String::new(),
        detail,
        caution: None,
        reboot_blocker: None,
    };
    r.headline = headline(&r);
    r.seal();
    r
}

fn headline(r: &ThermalReading) -> String {
    let temps = r.temperatures_text();
    let fans = match (r.fans.min_rpm, r.fans.max_rpm) {
        (Some(lo), Some(hi)) if lo != hi => format!(", fans {lo} to {hi} rpm"),
        (Some(lo), Some(_)) => format!(", fans {lo} rpm"),
        _ => String::new(),
    };
    let age = r.age_secs.map(human_age).unwrap_or_default();
    let base = match r.state {
        ThermalState::NotInstalled => "No fan controller on this host".to_string(),
        ThermalState::Down => "The fan controller is not answering".to_string(),
        ThermalState::Stale => format!("Fan controller data is stale (last reading {age} ago)"),
        ThermalState::NoData => "The fan controller reports no sensor readings".to_string(),
        ThermalState::Starting => "The fan controller is starting".to_string(),
        ThermalState::Ok => format!("Cooling normal: {temps}{fans}"),
        ThermalState::Elevated if r.racadm_supported == Some(false) => format!("Running warm (safe threshold reached): {temps}{fans}"),
        ThermalState::Elevated => format!("Protective cooling: {temps}{fans}"),
        ThermalState::Alarm => format!("Thermal alarm: {temps}{fans}"),
        ThermalState::Unknown => format!("The fan controller reports an unknown mode ({})", r.mode.as_deref().unwrap_or("none")),
    };
    if r.racadm_supported == Some(false) && !matches!(r.state, ThermalState::NotInstalled | ThermalState::Down) {
        format!("{base} (monitoring only)")
    } else {
        base
    }
}

fn summarise(m: &Value) -> (Hottest, Fans) {
    let num = |v: Option<&Value>| v.and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok());
    // Zero is what a failed read leaves behind; no server component is at 0 C.
    let temp = |v: Option<u32>| v.filter(|t| *t > 0 && *t < 200);
    let array_max =
        |key: &str| m.get(key).and_then(Value::as_array).and_then(|a| a.iter().filter_map(|e| temp(num(e.get("temp_c")))).max());
    let hottest = Hottest {
        gpu_c: array_max("gpus").or_else(|| temp(num(m.get("gpu_c")))),
        cpu_c: array_max("cpus").or_else(|| temp(num(m.get("cpu_c")))),
        disk_c: array_max("disks").or_else(|| temp(num(m.get("disk_c")))),
        inlet_c: temp(num(m.get("inlet_c"))),
    };
    let speeds: Vec<u32> =
        m.get("fans").and_then(Value::as_array).map(|a| a.iter().filter_map(|f| num(f.get("speed_rpm"))).collect()).unwrap_or_default();
    let fans = Fans {
        count: u32::try_from(m.get("fans").and_then(Value::as_array).map_or(0, Vec::len)).unwrap_or(u32::MAX),
        min_rpm: speeds.iter().copied().min(),
        max_rpm: speeds.iter().copied().max(),
        pwm_percent: num(m.get("fan_pwm")).filter(|p| *p <= 100),
    };
    // A fan target means nothing on a host that reports no fans.
    let fans = if fans.count == 0 { Fans { pwm_percent: None, ..fans } } else { fans };
    (hottest, fans)
}

/// Text from a status file is data: keep it short and printable.
fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(80).collect()
}

fn human_age(secs: u64) -> String {
    match secs {
        0..=89 => format!("{secs} s"),
        90..=5399 => format!("{} min", secs.div_ceil(60)),
        5400..=172_799 => format!("{} h", secs.div_ceil(3600)),
        _ => format!("{} days", secs / 86_400),
    }
}

/// `2026-07-23T06:34:00-06:00` (or `Z`, with or without fractional seconds) as seconds since 1970 UTC.
pub fn parse_rfc3339(s: &str) -> Option<i64> {
    let b = s.trim().as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !(b[10] == b'T' || b[10] == b't' || b[10] == b' ') || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<i64> {
        let part = std::str::from_utf8(&b[r]).ok()?;
        part.bytes().all(|c| c.is_ascii_digit()).then(|| part.parse().ok()).flatten()
    };
    let (y, mo, d, h, mi, sec) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let mut i = 19;
    if b.get(i) == Some(&b'.') {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' if i + 1 == b.len() => 0,
        sign @ (b'+' | b'-') if i + 6 == b.len() && b[i + 3] == b':' => {
            let (oh, om) = (n(i + 1..i + 3)?, n(i + 4..i + 6)?);
            if oh > 23 || om > 59 {
                return None;
            }
            let secs = oh * 3600 + om * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec - offset)
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_784_810_040; // 2026-07-23T12:34:00Z

    fn status(mode: &str, stamp: &str, metrics: &str, extra: &str) -> String {
        format!(r#"{{"timestamp":"{stamp}","mode":"{mode}","tier":"floor45","racadm_supported":true,{extra}"metrics":{metrics}}}"#)
    }

    const METRICS: &str = r#"{"gpu_c":32,"gpus":[{"index":0,"name":"G","temp_c":31,"power_w":1.0},{"index":1,"name":"G","temp_c":32,"power_w":1.0}],"cpu_c":60,"cpus":[{"name":"CPU1","temp_c":60},{"name":"CPU2","temp_c":55}],"disk_c":48,"disks":[{"name":"d","temp_c":40},{"name":"e","temp_c":48}],"inlet_c":27,"fan_pwm":45,"fans":[{"name":"F1","speed_rpm":2640,"speed_percent":42},{"name":"F2","speed_rpm":2400,"speed_percent":42}]}"#;

    #[test]
    fn dates_match_the_system_clock() {
        assert_eq!(parse_rfc3339("2026-07-23T06:34:00-06:00"), Some(1_784_810_040));
        assert_eq!(parse_rfc3339("2026-12-04T00:00:00Z"), Some(1_796_342_400));
        assert_eq!(parse_rfc3339("2024-02-29T23:59:59+05:30"), Some(1_709_231_399));
        assert_eq!(parse_rfc3339("2026-12-04T00:00:00.250Z"), Some(1_796_342_400));
    }

    #[test]
    fn malformed_dates_are_refused() {
        for bad in [
            "",
            "yesterday",
            "2026-13-01T00:00:00Z",
            "2026-07-23T25:00:00Z",
            "2026-07-23T06:34:00",
            "2026-07-23T06:34:00+6:00",
            "2026-07-23T06:34:00-24:00",
            "２０２６-07-23T06:34:00Z",
            "2026-07-23T06:34:00Zjunk",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_fresh_controlled_reading_is_normal() {
        let r = reading_from_status(&status("controlled", "2026-07-23T06:33:50-06:00", METRICS, ""), NOW);
        assert_eq!(r.state, ThermalState::Ok);
        assert_eq!((r.hottest.gpu_c, r.hottest.cpu_c, r.hottest.disk_c, r.hottest.inlet_c), (Some(32), Some(60), Some(48), Some(27)));
        assert_eq!((r.fans.count, r.fans.min_rpm, r.fans.max_rpm, r.fans.pwm_percent), (2, Some(2400), Some(2640), Some(45)));
        assert_eq!(r.age_secs, Some(10));
        assert_eq!(r.tier.as_deref(), Some("floor45"));
        assert!(
            r.headline.starts_with("Cooling normal: GPU 32 C, CPU 60 C, disk 48 C, inlet 27 C, fans 2400 to 2640 rpm"),
            "{}",
            r.headline
        );
        assert!(r.caution().is_none() && r.reboot_blocker().is_none() && r.has_sensors());
    }

    #[test]
    fn the_hottest_member_of_each_group_is_reported() {
        let m =
            r#"{"gpu_c":1,"gpus":[{"temp_c":70},{"temp_c":81}],"cpus":[{"temp_c":55},{"temp_c":90}],"disks":[],"inlet_c":27,"fans":[]}"#;
        let r = reading_from_status(&status("controlled", "2026-07-23T06:34:00-06:00", m, ""), NOW);
        assert_eq!((r.hottest.gpu_c, r.hottest.cpu_c, r.hottest.disk_c), (Some(81), Some(90), None));
        assert_eq!(r.fans.count, 0);
    }

    #[test]
    fn critical_mode_is_an_alarm_that_blocks_a_reboot_and_warns_about_an_upgrade() {
        let r = reading_from_status(&status("critical", "2026-07-23T06:34:00-06:00", METRICS, ""), NOW);
        assert_eq!(r.state, ThermalState::Alarm);
        assert!(r.blocks_reboot());
        assert!(r.reboot_blocker().unwrap().starts_with("Thermal alarm:"));
        assert!(r.caution().unwrap().contains("Do not start a long upgrade"));
        assert!(r.headline.starts_with("Thermal alarm:"));
    }

    #[test]
    fn safe_mode_warns_but_does_not_refuse() {
        let r = reading_from_status(&status("safe", "2026-07-23T06:34:00-06:00", METRICS, ""), NOW);
        assert_eq!(r.state, ThermalState::Elevated);
        assert!(!r.blocks_reboot() && r.reboot_blocker().is_none());
        assert!(r.caution().unwrap().contains("protective mode"));
    }

    #[test]
    fn an_old_reading_is_stale_even_when_it_says_critical() {
        let r = reading_from_status(&status("critical", "2026-07-23T06:00:00-06:00", METRICS, ""), NOW);
        assert_eq!(r.state, ThermalState::Stale);
        assert!(!r.blocks_reboot(), "a stale alarm is not an alarm");
        assert!(r.caution().unwrap().contains("34 min old"), "{:?}", r.caution());
        assert!(!r.has_sensors());
    }

    #[test]
    fn the_staleness_limit_is_exact() {
        let at = |secs: i64| reading_from_status(&status("controlled", "2026-07-23T06:34:00-06:00", METRICS, ""), NOW + secs).state;
        assert_eq!(at(120), ThermalState::Ok);
        assert_eq!(at(121), ThermalState::Stale);
        // A reading stamped slightly ahead of the host's clock counts as fresh, not as an error.
        assert_eq!(at(-30), ThermalState::Ok);
    }

    #[test]
    fn a_controller_with_no_metrics_or_an_odd_status_is_flagged_not_trusted() {
        let r = reading_from_status(
            r#"{"timestamp":"2026-07-23T06:34:00-06:00","mode":"controlled","tier":"none","racadm_supported":true,"metrics":null}"#,
            NOW,
        );
        assert_eq!(r.state, ThermalState::NoData);
        assert!(r.tier.is_none() && r.caution().is_some());
        let r = reading_from_status(r#"{"timestamp":"2026-07-23T06:34:00-06:00","mode":"turbo","metrics":{}}"#, NOW);
        assert_eq!(r.state, ThermalState::Unknown);
        assert!(r.caution().unwrap().contains("turbo"));
        let r = reading_from_status(r#"{"mode":"unknown","error":"status json not found"}"#, NOW);
        assert_eq!(r.state, ThermalState::Down);
        assert!(r.detail.iter().any(|d| d.contains("status json not found")));
        let r = reading_from_status(r#"{"timestamp":"2026-07-23T06:34:00-06:00","mode":"startup","metrics":null}"#, NOW);
        assert_eq!(r.state, ThermalState::Starting);
        assert!(r.caution().is_none());
    }

    #[test]
    fn garbage_is_down_not_a_crash() {
        for text in ["", "not json", "[]", "null", "{}", "{\"mode\":5}", &"{".repeat(10_000)] {
            let r = reading_from_status(text, NOW);
            assert_eq!(r.state, ThermalState::Down, "{text:.20}");
            assert!(r.caution().is_some() && !r.blocks_reboot());
        }
    }

    /// The shape a real older rack server with no fan control reports: no GPUs and no fans, a drive slot reading 0, a `tier` of "none", extra `host_info`, and
    /// a controller that cannot set fans, in safe mode because the hottest drive is at its safe threshold.
    #[test]
    fn a_real_status_from_a_host_that_cannot_control_fans_is_warm_not_protected() {
        let text = r#"{"timestamp":"2026-12-04T14:20:45+00:00","mode":"safe","tier":"none","racadm_supported":false,
          "metrics":{"host_info":{"hostname":"x","cpu_usage_percent":0.01},"gpu_c":0,"gpu_w":0.0,"gpus":[],"cpu_c":34,
          "cpus":[{"name":"CPU 1","temp_c":34},{"name":"CPU 2","temp_c":32}],"disk_c":50,
          "disks":[{"name":"Drive Slot 0","temp_c":0},{"name":"Drive Slot 4","temp_c":50},{"name":"Drive Slot 5","temp_c":47}],
          "inlet_c":25,"fan_pwm":0,"fans":[]},"disk_devices_count":7,"lower_candidate":null,"lower_candidate_remaining_sec":null}"#;
        let r = reading_from_status(text, 1_796_394_064);
        assert_eq!(r.state, ThermalState::Elevated);
        assert_eq!((r.hottest.gpu_c, r.hottest.cpu_c, r.hottest.disk_c, r.hottest.inlet_c), (None, Some(34), Some(50), Some(25)));
        assert_eq!((r.fans.count, r.fans.pwm_percent, r.tier.as_deref()), (0, None, None));
        assert_eq!(r.age_secs, Some(19));
        assert!(r.headline.starts_with("Running warm (safe threshold reached): CPU 34 C, disk 50 C, inlet 25 C"), "{}", r.headline);
        assert!(r.headline.ends_with("(monitoring only)"), "{}", r.headline);
        let caution = r.caution.as_deref().unwrap();
        assert!(caution.contains("cannot change fans on this host") && !caution.contains("protective mode"), "{caution}");
        assert!(!r.blocks_reboot(), "a warm host may still be rebooted; only a critical state refuses");
        // the same status in critical mode refuses the reboot and says the controller cannot help
        let hot = reading_from_status(&text.replace("\"safe\"", "\"critical\""), 1_796_394_064);
        assert!(hot.blocks_reboot() && hot.caution.as_deref().unwrap().contains("It cannot change fans on this host."));
    }

    #[test]
    fn a_host_without_fan_control_is_shown_honestly_as_monitoring_only() {
        let text = r#"{"timestamp":"2026-07-23T06:34:00-06:00","mode":"controlled","tier":"floor25","racadm_supported":false,"metrics":{"cpu_c":50,"cpus":[{"name":"CPU1","temp_c":50}],"inlet_c":24,"fans":[{"name":"F","speed_rpm":3000,"speed_percent":30}]}}"#;
        let r = reading_from_status(text, NOW);
        assert_eq!(r.state, ThermalState::Ok);
        assert_eq!(r.racadm_supported, Some(false));
        assert!(r.headline.ends_with("(monitoring only)"), "{}", r.headline);
        assert!(r.detail.iter().any(|d| d.starts_with("Monitoring only")));
    }

    #[test]
    fn zero_and_absurd_temperatures_are_not_readings() {
        let m = r#"{"gpu_c":0,"cpu_c":999,"disk_c":0,"inlet_c":0,"fan_pwm":900,"fans":[{"speed_rpm":0}]}"#;
        let r = reading_from_status(&status("controlled", "2026-07-23T06:34:00-06:00", m, ""), NOW);
        assert_eq!(r.hottest, Hottest::default());
        assert_eq!(r.fans.pwm_percent, None);
    }

    #[test]
    fn text_from_the_status_is_cleaned() {
        let text = format!(r#"{{"timestamp":"2026-07-23T06:34:00-06:00","mode":"con\u0007trolled\n{}","metrics":{{}}}}"#, "x".repeat(500));
        let r = reading_from_status(&text, NOW);
        assert!(r.mode.unwrap().len() <= 80);
    }
}

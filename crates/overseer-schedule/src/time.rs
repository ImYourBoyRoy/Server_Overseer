//! Instants as unix seconds: parsing and formatting without a library, and the window's two edges as instants.

use crate::zone::{Epoch, ZoneRules, instant_of};
use overseer_proto::schedule::{Date, LocalDateTime, TimeOfDay, Window, display_date_from_days};

/// The local calendar date and the seconds into that day for `at` seen at a fixed offset. `None` outside 2000 to 2099.
pub fn local_parts(at: Epoch, offset_secs: i32) -> Option<(Date, u32)> {
    let local = at.checked_add(offset_secs as i64)?;
    let date = Date::from_days(local.div_euclid(86_400))?;
    Some((date, local.rem_euclid(86_400) as u32))
}

/// Any instant as text, even outside 2000 to 2099 (a run late in 2099 can end in 2100). `None` only when the offset
/// pushes the count past what 64 bits hold.
fn text_of(at: Epoch, offset_secs: i32) -> Option<String> {
    let local = at.checked_add(offset_secs as i64)?;
    let (y, m, d) = display_date_from_days(local.div_euclid(86_400));
    let s = local.rem_euclid(86_400);
    Some(format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60))
}

/// `2026-12-04T12:00:00Z`. Always a date and time, so a reader can slice it: the plain calendar continues past 2099.
/// Only a count too large to turn into a date at all (near the 64-bit limit) is written as its number.
pub fn format_utc(at: Epoch) -> String {
    text_of(at, 0).map_or_else(|| at.to_string(), |t| format!("{t}Z"))
}

/// `2026-12-08T03:30:00` for an instant seen at an offset (same rules as [`format_utc`]).
pub fn format_local(at: Epoch, offset_secs: i32) -> String {
    text_of(at, offset_secs).unwrap_or_else(|| at.to_string())
}

/// RFC 3339 (`2026-12-04T12:00Z`, `2026-12-04T12:00:00+02:00`; the seconds are optional) or whole unix seconds.
pub fn parse_instant(text: &str) -> Result<Epoch, String> {
    let t = text.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return t.parse::<i64>().map_err(|_| format!("{text:?} is too large for a time"));
    }
    let bad = || format!("{text:?} is not a time: write 2026-12-04T12:00:00Z (or with an offset such as +02:00) or whole unix seconds");
    let (body, offset) = if let Some(b) = t.strip_suffix('Z').or_else(|| t.strip_suffix('z')) {
        (b, 0i64)
    } else if t.len() > 6 && matches!(t.as_bytes()[t.len() - 6], b'+' | b'-') && t.as_bytes()[t.len() - 3] == b':' {
        let (b, o) = t.split_at(t.len() - 6);
        let digits = |s: &str| s.parse::<i64>().ok().filter(|_| s.bytes().all(|c| c.is_ascii_digit()) && s.len() == 2);
        let (h, m) = (digits(&o[1..3]).ok_or_else(bad)?, digits(&o[4..6]).ok_or_else(bad)?);
        if h > 23 || m > 59 {
            return Err(bad());
        }
        let secs = h * 3600 + m * 60;
        (b, if o.starts_with('-') { -secs } else { secs })
    } else {
        return Err(bad());
    };
    let (date_part, time_part) = body.split_once('T').ok_or_else(bad)?;
    let date = Date::parse(date_part).map_err(|_| bad())?;
    let (hm, sec) = match time_part.len() {
        5 => (time_part, 0i64),
        8 if time_part.as_bytes()[5] == b':' => {
            let s = &time_part[6..];
            if !s.bytes().all(|c| c.is_ascii_digit()) {
                return Err(bad());
            }
            (&time_part[..5], s.parse::<i64>().map_err(|_| bad())?)
        }
        _ => return Err(bad()),
    };
    if sec > 59 {
        return Err(bad());
    }
    let tod = TimeOfDay::parse(hm).map_err(|_| bad())?;
    Ok(date.days_since_epoch() * 86_400 + tod.minutes() as i64 * 60 + sec - offset)
}

/// The window that starts on `start_date`: its start instant and its end instant (on the next day when it crosses
/// midnight). Both go through [`instant_of`], so a clock change can shorten, lengthen or empty it; an empty or inverted
/// result is for the caller to treat as "no instant fits". `None` when the end date is beyond 2099.
pub fn window_bounds(zone: &dyn ZoneRules, w: &Window, start_date: Date) -> Option<(Epoch, Epoch)> {
    let end_date = if w.crosses_midnight() { start_date.add_days(1)? } else { start_date };
    let start = instant_of(zone, LocalDateTime { date: start_date, time: w.from }).0;
    let end = instant_of(zone, LocalDateTime { date: end_date, time: w.to }).0;
    Some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_round_trip_and_parse_every_form() {
        assert_eq!(parse_instant("2026-12-04T12:00:00Z"), Ok(1_796_385_600));
        assert_eq!(parse_instant("2026-12-04T12:00Z"), Ok(1_796_385_600));
        assert_eq!(parse_instant("2026-12-04T14:00:00+02:00"), Ok(1_796_385_600));
        assert_eq!(parse_instant("2026-12-04T06:30:00-05:30"), Ok(1_796_385_600));
        assert_eq!(parse_instant("1796385600"), Ok(1_796_385_600));
        assert_eq!(format_utc(1_796_385_600), "2026-12-04T12:00:00Z");
        assert_eq!(format_local(1_796_385_600, -6 * 3600), "2026-12-04T06:00:00");
        // Past the end of 2099 (a late run's latest start) and before the start of 2000: still a date and time.
        assert_eq!(format_utc(4_102_444_800), "2100-01-01T00:00:00Z");
        assert_eq!(format_local(4_102_444_799, 2 * 3600), "2100-01-01T01:59:59");
        assert_eq!(format_utc(946_684_799), "1999-12-31T23:59:59Z");
        // The largest count is a far-future date; only an offset that overflows the count leaves a bare number.
        assert_eq!(format_utc(i64::MAX), "292277026596-12-04T15:30:07Z");
        assert_eq!(format_local(i64::MAX, 3600), i64::MAX.to_string());
        assert!(format_utc(i64::MIN).ends_with('Z'));
        for bad in [
            "",
            "tomorrow",
            "2026-12-04",
            "2026-12-04T12:00",
            "2026-12-04T25:00Z",
            "2026-12-04T12:00:60Z",
            "2026-12-04 12:00Z",
            "2026-12-04T12:00+2",
        ] {
            assert!(parse_instant(bad).is_err(), "{bad:?}");
        }
    }
}

//! The plain-language sentence: what a schedule does, in words the person who wrote it can check against what they meant.
//! Four parts: when, what runs, what happens when the server was off, which dates are skipped.

use overseer_proto::schedule::civil::{MONTH_NAMES, ordinal};
use overseer_proto::schedule::{Blackout, Date, DayOfMonth, MissedMode, Nth, Rule, Schedule, Step, TimeOfDay, Weekday};
pub use overseer_proto::schedule::{jitter_phrase, minutes_phrase};

/// `a`, `a and b`, `a, b and c`.
fn join_and(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn times(at: &[TimeOfDay]) -> String {
    join_and(&at.iter().map(|t| t.to_string()).collect::<Vec<_>>())
}

fn nth_word(n: Nth) -> &'static str {
    match n {
        Nth::N(1) => "first",
        Nth::N(2) => "second",
        Nth::N(3) => "third",
        Nth::N(4) => "fourth",
        _ => "last",
    }
}

fn interval_phrase(every_minutes: u32) -> String {
    match every_minutes {
        60 => "Every hour".into(),
        1440 => "Every day".into(),
        10_080 => "Every week".into(),
        m if m % 1440 == 0 => format!("Every {} days", m / 1440),
        m if m % 60 == 0 => format!("Every {} hours", m / 60),
        m => format!("Every {m} minutes"),
    }
}

fn when_part(s: &Schedule, zone_label: &str) -> String {
    let j = s.when.jitter_secs;
    let at_phrase = |at: &[TimeOfDay]| {
        if j > 0 { format!(" around {} (up to {} later)", times(at), jitter_phrase(j as u64)) } else { format!(" at {}", times(at)) }
    };
    let mut text = match &s.when.rule {
        Rule::Daily { at } => format!("Every day{}", at_phrase(at)),
        Rule::Weekly { on, at } => {
            let who = if on.len() == 7 {
                "day".to_string()
            } else {
                join_and(&on.iter().map(|d: &Weekday| d.full_name().to_string()).collect::<Vec<_>>())
            };
            format!("Every {who}{}", at_phrase(at))
        }
        Rule::Monthly { days: Some(days), at, .. } => {
            let list: Vec<String> = days
                .iter()
                .map(|d| match d {
                    DayOfMonth::Day(n) => ordinal(*n as u32),
                    DayOfMonth::Last => "last day".into(),
                })
                .collect();
            format!("On the {} of every month{}", join_and(&list), at_phrase(at))
        }
        Rule::Monthly { nth, weekday, at, .. } => {
            let n = nth.map(nth_word).unwrap_or("first");
            let wd = weekday.map(|w| w.full_name()).unwrap_or("day");
            format!("On the {n} {wd} of every month{}", at_phrase(at))
        }
        Rule::Once { on, at } => {
            format!("One time only, on {} {}{}", on.weekday().full_name(), on.long_text(), at_phrase(at))
        }
        Rule::Interval { every_minutes, anchor } => {
            let mut t = format!("{}, starting {} at {}", interval_phrase(*every_minutes), anchor.date.long_text(), anchor.time);
            if j > 0 {
                t.push_str(&format!(" (each run up to {} later)", jitter_phrase(j as u64)));
            }
            t
        }
    };
    text.push_str(&format!(", {zone_label}"));
    if let Some(w) = &s.when.window {
        text.push_str(&format!(", only between {} and {}", w.from, w.to));
    }
    text.push('.');
    text
}

fn per_week(n: u32) -> String {
    match n {
        1 => "once a week".into(),
        2 => "twice a week".into(),
        n => format!("{n} times a week"),
    }
}

fn what_part(s: &Schedule) -> String {
    if s.steps.iter().all(|st| matches!(st, Step::Plan { .. })) {
        return "It only checks for updates and changes nothing.".into();
    }
    let items: Vec<String> = s
        .steps
        .iter()
        .map(|st| match st {
            Step::Plan { .. } => "checks for updates (read-only)".to_string(),
            Step::Apply { options, .. } => format!("installs updates{}", options.describe()),
            Step::RestartServices { .. } => "restarts services that run old code".to_string(),
            Step::Reboot { .. } => {
                let budget = s.limits.max_reboots_per_7d.unwrap_or(1);
                format!("reboots only if a reboot is advised and nothing is busy, at most {}", per_week(budget))
            }
            Step::Task { id, .. } => format!("runs the saved task {id}"),
        })
        .collect();
    // Three or more items (which carry commas of their own) are joined with a serial comma, as in the design's example.
    let joined = match items.as_slice() {
        [a, b] => format!("{a} and {b}"),
        [init @ .., last] if items.len() > 2 => format!("{}, and {last}", init.join(", ")),
        other => other.join(""),
    };
    format!("It {joined}.")
}

fn missed_part(s: &Schedule) -> String {
    let Some(minutes) = s.effective_catch_up_minutes() else {
        return "If the server was off, it does not catch up.".into();
    };
    let within = minutes_phrase(minutes);
    match (s.missed.mode, s.when.window.is_some()) {
        (MissedMode::RunOnceInWindow, true) => format!("If the server was off, it catches up once, inside the window, within {within}."),
        (MissedMode::RunOnceInWindow, false) => format!("If the server was off, it catches up once, within {within}."),
        _ => format!("If the server was off, it catches up once, within {within}, whenever that is."),
    }
}

fn day_month(d: Date) -> String {
    format!("{} {}", d.day(), MONTH_NAMES[d.month() as usize - 1])
}

fn range_text(b: &Blackout) -> String {
    let (f, t) = (b.from, b.to);
    if f == t {
        day_month(f)
    } else if f.year() != t.year() {
        format!("{} to {}", f.long_text(), t.long_text())
    } else if f.month() == t.month() {
        format!("{} to {}", f.day(), day_month(t))
    } else {
        format!("{} to {}", day_month(f), day_month(t))
    }
}

fn blackout_part(s: &Schedule) -> Option<String> {
    let list = &s.when.blackouts;
    match list.len() {
        0 => None,
        1..=5 => Some(format!("Skips {}.", join_and(&list.iter().map(range_text).collect::<Vec<_>>()))),
        n => Some(format!("Skips {n} date ranges.")),
    }
}

/// The sentence for a **valid** document. `zone_label` is the zone's name, `UTC`, or for `host` the words
/// `this server's time zone (Europe/London)` (see [`zone_label`]).
pub fn sentence(s: &Schedule, zone_label: &str) -> String {
    let mut parts = vec![when_part(s, zone_label), what_part(s), missed_part(s)];
    parts.extend(blackout_part(s));
    parts.join(" ")
}

/// How the sentence names the zone: the name itself, or for `host` `this server's time zone (name)`.
pub fn zone_label(tz: &str, resolved: Option<&str>) -> String {
    if tz == "host" {
        match resolved {
            Some(n) => format!("this server's time zone ({n})"),
            None => "this server's time zone".into(),
        }
    } else {
        tz.to_string()
    }
}

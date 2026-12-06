//! Slot generation: the nominal run times of a rule, in strictly increasing instants, one at a time. Crate-private.
//!
//! A slot is a (date, time) on the rule's calendar resolved to an instant by [`instant_of`]. Date rules walk dates one
//! day at a time from a start date; an interval rule is found arithmetically, so an anchor far in the past costs nothing.

use crate::time::local_parts;
use crate::zone::{Epoch, SlotKind, ZoneRules, instant_of};
use overseer_proto::schedule::consts::SEARCH_MAX_DAYS;
use overseer_proto::schedule::preview::Stop;
use overseer_proto::schedule::{Date, DayOfMonth, LocalDateTime, Nth, Rule, TimeOfDay};
use std::collections::VecDeque;

#[derive(Debug, Clone)]
pub(crate) struct Slot {
    /// `2026-12-08T03:30`, or `anchor+17` for an interval.
    pub key: String,
    /// The nominal local date (an interval's: the local date of its instant).
    pub date: Date,
    pub time: TimeOfDay,
    pub base: Epoch,
    pub kind: SlotKind,
    /// Other slots that fell on this instant and were folded into this one.
    pub merged: Vec<String>,
}

pub(crate) struct SlotGen<'a> {
    zone: &'a dyn ZoneRules,
    rule: &'a Rule,
    anchor_epoch: Epoch,
    /// Interval state.
    next_index: i64,
    interval_limit: Epoch,
    /// Date-walk state.
    next_date: Option<Date>,
    pub days_walked: u32,
    raw: VecDeque<Slot>,
    /// Why the generator stopped, once it has.
    pub ended: Option<Stop>,
    /// The latest instant produced (an interval's day count is measured to it).
    pub last_base: Option<Epoch>,
    start_epoch: Epoch,
}

fn local_date_of(zone: &dyn ZoneRules, at: Epoch) -> Option<Date> {
    local_parts(at, zone.offset_at(at).offset_secs).map(|(d, _)| d)
}

impl<'a> SlotGen<'a> {
    /// `from` is the instant the search starts at, `jitter_secs` the schedule's random delay: no slot earlier than
    /// `from - jitter` can still have a start time after `from`.
    pub fn new(zone: &'a dyn ZoneRules, rule: &'a Rule, from: Epoch, jitter_secs: u32) -> SlotGen<'a> {
        let mut g = SlotGen {
            zone,
            rule,
            anchor_epoch: 0,
            next_index: 0,
            interval_limit: from.saturating_add(SEARCH_MAX_DAYS as i64 * 86_400),
            next_date: None,
            days_walked: 0,
            raw: VecDeque::new(),
            ended: None,
            last_base: None,
            start_epoch: from,
        };
        match rule {
            Rule::Interval { every_minutes, anchor } => {
                let step = (*every_minutes as i64).max(1) * 60;
                g.anchor_epoch = instant_of(zone, *anchor).0;
                let earliest = from.saturating_sub(jitter_secs as i64);
                g.next_index = if earliest <= g.anchor_epoch { 0 } else { (earliest - g.anchor_epoch + step - 1) / step };
            }
            Rule::Once { on, .. } => {
                let start = local_date_of(zone, from.saturating_sub(172_800)).unwrap_or(Date::new(2000, 1, 1).expect("valid"));
                g.next_date = Some(if start < *on { *on } else { start });
            }
            _ => {
                let t = from.saturating_sub(172_800);
                g.next_date = match local_date_of(zone, t) {
                    Some(d) => Some(d),
                    // Before 2000 (the search starts at the first date) or after 2099 (nothing to find).
                    None if t < 0 || t < 946_684_800 => Date::new(2000, 1, 1).ok(),
                    None => None,
                };
                if g.next_date.is_none() {
                    g.ended = Some(Stop::Horizon);
                }
            }
        }
        g
    }

    fn matches(&self, d: Date) -> Option<&'a [TimeOfDay]> {
        match self.rule {
            Rule::Daily { at } => Some(at),
            Rule::Weekly { on, at } => on.contains(&d.weekday()).then_some(at.as_slice()),
            Rule::Monthly { days: Some(days), at, .. } => {
                let hit = days.iter().any(|x| match x {
                    DayOfMonth::Day(n) => *n == d.day(),
                    DayOfMonth::Last => d == d.last_of_month(),
                });
                hit.then_some(at.as_slice())
            }
            Rule::Monthly { nth: Some(nth), weekday: Some(wd), at, .. } => {
                let in_week = match nth {
                    Nth::N(n @ 1..=4) => (d.day() as u32 - 1) / 7 + 1 == *n as u32,
                    Nth::Last => d.day() + 7 > Date::days_in_month(d.year(), d.month()),
                    _ => false,
                };
                (d.weekday() == *wd && in_week).then_some(at.as_slice())
            }
            Rule::Monthly { .. } => None,
            Rule::Once { on, at } => (d == *on).then_some(at.as_slice()),
            Rule::Interval { .. } => None,
        }
    }

    /// Fill `raw` with the next date's slots (or a single interval slot); sets `ended` when nothing more comes.
    fn fill(&mut self) {
        while self.raw.is_empty() && self.ended.is_none() {
            if let Rule::Interval { every_minutes, anchor } = self.rule {
                let step = *every_minutes as i64 * 60;
                let base = self.anchor_epoch.saturating_add(self.next_index.saturating_mul(step));
                if base > self.interval_limit {
                    self.ended = Some(Stop::Horizon);
                    return;
                }
                let Some((date, secs)) = local_parts(base, self.zone.offset_at(base).offset_secs) else {
                    self.ended = Some(Stop::Horizon);
                    return;
                };
                let time = TimeOfDay::from_minutes((secs / 60) as u16).unwrap_or(anchor.time);
                self.raw.push_back(Slot {
                    key: format!("anchor+{}", self.next_index),
                    date,
                    time,
                    base,
                    kind: SlotKind::Plain,
                    merged: Vec::new(),
                });
                self.next_index += 1;
                return;
            }
            let Some(date) = self.next_date else {
                self.ended = Some(Stop::Horizon);
                return;
            };
            if let Rule::Once { on, .. } = self.rule
                && date > *on
            {
                self.ended = Some(Stop::NoMoreSlots);
                return;
            }
            if self.days_walked >= SEARCH_MAX_DAYS {
                self.ended = Some(Stop::Horizon);
                return;
            }
            self.days_walked += 1;
            self.next_date = date.add_days(1);
            if let Some(times) = self.matches(date) {
                for t in times {
                    let (base, kind) = instant_of(self.zone, LocalDateTime { date, time: *t });
                    self.raw.push_back(Slot { key: format!("{date}T{t}"), date, time: *t, base, kind, merged: Vec::new() });
                }
            }
        }
    }

    /// The next slot, strictly later than the one before: slots on the same instant are folded into the first.
    pub fn next_slot(&mut self) -> Option<Slot> {
        self.fill();
        let mut slot = self.raw.pop_front()?;
        loop {
            self.fill();
            match self.raw.front() {
                Some(n) if n.base <= slot.base => {
                    let n = self.raw.pop_front().expect("peeked");
                    slot.merged.push(n.key);
                }
                _ => break,
            }
        }
        self.last_base = Some(slot.base);
        Some(slot)
    }

    /// The days the search covered: dates walked, or for an interval the span to the last slot.
    pub fn days(&self) -> u32 {
        match self.rule {
            Rule::Interval { .. } => {
                self.last_base.map(|b| ((b - self.start_epoch).max(0) / 86_400 + 1).min(SEARCH_MAX_DAYS as i64) as u32).unwrap_or(0)
            }
            _ => self.days_walked,
        }
    }
}

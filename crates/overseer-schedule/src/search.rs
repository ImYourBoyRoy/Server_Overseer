//! The bounded next-runs search: blackouts, the window, the random delay's cap, and the work limits. Never panics and
//! never exceeds 50,000 candidate slots or 3660 days.

use crate::slots::{Slot, SlotGen};
use crate::time::{format_local, window_bounds};
use crate::zone::{Epoch, SlotKind, ZoneRules};
use overseer_proto::schedule::consts::{PREVIEW_MAX_ITEMS, SEARCH_MAX_CANDIDATES};
use overseer_proto::schedule::preview::{ClipReason, PreviewItem, PreviewRun, PreviewSkip, RunNote, SkipReason, Stop};
use overseer_proto::schedule::{Schedule, Window};

pub struct SearchInput<'a> {
    pub schedule: &'a Schedule,
    pub zone: &'a dyn ZoneRules,
    pub from: Epoch,
    /// 1 to 20.
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchOutput {
    pub items: Vec<PreviewItem>,
    pub runs: usize,
    pub examined: u32,
    pub days: u32,
    pub stop: Stop,
    pub skipped_blackout: u32,
    pub skipped_window: u32,
}

enum Verdict {
    Run { window_end: Option<Epoch> },
    Skip { reason: SkipReason, empty_window: bool },
}

fn judge(slot: &Slot, schedule: &Schedule, zone: &dyn ZoneRules) -> Verdict {
    if schedule.when.blackouts.iter().any(|b| b.from <= slot.date && slot.date <= b.to) {
        return Verdict::Skip { reason: SkipReason::Blackout, empty_window: false };
    }
    let Some(w) = &schedule.when.window else { return Verdict::Run { window_end: None } };
    judge_window(slot, w, zone)
}

fn judge_window(slot: &Slot, w: &Window, zone: &dyn ZoneRules) -> Verdict {
    // A slot belongs to the window that starts on its own date, unless the window crosses midnight and the slot is
    // before the window's start time: then it belongs to the window that started the day before.
    let start_date = if !w.crosses_midnight() || slot.time >= w.from { Some(slot.date) } else { slot.date.add_days(-1) };
    let Some((ws, we)) = start_date.and_then(|d| window_bounds(zone, w, d)) else {
        return Verdict::Skip { reason: SkipReason::Window, empty_window: false };
    };
    if we <= ws {
        return Verdict::Skip { reason: SkipReason::Window, empty_window: true };
    }
    if ws <= slot.base && slot.base < we {
        Verdict::Run { window_end: Some(we) }
    } else {
        Verdict::Skip { reason: SkipReason::Window, empty_window: false }
    }
}

fn run_item(slot: &Slot, cap: u32, clip: Option<ClipReason>, zone: &dyn ZoneRules) -> PreviewRun {
    let due = slot.base;
    let latest = due + cap as i64;
    let info = zone.offset_at(due);
    let mut notes = Vec::new();
    match slot.kind {
        SlotKind::Gap => notes.push(RunNote::Gap { asked: slot.time.to_string() }),
        SlotKind::Fold => notes.push(RunNote::Fold),
        SlotKind::Plain => {}
    }
    if !slot.merged.is_empty() {
        notes.push(RunNote::Merged { with: slot.merged.clone() });
    }
    if let Some(by) = clip {
        notes.push(RunNote::JitterClipped { cap_secs: cap, by });
    }
    PreviewRun {
        slot: slot.key.clone(),
        weekday: slot.date.weekday(),
        local_due: format_local(due, info.offset_secs),
        local_latest: format_local(latest, zone.offset_at(latest).offset_secs),
        due,
        latest,
        utc_offset_secs: info.offset_secs,
        zone_abbrev: info.abbrev,
        notes,
    }
}

/// Find the next `count` runs strictly after `from` (a run counts as upcoming while its latest possible start is
/// after `from`), folding consecutive skipped slots of one reason into one item.
pub fn next_runs(input: &SearchInput<'_>) -> SearchOutput {
    let schedule = input.schedule;
    let zone = input.zone;
    let from = input.from;
    let count = input.count.clamp(1, 20);
    let jitter = schedule.when.jitter_secs;
    let mut slots = SlotGen::new(zone, &schedule.when.rule, from, jitter);
    let mut items: Vec<PreviewItem> = Vec::new();
    let mut pending: Option<PreviewSkip> = None;
    let (mut runs, mut examined, mut skipped_blackout, mut skipped_window) = (0usize, 0u32, 0u32, 0u32);
    let mut cur = slots.next_slot();

    macro_rules! flush {
        () => {
            if let Some(p) = pending.take() {
                items.push(PreviewItem::Skipped(p));
            }
        };
    }

    let stop = loop {
        let Some(slot) = cur.take() else {
            break slots.ended.unwrap_or(Stop::NoMoreSlots);
        };
        if examined >= SEARCH_MAX_CANDIDATES {
            break Stop::Candidates;
        }
        let next = slots.next_slot();
        examined += 1;
        match judge(&slot, schedule, zone) {
            Verdict::Skip { reason, empty_window } => {
                match reason {
                    SkipReason::Blackout => skipped_blackout += 1,
                    SkipReason::Window => skipped_window += 1,
                }
                if slot.base > from {
                    match pending.as_mut() {
                        Some(p) if p.reason == reason => {
                            p.last_slot = slot.key.clone();
                            p.count += 1;
                            if empty_window && !p.notes.contains(&RunNote::EmptyWindowDay) {
                                p.notes.push(RunNote::EmptyWindowDay);
                            }
                        }
                        _ => {
                            flush!();
                            pending = Some(PreviewSkip {
                                reason,
                                first_slot: slot.key.clone(),
                                last_slot: slot.key.clone(),
                                count: 1,
                                notes: if empty_window { vec![RunNote::EmptyWindowDay] } else { Vec::new() },
                            });
                        }
                    }
                }
            }
            Verdict::Run { window_end } => {
                let window_cap = window_end.map(|we| (we - slot.base - 1).max(0));
                let neighbour_cap = next.as_ref().map(|n| (n.base - slot.base - 1).max(0));
                let mut cap = jitter as i64;
                let mut clip = None;
                if let Some(w) = window_cap
                    && w < cap
                {
                    cap = w;
                    clip = Some(ClipReason::Window);
                }
                if let Some(n) = neighbour_cap
                    && n < cap
                {
                    cap = n;
                    clip = Some(ClipReason::NextRun);
                }
                let cap = cap as u32;
                if slot.base + cap as i64 > from {
                    flush!();
                    items.push(PreviewItem::Run(run_item(&slot, cap, clip, zone)));
                    runs += 1;
                }
            }
        }
        if runs >= count {
            break Stop::Count;
        }
        if items.len() >= PREVIEW_MAX_ITEMS {
            break Stop::Items;
        }
        cur = next;
    };
    flush!();
    SearchOutput { items, runs, examined, days: slots.days(), stop, skipped_blackout, skipped_window }
}

//! Every number of `docs/SCHEDULES.md` in one place: defaults, limits and search budgets.
//!
//! Entries marked "later" belong to a slice that is not built yet (the store, the clock); they are defined now so
//! the document's "one constants file" holds.

pub const YEAR_MIN: i16 = 2000;
pub const YEAR_MAX: i16 = 2099;
/// Most schedules one host may hold (later: the store).
pub const MAX_SCHEDULES: usize = 16;
/// Revisions kept per schedule (later: the store).
pub const MAX_REVISIONS_KEPT: usize = 10;
/// Run records kept (later).
pub const MAX_RUN_RECORDS: usize = 500;
pub const RUN_LOG_MAX_BYTES: usize = 1 << 20;

pub const ID_MAX: usize = 40;
pub const TITLE_MAX: usize = 80;
pub const NOTE_MAX: usize = 500;
pub const WHY_MAX: usize = 80;
pub const TZ_MAX: usize = 64;
pub const AT_MAX: usize = 4;
pub const STEPS_MAX: usize = 6;
pub const BLACKOUTS_MAX: usize = 50;
pub const BLACKOUT_MAX_DAYS: i64 = 366;
pub const DAYS_MAX: usize = 29;

pub const JITTER_MAX_SECS: u32 = 21_600;
pub const INTERVAL_MIN_MINUTES: u32 = 60;
pub const INTERVAL_MAX_MINUTES: u32 = 10_080;
/// A window that lets a step change the server must be at least this long.
pub const WINDOW_MIN_MINUTES_WHEN_MUTATING: u32 = 30;

pub const MAX_START_DELAY: (u32, u32) = (5, 1440);
/// Owner decision 2026-12-06: 180, so the default catch-up (the smaller of this and the grace) is the documented 3 hours.
pub const MAX_START_DELAY_DEFAULT: u32 = 180;
pub const MAX_RUNTIME: (u32, u32) = (30, 1440);
pub const MAX_RUNTIME_DEFAULT: u32 = 240;
pub const MAX_REBOOTS_PER_7D: (u8, u8) = (1, 7);
pub const MIN_GAP: (u32, u32) = (5, 10_080);
pub const MIN_GAP_DEFAULT: u32 = 60;
pub const PAUSE_AFTER_FAILURES: (u8, u8) = (0, 10);
pub const PAUSE_AFTER_FAILURES_DEFAULT: u8 = 3;
pub const GRACE: (u32, u32) = (15, 1440);
pub const GRACE_DEFAULT: u32 = 180;
pub const RETRY_EVERY: (u32, u32) = (1, 120);
pub const RETRY_EVERY_DEFAULT: u32 = 10;
pub const RETRY_FOR: (u32, u32) = (1, 1440);
pub const RETRY_FOR_DEFAULT: u32 = 90;

/// The search looks at most this many days ahead of its start date ...
pub const SEARCH_MAX_DAYS: u32 = 3660;
/// ... and examines at most this many candidate slots (listed or skipped).
pub const SEARCH_MAX_CANDIDATES: u32 = 50_000;
pub const PREVIEW_COUNT: (u8, u8) = (1, 20);
pub const PREVIEW_COUNT_DEFAULT: u8 = 5;
pub const PREVIEW_MAX_ITEMS: usize = 100;
pub const PREVIEW_MAX_FINDINGS: usize = 60;

/// Later: the tick loop wakes at least this often.
pub const TICK_MAX_SECS: u64 = 30;
/// Later: a clock that steps back by more than this is a clock fault.
pub const CLOCK_BACKSTEP_SECS: u64 = 300;
pub const FORWARD_STEP_MAX_HOURS: u64 = 36;
pub const FLEET_OVERLAP_PERCENT: u8 = 25;

/// Protocol bounds are this many times the documented limits (strings, lists), so a draft with mistakes can still be
/// explained by findings while memory stays bounded.
pub const BOUND_FACTOR: usize = 4;

/// The preview's earliest and latest accepted `from`: 2000-01-01T00:00Z and 2100-01-01T00:00Z.
pub const FROM_MIN: i64 = 946_684_800;
pub const FROM_MAX: i64 = 4_102_444_800;

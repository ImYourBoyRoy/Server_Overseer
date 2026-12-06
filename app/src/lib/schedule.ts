// The schedule builder's pure core (SCH-1, preview only): the form's draft, the document it becomes, and the words the
// preview uses. No DOM and no Tauri here, so `pnpm test` covers it. The calendar maths is never done in the window: the
// document goes to the daemon (or the local command) and the answer is only formatted here.
import { SKIPPABLE_STAGES, cleanRunOptions } from './derive.ts';
import type { PreviewItem, PreviewRun, PreviewSkip, Schedule, ScheduleBlackout, ScheduleFinding, ScheduleStep, SkipStage, Weekday } from './types.ts';

/** The status feature string a daemon advertises when it can preview a schedule itself. */
export const PREVIEW_FEATURE = 'schedule-preview/1';

/** Whether the daemon's status says it can preview a schedule itself (an older daemon has no `features` at all). */
export function hostCanPreview(features: readonly string[] | undefined | null): boolean {
  return !!features?.includes(PREVIEW_FEATURE);
}

export const WEEKDAYS: { id: Weekday; short: string; long: string }[] = [
  { id: 'mon', short: 'Mon', long: 'Monday' },
  { id: 'tue', short: 'Tue', long: 'Tuesday' },
  { id: 'wed', short: 'Wed', long: 'Wednesday' },
  { id: 'thu', short: 'Thu', long: 'Thursday' },
  { id: 'fri', short: 'Fri', long: 'Friday' },
  { id: 'sat', short: 'Sat', long: 'Saturday' },
  { id: 'sun', short: 'Sun', long: 'Sunday' },
];

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

export type Pattern = 'daily' | 'weekly' | 'monthly_days' | 'monthly_nth' | 'once' | 'interval';

export const PATTERNS: { id: Pattern; label: string }[] = [
  { id: 'daily', label: 'Every day' },
  { id: 'weekly', label: 'Selected weekdays' },
  { id: 'monthly_days', label: 'Days of the month' },
  { id: 'monthly_nth', label: 'A weekday of the month' },
  { id: 'once', label: 'Once' },
  { id: 'interval', label: 'Every few hours' },
];

export const TIMES_MAX = 4;

export interface DraftBlackout {
  from: string;
  to: string;
  why: string;
}

export interface Draft {
  title: string;
  pattern: Pattern;
  /** `HH:MM`, one to four. Not used by `interval`. */
  times: string[];
  weekdays: Weekday[];
  /** "1, 15, last": text, because thirty-one toggles are worse than a line. */
  monthDays: string;
  nth: number | 'last';
  nthWeekday: Weekday;
  onceDate: string;
  everyHours: number;
  /** `YYYY-MM-DDTHH:MM` in the schedule's time zone. */
  anchor: string;
  /** `UTC`, `host` or an IANA name. */
  tz: string;
  jitterMinutes: number;
  windowOn: boolean;
  windowFrom: string;
  windowTo: string;
  blackouts: DraftBlackout[];
  check: boolean;
  install: boolean;
  safeUpgrade: boolean;
  skip: SkipStage[];
  restart: boolean;
  reboot: boolean;
  /** At most this many reboots in seven days; null leaves the limit unset (a reboot step then needs one: see the findings). */
  rebootsPerWeek: number | null;
}

export function defaultDraft(): Draft {
  return {
    title: 'Nightly updates',
    pattern: 'daily',
    times: ['03:30'],
    weekdays: ['tue', 'thu'],
    monthDays: '1',
    nth: 1,
    nthWeekday: 'tue',
    onceDate: '',
    everyHours: 6,
    anchor: '',
    tz: 'UTC',
    jitterMinutes: 0,
    windowOn: false,
    windowFrom: '02:00',
    windowTo: '05:00',
    blackouts: [],
    check: true,
    install: true,
    safeUpgrade: false,
    skip: [],
    restart: false,
    reboot: false,
    rebootsPerWeek: 1,
  };
}

/** A lowercase slug for the schedule's id: letters, digits and dashes, at most 40, never empty. */
export function slugId(title: string): string {
  const s = title
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40)
    .replace(/-+$/g, '');
  return s || 'draft';
}

const sortedUnique = (xs: string[]) => [...new Set(xs)].sort();

/** The times as the document wants them: ascending, no repeats, blanks dropped. */
export function cleanTimes(times: string[]): string[] {
  return sortedUnique(times.filter((t) => /^\d{2}:\d{2}$/.test(t)));
}

export function cleanWeekdays(days: Weekday[]): Weekday[] {
  return WEEKDAYS.map((d) => d.id).filter((id) => days.includes(id));
}

/** The day list as the document wants it: numbers ascending without repeats, then `last`. `null` when a word is not a day. */
export function parseMonthDays(text: string): (number | 'last')[] | null {
  const words = text
    .split(/[\s,]+/)
    .map((w) => w.trim().toLowerCase())
    .filter(Boolean);
  const nums = new Set<number>();
  let last = false;
  for (const w of words) {
    if (w === 'last') last = true;
    else if (/^\d{1,2}$/.test(w) && Number(w) >= 1 && Number(w) <= 31) nums.add(Number(w));
    else return null;
  }
  const out: (number | 'last')[] = [...nums].sort((a, b) => a - b);
  if (last) out.push('last');
  return out;
}

/** Why the draft cannot be turned into a document yet, or null. The preview is not asked until this is null. */
export function draftGap(d: Draft): string | null {
  if (d.pattern === 'once' && !d.onceDate) return 'Choose the date to see when it runs.';
  if (d.pattern === 'interval' && !d.anchor) return 'Choose the starting date and time to see when it runs.';
  if (d.pattern === 'monthly_days' && parseMonthDays(d.monthDays) === null) return 'Days of the month: write numbers from 1 to 31, or the word last, separated by commas.';
  if (d.windowOn && (!d.windowFrom || !d.windowTo)) return 'Fill in both ends of the window, or turn it off.';
  return null;
}

/** The step list, in the order the document requires: check, install, restart services, reboot. */
export function draftSteps(d: Draft): ScheduleStep[] {
  const steps: ScheduleStep[] = [];
  if (d.check) steps.push({ kind: 'plan' });
  if (d.install) {
    const options = cleanRunOptions({ safe_upgrade: d.safeUpgrade, skip: d.skip });
    steps.push(Object.keys(options).length ? { kind: 'apply', options } : { kind: 'apply' });
  }
  if (d.restart) steps.push({ kind: 'restart_services' });
  if (d.reboot) steps.push({ kind: 'reboot' });
  return steps;
}

/** The document the draft describes. Lists are sorted and unique; blackout rows missing a date are left out. */
export function draftToSchedule(d: Draft, id?: string): Schedule {
  const at = cleanTimes(d.times);
  let rule: Schedule['when']['rule'];
  switch (d.pattern) {
    case 'daily':
      rule = { kind: 'daily', at };
      break;
    case 'weekly':
      rule = { kind: 'weekly', on: cleanWeekdays(d.weekdays), at };
      break;
    case 'monthly_days':
      rule = { kind: 'monthly', days: parseMonthDays(d.monthDays) ?? [], at };
      break;
    case 'monthly_nth':
      rule = { kind: 'monthly', nth: d.nth, weekday: d.nthWeekday, at };
      break;
    case 'once':
      rule = { kind: 'once', on: d.onceDate, at };
      break;
    case 'interval':
      rule = { kind: 'interval', every_minutes: Math.round(d.everyHours * 60), anchor: d.anchor };
      break;
  }
  const blackouts: ScheduleBlackout[] = d.blackouts
    .filter((b) => b.from && b.to)
    .map((b) => (b.why.trim() ? { from: b.from, to: b.to, why: b.why.trim() } : { from: b.from, to: b.to }))
    .sort((a, b) => (a.from < b.from ? -1 : a.from > b.from ? 1 : 0));
  const when: Schedule['when'] = { tz: d.tz.trim() || 'UTC', rule, jitter_secs: Math.max(0, Math.round(d.jitterMinutes * 60)), window: d.windowOn ? { from: d.windowFrom, to: d.windowTo } : null, blackouts };
  const steps = draftSteps(d);
  const doc: Schedule = { id: id ?? slugId(d.title), title: d.title.trim() || 'Untitled schedule', when, steps };
  if (d.reboot && d.rebootsPerWeek !== null) doc.limits = { max_reboots_per_7d: d.rebootsPerWeek };
  return doc;
}

// ---- reading what the preview answered ----

const pad = (n: number) => String(n).padStart(2, '0');

/** `2026-12-08 09:30:00Z` for unix seconds. */
export function utcText(sec: number): string {
  const d = new Date(sec * 1000);
  if (!Number.isFinite(d.getTime())) return String(sec);
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:${pad(d.getUTCSeconds())}Z`;
}

/** `24 Dec 2026` for `2026-12-24` (or a slot key that starts with a date). */
export function dateText(iso: string): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})/.exec(iso);
  if (!m) return iso;
  return `${Number(m[3])} ${MONTHS[Number(m[2]) - 1] ?? m[2]} ${m[1]}`;
}

function offsetText(secs: number): string {
  const a = Math.abs(secs);
  return `${secs < 0 ? '-' : '+'}${pad(Math.floor(a / 3600))}:${pad(Math.floor(a / 60) % 60)}`;
}

const LOCAL_TEXT = /^(\d{4}-\d{2}-\d{2})T(\d{2}:\d{2})/;

/** One run for the table: the local time range with its zone abbreviation (or offset), and the UTC range. */
export function formatRun(run: PreviewRun): { local: string; utc: string; weekday: string } {
  const weekday = WEEKDAYS.find((w) => w.id === run.weekday)?.short ?? run.weekday;
  const abbrev = run.zone_abbrev ?? offsetText(run.utc_offset_secs);
  const a = utcText(run.due);
  const b = utcText(run.latest);
  const utc = run.latest === run.due ? a : a.slice(0, 10) === b.slice(0, 10) ? `${a} to ${b.slice(11)}` : `${a} to ${b}`;
  // The server writes `YYYY-MM-DDTHH:MM:SS` (also for far-future slots such as 2100). Anything else (a bare number
  // for a time it could not write) is never cut at a fixed place: say so and let the UTC column carry the time.
  const due = LOCAL_TEXT.exec(run.local_due);
  const latest = LOCAL_TEXT.exec(run.local_latest);
  if (!due || !latest) return { local: `${weekday} (local time not available)`, utc, weekday };
  const [, date, start] = due;
  const end = latest[1] === date ? latest[2] : `${latest[1]} ${latest[2]}`;
  const local = run.latest === run.due ? `${weekday} ${date} ${start} ${abbrev}` : `${weekday} ${date} ${start}-${end} ${abbrev}`;
  return { local, utc, weekday };
}

/** The row for skipped periods: `Not run (blackout): 24 Dec 2026 to 26 Dec 2026, 3 times`. */
export function formatSkip(s: PreviewSkip): string {
  const why = s.reason === 'blackout' ? 'blackout' : 'outside the window';
  const a = dateText(s.first_slot);
  const b = dateText(s.last_slot);
  const span = a === b ? a : `${a} to ${b}`;
  return `Not run (${why}): ${span}, ${s.count === 1 ? 'once' : `${s.count} times`}`;
}

/** The notes of a run in words (a time that does not exist, a time that happens twice, runs that merged, a clipped delay). */
export function runNotes(run: PreviewRun): string[] {
  return run.notes.map((n) => {
    switch (n.kind) {
      case 'gap':
        return `${n.asked} does not exist that day (clocks go forward); runs at the first moment after`;
      case 'fold':
        return 'This time happens twice (clocks go back); runs at the first one';
      case 'merged':
        return `Same moment as ${n.with.map((w) => w.split('T')[1] ?? w).join(', ')}; they run once`;
      case 'jitter_clipped':
        return n.by === 'window' ? 'The random delay is shortened to stay inside the window' : 'The random delay is shortened so it ends before the next run';
      case 'empty_window_day':
        return 'A clock change leaves the window empty that day';
    }
  });
}

export function isRun(i: PreviewItem): i is PreviewRun {
  return i.kind === 'run';
}

const FIELD_LABELS: [RegExp, (m: RegExpExecArray) => string][] = [
  [/^\/(id|title|note)$/, () => 'Name'],
  [/^\/when\/tz$/, () => 'Time zone'],
  [/^\/when\/rule\/at(\/\d+)?$/, () => 'Times'],
  [/^\/when\/rule\/on(\/\d+)?$/, () => 'Days'],
  [/^\/when\/rule\/(days|nth|weekday)(\/\d+)?$/, () => 'Day of the month'],
  [/^\/when\/rule\/(every_minutes|anchor)$/, () => 'Repeat'],
  [/^\/when\/rule$/, () => 'Pattern'],
  [/^\/when\/jitter_secs$/, () => 'Random delay'],
  [/^\/when\/window(\/.*)?$/, () => 'Window'],
  [/^\/when\/blackouts\/(\d+)(\/.*)?$/, (m) => `Blackout ${Number(m[1]) + 1}`],
  [/^\/when\/blackouts$/, () => 'Blackouts'],
  [/^\/steps\/(\d+)(\/.*)?$/, (m) => `Step ${Number(m[1]) + 1}`],
  [/^\/steps$/, () => 'Steps'],
  [/^\/limits(\/.*)?$/, () => 'Limits'],
  [/^\/missed(\/.*)?$/, () => 'If the server was off'],
  [/^\/retry(\/.*)?$/, () => 'Retry'],
  [/^\/when$/, () => 'Schedule'],
];

/** One finding as the preview shows it: a symbol, the severity in words (colour is never the only signal), the field and the sentence. */
export function describeFinding(f: ScheduleFinding): { icon: string; word: string; field: string; text: string } {
  const icon = f.severity === 'error' ? '✕' : f.severity === 'warning' ? '⚠' : 'ℹ';
  const word = f.severity === 'error' ? 'Error' : f.severity === 'warning' ? 'Warning' : 'Note';
  let field = f.path || 'Schedule';
  for (const [re, label] of FIELD_LABELS) {
    const m = re.exec(f.path);
    if (m) {
      field = label(m);
      break;
    }
  }
  return { icon, word, field, text: f.message };
}

/** Errors first, then warnings, then notes; the order inside each is the daemon's. */
export function orderFindings(list: ScheduleFinding[]): ScheduleFinding[] {
  const rank = { error: 0, warning: 1, info: 2 } as const;
  return list.map((f, i) => ({ f, i })).sort((a, b) => rank[a.f.severity] - rank[b.f.severity] || a.i - b.i).map((x) => x.f);
}

/** Pasted text to a document, with JSON's own words and position on a mistake. The daemon (or the local command) checks the rest. */
export function parseDocument(text: string): { ok: true; schedule: Schedule } | { ok: false; error: string } {
  if (!text.trim()) return { ok: false, error: 'Paste a schedule document (JSON) to preview it.' };
  if (text.length > 256 * 1024) return { ok: false, error: 'That is larger than 256 KiB; a schedule document is never that big.' };
  try {
    const v: unknown = JSON.parse(text);
    if (v === null || typeof v !== 'object' || Array.isArray(v)) return { ok: false, error: 'A schedule document is a JSON object: { "id": …, "title": …, "when": …, "steps": … }.' };
    return { ok: true, schedule: v as Schedule };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

/** The labels of the stages a schedule's install step may skip: the same list as the Update settings card. */
export const SKIP_CHOICES = SKIPPABLE_STAGES;

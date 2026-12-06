// The schedule builder's pure core: the draft to the document for each pattern, the words the preview uses. Neutral names only.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PREVIEW_FEATURE, cleanTimes, hostCanPreview, dateText, defaultDraft, describeFinding, draftGap, draftSteps, draftToSchedule, formatRun, formatSkip, orderFindings, parseDocument, parseMonthDays, runNotes, slugId, utcText } from './schedule.ts';
import type { Draft } from './schedule.ts';
import type { PreviewRun, ScheduleFinding } from './types.ts';

const draft = (over: Partial<Draft> = {}): Draft => ({ ...defaultDraft(), ...over });

const run = (over: Partial<PreviewRun> = {}): PreviewRun => ({
  kind: 'run',
  slot: '2026-12-08T03:30',
  weekday: 'tue',
  local_due: '2026-12-08T03:30:00',
  local_latest: '2026-12-08T03:50:00',
  due: 1796722200,
  latest: 1796723400,
  utc_offset_secs: -21600,
  zone_abbrev: 'CST',
  notes: [],
  ...over,
});

test('the feature string the app looks for is the one the daemon advertises', () => {
  assert.equal(PREVIEW_FEATURE, 'schedule-preview/1');
});

test('support is detected from the status features: absent, empty, another feature or a newer revision means ask this computer', () => {
  assert.equal(hostCanPreview(['schedule-preview/1']), true);
  assert.equal(hostCanPreview(['other/1', 'schedule-preview/1']), true);
  assert.equal(hostCanPreview(undefined), false, 'an older daemon has no features');
  assert.equal(hostCanPreview(null), false);
  assert.equal(hostCanPreview([]), false);
  assert.equal(hostCanPreview(['schedule-preview/2']), false, 'only the revision this window knows');
  assert.equal(hostCanPreview(['schedule-preview']), false);
});

test('a daily draft becomes a daily rule with defaults written out and no limits', () => {
  const s = draftToSchedule(draft());
  assert.deepEqual(s, {
    id: 'nightly-updates',
    title: 'Nightly updates',
    when: { tz: 'UTC', rule: { kind: 'daily', at: ['03:30'] }, jitter_secs: 0, window: null, blackouts: [] },
    steps: [{ kind: 'plan' }, { kind: 'apply' }],
  });
});

test('weekdays are Monday first, unique and independent of the order they were ticked', () => {
  const s = draftToSchedule(draft({ pattern: 'weekly', weekdays: ['sun', 'thu', 'tue', 'thu'] }));
  assert.deepEqual(s.when.rule, { kind: 'weekly', on: ['tue', 'thu', 'sun'], at: ['03:30'] });
});

test('times are sorted, unique and blanks are dropped', () => {
  assert.deepEqual(cleanTimes(['15:00', '03:30', '', '15:00', '9:5']), ['03:30', '15:00']);
  const s = draftToSchedule(draft({ times: ['22:00', '', '03:30', '22:00'] }));
  assert.deepEqual(s.when.rule, { kind: 'daily', at: ['03:30', '22:00'] });
});

test('monthly days: numbers ascending, last at the end, anything else is not a day', () => {
  assert.deepEqual(parseMonthDays('15, 1 last,1'), [1, 15, 'last']);
  assert.deepEqual(parseMonthDays(''), []);
  assert.equal(parseMonthDays('32'), null);
  assert.equal(parseMonthDays('0'), null);
  assert.equal(parseMonthDays('first'), null);
  const s = draftToSchedule(draft({ pattern: 'monthly_days', monthDays: '28, 1' }));
  assert.deepEqual(s.when.rule, { kind: 'monthly', days: [1, 28], at: ['03:30'] });
});

test('the nth weekday of the month carries a number or last, and a weekday', () => {
  assert.deepEqual(draftToSchedule(draft({ pattern: 'monthly_nth', nth: 2, nthWeekday: 'wed' })).when.rule, { kind: 'monthly', nth: 2, weekday: 'wed', at: ['03:30'] });
  assert.deepEqual(draftToSchedule(draft({ pattern: 'monthly_nth', nth: 'last', nthWeekday: 'sun' })).when.rule, { kind: 'monthly', nth: 'last', weekday: 'sun', at: ['03:30'] });
});

test('once carries its date, and an interval counts in minutes from its anchor and has no times', () => {
  assert.deepEqual(draftToSchedule(draft({ pattern: 'once', onceDate: '2027-01-10' })).when.rule, { kind: 'once', on: '2027-01-10', at: ['03:30'] });
  const s = draftToSchedule(draft({ pattern: 'interval', everyHours: 6, anchor: '2026-12-01T00:00' }));
  assert.deepEqual(s.when.rule, { kind: 'interval', every_minutes: 360, anchor: '2026-12-01T00:00' });
});

test('random delay is written in seconds, the window only when it is on, and the zone defaults to UTC', () => {
  const s = draftToSchedule(draft({ jitterMinutes: 20, windowOn: true, windowFrom: '02:00', windowTo: '05:00', tz: '  America/Chicago ' }));
  assert.equal(s.when.jitter_secs, 1200);
  assert.deepEqual(s.when.window, { from: '02:00', to: '05:00' });
  assert.equal(s.when.tz, 'America/Chicago');
  assert.equal(draftToSchedule(draft({ tz: '' })).when.tz, 'UTC');
  assert.equal(draftToSchedule(draft({ windowOn: false })).when.window, null);
});

test('blackouts are sorted by start, rows missing a date are left out and an empty reason is omitted', () => {
  const s = draftToSchedule(
    draft({
      blackouts: [
        { from: '2026-12-24', to: '2026-12-26', why: ' holiday ' },
        { from: '2026-11-26', to: '2026-11-27', why: '' },
        { from: '', to: '2026-12-30', why: 'unfinished' },
      ],
    }),
  );
  assert.deepEqual(s.when.blackouts, [
    { from: '2026-11-26', to: '2026-11-27' },
    { from: '2026-12-24', to: '2026-12-26', why: 'holiday' },
  ]);
});

test('steps come in the document order; install carries only what differs from the device settings', () => {
  assert.deepEqual(draftSteps(draft({ check: true, install: true, restart: true, reboot: true })), [{ kind: 'plan' }, { kind: 'apply' }, { kind: 'restart_services' }, { kind: 'reboot' }]);
  assert.deepEqual(draftSteps(draft({ safeUpgrade: true, skip: ['firmware', 'autoremove', 'firmware'] }))[1], { kind: 'apply', options: { safe_upgrade: true, skip: ['autoremove', 'firmware'] } });
  assert.deepEqual(draftSteps(draft({ check: false, install: false })), []);
});

test('a reboot step carries the weekly limit; without a reboot there are no limits', () => {
  assert.deepEqual(draftToSchedule(draft({ reboot: true, rebootsPerWeek: 2 })).limits, { max_reboots_per_7d: 2 });
  assert.equal(draftToSchedule(draft({ reboot: true, rebootsPerWeek: null })).limits, undefined);
  assert.equal(draftToSchedule(draft({ reboot: false, rebootsPerWeek: 2 })).limits, undefined);
});

test('ids are slugs, never empty, at most 40 characters', () => {
  assert.equal(slugId('Nightly updates!'), 'nightly-updates');
  assert.equal(slugId('  ***  '), 'draft');
  assert.equal(slugId('a'.repeat(60)).length, 40);
  assert.equal(draftToSchedule(draft({ title: '   ' })).title, 'Untitled schedule');
});

test('a draft with a gap says what is missing, and the others are ready', () => {
  assert.match(draftGap(draft({ pattern: 'once' })) ?? '', /date/);
  assert.match(draftGap(draft({ pattern: 'interval' })) ?? '', /starting date/);
  assert.match(draftGap(draft({ pattern: 'monthly_days', monthDays: 'x' })) ?? '', /1 to 31/);
  assert.match(draftGap(draft({ windowOn: true, windowTo: '' })) ?? '', /window/);
  assert.equal(draftGap(draft()), null);
  assert.equal(draftGap(draft({ pattern: 'once', onceDate: '2027-01-10' })), null);
});

test('a run is shown in local time first with the zone abbreviation, then in UTC', () => {
  const f = formatRun(run());
  assert.equal(f.local, 'Tue 2026-12-08 03:30-03:50 CST');
  assert.equal(f.utc, '2026-12-08 09:30:00Z to 09:50:00Z');
  assert.equal(f.weekday, 'Tue');
});

test('no random delay prints one time; a zone with no abbreviation prints its offset; a range past midnight prints both dates', () => {
  const one = formatRun(run({ latest: 1796722200, local_latest: '2026-12-08T03:30:00' }));
  assert.equal(one.local, 'Tue 2026-12-08 03:30 CST');
  assert.equal(one.utc, '2026-12-08 09:30:00Z');
  assert.equal(formatRun(run({ zone_abbrev: null, utc_offset_secs: 19800 })).local, 'Tue 2026-12-08 03:30-03:50 +05:30');
  assert.equal(formatRun(run({ zone_abbrev: null, utc_offset_secs: -3600 })).local.endsWith('-01:00'), true);
  const late = formatRun(run({ local_due: '2026-12-08T23:50:00', local_latest: '2026-12-09T00:10:00', due: 1796795400, latest: 1796796600 }));
  assert.equal(late.local, 'Tue 2026-12-08 23:50-2026-12-09 00:10 CST');
  assert.equal(late.utc, '2026-12-09 05:50:00Z to 06:10:00Z');
});

test('a far-future run (2100) reads like any other, and a local time that is not text is never cut apart', () => {
  const far = formatRun(run({ local_due: '2099-12-31T23:00:00', local_latest: '2100-01-01T01:00:00', due: 4102441200, latest: 4102448400, zone_abbrev: null, utc_offset_secs: 0 }));
  assert.equal(far.local, 'Tue 2099-12-31 23:00-2100-01-01 01:00 +00:00');
  assert.equal(far.utc, '2099-12-31 23:00:00Z to 2100-01-01 01:00:00Z');
  const bare = formatRun(run({ local_due: '4102441200', local_latest: '4102448400', due: 4102441200, latest: 4102448400 }));
  assert.equal(bare.local, 'Tue (local time not available)');
  assert.equal(bare.utc, '2099-12-31 23:00:00Z to 2100-01-01 01:00:00Z');
  assert.equal(utcText(Number.MAX_SAFE_INTEGER), String(Number.MAX_SAFE_INTEGER), 'a time outside the calendar is printed as the number it is');
});

test('utc and date text', () => {
  assert.equal(utcText(0), '1970-01-01 00:00:00Z');
  assert.equal(utcText(1796722200), '2026-12-08 09:30:00Z');
  assert.equal(dateText('2026-12-24'), '24 Dec 2026');
  assert.equal(dateText('2026-12-24T03:30'), '24 Dec 2026');
  assert.equal(dateText('anchor+17'), 'anchor+17');
});

test('skipped periods read as one line, with the count', () => {
  assert.equal(formatSkip({ kind: 'skipped', reason: 'blackout', first_slot: '2026-12-24T03:30', last_slot: '2026-12-26T03:30', count: 3 }), 'Not run (blackout): 24 Dec 2026 to 26 Dec 2026, 3 times');
  assert.equal(formatSkip({ kind: 'skipped', reason: 'blackout', first_slot: '2026-12-24T03:30', last_slot: '2026-12-24T03:30', count: 1 }), 'Not run (blackout): 24 Dec 2026, once');
  assert.match(formatSkip({ kind: 'skipped', reason: 'window', first_slot: '2026-03-08T02:30', last_slot: '2026-03-08T02:30', count: 1 }), /outside the window/);
});

test('run notes are sentences', () => {
  const notes = runNotes(run({ notes: [{ kind: 'gap', asked: '02:30' }, { kind: 'fold' }, { kind: 'merged', with: ['2026-12-08T03:30'] }, { kind: 'jitter_clipped', cap_secs: 60, by: 'window' }, { kind: 'jitter_clipped', cap_secs: 60, by: 'next_run' }, { kind: 'empty_window_day' }] }));
  assert.equal(notes.length, 6);
  assert.match(notes[0], /02:30 does not exist/);
  assert.match(notes[1], /twice/);
  assert.match(notes[2], /03:30/);
  assert.match(notes[3], /window/);
  assert.match(notes[4], /next run/);
  assert.match(notes[5], /empty/);
});

const finding = (severity: ScheduleFinding['severity'], path: string, message = 'm'): ScheduleFinding => ({ severity, code: 'x', path, message });

test('a finding names its field and carries a symbol and a word besides colour', () => {
  assert.deepEqual(describeFinding(finding('error', '/when/rule/at/1', 'Two times are the same')), { icon: '✕', word: 'Error', field: 'Times', text: 'Two times are the same' });
  assert.equal(describeFinding(finding('warning', '/when/blackouts/2')).field, 'Blackout 3');
  assert.equal(describeFinding(finding('info', '/steps/0')).field, 'Step 1');
  assert.equal(describeFinding(finding('warning', '/when/tz')).word, 'Warning');
  assert.equal(describeFinding(finding('info', '/when/tz')).icon, 'ℹ');
  assert.equal(describeFinding(finding('error', '/limits/max_reboots_per_7d')).field, 'Limits');
  assert.equal(describeFinding(finding('error', '/something/new')).field, '/something/new', 'an unknown path is shown as it is');
});

test('findings are listed errors first, warnings next, notes last, otherwise in the daemons order', () => {
  const list = [finding('info', '/a'), finding('warning', '/b'), finding('error', '/c'), finding('info', '/d'), finding('error', '/e')];
  assert.deepEqual(orderFindings(list).map((f) => f.path), ['/c', '/e', '/b', '/a', '/d']);
});

test('pasted text: valid JSON objects pass, everything else says why', () => {
  const ok = parseDocument('{"id":"a","title":"A","when":{"tz":"UTC","rule":{"kind":"daily","at":["03:30"]}},"steps":[{"kind":"plan"}]}');
  assert.equal(ok.ok, true);
  assert.equal(parseDocument('').ok, false);
  const bad = parseDocument('{"id": ');
  assert.equal(bad.ok, false);
  assert.ok(!bad.ok && bad.error.length > 0);
  assert.ok(!parseDocument('[1]').ok);
  assert.ok(!parseDocument('null').ok);
  assert.match((parseDocument('x'.repeat(300 * 1024)) as { error: string }).error, /256 KiB/);
});

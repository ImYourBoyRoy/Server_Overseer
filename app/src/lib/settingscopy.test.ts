// The copy core (docs/SETTINGS_COPY.md 6.1, cases 1 to 17), the undo table, and the two readers. Neutral names only.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { handRuleLines, normalizeSettings } from './derive.ts';
import { ALL_FIELDS, classifyUndo, confirmation, limiter, orderTargets, planCopy, planUndo, readFailure, readPackageStates, readSettings, recordProblem, sameIgnoringStamps, sourceNotes } from './settingscopy.ts';
import type { CopyFields, CopyOptions, SourceDoc, TargetFacts } from './settingscopy.ts';
import type { PackageState, Reply, SettingsInfo, UpdateSettings } from './types.ts';

const settings = (over: Partial<UpdateSettings> = {}): UpdateSettings => ({ upgrade_mode: 'full', cache_clean: 'all', skip: [], locks: [], ...over });
const lock = (package_: string, version?: string, since?: string) => ({ package: package_, ...(version ? { version } : {}), ...(since ? { since } : {}) });
const info = (managed: UpdateSettings, over: Partial<SettingsInfo> = {}): SettingsInfo => ({ revision: 'rev1', path: '/etc/fleet.policy', exists: true, managed, file: { hold: [], skip: [] }, locks_applied: [], writable: true, note: '', ...over });
const target = (managed: UpdateSettings = settings(), over: Partial<TargetFacts> & { file?: SettingsInfo['file'] } = {}): TargetFacts => ({ info: info(managed, over.file ? { file: over.file } : {}), states: null, pending: {}, ...(over.states !== undefined ? { states: over.states } : {}), ...(over.pending ? { pending: over.pending } : {}) });
const installed = (...pairs: [string, string | null][]): PackageState[] => pairs.map(([package_, v]) => ({ package: package_, installed: v }));
const opts = (over: { strategy?: CopyOptions['strategy']; fields?: Partial<CopyFields> } = {}): CopyOptions => ({ strategy: over.strategy ?? 'add', fields: { ...ALL_FIELDS, ...(over.fields ?? {}) } });
const src = (s: UpdateSettings, file?: SettingsInfo['file']): SourceDoc => ({ settings: s, ...(file ? { file } : {}) });

const SOURCE = settings({ upgrade_mode: 'safe', cache_clean: 'obsolete', skip: ['firmware'], locks: [lock('a', '1.0-1', '2026-01-01'), lock('b', '2.0-1', '2026-01-02')] });

test('1. a default target becomes the source, lock stamps absent, with one sentence per change', () => {
  const p = planCopy(src(SOURCE), target(settings(), { states: installed(['a', '1.0-1'], ['b', '2.0-1']) }));
  assert.equal(p.state, 'ready');
  assert.deepEqual(p.result, { upgrade_mode: 'safe', cache_clean: 'obsolete', skip: ['firmware'], locks: [{ package: 'a' }, { package: 'b' }] }, 'no version or date is sent: the target stamps its own');
  assert.equal(p.sentences.length, 5);
  assert.match(p.sentences[0], /never remove an installed package/);
  assert.match(p.sentences[1], /keep still-current packages/);
  assert.match(p.sentences[2], /“Firmware” will no longer run/);
  assert.match(p.sentences[3], /^Lock a:/);
  assert.match(p.sentences[4], /^Lock b:/);
  assert.deepEqual(p.newLocks, ['a', 'b']);
  assert.match(p.rows[0].text, /Lock a at 1\.0-1/);
});

test('2. a target that differs only in lock dates is already identical, and no write is planned', () => {
  const t = settings({ upgrade_mode: 'safe', cache_clean: 'obsolete', skip: ['firmware'], locks: [lock('a', '1.0-1', '2025-05-05'), lock('b', '2.0-9', '2025-05-06')] });
  const p = planCopy(src(SOURCE), target(t, { states: installed(['a', '2.0-9'], ['b', '2.0-9']) }));
  assert.equal(p.state, 'in_sync');
  assert.equal(p.text, 'Already identical');
  assert.deepEqual(p.sentences, []);
  assert.equal(confirmation([p]).writes, 0);
});

test('3. add: the target keeps its own locks and gains the source\'s; nothing is released', () => {
  const p = planCopy(src(settings({ locks: [lock('a')] })), target(settings({ locks: [lock('c', '3.0', '2025-01-01')] }), { states: installed(['a', '1.0']) }));
  assert.deepEqual(p.result.locks.map((l) => l.package), ['a', 'c']);
  assert.deepEqual(p.result.locks[1], lock('c', '3.0', '2025-01-01'), 'its own record for c is kept');
  assert.ok(!p.sentences.some((s) => /^Unlock/.test(s)));
  assert.equal(p.needsTyped, false);
});

test('4. make identical releases the target-only lock, names it, and needs the typed phrase', () => {
  const p = planCopy(src(settings({ locks: [lock('a')] })), target(settings({ locks: [lock('c', '3.0', '2025-01-01')] }), { states: installed(['a', '1.0']) }), opts({ strategy: 'identical' }));
  assert.deepEqual(p.result.locks, [{ package: 'a' }]);
  assert.ok(p.sentences.some((s) => /^Unlock c:/.test(s)));
  assert.deepEqual(p.releases.locks, ['c']);
  assert.equal(p.needsTyped, true);
  assert.equal(confirmation([p]).phrase, 'copy settings to 1 server');
});

test('5. add: skipped stages are the union, in run order', () => {
  const p = planCopy(src(settings({ skip: ['firmware'] })), target(settings({ skip: ['snap-prune'] })));
  assert.deepEqual(p.result.skip, ['snap-prune', 'firmware']);
  assert.equal(p.releases.stages.length, 0);
});

test('6. make identical turns the target\'s own skipped stage back on, and says so', () => {
  const p = planCopy(src(settings({ skip: ['firmware'] })), target(settings({ skip: ['snap-prune'] })), opts({ strategy: 'identical' }));
  assert.deepEqual(p.result.skip, ['firmware']);
  assert.ok(p.sentences.includes('“Remove old snap revisions” will run again.'));
  assert.equal(p.needsTyped, true);
});

test('7. a lock for a package that is not installed is skipped, listed, and never sent; alone it leaves the target in sync', () => {
  const p = planCopy(src(settings({ locks: [lock('a')] })), target(settings(), { states: installed(['a', null]) }));
  assert.equal(p.rows[0].status, 'not_installed');
  assert.match(p.rows[0].text, /Not installed here|not installed here/);
  assert.equal(p.rows[0].selectable, false);
  assert.deepEqual(p.result.locks, []);
  assert.equal(p.state, 'in_sync');
  assert.ok(p.notes.some((n) => /Nothing to lock here/.test(n)));
});

test('8. a lock whose installed version differs from the source\'s record is unticked, with both versions, and absent from the result until ticked', () => {
  const s = src(settings({ locks: [lock('a', '1.2-3')] }));
  const t = target(settings(), { states: installed(['a', '1.4-1']) });
  const off = planCopy(s, t);
  assert.equal(off.rows[0].status, 'differs');
  assert.equal(off.rows[0].ticked, false);
  assert.match(off.rows[0].text, /Source holds 1\.2-3; this server has 1\.4-1, so the lock pins 1\.4-1/);
  assert.deepEqual(off.result.locks, []);
  assert.equal(off.warnings.length, 1);
  assert.equal(off.warnings[0].red, false);
  const on = planCopy(s, t, opts(), { a: true });
  assert.deepEqual(on.result.locks, [{ package: 'a' }]);
  assert.equal(on.needsTyped, false, 'a version difference alone does not need the phrase');
});

test('9. a lock with a pending security update is red, unticked, and needs the typed phrase once ticked', () => {
  const s = src(settings({ locks: [lock('a', '1.0')] }));
  const t = target(settings(), { states: installed(['a', '1.0']), pending: { a: { security: true, version: '1.0-2' } } });
  const off = planCopy(s, t);
  assert.equal(off.rows[0].status, 'security');
  assert.equal(off.rows[0].ticked, false);
  assert.equal(off.warnings[0].red, true);
  assert.match(off.warnings[0].text, /Locking leaves the security update to 1\.0-2 uninstalled/);
  assert.equal(off.state, 'in_sync');
  assert.equal(off.needsTyped, false);
  const on = planCopy(s, t, opts(), { a: true });
  assert.deepEqual(on.result.locks, [{ package: 'a' }]);
  assert.equal(on.redTicked, true);
  assert.equal(on.needsTyped, true);
  assert.ok(confirmation([on]).why.some((w) => /security update/.test(w)));
});

test('10. a lock already held by a hand-written rule is included, with a note', () => {
  const s = src(settings({ locks: [lock('nvidia-driver-590')] }));
  const exact = planCopy(s, target(settings(), { file: { hold: ['nvidia-driver-590'], skip: [] }, states: installed(['nvidia-driver-590', '590.1']) }));
  assert.deepEqual(exact.result.locks, [{ package: 'nvidia-driver-590' }]);
  assert.match(exact.notes.join(' '), /Already held by this server's own rules/);
  const glob = planCopy(s, target(settings(), { file: { hold: ['nvidia-*'], skip: [] }, states: installed(['nvidia-driver-590', '590.1']) }));
  assert.equal(glob.rows[0].status, 'hand');
  assert.equal(glob.rows[0].ticked, true);
});

test('11. an unticked field leaves the target as it is', () => {
  const p = planCopy(src(SOURCE), target(settings(), { states: installed(['a', '1.0-1'], ['b', '2.0-1']) }), opts({ fields: { upgradeMode: false } }));
  assert.equal(p.result.upgrade_mode, 'full');
  assert.equal(p.result.cache_clean, 'obsolete');
  const none = planCopy(src(SOURCE), target(settings()), opts({ fields: { upgradeMode: false, cacheMode: false, skip: false, locks: false } }));
  assert.equal(none.state, 'in_sync');
  assert.deepEqual(none.rows, [], 'with locks unticked there are no lock rows at all');
});

test('12. the target\'s own rules force safe: the result is full, with the note', () => {
  const p = planCopy(src(settings({ upgrade_mode: 'full' })), target(settings({ upgrade_mode: 'safe' }), { file: { hold: [], skip: [], upgrade_mode: 'safe' } }));
  assert.equal(p.result.upgrade_mode, 'full');
  assert.ok(p.notes.some((n) => /forced by this server's own rules/.test(n)));
  assert.equal(p.loosens, true);
  assert.equal(p.needsTyped, true, 'going from safe to full is a loosening');
});

test('13. the source\'s hand-written rules are listed as not copied and are nowhere in the result', () => {
  const file = { hold: ['nvidia-*'], skip: ['firmware'], upgrade_mode: 'safe' as const };
  const notes = sourceNotes(src(settings(), file));
  assert.deepEqual(notes.notCopied, handRuleLines(file));
  assert.match(notes.notCopied.join(' '), /Locked by hand: nvidia-\*/);
  const p = planCopy(src(settings(), file), target());
  assert.deepEqual(p.result, settings(), 'nothing from the hand rules travels');
  assert.equal(JSON.stringify(p.result).includes('nvidia'), false);
});

test('14. the order of the source\'s locks does not change the result', () => {
  const a = planCopy(src(settings({ locks: [lock('b'), lock('a'), lock('c')] })), target());
  const b = planCopy(src(settings({ locks: [lock('c'), lock('b'), lock('a')] })), target());
  assert.deepEqual(a.result, b.result);
  assert.deepEqual(a.result.locks.map((l) => l.package), ['a', 'b', 'c']);
});

test('15. without package states nothing is checked, every lock row says so, and no lock is dropped', () => {
  const p = planCopy(src(settings({ locks: [lock('a', '1.0'), lock('b')] })), target(settings(), { states: null }));
  assert.deepEqual(p.result.locks, [{ package: 'a' }, { package: 'b' }]);
  assert.ok(p.rows.every((r) => !r.checked && /not checked/.test(r.text) && r.status === 'new'));
  assert.ok(p.notes.some((n) => /not checked|were not checked/.test(n)));
  // A daemon that answered for only some names: the others are "not checked", still not dropped.
  const some = planCopy(src(settings({ locks: [lock('a'), lock('b')] })), target(settings(), { states: installed(['a', null]) }));
  assert.deepEqual(some.result.locks, [{ package: 'b' }]);
  assert.equal(some.rows[0].status, 'not_installed');
  assert.match(some.rows[1].text, /not checked/);
  // The security check does not depend on package states.
  const sec = planCopy(src(settings({ locks: [lock('a')] })), target(settings(), { states: null, pending: { a: { security: true } } }));
  assert.equal(sec.rows[0].status, 'security');
});

test('16. the typed phrase: three written servers need none, four need the count, and flags need it at any count', () => {
  const plain = planCopy(src(settings({ cache_clean: 'obsolete' })), target());
  assert.equal(plain.needsTyped, false);
  assert.equal(confirmation([plain, plain, plain]).phrase, '');
  assert.equal(confirmation([plain, plain, plain]).writes, 3);
  assert.equal(confirmation([plain, plain, plain, plain]).phrase, 'copy settings to 4 servers');
  const synced = planCopy(src(settings()), target());
  assert.equal(confirmation([plain, plain, plain, synced, synced]).phrase, '', 'servers that are already identical are not written and not counted');
  const release = planCopy(src(settings()), target(settings({ locks: [lock('x', '1')] })), opts({ strategy: 'identical' }));
  assert.equal(confirmation([release]).phrase, 'copy settings to 1 server');
});

test('17. a record that would not fit in the run history is refused before anything starts', () => {
  const big = (n: number): UpdateSettings => settings({ locks: Array.from({ length: 256 }, (_, i) => lock(`pkg-${n}-${i}`, '1.2.3-4ubuntu5.6', '2026-12-06')) });
  const many = Array.from({ length: 8 }, (_, i) => ({ host: `h${i}`, name: `h${i}`, before: big(i), result: big(i + 100), revision: 'a'.repeat(64) }));
  assert.match(recordProblem(many), /Too much to record for undo; copy to fewer servers at once/);
  assert.equal(recordProblem(many.slice(0, 1).map((m) => ({ ...m, before: settings(), result: settings({ cache_clean: 'obsolete' }) }))), '');
  assert.equal(recordProblem(Array.from({ length: 20 }, (_, i) => ({ host: `h${i}`, name: `h${i}`, before: settings(), result: settings({ locks: [lock('a'), lock('b')] }), revision: 'a'.repeat(64) }))), '', 'a typical fleet fits easily');
});

// ---- more of the pure core ---------------------------------------------------------------------------------------

test('a source lock the target already holds is left alone: no sentence, its own record kept, even when versions differ', () => {
  const p = planCopy(src(settings({ locks: [lock('a', '1.0')] })), target(settings({ locks: [lock('a', '9.9', '2024-02-02')] }), { states: installed(['a', '9.9']) }));
  assert.equal(p.rows[0].status, 'already');
  assert.equal(p.state, 'in_sync');
  assert.deepEqual(p.result.locks, [lock('a', '9.9', '2024-02-02')]);
  assert.deepEqual(p.warnings, []);
});

test('make identical keeps a lock the source also has, even if it would be flagged for a new target', () => {
  const p = planCopy(src(settings({ locks: [lock('a', '1.0'), lock('b')] })), target(settings({ locks: [lock('a', '2.0', '2024-02-02'), lock('z', '1', '2024-01-01')] }), { states: installed(['a', '2.0'], ['b', '1.0']) }), opts({ strategy: 'identical' }));
  assert.deepEqual(p.result.locks.map((l) => l.package), ['a', 'b']);
  assert.deepEqual(p.releases.locks, ['z']);
});

test('safe from a full target warns that removal-requiring upgrades are kept back; many new locks warn about time', () => {
  const p = planCopy(src(settings({ upgrade_mode: 'safe', locks: Array.from({ length: 21 }, (_, i) => lock(`p${String(i).padStart(2, '0')}`)) })), target());
  assert.ok(p.warnings.some((w) => /never removes a package/.test(w.text)));
  assert.ok(p.warnings.some((w) => /21 new locks/.test(w.text)));
  assert.equal(p.loosens, false);
});

test('new mode words into a block that had none are flagged for the old-tool notice', () => {
  assert.equal(planCopy(src(settings({ upgrade_mode: 'safe' })), target()).writesNewWords, true);
  assert.equal(planCopy(src(settings({ cache_clean: 'obsolete' })), target()).writesNewWords, true);
  assert.equal(planCopy(src(settings({ skip: ['firmware'] })), target()).writesNewWords, false, 'skip-stage is older grammar');
  assert.equal(planCopy(src(settings({ upgrade_mode: 'safe' })), target(settings({ upgrade_mode: 'safe' }))).writesNewWords, false);
  assert.equal(confirmation([planCopy(src(settings({ upgrade_mode: 'safe' })), target())]).legacyNotice, true);
});

test('the source is never read from the input document by reference, and a reactive-style object is fine', () => {
  const s = settings({ locks: [lock('a')] });
  const p = planCopy(src(s), target());
  p.result.locks.push(lock('z'));
  assert.equal(s.locks.length, 1);
  assert.equal(sameIgnoringStamps(s, settings({ locks: [lock('a', '1', '2')] })), true);
  assert.equal(sameIgnoringStamps(s, settings({ locks: [lock('b')] })), false);
});

test('a source with an unusable lock name or a very long lock list is flagged', () => {
  const n = sourceNotes(src(settings({ locks: [lock('Bad Name'), ...Array.from({ length: 30 }, (_, i) => lock(`p${String(i).padStart(2, '0')}`))] })));
  assert.equal(n.problems.length, 1);
  assert.match(n.warnings[0], /locks 31 applications/);
});

test('the run starts with servers that gain a lock and have updates waiting, and ends with those that only release', () => {
  const gain = planCopy(src(settings({ locks: [lock('a')] })), target());
  const none = planCopy(src(settings({ cache_clean: 'obsolete' })), target());
  const release = planCopy(src(settings()), target(settings({ locks: [lock('x', '1')] })), opts({ strategy: 'identical' }));
  const order = orderTargets([
    { name: 'spare', plan: release, pending: {} },
    { name: 'laptop', plan: none, pending: {} },
    { name: 'fileserver', plan: gain, pending: {} },
    { name: 'builder', plan: gain, pending: { a: { security: false } } },
  ]).map((t) => t.name);
  assert.deepEqual(order, ['builder', 'fileserver', 'laptop', 'spare']);
});

// ---- undo --------------------------------------------------------------------------------------------------------

const rec = (over = {}) => ({ before: settings({ locks: [lock('c', '3.0', '2025-01-01')] }), result: settings({ locks: [lock('a')] }), revision_before: 'r0', revision_after: 'r1', ...over });

test('undo: the three rows of the table, and a host that is already as before', () => {
  const now = (managed: UpdateSettings, revision: string) => info(managed, { revision });
  assert.equal(classifyUndo(rec(), now(settings({ locks: [lock('a', '1.0', '2026-01-01')] }), 'r1')), 'undo');
  assert.equal(classifyUndo(rec(), now(settings({ locks: [lock('a', '1.0', '2026-01-01')] }), 'r7')), 'file_changed');
  assert.equal(classifyUndo(rec(), now(settings({ locks: [lock('a'), lock('q')] }), 'r1')), 'moved_on');
  assert.equal(classifyUndo(rec(), now(settings({ locks: [lock('c')] }), 'r1')), 'already');
});

test('undo restores the saved settings; a lock the host no longer holds is re-held without its old version and date', () => {
  const u = rec();
  const p = planUndo(u, info(settings({ locks: [lock('a', '1.0', '2026-01-01')] }), { revision: 'r1' }));
  assert.equal(p.cls, 'undo');
  assert.deepEqual(p.result.locks, [{ package: 'c' }], 'the recorded 3.0 is not claimed: the package may have been upgraded since');
  assert.deepEqual(p.relocked, ['c']);
  assert.ok(p.sentences.some((s) => /^Unlock a:/.test(s)));
  assert.ok(p.sentences.some((s) => /^Lock c:/.test(s)));
  assert.equal(p.needsTyped, true, 'undoing a copy that added a lock releases it');
  assert.equal(p.expectRevision, 'r1');
});

test('undo keeps the host\'s own record for a lock it still holds', () => {
  const u = rec({ before: settings({ locks: [lock('a', '0.9', '2020-01-01')] }), result: settings({ locks: [lock('a')], cache_clean: 'obsolete' }) });
  const p = planUndo(u, info(settings({ locks: [lock('a', '1.0', '2026-01-01')], cache_clean: 'obsolete' }), { revision: 'r1' }));
  assert.deepEqual(p.result.locks, [lock('a', '1.0', '2026-01-01')]);
  assert.deepEqual(p.relocked, []);
});

test('an undo that releases a lock asks for its own phrase, so the person types what they are doing', () => {
  const p = planUndo(rec(), info(settings({ locks: [lock('a', '1.0', '2026-01-01')] }), { revision: 'r1' }));
  assert.equal(confirmation([p], true).phrase, 'undo settings copy on 1 server');
  assert.equal(confirmation([p]).phrase, 'copy settings to 1 server');
});

// ---- the readers -------------------------------------------------------------------------------------------------

const upd = (i: SettingsInfo): Reply => ({ kind: 'update_settings', info: i });

test('a read is classified: old daemon, file problem, busy, unreachable', async () => {
  const fail = (f: unknown) => async () => {
    throw f;
  };
  const r = (f: unknown) => readSettings(fail(f), 'h', 5);
  assert.equal(readFailure({ kind: 'remote', code: 'invalid', message: 'x' }).cls, 'unsupported');
  const bad = await r({ kind: 'remote', code: 'unavailable', message: 'could not compute the update settings: line 3' });
  assert.ok(!bad.ok && bad.failure.cls === 'file_problem' && /line 3/.test(bad.failure.text));
  const busy = await r({ kind: 'remote', code: 'busy', message: 'busy' });
  assert.ok(!busy.ok && busy.failure.cls === 'busy' && busy.failure.text.startsWith('Not started'));
  const down = await r({ kind: 'unreachable', message: 'no route' });
  assert.ok(!down.ok && down.failure.cls === 'unreachable');
  const odd = await r(new Error('timeout'));
  assert.ok(!odd.ok && odd.failure.cls === 'unreachable');
  const good = await readSettings(async () => upd(info(settings())), 'h', 9);
  assert.ok(good.ok && good.at === 9);
});

test('package states: asked once, deduplicated; an old daemon or any failure means "not checked", never an error', async () => {
  const sent: string[][] = [];
  const ok = await readPackageStates(async (_h, op) => (op.op === 'get_package_states' && sent.push(op.names), { kind: 'package_states', states: installed(['a', '1']) } as Reply), 'h', ['a', 'a']);
  assert.deepEqual(sent, [['a']]);
  assert.deepEqual(ok.states, installed(['a', '1']));
  const old = await readPackageStates(async () => { throw { kind: 'remote', code: 'invalid', message: 'unknown operation' }; }, 'h', ['a']);
  assert.equal(old.states, null);
  assert.match(old.note, /not checked/);
  const down = await readPackageStates(async () => { throw { kind: 'unreachable', message: 'no route' }; }, 'h', ['a']);
  assert.equal(down.states, null);
  let calls = 0;
  const none = await readPackageStates(async () => (calls++, { kind: 'done' } as Reply), 'h', []);
  assert.deepEqual(none.states, []);
  assert.equal(calls, 0, 'no names, no call (the daemon refuses an empty list)');
  const big = await readPackageStates(async () => (calls++, { kind: 'done' } as Reply), 'h', Array.from({ length: 257 }, (_, i) => `p${i}`));
  assert.equal(big.states, null);
  assert.equal(calls, 0);
});

test('the limiter never runs more than its limit at once', async () => {
  const run = limiter(3);
  let live = 0;
  let peak = 0;
  await Promise.all(Array.from({ length: 10 }, () => run(async () => { live += 1; peak = Math.max(peak, live); await new Promise((r) => setTimeout(r, 3)); live -= 1; })));
  assert.equal(peak, 3);
});

test('normalizeSettings is what makes results comparable', () => {
  assert.deepEqual(normalizeSettings(settings({ skip: ['firmware', 'autoremove'], locks: [lock('b'), lock('a')] })).skip, ['autoremove', 'firmware']);
});

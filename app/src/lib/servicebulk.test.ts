// A service action on several servers (docs/SERVICES_MANAGER.md 13.1): who takes part, what each server is told, the skips and
// their exact sentences, the post-condition, the confirmation rules and the undo plan. The pure functions only; the runner
// is tested in bulk.test.ts against scripted fakes. Neutral names only.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Run, Step, StepService, UnitState } from './bulkrun.ts';
import { DEFAULTS, clampSettings, newRun } from './bulkrun.ts';
import { bulkEligibility, serviceEligibility } from './derive.ts';
import type { BulkFacts } from './derive.ts';
import * as b from './servicebulk.ts';
import { BULK_ACTIONS, BULK_ROUTINE, BULK_SECOND_TICK, serviceBulk } from './services.ts';
import { ACTIONS } from './types.ts';
import type { ActionState, ProtectionNote, ServiceAction, UnitInfo } from './types.ts';

// ---- fixtures ------------------------------------------------------------------------------------------------------

const ALL: ServiceAction[] = Object.keys(ACTIONS) as ServiceAction[];
const act = (action: ServiceAction, over: Partial<ActionState> = {}): ActionState => ({ action, allowed: true, class: 'restart', confirm: 'none', reason: null, via: null, ...over });
const actions = (over: Partial<Record<ServiceAction, Partial<ActionState>>> = {}): ActionState[] => ALL.map((a) => act(a, over[a]));

/** What `read_unit` says about a running, enabled unit on a daemon that has `services/2`. */
const info = (over: Partial<UnitInfo> = {}): UnitInfo => ({
  name: 'cups.service', description: 'CUPS Scheduler', active: 'active', sub: 'running', enabled: 'enabled', fragment_path: '/usr/lib/systemd/system/cups.service', package: 'cups-daemon', dropins: [], documentation: [],
  triggers: [], triggered_by: [], since: '', text: '', text_clipped: false, override_path: '', override_settings: [], override_foreign: false, editable: true, edit_note: '', allowed: [],
  result: 'success', since_unix: 1_000, main_pid: 77, protection: null, actions: actions(), ...over,
});
const read = (i: UnitInfo = info()): b.UnitRead => ({ ok: true, info: i, at: 0 });
const readFail = (e: unknown, unit = 'cups.service'): b.UnitRead => ({ ok: false, failure: b.unitReadFailure(e, unit), at: 0 });
const V2 = ['services/1', 'services/2', 'services/3'];
const plan = (action: ServiceAction, r: b.UnitRead, features: readonly string[] | undefined = V2, holds?: b.PlanOptions['holds']) => b.planServer('cups.service', action, r, { features, holds });
const note = (level: ProtectionNote['level'], reason: ProtectionNote['reason'], via: string | null = null): ProtectionNote => ({ level, reason, via });
const state = (over: Partial<UnitState> = {}): UnitState => ({ active: 'active', sub: 'running', enablement: 'enabled', result: 'success', since: 1_000, pid: 77, ...over });

// ---- the unit name and the typed request ---------------------------------------------------------------------------

test('a unit name is checked like the daemon checks it, before anything is sent', () => {
  for (const ok of ['cups.service', 'apt-daily.timer', 'systemd-fsck@dev-sda1.service', 'a.socket', 'x:y_z.path', 'getty@tty1.service', 'a\\x2db.service']) assert.equal(b.unitNameProblem(ok), '', ok);
  assert.match(b.unitNameProblem(''), /Type the name of a unit/);
  assert.match(b.unitNameProblem('cups'), /End the name with \.service, \.timer, \.socket or \.path\./);
  assert.match(b.unitNameProblem('.service'), /Put a name in front/);
  assert.match(b.unitNameProblem('-x.service'), /cannot start with a dash/);
  for (const bad of ['a;rm -rf /.service', 'a b.service', '$(x).service', "a'b.service", '../x.service', '/etc/x.service', 'a*.service', 'é.service']) assert.match(b.unitNameProblem(bad), /Letters, digits/, bad);
  assert.match(b.unitNameProblem(`${'a'.repeat(250)}.service`), /At most 256/);
});

test('serviceBulk builds the one typed operation and refuses what the daemon or a fleet run would not take', () => {
  assert.deepEqual(serviceBulk('cups.service', 'restart'), { op: 'service_control', unit: 'cups.service', action: 'restart' });
  assert.deepEqual(serviceBulk('cups.service', 'reset_failed'), { op: 'service_control', unit: 'cups.service', action: 'reset_failed' });
  assert.throws(() => serviceBulk('a;b.service', 'restart'), /Letters, digits/);
  assert.throws(() => serviceBulk('cups', 'restart'), /End the name/);
  assert.throws(() => serviceBulk('cups.service', 'enable_now'), /Enable at boot and start is not offered on several servers at once/);
  assert.throws(() => serviceBulk('cups.service', 'disable_now'), /not offered on several servers/);
  assert.deepEqual([...BULK_ROUTINE, ...BULK_SECOND_TICK], BULK_ACTIONS);
  assert.deepEqual(BULK_ROUTINE, ['restart', 'start', 'reload', 'reset_failed'], 'restart is the first and the default');
  assert.deepEqual(BULK_SECOND_TICK, ['stop', 'disable', 'enable']);
});

// ---- who takes part ------------------------------------------------------------------------------------------------

test('eligibility: left out, no daemon, not answering, older daemon, busy, ready; and the settings rule that this device may take part', () => {
  const ok = { availability: 'ready', features: V2 };
  assert.equal(serviceEligibility(ok).ok, true);
  assert.deepEqual(serviceEligibility({ ...ok, excluded: true }), { ok: false, reason: 'Left out of bulk actions. Turn it back on in the fleet list.' });
  assert.deepEqual(serviceEligibility({ ...ok, availability: 'not_installed' }), { ok: false, reason: 'The daemon is not installed on this server.' });
  assert.deepEqual(serviceEligibility({ ...ok, availability: 'unreachable' }), { ok: false, reason: 'Not started: the daemon does not answer on this server.' });
  assert.deepEqual(serviceEligibility({ ...ok, jobRunning: true }), { ok: false, reason: 'Not started: a job is running on this server.' });
  const old = "This host's Overseer is older than this command (services/2 is missing). Update it, then try again.";
  assert.deepEqual(serviceEligibility({ availability: 'ready', features: ['services/1'] }), { ok: false, reason: old });
  assert.deepEqual(serviceEligibility({ availability: 'ready', features: undefined }), { ok: false, reason: old });
  assert.ok(!old.startsWith('Not started'), 'an old daemon is final: a retry would say the same');
  const facts = { local: true, excluded: false, availability: 'ready', features: V2 } as unknown as BulkFacts;
  assert.equal(bulkEligibility('service', facts).ok, true, 'a service action cannot cut the app off: a guarded unit is never touched');
});

test('defaults: 4 at a time, stop after 2 failures, 1 canary, saved per kind like the others', () => {
  assert.deepEqual(DEFAULTS.service, { maxParallel: 4, stopAfter: 2, canary: 1 });
  assert.deepEqual(clampSettings({}, 'service'), { maxParallel: 4, stopAfter: 2, backMinutes: 15, canary: 1 });
  assert.deepEqual(clampSettings({ maxParallel: 99, canary: 9 }, 'service'), { maxParallel: 8, stopAfter: 2, backMinutes: 15, canary: 3 });
});

// ---- what one server gets ------------------------------------------------------------------------------------------

test('a host without services/2 is skipped as an older daemon, whatever the read says', () => {
  const sentence = "This host's Overseer is older than this command (services/2 is missing). Update it, then try again.";
  for (const features of [undefined, [], ['services/1'], ['schedule-preview/1']]) {
    const p = b.planServer('cups.service', 'restart', read(), { features });
    assert.deepEqual([p.state, p.why, p.text], ['skip', 'old_daemon', sentence]);
  }
  // A reply without per-action answers means the same, even when the feature list claims better.
  assert.equal(plan('restart', read(info({ actions: undefined }))).why, 'old_daemon');
  assert.equal(plan('restart', read(info({ actions: [] }))).why, 'old_daemon');
});

test('a unit that is not there, a busy server and an unreachable one are skipped in the words a retry understands', () => {
  const missing = plan('restart', readFail({ kind: 'remote', code: 'refused', message: 'cups.service does not exist on this host' }));
  assert.deepEqual([missing.state, missing.why, missing.text], ['skip', 'missing', 'cups.service does not exist on this host.']);
  assert.ok(!missing.text.startsWith('Not started'), 'a missing unit is final');
  const busy = plan('restart', readFail({ kind: 'remote', code: 'busy', message: 'A job is already running on this host.' }));
  assert.deepEqual([busy.why, busy.text], ['busy', 'Not started: a job is running on this server.']);
  assert.equal(plan('restart', readFail({ kind: 'remote', code: 'held', message: 'held' })).why, 'busy');
  const down = plan('restart', readFail({ kind: 'unreachable', message: 'The connection dropped.' }));
  assert.deepEqual([down.state, down.why, down.text], ['skip', 'unreachable', 'Not started: The connection dropped.']);
  const odd = plan('restart', readFail({ kind: 'remote', code: 'internal', message: 'systemctl failed' }));
  assert.deepEqual([odd.state, odd.why, odd.text], ['error', 'error', 'systemctl failed']);
  assert.equal(plan('restart', readFail(new Error('boom'))).text, 'Not started: boom');
});

test('bulk never touches a blocked or a guarded unit, for any action, and says why in the host\'s own words', () => {
  const blocked = info({ name: 'overseerd.service', protection: note('blocked', 'self') });
  for (const a of BULK_ACTIONS) {
    const p = b.planServer('overseerd.service', a, read(blocked), { features: V2 });
    assert.deepEqual([p.state, p.why, p.text], ['skip', 'blocked', 'overseerd.service cannot be controlled from here. This is Server Overseer itself.'], a);
  }
  const lifeline = info({ name: 'ssh.service', protection: note('guarded', 'lifeline'), actions: actions({ restart: { class: 'critical', confirm: 'explicit', reason: 'guarded_restart' } }) });
  for (const a of BULK_ACTIONS) {
    const p = b.planServer('ssh.service', a, read(lifeline), { features: V2 });
    assert.deepEqual([p.state, p.why], ['skip', 'guarded'], a);
    assert.equal(p.text, `ssh.service is guarded. This is remote access to the host: stopping it would lock you out. ${b.GUARDED_NOTE}`);
  }
  assert.equal(b.GUARDED_NOTE, 'A run on several servers never changes it. Open that server and do it there.');
});

test('what the host will not do is skipped with the host\'s own sentence; allowed with care, it runs and carries the sentence', () => {
  const masked = info({ actions: actions({ restart: { allowed: false, reason: 'masked' } }) });
  const p = plan('restart', read(masked));
  assert.deepEqual([p.state, p.why, p.text], ['skip', 'refused', 'cups.service is masked, so it cannot be started or enabled. Unmasking is done on the host itself.']);
  const noReload = plan('reload', read(info({ actions: actions({ reload: { allowed: false, reason: 'cannot_reload' } }) })));
  assert.equal(noReload.text, 'cups.service does not support reload. Use restart instead.');
  const bare = plan('restart', read(info({ actions: actions({ restart: { allowed: false } }) })));
  assert.equal(bare.text, 'Restart is not offered for cups.service on this server right now.');
  // A careful unit runs, is marked, and says why.
  const docker = info({ name: 'docker.service', protection: note('warn', 'warn_docker'), actions: actions({ restart: { class: 'critical', confirm: 'explicit', reason: 'warn_docker' } }) });
  const c = b.planServer('docker.service', 'restart', read(docker), { features: V2 });
  assert.deepEqual([c.state, c.careful, c.caution], ['ready', true, 'Stopping or restarting Docker stops every container on this host.']);
  const required = info({ actions: actions({ restart: { class: 'critical', confirm: 'explicit', reason: 'required_service' } }) });
  const r = plan('restart', read(required));
  assert.equal(r.careful, true);
  assert.equal(r.caution, "This host's update rules require cups.service to be running. Stopping or disabling it makes the next update report a failed health check.");
  assert.equal(plan('restart', read()).careful, false);
});

test('an action that has nothing to do is skipped with a plain sentence; a restart and a reload always run', () => {
  const stopped = info({ active: 'inactive', sub: 'dead' });
  const off = info({ enabled: 'disabled' });
  const failed = info({ active: 'failed', sub: 'failed', result: 'exit-code' });
  assert.equal(plan('start', read()).text, 'cups.service is already running; nothing to do.');
  assert.equal(plan('start', read(stopped)).state, 'ready');
  assert.equal(plan('stop', read(stopped)).text, 'cups.service is already stopped; nothing to do.');
  assert.equal(plan('stop', read()).state, 'ready');
  assert.equal(plan('enable', read()).text, 'cups.service is already enabled at boot; nothing to do.');
  assert.equal(plan('enable', read(info({ enabled: 'enabled-runtime' }))).why, 'already');
  assert.equal(plan('disable', read(off)).text, 'cups.service is already disabled at boot; nothing to do.');
  assert.equal(plan('disable', read()).state, 'ready');
  assert.equal(plan('reset_failed', read()).text, 'cups.service is not failed; nothing to clear.');
  assert.equal(plan('reset_failed', read(failed)).state, 'ready');
  for (const i of [read(), read(stopped), read(failed)]) {
    assert.equal(plan('restart', i).state, 'ready');
    assert.equal(plan('reload', i).state, 'ready');
  }
  for (const a of ['start', 'stop', 'enable', 'disable', 'reset_failed'] as const) assert.ok(!plan(a, read()).text.startsWith('Not started'), 'a no-op is final, not retried');
});

test('a ready plan says what the unit is now and what the action does, and records what an undo could restore', () => {
  const p = plan('restart', read());
  assert.deepEqual([p.state, p.why], ['ready', null]);
  assert.equal(p.text, 'Active (running), at boot: enabled. It stops and starts again, which interrupts anything connected to it.');
  assert.deepEqual(p.before, state({ unitType: '' }));
  assert.equal(p.restorable, false, 'a restart has nothing to put back');
  assert.equal(plan('stop', read()).restorable, true);
  assert.equal(plan('disable', read()).restorable, true);
  assert.equal(plan('enable', read(info({ enabled: 'disabled' }))).restorable, true);
  assert.equal(plan('start', read(info({ active: 'inactive', sub: 'dead' }))).restorable, false, 'a start is not undone by a stop');
});

// ---- the post-condition (6.6) --------------------------------------------------------------------------------------

test('the post-condition compares what the unit is afterwards with what each action promised', () => {
  const ok = (a: ServiceAction, s: Partial<UnitState>) => b.postCondition('cups.service', a, state(s));
  for (const a of ['start', 'restart'] as const) {
    assert.equal(ok(a, {}).ok, true);
    assert.equal(ok(a, { active: 'activating', sub: 'start' }).ok, true);
    assert.equal(ok(a, { active: 'inactive', sub: 'dead', result: 'success' }).ok, true, 'a unit of unknown type keeps the lenient reading');
    assert.equal(ok(a, { active: 'inactive', sub: 'dead', result: 'success', unitType: 'oneshot' }).ok, true, 'a one-shot that finished is a good start');
    assert.equal(ok(a, { active: 'inactive', sub: 'dead', result: 'success', unitType: 'simple' }).ok, false, 'a daemon that exited 0 did not come back');
    assert.equal(ok(a, { active: 'inactive', sub: 'dead', result: 'exit-code' }).ok, false);
    assert.equal(ok(a, { active: 'failed', sub: 'failed', result: 'exit-code' }).ok, false);
  }
  assert.equal(ok('restart', {}).text, 'Restarted. cups.service is active (running), at boot: enabled.');
  assert.equal(ok('reload', {}).ok, true);
  assert.equal(ok('reload', { result: 'failed' }).ok, false);
  assert.equal(ok('reload', { active: 'inactive', sub: 'dead' }).ok, false);
  assert.equal(ok('stop', { active: 'inactive', sub: 'dead' }).ok, true);
  assert.equal(ok('stop', { active: 'failed', sub: 'failed' }).text, 'Stopped. cups.service is failed, at boot: enabled. It shows as failed.');
  assert.equal(ok('stop', {}).ok, false);
  assert.equal(ok('reset_failed', {}).ok, true);
  assert.equal(ok('reset_failed', { active: 'failed', sub: 'failed' }).ok, false);
  assert.equal(ok('enable', {}).ok, true);
  assert.equal(ok('enable', { enablement: 'enabled-runtime' }).ok, true);
  assert.equal(ok('enable', { enablement: 'disabled' }).ok, false);
  assert.equal(ok('disable', { enablement: 'disabled' }).ok, true);
  assert.equal(ok('disable', { enablement: 'static' }).text, 'Disabled. cups.service is active (running), at boot: static. It has no boot setting of its own.');
  assert.equal(ok('disable', { enablement: 'enabled' }).ok, false);
  const bad = ok('restart', { active: 'failed', sub: 'failed', result: 'exit-code' });
  assert.equal(bad.text, 'cups.service is failed, at boot: enabled; expected it to be running. Open its journal on that server. Result: exit-code.');
});

test('a lost reply is settled by what the unit shows, and never claimed when nothing shows it', () => {
  const was = state();
  assert.equal(b.settleLostReply('cups.service', 'stop', was, state({ active: 'inactive', sub: 'dead' })), 'applied');
  assert.equal(b.settleLostReply('cups.service', 'stop', was, state()), 'unknown', 'still running: maybe the job has not run yet');
  assert.equal(b.settleLostReply('cups.service', 'disable', was, state({ enablement: 'disabled' })), 'applied');
  assert.equal(b.settleLostReply('cups.service', 'restart', was, state()), 'unknown', 'same start time and process: no sign of a restart');
  assert.equal(b.settleLostReply('cups.service', 'restart', was, state({ since: 2_000 })), 'applied');
  assert.equal(b.settleLostReply('cups.service', 'restart', was, state({ pid: 99 })), 'applied');
  assert.equal(b.settleLostReply('cups.service', 'restart', was, state({ since: 2_000, active: 'failed', sub: 'failed' })), 'unknown', 'it restarted but is not running: a failure, not a success');
  assert.equal(b.settleLostReply('cups.service', 'reload', was, state({ since: 2_000 })), 'unknown', 'a reload leaves no trace');
});

// ---- confirmation (one click; a phrase only where it earns its place) -----------------------------------------------

const ready = (careful = false) => ({ state: 'ready' as const, careful });
const skipped = { state: 'skip' as const, careful: false };

test('restart, start, reload and clear-failure need one plain click, however many servers', () => {
  for (const a of BULK_ROUTINE) {
    const c = b.confirmation('cups.service', a, Array.from({ length: 12 }, () => ready()));
    assert.deepEqual([c.runs, c.phrase, c.why], [12, '', []], a);
  }
});

test('stop, disable and enable ask for the phrase "<action> <unit> on N servers", counting only the servers that will run', () => {
  const plans = [ready(), ready(), skipped, { state: 'error' as const, careful: false }];
  const stop = b.confirmation('cups.service', 'stop', plans);
  assert.equal(stop.phrase, 'stop cups.service on 2 servers');
  assert.equal(stop.runs, 2);
  assert.deepEqual(stop.why, ['stop takes something away until someone puts it back']);
  assert.equal(b.confirmation('cups.service', 'disable', [ready()]).phrase, 'disable cups.service on 1 server');
  assert.equal(b.confirmation('cups.service', 'enable', [ready(), ready(), ready()]).phrase, 'enable cups.service on 3 servers');
  assert.equal(b.needsSecondTick('stop') && b.needsSecondTick('enable') && b.needsSecondTick('disable'), true);
  assert.equal(b.needsSecondTick('restart'), false);
});

test('a careful unit asks for the phrase only on more than 3 servers', () => {
  assert.equal(b.confirmation('docker.service', 'restart', [ready(true), ready(true), ready(true), ready()]).phrase, '', 'three careful servers: one click');
  const four = b.confirmation('docker.service', 'restart', [ready(true), ready(true), ready(true), ready(true), ready()]);
  assert.equal(four.phrase, 'restart docker.service on 5 servers');
  assert.deepEqual(four.why, ['docker.service is a careful unit on more than 3 servers']);
  assert.equal(b.confirmation('docker.service', 'restart', [ready(true), ready(true), ready(true), ready(true), skipped]).phrase, 'restart docker.service on 4 servers');
  assert.equal(b.confirmation('docker.service', 'restart', [ready(true), ready(true), ready(true), skipped, skipped]).phrase, '', 'a skipped server is not counted');
  const both = b.confirmation('docker.service', 'stop', Array.from({ length: 5 }, () => ready(true)));
  assert.equal(both.why.length, 2);
  assert.equal(both.phrase, 'stop docker.service on 5 servers');
});

// ---- the record kept for undo --------------------------------------------------------------------------------------

test('the run record must fit what the backend keeps; above the settings copy\'s 80 KiB it is refused with a sentence', () => {
  const t = (i: number) => ({ host: `server-${String(i).padStart(4, '0')}`, name: `Server ${String(i).padStart(4, '0')}`, unit: 'cups.service', action: 'stop' as const, before: state() });
  assert.equal(b.RECORD_BYTES_LIMIT, 80 * 1024);
  assert.equal(b.recordProblem([t(1), t(2), t(3)]), '');
  assert.ok(b.recordBytes([t(1)]) > 1024 && b.recordBytes([t(1)]) < 2048);
  const many = Array.from({ length: 200 }, (_, i) => t(i));
  assert.ok(b.recordBytes(many) > b.RECORD_BYTES_LIMIT);
  assert.equal(b.recordProblem(many), 'Too much to record for undo; choose fewer servers at once.');
  const n = Math.floor((b.RECORD_BYTES_LIMIT - 1024) / (b.recordBytes([t(1)]) - 1024));
  assert.equal(b.recordProblem(Array.from({ length: n }, (_, i) => t(i))), '');
  assert.notEqual(b.recordProblem(Array.from({ length: n + 1 }, (_, i) => t(i))), '');
});

// ---- undo ----------------------------------------------------------------------------------------------------------

const svc = (action: ServiceAction, before: Partial<UnitState>, after?: Partial<UnitState>): StepService => ({ unit: 'cups.service', action, before: state(before), ...(after ? { after: state(after) } : {}) });
const DOWN = { active: 'inactive', sub: 'dead' };

test('only a stop, a disable and an enable that really changed something can be put back, and to exactly what they were', () => {
  assert.deepEqual(b.inverseOf(svc('stop', {}, DOWN)), { action: 'start', holds: { dim: 'up', value: 'down' } });
  assert.deepEqual(b.inverseOf(svc('disable', {}, { enablement: 'disabled' })), { action: 'enable', holds: { dim: 'boot', value: 'disabled' } });
  assert.deepEqual(b.inverseOf(svc('enable', { enablement: 'disabled' }, {})), { action: 'disable', holds: { dim: 'boot', value: 'enabled' } });
  assert.equal(b.inverseOf(svc('stop', {})), null, 'no recorded result: the write was never confirmed');
  assert.equal(b.inverseOf(svc('stop', DOWN, DOWN)), null, 'it was already stopped');
  assert.equal(b.inverseOf(svc('stop', {}, {})), null, 'the stop did not take');
  assert.equal(b.inverseOf(svc('disable', { enablement: 'static' }, { enablement: 'static' })), null);
  assert.equal(b.inverseOf(svc('disable', { enablement: 'enabled-runtime' }, { enablement: 'disabled' }))?.action, 'enable', 'a runtime enablement counts as enabled');
  for (const a of ['restart', 'start', 'reload', 'reset_failed'] as const) assert.equal(b.inverseOf(svc(a, DOWN, {})), null, a);
});

test('an undo restores only a server still in the state the run left it in; the rest is moved on, already as before, or not read', () => {
  const inv = b.inverseOf(svc('stop', {}, DOWN))!;
  const stopped = read(info({ active: 'inactive', sub: 'dead' }));
  const p = plan(inv.action, stopped, V2, inv.holds);
  assert.deepEqual([p.state, p.why], ['ready', null]);
  const again = plan(inv.action, read(info()), V2, inv.holds);
  assert.deepEqual([again.state, again.why, again.text], ['skip', 'already', 'Already as before the run; nothing to do.']);
  // The same for a boot setting: someone masked it since.
  const dis = b.inverseOf(svc('disable', {}, { enablement: 'disabled' }))!;
  assert.equal(plan(dis.action, read(info({ enabled: 'disabled' })), V2, dis.holds).state, 'ready');
  const moved = plan(dis.action, read(info({ enabled: 'masked', actions: actions() })), V2, dis.holds);
  assert.deepEqual([moved.state, moved.why, moved.text], ['skip', 'moved_on', 'Moved on: it was changed after the run, so it was left as it is.']);
  assert.equal(plan(dis.action, read(info({ enabled: 'enabled' })), V2, dis.holds).why, 'already');
  // An undo is held to the same rules as a run: a guarded unit is never touched, and an old daemon is skipped.
  assert.equal(plan(inv.action, read(info({ active: 'inactive', protection: note('guarded', 'lifeline') })), V2, inv.holds).why, 'guarded');
  assert.equal(plan(inv.action, stopped, ['services/1'], inv.holds).why, 'old_daemon');
});

const step = (host: string, state: Step['state'], s?: StepService): Step => ({ host, name: host, state, text: '', ...(s ? { svc: s } : {}) });

test('undoSteps lists the ok steps with a confirmed result, narrows to chosen hosts, and undoable follows', () => {
  const run: Run = {
    id: 'r', kind: 'service', title: 't', started: 1, ended: 2, state: 'done', settings: clampSettings({}, 'service'), note: '',
    steps: [step('alice', 'ok', svc('stop', {}, DOWN)), step('builder', 'failed', svc('stop', {}, DOWN)), step('spare', 'ok', svc('stop', {})), step('fileserver', 'skipped'), step('laptop', 'ok', svc('stop', {}, DOWN))],
  };
  assert.deepEqual(b.undoSteps(run).map((s) => s.host), ['alice', 'laptop']);
  assert.deepEqual(b.undoSteps(run, ['laptop']).map((s) => s.host), ['laptop']);
  assert.equal(b.undoable(run), true);
  assert.equal(b.undoable({ ...run, state: 'running' }), false);
  assert.equal(b.undoable({ ...run, kind: 'settings' }), false);
  assert.equal(b.undoable({ ...run, steps: [step('alice', 'ok', svc('restart', {}, {}))] }), false);
});

test('the write-ahead record exists in a new run before any server is touched', () => {
  const meta = { service: { unit: 'cups.service', action: 'stop' as const, before: state() } };
  const items = [
    { host: 'alice', name: 'alice', ok: true, reason: '', meta },
    { host: 'builder', name: 'builder', ok: false, reason: 'Left out of bulk actions. Turn it back on in the fleet list.' },
  ];
  const run = newRun('service', 'Stop cups.service', items, clampSettings({}, 'service'), 5_000, 'r1', { service: { unit: 'cups.service', action: 'stop' } });
  assert.deepEqual(run.steps[0].svc, { unit: 'cups.service', action: 'stop', before: state() });
  assert.equal(run.steps[1].svc, undefined, 'a server that is not touched has no record');
  assert.deepEqual(run.service, { unit: 'cups.service', action: 'stop' });
  meta.service.before.active = 'changed';
  assert.equal(run.steps[0].svc?.before.active, 'active', 'the record is a copy');
});

// ---- the units to choose from --------------------------------------------------------------------------------------

test('the unit suggestions are the names seen across the chosen servers, most widespread first, and only ones the daemon would take', () => {
  const s = (units: string[], timers: string[] = []) => ({ services: units.map((unit) => ({ unit })), timers: timers.map((unit) => ({ unit })) });
  const got = b.unitChoices({ alice: s(['cups.service', 'ssh.service'], ['apt-daily.timer']), builder: s(['cups.service', 'weird name.service', 'noending']), spare: undefined, laptop: s(['cups.service', 'cups.service']) }, ['alice', 'builder', 'spare', 'laptop']);
  assert.deepEqual(got, [{ unit: 'cups.service', count: 3 }, { unit: 'apt-daily.timer', count: 1 }, { unit: 'ssh.service', count: 1 }]);
  assert.deepEqual(b.unitChoices({ alice: s(['cups.service']) }, ['fileserver']), []);
});

test('state words are systemd\'s own two words', () => {
  assert.equal(b.stateWords({ active: 'active', sub: 'running' }), 'active (running)');
  assert.equal(b.stateWords({ active: 'failed', sub: 'failed' }), 'failed');
  assert.equal(b.bootWords({ enablement: '' }), 'no boot setting');
  assert.equal(b.isUp('activating') && b.isUp('active') && !b.isUp('failed') && !b.isUp('inactive') && !b.isUp('deactivating'), true);
});

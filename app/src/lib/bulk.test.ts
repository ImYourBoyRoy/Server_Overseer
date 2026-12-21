import assert from 'node:assert/strict';
import { test } from 'node:test';
import { clampSettings, DEFAULTS, execute, limitsProblem, newRun, runSummary, STEP_MARK, STEP_WORD, unfinishedHosts } from './bulkrun.ts';
import type { Control, Item, Run, SettingsMeta, UnitState } from './bulkrun.ts';
import { makeWork } from './bulkwork.ts';
import type { Env } from './bulkwork.ts';
import { inverseOf, stateOf } from './servicebulk.ts';
import { ACTIONS } from './types.ts';
import type { ActionState, HostStatus, JobRecord, Operation, ProtectionNote, Reply, ServiceAction, SettingsInfo, UnitInfo, UpdateSettings } from './types.ts';

const items = (n: number, bad: number[] = []): Item[] => Array.from({ length: n }, (_, i) => ({ host: `h${i}`, name: `h${i}`, ok: !bad.includes(i), reason: bad.includes(i) ? 'Not eligible.' : '' }));
const settings = (maxParallel: number, stopAfter: number, canary = 0) => clampSettings({ maxParallel, stopAfter, canary }, 'updates');
const fresh = (list: Item[], s = settings(2, 0)): Run => newRun('updates', 'Install updates', list, s, 1_000_000, 'r1');

test('settings are kept in range and default per kind', () => {
  assert.deepEqual(clampSettings({}, 'reboot'), { maxParallel: 1, stopAfter: 1, backMinutes: 15, canary: 0 });
  assert.deepEqual(clampSettings({ maxParallel: 99, stopAfter: -4, backMinutes: 0 }, 'updates'), { maxParallel: 8, stopAfter: 0, backMinutes: 1, canary: 0 });
  assert.equal(DEFAULTS.reboot.maxParallel, 1, 'a rolling restart is one at a time unless chosen otherwise');
  assert.ok(DEFAULTS.updates.maxParallel > 1);
});

test('no more servers are worked on at once than the limit', async () => {
  const list = items(7);
  let live = 0;
  let peak = 0;
  const h = execute(fresh(list, settings(3, 0)), list, {
    nowMs: () => 0,
    work: async () => {
      live += 1;
      peak = Math.max(peak, live);
      await new Promise((r) => setTimeout(r, 5));
      live -= 1;
      return 'ok';
    },
  });
  await h.done;
  assert.equal(peak, 3);
  assert.equal(h.run.state, 'done');
  assert.ok(h.run.steps.every((s) => s.state === 'ok'));
  assert.equal(runSummary(h.run), '7 done');
});

test('servers that cannot take part stay skipped with their reason and are never worked on', async () => {
  const list = items(3, [1]);
  const seen: string[] = [];
  const h = execute(fresh(list), list, { nowMs: () => 0, work: async (i) => (seen.push(i.host), 'ok') });
  await h.done;
  assert.deepEqual(seen, ['h0', 'h2']);
  assert.equal(h.run.steps[1].state, 'skipped');
  assert.equal(h.run.steps[1].text, 'Not eligible.');
});

test('the circuit breaker stops starting servers after the chosen number of failures', async () => {
  const list = items(6);
  const seen: string[] = [];
  const h = execute(fresh(list, settings(1, 2)), list, {
    nowMs: () => 0,
    work: async (i) => {
      seen.push(i.host);
      if (i.host === 'h0' || i.host === 'h1') throw new Error('boom');
      return 'ok';
    },
  });
  await h.done;
  assert.deepEqual(seen, ['h0', 'h1']);
  assert.equal(h.run.state, 'breaker');
  assert.deepEqual(h.run.steps.map((s) => s.state), ['failed', 'failed', 'skipped', 'skipped', 'skipped', 'skipped']);
  assert.match(h.run.steps[3].text, /stopped after 2 failures/);
  assert.match(h.run.note, /after 2 failures/);
  assert.equal(h.run.steps[0].text, 'boom');
});

test('with the breaker off every server is tried', async () => {
  const list = items(4);
  const h = execute(fresh(list, settings(1, 0)), list, { nowMs: () => 0, work: async () => { throw new Error('x'); } });
  await h.done;
  assert.equal(h.run.steps.filter((s) => s.state === 'failed').length, 4);
  assert.equal(h.run.state, 'done');
});

test('stop lets the server under way finish and starts no other', async () => {
  const list = items(4);
  let release: () => void = () => {};
  const gate = new Promise<void>((r) => (release = r));
  const seen: string[] = [];
  const h = execute(fresh(list, settings(1, 0)), list, {
    nowMs: () => 0,
    work: async (i) => {
      seen.push(i.host);
      await gate;
      return 'ok';
    },
  });
  await new Promise((r) => setTimeout(r, 5));
  h.stop();
  release();
  await h.done;
  assert.deepEqual(seen, ['h0']);
  assert.equal(h.run.state, 'stopped');
  assert.equal(h.run.steps[0].state, 'ok');
  assert.deepEqual(h.run.steps.slice(1).map((s) => s.state), ['skipped', 'skipped', 'skipped']);
});

test('progress is saved at the start, after every server and at the end, and a failing save does not fail the run', async () => {
  const list = items(2);
  const states: string[] = [];
  let calls = 0;
  const h = execute(fresh(list, settings(1, 0)), list, {
    nowMs: () => 5_000,
    work: async () => 'ok',
    save: (r) => {
      calls += 1;
      states.push(r.state);
      if (calls === 2) throw new Error('disk full');
    },
  });
  await h.done;
  assert.equal(calls, 4);
  assert.deepEqual([states[0], states[3]], ['running', 'done']);
  assert.equal(h.run.ended, 5);
});

test('a canary runs first and alone, and the rest follow only when it succeeded', async () => {
  const list = items(5);
  const order: string[] = [];
  const h = execute(fresh(list, settings(4, 0, 2)), list, {
    nowMs: () => 0,
    work: async (i) => {
      order.push(i.host);
      await new Promise((r) => setTimeout(r, 3));
      return 'ok';
    },
  });
  await h.done;
  assert.deepEqual(order.slice(0, 2).sort(), ['h0', 'h1']);
  assert.equal(h.run.state, 'done');
  assert.ok(h.run.steps.every((s) => s.state === 'ok'));
});

test('a failed canary ends the run before any other server is touched, even with the breaker off', async () => {
  const list = items(4);
  const seen: string[] = [];
  const h = execute(fresh(list, settings(4, 0, 1)), list, {
    nowMs: () => 0,
    work: async (i) => {
      seen.push(i.host);
      throw new Error('canary down');
    },
  });
  await h.done;
  assert.deepEqual(seen, ['h0']);
  assert.equal(h.run.state, 'breaker');
  assert.deepEqual(h.run.steps.map((s) => s.state), ['failed', 'skipped', 'skipped', 'skipped']);
  assert.match(h.run.note, /A canary server failed, so the other 3 were not started/);
  assert.equal(h.run.steps[2].text, 'Not started: the canary failed.');
});

test('a canary as large as the run is just the run', async () => {
  const list = items(2);
  const h = execute(fresh(list, settings(2, 0, 3)), list, { nowMs: () => 0, work: async () => 'ok' });
  await h.done;
  assert.equal(h.run.state, 'done');
});

// ---- the work done for each kind -----------------------------------------------------------------------------

const job = (state: JobRecord['state'], note: string | null = null): JobRecord => ({ id: 'j1', summary: 'Install updates', state, started: 0, ended: null, exit: null, requested_by: 'x', note });
const status = (over: Partial<HostStatus> & { uptime?: string } = {}): HostStatus =>
  ({ ok: true, updates: [], facts: { uptime_since: over.uptime ?? 'T0' }, ...over }) as unknown as HostStatus;

interface Script {
  clock: number;
  jobStates: JobRecord['state'][];
  probes: HostStatus[];
  reachable: boolean[];
  busy: boolean[];
  verdict: { id: string; action: string; blockers: number } | null;
  calls: string[];
  reply: Reply;
  features: string[] | undefined;
}

function fake(s: Partial<Script> = {}): { env: Env; s: Script } {
  const sc: Script = { clock: 0, jobStates: ['ok'], probes: [status()], reachable: [true], busy: [false], verdict: { id: 'v1', action: 'reboot', blockers: 0 }, calls: [], reply: { kind: 'accepted', job_id: 'j1' }, features: ['services/1', 'services/2', 'services/3'], ...s };
  const pick = <T>(a: T[]): T => (a.length > 1 ? (a.shift() as T) : a[0]);
  let current: JobRecord | undefined;
  const env: Env = {
    nowMs: () => sc.clock,
    sleep: async (ms) => void (sc.clock += ms || 1000),
    pollMs: 1000,
    installDaemon: async (h, o) => void sc.calls.push(`install ${h} ${JSON.stringify(o)}`),
    call: async (h, op) => (sc.calls.push(`${h} ${op.op}`), sc.reply),
    refreshLight: async () => void (current = job(pick(sc.jobStates))),
    refreshHeavy: async () => void sc.calls.push('heavy'),
    job: () => current,
    reachable: () => pick(sc.reachable),
    busy: () => pick(sc.busy),
    daemonVersion: () => '0.2.0',
    features: () => sc.features,
    verdict: () => sc.verdict,
    probe: async () => pick(sc.probes),
  };
  return { env, s: sc };
}

const ctlFor = (): Control => {
  const step = { host: 'h', name: 'h', state: 'running' as const, text: '' };
  return { step, set: (st, t) => { step.state = st as never; step.text = t; }, stopping: () => false };
};
const it = (meta = {}): Item => ({ host: 'h', name: 'h', ok: true, reason: '', meta });

test('updates follow the job to the end and report what is left', async () => {
  const { env, s } = fake({ jobStates: ['running', 'running', 'ok'], probes: [status({ updates: [{ package: 'a' }] as never })] });
  const ctl = ctlFor();
  assert.equal(await makeWork('updates', env, settings(1, 0))(it(), ctl), 'ok');
  assert.equal(ctl.step.jobId, 'j1');
  assert.match(ctl.step.text, /1 still waiting/);
  assert.ok(s.clock >= 2000, 'it waited while the job ran');
});

test('a failed update job fails the server with the daemon note', async () => {
  const { env } = fake({ jobStates: ['failed'] });
  await assert.rejects(makeWork('updates', env, settings(1, 0))(it(), ctlFor()), /The job failed/);
});

test('a restart waits for a new boot time, then for the after-restart tasks', async () => {
  const { env, s } = fake({
    jobStates: ['running', 'running'],
    reachable: [true, false, false, true, true, true],
    probes: [status({ ok: false, facts: null }), status({ uptime: 'T0' }), status({ uptime: 'T0' }), status({ uptime: 'T1' })],
    busy: [true, true, false],
  });
  const ctl = ctlFor();
  const out = await makeWork('reboot', env, clampSettings({ backMinutes: 15 }, 'reboot'))(it({ uptimeBefore: 'T0' }), ctl);
  assert.equal(out, 'ok');
  assert.match(ctl.step.text, /Restarted and back after/);
  assert.equal(s.calls.filter((c) => c.endsWith('reboot')).length, 1);
});

test('a server that does not come back in time fails, and nothing is forced', async () => {
  const { env } = fake({ reachable: [false], probes: [status({ ok: false, facts: null })] });
  await assert.rejects(makeWork('reboot', env, clampSettings({ backMinutes: 2 }, 'reboot'))(it({ uptimeBefore: 'T0' }), ctlFor()), /did not come back within 2 minutes/);
});

test('a server that answers with the same boot time is not counted as restarted', async () => {
  const { env } = fake({ reachable: [false], probes: [status({ uptime: 'T0' })] });
  await assert.rejects(makeWork('reboot', env, clampSettings({ backMinutes: 1 }, 'reboot'))(it({ uptimeBefore: 'T0' }), ctlFor()), /did not come back/);
});

test('a restart is skipped when the verdict no longer says reboot or has blockers', async () => {
  for (const verdict of [{ id: 'v', action: 'none', blockers: 0 }, { id: 'v', action: 'reboot', blockers: 2 }, null]) {
    const { env, s } = fake({ verdict });
    assert.equal(await makeWork('reboot', env, clampSettings({}, 'reboot'))(it(), ctlFor()), 'skipped');
    assert.ok(!s.calls.some((c) => c.endsWith('reboot')), 'the reboot was never sent');
  }
});

test('a shutdown is done when the machine stops answering, and fails when it does not', async () => {
  const gone = fake({ jobStates: ['running'], reachable: [true, false], probes: [status(), status({ ok: false, facts: null })] });
  const ctl = ctlFor();
  assert.equal(await makeWork('shutdown', gone.env, clampSettings({}, 'shutdown'))(it({ daemonHost: 'builder' }), ctl), 'ok');
  assert.match(ctl.step.text, /Powered off/);
  assert.ok(gone.s.calls.includes('h shutdown'));
  const stuck = fake({ jobStates: ['ok'], probes: [status()] });
  await assert.rejects(makeWork('shutdown', stuck.env, clampSettings({}, 'shutdown'))(it({ daemonHost: 'builder' }), ctlFor()), /still answering/);
});

test('a first install uses only the account the person chose; an update keeps the host\'s own; nothing is ever defaulted', async () => {
  const a = fake();
  await makeWork('daemon', a.env, settings(1, 0))(it({ fresh: true, account: { mode: 'create', name: 'overseer' } }), ctlFor());
  assert.match(a.s.calls[0], /"account":\{"mode":"create","name":"overseer"\},"install_policy":false/);
  const b = fake();
  await makeWork('daemon', b.env, settings(1, 0))(it({ fresh: false, account: { mode: 'create', name: 'overseer' } }), ctlFor());
  assert.match(b.s.calls[0], /"account":\{"mode":"keep"\},"install_policy":false/, 'an update never creates or switches an account');
  const c = fake();
  await assert.rejects(makeWork('daemon', c.env, settings(1, 0))(it({ fresh: true }), ctlFor()), /No account was chosen/);
  assert.equal(c.s.calls.length, 0, 'nothing is sent to the host without a choice');
  assert.ok(![a, b].some((x) => /install_engine/.test(x.s.calls[0])), 'there is no engine option any more');
});

test('retry covers what failed or was held back, and nothing that was simply not needed', async () => {
  const list = items(5, [4]);
  const h = execute(fresh(list, settings(1, 1)), list, {
    nowMs: () => 0,
    work: async (i, ctl) => {
      if (i.host === 'h0') return 'ok';
      if (i.host === 'h1') throw new Error('boom');
      void ctl;
      return 'ok';
    },
  });
  await h.done;
  assert.deepEqual(h.run.steps.map((s) => s.state), ['ok', 'failed', 'skipped', 'skipped', 'skipped']);
  assert.deepEqual(unfinishedHosts(h.run), ['h1', 'h2', 'h3'], 'h4 was never eligible, so it is not retried');
});

// ---- copying update settings (docs/SETTINGS_COPY.md 6.1, cases 18 to 30) ------------------------------------------

const cfg = (over: Partial<UpdateSettings> = {}): UpdateSettings => ({ upgrade_mode: 'full', cache_clean: 'all', skip: [], locks: [], ...over });
const BEFORE = cfg();
const RESULT = cfg({ cache_clean: 'obsolete', locks: [{ package: 'a' }] });
const sinfo = (managed: UpdateSettings, revision = 'r1', held: string[] = []): SettingsInfo => ({ revision, path: '/etc/fleet.policy', exists: true, managed, file: { hold: [], skip: [] }, locks_applied: held, writable: true, note: '' });
/** What the host answers after it wrote RESULT: its own stamp on the new lock. */
const WRITTEN = sinfo(cfg({ cache_clean: 'obsolete', locks: [{ package: 'a', version: '1.0', since: '2026-12-06' }] }), 'r2', ['a']);
const sitem = (host: string, over: Partial<SettingsMeta> = {}): Item => ({ host, name: host, ok: true, reason: '', meta: { settings: { expectRevision: 'r1', before: BEFORE, result: RESULT, ...over } } });
const refused = { kind: 'remote', code: 'refused', message: 'The daemon refused: apt-mark failed.' };
const lost = { kind: 'unreachable', message: 'The connection dropped.' };

interface HostScript {
  /** Answers to `get_update_settings`, in order (the last one repeats). A non-info value is thrown. */
  reads?: unknown[];
  /** Answers to `set_update_settings`, in order (the last one repeats). */
  sets?: unknown[];
}

/** An Env whose daemon calls are scripted per host and logged in order, together with every history save. */
function settingsFake(hosts: Record<string, HostScript>) {
  const log: string[] = [];
  const sent: { host: string; revision: string; settings: UpdateSettings }[] = [];
  const applied: string[] = [];
  const { env } = fake();
  const next = (h: string, key: 'reads' | 'sets'): unknown => {
    const list = (hosts[h]?.[key] ?? []) as unknown[];
    return list.length > 1 ? list.shift() : list[0];
  };
  env.call = async (h: string, op: Operation) => {
    if (op.op === 'get_update_settings') {
      log.push(`call ${h} get`);
      const x = next(h, 'reads');
      if (x && typeof x === 'object' && 'managed' in x) return { kind: 'update_settings', info: x as SettingsInfo } as Reply;
      throw x ?? new Error('no scripted read');
    }
    if (op.op === 'set_update_settings') {
      log.push(`call ${h} set ${op.expect_revision}`);
      sent.push({ host: h, revision: op.expect_revision, settings: op.settings });
      const x = next(h, 'sets');
      if (x && typeof x === 'object' && 'managed' in x) return { kind: 'update_settings', info: x as SettingsInfo } as Reply;
      throw x ?? new Error('no scripted write');
    }
    throw new Error(`unexpected ${op.op}`);
  };
  env.settingsApplied = (h) => void applied.push(h);
  return { env, log, sent, applied };
}

function runSettingsRun(list: Item[], f: ReturnType<typeof settingsFake>, limits: { maxParallel?: number; stopAfter?: number; canary?: number } = {}) {
  const s = clampSettings({ maxParallel: 1, stopAfter: 2, canary: 0, ...limits }, 'settings');
  const run = newRun('settings', 'Copy update settings', list, s, 1_000_000, 's1');
  const h = execute(run, list, {
    nowMs: () => 0,
    work: makeWork('settings', f.env, s),
    save: (r) => void f.log.push(`save ${JSON.stringify(r.steps.map((x) => x.undo?.before ?? null))}`),
  });
  return h;
}

const GOOD: HostScript = { reads: [sinfo(BEFORE)], sets: [WRITTEN] };

test('settings runs default to 4 at a time, stop after 2 failures and try 1 canary first', () => {
  assert.deepEqual(DEFAULTS.settings, { maxParallel: 4, stopAfter: 2, canary: 1 });
  assert.deepEqual(clampSettings({}, 'settings'), { maxParallel: 4, stopAfter: 2, backMinutes: 15, canary: 1 });
});

test('a settings write reads first, writes the previewed document with the previewed revision, verifies the reply and records revision_after', async () => {
  const f = settingsFake({ h0: GOOD });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'ok');
  assert.match(h.run.steps[0].text, /Written and verified\. Held now: a\./);
  assert.deepEqual(f.sent, [{ host: 'h0', revision: 'r1', settings: RESULT }]);
  assert.equal(f.sent[0].settings.locks[0].version, undefined, 'a new lock is sent without a version or date');
  assert.deepEqual(h.run.steps[0].undo, { before: BEFORE, result: RESULT, revision_before: 'r1', revision_after: 'r2' });
  assert.deepEqual(f.applied, ['h0'], 'the window is told what the host holds now');
});

test('18. a failed canary ends the run before any other server is written, and the note names it', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE)], sets: [refused] }, h1: GOOD, h2: GOOD });
  const h = runSettingsRun([sitem('h0'), sitem('h1'), sitem('h2')], f, { maxParallel: 4, canary: 1 });
  await h.done;
  assert.equal(h.run.state, 'breaker');
  assert.deepEqual(f.sent.map((s) => s.host), ['h0'], 'nothing else was written (nor even read)');
  assert.ok(!f.log.some((l) => /call h1|call h2/.test(l)));
  assert.match(h.run.note, /canary/i);
  assert.match(h.run.note, /h0/);
  assert.deepEqual(h.run.steps.map((s) => s.state), ['failed', 'skipped', 'skipped']);
  assert.match(h.run.steps[0].text, /apt-mark failed/);
});

test('19. two failures with stopAfter 2: the rest are "Not started" and the run is stopped by the breaker', async () => {
  const bad: HostScript = { reads: [sinfo(BEFORE)], sets: [refused] };
  const f = settingsFake({ h0: bad, h1: { reads: [sinfo(BEFORE)], sets: [refused] }, h2: GOOD, h3: GOOD });
  const h = runSettingsRun([sitem('h0'), sitem('h1'), sitem('h2'), sitem('h3')], f, { stopAfter: 2, canary: 0 });
  await h.done;
  assert.equal(h.run.state, 'breaker');
  assert.deepEqual(h.run.steps.map((s) => s.state), ['failed', 'failed', 'skipped', 'skipped']);
  assert.match(h.run.steps[2].text, /^Not started/);
  assert.deepEqual(unfinishedHosts(h.run), ['h0', 'h1', 'h2', 'h3']);
});

test('20. a server that answers Busy at the write is skipped, not failed, and is picked up by retry', async () => {
  const busy = { kind: 'remote', code: 'busy', message: 'A job is already running.' };
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE)], sets: [busy] }, h1: GOOD, h2: GOOD });
  const h = runSettingsRun([sitem('h0'), sitem('h1'), sitem('h2')], f, { stopAfter: 1, canary: 0 });
  await h.done;
  assert.equal(h.run.steps[0].state, 'skipped');
  assert.match(h.run.steps[0].text, /^Not started: a job is running/);
  assert.equal(h.run.state, 'done', 'a busy server does not trip the breaker, even with stopAfter 1');
  assert.deepEqual(h.run.steps.slice(1).map((s) => s.state), ['ok', 'ok']);
  assert.deepEqual(unfinishedHosts(h.run), ['h0']);
});

test('21. a revision that differs from the preview fails the step and sends nothing', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE, 'r9')], sets: [WRITTEN] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'failed');
  assert.match(h.run.steps[0].text, /Changed since you looked at it/);
  assert.equal(f.sent.length, 0);
});

test('a stale answer from the host means the same as a changed revision', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE)], sets: [{ kind: 'remote', code: 'stale', message: 'stale' }] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.match(h.run.steps[0].text, /Changed since you looked at it/);
  assert.equal(f.sent.length, 1, 'and it is not retried');
});

test('22. a lost reply with a re-read equal to the result is a success, and nothing is written twice', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE), sinfo(RESULT, 'r2', ['a'])], sets: [lost] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'ok');
  assert.equal(h.run.steps[0].text, 'Applied; the reply was lost.');
  assert.equal(f.sent.length, 1);
  assert.equal(h.run.steps[0].undo?.revision_after, 'r2', 'the undo record still gets its revision');
});

test('23. a lost reply with a re-read equal to the old settings fails the step, and nothing is written twice', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE), sinfo(BEFORE)], sets: [lost] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'failed');
  assert.match(h.run.steps[0].text, /Not applied/);
  assert.equal(f.sent.length, 1);
  assert.equal(h.run.steps[0].undo?.revision_after, undefined);
});

test('24. a lost reply that cannot be re-read is an unknown result, counted as a failure, offered for retry, and never resent', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE), lost], sets: [lost] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'failed');
  assert.match(h.run.steps[0].text, /Unknown result/);
  assert.equal(f.sent.length, 1, 'the worker never resent the write');
  assert.deepEqual(unfinishedHosts(h.run), ['h0']);
});

test('a lost reply with a re-read that is neither the old nor the new settings is an unknown result', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE), sinfo(cfg({ upgrade_mode: 'safe' }), 'r3')], sets: [lost] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.match(h.run.steps[0].text, /Unknown result/);
  assert.equal(f.sent.length, 1);
});

test('25. a reply that differs from the result fails the step with the difference', async () => {
  const other = sinfo(cfg({ cache_clean: 'obsolete', locks: [{ package: 'zzz', version: '1', since: 'd' }] }), 'r2', ['zzz']);
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE)], sets: [other] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'failed');
  assert.match(h.run.steps[0].text, /The host wrote something different\. Expected .*locks: a; it holds .*locks: zzz/);
});

test('a new lock the package manager does not hold fails the step', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(BEFORE)], sets: [sinfo(WRITTEN.managed, 'r2', [])] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'failed');
  assert.match(h.run.steps[0].text, /does not hold: a/);
});

test('26. every undo record is saved before the first call to any host', async () => {
  const f = settingsFake({ h0: GOOD, h1: GOOD, h2: GOOD });
  const h = runSettingsRun([sitem('h0'), sitem('h1'), sitem('h2')], f, { maxParallel: 3 });
  await h.done;
  const firstCall = f.log.findIndex((l) => l.startsWith('call'));
  assert.ok(firstCall > 0);
  assert.ok(f.log[0].startsWith('save'));
  assert.deepEqual(JSON.parse(f.log[0].slice(5)), [BEFORE, BEFORE, BEFORE]);
  assert.ok(f.log.slice(0, firstCall).every((l) => l.startsWith('save')));
});

test('a server that needs no change is left alone: it is read, found equal, and never written', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(RESULT, 'r5')] } });
  const h = runSettingsRun([sitem('h0')], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'ok');
  assert.match(h.run.steps[0].text, /nothing was written/);
  assert.equal(f.sent.length, 0);
});

test('an unreachable server is skipped (not failed) with a "Not started" reason; a read-only one fails', async () => {
  const f = settingsFake({ h0: { reads: [lost] }, h1: { reads: [{ ...sinfo(BEFORE), writable: false, note: 'not owned by the trusted account' }] } });
  const h = runSettingsRun([sitem('h0'), sitem('h1')], f, { stopAfter: 0 });
  await h.done;
  assert.equal(h.run.steps[0].state, 'skipped');
  assert.match(h.run.steps[0].text, /^Not started/);
  assert.equal(h.run.steps[1].state, 'failed');
  assert.match(h.run.steps[1].text, /Read-only: not owned/);
});

test('no settings in the item means nothing is sent', async () => {
  const f = settingsFake({});
  await assert.rejects(makeWork('settings', f.env, clampSettings({}, 'settings'))({ host: 'h0', name: 'h0', ok: true, reason: '' }, ctlFor()), /nothing was changed/);
  assert.equal(f.log.length, 0);
});

// ---- undo: the same runner with the previous settings as the result ----

/** What the undo of RESULT looks like: the host must still hold RESULT; the result is BEFORE. */
const uitem = (host: string, over: Partial<SettingsMeta> = {}) => sitem(host, { before: RESULT, result: BEFORE, holds: RESULT, ...over });
const NOW = sinfo(cfg({ cache_clean: 'obsolete', locks: [{ package: 'a', version: '1.0', since: '2026-12-06' }] }), 'r2', ['a']);
const UNDONE = sinfo(BEFORE, 'r3');

test('27. an undo whose revision still equals revision_after makes one write with that revision', async () => {
  const f = settingsFake({ h0: { reads: [NOW], sets: [UNDONE] } });
  const h = runSettingsRun([uitem('h0', { expectRevision: 'r2' })], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'ok');
  assert.match(h.run.steps[0].text, /^Restored/);
  assert.deepEqual(f.sent.map((s) => [s.revision, s.settings]), [['r2', BEFORE]]);
  assert.equal(h.run.steps[0].undo?.revision_after, 'r3', 'an undo is itself undoable');
});

test('28. an undo on a server whose settings changed since is reported as moved on, and no write is made', async () => {
  const f = settingsFake({ h0: { reads: [sinfo(cfg({ cache_clean: 'obsolete', locks: [{ package: 'a' }, { package: 'q' }] }), 'r2', ['a', 'q'])], sets: [UNDONE] } });
  const h = runSettingsRun([uitem('h0', { expectRevision: 'r2' })], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'skipped');
  assert.match(h.run.steps[0].text, /^Moved on/);
  assert.equal(f.sent.length, 0);
  assert.deepEqual(unfinishedHosts(h.run), [], 'retrying would not help; the person decides');
});

test('29. an undo where only the file changed elsewhere writes only when the person allowed it, with a fresh revision', async () => {
  const drifted = sinfo(NOW.managed, 'r7', ['a']);
  const off = settingsFake({ h0: { reads: [drifted], sets: [UNDONE] } });
  const a = runSettingsRun([uitem('h0', { expectRevision: 'r2' })], off);
  await a.done;
  assert.equal(a.run.steps[0].state, 'failed');
  assert.match(a.run.steps[0].text, /Changed since you looked at it/);
  assert.equal(off.sent.length, 0);
  const on = settingsFake({ h0: { reads: [drifted], sets: [UNDONE] } });
  const b = runSettingsRun([uitem('h0', { expectRevision: 'r2', fileMayChange: true })], on);
  await b.done;
  assert.equal(b.run.steps[0].state, 'ok');
  assert.deepEqual(on.sent.map((s) => s.revision), ['r7']);
});

test('30. an undo that restores a removed lock sends it without version or date and says it is re-locked at the installed version', async () => {
  // The copy (make identical) had released c; the host now holds the copy's result, which has no c.
  const copyResult = cfg({ locks: [{ package: 'a' }] });
  const nowHeld = sinfo(cfg({ locks: [{ package: 'a', version: '1.0', since: 'd' }] }), 'r2', ['a']);
  const restored = sinfo(cfg({ locks: [{ package: 'a', version: '1.0', since: 'd' }, { package: 'c', version: '3.1', since: '2026-12-07' }] }), 'r3', ['a', 'c']);
  const f = settingsFake({ h0: { reads: [nowHeld], sets: [restored] } });
  const result = cfg({ locks: [{ package: 'a', version: '1.0', since: 'd' }, { package: 'c' }] });
  const h = runSettingsRun([sitem('h0', { expectRevision: 'r2', before: copyResult, result, holds: copyResult })], f);
  await h.done;
  assert.equal(h.run.steps[0].state, 'ok');
  assert.equal(f.sent[0].settings.locks.find((l) => l.package === 'c')?.version, undefined);
  assert.equal(f.sent[0].settings.locks.find((l) => l.package === 'c')?.since, undefined);
  assert.match(h.run.steps[0].text, /Re-locked at the version installed now, not the recorded one: c/);
});

test('a settings run keeps its source and the run it undoes, and nothing else about either', () => {
  const run = newRun('settings', 'Copy update settings', [sitem('h0')], clampSettings({}, 'settings'), 5_000, 's9', { source: 'builder', undoOf: 's1' });
  assert.equal(run.source, 'builder');
  assert.equal(run.undoOf, 's1');
  assert.equal(run.title, 'Copy update settings', 'the title never names a server: an OS notification shows it');
  const plain = newRun('updates', 'Install updates', items(1), settings(1, 0), 5_000, 'u1');
  assert.ok(!('source' in plain) && !('undoOf' in plain) && plain.steps.every((s) => !('undo' in s)));
});

test('run limits are whole numbers in range; an empty or fractional field is refused, not coerced', () => {
  const ok = { maxParallel: 2, stopAfter: 0, canary: 1 };
  assert.equal(limitsProblem(ok), '');
  assert.equal(limitsProblem({ ...ok, backMinutes: 15 }), '');
  for (const bad of [null, undefined, Number.NaN, 1.5, 0, 9, '2']) assert.notEqual(limitsProblem({ ...ok, maxParallel: bad }), '', String(bad));
  assert.notEqual(limitsProblem({ ...ok, stopAfter: 51 }), '');
  assert.notEqual(limitsProblem({ ...ok, canary: 4 }), '');
  assert.notEqual(limitsProblem({ ...ok, backMinutes: 0 }), '');
  assert.notEqual(limitsProblem({ ...ok, backMinutes: null }), '', 'a cleared field is not "use the default"');
});

test('every step state has a symbol and a word, so status is never colour alone', () => {
  const states = ['queued', 'starting', 'running', 'waiting', 'ok', 'failed', 'skipped', 'unknown'] as const;
  assert.deepEqual(Object.keys(STEP_MARK).sort(), [...states].sort());
  assert.deepEqual(Object.keys(STEP_WORD).sort(), [...states].sort());
  for (const k of states) assert.ok(STEP_MARK[k].length > 0 && STEP_WORD[k].length > 0, k);
});


// ---- a service action on several servers (docs/SERVICES_MANAGER.md 13.1) ----------------------------------------------

type Sim = {
  /** A unit that is not on the host: the read is refused with the daemon's sentence. */
  missing?: boolean;
  protection?: ProtectionNote;
  /** `StatusInfo.features`; the default is a current daemon. */
  features?: string[] | undefined;
  /** The write is refused as busy. */
  busyWrite?: boolean;
  /** The reply is lost; `applied` says whether the host did it anyway. */
  lose?: 'applied' | 'dropped';
  /** The job ends this way (default ok). */
  job?: JobRecord['state'];
  /** The job says ok but the unit does not change. */
  noEffect?: boolean;
  /** The job never ends. */
  hang?: boolean;
  active?: string;
  sub?: string;
  enabled?: string;
  allowedOff?: { action: ServiceAction; reason: ActionState['reason'] };
};
type SimState = Required<Pick<Sim, 'active' | 'sub' | 'enabled'>> & { since: number; pid: number; result: string };

const SVC_ALL = Object.keys(ACTIONS) as ServiceAction[];

/** An Env whose daemon is a small systemd per host, with a log of every call in order and a snapshot of the history at each write. */
function serviceFake(sims: Record<string, Sim>) {
  const log: string[] = [];
  const snapshots: { host: string; record: string }[] = [];
  let saved: () => string = () => '';
  const st: Record<string, SimState> = {};
  for (const [h, sim] of Object.entries(sims)) st[h] = { active: sim.active ?? 'active', sub: sim.sub ?? 'running', enabled: sim.enabled ?? 'enabled', since: 1_000, pid: 70, result: 'success' };
  const jobs: Record<string, JobRecord> = {};
  let n = 0;
  const { env } = fake();
  const clock = { ms: 0 };
  env.nowMs = () => clock.ms;
  env.sleep = async (ms) => void (clock.ms += ms || 1000);
  env.features = (h) => ('features' in sims[h] ? sims[h].features : ['services/1', 'services/2', 'services/3']);
  env.refreshLight = async () => {};
  env.job = (h, id) => jobs[`${h}/${id}`];
  const infoOf = (h: string, unit: string): UnitInfo => {
    const sim = sims[h];
    const s = st[h];
    const actions: ActionState[] = SVC_ALL.map((action) => ({
      action,
      allowed: !(sim.allowedOff?.action === action),
      class: 'restart',
      confirm: 'none',
      reason: sim.allowedOff?.action === action ? sim.allowedOff.reason : null,
      via: null,
    }));
    return {
      name: unit, description: '', active: s.active, sub: s.sub, enabled: s.enabled, fragment_path: '', package: '', dropins: [], documentation: [], triggers: [], triggered_by: [], since: '', text: '', text_clipped: false,
      override_path: '', override_settings: [], override_foreign: false, editable: true, edit_note: '', allowed: [], result: s.result, since_unix: s.since, main_pid: s.pid, protection: sim.protection ?? null, actions,
    };
  };
  const apply = (h: string, action: ServiceAction) => {
    const s = st[h];
    if (action === 'restart') Object.assign(s, { active: 'active', sub: 'running', since: s.since + 5, pid: s.pid + 1 });
    else if (action === 'start') Object.assign(s, { active: 'active', sub: 'running', since: s.since + 5, pid: s.pid + 1 });
    else if (action === 'stop') Object.assign(s, { active: 'inactive', sub: 'dead' });
    else if (action === 'reset_failed' && s.active === 'failed') Object.assign(s, { active: 'inactive', sub: 'dead' });
    else if (action === 'enable') s.enabled = 'enabled';
    else if (action === 'disable') s.enabled = 'disabled';
  };
  env.call = async (h: string, op: Operation) => {
    const sim = sims[h];
    if (op.op === 'read_unit') {
      log.push(`${h} read_unit`);
      if (sim.missing) throw { kind: 'remote', code: 'refused', message: `${op.unit} does not exist on this host` };
      return { kind: 'unit', unit: infoOf(h, op.unit) } as Reply;
    }
    if (op.op === 'service_control') {
      log.push(`${h} service_control ${op.action} ${op.unit}`);
      snapshots.push({ host: h, record: saved() });
      if (sim.busyWrite) throw { kind: 'remote', code: 'busy', message: 'A job is already running on this host.' };
      if (sim.lose) {
        if (sim.lose === 'applied') apply(h, op.action);
        throw { kind: 'unreachable', message: 'The connection dropped.' };
      }
      const id = `j${++n}`;
      const state = sim.hang ? 'running' : (sim.job ?? 'ok');
      jobs[`${h}/${id}`] = { id, summary: `service ${op.action}`, state, started: 0, ended: null, exit: null, requested_by: 'x', note: state === 'failed' ? 'systemctl failed' : null };
      if (state === 'ok' && !sim.noEffect) apply(h, op.action);
      return { kind: 'accepted', job_id: id } as Reply;
    }
    throw new Error(`unexpected ${op.op}`);
  };
  return {
    env,
    log,
    snapshots,
    st,
    clock,
    /** Give the fake the way to read the run as the history would have it. */
    watch(run: Run) {
      saved = () => JSON.stringify(run);
    },
  };
}

const unitState = (over: Partial<UnitState> = {}): UnitState => ({ active: 'active', sub: 'running', enablement: 'enabled', result: 'success', since: 1_000, pid: 70, ...over });
const sitems = (hosts: string[], unit: string, action: ServiceAction, before = unitState()): Item[] => hosts.map((h) => ({ host: h, name: h, ok: true, reason: '', meta: { service: { unit, action, before } } }));
const srun = (list: Item[], unit: string, action: ServiceAction, canary = 1, parallel = 4, stopAfter = 2) =>
  newRun('service', `${action} ${unit}`, list, clampSettings({ maxParallel: parallel, stopAfter, canary }, 'service'), 1_000_000, 'sv1', { service: { unit, action } });

async function go(f: ReturnType<typeof serviceFake>, list: Item[], unit: string, action: ServiceAction, canary = 1, parallel = 4, stopAfter = 2) {
  const run = srun(list, unit, action, canary, parallel, stopAfter);
  f.watch(run);
  const saves: string[] = [];
  const h = execute(run, list, { nowMs: f.env.nowMs, work: makeWork('service', f.env, run.settings), save: (r) => saves.push(JSON.stringify(r)) });
  await h.done;
  return { run: h.run, saves };
}

test('a service run reads the unit, sends the one typed operation, follows the job and reads the unit again', async () => {
  const f = serviceFake({ alice: {}, builder: {}, spare: {} });
  const { run } = await go(f, sitems(['alice', 'builder', 'spare'], 'cups.service', 'restart'), 'cups.service', 'restart');
  assert.equal(run.state, 'done');
  assert.deepEqual(run.steps.map((s) => s.state), ['ok', 'ok', 'ok']);
  for (const h of ['alice', 'builder', 'spare']) assert.deepEqual(f.log.filter((l) => l.startsWith(h)), [`${h} read_unit`, `${h} service_control restart cups.service`, `${h} read_unit`]);
  assert.equal(run.steps[0].text, 'Restarted. cups.service is active (running), at boot: enabled.');
  assert.equal(run.steps[0].jobId, 'j1');
  assert.equal(run.steps[0].svc?.after?.since, 1_005, 'the state the run left is recorded');
  assert.deepEqual(f.log.slice(0, 3), ['alice read_unit', 'alice service_control restart cups.service', 'alice read_unit'], 'the canary is worked on alone, first');
});

test('the record of what the unit was is saved before the action is sent (write-ahead)', async () => {
  const f = serviceFake({ alice: { enabled: 'enabled' }, builder: {} });
  const { run, saves } = await go(f, sitems(['alice', 'builder'], 'cups.service', 'disable'), 'cups.service', 'disable');
  assert.equal(run.steps[0].state, 'ok');
  for (const snap of f.snapshots) {
    const rec = JSON.parse(snap.record) as Run;
    const step = rec.steps.find((s) => s.host === snap.host)!;
    assert.equal(step.svc?.before.enablement, 'enabled', `${snap.host}: what it was is in the saved record at the moment of the write`);
    assert.equal(step.svc?.after, undefined, 'and the result is not claimed yet');
    assert.equal(step.state, 'running');
  }
  assert.ok(saves.length >= 4);
  assert.equal(run.steps[0].svc?.after?.enablement, 'disabled');
});

test('the state read just before the write, not the preview\'s, is what is recorded', async () => {
  const f = serviceFake({ alice: { enabled: 'enabled' } });
  const stale = unitState({ enablement: 'enabled-runtime' });
  const { run } = await go(f, sitems(['alice'], 'cups.service', 'disable', stale), 'cups.service', 'disable');
  assert.equal(run.steps[0].svc?.before.enablement, 'enabled');
});

test('a failed canary ends the run before any other server is read or touched', async () => {
  const f = serviceFake({ alice: { job: 'failed' }, builder: {}, spare: {}, fileserver: {} });
  const { run } = await go(f, sitems(['alice', 'builder', 'spare', 'fileserver'], 'cups.service', 'restart'), 'cups.service', 'restart');
  assert.equal(run.state, 'breaker');
  assert.deepEqual(run.steps.map((s) => s.state), ['failed', 'skipped', 'skipped', 'skipped']);
  assert.match(run.steps[0].text, /The job failed: systemctl failed/);
  assert.equal(run.steps[1].text, 'Not started: the canary failed.');
  assert.ok(f.log.every((l) => l.startsWith('alice')), 'no other server was called at all');
  assert.deepEqual(unfinishedHosts(run), ['alice', 'builder', 'spare', 'fileserver'], 'the failed canary and the held-back servers are what a retry picks up');
});

test('after two failures the breaker stops the servers not yet started', async () => {
  const f = serviceFake({ a: { job: 'failed' }, b: { job: 'failed' }, c: {}, d: {}, e: {} });
  const { run } = await go(f, sitems(['a', 'b', 'c', 'd', 'e'], 'cups.service', 'restart'), 'cups.service', 'restart', 0, 1, 2);
  assert.equal(run.state, 'breaker');
  assert.deepEqual(run.steps.map((s) => s.state), ['failed', 'failed', 'skipped', 'skipped', 'skipped']);
  assert.match(run.steps[2].text, /Not started: the run stopped after 2 failures/);
  assert.ok(!f.log.some((l) => l.startsWith('c ') || l.startsWith('d ')), 'the held servers were not called');
});

test('a busy server is skipped, not failed, and does not feed the breaker', async () => {
  const f = serviceFake({ a: { busyWrite: true }, b: { busyWrite: true }, c: {}, d: {} });
  const { run } = await go(f, sitems(['a', 'b', 'c', 'd'], 'cups.service', 'restart'), 'cups.service', 'restart', 0, 1, 2);
  assert.equal(run.state, 'done');
  assert.deepEqual(run.steps.map((s) => s.state), ['skipped', 'skipped', 'ok', 'ok']);
  assert.equal(run.steps[0].text, 'Not started: a job is running on this server.');
  assert.deepEqual(unfinishedHosts(run), ['a', 'b'], 'a retry picks the busy ones up');
});

test('a canary that is busy does not count as a failed canary', async () => {
  const f = serviceFake({ a: { busyWrite: true }, b: {}, c: {} });
  const { run } = await go(f, sitems(['a', 'b', 'c'], 'cups.service', 'restart'), 'cups.service', 'restart', 1);
  assert.equal(run.state, 'done');
  assert.deepEqual(run.steps.map((s) => s.state), ['skipped', 'ok', 'ok']);
});

test('a lost reply is never resent: the unit is read again, and what it shows decides', async () => {
  const f = serviceFake({ alice: { lose: 'applied' }, builder: { lose: 'dropped' }, spare: { lose: 'applied' }, fileserver: { lose: 'applied', active: 'inactive', sub: 'dead' } });
  const stopRun = await go(f, [...sitems(['alice'], 'cups.service', 'stop'), ...sitems(['builder'], 'cups.service', 'stop')], 'cups.service', 'stop', 0, 1, 0);
  assert.equal(stopRun.run.steps[0].state, 'ok');
  assert.equal(stopRun.run.steps[0].text, 'Applied; the reply was lost. Stopped. cups.service is inactive (dead), at boot: enabled.');
  assert.equal(stopRun.run.steps[0].svc?.after?.active, 'inactive');
  assert.equal(stopRun.run.steps[1].state, 'failed');
  assert.match(stopRun.run.steps[1].text, /^Unknown result: the reply was lost and cups\.service shows no sign that it was applied/);
  for (const h of ['alice', 'builder']) assert.equal(f.log.filter((l) => l === `${h} service_control stop cups.service`).length, 1, `${h}: sent exactly once`);
  assert.deepEqual(f.log.filter((l) => l.startsWith('alice')), ['alice read_unit', 'alice service_control stop cups.service', 'alice read_unit']);
  // A restart leaves a new start time or process; no sign of one is not claimed as success.
  const g = serviceFake({ alice: { lose: 'applied' }, builder: { lose: 'dropped' } });
  const r = await go(g, sitems(['alice', 'builder'], 'cups.service', 'restart'), 'cups.service', 'restart', 0, 1, 0);
  assert.deepEqual(r.run.steps.map((s) => s.state), ['ok', 'failed']);
  assert.match(r.run.steps[0].text, /^Applied; the reply was lost\. Restarted\./);
  assert.equal(g.log.filter((l) => l.includes('service_control')).length, 2, 'one send per server, never more');
  // A reply lost and a unit that cannot be read afterwards is unknown, not guessed.
  const h2 = serviceFake({ alice: { lose: 'dropped' } });
  let reads = 0;
  const inner = h2.env.call;
  h2.env.call = async (h, op) => {
    if (op.op === 'read_unit' && ++reads === 2) throw { kind: 'unreachable', message: 'No route.' };
    return inner(h, op);
  };
  const u = await go(h2, sitems(['alice'], 'cups.service', 'restart'), 'cups.service', 'restart', 0, 1, 0);
  assert.match(u.run.steps[0].text, /^Unknown result: the reply was lost and cups\.service could not be read again/);
  assert.equal(u.run.steps[0].state, 'failed');
});

test('a server that cannot take part is skipped with the sentence that says why, and nothing is sent to it', async () => {
  const f = serviceFake({
    alice: { missing: true },
    builder: { protection: { level: 'guarded', reason: 'lifeline' } },
    spare: { protection: { level: 'blocked', reason: 'self' } },
    fileserver: { features: ['services/1'] },
    laptop: { allowedOff: { action: 'restart', reason: 'masked' } },
  });
  const { run } = await go(f, sitems(['alice', 'builder', 'spare', 'fileserver', 'laptop'], 'cups.service', 'restart'), 'cups.service', 'restart', 0, 1, 0);
  assert.deepEqual(run.steps.map((s) => s.state), ['skipped', 'skipped', 'skipped', 'skipped', 'skipped']);
  assert.equal(run.steps[0].text, 'cups.service does not exist on this host.');
  assert.match(run.steps[1].text, /^cups\.service is guarded\. .* A run on several servers never changes it\./);
  assert.equal(run.steps[2].text, 'cups.service cannot be controlled from here. This is Server Overseer itself.');
  assert.equal(run.steps[3].text, "This host's Overseer is older than this command (services/2 is missing). Update it, then try again.");
  assert.equal(run.steps[4].text, 'cups.service is masked, so it cannot be started or enabled. Unmasking is done on the host itself.');
  assert.ok(!f.log.some((l) => l.includes('service_control')), 'not one write');
  assert.ok(!f.log.some((l) => l.startsWith('fileserver')), 'an older daemon is not even read');
  assert.deepEqual(unfinishedHosts(run), [], 'none of these is retried: none would change');
});

test('a guarded unit is never restarted by a run, even when the app was told to', async () => {
  const f = serviceFake({ alice: { protection: { level: 'guarded', reason: 'lifeline_tailscale' } } });
  for (const a of ['restart', 'start', 'reload', 'reset_failed', 'stop', 'enable', 'disable'] as const) {
    const { run } = await go(f, sitems(['alice'], 'tailscaled.service', a), 'tailscaled.service', a, 0, 1, 0);
    assert.equal(run.steps[0].state, 'skipped', a);
  }
  assert.ok(!f.log.some((l) => l.includes('service_control')));
});

test('an invalid unit name is refused before any server is called', async () => {
  const f = serviceFake({ alice: {} });
  const { run } = await go(f, sitems(['alice'], 'a;b.service', 'restart'), 'a;b.service', 'restart', 0, 1, 0);
  assert.equal(run.steps[0].state, 'failed');
  assert.match(run.steps[0].text, /Letters, digits/);
  assert.deepEqual(f.log, []);
  const g = serviceFake({ alice: {} });
  const e = await go(g, sitems(['alice'], 'cups.service', 'enable_now'), 'cups.service', 'enable_now', 0, 1, 0);
  assert.match(e.run.steps[0].text, /not offered on several servers/);
  assert.deepEqual(g.log, []);
});

test('a server already as asked is skipped as nothing to do', async () => {
  const f = serviceFake({ alice: { active: 'inactive', sub: 'dead' }, builder: {} });
  const { run } = await go(f, sitems(['alice', 'builder'], 'cups.service', 'stop', unitState()), 'cups.service', 'stop', 0, 1, 0);
  assert.deepEqual(run.steps.map((s) => s.state), ['skipped', 'ok']);
  assert.equal(run.steps[0].text, 'cups.service is already stopped; nothing to do.');
  assert.ok(!f.log.some((l) => l.startsWith('alice service_control')));
});

test('the job is followed for up to ten minutes, then the run says it was left running', async () => {
  const f = serviceFake({ alice: { hang: true } });
  const { run } = await go(f, sitems(['alice'], 'cups.service', 'restart'), 'cups.service', 'restart', 0, 1, 0);
  assert.equal(run.steps[0].state, 'failed');
  assert.match(run.steps[0].text, /still running after 10 min 00 s\. It was left running/);
  assert.ok(f.clock.ms >= 600_000 && f.clock.ms < 700_000);
});

test('a job that says ok but leaves the unit wrong fails the server with the post-condition', async () => {
  const f = serviceFake({ alice: { noEffect: true, active: 'failed', sub: 'failed' } });
  const { run } = await go(f, sitems(['alice'], 'cups.service', 'restart', unitState({ active: 'failed', sub: 'failed' })), 'cups.service', 'restart', 0, 1, 0);
  assert.equal(run.steps[0].state, 'failed');
  assert.match(run.steps[0].text, /^cups\.service is failed, at boot: enabled; expected it to be running\./);
  assert.equal(run.steps[0].svc?.after?.active, 'failed', 'what the unit is after is recorded even when it is wrong');
  assert.equal(inverseOf(run.steps[0].svc!), null);
});

test('undo restores only the servers still in the state the run left them in', async () => {
  const f = serviceFake({ alice: {}, builder: {}, spare: {}, fileserver: {} });
  const first = await go(f, sitems(['alice', 'builder', 'spare', 'fileserver'], 'cups.service', 'stop'), 'cups.service', 'stop', 0, 4, 0);
  assert.deepEqual(first.run.steps.map((s) => s.state), ['ok', 'ok', 'ok', 'ok']);
  // Since then: builder was started by someone, spare was masked, and fileserver is still as the run left it, as is alice.
  Object.assign(f.st.builder, { active: 'active', sub: 'running' });
  const undoItems: Item[] = first.run.steps.map((s) => {
    const inv = inverseOf(s.svc!)!;
    return { host: s.host, name: s.name, ok: true, reason: '', meta: { service: { unit: s.svc!.unit, action: inv.action, before: s.svc!.after!, holds: inv.holds } } };
  });
  f.log.length = 0;
  const undo = await go(f, undoItems, 'cups.service', 'start', 0, 4, 0);
  const text = (h: string) => undo.run.steps.find((s) => s.host === h)!;
  assert.equal(text('alice').state, 'ok');
  assert.match(text('alice').text, /^Restored\. Started\. cups\.service is active/);
  assert.equal(text('fileserver').state, 'ok');
  assert.equal(text('builder').state, 'skipped');
  assert.equal(text('builder').text, 'Already as before the run; nothing to do.');
  assert.deepEqual(f.log.filter((l) => l.includes('service_control')).sort(), ['alice service_control start cups.service', 'fileserver service_control start cups.service', 'spare service_control start cups.service']);
  // A boot setting that moved on is left alone.
  const g = serviceFake({ alice: { enabled: 'enabled' }, builder: { enabled: 'enabled' } });
  const dis = await go(g, sitems(['alice', 'builder'], 'cups.service', 'disable'), 'cups.service', 'disable', 0, 2, 0);
  g.st.builder.enabled = 'masked';
  const items2: Item[] = dis.run.steps.map((s) => {
    const inv = inverseOf(s.svc!)!;
    return { host: s.host, name: s.name, ok: true, reason: '', meta: { service: { unit: s.svc!.unit, action: inv.action, before: s.svc!.after!, holds: inv.holds } } };
  });
  g.log.length = 0;
  const u2 = await go(g, items2, 'cups.service', 'enable', 0, 2, 0);
  assert.equal(u2.run.steps[0].state, 'ok');
  assert.equal(u2.run.steps[1].state, 'skipped');
  assert.equal(u2.run.steps[1].text, 'Moved on: it was changed after the run, so it was left as it is.');
  assert.deepEqual(g.log.filter((l) => l.includes('service_control')), ['alice service_control enable cups.service']);
  assert.equal(g.st.alice.enabled, 'enabled');
});

test('retry takes the failed and the held-back servers, and not the ones that simply had nothing to do', async () => {
  const f = serviceFake({ a: {}, e: { features: ['services/1'] }, b: { job: 'failed', active: 'inactive', sub: 'dead' }, c: { active: 'inactive', sub: 'dead' }, d: { active: 'inactive', sub: 'dead' } });
  const { run } = await go(f, sitems(['a', 'e', 'b', 'c', 'd'], 'cups.service', 'start'), 'cups.service', 'start', 0, 1, 1);
  assert.deepEqual(run.steps.map((s) => s.state), ['skipped', 'skipped', 'failed', 'skipped', 'skipped']);
  assert.equal(run.steps[0].text, 'cups.service is already running; nothing to do.');
  assert.match(run.steps[1].text, /is older than this command/);
  assert.match(run.steps[3].text, /^Not started: the run stopped after 1 failure/);
  assert.deepEqual(unfinishedHosts(run), ['b', 'c', 'd'], 'the failed and the held-back; not "already running", not the older daemon');
});

test('a worker with nothing to do and no unit state to record says so and changes nothing', async () => {
  const f = serviceFake({ alice: {} });
  const { run } = await go(f, [{ host: 'alice', name: 'alice', ok: true, reason: '' }], 'cups.service', 'restart', 0, 1, 0);
  assert.equal(run.steps[0].state, 'failed');
  assert.match(run.steps[0].text, /nothing to do for this server, so nothing was changed/);
  assert.deepEqual(f.log, []);
  assert.deepEqual(stateOf({ active: 'a', sub: 'b', enabled: 'c' } as never), { active: 'a', sub: 'b', enablement: 'c', result: '', since: null, pid: null, unitType: '' });
  assert.equal(stateOf({ active: 'a', sub: 'b', enabled: 'c', service_type: 'oneshot' } as never).unitType, 'oneshot');
});

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { clampSettings, DEFAULTS, execute, newRun, runSummary, unfinishedHosts } from './bulkrun.ts';
import type { Control, Item, Run } from './bulkrun.ts';
import { makeWork } from './bulkwork.ts';
import type { Env } from './bulkwork.ts';
import type { HostStatus, JobRecord, Reply } from './types.ts';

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
}

function fake(s: Partial<Script> = {}): { env: Env; s: Script } {
  const sc: Script = { clock: 0, jobStates: ['ok'], probes: [status()], reachable: [true], busy: [false], verdict: { id: 'v1', action: 'reboot', blockers: 0 }, calls: [], reply: { kind: 'accepted', job_id: 'j1' }, ...s };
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

test('a daemon install never installs the update engine, and installs the policy only on a first install where 3.x is there', async () => {
  const a = fake();
  await makeWork('daemon', a.env, settings(1, 0))(it({ fresh: true, installPolicy: true }), ctlFor());
  assert.match(a.s.calls[0], /"install_engine":false,"install_policy":true/);
  const b = fake();
  await makeWork('daemon', b.env, settings(1, 0))(it({ fresh: false, installPolicy: true }), ctlFor());
  assert.match(b.s.calls[0], /"install_engine":false,"install_policy":false/);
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

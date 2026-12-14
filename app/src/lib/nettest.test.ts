import assert from 'node:assert/strict';
import { test } from 'node:test';
import { againstUsual, appRuns, bestDelay, bestRate, fmtMs, fmtRate, iperfAddresses, iperfPortProblem, isIp, isWorse, issuesOf, listenedTcpPorts, median, MIN_HISTORY, pathsOf, planFleetCheck, previousApp, reachOf, stateTone, summarizeCells, summarizeFleet, trend, usualOf } from './nettest.ts';
import type { Host, HostStatus, NetAddressResult, NetAppReport, NetMatrixCell, NetMatrixReport, NetRecord, PortItem, PortState } from './types.ts';

const cell = (state: NetMatrixCell['state'], addr = '192.0.2.10', port = 22): NetMatrixCell => ({ target: 'fileserver', addr, port, state, ms: state === 'open' ? 5 : null, hint: null });

test('refused means the host is up, dropped and no route mean nothing came back', () => {
  assert.equal(stateTone('open'), 'ok');
  assert.equal(stateTone('refused'), 'warn');
  assert.equal(stateTone('dropped'), 'down');
  assert.equal(stateTone('unreachable'), 'down');
});

test('only TCP ports other machines can reach are tested', () => {
  const p = (proto: string, address: string, port: number): PortItem => ({ proto, address, port, process: null, pid: null });
  const ports = [p('tcp', '0.0.0.0', 445), p('tcp', '127.0.0.1', 5432), p('tcp6', '::', 22), p('udp', '0.0.0.0', 53), p('tcp', '::1', 631), p('tcp', '192.0.2.5', 22), p('tcp', '127.0.0.53', 53)];
  assert.deepEqual(listenedTcpPorts(ports), [22, 445]);
  assert.equal(listenedTcpPorts(Array.from({ length: 50 }, (_, i) => p('tcp', '0.0.0.0', 1000 + i))).length, 24);
});

test('rates and times read plainly', () => {
  assert.equal(fmtRate(94.04), '94.0 Mbit/s');
  assert.equal(fmtRate(941), '941 Mbit/s');
  assert.equal(fmtRate(2350), '2.35 Gbit/s');
  assert.equal(fmtRate(null), '–');
  assert.equal(fmtMs(5.25), '5.3 ms');
  assert.equal(fmtMs(240.4), '240 ms');
  assert.equal(fmtMs(null), '–');
});

test('the trend compares with the last result and says nothing without one', () => {
  assert.equal(trend(100, 112), '+12% since last time');
  assert.equal(trend(100, 70), '−30% since last time');
  assert.equal(trend(100, 100), 'same as last time');
  assert.equal(trend(null, 50), '');
  assert.equal(trend(0, 50), '');
});

test('a grid cell says all, some or none reachable, and what kind of none', () => {
  assert.deepEqual(summarizeCells([cell('open'), cell('open', '192.0.2.10', 445)]), { open: 2, total: 2, tone: 'ok', label: 'all 2 reachable' });
  assert.equal(summarizeCells([cell('open'), cell('dropped', '192.0.2.10', 445)]).label, '1 of 2 reachable');
  assert.equal(summarizeCells([cell('dropped'), cell('dropped', '192.0.2.10', 445)]).label, 'blocked (no answer)');
  assert.equal(summarizeCells([cell('refused')]).label, 'refused');
  assert.equal(summarizeCells([cell('unreachable')]).label, 'unreachable');
  assert.equal(summarizeCells([]).label, 'not tested');
});

test('paths of one server are compared by address', () => {
  const p = pathsOf([cell('dropped', '192.0.2.10', 22), cell('dropped', '192.0.2.10', 445), cell('open', '100.64.0.9', 22), cell('open', '100.64.0.9', 445)]);
  assert.deepEqual(p, [{ addr: '192.0.2.10', open: 0, total: 2 }, { addr: '100.64.0.9', open: 2, total: 2 }]);
});

test('the previous result is the newest older one of the same host and kind', () => {
  const rec = (kind: NetRecord['kind'], key: string, at: number): NetRecord => ({ kind, key, at, data: { host: key, at } });
  const all = [rec('app', 'a', 10), rec('app', 'a', 20), rec('app', 'b', 25), rec('matrix', 'a', 15), rec('app', 'a', 30)];
  assert.deepEqual(previousApp(all, 'a', 30), { host: 'a', at: 20 });
  assert.equal(previousApp(all, 'a', 10), null);
  assert.equal(previousApp(all, 'zzz', 99), null);
});

test('the best rate is the fastest address, or nothing', () => {
  const a = (down: number | null, up: number | null): NetAddressResult => ({ addr: 'x', label: '', latency: { sent: 1, received: 1, min_ms: 1, avg_ms: 1, max_ms: 1 }, ports: [], path: null, throughput: { down_mbps: down, up_mbps: up, down_bytes: 1, up_bytes: 1, down_cut: false, up_cut: false, error: null } });
  assert.equal(bestRate([a(90, 40), a(300, null)], 'down'), 300);
  assert.equal(bestRate([a(90, 40), a(300, null)], 'up'), 40);
  assert.equal(bestRate([], 'down'), null);
});

test('the iperf3 test needs IP addresses and a free port', () => {
  assert.ok(isIp('192.0.2.20') && isIp('2001:db8::20'));
  assert.ok(!isIp('fileserver.example') && !isIp('192.0.2') && !isIp(''));
  const host = { addresses: [{ addr: '192.0.2.20', label: 'lan', enabled: true }, { addr: 'fileserver.ts.net', label: 'ts', enabled: true }, { addr: '192.0.2.21', label: 'off', enabled: false }] } as unknown as Host;
  assert.deepEqual(iperfAddresses(host), ['192.0.2.20']);
  assert.equal(iperfPortProblem(5201), null);
  assert.ok(iperfPortProblem(80));
  assert.ok(iperfPortProblem(9105)?.includes('another service'));
  assert.ok(iperfPortProblem(70000));
  assert.ok(iperfPortProblem(5201.5));
});

// ---- the fleet check ---------------------------------------------------------------------------------------------

const lat = (avg: number | null): NetAddressResult['latency'] => ({ sent: 4, received: avg == null ? 0 : 4, min_ms: avg, avg_ms: avg, max_ms: avg });
function address(addr: string, avg: number | null, ports: [number, PortState][] = [[22, 'open']], down: number | null = null, label = ''): NetAddressResult {
  return {
    addr, label, latency: lat(avg), path: null,
    ports: ports.map(([port, state]) => ({ port, state, ms: state === 'open' ? 1 : null, hint: state === 'dropped' ? 'A firewall is probably discarding it.' : null })),
    throughput: down == null ? null : { down_mbps: down, up_mbps: down / 2, down_bytes: 1, up_bytes: 1, down_cut: false, up_cut: false, error: null },
  };
}
const appRec = (host: string, at: number, addresses: NetAddressResult[]): NetRecord => ({ kind: 'app', key: host, at, data: { host, ssh_port: 22, ran_at: at, addresses } satisfies NetAppReport });
const mcell = (target: string, state: PortState, ms: number | null, port = 22, addr = '192.0.2.20'): NetMatrixCell => ({ target, addr, port, state, ms, hint: state === 'dropped' ? 'Dropped between the two servers.' : null });
const mrec = (at: number, rows: { source: string; cells: NetMatrixCell[]; error?: string }[]): NetRecord => ({
  kind: 'matrix', key: 'fleet', at,
  data: { ran_at: at, rows: rows.map((r) => ({ source: r.source, via: null, error: r.error ?? null, cells: r.cells })) } satisfies NetMatrixReport,
});
const names = [{ id: 'alice', name: 'Alice' }, { id: 'builder', name: 'Builder' }];
/** Four earlier fine results at 3 ms. */
const usual = (host: string, extra: NetRecord[] = []) => [...[1, 2, 3, 4].map((i) => appRec(host, i, [address('192.0.2.10', 3, [[22, 'open']], 100)])), ...extra];

test('the median and the usual value of a reading', () => {
  assert.equal(median([]), null);
  assert.equal(median([5, 1, 3]), 3);
  assert.equal(median([4, 1, 3, 2]), 2.5);
  assert.equal(usualOf([3, 3]), null, 'too few earlier results to call anything usual');
  assert.equal(MIN_HISTORY, 3);
  assert.equal(usualOf([null, 3, 4, null, 5]), 4);
  assert.equal(usualOf(Array.from({ length: 30 }, (_, i) => (i < 10 ? 100 : 3))), 3, 'only the recent results count');
});

test('slower than usual is judged against the reading itself, not a fixed limit', () => {
  assert.equal(isWorse('time', 12, 3), true);
  assert.equal(isWorse('time', 5, 3), false, 'under twice its usual');
  assert.equal(isWorse('time', 0.9, 0.3), false, 'three times a tenth of a millisecond is noise');
  assert.equal(isWorse('time', 40, 30), false);
  assert.equal(isWorse('time', 70, 30), true);
  assert.equal(isWorse('rate', 50, 100), true);
  assert.equal(isWorse('rate', 70, 100), false);
  assert.equal(isWorse('time', 99, null), false, 'no history, no verdict');
  assert.equal(isWorse('rate', null, 100), false);
  assert.equal(againstUsual('time', 12, 3), '12.0 ms, usually 3.0 ms');
  assert.equal(againstUsual('rate', 40, 94), '40.0 Mbit/s, usually 94.0 Mbit/s');
});

test('a server is judged from the connection result and from its own history', () => {
  assert.equal(reachOf({ host: 'a', ssh_port: 22, ran_at: 1, addresses: [address('192.0.2.10', 3)] }), 'up');
  assert.equal(reachOf({ host: 'a', ssh_port: 22, ran_at: 1, addresses: [address('192.0.2.10', 3), address('198.51.100.2', null, [[22, 'dropped']])] }), 'partial');
  assert.equal(reachOf({ host: 'a', ssh_port: 22, ran_at: 1, addresses: [address('192.0.2.10', 3, [[22, 'open'], [445, 'refused']])] }), 'partial');
  assert.equal(reachOf({ host: 'a', ssh_port: 22, ran_at: 1, addresses: [address('192.0.2.10', null, [[22, 'dropped']])] }), 'down');
  assert.equal(bestDelay({ host: 'a', ssh_port: 22, ran_at: 1, addresses: [address('192.0.2.10', 9), address('100.64.0.5', 4)] }), 4);

  const calm = summarizeFleet(names, [...usual('alice'), appRec('alice', 10, [address('192.0.2.10', 3.5, [[22, 'open']], 95)])]);
  assert.equal(calm.servers[0].verdict, 'ok');
  assert.equal(calm.servers[0].reasons.length, 0, 'good results are quiet');
  assert.equal(calm.servers[1].verdict, 'untested');
  assert.equal(calm.headline, 'Everything works.');
  assert.equal(calm.tone, 'ok');

  const slow = summarizeFleet(names, usual('alice', [appRec('alice', 10, [address('192.0.2.10', 12, [[22, 'open']], 30)])]));
  assert.equal(slow.servers[0].verdict, 'slow');
  assert.deepEqual(slow.servers[0].reasons.map((r) => r.text), ['Delay 12.0 ms, usually 3.0 ms.', 'Download 30.0 Mbit/s, usually 100 Mbit/s.']);
  assert.equal(slow.slower, 1);
  assert.equal(slow.headline, 'Everything works; 1 is slower than usual.');
  assert.equal(slow.tone, 'warn');

  const fresh = summarizeFleet(names, [appRec('alice', 1, [address('192.0.2.10', 500, [[22, 'open']], 1)])]);
  assert.equal(fresh.servers[0].verdict, 'ok', 'the first results have nothing to be slower than');
});

test('a server that stops answering says why and shows what changed', () => {
  const down = [...usual('alice'), appRec('alice', 10, [address('192.0.2.10', null, [[22, 'dropped']])])];
  const s = summarizeFleet(names, down);
  assert.equal(s.servers[0].verdict, 'down');
  assert.equal(s.servers[0].change, 'worse');
  assert.equal(s.servers[0].reasons[0].text, 'Nothing answers on 192.0.2.10.');
  assert.equal(s.servers[0].reasons[0].hint, 'A firewall is probably discarding it.');
  assert.equal(s.tone, 'down');
  assert.deepEqual(s.changed.map((c) => c.text), ['Alice is reachable less well than last time.']);
  assert.equal(s.headline, '1 connection needs a look.');

  const back = summarizeFleet(names, [...down, appRec('alice', 11, [address('192.0.2.10', 3, [[22, 'open']])])]);
  assert.equal(back.servers[0].change, 'better');
  assert.equal(back.changed[0].text, 'Alice is reachable again.');
});

test('one dead address is named next to the one that works, and a closed port is spelled out', () => {
  const two = summarizeFleet(names, [appRec('alice', 1, [address('192.0.2.10', 3, [[22, 'open'], [445, 'dropped']]), address('198.51.100.2', null, [[22, 'dropped']], null, 'old LAN')])]);
  const l = two.servers[0];
  assert.equal(l.verdict, 'partial');
  assert.deepEqual(l.reasons.map((r) => r.text), ['198.51.100.2 (old LAN) does not answer, but 192.0.2.10 does.', '192.0.2.10: port 445 dropped.']);
  assert.equal(l.reasons[1].hint, 'A firewall is probably discarding it.');
});

test('a Tailscale relay is named as the likely cause of a slow result', () => {
  const relayed = address('100.64.0.5', 40, [[22, 'open']]);
  relayed.path = { kind: 'relay', detail: 'via a relay' };
  const s = summarizeFleet(names, usual('alice', [appRec('alice', 10, [relayed])]));
  assert.equal(s.servers[0].verdict, 'slow');
  assert.equal(s.servers[0].reasons[0].hint, 'Tailscale is relaying this connection instead of connecting directly.');
});

test('each pair is compared with its own earlier connect times', () => {
  const good = (at: number, ms: number) => mrec(at, [{ source: 'alice', cells: [mcell('builder', 'open', ms), mcell('builder', 'open', ms, 445)] }, { source: 'builder', cells: [mcell('alice', 'open', 1)] }]);
  const history = [good(1, 3), good(2, 3), good(3, 3), good(4, 3)];
  const quiet = summarizeFleet(names, [...history, good(5, 3.5)]);
  assert.equal(quiet.pairs.length, 2);
  assert.ok(quiet.pairs.every((p) => p.verdict === 'ok' && p.reasons.length === 0));

  const slow = summarizeFleet(names, [...history, good(5, 12)]);
  const p = slow.pairs.find((x) => x.source === 'alice')!;
  assert.equal(p.verdict, 'slow');
  assert.equal(p.ms, 12);
  assert.equal(p.usual, 3);
  assert.equal(p.reasons[0].text, 'From Alice to Builder: 12.0 ms, usually 3.0 ms.');
  assert.deepEqual(p.trend, [3, 3, 3, 3, 12]);
  assert.equal(slow.pairs.find((x) => x.source === 'builder')?.verdict, 'ok', 'the other direction is judged on its own');
});

test('a blocked pair explains itself and an unfinished source row is not counted', () => {
  const blocked = mrec(2, [{ source: 'alice', cells: [mcell('builder', 'open', 1, 22), mcell('builder', 'dropped', null, 445)] }, { source: 'builder', error: 'sign-in failed', cells: [] }]);
  const earlier = mrec(1, [{ source: 'alice', cells: [mcell('builder', 'open', 1, 22), mcell('builder', 'open', 1, 445)] }]);
  const s = summarizeFleet(names, [earlier, blocked]);
  assert.equal(s.pairs.length, 1, 'the source that could not be tested has no line');
  const p = s.pairs[0];
  assert.equal(p.verdict, 'partial');
  assert.equal(p.label, '1 of 2 reachable');
  assert.equal(p.reasons[0].text, 'From Alice to Builder, 192.0.2.20: port 445 dropped.');
  assert.equal(p.reasons[0].hint, 'Dropped between the two servers.');
  assert.equal(p.change, 'worse');
  assert.equal(s.problems, 1);
  assert.equal(issuesOf(s)[0].who, 'Alice → Builder');
});

test('the problems come first, the fine ones are left out', () => {
  const s = summarizeFleet(names, [
    ...usual('alice', [appRec('alice', 10, [address('192.0.2.10', 12, [[22, 'open']], 100)])]),
    appRec('builder', 1, [address('192.0.2.30', null, [[22, 'dropped']])]),
  ]);
  assert.deepEqual(issuesOf(s).map((i) => [i.who, i.verdict]), [['Builder', 'down'], ['Alice', 'slow']]);
  assert.equal(summarizeFleet(names, []).headline, 'Not checked yet.');
  assert.deepEqual(appRuns([{ kind: 'app', key: 'alice', at: 1, data: 'broken' }], 'alice'), [], 'a damaged record is ignored');
});

test('what a click runs: every connection check, the grid only for servers that can take it', () => {
  const host = (id: string, local = false): Host => ({ id, name: id, local }) as Host;
  const ok = { ok: true } as HostStatus;
  const down = { ok: false } as HostStatus;
  const hosts = [host('laptop', true), host('alice'), host('builder'), host('spare')];
  const plan = planFleetCheck(hosts, { alice: ok, builder: ok, spare: down }, (id) => (id === 'builder' ? 'a job is running on it' : ''), true);
  assert.deepEqual(plan.servers.map((s) => [s.id, s.speed, s.note]), [['alice', true, ''], ['builder', false, 'speed test skipped: a job is running on it'], ['spare', false, 'speed test skipped: cannot sign in']]);
  assert.deepEqual(plan.grid, ['alice']);
  assert.equal(plan.gridNote, 'The grid needs two servers that can be signed in to.');

  const calm = planFleetCheck(hosts, { alice: ok, builder: ok, spare: ok }, () => '', false);
  assert.deepEqual(calm.servers.map((s) => s.speed), [false, false, false]);
  assert.deepEqual(calm.grid, ['alice', 'builder', 'spare']);
  assert.equal(calm.gridNote, '');

  const partial = planFleetCheck(hosts, { alice: ok, builder: ok, spare: down }, () => '', false);
  assert.deepEqual(partial.grid, ['alice', 'builder']);
  assert.equal(partial.gridNote, 'Left out of the grid: spare (cannot sign in).');

  const many = Array.from({ length: 10 }, (_, i) => host(`s${i}`));
  const all = Object.fromEntries(many.map((h) => [h.id, ok]));
  const big = planFleetCheck(many, all, () => '', false);
  assert.equal(big.grid.length, 8);
  assert.equal(big.gridNote, 'The grid covers the first 8 servers.');
});

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bestRate, fmtMs, fmtRate, iperfAddresses, iperfPortProblem, isIp, listenedTcpPorts, pathsOf, previousApp, stateTone, summarizeCells, trend } from './nettest.ts';
import type { Host, NetAddressResult, NetMatrixCell, NetRecord, PortItem } from './types.ts';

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

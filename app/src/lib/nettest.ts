// Helpers for the network tests page: plain functions, tested in nettest.test.ts. The tests themselves run in the
// backend (see docs/NET_TESTS.md); this file only turns their results into words and decides what the buttons allow.

import type { Host, NetAddressResult, NetAppReport, NetMatrixCell, NetRecord, PortItem, PortState } from './types.ts';

export const STATE_LABEL: Record<PortState, string> = { open: 'open', refused: 'refused', dropped: 'dropped', unreachable: 'no route' };

export type Tone = 'ok' | 'warn' | 'down';

/** Refused means the host answered (it is up); dropped and no route mean nothing came back. */
export function stateTone(s: PortState): Tone {
  return s === 'open' ? 'ok' : s === 'refused' ? 'warn' : 'down';
}

/** The TCP ports a server accepts connections on from other machines (not loopback-only), sorted and unique. */
export function listenedTcpPorts(ports: PortItem[], limit = 24): number[] {
  const set = new Set<number>();
  for (const p of ports) {
    if (!p.proto.toLowerCase().startsWith('tcp')) continue;
    if (p.address === '127.0.0.1' || p.address === '::1' || p.address.startsWith('127.')) continue;
    set.add(p.port);
  }
  return [...set].sort((a, b) => a - b).slice(0, limit);
}

export function fmtRate(mbps: number | null | undefined): string {
  if (mbps == null) return '–';
  if (mbps >= 1000) return `${(mbps / 1000).toFixed(2)} Gbit/s`;
  return `${mbps >= 100 ? Math.round(mbps) : mbps.toFixed(1)} Mbit/s`;
}

export function fmtMs(ms: number | null | undefined): string {
  if (ms == null) return '–';
  return ms >= 100 ? `${Math.round(ms)} ms` : `${ms.toFixed(1)} ms`;
}

/** How a result differs from the one before it: "+12%", "−30%", or nothing when there is nothing to compare. */
export function trend(prev: number | null | undefined, now: number | null | undefined): string {
  if (prev == null || now == null || prev <= 0) return '';
  const pct = Math.round(((now - prev) / prev) * 100);
  if (pct === 0) return 'same as last time';
  return `${pct > 0 ? '+' : '−'}${Math.abs(pct)}% since last time`;
}

export interface CellSummary {
  open: number;
  total: number;
  tone: Tone;
  label: string;
}

/** One grid cell: how many of the tested addresses and ports a source could connect to. */
export function summarizeCells(cells: NetMatrixCell[]): CellSummary {
  const total = cells.length;
  const open = cells.filter((c) => c.state === 'open').length;
  if (total === 0) return { open, total, tone: 'warn', label: 'not tested' };
  if (open === total) return { open, total, tone: 'ok', label: `all ${total} reachable` };
  if (open === 0) {
    const dropped = cells.some((c) => c.state === 'dropped');
    return { open, total, tone: 'down', label: dropped ? 'blocked (no answer)' : cells.every((c) => c.state === 'refused') ? 'refused' : 'unreachable' };
  }
  return { open, total, tone: 'warn', label: `${open} of ${total} reachable` };
}

/** The same server's ports, reached on each address, side by side: which path works. */
export function pathsOf(cells: NetMatrixCell[]): { addr: string; open: number; total: number }[] {
  const by = new Map<string, { open: number; total: number }>();
  for (const c of cells) {
    const e = by.get(c.addr) ?? { open: 0, total: 0 };
    e.total += 1;
    if (c.state === 'open') e.open += 1;
    by.set(c.addr, e);
  }
  return [...by.entries()].map(([addr, v]) => ({ addr, ...v }));
}

/** The result of the same host's previous app test before `before` (a unix time), if one was kept. */
export function previousApp(records: NetRecord[], host: string, before: number): NetAppReport | null {
  const older = records.filter((r) => r.kind === 'app' && r.key === host && r.at < before).sort((a, b) => b.at - a.at);
  return (older[0]?.data as NetAppReport | undefined) ?? null;
}

export function bestRate(a: NetAddressResult[], dir: 'down' | 'up'): number | null {
  const v = a.map((x) => (dir === 'down' ? x.throughput?.down_mbps : x.throughput?.up_mbps)).filter((n): n is number => n != null);
  return v.length ? Math.max(...v) : null;
}

const V4 = /^\d{1,3}(\.\d{1,3}){3}$/;
const V6 = /^[0-9a-fA-F:]+$/;

/** An IP address, not a name: the iperf3 test binds the listener to it. */
export function isIp(s: string): boolean {
  return V4.test(s) || (s.includes(':') && V6.test(s));
}

/** The receiving server's enabled addresses that can be used for the iperf3 test. */
export function iperfAddresses(host: Host): string[] {
  return host.addresses.filter((a) => a.enabled && isIp(a.addr)).map((a) => a.addr);
}

export const RESERVED_PORTS = [9105, 9106, 9110, 9292];

/** Null when the port is acceptable for the iperf3 listener, otherwise the reason. */
export function iperfPortProblem(port: number): string | null {
  if (!Number.isInteger(port) || port < 1024 || port > 65535) return 'Use a whole number from 1024 to 65535.';
  if (RESERVED_PORTS.includes(port)) return `Port ${port} belongs to another service of this fleet.`;
  return null;
}

/** The tone class for a Tailscale path: a direct path is good, a relay is slower, the rest is just information. */
export function pathTone(kind: string): string {
  return kind === 'direct' ? 'tone-ok' : kind === 'relay' ? 'tone-warn' : 'tone-muted';
}

/** The tone class for how an iperf3 test ended. */
export function iperfTone(state: string): string {
  return state === 'unavailable' ? 'tone-warn' : 'tone-down';
}

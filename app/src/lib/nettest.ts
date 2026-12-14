// Helpers for the network tests page: plain functions, tested in nettest.test.ts. The tests themselves run in the
// backend (see docs/NET_TESTS.md); this file only turns their results into words and decides what the buttons allow.

import type { Host, HostStatus, NetAddressResult, NetAppReport, NetMatrixCell, NetMatrixReport, NetRecord, PortItem, PortState } from './types.ts';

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

// ---- the fleet check: one answer from the saved results ---------------------------------------------------------
// Every judgement below compares a result with that same server's (or pair's) own earlier results: "12 ms, usually
// 3 ms". There are no fixed limits to tune; with fewer than MIN_HISTORY earlier results nothing is called slow.

export type Verdict = 'ok' | 'slow' | 'partial' | 'down' | 'untested';
export type Change = 'worse' | 'better';
export interface Reason {
  text: string;
  hint: string | null;
}

/** Earlier results needed before a result can be called slower than usual. */
export const MIN_HISTORY = 3;
const HISTORY_KEPT = 20;

export function median(values: number[]): number | null {
  if (values.length === 0) return null;
  const s = [...values].sort((a, b) => a - b);
  const mid = s.length >> 1;
  return s.length % 2 ? s[mid] : (s[mid - 1] + s[mid]) / 2;
}

/** What this reading usually is: the median of its own recent earlier results, once there are enough of them. */
export function usualOf(earlier: (number | null | undefined)[]): number | null {
  const v = earlier.filter((n): n is number => n != null).slice(-HISTORY_KEPT);
  return v.length >= MIN_HISTORY ? median(v) : null;
}

/** A time is worse when it is at least twice its usual and at least 3 ms more; a rate when it is under 60% of usual. */
export function isWorse(kind: 'time' | 'rate', now: number | null | undefined, usual: number | null): boolean {
  if (now == null || usual == null) return false;
  return kind === 'time' ? now > Math.max(usual * 2, usual + 3) : now < usual * 0.6;
}

/** "12 ms, usually 3 ms". */
export function againstUsual(kind: 'time' | 'rate', now: number, usual: number): string {
  const f = kind === 'time' ? fmtMs : fmtRate;
  return `${f(now)}, usually ${f(usual)}`;
}

const isApp = (d: unknown): d is NetAppReport => !!d && Array.isArray((d as NetAppReport).addresses);
const isMatrix = (d: unknown): d is NetMatrixReport => !!d && Array.isArray((d as NetMatrixReport).rows);

/** The kept app-to-server results of one server, oldest first. */
export function appRuns(records: NetRecord[], host: string): { at: number; report: NetAppReport }[] {
  return records
    .filter((r) => r.kind === 'app' && r.key === host && isApp(r.data))
    .sort((a, b) => a.at - b.at)
    .map((r) => ({ at: r.at, report: r.data as NetAppReport }));
}

/** The addresses that answered the connection checks. */
export function answering(report: NetAppReport): NetAddressResult[] {
  return report.addresses.filter((a) => a.latency.received > 0);
}

/** The delay of the best address that answered, or null when none did. */
export function bestDelay(report: NetAppReport): number | null {
  const v = answering(report).map((a) => a.latency.avg_ms).filter((n): n is number => n != null);
  return v.length ? Math.min(...v) : null;
}

/** Ports that did not accept a connection on an address that otherwise answers (the others say nothing useful). */
export function portProblems(report: NetAppReport): { addr: string; port: number; state: PortState; hint: string | null }[] {
  return answering(report).flatMap((a) => a.ports.filter((p) => p.state !== 'open').map((p) => ({ addr: a.addr, port: p.port, state: p.state, hint: p.hint })));
}

export type Reach = 'up' | 'partial' | 'down';
const RANK: Record<Reach, number> = { up: 0, partial: 1, down: 2 };

/** Whether this device can reach the server: every address and port, some of them, or none. */
export function reachOf(report: NetAppReport): Reach {
  const up = answering(report).length;
  if (up === 0) return 'down';
  return up < report.addresses.length || portProblems(report).length > 0 ? 'partial' : 'up';
}

function changeOf(before: Reach | null, now: Reach): Change | null {
  if (before == null || before === now) return null;
  return RANK[now] > RANK[before] ? 'worse' : 'better';
}

function firstHint(report: NetAppReport): string | null {
  for (const a of report.addresses) for (const p of a.ports) if (p.hint) return p.hint;
  return null;
}

export interface ServerLine {
  id: string;
  name: string;
  verdict: Verdict;
  reasons: Reason[];
  delay: number | null;
  delayUsual: number | null;
  down: number | null;
  downUsual: number | null;
  up: number | null;
  checkedAt: number | null;
  /** The best delay of every kept run, oldest first, for the small trend line. */
  trend: (number | null)[];
  change: Change | null;
}

function serverReasons(report: NetAppReport): Reason[] {
  const out: Reason[] = [];
  const up = answering(report);
  if (up.length === 0) {
    out.push({ text: `Nothing answers on ${report.addresses.map((a) => a.addr).join(', ') || 'any address'}.`, hint: firstHint(report) ?? 'Check that the server is on and that the address is right.' });
    return out;
  }
  for (const a of report.addresses.filter((x) => x.latency.received === 0)) {
    out.push({ text: `${a.addr}${a.label ? ` (${a.label})` : ''} does not answer, but ${up[0].addr} does.`, hint: a.ports.find((p) => p.hint)?.hint ?? 'Use the address that works, or look at the firewall for the one that does not.' });
  }
  const by = new Map<string, { addr: string; ports: number[]; state: PortState; hint: string | null }>();
  for (const p of portProblems(report)) {
    const e = by.get(`${p.addr}|${p.state}`) ?? { addr: p.addr, ports: [], state: p.state, hint: p.hint };
    e.ports.push(p.port);
    e.hint ??= p.hint;
    by.set(`${p.addr}|${p.state}`, e);
  }
  for (const e of by.values()) out.push({ text: `${e.addr}: port ${e.ports.join(', ')} ${STATE_LABEL[e.state]}.`, hint: e.hint });
  return out;
}

function serverLine(id: string, name: string, runs: { at: number; report: NetAppReport }[]): ServerLine {
  const empty: ServerLine = { id, name, verdict: 'untested', reasons: [], delay: null, delayUsual: null, down: null, downUsual: null, up: null, checkedAt: null, trend: [], change: null };
  const last = runs.at(-1);
  if (!last) return empty;
  const earlier = runs.slice(0, -1);
  const reach = reachOf(last.report);
  const delay = bestDelay(last.report);
  const delayUsual = usualOf(earlier.map((r) => bestDelay(r.report)));
  const down = bestRate(last.report.addresses, 'down');
  const downUsual = usualOf(earlier.map((r) => bestRate(r.report.addresses, 'down')));
  const reasons = serverReasons(last.report);
  let slow = false;
  if (reach !== 'down') {
    const relay = answering(last.report).some((a) => a.path?.kind === 'relay') ? 'Tailscale is relaying this connection instead of connecting directly.' : null;
    if (delay != null && delayUsual != null && isWorse('time', delay, delayUsual)) {
      slow = true;
      reasons.push({ text: `Delay ${againstUsual('time', delay, delayUsual)}.`, hint: relay });
    }
    if (down != null && downUsual != null && isWorse('rate', down, downUsual)) {
      slow = true;
      reasons.push({ text: `Download ${againstUsual('rate', down, downUsual)}.`, hint: relay });
    }
  }
  const verdict: Verdict = reach === 'down' ? 'down' : reach === 'partial' ? 'partial' : slow ? 'slow' : 'ok';
  const before = earlier.at(-1);
  return {
    id, name, verdict, reasons, delay, delayUsual, down, downUsual,
    up: bestRate(last.report.addresses, 'up'),
    checkedAt: last.at,
    trend: runs.map((r) => bestDelay(r.report)),
    change: changeOf(before ? reachOf(before.report) : null, reach),
  };
}

export interface PairLine {
  source: string;
  target: string;
  sourceName: string;
  targetName: string;
  verdict: Verdict;
  reasons: Reason[];
  open: number;
  total: number;
  label: string;
  ms: number | null;
  usual: number | null;
  checkedAt: number;
  trend: (number | null)[];
  change: Change | null;
}

function pairRuns(records: NetRecord[], source: string, target: string): { at: number; cells: NetMatrixCell[] }[] {
  const out: { at: number; cells: NetMatrixCell[] }[] = [];
  for (const r of [...records].sort((a, b) => a.at - b.at)) {
    if (r.kind !== 'matrix' || !isMatrix(r.data)) continue;
    const row = r.data.rows.find((x) => x.source === source && !x.error);
    const cells = row?.cells.filter((c) => c.target === target) ?? [];
    if (cells.length) out.push({ at: r.at, cells });
  }
  return out;
}

/** The typical connect time of a pair: the middle of the open connections' times. */
export function pairMs(cells: NetMatrixCell[]): number | null {
  return median(cells.filter((c) => c.state === 'open' && c.ms != null).map((c) => c.ms as number));
}

function reachOfCells(cells: NetMatrixCell[]): Reach {
  const s = summarizeCells(cells);
  return s.open === s.total ? 'up' : s.open === 0 ? 'down' : 'partial';
}

function pairReasons(cells: NetMatrixCell[], sourceName: string, targetName: string): Reason[] {
  const by = new Map<string, { addr: string; ports: number[]; state: PortState; hint: string | null }>();
  for (const c of cells.filter((x) => x.state !== 'open')) {
    const e = by.get(`${c.addr}|${c.state}`) ?? { addr: c.addr, ports: [], state: c.state, hint: c.hint };
    e.ports.push(c.port);
    e.hint ??= c.hint;
    by.set(`${c.addr}|${c.state}`, e);
  }
  return [...by.values()].map((e) => ({ text: `From ${sourceName} to ${targetName}, ${e.addr}: port ${e.ports.join(', ')} ${STATE_LABEL[e.state]}.`, hint: e.hint }));
}

function pairLine(source: { id: string; name: string }, target: { id: string; name: string }, runs: { at: number; cells: NetMatrixCell[] }[]): PairLine {
  const last = runs[runs.length - 1];
  const earlier = runs.slice(0, -1);
  const reach = reachOfCells(last.cells);
  const ms = pairMs(last.cells);
  const usual = usualOf(earlier.map((r) => pairMs(r.cells)));
  const reasons = pairReasons(last.cells, source.name, target.name);
  const slow = reach !== 'down' && ms != null && usual != null && isWorse('time', ms, usual);
  if (slow && ms != null && usual != null) reasons.push({ text: `From ${source.name} to ${target.name}: ${againstUsual('time', ms, usual)}.`, hint: null });
  const before = earlier.at(-1);
  const s = summarizeCells(last.cells);
  return {
    source: source.id, target: target.id, sourceName: source.name, targetName: target.name,
    verdict: reach === 'down' ? 'down' : reach === 'partial' ? 'partial' : slow ? 'slow' : 'ok',
    reasons, open: s.open, total: s.total, label: s.label, ms, usual, checkedAt: last.at,
    trend: runs.map((r) => pairMs(r.cells)),
    change: changeOf(before ? reachOfCells(before.cells) : null, reach),
  };
}

export interface FleetSummary {
  servers: ServerLine[];
  pairs: PairLine[];
  /** Down or partly working: the lines a person must look at. */
  problems: number;
  slower: number;
  changed: { who: string; change: Change; text: string }[];
  headline: string;
  tone: Tone;
  checkedAt: number | null;
}

const SEVERITY: Record<Verdict, number> = { down: 0, partial: 1, slow: 2, ok: 3, untested: 4 };

/** The one answer: every server and every pair judged against its own history, worst first, with what changed. */
export function summarizeFleet(hosts: { id: string; name: string }[], records: NetRecord[]): FleetSummary {
  const servers = hosts.map((h) => serverLine(h.id, h.name, appRuns(records, h.id)));
  const pairs: PairLine[] = [];
  for (const s of hosts) {
    for (const t of hosts) {
      if (s.id === t.id) continue;
      const runs = pairRuns(records, s.id, t.id);
      if (runs.length) pairs.push(pairLine(s, t, runs));
    }
  }
  const lines = [...servers, ...pairs].filter((l) => l.verdict !== 'untested');
  const bad = lines.filter((l) => l.verdict === 'down' || l.verdict === 'partial').length;
  const slower = lines.filter((l) => l.verdict === 'slow').length;
  const changed = [
    ...servers.filter((s) => s.change).map((s) => ({ who: s.name, change: s.change as Change, text: s.change === 'worse' ? `${s.name} is reachable less well than last time.` : `${s.name} is reachable again.` })),
    ...pairs.filter((p) => p.change).map((p) => ({ who: `${p.sourceName} → ${p.targetName}`, change: p.change as Change, text: p.change === 'worse' ? `${p.sourceName} reaches ${p.targetName} less well than last time.` : `${p.sourceName} reaches ${p.targetName} again.` })),
  ];
  const times = [...servers.map((s) => s.checkedAt), ...pairs.map((p) => p.checkedAt)].filter((n): n is number => n != null);
  const checkedAt = times.length ? Math.max(...times) : null;
  let headline: string;
  if (lines.length === 0) headline = 'Not checked yet.';
  else if (bad === 0 && slower === 0) headline = 'Everything works.';
  else {
    const parts = [bad ? `${bad} ${bad === 1 ? 'connection needs' : 'connections need'} a look` : '', slower ? `${slower} ${slower === 1 ? 'is' : 'are'} slower than usual` : ''].filter(Boolean);
    headline = bad ? `${parts.join('; ')}.` : `Everything works; ${parts[0]}.`;
  }
  const tone: Tone = lines.some((l) => l.verdict === 'down') ? 'down' : bad || slower ? 'warn' : 'ok';
  return { servers, pairs, problems: bad, slower, changed, headline, tone, checkedAt };
}

/** Lines that are not simply fine, the worst first: the only ones the summary spells out. */
export function issuesOf(summary: FleetSummary): { who: string; verdict: Verdict; reasons: Reason[] }[] {
  return [
    ...summary.servers.map((s) => ({ who: s.name, verdict: s.verdict, reasons: s.reasons })),
    ...summary.pairs.map((p) => ({ who: `${p.sourceName} → ${p.targetName}`, verdict: p.verdict, reasons: p.reasons })),
  ]
    .filter((l) => l.verdict !== 'ok' && l.verdict !== 'untested')
    .sort((a, b) => SEVERITY[a.verdict] - SEVERITY[b.verdict]);
}

/** The tone class for a verdict badge, as a whole class name (the CSS check cannot see built-up names). */
export function verdictTone(v: Verdict): string {
  return v === 'ok' ? 'tone-ok' : v === 'down' ? 'tone-down' : v === 'untested' ? 'tone-muted' : 'tone-warn';
}

export const VERDICT_LABEL: Record<Verdict, string> = { ok: 'works', slow: 'slower than usual', partial: 'partly works', down: 'not reachable', untested: 'not checked' };

// ---- what a fleet check runs -----------------------------------------------------------------------------------

export const MAX_GRID_SERVERS = 8;

export interface PlannedServer {
  id: string;
  name: string;
  /** Whether the speed test runs on this one. */
  speed: boolean;
  /** Why something was left out of it, shown with its progress. */
  note: string;
}

export interface FleetPlan {
  servers: PlannedServer[];
  /** The servers that take part in the grid (can sign in, not busy). */
  grid: string[];
  gridNote: string;
}

/**
 * What one click runs: the connection check for every server (it explains a server that cannot be reached, so it is
 * never skipped), the speed test only where the server can be signed in to and is not busy, and the grid across the
 * servers that can be signed in to. A busy server (a job running or on hold) is left out of anything that loads it.
 */
export function planFleetCheck(hosts: Host[], statuses: Record<string, HostStatus | undefined>, blocked: (id: string) => string, speed: boolean): FleetPlan {
  const servers = hosts.filter((h) => !h.local);
  const planned = servers.map((h): PlannedServer => {
    let sp = speed;
    let note = '';
    if (speed && !statuses[h.id]?.ok) {
      sp = false;
      note = 'speed test skipped: cannot sign in';
    } else if (speed && blocked(h.id)) {
      sp = false;
      note = `speed test skipped: ${blocked(h.id)}`;
    }
    return { id: h.id, name: h.name, speed: sp, note };
  });
  const usable = servers.filter((h) => statuses[h.id]?.ok && !blocked(h.id));
  const grid = usable.slice(0, MAX_GRID_SERVERS).map((h) => h.id);
  const left = servers.filter((h) => !usable.includes(h)).map((h) => `${h.name} (${statuses[h.id]?.ok ? blocked(h.id) : 'cannot sign in'})`);
  let gridNote = '';
  if (grid.length < 2) gridNote = 'The grid needs two servers that can be signed in to.';
  else if (left.length) gridNote = `Left out of the grid: ${left.join('; ')}.`;
  else if (usable.length > grid.length) gridNote = `The grid covers the first ${MAX_GRID_SERVERS} servers.`;
  return { servers: planned, grid, gridNote };
}

/** The tone class for an overall tone, as a whole class name. */
export function toneClass(t: Tone): string {
  return t === 'ok' ? 'tone-ok' : t === 'warn' ? 'tone-warn' : 'tone-down';
}

/** What a grid cell shows: the connect time when it is fine, the reason when it is not. */
export function pairCellText(p: Pick<PairLine, 'verdict' | 'ms' | 'label'>): string {
  if (p.verdict === 'ok' || p.verdict === 'slow') return fmtMs(p.ms);
  return p.label;
}

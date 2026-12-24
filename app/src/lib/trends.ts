// How each server's disk, memory and load have been moving. The backend keeps the samples in the app's database (one
// at most every ten minutes, 30 days per server); the window shows the newest 300. Never required: without them the
// trends are simply absent.

import { fullestDisk } from './derive.ts';
import type { HostStatus } from './types.ts';
import { trendSamples } from './localdata.ts';

export interface Sample {
  /** Epoch seconds. */
  t: number;
  disk: number | null;
  mem: number | null;
  /** One-minute load as a percentage of the cores. */
  load: number | null;
}

export const MIN_GAP_SECONDS = 600;
export const MAX_SAMPLES = 300;

export function sampleOf(s: HostStatus): Sample | null {
  if (!s.ok || !s.facts) return null;
  const f = s.facts;
  const mem = f.mem_total_mb && f.mem_avail_mb != null ? Math.round(((f.mem_total_mb - f.mem_avail_mb) / f.mem_total_mb) * 100) : null;
  const load1 = Number.parseFloat(f.load);
  const load = f.cores && Number.isFinite(load1) ? Math.round((load1 / f.cores) * 100) : null;
  return { t: s.checked_at, disk: fullestDisk(s)?.percent ?? null, mem, load };
}

/** Add a sample unless the last one is too recent; keeps the newest `MAX_SAMPLES`. Returns the same list when nothing is added. */
export function appendSample(list: Sample[], next: Sample): Sample[] {
  const last = list[list.length - 1];
  if (last && next.t - last.t < MIN_GAP_SECONDS) return list;
  if (last && next.t < last.t) return list;
  return [...list, next].slice(-MAX_SAMPLES);
}

/** SVG polyline points for `values` (nulls skipped) inside a `w` by `h` box, 0 to 100 on the vertical axis. */
export function sparkPoints(values: (number | null)[], w: number, h: number): string {
  const pts = values.map((v, i) => ({ v, i })).filter((p): p is { v: number; i: number } => p.v !== null);
  if (pts.length < 2) return '';
  const span = Math.max(1, values.length - 1);
  return pts.map((p) => `${((p.i / span) * w).toFixed(1)},${(h - (Math.min(100, Math.max(0, p.v)) / 100) * h).toFixed(1)}`).join(' ');
}

/** "up 6 points since 5 days ago", or '' when there is too little to say. */
export function changeNote(list: Sample[], key: 'disk' | 'mem' | 'load', nowSec: number): string {
  const vals = list.filter((s) => s[key] !== null);
  if (vals.length < 4) return '';
  const first = vals[0];
  const last = vals[vals.length - 1];
  const d = Math.round((last[key] as number) - (first[key] as number));
  if (Math.abs(d) < 3) return 'steady';
  const days = (nowSec - first.t) / 86400;
  const since = days < 1 ? `${Math.max(1, Math.round(days * 24))} h` : `${Math.round(days)} day${Math.round(days) === 1 ? '' : 's'}`;
  return `${d > 0 ? 'up' : 'down'} ${Math.abs(d)} point${Math.abs(d) === 1 ? '' : 's'} over ${since}`;
}

/** A server's trend from the app's database (the backend records one sample per probe, at most every ten minutes).
 * Empty when there is none or the database cannot be read; never throws. */
export async function loadSamples(host: string): Promise<Sample[]> {
  try {
    return await trendSamples(host, MAX_SAMPLES);
  } catch {
    return [];
  }
}

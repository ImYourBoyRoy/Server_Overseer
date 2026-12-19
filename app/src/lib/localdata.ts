// The app's database on this computer (`~/.config/overseer/overseer.db`): what it holds, and the calls that read and
// control it. The backend fills it as the app works (every probe, every policy, settings and status read); the window
// only reads it, clears a kind of history, or forgets a server. Nothing here contacts a server.

import { invoke } from '@tauri-apps/api/core';
import type { ConfigKind } from './changes.ts';

export interface StoreInfo {
  path: string;
  bytes: number;
  runs: number;
  nettests: number;
  samples: number;
  versions: number;
  /** Servers with a trend or configuration versions stored. */
  hosts: string[];
}

export type StoreCategory = 'runs' | 'nettests' | 'samples' | 'versions';

export interface ConfigVersion {
  id: number;
  host: string;
  kind: ConfigKind;
  /** Epoch seconds: when this exact content was first and last seen. */
  first_seen: number;
  last_seen: number;
  revision: string | null;
  body: unknown;
  /** The version before it, for the same server and kind; null for the first copy the app saw. */
  previous: unknown;
}

export interface TrendSample {
  /** Epoch seconds. */
  t: number;
  disk: number | null;
  mem: number | null;
  load: number | null;
}

export const storeInfo = () => invoke<StoreInfo>('store_info');
export const storeClear = (category: StoreCategory) => invoke<StoreInfo>('store_clear', { category });
export const storeForgetHost = (id: string) => invoke<StoreInfo>('store_forget_host', { id });
export const configVersions = (id: string, kind?: ConfigKind, limit?: number) => invoke<ConfigVersion[]>('config_versions', { id, kind: kind ?? null, limit: limit ?? null });
export const fleetChanges = (since: number, limit?: number) => invoke<ConfigVersion[]>('fleet_changes', { since, limit: limit ?? null });
export const trendSamples = (id: string, limit?: number) => invoke<TrendSample[]>('trend_samples', { id, limit: limit ?? null });
export const trendImport = (id: string, samples: TrendSample[]) => invoke<number>('trend_import', { id, samples });

export const CATEGORY_LABEL: Record<StoreCategory, string> = {
  runs: 'Past runs',
  nettests: 'Network test results',
  samples: 'Disk, memory and load trends',
  versions: 'Configuration history',
};

/** Trend samples an earlier version kept in the window's own storage are moved into the database once, then removed
 * from the window's storage. Safe to call more than once; never throws. */
export async function importWindowTrends(): Promise<void> {
  let keys: string[];
  try {
    keys = Object.keys(localStorage).filter((k) => k.startsWith('overseer.trend.'));
  } catch {
    return;
  }
  for (const k of keys) {
    const host = k.slice('overseer.trend.'.length);
    // A name the database would refuse (see `valid_host`) can never be imported: drop it instead of retrying at every launch.
    if (!/^[A-Za-z0-9._-]{1,64}$/.test(host)) {
      try {
        localStorage.removeItem(k);
      } catch {
        /* nothing to do */
      }
      continue;
    }
    try {
      const list = JSON.parse(localStorage.getItem(k) ?? '[]') as TrendSample[];
      const valid = Array.isArray(list) ? list.filter((s) => typeof s?.t === 'number').map((s) => ({ t: s.t, disk: s.disk ?? null, mem: s.mem ?? null, load: s.load ?? null })) : [];
      if (valid.length) await trendImport(host, valid);
      localStorage.removeItem(k);
    } catch {
      /* leave it for next time */
    }
  }
}

/** "4.2 MB" */
export function sizeText(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

// The one place the fleet page's runs live, so a run keeps going (and stays visible) when you open a server and come
// back. History and the limits are saved by the backend; nothing here is a secret.

import { bulkPrefs, bulkSetExcluded, bulkSetLimits, daemonCall, historyClear, historyLoad, historySave, installDaemonSaved, onInstallProgress, settingsBackup } from './api.ts';
import type { Handle, Item, Run, RunSettings } from './bulkrun.ts';
import { clampSettings, DEFAULTS, execute, messageOf, newRun, runSummary } from './bulkrun.ts';
import { notify } from './notify.ts';
import type { Env } from './bulkwork.ts';
import { makeWork } from './bulkwork.ts';
import { viewFor } from './daemon.svelte.ts';
import type { BulkKind } from './derive.ts';
import type { BulkPrefs, HostStatus } from './types.ts';

const KIND_TITLE: Record<BulkKind, string> = { daemon: 'Install or update the daemon', updates: 'Install updates', reboot: 'Restart', shutdown: 'Shut down', settings: 'Copy update settings', service: 'Change a service' };
const POLL_MS = 4000;
/** The backend keeps the newest 200 runs; the window shows no more than that either. */
const HISTORY_CAP = 200;

/** The window's real calls, in the shape the runner wants. */
export function realEnv(probe: (id: string) => Promise<HostStatus>): Env {
  return {
    nowMs: () => Date.now(),
    sleep: (ms) => new Promise((r) => setTimeout(r, ms)),
    pollMs: POLL_MS,
    installDaemon: (h, o) => installDaemonSaved(h, o),
    call: (h, op) => daemonCall(h, op),
    refreshLight: (h) => viewFor(h).refreshLight(),
    refreshHeavy: (h) => viewFor(h).refreshHeavy(),
    job: (h, id) => viewFor(h).jobs.find((j) => j.id === id),
    reachable: (h) => viewFor(h).availability === 'ready',
    busy: (h) => !!viewFor(h).status?.running,
    daemonVersion: (h) => viewFor(h).status?.daemon_version,
    features: (h) => viewFor(h).status?.features,
    verdict: (h) => {
      const v = viewFor(h).verdict;
      return v ? { id: v.id, action: v.doc.restart.action, blockers: v.doc.restart.blockers.length } : null;
    },
    probe,
    settingsApplied: (h, info) => viewFor(h).acceptSettings(info),
  };
}

const plain = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

class BulkStore {
  /** The run being tracked now, or the last one until it is dismissed. */
  active = $state<Run | null>(null);
  history = $state<Run[]>([]);
  prefs = $state<BulkPrefs>({ excluded: [], limits: {} });
  loaded = $state(false);
  problem = $state('');
  /** Set while the history cannot be saved: a settings run cannot then be undone later, so it is shown, not swallowed. */
  historyProblem = $state('');
  private handle: Handle | null = null;
  private unlisten: (() => void) | null = null;

  get working(): boolean {
    return this.active?.state === 'running';
  }

  async init(): Promise<void> {
    if (!this.loaded) {
      try {
        this.history = (await historyLoad()) as Run[];
        this.prefs = await bulkPrefs();
      } catch (e) {
        this.problem = String(e);
      }
      this.loaded = true;
    }
    if (!this.unlisten) {
      // Install progress lines name the host; show the latest on that host's step.
      this.unlisten = () => {};
      void onInstallProgress((p) => {
        const s = this.active?.kind === 'daemon' ? this.active.steps.find((x) => x.host === p.host && (x.state === 'starting' || x.state === 'running')) : undefined;
        if (s && p.line) {
          s.state = 'running';
          s.text = p.line;
        }
      }).then((u) => (this.unlisten = u));
    }
  }

  isExcluded(id: string): boolean {
    return this.prefs.excluded.includes(id);
  }

  async setExcluded(id: string, excluded: boolean): Promise<void> {
    try {
      this.prefs = await bulkSetExcluded(id, excluded);
    } catch (e) {
      this.problem = String(e);
    }
  }

  /** The limits to start with for this kind: what was saved, else the defaults. */
  limitsFor(kind: BulkKind): RunSettings {
    const saved = this.prefs.limits[kind];
    return clampSettings(saved ? { maxParallel: saved.max_parallel, stopAfter: saved.stop_after, canary: saved.canary } : {}, kind);
  }

  defaultsFor(kind: BulkKind) {
    return DEFAULTS[kind];
  }

  async saveLimits(kind: BulkKind, maxParallel: number, stopAfter: number, canary: number): Promise<void> {
    try {
      this.prefs = await bulkSetLimits(kind, { max_parallel: maxParallel, stop_after: stopAfter, canary });
    } catch (e) {
      this.problem = String(e);
    }
  }

  /** `extra.title` replaces the generic title (an undo says so); it never names a server, because an OS notification shows it. */
  start(kind: BulkKind, items: Item[], limits: Partial<RunSettings>, probe: (id: string) => Promise<HostStatus>, extra: { title?: string; source?: string; undoOf?: string; service?: Run['service'] } = {}): void {
    if (this.working) return;
    const settings = clampSettings(limits, kind);
    const id = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
    const run = $state(newRun(kind, extra.title ?? KIND_TITLE[kind], items, settings, Date.now(), id, extra));
    this.active = run;
    const env = realEnv(probe);
    this.handle = execute(run, items, {
      nowMs: () => Date.now(),
      work: makeWork(kind, env, settings),
      save: (r) => {
        const rec = plain(r);
        historySave(rec).then(
          () => (this.historyProblem = ''),
          (e) => (this.historyProblem = `This run could not be saved to the history${run.kind === 'settings' || run.kind === 'service' ? ', so it may not be possible to undo it later' : ''}: ${messageOf(e)}`),
        );
        const i = this.history.findIndex((h) => h.id === rec.id);
        if (i >= 0) this.history[i] = rec;
        else this.history.unshift(rec);
        if (this.history.length > HISTORY_CAP) this.history.splice(HISTORY_CAP);
      },
    });
    // Tell the person when it ends, unless they are looking at the window and everything went well.
    void this.handle.done.then(() => {
      const failed = run.steps.some((s) => s.state === 'failed' || s.state === 'unknown');
      if (run.state === 'done' && !failed && document.hasFocus()) return;
      const verdict = run.state === 'breaker' ? 'stopped early' : run.state === 'stopped' ? 'stopped' : failed ? 'finished with problems' : 'finished';
      void notify(`${run.title}: ${verdict}`, runSummary(run));
    });
  }

  stop(): void {
    this.handle?.stop();
  }

  dismiss(): void {
    if (!this.working) this.active = null;
  }

  async clearHistory(): Promise<void> {
    try {
      await historyClear();
      this.history = this.active ? this.history.filter((h) => h.id === this.active?.id) : [];
    } catch (e) {
      this.problem = String(e);
    }
  }

  async backup(): Promise<string> {
    return settingsBackup();
  }
}

export const bulk = new BulkStore();

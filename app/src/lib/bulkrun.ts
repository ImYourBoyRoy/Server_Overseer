// The scheduler behind every bulk action: a bounded pool of workers that take servers one at a time, a circuit
// breaker that stops starting new servers after too many failures, and a stop that never touches a server already
// being worked on. Plain TypeScript with injected dependencies, so it is tested without a window or a host.

import type { AccountChoice, ServiceAction, UpdateSettings } from './types.ts';
import type { BulkKind } from './derive.ts';

export type StepState = 'queued' | 'starting' | 'running' | 'waiting' | 'ok' | 'failed' | 'skipped' | 'unknown';
export type RunState = 'running' | 'done' | 'stopped' | 'breaker';

/** The symbol and the word for each step state, shared by every list of steps (a symbol alone is never the only signal). */
export const STEP_MARK: Record<StepState, string> = { queued: '…', starting: '↻', running: '↻', waiting: '⏳', ok: '✓', failed: '✕', skipped: '–', unknown: '?' };
export const STEP_WORD: Record<StepState, string> = { queued: 'Waiting', starting: 'Starting', running: 'Running', waiting: 'Waiting', ok: 'Done', failed: 'Failed', skipped: 'Skipped', unknown: 'Unknown' };

/** What a settings write needs to be undone, saved in the run's history BEFORE the first write (so a crash between the host's
 * write and the history save cannot lose `before`). `revision_after` is filled in once the host confirmed the write. */
export interface StepUndo {
  /** The managed settings the host had when the preview was read. */
  before: UpdateSettings;
  /** What was (or will be) written. */
  result: UpdateSettings;
  revision_before: string;
  revision_after?: string;
}

/** What a unit was doing, as the host reported it: the part of `UnitInfo` a service run compares and restores. */
export interface UnitState {
  active: string;
  sub: string;
  /** systemd's `UnitFileState`: `enabled`, `disabled`, `static`, ... */
  enablement: string;
  /** systemd's `Result` word (`success`, `exit-code`, ...), or empty. */
  result: string;
  /** Unix seconds it last became active, and its main process: how a lost restart is told from no restart. */
  since: number | null;
  pid: number | null;
  /** systemd's `Type`; empty or missing when unknown (an older daemon, a record written before it existed). */
  unitType?: string;
}

/** A service run's record for one server, saved BEFORE the first write (the state the unit was in) and completed once the host
 * confirmed the result (the state the run left it in). Undo reads only this. */
export interface StepService {
  unit: string;
  action: ServiceAction;
  before: UnitState;
  after?: UnitState;
}

export interface Step {
  host: string;
  name: string;
  state: StepState;
  text: string;
  jobId?: string;
  /** Settings runs only: the write-ahead undo record. */
  undo?: StepUndo;
  /** Service runs only: the write-ahead record of what the unit was, and what the run left it as. */
  svc?: StepService;
  /** Epoch milliseconds. */
  startedAt?: number;
  endedAt?: number;
}

export interface RunSettings {
  /** How many servers are worked on at once. */
  maxParallel: number;
  /** Stop starting new servers after this many failures; 0 never stops. */
  stopAfter: number;
  /** How long a restarted server may take to answer again, in minutes. */
  backMinutes: number;
  /** Run on this many servers first and carry on only if every one of them succeeds (0 = no canary). */
  canary: number;
}

export interface Run {
  id: string;
  kind: BulkKind;
  title: string;
  /** Epoch seconds, as the history file stores it. */
  started: number;
  ended: number | null;
  state: RunState;
  settings: RunSettings;
  steps: Step[];
  note: string;
  /** Settings runs only: the server the settings were copied from (this file is private, under the app's own folder). */
  source?: string;
  /** Settings runs only: the id of the run this one undoes. */
  undoOf?: string;
  /** Service runs only: the unit and the action every server was asked for (a retry asks for the same). */
  service?: { unit: string; action: ServiceAction };
}

/** What a settings write needs to know, read when the preview was made. */
export interface SettingsMeta {
  /** The revision of the host's policy file the preview saw; a write quotes it and a different one is never overwritten. */
  expectRevision: string;
  before: UpdateSettings;
  result: UpdateSettings;
  /** An undo only: the settings the host must still hold for this to be an undo. Anything else is reported as "moved on". */
  holds?: UpdateSettings;
  /** An undo only: the file may have changed elsewhere since (the revision differs) while `holds` still matches; the write then uses a fresh revision. */
  fileMayChange?: boolean;
}

/** What a service write needs to know, read when the preview was made. */
export interface ServiceMeta {
  unit: string;
  action: ServiceAction;
  /** What the preview saw; the worker reads again and records what it finds before it writes. */
  before: UnitState;
  /** An undo only: the unit must still be in the state the run left it in (`dim` says which part), else it is "moved on". */
  holds?: { dim: 'up' | 'boot'; value: string };
}

/** What the work for one server needs to know, read when the run was planned. */
export interface Meta {
  /** The daemon is not installed yet (a first install, not an update). */
  fresh?: boolean;
  /** The account a first install runs as, chosen by the person for this run. An update keeps the account the host records. */
  account?: AccountChoice;
  /** The name the daemon reports for its own machine; a shutdown must repeat it. */
  daemonHost?: string;
  /** `uptime_since` before a restart, to tell the machine really restarted. */
  uptimeBefore?: string;
  /** A settings run: what to write, and what it replaces. */
  settings?: SettingsMeta;
  /** A service run: what to ask for, and what the unit was. */
  service?: ServiceMeta;
}

export interface Item {
  host: string;
  name: string;
  ok: boolean;
  /** Why not, when it is left out. */
  reason: string;
  meta?: Meta;
}

/** What a worker may do to its own step while it runs. */
export interface Control {
  step: Step;
  set(state: StepState, text: string): void;
  /** True once the person asked to stop: finish what is under way, start nothing new. */
  stopping(): boolean;
  /** Save the run now (a write-ahead record must be on disk before the write it protects). Absent in tests that do not save. */
  save?(): void;
}

export interface Deps {
  nowMs(): number;
  /** Do the work for one server. Resolve with `ok` or `skipped`; throw (or reject) to fail. */
  work(item: Item, ctl: Control): Promise<'ok' | 'skipped'>;
  /** Called at the start, after every step and at the end. Errors are swallowed. */
  save?(run: Run): void;
}

export const DEFAULTS: Record<BulkKind, { maxParallel: number; stopAfter: number; canary: number }> = {
  daemon: { maxParallel: 2, stopAfter: 2, canary: 0 },
  updates: { maxParallel: 4, stopAfter: 3, canary: 0 },
  reboot: { maxParallel: 1, stopAfter: 1, canary: 0 },
  shutdown: { maxParallel: 1, stopAfter: 1, canary: 0 },
  // A settings write is cheap and reversible; the canary proves the shape on the first server (the daemon accepts it,
  // apt-mark works there, the reply equals the preview) before the rest.
  settings: { maxParallel: 4, stopAfter: 2, canary: 1 },
  // A service action is one systemctl verb the host checks again; the canary proves the unit and the verb on the first server.
  service: { maxParallel: 4, stopAfter: 2, canary: 1 },
};

export const BACK_MINUTES = 15;

export function clampSettings(s: Partial<RunSettings>, kind: BulkKind): RunSettings {
  const d = DEFAULTS[kind];
  const n = (v: unknown, lo: number, hi: number, fallback: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, Math.round(v))) : fallback);
  return { maxParallel: n(s.maxParallel, 1, 8, d.maxParallel), stopAfter: n(s.stopAfter, 0, 50, d.stopAfter), backMinutes: n(s.backMinutes, 1, 120, BACK_MINUTES), canary: n(s.canary, 0, 3, d.canary) };
}

/** What is wrong with the pace values as typed, or ''. An emptied number box is `null`, which must not pass as a number. */
export function limitsProblem(l: { maxParallel: unknown; stopAfter: unknown; canary: unknown; backMinutes?: unknown }): string {
  const whole = (v: unknown, lo: number, hi: number) => typeof v === 'number' && Number.isInteger(v) && v >= lo && v <= hi;
  if (!whole(l.maxParallel, 1, 8)) return 'Servers at a time must be a whole number from 1 to 8.';
  if (!whole(l.stopAfter, 0, 50)) return 'Failures before stopping must be a whole number from 0 to 50.';
  if (!whole(l.canary, 0, 3)) return 'Servers to try first must be a whole number from 0 to 3.';
  if (l.backMinutes !== undefined && !whole(l.backMinutes, 1, 120)) return 'Minutes to wait must be a whole number from 1 to 120.';
  return '';
}

export const messageOf = (e: unknown): string => (e instanceof Error ? e.message : typeof e === 'string' ? e : (e as { message?: string })?.message ?? String(e));

const copyOf = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

export function newRun(kind: BulkKind, title: string, items: Item[], settings: RunSettings, nowMs: number, id: string, extra: { source?: string; undoOf?: string; service?: Run['service'] } = {}): Run {
  return {
    id,
    kind,
    title,
    started: Math.round(nowMs / 1000),
    ended: null,
    state: 'running',
    settings,
    note: '',
    ...(extra.source ? { source: extra.source } : {}),
    ...(extra.undoOf ? { undoOf: extra.undoOf } : {}),
    ...(extra.service ? { service: { ...extra.service } } : {}),
    steps: items.map((i) => ({
      host: i.host,
      name: i.name,
      state: i.ok ? 'queued' : 'skipped',
      text: i.ok ? 'Waiting for a free slot.' : i.reason,
      // Write-ahead: the record that undoes a settings write exists (and is saved by the first `save()`) before any write.
      ...(i.ok && i.meta?.settings ? { undo: { before: copyOf(i.meta.settings.before), result: copyOf(i.meta.settings.result), revision_before: i.meta.settings.expectRevision } } : {}),
      // Write-ahead for a service run: what the unit was is in the first saved record, before any write.
      ...(i.ok && i.meta?.service ? { svc: { unit: i.meta.service.unit, action: i.meta.service.action, before: copyOf(i.meta.service.before) } } : {}),
    })),
  };
}

export interface Handle {
  run: Run;
  /** Finish what is under way, start nothing new. */
  stop(): void;
  done: Promise<void>;
}

/** Run `items` with at most `run.settings.maxParallel` at a time. `run` is mutated as it goes (pass a reactive object).
 * With a canary, the first servers run alone and the rest start only if every one of them succeeded. */
export function execute(run: Run, items: Item[], deps: Deps): Handle {
  let stopRequested = false;
  let failures = 0;
  let tripped = false;
  const save = () => {
    try {
      deps.save?.(run);
    } catch {
      /* history is a convenience; a failed save never fails the run */
    }
  };
  const all = items.map((item, i) => ({ item, i })).filter((x) => x.item.ok);
  const holdText = () => (tripped ? `Not started: the run stopped after ${failures} failure${failures === 1 ? '' : 's'}.` : 'Not started: the run was stopped.');

  /** Work through `list` with `parallel` workers. Returns when every entry has been tried or held. */
  async function pool(list: typeof all, parallel: number, stopAfter: number) {
    const queue = list.slice();
    async function worker() {
      for (;;) {
        const next = queue.shift();
        if (!next) return;
        const step = run.steps[next.i];
        if (stopRequested || tripped) {
          step.state = 'skipped';
          step.text = holdText();
          continue;
        }
        step.state = 'starting';
        step.text = 'Starting…';
        step.startedAt = deps.nowMs();
        const ctl: Control = {
          step,
          set(state, text) {
            step.state = state;
            step.text = text;
          },
          stopping: () => stopRequested,
          save,
        };
        try {
          const out = await deps.work(next.item, ctl);
          step.state = out === 'skipped' ? 'skipped' : 'ok';
        } catch (e) {
          step.state = 'failed';
          step.text = messageOf(e);
          failures += 1;
          if (stopAfter > 0 && failures >= stopAfter && !tripped) {
            tripped = true;
            run.note = `Stopped starting new servers after ${failures} failure${failures === 1 ? '' : 's'}. Servers already under way were left to finish.`;
          }
        }
        step.endedAt = deps.nowMs();
        save();
      }
    }
    await Promise.all(Array.from({ length: Math.max(1, Math.min(parallel, list.length || 1)) }, () => worker()));
  }

  async function runAll() {
    const canary = run.settings.canary;
    if (canary > 0 && all.length > canary) {
      const first = all.slice(0, canary);
      const rest = all.slice(canary);
      // Any failure among the canaries ends the run, whatever the breaker says.
      await pool(first, canary, 1);
      if (first.some((x) => run.steps[x.i].state === 'failed')) {
        tripped = true;
        const named = first.filter((x) => run.steps[x.i].state === 'failed').map((x) => run.steps[x.i].name).join(', ');
        run.note = `A canary server failed, so the other ${rest.length} ${rest.length === 1 ? 'was' : 'were'} not started. Failed: ${named}.`;
        for (const x of rest) {
          run.steps[x.i].state = 'skipped';
          run.steps[x.i].text = 'Not started: the canary failed.';
        }
        return;
      }
      await pool(rest, run.settings.maxParallel, run.settings.stopAfter);
      return;
    }
    await pool(all, run.settings.maxParallel, run.settings.stopAfter);
  }

  save();
  const done = runAll().then(() => {
    run.state = tripped ? 'breaker' : stopRequested ? 'stopped' : 'done';
    if (stopRequested && !tripped) run.note = 'Stopped by you. Servers already under way were left to finish.';
    run.ended = Math.round(deps.nowMs() / 1000);
    save();
  });
  return {
    run,
    stop() {
      stopRequested = true;
    },
    done,
  };
}

/** A one-line summary of a finished or running run, for lists. */
export function runSummary(run: Run): string {
  const c = (s: StepState) => run.steps.filter((x) => x.state === s).length;
  const parts: string[] = [];
  if (c('ok')) parts.push(`${c('ok')} done`);
  if (c('failed')) parts.push(`${c('failed')} failed`);
  const open = c('queued') + c('starting') + c('running') + c('waiting');
  if (open) parts.push(`${open} in progress`);
  if (c('skipped')) parts.push(`${c('skipped')} skipped`);
  if (c('unknown')) parts.push(`${c('unknown')} unknown`);
  return parts.join(' · ') || 'nothing to do';
}

/** The servers a finished run did not get through: failed or unknown, or held back by the breaker, the canary or Stop.
 * Servers skipped because they were not eligible, or no longer needed the action, are not retried. */
export function unfinishedHosts(run: Run): string[] {
  return run.steps.filter((s) => s.state === 'failed' || s.state === 'unknown' || (s.state === 'skipped' && s.text.startsWith('Not started'))).map((s) => s.host);
}

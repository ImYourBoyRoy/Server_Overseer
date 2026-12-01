// The scheduler behind every bulk action: a bounded pool of workers that take servers one at a time, a circuit
// breaker that stops starting new servers after too many failures, and a stop that never touches a server already
// being worked on. Plain TypeScript with injected dependencies, so it is tested without a window or a host.

import type { BulkKind } from './derive.ts';

export type StepState = 'queued' | 'starting' | 'running' | 'waiting' | 'ok' | 'failed' | 'skipped' | 'unknown';
export type RunState = 'running' | 'done' | 'stopped' | 'breaker';

export interface Step {
  host: string;
  name: string;
  state: StepState;
  text: string;
  jobId?: string;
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
}

/** What the work for one server needs to know, read when the run was planned. */
export interface Meta {
  /** The daemon is not installed yet (a first install, not an update). */
  fresh?: boolean;
  /** The 3.x engine is already there, so the fleet policy may be installed with the daemon. */
  installPolicy?: boolean;
  /** The name the daemon reports for its own machine; a shutdown must repeat it. */
  daemonHost?: string;
  /** `uptime_since` before a restart, to tell the machine really restarted. */
  uptimeBefore?: string;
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
}

export interface Deps {
  nowMs(): number;
  /** Do the work for one server. Resolve with `ok` or `skipped`; throw (or reject) to fail. */
  work(item: Item, ctl: Control): Promise<'ok' | 'skipped'>;
  /** Called at the start, after every step and at the end. Errors are swallowed. */
  save?(run: Run): void;
}

export const DEFAULTS: Record<BulkKind, { maxParallel: number; stopAfter: number }> = {
  daemon: { maxParallel: 2, stopAfter: 2 },
  updates: { maxParallel: 4, stopAfter: 3 },
  reboot: { maxParallel: 1, stopAfter: 1 },
  shutdown: { maxParallel: 1, stopAfter: 1 },
};

export const BACK_MINUTES = 15;

export function clampSettings(s: Partial<RunSettings>, kind: BulkKind): RunSettings {
  const d = DEFAULTS[kind];
  const n = (v: unknown, lo: number, hi: number, fallback: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, Math.round(v))) : fallback);
  return { maxParallel: n(s.maxParallel, 1, 8, d.maxParallel), stopAfter: n(s.stopAfter, 0, 50, d.stopAfter), backMinutes: n(s.backMinutes, 1, 120, BACK_MINUTES) };
}

export const messageOf = (e: unknown): string => (e instanceof Error ? e.message : typeof e === 'string' ? e : (e as { message?: string })?.message ?? String(e));

export function newRun(kind: BulkKind, title: string, items: Item[], settings: RunSettings, nowMs: number, id: string): Run {
  return {
    id,
    kind,
    title,
    started: Math.round(nowMs / 1000),
    ended: null,
    state: 'running',
    settings,
    note: '',
    steps: items.map((i) => ({ host: i.host, name: i.name, state: i.ok ? 'queued' : 'skipped', text: i.ok ? 'Waiting for a free slot.' : i.reason })),
  };
}

export interface Handle {
  run: Run;
  /** Finish what is under way, start nothing new. */
  stop(): void;
  done: Promise<void>;
}

/** Run `items` with at most `run.settings.maxParallel` at a time. `run` is mutated as it goes (pass a reactive object). */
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
  const queue = items.map((item, i) => ({ item, i })).filter((x) => x.item.ok);
  const workers = Math.max(1, Math.min(run.settings.maxParallel, queue.length || 1));
  const holdText = () => (tripped ? `Not started: the run stopped after ${failures} failure${failures === 1 ? '' : 's'}.` : 'Not started: the run was stopped.');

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
      };
      try {
        const out = await deps.work(next.item, ctl);
        if (out === 'skipped') {
          step.state = 'skipped';
        } else {
          step.state = 'ok';
        }
      } catch (e) {
        step.state = 'failed';
        step.text = messageOf(e);
        failures += 1;
        if (run.settings.stopAfter > 0 && failures >= run.settings.stopAfter && !tripped) {
          tripped = true;
          run.note = `Stopped starting new servers after ${failures} failure${failures === 1 ? '' : 's'}. Servers already under way were left to finish.`;
        }
      }
      step.endedAt = deps.nowMs();
      save();
    }
  }

  save();
  const done = Promise.all(Array.from({ length: workers }, () => worker())).then(() => {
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

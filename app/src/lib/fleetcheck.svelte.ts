// The one-click fleet check: runs the connection check for each server, then the grid, one step at a time (the
// backend allows one network test at a time anyway, and spacing keeps each server's SSH rate limit happy). The
// answer is not kept here: every step saves its result through the backend, and the summary is read back from that
// history (`summarizeFleet`), so it is still there after a restart. Stop ends the run after the step that is running.

import { nettestApp, nettestHistory, nettestMatrix } from './api.ts';
import { messageOf } from './bulkrun.ts';
import { viewFor } from './daemon.svelte.ts';
import { type FleetPlan, listenedTcpPorts } from './nettest.ts';
import type { HostStatus, NetRecord } from './types.ts';

export type StepState = 'waiting' | 'running' | 'done' | 'failed' | 'skipped';

export interface FleetStep {
  key: string;
  label: string;
  what: string;
  state: StepState;
  note: string;
}

class FleetCheck {
  running = $state(false);
  stopping = $state(false);
  steps = $state<FleetStep[]>([]);
  /** The kept results; the summary and the old pages read these. */
  records = $state<NetRecord[]>([]);
  /** Bumped when a step has been saved, so other views reload. */
  version = $state(0);
  finishedAt = $state(0);

  async reload(): Promise<void> {
    try {
      this.records = await nettestHistory();
    } catch {
      // the summary simply keeps what it has
    }
  }

  stop(): void {
    if (this.running) this.stopping = true;
  }

  private set(key: string, patch: Partial<FleetStep>): void {
    const s = this.steps.find((x) => x.key === key);
    if (s) Object.assign(s, patch);
  }

  /** Run the plan. Safe to call twice: a second call while one is running does nothing. */
  async run(plan: FleetPlan, statuses: Record<string, HostStatus | undefined>, names: Record<string, string>): Promise<void> {
    if (this.running) return;
    this.running = true;
    this.stopping = false;
    const gridOn = plan.grid.length >= 2;
    this.steps = [
      ...plan.servers.map((s): FleetStep => ({ key: `app:${s.id}`, label: s.name, what: s.speed ? 'connection and speed' : 'connection', state: 'waiting', note: s.note })),
      { key: 'grid', label: 'Server to server', what: 'connection grid', state: gridOn ? 'waiting' : 'skipped', note: plan.gridNote },
    ];
    try {
      for (const s of plan.servers) {
        if (this.stopping) break;
        const key = `app:${s.id}`;
        this.set(key, { state: 'running' });
        try {
          await nettestApp(s.id, listenedTcpPorts(statuses[s.id]?.ports ?? []), s.speed);
          this.set(key, { state: 'done' });
          this.version += 1;
        } catch (e) {
          this.set(key, { state: 'failed', note: messageOf(e) });
        }
      }
      if (gridOn && !this.stopping) {
        this.set('grid', { state: 'running' });
        try {
          const report = await nettestMatrix(plan.grid.map((id) => ({ id, ports: listenedTcpPorts(statuses[id]?.ports ?? []) })));
          const bad = report.rows.filter((r) => r.error).map((r) => `${names[r.source] ?? r.source}: ${r.error}`);
          this.set('grid', { state: 'done', note: [plan.gridNote, bad.length ? `Could not test from ${bad.join('; ')}` : ''].filter(Boolean).join(' ') });
          this.version += 1;
        } catch (e) {
          this.set('grid', { state: 'failed', note: messageOf(e) });
        }
      }
      for (const s of this.steps) {
        if (s.state !== 'waiting') continue;
        s.state = 'skipped';
        s.note = s.note || 'stopped before it ran';
      }
    } finally {
      this.running = false;
      this.stopping = false;
      this.finishedAt = Date.now();
      await this.reload();
    }
  }
}

export const fleetCheck = new FleetCheck();

/** Why a server must not be loaded right now ("" when it can be): a job running on it, or its jobs on hold. */
export function blockedReason(id: string): string {
  const v = viewFor(id);
  if (v.status?.running) return 'a job is running on it';
  if (v.status?.held) return 'its jobs are on hold';
  return '';
}

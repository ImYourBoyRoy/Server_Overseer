// Per-host state for the Overseer daemon: availability, status, plan, verdict, jobs and the live log.
// One poller per host while its panel is open. Every action goes through `run`, which turns a refusal
// into a plain sentence and never throws into the UI.

import { daemonCall, isCallFailure, protectionFor } from './api.ts';
import type { BusyItemDto, CallFailure, JobRecord, Operation, PlanDoc, Policy, Protection, Reply, RestartDoc, StatusInfo, UnitInfo } from './types.ts';

export type Availability = 'checking' | 'ready' | 'not_installed' | 'not_in_group' | 'daemon_stopped' | 'unreachable' | 'error';

export function explain(f: CallFailure): string {
  if (f.kind !== 'remote') return f.message;
  switch (f.code) {
    case 'busy':
      return 'A job is already running on this host. Wait for it, or stop it.';
    case 'held':
      return 'The queue is held, so no new jobs start. Press Resume first.';
    case 'stale':
      return 'The restart verdict changed since you looked. It has been refreshed; review it and try again.';
    case 'unavailable':
      if (/Unknown option: --(plan|restart-report)/i.test(f.message)) return "The update tool on this host is an older version (2.x) that does not have the plan and restart checks the daemon relies on. Updates and restarts from this app need update-clean 3.x on the host; nothing was changed.";
      if (/audit log/i.test(f.message)) return `${f.message}. Nothing was changed. Reinstall the daemon from this app: newer versions keep the audit log in the daemon's own state directory.`;
      return f.message;
    default:
      return f.message;
  }
}

function toFailure(e: unknown): CallFailure {
  if (isCallFailure(e)) return e;
  return { kind: 'protocol', message: String(e) };
}

export class HostDaemon {
  availability = $state<Availability>('checking');
  problem = $state<string | null>(null);
  status = $state<StatusInfo | null>(null);
  plan = $state<PlanDoc | null>(null);
  verdict = $state<{ id: string; doc: RestartDoc } | null>(null);
  jobs = $state<JobRecord[]>([]);
  selectedJob = $state<string | null>(null);
  log = $state<string[]>([]);
  notice = $state<{ kind: 'error' | 'info'; text: string } | null>(null);
  working = $state(false);
  protection = $state<Record<string, Protection>>({});
  loadingPlan = $state(false);
  /** The host's policy as the daemon holds it, or null before it was read (or on a daemon too old to have one). */
  policy = $state<{ revision: number; policy: Policy; hooks: string[]; problems: string[] } | null>(null);
  /** False once the daemon answered that it does not know policies: it needs updating. */
  policySupported = $state(true);
  /** What the daemon says is running right now under the host's busy rules. */
  busyNow = $state<{ items: BusyItemDto[]; blocking: boolean; on_busy: 'warn' | 'block' } | null>(null);

  private logNext = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private polling = false;
  /** How many panels want this host polled; polling stops when the last one lets go. */
  private holders = 0;

  constructor(readonly hostId: string) {}

  private async send(op: Operation): Promise<Reply> {
    return daemonCall(this.hostId, op);
  }

  private fail(f: CallFailure) {
    const map: Partial<Record<CallFailure['kind'], Availability>> = {
      not_installed: 'not_installed',
      not_in_group: 'not_in_group',
      daemon_stopped: 'daemon_stopped',
      unreachable: 'unreachable',
    };
    const a = map[f.kind];
    if (a) {
      this.availability = a;
      this.problem = f.message;
    }
  }

  /** Which units may not be controlled. The table is the executor's own, so no button offers a refusal. */
  async loadProtection(units: string[]): Promise<void> {
    try {
      this.protection = await protectionFor(units);
    } catch {
      this.protection = {};
    }
  }

  /** Cheap: status and the job list. */
  async refreshLight(): Promise<void> {
    try {
      const s = await this.send({ op: 'status' });
      if (s.kind === 'status') this.status = s.status;
      const j = await this.send({ op: 'list_jobs', limit: 30 });
      if (j.kind === 'jobs') this.jobs = j.jobs;
      this.availability = 'ready';
      this.problem = null;
    } catch (e) {
      this.fail(toFailure(e));
      if (this.availability === 'checking') this.availability = 'error';
    }
  }

  /** Slower: the plan and the restart verdict (the daemon runs the engine for both). */
  async refreshHeavy(): Promise<void> {
    if (this.availability !== 'ready' || this.loadingPlan) return;
    this.loadingPlan = true;
    try {
      const [p, v] = await Promise.all([this.send({ op: 'plan' }), this.send({ op: 'verdict' })]);
      if (p.kind === 'plan') this.plan = p.doc;
      if (v.kind === 'verdict') this.verdict = { id: v.verdict_id, doc: v.doc };
      void this.loadPolicy();
    } catch (e) {
      const f = toFailure(e);
      this.fail(f);
      this.notice = { kind: 'error', text: explain(f) };
    } finally {
      this.loadingPlan = false;
    }
  }

  async refreshAll(): Promise<void> {
    await this.refreshLight();
    if (this.availability === 'ready') await this.refreshHeavy();
  }

  /** Run an operation that changes something. Returns true if the daemon accepted it. */
  async run(op: Operation, okText: string): Promise<boolean> {
    this.working = true;
    this.notice = null;
    try {
      const r = await this.send(op);
      if (r.kind === 'accepted') {
        this.notice = { kind: 'info', text: okText };
        await this.refreshLight();
        await this.selectJob(r.job_id);
      } else {
        this.notice = { kind: 'info', text: okText };
        await this.refreshLight();
      }
      return true;
    } catch (e) {
      const f = toFailure(e);
      this.fail(f);
      this.notice = { kind: 'error', text: explain(f) };
      if (f.kind === 'remote' && f.code === 'stale') await this.refreshHeavy();
      return false;
    } finally {
      this.working = false;
    }
  }

  /** Read the policy and what is busy. A daemon that predates them answers `invalid`; that is remembered, not shown as an error. */
  async loadPolicy(): Promise<void> {
    try {
      const [p, b] = await Promise.all([this.send({ op: 'get_policy' }), this.send({ op: 'busy' })]);
      if (p.kind === 'policy') this.policy = { revision: p.revision, policy: p.policy, hooks: p.hooks, problems: p.problems };
      if (b.kind === 'busy') this.busyNow = { items: b.items, blocking: b.blocking, on_busy: b.on_busy };
      this.policySupported = true;
    } catch (e) {
      const f = toFailure(e);
      if (f.kind === 'remote' && f.code === 'invalid') this.policySupported = false;
    }
  }

  /** Just the busy report, for the moment before a reboot or restart is confirmed. */
  async loadBusy(): Promise<void> {
    try {
      const b = await this.send({ op: 'busy' });
      if (b.kind === 'busy') this.busyNow = { items: b.items, blocking: b.blocking, on_busy: b.on_busy };
    } catch {
      /* keep the last report */
    }
  }

  /** Save the whole policy. `stale` means someone else changed it first. Never throws. */
  async savePolicy(next: Policy): Promise<{ ok: boolean; error: string; stale: boolean }> {
    if (!this.policy) return { ok: false, error: 'The policy has not been read yet.', stale: false };
    try {
      const r = await this.send({ op: 'set_policy', expect_revision: this.policy.revision, policy: next });
      if (r.kind === 'policy') {
        this.policy = { revision: r.revision, policy: r.policy, hooks: r.hooks, problems: r.problems };
        await this.loadBusy();
        return { ok: true, error: '', stale: false };
      }
      return { ok: false, error: 'The daemon sent a reply this window does not understand.', stale: false };
    } catch (e) {
      const f = toFailure(e);
      this.fail(f);
      return { ok: false, error: explain(f), stale: f.kind === 'remote' && f.code === 'stale' };
    }
  }

  /** A read or an edit that answers with a unit. It never throws: on failure the person gets a sentence. */
  async unitCall(op: Operation): Promise<{ info: UnitInfo | null; error: string }> {
    try {
      const r = await this.send(op);
      if (r.kind === 'unit') return { info: r.unit, error: '' };
      return { info: null, error: 'The daemon sent a reply this window does not understand. Update the app or reinstall the daemon.' };
    } catch (e) {
      const f = toFailure(e);
      this.fail(f);
      return { info: null, error: explain(f) };
    }
  }

  async selectJob(id: string): Promise<void> {
    this.selectedJob = id;
    this.log = [];
    this.logNext = 0;
    await this.pullLog();
  }

  private async pullLog(): Promise<void> {
    const id = this.selectedJob;
    if (!id) return;
    try {
      const r = await this.send({ op: 'job_log', job_id: id, from: this.logNext });
      if (r.kind === 'job_log' && this.selectedJob === id) {
        if (r.chunk.lines.length) this.log = [...this.log, ...r.chunk.lines];
        this.logNext = r.chunk.next;
      }
    } catch (e) {
      this.fail(toFailure(e));
    }
  }

  /** Start polling while a panel is open. Fast while a job runs, slow otherwise. */
  start(): void {
    this.holders += 1;
    if (this.polling) return;
    this.polling = true;
    const tick = async () => {
      if (!this.polling) return;
      await this.refreshLight();
      await this.pullLog();
      const running = !!this.status?.running;
      const finishedNow = this.selectedJob !== null && this.jobs.find((j) => j.id === this.selectedJob)?.state !== 'running';
      if (!running && finishedNow) await this.pullLog();
      this.timer = setTimeout(tick, running ? 1500 : 8000);
    };
    void (async () => {
      await this.refreshAll();
      await tick();
    })();
  }

  stop(): void {
    this.holders = Math.max(0, this.holders - 1);
    if (this.holders > 0) return;
    this.polling = false;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }
}

const views = new Map<string, HostDaemon>();

export function viewFor(hostId: string): HostDaemon {
  let v = views.get(hostId);
  if (!v) {
    v = new HostDaemon(hostId);
    views.set(hostId, v);
  }
  return v;
}

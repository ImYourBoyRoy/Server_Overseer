// Per-host state for the Overseer daemon: availability, status, plan, verdict, jobs and the live log.
// One poller per host while its panel is open. Every action goes through `run`, which turns a refusal
// into a plain sentence and never throws into the UI.

import { daemonCall, isCallFailure, protectionFor } from './api.ts';
import { cleanRunOptions, isDefaultRunOptions } from './derive.ts';
import { explain } from './explain.ts';
import { appendCapped, drainJobLog } from './joblog.ts';
import { readPackageStates } from './settingscopy.ts';
import type { StatesRead } from './settingscopy.ts';
import type { AccountSpec, BusyItemDto, CallFailure, JobRecord, Operation, PlanDoc, Policy, Protection, Reply, RestartDoc, RunOptions, SettingsInfo, StatusInfo, UnitInfo, UpdateSettings } from './types.ts';

export type Availability = 'checking' | 'ready' | 'not_installed' | 'not_in_group' | 'daemon_stopped' | 'unreachable' | 'error';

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
  /** How many of the oldest lines were dropped from `log` because a job printed more than `LOG_CAP` lines. */
  logDropped = $state(0);
  notice = $state<{ kind: 'error' | 'info'; text: string } | null>(null);
  working = $state(false);
  protection = $state<Record<string, Protection>>({});
  loadingPlan = $state(false);
  /** This device's saved update settings (read from the host's policy file), or null before they were read or on a daemon too old to have them. */
  settings = $state<SettingsInfo | null>(null);
  /** Why the settings could not be read (a policy file with a typo, for example); empty when they could. */
  settingsProblem = $state('');
  /** False once the daemon answered that it does not know update settings: it needs updating. */
  settingsSupported = $state(true);
  /** How the next update run will differ from the default. The plan preview is read with the same options. */
  runOptions = $state<RunOptions>({});
  /** The host's policy as the daemon holds it, or null before it was read (or on a daemon too old to have one). */
  policy = $state<{ revision: number; policy: Policy; hooks: string[]; problems: string[] } | null>(null);
  /** False once the daemon answered that it does not know policies: it needs updating. */
  policySupported = $state(true);
  /** What the daemon says is running right now under the host's busy rules. */
  busyNow = $state<{ items: BusyItemDto[]; blocking: boolean; on_busy: 'warn' | 'block' } | null>(null);

  private logNext = 0;
  /** Bumped whenever the log is reset, so a read that was already in flight cannot add its lines to the new one. */
  private logGen = 0;
  private pullChain: Promise<void> = Promise.resolve();
  /** Bumped whenever the settings change under a read that may still be in flight, so an older answer never replaces a newer one. */
  private settingsSeq = 0;
  /** One per polling session: a loop from an earlier session stops by itself instead of running beside the new one. */
  private pollGen = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private polling = false;
  /** The options changed while the plan was being read: read it again when that finishes. */
  private rereadPlan = false;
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

  /** The plan request, carrying the run options only when they differ from the default. */
  planOp(): Operation {
    return isDefaultRunOptions(this.runOptions) ? { op: 'plan' } : { op: 'plan', options: cleanRunOptions(this.runOptions) };
  }

  /** The request for the whole update with the chosen options. */
  applyAllOp(): Operation {
    return isDefaultRunOptions(this.runOptions) ? { op: 'apply', scope: { kind: 'all' } } : { op: 'apply', scope: { kind: 'all' }, options: cleanRunOptions(this.runOptions) };
  }

  /** Change the options and read the plan again, so the list shows what this run would do. */
  async setRunOptions(o: RunOptions): Promise<void> {
    this.runOptions = cleanRunOptions(o);
    if (this.loadingPlan) {
      this.rereadPlan = true;
      return;
    }
    await this.refreshHeavy();
  }

  /** Slower: the plan and the restart verdict (the daemon runs the engine for both). */
  async refreshHeavy(): Promise<void> {
    if (this.availability !== 'ready' || this.loadingPlan) return;
    this.loadingPlan = true;
    try {
      const [p, v] = await Promise.all([this.send(this.planOp()), this.send({ op: 'verdict' })]);
      if (p.kind === 'plan') this.plan = p.doc;
      if (v.kind === 'verdict') this.verdict = { id: v.verdict_id, doc: v.doc };
      void this.loadPolicy();
      void this.loadSettings();
    } catch (e) {
      const f = toFailure(e);
      this.fail(f);
      this.notice = { kind: 'error', text: explain(f) };
    } finally {
      this.loadingPlan = false;
    }
    if (this.rereadPlan) {
      this.rereadPlan = false;
      await this.refreshHeavy();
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

  /** Read the device's update settings. A daemon that predates them answers `invalid`; that is remembered, not shown as an error. */
  async loadSettings(): Promise<void> {
    const seq = ++this.settingsSeq;
    try {
      const r = await this.send({ op: 'get_update_settings' });
      if (seq !== this.settingsSeq) return;
      if (r.kind === 'update_settings') {
        this.settings = r.info;
        this.settingsProblem = '';
      }
      this.settingsSupported = true;
    } catch (e) {
      if (seq !== this.settingsSeq) return;
      const f = toFailure(e);
      if (f.kind === 'remote' && f.code === 'invalid') this.settingsSupported = false;
      else this.settingsProblem = explain(f);
    }
  }

  /** A write the host confirmed (a save here, or a bulk run): show what it holds now, and ignore any older read still on its way. */
  acceptSettings(info: SettingsInfo): void {
    this.settingsSeq += 1;
    this.settings = info;
    this.settingsProblem = '';
    this.settingsSupported = true;
  }

  /** Save the settings on the host. New locks are held at once. `stale` means the file changed since it was read. Never throws. */
  async saveSettings(next: UpdateSettings): Promise<{ ok: boolean; error: string; stale: boolean }> {
    if (!this.settings) return { ok: false, error: 'The settings have not been read yet.', stale: false };
    try {
      const r = await this.send({ op: 'set_update_settings', expect_revision: this.settings.revision, settings: next });
      if (r.kind === 'update_settings') {
        this.acceptSettings(r.info);
        void this.refreshHeavy();
        return { ok: true, error: '', stale: false };
      }
      return { ok: false, error: 'The daemon sent a reply this window does not understand.', stale: false };
    } catch (e) {
      const f = toFailure(e);
      this.fail(f);
      const stale = f.kind === 'remote' && f.code === 'stale';
      if (stale) await this.loadSettings();
      return { ok: false, error: stale ? 'The policy file changed on the host after you read it. It has been read again and your unsaved changes were discarded. Make them again if you still want them.' : explain(f), stale };
    }
  }

  /** Which of these packages are installed here, and at what version (a read; nothing changes). An old daemon, or any failure,
   * answers `states: null` with a reason: the caller says "not checked" and never drops anything silently. Never throws. */
  getPackageStates(names: string[]): Promise<StatesRead> {
    return readPackageStates((h, op) => daemonCall(h, op), this.hostId, names);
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
      return { ok: false, error: explain(f, 'policy'), stale: f.kind === 'remote' && f.code === 'stale' };
    }
  }

  /** Replace who may call the daemon. Takes effect at once; never throws. */
  async saveAccess(users: string[], groups: string[]): Promise<{ ok: boolean; error: string }> {
    try {
      const r = await this.send({ op: 'set_access', users, groups });
      if (r.kind === 'account') {
        if (this.status) this.status = { ...this.status, account: r.account };
        return { ok: true, error: '' };
      }
      return { ok: false, error: 'The daemon sent a reply this window does not understand.' };
    } catch (e) {
      const f = toFailure(e);
      return { ok: false, error: explain(f, 'other') };
    }
  }

  /** Ask the daemon to run as another account. It restarts a few seconds later, so the connection drops: the polling picks
   * it up again. Never throws. */
  async switchAccount(account: AccountSpec): Promise<{ ok: boolean; error: string; user: string; seconds: number }> {
    try {
      const r = await this.send({ op: 'set_account', account });
      if (r.kind === 'switching') return { ok: true, error: '', user: r.user, seconds: r.restart_in_secs };
      return { ok: false, error: 'The daemon sent a reply this window does not understand.', user: '', seconds: 0 };
    } catch (e) {
      return { ok: false, error: explain(toFailure(e)), user: '', seconds: 0 };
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
    this.logDropped = 0;
    this.logNext = 0;
    this.logGen += 1;
    await this.pullLog();
  }

  /** Reads are queued one after another, so two callers (a click and a poll) never fetch the same lines twice. */
  private pullLog(): Promise<void> {
    const run = this.pullChain.then(() => this.drainLog());
    this.pullChain = run;
    return run;
  }

  /** Never throws. A reply for a job or a reset that is no longer current is dropped. */
  private async drainLog(): Promise<void> {
    const id = this.selectedJob;
    if (!id) return;
    const gen = this.logGen;
    const current = () => this.selectedJob === id && this.logGen === gen;
    try {
      await drainJobLog(
        async (from) => {
          const r = await this.send({ op: 'job_log', job_id: id, from });
          return r.kind === 'job_log' ? r.chunk : null;
        },
        this.logNext,
        current,
        (lines, next) => {
          this.logDropped += appendCapped(this.log, lines);
          this.logNext = next;
        },
      );
    } catch (e) {
      if (current()) this.fail(toFailure(e));
    }
  }

  /** Start polling while a panel is open. Fast while a job runs, slow otherwise. */
  start(): void {
    this.holders += 1;
    if (this.polling) return;
    this.polling = true;
    const gen = ++this.pollGen;
    const live = () => this.polling && gen === this.pollGen;
    const tick = async () => {
      if (!live()) return;
      await this.refreshLight();
      await this.pullLog();
      if (!live()) return;
      const running = !!this.status?.running;
      const finishedNow = this.selectedJob !== null && this.jobs.find((j) => j.id === this.selectedJob)?.state !== 'running';
      if (!running && finishedNow) await this.pullLog();
      if (!live()) return;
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
    this.pollGen += 1;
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

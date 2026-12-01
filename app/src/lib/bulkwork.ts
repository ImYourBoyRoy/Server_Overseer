// What a bulk run does to one server, for each kind of run. The window's calls are injected (`Env`), so the same code
// is tested against scripted fakes. Nothing here forces anything: a job is followed, never killed, and a restarted
// server is waited for, never assumed.

import type { Control, Item, RunSettings } from './bulkrun.ts';
import { messageOf } from './bulkrun.ts';
import type { BulkKind } from './derive.ts';
import type { HostStatus, JobRecord, Operation, Reply } from './types.ts';

export interface Env {
  nowMs(): number;
  sleep(ms: number): Promise<void>;
  /** How often to look at a job or a restarting server. */
  pollMs: number;
  installDaemon(host: string, opts: { install_engine: boolean; install_policy: boolean }): Promise<void>;
  call(host: string, op: Operation): Promise<Reply>;
  /** Ask the daemon for its status and job list (cheap). */
  refreshLight(host: string): Promise<void>;
  /** Ask for the plan and the restart verdict (slower). */
  refreshHeavy(host: string): Promise<void>;
  job(host: string, id: string): JobRecord | undefined;
  /** The daemon answers right now. */
  reachable(host: string): boolean;
  /** The daemon says a job is running. */
  busy(host: string): boolean;
  daemonVersion(host: string): string | undefined;
  verdict(host: string): { id: string; action: string; blockers: number } | null;
  /** The read-only status check. Also refreshes what the window shows. */
  probe(host: string): Promise<HostStatus>;
}

const minutes = (n: number) => n * 60_000;
const clock = (ms: number) => {
  const s = Math.max(0, Math.round(ms / 1000));
  return s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${String(s % 60).padStart(2, '0')} s`;
};

/** Follow a job until it ends. With `untilGone`, also stop when the daemon stops answering (a restart does that). */
async function follow(env: Env, host: string, jobId: string, ctl: Control, limitMs: number, untilGone: boolean): Promise<JobRecord | 'gone'> {
  const began = env.nowMs();
  for (;;) {
    try {
      await env.refreshLight(host);
    } catch {
      /* the view keeps its last answer; reachability below decides */
    }
    if (untilGone && !env.reachable(host)) return 'gone';
    const j = env.job(host, jobId);
    if (j && j.state !== 'running') return j;
    ctl.set('running', `${j ? `Running: ${j.summary}` : 'Started.'} (${clock(env.nowMs() - began)})`);
    if (env.nowMs() - began > limitMs) throw new Error(`The job was still running after ${clock(limitMs)}. It was left running; open the server's Activity tab.`);
    await env.sleep(env.pollMs);
  }
}

const failedJob = (j: JobRecord) => new Error(`The job ${j.state}${j.note ? `: ${j.note}` : ''}. Open the server's Activity tab for the log.`);

export function makeWork(kind: BulkKind, env: Env, settings: RunSettings): (item: Item, ctl: Control) => Promise<'ok' | 'skipped'> {
  switch (kind) {
    case 'daemon':
      return async (item, ctl) => {
        ctl.set('running', 'Starting…');
        const fresh = !!item.meta?.fresh;
        // Never the update engine (the 3.x rollout is the owner's call); the fleet policy only where 3.x is already there.
        await env.installDaemon(item.host, { install_engine: false, install_policy: fresh && !!item.meta?.installPolicy });
        await env.refreshLight(item.host);
        ctl.set('ok', `Daemon v${env.daemonVersion(item.host) ?? '?'} ${fresh ? 'installed and' : 'is'} running.`);
        return 'ok';
      };

    case 'updates':
      return async (item, ctl) => {
        ctl.set('running', 'Asking the daemon…');
        const reply = await env.call(item.host, { op: 'apply', scope: { kind: 'all' } });
        if (reply.kind === 'accepted') {
          ctl.step.jobId = reply.job_id;
          const j = await follow(env, item.host, reply.job_id, ctl, minutes(120), false);
          if (j === 'gone' || j.state !== 'ok') throw j === 'gone' ? new Error('The daemon stopped answering during the update.') : failedJob(j);
        }
        const st = await env.probe(item.host);
        const left = st.ok ? st.updates.length : null;
        ctl.set('ok', left === 0 ? 'All updates installed.' : left ? `Installed. ${left} still waiting (held back, or new since).` : 'Finished.');
        return 'ok';
      };

    case 'shutdown':
      return async (item, ctl) => {
        ctl.set('running', 'Asking the daemon…');
        const reply = await env.call(item.host, { op: 'shutdown', host: item.meta?.daemonHost ?? '' });
        if (reply.kind === 'accepted') {
          ctl.step.jobId = reply.job_id;
          const j = await follow(env, item.host, reply.job_id, ctl, minutes(30), true);
          if (j !== 'gone' && j.state === 'failed') throw failedJob(j);
        }
        // The job ends when the machine goes down, so wait until it really stops answering.
        const began = env.nowMs();
        for (;;) {
          const st = await env.probe(item.host);
          if (!st.ok) {
            ctl.set('ok', 'Powered off. Turn it back on at the machine or its remote console; this app cannot.');
            return 'ok';
          }
          ctl.set('waiting', `Waiting for it to power off (${clock(env.nowMs() - began)})…`);
          if (env.nowMs() - began > minutes(5)) throw new Error('It was still answering 5 minutes after the shutdown job. Check the server.');
          await env.sleep(env.pollMs);
        }
      };

    case 'reboot':
      return async (item, ctl) => {
        ctl.set('running', 'Reading the current restart verdict…');
        await env.refreshHeavy(item.host);
        const v = env.verdict(item.host);
        if (!v || v.action !== 'reboot') {
          ctl.set('skipped', 'A reboot is no longer recommended.');
          return 'skipped';
        }
        if (v.blockers > 0) {
          ctl.set('skipped', `A reboot is not safe: ${v.blockers} blocker(s).`);
          return 'skipped';
        }
        const reply = await env.call(item.host, { op: 'reboot', verdict_id: v.id });
        let before = item.meta?.uptimeBefore ?? '';
        if (reply.kind === 'accepted') {
          ctl.step.jobId = reply.job_id;
          const j = await follow(env, item.host, reply.job_id, ctl, minutes(60), true);
          if (j !== 'gone' && j.state === 'failed') throw failedJob(j);
        }
        // Wait for the machine to answer again with a new boot time: the daemon coming back is not enough, it may
        // simply not have gone down yet.
        const began = env.nowMs();
        const limit = minutes(settings.backMinutes);
        for (;;) {
          const st = await env.probe(item.host);
          if (st.ok && st.facts) {
            if (!before) before = st.facts.uptime_since;
            else if (st.facts.uptime_since && st.facts.uptime_since !== before) break;
          }
          ctl.set('waiting', `Waiting for it to come back (${clock(env.nowMs() - began)} of ${settings.backMinutes} min)…`);
          if (env.nowMs() - began > limit) throw new Error(`It did not come back within ${settings.backMinutes} minutes. Check the server; nothing was forced.`);
          await env.sleep(env.pollMs);
        }
        // Back. Its after-restart tasks run as a job; wait for them too before calling it done.
        const back = clock(env.nowMs() - began);
        const tasksBegan = env.nowMs();
        for (;;) {
          try {
            await env.refreshLight(item.host);
          } catch {
            /* the daemon may still be starting */
          }
          if (env.reachable(item.host) && !env.busy(item.host)) break;
          ctl.set('waiting', env.reachable(item.host) ? `Back after ${back}. Its after-restart tasks are running…` : `Back after ${back}. Waiting for its daemon…`);
          if (env.nowMs() - tasksBegan > minutes(15)) throw new Error(`It is back, but its daemon or after-restart tasks were not finished after 15 minutes. Check its Activity tab.`);
          await env.sleep(env.pollMs);
        }
        ctl.set('ok', `Restarted and back after ${back}.`);
        return 'ok';
      };
  }
}

export { messageOf };

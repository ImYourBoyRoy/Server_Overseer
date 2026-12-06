// What a bulk run does to one server, for each kind of run. The window's calls are injected (`Env`), so the same code
// is tested against scripted fakes. Nothing here forces anything: a job is followed, never killed, and a restarted
// server is waited for, never assumed.

import type { Control, Item, RunSettings } from './bulkrun.ts';
import { messageOf } from './bulkrun.ts';
import type { BulkKind } from './derive.ts';
import { readFailure, sameIgnoringStamps } from './settingscopy.ts';
import type { AccountChoice, HostStatus, InstallOptions, JobRecord, Operation, Reply, SettingsInfo } from './types.ts';

export interface Env {
  nowMs(): number;
  sleep(ms: number): Promise<void>;
  /** How often to look at a job or a restarting server. */
  pollMs: number;
  installDaemon(host: string, opts: InstallOptions): Promise<void>;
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
  /** A settings write was confirmed by the host: let the window show what it holds now. */
  settingsApplied?(host: string, info: SettingsInfo): void;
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

const SERVER_BUSY = 'Not started: a job is running on this server.';
const CHANGED = 'Changed since you looked at it (someone edited the policy file). Nothing was written; preview again.';

/** One server, one settings write (docs/SETTINGS_COPY.md 3.3 and 3.4). Read first; write only what the preview showed, with the
 * revision it saw; verify the host's own reply. A lost reply is settled by READING again, never by sending the write twice. */
async function settingsWork(env: Env, item: Item, ctl: Control): Promise<'ok' | 'skipped'> {
  const m = item.meta?.settings;
  if (!m) throw new Error('There was nothing to write for this server, so nothing was changed.');
  const host = item.host;
  const undo = ctl.step.undo;
  const read = async (): Promise<SettingsInfo> => {
    const r = await env.call(host, { op: 'get_update_settings' });
    if (r.kind !== 'update_settings') throw new Error('The daemon sent a reply this window does not understand.');
    return r.info;
  };

  ctl.set('running', 'Reading its current settings…');
  let cur: SettingsInfo;
  try {
    cur = await read();
  } catch (e) {
    const f = readFailure(e);
    if (f.cls === 'busy' || f.cls === 'unreachable') {
      ctl.set('skipped', f.cls === 'busy' ? SERVER_BUSY : `Not started: ${f.text}`);
      return 'skipped';
    }
    throw new Error(f.text);
  }
  if (!cur.writable) throw new Error(`Read-only: ${cur.note || 'the daemon cannot change the policy file on this server.'}`);
  if (m.holds && !sameIgnoringStamps(cur.managed, m.holds)) {
    ctl.set('skipped', 'Moved on: its settings were changed after the copy, so they were left as they are.');
    return 'skipped';
  }
  if (sameIgnoringStamps(cur.managed, m.result)) {
    ctl.set('ok', 'Already as intended; nothing was written.');
    return 'ok';
  }
  let revision = m.expectRevision;
  if (cur.revision !== m.expectRevision) {
    // An undo accepts a change elsewhere in the file only when the person ticked it and the settings are still as copied.
    if (m.fileMayChange && m.holds) revision = cur.revision;
    else throw new Error(CHANGED);
  }

  ctl.set('running', 'Writing the settings…');
  let reply: Reply;
  try {
    reply = await env.call(host, { op: 'set_update_settings', expect_revision: revision, settings: m.result });
  } catch (e) {
    const f = readFailure(e);
    const remote = typeof e === 'object' && e !== null && (e as { kind?: string }).kind === 'remote';
    if (remote && f.cls === 'busy') {
      ctl.set('skipped', SERVER_BUSY);
      return 'skipped';
    }
    if (remote && (e as { code?: string }).code === 'stale') throw new Error(CHANGED);
    if (remote || ['not_installed', 'not_in_group'].includes((e as { kind?: string })?.kind ?? '')) throw new Error(messageOf(e));
    // The host may have applied it before the reply was lost. Settle it by reading; the write is never resent.
    ctl.set('running', 'The reply was lost. Reading it again to see whether the change was applied…');
    let again: SettingsInfo;
    try {
      again = await read();
    } catch {
      throw new Error(`Unknown result: the reply was lost and the server could not be read again (${messageOf(e)}). Check it; a retry reads first.`);
    }
    if (sameIgnoringStamps(again.managed, m.result)) {
      if (undo) undo.revision_after = again.revision;
      env.settingsApplied?.(host, again);
      ctl.set('ok', 'Applied; the reply was lost.');
      return 'ok';
    }
    if (sameIgnoringStamps(again.managed, m.before)) throw new Error(`Not applied: ${messageOf(e)}`);
    throw new Error('Unknown result: the reply was lost and the server now holds something that is neither the old nor the new settings. Check it; a retry reads first.');
  }

  if (reply.kind !== 'update_settings') throw new Error('The daemon sent a reply this window does not understand. Check the server.');
  const info = reply.info;
  if (undo) undo.revision_after = info.revision;
  env.settingsApplied?.(host, info);
  if (!sameIgnoringStamps(info.managed, m.result)) {
    const s = (x: SettingsInfo['managed']) => `${x.upgrade_mode}/${x.cache_clean}, stages off: ${x.skip.join(', ') || 'none'}, locks: ${x.locks.map((l) => l.package).join(', ') || 'none'}`;
    throw new Error(`The host wrote something different. Expected ${s(m.result)}; it holds ${s(info.managed)}.`);
  }
  const beforeNames = new Set(m.before.locks.map((l) => l.package));
  const fresh = m.result.locks.map((l) => l.package).filter((p) => !beforeNames.has(p));
  const notHeld = fresh.filter((p) => !info.locks_applied.includes(p));
  if (notHeld.length) throw new Error(`Written, but the package manager does not hold: ${notHeld.join(', ')}.`);
  const relocked = m.holds ? m.result.locks.filter((l) => !l.version && !cur.managed.locks.some((c) => c.package === l.package)).map((l) => l.package) : [];
  ctl.set('ok', m.holds ? `Restored.${relocked.length ? ` Re-locked at the version installed now, not the recorded one: ${relocked.join(', ')}.` : ''}` : `Written and verified.${fresh.length ? ` Held now: ${fresh.join(', ')}.` : ''}`);
  return 'ok';
}

export function makeWork(kind: BulkKind, env: Env, settings: RunSettings): (item: Item, ctl: Control) => Promise<'ok' | 'skipped'> {
  switch (kind) {
    case 'settings':
      return (item, ctl) => settingsWork(env, item, ctl);

    case 'daemon':
      return async (item, ctl) => {
        ctl.set('running', 'Starting…');
        const fresh = !!item.meta?.fresh;
        // A first install runs as the account the person chose for this run (nothing is picked for them); an update keeps the
        // account the host recorded. The fleet policy is never pushed in bulk: it is an explicit choice on one server.
        const account: AccountChoice | undefined = fresh ? item.meta?.account : { mode: 'keep' };
        if (!account) throw new Error('No account was chosen for this first install, so nothing was changed.');
        await env.installDaemon(item.host, { account, install_policy: false });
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

<script lang="ts">
  import { onMount } from 'svelte';
  import { accountsBook, daemonCall, installDaemonSaved, isCallFailure, onInstallProgress, rulesAll } from './api.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { explain, viewFor } from './daemon.svelte.ts';
  import { type BusyItem, type BulkFacts, type BulkKind, type DaemonFreshness, DEFAULT_RULES, bulkEligibility, busyReport, busySentence, daemonFreshness, fleetTotals, fullestDisk, gaugeTone, levelOf, rebootSteps, restartNeeded, shutsVmsDown, upFor, verdictOf } from './derive.ts';
  import StatusPill from './StatusPill.svelte';
  import type { AccountBook, BusyRules, Host, HostStatus } from './types.ts';

  let {
    hosts,
    statuses,
    busy,
    now,
    bundleVersion,
    accountsVersion,
    onselect,
    onaccounts,
  }: {
    hosts: Host[];
    statuses: Record<string, HostStatus>;
    busy: Record<string, boolean>;
    now: number;
    /** The daemon version this app would install, to flag older ones. */
    bundleVersion: string | null;
    /** Changes whenever accounts were edited elsewhere, so this page reloads them. */
    accountsVersion: number;
    onselect: (id: string) => void;
    onaccounts: () => void;
  } = $props();

  let book = $state<AccountBook | null>(null);
  let savedRules = $state<Record<string, BusyRules>>({});

  onMount(() => {
    rulesAll().then((r) => (savedRules = r)).catch(() => {});
  });
  $effect(() => {
    void accountsVersion;
    accountsBook().then((b) => (book = b)).catch(() => (book = null));
  });

  // Every host's daemon is polled while this page is open (a light status call; hosts without one answer at once).
  $effect(() => {
    const views = hosts.map((h) => viewFor(h.id));
    views.forEach((v) => v.start());
    return () => views.forEach((v) => v.stop());
  });

  const LOAD_NOTE = 'Load average over one minute, against the number of cores.';

  const rows = $derived(
    hosts.map((host) => {
      const view = viewFor(host.id);
      const status = statuses[host.id];
      const assigned = book?.assign[host.id];
      const sudo = book?.accounts.find((a) => a.id === assigned?.sudo) ?? null;
      const freshness: DaemonFreshness = host.local ? 'unknown' : daemonFreshness(view.availability, view.status?.daemon_version, bundleVersion);
      const report = view.availability === 'ready' && view.busyNow ? { items: view.busyNow.items as BusyItem[], blocking: view.busyNow.blocking } : busyReport(status, savedRules[host.id] ?? DEFAULT_RULES, view.status?.running?.summary ?? null);
      const verdict = view.availability === 'ready' ? (view.verdict?.doc.restart ?? null) : verdictOf(status);
      const restart = (verdict?.action ?? (restartNeeded(status) ? 'reboot' : 'none')) as BulkFacts['restart'];
      const f = status?.facts ?? null;
      const mem = f && f.mem_total_mb && f.mem_avail_mb != null ? Math.round(((f.mem_total_mb - f.mem_avail_mb) / f.mem_total_mb) * 100) : null;
      const load1 = Number.parseFloat(f?.load ?? '');
      const facts: BulkFacts = {
        local: host.local,
        availability: view.availability,
        freshness,
        signInUser: host.user,
        sudoAccount: sudo ? { label: sudo.label, username: sudo.username, has_password: sudo.has_password } : null,
        updates: status?.updates.length ?? 0,
        restart,
        blockers: verdict?.blockers.length ?? 0,
        busyBlocking: report.blocking,
        daemonHost: view.status?.host ?? '',
        engine: f?.update_clean ?? '',
        vmsRunning: status?.vms.filter((v) => /^running/i.test(v.state)).length ?? 0,
        shutsVms: shutsVmsDown(view.policy?.policy ?? null),
      };
      return {
        host,
        view,
        status,
        facts,
        freshness,
        report,
        restart,
        sudo,
        disk: fullestDisk(status)?.percent ?? null,
        mem,
        load1: Number.isFinite(load1) ? load1 : null,
        cores: f?.cores ?? null,
        up: f?.uptime_since ? upFor(f.uptime_since, now) : '',
        level: levelOf(status, !!busy[host.id]),
      };
    }),
  );

  const totals = $derived(fleetTotals(rows.map((r) => ({ status: r.status, freshness: r.freshness, local: r.host.local, busy: r.report.items.length }))));
  const sudoReady = $derived(rows.filter((r) => !r.host.local && r.sudo?.has_password).length);
  const remoteCount = $derived(rows.filter((r) => !r.host.local).length);

  // ---- selection ----
  let sel = $state<Record<string, boolean>>({});
  const chosen = $derived(rows.filter((r) => sel[r.host.id]));
  const allOn = $derived(rows.length > 0 && rows.every((r) => sel[r.host.id]));
  function selectWhere(pred: (r: (typeof rows)[number]) => boolean) {
    sel = Object.fromEntries(rows.filter(pred).map((r) => [r.host.id, true]));
  }

  // ---- bulk actions ----
  type StepState = 'queued' | 'running' | 'ok' | 'failed' | 'skipped';
  interface Step {
    host: string;
    name: string;
    state: StepState;
    text: string;
    jobId?: string;
  }
  let confirming = $state<BulkKind | null>(null);
  let run = $state<{ kind: BulkKind; title: string; steps: Step[]; done: boolean } | null>(null);
  let progress = $state<Record<string, string>>({});

  onMount(() => {
    let stop: (() => void) | undefined;
    let gone = false;
    void onInstallProgress((p) => (progress[p.host] = p.line)).then((u) => (gone ? u() : (stop = u)));
    return () => {
      gone = true;
      stop?.();
    };
  });

  const KIND_TITLE: Record<BulkKind, string> = { daemon: 'Install or update the daemon', updates: 'Install updates', reboot: 'Restart', shutdown: 'Shut down' };

  const plan = $derived(
    confirming
      ? chosen.map((r) => ({ r, e: bulkEligibility(confirming!, r.facts) }))
      : [],
  );
  const doing = $derived(plan.filter((p) => p.e.ok));
  const skipped = $derived(plan.filter((p) => !p.e.ok));
  const typed = $derived(`${confirming === 'shutdown' ? 'shut down' : 'restart'} ${doing.length} server${doing.length === 1 ? '' : 's'}`);
  const vmNote = $derived(confirming === 'reboot' || confirming === 'shutdown' ? doing.filter((p) => shutsVmsDown(p.r.view.policy?.policy ?? null)).length : 0);

  async function execute() {
    const kind = confirming;
    // Take the plan before closing the dialog: it is derived from `confirming`.
    const todo = plan.filter((p) => p.e.ok);
    const everyone = plan.slice();
    confirming = null;
    if (!kind) return;
    const steps: Step[] = everyone.map(({ r, e }) => ({ host: r.host.id, name: r.host.name, state: e.ok ? 'queued' : 'skipped', text: e.ok ? 'Waiting…' : e.reason }));
    run = { kind, title: KIND_TITLE[kind], steps, done: false };
    const live = run;
    const mine = (id: string) => live.steps.find((s) => s.host === id)!;
    const fail = (s: Step, e: unknown) => {
      s.state = 'failed';
      s.text = isCallFailure(e) ? explain(e) : String(e);
    };

    if (kind === 'daemon') {
      // One at a time: each is a root install, and the log lines are easier to follow.
      for (const { r } of todo) {
        const s = mine(r.host.id);
        s.state = 'running';
        s.text = 'Starting…';
        progress[r.host.id] = '';
        try {
          // Never the update engine (the 3.x rollout is the owner's call); the fleet policy only where 3.x is already there.
          const fresh = r.freshness === 'missing';
          await installDaemonSaved(r.host.id, { install_engine: false, install_policy: fresh && /update-clean 3\./.test(r.facts.engine) });
          await r.view.refreshAll();
          s.state = 'ok';
          s.text = `Daemon v${r.view.status?.daemon_version ?? '?'} ${fresh ? 'installed and' : 'is'} running.`;
        } catch (e) {
          fail(s, e);
        }
      }
    } else if (kind === 'updates') {
      await Promise.all(
        todo.map(async ({ r }) => {
          const s = mine(r.host.id);
          s.state = 'running';
          s.text = 'Asking the daemon…';
          try {
            const reply = await daemonCall(r.host.id, { op: 'apply', scope: { kind: 'all' } });
            if (reply.kind === 'accepted') s.jobId = reply.job_id;
            await r.view.refreshLight();
          } catch (e) {
            fail(s, e);
          }
        }),
      );
    } else if (kind === 'shutdown') {
      await Promise.all(
        todo.map(async ({ r }) => {
          const s = mine(r.host.id);
          s.state = 'running';
          s.text = 'Asking the daemon…';
          try {
            const reply = await daemonCall(r.host.id, { op: 'shutdown', host: r.facts.daemonHost });
            if (reply.kind === 'accepted') s.jobId = reply.job_id;
            await r.view.refreshLight();
          } catch (e) {
            fail(s, e);
          }
        }),
      );
    } else {
      for (const { r } of todo) {
        const s = mine(r.host.id);
        s.state = 'running';
        s.text = 'Reading the current restart verdict…';
        try {
          await r.view.refreshHeavy();
          const v = r.view.verdict;
          if (!v || v.doc.restart.action !== 'reboot') {
            s.state = 'skipped';
            s.text = 'A reboot is no longer recommended.';
            continue;
          }
          if (v.doc.restart.blockers.length) {
            s.state = 'skipped';
            s.text = `A reboot is not safe: ${v.doc.restart.blockers.length} blocker(s).`;
            continue;
          }
          const reply = await daemonCall(r.host.id, { op: 'reboot', verdict_id: v.id });
          if (reply.kind === 'accepted') s.jobId = reply.job_id;
          await r.view.refreshLight();
        } catch (e) {
          fail(s, e);
        }
      }
    }
    live.done = true;
  }

  /** A step's state, following its daemon job while there is one. */
  function shown(s: Step): { state: StepState; text: string } {
    if (s.jobId && run) {
      const j = viewFor(s.host).jobs.find((x) => x.id === s.jobId);
      if (!j) return { state: s.state, text: s.state === 'running' ? 'Started.' : s.text };
      if (j.state === 'running') return { state: 'running', text: `Running: ${j.summary}` };
      if (j.state === 'ok' && run.kind === 'shutdown') return { state: 'ok', text: 'Powering off. Turn it back on at the machine or its remote console; this app cannot.' };
      if (j.state === 'interrupted' && run.kind === 'shutdown') return { state: 'ok', text: 'Powering off.' };
      if (j.state === 'ok') return { state: 'ok', text: run.kind === 'reboot' ? 'Restart started. The server is coming back; its after-restart tasks run when it does.' : 'Finished.' };
      if (j.state === 'interrupted' && run.kind === 'reboot') return { state: 'ok', text: 'Restarting.' };
      return { state: 'failed', text: `The job ${j.state}${j.note ? `: ${j.note}` : ''}. Open the server's Activity tab for the log.` };
    }
    if (s.state === 'running' && run?.kind === 'daemon' && progress[s.host]) return { state: 'running', text: progress[s.host] };
    return { state: s.state, text: s.text };
  }

  // While jobs started from here run, ask for their state often so the list follows them.
  $effect(() => {
    if (!run) return;
    const ids = run.steps.filter((s) => s.jobId).map((s) => s.host);
    if (!ids.length) return;
    const t = setInterval(() => ids.forEach((id) => void viewFor(id).refreshLight()), 2000);
    return () => clearInterval(t);
  });

  const MARK: Record<StepState, string> = { queued: '…', running: '↻', ok: '✓', failed: '✕', skipped: '–' };
  const FRESH_TEXT: Record<DaemonFreshness, string> = { checking: 'Checking…', current: 'Up to date', outdated: 'Update available', stopped: 'Not running', missing: 'Not installed', unknown: '' };
  const closeRun = () => (run = null);
  const working = $derived(!!run && !run.done);
</script>

<div class="page">
  <header class="top">
    <div>
      <h2>Fleet</h2>
      <p class="lead">How every server is doing right now, and the actions you can run on several at once.</p>
    </div>
    <button class="secondary" onclick={onaccounts}>Accounts…</button>
  </header>

  <section class="tiles" aria-label="Fleet summary">
    <div class="tile" class:bad={totals.reachable < totals.hosts}>
      <span class="n">{totals.reachable}<small>/{totals.hosts}</small></span>
      <span class="l">reachable</span>
    </div>
    <div class="tile" class:warn={totals.updates > 0}>
      <span class="n">{totals.updates}</span>
      <span class="l">updates waiting{totals.security ? ` · ${totals.security} security` : ''}</span>
    </div>
    <div class="tile" class:warn={totals.needRestart > 0}>
      <span class="n">{totals.needRestart}</span>
      <span class="l">{totals.needRestart === 1 ? 'needs' : 'need'} a restart</span>
    </div>
    <div class="tile" class:warn={totals.daemonsOutdated + totals.daemonsMissing > 0}>
      <span class="n">{totals.daemonsCurrent}<small>/{remoteCount}</small></span>
      <span class="l">daemons current{totals.daemonsOutdated ? ` · ${totals.daemonsOutdated} to update` : ''}{totals.daemonsMissing ? ` · ${totals.daemonsMissing} missing` : ''}</span>
    </div>
    <div class="tile" class:warn={totals.busy > 0}>
      <span class="n">{totals.busy}</span>
      <span class="l">{totals.busy === 1 ? 'server is' : 'servers are'} busy</span>
    </div>
    <div class="tile" class:warn={sudoReady < remoteCount}>
      <span class="n">{sudoReady}<small>/{remoteCount}</small></span>
      <span class="l">with a saved sudo password</span>
    </div>
  </section>

  <section class="actions" aria-label="Actions on selected servers">
    <div class="pick" role="group" aria-label="Select servers">
      <span class="muted small">Select</span>
      <button class="chip" onclick={() => selectWhere(() => true)}>All</button>
      <button class="chip" onclick={() => selectWhere((r) => r.facts.updates > 0)}>With updates</button>
      <button class="chip" onclick={() => selectWhere((r) => r.restart === 'reboot')}>Needing a restart</button>
      <button class="chip" onclick={() => selectWhere((r) => r.freshness === 'outdated')}>Old daemon</button>
      <button class="chip" onclick={() => (sel = {})} disabled={chosen.length === 0}>None</button>
    </div>
    <div class="do">
      <span class="muted small">{chosen.length} selected</span>
      <button disabled={chosen.length === 0 || working} onclick={() => (confirming = 'daemon')}>Install / update daemon</button>
      <button disabled={chosen.length === 0 || working} onclick={() => (confirming = 'updates')}>Install updates</button>
      <button class="warnbtn" disabled={chosen.length === 0 || working} onclick={() => (confirming = 'reboot')}>Restart…</button>
      <button class="warnbtn" disabled={chosen.length === 0 || working} onclick={() => (confirming = 'shutdown')}>Shut down…</button>
    </div>
  </section>

  {#if run}
    <section class="run" aria-label="{run.title} progress" aria-live="polite">
      <header>
        <h3>{run.title}</h3>
        <span class="muted small">{run.done ? (run.kind === 'daemon' ? 'Finished.' : 'Sent. The jobs run on the servers; this list follows them.') : 'Working…'}</span>
        <button class="secondary" onclick={closeRun} disabled={!run.done}>Dismiss</button>
      </header>
      <ul>
        {#each run.steps as s (s.host)}
          {@const v = shown(s)}
          <li class={v.state}>
            <span class="mark" aria-hidden="true">{MARK[v.state]}</span>
            <button class="link" onclick={() => onselect(s.host)}>{s.name}</button>
            <span class="what">{v.text}</span>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <div class="grid" role="table" aria-label="Servers">
    <div class="g head" role="row">
      <span role="columnheader"><input type="checkbox" aria-label="Select all servers" checked={allOn} onchange={(e) => selectWhere(() => e.currentTarget.checked)} /></span>
      <span role="columnheader">Server</span>
      <span role="columnheader">Health</span>
      <span role="columnheader">Daemon</span>
      <span class="c-up" role="columnheader">Up for</span>
      <span class="c-load" role="columnheader" title={LOAD_NOTE}>Load</span>
      <span role="columnheader">Disk</span>
      <span class="c-mem" role="columnheader">Memory</span>
      <span role="columnheader">Needs</span>
      <span class="c-acct" role="columnheader">sudo account</span>
    </div>
    {#each rows as r (r.host.id)}
      <div class="g" role="row" class:picked={sel[r.host.id]}>
        <span role="cell"><input type="checkbox" aria-label="Select {r.host.name}" bind:checked={sel[r.host.id]} /></span>
        <span class="srv" role="cell">
          <button class="link name" onclick={() => onselect(r.host.id)}>{r.host.name}</button>
          <span class="muted small">{r.host.local ? 'this device' : `${r.host.role ? `${r.host.role} · ` : ''}${r.host.addresses.find((a) => a.enabled)?.addr ?? ''}`}</span>
        </span>
        <span role="cell"><StatusPill level={r.level} /></span>
        <span class="dmn" role="cell">
          {#if r.host.local}
            <span class="muted">–</span>
          {:else}
            <span class="fresh {r.freshness}">{FRESH_TEXT[r.freshness]}</span>
            <span class="muted small">{r.view.status ? `v${r.view.status.daemon_version}` : ''}{r.freshness === 'outdated' && bundleVersion ? ` → v${bundleVersion}` : ''}{r.view.status?.running ? ' · job running' : ''}</span>
          {/if}
        </span>
        <span class="c-up" role="cell">{r.up || '–'}</span>
        <span class="c-load" role="cell" title={LOAD_NOTE}>
          {#if r.load1 !== null}
            <span class:hot={r.cores && r.load1 / r.cores >= 0.8}>{r.load1.toFixed(1)}</span>{#if r.cores}<span class="muted small"> / {r.cores}</span>{/if}
          {:else}–{/if}
        </span>
        <span role="cell">
          {#if r.disk !== null}
            <span class="bar" role="meter" aria-label="Disk used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={r.disk}><span class="fill {gaugeTone(r.disk)}" style:width="{r.disk}%"></span></span>
            <span class="small">{r.disk}%</span>
          {:else}–{/if}
        </span>
        <span class="c-mem" role="cell">
          {#if r.mem !== null}
            <span class="bar" role="meter" aria-label="Memory used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={r.mem}><span class="fill {gaugeTone(r.mem)}" style:width="{r.mem}%"></span></span>
            <span class="small">{r.mem}%</span>
          {:else}–{/if}
        </span>
        <span class="needs" role="cell">
          {#if !r.status}
            <span class="muted">…</span>
          {:else if !r.status.ok}
            <span class="tag down">Unreachable</span>
          {:else}
            {#if r.restart === 'reboot'}<span class="tag restart">Restart</span>{/if}
            {#if r.facts.updates}<span class="tag updates">{r.facts.updates} update{r.facts.updates === 1 ? '' : 's'}</span>{/if}
            {#if r.report.items.length}<span class="tag busy" title={busySentence(r.report.items)}>Busy · {r.report.items.length}</span>{/if}
            {#if r.restart !== 'reboot' && !r.facts.updates && !r.report.items.length}<span class="muted">Nothing</span>{/if}
          {/if}
        </span>
        <span class="c-acct" role="cell">
          {#if r.host.local}<span class="muted">–</span>
          {:else if r.sudo}<span class:warn={!r.sudo.has_password} title={r.sudo.has_password ? 'Password saved in the keyring' : 'No password saved'}>{r.sudo.label}{r.sudo.has_password ? ' ✓' : ' (no password)'}</span>
          {:else}<button class="link small" onclick={onaccounts}>Choose…</button>{/if}
        </span>
      </div>
    {/each}
  </div>
</div>

<ConfirmDialog
  open={confirming !== null}
  title={confirming === 'daemon' ? 'Install or update the daemon' : confirming === 'updates' ? 'Install updates' : confirming === 'shutdown' ? 'Shut down servers' : 'Restart servers'}
  confirmLabel={confirming === 'daemon' ? `Install on ${doing.length}` : confirming === 'updates' ? `Install on ${doing.length}` : confirming === 'shutdown' ? `Shut down ${doing.length}` : `Restart ${doing.length}`}
  danger={confirming === 'reboot' || confirming === 'shutdown'}
  typeToConfirm={(confirming === 'reboot' || confirming === 'shutdown') && doing.length ? typed : ''}
  blockedReason={doing.length === 0 ? 'None of the selected servers can take part. See why below.' : ''}
  onconfirm={execute}
  oncancel={() => (confirming = null)}
>
  {#if confirming === 'daemon'}
    <p>Installs the daemon this app carries{bundleVersion ? ` (v${bundleVersion})` : ''} on each server below, one at a time, using the sudo password saved for it: a new install where it is missing, an update where it is old. Existing files are replaced and the daemon restarts; nothing else changes, and each server's policy and tasks are kept. The 3.x update engine is never installed from here.</p>
  {:else if confirming === 'updates'}
    <p>Asks each server's daemon to install every waiting update, at the same time. Each is a job on that server that you can watch in its Activity tab. Nothing is restarted.</p>
  {:else if confirming === 'shutdown'}
    <p><b>This powers the servers off.</b> They stay off until someone turns them on at the machine, from a remote console, or with wake-on-LAN: this app cannot start them again.</p>
    <p>Each server runs its own <b>before-restart tasks</b> first (virtual machines are shut down neatly and never forced), then powers off. No after-restart tasks run. A server refuses while packages are being installed or its busy rules block it.</p>
    {#if vmNote}<p>{vmNote} of them shut their virtual machines down neatly first.</p>{/if}
  {:else if confirming === 'reboot'}
    <p>Each server runs its own <b>before-restart tasks</b>, restarts, and then runs its <b>after-restart tasks</b>. A busy server whose rules block restarts refuses.</p>
    {#if vmNote}<p>{vmNote} of them shut their virtual machines down neatly first (never forced).</p>{/if}
  {/if}
  {#if doing.length}
    <p class="lbl">Will run on {doing.length}:</p>
    <ul>
      {#each doing as p (p.r.host.id)}
        <li>
          <b>{p.r.host.name}</b> <span class="muted">{p.e.reason}</span>
          {#if (confirming === 'reboot' || confirming === 'shutdown') && p.r.view.policy}
            <br /><span class="muted small">{rebootSteps(p.r.view.policy.policy).filter((s) => confirming === 'reboot' || s.phase === 'before').map((s) => (s.phase === 'reboot' && confirming === 'shutdown' ? 'Power off' : s.text)).join(' → ')}</span>
          {/if}
          {#if (confirming === 'reboot' || confirming === 'shutdown') && p.r.report.items.length}<br /><span class="warnline small">Busy: {busySentence(p.r.report.items)}</span>{/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if skipped.length}
    <p class="lbl">Skipped ({skipped.length}):</p>
    <ul>{#each skipped as p (p.r.host.id)}<li><b>{p.r.host.name}</b> <span class="muted">{p.e.reason}</span></li>{/each}</ul>
  {/if}
</ConfirmDialog>

<style>
  .page {
    padding: 1.2rem 1.4rem 2rem;
    overflow-y: auto;
    height: 100%;
    display: flex;
    flex-direction: column;
    gap: 1.1rem;
    container-type: inline-size;
  }
  .top {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: 1rem;
  }
  h2 {
    margin: 0 0 0.2rem;
    font-size: 1.3rem;
  }
  .lead {
    margin: 0;
    color: var(--muted);
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 0.82rem;
  }
  .tiles {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(10.5rem, 1fr));
    gap: 0.7rem;
  }
  .tile {
    display: flex;
    flex-direction: column;
    gap: 0.1rem;
    padding: 0.7rem 0.9rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .tile .n {
    font-size: 1.6rem;
    font-weight: 700;
    line-height: 1.15;
  }
  .tile .n small {
    font-size: 0.95rem;
    color: var(--muted);
    font-weight: 600;
  }
  .tile .l {
    color: var(--muted);
    font-size: 0.82rem;
  }
  .tile.warn .n {
    color: var(--restart);
  }
  .tile.bad .n {
    color: var(--down);
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 0.6rem 1.2rem;
    align-items: center;
    padding: 0.6rem 0.8rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .pick,
  .do {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.45rem;
  }
  .chip {
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    border-radius: 999px;
    padding: 0.15rem 0.7rem;
    font: inherit;
    font-size: 0.84rem;
    cursor: pointer;
  }
  .chip:hover:not(:disabled) {
    border-color: var(--accent);
  }
  .chip:disabled {
    opacity: 0.5;
    cursor: default;
  }
  button:not(.chip):not(.link) {
    padding: 0.4rem 0.9rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  button.secondary {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  button.warnbtn {
    background: var(--restart);
    border-color: var(--restart);
    color: #1a1204;
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  button.link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    text-align: left;
  }
  button.link:hover {
    text-decoration: underline;
  }
  .run {
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
    padding: 0.7rem 0.9rem;
  }
  .run header {
    display: flex;
    align-items: center;
    gap: 0.8rem;
    margin-bottom: 0.5rem;
  }
  .run h3 {
    margin: 0;
    font-size: 0.95rem;
  }
  .run header .secondary {
    margin-left: auto;
  }
  .run ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }
  .run li {
    display: grid;
    grid-template-columns: 1.4rem 10rem minmax(0, 1fr);
    gap: 0.5rem;
    align-items: baseline;
    font-size: 0.9rem;
  }
  .run .mark {
    font-weight: 700;
    text-align: center;
  }
  .run li.ok .mark {
    color: var(--ok);
  }
  .run li.failed .mark {
    color: var(--down);
  }
  .run li.running .mark {
    color: var(--updates);
  }
  .run .what {
    overflow-wrap: anywhere;
    color: var(--muted);
  }
  .run li.failed .what {
    color: var(--down);
  }

  .grid {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    overflow: hidden;
  }
  .g {
    display: grid;
    grid-template-columns: 2rem minmax(9rem, 1.4fr) 9.5rem minmax(8rem, 1fr) 5.5rem 5.5rem 6.5rem 6.5rem minmax(9rem, 1.3fr) minmax(7rem, 0.9fr);
    gap: 0.7rem;
    align-items: center;
    padding: 0.6rem 0.8rem;
    border-bottom: 1px solid var(--border);
    font-size: 0.9rem;
  }
  .g:last-child {
    border-bottom: 0;
  }
  .g.picked {
    background: var(--surface-2);
  }
  .g.head {
    color: var(--muted);
    font-size: 0.76rem;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
  }
  .srv,
  .dmn {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .name {
    font-size: 0.95rem;
  }
  .fresh {
    font-weight: 600;
  }
  .fresh.current {
    color: var(--ok);
  }
  .fresh.outdated,
  .fresh.stopped {
    color: var(--restart);
  }
  .fresh.missing {
    color: var(--muted);
  }
  .hot {
    color: var(--restart);
    font-weight: 700;
  }
  .warn {
    color: var(--restart);
  }
  .bar {
    display: inline-block;
    vertical-align: middle;
    width: 3.2rem;
    height: 0.45rem;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
    margin-right: 0.3rem;
  }
  .fill {
    display: block;
    height: 100%;
    background: var(--ok);
    min-width: 2px;
  }
  .fill.warn {
    background: var(--restart);
  }
  .fill.down {
    background: var(--down);
  }
  .needs {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
  }
  .tag {
    padding: 0.05rem 0.55rem;
    border-radius: 999px;
    font-size: 0.78rem;
    font-weight: 600;
    white-space: nowrap;
  }
  .tag.down {
    background: var(--down-bg);
    color: var(--down);
  }
  .tag.restart,
  .tag.busy {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .tag.updates {
    background: var(--updates-bg);
    color: var(--updates);
  }
  input[type='checkbox'] {
    width: 1rem;
    height: 1rem;
  }
  .lbl {
    margin-bottom: 0 !important;
    font-weight: 600;
  }
  .warnline {
    color: var(--restart);
  }
  @container (max-width: 64rem) {
    .g {
      grid-template-columns: 2rem minmax(8rem, 1.4fr) 9.5rem minmax(8rem, 1fr) 6.5rem minmax(9rem, 1.3fr);
    }
    .c-up,
    .c-load,
    .c-mem {
      display: none;
    }
    .c-acct {
      display: none;
    }
  }
  @container (max-width: 40rem) {
    .g {
      grid-template-columns: 2rem 1fr 9.5rem 6.5rem;
    }
    .dmn,
    .needs {
      display: none;
    }
  }
</style>

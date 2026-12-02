<script lang="ts">
  import { onMount } from 'svelte';
  import { accountsBook, rulesAll } from './api.ts';
  import { agents } from './agents.svelte.ts';
  import { bulk } from './bulk.svelte.ts';
  import type { Item, Run } from './bulkrun.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { viewFor } from './daemon.svelte.ts';
  import { type BusyItem, type BulkFacts, type BulkKind, type DaemonFreshness, DEFAULT_RULES, bulkEligibility, busyReport, busySentence, daemonFreshness, fleetIssues, fleetTotals, issueGroups, setupSteps, ago, fullestDisk, gaugeTone, levelOf, rebootSteps, restartNeeded, shutsVmsDown, summarize, upFor, verdictOf } from './derive.ts';
  import type { TabId } from './derive.ts';
  import AgentsPanel from './AgentsPanel.svelte';
  import RunPanel from './RunPanel.svelte';
  import SetupChecklist from './SetupChecklist.svelte';
  import { getPref, setPref } from './prefs.ts';
  import StatusPill from './StatusPill.svelte';
  import type { AccountBook, BusyRules, Host, HostStatus } from './types.ts';

  let {
    hosts,
    statuses,
    busy,
    now,
    bundleVersion,
    bundleSignature = null,
    accountsVersion,
    onselect,
    onaccounts,
    onprobe,
    onrefresh,
    onadd,
    refreshing = false,
  }: {
    hosts: Host[];
    statuses: Record<string, HostStatus>;
    busy: Record<string, boolean>;
    now: number;
    /** The daemon version this app would install, to flag older ones. */
    bundleVersion: string | null;
    /** Whether that bundle is signed by the pinned release key (`valid`, `unsigned`, ...). */
    bundleSignature?: string | null;
    /** Changes whenever accounts were edited elsewhere, so this page reloads them. */
    accountsVersion: number;
    onselect: (id: string, tab?: TabId) => void;
    onaccounts: () => void;
    /** The read-only status check for one host; the window shows what it returns. */
    onprobe: (id: string) => Promise<HostStatus>;
    onrefresh: () => void;
    onadd: () => void;
    refreshing?: boolean;
  } = $props();

  let book = $state<AccountBook | null>(null);
  let savedRules = $state<Record<string, BusyRules>>({});

  onMount(() => {
    void bulk.init();
    agents.start();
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
        excluded: bulk.isExcluded(host.id),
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
        excluded: bulk.isExcluded(host.id),
        disk: fullestDisk(status)?.percent ?? null,
        diskMount: fullestDisk(status)?.mount ?? '',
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
  let confirming = $state<BulkKind | null>(null);
  let limits = $state({ maxParallel: 1, stopAfter: 1, backMinutes: 15, canary: 0 });

  function ask(kind: BulkKind) {
    limits = { ...bulk.limitsFor(kind) };
    confirming = kind;
  }

  /** Select what a run did not get through and ask again; eligibility is checked afresh, so a server that is fine now is included. */
  function retry(run: Run, hosts: string[]) {
    if (working) return;
    sel = Object.fromEntries(hosts.filter((h) => rows.some((r) => r.host.id === h)).map((h) => [h, true]));
    ask(run.kind);
  }

  const KIND_TITLE: Record<BulkKind, string> = { daemon: 'Install or update the daemon', updates: 'Install updates', reboot: 'Restart', shutdown: 'Shut down' };

  const plan = $derived(confirming ? chosen.map((r) => ({ r, e: bulkEligibility(confirming!, r.facts) })) : []);
  const doing = $derived(plan.filter((p) => p.e.ok));
  const skipped = $derived(plan.filter((p) => !p.e.ok));
  const typed = $derived(`${confirming === 'shutdown' ? 'shut down' : 'restart'} ${doing.length} server${doing.length === 1 ? '' : 's'}`);
  const vmNote = $derived(confirming === 'reboot' || confirming === 'shutdown' ? doing.filter((p) => shutsVmsDown(p.r.view.policy?.policy ?? null)).length : 0);
  const together = $derived((confirming === 'reboot' || confirming === 'shutdown') && limits.maxParallel > 1);

  function execute() {
    const kind = confirming;
    // Take the plan before closing the dialog: it is derived from `confirming`.
    const everyone = plan.slice();
    const chosenLimits = { ...limits };
    confirming = null;
    if (!kind) return;
    const items: Item[] = everyone.map(({ r, e }) => ({
      host: r.host.id,
      name: r.host.name,
      ok: e.ok,
      reason: e.reason,
      meta: {
        fresh: r.freshness === 'missing',
        installPolicy: /update-clean 3\./.test(r.facts.engine),
        daemonHost: r.facts.daemonHost,
        uptimeBefore: r.status?.facts?.uptime_since ?? '',
      },
    }));
    void bulk.saveLimits(kind, chosenLimits.maxParallel, chosenLimits.stopAfter, chosenLimits.canary);
    bulk.start(kind, items, chosenLimits, onprobe);
  }

  const FRESH_TEXT: Record<DaemonFreshness, string> = { checking: 'Checking…', current: 'Up to date', outdated: 'Update available', stopped: 'Not running', missing: 'Not installed', unknown: '' };
  const working = $derived(bulk.working);

  // ---- the summary ----
  const sum = $derived(summarize(rows.map((r) => r.status), rows.length));
  const SEGMENTS = $derived([
    { key: 'down', n: sum.down, label: 'unreachable' },
    { key: 'restart', n: sum.restart, label: 'need a restart' },
    { key: 'updates', n: sum.updates, label: 'have updates' },
    { key: 'ok', n: sum.ok, label: 'up to date' },
    { key: 'pending', n: sum.pending, label: 'checking' },
  ].filter((s) => s.n > 0));
  const issues = $derived(
    fleetIssues(rows.map((r) => ({ host: r.host.id, name: r.host.name, local: r.host.local, excluded: r.excluded, status: r.status, restart: r.restart, freshness: r.freshness, busyItems: r.report.items.length }))),
  );
  const groups = $derived(issueGroups(issues));
  const steps = $derived(setupSteps({ remote: remoteCount, withPassword: sudoReady, daemonsInstalled: rows.filter((r) => !r.host.local && (r.freshness === 'current' || r.freshness === 'outdated')).length, bundleSignature }));
  let setupHidden = $state(getPref('setup.hidden') === '1');
  const showSetup = $derived(!setupHidden && steps.some((s) => !s.optional && !s.done));
  function setupAction(id: 'add' | 'accounts' | 'daemon') {
    if (id === 'add') onadd();
    else if (id === 'accounts') onaccounts();
    else fix('daemon', rows.filter((r) => !r.host.local && r.freshness === 'missing').map((r) => r.host.id));
  }
  /** Select the servers a fix applies to and open its confirmation: one click from the list, one to confirm. */
  function fix(kind: BulkKind, hostIds: string[]) {
    if (working) return;
    sel = Object.fromEntries(hostIds.filter((h) => rows.some((r) => r.host.id === h)).map((h) => [h, true]));
    ask(kind);
  }
  let allIssues = $state(false);
  const shownIssues = $derived(allIssues ? issues : issues.slice(0, 6));
  const newest = $derived(Math.max(0, ...rows.map((r) => r.status?.checked_at ?? 0)));
  const headline = $derived(
    totals.hosts === 0
      ? 'No servers yet.'
      : issues.filter((i) => i.tone !== 'info').length === 0
        ? 'Everything is in order.'
        : `${issues.filter((i) => i.tone !== 'info').length} thing${issues.filter((i) => i.tone !== 'info').length === 1 ? '' : 's'} need${issues.filter((i) => i.tone !== 'info').length === 1 ? 's' : ''} you.`,
  );
</script>

<div class="page">
  <header class="top">
    <div>
      <h2>Fleet</h2>
      <p class="lead">{headline}{newest ? ` Last checked ${ago(newest, now)}.` : ''}</p>
    </div>
    <div class="head-actions">
      <button class="secondary" onclick={onrefresh} disabled={refreshing}>{refreshing ? 'Checking…' : 'Check all now'}</button>
      <button class="secondary" onclick={onaccounts}>Accounts…</button>
    </div>
  </header>

  {#if showSetup}
    <SetupChecklist {steps} oncta={setupAction} ondismiss={() => { setupHidden = true; setPref('setup.hidden', '1'); }} />
  {/if}

  <section class="overview" aria-label="Fleet overview">
    <div class="panel">
      <h3 class="eyebrow">Fleet health</h3>
      {#if SEGMENTS.length}
        <div class="status-bar" role="img" aria-label={SEGMENTS.map((s) => `${s.n} ${s.label}`).join(', ')}>
          {#each SEGMENTS as s (s.key)}<span class="seg {s.key}" style:flex-grow={s.n} title="{s.n} {s.label}"></span>{/each}
        </div>
        <ul class="legend">
          {#each SEGMENTS as s (s.key)}<li><i class={s.key}></i><b>{s.n}</b> {s.label}</li>{/each}
        </ul>
      {:else}
        <p class="muted">No servers yet.</p>
      {/if}
      <section class="tiles" aria-label="Fleet summary">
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
        <div class="tile" class:warn={sudoReady < remoteCount}>
          <span class="n">{sudoReady}<small>/{remoteCount}</small></span>
          <span class="l">with a saved sudo password</span>
        </div>
      </section>
    </div>

    <div class="panel">
      <h3 class="eyebrow">Needs you {#if issues.length}<span class="muted">· {issues.length}</span>{/if}</h3>
      {#if issues.length === 0}
        <p class="calm"><span aria-hidden="true">✓</span> Nothing needs a person right now.</p>
      {:else}
        {#if groups.length}
          <p class="groups">
            {#each groups as g (g.kind)}<button class="fixall" disabled={working} onclick={() => fix(g.kind, g.hosts)}>{g.label}</button>{/each}
          </p>
        {/if}
        <ul class="issues">
          {#each shownIssues as i, n (i.host + i.text + n)}
            <li>
              <span class="dot {i.tone}" aria-hidden="true"></span>
              <button class="link" onclick={() => onselect(i.host, i.go)}>{i.name}</button>
              <span>{i.text}<span class="sr"> {i.tone === 'down' ? 'Urgent' : i.tone === 'warn' ? 'Needs attention' : 'For information'}</span></span>
              {#if i.act}
                <button class="fix" disabled={working} onclick={() => fix(i.act!.kind, [i.host])}>{i.act.label}</button>
              {:else}
                <button class="link small" onclick={() => onselect(i.host, i.go)}>Open</button>
              {/if}
            </li>
          {/each}
        </ul>
        {#if issues.length > 6}<button class="link small" onclick={() => (allIssues = !allIssues)}>{allIssues ? 'Show fewer' : `Show ${issues.length - 6} more`}</button>{/if}
      {/if}
    </div>
  </section>

  <RunPanel part="active" onselect={(id) => onselect(id)} onretry={retry} />

  <AgentsPanel {hosts} {now} onselect={(id) => onselect(id)} />

  <div class="pick" role="group" aria-label="Select servers to act on together">
    <span class="muted small">Select</span>
    <button class="chip" onclick={() => selectWhere((r) => !r.excluded)}>All</button>
    <button class="chip" onclick={() => selectWhere((r) => r.facts.updates > 0 && !r.excluded)}>With updates</button>
    <button class="chip" onclick={() => selectWhere((r) => r.restart === 'reboot' && !r.excluded)}>Needing a restart</button>
    <button class="chip" onclick={() => selectWhere((r) => r.freshness === 'outdated')}>Old daemon</button>
    {#if chosen.length}<button class="chip" onclick={() => (sel = {})}>None</button>{/if}
    {#if !chosen.length}<span class="muted small">or tick servers below to act on several at once</span>{/if}
  </div>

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
      <span class="c-bulk" role="columnheader">In bulk</span>
    </div>
    {#each rows as r (r.host.id)}
      <div class="g" role="row" class:picked={sel[r.host.id]} class:out={r.excluded}>
        <span role="cell"><input type="checkbox" aria-label="Select {r.host.name}" bind:checked={sel[r.host.id]} /></span>
        <span class="srv" role="cell">
          <button class="link name" onclick={() => onselect(r.host.id)}>{r.host.name}</button>
          <span class="muted small">{r.host.local ? 'this device' : `${r.host.role ? `${r.host.role} · ` : ''}${r.host.addresses.find((a) => a.enabled)?.addr ?? ''}`}</span>
          {#if r.excluded}<span class="badge-out">left out of bulk actions</span>{/if}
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
        <span role="cell" title={r.diskMount ? `Fullest disk: ${r.diskMount}` : undefined}>
          {#if r.disk !== null}
            <span class="bar" role="meter" aria-label="Fullest disk used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={r.disk}><span class="fill {gaugeTone(r.disk)}" style:width="{r.disk}%"></span></span>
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
        <span class="c-bulk" role="cell">
          {#if r.host.local}<span class="muted">–</span>
          {:else}<button class="link toggle" title={r.excluded ? 'Include this server in bulk updates, restarts and shutdowns again' : 'Leave this server out of bulk updates, restarts and shutdowns (it stays listed and monitored)'} onclick={() => bulk.setExcluded(r.host.id, !r.excluded)}>{r.excluded ? 'Include' : 'Leave out'}</button>{/if}
        </span>
      </div>
    {/each}
  </div>

  <RunPanel part="history" onselect={(id) => onselect(id)} onretry={retry} />

  {#if chosen.length}
    <div class="actionbar" role="region" aria-label="Actions on {chosen.length} selected">
      <span class="count"><b>{chosen.length}</b> selected</span>
      <button disabled={working} onclick={() => ask('updates')}>Install updates</button>
      <button class="warnbtn" disabled={working} onclick={() => ask('reboot')}>Restart…</button>
      <button class="warnbtn" disabled={working} onclick={() => ask('shutdown')}>Shut down…</button>
      <button class="secondary" disabled={working} onclick={() => ask('daemon')}>Daemon…</button>
      <button class="secondary" onclick={() => (sel = {})}>Clear</button>
    </div>
  {/if}
</div>

<ConfirmDialog
  open={confirming !== null}
  title={confirming ? KIND_TITLE[confirming] : ''}
  confirmLabel={confirming === 'daemon' || confirming === 'updates' ? `Install on ${doing.length}` : confirming === 'shutdown' ? `Shut down ${doing.length}` : `Restart ${doing.length}`}
  danger={confirming === 'reboot' || confirming === 'shutdown'}
  typeToConfirm={(confirming === 'reboot' || confirming === 'shutdown') && doing.length ? typed : ''}
  blockedReason={doing.length === 0 ? 'None of the selected servers can take part. See why below.' : ''}
  onconfirm={execute}
  oncancel={() => (confirming = null)}
>
  {#if confirming === 'daemon'}
    <p>Installs the daemon this app carries{bundleVersion ? ` (v${bundleVersion})` : ''} on each server below, using the sudo password saved for it: a new install where it is missing, an update where it is old. Existing files are replaced and the daemon restarts; nothing else changes, and each server's policy and tasks are kept. The 3.x update engine is never installed from here.</p>
    {#if bundleSignature}<p class={bundleSignature === 'valid' ? 'okline small' : 'warnline small'}>Bundle signature: {bundleSignature === 'valid' ? 'signed by your pinned release key ✓' : bundleSignature}.</p>{/if}
  {:else if confirming === 'updates'}
    <p>Asks each server's daemon to install every waiting update. Each is a job on that server that you can watch in its Activity tab, and this page follows each one to the end. Nothing is restarted.</p>
  {:else if confirming === 'shutdown'}
    <p><b>This powers the servers off.</b> They stay off until someone turns them on at the machine, from a remote console, or with wake-on-LAN: this app cannot start them again.</p>
    <p>Each server runs its own <b>before-restart tasks</b> first (virtual machines are shut down neatly and never forced), then powers off. No after-restart tasks run. A server refuses while packages are being installed or its busy rules block it.</p>
    {#if vmNote}<p>{vmNote} of them shut their virtual machines down neatly first.</p>{/if}
  {:else if confirming === 'reboot'}
    <p>Each server runs its own <b>before-restart tasks</b>, restarts, and then runs its <b>after-restart tasks</b>. This page waits for each one to come back, with a new boot time and its after-restart tasks finished, before it counts as done. A busy server whose rules block restarts refuses.</p>
    {#if vmNote}<p>{vmNote} of them shut their virtual machines down neatly first (never forced).</p>{/if}
  {/if}

  {#if confirming && (doing.length > 1 || confirming === 'reboot')}
    <details class="pace" open={together}>
      <summary>Pace and safety: {doing.length > 1 ? `${limits.maxParallel} at a time · ${limits.stopAfter ? `stops after ${limits.stopAfter} failure${limits.stopAfter === 1 ? '' : 's'}` : 'never stops early'}${limits.canary ? ` · ${limits.canary} canary first` : ''}` : `waits up to ${limits.backMinutes} min`}<span class="muted small"> · change</span></summary>
      <fieldset class="limits">
        {#if doing.length > 1}
          <label>Work on up to <input type="number" min="1" max="8" bind:value={limits.maxParallel} aria-label="Servers at a time" /> server{limits.maxParallel === 1 ? '' : 's'} at a time</label>
          <label>Stop starting new servers after <input type="number" min="0" max="50" bind:value={limits.stopAfter} aria-label="Failures before stopping" /> failure{limits.stopAfter === 1 ? '' : 's'} <span class="muted small">(0 = never)</span></label>
          <label>Start with <input type="number" min="0" max="3" bind:value={limits.canary} aria-label="Servers to try first" /> server{limits.canary === 1 ? '' : 's'} first, and carry on only if {limits.canary === 1 ? 'it succeeds' : 'they all succeed'} <span class="muted small">(0 = no canary)</span></label>
        {/if}
        {#if confirming === 'reboot'}
          <label>Wait up to <input type="number" min="1" max="120" bind:value={limits.backMinutes} aria-label="Minutes to wait for a server to come back" /> minutes for each server to come back</label>
        {/if}
        {#if together}<p class="warnline small">More than one at a time can take several servers offline together. One at a time is the safe default.</p>{/if}
        <p class="muted small">Servers already under way are never interrupted by the breaker or by Stop; they are left to finish. Your choice is remembered for next time.</p>
      </fieldset>
    </details>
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
  button.secondary:not(.chip):not(.link) {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  button.warnbtn:not(.chip):not(.link) {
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
  .grid {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    overflow: hidden;
  }
  .g {
    display: grid;
    grid-template-columns: 2rem minmax(9rem, 1.4fr) 9.5rem minmax(8rem, 1fr) 5.5rem 5.5rem 6.5rem 6.5rem minmax(9rem, 1.3fr) minmax(7rem, 0.9fr) 5.5rem;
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
  .okline {
    color: var(--ok);
  }
  .warnline {
    color: var(--restart);
  }
  @container (max-width: 64rem) {
    .g {
      grid-template-columns: 2rem minmax(8rem, 1.4fr) 9.5rem minmax(8rem, 1fr) 6.5rem minmax(9rem, 1.3fr) 5.5rem;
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
      grid-template-columns: 2rem 1fr 9.5rem 6.5rem 5.5rem;
    }
    .dmn,
    .needs {
      display: none;
    }
  }

  .head-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
  }
  .eyebrow {
    margin: 0 0 0.5rem;
    font-size: 0.74rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
    font-weight: 700;
  }
  .overview {
    display: grid;
    gap: 0.9rem;
    align-items: start;
  }
  .overview .tiles {
    grid-template-columns: repeat(2, minmax(0, 1fr));
    margin-top: 0.9rem;
  }
  @container (min-width: 60rem) {
    .overview {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1.35fr);
    }
  }
  .panel {
    padding: 0.85rem 1rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    min-width: 0;
  }
  .status-bar {
    display: flex;
    height: 0.8rem;
    gap: 2px;
    border-radius: 999px;
    overflow: hidden;
    background: var(--surface-2);
  }
  .seg {
    min-width: 0.6rem;
  }
  .seg.down {
    background: var(--down);
  }
  .seg.restart {
    background: var(--restart);
  }
  .seg.updates {
    background: var(--updates);
  }
  .seg.ok {
    background: var(--ok);
  }
  .seg.pending {
    background: var(--loading);
  }
  .legend {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem 1rem;
    margin: 0.6rem 0 0;
    padding: 0;
    list-style: none;
    font-size: 0.86rem;
  }
  .legend i {
    display: inline-block;
    width: 0.65rem;
    height: 0.65rem;
    border-radius: 3px;
    margin-right: 0.35rem;
  }
  .legend i.down {
    background: var(--down);
  }
  .legend i.restart {
    background: var(--restart);
  }
  .legend i.updates {
    background: var(--updates);
  }
  .legend i.ok {
    background: var(--ok);
  }
  .legend i.pending {
    background: var(--loading);
  }
  .issues {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .issues li {
    display: grid;
    grid-template-columns: 0.6rem minmax(3.5rem, 6rem) minmax(0, 1fr) auto;
    gap: 0.6rem;
    align-items: center;
    padding: 0.4rem 0;
    border-top: 1px solid var(--border);
    font-size: 0.9rem;
  }
  .issues li:first-child {
    border-top: 0;
  }
  .dot {
    width: 0.6rem;
    height: 0.6rem;
    border-radius: 50%;
    background: var(--updates);
  }
  .dot.down {
    background: var(--down);
  }
  .dot.warn {
    background: var(--restart);
  }
  .calm {
    margin: 0;
    color: var(--ok);
  }
  .limits {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    margin: 0.5rem 0 0.8rem;
    padding: 0.6rem 0.8rem 0.7rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }
  .limits label {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.4rem;
  }
  .limits input {
    width: 4.2rem;
    padding: 0.3rem 0.5rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }
  .toggle {
    font-size: 0.82rem;
  }
  .paused {
    color: var(--muted);
  }
  .g.out {
    opacity: 0.62;
  }
  .badge-out {
    align-self: flex-start;
    margin-top: 0.15rem;
    padding: 0 0.5rem;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: 0.72rem;
    font-weight: 600;
  }
  .groups {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    margin: 0 0 0.5rem;
  }
  .fixall,
  .fix {
    padding: 0.2rem 0.7rem;
    border-radius: 999px;
    border: 1px solid var(--accent);
    background: transparent;
    color: var(--accent);
    font: inherit;
    font-size: 0.82rem;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  .fixall {
    background: var(--accent);
    color: var(--accent-text);
  }
  .fix:hover:not(:disabled),
  .fixall:hover:not(:disabled) {
    filter: brightness(1.1);
  }
  .fix:disabled,
  .fixall:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .actionbar {
    position: sticky;
    bottom: 0.4rem;
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
    padding: 0.6rem 0.8rem;
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
    box-shadow: var(--shadow);
    z-index: 2;
  }
  .actionbar .count {
    margin-right: auto;
    font-size: 0.9rem;
  }
  .pace > summary {
    cursor: pointer;
    font-weight: 600;
    font-size: 0.9rem;
    margin: 0.6rem 0 0;
  }
</style>

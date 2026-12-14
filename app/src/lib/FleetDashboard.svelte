<script lang="ts">
  import RecentChanges from './RecentChanges.svelte';
  import { onMount } from 'svelte';
  import { accountsBook, rulesAll } from './api.ts';
  import { agents } from './agents.svelte.ts';
  import { bulk } from './bulk.svelte.ts';
  import type { Item, Run } from './bulkrun.ts';
  import { limitsProblem } from './bulkrun.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { copyDialog } from './copydialog.svelte.ts';
  import { serviceDialog } from './servicedialog.svelte.ts';
  import { viewFor } from './daemon.svelte.ts';
  import { type BusyItem, type BulkFacts, type BulkKind, type DaemonFreshness, DEFAULT_RULES, bulkEligibility, busyReport, busySentence, daemonFreshness, validAccountName, fleetIssues, fleetTotals, issueGroups, setupSteps, ago, fullestDisk, gaugeTone, levelOf, rebootSteps, restartNeeded, shutsVmsDown, summarize, upFor } from './derive.ts';
  import type { TabId } from './derive.ts';
  import AgentsPanel from './AgentsPanel.svelte';
  import NetFleetBar from './NetFleetBar.svelte';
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
    onnettest,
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
    onnettest: () => void;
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
      const verdict = view.availability === 'ready' ? (view.verdict?.doc.restart ?? null) : null;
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
        vmsRunning: status?.vms.filter((v) => /^running/i.test(v.state)).length ?? 0,
        shutsVms: shutsVmsDown(view.policy?.policy ?? null),
        thermalBlock: status?.thermal?.reboot_blocker ?? null,
        thermalCaution: status?.thermal?.caution ?? null,
        jobRunning: !!view.status?.running,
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
  /** Hosts that run a fan controller at all (the tile is for them; a host without one is not a fault). */
  const thermalWatched = $derived(rows.filter((r) => r.status?.ok && r.status.thermal && r.status.thermal.state !== 'not_installed').length);
  const sudoReady = $derived(rows.filter((r) => !r.host.local && r.sudo?.has_password).length);
  const remoteCount = $derived(rows.filter((r) => !r.host.local).length);

  // ---- selection ----
  let sel = $state<Record<string, boolean>>({});
  /** Which rows show their details (everything the narrower table layouts leave out). */
  let more = $state<Record<string, boolean>>({});
  const chosen = $derived(rows.filter((r) => sel[r.host.id]));
  const allOn = $derived(rows.length > 0 && rows.every((r) => sel[r.host.id]));
  function selectWhere(pred: (r: (typeof rows)[number]) => boolean) {
    sel = Object.fromEntries(rows.filter(pred).map((r) => [r.host.id, true]));
  }

  // ---- bulk actions ----
  let confirming = $state<BulkKind | null>(null);
  let limits = $state({ maxParallel: 1, stopAfter: 1, backMinutes: 15, canary: 0 });
  // The account for first installs in a daemon run. Nothing is preselected; updates keep each server's own account.
  let bulkAcct = $state<'' | 'existing' | 'create'>('');
  let bulkName = $state('overseer');

  function ask(kind: BulkKind) {
    limits = { ...bulk.limitsFor(kind) };
    bulkAcct = '';
    confirming = kind;
  }

  /** Select what a run did not get through and ask again; eligibility is checked afresh, so a server that is fine now is included. */
  function retry(run: Run, hosts: string[]) {
    if (working) return;
    if (run.kind === 'service') {
      // A service run reads each unit again and previews it from scratch, like the settings copy.
      const original = run.undoOf ? bulk.history.find((h) => h.id === run.undoOf) : undefined;
      if (original) serviceDialog.undo(original, hosts);
      else serviceDialog.retry(run, hosts);
      return;
    }
    if (run.kind === 'settings') {
      // A settings run is read and previewed again from scratch: a server that moved on shows its new state.
      const original = run.undoOf ? bulk.history.find((h) => h.id === run.undoOf) : undefined;
      if (original) copyDialog.undo(original, hosts);
      else copyDialog.copy(run.source ?? null, hosts, false);
      return;
    }
    sel = Object.fromEntries(hosts.filter((h) => rows.some((r) => r.host.id === h)).map((h) => [h, true]));
    ask(run.kind);
  }

  const KIND_TITLE: Record<BulkKind, string> = { daemon: 'Install or update the daemon', updates: 'Install updates', reboot: 'Restart', shutdown: 'Shut down', settings: 'Copy update settings', service: 'Change a service' };

  const plan = $derived(confirming ? chosen.map((r) => ({ r, e: bulkEligibility(confirming!, r.facts) })) : []);
  const doing = $derived(plan.filter((p) => p.e.ok));
  const skipped = $derived(plan.filter((p) => !p.e.ok));
  const typed = $derived(`${confirming === 'shutdown' ? 'shut down' : 'restart'} ${doing.length} server${doing.length === 1 ? '' : 's'}`);
  const vmNote = $derived(confirming === 'reboot' || confirming === 'shutdown' ? doing.filter((p) => shutsVmsDown(p.r.view.policy?.policy ?? null)).length : 0);
  const freshCount = $derived(confirming === 'daemon' ? doing.filter((p) => p.r.freshness === 'missing').length : 0);
  const accountProblem = $derived(
    freshCount === 0 ? '' : bulkAcct === '' ? 'Choose the account the new installs run as.' : bulkAcct === 'create' && !validAccountName(bulkName.trim()) ? 'That is not a usable account name.' : '',
  );
  const paceProblem = $derived(confirming ? limitsProblem({ ...limits, backMinutes: confirming === 'reboot' ? limits.backMinutes : undefined }) : '');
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
        account: r.freshness !== 'missing' ? undefined : bulkAcct === 'existing' ? { mode: 'existing', user: r.host.user } : bulkAcct === 'create' ? { mode: 'create', name: bulkName.trim() } : undefined,
        daemonHost: r.facts.daemonHost,
        uptimeBefore: r.status?.facts?.uptime_since ?? '',
      },
    }));
    void bulk.saveLimits(kind, chosenLimits.maxParallel, chosenLimits.stopAfter, chosenLimits.canary);
    bulk.start(kind, items, chosenLimits, onprobe);
  }

  /** Put back what a run changed: a settings copy or a service run, each in its own dialog. */
  const undoRun = (r: Run) => (r.kind === 'service' ? serviceDialog.undo(r) : copyDialog.undo(r));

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
  const steps = $derived(setupSteps({ remote: remoteCount, withPassword: sudoReady, daemonsInstalled: rows.filter((r) => !r.host.local && (r.freshness === 'current' || r.freshness === 'outdated')).length, daemonsMissing: rows.filter((r) => !r.host.local && r.freshness === 'missing').length, bundleSignature }));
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
  // Things that need a person (urgent or worth attention) are counted and listed apart from notes, so the number in the
  // heading, the sentence at the top and the list always agree.
  const needs = $derived(issues.filter((i) => i.tone !== 'info'));
  const notes = $derived(issues.filter((i) => i.tone === 'info'));
  const shownNeeds = $derived(allIssues ? needs : needs.slice(0, 6));
  const shownNotes = $derived(allIssues ? notes : notes.slice(0, 6));
  const hiddenIssues = $derived(needs.length - shownNeeds.length + notes.length - shownNotes.length);
  const newest = $derived(Math.max(0, ...rows.map((r) => r.status?.checked_at ?? 0)));
  const headline = $derived(totals.hosts === 0 ? 'No servers yet.' : needs.length === 0 ? 'Everything is in order.' : `${needs.length} ${needs.length === 1 ? 'thing needs' : 'things need'} your attention.`);
</script>

<div class="fleet-page">
  <header class="fleet-top">
    <div>
      <h2 class="fleet-h2">Fleet</h2>
      <p class="fleet-lead">{headline}{newest ? ` Last checked ${ago(newest, now)}.` : ''}</p>
    </div>
    <div class="fleet-head-actions">
      <button class="btn btn-secondary" onclick={onrefresh} disabled={refreshing}>{refreshing ? 'Checking…' : 'Check all now'}</button>
      <button class="btn btn-secondary" onclick={onaccounts}>Accounts…</button>
    </div>
  </header>

  <NetFleetBar {hosts} {statuses} {now} onopen={onnettest} />

  {#if showSetup}
    <SetupChecklist {steps} oncta={setupAction} ondismiss={() => { setupHidden = true; setPref('setup.hidden', '1'); }} />
  {/if}

  <section class="fleet-overview" aria-label="Fleet overview">
    <div class="card fleet-panel">
      <h3 class="eyebrow">Fleet health</h3>
      {#if SEGMENTS.length}
        <div class="fleet-status-bar" role="img" aria-label={SEGMENTS.map((s) => `${s.n} ${s.label}`).join(', ')}>
          {#each SEGMENTS as s (s.key)}<span class="fleet-seg tone-{s.key}" style:--n={s.n} title="{s.n} {s.label}"></span>{/each}
        </div>
        <ul class="fleet-legend">
          {#each SEGMENTS as s (s.key)}<li><i class="tone-{s.key}"></i><b>{s.n}</b> {s.label}</li>{/each}
        </ul>
      {:else}
        <p class="muted">No servers yet.</p>
      {/if}
      <section class="fleet-tiles" aria-label="Fleet summary">
        <div class="fleet-tile" class:fleet-warn={totals.updates > 0}>
          <span class="fleet-n">{totals.updates}</span>
          <span class="fleet-l">updates waiting{totals.security ? ` · ${totals.security} security` : ''}</span>
        </div>
        <div class="fleet-tile" class:fleet-warn={totals.needRestart > 0}>
          <span class="fleet-n">{totals.needRestart}</span>
          <span class="fleet-l">{totals.needRestart === 1 ? 'needs' : 'need'} a restart</span>
        </div>
        {#if totals.thermalAlerts + totals.thermalUnwatched > 0 || thermalWatched > 0}
          <div class="fleet-tile" class:fleet-warn={totals.thermalAlerts + totals.thermalUnwatched > 0}>
            <span class="fleet-n">{totals.thermalAlerts + totals.thermalUnwatched}<small>/{thermalWatched}</small></span>
            <span class="fleet-l">{thermalWatched === 1 ? 'fan controller needs' : 'fan controllers need'} a look{totals.thermalAlerts ? ` · ${totals.thermalAlerts} cooling alert${totals.thermalAlerts === 1 ? '' : 's'}` : ''}{totals.thermalUnwatched ? ` · ${totals.thermalUnwatched} not reporting` : ''}</span>
          </div>
        {/if}
        <div class="fleet-tile" class:fleet-warn={totals.daemonsOutdated + totals.daemonsMissing > 0}>
          <span class="fleet-n">{totals.daemonsCurrent}<small>/{remoteCount}</small></span>
          <span class="fleet-l">daemons current{totals.daemonsOutdated ? ` · ${totals.daemonsOutdated} to update` : ''}{totals.daemonsMissing ? ` · ${totals.daemonsMissing} missing` : ''}</span>
        </div>
        <div class="fleet-tile" class:fleet-warn={sudoReady < remoteCount}>
          <span class="fleet-n">{sudoReady}<small>/{remoteCount}</small></span>
          <span class="fleet-l">with a saved sudo password</span>
        </div>
      </section>
    </div>

    <div class="card fleet-panel">
      <h3 class="eyebrow">Needs you {#if needs.length}<span class="muted">· {needs.length}</span>{/if}</h3>
      {#if needs.length === 0}
        <p class="fleet-calm"><span aria-hidden="true">✓</span> Nothing needs a person right now.</p>
      {:else if groups.length}
        <p class="fleet-groups">
          {#each groups as g (g.kind)}<button class="btn" disabled={working} onclick={() => fix(g.kind, g.hosts)}>{g.label}</button>{/each}
        </p>
      {/if}
      {#snippet issueList(list: typeof issues, label: string)}
        <ul class="fleet-issues" aria-label={label}>
          {#each list as i, n (i.host + i.text + n)}
            <li>
              <span class="dot tone-{i.tone}" aria-hidden="true"></span>
              <button class="btn-link" onclick={() => onselect(i.host, i.go)}>{i.name}</button>
              <span>{i.text}<span class="sr"> {i.tone === 'down' ? 'Urgent' : i.tone === 'warn' ? 'Needs attention' : 'For information'}</span></span>
              {#if i.act}
                <button class="btn" disabled={working} onclick={() => fix(i.act!.kind, [i.host])}>{i.act.label}<span class="sr"> on {i.name}</span></button>
              {:else}
                <button class="btn-link btn-sm" onclick={() => onselect(i.host, i.go)}>Open<span class="sr"> {i.name}</span></button>
              {/if}
            </li>
          {/each}
        </ul>
      {/snippet}
      {#if shownNeeds.length}{@render issueList(shownNeeds, 'Things that need you')}{/if}
      {#if shownNotes.length}
        <h4 class="eyebrow fleet-subhead">For information <span class="muted">· {notes.length}</span></h4>
        {@render issueList(shownNotes, 'Notes')}
      {/if}
      {#if hiddenIssues > 0 || allIssues}<button class="btn-link btn-sm" aria-expanded={allIssues} onclick={() => (allIssues = !allIssues)}>{allIssues ? 'Show fewer' : `Show ${hiddenIssues} more`}</button>{/if}
    </div>
  </section>

  <RunPanel part="active" onselect={(id) => onselect(id)} onretry={retry} onundo={undoRun} />

  <AgentsPanel {hosts} {now} onselect={(id) => onselect(id)} />
  <RecentChanges {hosts} {now} {onselect} />

  <div class="fleet-pick" role="group" aria-label="Select servers to act on together">
    <span class="muted small">Select</span>
    <button class="chip-btn" onclick={() => selectWhere((r) => !r.excluded)}>All</button>
    <button class="chip-btn" onclick={() => selectWhere((r) => r.facts.updates > 0 && !r.excluded)}>With updates</button>
    <button class="chip-btn" onclick={() => selectWhere((r) => r.restart === 'reboot' && !r.excluded)}>Needing a restart</button>
    <button class="chip-btn" onclick={() => selectWhere((r) => r.freshness === 'outdated')}>Old daemon</button>
    {#if chosen.length}<button class="chip-btn" onclick={() => (sel = {})}>None</button>{/if}
    {#if !chosen.length}<span class="muted small">or tick servers below to act on several at once</span>{/if}
  </div>

  <div class="fleet-grid" role="table" aria-label="Servers">
    <div class="fleet-g fleet-head" role="row">
      <span role="columnheader"><input class="fleet-input" type="checkbox" aria-label="Select all servers" checked={allOn} onchange={(e) => selectWhere(() => e.currentTarget.checked)} /></span>
      <span role="columnheader">Server</span>
      <span role="columnheader">Health</span>
      <span role="columnheader">Daemon</span>
      <span class="fleet-c-up" role="columnheader">Up for</span>
      <span class="fleet-c-load" role="columnheader" title={LOAD_NOTE}>Load</span>
      <span role="columnheader">Disk</span>
      <span class="fleet-c-mem" role="columnheader">Memory</span>
      <span role="columnheader">Needs</span>
      <span class="fleet-c-acct" role="columnheader">sudo account</span>
      <span role="columnheader">In bulk</span>
    </div>
    {#each rows as r (r.host.id)}
      <div class="fleet-g" role="row" class:fleet-picked={sel[r.host.id]} class:fleet-out={r.excluded}>
        <span role="cell"><input class="fleet-input" type="checkbox" aria-label="Select {r.host.name}" bind:checked={sel[r.host.id]} /></span>
        <span class="flex-col" role="cell">
          <button class="btn-link fleet-name" onclick={() => onselect(r.host.id)}>{r.host.name}</button>
          <span class="muted small">{r.host.local ? 'this device' : `${r.host.role ? `${r.host.role} · ` : ''}${r.host.addresses.find((a) => a.enabled)?.addr ?? ''}`}</span>
          {#if r.excluded}<span class="badge fleet-badge-out">left out of bulk actions</span>{/if}
          <button class="btn-link small fleet-more" aria-expanded={!!more[r.host.id]} aria-controls="fleet-more-{r.host.id}" onclick={() => (more[r.host.id] = !more[r.host.id])}>{more[r.host.id] ? 'Hide details' : 'Details'}<span class="sr"> for {r.host.name}</span></button>
        </span>
        <span role="cell"><StatusPill level={r.level} /></span>
        <span class="flex-col fleet-dmn" role="cell">
          {#if r.host.local}
            <span class="muted">–</span>
          {:else}
            <span class="fleet-fresh fleet-{r.freshness}">{FRESH_TEXT[r.freshness]}</span>
            <span class="muted small">{r.view.status ? `v${r.view.status.daemon_version}` : ''}{r.freshness === 'outdated' && bundleVersion ? ` → v${bundleVersion}` : ''}{r.view.status?.running ? ' · job running' : ''}</span>
          {/if}
        </span>
        <span class="fleet-c-up" role="cell">{r.up || '–'}</span>
        <span class="fleet-c-load" role="cell" title={LOAD_NOTE}>
          {#if r.load1 !== null}
            <span class:fleet-hot={r.cores && r.load1 / r.cores >= 0.8}>{r.load1.toFixed(1)}</span>{#if r.cores}<span class="muted small"> / {r.cores}</span>{/if}
          {:else}–{/if}
        </span>
        <span role="cell" title={r.diskMount ? `Fullest disk: ${r.diskMount}` : undefined}>
          {#if r.disk !== null}
            <span class="gauge fleet-bar" role="meter" aria-label="Fullest disk used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={r.disk}><span class="gauge-fill tone-{gaugeTone(r.disk)}" style:--pct={r.disk}></span></span>
            <span class="small">{r.disk}%</span>
          {:else}–{/if}
        </span>
        <span class="fleet-c-mem" role="cell">
          {#if r.mem !== null}
            <span class="gauge fleet-bar" role="meter" aria-label="Memory used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={r.mem}><span class="gauge-fill tone-{gaugeTone(r.mem)}" style:--pct={r.mem}></span></span>
            <span class="small">{r.mem}%</span>
          {:else}–{/if}
        </span>
        <span class="fleet-needs" role="cell">
          {#if !r.status}
            <span class="muted">…</span>
          {:else if !r.status.ok}
            <span class="badge tone-down">Unreachable</span>
          {:else}
            {#if r.restart === 'reboot'}<span class="badge tone-restart">Restart</span>{/if}
            {#if r.facts.updates}<span class="badge tone-updates">{r.facts.updates} update{r.facts.updates === 1 ? '' : 's'}</span>{/if}
            {#if r.report.items.length}<span class="badge tone-busy" title={busySentence(r.report.items)}>Busy · {r.report.items.length}</span>{/if}
            {#if r.restart !== 'reboot' && !r.facts.updates && !r.report.items.length}<span class="muted">Nothing</span>{/if}
          {/if}
        </span>
        <span class="fleet-c-acct" role="cell">
          {#if r.host.local}<span class="muted">–</span>
          {:else if r.sudo}<span class:fleet-warn={!r.sudo.has_password} title={r.sudo.has_password ? 'Password saved in the keyring' : 'No password saved'}>{r.sudo.label}{r.sudo.has_password ? ' ✓' : ' (no password)'}</span>
          {:else}<button class="btn-link btn-sm" onclick={onaccounts}>Choose…</button>{/if}
        </span>
        <span role="cell">
          {#if r.host.local}<span class="muted">–</span>
          {:else}<button class="btn-link fleet-toggle" title={r.excluded ? 'Include this server in bulk updates, restarts and shutdowns again' : 'Leave this server out of bulk updates, restarts and shutdowns (it stays listed and monitored)'} onclick={() => bulk.setExcluded(r.host.id, !r.excluded)}>{r.excluded ? 'Include' : 'Leave out'}</button>{/if}
        </span>
      </div>
      {#if more[r.host.id]}
        <div class="fleet-detail" role="row" id="fleet-more-{r.host.id}">
          <div role="cell"><dl class="fleet-facts">
            <div><dt>Up for</dt><dd>{r.up || 'Not reported'}</dd></div>
            <div><dt>Load</dt><dd>{r.load1 === null ? 'Not reported' : `${r.load1.toFixed(1)}${r.cores ? ` on ${r.cores} ${r.cores === 1 ? 'core' : 'cores'}` : ''}`}</dd></div>
            <div><dt>Memory used</dt><dd>{r.mem !== null ? `${r.mem}%` : 'Not reported'}</dd></div>
            <div><dt>Fullest disk</dt><dd>{r.disk !== null ? `${r.disk}%${r.diskMount ? ` (${r.diskMount})` : ''}` : 'Not reported'}</dd></div>
            <div><dt>Daemon</dt><dd>{r.host.local ? 'Not used on this device' : `${FRESH_TEXT[r.freshness]}${r.view.status ? `, v${r.view.status.daemon_version}` : ''}`}</dd></div>
            <div><dt>sudo account</dt><dd>{#if r.host.local}Not used on this device{:else if r.sudo}{r.sudo.label}, {r.sudo.has_password ? 'password saved' : 'no password saved'}{:else}Not chosen yet{/if}</dd></div>
          </dl></div>
        </div>
      {/if}
    {/each}
  </div>

  <RunPanel part="history" onselect={(id) => onselect(id)} onretry={retry} onundo={undoRun} />

  {#if chosen.length}
    <div class="fleet-actionbar" role="region" aria-label="Actions on {chosen.length} selected">
      <span class="fleet-count"><b>{chosen.length}</b> selected</span>
      <button class="btn" disabled={working} onclick={() => ask('updates')}>Install updates</button>
      <button class="btn btn-warn" disabled={working} onclick={() => ask('reboot')}>Restart…</button>
      <button class="btn btn-warn" disabled={working} onclick={() => ask('shutdown')}>Shut down…</button>
      <button class="btn btn-secondary" disabled={working} onclick={() => ask('daemon')}>Daemon…</button>
      <button class="btn btn-secondary" disabled={working} onclick={() => copyDialog.copy(null, chosen.map((r) => r.host.id), false)}>Copy update settings…</button>
      <button class="btn btn-secondary" disabled={working} onclick={() => serviceDialog.open({ targets: chosen.map((r) => r.host.id) })}>Change a service…</button>
      <button class="btn btn-secondary" onclick={() => (sel = {})}>Clear</button>
    </div>
  {/if}
</div>

<ConfirmDialog
  open={confirming !== null}
  title={confirming ? KIND_TITLE[confirming] : ''}
  confirmLabel={confirming === 'daemon' || confirming === 'updates' ? `Install on ${doing.length}` : confirming === 'shutdown' ? `Shut down ${doing.length}` : `Restart ${doing.length}`}
  danger={confirming === 'reboot' || confirming === 'shutdown'}
  typeToConfirm={(confirming === 'reboot' || confirming === 'shutdown') && doing.length ? typed : ''}
  blockedReason={doing.length === 0 ? 'None of the selected servers can take part. See why below.' : accountProblem || paceProblem}
  onconfirm={execute}
  oncancel={() => (confirming = null)}
>
  {#if confirming === 'daemon'}
    <p>Installs the daemon this app carries{bundleVersion ? ` (v${bundleVersion})` : ''} on each server below, using the sudo password saved for it: a new install where it is missing, an update where it is old. Existing files are replaced and the daemon restarts; nothing else changes, and each server's policy and tasks are kept. An update keeps the account each server already runs it as.</p>
    {#if freshCount > 0}
      <fieldset class="fleet-acct">
        <legend>Account for the {freshCount} new install{freshCount === 1 ? '' : 's'}</legend>
        <label><input class="fleet-input" type="radio" bind:group={bulkAcct} value="existing" /> Run as the account the app signs in with on each server <span class="muted">(nothing is created)</span></label>
        <label><input class="fleet-input" type="radio" bind:group={bulkAcct} value="create" /> Create a dedicated service account named
          <input class="fleet-input fleet-acctname" bind:value={bulkName} disabled={bulkAcct !== 'create'} maxlength="32" spellcheck="false" aria-label="Service account name" /></label>
        <p class="muted small">Neither is preselected. A created account is a system account with no login and no home, and its group has the same name. An existing account is never changed.</p>
      </fieldset>
    {/if}
    {#if bundleSignature}<p class="{bundleSignature === 'valid' ? 'fleet-okline small' : 'fleet-warnline small'}">Bundle signature: {bundleSignature === 'valid' ? 'signed by your pinned release key ✓' : bundleSignature}.</p>{/if}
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
    <details class="fleet-pace" open={together}>
      <summary>Pace and safety: {doing.length > 1 ? `${limits.maxParallel} at a time · ${limits.stopAfter ? `stops after ${limits.stopAfter} failure${limits.stopAfter === 1 ? '' : 's'}` : 'never stops early'}${limits.canary ? ` · ${limits.canary} canary first` : ''}` : `waits up to ${limits.backMinutes} min`}<span class="muted small"> · change</span></summary>
      <fieldset class="fleet-limits">
        {#if doing.length > 1}
          <label>Work on up to <input class="fleet-input" type="number" min="1" max="8" bind:value={limits.maxParallel} aria-label="Servers at a time" /> server{limits.maxParallel === 1 ? '' : 's'} at a time</label>
          <label>Stop starting new servers after <input class="fleet-input" type="number" min="0" max="50" bind:value={limits.stopAfter} aria-label="Failures before stopping" /> failure{limits.stopAfter === 1 ? '' : 's'} <span class="muted small">(0 = never)</span></label>
          <label>Start with <input class="fleet-input" type="number" min="0" max="3" bind:value={limits.canary} aria-label="Servers to try first" /> server{limits.canary === 1 ? '' : 's'} first, and carry on only if {limits.canary === 1 ? 'it succeeds' : 'they all succeed'} <span class="muted small">(0 = no canary)</span></label>
        {/if}
        {#if confirming === 'reboot'}
          <label>Wait up to <input class="fleet-input" type="number" min="1" max="120" bind:value={limits.backMinutes} aria-label="Minutes to wait for a server to come back" /> minutes for each server to come back</label>
        {/if}
        {#if together}<p class="fleet-warnline small">More than one at a time can take several servers offline together. One at a time is the safe default.</p>{/if}
        <p class="muted small">Servers already under way are never interrupted by the failure limit or by Stop; they are left to finish. Your choice is remembered for next time.</p>
      </fieldset>
    </details>
  {/if}

  {#if doing.length}
    <p class="fleet-lbl">Will run on {doing.length}:</p>
    <ul>
      {#each doing as p (p.r.host.id)}
        <li>
          <b>{p.r.host.name}</b> <span class="muted">{p.e.reason}</span>
          {#if (confirming === 'reboot' || confirming === 'shutdown') && p.r.view.policy}
            <br /><span class="muted small">{rebootSteps(p.r.view.policy.policy).filter((s) => confirming === 'reboot' || s.phase === 'before').map((s) => (s.phase === 'reboot' && confirming === 'shutdown' ? 'Power off' : s.text)).join(' → ')}</span>
          {/if}
          {#if p.e.warning}<br /><span class="fleet-warnline small">{p.e.warning}</span>{/if}
          {#if (confirming === 'reboot' || confirming === 'shutdown') && p.r.report.items.length}<br /><span class="fleet-warnline small">Busy: {busySentence(p.r.report.items)}</span>{/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if skipped.length}
    <p class="fleet-lbl">Skipped ({skipped.length}):</p>
    <ul>{#each skipped as p (p.r.host.id)}<li><b>{p.r.host.name}</b> <span class="muted">{p.e.reason}</span></li>{/each}</ul>
  {/if}
</ConfirmDialog>

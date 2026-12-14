<script lang="ts">
  import BusyCard from './BusyCard.svelte';
  import AccountDialog from './AccountDialog.svelte';
  import Spark from './Spark.svelte';
  import { changeNote, loadSamples } from './trends.ts';
  import type { Sample } from './trends.ts';
  import { accountText, ago, bytesText, errorHint, fullestDisk, gaugeTone, percent, thermalRows, upFor } from './derive.ts';
  import type { BusyReport } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import type { Attention, TabId } from './derive.ts';
  import type { BusyRules, Host, HostStatus } from './types.ts';

  let {
    host,
    status,
    view,
    items,
    busy,
    rules,
    vmsHandled = false,
    now,
    goto,
    oninstall,
    onuninstall,
    onrules,
  }: {
    host: Host;
    status: HostStatus | undefined;
    view: HostDaemon;
    items: Attention[];
    busy: BusyReport;
    rules: BusyRules;
    vmsHandled?: boolean;
    now: number;
    goto: (tab: TabId) => void;
    oninstall: () => void;
    onuninstall: () => void;
    onrules: () => void;
  } = $props();

  const acct = $derived(accountText(view.status?.account));
  let accountOpen = $state(false);
  const facts = $derived(status?.facts ?? null);
  const tasks = $derived(items.filter((i) => !i.quiet));
  const notes = $derived(items.filter((i) => i.quiet));

  // Read again after each probe (the backend records the sample as it probes).
  let samples = $state<Sample[]>([]);
  $effect(() => {
    const id = host.id;
    void status?.checked_at;
    let live = true;
    void loadSamples(id).then((s) => {
      if (live) samples = s;
    });
    return () => {
      live = false;
    };
  });
  const trend = (k: 'disk' | 'mem' | 'load') => changeNote(samples, k, now / 1000);
  const disks = $derived(status?.disks ?? []);
  const rootOnly = $derived(disks.length === 0 ? percent(facts?.root_used) : null);
  const fullest = $derived(fullestDisk(status) ?? { percent: 0, mount: '/' });
  let allDisks = $state(false);
  const shownDisks = $derived(allDisks ? disks : disks.slice(0, 4));
  const loadPct = $derived.by(() => {
    const l = Number.parseFloat(facts?.load ?? '');
    return facts?.cores && Number.isFinite(l) ? Math.min(100, Math.round((l / facts.cores) * 100)) : null;
  });
  const memUsed = $derived(facts && facts.mem_total_mb && facts.mem_avail_mb != null ? Math.round(((facts.mem_total_mb - facts.mem_avail_mb) / facts.mem_total_mb) * 100) : null);
  const gb = (mb: number) => (mb / 1024).toFixed(1);
  const up = $derived(facts?.uptime_since ? upFor(facts.uptime_since, now) : '');
  const kernelNote = $derived(facts && facts.newest_kernel && facts.newest_kernel !== facts.kernel ? facts.newest_kernel : '');

  const GLYPH: Record<string, string> = { unreachable: '!', disk: '!', reboot: '↻', restart: '↻', failed: '✕', updates: '↑', daemon: '+', held: 'ǁ', running: '▶', autoupdates: 'i' };

  function act(a: Attention) {
    if (a.go === 'install') oninstall();
    else if (a.go) goto(a.go);
  }
</script>

{#if status === undefined}
  <p class="muted text-md" role="status">Checking this host…</p>
{:else if !host.monitor && !status.ok && status.checked_at === 0}
  <p class="muted text-md">Status checks are off for this host. Press Refresh to read it once, or turn them on in the Connection tab.</p>
{:else}
  <div class="ov-frame">
  <div class="ov-overview">
    <div class="ov-main">
      {#if status.ok}<BusyCard report={busy} {rules} {vmsHandled} {onrules} />{/if}

      <section class="ov-sec" aria-labelledby="steps-h">
        <h3 class="eyebrow" id="steps-h">{tasks.length ? 'Next steps' : 'Status'}</h3>
        {#if tasks.length === 0}
          {#if status.ok}
            <div class="ov-clear">
              <span class="ov-glyph tone-ok" aria-hidden="true">✓</span>
              <div>
                <p class="ov-title">Everything is up to date.</p>
                <p class="ov-sub">Nothing on {host.name} needs doing right now.</p>
              </div>
            </div>
          {/if}
        {:else}
          <ul class="ov-steps">
            {#each tasks as a, n (a.id)}
              <li class="tone-{a.tone}">
                <span class="ov-glyph tone-{a.tone}" aria-hidden="true">{GLYPH[a.id] ?? '•'}</span>
                <div class="ov-what">
                  <p class="ov-title">{a.text}</p>
                  {#if a.detail}<p class="ov-sub">{a.detail}</p>{/if}
                </div>
                {#if a.go}<button class="btn" class:btn-secondary={n > 0} onclick={() => act(a)}>{a.cta}</button>{/if}
              </li>
            {/each}
          </ul>
        {/if}

        {#each notes as a (a.id)}
          <p class="ov-note"><span class="ov-glyph ov-glyph-sm tone-muted" aria-hidden="true">{GLYPH[a.id] ?? 'i'}</span> {a.text} {a.detail ?? ''} {#if a.go}<button class="btn-link ov-link" onclick={() => act(a)}>{a.cta}</button>{/if}</p>
        {/each}
      </section>

      {#if !status.ok}
        <section class="ov-sec" aria-labelledby="why-h" role="alert">
          <h3 class="eyebrow" id="why-h">What went wrong</h3>
          {#if errorHint(status.error_kind)}<p class="ov-hint">{errorHint(status.error_kind)}</p>{/if}
          <p class="ov-tech">{status.error}</p>
        </section>
      {/if}
    </div>

    {#if status.ok && facts}
      <aside class="ov-aside" aria-label="This host">
        <section class="card" aria-labelledby="health-h">
          <h3 class="eyebrow" id="health-h">Health</h3>
          {#if memUsed !== null && facts.mem_total_mb && facts.mem_avail_mb != null}
            <div class="ov-gauge" role="meter" aria-label="Memory used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={memUsed}>
              <div class="ov-head"><span>Memory</span><b>{gb(facts.mem_total_mb - facts.mem_avail_mb)} of {gb(facts.mem_total_mb)} GB</b></div>
              <div class="gauge"><div class="gauge-fill tone-{gaugeTone(memUsed)}" style:--pct={memUsed}></div></div>
              {#if trend('mem')}<Spark values={samples.map((s) => s.mem)} tone={gaugeTone(memUsed) === 'ok' ? 'ok' : gaugeTone(memUsed)} label="Memory over time: {trend('mem')}" /><p class="ov-trend">{trend('mem')}</p>{/if}
            </div>
          {/if}
          {#if loadPct !== null}
            <div class="ov-gauge" role="meter" aria-label="Load per core" aria-valuemin="0" aria-valuemax="100" aria-valuenow={loadPct}>
              <div class="ov-head"><span>CPU load</span><b title="1, 5 and 15 minute averages">{facts.load.split(' ')[0]} on {facts.cores} cores</b></div>
              <div class="gauge"><div class="gauge-fill tone-{gaugeTone(loadPct)}" style:--pct={loadPct}></div></div>
              {#if trend('load')}<Spark values={samples.map((s) => s.load)} tone={gaugeTone(loadPct) === 'ok' ? 'ok' : gaugeTone(loadPct)} label="Load over time: {trend('load')}" /><p class="ov-trend">{trend('load')}</p>{/if}
            </div>
          {/if}
          {#if up}<p class="ov-uptime"><span>Up for</span> <b>{up}</b></p>{/if}
        </section>

        {#if status.thermal && status.thermal.state !== 'not_installed'}
          {@const t = status.thermal}
          <section class="card" aria-labelledby="cooling-h">
            <h3 class="eyebrow" id="cooling-h">Cooling</h3>
            <p class="ov-cool ov-{t.state}" role={t.state === 'alarm' ? 'alert' : 'status'}><span class="ov-glyph ov-glyph-sm tone-muted" aria-hidden="true">{t.state === 'ok' ? '✓' : t.state === 'alarm' ? '✕' : '!'}</span> {t.headline}</p>
            {#each thermalRows(t) as r (r.label)}
              <div class="ov-head"><span>{r.label}</span><b>{r.value}</b></div>
            {/each}
            {#each t.detail as d (d)}<p class="ov-trend">{d}</p>{/each}
            {#if t.caution}<p class="ov-note">{t.caution}</p>{/if}
            <p class="ov-trend">Read only: Server Overseer never changes fan settings. {t.age_secs !== null ? `Last reading ${t.age_secs < 90 ? `${t.age_secs} s` : `${Math.round(t.age_secs / 60)} min`} ago.` : ''}</p>
          </section>
        {/if}

        <section class="card" aria-labelledby="disks-h">
          <h3 class="eyebrow" id="disks-h">Disks {#if disks.length}<span class="badge badge-count">{disks.length}</span>{/if}</h3>
          {#if rootOnly !== null}
            <div class="ov-gauge" role="meter" aria-label="Root disk used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={rootOnly}>
              <div class="ov-head"><span>/</span><b>{rootOnly}% used</b></div>
              <div class="gauge"><div class="gauge-fill tone-{gaugeTone(rootOnly)}" style:--pct={rootOnly}></div></div>
            </div>
          {:else if disks.length === 0}
            <p class="muted text-md">No local disks were reported.</p>
          {/if}
          {#each shownDisks as d (d.mount)}
            <div class="ov-gauge" role="meter" aria-label="{d.mount} used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={d.percent}>
              <div class="ov-head"><span class="ov-mount" title="{d.device} · {d.fstype}">{d.mount}</span><b>{bytesText(d.used_bytes)} of {bytesText(d.size_bytes)} · {d.percent}%</b></div>
              <div class="gauge"><div class="gauge-fill tone-{gaugeTone(d.percent)}" style:--pct={d.percent}></div></div>
            </div>
          {/each}
          {#if trend('disk')}
            <div class="ov-diskTrend"><Spark values={samples.map((s) => s.disk)} tone={fullest.percent >= 90 ? 'down' : fullest.percent >= 75 ? 'warn' : 'ok'} label="Fullest disk over time: {trend('disk')}" /><p class="ov-trend">Fullest disk {trend('disk')}</p></div>
          {/if}
          {#if disks.length > 4}
            <button class="btn-link ov-more" aria-expanded={allDisks} onclick={() => (allDisks = !allDisks)}>{allDisks ? 'Show fewer' : `Show ${disks.length - 4} more`}</button>
          {/if}
        </section>

        <section class="card" aria-labelledby="about-h">
          <h3 class="eyebrow" id="about-h">About</h3>
          <dl class="ov-lines">
            <dt class="ov-dt">System</dt><dd class="ov-dd">{facts.os || '–'}</dd>
            <dt class="ov-dt">Kernel</dt><dd class="ov-dd">{facts.kernel}{#if kernelNote}<span class="muted text-md"> (running; {kernelNote} is installed, restart to use it)</span>{/if}</dd>
            <dt class="ov-dt">Daemon</dt>
            <dd class="ov-dd">
              {#if view.availability === 'checking'}
                Looking…
              {:else if view.availability === 'ready'}
                <span class="dot tone-ok ov-dot" aria-hidden="true"></span>Running · v{view.status?.daemon_version}
                {#if !host.local}<button class="btn-link ov-link" onclick={oninstall} title="Run the installer again to update the daemon" aria-label="Update the daemon on {host.name}">Update…</button><button class="btn-link ov-link" onclick={onuninstall} aria-label="Uninstall the daemon from {host.name}">Uninstall…</button>{/if}
              {:else if view.availability === 'not_installed'}
                <span class="dot ov-dot" aria-hidden="true"></span>Not installed
                {#if !host.local}<button class="btn-link ov-link" onclick={oninstall} aria-label="Install the daemon on {host.name}">Install…</button>{/if}
              {:else}
                <span class="dot ov-dot" aria-hidden="true"></span>{view.availability === 'daemon_stopped' ? 'Not running' : view.availability === 'not_in_group' ? 'Account has no access' : 'Unreachable'}
                <button class="btn-link ov-link" onclick={() => view.refreshAll()}>Check again</button>
              {/if}
            </dd>
            {#if view.availability === 'ready' && acct}
              <dt class="ov-dt">Runs as</dt><dd class="ov-dd">{acct.who}<span class="muted text-md"> · {acct.origin}</span></dd>
              <dt class="ov-dt">Allowed to use it</dt><dd class="ov-dd">{acct.access}{#if view.status?.account}<button class="btn-link ov-link" onclick={() => (accountOpen = true)} title="Change who may use the daemon, or which account it runs as" aria-label="Change who may use the daemon on {host.name}">Change…</button>{/if}</dd>
            {/if}
            <dt class="ov-dt">Checked</dt><dd class="ov-dd">{ago(status.checked_at, now)}{status.via ? ` via ${status.via}` : ''}</dd>
          </dl>
          {#if view.availability !== 'ready' && view.availability !== 'not_installed' && view.availability !== 'checking' && view.problem}<p class="muted text-md">{view.problem}</p>{/if}
        </section>
      </aside>
    {/if}
  </div>
  </div>
{/if}

{#if accountOpen && view.status?.account}
  <AccountDialog {view} account={view.status.account} onclose={() => { accountOpen = false; void view.refreshAll(); }} />
{/if}

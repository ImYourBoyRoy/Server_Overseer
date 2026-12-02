<script lang="ts">
  import BusyCard from './BusyCard.svelte';
  import Spark from './Spark.svelte';
  import { changeNote, readSamples } from './trends.ts';
  import { ago, bytesText, errorHint, fullestDisk, gaugeTone, percent, upFor } from './derive.ts';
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

  const facts = $derived(status?.facts ?? null);
  const tasks = $derived(items.filter((i) => !i.quiet));
  const notes = $derived(items.filter((i) => i.quiet));

  const samples = $derived((void status?.checked_at, readSamples(host.id)));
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
  <p class="muted">Checking this host…</p>
{:else if !host.monitor && !status.ok && status.checked_at === 0}
  <p class="muted">Status checks are off for this host. Press Refresh to read it once, or turn them on in the Connection tab.</p>
{:else}
  <div class="frame">
  <div class="overview">
    <div class="main">
      {#if status.ok}<BusyCard report={busy} {rules} {vmsHandled} {onrules} />{/if}

      <section aria-labelledby="steps-h">
        <h3 id="steps-h">{tasks.length ? 'Next steps' : 'Status'}</h3>
        {#if tasks.length === 0}
          {#if status.ok}
            <div class="clear">
              <span class="glyph ok" aria-hidden="true">✓</span>
              <div>
                <p class="title">Everything is up to date.</p>
                <p class="sub">Nothing on {host.name} needs doing right now.</p>
              </div>
            </div>
          {/if}
        {:else}
          <ul class="steps">
            {#each tasks as a, n (a.id)}
              <li class={a.tone}>
                <span class="glyph {a.tone}" aria-hidden="true">{GLYPH[a.id] ?? '•'}</span>
                <div class="what">
                  <p class="title">{a.text}</p>
                  {#if a.detail}<p class="sub">{a.detail}</p>{/if}
                </div>
                {#if a.go}<button class:secondary={n > 0} onclick={() => act(a)}>{a.cta}</button>{/if}
              </li>
            {/each}
          </ul>
        {/if}

        {#each notes as a (a.id)}
          <p class="note"><span class="glyph small" aria-hidden="true">{GLYPH[a.id] ?? 'i'}</span> {a.text} {a.detail ?? ''} {#if a.go}<button class="link" onclick={() => act(a)}>{a.cta}</button>{/if}</p>
        {/each}
      </section>

      {#if !status.ok}
        <section aria-labelledby="why-h" role="alert">
          <h3 id="why-h">What went wrong</h3>
          {#if errorHint(status.error_kind)}<p class="hint">{errorHint(status.error_kind)}</p>{/if}
          <p class="tech">{status.error}</p>
        </section>
      {/if}
    </div>

    {#if status.ok && facts}
      <aside aria-label="This host">
        <section aria-labelledby="health-h">
          <h3 id="health-h">Health</h3>
          {#if memUsed !== null && facts.mem_total_mb && facts.mem_avail_mb != null}
            <div class="gauge" role="meter" aria-label="Memory used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={memUsed}>
              <div class="head"><span>Memory</span><b>{gb(facts.mem_total_mb - facts.mem_avail_mb)} of {gb(facts.mem_total_mb)} GB</b></div>
              <div class="track"><div class="fill {gaugeTone(memUsed)}" style:width="{memUsed}%"></div></div>
              {#if trend('mem')}<Spark values={samples.map((s) => s.mem)} tone={gaugeTone(memUsed) === 'ok' ? 'ok' : gaugeTone(memUsed)} label="Memory over time: {trend('mem')}" /><p class="trend">{trend('mem')}</p>{/if}
            </div>
          {/if}
          {#if loadPct !== null}
            <div class="gauge" role="meter" aria-label="Load per core" aria-valuemin="0" aria-valuemax="100" aria-valuenow={loadPct}>
              <div class="head"><span>CPU load</span><b title="1, 5 and 15 minute averages">{facts.load.split(' ')[0]} on {facts.cores} cores</b></div>
              <div class="track"><div class="fill {gaugeTone(loadPct)}" style:width="{loadPct}%"></div></div>
              {#if trend('load')}<Spark values={samples.map((s) => s.load)} tone={gaugeTone(loadPct) === 'ok' ? 'ok' : gaugeTone(loadPct)} label="Load over time: {trend('load')}" /><p class="trend">{trend('load')}</p>{/if}
            </div>
          {/if}
          {#if up}<p class="uptime"><span>Up for</span> <b>{up}</b></p>{/if}
        </section>

        <section aria-labelledby="disks-h">
          <h3 id="disks-h">Disks {#if disks.length}<span class="count">{disks.length}</span>{/if}</h3>
          {#if rootOnly !== null}
            <div class="gauge" role="meter" aria-label="Root disk used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={rootOnly}>
              <div class="head"><span>/</span><b>{rootOnly}% used</b></div>
              <div class="track"><div class="fill {gaugeTone(rootOnly)}" style:width="{rootOnly}%"></div></div>
            </div>
          {:else if disks.length === 0}
            <p class="muted">No local disks were reported.</p>
          {/if}
          {#each shownDisks as d (d.mount)}
            <div class="gauge" role="meter" aria-label="{d.mount} used" aria-valuemin="0" aria-valuemax="100" aria-valuenow={d.percent}>
              <div class="head"><span class="mount" title="{d.device} · {d.fstype}">{d.mount}</span><b>{bytesText(d.used_bytes)} of {bytesText(d.size_bytes)} · {d.percent}%</b></div>
              <div class="track"><div class="fill {gaugeTone(d.percent)}" style:width="{d.percent}%"></div></div>
            </div>
          {/each}
          {#if trend('disk')}
            <div class="diskTrend"><Spark values={samples.map((s) => s.disk)} tone={fullest.percent >= 90 ? 'down' : fullest.percent >= 75 ? 'warn' : 'ok'} label="Fullest disk over time: {trend('disk')}" /><p class="trend">Fullest disk {trend('disk')}</p></div>
          {/if}
          {#if disks.length > 4}
            <button class="link more" onclick={() => (allDisks = !allDisks)}>{allDisks ? 'Show fewer' : `Show ${disks.length - 4} more`}</button>
          {/if}
        </section>

        <section aria-labelledby="about-h">
          <h3 id="about-h">About</h3>
          <dl class="lines">
            <dt>System</dt><dd>{facts.os || '–'}</dd>
            <dt>Kernel</dt><dd>{facts.kernel}{#if kernelNote}<span class="muted"> (running; {kernelNote} is installed, restart to use it)</span>{/if}</dd>
            <dt>Updater</dt><dd>{facts.update_clean || 'not installed'}</dd>
            <dt>Daemon</dt>
            <dd>
              {#if view.availability === 'checking'}
                Looking…
              {:else if view.availability === 'ready'}
                <span class="dot on" aria-hidden="true"></span>Running · v{view.status?.daemon_version}
                {#if !host.local}<button class="link" onclick={oninstall} title="Run the installer again to update the daemon">Update…</button><button class="link" onclick={onuninstall}>Uninstall…</button>{/if}
              {:else if view.availability === 'not_installed'}
                <span class="dot" aria-hidden="true"></span>Not installed
                {#if !host.local}<button class="link" onclick={oninstall}>Install…</button>{/if}
              {:else}
                <span class="dot" aria-hidden="true"></span>{view.availability === 'daemon_stopped' ? 'Not running' : view.availability === 'not_in_group' ? 'Account has no access' : 'Unreachable'}
                <button class="link" onclick={() => view.refreshAll()}>Check again</button>
              {/if}
            </dd>
            <dt>Checked</dt><dd>{ago(status.checked_at, now)}{status.via ? ` via ${status.via}` : ''}</dd>
          </dl>
          {#if view.availability !== 'ready' && view.availability !== 'not_installed' && view.availability !== 'checking' && view.problem}<p class="muted">{view.problem}</p>{/if}
        </section>
      </aside>
    {/if}
  </div>
  </div>
{/if}

<style>
  .frame {
    container-type: inline-size;
  }
  .overview {
    display: grid;
    gap: 1.4rem;
    align-items: start;
  }
  @container (min-width: 46rem) {
    .overview:has(aside) {
      grid-template-columns: minmax(0, 1.55fr) minmax(16rem, 1fr);
    }
  }
  .overview > * {
    min-width: 0;
  }
  h3 {
    margin: 0 0 0.6rem;
    font-size: 0.78rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  aside {
    display: flex;
    flex-direction: column;
    gap: 0.9rem;
  }
  aside section {
    padding: 0.9rem 1.05rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .count {
    margin-left: 0.3rem;
    padding: 0.05em 0.55em;
    border-radius: 999px;
    background: var(--surface-2);
    font-size: 0.72rem;
    letter-spacing: 0;
  }
  .mount {
    font-family: var(--mono);
    font-size: 0.84rem;
    overflow-wrap: anywhere;
  }
  .trend {
    margin: 0.1rem 0 0;
    color: var(--muted);
    font-size: 0.78rem;
  }
  .diskTrend {
    margin-top: 0.3rem;
  }
  .uptime {
    margin: 0;
    font-size: 0.88rem;
  }
  .uptime span {
    color: var(--muted);
  }
  button.more {
    margin: 0;
    font-size: 0.84rem;
  }
  .muted {
    color: var(--muted);
    font-size: 0.88rem;
  }
  .hint {
    margin: 0 0 0.5rem;
  }
  .tech {
    margin: 0;
    padding: 0.55rem 0.75rem;
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--muted);
    font-family: var(--mono);
    font-size: 0.8rem;
    overflow-wrap: anywhere;
  }
  .main section + section {
    margin-top: 1.4rem;
  }

  /* next steps */
  .steps {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }
  .steps li,
  .clear {
    display: flex;
    align-items: center;
    gap: 0.85rem;
    padding: 0.75rem 0.9rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .steps li.down {
    border-color: var(--down);
  }
  .what {
    flex: 1;
    min-width: 0;
  }
  .title {
    margin: 0;
    font-weight: 600;
  }
  .sub {
    margin: 0.1rem 0 0;
    color: var(--muted);
    font-size: 0.86rem;
    overflow-wrap: anywhere;
  }
  .glyph {
    flex: none;
    width: 2rem;
    height: 2rem;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-weight: 700;
    background: var(--updates-bg);
    color: var(--updates);
  }
  .glyph.down {
    background: var(--down-bg);
    color: var(--down);
  }
  .glyph.warn {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .glyph.ok {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .glyph.small {
    display: inline-grid;
    width: 1.2rem;
    height: 1.2rem;
    font-size: 0.72rem;
    background: var(--surface-2);
    color: var(--muted);
    vertical-align: middle;
  }
  .clear .title {
    color: var(--ok);
  }
  .note {
    margin: 0.7rem 0 0;
    color: var(--muted);
    font-size: 0.86rem;
  }

  /* health */
  .gauge {
    margin-bottom: 0.8rem;
  }
  .head {
    display: flex;
    justify-content: space-between;
    gap: 0.6rem;
    font-size: 0.88rem;
    margin-bottom: 0.25rem;
  }
  .head span {
    color: var(--muted);
  }
  .track {
    height: 0.5rem;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .fill {
    height: 100%;
    border-radius: 999px;
    background: var(--ok);
    min-width: 2px;
  }
  .fill.warn {
    background: var(--restart);
  }
  .fill.down {
    background: var(--down);
  }

  .lines {
    display: grid;
    grid-template-columns: max-content minmax(0, 1fr);
    gap: 0.35rem 1rem;
    margin: 0;
    font-size: 0.88rem;
  }
  dt {
    color: var(--muted);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .dot {
    display: inline-block;
    width: 0.55rem;
    height: 0.55rem;
    border-radius: 50%;
    background: var(--loading);
    margin-right: 0.4rem;
  }
  .dot.on {
    background: var(--ok);
  }

  button {
    flex: none;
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
  button.secondary:hover {
    border-color: var(--accent);
  }
  button.link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
    font-weight: 600;
    margin-left: 0.4rem;
  }
  button.link:hover {
    text-decoration: underline;
  }
  @container (max-width: 30rem) {
    .steps li {
      flex-wrap: wrap;
    }
    .steps button {
      margin-left: 2.85rem;
    }
  }
</style>

<script lang="ts">
  import { ago } from './derive.ts';
  import { fmtMs, fmtRate, issuesOf, pairCellText, summarizeFleet, toneClass, VERDICT_LABEL, verdictTone } from './nettest.ts';
  import Spark from './Spark.svelte';
  import type { Host, NetRecord } from './types.ts';

  let { hosts, records, now, onmore }: { hosts: Host[]; records: NetRecord[]; now: number; onmore?: () => void } = $props();

  const summary = $derived(summarizeFleet(hosts.map((h) => ({ id: h.id, name: h.name })), records));
  const issues = $derived(issuesOf(summary));
  let pick = $state<{ source: string; target: string } | null>(null);
  const picked = $derived(pick ? (summary.pairs.find((p) => p.source === pick?.source && p.target === pick?.target) ?? null) : null);
  const pairOf = (s: string, t: string) => summary.pairs.find((p) => p.source === s && p.target === t);
  const withData = $derived(summary.servers.filter((s) => s.verdict !== 'untested'));
  const gridHosts = $derived(hosts.filter((h) => summary.pairs.some((p) => p.source === h.id || p.target === h.id)));
  const sparkTone = (v: string): 'ok' | 'warn' | 'down' => (v === 'down' ? 'down' : v === 'ok' ? 'ok' : 'warn');
</script>

<section class="nt-summary" aria-label="Fleet network summary">
  <p class="banner {toneClass(summary.tone)}" role="status"><b>{summary.headline}</b>{#if summary.checkedAt}<span class="muted small nt-after">Checked {ago(summary.checkedAt, now)}.</span>{/if}</p>

  {#if summary.changed.length}
    <ul class="nt-changes" aria-label="What changed since the last check">
      {#each summary.changed as c (c.who)}<li class="{c.change === 'worse' ? 'tone-down' : 'tone-ok'}"><span class="nt-dot" aria-hidden="true"></span> {c.text}</li>{/each}
    </ul>
  {/if}

  {#if withData.length}
    <div class="nt-scroll">
      <table class="tbl nt-sum-tbl">
        <thead><tr><th scope="col">Server</th><th scope="col">From this device</th><th scope="col">Delay</th><th scope="col">Speed (over SSH)</th><th scope="col">Trend</th></tr></thead>
        <tbody>
          {#each withData as s (s.id)}
            <tr>
              <th scope="row">{s.name}</th>
              <td><span class="badge {verdictTone(s.verdict)}">{VERDICT_LABEL[s.verdict]}</span>{#if s.checkedAt && s.checkedAt < (summary.checkedAt ?? 0) - 3600}<span class="muted small nt-after">{ago(s.checkedAt, now)}</span>{/if}</td>
              <td>{#if s.delay != null}{fmtMs(s.delay)}{#if s.delayUsual != null && s.verdict === 'slow'}<span class="muted small nt-after">(usually {fmtMs(s.delayUsual)})</span>{/if}{:else}<span class="muted">–</span>{/if}</td>
              <td>{#if s.down != null}↓ {fmtRate(s.down)}{#if s.up != null}<span class="nt-after">↑ {fmtRate(s.up)}</span>{/if}{#if s.downUsual != null && s.verdict === 'slow'}<span class="muted small nt-after">(usually ↓ {fmtRate(s.downUsual)})</span>{/if}{:else}<span class="muted small">not measured</span>{/if}</td>
              <td class="nt-spark">{#if s.trend.filter((v) => v != null).length > 1}<Spark values={s.trend} tone={sparkTone(s.verdict)} label="{s.name}: delay of the last {s.trend.length} checks" />{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}

  {#if gridHosts.length >= 2}
    <h4 class="nt-sub">Which servers reach which</h4>
    <div class="nt-scroll">
      <table class="tbl nt-grid">
        <thead><tr><th scope="col">From ↓ / to →</th>{#each gridHosts as c (c.id)}<th scope="col">{c.name}</th>{/each}</tr></thead>
        <tbody>
          {#each gridHosts as r (r.id)}
            <tr>
              <th scope="row">{r.name}</th>
              {#each gridHosts as c (c.id)}
                {@const p = pairOf(r.id, c.id)}
                <td>
                  {#if r.id === c.id}<span class="muted">–</span>
                  {:else if !p}<span class="muted small" title="Not tested">–</span>
                  {:else}
                    <button class="badge nt-cell {verdictTone(p.verdict)}" class:nt-quiet={p.verdict === 'ok'} class:nt-cell-on={pick?.source === p.source && pick?.target === p.target} aria-pressed={pick?.source === p.source && pick?.target === p.target} title="{VERDICT_LABEL[p.verdict]}{p.change ? ' (changed since last check)' : ''}" onclick={() => (pick = pick?.source === p.source && pick?.target === p.target ? null : { source: p.source, target: p.target })}>
                      {pairCellText(p)}{#if p.change}<span class="nt-dot" role="img" aria-label="changed since the last check"></span>{/if}
                    </button>
                  {/if}
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if picked}
      <section class="nt-detail" aria-label="Pair history">
        <h4 class="nt-name">{picked.sourceName} → {picked.targetName} <span class="badge {verdictTone(picked.verdict)}">{VERDICT_LABEL[picked.verdict]}</span></h4>
        <p class="small">{picked.open} of {picked.total} connections work{#if picked.ms != null}; connect time {fmtMs(picked.ms)}{#if picked.usual != null}, usually {fmtMs(picked.usual)}{/if}{/if}. <span class="muted">Checked {ago(picked.checkedAt, now)}.</span></p>
        {#if picked.trend.filter((v) => v != null).length > 1}
          <div class="nt-pair-spark"><Spark values={picked.trend} tone={sparkTone(picked.verdict)} label="{picked.sourceName} to {picked.targetName}: connect time of the last {picked.trend.length} checks" /></div>
          <p class="muted small">Connect time over the last {picked.trend.length} checks, oldest on the left.</p>
        {:else}
          <p class="muted small">History builds up with each check; a trend shows from the second.</p>
        {/if}
      </section>
    {/if}
  {/if}

  {#if issues.length}
    <h4 class="nt-sub">What needs a look</h4>
    <ul class="nt-issues">
      {#each issues as i (i.who)}
        <li>
          <span class="badge {verdictTone(i.verdict)}">{i.who}</span>
          {#each i.reasons as r, k (k)}
            <p class="small nt-reason">{r.text}{#if r.hint}<span class="muted nt-after">{r.hint}</span>{/if}</p>
          {/each}
        </li>
      {/each}
    </ul>
  {/if}

  {#if onmore && summary.checkedAt}<p class="small"><button class="btn-link" onclick={onmore}>Test one server or one pair in detail</button></p>{/if}
</section>

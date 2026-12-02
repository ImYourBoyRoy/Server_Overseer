<script lang="ts">
  import { bulk } from './bulk.svelte.ts';
  import { runSummary } from './bulkrun.ts';
  import type { Run, Step, StepState } from './bulkrun.ts';
  import { unfinishedHosts } from './bulkrun.ts';
  import { duration } from './derive.ts';
  import { notificationsOn, setNotificationsOn } from './notify.ts';

  let { onselect, onretry, part = 'both' }: { onselect: (id: string) => void; onretry: (run: Run, hosts: string[]) => void; part?: 'active' | 'history' | 'both' } = $props();

  let tick = $state(Date.now());
  $effect(() => {
    if (!bulk.working) return;
    const t = setInterval(() => (tick = Date.now()), 1000);
    return () => clearInterval(t);
  });

  const MARK: Record<StepState, string> = { queued: '…', starting: '↻', running: '↻', waiting: '⏳', ok: '✓', failed: '✕', skipped: '–', unknown: '?' };
  const STATE_TEXT: Record<Run['state'], string> = { running: 'Running', done: 'Finished', stopped: 'Stopped', breaker: 'Stopped by the breaker' };
  const HISTORY_STATE: Record<string, string> = { ...STATE_TEXT, interrupted: 'Interrupted' };

  const active = $derived(bulk.active);
  const finished = $derived(active ? active.steps.filter((s) => s.state === 'ok' || s.state === 'failed' || s.state === 'skipped' || s.state === 'unknown').length : 0);
  const pct = $derived(active && active.steps.length ? Math.round((finished / active.steps.length) * 100) : 0);
  const past = $derived(bulk.history.filter((h) => h.id !== active?.id));

  function elapsed(s: Step, now: number): string {
    if (!s.startedAt) return '';
    return duration(s.startedAt / 1000, s.endedAt ? s.endedAt / 1000 : null, now);
  }
  const when = (sec: number) => new Date(sec * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
  const tone = (state: string) => (state === 'running' ? 'run' : state === 'done' ? 'ok' : state === 'breaker' ? 'bad' : 'muted');
  const limitsText = (r: Run) => `up to ${r.settings.maxParallel} at a time · ${r.settings.stopAfter ? `stops after ${r.settings.stopAfter} failure${r.settings.stopAfter === 1 ? '' : 's'}` : 'never stops early'}${r.settings.canary ? ` · ${r.settings.canary} canary first` : ''}`;

  let notifyOn = $state(notificationsOn());
  let backupNote = $state('');
  async function backup() {
    backupNote = '';
    try {
      backupNote = `Saved to ${await bulk.backup()}`;
    } catch (e) {
      backupNote = String(e);
    }
  }
</script>

{#snippet steps(list: Step[], now: number)}
  <ul class="steps">
    {#each list as s (s.host)}
      <li class={s.state}>
        <span class="mark" aria-hidden="true">{MARK[s.state]}</span>
        <button class="link" onclick={() => onselect(s.host)}>{s.name}</button>
        <span class="what">{s.text}</span>
        <span class="time">{elapsed(s, now)}</span>
      </li>
    {/each}
  </ul>
{/snippet}

{#if active && part !== 'history'}
  <section class="run card" aria-label="{active.title} progress" aria-live="polite">
    <header>
      <div>
        <h3>{active.title}</h3>
        <p class="muted small">{limitsText(active)}</p>
      </div>
      <span class="badge {tone(active.state)}">{STATE_TEXT[active.state]}</span>
      {#if active.state === 'running'}
        <button class="secondary" onclick={() => bulk.stop()}>Stop starting new servers</button>
      {:else}
        {#if unfinishedHosts(active).length}<button class="secondary" onclick={() => onretry(active, unfinishedHosts(active))}>Retry the {unfinishedHosts(active).length} that did not finish</button>{/if}
        <button class="secondary" onclick={() => bulk.dismiss()}>Dismiss</button>
      {/if}
    </header>
    <div class="meter" role="progressbar" aria-label="Servers finished" aria-valuemin="0" aria-valuemax={active.steps.length} aria-valuenow={finished}>
      <div class="fill" class:bad={active.state === 'breaker'} style:width="{pct}%"></div>
    </div>
    <p class="muted small">{finished} of {active.steps.length} finished · {runSummary(active)}</p>
    {#if active.note}<p class="note" role="status">{active.note}</p>{/if}
    {@render steps(active.steps, tick)}
  </section>
{/if}

{#if part !== 'active'}
<details class="history card">
  <summary>
    <span class="eyebrow">Past runs</span>
    <span class="count">{past.length}</span>
  </summary>
  {#if past.length === 0}
    <p class="muted">Nothing yet. Every update, restart and shutdown started here is recorded and kept (the newest 200).</p>
  {:else}
    <ul class="past">
      {#each past as r (r.id)}
        <li>
          <details>
            <summary>
              <span class="badge {tone(r.state)}">{HISTORY_STATE[r.state] ?? r.state}</span>
              <b>{r.title}</b>
              <span class="muted small">{when(r.started)} · {runSummary(r)}</span>
            </summary>
            <p class="muted small">{limitsText(r)}{r.ended ? ` · took ${duration(r.started, r.ended, 0)}` : ''}</p>
            {#if r.note}<p class="note">{r.note}</p>{/if}
            {@render steps(r.steps, 0)}
            {#if r.state !== 'running' && unfinishedHosts(r).length}<p><button class="secondary small" onclick={() => onretry(r, unfinishedHosts(r))}>Retry the {unfinishedHosts(r).length} that did not finish</button></p>{/if}
          </details>
        </li>
      {/each}
    </ul>
  {/if}
  <div class="tools">
    <label class="notify"><input type="checkbox" bind:checked={notifyOn} onchange={() => setNotificationsOn(notifyOn)} /> Notify me when a run ends</label>
    <button class="secondary small" onclick={backup}>Back up app settings</button>
    <button class="secondary small" onclick={() => bulk.clearHistory()} disabled={past.length === 0}>Clear history</button>
    {#if backupNote}<span class="muted small" role="status">{backupNote}</span>{/if}
  </div>
  {#if bulk.problem}<p class="note" role="alert">{bulk.problem}</p>{/if}
</details>
{/if}

<style>
  .card {
    padding: 0.85rem 1rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  header {
    display: flex;
    align-items: center;
    gap: 0.8rem;
  }
  header > div {
    flex: 1;
    min-width: 0;
  }
  h3 {
    margin: 0;
    font-size: 1rem;
  }
  p {
    margin: 0.25rem 0;
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 0.82rem;
  }
  .eyebrow {
    font-size: 0.74rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
    font-weight: 700;
  }
  .count {
    margin-left: 0.4rem;
    padding: 0.05em 0.55em;
    border-radius: 999px;
    background: var(--surface-2);
    font-size: 0.72rem;
  }
  .badge {
    flex: none;
    padding: 0.1em 0.6em;
    border-radius: 999px;
    font-size: 0.74rem;
    font-weight: 700;
    background: var(--surface-2);
    color: var(--muted);
  }
  .badge.run {
    background: var(--updates-bg);
    color: var(--updates);
  }
  .badge.ok {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .badge.bad {
    background: var(--down-bg);
    color: var(--down);
  }
  .meter {
    height: 0.5rem;
    margin: 0.7rem 0 0.3rem;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .fill {
    height: 100%;
    background: var(--accent);
    border-radius: 999px;
    transition: width 0.4s ease;
  }
  .fill.bad {
    background: var(--down);
  }
  .note {
    margin: 0.5rem 0;
    padding: 0.45rem 0.7rem;
    border-radius: 8px;
    background: var(--restart-bg);
    color: var(--restart);
    font-size: 0.88rem;
  }
  .steps {
    list-style: none;
    margin: 0.6rem 0 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .steps li {
    display: grid;
    grid-template-columns: 1.4rem minmax(6rem, 11rem) minmax(0, 1fr) auto;
    gap: 0.6rem;
    align-items: baseline;
    padding: 0.4rem 0;
    border-top: 1px solid var(--border);
    font-size: 0.9rem;
  }
  .steps li:first-child {
    border-top: 0;
  }
  .mark {
    text-align: center;
    font-weight: 700;
  }
  li.ok .mark {
    color: var(--ok);
  }
  li.failed .mark,
  li.failed .what {
    color: var(--down);
  }
  li.running .mark,
  li.starting .mark {
    color: var(--updates);
  }
  li.waiting .mark {
    color: var(--restart);
  }
  li.skipped,
  li.queued,
  li.unknown {
    color: var(--muted);
  }
  .what {
    overflow-wrap: anywhere;
  }
  .time {
    color: var(--muted);
    font-size: 0.8rem;
    font-variant-numeric: tabular-nums;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    text-align: left;
    color: var(--accent);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
  button.secondary {
    padding: 0.35rem 0.8rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  button.secondary.small {
    padding: 0.25rem 0.65rem;
    font-size: 0.84rem;
  }
  button.secondary:hover:not(:disabled) {
    border-color: var(--accent);
  }
  button:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  .history > summary {
    cursor: pointer;
    list-style: none;
  }
  .past {
    list-style: none;
    margin: 0.6rem 0 0;
    padding: 0;
  }
  .past > li {
    border-top: 1px solid var(--border);
    padding: 0.4rem 0;
  }
  .past summary {
    display: flex;
    flex-wrap: wrap;
    gap: 0.2rem 0.7rem;
    align-items: baseline;
    cursor: pointer;
  }
  .notify {
    font-size: 0.86rem;
    display: inline-flex;
    align-items: center;
    gap: 0.35rem;
  }
  .tools {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
    margin-top: 0.7rem;
  }
  @container (max-width: 34rem) {
    .steps li {
      grid-template-columns: 1.4rem minmax(0, 1fr);
    }
    .time {
      display: none;
    }
  }
</style>

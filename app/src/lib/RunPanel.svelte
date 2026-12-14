<script lang="ts">
  import { bulk } from './bulk.svelte.ts';
  import { STEP_MARK, STEP_WORD, runSummary, unfinishedHosts } from './bulkrun.ts';
  import type { Run, Step } from './bulkrun.ts';
  import { duration } from './derive.ts';
  import { undoable as serviceUndoable } from './servicebulk.ts';
  import { notificationsOn, setNotificationsOn } from './notify.ts';

  let { onselect, onretry, onundo, part = 'both' }: { onselect: (id: string) => void; onretry: (run: Run, hosts: string[]) => void; onundo?: (run: Run) => void; part?: 'active' | 'history' | 'both' } = $props();

  let tick = $state(Date.now());
  $effect(() => {
    if (!bulk.working) return;
    const t = setInterval(() => (tick = Date.now()), 1000);
    return () => clearInterval(t);
  });

  const STATE_TEXT: Record<Run['state'], string> = { running: 'Running', done: 'Finished', stopped: 'Stopped', breaker: 'Stopped early' };
  const HISTORY_STATE: Record<string, string> = { ...STATE_TEXT, interrupted: 'Interrupted' };

  const active = $derived(bulk.active);
  const finished = $derived(active ? active.steps.filter((s) => s.state === 'ok' || s.state === 'failed' || s.state === 'skipped' || s.state === 'unknown').length : 0);
  const pct = $derived(active && active.steps.length ? Math.round((finished / active.steps.length) * 100) : 0);
  const past = $derived(bulk.history.filter((h) => h.id !== active?.id));

  function elapsed(s: Step, now: number): string {
    if (!s.startedAt) return '';
    return duration(s.startedAt / 1000, s.endedAt ? s.endedAt / 1000 : null, now);
  }
  /** A settings run can be undone while its record of what each server held is in the history; so can a service run that stopped,
   * enabled or disabled a unit, for the servers still in the state it left them in. */
  const undoable = (r: Run) => (r.kind === 'settings' && r.state !== 'running' && r.steps.some((s) => s.undo?.revision_after)) || serviceUndoable(r);
  const undoLabel = (r: Run) => (r.undoOf ? 'Undo this undo' : r.kind === 'service' ? 'Undo this run' : 'Undo this copy');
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
  <ul class="run-steps">
    {#each list as s (s.host)}
      <li class="run-{s.state}">
        <span class="run-mark" aria-hidden="true">{STEP_MARK[s.state]}</span>
        <button class="btn-link run-link" onclick={() => onselect(s.host)}>{s.name}</button>
        <span class="run-what"><span class="sr">{STEP_WORD[s.state]}. </span>{s.text}</span>
        <span class="muted run-time">{elapsed(s, now)}</span>
      </li>
    {/each}
  </ul>
{/snippet}

{#if (bulk.historyProblem || bulk.problem) && part !== 'history'}
  <p class="banner tone-warn" role="alert">{bulk.historyProblem || bulk.problem}</p>
{/if}

{#if active && part !== 'history'}
  <section class="card" aria-label="{active.title} progress">
    <header class="run-header">
      <div>
        <h3 class="run-h3">{active.title}</h3>
        <p class="run-p muted small">{limitsText(active)}</p>
      </div>
      <span class="badge run-badge tone-{tone(active.state)}">{STATE_TEXT[active.state]}</span>
      {#if active.state === 'running'}
        <button class="btn btn-secondary" onclick={() => bulk.stop()}>Stop starting new servers</button>
      {:else}
        {#if unfinishedHosts(active).length}<button class="btn btn-secondary" onclick={() => onretry(active, unfinishedHosts(active))}>Retry the {unfinishedHosts(active).length} that did not finish</button>{/if}
        {#if onundo && undoable(active)}<button class="btn btn-secondary" onclick={() => onundo(active)}>{undoLabel(active)}…</button>{/if}
        <button class="btn btn-secondary" onclick={() => bulk.dismiss()}>Dismiss</button>
      {/if}
    </header>
    <div class="gauge run-meter" role="progressbar" aria-label="Servers finished" aria-valuemin="0" aria-valuemax={active.steps.length} aria-valuenow={finished}>
      <div class="gauge-fill run-fill" class:tone-down={active.state === 'breaker'} style:--pct={pct}></div>
    </div>
    <p class="run-p muted small" role="status">{finished} of {active.steps.length} finished · {runSummary(active)}</p>
    {#if active.note}<p class="banner tone-warn run-note" role="status">{active.note}</p>{/if}
    {@render steps(active.steps, tick)}
  </section>
{/if}

{#if part !== 'active'}
<details class="card run-history">
  <summary>
    <span class="eyebrow m-0">Past runs</span>
    <span class="badge badge-count">{past.length}</span>
  </summary>
  {#if past.length === 0}
    <p class="run-p muted">Nothing yet. Every update, restart, shutdown, settings copy and service change started here is recorded and kept (the newest 200).</p>
  {:else}
    <ul class="run-past">
      {#each past as r (r.id)}
        <li>
          <details>
            <summary>
              <span class="badge run-badge tone-{tone(r.state)}">{HISTORY_STATE[r.state] ?? r.state}</span>
              <b>{r.title}</b>
              <span class="muted small">{when(r.started)} · {runSummary(r)}</span>
            </summary>
            <p class="run-p muted small">{limitsText(r)}{r.ended ? ` · took ${duration(r.started, r.ended, 0)}` : ''}</p>
            {#if r.note}<p class="banner tone-warn run-note">{r.note}</p>{/if}
            {@render steps(r.steps, 0)}
            {#if r.state !== 'running' && (unfinishedHosts(r).length || (onundo && undoable(r)))}
              <p class="run-p">
                {#if unfinishedHosts(r).length}<button class="btn btn-secondary btn-sm" onclick={() => onretry(r, unfinishedHosts(r))}>Retry the {unfinishedHosts(r).length} that did not finish</button>{/if}
                {#if onundo && undoable(r)}<button class="btn btn-secondary btn-sm" onclick={() => onundo(r)}>{undoLabel(r)}…</button>{/if}
              </p>
            {/if}
          </details>
        </li>
      {/each}
    </ul>
  {/if}
  <div class="run-tools">
    <label class="run-notify"><input type="checkbox" bind:checked={notifyOn} onchange={() => setNotificationsOn(notifyOn)} /> Notify me when a run ends</label>
    <button class="btn btn-secondary btn-sm" onclick={backup}>Back up app settings</button>
    <button class="btn btn-secondary btn-sm" onclick={() => bulk.clearHistory()} disabled={past.length === 0}>Clear history</button>
    {#if backupNote}<span class="muted small" role="status">{backupNote}</span>{/if}
  </div>
</details>
{/if}

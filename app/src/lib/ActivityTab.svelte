<script lang="ts">
  import ActivityLog from './ActivityLog.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import type { HostDaemon } from './daemon.svelte.ts';
  import { ago, duration } from './derive.ts';
  import type { Host } from './types.ts';

  let { host, view, now, oninstall }: { host: Host; view: HostDaemon; now: number; oninstall: () => void } = $props();

  let stopAsk = $state(false);
  const running = $derived(view.status?.running ?? null);
  const held = $derived(view.status?.held ?? false);

  async function stop() {
    stopAsk = false;
    await view.run({ op: 'interrupt' }, 'Stop requested: the job was asked to finish its current step and stop.');
  }
</script>

{#if view.availability !== 'ready'}
  <div class="empty">
    <p class="title">Activity needs the Overseer daemon.</p>
    <p class="muted">Jobs, their live output and the audit trail appear here once the daemon is running on {host.name}.</p>
    {#if !host.local && view.availability === 'not_installed'}<button onclick={oninstall}>Install the daemon…</button>{/if}
  </div>
{:else}
  <div class="tab">
    <div class="status">
      <p class="who"><span class="dot" aria-hidden="true"></span>Daemon <b>v{view.status?.daemon_version}</b> <span class="muted">· engine {view.status?.engine ?? 'not available'}</span></p>
      <p class="queue" class:held>
        <span class="state">{held ? 'Queue held' : 'Queue open'}</span>
        <span class="muted">{held ? 'new jobs are refused' : 'jobs can start'}</span>
        {#if held}
          <button class="secondary" onclick={() => view.run({ op: 'resume' }, 'Queue resumed.')} disabled={view.working}>Resume</button>
        {:else}
          <button class="secondary" onclick={() => view.run({ op: 'hold' }, 'Queue held. Nothing new will start.')} disabled={view.working}>Hold</button>
        {/if}
      </p>
    </div>

    {#if running}
      <div class="running" role="status">
        <span class="pulse" aria-hidden="true"></span>
        <div class="what">
          <p class="title">{running.summary}</p>
          <p class="muted">Running for {duration(running.started, null, now)} · started {ago(running.started, now)} by {running.requested_by}</p>
        </div>
        <button class="stop" onclick={() => (stopAsk = true)} disabled={view.working}>Stop…</button>
      </div>
    {/if}

    <ActivityLog {view} {now} />
  </div>
{/if}

<ConfirmDialog open={stopAsk} title="Stop the running job?" confirmLabel="Stop job" danger onconfirm={stop} oncancel={() => (stopAsk = false)}>
  <p>Ask the running job on <b>{host.name}</b> to stop. It is sent an interrupt and finishes what it is doing; nothing is killed. A half-finished package step is repaired by the next update.</p>
</ConfirmDialog>

<style>
  .tab {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
  p {
    margin: 0;
  }
  .muted {
    color: var(--muted);
    font-size: 0.86rem;
  }
  .title {
    font-weight: 650;
  }
  .empty {
    padding: 2rem 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
    align-items: flex-start;
  }
  .status {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 0.6rem 1.5rem;
    padding: 0.6rem 0.9rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .dot {
    display: inline-block;
    width: 0.55rem;
    height: 0.55rem;
    border-radius: 50%;
    background: var(--ok);
    margin-right: 0.5rem;
  }
  .queue {
    display: flex;
    align-items: center;
    gap: 0.6rem;
  }
  .state {
    font-weight: 650;
    color: var(--ok);
  }
  .held .state {
    color: var(--restart);
  }
  .running {
    display: flex;
    align-items: center;
    gap: 0.85rem;
    padding: 0.75rem 0.95rem;
    border-radius: var(--radius);
    background: var(--updates-bg);
  }
  .running .title {
    color: var(--updates);
  }
  .what {
    flex: 1;
    min-width: 0;
  }
  .pulse {
    width: 0.8rem;
    height: 0.8rem;
    border-radius: 50%;
    background: var(--updates);
    animation: pulse 1.4s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.3;
      transform: scale(0.8);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .pulse {
      animation: none;
    }
  }
  button {
    padding: 0.4rem 0.95rem;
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
    padding: 0.3rem 0.8rem;
  }
  button.stop {
    background: var(--restart);
    border-color: var(--restart);
    color: #fff;
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
</style>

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
  <div class="atab-empty">
    <p class="atab-p atab-title">Activity needs the Overseer daemon.</p>
    <p class="atab-p atab-muted">Jobs, their live output and the audit trail appear here once the daemon is running on {host.name}.</p>
    {#if !host.local && view.availability === 'not_installed'}<button class="btn" onclick={oninstall}>Install the daemon…</button>{/if}
  </div>
{:else}
  <div class="atab-tab">
    <div class="atab-status">
      <p class="atab-p"><span class="atab-dot" aria-hidden="true"></span>Daemon <b>v{view.status?.daemon_version}</b></p>
      <p class="atab-p flex-row" class:atab-held={held}>
        <span class="atab-state">{held ? 'Queue held' : 'Queue open'}</span>
        <span class="atab-muted">{held ? 'new jobs are refused' : 'jobs can start'}</span>
        {#if held}
          <button class="btn btn-secondary btn-sm" onclick={() => view.run({ op: 'resume' }, 'Queue resumed.')} disabled={view.working}>Resume</button>
        {:else}
          <button class="btn btn-secondary btn-sm" onclick={() => view.run({ op: 'hold' }, 'Queue held. Nothing new will start.')} disabled={view.working}>Hold</button>
        {/if}
      </p>
    </div>

    {#if running}
      <div class="atab-running" role="status">
        <span class="atab-pulse" aria-hidden="true"></span>
        <div class="atab-what">
          <p class="atab-p atab-title">{running.summary}</p>
          <p class="atab-p atab-muted">Running for {duration(running.started, null, now)} · started {ago(running.started, now)} by {running.requested_by}</p>
        </div>
        <button class="btn btn-warn" onclick={() => (stopAsk = true)} disabled={view.working}>Stop…</button>
      </div>
    {/if}

    <ActivityLog {view} {now} />
  </div>
{/if}

<ConfirmDialog open={stopAsk} title="Stop the running job?" confirmLabel="Stop job" danger onconfirm={stop} oncancel={() => (stopAsk = false)}>
  <p class="atab-p">Ask the running job on <b>{host.name}</b> to stop. It is sent an interrupt and finishes what it is doing; nothing is killed. A half-finished package step is repaired by the next update.</p>
</ConfirmDialog>

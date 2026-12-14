<script lang="ts">
  import { ago } from './derive.ts';
  import { viewFor } from './daemon.svelte.ts';
  import { blockedReason, fleetCheck } from './fleetcheck.svelte.ts';
  import { planFleetCheck, summarizeFleet } from './nettest.ts';
  import { getPref } from './prefs.ts';
  import type { Host, HostStatus } from './types.ts';

  let { hosts, statuses, now, onopen }: { hosts: Host[]; statuses: Record<string, HostStatus>; now: number; onopen: () => void } = $props();

  const servers = $derived(hosts.filter((h) => !h.local));
  const summary = $derived(summarizeFleet(servers.map((h) => ({ id: h.id, name: h.name })), fleetCheck.records));
  const plan = $derived(planFleetCheck(hosts, statuses, blockedReason, getPref('nettest.fleetspeed') !== '0'));
  const names = $derived(Object.fromEntries(servers.map((h) => [h.id, h.name])));
  const doneCount = $derived(fleetCheck.steps.filter((s) => s.state === 'done' || s.state === 'failed' || s.state === 'skipped').length);
  const current = $derived(fleetCheck.steps.find((s) => s.state === 'running'));

  // The speed test leaves a server alone while a job runs on it, so the bar needs to know about jobs.
  $effect(() => {
    const views = servers.map((h) => viewFor(h.id));
    views.forEach((v) => v.start());
    return () => views.forEach((v) => v.stop());
  });
  $effect(() => {
    void fleetCheck.version;
    void fleetCheck.reload();
  });
</script>

{#if servers.length}
  <div class="nt-bar" role="group" aria-label="Network check of the fleet">
    <p class="nt-bar-text small">
      {#if fleetCheck.running}
        <b>Checking the network…</b><span class="nt-after">{current ? `${current.label}: ${current.what}` : 'finishing'}</span>
      {:else}
        <b>Network:</b><span class="nt-after {summary.tone === 'ok' ? 'tone-ok' : summary.tone === 'warn' ? 'tone-warn' : 'tone-down'} tone-text">{summary.headline}</span>{#if summary.checkedAt}<span class="muted nt-after">Checked {ago(summary.checkedAt, now)}.</span>{/if}
      {/if}
    </p>
    {#if fleetCheck.running}
      <progress max={fleetCheck.steps.length} value={doneCount} aria-label="Progress of the fleet check"></progress>
      <button class="btn btn-secondary btn-sm" onclick={() => fleetCheck.stop()} disabled={fleetCheck.stopping}>{fleetCheck.stopping ? 'Stopping…' : 'Stop'}</button>
    {:else}
      <button class="btn btn-secondary btn-sm" onclick={() => void fleetCheck.run(plan, statuses, names)}>Check the network</button>
    {/if}
    <button class="btn-link small" onclick={onopen}>Details</button>
  </div>
{/if}

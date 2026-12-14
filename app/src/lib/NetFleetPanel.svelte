<script lang="ts">
  import { fleetCheck } from './fleetcheck.svelte.ts';
  import NetFleetSummary from './NetFleetSummary.svelte';
  import { planFleetCheck } from './nettest.ts';
  import Panel from './Panel.svelte';
  import { getPref, setPref } from './prefs.ts';
  import type { Host, HostStatus } from './types.ts';

  let { hosts, statuses, now, blocked, onmore }: { hosts: Host[]; statuses: Record<string, HostStatus>; now: number; blocked: (id: string) => string; onmore: () => void } = $props();

  let withSpeed = $state(getPref('nettest.fleetspeed') !== '0');
  const plan = $derived(planFleetCheck(hosts, statuses, blocked, withSpeed));
  const names = $derived(Object.fromEntries(hosts.map((h) => [h.id, h.name])));
  const STATE_TEXT = { waiting: 'waiting', running: 'testing…', done: 'done', failed: 'failed', skipped: 'skipped' } as const;
  const STATE_CLASS = { waiting: 'tone-muted', running: 'tone-warn', done: 'tone-ok', failed: 'tone-down', skipped: 'tone-muted' } as const;
  const doneCount = $derived(fleetCheck.steps.filter((s) => s.state === 'done' || s.state === 'failed' || s.state === 'skipped').length);

  $effect(() => {
    void fleetCheck.version;
    void fleetCheck.reload();
  });
</script>

<Panel title="Check the fleet" hint="every server from this device, then every server from every other">
  {#snippet actions()}
    <label class="muted small" title="Moves a few megabytes of zeros each way over SSH per server; nothing is stored. Left out for a busy server."><input type="checkbox" checked={withSpeed} disabled={fleetCheck.running} onchange={(e) => { withSpeed = e.currentTarget.checked; setPref('nettest.fleetspeed', withSpeed ? '1' : '0'); }} /> Include speed</label>
    {#if fleetCheck.running}
      <button class="btn btn-secondary btn-sm" onclick={() => fleetCheck.stop()} disabled={fleetCheck.stopping}>{fleetCheck.stopping ? 'Stopping after this step…' : 'Stop'}</button>
    {:else}
      <button class="btn btn-sm" onclick={() => void fleetCheck.run(plan, statuses, names)} disabled={plan.servers.length === 0}>Check the fleet</button>
    {/if}
  {/snippet}
  {#if plan.servers.length === 0}
    <p class="muted small">Add a server first.</p>
  {:else if fleetCheck.steps.length === 0 && !fleetCheck.records.length}
    <p class="muted small">One click tests every server and every pair of servers, then tells you what works, what is slower than usual and what changed. Nothing is sent to any server except a few connection attempts (and, if you leave speed on, a few megabytes of zeros over SSH). Each result is judged against its own earlier results, so it gets sharper with every check.</p>
  {/if}
  {#if fleetCheck.steps.length && (fleetCheck.running || fleetCheck.finishedAt)}
    <div class="nt-progress" aria-live="polite">
      <progress max={fleetCheck.steps.length} value={doneCount} aria-label="Progress of the fleet check"></progress>
      <ul class="nt-steps">
        {#each fleetCheck.steps as s (s.key)}
          <li><span class="badge {STATE_CLASS[s.state]}">{STATE_TEXT[s.state]}</span> <b>{s.label}</b> <span class="muted small">{s.what}{s.note ? ` · ${s.note}` : ''}</span></li>
        {/each}
      </ul>
    </div>
  {/if}
  <NetFleetSummary {hosts} records={fleetCheck.records} {now} {onmore} />
</Panel>

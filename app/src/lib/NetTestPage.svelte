<script lang="ts">
  import { nettestHistory } from './api.ts';
  import { viewFor } from './daemon.svelte.ts';
  import { blockedReason, fleetCheck } from './fleetcheck.svelte.ts';
  import NetFleetPanel from './NetFleetPanel.svelte';
  import NetTestApp from './NetTestApp.svelte';
  import NetTestIperf from './NetTestIperf.svelte';
  import NetTestMatrix from './NetTestMatrix.svelte';
  import type { Host, HostStatus, NetRecord } from './types.ts';

  let { hosts, statuses, now }: { hosts: Host[]; statuses: Record<string, HostStatus>; now: number } = $props();

  const servers = $derived(hosts.filter((h) => !h.local));
  let records = $state<NetRecord[]>([]);

  function reload() {
    nettestHistory().then((r) => (records = r)).catch(() => {});
  }
  let detailOpen = $state(false);
  // A fleet check saves its results as it goes; the detailed panels below read the same history.
  $effect(() => {
    void fleetCheck.version;
    reload();
  });

  // A job (an update run, a restart) on a server pauses the tests that load it, so they never measure a busy machine.
  $effect(() => {
    const views = servers.map((h) => viewFor(h.id));
    views.forEach((v) => v.start());
    return () => views.forEach((v) => v.stop());
  });
  const blocked = blockedReason;
</script>

<div class="nt-page">
  <header class="nt-intro">
    <h2 class="nt-title">Network tests</h2>
    <p class="muted">Find out which servers and ports work, from this device and between servers, and how fast. The connection checks send nothing and change nothing; the speed tests move a few megabytes of zeros that are never stored. One test runs at a time.</p>
  </header>
  <NetFleetPanel hosts={servers} {statuses} {now} {blocked} onmore={() => (detailOpen = true)} />
  <details class="nt-more" bind:open={detailOpen}>
    <summary>Detailed tests: one server or one pair at a time, and the server-to-server speed test</summary>
    <NetTestApp hosts={servers} {statuses} {records} {now} {blocked} onrecorded={reload} />
    <NetTestMatrix hosts={servers} {statuses} {now} {blocked} onrecorded={reload} />
    <NetTestIperf hosts={servers} {now} {blocked} onrecorded={reload} />
  </details>
</div>

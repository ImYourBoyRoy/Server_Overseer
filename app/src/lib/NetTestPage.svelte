<script lang="ts">
  import { nettestHistory } from './api.ts';
  import { viewFor } from './daemon.svelte.ts';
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
  $effect(reload);

  // A job (an update run, a restart) on a server pauses the tests that load it, so they never measure a busy machine.
  $effect(() => {
    const views = servers.map((h) => viewFor(h.id));
    views.forEach((v) => v.start());
    return () => views.forEach((v) => v.stop());
  });
  function blocked(id: string): string {
    const v = viewFor(id);
    if (v.status?.running) return 'a job is running on it';
    if (v.status?.held) return 'its jobs are on hold';
    return '';
  }
</script>

<div class="nt-page">
  <header class="nt-intro">
    <h2 class="nt-title">Network tests</h2>
    <p class="muted">Find out which servers and ports work, from this device and between servers, and how fast. The connection checks send nothing and change nothing; the speed tests move a few megabytes of zeros that are never stored. One test runs at a time.</p>
  </header>
  <NetTestApp hosts={servers} {statuses} {records} {now} {blocked} onrecorded={reload} />
  <NetTestMatrix hosts={servers} {statuses} {now} {blocked} onrecorded={reload} />
  <NetTestIperf hosts={servers} {now} {blocked} onrecorded={reload} />
</div>

<script lang="ts">
  import { nettestApp } from './api.ts';
  import { messageOf } from './bulkrun.ts';
  import { ago } from './derive.ts';
  import { bestRate, fmtMs, fmtRate, listenedTcpPorts, pathTone, previousApp, STATE_LABEL, stateTone, trend } from './nettest.ts';
  import Panel from './Panel.svelte';
  import type { Host, HostStatus, NetAppReport, NetRecord } from './types.ts';

  let { hosts, statuses, records, now, blocked, onrecorded }: { hosts: Host[]; statuses: Record<string, HostStatus>; records: NetRecord[]; now: number; blocked: (id: string) => string; onrecorded: () => void } = $props();

  let reports = $state<Record<string, NetAppReport>>({});
  let errors = $state<Record<string, string>>({});
  let running = $state<string | null>(null);
  let withSpeed = $state(false);

  async function run(host: Host, speed: boolean) {
    running = host.id;
    errors[host.id] = '';
    try {
      reports[host.id] = await nettestApp(host.id, listenedTcpPorts(statuses[host.id]?.ports ?? []), speed);
      onrecorded();
    } catch (e) {
      errors[host.id] = messageOf(e);
    } finally {
      running = null;
    }
  }

  async function runAll() {
    for (const h of hosts) {
      if (running === null && !(withSpeed && blocked(h.id))) await run(h, withSpeed);
    }
  }

  /** The last result kept for this host, for the first view of the page and for the trend. */
  function shown(host: Host): NetAppReport | null {
    if (reports[host.id]) return reports[host.id];
    const latest = records.filter((r) => r.kind === 'app' && r.key === host.id).sort((a, b) => b.at - a.at)[0];
    return (latest?.data as NetAppReport | undefined) ?? null;
  }
</script>

<Panel title="This device to each server" hint="can this device reach the server, and how fast" count={hosts.length}>
  {#snippet actions()}
    <label class="muted small" title="Moves a few megabytes of zeros each way over SSH; nothing is stored"><input type="checkbox" bind:checked={withSpeed} /> Include the speed test</label>
    <button class="btn btn-sm" onclick={runAll} disabled={running !== null || hosts.length === 0}>{running ? 'Testing…' : 'Test all servers'}</button>
  {/snippet}
  {#if hosts.length === 0}
    <p class="muted small">Add a server first.</p>
  {/if}
  {#each hosts as host (host.id)}
    {@const report = shown(host)}
    {@const prev = report ? previousApp(records, host.id, report.ran_at) : null}
    {@const why = blocked(host.id)}
    <section class="nt-host" aria-label={host.name}>
      <header class="nt-head">
        <h4 class="nt-name">{host.name}</h4>
        {#if report}<span class="muted small">tested {ago(report.ran_at, now)}</span>{/if}
        <span class="nt-actions">
          <button class="btn btn-secondary btn-sm" onclick={() => run(host, false)} disabled={running !== null}>{running === host.id ? 'Testing…' : 'Check connection'}</button>
          <button class="btn btn-secondary btn-sm" onclick={() => run(host, true)} disabled={running !== null || !!why} title={why || 'Connection check plus an upload and a download of a few megabytes over SSH'}>Check with speed</button>
        </span>
      </header>
      {#if why}<p class="muted small">Speed tests are off while this server is busy: {why}</p>{/if}
      {#if errors[host.id]}<p class="banner tone-down" role="alert">{errors[host.id]}</p>{/if}
      {#if report}
        <table class="tbl nt-tbl">
          <thead><tr><th scope="col">Address</th><th scope="col">Delay (SSH port)</th><th scope="col">Ports</th><th scope="col">Speed</th></tr></thead>
          <tbody>
            {#each report.addresses as a (a.addr)}
              {@const before = prev?.addresses.find((p) => p.addr === a.addr)?.throughput}
              <tr>
                <td>
                  <span class="mono">{a.addr}</span>{#if a.label} <span class="muted small">{a.label}</span>{/if}
                  {#if a.path}<br /><span class="badge nt-path {pathTone(a.path.kind)}" title={a.path.detail}>Tailscale: {a.path.kind}</span>{/if}
                </td>
                <td>
                  {#if a.latency.received === 0}<span class="tone-text tone-down">no answer</span>{:else}{fmtMs(a.latency.avg_ms)}<span class="muted small"> ({fmtMs(a.latency.min_ms)} to {fmtMs(a.latency.max_ms)}{#if a.latency.received < a.latency.sent}, {a.latency.sent - a.latency.received} of {a.latency.sent} lost{/if})</span>{/if}
                </td>
                <td class="nt-ports">
                  {#each a.ports as p (p.port)}
                    <span class="badge tone-{stateTone(p.state)}" title={p.hint ?? `Port ${p.port} accepts connections${p.ms != null ? ` (${fmtMs(p.ms)})` : ''}`}>{p.port} {STATE_LABEL[p.state]}</span>
                  {/each}
                </td>
                <td>
                  {#if a.throughput}
                    {#if a.throughput.error}<span class="tone-text tone-down small">{a.throughput.error}</span>{:else}
                      <span>↓ {fmtRate(a.throughput.down_mbps)}{#if a.throughput.down_cut}<span class="muted small" title="Stopped at the time limit"> (cut)</span>{/if}</span><br />
                      <span>↑ {fmtRate(a.throughput.up_mbps)}{#if a.throughput.up_cut}<span class="muted small" title="Stopped at the time limit"> (cut)</span>{/if}</span>
                      {#if trend(before?.down_mbps, a.throughput.down_mbps)}<br /><span class="muted small">↓ {trend(before?.down_mbps, a.throughput.down_mbps)}</span>{/if}
                    {/if}
                  {:else}<span class="muted small">not measured</span>{/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#each report.addresses as a (a.addr)}
          {#each a.ports.filter((p) => p.hint) as p (p.port)}
            <p class="nt-hint small"><span class="mono">{a.addr}:{p.port}</span> {STATE_LABEL[p.state]}. {p.hint}</p>
          {/each}
        {/each}
        {#if bestRate(report.addresses, 'down') != null}<p class="muted small">Speed is measured over SSH, so it is what this app gets, not the raw line rate; Wi-Fi and Tailscale vary from minute to minute.</p>{/if}
      {:else}
        <p class="muted small">Not tested yet.</p>
      {/if}
    </section>
  {/each}
</Panel>

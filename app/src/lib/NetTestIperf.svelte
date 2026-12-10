<script lang="ts">
  import { nettestIperf } from './api.ts';
  import { messageOf } from './bulkrun.ts';
  import { ago } from './derive.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { fmtRate, iperfAddresses, iperfPortProblem, iperfTone } from './nettest.ts';
  import Panel from './Panel.svelte';
  import type { Host, IperfReport } from './types.ts';

  let { hosts, now, blocked, onrecorded }: { hosts: Host[]; now: number; blocked: (id: string) => string; onrecorded: () => void } = $props();

  let from = $state('');
  let to = $state('');
  let addr = $state('');
  let port = $state(5201);
  let seconds = $state(5);
  let asking = $state(false);
  let running = $state(false);
  let error = $state('');
  let result = $state<IperfReport | null>(null);

  const sender = $derived(hosts.find((h) => h.id === from));
  const receiver = $derived(hosts.find((h) => h.id === to));
  const addresses = $derived(receiver ? iperfAddresses(receiver) : []);
  const chosenAddr = $derived(addresses.includes(addr) ? addr : (addresses[0] ?? ''));
  const portProblem = $derived(iperfPortProblem(port));
  const stopped = $derived([from, to].filter((id) => id && blocked(id)).map((id) => `${hosts.find((h) => h.id === id)?.name ?? id}: ${blocked(id)}`));
  const problem = $derived(
    !from || !to ? 'Choose the sending and the receiving server.' : from === to ? 'Choose two different servers.' : !chosenAddr ? 'The receiving server has no enabled IP address to bind the test to.' : (portProblem ?? (stopped.length ? `Not while a server is busy (${stopped.join('; ')}).` : '')),
  );

  async function go() {
    asking = false;
    running = true;
    error = '';
    result = null;
    try {
      result = await nettestIperf({ from, to, addr: chosenAddr, port, seconds });
      onrecorded();
    } catch (e) {
      error = messageOf(e);
    } finally {
      running = false;
    }
  }
</script>

<Panel title="Server to server speed" hint="needs iperf3 already installed on both servers">
  <p class="muted small">Measures how fast the sending server can push data to the receiving one. It uses <span class="mono">iperf3</span> only where it is already installed (Overseer never installs it). The receiving server briefly listens on the port you choose, for one test, then stops by itself. Overseer does not change any firewall: if the port is blocked, the test says so.</p>
  <div class="nt-form">
    <label class="field"><span>From (sends)</span>
      <select bind:value={from}><option value="">Choose…</option>{#each hosts as h (h.id)}<option value={h.id}>{h.name}</option>{/each}</select>
    </label>
    <label class="field"><span>To (receives)</span>
      <select bind:value={to}><option value="">Choose…</option>{#each hosts as h (h.id)}<option value={h.id}>{h.name}</option>{/each}</select>
    </label>
    <label class="field"><span>Receiver address</span>
      <select value={chosenAddr} onchange={(e) => (addr = e.currentTarget.value)} disabled={addresses.length === 0}>{#each addresses as a (a)}<option value={a}>{a}</option>{/each}</select>
    </label>
    <label class="field"><span>Port</span><input type="number" min="1024" max="65535" bind:value={port} aria-invalid={!!portProblem} /></label>
    <label class="field"><span>Seconds</span>
      <select bind:value={seconds}>{#each [3, 5, 10] as s (s)}<option value={s}>{s}</option>{/each}</select>
    </label>
    <button class="btn" onclick={() => (asking = true)} disabled={running || !!problem}>{running ? 'Testing…' : 'Run the speed test'}</button>
  </div>
  {#if problem && (from || to)}<p class="muted small">{problem}</p>{/if}
  {#if error}<p class="banner tone-down" role="alert">{error}</p>{/if}
  {#if result}
    <section class="nt-detail" aria-label="Speed test result">
      <h4 class="nt-name">{hosts.find((h) => h.id === result?.from)?.name ?? result.from} → {hosts.find((h) => h.id === result?.to)?.name ?? result.to} <span class="muted small">tested {ago(result.ran_at, now)}</span></h4>
      {#if result.state === 'done'}
        <p><b>{fmtRate(result.received_mbps ?? result.sent_mbps)}</b> received{#if result.sent_mbps != null && result.received_mbps != null} <span class="muted small">(sent {fmtRate(result.sent_mbps)}{#if result.retransmits != null}, {result.retransmits} retransmitted{/if})</span>{/if}</p>
      {:else}
        <p class="banner {iperfTone(result.state)}" role="status">{result.message}</p>
        {#if result.hint}<p class="nt-hint small">{result.hint}</p>{/if}
      {/if}
    </section>
  {/if}
</Panel>

<ConfirmDialog open={asking} title="Open a port for one speed test?" confirmLabel="Run the test" onconfirm={go} oncancel={() => (asking = false)}>
  <p><b>{receiver?.name}</b> will listen on <span class="mono">{chosenAddr}:{port}</span> for one {seconds}-second test with <span class="mono">iperf3</span>, started as the ordinary SSH user, and stops by itself after the test (at most 25 seconds). <b>{sender?.name}</b> then connects to it.</p>
  <p class="muted small">Overseer does not change any firewall. If {receiver?.name} blocks that port the test fails and says so; nothing is left running.</p>
</ConfirmDialog>

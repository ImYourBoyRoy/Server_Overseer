<script lang="ts">
  import { nettestMatrix } from './api.ts';
  import { messageOf } from './bulkrun.ts';
  import { ago } from './derive.ts';
  import { fmtMs, listenedTcpPorts, pathsOf, STATE_LABEL, stateTone, summarizeCells } from './nettest.ts';
  import Panel from './Panel.svelte';
  import type { Host, HostStatus, NetMatrixReport } from './types.ts';

  let { hosts, statuses, now, blocked, onrecorded }: { hosts: Host[]; statuses: Record<string, HostStatus>; now: number; blocked: (id: string) => string; onrecorded: () => void } = $props();

  let chosen = $state<Record<string, boolean>>({});
  let report = $state<NetMatrixReport | null>(null);
  let running = $state(false);
  let error = $state('');
  let detail = $state<{ source: string; target: string } | null>(null);

  const picked = $derived(hosts.filter((h) => chosen[h.id] ?? true));
  const stopped = $derived(picked.map((h) => ({ h, why: blocked(h.id) })).filter((x) => x.why));
  const name = (id: string) => hosts.find((h) => h.id === id)?.name ?? id;

  async function run() {
    running = true;
    error = '';
    detail = null;
    try {
      report = await nettestMatrix(picked.map((h) => ({ id: h.id, ports: listenedTcpPorts(statuses[h.id]?.ports ?? []) })));
      onrecorded();
    } catch (e) {
      error = messageOf(e);
    } finally {
      running = false;
    }
  }

  const cellsOf = (source: string, target: string) => report?.rows.find((r) => r.source === source)?.cells.filter((c) => c.target === target) ?? [];
  const shownCells = $derived(detail ? cellsOf(detail.source, detail.target) : []);
</script>

<Panel title="Server to server" hint="which servers can reach each other, and on which ports" count={picked.length}>
  {#snippet actions()}
    <button class="btn btn-sm" onclick={run} disabled={running || picked.length < 2 || stopped.length > 0}>{running ? 'Testing…' : 'Run the connection grid'}</button>
  {/snippet}
  <p class="muted small">Each chosen server tries to connect to every address and port of the others (SSH and the ports they listen on). Nothing is sent and nothing is changed; it only shows what answers.</p>
  <div class="nt-pick" role="group" aria-label="Servers in the test">
    {#each hosts as h (h.id)}
      <label class="chip-btn nt-chip" class:nt-chip-on={chosen[h.id] ?? true}><input type="checkbox" checked={chosen[h.id] ?? true} onchange={(e) => (chosen[h.id] = e.currentTarget.checked)} /> {h.name}</label>
    {/each}
  </div>
  {#if picked.length < 2}<p class="muted small">Choose at least two servers.</p>{/if}
  {#if stopped.length}<p class="muted small">Not while a server is busy: {stopped.map((x) => `${x.h.name} (${x.why})`).join('; ')}.</p>{/if}
  {#if error}<p class="banner tone-down" role="alert">{error}</p>{/if}
  {#if report}
    <p class="muted small">Tested {ago(report.ran_at, now)}. Read each row as “from this server, can it reach…”.</p>
    <div class="nt-scroll">
      <table class="tbl nt-grid">
        <thead><tr><th scope="col">From ↓ / to →</th>{#each report.rows as c (c.source)}<th scope="col">{name(c.source)}</th>{/each}</tr></thead>
        <tbody>
          {#each report.rows as r (r.source)}
            <tr>
              <th scope="row">{name(r.source)}</th>
              {#each report.rows as c (c.source)}
                <td>
                  {#if r.source === c.source}<span class="muted">–</span>
                  {:else if r.error}<span class="tone-text tone-down small" title={r.error}>could not test</span>
                  {:else}
                    {@const s = summarizeCells(cellsOf(r.source, c.source))}
                    <button class="badge nt-cell tone-{s.tone}" class:nt-cell-on={detail?.source === r.source && detail?.target === c.source} aria-pressed={detail?.source === r.source && detail?.target === c.source} onclick={() => (detail = detail?.source === r.source && detail?.target === c.source ? null : { source: r.source, target: c.source })}>{s.label}</button>
                  {/if}
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#each report.rows.filter((r) => r.error) as r (r.source)}
      <p class="banner tone-warn small" role="status">From {name(r.source)}: {r.error}</p>
    {/each}
    {#if detail}
      <section class="nt-detail" aria-label="Detail">
        <h4 class="nt-name">From {name(detail.source)} to {name(detail.target)}</h4>
        <p class="muted small">{#each pathsOf(shownCells) as p, i (p.addr)}{i ? ' · ' : ''}<span class="mono">{p.addr}</span> {p.open}/{p.total}{/each}</p>
        <table class="tbl">
          <thead><tr><th scope="col">Address</th><th scope="col">Port</th><th scope="col">Result</th><th scope="col">Time</th></tr></thead>
          <tbody>
            {#each shownCells as c (c.addr + ':' + c.port)}
              <tr>
                <td class="mono">{c.addr}</td>
                <td class="mono">{c.port}</td>
                <td><span class="badge tone-{stateTone(c.state)}">{STATE_LABEL[c.state]}</span></td>
                <td>{fmtMs(c.ms)}</td>
              </tr>
              {#if c.hint}<tr><td colspan="4" class="nt-hint small">{c.hint}</td></tr>{/if}
            {/each}
          </tbody>
        </table>
      </section>
    {/if}
  {/if}
</Panel>

<script lang="ts">
  import { autoUpdateState, matchesFilter, serviceState, type ServiceFilter } from './derive.ts';
  import Panel from './Panel.svelte';
  import type { Protection, ServiceAction, ServiceItem } from './types.ts';

  let {
    services,
    timers,
    protection = {},
    canControl = false,
    busy = false,
    onaction,
    oninspect,
  }: {
    services: ServiceItem[];
    timers: ServiceItem[];
    protection?: Record<string, Protection>;
    canControl?: boolean;
    busy?: boolean;
    onaction?: (unit: string, action: ServiceAction) => void;
    /** Open the unit's details: what it is, its file, its settings. */
    oninspect?: (unit: string) => void;
  } = $props();

  /** Open on what needs a look first: failed units if there are any, else the running ones. */
  const firstFilter = (): ServiceFilter => (services.some((s) => s.active === 'failed') ? 'failed' : 'running');
  let filter = $state<ServiceFilter>(firstFilter());
  let query = $state('');

  const LABELS: Record<ServiceFilter, string> = { running: 'Running', active: 'Active', failed: 'Failed', inactive: 'Stopped', all: 'All' };
  const filters: ServiceFilter[] = ['running', 'active', 'failed', 'inactive', 'all'];

  const counts = $derived(Object.fromEntries(filters.map((f) => [f, services.filter((s) => matchesFilter(s, f)).length])) as Record<ServiceFilter, number>);
  const shown = $derived(
    services
      .filter((s) => matchesFilter(s, filter))
      .filter((s) => !query.trim() || `${s.unit} ${s.description}`.toLowerCase().includes(query.trim().toLowerCase()))
      .slice(0, 400),
  );
  const auto = $derived(autoUpdateState([...services, ...timers]));

  function act(unit: string, action: ServiceAction) {
    onaction?.(unit, action);
  }
</script>

<Panel bare title="Services" count={services.length} hint="systemd services on this host">
  {#snippet actions()}
    <input class="search" type="search" placeholder="Search services" aria-label="Search services" bind:value={query} />
  {/snippet}

  {#if auto.units.length}
    <div class="auto" class:on={auto.on}>
      <div>
        <b>Ubuntu's own automatic updates are {auto.on ? 'ON' : 'off'}.</b>
        <span class="muted">They install updates on their own schedule, separately from this tool.</span>
      </div>
      <ul>
        {#each auto.units as u (u.unit)}
          <li>
            {#if oninspect}<button class="name" onclick={() => oninspect(u.unit)} title="See what this is"><code>{u.unit}</code></button>{:else}<code>{u.unit}</code>{/if} {serviceState(u).label}{u.enabled ? `, ${u.enabled}` : ''}
            {#if canControl && onaction && !protection[u.unit]}
              {#if u.active === 'active'}<button class="mini" disabled={busy} onclick={() => act(u.unit, 'stop')}>Stop</button>{/if}
              {#if u.enabled === 'enabled'}<button class="mini" disabled={busy} onclick={() => act(u.unit, 'disable')}>Disable</button>{/if}
            {/if}
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  <div class="filters" role="group" aria-label="Filter services">
    {#each filters as f (f)}
      <button class="chip" class:active={filter === f} aria-pressed={filter === f} onclick={() => (filter = f)}>{LABELS[f]} <span>{counts[f]}</span></button>
    {/each}
  </div>

  {#if canControl && busy}
    <p class="paused" role="status">Controls are paused while a job is running or the queue is held. They come back when it finishes.</p>
  {/if}

  {#if shown.length === 0}
    <p class="muted">No services match.</p>
  {:else}
    <div class="scroll">
      <table>
        <thead><tr><th>Service</th><th>State</th><th>At boot</th><th>What it is</th>{#if canControl}<th>Control</th>{/if}</tr></thead>
        <tbody>
          {#each shown as s (s.unit)}
            {@const st = serviceState(s)}
            {@const prot = protection[s.unit]}
            <tr>
              <td>{#if oninspect}<button class="name" onclick={() => oninspect(s.unit)} title="See what this is"><code>{s.unit}</code></button>{:else}<code>{s.unit}</code>{/if}</td>
              <td><span class="state {st.tone}">{st.label}</span></td>
              <td class="muted">{s.enabled ?? '–'}</td>
              <td class="desc">{s.description}</td>
              {#if canControl}
                <td class="ctl">
                  {#if prot?.level === 'blocked'}
                    <span class="locked" title={prot.text}>Protected</span>
                  {:else}
                    {#if s.active === 'active'}
                      <button class="mini" disabled={busy} onclick={() => act(s.unit, 'stop')}>Stop</button>
                      <button class="mini" disabled={busy} onclick={() => act(s.unit, 'restart')}>Restart</button>
                    {:else}
                      <button class="mini" disabled={busy} onclick={() => act(s.unit, 'start')}>Start</button>
                    {/if}
                    {#if s.enabled === 'enabled'}
                      <button class="mini" disabled={busy} onclick={() => act(s.unit, 'disable')}>Disable</button>
                    {:else if s.enabled === 'disabled'}
                      <button class="mini" disabled={busy} onclick={() => act(s.unit, 'enable')}>Enable</button>
                    {/if}
                    {#if prot?.level === 'warn'}<span class="warn" title={prot.text}>!</span>{/if}
                  {/if}
                </td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if services.filter((s) => matchesFilter(s, filter)).length > shown.length && !query}<p class="muted">Showing the first {shown.length}. Use search to narrow the list.</p>{/if}
  {/if}
  {#if !canControl}<p class="muted">Starting and stopping services needs the Overseer daemon on this host.</p>{/if}
</Panel>

<style>
  .search {
    padding: 0.3rem 0.6rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: 0.86rem;
    min-width: 12rem;
  }
  .auto {
    border: 1px solid var(--border);
    border-left: 4px solid var(--loading);
    border-radius: 8px;
    padding: 0.55rem 0.8rem;
    margin-bottom: 0.8rem;
    background: var(--surface-2);
  }
  .auto.on {
    border-left-color: var(--restart);
  }
  .auto ul {
    margin: 0.4rem 0 0;
    padding-left: 1.1rem;
    font-size: 0.86rem;
  }
  .name {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    cursor: pointer;
    text-align: left;
  }
  .name:hover code {
    text-decoration: underline;
  }
  .paused {
    margin: 0.5rem 0 0;
    padding: 0.4rem 0.7rem;
    border-radius: 8px;
    background: var(--updates-bg);
    color: var(--updates);
    font-size: 0.86rem;
  }
  .filters {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
    margin-bottom: 0.6rem;
  }
  .chip {
    border: 1px solid var(--border);
    background: var(--surface-2);
    border-radius: 999px;
    padding: 0.2rem 0.75rem;
    cursor: pointer;
    font-size: 0.84rem;
  }
  .chip span {
    color: var(--muted);
    margin-left: 0.2rem;
  }
  .chip.active {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-text);
  }
  .chip.active span {
    color: inherit;
  }
  .scroll {
    max-height: 26rem;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: 8px;
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.86rem;
  }
  th,
  td {
    text-align: left;
    padding: 0.28rem 0.55rem;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  th {
    position: sticky;
    top: 0;
    background: var(--surface);
    color: var(--muted);
    font-weight: 600;
  }
  .desc {
    color: var(--muted);
  }
  .muted {
    color: var(--muted);
    font-size: 0.84rem;
  }
  .state {
    font-weight: 600;
    white-space: nowrap;
  }
  .state.ok {
    color: var(--ok);
  }
  .state.down {
    color: var(--down);
  }
  .state.muted {
    color: var(--muted);
  }
  .state.info {
    color: var(--updates);
  }
  .ctl {
    white-space: nowrap;
  }
  .mini {
    border: 1px solid var(--border);
    background: var(--surface-2);
    border-radius: 6px;
    padding: 0.1rem 0.5rem;
    margin-right: 0.25rem;
    font-size: 0.78rem;
    cursor: pointer;
  }
  .mini:hover:not(:disabled) {
    border-color: var(--accent);
  }
  .mini:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .locked {
    color: var(--muted);
    font-size: 0.8rem;
  }
  .warn {
    color: var(--restart);
    font-weight: 700;
    cursor: help;
  }
</style>

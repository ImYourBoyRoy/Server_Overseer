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
    <input class="svc-search" type="search" placeholder="Search services" aria-label="Search services" bind:value={query} />
  {/snippet}

  {#if auto.units.length}
    <div class="svc-auto" class:svc-on={auto.on}>
      <div>
        <b>Ubuntu's own automatic updates are {auto.on ? 'on' : 'off'}.</b>
        <span class="muted small">They install updates on their own schedule, separately from this tool.</span>
      </div>
      <ul>
        {#each auto.units as u (u.unit)}
          <li>
            {#if oninspect}<button class="btn-link svc-name" onclick={() => oninspect(u.unit)} title="See what this is"><code>{u.unit}</code></button>{:else}<code>{u.unit}</code>{/if} {serviceState(u).label}{u.enabled ? `, ${u.enabled}` : ''}
            {#if canControl && onaction && !protection[u.unit]}
              {#if u.active === 'active'}<button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Stop {u.unit}" disabled={busy} onclick={() => act(u.unit, 'stop')}>Stop</button>{/if}
              {#if u.enabled === 'enabled'}<button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Disable {u.unit}" disabled={busy} onclick={() => act(u.unit, 'disable')}>Disable</button>{/if}
            {/if}
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  <div class="svc-filters" role="group" aria-label="Filter services">
    {#each filters as f (f)}
      <button class="chip-btn" aria-pressed={filter === f} onclick={() => (filter = f)}>{LABELS[f]} <span>{counts[f]}</span></button>
    {/each}
  </div>

  {#if canControl && busy}
    <p class="banner tone-info svc-paused" role="status">Controls are paused while a job is running or the queue is held. They come back when it finishes.</p>
  {/if}

  {#if shown.length === 0}
    <p class="muted small">No services match.</p>
  {:else}
    <div class="svc-scroll">
      <table class="tbl svc-table">
        <thead><tr><th scope="col">Service</th><th scope="col">State</th><th scope="col">At boot</th><th scope="col">What it is</th>{#if canControl}<th scope="col">Control</th>{/if}</tr></thead>
        <tbody>
          {#each shown as s (s.unit)}
            {@const st = serviceState(s)}
            {@const prot = protection[s.unit]}
            <tr>
              <td>{#if oninspect}<button class="btn-link svc-name" onclick={() => oninspect(s.unit)} title="See what this is"><code>{s.unit}</code></button>{:else}<code>{s.unit}</code>{/if}</td>
              <td><span class="svc-state tone-{st.tone} tone-text">{st.label}</span></td>
              <td class="muted small">{s.enabled ?? '–'}</td>
              <td class="muted">{s.description}</td>
              {#if canControl}
                <td class="svc-ctl">
                  {#if prot?.level === 'blocked'}
                    <span class="muted small" title={prot.text}>Protected</span>
                  {:else}
                    {#if s.active === 'active'}
                      <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Stop {s.unit}" disabled={busy} onclick={() => act(s.unit, 'stop')}>Stop</button>
                      <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Restart {s.unit}" disabled={busy} onclick={() => act(s.unit, 'restart')}>Restart</button>
                    {:else}
                      <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Start {s.unit}" disabled={busy} onclick={() => act(s.unit, 'start')}>Start</button>
                    {/if}
                    {#if s.enabled === 'enabled'}
                      <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Disable {s.unit}" disabled={busy} onclick={() => act(s.unit, 'disable')}>Disable</button>
                    {:else if s.enabled === 'disabled'}
                      <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="Enable {s.unit}" disabled={busy} onclick={() => act(s.unit, 'enable')}>Enable</button>
                    {/if}
                    {#if prot?.level === 'warn'}<span class="svc-warn" title={prot.text} role="img" aria-label="Caution: {prot.text}">!</span>{/if}
                  {/if}
                </td>
              {/if}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if services.filter((s) => matchesFilter(s, filter)).length > shown.length && !query}<p class="muted small">Showing the first {shown.length}. Use search to narrow the list.</p>{/if}
  {/if}
  {#if !canControl}<p class="muted small">Starting and stopping services needs the Overseer daemon on this host.</p>{/if}
</Panel>

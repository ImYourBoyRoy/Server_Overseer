<script lang="ts">
  import { onMount } from 'svelte';
  import { bundleInfo, insideApp, listHosts, probeHost } from './lib/api.ts';
  import { ago, levelOf, summarize } from './lib/derive.ts';
  import type { Level, TabId } from './lib/derive.ts';
  import { agents } from './lib/agents.svelte.ts';
  import { recordSample } from './lib/trends.ts';
  import AccountsPage from './lib/AccountsPage.svelte';
  import AddServerDialog from './lib/AddServerDialog.svelte';
  import FleetDashboard from './lib/FleetDashboard.svelte';
  import HostCard from './lib/HostCard.svelte';
  import HostDetail from './lib/HostDetail.svelte';
  import type { Fleet, Host, HostStatus } from './lib/types.ts';

  let fleet = $state<Fleet | null>(null);
  let statuses = $state<Record<string, HostStatus>>({});
  let busy = $state<Record<string, boolean>>({});
  let selected = $state<string | null>(null);
  /** What the main pane shows: the whole fleet, the account store, or one server. */
  let mode = $state<'fleet' | 'accounts' | 'host'>('fleet');
  let bundleVersion = $state<string | null>(null);
  let bundleSignature = $state<string | null>(null);
  /** Bumped when accounts change, so pages that show them reload. */
  let accountsVersion = $state(0);
  let fatal = $state<string | null>(null);
  let now = $state(Date.now());
  let dialog = $state<{ kind: 'add' } | { kind: 'install'; id: string } | null>(null);

  const hosts = $derived(fleet?.hosts ?? []);
  const current = $derived(hosts.find((h) => h.id === selected) ?? null);
  const summary = $derived(summarize(hosts.map((h) => statuses[h.id]), hosts.length));
  /** Every address the app already knows for a server, so discovery does not offer it again. */
  const knownAddresses = $derived([...hosts.flatMap((h) => h.addresses.map((a) => a.addr)), ...Object.values(statuses).flatMap((s) => s.own_addresses.map((a) => a.addr))]);
  /** Clicking a count in the top bar narrows the list to hosts in that state. */
  let filter = $state<Level | null>(null);
  const shown = $derived(filter ? hosts.filter((h) => levelOf(statuses[h.id], busy[h.id]) === filter) : hosts);
  const noServers = $derived(hosts.length > 0 && hosts.every((h) => h.local));
  /** A tab to open when a host is chosen from the fleet page's "needs you" list; the host remembers its own tab otherwise. */
  let openTab = $state<TabId | null>(null);
  function pickHost(id: string, tab?: TabId) {
    selected = id;
    openTab = tab ?? null;
    mode = 'host';
  }
  const toggle = (l: Level) => (filter = filter === l ? null : l);
  const sourceName = $derived(fleet?.inventory_path ? (fleet.inventory_path.endsWith('/config/inventory.yaml') ? 'the Server_Manager inventory' : fleet.inventory_path) : 'no inventory');
  const anyBusy = $derived(Object.values(busy).some(Boolean));
  const newest = $derived(Math.max(0, ...Object.values(statuses).map((s) => s.checked_at)));

  function failed(id: string, message: string): HostStatus {
    return { id, ok: false, error: message, error_kind: 'other', via: null, tests: [], facts: null, updates: [], services: [], timers: [], ports: [], containers: [], vms: [], own_addresses: [], disks: [], procs: [], busy_cpu: [], sessions: [], restart: null, plan: null, checked_at: Math.round(Date.now() / 1000) };
  }

  /** The status check for one host by id, for pages that wait on a server (a restart, a shutdown). */
  async function probeById(id: string): Promise<HostStatus> {
    const host = fleet?.hosts.find((h) => h.id === id);
    if (host) await refreshHost(host);
    return statuses[id] ?? failed(id, 'unknown host');
  }
  let refreshingAll = $state(false);

  async function refreshHost(host: Host) {
    busy[host.id] = true;
    try {
      statuses[host.id] = await probeHost(host.id);
      recordSample(host.id, statuses[host.id]);
    } catch (e) {
      statuses[host.id] = failed(host.id, String(e));
    } finally {
      busy[host.id] = false;
    }
  }

  /** Re-read the host list (after adding or removing a server) and optionally select one. */
  async function reload(select?: string | null) {
    try {
      fleet = await listHosts();
      if (select && fleet.hosts.some((h) => h.id === select)) selected = select;
      else if (selected && !fleet.hosts.some((h) => h.id === selected)) selected = fleet.hosts[0]?.id ?? null;
      const target = fleet.hosts.find((h) => h.id === (select ?? selected));
      if (target) await refreshHost(target);
    } catch (e) {
      fatal = String(e);
    }
  }

  /** Accounts changed: a different SSH user may now apply, so re-read the host list. */
  async function accountsChanged() {
    accountsVersion += 1;
    try {
      fleet = await listHosts();
    } catch (e) {
      fatal = String(e);
    }
  }

  async function dialogClosed(changed: string | null) {
    dialog = null;
    if (changed) await reload(changed);
  }

  /** Refresh every host that has status checks turned on. A host with them off is only read when asked. */
  async function refreshAll() {
    refreshingAll = true;
    try {
      await Promise.all(hosts.filter((h) => h.monitor).map(refreshHost));
    } finally {
      refreshingAll = false;
    }
  }

  /** Hosts set to refresh on a schedule, checked once a minute. */
  function refreshDue() {
    const nowSec = Date.now() / 1000;
    for (const h of hosts) {
      if (!h.monitor || h.refresh_minutes <= 0 || busy[h.id]) continue;
      const last = statuses[h.id]?.checked_at ?? 0;
      if (nowSec - last >= h.refresh_minutes * 60) void refreshHost(h);
    }
  }

  onMount(() => {
    agents.start();
    const timer = setInterval(() => {
      now = Date.now();
      refreshDue();
    }, 30_000);
    (async () => {
      if (!insideApp()) {
        fatal = 'Open this from the Server Overseer app. A plain browser has no connection to your servers.';
        return;
      }
      try {
        fleet = await listHosts();
        selected = fleet.hosts[0]?.id ?? null;
        bundleInfo().then((b) => {
          bundleVersion = b.version;
          bundleSignature = b.signature;
        }).catch(() => {});
        await refreshAll();
      } catch (e) {
        fatal = String(e);
      }
    })();
    return () => clearInterval(timer);
  });
</script>

<div class="shell">
  <header class="bar">
    <div class="brand">
      <h1>Server Overseer</h1>
    </div>
    <div class="summary" role="group" aria-label="Filter hosts by state" aria-live="polite">
      {#if fleet}
        <span class="total"><b>{summary.total}</b> {summary.total === 1 ? 'host' : 'hosts'}</span>
        {#if summary.down}<button class="s down" aria-pressed={filter === 'down'} onclick={() => toggle('down')}><b>{summary.down}</b> unreachable</button>{/if}
        {#if summary.restart}<button class="s restart" aria-pressed={filter === 'restart'} onclick={() => toggle('restart')}><b>{summary.restart}</b> need a restart</button>{/if}
        {#if summary.updates}<button class="s updates" aria-pressed={filter === 'updates'} onclick={() => toggle('updates')}><b>{summary.updates}</b> with updates</button>{/if}
        {#if summary.ok}<button class="s ok" aria-pressed={filter === 'ok'} onclick={() => toggle('ok')}><b>{summary.ok}</b> up to date</button>{/if}
        {#if agents.pending.length}<button class="s restart" onclick={() => (mode = 'fleet')}><b>{agents.pending.length}</b> agent request{agents.pending.length === 1 ? '' : 's'} waiting</button>{/if}
        {#if summary.pending}<span class="s pending"><b>{summary.pending}</b> checking</span>{/if}
        {#if filter}<button class="clear" onclick={() => (filter = null)}>Show all</button>{/if}
      {/if}
    </div>
    <div class="right">
      {#if newest}<span class="when">Checked {ago(newest, now)}</span>{/if}
      <button class="btn secondary" onclick={() => (dialog = { kind: 'add' })} disabled={!fleet}>Add server</button>
      <button class="btn" onclick={refreshAll} disabled={anyBusy || !fleet}>{anyBusy ? 'Checking…' : 'Refresh all'}</button>
    </div>
  </header>

  {#if fatal}
    <main class="center"><p class="fatal" role="alert">{fatal}</p></main>
  {:else if !fleet}
    <main class="center"><p class="muted">Loading the host list…</p></main>
  {:else}
    {#if fleet.warning}<p class="warn" role="status">{fleet.warning}</p>{/if}
    <div class="body">
      <nav class="list" aria-label="Servers">
        <div class="views" role="group" aria-label="Views">
          <button class="view" class:on={mode === 'fleet'} aria-pressed={mode === 'fleet'} onclick={() => (mode = 'fleet')}><span aria-hidden="true">▦</span> Fleet overview</button>
          <button class="view" class:on={mode === 'accounts'} aria-pressed={mode === 'accounts'} onclick={() => (mode = 'accounts')}><span aria-hidden="true">⚿</span> Accounts</button>
        </div>
        {#each shown as host (host.id)}
          <HostCard {host} status={statuses[host.id]} busy={!!busy[host.id]} selected={mode === 'host' && host.id === selected} onselect={pickHost} />
        {:else}
          <p class="muted none">No host is in that state right now.</p>
        {/each}
        {#if noServers}
          <div class="first">
            <p><b>No servers yet.</b> Add one to see its updates, services and ports, and to install the daemon.</p>
            <button class="btn" onclick={() => (dialog = { kind: 'add' })}>Add your first server</button>
          </div>
        {/if}
        <p class="src muted" title={fleet.inventory_path ?? ''}>Listed from {sourceName}.</p>
      </nav>
      <main class="pane">
        {#if mode === 'fleet'}
          <FleetDashboard {hosts} {statuses} {busy} {now} {bundleVersion} {bundleSignature} {accountsVersion} onselect={pickHost} onaccounts={() => (mode = 'accounts')} onprobe={probeById} onrefresh={refreshAll} onadd={() => (dialog = { kind: 'add' })} refreshing={refreshingAll} />
        {:else if mode === 'accounts'}
          <AccountsPage {hosts} onchanged={accountsChanged} />
        {:else if current}
          {#key current.id}
            <HostDetail host={current} status={statuses[current.id]} busy={!!busy[current.id]} {now} onrefresh={() => refreshHost(current)} oninstall={() => (dialog = { kind: 'install', id: current.id })} onremoved={() => reload()} onchanged={() => reload(current.id)} initialTab={openTab} />
          {/key}
        {/if}
      </main>
    </div>
  {/if}
</div>

{#if dialog}
  <AddServerDialog existingId={dialog.kind === 'install' ? dialog.id : null} knownEngine={dialog.kind === 'install' ? (statuses[dialog.id]?.facts?.update_clean ?? '') : ''} {knownAddresses} onclose={dialogClosed} />
{/if}

<style>
  .shell {
    display: flex;
    flex-direction: column;
    height: 100%;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 1.2rem;
    flex-wrap: wrap;
    padding: 0.7rem 1.1rem;
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }
  .brand {
    display: flex;
    align-items: baseline;
    gap: 0.6rem;
  }
  h1 {
    margin: 0;
    font-size: 1.15rem;
  }
  .summary {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem 1rem;
    font-size: 0.88rem;
    color: var(--muted);
  }
  .summary {
    align-items: center;
  }
  .summary b {
    color: var(--text);
  }
  .s {
    font: inherit;
    font-size: 0.86rem;
    color: var(--muted);
    background: none;
    border: 1px solid transparent;
    border-radius: 999px;
    padding: 0.1rem 0.6rem;
  }
  button.s {
    cursor: pointer;
  }
  button.s:hover {
    border-color: var(--border);
  }
  button.s[aria-pressed='true'] {
    border-color: var(--accent);
    background: var(--surface-2);
  }
  .clear {
    background: none;
    border: 0;
    color: var(--accent);
    font: inherit;
    font-size: 0.84rem;
    font-weight: 600;
    cursor: pointer;
  }
  .views {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
    padding-bottom: 0.6rem;
    margin-bottom: 0.2rem;
    border-bottom: 1px solid var(--border);
  }
  .view {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    width: 100%;
    text-align: left;
    padding: 0.5rem 0.75rem;
    border-radius: 8px;
    border: 1px solid transparent;
    background: none;
    color: var(--text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  .view:hover {
    background: var(--surface-2);
  }
  .view.on {
    background: var(--surface-2);
    border-color: var(--accent);
  }
  .none {
    font-size: 0.88rem;
    padding: 0.5rem;
  }
  .first {
    padding: 0.9rem;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    font-size: 0.9rem;
  }
  .first p {
    margin: 0;
  }
  .s.restart b {
    color: var(--restart);
  }
  .s.updates b {
    color: var(--updates);
  }
  .s.down b {
    color: var(--down);
  }
  .s.ok b {
    color: var(--ok);
  }
  .right {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: 0.8rem;
  }
  .when {
    font-size: 0.85rem;
    color: var(--muted);
  }
  .btn {
    padding: 0.4rem 0.9rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font-weight: 600;
    cursor: pointer;
  }
  .btn.secondary {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  .btn:disabled {
    opacity: 0.6;
    cursor: progress;
  }
  .body {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(280px, 340px) 1fr;
  }
  .list {
    overflow-y: auto;
    padding: 1rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    border-right: 1px solid var(--border);
  }
  .pane {
    overflow: hidden;
    min-height: 0;
  }
  .center {
    flex: 1;
    display: grid;
    place-items: center;
    padding: 2rem;
  }
  .fatal {
    max-width: 38rem;
    color: var(--down);
    background: var(--down-bg);
    padding: 1rem 1.2rem;
    border-radius: var(--radius);
  }
  .warn {
    margin: 0;
    padding: 0.5rem 1.1rem;
    background: var(--restart-bg);
    color: var(--restart);
    font-size: 0.88rem;
  }
  .muted {
    color: var(--muted);
  }
  .src {
    font-size: 0.78rem;
    margin: 0.4rem 0 0;
    word-break: break-all;
  }
  @media (max-width: 760px) {
    .body {
      grid-template-columns: 1fr;
      grid-template-rows: auto 1fr;
    }
    .list {
      border-right: none;
      border-bottom: 1px solid var(--border);
      max-height: 40vh;
    }
  }
</style>

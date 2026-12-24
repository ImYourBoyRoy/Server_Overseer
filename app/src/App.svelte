<script lang="ts">
  import { onMount } from 'svelte';
  import { bundleInfo, insideApp, listHosts, probeHost } from './lib/api.ts';
  import { ago, levelOf, summarize } from './lib/derive.ts';
  import type { Level, TabId } from './lib/derive.ts';
  import { agents } from './lib/agents.svelte.ts';
  import { importWindowTrends } from './lib/localdata.ts';
  import AccountsPage from './lib/AccountsPage.svelte';
  import AddServerDialog from './lib/AddServerDialog.svelte';
  import CopySettingsDialog from './lib/CopySettingsDialog.svelte';
  import UpdateDialog from './lib/UpdateDialog.svelte';
  import { appUpdate } from './lib/appupdate.svelte.ts';
  import { updateChip } from './lib/appupdate.ts';
  import { copyDialog } from './lib/copydialog.svelte.ts';
  import ServiceBulkDialog from './lib/ServiceBulkDialog.svelte';
  import { serviceDialog } from './lib/servicedialog.svelte.ts';
  import FleetDashboard from './lib/FleetDashboard.svelte';
  import NetTestPage from './lib/NetTestPage.svelte';
  import HostCard from './lib/HostCard.svelte';
  import HostDetail from './lib/HostDetail.svelte';
  import type { Fleet, Host, HostStatus } from './lib/types.ts';

  let fleet = $state<Fleet | null>(null);
  let statuses = $state<Record<string, HostStatus>>({});
  let busy = $state<Record<string, boolean>>({});
  let selected = $state<string | null>(null);
  /** What the main pane shows: the whole fleet, the account store, or one server. */
  let mode = $state<'fleet' | 'accounts' | 'nettest' | 'host'>('fleet');
  let bundleVersion = $state<string | null>(null);
  let bundleSignature = $state<string | null>(null);
  /** Bumped when accounts change, so pages that show them reload. */
  let accountsVersion = $state(0);
  let fatal = $state<string | null>(null);
  let now = $state(Date.now());
  let updateOpen = $state(false);
  const chip = $derived(updateChip(appUpdate.state));
  const appVersion = $derived(appUpdate.state?.current_version ?? null);
  let dialog = $state<{ kind: 'add' } | { kind: 'install'; id: string } | null>(null);

  const hosts = $derived(fleet?.hosts ?? []);
  const current = $derived(hosts.find((h) => h.id === selected) ?? null);
  const summary = $derived(summarize(hosts.map((h) => statuses[h.id]), hosts.length));
  /** Every address the app already knows for a server, so discovery does not offer it again. */
  const knownAddresses = $derived([...hosts.flatMap((h) => h.addresses.map((a) => a.addr)), ...Object.values(statuses).flatMap((s) => s.own_addresses.map((a) => a.addr))]);
  /** Clicking a count in the top bar narrows the list to hosts in that state. */
  let filter = $state<Level | null>(null);
  const shown = $derived(filter ? hosts.filter((h) => levelOf(statuses[h.id], busy[h.id]) === filter) : hosts);
  const noServers = $derived(fleet != null && hosts.every((h) => h.local));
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
    return { id, ok: false, error: message, error_kind: 'other', via: null, tests: [], facts: null, updates: [], services: [], timers: [], ports: [], containers: [], vms: [], own_addresses: [], disks: [], procs: [], busy_cpu: [], sessions: [], checked_at: Math.round(Date.now() / 1000) };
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
    void appUpdate.start();
    void importWindowTrends();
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

<div class="app-shell">
  <header class="app-bar">
    <div class="app-brand">
      <h1 class="app-h1">Server Overseer</h1>
    </div>
    <div class="app-summary" role="group" aria-label="Filter hosts by state" aria-live="polite">
      {#if fleet}
        <span><b>{summary.total}</b> {summary.total === 1 ? 'host' : 'hosts'}</span>
        {#if summary.down}<button class="app-s tone-down" aria-pressed={filter === 'down'} onclick={() => toggle('down')}><b>{summary.down}</b> unreachable</button>{/if}
        {#if summary.restart}<button class="app-s tone-restart" aria-pressed={filter === 'restart'} onclick={() => toggle('restart')}><b>{summary.restart}</b> need a restart</button>{/if}
        {#if summary.updates}<button class="app-s tone-updates" aria-pressed={filter === 'updates'} onclick={() => toggle('updates')}><b>{summary.updates}</b> with updates</button>{/if}
        {#if summary.ok}<button class="app-s tone-ok" aria-pressed={filter === 'ok'} onclick={() => toggle('ok')}><b>{summary.ok}</b> up to date</button>{/if}
        {#if agents.pending.length}<button class="app-s tone-restart" onclick={() => (mode = 'fleet')}><b>{agents.pending.length}</b> agent request{agents.pending.length === 1 ? '' : 's'} waiting</button>{/if}
        {#if chip}<button class="app-s upd-chip tone-{chip.tone}" onclick={() => (updateOpen = true)}>{chip.text}</button>{/if}
        {#if summary.pending}<span class="app-s"><b>{summary.pending}</b> checking</span>{/if}
        {#if filter}<button class="btn-link app-clear" onclick={() => (filter = null)}>Show all</button>{/if}
      {/if}
    </div>
    <div class="app-right">
      {#if newest}<span class="app-when">Checked {ago(newest, now)}</span>{/if}
      <button class="btn btn-secondary" onclick={() => (dialog = { kind: 'add' })} disabled={!fleet}>Add server</button>
      <button class="btn" onclick={refreshAll} disabled={anyBusy || !fleet}>{anyBusy ? 'Checking…' : 'Refresh all'}</button>
    </div>
  </header>

  {#if fatal}
    <main class="app-center"><p class="banner tone-down app-fatal" role="alert">{fatal}</p></main>
  {:else if !fleet}
    <main class="app-center"><p class="muted">Loading the host list…</p></main>
  {:else}
    {#if fleet.warning}<p class="banner tone-warn app-notice" role="status">{fleet.warning}</p>{/if}
    {#if appUpdate.state?.just_updated}
      <p class="banner tone-ok app-notice upd-notice" role="status">
        <span>Server Overseer was updated from {appUpdate.state.just_updated} to {appUpdate.state.current_version}. A server whose daemon is older than this app's now shows as outdated on the Fleet overview.</span>
        <button class="btn btn-secondary" onclick={() => appUpdate.dismiss()}>Dismiss</button>
      </p>
    {/if}
    <div class="app-body">
      <nav class="app-list" aria-label="Servers">
        <div class="app-views" role="group" aria-label="Views">
          <button class="app-view" class:is-on={mode === 'fleet'} aria-pressed={mode === 'fleet'} onclick={() => (mode = 'fleet')}><span aria-hidden="true">▦</span> Fleet overview</button>
          <button class="app-view" class:is-on={mode === 'accounts'} aria-pressed={mode === 'accounts'} onclick={() => (mode = 'accounts')}><span aria-hidden="true">⚿</span> Accounts</button>
          <button class="app-view" class:is-on={mode === 'nettest'} aria-pressed={mode === 'nettest'} onclick={() => (mode = 'nettest')}><span aria-hidden="true">⇄</span> Network tests</button>
        </div>
        {#each shown as host (host.id)}
          <HostCard {host} status={statuses[host.id]} busy={!!busy[host.id]} selected={mode === 'host' && host.id === selected} onselect={pickHost} />
        {:else}
          <p class="muted app-none">No host is in that state right now.</p>
        {/each}
        {#if noServers}
          <div class="dashed app-first">
            <p><b>No servers yet.</b> Add one to see its updates, services and ports, and to install the daemon.</p>
            <button class="btn" onclick={() => (dialog = { kind: 'add' })}>Add your first server</button>
          </div>
        {/if}
        <p class="muted app-src" title={fleet.inventory_path ?? ''}>Listed from {sourceName}.</p>
        {#if appVersion}<p class="muted upd-foot">Server Overseer {appVersion} · <button class="btn-link" onclick={() => (updateOpen = true)}>Check for updates</button></p>{/if}
      </nav>
      <main class="app-pane">
        {#if mode === 'fleet'}
          <FleetDashboard {hosts} {statuses} {busy} {now} {bundleVersion} {bundleSignature} {accountsVersion} onselect={pickHost} onaccounts={() => (mode = 'accounts')} onnettest={() => (mode = 'nettest')} onprobe={probeById} onrefresh={refreshAll} onadd={() => (dialog = { kind: 'add' })} refreshing={refreshingAll} />
        {:else if mode === 'accounts'}
          <AccountsPage {hosts} onchanged={accountsChanged} />
        {:else if mode === 'nettest'}
          <NetTestPage {hosts} {statuses} {now} />
        {:else if current}
          {#key current.id}
            <HostDetail host={current} status={statuses[current.id]} busy={!!busy[current.id]} {now} onrefresh={() => refreshHost(current)} oninstall={() => (dialog = { kind: 'install', id: current.id })} onremoved={() => reload()} onchanged={() => reload(current.id)} initialTab={openTab} />
          {/key}
        {/if}
      </main>
    </div>
  {/if}
</div>

<UpdateDialog open={updateOpen} {now} onclose={() => (updateOpen = false)} />

{#if copyDialog.request}
  {#key copyDialog.request}
    <CopySettingsDialog request={copyDialog.request} {hosts} {statuses} onprobe={probeById} onclose={() => copyDialog.close()} />
  {/key}
{/if}

{#if serviceDialog.request}
  {#key serviceDialog.request}
    <ServiceBulkDialog request={serviceDialog.request} {hosts} {statuses} onprobe={probeById} onclose={() => serviceDialog.close()} />
  {/key}
{/if}

{#if dialog}
  {@const d = dialog}
  <AddServerDialog existingId={dialog.kind === 'install' ? dialog.id : null} knownUser={d.kind === 'install' ? (hosts.find((h) => h.id === d.id)?.user ?? '') : ''} {knownAddresses} onclose={dialogClosed} />
{/if}

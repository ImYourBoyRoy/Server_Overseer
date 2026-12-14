<script lang="ts">
  import { onMount } from 'svelte';
  import { registryRemove, rulesAll, uninstallDaemon, uninstallDaemonSaved } from './api.ts';
  import RulesTab from './RulesTab.svelte';
  import ActivityTab from './ActivityTab.svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import ConnectionPanel from './ConnectionPanel.svelte';
  import { viewFor } from './daemon.svelte.ts';
  import { accountRemoval, attention, busyReport, type BusyItem, type BusyReport, DEFAULT_RULES, shutsVmsDown, fullestDisk, autoUpdateState, groupPorts, levelOf, restartNeeded, type TabId } from './derive.ts';
  import OverviewTab from './OverviewTab.svelte';
  import PortsPanel from './PortsPanel.svelte';
  import { getPref, setPref } from './prefs.ts';
  import RunningPanel from './RunningPanel.svelte';
  import SchedulesTab from './SchedulesTab.svelte';
  import ServicesTab from './ServicesTab.svelte';
  import StatusPill from './StatusPill.svelte';
  import SudoDialog from './SudoDialog.svelte';
  import Tabs from './Tabs.svelte';
  import UpdatesTab from './UpdatesTab.svelte';
  import ChangesTab from './ChangesTab.svelte';
  import type { BusyRules, Host, HostStatus, TabDef } from './types.ts';

  // The app creates one of these per selected host (keyed by host id), so state here starts fresh per host.
  let {
    host,
    status,
    busy,
    now,
    onrefresh,
    oninstall,
    onremoved,
    onchanged,
    initialTab = null,
  }: {
    host: Host;
    status: HostStatus | undefined;
    busy: boolean;
    now: number;
    onrefresh: () => void;
    oninstall: () => void;
    onremoved: () => void;
    onchanged: () => void;
    initialTab?: TabId | null;
  } = $props();

  const view = $derived(viewFor(host.id));
  const managed = $derived(view.availability === 'ready');
  const level = $derived(levelOf(status, busy));
  const ok = $derived(!!status?.ok);

  // ---- the daemon: one poller for the whole host view, shared by every tab ----
  $effect(() => {
    view.start();
    return () => view.stop();
  });

  // ---- tabs ----
  // Remembered per host. The app keys this component by host, so the starting tab is read once, here.
  const tabKey = () => `tab.${host.id}`;
  // The page is keyed by host, so the first value is the one wanted.
  // svelte-ignore state_referenced_locally
  let active = $state<TabId>(initialTab ?? (getPref(tabKey()) as TabId | null) ?? 'overview');

  const failed = $derived(status?.services.filter((s) => s.active === 'failed').length ?? 0);
  const netPorts = $derived(status ? groupPorts(status.ports).filter((r) => r.scope === 'network').length : 0);
  const workloads = $derived((status?.containers.length ?? 0) + (status?.vms.length ?? 0));
  const verdict = $derived(managed ? (view.verdict?.doc.restart ?? null) : null);
  const restartAction = $derived(verdict?.action ?? (restartNeeded(status) ? 'reboot' : 'none'));
  const autoOn = $derived(status ? autoUpdateState([...status.services, ...status.timers]).on : false);
  const updateTotal = $derived(status?.updates.length ?? 0);
  const securityTotal = $derived(status?.updates.filter((u) => /security/i.test(u.repo)).length ?? 0);
  const failedNames = $derived(status?.services.filter((s) => s.active === 'failed').map((s) => s.unit) ?? []);

  // ---- what is busy, and the rules for when a restart is acceptable ----
  let rules = $state<BusyRules>(DEFAULT_RULES);
  let rulesSaved = $state(false);
  // With the daemon, the host's own report and rules are the truth; without it, this window's reading of the last check.
  const hostRules = $derived(view.availability === 'ready' && view.policy ? view.policy.policy.busy : rules);
  const activity = $derived.by((): BusyReport => {
    if (view.availability === 'ready' && view.busyNow) {
      const items = view.busyNow.items as BusyItem[];
      return { items, busy: items.length > 0, blocking: view.busyNow.blocking };
    }
    return busyReport(status, rules, view.status?.running?.summary ?? null);
  });

  onMount(() => {
    rulesAll()
      .then((all) => {
        const mine = all[host.id];
        if (mine) {
          rules = mine;
          rulesSaved = true;
        }
      })
      .catch(() => {});
  });

  const items = $derived(
    attention({
      reachable: status ? status.ok : undefined,
      restart: restartAction,
      restartServices: verdict?.services.length ?? 0,
      updates: updateTotal,
      failedServices: failed,
      failedNames,
      diskPercent: fullestDisk(status)?.percent ?? null,
      diskMount: fullestDisk(status)?.mount,
      securityUpdates: securityTotal,
      daemon: view.availability === 'ready' ? 'ready' : view.availability === 'not_installed' ? 'not_installed' : view.availability === 'checking' ? 'checking' : 'other',
      held: view.status?.held ?? false,
      runningJob: view.status?.running?.summary ?? null,
      autoUpdatesOn: autoOn,
      isLocal: host.local,
    }),
  );

  const tasks = $derived(items.filter((i) => !i.quiet));

  const tabs = $derived.by<TabDef[]>(() => {
    const worst = tasks.some((i) => i.tone === 'down') ? 'down' : tasks.some((i) => i.tone === 'warn') ? 'warn' : 'info';
    const list: TabDef[] = [{ id: 'overview', label: 'Overview', badge: tasks.length ? String(tasks.length) : undefined, tone: worst }];
    if (ok) {
      list.push({ id: 'updates', label: 'Updates', badge: updateTotal ? String(updateTotal) : undefined, tone: restartAction !== 'none' ? 'warn' : 'info' });
      list.push({ id: 'services', label: 'Services', badge: failed ? `${failed} failed` : String(status?.services.length ?? 0), tone: failed ? 'down' : 'muted' });
      list.push({ id: 'network', label: 'Network', badge: String(netPorts), tone: 'muted' });
      if (workloads) list.push({ id: 'running', label: 'Running', badge: String(workloads), tone: 'muted' });
      if (!host.local) list.push({ id: 'rules', label: 'Rules', badge: view.policy?.problems.length ? '!' : view.policy ? String(view.policy.policy.before_reboot.length + view.policy.policy.after_reboot.length || '') : undefined, tone: view.policy?.problems.length ? 'down' : 'muted' });
      list.push({ id: 'schedules', label: 'Schedules', badge: 'preview', tone: 'muted' });
    }
    // The change history is kept on this computer, so it is there even while the server cannot be reached.
    list.push({ id: 'changes', label: 'Changes', tone: 'muted' });
    if (!host.local) list.push({ id: 'connection', label: 'Connection', badge: status && !status.ok ? '!' : undefined, tone: 'down' });
    if (managed) list.push({ id: 'activity', label: 'Activity', badge: view.status?.running ? 'running' : undefined, tone: 'info' });
    return list;
  });
  const current = $derived<TabId>(tabs.some((t) => t.id === active) ? active : 'overview');

  function select(id: string) {
    active = id as TabId;
    setPref(tabKey(), id);
  }

  // ---- removing the daemon, and forgetting a server added here ----
  let uninstallOpen = $state(false);
  let purge = $state(false);
  let removeAccount = $state(false);
  const removal = $derived(accountRemoval(view.status?.account));
  let removeOpen = $state(false);
  let removeError = $state('');

  async function removeServer() {
    removeOpen = false;
    try {
      await registryRemove(host.id);
      onremoved();
    } catch (e) {
      removeError = String(e);
    }
  }

  // ---- service control lives in the Services tab (list, drawer, confirmation); here only the job end is watched ----
  let seenJob: string | null = null;
  let seenFor = '';

  // When a job finishes, re-read the host so the lists show the new state.
  $effect(() => {
    if (seenFor !== host.id) {
      seenFor = host.id;
      seenJob = null;
    }
    const j = view.jobs[0];
    if (!j || j.state === 'running') return;
    if (seenJob === null) {
      seenJob = j.id;
      return;
    }
    if (j.id !== seenJob) {
      seenJob = j.id;
      onrefresh();
    }
  });
</script>

<article class="host-detail">
  <header class="host-head">
    <div>
      <h2 class="host-h2">{host.name}</h2>
      <p class="host-sub">
        {host.role || 'server'}{host.local ? '' : ` · ${host.user}@${host.addresses.find((a) => a.enabled)?.addr ?? host.addresses[0]?.addr ?? ''}`}
        <span class="badge badge-sq fw-regular">{host.source === 'app' ? 'added here' : host.source === 'inventory' ? 'Server_Manager inventory' : 'this device'}</span>
      </p>
    </div>
    <div class="flex-row">
      <StatusPill {level} />
      <button class="btn" onclick={onrefresh} disabled={busy}>{busy ? 'Checking…' : 'Refresh'}</button>
    </div>
  </header>

  {#if view.notice}
    <p class="banner host-notice tone-{view.notice.kind}" role={view.notice.kind === 'error' ? 'alert' : 'status'}>
      {view.notice.text}
      {#if view.notice.kind === 'info' && managed && current !== 'activity'}<button class="host-link" onclick={() => select('activity')}>View activity</button>{/if}
    </p>
  {/if}

  <Tabs {tabs} active={current} onselect={select} label="{host.name} sections">
    {#if current === 'overview'}
      <OverviewTab {host} {status} {view} {items} busy={activity} rules={hostRules} vmsHandled={shutsVmsDown(view.policy?.policy ?? null)} onrules={() => select('rules')} {now} goto={select} {oninstall} onuninstall={() => (uninstallOpen = true)} />
    {:else if current === 'updates' && status?.ok}
      <UpdatesTab {host} {status} {view} busy={activity} policy={view.policy?.policy ?? null} goto={select} {oninstall} />
    {:else if current === 'services' && status?.ok}
      <ServicesTab {host} {status} {view} {now} goto={select} />
    {:else if current === 'network' && status?.ok}
      <PortsPanel hostId={host.id} ports={status.ports} addresses={host.addresses.filter((a) => a.enabled).map((a) => a.addr)} />
    {:else if current === 'running' && status?.ok}
      <RunningPanel containers={status.containers} vms={status.vms} addresses={host.addresses.filter((a) => a.enabled).map((a) => a.addr)} />
    {:else if current === 'rules' && status?.ok}
      <RulesTab {host} {status} {view} localRules={rules} localSaved={rulesSaved} onlocalsaved={(r, saved) => { rules = r; rulesSaved = saved; }} {oninstall} />
    {:else if current === 'schedules' && status?.ok}
      <SchedulesTab {host} {view} />
    {:else if current === 'changes'}
      <ChangesTab {host} {view} {now} />
    {:else if current === 'connection'}
      <ConnectionPanel {host} {status} {now} {onchanged} onremove={host.removable ? () => (removeOpen = true) : undefined} />
    {:else if current === 'activity'}
      <ActivityTab {host} {view} {now} {oninstall} />
    {/if}
  </Tabs>
</article>

<ConfirmDialog open={removeOpen} title="Remove {host.name} from Overseer?" confirmLabel="Remove" danger onconfirm={removeServer} oncancel={() => (removeOpen = false)}>
  <p>The app forgets this server. <b>Nothing changes on the server</b>: if the daemon is installed there, it stays installed. Uninstall it first if you want it gone.</p>
  {#if removeError}<p class="banner tone-warn">{removeError}</p>{/if}
</ConfirmDialog>

<SudoDialog open={uninstallOpen} hostId={host.id} title="Uninstall the daemon from {host.name}" runLabel="Uninstall" run={(pw) => (pw === null ? uninstallDaemonSaved(host.id, purge || removeAccount, removeAccount && removal.offer) : uninstallDaemon(host.id, purge || removeAccount, removeAccount && removal.offer, pw))} ondone={() => { uninstallOpen = false; removeAccount = false; void view.refreshAll(); onrefresh(); }} oncancel={() => (uninstallOpen = false)}>
  <p>Stops and removes the Overseer daemon and its programs from <b>{host.name}</b>. It does not touch update-clean or its policy.</p>
  <label class="host-check"><input type="checkbox" bind:checked={purge} disabled={removeAccount} /> Also delete the job history and audit log</label>
  {#if removal.offer}
    <label class="host-check"><input type="checkbox" bind:checked={removeAccount} /> {removal.sentence} <span class="muted">(also deletes the history and audit log)</span></label>
    <p class="muted">The host removes them only if nothing else uses the account or group: no running process, file, service, schedule or other user. If something does, they are kept and the log says why.</p>
  {:else if view.status?.account}
    <p class="muted">The account stays: {removal.why}</p>
  {/if}
</SudoDialog>

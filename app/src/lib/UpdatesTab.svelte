<script lang="ts">
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { busySentence, countUpdates, describe, rebootSteps, shutsVmsDown, filterUpdates, isKernelPackage, isSecurityRepo, kernelBehind, verdictOf } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import type { BusyReport, TabId } from './derive.ts';
  import type { Host, HostStatus, Policy } from './types.ts';

  let { host, status, view, busy, policy, goto, oninstall }: { host: Host; status: HostStatus; view: HostDaemon; busy: BusyReport; policy: Policy | null; goto: (t: TabId) => void; oninstall: () => void } = $props();

  type Ask = 'apply_all' | 'apply_selected' | 'restart_selected' | 'restart_all' | 'reboot';
  let ask = $state<Ask | null>(null);
  let pickedPackages = $state<Record<string, boolean>>({});
  let pickedUnits = $state<Record<string, boolean>>({});

  const managed = $derived(view.availability === 'ready');
  const plan = $derived(view.plan);
  const upgrades = $derived(plan?.apt.upgrade ?? []);
  const violations = $derived(plan?.violations ?? []);
  const chosenPackages = $derived(upgrades.map((u) => u.package).filter((n) => pickedPackages[n]));
  const verdict = $derived(view.verdict?.doc.restart ?? null);
  const unsafe = $derived(verdict?.unsafe_services ?? []);
  const restartable = $derived((verdict?.services ?? []).filter((u) => !unsafe.includes(u) && u.endsWith('.service')));
  const chosenUnits = $derived(restartable.filter((u) => pickedUnits[u]));
  const running = $derived(view.status?.running ?? null);
  const held = $derived(view.status?.held ?? false);
  const idle = $derived(!running && !view.working);
  const blockers = $derived(verdict?.blockers ?? []);
  const cleanup = $derived(plan ? [`${plan.snap.refresh.length} snap refresh(es)`, `${plan.apt.rc_purge.eligible.length} leftover config(s) to purge`, `${plan.snap.prune.length} old snap revision(s) to remove`, `${plan.apt.autoremove.length} unused package(s) to remove`] : []);

  // Without the daemon, a basic answer from plain system facts (or the engine's own report on 3.x hosts).
  const probeVerdict = $derived(verdictOf(status));
  const facts = $derived(status.facts);
  const basicReasons = $derived.by(() => {
    const out: string[] = [];
    if (!facts) return out;
    if (kernelBehind(status)) out.push(`Running kernel ${facts.kernel}; newest installed is ${facts.newest_kernel}.`);
    if (facts.reboot_required) out.push(`A package asked for a reboot${facts.reboot_pkgs.length ? ` (${facts.reboot_pkgs.join(', ')})` : ''}.`);
    return out;
  });

  // ---- the list: one table for both modes, filterable and searchable ----
  type Filter = 'all' | 'security' | 'kernel';
  let filter = $state<Filter>('all');
  let query = $state('');
  const repoOf = $derived(new Map(status.updates.map((u) => [u.package, u.repo])));
  const allRows = $derived(managed && plan ? upgrades.map((u) => ({ package: u.package, old: u.old, new: u.new, repo: repoOf.get(u.package) ?? '' })) : status.updates.map((u) => ({ package: u.package, old: u.old, new: u.new, repo: u.repo })));
  const counts = $derived(countUpdates(allRows));
  const rows = $derived(filterUpdates(allRows, filter, query));
  const chosenVisible = $derived(rows.filter((r) => pickedPackages[r.package]).length);

  function selectVisible(on: boolean) {
    for (const r of rows) pickedPackages[r.package] = on;
  }

  // ---- the banner: what a restart would mean, from the daemon's verdict or the plain facts ----
  const banner = $derived.by(() => {
    const v = managed ? verdict : probeVerdict;
    if (v) return { action: v.action, reasons: v.reasons, blockers: v.blockers ?? [], hint: '' };
    if (basicReasons.length) return { action: 'reboot' as const, reasons: basicReasons, blockers: [] as string[], hint: 'A full verdict (services, blockers, safe to reboot) needs update-clean 3.x and the daemon.' };
    return { action: 'none' as const, reasons: [] as string[], blockers: [] as string[], hint: '' };
  });
  const bannerText = { none: 'No restart needed', reboot: 'A reboot is recommended', 'restart-services': 'Some services need a restart' } as const;
  /** A reboot or a service restart interrupts whatever is running: a rule can refuse it while the host is busy. */
  const restartBlockedBy = $derived(busy.blocking ? `Blocked by this host's rule while it is busy: ${busySentence(busy.items)}. Wait, or change the rule on the Overview.` : '');
  const showRestartList = $derived(managed && !!verdict && verdict.services.length > 0);

  /** Look at what is running right now, then ask: the answer in the dialog must not be minutes old. */
  async function confirmAfterBusyCheck(what: Ask) {
    await view.loadBusy();
    ask = what;
  }

  const plannedSteps = $derived(policy ? rebootSteps(policy) : []);

  async function confirmed() {
    const what = ask;
    ask = null;
    if (!what) return;
    let ok = false;
    if (what === 'apply_all') ok = await view.run({ op: 'apply', scope: { kind: 'all' } }, 'Update started.');
    else if (what === 'apply_selected') ok = await view.run({ op: 'apply', scope: { kind: 'packages', names: chosenPackages } }, `Updating ${chosenPackages.length} package(s).`);
    else if (what === 'restart_selected') ok = await view.run({ op: 'restart_services', units: chosenUnits }, `Restarting ${chosenUnits.length} service(s).`);
    else if (what === 'restart_all') ok = await view.run({ op: 'restart_services', units: [] }, 'Restarting services that run old code.');
    else if (what === 'reboot' && view.verdict) ok = await view.run({ op: 'reboot', verdict_id: view.verdict.id }, `Reboot accepted. ${host.name} will go down shortly.`);
    if (ok) goto('activity');
    else await view.refreshHeavy();
  }

  const titles: Record<Ask, string> = { apply_all: 'Run the full update?', apply_selected: 'Update the selected packages?', restart_selected: 'Restart the selected services?', restart_all: 'Restart all services running old code?', reboot: 'Reboot this host?' };
  const labels: Record<Ask, string> = { apply_all: 'Run update', apply_selected: 'Update packages', restart_selected: 'Restart services', restart_all: 'Restart services', reboot: 'Reboot now' };
</script>

<div class="tab">
  <div class="banner {banner.action}" role="status">
    <span class="glyph" aria-hidden="true">{banner.action === 'none' ? '✓' : '↻'}</span>
    <div class="what">
      <p class="title">{bannerText[banner.action]}</p>
      {#each banner.reasons as r (r)}<p class="sub">{r}</p>{/each}
      {#each banner.blockers as b (b)}<p class="sub bad">Not safe to reboot yet: {b}</p>{/each}
      {#if banner.hint}<p class="sub">{banner.hint}</p>{/if}
      {#if banner.action !== 'none' && busy.busy}<p class="sub bad">Not a good time: {busySentence(busy.items)}.</p>{/if}
      {#if banner.action !== 'none' && busy.blocking}<p class="sub bad">Your rule for this host blocks a reboot or service restart until it is idle. Change it on the Overview (Busy right now, Rules).</p>{/if}
    </div>
    {#if managed && verdict?.action === 'reboot'}
      <button class="danger" onclick={() => confirmAfterBusyCheck('reboot')} disabled={!idle || held || busy.blocking} title={restartBlockedBy}>Reboot…</button>
    {/if}
  </div>

  {#if !managed}
    <div class="readonly">
      <p><b>Read-only.</b> {#if view.availability === 'checking'}Looking for the Overseer daemon…{:else if host.local}Updates are only listed for this device.{:else if view.availability === 'not_installed'}Updates can't be applied from here until the Overseer daemon is installed.{:else}The Overseer daemon can't be reached, so updates can't be applied. {view.problem}{/if}</p>
      {#if !host.local && view.availability === 'not_installed'}<button onclick={oninstall}>Install daemon…</button>{/if}
    </div>
  {/if}

  <section class="list" aria-labelledby="up-h">
    <div class="toolbar">
      <h3 id="up-h">Updates <span class="count">{counts.all}</span></h3>
      <div class="chips" role="group" aria-label="Show">
        <button class="chip" aria-pressed={filter === 'all'} onclick={() => (filter = 'all')}>All {counts.all}</button>
        {#if counts.security}<button class="chip" aria-pressed={filter === 'security'} onclick={() => (filter = 'security')}>Security {counts.security}</button>{/if}
        {#if counts.kernel}<button class="chip" aria-pressed={filter === 'kernel'} onclick={() => (filter = 'kernel')}>Kernel {counts.kernel}</button>{/if}
      </div>
      <input class="search" type="search" placeholder="Find a package" aria-label="Find a package" bind:value={query} />
      {#if managed}
        <div class="actions">
          <button class:secondary={chosenPackages.length === 0} onclick={() => (ask = 'apply_selected')} disabled={!idle || held || chosenPackages.length === 0 || violations.length > 0}>Update selected ({chosenPackages.length})</button>
          <button class:secondary={chosenPackages.length > 0} onclick={() => (ask = 'apply_all')} disabled={!idle || held || violations.length > 0}>Update everything…</button>
          <button class="secondary" onclick={() => view.refreshHeavy()} disabled={view.loadingPlan}>{view.loadingPlan ? 'Reading…' : 'Re-read'}</button>
        </div>
      {/if}
    </div>

    {#each violations as v, i (i)}<p class="blocker">Policy: {describe(v)}. Updates are blocked until this is resolved.</p>{/each}

    {#if managed && view.loadingPlan && !plan}
      <p class="muted">Reading the plan…</p>
    {:else if allRows.length === 0}
      <p class="empty">{(status.facts?.upgradable ?? 0) === 0 ? 'Nothing is waiting to be updated.' : `${status.facts?.upgradable} package(s) are waiting, but the list could not be read.`}</p>
    {:else if rows.length === 0}
      <p class="empty">No package matches{query ? ` “${query}”` : ''}. <button class="link" onclick={() => { filter = 'all'; query = ''; }}>Show all</button></p>
    {:else}
      <table>
        <thead>
          <tr>
            {#if managed}<th class="check"><input type="checkbox" aria-label="Select all shown" checked={chosenVisible === rows.length} indeterminate={chosenVisible > 0 && chosenVisible < rows.length} onchange={(e) => selectVisible(e.currentTarget.checked)} /></th>{/if}
            <th>Package</th><th>Version</th><th>From</th>
          </tr>
        </thead>
        <tbody>
          {#each rows as r (r.package)}
            <tr class:sec={isSecurityRepo(r.repo)}>
              {#if managed}<td class="check"><input type="checkbox" aria-label="Select {r.package}" bind:checked={pickedPackages[r.package]} /></td>{/if}
              <td><code>{r.package}</code>{#if isKernelPackage(r.package)}<span class="tag kernel">kernel</span>{/if}</td>
              <td class="ver"><span class="old">{r.old ?? 'new'}</span> <span aria-hidden="true">→</span><span class="sr"> to </span> <b>{r.new ?? ''}</b></td>
              <td>{#if isSecurityRepo(r.repo)}<span class="tag security">security</span>{:else}<span class="muted">{r.repo || '–'}</span>{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
    <p class="muted fine">{#if managed && plan}The full update also does: {cleanup.join(', ')}. It never reboots by itself.{:else}Counted by simulating an apt full-upgrade from the last package-index refresh. Nothing is installed or refreshed.{/if}</p>
  </section>

  {#if showRestartList && verdict}
    <section class="restart" aria-labelledby="rs-h">
      <h3 id="rs-h">Services running old code <span class="count">{verdict.services.length}</span></h3>
      <ul class="units">
        {#each verdict.services as unit (unit)}
          {@const ok = restartable.includes(unit)}
          <li>
            <label class:off={!ok}>
              <input type="checkbox" disabled={!ok} bind:checked={pickedUnits[unit]} />
              <code>{unit}</code>{ok ? '' : unsafe.includes(unit) ? ' (reboot only)' : ' (cannot be restarted here)'}
            </label>
          </li>
        {/each}
      </ul>
      <div class="buttons">
        <button class:secondary={chosenUnits.length === 0} onclick={() => confirmAfterBusyCheck('restart_selected')} disabled={!idle || held || chosenUnits.length === 0 || busy.blocking} title={restartBlockedBy}>Restart selected ({chosenUnits.length})</button>
        <button class:secondary={chosenUnits.length > 0} onclick={() => confirmAfterBusyCheck('restart_all')} disabled={!idle || held || restartable.length === 0 || busy.blocking} title={restartBlockedBy}>Restart all restartable</button>
      </div>
    </section>
  {/if}
</div>

<ConfirmDialog
  open={ask !== null}
  title={ask ? titles[ask] : ''}
  confirmLabel={ask ? labels[ask] : ''}
  danger={ask === 'reboot'}
  typeToConfirm={ask === 'reboot' ? host.name : ''}
  blockedReason={ask === 'reboot' && blockers.length ? `A reboot is not safe right now: ${blockers.join('; ')}` : (ask === 'reboot' || ask === 'restart_selected' || ask === 'restart_all') && busy.blocking ? restartBlockedBy : ''}
  onconfirm={confirmed}
  oncancel={() => (ask = null)}
>
  {#if ask === 'apply_all'}
    <p>This runs the full unattended update on <b>{host.name}</b>: package upgrades, cleanup, snap refresh and a health check. It does not reboot or restart anything.</p>
    <p>{upgrades.length} package(s) are waiting. {cleanup.join(', ')}.</p>
  {:else if ask === 'apply_selected'}
    <p>Update only these packages on <b>{host.name}</b>. Nothing is removed and nothing outside the plan is touched.</p>
    <ul>{#each chosenPackages as n (n)}<li><code>{n}</code></li>{/each}</ul>
  {:else if ask === 'restart_selected'}
    <p>Restart these services on <b>{host.name}</b>. Connections to them are interrupted briefly.</p>
    <ul>{#each chosenUnits as u (u)}<li><code>{u}</code></li>{/each}</ul>
  {:else if ask === 'restart_all'}
    <p>Restart every service on <b>{host.name}</b> that runs old code and can safely be restarted ({restartable.length}). Services that need a reboot are left alone.</p>
  {:else if ask === 'reboot'}
    <p><b>{host.name}</b> will go down now and come back in a few minutes. Anything running on it stops.</p>
    {#if plannedSteps.length > 1}
      <p>This host's policy runs these steps, in this order:</p>
      <ol class="steps">{#each plannedSteps as s, i (i)}<li class={s.phase}>{s.title ? `${s.title}: ` : ''}{s.text}{s.continues ? ' (carries on if it fails)' : ''}</li>{/each}</ol>
    {/if}
    {#if verdict}<ul>{#each verdict.reasons as r (r)}<li>{r}</li>{/each}</ul>{/if}
    {#each verdict?.notes ?? [] as note (note)}<p class="note">{note}</p>{/each}
    {#if (verdict?.guests_stopped_first ?? []).length}<p>Stopped first: {verdict?.guests_stopped_first.join(', ')}.</p>{/if}
  {/if}
  {#if busy.busy && (ask === 'reboot' || ask === 'restart_selected' || ask === 'restart_all')}
    <div class="busywarn" role="status">
      <p><b>This host is busy right now.</b> {ask === 'reboot' ? 'A reboot stops all of it.' : 'Restarting services can interrupt it.'}</p>
      <ul>{#each busy.items as i (i.kind + i.text + (i.detail ?? ''))}<li>{i.text}{i.detail ? `: ${i.detail}` : ''}</li>{/each}</ul>
      {#if ask === 'reboot' && busy.items.some((i) => i.kind === 'vm')}{#if shutsVmsDown(policy)}<p>This host's policy shuts the virtual machines down neatly first (step above). Nothing here kills a VM; if one does not stop in time, the reboot does not happen.</p>{:else}<p>Nothing shuts the virtual machines down for you yet: add a “Shut down virtual machines” task on the Rules tab, or shut them down neatly first (Server_Manager's <code>vm-shutdown</code>). Nothing here kills a VM.</p>{/if}{/if}
    </div>
  {/if}
</ConfirmDialog>

<style>
  .tab {
    display: flex;
    flex-direction: column;
    gap: 1.1rem;
  }
  p {
    margin: 0;
  }
  h3 {
    margin: 0;
    font-size: 1rem;
  }
  .muted {
    color: var(--muted);
  }
  .fine {
    font-size: 0.82rem;
    margin-top: 0.6rem;
  }
  .blocker {
    color: var(--down);
    margin: 0.4rem 0;
  }

  /* restart banner */
  .banner {
    display: flex;
    align-items: center;
    gap: 0.85rem;
    padding: 0.75rem 0.95rem;
    border-radius: var(--radius);
    border: 1px solid var(--border);
    background: var(--surface);
  }
  .banner.none {
    background: var(--ok-bg);
    border-color: transparent;
  }
  .banner.reboot,
  .banner.restart-services {
    background: var(--restart-bg);
    border-color: transparent;
  }
  .glyph {
    flex: none;
    width: 2rem;
    height: 2rem;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-weight: 700;
    background: var(--surface);
  }
  .banner.none .glyph {
    color: var(--ok);
  }
  .banner.reboot .glyph,
  .banner.restart-services .glyph {
    color: var(--restart);
  }
  .what {
    flex: 1;
    min-width: 0;
  }
  .title {
    font-weight: 650;
  }
  .banner.none .title {
    color: var(--ok);
  }
  .banner.reboot .title,
  .banner.restart-services .title {
    color: var(--restart);
  }
  .sub {
    font-size: 0.86rem;
    color: var(--muted);
    margin-top: 0.1rem;
  }
  .sub.bad {
    color: var(--down);
  }

  .readonly {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    padding: 0.65rem 0.95rem;
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    color: var(--muted);
    font-size: 0.9rem;
  }
  .readonly b {
    color: var(--text);
  }

  /* list */
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 0.5rem 0.8rem;
    margin-bottom: 0.7rem;
  }
  .count {
    margin-left: 0.4rem;
    font-size: 0.78rem;
    padding: 0.05em 0.55em;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-weight: 600;
  }
  .chips {
    display: flex;
    gap: 0.3rem;
  }
  .chip {
    padding: 0.2rem 0.7rem;
    border-radius: 999px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text);
    font-size: 0.82rem;
    font-weight: 500;
  }
  .chip[aria-pressed='true'] {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-text);
    font-weight: 600;
  }
  .search {
    min-width: 10rem;
    padding: 0.3rem 0.65rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 0.88rem;
  }
  .actions {
    margin-left: auto;
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
  }
  .empty {
    padding: 1.2rem 0;
    color: var(--muted);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.9rem;
  }
  th,
  td {
    text-align: left;
    padding: 0.4rem 0.6rem;
    border-bottom: 1px solid var(--border);
    overflow-wrap: anywhere;
  }
  th {
    color: var(--muted);
    font-weight: 600;
    font-size: 0.78rem;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  tr.sec td:first-child {
    box-shadow: inset 3px 0 0 var(--down);
  }
  .check {
    width: 2rem;
    padding-right: 0;
  }
  .ver .old {
    color: var(--muted);
  }
  .sr {
    position: absolute;
    left: -9999px;
  }
  .tag {
    margin-left: 0.5rem;
    font-size: 0.72rem;
    padding: 0.05em 0.5em;
    border-radius: 6px;
    font-weight: 600;
  }
  td > .tag:only-child {
    margin-left: 0;
  }
  .tag.kernel {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .tag.security {
    background: var(--down-bg);
    color: var(--down);
  }

  /* restart list */
  .units {
    list-style: none;
    margin: 0.6rem 0 0;
    padding: 0;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr));
    gap: 0.35rem 1rem;
    font-size: 0.9rem;
  }
  .off {
    color: var(--muted);
  }
  .buttons {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem;
    margin-top: 0.8rem;
  }

  button {
    padding: 0.42rem 0.95rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  button.secondary {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  button.danger {
    background: var(--down);
    border-color: var(--down);
    color: #fff;
  }
  button.link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .chip {
    white-space: nowrap;
  }
  .steps {
    margin: 0.3rem 0 0.6rem;
    padding-left: 1.3rem;
  }
  .steps li.reboot {
    font-weight: 650;
  }
  .busywarn {
    margin-top: 0.8rem;
    padding: 0.6rem 0.8rem;
    border-radius: 8px;
    background: var(--restart-bg);
    color: var(--restart);
  }
  .busywarn p {
    margin: 0.2rem 0;
  }
  .busywarn ul {
    margin: 0.3rem 0;
  }
  .note {
    color: var(--restart);
    background: var(--restart-bg);
    padding: 0.5rem 0.7rem;
    border-radius: 8px;
  }
</style>

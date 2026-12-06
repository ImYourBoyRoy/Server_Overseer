<script lang="ts">
  import ConfirmDialog from './ConfirmDialog.svelte';
  import UpdateSettingsCard from './UpdateSettingsCard.svelte';
  import { SKIPPABLE_STAGES, deviceFloors, runOptionPhrases, busySentence, countUpdates, describe, rebootSteps, shutsVmsDown, filterUpdates, isKernelPackage, isSecurityRepo, kernelBehind } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import type { BusyReport, TabId } from './derive.ts';
  import type { Host, HostStatus, Policy, SkipStage } from './types.ts';

  let { host, status, view, busy, policy, goto, oninstall }: { host: Host; status: HostStatus; view: HostDaemon; busy: BusyReport; policy: Policy | null; goto: (t: TabId) => void; oninstall: () => void } = $props();

  type Ask = 'lock_one' | 'apply_all' | 'apply_selected' | 'restart_selected' | 'restart_all' | 'reboot';
  let ask = $state<Ask | null>(null);
  let pickedPackages = $state<Record<string, boolean>>({});
  let pickedUnits = $state<Record<string, boolean>>({});
  let lockTarget = $state('');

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
  /** Why the update buttons are switched off right now, in a sentence (shown beside them, not only in a tooltip). */
  const whyNot = $derived(
    !managed ? '' : held ? 'The queue is held, so no new jobs start. Resume it on the Activity tab.' : !idle ? 'A job is running on this device. Wait for it to finish.' : violations.length ? 'A policy rule blocks updates until it is resolved (see below).' : '',
  );
  const thermal = $derived(status.thermal ?? null);
  // The daemon's verdict already refuses a reboot during a thermal alarm; the probe's own reading covers a host without it.
  const blockers = $derived.by(() => {
    const own = verdict?.blockers ?? [];
    const extra = thermal?.reboot_blocker;
    return extra && !own.some((b) => b.startsWith('Thermal alarm')) ? [...own, extra] : own;
  });
  const opts = $derived(view.runOptions);
  // What this device already forces on every run (its saved settings): shown as fixed in the options below.
  const floors = $derived(deviceFloors(view.settings));
  const lockedNames = $derived(new Set((view.settings?.managed.locks ?? []).map((l) => l.package)));
  const canLock = $derived(managed && !!view.settings?.writable && idle && !held);
  const skipping = $derived(new Set([...(opts.skip ?? []), ...floors.skip]));
  const optionPhrases = $derived(runOptionPhrases(opts));
  // What the full update also does; a stage left out of this run is not listed.
  const cleanup = $derived(
    plan
      ? [
          !skipping.has('snap-refresh') && `${plan.snap.refresh.length} snap refresh(es)`,
          !skipping.has('rc-purge') && `${plan.apt.rc_purge.eligible.length} leftover config(s) to purge`,
          !skipping.has('snap-prune') && `${plan.snap.prune.length} old snap revision(s) to remove`,
          !skipping.has('autoremove') && `${plan.apt.autoremove.length} unused package(s) to remove`,
        ].filter((x): x is string => !!x)
      : [],
  );

  function setStage(id: SkipStage, runs: boolean) {
    const skip = (opts.skip ?? []).filter((s) => s !== id);
    void view.setRunOptions({ ...opts, skip: runs ? skip : [...skip, id] });
  }

  // Without the daemon, a basic answer from plain system facts.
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
    const v = managed ? verdict : null;
    if (v) return { action: v.action, reasons: v.reasons, blockers: v.blockers ?? [], hint: '' };
    if (basicReasons.length) return { action: 'reboot' as const, reasons: basicReasons, blockers: [] as string[], hint: 'A full check (which services need restarting, what blocks a reboot, whether it is safe) needs the daemon.' };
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
    if (what === 'lock_one') {
      const name = lockTarget;
      lockTarget = '';
      if (!view.settings || !name) return;
      const r = await view.saveSettings({ ...view.settings.managed, locks: [...view.settings.managed.locks, { package: name }] });
      view.notice = r.ok ? { kind: 'info', text: `${name} is locked at its installed version.` } : { kind: 'error', text: r.error };
      return;
    }
    let ok = false;
    if (what === 'apply_all') ok = await view.run(view.applyAllOp(), 'Update started.');
    else if (what === 'apply_selected') ok = await view.run({ op: 'apply', scope: { kind: 'packages', names: chosenPackages } }, `Updating ${chosenPackages.length} package(s).`);
    else if (what === 'restart_selected') ok = await view.run({ op: 'restart_services', units: chosenUnits }, `Restarting ${chosenUnits.length} service(s).`);
    else if (what === 'restart_all') ok = await view.run({ op: 'restart_services', units: [] }, 'Restarting services that run old code.');
    else if (what === 'reboot' && view.verdict) ok = await view.run({ op: 'reboot', verdict_id: view.verdict.id }, `Reboot accepted. ${host.name} will go down shortly.`);
    if (ok) goto('activity');
    else await view.refreshHeavy();
  }

  const titles: Record<Ask, string> = { lock_one: 'Lock this application?', apply_all: 'Run the full update?', apply_selected: 'Update the selected packages?', restart_selected: 'Restart the selected services?', restart_all: 'Restart all services running old code?', reboot: 'Reboot this host?' };
  const labels: Record<Ask, string> = { lock_one: 'Lock it', apply_all: 'Run update', apply_selected: 'Update packages', restart_selected: 'Restart services', restart_all: 'Restart services', reboot: 'Reboot now' };
</script>

<div class="upd-tab">
  <div class="upd-banner tone-{banner.action}" role="status">
    <span class="upd-glyph" aria-hidden="true">{banner.action === 'none' ? '✓' : '↻'}</span>
    <div class="upd-what">
      <p class="upd-p upd-title">{bannerText[banner.action]}</p>
      {#each banner.reasons as r (r)}<p class="upd-p upd-sub muted">{r}</p>{/each}
      {#each blockers.length > banner.blockers.length ? blockers : banner.blockers as b (b)}<p class="upd-p upd-sub tone-down tone-text">Not safe to reboot yet: {b}</p>{/each}
      {#if thermal?.caution}<p class="upd-p upd-sub tone-down tone-text">{thermal.caution}</p>{/if}
      {#if banner.hint}<p class="upd-p upd-sub muted">{banner.hint}</p>{/if}
      {#if banner.action !== 'none' && busy.busy}<p class="upd-p upd-sub tone-down tone-text">Not a good time: {busySentence(busy.items)}.</p>{/if}
      {#if banner.action !== 'none' && busy.blocking}<p class="upd-p upd-sub tone-down tone-text">Your rule for this host blocks a reboot or service restart until it is idle. Change it on the Overview (Busy right now, Rules).</p>{/if}
    </div>
    {#if managed && verdict?.action === 'reboot'}
      <button class="btn btn-danger" onclick={() => confirmAfterBusyCheck('reboot')} disabled={!idle || held || busy.blocking || !!thermal?.reboot_blocker} title={thermal?.reboot_blocker ?? restartBlockedBy}>Reboot…</button>
    {/if}
  </div>

  {#if !managed}
    <div class="dashed upd-readonly muted text-md">
      <p class="upd-p"><b>Read-only.</b> {#if view.availability === 'checking'}Looking for the Overseer daemon…{:else if host.local}Updates are only listed for this device.{:else if view.availability === 'not_installed'}Updates can't be applied from here until the Overseer daemon is installed.{:else}The Overseer daemon can't be reached, so updates can't be applied. {view.problem}{/if}</p>
      {#if !host.local && view.availability === 'not_installed'}<button class="btn" onclick={oninstall}>Install daemon…</button>{/if}
    </div>
  {/if}

  {#if managed}
    <UpdateSettingsCard host={host.name} hostId={host.id} {view} {status} {idle} />
  {/if}

  <section aria-labelledby="up-h">
    <div class="upd-toolbar">
      <h3 class="upd-h3" id="up-h">Updates <span class="badge badge-count">{counts.all}</span></h3>
      <div class="upd-chips" role="group" aria-label="Show">
        <button class="chip-btn" aria-pressed={filter === 'all'} onclick={() => (filter = 'all')}>All {counts.all}</button>
        {#if counts.security}<button class="chip-btn" aria-pressed={filter === 'security'} onclick={() => (filter = 'security')}>Security {counts.security}</button>{/if}
        {#if counts.kernel}<button class="chip-btn" aria-pressed={filter === 'kernel'} onclick={() => (filter = 'kernel')}>Kernel {counts.kernel}</button>{/if}
      </div>
      <input class="upd-search" type="search" placeholder="Find a package" aria-label="Find a package" bind:value={query} />
      {#if managed}
        <div class="upd-actions">
          <button class="btn" class:btn-secondary={chosenPackages.length === 0} onclick={() => (ask = 'apply_selected')} disabled={!idle || held || chosenPackages.length === 0 || violations.length > 0}>Update selected ({chosenPackages.length})</button>
          <button class="btn" class:btn-secondary={chosenPackages.length > 0} onclick={() => (ask = 'apply_all')} disabled={!idle || held || violations.length > 0}>Update everything…</button>
          <button class="btn btn-secondary" onclick={() => view.refreshHeavy()} disabled={view.loadingPlan}>{view.loadingPlan ? 'Reading…' : 'Re-read'}</button>
        </div>
      {/if}
    </div>

    {#if whyNot}<p class="upd-p upd-why muted" role="status">{whyNot}</p>{/if}

    {#if managed}
      <details class="upd-opts">
        <summary>Options for “Update everything”{#if optionPhrases.length} <span class="badge badge-sq tone-warn">{optionPhrases.length} changed</span>{/if}</summary>
        <div class="upd-opts-body">
          <label class="upd-opt"><input type="checkbox" checked={!!opts.safe_upgrade || floors.safe} disabled={floors.safe} onchange={(e) => view.setRunOptions({ ...opts, safe_upgrade: e.currentTarget.checked })} /> <span><b>Safe upgrade</b>{#if floors.safe} <span class="badge badge-sq tone-info">set for this device</span>{/if} <span class="muted">never removes an installed package</span></span></label>
          <label class="upd-opt"><input type="checkbox" checked={!!opts.autoclean || floors.autoclean} disabled={floors.autoclean} onchange={(e) => view.setRunOptions({ ...opts, autoclean: e.currentTarget.checked })} /> <span><b>Clean only obsolete cache</b>{#if floors.autoclean} <span class="badge badge-sq tone-info">set for this device</span>{/if} <span class="muted">keeps downloads that are still current</span></span></label>
          <p class="upd-p upd-sub muted">Stages that run:</p>
          {#each SKIPPABLE_STAGES as s (s.id)}
            <label class="upd-opt"><input type="checkbox" checked={!skipping.has(s.id)} disabled={floors.skip.has(s.id)} onchange={(e) => setStage(s.id, e.currentTarget.checked)} /> <span>{s.label}{#if floors.skip.has(s.id)} <span class="badge badge-sq tone-info">turned off for this device</span>{/if} <span class="muted">{s.hint}</span></span></label>
          {/each}
          <p class="upd-p upd-fine muted">These apply to this app's “Update everything” and to the list above, which is read with the same options. Settings saved for this device (above) always apply and are shown here as fixed. These choices are for this run only and are not saved.</p>
        </div>
      </details>
    {/if}

    {#each violations as v, i (i)}<p class="upd-p tone-down tone-text upd-blocker">Policy: {describe(v)}. Updates are blocked until this is resolved.</p>{/each}

    {#if managed && view.loadingPlan && !plan}
      <p class="upd-p muted">Reading the plan…</p>
    {:else if allRows.length === 0}
      <p class="upd-p muted upd-empty">{(status.facts?.upgradable ?? 0) === 0 ? 'Nothing is waiting to be updated.' : `${status.facts?.upgradable} package(s) are waiting, but the list could not be read.`}</p>
    {:else if rows.length === 0}
      <p class="upd-p muted upd-empty">No package matches{query ? ` “${query}”` : ''}. <button class="btn-link" onclick={() => { filter = 'all'; query = ''; }}>Show all</button></p>
    {:else}
      <table class="tbl upd-table">
        <thead>
          <tr>
            {#if managed}<th class="upd-check"><input type="checkbox" aria-label="Select all shown" checked={chosenVisible === rows.length} indeterminate={chosenVisible > 0 && chosenVisible < rows.length} onchange={(e) => selectVisible(e.currentTarget.checked)} /></th>{/if}
            <th>Package</th><th>Version</th><th>From</th>{#if canLock}<th><span class="sr">Lock</span></th>{/if}
          </tr>
        </thead>
        <tbody>
          {#each rows as r (r.package)}
            <tr class:upd-sec={isSecurityRepo(r.repo)}>
              {#if managed}<td class="upd-check"><input type="checkbox" aria-label="Select {r.package}" bind:checked={pickedPackages[r.package]} /></td>{/if}
              <td><code>{r.package}</code>{#if isKernelPackage(r.package)}<span class="badge badge-sq tone-warn upd-tag">kernel</span>{/if}</td>
              <td><span class="muted">{r.old ?? 'new'}</span> <span aria-hidden="true">→</span><span class="sr"> to </span> <b>{r.new ?? ''}</b></td>
              <td>{#if isSecurityRepo(r.repo)}<span class="badge badge-sq tone-down upd-tag">security</span>{:else}<span class="muted">{r.repo || '–'}</span>{/if}</td>
              {#if canLock}<td>{#if lockedNames.has(r.package)}<span class="badge badge-sq tone-ok">locked</span>{:else}<button class="btn-link" onclick={() => { lockTarget = r.package; ask = 'lock_one'; }} aria-label="Lock {r.package} at {r.old ?? 'its installed version'}">Lock</button>{/if}</td>{/if}
            </tr>
          {/each}
        </tbody>
      </table>
    {/if}
    <p class="upd-p muted upd-fine">{#if managed && plan}The full update also does: {cleanup.join(', ')}. It never reboots by itself.{:else}Counted by simulating an apt full-upgrade from the last package-index refresh. Nothing is installed or refreshed.{/if}</p>
  </section>

  {#if showRestartList && verdict}
    <section aria-labelledby="rs-h">
      <h3 class="upd-h3" id="rs-h">Services running old code <span class="badge badge-count">{verdict.services.length}</span></h3>
      <ul class="upd-units">
        {#each verdict.services as unit (unit)}
          {@const ok = restartable.includes(unit)}
          <li>
            <label class:muted={!ok}>
              <input type="checkbox" disabled={!ok} bind:checked={pickedUnits[unit]} />
              <code>{unit}</code>{ok ? '' : unsafe.includes(unit) ? ' (reboot only)' : ' (cannot be restarted here)'}
            </label>
          </li>
        {/each}
      </ul>
      <div class="upd-buttons">
        <button class="btn" class:btn-secondary={chosenUnits.length === 0} onclick={() => confirmAfterBusyCheck('restart_selected')} disabled={!idle || held || chosenUnits.length === 0 || busy.blocking} title={restartBlockedBy}>Restart selected ({chosenUnits.length})</button>
        <button class="btn" class:btn-secondary={chosenUnits.length > 0} onclick={() => confirmAfterBusyCheck('restart_all')} disabled={!idle || held || restartable.length === 0 || busy.blocking} title={restartBlockedBy}>Restart all restartable</button>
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
  {#if thermal?.caution && (ask === 'apply_all' || ask === 'apply_selected' || ask === 'reboot')}
    <p class="upd-p upd-sub tone-down tone-text"><b>Cooling:</b> {thermal.caution}</p>
  {/if}
  {#if ask === 'lock_one'}
    <p class="upd-p">Hold <code>{lockTarget}</code> at the version installed on <b>{host.name}</b> now. Updates skip it, including unattended ones, until you unlock it on the Updates tab. Security fixes for it are skipped too.</p>
  {:else if ask === 'apply_all'}
    <p class="upd-p">This runs the full unattended update on <b>{host.name}</b>: package upgrades, cleanup, snap refresh and a health check. It does not reboot or restart anything.</p>
    <p class="upd-p">{upgrades.length} package(s) are waiting. {cleanup.join(', ')}.</p>
    {#if optionPhrases.length}<p class="upd-p"><b>This run:</b> {optionPhrases.join('; ')}.</p>{/if}
  {:else if ask === 'apply_selected'}
    <p class="upd-p">Update only these packages on <b>{host.name}</b>. Nothing is removed and nothing outside the plan is touched.</p>
    <ul>{#each chosenPackages as n (n)}<li><code>{n}</code></li>{/each}</ul>
  {:else if ask === 'restart_selected'}
    <p class="upd-p">Restart these services on <b>{host.name}</b>. Connections to them are interrupted briefly.</p>
    <ul>{#each chosenUnits as u (u)}<li><code>{u}</code></li>{/each}</ul>
  {:else if ask === 'restart_all'}
    <p class="upd-p">Restart every service on <b>{host.name}</b> that runs old code and can safely be restarted ({restartable.length}). Services that need a reboot are left alone.</p>
  {:else if ask === 'reboot'}
    <p class="upd-p"><b>{host.name}</b> will go down now and come back in a few minutes. Anything running on it stops.</p>
    {#if plannedSteps.length > 1}
      <p class="upd-p">This host's policy runs these steps, in this order:</p>
      <ol class="upd-steps">{#each plannedSteps as s, i (i)}<li class="upd-{s.phase}">{s.title ? `${s.title}: ` : ''}{s.text}{s.continues ? ' (carries on if it fails)' : ''}</li>{/each}</ol>
    {/if}
    {#if verdict}<ul>{#each verdict.reasons as r (r)}<li>{r}</li>{/each}</ul>{/if}
    {#each verdict?.notes ?? [] as note (note)}<p class="upd-p banner tone-warn">{note}</p>{/each}
    {#if (verdict?.guests_stopped_first ?? []).length}<p class="upd-p">Stopped first: {verdict?.guests_stopped_first.join(', ')}.</p>{/if}
  {/if}
  {#if busy.busy && (ask === 'reboot' || ask === 'restart_selected' || ask === 'restart_all')}
    <div class="banner tone-warn upd-busywarn" role="status">
      <p class="upd-p"><b>This host is busy right now.</b> {ask === 'reboot' ? 'A reboot stops all of it.' : 'Restarting services can interrupt it.'}</p>
      <ul>{#each busy.items as i (i.kind + i.text + (i.detail ?? ''))}<li>{i.text}{i.detail ? `: ${i.detail}` : ''}</li>{/each}</ul>
      {#if ask === 'reboot' && busy.items.some((i) => i.kind === 'vm')}{#if shutsVmsDown(policy)}<p class="upd-p">This host's policy shuts the virtual machines down neatly first (step above). Nothing here kills a VM; if one does not stop in time, the reboot does not happen.</p>{:else}<p class="upd-p">Nothing shuts the virtual machines down for you yet: add a “Shut down virtual machines” task on the Rules tab, or shut them down neatly first (Server_Manager's <code>vm-shutdown</code>). Nothing here kills a VM.</p>{/if}{/if}
    </div>
  {/if}
</ConfirmDialog>

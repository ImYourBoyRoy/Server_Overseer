<script lang="ts">
  import { untrack } from 'svelte';
  import { isCallFailure } from './api.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { autoUpdateState, serviceState } from './derive.ts';
  import { explain } from './explain.ts';
  import Panel from './Panel.svelte';
  import ServiceDrawer from './ServiceDrawer.svelte';
  import { serviceDialog } from './servicedialog.svelte.ts';
  import {
    GROUP_LABELS, KINDS, KIND_LABELS, OLD_DAEMON_NOTE, badgesOf, buildOp, carefulSentence, doneWord, effect as effectWords, firstState, flagCounts, groupUnits, hostCanManage, isProtected, label, matchesUnit,
    noteSentence, offeredActions, pausedSentence, rowFromProbe, serviceList, sortUnits, stateCounts, whyNoActions,
    type GroupBy,
  } from './services.ts';
  import type { Host, HostStatus, Protection, ServiceAction, UnitEnableFilter, UnitFilter, UnitKind, UnitRow, UnitStateFilter } from './types.ts';

  let {
    host,
    status,
    view,
    now,
    goto,
  }: {
    host: Host;
    status: HostStatus;
    view: HostDaemon;
    now: number;
    /** Move to another tab of this host (the Activity tab shows a job's log). */
    goto: (tab: string) => void;
  } = $props();

  /** Rows drawn at once; the search and the chips narrow a longer list. */
  const SHOW_MAX = 500;

  const managed = $derived(view.availability === 'ready');
  const features = $derived(view.status?.features);
  const caps = $derived(hostCanManage(features));
  /** The daemon can list units itself (it reports `services/1`); otherwise the app's probe list is shown as it always was. */
  const listMode = $derived(managed && caps.list);
  const paused = $derived(managed ? pausedSentence(view.status?.held ?? false, !!view.status?.running) : '');
  const frozen = $derived(!!paused || view.working);

  // ---- the rows ----
  let listed = $state<UnitRow[]>([]);
  let total = $state(0);
  let truncated = $state(false);
  let notes = $state<string[]>([]);
  let loadState = $state<'idle' | 'loading' | 'ok' | 'error'>('idle');
  let loadError = $state('');
  let seq = 0;

  const probeRows = $derived([...status.services, ...status.timers].map((i) => rowFromProbe(i, { control: managed, protection: view.protection[i.unit] })));
  const all = $derived(listMode ? listed : probeRows);
  const legacyOf = (name: string) => (listMode ? undefined : view.protection[name]);

  async function loadList() {
    if (!listMode) return;
    const mine = ++seq;
    loadState = 'loading';
    try {
      const r = await serviceList(host.id);
      if (mine !== seq) return;
      listed = r.units;
      total = r.total;
      truncated = r.truncated;
      notes = r.notes;
      loadError = '';
      loadState = 'ok';
    } catch (e) {
      if (mine !== seq) return;
      loadError = isCallFailure(e) ? explain(e) : String(e);
      loadState = 'error';
    }
  }

  // Read on open, and again when the daemon becomes ready.
  $effect(() => {
    if (listMode) untrack(() => void loadList());
  });

  // Read again when a job finishes: what it did is in the list.
  let jobsSeen = false;
  let lastJob = '';
  $effect(() => {
    const j = view.jobs[0];
    const key = j ? `${j.id}:${j.state}` : '';
    if (!jobsSeen) {
      jobsSeen = true;
      lastJob = key;
      return;
    }
    if (key === lastJob) return;
    lastJob = key;
    if (j && j.state !== 'running' && listMode) untrack(() => void loadList());
  });

  // The daemonless list needs the shared protection table for its badges and refusals.
  // It follows the unit names only: reading `probeRows` here would re-run this after every answer (the rows carry the answer),
  // which asked again forever.
  const probeNames = $derived([...status.services, ...status.timers].map((i) => i.unit));
  $effect(() => {
    const names = probeNames;
    if (!listMode && managed) untrack(() => void view.loadProtection(names));
  });

  // ---- filters ----
  let query = $state('');
  let chip = $state<UnitStateFilter>('running');
  let kind = $state<'all' | UnitKind>('all');
  let boot = $state<'any' | UnitEnableFilter>('any');
  let group = $state<GroupBy>('none');
  let needsRestart = $state(false);
  let overridden = $state(false);
  let guarded = $state(false);
  let started = false;

  // Open on what needs a look first: failed units if there are any, else the running ones.
  $effect(() => {
    if (started || all.length === 0) return;
    started = true;
    const first = firstState(all);
    untrack(() => (chip = first));
  });

  const filter = $derived<UnitFilter>({ state: chip, kinds: kind === 'all' ? [] : [kind], enablement: boot === 'any' ? undefined : boot, query: query.trim(), needs_restart: needsRestart, overridden, protected: guarded });
  const shown = $derived(all.filter((r) => matchesUnit(filter, r)));
  const counts = $derived(stateCounts(all, filter));
  const flags = $derived(flagCounts(all, filter));
  const groups = $derived(groupUnits(sortUnits(shown).slice(0, SHOW_MAX), group));
  const auto = $derived(autoUpdateState(all.map((r) => ({ unit: r.name, active: r.active, sub: r.sub, enabled: r.enablement || null }))));
  const STATE_CHIPS: { id: UnitStateFilter; text: string }[] = [
    { id: 'running', text: 'Running' },
    { id: 'active', text: 'Active' },
    { id: 'failed', text: 'Failed' },
    { id: 'inactive', text: 'Stopped' },
    { id: 'all', text: 'All' },
  ];
  const BOOT_OPTIONS: { id: 'any' | UnitEnableFilter; text: string }[] = [
    { id: 'any', text: 'Any boot setting' },
    { id: 'enabled', text: 'Starts at boot' },
    { id: 'disabled', text: 'Does not start at boot' },
    { id: 'masked', text: 'Masked' },
    { id: 'static', text: 'No boot setting' },
  ];

  // ---- keyboard: arrows move between rows, / searches, r refreshes ----
  let searchEl = $state<HTMLInputElement>();
  let scrollEl = $state<HTMLElement>();
  let cursor = $state('');
  const tabStop = $derived(groups.some((g) => g.rows.some((r) => r.name === cursor)) ? cursor : (groups[0]?.rows[0]?.name ?? ''));

  function rowKey(e: KeyboardEvent) {
    const keys = ['ArrowDown', 'ArrowUp', 'Home', 'End'];
    if (!keys.includes(e.key) || !scrollEl) return;
    const buttons = Array.from(scrollEl.querySelectorAll<HTMLButtonElement>('button.svc-open'));
    const at = buttons.indexOf(e.currentTarget as HTMLButtonElement);
    if (at < 0) return;
    const to = e.key === 'ArrowDown' ? Math.min(at + 1, buttons.length - 1) : e.key === 'ArrowUp' ? Math.max(at - 1, 0) : e.key === 'Home' ? 0 : buttons.length - 1;
    e.preventDefault();
    cursor = buttons[to].dataset.unit ?? '';
    buttons[to].focus();
  }

  function windowKey(e: KeyboardEvent) {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target as HTMLElement | null;
    if (t && (t.closest('input, textarea, select, dialog') || t.isContentEditable)) return;
    if (document.querySelector('dialog[open]')) return;
    if (e.key === '/') {
      e.preventDefault();
      searchEl?.focus();
    } else if (e.key === 'r') {
      e.preventDefault();
      void refresh();
    }
  }

  async function refresh() {
    if (listMode) await loadList();
    else await view.refreshAll();
  }

  // ---- the drawer and the confirmation ----
  let inspecting = $state<string | null>(null);
  let pending = $state<{ unit: string; action: ServiceAction; warn: string } | null>(null);

  function ask(unit: string, action: ServiceAction, care = '') {
    const row = all.find((r) => r.name === unit);
    const legacy = legacyOf(unit);
    const note = carefulSentence(unit, action, row?.protection) || (legacy?.level === 'warn' ? legacy.text : '');
    pending = { unit, action, warn: care || note };
  }

  // What happened to the last change: one polite sentence, or an alert when it failed.
  let result = $state<{ tone: 'info' | 'ok' | 'down'; text: string } | null>(null);
  let tracking = $state<{ unit: string; action: ServiceAction; job: string } | null>(null);

  async function confirm() {
    const p = pending;
    pending = null;
    if (!p) return;
    inspecting = null;
    const accepted = await view.run(buildOp(p.unit, p.action), `${label(p.action)}: ${p.unit}`);
    if (accepted && view.selectedJob) {
      tracking = { unit: p.unit, action: p.action, job: view.selectedJob };
      result = { tone: 'info', text: `${label(p.action)} ${p.unit}: sent to ${host.name}. Waiting for it to finish.` };
    } else if (accepted) {
      result = { tone: 'ok', text: `${p.unit} ${doneWord(p.action)}.` };
      void refresh();
    } else {
      result = { tone: 'down', text: view.notice?.text ?? `${host.name} did not accept it.` };
    }
  }

  $effect(() => {
    const t = tracking;
    if (!t) return;
    const j = view.jobs.find((x) => x.id === t.job);
    if (!j || j.state === 'running') return;
    untrack(() => {
      tracking = null;
      result = j.state === 'ok' ? { tone: 'ok', text: `${t.unit} ${doneWord(t.action)}.` } : { tone: 'down', text: `${label(t.action)} ${t.unit} ${j.state === 'interrupted' ? 'was interrupted' : 'failed'}.${j.note ? ` ${j.note}` : ''} The Activity tab has the log.` };
    });
  });

  /** The reason in the notes column: the row is already about this unit, so the sentence stands without "x cannot be controlled from here". */
  const rowWhy = (r: UnitRow, legacy: Protection | undefined): string =>
    r.protection ? noteSentence(r.name, r.protection) : legacy && legacy.level !== 'warn' ? legacy.text : whyNoActions(r, legacy);
  const clearable = (r: UnitRow) => r.active === 'failed' && offeredActions(r, features).includes('reset_failed');
  const menu = (r: UnitRow) => offeredActions(r, features).filter((a) => a !== 'reset_failed'); // clearing a failure is its own button, shown only on a failed unit
  const colspan = $derived(managed ? 5 : 4);
</script>

<svelte:window onkeydown={windowKey} />

<Panel bare title="Services" count={listMode ? total : all.length} hint="systemd units on this host">
  {#snippet actions()}
    <input class="svc-search" type="search" placeholder="Search units ( / )" aria-label="Search units" bind:value={query} bind:this={searchEl} />
    <button class="btn btn-quiet btn-sm fw-regular" onclick={refresh} disabled={loadState === 'loading' || view.working} title="Read the list again (r)">{loadState === 'loading' ? 'Reading…' : 'Refresh'}</button>
  {/snippet}

  {#if auto.units.length}
    <div class="svc-auto" class:svc-on={auto.on}>
      <div>
        <b>Ubuntu's own automatic updates are {auto.on ? 'on' : 'off'}.</b>
        <span class="muted small">They install updates on their own schedule, separately from this tool.</span>
      </div>
      <ul>
        {#each auto.units as u (u.unit)}
          <li><button class="btn-link svc-name" onclick={() => (inspecting = u.unit)} title="See what this is"><code>{u.unit}</code></button> {serviceState(u).label}{u.enabled ? `, ${u.enabled}` : ''}</li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if managed && !caps.list}
    <p class="banner tone-info svc-note" role="status">{OLD_DAEMON_NOTE}</p>
  {/if}
  {#if paused}
    <p class="banner tone-info svc-paused" role="status">{paused}</p>
  {/if}

  <div class="svc-filters" role="group" aria-label="Filter units by state">
    {#each STATE_CHIPS as c (c.id)}
      <button class="chip-btn" aria-pressed={chip === c.id} onclick={() => (chip = c.id)}>{c.text} <span>{counts[c.id]}</span></button>
    {/each}
  </div>
  <div class="svc-filters" role="group" aria-label="More filters">
    {#if listMode}
      <button class="chip-btn" aria-pressed={needsRestart} onclick={() => (needsRestart = !needsRestart)}>Needs restart <span>{flags.needs_restart}</span></button>
      <button class="chip-btn" aria-pressed={overridden} onclick={() => (overridden = !overridden)}>Has override <span>{flags.overridden}</span></button>
      <button class="chip-btn" aria-pressed={guarded} onclick={() => (guarded = !guarded)}>Protected <span>{flags.protected}</span></button>
    {/if}
    <label class="svc-select"><span class="sr">Kind of unit</span>
      <select bind:value={kind} aria-label="Kind of unit">
        <option value="all">All kinds</option>
        {#each KINDS as k (k)}<option value={k}>{KIND_LABELS[k]}</option>{/each}
      </select>
    </label>
    <label class="svc-select"><span class="sr">Boot setting</span>
      <select bind:value={boot} aria-label="Boot setting">
        {#each BOOT_OPTIONS as b (b.id)}<option value={b.id}>{b.text}</option>{/each}
      </select>
    </label>
    <label class="svc-select"><span class="sr">Grouping</span>
      <select bind:value={group} aria-label="Grouping">
        {#each Object.entries(GROUP_LABELS) as [id, text] (id)}<option value={id}>{text}</option>{/each}
      </select>
    </label>
  </div>

  <div class="svc-result" aria-live="polite">{#if result && result.tone !== 'down'}<p class="banner tone-{result.tone}">{result.text} {#if result.tone === 'info'}<button class="btn-link" onclick={() => goto('activity')}>View activity</button>{/if}</p>{/if}</div>
  {#if result?.tone === 'down'}<p class="banner tone-down svc-fail" role="alert">{result.text} <button class="btn-link" onclick={() => (result = null)}>Dismiss</button></p>{/if}

  {#if listMode && loadState === 'error'}
    <p class="banner tone-down" role="alert">{loadError} <button class="btn-link" onclick={refresh}>Try again</button></p>
  {/if}
  {#if listMode && notes.length}
    {#each notes as n (n)}<p class="muted small svc-note-line">{n}</p>{/each}
  {/if}

  {#if listMode && loadState !== 'ok' && listed.length === 0 && loadState !== 'error'}
    <p class="muted small" role="status">Reading the units on {host.name}…</p>
  {:else if shown.length === 0}
    <p class="muted small">No units match.</p>
  {:else}
    <div class="svc-scroll" bind:this={scrollEl}>
      <table class="tbl svc-table">
        <caption class="sr">Units on {host.name}</caption>
        <thead>
          <tr>
            <th scope="col">Unit</th><th scope="col">State</th><th scope="col" class="svc-col-boot">At boot</th><th scope="col">Notes</th>{#if managed}<th scope="col">Actions</th>{/if}
          </tr>
        </thead>
        {#each groups as g (g.title)}
          <tbody>
            {#if g.title}<tr class="svc-group"><th scope="rowgroup" colspan={colspan}>{g.title} <span class="muted">{g.rows.length}</span></th></tr>{/if}
            {#each g.rows as r (r.name)}
              {@const st = serviceState(r)}
              {@const legacy = legacyOf(r.name)}
              {@const why = r.allowed.length === 0 || isProtected(r, legacy) ? rowWhy(r, legacy) : ''}
              <tr>
                <th scope="row" class="svc-unit">
                  <button class="btn-link svc-open" data-unit={r.name} tabindex={r.name === tabStop ? 0 : -1} onclick={() => (inspecting = r.name)} onkeydown={rowKey} onfocus={() => (cursor = r.name)} title="See what this is"><code>{r.name}</code></button>
                  {#if r.description}<span class="svc-desc muted small">{r.description}</span>{/if}
                </th>
                <td><span class="svc-state tone-{st.tone} tone-text">{st.label}</span></td>
                <td class="muted small svc-col-boot">{r.enablement || '–'}</td>
                <td class="svc-notes">
                  {#each badgesOf(r, legacy) as b (b.kind)}<span class="badge badge-sq fw-regular svc-badge tone-{b.tone}" title={b.sentence}>{b.text}</span>{/each}
                  {#if why}<span class="svc-why muted small">{why}</span>{/if}
                </td>
                {#if managed}
                  <td class="svc-ctl">
                    {#if clearable(r)}
                      <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="{label('reset_failed')} {r.name}" disabled={frozen} onclick={() => ask(r.name, 'reset_failed')}>{label('reset_failed')}</button>
                    {/if}
                    {#if menu(r).length}
                      <details class="svc-menu">
                        <summary class="btn btn-quiet btn-mini fw-regular" aria-label="Actions for {r.name}">Actions</summary>
                        <div class="svc-menu-items">
                          {#each menu(r) as a (a)}
                            <button class="btn btn-quiet btn-mini fw-regular svc-mini" aria-label="{label(a)} {r.name}" disabled={frozen} onclick={(e) => { (e.currentTarget.closest('details') as HTMLDetailsElement).open = false; ask(r.name, a); }}>{label(a)}</button>
                          {/each}
                        </div>
                      </details>
                    {/if}
                  </td>
                {/if}
              </tr>
            {/each}
          </tbody>
        {/each}
      </table>
    </div>
    {#if shown.length > SHOW_MAX}<p class="muted small">Showing the first {SHOW_MAX} of {shown.length}. Search or use a filter to narrow the list.</p>{/if}
    {#if listMode && truncated}<p class="muted small">The host sent {listed.length} of {total} units. Search or use a filter to narrow the list.</p>{/if}
  {/if}
  {#if !managed}<p class="muted small">Starting and stopping services needs the Overseer daemon on this host.</p>{/if}
</Panel>

{#if inspecting}
  <ServiceDrawer {host} {view} unit={inspecting} protection={view.protection} {paused} {now} onaction={ask} onbulk={(u) => serviceDialog.open({ unit: u, source: host.id })} onclose={() => (inspecting = null)} />
{/if}

<ConfirmDialog
  open={pending !== null}
  title={pending ? `${label(pending.action)}: ${pending.unit}?` : ''}
  confirmLabel={pending ? label(pending.action) : ''}
  danger={pending?.action === 'stop' || pending?.action === 'disable' || pending?.action === 'disable_now'}
  onconfirm={confirm}
  oncancel={() => (pending = null)}
>
  {#if pending}
    <p><b>{label(pending.action)}</b> <code>{pending.unit}</code> on <b>{host.name}</b>.</p>
    <p>{effectWords(pending.action)}</p>
    {#if pending.warn}<p class="banner tone-warn">{pending.warn}</p>{/if}
  {/if}
</ConfirmDialog>

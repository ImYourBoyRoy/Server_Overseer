<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { daemonCall } from './api.ts';
  import { bulk } from './bulk.svelte.ts';
  import type { Item, Run } from './bulkrun.ts';
  import { STEP_MARK, STEP_WORD, limitsProblem, runSummary, unfinishedHosts } from './bulkrun.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import type { CopyRequest } from './copydialog.svelte.ts';
  import { copyDialog } from './copydialog.svelte.ts';
  import { viewFor } from './daemon.svelte.ts';
  import { SKIPPABLE_STAGES, isSecurityRepo, settingsEligibility } from './derive.ts';
  import { ALL_FIELDS, classifyUndo, confirmation, limiter, orderTargets, planCopy, planUndo, previewStale, readPackageStates, readSettings, recordProblem, sourceNotes, withTimeout } from './settingscopy.ts';
  import type { Call, CopyFields, CopyPlan, Pending, ReadClass, SettingsRead, SourceDoc, StatesRead, Strategy, UndoPlan } from './settingscopy.ts';
  import type { Host, HostStatus, UpdateSettings } from './types.ts';

  let { request, hosts, statuses, onprobe, onclose }: { request: CopyRequest; hosts: Host[]; statuses: Record<string, HostStatus>; onprobe: (id: string) => Promise<HostStatus>; onclose: () => void } = $props();

  // The dialog is mounted fresh for every request, so what it was opened for is read once.
  const req = untrack(() => request);
  const undoMode = req.mode === 'undo';
  const undoRun: Run | null = req.mode === 'undo' ? req.run : null;
  const undoSteps = (undoRun?.steps ?? []).filter((s) => s.undo?.revision_after && (req.mode !== 'undo' || req.hosts.length === 0 || req.hosts.includes(s.host)));
  const sourceFixed = req.mode === 'copy' && req.sourceFixed;

  let dialog = $state<HTMLDialogElement>();
  let source = $state(req.mode === 'copy' ? (req.source ?? '') : '');
  let picked = $state<Record<string, boolean>>(Object.fromEntries((req.mode === 'copy' ? req.targets : []).map((h) => [h, true])));
  let fields = $state<CopyFields>({ ...ALL_FIELDS });
  let strategy = $state<Strategy>('add');
  /** Per server, per lock: the person's own tick (the default is ticked unless the lock is flagged). */
  let choices = $state<Record<string, Record<string, boolean>>>({});
  let acked = $state(false);
  let confirming = $state(false);
  let limits = $state({ ...bulk.limitsFor('settings') });
  let nowMs = $state(Date.now());
  let started = $state(false);
  let heading = $state<HTMLElement>();
  /** Closes through the dialog itself, so the browser puts keyboard focus back on the button that opened it. */
  const closeNow = () => (dialog?.open ? dialog.close() : onclose());

  // ---- reading: always fresh, at most 8 at a time, each bounded to 20 seconds ----
  type Read = { state: 'loading' } | { state: 'done'; settings: SettingsRead; states: StatesRead | null; key: string };
  let reads = $state<Record<string, Read>>({});
  /** Bumped when everything must be read again; a read that finishes for an older epoch is thrown away. */
  let epoch = $state(0);
  const limit = limiter(8);
  const bound = withTimeout(20_000);
  const call: Call = (h, op) => daemonCall(h, op);

  async function load(id: string, lockNames: string[]) {
    const mine = epoch;
    reads[id] = { state: 'loading' };
    const settings = await limit(() => readSettings(call, id, Date.now(), bound));
    const states = settings.ok && lockNames.length ? await limit(() => readPackageStates(call, id, lockNames, bound)) : null;
    if (mine === epoch) reads[id] = { state: 'done', settings, states, key: lockNames.join(',') };
  }

  const byId = $derived(new Map(hosts.map((h) => [h.id, h])));
  const nameOf = (id: string) => byId.get(id)?.name ?? id;
  const eligOf = (id: string) => settingsEligibility({ excluded: bulk.isExcluded(id), availability: viewFor(id).availability, jobRunning: !!viewFor(id).status?.running });

  // The source (copy mode) is read first; its lock names say what to ask each target about.
  const srcRead = $derived(source ? reads[source] : undefined);
  const srcInfo = $derived(srcRead?.state === 'done' && srcRead.settings.ok ? srcRead.settings.info : null);
  const srcFail = $derived(srcRead?.state === 'done' && !srcRead.settings.ok ? srcRead.settings.failure.text : '');
  const sourceLocks = $derived(srcInfo ? srcInfo.managed.locks.map((l) => l.package).sort() : []);
  const sourceKey = $derived(sourceLocks.join(','));
  const sourceDoc = $derived<SourceDoc | null>(srcInfo ? { settings: srcInfo.managed, file: srcInfo.file } : null);
  const notes = $derived(sourceDoc ? sourceNotes(sourceDoc) : null);

  $effect(() => {
    void epoch;
    if (undoMode || !source) return;
    const id = source;
    if (!untrack(() => reads[id])) void load(id, []);
  });
  $effect(() => {
    void epoch;
    if (undoMode || !srcInfo) return;
    const key = sourceKey;
    const names = untrack(() => sourceLocks);
    for (const h of hosts) {
      // A server that cannot take part (no daemon, left out) is not called at all.
      if (h.id === source || !picked[h.id] || !untrack(() => eligOf(h.id).ok)) continue;
      const r = untrack(() => reads[h.id]);
      if (!r || (r.state === 'done' && r.key !== key)) void load(h.id, names);
    }
  });
  $effect(() => {
    void epoch;
    if (!undoMode) return;
    for (const s of undoSteps) if (untrack(() => eligOf(s.host).ok) && !untrack(() => reads[s.host])) void load(s.host, []);
  });

  function reread() {
    epoch += 1;
    reads = {};
    acked = false;
    nowMs = Date.now();
  }
  function changeSource() {
    choices = {};
    reread();
  }

  onMount(() => {
    void bulk.init();
    dialog?.showModal();
    const t = setInterval(() => (nowMs = Date.now()), 15_000);
    return () => clearInterval(t);
  });

  // ---- what each server would get ----
  const options = $derived({ fields: { ...fields }, strategy });
  const pendingOf = (id: string): Record<string, Pending> => Object.fromEntries((statuses[id]?.updates ?? []).map((u) => [u.package, { security: isSecurityRepo(u.repo), version: u.new }]));

  type Outcome =
    | { kind: 'idle' }
    | { kind: 'loading' }
    | { kind: 'blocked'; text: string }
    | { kind: 'failed'; cls: ReadClass | 'read_only'; text: string }
    | { kind: 'plan'; plan: CopyPlan; pending: Record<string, Pending> };

  const targetRows = $derived(
    undoMode
      ? []
      : hosts
          .filter((h) => h.id !== source)
          .map((h) => {
            const elig = eligOf(h.id);
            const isPicked = !!picked[h.id];
            const rd = reads[h.id];
            let outcome: Outcome = { kind: 'idle' };
            if (!elig.ok) outcome = { kind: 'blocked', text: elig.reason };
            else if (isPicked && sourceDoc) {
              const r = reads[h.id];
              if (!r || r.state === 'loading' || r.key !== sourceKey) outcome = { kind: 'loading' };
              else if (!r.settings.ok) outcome = { kind: 'failed', cls: r.settings.failure.cls, text: r.settings.failure.text };
              else if (!r.settings.info.writable) outcome = { kind: 'failed', cls: 'read_only', text: `Read-only: ${r.settings.info.note || 'the daemon cannot change the policy file on this server.'}` };
              else {
                const pending = pendingOf(h.id);
                outcome = { kind: 'plan', plan: planCopy(sourceDoc, { info: r.settings.info, states: r.states?.states ?? null, pending }, options, choices[h.id] ?? {}), pending };
              }
            }
            return { host: h, elig, isPicked, outcome, at: rd?.state === 'done' ? rd.settings.at : null };
          }),
  );

  type UndoOutcome = { kind: 'loading' } | { kind: 'blocked'; text: string } | { kind: 'failed'; text: string } | { kind: 'plan'; plan: UndoPlan };
  const undoRows = $derived(
    undoSteps.map((s) => {
      const elig = eligOf(s.host);
      const r = reads[s.host];
      let outcome: UndoOutcome = { kind: 'loading' };
      if (!elig.ok) outcome = { kind: 'blocked', text: elig.reason };
      else if (r?.state === 'done') outcome = r.settings.ok ? { kind: 'plan', plan: planUndo(s.undo!, r.settings.info) } : { kind: 'failed', text: r.settings.failure.text };
      const includable = outcome.kind === 'plan' && (outcome.plan.cls === 'undo' || outcome.plan.cls === 'file_changed');
      const isPicked = includable && (picked[s.host] ?? (outcome.kind === 'plan' && outcome.plan.cls === 'undo'));
      return { step: s, outcome, includable, isPicked, at: r?.state === 'done' ? r.settings.at : null };
    }),
  );

  const copyPlans = $derived(targetRows.flatMap((r) => (r.outcome.kind === 'plan' ? [{ row: r, plan: r.outcome.plan, pending: r.outcome.pending, name: r.host.name }] : [])));
  const readyCopy = $derived(copyPlans.filter((p) => p.plan.state === 'ready'));
  const readyUndo = $derived(undoRows.flatMap((r) => (r.isPicked && r.outcome.kind === 'plan' ? [{ row: r, plan: r.outcome.plan }] : [])));
  const writing = $derived<(CopyPlan | UndoPlan)[]>(undoMode ? readyUndo.map((p) => p.plan) : readyCopy.map((p) => p.plan));
  const conf = $derived(confirmation(writing, undoMode));
  const anyLoading = $derived(undoMode ? undoRows.some((r) => r.outcome.kind === 'loading') : targetRows.some((r) => r.outcome.kind === 'loading') || (!!source && !srcInfo && !srcFail));
  const oldestRead = $derived.by(() => {
    const times = [...(srcRead?.state === 'done' ? [srcRead.settings.at] : []), ...targetRows.flatMap((r) => (r.isPicked && r.at ? [r.at] : [])), ...undoRows.flatMap((r) => (r.at ? [r.at] : []))];
    return times.length ? Math.min(...times) : null;
  });
  const stale = $derived(oldestRead !== null && previewStale(oldestRead, nowMs));
  const tooBig = $derived(
    recordProblem(
      undoMode
        ? readyUndo.map((p) => ({ host: p.row.step.host, name: p.row.step.name, before: p.plan.current, result: p.plan.result, revision: p.plan.expectRevision }))
        : readyCopy.map((p) => ({ host: p.row.host.id, name: p.row.host.name, before: p.plan.before, result: p.plan.result, revision: p.plan.revision })),
    ),
  );
  const legacy = $derived(conf.legacyNotice);
  const paceProblem = $derived(limitsProblem(limits));

  const blockedWhy = $derived.by(() => {
    if (bulk.working) return 'Another run is in progress. Wait for it to end.';
    if (!undoMode && !source) return 'Choose the server to copy from.';
    if (!undoMode && srcFail) return 'The source could not be read.';
    if (!undoMode && notes && notes.problems.length) return 'The source has a lock name that is not a valid package name.';
    if (!undoMode && !targetRows.some((r) => r.isPicked)) return 'Tick the servers to copy to.';
    if (anyLoading) return 'Still reading the servers.';
    if (stale) return 'This preview is more than 10 minutes old. Read again first.';
    if (writing.length === 0) return 'Nothing to write.';
    if (tooBig) return tooBig;
    if (legacy && !acked) return 'Acknowledge the notice about the old Python tool first.';
    if (paceProblem) return paceProblem;
    return '';
  });

  // ---- totals, in words ----
  type Tally = 'write' | 'same' | 'moved' | 'cannot' | 'later' | 'wait';
  const tally = $derived.by((): Tally[] => {
    if (undoMode) {
      return undoRows
        .filter((r) => r.isPicked || !r.includable)
        .map((r): Tally => (r.outcome.kind !== 'plan' ? 'cannot' : r.isPicked ? 'write' : r.outcome.plan.cls === 'moved_on' ? 'moved' : 'same'));
    }
    // Nothing is read, so nothing is counted, until the source is known.
    if (!sourceDoc) return [];
    return targetRows
      .filter((r) => r.isPicked)
      .map((r): Tally => {
        const o = r.outcome;
        if (o.kind === 'plan') return o.plan.state === 'ready' ? 'write' : 'same';
        if (o.kind === 'failed') return o.cls === 'unreachable' || o.cls === 'busy' ? 'later' : 'cannot';
        if (o.kind === 'blocked') return o.text.startsWith('Not started') ? 'later' : 'cannot';
        return 'wait';
      });
  });
  const totals = $derived.by(() => {
    const n = (k: Tally) => tally.filter((t) => t === k).length;
    const parts = [`Write on ${n('write')} server${n('write') === 1 ? '' : 's'}`];
    if (n('same')) parts.push(`${n('same')} already ${undoMode ? 'as before' : 'identical'}`);
    if (n('moved')) parts.push(`${n('moved')} moved on and left alone`);
    if (n('cannot')) parts.push(`${n('cannot')} cannot be changed`);
    if (n('later')) parts.push(`${n('later')} unreachable or busy, to retry later`);
    if (n('wait')) parts.push(`${n('wait')} still being read`);
    return `${parts.join(', ')}.`;
  });

  // ---- actions ----
  const setChoice = (host: string, pkg: string, on: boolean) => (choices[host] = { ...(choices[host] ?? {}), [pkg]: on });
  function pickAll(on: boolean) {
    const next: Record<string, boolean> = {};
    if (on) for (const r of targetRows) if (r.elig.ok) next[r.host.id] = true;
    picked = next;
  }

  const TITLE_UNDO = 'Undo a settings copy';

  function begin() {
    confirming = false;
    const limitsNow = { maxParallel: limits.maxParallel, stopAfter: limits.stopAfter, canary: limits.canary };
    let items: Item[];
    if (undoMode) {
      items = undoRows
        .filter((r) => r.isPicked && r.outcome.kind === 'plan')
        .map((r) => {
          const p = (r.outcome as { plan: UndoPlan }).plan;
          return { host: r.step.host, name: r.step.name, ok: true, reason: '', meta: { settings: { expectRevision: p.expectRevision, before: p.current, result: p.result, holds: r.step.undo!.result, fileMayChange: p.cls === 'file_changed' } } };
        });
    } else {
      const ordered = orderTargets(readyCopy);
      items = ordered.map((t) => ({ host: t.row.host.id, name: t.row.host.name, ok: true, reason: '', meta: { settings: { expectRevision: t.plan.revision, before: t.plan.before, result: t.plan.result } } }));
      // Servers that were ticked but need nothing, or cannot be written, are listed in the run with the reason (not written).
      for (const r of targetRows) {
        if (!r.isPicked || ordered.some((t) => t.row.host.id === r.host.id)) continue;
        const reason = r.outcome.kind === 'plan' ? 'Already identical; nothing to write.' : r.outcome.kind === 'failed' || r.outcome.kind === 'blocked' ? r.outcome.text : 'Not read.';
        items.push({ host: r.host.id, name: r.host.name, ok: false, reason });
      }
    }
    void bulk.saveLimits('settings', limitsNow.maxParallel, limitsNow.stopAfter, limitsNow.canary);
    bulk.start('settings', items, limitsNow, onprobe, undoMode ? { title: TITLE_UNDO, undoOf: undoRun!.id } : { source });
    started = true;
    void tick().then(() => heading?.focus());
  }

  // ---- progress ----
  const run = $derived(started ? bulk.active : null);
  const finished = $derived(run ? run.steps.filter((s) => s.state === 'ok' || s.state === 'failed' || s.state === 'skipped' || s.state === 'unknown').length : 0);
  const pct = $derived(run && run.steps.length ? Math.round((finished / run.steps.length) * 100) : 0);
  const wrote = $derived(!!run && run.state !== 'running' && run.steps.some((s) => s.undo?.revision_after));

  function again() {
    if (!run) return;
    const hostsLeft = unfinishedHosts(run);
    if (run.undoOf) {
      const original = bulk.history.find((h) => h.id === run.undoOf);
      if (original) return copyDialog.undo(original, hostsLeft);
    }
    copyDialog.copy(run.source ?? null, hostsLeft, false);
  }

  // ---- words ----
  const modeWord = (s: UpdateSettings) => (s.upgrade_mode === 'safe' ? 'Safe (never removes a package)' : 'Full upgrade');
  const cacheWord = (s: UpdateSettings) => (s.cache_clean === 'obsolete' ? 'Obsolete only' : 'Clean all');
  const stagesOff = (s: UpdateSettings) => (s.skip.length ? s.skip.map((id) => SKIPPABLE_STAGES.find((x) => x.id === id)?.label ?? id).join(', ') : 'none');
  const afterLine = (s: UpdateSettings) => `After: ${modeWord(s)} · cache ${cacheWord(s).toLowerCase()} · steps off: ${stagesOff(s)} · ${s.locks.length} lock${s.locks.length === 1 ? '' : 's'}${s.locks.length ? ` (${s.locks.map((l) => l.package).join(', ')})` : ''}`;
  const FAIL_BADGE: Record<string, string> = { unsupported: 'Old daemon', file_problem: 'Policy file problem', unreachable: 'Unreachable', busy: 'Busy', error: 'Error', read_only: 'Read-only' };
  const sourceCandidates = $derived(hosts.map((h) => ({ host: h, ok: viewFor(h.id).availability === 'ready' && viewFor(h.id).settingsSupported, why: viewFor(h.id).availability !== 'ready' ? 'no daemon answering' : !viewFor(h.id).settingsSupported ? 'old daemon' : '' })));
  const confirmList = $derived(undoMode ? readyUndo.map((p) => ({ id: p.row.step.host, name: p.row.step.name, n: p.plan.sentences.length })) : readyCopy.map((p) => ({ id: p.row.host.id, name: p.row.host.name, n: p.plan.sentences.length })));
  /** The row's sentence without its package name (the name is shown in bold above it). */
  const bare = (row: { package: string; text: string }) => (row.text.startsWith(`${row.package}: `) ? row.text.slice(row.package.length + 2) : row.text);
</script>

<dialog class="dialog dialog-lg cps-dialog" bind:this={dialog} aria-labelledby="cps-title" onclose={onclose}>
  <h3 class="dialog-title" id="cps-title">{undoMode ? TITLE_UNDO : 'Copy update settings'}</h3>

  {#if !started}
    {#if undoMode}
      <p class="cps-lead muted">Puts back what each server had before this copy. A server whose settings were changed again since is left alone and listed as moved on. Locks the copy released are held again at the version installed now, not the old one.</p>
    {:else}
      <p class="cps-lead muted">Copies four things from one server to others: upgrade mode, cache cleaning, the steps that run, and the <b>names</b> of locked applications. Versions and dates are never copied: each server stamps its own. Rules written by hand in a policy file are never copied or changed. Nothing is written until you confirm the preview below.</p>

      <section class="cps-block" aria-labelledby="cps-from">
        <h4 class="cps-h4" id="cps-from">Copy from</h4>
        {#if sourceFixed}
          <p class="cps-p"><b>{nameOf(source)}</b> <span class="muted">(its settings as saved on the server)</span></p>
        {:else}
          <label class="field cps-field">
            Server to copy from
            <select bind:value={source} onchange={changeSource}>
              <option value="" disabled>Choose a server…</option>
              {#each sourceCandidates as c (c.host.id)}<option value={c.host.id} disabled={!c.ok}>{c.host.name}{c.ok ? '' : ` (${c.why})`}</option>{/each}
            </select>
          </label>
        {/if}
        {#if source && !srcInfo && !srcFail}<p class="cps-p muted" role="status">Reading {nameOf(source)}…</p>{/if}
        {#if srcFail}<p class="banner tone-down" role="alert">{nameOf(source)}: {srcFail}</p>{/if}
        {#if srcInfo && sourceDoc}
          <p class="cps-p">{modeWord(srcInfo.managed)} · cache: {cacheWord(srcInfo.managed).toLowerCase()} · steps off: {stagesOff(srcInfo.managed)} · <b>{srcInfo.managed.locks.length}</b> locked application{srcInfo.managed.locks.length === 1 ? '' : 's'}</p>
          {#if srcInfo.managed.locks.length}
            <details class="cps-details"><summary>Show the locked applications</summary><p class="cps-p">{#each srcInfo.managed.locks as l (l.package)}<code class="cps-code">{l.package}</code>{' '}{/each}</p></details>
          {/if}
          {#if notes && notes.notCopied.length}<p class="cps-p muted">{nameOf(source)} also has rules written by hand that are not copied: {notes.notCopied.join('; ')}.</p>{/if}
          {#each notes?.warnings ?? [] as w (w)}<p class="banner tone-warn">{w}</p>{/each}
          {#if notes && notes.problems.length}<p class="banner tone-down" role="alert">{notes.problems[0]}</p>{/if}
        {/if}
      </section>

      <section class="cps-block">
        <fieldset class="cps-fieldset">
          <legend>What to copy</legend>
          <label class="field-check"><input type="checkbox" bind:checked={fields.upgradeMode} /> Upgrade mode{srcInfo ? ` (${srcInfo.managed.upgrade_mode === 'safe' ? 'safe' : 'full'})` : ''}</label>
          <label class="field-check"><input type="checkbox" bind:checked={fields.cacheMode} /> Cache cleaning{srcInfo ? ` (${srcInfo.managed.cache_clean === 'obsolete' ? 'obsolete only' : 'clean all'})` : ''}</label>
          <label class="field-check"><input type="checkbox" bind:checked={fields.skip} /> Steps that are turned off</label>
          <label class="field-check"><input type="checkbox" bind:checked={fields.locks} /> Locked applications</label>
          <p class="cps-hint muted">An unticked item is left exactly as each server has it.</p>
        </fieldset>
        <fieldset class="cps-fieldset" disabled={!fields.skip && !fields.locks}>
          <legend>Turned-off steps and locks</legend>
          <label class="field-check"><input type="radio" name="cps-strategy" value="add" bind:group={strategy} /> <span><b>Add</b> to what each server already has <span class="muted">(default: it can only make a server do less)</span></span></label>
          <label class="field-check"><input type="radio" name="cps-strategy" value="identical" bind:group={strategy} /> <span><b>Make identical</b> <span class="muted">(removes a server's own locks and turned-off steps that the source lacks; each one is named in the preview and you must type a phrase)</span></span></label>
        </fieldset>
      </section>

      <section class="cps-block" aria-labelledby="cps-to">
        <div class="cps-to-head">
          <h4 class="cps-h4" id="cps-to">Copy to</h4>
          <span class="cps-to-tools">
            <button class="btn btn-secondary btn-sm" type="button" onclick={() => pickAll(true)} disabled={!source}>Select all that can take part</button>
            <button class="btn btn-secondary btn-sm" type="button" onclick={() => pickAll(false)}>None</button>
          </span>
        </div>
        {#if !source}<p class="cps-p muted">Choose the source first.</p>{/if}
        <ul class="cps-targets">
          {#each targetRows as r (r.host.id)}
            <li class="cps-target" class:cps-off={!r.elig.ok}>
              <div class="cps-target-head">
                <label class="cps-pick">
                  <input type="checkbox" checked={r.isPicked} disabled={!source} onchange={(e) => (picked[r.host.id] = e.currentTarget.checked)} />
                  <b>{r.host.name}</b>
                </label>
                {#if !r.elig.ok}<span class="badge badge-sq tone-muted">{r.isPicked ? 'Will be skipped' : 'Not available'}</span><span class="cps-why muted">{r.elig.reason}</span>
                {:else if r.outcome.kind === 'loading'}<span class="cps-why muted" role="status">Reading…</span>
                {:else if r.outcome.kind === 'failed'}<span class="badge badge-sq tone-warn">{FAIL_BADGE[r.outcome.cls]}</span><span class="cps-why">{r.outcome.text}</span>
                {:else if r.outcome.kind === 'plan'}
                  {#if r.outcome.plan.state === 'in_sync'}<span class="badge badge-sq tone-ok">Already identical</span><span class="cps-why muted">Nothing is written.</span>
                  {:else}<span class="badge badge-sq tone-info">{r.outcome.plan.sentences.length} change{r.outcome.plan.sentences.length === 1 ? '' : 's'}</span>{#if r.outcome.plan.needsTyped}<span class="badge badge-sq tone-warn">Needs the typed phrase</span>{/if}{/if}
                {/if}
              </div>
              {#if r.outcome.kind === 'plan'}
                {@const p = r.outcome.plan}
                {@const isOpen = p.warnings.length > 0 || p.needsTyped}
                {#if p.state === 'ready' || p.rows.length || p.notes.length}
                  <details class="cps-detail" open={isOpen}>
                    <summary>What will happen on {r.host.name}</summary>
                    {#if p.sentences.length}<ul class="cps-sent">{#each p.sentences as s (s)}<li>{s}</li>{/each}</ul>{/if}
                    {#if p.rows.length}
                      <ul class="cps-locks" aria-label="Locks from the source on {r.host.name}">
                        {#each p.rows as row (row.package)}
                          <li class="cps-lock" class:cps-red={row.security} class:cps-amber={row.differs && !row.security} class:cps-skip={!row.selectable && row.status !== 'already'}>
                            {#if row.selectable}
                              <label class="cps-lock-label">
                                <input type="checkbox" checked={row.ticked} onchange={(e) => setChoice(r.host.id, row.package, e.currentTarget.checked)} />
                                <span><code class="cps-code">{row.package}</code> {#if row.security}<span class="badge badge-sq tone-down">Security update pending</span>{:else if row.differs}<span class="badge badge-sq tone-warn">Different version</span>{:else if !row.checked}<span class="badge badge-sq tone-muted">Not checked</span>{/if}<br /><span class="cps-lock-text">{bare(row)}</span>{#if row.note}<br /><span class="muted small">{row.note}</span>{/if}</span>
                              </label>
                            {:else}
                              <span class="cps-lock-label"><span class="cps-mark" aria-hidden="true">{row.status === 'already' ? '✓' : '–'}</span><span><code class="cps-code">{row.package}</code><br /><span class="cps-lock-text muted">{bare(row)}</span></span></span>
                            {/if}
                          </li>
                        {/each}
                      </ul>
                    {/if}
                    {#each p.warnings.filter((w) => !w.ref) as w (w.text)}<p class="banner tone-warn cps-banner">{w.text}</p>{/each}
                    {#each p.notes as n (n)}<p class="cps-hint muted">{n}</p>{/each}
                    {#if p.state === 'ready'}<p class="cps-after muted">{afterLine(p.result)}</p>{/if}
                  </details>
                {/if}
              {/if}
            </li>
          {:else}
            <li class="muted cps-p">There are no other servers.</li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if undoMode}
      <ul class="cps-targets">
        {#each undoRows as r (r.step.host)}
          <li class="cps-target" class:cps-off={!r.includable}>
            <div class="cps-target-head">
              <label class="cps-pick">
                <input type="checkbox" checked={r.isPicked} disabled={!r.includable} onchange={(e) => (picked[r.step.host] = e.currentTarget.checked)} />
                <b>{r.step.name}</b>
              </label>
              {#if r.outcome.kind === 'loading'}<span class="cps-why muted" role="status">Reading…</span>
              {:else if r.outcome.kind === 'blocked'}<span class="badge badge-sq tone-muted">Not available</span><span class="cps-why muted">{r.outcome.text}</span>
              {:else if r.outcome.kind === 'failed'}<span class="badge badge-sq tone-warn">Cannot read</span><span class="cps-why">{r.outcome.text}</span>
              {:else if r.outcome.plan.cls === 'undo'}<span class="badge badge-sq tone-info">Can be undone</span>
              {:else if r.outcome.plan.cls === 'file_changed'}<span class="badge badge-sq tone-warn">File changed elsewhere</span><span class="cps-why">{r.outcome.plan.text} Tick it to undo anyway.</span>
              {:else if r.outcome.plan.cls === 'moved_on'}<span class="badge badge-sq tone-down">Moved on</span><span class="cps-why">{r.outcome.plan.text}</span>
              {:else}<span class="badge badge-sq tone-ok">Already as before</span><span class="cps-why muted">Nothing to do.</span>{/if}
            </div>
            {#if r.outcome.kind === 'plan' && r.includable}
              {@const p = r.outcome.plan}
              <details class="cps-detail" open={p.needsTyped}>
                <summary>What will happen on {r.step.name}</summary>
                <ul class="cps-sent">{#each p.sentences as s (s)}<li>{s}</li>{/each}</ul>
                {#if p.relocked.length}<p class="cps-hint muted">Re-locked at the version installed now, not the one recorded: {p.relocked.join(', ')}.</p>{/if}
                <p class="cps-after muted">{afterLine(p.result)}</p>
              </details>
            {/if}
          </li>
        {:else}
          <li class="cps-p muted">This run wrote nothing that can be undone.</li>
        {/each}
      </ul>
    {/if}

    <details class="cps-details cps-pace">
      <summary>Pace and safety: {limits.maxParallel} at a time · {limits.stopAfter ? `stops after ${limits.stopAfter} failure${limits.stopAfter === 1 ? '' : 's'}` : 'never stops early'}{limits.canary ? ` · ${limits.canary} server${limits.canary === 1 ? '' : 's'} first` : ''}<span class="muted small"> · change</span></summary>
      <fieldset class="cps-limits">
        <label>Work on up to <input class="cps-num" type="number" min="1" max="8" bind:value={limits.maxParallel} aria-label="Servers at a time" /> servers at a time</label>
        <label>Stop starting new servers after <input class="cps-num" type="number" min="0" max="50" bind:value={limits.stopAfter} aria-label="Failures before stopping" /> failures <span class="muted small">(0 = never)</span></label>
        <label>Start with <input class="cps-num" type="number" min="0" max="3" bind:value={limits.canary} aria-label="Servers to try first" /> server(s) first, and carry on only if they succeed <span class="muted small">(0 = none)</span></label>
        <p class="muted small">The first server proves the shape: the daemon accepts it, the package manager can hold, and the reply matches this preview. A server that is busy or unreachable is skipped and does not count as a failure.</p>
      </fieldset>
    </details>

    {#if legacy}
      <label class="cps-ack">
        <input type="checkbox" bind:checked={acked} />
        <span>This writes the words <code class="cps-code">upgrade-mode</code> or <code class="cps-code">cache-clean</code> into a policy file that had neither. The old Python tool rejects them. That is fine if it no longer runs there; this app cannot tell. I understand.</span>
      </label>
    {/if}

    <footer class="cps-foot">
      <p class="cps-totals" role="status" aria-live="polite">{totals}{#if blockedWhy}{' '}<span class="muted">{blockedWhy}</span>{/if}</p>
      <div class="btn-row end">
        <button class="btn btn-secondary" type="button" onclick={closeNow}>Cancel</button>
        <button class="btn btn-secondary" type="button" onclick={reread} disabled={!source && !undoMode}>Read again</button>
        <button class="btn" type="button" disabled={!!blockedWhy} onclick={() => (confirming = true)} title={blockedWhy}>{undoMode ? 'Undo…' : 'Copy…'}</button>
      </div>
    </footer>
  {:else if !run}
    <p class="cps-p muted" role="status">This run was dismissed from the fleet page. It is kept under Past runs.</p>
    <div class="btn-row end"><button class="btn" type="button" onclick={closeNow}>Close</button></div>
  {:else}
    <section aria-label="Progress">
      <h4 class="cps-h4" tabindex="-1" bind:this={heading}>{run.state === 'running' ? (undoMode ? 'Undoing…' : 'Copying…') : run.state === 'done' ? 'Finished' : run.state === 'breaker' ? 'Stopped early' : 'Stopped'}</h4>
      <div class="gauge cps-meter" role="progressbar" aria-label="Servers finished" aria-valuemin="0" aria-valuemax={run.steps.length} aria-valuenow={finished}>
        <div class="gauge-fill" class:tone-down={run.state === 'breaker'} style:--pct={pct}></div>
      </div>
      <p class="cps-totals" role="status" aria-live="polite">{finished} of {run.steps.length} finished · {runSummary(run)}</p>
      {#if run.note}<p class="banner tone-warn" role="status">{run.note}</p>{/if}
      {#if bulk.historyProblem}<p class="banner tone-warn" role="alert">{bulk.historyProblem}</p>{/if}
      <ul class="cps-steps">
        {#each run.steps as s (s.host)}
          <li class="cps-step cps-step-{s.state}"><span class="cps-mark" aria-hidden="true">{STEP_MARK[s.state]}</span><b>{s.name}</b><span class="cps-step-text"><span class="sr">{STEP_WORD[s.state]}. </span>{s.text}</span></li>
        {/each}
      </ul>
      <div class="btn-row end">
        {#if run.state === 'running'}
          <button class="btn btn-secondary" type="button" onclick={() => bulk.stop()}>Stop starting new servers</button>
        {:else}
          {#if unfinishedHosts(run).length}<button class="btn btn-secondary" type="button" onclick={again}>Retry the {unfinishedHosts(run).length} that did not finish</button>{/if}
          {#if wrote}<button class="btn btn-secondary" type="button" onclick={() => copyDialog.undo(run, [])}>{run.undoOf ? 'Undo this undo' : 'Undo this copy'}…</button>{/if}
        {/if}
        <button class="btn" type="button" onclick={closeNow}>{run.state === 'running' ? 'Close (it keeps running)' : 'Close'}</button>
      </div>
    </section>
  {/if}
</dialog>

<ConfirmDialog
  open={confirming}
  title={undoMode ? 'Undo this copy?' : 'Copy these settings?'}
  confirmLabel={`${undoMode ? 'Undo on' : 'Copy to'} ${conf.writes} server${conf.writes === 1 ? '' : 's'}`}
  typeToConfirm={conf.phrase}
  onconfirm={begin}
  oncancel={() => (confirming = false)}
>
  <p>{totals}</p>
  {#if conf.why.length}<p>You are asked to type a phrase because {conf.why.join('; and because ')}.</p>{/if}
  {#if !undoMode}<p class="muted small">Only the four items you ticked are written, in a clearly marked block of each policy file. The old file is kept. You can undo this copy afterwards from the run's entry in the history, as long as a server's settings have not been changed again.</p>{/if}
  <ul>
    {#each confirmList as w (w.id)}
      <li><b>{w.name}</b> <span class="muted">{w.n} change{w.n === 1 ? '' : 's'}</span></li>
    {/each}
  </ul>
</ConfirmDialog>

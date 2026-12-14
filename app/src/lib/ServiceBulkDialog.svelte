<script lang="ts">
  import { onMount, tick, untrack } from 'svelte';
  import { daemonCall } from './api.ts';
  import { bulk } from './bulk.svelte.ts';
  import type { Item, Run } from './bulkrun.ts';
  import { STEP_MARK, STEP_WORD, limitsProblem, runSummary, unfinishedHosts } from './bulkrun.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { viewFor } from './daemon.svelte.ts';
  import { serviceEligibility } from './derive.ts';
  import { bootWords, confirmation, inverseOf, needsSecondTick, planServer, readUnitFor, recordProblem, stateWords, undoSteps, undoable, unitChoices, unitNameProblem } from './servicebulk.ts';
  import type { ServerPlan, SkipWhy, UnitRead } from './servicebulk.ts';
  import { serviceDialog } from './servicedialog.svelte.ts';
  import type { ServiceRequest } from './servicedialog.svelte.ts';
  import { BULK_ROUTINE, BULK_SECOND_TICK, effect as effectWords, label } from './services.ts';
  import { limiter, previewStale, withTimeout } from './settingscopy.ts';
  import type { Call } from './settingscopy.ts';
  import type { Host, HostStatus, ServiceAction } from './types.ts';

  let { request, hosts, statuses, onprobe, onclose }: { request: ServiceRequest; hosts: Host[]; statuses: Record<string, HostStatus>; onprobe: (id: string) => Promise<HostStatus>; onclose: () => void } = $props();

  // The dialog is mounted fresh for every request, so what it was opened for is read once.
  const req = untrack(() => request);
  const undoMode = req.mode === 'undo';
  const undoRun: Run | null = req.mode === 'undo' ? req.run : null;
  const undoList = undoRun && req.mode === 'undo' ? undoSteps(undoRun, req.hosts) : [];
  const sourceId = req.mode === 'run' ? req.source : null;
  const uid = $props.id();

  let dialog = $state<HTMLDialogElement>();
  let unitText = $state(req.mode === 'run' ? req.unit : '');
  /** The unit the servers were asked about: set when the person leaves the box, picks a suggestion or presses Enter. */
  let unit = $state(req.mode === 'run' && !unitNameProblem(req.unit) ? req.unit : '');
  let touched = $state(false);
  let action = $state<ServiceAction>(req.mode === 'run' ? req.action : 'restart');
  let secondTick = $state(req.mode === 'run' && needsSecondTick(req.action));
  let picked = $state<Record<string, boolean>>(Object.fromEntries((req.mode === 'run' ? (req.targets.length ? req.targets : untrack(() => hosts).map((h) => h.id).filter((id) => id !== sourceId)) : []).map((h) => [h, true])));
  let confirming = $state(false);
  let limits = $state({ ...bulk.limitsFor('service') });
  let nowMs = $state(Date.now());
  let started = $state(false);
  let heading = $state<HTMLElement>();
  /** Closes through the dialog itself, so the browser puts keyboard focus back on the button that opened it. */
  const closeNow = () => (dialog?.open ? dialog.close() : onclose());

  // ---- reading: always fresh, at most 8 at a time, each bounded to 20 seconds ----
  type Read = { state: 'loading' } | { state: 'done'; read: UnitRead };
  let reads = $state<Record<string, Read>>({});
  /** Bumped when everything must be read again; a read that finishes for an older epoch is thrown away. */
  let epoch = $state(0);
  const limit = limiter(8);
  const bound = withTimeout(20_000);
  const call: Call = (h, op) => daemonCall(h, op);

  async function load(id: string, u: string) {
    const mine = epoch;
    reads[id] = { state: 'loading' };
    const read = await limit(() => readUnitFor(call, id, u, Date.now(), bound));
    if (mine === epoch) reads[id] = { state: 'done', read };
  }

  const byId = $derived(new Map(hosts.map((h) => [h.id, h])));
  const featuresOf = (id: string) => viewFor(id).status?.features;
  const eligOf = (id: string) => serviceEligibility({ excluded: bulk.isExcluded(id), availability: viewFor(id).availability, jobRunning: !!viewFor(id).status?.running, features: featuresOf(id) });

  $effect(() => {
    void epoch;
    if (undoMode) {
      for (const s of undoList) if (untrack(() => eligOf(s.host).ok) && !untrack(() => reads[s.host])) void load(s.host, s.svc!.unit);
      return;
    }
    const u = unit;
    if (!u) return;
    for (const h of hosts) {
      // A server that cannot take part (no daemon, left out, too old) is not called at all.
      if (h.id === sourceId || !picked[h.id] || !untrack(() => eligOf(h.id).ok)) continue;
      if (!untrack(() => reads[h.id])) void load(h.id, u);
    }
  });

  function reread() {
    epoch += 1;
    reads = {};
    nowMs = Date.now();
  }
  /** The person left the unit box (or chose a suggestion): ask every ticked server about that unit. */
  function commitUnit() {
    touched = true;
    const next = unitText.trim();
    unitText = next;
    if (unitNameProblem(next)) {
      unit = '';
      reread();
      return;
    }
    if (next !== unit) {
      unit = next;
      reread();
    }
  }

  onMount(() => {
    void bulk.init();
    dialog?.showModal();
    const t = setInterval(() => (nowMs = Date.now()), 15_000);
    return () => clearInterval(t);
  });

  // ---- what each server would get ----
  type Outcome = { kind: 'idle' } | { kind: 'loading' } | { kind: 'blocked'; text: string } | { kind: 'plan'; plan: ServerPlan };

  const rows = $derived(
    undoMode
      ? []
      : hosts
          .filter((h) => h.id !== sourceId)
          .map((h) => {
            const elig = eligOf(h.id);
            const isPicked = !!picked[h.id];
            const r = reads[h.id];
            let outcome: Outcome = { kind: 'idle' };
            if (!elig.ok) outcome = { kind: 'blocked', text: elig.reason };
            else if (isPicked && unit) outcome = !r || r.state === 'loading' ? { kind: 'loading' } : { kind: 'plan', plan: planServer(unit, action, r.read, { features: featuresOf(h.id) }) };
            return { host: h, elig, isPicked, outcome, at: r?.state === 'done' ? r.read.at : null };
          }),
  );

  const undoRows = $derived(
    undoList.map((s) => {
      const elig = eligOf(s.host);
      const inv = inverseOf(s.svc!)!;
      const r = reads[s.host];
      let outcome: Outcome = { kind: 'loading' };
      if (!elig.ok) outcome = { kind: 'blocked', text: elig.reason };
      else if (r?.state === 'done') outcome = { kind: 'plan', plan: planServer(s.svc!.unit, inv.action, r.read, { features: featuresOf(s.host), holds: inv.holds }) };
      const includable = outcome.kind === 'plan' && outcome.plan.state === 'ready';
      const isPicked = includable && (picked[s.host] ?? true);
      return { step: s, inv, outcome, includable, isPicked, at: r?.state === 'done' ? r.read.at : null };
    }),
  );

  /** What the run sends, per server that will run it. */
  const readyRows = $derived(
    undoMode
      ? undoRows.flatMap((r) => (r.isPicked && r.outcome.kind === 'plan' ? [{ id: r.step.host, name: r.step.name, unit: r.step.svc!.unit, action: r.inv.action, plan: r.outcome.plan, holds: r.inv.holds }] : []))
      : rows.flatMap((r) => (r.isPicked && r.outcome.kind === 'plan' && r.outcome.plan.state === 'ready' ? [{ id: r.host.id, name: r.host.name, unit, action, plan: r.outcome.plan, holds: undefined }] : [])).sort((a, b) => a.name.localeCompare(b.name)),
  );
  const shownUnit = $derived(undoMode ? (undoRun?.service?.unit ?? '') : unit);
  const shownAction = $derived<ServiceAction>(undoMode ? (undoList[0] ? inverseOf(undoList[0].svc!)!.action : 'start') : action);
  const conf = $derived(confirmation(shownUnit, shownAction, readyRows.map((r) => r.plan)));
  const choices = $derived(unitChoices(statuses, hosts.filter((h) => h.id !== sourceId).map((h) => h.id)));
  const known = $derived(hosts.filter((h) => h.id !== sourceId).length);

  const anyLoading = $derived(undoMode ? undoRows.some((r) => r.outcome.kind === 'loading') : rows.some((r) => r.outcome.kind === 'loading'));
  const oldestRead = $derived.by(() => {
    const times = [...rows.flatMap((r) => (r.isPicked && r.at ? [r.at] : [])), ...undoRows.flatMap((r) => (r.at ? [r.at] : []))];
    return times.length ? Math.min(...times) : null;
  });
  const stale = $derived(oldestRead !== null && previewStale(oldestRead, nowMs));
  const tooBig = $derived(recordProblem(readyRows.map((r) => ({ host: r.id, name: r.name, unit: r.unit, action: r.action, before: r.plan.before! }))));
  const paceProblem = $derived(limitsProblem(limits));
  const unitProblem = $derived(unitText.trim() ? unitNameProblem(unitText.trim()) : touched ? unitNameProblem('') : '');

  const blockedWhy = $derived.by(() => {
    if (bulk.working) return 'Another run is in progress. Wait for it to end.';
    if (!undoMode && unitText.trim() !== unit) return 'Press Enter or leave the unit box to check the servers.';
    if (!undoMode && !unit) return 'Choose the unit.';
    if (!undoMode && !rows.some((r) => r.isPicked)) return 'Tick the servers to change.';
    if (anyLoading) return 'Still reading the servers.';
    if (stale) return 'This preview is more than 10 minutes old. Read again first.';
    if (readyRows.length === 0) return 'Nothing to do.';
    if (tooBig) return tooBig;
    if (paceProblem) return paceProblem;
    return '';
  });

  // ---- totals, in words ----
  type Tally = 'run' | 'skip' | 'later' | 'cannot' | 'wait';
  const tally = $derived.by((): Tally[] => {
    const of = (o: Outcome, isPicked: boolean): Tally => {
      if (o.kind === 'loading') return 'wait';
      if (o.kind === 'blocked') return o.text.startsWith('Not started') ? 'later' : 'skip';
      if (o.kind === 'plan') return o.plan.state === 'ready' ? (isPicked ? 'run' : 'skip') : o.plan.state === 'error' ? 'cannot' : o.plan.text.startsWith('Not started') ? 'later' : 'skip';
      return 'wait';
    };
    if (undoMode) return undoRows.filter((r) => r.isPicked || !r.includable).map((r) => of(r.outcome, r.isPicked));
    if (!unit) return [];
    return rows.filter((r) => r.isPicked).map((r) => of(r.outcome, true));
  });
  const totals = $derived.by(() => {
    const n = (k: Tally) => tally.filter((t) => t === k).length;
    const verb = undoMode ? 'Put back' : label(shownAction);
    const parts = [`${verb} ${shownUnit || 'the unit'} on ${n('run')} server${n('run') === 1 ? '' : 's'}`];
    if (n('skip')) parts.push(`${n('skip')} skipped`);
    if (n('cannot')) parts.push(`${n('cannot')} could not be read`);
    if (n('later')) parts.push(`${n('later')} unreachable or busy, to retry later`);
    if (n('wait')) parts.push(`${n('wait')} still being read`);
    return `${parts.join(', ')}.`;
  });

  // ---- actions ----
  function pickAll(on: boolean) {
    const next: Record<string, boolean> = {};
    if (on) for (const r of rows) if (r.elig.ok) next[r.host.id] = true;
    picked = next;
  }
  function pickAction(a: ServiceAction) {
    action = a;
  }
  function toggleSecond(on: boolean) {
    secondTick = on;
    if (!on && needsSecondTick(action)) action = 'restart';
  }

  function begin() {
    confirming = false;
    const limitsNow = { maxParallel: limits.maxParallel, stopAfter: limits.stopAfter, canary: limits.canary };
    const items: Item[] = readyRows.map((r) => ({ host: r.id, name: r.name, ok: true, reason: '', meta: { service: { unit: r.unit, action: r.action, before: r.plan.before!, ...(r.holds ? { holds: r.holds } : {}) } } }));
    // Servers that were ticked but will not be touched are listed in the run with the reason (nothing is sent to them).
    if (!undoMode) {
      for (const r of rows) {
        if (!r.isPicked || readyRows.some((x) => x.id === r.host.id)) continue;
        items.push({ host: r.host.id, name: r.host.name, ok: false, reason: r.outcome.kind === 'plan' ? r.outcome.plan.text : r.outcome.kind === 'blocked' ? r.outcome.text : 'Not read.' });
      }
    }
    const first = readyRows[0];
    void bulk.saveLimits('service', limitsNow.maxParallel, limitsNow.stopAfter, limitsNow.canary);
    bulk.start('service', items, limitsNow, onprobe, {
      title: undoMode ? `Undo: ${label(undoRun!.service?.action ?? 'start')} ${shownUnit}` : `${label(action)} ${unit}`,
      service: { unit: first.unit, action: first.action },
      ...(undoMode ? { undoOf: undoRun!.id } : {}),
    });
    started = true;
    void tick().then(() => heading?.focus());
  }

  // ---- progress ----
  const run = $derived(started ? bulk.active : null);
  const finished = $derived(run ? run.steps.filter((s) => s.state === 'ok' || s.state === 'failed' || s.state === 'skipped' || s.state === 'unknown').length : 0);
  const pct = $derived(run && run.steps.length ? Math.round((finished / run.steps.length) * 100) : 0);
  const canUndo = $derived(!!run && undoable(run));

  function again() {
    if (!run) return;
    const left = unfinishedHosts(run);
    if (run.undoOf) {
      const original = bulk.history.find((h) => h.id === run.undoOf);
      if (original) return serviceDialog.undo(original, left);
    }
    serviceDialog.retry(run, left);
  }

  // ---- words ----
  const BADGE: Record<SkipWhy, string> = { old_daemon: 'Older daemon', missing: 'No such unit', blocked: 'Protected', guarded: 'Guarded', refused: 'Not allowed', already: 'Already so', moved_on: 'Moved on', busy: 'Busy', unreachable: 'Unreachable', error: 'Cannot read' };
  const skipTone = (p: ServerPlan) => (p.state === 'error' ? 'tone-warn' : 'tone-muted');
  const nowLine = (p: ServerPlan) => (p.before ? `Now ${stateWords(p.before)}, ${bootWords(p.before)}.` : '');
  const confirmList = $derived(readyRows.map((r) => ({ id: r.id, name: r.name, careful: r.plan.careful, caution: r.plan.caution })));
  const cautions = $derived([...new Set(readyRows.filter((r) => r.plan.caution).map((r) => r.plan.caution))]);
  const skippedCount = $derived(tally.filter((t) => t !== 'run').length);
  const title = $derived(undoMode ? 'Undo a service change' : 'Change a service on several servers');
  const paceText = $derived(`${limits.canary ? `${limits.canary} server${limits.canary === 1 ? '' : 's'} first; the others follow only if ${limits.canary === 1 ? 'it works' : 'they work'}. ` : ''}Up to ${limits.maxParallel} at a time${limits.stopAfter ? `, and the run stops after ${limits.stopAfter} failure${limits.stopAfter === 1 ? '' : 's'}` : ''}.`);
</script>

<dialog class="dialog dialog-lg svb-dialog" bind:this={dialog} aria-labelledby="svb-title-{uid}" onclose={onclose}>
  <h3 class="dialog-title" id="svb-title-{uid}">{title}</h3>

  {#if !started}
    {#if undoMode}
      <p class="svb-lead muted">Puts back what each server had before this run. A server that was changed again since is left alone and listed as moved on.</p>
    {:else}
      <p class="svb-lead muted">Does one thing to one unit on each server you tick, after reading the unit there first. A server whose unit is missing, protected or already as asked is skipped with the reason. Units that are how you reach a server (ssh, tailscaled) are never changed from here.</p>

      <section class="svb-block" aria-labelledby="svb-unit-h-{uid}">
        <h4 class="svb-h4" id="svb-unit-h-{uid}">Which unit</h4>
        <label class="field svb-field">
          Unit name
          <input
            class="svb-unit"
            type="text"
            list="svb-units-{uid}"
            bind:value={unitText}
            onchange={commitUnit}
            onkeydown={(e) => e.key === 'Enter' && commitUnit()}
            autocomplete="off"
            spellcheck="false"
            placeholder="cups.service"
            aria-invalid={unitProblem ? 'true' : undefined}
            aria-describedby={unitProblem ? `svb-unit-problem-${uid}` : undefined}
          />
        </label>
        <datalist id="svb-units-{uid}">
          {#each choices as c (c.unit)}<option value={c.unit}>{c.count} of {known} server{known === 1 ? '' : 's'}</option>{/each}
        </datalist>
        {#if unitProblem}<p class="banner tone-down svb-problem" id="svb-unit-problem-{uid}" role="alert">{unitProblem}</p>{/if}
      </section>

      <section class="svb-block">
        <fieldset class="svb-fieldset">
          <legend>What to do</legend>
          <div class="svb-actions" role="radiogroup" aria-label="What to do">
            {#each BULK_ROUTINE as a (a)}
              <label class="field-check"><input type="radio" name="svb-action-{uid}" value={a} checked={action === a} onchange={() => pickAction(a)} /> {label(a)}</label>
            {/each}
            {#if secondTick}
              {#each BULK_SECOND_TICK as a (a)}
                <label class="field-check svb-second"><input type="radio" name="svb-action-{uid}" value={a} checked={action === a} onchange={() => pickAction(a)} /> {label(a)}</label>
              {/each}
            {/if}
          </div>
          <p class="svb-effect muted" aria-live="polite">{effectWords(action)}</p>
          <label class="field-check svb-tick"><input type="checkbox" checked={secondTick} onchange={(e) => toggleSecond(e.currentTarget.checked)} /> Also allow stop, enable at boot and disable at boot <span class="muted small">(these ask you to type a phrase)</span></label>
        </fieldset>
      </section>

      <section class="svb-block" aria-labelledby="svb-to-{uid}">
        <div class="svb-to-head">
          <h4 class="svb-h4" id="svb-to-{uid}">Servers</h4>
          <span class="svb-to-tools">
            <button class="btn btn-secondary btn-sm" type="button" onclick={() => pickAll(true)}>Select all that can take part</button>
            <button class="btn btn-secondary btn-sm" type="button" onclick={() => pickAll(false)}>None</button>
          </span>
        </div>
        {#if !unit}<p class="svb-p muted">Choose the unit and the servers are read.</p>{/if}
        <ul class="svb-targets">
          {#each rows as r (r.host.id)}
            <li class="svb-target" class:svb-off={!r.elig.ok}>
              <div class="svb-target-head">
                <label class="svb-pick">
                  <input type="checkbox" checked={r.isPicked} onchange={(e) => (picked[r.host.id] = e.currentTarget.checked)} />
                  <b>{r.host.name}</b>
                </label>
                {#if r.outcome.kind === 'blocked'}<span class="badge badge-sq tone-muted">{r.isPicked ? 'Will be skipped' : 'Not available'}</span><span class="svb-why muted">{r.outcome.text}</span>
                {:else if r.outcome.kind === 'loading'}<span class="svb-why muted" role="status">Reading…</span>
                {:else if r.outcome.kind === 'plan'}
                  {#if r.outcome.plan.state === 'ready'}
                    <span class="badge badge-sq tone-info">Will {label(action).toLowerCase()}</span>
                    {#if r.outcome.plan.careful}<span class="badge badge-sq tone-warn">Careful unit</span>{/if}
                    <span class="svb-why muted">{nowLine(r.outcome.plan)}</span>
                  {:else}
                    <span class="badge badge-sq {skipTone(r.outcome.plan)}">{BADGE[r.outcome.plan.why!]}</span><span class="svb-why">{r.outcome.plan.text}</span>
                  {/if}
                {/if}
              </div>
              {#if r.outcome.kind === 'plan' && r.outcome.plan.state === 'ready' && r.outcome.plan.caution}<p class="svb-caution banner tone-warn">{r.outcome.plan.caution}</p>{/if}
            </li>
          {:else}
            <li class="muted svb-p">There are no other servers.</li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if undoMode}
      <ul class="svb-targets">
        {#each undoRows as r (r.step.host)}
          <li class="svb-target" class:svb-off={!r.includable}>
            <div class="svb-target-head">
              <label class="svb-pick">
                <input type="checkbox" checked={r.isPicked} disabled={!r.includable} onchange={(e) => (picked[r.step.host] = e.currentTarget.checked)} />
                <b>{r.step.name}</b>
              </label>
              {#if r.outcome.kind === 'loading'}<span class="svb-why muted" role="status">Reading…</span>
              {:else if r.outcome.kind === 'blocked'}<span class="badge badge-sq tone-muted">Not available</span><span class="svb-why muted">{r.outcome.text}</span>
              {:else if r.outcome.plan.state === 'ready'}<span class="badge badge-sq tone-info">Can be put back</span><span class="svb-why muted">{label(r.inv.action)} {r.step.svc?.unit}. {nowLine(r.outcome.plan)}</span>
              {:else}<span class="badge badge-sq {r.outcome.plan.why === 'moved_on' ? 'tone-down' : 'tone-muted'}">{BADGE[r.outcome.plan.why!]}</span><span class="svb-why">{r.outcome.plan.text}</span>{/if}
            </div>
          </li>
        {:else}
          <li class="svb-p muted">This run changed nothing that can be put back.</li>
        {/each}
      </ul>
    {/if}

    <details class="svb-details svb-pace">
      <summary>Pace and safety: {limits.maxParallel} at a time · {limits.stopAfter ? `stops after ${limits.stopAfter} failure${limits.stopAfter === 1 ? '' : 's'}` : 'never stops early'}{limits.canary ? ` · ${limits.canary} server${limits.canary === 1 ? '' : 's'} first` : ''}<span class="muted small"> · change</span></summary>
      <fieldset class="svb-limits">
        <label>Work on up to <input class="svb-num" type="number" min="1" max="8" bind:value={limits.maxParallel} aria-label="Servers at a time" /> servers at a time</label>
        <label>Stop starting new servers after <input class="svb-num" type="number" min="0" max="50" bind:value={limits.stopAfter} aria-label="Failures before stopping" /> failures <span class="muted small">(0 = never)</span></label>
        <label>Start with <input class="svb-num" type="number" min="0" max="3" bind:value={limits.canary} aria-label="Servers to try first" /> server(s) first, and carry on only if they succeed <span class="muted small">(0 = none)</span></label>
        <p class="muted small">The first server proves the unit and the action. A server that is busy or unreachable is skipped and does not count as a failure.</p>
      </fieldset>
    </details>

    <footer class="svb-foot">
      <p class="svb-totals" role="status" aria-live="polite">{totals}{#if blockedWhy}{' '}<span class="muted">{blockedWhy}</span>{/if}</p>
      <div class="btn-row end">
        <button class="btn btn-secondary" type="button" onclick={closeNow}>Cancel</button>
        <button class="btn btn-secondary" type="button" onclick={reread} disabled={!unit && !undoMode}>Read again</button>
        <button class="btn" type="button" disabled={!!blockedWhy} onclick={() => (confirming = true)} title={blockedWhy}>{undoMode ? 'Undo…' : `${label(action)}…`}</button>
      </div>
    </footer>
  {:else if !run}
    <p class="svb-p muted" role="status">This run was dismissed from the fleet page. It is kept under Past runs.</p>
    <div class="btn-row end"><button class="btn" type="button" onclick={closeNow}>Close</button></div>
  {:else}
    <section aria-label="Progress">
      <h4 class="svb-h4" tabindex="-1" bind:this={heading}>{run.state === 'running' ? (undoMode ? 'Putting back…' : 'Working…') : run.state === 'done' ? 'Finished' : run.state === 'breaker' ? 'Stopped early' : 'Stopped'}</h4>
      <div class="gauge svb-meter" role="progressbar" aria-label="Servers finished" aria-valuemin="0" aria-valuemax={run.steps.length} aria-valuenow={finished}>
        <div class="gauge-fill" class:tone-down={run.state === 'breaker'} style:--pct={pct}></div>
      </div>
      <p class="svb-totals" role="status" aria-live="polite">{finished} of {run.steps.length} finished · {runSummary(run)}</p>
      {#if run.note}<p class="banner tone-warn" role="status">{run.note}</p>{/if}
      {#if bulk.historyProblem}<p class="banner tone-warn" role="alert">{bulk.historyProblem}</p>{/if}
      <ul class="svb-steps">
        {#each run.steps as s (s.host)}
          <li class="svb-step svb-step-{s.state}"><span class="svb-mark" aria-hidden="true">{STEP_MARK[s.state]}</span><b>{s.name}</b><span class="svb-step-text"><span class="sr">{STEP_WORD[s.state]}. </span>{s.text}</span></li>
        {/each}
      </ul>
      <div class="btn-row end">
        {#if run.state === 'running'}
          <button class="btn btn-secondary" type="button" onclick={() => bulk.stop()}>Stop starting new servers</button>
        {:else}
          {#if unfinishedHosts(run).length}<button class="btn btn-secondary" type="button" onclick={again}>Retry the {unfinishedHosts(run).length} that did not finish</button>{/if}
          {#if canUndo}<button class="btn btn-secondary" type="button" onclick={() => serviceDialog.undo(run, [])}>{run.undoOf ? 'Undo this undo' : 'Undo this run'}…</button>{/if}
        {/if}
        <button class="btn" type="button" onclick={closeNow}>{run.state === 'running' ? 'Close (it keeps running)' : 'Close'}</button>
      </div>
    </section>
  {/if}
</dialog>

<ConfirmDialog
  open={confirming}
  title={undoMode ? `Put ${shownUnit} back on ${conf.runs} server${conf.runs === 1 ? '' : 's'}?` : `${label(shownAction)} ${shownUnit} on ${conf.runs} server${conf.runs === 1 ? '' : 's'}?`}
  confirmLabel={undoMode ? `Undo on ${conf.runs} server${conf.runs === 1 ? '' : 's'}` : `${label(shownAction)} on ${conf.runs} server${conf.runs === 1 ? '' : 's'}`}
  danger={needsSecondTick(shownAction) && !undoMode}
  typeToConfirm={conf.phrase}
  onconfirm={begin}
  oncancel={() => (confirming = false)}
>
  <p>{label(shownAction)} <code>{shownUnit}</code> on <b>{conf.runs} server{conf.runs === 1 ? '' : 's'}</b>{skippedCount ? `; ${skippedCount} more ${skippedCount === 1 ? 'is' : 'are'} skipped` : ''}.</p>
  <p>{effectWords(shownAction)}</p>
  <p class="muted small">{paceText}</p>
  {#each cautions as c (c)}<p class="banner tone-warn">{c}</p>{/each}
  {#if conf.why.length}<p>You are asked to type a phrase because {conf.why.join('; and because ')}.</p>{/if}
  {#if !undoMode && readyRows.some((r) => r.plan.restorable)}<p class="muted small">You can undo this run afterwards from its entry in the history, for every server still in the state the run left it in.</p>{/if}
  <ul>
    {#each confirmList as w (w.id)}
      <li><b>{w.name}</b>{#if w.careful} <span class="muted">careful unit</span>{/if}</li>
    {/each}
  </ul>
</ConfirmDialog>

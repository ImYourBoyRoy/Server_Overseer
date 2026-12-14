<script lang="ts">
  import { onMount } from 'svelte';
  import { isCallFailure, openLink, unitCat } from './api.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import { splitPackageLine, unitFacts, unitLines, unitOrigin } from './derive.ts';
  import { explain } from './explain.ts';
  import { JOURNAL_FIRST, JOURNAL_MORE, JOURNAL_NOTE, actionRefusal, buildOverrideRemoveOp, buildOverrideSetOp, confirmation, formatBytes, hostCanManage, hostSupports, isAction, journalIsProblem, journalLineText, label, noteSentence, offerable, oldDaemonSentence, reasonSentence, reasonWords, rowFromProbe, serviceJournal, settingsWords, sinceWords } from './services.ts';
  import type { Host, JournalLine, Protection, ServiceAction, SettingSpec, UnitInfo, UnitSetting } from './types.ts';

  let {
    host,
    view,
    unit,
    protection,
    paused = '',
    now,
    onaction,
    onbulk,
    onclose,
  }: {
    host: Host;
    view: HostDaemon;
    unit: string;
    /** The daemonless protection table for hosts whose daemon cannot describe protection itself. */
    protection: Record<string, Protection>;
    /** Why changes are held right now (a job is running, the queue is held), or empty. */
    paused?: string;
    now: number;
    /** `warn` is the host's caution for this unit, shown in the confirmation; empty when there is none. */
    onaction: (unit: string, action: ServiceAction, warn: string) => void;
    /** Open the fleet dialog for this unit ("Do this on other servers…"). Absent where there are no other servers to ask. */
    onbulk?: (unit: string) => void;
    onclose: () => void;
  } = $props();

  type Tab = 'about' | 'file' | 'journal' | 'edit';

  function firstUnit() {
    return unit;
  }

  let dialog = $state<HTMLDialogElement>();
  // The drawer is created for one unit; chips inside it can move to a connected unit.
  let name = $state(firstUnit());
  let tab = $state<Tab>('about');
  let info = $state<UnitInfo | null>(null);
  let plain = $state('');
  let plainPackage = $state('');
  let loading = $state(true);
  let error = $state('');
  let notice = $state('');
  let draft = $state<UnitSetting[]>([]);
  let confirming = $state<'save' | 'remove' | null>(null);
  let saving = $state(false);

  const managed = $derived(view.availability === 'ready');
  const features = $derived(view.status?.features);
  const caps = $derived(hostCanManage(features));
  const legacy = $derived(protection[name]);
  const fileText = $derived(info?.text ?? plain);
  const facts = $derived(unitFacts(fileText));
  const lines = $derived(unitLines(fileText));
  const origin = $derived(unitOrigin(name, info?.fragment_path ?? lines.find((l) => l.kind === 'path')?.text.replace(/^#\s*/, '').trim() ?? '', info ? info.package : plainPackage));
  const nowSecs = $derived(Math.floor(now / 1000));

  const note = $derived(info?.protection ?? null);
  const noteText = $derived(note ? noteSentence(name, note) : legacy?.text ?? '');
  const noteLevel = $derived(note?.level ?? legacy?.level ?? null);

  /** What the host says about each action, or (an older daemon) what the five old actions would be. */
  interface ActionLine {
    action: ServiceAction;
    allowed: boolean;
    why: string;
    /** The sentence is a protection refusal: it is said once, not once per action, and there is no button. */
    refused: boolean;
    /** What the confirmation says beyond the effect: the host's care for an action it allows (a guarded restart, a required unit). */
    care: string;
  }
  const actionLines = $derived.by((): ActionLine[] => {
    if (!info || !managed) return [];
    if (info.actions && info.actions.length > 0) {
      const out: ActionLine[] = [];
      for (const a of info.actions) {
        if (!isAction(a.action) || !offerable(a.action)) continue;
        // An action that does not apply and has no sentence to say why (Start on a running unit) is left out, not shown greyed.
        if (!a.allowed && !a.reason) continue;
        if (!hostSupports(features, a.action)) out.push({ action: a.action, allowed: false, why: oldDaemonSentence(a.action), refused: false, care: '' });
        else out.push({ action: a.action, allowed: a.allowed, why: a.allowed ? '' : actionRefusal(name, a), refused: !a.allowed && !!a.reason && reasonWords(a.reason).protection, care: a.allowed && a.reason ? reasonSentence(a.reason, { unit: name, ...(a.via ? { via: a.via } : {}) }) : '' });
      }
      return out;
    }
    const allowed = rowFromProbe({ unit: name, active: info.active, sub: info.sub, enabled: info.enabled || null, description: '' }, { control: true, protection: legacy }).allowed;
    return allowed.map((action) => ({ action, allowed: true, why: '', refused: false, care: '' }));
  });
  /** Each protection refusal once, minus the one the banner above already says. */
  const refusals = $derived([...new Set(actionLines.filter((a) => a.refused).map((a) => a.why))].filter((w) => !noteText || !w.endsWith(noteText)));
  const buttons = $derived(actionLines.filter((a) => !a.refused));
  const canRestart = $derived(actionLines.some((a) => a.action === 'restart' && a.allowed));

  function adopt(next: UnitInfo) {
    info = next;
    draft = next.override_settings.map((s) => ({ ...s }));
  }

  async function load(target: string) {
    name = target;
    loading = true;
    error = '';
    notice = '';
    confirming = null;
    info = null;
    plain = '';
    plainPackage = '';
    resetJournal();
    try {
      if (managed) {
        const r = await view.unitCall({ op: 'read_unit', unit: target });
        if (r.info) adopt(r.info);
        else error = r.error;
      } else {
        const split = splitPackageLine(await unitCat(host.id, target));
        plain = split.text;
        plainPackage = split.package;
      }
    } catch (e) {
      error = String(e);
    } finally {
      loading = false;
    }
    if (tab === 'journal') void loadJournal();
  }

  onMount(() => {
    dialog?.showModal();
    void load(unit);
  });

  function close() {
    dialog?.close();
  }

  async function copyFile() {
    try {
      await navigator.clipboard.writeText(fileText);
      notice = 'Copied the unit file text.';
    } catch {
      notice = 'Could not copy.';
    }
  }

  async function openDoc(d: string) {
    if (/^https?:\/\//.test(d)) {
      try {
        await openLink(d);
      } catch (e) {
        error = String(e);
      }
    }
  }

  // ---- the journal ----
  let jLines = $state<JournalLine[]>([]);
  let jTruncated = $state(false);
  let jCount = $state(JOURNAL_FIRST);
  let jProblems = $state(false);
  let jState = $state<'idle' | 'loading' | 'ok' | 'error'>('idle');
  let jError = $state('');
  let jSeq = 0;

  function resetJournal() {
    jSeq += 1;
    jLines = [];
    jTruncated = false;
    jCount = JOURNAL_FIRST;
    jProblems = false;
    jState = 'idle';
    jError = '';
  }

  async function loadJournal() {
    const seq = ++jSeq;
    jState = 'loading';
    jError = '';
    try {
      const r = await serviceJournal(host.id, name, jCount, jProblems);
      if (seq !== jSeq) return;
      jLines = r.lines;
      jTruncated = r.truncated;
      jState = 'ok';
    } catch (e) {
      if (seq !== jSeq) return;
      jError = isCallFailure(e) ? explain(e) : String(e);
      jState = 'error';
    }
  }

  function pick(next: Tab) {
    tab = next;
    if (next === 'journal' && jState === 'idle') void loadJournal();
  }

  function moreJournal() {
    jCount = JOURNAL_MORE;
    void loadJournal();
  }

  function toggleProblems() {
    jProblems = !jProblems;
    void loadJournal();
  }

  function ask(action: ServiceAction) {
    const care = actionLines.find((a) => a.action === action)?.care ?? '';
    onaction(name, action, care || (noteLevel === 'warn' ? noteText : ''));
  }

  // ---- the override editor (unchanged by the service manager's first phases) ----
  const specOf = (s: UnitSetting): SettingSpec | undefined => info?.allowed.find((a) => a.section === s.section && a.key === s.key);
  const keyOf = (s: { section: string; key: string }) => `${s.section}.${s.key}`;
  const sections = $derived(info ? [...new Set(info.allowed.map((a) => a.section))] : []);
  const dirty = $derived(JSON.stringify(draft) !== JSON.stringify(info?.override_settings ?? []));
  const busy = $derived(!!paused || view.working);

  function pickKey(i: number, composite: string) {
    const [section, key] = composite.split('.') as [UnitSetting['section'], string];
    draft[i] = { section, key, value: '' };
  }

  function addRow() {
    if (!info) return;
    const free = info.allowed.find((a) => a.list || !draft.some((d) => d.section === a.section && d.key === a.key)) ?? info.allowed[0];
    if (free && draft.length < 24) draft.push({ section: free.section, key: free.key, value: '' });
  }

  function dropRow(i: number) {
    draft.splice(i, 1);
  }

  async function save() {
    saving = true;
    error = '';
    notice = '';
    const r = await view.unitCall(draft.length === 0 ? buildOverrideRemoveOp(name) : buildOverrideSetOp(name, draft));
    saving = false;
    confirming = null;
    if (r.info) {
      adopt(r.info);
      notice = draft.length === 0 ? 'The override is removed. The packaged settings apply again.' : `Saved and loaded by systemd. It takes effect the next time ${name} starts.`;
    } else {
      error = r.error;
    }
  }

  async function removeOverride() {
    saving = true;
    error = '';
    const r = await view.unitCall(buildOverrideRemoveOp(name));
    saving = false;
    confirming = null;
    if (r.info) {
      adopt(r.info);
      notice = 'The override is removed. The packaged settings apply again.';
    } else {
      error = r.error;
    }
  }

  const STATE_TONE = (a: string) => (a === 'active' ? 'ok' : a === 'failed' ? 'down' : 'muted');
  const tabs = $derived<{ id: Tab; text: string }[]>([
    { id: 'about', text: 'About' },
    { id: 'file', text: 'Unit file' },
    ...(managed && caps.journal ? [{ id: 'journal' as const, text: 'Journal' }] : []),
    ...(managed ? [{ id: 'edit' as const, text: 'Settings' }] : []),
  ]);
</script>

<dialog class="dialog dialog-lg unit-dialog svc-drawer" bind:this={dialog} onclose={onclose} aria-labelledby="svc-drawer-title">
  <header class="unit-header">
    <div>
      <h3 class="unit-h3" id="svc-drawer-title"><code>{name}</code></h3>
      {#if info?.description}<p class="unit-p muted unit-desc">{info.description}</p>{/if}
    </div>
    <button class="unit-x" onclick={close} aria-label="Close">✕</button>
  </header>

  <div class="unit-seg" role="tablist" aria-label="About {name}">
    {#each tabs as t (t.id)}
      <button role="tab" id="svc-tab-{t.id}" aria-selected={tab === t.id} aria-controls="svc-panel" onclick={() => pick(t.id)}>
        {t.text}{#if t.id === 'edit' && info?.override_settings.length}<span class="dot tone-warn unit-dot" title="Has an Overseer override"></span>{/if}
      </button>
    {/each}
  </div>

  <div id="svc-panel" role="tabpanel" aria-labelledby="svc-tab-{tab}">
    {#if loading}
      <p class="unit-p muted">Reading {name}…</p>
    {:else if error && !info && !plain}
      <p class="unit-p banner tone-down" role="alert">{error}</p>
    {:else}
      {#if tab === 'about'}
        <section>
          {#if info}
            <p class="unit-p unit-badges">
              <span class="badge tone-{STATE_TONE(info.active)}">{info.active}{info.sub && info.sub !== info.active ? ` (${info.sub})` : ''}{info.result && info.active === 'failed' ? `: ${info.result}` : ''}</span>
              <span class="badge tone-muted">{info.enabled || 'no boot setting'} at boot</span>
              {#if info.since_unix}<span class="muted small">since {sinceWords(info.since_unix, nowSecs)} ago</span>{:else if info.since}<span class="muted small">since {info.since}</span>{/if}
              {#if info.needs_restart}<span class="badge tone-warn">Needs restart</span>{/if}
              {#if info.need_daemon_reload}<span class="badge tone-warn">Unit file changed on disk</span>{/if}
            </p>
            {#if info.main_pid || info.memory_bytes != null || info.cpu_secs != null || info.n_restarts}
              <p class="unit-p muted small svc-facts">
                {#if info.main_pid}<span>Process {info.main_pid}</span>{/if}
                {#if info.memory_bytes != null}<span>{formatBytes(info.memory_bytes)} of memory</span>{/if}
                {#if info.cpu_secs != null}<span>{info.cpu_secs} s of processor time</span>{/if}
                {#if info.n_restarts}<span>restarted {info.n_restarts} times by systemd</span>{/if}
              </p>
            {/if}
          {/if}
          <p class="unit-p unit-origin"><b>Where it comes from.</b> {origin}</p>
          {#if noteText}
            <p class="unit-p banner {noteLevel === 'blocked' ? 'tone-blocked' : 'tone-warn'}"><b>{noteLevel === 'warn' ? 'Be careful.' : noteLevel === 'guarded' ? 'Guarded.' : 'Protected.'}</b> {noteText}</p>
          {/if}
          {#each info?.policy_notes ?? [] as pn (pn.reason + (pn.via ?? ''))}
            <p class="unit-p banner tone-info">{noteSentence(name, pn)}</p>
          {/each}

          {#if info && managed}
            <h4 class="eyebrow unit-h4">Control</h4>
            {#if buttons.length === 0}
              <p class="unit-p muted small">Nothing can be done to this unit from here.</p>
            {:else}
              <ul class="unit-ul svc-actions">
                {#each buttons as a (a.action)}
                  <li class="svc-action">
                    <button class="btn btn-quiet btn-sm fw-regular" disabled={!a.allowed || busy} onclick={() => ask(a.action)}>{label(a.action)}…</button>
                    {#if a.why}<span class="svc-why muted small">{a.why}</span>{/if}
                  </li>
                {/each}
              </ul>
            {/if}
            {#each refusals as w (w)}<p class="unit-p muted small">{w}</p>{/each}
            {#if onbulk && caps.version >= 2 && note?.level !== 'blocked' && note?.level !== 'guarded'}
              <p class="unit-p"><button class="btn btn-quiet btn-sm fw-regular" onclick={() => onbulk(name)} aria-describedby="svc-bulk-hint">Do this on other servers…</button> <span class="muted small" id="svc-bulk-hint">Restart, start or reload {name} on several servers, one at a time.</span></p>
            {/if}
            {#if paused}<p class="unit-p muted small">{paused}</p>{/if}
          {/if}

          {#if facts.schedule.length}
            <h4 class="eyebrow unit-h4">When it fires</h4>
            <ul class="unit-ul unit-mono">{#each facts.schedule as l (l)}<li>{l}</li>{/each}</ul>
          {/if}
          {#if facts.runs.length}
            <h4 class="eyebrow unit-h4">What it runs</h4>
            <ul class="unit-ul unit-mono">{#each facts.runs as l (l)}<li>{l}</li>{/each}</ul>
          {/if}
          {#if info && (info.triggers.length || info.triggered_by.length)}
            <h4 class="eyebrow unit-h4">Connected units</h4>
            <p class="unit-p unit-chips">
              {#each info.triggered_by as t (t)}<button class="chip-btn" onclick={() => load(t)} title="Started by {t}">← {t}</button>{/each}
              {#each info.triggers as t (t)}<button class="chip-btn" onclick={() => load(t)} title="Starts {t}">→ {t}</button>{/each}
            </p>
          {/if}
          {#each [['Also known as', info?.aliases ?? []], ['Needs', info?.requires ?? []], ['Needed by', info?.required_by ?? []], ['Wanted by', info?.wanted_by ?? []]] as [heading, list] (heading)}
            {#if list.length}
              <h4 class="eyebrow unit-h4">{heading}</h4>
              <p class="unit-p unit-chips">{#each list as t (t)}<button class="chip-btn" onclick={() => load(t)}>{t}</button>{/each}</p>
            {/if}
          {/each}
          {#if info?.documentation.length}
            <h4 class="eyebrow unit-h4">Documentation</h4>
            <ul class="unit-ul">{#each info.documentation as d (d)}<li>{#if /^https?:/.test(d)}<button class="btn-link unit-link" onclick={() => openDoc(d)}>{d}</button>{:else}<code>{d}</code>{/if}</li>{/each}</ul>
          {/if}
          {#if !info}<p class="unit-p muted">Read over SSH, read-only. The daemon adds state, connected units and settings.</p>{/if}

        </section>
      {:else if tab === 'file'}
        <section>
          {#if info}
            <p class="unit-p small muted">
              {#if info.fragment_path}Packaged file <code>{info.fragment_path}</code>{:else}Generated unit (no file){/if}
              {#if info.dropins.length} · changed by {#each info.dropins as d, i (d)}{i ? ', ' : ''}<code>{d}</code>{/each}{/if}
            </p>
          {/if}
          <div class="unit-filebar"><button class="btn btn-quiet btn-sm fw-regular" onclick={copyFile} disabled={!fileText}>Copy</button></div>
          <pre class="unit-file" tabindex="-1" aria-label="Unit file of {name}">{#each lines as l, i (i)}<span class="unit-l unit-{l.kind}">{l.text}{'\n'}</span>{:else}<span class="muted">Nothing was returned.</span>{/each}</pre>
          {#if info?.text_clipped}<p class="unit-p muted small">The file is longer than this view; the end is cut.</p>{/if}
        </section>
      {:else if tab === 'journal'}
        <section>
          <p class="unit-p muted small">{JOURNAL_NOTE}</p>
          <div class="svc-jbar">
            <button class="chip-btn" aria-pressed={jProblems} onclick={toggleProblems} disabled={jState === 'loading'}>Only problems</button>
            {#if jCount < JOURNAL_MORE}<button class="btn btn-quiet btn-sm fw-regular" onclick={moreJournal} disabled={jState === 'loading'}>More</button>{/if}
            <button class="btn btn-quiet btn-sm fw-regular" onclick={loadJournal} disabled={jState === 'loading'}>Refresh</button>
          </div>
          {#if jState === 'loading' && jLines.length === 0}
            <p class="unit-p muted">Reading the journal…</p>
          {:else if jState === 'error'}
            <p class="unit-p banner tone-down" role="alert">{jError}</p>
          {:else}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <pre class="svc-journal" tabindex="0" aria-label="Journal of {name}, times in UTC">{#each jLines as l, i (i)}<span class:svc-jprob={journalIsProblem(l)}>{journalLineText(l)}{'\n'}</span>{:else}<span class="muted">{jProblems ? 'No problems in the latest lines.' : 'The journal has no lines for this unit.'}</span>{/each}</pre>
            <p class="unit-p muted small">Times are UTC. Secrets the host recognises are hidden.{#if jTruncated} Older lines exist; some lines were cut to fit.{/if}</p>
          {/if}
        </section>
      {:else if info}
        <section>
          {#if !info.editable}
            <p class="unit-p banner tone-down">{info.edit_note}</p>
          {:else}
            <p class="unit-p muted">{origin} Server Overseer has {info.override_settings.length ? 'changed it with the settings below' : 'not changed it'}.</p>
            <p class="unit-p muted">Settings you add are saved in one small file, <code>{info.override_path}</code>, and systemd is reloaded. The packaged file is never touched, and removing the override puts it back as it was.</p>

            {#if draft.length === 0}<p class="unit-p muted">No settings yet. Add one to start.</p>{/if}
            <ul class="unit-ul unit-rows">
              {#each draft as row, i (i)}
                {@const spec = specOf(row)}
                <li>
                  <div class="unit-row">
                    <select class="unit-select" aria-label="Setting" value={keyOf(row)} onchange={(e) => pickKey(i, e.currentTarget.value)}>
                      {#each sections as sec (sec)}
                        <optgroup label={sec}>
                          {#each info.allowed.filter((a) => a.section === sec) as a (keyOf(a))}<option value={keyOf(a)}>{a.key}</option>{/each}
                        </optgroup>
                      {/each}
                    </select>
                    <input class="unit-input" aria-label="Value of {row.key}" placeholder={spec?.list ? 'empty clears the schedule' : 'empty = packaged default'} bind:value={row.value} autocomplete="off" spellcheck="false" />
                    <button class="btn btn-quiet btn-sm fw-regular" onclick={() => dropRow(i)} aria-label="Remove this setting">✕</button>
                  </div>
                  {#if spec}<p class="unit-p muted small unit-help">{spec.help}</p>{/if}
                </li>
              {/each}
            </ul>
            <p class="unit-p unit-actions">
              <button class="btn btn-quiet btn-sm fw-regular" onclick={addRow} disabled={draft.length >= 24}>Add a setting</button>
            </p>

            {#if confirming === 'save'}
              <div class="unit-confirm" role="group" aria-label="Confirm">
                <p class="unit-p">{draft.length === 0 ? confirmation('override_remove', { unit: name }) : confirmation('override_set', { unit: name, settings: settingsWords(draft.map((d) => ({ ...d, value: d.value.trim() }))) })}</p>
                <p class="unit-p unit-actions"><button class="btn" onclick={save} disabled={saving}>{saving ? 'Saving…' : 'Save'}</button><button class="btn btn-secondary" onclick={() => (confirming = null)} disabled={saving}>Back</button></p>
              </div>
            {:else if confirming === 'remove'}
              <div class="unit-confirm" role="group" aria-label="Confirm">
                <p class="unit-p">{confirmation('override_remove', { unit: name })}</p>
                <p class="unit-p unit-actions"><button class="btn btn-danger" onclick={removeOverride} disabled={saving}>{saving ? 'Removing…' : 'Remove override'}</button><button class="btn btn-secondary" onclick={() => (confirming = null)} disabled={saving}>Back</button></p>
              </div>
            {:else}
              <p class="unit-p unit-actions">
                <button class="btn" onclick={() => (confirming = 'save')} disabled={!dirty || busy}>Review and save…</button>
                {#if info.override_settings.length}<button class="btn btn-secondary" onclick={() => (confirming = 'remove')} disabled={busy}>Remove override…</button>{/if}
                {#if notice && !dirty && canRestart}<button class="btn btn-secondary" onclick={() => ask('restart')} disabled={busy}>{label('restart')} {name} now…</button>{/if}
              </p>
              {#if paused}<p class="unit-p muted small">{paused}</p>{/if}
            {/if}
          {/if}
        </section>
      {/if}
      {#if error}<p class="unit-p banner tone-down" role="alert">{error}</p>{/if}
      {#if notice}<p class="unit-p banner tone-ok" role="status">{notice}</p>{/if}
    {/if}
  </div>
</dialog>

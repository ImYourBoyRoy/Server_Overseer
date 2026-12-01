<script lang="ts">
  import { onMount } from 'svelte';
  import { openLink, unitCat } from './api.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import { splitPackageLine, unitFacts, unitLines, unitOrigin } from './derive.ts';
  import type { Host, Protection, ServiceAction, SettingSpec, UnitInfo, UnitSetting } from './types.ts';

  let {
    host,
    view,
    unit,
    protection,
    onaction,
    onclose,
  }: {
    host: Host;
    view: HostDaemon;
    unit: string;
    protection: Record<string, Protection>;
    onaction: (unit: string, action: ServiceAction) => void;
    onclose: () => void;
  } = $props();

  type Tab = 'about' | 'file' | 'edit';

  function firstUnit() {
    return unit;
  }

  let dialog = $state<HTMLDialogElement>();
  // The dialog is created for one unit; chips inside it can move to a connected unit.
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
  const prot = $derived(protection[name]);
  const fileText = $derived(info?.text ?? plain);
  const facts = $derived(unitFacts(fileText));
  const lines = $derived(unitLines(fileText));
  const origin = $derived(unitOrigin(name, info?.fragment_path ?? lines.find((l) => l.kind === 'path')?.text.replace(/^#\s*/, '').trim() ?? '', info ? info.package : plainPackage));
  const jobRunning = $derived(!!view.status?.running);
  const timerOrService = $derived(name.endsWith('.timer') ? 'timer' : 'service');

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

  function act(action: ServiceAction) {
    onaction(name, action);
    close();
  }

  // ---- the override editor ----
  const specOf = (s: UnitSetting): SettingSpec | undefined => info?.allowed.find((a) => a.section === s.section && a.key === s.key);
  const keyOf = (s: { section: string; key: string }) => `${s.section}.${s.key}`;
  const sections = $derived(info ? [...new Set(info.allowed.map((a) => a.section))] : []);
  const dirty = $derived(JSON.stringify(draft) !== JSON.stringify(info?.override_settings ?? []));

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
    const r = draft.length === 0 ? await view.unitCall({ op: 'remove_override', unit: name }) : await view.unitCall({ op: 'set_override', unit: name, settings: draft.map((d) => ({ ...d, value: d.value.trim() })) });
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
    const r = await view.unitCall({ op: 'remove_override', unit: name });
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
</script>

<dialog bind:this={dialog} onclose={onclose} aria-labelledby="unit-title">
  <header>
    <div>
      <h3 id="unit-title"><code>{name}</code></h3>
      {#if info?.description}<p class="desc">{info.description}</p>{/if}
    </div>
    <button class="x" onclick={close} aria-label="Close">✕</button>
  </header>

  <div class="seg" role="group" aria-label="View">
    <button aria-pressed={tab === 'about'} onclick={() => (tab = 'about')}>What it is</button>
    <button aria-pressed={tab === 'file'} onclick={() => (tab = 'file')}>Unit file</button>
    {#if managed}<button aria-pressed={tab === 'edit'} onclick={() => (tab = 'edit')}>Settings{#if info?.override_settings.length}<span class="dot" title="Has an Overseer override"></span>{/if}</button>{/if}
  </div>

  {#if loading}
    <p class="muted">Reading {name}…</p>
  {:else if error && !info && !plain}
    <p class="err" role="alert">{error}</p>
  {:else}
    {#if tab === 'about'}
      <section>
        {#if info}
          <p class="badges">
            <span class="badge {STATE_TONE(info.active)}">{info.active}{info.sub && info.sub !== info.active ? ` (${info.sub})` : ''}</span>
            <span class="badge muted">{info.enabled || 'no boot setting'} at boot</span>
            {#if info.since}<span class="muted small">since {info.since}</span>{/if}
          </p>
        {/if}
        <p class="origin"><b>Where it comes from.</b> {origin}</p>
        {#if prot}<p class="warnbox {prot.level}"><b>{prot.level === 'blocked' ? 'Protected.' : 'Be careful.'}</b> {prot.text}</p>{/if}

        {#if facts.schedule.length}
          <h4>When it fires</h4>
          <ul class="mono">{#each facts.schedule as l (l)}<li>{l}</li>{/each}</ul>
        {/if}
        {#if facts.runs.length}
          <h4>What it runs</h4>
          <ul class="mono">{#each facts.runs as l (l)}<li>{l}</li>{/each}</ul>
        {/if}
        {#if info && (info.triggers.length || info.triggered_by.length)}
          <h4>Connected units</h4>
          <p class="chips">
            {#each info.triggered_by as t (t)}<button class="chip" onclick={() => load(t)} title="Started by {t}">← {t}</button>{/each}
            {#each info.triggers as t (t)}<button class="chip" onclick={() => load(t)} title="Starts {t}">→ {t}</button>{/each}
          </p>
        {/if}
        {#if info?.documentation.length}
          <h4>Documentation</h4>
          <ul>{#each info.documentation as d (d)}<li>{#if /^https?:/.test(d)}<button class="link" onclick={() => openDoc(d)}>{d}</button>{:else}<code>{d}</code>{/if}</li>{/each}</ul>
        {/if}
        {#if !info}<p class="muted">Read over SSH, read-only. The daemon adds state, connected units and settings.</p>{/if}

        {#if info && managed && prot?.level !== 'blocked'}
          <h4>Control</h4>
          <p class="actions">
            {#if info.active === 'active'}
              <button class="mini" disabled={view.working || jobRunning} onclick={() => act('stop')}>Stop…</button>
              <button class="mini" disabled={view.working || jobRunning} onclick={() => act('restart')}>Restart…</button>
            {:else}
              <button class="mini" disabled={view.working || jobRunning} onclick={() => act('start')}>Start…</button>
            {/if}
            {#if info.enabled === 'enabled'}<button class="mini" disabled={view.working || jobRunning} onclick={() => act('disable')}>Disable at boot…</button>
            {:else if info.enabled === 'disabled'}<button class="mini" disabled={view.working || jobRunning} onclick={() => act('enable')}>Enable at boot…</button>{/if}
          </p>
          {#if jobRunning}<p class="muted small">Controls are paused while a job is running.</p>{/if}
        {/if}
      </section>
    {:else if tab === 'file'}
      <section>
        {#if info}
          <p class="small muted">
            {#if info.fragment_path}Packaged file <code>{info.fragment_path}</code>{:else}Generated unit (no file){/if}
            {#if info.dropins.length} · changed by {#each info.dropins as d, i (d)}{i ? ', ' : ''}<code>{d}</code>{/each}{/if}
          </p>
        {/if}
        <div class="filebar"><button class="mini" onclick={copyFile} disabled={!fileText}>Copy</button></div>
        <pre class="file" tabindex="-1" aria-label="Unit file of {name}">{#each lines as l, i (i)}<span class="l {l.kind}">{l.text}{'\n'}</span>{:else}<span class="muted">Nothing was returned.</span>{/each}</pre>
        {#if info?.text_clipped}<p class="muted small">The file is longer than this view; the end is cut.</p>{/if}
      </section>
    {:else if info}
      <section>
        {#if !info.editable}
          <p class="warnbox blocked">{info.edit_note}</p>
        {:else}
          <p class="intro">{origin} Server Overseer has {info.override_settings.length ? 'changed it with the settings below' : 'not changed it'}.</p>
          <p class="intro">Settings you add are saved in one small file, <code>{info.override_path}</code>, and systemd is reloaded. The packaged file is never touched, and removing the override puts it back as it was.</p>

          {#if draft.length === 0}<p class="muted">No settings yet. Add one to start.</p>{/if}
          <ul class="rows">
            {#each draft as row, i (i)}
              {@const spec = specOf(row)}
              <li>
                <div class="row">
                  <select aria-label="Setting" value={keyOf(row)} onchange={(e) => pickKey(i, e.currentTarget.value)}>
                    {#each sections as sec (sec)}
                      <optgroup label={sec}>
                        {#each info.allowed.filter((a) => a.section === sec) as a (keyOf(a))}<option value={keyOf(a)}>{a.key}</option>{/each}
                      </optgroup>
                    {/each}
                  </select>
                  <input aria-label="Value of {row.key}" placeholder={spec?.list ? 'empty clears the schedule' : 'empty = packaged default'} bind:value={row.value} autocomplete="off" spellcheck="false" />
                  <button class="mini" onclick={() => dropRow(i)} aria-label="Remove this setting">✕</button>
                </div>
                {#if spec}<p class="help">{spec.help}</p>{/if}
              </li>
            {/each}
          </ul>
          <p class="actions">
            <button class="mini" onclick={addRow} disabled={draft.length >= 24}>Add a setting</button>
          </p>

          {#if confirming === 'save'}
            <div class="confirm" role="group" aria-label="Confirm">
              <p>{draft.length === 0 ? 'This removes the override.' : `This writes ${info.override_path} with ${draft.length} setting${draft.length === 1 ? '' : 's'} and reloads systemd.`} It does <b>not</b> restart {name}; the change applies the next time it starts.</p>
              <ul class="mono">{#each draft as d, i (i)}<li>{d.section}: {d.key}={d.value || '(cleared)'}</li>{/each}</ul>
              <p class="actions"><button onclick={save} disabled={saving}>{saving ? 'Saving…' : 'Save'}</button><button class="secondary" onclick={() => (confirming = null)} disabled={saving}>Back</button></p>
            </div>
          {:else if confirming === 'remove'}
            <div class="confirm" role="group" aria-label="Confirm">
              <p>Delete <code>{info.override_path}</code> and reload systemd. The packaged settings apply again the next time {name} starts.</p>
              <p class="actions"><button class="danger" onclick={removeOverride} disabled={saving}>{saving ? 'Removing…' : 'Remove override'}</button><button class="secondary" onclick={() => (confirming = null)} disabled={saving}>Back</button></p>
            </div>
          {:else}
            <p class="actions">
              <button onclick={() => (confirming = 'save')} disabled={!dirty || jobRunning || view.working}>Review and save…</button>
              {#if info.override_settings.length}<button class="secondary" onclick={() => (confirming = 'remove')} disabled={jobRunning || view.working}>Remove override…</button>{/if}
              {#if notice && !dirty}<button class="secondary" onclick={() => act('restart')} disabled={jobRunning || view.working}>Restart {name} now…</button>{/if}
            </p>
            {#if jobRunning}<p class="muted small">Changes are paused while a job is running.</p>{/if}
          {/if}
        {/if}
      </section>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    {#if notice}<p class="okmsg" role="status">{notice}</p>{/if}
  {/if}
</dialog>

<style>
  dialog {
    width: min(52rem, 94vw);
    max-height: 90vh;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    padding: 1.1rem 1.4rem 1.3rem;
    box-shadow: 0 12px 40px rgb(0 0 0 / 35%);
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 50%);
  }
  header {
    display: flex;
    justify-content: space-between;
    gap: 1rem;
    align-items: flex-start;
    margin-bottom: 0.8rem;
  }
  h3 {
    margin: 0;
    font-size: 1.1rem;
  }
  h4 {
    margin: 1.1rem 0 0.35rem;
    font-size: 0.78rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .origin {
    margin: 0.7rem 0 0.4rem;
  }
  .desc {
    margin: 0.2rem 0 0;
    color: var(--muted);
  }
  p {
    margin: 0.4rem 0;
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 0.82rem;
  }
  .x {
    border: 0;
    background: none;
    color: var(--muted);
    font-size: 1rem;
    cursor: pointer;
    padding: 0.2rem 0.4rem;
  }
  .seg {
    display: inline-flex;
    border: 1px solid var(--border);
    border-radius: 8px;
    overflow: hidden;
    margin-bottom: 0.8rem;
  }
  .seg button {
    border: 0;
    background: transparent;
    color: var(--text);
    padding: 0.35rem 0.9rem;
    font: inherit;
    font-size: 0.88rem;
    cursor: pointer;
  }
  .seg button[aria-pressed='true'] {
    background: var(--accent);
    color: var(--accent-text);
    font-weight: 600;
  }
  .dot {
    display: inline-block;
    width: 0.45rem;
    height: 0.45rem;
    border-radius: 50%;
    background: var(--restart);
    margin-left: 0.4rem;
  }
  .badges {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem 0.6rem;
    align-items: center;
  }
  .badge {
    padding: 0.1em 0.65em;
    border-radius: 999px;
    font-size: 0.82rem;
    font-weight: 650;
    background: var(--loading-bg);
    color: var(--loading);
  }
  .badge.ok {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .badge.down {
    background: var(--down-bg);
    color: var(--down);
  }
  .warnbox {
    padding: 0.55rem 0.8rem;
    border-radius: 8px;
    background: var(--restart-bg);
    color: var(--restart);
  }
  .warnbox.blocked {
    background: var(--down-bg);
    color: var(--down);
  }
  ul {
    margin: 0.2rem 0;
    padding-left: 1.2rem;
  }
  ul.mono,
  .mono {
    font-family: var(--mono);
    font-size: 0.84rem;
    overflow-wrap: anywhere;
  }
  .chips {
    display: flex;
    flex-wrap: wrap;
    gap: 0.4rem;
  }
  .chip {
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    border-radius: 999px;
    padding: 0.15rem 0.7rem;
    font: inherit;
    font-size: 0.84rem;
    cursor: pointer;
  }
  .chip:hover {
    border-color: var(--accent);
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    cursor: pointer;
    text-align: left;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem;
    align-items: center;
  }
  .filebar {
    display: flex;
    justify-content: flex-end;
    margin-bottom: 0.3rem;
  }
  .file {
    margin: 0;
    max-height: 26rem;
    overflow: auto;
    padding: 0.7rem 0.85rem;
    border-radius: var(--radius);
    border: 1px solid var(--border);
    background: var(--bg);
    font-family: var(--mono);
    font-size: 0.8rem;
    line-height: 1.5;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .l.path {
    color: var(--accent);
    font-weight: 600;
  }
  .l.section {
    color: var(--updates);
    font-weight: 600;
  }
  .l.comment {
    color: var(--muted);
  }
  .rows {
    list-style: none;
    padding: 0;
    margin: 0.6rem 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .row {
    display: grid;
    grid-template-columns: minmax(10rem, 14rem) minmax(0, 1fr) auto;
    gap: 0.5rem;
    align-items: center;
  }
  select,
  input {
    padding: 0.4rem 0.6rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    min-width: 0;
  }
  .help {
    margin: 0.2rem 0 0;
    font-size: 0.8rem;
    color: var(--muted);
  }
  .intro {
    color: var(--muted);
  }
  .confirm {
    margin-top: 0.8rem;
    padding: 0.7rem 0.9rem;
    border: 1px solid var(--accent);
    border-radius: var(--radius);
  }
  .err {
    color: var(--down);
    background: var(--down-bg);
    padding: 0.55rem 0.8rem;
    border-radius: 8px;
  }
  .okmsg {
    color: var(--ok);
    background: var(--ok-bg);
    padding: 0.55rem 0.8rem;
    border-radius: 8px;
  }
  button:not(.x):not(.seg button):not(.chip):not(.link):not(.mini) {
    padding: 0.42rem 0.95rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
  }
  button.secondary {
    background: transparent !important;
    color: var(--text) !important;
    border-color: var(--border) !important;
  }
  button.danger {
    background: var(--down) !important;
    border-color: var(--down) !important;
    color: #fff !important;
  }
  .mini {
    padding: 0.25rem 0.7rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    font-size: 0.84rem;
    cursor: pointer;
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  @media (max-width: 640px) {
    .row {
      grid-template-columns: 1fr auto;
    }
    .row select {
      grid-column: 1 / -1;
    }
  }
</style>

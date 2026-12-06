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

<dialog class="dialog dialog-lg unit-dialog" bind:this={dialog} onclose={onclose} aria-labelledby="unit-title">
  <header class="unit-header">
    <div>
      <h3 class="unit-h3" id="unit-title"><code>{name}</code></h3>
      {#if info?.description}<p class="unit-p muted unit-desc">{info.description}</p>{/if}
    </div>
    <button class="unit-x" onclick={close} aria-label="Close">✕</button>
  </header>

  <div class="unit-seg" role="group" aria-label="View">
    <button aria-pressed={tab === 'about'} onclick={() => (tab = 'about')}>What it is</button>
    <button aria-pressed={tab === 'file'} onclick={() => (tab = 'file')}>Unit file</button>
    {#if managed}<button aria-pressed={tab === 'edit'} onclick={() => (tab = 'edit')}>Settings{#if info?.override_settings.length}<span class="dot tone-warn unit-dot" title="Has an Overseer override"></span>{/if}</button>{/if}
  </div>

  {#if loading}
    <p class="unit-p muted">Reading {name}…</p>
  {:else if error && !info && !plain}
    <p class="unit-p banner tone-down" role="alert">{error}</p>
  {:else}
    {#if tab === 'about'}
      <section>
        {#if info}
          <p class="unit-p unit-badges">
            <span class="badge tone-{STATE_TONE(info.active)}">{info.active}{info.sub && info.sub !== info.active ? ` (${info.sub})` : ''}</span>
            <span class="badge tone-muted">{info.enabled || 'no boot setting'} at boot</span>
            {#if info.since}<span class="muted small">since {info.since}</span>{/if}
          </p>
        {/if}
        <p class="unit-p unit-origin"><b>Where it comes from.</b> {origin}</p>
        {#if prot}<p class="unit-p banner tone-{prot.level}"><b>{prot.level === 'blocked' ? 'Protected.' : 'Be careful.'}</b> {prot.text}</p>{/if}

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
        {#if info?.documentation.length}
          <h4 class="eyebrow unit-h4">Documentation</h4>
          <ul class="unit-ul">{#each info.documentation as d (d)}<li>{#if /^https?:/.test(d)}<button class="btn-link unit-link" onclick={() => openDoc(d)}>{d}</button>{:else}<code>{d}</code>{/if}</li>{/each}</ul>
        {/if}
        {#if !info}<p class="unit-p muted">Read over SSH, read-only. The daemon adds state, connected units and settings.</p>{/if}

        {#if info && managed && prot?.level !== 'blocked'}
          <h4 class="eyebrow unit-h4">Control</h4>
          <p class="unit-p unit-actions">
            {#if info.active === 'active'}
              <button class="btn btn-quiet btn-sm fw-regular" disabled={view.working || jobRunning} onclick={() => act('stop')}>Stop…</button>
              <button class="btn btn-quiet btn-sm fw-regular" disabled={view.working || jobRunning} onclick={() => act('restart')}>Restart…</button>
            {:else}
              <button class="btn btn-quiet btn-sm fw-regular" disabled={view.working || jobRunning} onclick={() => act('start')}>Start…</button>
            {/if}
            {#if info.enabled === 'enabled'}<button class="btn btn-quiet btn-sm fw-regular" disabled={view.working || jobRunning} onclick={() => act('disable')}>Disable at boot…</button>
            {:else if info.enabled === 'disabled'}<button class="btn btn-quiet btn-sm fw-regular" disabled={view.working || jobRunning} onclick={() => act('enable')}>Enable at boot…</button>{/if}
          </p>
          {#if jobRunning}<p class="unit-p muted small">Controls are paused while a job is running.</p>{/if}
        {/if}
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
              <p class="unit-p">{draft.length === 0 ? 'This removes the override.' : `This writes ${info.override_path} with ${draft.length} setting${draft.length === 1 ? '' : 's'} and reloads systemd.`} It does <b>not</b> restart {name}; the change applies the next time it starts.</p>
              <ul class="unit-ul unit-mono">{#each draft as d, i (i)}<li>{d.section}: {d.key}={d.value || '(cleared)'}</li>{/each}</ul>
              <p class="unit-p unit-actions"><button class="btn" onclick={save} disabled={saving}>{saving ? 'Saving…' : 'Save'}</button><button class="btn btn-secondary" onclick={() => (confirming = null)} disabled={saving}>Back</button></p>
            </div>
          {:else if confirming === 'remove'}
            <div class="unit-confirm" role="group" aria-label="Confirm">
              <p class="unit-p">Delete <code>{info.override_path}</code> and reload systemd. The packaged settings apply again the next time {name} starts.</p>
              <p class="unit-p unit-actions"><button class="btn btn-danger" onclick={removeOverride} disabled={saving}>{saving ? 'Removing…' : 'Remove override'}</button><button class="btn btn-secondary" onclick={() => (confirming = null)} disabled={saving}>Back</button></p>
            </div>
          {:else}
            <p class="unit-p unit-actions">
              <button class="btn" onclick={() => (confirming = 'save')} disabled={!dirty || jobRunning || view.working}>Review and save…</button>
              {#if info.override_settings.length}<button class="btn btn-secondary" onclick={() => (confirming = 'remove')} disabled={jobRunning || view.working}>Remove override…</button>{/if}
              {#if notice && !dirty}<button class="btn btn-secondary" onclick={() => act('restart')} disabled={jobRunning || view.working}>Restart {name} now…</button>{/if}
            </p>
            {#if jobRunning}<p class="unit-p muted small">Changes are paused while a job is running.</p>{/if}
          {/if}
        {/if}
      </section>
    {/if}
    {#if error}<p class="unit-p banner tone-down" role="alert">{error}</p>{/if}
    {#if notice}<p class="unit-p banner tone-ok" role="status">{notice}</p>{/if}
  {/if}
</dialog>

<script lang="ts">
  import { tick } from 'svelte';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import { copyDialog } from './copydialog.svelte.ts';
  import { SKIPPABLE_STAGES, defaultUpdateSettings, handRuleLines, lockProblem, normalizeSettings, sameSettings, settingsChanges } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import type { HostStatus, SkipStage, UpdateSettings } from './types.ts';

  let { host, hostId, view, status, idle }: { host: string; hostId: string; view: HostDaemon; status: HostStatus; idle: boolean } = $props();

  const uid = $props.id();
  let heading = $state<HTMLElement>();

  // `edits` holds the unsaved version; null means nothing is changed. The host's copy is the base.
  let edits = $state<UpdateSettings | null>(null);
  let newLock = $state('');
  let confirming = $state(false);
  let saving = $state(false);
  let message = $state<{ kind: 'error' | 'info'; text: string } | null>(null);

  const info = $derived(view.settings);
  const base = $derived(info?.managed ?? defaultUpdateSettings());
  const current = $derived(edits ?? base);
  const changes = $derived(settingsChanges(base, current));
  const dirty = $derived(changes.length > 0);
  const writable = $derived(!!info?.writable);
  const applied = $derived(new Set(info?.locks_applied ?? []));
  const problem = $derived(lockProblem(newLock, current.locks));
  const suggestions = $derived([...new Set(status.updates.map((u) => u.package))].filter((n) => !current.locks.some((l) => l.package === n)).slice(0, 200));
  const byHand = $derived(handRuleLines(info?.file));

  function edit(change: (s: UpdateSettings) => void) {
    const next = normalizeSettings(structuredClone($state.snapshot(current)));
    change(next);
    edits = sameSettings(next, base) ? null : next;
    message = null;
  }

  const setUpgrade = (m: 'full' | 'safe') => edit((s) => (s.upgrade_mode = m));
  const setCache = (m: 'all' | 'obsolete') => edit((s) => (s.cache_clean = m));
  const setStage = (id: SkipStage, runs: boolean) => edit((s) => (s.skip = runs ? s.skip.filter((x) => x !== id) : [...s.skip, id]));
  const unlock = (name: string) => edit((s) => (s.locks = s.locks.filter((l) => l.package !== name)));

  function addLock() {
    const name = newLock.trim();
    if (!name || problem) return;
    edit((s) => s.locks.push({ package: name }));
    newLock = '';
  }

  async function save() {
    confirming = false;
    if (!edits) return;
    saving = true;
    const r = await view.saveSettings(edits);
    saving = false;
    if (r.ok) {
      edits = null;
      message = { kind: 'info', text: 'Saved on this device. Every update from now on follows these settings.' };
      // The button that opened the confirmation is disabled now; keep keyboard focus inside the card.
      await tick();
      heading?.focus();
    } else {
      message = { kind: 'error', text: r.error };
      if (r.stale) edits = null;
    }
  }
</script>

{#if !view.settingsSupported}
  <section class="card ups-card" aria-labelledby="ups-h-{uid}">
    <h3 class="ups-h" id="ups-h-{uid}">Update settings for this device</h3>
    <p class="ups-p muted">The Overseer daemon on this host is older than this app and cannot keep update settings. Update the daemon (on the Overview tab, in the Daemon line) to use them.</p>
  </section>
{:else if !info}
  <section class="card ups-card" aria-labelledby="ups-h-{uid}">
    <h3 class="ups-h" id="ups-h-{uid}">Update settings for this device</h3>
    {#if view.settingsProblem}
      <p class="ups-p tone-down tone-text" role="alert">{view.settingsProblem}</p>
      <p class="ups-p muted">Nothing is changed until the settings can be read. If the policy file has a mistake, fix it on the host; then press Re-read below.</p>
    {:else}
      <p class="ups-p muted" role="status">Reading the settings from the device…</p>
    {/if}
  </section>
{:else}
  <section class="card ups-card" aria-labelledby="ups-h-{uid}">
    <header class="ups-head">
      <div>
        <h3 class="ups-h" id="ups-h-{uid}" tabindex="-1" bind:this={heading}>Update settings for this device</h3>
        <p class="ups-p muted ups-lead">Saved on the host. Every update there follows them, whoever starts it: you, a schedule, or an agent you approved.</p>
      </div>
      <span class="badge badge-sq {dirty ? 'tone-warn' : 'tone-ok'}">{dirty ? `${changes.length} unsaved` : 'Saved'}</span>
    </header>

    {#if !writable}
      <p class="ups-p ups-note tone-warn" role="status">Read-only: {info.note || 'the daemon cannot change the policy file on this host.'}</p>
    {/if}

    <div class="ups-grid">
      <div class="ups-group">
        <p class="ups-label" id="ups-up-{uid}">Upgrade</p>
        <div class="ups-seg" role="radiogroup" aria-labelledby="ups-up-{uid}">
          <label class="ups-seg-opt"><input type="radio" name="ups-up-{uid}" checked={current.upgrade_mode === 'full'} disabled={!writable} onchange={() => setUpgrade('full')} /><span>Full upgrade</span></label>
          <label class="ups-seg-opt"><input type="radio" name="ups-up-{uid}" checked={current.upgrade_mode === 'safe'} disabled={!writable} onchange={() => setUpgrade('safe')} /><span>Safe</span></label>
        </div>
        <p class="ups-hint muted">{current.upgrade_mode === 'safe' ? 'Never removes an installed package.' : 'May remove packages when apt needs to.'}</p>
      </div>
      <div class="ups-group">
        <p class="ups-label" id="ups-cc-{uid}">Download cache</p>
        <div class="ups-seg" role="radiogroup" aria-labelledby="ups-cc-{uid}">
          <label class="ups-seg-opt"><input type="radio" name="ups-cc-{uid}" checked={current.cache_clean === 'all'} disabled={!writable} onchange={() => setCache('all')} /><span>Clean all</span></label>
          <label class="ups-seg-opt"><input type="radio" name="ups-cc-{uid}" checked={current.cache_clean === 'obsolete'} disabled={!writable} onchange={() => setCache('obsolete')} /><span>Obsolete only</span></label>
        </div>
        <p class="ups-hint muted">{current.cache_clean === 'obsolete' ? 'Keeps downloads that are still current.' : 'Empties the whole download cache after an update.'}</p>
      </div>
    </div>

    <div class="ups-group">
      <p class="ups-label">Steps that run</p>
      <ul class="ups-steps">
        {#each SKIPPABLE_STAGES as s (s.id)}
          <li>
            <label class="ups-switch">
              <input type="checkbox" role="switch" checked={!current.skip.includes(s.id)} disabled={!writable} onchange={(e) => setStage(s.id, e.currentTarget.checked)} />
              <span class="ups-track" aria-hidden="true"></span>
              <span class="ups-switch-text">{s.label} <span class="muted">{s.hint}</span></span>
            </label>
          </li>
        {/each}
      </ul>
    </div>

    <div class="ups-group">
      <p class="ups-label">Locked applications <span class="badge badge-count">{current.locks.length}</span></p>
      {#if current.locks.length === 0}
        <p class="ups-p muted ups-empty">Nothing is locked. A locked application stays at the version installed now: updates skip it until you unlock it.</p>
      {:else}
        <ul class="ups-locks">
          {#each current.locks as l (l.package)}
            {@const saved = base.locks.some((b) => b.package === l.package)}
            <li class="ups-lock">
              <span class="ups-lock-icon" aria-hidden="true">🔒</span>
              <div class="ups-lock-what">
                <code>{l.package}</code>
                <span class="muted ups-lock-meta">{#if !saved}Will be held at its installed version{:else}{l.version ? `at ${l.version}` : 'version not recorded'}{l.since ? `, since ${l.since}` : ''}{/if}</span>
              </div>
              {#if saved}
                <span class="badge badge-sq {applied.has(l.package) ? 'tone-ok' : 'tone-down'}">{applied.has(l.package) ? 'Held' : 'Not held'}</span>
              {:else}
                <span class="badge badge-sq tone-warn">New</span>
              {/if}
              <button class="btn btn-secondary ups-unlock" disabled={!writable} onclick={() => unlock(l.package)} aria-label="Unlock {l.package}">Unlock</button>
            </li>
          {/each}
        </ul>
      {/if}
      <form class="ups-add" onsubmit={(e) => { e.preventDefault(); addLock(); }}>
        <input class="ups-input" type="text" list="ups-pk-{uid}" placeholder="Package to lock, e.g. nvidia-driver-590" aria-label="Package to lock" bind:value={newLock} disabled={!writable} autocomplete="off" spellcheck="false" />
        <datalist id="ups-pk-{uid}">{#each suggestions as n (n)}<option value={n}></option>{/each}</datalist>
        <button class="btn btn-secondary" type="submit" disabled={!writable || !newLock.trim() || !!problem}>Lock</button>
      </form>
      {#if problem}<p class="ups-p ups-hint tone-down tone-text">{problem}</p>{/if}
    </div>

    {#each byHand as line (line)}<p class="ups-p ups-hint muted">{line}. These are in the policy file and are not changed here.</p>{/each}

    {#if message}<p class="ups-p {message.kind === 'error' ? 'tone-down tone-text' : 'tone-ok tone-text'}" role={message.kind === 'error' ? 'alert' : 'status'}>{message.text}</p>{/if}

    <footer class="ups-foot">
      <div class="ups-copy">
        <button class="btn btn-secondary" disabled={dirty || saving} aria-describedby={dirty ? `ups-copy-why-${uid}` : undefined} onclick={() => copyDialog.copy(hostId, [], true)}>Copy to…</button>
        {#if dirty}<span class="ups-hint muted" id="ups-copy-why-{uid}">Save or discard your changes first: only the saved settings are copied.</span>{/if}
      </div>
      <button class="btn btn-secondary" disabled={!dirty || saving} onclick={() => { edits = null; message = null; }}>Discard</button>
      <button class="btn" disabled={!dirty || saving || !writable || !idle} aria-describedby={dirty && !idle ? `ups-save-why-${uid}` : undefined} onclick={() => (confirming = true)}>{saving ? 'Saving…' : 'Save…'}</button>
    </footer>
    {#if dirty && !idle}<p class="ups-p ups-hint muted ups-why" id="ups-save-why-{uid}">A job is running on this device. Save when it has finished.</p>{/if}
  </section>

  <ConfirmDialog open={confirming} title="Save these settings?" confirmLabel="Save on this device" onconfirm={save} oncancel={() => (confirming = false)}>
    <p class="ups-p">This changes how updates run on <b>{host}</b>:</p>
    <ul>{#each changes as c (c)}<li>{c}</li>{/each}</ul>
    <p class="ups-p muted">Only a clearly marked block of the policy file is rewritten; your own rules in it are not touched. The old file is kept.</p>
  </ConfirmDialog>
{/if}

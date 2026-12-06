<script lang="ts">
  import { connectionFindKey, connectionReset, connectionSave, connectionTest, listSshKeys, probeScript } from './api.ts';
  import { ago } from './derive.ts';
  import Panel from './Panel.svelte';
  import TrustDialog from './TrustDialog.svelte';
  import type { ConnectionInput, ConnectionReport, Host, HostStatus, SshKey, StoredAddress } from './types.ts';

  let { host, status, now, onchanged, onremove }: { host: Host; status: HostStatus | undefined; now: number; onchanged: () => void; onremove?: () => void } = $props();

  const MAX = 8;
  const REFRESH = [
    { v: 0, label: 'Only when I ask' },
    { v: 1, label: 'Every minute' },
    { v: 5, label: 'Every 5 minutes' },
    { v: 15, label: 'Every 15 minutes' },
    { v: 30, label: 'Every 30 minutes' },
    { v: 60, label: 'Every hour' },
  ];

  let report = $state<ConnectionReport | null>(null);
  let testing = $state(false);
  let editing = $state(false);
  let saving = $state(false);
  let error = $state('');
  let trustFor = $state<string | null>(null);
  let script = $state('');
  let keys = $state<SshKey[]>([]);

  // the draft shown while editing
  let user = $state('');
  let port = $state(22);
  let keyPath = $state('');
  let addresses = $state<StoredAddress[]>([]);

  const current = $derived<ConnectionInput>({ user: host.user, ssh_key: host.key_path, port: host.port, addresses: host.addresses.map((a) => ({ addr: a.addr, label: a.label, enabled: a.enabled })), monitor: host.monitor, refresh_minutes: host.refresh_minutes });
  const rows = $derived(
    host.addresses.map((a) => {
      const r = report?.addresses.find((x) => x.addr === a.addr);
      const t = status?.tests.find((x) => x.addr === a.addr);
      return { ...a, report: r, reachable: r?.reachable ?? t?.reachable ?? null, ms: r?.ms ?? t?.ms ?? null, inUse: report ? report.in_use === a.addr : status?.via === a.addr };
    }),
  );

  async function test() {
    testing = true;
    error = '';
    try {
      report = await connectionTest(host.id);
    } catch (e) {
      error = String(e);
    } finally {
      testing = false;
    }
  }

  async function startEdit() {
    keys = await listSshKeys().catch(() => []);
    user = host.user;
    port = host.port;
    keyPath = host.key_path;
    addresses = host.addresses.map((a) => ({ addr: a.addr, label: a.label, enabled: a.enabled }));
    error = '';
    editing = true;
  }

  async function save(input: ConnectionInput) {
    saving = true;
    error = '';
    try {
      await connectionSave(host.id, input);
      editing = false;
      report = null;
      onchanged();
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  const saveDraft = () => save({ user: user.trim(), ssh_key: keyPath, port, addresses, monitor: host.monitor, refresh_minutes: host.refresh_minutes });

  async function reset() {
    saving = true;
    error = '';
    try {
      await connectionReset(host.id);
      editing = false;
      report = null;
      onchanged();
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  function move(i: number, d: -1 | 1) {
    const j = i + d;
    if (j < 0 || j >= addresses.length) return;
    const copy = [...addresses];
    [copy[i], copy[j]] = [copy[j], copy[i]];
    addresses = copy;
  }

  async function showScript() {
    if (!script) script = await probeScript().catch((e) => String(e));
  }

  // ---- addresses the server reports for itself ----
  const suggestions = $derived(status?.ok ? status.own_addresses.filter((a) => !host.addresses.some((x) => x.addr === a.addr)) : []);

  function addSuggested(a: { addr: string; label: string }) {
    if (host.addresses.length >= MAX) return;
    void save({ ...current, addresses: [...current.addresses, { addr: a.addr, label: a.label, enabled: true }] });
  }

  // ---- a key that does not sign in: try the person's other keys ----
  let hunt = $state<'idle' | 'looking' | 'none' | 'found'>('idle');
  let foundKey = $state<SshKey | null>(null);
  const needsKey = $derived(!!report?.addresses.some((a) => a.host_key === 'trusted' && !a.login_ok));

  async function findKey() {
    hunt = 'looking';
    error = '';
    try {
      foundKey = await connectionFindKey(host.id);
      hunt = foundKey ? 'found' : 'none';
    } catch (e) {
      error = String(e);
      hunt = 'idle';
    }
  }

  async function useKey() {
    if (!foundKey) return;
    await save({ ...current, ssh_key: foundKey.path });
    hunt = 'idle';
  }

  const keyName = (p: string) => p.split('/').pop() ?? p;
  const keyOptions = $derived(keys.some((k) => k.path === keyPath) || !keyPath ? keys : [{ path: keyPath, name: keyName(keyPath), comment: 'current' }, ...keys]);
</script>

<Panel bare title="Connection" hint="how this app reaches {host.name}">
  {#snippet actions()}
    <button class="btn btn-secondary" onclick={test} disabled={testing}>{testing ? 'Testing…' : 'Test connection'}</button>
    {#if !editing}<button class="btn btn-secondary" onclick={startEdit}>Edit</button>{/if}
  {/snippet}

  {#if !editing}
    <p class="conn-summary">Signs in as <code>{host.user}</code>{host.login_account ? ` (account "${host.login_account}")` : ''} with <code>{keyName(host.key_path) || 'no key'}</code> on port <b>{host.port}</b>, over SSH. {host.local ? '' : 'Addresses are tried in this order; the first that works is used.'}</p>
    {#if host.source === 'inventory'}<p class="muted small conn-muted">These settings come from Server_Manager's inventory, which this app never changes. {host.overridden ? 'Your saved changes win over it.' : 'Anything you change here is saved in this app and wins over it.'}</p>{/if}
    {#if host.overridden}<p class="conn-custom">Customized in this app. <button class="btn btn-link conn-link" onclick={reset} disabled={saving}>Reset to {host.source === 'inventory' ? 'the inventory' : 'as added'}</button></p>{/if}
  {/if}

  {#if editing}
    <form onsubmit={(e) => { e.preventDefault(); void saveDraft(); }}>
      <div class="conn-grid">
        <label class="field field-flush">SSH user<input bind:value={user} autocomplete="off" required disabled={!!host.login_account} /></label>
        {#if host.login_account}<p class="muted small conn-muted">Set by the saved account "{host.login_account}". Change it on the Accounts page.</p>{/if}
        <label class="field field-flush">SSH port<input type="number" min="1" max="65535" bind:value={port} required /></label>
        <label class="field field-flush conn-wide">SSH key
          <select bind:value={keyPath}>{#each keyOptions as k (k.path)}<option value={k.path}>{k.name}{k.comment ? ` (${k.comment})` : ''}</option>{/each}</select>
        </label>
      </div>
      <fieldset>
        <legend>Addresses ({addresses.length} of {MAX}), in the order they are tried</legend>
        {#each addresses as a, i (i)}
          <div class="conn-addr">
            <input bind:value={a.addr} aria-label="Address {i + 1}" autocomplete="off" />
            <input bind:value={a.label} aria-label="Label {i + 1}" placeholder="label" autocomplete="off" />
            <label class="field field-flush conn-on"><input type="checkbox" bind:checked={a.enabled} /> use</label>
            <button type="button" class="btn btn-quiet btn-mini" onclick={() => move(i, -1)} disabled={i === 0} aria-label="Move up">↑</button>
            <button type="button" class="btn btn-quiet btn-mini" onclick={() => move(i, 1)} disabled={i === addresses.length - 1} aria-label="Move down">↓</button>
            <button type="button" class="btn btn-quiet btn-mini" onclick={() => (addresses = addresses.filter((_, j) => j !== i))} disabled={addresses.length === 1} aria-label="Remove">✕</button>
          </div>
        {/each}
        <button type="button" class="btn btn-secondary" onclick={() => (addresses = [...addresses, { addr: '', label: '', enabled: true }])} disabled={addresses.length >= MAX}>Add an address</button>
        <p class="muted small conn-muted">A disabled address is kept and can be tested, but is never used. At least one must be enabled.</p>
      </fieldset>
      <div class="btn-row end conn-buttons">
        <button type="button" class="btn btn-secondary" onclick={() => (editing = false)}>Cancel</button>
        <button class="btn" type="submit" disabled={saving}>{saving ? 'Saving…' : 'Save'}</button>
      </div>
    </form>
  {:else}
    <table class="tbl conn-table">
      <thead><tr><th scope="col">Order</th><th scope="col">Address</th><th scope="col">Used</th><th scope="col">Reachable</th>{#if report}<th scope="col">Host key</th><th scope="col">Login</th>{/if}</tr></thead>
      <tbody>
        {#each rows as r, i (r.addr)}
          <tr class:conn-off={!r.enabled}>
            <td>{i + 1}</td>
            <td><code>{r.addr}</code> <span class="muted small conn-muted">{r.label}</span>{#if r.inUse}<span class="badge badge-sq tone-ok conn-tag">in use</span>{/if}</td>
            <td>{r.enabled ? 'yes' : 'disabled'}</td>
            <td>{#if r.reachable === null}<span class="muted small conn-muted">not tested</span>{:else}<span class="dot conn-dot {r.reachable ? 'tone-ok' : 'tone-down'}" aria-hidden="true"></span>{r.reachable ? `${r.ms ?? 0} ms` : 'no answer'}{/if}</td>
            {#if report}
              <td>
                {#if r.report}
                  <span class="conn-key tone-{r.report.host_key}">{r.report.host_key === 'trusted' ? 'Trusted' : r.report.host_key === 'new' ? 'Not trusted yet' : r.report.host_key === 'changed' ? 'CHANGED' : 'Unknown'}</span>
                  {#if r.report.host_key === 'new'}<button class="btn btn-quiet btn-mini" onclick={() => (trustFor = r.addr)}>Verify and trust…</button>{/if}
                {/if}
              </td>
              <td class="conn-login" class:conn-bad={r.report && !r.report.login_ok}>{r.report?.login ?? ''}</td>
            {/if}
          </tr>
        {/each}
      </tbody>
    </table>
    {#if report}<p class="muted small conn-muted">Tested {ago(report.checked_at, now)}. “Test connection” only signs in and runs <code>exit 0</code>.</p>{/if}
  {/if}

  {#if !editing && needsKey}
    <div class="conn-found">
      {#if hunt === 'found' && foundKey}
        <p><b>{foundKey.name}</b> signs in to this host. <button class="btn btn-quiet btn-mini" onclick={useKey} disabled={saving}>Use this key</button></p>
      {:else if hunt === 'none'}
        <p class="muted small conn-muted">None of your SSH keys worked. Add the public key to {host.user}'s authorized_keys on the server (for example with <code>ssh-copy-id</code>).</p>
      {:else}
        <p class="muted small conn-muted">The server's host key is trusted but the login failed. The app can try your other SSH keys, one at a time (it stops at the first that works).</p>
        <button class="btn btn-secondary" onclick={findKey} disabled={hunt === 'looking'}>{hunt === 'looking' ? 'Trying keys…' : 'Find a working key'}</button>
      {/if}
    </div>
  {/if}

  {#if !editing && suggestions.length}
    <h4 class="conn-h4">Addresses this server reports</h4>
    <p class="muted small conn-muted">Found by asking the server itself. “Test connection” shows which of them this device can actually reach.</p>
    <ul class="conn-sugg">
      {#each suggestions as a (a.addr)}
        <li><code>{a.addr}</code> <span class="muted small conn-muted">{a.label}</span> <button class="btn btn-quiet btn-mini" onclick={() => addSuggested(a)} disabled={saving || host.addresses.length >= MAX}>Add</button></li>
      {/each}
    </ul>
    {#if host.addresses.length >= MAX}<p class="muted small conn-muted">A server can have at most {MAX} addresses.</p>{/if}
  {/if}

  {#if error}<p class="banner tone-down" role="alert">{error}</p>{/if}

  <h4 class="conn-h4">Status checks</h4>
  <div class="conn-monitor">
    <label class="field field-flush"><input type="checkbox" checked={host.monitor} disabled={saving} onchange={(e) => save({ ...current, monitor: e.currentTarget.checked })} /> Check this host over SSH (read-only)</label>
    <label class="field field-flush flex-row conn-refresh">Refresh
      <select disabled={saving || !host.monitor} value={host.refresh_minutes} onchange={(e) => save({ ...current, refresh_minutes: Number(e.currentTarget.value) })}>
        {#each REFRESH as o (o.v)}<option value={o.v}>{o.label}</option>{/each}
        {#if !REFRESH.some((o) => o.v === host.refresh_minutes)}<option value={host.refresh_minutes}>Every {host.refresh_minutes} minutes</option>{/if}
      </select>
    </label>
  </div>
  <p class="muted small conn-muted">When on, the app signs in and runs a fixed script that only reads: the updates waiting (listed without installing anything), services, ports, containers and virtual machines. Nothing is changed. Turn it off and this host is contacted only when you press its Refresh.</p>
  <details class="conn-details" ontoggle={showScript}>
    <summary>Show exactly what runs on the host</summary>
    <textarea readonly class="conn-script" spellcheck="false" aria-label="The status script" value={script || 'Loading…'}></textarea>
  </details>
  {#if onremove}
    <h4 class="conn-h4">Remove</h4>
    <p class="muted small conn-muted">Forget this server in the app. Nothing changes on the server. <button class="btn btn-link conn-link-danger" onclick={onremove}>Remove from Overseer…</button></p>
  {/if}
</Panel>

{#if trustFor}
  <TrustDialog addr={trustFor} port={host.port} onclose={(trusted) => { trustFor = null; if (trusted) void test(); }} />
{/if}

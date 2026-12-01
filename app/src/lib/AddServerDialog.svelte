<script lang="ts">
  import { onMount } from 'svelte';
  import { bundleInfo, connectionFindKey, connectionSave, daemonCall, discoverServers, installDaemon, listSshKeys, localUser, pinHostKey, probeHost, registryAdd, scanHostKeys } from './api.ts';
  import SudoDialog from './SudoDialog.svelte';
  import type { BundleInfo, Candidate, Discovery, HostKeyScan, HostStatus, SshKey, StoredAddress } from './types.ts';

  // Created fresh each time the app opens it, so its state starts clean and setup runs once on mount.
  let { existingId = null, knownEngine = '', knownAddresses = [], onclose }: { existingId?: string | null; knownEngine?: string; knownAddresses?: string[]; onclose: (changedId: string | null) => void } = $props();

  type Step = 0 | 1 | 2 | 3 | 4;
  let dialog = $state<HTMLDialogElement>();
  let step = $state<Step>(0);
  let disc = $state<Discovery | null>(null);
  let finding = $state(false);
  let discError = $state('');
  let picked = $state<string | null>(null);
  let error = $state('');
  let busy = $state(false);

  let id = $state('');
  let user = $state('');
  let port = $state(22);
  let role = $state('');
  let keyPath = $state('');
  let addresses = $state<StoredAddress[]>([{ addr: '', label: '', enabled: true }]);
  let keys = $state<SshKey[]>([]);
  let hostId = $state('');

  type ScanState = { state: 'scanning' | 'ok' | 'error'; scan?: HostKeyScan; message?: string };
  let scans = $state<Record<string, ScanState>>({});
  let confirmed = $state(false);

  let check = $state<HostStatus | null>(null);
  let bundle = $state<BundleInfo | null>(null);
  let bundleProblem = $state('');
  let installEngine = $state(true);
  let installPolicy = $state(true);
  let installOpen = $state(false);
  let verified = $state('');

  const MAX = 8;
  const addrList = $derived(addresses.map((a) => a.addr.trim()).filter(Boolean));
  const mismatch = $derived(Object.entries(scans).filter(([, s]) => s.scan?.known && !s.scan.matches_known).map(([a]) => a));
  const trustable = $derived(Object.values(scans).some((s) => s.scan));
  const uc = $derived(check?.facts?.update_clean ?? knownEngine);

  onMount(() => {
    dialog?.showModal();
    void begin();
  });

  async function begin() {
    error = '';
    verified = '';
    confirmed = false;
    scans = {};
    check = null;
    keys = await listSshKeys().catch(() => []);
    if (!keyPath && keys.length) keyPath = (keys.find((k) => k.name === 'server_manager_ed25519') ?? keys[0]).path;
    if (existingId) {
      // The host is already known and was just checked: go straight to the install step.
      hostId = existingId;
      await loadBundle();
      installEngine = !uc.startsWith('update-clean 3.');
      installPolicy = true;
      step = 4;
    } else {
      step = 0;
    }
    if (!user) user = await localUser().catch(() => '');
  }

  /** Look for servers on the tailnet and this device's private networks (read-only; see the Find step). */
  async function find() {
    finding = true;
    discError = '';
    picked = null;
    try {
      disc = await discoverServers(knownAddresses);
    } catch (e) {
      discError = String(e);
    } finally {
      finding = false;
    }
  }

  function useCandidate(c: Candidate) {
    id = c.name;
    role = c.os_hint;
    addresses = c.addresses.slice(0, MAX).map((a) => ({ addr: a.addr, label: a.label, enabled: true }));
    error = '';
    step = 1;
  }

  async function loadBundle() {
    try {
      bundle = await bundleInfo();
      bundleProblem = '';
    } catch (e) {
      bundle = null;
      bundleProblem = String(e);
    }
  }

  function addAddress() {
    if (addresses.length < MAX) addresses = [...addresses, { addr: '', label: '', enabled: true }];
  }

  function removeAddress(i: number) {
    addresses = addresses.length > 1 ? addresses.filter((_, j) => j !== i) : addresses;
  }

  async function saveDetails() {
    error = '';
    busy = true;
    try {
      await registryAdd({ id: id.trim(), user: user.trim(), ssh_key: keyPath, role: role.trim(), port, addresses: addresses.map((a) => ({ addr: a.addr.trim(), label: a.label.trim(), enabled: true })).filter((a) => a.addr), monitor: true, refresh_minutes: 0 });
      hostId = id.trim();
      step = 2;
      await scanAll();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function scanAll() {
    scans = Object.fromEntries(addrList.map((a) => [a, { state: 'scanning' } as ScanState]));
    await Promise.all(
      addrList.map(async (a) => {
        try {
          scans[a] = { state: 'ok', scan: await scanHostKeys(a, port) };
        } catch (e) {
          scans[a] = { state: 'error', message: String(e) };
        }
      }),
    );
  }

  async function trust() {
    error = '';
    busy = true;
    try {
      for (const [addr, s] of Object.entries(scans)) {
        if (!s.scan || s.scan.known) continue;
        const key = s.scan.keys.find((k) => k.algorithm === 'ed25519') ?? s.scan.keys[0];
        await pinHostKey(addr, port, key.fingerprint);
      }
      step = 3;
      await runCheck();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function runCheck() {
    busy = true;
    check = null;
    try {
      check = await probeHost(hostId);
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  // ---- a key that does not work: try the person's other keys ----
  let keyHunt = $state<'idle' | 'looking' | 'none' | 'found'>('idle');
  let foundKey = $state<{ path: string; name: string } | null>(null);

  async function huntKey() {
    keyHunt = 'looking';
    try {
      const k = await connectionFindKey(hostId);
      foundKey = k ? { path: k.path, name: k.name } : null;
      keyHunt = k ? 'found' : 'none';
    } catch (e) {
      error = String(e);
      keyHunt = 'idle';
    }
  }

  async function useFoundKey() {
    if (!foundKey) return;
    busy = true;
    try {
      await connectionSave(hostId, { user: user.trim(), ssh_key: foundKey.path, port, addresses: addresses.map((a) => ({ addr: a.addr.trim(), label: a.label.trim(), enabled: true })).filter((a) => a.addr), monitor: true, refresh_minutes: 0 });
      keyPath = foundKey.path;
      keyHunt = 'idle';
      await runCheck();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function toInstall() {
    await loadBundle();
    installEngine = !uc.startsWith('update-clean 3.');
    installPolicy = true;
    step = 4;
  }

  async function runInstall(password: string) {
    await installDaemon(hostId, { install_engine: installEngine, install_policy: installPolicy }, password);
    const r = await daemonCall(hostId, { op: 'status' });
    verified = r.kind === 'status' ? `The daemon ${r.status.daemon_version} is answering on ${r.status.host}${r.status.engine ? `, engine ${r.status.engine}` : ', but the update engine is not available'}.` : 'Installed.';
  }

  let finished = false;
  function finish(changed: string | null) {
    if (finished) return;
    finished = true;
    installOpen = false;
    onclose(changed);
  }
</script>

<dialog bind:this={dialog} onclose={() => finish(hostId || null)} aria-labelledby="add-title">
  <h3 id="add-title">{existingId ? `Install or update the daemon on ${existingId}` : 'Add a server'}</h3>
  {#if !existingId}
    <ol class="steps" aria-label="Steps">
      {#each ['Find', 'Details', 'Verify', 'Check', 'Install'] as label, i (label)}<li class:on={step === i} class:done={step > i} aria-current={step === i ? 'step' : undefined}><span class="n" aria-hidden="true">{step > i ? '✓' : i + 1}</span><span class="lbl">{label}</span></li>{/each}
    </ol>
  {/if}

  {#if step === 0}
    <p>Let the app look for servers, or enter one yourself.</p>
    <p class="muted">Finding servers asks Tailscale for your devices, and checks this device's own private networks for machines with an SSH server. It only connects to port 22 and reads the greeting each one sends. It never tries to log in, and it never scans public addresses.</p>
    <div class="buttons left">
      <button type="button" onclick={find} disabled={finding}>{finding ? 'Looking…' : disc ? 'Look again' : 'Find servers'}</button>
      <button type="button" class="secondary" onclick={() => (step = 1)}>Enter the details myself</button>
    </div>
    {#if discError}<p class="err" role="alert">{discError}</p>{/if}
    {#if disc}
      <p class="muted found">Checked {disc.scanned} addresses{disc.subnets.length ? ` on ${disc.subnets.join(', ')}` : ''}. Tailscale: {disc.tailscale}{disc.tailscale_without_ssh ? ` (${disc.tailscale_without_ssh} have no SSH server)` : ''}.{disc.already_added.length ? ` Already added: ${disc.already_added.join(', ')}.` : ''}</p>
      {#if disc.candidates.length === 0}
        <p>No new servers were found. If one is switched off or on another network, enter its details yourself.</p>
      {:else}
        <ul class="cands" role="radiogroup" aria-label="Servers found">
          {#each disc.candidates as c (c.name + c.addresses[0].addr)}
            <li>
              <label class:sel={picked === c.name}>
                <input type="radio" name="cand" value={c.name} bind:group={picked} />
                <span class="cbody">
                  <span class="chead"><span class="cname">{c.name}</span><span class="os">{c.os_hint || 'SSH server'}</span></span>
                  <span class="addrs">{#each c.addresses as a (a.addr)}<code>{a.addr}</code>{/each}</span>
                  <span class="muted via">Found through {c.sources.join(' and ')}</span>
                </span>
              </label>
            </li>
          {/each}
        </ul>
        <div class="buttons">
          <button type="button" disabled={!picked} onclick={() => { const c = disc?.candidates.find((x) => x.name === picked); if (c) useCandidate(c); }}>Use this server</button>
        </div>
      {/if}
    {/if}
  {:else if step === 1}
    <form onsubmit={(e) => { e.preventDefault(); void saveDetails(); }}>
      <div class="grid">
        <label>Name<input bind:value={id} placeholder="nas1" autocomplete="off" required /></label>
        <label>SSH user<input bind:value={user} placeholder="your login on the server" autocomplete="off" required /></label>
        <label>SSH port<input type="number" min="1" max="65535" bind:value={port} required /></label>
        <label class="wide">What it is (optional)<input bind:value={role} placeholder="file server" autocomplete="off" /></label>
      </div>
      <label class="wide">SSH key to sign in with
        <select bind:value={keyPath} required>
          {#each keys as k (k.path)}<option value={k.path}>{k.name}{k.comment ? ` (${k.comment})` : ''}</option>{/each}
        </select>
      </label>
      {#if keys.length === 0}<p class="err">No SSH keys with a matching .pub file were found in ~/.ssh.</p>{/if}
      <fieldset>
        <legend>Addresses ({addresses.length} of {MAX})</legend>
        <p class="muted">IPv4, IPv6, a Tailscale address or name, a host name. They are tried in order and the one that works is used. The server is identified by its SSH key, not its address.</p>
        {#each addresses as a, i (i)}
          <div class="addr">
            <input bind:value={a.addr} placeholder="192.168.1.50 or name.tailnet.ts.net" aria-label="Address {i + 1}" autocomplete="off" />
            <input bind:value={a.label} placeholder="label (lan, tailscale…)" aria-label="Label {i + 1}" class="label" autocomplete="off" />
            <button type="button" class="secondary" onclick={() => removeAddress(i)} disabled={addresses.length === 1} aria-label="Remove address {i + 1}">Remove</button>
          </div>
        {/each}
        <button type="button" class="secondary" onclick={addAddress} disabled={addresses.length >= MAX}>Add another address</button>
      </fieldset>
      {#if error}<p class="err" role="alert">{error}</p>{/if}
      <div class="buttons">
        <button type="button" class="secondary" onclick={() => finish(null)}>Cancel</button>
        <button type="submit" disabled={busy || !id || !user || !keyPath || addrList.length === 0}>{busy ? 'Saving…' : 'Save and continue'}</button>
      </div>
    </form>
  {:else if step === 2}
    <p>Before the app connects, confirm this is really your server. Compare the fingerprint below with the one the server reports itself, by running this <b>on the server</b>:</p>
    <p><code>ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub</code></p>
    {#each Object.entries(scans) as [addr, s] (addr)}
      <div class="scan">
        <b>{addr}</b>
        {#if s.state === 'scanning'}<span class="muted">asking the server for its key…</span>
        {:else if s.state === 'error'}<span class="muted">no answer: {s.message}</span>
        {:else if s.scan}
          {#if s.scan.known && s.scan.matches_known}<span class="okmsg">Already trusted, and the key matches.</span>
          {:else if s.scan.known}<span class="err" role="alert">A DIFFERENT key is already recorded for this address. Do not continue. This can mean the server was reinstalled, or that something is impersonating it.</span>
          {:else}<span class="muted">New server, not trusted yet.</span>{/if}
          <ul>{#each s.scan.keys as k (k.fingerprint)}<li><span class="algo">{k.algorithm}</span> <code>{k.fingerprint}</code></li>{/each}</ul>
        {/if}
      </div>
    {/each}
    {#if mismatch.length === 0 && trustable}
      <label class="confirm"><input type="checkbox" bind:checked={confirmed} /> I compared the fingerprint with the server's own and it matches.</label>
    {/if}
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <div class="buttons">
      <button type="button" class="secondary" onclick={() => scanAll()}>Scan again</button>
      <button type="button" class="secondary" onclick={() => finish(hostId)}>Skip for now</button>
      <button type="button" disabled={busy || mismatch.length > 0 || !trustable || (!confirmed && Object.values(scans).some((s) => s.scan && !s.scan.known))} onclick={trust}>{busy ? 'Working…' : 'Trust and continue'}</button>
    </div>
  {:else if step === 3}
    {#if busy && !check}<p class="muted">Connecting and reading the server (read-only)…</p>{/if}
    {#if check}
      <ul class="tests">
        {#each check.tests as t (t.addr)}<li><span class="dot" class:up={t.reachable} aria-hidden="true"></span><code>{t.addr}</code> <span class="muted">{t.label}</span> <span class="ms">{t.reachable ? `${t.ms ?? 0} ms` : 'no answer'}</span></li>{/each}
      </ul>
      {#if !check.ok}
        <p class="err" role="alert">{check.error}</p>
        {#if check.error_kind === 'auth_failed'}
          <p class="muted">The server did not accept this key. The app can try your other SSH keys, one at a time (it stops at the first that works).</p>
          {#if keyHunt === 'found' && foundKey}
            <p class="okmsg">{foundKey.name} signs in. <button type="button" onclick={useFoundKey} disabled={busy}>Use this key</button></p>
          {:else if keyHunt === 'none'}
            <p class="muted">None of your keys worked. Add the public key to the server, then check again: <code>ssh-copy-id -i {keyPath}.pub {user || 'USER'}@{addrList[0] ?? 'ADDRESS'}</code></p>
          {:else}
            <button type="button" class="secondary" onclick={huntKey} disabled={keyHunt === 'looking'}>{keyHunt === 'looking' ? 'Trying keys…' : 'Try my other keys'}</button>
          {/if}
        {/if}
      {:else if check.facts}
        <dl>
          <dt>System</dt><dd>{check.facts.os}, kernel {check.facts.kernel}</dd>
          <dt>Updates waiting</dt><dd>{check.updates.length}</dd>
          <dt>Services</dt><dd>{check.services.length} ({check.services.filter((s) => s.active === 'failed').length} failed)</dd>
          <dt>Listening ports</dt><dd>{check.ports.length}</dd>
          {#if check.containers.length || check.vms.length}<dt>Running</dt><dd>{check.containers.length} containers, {check.vms.length} virtual machines</dd>{/if}
          <dt>Update engine</dt><dd>{uc || 'not installed'}</dd>
        </dl>
      {/if}
    {/if}
    <div class="buttons">
      <button type="button" class="secondary" onclick={runCheck} disabled={busy}>Check again</button>
      <button type="button" class="secondary" onclick={() => finish(hostId)}>Finish without the daemon</button>
      <button type="button" disabled={busy || !check?.ok} onclick={toInstall}>Continue to install</button>
    </div>
  {:else}
    <p>Install the Overseer daemon on <b>{hostId}</b> so it can be updated, restarted and have its services managed from here.</p>
    {#if bundle}<p class="muted">Install bundle {bundle.version} is ready.</p>{:else}<p class="err" role="alert">{bundleProblem}</p>{/if}
    <label class="confirm"><input type="checkbox" bind:checked={installEngine} /> Install the update engine (update-clean 3.0.0a1)
      <span class="muted">{uc.startsWith('update-clean 3.') ? 'This host already has 3.x.' : uc ? `This replaces the current ${uc}; the old one is kept as a backup. Without 3.x the daemon cannot plan or apply updates.` : 'This host has no update-clean. Without it the daemon cannot plan or apply updates.'}</span></label>
    <label class="confirm"><input type="checkbox" bind:checked={installPolicy} /> Install the fleet policy <span class="muted">(only if the host has no policy yet)</span></label>
    <p class="muted">What the installer changes: one system account and group named <code>overseer</code>, three programs, two services. It opens no network port and touches no firewall, fan controller or VM.</p>
    {#if verified}<p class="okmsg" role="status">{verified}</p>{/if}
    <div class="buttons">
      <button type="button" class="secondary" onclick={() => finish(hostId)}>{verified ? 'Close' : 'Later'}</button>
      <button type="button" disabled={!bundle || !!verified} onclick={() => (installOpen = true)}>Install the daemon…</button>
    </div>
  {/if}
</dialog>

<SudoDialog open={installOpen} hostId={hostId} title="Install the daemon on {hostId}" runLabel="Install" run={runInstall} ondone={() => (installOpen = false)} oncancel={() => (installOpen = false)}>
  <p>The app will copy the bundle to <code>~/.overseer-install</code> on the server, check its checksums there, and then run the installer with <code>sudo</code>.</p>
</SudoDialog>

<style>
  dialog {
    width: min(46rem, 94vw);
    max-height: 90vh;
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    padding: 1.2rem 1.4rem;
    box-shadow: 0 12px 40px rgb(0 0 0 / 35%);
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 50%);
  }
  h3 {
    margin: 0 0 0.6rem;
  }
  .steps {
    display: flex;
    gap: 0.3rem;
    list-style: none;
    padding: 0;
    margin: 0 0 1.1rem;
    font-size: 0.84rem;
  }
  .steps li {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    color: var(--muted);
    padding-bottom: 0.45rem;
    border-bottom: 2px solid var(--border);
  }
  .steps li.on {
    color: var(--text);
    font-weight: 650;
    border-bottom-color: var(--accent);
  }
  .steps li.done {
    color: var(--ok);
    border-bottom-color: var(--ok);
  }
  .n {
    width: 1.4rem;
    height: 1.4rem;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-size: 0.76rem;
    font-weight: 700;
    background: var(--surface-2);
  }
  .steps li.on .n {
    background: var(--accent);
    color: var(--accent-text);
  }
  .steps li.done .n {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .buttons.left {
    justify-content: flex-start;
  }
  .found {
    margin-top: 0.8rem;
  }
  .cands {
    list-style: none;
    margin: 0.5rem 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  .cands label {
    display: flex;
    align-items: flex-start;
    gap: 0.8rem;
    padding: 0.65rem 0.8rem;
    border: 1px solid var(--border);
    border-radius: 8px;
    cursor: pointer;
    margin: 0;
  }
  .cands label:hover {
    border-color: var(--accent);
  }
  .cands label.sel {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
    background: var(--surface-2);
  }
  .cands input[type='radio'] {
    margin-top: 0.25rem;
    flex: none;
  }
  .cbody {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    min-width: 0;
  }
  .chead {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    flex-wrap: wrap;
  }
  .os {
    font-size: 0.76rem;
    padding: 0.05em 0.55em;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
  }
  .addrs {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }
  .addrs code {
    font-size: 0.8rem;
    padding: 0.05em 0.45em;
    border-radius: 6px;
    background: var(--bg);
    border: 1px solid var(--border);
  }
  .via {
    font-size: 0.78rem;
  }
  .cname {
    font-weight: 650;
  }
  .grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 0.7rem;
  }
  .wide {
    grid-column: 1 / -1;
  }
  label {
    display: block;
    font-size: 0.88rem;
    margin-bottom: 0.7rem;
  }
  input:not([type='checkbox']):not([type='radio']),
  select {
    display: block;
    width: 100%;
    margin-top: 0.25rem;
    padding: 0.42rem 0.6rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }
  fieldset {
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 0.6rem 0.8rem 0.8rem;
    margin: 0 0 0.6rem;
  }
  legend {
    padding: 0 0.4rem;
    font-weight: 600;
    font-size: 0.88rem;
  }
  .addr {
    display: grid;
    grid-template-columns: 1fr 11rem auto;
    gap: 0.5rem;
    align-items: center;
    margin-bottom: 0.4rem;
  }
  .addr input {
    margin-top: 0;
  }
  .muted {
    color: var(--muted);
    font-size: 0.84rem;
  }
  .err {
    color: var(--down);
    background: var(--down-bg);
    padding: 0.5rem 0.7rem;
    border-radius: 8px;
  }
  .okmsg {
    color: var(--ok);
    background: var(--ok-bg);
    padding: 0.5rem 0.7rem;
    border-radius: 8px;
  }
  .scan {
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 0.5rem 0.8rem;
    margin: 0.5rem 0;
  }
  .scan ul {
    margin: 0.4rem 0 0;
    padding-left: 1.1rem;
    font-size: 0.82rem;
  }
  .algo {
    display: inline-block;
    min-width: 4.5rem;
    color: var(--muted);
  }
  .confirm {
    display: block;
    margin: 0.6rem 0;
  }
  .tests {
    list-style: none;
    padding: 0;
    margin: 0 0 0.6rem;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }
  .tests li {
    display: flex;
    align-items: center;
    gap: 0.6rem;
  }
  .dot {
    width: 0.65rem;
    height: 0.65rem;
    border-radius: 50%;
    background: var(--down);
  }
  .dot.up {
    background: var(--ok);
  }
  .ms {
    margin-left: auto;
  }
  dl {
    display: grid;
    grid-template-columns: max-content 1fr;
    gap: 0.3rem 1.2rem;
    margin: 0.5rem 0;
  }
  dt {
    color: var(--muted);
  }
  dd {
    margin: 0;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    flex-wrap: wrap;
    gap: 0.6rem;
    margin-top: 1rem;
  }
  button {
    padding: 0.45rem 1rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font-weight: 600;
    cursor: pointer;
  }
  button.secondary {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
</style>

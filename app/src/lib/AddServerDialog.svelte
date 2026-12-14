<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { messageOf } from './bulkrun.ts';
  import { bundleInfo, connectionFindKey, connectionSave, daemonCall, discoverServers, installDaemon, installDaemonSaved, listSshKeys, localUser, pinHostKey, probeHost, registryAdd, scanHostKeys } from './api.ts';
  import SudoDialog from './SudoDialog.svelte';
  import { validAccountName } from './derive.ts';
  import type { AccountChoice, BundleInfo, Candidate, Discovery, HostKeyScan, HostStatus, SshKey, StoredAddress } from './types.ts';

  // Created fresh each time the app opens it, so its state starts clean and setup runs once on mount.
  let { existingId = null, knownUser = '', knownAddresses = [], onclose }: { existingId?: string | null; knownUser?: string; knownAddresses?: string[]; onclose: (changedId: string | null) => void } = $props();

  type Step = 0 | 1 | 2 | 3 | 4;
  let dialog = $state<HTMLDialogElement>();
  let titleEl = $state<HTMLElement>();
  const STEPS = ['Find', 'Details', 'Verify', 'Check', 'Install'];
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
  let installPolicy = $state(true);
  // The account the daemon runs as. Nothing is preselected: the person chooses, and nothing is created unless they say so.
  let acctMode = $state<'' | 'keep' | 'signin' | 'existing' | 'create'>('');
  let acctOther = $state('');
  let acctName = $state('overseer');
  let allowUsers = $state('');
  let allowGroups = $state('');
  const signInUser = $derived((existingId ? knownUser : user).trim());
  const names = (t: string) => t.split(/[\s,]+/).filter(Boolean);
  const acctProblem = $derived(
    acctMode === ''
      ? 'Choose the account the daemon runs as.'
      : acctMode === 'signin' && !validAccountName(signInUser)
        ? 'The sign-in account name is not usable as a service account.'
        : acctMode === 'existing' && !validAccountName(acctOther.trim())
          ? 'Enter the name of an existing account.'
          : acctMode === 'create' && !validAccountName(acctName.trim())
            ? 'That is not a usable account name.'
            : [...names(allowUsers), ...names(allowGroups)].some((n) => !validAccountName(n))
              ? 'A name in the allowed lists is not usable.'
              : '',
  );
  let installOpen = $state(false);
  let verified = $state('');

  const MAX = 8;
  const addrList = $derived(addresses.map((a) => a.addr.trim()).filter(Boolean));
  const mismatch = $derived(Object.entries(scans).filter(([, s]) => s.scan?.known && !s.scan.matches_known).map(([a]) => a));
  const trustable = $derived(Object.values(scans).some((s) => s.scan));

  onMount(() => {
    dialog?.showModal();
    void begin();
  });

  // A step replaces the controls the person was on, so focus would fall back to the dialog: put it on the title, which
  // the status line below it reads out ("Step 2 of 5: Details"). Not on the first step, where the browser's own choice is fine.
  let lastStep: Step | null = null;
  $effect(() => {
    const s = step;
    if (lastStep !== null && lastStep !== s) void tick().then(() => titleEl?.focus());
    lastStep = s;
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
      discError = messageOf(e);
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
      bundleProblem = messageOf(e);
    }
  }

  function addAddress() {
    if (addresses.length < MAX) addresses = [...addresses, { addr: '', label: '', enabled: true }];
  }

  function removeAddress(i: number) {
    addresses = addresses.length > 1 ? addresses.filter((_, j) => j !== i) : addresses;
  }

  async function saveDetails() {
    if (busy) return;
    error = '';
    busy = true;
    try {
      await registryAdd({ id: id.trim(), user: user.trim(), ssh_key: keyPath, role: role.trim(), port, addresses: addresses.map((a) => ({ addr: a.addr.trim(), label: a.label.trim(), enabled: true })).filter((a) => a.addr), monitor: true, refresh_minutes: 0 });
      hostId = id.trim();
      step = 2;
      await scanAll();
    } catch (e) {
      error = messageOf(e);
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
          scans[a] = { state: 'error', message: messageOf(e) };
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
      error = messageOf(e);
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
      error = messageOf(e);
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
      error = messageOf(e);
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
      error = messageOf(e);
    } finally {
      busy = false;
    }
  }

  async function toInstall() {
    await loadBundle();
    installPolicy = true;
    step = 4;
  }

  async function runInstall(password: string | null) {
    const account: AccountChoice =
      acctMode === 'create' ? { mode: 'create', name: acctName.trim() } : acctMode === 'keep' ? { mode: 'keep' } : { mode: 'existing', user: (acctMode === 'signin' ? signInUser : acctOther).trim() };
    const opts = { account, install_policy: installPolicy, allow_users: names(allowUsers), allow_groups: names(allowGroups) };
    await (password === null ? installDaemonSaved(hostId, opts) : installDaemon(hostId, opts, password));
    const r = await daemonCall(hostId, { op: 'status' });
    verified = r.kind === 'status' ? `The daemon ${r.status.daemon_version} is answering on ${r.status.host}${r.status.account ? `, running as ${r.status.account.user}` : ''}.` : 'Installed.';
  }

  let finished = false;
  function finish(changed: string | null) {
    if (finished) return;
    finished = true;
    installOpen = false;
    onclose(changed);
  }
</script>

<dialog class="dialog dialog-lg" bind:this={dialog} onclose={() => finish(hostId || null)} aria-labelledby="add-title">
  <h3 class="dialog-title" id="add-title" tabindex="-1" bind:this={titleEl}>{existingId ? `Install or update the daemon on ${existingId}` : 'Add a server'}</h3>
  {#if !existingId}
    <p class="sr" role="status">Step {step + 1} of {STEPS.length}: {STEPS[step]}</p>
    <ol class="add-steps" aria-label="Steps">
      {#each STEPS as label, i (label)}<li class:add-on={step === i} class:add-done={step > i} aria-current={step === i ? 'step' : undefined}><span class="add-n" aria-hidden="true">{step > i ? '✓' : i + 1}</span><span>{label}</span></li>{/each}
    </ol>
  {/if}

  {#if step === 0}
    <p>Let the app look for servers, or enter one yourself.</p>
    <p class="muted small">Finding servers asks Tailscale for your devices, and checks this device's own private networks for machines with an SSH server. It only connects to port 22 and reads the greeting each one sends. It never tries to log in, and it never scans public addresses.</p>
    <div class="btn-row">
      <button class="btn" type="button" onclick={find} disabled={finding}>{finding ? 'Looking…' : disc ? 'Look again' : 'Find servers'}</button>
      <button type="button" class="btn btn-secondary" onclick={() => (step = 1)}>Enter the details myself</button>
    </div>
    {#if discError}<p class="banner tone-down" role="alert">{discError}</p>{/if}
    {#if disc}
      <p class="muted small add-found">Checked {disc.scanned} addresses{disc.subnets.length ? ` on ${disc.subnets.join(', ')}` : ''}. Tailscale: {disc.tailscale}{disc.tailscale_without_ssh ? ` (${disc.tailscale_without_ssh} have no SSH server)` : ''}.{disc.already_added.length ? ` Already added: ${disc.already_added.join(', ')}.` : ''}</p>
      {#if disc.candidates.length === 0}
        <p>No new servers were found. If one is switched off or on another network, enter its details yourself.</p>
      {:else}
        <ul class="add-cands" role="radiogroup" aria-label="Servers found">
          {#each disc.candidates as c (c.name + c.addresses[0].addr)}
            <li>
              <label class="selectable add-cand" class:is-selected={picked === c.name}>
                <input type="radio" name="cand" value={c.name} bind:group={picked} />
                <span class="add-cbody">
                  <span class="add-chead"><span class="add-cname">{c.name}</span><span class="badge">{c.os_hint || 'SSH server'}</span></span>
                  <span class="add-addrs">{#each c.addresses as a (a.addr)}<code>{a.addr}</code>{/each}</span>
                  <span class="muted small add-via">Found through {c.sources.join(' and ')}</span>
                </span>
              </label>
            </li>
          {/each}
        </ul>
        <div class="btn-row end">
          <button class="btn" type="button" disabled={!picked} onclick={() => { const c = disc?.candidates.find((x) => x.name === picked); if (c) useCandidate(c); }}>Use this server</button>
        </div>
      {/if}
    {/if}
  {:else if step === 1}
    <form onsubmit={(e) => { e.preventDefault(); void saveDetails(); }}>
      <div class="add-grid">
        <label class="field">Name<input bind:value={id} placeholder="nas1" autocomplete="off" required /></label>
        <label class="field">SSH user<input bind:value={user} placeholder="your login on the server" autocomplete="off" required /></label>
        <label class="field">SSH port<input type="number" min="1" max="65535" bind:value={port} required /></label>
        <label class="field add-wide">What it is (optional)<input bind:value={role} placeholder="file server" autocomplete="off" /></label>
      </div>
      <label class="field add-wide">SSH key to sign in with
        <select bind:value={keyPath} required>
          {#each keys as k (k.path)}<option value={k.path}>{k.name}{k.comment ? ` (${k.comment})` : ''}</option>{/each}
        </select>
      </label>
      {#if keys.length === 0}<p class="banner tone-down">No SSH keys with a matching .pub file were found in ~/.ssh.</p>{/if}
      <fieldset>
        <legend>Addresses ({addresses.length} of {MAX})</legend>
        <p class="muted small">IPv4, IPv6, a Tailscale address or name, a host name. They are tried in order and the one that works is used. The server is identified by its SSH key, not its address.</p>
        {#each addresses as a, i (i)}
          <div class="add-addr">
            <input bind:value={a.addr} placeholder="192.168.1.50 or name.tailnet.ts.net" aria-label="Address {i + 1}" autocomplete="off" />
            <input bind:value={a.label} placeholder="label (lan, tailscale…)" aria-label="Label {i + 1}" autocomplete="off" />
            <button type="button" class="btn btn-secondary" onclick={() => removeAddress(i)} disabled={addresses.length === 1} aria-label="Remove address {i + 1}">Remove</button>
          </div>
        {/each}
        <button type="button" class="btn btn-secondary" onclick={addAddress} disabled={addresses.length >= MAX}>Add another address</button>
      </fieldset>
      {#if error}<p class="banner tone-down" role="alert">{error}</p>{/if}
      <div class="btn-row end">
        <button type="button" class="btn btn-secondary" onclick={() => finish(null)}>Cancel</button>
        <button class="btn" type="submit" disabled={busy || !id || !user || !keyPath || addrList.length === 0}>{busy ? 'Saving…' : 'Save and continue'}</button>
      </div>
    </form>
  {:else if step === 2}
    <p>Before the app connects, confirm this is really your server. Compare the fingerprint below with the one the server reports itself, by running this <b>on the server</b>:</p>
    <p><code>ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub</code></p>
    {#each Object.entries(scans) as [addr, s] (addr)}
      <div class="add-scan">
        <b>{addr}</b>
        {#if s.state === 'scanning'}<span class="muted small">asking the server for its key…</span>
        {:else if s.state === 'error'}<span class="muted small">no answer: {s.message}</span>
        {:else if s.scan}
          {#if s.scan.known && s.scan.matches_known}<span class="banner tone-ok">Already trusted, and the key matches.</span>
          {:else if s.scan.known}<span class="banner tone-down" role="alert">A DIFFERENT key is already recorded for this address. Do not continue. This can mean the server was reinstalled, or that something is impersonating it.</span>
          {:else}<span class="muted small">New server, not trusted yet.</span>{/if}
          <ul>{#each s.scan.keys as k (k.fingerprint)}<li><span class="add-algo">{k.algorithm}</span> <code>{k.fingerprint}</code></li>{/each}</ul>
        {/if}
      </div>
    {/each}
    {#if mismatch.length === 0 && trustable}
      <label class="field add-confirm"><input type="checkbox" bind:checked={confirmed} /> I compared the fingerprint with the server's own and it matches.</label>
    {/if}
    {#if error}<p class="banner tone-down" role="alert">{error}</p>{/if}
    <div class="btn-row end">
      <button type="button" class="btn btn-secondary" onclick={() => scanAll()}>Scan again</button>
      <button type="button" class="btn btn-secondary" onclick={() => finish(hostId)}>Skip for now</button>
      <button class="btn" type="button" disabled={busy || mismatch.length > 0 || !trustable || (!confirmed && Object.values(scans).some((s) => s.scan && !s.scan.known))} onclick={trust}>{busy ? 'Working…' : 'Trust and continue'}</button>
    </div>
  {:else if step === 3}
    {#if busy && !check}<p class="muted small">Connecting and reading the server (read-only)…</p>{/if}
    {#if check}
      <ul class="add-tests">
        {#each check.tests as t (t.addr)}<li class="flex-row"><span class="dot {t.reachable ? 'tone-ok' : 'tone-down'}" aria-hidden="true"></span><code>{t.addr}</code> <span class="muted small">{t.label}</span> <span class="add-ms">{t.reachable ? `${t.ms ?? 0} ms` : 'no answer'}</span></li>{/each}
      </ul>
      {#if !check.ok}
        <p class="banner tone-down" role="alert">{check.error}</p>
        {#if check.error_kind === 'auth_failed'}
          <p class="muted small">The server did not accept this key. The app can try your other SSH keys, one at a time (it stops at the first that works).</p>
          {#if keyHunt === 'found' && foundKey}
            <p class="banner tone-ok">{foundKey.name} signs in. <button class="btn" type="button" onclick={useFoundKey} disabled={busy}>Use this key</button></p>
          {:else if keyHunt === 'none'}
            <p class="muted small">None of your keys worked. Add the public key to the server, then check again: <code>ssh-copy-id -i {keyPath}.pub {user || 'USER'}@{addrList[0] ?? 'ADDRESS'}</code></p>
          {:else}
            <button type="button" class="btn btn-secondary" onclick={huntKey} disabled={keyHunt === 'looking'}>{keyHunt === 'looking' ? 'Trying keys…' : 'Try my other keys'}</button>
          {/if}
        {/if}
      {:else if check.facts}
        <dl class="add-dl">
          <dt>System</dt><dd>{check.facts.os}, kernel {check.facts.kernel}</dd>
          <dt>Updates waiting</dt><dd>{check.updates.length}</dd>
          <dt>Services</dt><dd>{check.services.length} ({check.services.filter((s) => s.active === 'failed').length} failed)</dd>
          <dt>Listening ports</dt><dd>{check.ports.length}</dd>
          {#if check.containers.length || check.vms.length}<dt>Running</dt><dd>{check.containers.length} containers, {check.vms.length} virtual machines</dd>{/if}
        </dl>
      {/if}
    {/if}
    <div class="btn-row end">
      <button type="button" class="btn btn-secondary" onclick={runCheck} disabled={busy}>Check again</button>
      <button type="button" class="btn btn-secondary" onclick={() => finish(hostId)}>Finish without the daemon</button>
      <button class="btn" type="button" disabled={busy || !check?.ok} onclick={toInstall}>Continue to install</button>
    </div>
  {:else}
    <p>Install the Overseer daemon on <b>{hostId}</b> so it can be updated, restarted and have its services managed from here.</p>
    {#if bundle}<p class="muted small">Install bundle {bundle.version} is ready.</p>{:else}<p class="banner tone-down" role="alert">{bundleProblem}</p>{/if}
    <fieldset class="add-acct">
      <legend>Which account should the daemon run as?</legend>
      <label class="field"><input type="radio" bind:group={acctMode} value="create" /> Create a dedicated service account named
        <input class="add-acctname" bind:value={acctName} disabled={acctMode !== 'create'} maxlength="32" spellcheck="false" aria-label="Service account name" />
        <span class="muted small">(a system account with no login and no home; its group has the same name)</span></label>
      <label class="field"><input type="radio" bind:group={acctMode} value="signin" /> Run as the account the app signs in with{signInUser ? ` (${signInUser})` : ''} <span class="muted small">(nothing is created)</span></label>
      <label class="field"><input type="radio" bind:group={acctMode} value="existing" /> Run as another account that already exists
        <input class="add-acctname" bind:value={acctOther} disabled={acctMode !== 'existing'} maxlength="32" spellcheck="false" aria-label="Existing account name" /></label>
      <label class="field"><input type="radio" bind:group={acctMode} value="keep" /> Keep the account this server already uses <span class="muted small">(for an update; the server's own record decides, and the installer stops if there is none)</span></label>
      <p class="muted small">Nothing is preselected and an account is only created if you choose that. An account that already exists is never changed, and no one is added to any group.</p>
    </fieldset>
    <label class="field">Also allow these users to call the daemon <span class="muted small">(optional; the sign-in account is always allowed)</span>
      <input bind:value={allowUsers} placeholder="alice bob" spellcheck="false" /></label>
    <label class="field">Allow members of these groups <span class="muted small">(optional; existing groups, none are created or changed)</span>
      <input bind:value={allowGroups} placeholder="ops" spellcheck="false" /></label>
    <label class="field add-confirm"><input type="checkbox" bind:checked={installPolicy} /> Install the fleet policy <span class="muted small">(only if the host has no policy yet)</span></label>
    <p class="muted small">What the installer changes: the three programs, two services, and only if you chose to create one, a service account and its group. It opens no network port and touches no firewall, fan controller or VM.</p>
    {#if verified}<p class="banner tone-ok" role="status">{verified}</p>{/if}
    <div class="btn-row end">
      <button type="button" class="btn btn-secondary" onclick={() => finish(hostId)}>{verified ? 'Close' : 'Later'}</button>
      <button class="btn" type="button" disabled={!bundle || !!verified || !!acctProblem} aria-describedby={acctProblem ? 'add-acct-problem' : undefined} onclick={() => (installOpen = true)}>Install the daemon…</button>
    </div>
    {#if acctProblem && !verified}<p class="muted small add-hint" id="add-acct-problem">{acctProblem}</p>{/if}
  {/if}
</dialog>

<SudoDialog open={installOpen} hostId={hostId} title="Install the daemon on {hostId}" runLabel="Install" run={runInstall} ondone={() => (installOpen = false)} oncancel={() => (installOpen = false)}>
  <p>The app will copy the bundle to <code>~/.overseer-install</code> on the server, check its checksums there, and then run the installer with <code>sudo</code>.</p>
</SudoDialog>

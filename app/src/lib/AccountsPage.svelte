<script lang="ts">
  import StoragePanel from './StoragePanel.svelte';
  import { onMount } from 'svelte';
  import { accountAssign, accountDelete, accountSave, accountsBook, sudoCheck } from './api.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';
  import type { Account, AccountBook, Host } from './types.ts';

  let { hosts, onchanged }: { hosts: Host[]; onchanged: () => void } = $props();

  const servers = $derived(hosts.filter((h) => !h.local));

  let book = $state<AccountBook | null>(null);
  let loadError = $state('');
  let notice = $state<{ kind: 'ok' | 'error'; text: string } | null>(null);

  async function load() {
    try {
      book = await accountsBook();
      loadError = '';
    } catch (e) {
      loadError = String(e);
    }
  }
  onMount(load);

  // ---- the account form ----
  type Draft = { id: string | null; label: string; username: string; note: string; password: string; clear: boolean; hadPassword: boolean };
  let draft = $state<Draft | null>(null);
  let saving = $state(false);
  let formError = $state('');
  let formDialog = $state<HTMLDialogElement>();
  // A real modal: the page behind it is inert, Escape closes it, and focus returns to the button that opened it.
  $effect(() => {
    if (draft && formDialog && !formDialog.open) formDialog.showModal();
    else if (!draft && formDialog?.open) formDialog.close();
  });

  const blank = (): Draft => ({ id: null, label: '', username: '', note: '', password: '', clear: false, hadPassword: false });
  const edit = (a: Account): Draft => ({ id: a.id, label: a.label, username: a.username, note: a.note, password: '', clear: false, hadPassword: a.has_password });

  function usedBy(id: string): number {
    return Object.values(book?.assign ?? {}).filter((a) => a.ssh === id || a.sudo === id).length;
  }

  async function save() {
    if (!draft) return;
    saving = true;
    formError = '';
    const pw = draft.password;
    draft.password = ''; // out of the form at once; the backend hands it to the keyring
    try {
      await accountSave({ id: draft.id, label: draft.label, username: draft.username, note: draft.note, password: pw || null, clear_password: draft.clear });
      draft = null;
      await load();
      onchanged();
      notice = { kind: 'ok', text: 'Saved. The password, if you gave one, is in your system keyring.' };
    } catch (e) {
      formError = pw ? `${String(e)} The password was cleared from the form: type it again.` : String(e);
    } finally {
      saving = false;
    }
  }

  let deleting = $state<Account | null>(null);
  async function remove() {
    const a = deleting;
    deleting = null;
    if (!a) return;
    try {
      await accountDelete(a.id);
      await load();
      onchanged();
      notice = { kind: 'ok', text: `Deleted "${a.label}" and forgot its password.` };
    } catch (e) {
      notice = { kind: 'error', text: String(e) };
    }
  }

  // ---- per-server choices ----
  let working = $state<Record<string, boolean>>({});
  let checks = $state<Record<string, { ok: boolean; text: string } | undefined>>({});

  const NONE = '';
  async function choose(host: Host, slot: 'ssh' | 'sudo', value: string) {
    const cur = book?.assign[host.id] ?? {};
    const next = { ssh: cur.ssh ?? null, sudo: cur.sudo ?? null, [slot]: value === NONE ? null : value };
    working[host.id] = true;
    try {
      await accountAssign(host.id, next.ssh, next.sudo);
      checks[host.id] = undefined;
      await load();
      onchanged();
    } catch (e) {
      notice = { kind: 'error', text: String(e) };
    } finally {
      working[host.id] = false;
    }
  }

  async function check(host: Host) {
    working[host.id] = true;
    checks[host.id] = undefined;
    try {
      await sudoCheck(host.id);
      checks[host.id] = { ok: true, text: 'sudo accepted the password.' };
    } catch (e) {
      checks[host.id] = { ok: false, text: String(e) };
    } finally {
      working[host.id] = false;
    }
  }

  const accountOf = (id: string | null | undefined) => book?.accounts.find((a) => a.id === id) ?? null;

  /** What is wrong with a server's choices, in a sentence, or ''. */
  function problem(host: Host): string {
    const a = book?.assign[host.id];
    const sudo = accountOf(a?.sudo);
    if (!sudo) return '';
    if (sudo.username !== host.user) return `sudo asks for ${host.user}'s password, but "${sudo.label}" is for ${sudo.username}.`;
    if (!sudo.has_password) return `"${sudo.label}" has no saved password.`;
    return '';
  }

  // ---- one account for every server ----
  let bulkOpen = $state(false);
  let bulkAccount = $state('');
  let bulkSsh = $state(true);
  let bulkSudo = $state(true);
  const bulkTarget = $derived(accountOf(bulkAccount));
  const bulkChanges = $derived(bulkTarget && bulkSsh ? servers.filter((h) => h.user !== bulkTarget.username) : []);

  async function applyAll() {
    const a = bulkTarget;
    bulkOpen = false;
    if (!a) return;
    try {
      for (const h of servers) {
        const cur = book?.assign[h.id] ?? {};
        await accountAssign(h.id, bulkSsh ? a.id : (cur.ssh ?? null), bulkSudo ? a.id : (cur.sudo ?? null));
      }
      await load();
      onchanged();
      notice = { kind: 'ok', text: `"${a.label}" is now used for ${servers.length} server${servers.length === 1 ? '' : 's'}.` };
    } catch (e) {
      notice = { kind: 'error', text: String(e) };
    }
  }
</script>

<div class="acct-page">
  <header>
    <div>
      <h2 class="acct-h2">Accounts</h2>
      <p class="acct-lead">Keep the user name and sudo password for your servers once, then pick which account each server uses. Passwords are kept in your computer's keyring, never in a file, and are only ever sent to <code>sudo</code> on the server.</p>
    </div>
  </header>

  {#if loadError}<p class="banner acct-banner tone-down" role="alert">{loadError}</p>{/if}
  {#if book && !book.vault_ok}
    <p class="banner acct-banner tone-warn" role="alert"><b>No keyring.</b> {book.vault_message} You can still keep accounts without passwords and type the sudo password when asked.</p>
  {/if}
  {#if notice}<p class="banner acct-banner {notice.kind === 'ok' ? 'tone-ok' : 'tone-down'}" role="status">{notice.text}</p>{/if}

  <section aria-labelledby="acc-h">
    <div class="acct-sec-head">
      <h3 class="eyebrow" id="acc-h">Accounts <span class="badge badge-count">{book?.accounts.length ?? 0}</span></h3>
      <button class="btn" onclick={() => (draft = blank())} disabled={!book}>Add account</button>
    </div>
    {#if !book}
      <p class="muted">Loading…</p>
    {:else if book.accounts.length === 0}
      <div class="dashed acct-empty">
        <p><b>No accounts yet.</b> Add the account you sign in to your servers with. If one account works everywhere, add it once and use it for all servers.</p>
        <button class="btn" onclick={() => (draft = blank())}>Add your first account</button>
      </div>
    {:else}
      <ul class="acct-accounts">
        {#each book.accounts as a (a.id)}
          <li>
            <div class="flex-col">
              <b>{a.label}</b>
              <span class="muted">signs in as <code>{a.username}</code>{a.note ? ` · ${a.note}` : ''}</span>
            </div>
            <span class="badge" class:tone-ok={a.has_password}>{a.has_password ? 'Password saved' : 'No password'}</span>
            <span class="muted acct-used">{usedBy(a.id) ? `${usedBy(a.id)} server${usedBy(a.id) === 1 ? '' : 's'}` : 'Not used'}</span>
            <div class="acct-row-actions">
              <button class="btn btn-secondary" onclick={() => (draft = edit(a))}>Edit</button>
              <button class="btn btn-secondary btn-danger" onclick={() => (deleting = a)}>Delete</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <section aria-labelledby="srv-h">
    <div class="acct-sec-head">
      <h3 class="eyebrow" id="srv-h">Servers <span class="badge badge-count">{servers.length}</span></h3>
      <button class="btn btn-secondary" onclick={() => { bulkAccount = book?.accounts[0]?.id ?? ''; bulkOpen = true; }} disabled={!book?.accounts.length || !servers.length}>Use one account for all…</button>
    </div>
    <p class="muted small">"Signs in as" sets the user name the app connects with (it still uses your SSH key). "sudo password" is whose password <code>sudo</code> gets for installing and updating the daemon. They must be the same user.</p>
    {#if servers.length === 0}
      <p class="muted">No servers to assign accounts to.</p>
    {:else}
      <div class="acct-table" role="table" aria-label="Account for each server">
        <div class="acct-trow acct-head" role="row">
          <span role="columnheader">Server</span><span role="columnheader">Signs in as</span><span role="columnheader">sudo password</span><span role="columnheader"><span class="sr">Actions</span></span>
        </div>
        {#each servers as h (h.id)}
          {@const a = book?.assign[h.id]}
          {@const msg = problem(h)}
          <div class="acct-trow" role="row">
            <span class="flex-col" role="cell"><b>{h.name}</b><span class="muted small">now <code>{h.user}</code>{h.login_account ? ` (from "${h.login_account}")` : ' (connection setting)'}</span></span>
            <span role="cell">
              <select aria-label="Account to sign in as on {h.name}" value={a?.ssh ?? NONE} disabled={!book || working[h.id]} onchange={(e) => choose(h, 'ssh', e.currentTarget.value)}>
                <option value={NONE}>Connection setting ({h.login_account ? 'none' : h.user})</option>
                {#each book?.accounts ?? [] as acc (acc.id)}<option value={acc.id}>{acc.label} ({acc.username})</option>{/each}
              </select>
            </span>
            <span role="cell">
              <select aria-label="Account whose password sudo uses on {h.name}" value={a?.sudo ?? NONE} disabled={!book || working[h.id]} onchange={(e) => choose(h, 'sudo', e.currentTarget.value)}>
                <option value={NONE}>Ask each time</option>
                {#each book?.accounts ?? [] as acc (acc.id)}<option value={acc.id}>{acc.label} ({acc.username}){acc.has_password ? '' : ' – no password'}</option>{/each}
              </select>
            </span>
            <span role="cell"><button class="btn btn-secondary" disabled={!a?.sudo || !!msg || working[h.id]} onclick={() => check(h)} title="Ask the server whether sudo accepts the saved password. Changes nothing.">{working[h.id] ? 'Working…' : 'Check sudo'}</button></span>
            {#if msg}<p class="acct-cell-note tone-warn" role="alert">{msg}</p>{/if}
            {#if checks[h.id]}<p class="acct-cell-note {checks[h.id]?.ok ? 'tone-ok' : 'tone-down'}" role="status">{checks[h.id]?.text}</p>{/if}
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <StoragePanel {hosts} />
</div>

{#if draft}
  <dialog class="dialog acct-modal" bind:this={formDialog} aria-labelledby="draft-h" oncancel={(e) => { e.preventDefault(); if (!saving) draft = null; }} onclose={() => (draft = null)}>
    <form onsubmit={(e) => { e.preventDefault(); void save(); }}>
      <h3 class="dialog-title" id="draft-h">{draft.id ? 'Edit account' : 'Add account'}</h3>
      <label class="field">Label<input bind:value={draft.label} placeholder="A name for this account" maxlength="40" required autocomplete="off" /></label>
      <label class="field">User name<input bind:value={draft.username} placeholder="The login name on the servers" required autocomplete="off" spellcheck="false" /></label>
      <label class="field">
        sudo password
        <input type="password" bind:value={draft.password} autocomplete="new-password" spellcheck="false" placeholder={draft.hadPassword ? 'Leave empty to keep the saved password' : 'Optional'} disabled={draft.clear} />
      </label>
      {#if draft.hadPassword}<label class="field-check"><input type="checkbox" bind:checked={draft.clear} /> Forget the saved password</label>{/if}
      <label class="field">Note<input bind:value={draft.note} placeholder="Optional" maxlength="120" autocomplete="off" /></label>
      <p class="muted small">The password goes to your system keyring. It is not written to any file or log, and this window never gets it back.</p>
      {#if draft.id && usedBy(draft.id) && accountOf(draft.id)?.username !== draft.username.trim()}
        <p class="banner acct-banner tone-warn">Changing the user name changes who the app signs in as on the {usedBy(draft.id)} server{usedBy(draft.id) === 1 ? '' : 's'} that use this account.</p>
      {/if}
      {#if formError}<p class="banner acct-banner tone-down" role="alert">{formError}</p>{/if}
      <div class="btn-row end">
        <button type="button" class="btn btn-secondary" onclick={() => (draft = null)} disabled={saving}>Cancel</button>
        <button class="btn" type="submit" disabled={saving || !draft.label.trim() || !draft.username.trim()}>{saving ? 'Saving…' : 'Save'}</button>
      </div>
    </form>
  </dialog>
{/if}

<ConfirmDialog open={!!deleting} title="Delete this account?" confirmLabel="Delete" danger onconfirm={remove} oncancel={() => (deleting = null)}>
  {#if deleting}
    <p><b>{deleting.label}</b> and its saved password will be removed from the keyring.</p>
    {#if usedBy(deleting.id)}<p>{usedBy(deleting.id)} server{usedBy(deleting.id) === 1 ? '' : 's'} use it; they go back to their connection setting and to asking for the sudo password. Nothing changes on the servers.</p>{/if}
  {/if}
</ConfirmDialog>

<ConfirmDialog open={bulkOpen} title="Use one account for all servers" confirmLabel="Apply to {servers.length} server{servers.length === 1 ? '' : 's'}" onconfirm={applyAll} oncancel={() => (bulkOpen = false)}>
  <label class="field">Account
    <select bind:value={bulkAccount}>{#each book?.accounts ?? [] as acc (acc.id)}<option value={acc.id}>{acc.label} ({acc.username})</option>{/each}</select>
  </label>
  <label class="field-check"><input type="checkbox" bind:checked={bulkSsh} /> Sign in as this account's user</label>
  <label class="field-check"><input type="checkbox" bind:checked={bulkSudo} /> Use its password for sudo</label>
  {#if bulkChanges.length}
    <p class="acct-warnline">This changes the user the app signs in as on {bulkChanges.length} server{bulkChanges.length === 1 ? '' : 's'} ({bulkChanges.slice(0, 4).map((h) => h.name).join(', ')}{bulkChanges.length > 4 ? '…' : ''}). Your SSH key must be allowed for <code>{bulkTarget?.username}</code> there.</p>
  {/if}
  {#if bulkTarget && bulkSudo && !bulkTarget.has_password}<p class="acct-warnline">This account has no saved password yet, so sudo will still ask.</p>{/if}
</ConfirmDialog>

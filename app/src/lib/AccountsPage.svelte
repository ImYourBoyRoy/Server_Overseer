<script lang="ts">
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
      formError = String(e);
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

<div class="page">
  <header class="top">
    <div>
      <h2>Accounts</h2>
      <p class="lead">Keep the user name and sudo password for your servers once, then pick which account each server uses. Passwords are kept in your computer's keyring, never in a file, and are only ever sent to <code>sudo</code> on the server.</p>
    </div>
  </header>

  {#if loadError}<p class="banner err" role="alert">{loadError}</p>{/if}
  {#if book && !book.vault_ok}
    <p class="banner warn" role="alert"><b>No keyring.</b> {book.vault_message} You can still keep accounts without passwords and type the sudo password when asked.</p>
  {/if}
  {#if notice}<p class="banner {notice.kind === 'ok' ? 'good' : 'err'}" role="status">{notice.text}</p>{/if}

  <section aria-labelledby="acc-h">
    <div class="sec-head">
      <h3 id="acc-h">Accounts <span class="count">{book?.accounts.length ?? 0}</span></h3>
      <button onclick={() => (draft = blank())} disabled={!book}>Add account</button>
    </div>
    {#if !book}
      <p class="muted">Loading…</p>
    {:else if book.accounts.length === 0}
      <div class="empty">
        <p><b>No accounts yet.</b> Add the account you sign in to your servers with. If one account works everywhere, add it once and use it for all servers.</p>
        <button onclick={() => (draft = blank())}>Add your first account</button>
      </div>
    {:else}
      <ul class="accounts">
        {#each book.accounts as a (a.id)}
          <li>
            <div class="who">
              <b>{a.label}</b>
              <span class="muted">signs in as <code>{a.username}</code>{a.note ? ` · ${a.note}` : ''}</span>
            </div>
            <span class="chip" class:on={a.has_password}>{a.has_password ? 'Password saved' : 'No password'}</span>
            <span class="muted used">{usedBy(a.id) ? `${usedBy(a.id)} server${usedBy(a.id) === 1 ? '' : 's'}` : 'Not used'}</span>
            <div class="row-actions">
              <button class="secondary" onclick={() => (draft = edit(a))}>Edit</button>
              <button class="secondary danger" onclick={() => (deleting = a)}>Delete</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
  </section>

  <section aria-labelledby="srv-h">
    <div class="sec-head">
      <h3 id="srv-h">Servers <span class="count">{servers.length}</span></h3>
      <button class="secondary" onclick={() => { bulkAccount = book?.accounts[0]?.id ?? ''; bulkOpen = true; }} disabled={!book?.accounts.length || !servers.length}>Use one account for all…</button>
    </div>
    <p class="muted small">"Signs in as" sets the user name the app connects with (it still uses your SSH key). "sudo password" is whose password <code>sudo</code> gets for installing and updating the daemon. They must be the same user.</p>
    {#if servers.length === 0}
      <p class="muted">No servers to assign accounts to.</p>
    {:else}
      <div class="table" role="table" aria-label="Account for each server">
        <div class="trow head" role="row">
          <span role="columnheader">Server</span><span role="columnheader">Signs in as</span><span role="columnheader">sudo password</span><span role="columnheader"></span>
        </div>
        {#each servers as h (h.id)}
          {@const a = book?.assign[h.id]}
          {@const msg = problem(h)}
          <div class="trow" role="row">
            <span class="server" role="cell"><b>{h.name}</b><span class="muted small">now <code>{h.user}</code>{h.login_account ? ` (from "${h.login_account}")` : ' (connection setting)'}</span></span>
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
            <span class="test" role="cell"><button class="secondary" disabled={!a?.sudo || !!msg || working[h.id]} onclick={() => check(h)} title="Ask the server whether sudo accepts the saved password. Changes nothing.">{working[h.id] ? 'Working…' : 'Check sudo'}</button></span>
            {#if msg}<p class="cell-note warn" role="alert">{msg}</p>{/if}
            {#if checks[h.id]}<p class="cell-note {checks[h.id]?.ok ? 'good' : 'err'}" role="status">{checks[h.id]?.text}</p>{/if}
          </div>
        {/each}
      </div>
    {/if}
  </section>
</div>

{#if draft}
  <dialog open class="modal" aria-labelledby="draft-h">
    <form onsubmit={(e) => { e.preventDefault(); void save(); }}>
      <h3 id="draft-h">{draft.id ? 'Edit account' : 'Add account'}</h3>
      <label>Label<input bind:value={draft.label} placeholder="A name for this account" maxlength="40" required autocomplete="off" /></label>
      <label>User name<input bind:value={draft.username} placeholder="The login name on the servers" required autocomplete="off" spellcheck="false" /></label>
      <label>
        sudo password
        <input type="password" bind:value={draft.password} autocomplete="new-password" spellcheck="false" placeholder={draft.hadPassword ? 'Leave empty to keep the saved password' : 'Optional'} disabled={draft.clear} />
      </label>
      {#if draft.hadPassword}<label class="check"><input type="checkbox" bind:checked={draft.clear} /> Forget the saved password</label>{/if}
      <label>Note<input bind:value={draft.note} placeholder="Optional" maxlength="120" autocomplete="off" /></label>
      <p class="muted small">The password goes to your system keyring. It is not written to any file or log, and this window never gets it back.</p>
      {#if draft.id && usedBy(draft.id) && accountOf(draft.id)?.username !== draft.username.trim()}
        <p class="banner warn">Changing the user name changes who the app signs in as on the {usedBy(draft.id)} server{usedBy(draft.id) === 1 ? '' : 's'} that use this account.</p>
      {/if}
      {#if formError}<p class="banner err" role="alert">{formError}</p>{/if}
      <div class="buttons">
        <button type="button" class="secondary" onclick={() => (draft = null)} disabled={saving}>Cancel</button>
        <button type="submit" disabled={saving || !draft.label.trim() || !draft.username.trim()}>{saving ? 'Saving…' : 'Save'}</button>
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
  <label class="plain">Account
    <select bind:value={bulkAccount}>{#each book?.accounts ?? [] as acc (acc.id)}<option value={acc.id}>{acc.label} ({acc.username})</option>{/each}</select>
  </label>
  <label class="check"><input type="checkbox" bind:checked={bulkSsh} /> Sign in as this account's user</label>
  <label class="check"><input type="checkbox" bind:checked={bulkSudo} /> Use its password for sudo</label>
  {#if bulkChanges.length}
    <p class="warnline">This changes the user the app signs in as on {bulkChanges.length} server{bulkChanges.length === 1 ? '' : 's'} ({bulkChanges.slice(0, 4).map((h) => h.name).join(', ')}{bulkChanges.length > 4 ? '…' : ''}). Your SSH key must be allowed for <code>{bulkTarget?.username}</code> there.</p>
  {/if}
  {#if bulkTarget && bulkSudo && !bulkTarget.has_password}<p class="warnline">This account has no saved password yet, so sudo will still ask.</p>{/if}
</ConfirmDialog>

<style>
  .page {
    padding: 1.2rem 1.4rem 2rem;
    overflow-y: auto;
    height: 100%;
    display: flex;
    flex-direction: column;
    gap: 1.4rem;
  }
  h2 {
    margin: 0 0 0.25rem;
    font-size: 1.3rem;
  }
  .lead {
    margin: 0;
    color: var(--muted);
    max-width: 46rem;
  }
  h3 {
    margin: 0;
    font-size: 0.82rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .count {
    margin-left: 0.4rem;
    padding: 0 0.45rem;
    border-radius: 999px;
    background: var(--surface-2);
    font-size: 0.75rem;
  }
  .sec-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    margin-bottom: 0.7rem;
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 0.84rem;
  }
  .banner {
    margin: 0;
    padding: 0.55rem 0.8rem;
    border-radius: 8px;
    font-size: 0.9rem;
  }
  .banner.err {
    background: var(--down-bg);
    color: var(--down);
  }
  .banner.warn {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .banner.good {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .empty {
    border: 1px dashed var(--border);
    border-radius: var(--radius);
    padding: 1rem 1.1rem;
    display: flex;
    flex-direction: column;
    gap: 0.6rem;
    align-items: flex-start;
  }
  .empty p {
    margin: 0;
  }
  .accounts {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .accounts li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto auto;
    align-items: center;
    gap: 0.9rem;
    padding: 0.65rem 0.9rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .who {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .chip {
    padding: 0.1rem 0.6rem;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-size: 0.8rem;
    font-weight: 600;
    white-space: nowrap;
  }
  .chip.on {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .used {
    font-size: 0.84rem;
    white-space: nowrap;
  }
  .row-actions {
    display: flex;
    gap: 0.4rem;
  }
  .table {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .trow {
    display: grid;
    grid-template-columns: minmax(8rem, 1.1fr) minmax(10rem, 1.2fr) minmax(10rem, 1.2fr) auto;
    gap: 0.8rem;
    align-items: center;
    padding: 0.6rem 0.9rem;
    border-bottom: 1px solid var(--border);
  }
  .trow:last-child {
    border-bottom: 0;
  }
  .trow.head {
    color: var(--muted);
    font-size: 0.78rem;
    font-weight: 600;
    letter-spacing: 0.05em;
    text-transform: uppercase;
  }
  .server {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .cell-note {
    grid-column: 1 / -1;
    margin: 0;
    font-size: 0.86rem;
  }
  .cell-note.warn {
    color: var(--restart);
  }
  .cell-note.good {
    color: var(--ok);
  }
  .cell-note.err {
    color: var(--down);
  }
  select,
  input:not([type='checkbox']) {
    width: 100%;
    padding: 0.4rem 0.55rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    font-size: 0.9rem;
  }
  button {
    padding: 0.4rem 0.9rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  button.secondary {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  button.secondary:hover:not(:disabled) {
    border-color: var(--accent);
  }
  button.danger:hover:not(:disabled) {
    border-color: var(--down);
    color: var(--down);
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .modal {
    position: fixed;
    inset: 0;
    margin: auto;
    z-index: 20;
    width: min(30rem, 94vw);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    padding: 1.2rem 1.3rem;
    box-shadow: 0 0 0 100vmax rgb(0 0 0 / 50%), 0 12px 40px rgb(0 0 0 / 35%);
  }
  .modal h3 {
    margin-bottom: 0.8rem;
    font-size: 1rem;
    text-transform: none;
    letter-spacing: 0;
    color: var(--text);
  }
  .modal label,
  label.plain {
    display: block;
    margin-bottom: 0.7rem;
    font-size: 0.9rem;
  }
  .modal label input:not([type='checkbox']),
  label.plain select {
    margin-top: 0.25rem;
  }
  label.check {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    margin-bottom: 0.5rem;
    font-size: 0.9rem;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
    gap: 0.6rem;
    margin-top: 1rem;
  }
  .warnline {
    color: var(--restart);
    font-size: 0.88rem;
  }
  @media (max-width: 900px) {
    .accounts li {
      grid-template-columns: 1fr auto;
    }
    .trow {
      grid-template-columns: 1fr 1fr;
    }
    .trow.head {
      display: none;
    }
  }
</style>

<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { accessProblem, accountSwitchText, accountText, parseNames, validAccountName } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import type { AccountInfo, AccountSpec } from './types.ts';

  // Created fresh each time it is opened, so its state starts clean.
  let { view, account: initial, onclose }: { view: HostDaemon; account: AccountInfo; onclose: () => void } = $props();

  // The window's own copy: it starts from the account the host reported and follows what is saved here.
  let account = $state<AccountInfo>(untrack(() => initial));
  let dialog = $state<HTMLDialogElement>();
  let usersText = $state(untrack(() => account.allowed_users.join(', ')));
  let groupsText = $state(untrack(() => account.allowed_groups.join(', ')));
  let mode = $state<'existing' | 'create' | ''>('');
  let existing = $state('');
  let created = $state('overseer');
  let confirming = $state(false);
  let busy = $state(false);
  let accessMsg = $state('');
  let accessOk = $state(false);
  let switchMsg = $state('');

  const users = $derived(parseNames(usersText));
  const groups = $derived(parseNames(groupsText));
  const accessBad = $derived(accessProblem(users, groups));
  const accessSame = $derived(users.join() === account.allowed_users.join() && groups.join() === account.allowed_groups.join());
  const spec = $derived<AccountSpec | null>(
    mode === 'existing' && validAccountName(existing.trim()) ? { mode, user: existing.trim() } : mode === 'create' && validAccountName(created.trim()) ? { mode, name: created.trim() } : null,
  );
  const same = $derived(spec?.mode === 'existing' && spec.user === account.user);
  const sentence = $derived(spec ? accountSwitchText(spec, account) : null);
  const now = $derived(accountText(account));

  onMount(() => dialog?.showModal());

  async function saveAccess() {
    busy = true;
    accessMsg = '';
    const r = await view.saveAccess(users, groups);
    busy = false;
    accessOk = r.ok;
    accessMsg = r.ok ? 'Saved. It applies to the next connection.' : r.error;
    if (r.ok) account = { ...account, allowed_users: users, allowed_groups: groups };
  }

  async function doSwitch() {
    if (!spec) return;
    busy = true;
    switchMsg = '';
    const r = await view.switchAccount(spec);
    busy = false;
    if (r.ok) {
      switchMsg = `The daemon restarts as ${r.user} in ${r.seconds} s. This window reconnects by itself; if it does not come back under that account, the change is undone.`;
      confirming = false;
    } else {
      switchMsg = r.error;
      confirming = false;
    }
  }
</script>

<dialog class="dialog dialog-lg" bind:this={dialog} onclose={onclose} aria-labelledby="acctd-title">
  <h3 class="dialog-title" id="acctd-title">User and group on {view.status?.host ?? 'this server'}</h3>
  {#if now}
    <p class="muted text-md">Runs as {now.who}. {now.origin}.</p>
  {/if}
  {#if account.note}<p class="banner tone-warn" role="status">{account.note}</p>{/if}

  <fieldset>
    <legend>Who may use the daemon</legend>
    <p class="muted text-md">Root always may. Names are separated by commas or spaces. Nobody is added to any group and nothing is created: the names must already exist on the server.</p>
    <label class="field">Users<input bind:value={usersText} autocomplete="off" spellcheck="false" placeholder="alice, bob" /></label>
    <label class="field">Groups<input bind:value={groupsText} autocomplete="off" spellcheck="false" placeholder="ops" /></label>
    {#if accessBad}<p class="banner tone-down" role="alert">{accessBad}</p>{/if}
    {#if accessMsg}<p class="banner {accessOk ? 'tone-ok' : 'tone-down'}" role="status">{accessMsg}</p>{/if}
    <div class="btn-row end"><button class="btn" disabled={busy || !!accessBad || accessSame} onclick={saveAccess}>Save who may use it</button></div>
  </fieldset>

  <fieldset>
    <legend>The account it runs as</legend>
    {#if account.previous}<p class="muted text-md">Before: {account.previous.user}. It is still on the server and Overseer does not remove it.</p>{/if}
    <label class="field-check"><input type="radio" name="acctd-mode" value="existing" bind:group={mode} onchange={() => (confirming = false)} />An account that already exists (not modified)</label>
    {#if mode === 'existing'}<label class="field">Account name<input bind:value={existing} autocomplete="off" spellcheck="false" /></label>{/if}
    <label class="field-check"><input type="radio" name="acctd-mode" value="create" bind:group={mode} onchange={() => (confirming = false)} />A new dedicated account and group</label>
    {#if mode === 'create'}<label class="field">New account name<input bind:value={created} autocomplete="off" spellcheck="false" /></label>{/if}
    {#if mode && !spec}<p class="muted text-md">Use letters, digits, dots, dashes or underscores, starting with a letter or underscore. Not root.</p>{/if}
    {#if same}<p class="banner tone-warn" role="status">The daemon already runs as {account.user}.</p>{/if}
    {#if confirming && sentence}
      <div class="banner tone-warn" role="alert"><b>{sentence.title}?</b> {sentence.body}</div>
    {/if}
    {#if switchMsg}<p class="banner tone-warn" role="status">{switchMsg}</p>{/if}
    <div class="btn-row end">
      {#if confirming}
        <button class="btn btn-secondary" onclick={() => (confirming = false)} disabled={busy}>Back</button>
        <button class="btn btn-danger" onclick={doSwitch} disabled={busy}>Switch now</button>
      {:else}
        <button class="btn" disabled={!spec || same || busy} onclick={() => (confirming = true)}>Switch account…</button>
      {/if}
    </div>
  </fieldset>

  <div class="btn-row end"><button class="btn btn-secondary" onclick={() => dialog?.close()}>Close</button></div>
</dialog>

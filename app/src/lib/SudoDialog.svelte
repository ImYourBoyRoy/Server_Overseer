<script lang="ts">
  import { accountsBook, onInstallProgress } from './api.ts';
  import type { Snippet } from 'svelte';

  // A dialog that runs one privileged job on a host and shows the live log. When the server has a sudo account
  // with a password saved in the system keyring, that is used and nothing is typed: `run(null)` asks the backend
  // to take it from the keyring, and it never comes to this window. Otherwise (or when the person prefers) it asks
  // for the password and clears it the moment the job starts; it is never kept in app state afterwards.
  let {
    open,
    hostId,
    title,
    runLabel,
    run,
    ondone,
    oncancel,
    children,
  }: {
    open: boolean;
    hostId: string;
    title: string;
    runLabel: string;
    /** `null` means: use the saved password from the keyring. */
    run: (password: string | null) => Promise<void>;
    ondone: () => void;
    oncancel: () => void;
    children?: Snippet;
  } = $props();

  const uid = $props.id();
  /** The progress box keeps the newest lines only. */
  const MAX_LINES = 2000;
  let dialog = $state<HTMLDialogElement>();
  let password = $state('');
  let lines = $state<string[]>([]);
  let phase = $state<'ready' | 'running' | 'ok' | 'failed'>('ready');
  let error = $state('');
  let logEl = $state<HTMLTextAreaElement>();
  /** The saved sudo account for this server, when it has a password in the keyring. */
  let saved = $state<{ label: string; username: string } | null>(null);
  let useSaved = $state(false);
  let ranSaved = $state(false);

  // Look up (without touching the keyring) whether this server has a saved sudo password, each time it opens.
  $effect(() => {
    if (!open || !hostId) return;
    let live = true;
    accountsBook()
      .then((book) => {
        if (!live) return;
        const id = book.assign[hostId]?.sudo;
        const acct = id ? book.accounts.find((a) => a.id === id) : undefined;
        saved = book.vault_ok && acct?.has_password ? { label: acct.label, username: acct.username } : null;
        useSaved = saved !== null;
      })
      .catch(() => {
        if (live) saved = null;
      });
    return () => {
      live = false;
    };
  });

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  $effect(() => {
    let stop: (() => void) | undefined;
    let cancelled = false;
    void onInstallProgress((p) => {
      if (p.host === hostId) lines = [...lines, p.line].slice(-MAX_LINES);
    }).then((u) => (cancelled ? u() : (stop = u)));
    return () => {
      cancelled = true;
      stop?.();
    };
  });

  $effect(() => {
    void lines.length;
    if (logEl) logEl.scrollTop = logEl.scrollHeight;
  });

  async function start() {
    const pw = useSaved && saved ? null : password;
    password = ''; // gone from the form the instant the job starts
    ranSaved = pw === null;
    phase = 'running';
    error = '';
    lines = [];
    try {
      await run(pw);
      phase = 'ok';
    } catch (e) {
      phase = 'failed';
      error = String(e);
    }
  }

  /** After the saved password failed: let the person type it instead, without closing the dialog. */
  function typeInstead() {
    useSaved = false;
    phase = 'ready';
    error = '';
    lines = [];
  }

  function close() {
    password = '';
    const finished = phase === 'ok';
    phase = 'ready';
    lines = [];
    error = '';
    if (finished) ondone();
    else oncancel();
  }
</script>

<!-- Escape does not close it while the job runs: the job would carry on with nobody watching, and the next opening would show its old result. -->
<dialog class="dialog sudo-dialog" bind:this={dialog} oncancel={(e) => { if (phase === 'running') e.preventDefault(); }} onclose={() => open && close()} aria-labelledby="sudo-title-{uid}">
  <h3 class="dialog-title" id="sudo-title-{uid}">{title}</h3>
  {#if children && phase === 'ready'}<div class="sudo-body">{@render children()}</div>{/if}

  {#if phase === 'ready' && useSaved && saved}
    <form onsubmit={(e) => { e.preventDefault(); void start(); }}>
      <p class="sudo-saved">Uses the saved sudo password of <b>{saved.label}</b> ({saved.username}) from your system keyring. Nothing to type.</p>
      <p class="muted small">It goes from the keyring to <code>sudo</code> on the server, over SSH, and never comes to this window.</p>
      <div class="btn-row end">
        <button type="button" class="btn-link" onclick={() => (useSaved = false)}>Type a password instead</button>
        <button type="button" class="btn btn-secondary" onclick={close}>Cancel</button>
        <button class="btn" type="submit">{runLabel}</button>
      </div>
    </form>
  {:else if phase === 'ready'}
    <form onsubmit={(e) => { e.preventDefault(); if (password) void start(); }}>
      <label class="field field-flush">
        Sudo password for the account the app signs in with
        <input type="password" bind:value={password} autocomplete="off" spellcheck="false" />
      </label>
      <p class="muted small">It is sent only to <code>sudo</code> on the server, over SSH, as the very first thing. It is not saved, not logged, and cleared from this form as soon as you press the button.</p>
      <div class="btn-row end">
        {#if saved}<button type="button" class="btn-link" onclick={() => (useSaved = true)}>Use the saved password</button>{/if}
        <button type="button" class="btn btn-secondary" onclick={close}>Cancel</button>
        <button class="btn" type="submit" disabled={!password}>{runLabel}</button>
      </div>
    </form>
  {:else}
    <textarea class="sudo-log" bind:this={logEl} readonly spellcheck="false" aria-label="Progress" value={lines.join('\n') || 'Starting…'}></textarea>
    {#if phase === 'failed'}<p class="banner tone-down" role="alert">{error}</p>{/if}
    {#if phase === 'ok'}<p class="banner tone-ok" role="status">Done.</p>{/if}
    <div class="btn-row end">
      {#if phase === 'failed' && ranSaved}<button type="button" class="btn btn-secondary" onclick={typeInstead}>Type the password instead</button>{/if}
      <button class="btn" type="button" onclick={close} disabled={phase === 'running'}>{phase === 'running' ? 'Working…' : 'Close'}</button>
    </div>
  {/if}
</dialog>

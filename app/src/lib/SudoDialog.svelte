<script lang="ts">
  import { onInstallProgress } from './api.ts';
  import type { Snippet } from 'svelte';

  // A dialog that runs one privileged job on a host: asks for the sudo password, shows the live log, and
  // clears the password the moment the job is started. The password is never kept in app state afterwards.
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
    run: (password: string) => Promise<void>;
    ondone: () => void;
    oncancel: () => void;
    children?: Snippet;
  } = $props();

  let dialog = $state<HTMLDialogElement>();
  let password = $state('');
  let lines = $state<string[]>([]);
  let phase = $state<'ready' | 'running' | 'ok' | 'failed'>('ready');
  let error = $state('');
  let logEl = $state<HTMLTextAreaElement>();

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  $effect(() => {
    let stop: (() => void) | undefined;
    let cancelled = false;
    void onInstallProgress((p) => {
      if (p.host === hostId) lines = [...lines, p.line];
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
    const pw = password;
    password = ''; // gone from the form the instant the job starts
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

<dialog bind:this={dialog} onclose={() => open && close()} aria-labelledby="sudo-title">
  <h3 id="sudo-title">{title}</h3>
  {#if children && phase === 'ready'}<div class="body">{@render children()}</div>{/if}

  {#if phase === 'ready'}
    <form onsubmit={(e) => { e.preventDefault(); if (password) void start(); }}>
      <label>
        Sudo password for the account the app signs in with
        <input type="password" bind:value={password} autocomplete="off" spellcheck="false" />
      </label>
      <p class="muted">It is sent only to <code>sudo</code> on the server, over SSH, as the very first thing. It is not saved, not logged, and cleared from this form as soon as you press the button.</p>
      <div class="buttons">
        <button type="button" class="secondary" onclick={close}>Cancel</button>
        <button type="submit" disabled={!password}>{runLabel}</button>
      </div>
    </form>
  {:else}
    <textarea class="log" bind:this={logEl} readonly spellcheck="false" aria-label="Progress" value={lines.join('\n') || 'Starting…'}></textarea>
    {#if phase === 'failed'}<p class="err" role="alert">{error}</p>{/if}
    {#if phase === 'ok'}<p class="okmsg" role="status">Done.</p>{/if}
    <div class="buttons">
      <button type="button" onclick={close} disabled={phase === 'running'}>{phase === 'running' ? 'Working…' : phase === 'ok' ? 'Close' : 'Close'}</button>
    </div>
  {/if}
</dialog>

<style>
  dialog {
    width: min(40rem, 94vw);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--text);
    padding: 1.2rem 1.3rem;
    box-shadow: 0 12px 40px rgb(0 0 0 / 35%);
  }
  dialog::backdrop {
    background: rgb(0 0 0 / 50%);
  }
  h3 {
    margin: 0 0 0.6rem;
  }
  .body :global(p) {
    margin: 0.4rem 0;
  }
  label {
    display: block;
    font-size: 0.9rem;
  }
  input {
    display: block;
    width: 100%;
    margin-top: 0.3rem;
    padding: 0.45rem 0.6rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }
  .muted {
    color: var(--muted);
    font-size: 0.84rem;
  }
  .buttons {
    display: flex;
    justify-content: flex-end;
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
  .log {
    width: 100%;
    height: 16rem;
    resize: vertical;
    padding: 0.6rem 0.7rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font-family: var(--mono);
    font-size: 0.8rem;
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
</style>

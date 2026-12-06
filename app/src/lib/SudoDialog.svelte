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

  const uid = $props.id();
  /** The progress box keeps the newest lines only. */
  const MAX_LINES = 2000;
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

<!-- Escape does not close it while the job runs: the job would carry on with nobody watching, and the next opening would show its old result. -->
<dialog class="dialog sudo-dialog" bind:this={dialog} oncancel={(e) => { if (phase === 'running') e.preventDefault(); }} onclose={() => open && close()} aria-labelledby="sudo-title-{uid}">
  <h3 class="dialog-title" id="sudo-title-{uid}">{title}</h3>
  {#if children && phase === 'ready'}<div class="sudo-body">{@render children()}</div>{/if}

  {#if phase === 'ready'}
    <form onsubmit={(e) => { e.preventDefault(); if (password) void start(); }}>
      <label class="field field-flush">
        Sudo password for the account the app signs in with
        <input type="password" bind:value={password} autocomplete="off" spellcheck="false" />
      </label>
      <p class="muted small">It is sent only to <code>sudo</code> on the server, over SSH, as the very first thing. It is not saved, not logged, and cleared from this form as soon as you press the button.</p>
      <div class="btn-row end">
        <button type="button" class="btn btn-secondary" onclick={close}>Cancel</button>
        <button class="btn" type="submit" disabled={!password}>{runLabel}</button>
      </div>
    </form>
  {:else}
    <textarea class="sudo-log" bind:this={logEl} readonly spellcheck="false" aria-label="Progress" value={lines.join('\n') || 'Starting…'}></textarea>
    {#if phase === 'failed'}<p class="banner tone-down" role="alert">{error}</p>{/if}
    {#if phase === 'ok'}<p class="banner tone-ok" role="status">Done.</p>{/if}
    <div class="btn-row end">
      <button class="btn" type="button" onclick={close} disabled={phase === 'running'}>{phase === 'running' ? 'Working…' : 'Close'}</button>
    </div>
  {/if}
</dialog>

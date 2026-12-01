<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    open,
    title,
    confirmLabel,
    danger = false,
    typeToConfirm = '',
    blockedReason = '',
    onconfirm,
    oncancel,
    children,
  }: {
    open: boolean;
    title: string;
    confirmLabel: string;
    danger?: boolean;
    typeToConfirm?: string;
    blockedReason?: string;
    onconfirm: () => void;
    oncancel: () => void;
    children: Snippet;
  } = $props();

  let dialog = $state<HTMLDialogElement>();
  let typed = $state('');
  const ready = $derived(!blockedReason && (typeToConfirm === '' || typed.trim() === typeToConfirm));

  // Only mirrors `open` onto the dialog element. The typed text is reset in the handlers below.
  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    else if (!open && dialog.open) dialog.close();
  });

  function cancel() {
    typed = '';
    oncancel();
  }

  function confirm() {
    typed = '';
    onconfirm();
  }
</script>

<dialog bind:this={dialog} onclose={() => open && cancel()} aria-labelledby="confirm-title">
  <form method="dialog" onsubmit={(e) => { e.preventDefault(); if (ready) confirm(); }}>
    <h3 id="confirm-title">{title}</h3>
    <div class="body">{@render children()}</div>
    {#if blockedReason}<p class="blocked" role="alert">{blockedReason}</p>{/if}
    {#if typeToConfirm && !blockedReason}
      <label class="type">
        Type <code>{typeToConfirm}</code> to confirm
        <input bind:value={typed} autocomplete="off" spellcheck="false" />
      </label>
    {/if}
    <div class="buttons">
      <button type="button" class="secondary" onclick={cancel}>Cancel</button>
      <button type="submit" class:danger disabled={!ready}>{confirmLabel}</button>
    </div>
  </form>
</dialog>

<style>
  dialog {
    max-width: min(34rem, 92vw);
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
  .body :global(ul) {
    margin: 0.4rem 0;
    padding-left: 1.2rem;
    max-height: 12rem;
    overflow: auto;
  }
  .blocked {
    color: var(--down);
    background: var(--down-bg);
    padding: 0.5rem 0.7rem;
    border-radius: 8px;
  }
  .type {
    display: block;
    margin-top: 0.8rem;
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
    font-family: var(--mono);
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
  button.danger {
    background: var(--down);
    border-color: var(--down);
    color: #fff;
  }
  button:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
</style>

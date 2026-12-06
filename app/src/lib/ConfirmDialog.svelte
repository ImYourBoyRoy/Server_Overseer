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

  // Several confirmation dialogs live in the page at once: each needs its own id for aria-labelledby.
  const uid = $props.id();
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

<dialog class="dialog dialog-md" bind:this={dialog} onclose={() => open && cancel()} aria-labelledby="confirm-title-{uid}">
  <form method="dialog" onsubmit={(e) => { e.preventDefault(); if (ready) confirm(); }}>
    <h3 class="dialog-title" id="confirm-title-{uid}">{title}</h3>
    <div class="confirm-body">{@render children()}</div>
    {#if blockedReason}<p class="banner tone-down confirm-blocked" role="alert">{blockedReason}</p>{/if}
    {#if typeToConfirm && !blockedReason}
      <label class="field confirm-type">
        Type <code>{typeToConfirm}</code> to confirm
        <input class="confirm-input" bind:value={typed} autocomplete="off" spellcheck="false" />
      </label>
    {/if}
    <div class="btn-row end">
      <button type="button" class="btn btn-secondary" onclick={cancel}>Cancel</button>
      <button class="btn" type="submit" class:btn-danger={danger} disabled={!ready}>{confirmLabel}</button>
    </div>
  </form>
</dialog>

<script lang="ts">
  import { onMount } from 'svelte';
  import { pinHostKey, scanHostKeys } from './api.ts';
  import type { HostKeyScan } from './types.ts';

  // Created fresh each time it is needed, so its state starts clean.
  let { addr, port, onclose }: { addr: string; port: number; onclose: (trusted: boolean) => void } = $props();

  let dialog = $state<HTMLDialogElement>();
  let scan = $state<HostKeyScan | null>(null);
  let problem = $state('');
  let confirmed = $state(false);
  let busy = $state(false);
  let done = false;

  onMount(() => {
    dialog?.showModal();
    void (async () => {
      try {
        scan = await scanHostKeys(addr, port);
      } catch (e) {
        problem = String(e);
      }
    })();
  });

  function finish(trusted: boolean) {
    if (done) return;
    done = true;
    onclose(trusted);
  }

  async function trust() {
    if (!scan) return;
    busy = true;
    try {
      const key = scan.keys.find((k) => k.algorithm === 'ed25519') ?? scan.keys[0];
      await pinHostKey(addr, port, key.fingerprint);
      finish(true);
    } catch (e) {
      problem = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<dialog bind:this={dialog} onclose={() => finish(false)} aria-labelledby="trust-title">
  <h3 id="trust-title">Trust the host key for {addr}{port === 22 ? '' : `:${port}`}?</h3>
  {#if !scan && !problem}<p class="muted">Asking the server for its key…</p>{/if}
  {#if problem}<p class="err" role="alert">{problem}</p>{/if}
  {#if scan}
    {#if scan.known && !scan.matches_known}
      <p class="err" role="alert">A DIFFERENT key is already recorded for this address. It will not be replaced. This can mean the server was reinstalled, or that something is impersonating it.</p>
    {:else if scan.known}
      <p class="ok">This key is already trusted.</p>
    {:else}
      <p>Compare this fingerprint with the one the server reports, by running this <b>on the server</b>:</p>
      <p><code>ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub</code></p>
    {/if}
    <ul>{#each scan.keys as k (k.fingerprint)}<li><span class="algo">{k.algorithm}</span> <code>{k.fingerprint}</code></li>{/each}</ul>
    {#if !scan.known}<label class="confirm"><input type="checkbox" bind:checked={confirmed} /> I compared it and it matches the server's own.</label>{/if}
  {/if}
  <div class="buttons">
    <button type="button" class="secondary" onclick={() => dialog?.close()}>Cancel</button>
    <button type="button" disabled={busy || !scan || scan.known || !confirmed} onclick={trust}>{busy ? 'Recording…' : 'Trust this key'}</button>
  </div>
</dialog>

<style>
  dialog {
    width: min(38rem, 94vw);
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
  ul {
    padding-left: 1.1rem;
    font-size: 0.84rem;
  }
  .algo {
    display: inline-block;
    min-width: 4.5rem;
    color: var(--muted);
  }
  .muted {
    color: var(--muted);
  }
  .err {
    color: var(--down);
    background: var(--down-bg);
    padding: 0.5rem 0.7rem;
    border-radius: 8px;
  }
  .ok {
    color: var(--ok);
  }
  .confirm {
    display: block;
    margin: 0.6rem 0;
    font-size: 0.9rem;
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
</style>

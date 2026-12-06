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

<dialog class="dialog trust-dialog" bind:this={dialog} onclose={() => finish(false)} aria-labelledby="trust-title">
  <h3 class="dialog-title" id="trust-title">Trust the host key for {addr}{port === 22 ? '' : `:${port}`}?</h3>
  {#if !scan && !problem}<p class="muted">Asking the server for its key…</p>{/if}
  {#if problem}<p class="banner tone-down" role="alert">{problem}</p>{/if}
  {#if scan}
    {#if scan.known && !scan.matches_known}
      <p class="banner tone-down" role="alert">A DIFFERENT key is already recorded for this address. It will not be replaced. This can mean the server was reinstalled, or that something is impersonating it.</p>
    {:else if scan.known}
      <p class="trust-ok">This key is already trusted.</p>
    {:else}
      <p>Compare this fingerprint with the one the server reports, by running this <b>on the server</b>:</p>
      <p><code>ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub</code></p>
    {/if}
    <ul class="trust-ul">{#each scan.keys as k (k.fingerprint)}<li><span class="trust-algo">{k.algorithm}</span> <code>{k.fingerprint}</code></li>{/each}</ul>
    {#if !scan.known}<label class="trust-confirm"><input type="checkbox" bind:checked={confirmed} /> I compared it and it matches the server's own.</label>{/if}
  {/if}
  <div class="btn-row end">
    <button type="button" class="btn btn-secondary" onclick={() => dialog?.close()}>Cancel</button>
    <button class="btn" type="button" disabled={busy || !scan || scan.known || !confirmed} onclick={trust}>{busy ? 'Recording…' : 'Trust this key'}</button>
  </div>
</dialog>

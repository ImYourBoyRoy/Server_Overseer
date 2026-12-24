<script lang="ts">
  import { untrack } from 'svelte';
  import { openLink } from './api.ts';
  import { actions, headline, progressText } from './appupdate.ts';
  import { appUpdate } from './appupdate.svelte.ts';
  import { ago, bytesText } from './derive.ts';

  let { open, now, onclose }: { open: boolean; now: number; onclose: () => void } = $props();

  let dialog = $state<HTMLDialogElement>();
  const s = $derived(appUpdate.state);
  const act = $derived(s ? actions(s) : null);

  // Mirrors `open` onto the dialog element; asks for a fresh look when it is opened and nothing is pending.
  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      dialog.showModal();
      // Looking is cheap; do it when the dialog opens unless a download or install is under way.
      untrack(() => {
        const k = appUpdate.state?.phase.kind;
        if (k === 'idle' || k === 'up_to_date' || k === 'failed') void appUpdate.check();
      });
    } else if (!open && dialog.open) dialog.close();
  });

  const busy = $derived(s?.phase.kind === 'downloading' || s?.phase.kind === 'installing');
  const percent = $derived(s?.phase.kind === 'downloading' ? s.phase.percent : null);
</script>

<dialog class="dialog dialog-lg" bind:this={dialog} onclose={() => open && onclose()} aria-labelledby="upd-title">
  <h3 class="dialog-title" id="upd-title">Server Overseer updates</h3>
  {#if s}
    <p class="upd-head" role="status" aria-live="polite" class:tone-down={s.phase.kind === 'failed'}>{headline(s)}</p>

    {#if s.phase.kind === 'downloading'}
      <div class="upd-bar" role="progressbar" aria-label="Download progress" aria-valuemin="0" aria-valuemax="100" aria-valuenow={percent ?? undefined}>
        <div class="upd-fill" class:is-unknown={percent == null} style:--w="{percent ?? 0}%"></div>
      </div>
      <p class="muted upd-small">{progressText(s, bytesText)}</p>
    {/if}

    {#if s.release && s.phase.kind !== 'up_to_date'}
      {#if s.release.notes}
        <section class="upd-notes" aria-label="Release notes">
          <h4 class="upd-h4">What is new in {s.release.version}</h4>
          <pre class="upd-pre">{s.release.notes}</pre>
        </section>
      {/if}
    {/if}

    {#if s.configured}
      <p class="muted upd-small">{s.install.detail}</p>
    {/if}

    <div class="btn-row upd-actions">
      {#if act?.install}<button class="btn" onclick={() => appUpdate.install()}>Restart and update</button>{/if}
      {#if act?.download}<button class="btn" onclick={() => appUpdate.download()}>Download {s.release?.version}</button>{/if}
      {#if act?.open && s.release}<button class="btn" onclick={() => openLink(s.release!.url)}>Open the release page</button>{/if}
      {#if act?.check}<button class="btn btn-secondary" onclick={() => appUpdate.check()}>Check now</button>{/if}
      {#if act?.skip && s.release}<button class="btn btn-secondary" onclick={() => appUpdate.skip(s.release!.version)}>Skip this version</button>{/if}
    </div>

    {#if s.configured}
      <label class="upd-auto">
        <input type="checkbox" checked={s.auto_check} onchange={(e) => appUpdate.setAuto(e.currentTarget.checked)} />
        Look for updates automatically (about twice a day). Nothing is downloaded or installed until you say so.
      </label>
      <p class="muted upd-small">
        {s.last_checked ? `Last checked ${ago(s.last_checked, now)}.` : 'Not checked yet this session.'}
        Updates are signed; a package that fails its signature check is never installed.
        <button class="btn-link" onclick={() => openLink(s.releases_url)}>All releases</button>
      </p>
      <p class="muted upd-small">This updates the app on this computer. A server's daemon is updated from the Fleet overview, which shows when a server runs an older daemon than this app carries.</p>
    {/if}
  {:else}
    <p class="muted">Update information is only available inside the Server Overseer app.</p>
  {/if}
  <div class="btn-row end">
    <button class="btn btn-secondary" onclick={onclose} disabled={busy}>Close</button>
  </div>
</dialog>

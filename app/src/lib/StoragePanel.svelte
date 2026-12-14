<script lang="ts">
  // What this computer keeps about your servers, where, and how large: one SQLite file in the app's own folder. Each
  // kind of history can be cleared on its own, and one server's trend and change history can be forgotten. Nothing here
  // changes a server; settings (exclusions, run limits) are not history and are never cleared from here.
  import type { Host } from './types.ts';
  import { CATEGORY_LABEL, sizeText, storeClear, storeForgetHost, storeInfo } from './localdata.ts';
  import type { StoreCategory, StoreInfo } from './localdata.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let { hosts }: { hosts: Host[] } = $props();

  let info = $state<StoreInfo | null>(null);
  let problem = $state('');
  let pending = $state<{ kind: 'clear'; category: StoreCategory } | { kind: 'forget'; host: string } | null>(null);

  async function load() {
    try {
      info = await storeInfo();
      problem = '';
    } catch (e) {
      problem = String(e);
    }
  }
  $effect(() => {
    void load();
  });

  const rows = $derived<{ c: StoreCategory; n: number }[]>(info ? [{ c: 'versions', n: info.versions }, { c: 'samples', n: info.samples }, { c: 'runs', n: info.runs }, { c: 'nettests', n: info.nettests }] : []);
  const name = (id: string) => hosts.find((h) => h.id === id)?.name ?? `${id} (no longer listed)`;
  let forgetHost = $state('');

  async function confirm() {
    const p = pending;
    if (!p) return;
    try {
      info = p.kind === 'clear' ? await storeClear(p.category) : await storeForgetHost(p.host);
      problem = '';
    } catch (e) {
      problem = String(e);
    } finally {
      pending = null;
      forgetHost = '';
    }
  }
</script>

<section class="store-card card" aria-label="Data kept on this computer">
  <span class="eyebrow">Kept on this computer</span>
  {#if info}
    <p class="store-path small">
      One private database, <code class="mono">{info.path}</code>, {sizeText(info.bytes)}. It holds what the app has seen and done; your servers stay the authority for their own settings. Back it up with "Back up app settings" under Past runs.
    </p>
    <table class="tbl store-tbl">
      <tbody>
        {#each rows as r (r.c)}
          <tr>
            <td>{CATEGORY_LABEL[r.c]}</td>
            <td class="muted">{r.n.toLocaleString()}</td>
            <td><button class="btn btn-secondary btn-sm" disabled={r.n === 0} onclick={() => (pending = { kind: 'clear', category: r.c })}>Clear<span class="sr"> {CATEGORY_LABEL[r.c].toLowerCase()}</span></button></td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if info.hosts.length}
      <div class="store-actions">
        <label class="field">
          <span class="small">Forget one server's trend and change history</span>
          <select bind:value={forgetHost}>
            <option value="">Choose a server</option>
            {#each info.hosts as h (h)}<option value={h}>{name(h)}</option>{/each}
          </select>
        </label>
        <button class="btn btn-secondary btn-sm" disabled={!forgetHost} onclick={() => (pending = { kind: 'forget', host: forgetHost })}>Forget</button>
      </div>
    {/if}
  {/if}
  {#if problem}<p class="banner tone-down" role="alert">{problem}</p>{/if}
</section>

<ConfirmDialog
  open={pending !== null}
  title={pending?.kind === 'clear' ? `Clear ${CATEGORY_LABEL[pending.category].toLowerCase()}?` : `Forget ${pending ? name(pending.kind === 'forget' ? pending.host : '') : ''}?`}
  confirmLabel={pending?.kind === 'clear' ? 'Clear' : 'Forget'}
  danger
  onconfirm={confirm}
  oncancel={() => (pending = null)}
>
  <p>This deletes it from this computer only and cannot be undone (a backup made earlier keeps its copy). Nothing on any server changes.</p>
</ConfirmDialog>

<script lang="ts">
  import { cardBadges, LEVEL_LABEL, levelOf, shortError } from './derive.ts';
  import type { Level } from './derive.ts';
  import type { Host, HostStatus } from './types.ts';

  let {
    host,
    status,
    busy,
    selected,
    onselect,
  }: {
    host: Host;
    status: HostStatus | undefined;
    busy: boolean;
    selected: boolean;
    onselect: (id: string) => void;
  } = $props();

  // A symbol as well as a colour, so the state never depends on colour alone.
  const SYMBOL: Record<Level, string> = { loading: '…', down: '✕', restart: '↻', updates: '↑', ok: '✓' };

  const level = $derived(levelOf(status, busy));
  const badges = $derived(cardBadges(status));
  const where = $derived(host.local ? 'this device' : (host.addresses.find((a) => a.enabled)?.addr ?? host.addresses[0]?.addr ?? ''));
</script>

<button class="card {level}" class:selected aria-pressed={selected} onclick={() => onselect(host.id)}>
  <span class="mark" role="img" aria-label={LEVEL_LABEL[level]} title={LEVEL_LABEL[level]}>{SYMBOL[level]}</span>
  <span class="text">
    <span class="name">{host.name}</span>
    <span class="role">{host.role && host.role !== 'this device' ? `${host.role} · ` : ''}{where}</span>
    <span class="badges">
      {#if busy && !status}
        <span class="quiet">Checking…</span>
      {:else if status && !status.ok}
        <span class="b down" title={status.error ?? ''}>{shortError(status.error_kind, status.error)}</span>
      {:else if badges.length}
        {#each badges as b (b.text)}<span class="b {b.tone}">{b.text}</span>{/each}
      {:else if status}
        <span class="quiet">Up to date</span>
      {:else}
        <span class="quiet">{host.monitor ? 'Waiting for a check' : 'Checks are off'}</span>
      {/if}
    </span>
  </span>
</button>

<style>
  .card {
    display: flex;
    gap: 0.7rem;
    align-items: flex-start;
    width: 100%;
    text-align: left;
    padding: 0.7rem 0.8rem;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  .card:hover {
    border-color: var(--accent);
  }
  .card.selected {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
    background: var(--surface-2);
  }
  .mark {
    flex: none;
    width: 1.7rem;
    height: 1.7rem;
    border-radius: 50%;
    display: grid;
    place-items: center;
    font-size: 0.85rem;
    font-weight: 700;
    background: var(--loading-bg);
    color: var(--loading);
  }
  .ok .mark {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .updates .mark {
    background: var(--updates-bg);
    color: var(--updates);
  }
  .restart .mark {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .down .mark {
    background: var(--down-bg);
    color: var(--down);
  }
  .text {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    min-width: 0;
    flex: 1;
  }
  .name {
    font-weight: 650;
    overflow-wrap: anywhere;
  }
  .role {
    color: var(--muted);
    font-size: 0.82rem;
    overflow-wrap: anywhere;
  }
  .badges {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem;
    margin-top: 0.2rem;
  }
  .b {
    padding: 0.05em 0.55em;
    border-radius: 999px;
    font-size: 0.76rem;
    font-weight: 600;
  }
  .b.down {
    background: var(--down-bg);
    color: var(--down);
  }
  .b.warn {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .b.info {
    background: var(--updates-bg);
    color: var(--updates);
  }
  .quiet {
    font-size: 0.8rem;
    color: var(--muted);
  }
</style>

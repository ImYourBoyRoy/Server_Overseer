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

<button class="selectable hcard" class:is-selected={selected} aria-pressed={selected} onclick={() => onselect(host.id)}>
  <span class="hcard-mark tone-{level}" role="img" aria-label={LEVEL_LABEL[level]} title={LEVEL_LABEL[level]}>{SYMBOL[level]}</span>
  <span class="hcard-text">
    <span class="hcard-name">{host.name}</span>
    <span class="hcard-role">{host.role && host.role !== 'this device' ? `${host.role} · ` : ''}{where}</span>
    <span class="hcard-badges">
      {#if busy && !status}
        <span class="hcard-quiet">Checking…</span>
      {:else if status && !status.ok}
        <span class="badge tone-down" title={status.error ?? ''}>{shortError(status.error_kind, status.error)}</span>
      {:else if badges.length}
        {#each badges as b (b.text)}<span class="badge tone-{b.tone}">{b.text}</span>{/each}
      {:else if status}
        <span class="hcard-quiet">Up to date</span>
      {:else}
        <span class="hcard-quiet">{host.monitor ? 'Waiting for a check' : 'Checks are off'}</span>
      {/if}
    </span>
  </span>
</button>

<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { TabDef } from './types.ts';

  let { tabs, active, onselect, label = 'Sections', children }: { tabs: TabDef[]; active: string; onselect: (id: string) => void; label?: string; children: Snippet } = $props();

  // When the bar scrolls sideways (a narrow window), the chosen tab is always brought into view, also after a keyboard move.
  $effect(() => {
    document.getElementById(`tab-${active}`)?.scrollIntoView({ inline: 'nearest', block: 'nearest' });
  });

  // Arrow keys move between tabs, as people expect from a tab bar.
  function key(e: KeyboardEvent, i: number) {
    let next = -1;
    if (e.key === 'ArrowRight') next = (i + 1) % tabs.length;
    else if (e.key === 'ArrowLeft') next = (i - 1 + tabs.length) % tabs.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = tabs.length - 1;
    if (next < 0) return;
    e.preventDefault();
    onselect(tabs[next].id);
    document.getElementById(`tab-${tabs[next].id}`)?.focus();
  }
</script>

<div class="tabs-bar" role="tablist" aria-label={label}>
  {#each tabs as t, i (t.id)}
    <button
      id="tab-{t.id}"
      class="tabs-tab"
      class:tabs-on={t.id === active}
      role="tab"
      aria-selected={t.id === active}
      aria-controls={t.id === active ? `panel-${t.id}` : undefined}
      tabindex={t.id === active ? 0 : -1}
      onclick={() => onselect(t.id)}
      onkeydown={(e) => key(e, i)}
    >
      {t.label}{#if t.badge}<span class="badge tabs-badge tone-{t.tone ?? 'muted'}">{t.badge}</span>{/if}
    </button>
  {/each}
</div>
<div class="tabs-body" id="panel-{active}" role="tabpanel" aria-labelledby="tab-{active}" tabindex="0">
  {@render children()}
</div>

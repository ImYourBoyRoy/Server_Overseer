<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { TabDef } from './types.ts';

  let { tabs, active, onselect, label = 'Sections', children }: { tabs: TabDef[]; active: string; onselect: (id: string) => void; label?: string; children: Snippet } = $props();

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

<div class="bar" role="tablist" aria-label={label}>
  {#each tabs as t, i (t.id)}
    <button
      id="tab-{t.id}"
      class="tab"
      class:on={t.id === active}
      role="tab"
      aria-selected={t.id === active}
      aria-controls="panel-{t.id}"
      tabindex={t.id === active ? 0 : -1}
      onclick={() => onselect(t.id)}
      onkeydown={(e) => key(e, i)}
    >
      {t.label}{#if t.badge}<span class="badge {t.tone ?? 'muted'}">{t.badge}</span>{/if}
    </button>
  {/each}
</div>
<div class="body" id="panel-{active}" role="tabpanel" aria-labelledby="tab-{active}" tabindex="0">
  {@render children()}
</div>

<style>
  .bar {
    display: flex;
    gap: 0.15rem;
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
    scrollbar-width: thin;
    flex-shrink: 0;
  }
  .tab {
    border: 0;
    background: none;
    color: var(--muted);
    padding: 0.6rem 0.9rem;
    font-weight: 600;
    cursor: pointer;
    border-bottom: 3px solid transparent;
    white-space: nowrap;
    margin-bottom: -1px;
  }
  .tab:hover {
    color: var(--text);
  }
  .tab.on {
    color: var(--text);
    border-bottom-color: var(--accent);
  }
  .badge {
    margin-left: 0.45rem;
    font-size: 0.74rem;
    padding: 0.05em 0.5em;
    border-radius: 999px;
    font-weight: 650;
    background: var(--surface-2);
    color: var(--muted);
  }
  .badge.down {
    background: var(--down-bg);
    color: var(--down);
  }
  .badge.warn {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .badge.info {
    background: var(--updates-bg);
    color: var(--updates);
  }
  .body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: 1.1rem 1.4rem 1.6rem;
  }
  .body:focus-visible {
    outline-offset: -2px;
  }
</style>

<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, count = null, hint = '', bare = false, children, actions }: { title: string; count?: number | null; hint?: string; bare?: boolean; children: Snippet; actions?: Snippet } = $props();
</script>

<section class="panel" class:bare>
  <header>
    <h3>{title}{#if count !== null}<span class="count">{count}</span>{/if}</h3>
    {#if hint}<span class="hint">{hint}</span>{/if}
    {#if actions}<div class="actions">{@render actions()}</div>{/if}
  </header>
  {@render children()}
</section>

<style>
  .panel {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 1rem 1.1rem;
    box-shadow: var(--shadow);
  }
  .panel.bare {
    background: none;
    border: 0;
    border-radius: 0;
    padding: 0;
    box-shadow: none;
  }
  header {
    display: flex;
    align-items: baseline;
    flex-wrap: wrap;
    gap: 0.4rem 0.9rem;
    margin-bottom: 0.6rem;
  }
  h3 {
    margin: 0;
    font-size: 1rem;
  }
  .count {
    margin-left: 0.5rem;
    font-size: 0.78rem;
    padding: 0.05em 0.55em;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
    font-weight: 600;
  }
  .hint {
    color: var(--muted);
    font-size: 0.82rem;
  }
  .actions {
    margin-left: auto;
    display: flex;
    gap: 0.5rem;
    align-items: center;
  }
</style>

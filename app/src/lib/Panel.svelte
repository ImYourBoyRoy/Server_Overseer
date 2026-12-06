<script lang="ts">
  import type { Snippet } from 'svelte';

  let { title, count = null, hint = '', bare = false, children, actions }: { title: string; count?: number | null; hint?: string; bare?: boolean; children: Snippet; actions?: Snippet } = $props();
</script>

<section class="panel" class:panel-bare={bare}>
  <header class="panel-head">
    <h3 class="panel-title">{title}{#if count !== null}<span class="badge panel-count">{count}</span>{/if}</h3>
    {#if hint}<span class="panel-hint">{hint}</span>{/if}
    {#if actions}<div class="panel-actions">{@render actions()}</div>{/if}
  </header>
  {@render children()}
</section>

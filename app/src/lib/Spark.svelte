<script lang="ts">
  import { sparkPoints } from './trends.ts';

  let { values, tone = 'ok', label }: { values: (number | null)[]; tone?: 'ok' | 'warn' | 'down'; label: string } = $props();
  const points = $derived(sparkPoints(values, 100, 24));
</script>

{#if points}
  <svg class="spark {tone}" viewBox="0 -2 100 28" preserveAspectRatio="none" role="img" aria-label={label}>
    <title>{label}</title>
    <polyline {points} fill="none" stroke="currentColor" stroke-width="1.6" vector-effect="non-scaling-stroke" stroke-linejoin="round" stroke-linecap="round" />
  </svg>
{/if}

<style>
  .spark {
    display: block;
    width: 100%;
    height: 1.5rem;
    margin-top: 0.15rem;
    color: var(--ok);
    overflow: visible;
  }
  .spark.warn {
    color: var(--restart);
  }
  .spark.down {
    color: var(--down);
  }
</style>

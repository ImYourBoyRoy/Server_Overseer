<script lang="ts">
  import { sparkPoints } from './trends.ts';

  let { values, tone = 'ok', label }: { values: (number | null)[]; tone?: 'ok' | 'warn' | 'down'; label: string } = $props();
  const points = $derived(sparkPoints(values, 100, 24));
</script>

{#if points}
  <svg class="spark tone-{tone}" viewBox="0 -2 100 28" preserveAspectRatio="none" role="img" aria-label={label}>
    <title>{label}</title>
    <polyline class="spark-line" {points} />
  </svg>
{/if}

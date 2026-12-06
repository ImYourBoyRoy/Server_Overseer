<script lang="ts">
  import { LEVEL_LABEL, type Level } from './derive.ts';

  let { level }: { level: Level } = $props();

  // A symbol as well as a color, so the state never depends on color alone.
  const SYMBOL: Record<Level, string> = { loading: '…', down: '✕', restart: '↻', updates: '↑', ok: '✓' };
</script>

<span class="pill tone-{level}">
  <span aria-hidden="true" class="pill-sym">{SYMBOL[level]}</span>{LEVEL_LABEL[level]}
</span>

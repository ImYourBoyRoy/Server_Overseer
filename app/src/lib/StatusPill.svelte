<script lang="ts">
  import { LEVEL_LABEL, type Level } from './derive.ts';

  let { level }: { level: Level } = $props();

  // A symbol as well as a color, so the state never depends on color alone.
  const SYMBOL: Record<Level, string> = { loading: '…', down: '✕', restart: '↻', updates: '↑', ok: '✓' };
</script>

<span class="pill {level}">
  <span aria-hidden="true" class="sym">{SYMBOL[level]}</span>{LEVEL_LABEL[level]}
</span>

<style>
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 0.35em;
    padding: 0.15em 0.65em;
    border-radius: 999px;
    font-size: 0.8rem;
    font-weight: 600;
    white-space: nowrap;
  }
  .sym {
    font-weight: 700;
  }
  .ok {
    color: var(--ok);
    background: var(--ok-bg);
  }
  .restart {
    color: var(--restart);
    background: var(--restart-bg);
  }
  .updates {
    color: var(--updates);
    background: var(--updates-bg);
  }
  .down {
    color: var(--down);
    background: var(--down-bg);
  }
  .loading {
    color: var(--loading);
    background: var(--loading-bg);
  }
  .loading .sym {
    animation: pulse 1.2s ease-in-out infinite;
  }
  @keyframes pulse {
    50% {
      opacity: 0.25;
    }
  }
</style>

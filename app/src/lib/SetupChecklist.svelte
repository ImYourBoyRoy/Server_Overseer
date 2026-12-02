<script lang="ts">
  import type { SetupStep } from './derive.ts';

  let { steps, oncta, ondismiss }: { steps: SetupStep[]; oncta: (id: 'add' | 'accounts' | 'daemon') => void; ondismiss: () => void } = $props();

  const needed = $derived(steps.filter((s) => !s.optional));
  const doneCount = $derived(needed.filter((s) => s.done).length);
</script>

<section class="setup" aria-label="Getting started">
  <header>
    <h3>Getting started <span class="muted small">· {doneCount} of {needed.length} done</span></h3>
    <button class="link small" onclick={ondismiss}>Hide</button>
  </header>
  <ol>
    {#each steps as s (s.id)}
      <li class:done={s.done}>
        <span class="mark" aria-hidden="true">{s.done ? '✓' : s.optional ? '○' : '•'}</span>
        <div class="what">
          <p class="title">{s.title}{#if s.optional}<span class="muted small"> · optional</span>{/if}</p>
          <p class="muted small">{s.detail}</p>
        </div>
        {#if s.cta && !s.done}<button onclick={() => oncta(s.cta!.id)}>{s.cta.label}</button>{/if}
      </li>
    {/each}
  </ol>
</section>

<style>
  .setup {
    padding: 0.85rem 1rem;
    border: 1px solid var(--accent);
    border-radius: var(--radius);
    background: var(--surface);
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
  }
  h3 {
    margin: 0 0 0.4rem;
    font-size: 0.95rem;
  }
  ol {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  li {
    display: grid;
    grid-template-columns: 1.4rem minmax(0, 1fr) auto;
    gap: 0.6rem;
    align-items: center;
    padding: 0.45rem 0;
    border-top: 1px solid var(--border);
  }
  li:first-child {
    border-top: 0;
  }
  .mark {
    text-align: center;
    font-weight: 700;
    color: var(--accent);
  }
  li.done .mark {
    color: var(--ok);
  }
  li.done .title {
    color: var(--muted);
  }
  p {
    margin: 0;
  }
  .title {
    font-weight: 600;
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 0.82rem;
  }
  button {
    padding: 0.35rem 0.9rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  button.link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
  }
</style>

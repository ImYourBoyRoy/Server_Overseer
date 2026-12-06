<script lang="ts">
  import type { SetupStep } from './derive.ts';

  let { steps, oncta, ondismiss }: { steps: SetupStep[]; oncta: (id: 'add' | 'accounts' | 'daemon') => void; ondismiss: () => void } = $props();

  const needed = $derived(steps.filter((s) => !s.optional));
  const doneCount = $derived(needed.filter((s) => s.done).length);
</script>

<section class="setup" aria-label="Getting started">
  <header class="setup-header">
    <h3 class="setup-h3">Getting started <span class="muted small">· {doneCount} of {needed.length} done</span></h3>
    <button class="btn btn-link small" onclick={ondismiss}>Hide</button>
  </header>
  <ol class="setup-ol">
    {#each steps as s (s.id)}
      <li class="setup-li" class:setup-done={s.done}>
        <span class="setup-mark" aria-hidden="true">{s.done ? '✓' : s.optional ? '○' : '•'}</span>
        <div>
          <p class="setup-p setup-title">{s.title}{#if s.optional}<span class="muted small"> · optional</span>{/if}</p>
          <p class="setup-p muted small">{s.detail}</p>
        </div>
        {#if s.cta && !s.done}<button class="btn" onclick={() => oncta(s.cta!.id)}>{s.cta.label}</button>{/if}
      </li>
    {/each}
  </ol>
</section>

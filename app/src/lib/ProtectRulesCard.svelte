<script lang="ts">
  import { PROTECT_LEVELS, PROTECT_WHY_MAX, patternProblem, rulesOf } from './services.ts';
  import type { Policy, ProtectRule, ProtectionLevel } from './types.ts';

  let { draft = $bindable(), hostName }: { draft: Policy; hostName: string } = $props();

  const rules = $derived(rulesOf(draft));
  let pattern = $state('');
  let level = $state<ProtectionLevel>('guarded');
  let why = $state('');
  let touched = $state(false);

  const problem = $derived(patternProblem(pattern));
  const whyProblem = $derived(why.length > PROTECT_WHY_MAX ? `At most ${PROTECT_WHY_MAX} characters.` : '');
  const duplicate = $derived(rules.some((r) => r.pattern === pattern.trim()));
  const levelText = (l: ProtectionLevel) => PROTECT_LEVELS.find((x) => x.id === l)?.text ?? l;
  const levelHelp = $derived(PROTECT_LEVELS.find((x) => x.id === level)?.help ?? '');

  /** The key is left out of the policy while there are no rules, so an older daemon still reads it. */
  function set(list: ProtectRule[]) {
    if (list.length) draft.services = { protect: list };
    else delete draft.services;
  }

  function add() {
    touched = true;
    if (problem || whyProblem || duplicate) return;
    set([...rules, { pattern: pattern.trim(), level, why: why.trim() }]);
    pattern = '';
    why = '';
    touched = false;
  }

  function drop(i: number) {
    set(rules.filter((_, j) => j !== i));
  }
</script>

<section class="card" aria-labelledby="protect-h">
  <h3 class="rules-h3" id="protect-h">Services to protect {#if rules.length}<span class="badge badge-count">{rules.length}</span>{/if}</h3>
  <p class="rules-p muted text-md">Your own rules for units on {hostName}, on top of the built-in ones. A rule can make a unit more careful to change; it can never unprotect one the built-in table already protects. A star at the end of a pattern covers the unit's service, socket, timer and path.</p>

  {#if rules.length === 0}
    <p class="rules-p dashed rules-empty muted text-md">No rules of your own.</p>
  {:else}
    <ul class="prot-list">
      {#each rules as r, i (r.pattern)}
        <li class="prot-rule">
          <code class="prot-pattern">{r.pattern}</code>
          <span class="badge badge-sq fw-regular {r.level === 'warn' ? 'tone-warn' : 'tone-muted'}">{levelText(r.level)}</span>
          <span class="prot-why muted small">{r.why || 'No sentence given.'}</span>
          <button class="btn btn-quiet btn-sm fw-regular" aria-label="Remove the rule for {r.pattern}" onclick={() => drop(i)}>Remove</button>
        </li>
      {/each}
    </ul>
  {/if}

  <form class="prot-form" onsubmit={(e) => { e.preventDefault(); add(); }}>
    <label class="prot-field">
      <span class="brf-label">Unit or pattern</span>
      <input class="prot-input" bind:value={pattern} placeholder="net-*   or   backup.service" autocomplete="off" spellcheck="false" aria-invalid={touched && (!!problem || duplicate)} />
    </label>
    <label class="prot-field">
      <span class="brf-label">How careful</span>
      <select class="prot-input" bind:value={level}>
        {#each PROTECT_LEVELS as l (l.id)}<option value={l.id}>{l.text}</option>{/each}
      </select>
    </label>
    <label class="prot-field prot-wide">
      <span class="brf-label">Why (shown to anyone it stops)</span>
      <input class="prot-input" bind:value={why} maxlength={PROTECT_WHY_MAX + 20} placeholder="Managed by the network team" autocomplete="off" />
    </label>
    <p class="prot-help muted small">{levelHelp}</p>
    {#if touched && (problem || whyProblem || duplicate)}<p class="prot-help tone-down tone-text small" role="alert">{problem || whyProblem || 'There is already a rule for that pattern.'}</p>{/if}
    <p class="prot-add"><button class="btn btn-secondary btn-sm" type="submit">Add rule</button></p>
  </form>
  <p class="rules-p muted small">Rules take effect when you save the policy below. Only you can change them: an agent cannot.</p>
</section>

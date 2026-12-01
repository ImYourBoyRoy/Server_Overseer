<script lang="ts">
  import type { BusyRules } from './types.ts';

  let { rules = $bindable(), disabled = false }: { rules: BusyRules; disabled?: boolean } = $props();

  const setWatch = (text: string) => (rules.watch = text.split(/[\s,]+/).filter(Boolean));
  const setCpu = (text: string) => (rules.cpu_percent = Math.max(0, Math.round(Number(text) || 0)));
</script>

<div class="form">
  <label class="field">
    <span class="label">Programs that mean work is in progress</span>
    <textarea rows="5" value={rules.watch.join('\n')} oninput={(e) => setWatch(e.currentTarget.value)} spellcheck="false" {disabled} aria-describedby="watch-help"></textarea>
    <span id="watch-help" class="help">One name per line, as <code>ps</code> shows it (at most 15 characters). A <code>*</code> at the end matches any name that starts that way.</span>
  </label>

  <label class="field inline">
    <span class="label">Anything using at least</span>
    <input type="number" min="0" step="50" value={rules.cpu_percent} oninput={(e) => setCpu(e.currentTarget.value)} {disabled} />
    <span class="unit">% CPU</span>
    <span class="help">100 is one full core; 0 turns this off. It finds work the list above does not know about, such as a Gradle or Docker build.</span>
  </label>

  <div class="checks">
    <label><input type="checkbox" bind:checked={rules.vms} {disabled} /> Running virtual machines count as busy</label>
    <label><input type="checkbox" bind:checked={rules.sessions} {disabled} /> Anyone signed in (desktop, console or SSH) counts as busy</label>
  </div>

  <fieldset {disabled}>
    <legend>When the host is busy</legend>
    <label><input type="radio" name="on-busy" value="warn" bind:group={rules.on_busy} /> <b>Warn.</b> Show what is running and ask for confirmation before a reboot or service restart.</label>
    <label><input type="radio" name="on-busy" value="block" bind:group={rules.on_busy} /> <b>Block.</b> Refuse a reboot or service restart until the host is idle.</label>
  </fieldset>
</div>

<style>
  .form {
    display: flex;
    flex-direction: column;
    gap: 1rem;
  }
  .field {
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }
  .field.inline {
    display: grid;
    grid-template-columns: auto 6rem auto;
    align-items: center;
    gap: 0.4rem 0.6rem;
    justify-content: start;
  }
  .field.inline .help {
    grid-column: 1 / -1;
  }
  .label {
    font-weight: 600;
    font-size: 0.9rem;
  }
  .help,
  .unit {
    font-size: 0.8rem;
    color: var(--muted);
  }
  textarea,
  input[type='number'] {
    padding: 0.45rem 0.6rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
  }
  textarea {
    font-family: var(--mono);
    font-size: 0.84rem;
    resize: vertical;
  }
  input[type='checkbox'],
  input[type='radio'] {
    accent-color: var(--accent);
    margin-right: 0.35rem;
  }
  .checks label,
  fieldset label {
    display: flex;
    align-items: baseline;
    gap: 0.1rem;
  }
  .checks,
  fieldset {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
    font-size: 0.9rem;
    margin: 0;
  }
  fieldset {
    border: 1px solid var(--border);
    border-radius: var(--radius);
    padding: 0.6rem 0.8rem 0.8rem;
  }
  legend {
    padding: 0 0.4rem;
    font-weight: 600;
  }
</style>

<script lang="ts">
  import type { BusyRules } from './types.ts';

  let { rules = $bindable(), disabled = false }: { rules: BusyRules; disabled?: boolean } = $props();

  const setWatch = (text: string) => (rules.watch = text.split(/[\s,]+/).filter(Boolean));
  const setCpu = (text: string) => (rules.cpu_percent = Math.max(0, Math.round(Number(text) || 0)));
</script>

<div class="brf-form">
  <label class="brf-field">
    <span class="brf-label">Programs that mean work is in progress</span>
    <textarea rows="5" value={rules.watch.join('\n')} oninput={(e) => setWatch(e.currentTarget.value)} spellcheck="false" {disabled} aria-describedby="watch-help"></textarea>
    <span id="watch-help" class="brf-help">One name per line, as <code>ps</code> shows it (at most 15 characters). A <code>*</code> at the end matches any name that starts that way.</span>
  </label>

  <label class="brf-field brf-inline">
    <span class="brf-label">Anything using at least</span>
    <input class="brf-input" type="number" min="0" step="50" value={rules.cpu_percent} oninput={(e) => setCpu(e.currentTarget.value)} {disabled} />
    <span class="brf-unit">% CPU</span>
    <span class="brf-help">100 is one full core; 0 turns this off. It finds work the list above does not know about, such as a Gradle or Docker build.</span>
  </label>

  <div class="brf-checks">
    <label><input class="brf-input" type="checkbox" bind:checked={rules.vms} {disabled} /> Running virtual machines count as busy</label>
    <label><input class="brf-input" type="checkbox" bind:checked={rules.sessions} {disabled} /> Anyone signed in (desktop, console or SSH) counts as busy</label>
  </div>

  <fieldset class="brf-fieldset" {disabled}>
    <legend>When the host is busy</legend>
    <label><input class="brf-input" type="radio" name="on-busy" value="warn" bind:group={rules.on_busy} /> <b>Warn.</b> Show what is running and ask for confirmation before a reboot or service restart.</label>
    <label><input class="brf-input" type="radio" name="on-busy" value="block" bind:group={rules.on_busy} /> <b>Block.</b> Refuse a reboot or service restart until the host is idle.</label>
  </fieldset>
</div>

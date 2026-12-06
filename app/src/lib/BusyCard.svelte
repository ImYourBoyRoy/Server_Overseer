<script lang="ts">
  import type { BusyReport } from './derive.ts';
  import type { BusyKind } from './derive.ts';
  import type { BusyRules } from './types.ts';

  let { report, rules, vmsHandled = false, onrules }: { report: BusyReport; rules: BusyRules; vmsHandled?: boolean; onrules: () => void } = $props();

  const TAG: Record<BusyKind, string> = { job: 'Overseer', update: 'Updating', build: 'Work', cpu: 'CPU', vm: 'VMs', session: 'Login', load: 'Load' };
</script>

{#if report.busy}
  <section class="busy-card busy-on" aria-labelledby="busy-h">
    <header class="busy-header">
      <h3 class="eyebrow" id="busy-h">Busy right now</h3>
      <button class="btn-link busy-link" onclick={onrules}>Change what counts as busy…</button>
    </header>
    <ul class="busy-ul">
      {#each report.items as i (i.kind + i.text + (i.detail ?? ''))}
        <li class="busy-li">
          <span class="badge busy-tag">{TAG[i.kind]}</span>
          <span class="busy-what"><b>{i.text}</b>{#if i.detail}<span class="busy-detail"> · {i.detail}</span>{/if}</span>
        </li>
      {/each}
    </ul>
    <p class="busy-note">
      {rules.on_busy === 'block' ? 'Your rule blocks reboots and service restarts while this is going on.' : 'Reboots and service restarts will show this and ask you to confirm.'}
      {#if report.items.some((i) => i.kind === 'vm')}{vmsHandled ? 'The policy shuts the virtual machines down before a reboot.' : 'Shut the virtual machines down neatly first, or add a task for it on the Rules tab.'}{/if}
    </p>
  </section>
{:else}
  <p class="busy-idle" aria-labelledby="busy-h"><span class="busy-ok" aria-hidden="true">✓</span> <b id="busy-h">Idle.</b> Nothing is running that a restart would interrupt. <button class="btn-link busy-link" onclick={onrules}>Rules…</button></p>
{/if}

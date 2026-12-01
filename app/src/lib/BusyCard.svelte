<script lang="ts">
  import type { BusyReport } from './derive.ts';
  import type { BusyKind } from './derive.ts';
  import type { BusyRules } from './types.ts';

  let { report, rules, vmsHandled = false, onrules }: { report: BusyReport; rules: BusyRules; vmsHandled?: boolean; onrules: () => void } = $props();

  const TAG: Record<BusyKind, string> = { job: 'Overseer', update: 'Updating', build: 'Work', cpu: 'CPU', vm: 'VMs', session: 'Login', load: 'Load' };
</script>

{#if report.busy}
  <section class="busy on" aria-labelledby="busy-h">
    <header>
      <h3 id="busy-h">Busy right now</h3>
      <button class="link" onclick={onrules}>Change what counts as busy…</button>
    </header>
    <ul>
      {#each report.items as i (i.kind + i.text + (i.detail ?? ''))}
        <li>
          <span class="tag {i.kind}">{TAG[i.kind]}</span>
          <span class="what"><b>{i.text}</b>{#if i.detail}<span class="detail"> · {i.detail}</span>{/if}</span>
        </li>
      {/each}
    </ul>
    <p class="note">
      {rules.on_busy === 'block' ? 'Your rule blocks reboots and service restarts while this is going on.' : 'Reboots and service restarts will show this and ask you to confirm.'}
      {#if report.items.some((i) => i.kind === 'vm')}{vmsHandled ? 'The policy shuts the virtual machines down before a reboot.' : 'Shut the virtual machines down neatly first, or add a task for it on the Rules tab.'}{/if}
    </p>
  </section>
{:else}
  <p class="idle" aria-labelledby="busy-h"><span class="ok" aria-hidden="true">✓</span> <b id="busy-h">Idle.</b> Nothing is running that a restart would interrupt. <button class="link" onclick={onrules}>Rules…</button></p>
{/if}

<style>
  .busy {
    padding: 0.8rem 0.95rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    margin-bottom: 1.2rem;
  }
  .busy.on {
    border-color: var(--restart);
    background: var(--restart-bg);
  }
  header {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    margin-bottom: 0.4rem;
  }
  h3 {
    margin: 0;
    font-size: 0.78rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .busy.on h3 {
    color: var(--restart);
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
  }
  li {
    display: flex;
    gap: 0.6rem;
    align-items: baseline;
  }
  .tag {
    flex: none;
    min-width: 4.4rem;
    text-align: center;
    padding: 0.05em 0.5em;
    border-radius: 999px;
    font-size: 0.72rem;
    font-weight: 700;
    background: var(--surface);
    color: var(--restart);
  }
  .what {
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .detail {
    color: var(--muted);
  }
  .note {
    margin: 0.6rem 0 0;
    font-size: 0.84rem;
    color: var(--muted);
  }
  .idle {
    display: flex;
    flex-wrap: wrap;
    gap: 0.35rem;
    align-items: baseline;
    margin: 0 0 1.2rem;
    padding: 0.5rem 0.8rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    color: var(--muted);
    font-size: 0.88rem;
  }
  .idle b {
    color: var(--text);
  }
  .idle .ok {
    color: var(--ok);
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    font-size: 0.86rem;
    font-weight: 600;
    cursor: pointer;
  }
  .link:hover {
    text-decoration: underline;
  }
</style>

<script lang="ts">
  import { mcpWriteHosts } from './api.ts';
  import { agents } from './agents.svelte.ts';
  import { ago } from './derive.ts';
  import type { Host, McpInfo } from './types.ts';

  let { hosts, now, onselect }: { hosts: Host[]; now: number; onselect: (id: string) => void } = $props();

  const remote = $derived(hosts.filter((h) => !h.local));
  const name = (id: string) => hosts.find((h) => h.id === id)?.name ?? id;
  const left = (until: number) => {
    const m = Math.max(0, Math.ceil((until - now / 1000) / 60));
    return m <= 1 ? 'under a minute left' : `${m} min left`;
  };
  const STATE_TEXT: Record<string, string> = { approved: 'Running…', executed: 'Done', denied: 'Denied', expired: 'Expired', failed: 'Failed', pending: 'Waiting' };

  let info = $state<McpInfo | null>(null);
  let writeProblem = $state('');
  let copied = $state('');

  async function writeHosts() {
    writeProblem = '';
    try {
      info = await mcpWriteHosts();
    } catch (e) {
      writeProblem = String(e);
    }
  }

  const claudeLine = $derived(info ? `claude mcp add overseer -- ${info.command} mcp` : '');
  const jsonSnippet = $derived(info ? JSON.stringify({ mcpServers: { overseer: { command: info.command, args: ['mcp'] } } }, null, 2) : '');

  async function copy(label: string, text: string) {
    try {
      await navigator.clipboard.writeText(text);
      copied = label;
      setTimeout(() => (copied = ''), 2000);
    } catch {
      copied = '';
    }
  }

  const pending = $derived(agents.pending);
  const autoCount = $derived(remote.reduce((n, h) => n + (agents.modeOf(h.id, 'apply') === 'auto' ? 1 : 0) + (agents.modeOf(h.id, 'restart') === 'auto' ? 1 : 0), 0));
  // Closed while nothing is going on, so it costs one line; it opens by itself when an agent asks for something.
  let open = $state(false);
  $effect(() => {
    if (pending.length) open = true;
  });
</script>

<details class="agents" aria-label="AI agents" bind:open>
  <summary class="head">
    <span class="eyebrow">AI agents</span>
    {#if pending.length}<span class="count warn">{pending.length} waiting</span>{:else}<span class="muted small">nothing waiting{autoCount ? ` · ${autoCount} setting${autoCount === 1 ? '' : 's'} on run-at-once` : ''}</span>{/if}
  </summary>

  {#if pending.length}
    <ul class="waiting" aria-live="polite">
      {#each pending as r (r.id)}
        <li>
          <div class="what">
            <p class="line"><button class="link" onclick={() => onselect(r.host)}>{name(r.host)}</button> <b>{r.summary}</b></p>
            {#if r.reason}<p class="reason"><span class="tag">Agent says</span> <q>{r.reason}</q> <span class="muted small">(untrusted text from the agent)</span></p>{/if}
            <p class="muted small">Asked {ago(r.requested_at, now)} · {left(r.expires_at)}</p>
          </div>
          <div class="btns">
            <button disabled={agents.working[r.id]} onclick={() => agents.decide(r.id, true)}>Approve and run</button>
            <button class="secondary" disabled={agents.working[r.id]} onclick={() => agents.decide(r.id, false)}>Deny</button>
          </div>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="muted">Nothing is waiting. Agents can read the fleet; anything that changes a server comes here first, unless you set that server to run at once.</p>
  {/if}

  <details class="modes">
    <summary>Which requests wait for you ({remote.length} server{remote.length === 1 ? '' : 's'})</summary>
    <p class="muted small">
      <b>Ask</b> (the default): the request waits here until you approve it. <b>Auto</b>: it runs at once, still recorded. Updates and restarts are set separately, and Auto on one never makes the other automatic. An agent cannot change this.
    </p>
    <table>
      <thead><tr><th>Server</th><th>Install updates</th><th>Restart, reboot, shut down, services</th></tr></thead>
      <tbody>
        {#each remote as h (h.id)}
          <tr>
            <td>{h.name}</td>
            {#each ['apply', 'restart'] as const as cls (cls)}
              <td>
                <select
                  aria-label="{cls === 'apply' ? 'Updates' : 'Restarts'} on {h.name}"
                  class:auto={agents.modeOf(h.id, cls) === 'auto'}
                  value={agents.modeOf(h.id, cls)}
                  onchange={(e) => agents.setMode(h.id, cls, e.currentTarget.value === 'auto' ? 'auto' : 'ask')}
                >
                  <option value="ask">Ask me</option>
                  <option value="auto">Run at once</option>
                </select>
              </td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </details>

  <details class="connect">
    <summary>Connect an agent</summary>
    <p class="muted small">
      The agent talks to <code>overseer mcp</code> on this computer, which reaches your servers over SSH with the keys this app already uses. It has no tool that approves, edits a policy or a mode, holds or interrupts a job, or runs a command. This stops an agent that only has these tools (the usual prompt-injection case). An agent that can run commands as you can do anything you can.
    </p>
    <p><button class="secondary small" onclick={writeHosts}>Write the hosts file</button> {#if info}<span class="muted small">{info.hosts} server{info.hosts === 1 ? '' : 's'} written to <code>{info.hosts_file}</code></span>{/if}</p>
    {#if writeProblem}<p class="problem" role="alert">{writeProblem}</p>{/if}
    {#if info}
      <p class="muted small">Add it to Claude Code:</p>
      <pre>{claudeLine}</pre>
      <p><button class="secondary small" onclick={() => copy('line', claudeLine)}>{copied === 'line' ? 'Copied' : 'Copy'}</button></p>
      <p class="muted small">Or any MCP client, in its JSON settings:</p>
      <pre>{jsonSnippet}</pre>
      <p><button class="secondary small" onclick={() => copy('json', jsonSnippet)}>{copied === 'json' ? 'Copied' : 'Copy'}</button></p>
    {/if}
  </details>

  {#if agents.recent.length}
    <details class="recent">
      <summary>Recent agent requests ({agents.recent.length})</summary>
      <ul class="past">
        {#each agents.recent as r (r.id)}
          <li>
            <span class="state {r.state}">{STATE_TEXT[r.state]}</span>
            <b>{name(r.host)}</b> {r.summary}
            <span class="muted small">· {ago(r.requested_at, now)}{r.decided_by ? ` · ${r.decided_by === 'auto' ? 'ran at once' : `decided in the ${r.decided_by}`}` : ''}{r.job_id ? ` · job ${r.job_id}` : ''}{r.result ? ` · ${r.result}` : ''}</span>
          </li>
        {/each}
      </ul>
    </details>
  {/if}
  {#if agents.problem}<p class="problem" role="alert">{agents.problem}</p>{/if}
</details>

<style>
  .agents {
    padding: 0.85rem 1rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .head {
    cursor: pointer;
    list-style: none;
    display: flex;
    align-items: baseline;
    gap: 0.6rem;
    font-weight: 400;
    font-size: inherit;
  }
  .head .eyebrow {
    margin: 0;
  }
  .eyebrow {
    margin: 0 0 0.5rem;
    font-size: 0.74rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
    font-weight: 700;
  }
  .count {
    margin-left: 0.4rem;
    padding: 0.05em 0.6em;
    border-radius: 999px;
    background: var(--surface-2);
    font-size: 0.72rem;
    letter-spacing: 0;
  }
  .count.warn {
    background: var(--restart-bg);
    color: var(--restart);
  }
  p {
    margin: 0.3rem 0;
  }
  .muted {
    color: var(--muted);
  }
  .small {
    font-size: 0.82rem;
  }
  .waiting {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .waiting li {
    display: flex;
    gap: 1rem;
    align-items: center;
    justify-content: space-between;
    padding: 0.65rem 0.8rem;
    border: 1px solid var(--restart);
    border-radius: var(--radius);
    background: var(--restart-bg);
  }
  .what {
    min-width: 0;
  }
  .line {
    margin: 0;
  }
  .reason {
    margin: 0.25rem 0 0;
    overflow-wrap: anywhere;
  }
  .reason q {
    font-style: italic;
  }
  .tag {
    padding: 0 0.5rem;
    border-radius: 999px;
    background: var(--surface);
    font-size: 0.72rem;
    font-weight: 700;
    color: var(--muted);
  }
  .btns {
    display: flex;
    gap: 0.5rem;
    flex: none;
  }
  button {
    padding: 0.4rem 0.9rem;
    border-radius: 8px;
    border: 1px solid var(--accent);
    background: var(--accent);
    color: var(--accent-text);
    font: inherit;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
  }
  button.secondary {
    background: transparent;
    color: var(--text);
    border-color: var(--border);
  }
  button.small {
    padding: 0.25rem 0.65rem;
    font-size: 0.84rem;
  }
  button.link {
    padding: 0;
    border: 0;
    background: none;
    color: var(--accent);
  }
  button:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }
  details details {
    margin-top: 0.7rem;
  }
  details details > summary {
    cursor: pointer;
    font-weight: 600;
    font-size: 0.9rem;
  }
  .waiting {
    margin-top: 0.6rem !important;
  }
  table {
    border-collapse: collapse;
    margin-top: 0.4rem;
    font-size: 0.9rem;
  }
  th,
  td {
    text-align: left;
    padding: 0.3rem 1.2rem 0.3rem 0;
  }
  th {
    color: var(--muted);
    font-size: 0.76rem;
    font-weight: 600;
  }
  select {
    padding: 0.25rem 0.5rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
  }
  select.auto {
    border-color: var(--restart);
    color: var(--restart);
  }
  pre {
    margin: 0.3rem 0;
    padding: 0.5rem 0.7rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    font-family: var(--mono);
    font-size: 0.8rem;
    overflow-x: auto;
  }
  .past {
    list-style: none;
    margin: 0.4rem 0 0;
    padding: 0;
    font-size: 0.88rem;
  }
  .past li {
    padding: 0.25rem 0;
    border-top: 1px solid var(--border);
    overflow-wrap: anywhere;
  }
  .state {
    margin-right: 0.4rem;
    padding: 0 0.5rem;
    border-radius: 999px;
    font-size: 0.72rem;
    font-weight: 700;
    background: var(--surface-2);
    color: var(--muted);
  }
  .state.executed {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .state.failed,
  .state.denied {
    background: var(--down-bg);
    color: var(--down);
  }
  .problem {
    color: var(--down);
    background: var(--down-bg);
    padding: 0.4rem 0.7rem;
    border-radius: 8px;
  }
</style>

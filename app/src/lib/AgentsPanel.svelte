<script lang="ts">
  import { mcpWriteHosts } from './api.ts';
  import { agents } from './agents.svelte.ts';
  import { ago } from './derive.ts';
  import { LOCKED_CLASSES, MODE_CLASSES } from './services.ts';
  import type { Host, McpInfo, ModeClass } from './types.ts';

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
  const modeIds = MODE_CLASSES.map((c) => c.id as ModeClass);
  const autoCount = $derived(remote.reduce((n, h) => n + modeIds.filter((c) => agents.modeOf(h.id, c) === 'auto').length, 0));
  // Closed while nothing is going on, so it costs one line; it opens by itself when an agent asks for something.
  let open = $state(false);
  $effect(() => {
    if (pending.length) open = true;
  });
</script>

<details class="card agents-details" aria-label="AI agents" bind:open>
  <summary class="agents-head">
    <span class="eyebrow">AI agents</span>
    {#if pending.length}<span class="badge badge-count tone-warn">{pending.length} waiting</span>{:else}<span class="muted small">nothing waiting{autoCount ? ` · ${autoCount} setting${autoCount === 1 ? '' : 's'} on run-at-once` : ''}</span>{/if}
  </summary>

  {#if pending.length}
    <ul class="agents-waiting" aria-live="polite">
      {#each pending as r (r.id)}
        <li>
          <div class="agents-what">
            <p class="agents-p agents-line"><button class="btn btn-link" onclick={() => onselect(r.host)}>{name(r.host)}</button> <b>{r.summary}</b></p>
            {#if r.reason}<p class="agents-p agents-reason"><span class="badge agents-tag">Agent says</span> <q>{r.reason}</q> <span class="muted small">(untrusted text from the agent)</span></p>{/if}
            <p class="agents-p muted small">Asked {ago(r.requested_at, now)} · {left(r.expires_at)}</p>
          </div>
          <div class="agents-btns">
            <button class="btn" disabled={agents.working[r.id]} onclick={() => agents.decide(r.id, true)}>Approve and run</button>
            <button class="btn btn-secondary" disabled={agents.working[r.id]} onclick={() => agents.decide(r.id, false)}>Deny</button>
          </div>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="agents-p muted">Nothing is waiting. Agents can read the fleet; anything that changes a server comes here first, unless you set that server to run at once.</p>
  {/if}

  <details class="agents-details">
    <summary>Which requests wait for you ({remote.length} server{remote.length === 1 ? '' : 's'})</summary>
    <p class="agents-p muted small">
      <b>Ask</b> (the default): the request waits here until you approve it. <b>Auto</b>: it runs at once, still recorded. Each kind is set separately, and Auto on one never makes another automatic. An agent cannot change this.
    </p>
    <ul class="agents-p muted small agents-classes">
      {#each MODE_CLASSES as c (c.id)}<li><b>{c.label}.</b> {c.covers}</li>{/each}
      {#each LOCKED_CLASSES as c (c.id)}<li><b>{c.label}: always ask.</b> {c.covers} There is no run-at-once setting for this kind.</li>{/each}
    </ul>
    <p class="agents-p banner tone-warn small agents-tighten">
      A server that was set to run restarts at once now still asks you first for a critical change: restarting a careful or guarded service, anything on a service your update rules require, and every override of a unit's settings. Everything else keeps its setting.
    </p>
    <table class="agents-table">
      <thead><tr><th class="agents-th">Server</th>{#each MODE_CLASSES as c (c.id)}<th class="agents-th">{c.label}</th>{/each}</tr></thead>
      <tbody>
        {#each remote as h (h.id)}
          <tr>
            <td class="agents-td">{h.name}</td>
            {#each MODE_CLASSES as c (c.id)}
              {@const cls = c.id as ModeClass}
              <td class="agents-td">
                <select class="agents-select"
                  aria-label="{c.label} on {h.name}"
                  class:agents-auto={agents.modeOf(h.id, cls) === 'auto'}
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

  <details class="agents-details">
    <summary>Connect an agent</summary>
    <p class="agents-p muted small">
      The agent talks to <code>overseer mcp</code> on this computer, which reaches your servers over SSH with the keys this app already uses. It has no tool that approves, edits a policy or a mode, holds or interrupts a job, or runs a command. This stops an agent that only has these tools (the usual prompt-injection case). An agent that can run commands as you can do anything you can.
    </p>
    <p class="agents-p"><button class="btn btn-secondary btn-sm" onclick={writeHosts}>Write the hosts file</button> {#if info}<span class="muted small">{info.hosts} server{info.hosts === 1 ? '' : 's'} written to <code>{info.hosts_file}</code></span>{/if}</p>
    {#if writeProblem}<p class="agents-p banner tone-down" role="alert">{writeProblem}</p>{/if}
    {#if info}
      <p class="agents-p muted small">Add it to Claude Code:</p>
      <pre class="agents-pre">{claudeLine}</pre>
      <p class="agents-p"><button class="btn btn-secondary btn-sm" onclick={() => copy('line', claudeLine)}>{copied === 'line' ? 'Copied' : 'Copy'}</button></p>
      <p class="agents-p muted small">Or any MCP client, in its JSON settings:</p>
      <pre class="agents-pre">{jsonSnippet}</pre>
      <p class="agents-p"><button class="btn btn-secondary btn-sm" onclick={() => copy('json', jsonSnippet)}>{copied === 'json' ? 'Copied' : 'Copy'}</button></p>
    {/if}
  </details>

  {#if agents.recent.length}
    <details class="agents-details">
      <summary>Recent agent requests ({agents.recent.length})</summary>
      <ul class="agents-past">
        {#each agents.recent as r (r.id)}
          <li>
            <span class="badge agents-state tone-{r.state}">{STATE_TEXT[r.state]}</span>
            <b>{name(r.host)}</b> {r.summary}
            <span class="muted small">· {ago(r.requested_at, now)}{r.decided_by ? ` · ${r.decided_by === 'auto' ? 'ran at once' : `decided in the ${r.decided_by}`}` : ''}{r.job_id ? ` · job ${r.job_id}` : ''}{r.result ? ` · ${r.result}` : ''}</span>
          </li>
        {/each}
      </ul>
    </details>
  {/if}
  {#if agents.problem}<p class="agents-p banner tone-down" role="alert">{agents.problem}</p>{/if}
</details>

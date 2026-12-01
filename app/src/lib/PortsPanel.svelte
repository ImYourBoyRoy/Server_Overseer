<script lang="ts">
  import { openLink, webProbe } from './api.ts';
  import { groupPorts, linksFor, listensOn, wellKnownPort } from './derive.ts';
  import Panel from './Panel.svelte';
  import type { Link } from './derive.ts';
  import type { PortItem, WebResult } from './types.ts';

  let { hostId, ports, addresses }: { hostId: string; ports: PortItem[]; addresses: string[] } = $props();

  let showLocal = $state(false);
  let query = $state('');
  let notice = $state('');
  let web = $state<Record<string, WebResult>>({});
  let checking = $state(false);
  let checked = $state(false);
  const rows = $derived(groupPorts(ports));
  const visible = $derived(
    (showLocal ? rows : rows.filter((r) => r.scope === 'network')).filter((r) => {
      const q = query.trim().toLowerCase();
      return !q || `${r.port} ${r.process ?? ''} ${wellKnownPort(r.port)}`.toLowerCase().includes(q);
    }),
  );
  const namesHidden = $derived(ports.length > 0 && ports.every((p) => p.process === null));

  /** Find out which listening ports are web pages. Only this host's own addresses are probed. */
  async function checkWeb() {
    checking = true;
    notice = '';
    try {
      const targets: { addr: string; port: number }[] = [];
      for (const r of rows) {
        if (r.proto !== 'tcp' || r.scope !== 'network') continue;
        for (const l of linksFor(r.port, r.addresses.find((a) => a === '0.0.0.0' || a === '::') ?? r.addresses[0] ?? '', addresses).slice(0, 1)) {
          targets.push({ addr: l.address, port: r.port });
        }
      }
      const found = await webProbe(hostId, targets.slice(0, 64));
      web = Object.fromEntries(found.map((w) => [`${w.addr}:${w.port}`, w]));
      checked = true;
      notice = `Checked ${found.length} port(s): ${found.filter((w) => w.kind !== 'none').length} answer as web pages.`;
    } catch (e) {
      notice = String(e);
    } finally {
      checking = false;
    }
  }

  /** What is known about a link: confirmed by the check, or only guessed from the port number. */
  function resolve(l: Link, port: number): { text: string; url: string | null; state: 'web' | 'not-web' | 'guess' | 'plain' } {
    const w = web[`${l.address}:${port}`];
    const host = l.text.replace(/^https?:\/\//, '');
    if (w?.kind === 'http' || w?.kind === 'https') {
      const url = `${w.kind}://${host}`;
      return { text: url, url, state: 'web' };
    }
    if (w) return { text: host, url: null, state: 'not-web' };
    return { text: l.text, url: l.url, state: l.url ? 'guess' : 'plain' };
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text);
      notice = `Copied ${text}`;
    } catch {
      notice = `Could not copy; the address is ${text}`;
    }
  }

  async function open(url: string) {
    try {
      await openLink(url);
    } catch (e) {
      notice = String(e);
    }
  }
</script>

<Panel bare title="Listening ports" count={visible.length} hint="what this host is serving">
  {#snippet actions()}
    <input class="search" type="search" placeholder="Port or program" aria-label="Find a port or program" bind:value={query} />
    <button class="check" onclick={checkWeb} disabled={checking}>{checking ? 'Checking…' : checked ? 'Check again' : 'Find the web pages'}</button>
    <label class="toggle"><input type="checkbox" bind:checked={showLocal} /> Include local-only ({rows.length - rows.filter((r) => r.scope === 'network').length})</label>
  {/snippet}
  {#if visible.length === 0}
    <p class="muted">{query ? `No port matches “${query}”.` : 'Nothing is listening for connections from other machines.'}</p>
  {:else}
    <table>
      <thead><tr><th>Port</th><th>Used by</th><th>Listens on</th><th>Reach it at</th></tr></thead>
      <tbody>
        {#each visible as r (r.proto + r.port + (r.process ?? ''))}
          {@const links = linksFor(r.port, r.addresses.find((a) => a === '0.0.0.0' || a === '::') ?? r.addresses[0] ?? '', addresses)}
          <tr>
            <td class="port">{r.port} <span class="proto">{r.proto}</span></td>
            <td>{#if r.process}{r.process}{:else if wellKnownPort(r.port)}<span class="muted" title="A guess from the port number">{wellKnownPort(r.port)}?</span>{:else}<span class="muted">–</span>{/if}</td>
            <td class="muted">{listensOn(r.addresses, r.scope)}</td>
            <td class="links">
              {#each links.slice(0, 4) as l (l.address)}
                {@const k = resolve(l, r.port)}
                <span class="chip" class:web={k.state === 'web'}>
                  <button class="copy" title="Copy {k.text}" onclick={() => copy(k.text)}>{k.text}</button>
                  {#if k.url}<button class="open" title={k.state === 'web' ? 'Confirmed to answer as a web page' : 'Open in your browser (the web scheme is a guess from the port)'} onclick={() => open(k.url ?? '')}>{k.state === 'web' ? 'Open' : 'Open?'}</button>{/if}
                  {#if k.state === 'not-web'}<span class="nw" title="Nothing answered as a web page">not web</span>{/if}
                </span>
              {/each}
              {#if links.length > 4}<span class="muted">+{links.length - 4} more</span>{/if}
              {#if links.length === 0}<span class="muted">–</span>{/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
  {#if notice}<p class="muted" role="status">{notice}</p>{/if}
  {#if namesHidden}<p class="muted">Program names are hidden for other users' processes, so “Used by” shows what the port number usually means (marked ?). The Overseer daemon, which runs as root, shows the real names.</p>{/if}
  <p class="muted">Links use this server's own addresses. {checked ? '“Open” is shown only for ports that answered as web pages. “Open?” is a guess from the port number.' : 'Press “Find the web pages” to check which ports really are web pages; until then “Open?” is a guess from the port number.'}</p>
</Panel>

<style>
  .toggle {
    font-size: 0.84rem;
    color: var(--muted);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: 0.88rem;
  }
  th,
  td {
    text-align: left;
    padding: 0.3rem 0.5rem;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
  }
  th {
    color: var(--muted);
    font-weight: 600;
  }
  .port {
    font-family: var(--mono);
    font-weight: 600;
  }
  .muted {
    color: var(--muted);
    font-size: 0.84rem;
  }
  .links {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem;
  }
  .chip {
    display: inline-flex;
    border: 1px solid var(--border);
    border-radius: 8px;
    overflow: hidden;
  }
  .chip button {
    border: 0;
    background: var(--surface-2);
    padding: 0.15rem 0.5rem;
    cursor: pointer;
    font-size: 0.8rem;
  }
  .chip .copy {
    font-family: var(--mono);
  }
  .proto {
    color: var(--muted);
    font-family: system-ui, sans-serif;
    font-weight: 400;
    font-size: 0.78rem;
    margin-left: 0.3rem;
  }
  .search {
    min-width: 9rem;
    padding: 0.25rem 0.6rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 0.84rem;
  }
  .check {
    padding: 0.25rem 0.7rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--surface-2);
    cursor: pointer;
    font-size: 0.82rem;
  }
  .chip.web {
    border-color: var(--ok);
  }
  .nw {
    padding: 0.15rem 0.5rem;
    font-size: 0.74rem;
    color: var(--muted);
    background: var(--surface-2);
  }
  .chip .open {
    background: var(--accent);
    color: var(--accent-text);
    font-weight: 600;
  }
</style>

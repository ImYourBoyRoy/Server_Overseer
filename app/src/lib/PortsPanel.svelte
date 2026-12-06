<script lang="ts">
  import { openLink, webProbe } from './api.ts';
  import { messageOf } from './bulkrun.ts';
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
      const webs = found.filter((w) => w.kind !== 'none').length;
      notice = `Checked ${found.length} ${found.length === 1 ? 'port' : 'ports'}: ${webs} ${webs === 1 ? 'answers' : 'answer'} as ${webs === 1 ? 'a web page' : 'web pages'}.`;
    } catch (e) {
      notice = messageOf(e);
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
      notice = messageOf(e);
    }
  }
</script>

<Panel bare title="Listening ports" count={visible.length} hint="what this host is serving">
  {#snippet actions()}
    <input class="ports-search" type="search" placeholder="Port or program" aria-label="Find a port or program" bind:value={query} />
    <button class="btn btn-quiet btn-sm fw-regular" onclick={checkWeb} disabled={checking}>{checking ? 'Checking…' : checked ? 'Check again' : 'Find the web pages'}</button>
    <label class="muted small"><input type="checkbox" bind:checked={showLocal} /> Include local-only ({rows.length - rows.filter((r) => r.scope === 'network').length})</label>
  {/snippet}
  {#if visible.length === 0}
    <p class="muted small">{query ? `No port matches “${query}”.` : 'Nothing is listening for connections from other machines.'}</p>
  {:else}
    <table class="tbl">
      <thead><tr><th scope="col">Port</th><th scope="col">Used by</th><th scope="col">Listens on</th><th scope="col">Reach it at</th></tr></thead>
      <tbody>
        {#each visible as r (r.proto + r.port + (r.process ?? ''))}
          {@const links = linksFor(r.port, r.addresses.find((a) => a === '0.0.0.0' || a === '::') ?? r.addresses[0] ?? '', addresses)}
          <tr>
            <td class="mono ports-port">{r.port} <span class="ports-proto">{r.proto}</span></td>
            <td>{#if r.process}{r.process}{:else if wellKnownPort(r.port)}<span class="muted small" title="A guess from the port number">{wellKnownPort(r.port)}?</span>{:else}<span class="muted small">–</span>{/if}</td>
            <td class="muted small">{listensOn(r.addresses, r.scope)}</td>
            <td class="ports-links">
              {#each links.slice(0, 4) as l (l.address)}
                {@const k = resolve(l, r.port)}
                <span class="split-chip" class:tone-ok={k.state === 'web'}>
                  <button class="mono" title="Copy {k.text}" onclick={() => copy(k.text)}>{k.text}</button>
                  {#if k.url}<button class="is-primary" aria-label="Open {k.text} in your browser{k.state === 'web' ? '' : ' (a guess that it is a web page)'}" title={k.state === 'web' ? 'Confirmed to answer as a web page' : 'Open in your browser (the web scheme is a guess from the port)'} onclick={() => open(k.url ?? '')}>{k.state === 'web' ? 'Open' : 'Open (guess)'}</button>{/if}
                  {#if k.state === 'not-web'}<span class="ports-nw" title="Nothing answered as a web page">not web</span>{/if}
                </span>
              {/each}
              {#if links.length > 4}<span class="muted small">+{links.length - 4} more</span>{/if}
              {#if links.length === 0}<span class="muted small">–</span>{/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
  {#if notice}<p class="muted small" role="status">{notice}</p>{/if}
  {#if namesHidden}<p class="muted small">Program names are hidden for other users' processes, so “Used by” shows what the port number usually means (marked ?). The Overseer daemon, which runs as root, shows the real names.</p>{/if}
  <p class="muted small">Links use this server's own addresses. {checked ? '“Open” is shown only for ports that answered as web pages. “Open (guess)” is a guess from the port number.' : 'Press “Find the web pages” to check which ports really are web pages; until then “Open (guess)” is a guess from the port number.'}</p>
</Panel>

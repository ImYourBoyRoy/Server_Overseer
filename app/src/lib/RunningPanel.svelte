<script lang="ts">
  import { openLink } from './api.ts';
  import { containerState, guessScheme, parseContainerPorts, vmState } from './derive.ts';
  import type { RunState } from './derive.ts';
  import type { ContainerItem, VmItem } from './types.ts';

  let { containers, vms, addresses }: { containers: ContainerItem[]; vms: VmItem[]; addresses: string[] } = $props();

  let query = $state('');
  let notice = $state('');

  const SYMBOL: Record<RunState, string> = { running: '●', unhealthy: '!', restarting: '↻', stopped: '○' };
  const WORD: Record<RunState, string> = { running: 'Running', unhealthy: 'Unhealthy', restarting: 'Restarting', stopped: 'Stopped' };

  const rows = $derived(
    containers
      .filter((c) => {
        const q = query.trim().toLowerCase();
        return !q || `${c.name} ${c.image}`.toLowerCase().includes(q);
      })
      .map((c) => ({ ...c, state: containerState(c.status), published: parseContainerPorts(c.ports) })),
  );
  const up = $derived(containers.filter((c) => containerState(c.status) === 'running').length);
  const vmUp = $derived(vms.filter((v) => vmState(v.state) === 'running').length);
  const first = $derived(addresses[0] ?? '');
  const hostPart = (a: string) => (a.includes(':') ? `[${a}]` : a);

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

<div class="run">
  <p class="summary" aria-live="polite">
    {#if containers.length}<span><b>{up}</b> of {containers.length} container{containers.length === 1 ? '' : 's'} up</span>{/if}
    {#if vms.length}<span><b>{vmUp}</b> of {vms.length} virtual machine{vms.length === 1 ? '' : 's'} running</span>{/if}
  </p>

  {#if vms.length}
    <section aria-labelledby="vm-h">
      <h3 id="vm-h">Virtual machines</h3>
      <ul class="vms">
        {#each vms as vm (vm.name)}
          {@const st = vmState(vm.state)}
          <li class="vm {st}">
            <span class="sym" aria-hidden="true">{SYMBOL[st]}</span>
            <b>{vm.name}</b>
            <span class="state">{vm.state}</span>
          </li>
        {/each}
      </ul>
      <p class="muted">libvirt guests. They are stopped cleanly, from inside, before a reboot by the guest tasks on the Rules tab; individual start and stop is not offered here.</p>
    </section>
  {/if}

  {#if containers.length}
    <section aria-labelledby="c-h">
      <div class="bar">
        <h3 id="c-h">Containers</h3>
        {#if containers.length > 6}<input class="search" type="search" placeholder="Find a container" aria-label="Find a container" bind:value={query} />{/if}
      </div>
      {#if rows.length === 0}
        <p class="muted">No container matches “{query}”.</p>
      {:else}
        <ul class="containers">
          {#each rows as c (c.name)}
            <li class="c {c.state}">
              <div class="id">
                <p class="name"><span class="sym" aria-hidden="true">{SYMBOL[c.state]}</span>{c.name}</p>
                <p class="image">{c.image}</p>
              </div>
              <p class="status"><span class="badge {c.state}">{WORD[c.state]}</span> <span class="muted">{c.status}</span></p>
              <div class="ports">
                {#each c.published as p (p.port + p.proto)}
                  {@const scheme = p.proto === 'tcp' ? guessScheme(p.port) : null}
                  {@const shown = `${hostPart(first)}:${p.port}`}
                  <span class="chip">
                    <button class="copy" title="Copy {shown} (container port {p.target}/{p.proto})" disabled={!first} onclick={() => copy(shown)}>{p.port}{p.proto === 'udp' ? '/udp' : ''}</button>
                    {#if scheme && first && (p.bind === '0.0.0.0' || p.bind === '::' || p.bind === ':' || p.bind === '')}
                      <button class="open" title="Open in your browser (the web scheme is a guess from the port)" onclick={() => open(`${scheme}://${shown}`)}>Open?</button>
                    {/if}
                  </span>
                {/each}
                {#if c.published.length === 0}<span class="muted">no published ports</span>{/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if notice}<p class="muted" role="status">{notice}</p>{/if}
</div>

<style>
  .run {
    display: flex;
    flex-direction: column;
    gap: 1.3rem;
  }
  h3 {
    margin: 0;
    font-size: 0.78rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .summary {
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem 1.4rem;
    color: var(--muted);
  }
  .summary b {
    color: var(--text);
  }
  .muted {
    color: var(--muted);
    font-size: 0.86rem;
    margin: 0.4rem 0 0;
  }
  .bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 1rem;
    margin-bottom: 0.6rem;
  }
  .search {
    min-width: 11rem;
    padding: 0.3rem 0.65rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    font-size: 0.88rem;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .vms {
    margin-top: 0.6rem;
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(14rem, 1fr));
    gap: 0.5rem;
  }
  .vm {
    display: flex;
    align-items: center;
    gap: 0.6rem;
    padding: 0.6rem 0.8rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .state {
    margin-left: auto;
    color: var(--muted);
    font-size: 0.84rem;
  }
  .sym {
    font-size: 0.8rem;
    margin-right: 0.45rem;
    color: var(--loading);
  }
  .vm .sym {
    margin-right: 0;
  }
  .running .sym {
    color: var(--ok);
  }
  .unhealthy .sym {
    color: var(--down);
  }
  .restarting .sym {
    color: var(--restart);
  }

  .containers {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .c {
    display: grid;
    grid-template-columns: minmax(0, 1.3fr) minmax(0, 1.2fr) minmax(0, 1.4fr);
    gap: 0.5rem 1rem;
    align-items: center;
    padding: 0.65rem 0.85rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
  }
  .c.unhealthy {
    border-color: var(--down);
  }
  .c p {
    margin: 0;
  }
  .name {
    font-weight: 650;
    overflow-wrap: anywhere;
  }
  .image {
    color: var(--muted);
    font-family: var(--mono);
    font-size: 0.78rem;
    overflow-wrap: anywhere;
  }
  .status {
    font-size: 0.86rem;
  }
  .badge {
    padding: 0.1em 0.55em;
    border-radius: 999px;
    font-size: 0.76rem;
    font-weight: 650;
    background: var(--loading-bg);
    color: var(--loading);
  }
  .badge.running {
    background: var(--ok-bg);
    color: var(--ok);
  }
  .badge.unhealthy {
    background: var(--down-bg);
    color: var(--down);
  }
  .badge.restarting {
    background: var(--restart-bg);
    color: var(--restart);
  }
  .ports {
    display: flex;
    flex-wrap: wrap;
    gap: 0.3rem;
    font-size: 0.84rem;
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
    color: var(--text);
    padding: 0.15rem 0.55rem;
    cursor: pointer;
    font: inherit;
    font-size: 0.8rem;
  }
  .chip .copy {
    font-family: var(--mono);
  }
  .chip .open {
    background: var(--accent);
    color: var(--accent-text);
    font-weight: 600;
  }
  .chip button:disabled {
    cursor: default;
  }
  @media (max-width: 760px) {
    .c {
      grid-template-columns: 1fr;
    }
  }
</style>

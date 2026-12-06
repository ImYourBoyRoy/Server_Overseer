<script lang="ts">
  import { openLink } from './api.ts';
  import { messageOf } from './bulkrun.ts';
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
      notice = messageOf(e);
    }
  }
</script>

<div class="running-run">
  <p class="running-summary" aria-live="polite">
    {#if containers.length}<span><b>{up}</b> of {containers.length} container{containers.length === 1 ? '' : 's'} up</span>{/if}
    {#if vms.length}<span><b>{vmUp}</b> of {vms.length} virtual machine{vms.length === 1 ? '' : 's'} running</span>{/if}
  </p>

  {#if vms.length}
    <section aria-labelledby="vm-h">
      <h3 class="eyebrow m-0" id="vm-h">Virtual machines</h3>
      <ul class="list-reset running-vms">
        {#each vms as vm (vm.name)}
          {@const st = vmState(vm.state)}
          <li class="running-vm tone-{st}">
            <span class="running-sym" aria-hidden="true">{SYMBOL[st]}</span>
            <b>{vm.name}</b>
            <span class="muted running-state">{vm.state}</span>
          </li>
        {/each}
      </ul>
      <p class="muted running-note">libvirt guests. They are stopped cleanly, from inside, before a reboot by the guest tasks on the Rules tab; individual start and stop is not offered here.</p>
    </section>
  {/if}

  {#if containers.length}
    <section aria-labelledby="c-h">
      <div class="running-bar">
        <h3 class="eyebrow m-0" id="c-h">Containers</h3>
        {#if containers.length > 6}<input class="running-search" type="search" placeholder="Find a container" aria-label="Find a container" bind:value={query} />{/if}
      </div>
      {#if rows.length === 0}
        <p class="muted running-note">No container matches “{query}”.</p>
      {:else}
        <ul class="list-reset running-containers">
          {#each rows as c (c.name)}
            <li class="running-c tone-{c.state}">
              <div>
                <p class="running-name"><span class="running-sym" aria-hidden="true">{SYMBOL[c.state]}</span>{c.name}</p>
                <p class="muted mono running-image">{c.image}</p>
              </div>
              <p class="running-status"><span class="badge running-badge tone-{c.state}">{WORD[c.state]}</span> <span class="muted running-note">{c.status}</span></p>
              <div class="running-ports">
                {#each c.published as p (p.port + p.proto)}
                  {@const scheme = p.proto === 'tcp' ? guessScheme(p.port) : null}
                  {@const shown = `${hostPart(first)}:${p.port}`}
                  <span class="split-chip">
                    <button class="mono" aria-label="Copy {shown} (container port {p.target}/{p.proto})" title="Copy {shown} (container port {p.target}/{p.proto})" disabled={!first} onclick={() => copy(shown)}>{p.port}{p.proto === 'udp' ? '/udp' : ''}</button>
                    {#if scheme && first && (p.bind === '0.0.0.0' || p.bind === '::' || p.bind === ':' || p.bind === '')}
                      <button class="is-primary" aria-label="Open {shown} in your browser (a guess that it is a web page)" title="Open in your browser (the web scheme is a guess from the port)" onclick={() => open(`${scheme}://${shown}`)}>Open (guess)</button>
                    {/if}
                  </span>
                {/each}
                {#if c.published.length === 0}<span class="muted running-note">no published ports</span>{/if}
              </div>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if notice}<p class="muted running-note" role="status">{notice}</p>{/if}
</div>

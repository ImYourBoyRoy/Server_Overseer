<script lang="ts">
  // A server's change timeline, from the copies this app keeps in its database: what changed on the system (kernel,
  // services, listening ports, containers, disks), in its rules and update settings, and in the daemon itself, each
  // with when it was first seen. Rules and update settings can be put back from here, through the daemon, with the
  // revision it expects, so a change made on the server meanwhile is refused instead of overwritten.
  import { ago } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import type { Host, Policy, UpdateSettings } from './types.ts';
  import { configVersions } from './localdata.ts';
  import type { ConfigVersion } from './localdata.ts';
  import { describeChange, KIND_LABEL, restorable, summarize } from './changes.ts';
  import type { ConfigKind } from './changes.ts';
  import ConfirmDialog from './ConfirmDialog.svelte';

  let { host, view, now }: { host: Host; view: HostDaemon; now: number } = $props();

  type Filter = 'all' | ConfigKind;
  let filter = $state<Filter>('all');
  let versions = $state<ConfigVersion[]>([]);
  let loaded = $state(false);
  let problem = $state('');
  let open = $state<Record<number, boolean>>({});

  async function load() {
    try {
      versions = await configVersions(host.id, undefined, 200);
      problem = '';
    } catch (e) {
      problem = String(e);
    } finally {
      loaded = true;
    }
  }
  // Read again whenever the server is read again (a probe or a daemon read adds a version when something changed).
  $effect(() => {
    void host.id;
    void view.policy?.revision;
    void view.settings?.revision;
    void now;
    void load();
  });

  const entries = $derived(
    versions
      .filter((v) => filter === 'all' || v.kind === filter)
      .map((v) => {
        const lines = describeChange(v.kind, v.previous, v.body);
        const notable = lines.some((l) => l.notable);
        return { v, lines, notable, tone: notable ? 'tone-warn' : 'tone-muted' };
      })
      .filter((e) => e.v.previous !== null || filter !== 'all'),
  );
  const first = $derived(versions.length ? Math.min(...versions.map((v) => v.first_seen)) : 0);
  const counts = $derived(
    (['system', 'policy', 'settings', 'daemon'] as ConfigKind[]).map((k) => ({ k, n: versions.filter((v) => v.kind === k && v.previous !== null).length })),
  );
  /** The newest version of each kind is what the server holds now; only older ones can be put back. */
  const newestId = $derived(
    Object.fromEntries((['system', 'policy', 'settings', 'daemon'] as ConfigKind[]).map((k) => [k, Math.max(0, ...versions.filter((v) => v.kind === k).map((v) => v.id))])),
  );
  const when = (sec: number) => new Date(sec * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
  const MARK = { add: '+', remove: '−', change: '~' } as const;

  // ---- putting an older version back ----
  /** What to write back: an older version's content, or (to undo the newest change) the content before it. */
  type Target = { kind: ConfigKind; body: unknown; when: number; undo: boolean };
  let restoring = $state<Target | null>(null);
  let restoreNote = $state('');
  let restoreError = $state('');
  const ready = (k: ConfigKind) => restorable(k) && view.availability === 'ready' && (k === 'policy' ? view.policy !== null : view.settings !== null);
  const canRestore = (v: ConfigVersion) => ready(v.kind) && v.id !== newestId[v.kind];
  const canUndo = (v: ConfigVersion) => ready(v.kind) && v.id === newestId[v.kind] && v.previous !== null;
  const pick = (t: Target) => {
    restoring = t;
    restoreError = '';
    restoreNote = '';
  };
  const restoreLines = $derived(restoring ? describeChange(restoring.kind, restoring.kind === 'policy' ? { policy: view.policy?.policy, hooks: view.policy?.hooks } : view.settings, restoring.body) : []);

  async function restore() {
    const v = restoring;
    if (!v) return;
    restoreError = '';
    const body = v.body as { policy?: Policy; managed?: UpdateSettings } | null;
    const r = v.kind === 'policy' && body?.policy ? await view.savePolicy(body.policy) : v.kind === 'settings' && body?.managed ? await view.saveSettings(body.managed) : { ok: false, error: 'That copy cannot be put back.', stale: false };
    if (r.ok) {
      restoring = null;
      restoreNote = v.undo ? `The last change to ${KIND_LABEL[v.kind].toLowerCase()} on ${host.name} is undone.` : `${KIND_LABEL[v.kind]} on ${host.name} are back to how they were on ${when(v.when)}.`;
      void load();
    } else {
      restoreError = r.stale ? 'The server changed in the meantime, so nothing was written. It has been read again; look at the newest change and try again if you still want this.' : r.error;
    }
  }
</script>

<section class="chg-tab" aria-label="Changes on {host.name}">
  <header class="chg-head">
    <div>
      <h3 class="chg-h">What changed on {host.name}</h3>
      <p class="chg-p muted small">
        {#if first}Kept on this computer since {when(first)}. A change is recorded when the app reads the server and something is different from the last copy.{:else}Recorded on this computer from the next time the app reads this server.{/if}
      </p>
    </div>
    <div class="chg-filters" role="group" aria-label="Show">
      <button type="button" class="chip-btn" aria-pressed={filter === 'all'} onclick={() => (filter = 'all')}>All</button>
      {#each counts as c (c.k)}
        <button type="button" class="chip-btn" aria-pressed={filter === c.k} onclick={() => (filter = c.k)}>{KIND_LABEL[c.k]} <span>{c.n}</span></button>
      {/each}
    </div>
  </header>

  {#if restoreNote}<p class="banner tone-ok" role="status">{restoreNote}</p>{/if}
  {#if problem}<p class="banner tone-down" role="alert">{problem}</p>{/if}

  {#if loaded && entries.length === 0}
    <p class="chg-empty card muted">
      {filter === 'all' ? 'Nothing has changed since the app started keeping copies of this server.' : `No ${KIND_LABEL[filter].toLowerCase()} copies kept yet.`}
    </p>
  {:else}
    <ol class="chg-list">
      {#each entries as { v, lines, notable, tone } (v.id)}
        <li class="chg-item card" class:chg-notable={notable}>
          <div class="chg-row">
            <span class="badge {tone}">{KIND_LABEL[v.kind]}</span>
            <span class="chg-sum">{v.previous === null ? 'First copy kept' : summarize(lines)}</span>
            <span class="chg-when muted small" title={when(v.first_seen)}>{ago(v.first_seen, now)}</span>
          </div>
          {#if lines.length > 1 || (v.previous !== null && lines.length === 1 && lines[0].text !== summarize(lines))}
            <button type="button" class="chg-more btn-link" aria-expanded={!!open[v.id]} onclick={() => (open[v.id] = !open[v.id])}>{open[v.id] ? 'Hide details' : `Show all ${lines.length}`}</button>
          {/if}
          {#if open[v.id]}
            <ul class="chg-lines">
              {#each lines as l, i (i)}
                <li class="chg-line chg-{l.op}" class:chg-flag={l.notable}><span class="chg-mark" aria-hidden="true">{MARK[l.op]}</span>{l.text}</li>
              {/each}
            </ul>
          {/if}
          <div class="chg-foot muted small">
            <span>Seen {when(v.first_seen)}{v.last_seen > v.first_seen ? ` until ${when(v.last_seen)}` : ''}{v.id === newestId[v.kind] ? ' · current' : ''}</span>
            {#if canUndo(v)}<button type="button" class="btn btn-secondary btn-sm" onclick={() => pick({ kind: v.kind, body: v.previous, when: v.first_seen, undo: true })}>Undo this change</button>{/if}
            {#if canRestore(v)}<button type="button" class="btn btn-secondary btn-sm" onclick={() => pick({ kind: v.kind, body: v.body, when: v.first_seen, undo: false })}>Put this version back</button>{/if}
          </div>
        </li>
      {/each}
    </ol>
  {/if}
</section>

<ConfirmDialog open={restoring !== null} title="{restoring?.undo ? 'Undo the last change to' : 'Put back the older'} {restoring ? KIND_LABEL[restoring.kind].toLowerCase() : ''} on {host.name}?" confirmLabel={restoring?.undo ? 'Undo it' : 'Put it back'} onconfirm={restore} oncancel={() => (restoring = null)}>
  {#if restoring}
    <p>This writes the {KIND_LABEL[restoring.kind].toLowerCase()} {host.name} had {restoring.undo ? 'before the change seen on' : 'on'} <b>{when(restoring.when)}</b>, through the daemon. If the server changed since the app last read it, nothing is written.</p>
    {#if restoreLines.length}
      <p class="chg-p">Compared with now:</p>
      <ul class="chg-lines">
        {#each restoreLines as l, i (i)}<li class="chg-line chg-{l.op}" class:chg-flag={l.notable}><span class="chg-mark" aria-hidden="true">{MARK[l.op]}</span>{l.text}</li>{/each}
      </ul>
    {:else}
      <p class="muted">It is the same as what the server has now.</p>
    {/if}
    {#if restoreError}<p class="banner tone-warn" role="alert">{restoreError}</p>{/if}
  {/if}
</ConfirmDialog>

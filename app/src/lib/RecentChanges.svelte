<script lang="ts">
  // The fleet's latest changes, from the app's database: what is different on any server since the last week, the
  // ones worth a second look first. One line each; a click opens that server's Changes tab.
  import { ago } from './derive.ts';
  import type { TabId } from './derive.ts';
  import type { Host } from './types.ts';
  import { fleetChanges } from './localdata.ts';
  import type { ConfigVersion } from './localdata.ts';
  import { describeChange, KIND_LABEL, summarize } from './changes.ts';

  let { hosts, now, onselect }: { hosts: Host[]; now: number; onselect: (id: string, tab?: TabId) => void } = $props();

  const WEEK = 7 * 86400;
  const SHOWN = 6;
  let changes = $state<ConfigVersion[]>([]);
  let all = $state(false);

  $effect(() => {
    const since = Math.floor(now / 1000) - WEEK;
    let live = true;
    fleetChanges(since, 100)
      .then((c) => {
        if (live) changes = c;
      })
      .catch(() => {
        /* no database: no card */
      });
    return () => {
      live = false;
    };
  });

  const name = (id: string) => hosts.find((h) => h.id === id)?.name ?? id;
  const known = $derived(new Set(hosts.map((h) => h.id)));
  const rows = $derived(
    changes
      .filter((c) => known.has(c.host))
      .map((c) => {
        const lines = describeChange(c.kind, c.previous, c.body);
        const notable = lines.some((l) => l.notable);
        return { c, lines, notable, tone: notable ? 'tone-warn' : 'tone-muted', text: summarize(lines) };
      })
      .filter((r) => r.lines.length > 0)
      .sort((a, b) => Number(b.notable) - Number(a.notable) || b.c.first_seen - a.c.first_seen),
  );
  const shown = $derived(all ? rows : rows.slice(0, SHOWN));
  const notable = $derived(rows.filter((r) => r.notable).length);
</script>

{#if rows.length}
  <section class="rchg-card card" aria-label="Recent changes on your servers">
    <div class="rchg-head">
      <span class="eyebrow">Changed this week</span>
      <span class="muted small">{rows.length} change{rows.length === 1 ? '' : 's'}{notable ? ` · ${notable} worth a look` : ''}</span>
    </div>
    <ul class="rchg-list">
      {#each shown as r (r.c.id)}
        <li class="rchg-item">
          <button class="btn-link" onclick={() => onselect(r.c.host, 'changes')}>{name(r.c.host)}</button>
          <span class="rchg-text" class:rchg-flag={r.notable}><span class="badge {r.tone}">{KIND_LABEL[r.c.kind]}</span> {r.text}</span>
          <span class="muted small">{ago(r.c.first_seen, now)}</span>
        </li>
      {/each}
    </ul>
    {#if rows.length > SHOWN}<button class="btn-link btn-sm" onclick={() => (all = !all)}>{all ? 'Show fewer' : `Show all ${rows.length}`}</button>{/if}
  </section>
{/if}

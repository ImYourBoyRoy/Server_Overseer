<script lang="ts">
  import { daemonCall, isCallFailure, schedulePreviewLocal } from './api.ts';
  import { describeFinding, formatRun, formatSkip, hostCanPreview, isRun, orderFindings, runNotes } from './schedule.ts';
  import type { Schedule, SchedulePreview } from './types.ts';

  // Shows what a draft schedule means and when it would run. It owns the call: debounced 350 ms, and an older answer
  // never replaces a newer one. The calendar maths is the daemon's (host path) or this computer's (local command).
  let {
    hostId,
    hostName,
    schedule,
    gap,
    features,
    zone = $bindable(null),
  }: {
    hostId: string;
    hostName: string;
    /** The document to preview, or null when the draft is not complete. */
    schedule: Schedule | null;
    /** Why there is no document yet (shown instead of a preview). */
    gap: string | null;
    /** `status.features` of the connected daemon (absent for an older daemon). */
    features: string[] | undefined;
    /** The zone the server reports as its own, once a preview has said so. */
    zone?: string | null;
  } = $props();

  const COUNTS = [3, 5, 10, 20];
  const hostCan = $derived(hostCanPreview(features));
  let forceLocal = $state(false);
  const useHost = $derived(hostCan && !forceLocal);

  let count = $state(5);
  let preview = $state<SchedulePreview | null>(null);
  let problem = $state('');
  let pending = $state(false);
  let counter = 0;

  const key = $derived(schedule ? JSON.stringify(schedule) : '');

  const failureText = (e: unknown) => (isCallFailure(e) ? e.message : e instanceof Error ? e.message : String(e));

  $effect(() => {
    const k = key;
    const n = count;
    const host = useHost;
    const mine = ++counter;
    if (!k) {
      preview = null;
      problem = '';
      pending = false;
      return;
    }
    pending = true;
    const timer = setTimeout(async () => {
      try {
        const doc = JSON.parse(k) as Schedule;
        let p: SchedulePreview;
        if (host) {
          const r = await daemonCall(hostId, { op: 'schedule_dry_run', target: { kind: 'candidate', schedule: doc }, count: n });
          if (r.kind !== 'schedule_preview') throw new Error('The daemon answered something else than a preview.');
          p = r.preview;
        } else {
          p = await schedulePreviewLocal(doc, n);
        }
        if (mine !== counter) return;
        preview = p;
        problem = '';
        if (p.zone?.host_zone && p.computed_by === 'host') zone = p.zone.host_zone;
      } catch (e) {
        if (mine !== counter) return;
        problem = failureText(e);
      } finally {
        if (mine === counter) pending = false;
      }
    }, 350);
    return () => clearTimeout(timer);
  });

  const ordered = $derived(preview ? orderFindings(preview.findings) : []);
  const errors = $derived(ordered.filter((f) => f.severity === 'error'));
  const others = $derived(ordered.filter((f) => f.severity !== 'error'));
  const source = $derived.by(() => {
    if (!preview) return '';
    if (preview.computed_by === 'local') return 'Computed here, not by the server. The server may use different time zone data.';
    const z = preview.zone;
    const data = z && z.source !== 'none' ? `, time zone data ${z.source}${z.tzdata_version ? ` ${z.tzdata_version}` : ''}` : '';
    return `Computed by this server (${hostName})${data}`;
  });
  const numbered = $derived.by(() => {
    let n = 0;
    return (preview?.items ?? []).map((item) => ({ item, n: isRun(item) ? ++n : 0 }));
  });
</script>

<section class="card sch-preview" aria-labelledby="sch-pv-h-{hostId}" aria-busy={pending}>
  <header class="sch-pv-head">
    <h3 class="sch-h" id="sch-pv-h-{hostId}">What it will do</h3>
    <label class="sch-count">
      <span class="muted">Show the next</span>
      <select bind:value={count} aria-label="How many runs to show">
        {#each COUNTS as c (c)}<option value={c}>{c} runs</option>{/each}
      </select>
    </label>
  </header>

  {#if gap}
    <p class="sch-p muted" role="status">{gap}</p>
  {:else if problem}
    <p class="sch-p tone-down tone-text" role="alert">{problem}</p>
    {#if hostCan && !forceLocal}
      <p class="sch-p"><button class="btn btn-secondary btn-sm" onclick={() => (forceLocal = true)}>Preview on this computer instead</button></p>
    {/if}
  {:else if !preview}
    <p class="sch-p muted" role="status">{pending ? 'Working it out…' : 'Nothing to preview yet.'}</p>
  {:else}
    {#if preview.sentence}
      <p class="sch-sentence" aria-live="polite">{preview.sentence}</p>
    {:else}
      <p class="sch-p muted" aria-live="polite">Fix the errors below to see what this schedule means.</p>
    {/if}
    <p class="sch-source small muted">
      {source}{#if pending} · updating…{/if}
      {#if forceLocal && hostCan}<button class="btn-link" onclick={() => (forceLocal = false)}>Ask the server again</button>{/if}
    </p>

    {#if errors.length}
      <ul class="sch-findings" role="alert" aria-label="Errors">
        {#each errors as f, i (f.code + f.path + i)}
          {@const d = describeFinding(f)}
          <li class="sch-finding tone-down"><span class="sch-icon" aria-hidden="true">{d.icon}</span><span class="sch-fword">{d.word}</span><span class="sch-ffield">{d.field}</span><span class="sch-ftext">{d.text}</span></li>
        {/each}
      </ul>
    {/if}

    {#if preview.valid}
      {#if preview.items.length}
        <div class="sch-tablewrap">
          <table class="tbl sch-table">
            <caption class="sch-caption">Next {preview.runs} {preview.runs === 1 ? 'run' : 'runs'}{preview.more ? ' (more follow)' : ''}</caption>
            <thead>
              <tr><th scope="col">#</th><th scope="col">Local</th><th scope="col">UTC</th><th scope="col">Notes</th></tr>
            </thead>
            <tbody>
              {#each numbered as { item, n }, i (i)}
                {#if isRun(item)}
                  {@const f = formatRun(item)}
                  {@const notes = runNotes(item)}
                  <tr>
                    <th scope="row">{n}</th>
                    <td class="sch-local">{f.local}</td>
                    <td class="sch-utc mono">{f.utc}</td>
                    <td class="small muted">{#each notes as t, j (j)}<span class="sch-note">{t}</span>{/each}</td>
                  </tr>
                {:else}
                  <tr class="sch-skip">
                    <td colspan="4"><span class="sch-lead-icon" aria-hidden="true">⏸</span>{formatSkip(item)}</td>
                  </tr>
                {/if}
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
      {#if preview.never_fires}
        <p class="sch-p banner tone-warn" role="status"><span class="sch-lead-icon" aria-hidden="true">⚠</span><b>Never runs.</b> {preview.never_fires.message}</p>
      {/if}
    {/if}

    {#if others.length}
      <ul class="sch-findings" aria-label="Warnings and notes">
        {#each others as f, i (f.code + f.path + i)}
          {@const d = describeFinding(f)}
          <li class="sch-finding {f.severity === 'warning' ? 'tone-warn' : 'tone-info'}"><span class="sch-icon" aria-hidden="true">{d.icon}</span><span class="sch-fword">{d.word}</span><span class="sch-ffield">{d.field}</span><span class="sch-ftext">{d.text}</span></li>
        {/each}
      </ul>
    {/if}

    {#if preview.content_hash}<p class="sch-hash small muted">Content hash <code>{preview.content_hash}</code></p>{/if}
  {/if}
</section>

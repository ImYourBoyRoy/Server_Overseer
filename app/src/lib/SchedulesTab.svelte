<script lang="ts">
  import type { HostDaemon } from './daemon.svelte.ts';
  import ScheduleBuilder from './ScheduleBuilder.svelte';
  import SchedulePreview from './SchedulePreview.svelte';
  import { draftGap, draftToSchedule, parseDocument, slugId } from './schedule.ts';
  import { scheduleWork } from './schedulework.svelte.ts';
  import type { Host } from './types.ts';

  let { host, view }: { host: Host; view: HostDaemon } = $props();

  // The draft lives in memory only (kept per server while the window is open, so a tab switch does not lose it).
  // Nothing is saved, nothing is sent except a preview request, and nothing fires.
  const work = $derived(scheduleWork(host.id));
  const mode = $derived(work.mode);
  const draft = $derived(work.draft);
  const pasted = $derived(work.pasted);
  let hostZone = $state<string | null>(null);

  const docId = $derived(slugId(draft.title));
  const gap = $derived(mode === 'build' ? draftGap(draft) : null);
  const parsed = $derived(mode === 'paste' ? parseDocument(pasted) : null);
  const schedule = $derived.by(() => {
    if (mode === 'build') return gap ? null : draftToSchedule(draft, docId);
    return parsed && parsed.ok ? parsed.schedule : null;
  });
  const pasteGap = $derived(parsed && !parsed.ok ? parsed.error : null);

  const held = $derived(view.status?.held ?? false);
  const running = $derived(view.status?.running ?? null);
  const busyItems = $derived(view.busyNow?.items.length ?? 0);
  const rightNow = $derived(
    held ? 'The queue is held: new jobs are refused.' : running ? `A job is running: ${running.summary}.` : busyItems ? `${busyItems} ${busyItems === 1 ? 'thing is' : 'things are'} busy on this server.` : 'The queue is open and nothing is busy.',
  );

  // The builder shows the device's saved settings as floors; read them once if the daemon can.
  $effect(() => {
    if (view.availability === 'ready' && view.settingsSupported && !view.settings) void view.loadSettings();
  });
</script>

<div class="sch-tab">
  <p class="banner tone-info sch-banner" role="note"><span class="sch-lead-icon" aria-hidden="true">ℹ</span>This previews a draft. Saving schedules is not available yet.</p>
  <p class="sch-now small muted">Right now on {host.name}: {rightNow}</p>

  <div class="sch-modes" role="group" aria-label="How to write the draft">
    <button type="button" class="chip-btn" aria-pressed={mode === 'build'} onclick={() => (work.mode = 'build')}>Build it</button>
    <button type="button" class="chip-btn" aria-pressed={mode === 'paste'} onclick={() => (work.mode = 'paste')}>Paste a schedule document</button>
  </div>

  <div class="sch-cols">
    {#if mode === 'build'}
      <ScheduleBuilder bind:draft={work.draft} id={host.id} {hostZone} settings={view.settings} />
    {:else}
      <section class="card sch-builder" aria-labelledby="sch-paste-h-{host.id}">
        <h3 class="sch-h" id="sch-paste-h-{host.id}">Paste a schedule document</h3>
        <label class="field">
          The same JSON <code>overseer schedule preview --file</code> reads
          <textarea class="sch-paste" rows="18" bind:value={work.pasted} spellcheck="false" autocomplete="off" aria-describedby="sch-paste-hint-{host.id}"></textarea>
        </label>
        <p class="sch-hint muted" id="sch-paste-hint-{host.id}">Mistakes in the document are explained by the preview. A <code>task</code> step can only be written here.</p>
      </section>
    {/if}
    <SchedulePreview hostId={host.id} hostName={host.name} {schedule} gap={gap ?? pasteGap} features={view.status?.features} bind:zone={hostZone} />
  </div>
</div>

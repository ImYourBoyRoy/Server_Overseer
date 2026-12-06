<script lang="ts">
  import { ago, duration, lineTone } from './derive.ts';
  import type { HostDaemon } from './daemon.svelte.ts';
  import { time } from './format.ts';

  let { view, now }: { view: HostDaemon; now: number } = $props();

  const MAX_LINES = 2000;
  let logEl = $state<HTMLElement>();
  let follow = $state(true);
  let notice = $state('');
  const selected = $derived(view.jobs.find((j) => j.id === view.selectedJob) ?? null);
  const lines = $derived(view.log.length > MAX_LINES ? view.log.slice(-MAX_LINES) : view.log);
  const clipped = $derived(view.logDropped + view.log.length - lines.length);

  const LABEL = { running: 'Running', ok: 'Done', failed: 'Failed', interrupted: 'Stopped' } as const;
  const SYMBOL = { running: '●', ok: '✓', failed: '✕', interrupted: '■' } as const;

  // Open on the job that matters: the running one, else the latest.
  $effect(() => {
    if (view.selectedJob || view.jobs.length === 0) return;
    void view.selectJob((view.jobs.find((j) => j.state === 'running') ?? view.jobs[0]).id);
  });

  // Keep the newest line in view while following.
  $effect(() => {
    void lines.length;
    if (follow && logEl) logEl.scrollTop = logEl.scrollHeight;
  });

  async function copyLog() {
    try {
      await navigator.clipboard.writeText(view.log.join('\n'));
      notice = `Copied ${view.log.length} line${view.log.length === 1 ? '' : 's'}.`;
    } catch {
      notice = 'Could not copy the log.';
    }
  }

  function onscroll() {
    if (!logEl) return;
    // Scrolling up to read pauses following; scrolling back to the end resumes it.
    follow = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 24;
  }
</script>

<div class="alog-activity">
  <nav aria-label="Jobs">
    <h3 class="eyebrow">Jobs</h3>
    {#if view.jobs.length === 0}
      <p class="alog-muted">No jobs have run on this host yet. Updates and restarts you start from the Updates tab show up here.</p>
    {:else}
      <ul class="alog-ul">
        {#each view.jobs as job (job.id)}
          <li>
            <button class="selectable alog-job alog-{job.state}" class:is-selected={job.id === view.selectedJob} aria-current={job.id === view.selectedJob} onclick={() => view.selectJob(job.id)}>
              <span class="alog-sym" aria-hidden="true">{SYMBOL[job.state]}</span>
              <span class="flex-col">
                <span class="alog-what">{job.summary}</span>
                <span class="alog-meta">{LABEL[job.state]} · {ago(job.started, now)} · {duration(job.started, job.ended, now)}</span>
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </nav>

  <section aria-label="Job log">
    {#if selected}
      <header class="alog-header">
        <div>
          <p class="alog-title">{selected.summary}</p>
          <p class="alog-meta">
            <span class="alog-state alog-{selected.state}">{LABEL[selected.state]}</span>
            · started {time(selected.started)} by {selected.requested_by} · {duration(selected.started, selected.ended, now)}{selected.exit !== null ? ` · exit ${selected.exit}` : ''}
          </p>
          {#if selected.note}<p class="alog-note">{selected.note}</p>{/if}
        </div>
        <div class="alog-tools">
          <label><input type="checkbox" bind:checked={follow} /> Follow</label>
          <button class="btn btn-secondary btn-sm" onclick={copyLog} disabled={view.log.length === 0}>Copy log</button>
        </div>
      </header>
      <!-- A scrolling region must be reachable by keyboard so it can be read without a mouse. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre class="alog-log" role="log" tabindex="0" bind:this={logEl} {onscroll} aria-label="Output of {selected.summary}">{#if clipped > 0}<span class="alog-clip">… {clipped} earlier line{clipped === 1 ? '' : 's'} not shown. {view.logDropped > 0 ? `Copy log copies the newest ${view.log.length} only.` : 'Use Copy log for the whole output.'}{'\n'}</span>{/if}{#each lines as line, i (i)}<span class="alog-line alog-{lineTone(line)}">{line}{'\n'}</span>{:else}<span class="alog-clip">No output yet…</span>{/each}</pre>
      {#if notice}<p class="alog-muted" role="status">{notice}</p>{/if}
    {:else}
      <p class="alog-empty">Pick a job to read its output.</p>
    {/if}
  </section>
</div>

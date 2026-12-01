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
  const clipped = $derived(view.log.length - lines.length);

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

<div class="activity">
  <nav class="jobs" aria-label="Jobs">
    <h3>Jobs</h3>
    {#if view.jobs.length === 0}
      <p class="muted">No jobs have run on this host yet. Updates and restarts you start from the Updates tab show up here.</p>
    {:else}
      <ul>
        {#each view.jobs as job (job.id)}
          <li>
            <button class="job {job.state}" class:active={job.id === view.selectedJob} aria-current={job.id === view.selectedJob} onclick={() => view.selectJob(job.id)}>
              <span class="sym" aria-hidden="true">{SYMBOL[job.state]}</span>
              <span class="body">
                <span class="what">{job.summary}</span>
                <span class="meta">{LABEL[job.state]} · {ago(job.started, now)} · {duration(job.started, job.ended, now)}</span>
              </span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </nav>

  <section class="viewer" aria-label="Job log">
    {#if selected}
      <header>
        <div>
          <p class="title">{selected.summary}</p>
          <p class="meta">
            <span class="state {selected.state}">{LABEL[selected.state]}</span>
            · started {time(selected.started)} by {selected.requested_by} · {duration(selected.started, selected.ended, now)}{selected.exit !== null ? ` · exit ${selected.exit}` : ''}
          </p>
          {#if selected.note}<p class="note">{selected.note}</p>{/if}
        </div>
        <div class="tools">
          <label><input type="checkbox" bind:checked={follow} /> Follow</label>
          <button class="secondary" onclick={copyLog} disabled={view.log.length === 0}>Copy log</button>
        </div>
      </header>
      <!-- A scrolling region must be reachable by keyboard so it can be read without a mouse. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre class="log" role="log" tabindex="0" bind:this={logEl} {onscroll} aria-label="Output of {selected.summary}">{#if clipped > 0}<span class="clip">… {clipped} earlier line{clipped === 1 ? '' : 's'} not shown. Use Copy log for the whole output.{'\n'}</span>{/if}{#each lines as line, i (i)}<span class="line {lineTone(line)}">{line}{'\n'}</span>{:else}<span class="clip">No output yet…</span>{/each}</pre>
      {#if notice}<p class="muted" role="status">{notice}</p>{/if}
    {:else}
      <p class="empty">Pick a job to read its output.</p>
    {/if}
  </section>
</div>

<style>
  .activity {
    display: grid;
    grid-template-columns: minmax(14rem, 19rem) minmax(0, 1fr);
    gap: 1.2rem;
    align-items: start;
  }
  @media (max-width: 900px) {
    .activity {
      grid-template-columns: 1fr;
    }
  }
  h3 {
    margin: 0 0 0.5rem;
    font-size: 0.78rem;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .muted,
  .meta {
    color: var(--muted);
    font-size: 0.82rem;
    margin: 0;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 0.35rem;
    max-height: 26rem;
    overflow: auto;
  }
  .job {
    display: flex;
    gap: 0.6rem;
    align-items: flex-start;
    width: 100%;
    text-align: left;
    padding: 0.5rem 0.65rem;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface);
    color: var(--text);
    cursor: pointer;
    font: inherit;
  }
  .job:hover {
    border-color: var(--accent);
  }
  .job.active {
    border-color: var(--accent);
    box-shadow: 0 0 0 1px var(--accent);
  }
  .body {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .what {
    font-size: 0.9rem;
    font-weight: 600;
    overflow-wrap: anywhere;
  }
  .sym {
    width: 1.1rem;
    flex: none;
    text-align: center;
    margin-top: 0.1rem;
  }
  .job.ok .sym,
  .state.ok {
    color: var(--ok);
  }
  .job.failed .sym,
  .state.failed {
    color: var(--down);
  }
  .job.interrupted .sym,
  .state.interrupted {
    color: var(--restart);
  }
  .job.running .sym,
  .state.running {
    color: var(--updates);
  }
  .state {
    font-weight: 650;
  }

  header {
    display: flex;
    justify-content: space-between;
    gap: 1rem;
    align-items: flex-start;
    margin-bottom: 0.6rem;
  }
  .title {
    margin: 0;
    font-weight: 650;
  }
  .note {
    margin: 0.3rem 0 0;
    font-size: 0.86rem;
    color: var(--restart);
  }
  .tools {
    display: flex;
    align-items: center;
    gap: 0.8rem;
    flex: none;
    font-size: 0.86rem;
  }
  .secondary {
    padding: 0.3rem 0.8rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text);
    font: inherit;
    font-size: 0.86rem;
    font-weight: 600;
    cursor: pointer;
  }
  .secondary:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .log {
    margin: 0;
    height: 24rem;
    overflow: auto;
    padding: 0.7rem 0.8rem;
    border-radius: var(--radius);
    border: 1px solid var(--border);
    background: var(--bg);
    font-family: var(--mono);
    font-size: 0.8rem;
    line-height: 1.45;
    white-space: pre-wrap;
    overflow-wrap: anywhere;
    resize: vertical;
  }
  .line.bad {
    color: var(--down);
  }
  .line.warn {
    color: var(--restart);
  }
  .clip {
    color: var(--muted);
  }
  .empty {
    color: var(--muted);
    padding: 2rem 0;
  }
</style>

<script lang="ts">
  import { TASK_KINDS } from './derive.ts';
  import type { PolicyTask } from './types.ts';

  let {
    task = $bindable(),
    phase,
    index,
    count,
    vmNames,
    containerNames,
    hooks,
    onmove,
    onremove,
  }: {
    task: PolicyTask;
    phase: 'before' | 'after';
    index: number;
    count: number;
    vmNames: string[];
    containerNames: string[];
    hooks: string[];
    onmove: (by: -1 | 1) => void;
    onremove: () => void;
  } = $props();

  let showNote = $state(false);
  const info = $derived(TASK_KINDS.find((k) => k.kind === task.action.kind));
  const names = $derived('names' in task.action ? task.action.names.join(', ') : '');
  const noteVisible = $derived(showNote || task.note !== '');

  function setNames(text: string) {
    if ('names' in task.action) task.action.names = text.split(/[\s,]+/).filter(Boolean);
  }
  function setNumber(key: 'max_minutes' | 'timeout_minutes' | 'timeout_secs', text: string) {
    const n = Math.max(1, Math.round(Number(text) || 1));
    if (key in task.action) (task.action as unknown as Record<string, number>)[key] = n;
  }
  function setHook(text: string) {
    if (task.action.kind === 'run_hook') task.action.name = text.trim();
  }
  const when = (ts: number) => (ts ? new Date(ts * 1000).toISOString().slice(0, 16).replace('T', ' ') : '');
</script>

<li class="task" class:off={!task.enabled}>
  <div class="head">
    <input type="checkbox" bind:checked={task.enabled} aria-label="Run this task" title={task.enabled ? 'Turn this task off without deleting it' : 'This task is off'} />
    <input class="title" aria-label="Task title" bind:value={task.title} maxlength="80" />
    <span class="kind">{info?.label}</span>
    <span class="order">
      <button class="icon" onclick={() => onmove(-1)} disabled={index === 0} aria-label="Move up" title="Move up">↑</button>
      <button class="icon" onclick={() => onmove(1)} disabled={index === count - 1} aria-label="Move down" title="Move down">↓</button>
      <button class="icon danger" onclick={onremove} aria-label="Delete this task" title="Delete">✕</button>
    </span>
  </div>

  <div class="fields">
    {#if task.action.kind === 'wait_idle'}
      <label>Wait up to <input type="number" min="1" max="240" value={task.action.max_minutes} oninput={(e) => setNumber('max_minutes', e.currentTarget.value)} /> minutes</label>
    {:else if task.action.kind === 'shutdown_vms' || task.action.kind === 'stop_containers' || task.action.kind === 'start_vms' || task.action.kind === 'start_containers'}
      {@const isVm = task.action.kind === 'shutdown_vms' || task.action.kind === 'start_vms'}
      <label class="grow">{isVm ? 'Virtual machines' : 'Containers'}
        <input value={names} oninput={(e) => setNames(e.currentTarget.value)} list="{isVm ? 'vms' : 'cts'}-{task.id}" placeholder={phase === 'before' ? (isVm ? 'every running machine' : 'every running container') : 'the ones that were running before'} autocomplete="off" spellcheck="false" />
        <datalist id="{isVm ? 'vms' : 'cts'}-{task.id}">{#each isVm ? vmNames : containerNames as n (n)}<option value={n}></option>{/each}</datalist>
      </label>
      {#if task.action.kind === 'shutdown_vms'}<label>Wait up to <input type="number" min="1" max="60" value={task.action.timeout_minutes} oninput={(e) => setNumber('timeout_minutes', e.currentTarget.value)} /> min</label>{/if}
      {#if task.action.kind === 'stop_containers'}<label>Give each <input type="number" min="1" max="1800" value={task.action.timeout_secs} oninput={(e) => setNumber('timeout_secs', e.currentTarget.value)} /> s</label>{/if}
    {:else if task.action.kind === 'run_hook'}
      <label class="grow">Hook
        <input value={task.action.name} oninput={(e) => setHook(e.currentTarget.value)} list="hooks-{task.id}" placeholder="a file in /etc/overseer/hooks" autocomplete="off" spellcheck="false" />
        <datalist id="hooks-{task.id}">{#each hooks as h (h)}<option value={h}></option>{/each}</datalist>
      </label>
      <label>Wait up to <input type="number" min="1" max="120" value={task.action.timeout_minutes} oninput={(e) => setNumber('timeout_minutes', e.currentTarget.value)} /> min</label>
    {/if}
  </div>
  {#if info}<p class="help">{info.help}</p>{/if}

  <div class="foot">
    <label>If it fails
      <select bind:value={task.on_failure}>
        <option value="stop">{phase === 'before' ? 'stop: do not reboot' : 'stop the remaining tasks'}</option>
        <option value="continue">carry on</option>
      </select>
    </label>
    {#if !noteVisible}<button class="link" onclick={() => (showNote = true)}>Add a note</button>{/if}
    {#if task.added_by}<span class="by">Saved by {task.added_by}{task.source ? ` (${task.source})` : ''}{task.added_at ? `, ${when(task.added_at)} UTC` : ''}</span>{/if}
  </div>
  {#if noteVisible}
    <label class="note">Note: why this exists. An agent that edits the policy later reads it.
      <textarea rows="2" bind:value={task.note} maxlength="500"></textarea>
    </label>
  {/if}
</li>

<style>
  .task {
    list-style: none;
    padding: 0.7rem 0.85rem;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    background: var(--surface);
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }
  .task.off {
    opacity: 0.65;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 0.6rem;
  }
  .title {
    flex: 1;
    min-width: 0;
    font-weight: 650;
  }
  .kind {
    flex: none;
    font-size: 0.76rem;
    padding: 0.05em 0.6em;
    border-radius: 999px;
    background: var(--surface-2);
    color: var(--muted);
  }
  .order {
    display: flex;
    gap: 0.2rem;
    flex: none;
  }
  .icon {
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text);
    border-radius: 6px;
    width: 1.8rem;
    height: 1.8rem;
    cursor: pointer;
  }
  .icon.danger {
    color: var(--down);
  }
  .icon:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .fields {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem 1rem;
    align-items: end;
  }
  .fields label,
  .foot label {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    font-size: 0.82rem;
    color: var(--muted);
  }
  .fields label:has(input[type='number']) {
    flex-direction: row;
    align-items: center;
    gap: 0.4rem;
  }
  .grow {
    flex: 1;
    min-width: 14rem;
  }
  .foot {
    display: flex;
    flex-wrap: wrap;
    gap: 0.5rem 1rem;
    align-items: end;
  }
  .foot label {
    flex-direction: row;
    align-items: center;
    gap: 0.4rem;
  }
  .help {
    margin: 0;
    font-size: 0.8rem;
    color: var(--muted);
  }
  .by {
    margin-left: auto;
    font-size: 0.76rem;
    color: var(--muted);
  }
  .note {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    font-size: 0.82rem;
    color: var(--muted);
  }
  input,
  select,
  textarea {
    padding: 0.35rem 0.55rem;
    border-radius: 8px;
    border: 1px solid var(--border);
    background: var(--bg);
    color: var(--text);
    font: inherit;
    min-width: 0;
  }
  input[type='number'] {
    width: 4.6rem;
  }
  input[type='checkbox'] {
    width: auto;
  }
  .link {
    border: 0;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    font-size: 0.82rem;
    font-weight: 600;
    cursor: pointer;
  }
</style>

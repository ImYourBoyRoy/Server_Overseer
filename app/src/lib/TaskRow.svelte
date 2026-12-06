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

<li class="task" class:task-off={!task.enabled}>
  <div class="flex-row">
    <input class="task-input" type="checkbox" bind:checked={task.enabled} aria-label="Run this task" title={task.enabled ? 'Turn this task off without deleting it' : 'This task is off'} />
    <input class="task-input task-title" aria-label="Task title" bind:value={task.title} maxlength="80" />
    <span class="task-kind">{info?.label}</span>
    {#if !task.enabled}<span class="task-kind">Off</span>{/if}
    <span class="task-order">
      <button class="task-icon" onclick={() => onmove(-1)} disabled={index === 0} aria-label="Move up" title="Move up">↑</button>
      <button class="task-icon" onclick={() => onmove(1)} disabled={index === count - 1} aria-label="Move down" title="Move down">↓</button>
      <button class="task-icon task-danger" onclick={onremove} aria-label="Delete this task" title="Delete">✕</button>
    </span>
  </div>

  <div class="task-fields">
    {#if task.action.kind === 'wait_idle'}
      <label>Wait up to <input class="task-input" type="number" min="1" max="240" value={task.action.max_minutes} oninput={(e) => setNumber('max_minutes', e.currentTarget.value)} /> minutes</label>
    {:else if task.action.kind === 'shutdown_vms' || task.action.kind === 'stop_containers' || task.action.kind === 'start_vms' || task.action.kind === 'start_containers'}
      {@const isVm = task.action.kind === 'shutdown_vms' || task.action.kind === 'start_vms'}
      <label class="task-grow">{isVm ? 'Virtual machines' : 'Containers'}
        <input class="task-input" value={names} oninput={(e) => setNames(e.currentTarget.value)} list="{isVm ? 'vms' : 'cts'}-{task.id}" placeholder={phase === 'before' ? (isVm ? 'every running machine' : 'every running container') : 'the ones that were running before'} autocomplete="off" spellcheck="false" />
        <datalist id="{isVm ? 'vms' : 'cts'}-{task.id}">{#each isVm ? vmNames : containerNames as n (n)}<option value={n}></option>{/each}</datalist>
      </label>
      {#if task.action.kind === 'shutdown_vms'}<label>Wait up to <input class="task-input" type="number" min="1" max="60" value={task.action.timeout_minutes} oninput={(e) => setNumber('timeout_minutes', e.currentTarget.value)} /> min</label>{/if}
      {#if task.action.kind === 'stop_containers'}<label>Give each <input class="task-input" type="number" min="1" max="1800" value={task.action.timeout_secs} oninput={(e) => setNumber('timeout_secs', e.currentTarget.value)} /> s</label>{/if}
    {:else if task.action.kind === 'run_hook'}
      <label class="task-grow">Hook
        <input class="task-input" value={task.action.name} oninput={(e) => setHook(e.currentTarget.value)} list="hooks-{task.id}" placeholder="a file in /etc/overseer/hooks" autocomplete="off" spellcheck="false" />
        <datalist id="hooks-{task.id}">{#each hooks as h (h)}<option value={h}></option>{/each}</datalist>
      </label>
      <label>Wait up to <input class="task-input" type="number" min="1" max="120" value={task.action.timeout_minutes} oninput={(e) => setNumber('timeout_minutes', e.currentTarget.value)} /> min</label>
    {/if}
  </div>
  {#if info}<p class="task-help">{info.help}</p>{/if}

  <div class="task-foot">
    <label>If it fails
      <select class="task-select" bind:value={task.on_failure}>
        <option value="stop">{phase === 'before' ? 'stop: do not reboot' : 'stop the remaining tasks'}</option>
        <option value="continue">carry on</option>
      </select>
    </label>
    {#if !noteVisible}<button class="btn-link task-link" onclick={() => (showNote = true)}>Add a note</button>{/if}
    {#if task.added_by}<span class="task-by">Saved by {task.added_by}{task.source ? ` (${task.source})` : ''}{task.added_at ? `, ${when(task.added_at)} UTC` : ''}</span>{/if}
  </div>
  {#if noteVisible}
    <label class="task-note">Note: why this exists. An agent that edits the policy later reads it.
      <textarea class="task-textarea" rows="2" bind:value={task.note} maxlength="500"></textarea>
    </label>
  {/if}
</li>

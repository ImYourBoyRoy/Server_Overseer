<script lang="ts">
  import { rulesReset, rulesSave } from './api.ts';
  import BusyRulesForm from './BusyRulesForm.svelte';
  import type { HostDaemon } from './daemon.svelte.ts';
  import { DEFAULT_RULES, GUEST_HOOKS, TASK_KINDS, guestHookState, newAction, policyChanges, slugify, uniqueTaskId } from './derive.ts';
  import type { TaskKindId } from './derive.ts';
  import ProtectRulesCard from './ProtectRulesCard.svelte';
  import { hostCanManage } from './services.ts';
  import TaskRow from './TaskRow.svelte';
  import type { BusyRules, Host, HostStatus, Policy, PolicyTask } from './types.ts';

  let {
    host,
    status,
    view,
    localRules,
    localSaved,
    onlocalsaved,
    oninstall,
  }: {
    host: Host;
    status: HostStatus;
    view: HostDaemon;
    localRules: BusyRules;
    localSaved: boolean;
    onlocalsaved: (rules: BusyRules, saved: boolean) => void;
    oninstall: () => void;
  } = $props();

  const managed = $derived(view.availability === 'ready' && view.policySupported);
  /** The daemon keeps owner protection rules from `services/3` on; an older one refuses a policy that has them. */
  const protectOk = $derived(hostCanManage(view.status?.features).version >= 3);
  const outdated = $derived(view.availability === 'ready' && !view.policySupported);

  const copy = <T,>(v: T): T => JSON.parse(JSON.stringify(v)) as T;
  let draft = $state<Policy | null>(null);
  let baseRevision = $state(-1);
  let local = $state<BusyRules>(copy(startLocal()));
  let saving = $state(false);
  let error = $state('');
  let notice = $state('');
  let stale = $state(false);

  function startLocal() {
    return localRules;
  }

  const dirty = $derived(managed ? !!draft && !!view.policy && JSON.stringify(draft) !== JSON.stringify(view.policy.policy) : JSON.stringify(local) !== JSON.stringify(localRules));
  const vmNames = $derived(status.vms.map((v) => v.name));
  const containerNames = $derived(status.containers.map((c) => c.name));
  const taskCount = $derived(draft ? draft.before_reboot.length + draft.after_reboot.length : 0);

  function adopt(p: { revision: number; policy: Policy }) {
    draft = copy(p.policy);
    baseRevision = p.revision;
    stale = false;
  }

  // Read the policy when the daemon is there, and follow it when it changes elsewhere (the CLI, an agent) and there are no unsaved edits here.
  $effect(() => {
    if (managed && !view.policy) void view.loadPolicy();
  });
  $effect(() => {
    const p = view.policy;
    if (!managed || !p) return;
    if (draft === null || (p.revision !== baseRevision && !dirty)) adopt(p);
  });

  function addTask(phase: 'before' | 'after', kind: TaskKindId) {
    if (!draft) return;
    const info = TASK_KINDS.find((k) => k.kind === kind);
    const taken = [...draft.before_reboot, ...draft.after_reboot].map((t) => t.id);
    const title = info?.label ?? 'New task';
    const task: PolicyTask = { id: uniqueTaskId(slugify(title), taken), title, note: '', enabled: true, on_failure: 'stop', action: newAction(kind), source: 'window', added_by: '', added_at: 0 };
    (phase === 'before' ? draft.before_reboot : draft.after_reboot).push(task);
  }

  function move(list: PolicyTask[], i: number, by: -1 | 1) {
    const j = i + by;
    if (j < 0 || j >= list.length) return;
    [list[i], list[j]] = [list[j], list[i]];
  }

  async function save() {
    saving = true;
    error = '';
    notice = '';
    try {
      if (managed && draft) {
        const r = await view.savePolicy(copy(draft));
        if (r.ok && view.policy) {
          adopt(view.policy);
          notice = 'Saved. The host follows this from now on, including for a reboot started from anywhere.';
        } else {
          error = r.error;
          stale = r.stale;
        }
      } else {
        await rulesSave(host.id, copy(local));
        onlocalsaved(copy(local), true);
        notice = 'Saved in this window.';
      }
    } catch (e) {
      error = String(e);
    } finally {
      saving = false;
    }
  }

  async function discard() {
    error = '';
    notice = '';
    if (managed && view.policy) adopt(view.policy);
    else local = copy(localRules);
  }

  async function reload() {
    await view.loadPolicy();
    if (view.policy) adopt(view.policy);
    error = '';
  }

  async function useDefaults() {
    try {
      await rulesReset(host.id);
      local = copy(DEFAULT_RULES);
      onlocalsaved(DEFAULT_RULES, false);
      notice = 'This window uses the default rules again.';
    } catch (e) {
      error = String(e);
    }
  }

  const addr = $derived(host.addresses.find((a) => a.enabled)?.addr ?? host.addresses[0]?.addr ?? 'HOST');

  const changes = $derived(managed && draft && view.policy ? policyChanges(view.policy.policy, draft) : []);
  const guest = $derived(guestHookState(view.policy?.hooks ?? [], draft));
  /** Put the guest-stop hook, then the guard, at the end of the before-reboot list (the ones already there stay). */
  function addGuestHooks() {
    if (!draft) return;
    const taken = [...draft.before_reboot, ...draft.after_reboot].map((t) => t.id);
    const add = (name: string, title: string, minutes: number, note: string) => {
      if (draft!.before_reboot.some((t) => t.enabled && t.action.kind === 'run_hook' && t.action.name === name)) return;
      const id = uniqueTaskId(slugify(title), taken);
      taken.push(id);
      draft!.before_reboot.push({ id, title, note, enabled: true, on_failure: 'stop', action: { kind: 'run_hook', name, timeout_minutes: minutes }, source: 'window', added_by: '', added_at: 0 });
    };
    add(GUEST_HOOKS.stop, 'Stop the guests from inside', 10, 'Native shutdown of every guest, then wait for libvirt to say shut off. Nothing is forced.');
    add(GUEST_HOOKS.guard, 'Check every guest is off', 2, 'Refuses the reboot while any guest is still running.');
  }

  let picker = $state<'before' | 'after' | null>(null);
  function pick(phase: 'before' | 'after', kind: TaskKindId) {
    addTask(phase, kind);
    picker = null;
  }
  const vmCount = $derived(status.vms.length);
  const handlesVms = $derived(!!draft && draft.before_reboot.some((t) => t.enabled && (t.action.kind === 'shutdown_vms' || t.action.kind === 'run_hook')));
  const STAGES = $derived(
    draft
      ? [
          { phase: 'before' as const, n: 1, title: 'Before the reboot', hint: 'In this order. A task that fails stops the reboot unless you set it to carry on.', list: draft.before_reboot },
          { phase: 'after' as const, n: 3, title: 'After the reboot', hint: 'Once the host is back, in this order, as a job named “after-reboot tasks”.', list: draft.after_reboot },
        ]
      : [],
  );
</script>

<div class="rules-frame">
<div class="rules-rules">
  {#if outdated}
    <div class="dashed rules-banner tone-warn" role="status">
      <p class="rules-p"><b>The daemon on {host.name} is older than this window</b> and does not know about rules or tasks yet.</p>
      <button class="btn" onclick={oninstall}>Update the daemon…</button>
    </div>
  {:else if !managed}
    <div class="dashed rules-banner" role="status">
      <p class="rules-p"><b>Only this window follows these rules.</b> Install the daemon and the host itself will enforce them, for a reboot started from anywhere, and can run before and after reboot tasks.</p>
      {#if !host.local}<button class="btn" onclick={oninstall}>Install the daemon…</button>{/if}
    </div>
  {:else}
    <p class="rules-p muted text-md">The daemon on <b>{host.name}</b> follows this policy{view.policy ? ` (revision ${view.policy.revision})` : ''}. Changes made here and changes made with <code>overseer task add</code>, by you or by an agent, land in the same place.</p>
  {/if}

  <div class="rules-cols" class:rules-single={!(managed && draft)}>
    {#if managed && draft}
      <div class="rules-col">
        <h2 class="eyebrow m-0">What happens on a reboot</h2>
        <ol class="rules-timeline">
          {#each STAGES as sect (sect.phase)}
            {#if sect.phase === 'after'}
              <li class="rules-stage rules-reboot">
                <span class="rules-num">2</span>
                <div class="card rules-slim">
                  <h3 class="rules-h3">The reboot</h3>
                  <p class="rules-p muted text-md">Overseer asks the host to restart cleanly. Nothing is forced.</p>
                </div>
              </li>
            {/if}
            <li class="rules-stage">
              <span class="rules-num">{sect.n}</span>
              <section class="card" aria-labelledby="t-{sect.phase}">
                <div class="rules-sect-head">
                  <h3 class="rules-h3" id="t-{sect.phase}">{sect.title} <span class="badge badge-count">{sect.list.length}</span></h3>
                  <button class="btn btn-secondary btn-sm" aria-expanded={picker === sect.phase} disabled={sect.list.length >= 20} title={sect.list.length >= 20 ? 'A list holds at most 20 tasks.' : undefined} onclick={() => (picker = picker === sect.phase ? null : sect.phase)}>+ Add task</button>
                </div>
                <p class="rules-p muted text-md">{sect.hint}</p>

                {#if picker === sect.phase}
                  <ul class="rules-picker" aria-label="Choose a task to add">
                    {#each TASK_KINDS.filter((k) => k.when.includes(sect.phase)) as k (k.kind)}
                      <li><button class="rules-choice" onclick={() => pick(sect.phase, k.kind)}><b>{k.label}</b><span>{k.help}</span></button></li>
                    {/each}
                  </ul>
                {/if}

                {#if sect.phase === 'before' && vmCount > 0 && !handlesVms}
                  <div class="rules-tip" role="note">
                    <p class="rules-p"><b>{vmCount} virtual machine{vmCount === 1 ? '' : 's'} on this host</b> ({status.vms.map((v) => v.name).join(', ')}) and nothing here stops {vmCount === 1 ? 'it' : 'them'} cleanly before a reboot.</p>
                    <p class="rules-p muted text-md">Windows guests answer libvirt's shutdown request. macOS guests do not: stop those from inside the guest with a hook. See “Stopping guests cleanly” on this tab.</p>
                    <button class="btn btn-secondary btn-sm" onclick={() => pick('before', 'shutdown_vms')}>Add “Shut down virtual machines”</button>
                  </div>
                {/if}

                {#if sect.list.length === 0}
                  <p class="rules-p dashed rules-empty muted text-md">Nothing {sect.phase === 'before' ? 'before' : 'after'} the reboot.</p>
                {:else}
                  <ul class="rules-tasks">
                    {#each sect.list as t, i (t.id)}
                      <TaskRow bind:task={sect.list[i]} phase={sect.phase} index={i} count={sect.list.length} {vmNames} {containerNames} hooks={view.policy?.hooks ?? []} onmove={(by) => move(sect.list, i, by)} onremove={() => sect.list.splice(i, 1)} />
                    {/each}
                  </ul>
                {/if}
              </section>
            </li>
          {/each}
        </ol>
      </div>
    {/if}

    <div class="rules-col">
      <section class="card" aria-labelledby="busy-rules-h">
        <h3 class="rules-h3" id="busy-rules-h">When is the host busy?</h3>
        <p class="rules-p muted text-md">A restart shows what is running and asks first. Choose what counts.</p>
        {#if managed && draft}
          <BusyRulesForm bind:rules={draft.busy} />
        {:else}
          <BusyRulesForm bind:rules={local} />
          {#if localSaved}<p class="rules-p rules-actions"><button class="btn btn-secondary btn-sm" onclick={useDefaults}>Use the defaults</button></p>{/if}
        {/if}
      </section>

      {#if managed && draft}
        {#if protectOk}
          <ProtectRulesCard bind:draft hostName={host.name} />
        {:else}
          <section class="card" aria-labelledby="protect-h">
            <h3 class="rules-h3" id="protect-h">Services to protect</h3>
            <p class="rules-p muted text-md">The daemon on {host.name} is older than this window and cannot keep protection rules. Update it to add your own.</p>
          </section>
        {/if}
        <section class="card" aria-labelledby="hooks-h">
          <h3 class="rules-h3" id="hooks-h">Hooks installed on the host {#if view.policy?.hooks.length}<span class="badge badge-count">{view.policy.hooks.length}</span>{/if}</h3>
          {#if view.policy?.hooks.length}
            <p class="rules-p rules-chips">{#each view.policy.hooks as h (h)}<code>{h}</code>{/each}</p>
            <p class="rules-p muted text-md">Add one as a “Run a hook” task. Only someone with root on {host.name} can add or change a hook.</p>
          {:else}
            <p class="rules-p muted text-md">None. A hook is your own script. Only someone with root on {host.name} can add one, which is why this window cannot:</p>
            <pre class="rules-pre">sudo install -d -m 0755 /etc/overseer/hooks
sudo install -m 0755 -o root -g root my-script /etc/overseer/hooks/my-script</pre>
          {/if}
          {#each view.policy?.problems ?? [] as p (p)}<p class="rules-p banner tone-down" role="alert">{p}</p>{/each}
        </section>

        <section class="card" aria-labelledby="guests-h">
          <h3 class="rules-h3" id="guests-h">Stopping guests cleanly</h3>
          <p class="rules-p muted text-md">libvirt's “Shut down virtual machines” sends a power-button press. Windows guests honour it; macOS guests do not, and waiting for them is slow. The reliable way is a native shutdown from inside each guest, run by a hook that calls your guest-shutdown tool, then a check that libvirt shows every guest as <i>shut off</i>. Nothing is ever forced: no <code>virsh destroy</code>, no killing QEMU.</p>
          <ul class="rules-checks">
            <li class:rules-ok={guest.stopInstalled}><span aria-hidden="true">{guest.stopInstalled ? '✓' : '○'}</span> <code>{GUEST_HOOKS.stop}</code> hook {guest.stopInstalled ? 'is installed' : 'is not installed'}{#if guest.stopTask} · in the policy{/if}</li>
            <li class:rules-ok={guest.guardInstalled}><span aria-hidden="true">{guest.guardInstalled ? '✓' : '○'}</span> <code>{GUEST_HOOKS.guard}</code> hook {guest.guardInstalled ? 'is installed' : 'is not installed'}{#if guest.guardTask} · in the policy{/if}</li>
          </ul>
          {#if guest.ready}
            <p class="rules-p tone-ok tone-text"><span aria-hidden="true">✓</span> Guests are stopped from inside before a reboot, and checked.</p>
          {:else if guest.canAdd}
            <button class="btn btn-secondary btn-sm" onclick={addGuestHooks}>Add both tasks, in order</button>
          {:else}
            <p class="rules-p muted text-md">Install the hooks on {host.name} first (a person with root, once). Templates and the order are in <code>deploy/hooks/</code> and <code>docs/HOST_SHUTDOWN.md</code>.</p>
          {/if}
        </section>

        <details class="card rules-agent">
          <summary>Let an agent add tasks</summary>
          <p class="rules-p muted text-md">An agent with shell access uses the same typed commands. It can read the policy and add, change or remove tasks, but it cannot run a command or create a hook.</p>
          <pre class="rules-pre">ssh {host.user}@{addr} overseer policy show --json
ssh {host.user}@{addr} overseer task add --when before --kind shutdown-vms \
  --id stop-vms --title "Shut the VMs down" --names guest-a,guest-b \
  --minutes 15 --note "Guests must stop cleanly before the host reboots" --source claude</pre>
        </details>
      {/if}
    </div>
  </div>

  <div class="rules-savebar" class:rules-on={dirty || error || notice}>
    {#if dirty && changes.length && !error}
      <details class="rules-review">
        <summary>Review what will change ({changes.length})</summary>
        <ul>{#each changes as c (c)}<li>{c}</li>{/each}</ul>
      </details>
    {/if}
    {#if error}
      <p class="rules-p tone-down tone-text" role="alert">{error}</p>
    {:else if notice && !dirty}
      <p class="rules-p tone-ok tone-text" role="status">{notice}</p>
    {:else if dirty}
      <p class="rules-p rules-unsaved" role="status">Unsaved changes{changes.length ? ` · ${changes.length} to review` : managed && taskCount ? ` · ${taskCount} task${taskCount === 1 ? '' : 's'}` : ''}</p>
    {/if}
    {#if dirty || error}
      <span class="rules-spacer"></span>
      {#if stale}
        <button class="btn btn-secondary" onclick={reload} disabled={saving}>Reload the current rules (discards my edits)</button>
      {:else}
        <button class="btn btn-secondary" onclick={discard} disabled={saving}>Discard</button>
        <button class="btn" onclick={save} disabled={saving}>{saving ? 'Saving…' : error ? 'Try saving again' : 'Save'}</button>
      {/if}
    {/if}
  </div>
</div>
</div>

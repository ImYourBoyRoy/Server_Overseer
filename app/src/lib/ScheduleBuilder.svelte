<script lang="ts">
  import { deviceFloors } from './derive.ts';
  import { PATTERNS, SKIP_CHOICES, TIMES_MAX, WEEKDAYS, type Draft, type Pattern } from './schedule.ts';
  import type { SettingsInfo, SkipStage, Weekday } from './types.ts';

  let { draft = $bindable(), id, hostZone, settings }: { draft: Draft; id: string; hostZone: string | null; settings: SettingsInfo | null } = $props();

  const floors = $derived(deviceFloors(settings));
  const ZONES = ['UTC', 'host', 'America/New_York', 'America/Chicago', 'America/Denver', 'America/Los_Angeles', 'Europe/London', 'Europe/Berlin', 'Asia/Kolkata', 'Asia/Tokyo', 'Australia/Sydney'];
  const NTHS: { v: number | 'last'; label: string }[] = [
    { v: 1, label: 'first' },
    { v: 2, label: 'second' },
    { v: 3, label: 'third' },
    { v: 4, label: 'fourth' },
    { v: 'last', label: 'last' },
  ];

  const toggleDay = (d: Weekday) => (draft.weekdays = draft.weekdays.includes(d) ? draft.weekdays.filter((x) => x !== d) : [...draft.weekdays, d]);
  const addTime = () => {
    if (draft.times.length < TIMES_MAX) draft.times = [...draft.times, '12:00'];
  };
  const removeTime = (i: number) => (draft.times = draft.times.filter((_, j) => j !== i));
  const addBlackout = () => (draft.blackouts = [...draft.blackouts, { from: '', to: '', why: '' }]);
  const removeBlackout = (i: number) => (draft.blackouts = draft.blackouts.filter((_, j) => j !== i));
  const runs = (s: SkipStage) => !draft.skip.includes(s) && !floors.skip.has(s);
  const setStage = (s: SkipStage, on: boolean) => (draft.skip = on ? draft.skip.filter((x) => x !== s) : [...draft.skip, s]);
  const timesLabel = $derived(draft.pattern === 'once' ? 'Time of day' : 'Times of day');
</script>

<section class="card sch-builder" aria-labelledby="sch-b-h-{id}">
  <h3 class="sch-h" id="sch-b-h-{id}">Describe the schedule</h3>

  <label class="field">
    Name
    <input type="text" bind:value={draft.title} maxlength="80" autocomplete="off" />
  </label>

  <fieldset class="sch-fieldset">
    <legend>When</legend>
    <label class="field">
      Repeats
      <select bind:value={draft.pattern}>
        {#each PATTERNS as p (p.id)}<option value={p.id as Pattern}>{p.label}</option>{/each}
      </select>
    </label>

    {#if draft.pattern === 'weekly'}
      <div class="sch-group" role="group" aria-label="Days of the week">
        {#each WEEKDAYS as d (d.id)}
          <button type="button" class="chip-btn" aria-pressed={draft.weekdays.includes(d.id)} aria-label={d.long} onclick={() => toggleDay(d.id)}>{d.short}</button>
        {/each}
      </div>
    {:else if draft.pattern === 'monthly_days'}
      <label class="field">
        Days of the month
        <input type="text" bind:value={draft.monthDays} placeholder="1, 15, last" autocomplete="off" spellcheck="false" aria-describedby="sch-md-hint-{id}" />
      </label>
      <p class="sch-hint muted" id="sch-md-hint-{id}">Numbers from 1 to 31, or the word last. A day a month does not have (the 31st in April) is skipped that month.</p>
    {:else if draft.pattern === 'monthly_nth'}
      <div class="sch-row">
        <label class="field sch-flush">
          Which
          <select bind:value={draft.nth}>
            {#each NTHS as n (n.v)}<option value={n.v}>{n.label}</option>{/each}
          </select>
        </label>
        <label class="field sch-flush">
          Weekday
          <select bind:value={draft.nthWeekday}>
            {#each WEEKDAYS as d (d.id)}<option value={d.id}>{d.long}</option>{/each}
          </select>
        </label>
      </div>
    {:else if draft.pattern === 'once'}
      <label class="field">
        Date
        <input type="date" bind:value={draft.onceDate} />
      </label>
    {:else if draft.pattern === 'interval'}
      <div class="sch-row">
        <label class="field sch-flush">
          Every (hours)
          <input type="number" min="1" max="168" step="1" bind:value={draft.everyHours} />
        </label>
        <label class="field sch-flush">
          Counting from
          <input type="datetime-local" bind:value={draft.anchor} />
        </label>
      </div>
      <p class="sch-hint muted">Counted in elapsed time from that moment, in the time zone below.</p>
    {/if}

    {#if draft.pattern !== 'interval'}
      <div class="sch-times" role="group" aria-label={timesLabel}>
        {#each draft.times as _, i (i)}
          <span class="sch-time">
            <input type="time" bind:value={draft.times[i]} aria-label="Time {i + 1}" />
            {#if draft.times.length > 1}<button type="button" class="btn btn-secondary btn-mini" aria-label="Remove time {i + 1}" onclick={() => removeTime(i)}>Remove</button>{/if}
          </span>
        {/each}
        {#if draft.pattern !== 'once' || draft.times.length < 1}
          <button type="button" class="btn btn-secondary btn-sm" disabled={draft.times.length >= TIMES_MAX} onclick={addTime}>Add a time</button>
        {/if}
      </div>
    {/if}

    <label class="field sch-zone">
      Time zone
      <input type="text" list="sch-zones-{id}" bind:value={draft.tz} autocomplete="off" spellcheck="false" aria-describedby="sch-tz-hint-{id}" />
      <datalist id="sch-zones-{id}">{#each ZONES as z (z)}<option value={z}></option>{/each}</datalist>
    </label>
    <p class="sch-hint muted" id="sch-tz-hint-{id}">
      UTC, <code>host</code> (the server's own zone), or a name such as America/Chicago.
      {#if hostZone && draft.tz !== hostZone}<button type="button" class="btn-link" onclick={() => (draft.tz = hostZone)}>Use this server's zone, {hostZone}</button>{/if}
    </p>

    <label class="field">
      Random delay (minutes, up to)
      <input type="number" min="0" max="360" step="1" bind:value={draft.jitterMinutes} aria-describedby="sch-j-hint-{id}" />
    </label>
    <p class="sch-hint muted" id="sch-j-hint-{id}">Each run starts at a random moment after the time above, the same one for the same day, so a fleet does not start together.</p>
  </fieldset>

  <fieldset class="sch-fieldset">
    <legend>Limits on when</legend>
    <label class="field-check">
      <input type="checkbox" bind:checked={draft.windowOn} />
      Only start inside a window
    </label>
    {#if draft.windowOn}
      <div class="sch-row">
        <label class="field sch-flush">
          From
          <input type="time" bind:value={draft.windowFrom} />
        </label>
        <label class="field sch-flush">
          To
          <input type="time" bind:value={draft.windowTo} />
        </label>
      </div>
      <p class="sch-hint muted">A window that ends before it starts runs past midnight.</p>
    {/if}

    <div class="sch-blackouts">
      <p class="sch-label">Days it does not run</p>
      {#each draft.blackouts as b, i (i)}
        <div class="sch-row sch-blackout" role="group" aria-label="Blackout {i + 1}">
          <label class="field sch-flush">
            From
            <input type="date" bind:value={b.from} />
          </label>
          <label class="field sch-flush">
            To
            <input type="date" bind:value={b.to} />
          </label>
          <label class="field sch-flush sch-why">
            Reason
            <input type="text" bind:value={b.why} maxlength="80" autocomplete="off" />
          </label>
          <button type="button" class="btn btn-secondary btn-sm" aria-label="Remove blackout {i + 1}" onclick={() => removeBlackout(i)}>Remove</button>
        </div>
      {/each}
      <button type="button" class="btn btn-secondary btn-sm" onclick={addBlackout}>Add days it does not run</button>
    </div>
  </fieldset>

  <fieldset class="sch-fieldset">
    <legend>What it does</legend>
    <label class="field-check"><input type="checkbox" bind:checked={draft.check} /> Check for updates first</label>
    <label class="field-check"><input type="checkbox" bind:checked={draft.install} /> Install updates</label>
    {#if draft.install}
      <div class="sch-sub">
        <label class="field-check">
          <input type="checkbox" checked={draft.safeUpgrade || floors.safe} disabled={floors.safe} onchange={(e) => (draft.safeUpgrade = e.currentTarget.checked)} />
          <span>Safe upgrade, never removes an installed package {#if floors.safe}<span class="badge badge-sq tone-info">set for this device</span>{/if}</span>
        </label>
        {#each SKIP_CHOICES as s (s.id)}
          <label class="field-check">
            <input type="checkbox" checked={runs(s.id)} disabled={floors.skip.has(s.id)} onchange={(e) => setStage(s.id, e.currentTarget.checked)} />
            <span>{s.label} {#if floors.skip.has(s.id)}<span class="badge badge-sq tone-info">turned off for this device</span>{/if} <span class="muted">{s.hint}</span></span>
          </label>
        {/each}
        <p class="sch-hint muted">This device's saved update settings always apply. A schedule can only add to them, never loosen them.</p>
      </div>
    {/if}
    <label class="field-check"><input type="checkbox" bind:checked={draft.restart} /> Restart services that run old code</label>
    <label class="field-check"><input type="checkbox" bind:checked={draft.reboot} /> Reboot, only if one is advised and nothing is busy</label>
    {#if draft.reboot}
      <div class="sch-sub">
        <label class="field">
          At most this many reboots in 7 days
          <input type="number" min="1" max="7" step="1" bind:value={draft.rebootsPerWeek} />
        </label>
        <p class="sch-hint muted">A reboot needs a window of at least 30 minutes; the preview says so if it is missing.</p>
      </div>
    {/if}
  </fieldset>

  <dl class="sch-defaults">
    <dt>Everything else follows the defaults</dt>
    <dd>Starts at most 3 hours late, runs at most 4 hours, at least 1 hour between runs, pauses after 3 failures in a row. If the server was off it catches up once, inside the window, within 3 hours. A failed start is retried every 10 minutes for 90 minutes.</dd>
  </dl>
</section>

// Doing one service action on several servers (docs/SERVICES_MANAGER.md 13.1). The core is pure: it takes what ReadUnit said about
// one server and says what a fleet run would do there, or why it would not, in the host's own words (the generated wording
// table through services.ts). Nothing here talks to a host except the one small reader at the bottom, which takes the call as an
// argument so tests run against scripted fakes.
//
// Three rules the code keeps:
//  * a run NEVER touches a blocked or guarded unit (ssh, tailscaled, the daemon's own units, a rule of the owner): bulk does not
//    restart a lifeline, whatever the action;
//  * a lost reply is never answered by sending the action again: the unit is read, and what it shows decides;
//  * the state a unit was in is recorded before the first write, and an undo restores only a server still in the state the run
//    left it in.

import type { Run, ServiceMeta, Step, StepService, UnitState } from './bulkrun.ts';
import { SERVICE_RUN_FEATURE } from './derive.ts';
import { actionRefusal, BULK_SECOND_TICK, carefulSentence, cliWord, doneWord, effect, hostCanManage, label, noteRefusal, noteSentence, reasonSentence, renderRefusal, unitNameProblem } from './services.ts';
import { RECORD_LIMIT } from './settingscopy.ts';
import type { Call } from './settingscopy.ts';
import type { CallFailure, ServiceAction, UnitInfo } from './types.ts';

// ---- what a unit is doing ----------------------------------------------------------------------------------------

/** The active states that count as "running" for a start, a stop and an undo. */
const UP = ['active', 'activating', 'reloading', 'refreshing'];
export const isUp = (active: string): boolean => UP.includes(active);

/** The part of a unit read that a run records, compares and restores. */
export function stateOf(info: Pick<UnitInfo, 'active' | 'sub' | 'enabled' | 'result' | 'since_unix' | 'main_pid'> & { service_type?: string }): UnitState {
  return { active: info.active, sub: info.sub, enablement: info.enabled ?? '', result: info.result ?? '', since: info.since_unix ?? null, pid: info.main_pid ?? null, unitType: info.service_type ?? '' };
}

/** `active (running)`: systemd's own two words. */
export const stateWords = (s: Pick<UnitState, 'active' | 'sub'>): string => (s.sub && s.sub !== s.active ? `${s.active} (${s.sub})` : s.active || 'unknown');
export const bootWords = (s: Pick<UnitState, 'enablement'>): string => (s.enablement ? `at boot: ${s.enablement}` : 'no boot setting');

export type Dim = 'up' | 'boot';

/** The part of the state an action changes (and an undo restores); none for restart, reload and clear-failure. */
export function dimOf(action: ServiceAction): Dim | null {
  return action === 'start' || action === 'stop' ? 'up' : action === 'enable' || action === 'disable' ? 'boot' : null;
}

/** One word for that part of the state: `up` or `down`, `enabled` (also `enabled-runtime`), `disabled`, or systemd's own word. */
export function dimValue(dim: Dim, s: Pick<UnitState, 'active' | 'enablement'>): string {
  if (dim === 'up') return isUp(s.active) ? 'up' : 'down';
  return s.enablement === 'enabled-runtime' ? 'enabled' : s.enablement;
}

export const needsSecondTick = (action: ServiceAction): boolean => BULK_SECOND_TICK.includes(action);

// ---- the post-condition (docs/SERVICES_MANAGER.md 6.6) -----------------------------------------------------------------

export interface PostCheck {
  ok: boolean;
  text: string;
}

const cap = (s: string) => (s ? s[0].toUpperCase() + s.slice(1) : s);

/** The design's post-condition for one action, read from the unit afterwards. `text` is the line a person reads. */
export function postCondition(unit: string, action: ServiceAction, after: UnitState): PostCheck {
  const now = `${unit} is ${stateWords(after)}, ${bootWords(after)}`;
  const failed = (expected: string) => ({ ok: false, text: `${now}; expected ${expected}. Open its journal on that server.${after.result && after.result !== 'success' ? ` Result: ${after.result}.` : ''}` });
  const good = (extra = '') => ({ ok: true, text: `${cap(doneWord(action))}. ${now}.${extra}` });
  switch (action) {
    case 'start':
    case 'restart':
      // A one-shot that ran and finished is `inactive` with Result=success, and is a good start. A daemon that exited cleanly
      // right after the restart did not come back; an unknown type keeps the lenient reading (the same rule as the daemon's).
      return after.active === 'active' || after.active === 'activating' || (after.active === 'inactive' && after.result === 'success' && (!after.unitType || after.unitType === 'oneshot')) ? good() : failed('it to be running');
    case 'reload':
      return after.active === 'active' && after.result !== 'failed' ? good() : failed('it to still be running');
    case 'stop':
      if (after.active === 'inactive') return good();
      return after.active === 'failed' ? good(' It shows as failed.') : failed('it to be stopped');
    case 'reset_failed':
      return after.active !== 'failed' ? good() : failed('the failure to be cleared');
    case 'enable':
    case 'enable_now':
      return after.enablement === 'enabled' || after.enablement === 'enabled-runtime' ? good() : failed('it to be enabled at boot');
    case 'disable':
    case 'disable_now':
      if (after.enablement === 'disabled') return good();
      return after.enablement === 'static' ? good(' It has no boot setting of its own.') : failed('it to be disabled at boot');
  }
}

/** After a reply was lost and the unit was read again: did the action happen? A restart leaves a new start time or process; a
 * reload leaves no trace, so it is never claimed. Anything else is applied when the unit now shows the result it asked for (the
 * unit was not already so, or the run would have skipped it). */
export function settleLostReply(unit: string, action: ServiceAction, before: UnitState, after: UnitState): 'applied' | 'unknown' {
  if (!postCondition(unit, action, after).ok) return 'unknown';
  if (action === 'reload') return 'unknown';
  if (action === 'restart') {
    const newer = before.since !== null && after.since !== null && after.since > before.since;
    const other = before.pid !== null && after.pid !== null && after.pid !== before.pid;
    return newer || other ? 'applied' : 'unknown';
  }
  return 'applied';
}

// ---- reading one unit on one server --------------------------------------------------------------------------------

export type UnitReadClass = 'missing' | 'busy' | 'unreachable' | 'error';

export interface UnitReadFailure {
  cls: UnitReadClass;
  text: string;
}

export const SERVER_BUSY = 'Not started: a job is running on this server.';

const isFailure = (e: unknown): e is CallFailure => typeof e === 'object' && e !== null && 'kind' in e && 'message' in e;

/** How a read of one unit failed, in the host's own words. A unit that is not there is the answer `does not exist on this host`. */
export function unitReadFailure(e: unknown, unit: string): UnitReadFailure {
  if (!isFailure(e)) return { cls: 'unreachable', text: `Not started: ${e instanceof Error ? e.message : String(e)}` };
  if (e.kind === 'remote') {
    if (e.code === 'refused' && /does not exist/i.test(e.message)) return { cls: 'missing', text: renderRefusal('no_such_unit', { unit }) };
    if (e.code === 'busy' || e.code === 'held') return { cls: 'busy', text: SERVER_BUSY };
    return { cls: 'error', text: e.message };
  }
  return { cls: 'unreachable', text: `Not started: ${e.message}` };
}

export type UnitRead = { ok: true; info: UnitInfo; at: number } | { ok: false; failure: UnitReadFailure; at: number };

/** A fresh `read_unit`; never throws. `race` lets a caller bound the wait. */
export async function readUnitFor(call: Call, host: string, unit: string, nowMs: number, race: <T>(p: Promise<T>) => Promise<T> = (p) => p): Promise<UnitRead> {
  try {
    const r = await race(call(host, { op: 'read_unit', unit }));
    if (r.kind === 'unit') return { ok: true, info: r.unit, at: nowMs };
    return { ok: false, failure: { cls: 'error', text: 'The daemon sent a reply this window does not understand.' }, at: nowMs };
  } catch (e) {
    return { ok: false, failure: unitReadFailure(e, unit), at: nowMs };
  }
}

// ---- what a run does on one server -------------------------------------------------------------------------------

export type SkipWhy = 'old_daemon' | 'missing' | 'blocked' | 'guarded' | 'refused' | 'already' | 'moved_on' | 'busy' | 'unreachable' | 'error';

export interface ServerPlan {
  /** `ready`: the action will be sent. `skip`: nothing is sent, for the reason in `text`. `error`: the server could not be read. */
  state: 'ready' | 'skip' | 'error';
  why: SkipWhy | null;
  /** What will happen there, or why not. A skip that starts with `Not started` is picked up again by "Retry". */
  text: string;
  /** The host files this action in its strictest class (a careful unit, or one the update rules require). */
  careful: boolean;
  /** The host's sentence for a careful unit, shown with the preview. */
  caution: string;
  /** What the unit is now (the start of the write-ahead record). */
  before: UnitState | null;
  /** An undo can put it back (a stop of a running unit, a disable of an enabled one, an enable of a disabled one). */
  restorable: boolean;
}

export interface PlanOptions {
  /** `StatusInfo.features` of the server. */
  features: readonly string[] | null | undefined;
  /** An undo: the state the run left the unit in; anything else means it moved on. */
  holds?: { dim: Dim; value: string };
}

/** The sentence under a guarded unit that bulk will not touch (after the host's own sentence). */
export const GUARDED_NOTE = 'A run on several servers never changes it. Open that server and do it there.';

/** The sentence for an action whose result the unit already has, or empty when the action still applies. */
export function alreadyText(unit: string, action: ServiceAction, s: UnitState): string {
  switch (action) {
    case 'start':
      return isUp(s.active) ? `${unit} is already running; nothing to do.` : '';
    case 'stop':
      return !isUp(s.active) ? `${unit} is already stopped; nothing to do.` : '';
    case 'reset_failed':
      return s.active !== 'failed' ? `${unit} is not failed; nothing to clear.` : '';
    case 'enable':
      return dimValue('boot', s) === 'enabled' ? `${unit} is already enabled at boot; nothing to do.` : '';
    case 'disable':
      return dimValue('boot', s) === 'disabled' ? `${unit} is already disabled at boot; nothing to do.` : '';
    default:
      return '';
  }
}

export const MOVED_ON = 'Moved on: it was changed after the run, so it was left as it is.';
export const ALREADY_BEFORE = 'Already as before the run; nothing to do.';

/** Whether an undo of this action could put the unit back, given what it was. */
export function restorableFrom(action: ServiceAction, before: UnitState): boolean {
  return (action === 'stop' && isUp(before.active)) || (action === 'disable' && dimValue('boot', before) === 'enabled') || (action === 'enable' && dimValue('boot', before) === 'disabled');
}

const skip = (why: SkipWhy, text: string, before: UnitState | null = null): ServerPlan => ({ state: why === 'error' ? 'error' : 'skip', why, text, careful: false, caution: '', before, restorable: false });

/**
 * What one server gets, in the order the design reads it: a daemon without `services/2`, a unit that is not there, a blocked or
 * guarded unit (never touched), what the host says it will not do, an undo that no longer applies, a unit already as asked, and
 * only then a plan to send the action. Pure.
 */
export function planServer(unit: string, action: ServiceAction, read: UnitRead, opt: PlanOptions): ServerPlan {
  if (hostCanManage(opt.features).version < 2) return skip('old_daemon', reasonSentence('old_daemon', { feature: SERVICE_RUN_FEATURE }));
  if (!read.ok) return skip(read.failure.cls, read.failure.text);
  const info = read.info;
  if (!info.actions || info.actions.length === 0) return skip('old_daemon', reasonSentence('old_daemon', { feature: SERVICE_RUN_FEATURE }));
  const before = stateOf(info);
  const p = info.protection;
  if (p?.level === 'blocked') return skip('blocked', noteRefusal(unit, p), before);
  if (p?.level === 'guarded') return skip('guarded', `${unit} is guarded. ${noteSentence(unit, p)} ${GUARDED_NOTE}`, before);
  const st = info.actions.find((a) => a.action === action);
  if (!st) return skip('old_daemon', reasonSentence('old_daemon', { feature: SERVICE_RUN_FEATURE }), before);
  if (!st.allowed) {
    const already = alreadyText(unit, action, before);
    return skip('refused', st.reason ? actionRefusal(unit, st) : already || `${label(action)} is not offered for ${unit} on this server right now.`, before);
  }
  if (opt.holds) {
    const now = dimValue(opt.holds.dim, before);
    if (now !== opt.holds.value) {
      const target = opt.holds.dim === 'up' ? (opt.holds.value === 'down' ? 'up' : 'down') : opt.holds.value === 'enabled' ? 'disabled' : 'enabled';
      return now === target ? skip('already', ALREADY_BEFORE, before) : skip('moved_on', MOVED_ON, before);
    }
  } else {
    const already = alreadyText(unit, action, before);
    if (already) return skip('already', already, before);
  }
  const care = st.reason ? reasonSentence(st.reason, { unit, ...(st.via ? { via: st.via } : {}) }) : '';
  return {
    state: 'ready',
    why: null,
    text: `${cap(stateWords(before))}, ${bootWords(before)}. ${effect(action)}`,
    careful: st.class === 'critical',
    caution: carefulSentence(unit, action, p, care),
    before,
    restorable: restorableFrom(action, before),
  };
}

// ---- confirmation --------------------------------------------------------------------------------------------------

/** A typed phrase for a careful unit only above this many servers (a judgement, as the settings copy's). */
export const TYPED_ABOVE = 3;

export interface ServiceConfirmation {
  /** Servers the action will be sent to. */
  runs: number;
  /** The phrase to type, or empty: one plain click is enough. */
  phrase: string;
  /** Why a phrase is asked for, in plain words. */
  why: string[];
}

/**
 * One plain click for restart, start, reload and clear-failure. A typed phrase only for stop, disable and enable (the second
 * tick), or when a careful unit is involved on more than 3 servers. The phrase is `<action> <unit> on N servers`.
 */
export function confirmation(unit: string, action: ServiceAction, plans: Pick<ServerPlan, 'state' | 'careful'>[]): ServiceConfirmation {
  const ready = plans.filter((p) => p.state === 'ready');
  const why: string[] = [];
  if (needsSecondTick(action)) why.push(`${label(action).toLowerCase()} takes something away until someone puts it back`);
  if (ready.filter((p) => p.careful).length > TYPED_ABOVE) why.push(`${unit} is a careful unit on more than ${TYPED_ABOVE} servers`);
  const n = ready.length;
  return { runs: n, phrase: why.length ? `${cliWord(action)} ${unit} on ${n} server${n === 1 ? '' : 's'}` : '', why };
}

// ---- the record kept for undo ---------------------------------------------------------------------------------------

/** The backend refuses a run record above 96 KiB, and the window swallows a failed history save: that would silently remove undo.
 * So the dialog measures first and refuses above the settings copy's limit. */
export const RECORD_BYTES_LIMIT = RECORD_LIMIT;

export function recordBytes(targets: { host: string; name: string; unit: string; action: ServiceAction; before: UnitState }[]): number {
  const step = (t: (typeof targets)[number]) =>
    JSON.stringify({ host: t.host, name: t.name, state: 'running', text: 'Waiting for a free slot.', startedAt: 0, endedAt: 0, svc: { unit: t.unit, action: t.action, before: t.before, after: t.before } }).length + 300;
  return 1024 + targets.reduce((n, t) => n + step(t), 0);
}

/** Empty when the record fits; else the sentence to show instead of Start. */
export function recordProblem(targets: Parameters<typeof recordBytes>[0]): string {
  return recordBytes(targets) > RECORD_BYTES_LIMIT ? 'Too much to record for undo; choose fewer servers at once.' : '';
}

// ---- undo ------------------------------------------------------------------------------------------------------------

export interface Inverse {
  action: ServiceAction;
  /** The state the run left the unit in, which an undo needs to find it in. */
  holds: NonNullable<ServiceMeta['holds']>;
}

/** What puts a step's unit back, or null when nothing does (restart, reload, start, a unit that was already so, no recorded result). */
export function inverseOf(svc: StepService): Inverse | null {
  if (!svc.after) return null;
  const { action, before, after } = svc;
  if (action === 'stop' && isUp(before.active) && !isUp(after.active)) return { action: 'start', holds: { dim: 'up', value: 'down' } };
  if (action === 'disable' && dimValue('boot', before) === 'enabled' && dimValue('boot', after) === 'disabled') return { action: 'enable', holds: { dim: 'boot', value: 'disabled' } };
  if (action === 'enable' && dimValue('boot', before) === 'disabled' && dimValue('boot', after) === 'enabled') return { action: 'disable', holds: { dim: 'boot', value: 'enabled' } };
  return null;
}

/** The steps of a finished run an undo can act on: the server did the action (`ok`) and the host confirmed the state it left. */
export function undoSteps(run: Pick<Run, 'kind' | 'steps'>, hosts: string[] = []): Step[] {
  if (run.kind !== 'service') return [];
  return run.steps.filter((s) => s.state === 'ok' && s.svc && inverseOf(s.svc) && (hosts.length === 0 || hosts.includes(s.host)));
}

/** "Undo this run" is offered once the run has ended and at least one server can be put back. */
export function undoable(run: Pick<Run, 'kind' | 'state' | 'steps'>): boolean {
  return run.kind === 'service' && run.state !== 'running' && undoSteps(run).length > 0;
}

// ---- the units to choose from ----------------------------------------------------------------------------------------

export interface UnitChoice {
  unit: string;
  /** On how many of the chosen servers the last check saw it. */
  count: number;
}

/** The units seen across these servers by their last status check, most widespread first, then by name. A name the daemon would
 * refuse is left out (the probe lists more kinds than a run can act on). */
export function unitChoices(statuses: Record<string, { services?: { unit: string }[]; timers?: { unit: string }[] } | undefined>, hostIds: string[]): UnitChoice[] {
  const seen = new Map<string, number>();
  for (const id of hostIds) {
    const s = statuses[id];
    const names = new Set([...(s?.services ?? []), ...(s?.timers ?? [])].map((i) => i.unit));
    for (const n of names) if (!unitNameProblem(n)) seen.set(n, (seen.get(n) ?? 0) + 1);
  }
  return [...seen].map(([unit, count]) => ({ unit, count })).sort((a, b) => b.count - a.count || a.unit.localeCompare(b.unit));
}

// `unitNameProblem` lives in services.ts beside `serviceBulk`; it is re-exported here for the dialog's one import.
export { unitNameProblem };

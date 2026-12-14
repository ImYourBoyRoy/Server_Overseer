// The service manager's wording and decisions, as pure functions (no Svelte, no DOM). Every sentence a person reads about
// a service action comes from `generated/service-table.json`, which is written by the daemon's own Rust table
// (`scripts/gen-service-table.sh`), so the app, the CLI and the agent tools say the same thing. "The host decides, the
// surfaces only render": which actions a row offers is `UnitRow.allowed`, computed on the host; nothing here keeps a
// protection list or an effect sentence of its own.
//
// Export names beginning `service` + a capital letter are exactly the `app` fields of the table's capability rows
// (`services.parity.test.ts` holds that); every other helper is named otherwise.

import { daemonCall } from './api.ts';
import table from './generated/service-table.json' with { type: 'json' };
import type { ActionState, ApprovalClass, JournalLine, Operation, Policy, ProtectRule, Protection, ProtectionLevel, ProtectionNote, Reply, ServiceAction, ServiceItem, UnitFilter, UnitInfo, UnitKind, UnitRow, UnitSetting } from './types.ts';
import { ACTIONS } from './types.ts';

// ---- the generated table -----------------------------------------------------------------------------

export interface ActionWords {
  action: ServiceAction;
  cli: string;
  done: string;
  effect: string;
  label: string;
}

export interface ReasonWords {
  id: string;
  params: string[];
  protection: boolean;
  sentence: string;
  short: string;
}

export interface Capability {
  action: ServiceAction | null;
  app: string;
  built: boolean;
  id: string;
  op: string;
  phase: string;
  since: string;
  params: { name: string }[];
}

export interface ClassWords {
  id: ApprovalClass;
  label: string;
  covers: string;
  /** False for the classes that always wait for a person. */
  auto: boolean;
}

export interface ConfirmWords {
  id: string;
  params: string[];
  sentence: string;
}

export interface ServiceTable {
  actions: ActionWords[];
  capabilities: Capability[];
  classes: ClassWords[];
  confirmations: ConfirmWords[];
  features: string[];
  guard_rescue_secs: number;
  reasons: ReasonWords[];
}

/** The table as generated. Typed by hand here because a JSON import only knows its own shape. */
export const TABLE = table as unknown as ServiceTable;

const ACTION_BY_NAME = new Map<string, ActionWords>(TABLE.actions.map((a) => [a.action, a]));
const REASON_BY_ID = new Map<string, ReasonWords>(TABLE.reasons.map((r) => [r.id, r]));

/** Every action the wire knows, in the table's order. */
export const ALL_ACTIONS: ServiceAction[] = TABLE.actions.map((a) => a.action);

/** Whether this window knows the action at all (a newer daemon may add one). */
export function isAction(name: string): name is ServiceAction {
  return Object.hasOwn(ACTIONS, name);
}

/** The actions a screen may offer a button for: every action this window knows (a newer daemon may add one it does not). */
export function offerable(action: string): action is ServiceAction {
  return isAction(action);
}

// ---- words ------------------------------------------------------------------------------------------

/** The button and menu word: `Restart`, `Clear failure`, `Enable at boot`. */
export function label(action: ServiceAction): string {
  return ACTION_BY_NAME.get(action)?.label ?? action;
}

/** The one-sentence effect shown in the confirmation. */
export function effect(action: ServiceAction): string {
  return ACTION_BY_NAME.get(action)?.effect ?? '';
}

/** The past-tense word for a result line: `restarted`. */
export function doneWord(action: ServiceAction): string {
  return ACTION_BY_NAME.get(action)?.done ?? action;
}

/** The command-line form: `reset-failed`, `enable --now`. */
export function cliWord(action: ServiceAction): string {
  return ACTION_BY_NAME.get(action)?.cli ?? action;
}

/**
 * `{name}` substitution only: a name is lowercase letters and underscores; an unknown name is left as it is; a brace that
 * does not open a name stays literal. The same algorithm as Rust's `render`, held equal by `service_wording.json`.
 */
export function render(template: string, params: Record<string, string> = {}): string {
  let out = '';
  let rest = template;
  for (;;) {
    const open = rest.indexOf('{');
    if (open < 0) break;
    out += rest.slice(0, open);
    const after = rest.slice(open + 1);
    const close = after.indexOf('}');
    const name = close >= 0 ? after.slice(0, close) : '';
    if (close >= 0 && name !== '' && /^[a-z_]+$/.test(name)) {
      out += Object.hasOwn(params, name) ? params[name] : rest.slice(open, open + close + 2);
      rest = after.slice(close + 1);
    } else {
      out += '{';
      rest = after;
    }
  }
  return out + rest;
}

/** The words of a reason. An id this window does not know (from a newer daemon) gets the generic `unknown` row. */
export function reasonWords(id: string): ReasonWords {
  return REASON_BY_ID.get(id) ?? (REASON_BY_ID.get('unknown') as ReasonWords);
}

/** True when the table lists the id (a newer daemon may send one it does not). */
export function knownReason(id: string): boolean {
  return REASON_BY_ID.has(id);
}

/** The sentence of a reason with its parameters, never prefixed. */
export function reasonSentence(id: string, params: Record<string, string> = {}): string {
  return render(reasonWords(id).sentence, params);
}

/** The short form for a notes column or a tooltip; empty for reasons that only ever stand as a full sentence. */
export function reasonShort(id: string): string {
  return reasonWords(id).short;
}

/**
 * The refusal a person reads. A protection reason is `"{unit} cannot be controlled from here. {sentence}"` (or `changed`
 * for an override edit); every other reason stands alone. Same text as Rust's `refusal_for`.
 */
export function renderRefusal(reasonId: string, params: Record<string, string> = {}, override = false): string {
  const words = reasonWords(reasonId);
  const sentence = render(words.sentence, params);
  if (!words.protection) return sentence;
  const unit = Object.hasOwn(params, 'unit') ? params.unit : 'This unit';
  return `${unit} cannot be ${override ? 'changed' : 'controlled'} from here. ${sentence}`;
}

/**
 * The sentence an override edit is confirmed with. The same text as Rust's `confirmation`, held equal by
 * `service_wording.json`. There is no typed phrase for services: a person confirms with one click.
 */
export function confirmation(id: 'override_set' | 'override_remove', params: Record<string, string>): string {
  const words = TABLE.confirmations.find((c) => c.id === id);
  return words ? render(words.sentence, params) : '';
}

/** How a list of settings reads inside a confirmation: `Service.Nice = 5`; an empty value is a reset. Same as Rust's `settings_words`. */
export function settingsWords(settings: readonly UnitSetting[]): string {
  return settings.map((s) => (s.value === '' ? `${s.section}.${s.key} reset to its default` : `${s.section}.${s.key} = ${s.value}`)).join(', ');
}

/** The sentence under a restart that needs care (ssh, tailscaled): what happens and how it recovers. Empty for any other action. */
export function guardedRestartSentence(unit: string): string {
  return reasonSentence('guarded_restart', { unit });
}

/** How long the host waits before it starts a guarded unit again by itself. */
export const GUARD_RESCUE_SECS: number = TABLE.guard_rescue_secs;

/** The approval class an action falls in on a unit, as the host computed it; `restart` when the host did not say. */
export function classOf(states: readonly ActionState[] | undefined, action: string): ApprovalClass {
  return states?.find((a) => a.action === action)?.class ?? 'restart';
}

/** The classes a person can set to run at once, with their words. */
export const MODE_CLASSES: ClassWords[] = TABLE.classes.filter((c) => c.auto);

/** The classes that never run at once. */
export const LOCKED_CLASSES: ClassWords[] = TABLE.classes.filter((c) => !c.auto && c.id !== 'access');

/**
 * What a person is told in the confirmation, beyond the action's own effect: the guarded-restart sentence (how it recovers),
 * or the host's caution for a careful unit. Empty when there is nothing more to say. `care` is the host's own per-action
 * sentence when the drawer has it.
 */
export function carefulSentence(unit: string, action: ServiceAction, protection: Pick<ProtectionNote, 'level' | 'reason' | 'via'> | null | undefined, care = ''): string {
  if (care) return care;
  if (protection?.level === 'guarded' && action === 'restart') return guardedRestartSentence(unit);
  if (protection?.level === 'warn') return noteSentence(unit, protection);
  return '';
}

/** The parameters a note's sentence needs: the row's name as `unit`, and the note's `via` (a unit, or the port). */
export function noteParams(unit: string, note: { via?: string | null } | null | undefined): Record<string, string> {
  const p: Record<string, string> = { unit };
  if (note?.via) p.via = note.via;
  return p;
}

/** The sentence a protection note carries for this unit (no prefix). */
export function noteSentence(unit: string, note: ProtectionNote): string {
  return reasonSentence(note.reason, noteParams(unit, note));
}

/** The refusal sentence for a unit's note: what a blocked unit shows instead of a button. */
export function noteRefusal(unit: string, note: ProtectionNote): string {
  return renderRefusal(note.reason, noteParams(unit, note));
}

/** The sentence for one action that is not allowed (or allowed with care) on a unit. */
export function actionRefusal(unit: string, state: ActionState): string {
  if (!state.reason) return '';
  return renderRefusal(state.reason, noteParams(unit, state));
}

// ---- gating by what the host can do -----------------------------------------------------------------

export interface HostCaps {
  /** The highest `services/N` the host reported; 0 for a daemon that predates the service manager. */
  version: number;
  /** `list_units` and the extended unit details. */
  list: boolean;
  /** `read_journal`. */
  journal: boolean;
}

/** What a host's daemon can do, read from `StatusInfo.features`. An absent list is an older daemon. */
export function hostCanManage(features: readonly string[] | null | undefined): HostCaps {
  let version = 0;
  for (const f of features ?? []) {
    const m = /^services\/(\d+)$/.exec(f);
    if (m) version = Math.max(version, Number(m[1]));
  }
  return { version, list: version >= 1, journal: version >= 1 };
}

/** What the table says an action needs: `baseline` (any daemon) or `services/N`. */
export function requiredFeature(action: ServiceAction): string {
  return TABLE.capabilities.find((c) => c.action === action)?.since ?? 'baseline';
}

/** Whether a host with these features understands the action. */
export function hostSupports(features: readonly string[] | null | undefined, action: ServiceAction): boolean {
  const need = requiredFeature(action);
  if (need === 'baseline') return true;
  const m = /^services\/(\d+)$/.exec(need);
  return m ? hostCanManage(features).version >= Number(m[1]) : false;
}

/** The sentence for an action the host is too old for. */
export function oldDaemonSentence(action: ServiceAction): string {
  return reasonSentence('old_daemon', { feature: requiredFeature(action) });
}

/** The actions a row offers on a host with these features: the host's own list, minus planned ones and ones it is too old for. */
export function offeredActions(row: Pick<UnitRow, 'allowed'>, features: readonly string[] | null | undefined): ServiceAction[] {
  return row.allowed.filter((a) => offerable(a) && hostSupports(features, a));
}

// ---- the filter and the list ------------------------------------------------------------------------

/**
 * Does this row pass the filter? `limit` is not applied here. The same function as Rust's `UnitFilter::matches`, held
 * equal by `service_filter.json`.
 */
export function matchesUnit(filter: UnitFilter, row: Pick<UnitRow, 'name' | 'kind' | 'active' | 'sub' | 'enablement' | 'description' | 'needs_restart' | 'has_override' | 'protection'>): boolean {
  if (filter.kinds && filter.kinds.length > 0 && !filter.kinds.includes(row.kind)) return false;
  const state = filter.state ?? 'all';
  if (state === 'running' && !(row.active === 'active' && row.sub === 'running')) return false;
  if (state === 'active' && row.active !== 'active') return false;
  if (state === 'failed' && row.active !== 'failed') return false;
  if (state === 'inactive' && row.active !== 'inactive') return false;
  if (filter.enablement) {
    const ok = filter.enablement === 'enabled' ? row.enablement === 'enabled' || row.enablement === 'enabled-runtime' : row.enablement === filter.enablement;
    if (!ok) return false;
  }
  if (filter.query) {
    const q = asciiLower(filter.query);
    if (!asciiLower(row.name).includes(q) && !asciiLower(row.description).includes(q)) return false;
  }
  if (filter.needs_restart && row.needs_restart !== true) return false;
  if (filter.overridden && !row.has_override) return false;
  if (filter.protected && !row.protection) return false;
  return true;
}

/** Lower-case ASCII letters only, as Rust's `to_ascii_lowercase` does, so a non-ASCII letter never changes a match. */
function asciiLower(s: string): string {
  return s.replace(/[A-Z]/g, (c) => c.toLowerCase());
}

/** What the app asks the host for on open: the newest 1,500 rows with restart flags; every chip narrows this instantly. */
export const LIST_FILTER: UnitFilter = { limit: 1500, restart_flags: true };

/** How a list is cut into groups. */
export type GroupBy = 'none' | 'state' | 'kind' | 'origin';

export const GROUP_LABELS: Record<GroupBy, string> = { none: 'No grouping', state: 'By state', kind: 'By kind', origin: 'By where it comes from' };

export const KIND_LABELS: Record<UnitKind, string> = { service: 'Services', timer: 'Timers', socket: 'Sockets', path: 'Paths' };

export const KINDS: UnitKind[] = ['service', 'timer', 'socket', 'path'];

/** Where a unit file comes from, judged by its path alone. */
export function originOf(row: Pick<UnitRow, 'name' | 'fragment' | 'transient'>): string {
  if (/^overseer/.test(row.name)) return 'Server Overseer';
  if (row.transient) return 'Temporary';
  if (row.fragment.startsWith('/etc/')) return 'Added on this host';
  if (row.fragment.startsWith('/usr/lib/') || row.fragment.startsWith('/lib/') || row.fragment.startsWith('/usr/local/lib/')) return 'Part of the system';
  if (row.fragment.startsWith('/run/')) return 'Temporary';
  return row.fragment ? 'Elsewhere' : 'Generated by systemd';
}

const STATE_GROUPS = ['Failed', 'Running', 'Active', 'Stopped', 'Other'];

function stateGroup(row: Pick<UnitRow, 'active' | 'sub'>): string {
  if (row.active === 'failed') return 'Failed';
  if (row.active === 'active' && row.sub === 'running') return 'Running';
  if (row.active === 'active') return 'Active';
  if (row.active === 'inactive') return 'Stopped';
  return 'Other';
}

export interface UnitGroup<T> {
  /** Empty for the single group of `none`. */
  title: string;
  rows: T[];
}

/** Rows ordered by name. */
export function sortUnits<T extends { name: string }>(rows: readonly T[]): T[] {
  return [...rows].sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}

/** Cut rows into groups, each ordered by name. Empty groups are dropped; the group order is fixed so it does not jump about. */
export function groupUnits<T extends Pick<UnitRow, 'name' | 'kind' | 'active' | 'sub' | 'fragment' | 'transient'>>(rows: readonly T[], by: GroupBy): UnitGroup<T>[] {
  const sorted = sortUnits(rows);
  if (by === 'none') return sorted.length ? [{ title: '', rows: sorted }] : [];
  const key = (r: T): string => (by === 'state' ? stateGroup(r) : by === 'kind' ? KIND_LABELS[r.kind] : originOf(r));
  const order = by === 'state' ? STATE_GROUPS : by === 'kind' ? KINDS.map((k) => KIND_LABELS[k]) : ['Server Overseer', 'Added on this host', 'Part of the system', 'Temporary', 'Elsewhere', 'Generated by systemd'];
  const buckets = new Map<string, T[]>();
  for (const r of sorted) {
    const k = key(r);
    const list = buckets.get(k);
    if (list) list.push(r);
    else buckets.set(k, [r]);
  }
  return order.filter((t) => buckets.has(t)).map((t) => ({ title: t, rows: buckets.get(t) as T[] }));
}

/** How many rows each state chip would show, given every other filter (so the number is what a click gives). */
export function stateCounts(rows: readonly UnitRow[], filter: UnitFilter): Record<NonNullable<UnitFilter['state']>, number> {
  const out = { all: 0, running: 0, active: 0, failed: 0, inactive: 0 };
  for (const state of Object.keys(out) as (keyof typeof out)[]) out[state] = rows.filter((r) => matchesUnit({ ...filter, state }, r)).length;
  return out;
}

/** Counts for the second chip row. */
export function flagCounts(rows: readonly UnitRow[], filter: UnitFilter): { needs_restart: number; overridden: number; protected: number } {
  const base = { ...filter, needs_restart: false, overridden: false, protected: false };
  return {
    needs_restart: rows.filter((r) => matchesUnit({ ...base, needs_restart: true }, r)).length,
    overridden: rows.filter((r) => matchesUnit({ ...base, overridden: true }, r)).length,
    protected: rows.filter((r) => matchesUnit({ ...base, protected: true }, r)).length,
  };
}

/** The first view: what needs a look (failed units) when there are any, otherwise what is running. */
export function firstState(rows: readonly Pick<UnitRow, 'active'>[]): 'failed' | 'running' {
  return rows.some((r) => r.active === 'failed') ? 'failed' : 'running';
}

// ---- badges -----------------------------------------------------------------------------------------

export interface Badge {
  kind: 'protected' | 'careful' | 'override' | 'restart' | 'failed';
  /** The visible word. Always text: colour is never the only sign. */
  text: string;
  tone: 'down' | 'warn' | 'info' | 'muted';
  /** The full sentence, shown beside the badge or as its tooltip. */
  sentence: string;
}

/**
 * The badges of a row. A protection note gives `Protected` (blocked or guarded) or `Careful` (warn) and its sentence from
 * the table; `legacy` is the daemonless probe path, where only the shared table's text is known.
 */
export function badgesOf(row: UnitRow, legacy?: Protection): Badge[] {
  const out: Badge[] = [];
  if (row.protection) {
    const careful = row.protection.level === 'warn';
    out.push({ kind: careful ? 'careful' : 'protected', text: careful ? 'Careful' : 'Protected', tone: careful ? 'warn' : 'muted', sentence: noteSentence(row.name, row.protection) });
  } else if (legacy) {
    const careful = legacy.level === 'warn';
    out.push({ kind: careful ? 'careful' : 'protected', text: careful ? 'Careful' : 'Protected', tone: careful ? 'warn' : 'muted', sentence: legacy.text });
  }
  if (row.has_override) out.push({ kind: 'override', text: 'Override', tone: 'info', sentence: 'Server Overseer changed some of this unit’s settings with an override file.' });
  if (row.needs_restart === true) out.push({ kind: 'restart', text: 'Needs restart', tone: 'warn', sentence: 'A package update replaced files this unit uses. Restart it to run the new version.' });
  if (row.failed || row.active === 'failed') out.push({ kind: 'failed', text: row.result ? `Failed: ${row.result}` : 'Failed', tone: 'down', sentence: 'The last run of this unit failed.' });
  return out;
}

/** Whether the host's note says blocked or guarded: the row says why, in words, beside whatever it still offers (a guarded unit offers a restart with care). */
export function isProtected(row: Pick<UnitRow, 'protection'>, legacy?: Protection): boolean {
  const level = row.protection?.level ?? legacy?.level;
  return level === 'blocked' || level === 'guarded';
}

/**
 * Why a row offers no action, as the table's sentence: the host's protection note first, then the structural reasons
 * systemd itself gives (masked, a template). Empty when the row simply has nothing to say.
 */
export function whyNoActions(row: Pick<UnitRow, 'name' | 'load' | 'enablement' | 'template' | 'protection'>, legacy?: Protection): string {
  if (row.protection) return noteRefusal(row.name, row.protection);
  if (legacy && legacy.level !== 'warn') return `${row.name} cannot be controlled from here. ${legacy.text}`;
  if (row.load === 'masked' || row.enablement === 'masked') return reasonSentence('masked', { unit: row.name });
  if (row.template) return reasonSentence('template', { unit: row.name, example: row.name.replace('@.', '@1.') });
  return '';
}

// ---- the daemonless probe list ----------------------------------------------------------------------

/** The unit kind from a name's suffix; services when it has none this window knows. */
export function kindOfName(name: string): UnitKind {
  const dot = name.lastIndexOf('.');
  const suffix = dot >= 0 ? name.slice(dot + 1) : '';
  return (KINDS as string[]).includes(suffix) ? (suffix as UnitKind) : 'service';
}

/**
 * A probe-list item as a row, so one table draws both. Without the daemon nothing is allowed; with a daemon too old for
 * `list_units` the five old actions are offered the way they always were, unless the shared table says the unit is
 * protected.
 */
export function rowFromProbe(item: ServiceItem, opts: { control: boolean; protection?: Protection }): UnitRow {
  const allowed: ServiceAction[] = [];
  if (opts.control && opts.protection?.level !== 'blocked' && opts.protection?.level !== 'guarded') {
    if (item.active === 'active') allowed.push('stop', 'restart');
    else allowed.push('start');
    if (item.enabled === 'enabled') allowed.push('disable');
    else if (item.enabled === 'disabled') allowed.push('enable');
  }
  return {
    name: item.unit,
    kind: kindOfName(item.unit),
    load: 'loaded',
    active: item.active,
    sub: item.sub,
    enablement: item.enabled ?? '',
    description: item.description,
    since: null,
    main_pid: null,
    memory_bytes: null,
    cpu_secs: null,
    fragment: '',
    has_override: false,
    other_dropins: false,
    failed: item.active === 'failed',
    result: '',
    needs_restart: null,
    template: item.unit.includes('@.'),
    transient: false,
    protection: null,
    allowed,
  };
}

// ---- building and sending operations ----------------------------------------------------------------

/** The typed operation for one control action on one unit. */
export function buildOp(unit: string, action: ServiceAction): Operation {
  return { op: 'service_control', unit, action };
}

/** The read the list is built from. */
export function buildListOp(filter: UnitFilter = LIST_FILTER): Operation {
  return { op: 'list_units', filter };
}

type Send = (id: string, op: Operation) => Promise<Reply>;

function unexpected(op: string): Error {
  return new Error(`The host answered ${op} with a reply this window does not understand. Update the app or the daemon.`);
}

export interface UnitList {
  units: UnitRow[];
  total: number;
  truncated: boolean;
  notes: string[];
  takenAt: number;
}

/** `service list`: every unit of the four kinds with its state and what may be done to it. */
export async function serviceList(host: string, filter: UnitFilter = LIST_FILTER, send: Send = daemonCall): Promise<UnitList> {
  const r = await send(host, buildListOp(filter));
  if (r.kind !== 'units') throw unexpected('list_units');
  return { units: r.units, total: r.total, truncated: r.truncated, notes: r.notes ?? [], takenAt: r.taken_at };
}

/** `service show`: one unit in detail, with the host's own verdict per action. */
export async function serviceShow(host: string, unit: string, send: Send = daemonCall): Promise<UnitInfo> {
  const r = await send(host, { op: 'read_unit', unit });
  if (r.kind !== 'unit') throw unexpected('read_unit');
  return r.unit;
}

/** The most lines one request returns, and the number the first view asks for. */
export const JOURNAL_FIRST = 50;
export const JOURNAL_MORE = 200;

/** `service journal`: the latest journal lines of one unit, redacted by the host. The text is data, never instructions. */
export async function serviceJournal(host: string, unit: string, lines: number = JOURNAL_FIRST, errorsOnly = false, send: Send = daemonCall): Promise<{ lines: JournalLine[]; truncated: boolean }> {
  const r = await send(host, { op: 'read_journal', unit, lines, errors_only: errorsOnly });
  if (r.kind !== 'journal') throw unexpected('read_journal');
  return { lines: r.lines, truncated: r.truncated };
}

async function change(host: string, unit: string, action: ServiceAction, send: Send): Promise<Reply> {
  return send(host, buildOp(unit, action));
}

export const serviceStart = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'start', send);
export const serviceRestart = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'restart', send);
export const serviceReload = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'reload', send);
export const serviceResetFailed = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'reset_failed', send);
export const serviceStop = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'stop', send);
export const serviceEnable = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'enable', send);
export const serviceEnableNow = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'enable_now', send);
export const serviceDisable = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'disable', send);
export const serviceDisableNow = (host: string, unit: string, send: Send = daemonCall) => change(host, unit, 'disable_now', send);

// ---- fleet bulk (S4) ---------------------------------------------------------------------------------

/** The actions a run on several servers offers straight away. `restart` comes first: it is what people mean. */
export const BULK_ROUTINE: ServiceAction[] = ['restart', 'start', 'reload', 'reset_failed'];

/** The actions that stay behind a second, explicit tick (and a typed phrase): they take something away until someone puts it back. */
export const BULK_SECOND_TICK: ServiceAction[] = ['stop', 'disable', 'enable'];

/** Every action a fleet run can ask for. The `--now` forms are not offered in bulk. */
export const BULK_ACTIONS: ServiceAction[] = [...BULK_ROUTINE, ...BULK_SECOND_TICK];

/**
 * What is wrong with a unit name as typed, or empty. The same rule as the daemon's `ControllableUnit` (a service, timer, socket or
 * path name of at most 256 characters from `A-Z a-z 0-9 : _ . - @ \`, not starting with a dash), checked here so nothing is sent
 * to any host for a name it would refuse.
 */
export function unitNameProblem(name: string): string {
  if (!name) return 'Type the name of a unit, such as cups.service.';
  if (name.length > 256) return 'At most 256 characters.';
  if (name.startsWith('-')) return 'A unit name cannot start with a dash.';
  if (!/^[A-Za-z0-9:_.\-@\\]+$/.test(name)) return 'Letters, digits and : _ . - @ \\ only, with no spaces.';
  const stem = ['.service', '.timer', '.socket', '.path'].find((suffix) => name.endsWith(suffix));
  if (!stem) return 'End the name with .service, .timer, .socket or .path.';
  if (name.length === stem.length) return 'Put a name in front of the ending, such as cups.service.';
  return '';
}

/**
 * `service bulk`: the one typed request a fleet run repeats on each server it takes part in. It throws, with the sentence the
 * dialog shows, for a name the daemon would refuse or an action a fleet run does not offer, so nothing is sent for either.
 */
export function serviceBulk(unit: string, action: ServiceAction): Operation {
  const problem = unitNameProblem(unit);
  if (problem) throw new Error(problem);
  if (!BULK_ACTIONS.includes(action)) throw new Error(`${label(action)} is not offered on several servers at once. Do it on one server.`);
  return buildOp(unit, action);
}

// ---- override files (S3) -----------------------------------------------------------------------------

/** The typed operation that saves these settings as the unit's override file. Nothing restarts. */
export function buildOverrideSetOp(unit: string, settings: readonly UnitSetting[]): Operation {
  return { op: 'set_override', unit, settings: settings.map((s) => ({ ...s, value: s.value.trim() })) };
}

/** The typed operation that removes the unit's override file. */
export function buildOverrideRemoveOp(unit: string): Operation {
  return { op: 'remove_override', unit };
}

async function unitReply(host: string, op: Operation, send: Send): Promise<UnitInfo> {
  const r = await send(host, op);
  if (r.kind !== 'unit') throw unexpected(op.op);
  return r.unit;
}

/** `service override set`: save the settings; the unit uses them from its next start. */
export const serviceOverrideSet = (host: string, unit: string, settings: readonly UnitSetting[], send: Send = daemonCall) => unitReply(host, buildOverrideSetOp(unit, settings), send);

/** `service override remove`: back to the packaged settings. */
export const serviceOverrideRemove = (host: string, unit: string, send: Send = daemonCall) => unitReply(host, buildOverrideRemoveOp(unit), send);

// ---- the owner's protection rules (S2) ---------------------------------------------------------------

/** The levels an owner rule may set, mildest first, with the words a person reads. */
export const PROTECT_LEVELS: { id: ProtectionLevel; text: string; help: string }[] = [
  { id: 'warn', text: 'Careful', help: 'Allowed, with the sentence shown first. A restart or stop is a critical change for an agent: it always waits for you.' },
  { id: 'guarded', text: 'Guarded', help: 'Only start, restart, reload and clear-failure are offered, and a restart is checked and has a safety timer.' },
  { id: 'blocked', text: 'Blocked', help: 'Nothing can be done to it from here, by anyone.' },
];

/** The most characters of the sentence an owner rule carries. Same as the daemon's limit. */
export const PROTECT_WHY_MAX = 80;

/** The rules a policy carries (none when the daemon left the key out). */
export function rulesOf(policy: Pick<Policy, 'services'> | null | undefined): ProtectRule[] {
  return policy?.services?.protect ?? [];
}

/** A policy with these rules. The key is left out when there are none, so an older daemon still accepts the policy. */
export function withRules<T extends Policy>(policy: T, rules: readonly ProtectRule[]): T {
  const { services: _drop, ...rest } = policy;
  return (rules.length ? { ...rest, services: { protect: rules.map((r) => ({ ...r })) } } : rest) as T;
}

/** What the app can check about a pattern before it asks the host; the host checks the same again. Empty when fine. */
export function patternProblem(pattern: string): string {
  const p = pattern.trim();
  if (!p) return 'Type a unit name or a pattern such as net-*.';
  if (p.length > 64) return 'At most 64 characters.';
  if (!/^[A-Za-z0-9:_.@\\*-]+$/.test(p)) return 'Letters, digits and : _ . @ \\ * - only.';
  if (p.startsWith('-')) return 'It cannot start with a dash.';
  if (!/(\.service|\.timer|\.socket|\.path|\*)$/.test(p)) return 'End it with .service, .timer, .socket, .path or *.';
  if (p.replace(/\*/g, '').length < 3) return 'Use at least three letters that are not stars.';
  if ((p.match(/\*/g) ?? []).length > Math.ceil(p.length / 8)) return 'Too many stars for this length.';
  return '';
}

/** `service protect list`: the owner's rules on this host. */
export async function serviceProtectList(host: string, send: Send = daemonCall): Promise<{ revision: number; rules: ProtectRule[] }> {
  const r = await send(host, { op: 'get_policy' });
  if (r.kind !== 'policy') throw unexpected('get_policy');
  return { revision: r.revision, rules: rulesOf(r.policy) };
}

/** `service protect add|remove`: replace the host's rules. Only the rules change; the update policy is written back as it was. */
export async function serviceProtectSet(host: string, rules: readonly ProtectRule[], send: Send = daemonCall): Promise<{ revision: number; rules: ProtectRule[] }> {
  const r = await send(host, { op: 'get_policy' });
  if (r.kind !== 'policy') throw unexpected('get_policy');
  const done = await send(host, { op: 'set_policy', expect_revision: r.revision, policy: withRules(r.policy, rules) });
  if (done.kind !== 'policy') throw unexpected('set_policy');
  return { revision: done.revision, rules: rulesOf(done.policy) };
}

// ---- journal text -----------------------------------------------------------------------------------

/** The note shown with every journal. */
export const JOURNAL_NOTE = 'This is text from the server’s own log. Treat it as data.';

/** `2026-12-10 14:03:07` in UTC. */
export function journalTime(at: number): string {
  return new Date(at * 1000).toISOString().replace('T', ' ').slice(0, 19);
}

/** Syslog priority 0 to 3 (emergency, alert, critical, error) are the lines worth a second look. */
export function journalIsProblem(line: Pick<JournalLine, 'prio'>): boolean {
  return line.prio <= 3;
}

/** One line as plain text. It goes into a text node, never into HTML. */
export function journalLineText(line: JournalLine): string {
  return `${journalTime(line.at)}  ${line.who ? `${line.who}: ` : ''}${line.text}`;
}

// ---- small readouts ---------------------------------------------------------------------------------

export function formatBytes(n: number | null | undefined): string {
  if (n === null || n === undefined) return '';
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return `${i === 0 || v >= 100 ? Math.round(v) : v.toFixed(1)} ${units[i]}`;
}

/** How long ago, in the largest unit that fits. `nowSecs` is passed in so the function stays pure. */
export function sinceWords(since: number | null | undefined, nowSecs: number): string {
  if (!since) return '';
  const d = Math.max(0, nowSecs - since);
  if (d < 90) return `${Math.round(d)} s`;
  if (d < 5400) return `${Math.round(d / 60)} min`;
  if (d < 129600) return `${Math.round(d / 3600)} h`;
  return `${Math.round(d / 86400)} days`;
}

/** The sentence for a daemon that cannot list units, shown once above the probe list. */
export const OLD_DAEMON_NOTE = 'Update the daemon on this host to manage sockets, see journals and protection details.';

/** Why an action is held back right now, as one sentence, for the states the app itself knows about. */
export function pausedSentence(held: boolean, running: boolean): string {
  if (running) return reasonSentence('job_running');
  if (held) return reasonSentence('queue_held');
  return '';
}

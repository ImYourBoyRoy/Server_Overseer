// Copying one device's update settings and locks to others (docs/SETTINGS_COPY.md). The core is pure: it takes a settings
// DOCUMENT (today, "this device as saved"; later a stored template) and what is known about one target, and says what would
// be written, in the words the settings card already uses. Nothing here talks to a host except the two small readers at the
// bottom, which take the call as an argument so tests run against scripted fakes.
//
// Four fields can be copied and nothing else: upgrade mode, cache mode, skipped stages, and locks by package name only.
// A target stamps its own version and date on a new lock; hand-written rules, revisions and the source's name never travel.

import { SKIPPABLE_STAGES, deviceFloors, handRuleLines, lockProblem, normalizeSettings, settingsChanges } from './derive.ts';
import type { CallFailure, Operation, PackageState, Reply, SettingsInfo, SkipStage, UpdateSettings } from './types.ts';

export type Strategy = 'add' | 'identical';

export interface CopyFields {
  upgradeMode: boolean;
  cacheMode: boolean;
  skip: boolean;
  locks: boolean;
}

export const ALL_FIELDS: CopyFields = { upgradeMode: true, cacheMode: true, skip: true, locks: true };

export interface CopyOptions {
  fields: CopyFields;
  /** How the two sets (skipped stages and locks) are treated. Add-only is the default: it can only make a target do less. */
  strategy: Strategy;
}

export const DEFAULT_OPTIONS: CopyOptions = { fields: ALL_FIELDS, strategy: 'add' };

/** The source: a settings document. `file` is only used to tell the person which hand-written rules are NOT copied. */
export interface SourceDoc {
  settings: UpdateSettings;
  file?: SettingsInfo['file'];
}

/** A pending update on the target, from its last status check. */
export interface Pending {
  security: boolean;
  version?: string;
}

export interface TargetFacts {
  info: SettingsInfo;
  /** From `get_package_states` for the source's lock names. Null: not asked, or the daemon could not answer (an old one):
   * the checks that need it say "not checked" and no lock is dropped. */
  states: PackageState[] | null;
  /** Pending updates by package name. */
  pending: Record<string, Pending>;
}

export type LockStatus = 'new' | 'already' | 'hand' | 'not_installed' | 'differs' | 'security';

export interface LockRow {
  package: string;
  status: LockStatus;
  /** The version the source recorded for it, if any (shown, never sent). */
  sourceVersion?: string;
  /** The version installed on the target, when it was checked. */
  installed?: string;
  /** False when the target was not asked (no package check): the row says "not checked". */
  checked: boolean;
  /** A security update is pending for it. */
  security: boolean;
  /** The installed version differs from the one the source recorded. */
  differs: boolean;
  /** The person may tick it (a lock that is already held, or not installed, has no tick). */
  selectable: boolean;
  /** In the result (or already there). */
  ticked: boolean;
  text: string;
  note?: string;
}

export interface Warning {
  text: string;
  /** Red: the lock stops a pending security fix. */
  red: boolean;
  /** The lock it belongs to, when it belongs to one. */
  ref?: string;
}

export interface CopyPlan {
  /** `ready`: there is something to write. `in_sync`: the result equals what the target has (ignoring dates), so no write. */
  state: 'ready' | 'in_sync';
  text: string;
  revision: string;
  /** The target's managed settings as read, in canonical order. */
  before: UpdateSettings;
  /** What would be written: the target's own lock records kept, new locks without a version or date. */
  result: UpdateSettings;
  sentences: string[];
  rows: LockRow[];
  warnings: Warning[];
  notes: string[];
  newLocks: string[];
  releases: { locks: string[]; stages: SkipStage[] };
  /** Goes from safe to full. */
  loosens: boolean;
  /** A lock that stops a pending security update is ticked. */
  redTicked: boolean;
  /** Writes `upgrade-mode` or `cache-clean` into a block that had neither (the old Python tool rejects those words). */
  writesNewWords: boolean;
  /** This target alone needs the typed phrase. */
  needsTyped: boolean;
}

/** A plain copy (the input may be a reactive proxy, which structuredClone refuses). */
const clone = <T>(v: T): T => JSON.parse(JSON.stringify(v)) as T;

const names = (s: UpdateSettings) => new Set(s.locks.map((l) => l.package));

const stageLabel = (id: SkipStage) => SKIPPABLE_STAGES.find((s) => s.id === id)?.label ?? id;

/** Equal modes, stages and lock NAMES: versions and dates are stamped by each host and never compared. */
export function sameIgnoringStamps(a: UpdateSettings, b: UpdateSettings): boolean {
  const shape = (s: UpdateSettings) => {
    const n = normalizeSettings(s);
    return JSON.stringify([n.upgrade_mode, n.cache_clean, n.skip, n.locks.map((l) => l.package)]);
  };
  return shape(a) === shape(b);
}

/** A hand-written `hold` rule matches a name exactly or as a shell-style glob (`nvidia-*`). */
function heldByHand(file: SettingsInfo['file'], pkg: string): boolean {
  return file.hold.some((g) => g === pkg || (/[*?]/.test(g) && new RegExp(`^${g.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.')}$`).test(pkg)));
}

/** What would be written to one target, and everything the person should read first. Pure. */
export function planCopy(source: SourceDoc, target: TargetFacts, opt: CopyOptions = DEFAULT_OPTIONS, choices: Record<string, boolean> = {}): CopyPlan {
  const src = normalizeSettings(clone(source.settings));
  const info = target.info;
  const before = normalizeSettings(clone(info.managed));
  const beforeNames = names(before);
  const f = opt.fields;
  const identical = opt.strategy === 'identical';

  // ---- locks, one row per lock the source has ----
  const known = target.states ? new Map(target.states.map((s) => [s.package, s.installed])) : null;
  const rows: LockRow[] = [];
  if (f.locks) {
    for (const l of src.locks) {
      const p = l.package;
      const checked = !!known && known.has(p);
      const inst = checked ? (known!.get(p) ?? null) : null;
      const pend = target.pending[p];
      const base = { package: p, ...(l.version ? { sourceVersion: l.version } : {}), checked, security: false, differs: false };
      if (beforeNames.has(p)) {
        rows.push({ ...base, status: 'already', selectable: false, ticked: true, text: `${p}: already locked here.`, ...(inst ? { installed: inst } : {}) });
        continue;
      }
      if (checked && inst === null) {
        rows.push({ ...base, status: 'not_installed', selectable: false, ticked: false, text: `${p}: not installed here (or not known to apt); skipped.` });
        continue;
      }
      const differs = !!(checked && l.version && inst && l.version !== inst);
      const security = !!pend?.security;
      const flagged = differs || security;
      const ticked = choices[p] ?? !flagged;
      const hand = heldByHand(info.file, p);
      const status: LockStatus = security ? 'security' : differs ? 'differs' : hand ? 'hand' : 'new';
      const parts: string[] = [];
      if (security) parts.push(`Locking leaves the security update${pend?.version ? ` to ${pend.version}` : ''} uninstalled.`);
      if (differs) parts.push(`Source holds ${l.version}; this server has ${inst}, so the lock pins ${inst}.`);
      const text = parts.length ? `${p}: ${parts.join(' ')}` : checked ? `Lock ${p} at ${inst}.` : `Lock ${p} (not checked on this server).`;
      rows.push({
        ...base,
        status,
        security,
        differs,
        selectable: true,
        ticked,
        text,
        ...(inst ? { installed: inst } : {}),
        ...(hand ? { note: "Already held by this server's own rules; a lock is added to the managed list as well." } : {}),
      });
    }
  }

  // ---- the result ----
  const srcNames = names(src);
  const added = rows.filter((r) => r.selectable && r.ticked).map((r) => ({ package: r.package }));
  let locks = before.locks;
  if (f.locks) locks = [...(identical ? before.locks.filter((l) => srcNames.has(l.package)) : before.locks), ...added];
  const skip: SkipStage[] = !f.skip ? before.skip : identical ? src.skip : [...new Set([...before.skip, ...src.skip])];
  const result = normalizeSettings({ upgrade_mode: f.upgradeMode ? src.upgrade_mode : before.upgrade_mode, cache_clean: f.cacheMode ? src.cache_clean : before.cache_clean, skip, locks });

  const sentences = settingsChanges(before, result);
  const resultNames = names(result);
  const releases = { locks: before.locks.map((l) => l.package).filter((p) => !resultNames.has(p)), stages: before.skip.filter((s) => !result.skip.includes(s)) };
  const newLocks = result.locks.map((l) => l.package).filter((p) => !beforeNames.has(p));
  const loosens = before.upgrade_mode === 'safe' && result.upgrade_mode === 'full';
  const redTicked = rows.some((r) => r.security && r.selectable && r.ticked);
  const writesNewWords = (before.upgrade_mode === 'full' && result.upgrade_mode !== 'full') || (before.cache_clean === 'all' && result.cache_clean !== 'all');

  // ---- warnings and notes ----
  const warnings: Warning[] = rows.filter((r) => r.security || r.differs).map((r) => ({ text: r.text, red: r.security, ref: r.package }));
  const notes: string[] = rows.flatMap((r) => (r.note ? [`${r.package}: ${r.note}`] : []));
  if (result.upgrade_mode === 'safe' && before.upgrade_mode === 'full') warnings.push({ text: 'Safe never removes a package, so an upgrade that needs a removal keeps those packages back.', red: false });
  if (newLocks.length > 20) warnings.push({ text: `${newLocks.length} new locks: each takes an apt-mark call on that server, so this may take a while.`, red: false });
  const floors = deviceFloors({ ...info, managed: result });
  if (result.upgrade_mode === 'full' && floors.safe) notes.push("Upgrade mode stays safe in effect: forced by this server's own rules.");
  if (result.cache_clean === 'all' && floors.autoclean) notes.push("Cache cleaning stays obsolete-only in effect: forced by this server's own rules.");
  for (const s of before.skip) if (!result.skip.includes(s) && floors.skip.has(s)) notes.push(`“${stageLabel(s)}” still stays off: forced by this server's own rules.`);
  if (f.locks && rows.length > 0 && rows.every((r) => r.status === 'not_installed')) notes.push('Nothing to lock here: none of the source’s locked applications is installed on this server.');
  if (f.locks && !known && rows.some((r) => r.status !== 'already')) notes.push('Installed versions were not checked on this server (the daemon could not answer), so no lock was dropped.');

  const needsTyped = releases.locks.length > 0 || releases.stages.length > 0 || loosens || redTicked;
  const inSync = sameIgnoringStamps(before, result);
  return { state: inSync ? 'in_sync' : 'ready', text: inSync ? 'Already identical' : '', revision: info.revision, before, result, sentences, rows, warnings, notes, newLocks, releases, loosens, redTicked, writesNewWords, needsTyped };
}

/** What the person should know about the source itself before copying from it. */
export function sourceNotes(source: SourceDoc): { notCopied: string[]; warnings: string[]; problems: string[] } {
  const s = normalizeSettings(clone(source.settings));
  const warnings: string[] = [];
  if (s.locks.length > 25) warnings.push(`The source locks ${s.locks.length} applications. Check the list: a long lock list keeps many packages from updating.`);
  const problems = s.locks.map((l) => lockProblem(l.package, [])).filter((p) => p);
  return { notCopied: handRuleLines(source.file), warnings, problems };
}

// ---- confirmation ------------------------------------------------------------------------------------------------

/** More than this many servers written needs the typed phrase (a judgement, not a measured number). */
export const TYPED_ABOVE = 3;

export interface Confirmation {
  /** Servers that will be written. */
  writes: number;
  /** The phrase to type, or empty when none is required. */
  phrase: string;
  /** Why it is required, in plain words. */
  why: string[];
  /** The run writes `upgrade-mode` or `cache-clean` into a block that had none: the person must acknowledge once. */
  legacyNotice: boolean;
}

/** The typed phrase: required when more than 3 servers are written, or any server releases a lock or a stage, loosens `safe`
 * to `full`, or carries a ticked red warning. */
export function confirmation(plans: Pick<CopyPlan, 'state' | 'needsTyped' | 'releases' | 'loosens' | 'redTicked' | 'writesNewWords'>[], undo = false): Confirmation {
  const w = plans.filter((p) => p.state === 'ready');
  const why: string[] = [];
  if (w.length > TYPED_ABOVE) why.push(`it writes on more than ${TYPED_ABOVE} servers`);
  if (w.some((p) => p.releases.locks.length || p.releases.stages.length)) why.push('it releases a lock or turns a stage back on');
  if (w.some((p) => p.loosens)) why.push('it changes safe back to a full upgrade');
  if (w.some((p) => p.redTicked)) why.push('it locks an application that has a pending security update');
  return { writes: w.length, phrase: why.length ? `${undo ? 'undo settings copy on' : 'copy settings to'} ${w.length} server${w.length === 1 ? '' : 's'}` : '', why, legacyNotice: w.some((p) => p.writesNewWords) };
}

/** Where the run starts: servers that gain a lock first, those with a pending update for a locked application before the
 * rest (the lock matters to them now), servers that only release last; ties by name. */
export function orderTargets<T extends { name: string; plan: CopyPlan; pending: Record<string, Pending> }>(list: T[]): T[] {
  const rank = (t: T): number => {
    const gains = t.plan.newLocks;
    if (gains.length && gains.some((p) => t.pending[p])) return 0;
    if (gains.length) return 1;
    if (t.plan.releases.locks.length && !t.plan.sentences.some((s) => !s.startsWith('Unlock '))) return 3;
    return 2;
  };
  return list.slice().sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}

// ---- the record kept for undo ------------------------------------------------------------------------------------

/** The backend refuses a run record above 96 KiB, and the window swallows a failed history save: that would silently remove
 * undo. So the dialog measures first and refuses above this. */
export const RECORD_LIMIT = 80 * 1024;

export function recordBytes(targets: { host: string; name: string; before: UpdateSettings; result: UpdateSettings; revision: string }[]): number {
  const step = (t: (typeof targets)[number]) =>
    JSON.stringify({ host: t.host, name: t.name, state: 'running', text: 'Waiting for a free slot.', startedAt: 0, endedAt: 0, undo: { before: t.before, result: t.result, revision_before: t.revision, revision_after: t.revision } }).length + 200;
  return 1024 + targets.reduce((n, t) => n + step(t), 0);
}

/** Empty when the record fits; else the sentence to show instead of Confirm. */
export function recordProblem(targets: Parameters<typeof recordBytes>[0]): string {
  return recordBytes(targets) > RECORD_LIMIT ? 'Too much to record for undo; copy to fewer servers at once.' : '';
}

// ---- undo --------------------------------------------------------------------------------------------------------

export type UndoClass = 'undo' | 'file_changed' | 'moved_on' | 'already';

export interface UndoRecord {
  before: UpdateSettings;
  result: UpdateSettings;
  revision_before: string;
  revision_after?: string;
}

/** The three-row table: the host still holds what the copy wrote and the file is as the copy left it (undo); the file changed
 * elsewhere but the settings are still as copied (undo only if ticked); the settings changed since (reported, never overwritten). */
export function classifyUndo(u: UndoRecord, info: SettingsInfo): UndoClass {
  if (!sameIgnoringStamps(info.managed, u.result)) return sameIgnoringStamps(info.managed, u.before) ? 'already' : 'moved_on';
  return info.revision === u.revision_after ? 'undo' : 'file_changed';
}

export interface UndoPlan {
  cls: UndoClass;
  state: 'ready' | 'in_sync';
  text: string;
  /** What the host holds now. */
  current: UpdateSettings;
  /** What the undo writes: the saved `before`, with a lock the host does not hold now sent WITHOUT its old version and date. */
  result: UpdateSettings;
  expectRevision: string;
  sentences: string[];
  /** Locks the undo re-holds (the copy had released them), at the version installed now rather than the recorded one. */
  relocked: string[];
  releases: { locks: string[]; stages: SkipStage[] };
  loosens: boolean;
  redTicked: boolean;
  writesNewWords: boolean;
  needsTyped: boolean;
}

export function planUndo(u: UndoRecord, info: SettingsInfo): UndoPlan {
  const cls = classifyUndo(u, info);
  const current = normalizeSettings(clone(info.managed));
  const heldNow = new Map(current.locks.map((l) => [l.package, l]));
  const back = normalizeSettings(clone(u.before));
  // The package may have been upgraded since the release: recording the old version would be false.
  const result = normalizeSettings({ ...back, locks: back.locks.map((l) => heldNow.get(l.package) ?? { package: l.package }) });
  const sentences = settingsChanges(current, result);
  const rn = names(result);
  const releases = { locks: current.locks.map((l) => l.package).filter((p) => !rn.has(p)), stages: current.skip.filter((s) => !result.skip.includes(s)) };
  const relocked = result.locks.map((l) => l.package).filter((p) => !heldNow.has(p));
  const loosens = current.upgrade_mode === 'safe' && result.upgrade_mode === 'full';
  const writesNewWords = (current.upgrade_mode === 'full' && result.upgrade_mode !== 'full') || (current.cache_clean === 'all' && result.cache_clean !== 'all');
  const text = cls === 'moved_on' ? 'Moved on: its settings were changed after the copy, so they are left as they are.' : cls === 'already' ? 'Already as before the copy.' : cls === 'file_changed' ? 'The policy file changed elsewhere; the settings are still as copied.' : '';
  return {
    cls,
    state: cls === 'undo' || cls === 'file_changed' ? 'ready' : 'in_sync',
    text,
    current,
    result,
    expectRevision: info.revision,
    sentences,
    relocked,
    releases,
    loosens,
    redTicked: false,
    writesNewWords,
    needsTyped: releases.locks.length > 0 || releases.stages.length > 0 || loosens,
  };
}

// ---- reading (the only parts that call a host) --------------------------------------------------------------------

export type Call = (host: string, op: Operation) => Promise<Reply>;

/** How a read of one target failed, in the classes the dialog shows. */
export type ReadClass = 'unsupported' | 'file_problem' | 'unreachable' | 'busy' | 'error';

export interface ReadFailure {
  cls: ReadClass;
  text: string;
}

const isFailure = (e: unknown): e is CallFailure => typeof e === 'object' && e !== null && 'kind' in e && 'message' in e;

export function readFailure(e: unknown): ReadFailure {
  if (!isFailure(e)) return { cls: 'unreachable', text: e instanceof Error ? e.message : String(e) };
  if (e.kind === 'remote') {
    if (e.code === 'invalid') return { cls: 'unsupported', text: 'The daemon on this server is older than this app and has no update settings. Update the daemon first.' };
    if (e.code === 'busy') return { cls: 'busy', text: 'Not started: a job is running on this server.' };
    if (e.code === 'unavailable' || e.code === 'refused') return { cls: 'file_problem', text: e.message };
    return { cls: 'error', text: e.message };
  }
  return { cls: 'unreachable', text: e.message };
}

export type SettingsRead = { ok: true; info: SettingsInfo; at: number } | { ok: false; failure: ReadFailure; at: number };

/** A fresh `get_update_settings`, never throws. `race` lets a caller bound the wait. */
export async function readSettings(call: Call, host: string, nowMs: number, race: <T>(p: Promise<T>) => Promise<T> = (p) => p): Promise<SettingsRead> {
  try {
    const r = await race(call(host, { op: 'get_update_settings' }));
    if (r.kind === 'update_settings') return { ok: true, info: r.info, at: nowMs };
    return { ok: false, failure: { cls: 'error', text: 'The daemon sent a reply this window does not understand.' }, at: nowMs };
  } catch (e) {
    return { ok: false, failure: readFailure(e), at: nowMs };
  }
}

export interface StatesRead {
  /** Null: the daemon could not say. */
  states: PackageState[] | null;
  /** Why not, for the "not checked" label. */
  note: string;
}

/** `get_package_states` for these names (one call, at most 256). An old daemon answers `invalid`: the answer is "not checked",
 * never an error and never a silent drop of a lock. Never throws. */
export async function readPackageStates(call: Call, host: string, packages: string[], race: <T>(p: Promise<T>) => Promise<T> = (p) => p): Promise<StatesRead> {
  const list = [...new Set(packages)];
  if (list.length === 0) return { states: [], note: '' };
  if (list.length > 256) return { states: null, note: 'More than 256 names; not checked.' };
  try {
    const r = await race(call(host, { op: 'get_package_states', names: list }));
    if (r.kind === 'package_states') return { states: r.states, note: '' };
    return { states: null, note: 'The daemon sent a reply this window does not understand; not checked.' };
  } catch (e) {
    const f = readFailure(e);
    return { states: null, note: f.cls === 'unsupported' ? 'This daemon cannot check installed packages (it is older than this app); not checked.' : `${f.text} Not checked.` };
  }
}

/** At most `max` things at once. A finished job hands its place straight to the next one waiting, so a caller arriving at that
 * moment cannot slip in beside it and take the count above `max`. */
export function limiter(max: number): <T>(job: () => Promise<T>) => Promise<T> {
  let live = 0;
  const waiting: (() => void)[] = [];
  const release = () => {
    const next = waiting.shift();
    if (next) next();
    else live -= 1;
  };
  return async <T>(job: () => Promise<T>) => {
    if (live >= max) await new Promise<void>((r) => waiting.push(r));
    else live += 1;
    try {
      return await job();
    } finally {
      release();
    }
  };
}

/** A read is bounded: after `ms` it counts as unreachable. */
export function withTimeout(ms: number): <T>(p: Promise<T>) => Promise<T> {
  return <T>(p: Promise<T>) =>
    new Promise<T>((resolve, reject) => {
      const t = setTimeout(() => reject(new Error(`The server did not answer within ${Math.round(ms / 1000)} seconds.`)), ms);
      p.then(
        (v) => (clearTimeout(t), resolve(v)),
        (e) => (clearTimeout(t), reject(e)),
      );
    });
}

/** A preview is valid for this long; after it the dialog reads everything again before it enables Confirm. */
export const PREVIEW_MINUTES = 10;
export const previewStale = (oldestReadMs: number, nowMs: number) => nowMs - oldestReadMs > PREVIEW_MINUTES * 60_000;

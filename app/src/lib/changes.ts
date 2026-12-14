// What changed between two copies of a server's configuration, in plain words. The copies come from the app's database
// (`config_versions`, `fleet_changes`): each version carries its body and the body of the version before it. Pure
// functions only, so every sentence here is tested.

export type ConfigKind = 'policy' | 'settings' | 'daemon' | 'system';

export interface ChangeLine {
  /** `add` something appeared, `remove` something went away, `change` something is different. */
  op: 'add' | 'remove' | 'change';
  text: string;
  /** Worth a second look (a new listening port, a service switched off, a lock removed). */
  notable: boolean;
}

export const KIND_LABEL: Record<ConfigKind, string> = {
  policy: 'Rules',
  settings: 'Update settings',
  daemon: 'Daemon',
  system: 'System',
};

type Obj = Record<string, unknown>;

const isObj = (v: unknown): v is Obj => typeof v === 'object' && v !== null && !Array.isArray(v);
const arr = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
const str = (v: unknown): string => (typeof v === 'string' ? v : v === null || v === undefined ? '' : JSON.stringify(v));
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** Items of two lists matched by a key: what was added, removed, and changed (same key, different content). */
function byKey<T>(before: T[], after: T[], key: (x: T) => string): { added: T[]; removed: T[]; changed: [T, T][] } {
  const b = new Map(before.map((x) => [key(x), x]));
  const a = new Map(after.map((x) => [key(x), x]));
  const added = [...a.entries()].filter(([k]) => !b.has(k)).map(([, v]) => v);
  const removed = [...b.entries()].filter(([k]) => !a.has(k)).map(([, v]) => v);
  const changed = [...a.entries()].filter(([k, v]) => b.has(k) && !same(b.get(k), v)).map(([k, v]) => [b.get(k) as T, v] as [T, T]);
  return { added, removed, changed };
}

function gib(bytes: number): string {
  return bytes >= 1e12 ? `${(bytes / 1e12).toFixed(1)} TB` : `${Math.round(bytes / 1e9)} GB`;
}

function systemChanges(before: Obj, after: Obj): ChangeLine[] {
  const out: ChangeLine[] = [];
  if (str(before.os) !== str(after.os)) out.push({ op: 'change', text: `Operating system ${str(before.os) || 'unknown'} → ${str(after.os) || 'unknown'}`, notable: true });
  if (str(before.kernel) !== str(after.kernel)) out.push({ op: 'change', text: `Kernel ${str(before.kernel) || 'unknown'} → ${str(after.kernel) || 'unknown'}`, notable: false });
  if (before.cores !== after.cores && after.cores != null) out.push({ op: 'change', text: `CPU cores ${str(before.cores) || '?'} → ${str(after.cores)}`, notable: true });
  if (before.mem_total_mb !== after.mem_total_mb && after.mem_total_mb != null) {
    const gb = (v: unknown) => (typeof v === 'number' ? `${Math.round(v / 1024)} GB` : '?');
    out.push({ op: 'change', text: `Memory ${gb(before.mem_total_mb)} → ${gb(after.mem_total_mb)}`, notable: true });
  }

  type Unit = { unit: string; enabled: string };
  const units = byKey(arr(before.units) as Unit[], arr(after.units) as Unit[], (u) => u.unit);
  for (const u of units.added) out.push({ op: 'add', text: `New service ${u.unit} (${u.enabled})`, notable: u.enabled === 'enabled' });
  for (const u of units.removed) out.push({ op: 'remove', text: `Service ${u.unit} removed`, notable: false });
  for (const [b, a] of units.changed) out.push({ op: 'change', text: `${a.unit} ${b.enabled} → ${a.enabled}`, notable: b.enabled === 'enabled' || a.enabled === 'masked' });

  type Port = { proto: string; address: string; port: number; process: string };
  const portKey = (p: Port) => `${p.proto}/${p.address}:${p.port}`;
  const ports = byKey(arr(before.ports) as Port[], arr(after.ports) as Port[], portKey);
  const listen = (p: Port) => `${p.proto.toUpperCase()} ${p.port} on ${p.address}${p.process ? ` (${p.process})` : ''}`;
  for (const p of ports.added) out.push({ op: 'add', text: `Now listening: ${listen(p)}`, notable: true });
  for (const p of ports.removed) out.push({ op: 'remove', text: `No longer listening: ${listen(p)}`, notable: false });
  for (const [b, a] of ports.changed) out.push({ op: 'change', text: `${a.proto.toUpperCase()} ${a.port} is now served by ${a.process || 'an unknown program'} (was ${b.process || 'unknown'})`, notable: true });

  type Container = { name: string; image: string };
  const cs = byKey(arr(before.containers) as Container[], arr(after.containers) as Container[], (c) => c.name);
  for (const c of cs.added) out.push({ op: 'add', text: `New container ${c.name} (${c.image})`, notable: false });
  for (const c of cs.removed) out.push({ op: 'remove', text: `Container ${c.name} removed`, notable: false });
  for (const [b, a] of cs.changed) out.push({ op: 'change', text: `Container ${a.name} image ${b.image} → ${a.image}`, notable: false });

  const vb = new Set(arr(before.vms).map(str));
  const va = new Set(arr(after.vms).map(str));
  for (const v of va) if (!vb.has(v)) out.push({ op: 'add', text: `New virtual machine ${v}`, notable: false });
  for (const v of vb) if (!va.has(v)) out.push({ op: 'remove', text: `Virtual machine ${v} removed`, notable: true });

  type Disk = { mount: string; size_bytes: number };
  const ds = byKey(arr(before.disks) as Disk[], arr(after.disks) as Disk[], (d) => d.mount);
  for (const d of ds.added) out.push({ op: 'add', text: `New disk at ${d.mount} (${gib(d.size_bytes)})`, notable: false });
  for (const d of ds.removed) out.push({ op: 'remove', text: `Disk at ${d.mount} is gone`, notable: true });
  for (const [b, a] of ds.changed) out.push({ op: 'change', text: `Disk at ${a.mount} ${gib(b.size_bytes)} → ${gib(a.size_bytes)}`, notable: false });
  return out;
}

type Task = { id?: string; title?: string; enabled?: boolean };
const taskKey = (t: Task) => str(t.id ?? t.title);
const taskTitle = (t: Task) => str(t.title ?? t.id) || 'untitled';

function policyChanges(before: Obj, after: Obj): ChangeLine[] {
  const out: ChangeLine[] = [];
  const pb = isObj(before.policy) ? before.policy : {};
  const pa = isObj(after.policy) ? after.policy : {};
  for (const [field, label] of [
    ['before_reboot', 'before a restart'],
    ['after_reboot', 'after a restart'],
  ] as const) {
    const tasks = byKey(arr(pb[field]) as Task[], arr(pa[field]) as Task[], taskKey);
    for (const t of tasks.added) out.push({ op: 'add', text: `New task ${label}: ${taskTitle(t)}`, notable: false });
    for (const t of tasks.removed) out.push({ op: 'remove', text: `Task ${label} removed: ${taskTitle(t)}`, notable: false });
    for (const [b, a] of tasks.changed) {
      const switched = b.enabled !== a.enabled;
      out.push({ op: 'change', text: switched ? `Task ${label} ${a.enabled ? 'switched on' : 'switched off'}: ${taskTitle(a)}` : `Task ${label} edited: ${taskTitle(a)}`, notable: switched && !a.enabled });
    }
  }
  if (!same(pb.busy, pa.busy)) out.push({ op: 'change', text: 'What counts as busy changed', notable: false });
  type Rule = { pattern: string; level: string };
  const rb = isObj(pb.services) ? (arr(pb.services.protect) as Rule[]) : [];
  const ra = isObj(pa.services) ? (arr(pa.services.protect) as Rule[]) : [];
  const rules = byKey(rb, ra, (r) => r.pattern);
  for (const r of rules.added) out.push({ op: 'add', text: `Protection rule ${r.pattern} (${r.level})`, notable: false });
  for (const r of rules.removed) out.push({ op: 'remove', text: `Protection rule ${r.pattern} removed`, notable: true });
  for (const [b, a] of rules.changed) out.push({ op: 'change', text: `Protection rule ${a.pattern} ${b.level} → ${a.level}`, notable: true });
  const hb = arr(before.hooks).map(str);
  const ha = arr(after.hooks).map(str);
  for (const h of ha) if (!hb.includes(h)) out.push({ op: 'add', text: `New hook script ${h}`, notable: true });
  for (const h of hb) if (!ha.includes(h)) out.push({ op: 'remove', text: `Hook script ${h} removed`, notable: false });
  const known = new Set(['busy', 'before_reboot', 'after_reboot', 'services']);
  for (const k of new Set([...Object.keys(pb), ...Object.keys(pa)])) {
    if (!known.has(k) && !same(pb[k], pa[k])) out.push({ op: 'change', text: `Policy setting ${k} changed`, notable: false });
  }
  return out;
}

function settingsChanges(before: Obj, after: Obj): ChangeLine[] {
  const out: ChangeLine[] = [];
  const mb = isObj(before.managed) ? before.managed : {};
  const ma = isObj(after.managed) ? after.managed : {};
  if (str(mb.upgrade_mode) !== str(ma.upgrade_mode)) out.push({ op: 'change', text: `Upgrade mode ${str(mb.upgrade_mode) || 'not set'} → ${str(ma.upgrade_mode) || 'not set'}`, notable: false });
  if (str(mb.cache_clean) !== str(ma.cache_clean)) out.push({ op: 'change', text: `Cache cleaning ${str(mb.cache_clean) || 'not set'} → ${str(ma.cache_clean) || 'not set'}`, notable: false });
  const sb = arr(mb.skip).map(str);
  const sa = arr(ma.skip).map(str);
  for (const s of sa) if (!sb.includes(s)) out.push({ op: 'add', text: `Step ${s} now skipped`, notable: false });
  for (const s of sb) if (!sa.includes(s)) out.push({ op: 'remove', text: `Step ${s} runs again`, notable: false });
  type Lock = { package: string; version?: string };
  const locks = byKey(arr(mb.locks) as Lock[], arr(ma.locks) as Lock[], (l) => l.package);
  for (const l of locks.added) out.push({ op: 'add', text: `${l.package} locked${l.version ? ` at ${l.version}` : ''}`, notable: false });
  for (const l of locks.removed) out.push({ op: 'remove', text: `${l.package} unlocked`, notable: true });
  for (const [, a] of locks.changed) out.push({ op: 'change', text: `${a.package} lock changed${a.version ? ` (now ${a.version})` : ''}`, notable: false });
  if (before.exists !== after.exists) out.push({ op: after.exists ? 'add' : 'remove', text: after.exists ? 'Settings file created' : 'Settings file removed', notable: !after.exists });
  return out;
}

function daemonChanges(before: Obj, after: Obj): ChangeLine[] {
  const out: ChangeLine[] = [];
  if (str(before.version) !== str(after.version)) out.push({ op: 'change', text: `Daemon ${str(before.version) || '?'} → ${str(after.version) || '?'}`, notable: false });
  const user = (v: unknown) => (isObj(v) ? str(v.user) : '');
  if (user(before.account) !== user(after.account)) out.push({ op: 'change', text: `Runs as ${user(before.account) || '?'} → ${user(after.account) || '?'}`, notable: true });
  const fb = arr(before.features).map(str);
  const fa = arr(after.features).map(str);
  // `services/2` becoming `services/3` is an upgrade of one ability, not one lost and one gained.
  const family = (f: string) => f.split('/')[0];
  const lost = fb.filter((f) => !fa.includes(f));
  const gained = fa.filter((f) => !fb.includes(f));
  const upgraded = gained.filter((g) => lost.some((l) => family(l) === family(g)));
  const reallyGained = gained.filter((g) => !upgraded.includes(g));
  const reallyLost = lost.filter((l) => !upgraded.some((g) => family(g) === family(l)));
  for (const g of upgraded) out.push({ op: 'change', text: `${lost.find((l) => family(l) === family(g))} → ${g}`, notable: false });
  if (reallyGained.length) out.push({ op: 'add', text: `New abilities: ${reallyGained.join(', ')}`, notable: false });
  if (reallyLost.length) out.push({ op: 'remove', text: `Abilities gone: ${reallyLost.join(', ')}`, notable: true });
  return out;
}

/** What changed from `before` to `after` for one kind of configuration. With no `before` (the first copy) there is nothing to compare. */
export function describeChange(kind: ConfigKind, before: unknown, after: unknown): ChangeLine[] {
  if (before === null || before === undefined || !isObj(after)) return [];
  const b = isObj(before) ? before : {};
  const lines =
    kind === 'system' ? systemChanges(b, after) : kind === 'policy' ? policyChanges(b, after) : kind === 'settings' ? settingsChanges(b, after) : daemonChanges(b, after);
  if (lines.length === 0 && !same(b, after)) lines.push({ op: 'change', text: `${KIND_LABEL[kind]} changed in a detail not listed here`, notable: false });
  return lines;
}

/** One short line for a list: the first change, and how many more. */
export function summarize(lines: ChangeLine[]): string {
  if (lines.length === 0) return 'No differences';
  const first = lines.find((l) => l.notable) ?? lines[0];
  return lines.length === 1 ? first.text : `${first.text}, and ${lines.length - 1} more`;
}

/** Whether an older version can be put back from the app: rules and update settings can (through the daemon, with the
 * revision it expects); the daemon's facts and the system summary are observations, not settings. */
export function restorable(kind: ConfigKind): boolean {
  return kind === 'policy' || kind === 'settings';
}

import type { BusyRules, DiskItem, HostStatus, Policy, TaskAction, ThermalReading, Verdict, AccountInfo, AccountSpec, RunOptions, SkipStage, UpdateSettings, PackageLock, SettingsInfo } from './types.ts';
import { hostCanManage, reasonSentence } from './services.ts';

export type Level = 'loading' | 'down' | 'restart' | 'updates' | 'ok';

export const LEVEL_LABEL: Record<Level, string> = {
  loading: 'Checking',
  down: 'Unreachable',
  restart: 'Restart needed',
  updates: 'Updates waiting',
  ok: 'Up to date',
};

export function kernelBehind(s: HostStatus | undefined): boolean {
  const f = s?.facts;
  return !!f && f.kernel !== '' && f.newest_kernel !== '' && f.kernel !== f.newest_kernel;
}

/** A reboot or a service restart is pending. */
export function restartNeeded(s: HostStatus | undefined): boolean {
  return kernelBehind(s) || !!s?.facts?.reboot_required;
}

/** Packages waiting to be updated, as the last check counted them. */
export function updateCount(s: HostStatus | undefined): number {
  return s?.facts?.upgradable ?? 0;
}

export function levelOf(s: HostStatus | undefined, busy = false): Level {
  if (!s) return 'loading';
  if (!s.ok) return 'down';
  if (restartNeeded(s)) return 'restart';
  if (updateCount(s) > 0) return 'updates';
  return busy ? 'loading' : 'ok';
}

export interface Summary {
  total: number;
  pending: number;
  down: number;
  restart: number;
  updates: number;
  ok: number;
}

export function summarize(statuses: (HostStatus | undefined)[], total: number): Summary {
  const out: Summary = { total, pending: 0, down: 0, restart: 0, updates: 0, ok: 0 };
  for (const s of statuses) {
    const level = levelOf(s);
    if (level === 'loading') out.pending++;
    else out[level]++;
  }
  // Hosts with no status entry yet are still pending.
  out.pending += Math.max(0, total - statuses.length);
  return out;
}

export function ago(unixSeconds: number, nowMs: number): string {
  const seconds = Math.max(0, Math.round(nowMs / 1000 - unixSeconds));
  if (seconds < 45) return 'just now';
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  if (hours < 48) return `${hours} h ago`;
  return `${Math.round(hours / 24)} days ago`;
}

export function memory(totalMb: number | null, availMb: number | null): string {
  if (totalMb == null || availMb == null) return '';
  const gb = (mb: number) => (mb / 1024).toFixed(1);
  return `${gb(availMb)} GB free of ${gb(totalMb)} GB`;
}

/** One readable line for a plan item whose exact shape is not fixed (snaps, firmware, violations). */
export function describe(item: unknown): string {
  if (item == null) return '';
  if (typeof item === 'string' || typeof item === 'number') return String(item);
  if (typeof item === 'object') {
    const o = item as Record<string, unknown>;
    const name = ['name', 'snap', 'package', 'device', 'id'].map((k) => o[k]).find((v) => typeof v === 'string');
    const extra = ['version', 'revision', 'channel', 'old', 'new', 'reason', 'rule']
      .filter((k) => o[k] != null && o[k] !== '')
      .map((k) => `${k} ${String(o[k])}`);
    if (name) return extra.length ? `${String(name)} (${extra.join(', ')})` : String(name);
    return JSON.stringify(item);
  }
  return String(item);
}

/** One short phrase for a card; the full text lives on the host's Overview. */
export function shortError(kind: string | null, error: string | null): string {
  switch (kind) {
    case 'host_key':
      return 'Host key not trusted';
    case 'auth_failed':
      return 'SSH key refused';
    case 'unreachable':
      return 'Not answering';
    case 'timeout':
      return 'Timed out';
    default:
      return (error ?? 'Could not be checked').split('\n')[0].slice(0, 60);
  }
}

export function errorHint(kind: string | null): string {
  switch (kind) {
    case 'host_key':
      return 'The host key is unknown or has changed. Check it, then connect once with ssh so it is recorded. This app never trusts a new key by itself.';
    case 'auth_failed':
      return 'The SSH key was refused. Check which key the inventory lists for this host.';
    case 'unreachable':
      return 'No address answered on the SSH port. The host may be off or on another network.';
    case 'timeout':
      return 'The host did not answer in time.';
    default:
      return '';
  }
}

// ---- ports and connection links ----------------------------------------------------------------------

export type Scope = 'local' | 'network';

/** Loopback-only listeners are not reachable from other machines. */
export function portScope(address: string): Scope {
  return address === '127.0.0.1' || address === '::1' || address.startsWith('127.') ? 'local' : 'network';
}

const WILDCARD = new Set(['0.0.0.0', '::', '*']);

// Well-known web-ish ports. The scheme is a GUESS from the port number and is shown as such.
const HTTPS_PORTS = new Set([443, 8443, 9443]);
const HTTP_PORTS = new Set([80, 3000, 5000, 5601, 6333, 8000, 8008, 8080, 8081, 8088, 8888, 9000, 9090, 9100, 9105, 9106, 9110, 9200, 9292, 11434]);

export function guessScheme(port: number): 'http' | 'https' | null {
  if (HTTPS_PORTS.has(port)) return 'https';
  if (HTTP_PORTS.has(port)) return 'http';
  return null;
}

export interface Link {
  /** What to show and copy: `host:port`, or a URL when the scheme is guessed. */
  text: string;
  /** Set only for guessed web ports; the UI says it is a guess. */
  url: string | null;
  address: string;
}

function hostPart(address: string): string {
  return address.includes(':') ? `[${address}]` : address;
}

/** The ways to reach a listener: one per server address if it listens on a wildcard, else its own address. */
export function linksFor(port: number, listenAddress: string, serverAddresses: string[]): Link[] {
  if (portScope(listenAddress) === 'local') return [];
  const targets = WILDCARD.has(listenAddress) ? serverAddresses : [listenAddress];
  const scheme = guessScheme(port);
  return targets.map((address) => {
    const hp = `${hostPart(address)}:${port}`;
    return { text: scheme ? `${scheme}://${hp}` : hp, url: scheme ? `${scheme}://${hp}` : null, address };
  });
}

/** Merge one port seen on several addresses and both IP families into one row. */
export interface PortRow {
  port: number;
  proto: string;
  process: string | null;
  addresses: string[];
  scope: Scope;
}

export function groupPorts(ports: { proto: string; address: string; port: number; process: string | null }[]): PortRow[] {
  const rows = new Map<string, PortRow>();
  for (const p of ports) {
    const key = `${p.proto}/${p.port}/${p.process ?? ''}`;
    const row = rows.get(key) ?? { port: p.port, proto: p.proto, process: p.process, addresses: [], scope: 'local' as Scope };
    if (!row.addresses.includes(p.address)) row.addresses.push(p.address);
    if (portScope(p.address) === 'network') row.scope = 'network';
    rows.set(key, row);
  }
  return [...rows.values()].sort((a, b) => a.port - b.port || a.proto.localeCompare(b.proto));
}

/** What the port number usually means (IANA-style, a guess; the real process wins when it is known). */
const WELL_KNOWN: Record<number, string> = {
  21: 'FTP', 22: 'SSH', 25: 'SMTP', 53: 'DNS', 80: 'HTTP', 110: 'POP3', 123: 'NTP', 143: 'IMAP', 443: 'HTTPS', 445: 'SMB', 631: 'Printing (CUPS)',
  873: 'rsync', 993: 'IMAPS', 1883: 'MQTT', 2049: 'NFS', 3000: 'Web app', 3306: 'MySQL', 3389: 'Remote desktop', 5353: 'mDNS', 5432: 'PostgreSQL',
  5900: 'VNC', 6333: 'Qdrant', 6379: 'Redis', 8080: 'HTTP (alt)', 8443: 'HTTPS (alt)', 9090: 'Prometheus', 11434: 'Ollama', 27017: 'MongoDB',
};

export function wellKnownPort(port: number): string {
  return WELL_KNOWN[port] ?? '';
}

/** "all interfaces", "this machine only" or the addresses it listens on. */
export function listensOn(addresses: string[], scope: Scope): string {
  if (scope === 'local') return 'this machine only';
  if (addresses.some((a) => a === '0.0.0.0' || a === '::' || a === '*')) return 'all interfaces';
  return addresses.join(', ');
}

// ---- services ----------------------------------------------------------------------------------------

export type ServiceFilter = 'running' | 'active' | 'failed' | 'inactive' | 'all';

export function matchesFilter(s: { active: string; sub: string }, f: ServiceFilter): boolean {
  switch (f) {
    case 'running':
      return s.active === 'active' && s.sub === 'running';
    case 'active':
      return s.active === 'active';
    case 'failed':
      return s.active === 'failed';
    case 'inactive':
      return s.active === 'inactive';
    default:
      return true;
  }
}

/** One word for how a service is doing right now. */
export function serviceState(s: { active: string; sub: string }): { label: string; tone: 'ok' | 'down' | 'muted' | 'info' } {
  if (s.active === 'failed') return { label: 'Failed', tone: 'down' };
  if (s.active === 'active' && s.sub === 'running') return { label: 'Running', tone: 'ok' };
  if (s.active === 'active' && s.sub === 'exited') return { label: 'Ran', tone: 'muted' };
  if (s.active === 'active') return { label: s.sub, tone: 'info' };
  if (s.active === 'inactive') return { label: 'Stopped', tone: 'muted' };
  return { label: s.active, tone: 'info' };
}

/** Ubuntu's own automatic-update machinery, called out because it runs updates behind the tool's back. */
export const AUTO_UPDATE_UNITS = ['unattended-upgrades.service', 'apt-daily.timer', 'apt-daily-upgrade.timer'];

export function autoUpdateState<T extends { unit: string; active: string; enabled: string | null }>(all: T[]): { on: boolean; units: T[] } {
  const units = all.filter((s) => AUTO_UPDATE_UNITS.includes(s.unit));
  return { on: units.some((u) => u.active === 'active' && u.enabled !== 'disabled' && u.enabled !== 'masked'), units };
}

// ---- what needs attention (the Overview and the tab badges both read this) ---------------------------

export type TabId = 'overview' | 'updates' | 'services' | 'network' | 'running' | 'rules' | 'schedules' | 'changes' | 'connection' | 'activity';

export interface AttentionInput {
  /** `undefined` while the first check is still running. */
  reachable: boolean | undefined;
  restart: 'none' | 'restart-services' | 'reboot';
  restartServices: number;
  updates: number;
  /** How many of the waiting updates come from a security pocket (0 when unknown). */
  securityUpdates?: number;
  failedServices: number;
  /** How full the fullest disk is, when known, and where it is mounted. */
  diskPercent?: number | null;
  diskMount?: string;
  /** Names of the failed units, for the detail line. */
  failedNames?: string[];
  daemon: 'ready' | 'not_installed' | 'other' | 'checking';
  held: boolean;
  runningJob: string | null;
  autoUpdatesOn: boolean;
  isLocal: boolean;
}

export interface Attention {
  id: string;
  tone: 'down' | 'warn' | 'info';
  text: string;
  /** A second line that says exactly what, so the first line can stay short. */
  detail?: string;
  /** The button's own words: it says what pressing it does, not just "Open". */
  cta: string;
  /** The tab that deals with it, or `install` to start the daemon install. */
  go: TabId | 'install' | null;
  /** Good to know but not a task: shown as a quiet note and not counted in the tab badge. */
  quiet?: boolean;
}

const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** "a, b and 3 more", never longer than `max` names. */
export function nameList(names: string[], max = 3): string {
  const shown = names.slice(0, max);
  const rest = names.length - shown.length;
  if (rest > 0) return `${shown.join(', ')} and ${rest} more`;
  return shown.length > 1 ? `${shown.slice(0, -1).join(', ')} and ${shown[shown.length - 1]}` : (shown[0] ?? '');
}

export function attention(i: AttentionInput): Attention[] {
  if (i.reachable === undefined) return [];
  if (!i.reachable) return [{ id: 'unreachable', tone: 'down', text: "This host can't be reached.", detail: 'Check the address, user and key.', cta: 'Fix connection', go: 'connection' }];
  const out: Attention[] = [];
  if (i.restart === 'reboot') out.push({ id: 'reboot', tone: 'warn', text: 'A reboot is recommended.', detail: 'Updates are installed that only take effect after a restart.', cta: 'See restart options', go: 'updates' });
  else if (i.restart === 'restart-services') out.push({ id: 'restart', tone: 'warn', text: `${plural(i.restartServices, 'service runs', 'services run')} old code and should be restarted.`, cta: 'Review restarts', go: 'updates' });
  if (i.failedServices > 0) out.push({ id: 'failed', tone: 'down', text: `${plural(i.failedServices, 'service has', 'services have')} failed.`, detail: nameList(i.failedNames ?? []) || undefined, cta: 'Review failures', go: 'services' });
  if ((i.diskPercent ?? 0) >= 90) out.push({ id: 'disk', tone: i.diskPercent! >= 95 ? 'down' : 'warn', text: `${!i.diskMount || i.diskMount === '/' ? 'The root disk' : `The disk at ${i.diskMount}`} is ${i.diskPercent}% full.`, detail: 'Updates need free space. Clear old logs, kernels or images.', cta: '', go: null });
  if (i.updates > 0) out.push({ id: 'updates', tone: 'info', text: `${plural(i.updates, 'update is', 'updates are')} waiting.`, detail: i.securityUpdates ? `${i.securityUpdates} of them ${i.securityUpdates === 1 ? 'is a security update' : 'are security updates'}.` : undefined, cta: 'Review updates', go: 'updates' });
  if (i.daemon === 'not_installed' && !i.isLocal) out.push({ id: 'daemon', tone: 'info', text: 'Install the Overseer daemon to update and manage this host from here.', detail: 'Until then it can be watched but not changed.', cta: 'Install daemon…', go: 'install' });
  if (i.held) out.push({ id: 'held', tone: 'warn', text: 'The job queue is held: no new jobs will start.', cta: 'Open queue', go: 'activity' });
  if (i.runningJob) out.push({ id: 'running', tone: 'info', text: `Running: ${i.runningJob}`, cta: 'Watch progress', go: 'activity' });
  if (i.autoUpdatesOn) out.push({ id: 'autoupdates', tone: 'info', text: "Ubuntu's own automatic updates are on.", detail: 'They can install updates without this tool.', cta: 'See the units', go: 'services', quiet: true });
  return out;
}

/** The fullest disk, which is the one that decides whether to worry. Older readings only know the root disk. */
export function fullestDisk(s: HostStatus | undefined): { percent: number; mount: string } | null {
  if (!s?.ok) return null;
  const list: DiskItem[] = s.disks ?? [];
  if (list.length) {
    const d = list.reduce((a, b) => (b.percent > a.percent ? b : a));
    return { percent: d.percent, mount: d.mount };
  }
  const p = percent(s.facts?.root_used);
  return p === null ? null : { percent: p, mount: '/' };
}

/** "866 GB", "1.1 TB": decimal units, as disks are sold and `df -H` prints them. */
export function bytesText(n: number): string {
  if (n >= 1e12) return `${(n / 1e12).toFixed(n >= 1e13 ? 0 : 1)} TB`;
  if (n >= 1e9) return `${(n / 1e9).toFixed(n >= 1e10 ? 0 : 1)} GB`;
  if (n >= 1e6) return `${Math.round(n / 1e6)} MB`;
  return `${Math.round(n / 1e3)} kB`;
}

/** "31%" -> 31; anything else -> null. */
export function percent(text: string | null | undefined): number | null {
  const m = /^\s*(\d{1,3})\s*%/.exec(text ?? '');
  if (!m) return null;
  return Math.min(100, Number(m[1]));
}

/** How full something is: green, then amber, then red. */
export function gaugeTone(pct: number): 'ok' | 'warn' | 'down' {
  return pct >= 90 ? 'down' : pct >= 75 ? 'warn' : 'ok';
}

/** "2026-11-20 01:22:48" (the host's local time) -> "9 days"; empty when it cannot be read. */
export function upFor(since: string, nowMs: number): string {
  const t = Date.parse(since.trim().replace(' ', 'T'));
  if (Number.isNaN(t) || t > nowMs) return '';
  const mins = Math.floor((nowMs - t) / 60000);
  const days = Math.floor(mins / 1440);
  if (days >= 2) return `${days} days`;
  const hours = Math.floor(mins / 60);
  if (hours >= 2) return `${hours} hours`;
  return mins <= 1 ? 'a minute' : `${mins} minutes`;
}

// ---- the updates list -----------------------------------------------------------------------------------

export type UpdateFilter = 'all' | 'security' | 'kernel';

export interface UpdateRow {
  package: string;
  old: string | null;
  new: string | null;
  repo: string;
}

export const isSecurityRepo = (repo: string) => /security/i.test(repo);
export const isKernelPackage = (name: string) => /^linux-(image|modules|headers|generic|tools|base|buildinfo)/.test(name);

export function countUpdates(rows: UpdateRow[]): Record<UpdateFilter, number> {
  return { all: rows.length, security: rows.filter((r) => isSecurityRepo(r.repo)).length, kernel: rows.filter((r) => isKernelPackage(r.package)).length };
}

/** Narrow the list by kind and by a name search (case-insensitive substring). */
export function filterUpdates(rows: UpdateRow[], filter: UpdateFilter, query: string): UpdateRow[] {
  const q = query.trim().toLowerCase();
  return rows.filter((r) => (filter === 'all' || (filter === 'security' ? isSecurityRepo(r.repo) : isKernelPackage(r.package))) && (!q || r.package.toLowerCase().includes(q)));
}

// ---- containers and virtual machines -------------------------------------------------------------------

export type RunState = 'running' | 'unhealthy' | 'restarting' | 'stopped';

/** Docker's status text ("Up 3 hours (healthy)", "Exited (1) 2 days ago") as one state. */
export function containerState(status: string): RunState {
  if (/unhealthy/i.test(status)) return 'unhealthy';
  if (/restarting/i.test(status)) return 'restarting';
  if (/^up\b/i.test(status.trim())) return 'running';
  return 'stopped';
}

export interface PublishedPort {
  port: number;
  target: number;
  proto: string;
  bind: string;
}

/** `docker ps` "Ports" text: only published single ports, with IPv4 and IPv6 twins merged. */
export function parseContainerPorts(text: string): PublishedPort[] {
  const out: PublishedPort[] = [];
  for (const part of text.split(',')) {
    const m = /^\s*(.*):(\d+)->(\d+)\/(\w+)\s*$/.exec(part);
    if (!m) continue;
    const [, bind, port, target, proto] = m;
    if (out.some((o) => o.port === Number(port) && o.proto === proto)) continue;
    out.push({ port: Number(port), target: Number(target), proto, bind });
  }
  return out;
}

/** libvirt's state text ("running", "shut off", "paused") as one state. */
export function vmState(state: string): RunState {
  if (/^running/i.test(state)) return 'running';
  if (/paused|suspend/i.test(state)) return 'restarting';
  return 'stopped';
}

// ---- jobs and their logs --------------------------------------------------------------------------------

/** "45 s", "2 min 5 s", "1 h 3 min". A job still running counts up to `nowMs`. */
export function duration(startSec: number, endSec: number | null, nowMs: number): string {
  const total = Math.max(0, Math.round((endSec === null ? nowMs / 1000 : endSec) - startSec));
  if (total < 60) return `${total} s`;
  const m = Math.floor(total / 60);
  if (m < 60) return `${m} min${total % 60 ? ` ${total % 60} s` : ''}`;
  return `${Math.floor(m / 60)} h${m % 60 ? ` ${m % 60} min` : ''}`;
}

/** Colour a log line only when it plainly says something went wrong or needs care. */
export function lineTone(line: string): 'bad' | 'warn' | '' {
  if (/\b(error|failed|failure|fatal|cannot|can't|refused|denied)\b/i.test(line)) return 'bad';
  if (/\b(warning|warn|skipped|held back|deprecated)\b/i.test(line)) return 'warn';
  return '';
}

// ---- what a host card shows ------------------------------------------------------------------------------

export interface Badge {
  text: string;
  tone: 'down' | 'warn' | 'info';
}

/** Up to three short facts for a host card, most urgent first. */
/** A card badge for a fan controller that is raising an alarm or cannot be trusted; calm or absent controllers add nothing. */
export function thermalBadge(s: HostStatus | undefined): Badge | null {
  const t = s?.thermal;
  if (!s?.ok || !t) return null;
  switch (t.state) {
    case 'alarm':
      return { text: 'thermal alarm', tone: 'down' };
    case 'elevated':
      return { text: 'running warm', tone: 'warn' };
    case 'down':
      return { text: 'fan controller down', tone: 'warn' };
    case 'stale':
      return { text: 'fan data stale', tone: 'warn' };
    case 'no_data':
    case 'unknown':
      return { text: 'fan data unclear', tone: 'warn' };
    default:
      return null;
  }
}

/** The fan controller as a short phrase for a tile or a line: what it reports and whether the host can be trusted to be watched. */
export function thermalNeedsAttention(s: HostStatus | undefined): 'alert' | 'unwatched' | null {
  const t = s?.thermal;
  if (!s?.ok || !t) return null;
  if (t.state === 'alarm' || t.state === 'elevated') return 'alert';
  if (t.state === 'down' || t.state === 'stale' || t.state === 'no_data' || t.state === 'unknown') return 'unwatched';
  return null;
}

export interface ThermalRow {
  label: string;
  value: string;
}

/** The numbers a Cooling panel shows, in a fixed order, leaving out what the controller did not report. */
export function thermalRows(t: ThermalReading | null | undefined): ThermalRow[] {
  if (!t || t.state === 'not_installed' || t.state === 'down' || t.state === 'stale') return [];
  const rows: ThermalRow[] = [];
  const temp = (label: string, c: number | null) => {
    if (c !== null) rows.push({ label, value: `${c} °C` });
  };
  temp('GPU (hottest)', t.hottest.gpu_c);
  temp('CPU (hottest)', t.hottest.cpu_c);
  temp('Disk (hottest)', t.hottest.disk_c);
  temp('Air intake', t.hottest.inlet_c);
  if (t.fans.count > 0) {
    const speeds = t.fans.min_rpm === null || t.fans.max_rpm === null ? '' : t.fans.min_rpm === t.fans.max_rpm ? `${t.fans.min_rpm} rpm` : `${t.fans.min_rpm} to ${t.fans.max_rpm} rpm`;
    const pwm = t.fans.pwm_percent === null ? '' : ` · target ${t.fans.pwm_percent}%`;
    rows.push({ label: `Fans (${t.fans.count})`, value: `${speeds}${pwm}`.replace(/^ · /, '') });
  }
  if (t.mode) rows.push({ label: 'Controller', value: `${t.mode}${t.tier ? ` · ${t.tier}` : ''}` });
  return rows;
}

export function cardBadges(s: HostStatus | undefined): Badge[] {
  if (!s || !s.ok) return [];
  const out: Badge[] = [];
  const hot = thermalBadge(s);
  if (hot) out.push(hot);
  const failed = s.services.filter((x) => x.active === 'failed').length;
  if (failed) out.push({ text: `${failed} failed`, tone: 'down' });
  const full = fullestDisk(s);
  const disk = full?.percent ?? null;
  if (disk !== null && disk >= 90) out.push({ text: `disk ${disk}%`, tone: disk >= 95 ? 'down' : 'warn' });
  if (restartNeeded(s)) out.push({ text: 'restart', tone: 'warn' });
  const n = updateCount(s);
  if (n) {
    const sec = s.updates.filter((u) => isSecurityRepo(u.repo)).length;
    out.push({ text: `${n} update${n === 1 ? '' : 's'}${sec ? ` · ${sec} security` : ''}`, tone: 'info' });
  }
  return out.slice(0, 3);
}

// ---- reading a unit file -----------------------------------------------------------------------------------

export type UnitLineKind = 'path' | 'section' | 'comment' | 'setting' | 'blank';

export interface UnitLine {
  kind: UnitLineKind;
  text: string;
}

/** Classify each line of `systemctl cat` output so the viewer can colour it. `# /path` headers name the file that follows. */
export function unitLines(text: string): UnitLine[] {
  return text.split('\n').map((raw) => {
    const t = raw.trim();
    if (t === '') return { kind: 'blank' as const, text: raw };
    if (/^#\s*\//.test(t)) return { kind: 'path' as const, text: raw };
    if (t.startsWith('#') || t.startsWith(';')) return { kind: 'comment' as const, text: raw };
    if (/^\[[^\]]+\]$/.test(t)) return { kind: 'section' as const, text: raw };
    return { kind: 'setting' as const, text: raw };
  });
}

export interface UnitFacts {
  /** What it runs, in order. */
  runs: string[];
  /** When a timer fires. */
  schedule: string[];
}

const SCHEDULE_KEYS = ['OnCalendar', 'OnBootSec', 'OnStartupSec', 'OnUnitActiveSec', 'OnUnitInactiveSec'];

/** The commands and schedule a unit ends up with. Later lines win, and an empty assignment clears the list (that is how drop-ins override). */
export function unitFacts(text: string): UnitFacts {
  const runs: string[] = [];
  const schedule: Record<string, string[]> = {};
  for (const line of text.split('\n')) {
    const m = /^\s*([A-Za-z]+)\s*=\s*(.*?)\s*$/.exec(line);
    if (!m || line.trim().startsWith('#')) continue;
    const [, key, value] = m;
    if (key === 'ExecStart') {
      if (value === '') runs.length = 0;
      else runs.push(value);
    } else if (SCHEDULE_KEYS.includes(key)) {
      if (value === '') schedule[key] = [];
      else (schedule[key] ??= []).push(value);
    }
  }
  return { runs, schedule: SCHEDULE_KEYS.flatMap((k) => (schedule[k] ?? []).map((v) => `${k}=${v}`)) };
}

/** Who put this unit on the host, in one sentence. */
export function unitOrigin(name: string, fragment: string, pkg: string): string {
  if (pkg) return `Part of the package “${pkg}”. It was not added by Server Overseer.`;
  if (/^overseer/.test(name)) return 'This is Server Overseer itself.';
  if (fragment.startsWith('/etc/')) return 'Created on this host by an administrator or an installer script. It is not part of a package.';
  if (fragment) return 'Not owned by any package that could be identified.';
  return 'Generated by systemd; there is no unit file for it.';
}

/** The read-only SSH route puts `# overseer-package: NAME` first; take it off and return the rest. */
export function splitPackageLine(text: string): { package: string; text: string } {
  const m = /^# overseer-package:[ \t]*([^\n]*)\n?/.exec(text);
  return m ? { package: m[1].trim(), text: text.slice(m[0].length) } : { package: '', text };
}

// ---- what is busy right now ----------------------------------------------------------------------------------

/** Names that mean work is in progress. These are only the starting list: each host's rules replace it, and the
 * heavy-CPU check finds work this list does not know about. Names are as `ps` prints them (15 characters at most). */
export const DEFAULT_WATCH = [
  'apt', 'apt-get', 'aptitude', 'dpkg', 'unattended-upgrade',
  'cargo', 'rustc', 'cc1', 'cc1plus', 'gcc', 'g++', 'clang', 'clang++', 'ld', 'ld.lld', 'make', 'ninja', 'cmake', 'msbuild', 'xcodebuild',
  'Runner.Worker', 'bwrap', 'qemu-img', 'rsync',
];

export const DEFAULT_RULES: BusyRules = { watch: DEFAULT_WATCH, cpu_percent: 200, vms: true, sessions: true, on_busy: 'warn' };

/** Names of programs that install packages: a restart in the middle of these can leave the system half-updated. */
const UPDATE_NAMES = ['apt', 'apt-get', 'aptitude', 'dpkg', 'unattended-upgr'];

export type BusyKind = 'job' | 'update' | 'build' | 'cpu' | 'vm' | 'session' | 'load';

export interface BusyItem {
  kind: BusyKind;
  text: string;
  detail?: string;
}

/** Whether `name` is matched by one pattern: exact (ignoring case), or a prefix when the pattern ends in `*`. */
export function matchesWatch(name: string, patterns: string[]): boolean {
  const n = name.toLowerCase();
  return patterns.some((p) => {
    const q = p.toLowerCase();
    return q.endsWith('*') ? n.startsWith(q.slice(0, -1)) : n === q;
  });
}

/** `ps` cuts program names at 15 characters; give the one that matters its real name. */
const FULL_NAMES: Record<string, string> = { 'unattended-upgr': 'unattended-upgrade' };
const countText = (list: { name: string; count: number }[]) =>
  list
    .map((p) => {
      const n = FULL_NAMES[p.name] ?? p.name;
      return p.count > 1 ? `${n} ×${p.count}` : n;
    })
    .join(', ');

const placeOf = (tty: string) => (tty.startsWith('seat') || tty.startsWith(':') ? 'at the desktop' : tty.startsWith('tty') ? 'on a text console' : 'in a terminal or over SSH');

/** People, not sessions: one account at the desktop and on a console is one person. */
export function describeSessions(sessions: { user: string; tty: string }[]): { text: string; detail: string } {
  const people = new Map<string, string[]>();
  for (const s of sessions) {
    const places = people.get(s.user) ?? [];
    const p = placeOf(s.tty);
    if (!places.includes(p)) places.push(p);
    people.set(s.user, places);
  }
  const names = [...people.keys()];
  return {
    text: names.length === 1 ? `${names[0]} is signed in` : `${names.length} people are signed in`,
    detail: [...people].slice(0, 4).map(([u, p]) => `${u}: ${p.join(', ')}`).join('; '),
  };
}

/** What is running that a restart would interrupt, from the last check and the host's rules. */
export function busyReport(s: HostStatus | undefined, rules: BusyRules, daemonJob: string | null): { items: BusyItem[]; busy: boolean; blocking: boolean } {
  const items: BusyItem[] = [];
  if (daemonJob) items.push({ kind: 'job', text: `Overseer is running a job: ${daemonJob}` });
  if (s?.ok) {
    const watched = s.procs.filter((p) => matchesWatch(p.name, rules.watch));
    const updating = watched.filter((p) => UPDATE_NAMES.some((u) => p.name.toLowerCase().startsWith(u)));
    const building = watched.filter((p) => !updating.includes(p));
    if (updating.length) items.push({ kind: 'update', text: 'Packages are being installed or updated', detail: countText(updating) });
    if (building.length) items.push({ kind: 'build', text: 'Work is in progress', detail: countText(building) });
    if (rules.cpu_percent > 0) {
      const seen = new Set<string>();
      const heavy = s.busy_cpu.filter((c) => c.pcpu >= rules.cpu_percent && !seen.has(c.name) && seen.add(c.name)).slice(0, 2);
      for (const c of heavy) {
        const cores = c.pcpu / 100;
        items.push({ kind: 'cpu', text: `${c.name} is working hard`, detail: `about ${cores >= 10 ? Math.round(cores) : cores.toFixed(1)} cores' worth of CPU${s.facts?.cores ? ` of ${s.facts.cores}` : ''}` });
      }
    }
    const load1 = Number.parseFloat(s.facts?.load ?? '');
    if (s.facts?.cores && Number.isFinite(load1) && load1 / s.facts.cores >= 0.8) items.push({ kind: 'load', text: 'The machine is heavily loaded', detail: `load ${load1} on ${s.facts.cores} cores` });
    if (rules.vms) {
      const up = s.vms.filter((v) => /^running/i.test(v.state));
      if (up.length) items.push({ kind: 'vm', text: `${up.length} virtual machine${up.length === 1 ? ' is' : 's are'} running`, detail: up.map((v) => v.name).join(', ') });
    }
    if (rules.sessions && s.sessions.length) {
      const d = describeSessions(s.sessions);
      items.push({ kind: 'session', text: d.text, detail: d.detail });
    }
  }
  return { items, busy: items.length > 0, blocking: items.length > 0 && rules.on_busy === 'block' };
}

export type BusyReport = ReturnType<typeof busyReport>;

/** One line for a dialog: "3 things are running: ...". */
export function busySentence(items: BusyItem[]): string {
  return items.map((i) => (i.detail ? `${i.text} (${i.detail})` : i.text)).join('; ');
}

// ---- before and after reboot tasks ---------------------------------------------------------------------------

export type TaskKindId = TaskAction['kind'];

export interface TaskKindInfo {
  kind: TaskKindId;
  label: string;
  /** Where it makes sense; the daemon refuses it anywhere else. */
  when: ('before' | 'after')[];
  help: string;
}

export const TASK_KINDS: TaskKindInfo[] = [
  { kind: 'wait_idle', label: 'Wait until the host is idle', when: ['before', 'after'], help: 'Waits until nothing counts as busy under the busy rules, up to a limit. If it is still busy then, the task fails.' },
  { kind: 'shutdown_vms', label: 'Shut down virtual machines', when: ['before'], help: 'Asks libvirt to shut each machine down (a power-button press) and waits until it is off. Windows guests honour it; macOS guests do not, so stop those from inside with a hook. Nothing is ever forced; a machine that does not stop in time fails the task.' },
  { kind: 'stop_containers', label: 'Stop containers', when: ['before'], help: 'Runs docker stop on each, giving it the time limit to finish cleanly.' },
  { kind: 'start_vms', label: 'Start virtual machines', when: ['after'], help: 'Starts these machines. Leave the names empty to start the ones that were running just before the reboot.' },
  { kind: 'start_containers', label: 'Start containers', when: ['after'], help: 'Starts these containers. Leave the names empty to start the ones that were running just before the reboot.' },
  { kind: 'run_hook', label: 'Run a hook', when: ['before', 'after'], help: 'Runs a script you installed in /etc/overseer/hooks on the host. Hooks are never created from here: only a person with root on the host can add one.' },
];

export function newAction(kind: TaskKindId): TaskAction {
  switch (kind) {
    case 'wait_idle':
      return { kind, max_minutes: 30 };
    case 'shutdown_vms':
      return { kind, names: [], timeout_minutes: 10 };
    case 'stop_containers':
      return { kind, names: [], timeout_secs: 30 };
    case 'start_vms':
    case 'start_containers':
      return { kind, names: [] };
    case 'run_hook':
      return { kind, name: '', timeout_minutes: 10 };
  }
}

/** "Shut the VMs down" -> "shut-the-vms-down": the id rules are lowercase letters, digits and dashes, at most 40. */
export function slugify(title: string): string {
  const s = title.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 36).replace(/-+$/, '');
  return s || 'task';
}

export function uniqueTaskId(base: string, taken: string[]): string {
  if (!taken.includes(base)) return base;
  for (let n = 2; n < 1000; n++) {
    const id = `${base}-${n}`;
    if (!taken.includes(id)) return id;
  }
  return `${base}-${taken.length + 1}`;
}

const list = (names: string[], none: string) => (names.length ? names.join(', ') : none);

/** What a task does, in a sentence. */
export function taskSummary(a: TaskAction): string {
  switch (a.kind) {
    case 'wait_idle':
      return `Wait until the host is idle (up to ${a.max_minutes} min)`;
    case 'shutdown_vms':
      return `Shut down ${list(a.names, 'every running virtual machine')} (up to ${a.timeout_minutes} min)`;
    case 'stop_containers':
      return `Stop ${list(a.names, 'every running container')} (${a.timeout_secs} s each)`;
    case 'start_vms':
      return `Start ${list(a.names, 'the virtual machines that were running before')}`;
    case 'start_containers':
      return `Start ${list(a.names, 'the containers that were running before')}`;
    case 'run_hook':
      return `Run the hook ${a.name || '(none chosen)'} (up to ${a.timeout_minutes} min)`;
  }
}

/** Whether the policy shuts virtual machines down before a reboot (an enabled task of that kind). */
export function shutsVmsDown(p: Policy | null): boolean {
  return !!p?.before_reboot.some((t) => t.enabled && t.action.kind === 'shutdown_vms');
}

export interface RebootStep {
  phase: 'before' | 'reboot' | 'after';
  text: string;
  /** The task's title, when this step is a task. */
  title?: string;
  continues?: boolean;
}

/** The enabled tasks in the order the daemon runs them, with the reboot itself between the two lists. */
export function rebootSteps(p: Policy): RebootStep[] {
  const steps = (phase: 'before' | 'after') => (phase === 'before' ? p.before_reboot : p.after_reboot).filter((t) => t.enabled).map((t) => ({ phase, text: taskSummary(t.action), title: t.title, continues: t.on_failure === 'continue' }));
  return [...steps('before'), { phase: 'reboot' as const, text: 'Reboot the host' }, ...steps('after')];
}

// ---- the fleet dashboard and bulk actions --------------------------------------------------------------------

export type DaemonFreshness = 'checking' | 'current' | 'outdated' | 'stopped' | 'missing' | 'unknown';

/** Is the daemon on a host the one this app would install? Compares the version it reports with the bundle's. */
export function daemonFreshness(availability: string, version: string | undefined, bundle: string | null): DaemonFreshness {
  if (availability === 'checking') return 'checking';
  if (availability === 'not_installed') return 'missing';
  if (availability === 'daemon_stopped' || availability === 'not_in_group') return 'stopped';
  if (availability !== 'ready' || !version) return 'unknown';
  if (!bundle) return 'unknown';
  return compareVersions(version, bundle) < 0 ? 'outdated' : 'current';
}

/** Compare dotted numeric versions: -1, 0 or 1. Non-numeric parts count as 0. */
export function compareVersions(a: string, b: string): number {
  const pa = a.replace(/^v/, '').split('.').map((n) => Number.parseInt(n, 10) || 0);
  const pb = b.replace(/^v/, '').split('.').map((n) => Number.parseInt(n, 10) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d !== 0) return d < 0 ? -1 : 1;
  }
  return 0;
}

export type BulkKind = 'daemon' | 'updates' | 'reboot' | 'shutdown' | 'settings' | 'service';

export interface BulkFacts {
  local: boolean;
  /** Left out of bulk actions by the person (it stays listed and monitored). */
  excluded?: boolean;
  /** Daemon availability as the window knows it. */
  availability: string;
  freshness: DaemonFreshness;
  signInUser: string;
  sudoAccount: { label: string; username: string; has_password: boolean } | null;
  updates: number;
  /** The restart verdict's action when the daemon has been asked, else what the last check suggests. */
  restart: 'none' | 'restart-services' | 'reboot';
  blockers: number;
  busyBlocking: boolean;
  /** The name the daemon reports for its own machine; a shutdown must repeat it. */
  daemonHost: string;
  vmsRunning: number;
  /** An enabled before-restart task shuts virtual machines down neatly. */
  shutsVms: boolean;
  /** Why the fan controller refuses a reboot now (a fresh critical state), else null. */
  thermalBlock?: string | null;
  /** The fan controller's warning for a long upgrade or a reboot, else null. */
  thermalCaution?: string | null;
  /** The daemon says one of its jobs is running (a settings change is refused then). */
  jobRunning?: boolean;
  /** `StatusInfo.features` as the daemon reported them (a service run needs `services/2`). */
  features?: readonly string[] | null;
}

export interface Eligibility {
  ok: boolean;
  /** Why not, in a sentence, or what will happen when it is fine. */
  reason: string;
  /** Allowed, but the person should read this first (a fan controller that is down or stale, protective cooling). */
  warning?: string;
}

/** Whether a server can take part in copying update settings. A reason that starts with "Not started" is a server that may
 * be tried again later (it is picked up by "Retry the ones that did not finish"); any other reason is final for now.
 * The device the app runs on may take part: a settings write cannot cut the app off, unlike a restart or an install. */
export function settingsEligibility(f: { excluded?: boolean; availability: string; jobRunning?: boolean }): Eligibility {
  if (f.excluded) return { ok: false, reason: 'Left out of bulk actions. Turn it back on in the fleet list.' };
  if (f.availability === 'not_installed') return { ok: false, reason: 'The daemon is not installed on this server.' };
  if (f.availability !== 'ready') return { ok: false, reason: 'Not started: the daemon does not answer on this server.' };
  if (f.jobRunning) return { ok: false, reason: 'Not started: a job is running on this server.' };
  return { ok: true, reason: 'Its update settings will be read, compared and, if they differ, written.' };
}

/** The newest feature a service run needs: the reload, clear-failure and protection answers every skip is built from. */
export const SERVICE_RUN_FEATURE = 'services/2';

/** Whether a server can take part in a service run, before its unit is read. `Not started` marks what a retry picks up again.
 * Like a settings write, a service action cannot cut the app off (a guarded unit is never touched), so this device may take part. */
export function serviceEligibility(f: { excluded?: boolean; availability: string; jobRunning?: boolean; features?: readonly string[] | null }): Eligibility {
  if (f.excluded) return { ok: false, reason: 'Left out of bulk actions. Turn it back on in the fleet list.' };
  if (f.availability === 'not_installed') return { ok: false, reason: 'The daemon is not installed on this server.' };
  if (f.availability !== 'ready') return { ok: false, reason: 'Not started: the daemon does not answer on this server.' };
  if (hostCanManage(f.features).version < 2) return { ok: false, reason: reasonSentence('old_daemon', { feature: SERVICE_RUN_FEATURE }) };
  if (f.jobRunning) return { ok: false, reason: 'Not started: a job is running on this server.' };
  return { ok: true, reason: 'Its unit will be read and, if the action applies, changed.' };
}

/** Whether a host can take part in a bulk action, and why not. The daemon and installer re-check everything. */
export function bulkEligibility(kind: BulkKind, f: BulkFacts): Eligibility {
  if (kind === 'settings') return settingsEligibility(f);
  if (kind === 'service') return serviceEligibility(f);
  if (f.local) return { ok: false, reason: kind === 'daemon' ? 'This is the device the app runs on. Update it from a terminal.' : 'This is the device the app runs on.' };
  if (f.excluded && kind !== 'daemon') return { ok: false, reason: 'Left out of bulk actions. Turn it back on in the fleet list.' };
  if (kind === 'daemon') {
    if (!f.sudoAccount) return { ok: false, reason: 'No sudo account is chosen for this server.' };
    if (f.sudoAccount.username !== f.signInUser) return { ok: false, reason: `The sudo account is for ${f.sudoAccount.username}, but the app signs in as ${f.signInUser}.` };
    if (!f.sudoAccount.has_password) return { ok: false, reason: `The account "${f.sudoAccount.label}" has no saved password.` };
    if (f.freshness === 'missing') {
      return { ok: true, reason: 'Not installed: will install the daemon, running as the account you choose first.' };
    }
    if (f.freshness === 'current') return { ok: true, reason: 'Already the newest version; this reinstalls it.' };
    return { ok: true, reason: f.freshness === 'outdated' ? 'Newer daemon available.' : 'Will update the daemon.' };
  }
  if (f.availability !== 'ready') return { ok: false, reason: 'Needs the daemon running on the server.' };
  if (kind === 'updates') {
    if (f.updates === 0) return { ok: false, reason: 'Nothing to install.' };
    return { ok: true, reason: `${f.updates} update${f.updates === 1 ? '' : 's'} waiting.`, ...(f.thermalCaution ? { warning: f.thermalCaution } : {}) };
  }
  if (kind === 'shutdown') {
    if (!f.daemonHost) return { ok: false, reason: 'The daemon has not said which machine it is yet.' };
    if (f.busyBlocking) return { ok: false, reason: 'The host is busy and its rules block restarts and shutdowns.' };
    if (f.vmsRunning > 0 && !f.shutsVms) return { ok: false, reason: `${f.vmsRunning} virtual machine${f.vmsRunning === 1 ? ' is' : 's are'} running and no before-restart task shuts them down neatly. Add that task on its Rules tab first.` };
    return { ok: true, reason: f.vmsRunning > 0 ? 'Its virtual machines are shut down neatly first.' : 'Will power off.' };
  }
  if (f.restart !== 'reboot') return { ok: false, reason: f.restart === 'restart-services' ? 'Only services need restarting, not the machine.' : 'No restart is needed.' };
  if (f.thermalBlock) return { ok: false, reason: f.thermalBlock };
  if (f.blockers > 0) return { ok: false, reason: `A reboot is not safe: ${f.blockers} blocker${f.blockers === 1 ? '' : 's'} in the verdict.` };
  if (f.busyBlocking) return { ok: false, reason: 'The host is busy and its rules block restarts.' };
  return { ok: true, reason: 'A reboot is recommended.', ...(f.thermalCaution ? { warning: f.thermalCaution } : {}) };
}

export interface FleetTotals {
  hosts: number;
  reachable: number;
  updates: number;
  security: number;
  needRestart: number;
  daemonsCurrent: number;
  daemonsOutdated: number;
  daemonsMissing: number;
  busy: number;
  /** Hosts whose fan controller reports an alarm or protective cooling. */
  thermalAlerts: number;
  /** Hosts with a fan controller whose readings cannot be trusted right now (down, stale, no data). */
  thermalUnwatched: number;
}

export function fleetTotals(rows: { status: HostStatus | undefined; freshness: DaemonFreshness; local: boolean; busy: number }[]): FleetTotals {
  const t: FleetTotals = { hosts: rows.length, reachable: 0, updates: 0, security: 0, needRestart: 0, daemonsCurrent: 0, daemonsOutdated: 0, daemonsMissing: 0, busy: 0, thermalAlerts: 0, thermalUnwatched: 0 };
  for (const r of rows) {
    if (r.status?.ok) {
      t.reachable += 1;
      t.updates += r.status.updates.length;
      t.security += r.status.updates.filter((u) => isSecurityRepo(u.repo)).length;
      if (restartNeeded(r.status)) t.needRestart += 1;
      const hot = thermalNeedsAttention(r.status);
      if (hot === 'alert') t.thermalAlerts += 1;
      else if (hot === 'unwatched') t.thermalUnwatched += 1;
    }
    if (!r.local) {
      if (r.freshness === 'current') t.daemonsCurrent += 1;
      else if (r.freshness === 'outdated') t.daemonsOutdated += 1;
      else if (r.freshness === 'missing') t.daemonsMissing += 1;
    }
    if (r.busy > 0) t.busy += 1;
  }
  return t;
}

// ---- the fleet's attention feed -----------------------------------------------------------------------------

/** A one-click fix for an issue: it opens the confirmation for that action with the server already chosen. */
export interface IssueAct {
  kind: BulkKind;
  label: string;
}

export interface FleetIssue {
  host: string;
  name: string;
  tone: 'down' | 'warn' | 'info';
  text: string;
  /** Where "Open" goes on that host. */
  go: TabId;
  act?: IssueAct;
}

export interface FleetIssueInput {
  host: string;
  name: string;
  local: boolean;
  excluded: boolean;
  status: HostStatus | undefined;
  restart: 'none' | 'restart-services' | 'reboot';
  freshness: DaemonFreshness;
  busyItems: number;
}

const plural1 = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** What across the fleet needs a person, most urgent first: unreachable, then full disks and failed services, then
 * restarts and security updates, then the rest. Quiet hosts contribute nothing. */
export function fleetIssues(rows: FleetIssueInput[]): FleetIssue[] {
  const out: FleetIssue[] = [];
  for (const r of rows) {
    const s = r.status;
    if (!s) continue;
    const add = (tone: FleetIssue['tone'], text: string, go: TabId, act?: IssueAct) => out.push({ host: r.host, name: r.name, tone, text, go, act: r.excluded && act?.kind !== 'daemon' ? undefined : act });
    if (!s.ok) {
      add('down', 'Cannot be reached.', 'connection');
      continue;
    }
    const full = fullestDisk(s);
    if (full && full.percent >= 90) add(full.percent >= 95 ? 'down' : 'warn', `${full.mount === '/' ? 'The root disk' : `The disk at ${full.mount}`} is ${full.percent}% full.`, 'overview');
    const failed = s.services.filter((x) => x.active === 'failed').length;
    if (failed) add('down', `${plural1(failed, 'service has', 'services have')} failed.`, 'services');
    const t = s.thermal;
    if (t?.state === 'alarm') add('down', `${t.headline}. A reboot is refused until it clears.`, 'overview');
    else if (t && thermalNeedsAttention(s)) add('warn', t.state === 'elevated' ? `${t.headline}.` : `${t.caution ?? t.headline}`, 'overview');
    if (r.restart === 'reboot') add('warn', 'A restart is recommended.', 'overview', t?.reboot_blocker ? undefined : { kind: 'reboot', label: 'Restart…' });
    const security = s.updates.filter((u) => isSecurityRepo(u.repo)).length;
    if (security) add('warn', `${plural1(security, 'security update is', 'security updates are')} waiting.`, 'updates', { kind: 'updates', label: 'Install updates' });
    if (!r.local && (r.freshness === 'outdated' || r.freshness === 'missing')) add('info', r.freshness === 'missing' ? 'The daemon is not installed.' : 'The daemon can be updated.', 'overview', { kind: 'daemon', label: r.freshness === 'missing' ? 'Install daemon' : 'Update daemon' });
    if (r.excluded) add('info', 'Left out of bulk actions.', 'overview');
  }
  const rank = { down: 0, warn: 1, info: 2 } as const;
  return out.map((v, i) => ({ v, i })).sort((a, b) => rank[a.v.tone] - rank[b.v.tone] || a.i - b.i).map((x) => x.v);
}

// ---- stopping guests cleanly: the two hooks (docs/HOST_SHUTDOWN.md) ------------------------------------------

export const GUEST_HOOKS = { stop: 'stop-guests', guard: 'guard-guests-off' } as const;

export interface GuestHookState {
  stopInstalled: boolean;
  guardInstalled: boolean;
  /** An enabled before-restart task already runs each hook. */
  stopTask: boolean;
  guardTask: boolean;
  /** Both hooks are installed and not yet in the policy, so the one-click setup applies. */
  canAdd: boolean;
  /** Both are installed and in the policy, the guard after the stop. */
  ready: boolean;
}

export function guestHookState(hooks: string[], p: Policy | null): GuestHookState {
  const before = p?.before_reboot ?? [];
  const idx = (name: string) => before.findIndex((t) => t.enabled && t.action.kind === 'run_hook' && t.action.name === name);
  const stopI = idx(GUEST_HOOKS.stop);
  const guardI = idx(GUEST_HOOKS.guard);
  const stopInstalled = hooks.includes(GUEST_HOOKS.stop);
  const guardInstalled = hooks.includes(GUEST_HOOKS.guard);
  return {
    stopInstalled,
    guardInstalled,
    stopTask: stopI >= 0,
    guardTask: guardI >= 0,
    canAdd: stopInstalled && guardInstalled && (stopI < 0 || guardI < 0),
    ready: stopInstalled && guardInstalled && stopI >= 0 && guardI > stopI,
  };
}

// ---- what saving a policy would change ------------------------------------------------------------------------

/** The differences between the saved policy and an edited one, one plain sentence each, in the order a person reads
 * them: the busy rules first, then the before and after tasks. Empty when nothing differs. */
export function policyChanges(saved: Policy, edited: Policy): string[] {
  const out: string[] = [];
  const b0 = saved.busy;
  const b1 = edited.busy;
  const added = b1.watch.filter((w) => !b0.watch.includes(w));
  const removed = b0.watch.filter((w) => !b1.watch.includes(w));
  if (added.length) out.push(`Busy rules: now also watching ${added.join(', ')}.`);
  if (removed.length) out.push(`Busy rules: no longer watching ${removed.join(', ')}.`);
  if (b0.cpu_percent !== b1.cpu_percent) out.push(`Busy rules: the CPU threshold goes from ${b0.cpu_percent}% to ${b1.cpu_percent}%${b1.cpu_percent === 0 ? ' (off)' : ''}.`);
  if (b0.vms !== b1.vms) out.push(`Busy rules: running virtual machines ${b1.vms ? 'now count as busy' : 'no longer count as busy'}.`);
  if (b0.sessions !== b1.sessions) out.push(`Busy rules: people signed in ${b1.sessions ? 'now count as busy' : 'no longer count as busy'}.`);
  if (b0.on_busy !== b1.on_busy) out.push(`Busy rules: a busy host will ${b1.on_busy === 'block' ? 'now refuse restarts (block)' : 'now only warn before restarts'}.`);
  const phases: [string, PolicyTaskLike[], PolicyTaskLike[]][] = [
    ['before the reboot', saved.before_reboot, edited.before_reboot],
    ['after the reboot', saved.after_reboot, edited.after_reboot],
  ];
  for (const [where, a, b] of phases) {
    const was = new Map(a.map((t) => [t.id, t]));
    const now = new Map(b.map((t) => [t.id, t]));
    for (const t of b) if (!was.has(t.id)) out.push(`Added ${where}: ${t.title} (${taskSummary(t.action)}).`);
    for (const t of a) if (!now.has(t.id)) out.push(`Removed ${where}: ${t.title}.`);
    for (const t of b) {
      const o = was.get(t.id);
      if (!o) continue;
      if (o.enabled !== t.enabled) out.push(`${t.enabled ? 'Turned on' : 'Turned off'} ${where}: ${t.title}.`);
      if (JSON.stringify(o.action) !== JSON.stringify(t.action)) out.push(`Changed ${where}: ${t.title} now does “${taskSummary(t.action)}”.`);
      if (o.on_failure !== t.on_failure) out.push(`Changed ${where}: ${t.title} ${t.on_failure === 'continue' ? 'now carries on if it fails' : 'now stops the reboot if it fails'}.`);
    }
    const shared = a.filter((t) => now.has(t.id)).map((t) => t.id);
    const order = b.filter((t) => was.has(t.id)).map((t) => t.id);
    if (shared.join() !== order.join()) out.push(`Reordered the tasks ${where}.`);
  }
  const r0 = new Map((saved.services?.protect ?? []).map((r) => [r.pattern, r]));
  const r1 = new Map((edited.services?.protect ?? []).map((r) => [r.pattern, r]));
  for (const [pattern, r] of r1) {
    const o = r0.get(pattern);
    if (!o) out.push(`Protection: ${pattern} is now ${r.level}.`);
    else if (o.level !== r.level || o.why !== r.why) out.push(`Protection: the rule for ${pattern} changed (${r.level}).`);
  }
  for (const pattern of r0.keys()) if (!r1.has(pattern)) out.push(`Protection: the rule for ${pattern} is removed.`);
  return out;
}

type PolicyTaskLike = Policy['before_reboot'][number];

export interface IssueGroup {
  kind: BulkKind;
  label: string;
  hosts: string[];
}

const GROUP_LABEL: Record<BulkKind, (n: number) => string> = {
  updates: (n) => `Install updates on ${n} servers`,
  reboot: (n) => `Restart ${n} servers`,
  daemon: (n) => `Update the daemon on ${n} servers`,
  shutdown: (n) => `Shut down ${n} servers`,
  settings: (n) => `Copy update settings to ${n} servers`,
  service: (n) => `Change a service on ${n} servers`,
};

/** When the same fix applies to two or more servers, one button for all of them. */
export function issueGroups(issues: FleetIssue[]): IssueGroup[] {
  const byKind = new Map<BulkKind, string[]>();
  for (const i of issues) {
    if (!i.act) continue;
    const list = byKind.get(i.act.kind) ?? [];
    if (!list.includes(i.host)) list.push(i.host);
    byKind.set(i.act.kind, list);
  }
  return [...byKind].filter(([, hosts]) => hosts.length >= 2).map(([kind, hosts]) => ({ kind, label: GROUP_LABEL[kind](hosts.length), hosts }));
}

// ---- getting started -------------------------------------------------------------------------------------------

export interface SetupInput {
  remote: number;
  withPassword: number;
  daemonsInstalled: number;
  /** How many servers are known to have no daemon (the others that lack one could not be checked: unreachable, still checking). Defaults to all that lack one. */
  daemonsMissing?: number;
  /** `valid`, `unsigned`, ... as the app reports the bundle; null when no bundle is built. */
  bundleSignature: string | null;
}

export interface SetupStep {
  id: 'servers' | 'passwords' | 'daemons' | 'signing';
  title: string;
  detail: string;
  done: boolean;
  optional: boolean;
  /** The button that does it, when the app can. */
  cta: { id: 'add' | 'accounts' | 'daemon'; label: string } | null;
}

/** What is left before the app is fully useful. The first three are needed; signing is a safeguard. */
export function setupSteps(i: SetupInput): SetupStep[] {
  const none = i.remote === 0;
  const lacking = Math.max(0, i.remote - i.daemonsInstalled);
  const missing = Math.min(lacking, i.daemonsMissing ?? lacking);
  const unchecked = lacking - missing;
  return [
    { id: 'servers', title: 'Add your servers', detail: none ? 'Nothing but this device is listed yet.' : `${i.remote} server${i.remote === 1 ? '' : 's'} listed.`, done: !none, optional: false, cta: none ? { id: 'add', label: 'Add a server' } : null },
    {
      id: 'passwords',
      title: 'Save a sudo password for each server',
      detail: none ? 'After the servers are added.' : i.withPassword >= i.remote ? 'Saved in the system keyring for every server.' : `${i.withPassword} of ${i.remote} have one. It lives only in the system keyring and is used only by sudo, over SSH.`,
      done: !none && i.withPassword >= i.remote,
      optional: false,
      cta: !none && i.withPassword < i.remote ? { id: 'accounts', label: 'Open Accounts' } : null,
    },
    {
      id: 'daemons',
      title: 'Install the daemon on each server',
      detail: none
        ? 'After the servers are added.'
        : i.daemonsInstalled >= i.remote
          ? 'Running everywhere.'
          : `${i.daemonsInstalled} of ${i.remote} have it.${unchecked > 0 ? ` ${unchecked} could not be checked (unreachable or still checking).` : ''} It is what updates, restarts and agents go through.`,
      done: !none && i.daemonsInstalled >= i.remote,
      optional: false,
      cta: !none && missing > 0 ? { id: 'daemon', label: `Install on ${missing}` } : null,
    },
    {
      id: 'signing',
      title: 'Sign the install bundle',
      detail: i.bundleSignature === 'valid' ? 'The bundle is signed by your pinned release key.' : i.bundleSignature === null ? 'No bundle is built yet (deploy/build-bundle.sh).' : 'The bundle is not signed by a pinned key. Create a release key and rebuild it (deploy/README.md).',
      done: i.bundleSignature === 'valid',
      optional: true,
      cta: null,
    },
  ];
}

// ---- the account the daemon runs as -----------------------------------------------------------------------------------

/** The account line of the daemon panel: which user and group, and whether Overseer made them. */
export function accountText(a: AccountInfo | null | undefined): { who: string; origin: string; access: string } | null {
  if (!a) return null;
  const others = a.groups.filter((g) => g !== a.group);
  const who = `${a.user} (group ${a.group}${others.length ? `; also ${others.join(', ')}` : ''})`;
  const origin =
    a.origin === 'created' ? 'Created by the Overseer installer' : a.origin === 'existing' ? 'An existing account Overseer only runs as' : 'Installed without a record, so it is not known who made it';
  const names = [...a.allowed_users, ...a.allowed_groups.map((g) => `group ${g}`)];
  const access = names.length ? `${names.join(', ')} (and root)` : 'only root';
  return { who, origin, access };
}

/** What the uninstall dialog may offer about the account: only an account the installer created, and in the words the
 * person confirms. Anything else is never offered for removal. */
export function accountRemoval(a: AccountInfo | null | undefined): { offer: boolean; sentence: string; why: string } {
  if (!a) return { offer: false, sentence: '', why: 'The account is not known: the daemon did not report it.' };
  if (a.origin === 'created') {
    return { offer: true, sentence: `Remove the ${a.user} service account and the ${a.group} group`, why: '' };
  }
  return {
    offer: false,
    sentence: '',
    why: a.origin === 'existing' ? `${a.user} already existed before Overseer, so it is never removed.` : `Overseer cannot tell whether it created ${a.user}, so it is never removed.`,
  };
}

/** Names the installer accepts for an account it creates or runs as (checked again on the host). */
export const validAccountName = (n: string): boolean => /^[A-Za-z_][A-Za-z0-9_.-]{0,31}$/.test(n) && n !== 'root';

/** Split what a person typed ("alice, bob  ops") into distinct names, in the order given. */
export function parseNames(text: string): string[] {
  const out: string[] = [];
  for (const n of text.split(/[\s,]+/)) if (n && !out.includes(n)) out.push(n);
  return out;
}

/** Why a list of users and groups cannot be saved, in a sentence; empty when it can. The host checks again and also
 * refuses names that do not exist there. */
export function accessProblem(users: string[], groups: string[]): string {
  if (users.length > 64 || groups.length > 64) return 'At most 64 users and 64 groups.';
  const bad = [...users, ...groups].find((n) => !/^[A-Za-z_][A-Za-z0-9_.-]{0,31}$/.test(n));
  return bad ? `"${bad}" is not a usable user or group name.` : '';
}

/** The confirmation sentence for switching accounts, in words about what will and will not be created. */
export function accountSwitchText(spec: AccountSpec, current: AccountInfo | null | undefined): { title: string; body: string } {
  const from = current ? ` from ${current.user}` : '';
  if (spec.mode === 'existing') {
    return {
      title: `Run the daemon as ${spec.user}`,
      body: `Overseer will restart as ${spec.user}${from}. ${spec.user} already exists and is not changed. Nothing is created. If the daemon does not come back under it, the change is undone by itself.`,
    };
  }
  return {
    title: `Create ${spec.name} and run the daemon as it`,
    body: `This creates a system account ${spec.name} and a group of the same name (it will not run if either already exists), then restarts Overseer as it${from}. ${current ? `${current.user} is left alone and is never removed.` : ''} If the daemon does not come back, the change is undone, but the new account is kept for you to remove.`,
  };
}

/** The stages a run may leave out, with the words the options panel shows. Order is the order they run in. */
export const SKIPPABLE_STAGES: { id: SkipStage; label: string; hint: string }[] = [
  { id: 'autoremove', label: 'Remove unused packages', hint: 'apt autoremove --purge' },
  { id: 'rc-purge', label: 'Purge leftover configuration', hint: 'packages removed earlier that left settings behind' },
  { id: 'snap-refresh', label: 'Refresh snaps', hint: 'snap refresh' },
  { id: 'snap-prune', label: 'Remove old snap revisions', hint: 'rollback copies kept by snapd; they can no longer be rolled back to' },
  { id: 'firmware', label: 'Firmware', hint: 'fwupd handling' },
];

/** The options as the daemon wants them: defaults left out, skipped stages in run order and without repeats. */
export function cleanRunOptions(o: { safe_upgrade?: boolean; autoclean?: boolean; skip?: SkipStage[] }): RunOptions {
  const out: RunOptions = {};
  if (o.safe_upgrade) out.safe_upgrade = true;
  if (o.autoclean) out.autoclean = true;
  const skip = SKIPPABLE_STAGES.map((s) => s.id).filter((id) => o.skip?.includes(id));
  if (skip.length) out.skip = skip;
  return out;
}

export function isDefaultRunOptions(o: RunOptions): boolean {
  return Object.keys(cleanRunOptions(o)).length === 0;
}

/** What the options mean, one phrase each, for the confirmation and the panel's summary. Empty for the defaults. */
export function runOptionPhrases(o: RunOptions): string[] {
  const c = cleanRunOptions(o);
  const out: string[] = [];
  if (c.safe_upgrade) out.push('upgrade without removing any installed package');
  if (c.autoclean) out.push('clean only obsolete cache files');
  for (const id of c.skip ?? []) out.push(`skip “${SKIPPABLE_STAGES.find((s) => s.id === id)?.label ?? id}”`);
  return out;
}

// ---- per-device update settings (saved on the host, used by every run) -----------------------------------------

export function defaultUpdateSettings(): UpdateSettings {
  return { upgrade_mode: 'full', cache_clean: 'all', skip: [], locks: [] };
}

/** The same settings with the stages in run order and the locks by name, so equal settings compare equal. */
export function normalizeSettings(s: UpdateSettings): UpdateSettings {
  const order = SKIPPABLE_STAGES.map((x) => x.id);
  return {
    upgrade_mode: s.upgrade_mode,
    cache_clean: s.cache_clean,
    skip: order.filter((id) => s.skip.includes(id)),
    locks: [...s.locks].sort((a, b) => a.package.localeCompare(b.package)).map((l) => ({ package: l.package, ...(l.version ? { version: l.version } : {}), ...(l.since ? { since: l.since } : {}) })),
  };
}

export function sameSettings(a: UpdateSettings, b: UpdateSettings): boolean {
  return JSON.stringify(normalizeSettings(a)) === JSON.stringify(normalizeSettings(b));
}

/** What saving would do, one plain sentence per change; empty when nothing differs. Locks say what happens at once. */
export function settingsChanges(before: UpdateSettings, after: UpdateSettings): string[] {
  const out: string[] = [];
  if (before.upgrade_mode !== after.upgrade_mode) out.push(after.upgrade_mode === 'safe' ? 'Upgrades will never remove an installed package.' : 'Upgrades may remove packages again (full upgrade).');
  if (before.cache_clean !== after.cache_clean) out.push(after.cache_clean === 'obsolete' ? 'The download cache will keep still-current packages.' : 'The whole download cache will be cleaned.');
  for (const s of SKIPPABLE_STAGES) {
    const was = before.skip.includes(s.id);
    const now = after.skip.includes(s.id);
    if (!was && now) out.push(`“${s.label}” will no longer run.`);
    if (was && !now) out.push(`“${s.label}” will run again.`);
  }
  const names = (x: UpdateSettings) => new Set(x.locks.map((l) => l.package));
  for (const l of after.locks) if (!names(before).has(l.package)) out.push(`Lock ${l.package}: held at the version installed now, at once. Updates skip it until you unlock it.`);
  for (const l of before.locks) if (!names(after).has(l.package)) out.push(`Unlock ${l.package}: it can be updated again.`);
  return out;
}

const PACKAGE_NAME = /^[a-z0-9][a-z0-9+.-]+(:[a-z0-9-]{1,16})?$/;

/** Why this text cannot be locked as an application; empty when it can. Mirrors the host's check, which has the last word. */
export function lockProblem(text: string, locks: PackageLock[]): string {
  const name = text.trim();
  if (!name) return '';
  if (name.length > 128 || !PACKAGE_NAME.test(name)) return 'Use the package name exactly as apt shows it: lowercase letters, digits, + - . (no wildcards).';
  if (locks.some((l) => l.package === name)) return `${name} is already locked.`;
  return '';
}

/** The hand-written rules in a policy file, one sentence each (they are shown, never changed or copied by the settings card). */
export function handRuleLines(file: SettingsInfo['file'] | null | undefined): string[] {
  if (!file) return [];
  const out: string[] = [];
  if (file.hold.length) out.push(`Locked by hand: ${file.hold.join(', ')}`);
  if (file.skip.length) out.push(`Stages turned off by hand: ${file.skip.join(', ')}`);
  if (file.upgrade_mode) out.push(`Upgrade mode set by hand: ${file.upgrade_mode}`);
  if (file.cache_clean) out.push(`Cache cleaning set by hand: ${file.cache_clean}`);
  return out;
}

/** The stages and modes the device already forces on every run (its saved settings and any hand-written rules). */
export function deviceFloors(info: SettingsInfo | null): { safe: boolean; autoclean: boolean; skip: Set<SkipStage> } {
  if (!info) return { safe: false, autoclean: false, skip: new Set() };
  const skip = new Set<SkipStage>(info.managed.skip);
  for (const n of info.file.skip) {
    const s = SKIPPABLE_STAGES.find((x) => x.id === n);
    if (s) skip.add(s.id);
  }
  return {
    safe: info.managed.upgrade_mode === 'safe' || info.file.upgrade_mode === 'safe',
    autoclean: info.managed.cache_clean === 'obsolete' || info.file.cache_clean === 'obsolete',
    skip,
  };
}

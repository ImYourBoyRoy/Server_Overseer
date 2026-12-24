// Mirrors the Rust structs in src-tauri/src/{inventory,probe}.rs. Keep the two in step.

export type Failure = 'unreachable' | 'auth_failed' | 'host_key' | 'timeout' | 'other';

export interface Address {
  addr: string;
  label: string;
  enabled: boolean;
}

export interface Host {
  id: string;
  name: string;
  role: string;
  tags: string[];
  user: string;
  local: boolean;
  /** `inventory` (Server_Manager, read-only), `app` (added here) or `local`. */
  source: string;
  removable: boolean;
  port: number;
  monitor: boolean;
  refresh_minutes: number;
  key_path: string;
  /** Settings saved in this app are layered over what the inventory says. */
  overridden: boolean;
  /** The saved account whose user name the app signs in with (empty when none is chosen). */
  login_account: string;
  addresses: Address[];
}

export interface Fleet {
  inventory_path: string | null;
  warning: string | null;
  hosts: Host[];
}

export interface AddressTest {
  addr: string;
  label: string;
  enabled: boolean;
  reachable: boolean;
  ms: number | null;
}

export interface Facts {
  hostname: string;
  os: string;
  kernel: string;
  newest_kernel: string;
  uptime_since: string;
  load: string;
  reboot_required: boolean;
  reboot_pkgs: string[];
  upgradable: number | null;
  root_used: string;
  mem_total_mb: number | null;
  mem_avail_mb: number | null;
  cores: number | null;
}

export interface AptAction {
  kind: string;
  package: string;
  old: string | null;
  new: string | null;
}

/** The restart verdict, the `restart` object inside the daemon's verdict document. */
export interface Verdict {
  action: 'none' | 'restart-services' | 'reboot';
  headline: string;
  reasons: string[];
  services: string[];
  unsafe_services: string[];
  services_known: boolean;
  blockers: string[];
  reboot_safe: boolean;
  guests_stopped_first: string[];
  notes: string[];
  next_steps: string[];
}

export interface RestartDoc {
  restart: Verdict;
}

/** The daemon's plan document. Only the parts the UI reads are typed. */
export interface PlanDoc {
  pending: boolean;
  version?: string;
  notes: string[];
  violations: unknown[];
  apt: {
    upgrade: AptAction[];
    autoremove: AptAction[];
    fix_broken: unknown[];
    rc_purge: { eligible: string[]; protected: string[] };
    index_age_hours: number | null;
  };
  snap: { available: boolean; refresh: unknown[]; prune: unknown[]; error: string | null };
  system: {
    dkms_problems: string[];
    required_services_down: string[];
    firmware: { updates: unknown[] };
  };
  policy?: { rules: string[]; source: string | null };
}

export interface UpdateItem {
  package: string;
  old: string | null;
  new: string;
  repo: string;
}

export interface ServiceItem {
  unit: string;
  active: string;
  sub: string;
  enabled: string | null;
  description: string;
}

export interface PortItem {
  proto: string;
  address: string;
  port: number;
  process: string | null;
  pid: number | null;
}

export interface ContainerItem {
  name: string;
  image: string;
  status: string;
  ports: string;
}

export interface VmItem {
  name: string;
  state: string;
}

export interface ProcCount {
  name: string;
  count: number;
}

export interface CpuUse {
  name: string;
  pcpu: number;
}

export interface LoginSession {
  user: string;
  tty: string;
  since: string;
  from: string;
}

/** When a restart is acceptable on one host. Saved in the app; a host with none uses the defaults. */
export interface BusyRules {
  watch: string[];
  cpu_percent: number;
  vms: boolean;
  sessions: boolean;
  on_busy: 'warn' | 'block';
}

export interface OwnAddress {
  addr: string;
  label: string;
}

export interface WebResult {
  addr: string;
  port: number;
  kind: 'http' | 'https' | 'none';
  status: number | null;
  server: string | null;
}

/** One mounted local disk (network shares and RAM disks are not listed). */
export interface DiskItem {
  device: string;
  fstype: string;
  mount: string;
  size_bytes: number;
  used_bytes: number;
  avail_bytes: number;
  percent: number;
}

export interface HostStatus {
  id: string;
  ok: boolean;
  error: string | null;
  error_kind: Failure | null;
  via: string | null;
  tests: AddressTest[];
  facts: Facts | null;
  updates: UpdateItem[];
  services: ServiceItem[];
  timers: ServiceItem[];
  ports: PortItem[];
  containers: ContainerItem[];
  vms: VmItem[];
  /** Addresses the server reports for itself (candidates to add to its connection). */
  own_addresses: OwnAddress[];
  /** Every mounted local disk, the root filesystem first. */
  disks: DiskItem[];
  /** Running program names with how many of each, busiest first. */
  procs: ProcCount[];
  /** The programs using the most CPU right now (100 = one core). */
  busy_cpu: CpuUse[];
  /** People logged in at a terminal. */
  sessions: LoginSession[];
  /** The fan controller's status (read only); absent from a probe that did not report it. */
  thermal?: ThermalReading | null;
  checked_at: number;
}

/** What the host's fan controller says, mirrored from `overseer_proto::thermal`. The rules (staleness, what blocks a reboot) live there. */
export type ThermalState = 'not_installed' | 'down' | 'stale' | 'no_data' | 'starting' | 'ok' | 'elevated' | 'alarm' | 'unknown';

export interface ThermalReading {
  state: ThermalState;
  mode: string | null;
  tier: string | null;
  /** False: the controller cannot set fans on this host, so it only reports. */
  racadm_supported: boolean | null;
  age_secs: number | null;
  hottest: { gpu_c: number | null; cpu_c: number | null; disk_c: number | null; inlet_c: number | null };
  fans: { count: number; min_rpm: number | null; max_rpm: number | null; pwm_percent: number | null };
  headline: string;
  detail: string[];
  /** A warning to show before a long upgrade or a reboot. */
  caution: string | null;
  /** Why a reboot is refused (a fresh critical state), else null. */
  reboot_blocker: string | null;
}

// ---- the daemon protocol (mirrors crates/overseer-proto) ---------------------------------------------

/** What a before or after-reboot task does. Closed: there is no kind that carries a command. */
export type TaskAction =
  | { kind: 'wait_idle'; max_minutes: number }
  | { kind: 'shutdown_vms'; names: string[]; timeout_minutes: number }
  | { kind: 'stop_containers'; names: string[]; timeout_secs: number }
  | { kind: 'start_vms'; names: string[] }
  | { kind: 'start_containers'; names: string[] }
  | { kind: 'run_hook'; name: string; timeout_minutes: number };

export interface PolicyTask {
  id: string;
  title: string;
  note: string;
  enabled: boolean;
  on_failure: 'stop' | 'continue';
  action: TaskAction;
  /** A label the author chose ("me", "claude"). */
  source: string;
  /** Set by the daemon: the account that last saved the task. */
  added_by: string;
  added_at: number;
}

/** The host's policy, kept and enforced by the daemon. */
export interface Policy {
  busy: BusyRules;
  before_reboot: PolicyTask[];
  after_reboot: PolicyTask[];
  /** The owner's protection rules. The daemon leaves the key out while there are none. */
  services?: ServiceRules;
}

/** One owner rule: a unit name pattern, how careful to be with it, and the sentence shown to anyone it stops. */
export interface ProtectRule {
  pattern: string;
  level: ProtectionLevel;
  why: string;
}

export interface ServiceRules {
  protect: ProtectRule[];
}

export interface BusyItemDto {
  kind: string;
  text: string;
  detail: string | null;
}

export type SettingSection = 'Unit' | 'Service' | 'Timer';

export interface UnitSetting {
  section: SettingSection;
  key: string;
  value: string;
}

/** One allow-listed setting the daemon will accept for a unit, with what it means. */
export interface SettingSpec {
  section: SettingSection;
  key: string;
  kind: 'text' | 'time' | 'calendar' | 'bool' | 'number' | 'size' | 'percent' | 'choice';
  list: boolean;
  help: string;
}

/** What the daemon reports about one service or timer (`read_unit`, `set_override`, `remove_override`). */
export interface UnitInfo {
  name: string;
  description: string;
  active: string;
  sub: string;
  enabled: string;
  fragment_path: string;
  /** The package that owns the unit file, or empty. */
  package: string;
  dropins: string[];
  documentation: string[];
  triggers: string[];
  triggered_by: string[];
  since: string;
  text: string;
  text_clipped: boolean;
  override_path: string;
  override_settings: UnitSetting[];
  override_foreign: boolean;
  editable: boolean;
  edit_note: string;
  allowed: SettingSpec[];
  // Arrived with `services/1`; an older daemon omits every field below.
  kind?: UnitKind | null;
  since_unix?: number | null;
  main_pid?: number | null;
  memory_bytes?: number | null;
  cpu_secs?: number | null;
  n_restarts?: number | null;
  result?: string;
  /** systemd's `Type` (`simple`, `oneshot`, ...); empty or missing when the host did not say. */
  service_type?: string;
  aliases?: string[];
  requires?: string[];
  required_by?: string[];
  wanted_by?: string[];
  need_daemon_reload?: boolean;
  can_reload?: boolean;
  template?: boolean;
  transient?: boolean;
  needs_restart?: boolean | null;
  protection?: ProtectionNote | null;
  policy_notes?: ProtectionNote[];
  actions?: ActionState[];
}

// ---- the service manager (docs/SERVICES_MANAGER.md) ---------------------------------------------------

export type UnitKind = 'service' | 'timer' | 'socket' | 'path';

/** The stable id of a sentence in the wording table. An id from a newer daemon may not be listed: render it with `reasonSentence`, which copes. */
export type ReasonCode =
  | 'self' | 'core' | 'core_bus' | 'core_polkit' | 'core_user' | 'core_user_runtime' | 'core_login' | 'core_emergency' | 'core_rescue'
  | 'network' | 'out_of_scope' | 'fan_controller' | 'vm_guests' | 'lifeline' | 'lifeline_tailscale'
  | 'warn_docker' | 'warn_containerd' | 'warn_libvirtd' | 'warn_smbd' | 'warn_nmbd' | 'warn_ollama' | 'warn_nvidia'
  | 'required_service' | 'reserved_port' | 'via_alias' | 'via_trigger' | 'via_dependents' | 'via_dependents_limit' | 'owner'
  | 'guarded_restart' | 'preflight_failed' | 'guard_failed' | 'no_such_unit' | 'masked' | 'template' | 'transient'
  | 'static' | 'cannot_reload' | 'job_running' | 'queue_held' | 'run_locked' | 'busy_rule' | 'foreign_dropin' | 'collateral'
  | 'old_daemon' | 'unknown';

export type ProtectionLevel = 'warn' | 'guarded' | 'blocked';

/** Why a unit is protected: a level, the sentence's id, and the unit (or port) it traces to. */
export interface ProtectionNote {
  level: ProtectionLevel;
  reason: ReasonCode;
  via?: string | null;
}

export type ActionKey = ServiceAction | 'override_set' | 'override_remove';

/** One action on one unit as the host computed it: allowed, or why not. */
export interface ActionState {
  action: ActionKey;
  allowed: boolean;
  class: ApprovalClass;
  /** `explicit`: the action needs a plain yes (a dialog in the app, `--yes` on the command line); never a typed phrase. */
  confirm: 'none' | 'explicit';
  reason?: ReasonCode | null;
  via?: string | null;
}

export type UnitStateFilter = 'all' | 'running' | 'active' | 'failed' | 'inactive';
export type UnitEnableFilter = 'enabled' | 'disabled' | 'masked' | 'static';

/** The filter `list_units` takes and the app applies instantly to rows it already holds (same function, same golden vectors). */
export interface UnitFilter {
  kinds?: UnitKind[];
  state?: UnitStateFilter;
  enablement?: UnitEnableFilter;
  query?: string;
  needs_restart?: boolean;
  restart_flags?: boolean;
  overridden?: boolean;
  protected?: boolean;
  limit?: number;
}

/** One row of the unit list. */
export interface UnitRow {
  name: string;
  kind: UnitKind;
  load: string;
  active: string;
  sub: string;
  enablement: string;
  description: string;
  since: number | null;
  main_pid: number | null;
  memory_bytes: number | null;
  cpu_secs: number | null;
  fragment: string;
  has_override: boolean;
  other_dropins: boolean;
  failed: boolean;
  result: string;
  needs_restart: boolean | null;
  template: boolean;
  transient: boolean;
  protection: ProtectionNote | null;
  allowed: ServiceAction[];
}

export interface JournalLine {
  at: number;
  prio: number;
  who: string;
  text: string;
}

export type ErrorCode = 'busy' | 'held' | 'refused' | 'stale' | 'invalid' | 'unauthorized' | 'unavailable' | 'internal';
export type JobState = 'running' | 'ok' | 'failed' | 'interrupted';

export interface JobRecord {
  id: string;
  summary: string;
  state: JobState;
  started: number;
  ended: number | null;
  exit: number | null;
  requested_by: string;
  note: string | null;
}

/** Whether the installer created the account the daemon runs as; `unknown` means there is no install record. */
export type AccountOrigin = 'created' | 'existing' | 'unknown';

/** The account and group the daemon runs as, and who may call it. */
export interface AccountInfo {
  user: string;
  uid: number;
  group: string;
  groups: string[];
  origin: AccountOrigin;
  allowed_users: string[];
  allowed_groups: string[];
  /** The account before the last switch. It is left on the host; Overseer never removes an account on its own. */
  previous?: { user: string; origin: AccountOrigin } | null;
  /** Something to know about the last change, for example that a switch was undone. */
  note?: string | null;
}

/** Which account the daemon should run as: one that exists, or a new dedicated one (a group of the same name is made too). */
export type AccountSpec = { mode: 'existing'; user: string } | { mode: 'create'; name: string };

export interface StatusInfo {
  daemon_version: string;
  protocol: number;
  host: string;
  held: boolean;
  running: JobRecord | null;
  /** Absent from an older daemon. */
  account?: AccountInfo | null;
  /** What this daemon can do beyond the base protocol, e.g. `schedule-preview/1`. Absent from an older daemon. */
  features?: string[];
}

export type ApplyScope = { kind: 'all' } | { kind: 'packages'; names: string[] };

/** A stage one update run may leave out (the daemon accepts exactly these; package refresh, upgrade and cache clean always run). */
export type SkipStage = 'autoremove' | 'rc-purge' | 'snap-refresh' | 'snap-prune' | 'firmware';

/** How one run differs from the default (a full upgrade, every stage the policy allows, the whole cache cleared). Defaults are omitted. */
export interface RunOptions {
  safe_upgrade?: boolean;
  autoclean?: boolean;
  skip?: SkipStage[];
}

export type UpgradeMode = 'full' | 'safe';
export type CacheClean = 'all' | 'obsolete';

/** An application held at the version it had when it was locked. `version` and `since` are filled in by the host. */
export interface PackageLock {
  package: string;
  version?: string;
  since?: string;
}

/** What the app manages on one device (saved in a block of the host's policy file): how every run behaves, and the locks. */
export interface UpdateSettings {
  upgrade_mode: UpgradeMode;
  cache_clean: CacheClean;
  skip: SkipStage[];
  locks: PackageLock[];
}

/** Whether one package is installed on a device: `installed` is its version, or null when it is not installed (or unknown to apt). */
export interface PackageState {
  package: string;
  installed: string | null;
}

export interface SettingsInfo {
  revision: string;
  path: string;
  exists: boolean;
  managed: UpdateSettings;
  /** What the file's own, hand-written rules set (shown, never edited here). */
  file: { hold: string[]; skip: string[]; upgrade_mode?: UpgradeMode; cache_clean?: CacheClean };
  locks_applied: string[];
  writable: boolean;
  note: string;
}

export type Operation =
  | { op: 'status' }
  | { op: 'shutdown'; host: string }
  | { op: 'get_policy' }
  | { op: 'set_policy'; expect_revision: number; policy: Policy }
  | { op: 'busy' }
  | { op: 'get_update_settings' }
  | { op: 'set_update_settings'; expect_revision: string; settings: UpdateSettings }
  | { op: 'get_package_states'; names: string[] }
  | { op: 'read_unit'; unit: string }
  | { op: 'set_override'; unit: string; settings: UnitSetting[] }
  | { op: 'remove_override'; unit: string }
  | { op: 'plan'; options?: RunOptions }
  | { op: 'verdict' }
  | { op: 'apply'; scope: ApplyScope; options?: RunOptions }
  | { op: 'restart_services'; units: string[] }
  | { op: 'reboot'; verdict_id: string }
  | { op: 'list_jobs'; limit?: number }
  | { op: 'job_log'; job_id: string; from: number }
  | { op: 'hold' }
  | { op: 'resume' }
  | { op: 'interrupt' }
  | { op: 'service_control'; unit: string; action: ServiceAction }
  | { op: 'list_units'; filter?: UnitFilter }
  | { op: 'read_journal'; unit: string; lines?: number; errors_only?: boolean }
  | { op: 'set_access'; users: string[]; groups: string[] }
  | { op: 'set_account'; account: AccountSpec }
  | { op: 'schedule_dry_run'; target: ScheduleTarget; count?: number; from?: number };

export type Reply =
  | { kind: 'status'; status: StatusInfo }
  | { kind: 'plan'; doc: PlanDoc; exit: number }
  | { kind: 'verdict'; verdict_id: string; doc: RestartDoc }
  | { kind: 'accepted'; job_id: string }
  | { kind: 'jobs'; jobs: JobRecord[] }
  | { kind: 'job_log'; chunk: { lines: string[]; next: number; done: boolean } }
  | { kind: 'unit'; unit: UnitInfo }
  | { kind: 'units'; units: UnitRow[]; total: number; truncated: boolean; notes?: string[]; taken_at: number }
  | { kind: 'journal'; unit: string; lines: JournalLine[]; truncated: boolean }
  | { kind: 'policy'; revision: number; policy: Policy; hooks: string[]; problems: string[] }
  | { kind: 'update_settings'; info: SettingsInfo }
  | { kind: 'package_states'; states: PackageState[] }
  | { kind: 'busy'; items: BusyItemDto[]; blocking: boolean; on_busy: 'warn' | 'block' }
  | { kind: 'account'; account: AccountInfo }
  | { kind: 'switching'; user: string; restart_in_secs: number }
  | { kind: 'schedule_preview'; preview: SchedulePreview }
  | { kind: 'done' };

export type CallFailure =
  | { kind: 'not_installed'; message: string }
  | { kind: 'not_in_group'; message: string }
  | { kind: 'daemon_stopped'; message: string }
  | { kind: 'unreachable'; message: string }
  | { kind: 'remote'; code: ErrorCode; message: string }
  | { kind: 'protocol'; message: string };

/** The nine control actions, by their wire names. */
export type ServiceAction = 'start' | 'stop' | 'restart' | 'reload' | 'reset_failed' | 'enable' | 'enable_now' | 'disable' | 'disable_now';

/** Compile-time exhaustive: adding a wire action without listing it here fails the type check. */
export const ACTIONS: Record<ServiceAction, true> = { start: true, stop: true, restart: true, reload: true, reset_failed: true, enable: true, enable_now: true, disable: true, disable_now: true };

/** The operations that read or change a unit or the owner's protection rules. The parity test compares this list with the generated table. */
export const SERVICE_OPS = ['service_control', 'list_units', 'read_journal', 'read_unit', 'set_override', 'remove_override', 'get_policy', 'set_policy'] as const satisfies readonly Operation['op'][];

/** Why a unit cannot be controlled from here (blocked or guarded), or what to warn about first (warn). The daemonless probe list reads this shape. */
export interface Protection {
  level: ProtectionLevel;
  text: string;
}

export interface TabDef {
  id: string;
  label: string;
  /** A short count or word shown on the tab. */
  badge?: string;
  tone?: 'down' | 'warn' | 'info' | 'muted';
}

// ---- the device manager ------------------------------------------------------------------------------

export interface StoredAddress {
  addr: string;
  label: string;
  enabled: boolean;
}

export interface NewServer {
  id: string;
  user: string;
  ssh_key: string;
  role: string;
  port: number;
  addresses: StoredAddress[];
  monitor: boolean;
  refresh_minutes: number;
}

/** What the connection editor saves: every field, as the person left it. */
export interface ConnectionInput {
  user: string;
  ssh_key: string;
  port: number;
  addresses: StoredAddress[];
  monitor: boolean;
  refresh_minutes: number;
}

export type KeyState = 'trusted' | 'new' | 'changed' | 'unknown';

export interface AddressReport {
  addr: string;
  label: string;
  enabled: boolean;
  reachable: boolean;
  ms: number | null;
  host_key: KeyState;
  fingerprints: string[];
  login_ok: boolean;
  login: string;
}

export interface ConnectionReport {
  addresses: AddressReport[];
  in_use: string | null;
  user: string;
  port: number;
  key_path: string;
  checked_at: number;
}

export interface SshKey {
  path: string;
  name: string;
  comment: string;
}

export interface HostKeyInfo {
  algorithm: string;
  fingerprint: string;
}

export interface HostKeyScan {
  keys: HostKeyInfo[];
  known: boolean;
  matches_known: boolean;
}

export interface FoundAddress {
  addr: string;
  label: string;
}

export interface Candidate {
  name: string;
  addresses: FoundAddress[];
  os_hint: string;
  banner: string;
  sources: string[];
}

export interface Discovery {
  candidates: Candidate[];
  subnets: string[];
  scanned: number;
  tailscale: string;
  already_added: string[];
  tailscale_without_ssh: number;
}

export interface BundleInfo {
  version: string;
  path: string;
  /** `valid`, `unsigned`, `signed, but no trusted key is pinned`, or `refused: why`. */
  signature: string;
}

/** Which account the daemon runs as. Always the person's choice: nothing is preselected and nothing is forced. `keep` is for
 * updating an install that already records its account. */
export type AccountChoice = { mode: 'existing'; user: string } | { mode: 'create'; name: string } | { mode: 'keep' };

export interface InstallOptions {
  account: AccountChoice;
  install_policy: boolean;
  /** Besides the account the app signs in with (always allowed). */
  allow_users?: string[];
  allow_groups?: string[];
}

export interface InstallProgress {
  host: string;
  line: string;
}

// ---- saved accounts (passwords live only in the system keyring and never reach the window) ----

export interface Account {
  id: string;
  label: string;
  username: string;
  note: string;
  has_password: boolean;
}

export interface Assignment {
  /** The account whose user name the app signs in as. */
  ssh?: string | null;
  /** The account whose password is given to sudo. */
  sudo?: string | null;
}

export interface AccountBook {
  accounts: Account[];
  assign: Record<string, Assignment>;
  vault_ok: boolean;
  vault_message: string;
}

export interface AccountInput {
  id?: string | null;
  label: string;
  username: string;
  note: string;
  /** A new password, sent once to the backend and never kept. Omit to keep the saved one. */
  password?: string | null;
  clear_password: boolean;
}

export interface BulkPrefs {
  excluded: string[];
  limits: Record<string, { max_parallel: number; stop_after: number; canary: number }>;
}

// ---- AI agents: requests filed through the MCP server, and who may run what ------------------------------

export type ApprovalMode = 'ask' | 'auto';
/** The approval classes. `critical` and `access` have no auto mode. */
export type ApprovalClass = 'apply' | 'restart' | 'service' | 'critical' | 'access';
/** The classes whose mode a person can set per host. */
export type ModeClass = 'apply' | 'restart' | 'service';
export type RequestState = 'pending' | 'approved' | 'executed' | 'denied' | 'expired' | 'failed';

export interface AgentRequest {
  id: string;
  host: string;
  class: ApprovalClass;
  op: unknown;
  /** The typed operation in one validated line. */
  summary: string;
  /** What the agent said it is for. Untrusted text. */
  reason: string;
  requested_at: number;
  expires_at: number;
  state: RequestState;
  decided_at: number | null;
  decided_by: string | null;
  job_id: string | null;
  result: string;
}

export interface ApprovalBook {
  modes: Record<string, { apply: ApprovalMode; restart: ApprovalMode; service?: ApprovalMode }>;
  requests: AgentRequest[];
}

export interface McpInfo {
  hosts_file: string;
  hosts: number;
  command: string;
}

// ---- schedules (SCH-1: preview only; mirrors crates/overseer-proto/src/schedule) ----

export type Weekday = 'mon' | 'tue' | 'wed' | 'thu' | 'fri' | 'sat' | 'sun';

/** `"HH:MM"`. */
export type ClockTime = string;

export type ScheduleRule =
  | { kind: 'daily'; at: ClockTime[] }
  | { kind: 'weekly'; on: Weekday[]; at: ClockTime[] }
  | { kind: 'monthly'; days?: (number | 'last')[]; nth?: number | 'last'; weekday?: Weekday; at: ClockTime[] }
  | { kind: 'once'; on: string; at: ClockTime[] }
  | { kind: 'interval'; every_minutes: number; anchor: string };

export interface ScheduleWindow {
  from: ClockTime;
  to: ClockTime;
}

export interface ScheduleBlackout {
  from: string;
  to: string;
  why?: string;
}

export type OnRefused = 'stop' | 'continue';

export type ScheduleStep =
  | { kind: 'plan'; on_refused?: OnRefused }
  | { kind: 'apply'; options?: RunOptions; on_refused?: OnRefused }
  | { kind: 'restart_services'; on_refused?: OnRefused }
  | { kind: 'reboot'; on_refused?: OnRefused }
  | { kind: 'task'; id: string; on_refused?: OnRefused };

export interface ScheduleLimits {
  max_start_delay_minutes?: number;
  max_runtime_minutes?: number;
  max_reboots_per_7d?: number | null;
  min_gap_minutes?: number;
  pause_after_failures?: number;
}

export interface Schedule {
  id: string;
  title: string;
  note?: string;
  enabled?: boolean;
  when: { tz: string; rule: ScheduleRule; jitter_secs?: number; window?: ScheduleWindow | null; blackouts?: ScheduleBlackout[] };
  steps: ScheduleStep[];
  limits?: ScheduleLimits;
  missed?: { mode?: 'skip' | 'run_once_in_window' | 'run_once'; grace_minutes?: number };
  /** Omitted: the default retry; `null`: none. */
  retry?: { every_minutes: number; for_minutes: number } | null;
}

export type ScheduleTarget = { kind: 'candidate'; schedule: Schedule };

export type FindingSeverity = 'error' | 'warning' | 'info';

export interface ScheduleFinding {
  severity: FindingSeverity;
  code: string;
  /** A JSON pointer into the document, `/when/rule/at/0`. */
  path: string;
  message: string;
}

export type RunNote =
  | { kind: 'gap'; asked: string }
  | { kind: 'fold' }
  | { kind: 'merged'; with: string[] }
  | { kind: 'jitter_clipped'; cap_secs: number; by: 'window' | 'next_run' }
  | { kind: 'empty_window_day' };

export interface PreviewRun {
  kind: 'run';
  slot: string;
  weekday: Weekday;
  local_due: string;
  local_latest: string;
  due: number;
  latest: number;
  utc_offset_secs: number;
  zone_abbrev: string | null;
  notes: RunNote[];
}

export interface PreviewSkip {
  kind: 'skipped';
  reason: 'blackout' | 'window';
  first_slot: string;
  last_slot: string;
  count: number;
  notes?: RunNote[];
}

export type PreviewItem = PreviewRun | PreviewSkip;

export interface SchedulePreview {
  valid: boolean;
  computed_by: 'host' | 'local';
  now: number;
  from: number;
  zone: { name: string; host_zone: string | null; source: 'system' | 'bundled' | 'none'; tzdata_version: string | null } | null;
  sentence: string | null;
  findings: ScheduleFinding[];
  items: PreviewItem[];
  runs: number;
  more: boolean;
  never_fires: { reason: 'rule_ended' | 'blackouts' | 'window' | 'search_limit'; message: string } | null;
  search: { examined: number; days: number; stop: string };
  content_hash: string | null;
}

// ---- network tests (see docs/NET_TESTS.md) ---------------------------------------------------------------------

export type PortState = 'open' | 'refused' | 'dropped' | 'unreachable';

export interface NetLatency {
  sent: number;
  received: number;
  min_ms: number | null;
  avg_ms: number | null;
  max_ms: number | null;
}

export interface NetPortResult {
  port: number;
  state: PortState;
  ms: number | null;
  hint: string | null;
}

export interface NetPath {
  kind: 'direct' | 'relay' | 'idle' | 'offline';
  detail: string;
}

export interface NetThroughput {
  down_mbps: number | null;
  up_mbps: number | null;
  down_bytes: number;
  up_bytes: number;
  down_cut: boolean;
  up_cut: boolean;
  error: string | null;
}

export interface NetAddressResult {
  addr: string;
  label: string;
  latency: NetLatency;
  ports: NetPortResult[];
  path: NetPath | null;
  throughput: NetThroughput | null;
}

export interface NetAppReport {
  host: string;
  ssh_port: number;
  ran_at: number;
  addresses: NetAddressResult[];
}

export interface NetMatrixCell {
  target: string;
  addr: string;
  port: number;
  state: PortState;
  ms: number | null;
  hint: string | null;
}

export interface NetMatrixRow {
  source: string;
  via: string | null;
  error: string | null;
  cells: NetMatrixCell[];
}

export interface NetMatrixReport {
  rows: NetMatrixRow[];
  ran_at: number;
}

export interface IperfRequest {
  from: string;
  to: string;
  addr: string;
  port: number;
  seconds: number;
}

export interface IperfReport extends IperfRequest {
  state: 'done' | 'unavailable' | 'failed';
  sent_mbps: number | null;
  received_mbps: number | null;
  retransmits: number | null;
  message: string;
  hint: string | null;
  ran_at: number;
}

export interface NetRecord {
  kind: 'app' | 'matrix' | 'iperf';
  key: string;
  at: number;
  data: unknown;
}

// ---- updates for this app -----------------------------------------------------------------------------

export type InstallKind = 'app_image' | 'mac_app' | 'windows_install' | 'linux_package' | 'mac_transient' | 'development' | 'other';

export type UpdatePhase =
  | { kind: 'idle' }
  | { kind: 'checking' }
  | { kind: 'up_to_date' }
  | { kind: 'available' }
  | { kind: 'downloading'; received: number; total: number | null; percent: number | null }
  | { kind: 'ready' }
  | { kind: 'installing' }
  | { kind: 'failed'; message: string };

export interface AppUpdateState {
  /** False in a build made without an update key. */
  configured: boolean;
  current_version: string;
  install: { kind: InstallKind; self_update: boolean; detail: string };
  phase: UpdatePhase;
  release: { version: string; notes: string; published: number | null; url: string } | null;
  last_checked: number | null;
  skipped: boolean;
  auto_check: boolean;
  /** The version this copy was updated from, for one session. */
  just_updated: string | null;
  releases_url: string;
}

import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { openUrl } from '@tauri-apps/plugin-opener';
import type { AppUpdateState, AgentRequest, IperfReport, IperfRequest, NetAppReport, NetMatrixReport, NetRecord, ApprovalBook, ApprovalMode, ModeClass, McpInfo, BulkPrefs, AccountBook, AccountInput, BusyRules, WebResult, BundleInfo, CallFailure, ConnectionInput, Discovery, ConnectionReport, Fleet, HostKeyScan, HostStatus, InstallOptions, InstallProgress, NewServer, Operation, Protection, Reply, Schedule, SchedulePreview, SshKey } from './types.ts';

export function insideApp(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

export function listHosts(): Promise<Fleet> {
  return invoke<Fleet>('list_hosts');
}

/** Read-only probe of one inventory host. The backend only accepts ids from the inventory. */
export function probeHost(id: string): Promise<HostStatus> {
  return invoke<HostStatus>('probe_host', { id });
}

/** Send one typed operation to a host's daemon. Rejects with a CallFailure. */
export function daemonCall(id: string, op: Operation): Promise<Reply> {
  return invoke<Reply>('daemon_call', { id, op });
}

/** Ask which units are protected (cannot be controlled) or need a warning. Same table the daemon enforces. */
export function protectionFor(units: string[]): Promise<Record<string, Protection>> {
  return invoke<Record<string, Protection>>('service_protection', { units });
}

export function isCallFailure(e: unknown): e is CallFailure {
  return typeof e === 'object' && e !== null && 'kind' in e && 'message' in e;
}

/** Open a web link in the default browser. Only http(s) URLs the app itself built are passed here. */
export function openLink(url: string): Promise<void> {
  if (!/^https?:\/\//.test(url)) return Promise.reject(new Error('only web links can be opened'));
  return openUrl(url);
}

/** Read what a unit is over plain SSH (read-only `systemctl cat`). Works on a host without the daemon. */
export function unitCat(id: string, unit: string): Promise<string> {
  return invoke<string>('unit_cat', { id, unit });
}

/** Every host's saved busy rules. */
export function rulesAll(): Promise<Record<string, BusyRules>> {
  return invoke<Record<string, BusyRules>>('rules_all');
}

export function rulesSave(id: string, rules: BusyRules): Promise<void> {
  return invoke<void>('rules_save', { id, rules });
}

export function rulesReset(id: string): Promise<void> {
  return invoke<void>('rules_reset', { id });
}

// ---- device manager ----------------------------------------------------------------------------------

export const listSshKeys = () => invoke<SshKey[]>('list_ssh_keys');
export const registryAdd = (host: NewServer) => invoke<void>('registry_add', { host });
export const registryRemove = (id: string) => invoke<boolean>('registry_remove', { id });
export const scanHostKeys = (addr: string, port: number) => invoke<HostKeyScan>('scan_host_keys', { addr, port });
export const pinHostKey = (addr: string, port: number, fingerprint: string) => invoke<void>('pin_host_key', { addr, port, fingerprint });
export const connectionSave = (id: string, input: ConnectionInput) => invoke<void>('connection_save', { id, input });
export const connectionReset = (id: string) => invoke<void>('connection_reset', { id });
export const connectionTest = (id: string) => invoke<ConnectionReport>('connection_test', { id });
export const probeScript = () => invoke<string>('probe_script');
export const discoverServers = (knownExtra: string[]) => invoke<Discovery>('discover_servers', { knownExtra });
export const connectionFindKey = (id: string) => invoke<SshKey | null>('connection_find_key', { id });
export const webProbe = (id: string, targets: { addr: string; port: number }[]) => invoke<WebResult[]>('web_probe', { id, targets });
export const nettestApp = (id: string, ports: number[], speed: boolean) => invoke<NetAppReport>('nettest_app', { id, ports, speed });
export const nettestMatrix = (hosts: { id: string; ports: number[] }[]) => invoke<NetMatrixReport>('nettest_matrix', { request: { hosts } });
export const nettestIperf = (request: IperfRequest) => invoke<IperfReport>('nettest_iperf', { request });
export const nettestHistory = () => invoke<NetRecord[]>('nettest_history');
export const localUser = () => invoke<string>('local_user');
export const bundleInfo = () => invoke<BundleInfo>('bundle_info');

/** The password is passed once, straight to the backend, and never kept by the app. */
export const installDaemon = (id: string, opts: InstallOptions, sudoPassword: string) => invoke<void>('install_daemon', { id, opts, sudoPassword });
export const uninstallDaemon = (id: string, purge: boolean, removeAccount: boolean, sudoPassword: string) => invoke<void>('uninstall_daemon', { id, purge, removeAccount, sudoPassword });

export const accountsBook = () => invoke<AccountBook>('accounts_book');
export const accountSave = (input: AccountInput) => invoke<string>('account_save', { input });
export const accountDelete = (id: string) => invoke<void>('account_delete', { id });
export const accountAssign = (host: string, ssh: string | null, sudo: string | null) => invoke<void>('account_assign', { host, ssh, sudo });
/** Check the saved sudo password on a server without changing anything there. */
export const sudoCheck = (id: string) => invoke<void>('sudo_check', { id });
/** Install or update the daemon using the saved sudo password; it never leaves the backend. */
export const installDaemonSaved = (id: string, opts: InstallOptions) => invoke<void>('install_daemon_saved', { id, opts });
/** Remove the daemon using the saved sudo password; it never leaves the backend. */
export const uninstallDaemonSaved = (id: string, purge: boolean, removeAccount: boolean) => invoke<void>('uninstall_daemon_saved', { id, purge, removeAccount });

export function onInstallProgress(handler: (p: InstallProgress) => void): Promise<() => void> {
  return listen<InstallProgress>('install-progress', (e) => handler(e.payload));
}

// ---- bulk runs: history, who is left out, limits, backup ------------------------------------------------

export const historyLoad = () => invoke<unknown[]>('history_load');
export const historySave = (run: unknown) => invoke<void>('history_save', { run });
export const historyClear = () => invoke<void>('history_clear');
export const bulkPrefs = () => invoke<BulkPrefs>('bulk_prefs');
export const bulkSetExcluded = (id: string, excluded: boolean) => invoke<BulkPrefs>('bulk_set_excluded', { id, excluded });
export const bulkSetLimits = (kind: string, limits: { max_parallel: number; stop_after: number; canary: number }) => invoke<BulkPrefs>('bulk_set_limits', { kind, limits });
export const settingsBackup = () => invoke<string>('settings_backup');

// ---- agents ----------------------------------------------------------------------------------------------

export const approvalsGet = () => invoke<ApprovalBook>('approvals_get');
export const approvalDecide = (id: string, approve: boolean) => invoke<AgentRequest>('approval_decide', { id, approve });
export const approvalSetMode = (host: string, cls: ModeClass, mode: ApprovalMode) => invoke<ApprovalBook>('approval_set_mode', { host, class: cls, mode });
export const mcpWriteHosts = () => invoke<McpInfo>('mcp_write_hosts');

/** Preview a draft schedule with this computer's time zone data (for a daemon that cannot preview). Reads nothing from any host. */
export const schedulePreviewLocal = (schedule: Schedule, count: number, from?: number) => invoke<SchedulePreview>('schedule_preview_local', { schedule, count, from: from ?? null });

// ---- updates for this app (the daemon on servers is updated through the install flow above) ---------------

export const appUpdateState = () => invoke<AppUpdateState>('app_update_state');
export const appUpdateCheck = () => invoke<AppUpdateState>('app_update_check');
export const appUpdateDownload = () => invoke<AppUpdateState>('app_update_download');
/** Installs the downloaded, signature-checked update and restarts into it; does not return when it works. */
export const appUpdateInstall = () => invoke<void>('app_update_install');
export const appUpdateSkip = (version: string) => invoke<AppUpdateState>('app_update_skip', { version });
export const appUpdateAuto = (on: boolean) => invoke<AppUpdateState>('app_update_auto', { on });
export const appUpdateDismiss = () => invoke<AppUpdateState>('app_update_dismiss');
export function onAppUpdate(handler: (s: AppUpdateState) => void): Promise<() => void> {
  return listen<AppUpdateState>('app-update', (e) => handler(e.payload));
}

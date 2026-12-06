import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bulkEligibility, cardBadges, fleetIssues, fleetTotals, thermalBadge, thermalNeedsAttention, thermalRows } from './derive.ts';
import type { BulkFacts } from './derive.ts';
import type { HostStatus, ThermalReading, ThermalState } from './types.ts';

// What the Rust side (`overseer_proto::thermal`) produces; the words below are copied from its output.
function reading(state: ThermalState, over: Partial<ThermalReading> = {}): ThermalReading {
  const base: ThermalReading = {
    state,
    mode: 'controlled',
    tier: 'floor45',
    racadm_supported: true,
    age_secs: 10,
    hottest: { gpu_c: 32, cpu_c: 60, disk_c: 48, inlet_c: 27 },
    fans: { count: 2, min_rpm: 2400, max_rpm: 2640, pwm_percent: 45 },
    headline: 'Cooling normal: GPU 32 C, CPU 60 C, disk 48 C, inlet 27 C, fans 2400 to 2640 rpm',
    detail: [],
    caution: null,
    reboot_blocker: null,
  };
  return { ...base, ...over };
}

const alarm = reading('alarm', {
  mode: 'critical',
  headline: 'Thermal alarm: CPU 91 C, inlet 41 C',
  caution: 'Thermal alarm: the fan controller is in critical mode (CPU 91 C, inlet 41 C). Do not start a long upgrade.',
  reboot_blocker: 'Thermal alarm: the fan controller is in critical mode (CPU 91 C, inlet 41 C); wait for the temperatures to fall before rebooting',
});
const stale = reading('stale', { age_secs: 2040, headline: 'Fan controller data is stale (last reading 34 min ago)', caution: "The fan controller's last reading is 34 min old, so this host's temperatures are not being watched right now. A long upgrade or a reboot is safest once it reports again." });
const down = reading('down', { mode: null, tier: null, age_secs: null, hottest: { gpu_c: null, cpu_c: null, disk_c: null, inlet_c: null }, fans: { count: 0, min_rpm: null, max_rpm: null, pwm_percent: null }, headline: 'The fan controller is not answering', caution: "The fan controller is installed but not answering, so this host's temperatures are not being watched. A long upgrade or a reboot is safest once it is back." });
const elevated = reading('elevated', { mode: 'safe', headline: 'Protective cooling: CPU 80 C', caution: 'The fan controller has put the fans in its protective mode (CPU 80 C). A long upgrade adds heat; consider waiting.' });
const none = reading('not_installed', { mode: null, headline: 'No fan controller on this host', hottest: { gpu_c: null, cpu_c: null, disk_c: null, inlet_c: null }, fans: { count: 0, min_rpm: null, max_rpm: null, pwm_percent: null } });

function status(thermal: ThermalReading | null | undefined, over: Partial<HostStatus> = {}): HostStatus {
  return {
    id: 'h', ok: true, error: null, error_kind: null, via: '1.2.3.4', tests: [], updates: [], services: [], timers: [], ports: [], containers: [], vms: [], own_addresses: [], disks: [], procs: [], busy_cpu: [], sessions: [], thermal, checked_at: 0,
    facts: { hostname: 'h', os: 'Ubuntu', kernel: 'k', newest_kernel: 'k', uptime_since: '', load: '', reboot_required: false, reboot_pkgs: [], upgradable: 0, root_used: '1%', mem_total_mb: 1024, mem_avail_mb: 512, cores: 4 },
    ...over,
  };
}

test('only an alarm, protective cooling or an untrustworthy controller earns a badge; calm and absent ones add nothing', () => {
  assert.deepEqual(thermalBadge(status(alarm)), { text: 'thermal alarm', tone: 'down' });
  assert.deepEqual(thermalBadge(status(elevated)), { text: 'running warm', tone: 'warn' });
  assert.deepEqual(thermalBadge(status(down)), { text: 'fan controller down', tone: 'warn' });
  assert.deepEqual(thermalBadge(status(stale)), { text: 'fan data stale', tone: 'warn' });
  for (const t of [reading('ok'), reading('starting'), none, null, undefined]) assert.equal(thermalBadge(status(t)), null, String(t?.state));
  assert.equal(thermalBadge(status(alarm, { ok: false })), null, 'a host that cannot be reached shows its connection problem instead');
  assert.equal(thermalBadge(undefined), null);
});

test('the alarm badge leads the card, ahead of updates', () => {
  const s = status(alarm, { updates: [{ package: 'p', old: '1', new: '2', repo: 'x-security' }] });
  assert.equal(cardBadges(s)[0]?.text, 'thermal alarm');
  assert.ok(cardBadges(s).length <= 3);
  assert.equal(cardBadges(status(reading('ok'))).some((b) => /thermal|fan/.test(b.text)), false);
});

test('the fleet counts cooling alerts apart from controllers that are not reporting, and ignores hosts without one', () => {
  const rows = [alarm, elevated, down, stale, reading('ok'), none, null].map((t) => ({ status: status(t), freshness: 'current' as const, local: false, busy: 0 }));
  const totals = fleetTotals(rows);
  assert.equal(totals.thermalAlerts, 2);
  assert.equal(totals.thermalUnwatched, 2);
  assert.equal(thermalNeedsAttention(status(none)), null);
  assert.equal(fleetTotals([{ status: status(alarm, { ok: false }), freshness: 'current', local: false, busy: 0 }]).thermalAlerts, 0);
});

const facts = (over: Partial<BulkFacts> = {}): BulkFacts => ({ local: false, availability: 'ready', freshness: 'current', signInUser: 'alice', sudoAccount: { label: 'Mine', username: 'alice', has_password: true }, updates: 3, restart: 'reboot', blockers: 0, busyBlocking: false, daemonHost: 'srv', vmsRunning: 0, shutsVms: false, ...over });

test('a thermal alarm refuses a reboot outright and only warns before an upgrade', () => {
  const refused = bulkEligibility('reboot', facts({ thermalBlock: alarm.reboot_blocker, thermalCaution: alarm.caution }));
  assert.equal(refused.ok, false);
  assert.match(refused.reason, /^Thermal alarm:/);
  const upgrade = bulkEligibility('updates', facts({ thermalBlock: alarm.reboot_blocker, thermalCaution: alarm.caution }));
  assert.equal(upgrade.ok, true, 'an upgrade is the person\'s call');
  assert.match(upgrade.warning ?? '', /Do not start a long upgrade/);
});

test('a controller that is down or stale warns before an upgrade or a reboot but refuses neither', () => {
  for (const kind of ['updates', 'reboot'] as const) {
    const e = bulkEligibility(kind, facts({ thermalCaution: down.caution }));
    assert.equal(e.ok, true, kind);
    assert.match(e.warning ?? '', /not being watched/);
  }
  const calm = bulkEligibility('reboot', facts());
  assert.equal(calm.ok, true);
  assert.equal(calm.warning, undefined, 'nothing to warn about adds no warning');
});

test('the shutdown path is not changed by the fan controller', () => {
  const e = bulkEligibility('shutdown', facts({ thermalBlock: alarm.reboot_blocker, thermalCaution: alarm.caution }));
  assert.equal(e.ok, true);
  assert.equal(e.warning, undefined);
});

test('the needs-you list says what the controller says, and withdraws the restart button during an alarm', () => {
  const input = (t: ThermalReading | null, restart: 'none' | 'reboot') => ({ host: 'h', name: 'srv', local: false, excluded: false, status: status(t), restart, freshness: 'current' as const, busyItems: 0 });
  const hot = fleetIssues([input(alarm, 'reboot')]);
  assert.equal(hot[0]?.tone, 'down');
  assert.match(hot[0]?.text ?? '', /^Thermal alarm: CPU 91 C, inlet 41 C\. A reboot is refused/);
  assert.equal(hot.find((i) => i.text.includes('restart is recommended'))?.act, undefined, 'no one-click restart while it is refused');
  assert.equal(fleetIssues([input(reading('ok'), 'none')]).length, 0);
  assert.equal(fleetIssues([input(none, 'none')]).length, 0);
  assert.match(fleetIssues([input(down, 'none')])[0]?.text ?? '', /not answering/);
  assert.match(fleetIssues([input(stale, 'none')])[0]?.text ?? '', /34 min old/);
});

test('the cooling panel lists what was reported and nothing it was not', () => {
  const rows = thermalRows(reading('ok'));
  assert.deepEqual(rows.map((r) => r.label), ['GPU (hottest)', 'CPU (hottest)', 'Disk (hottest)', 'Air intake', 'Fans (2)', 'Controller']);
  assert.equal(rows.find((r) => r.label === 'Fans (2)')?.value, '2400 to 2640 rpm · target 45%');
  assert.equal(rows.find((r) => r.label === 'Controller')?.value, 'controlled · floor45');
  assert.deepEqual(thermalRows(reading('ok', { hottest: { gpu_c: null, cpu_c: 50, disk_c: null, inlet_c: null }, fans: { count: 1, min_rpm: 3000, max_rpm: 3000, pwm_percent: null }, tier: null })).map((r) => `${r.label}=${r.value}`), ['CPU (hottest)=50 °C', 'Fans (1)=3000 rpm', 'Controller=controlled']);
  for (const t of [down, stale, none, null, undefined]) assert.deepEqual(thermalRows(t), [], 'old or missing data is not drawn as if it were live');
});

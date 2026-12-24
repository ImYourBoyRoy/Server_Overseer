import assert from 'node:assert/strict';
import { test } from 'node:test';
import { defaultUpdateSettings, handRuleLines, normalizeSettings, sameSettings, settingsChanges, lockProblem, deviceFloors, cleanRunOptions, isDefaultRunOptions, runOptionPhrases, SKIPPABLE_STAGES, setupSteps, issueGroups, policyChanges, guestHookState, fleetIssues, bytesText, fullestDisk, describeSessions, daemonFreshness, compareVersions, bulkEligibility, fleetTotals,  shutsVmsDown, newAction, rebootSteps, slugify, taskSummary, uniqueTaskId, TASK_KINDS, DEFAULT_RULES, busyReport, busySentence, matchesWatch, ago, attention, splitPackageLine, unitOrigin, unitFacts, unitLines, cardBadges, containerState, duration, lineTone, parseContainerPorts, vmState, listensOn, wellKnownPort, countUpdates, filterUpdates, shortError, gaugeTone, nameList, percent, upFor, describe, groupPorts, guessScheme, kernelBehind, levelOf, linksFor, matchesFilter, memory, portScope, restartNeeded, serviceState, summarize, autoUpdateState, updateCount } from './derive.ts';
import type { HostStatus } from './types.ts';
import type { BulkFacts } from './derive.ts';

function status(over: Partial<HostStatus> = {}): HostStatus {
  return {
    id: 'h', ok: true, error: null, error_kind: null, via: '1.2.3.4', tests: [], updates: [], services: [], timers: [], ports: [], containers: [], vms: [], own_addresses: [], disks: [], procs: [], busy_cpu: [], sessions: [], checked_at: 0,
    facts: {
      hostname: 'h', os: 'Ubuntu', kernel: '7.0.0-44-generic', newest_kernel: '7.0.0-44-generic', uptime_since: '', load: '',
      reboot_required: false, reboot_pkgs: [], upgradable: 0, root_used: '1%', mem_total_mb: 1024, mem_avail_mb: 512, cores: 12,
    },
    ...over,
  };
}

test('a host with nothing pending is up to date', () => {
  assert.equal(levelOf(status()), 'ok');
});

test('no status yet means loading, a failed probe means down', () => {
  assert.equal(levelOf(undefined), 'loading');
  assert.equal(levelOf(status({ ok: false, facts: null })), 'down');
});

test('an older running kernel or a reboot flag needs a restart, and restart wins over updates', () => {
  const behind = status();
  behind.facts!.kernel = '7.0.0-43-generic';
  behind.facts!.upgradable = 7;
  assert.equal(kernelBehind(behind), true);
  assert.equal(levelOf(behind), 'restart');
  const flagged = status();
  flagged.facts!.reboot_required = true;
  assert.equal(restartNeeded(flagged), true);
});

test('updates are counted from the last check\'s apt facts', () => {
  const basic = status();
  basic.facts!.upgradable = 25;
  assert.equal(updateCount(basic), 25);
  assert.equal(levelOf(basic), 'updates');
});

test('summarize counts each state and treats missing hosts as pending', () => {
  const down = status({ ok: false, facts: null });
  const restart = status();
  restart.facts!.reboot_required = true;
  const s = summarize([status(), down, restart], 4);
  assert.deepEqual(s, { total: 4, pending: 1, down: 1, restart: 1, updates: 0, ok: 1 });
});

test('relative times and memory read naturally', () => {
  assert.equal(ago(1000, 1000 * 1000 + 10_000), 'just now');
  assert.equal(ago(1000, 1000 * 1000 + 5 * 60_000), '5 min ago');
  assert.equal(ago(1000, 1000 * 1000 + 3 * 3600_000), '3 h ago');
  assert.equal(memory(2048, 1024), '1.0 GB free of 2.0 GB');
  assert.equal(memory(null, 1), '');
});

test('describe handles strings and loosely shaped objects', () => {
  assert.equal(describe('pkg'), 'pkg');
  assert.equal(describe({ name: 'core22', revision: 2987 }), 'core22 (revision 2987)');
  assert.equal(describe({ x: 1 }), '{"x":1}');
});

test('loopback listeners are local, everything else is reachable from the network', () => {
  assert.equal(portScope('127.0.0.1'), 'local');
  assert.equal(portScope('127.0.0.54'), 'local');
  assert.equal(portScope('::1'), 'local');
  assert.equal(portScope('0.0.0.0'), 'network');
  assert.equal(portScope('100.64.0.20'), 'network');
});

test('a wildcard listener gets one link per server address, a specific one only its own, loopback none', () => {
  const addrs = ['192.168.1.20', '100.64.0.20', 'fe80::1'];
  assert.deepEqual(linksFor(8080, '0.0.0.0', addrs).map((l) => l.text), ['http://192.168.1.20:8080', 'http://100.64.0.20:8080', 'http://[fe80::1]:8080']);
  assert.deepEqual(linksFor(6333, '100.64.0.20', addrs).map((l) => l.address), ['100.64.0.20']);
  assert.deepEqual(linksFor(8080, '127.0.0.1', addrs), []);
  const ssh = linksFor(22, '0.0.0.0', ['10.0.0.5'])[0];
  assert.equal(ssh.text, '10.0.0.5:22');
  assert.equal(ssh.url, null, 'a non-web port is not given a URL');
});

test('only well-known web ports get a guessed scheme', () => {
  assert.equal(guessScheme(443), 'https');
  assert.equal(guessScheme(8080), 'http');
  assert.equal(guessScheme(22), null);
  assert.equal(guessScheme(54321), null);
});

test('the same port on several addresses and both families becomes one row', () => {
  const rows = groupPorts([
    { proto: 'tcp', address: '0.0.0.0', port: 22, process: 'sshd' },
    { proto: 'tcp', address: '::', port: 22, process: 'sshd' },
    { proto: 'tcp', address: '127.0.0.1', port: 631, process: null },
    { proto: 'udp', address: '0.0.0.0', port: 22, process: null },
  ]);
  assert.equal(rows.length, 3);
  assert.deepEqual(rows[0].addresses, ['0.0.0.0', '::']);
  assert.equal(rows.find((r) => r.port === 631)?.scope, 'local');
  assert.equal(rows.find((r) => r.port === 22 && r.proto === 'tcp')?.scope, 'network');
});

test('service states read as plain words', () => {
  assert.deepEqual(serviceState({ active: 'active', sub: 'running' }), { label: 'Running', tone: 'ok' });
  assert.deepEqual(serviceState({ active: 'failed', sub: 'failed' }), { label: 'Failed', tone: 'down' });
  assert.deepEqual(serviceState({ active: 'active', sub: 'exited' }), { label: 'Ran', tone: 'muted' });
  assert.deepEqual(serviceState({ active: 'inactive', sub: 'dead' }), { label: 'Stopped', tone: 'muted' });
  assert.equal(matchesFilter({ active: 'active', sub: 'exited' }, 'running'), false);
  assert.equal(matchesFilter({ active: 'active', sub: 'exited' }, 'active'), true);
});

test('ubuntu automatic updates are reported on only while something is active and enabled', () => {
  const on = autoUpdateState([{ unit: 'apt-daily.timer', active: 'active', enabled: 'enabled' }, { unit: 'sshd.service', active: 'active', enabled: 'enabled' }]);
  assert.equal(on.on, true);
  assert.equal(on.units.length, 1);
  assert.equal(autoUpdateState([{ unit: 'apt-daily.timer', active: 'inactive', enabled: 'disabled' }]).on, false);
  assert.equal(autoUpdateState([]).on, false);
});

const quiet = { reachable: true, restart: 'none' as const, restartServices: 0, updates: 0, failedServices: 0, daemon: 'ready' as const, held: false, runningJob: null, autoUpdatesOn: false, isLocal: false };

test('a healthy host has nothing needing attention, and an unknown one says nothing yet', () => {
  assert.deepEqual(attention(quiet), []);
  assert.deepEqual(attention({ ...quiet, reachable: undefined }), []);
});

test('an unreachable host reports only that, pointing at the connection', () => {
  const a = attention({ ...quiet, reachable: false, updates: 5, failedServices: 2 });
  assert.deepEqual(a.map((x) => [x.id, x.go]), [['unreachable', 'connection']]);
});

test('attention items are ordered by importance and point at the tab that fixes them', () => {
  const a = attention({ ...quiet, restart: 'reboot', failedServices: 2, updates: 25, daemon: 'not_installed', autoUpdatesOn: true });
  assert.deepEqual(a.map((x) => x.id), ['reboot', 'failed', 'updates', 'daemon', 'autoupdates']);
  assert.equal(a.find((x) => x.id === 'failed')?.tone, 'down');
  assert.equal(a.find((x) => x.id === 'failed')?.text, '2 services have failed.');
  assert.equal(a.find((x) => x.id === 'daemon')?.go, 'install');
  assert.equal(attention({ ...quiet, updates: 1 })[0].text, '1 update is waiting.');
});

test('the daemon prompt is not shown for this device, and queue state is shown only when it matters', () => {
  assert.equal(attention({ ...quiet, daemon: 'not_installed', isLocal: true }).length, 0);
  assert.deepEqual(attention({ ...quiet, held: true, runningJob: 'apply all' }).map((x) => x.id), ['held', 'running']);
  assert.equal(attention({ ...quiet, restart: 'restart-services', restartServices: 3 })[0].text, '3 services run old code and should be restarted.');
});

test('attention items name what is wrong and say what the button does', () => {
  const a = attention({ ...quiet, failedServices: 5, failedNames: ['a.service', 'b.service', 'c.service', 'd.service', 'e.service'], updates: 25, securityUpdates: 3 });
  assert.equal(a.find((x) => x.id === 'failed')?.detail, 'a.service, b.service, c.service and 2 more');
  assert.equal(a.find((x) => x.id === 'failed')?.cta, 'Review failures');
  assert.equal(a.find((x) => x.id === 'updates')?.detail, '3 of them are security updates.');
  assert.equal(attention({ ...quiet, updates: 2, securityUpdates: 1 })[0].detail, '1 of them is a security update.');
  assert.equal(attention({ ...quiet, updates: 2 })[0].detail, undefined);
  assert.equal(new Set(a.map((x) => x.cta)).size, a.length, 'no two items share a button label');
});

test('Ubuntu automatic updates are a quiet note, not a task', () => {
  const a = attention({ ...quiet, autoUpdatesOn: true });
  assert.equal(a.length, 1);
  assert.equal(a[0].quiet, true);
});

test('name lists stay short', () => {
  assert.equal(nameList([]), '');
  assert.equal(nameList(['a']), 'a');
  assert.equal(nameList(['a', 'b']), 'a and b');
  assert.equal(nameList(['a', 'b', 'c', 'd']), 'a, b, c and 1 more');
});

test('gauges read percentages and colour them by how full they are', () => {
  assert.equal(percent('31%'), 31);
  assert.equal(percent(' 100% '), 100);
  assert.equal(percent('n/a'), null);
  assert.equal(percent(undefined), null);
  assert.deepEqual([50, 75, 89, 90].map(gaugeTone), ['ok', 'warn', 'warn', 'down']);
});

test('uptime is shown in the largest sensible unit', () => {
  const now = Date.parse('2026-11-29T12:00:00');
  assert.equal(upFor('2026-11-20 01:22:48', now), '9 days');
  assert.equal(upFor('2026-11-29 05:00:00', now), '7 hours');
  assert.equal(upFor('2026-11-29 11:30:00', now), '30 minutes');
  assert.equal(upFor('', now), '');
  assert.equal(upFor('garbage', now), '');
});

test('a nearly full disk is a task with no button, because no tab fixes it', () => {
  assert.equal(attention({ ...quiet, diskPercent: 89 }).length, 0);
  const a = attention({ ...quiet, diskPercent: 93 });
  assert.deepEqual([a[0].id, a[0].tone, a[0].go], ['disk', 'warn', null]);
  assert.equal(attention({ ...quiet, diskPercent: 97 })[0].tone, 'down');
});

test('a card shows a short reason, not the raw ssh text', () => {
  assert.equal(shortError('unreachable', 'ssh: connect to host 1.2.3.4 port 22: No route to host'), 'Not answering');
  assert.equal(shortError('auth_failed', 'x'), 'SSH key refused');
  assert.equal(shortError('other', 'first line\nsecond'), 'first line');
  assert.equal(shortError(null, null), 'Could not be checked');
});

test('updates can be counted and narrowed by kind and by name', () => {
  const rows = [
    { package: 'openssl', old: '1', new: '2', repo: 'noble-security' },
    { package: 'linux-image-7.0.0-44-generic', old: null, new: '7.0.0-44', repo: 'noble-updates' },
    { package: 'vim', old: '1', new: '2', repo: 'noble-updates' },
  ];
  assert.deepEqual(countUpdates(rows), { all: 3, security: 1, kernel: 1 });
  assert.deepEqual(filterUpdates(rows, 'security', '').map((r) => r.package), ['openssl']);
  assert.deepEqual(filterUpdates(rows, 'kernel', '').map((r) => r.package), ['linux-image-7.0.0-44-generic']);
  assert.deepEqual(filterUpdates(rows, 'all', ' VI ').map((r) => r.package), ['vim']);
  assert.deepEqual(filterUpdates(rows, 'security', 'vim'), []);
});

test('ports get a typical name and a plain description of where they listen', () => {
  assert.equal(wellKnownPort(22), 'SSH');
  assert.equal(wellKnownPort(40123), '');
  assert.equal(listensOn(['0.0.0.0', '::'], 'network'), 'all interfaces');
  assert.equal(listensOn(['192.168.1.20'], 'network'), '192.168.1.20');
  assert.equal(listensOn(['127.0.0.1'], 'local'), 'this machine only');
});

test('container and VM states are read from their status text', () => {
  assert.equal(containerState('Up 3 hours'), 'running');
  assert.equal(containerState('Up 3 hours (unhealthy)'), 'unhealthy');
  assert.equal(containerState('Restarting (1) 5 seconds ago'), 'restarting');
  assert.equal(containerState('Exited (0) 2 days ago'), 'stopped');
  assert.deepEqual(['running', 'paused', 'shut off'].map(vmState), ['running', 'restarting', 'stopped']);
});

test('published container ports merge IPv4 and IPv6 and skip unpublished ones and ranges', () => {
  const got = parseContainerPorts('0.0.0.0:6333->6333/tcp, :::6333->6333/tcp, 6334/tcp, 0.0.0.0:8000-8010->8000-8010/tcp, 127.0.0.1:5432->5432/tcp');
  assert.deepEqual(got.map((p) => [p.port, p.target, p.proto, p.bind]), [[6333, 6333, 'tcp', '0.0.0.0'], [5432, 5432, 'tcp', '127.0.0.1']]);
  assert.deepEqual(parseContainerPorts(''), []);
});

test('job durations read naturally and running jobs count up', () => {
  assert.equal(duration(100, 145, 0), '45 s');
  assert.equal(duration(100, 225, 0), '2 min 5 s');
  assert.equal(duration(100, 160, 0), '1 min');
  assert.equal(duration(0, 3780, 0), '1 h 3 min');
  assert.equal(duration(100, null, 130_000), '30 s');
});

test('only plainly bad or cautionary log lines are coloured', () => {
  assert.equal(lineTone('E: Failed to fetch http://x'), 'bad');
  assert.equal(lineTone('Permission denied'), 'bad');
  assert.equal(lineTone('WARNING: skipped 3 packages'), 'warn');
  assert.equal(lineTone('Unpacking vim (2:9.1) ...'), '');
});

test('a host card shows at most three facts, most urgent first', () => {
  const s = status({ updates: [{ package: 'a', old: '1', new: '2', repo: 'x-security' }, { package: 'b', old: '1', new: '2', repo: 'x-updates' }], services: [{ unit: 'f.service', active: 'failed', sub: 'failed', enabled: 'enabled', description: '' }] });
  s.facts!.upgradable = 2;
  s.facts!.root_used = '93%';
  s.facts!.kernel = '1';
  s.facts!.newest_kernel = '2';
  const b = cardBadges(s);
  assert.deepEqual(b.map((x) => x.text), ['1 failed', 'disk 93%', 'restart']);
  assert.deepEqual(cardBadges(status()), []);
  assert.deepEqual(cardBadges(undefined), []);
  assert.equal(cardBadges(status({ updates: [{ package: 'a', old: '1', new: '2', repo: 'x-security' }], facts: { ...status().facts!, upgradable: 1 } }))[0].text, '1 update · 1 security');
});

test('unit files are split into lines the viewer can colour', () => {
  const kinds = unitLines('# /lib/systemd/system/a.timer\n[Unit]\nDescription=x\n\n# a comment\n; another\n[Timer]').map((l) => l.kind);
  assert.deepEqual(kinds, ['path', 'section', 'setting', 'blank', 'comment', 'comment', 'section']);
});

test('what a unit runs and when a timer fires come from the effective text, drop-ins included', () => {
  const text = [
    '# /lib/systemd/system/apt-daily.timer', '[Timer]', 'OnCalendar=*-*-* 6,18:00', 'RandomizedDelaySec=12h', 'Persistent=true',
    '# /etc/systemd/system/apt-daily.timer.d/overseer.conf', '[Timer]', 'OnCalendar=', 'OnCalendar=*-*-* 03:00',
    '[Service]', 'ExecStart=/usr/lib/apt/apt.systemd.daily update', '# ExecStart=ignored', 'ExecStart=', 'ExecStart=/bin/true',
  ].join('\n');
  const f = unitFacts(text);
  assert.deepEqual(f.schedule, ['OnCalendar=*-*-* 03:00']);
  assert.deepEqual(f.runs, ['/bin/true']);
  assert.deepEqual(unitFacts('').runs, []);
});

test('a unit says plainly where it came from', () => {
  assert.match(unitOrigin('unattended-upgrades.service', '/usr/lib/systemd/system/unattended-upgrades.service', 'unattended-upgrades'), /package “unattended-upgrades”.*not added by Server Overseer/);
  assert.equal(unitOrigin('overseerd.service', '/etc/systemd/system/overseerd.service', ''), 'This is Server Overseer itself.');
  assert.match(unitOrigin('mine.service', '/etc/systemd/system/mine.service', ''), /Created on this host/);
  assert.match(unitOrigin('x.service', '/usr/lib/systemd/system/x.service', ''), /Not owned by any package/);
  assert.match(unitOrigin('x.service', '', ''), /Generated by systemd/);
});

test('the package marker line is taken off the front of SSH-read unit text', () => {
  assert.deepEqual(splitPackageLine('# overseer-package: cron\n# /lib/x.service\n[Unit]'), { package: 'cron', text: '# /lib/x.service\n[Unit]' });
  assert.deepEqual(splitPackageLine('# /lib/x.service\n[Unit]'), { package: '', text: '# /lib/x.service\n[Unit]' });
  assert.deepEqual(splitPackageLine('# overseer-package: \n[Unit]'), { package: '', text: '[Unit]' });
});

test('watch patterns match exact names or a prefix, ignoring case', () => {
  assert.equal(matchesWatch('Cargo', ['cargo']), true);
  assert.equal(matchesWatch('cargo-clippy', ['cargo']), false);
  assert.equal(matchesWatch('unattended-upgr', ['unattended-upgr*']), true);
  assert.equal(matchesWatch('cc1plus', ['cc1*']), true);
  assert.equal(matchesWatch('sshd', DEFAULT_RULES.watch), false);
});

test('an idle host reports nothing busy, even with watched programs absent', () => {
  const r = busyReport(status(), DEFAULT_RULES, null);
  assert.deepEqual(r, { items: [], busy: false, blocking: false });
});

test('a build server with a build, heavy CPU, VMs and a login is busy for each reason', () => {
  const s = status({
    procs: [{ name: 'cargo', count: 3 }, { name: 'rustc', count: 1 }, { name: 'sshd', count: 9 }, { name: 'dpkg', count: 1 }],
    busy_cpu: [{ name: 'java', pcpu: 1367 }, { name: 'java', pcpu: 421 }, { name: 'qemu-system-x86', pcpu: 428 }, { name: 'haproxy', pcpu: 12 }],
    vms: [{ name: 'macOS', state: 'running' }, { name: 'win-guest', state: 'running' }, { name: 'ci-base', state: 'shut off' }],
    sessions: [{ user: 'alice', tty: 'pts/0', since: '', from: '' }],
  });
  s.facts!.cores = 80;
  s.facts!.load = '70.2 60 50';
  const r = busyReport(s, DEFAULT_RULES, 'Update 3 packages');
  const kinds = r.items.map((i) => i.kind);
  assert.deepEqual(kinds, ['job', 'update', 'build', 'cpu', 'cpu', 'load', 'vm', 'session']);
  assert.equal(r.items.find((i) => i.kind === 'build')?.detail, 'cargo ×3, rustc');
  assert.equal(r.items.filter((i) => i.kind === 'cpu').map((i) => i.text).join('|'), 'java is working hard|qemu-system-x86 is working hard', 'the same program is reported once');
  assert.equal(r.items.find((i) => i.kind === 'cpu')?.detail, "about 14 cores' worth of CPU of 80");
  assert.equal(r.items.find((i) => i.kind === 'vm')?.detail, 'macOS, win-guest');
  assert.equal(r.busy, true);
  assert.equal(r.blocking, false);
  assert.match(busySentence(r.items), /virtual machines are running \(macOS, win-guest\)/);
});

test('rules decide what counts and whether busy blocks', () => {
  const s = status({ procs: [{ name: 'mybuild', count: 1 }], busy_cpu: [{ name: 'java', pcpu: 900 }], vms: [{ name: 'a', state: 'running' }], sessions: [{ user: 'u', tty: 't', since: '', from: '' }] });
  const quiet = { ...DEFAULT_RULES, watch: ['mybuild'], cpu_percent: 0, vms: false, sessions: false, on_busy: 'block' as const };
  const r = busyReport(s, quiet, null);
  assert.deepEqual(r.items.map((i) => i.kind), ['build']);
  assert.equal(r.blocking, true);
  assert.deepEqual(busyReport(s, { ...quiet, watch: [] }, null).items, []);
  assert.equal(busyReport(undefined, DEFAULT_RULES, null).busy, false);
  assert.equal(busyReport(status({ ok: false }), DEFAULT_RULES, null).busy, false, 'an unreachable host is not reported as busy');
});

test('task ids are made from titles and kept unique', () => {
  assert.equal(slugify('Shut the VMs down!'), 'shut-the-vms-down');
  assert.equal(slugify('   '), 'task');
  assert.equal(slugify('Ünïcode only'), 'n-code-only');
  assert.ok(slugify('x'.repeat(100)).length <= 36);
  assert.equal(uniqueTaskId('stop-vms', ['a']), 'stop-vms');
  assert.equal(uniqueTaskId('stop-vms', ['stop-vms', 'stop-vms-2']), 'stop-vms-3');
});

test('every task kind has defaults the daemon accepts and a sentence', () => {
  for (const k of TASK_KINDS) {
    const a = newAction(k.kind);
    assert.equal(a.kind, k.kind);
    assert.ok(taskSummary(a).length > 5);
  }
  assert.equal(taskSummary({ kind: 'shutdown_vms', names: ['macOS', 'win-guest'], timeout_minutes: 15 }), 'Shut down macOS, win-guest (up to 15 min)');
  assert.equal(taskSummary({ kind: 'start_vms', names: [] }), 'Start the virtual machines that were running before');
  assert.equal(taskSummary({ kind: 'run_hook', name: '', timeout_minutes: 5 }), 'Run the hook (none chosen) (up to 5 min)');
  // places: the daemon refuses a start before a reboot and a shutdown after one
  assert.deepEqual(TASK_KINDS.find((k) => k.kind === 'start_vms')?.when, ['after']);
  assert.deepEqual(TASK_KINDS.find((k) => k.kind === 'shutdown_vms')?.when, ['before']);
});

test('the reboot preview lists enabled tasks in order around the reboot itself', () => {
  const task = (id: string, enabled: boolean, action: ReturnType<typeof newAction>) => ({ id, title: id, note: '', enabled, on_failure: 'stop' as const, action, source: '', added_by: '', added_at: 0 });
  const steps = rebootSteps({ busy: DEFAULT_RULES, before_reboot: [task('a', true, newAction('shutdown_vms')), task('b', false, newAction('wait_idle'))], after_reboot: [task('c', true, newAction('start_vms'))] });
  assert.deepEqual(steps.map((s) => s.phase), ['before', 'reboot', 'after']);
  assert.equal(steps[1].text, 'Reboot the host');
  assert.deepEqual(rebootSteps({ busy: DEFAULT_RULES, before_reboot: [], after_reboot: [] }).map((s) => s.phase), ['reboot']);
});

test('the window knows whether the policy already shuts the VMs down', () => {
  const mk = (enabled: boolean) => ({ busy: DEFAULT_RULES, before_reboot: [{ id: 'a', title: 'a', note: '', enabled, on_failure: 'stop' as const, action: newAction('shutdown_vms'), source: '', added_by: '', added_at: 0 }], after_reboot: [] });
  assert.equal(shutsVmsDown(mk(true)), true);
  assert.equal(shutsVmsDown(mk(false)), false);
  assert.equal(shutsVmsDown(null), false);
});

test('one account on the desktop and a console is one person, in words', () => {
  const d = describeSessions([{ user: 'alice', tty: 'seat0' }, { user: 'alice', tty: 'tty2' }]);
  assert.equal(d.text, 'alice is signed in');
  assert.equal(d.detail, 'alice: at the desktop, on a text console');
  assert.equal(describeSessions([{ user: 'a', tty: 'pts/0' }, { user: 'b', tty: 'pts/1' }]).text, '2 people are signed in');
});

test('a daemon is current, outdated, stopped or missing against the bundle', () => {
  assert.equal(daemonFreshness('ready', '0.2.0', '0.2.0'), 'current');
  assert.equal(daemonFreshness('ready', '0.1.0', '0.2.0'), 'outdated');
  assert.equal(daemonFreshness('ready', '0.10.0', '0.9.0'), 'current');
  assert.equal(daemonFreshness('not_installed', undefined, '0.2.0'), 'missing');
  assert.equal(daemonFreshness('daemon_stopped', undefined, '0.2.0'), 'stopped');
  assert.equal(daemonFreshness('checking', undefined, '0.2.0'), 'checking');
  assert.equal(daemonFreshness('ready', '0.2.0', null), 'unknown');
  assert.equal(compareVersions('1.2', '1.2.0'), 0);
});

const facts = (over: Partial<BulkFacts> = {}): BulkFacts => ({ local: false, availability: 'ready', freshness: 'outdated', signInUser: 'alice', sudoAccount: { label: 'Mine', username: 'alice', has_password: true }, updates: 3, restart: 'reboot', blockers: 0, busyBlocking: false, daemonHost: 'srv', vmsRunning: 0, shutsVms: false, ...over });

test('the daemon update needs a sudo account that fits the sign-in user', () => {
  assert.equal(bulkEligibility('daemon', facts()).ok, true);
  assert.match(bulkEligibility('daemon', facts({ sudoAccount: null })).reason, /No sudo account/);
  assert.match(bulkEligibility('daemon', facts({ sudoAccount: { label: 'Root', username: 'root', has_password: true } })).reason, /signs in as alice/);
  assert.match(bulkEligibility('daemon', facts({ sudoAccount: { label: 'Mine', username: 'alice', has_password: false } })).reason, /no saved password/);
  const fresh = bulkEligibility('daemon', facts({ freshness: 'missing' }));
  assert.equal(fresh.ok, true, 'a missing daemon is installed');
  assert.match(fresh.reason, /will install the daemon/);
  assert.match(fresh.reason, /account you choose/, 'the account is the person\'s choice, and the old engine no longer matters');
  assert.equal(bulkEligibility('daemon', facts({ freshness: 'missing', sudoAccount: null })).ok, false, 'still needs a sudo account');
  assert.equal(bulkEligibility('daemon', facts({ local: true })).ok, false);
});

test('updates and reboots need the daemon, something to do, and no blockers', () => {
  assert.equal(bulkEligibility('updates', facts()).ok, true);
  assert.equal(bulkEligibility('updates', facts({ updates: 0 })).ok, false);
  assert.equal(bulkEligibility('updates', facts({ availability: 'not_installed' })).ok, false);
  assert.equal(bulkEligibility('reboot', facts()).ok, true);
  assert.match(bulkEligibility('reboot', facts({ restart: 'none' })).reason, /No restart/);
  assert.match(bulkEligibility('reboot', facts({ restart: 'restart-services' })).reason, /services/);
  assert.match(bulkEligibility('reboot', facts({ blockers: 2 })).reason, /2 blockers/);
  assert.match(bulkEligibility('reboot', facts({ busyBlocking: true })).reason, /busy/);
});

test('the fleet totals add up what the dashboard shows', () => {
  const ok = { ok: true, updates: [{ repo: 'noble-security' }, { repo: 'noble-updates' }], facts: { reboot_required: true, kernel: 'a', newest_kernel: 'a' } } as unknown as HostStatus;
  const down = { ok: false, updates: [] } as unknown as HostStatus;
  const t = fleetTotals([
    { status: ok, freshness: 'outdated', local: false, busy: 2 },
    { status: down, freshness: 'missing', local: false, busy: 0 },
    { status: ok, freshness: 'unknown', local: true, busy: 0 },
  ]);
  assert.deepEqual([t.hosts, t.reachable, t.updates, t.security, t.needRestart, t.daemonsOutdated, t.daemonsMissing, t.busy], [3, 2, 4, 2, 2, 1, 1, 1]);
});

test('a shutdown needs the daemon, no blocking rule, and a graceful way to stop any VMs', () => {
  assert.equal(bulkEligibility('shutdown', facts()).ok, true);
  assert.equal(bulkEligibility('shutdown', facts({ local: true })).ok, false);
  assert.equal(bulkEligibility('shutdown', facts({ availability: 'not_installed' })).ok, false);
  assert.match(bulkEligibility('shutdown', facts({ vmsRunning: 2 })).reason, /2 virtual machines are running/);
  assert.match(bulkEligibility('shutdown', facts({ vmsRunning: 2, shutsVms: true })).reason, /neatly first/);
  assert.equal(bulkEligibility('shutdown', facts({ busyBlocking: true })).ok, false);
  assert.equal(bulkEligibility('shutdown', facts({ daemonHost: '' })).ok, false);
});

test('the fullest disk decides, and an older reading falls back to the root disk', () => {
  const d = (mount: string, percent: number) => ({ device: '/dev/x', fstype: 'ext4', mount, size_bytes: 1e12, used_bytes: 0, avail_bytes: 0, percent });
  assert.deepEqual(fullestDisk(status({ disks: [d('/', 40), d('/srv/vmstore', 93), d('/boot/efi', 2)] })), { percent: 93, mount: '/srv/vmstore' });
  assert.deepEqual(fullestDisk(status()), { percent: 1, mount: '/' });
  assert.equal(fullestDisk(undefined), null);
  assert.equal(fullestDisk(status({ ok: false, facts: null })), null);
  const s = status({ disks: [d('/', 40), d('/srv/vmstore', 93)] });
  assert.equal(cardBadges(s)[0].text, 'disk 93%');
});

test('sizes are written the way disks are sold', () => {
  assert.equal(bytesText(866_797_072_384), '867 GB');
  assert.equal(bytesText(1_005_867_986_944), '1.0 TB');
  assert.equal(bytesText(60_784_640), '61 MB');
});

test('an idle update helper is not a running update, a real run is', () => {
  const idle = status({ procs: [{ name: 'sshd', count: 2 }] });
  assert.equal(busyReport(idle, DEFAULT_RULES, null).items.filter((i) => i.kind === 'update').length, 0);
  const real = status({ procs: [{ name: 'unattended-upgrade', count: 1 }] });
  const item = busyReport(real, DEFAULT_RULES, null).items.find((i) => i.kind === 'update');
  assert.equal(item?.detail, 'unattended-upgrade');
});

test('the fleet feed lists what needs a person, most urgent first, and says nothing about quiet hosts', () => {
  const row = (host: string, over: Partial<Parameters<typeof fleetIssues>[0][0]> = {}) => ({ host, name: host, local: false, excluded: false, status: status(), restart: 'none' as const, freshness: 'current' as const, busyItems: 0, ...over });
  const full = status({ disks: [{ device: '/dev/x', fstype: 'ext4', mount: '/srv/data', size_bytes: 1, used_bytes: 1, avail_bytes: 0, percent: 96 }] });
  const feed = fleetIssues([
    row('quiet'),
    row('needs-restart', { restart: 'reboot' }),
    row('offline', { status: status({ ok: false, facts: null }) }),
    row('filling', { status: full }),
    row('old-daemon', { freshness: 'outdated' }),
    row('paused', { excluded: true }),
    row('pending', { status: undefined }),
  ]);
  assert.deepEqual(feed.map((f) => `${f.host}:${f.tone}`), ['offline:down', 'filling:down', 'needs-restart:warn', 'old-daemon:info', 'paused:info']);
  assert.equal(feed[1].text, 'The disk at /srv/data is 96% full.');
  assert.equal(feed[0].go, 'connection');
  assert.deepEqual(fleetIssues([row('quiet')]), []);
});

test('a server left out of bulk actions is never eligible except for the daemon itself', () => {
  const f = { local: false, excluded: true, availability: 'ready', freshness: 'current', signInUser: 'a', sudoAccount: { label: 'x', username: 'a', has_password: true }, updates: 3, restart: 'reboot', blockers: 0, busyBlocking: false, daemonHost: 'h', vmsRunning: 0, shutsVms: false } as BulkFacts;
  for (const k of ['updates', 'reboot', 'shutdown'] as const) assert.equal(bulkEligibility(k, f).ok, false);
  assert.equal(bulkEligibility('daemon', f).ok, true);
  assert.match(bulkEligibility('updates', f).reason, /Left out of bulk actions/);
  assert.equal(bulkEligibility('updates', { ...f, excluded: false }).ok, true);
});

test('the guest-shutdown setup needs both hooks installed, the stop first and the guard after it', () => {
  const task = (id: string, name: string, enabled = true) => ({ id, title: id, note: '', enabled, on_failure: 'stop' as const, action: { kind: 'run_hook' as const, name, timeout_minutes: 10 }, source: 'window', added_by: '', added_at: 0 });
  const pol = (before: ReturnType<typeof task>[]) => ({ busy: DEFAULT_RULES, before_reboot: before, after_reboot: [] });
  assert.deepEqual(guestHookState([], pol([])), { stopInstalled: false, guardInstalled: false, stopTask: false, guardTask: false, canAdd: false, ready: false });
  const both = ['stop-guests', 'guard-guests-off'];
  assert.equal(guestHookState(both, pol([])).canAdd, true);
  assert.equal(guestHookState(['stop-guests'], pol([])).canAdd, false, 'one hook is not enough');
  assert.equal(guestHookState(both, pol([task('a', 'stop-guests'), task('b', 'guard-guests-off')])).ready, true);
  assert.equal(guestHookState(both, pol([task('b', 'guard-guests-off'), task('a', 'stop-guests')])).ready, false, 'the guard must come after the stop');
  assert.equal(guestHookState(both, pol([task('a', 'stop-guests', false), task('b', 'guard-guests-off')])).canAdd, true, 'a disabled task does not count');
});

test('saving a policy says in plain sentences what will change', () => {
  const task = (id: string, over: Record<string, unknown> = {}) => ({ id, title: `T ${id}`, note: '', enabled: true, on_failure: 'stop' as const, action: newAction('shutdown_vms'), source: 'window', added_by: '', added_at: 0, ...over });
  const base = { busy: { ...DEFAULT_RULES, watch: ['apt', 'cargo'] }, before_reboot: [task('a'), task('b')], after_reboot: [] as ReturnType<typeof task>[] };
  const copy = () => JSON.parse(JSON.stringify(base)) as typeof base;
  assert.deepEqual(policyChanges(base, copy()), []);
  const e = copy();
  e.busy.watch = ['apt', 'make'];
  e.busy.cpu_percent = 0;
  e.busy.on_busy = 'block';
  e.before_reboot = [task('b', { enabled: false }), task('a', { on_failure: 'continue' }), task('c')];
  e.after_reboot = [task('d', { action: newAction('start_vms') })];
  const got = policyChanges(base, e);
  assert.ok(got.includes('Busy rules: now also watching make.'));
  assert.ok(got.includes('Busy rules: no longer watching cargo.'));
  assert.ok(got.some((l) => /CPU threshold goes from 200% to 0% \(off\)/.test(l)));
  assert.ok(got.some((l) => /now refuse restarts/.test(l)));
  assert.ok(got.some((l) => l.startsWith('Added before the reboot: T c')));
  assert.ok(got.some((l) => l.startsWith('Added after the reboot: T d')));
  assert.ok(got.includes('Turned off before the reboot: T b.'));
  assert.ok(got.includes('Changed before the reboot: T a now carries on if it fails.'));
  assert.ok(got.includes('Reordered the tasks before the reboot.'));
  const gone = copy();
  gone.before_reboot = [task('b')];
  assert.deepEqual(policyChanges(base, gone), ['Removed before the reboot: T a.']);
  const guarded = { ...copy(), services: { protect: [{ pattern: 'net-*', level: 'guarded' as const, why: 'the network team' }] } };
  assert.deepEqual(policyChanges(base, guarded), ['Protection: net-* is now guarded.']);
  assert.deepEqual(policyChanges(guarded, base), ['Protection: the rule for net-* is removed.']);
  assert.deepEqual(policyChanges(guarded, { ...guarded, services: { protect: [{ pattern: 'net-*', level: 'blocked' as const, why: '' }] } }), ['Protection: the rule for net-* changed (blocked).']);
});

test('an issue that has a fix offers it, and the same fix on several servers gets one button', () => {
  const row = (host: string, over: Record<string, unknown> = {}) => ({ host, name: host, local: false, excluded: false, status: status(), restart: 'none' as const, freshness: 'current' as const, busyItems: 0, ...over });
  const sec = status({ updates: [{ package: 'a', old: '1', new: '2', repo: 'x-security' }] });
  const feed = fleetIssues([row('a', { status: sec }), row('b', { status: sec, restart: 'reboot' }), row('c', { restart: 'reboot' }), row('d', { freshness: 'missing' }), row('e', { status: sec, excluded: true })]);
  const act = (host: string, text: RegExp) => feed.find((f) => f.host === host && text.test(f.text))?.act;
  assert.deepEqual(act('a', /security/), { kind: 'updates', label: 'Install updates' });
  assert.deepEqual(act('c', /restart/), { kind: 'reboot', label: 'Restart…' });
  assert.deepEqual(act('d', /daemon/), { kind: 'daemon', label: 'Install daemon' });
  assert.equal(act('e', /security/), undefined, 'a server left out of bulk actions gets no one-click update');
  const groups = issueGroups(feed);
  assert.deepEqual(groups.map((g) => [g.kind, g.hosts]), [['updates', ['a', 'b']], ['reboot', ['b', 'c']]]);
  assert.equal(groups[0].label, 'Install updates on 2 servers');
  assert.deepEqual(issueGroups(fleetIssues([row('x', { restart: 'reboot' })])), [], 'one server needs no group button');
});

test('the setup steps follow what is actually done, and say what to press', () => {
  const ids = (i: Parameters<typeof setupSteps>[0]) => setupSteps(i).map((s) => `${s.id}:${s.done ? 'done' : 'todo'}`).join(' ');
  assert.equal(ids({ remote: 0, withPassword: 0, daemonsInstalled: 0, bundleSignature: null }), 'servers:todo passwords:todo daemons:todo signing:todo');
  assert.equal(setupSteps({ remote: 0, withPassword: 0, daemonsInstalled: 0, bundleSignature: null })[0].cta?.id, 'add');
  const mid = setupSteps({ remote: 4, withPassword: 4, daemonsInstalled: 1, bundleSignature: 'unsigned' });
  assert.equal(ids({ remote: 4, withPassword: 4, daemonsInstalled: 1, bundleSignature: 'unsigned' }), 'servers:done passwords:done daemons:todo signing:todo');
  assert.deepEqual(mid[2].cta, { id: 'daemon', label: 'Install on 3' });
  assert.equal(mid[3].optional, true);
  const unreachable = setupSteps({ remote: 5, withPassword: 5, daemonsInstalled: 0, daemonsMissing: 0, bundleSignature: null })[2];
  assert.equal(unreachable.cta, null, 'servers that cannot be reached get no install button (it would act on nothing)');
  assert.match(unreachable.detail, /5 could not be checked/);
  const some = setupSteps({ remote: 5, withPassword: 5, daemonsInstalled: 1, daemonsMissing: 2, bundleSignature: null })[2];
  assert.deepEqual(some.cta, { id: 'daemon', label: 'Install on 2' });
  assert.match(some.detail, /2 could not be checked/);
  assert.equal(ids({ remote: 4, withPassword: 4, daemonsInstalled: 4, bundleSignature: 'valid' }), 'servers:done passwords:done daemons:done signing:done');
});

test('trend samples are thinned, bounded and summarised in words', async () => {
  const { appendSample, changeNote, sparkPoints, sampleOf, MAX_SAMPLES } = await import('./trends.ts');
  const at = (t: number, disk: number) => ({ t, disk, mem: 50, load: 10 });
  let list = appendSample([], at(1000, 40));
  assert.equal(appendSample(list, at(1100, 41)), list, 'a sample under ten minutes after the last is not kept');
  assert.equal(appendSample(list, at(900, 41)), list, 'nor one from the past');
  list = appendSample(list, at(1700, 41));
  assert.equal(list.length, 2);
  let long = list;
  for (let i = 0; i < MAX_SAMPLES + 20; i++) long = appendSample(long, at(2400 + i * 700, 42));
  assert.equal(long.length, MAX_SAMPLES);
  const week = [at(0, 70), at(86400, 72), at(86400 * 3, 74), at(86400 * 6, 76)];
  assert.equal(changeNote(week, 'disk', 86400 * 7), 'up 6 points over 7 days');
  assert.equal(changeNote([at(0, 50.3), at(1, 55), at(2, 58), at(3, 62)], 'disk', 86400 * 2), 'up 12 points over 2 days', 'a fractional change is rounded, never shown as 11.700000000000003');
  assert.equal(changeNote([at(0, 50), at(1, 50), at(2, 51), at(3, 50)], 'disk', 4), 'steady');
  assert.equal(changeNote([at(0, 50)], 'disk', 4), '');
  assert.equal(sparkPoints([0, 50, null, 100], 100, 20), '0.0,20.0 33.3,10.0 100.0,0.0');
  assert.equal(sparkPoints([5], 100, 20), '');
  assert.equal(sampleOf({ ok: false } as never), null);
});

test('run options leave out the defaults, order the stages as they run and never repeat one', () => {
  assert.deepEqual(cleanRunOptions({}), {});
  assert.deepEqual(cleanRunOptions({ safe_upgrade: false, autoclean: false, skip: [] }), {});
  assert.ok(isDefaultRunOptions({ skip: [] }));
  assert.deepEqual(cleanRunOptions({ safe_upgrade: true, skip: ['firmware', 'snap-prune', 'firmware', 'autoremove'] }), { safe_upgrade: true, skip: ['autoremove', 'snap-prune', 'firmware'] });
  assert.ok(!isDefaultRunOptions({ autoclean: true }));
});

test('run options are described in words, and only the stages the daemon accepts are offered', () => {
  assert.deepEqual(runOptionPhrases({}), []);
  assert.deepEqual(runOptionPhrases({ safe_upgrade: true, autoclean: true, skip: ['snap-prune'] }), ['upgrade without removing any installed package', 'clean only obsolete cache files', 'skip “Remove old snap revisions”']);
  // The same five names the protocol's SkipStage accepts; the upgrade, the index refresh and the cache clean are not skippable.
  assert.deepEqual(SKIPPABLE_STAGES.map((s) => s.id), ['autoremove', 'rc-purge', 'snap-refresh', 'snap-prune', 'firmware']);
});

test('update settings compare equal whatever the order, and saving is described change by change', () => {
  const a = { ...defaultUpdateSettings(), skip: ['firmware', 'snap-prune'] as ('firmware' | 'snap-prune')[], locks: [{ package: 'zz-lib' }, { package: 'aa-lib', version: '1.0' }] };
  const b = { ...defaultUpdateSettings(), skip: ['snap-prune', 'firmware'] as ('firmware' | 'snap-prune')[], locks: [{ package: 'aa-lib', version: '1.0' }, { package: 'zz-lib' }] };
  assert.ok(sameSettings(a, b));
  assert.deepEqual(normalizeSettings(a).skip, ['snap-prune', 'firmware']);
  assert.deepEqual(settingsChanges(a, b), []);
  const next = { ...defaultUpdateSettings(), upgrade_mode: 'safe' as const, cache_clean: 'obsolete' as const, locks: [{ package: 'aa-lib', version: '1.0' }, { package: 'new-pkg' }] };
  const changes = settingsChanges(a, next);
  assert.ok(changes.some((c) => c.includes('never remove')) && changes.some((c) => c.includes('keep still-current')), changes.join('|'));
  assert.ok(changes.some((c) => c.startsWith('Lock new-pkg') && c.includes('at once')), changes.join('|'));
  assert.ok(changes.some((c) => c.startsWith('Unlock zz-lib')), changes.join('|'));
  assert.ok(changes.some((c) => c.includes('Remove old snap revisions') && c.includes('run again')) && changes.some((c) => c.includes('Firmware') && c.includes('run again')), changes.join('|'));
});

test('a lock needs a real package name, not a pattern, and not one that is already locked', () => {
  const locks = [{ package: 'libfoo' }];
  assert.equal(lockProblem('', locks), '');
  assert.equal(lockProblem('nvidia-driver-590', locks), '');
  assert.equal(lockProblem('libc6:amd64', locks), '');
  for (const bad of ['lib*', '-y', 'a b', 'A', 'x', 'foo;rm']) assert.notEqual(lockProblem(bad, locks), '', bad);
  assert.match(lockProblem('libfoo', locks), /already locked/);
});

test('what the device already forces on every run is reported, including hand-written rules', () => {
  assert.deepEqual(deviceFloors(null), { safe: false, autoclean: false, skip: new Set() });
  const info = { revision: 'r', path: '/p', exists: true, managed: { ...defaultUpdateSettings(), upgrade_mode: 'safe' as const, skip: ['firmware' as const] }, file: { hold: [], skip: ['snap-prune', 'upgrade'], cache_clean: 'obsolete' as const }, locks_applied: [], writable: true, note: '' };
  const f = deviceFloors(info);
  assert.ok(f.safe && f.autoclean);
  assert.deepEqual([...f.skip].sort(), ['firmware', 'snap-prune'], 'a stage the tool cannot skip per run is not listed');
});

test('copying update settings needs a running daemon, no job and no exclusion, and the device the app runs on may take part', () => {
  assert.equal(bulkEligibility('settings', facts({ updates: 0, restart: 'none' })).ok, true, 'it does not depend on waiting updates or a restart verdict');
  assert.equal(bulkEligibility('settings', facts({ local: true })).ok, true, 'a settings write cannot cut the app off');
  assert.match(bulkEligibility('settings', facts({ excluded: true })).reason, /Left out of bulk actions/);
  assert.match(bulkEligibility('settings', facts({ availability: 'not_installed' })).reason, /not installed/);
  const down = bulkEligibility('settings', facts({ availability: 'unreachable' }));
  assert.equal(down.ok, false);
  assert.ok(down.reason.startsWith('Not started'), 'an unreachable server is retried later');
  const job = bulkEligibility('settings', facts({ jobRunning: true }));
  assert.equal(job.ok, false);
  assert.match(job.reason, /^Not started: a job is running/);
  assert.equal(bulkEligibility('updates', facts({ local: true })).ok, false, 'the other kinds still refuse the device the app runs on');
});

test('the hand-written rules are one sentence each, and a file with none says nothing', () => {
  assert.deepEqual(handRuleLines(null), []);
  assert.deepEqual(handRuleLines({ hold: [], skip: [] }), []);
  assert.deepEqual(handRuleLines({ hold: ['nvidia-*', 'libfoo'], skip: ['firmware'], upgrade_mode: 'safe', cache_clean: 'obsolete' }), ['Locked by hand: nvidia-*, libfoo', 'Stages turned off by hand: firmware', 'Upgrade mode set by hand: safe', 'Cache cleaning set by hand: obsolete']);
  assert.ok(issueGroups([]).length === 0);
});

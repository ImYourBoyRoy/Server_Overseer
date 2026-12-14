import assert from 'node:assert/strict';
import { test } from 'node:test';
import { describeChange, restorable, summarize } from './changes.ts';

const sys = (over: Record<string, unknown> = {}) => ({
  os: 'Ubuntu 26.04',
  kernel: '7.0.0-43',
  cores: 8,
  mem_total_mb: 32768,
  units: [
    { unit: 'ssh.service', enabled: 'enabled' },
    { unit: 'smbd.service', enabled: 'enabled' },
  ],
  ports: [{ proto: 'tcp', address: '0.0.0.0', port: 22, process: 'sshd' }],
  containers: [{ name: 'web', image: 'nginx:1.27' }],
  vms: ['builder-vm'],
  disks: [{ mount: '/', size_bytes: 500e9 }],
  ...over,
});

test('the first copy of a server is not a change', () => {
  assert.deepEqual(describeChange('system', null, sys()), []);
  assert.equal(summarize([]), 'No differences');
});

test('a kernel update, a new listener and a switched-off service are described and the risky ones flagged', () => {
  const after = sys({
    kernel: '7.0.0-48',
    units: [
      { unit: 'ssh.service', enabled: 'enabled' },
      { unit: 'smbd.service', enabled: 'disabled' },
    ],
    ports: [
      { proto: 'tcp', address: '0.0.0.0', port: 22, process: 'sshd' },
      { proto: 'tcp', address: '0.0.0.0', port: 8080, process: 'python3' },
    ],
  });
  const lines = describeChange('system', sys(), after);
  const texts = lines.map((l) => l.text);
  assert.ok(texts.includes('Kernel 7.0.0-43 → 7.0.0-48'));
  assert.ok(texts.includes('Now listening: TCP 8080 on 0.0.0.0 (python3)'));
  assert.ok(texts.includes('smbd.service enabled → disabled'));
  assert.equal(lines.find((l) => l.text.startsWith('Now listening'))?.notable, true);
  assert.equal(lines.find((l) => l.text.startsWith('Kernel'))?.notable, false);
  assert.equal(summarize(lines), 'smbd.service enabled → disabled, and 2 more', 'the first notable change leads');
});

test('containers, virtual machines and disks', () => {
  const after = sys({ containers: [{ name: 'web', image: 'nginx:1.29' }, { name: 'db', image: 'postgres:18' }], vms: [], disks: [{ mount: '/', size_bytes: 1e12 }, { mount: '/srv', size_bytes: 4e12 }] });
  const texts = describeChange('system', sys(), after).map((l) => l.text);
  assert.deepEqual(texts.sort(), [
    'Container web image nginx:1.27 → nginx:1.29',
    'Disk at / 500 GB → 1.0 TB',
    'New container db (postgres:18)',
    'New disk at /srv (4.0 TB)',
    'Virtual machine builder-vm removed',
  ]);
});

test('rules: tasks added, removed, switched off, and protection loosened', () => {
  const task = (id: string, enabled = true) => ({ id, title: `Task ${id}`, enabled });
  const before = { policy: { busy: {}, before_reboot: [task('a'), task('b')], after_reboot: [], services: { protect: [{ pattern: 'postgres*', level: 'blocked' }] } }, hooks: [] };
  const after = { policy: { busy: {}, before_reboot: [task('a', false), task('c')], after_reboot: [], services: { protect: [] } }, hooks: ['pre-restart.d/10-x'] };
  const lines = describeChange('policy', before, after);
  const texts = lines.map((l) => l.text);
  assert.ok(texts.includes('Task before a restart switched off: Task a'));
  assert.ok(texts.includes('New task before a restart: Task c'));
  assert.ok(texts.includes('Task before a restart removed: Task b'));
  assert.ok(texts.includes('Protection rule postgres* removed'));
  assert.ok(texts.includes('New hook script pre-restart.d/10-x'));
  assert.equal(lines.find((l) => l.text.startsWith('Protection rule'))?.notable, true);
});

test('update settings: mode, skipped steps and locks', () => {
  const before = { exists: true, managed: { upgrade_mode: 'full', cache_clean: 'all', skip: ['snap-refresh'], locks: [{ package: 'libfoo', version: '1.0' }] } };
  const after = { exists: true, managed: { upgrade_mode: 'safe', cache_clean: 'all', skip: ['firmware'], locks: [] } };
  const lines = describeChange('settings', before, after);
  assert.deepEqual(
    lines.map((l) => l.text),
    ['Upgrade mode full → safe', 'Step firmware now skipped', 'Step snap-refresh runs again', 'libfoo unlocked'],
  );
  assert.equal(lines.at(-1)?.notable, true);
});

test('daemon: version, account and abilities', () => {
  const before = { version: '0.4.0', protocol: 1, account: { user: 'overseer' }, features: ['services/2'] };
  const after = { version: '0.5.0', protocol: 1, account: { user: 'svc' }, features: ['services/3', 'schedule'] };
  const lines = describeChange('daemon', before, after);
  assert.deepEqual(
    lines.map((l) => l.text),
    ['Daemon 0.4.0 → 0.5.0', 'Runs as overseer → svc', 'services/2 → services/3', 'New abilities: schedule'],
  );
  assert.equal(lines.find((l) => l.text.startsWith('services'))?.notable, false, 'an upgraded ability is not a loss');
  assert.deepEqual(describeChange('daemon', { version: '1', features: ['a', 'b'] }, { version: '1', features: ['a'] }).map((l) => l.text), ['Abilities gone: b']);
});

test('an unlisted detail still counts as a change, and only rules and settings can be put back', () => {
  assert.deepEqual(describeChange('daemon', { version: '1', protocol: 1 }, { version: '1', protocol: 2 }).map((l) => l.text), ['Daemon changed in a detail not listed here']);
  assert.equal(restorable('policy'), true);
  assert.equal(restorable('settings'), true);
  assert.equal(restorable('system'), false);
  assert.equal(restorable('daemon'), false);
});

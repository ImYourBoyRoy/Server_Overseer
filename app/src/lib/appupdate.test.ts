// The words and buttons for an update of this app. Neutral versions only.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { actions, headline, progressText, shouldAnnounce, updateChip } from './appupdate.ts';
import type { AppUpdateState, UpdatePhase } from './types.ts';

const state = (phase: UpdatePhase, over: Partial<AppUpdateState> = {}): AppUpdateState => ({
  configured: true,
  current_version: '0.2.0',
  install: { kind: 'app_image', self_update: true, detail: 'Updates replace this AppImage file in place.' },
  phase,
  release: { version: '0.3.0', notes: 'Notes.', published: 1_000, url: 'https://github.com/o/r/releases/tag/v0.3.0' },
  last_checked: 1_000,
  skipped: false,
  auto_check: true,
  just_updated: null,
  releases_url: 'https://github.com/o/r/releases',
  ...over,
});

test('the chip appears only when a person has something to do', () => {
  assert.equal(updateChip(null), null);
  assert.equal(updateChip(state({ kind: 'up_to_date' }, { release: null })), null);
  assert.equal(updateChip(state({ kind: 'idle' }, { release: null })), null);
  assert.deepEqual(updateChip(state({ kind: 'available' })), { text: 'Update 0.3.0 available', tone: 'info' });
  assert.equal(updateChip(state({ kind: 'available' }, { skipped: true })), null, 'a skipped version stays quiet');
  assert.equal(updateChip(state({ kind: 'downloading', received: 5, total: 10, percent: 50 }))?.text, 'Downloading 0.3.0 50%');
  assert.equal(updateChip(state({ kind: 'downloading', received: 5, total: null, percent: null }))?.text, 'Downloading 0.3.0…');
  assert.deepEqual(updateChip(state({ kind: 'ready' })), { text: 'Restart to update to 0.3.0', tone: 'ok' });
  assert.equal(updateChip(state({ kind: 'failed', message: 'x' }))?.tone, 'warn');
  assert.equal(updateChip(state({ kind: 'available' }, { configured: false })), null);
});

test('the headline says where things stand in plain words', () => {
  assert.match(headline(state({ kind: 'idle' }, { configured: false })), /not set up in this build/);
  assert.equal(headline(state({ kind: 'up_to_date' }, { release: null })), 'You are on the latest version (0.2.0).');
  assert.match(headline(state({ kind: 'available' })), /Version 0\.3\.0 is available\. You are on 0\.2\.0/);
  assert.match(headline(state({ kind: 'available' }, { skipped: true })), /you skipped it/);
  assert.match(headline(state({ kind: 'ready' })), /signature checked/);
  assert.equal(headline(state({ kind: 'failed', message: 'Could not reach GitHub.' })), 'Could not reach GitHub.');
});

test('buttons follow the phase and what this copy can do', () => {
  const none = { check: false, download: false, install: false, skip: false, open: false };
  assert.deepEqual(actions(state({ kind: 'available' })), { ...none, check: true, download: true, skip: true });
  assert.deepEqual(actions(state({ kind: 'ready' })), { ...none, install: true });
  assert.deepEqual(actions(state({ kind: 'checking' })), none);
  assert.deepEqual(actions(state({ kind: 'downloading', received: 1, total: 2, percent: 50 })), none);
  assert.deepEqual(actions(state({ kind: 'installing' })), none);
  assert.deepEqual(actions(state({ kind: 'up_to_date' }, { release: null })), { ...none, check: true });
  // A failed download can be retried, and a failed check just offers another check.
  assert.equal(actions(state({ kind: 'failed', message: 'x' })).download, true);
  assert.equal(actions(state({ kind: 'failed', message: 'x' }, { release: null })).download, false);
  // A package install cannot replace itself: it is sent to the release page instead of a download button.
  const pkg = state({ kind: 'available' }, { install: { kind: 'linux_package', self_update: false, detail: 'Package manager.' } });
  assert.deepEqual(actions(pkg), { ...none, check: true, skip: true, open: true });
  // Nothing is offered by a build without a key.
  assert.deepEqual(actions(state({ kind: 'available' }, { configured: false })), none);
});

test('progress text needs a download in progress', () => {
  const fmt = (n: number) => `${n}B`;
  assert.equal(progressText(state({ kind: 'downloading', received: 3, total: 12, percent: 25 }), fmt), '3B of 12B');
  assert.equal(progressText(state({ kind: 'downloading', received: 3, total: null, percent: null }), fmt), '3B');
  assert.equal(progressText(state({ kind: 'available' }), fmt), '');
});

test('a new version is announced once, and never when skipped or unconfigured', () => {
  assert.equal(shouldAnnounce(state({ kind: 'available' }), null), true);
  assert.equal(shouldAnnounce(state({ kind: 'available' }), '0.2.9'), true);
  assert.equal(shouldAnnounce(state({ kind: 'available' }), '0.3.0'), false);
  assert.equal(shouldAnnounce(state({ kind: 'available' }, { skipped: true }), null), false);
  assert.equal(shouldAnnounce(state({ kind: 'up_to_date' }, { release: null }), null), false);
  assert.equal(shouldAnnounce(state({ kind: 'available' }, { configured: false }), null), false);
});

import assert from 'node:assert/strict';
import { test } from 'node:test';
import { explain } from './explain.ts';

const stale = { kind: 'remote', code: 'stale', message: 'stale' } as const;

test('"changed since you looked" names what changed: restart advice, the rules, or something else', () => {
  assert.match(explain(stale), /restart advice/);
  assert.doesNotMatch(explain(stale, 'policy'), /restart/i, 'a rules save never talks about a restart');
  assert.match(explain(stale, 'policy'), /rules/);
  assert.match(explain(stale, 'other'), /nothing was done/);
});

test('other refusals read the same for every subject; a local failure keeps its own message', () => {
  assert.equal(explain({ kind: 'remote', code: 'busy', message: 'x' }, 'policy'), 'A job is already running on this host. Wait for it, or stop it.');
  assert.equal(explain({ kind: 'remote', code: 'refused', message: 'No.' }), 'No.');
  assert.equal(explain({ kind: 'unreachable', message: 'timed out' }), 'timed out');
});

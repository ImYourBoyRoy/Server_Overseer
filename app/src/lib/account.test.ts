import assert from 'node:assert/strict';
import { test } from 'node:test';
import { accountRemoval, accountText, validAccountName, parseNames, accessProblem, accountSwitchText } from './derive.ts';
import type { AccountInfo } from './types.ts';

const acct = (over: Partial<AccountInfo> = {}): AccountInfo => ({
  user: 'overseer',
  uid: 998,
  group: 'overseer',
  groups: ['overseer'],
  origin: 'created',
  allowed_users: ['alice'],
  allowed_groups: ['ops'],
  ...over,
});

test('the account line says who the daemon runs as, its groups, who made it and who may call it', () => {
  const t = accountText(acct())!;
  assert.equal(t.who, 'overseer (group overseer)');
  assert.match(t.origin, /Created by the Overseer installer/);
  assert.equal(t.access, 'alice, group ops (and root)');
  const e = accountText(acct({ user: 'svc-build', group: 'svc-build', groups: ['svc-build', 'docker'], origin: 'existing', allowed_users: [], allowed_groups: [] }))!;
  assert.equal(e.who, 'svc-build (group svc-build; also docker)');
  assert.match(e.origin, /existing account Overseer only runs as/);
  assert.equal(e.access, 'only root');
  assert.match(accountText(acct({ origin: 'unknown' }))!.origin, /not known who made it/);
  assert.equal(accountText(null), null);
  assert.equal(accountText(undefined), null, 'an older daemon reports no account');
});

test('only an account the installer created is ever offered for removal, in the words the person confirms', () => {
  const r = accountRemoval(acct());
  assert.equal(r.offer, true);
  assert.equal(r.sentence, 'Remove the overseer service account and the overseer group');
  for (const origin of ['existing', 'unknown'] as const) {
    const n = accountRemoval(acct({ origin, user: 'alice', group: 'alice' }));
    assert.equal(n.offer, false, origin);
    assert.equal(n.sentence, '');
    assert.match(n.why, /never removed/);
  }
  assert.equal(accountRemoval(null).offer, false);
});

test('account names follow the installer\'s rule and root is never one', () => {
  for (const ok of ['overseer', 'svc-overseer', '_svc', 'a.b', 'A1']) assert.ok(validAccountName(ok), ok);
  for (const bad of ['', 'root', '1abc', '-x', 'a b', 'a;b', 'x'.repeat(33), '$(id)']) assert.ok(!validAccountName(bad), bad);
});

test('typed names split on commas and spaces, keep their order and drop repeats', () => {
  assert.deepEqual(parseNames('alice, bob  ops,alice'), ['alice', 'bob', 'ops']);
  assert.deepEqual(parseNames('  '), []);
});

test('an access list that cannot be saved says why in a sentence', () => {
  assert.equal(accessProblem(['alice'], ['ops']), '');
  assert.match(accessProblem(['a;b'], []), /not a usable user or group name/);
  assert.match(accessProblem(Array.from({ length: 65 }, (_, i) => `u${i}`), []), /At most 64/);
});

test('the account switch says what is created and what is left alone', () => {
  const ex = accountSwitchText({ mode: 'existing', user: 'alice' }, acct());
  assert.match(ex.body, /already exists and is not changed\. Nothing is created/);
  const cr = accountSwitchText({ mode: 'create', name: 'svc-overseer' }, acct());
  assert.match(cr.body, /creates a system account svc-overseer and a group of the same name/);
  assert.match(cr.body, /overseer is left alone and is never removed/);
});

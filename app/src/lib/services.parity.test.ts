// The parity tests of docs/SERVICES_MANAGER.md section 12.3: the app, the CLI, the agent tools and the host read one
// table, so none of them can say something the others do not. Neutral names only.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import * as services from './services.ts';
import { ACTIONS, SERVICE_OPS } from './types.ts';
import type { ServiceAction, UnitFilter, UnitRow } from './types.ts';

const here = fileURLToPath(new URL('.', import.meta.url));
const golden = (name: string) => JSON.parse(readFileSync(new URL(`../../../crates/overseer-proto/tests/golden/${name}`, import.meta.url), 'utf8'));
const TABLE = services.TABLE;

test('1. every built capability has its app function, and every service* export is a row of the table', () => {
  const exported = Object.keys(services).filter((k) => /^service[A-Z]/.test(k));
  const apps = TABLE.capabilities.map((c) => c.app);
  for (const c of TABLE.capabilities) {
    if (c.built) assert.equal(typeof (services as Record<string, unknown>)[c.app], 'function', `${c.id} should export ${c.app}`);
    else assert.equal((services as Record<string, unknown>)[c.app], undefined, `${c.id} is planned (${c.phase}); ${c.app} must not exist yet`);
  }
  for (const name of exported) assert.ok(apps.includes(name), `${name} is exported but no capability row names it`);
  assert.ok(exported.length >= 10);
});

test('2. the operations and actions in the table are the ones the app types know', () => {
  for (const c of TABLE.capabilities) {
    if (c.built) assert.ok((SERVICE_OPS as readonly string[]).includes(c.op), `${c.id}: op ${c.op} is missing from SERVICE_OPS`);
    if (c.action) assert.ok(Object.hasOwn(ACTIONS, c.action), `${c.id}: action ${c.action} is missing from ACTIONS`);
  }
  assert.deepEqual(Object.keys(ACTIONS).sort(), TABLE.actions.map((a) => a.action).sort(), 'the nine wire actions are the same set');
  assert.deepEqual(services.ALL_ACTIONS, TABLE.actions.map((a) => a.action));
  for (const f of ['services/1', 'services/2', 'services/3']) assert.ok(TABLE.features.includes(f), `${f} is a feature of this build`);
  // A built control row builds the typed operation it names.
  for (const c of TABLE.capabilities.filter((x) => x.built && x.action)) {
    assert.deepEqual(services.buildOp('cups.service', c.action as ServiceAction), { op: c.op, unit: 'cups.service', action: c.action });
  }
});

test('3. refusals, renders and confirmations equal the Rust golden vectors; no typed phrase exists', () => {
  const g = golden('service_wording.json');
  assert.ok(g.refusals.length >= 20 && g.renders.length >= 4 && g.confirmations.length >= 3);
  assert.equal(g.phrases, undefined);
  assert.equal(Object.hasOwn(services, 'confirmPhrase'), false, 'services never ask for a typed phrase (owner, 2026-12-10)');
  assert.equal(Object.hasOwn(TABLE, 'confirm'), false);
  for (const r of g.refusals) assert.equal(services.renderRefusal(r.reason, r.params, r.override), r.text, `${r.reason} ${JSON.stringify(r.params)}`);
  for (const r of g.renders) assert.equal(services.render(r.template, r.params), r.text, r.template);
  for (const c of g.confirmations as { id: 'override_set' | 'override_remove'; unit: string; settings: string[][]; text: string }[]) {
    const settings = c.settings.map(([section, key, value]) => ({ section: section as 'Service', key, value }));
    assert.equal(services.confirmation(c.id, { unit: c.unit, settings: services.settingsWords(settings) }), c.text);
  }
});

test('3b. every action word in the table is what label, effect and done return', () => {
  for (const a of TABLE.actions) {
    assert.equal(services.label(a.action), a.label);
    assert.equal(services.effect(a.action), a.effect);
    assert.equal(services.doneWord(a.action), a.done);
    assert.equal(services.cliWord(a.action), a.cli);
  }
});

test('4. the filter gives the Rust answer on every golden case', () => {
  const g = golden('service_filter.json');
  const rows = g.rows as UnitRow[];
  assert.ok(g.cases.length >= 15);
  for (const c of g.cases as { name: string; filter: UnitFilter; expect: string[] }[]) {
    assert.deepEqual(
      rows.filter((r) => services.matchesUnit(c.filter, r)).map((r) => r.name),
      c.expect,
      c.name,
    );
  }
});

test('5. no protection table or effect map lives in the app outside the generated snapshot', () => {
  const files = readdirSync(here, { recursive: true, encoding: 'utf8' }).filter((f) => /\.(ts|svelte)$/.test(f) && !/\.test\.ts$/.test(f) && !f.startsWith('generated'));
  assert.ok(files.length > 20);
  const sentences = [...TABLE.reasons.map((r) => r.sentence), ...TABLE.actions.map((a) => a.effect)].filter((s) => s.length > 24);
  const hasProse = (text: string, s: string) => text.includes(s.replace(/{[a-z_]+}/g, '').trim()) && s.replace(/{[a-z_]+}/g, '').trim().length > 24;
  // Where a table sentence is also a different sentence of the app (derive.test.ts pins it): an origin line, not a refusal.
  const SAME_WORDS: Record<string, string[]> = { 'derive.ts': ['This is Server Overseer itself.'] };
  for (const f of files) {
    const text = readFileSync(new URL(f, new URL('.', import.meta.url)), 'utf8');
    for (const s of sentences.filter((x) => !(SAME_WORDS[f] ?? []).includes(x))) assert.ok(!hasProse(text, s), `${f} repeats a sentence of the table: ${s.slice(0, 50)}`);
    assert.ok(!/Record<ServiceAction,\s*string>/.test(text), `${f} keeps its own per-action word map`);
    assert.ok(!/\b(EFFECT|VERB)\b\s*[:=]/.test(text), `${f} keeps an EFFECT/VERB map`);
    assert.ok(!/(ssh|sshd|tailscaled|dbus|systemd-logind|systemd-journald)\.service['"`]/.test(text), `${f} names a protected unit: protection is the host's table`);
  }
});

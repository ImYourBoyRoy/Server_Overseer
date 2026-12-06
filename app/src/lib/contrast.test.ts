import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

// Reads the real token files, so a palette edit that breaks WCAG AA (4.5:1 text, 3:1 interface parts) fails here.
const css = (p: string) => readFileSync(new URL(`../styles/${p}`, import.meta.url), 'utf8');

type Palette = Record<string, string>;

function blocks(text: string): Palette[] {
  const out: Palette[] = [];
  // A palette block is a selector followed by `{ --name: #hex; ... }` with no nested braces.
  for (const m of text.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const vars: Palette = {};
    for (const v of m[2].matchAll(/--([a-z0-9-]+):\s*(#[0-9a-fA-F]{6})\s*;/g)) vars[v[1]] = v[2].toLowerCase();
    if (Object.keys(vars).length > 5) out.push(vars);
  }
  return out;
}

const channel = (c: number) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
function luminance(hex: string): number {
  const [r, g, b] = [1, 3, 5].map((i) => channel(parseInt(hex.slice(i, i + 2), 16) / 255));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
const ratio = (a: string, b: string) => {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
};

const light = blocks(css('tokens.css'))[0];
const darkBlocks = blocks(css('themes/dark.css'));

test('the dark theme is written twice (system preference and data-theme) and the two copies are identical', () => {
  assert.equal(darkBlocks.length, 2);
  assert.deepEqual(darkBlocks[0], darkBlocks[1]);
});

for (const [name, p] of [['light', light], ['dark', { ...light, ...darkBlocks[0] }]] as const) {
  test(`${name} palette: text and status colours reach 4.5:1 on every surface they sit on`, () => {
    const fails: string[] = [];
    const need = (fg: string, bg: string, min: number) => {
      const r = ratio(p[fg], p[bg]);
      if (r < min) fails.push(`${fg} on ${bg} is ${r.toFixed(2)} (needs ${min})`);
    };
    for (const bg of ['bg', 'surface', 'surface-2']) {
      need('text', bg, 4.5);
      need('muted', bg, 4.5);
      for (const tone of ['ok', 'restart', 'updates', 'down']) need(tone, bg, 4.5);
    }
    for (const tone of ['ok', 'restart', 'updates', 'down', 'loading']) need(tone, `${tone}-bg`, 4.5);
    need('muted', 'ok-bg', 4.5);
    need('accent-text', 'accent', 4.5);
    need('on-down', 'down', 4.5);
    need('on-warn', 'restart', 4.5);
    assert.deepEqual(fails, []);
  });

  test(`${name} palette: control borders and the accent reach 3:1 against what they sit on`, () => {
    const fails: string[] = [];
    for (const bg of ['bg', 'surface', 'surface-2']) {
      if (ratio(p['border-ctl'], p[bg]) < 3) fails.push(`border-ctl on ${bg} is ${ratio(p['border-ctl'], p[bg]).toFixed(2)}`);
    }
    if (ratio(p.accent, p.surface) < 3) fails.push('accent on surface');
    if (ratio(p.ok, p['surface-2']) < 3) fails.push('ok on surface-2 (gauge)');
    assert.deepEqual(fails, []);
  });
}

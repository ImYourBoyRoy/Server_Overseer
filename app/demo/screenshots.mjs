// Takes the README screenshots from the demo (fictional fleet) with headless Chrome over the DevTools protocol.
//   pnpm demo            (in one terminal)
//   node demo/screenshots.mjs [outdir]
// No dependencies: Node's global WebSocket and fetch talk to Chrome. Nothing here reads a real server.
import { spawn } from 'node:child_process';
import { mkdirSync, writeFileSync, mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const out = process.argv[2] ?? new URL('../../docs/img/', import.meta.url).pathname;
const base = process.env.DEMO_URL ?? 'http://localhost:5199/';
const chromeBin = process.env.CHROME ?? 'google-chrome';
mkdirSync(out, { recursive: true });

const profile = mkdtempSync(join(tmpdir(), 'overseer-shots-'));
const chrome = spawn(chromeBin, ['--headless=new', '--remote-debugging-port=9333', `--user-data-dir=${profile}`, '--no-first-run', '--hide-scrollbars', '--force-device-scale-factor=1', 'about:blank'], { stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let ws, id = 0; const waiting = new Map();
async function connect() {
  for (let i = 0; i < 50; i++) {
    try { const t = await (await fetch('http://127.0.0.1:9333/json')).json(); const page = t.find((x) => x.type === 'page'); if (page) { ws = new WebSocket(page.webSocketDebuggerUrl); await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; }); ws.onmessage = (m) => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d); }; return; } } catch {}
    await sleep(200);
  }
  throw new Error('Chrome did not start');
}
const cdp = (method, params = {}) => new Promise((res, rej) => { setTimeout(() => rej(new Error('timeout ' + method)), 20000); const i = ++id; waiting.set(i, (d) => (d.error ? rej(new Error(d.error.message)) : res(d.result))); ws.send(JSON.stringify({ id: i, method, params })); });
const js = async (expression) => { const r = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }); if (r.exceptionDetails) throw new Error(r.exceptionDetails.text + ' ' + (r.exceptionDetails.exception?.description ?? '')); return r.result.value; };
// Click the first visible element matching `sel` whose text starts with `text`.
const click = (sel, text) => js(`(() => { const e = [...document.querySelectorAll(${JSON.stringify(sel)})].find(x => x.offsetParent && x.textContent.replace(/^[^A-Za-z]+/, '').trim().startsWith(${JSON.stringify(text)})); if (!e) return false; e.click(); return true; })()`);
// The header button reads "Checking…" while any server is being read; wait (a few seconds at most) for it to settle.
async function idle() { for (let i = 0; i < 40; i++) { if (await js(`![...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Checking…')`)) return; await sleep(250); } console.warn('  (still checking)'); }
async function shot(name, { w = 1280, h = 800, scheme = 'dark', clip } = {}) {
  await idle();
  await cdp('Emulation.setDeviceMetricsOverride', { width: w, height: h, deviceScaleFactor: 1, mobile: false });
  await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }] });
  await sleep(700);
  const { data } = await cdp('Page.captureScreenshot', { format: 'png', ...(clip ? { clip: { ...clip, scale: 1 } } : {}) });
  writeFileSync(join(out, name), Buffer.from(data, 'base64')); console.log('wrote', name);
}
const go = async (fn) => { const ok = await fn(); if (!ok) console.warn('  (could not find the control)'); await sleep(900); };

try {
  await connect();
  await cdp('Page.enable'); await cdp('Runtime.enable');
  await cdp('Page.navigate', { url: base }); await sleep(3500);
  await shot('fleet-dark.png');
  await shot('fleet-light.png', { scheme: 'light' });
  await go(() => click('button', 'builder'));
  await shot('server-overview-dark.png', { h: 900 });
  for (const [tab, file] of [['Updates', 'server-updates'], ['Services', 'server-services'], ['Changes', 'server-changes']]) {
    await go(() => click('[role=tab]', tab));
    await shot(`${file}-dark.png`, { h: 900 });
  }
  await go(() => click('button', 'Fleet overview'));
  await go(() => click('button', 'Network tests'));
  await shot('network-tests-dark.png', { h: 900 });
  await go(() => click('button', 'Accounts'));
  await shot('accounts-dark.png', { h: 900 });
} finally { chrome.kill(); }

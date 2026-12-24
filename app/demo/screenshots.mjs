// Takes the README pictures from the demo (fictional fleet) with headless Chrome over the DevTools protocol:
// sharp stills (dark and light, 2x), a short animated tour, and the social-preview card.
//   pnpm demo            (in one terminal)
//   node demo/screenshots.mjs [outdir]
// Chrome is driven by Node's global WebSocket and fetch, so there is no npm dependency. If `ffmpeg` is on the PATH the stills
// are written as WebP and the tour as an optimised GIF; without it the stills are PNG and there is no tour. Nothing here reads a
// real server: every value comes from demo/mock-tauri.js and must stay fictional, because the pictures are published.
import { spawn, spawnSync } from 'node:child_process';
import { mkdirSync, writeFileSync, readFileSync, mkdtempSync, rmSync, existsSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const out = process.argv[2] ?? new URL('../../docs/img/', import.meta.url).pathname;
const base = process.env.DEMO_URL ?? 'http://localhost:5199/';
const chromeBin = process.env.CHROME ?? 'google-chrome';
const iconPath = new URL('../src-tauri/icons/128x128@2x.png', import.meta.url).pathname;
mkdirSync(out, { recursive: true });

// The pictures are shown about 830 px wide in the README, so the window is captured near that width: the interface text then
// stays readable instead of being shrunk to a third of its size. Stills are 2x for sharpness.
const W = 1280;
const H = 720;
const HAS_FFMPEG = spawnSync('ffmpeg', ['-version'], { stdio: 'ignore' }).status === 0;
const work = mkdtempSync(join(tmpdir(), 'overseer-shots-'));
const profile = join(work, 'profile');
mkdirSync(join(work, 'raw'));
mkdirSync(join(work, 'tour'));

const chrome = spawn(chromeBin, ['--headless=new', '--remote-debugging-port=9333', `--user-data-dir=${profile}`, '--no-first-run', '--hide-scrollbars', 'about:blank'], { stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let ws, id = 0;
const waiting = new Map();
async function connect() {
  for (let i = 0; i < 50; i++) {
    try {
      const t = await (await fetch('http://127.0.0.1:9333/json')).json();
      const page = t.find((x) => x.type === 'page');
      if (page) {
        ws = new WebSocket(page.webSocketDebuggerUrl);
        await new Promise((r, j) => { ws.onopen = r; ws.onerror = j; });
        ws.onmessage = (m) => { const d = JSON.parse(m.data); waiting.get(d.id)?.(d); };
        return;
      }
    } catch {}
    await sleep(200);
  }
  throw new Error('Chrome did not start');
}
const cdp = (method, params = {}) => new Promise((res, rej) => {
  const t = setTimeout(() => rej(new Error('timeout ' + method)), 20000);
  const i = ++id;
  waiting.set(i, (d) => { clearTimeout(t); d.error ? rej(new Error(d.error.message)) : res(d.result); });
  ws.send(JSON.stringify({ id: i, method, params }));
});
const js = async (expression) => {
  const r = await cdp('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.text + ' ' + (r.exceptionDetails.exception?.description ?? ''));
  return r.result.value;
};
// The first visible element matching `sel` whose text starts with `text` (a leading icon is ignored).
const find = (sel, text) => `[...document.querySelectorAll(${JSON.stringify(sel)})].find(x => x.offsetParent && x.textContent.replace(/^[^A-Za-z]+/, '').trim().startsWith(${JSON.stringify(text)}))`;
const click = (sel, text) => js(`(() => { const e = ${find(sel, text)}; if (!e) return false; e.click(); return true; })()`);
// A white ring where the pointer is, so the animated tour shows what was pressed. Added to the page only while photographing.
const pointAt = (sel, text) => js(`(() => { const e = ${find(sel, text)}; if (!e) return false; const r = e.getBoundingClientRect();
  let c = document.getElementById('shot-pointer');
  if (!c) { c = document.createElement('div'); c.id = 'shot-pointer'; c.style.cssText = 'position:fixed;z-index:99999;width:26px;height:26px;border-radius:50%;background:rgba(255,255,255,.28);border:2px solid #fff;box-shadow:0 0 0 3px rgba(0,0,0,.4);pointer-events:none'; document.body.appendChild(c); }
  c.style.left = (r.left + r.width / 2 - 13) + 'px'; c.style.top = (r.top + Math.min(r.height / 2, 24) - 13) + 'px'; return true; })()`);
const unpoint = () => js(`document.getElementById('shot-pointer')?.remove()`);
// The header button reads "Checking…" while any server is being read; wait (a few seconds at most) for it to settle.
async function idle() {
  for (let i = 0; i < 40; i++) {
    if (await js(`![...document.querySelectorAll('button')].some(b => b.textContent.trim() === 'Checking…')`)) return;
    await sleep(250);
  }
  console.warn('  (still checking)');
}
async function capture({ h = H, scheme = 'dark', dsf = 2, clip } = {}) {
  await idle();
  await cdp('Emulation.setDeviceMetricsOverride', { width: W, height: h, deviceScaleFactor: dsf, mobile: false });
  await cdp('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: scheme }] });
  await sleep(700);
  const { data } = await cdp('Page.captureScreenshot', { format: 'png', ...(clip ? { clip: { ...clip, scale: 1 } } : {}) });
  return Buffer.from(data, 'base64');
}
function writeStill(name, png) {
  const raw = join(work, 'raw', `${name}.png`);
  writeFileSync(raw, png);
  if (HAS_FFMPEG) {
    const r = spawnSync('ffmpeg', ['-y', '-loglevel', 'error', '-i', raw, '-c:v', 'libwebp', '-quality', '90', '-compression_level', '6', join(out, `${name}.webp`)]);
    if (r.status !== 0) throw new Error('ffmpeg failed for ' + name);
    console.log('wrote', `${name}.webp`);
  } else {
    writeFileSync(join(out, `${name}.png`), png);
    console.log('wrote', `${name}.png`);
  }
}
// One page state, photographed in the dark and the light theme.
async function pair(name, opts = {}) {
  for (const scheme of ['dark', 'light']) writeStill(`${name}-${scheme}`, await capture({ ...opts, scheme }));
}
const go = async (fn) => { const ok = await fn(); if (!ok) console.warn('  (could not find the control)'); await sleep(900); };

// ---- the animated tour: one frame per step, dark, 1x -----------------------------------------------------
const frames = [];
async function frame(secs = 2.4, opts = {}) {
  const f = join(work, 'tour', `f${String(frames.length).padStart(2, '0')}.png`);
  writeFileSync(f, await capture({ dsf: 1, scheme: 'dark', ...opts }));
  frames.push([f, secs]);
}
async function step(sel, text, secs, opts) {
  await pointAt(sel, text);
  await go(() => click(sel, text));
  await pointAt(sel, text);
  await frame(secs, opts);
}

try {
  await connect();
  await cdp('Page.enable');
  await cdp('Runtime.enable');
  await cdp('Page.navigate', { url: base });
  await sleep(3500);

  // stills
  await pair('fleet');
  await go(() => click('button', 'builder'));
  await pair('server-overview', { h: 800 });
  for (const [tab, file] of [['Updates', 'server-updates'], ['Services', 'server-services'], ['Changes', 'server-changes']]) {
    await go(() => click('[role=tab]', tab));
    // The service list opens on its "Failed" filter when something has failed; show every unit instead.
    if (tab === 'Services') await go(() => click('button', 'All'));
    await pair(file, { h: 800 });
  }
  await go(() => click('button', 'Fleet overview'));
  await go(() => click('button', 'Network tests'));
  await pair('network-tests', { h: 800 });
  await go(() => click('button', 'Accounts'));
  await pair('accounts', { h: 800 });

  // the update dialog (an offered update is played by `?update`), cropped to the dialog with some of the app around it
  await cdp('Page.navigate', { url: `${base}?update` });
  await sleep(3500);
  await idle();
  await go(() => click('button', 'Update 0.3.0 available'));
  const r = await js(`(() => { const r = document.querySelector('dialog[open]')?.getBoundingClientRect(); return r ? { x: r.x, y: r.y, w: r.width, h: r.height } : null; })()`);
  if (!r) throw new Error('the update dialog did not open');
  const pad = 36;
  const clip = { x: Math.max(0, r.x - pad), y: Math.max(0, r.y - pad), width: r.w + pad * 2, height: r.h + pad * 2 };
  for (const scheme of ['dark', 'light']) writeStill(`update-dialog-${scheme}`, await capture({ scheme, h: 800, clip }));

  // the tour
  if (HAS_FFMPEG) {
    await cdp('Page.navigate', { url: base });
    await sleep(3500);
    await frame(2.6);                                              // fleet overview
    await step('button', 'builder', 2.4, { h: 740 });              // one server
    await step('[role=tab]', 'Updates', 2.6, { h: 740 });
    await step('[role=tab]', 'Services', 1.0, { h: 740 });
    await step('button', 'All', 2.6, { h: 740 });                  // every unit, not just the failed one
    await step('[role=tab]', 'Changes', 2.4, { h: 740 });
    await step('button', 'Fleet overview', 1.2, { h: 740 });
    await step('button', 'Network tests', 2.6, { h: 740 });
    await unpoint();
    await cdp('Page.navigate', { url: `${base}?update` });         // ends on the updater
    await sleep(3500);
    await idle();
    await step('button', 'Update 0.3.0 available', 3.2, { h: 740 });
    const list = frames.map(([f, s]) => `file '${f}'\nduration ${s}`).join('\n') + `\nfile '${frames.at(-1)[0]}'\n`;
    writeFileSync(join(work, 'tour.txt'), list);
    const g = spawnSync('ffmpeg', ['-y', '-loglevel', 'error', '-f', 'concat', '-safe', '0', '-i', join(work, 'tour.txt'), '-vf', 'scale=920:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=96:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle', '-loop', '0', join(out, 'tour.gif')]);
    if (g.status !== 0) throw new Error('ffmpeg could not build the tour');
    console.log('wrote tour.gif');
  }

  // the social-preview card (1280x640): upload it in the repository's Settings > Social preview
  const b64 = (p) => readFileSync(p).toString('base64');
  const shotB64 = readFileSync(join(work, 'raw', 'fleet-dark.png')).toString('base64');
  const html = `<!doctype html><meta charset=utf-8><style>
    html,body{margin:0;width:1280px;height:640px;overflow:hidden;font-family:system-ui,"Segoe UI",Roboto,sans-serif;color:#e8eef7}
    body{background:radial-gradient(1000px 520px at 15% 0%,#1d2a44 0%,#0f1522 60%,#0b0f18 100%);position:relative}
    .t{position:absolute;left:72px;top:92px;width:520px}
    .t img{width:96px;height:96px;border-radius:22px;display:block;box-shadow:0 8px 30px rgba(0,0,0,.45)}
    h1{font-size:64px;line-height:1.05;margin:26px 0 14px;letter-spacing:-.5px}
    p{font-size:27px;line-height:1.35;margin:0;color:#aab8cf}
    .tags{margin-top:26px;font-size:20px;color:#7fb0ff;letter-spacing:.3px}
    .s{position:absolute;left:575px;top:92px;width:640px;border-radius:14px;overflow:hidden;box-shadow:0 22px 60px rgba(0,0,0,.6);border:1px solid #2a3550;transform:rotate(-1.6deg)}
    .s img{width:640px;display:block}
  </style>
  <div class=t><img src="data:image/png;base64,${b64(iconPath)}"><h1>Server Overseer</h1>
  <p>Keep a fleet of Linux servers updated, restarted safely and under control.</p><div class=tags>Rust · Tauri · SSH · MCP</div></div>
  <div class=s><img src="data:image/png;base64,${shotB64}"></div>`;
  await cdp('Page.navigate', { url: 'about:blank' });
  await cdp('Page.navigate', { url: 'data:text/html;base64,' + Buffer.from(html).toString('base64') });
  await sleep(1200);
  await cdp('Emulation.setDeviceMetricsOverride', { width: 1280, height: 640, deviceScaleFactor: 1, mobile: false });
  const { data } = await cdp('Page.captureScreenshot', { format: 'png' });
  writeFileSync(join(out, 'social-preview.png'), Buffer.from(data, 'base64'));
  console.log('wrote social-preview.png');
} finally {
  chrome.kill();
  await sleep(300);
  if (existsSync(work)) rmSync(work, { recursive: true, force: true });
}

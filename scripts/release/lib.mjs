// scripts/release/lib.mjs
// Pure helpers behind the updater-manifest scripts (plain Node, no dependencies). The CLIs next to this file call
// them; scripts/release/lib.test.mjs covers them (`node --test scripts/release`).

/** The platforms this project ships a signed, self-updating build for. */
export const PLATFORMS = ['linux-x86_64', 'darwin-x86_64', 'darwin-aarch64', 'windows-x86_64'];

/** The version recorded in a minisign signature's trusted comment (`version:1.2.3`), or null. */
export function signedVersion(signatureB64) {
  try {
    const text = Buffer.from(signatureB64.trim(), 'base64').toString('utf8');
    return /^trusted comment:.*\bversion:([^\s\t]+)/m.exec(text)?.[1] ?? null;
  } catch {
    return null;
  }
}

/**
 * Checks a Tauri updater manifest (latest.json) before anyone can download it: right version, a signed build for
 * every platform we ship, https download links that belong to this release, and signatures bound to that version.
 * `assets` (file names attached to the release) is optional.
 */
export function manifestProblems(manifest, { version, repo, tag, assets }) {
  const problems = [];
  if (manifest.version?.replace(/^v/, '') !== version) problems.push(`manifest version is ${manifest.version}, expected ${version}`);
  if (!manifest.notes?.trim()) problems.push('manifest has no release notes');
  const platforms = manifest.platforms ?? {};
  const prefix = `https://github.com/${repo}/releases/download/${tag}/`;
  for (const key of PLATFORMS) {
    const entry = platforms[key];
    if (!entry) {
      problems.push(`missing platform ${key}`);
      continue;
    }
    if (!entry.url?.startsWith(prefix)) problems.push(`${key}: url must start with ${prefix} (got ${entry.url})`);
    else if (assets && !assets.includes(decodeURIComponent(entry.url.slice(prefix.length)))) problems.push(`${key}: ${entry.url} is not an asset of the release`);
    const bound = entry.signature ? signedVersion(entry.signature) : null;
    if (!entry.signature) problems.push(`${key}: no signature`);
    else if (bound !== version) problems.push(`${key}: signature is bound to ${bound ?? 'no version'}, expected ${version}`);
  }
  return problems;
}

/**
 * tauri-action fills a draft release's manifest with GitHub API links (`api.github.com/repos/.../releases/assets/<id>`),
 * which an installed app cannot download. This rewrites each such link to the public download URL of the same asset,
 * matching by asset id. `assets` is `[{ apiUrl, name }]` as printed by `gh release view --json assets`. Links already
 * under this release's download prefix are kept. Returns the new manifest and any links it could not map; the input
 * is not modified.
 */
export function finalizeManifest(manifest, assets, { repo, tag }) {
  const prefix = `https://github.com/${repo}/releases/download/${tag}/`;
  const nameById = new Map();
  for (const a of assets) {
    const id = /\/assets\/(\d+)$/.exec(a.apiUrl ?? '')?.[1];
    if (id) nameById.set(id, a.name);
  }
  const out = structuredClone(manifest);
  const problems = [];
  for (const [key, entry] of Object.entries(out.platforms ?? {})) {
    if (!entry.url || entry.url.startsWith(prefix)) continue;
    const id = /\/releases\/assets\/(\d+)(?:$|\?)/.exec(entry.url)?.[1];
    const name = id ? nameById.get(id) : undefined;
    if (!name) problems.push(`${key}: cannot map ${entry.url} to an asset of this release`);
    else entry.url = prefix + encodeURIComponent(name);
  }
  return { manifest: out, problems };
}

/** The public updater key in a tauri.updater.conf.json text, or '' when none has been set yet. */
export function updaterPubkey(confText) {
  const v = JSON.parse(confText)?.plugins?.updater?.pubkey;
  return typeof v === 'string' ? v.trim() : '';
}

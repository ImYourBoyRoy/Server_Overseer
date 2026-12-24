#!/usr/bin/env node
// scripts/release/finalize-manifest.mjs <latest.json> --assets assets.json --tag vX.Y.Z --repo owner/name
// Rewrites the draft release's latest.json in place so every platform links to the public download
// URL of its asset (see lib.mjs finalizeManifest). assets.json is `gh release view --json assets`
// output, either the whole object or just its `assets` array. With `--changelog CHANGELOG.md` it also fills in the release notes
// (which tauri-action leaves empty for a draft) from that version's changelog section.

import { readFileSync, writeFileSync } from 'node:fs';
import { finalizeManifest, withNotes } from './lib.mjs';

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i > -1 ? args[i + 1] : undefined;
};
const file = args.find((a) => !a.startsWith('--') && a !== opt('--tag') && a !== opt('--repo') && a !== opt('--assets') && a !== opt('--changelog'));
const tag = opt('--tag');
const repo = opt('--repo');
const assetsFile = opt('--assets');
if (!file || !tag || !repo || !assetsFile) {
  console.error('usage: finalize-manifest.mjs <latest.json> --assets assets.json --tag vX.Y.Z --repo owner/name');
  process.exit(2);
}
const listed = JSON.parse(readFileSync(assetsFile, 'utf8'));
const assets = Array.isArray(listed) ? listed : listed.assets;
const changelogFile = opt('--changelog');
const start = JSON.parse(readFileSync(file, 'utf8'));
const { manifest: linked, problems } = finalizeManifest(start, assets, { repo, tag });
const manifest = changelogFile ? withNotes(linked, readFileSync(changelogFile, 'utf8')) : linked;
if (problems.length) {
  console.error(`finalize-manifest: ${problems.length} problem(s)\n  ${problems.join('\n  ')}`);
  process.exit(1);
}
writeFileSync(file, `${JSON.stringify(manifest, null, 2)}\n`);
console.log(`finalize-manifest: ${Object.keys(manifest.platforms).length} platform links point at public downloads`);

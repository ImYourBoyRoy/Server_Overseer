#!/usr/bin/env node
// scripts/release/check-manifest.mjs <latest.json> --tag vX.Y.Z --repo owner/name [--assets assets.txt]
// Verifies the updater manifest of a release before it is published (see lib.mjs manifestProblems).

import { readFileSync } from 'node:fs';
import { manifestProblems } from './lib.mjs';

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i > -1 ? args[i + 1] : undefined;
};
const file = args.find((a) => !a.startsWith('--') && a !== opt('--tag') && a !== opt('--repo') && a !== opt('--assets'));
const tag = opt('--tag');
const repo = opt('--repo');
if (!file || !tag || !repo) {
  console.error('usage: check-manifest.mjs <latest.json> --tag vX.Y.Z --repo owner/name [--assets assets.txt]');
  process.exit(2);
}
const assetsFile = opt('--assets');
const assets = assetsFile ? readFileSync(assetsFile, 'utf8').split('\n').map((l) => l.trim()).filter(Boolean) : undefined;
const manifest = JSON.parse(readFileSync(file, 'utf8'));
const problems = manifestProblems(manifest, { version: tag.replace(/^v/, ''), repo, tag, assets });
if (problems.length) {
  console.error(`check-manifest: ${problems.length} problem(s)\n  ${problems.join('\n  ')}`);
  process.exit(1);
}
console.log(`check-manifest: ok (${Object.keys(manifest.platforms).length} platforms, version ${manifest.version})`);

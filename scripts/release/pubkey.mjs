#!/usr/bin/env node
// scripts/release/pubkey.mjs <tauri.updater.conf.json>
// Prints "true" when the updater config carries a public key (so signed update packages can be built), else "false".
import { readFileSync } from 'node:fs';
import { updaterPubkey } from './lib.mjs';

const file = process.argv[2];
if (!file) {
  console.error('usage: pubkey.mjs <tauri.updater.conf.json>');
  process.exit(2);
}
console.log(updaterPubkey(readFileSync(file, 'utf8')) ? 'true' : 'false');

// `pnpm demo`: the real UI in a browser with a fictional fleet (no servers, no Tauri). Nothing leaves this machine.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';


export default defineConfig({
  root: fileURLToPath(new URL('..', import.meta.url)),
  plugins: [svelte(), { name: 'demo-backend', transformIndexHtml: () => [{ tag: 'script', children: readFileSync(new URL('./mock-tauri.js', import.meta.url), 'utf8'), injectTo: 'head-prepend' }] }],
  server: { port: 5199, strictPort: true },
});

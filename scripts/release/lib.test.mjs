// scripts/release/lib.test.mjs  (node --test scripts/release)
import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { PLATFORMS, extractNotes, finalizeManifest, withNotes, manifestProblems, signedVersion, updaterPubkey } from './lib.mjs';

const sig = (version) => Buffer.from(`untrusted comment: signature from tauri secret key\nRUQ...\ntrusted comment: timestamp:1\tfile:app.AppImage\tversion:${version}\nabc==\n`).toString('base64');
const repo = 'owner/name';
const tag = 'v0.3.0';
const prefix = `https://github.com/${repo}/releases/download/${tag}/`;
const good = () => ({
  version: '0.3.0',
  notes: 'Notes.',
  platforms: Object.fromEntries(PLATFORMS.map((p) => [p, { url: `${prefix}app-${p}.bin`, signature: sig('0.3.0') }])),
});

describe('signed version', () => {
  it('reads the version bound into a signature', () => {
    assert.equal(signedVersion(sig('1.2.3')), '1.2.3');
    assert.equal(signedVersion(Buffer.from('no comment here').toString('base64')), null);
    assert.equal(signedVersion('%%%not base64%%%'), null);
  });
});

describe('manifest checks', () => {
  const run = (m, extra = {}) => manifestProblems(m, { version: '0.3.0', repo, tag, ...extra });
  it('accepts a complete manifest', () => assert.deepEqual(run(good()), []));
  it('requires every shipped platform', () => {
    const m = good();
    delete m.platforms['darwin-aarch64'];
    assert.deepEqual(run(m), ['missing platform darwin-aarch64']);
  });
  it('rejects the wrong version, missing notes and unsigned entries', () => {
    const m = good();
    m.version = '0.2.9';
    m.notes = ' ';
    delete m.platforms['linux-x86_64'].signature;
    const p = run(m);
    assert.match(p.join('\n'), /manifest version is 0.2.9/);
    assert.match(p.join('\n'), /no release notes/);
    assert.match(p.join('\n'), /linux-x86_64: no signature/);
  });
  it('rejects a signature made for another version (a downgrade)', () => {
    const m = good();
    m.platforms['windows-x86_64'].signature = sig('0.1.0');
    assert.match(run(m)[0], /bound to 0.1.0, expected 0.3.0/);
  });
  it('rejects links that leave this release, and links to files that are not attached', () => {
    const m = good();
    m.platforms['darwin-x86_64'].url = 'https://example.invalid/x';
    assert.match(run(m)[0], /darwin-x86_64: url must start with/);
    const n = good();
    assert.match(run(n, { assets: ['something-else'] })[0], /is not an asset of the release/);
    assert.deepEqual(run(n, { assets: PLATFORMS.map((p) => `app-${p}.bin`) }), []);
  });
});

describe('finalizing a draft manifest', () => {
  it('turns API links into public download links by asset id', () => {
    const m = good();
    m.platforms['linux-x86_64'].url = 'https://api.github.com/repos/owner/name/releases/assets/42';
    const { manifest, problems } = finalizeManifest(m, [{ apiUrl: 'https://api.github.com/repos/owner/name/releases/assets/42', name: 'Server Overseer.AppImage' }], { repo, tag });
    assert.deepEqual(problems, []);
    assert.equal(manifest.platforms['linux-x86_64'].url, `${prefix}Server%20Overseer.AppImage`);
    assert.equal(m.platforms['linux-x86_64'].url.startsWith('https://api.github.com'), true, 'the input is not modified');
  });
  it('reports a link it cannot map', () => {
    const m = good();
    m.platforms['linux-x86_64'].url = 'https://api.github.com/repos/owner/name/releases/assets/7';
    assert.match(finalizeManifest(m, [], { repo, tag }).problems[0], /cannot map/);
  });
});

describe('updater key', () => {
  it('is empty until the owner sets one', () => {
    assert.equal(updaterPubkey('{"plugins":{"updater":{"pubkey":""}}}'), '');
    assert.equal(updaterPubkey('{}'), '');
    assert.equal(updaterPubkey('{"plugins":{"updater":{"pubkey":" abc "}}}'), 'abc');
  });
});

describe('release notes from the changelog', () => {
  const log = '# Changelog\n\n## [Unreleased]\n\nNothing.\n\n## [0.3.0] - 2026-12-30\n\n### Added\n\n- A thing\n\n## [0.2.0] - 2026-12-24\n\nFirst.\n';
  it('extracts one version section', () => {
    assert.equal(extractNotes(log, '0.3.0'), '### Added\n\n- A thing');
    assert.equal(extractNotes(log, '0.2.0'), 'First.');
    assert.equal(extractNotes(log, '9.9.9'), null);
    assert.equal(extractNotes('## [1.0.0]\n\n## [0.9.0]\nx', '1.0.0'), null, 'an empty section is no notes');
  });
  it('fills empty manifest notes, never overwrites existing ones', () => {
    assert.equal(withNotes({ version: '0.2.0', notes: '' }, log).notes, 'First.');
    assert.equal(withNotes({ version: 'v0.2.0' }, log).notes, 'First.');
    assert.equal(withNotes({ version: '0.2.0', notes: 'Mine.' }, log).notes, 'Mine.');
    assert.equal(withNotes({ version: '0.1.0', notes: '' }, log).notes, '', 'no section: stays empty so the manifest check fails');
  });
});

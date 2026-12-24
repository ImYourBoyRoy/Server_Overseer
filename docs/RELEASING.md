# Releasing and in-app updates

How a release is made, and how installed copies of the desktop app find and install the next one. (The daemon on each
server is **not** updated this way: the app installs the daemon bundle it carries, and the Fleet overview shows which
servers run an older one.)

## How an update reaches a user

1. A `v*` tag runs [`release.yml`](../.github/workflows/release.yml). It builds the installers and attaches them to a **draft
   pre-release**.
2. If signing is set up (below), the same run also makes a **signed update package** per platform and a `latest.json`
   manifest. A last job rewrites the manifest's links to public download URLs and fails the run, while the release is still a
   draft, if anything is missing or wrong (`scripts/release/`, tested by `node --test scripts/release`).
3. You publish the release, **clearing "pre-release"**. GitHub's `releases/latest` never points at a pre-release, so an
   installed app is offered nothing until a release is promoted. That is the switch that rolls an update out.
4. An installed app looks at `https://github.com/ImYourBoyRoy/Server_Overseer/releases/latest/download/latest.json` about
   twice a day (and on **Check for updates**). It never downloads or installs without a click. It downloads, checks the
   signature against the public key built into the app, then installs and restarts.

Trust: the manifest is not signed, the packages are. Each package's signature names the version it was made for
(`requireSignedVersion`), so an attacker who can edit the manifest still cannot push an older, validly signed build. A package that
fails its signature check is never installed.

## What can update itself

| Install | Updates itself? |
|---|---|
| Linux `.AppImage` | yes, the file is replaced in place |
| macOS `.app` in Applications | yes, the bundle is replaced |
| Windows (`.msi` or `.exe`) | yes, the installer runs passively for the current user, then the app reopens |
| Linux `.deb` / `.rpm` | only if the release has a package for it (then after a system administrator prompt); otherwise the app opens the release page |
| macOS app run from a disk image, a debug build, a bare binary | no; the dialog says why |

## The signing key (set up 2026-12-24)

The signing key is **the owner's**. It lives outside this repository, at `~/.tauri/server-overseer-updater.key` on the owner's
computer (one key per app, like the owner's other apps; no password), and as the repository secret `TAURI_SIGNING_PRIVATE_KEY`.
Its public half is `plugins.updater.pubkey` in `app/src-tauri/tauri.updater.conf.json`. GitHub cannot show a secret again, so
**back the key file up in your own vault**: if it is lost, installed copies can never be updated again (they trust only that
key) and users would have to install a new version by hand once. To replace it: `cargo tauri signer generate -w <file>`, put the
new public key in the config, update the secret with `gh secret set TAURI_SIGNING_PRIVATE_KEY < <file>`, and note that copies
built with the old key cannot update to a build signed with the new one.

An installed app fetches `latest.json` without credentials, so the repository (or at least its releases) must be public.

If the secret or the public key is ever missing, `release.yml` builds exactly as before: unsigned installers, no updater, and the
app shows "Updates are not set up in this build". Local and CI test builds never have a key.

## Making a release

1. Raise the version in `Cargo.toml` (workspace), `app/src-tauri/Cargo.toml`, `app/src-tauri/tauri.conf.json` and `app/package.json`
   (the workflow refuses a tag that does not match). Add a `## [x.y.z] - date` section to `CHANGELOG.md`: it becomes the release notes shown in the update dialog, and the manifest check fails the run (while the release is still a draft) if the section is missing.
2. `git tag v0.3.0 && git push origin v0.3.0`. Watch the run; the **updater manifest** job must pass.
3. Open the draft release, check the assets (installers, `.sig` files, `latest.json`), edit the notes, then publish with **pre-release
   cleared** to roll it out, or keep it a pre-release to test the installers without offering it to anyone.

## Trying the flow without a release

A debug build of the app can read a local manifest: `OVERSEER_UPDATE_URL=http://127.0.0.1:8000/latest.json cargo tauri dev`. A debug
build never replaces itself (it reports "development build"), so this exercises the check and the dialog, not the install. The
Rust tests (`cargo test --lib app_update`) run the real check, download and signature verification against a local manifest with a
throwaway key, and a tampered package; the install step, which replaces the running program, is not run by any test, and only a signed
release on each operating system proves it.

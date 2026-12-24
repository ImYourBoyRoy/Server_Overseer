# ./docs/BUILD.md
# Building and cross-compiling Server Overseer

Evidence from the build spike (`spike/`, run 2026-11-28 on the Linux laptop, re-run the same day on the
latest stable toolchain, see "Versions"). The spike is a small
workspace with the things most likely to break a cross build: a shared core crate (Ed25519 signing, JSON,
and a TLS provider using `ring`, which compiles C and assembly per target), a CLI, and a minimal Tauri 2
app that calls the core. It proves the **toolchain**, not the product.

## Strategy

| Piece | Where it runs | How it is built |
|---|---|---|
| `overseerd`, `overseer-exec`, `overseer` CLI/MCP for **servers** (Linux) | Servers | **Cross-compile** from the laptop to static `musl` binaries (x86_64 and arm64) with `cargo-zigbuild` |
| `overseer` CLI/MCP for **desktops** (Windows, macOS) | Desktops | Cross-compile for a quick check; **release builds on the native OS** (Windows guest, macOS guest) |
| **GUI app**, desktop (Tauri 2) | Linux, Windows, macOS | **Native build on each OS**; Tauri's own guidance and PeriWire's CI do the same |
| **GUI app**, Android | Phones, tablets | Built on the Linux laptop (Android SDK and NDK), no emulator needed for the build |
| **GUI app**, iOS | iPhone, iPad | **macOS guest only** (Xcode); cannot be built on Linux |

Rule of thumb: **cross-compile headless Rust; build GUI apps natively per OS.** Apple targets are never
built on Linux.

## Results

| Target | Artifact | Built with | Verified how |
|---|---|---|---|
| x86_64 Linux, glibc | CLI | `cargo build --release` | ran: `envelope=true tls=true` |
| x86_64 Linux, **musl** | CLI, static, 846 KB | `cargo zigbuild` | ran locally; `ldd`: not a dynamic executable |
| aarch64 Linux, **musl** | CLI, static, 674 KB | `cargo zigbuild` | `file`: ELF aarch64, statically linked (not run: no `qemu-user`) |
| x86_64 Windows (gnu) | CLI `.exe`, 833 KB | `cargo zigbuild` | **ran under Wine**: `windows-x86_64 envelope=true tls=true` |
| aarch64 macOS | CLI, 634 KB | `cargo zigbuild` | linked only; not run (needs a Mac) |
| x86_64 macOS | CLI, 777 KB | `cargo zigbuild` | linked only; not run (needs a Mac) |
| Android arm64, x86_64, armv7 (API 21) | core `.so`, includes `ring` | `cargo ndk` (NDK r30) | `file`: ELF for Android 21, built by NDK r30 (all three ABIs) |
| Linux desktop | Tauri app, 12 MB, no bundle | `cargo tauri build --no-bundle` | **launched** on a Wayland GNOME desktop; the window shows `linux-x86_64 envelope=true tls=true` (owner-confirmed), so the Rust core answers through Tauri's IPC. A first build on the previous crate versions showed an unexplained error window and was overwritten before I could inspect it; the rebuild on the latest stack worked, and its verbose log has no errors |
| Android | Tauri debug APK, 151 MB (debug symbols), arm64-v8a | `cargo tauri android build --debug --apk --target aarch64` | built in about 6 minutes on JDK 26, Gradle 9.9.3, AGP 9.5.3, Kotlin 2.4.21, NDK r30; `aapt2`: package `com.imyourboyroy.overseer_spike.debug`, targetSdk 37 (installed on a device: not tested) |
| Windows desktop GUI, macOS GUI | Tauri app | GitHub-hosted runners (`windows-latest`, `macos-latest`) | **built, linted and unit-tested in CI (2026-12-24)**; never run by hand |
| iOS | Tauri app | macOS guest | **not tested yet** |

What the results mean:

- The hard dependency (`ring`) cross-compiles to every target, so the planned mTLS stack is not a build
  risk. A pure-Rust crypto stack is not required.
- Wine runs the Windows CLI, which is a useful smoke test and **not** a Windows test: run the real
  checks on the `win-guest` guest.
- The macOS binaries link because the spike uses no Apple frameworks. Anything that uses the Keychain
  or Secure Enclave needs the Apple SDK and therefore the macOS guest.

## Versions (latest stable, 2026-11-28)

The policy is the latest **stable** release of everything; pre-releases are not used.

| Component | Version | Note |
|---|---|---|
| Rust | 1.100.1 | edition 2024, `rust-version = "1.100"` |
| `ed25519-dalek` / `sha2` | 3.0.0 / 0.11.2 | newest majors compile unchanged |
| `rustls` / `ring` | 0.23.46 / 0.17.14 | `rustls` 0.24 exists only as `0.24.0-dev`, so it is not used yet |
| Tauri crates | `tauri-cli` 2.13.1, `tauri` 2.13.0, `tauri-build` 2.8.0, `tauri-plugin-log` 2.10.2 | Tauri 3.0 exists only as alpha, not used |
| `jiff` (time zones for schedule previews) | 1.1.0 (tzdata 2026f bundled; the host's own tz data is used first) | owner-approved 2026-12-06; also in the root executor. Check with `cargo info jiff`, then `cargo update -p jiff` (the app's lock file pins it separately: `cargo update -p jiff@<old> --precise <new>` there) |
| Zig (via `pip install ziglang`) / `cargo-zigbuild` | 0.17.1 / 0.25.1 | no `zig` on the build machine's PATH; `cargo-zigbuild` still builds the musl bundle, and a rebuild with 0.25.1 was byte-identical to the bundle already installed on a test host |
| `cargo-ndk` / Android NDK | 4.1.2 / r30 (30.0.16248370) | |
| Android platform-tools | 37.0.3 | |
| Node / pnpm / npm | 26.15.1 / 12.30.1 / 12.2.3 | Node 27 is alpha only; CI pins pnpm 12.30.1 |
| Vite / Svelte / `svelte-check` | 8.4.0 / 5.59.2 / 4.7.8 | the GUI frontend |
| TypeScript | 6.0.3 | 7.0.2 exists, but `svelte-check` 4.7.8 cannot load it (TypeScript 7 has no JS compiler API yet), so the whole Svelte toolchain stays on the latest 6.x; recheck when `svelte-check` supports 7 |
| Android build chain | JDK 26, Gradle 9.9.3, AGP 9.5.3, Kotlin 2.4.21, compileSdk/targetSdk 37, minSdk 24 | Tauri's template shipped Gradle 9.9.2, AGP 9.5.2, Kotlin 2.2.10; the three were bumped by hand in `spike/app/src-tauri/gen/android` (committed project files). Tauri's own Android library still uses a deprecated AGP interface (warnings only) |

Check again before each release: `rustup check`, `cargo info <crate>` (note it may list a pre-release
as the newest version; the crates.io API `max_stable_version` is the stable one), `sdkmanager --list`.

## Reproduce

Signing (optional): see `deploy/README.md`. `pip install ziglang` provides the Zig compiler that `cargo-zigbuild` needs.

Prerequisites on the Linux laptop: Rust with the targets below, `cargo-zigbuild` (`cargo install
cargo-zigbuild --locked`), Zig on `PATH` (the spike used `pip install ziglang` in a throwaway venv, Zig
0.17.1), `cargo-ndk`, the Android SDK and NDK, and the Tauri CLI 2.13.x. Use a separate
`CARGO_TARGET_DIR` for builds: the Linux Tauri build alone is 1.4 GB.

```bash
cd spike
rustup target add aarch64-unknown-linux-musl   # the others were already installed
export PATH=/path/to/zig-venv/bin:$PATH

cargo build --release -p spike-cli                                       # native
cargo zigbuild --release -p spike-cli --target x86_64-unknown-linux-musl
cargo zigbuild --release -p spike-cli --target aarch64-unknown-linux-musl
cargo zigbuild --release -p spike-cli --target x86_64-pc-windows-gnu
cargo zigbuild --release -p spike-cli --target aarch64-apple-darwin
cargo zigbuild --release -p spike-cli --target x86_64-apple-darwin

ANDROID_NDK_HOME=$ANDROID_HOME/ndk/30.0.16248370 \
  cargo ndk -t arm64-v8a build --release -p spike-core                    # Android core library

cd app && cargo tauri build --no-bundle                                  # Linux GUI
```

## Findings worth keeping

- **JDK 26 works** with Gradle 9.9.3 and AGP 9.5.3; no older JDK is needed, so no JDK install is required.
- **App names cannot contain hyphens on Android.** The Tauri identifier `com.imyourboyroy.overseer-spike`
  became the package `com.imyourboyroy.overseer_spike`. Choose the real `<name>` without a hyphen so the
  Android, iOS and desktop ids match.
- The debug APK is large because of unstripped debug symbols (the native library alone is 144 MB); release
  builds are far smaller.
- The Android project under `gen/android` is meant to be committed and edited; regenerating it with
  `cargo tauri android init` resets the Gradle, AGP and Kotlin pins to the template's.

## Open items

- Bundle id pattern is `com.imyourboyroy.<name>`; the spike uses `com.imyourboyroy.overseer-spike`.
  Registering app ids, signing and push keys wait until the project is ready to build.
- Windows GUI (MSVC) and the packaged installers: build on the `win-guest` guest (Server_Manager
  `tools/windows-build/`). macOS GUI and iOS: build on the macOS guest through `../Remote_Build`
  (Xcode 26.6 there). Neither guest has been used for this yet; using them mutates a guest's work
  directory and needs the owner's go-ahead.
- Code signing, macOS notarisation and Windows signing are not covered: the installers are unsigned. Certificates and keys go in
  GitHub secrets the owner creates, never in this repository.

## Hosted CI and releases (2026-12-24)

- `.github/workflows/ci.yml` runs on every push: privacy scan, daemon workspace (fmt, clippy, tests, installer tests), the Linux app,
  the dependency audit, the static musl daemon bundle, and the app on `windows-latest` and `macos-latest` (frontend tests and
  build, shared-crate tests, clippy and the Tauri crate's tests).
- `.github/workflows/release.yml` runs when a `v*` tag is pushed (the tag must match `Cargo.toml` and `tauri.conf.json`). It builds the
  daemon bundle once, then the app on Linux, Windows, macOS (Apple silicon) and macOS (Intel) with `tauri-apps/tauri-action`, and
  attaches everything to a **draft pre-release**. `app/src-tauri/tauri.release.conf.json` adds the bundle to each installer as a
  resource (`dist/overseer-<version>-x86_64-unknown-linux-musl/`), where the app looks for it (`installer::locate_bundle`).
- A local build of an installer embeds whatever `config/fleet.policy` exists on that machine (the bundle copies it): build releases
  in CI, which only has the example policy.
- Porting notes: `overseer_proto::fsperm` is the one place that sets owner-only permissions (Unix modes; no-op on Windows);
  `fsperm::replace_file` retries on Windows; approval ids use the OS random source; the port check waits out Windows' connect
  retries; the "this device" probe exists on Linux only.

## Screenshots (2026-12-24)

The pictures in `docs/img` come from the demo (`pnpm demo` in `app/`), a fictional fleet with a stand-in backend, so they hold no real
host, address or user. Retake them with `node app/demo/screenshots.mjs` while the demo runs; see `app/README.md`. Run
`scripts/check-private.sh` before committing new ones.

## Releases and in-app updates (2026-12-24)

See [RELEASING.md](RELEASING.md). `cargo tauri build` with `--config src-tauri/tauri.updater.conf.json` (public key filled in) and `TAURI_SIGNING_PRIVATE_KEY` set also writes the signed update packages; do that in CI only, as with the installers (a local bundle embeds the private `config/fleet.policy`). New dependency note: the updater brings `reqwest` with `rustls` on `ring` (no `cmake`/`nasm` needed on Windows) and the `webpki-root-certs` list, whose `CDLA-Permissive-2.0` licence is allowed in `deny.toml`.

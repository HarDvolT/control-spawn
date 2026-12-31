# Crates and CI

Part of the [Rust plan](README.md). Checked 2026-12-30. Versions, dates and licences come from the crates.io API unless said otherwise. "Active" means a release in the last 12 months. It says nothing about quality. "Own" means we write it. `windows` is the Microsoft crate. Recheck versions when stage 0 starts.

## Our workspace

The Cargo workspace sits at the repo root, beside `ControlSpawn.sln`, until the C# code goes in stage 7. Crates are in `crates/`, plugins in `plugins/`, JSON contracts in `contracts/`.

| Crate | Kind | Holds | Needed from stage |
|---|---|---|---|
| `cs-model` | lib, no I/O | Units, devices, capabilities, scenes, settings | 0 |
| `cs-ipc` | lib | App pipe, guardian pipe and bridge messages, line codec, limits | 0 |
| `cs-plugin-protocol` | lib | JSON-RPC types generated from `contracts/` | 0 |
| `cs-win` | lib, **unsafe** | Pipe creation and client checks, DPAPI, jobs, AppContainer, mutexes, ending the process on a panic, shared bus page, disk and board calls | 0 |
| `cs-plugin-host` | lib | Plugin start order, limits, restarts. Shared by core and `cs plugin test` | 0 |
| `cs-plugin-trust` | lib, reads files | Before a plugin starts: the signature over its file list, and that the files match it | 1 |
| `cs-device-protocols` | lib, no I/O | Packets and replies of miIO, Yeelight, the ZLT router, OpenRGB, Logitech HID++ and the ASUS light chip: build, parse, encrypt. The plugins do the network part | 1, 2, 4, 4c, 4d |
| `cs-plugin-sdk` | lib, public | What plugin authors use. No Slint types | 1 |
| `cs-updater` | lib, no I/O | The part of the updater that decides: signature, versions, the installer's hash, the moment to start. The caller downloads, stores and starts | 4 |
| `cs-core` | bin `controlspawn-core` | Devices, scenes, rules, who's in control, plugins. App pipe, light frames and the link to OpenRGB from stage 4. Guards for USB messages from 4c | 1 |
| `cs` | bin | `cs plugin new`, `cs plugin test`, `cs migrate`, diagnostics | 1 |
| `plugins/yeelight`, `plugins/mihome`, `plugins/zlt` | bins | First plugins | 1, 2, 2 |
| `plugins/logitech` | bin | Logitech mice, HID++ 2.0 | 4c |
| `cs-lighting` | lib, no I/O | Effects, layers, timing of frames. No hardware | 3 (preview), 4 |
| `cs-rules` | lib, no I/O | The rules a user builds as a sentence: checks them, says them back, decides which start and end. Hands the result to `Control` in `cs-model`. No fans, no heat | 4 |
| `cs-import` | lib, no I/O | Reads the text of today's settings files, for `cs migrate` and the app. Notes what it couldn't take over. No secrets, and fan settings only as plain data | 3, 4 |
| `cs-history` | lib, no I/O | Readings over time: thinning, limits, damaged data. Core stores its blocks | 4 |
| `cs-internet` | lib, no I/O | Live ping and speed test: what to send, when to end, what the answers add up to. The caller brings the network and the clock | 4 |
| `plugins/openrgb` | bin | Passes colours to OpenRGB | 4 |
| `plugins/asus-board` | bin | Our own driver for the lights of tested ASUS boards | 4d |
| `cs-scene3d` | lib | Draws the 3D PC, a photo with marks, and the room | 0 (spike), 3 |
| `cs-scene-file` | lib, no network | Reads and checks `scene.json` and case files. Takes bytes or a small file trait, and draws nothing | 3 |
| `cs-app` | bin `controlspawn` | Window, tray, widgets, notifications, screen and sound capture | 3 |
| `cs-hw-pawnio` | lib, **unsafe** | PawnIO driver calls and module loading | 0 (spike), 5 |
| `cs-hw-adl` | lib, **unsafe** | AMD's ADL library | 5 |
| `cs-hw-nct67xx` | lib | Fan chip readings, duty, hand back to the BIOS | 5, writes in 6 |
| `cs-hw-sensors` | lib | Ryzen, memory, disks, network. Then Intel processors and other fan chips, read only | 5a, 5b |
| `cs-gpusensors` | bin `controlspawn-gpusensors` | Child process for ADL (AMD) and NVML (NVIDIA) | 5a, 5b |
| `controlspawn-readings` | C# exe, today's reader without any fan write | Child process on PCs that Rust can't read fully yet ([why](other-pcs.md#2-the-hole-in-the-first-plan-readings)) | 6, until its gate is met |
| `cs-fan-logic` | lib, `forbid(unsafe_code)`, no I/O | Curves, response, limits, failsafe | 6 |
| `cs-guardian` | bin `controlspawn-guardian` | Fans, sensors, safety | 5 (`--observe`), 6 |
| `cs-fanguard` | bin `controlspawn-fanguard` | The watchdog | 6 |

## Crates we use

| Need | Pick | Version, date | Licence | Maintained | Why, or the risk |
|---|---|---|---|---|---|
| Async runtime | [tokio](https://crates.io/crates/tokio) | 1.55.1, 2026-12-27 | MIT | Active | Standard. Keep features small. |
| Win32 bindings | [windows](https://crates.io/crates/windows) | 0.101.0, 2026-11-30 | MIT/Apache-2.0 | Active | Microsoft's. Some deps below still use 0.62, so two copies get built. |
| Windows service host | [windows-service](https://crates.io/crates/windows-service) | 0.8.1, 2026-05-08 | MIT/Apache-2.0 | Active | Used by guardian and core. Has power events and pre-shutdown (fan handback). Its entry macro contains `unsafe`. |
| Named pipes | tokio, created through `cs-win` | with tokio | MIT | Active | `cs-win` passes our security descriptor, refuses remote clients and reads the client pid. A pid alone is not identity: check the client token too. |
| Job objects | Own on `windows` ([win32job](https://crates.io/crates/win32job) 2.1.0, 2026-11-10, is not enough) | n/a | n/a | n/a | win32job has no CPU rate limit and no committed-memory cap. The plan needs both. [process-wrap](https://crates.io/crates/process-wrap) 11.1.0 only wraps. |
| AppContainer | Own on `windows`; read [rappct](https://crates.io/crates/rappct) | 0.13.3, 2025-10-23 | MIT | Quiet for 14 months | rappct is small, third party and on `windows` 0.62. This is our security boundary, so own it. |
| DPAPI | Own on `windows` ([windows-dpapi](https://crates.io/crates/windows-dpapi) 0.2.0, 2026-03-12, MIT/Apache-2.0) | n/a | n/a | n/a | Two calls. Must pass the same entropy as today's C# `SecretStore`. |
| JSON | [serde](https://crates.io/crates/serde), [serde_json](https://crates.io/crates/serde_json) | 1.0.230, 2026-12-08; 1.0.157, 2026-12-07 | MIT/Apache-2.0 | Active | Standard. |
| JSON-RPC types | Own | n/a | n/a | n/a | [jsonrpsee](https://crates.io/crates/jsonrpsee) 0.26.2 (2026-11-18, MIT) is a whole HTTP/WebSocket framework. `jsonrpc-core` is from 2021. The envelope is about 50 lines. |
| Stop signals | [tokio-util](https://crates.io/crates/tokio-util) | 0.7.20, 2026-10-09 | MIT | Active | `CancellationToken`. |
| History database | [rusqlite](https://crates.io/crates/rusqlite) | 0.44.0, 2026-12-10 | MIT | Active | With `bundled`, it builds SQLite from C. Core only. |
| File hashes | [sha2](https://crates.io/crates/sha2) | 0.11.3, 2026-11-30 | MIT/Apache-2.0 | Active | Plugin files, app hashes, PawnIO modules. |
| JSON Schema to Rust | [typify](https://crates.io/crates/typify) | 0.11.0, 2026-12-11 | Apache-2.0 | Active | Pre-1.0: check in the generated code and diff it in CI. |
| Schema validation | [jsonschema](https://crates.io/crates/jsonschema) | 0.68.0, 2026-12-27 | MIT | Active | Set `default-features = false`, or it pulls an HTTP client to resolve remote `$ref`s. |
| Logging | [tracing](https://crates.io/crates/tracing), [tracing-subscriber](https://crates.io/crates/tracing-subscriber) | 0.1.45, 0.3.24, 2026-12-14 | MIT | Active | tracing-appender has no size cap. Today's log keeps 7 days at 10 MB each, so we write a small file writer that does the same, and drop tracing-appender. |
| Errors | [thiserror](https://crates.io/crates/thiserror), [anyhow](https://crates.io/crates/anyhow) | 2.0.27, 2026-12-28; 1.0.105, 2026-11-23 | MIT/Apache-2.0 | Active | thiserror in libs, anyhow in bins only. |
| Settings, atomic writes | serde_json + [tempfile](https://crates.io/crates/tempfile) | 3.27.0, 2026-03-11 | MIT/Apache-2.0 | Active | Sync, then persist (replace). JSON keeps import from today's files easy. [atomic-write-file](https://crates.io/crates/atomic-write-file) 0.3.1 (BSD-3) is the other choice. |
| Tray icon | Slint `SystemTrayIcon`; fallback [tray-icon](https://crates.io/crates/tray-icon) | 1.19.1, 2026-11-24; 0.29.0, 2026-12-23 | see Slint; MIT/Apache-2.0 | Active | One less dependency. 1.19.1 fixed tray bugs, so prove it in stage 0. |
| Single instance | Own (named mutex) | n/a | n/a | n/a | [single-instance](https://crates.io/crates/single-instance) is from 2021. We need to choose `Local\` or `Global\` and set the ACL. |
| Toasts | [tauri-winrt-notification](https://crates.io/crates/tauri-winrt-notification) | 0.9.0, 2026-12-23 | MIT/Apache-2.0 | Active | Installer must register an AppUserModelID. App only, not a service. |
| Autostart | [windows-registry](https://crates.io/crates/windows-registry) | 0.101.0, 2026-11-30 | MIT/Apache-2.0 | Active | One Run key. [auto-launch](https://crates.io/crates/auto-launch) 0.6.1 adds cross-platform code we do not need. |
| Signed updates and plugin signatures | Own: signed manifest with [minisign-verify](https://crates.io/crates/minisign-verify), then run the signed installer | 0.3.2, 2026-12-10 | MIT | Active | [velopack](https://crates.io/crates/velopack) 1.2.161 (2026-09-29, MIT) checks hashes from the feed; we saw no signature check in its Rust source. Its default per-user install does not suit a SYSTEM service. Plugins and updates use two different keys. |
| Code signing | [SignPath Foundation](https://signpath.io) first, then a paid certificate | n/a | n/a | n/a | SignPath is free for open source. Our eligibility is not confirmed, and Slint's royalty-free licence may be a problem. Paid option: Azure's [signing action](https://github.com/Azure/artifact-signing-action), about $9.99 a month, individuals only in USA and Canada, organisations also in EU and UK ([Microsoft](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options)). Neither gives instant SmartScreen trust. Ask in stage 0, before the toolkit is final. Apply before the first public 2.0 build. |
| OpenRGB client | Own, from the SDK protocol document | n/a | n/a | n/a | [openrgb2](https://crates.io/crates/openrgb2) 0.4.1 (2026-09-05) and `openrgb` are **GPL-2.0**. Do not link or copy them. |
| USB HID | Own calls in `cs-win` | n/a | n/a | n/a | Decided 2026-12-30: about 300 lines, opens only makers' own pages (0xFF00 and up), and brings no C code. [hidapi](https://crates.io/crates/hidapi) wraps a C library, and [nusb](https://crates.io/crates/nusb) is raw USB, not HID |
| Audio levels | [wasapi](https://crates.io/crates/wasapi) | 0.29.0, 2026-12-28 | MIT | Active | Loopback, in the app. [cpal](https://crates.io/crates/cpal) 0.18.2 is wider than we need. |
| Screen colour | [windows-capture](https://crates.io/crates/windows-capture) | 2.0.1, 2026-08-08 | MIT | Active | Graphics Capture can draw a yellow border. Today's app uses Desktop Duplication: [dxgi-capture-rs](https://crates.io/crates/dxgi-capture-rs) 1.2.2 (MIT, very little use) or own. In the app only. |
| SMART disk temperature | Own (`IOCTL_STORAGE_QUERY_PROPERTY`) | n/a | n/a | n/a | [smartmon](https://crates.io/crates/smartmon) is GPL-2.0-or-later. Others are Linux only or very new. |
| AMD GPU sensors | Own ADL bindings, ported from LibreHardwareMonitor (MPL-2.0) | LHM tag v0.9.6 | MPL-2.0 | n/a | [adlx-lite](https://crates.io/crates/adlx-lite) 1.0.0 (2026-10-23, MIT, little used) and [adlx](https://crates.io/crates/adlx) 0.0.0-alpha.1 (2024) are the only ADLX options. ADLX from a session-0 service: not confirmed. |
| NVIDIA readings | [nvml-wrapper](https://crates.io/crates/nvml-wrapper) | 0.13.0, 2026-08-31 | MIT/Apache-2.0 | Active | Loads NVIDIA's library at run time. No hotspot or memory temperature. In the GPU child only. |
| Logitech HID++ | Own, ported from [libratbag](https://github.com/libratbag/libratbag) (MIT) | n/a | MIT | Active | [openlogi-hidpp](https://crates.io/crates/openlogi-hidpp) 0.9.0 (0BSD, 2026-11-03) has the features, but names GPL Solaar as a source. Not until that is clear. |
| Photos and case files | [image](https://crates.io/crates/image), [zip](https://crates.io/crates/zip) | 0.25.10, 2026-03-10; 9.10.1, 2026-12-22 | MIT/Apache-2.0; MIT | Active | PNG and JPEG only, with size limits. Saving the picture again drops the hidden data. In the app only. |
| PawnIO | Own (`cs-hw-pawnio`) with the official signed modules | Modules tag 0.2.12 | Driver GPL-2.0 with IOCTL exception; modules LGPL-2.1 | Active | [pawnio-rs](https://crates.io/crates/pawnio-rs) 0.1.0 (2026-12-24, MIT/Apache-2.0) is days old and lists no NCT6701D (0xD806), the owner's chip. |
| UDP discovery | Own on tokio + [socket2](https://crates.io/crates/socket2) | 0.6.7, 2026-12-11 | MIT/Apache-2.0 | Active | Yeelight uses port 1982; [ssdp-client](https://crates.io/crates/ssdp-client) 2.1.0 hard-codes 1900. No maintained miIO crate ([miio-proto](https://crates.io/crates/miio-proto) is from 2022). |
| AES, MD5 (miIO) | [aes](https://crates.io/crates/aes), [cbc](https://crates.io/crates/cbc), [md-5](https://crates.io/crates/md-5) | 0.9.4, 2026-11-02; 0.2.1, 2026-05-20; 0.11.0, 2026-03-27 | MIT/Apache-2.0 | Active | RustCrypto. MD5 only because miIO requires it. |
| HTTP client | [reqwest](https://crates.io/crates/reqwest) | 0.13.6, 2026-12-29 | MIT/Apache-2.0 | Active | Router uses HTTPS with its own certificate: pin that certificate, never switch checks off globally. The speed test in core uses it with `native-tls` (Schannel), so no C code is built. [ureq](https://crates.io/crates/ureq) 3.6.1 is smaller if we want no async. |
| Property tests | [proptest](https://crates.io/crates/proptest) | 1.12.0, 2026-10-10 | MIT/Apache-2.0 | Active | For `cs-fan-logic` and the line codec. |
| Compile-fail tests | [trybuild](https://crates.io/crates/trybuild) | 1.0.128, 2026-12-16 | MIT/Apache-2.0 | Active | Proves that a pump speed or an unverified board can't compile. |
| Test runner | [cargo-nextest](https://crates.io/crates/cargo-nextest) | 0.9.154, 2026-12-14 | MIT/Apache-2.0 | Active | |
| Snapshot tests | [insta](https://crates.io/crates/insta) | 1.49.0, 2026-10-03 | Apache-2.0 | Active | Messages and settings migration. |
| Fuzzing | [cargo-fuzz](https://crates.io/crates/cargo-fuzz), [libfuzzer-sys](https://crates.io/crates/libfuzzer-sys) | 0.13.2, 2026-06-09; 0.4.13, 2026-06-04 | MIT/Apache-2.0; plus NCSA | Active | Needs nightly. Run on Linux against the no-I/O crates. |
| Licence and advisory checks | [cargo-deny](https://crates.io/crates/cargo-deny) | 0.22.3, 2026-12-03 | MIT/Apache-2.0 | Active | Needs Rust 1.95 to build. |
| Installer | [Inno Setup](https://github.com/jrsoftware/issrc) (keep) | 7.1.1, 2026-10-28 | Inno Setup licence | Active | Already in use; installs to Program Files and runs PawnIO setup. [cargo-wix](https://crates.io/crates/cargo-wix) 0.3.9 (2025-03-13) is quiet. WiX 7.0.1 (tag, date not confirmed) is MS-RL, and its binaries carry a maintenance fee for users with revenue from US$10,000. |
| UI with wgpu textures | [slint](https://crates.io/crates/slint) + [wgpu](https://crates.io/crates/wgpu) 30 | slint 1.19.1, 2026-11-24; wgpu 30.0.2, 2026-11-12 | GPL-3.0 or Royalty-free 2.0 or commercial; MIT/Apache-2.0 | Active | Feature is `unstable-wgpu-30`: pin `slint = "=1.19.1"`. wgpu 31.0.1 exists but Slint does not take it yet. |

## Licences

| Item | Point |
|---|---|
| Slint | Use Royalty-free 2.0: show `AboutSlint` in the app or the badge on the download page. No embedded use. No exposing Slint's API, so keep Slint types out of `cs-plugin-sdk`. It is not an open-source licence: distro packagers or SignPath may object. |
| openrgb, openrgb2 (GPL-2.0), smartmon (GPL-2.0-or-later), msr-driver-rs (GPL-3.0) | Do not use. |
| PawnIO driver (GPL-2.0) and modules (LGPL-2.1) | We talk to it by IOCTL only, which the exception covers. Shipping the setup still means passing on licences and source links, as `THIRD-PARTY-NOTICES.txt` does now. Not legal advice. |
| LibreHardwareMonitor (MPL-2.0) | Ported files stay MPL and keep their notices. |
| libratbag (MIT) | Ported files keep the notice. |
| Solaar, OpenRGB, QMK (GPL) | Facts only: numbers and message layouts. No code. |
| AMD ADL / ADLX SDK terms | Not confirmed. Read before copying any header definitions. |
| OpenRGB bundled app (GPL-2.0) | Stays a separate program, as today. |

## CI

### Toolchain
- Latest stable: 1.101.0 (2026-12-24, rust-lang `RELEASES.md`). Pin it in `rust-toolchain.toml`.
- Edition 2024. Workspace `rust-version = "1.95"` (Slint's floor). `cs-plugin-sdk` and `cs-plugin-protocol`: `1.89`, so plugin authors are not forced to the newest.
- Commit `Cargo.lock`. Every cargo command uses `--locked`.

### Lints
Root `Cargo.toml`:
```toml
[workspace.lints.rust]
unsafe_code = "forbid"
unsafe_op_in_unsafe_fn = "deny"
[workspace.lints.clippy]
all = { level = "warn", priority = -1 }
undocumented_unsafe_blocks = "deny"
unwrap_used = "warn"
```
`clippy.toml`, because `-D warnings` would otherwise also fail every `unwrap` in a test:
```toml
allow-unwrap-in-tests = true
```
- Most crates use `[lints] workspace = true`.
- `unsafe` is allowed only in `cs-hw-pawnio`, `cs-hw-adl` and `cs-win`.
- Named crates carry their own lint table with `unsafe_code = "allow"`.
- Small exceptions at `deny`, so one `#[allow]` works: `cs-guardian` and `cs-core` for the service entry macro, and `cs-app` if Slint's generated code needs it (not confirmed, test in stage 0).
- A script fails CI if any other crate overrides `unsafe_code`, or if a crate other than `cs-hw-nct67xx` asks for the write feature of `cs-hw-pawnio`. The wrapper for Intel's module has no write function at all.
- The same script fails if `plugins/*` depends on `hidapi`, or if anything outside `cs-core` and `cs-win` opens a HID device.

### Jobs on every pull request

Pull requests go into `main`. The owner merges and releases. The C# build and tests stay in CI until stage 7, with C# warnings counted as errors.

| Job | Runner | Commands |
|---|---|---|
| lint | windows-2025 | `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`; unsafe-policy script |
| test | windows-2025 | `cargo nextest run --workspace --locked`; `cargo test --workspace --doc --locked`; `cs plugin test` for each first-party plugin |
| C# | windows-2025 | Today's `dotnet build` and `dotnet test`, plus the shared baseline and mark, settings and protocol samples |
| portable | ubuntu | `cargo test --locked -p cs-model -p cs-ipc -p cs-fan-logic -p cs-plugin-protocol -p cs-device-protocols` |
| msrv | windows-2025 | `cargo +1.95 check --workspace --locked`; `cargo +1.89 check --locked -p cs-plugin-sdk -p cs-plugin-protocol` |
| supply | ubuntu | `cargo deny --locked check advisories bans licenses sources` |
| contracts | ubuntu | regenerate types from `contracts/`, then `git diff --exit-code` |
| fuzz smoke | ubuntu, nightly | `cargo +nightly fuzz run <target> -- -max_total_time=60` (pipe codec, JSON-RPC, settings, and miIO, Yeelight and router replies from `cs-device-protocols`, USB guards, `scene.json` and case files) |
| installer | windows-2025 | `build/publish.ps1`; `cargo auditable build --release --locked`; `iscc /DCI_BUILD installer\ControlSpawn.iss` (unsigned), then install, upgrade, go back and uninstall on the runner (whether PawnIO's setup runs there is not tested) |

Snapshot changes fail by default on CI (insta). Scheduled: nightly `cargo deny check advisories`; weekly long fuzz and a build-twice hash compare.

**The preview's installer** is a script of its own, `installer/rust/ControlSpawnPreview.iss`, and leaves `ControlSpawn.iss` alone. Its job in `rust.yml` builds it with `/DCI_BUILD` and runs `installer/rust/Test-Installer.ps1`, with a pretend `ControlSpawn` service that has to stay as it was. It doesn't use `cargo auditable` yet.

**`CI_BUILD`.** Setup refuses to run on Windows Server (`installer/ControlSpawn.iss:66`), and `windows-2025` is Server. This define skips only that check. CI never publishes such a build, and the release job builds without it. Before the first release of each stage from 1 on, the real installer runs once on the owner's Windows 11 PC: upgrade, Go back, upgrade.

What the cloud can't test is listed in the [README](README.md#how-the-work-is-done).

### Release build (releases nothing)

`.github/workflows/rust-release-build.yml`, with `scripts/release-build.py`. It runs by hand, and on pull requests that change `Cargo.lock` or the workflow itself. It builds the window, the core and every plugin in the workspace with `cargo auditable`, and keeps the unsigned programs, licence texts, parts lists and sizes on the run's page for 14 days. It makes no tag, release or signature.

- **Licences:** it fails if a text is missing. A crate without one may use its project's other crate, or the standard Apache-2.0 or MPL-2.0 text. Other texts go in `installer/licences/<crate>/`, and the list of libraries built into Skia in `installer/licences/skia-third-party.txt`. It doesn't check that a crate's own files cover every part of an `AND` expression. It doesn't use cargo-about, which puts a standard text where a crate has none.
- **Parts list:** one CycloneDX file for each crate that makes a program we ship, and `not-crates.cdx.json` for Skia, the font and Rust's library. PawnIO and OpenRGB are not in this build, so not in the lists.
- **Sizes:** [app.md](app.md#6-tests-and-budgets) has one size budget, the download. A zip stands in for it until the Rust app has an installer. Single programs are printed only.
- **Pull requests from strangers:** their code runs on a fresh GitHub runner. A fork gets a read-only token and no secrets, the checkout keeps no token, nothing is cached, and their programs are not uploaded. They can edit the workflow in their pull request, so the protection that counts is GitHub's: require approval for all external contributors, send no write tokens or secrets to forks, and add no self-hosted runner.

### Supply chain
- `deny.toml`: allow MIT, Apache-2.0 (and with LLVM exception), BSD-2, BSD-3, ISC, Zlib, 0BSD, BSL-1.0, MPL-2.0, Unicode-3.0, NCSA. Per-crate exception for Slint's `LicenseRef` (exact syntax not confirmed). No GPL. Unknown registries and git sources denied. Wildcard versions denied. Duplicate versions warn (`windows` 0.62 and 0.101 will show).
- Optional later: [cargo-vet](https://crates.io/crates/cargo-vet) 0.10.5 (2026-12-11).
- Third-party licence page for the installer: [cargo-about](https://crates.io/crates/cargo-about) 0.9.3 (2026-10-26).
- Actions pinned by commit SHA, tools by version. Tags seen today: `actions/checkout` v7.0.1, `actions/upload-artifact` v7.0.2, `actions/attest` v4.2.2, `Swatinem/rust-cache` v2.9.3.
- PawnIO modules and setup, and the OpenRGB zip: pinned by SHA-256 in the repo.
- Default token `contents: read`. Signing only on tags, in a protected environment that waits for the owner.

### Installer and updates

We keep [Inno Setup](https://github.com/jrsoftware/issrc) and `installer/ControlSpawn.iss`.

| Stage | What the installer gains |
|---|---|
| 0 | CI builds it unsigned, with today's content plus the 1.0.8 fixes. An install never opens the secrets folder, not even for a moment, and CI checks that |
| 1 | The `ControlSpawnCore` service, the `previous` folder and "Go back". Permissions per folder instead of a reset ([why](core-and-plugins.md#upgrades)) |
| 2 | `cs migrate` for lamp, fryer and router secrets |
| 3 | The Rust app, with the WPF app beside it for one release |
| 4 | OpenRGB as its own service, only if the user picks it. Go back stops and disables it. Settings migration, signed updater |
| 6 | The Rust guardian and FanGuard, with the C# ones kept for one more release. The read-only C# readings helper for PCs other than the verified one |
| 7 | C# and .NET removed, if the [readings gate](other-pcs.md#2-the-hole-in-the-first-plan-readings) is met. If not, only the helper stays. Signed |

The updater downloads a manifest and an installer, checks our minisign signature, then runs the installer. Windows asks for permission. Prism migration is dropped in stage 1: those users install 1.0.7 first.

### Release (tag only)
1. `cargo auditable build --release --locked` ([cargo-auditable](https://crates.io/crates/cargo-auditable) 0.7.8).
2. Sign exes and DLLs, build the Inno installer, sign it and the uninstaller. Until a certificate exists, releases stay unsigned as today.
3. SBOM: [cargo-cyclonedx](https://crates.io/crates/cargo-cyclonedx) 0.5.10. Add PawnIO and OpenRGB by hand; the tool sees only crates.
4. `actions/attest` for provenance and SBOM (availability depends on repo visibility and plan: not confirmed).
5. From stage 4, sign the update manifest with minisign. Keep that key apart from the code signing one.
6. The owner publishes the release.

### Release profile
```toml
[profile.release]
lto = "fat"
codegen-units = 1
panic = "abort"        # the process ends; FanGuard and Windows take over
overflow-checks = true
debug = "line-tables-only"   # keep PDBs as CI artifacts
```
`panic = "abort"` means no panic is caught and no `Drop` runs. So the fan handback never depends on either: errors use `Result`, and FanGuard covers the rest ([fans.md](fans.md#3-crate-design)). The same goes for core: a panic ends it, and Windows restarts it. Debug tests unwind instead, so the fault tests also run against a release build.
In `.cargo/config.toml` for MSVC: `-C target-feature=+crt-static`, `-C control-flow-guard`, `-C link-arg=/Brepro`.

### Reproducible builds
Pinned toolchain, locked deps, `--remap-path-prefix`, `/Brepro`, fixed runner image. Goal: identical **unsigned** binaries from two runs. Signatures carry timestamps, so compare before signing. Not confirmed that this holds with Slint and the C library builds: that is what the weekly compare is for.

## Gaps: no good crate, we write it

| Gap | Size | Note |
|---|---|---|
| PawnIO client, NCT6701D, Ryzen readings | Large | Highest risk. Port from LibreHardwareMonitor. |
| Memory temperatures over SMBus | Medium | No Windows crate found. |
| AMD GPU sensors (ADL) | Medium | |
| Intel temperatures, other fan chips, read only | Large | Needs volunteers with the hardware. |
| USB guards, HID++ and the light frames pipe | Medium | Security boundary: review and fuzz it. |
| AppContainer launch and job limits | Medium | Security boundary: review and test it. |
| OpenRGB client, in its plugin | Medium | Clean room because of GPL. |
| Lights of ASUS boards | Small | Facts from OpenRGB, no code. Stage 4d. |
| miIO, Yeelight, ZLT protocols (`cs-device-protocols`) | Medium | [yeelight](https://crates.io/crates/yeelight) 0.4.1 is from 2023. |
| Signed updater, size-capped log writer | Small | |
| SMART temperature, DPAPI, single instance, pipe client check, JSON-RPC envelope | Small | Each a few dozen to a few hundred lines in `cs-win` or `cs-ipc`. |

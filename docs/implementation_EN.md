[English](./implementation_EN.md) | [中文](./implementation.md)

# Implementation Overview

This document is for developers. It covers the process boundary, the crates of the Rust workspace, host
capability injection, frontend layering, and quality gates. User-facing information lives in the
[README](../README_EN.md); the development workflow and verification requirements live in
[CONTRIBUTING](../CONTRIBUTING_EN.md). The source code is authoritative; fix this document when they disagree.

## Process boundary

The app runs as two processes that talk over Tauri IPC:

- **WebView (Vue 3 + Pinia)**: UI, routing, and state orchestration. The frontend never calls music platforms
  directly; every platform request, file operation, and system operation goes to Rust through
  `invoke('command_name', { camelCaseArgs })`.
- **Native process (Rust)**: the Cargo workspace under `src-tauri/`. The app shell owns Tauri commands, windows,
  and the tray; business logic lives in the domain crates under `src-tauri/crates/`.

Tauri maps camelCase arguments from the frontend to snake_case Rust parameters. Return values are serialized
with serde, and field names follow each struct's `#[serde(rename_all = ...)]`.

## Rust workspace

`src-tauri/Cargo.toml` is both the workspace root and the app shell package `neri-player-desktop`.
Third-party versions are declared once in `[workspace.dependencies]` and members reference them with
`dep.workspace = true`; version, edition, and license come from `[workspace.package]`.

```mermaid
graph TD
    app[neri-player-desktop<br/>app shell] --> library[neri-library]
    app --> playback[neri-playback]
    app --> neural[neri-neural]
    app --> platform[neri-platform]
    app --> lt[neri-listentogether]
    app --> lan[neri-lanltw]
    app --> mods[neri-mod]
    app --> update[neri-update]
    app --> lyricsapi[neri-lyrics-api]
    app --> model[neri-model]
    app --> common[neri-common]
    library --> playback
    library --> platform
    library --> model
    library --> common
    playback --> neural
    playback --> platform
    playback --> model
    playback --> common
    platform --> model
    platform --> common
    lt --> common
    lan --> dnssd[neri-dnssd]
    mods --> common
```

| Crate | Responsibility | May depend on |
| --- | --- | --- |
| [`neri-common`](../src-tauri/crates/neri-common/README.md) | Errors, atomic writes, credential storage, config backup codec, sync failure classification, event outlet | — |
| [`neri-model`](../src-tauri/crates/neri-model/README.md) | Track model, references to self-hosted server songs and mod songs, cloud sync JSON / ProtoBuf models, Bilibili skip rules | — |
| [`neri-platform`](../src-tauri/crates/neri-platform/README.md) | NetEase, QQ Music, Bilibili, YouTube, LRCLIB, and Subsonic (Navidrome) clients; login state and cookie jar | common, model |
| [`neri-playback`](../src-tauri/crates/neri-playback/README.md) | Playback engine, decoding, remote stream cache, HLS, native DSP, queue, media session | common, model, platform, neural |
| [`neri-neural`](../src-tauri/crates/neri-neural/README.md) | Loading the on-device inference runtime, model downloads and checks, vocal separation for karaoke, word timing for lyrics | — |
| [`neri-library`](../src-tauri/crates/neri-library/README.md) | SQLite user database, local library, lyrics, statistics, download metadata, cloud sync | common, model, platform, playback |
| [`neri-listentogether`](../src-tauri/crates/neri-listentogether/README.md) | Listen Together protocol, session, and WebSocket client | common |
| [`neri-lanltw`](../src-tauri/crates/neri-lanltw/README.md) | LAN Listen Together protocol, room state machine, transport, and room discovery | dnssd |
| [`neri-mod`](../src-tauri/crates/neri-mod/README.md) | Mods: script engine, isolated process, packages, permission checks, and networking, with the same interface as Android | common |
| [`neri-dnssd`](../src-tauri/crates/neri-dnssd/README.md) | macOS system DNS-SD (mDNSResponder) registration and browsing | — |
| [`neri-lyrics-api`](../src-tauri/crates/neri-lyrics-api/README.md) | Local read-only HTTP / SSE interface that lets other software read the current lyrics | — |
| [`neri-update`](../src-tauri/crates/neri-update/README.md) | In-app incremental updates: manifest, Ed25519 signatures, patches, file replacement, GitHub and proxy routes | — |

### Dependency rules

- Domain crates do not depend on `tauri*` and never call `tauri::`. Capabilities that need the host are
  injected through interfaces (next section).
- Dependencies follow the allow-list above and the graph must stay acyclic. The allow-list lives in
  [`config/quality/module-boundaries.json`](../config/quality/module-boundaries.json) and is enforced by the
  quality gate.
- A `.rs` file holds at most 2000 production lines and a directory at most 16 `.rs` files; split by
  responsibility when a limit is reached.
- Every crate has a README describing its modules, host injection points, and constraints.

### Host capability injection

| Capability | Domain interface | Desktop implementation |
| --- | --- | --- |
| Emitting frontend events (Listen Together connections, local library scan progress) | `neri_common::events::EventSink` | `src-tauri/src/events.rs` |
| Proxy policy and PoToken minting (hidden WebView) for YouTube playback | `neri_platform::api::youtube::host::YouTubeHost` | `src-tauri/src/platform_webview/` |
| Persisting the sync device ID and causal counter | `neri_library::sync::state_store::SyncStateStore` | `src-tauri/src/sync_state.rs` (`sync-state.json`) |
| Carrying out mod requests, storing mod account sessions, networking with the proxy settings applied | `neri_mod::{ModHost, Vault, HttpClients}` | `src-tauri/src/mods/` |
| tokio runtime used by remote streaming | `neri_playback::runtime::install` | Installed from `src-tauri/src/main.rs` at startup |

The NetEase comment token also needs a WebView; only the command layer uses it, so it lives entirely in
`src-tauri/src/platform_webview/`.

### App shell (`src-tauri/src/`)

| Path | Responsibility |
| --- | --- |
| `main.rs` | Composition root: the order of the Tauri builder, plugins, managed state, and startup steps |
| `ipc_registry.rs` | The single `generate_handler![...]` list and the IPC guard that only admits the main window (desktop lyrics and the tray popup get a few read-only commands) |
| `playback_ticker.rs`, `playback_ticker/media.rs` | The 200 ms playback heartbeat: position and level events, track-end and stall detection; two-way track, progress, and volume sync with SMTC / MPRIS; feeds the track and position to the local lyrics API |
| `startup/` | Startup guard (switches to compatibility rendering after repeated failed starts), reload and recovery when a WebView process fails, startup failure message, autostart, system summary |
| `linux_graphics.rs`, `linux_webkit_compositor.rs`, `linux_high_refresh.rs` | Linux: NVIDIA and WebKitGTK compositor workarounds, high refresh rate; environment variables must be set before GTK initializes |
| `app_lifecycle.rs` | Run events: close to tray, flush cookies before exit, traffic-light reset |
| `commands/tray_cmd/host.rs` | Whether the Linux desktop currently has a tray; without one, closing the window quits instead of hiding where it cannot be brought back |
| `commands/tray_cmd/page_visibility.rs` | WebView2 visibility of the main page: pause rendering in the tray or while minimized, resume when the window is shown |
| `commands/tray_cmd/quit.rs` | One path for every way of quitting (tray, ⌘Q, macOS logout and shutdown, restart after an update): flush to disk first, waiting at most 3 seconds. Windows does not wait for the page when the session ends, so only the progress that lightweight mode keeps on the native side is written then |
| `commands/external_cmd.rs` | Opens web pages in the system browser (allowlisted https sites only) and folders in the file manager |
| `commands/` | `#[tauri::command]` entry points by domain. They convert arguments, fetch state, and map errors; business logic stays in crates |
| `state.rs` | The single `.manage()`d `AppState`: playback engine, queue, rebuildable HTTP client, cookie jar, login state, Listen Together session, download registry |
| `auth/cookies.rs` | Credential persistence and migration from the legacy plaintext store |
| `settings/` | Loading, validating, and persisting settings |
| `mods/` | Connects `neri-mod` to the app: requests the interface carries out, the gate for mod songs and covers, sign-in pages, pictures from packages |
| `logging/` | Unified logging, bounded in-memory buffer, and crash reports |
| `events.rs`, `platform_webview/`, `sync_state.rs` | Host capability implementations from the previous section |

`build.rs` injects `BUILD_UUID`, `BUILD_TIMESTAMP`, and `BUILD_VERSION` (`<git-short-hash>.<MMddHHmm>`) and
embeds the application manifest into Windows link targets. The native DSP and the FFmpeg shim are compiled by
the `build.rs` of `neri-playback`, and the vocal separation and word timing C++ by the `build.rs` of `neri-neural`.
The inference runtime is built separately and only loaded at run time.

### System APIs

Each platform difference lives in one module that calls the system API directly instead of parsing the output of external commands. Modules expose the same functions on every platform, so callers need no platform branches.

| Need | Module | macOS | Windows | Linux |
| --- | --- | --- | --- | --- |
| Machine identity | `neri-common::machine_id` | IOKit | registry | `machine-id` file |
| Default output device changes | `neri-playback::player::device_changes` | CoreAudio property listeners | `IMMNotificationClient` | polling |
| Starting system programs | `neri-common::appimage` | — | — | strips the library paths added by the AppImage |
| Flushing before exit | `commands/tray_cmd/quit.rs` | `applicationShouldTerminate:` | exit event | exit event |
| Explaining a failed start | `startup.rs` | `CFUserNotification` | system message box | GTK dialog |
| Click-through desktop lyrics | `commands/desktop_lyrics_cmd.rs` | window attribute | window attribute | GTK input region |
| Replacing files in use | `neri-common::fsutil`, `neri-update::disk` | rename | retry until the other program lets go | rename |
| System media panel | `neri-playback::media_session` | Now Playing | SMTC | MPRIS |

Put a new platform difference into the matching module and add tests. All three platforms must compile; CI checks the Windows and Linux branches with its four-target job.

### Fragile areas

- **Platform signing and encryption** (`neri-platform`) must match the platforms byte for byte; compare with
  the Android client before changing them.
- **ProtoBuf tags** (`neri-model` and the field tables in `neri-library::sync::archive::wire`) are hand-aligned with `@ProtoNumber` in Android `SyncDataModels.kt`.
  Archive decoding rejects fields missing from the tables so a rewrite never drops data; extend the tables whenever Android adds a field.
- **Sync merging** (`neri-library::sync`) is three-way (local, remote, last synced base); never replace it
  with last-write-wins.
- **Playback engine lock**: commands that touch the `PlayerEngine` lock go through `run_player_blocking`;
  never hold it inside an async command.
- **Credential storage** (`neri-common::security`) switches implementation on `cfg(debug_assertions)`;
  check both debug and release.
- **Self-hosted server signatures** (`neri-platform::api::subsonic`): requests are signed only inside `resource::get` and
  `SubsonicClient`. Everything else passes `neri-server.invalid` placeholder addresses and cover addresses carrying an account
  fingerprint, so any new request path must go through `resource::get` instead of building addresses itself. Song references
  (`neri-model::ServerSongRef`) and cover fingerprints match Android byte for byte, and song IDs are case-sensitive.
- **Songs and covers from mods**: their addresses end in `#neri-mod=<mod id>`, and the back end fetches them within that mod's
  permissions and hosts (`neri-platform::api::mod_media`). New streaming entry points must go through `mod_media::get`; never hand an
  address with the mark removed to an ordinary client. Song references (`neri-model::ModSongRef`) match Android byte for byte.
- **Self-hosted server covers** load through the `neri-cover` custom protocol (`commands/image_cmd/server_cover.rs`),
  which signs and caches them in the backend.

### Mods

A request from a mod passes four places, and each does one thing:

```text
script in the isolated process → neri-mod checks permission and budget → src/mods/bridge.rs hands it to the interface → the function registered with registerModOperations
```

- **The isolated process** is the same executable with the `--neri-mod-sandbox` argument, which `main()` looks at before it initialises anything.
  Once running, it gives up opening files, networking, and starting programs (a sandbox profile on macOS, seccomp on Linux, process mitigation policies on Windows).
- **What the back end can do alone** (networking, private data, settings, accounts) never reaches the interface. Everything else is checked against
  `broker/table.rs` and sent to the main window as a `mod-request` event. Permission questions travel the same way; when the window is not visible nothing is asked and the answer is no.
- **Front end**: `modules/mods/` holds types, IPC wrappers, and pure logic; `stores/mods/` carries out requests and keeps state; `components/mods/` draws pages, dialogs, and settings.
  Mods only supply data. The app draws the interface, and text from a mod is shown as plain text.
- **With no mod installed** there are three event listeners and nothing else: no child process, and playback and lists take no extra step. Put a check such as `hasHook` in front of any new hook.

## Frontend (`src/`)

### Layers

Dependencies only point downwards:

```text
types → utils → modules → composables / stores / integrations → components → views
```

| Layer | Contents | Constraints |
| --- | --- | --- |
| `types/` | Shared types (tracks, lyrics, ...) | Depends on no other layer |
| `utils/` | Stateless helpers | No stores / components |
| `modules/` | Domain logic and IPC wrappers (playback, lyrics, downloads, persistence, settings, YouTube parsing, ...) | No stores / components |
| `stores/` | Pinia state | May call IPC |
| `composables/` | Composition functions | May call IPC |
| `integrations/` | Host / WebView installers (tray, desktop lyrics bridge, clipboard, context menu, host background) | May depend on stores |
| `components/`, `views/` | UI | No new IPC calls here |

Existing direct `invoke()` calls in `components` and `views` are recorded in `ui_invoke_baseline` and may only
decrease. Historical oversized files are recorded in `legacy_oversized` and may only shrink.

### State and IPC conventions

- Async requests carry a sequence number or generation; stale results must never overwrite newer state.
- Event listeners and timers are cleaned up when their component or store scope is disposed.
- User data writes are serialized through `persistUserData` in `modules/persistence/userData.ts`.
- Every UI state change needs a transition.

## Quality gates and tests

| Level | Command | Notes |
| --- | --- | --- |
| Module boundaries | `python3 -B tools/quality/module_boundaries.py` | Crate allow-list, Tauri isolation, file / directory size, frontend layering, UI-layer IPC baseline |
| IPC contract | `python3 -B tools/quality/ipc_contract.py` | Command definitions, `generate_handler!` registrations, and frontend calls agree |
| Gate self-tests | `python3 -B -m unittest discover -s tools/quality -p 'test_*.py'` | Fixture repositories prove every violation type is rejected |
| Frontend types | `pnpm typecheck` | App and test tsconfigs |
| Frontend lint | `pnpm lint` | ESLint flat config |
| Frontend tests | `pnpm test` | `test:*` regression scripts plus Vitest unit tests |
| Frontend coverage | `pnpm unit:coverage` | Vitest v8 coverage; thresholds in `vitest.config.ts` |
| CRAP | `pnpm crap` | Function complexity × lack of coverage, same formula and thresholds as the Android repository; > 9 fails inside the gate scope |
| Rust format and lint | `cargo fmt --all --check`, `cargo clippy --workspace --all-targets [--release] -- -D warnings` | Run in `src-tauri/`; debug and release are both checked |
| Rust tests | `cargo test --workspace` or `cargo test -p <crate>` | Unit tests and in-crate integration tests |
| Rust coverage | `cargo llvm-cov --workspace` | Needs `cargo-llvm-cov` and `llvm-tools-preview` |

Gate rules and baselines are described in [tools/quality/README_EN.md](../tools/quality/README_EN.md).
None of these checks replace verifying real playback, login, windows, and installers in the native app.

## Common changes

- **New IPC command**: implement it in `src-tauri/src/commands/` with the business logic in the matching crate;
  register it in `generate_handler!` in `ipc_registry.rs`; call it from a store or module on the frontend with a
  declared return type; run the IPC contract gate.
- **New domain crate**: create `src-tauri/crates/<name>/` with workspace inheritance in `Cargo.toml`; write a
  README; register its allowed dependencies in `module-boundaries.json`; update the graph in this document.
- **New frontend module**: decide its layer first; pure logic goes in `modules/` with Vitest unit tests;
  installers that need host capabilities go in `integrations/`.

# BlakeVoiceX architecture -> implementation map

This document maps each requirement in `docs/BlakeVoiceX-Architecture.pdf` (extracted text in
`docs/architecture-extract.txt`) to the code that implements it, and states plainly what is
not bundled in this build.

Status legend: **Done** = implemented and tested in this repository; **Partial** = control
plane / logic implemented, native engine or external service not bundled; **Not in v1** =
explicitly out of scope in the architecture document.

## Repository layout and crates

| Architecture item | Where | Status |
| --- | --- | --- |
| One Cargo workspace, four crates | `Cargo.toml`, `crates/{protocol,worker,client-core,client}` | Done |
| Shared protocol crate, no I/O | `crates/protocol` — wire types, permissions, validation, Markdown subset, REST paths, events, constants | Done |
| Worker: routes, auth, hub, db, voice, quota, files | `crates/worker` — `routes.rs`, `auth.rs`, `hub.rs`, `db.rs`, `voice.rs`, `quota.rs`, `files.rs`, `entry.rs`, `cors.rs`, `http.rs`, `ids.rs`, `util.rs` | Done |
| Client core: transport, sync, cache, voice, auth, state | `crates/client-core` — see `docs/CLIENT_CORE.md` | Done |
| Client: window, screens, Windows features | `crates/client` — `ui/app.slint`, `src/main.rs`, `src/bridge.rs`, `src/platform.rs` | Done (UI + shell); media engine not bundled |
| Durable Object SQL schema | `migrations/0001_init.sql`, `wrangler.toml` | Done |
| Workflows: CI, Worker deploy, Windows release | `.github/workflows/{ci,deploy-worker,release}.yml` | Done |
| Local check script | `scripts/check.ps1`, `scripts/worker-check.ps1` | Done |

## Client

| Requirement | Implementation | Status |
| --- | --- | --- |
| Slint UI: sign in, space list, channel list, chat, voice bar, settings | `crates/client/ui/app.slint` (single file, custom dark "Midnight Signal" theme per `docs/UI_DESIGN.md`) | Done |
| UI thread only touches Slint; never network/disk | `crates/client/src/bridge.rs` sends `Command`s and applies `UiState` snapshots via `slint::invoke_from_event_loop` | Done |
| Bounded channels, coalesced state updates | Core command queue is bounded (256); the shell keeps only the newest snapshot and schedules at most one UI update per batch | Done |
| UI -> core `Command`, core -> UI `StateChange` | `Command` enum in `client-core/src/commands.rs`; `UiState` in `state.rs` | Done |
| Firebase sign-up / sign-in / refresh / password reset | `client-core/src/auth.rs` + `rest.rs`; refresh token in Windows Credential Manager (`platform.rs` `CredentialStore`) | Done |
| First sign-in picks a username | `AuthView::NeedsUsername` -> `Command::SubmitUsername` -> `POST /v1/session` | Done |
| Show cached messages first, then fetch newer + live events | SQLite cache + outbox (`cache.rs`), gateway with `since=<seq>` (`transport.rs`) | Done |
| Message send: pending -> transport -> sent / failed + retry | Optimistic `DeliveryState::{Pending,Sent,Failed}`, persistent outbox, `RetryMessage` | Done |
| Spaces, roles, channels, DMs, invites | `client-core/src/actions.rs`, `demo_flow.rs`; UI modals for create space / channel / join / invite | Done |
| Replies, edits, delete, reactions, attachments | `commands.rs`, `project.rs`, UI message action bar, composer reply/edit bars, attach picker (permission + 1 MB cap enforced by core/server) | Done |
| Presence, typing, unread counts | Gateway events -> `UiState`; UI member list with presence dots, typing line, unread badges | Done |
| Voice channels, push-to-talk, mute/deafen, screen-share flags | `voice.rs`, Worker token endpoint + webhooks; UI voice stage, voice bar, PTT button, global `X` hotkey polling (`platform.rs`) | Partial: LiveKit token/control-plane + demo simulation; no native audio/media engine |
| Screen capture / viewer | Flags only (`SetScreenSharing`); `windows-capture` not bundled | Partial |
| Tray icon, single-instance mutex, credential storage | `platform.rs` (`tray-icon`, `CreateMutexW`, `keyring`); tray is best effort, window close exits | Done (tray best effort) |
| Global push-to-talk hotkey | `platform.rs` `GetAsyncKeyState(0x58)` polling thread, armed from Settings | Done |
| Logging | `tracing`, daily-rotating `%LOCALAPPDATA%\BlakeVoiceX\logs\blakevoicex.log` (7 files) | Done |
| Toast notifications | `UiState.toast` rendered as in-app toast; native Windows toasts not added | Partial |
| Optional start with Windows | Not implemented | Not in v1 |
| Local SQLite cache and image/attachment store | `crates/client-core/src/cache.rs`, `%LOCALAPPDATA%\BlakeVoiceX\cache.sqlite` | Done |
| "Staying light": memory window ~200 messages per channel, cached channel windows | `CLIENT_MEMORY_WINDOW` in protocol; core keeps active window + cache; release profile `lto = "fat"`, `strip = true` | Done (performance targets not measured here) |
| Virtualized list | Slint `ListView` over `messages` | Done |

## Server (Cloudflare Worker + Durable Object hub)

| Requirement | Implementation | Status |
| --- | --- | --- |
| Worker receives requests and forwards to one hub DO | `crates/worker/src/entry.rs` -> `Hub` (`hub.rs`), binding in `wrangler.toml` | Done |
| Check Firebase tokens (signature, project ID, expiry) and cache Google's keys | `worker/src/auth.rs` (Web Crypto RS256 + JWKS cache) | Done |
| Verified email required | `worker/src/auth.rs` rejects unverified email; local-only `DEV_AUTH_BYPASS` documented in `docs/WORKER.md` | Done |
| Firebase stores passwords; server never holds them | Only Firebase REST is used by the client (`auth.rs`); DB has no password column | Done |
| Hibernating WebSockets; heartbeat answered at the edge so the hub sleeps | `hub.rs` (hibernatable WebSocket accept), client heartbeat every 30 s (`transport.rs`) | Done |
| REST endpoints | All routes in `protocol/src/rest.rs` implemented in `worker/src/routes.rs` (see `docs/WORKER.md` table) | Done |
| Gateway events as MessagePack | `protocol/src/events.rs`, MessagePack round-trip tests in `protocol/tests/wire.rs` | Done |
| Server design modules: routes, auth, hub, db, voice, quota, files | Matching files in `crates/worker/src/` | Done |
| LiveKit tokens (scoped to room, per-user grants) | `worker/src/voice.rs` (HS256 JWT minting) + `POST /v1/channels/{id}/voice` | Done |
| LiveKit webhooks (join/leave updates) | `POST /v1/voice/webhook` verified in hub (`voice.rs` verifier) | Done |
| Quota counting: requests/writes daily, voice minutes / download reports monthly | `worker/src/quota.rs`, `hub.rs` counters, `POST /v1/usage/report`, `GET /v1/usage` | Done |
| 80% threshold announces `TransportMode` to all clients | `quota.rs` threshold + hub broadcast; client switches in `core.rs`/`p2p.rs` | Done |
| Owner-only export endpoint | `GET /v1/spaces/{id}/export` -> `ExportBundle` | Done |
| Rate limits for sending and uploads | `hub.rs` per-user limits | Done |
| 1 MB attachment cap, server-generated storage names, forced downloads, permission checked on every download | `files.rs` + `routes.rs` (`X-File-Name` sanitized, `Content-Disposition: attachment`, `nosniff`); client and server validate size | Done |

## Protocol and reliability rules

| Rule | Implementation | Status |
| --- | --- | --- |
| REST for actions/history, one WebSocket per client for live events | `protocol/src/rest.rs`, `client-core/src/rest.rs`, `transport.rs`, `worker/src/routes.rs` | Done |
| Message IDs are client-created ULIDs, dedupe on both paths | `protocol/src/ids.rs`; server idempotent create; cache `INSERT OR IGNORE`; P2P dedupe in `p2p.rs` | Done |
| Heartbeat every 30 s, drop after two misses | `transport.rs` `HeartbeatTracker`/`HeartbeatAction` | Done |
| Reconnect with growing randomized delays, cap 30 s | `transport.rs` `Backoff` | Done |
| Numbered events per session; replay or `ResyncRequired` | `protocol/src/events.rs` (`seq`), hub replay log, `events.rs` client handling | Done |
| Keep unsent messages in SQLite until confirmed | `cache.rs` outbox table + `sync.rs` | Done |
| Check protocol version at connect; ask old apps to update | `X-Protocol-Version` / `?v=` -> HTTP 426 `protocol_unsupported`; client sends version | Done |
| Permissions are a u64 bitset computed in `protocol`, enforced only on the server | `protocol/src/permissions.rs`; Worker/Hub enforce; client only hides/disables controls | Done |
| Never render HTML; small Markdown subset into styled text | `protocol/src/markdown.rs` -> `MarkdownSpan`; UI renders plain `Text` | Done |
| Links limited to `http(s)` and confirmed before opening | Protocol link validation (`validation.rs`); the UI renders messages as plain text and does not auto-open links | Partial (no clickable links in the chat view) |
| Check cache/offline, reconnect without losing messages | SQLite cache, outbox, gateway replay/resync | Done |

## Transport layer and P2P backup

| Requirement | Implementation | Status |
| --- | --- | --- |
| Rest of app asks transport to send/receive; does not know the path | `ClientHandle`/`actions.rs` with `BackupEngine`; transport switching lives in `p2p.rs` | Done |
| Text backup: P2P group messages, drop duplicates by ID | `p2p.rs` signed envelopes, verification, dedupe queue, store-and-forward | Partial: logic + tests with in-process transport; real `iroh` adapter not bundled |
| Voice backup: P2P audio mesh | Not bundled (no audio engine) | Partial / not bundled |
| Screen share backup: P2P, 1-2 viewers | Not bundled | Partial / not bundled |
| Switch at 80% quota notice, on quota error, or 3 failed requests | `quota.rs` + `p2p.rs` switch rules; demo toggle `DemoSetBackup` | Done (control plane) |
| Switch back when the limit resets and upload P2P messages | `p2p.rs` restore path + `POST /v1/sync` backfill | Done (control plane) |
| Each device has its own key pair; friends accept only saved member keys | `p2p.rs` `DeviceKey`, member key map; signing key stored in Credential Manager | Done |
| Every message signed by its author; only own send/react/edit work offline | `p2p.rs` signing payload + verification; admin actions wait for the server | Done (logic) |
| Offline friend gets messages when someone who has them is online | Store-and-forward queue in `p2p.rs` | Done (logic) |
| Optional later: P2P voice first to save LiveKit minutes | Not implemented | Not in v1 |

## Security

| Requirement | Implementation | Status |
| --- | --- | --- |
| TLS everywhere; `workers.dev` TLS by default | HTTPS/WSS endpoints; `reqwest` rustls + `tokio-tungstenite` rustls | Done |
| WebRTC media encryption / LiveKit E2EE | Provided by LiveKit Cloud for media; E2EE key distribution not implemented | Not in v1 |
| Firebase rate-limits passwords; Worker rate-limits sending/uploads | Firebase backend + `hub.rs` rate limits | Done |
| Upload cap, server filenames, download headers, permission re-check | `worker/src/files.rs`, `routes.rs` | Done |
| No HTML rendering; Markdown subset | `protocol/src/markdown.rs`; Slint plain text | Done |
| Confirm before opening links | Not surfaced in the UI (plain text messages) | Partial |
| `cargo audit` and `cargo deny` in CI | `.github/workflows/ci.yml` security job, `deny.toml` | Done |
| Sensitive values never in plain files | Refresh token, device ID, signing key via `SecretStore` -> Windows Credential Manager; `.dev.vars` git-ignored | Done |

## Free hosting and operations

| Requirement | Implementation | Status |
| --- | --- | --- |
| Works on free plans (Firebase Spark, Workers free, LiveKit Build, GitHub Actions) | `docs/WORKER.md`, `wrangler.toml`, `.dev.vars.example`, deploy workflow | Done (deployment itself needs the user's accounts) |
| Deploy from GitHub Actions with encrypted secrets | `.github/workflows/deploy-worker.yml` | Done |
| Owner-only backup export | `GET /v1/spaces/{id}/export`; UI does not expose an export button yet (API only) | Partial |
| Installer and updates (Velopack), portable zip | `.github/workflows/release.yml` (portable zip + best-effort Velopack); not built in this repository run | Partial |
| Code signing (SignPath Foundation) | Not configured; unsigned binaries trigger SmartScreen | Not in v1 |

## Testing, build order and risks

| Architecture item | Implementation | Status |
| --- | --- | --- |
| Unit tests: permissions, protocol round trips, sync logic | `protocol/tests/wire.rs` + unit tests; `client-core` unit tests (`p2p`, `sync`, `cache`, `auth`, `transport`, `voice`) | Done |
| Headless client tests (demo + cloud mock + offline) | `client-core/tests/{demo_e2e,cloud_mock,secrets_and_offline}.rs` | Done |
| Server integration tests against a staging Worker | Not included (needs a deployed Worker); a local mock covers the client side | Not in repo |
| Headless load bot on client-core | Not included | Not in v1 |
| Network fault tests (pull cable, restart server mid-send) | Mock reconnect + offline outbox tests cover reconnect logic; no physical network tests | Partial |
| 8-hour soak test | Not included | Not in repo |
| Backup switch tests (no lost/doubled messages) | Demo backup switch test + P2P/outbox dedupe tests | Partial (in-process) |
| P2P between two home networks | Requires the real `iroh` adapter | Not in v1 |
| Phase 0-8 build order | Phases 1-4 and 7 (control plane) are represented; phase 5 (real screen share), phase 8 (P2P voice) need native media/`iroh` | Partial |

## Hosting and runtime notes

- The desktop app is in `crates/client`; run `cargo run -p blakevoicex-client --release` in
  demo mode (no credentials needed) or set `BLAKEVOICEX_SERVER_URL` and
  `BLAKEVOICEX_FIREBASE_API_KEY` for cloud mode.
- The Worker builds for `wasm32-unknown-unknown` with `worker-build` (`wrangler.toml`).
- On this development machine, Rust's GNU toolchain needs `%LOCALAPPDATA%\w64devkit\bin` on
  `PATH` for linking; `scripts/check.ps1` adds it automatically.

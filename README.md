# BlakeVoiceX

A lightweight native Windows chat and voice app written in Rust: **Slint** for the UI,
**Firebase Authentication** for login, a **Cloudflare Worker + SQLite Durable Object** hub for
text, and **LiveKit Cloud** for voice and screen share. A signed P2P backup path is designed to
take over before free-plan limits run out.

> **Project status:** early implementation, runnable in demo mode. The protocol crate, headless
> client core (with a full local demo mode), Cloudflare Worker backend and native Slint desktop
> app (sign-in, spaces, channels, chat, voice lounge, members, settings/About) are in this
> repository. LiveKit media transport and iroh P2P links are represented by pluggable interfaces
> and control-plane logic in this build; see [Current limitations](#current-limitations). The
> detailed design lives in [`docs/BlakeVoiceX-Architecture.pdf`](docs/BlakeVoiceX-Architecture.pdf).

## Try it now (demo mode, no accounts needed)

Demo mode runs the full UI against an in-process backend with seeded spaces, channels,
messages, members, presence, typing, replies, reactions, and simulated voice. It needs no
Firebase, Cloudflare or LiveKit credentials.

```powershell
# This machine's Rust GNU toolchain needs w64devkit for linking:
$env:PATH = "$env:LOCALAPPDATA\w64devkit\bin;$env:PATH"

cargo run -p blakevoicex-client --release
```

On the sign-in screen use the demo credentials shown there (for example
`mikey@example.com` / `demo1234`), or create an account with any email and a password of at
least 6 characters. The client starts in demo mode unless cloud mode is configured through
environment variables:

| Variable | Meaning |
|---|---|
| `BLAKEVOICEX_SERVER_URL` | Deployed Worker URL, e.g. `https://blakevoicex.example.workers.dev` |
| `BLAKEVOICEX_FIREBASE_API_KEY` | Firebase Web API key (Identity Toolkit) |
| `BLAKEVOICEX_LIVEKIT_URL` | Optional LiveKit Cloud URL shown in Settings |
| `BLAKEVOICEX_DEMO` | Set to `0` to force cloud mode; set to `1` to force demo mode; by default cloud mode is used when both variables above are present |

## Repository layout

```
BlakeVoiceX/
├── Cargo.toml                  One Cargo workspace, four crates
├── crates/
│   ├── protocol/               Shared wire types, permissions, validation, Markdown subset
│   ├── worker/                 Cloudflare Worker + SQLite Durable Object hub
│   ├── client-core/            Headless client: auth, state, sync, SQLite cache, transport, voice control, demo backend
│   └── client/                 Slint desktop app (`ui/app.slint`) + Rust shell (`src/main.rs`, `bridge.rs`, `platform.rs`): Windows integration (tray, single instance, Credentials, hotkeys)
├── migrations/                 Durable Object SQLite schema
├── wrangler.toml               Worker, Durable Object binding and migration
├── docs/                       Architecture PDF + implementation notes
├── scripts/                    Local check/build helpers
└── .github/workflows/          CI, Worker deploy, and Windows release
```

The dependency direction is strictly one-way:

```
protocol  <──  worker
    ^
    └──────  client-core  <──  client (Slint UI + Windows shell)
```

- **`protocol`** has no I/O. Both the Worker and the client use the same types, permission
  computation, validation and Markdown subset parser.
- **`worker`** verifies Firebase ID tokens at the edge with Web Crypto, then forwards requests
  to one SQLite-backed Durable Object (`Hub`) that stores everything and holds hibernating
  WebSockets.
- **`client-core`** has no UI code. It owns a dedicated Tokio runtime (two worker threads), a
  dedicated SQLite thread and bounded channels. The UI sends commands in and renders immutable
  state snapshots out.
- **`client`** contains only Slint UI, the Windows shell (credential storage in Windows
  Credential Manager, single-instance mutex, tray, global push-to-talk hotkey), and logging.

## Architecture at a glance

```
+--------------------- BlakeVoiceX client ---------------------+
| Slint UI  <── Command / StateChange ──>  client-core          |
|                                             │  SQLite cache    |
|                                          Transport layer      |
+------------------|-------------------|-------------------|----+
                   │ text              │ voice, screen     │ backup
          +--------v---------+  +------v--------+  +-------v--------+
          | Cloudflare       |  | LiveKit Cloud |  | Friends' PCs   |
          | Worker + Hub DO  |  | (tokens only  |  | (signed P2P,   |
          | + SQLite         |  |  from server) |  |  iroh planned) |
          +------------------+  +---------------+  +----------------+
Sign-in: app <── Firebase Authentication REST API (passwords never reach our server)
```

- **Permissions** are a `u64` bitset (`VIEW`, `SEND`, `MANAGE_MESSAGES`, `CONNECT`, `SPEAK`,
  `SHARE_SCREEN`, `KICK`, `BAN`, `MANAGE_CHANNELS`, `ADMINISTRATOR`). They are computed by
  `protocol` so client and server agree, and enforced only by the Worker/Hub.
- **Message IDs** are client-created ULIDs, so retries, REST echoes and P2P copies deduplicate
  by ID.
- **Reliability**: WebSocket heartbeat every 30 s (edge-answered Ping/Pong so the Durable Object
  can sleep), jittered exponential reconnect capped at 30 s, numbered gateway events with a
  replay log and explicit `ResyncRequired`, and a SQLite outbox that keeps unsent messages until
  confirmed.
- **Quotas**: server counts requests and rows written daily and estimates voice minutes /
  receives download reports monthly. At 80% of the free-plan allowance it broadcasts a
  `TransportMode` instruction; clients also switch locally on quota errors or three consecutive
  failures, and switch back when the window resets.
- **Security**: TLS everywhere; Firebase token signature/audience/issuer/expiry checked at the
  Worker; verified email required; server-side rate limits, 1 MB attachment cap, server-generated
  storage names, forced attachment downloads, channel permission checked on every download;
  messages never rendered as HTML; links limited to `http(s)` and confirmed before opening;
  device signing keys and refresh tokens held in Windows Credential Manager (never plain files).

See [`docs/ARCHITECTURE_IMPLEMENTATION.md`](docs/ARCHITECTURE_IMPLEMENTATION.md) for a
requirement-to-code map, [`docs/WORKER.md`](docs/WORKER.md) /
[`docs/CLIENT_CORE.md`](docs/CLIENT_CORE.md) for crate-level details, and
[`docs/UI_CONTRACT.md`](docs/UI_CONTRACT.md) for the Slint UI <-> Rust shell boundary.

## Building and testing

```powershell
$env:PATH = "$env:LOCALAPPDATA\w64devkit\bin;$env:PATH"

# Protocol unit tests (permissions, validation, Markdown, frames)
cargo test -p blakevoicex-protocol

# Headless client core tests (cache, outbox, P2P logic, demo flows)
cargo test -p blakevoicex-client-core

# Native Slint client
cargo build -p blakevoicex-client --release

# Cloudflare Worker (wasm target)
rustup target add wasm32-unknown-unknown
cargo check -p blakevoicex-worker --target wasm32-unknown-unknown
```

`./scripts/check.ps1` runs the whole local suite. CI runs on Windows (tests + release build),
Linux (Worker wasm build) and runs `cargo audit` / `cargo deny check`.

## Deploying the cloud backend

1. Create a Firebase project with Email/Password sign-in enabled. Copy the Web API key.
2. Create a Cloudflare account (free plan) and a LiveKit Cloud project (free Build plan).
3. Install Wrangler and `worker-build`, then set secrets and deploy from the repository root:

   ```powershell
   wrangler secret put FIREBASE_PROJECT_ID
   wrangler secret put LIVEKIT_URL
   wrangler secret put LIVEKIT_API_KEY
   wrangler secret put LIVEKIT_API_SECRET
   wrangler deploy
   ```

   See [`docs/WORKER.md`](docs/WORKER.md) for local `.dev.vars` testing and the optional
   `DEV_AUTH_BYPASS=1` local-only mode (never enable it in production).
4. Launch the client with `BLAKEVOICEX_SERVER_URL` and `BLAKEVOICEX_FIREBASE_API_KEY` set.
5. Authenticate the first profile with a verified Firebase email. The app asks for a username on
   first sign-in.

GitHub Actions can run the deploy (`.github/workflows/deploy-worker.yml`) and Windows releases
(`.github/workflows/release.yml`) once repository secrets are configured.

## Current limitations

- **Voice and screen media**: the Worker issues scoped LiveKit tokens and the client core
  tracks voice state, mute/deafen, push-to-talk and screen-share flags. The native LiveKit media
  engine (WebRTC audio, Opus, WASAPI echo cancellation) and `windows-capture` screen capture are
  not compiled into the default build; they sit behind interfaces for a later phase. Demo mode
  simulates voice participants so the UI and state flow are fully usable.
- **P2P backup**: message signing, verification, dedupe, store-and-forward queues and transport
  switching are implemented and tested with an in-process/plug-in transport. A real `iroh`
  network adapter, P2P audio mesh and P2P screen share are not bundled in this build.
- **UI surface**: messages render plain text with a quick-reaction bar (reactions are shown as a
  text summary); links are not clickable; one attachment chip per message opens the first
  attachment. Tray icon is best effort and closing the window exits the app.
- **Installer signing**: release workflow produces a portable zip and attempts a Velopack
  package. Unsigned Windows binaries trigger SmartScreen; SignPath Foundation signing is a
  later step.
- **Scale**: one global Durable Object hub is intentional for the free plan and a small
  community. There is no federation, mobile app, bots/plugins, threads or end-to-end text
  encryption in version 1.

## Slint license

The native UI is built with [Slint](https://slint.dev). Slint is used under its
royalty-free license for desktop applications, with attribution shown via the `AboutSlint`
widget in the app's About/Settings screen. The GPLv3 option is also compatible with this
repository's open-source development. See `THIRD_PARTY_NOTICES.md`.

## License

BlakeVoiceX source code is released under the [MIT License](LICENSE).

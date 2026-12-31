# BlakeVoiceX client core (`crates/client-core`)

Headless brain of the desktop app: auth, state, sync, cache, transport, voice control, the
P2P backup engine and a full local demo backend. It has no UI code, so it can be tested
headlessly and replaced independently of Slint.

```
crates/client-core/src/
  lib.rs         Public API re-exports (ClientHandle, Command, UiState, ClientConfig, ...)
  core.rs        ClientHandle + single-owner actor loop, background events, command dispatch
  commands.rs    Command enum: every mutation the UI can request
  state.rs       UiState and the view structs the UI renders (plain data, serde-able)
  project.rs     Pure projection from internal state to UiState (no I/O)
  actions.rs     Shared command flows: spaces, channels, invites, DMs, voice, presence, outbox
  events.rs      Event handling: auth/session results, REST results, demo timers, gateway frames
  rest.rs        Typed REST client for every Worker endpoint (Bearer Firebase ID token)
  transport.rs   Gateway WebSocket task, reconnect backoff (jittered, capped at 30 s), heartbeat
  sync.rs        Outbox classification and retry helpers
  cache.rs       SQLite cache on a dedicated thread: messages, outbox, read states, transport, ...
  auth.rs        Firebase Authentication REST client and token management
  cloud.rs       Cloud-mode orchestration: spawns network calls, generation-tagged results
  demo.rs        Seeded demo content (spaces, channels, members, messages, replies, reactions)
  demo_flow.rs   In-process demo flows over the seeded snapshot + SQLite cache
  p2p.rs         P2P backup engine: device keys, signed messages, dedupe, store-and-forward,
                 transport switching rules (limit reset, 80% quota, 3 failures in a row)
  voice.rs       Voice control state: join/leave, mute, deafen, push-to-talk, screen share
  secrets.rs     SecretStore trait + MemorySecretStore; keys: refresh_token, device_signing_key,
                 device_id
  config.rs      ClientConfig / ClientMode (Demo or Cloud(CloudConfig))
  error.rs       CoreError with `user_message()`
  util.rs        Small pure helpers (ULID/time, deterministic author colors, ...)
```

## Public API

```rust
use blakevoicex_client_core::{ClientConfig, ClientHandle, Command, UiState};
use std::sync::Arc;

let config = ClientConfig::demo(cache_dir);              // or ClientConfig::cloud(url, key, cache_dir)
let secrets: Arc<dyn SecretStore> = /* CredentialStore or MemorySecretStore */;
let client = ClientHandle::spawn(config, secrets)?;      // owns a 2-worker Tokio runtime + cache thread
client.send(Command::SignIn { email, password })?;       // bounded queue (256), never blocks
let state: Arc<UiState> = client.state();                // latest coalesced snapshot
let mut rx = client.subscribe();                         // watch::Receiver<Arc<UiState>>, `changed().await`
```

- **One actor owns all mutable state.** UI commands arrive on a bounded `tokio::mpsc` channel;
  background tasks (auth, REST, gateway, demo timers) report back as generation-tagged
  `CoreEvent`s, so results from before a sign-out are dropped.
- **State is coalesced** over a `tokio::sync::watch` channel. After every change the actor
  projects a fresh `UiState` in `project.rs` and publishes it; a slow UI always sees the latest
  snapshot and never grows a queue.
- **No panics across the boundary.** `ClientHandle::send` returns `CoreError::Busy` or
  `CoreError::Shutdown`; errors that reach the UI use `CoreError::user_message()`.

### `UiState` (view model)

`auth: AuthView` (`Restoring`, `SignedOut`, `NeedsUsername`, `SignedIn`), `connection:
ConnectionView` (`state`, `detail`, per-service `transport: Vec<TransportMode>`), `me`,
`spaces`, `channels` (active space text + voice), `dms`, `active_space`, `active_channel`,
`messages` (oldest first, loaded window), `has_more_messages`, `members`, `typing`, `voice:
VoiceView`, `pending_attachments`, `toast`, `invite`, `permissions` (effective channel
permissions from the server), `current_space_name`, `active_channel_name`,
`active_channel_kind`, `unread_total`, `unread_by_space`.

## Demo mode (default, no accounts)

Demo mode is on unless `BLAKEVOICEX_SERVER_URL` and `BLAKEVOICEX_FIREBASE_API_KEY` are both set
(and `BLAKEVOICEX_DEMO` is not truthy). It seeds `sp_ hq` / `sp_game` with text and voice
channels, direct messages, members (Maya, Jon, Rin), replies, reactions, presence, unread
counts and transport modes into the SQLite cache, then serves every command in-process.

- Sign in with `mikey@example.com` / `demo1234` (any email plus a 6+ character password also
  creates a local account and goes to the username step).
- Invite code `DEMO01` joins the second space.
- Voice channels simulate participants, mute/deafen/push-to-talk/screen-share and speaking
  rings without any network or audio device.
- Settings has **Simulate backup mode** (forces the P2P text path and shows the backup banner)
  and **Simulate incoming message** (an auto-reply arrives in the active text channel).

## Cloud mode

Configure with environment variables (read by the desktop shell, not by this crate):

| Variable | Meaning |
| --- | --- |
| `BLAKEVOICEX_SERVER_URL` | Deployed Worker URL |
| `BLAKEVOICEX_FIREBASE_API_KEY` | Firebase Web API key (Identity Toolkit) |
| `BLAKEVOICEX_DEMO` | `1`/`true` forces demo; `0` forces cloud when the two variables above are set |
| `BLAKEVOICEX_LIVEKIT_URL` | Optional LiveKit URL shown in Settings |

Flow: `Restoring` tries the refresh token from `SecretStore`; failure shows `SignedOut`.
`SignIn`/`SignUp` call Firebase REST, then `POST /v1/session` creates the profile (first sign-in
goes to `NeedsUsername`). The gateway WebSocket (`/v1/gateway?since=<seq>`) delivers
MessagePack events; missed events replay from the log or arrive as `ResyncRequired`, which
triggers a refresh. Message IDs are client-created ULIDs, so REST retries, gateway echoes and
P2P copies deduplicate by ID. The persistent outbox keeps unsent messages until confirmed.

## Cache

SQLite (WAL) in `<cache_dir>/cache.sqlite` on one dedicated thread. Tables cover spaces,
channels, members, messages, reactions, attachments metadata, read states, an outbox, the
gateway sequence and transport modes. Downloaded attachments go to `<cache_dir>/attachments`.
The cache is a local mirror: the server stays the source of truth for permissions and admin
actions.

## P2P backup engine

`p2p.rs` implements the signed backup rules from the architecture document: per-device Ed25519
keys (private key in `SecretStore`), canonical signing payloads, author-signature verification,
dedupe by message ID, store-and-forward queues for offline members, and the switch rules
(80% quota notice, quota error, three consecutive request failures, switch back on limit
reset). Cloud-mode transport switching reacts to `TransportMode` events from the hub. The real
`iroh` network adapter is not bundled in this build; the engine is exercised through its
in-process transport and tests.

## Voice control

`voice.rs` tracks your participation: join/leave, mute, deafen, push-to-talk and screen share.
In cloud mode the core asks the Worker for a scoped LiveKit token
(`POST /v1/channels/{id}/voice`) and pushes self-state updates over REST. In demo mode the
session is simulated. **No audio capture, Opus codec or LiveKit native SDK is compiled into
this crate**; `NO_MEDIA_ENGINE_WARNING` explains this in the voice bar, and the UI shows it
honestly. Webhooks from LiveKit are handled by the Worker/Hub.

## Tests

- `tests/demo_e2e.rs` — full demo flows through `ClientHandle`: sign-in, spaces, channels,
  messages, replies, edits, reactions, DMs, invites, voice simulation, backup switching.
- `tests/cloud_mock.rs` — cloud mode against a local mock HTTP + WebSocket server (auth,
  session, gateway events, reconnect, REST errors).
- `tests/secrets_and_offline.rs` — secret store behaviour and offline outbox replay.
- Unit tests inside `cache.rs`, `p2p.rs`, `sync.rs`, `auth.rs`, `transport.rs`, `voice.rs`.

Run with `cargo test -p blakevoicex-client-core`.

## Known limitations

- Native LiveKit media (WebRTC audio, WASAPI echo cancellation) and `windows-capture` screen
  capture are not compiled in; voice and screen share are control-plane only in cloud mode
  and simulated in demo mode.
- The real `iroh` adapter and P2P audio mesh are not bundled; P2P control-plane logic is
  implemented and tested in-process.
- One global Durable Object hub; no federation, threads, bots, or end-to-end text encryption
  in version 1.

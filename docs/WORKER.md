# BlakeVoiceX Worker and Durable Object Hub

Cloudflare Worker (`crates/worker`) that fronts a single global SQLite Durable Object named
`global` (class `Hub`). The Worker terminates CORS, Firebase authentication, and protocol
negotiation; the hub owns all durable state and real-time fan-out over hibernatable
WebSockets.

```
crates/worker/src/
  entry.rs   #[event(fetch)] edge entrypoint: CORS/health, auth, header hardening, DO forwarding
  auth.rs    Firebase RS256 verification via Web Crypto + Google JWKS (cached)
  db.rs      SQLite schema bootstrap, bound-parameter queries, permission resolution
  hub.rs     Durable Object: request dispatch, quota, rate limits, gateway, presence, fan-out
  routes.rs  All REST handlers from blakevoicex_protocol::rest
  voice.rs   LiveKit HS256 JWT minting + webhook verification (pure, host-tested)
  files.rs   Upload size/filename/content-type validation + forced-download headers (pure)
  quota.rs   UTC windows, monthly totals, 80% threshold and transport modes (pure, host-tested)
  ids.rs     ULID encoding helpers (pure, host-tested)
  cors.rs    CORS header helper (pure, host-tested)
  http.rs    AppError -> ApiErrorBody JSON, body parsing, header/query helpers
  util.rs    Clock, Web Crypto randomness, env access, ULID/invite generation
```

`lib.rs` only compiles the `worker`-dependent modules on `wasm32`; the pure modules above
compile and run on the host so `cargo test -p blakevoicex-worker` needs no wasm runner.

## Routes

Every endpoint listed in `crates/protocol/src/rest.rs` is implemented (no stubs):

| Method | Path | Status / notes |
| --- | --- | --- |
| GET | `/v1/health` | Implemented at the Worker edge and in the hub; no auth |
| POST | `/v1/session` | Creates profile on first sign-in (username required), upserts device, returns snapshot |
| POST | `/v1/spaces` | Creates space + `general` (text) + `lounge` (voice) + `@everyone` default role + owner member |
| POST | `/v1/spaces/join` | Invite code, expiry, ban and duplicate-member checks; returns visible channels/members/roles/users |
| POST | `/v1/spaces/{id}/channels` | `MANAGE_CHANNELS`; text or voice only |
| POST | `/v1/spaces/{id}/invites` | Space members; default 7 days, max 30 days |
| PATCH | `/v1/spaces/{id}/members/{user_id}` | `ADMINISTRATOR`; assigns a role from the same space |
| DELETE | `/v1/spaces/{id}/members/{user_id}` | `KICK`; owner cannot be kicked |
| POST | `/v1/spaces/{id}/bans` | `BAN`; owner cannot be banned; removes membership; banned users cannot rejoin |
| DELETE | `/v1/spaces/{id}/bans/{user_id}` | `BAN` |
| POST | `/v1/spaces/{id}/roles` | `ADMINISTRATOR` |
| PATCH | `/v1/roles/{id}` | `ADMINISTRATOR`; default `@everyone` role is protected |
| DELETE | `/v1/roles/{id}` | `ADMINISTRATOR`; default role and assigned roles are protected |
| PUT | `/v1/channels/{id}/overwrites` | `MANAGE_CHANNELS` (effective channel permission); DMs rejected |
| DELETE | `/v1/channels/{id}/overwrites/{kind}/{target_id}` | `MANAGE_CHANNELS`; `kind` = `role`/`user` |
| POST | `/v1/dms` | Idempotent pair lookup, creates DM + two `dm_members` rows |
| GET | `/v1/channels/{id}/messages` | `VIEW`; `before` ULID + `limit` (default 50, max 100), ascending page |
| POST | `/v1/channels/{id}/messages` | `VIEW`+`SEND`; idempotent retry, reply + attachment + signature validation, broadcast |
| PATCH | `/v1/messages/{id}` | Author only; `VIEW`+`SEND`; updates `edited_at`; broadcast |
| DELETE | `/v1/messages/{id}` | Author or `MANAGE_MESSAGES`; deletes reactions/attachments/message; broadcast |
| POST | `/v1/messages/{id}/reactions` | `VIEW`+`SEND`; returns hydrated message with grouped reactions |
| DELETE | `/v1/messages/{id}/reactions/{emoji}` | `VIEW`; percent-encoded emoji; returns hydrated message |
| PUT | `/v1/channels/{id}/read` | `VIEW`; message must belong to the channel |
| POST | `/v1/channels/{id}/typing` | `VIEW`+`SEND`; ephemeral `Typing` to channel viewers except sender, 204 |
| POST | `/v1/sync` | Own-author P2P backfill; max batch, ULID/text/signature/permission checks, dedupe, broadcast accepted |
| POST | `/v1/channels/{id}/files` | `VIEW`+`SEND`; raw bytes ≤ 1 MB; `X-File-Name` sanitized; 201 `Attachment` |
| GET | `/v1/attachments/{id}` | `VIEW` re-checked on every download; bytes as forced attachment, `nosniff` |
| POST | `/v1/channels/{id}/voice` | Voice channel + `CONNECT`; LiveKit token with `SPEAK`/`SHARE_SCREEN` grants |
| PATCH | `/v1/channels/{id}/voice` | `CONNECT` + active session; updates muted/deafened/speaking/screen_sharing |
| DELETE | `/v1/channels/{id}/voice` | Leaves voice, accounts participant-seconds, broadcasts |
| POST | `/v1/voice/webhook` | LiveKit HS256 webhook verified in the hub (no Firebase auth) |
| POST | `/v1/usage/report` | Adds `download_bytes` and evaluates quota |
| GET | `/v1/usage` | Last 30 daily rows, quota limits, current transport modes |
| GET | `/v1/spaces/{id}/export` | Owner only; returns `ExportBundle` |
| GET | `/v1/gateway?since=<seq>` | WebSocket upgrade; MessagePack `Ready` + replay or `ResyncRequired` |

All errors are `ApiErrorBody` JSON (`{"error":{"code":...,"message":...}}`). Unknown routes
return 404; known paths with the wrong verb return 405.

## Authentication and header hardening

1. The Worker checks protocol version (`X-Protocol-Version` header or `?v=` query) for all
   authenticated `/v1/*` routes before auth or upgrade. Unsupported versions get HTTP 426
   `protocol_unsupported`. Missing version is treated as current for backward compatibility.
2. Firebase ID tokens are verified at the edge with Web Crypto RS256 against Google's JWKS
   (`https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com`).
   The JWKS is cached in the isolate until `Cache-Control: max-age` (clamped 60 s – 24 h); an
   unknown `kid` triggers one forced refresh.
3. Claims enforced: `alg == RS256`, `exp` strictly in the future, `iat` not more than 5
   minutes ahead and not after `exp`, `aud == FIREBASE_PROJECT_ID`,
   `iss == https://securetoken.google.com/<FIREBASE_PROJECT_ID>`, non-empty `sub`, and
   `email_verified == true`. Missing/invalid tokens return 401 `invalid_token`/`unauthorized`;
   unverified email returns 403 `email_not_verified`.
4. The Worker strips every client-supplied `x-auth-*` header from the forwarded request, then
   sets `x-auth-user-id` and `x-auth-email` from the verified token. The Durable Object trusts
   only those headers and never reads the bearer token.
5. `/v1/health` and `OPTIONS` preflights need no auth. `/v1/voice/webhook` skips Firebase auth
   and is authenticated by LiveKit's own HS256 webhook JWT in the hub.

### Local development bypass

`DEV_AUTH_BYPASS=1` is honored **only** when the request host is `localhost`, `127.0.0.1`, or
`::1`; any other host logs a warning and falls through to real Firebase verification. In bypass
mode `Authorization: Bearer dev:<user_id>[:<email>]` impersonates that user, and any other
non-empty bearer token maps to `dev-user` / `dev@localhost`.

## Permissions

Effective channel permissions are always recomputed server-side from SQLite with
`blakevoicex_protocol::compute_permissions`:
role base permissions (owner/administrator → all bits) followed by channel overwrites in the
order default-role, member role, member-specific; overwrites can never grant `ADMINISTRATOR`.
DMs grant all permissions only to their `dm_members`; non-members get 404 for channels/spaces.

* `VIEW`: history, attachments, read state, reactions removal.
* `VIEW` + `SEND`: posting/editing messages, adding reactions, typing, uploads, P2P sync.
* `CONNECT` / `SPEAK` / `SHARE_SCREEN`: joining voice and LiveKit publish grants.
* `KICK`, `BAN`, `MANAGE_CHANNELS`, `ADMINISTRATOR`: moderation, channel/overwrite management,
  roles and member role assignment.
* The space owner can never be kicked or banned and always resolves to all permissions.
* Bans remove membership (blocking every channel immediately) and block rejoin via invite.
* The default `@everyone` role cannot be modified or deleted; roles still assigned to members
  cannot be deleted.

## Messages, sync, and files

* `POST /v1/channels/{id}/messages` validates ULID id, normalized text, reply target (same
  channel), up to 4 unbound attachments in the same channel, and optional base64 signature via
  `validate_signature`. Reusing an existing id with the same author/channel/text returns 200 and
  the stored message without counting a write or emitting a duplicate event; differing content
  returns 409 `conflict`. New messages return 201 and broadcast `MessageCreatedOrUpdated`.
* Reactions add/remove return the full hydrated `Message` with grouped reactions and broadcast
  the update only when the reaction set actually changed.
* `POST /v1/sync` accepts at most `MAX_SYNC_BATCH` messages. Each message is checked for
  `author_id == caller`, valid ULID, text channel, `VIEW`+`SEND`, normalized text, reply target
  (existing in the same channel or accepted earlier in the batch), valid signature, and positive
  `created_at`. Identical existing rows are accepted and deduped without a new write/event;
  differing rows are rejected. Accepted new messages are logged and broadcast. Rejections carry
  per-message reasons in `SyncResponse.rejected`. Sync stores text messages and signatures only;
  embedded attachments/reactions in the sync DTO are not persisted.
* Uploads reject declared or actual size above 1 MB with 413 `payload_too_large`, sanitize the
  filename from `X-File-Name`, normalize the stored content type for metadata, and store bytes
  in SQLite. Downloads always return `Content-Type: application/octet-stream`,
  `Content-Disposition: attachment; filename="..."`, `X-Content-Type-Options: nosniff`, and
  `Cache-Control: private, no-store`, re-checking channel `VIEW` each time.

## Voice (LiveKit)

Env required: `LIVEKIT_URL`, `LIVEKIT_API_KEY`, `LIVEKIT_API_SECRET`. Missing configuration
returns 503 `voice_unavailable` with a message naming the missing configuration.

`POST /v1/channels/{id}/voice` mints an HS256 LiveKit JWT: `iss` = API key, `sub` = user id,
`name` = username, `nbf` = now, `exp` = now + 15 minutes, and
`video = { roomJoin: true, room: "voice-<channel_id>", canPublish, canSubscribe: true,
canPublishData: true }`. `canPublish` is true when the user has `SPEAK` or `SHARE_SCREEN`; when
only one is granted, `canPublishSources` restricts publishing to `microphone` or
`screen_share`. Joining upserts `voice_sessions`, moves the user out of any other voice channel
(accounting elapsed seconds), and broadcasts an ephemeral `VoiceState` to channel viewers.

`PATCH` updates self state and broadcasts; `DELETE` removes the row, adds elapsed
participant-seconds to today's usage, broadcasts, and quota is re-evaluated. Leaving another
channel or a LiveKit webhook also accounts elapsed seconds. The webhook verifies the HS256 JWT
(`Authorization: Bearer ...`, expiry with 60 s leeway) and requires its `sha256` claim to match
the standard-base64 SHA-256 of the raw body; it optionally checks `iss == LIVEKIT_API_KEY`. It
handles `participant_left`, `participant_joined`, and `room_finished`
(camelCase variants too), acknowledges other events with `{"ok":true}`, and never panics on
malformed payloads.

## Gateway

`GET /v1/gateway` requires `Upgrade: websocket` (otherwise 400) and at most
`MAX_HUB_CONNECTIONS` (256) live sockets (otherwise 429). Protocol negotiation happens before
upgrade.

* A fresh `Ready` frame (MessagePack, named fields, `seq = 0`, not logged) carries a fresh
  `Snapshot` and `latest_seq`.
* `since` omitted: `replay_from_seq = None`.
* `since` equal to `latest_seq`: `replay_from_seq = Some(since)` with no replay frames.
* `since` within retained history (contiguous `event_log_after(since)` from `since+1` through
  `latest_seq`): `replay_from_seq = Some(since)`, followed by the stored frames with `seq > since`.
* `since` older than retained history or ahead of `latest_seq`: `replay_from_seq = None`
  followed by an ephemeral `ResyncRequired` frame with a reason.

Logged broadcasts (monotonic `seq` stored in `meta.next_seq`, frame stored in `event_log`,
capacity `EVENT_LOG_CAPACITY = 512`) fan out to currently connected sockets after filtering by
the socket's attachment (user id) and current channel permissions/DM membership. Ephemeral
frames use `seq = 0` and are not replayed: `Typing` (to channel viewers except sender),
`Presence` (online/offline approximate), `VoiceState`, `ResyncRequired`. `Ready` is sent only
to the new socket. Client-to-server WebSocket messages are ignored; `websocket_close` replies to
the close handshake and emits offline presence when the user's last socket disconnects.

Hibernation safety: the only per-connection state is `WsAttachment { user_id, email }`
serialized on the socket; every authorization, rate-limit, sequence, and snapshot decision is
recomputed from SQLite/meta. Rate-limit buckets live in DO memory only.

## Usage, quota, and transport modes

* Every authenticated request increments `usage_daily.requests` for the current UTC date.
* Every domain-modifying SQL statement executed through `Db::execute` increments
  `usage_daily.writes` for the current UTC date (`Db::internal_write` bookkeeping for meta,
  usage counters, and the event log is excluded).
* Voice elapsed participant-seconds and download attachment bytes (plus
  `POST /v1/usage/report` `download_bytes`) are tracked per UTC day.
* Reaching 80% (`QUOTA_SWITCH_PERCENT`) of daily requests or writes switches **text** to P2P;
  reaching 80% of monthly voice minutes (participant-seconds summed over the UTC month) or
  monthly download bytes switches **voice** to P2P. The mode's `until` is the next UTC midnight
  for text and the first instant of the next UTC month for voice (Unix ms).
* When a P2P mode's `until` elapses, the hub restores Cloud with reason `restored` and broadcasts
  a `TransportMode` event. Crossing a threshold likewise persists the modes in `meta` and
  broadcasts `TransportMode` (logged with monotonic `seq`).
* The hub keeps the remaining 20% margin as headroom and never rejects requests for quota;
  it only instructs clients to switch paths.

## Data storage

All durable state is in the DO's SQLite database (`state.storage().sql()`): `meta`, `users`,
`devices`, `spaces`, `channels`, `members`, `roles`, `overwrites`, `dm_members`, `messages`,
`reactions`, `attachments`, `invites`, `read_states`, `usage_daily`, `bans`, `voice_sessions`,
`event_log`. Schema bootstrap runs automatically in `Hub::new` via
`state.block_concurrency_while(...)`, so a fresh deployment needs no migration step.
`migrations/0001_init.sql` mirrors the same DDL for review/offline tooling.

## Rate limits

Sliding-window limits in DO memory: 30 messages per minute per user and 10 uploads per minute
per user; excess returns 429 `rate_limited`. Gateway connections are capped at 256 in total.
In-memory buckets reset when the Durable Object hibernates or restarts.

## Configuration

| Name | Where | Purpose |
| --- | --- | --- |
| `FIREBASE_PROJECT_ID` | `wrangler.toml` `[vars]` / `.dev.vars` | Firebase project for `aud`/`iss` verification |
| `LIVEKIT_URL` | `wrangler.toml` `[vars]` / `.dev.vars` | LiveKit server URL returned in `VoiceTokenResponse` |
| `LIVEKIT_API_KEY` | `wrangler secret put` / `.dev.vars` | LiveKit token `iss` and webhook issuer check |
| `LIVEKIT_API_SECRET` | `wrangler secret put` / `.dev.vars` | LiveKit HS256 signing/verification |
| `DEV_AUTH_BYPASS` | `.dev.vars` only | `1` enables local-only auth bypass on loopback hosts |
| `HUB` | `wrangler.toml` binding | Durable Object namespace bound to class `Hub` |

`.dev.vars` is already covered by the root `.gitignore` (`/.dev.vars` and `**/.dev.vars`);
`.dev.vars.example` is the committed template.

## Local development and deployment

Prerequisites: Rust with the `wasm32-unknown-unknown` target, Node.js/npm, and
`wrangler` + `worker-build` installed globally (not installed in this workspace).

```powershell
# one-time tooling (worker-build is a Cargo tool, not an npm package)
npm install -g wrangler
cargo install worker-build --version 0.10.0 --locked

# local dev (run from the repository root)
Copy-Item .dev.vars.example .dev.vars
wrangler dev

# deploy (set real vars in wrangler.toml and real secrets first)
wrangler secret put LIVEKIT_API_KEY
wrangler secret put LIVEKIT_API_SECRET
wrangler deploy
```

`wrangler.toml` sets `main = "crates/worker/build/index.js"` and
`[build] command = "cd crates/worker && worker-build --release"`. `worker-build` compiles the
`blakevoicex-worker` crate for wasm and writes the bundled JS glue to `crates/worker/build/`
(git-ignored).

## Verification

```powershell
$env:PATH = "C:\Users\MikeyKun!\AppData\Local\w64devkit\bin;$env:PATH"
cargo check -p blakevoicex-worker --target wasm32-unknown-unknown
cargo build -p blakevoicex-worker --target wasm32-unknown-unknown --release
cargo test -p blakevoicex-worker
```

The release artifact is `target/wasm32-unknown-unknown/release/blakevoicex_worker.wasm`.
`scripts/worker-check.ps1` runs all three and checks the artifact.

## Known limitations and notes

* No `wrangler`/`worker-build` was available in the build environment, so the Worker was not
  deployed or exercised in Miniflare; behavior is verified by wasm compilation and host unit
  tests of the pure modules plus review against protocol definitions.
* `Db::execute` counts one write per SQL statement. Multi-statement handlers therefore count
  each statement (e.g. message insert + each attachment bind), which is intentionally
  conservative for quota accounting.
* Voice duration is measured from hub join/leave/webhook events, not per-second LiveKit usage.
  A session left open without a leave call or webhook accrues seconds only when it is later
  removed (for example by the next join, disconnect event, or room_finished).
* `POST /v1/spaces/{id}/bans` accepts `delete_recent_secs` for protocol compatibility but does
  not delete messages; v1 keeps history on bans.
* P2P `/v1/sync` persists text content and signatures; embedded attachments/reactions in sync
  messages are ignored. Reaction/read-state/membership changes are not resumable gateway
  events; clients reconcile them via `Snapshot` on `Ready`/`POST /v1/session`.
* Gateway replay is all-or-nothing: if the log has any gap or does not cover `since`, the hub
  sends `ResyncRequired` instead of partial replay.
* CORS reflects the request `Origin` (or `*` when absent) without credentials; authentication is
  bearer-token based, and attachment downloads always force `Content-Disposition: attachment`.
* `DEV_AUTH_BYPASS=1` must never be set as a deployed variable; non-loopback hosts ignore it.

# BlakeVoiceX UI boundary contract (Slint UI <-> Rust shell)

This file is the frozen interface between `crates/client/ui/*.slint` (the UI) and
`crates/client/src/{main,bridge,platform}.rs` (the Rust shell). It exists so the UI and the
shell can be written in parallel. Do not rename anything here without updating both sides.

## Files and ownership

| Path | Owner | Purpose |
| --- | --- | --- |
| `crates/client/ui/app.slint` (+ modular `types.slint`, `tokens.slint`, `icons.slint`, `widgets.slint`, `message_row.slint`, `dialogs.slint`, `settings.slint`) | UI | Root `AppWindow`, all 12 Stitch screens, design tokens and vector icons |
| `crates/client/build.rs` | Shell | `slint_build::compile("ui/app.slint")` |
| `crates/client/src/main.rs` | Shell | Process start-up, logging, single instance, core spawn, event loop |
| `crates/client/src/bridge.rs` | Shell | `slint::include_modules!()`, `UiState -> AppWindow` mapping, callbacks -> `Command` |
| `crates/client/src/platform.rs` | Platform | Paths, logging, Credential Manager, single instance, PTT hotkey, tray, file dialog |
| `crates/client/Cargo.toml` | Shell | Dependencies (add the platform dependencies listed below) |

`bridge.rs` uses `slint::include_modules!()` and owns the generated `AppWindow` type.
`build.rs`:

```rust
fn main() {
    println!("cargo:rerun-if-changed=ui");
    slint_build::compile("ui/app.slint").expect("compile Slint UI");
}
```

## Slint root component

`crates/client/ui/app.slint` must export a component named `AppWindow` that inherits `Window`
and is the only top-level exported component. Everything below is a property, callback, or
exported struct on `AppWindow` itself (no globals are needed by Rust).

- Slint kebab-case names map to Rust snake_case: `auth-screen` -> `set_auth_screen` /
  `get_auth_screen`; callback `select-space` -> `on_select_space`.
- String values coming from Rust are never empty where a value is expected; use `""` for "none".
- The UI keeps its own local state (active auth tab, modal open flags, composer text, reply and
  edit targets, member list visibility, settings sheet, hovered row, toast timers inside Slint).
  It never stores chat data: it only renders the properties below and sends callbacks.

### Exported structs

```slint
export struct SpaceItem { id: string; name: string; initial: string; unread: int; active: bool; }
export struct ChannelItem { id: string; name: string; glyph: string; unread: int; active: bool; voice-count: int; dm-user-id: string; dm-initial: string; dm-color: color; dm-presence: string; }
export struct MemberItem { id: string; name: string; username: string; initial: string; color: color; role-name: string; role-tag: string; role-color: color; presence: string; online: bool; away: bool; is-me: bool; is-owner: bool; in-voice: bool; voice-channel: string; voice-speaking: bool; voice-muted: bool; voice-deafened: bool; }
export struct AttachmentItem { id: string; name: string; size-label: string; }
export struct MessageItem {
    id: string; author-name: string; initial: string; color: color; text: string; time: string;
    edited: bool; is-own: bool; pending: bool; failed: bool; grouped: bool;
    has-reply: bool; reply-author: string; reply-text: string;
    can-edit: bool; can-delete: bool;
    has-attachment: bool; attachment-id: string; attachment-name: string; attachment-size: string; attachment-extra: int; attachments-label: string;
    reactions-label: string; reaction-count: int;
    r0-emoji: string; r0-count: int; r0-mine: bool;
    r1-emoji: string; r1-count: int; r1-mine: bool;
    r2-emoji: string; r2-count: int; r2-mine: bool;
    r3-emoji: string; r3-count: int; r3-mine: bool;
}
export struct VoiceParticipantItem { id: string; name: string; initial: string; color: color; muted: bool; deafened: bool; speaking: bool; sharing: bool; is-me: bool; }
export struct RoleSummaryItem { id: string; name: string; color: color; member-count: int; perm-view: bool; perm-send: bool; perm-manage-messages: bool; perm-connect: bool; perm-speak: bool; perm-share-screen: bool; perm-kick: bool; perm-ban: bool; perm-manage-channels: bool; perm-admin: bool; }
```

`glyph` is `"#"` for text channels, a speaker glyph for voice channels and `"@"` for DMs.
Text channels are in `channels`, voice channels are in `voice-channels`, DMs are in `dms`;
all three use `ChannelItem` (`glyph` is `"#"`, a speaker glyph or `"@"`). `role-tag` is `"OWNER"`, `"MOD"` or `""` (Rust picks it from the role name:
owner -> `OWNER`, role name `mod`/`moderator` -> `MOD`). `reactions-label` is display text such
as `"👍 2  ❤️ 1"` (empty when no reactions); reactions are toggled through the per-message
quick-reaction bar. `attachments-label` is the first attachment as `"📎 name · size"`; extra
attachments append `" +N"`.

### Input properties (Rust -> UI)

Identity / mode:

| Property | Type | Values |
| --- | --- | --- |
| `mode-demo` | bool | true in demo mode |
| `mode-label` | string | `"Demo"` or `"Cloud"` |
| `server-host` | string | Worker host in cloud mode, `"local demo"` in demo |
| `app-version` | string | `"0.1.0"` |
| `ptt-key-label` | string | `"X"` |
| `hotkey-armed` | bool | true while the shell push-to-talk hotkey monitor is armed |
| `signed-in` | bool | true when auth == SignedIn (hides auth screens) |

Auth:

| Property | Type | Values |
| --- | --- | --- |
| `auth-screen` | string | `"restoring"`, `"signed-out"`, `"username"`, `"signed-in"` |
| `auth-busy` | bool | request in flight |
| `auth-error` | string | error text or `""` |
| `auth-notice` | string | notice text or `""` |
| `username-email` | string | email shown on the username step |

Profile:

| Property | Type | Values |
| --- | --- | --- |
| `me-name` | string | display name or username |
| `me-username` | string | username |
| `me-email` | string | email or `""` |
| `me-initial` | string | 1-2 uppercase initials |
| `me-color` | color | accent color |
| `me-presence` | string | `"online"`, `"away"`, `"dnd"`, `"offline"` |
| `unread-total` | int | total unread |

Connection:

| Property | Type | Values |
| --- | --- | --- |
| `connection-state` | string | `"disconnected"`, `"connecting"`, `"online"`, `"reconnecting"`, `"backup"` |
| `connection-label` | string | `Online`, `Connecting…`, `Reconnecting…`, `Backup mode`, `Offline` |
| `connection-detail` | string | detail or `""` |
| `backup-text` | bool | text transport is on the P2P backup path |
| `backup-voice` | bool | voice transport is on the P2P backup path |
| `backup-banner` | string | banner text when text backup is active, else `""` |
| `transport-text-label` | string | `"Cloud"`, `"P2P backup"` or `"Offline"` |
| `transport-text-detail` | string | detail or `""` |
| `transport-voice-label` | string | `"Cloud"`, `"P2P backup"` or `"Offline"` |
| `transport-voice-detail` | string | detail or `""` |

Space / channel:

| Property | Type | Values |
| --- | --- | --- |
| `space-name` | string | active space name or `"Direct messages"` |
| `space-subtitle` | string | e.g. `"8 members"` or `""` |
| `channel-name` | string | active channel name or `""` |
| `channel-kind` | string | `"text"`, `"voice"`, `"dm"` or `""` |
| `active-channel-id` | string | id of the open channel or `""` |
| `active-voice-count` | int | participants currently in the open voice channel |
| `channel-topic` | string | topic or `""` |
| `has-more-messages` | bool | older page available |
| `message-count` | int | number of loaded messages |
| `can-send` | bool | may send in active channel |
| `can-invite` | bool | may create invites |
| `can-manage-channels` | bool | may create channels |
| `typing-text` | string | `"Maya is typing…"` or `""` |

Models (all read-only inputs):

| Property | Model type |
| --- | --- |
| `spaces` | `[SpaceItem]` |
| `channels` | `[ChannelItem]` (text channels of the active space) |
| `voice-channels` | `[ChannelItem]` (voice channels of the active space) |
| `dms` | `[ChannelItem]` |
| `messages` | `[MessageItem]` (oldest first) |
| `members` | `[MemberItem]` |
| `voice-participants` | `[VoiceParticipantItem]` |
| `pending-attachments` | `[AttachmentItem]` |

Voice:

| Property | Type | Values |
| --- | --- | --- |
| `voice-connected` | bool | connected to a voice channel |
| `voice-channel-id` | string | connected voice channel id or `""` |
| `voice-channel-name` | string | name or `""` |
| `voice-muted` | bool | |
| `voice-deafened` | bool | |
| `voice-ptt` | bool | push-to-talk held |
| `voice-sharing` | bool | screen share on |
| `voice-simulated` | bool | demo simulation |
| `voice-warning` | string | honest warning or `""` |

Toast / invite:

| Property | Type | Values |
| --- | --- | --- |
| `toast-visible` | bool | |
| `toast-text` | string | |
| `toast-level` | string | `"info"`, `"success"`, `"warning"`, `"error"` |
| `invite-visible` | bool | |
| `invite-code` | string | |
| `invite-space` | string | |
| `invite-expires` | string | label or `""` |

### Callbacks (UI -> Rust)

| Callback | Arguments | Core command |
| --- | --- | --- |
| `sign-in(email, password)` | string, string | `SignIn` |
| `sign-up(email, password)` | string, string | `SignUp` |
| `reset-password(email)` | string | `ResetPassword` |
| `submit-username(username)` | string | `SubmitUsername` |
| `sign-out()` | | `SignOut` |
| `dismiss-toast()` | | `DismissToast` |
| `select-space(id)` | string | `SelectSpace` |
| `open-channel(id)` | string | `OpenChannel` |
| `load-older()` | | `LoadOlder` |
| `refresh()` | | `Refresh` |
| `send-message(text, reply-to)` | string, string (`""` = none) | `SendMessage` |
| `retry-message(id)` | string | `RetryMessage` |
| `edit-message(id, text)` | string, string | `EditMessage` |
| `delete-message(id)` | string | `DeleteMessage` |
| `toggle-reaction(id, emoji)` | string, string | `ToggleReaction` |
| `notify-typing()` | | `NotifyTyping` |
| `mark-read()` | | `MarkRead` |
| `pick-attachment()` | | shell opens a native file dialog, then `UploadAttachment` |
| `upload-attachment(path)` | string | `UploadAttachment` (fallback path used by the attach-by-path modal) |
| `remove-pending-attachment(id)` | string | `RemovePendingAttachment` |
| `download-attachment(id)` | string | `DownloadAttachment` |
| `create-space(name)` | string | `CreateSpace` |
| `create-channel(name, kind)` | string, string (`"text"`/`"voice"`) | `CreateChannel` |
| `create-invite()` | | `CreateInvite` |
| `clear-invite()` | | `ClearInvite` |
| `join-space(code)` | string | `JoinSpace` |
| `create-dm(user-id)` | string | `CreateDm` |
| `quick-dm(user-id, text)` | string, string | shell queues message, sends `CreateDm`, then `SendMessage` once DM opens |
| `set-presence(status)` | string (`"online"`, `"away"`, `"dnd"`, `"offline"`) | `SetPresence` |
| `join-voice(channel-id)` | string | `JoinVoice` |
| `leave-voice()` | | `LeaveVoice` |
| `set-muted(muted)` | bool | `SetMuted` |
| `set-deafened(deafened)` | bool | `SetDeafened` |
| `set-ptt(active)` | bool | `SetPushToTalk` |
| `set-screen-sharing(active)` | bool | `SetScreenSharing` |
| `demo-set-backup(enabled)` | bool | `DemoSetBackup` |
| `demo-simulate-incoming()` | | `DemoSimulateIncoming` |
| `arm-ptt(armed)` | bool | shell only: arm/disarm the global push-to-talk hotkey monitor |
| `copy-text(text)` | string | shell only: copy text to the Windows clipboard (invite code, error details) |

## Platform module API (`crates/client/src/platform.rs`)

```rust
pub fn app_data_dir() -> std::path::PathBuf;               // %LOCALAPPDATA%\BlakeVoiceX (created)
pub fn init_logging(dir: &std::path::Path) -> Option<tracing_appender::non_blocking::WorkerGuard>;
pub struct CredentialStore;                                 // implements blakevoicex_client_core::SecretStore
impl CredentialStore { pub fn new() -> Self; }              // Windows Credential Manager, service "BlakeVoiceX"
pub struct SingleInstance;                                  // named mutex Local\BlakeVoiceX.SingleInstance
impl SingleInstance { pub fn acquire() -> Option<Self>; }   // None when another instance runs (shows a short message)
pub const PTT_KEY: u32 = 0x58;                              // virtual-key code for X
pub const PTT_KEY_LABEL: &str = "X";
pub struct PttMonitor;
pub fn spawn_ptt_monitor(on_change: impl Fn(bool) + Send + 'static) -> PttMonitor; // 25 ms GetAsyncKeyState polling
impl PttMonitor { pub fn set_armed(&self, armed: bool); }   // callbacks fire only while armed
pub enum TrayEvent { Open, ToggleMute, LeaveVoice, Quit }
pub struct TrayHandle;
pub fn spawn_tray(on_event: impl Fn(TrayEvent) + Send + 'static) -> Option<TrayHandle>; // best effort, called on main thread
impl TrayHandle {
    pub fn set_tooltip(&self, text: &str);
    pub fn set_voice_state(&self, connected: bool, muted: bool, channel_name: &str, mode: &str);
}
pub fn pick_file() -> Option<std::path::PathBuf>;           // native open-file dialog (rfd); call from a worker thread
pub fn copy_to_clipboard(text: &str);                       // best effort
```

Non-Windows builds must compile too: use `cfg(windows)` for the Win32 code and safe fallbacks
(in-memory secrets, no single-instance lock, no monitor callbacks, no tray).

## Shell Cargo dependencies

Keep the existing dependencies and add:

```toml
[build-dependencies]
slint-build = "1.19"

[target.'cfg(windows)'.dependencies]
keyring = { version = "3.6", default-features = false, features = ["windows-native"] }
windows-sys = { version = "0.59", features = ["Win32_Foundation", "Win32_Security", "Win32_System_Threading", "Win32_UI_Input_KeyboardAndMouse", "Win32_UI_WindowsAndMessaging"] }
tray-icon = { version = "0.29", default-features = false }
rfd = { version = "0.15", default-features = false }
arboard = "3.7"
```

If a version does not resolve or build, pick the nearest working version and report it.

## Shell behaviour

1. Start-up order: parse env config -> create `%LOCALAPPDATA%\BlakeVoiceX` -> init logging
   (`logs/blakevoicex.log`, daily rotation, keep 7) -> single-instance check -> spawn core
   (`ClientHandle::spawn`) -> create `AppWindow` -> apply initial state -> subscribe state
   updates -> install callbacks -> run event loop -> shutdown core on exit.
2. Mode: cloud mode when `BLAKEVOICEX_SERVER_URL` and `BLAKEVOICEX_FIREBASE_API_KEY` are both
   non-empty and `BLAKEVOICEX_DEMO` is not `0` or `false`; otherwise demo mode. Optional
   `BLAKEVOICEX_LIVEKIT_URL` is passed to `CloudConfig::with_livekit_url`. Log/print the mode.
3. Secrets: `platform::CredentialStore` in cloud mode, `MemorySecretStore` in demo mode.
4. State push: keep only the newest `Arc<UiState>`; call `slint::invoke_from_event_loop` at most
   once per queued batch (coalesce with an `AtomicBool` + `Mutex<Option<Arc<UiState>>>`).
   Map every contract property; missing values become `""`, `false`, `0` or `slint::Color::from_rgb_u8(0x6D, 0x8B, 0xFF)`.
5. Callbacks: `handle.send(Command::...)`; never block the UI thread. `notify-typing` is sent on
   composer text edits (after the first character). `mark-read` is sent when a channel is opened and
   when the message count changes while a channel is open.
6. `pick-attachment` runs `platform::pick_file()` on a background thread and sends
   `UploadAttachment { path }` for a chosen file. `copy-text` calls `platform::copy_to_clipboard`.
7. Push-to-talk: `arm-ptt(armed)` -> `ptt_monitor.set_armed(armed)`; the monitor callback sends
   `Command::SetPushToTalk { active }` through the UI event loop only on state changes.
8. Window close exits the app. Tray is best effort: `Open` raises the window (via
   `slint::invoke_from_event_loop`), `Quit` calls `slint::quit_event_loop()`. If the tray cannot
   be created, continue normally and log a warning.

# BlakeVoiceX — Stitch Design Implementation Map

Source Stitch project: **Design Implementation System** (`projects/3791475817627286578`).

All 12 screens were translated into **native Slint UI** under `crates/client/ui/` (no WebView or
embedded HTML), preserving the architecture PDF's performance and layering guarantees (`protocol`
<- `client-core` <- `client`).

## Design tokens (`crates/client/ui/tokens.slint`)

Tokens match Stitch `DESIGN.md` and `tailwind.config.js`:

| Token | Hex | Role |
| --- | --- | --- |
| `app-bg` | `#17191F` | Main content area |
| `sidebar-bg` | `#1D2028` | Title chrome bar, space rail, nav sidebar, member panel, dialog footer |
| `panel-bg` | `#222630` | Auth card, dialogs, popovers, voice bar, bottom user bar, toast |
| `surface` | `#292E3A` | Inputs, hovered rows, buttons, chips, attachment cards |
| `surface-active` | `#343B4A` | Selected nav row, active cards/tabs, active reaction chip |
| `border-subtle` | `#343A46` | 1 px dividers and outlines |
| `text-primary` | `#F2F4F8` | Primary body and headings |
| `text-secondary` | `#A8AFBD` | Secondary copy, labels, icons |
| `text-muted` | `#858E9D` | Timestamps, hints, category headers |
| `accent` | `#7189F5` | Primary actions, active space/channel accent, focus ring |
| `accent-hover` | `#8298FF` | Hovered primary action |
| `on-accent` | `#111318` | Text/icons on `accent` surfaces |
| `success` | `#42B883` | Online presence, speaking ring, voice connected |
| `warning` | `#E5AC58` | Away presence, reconnecting/backup banner, edit bar |
| `danger` | `#E16B73` | Busy/DND dot, errors, failed-to-send card, destructive buttons |

Typography uses `Segoe UI Variable` for UI text and `Cascadia Mono` for invite codes, handles,
and keybind chips. UI chrome icons live in `crates/client/ui/icons.slint` as 24×24 outline SVG
`Path` commands (no font download, no emoji icons).

## File structure (`crates/client/ui/`)

| File | Responsibility |
| --- | --- |
| `types.slint` | Exported structs exchanged with `src/bridge.rs` |
| `tokens.slint` | `Palette`, `Metrics`, and the 4-bar waveform `BrandMark` |
| `icons.slint` | Outline vector `Icon` component |
| `widgets.slint` | Reusable Stitch components (`Avatar`, `PresenceDot`, buttons, inputs, `SpaceTile`, nav rows, `VoiceParticipantCard`, `ReactionChip`, `PermissionCheckRow`) |
| `message_row.slint` | Grouped message rows, reply reference, attachment card, reaction chips, hover toolbar, failed-to-send card |
| `dialogs.slint` | `MemberProfilePopup`, `ScreenShareDialog`, `SpaceManagementDialog`, `MessageContextMenu`, `DeleteConfirmDialog`, `AttachPathDialog` |
| `settings.slint` | Full 6-section desktop `SettingsView` with `AboutSlint` |
| `app.slint` | Root `AppWindow`, app chrome bar, auth flow, 4-region shell, overlays, toast |

## 12-screen coverage

| # | Stitch Screen | Node ID | Slint Implementation | Backend Status |
| --- | --- | --- | --- | --- |
| 1 | Create Account | `node_13791827818866569297` | `app.slint` (`auth-screen == "signed-out"`, `auth-tab == 1`) + username confirmation step | Wired to `sign-up` / `submit-username` |
| 2 | Sign In | `node_18091720943613563972` | `app.slint` (`auth-screen == "signed-out"`, `auth-tab == 0`) with password eye toggle & reset | Wired to `sign-in` / `reset-password` |
| 3 | Direct Messages | `node_10743953983545048693` | `app.slint` (`in-dm-view`) + DM Home rail button + recipient presence header | Wired to `dms`, `open-channel`, `create-dm` |
| 4 | Main Chat — Space Text Channel | `node_17655775246052507073` | `app.slint` 4-region shell + `message_row.slint` (grouping, attachment card, reaction chips) | Wired to `spaces`, `channels`, `messages`, `members` |
| 5 | Message Actions & Reply | `node_17268037586781549545` | `message_row.slint` hover toolbar + `MessageContextMenu` + composer reply/edit bars | Wired to `reply`, `edit-message`, `copy-text`, `delete-message`, `toggle-reaction` |
| 6 | Voice Channel Connected | `node_17253312614605845798` | `app.slint` voice stage + nested sidebar rows + persistent voice control bar (audio-only) | Control-plane + demo simulation (native LiveKit media pending) |
| 7 | Member Profile Popup | `node_4294655273096951821` | `dialogs.slint` `MemberProfilePopup` anchored beside member panel | Wired to `create-dm`, `quick-dm` (creates DM & sends), voice activity |
| 8 | Screen Sharing | `node_7775539807838349` | `dialogs.slint` `ScreenShareDialog` + active sharing badge/Stop button in voice bar | Control-plane flag + demo indicator (`windows-capture` pending) |
| 9 | Settings | `node_15310757211521710325` | `settings.slint` `SettingsView` (Account, Appearance, Voice & Audio, Notifications, Keybinds, About + `AboutSlint`) | Presence, PTT arm, demo backup/incoming, density & toast prefs wired |
| 10 | Empty, Reconnecting & Failed States | `node_9305711323679591492` | `app.slint` reconnecting banner + empty welcome + `message_row.slint` failed card | Wired to `refresh`, `retry-message`, `delete-message` |
| 11 | Space, Channel & Role Management | `node_14936871385464496238` | `dialogs.slint` `SpaceManagementDialog` (Channels & Invite, Spaces, Roles & Permissions) | Create/join space, create channel, invite gen/copy wired; roles display live `Permissions` bits (read-only until role-mutation commands are added to `client-core`) |
| 12 | Notifications & System Tray | `node_14477298098259986895` | `app.slint` bottom-right toast + `src/platform.rs` tray (`Open`, `Mute/Unmute`, `Leave voice`, `Quit`) | Live tray voice state sync from `bridge.rs` |

## Intentional differences from raw HTML mockups

- **Window frame:** Keeps the native Windows title bar so dragging, resize borders, and Snap Assist continue to work natively; renders the compact 32 px BlakeVoiceX chrome bar below it without duplicating min/max/close buttons.
- **No unimplemented buttons:** Member Profile Popup omits a fake 1:1 call button (not in v1 scope); Settings lists only implemented keybinds and notes honestly where native WASAPI/LiveKit/`windows-capture` engines plug in later.
- **Markdown:** Messages render safe plain `Text` (never HTML) with wrapping, matching the existing Slint shell.
- **Raw HTML:** Raw Stitch HTML exports were not copied into the Rust repo to keep the workspace clean; they remain in Stitch project `3791475817627286578`.

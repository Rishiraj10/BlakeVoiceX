# BlakeVoiceX desktop UI design brief

This is the visual and interaction target for the Slint client (`crates/client`). The UI is a
native Windows desktop app for a small friends-and-community chat/voice product. It must feel
calm, fast and polished — not like a default-widgets demo.

## Design direction

**Working title:** "Midnight Signal". A dark, low-glare chat workspace with deep navy surfaces,
a single cool accent and generous breathing room. Type-first and readable; icons are small,
purposeful unicode/glyph buttons in circular or rounded-square hit targets. No browser chrome,
no clutter.

### Palette (theme tokens)

| Token | Hex | Use |
|---|---|---|
| `bg-base` | `#0B0F17` | Chat area background, deep rail |
| `bg-sidebar` | `#101622` | Space + channel sidebar |
| `bg-panel` | `#141C2B` | Cards, composer, member list, top bar |
| `bg-elevated` | `#1B2538` | Hover, chips, input fields, bubbles |
| `bg-input` | `#0E1522` | Text inputs |
| `border` | `#243149` | Hairlines, input borders |
| `border-soft` | `#1B263A` | Section dividers |
| `text-primary` | `#F2F6FF` | Primary text |
| `text-secondary` | `#A7B4CC` | Secondary text, timestamps, labels |
| `text-muted` | `#6E7E9C` | Placeholders, metadata |
| `accent` | `#6D8BFF` | Primary buttons, active channel marker, links |
| `accent-strong` | `#8AA2FF` | Hover on accent, highlights |
| `accent-soft` | `rgba(109,139,255,0.16)` | Selected rows, badges |
| `cyan` | `#4FD8F5` | Brand accent in sign-in/logo, speaking ring |
| `success` | `#3DDC97` | Online, connected, sent |
| `warning` | `#FFB454` | Backup mode, away, PTT |
| `danger` | `#FF6B7A` | Errors, failed sending, leave voice |

Use a subtle vertical gradient on the sign-in brand panel (`#0D1424 → #101B33`) and thin
highlights; avoid heavy glows or glassmorphism. Radii: 10–14 px cards, 8–10 px inputs and
buttons, 18 px message bubbles, full circles for avatars. Use 8 px spacing grid.

**Fonts:** Windows UI font stack (`Segoe UI Variable`, fallback `Segoe UI`). Sizes: 22–26 px
brand, 17–18 px screen titles, 15–16 px channel header, 14–15 px message body, 12–13 px
metadata, 11 px uppercase/letter-spaced section labels. Set line-height for messages
(`1.4–1.5`). Avoid all-bold everywhere; weight 600 for names/headers, 400 for body.

### Avatars and colors

The core supplies a deterministic `author_color` hex string and user initials/name. Render a
circular avatar (32–36 px in messages, 28 px in member list, 40–48 px own profile) with the
author color at low opacity as background (or a darkened solid derived in Slint — Slint has
`color.transparentize()`/mixing; simplest use solid author color with white bold initial,
slightly desaturated) and 1–2 letter initials. Presence dot for member list (green online,
amber away, red DND, gray offline).

## Screens

### 1. Restoring / splash

- Small centered brand mark and "Restoring your session…" with subtle spinner/indeterminate bar.
- Shown only while `AuthView::Restoring`.

### 2. Sign in / Create account

Two-column layout (window minimum ~980×640, default ~1200×780):

- **Left brand panel (~42% width, min 360 px):** gradient background; brand logomark (rounded
  square with stylized "B" or chat-bubble mark drawn with Rectangles/Text), "BlakeVoiceX"
  wordmark, short tagline ("Lightweight chat & voice for your crew."), and 3 short bullet
  highlights (Native & fast • Text + voice + screen • Keeps working on backup). Bottom:
  "Runs natively on Windows" in muted text. Add subtle abstract geometry (concentric rings or
  gradient blobs drawn with Rectangles) — keep performant.
- **Right auth panel:** centered card (max 420 px):
  - Tab/segmented switch: **Sign in** / **Create account**.
  - In demo mode show a small accent pill "Demo mode — no account needed" and prefill email
    `mikey@example.com`, password `demo1234` so clicking Sign in works immediately. Show helper
    text: "Demo: any email and a 6+ character password works."
  - Fields: Email, Password (masked `input-type: password`), and when creating an account an
    informational note that username is chosen next. Pressing Enter in either field triggers the
    primary action.
  - Primary button full width with accent fill, busy state ("Signing in…" with disabled state).
  - "Forgot password?" link-button (calls ResetPassword for the email field; if empty show a
    hint or a toast).
  - Error banner (danger tinted rounded box) for auth errors; notice/success banner for reset
    email sent.
  - Small footer note about Firebase authentication and credentials kept in Windows Credential
    Manager.
- **Username step (`NeedsUsername`):** same right panel, card shows "Choose your username",
  explanation (3–32 chars, lowercase letters, numbers, `.`, `_`, `-`), username input,
  validation error line, Continue button (busy state), Back / use another account link.

### 3. Main chat workspace (three/four columns)

**Column A — Space rail (72 px, `bg-base`/deep):**

- Top: brand mark rounded square (40 px) with "B" gradient accent; clicking could open About.
- Space list: 44–48 px rounded squares with the space's initial(s), active state (accent
  ring/indicator bar on left + sharper background), unread dot/badge on corner. Tooltip-like
  full name below on hover optional; active space name appears in channel sidebar header.
- Separator, "+" button (Create space modal), and maybe a compass/join button (Join with code).
- Bottom: user avatar with presence dot; click opens Settings/Profile panel.

**Column B — Channel sidebar (248–256 px, `bg-sidebar`):**

- Header: active space name (bold 16 px) + subtle owner/role or member count; button row:
  invite/create invite, maybe `...` for settings. Clicking invite creates a code and shows it in
  an inline card with a Copy button (state.invite).
- Section "TEXT CHANNELS": each row 34–36 px, `#` glyph muted, channel name, unread badge
  (accent pill) at right, active row has `accent-soft` rounded background and bright text.
  Voice channels similarly with speaker glyph and a small count of connected participants.
- Section "DIRECT MESSAGES": DM channels (DM name from core) with avatar dot; empty hint
  ("No DMs yet").
- Section "VOICE LOUNGE" optional live participants list if useful (or voice state shows in
  channel row).
- Bottom of sidebar: a compact status row with connection dot + label:
  `Online` (green), `Connecting…` (blue), `Reconnecting…` (amber), `Backup mode` (amber),
  `Offline` (gray). Show `transport` backup pill ("Text via P2P backup", "Voice via P2P backup")
  when active, in warning color, with detail tooltip/label. In demo, a tiny "Demo" chip in header.
- Sidebar footer icons: Settings (opens modal), Refresh.

**Column C — Chat pane (flex):**

- **Top header (56–60 px, `bg-panel` with bottom hairline):** channel glyph + name (bold 16
  px); for voice channel show voice header instead of message composer (see below); right side:
  member-list toggle button, refresh, or search placeholder icon. For DMs show partner avatar +
  name. A subtle topic/secondary line optional.
- **Pinned/banners (when needed):**
  - If text transport is P2P backup: thin warning-tinted banner "Cloud limit reached — using
    the P2P backup path. Messages sync back when limits reset." (only if detail makes sense).
  - If voice warning present: banner in voice bar.
- **Message list:** scrollable virtualized `ListView` (only visible rows built), oldest at top
  and newest at bottom. Bottom padding so last message clears composer. Auto-scroll to bottom
  on channel open and when a new message arrives while already near bottom; preserve scroll
  position when loading older history. If Slint ListView scrolling makes this hard, use a
  `Flickable`/`ScrollView` with a `for` loop only if message window is capped (≤200) and
  document tradeoff; prefer ListView.
  - **Message row:** optional compact "day divider" not required. 36 px avatar, name + time
    (11–12 px muted) + "edited"; body text with wrapping (use raw `text`; optional simple span
    styling is a bonus — at minimum bold names and readable wrapping, no HTML). Reply preview
    rendered as a compact quoted line above the message (vertical accent bar + "replying to
    @name: snippet"). Attachments as chips/cards with icon, filename, size; click downloads and
    shows path toast. Reaction chips below text (emoji + count, highlighted if `reacted_by_me`);
    include a small "+" quick-react affordance or context row.
  - **Message actions:** on hover (or always subtle when row active) show a small action bar
    top-right of the row: quick reactions (👍 ❤️ 😂), reply, edit (own messages), delete (own
    or permitted). Slint hover can use `TouchArea`/`MouseArea` `has-hover`/`mouse-cursor`; keep
    actions usable even without hover (e.g. show on `row-hover` or `active`). Implement reply
    via a composer reply bar; edit via an edit bar in composer (prefilled text, Save/Cancel);
    delete asks confirmation in a modal. Reactions use `ToggleReaction` with emoji.
  - **Own messages:** subtly distinct treatment (own avatar still fine, or bubble accent tint)
    but keep clean layout; Pending shows "Sending…" muted; Failed shows danger text + Retry
    button (calls `RetryMessage`).
  - **Empty state:** centered friendly illustration built from shapes/glyphs + "Welcome to
    #channel" + "This is the start of the conversation." For voice channel: large voice lobby
    card with channel name, participant count, join/leave button.
  - **Typing indicator:** just above composer, 24 px tall: "Maya is typing…" with animated dots
    if feasible (disable animation when minimized? keep simple).
- **Composer (bottom, `bg-panel` elevated area with hairline top):**
  - Reply/edit context bar above input if active (name/snippet + X to cancel).
  - Pending attachment chips row above input if any (name, size, remove button).
  - Rounded input container (radius 12, `bg-input`, border): attach button (paperclip glyph,
    opens file dialog via `rfd` or native dialog; if file picker dependency is risky, clicking
    opens a small inline menu to attach a demo file? Prefer real `rfd`), multiline `TextInput`
    (`input-type: text`, placeholder "Message #general"), emoji quick button (cycles/shows small
    popup with 8 emojis that insert? optional; quick reaction bar covers emoji), and Send button
    (accent circular/pill with arrow/paper-plane glyph) disabled when input empty. Enter sends,
    Shift+Enter newline if Slint supports `accepted` vs `edited`; handle best effort and document.
  - Character counter only near limit optional.
- **Voice connected bar (above composer or replacing composer when in voice):**
  - Left: cyan/green pulsing dot or signal bars, channel name, connection status ("Voice
    connected" or "Simulated voice" in demo), warning text if any.
  - Center: participant chips/avatars with speaking ring (cyan border) and mute icons; muted
    and sharing glyphs.
  - Right: mute toggle, deafen toggle, push-to-talk button (hold or toggle; amber when active),
    screen share toggle, leave call danger button. Use clear glyphs with tooltips; texts
    optional in wider windows.
- **Voice channel selected but not connected:** header shows voice channel; body shows lobby
  card: large speaker glyph, channel name, "Hang out together over voice." plus Join Voice
  button; if participants already in voice, list avatars/names under "In this room". Joining
  triggers transition to voice bar + connected view.

**Column D — Member list (208–224 px, `bg-panel`, collapsible):**

- Group members by role/presence: "ONLINE — n" (online + away + DND) and "OFFLINE — n", or
  simple "Members — n" sorted online first. Rows: 28 px avatar + presence dot overlay, name
  (accent if role high/owner?), small role tag for owner/mods ("OWNER", "MOD"), truncated.
  Clicking a member opens a small profile popover or inline actions: "Message" (CreateDm) for
  non-self; in demo this works fully. Hide member list on narrow window? Slint responsive
  layout can hide via width condition (e.g. window < 1080 hide) or toggle state.

### 4. Modals / overlays (inside same window, dark scrim)

- **Create space:** name field, Create/Cancel. On success core selects it.
- **Create channel:** name field, segmented Text/Voice (channels only, inside active space).
- **Join space:** invite code field, Join/Cancel. Demo code `DEMO01` hint.
- **Confirm delete message:** short confirmation, Cancel/Delete danger.
- **Settings/About:** right-side sheet or centered modal (max 520 px) with sections:
  - Profile: own avatar, username, email if available, mode chip (Demo / Cloud), server host.
  - Connection & backup: current connection, transport modes list with path and detail
    (Cloud/ P2P), and in demo mode a toggle "Simulate backup mode" -> `DemoSetBackup`.
  - Voice: toggle "Push-to-talk (global hotkey X)" which arms the shell hotkey (core command
    only sends SetPushToTalk; hotkey registration handled in client shell and can be enabled
    when this toggle is on; default off). Show "Hold X or the mic button to talk."
  - About: version `0.1.0`, links (no auto-open; open via confirmed modal or copy), license,
    and **Slint's `AboutSlint` widget** visible here (attribution requirement).
  - Close button.

## Interaction rules

- Single source of truth: never mutate UI-owned copies of chat data; send a `Command` to
  `ClientHandle` and re-render from the next `UiState` snapshot. Local-only UI state: active
  tab, modal open, composer text, reply target, edit target, modal form fields, hovered row,
  member-list visibility, settings open, warning about links.
- All command dispatch must be non-blocking (`ClientHandle::send`).
- Keep `Arc<UiState>` off the UI thread: apply with `slint::invoke_from_event_loop` when the
  watch receiver fires. Coalesce updates (if several changes arrive before the loop processes,
  only latest matters).
- Composer should not lose typed text on unrelated state updates (store draft per channel in
  UI or clear only when channel changes / send succeeds). If core state lacks an ack, clear
  after SendMessage; on Failed message the user can retry.
- Every button needs a clear label/tooltip or glyph; aim for keyboard-friendly focus, visible
  focus rings where Slint supports them, accessible names via `accessible-label` if available.
  Contrast must meet WCAG AA for body text on our dark palette.
- Window: default 1220×800, minimum 960×620, title "BlakeVoiceX", background `bg-base`.
  On narrow widths hide member list first; keep sidebar + chat functional.
- Use subtle motion only: hover color shifts (100–150 ms), modal fade optional, typing dots
  subtle. Pause/avoid animations when minimized if easy (`Window.visibility`? optional).
- No image assets required; draw logo/avatar glyphs with Rectangles/Text/paths. Do not ship
  binary assets unless necessary. Slint `Path` or simple shapes fine.

## Client shell (non-UI) expectations

- Environment configuration: cloud mode when `BLAKEVOICEX_SERVER_URL` and
  `BLAKEVOICEX_FIREBASE_API_KEY` are set and `BLAKEVOICEX_DEMO` is not `0`/false; otherwise demo.
  Print/log which mode is active. Optional `BLAKEVOICEX_LIVEKIT_URL`.
- Cache dir `%LOCALAPPDATA%\BlakeVoiceX` (create it). Logs in
  `%LOCALAPPDATA%\BlakeVoiceX\logs\blakevoicex.log` using `tracing-appender` daily rotation with
  max 7 files.
- Windows Credential Manager-backed `SecretStore` using `keyring` (service name
  `BlakeVoiceX`). Never write tokens/keys to plain files.
- Single-instance via Win32 named mutex (`Local\BlakeVoiceX.SingleInstance`); if already
  running, show a brief message and exit cleanly.
- Tray icon (best effort): icon generated in code, menu "Open BlakeVoiceX", "Quit"; closing the
  window can hide to tray if tray initialization succeeded; double-click/Open restores.
  If the tray APIs prove unstable with Slint's event loop, ship a clean fallback that exits on
  window close and leaves a documented hook — do not let tray work block delivery.
- Optional global push-to-talk: Win32 Raw Input thread or polling `GetAsyncKeyState(0x58 'X')`
  in a background thread when "PTT armed" is enabled — polling at 20–30 ms is acceptable and
  far simpler than a raw-input window. Send `SetPushToTalk { active }` on press/release only
  when changed while armed. Forward other PTT button presses from UI too (hold-to-talk via
  pointer press/release or toggle button). If adding this risks stability, implement UI
  hold-to-talk plus a clearly documented background polling hotkey when armed.
- Notifications/toasts: in-app toast covers errors; optionally use tray tooltip/window flash
  on new messages while unfocused; native Windows toast can be added later.
- Ensure the app launches in demo mode, shows sign-in, and does not crash when launched from a
  terminal. Keep logs useful.

## Quality bar

- It must look intentional on first launch: custom styled controls, consistent spacing, good
  empty/loading/error states, no default Slint grey buttons dominating the dark theme.
- Do not drop core features because they are hard to style; if a feature cannot fit in this
  pass, keep a visible, working basic path and note it.
- No panics on UI callbacks when state is empty (e.g., clicking send before sign-in).

//! Built-in DEMO backend content.
//!
//! The demo drives the exact same [`crate::UiState`] pipeline as cloud mode: the core seeds a
//! snapshot, messages, read states and transport modes into the SQLite cache and then handles
//! commands locally. Everything here is deterministic (timestamps are relative to "now").

use crate::util::title_case;
use blakevoicex_protocol::{
    default_transport_modes, Channel, ChannelId, ChannelKind, Device, Member, Message, MessageId,
    Permissions, Presence, PresenceStatus, ReactionGroup, ReadState, Role, RoleId, Snapshot, Space,
    SpaceId, TransportMode, User, UserId, VoiceParticipant, VoiceSessionId, VoiceState,
};
use std::sync::atomic::{AtomicU64, Ordering};

/// Invite code that joins the "Game Night" space in demo mode.
pub const DEMO_INVITE_CODE: &str = "DEMO01";
/// Demo HQ space id.
pub const SPACE_HQ: &str = "sp_hq";
/// Demo Game Night space id.
pub const SPACE_GAME: &str = "sp_game";
/// Demo channels.
pub const CH_GENERAL: &str = "ch_general";
/// Design channel.
pub const CH_DESIGN: &str = "ch_design";
/// Random channel.
pub const CH_RANDOM: &str = "ch_random";
/// Lounge voice channel.
pub const CH_LOUNGE: &str = "ch_lounge";
/// Game Night lobby.
pub const CH_LOBBY: &str = "ch_lobby";
/// Game Night Squad voice channel.
pub const CH_SQUAD: &str = "ch_squad";
/// Fixed DM channel id (partner is Maya, or Jon when signed in as Maya).
pub const CH_DM: &str = "ch_dm_seed";
/// Seeded Maya user id.
pub const USER_MAYA: &str = "u_maya";
/// Seeded Jon user id.
pub const USER_JON: &str = "u_jon";
/// Seeded Rin user id.
pub const USER_RIN: &str = "u_rin";
/// Seeded Mikey user id.
pub const USER_MIKEY: &str = "u_mikey";

/// Suggested demo credentials shown on the sign-in screen.
pub const DEMO_EMAIL: &str = "mikey@example.com";
/// Suggested demo password.
pub const DEMO_PASSWORD: &str = "demo1234";

const MINUTE_MS: i64 = 60_000;
/// Fixed timestamp used for seeded creation times.
pub const SEED_CREATED_AT: i64 = 1_700_000_000_000;

/// Build the demo profile for a username (`u_{username}`).
pub fn demo_user(username: &str) -> User {
    let username = username.to_ascii_lowercase();
    let display_name = match username.as_str() {
        "mikey" => "Mikey".to_owned(),
        "maya" => "Maya".to_owned(),
        "jon" => "Jon".to_owned(),
        "rin" => "Rin".to_owned(),
        other => title_case(other),
    };
    User {
        id: UserId::new(format!("u_{username}")),
        username,
        display_name: Some(display_name),
        created_at: SEED_CREATED_AT,
    }
}

fn seed_user(id: &str, username: &str, display: &str) -> User {
    User {
        id: UserId::new(id),
        username: username.to_owned(),
        display_name: Some(display.to_owned()),
        created_at: SEED_CREATED_AT,
    }
}

/// Seeded Maya / Jon / Rin profiles.
pub fn seed_members() -> [User; 3] {
    [
        seed_user(USER_MAYA, "maya", "Maya"),
        seed_user(USER_JON, "jon", "Jon"),
        seed_user(USER_RIN, "rin", "Rin"),
    ]
}

fn add_user(users: &mut Vec<User>, user: &User) {
    if !users.iter().any(|u| u.id == user.id) {
        users.push(user.clone());
    }
}

// ---------------------------------------------------------------------------
// Seed line DSL
// ---------------------------------------------------------------------------

struct SeedLine {
    author: &'static str,
    minutes_ago: i64,
    text: &'static str,
    reply_idx: Option<usize>,
    reactions: &'static [(&'static str, &'static [&'static str])],
    edited: bool,
}

const fn sl(author: &'static str, minutes_ago: i64, text: &'static str) -> SeedLine {
    SeedLine {
        author,
        minutes_ago,
        text,
        reply_idx: None,
        reactions: &[],
        edited: false,
    }
}

const fn slr(
    author: &'static str,
    minutes_ago: i64,
    text: &'static str,
    reply_idx: usize,
) -> SeedLine {
    SeedLine {
        author,
        minutes_ago,
        text,
        reply_idx: Some(reply_idx),
        reactions: &[],
        edited: false,
    }
}

const GENERAL: &[SeedLine] = &[
    sl("maya", 4320, "Morning! I sketched the first wireframe for **BlakeVoiceX** last night: spaces on the left, channels next, chat in the middle. Thoughts?"),
    sl("mikey", 4310, "Love it. Can we keep the whole thing native? Slint instead of a web view would keep idle memory tiny."),
    sl("jon", 4295, "Native gets my vote. Cold start under a second is the goal, right?"),
    sl("maya", 4280, "Yep. Target is under 1s to usable window and under 150 MB idle."),
    SeedLine {
        author: "rin",
        minutes_ago: 4210,
        text: "I can take the visual design pass. Accent colors per user, soft dark surfaces, no clutter.",
        reply_idx: None,
        reactions: &[("👍", &["mikey", "maya"])],
        edited: false,
    },
    sl("mikey", 4200, "Deal. Rin owns the look, Maya owns the flows, Jon owns the Worker, I'll wire up the client core."),
    sl("jon", 4100, "Worker plan: one Durable Object hub per community, SQLite inside, WebSocket hibernation for live events."),
    sl("mikey", 4090, "REST for actions and history, one WebSocket for live events. MessagePack frames, numbered by sequence."),
    SeedLine {
        author: "jon",
        minutes_ago: 4075,
        text: "Exactly. Events: Ready, message created/updated, message deleted, typing, presence, voice state, transport mode, resync.",
        reply_idx: None,
        reactions: &[("🔥", &["maya"])],
        edited: false,
    },
    sl("rin", 3990, "For the message list, can we render Markdown safely? Bold, italics, code, links, but never HTML."),
    sl("maya", 3980, "Yes — `parse_markdown` returns styled spans, so the UI never sees raw HTML. Links only allow http/https."),
    SeedLine {
        author: "mikey",
        minutes_ago: 3900,
        text: "The parser is already in the protocol crate. **bold**, *italic*, ~~strike~~, and `inline code` all work.",
        reply_idx: Some(10),
        reactions: &[("👍", &["rin", "maya"])],
        edited: false,
    },
    sl("jon", 3700, "Auth question: are we really not storing passwords ourselves?"),
    sl("maya", 3690, "Correct. Firebase handles sign-up, sign-in and reset emails through its REST API. We never see a password hash."),
    sl("mikey", 3680, "The client keeps the ID token in memory and stores only the refresh token in Windows Credential Manager."),
    sl("jon", 3660, "And the Worker checks the Firebase token on every request and every WebSocket upgrade."),
    sl("rin", 3500, "What about first login? Nobody has a username yet."),
    SeedLine {
        author: "maya",
        minutes_ago: 3490,
        text: "After Firebase sign-in, `POST /v1/session` either returns the snapshot or `username_required`. Then the user picks a username.",
        reply_idx: Some(16),
        reactions: &[("✅", &["mikey"])],
        edited: false,
    },
    sl("mikey", 3400, "Client state is one big `UiState` sent over a watch channel. The UI only renders state and sends commands."),
    sl("jon", 3390, "So the UI thread never touches the network or the disk?"),
    sl("mikey", 3385, "Never. Commands go in through a bounded channel, the core updates state, the UI gets a fresh snapshot."),
    sl("rin", 3200, "I like that. It also means we can test every flow headlessly."),
    sl("maya", 3100, "First milestone: login, one channel, cloud transport. Two PCs chatting reliably."),
    sl("jon", 3090, "Backend route map is in `rest.rs`. Every error uses the same `ApiErrorBody` shape."),
    sl("mikey", 3000, "Client REST calls parse that shape into typed errors. No string matching on status codes."),
    sl("jon", 2900, "Quota plan: the Worker counts requests and writes, and estimates LiveKit minutes from join/leave notices."),
    sl("maya", 2890, "At 80% of a free limit the server tells every app to switch that service to the P2P backup."),
    SeedLine {
        author: "mikey",
        minutes_ago: 2880,
        text: "And the client also switches by itself after 3 failed requests in a row or a quota error.",
        reply_idx: Some(26),
        reactions: &[("👍", &["jon", "rin"])],
        edited: false,
    },
    sl("rin", 2700, "How does the backup know who is who?"),
    sl("jon", 2690, "Each device has its own Ed25519 key pair. Friends only accept keys on the saved member list."),
    sl("mikey", 2680, "Every message is signed over its immutable fields. If someone edits the text, the channel or the author, verification fails."),
    sl("maya", 2600, "So a malicious relay can't forge a message from Jon. Nice."),
    sl("jon", 2500, "Offline friends get the backlog when someone who has the messages comes online. Store-and-forward queue keyed by message id."),
    sl("mikey", 2490, "Message ids are client-generated ULIDs, so retries and P2P copies dedupe naturally."),
    sl("rin", 2300, "What about the chat list staying light? Virtualized list?"),
    sl("maya", 2290, "Yes, virtualized, and we keep only the open channel plus a few recent ones in memory — about 200 messages."),
    sl("mikey", 2280, "SQLite cache is WAL mode on its own thread. Cache folder holds `cache.sqlite` and downloaded attachments."),
    sl("jon", 2100, "Voice: LiveKit Cloud. Client asks the Worker for a token, the Worker checks permissions and signs a short-lived token."),
    sl("rin", 2090, "Screen share starts at 720p 15 fps. A weak PC may struggle, so let's measure early."),
    sl("maya", 2080, "Push-to-talk is a global hotkey, so it should work even while a game has focus."),
    slr("mikey", 2070, "Voice bar shows who is talking, who is muted, and a PTT indicator. We can simulate it in demo mode too.", 39),
    sl("jon", 1800, "Testing plan: unit tests for permissions and protocol round trips, plus a headless bot built on client-core."),
    sl("maya", 1790, "And pull-the-cable tests: kill the network mid-send and make sure nothing is lost."),
    sl("rin", 1600, "I added a long-message test to the design doc: chat bubbles should wrap nicely and keep line breaks."),
    SeedLine {
        author: "mikey",
        minutes_ago: 1590,
        text: "Long message check: this one is intentionally wordy to test wrapping and scrolling. When a message spans several lines it should still be easy to read, keep its timestamps aligned, and never push the composer off screen. If you are reading this in the demo, the bubble should wrap cleanly, the hover toolbar should stay reachable, and older messages should load when you scroll up. Also: *italics*, **bold**, `code`, and a [link](https://example.com/blakevoicex) should all render safely.",
        reply_idx: None,
        reactions: &[("😂", &["maya", "jon"]), ("❤️", &["rin"])],
        edited: false,
    },
    slr("jon", 1400, "Short version: don't ship ugly bubbles. Got it.", 43),
    sl("maya", 1390, "Haha. Also I updated the invite flow: owners generate a code, new members join with it."),
    sl("mikey", 1380, "Invite codes are normalized to uppercase. `POST /v1/spaces/join` returns the space, channels, members and roles in one response."),
    sl("rin", 1200, "Presence: online, away, do-not-disturb, offline. Small colored dots, no noise."),
    sl("jon", 1100, "Typing indicators expire automatically. They are ephemeral and never replayed on resume."),
    sl("maya", 1050, "Read state is stored per channel with the last read message id."),
    SeedLine {
        author: "mikey",
        minutes_ago: 900,
        text: "Unread counts show up on spaces and channels. Opening a channel clears it locally and marks it read on the server.",
        reply_idx: None,
        reactions: &[],
        edited: true,
    },
    sl("jon", 600, "Resume logic: the hub numbers events per session. On reconnect the client sends `since`; the hub replays or asks for a resync."),
    slr("mikey", 300, "If a message with seq <= last_seq arrives, the client ignores it. Duplicates are harmless.", 52),
    SeedLine {
        author: "rin",
        minutes_ago: 120,
        text: "Demo mode is looking great by the way. Everything works without an account. 🎉",
        reply_idx: None,
        reactions: &[("🎉", &["mikey", "maya", "jon"])],
        edited: false,
    },
    sl("maya", 45, "Ship it. Let's do a final pass on the voice bar and call it a night."),
    sl("mikey", 25, "Sounds good — I'm testing the unread badges and then I'll join Lounge."),
    sl("jon", 10, "I'll be in Lounge if anyone wants to test push-to-talk."),
];

const DESIGN: &[SeedLine] = &[
    sl("rin", 2880, "Dropping the first color pass for the UI: deep slate background, soft lavender accents, warm text."),
    sl("maya", 2870, "Ooh, I like the lavender. Can the user accent colors stay distinct from the brand color?"),
    sl("rin", 2860, "Yes, I'll keep a separate palette for avatars. Deterministic by user id so everybody sees the same colors."),
    sl("mikey", 2800, "I can derive the color in the core so demo and cloud agree. `color_for(user_id)` returns a hex accent."),
    sl("rin", 2790, "Perfect. Bold text should get a little extra weight, code gets a tinted background."),
    sl("jon", 2700, "Don't forget the connection pill: online, reconnecting, backup. It should never look scary in backup mode."),
    SeedLine {
        author: "rin",
        minutes_ago: 2690,
        text: "Backup gets a calm amber pill with a short reason in the tooltip.",
        reply_idx: None,
        reactions: &[("👍", &["maya"])],
        edited: false,
    },
    sl("maya", 2400, "Sign-in screen: email + password, one primary button, a small link for password reset, and a toggle for sign-up."),
    sl("rin", 2390, "Add the demo credentials hint only in demo builds: `mikey@example.com` / `demo1234`."),
    sl("mikey", 2200, "I'll make the demo accept any valid email and 6+ character password, so the hint is just a suggestion."),
    sl("maya", 2100, "Unread badges: number on the channel, small count on the space. Muted style when zero."),
    SeedLine {
        author: "rin",
        minutes_ago: 1950,
        text: "Last thing: the voice bar. Mute, deafen, push-to-talk, screen share, and a tiny speaking ring around avatars.",
        reply_idx: None,
        reactions: &[("🔥", &["mikey", "maya"])],
        edited: false,
    },
];

const RANDOM: &[SeedLine] = &[
    sl(
        "jon",
        1500,
        "Anyone else think the word 'space' sounds way nicer than 'server'?",
    ),
    sl("rin", 1490, "Way nicer. Guild sounds like a fantasy MMO."),
    sl(
        "maya",
        1480,
        "Space it is. Channels inside, voice rooms, DMs on the side.",
    ),
    SeedLine {
        author: "mikey",
        minutes_ago: 1460,
        text: "Polls: tabs or spaces? (Wrong answers only.)",
        reply_idx: None,
        reactions: &[("😂", &["maya", "jon", "rin"])],
        edited: false,
    },
    sl("jon", 1450, "CRLF, obviously."),
    sl("rin", 1440, "Four spaces. Fight me."),
    sl("maya", 1400, "I'm just here for the emoji reactions. 🎉"),
    sl(
        "jon",
        1300,
        "Reaction toggling works by the way — click the same one twice to remove it.",
    ),
];

const DM: &[SeedLine] = &[
    sl("me", 180, "Hey! Quick question about the demo build."),
    sl("partner", 176, "Hey! Shoot 🙂"),
    slr(
        "me",
        174,
        "Does the seed data include attachments and a DM?",
        1,
    ),
    sl(
        "partner",
        172,
        "It should — the DM thread is this one! Files are capped at 1 MB, same as cloud.",
    ),
    sl("me", 168, "Great. And reactions?"),
    sl("partner", 165, "Yep. Try reacting to this one. 👍"),
];

const LOBBY: &[SeedLine] = &[
    sl(
        "jon",
        2000,
        "Welcome to Game Night! Lobby is for finding a squad, Squad voice is for the actual game.",
    ),
    sl("rin", 1990, "I'm in for a few rounds tonight. 8pm?"),
    SeedLine {
        author: "maya",
        minutes_ago: 1985,
        text: "Count me in. I'll bring snacks. 🍿",
        reply_idx: None,
        reactions: &[("🍿", &["jon", "rin"])],
        edited: false,
    },
    sl("jon", 1900, "Squad voice is open. Hop in whenever."),
    sl(
        "rin",
        1850,
        "Also, the invite code for this space is `DEMO01` if someone needs it.",
    ),
];

// ---------------------------------------------------------------------------
// Building messages
// ---------------------------------------------------------------------------

fn resolve_author(name: &str, me: &User, dm_partner: Option<&User>) -> UserId {
    match name {
        "me" => me.id.clone(),
        "partner" => dm_partner
            .map(|u| u.id.clone())
            .unwrap_or_else(|| UserId::new(USER_MAYA)),
        "maya" => UserId::new(USER_MAYA),
        "jon" => UserId::new(USER_JON),
        "rin" => UserId::new(USER_RIN),
        "mikey" => UserId::new(USER_MIKEY),
        other => UserId::new(format!("u_{other}")),
    }
}

fn resolve_reaction_user(name: &str, me: &User) -> UserId {
    match name {
        "me" => me.id.clone(),
        "mikey" => UserId::new(USER_MIKEY),
        other => UserId::new(format!("u_{other}")),
    }
}

fn build_messages(
    channel_id: &str,
    lines: &[SeedLine],
    now: i64,
    salt_base: u64,
    me: &User,
    dm_partner: Option<&User>,
) -> Vec<Message> {
    let ids: Vec<MessageId> = lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let created_at = now - line.minutes_ago * MINUTE_MS;
            let ulid = ulid::Ulid::from_parts(
                created_at.max(0) as u64,
                (salt_base * 1000 + idx as u64 + 1) as u128,
            );
            let _ = created_at;
            MessageId::new(ulid.to_string())
        })
        .collect();

    lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let created_at = now - line.minutes_ago * MINUTE_MS;
            let reply_to = line.reply_idx.and_then(|ri| ids.get(ri).cloned());
            let reactions: Vec<ReactionGroup> = line
                .reactions
                .iter()
                .map(|(emoji, names)| ReactionGroup {
                    emoji: (*emoji).to_owned(),
                    users: names.iter().map(|n| resolve_reaction_user(n, me)).collect(),
                })
                .collect();
            Message {
                id: ids[idx].clone(),
                channel_id: ChannelId::new(channel_id),
                author_id: resolve_author(line.author, me, dm_partner),
                text: line.text.to_owned(),
                reply_to,
                created_at,
                edited_at: if line.edited {
                    Some(created_at + 4 * MINUTE_MS)
                } else {
                    None
                },
                signature: None,
                attachments: Vec::new(),
                reactions,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Snapshot seeds
// ---------------------------------------------------------------------------

/// All messages for a channel as `(channel_id, lines, salt_base)`.
fn total_message_count() -> usize {
    GENERAL.len() + DESIGN.len() + RANDOM.len() + DM.len()
}

/// Seeded demo workspace for the signed-in user (HQ + DM; Game Night is added by joining with
/// [`DEMO_INVITE_CODE`]).
#[derive(Clone, Debug)]
pub struct DemoSeed {
    /// Workspace snapshot (without Game Night and without any device entries).
    pub snapshot: Snapshot,
    /// All seeded messages (HQ channels + DM).
    pub messages: Vec<Message>,
    /// Seeded unread counts per channel.
    pub unread: Vec<(ChannelId, u32)>,
    /// Channel to open first (`#general` unless the user is not in HQ... which never happens).
    pub default_channel: ChannelId,
    /// DM partner mapping.
    pub dm_partners: Vec<(ChannelId, UserId)>,
    /// Extra device entries seeded for demo members (none; the core adds your device).
    pub devices: Vec<Device>,
}

/// Build the demo snapshot and seeded messages for `user` at time `now` (Unix ms).
pub fn seed_for(user: User, now: i64) -> DemoSeed {
    let members_seed = seed_members();
    let maya = members_seed[0].clone();
    let jon = members_seed[1].clone();
    let rin = members_seed[2].clone();
    let mikey = seed_user(USER_MIKEY, "mikey", "Mikey");

    let mut users = vec![user.clone()];
    add_user(&mut users, &maya);
    add_user(&mut users, &jon);
    add_user(&mut users, &rin);
    add_user(&mut users, &mikey);

    let hq_owner = UserId::new(USER_MIKEY);
    let hq = Space {
        id: SpaceId::new(SPACE_HQ),
        owner_id: hq_owner.clone(),
        name: "BlakeVoiceX HQ".to_owned(),
        created_at: SEED_CREATED_AT,
    };

    let general = Channel {
        id: ChannelId::new(CH_GENERAL),
        space_id: Some(hq.id.clone()),
        kind: ChannelKind::Text,
        name: "general".to_owned(),
        topic: Some("Talk about building BlakeVoiceX".to_owned()),
        position: 0,
        created_at: SEED_CREATED_AT,
    };
    let design = Channel {
        id: ChannelId::new(CH_DESIGN),
        space_id: Some(hq.id.clone()),
        kind: ChannelKind::Text,
        name: "design".to_owned(),
        topic: Some("UI, colors and polish".to_owned()),
        position: 1,
        created_at: SEED_CREATED_AT,
    };
    let random = Channel {
        id: ChannelId::new(CH_RANDOM),
        space_id: Some(hq.id.clone()),
        kind: ChannelKind::Text,
        name: "random".to_owned(),
        topic: Some("Off-topic chatter".to_owned()),
        position: 2,
        created_at: SEED_CREATED_AT,
    };
    let lounge = Channel {
        id: ChannelId::new(CH_LOUNGE),
        space_id: Some(hq.id.clone()),
        kind: ChannelKind::Voice,
        name: "Lounge".to_owned(),
        topic: Some("Hang out and test push-to-talk".to_owned()),
        position: 3,
        created_at: SEED_CREATED_AT,
    };

    // DM partner is Maya, unless the signed-in user is Maya herself (then Jon).
    let dm_partner = if user.id == maya.id {
        jon.clone()
    } else {
        maya.clone()
    };
    let dm = Channel {
        id: ChannelId::new(CH_DM),
        space_id: None,
        kind: ChannelKind::Dm,
        name: dm_partner
            .display_name
            .clone()
            .unwrap_or_else(|| dm_partner.username.clone()),
        topic: None,
        position: 0,
        created_at: SEED_CREATED_AT,
    };

    let channels = vec![
        general.clone(),
        design.clone(),
        random.clone(),
        lounge.clone(),
        dm.clone(),
    ];

    let role_owner = Role {
        id: RoleId::new("role_hq_owner"),
        space_id: hq.id.clone(),
        name: "Owner".to_owned(),
        permissions: Permissions::all(),
        position: 3,
        is_default: false,
    };
    let role_mod = Role {
        id: RoleId::new("role_hq_mod"),
        space_id: hq.id.clone(),
        name: "Moderator".to_owned(),
        permissions: Permissions::moderator_default(),
        position: 2,
        is_default: false,
    };
    let role_member = Role {
        id: RoleId::new("role_hq_member"),
        space_id: hq.id.clone(),
        name: "Member".to_owned(),
        permissions: Permissions::member_default(),
        position: 1,
        is_default: true,
    };
    let roles = vec![role_owner, role_mod, role_member];

    let joined_at = SEED_CREATED_AT;
    let mut members = vec![
        Member {
            space_id: hq.id.clone(),
            user_id: mikey.id.clone(),
            role_id: RoleId::new("role_hq_owner"),
            nickname: None,
            joined_at,
        },
        Member {
            space_id: hq.id.clone(),
            user_id: maya.id.clone(),
            role_id: RoleId::new("role_hq_mod"),
            nickname: None,
            joined_at,
        },
        Member {
            space_id: hq.id.clone(),
            user_id: jon.id.clone(),
            role_id: RoleId::new("role_hq_member"),
            nickname: None,
            joined_at,
        },
        Member {
            space_id: hq.id.clone(),
            user_id: rin.id.clone(),
            role_id: RoleId::new("role_hq_member"),
            nickname: None,
            joined_at,
        },
    ];
    if !members.iter().any(|m| m.user_id == user.id) {
        members.push(Member {
            space_id: hq.id.clone(),
            user_id: user.id.clone(),
            role_id: RoleId::new("role_hq_member"),
            nickname: None,
            joined_at,
        });
    }

    let general_msgs = build_messages(CH_GENERAL, GENERAL, now, 1, &user, None);
    let design_msgs = build_messages(CH_DESIGN, DESIGN, now, 2, &user, None);
    let random_msgs = build_messages(CH_RANDOM, RANDOM, now, 3, &user, None);
    let dm_msgs = build_messages(CH_DM, DM, now, 4, &user, Some(&dm_partner));

    // Read states: leave 2 unread in #design, 1 in #random, 1 in the DM.
    let mut read_states = Vec::new();
    if let Some(last) = general_msgs.last() {
        read_states.push(ReadState {
            user_id: user.id.clone(),
            channel_id: ChannelId::new(CH_GENERAL),
            last_read_message_id: last.id.clone(),
            updated_at: now,
        });
    }
    // Leave the last two #design messages unread.
    if let Some(msg) = design_msgs.get(DESIGN.len().saturating_sub(3)) {
        read_states.push(ReadState {
            user_id: user.id.clone(),
            channel_id: ChannelId::new(CH_DESIGN),
            last_read_message_id: msg.id.clone(),
            updated_at: now,
        });
    }
    if let Some(msg) = random_msgs.get(RANDOM.len().saturating_sub(2)) {
        read_states.push(ReadState {
            user_id: user.id.clone(),
            channel_id: ChannelId::new(CH_RANDOM),
            last_read_message_id: msg.id.clone(),
            updated_at: now,
        });
    }
    if let Some(msg) = dm_msgs.get(DM.len().saturating_sub(2)) {
        read_states.push(ReadState {
            user_id: user.id.clone(),
            channel_id: ChannelId::new(CH_DM),
            last_read_message_id: msg.id.clone(),
            updated_at: now,
        });
    }

    let mut presence = vec![Presence {
        user_id: user.id.clone(),
        status: PresenceStatus::Online,
        last_seen_at: None,
    }];
    for p in [
        (&mikey, PresenceStatus::Online),
        (&maya, PresenceStatus::Online),
        (&jon, PresenceStatus::Online),
        (&rin, PresenceStatus::Away),
    ] {
        if !presence.iter().any(|existing| &existing.user_id == &p.0.id) {
            presence.push(Presence {
                user_id: p.0.id.clone(),
                status: p.1,
                last_seen_at: None,
            });
        }
    }

    let voice_states = vec![VoiceState {
        channel_id: ChannelId::new(CH_LOUNGE),
        participants: vec![
            VoiceParticipant {
                user_id: maya.id.clone(),
                muted: false,
                deafened: false,
                speaking: true,
                screen_sharing: false,
                joined_at: now - 4 * MINUTE_MS,
                session_id: Some(VoiceSessionId::new("demo-maya-voice")),
            },
            VoiceParticipant {
                user_id: jon.id.clone(),
                muted: true,
                deafened: false,
                speaking: false,
                screen_sharing: false,
                joined_at: now - 2 * MINUTE_MS,
                session_id: Some(VoiceSessionId::new("demo-jon-voice")),
            },
        ],
    }];

    let mut messages = Vec::with_capacity(total_message_count());
    messages.extend(general_msgs);
    messages.extend(design_msgs);
    messages.extend(random_msgs);
    messages.extend(dm_msgs);

    let unread = vec![
        (ChannelId::new(CH_DESIGN), 2),
        (ChannelId::new(CH_RANDOM), 1),
        (ChannelId::new(CH_DM), 1),
    ];

    let snapshot = Snapshot {
        user: user.clone(),
        spaces: vec![hq],
        channels,
        members,
        roles,
        users,
        devices: Vec::new(),
        read_states,
        presence,
        voice_states,
        transport: default_transport_modes(),
    };

    DemoSeed {
        snapshot,
        messages,
        unread,
        default_channel: ChannelId::new(CH_GENERAL),
        dm_partners: vec![(ChannelId::new(CH_DM), dm_partner.id.clone())],
        devices: Vec::new(),
    }
}

/// Extra content added when a demo user joins "Game Night" with [`DEMO_INVITE_CODE`].
#[derive(Clone, Debug)]
pub struct DemoSpacePack {
    /// The space.
    pub space: Space,
    /// Its channels.
    pub channels: Vec<Channel>,
    /// Members including the joining user.
    pub members: Vec<Member>,
    /// Roles.
    pub roles: Vec<Role>,
    /// Users referenced by the space.
    pub users: Vec<User>,
    /// Seeded messages in `#lobby`.
    pub messages: Vec<Message>,
    /// Seeded voice state for `Squad`.
    pub voice_states: Vec<VoiceState>,
}

/// Build the Game Night pack for `user` (who becomes a member).
pub fn game_night_pack(user: &User, now: i64) -> DemoSpacePack {
    let members_seed = seed_members();
    let maya = members_seed[0].clone();
    let jon = members_seed[1].clone();
    let rin = members_seed[2].clone();

    let space = Space {
        id: SpaceId::new(SPACE_GAME),
        owner_id: jon.id.clone(),
        name: "Game Night".to_owned(),
        created_at: SEED_CREATED_AT,
    };
    let lobby = Channel {
        id: ChannelId::new(CH_LOBBY),
        space_id: Some(space.id.clone()),
        kind: ChannelKind::Text,
        name: "lobby".to_owned(),
        topic: Some("Find a squad for tonight".to_owned()),
        position: 0,
        created_at: SEED_CREATED_AT,
    };
    let squad = Channel {
        id: ChannelId::new(CH_SQUAD),
        space_id: Some(space.id.clone()),
        kind: ChannelKind::Voice,
        name: "Squad".to_owned(),
        topic: Some("Voice for the squad".to_owned()),
        position: 1,
        created_at: SEED_CREATED_AT,
    };
    let roles = vec![
        Role {
            id: RoleId::new("role_game_owner"),
            space_id: space.id.clone(),
            name: "Owner".to_owned(),
            permissions: Permissions::all(),
            position: 2,
            is_default: false,
        },
        Role {
            id: RoleId::new("role_game_member"),
            space_id: space.id.clone(),
            name: "Member".to_owned(),
            permissions: Permissions::member_default(),
            position: 1,
            is_default: true,
        },
    ];

    let joined_at = now;
    let mut members = vec![
        Member {
            space_id: space.id.clone(),
            user_id: jon.id.clone(),
            role_id: RoleId::new("role_game_owner"),
            nickname: None,
            joined_at: SEED_CREATED_AT,
        },
        Member {
            space_id: space.id.clone(),
            user_id: maya.id.clone(),
            role_id: RoleId::new("role_game_member"),
            nickname: None,
            joined_at: SEED_CREATED_AT,
        },
        Member {
            space_id: space.id.clone(),
            user_id: rin.id.clone(),
            role_id: RoleId::new("role_game_member"),
            nickname: None,
            joined_at: SEED_CREATED_AT,
        },
    ];
    if !members.iter().any(|m| m.user_id == user.id) {
        members.push(Member {
            space_id: space.id.clone(),
            user_id: user.id.clone(),
            role_id: RoleId::new("role_game_member"),
            nickname: None,
            joined_at,
        });
    }

    let mut users = vec![maya.clone(), jon.clone(), rin.clone()];
    add_user(&mut users, user);

    let messages = build_messages(CH_LOBBY, LOBBY, now, 5, user, None);
    let voice_states = vec![VoiceState {
        channel_id: squad.id.clone(),
        participants: vec![VoiceParticipant {
            user_id: rin.id.clone(),
            muted: false,
            deafened: false,
            speaking: false,
            screen_sharing: false,
            joined_at: now - MINUTE_MS,
            session_id: Some(VoiceSessionId::new("demo-rin-voice")),
        }],
    }];

    DemoSpacePack {
        space,
        channels: vec![lobby, squad],
        members,
        roles,
        users,
        messages,
        voice_states,
    }
}

/// Transport modes used when demo backup is toggled on.
pub fn demo_backup_mode() -> TransportMode {
    TransportMode {
        service: blakevoicex_protocol::ServiceKind::Text,
        path: blakevoicex_protocol::TransportPath::P2p,
        until: None,
        reason: blakevoicex_protocol::SwitchReason::Manual,
        detail: Some("Demo backup path".to_owned()),
    }
}

// ---------------------------------------------------------------------------
// Auto replies / simulated incoming messages
// ---------------------------------------------------------------------------

/// A scripted member reply for demo auto-responders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DemoReply {
    /// Member who replies.
    pub author_id: UserId,
    /// Reply text.
    pub text: String,
    /// Optional emoji reaction this member adds to your message.
    pub reaction_emoji: Option<String>,
}

static REPLY_COUNTER: AtomicU64 = AtomicU64::new(1);

fn next_seq() -> u64 {
    REPLY_COUNTER.fetch_add(1, Ordering::Relaxed)
}

fn pick_lines<'a>(
    channel_name: &str,
    kind: ChannelKind,
    lines: &'a [&'a str],
    seq: u64,
) -> &'a str {
    let _ = (channel_name, kind);
    lines[(seq as usize) % lines.len()]
}

const REPLY_GENERAL: &[&str] = &[
    "That makes sense to me! 👍",
    "Nice — I'll take a look and report back.",
    "Love it. Let's keep the scope tight for v1.",
    "Good catch! I'll update the design notes.",
    "Agreed. Demo mode should show that off nicely.",
    "Haha, fair enough 😄",
    "Can you drop a screenshot in #design when it's ready?",
];

const REPLY_DESIGN: &[&str] = &[
    "I like it — clean and readable.",
    "Let's keep the accent subtle so messages stay the star.",
    "Works for me. Maybe bump the contrast a touch?",
    "That fits the rest of the UI really well.",
];

const REPLY_RANDOM: &[&str] = &[
    "lol true",
    "10/10 take 😂",
    "I'm putting that on a sticky note.",
    "Okay that made my day.",
];

const REPLY_LOBBY: &[&str] = &[
    "gg! Let's queue up in a bit.",
    "I'm online — ping me when you're ready.",
    "Squad voice is open, hop in!",
    "Count me in for the next round.",
];

const REPLY_DM: &[&str] = &[
    "Haha true 😄",
    "Sounds good to me!",
    "Let me check and get back to you.",
    "Nice! That's exactly what I hoped.",
    "You're on a roll today 🎉",
];

/// Pick a member who will answer in the given channel. Never returns the signed-in user.
pub fn responder_for(
    channel: &Channel,
    dm_partner: Option<&UserId>,
    me: &User,
    users: &[User],
) -> Option<UserId> {
    let exists_not_me = |id: &UserId| -> bool { id != &me.id && users.iter().any(|u| &u.id == id) };
    let prefer = |candidates: &[&str]| -> Option<UserId> {
        for c in candidates {
            let id = UserId::new(*c);
            if exists_not_me(&id) {
                return Some(id);
            }
        }
        users.iter().find(|u| u.id != me.id).map(|u| u.id.clone())
    };

    if channel.kind == ChannelKind::Dm {
        if let Some(partner) = dm_partner {
            if partner != &me.id {
                return Some(partner.clone());
            }
        }
        return prefer(&[USER_MAYA, USER_JON, USER_RIN]);
    }
    match channel.name.as_str() {
        "general" => prefer(&[USER_MAYA, USER_JON, USER_RIN]),
        "design" => prefer(&[USER_JON, USER_RIN, USER_MAYA]),
        "random" => prefer(&[USER_RIN, USER_JON, USER_MAYA]),
        "lobby" => prefer(&[USER_JON, USER_RIN, USER_MAYA]),
        _ => prefer(&[USER_MAYA, USER_JON, USER_RIN]),
    }
}

/// Build a deterministic-ish auto reply for a channel.
pub fn build_reply(channel: &Channel, responder: UserId, seq: u64) -> DemoReply {
    let text = match channel.kind {
        ChannelKind::Dm => pick_lines(&channel.name, channel.kind, REPLY_DM, seq).to_owned(),
        _ => match channel.name.as_str() {
            "design" => pick_lines(&channel.name, channel.kind, REPLY_DESIGN, seq).to_owned(),
            "random" => pick_lines(&channel.name, channel.kind, REPLY_RANDOM, seq).to_owned(),
            "lobby" => pick_lines(&channel.name, channel.kind, REPLY_LOBBY, seq).to_owned(),
            _ => pick_lines(&channel.name, channel.kind, REPLY_GENERAL, seq).to_owned(),
        },
    };
    let reaction_emoji = match seq % 6 {
        0 => Some("👍".to_owned()),
        2 => Some("🔥".to_owned()),
        4 => Some("❤️".to_owned()),
        _ => None,
    };
    DemoReply {
        author_id: responder,
        text,
        reaction_emoji,
    }
}

/// Build a reply for the next `SendMessage` / `DemoSimulateIncoming` (uses an internal counter).
pub fn next_reply(
    channel: &Channel,
    dm_partner: Option<&UserId>,
    me: &User,
    users: &[User],
) -> Option<DemoReply> {
    let responder = responder_for(channel, dm_partner, me, users)?;
    let seq = next_seq();
    Some(build_reply(channel, responder, seq))
}

/// Text for a simulated incoming message.
pub fn simulated_incoming_text(seq: u64) -> String {
    const LINES: &[&str] = &[
        "Quick heads-up: I just pushed a small update, take a look when you can.",
        "Anyone around? I could use a second pair of eyes on this.",
        "Just tried the latest build — it feels really snappy! 🚀",
        "Don't forget to check the unread badges, I think they update nicely now.",
        "Back at my desk. What are we testing next?",
        "That demo backup switch is such a cool touch.",
    ];
    LINES[(seq as usize) % LINES.len()].to_owned()
}

/// The demo backup transport mode description.
pub fn demo_backup_detail() -> String {
    "Demo backup path — messages stay in-process and nothing is lost".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_has_expected_shape_and_read_states() {
        let now = 1_800_000_000_000;
        let me = demo_user("mikey");
        let seed = seed_for(me.clone(), now);
        assert_eq!(seed.snapshot.user.id, me.id);
        assert_eq!(seed.snapshot.spaces.len(), 1);
        assert_eq!(seed.snapshot.spaces[0].name, "BlakeVoiceX HQ");
        let text_channels: Vec<_> = seed
            .snapshot
            .channels
            .iter()
            .filter(|c| c.space_id.is_some() && c.kind == ChannelKind::Text)
            .collect();
        assert_eq!(text_channels.len(), 3);
        let voice: Vec<_> = seed
            .snapshot
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Voice)
            .collect();
        assert_eq!(voice.len(), 1);
        assert_eq!(voice[0].name, "Lounge");
        let dms: Vec<_> = seed
            .snapshot
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Dm)
            .collect();
        assert_eq!(dms.len(), 1);
        assert_eq!(dms[0].name, "Maya");

        let general_count = seed
            .messages
            .iter()
            .filter(|m| m.channel_id.as_str() == CH_GENERAL)
            .count();
        assert_eq!(general_count, 58);
        assert!(general_count > 50);
        let design_count = seed
            .messages
            .iter()
            .filter(|m| m.channel_id.as_str() == CH_DESIGN)
            .count();
        assert_eq!(design_count, 12);
        assert!(seed.messages.iter().any(|m| m.edited_at.is_some()));
        assert!(seed.messages.iter().any(|m| !m.reactions.is_empty()));
        assert!(seed
            .messages
            .iter()
            .any(|m| m.reply_to.is_some() || m.reactions.len() > 1));
        // All ids are valid ULIDs and chronologically ordered per channel.
        for m in &seed.messages {
            assert!(m.id.is_valid_ulid(), "invalid ulid {}", m.id);
        }
        // Seeded messages in #general are ascending by created_at and id.
        let general: Vec<_> = seed
            .messages
            .iter()
            .filter(|m| m.channel_id.as_str() == CH_GENERAL)
            .collect();
        for pair in general.windows(2) {
            assert!(pair[0].created_at <= pair[1].created_at);
            assert!(pair[0].id < pair[1].id, "ULIDs must sort chronologically");
        }

        // Unread counts: design 2, random 1, DM 1.
        let unread = |ch: &str| {
            seed.unread
                .iter()
                .find(|(c, _)| c.as_str() == ch)
                .map(|(_, n)| *n)
                .unwrap_or(0)
        };
        assert_eq!(unread(CH_DESIGN), 2);
        assert_eq!(unread(CH_RANDOM), 1);
        assert_eq!(unread(CH_DM), 1);
        assert_eq!(unread(CH_GENERAL), 0);
        assert_eq!(seed.default_channel.as_str(), CH_GENERAL);

        // Voice state has seeded participants in Lounge.
        let lounge = seed
            .snapshot
            .voice_states
            .iter()
            .find(|v| v.channel_id.as_str() == CH_LOUNGE)
            .expect("lounge voice state");
        assert_eq!(lounge.participants.len(), 2);
    }

    #[test]
    fn unknown_username_gets_a_profile_and_game_night_pack() {
        let me = demo_user("alex");
        assert_eq!(me.username, "alex");
        assert_eq!(me.id.as_str(), "u_alex");
        assert_eq!(me.display_name.as_deref(), Some("Alex"));
        let pack = game_night_pack(&me, 1_800_000_000_000);
        assert_eq!(pack.space.name, "Game Night");
        assert!(pack.members.iter().any(|m| m.user_id == me.id));
        assert_eq!(pack.messages.len(), 5);
        assert!(pack
            .channels
            .iter()
            .any(|c| c.name == "Squad" && c.kind == ChannelKind::Voice));
    }

    #[test]
    fn replies_never_come_from_me() {
        let now = 1_800_000_000_000;
        for name in ["mikey", "maya", "jon", "rin", "alex"] {
            let me = demo_user(name);
            let seed = seed_for(me.clone(), now);
            for channel in &seed.snapshot.channels {
                if channel.kind == ChannelKind::Voice {
                    continue;
                }
                let reply = next_reply(
                    channel,
                    Some(&UserId::new(USER_MAYA)),
                    &me,
                    &seed.snapshot.users,
                )
                .expect("a responder");
                assert_ne!(
                    reply.author_id, me.id,
                    "user {name} channel {}",
                    channel.name
                );
                assert!(!reply.text.is_empty());
            }
        }
        let seq_a = build_reply(
            &demo_channel("general", ChannelKind::Text),
            UserId::new(USER_MAYA),
            2,
        );
        assert_eq!(seq_a.reaction_emoji.as_deref(), Some("🔥"));
        let seq_b = build_reply(
            &demo_channel("general", ChannelKind::Text),
            UserId::new(USER_MAYA),
            1,
        );
        assert_eq!(seq_b.reaction_emoji, None);
    }

    fn demo_channel(name: &str, kind: ChannelKind) -> Channel {
        Channel {
            id: ChannelId::new("c"),
            space_id: None,
            kind,
            name: name.to_owned(),
            topic: None,
            position: 0,
            created_at: 1,
        }
    }
}

-- BlakeVoiceX hub schema (v1).
--
-- Runtime note: the Durable Object bootstraps this exact schema automatically from
-- `crates/worker/src/db.rs` (`SCHEMA`) inside `Hub::new` using
-- `state.block_concurrency_while(...)`, so a fresh deployment needs no manual SQL step.
-- This file mirrors that schema for reference, review, and offline SQLite tooling.
-- Keep the two in sync when changing tables or indexes.

CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL COLLATE NOCASE UNIQUE,
    display_name TEXT,
    email TEXT,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    public_key TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER
);

CREATE TABLE IF NOT EXISTS spaces (
    id TEXT PRIMARY KEY,
    owner_id TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS channels (
    id TEXT PRIMARY KEY,
    space_id TEXT,
    kind TEXT NOT NULL,
    name TEXT NOT NULL,
    topic TEXT,
    position INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS members (
    space_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    role_id TEXT NOT NULL,
    nickname TEXT,
    joined_at INTEGER NOT NULL,
    PRIMARY KEY (space_id, user_id)
);

CREATE TABLE IF NOT EXISTS roles (
    id TEXT PRIMARY KEY,
    space_id TEXT NOT NULL,
    name TEXT NOT NULL,
    permissions INTEGER NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    is_default INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS overwrites (
    channel_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    allow INTEGER NOT NULL,
    deny INTEGER NOT NULL,
    PRIMARY KEY (channel_id, target_kind, target_id)
);

CREATE TABLE IF NOT EXISTS dm_members (
    channel_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    PRIMARY KEY (channel_id, user_id)
);

CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL,
    author_id TEXT NOT NULL,
    text TEXT NOT NULL,
    reply_to TEXT,
    created_at INTEGER NOT NULL,
    edited_at INTEGER,
    signature TEXT
);

CREATE TABLE IF NOT EXISTS attachments (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL,
    message_id TEXT,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    content_type TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    data BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS reactions (
    message_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    emoji TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (message_id, user_id, emoji)
);

CREATE TABLE IF NOT EXISTS invites (
    code TEXT PRIMARY KEY,
    space_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    expires_at INTEGER
);

CREATE TABLE IF NOT EXISTS read_states (
    user_id TEXT NOT NULL,
    channel_id TEXT NOT NULL,
    last_read_message_id TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, channel_id)
);

CREATE TABLE IF NOT EXISTS usage_daily (
    date TEXT PRIMARY KEY,
    requests INTEGER NOT NULL DEFAULT 0,
    writes INTEGER NOT NULL DEFAULT 0,
    voice_seconds INTEGER NOT NULL DEFAULT 0,
    download_bytes INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS bans (
    space_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    reason TEXT,
    PRIMARY KEY (space_id, user_id)
);

CREATE TABLE IF NOT EXISTS voice_sessions (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    muted INTEGER NOT NULL DEFAULT 0,
    deafened INTEGER NOT NULL DEFAULT 0,
    speaking INTEGER NOT NULL DEFAULT 0,
    screen_sharing INTEGER NOT NULL DEFAULT 0,
    joined_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL DEFAULT 0,
    UNIQUE (channel_id, user_id)
);

CREATE TABLE IF NOT EXISTS event_log (
    seq INTEGER PRIMARY KEY,
    frame BLOB NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_channels_space ON channels (space_id);
CREATE INDEX IF NOT EXISTS idx_members_user ON members (user_id);
CREATE INDEX IF NOT EXISTS idx_roles_space ON roles (space_id);
CREATE INDEX IF NOT EXISTS idx_messages_channel ON messages (channel_id, id);
CREATE INDEX IF NOT EXISTS idx_attachments_channel ON attachments (channel_id);
CREATE INDEX IF NOT EXISTS idx_attachments_message ON attachments (message_id);
CREATE INDEX IF NOT EXISTS idx_reactions_message ON reactions (message_id);
CREATE INDEX IF NOT EXISTS idx_dm_members_user ON dm_members (user_id);
CREATE INDEX IF NOT EXISTS idx_devices_user ON devices (user_id);
CREATE INDEX IF NOT EXISTS idx_voice_channel ON voice_sessions (channel_id);
CREATE INDEX IF NOT EXISTS idx_voice_user ON voice_sessions (user_id);
CREATE INDEX IF NOT EXISTS idx_read_states_channel ON read_states (channel_id);
CREATE INDEX IF NOT EXISTS idx_bans_user ON bans (user_id);

-- Default meta rows that the hub also seeds on bootstrap.
INSERT OR IGNORE INTO meta (key, value) VALUES ('next_seq', '0');
INSERT OR IGNORE INTO meta (key, value) VALUES
    ('transport_modes', '[{"service":"text","path":"cloud","until":null,"reason":"restored","detail":null},{"service":"voice","path":"cloud","until":null,"reason":"restored","detail":null}]');
INSERT OR IGNORE INTO meta (key, value) VALUES ('usage_day', '');
INSERT OR IGNORE INTO meta (key, value) VALUES ('usage_month', '');

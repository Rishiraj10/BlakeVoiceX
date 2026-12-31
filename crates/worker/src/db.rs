//! Durable Object SQLite schema and bound-parameter query helpers.
//!
//! All persistent hub state lives in SQLite; in-memory caches are limited to rate-limit
//! buckets and the JWKS cache (the latter lives in the Worker isolate, not the DO).
//! Domain-changing statements go through [`Db::execute`], which counts one write per
//! modifying statement for daily quota accounting. Usage/meta/event-log bookkeeping uses
//! [`Db::internal_write`] so it does not recursively inflate the user write counter.

use blakevoicex_protocol::events::default_transport_modes;
use blakevoicex_protocol::ids::VoiceSessionId;
use blakevoicex_protocol::models::{
    Attachment, BanEntry, BlockEntry, Channel, ChannelKind, Device, FriendEntry, Invite, Member,
    Message, ReactionGroup, ReadState, Role, Space, UsageRecord, User, VoiceParticipant,
    VoiceState,
};
use blakevoicex_protocol::permissions::{
    compute_permissions, OverwriteTarget, PermissionOverwrite, Permissions,
};
use std::cell::Cell;
use worker::{SqlCursor, SqlStorage, SqlStorageValue as Val};

pub type Row = Vec<Val>;
pub type DbResult<T> = worker::Result<T>;

pub const SCHEMA: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
    "CREATE TABLE IF NOT EXISTS users (id TEXT PRIMARY KEY, username TEXT NOT NULL COLLATE NOCASE UNIQUE, display_name TEXT, email TEXT, created_at INTEGER NOT NULL)",
    "CREATE TABLE IF NOT EXISTS devices (id TEXT PRIMARY KEY, user_id TEXT NOT NULL, public_key TEXT NOT NULL, name TEXT NOT NULL, created_at INTEGER NOT NULL, last_seen_at INTEGER)",
    "CREATE TABLE IF NOT EXISTS spaces (id TEXT PRIMARY KEY, owner_id TEXT NOT NULL, name TEXT NOT NULL, created_at INTEGER NOT NULL)",
    "CREATE TABLE IF NOT EXISTS channels (id TEXT PRIMARY KEY, space_id TEXT, kind TEXT NOT NULL, name TEXT NOT NULL, topic TEXT, position INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL)",
    "CREATE TABLE IF NOT EXISTS members (space_id TEXT NOT NULL, user_id TEXT NOT NULL, role_id TEXT NOT NULL, nickname TEXT, joined_at INTEGER NOT NULL, PRIMARY KEY(space_id, user_id))",
    "CREATE TABLE IF NOT EXISTS roles (id TEXT PRIMARY KEY, space_id TEXT NOT NULL, name TEXT NOT NULL, permissions INTEGER NOT NULL, position INTEGER NOT NULL DEFAULT 0, is_default INTEGER NOT NULL DEFAULT 0)",
    "CREATE TABLE IF NOT EXISTS overwrites (channel_id TEXT NOT NULL, target_kind TEXT NOT NULL, target_id TEXT NOT NULL, allow INTEGER NOT NULL, deny INTEGER NOT NULL, PRIMARY KEY(channel_id, target_kind, target_id))",
    "CREATE TABLE IF NOT EXISTS dm_members (channel_id TEXT NOT NULL, user_id TEXT NOT NULL, PRIMARY KEY(channel_id, user_id))",
    "CREATE TABLE IF NOT EXISTS messages (id TEXT PRIMARY KEY, channel_id TEXT NOT NULL, author_id TEXT NOT NULL, text TEXT NOT NULL, reply_to TEXT, created_at INTEGER NOT NULL, edited_at INTEGER, signature TEXT)",
    "CREATE TABLE IF NOT EXISTS attachments (id TEXT PRIMARY KEY, channel_id TEXT NOT NULL, message_id TEXT, name TEXT NOT NULL, size INTEGER NOT NULL, content_type TEXT NOT NULL, created_at INTEGER NOT NULL, data BLOB NOT NULL)",
    "CREATE TABLE IF NOT EXISTS reactions (message_id TEXT NOT NULL, user_id TEXT NOT NULL, emoji TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY(message_id, user_id, emoji))",
    "CREATE TABLE IF NOT EXISTS invites (code TEXT PRIMARY KEY, space_id TEXT NOT NULL, created_by TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER)",
    "CREATE TABLE IF NOT EXISTS read_states (user_id TEXT NOT NULL, channel_id TEXT NOT NULL, last_read_message_id TEXT NOT NULL, updated_at INTEGER NOT NULL, PRIMARY KEY(user_id, channel_id))",
    "CREATE TABLE IF NOT EXISTS usage_daily (date TEXT PRIMARY KEY, requests INTEGER NOT NULL DEFAULT 0, writes INTEGER NOT NULL DEFAULT 0, voice_seconds INTEGER NOT NULL DEFAULT 0, download_bytes INTEGER NOT NULL DEFAULT 0)",
    "CREATE TABLE IF NOT EXISTS bans (space_id TEXT NOT NULL, user_id TEXT NOT NULL, created_by TEXT NOT NULL, created_at INTEGER NOT NULL, reason TEXT, PRIMARY KEY(space_id, user_id))",
    "CREATE TABLE IF NOT EXISTS friends (user_id TEXT NOT NULL, friend_id TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY(user_id, friend_id))",
    "CREATE TABLE IF NOT EXISTS blocks (user_id TEXT NOT NULL, blocked_id TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY(user_id, blocked_id))",
    "CREATE TABLE IF NOT EXISTS voice_sessions (id TEXT PRIMARY KEY, channel_id TEXT NOT NULL, user_id TEXT NOT NULL, muted INTEGER NOT NULL DEFAULT 0, deafened INTEGER NOT NULL DEFAULT 0, speaking INTEGER NOT NULL DEFAULT 0, screen_sharing INTEGER NOT NULL DEFAULT 0, joined_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL DEFAULT 0, UNIQUE(channel_id, user_id))",
    "CREATE TABLE IF NOT EXISTS event_log (seq INTEGER PRIMARY KEY, frame BLOB NOT NULL, created_at INTEGER NOT NULL)",
    "CREATE INDEX IF NOT EXISTS idx_channels_space ON channels(space_id)",
    "CREATE INDEX IF NOT EXISTS idx_members_user ON members(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_roles_space ON roles(space_id)",
    "CREATE INDEX IF NOT EXISTS idx_messages_channel ON messages(channel_id, id)",
    "CREATE INDEX IF NOT EXISTS idx_attachments_channel ON attachments(channel_id)",
    "CREATE INDEX IF NOT EXISTS idx_attachments_message ON attachments(message_id)",
    "CREATE INDEX IF NOT EXISTS idx_reactions_message ON reactions(message_id)",
    "CREATE INDEX IF NOT EXISTS idx_dm_members_user ON dm_members(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_devices_user ON devices(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_voice_channel ON voice_sessions(channel_id)",
    "CREATE INDEX IF NOT EXISTS idx_voice_user ON voice_sessions(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_read_states_channel ON read_states(channel_id)",
    "CREATE INDEX IF NOT EXISTS idx_bans_user ON bans(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_friends_user ON friends(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_blocks_user ON blocks(user_id)",
    "CREATE INDEX IF NOT EXISTS idx_blocks_blocked ON blocks(blocked_id)",
];

/// Bootstrap the schema and default meta rows. Safe to run on every DO construction.
pub fn bootstrap(sql: &SqlStorage) -> DbResult<()> {
    for stmt in SCHEMA {
        sql.exec(*stmt, None)?;
    }
    let defaults = [
        ("next_seq", "0".to_owned()),
        (
            "transport_modes",
            serde_json::to_string(&default_transport_modes()).unwrap_or_else(|_| "[]".to_owned()),
        ),
        ("usage_day", String::new()),
        ("usage_month", String::new()),
    ];
    for (key, value) in defaults {
        sql.exec(
            "INSERT OR IGNORE INTO meta(key, value) VALUES (?, ?)",
            Some(vec![Val::from(key), Val::from(value)]),
        )?;
    }
    Ok(())
}

pub fn i_of(v: &Val) -> i64 {
    match v {
        Val::Integer(i) => *i,
        Val::Float(f) => *f as i64,
        Val::Boolean(b) => i64::from(*b),
        Val::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

pub fn opt_i_of(v: &Val) -> Option<i64> {
    match v {
        Val::Null => None,
        other => Some(i_of(other)),
    }
}

pub fn s_of(v: &Val) -> String {
    match v {
        Val::String(s) => s.clone(),
        Val::Integer(i) => i.to_string(),
        Val::Float(f) => f.to_string(),
        Val::Boolean(b) => b.to_string(),
        Val::Blob(_) | Val::Null => String::new(),
    }
}

pub fn opt_s_of(v: &Val) -> Option<String> {
    match v {
        Val::Null => None,
        other => Some(s_of(other)),
    }
}

pub fn blob_of(v: &Val) -> Vec<u8> {
    match v {
        Val::Blob(b) => b.clone(),
        _ => Vec::new(),
    }
}

pub fn bool_of(v: &Val) -> bool {
    match v {
        Val::String(s) if s.eq_ignore_ascii_case("true") => true,
        Val::String(s) if s.eq_ignore_ascii_case("false") => false,
        other => i_of(other) != 0,
    }
}

pub fn opt_s(v: Option<&str>) -> Val {
    match v {
        Some(s) => Val::String(s.to_owned()),
        None => Val::Null,
    }
}

pub fn opt_i(v: Option<i64>) -> Val {
    match v {
        Some(i) => Val::Integer(i),
        None => Val::Null,
    }
}

pub struct Db {
    sql: SqlStorage,
    writes: Cell<u64>,
}

impl Db {
    pub fn new(sql: SqlStorage) -> Self {
        Self {
            sql,
            writes: Cell::new(0),
        }
    }

    pub fn take_writes(&self) -> u64 {
        let n = self.writes.replace(0);
        n
    }

    /// Read-only query. Returns raw row vectors.
    pub fn rows(&self, sql: &str, binds: Vec<Val>) -> DbResult<Vec<Row>> {
        let cursor: SqlCursor = self.sql.exec(sql, Some(binds))?;
        cursor.raw().collect()
    }

    pub fn row(&self, sql: &str, binds: Vec<Val>) -> DbResult<Option<Row>> {
        Ok(self.rows(sql, binds)?.into_iter().next())
    }

    /// Run a domain-modifying statement and count one write for quota accounting.
    pub fn execute(&self, sql: &str, binds: Vec<Val>) -> DbResult<SqlCursor> {
        let cursor = self.sql.exec(sql, Some(binds))?;
        self.writes.set(self.writes.get().saturating_add(1));
        let date = crate::quota::utc_date(crate::util::now_ms());
        self.usage_add_writes(&date, 1)?;
        Ok(cursor)
    }

    /// Execute a domain-modifying statement and return how many rows were affected.
    pub fn execute_changed(&self, sql: &str, binds: Vec<Val>) -> DbResult<usize> {
        let cursor = self.execute(sql, binds)?;
        Ok(cursor.rows_written())
    }

    /// Bookkeeping write that does not count against the user's daily row-write quota.
    pub fn internal_write(&self, sql: &str, binds: Vec<Val>) -> DbResult<()> {
        self.sql.exec(sql, Some(binds))?;
        Ok(())
    }

    // ---- meta -------------------------------------------------------------

    pub fn get_meta(&self, key: &str) -> DbResult<Option<String>> {
        Ok(self
            .row("SELECT value FROM meta WHERE key = ?", vec![Val::from(key)])?
            .map(|r| s_of(&r[0])))
    }

    pub fn set_meta(&self, key: &str, value: &str) -> DbResult<()> {
        self.internal_write(
            "INSERT INTO meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            vec![Val::from(key), Val::from(value)],
        )
    }

    // ---- usage ------------------------------------------------------------

    pub fn usage_ensure_day(&self, date: &str) -> DbResult<()> {
        self.internal_write(
            "INSERT OR IGNORE INTO usage_daily(date, requests, writes, voice_seconds, download_bytes) VALUES (?, 0, 0, 0, 0)",
            vec![Val::from(date)],
        )
    }

    pub fn usage_add_request(&self, date: &str) -> DbResult<()> {
        self.usage_ensure_day(date)?;
        self.internal_write(
            "UPDATE usage_daily SET requests = requests + 1 WHERE date = ?",
            vec![Val::from(date)],
        )
    }

    pub fn usage_add_writes(&self, date: &str, writes: u64) -> DbResult<()> {
        if writes == 0 {
            return Ok(());
        }
        self.usage_ensure_day(date)?;
        self.internal_write(
            "UPDATE usage_daily SET writes = writes + ? WHERE date = ?",
            vec![Val::Integer(writes as i64), Val::from(date)],
        )
    }

    pub fn usage_add_voice_seconds(&self, date: &str, seconds: u64) -> DbResult<()> {
        if seconds == 0 {
            return Ok(());
        }
        self.usage_ensure_day(date)?;
        self.internal_write(
            "UPDATE usage_daily SET voice_seconds = voice_seconds + ? WHERE date = ?",
            vec![Val::Integer(seconds as i64), Val::from(date)],
        )
    }

    pub fn usage_add_download_bytes(&self, date: &str, bytes: u64) -> DbResult<()> {
        if bytes == 0 {
            return Ok(());
        }
        self.usage_ensure_day(date)?;
        self.internal_write(
            "UPDATE usage_daily SET download_bytes = download_bytes + ? WHERE date = ?",
            vec![Val::Integer(bytes as i64), Val::from(date)],
        )
    }

    fn usage_from_row(row: &Row) -> UsageRecord {
        UsageRecord {
            date: s_of(&row[0]),
            requests: i_of(&row[1]).max(0) as u64,
            writes: i_of(&row[2]).max(0) as u64,
            voice_seconds: i_of(&row[3]).max(0) as u64,
            download_bytes: i_of(&row[4]).max(0) as u64,
        }
    }

    pub fn usage_row(&self, date: &str) -> DbResult<Option<UsageRecord>> {
        Ok(self
            .row(
                "SELECT date, requests, writes, voice_seconds, download_bytes FROM usage_daily WHERE date = ?",
                vec![Val::from(date)],
            )?
            .map(|r| Self::usage_from_row(&r)))
    }

    pub fn usage_rows(&self, limit: usize) -> DbResult<Vec<UsageRecord>> {
        let rows = self.rows(
            "SELECT date, requests, writes, voice_seconds, download_bytes FROM usage_daily ORDER BY date DESC LIMIT ?",
            vec![Val::Integer(limit as i64)],
        )?;
        Ok(rows.iter().map(Self::usage_from_row).collect())
    }

    pub fn usage_month_rows(&self, month: &str) -> DbResult<Vec<UsageRecord>> {
        let rows = self.rows(
            "SELECT date, requests, writes, voice_seconds, download_bytes FROM usage_daily WHERE date LIKE ? ORDER BY date ASC",
            vec![Val::from(format!("{month}-%"))],
        )?;
        Ok(rows.iter().map(Self::usage_from_row).collect())
    }

    // ---- users & devices --------------------------------------------------

    fn user_from_row(row: &Row) -> UserRow {
        UserRow {
            id: s_of(&row[0]),
            username: s_of(&row[1]),
            display_name: opt_s_of(&row[2]),
            email: opt_s_of(&row[3]),
            created_at: i_of(&row[4]),
        }
    }

    pub fn user_by_id(&self, id: &str) -> DbResult<Option<UserRow>> {
        Ok(self
            .row(
                "SELECT id, username, display_name, email, created_at FROM users WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::user_from_row(&r)))
    }

    pub fn user_by_username(&self, username: &str) -> DbResult<Option<UserRow>> {
        Ok(self
            .row(
                "SELECT id, username, display_name, email, created_at FROM users WHERE username = ? COLLATE NOCASE",
                vec![Val::from(username)],
            )?
            .map(|r| Self::user_from_row(&r)))
    }

    pub fn insert_user(&self, user: &User, email: Option<&str>) -> DbResult<()> {
        self.execute(
            "INSERT INTO users(id, username, display_name, email, created_at) VALUES (?, ?, ?, ?, ?)",
            vec![
                Val::from(user.id.as_str()),
                Val::from(user.username.as_str()),
                opt_s(user.display_name.as_deref()),
                opt_s(email),
                Val::Integer(user.created_at),
            ],
        )?;
        Ok(())
    }

    fn device_from_row(row: &Row) -> DeviceRow {
        DeviceRow {
            id: s_of(&row[0]),
            user_id: s_of(&row[1]),
            public_key: s_of(&row[2]),
            name: s_of(&row[3]),
            created_at: i_of(&row[4]),
            last_seen_at: opt_i_of(&row[5]),
        }
    }

    pub fn device_by_id(&self, id: &str) -> DbResult<Option<DeviceRow>> {
        Ok(self
            .row(
                "SELECT id, user_id, public_key, name, created_at, last_seen_at FROM devices WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::device_from_row(&r)))
    }

    pub fn devices_for_user(&self, user_id: &str) -> DbResult<Vec<DeviceRow>> {
        let rows = self.rows(
            "SELECT id, user_id, public_key, name, created_at, last_seen_at FROM devices WHERE user_id = ? ORDER BY created_at ASC, id ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows.iter().map(Self::device_from_row).collect())
    }

    pub fn insert_device(&self, device: &Device) -> DbResult<()> {
        self.execute(
            "INSERT INTO devices(id, user_id, public_key, name, created_at, last_seen_at) VALUES (?, ?, ?, ?, ?, ?)",
            vec![
                Val::from(device.id.as_str()),
                Val::from(device.user_id.as_str()),
                Val::from(device.public_key.as_str()),
                Val::from(device.name.as_str()),
                Val::Integer(device.created_at),
                opt_i(device.last_seen_at),
            ],
        )?;
        Ok(())
    }

    pub fn update_device(&self, id: &str, public_key: &str, name: &str, now: i64) -> DbResult<()> {
        self.execute(
            "UPDATE devices SET public_key = ?, name = ?, last_seen_at = ? WHERE id = ?",
            vec![
                Val::from(public_key),
                Val::from(name),
                Val::Integer(now),
                Val::from(id),
            ],
        )?;
        Ok(())
    }

    // ---- spaces, channels, members, roles, overwrites ---------------------

    fn space_from_row(row: &Row) -> Space {
        Space {
            id: s_of(&row[0]).into(),
            owner_id: s_of(&row[1]).into(),
            name: s_of(&row[2]),
            created_at: i_of(&row[3]),
        }
    }

    pub fn space_by_id(&self, id: &str) -> DbResult<Option<Space>> {
        Ok(self
            .row(
                "SELECT id, owner_id, name, created_at FROM spaces WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::space_from_row(&r)))
    }

    pub fn spaces_for_user(&self, user_id: &str) -> DbResult<Vec<Space>> {
        let rows = self.rows(
            "SELECT s.id, s.owner_id, s.name, s.created_at FROM spaces s JOIN members m ON m.space_id = s.id WHERE m.user_id = ? ORDER BY s.created_at ASC, s.id ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows.iter().map(Self::space_from_row).collect())
    }

    pub fn insert_space(&self, space: &Space) -> DbResult<()> {
        self.execute(
            "INSERT INTO spaces(id, owner_id, name, created_at) VALUES (?, ?, ?, ?)",
            vec![
                Val::from(space.id.as_str()),
                Val::from(space.owner_id.as_str()),
                Val::from(space.name.as_str()),
                Val::Integer(space.created_at),
            ],
        )?;
        Ok(())
    }

    pub fn channel_kind(raw: &str) -> ChannelKind {
        match raw {
            "voice" => ChannelKind::Voice,
            "dm" => ChannelKind::Dm,
            _ => ChannelKind::Text,
        }
    }

    pub fn kind_str(kind: ChannelKind) -> &'static str {
        match kind {
            ChannelKind::Text => "text",
            ChannelKind::Voice => "voice",
            ChannelKind::Dm => "dm",
        }
    }

    fn channel_from_row(row: &Row) -> Channel {
        Channel {
            id: s_of(&row[0]).into(),
            space_id: opt_s_of(&row[1]).map(Into::into),
            kind: Self::channel_kind(&s_of(&row[2])),
            name: s_of(&row[3]),
            topic: opt_s_of(&row[4]),
            position: i_of(&row[5]) as i32,
            created_at: i_of(&row[6]),
        }
    }

    pub fn channel_by_id(&self, id: &str) -> DbResult<Option<Channel>> {
        Ok(self
            .row(
                "SELECT id, space_id, kind, name, topic, position, created_at FROM channels WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::channel_from_row(&r)))
    }

    pub fn channels_for_space(&self, space_id: &str) -> DbResult<Vec<Channel>> {
        let rows = self.rows(
            "SELECT id, space_id, kind, name, topic, position, created_at FROM channels WHERE space_id = ? ORDER BY position ASC, created_at ASC, id ASC",
            vec![Val::from(space_id)],
        )?;
        Ok(rows.iter().map(Self::channel_from_row).collect())
    }

    pub fn dm_channels_for_user(&self, user_id: &str) -> DbResult<Vec<Channel>> {
        let rows = self.rows(
            "SELECT c.id, c.space_id, c.kind, c.name, c.topic, c.position, c.created_at FROM channels c JOIN dm_members d ON d.channel_id = c.id WHERE d.user_id = ? AND c.kind = 'dm' ORDER BY c.created_at ASC, c.id ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows.iter().map(Self::channel_from_row).collect())
    }

    pub fn insert_channel(&self, channel: &Channel) -> DbResult<()> {
        self.execute(
            "INSERT INTO channels(id, space_id, kind, name, topic, position, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
            vec![
                Val::from(channel.id.as_str()),
                opt_s(channel.space_id.as_ref().map(|s| s.as_str())),
                Val::from(Self::kind_str(channel.kind)),
                Val::from(channel.name.as_str()),
                opt_s(channel.topic.as_deref()),
                Val::Integer(i64::from(channel.position)),
                Val::Integer(channel.created_at),
            ],
        )?;
        Ok(())
    }

    pub fn next_channel_position(&self, space_id: &str) -> DbResult<i32> {
        let row = self.row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM channels WHERE space_id = ?",
            vec![Val::from(space_id)],
        )?;
        Ok(row.map(|r| i_of(&r[0]) as i32).unwrap_or(0).max(1))
    }

    fn member_from_row(row: &Row) -> Member {
        Member {
            space_id: s_of(&row[0]).into(),
            user_id: s_of(&row[1]).into(),
            role_id: s_of(&row[2]).into(),
            nickname: opt_s_of(&row[3]),
            joined_at: i_of(&row[4]),
        }
    }

    pub fn member(&self, space_id: &str, user_id: &str) -> DbResult<Option<Member>> {
        Ok(self
            .row(
                "SELECT space_id, user_id, role_id, nickname, joined_at FROM members WHERE space_id = ? AND user_id = ?",
                vec![Val::from(space_id), Val::from(user_id)],
            )?
            .map(|r| Self::member_from_row(&r)))
    }

    pub fn members_for_space(&self, space_id: &str) -> DbResult<Vec<Member>> {
        let rows = self.rows(
            "SELECT space_id, user_id, role_id, nickname, joined_at FROM members WHERE space_id = ? ORDER BY joined_at ASC, user_id ASC",
            vec![Val::from(space_id)],
        )?;
        Ok(rows.iter().map(Self::member_from_row).collect())
    }

    pub fn insert_member(&self, member: &Member) -> DbResult<()> {
        self.execute(
            "INSERT INTO members(space_id, user_id, role_id, nickname, joined_at) VALUES (?, ?, ?, ?, ?)",
            vec![
                Val::from(member.space_id.as_str()),
                Val::from(member.user_id.as_str()),
                Val::from(member.role_id.as_str()),
                opt_s(member.nickname.as_deref()),
                Val::Integer(member.joined_at),
            ],
        )?;
        Ok(())
    }

    pub fn update_member_role(
        &self,
        space_id: &str,
        user_id: &str,
        role_id: &str,
    ) -> DbResult<usize> {
        self.execute_changed(
            "UPDATE members SET role_id = ? WHERE space_id = ? AND user_id = ?",
            vec![Val::from(role_id), Val::from(space_id), Val::from(user_id)],
        )
    }

    pub fn delete_member(&self, space_id: &str, user_id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM members WHERE space_id = ? AND user_id = ?",
            vec![Val::from(space_id), Val::from(user_id)],
        )
    }

    fn role_from_row(row: &Row) -> Role {
        Role {
            id: s_of(&row[0]).into(),
            space_id: s_of(&row[1]).into(),
            name: s_of(&row[2]),
            permissions: Permissions::from_bits(i_of(&row[3]).max(0) as u64),
            position: i_of(&row[4]) as i32,
            is_default: bool_of(&row[5]),
        }
    }

    pub fn role_by_id(&self, id: &str) -> DbResult<Option<Role>> {
        Ok(self
            .row(
                "SELECT id, space_id, name, permissions, position, is_default FROM roles WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::role_from_row(&r)))
    }

    pub fn roles_for_space(&self, space_id: &str) -> DbResult<Vec<Role>> {
        let rows = self.rows(
            "SELECT id, space_id, name, permissions, position, is_default FROM roles WHERE space_id = ? ORDER BY position ASC, id ASC",
            vec![Val::from(space_id)],
        )?;
        Ok(rows.iter().map(Self::role_from_row).collect())
    }

    pub fn default_role_for_space(&self, space_id: &str) -> DbResult<Option<Role>> {
        if let Some(row) = self.row(
            "SELECT id, space_id, name, permissions, position, is_default FROM roles WHERE space_id = ? AND is_default = 1 LIMIT 1",
            vec![Val::from(space_id)],
        )? {
            return Ok(Some(Self::role_from_row(&row)));
        }
        // Self-heal spaces created when is_default was bound as a JS boolean instead of integer 1.
        let fallback = self
            .row(
                "SELECT id, space_id, name, permissions, position, is_default FROM roles WHERE space_id = ? ORDER BY CASE WHEN name = '@everyone' THEN 0 ELSE 1 END, position ASC, id ASC LIMIT 1",
                vec![Val::from(space_id)],
            )?
            .map(|r| Self::role_from_row(&r));
        if let Some(mut role) = fallback {
            role.is_default = true;
            let _ = self.internal_write(
                "UPDATE roles SET is_default = 1 WHERE id = ?",
                vec![Val::from(role.id.as_str())],
            );
            return Ok(Some(role));
        }
        Ok(None)
    }

    pub fn insert_role(&self, role: &Role) -> DbResult<()> {
        self.execute(
            "INSERT INTO roles(id, space_id, name, permissions, position, is_default) VALUES (?, ?, ?, ?, ?, ?)",
            vec![
                Val::from(role.id.as_str()),
                Val::from(role.space_id.as_str()),
                Val::from(role.name.as_str()),
                Val::Integer(role.permissions.bits() as i64),
                Val::Integer(i64::from(role.position)),
                Val::Integer(i64::from(role.is_default)),
            ],
        )?;
        Ok(())
    }

    pub fn update_role(&self, role: &Role) -> DbResult<()> {
        self.execute(
            "UPDATE roles SET name = ?, permissions = ?, position = ? WHERE id = ?",
            vec![
                Val::from(role.name.as_str()),
                Val::Integer(role.permissions.bits() as i64),
                Val::Integer(i64::from(role.position)),
                Val::from(role.id.as_str()),
            ],
        )?;
        Ok(())
    }

    pub fn delete_role(&self, id: &str) -> DbResult<usize> {
        self.execute_changed("DELETE FROM roles WHERE id = ?", vec![Val::from(id)])
    }

    pub fn overwrites_for_channel(&self, channel_id: &str) -> DbResult<Vec<PermissionOverwrite>> {
        let rows = self.rows(
            "SELECT target_kind, target_id, allow, deny FROM overwrites WHERE channel_id = ? ORDER BY target_kind ASC, target_id ASC",
            vec![Val::from(channel_id)],
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let kind = s_of(&row[0]);
            let id = s_of(&row[1]);
            let Some(target) = OverwriteTarget::from_kind_and_id(&kind, &id) else {
                continue;
            };
            out.push(PermissionOverwrite {
                target,
                allow: Permissions::from_bits(i_of(&row[2]).max(0) as u64),
                deny: Permissions::from_bits(i_of(&row[3]).max(0) as u64),
            });
        }
        Ok(out)
    }

    pub fn upsert_overwrite(
        &self,
        channel_id: &str,
        target: &OverwriteTarget,
        allow: Permissions,
        deny: Permissions,
    ) -> DbResult<()> {
        self.execute(
            "INSERT INTO overwrites(channel_id, target_kind, target_id, allow, deny) VALUES (?, ?, ?, ?, ?) ON CONFLICT(channel_id, target_kind, target_id) DO UPDATE SET allow = excluded.allow, deny = excluded.deny",
            vec![
                Val::from(channel_id),
                Val::from(target.kind_str()),
                Val::from(target.id_str()),
                Val::Integer(allow.bits() as i64),
                Val::Integer(deny.bits() as i64),
            ],
        )?;
        Ok(())
    }

    pub fn delete_overwrite(
        &self,
        channel_id: &str,
        kind: &str,
        target_id: &str,
    ) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM overwrites WHERE channel_id = ? AND target_kind = ? AND target_id = ?",
            vec![Val::from(channel_id), Val::from(kind), Val::from(target_id)],
        )
    }

    pub fn delete_overwrites_for_role(&self, role_id: &str) -> DbResult<()> {
        self.execute(
            "DELETE FROM overwrites WHERE target_kind = 'role' AND target_id = ?",
            vec![Val::from(role_id)],
        )?;
        Ok(())
    }

    // ---- DMs --------------------------------------------------------------

    pub fn find_dm_channel(&self, user_a: &str, user_b: &str) -> DbResult<Option<Channel>> {
        let row = self.row(
            "SELECT c.id, c.space_id, c.kind, c.name, c.topic, c.position, c.created_at FROM channels c WHERE c.kind = 'dm' AND c.id IN (SELECT channel_id FROM dm_members WHERE user_id = ?) AND c.id IN (SELECT channel_id FROM dm_members WHERE user_id = ?) LIMIT 1",
            vec![Val::from(user_a), Val::from(user_b)],
        )?;
        if let Some(row) = row {
            Ok(Some(Self::channel_from_row(&row)))
        } else {
            // Fallback for any channel with exactly these two participants.
            let rows = self.rows(
                "SELECT channel_id FROM dm_members WHERE channel_id IN (SELECT channel_id FROM dm_members WHERE user_id = ?) AND user_id = ? LIMIT 1",
                vec![Val::from(user_a), Val::from(user_b)],
            )?;
            let Some(row) = rows.first() else {
                return Ok(None);
            };
            let channel_id = s_of(&row[0]);
            self.channel_by_id(&channel_id)
        }
    }

    pub fn is_dm_member(&self, channel_id: &str, user_id: &str) -> DbResult<bool> {
        Ok(self
            .row(
                "SELECT 1 FROM dm_members WHERE channel_id = ? AND user_id = ?",
                vec![Val::from(channel_id), Val::from(user_id)],
            )?
            .is_some())
    }

    pub fn dm_member_ids(&self, channel_id: &str) -> DbResult<Vec<String>> {
        let rows = self.rows(
            "SELECT user_id FROM dm_members WHERE channel_id = ? ORDER BY user_id ASC",
            vec![Val::from(channel_id)],
        )?;
        Ok(rows.iter().map(|r| s_of(&r[0])).collect())
    }

    pub fn insert_dm_member(&self, channel_id: &str, user_id: &str) -> DbResult<()> {
        self.execute(
            "INSERT OR IGNORE INTO dm_members(channel_id, user_id) VALUES (?, ?)",
            vec![Val::from(channel_id), Val::from(user_id)],
        )?;
        Ok(())
    }

    pub fn shared_dm_channel(&self, user_a: &str, user_b: &str) -> DbResult<bool> {
        Ok(self
            .row(
                "SELECT 1 FROM dm_members a JOIN dm_members b ON a.channel_id = b.channel_id WHERE a.user_id = ? AND b.user_id = ? LIMIT 1",
                vec![Val::from(user_a), Val::from(user_b)],
            )?
            .is_some())
    }

    // ---- invites & bans ---------------------------------------------------

    fn invite_from_row(row: &Row) -> Invite {
        Invite {
            code: s_of(&row[0]),
            space_id: s_of(&row[1]).into(),
            created_by: s_of(&row[2]).into(),
            created_at: i_of(&row[3]),
            expires_at: opt_i_of(&row[4]),
        }
    }

    pub fn invite_by_code(&self, code: &str) -> DbResult<Option<Invite>> {
        Ok(self
            .row(
                "SELECT code, space_id, created_by, created_at, expires_at FROM invites WHERE code = ?",
                vec![Val::from(code)],
            )?
            .map(|r| Self::invite_from_row(&r)))
    }

    pub fn insert_invite(&self, invite: &Invite) -> DbResult<()> {
        self.execute(
            "INSERT INTO invites(code, space_id, created_by, created_at, expires_at) VALUES (?, ?, ?, ?, ?)",
            vec![
                Val::from(invite.code.as_str()),
                Val::from(invite.space_id.as_str()),
                Val::from(invite.created_by.as_str()),
                Val::Integer(invite.created_at),
                opt_i(invite.expires_at),
            ],
        )?;
        Ok(())
    }

    pub fn ban_entry(&self, space_id: &str, user_id: &str) -> DbResult<Option<BanEntry>> {
        Ok(self
            .row(
                "SELECT space_id, user_id, created_by, created_at, reason FROM bans WHERE space_id = ? AND user_id = ?",
                vec![Val::from(space_id), Val::from(user_id)],
            )?
            .map(|r| BanEntry {
                space_id: s_of(&r[0]).into(),
                user_id: s_of(&r[1]).into(),
                created_by: s_of(&r[2]).into(),
                created_at: i_of(&r[3]),
                reason: opt_s_of(&r[4]),
            }))
    }

    pub fn is_banned(&self, space_id: &str, user_id: &str) -> DbResult<bool> {
        Ok(self.ban_entry(space_id, user_id)?.is_some())
    }

    pub fn bans_for_space(&self, space_id: &str) -> DbResult<Vec<BanEntry>> {
        let rows = self.rows(
            "SELECT space_id, user_id, created_by, created_at, reason FROM bans WHERE space_id = ? ORDER BY created_at ASC, user_id ASC",
            vec![Val::from(space_id)],
        )?;
        Ok(rows
            .iter()
            .map(|r| BanEntry {
                space_id: s_of(&r[0]).into(),
                user_id: s_of(&r[1]).into(),
                created_by: s_of(&r[2]).into(),
                created_at: i_of(&r[3]),
                reason: opt_s_of(&r[4]),
            })
            .collect())
    }

    pub fn upsert_ban(&self, ban: &BanEntry) -> DbResult<()> {
        self.execute(
            "INSERT INTO bans(space_id, user_id, created_by, created_at, reason) VALUES (?, ?, ?, ?, ?) ON CONFLICT(space_id, user_id) DO UPDATE SET created_by = excluded.created_by, created_at = excluded.created_at, reason = excluded.reason",
            vec![
                Val::from(ban.space_id.as_str()),
                Val::from(ban.user_id.as_str()),
                Val::from(ban.created_by.as_str()),
                Val::Integer(ban.created_at),
                opt_s(ban.reason.as_deref()),
            ],
        )?;
        Ok(())
    }

    pub fn delete_ban(&self, space_id: &str, user_id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM bans WHERE space_id = ? AND user_id = ?",
            vec![Val::from(space_id), Val::from(user_id)],
        )
    }

    // ---- friends & blocks -------------------------------------------------

    pub fn friend_ids_for_user(&self, user_id: &str) -> DbResult<Vec<String>> {
        let rows = self.rows(
            "SELECT friend_id FROM friends WHERE user_id = ? ORDER BY created_at ASC, friend_id ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows.iter().map(|r| s_of(&r[0])).collect())
    }

    pub fn friends_for_user(&self, user_id: &str) -> DbResult<Vec<FriendEntry>> {
        let rows = self.rows(
            "SELECT u.id, u.username, u.display_name, u.email, u.created_at, f.created_at FROM friends f JOIN users u ON u.id = f.friend_id WHERE f.user_id = ? ORDER BY u.username COLLATE NOCASE ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows
            .iter()
            .map(|r| FriendEntry {
                user: Self::user_from_row(r).to_model(),
                created_at: i_of(&r[5]),
            })
            .collect())
    }

    pub fn add_friendship(&self, user_a: &str, user_b: &str, now: i64) -> DbResult<()> {
        self.execute(
            "INSERT OR IGNORE INTO friends(user_id, friend_id, created_at) VALUES (?, ?, ?)",
            vec![Val::from(user_a), Val::from(user_b), Val::Integer(now)],
        )?;
        self.execute(
            "INSERT OR IGNORE INTO friends(user_id, friend_id, created_at) VALUES (?, ?, ?)",
            vec![Val::from(user_b), Val::from(user_a), Val::Integer(now)],
        )?;
        Ok(())
    }

    pub fn remove_friendship(&self, user_a: &str, user_b: &str) -> DbResult<usize> {
        let mut removed = self.execute_changed(
            "DELETE FROM friends WHERE user_id = ? AND friend_id = ?",
            vec![Val::from(user_a), Val::from(user_b)],
        )?;
        removed += self.execute_changed(
            "DELETE FROM friends WHERE user_id = ? AND friend_id = ?",
            vec![Val::from(user_b), Val::from(user_a)],
        )?;
        Ok(removed)
    }

    pub fn blocks_for_user(&self, user_id: &str) -> DbResult<Vec<BlockEntry>> {
        let rows = self.rows(
            "SELECT u.id, u.username, u.display_name, u.email, u.created_at, b.created_at FROM blocks b JOIN users u ON u.id = b.blocked_id WHERE b.user_id = ? ORDER BY b.created_at DESC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows
            .iter()
            .map(|r| BlockEntry {
                user: Self::user_from_row(r).to_model(),
                created_at: i_of(&r[5]),
            })
            .collect())
    }

    pub fn is_blocked_either_way(&self, user_a: &str, user_b: &str) -> DbResult<bool> {
        Ok(self
            .row(
                "SELECT 1 FROM blocks WHERE (user_id = ? AND blocked_id = ?) OR (user_id = ? AND blocked_id = ?) LIMIT 1",
                vec![
                    Val::from(user_a),
                    Val::from(user_b),
                    Val::from(user_b),
                    Val::from(user_a),
                ],
            )?
            .is_some())
    }

    pub fn add_block(&self, user_id: &str, blocked_id: &str, now: i64) -> DbResult<()> {
        self.execute(
            "INSERT OR IGNORE INTO blocks(user_id, blocked_id, created_at) VALUES (?, ?, ?)",
            vec![
                Val::from(user_id),
                Val::from(blocked_id),
                Val::Integer(now),
            ],
        )?;
        Ok(())
    }

    pub fn remove_block(&self, user_id: &str, blocked_id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM blocks WHERE user_id = ? AND blocked_id = ?",
            vec![Val::from(user_id), Val::from(blocked_id)],
        )
    }

    // ---- permissions ------------------------------------------------------

    /// Effective permissions for `user_id` in `channel`, or `None` when the user is not a
    /// member of the channel's space (or not a participant in a DM).
    pub fn channel_permissions(
        &self,
        channel: &Channel,
        user_id: &str,
    ) -> DbResult<Option<Permissions>> {
        if channel.kind == ChannelKind::Dm {
            return Ok(if self.is_dm_member(channel.id.as_str(), user_id)? {
                Some(Permissions::ALL)
            } else {
                None
            });
        }
        let Some(space_id) = channel.space_id.as_ref() else {
            return Ok(None);
        };
        let Some(space) = self.space_by_id(space_id.as_str())? else {
            return Ok(None);
        };
        let Some(member) = self.member(space_id.as_str(), user_id)? else {
            return Ok(None);
        };
        let role = self.role_by_id(member.role_id.as_str())?;
        let base = role
            .as_ref()
            .map(|r| r.permissions)
            .unwrap_or(Permissions::NONE);
        let is_owner = space.owner_id.as_str() == user_id;
        let default_role_id = self
            .default_role_for_space(space_id.as_str())?
            .map(|r| r.id.into_inner());
        let all = self.overwrites_for_channel(channel.id.as_str())?;
        let mut ordered: Vec<PermissionOverwrite> = Vec::with_capacity(3);
        // 1. @everyone / default role overwrite.
        if let Some(default_id) = &default_role_id {
            for ow in &all {
                if matches!(&ow.target, OverwriteTarget::Role(id) if id.as_str() == default_id) {
                    ordered.push(ow.clone());
                }
            }
        }
        // 2. The member's own role overwrite (if it is not the default role).
        let member_role_id = member.role_id.as_str();
        if default_role_id.as_deref() != Some(member_role_id) {
            for ow in &all {
                if matches!(&ow.target, OverwriteTarget::Role(id) if id.as_str() == member_role_id)
                {
                    ordered.push(ow.clone());
                }
            }
        }
        // 3. Member-specific overwrite last.
        for ow in &all {
            if matches!(&ow.target, OverwriteTarget::User(id) if id.as_str() == user_id) {
                ordered.push(ow.clone());
            }
        }
        Ok(Some(compute_permissions(base, is_owner, &ordered)))
    }

    /// Member's base permissions in a space (role + owner/admin elevation, no channel overwrites).
    pub fn space_permissions(&self, space: &Space, user_id: &str) -> DbResult<Option<Permissions>> {
        let Some(member) = self.member(space.id.as_str(), user_id)? else {
            return Ok(None);
        };
        let role = self.role_by_id(member.role_id.as_str())?;
        let base = role
            .as_ref()
            .map(|r| r.permissions)
            .unwrap_or(Permissions::NONE);
        Ok(Some(compute_permissions(
            base,
            space.owner_id.as_str() == user_id,
            &[],
        )))
    }

    // ---- events -----------------------------------------------------------

    pub fn current_seq(&self) -> DbResult<u64> {
        Ok(self
            .get_meta("next_seq")?
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0))
    }

    /// Allocate the next monotonic event sequence number and persist it.
    pub fn allocate_seq(&self) -> DbResult<u64> {
        let next = self.current_seq()?.saturating_add(1);
        self.set_meta("next_seq", &next.to_string())?;
        Ok(next)
    }

    pub fn event_log_append(&self, seq: u64, frame: &[u8], created_at: i64) -> DbResult<()> {
        self.internal_write(
            "INSERT OR REPLACE INTO event_log(seq, frame, created_at) VALUES (?, ?, ?)",
            vec![
                Val::Integer(seq as i64),
                Val::Blob(frame.to_vec()),
                Val::Integer(created_at),
            ],
        )?;
        if seq as i64 > blakevoicex_protocol::constants::EVENT_LOG_CAPACITY {
            let cutoff = seq as i64 - blakevoicex_protocol::constants::EVENT_LOG_CAPACITY;
            self.internal_write(
                "DELETE FROM event_log WHERE seq <= ?",
                vec![Val::Integer(cutoff)],
            )?;
        }
        Ok(())
    }

    pub fn event_log_after(&self, since: u64) -> DbResult<Vec<(u64, Vec<u8>)>> {
        let rows = self.rows(
            "SELECT seq, frame FROM event_log WHERE seq > ? ORDER BY seq ASC",
            vec![Val::Integer(since as i64)],
        )?;
        Ok(rows
            .iter()
            .map(|r| (i_of(&r[0]).max(0) as u64, blob_of(&r[1])))
            .collect())
    }

    pub fn event_log_min_seq(&self) -> DbResult<Option<u64>> {
        Ok(self
            .row("SELECT MIN(seq) FROM event_log", Vec::new())?
            .and_then(|r| opt_i_of(&r[0]))
            .map(|v| v.max(0) as u64))
    }

    // ---- messages ---------------------------------------------------------

    pub fn message_row_from_row(row: &Row) -> MessageRow {
        MessageRow {
            id: s_of(&row[0]),
            channel_id: s_of(&row[1]),
            author_id: s_of(&row[2]),
            text: s_of(&row[3]),
            reply_to: opt_s_of(&row[4]),
            created_at: i_of(&row[5]),
            edited_at: opt_i_of(&row[6]),
            signature: opt_s_of(&row[7]),
        }
    }

    pub fn message_row_by_id(&self, id: &str) -> DbResult<Option<MessageRow>> {
        Ok(self
            .row(
                "SELECT id, channel_id, author_id, text, reply_to, created_at, edited_at, signature FROM messages WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::message_row_from_row(&r)))
    }

    pub fn message_by_id(&self, id: &str) -> DbResult<Option<Message>> {
        let Some(row) = self.message_row_by_id(id)? else {
            return Ok(None);
        };
        Ok(Some(self.hydrate_message(&row)?))
    }

    pub fn hydrate_message(&self, row: &MessageRow) -> DbResult<Message> {
        let attachments = self.attachments_for_message(row.id.as_str())?;
        let reactions = self.reactions_for_message(row.id.as_str())?;
        Ok(Message {
            id: row.id.clone().into(),
            channel_id: row.channel_id.clone().into(),
            author_id: row.author_id.clone().into(),
            text: row.text.clone(),
            reply_to: row.reply_to.clone().map(Into::into),
            created_at: row.created_at,
            edited_at: row.edited_at,
            signature: row.signature.clone(),
            attachments,
            reactions,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_message(
        &self,
        id: &str,
        channel_id: &str,
        author_id: &str,
        text: &str,
        reply_to: Option<&str>,
        created_at: i64,
        signature: Option<&str>,
    ) -> DbResult<()> {
        self.execute(
            "INSERT INTO messages(id, channel_id, author_id, text, reply_to, created_at, edited_at, signature) VALUES (?, ?, ?, ?, ?, ?, NULL, ?)",
            vec![
                Val::from(id),
                Val::from(channel_id),
                Val::from(author_id),
                Val::from(text),
                opt_s(reply_to),
                Val::Integer(created_at),
                opt_s(signature),
            ],
        )?;
        Ok(())
    }

    pub fn update_message_text(&self, id: &str, text: &str, edited_at: i64) -> DbResult<usize> {
        self.execute_changed(
            "UPDATE messages SET text = ?, edited_at = ? WHERE id = ?",
            vec![Val::from(text), Val::Integer(edited_at), Val::from(id)],
        )
    }

    pub fn delete_message_row(&self, id: &str) -> DbResult<usize> {
        self.execute_changed("DELETE FROM messages WHERE id = ?", vec![Val::from(id)])
    }

    pub fn delete_reactions_for_message(&self, message_id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM reactions WHERE message_id = ?",
            vec![Val::from(message_id)],
        )
    }

    pub fn delete_attachments_for_message(&self, message_id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM attachments WHERE message_id = ?",
            vec![Val::from(message_id)],
        )
    }

    pub fn delete_orphan_attachments_for_channel_before(
        &self,
        channel_id: &str,
        cutoff: i64,
    ) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM attachments WHERE channel_id = ? AND message_id IS NULL AND created_at <= ?",
            vec![Val::from(channel_id), Val::Integer(cutoff)],
        )
    }

    /// Fetch one page of history in ascending chronological order plus whether an older page
    /// exists. `before` is an exclusive message-id cursor.
    pub fn messages_page(
        &self,
        channel_id: &str,
        before: Option<&str>,
        limit: usize,
    ) -> DbResult<(Vec<Message>, bool)> {
        let fetch = limit.saturating_add(1) as i64;
        let rows = if let Some(before) = before {
            self.rows(
                "SELECT id, channel_id, author_id, text, reply_to, created_at, edited_at, signature FROM messages WHERE channel_id = ? AND id < ? ORDER BY id DESC LIMIT ?",
                vec![Val::from(channel_id), Val::from(before), Val::Integer(fetch)],
            )?
        } else {
            self.rows(
                "SELECT id, channel_id, author_id, text, reply_to, created_at, edited_at, signature FROM messages WHERE channel_id = ? ORDER BY id DESC LIMIT ?",
                vec![Val::from(channel_id), Val::Integer(fetch)],
            )?
        };
        let has_more = rows.len() > limit;
        let mut out = Vec::with_capacity(rows.len().min(limit));
        for row in rows.iter().take(limit) {
            let row = Self::message_row_from_row(row);
            out.push(self.hydrate_message(&row)?);
        }
        out.reverse();
        Ok((out, has_more))
    }

    pub fn all_messages_for_space(&self, space_id: &str) -> DbResult<Vec<Message>> {
        let rows = self.rows(
            "SELECT m.id, m.channel_id, m.author_id, m.text, m.reply_to, m.created_at, m.edited_at, m.signature FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.space_id = ? ORDER BY m.channel_id ASC, m.id ASC",
            vec![Val::from(space_id)],
        )?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            out.push(self.hydrate_message(&Self::message_row_from_row(&row))?);
        }
        Ok(out)
    }

    // ---- attachments ------------------------------------------------------

    pub fn attachment_row_from_row(row: &Row) -> AttachmentRow {
        AttachmentRow {
            id: s_of(&row[0]),
            channel_id: s_of(&row[1]),
            message_id: opt_s_of(&row[2]),
            name: s_of(&row[3]),
            size: i_of(&row[4]),
            content_type: s_of(&row[5]),
            created_at: i_of(&row[6]),
            data: blob_of(&row[7]),
        }
    }

    pub fn insert_attachment(&self, attachment: &Attachment, data: &[u8]) -> DbResult<()> {
        self.execute(
            "INSERT INTO attachments(id, channel_id, message_id, name, size, content_type, created_at, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            vec![
                Val::from(attachment.id.as_str()),
                Val::from(attachment.channel_id.as_str()),
                opt_s(attachment.message_id.as_ref().map(|m| m.as_str())),
                Val::from(attachment.name.as_str()),
                Val::Integer(attachment.size as i64),
                Val::from(attachment.content_type.as_str()),
                Val::Integer(attachment.created_at),
                Val::Blob(data.to_vec()),
            ],
        )?;
        Ok(())
    }

    pub fn attachment_by_id(&self, id: &str) -> DbResult<Option<AttachmentRow>> {
        Ok(self
            .row(
                "SELECT id, channel_id, message_id, name, size, content_type, created_at, data FROM attachments WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::attachment_row_from_row(&r)))
    }

    pub fn attachments_for_message(&self, message_id: &str) -> DbResult<Vec<Attachment>> {
        let rows = self.rows(
            "SELECT id, channel_id, message_id, name, size, content_type, created_at FROM attachments WHERE message_id = ? ORDER BY created_at ASC, id ASC",
            vec![Val::from(message_id)],
        )?;
        Ok(rows
            .iter()
            .map(|r| {
                AttachmentRow {
                    id: s_of(&r[0]),
                    channel_id: s_of(&r[1]),
                    message_id: opt_s_of(&r[2]),
                    name: s_of(&r[3]),
                    size: i_of(&r[4]),
                    content_type: s_of(&r[5]),
                    created_at: i_of(&r[6]),
                    data: Vec::new(),
                }
                .to_model()
            })
            .collect())
    }

    pub fn bind_attachment(
        &self,
        attachment_id: &str,
        channel_id: &str,
        message_id: &str,
    ) -> DbResult<usize> {
        self.execute_changed(
            "UPDATE attachments SET message_id = ? WHERE id = ? AND channel_id = ? AND message_id IS NULL",
            vec![
                Val::from(message_id),
                Val::from(attachment_id),
                Val::from(channel_id),
            ],
        )
    }

    // ---- reactions --------------------------------------------------------

    /// Add a reaction. Returns `true` only when it did not already exist (so retries do not
    /// inflate write counts or emit duplicate gateway events).
    pub fn add_reaction(
        &self,
        message_id: &str,
        user_id: &str,
        emoji: &str,
        now: i64,
    ) -> DbResult<bool> {
        if self
            .row(
                "SELECT 1 FROM reactions WHERE message_id = ? AND user_id = ? AND emoji = ?",
                vec![Val::from(message_id), Val::from(user_id), Val::from(emoji)],
            )?
            .is_some()
        {
            return Ok(false);
        }
        self.execute(
            "INSERT INTO reactions(message_id, user_id, emoji, created_at) VALUES (?, ?, ?, ?)",
            vec![
                Val::from(message_id),
                Val::from(user_id),
                Val::from(emoji),
                Val::Integer(now),
            ],
        )?;
        Ok(true)
    }

    /// Remove a reaction. Returns `true` only when a row was removed.
    pub fn remove_reaction(&self, message_id: &str, user_id: &str, emoji: &str) -> DbResult<bool> {
        if self
            .row(
                "SELECT 1 FROM reactions WHERE message_id = ? AND user_id = ? AND emoji = ?",
                vec![Val::from(message_id), Val::from(user_id), Val::from(emoji)],
            )?
            .is_none()
        {
            return Ok(false);
        }
        self.execute(
            "DELETE FROM reactions WHERE message_id = ? AND user_id = ? AND emoji = ?",
            vec![Val::from(message_id), Val::from(user_id), Val::from(emoji)],
        )?;
        Ok(true)
    }

    pub fn reactions_for_message(&self, message_id: &str) -> DbResult<Vec<ReactionGroup>> {
        let rows = self.rows(
            "SELECT emoji, user_id FROM reactions WHERE message_id = ? ORDER BY emoji ASC, created_at ASC, user_id ASC",
            vec![Val::from(message_id)],
        )?;
        let mut groups: std::collections::BTreeMap<String, Vec<blakevoicex_protocol::ids::UserId>> =
            std::collections::BTreeMap::new();
        for row in rows {
            groups
                .entry(s_of(&row[0]))
                .or_default()
                .push(s_of(&row[1]).into());
        }
        Ok(groups
            .into_iter()
            .map(|(emoji, users)| ReactionGroup { emoji, users })
            .collect())
    }

    // ---- read states ------------------------------------------------------

    pub fn upsert_read_state(&self, state: &ReadState) -> DbResult<()> {
        self.execute(
            "INSERT INTO read_states(user_id, channel_id, last_read_message_id, updated_at) VALUES (?, ?, ?, ?) ON CONFLICT(user_id, channel_id) DO UPDATE SET last_read_message_id = excluded.last_read_message_id, updated_at = excluded.updated_at",
            vec![
                Val::from(state.user_id.as_str()),
                Val::from(state.channel_id.as_str()),
                Val::from(state.last_read_message_id.as_str()),
                Val::Integer(state.updated_at),
            ],
        )?;
        Ok(())
    }

    pub fn read_states_for_user(&self, user_id: &str) -> DbResult<Vec<ReadState>> {
        let rows = self.rows(
            "SELECT user_id, channel_id, last_read_message_id, updated_at FROM read_states WHERE user_id = ? ORDER BY channel_id ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows
            .iter()
            .map(|r| ReadState {
                user_id: s_of(&r[0]).into(),
                channel_id: s_of(&r[1]).into(),
                last_read_message_id: s_of(&r[2]).into(),
                updated_at: i_of(&r[3]),
            })
            .collect())
    }

    pub fn read_states_for_channel(&self, channel_id: &str) -> DbResult<Vec<ReadState>> {
        let rows = self.rows(
            "SELECT user_id, channel_id, last_read_message_id, updated_at FROM read_states WHERE channel_id = ? ORDER BY user_id ASC",
            vec![Val::from(channel_id)],
        )?;
        Ok(rows
            .iter()
            .map(|r| ReadState {
                user_id: s_of(&r[0]).into(),
                channel_id: s_of(&r[1]).into(),
                last_read_message_id: s_of(&r[2]).into(),
                updated_at: i_of(&r[3]),
            })
            .collect())
    }

    // ---- invites / roles cleanup helpers ----------------------------------

    pub fn users_all(&self) -> DbResult<Vec<User>> {
        let rows = self.rows(
            "SELECT id, username, display_name, email, created_at FROM users ORDER BY created_at ASC, id ASC",
            Vec::new(),
        )?;
        Ok(rows
            .iter()
            .map(|r| Self::user_from_row(r).to_model())
            .collect())
    }

    pub fn members_for_role(&self, role_id: &str) -> DbResult<Vec<Member>> {
        let rows = self.rows(
            "SELECT space_id, user_id, role_id, nickname, joined_at FROM members WHERE role_id = ? ORDER BY space_id ASC, user_id ASC",
            vec![Val::from(role_id)],
        )?;
        Ok(rows.iter().map(|r| Self::member_from_row(r)).collect())
    }

    pub fn max_role_position(&self, space_id: &str) -> DbResult<i32> {
        Ok(self
            .row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM roles WHERE space_id = ?",
                vec![Val::from(space_id)],
            )?
            .map(|r| i_of(&r[0]) as i32)
            .unwrap_or(0))
    }

    // ---- voice sessions ---------------------------------------------------

    fn voice_row(row: &Row) -> VoiceSessionRow {
        VoiceSessionRow {
            id: s_of(&row[0]),
            channel_id: s_of(&row[1]),
            user_id: s_of(&row[2]),
            muted: bool_of(&row[3]),
            deafened: bool_of(&row[4]),
            speaking: bool_of(&row[5]),
            screen_sharing: bool_of(&row[6]),
            joined_at: i_of(&row[7]),
            last_seen_at: i_of(&row[8]),
        }
    }

    pub fn voice_session(
        &self,
        channel_id: &str,
        user_id: &str,
    ) -> DbResult<Option<VoiceSessionRow>> {
        Ok(self
            .row(
                "SELECT id, channel_id, user_id, muted, deafened, speaking, screen_sharing, joined_at, last_seen_at FROM voice_sessions WHERE channel_id = ? AND user_id = ?",
                vec![Val::from(channel_id), Val::from(user_id)],
            )?
            .map(|r| Self::voice_row(&r)))
    }

    pub fn voice_session_by_id(&self, id: &str) -> DbResult<Option<VoiceSessionRow>> {
        Ok(self
            .row(
                "SELECT id, channel_id, user_id, muted, deafened, speaking, screen_sharing, joined_at, last_seen_at FROM voice_sessions WHERE id = ?",
                vec![Val::from(id)],
            )?
            .map(|r| Self::voice_row(&r)))
    }

    pub fn upsert_voice_session(&self, row: &VoiceSessionRow) -> DbResult<()> {
        self.execute(
            "INSERT INTO voice_sessions(id, channel_id, user_id, muted, deafened, speaking, screen_sharing, joined_at, last_seen_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(channel_id, user_id) DO UPDATE SET id = excluded.id, muted = excluded.muted, deafened = excluded.deafened, speaking = excluded.speaking, screen_sharing = excluded.screen_sharing, joined_at = excluded.joined_at, last_seen_at = excluded.last_seen_at",
            vec![
                Val::from(row.id.as_str()),
                Val::from(row.channel_id.as_str()),
                Val::from(row.user_id.as_str()),
                Val::Integer(i64::from(row.muted)),
                Val::Integer(i64::from(row.deafened)),
                Val::Integer(i64::from(row.speaking)),
                Val::Integer(i64::from(row.screen_sharing)),
                Val::Integer(row.joined_at),
                Val::Integer(row.last_seen_at),
            ],
        )?;
        Ok(())
    }

    pub fn update_voice_state(
        &self,
        channel_id: &str,
        user_id: &str,
        muted: bool,
        deafened: bool,
        speaking: bool,
        screen_sharing: bool,
        now: i64,
    ) -> DbResult<usize> {
        self.execute_changed(
            "UPDATE voice_sessions SET muted = ?, deafened = ?, speaking = ?, screen_sharing = ?, last_seen_at = ? WHERE channel_id = ? AND user_id = ?",
            vec![
                Val::Integer(i64::from(muted)),
                Val::Integer(i64::from(deafened)),
                Val::Integer(i64::from(speaking)),
                Val::Integer(i64::from(screen_sharing)),
                Val::Integer(now),
                Val::from(channel_id),
                Val::from(user_id),
            ],
        )
    }

    pub fn delete_voice_session(&self, channel_id: &str, user_id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM voice_sessions WHERE channel_id = ? AND user_id = ?",
            vec![Val::from(channel_id), Val::from(user_id)],
        )
    }

    pub fn delete_voice_session_by_id(&self, id: &str) -> DbResult<usize> {
        self.execute_changed(
            "DELETE FROM voice_sessions WHERE id = ?",
            vec![Val::from(id)],
        )
    }

    pub fn voice_sessions_for_user(&self, user_id: &str) -> DbResult<Vec<VoiceSessionRow>> {
        let rows = self.rows(
            "SELECT id, channel_id, user_id, muted, deafened, speaking, screen_sharing, joined_at, last_seen_at FROM voice_sessions WHERE user_id = ? ORDER BY joined_at ASC",
            vec![Val::from(user_id)],
        )?;
        Ok(rows.iter().map(|r| Self::voice_row(r)).collect())
    }

    pub fn voice_sessions_for_channel(&self, channel_id: &str) -> DbResult<Vec<VoiceSessionRow>> {
        let rows = self.rows(
            "SELECT id, channel_id, user_id, muted, deafened, speaking, screen_sharing, joined_at, last_seen_at FROM voice_sessions WHERE channel_id = ? ORDER BY joined_at ASC, id ASC",
            vec![Val::from(channel_id)],
        )?;
        Ok(rows.iter().map(|r| Self::voice_row(r)).collect())
    }

    pub fn voice_state_for_channel(&self, channel_id: &str) -> DbResult<VoiceState> {
        let participants = self
            .voice_sessions_for_channel(channel_id)?
            .iter()
            .map(VoiceSessionRow::to_participant)
            .collect();
        Ok(VoiceState {
            channel_id: channel_id.into(),
            participants,
        })
    }

    pub fn all_voice_sessions(&self) -> DbResult<Vec<VoiceSessionRow>> {
        let rows = self.rows(
            "SELECT id, channel_id, user_id, muted, deafened, speaking, screen_sharing, joined_at, last_seen_at FROM voice_sessions ORDER BY channel_id ASC, joined_at ASC, id ASC",
            Vec::new(),
        )?;
        Ok(rows.iter().map(|r| Self::voice_row(r)).collect())
    }
}

// ---- plain row structs ----------------------------------------------------

#[derive(Clone, Debug)]
pub struct UserRow {
    pub id: String,
    pub username: String,
    pub display_name: Option<String>,
    pub email: Option<String>,
    pub created_at: i64,
}

impl UserRow {
    pub fn to_model(&self) -> User {
        User {
            id: self.id.clone().into(),
            username: self.username.clone(),
            display_name: self.display_name.clone(),
            created_at: self.created_at,
        }
    }
}

#[derive(Clone, Debug)]
pub struct DeviceRow {
    pub id: String,
    pub user_id: String,
    pub public_key: String,
    pub name: String,
    pub created_at: i64,
    pub last_seen_at: Option<i64>,
}

impl DeviceRow {
    pub fn to_model(&self) -> Device {
        Device {
            id: self.id.clone().into(),
            user_id: self.user_id.clone().into(),
            public_key: self.public_key.clone(),
            name: self.name.clone(),
            created_at: self.created_at,
            last_seen_at: self.last_seen_at,
        }
    }
}

#[derive(Clone, Debug)]
pub struct MessageRow {
    pub id: String,
    pub channel_id: String,
    pub author_id: String,
    pub text: String,
    pub reply_to: Option<String>,
    pub created_at: i64,
    pub edited_at: Option<i64>,
    pub signature: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AttachmentRow {
    pub id: String,
    pub channel_id: String,
    pub message_id: Option<String>,
    pub name: String,
    pub size: i64,
    pub content_type: String,
    pub created_at: i64,
    pub data: Vec<u8>,
}

impl AttachmentRow {
    pub fn to_model(&self) -> Attachment {
        Attachment {
            id: self.id.clone().into(),
            channel_id: self.channel_id.clone().into(),
            message_id: self.message_id.clone().map(Into::into),
            name: self.name.clone(),
            size: self.size.max(0) as u64,
            content_type: self.content_type.clone(),
            created_at: self.created_at,
        }
    }
}

#[derive(Clone, Debug)]
pub struct VoiceSessionRow {
    pub id: String,
    pub channel_id: String,
    pub user_id: String,
    pub muted: bool,
    pub deafened: bool,
    pub speaking: bool,
    pub screen_sharing: bool,
    pub joined_at: i64,
    pub last_seen_at: i64,
}

impl VoiceSessionRow {
    pub fn to_participant(&self) -> VoiceParticipant {
        VoiceParticipant {
            user_id: self.user_id.clone().into(),
            muted: self.muted,
            deafened: self.deafened,
            speaking: self.speaking,
            screen_sharing: self.screen_sharing,
            joined_at: self.joined_at,
            session_id: Some(VoiceSessionId::new(self.id.clone())),
        }
    }
}

pub fn transport_modes_from_json(raw: Option<&str>) -> Vec<blakevoicex_protocol::TransportMode> {
    let parsed = raw
        .and_then(|s| serde_json::from_str::<Vec<blakevoicex_protocol::TransportMode>>(s).ok())
        .unwrap_or_default();
    crate::quota::normalize_transport_modes(parsed)
}

pub fn transport_modes_to_json(modes: &[blakevoicex_protocol::TransportMode]) -> String {
    serde_json::to_string(modes).unwrap_or_else(|_| "[]".to_owned())
}

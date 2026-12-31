//! SQLite cache. All database work runs on a dedicated thread that owns the connection.
//!
//! * `Cache::open` and the free functions in this module are synchronous and take a
//!   `&mut rusqlite::Connection` so they can be unit-tested directly.
//! * [`DbHandle`] owns the thread and accepts closures over a bounded Tokio channel.

use crate::error::CoreError;
use crate::state::DeliveryState;
use blakevoicex_protocol::{
    AttachmentId, Channel, ChannelId, ChannelKind, CreateMessageRequest, Device, Member, Message,
    MessageId, ReadState, Role, Snapshot, Space, User, UserId,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use tokio::sync::{mpsc, oneshot};

const DB_CHANNEL_CAPACITY: usize = 256;
const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY,
    username TEXT NOT NULL,
    display_name TEXT,
    created_at INTEGER NOT NULL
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
CREATE TABLE IF NOT EXISTS devices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    public_key TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER
);
CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL,
    author_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    edited_at INTEGER,
    wire_json TEXT NOT NULL,
    delivery TEXT NOT NULL DEFAULT 'sent',
    error TEXT
);
CREATE INDEX IF NOT EXISTS idx_messages_channel ON messages(channel_id, created_at, id);
CREATE TABLE IF NOT EXISTS outbox (
    id TEXT PRIMARY KEY,
    channel_id TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'pending',
    created_at INTEGER NOT NULL,
    last_error TEXT
);
CREATE INDEX IF NOT EXISTS idx_outbox_created ON outbox(created_at, id);
CREATE TABLE IF NOT EXISTS read_states (
    channel_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    last_read_message_id TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dm_partners (
    channel_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS attachments_local (
    attachment_id TEXT PRIMARY KEY,
    local_path TEXT NOT NULL
);
"#;

// ---------------------------------------------------------------------------
// Dedicated database thread
// ---------------------------------------------------------------------------

type DbJob = Box<dyn FnOnce(&mut Connection) + Send + 'static>;

/// Handle to the dedicated database thread.
#[derive(Clone)]
pub struct DbHandle {
    tx: mpsc::Sender<DbJob>,
}

impl std::fmt::Debug for DbHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbHandle").finish_non_exhaustive()
    }
}

impl DbHandle {
    /// Spawn the database thread and open `<path>` (creating parent directories).
    pub fn spawn(path: PathBuf) -> Result<(Self, JoinHandle<()>), CoreError> {
        let (tx, mut rx) = mpsc::channel::<DbJob>(DB_CHANNEL_CAPACITY);
        let (ready_tx, ready_rx) = std_mpsc::channel::<Result<(), CoreError>>();
        let thread = std::thread::Builder::new()
            .name("bvx-db".to_owned())
            .spawn(move || {
                let opened = Cache::open(&path);
                match opened {
                    Ok(mut conn) => {
                        let _ = ready_tx.send(Ok(()));
                        while let Some(job) = rx.blocking_recv() {
                            job(&mut conn);
                        }
                        tracing::debug!("database thread stopped");
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                    }
                }
            })
            .map_err(|e| CoreError::Cache(format!("failed to spawn database thread: {e}")))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok((Self { tx }, thread)),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => Err(CoreError::Cache(
                "database thread exited before opening the cache".to_owned(),
            )),
        }
    }

    /// Run `job` on the database thread and await its result.
    pub async fn execute<F, T>(&self, job: F) -> Result<T, CoreError>
    where
        F: FnOnce(&mut Connection) -> Result<T, CoreError> + Send + 'static,
        T: Send + 'static,
    {
        let (reply_tx, reply_rx) = oneshot::channel::<Result<T, CoreError>>();
        let wrapped: DbJob = Box::new(move |conn| {
            let result = job(conn);
            let _ = reply_tx.send(result);
        });
        self.tx
            .send(wrapped)
            .await
            .map_err(|_| CoreError::Cache("database thread is not running".to_owned()))?;
        reply_rx
            .await
            .map_err(|_| CoreError::Cache("database thread dropped the request".to_owned()))?
    }
}

// ---------------------------------------------------------------------------
// Opening
// ---------------------------------------------------------------------------

/// Synchronous cache helper namespace.
pub struct Cache;

impl Cache {
    /// Open (creating if needed) the SQLite cache at `path` with WAL enabled.
    pub fn open(path: &Path) -> Result<Connection, CoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    CoreError::Cache(format!(
                        "cannot create cache directory {}: {e}",
                        parent.display()
                    ))
                })?;
            }
        }
        let conn = Connection::open(path)
            .map_err(|e| CoreError::Cache(format!("cannot open {}: {e}", path.display())))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = OFF;",
        )
        .map_err(db_err)?;
        conn.execute_batch(SCHEMA).map_err(db_err)?;
        Ok(conn)
    }
}

fn db_err(err: rusqlite::Error) -> CoreError {
    CoreError::Cache(err.to_string())
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String, CoreError> {
    serde_json::to_string(value).map_err(|e| CoreError::Cache(format!("serialize failed: {e}")))
}

fn from_json<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, CoreError> {
    serde_json::from_str(raw).map_err(|e| CoreError::Cache(format!("corrupt cache row: {e}")))
}

// ---------------------------------------------------------------------------
// Meta / key-value
// ---------------------------------------------------------------------------

/// Read a meta value.
pub fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, CoreError> {
    conn.query_row(
        "SELECT value FROM meta WHERE key = ?1",
        params![key],
        |row| row.get::<_, String>(0),
    )
    .optional()
    .map_err(db_err)
}

/// Write a meta value.
pub fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO meta(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Delete a meta value.
pub fn meta_delete(conn: &Connection, key: &str) -> Result<(), CoreError> {
    conn.execute("DELETE FROM meta WHERE key = ?1", params![key])
        .map_err(db_err)?;
    Ok(())
}

/// Key used for `last_seq` per user.
pub fn last_seq_key(user_id: &UserId) -> String {
    format!("last_seq:{}", user_id.as_str())
}

/// Key used for the last opened channel per user.
pub fn last_channel_key(user_id: &UserId) -> String {
    format!("last_channel:{}", user_id.as_str())
}

// ---------------------------------------------------------------------------
// Snapshot and normalized tables
// ---------------------------------------------------------------------------

fn channel_kind_str(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Text => "text",
        ChannelKind::Voice => "voice",
        ChannelKind::Dm => "dm",
    }
}

fn channel_kind_from_str(raw: &str) -> ChannelKind {
    match raw {
        "voice" => ChannelKind::Voice,
        "dm" => ChannelKind::Dm,
        _ => ChannelKind::Text,
    }
}

/// Persist a full snapshot into the normalized tables and the exact JSON copy in `meta`.
pub fn save_snapshot(conn: &mut Connection, snapshot: &Snapshot) -> Result<(), CoreError> {
    let tx = conn.transaction().map_err(db_err)?;
    tx.execute("DELETE FROM users", []).map_err(db_err)?;
    tx.execute("DELETE FROM spaces", []).map_err(db_err)?;
    tx.execute("DELETE FROM channels", []).map_err(db_err)?;
    tx.execute("DELETE FROM members", []).map_err(db_err)?;
    tx.execute("DELETE FROM roles", []).map_err(db_err)?;
    tx.execute("DELETE FROM devices", []).map_err(db_err)?;
    tx.execute("DELETE FROM read_states", []).map_err(db_err)?;
    for user in &snapshot.users {
        tx.execute(
            "INSERT OR REPLACE INTO users(id, username, display_name, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![user.id.as_str(), user.username, user.display_name, user.created_at],
        )
        .map_err(db_err)?;
    }
    for space in &snapshot.spaces {
        tx.execute(
            "INSERT OR REPLACE INTO spaces(id, owner_id, name, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                space.id.as_str(),
                space.owner_id.as_str(),
                space.name,
                space.created_at
            ],
        )
        .map_err(db_err)?;
    }
    for channel in &snapshot.channels {
        tx.execute(
            "INSERT OR REPLACE INTO channels(id, space_id, kind, name, topic, position, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                channel.id.as_str(),
                channel.space_id.as_ref().map(|s| s.as_str()),
                channel_kind_str(channel.kind),
                channel.name,
                channel.topic,
                channel.position,
                channel.created_at
            ],
        )
        .map_err(db_err)?;
    }
    for member in &snapshot.members {
        tx.execute(
            "INSERT OR REPLACE INTO members(space_id, user_id, role_id, nickname, joined_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                member.space_id.as_str(),
                member.user_id.as_str(),
                member.role_id.as_str(),
                member.nickname,
                member.joined_at
            ],
        )
        .map_err(db_err)?;
    }
    for role in &snapshot.roles {
        tx.execute(
            "INSERT OR REPLACE INTO roles(id, space_id, name, permissions, position, is_default) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                role.id.as_str(),
                role.space_id.as_str(),
                role.name,
                role.permissions.bits() as i64,
                role.position,
                if role.is_default { 1 } else { 0 }
            ],
        )
        .map_err(db_err)?;
    }
    for device in &snapshot.devices {
        tx.execute(
            "INSERT OR REPLACE INTO devices(id, user_id, public_key, name, created_at, last_seen_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                device.id.as_str(),
                device.user_id.as_str(),
                device.public_key,
                device.name,
                device.created_at,
                device.last_seen_at
            ],
        )
        .map_err(db_err)?;
    }
    for rs in &snapshot.read_states {
        tx.execute(
            "INSERT OR REPLACE INTO read_states(channel_id, user_id, last_read_message_id, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                rs.channel_id.as_str(),
                rs.user_id.as_str(),
                rs.last_read_message_id.as_str(),
                rs.updated_at
            ],
        )
        .map_err(db_err)?;
    }
    let json = to_json(snapshot)?;
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('snapshot', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![json],
    )
    .map_err(db_err)?;
    tx.commit().map_err(db_err)?;
    Ok(())
}

/// Load the snapshot last saved with [`save_snapshot`].
pub fn load_snapshot(conn: &Connection) -> Result<Option<Snapshot>, CoreError> {
    match meta_get(conn, "snapshot")? {
        Some(raw) => Ok(Some(from_json(&raw)?)),
        None => Ok(None),
    }
}

/// Save a single read state (also updates the normalized table).
pub fn save_read_state(conn: &Connection, read_state: &ReadState) -> Result<(), CoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO read_states(channel_id, user_id, last_read_message_id, updated_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            read_state.channel_id.as_str(),
            read_state.user_id.as_str(),
            read_state.last_read_message_id.as_str(),
            read_state.updated_at
        ],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Save DM partner mappings (channel -> user id).
pub fn save_dm_partner(
    conn: &Connection,
    channel_id: &ChannelId,
    user_id: &UserId,
) -> Result<(), CoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO dm_partners(channel_id, user_id) VALUES (?1, ?2)",
        params![channel_id.as_str(), user_id.as_str()],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Load DM partner mappings.
pub fn load_dm_partners(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    let mut stmt = conn
        .prepare("SELECT channel_id, user_id FROM dm_partners")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut map = HashMap::new();
    for row in rows {
        let (channel, user) = row.map_err(db_err)?;
        map.insert(channel, user);
    }
    Ok(map)
}

/// Persist a local file path for an attachment.
pub fn save_local_attachment(
    conn: &Connection,
    id: &AttachmentId,
    path: &str,
) -> Result<(), CoreError> {
    conn.execute(
        "INSERT OR REPLACE INTO attachments_local(attachment_id, local_path) VALUES (?1, ?2)",
        params![id.as_str(), path],
    )
    .map_err(db_err)?;
    Ok(())
}

/// Load all downloaded attachment paths.
pub fn load_local_attachments(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    let mut stmt = conn
        .prepare("SELECT attachment_id, local_path FROM attachments_local")
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(db_err)?;
    let mut map = HashMap::new();
    for row in rows {
        let (id, path) = row.map_err(db_err)?;
        map.insert(id, path);
    }
    Ok(map)
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// A cached message plus its outbox delivery state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredMessage {
    /// Message wire object.
    pub message: Message,
    /// Delivery state (`Sent` for confirmed messages).
    pub delivery: DeliveryState,
}

fn delivery_to_cols(delivery: &DeliveryState) -> (&'static str, Option<&str>) {
    match delivery {
        DeliveryState::Sent => ("sent", None),
        DeliveryState::Pending => ("pending", None),
        DeliveryState::Failed(err) => ("failed", Some(err.as_str())),
    }
}

fn delivery_from_cols(kind: &str, error: Option<String>) -> DeliveryState {
    match kind {
        "pending" => DeliveryState::Pending,
        "failed" => DeliveryState::Failed(error.unwrap_or_else(|| "Failed to send".to_owned())),
        _ => DeliveryState::Sent,
    }
}

/// Insert or update a message. Returns `true` when the row did not exist before.
pub fn upsert_message(
    conn: &Connection,
    message: &Message,
    delivery: &DeliveryState,
) -> Result<bool, CoreError> {
    let existed: bool = conn
        .query_row(
            "SELECT 1 FROM messages WHERE id = ?1",
            params![message.id.as_str()],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_err)?
        .is_some();
    let json = to_json(message)?;
    let (kind, error) = delivery_to_cols(delivery);
    conn.execute(
        "INSERT INTO messages(id, channel_id, author_id, created_at, edited_at, wire_json, delivery, error)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET
            channel_id = excluded.channel_id,
            author_id = excluded.author_id,
            created_at = excluded.created_at,
            edited_at = excluded.edited_at,
            wire_json = excluded.wire_json,
            delivery = excluded.delivery,
            error = excluded.error",
        params![
            message.id.as_str(),
            message.channel_id.as_str(),
            message.author_id.as_str(),
            message.created_at,
            message.edited_at,
            json,
            kind,
            error
        ],
    )
    .map_err(db_err)?;
    Ok(!existed)
}

/// Update only the delivery state of a cached message.
pub fn set_message_delivery(
    conn: &Connection,
    id: &MessageId,
    delivery: &DeliveryState,
) -> Result<bool, CoreError> {
    let (kind, error) = delivery_to_cols(delivery);
    let changed = conn
        .execute(
            "UPDATE messages SET delivery = ?2, error = ?3 WHERE id = ?1",
            params![id.as_str(), kind, error],
        )
        .map_err(db_err)?;
    Ok(changed > 0)
}

/// Delete a cached message. Returns true if a row was removed.
pub fn delete_message(conn: &Connection, id: &MessageId) -> Result<bool, CoreError> {
    let changed = conn
        .execute("DELETE FROM messages WHERE id = ?1", params![id.as_str()])
        .map_err(db_err)?;
    Ok(changed > 0)
}

fn row_to_stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, Option<String>)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn hydrate(rows: Vec<(String, String, Option<String>)>) -> Result<Vec<StoredMessage>, CoreError> {
    let mut out = Vec::with_capacity(rows.len());
    for (wire, kind, error) in rows {
        let message: Message = from_json(&wire)?;
        out.push(StoredMessage {
            message,
            delivery: delivery_from_cols(&kind, error),
        });
    }
    Ok(out)
}

/// Load the newest `limit` messages of a channel, returned oldest -> newest.
pub fn load_recent_messages(
    conn: &Connection,
    channel_id: &ChannelId,
    limit: usize,
) -> Result<Vec<StoredMessage>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT wire_json, delivery, error FROM messages
             WHERE channel_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![channel_id.as_str(), limit as i64], row_to_stored)
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    let mut hydrated = hydrate(rows)?;
    hydrated.reverse();
    Ok(hydrated)
}

/// Load up to `limit` messages older than `before`, returned oldest -> newest.
pub fn load_messages_before(
    conn: &Connection,
    channel_id: &ChannelId,
    before: &MessageId,
    limit: usize,
) -> Result<Vec<StoredMessage>, CoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT wire_json, delivery, error FROM messages
             WHERE channel_id = ?1
               AND (created_at, rowid) < (
                   SELECT created_at, rowid FROM messages WHERE id = ?2 AND channel_id = ?1
               )
             ORDER BY created_at DESC, rowid DESC LIMIT ?3",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(
            params![channel_id.as_str(), before.as_str(), limit as i64],
            row_to_stored,
        )
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    let mut hydrated = hydrate(rows)?;
    hydrated.reverse();
    Ok(hydrated)
}

/// True when at least one cached message is older than `oldest`.
pub fn has_older_messages(
    conn: &Connection,
    channel_id: &ChannelId,
    oldest: &MessageId,
) -> Result<bool, CoreError> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM messages
             WHERE channel_id = ?1
               AND (created_at, rowid) < (
                   SELECT created_at, rowid FROM messages WHERE id = ?2 AND channel_id = ?1
               )
             LIMIT 1",
            params![channel_id.as_str(), oldest.as_str()],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_err)?;
    Ok(found.is_some())
}

/// Count cached messages in `channel_id` newer than `after` (or all when `None`), excluding
/// messages authored by `exclude_author` and failed local echoes.
pub fn count_unread(
    conn: &Connection,
    channel_id: &ChannelId,
    after: Option<&MessageId>,
    exclude_author: &UserId,
) -> Result<u32, CoreError> {
    let count: i64 = match after {
        Some(after_id) => conn
            .query_row(
                "SELECT COUNT(*) FROM messages
                 WHERE channel_id = ?1
                   AND (created_at, rowid) > (
                       SELECT created_at, rowid FROM messages WHERE id = ?2 AND channel_id = ?1
                   )
                   AND author_id != ?3 AND delivery != 'failed'",
                params![channel_id.as_str(), after_id.as_str(), exclude_author.as_str()],
                |row| row.get(0),
            )
            .map_err(db_err)?,
        None => conn
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE channel_id = ?1 AND author_id != ?2 AND delivery != 'failed'",
                params![channel_id.as_str(), exclude_author.as_str()],
                |row| row.get(0),
            )
            .map_err(db_err)?,
    };
    Ok(count.clamp(0, u32::MAX as i64) as u32)
}

// ---------------------------------------------------------------------------
// Outbox
// ---------------------------------------------------------------------------

/// Outbox row state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutboxState {
    /// Waiting to be sent or retried.
    Pending,
    /// Permanently rejected; kept for RetryMessage / UI inspection.
    Failed,
}

impl OutboxState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Failed => "failed",
        }
    }

    fn from_str(raw: &str) -> Self {
        match raw {
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

/// A persisted outgoing message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutboxRow {
    /// Client-generated ULID (same as the message id).
    pub id: MessageId,
    /// Target channel.
    pub channel_id: ChannelId,
    /// `CreateMessageRequest` payload.
    pub payload: CreateMessageRequest,
    /// Number of failed attempts.
    pub attempts: u32,
    /// Current state.
    pub state: OutboxState,
    /// Creation time (Unix ms).
    pub created_at: i64,
    /// Last error text.
    pub last_error: Option<String>,
}

/// Insert an outbox row. Returns false if a row with this id already exists.
pub fn outbox_insert(conn: &Connection, row: &OutboxRow) -> Result<bool, CoreError> {
    let payload = to_json(&row.payload)?;
    let changed = conn
        .execute(
            "INSERT OR IGNORE INTO outbox(id, channel_id, payload_json, attempts, state, created_at, last_error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                row.id.as_str(),
                row.channel_id.as_str(),
                payload,
                row.attempts,
                row.state.as_str(),
                row.created_at,
                row.last_error
            ],
        )
        .map_err(db_err)?;
    Ok(changed > 0)
}

fn row_to_outbox(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, String, u32, String, i64, Option<String>)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn hydrate_outbox(
    rows: Vec<(String, String, String, u32, String, i64, Option<String>)>,
) -> Result<Vec<OutboxRow>, CoreError> {
    let mut out = Vec::with_capacity(rows.len());
    for (id, channel_id, payload_json, attempts, state, created_at, last_error) in rows {
        let payload: CreateMessageRequest = from_json(&payload_json)?;
        out.push(OutboxRow {
            id: MessageId::new(id),
            channel_id: ChannelId::new(channel_id),
            payload,
            attempts,
            state: OutboxState::from_str(&state),
            created_at,
            last_error,
        });
    }
    Ok(out)
}

const OUTBOX_COLS: &str = "id, channel_id, payload_json, attempts, state, created_at, last_error";

/// Fetch one outbox row.
pub fn outbox_get(conn: &Connection, id: &MessageId) -> Result<Option<OutboxRow>, CoreError> {
    let row = conn
        .query_row(
            &format!("SELECT {OUTBOX_COLS} FROM outbox WHERE id = ?1"),
            params![id.as_str()],
            row_to_outbox,
        )
        .optional()
        .map_err(db_err)?;
    let rows = row.into_iter().collect();
    Ok(hydrate_outbox(rows)?.into_iter().next())
}

/// List pending outbox rows in creation order.
pub fn outbox_list_pending(conn: &Connection) -> Result<Vec<OutboxRow>, CoreError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {OUTBOX_COLS} FROM outbox WHERE state = 'pending' ORDER BY created_at ASC, id ASC"
        ))
        .map_err(db_err)?;
    let rows = stmt
        .query_map([], row_to_outbox)
        .map_err(db_err)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_err)?;
    hydrate_outbox(rows)
}

/// Remove an outbox row. Returns true when a row existed.
pub fn outbox_remove(conn: &Connection, id: &MessageId) -> Result<bool, CoreError> {
    let changed = conn
        .execute("DELETE FROM outbox WHERE id = ?1", params![id.as_str()])
        .map_err(db_err)?;
    Ok(changed > 0)
}

/// Remove all pending/failed rows for a channel (used when a channel is cleared).
pub fn outbox_clear_channel(conn: &Connection, channel_id: &ChannelId) -> Result<usize, CoreError> {
    let changed = conn
        .execute(
            "DELETE FROM outbox WHERE channel_id = ?1",
            params![channel_id.as_str()],
        )
        .map_err(db_err)?;
    Ok(changed)
}

/// Replace the stored payload of an outbox row (used when editing an unsent message).
pub fn outbox_update_payload(
    conn: &Connection,
    id: &MessageId,
    payload: &CreateMessageRequest,
) -> Result<bool, CoreError> {
    let payload = to_json(payload)?;
    let changed = conn
        .execute(
            "UPDATE outbox SET payload_json = ?2 WHERE id = ?1",
            params![id.as_str(), payload],
        )
        .map_err(db_err)?;
    Ok(changed > 0)
}

/// Record a failed attempt. Returns true if the row still exists.
pub fn outbox_mark_attempt(
    conn: &Connection,
    id: &MessageId,
    error: &str,
) -> Result<bool, CoreError> {
    let changed = conn
        .execute(
            "UPDATE outbox SET attempts = attempts + 1, last_error = ?2 WHERE id = ?1",
            params![id.as_str(), error],
        )
        .map_err(db_err)?;
    Ok(changed > 0)
}

/// Mark a row permanently failed. Returns true if the row still exists.
pub fn outbox_mark_failed(
    conn: &Connection,
    id: &MessageId,
    error: &str,
) -> Result<bool, CoreError> {
    let changed = conn
        .execute(
            "UPDATE outbox SET state = 'failed', last_error = ?2 WHERE id = ?1",
            params![id.as_str(), error],
        )
        .map_err(db_err)?;
    Ok(changed > 0)
}

/// Reset a failed row back to pending with zero attempts. Returns true if the row exists.
pub fn outbox_requeue(conn: &Connection, id: &MessageId) -> Result<bool, CoreError> {
    let changed = conn
        .execute(
            "UPDATE outbox SET state = 'pending', attempts = 0, last_error = NULL WHERE id = ?1",
            params![id.as_str()],
        )
        .map_err(db_err)?;
    Ok(changed > 0)
}

// ---------------------------------------------------------------------------
// Misc
// ---------------------------------------------------------------------------

/// Delete every row in every table (used on sign-out so no user data lingers).
pub fn clear_all(conn: &mut Connection) -> Result<(), CoreError> {
    let tx = conn.transaction().map_err(db_err)?;
    for table in [
        "meta",
        "users",
        "spaces",
        "channels",
        "members",
        "roles",
        "devices",
        "messages",
        "outbox",
        "read_states",
        "dm_partners",
        "attachments_local",
    ] {
        tx.execute(&format!("DELETE FROM {table}"), [])
            .map_err(db_err)?;
    }
    tx.commit().map_err(db_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use blakevoicex_protocol::{Message, ReactionGroup, User};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "bvx-core-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn sample_message(channel: &ChannelId, text: &str) -> Message {
        Message {
            id: MessageId::generate(),
            channel_id: channel.clone(),
            author_id: UserId::new("u1"),
            text: text.to_owned(),
            reply_to: None,
            created_at: 1_700_000_000_000,
            edited_at: None,
            signature: None,
            attachments: Vec::new(),
            reactions: vec![ReactionGroup {
                emoji: "👍".to_owned(),
                users: vec![UserId::new("u2")],
            }],
        }
    }

    #[test]
    fn cache_roundtrip_messages_and_outbox_reopen() {
        let dir = temp_dir("roundtrip");
        let db_path = dir.join("cache.sqlite");
        let channel = ChannelId::new("ch1");

        {
            let mut conn = Cache::open(&db_path).expect("open");
            let mode: String = conn
                .query_row("PRAGMA journal_mode", [], |r| r.get(0))
                .expect("journal mode");
            assert_eq!(mode.to_ascii_lowercase(), "wal");

            let first = sample_message(&channel, "first");
            let second = sample_message(&channel, "second");
            assert!(upsert_message(&conn, &first, &DeliveryState::Sent).unwrap());
            assert!(!upsert_message(&conn, &first, &DeliveryState::Sent).unwrap());
            upsert_message(&conn, &second, &DeliveryState::Pending).unwrap();

            let recent = load_recent_messages(&conn, &channel, 10).unwrap();
            assert_eq!(recent.len(), 2);
            assert_eq!(recent[1].message.text, "second");
            assert_eq!(recent[1].delivery, DeliveryState::Pending);
            assert!(has_older_messages(&conn, &channel, &second.id).unwrap());
            assert!(!has_older_messages(&conn, &channel, &first.id).unwrap());

            let older = load_messages_before(&conn, &channel, &second.id, 10).unwrap();
            assert_eq!(older.len(), 1);
            assert_eq!(older[0].message.id, first.id);

            // Count unread excludes own author and failed echoes.
            assert_eq!(
                count_unread(&conn, &channel, None, &UserId::new("u1")).unwrap(),
                0
            );
            assert_eq!(
                count_unread(&conn, &channel, None, &UserId::new("u9")).unwrap(),
                2
            );

            // Outbox row survives reopen.
            let payload = CreateMessageRequest {
                id: second.id.clone(),
                text: "second".to_owned(),
                reply_to: None,
                attachment_ids: vec![],
                signature: None,
            };
            let row = OutboxRow {
                id: second.id.clone(),
                channel_id: channel.clone(),
                payload,
                attempts: 0,
                state: OutboxState::Pending,
                created_at: second.created_at,
                last_error: None,
            };
            assert!(outbox_insert(&conn, &row).unwrap());
            assert!(!outbox_insert(&conn, &row).unwrap());

            let user = User {
                id: UserId::new("u1"),
                username: "mikey".into(),
                display_name: Some("Mikey".into()),
                created_at: 1,
            };
            let snapshot = Snapshot::empty_for(user, vec![]);
            save_snapshot(&mut conn, &snapshot).unwrap();
        }

        // Reopen: everything is still there.
        let conn = Cache::open(&db_path).expect("reopen");
        let pending = outbox_list_pending(&conn).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].payload.text, "second");
        assert!(outbox_mark_attempt(&conn, &pending[0].id, "network").unwrap());
        let row = outbox_get(&conn, &pending[0].id).unwrap().unwrap();
        assert_eq!(row.attempts, 1);
        assert_eq!(row.last_error.as_deref(), Some("network"));

        let snapshot = load_snapshot(&conn).unwrap().unwrap();
        assert_eq!(snapshot.user.username, "mikey");
        let recent = load_recent_messages(&conn, &channel, 10).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[1].message.text, "second");

        assert!(outbox_mark_failed(&conn, &pending[0].id, "rejected").unwrap());
        assert!(outbox_list_pending(&conn).unwrap().is_empty());
        assert!(outbox_requeue(&conn, &pending[0].id).unwrap());
        assert_eq!(outbox_list_pending(&conn).unwrap().len(), 1);
        assert!(outbox_remove(&conn, &pending[0].id).unwrap());
        assert!(outbox_list_pending(&conn).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn db_handle_runs_jobs_on_worker_thread() {
        let dir = temp_dir("handle");
        let db_path = dir.join("nested").join("cache.sqlite");
        let (db, thread) = DbHandle::spawn(db_path).expect("spawn db");
        let value = db
            .execute(|conn| meta_set(conn, "hello", "world").map(|_| meta_get(conn, "hello")))
            .await
            .expect("execute")
            .expect("meta get");
        assert_eq!(value.as_deref(), Some("world"));
        drop(db);
        thread.join().expect("db thread joins");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

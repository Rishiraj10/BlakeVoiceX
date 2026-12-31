//! Protocol constants. Changing any of these requires a protocol review.

/// Wire protocol version implemented by this build.
pub const PROTOCOL_VERSION: u16 = 1;
/// Oldest protocol version the server will still accept.
pub const MIN_SUPPORTED_PROTOCOL_VERSION: u16 = 1;

/// Application-level MessagePack event types (kept here for readable logs).
pub const GATEWAY_HEARTBEAT_INTERVAL_SECS: u64 = 30;
/// The client reconnects after missing this many heartbeat replies.
pub const GATEWAY_MAX_MISSED_HEARTBEATS: u32 = 2;
pub const GATEWAY_MAX_RECONNECT_BACKOFF_SECS: u64 = 30;

/// Soft message/id limits.
pub const MAX_MESSAGE_CHARS: usize = 4_000;
pub const MAX_USERNAME_CHARS: usize = 32;
pub const MIN_USERNAME_CHARS: usize = 3;
pub const MAX_SPACE_NAME_CHARS: usize = 64;
pub const MAX_CHANNEL_NAME_CHARS: usize = 64;
pub const MAX_ROLE_NAME_CHARS: usize = 48;
pub const MAX_EMOJI_CHARS: usize = 32;
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 4;
pub const MAX_FILE_BYTES: u64 = 1024 * 1024;
pub const MAX_FILENAME_CHARS: usize = 120;
pub const MAX_SYNC_BATCH: usize = 200;
pub const MAX_MESSAGES_PER_PAGE: usize = 100;
pub const DEFAULT_MESSAGE_PAGE: usize = 50;
/// Messages kept in memory per open channel by the client.
pub const CLIENT_MEMORY_WINDOW: usize = 200;
/// Decoded image cache budgets from the architecture document.
pub const IMAGE_MEMORY_CACHE_BYTES: u64 = 64 * 1024 * 1024;
pub const IMAGE_DISK_CACHE_BYTES: u64 = 500 * 1024 * 1024;

/// Server event log size used for resume replay. A client further behind is asked to resync.
pub const EVENT_LOG_CAPACITY: i64 = 512;

/// Free-plan allowances used by the quota module (architecture appendix).
pub const FREE_DAILY_REQUESTS: u64 = 100_000;
pub const FREE_DAILY_WRITES: u64 = 100_000;
pub const FREE_MONTHLY_VOICE_MINUTES: u64 = 5_000;
pub const FREE_MONTHLY_DOWNLOAD_BYTES: u64 = 50 * 1024 * 1024 * 1024;
/// Switch to the P2P backup path at 80% so there is a 20% safety margin.
pub const QUOTA_SWITCH_PERCENT: u64 = 80;

/// Upload headers used by `POST /v1/channels/{id}/files`.
pub const FILE_NAME_HEADER: &str = "x-file-name";
/// Content type is sent through the standard `Content-Type` header.
pub const PROTOCOL_VERSION_HEADER: &str = "x-protocol-version";
/// Device id sent with gateway/session requests when a device is already registered.
pub const DEVICE_ID_HEADER: &str = "x-device-id";
/// Header the Worker uses to request owner-only export in some clients (authorization is still
/// checked against the space owner or deployment owner claim).
pub const EXPORT_TOKEN_HEADER: &str = "x-export-token";

/// Maximum number of concurrent hub sockets to fan out per event (matches free plan comfort).
pub const MAX_HUB_CONNECTIONS: usize = 256;

/// LiveKit room prefix.
pub const LIVEKIT_ROOM_PREFIX: &str = "voice-";

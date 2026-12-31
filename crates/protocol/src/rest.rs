//! REST request/response bodies and the endpoint map.
//!
//! Every `/v1/*` route except `/v1/health` requires `Authorization: Bearer <Firebase ID token>`
//! and (for versioned calls) `X-Protocol-Version: 1`. Errors use [`ApiErrorBody`] with an
//! [`ErrorCode`]. Actions use REST; live delivery uses one MessagePack WebSocket per client.
//!
//! # Endpoint map
//!
//! | Method | Path | Body / query | Success |
//! |---|---|---|---|
//! | GET | `/v1/health` | – | `{ "ok": true, "protocol_version": 1 }` |
//! | POST | `/v1/session` | [`SessionRequest`] | [`SessionResponse`] |
//! | POST | `/v1/spaces` | [`CreateSpaceRequest`] | 201 [`CreateSpaceResponse`] |
//! | POST | `/v1/spaces/join` | [`JoinSpaceRequest`] | 200 [`JoinSpaceResponse`] |
//! | POST | `/v1/spaces/{space_id}/channels` | [`CreateChannelRequest`] | 201 [`Channel`] |
//! | POST | `/v1/spaces/{space_id}/invites` | [`CreateInviteRequest`] | 201 [`Invite`] |
//! | PATCH | `/v1/spaces/{space_id}/members/{user_id}` | [`SetMemberRoleRequest`] | 200 [`Member`] |
//! | DELETE | `/v1/spaces/{space_id}/members/{user_id}` | – (kick) | 204 |
//! | POST | `/v1/spaces/{space_id}/bans` | [`BanUserRequest`] | 204 |
//! | DELETE | `/v1/spaces/{space_id}/bans/{user_id}` | – | 204 |
//! | POST | `/v1/spaces/{space_id}/roles` | [`CreateRoleRequest`] | 201 [`Role`] |
//! | PATCH | `/v1/roles/{role_id}` | [`UpdateRoleRequest`] | 200 [`Role`] |
//! | DELETE | `/v1/roles/{role_id}` | – | 204 |
//! | PUT | `/v1/channels/{channel_id}/overwrites` | [`SetOverwriteRequest`] | 204 |
//! | DELETE | `/v1/channels/{channel_id}/overwrites/{kind}/{target_id}` | `kind` = `role`/`user` | 204 |
//! | POST | `/v1/dms` | [`CreateDmRequest`] | 200 [`Channel`] |
//! | GET | `/v1/friends` | – | 200 [`FriendsResponse`] |
//! | POST | `/v1/friends` | [`AddFriendRequest`] | 201 [`FriendsResponse`] |
//! | DELETE | `/v1/friends/{user_id}` | – | 204 |
//! | POST | `/v1/blocks` | [`BlockUserRequest`] | 204 |
//! | DELETE | `/v1/blocks/{user_id}` | – | 204 |
//! | GET | `/v1/channels/{channel_id}/messages?before=<ulid>&limit=50` | – | 200 [`MessagePage`] |
//! | POST | `/v1/channels/{channel_id}/messages` | [`CreateMessageRequest`] | 201 [`Message`] |
//! | PATCH | `/v1/messages/{message_id}` | [`EditMessageRequest`] | 200 [`Message`] |
//! | DELETE | `/v1/messages/{message_id}` | – | 204 |
//! | POST | `/v1/messages/{message_id}/reactions` | [`ReactionRequest`] | 200 [`Message`] |
//! | DELETE | `/v1/messages/{message_id}/reactions/{emoji}` | percent-encoded emoji | 200 [`Message`] |
//! | PUT | `/v1/channels/{channel_id}/read` | [`MarkReadRequest`] | 200 [`ReadState`] |
//! | POST | `/v1/channels/{channel_id}/typing` | – | 204 |
//! | POST | `/v1/sync` | [`SyncRequest`] | 200 [`SyncResponse`] |
//! | POST | `/v1/channels/{channel_id}/files` | raw bytes, `X-File-Name`, `Content-Type` | 201 [`Attachment`] |
//! | GET | `/v1/attachments/{attachment_id}` | – | 200 bytes (download) |
//! | POST | `/v1/channels/{channel_id}/voice` | empty body | 200 [`VoiceTokenResponse`] |
//! | PATCH | `/v1/channels/{channel_id}/voice` | [`VoiceSelfState`] | 204 |
//! | DELETE | `/v1/channels/{channel_id}/voice` | – | 204 |
//! | POST | `/v1/voice/webhook` | LiveKit webhook (verified by its own signature) | 200 |
//! | POST | `/v1/usage/report` | [`UsageReport`] | 200 [`UsageSummary`] |
//! | GET | `/v1/usage` | – | 200 [`UsageSummary`] |
//! | GET | `/v1/spaces/{space_id}/export` | owner only | 200 [`ExportBundle`] |
//! | GET | `/v1/gateway?since=<seq>` | WebSocket upgrade | 101 MessagePack frames |

use crate::ids::{AttachmentId, MessageId, RoleId, UserId};
use crate::models::{
    BanEntry, BlockEntry, Channel, FriendEntry, Member, Message, Presence, ReadState, Role, Space,
    TransportMode, UsageRecord, User,
};
use crate::permissions::{OverwriteTarget, Permissions};
use serde::{Deserialize, Serialize};

/// Standard error codes returned by the Worker. Transported as snake_case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    ValidationFailed,
    Unauthorized,
    InvalidToken,
    EmailNotVerified,
    Forbidden,
    NotFound,
    Conflict,
    UsernameRequired,
    UsernameTaken,
    AlreadyMember,
    NotMember,
    Banned,
    PayloadTooLarge,
    RateLimited,
    QuotaExceeded,
    ProtocolUnsupported,
    VoiceUnavailable,
    UsernameInvalid,
    Internal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Body of every non-2xx JSON response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiErrorBody {
    pub error: ApiError,
}

impl ApiErrorBody {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            error: ApiError::new(code, message),
        }
    }
}

/// Response of `GET /v1/health`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub protocol_version: u16,
}

// ---------------------------------------------------------------------------
// Session
// ---------------------------------------------------------------------------

/// Public device registration sent with `POST /v1/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceRegistration {
    #[serde(default)]
    pub device_id: Option<crate::ids::DeviceId>,
    /// Base64 Ed25519 public key for P2P message verification.
    pub public_key: String,
    /// Human-friendly device name, e.g. "Mikey's laptop".
    pub name: String,
}

/// Body of `POST /v1/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRequest {
    pub device: DeviceRegistration,
    /// Required only on first sign-in; ignored once the profile exists.
    #[serde(default)]
    pub username: Option<String>,
}

/// Response of `POST /v1/session`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionResponse {
    /// True when this call created the profile.
    pub created: bool,
    pub snapshot: crate::models::Snapshot,
}

// ---------------------------------------------------------------------------
// Spaces, channels, roles
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSpaceRequest {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSpaceResponse {
    pub space: Space,
    #[serde(default)]
    pub channels: Vec<Channel>,
    pub default_role: Role,
    pub member: Member,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateChannelRequest {
    pub name: String,
    pub kind: crate::models::ChannelKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateInviteRequest {
    /// Optional lifetime; `None` uses the server's default of 7 days. Maximum 30 days.
    #[serde(default)]
    pub expires_in_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinSpaceRequest {
    pub code: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinSpaceResponse {
    pub space: Space,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub roles: Vec<Role>,
    #[serde(default)]
    pub users: Vec<User>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetMemberRoleRequest {
    pub role_id: RoleId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanUserRequest {
    pub user_id: UserId,
    #[serde(default)]
    pub reason: Option<String>,
    /// Reserved for optional message cleanup; 0 means keep messages.
    #[serde(default)]
    pub delete_recent_secs: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateRoleRequest {
    pub name: String,
    pub permissions: Permissions,
    #[serde(default)]
    pub position: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRoleRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub permissions: Option<Permissions>,
    #[serde(default)]
    pub position: Option<i32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetOverwriteRequest {
    pub target: OverwriteTarget,
    #[serde(default)]
    pub allow: Permissions,
    #[serde(default)]
    pub deny: Permissions,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateDmRequest {
    pub user_id: UserId,
}

// ---------------------------------------------------------------------------
// Friends and blocks
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddFriendRequest {
    pub username: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockUserRequest {
    pub user_id: UserId,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendsResponse {
    #[serde(default)]
    pub friends: Vec<FriendEntry>,
    #[serde(default)]
    pub blocks: Vec<BlockEntry>,
    #[serde(default)]
    pub presence: Vec<Presence>,
}

// ---------------------------------------------------------------------------
// Messages, reactions, typing, read state
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateMessageRequest {
    /// Client-generated ULID. Retries must reuse it so the server can deduplicate.
    pub id: MessageId,
    pub text: String,
    #[serde(default)]
    pub reply_to: Option<MessageId>,
    #[serde(default)]
    pub attachment_ids: Vec<AttachmentId>,
    /// Optional Ed25519 signature (base64) over [`crate::message_signing_payload`].
    #[serde(default)]
    pub signature: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditMessageRequest {
    pub text: String,
}

/// One page of history, returned in ascending chronological order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePage {
    pub messages: Vec<Message>,
    #[serde(default)]
    pub has_more: bool,
    /// Pass as `before` to fetch the next older page.
    #[serde(default)]
    pub next_before: Option<MessageId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionRequest {
    pub emoji: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkReadRequest {
    pub message_id: MessageId,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_body_serializes_as_nested_object() {
        let body = ApiErrorBody::new(ErrorCode::RateLimited, "slow down");
        let value = serde_json::to_value(&body).unwrap();
        assert_eq!(value["error"]["code"], "rate_limited");
        assert_eq!(value["error"]["message"], "slow down");
    }
}

// ---------------------------------------------------------------------------
// P2P sync
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRequest {
    #[serde(default)]
    pub messages: Vec<Message>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncResponse {
    #[serde(default)]
    pub accepted: Vec<MessageId>,
    #[serde(default)]
    pub rejected: Vec<SyncRejection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncRejection {
    pub id: MessageId,
    pub reason: String,
}

// ---------------------------------------------------------------------------
// Voice
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceTokenResponse {
    pub url: String,
    pub room: String,
    pub token: String,
    pub identity: String,
    pub expires_at: i64,
    pub can_publish: bool,
    pub can_share_screen: bool,
}

/// Sent by the client to update how it appears in the voice channel list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceSelfState {
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub deafened: bool,
    #[serde(default)]
    pub speaking: bool,
    #[serde(default)]
    pub screen_sharing: bool,
}

/// Body the client app sends to report downloaded LiveKit bytes so the quota counter can
/// switch before the plan limit. Voice minutes are estimated from join/leave notices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    #[serde(default)]
    pub download_bytes: u64,
}

// ---------------------------------------------------------------------------
// Usage and export
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaLimits {
    pub daily_requests: u64,
    pub daily_writes: u64,
    pub monthly_voice_minutes: u64,
    pub monthly_download_bytes: u64,
    pub switch_threshold_percent: u64,
}

impl Default for QuotaLimits {
    fn default() -> Self {
        Self {
            daily_requests: crate::constants::FREE_DAILY_REQUESTS,
            daily_writes: crate::constants::FREE_DAILY_WRITES,
            monthly_voice_minutes: crate::constants::FREE_MONTHLY_VOICE_MINUTES,
            monthly_download_bytes: crate::constants::FREE_MONTHLY_DOWNLOAD_BYTES,
            switch_threshold_percent: crate::constants::QUOTA_SWITCH_PERCENT,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSummary {
    /// Recent daily rows, most recent first.
    #[serde(default)]
    pub daily: Vec<UsageRecord>,
    pub limits: QuotaLimits,
    /// Current instructions for text and voice.
    #[serde(default)]
    pub transport_modes: Vec<TransportMode>,
}

/// Owner-only portable export of one space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportBundle {
    pub format_version: u32,
    pub exported_at: i64,
    pub space: Space,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub roles: Vec<Role>,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default)]
    pub users: Vec<User>,
    #[serde(default)]
    pub bans: Vec<BanEntry>,
    #[serde(default)]
    pub read_states: Vec<ReadState>,
}

// Gateway frames live in `events` and are re-exported from the crate root.

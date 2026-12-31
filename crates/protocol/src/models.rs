//! Core domain objects shared by REST, gateway events, and the local cache.

use crate::ids::{
    AttachmentId, ChannelId, DeviceId, MessageId, RoleId, SpaceId, UserId, VoiceSessionId,
};
use crate::permissions::{PermissionOverwrite, Permissions};
use serde::{Deserialize, Serialize};

/// A registered profile. Passwords never live here; Firebase owns credentials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub id: UserId,
    pub username: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub created_at: i64,
}

/// A device public key registered for P2P backup. The private key never leaves the device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: DeviceId,
    pub user_id: UserId,
    /// Base64-encoded Ed25519 public key.
    pub public_key: String,
    pub name: String,
    pub created_at: i64,
    #[serde(default)]
    pub last_seen_at: Option<i64>,
}

/// A community/server. Called a "space" in BlakeVoiceX.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Space {
    pub id: SpaceId,
    pub owner_id: UserId,
    pub name: String,
    pub created_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Text,
    Voice,
    /// Direct message channel. `space_id` is `None` for these.
    Dm,
}

impl ChannelKind {
    pub fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Dm)
    }
    pub fn is_voice(self) -> bool {
        matches!(self, Self::Voice)
    }
}

/// A text channel, voice channel, or direct message channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub id: ChannelId,
    #[serde(default)]
    pub space_id: Option<SpaceId>,
    pub kind: ChannelKind,
    pub name: String,
    #[serde(default)]
    pub topic: Option<String>,
    #[serde(default)]
    pub position: i32,
    pub created_at: i64,
}

/// Membership of a user in a space, with one role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub role_id: RoleId,
    #[serde(default)]
    pub nickname: Option<String>,
    pub joined_at: i64,
}

/// A named permission set inside a space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Role {
    pub id: RoleId,
    pub space_id: SpaceId,
    pub name: String,
    pub permissions: Permissions,
    #[serde(default)]
    pub position: i32,
    #[serde(default)]
    pub is_default: bool,
}

/// Per-channel permission overwrites.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelOverwrite {
    pub channel_id: ChannelId,
    #[serde(flatten)]
    pub overwrite: PermissionOverwrite,
}

/// A message. IDs are client-created ULIDs and are immutable for the lifetime of the message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub channel_id: ChannelId,
    pub author_id: UserId,
    pub text: String,
    #[serde(default)]
    pub reply_to: Option<MessageId>,
    pub created_at: i64,
    #[serde(default)]
    pub edited_at: Option<i64>,
    /// Optional Ed25519 signature (base64) over [`crate::message_signing_payload`].
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub reactions: Vec<ReactionGroup>,
}

impl Message {
    /// Whether this message has been edited.
    pub fn is_edited(&self) -> bool {
        self.edited_at.is_some()
    }
}

/// Reactions grouped by emoji for compact rendering.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionGroup {
    pub emoji: String,
    pub users: Vec<UserId>,
}

impl ReactionGroup {
    pub fn count(&self) -> usize {
        self.users.len()
    }

    pub fn reacted_by(&self, user_id: &UserId) -> bool {
        self.users.iter().any(|u| u == user_id)
    }
}

/// Metadata for a stored file attachment. Bytes are fetched separately.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: AttachmentId,
    pub channel_id: ChannelId,
    #[serde(default)]
    pub message_id: Option<MessageId>,
    pub name: String,
    pub size: u64,
    pub content_type: String,
    pub created_at: i64,
}

/// A space invite code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
    pub space_id: SpaceId,
    pub created_by: UserId,
    pub created_at: i64,
    #[serde(default)]
    pub expires_at: Option<i64>,
}

/// Last-read marker for unread counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadState {
    pub user_id: UserId,
    pub channel_id: ChannelId,
    pub last_read_message_id: MessageId,
    pub updated_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceStatus {
    Online,
    Away,
    DoNotDisturb,
    Offline,
}

/// Presence broadcast.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    pub user_id: UserId,
    pub status: PresenceStatus,
    #[serde(default)]
    pub last_seen_at: Option<i64>,
}

/// One participant in a voice channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceParticipant {
    pub user_id: UserId,
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub deafened: bool,
    #[serde(default)]
    pub speaking: bool,
    #[serde(default)]
    pub screen_sharing: bool,
    pub joined_at: i64,
    #[serde(default)]
    pub session_id: Option<VoiceSessionId>,
}

/// Who is currently connected to a voice channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceState {
    pub channel_id: ChannelId,
    #[serde(default)]
    pub participants: Vec<VoiceParticipant>,
}

/// A daily usage row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// UTC date `YYYY-MM-DD`.
    pub date: String,
    pub requests: u64,
    pub writes: u64,
    /// Participant-seconds used by LiveKit; converted to minutes for quota checks.
    #[serde(default)]
    pub voice_seconds: u64,
    /// Reported LiveKit download bytes; converted to GB-ish quota math.
    #[serde(default)]
    pub download_bytes: u64,
}

/// A banned user entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanEntry {
    pub space_id: SpaceId,
    pub user_id: UserId,
    pub created_by: UserId,
    pub created_at: i64,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A friend entry returned by `/v1/friends`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendEntry {
    pub user: User,
    pub created_at: i64,
}

/// A blocked user entry returned by `/v1/friends`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockEntry {
    pub user: User,
    pub created_at: i64,
}

/// Consistent snapshot sent on sign-in and on every Ready event.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub user: User,
    #[serde(default)]
    pub spaces: Vec<Space>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub members: Vec<Member>,
    #[serde(default)]
    pub roles: Vec<Role>,
    /// Profiles for every user referenced by spaces/members/DMs.
    #[serde(default)]
    pub users: Vec<User>,
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default)]
    pub read_states: Vec<ReadState>,
    #[serde(default)]
    pub presence: Vec<Presence>,
    #[serde(default)]
    pub voice_states: Vec<VoiceState>,
    #[serde(default)]
    pub transport: Vec<TransportMode>,
}

impl Snapshot {
    /// A snapshot for a brand-new profile with no spaces yet.
    pub fn empty_for(user: User, transport: Vec<TransportMode>) -> Self {
        let user_id = user.id.clone();
        let users = vec![user.clone()];
        Self {
            user,
            spaces: Vec::new(),
            channels: Vec::new(),
            members: Vec::new(),
            roles: Vec::new(),
            users,
            devices: Vec::new(),
            read_states: Vec::new(),
            presence: vec![Presence {
                user_id,
                status: PresenceStatus::Online,
                last_seen_at: None,
            }],
            voice_states: Vec::new(),
            transport,
        }
    }

    /// Look up a cached profile.
    pub fn user(&self, id: &UserId) -> Option<&User> {
        self.users.iter().find(|u| &u.id == id)
    }

    /// Look up a channel.
    pub fn channel(&self, id: &ChannelId) -> Option<&Channel> {
        self.channels.iter().find(|c| &c.id == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    Text,
    Voice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportPath {
    Cloud,
    P2p,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchReason {
    /// Usage reached the 80% safety threshold.
    UsageThreshold,
    /// A provider returned a quota error.
    QuotaError,
    /// Three consecutive requests failed.
    RequestFailures,
    /// The provider's limit window reset; upload backups and return.
    LimitReset,
    /// Operator or test manually forced the path.
    Manual,
    /// Service is healthy again.
    Restored,
}

/// The hub's instruction about which path a service should use and until when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransportMode {
    pub service: ServiceKind,
    pub path: TransportPath,
    /// Unix milliseconds when the limit window resets, if known.
    #[serde(default)]
    pub until: Option<i64>,
    pub reason: SwitchReason,
    /// Optional human-readable detail for the status bar.
    #[serde(default)]
    pub detail: Option<String>,
}

impl TransportMode {
    pub fn cloud(service: ServiceKind) -> Self {
        Self {
            service,
            path: TransportPath::Cloud,
            until: None,
            reason: SwitchReason::Restored,
            detail: None,
        }
    }

    pub fn is_backup(&self) -> bool {
        self.path == TransportPath::P2p
    }
}

/// Result of a refresh-like request for a single channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypingNotice {
    pub channel_id: ChannelId,
    pub user_id: UserId,
    /// Unix milliseconds at which the indicator should disappear.
    pub expires_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_lookup_helpers_work() {
        let user = User {
            id: UserId::new("u1"),
            username: "mikey".into(),
            display_name: None,
            created_at: 1,
        };
        let snapshot =
            Snapshot::empty_for(user.clone(), vec![TransportMode::cloud(ServiceKind::Text)]);
        assert_eq!(snapshot.user(&user.id), Some(&user));
        assert_eq!(snapshot.channel(&ChannelId::new("c1")), None);
        assert_eq!(snapshot.presence.len(), 1);
    }

    #[test]
    fn reaction_group_helpers() {
        let group = ReactionGroup {
            emoji: "👍".into(),
            users: vec![UserId::new("u1")],
        };
        assert_eq!(group.count(), 1);
        assert!(group.reacted_by(&UserId::new("u1")));
        assert!(!group.reacted_by(&UserId::new("u2")));
    }
}

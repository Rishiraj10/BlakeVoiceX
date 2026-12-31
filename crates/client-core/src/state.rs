//! UI-facing state types. The UI renders only [`UiState`]; it never touches the network or disk.
//!
//! All types here are plain data (`Clone + Debug + PartialEq + Serialize + Deserialize`) so they
//! can be inspected in tests, logged or bridged through Slint models.

use blakevoicex_protocol::{
    AttachmentId, ChannelId, ChannelKind, MarkdownSpan, MessageId, Permissions, PresenceStatus,
    SpaceId, TransportMode, UserId,
};
use serde::{Deserialize, Serialize};

/// Authentication screen state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthView {
    /// Startup: restoring a stored session (cloud mode only).
    Restoring,
    /// Sign-in / sign-up screen.
    SignedOut {
        /// A sign-in, sign-up or password-reset request is in flight.
        busy: bool,
        /// Last error to show under the form.
        error: Option<String>,
        /// Informational notice (e.g. password reset email sent, session expired).
        notice: Option<String>,
    },
    /// Firebase account exists but no BlakeVoiceX profile yet.
    NeedsUsername {
        /// Email of the account being set up (empty when restored from a token only).
        email: String,
        /// A username submission is in flight.
        busy: bool,
        /// Last error (e.g. username taken).
        error: Option<String>,
    },
    /// Signed in and inside a workspace.
    SignedIn {
        /// Firebase/demo user id.
        user_id: UserId,
        /// Chosen username.
        username: String,
        /// Account email, when known to this session.
        email: Option<String>,
    },
}

impl Default for AuthView {
    fn default() -> Self {
        Self::Restoring
    }
}

impl AuthView {
    /// True when the workspace should be visible.
    pub fn is_signed_in(&self) -> bool {
        matches!(self, Self::SignedIn { .. })
    }
}

/// Coarse transport health for the status bar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ConnectionUiState {
    /// Not signed in / no transport.
    #[default]
    Disconnected,
    /// First connection attempt in progress.
    Connecting,
    /// Cloud is healthy.
    Online,
    /// Connection lost; reconnect attempts are running.
    Reconnecting,
    /// P2P backup path is active (server instructed or local failover).
    Backup,
}

/// Connection status shown in the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionView {
    /// Coarse state.
    pub state: ConnectionUiState,
    /// Human-readable detail (reason for backup, reconnect hint, ...).
    pub detail: Option<String>,
    /// Current per-service transport modes (text + voice).
    pub transport: Vec<TransportMode>,
}

impl Default for ConnectionView {
    fn default() -> Self {
        Self {
            state: ConnectionUiState::Disconnected,
            detail: None,
            transport: Vec::new(),
        }
    }
}

/// A user profile as shown in lists and headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserView {
    /// User id.
    pub id: UserId,
    /// Username (unique, lowercase).
    pub username: String,
    /// Optional display name.
    pub display_name: Option<String>,
    /// Deterministic hex accent color derived from the user id.
    pub color: String,
}

impl UserView {
    /// Display name when set, otherwise the username.
    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.username)
    }
}

/// A space (server/guild) in the left rail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceView {
    /// Space id.
    pub id: SpaceId,
    /// Space name.
    pub name: String,
    /// Unread messages across the space's channels.
    pub unread: u32,
    /// True when this is the active space.
    pub is_active: bool,
}

/// A channel row in the channel list (active space channels and DMs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelView {
    /// Channel id.
    pub id: ChannelId,
    /// Owning space; `None` for direct messages.
    pub space_id: Option<SpaceId>,
    /// Text, voice or DM.
    pub kind: ChannelKind,
    /// Text/voice channel name, or the DM partner's display/username.
    pub name: String,
    /// Unread message count.
    pub unread: u32,
    /// True when this is the open channel.
    pub is_active: bool,
    /// Number of participants currently in a voice channel (includes you).
    pub voice_participant_count: u32,
    /// Optional topic.
    #[serde(default)]
    pub topic: Option<String>,
    /// For DMs: the other user's id when known.
    #[serde(default)]
    pub dm_user_id: Option<UserId>,
    /// For DMs: the other user's presence when known.
    #[serde(default)]
    pub dm_presence: Option<PresenceStatus>,
}

/// How an outgoing message is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryState {
    /// Confirmed by the server (or delivered locally in demo mode).
    Sent,
    /// Optimistically shown and waiting in the outbox.
    Pending,
    /// Permanently rejected; retry with `Command::RetryMessage` or delete it.
    Failed(String),
}

impl Default for DeliveryState {
    fn default() -> Self {
        Self::Sent
    }
}

/// Quoted preview of the message being replied to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplyPreviewView {
    /// Target message id.
    pub id: MessageId,
    /// Author display name, or a fallback when the original is not loaded.
    pub author_name: String,
    /// Short plain-text excerpt.
    pub text: String,
}

/// Grouped reaction on a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionView {
    /// Emoji.
    pub emoji: String,
    /// How many users reacted.
    pub count: u32,
    /// Whether the signed-in user is one of them.
    pub reacted_by_me: bool,
}

/// Attachment metadata for a message or a pending upload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentView {
    /// Attachment id.
    pub id: AttachmentId,
    /// File name.
    pub name: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// Formatted size, e.g. `1.2 MB`.
    pub size_label: String,
    /// MIME type.
    pub content_type: String,
    /// True for images the UI may preview.
    pub is_image: bool,
    /// Local path once uploaded from disk or downloaded into the cache directory.
    pub local_path: Option<String>,
}

/// A message rendered in the chat list (oldest -> newest).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageView {
    /// Client-generated ULID.
    pub id: MessageId,
    /// Channel the message belongs to.
    pub channel_id: ChannelId,
    /// Author user id.
    pub author_id: UserId,
    /// Author display name (display_name or username).
    pub author_name: String,
    /// Author accent color (hex).
    pub author_color: String,
    /// Raw message text.
    pub text: String,
    /// Parsed Markdown spans for safe styling (never HTML).
    pub spans: Vec<MarkdownSpan>,
    /// Creation time, Unix milliseconds.
    pub created_at: i64,
    /// Compact `HH:MM` label (UTC).
    pub time_label: String,
    /// True when the message was edited.
    pub edited: bool,
    /// Outbox delivery state.
    pub delivery: DeliveryState,
    /// True when you are the author.
    pub is_own: bool,
    /// Replied-to message preview.
    pub reply_to: Option<ReplyPreviewView>,
    /// Attachments.
    pub attachments: Vec<AttachmentView>,
    /// Grouped reactions.
    pub reactions: Vec<ReactionView>,
    /// Whether you may edit this message.
    pub can_edit: bool,
    /// Whether you may delete this message.
    pub can_delete: bool,
}

/// A member of the active space (or the DM partner).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberView {
    /// User id.
    pub user_id: UserId,
    /// Username.
    pub username: String,
    /// Optional display name.
    pub display_name: Option<String>,
    /// Accent color.
    pub color: String,
    /// Role name.
    pub role_name: String,
    /// Role id.
    pub role_id: blakevoicex_protocol::RoleId,
    /// Effective space-level permissions for this member's role.
    pub permissions: Permissions,
    /// Presence status.
    pub presence: PresenceStatus,
    /// True when this member owns the space.
    pub is_owner: bool,
    /// True when this member is you.
    pub is_me: bool,
}

impl MemberView {
    /// Display name or username.
    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.username)
    }
}

/// Someone typing in the active channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypingView {
    /// User id.
    pub user_id: UserId,
    /// Display name.
    pub user_name: String,
}

/// One voice participant row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceParticipantView {
    /// User id.
    pub user_id: UserId,
    /// Display name.
    pub name: String,
    /// Accent color.
    pub color: String,
    /// Microphone muted.
    pub muted: bool,
    /// Deafened.
    #[serde(default)]
    pub deafened: bool,
    /// Speaking right now (push-to-talk or remote voice activity).
    pub speaking: bool,
    /// Sharing screen.
    pub screen_sharing: bool,
    /// True for the signed-in user.
    pub is_me: bool,
}

/// Voice bar state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VoiceView {
    /// True while connected to a voice channel.
    pub connected: bool,
    /// Connected voice channel.
    pub channel_id: Option<ChannelId>,
    /// Connected voice channel name.
    pub channel_name: Option<String>,
    /// Microphone muted.
    pub muted: bool,
    /// Deafened.
    pub deafened: bool,
    /// Push-to-talk held.
    pub ptt_active: bool,
    /// Screen sharing active.
    pub screen_sharing: bool,
    /// Participants (you first when connected).
    pub participants: Vec<VoiceParticipantView>,
    /// Honest warning, e.g. media engine not bundled.
    pub warning: Option<String>,
    /// True when this is the in-process demo simulation.
    pub simulated: bool,
}

impl Default for VoiceView {
    fn default() -> Self {
        Self {
            connected: false,
            channel_id: None,
            channel_name: None,
            muted: false,
            deafened: false,
            ptt_active: false,
            screen_sharing: false,
            participants: Vec::new(),
            warning: None,
            simulated: false,
        }
    }
}

/// Toast severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToastLevel {
    /// Neutral information.
    Info,
    /// Completed action.
    Success,
    /// Non-fatal warning.
    Warning,
    /// Failed action.
    Error,
}

/// A transient toast notification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToastView {
    /// Monotonic id; changes whenever a new toast appears.
    pub id: u64,
    /// Severity.
    pub level: ToastLevel,
    /// Text to show.
    pub text: String,
}

/// Invite dialog payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteView {
    /// Invite code to share.
    pub code: String,
    /// Space the code joins.
    pub space_name: String,
    /// Human-readable expiry, when known.
    pub expires_label: Option<String>,
}

/// A friend entry displayed in the Friends workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FriendView {
    /// Friend user id.
    pub user_id: UserId,
    /// Username (lowercase).
    pub username: String,
    /// Optional display name.
    pub display_name: Option<String>,
    /// Deterministic hex accent color derived from the user id.
    pub color: String,
    /// Live presence status.
    pub presence: PresenceStatus,
}

impl FriendView {
    /// Display name when set, otherwise username.
    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.username)
    }
}

/// A blocked user entry displayed in the Friends workspace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockView {
    /// Blocked user id.
    pub user_id: UserId,
    /// Username (lowercase).
    pub username: String,
    /// Optional display name.
    pub display_name: Option<String>,
    /// Deterministic hex accent color derived from the user id.
    pub color: String,
}

impl BlockView {
    /// Display name when set, otherwise username.
    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.username)
    }
}

/// Unread count per space.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpaceUnread {
    /// Space id.
    pub space_id: SpaceId,
    /// Unread messages in the space.
    pub unread: u32,
}

/// The single coalesced state delivered to the UI over a `watch` channel.
///
/// * `channels` holds the active space's text and voice channels (text first, then voice).
/// * `dms` holds direct message channels (outside any space).
/// * `messages` holds the active channel's loaded window, chronological oldest -> newest.
/// * `members` holds the active space's members, or just the DM partner when a DM is open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiState {
    /// Auth screen state.
    pub auth: AuthView,
    /// Connection status bar.
    pub connection: ConnectionView,
    /// Signed-in profile.
    pub me: Option<UserView>,
    /// Spaces you belong to.
    pub spaces: Vec<SpaceView>,
    /// Text/voice channels of the active space.
    pub channels: Vec<ChannelView>,
    /// Direct message channels.
    pub dms: Vec<ChannelView>,
    /// Active space (`None` when a DM is open or no space exists).
    pub active_space: Option<SpaceId>,
    /// Active channel.
    pub active_channel: Option<ChannelId>,
    /// Active channel messages, oldest first.
    pub messages: Vec<MessageView>,
    /// True when older messages can be loaded with `Command::LoadOlder`.
    pub has_more_messages: bool,
    /// Members of the active space / DM partner.
    pub members: Vec<MemberView>,
    /// Friends list (from `/v1/friends`).
    #[serde(default)]
    pub friends: Vec<FriendView>,
    /// Blocked users (from `/v1/friends`).
    #[serde(default)]
    pub blocks: Vec<BlockView>,
    /// Typing indicators for the active channel (auto-expiring).
    pub typing: Vec<TypingView>,
    /// Voice bar.
    pub voice: VoiceView,
    /// Pending attachments for the next message in the active channel.
    pub pending_attachments: Vec<AttachmentView>,
    /// Current toast.
    pub toast: Option<ToastView>,
    /// Current invite dialog payload.
    pub invite: Option<InviteView>,

    // ---- computed extras ----
    /// Your effective permissions in the active channel.
    pub permissions: Permissions,
    /// Name of the active space.
    pub current_space_name: Option<String>,
    /// Name of the active channel (DM partner name for DMs).
    pub active_channel_name: Option<String>,
    /// Kind of the active channel.
    pub active_channel_kind: Option<ChannelKind>,
    /// Total unread messages across spaces and DMs.
    pub unread_total: u32,
    /// Unread totals per space.
    pub unread_by_space: Vec<SpaceUnread>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            auth: AuthView::Restoring,
            connection: ConnectionView::default(),
            me: None,
            spaces: Vec::new(),
            channels: Vec::new(),
            dms: Vec::new(),
            active_space: None,
            active_channel: None,
            messages: Vec::new(),
            has_more_messages: false,
            members: Vec::new(),
            friends: Vec::new(),
            blocks: Vec::new(),
            typing: Vec::new(),
            voice: VoiceView::default(),
            pending_attachments: Vec::new(),
            toast: None,
            invite: None,
            permissions: Permissions::NONE,
            current_space_name: None,
            active_channel_name: None,
            active_channel_kind: None,
            unread_total: 0,
            unread_by_space: Vec::new(),
        }
    }
}

impl UiState {
    /// Convenience: look up a loaded message by id.
    pub fn message(&self, id: &MessageId) -> Option<&MessageView> {
        self.messages.iter().find(|m| &m.id == id)
    }

    /// Convenience: look up a channel row (space channels then DMs) by id.
    pub fn channel(&self, id: &ChannelId) -> Option<&ChannelView> {
        self.channels
            .iter()
            .chain(self.dms.iter())
            .find(|c| &c.id == id)
    }
}

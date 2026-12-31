//! Commands sent from the UI shell into the client core.

use blakevoicex_protocol::{
    AttachmentId, ChannelId, ChannelKind, MessageId, PresenceStatus, SpaceId, UserId,
};
use std::path::PathBuf;

/// All mutations flow UI -> `Command` -> core -> new [`crate::UiState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Sign in with email + password (Firebase in cloud mode, local check in demo mode).
    SignIn {
        /// Account email address.
        email: String,
        /// Account password (never stored by the core).
        password: String,
    },
    /// Sign in with Google via desktop OAuth 2.0 PKCE loopback -> Firebase `signInWithIdp`.
    SignInWithGoogle,
    /// Create a Firebase account (cloud) or go straight to username selection (demo).
    SignUp {
        /// Email address for the new account.
        email: String,
        /// Password for the new account (at least 6 characters).
        password: String,
    },
    /// Finish first-time setup by choosing a username.
    SubmitUsername {
        /// Desired username; normalized and validated before use.
        username: String,
    },
    /// Send a password reset email.
    ResetPassword {
        /// Email address of the account to recover.
        email: String,
    },
    /// Sign out, clearing credentials and in-memory state.
    SignOut,
    /// Dismiss the current toast.
    DismissToast,

    /// Select a space; opens its remembered or first text channel.
    SelectSpace {
        /// Space to activate.
        space_id: SpaceId,
    },
    /// Open a text/voice/DM channel and load its history from cache.
    OpenChannel {
        /// Channel to open.
        channel_id: ChannelId,
    },
    /// Load one older page of the active channel.
    LoadOlder,
    /// Refresh session data and the active channel from the server/cache.
    Refresh,

    /// Send a message in the active channel using pending attachments.
    SendMessage {
        /// Message body; markdown is parsed into spans by the projection.
        text: String,
        /// Optional id of the message being replied to.
        reply_to: Option<MessageId>,
    },
    /// Re-queue a failed message.
    RetryMessage {
        /// Id of the message whose delivery failed.
        message_id: MessageId,
    },
    /// Edit one of your own messages.
    EditMessage {
        /// Id of the message to edit.
        message_id: MessageId,
        /// Replacement text.
        text: String,
    },
    /// Delete a message (your own, or any message with MANAGE_MESSAGES).
    DeleteMessage {
        /// Id of the message to delete.
        message_id: MessageId,
    },
    /// Add or remove your reaction.
    ToggleReaction {
        /// Id of the message to react to.
        message_id: MessageId,
        /// Emoji to add or remove.
        emoji: String,
    },
    /// Tell the server/backend that you are typing (throttled by the core).
    NotifyTyping,
    /// Mark the active channel as read locally and on the server.
    MarkRead,

    /// Validate and upload a file (<= 1 MB) to the active channel's pending attachments.
    UploadAttachment {
        /// Local path of the file to upload.
        path: PathBuf,
    },
    /// Remove a pending attachment before sending.
    RemovePendingAttachment {
        /// Id of the pending attachment to drop.
        attachment_id: AttachmentId,
    },
    /// Download an attachment to the cache directory.
    DownloadAttachment {
        /// Id of the attachment to download.
        attachment_id: AttachmentId,
    },

    /// Create a space (you become its owner).
    CreateSpace {
        /// Display name of the new space.
        name: String,
    },
    /// Create a text or voice channel in the active space.
    CreateChannel {
        /// Channel name (normalized to lowercase kebab-case).
        name: String,
        /// Text or voice channel kind.
        kind: ChannelKind,
    },
    /// Create an invite code for the active space and show it in `state.invite`.
    CreateInvite,
    /// Hide the invite dialog.
    ClearInvite,
    /// Join a space with an invite code.
    JoinSpace {
        /// Invite code (case-insensitive; demo mode accepts `DEMO01`).
        code: String,
    },
    /// Open (or create) a direct message channel with a user.
    CreateDm {
        /// User to open a DM with.
        user_id: UserId,
    },
    /// Kick a member from the active space (requires KICK / owner permission on the Worker).
    KickMember {
        /// User to remove from the active space.
        user_id: UserId,
    },
    /// Add a friend by username.
    AddFriend {
        /// Username to add (leading `@` optional).
        username: String,
    },
    /// Remove a friend by user id.
    RemoveFriend {
        /// User to unfriend.
        user_id: UserId,
    },
    /// Block a user by user id (also removes friendship and prevents DMs).
    BlockUser {
        /// User to block.
        user_id: UserId,
    },
    /// Unblock a previously blocked user.
    UnblockUser {
        /// User to unblock.
        user_id: UserId,
    },
    /// Change your presence status.
    SetPresence {
        /// New presence status.
        status: PresenceStatus,
    },

    /// Join a voice channel.
    JoinVoice {
        /// Voice channel to join.
        channel_id: ChannelId,
    },
    /// Leave the current voice channel.
    LeaveVoice,
    /// Mute or unmute your microphone.
    SetMuted {
        /// True to mute.
        muted: bool,
    },
    /// Deafen or undeafen.
    SetDeafened {
        /// True to deafen.
        deafened: bool,
    },
    /// Push-to-talk key state (true while held).
    SetPushToTalk {
        /// True while the push-to-talk key is held down.
        active: bool,
    },
    /// Start or stop screen sharing.
    SetScreenSharing {
        /// True to start sharing, false to stop.
        active: bool,
    },

    /// Demo only: toggle the in-process P2P backup path to showcase switching.
    DemoSetBackup {
        /// True to simulate the backup path, false to return to cloud/online.
        enabled: bool,
    },
    /// Demo only: trigger an incoming message from a member in the active channel.
    DemoSimulateIncoming,
}

impl Command {
    /// Human-readable command name for diagnostic logs.
    pub fn name(&self) -> &'static str {
        match self {
            Self::SignIn { .. } => "SignIn",
            Self::SignInWithGoogle => "SignInWithGoogle",
            Self::SignUp { .. } => "SignUp",
            Self::SubmitUsername { .. } => "SubmitUsername",
            Self::ResetPassword { .. } => "ResetPassword",
            Self::SignOut => "SignOut",
            Self::DismissToast => "DismissToast",
            Self::SelectSpace { .. } => "SelectSpace",
            Self::OpenChannel { .. } => "OpenChannel",
            Self::LoadOlder => "LoadOlder",
            Self::Refresh => "Refresh",
            Self::SendMessage { .. } => "SendMessage",
            Self::RetryMessage { .. } => "RetryMessage",
            Self::EditMessage { .. } => "EditMessage",
            Self::DeleteMessage { .. } => "DeleteMessage",
            Self::ToggleReaction { .. } => "ToggleReaction",
            Self::NotifyTyping => "NotifyTyping",
            Self::MarkRead => "MarkRead",
            Self::UploadAttachment { .. } => "UploadAttachment",
            Self::RemovePendingAttachment { .. } => "RemovePendingAttachment",
            Self::DownloadAttachment { .. } => "DownloadAttachment",
            Self::CreateSpace { .. } => "CreateSpace",
            Self::CreateChannel { .. } => "CreateChannel",
            Self::CreateInvite => "CreateInvite",
            Self::ClearInvite => "ClearInvite",
            Self::JoinSpace { .. } => "JoinSpace",
            Self::CreateDm { .. } => "CreateDm",
            Self::KickMember { .. } => "KickMember",
            Self::AddFriend { .. } => "AddFriend",
            Self::RemoveFriend { .. } => "RemoveFriend",
            Self::BlockUser { .. } => "BlockUser",
            Self::UnblockUser { .. } => "UnblockUser",
            Self::SetPresence { .. } => "SetPresence",
            Self::JoinVoice { .. } => "JoinVoice",
            Self::LeaveVoice => "LeaveVoice",
            Self::SetMuted { .. } => "SetMuted",
            Self::SetDeafened { .. } => "SetDeafened",
            Self::SetPushToTalk { .. } => "SetPushToTalk",
            Self::SetScreenSharing { .. } => "SetScreenSharing",
            Self::DemoSetBackup { .. } => "DemoSetBackup",
            Self::DemoSimulateIncoming => "DemoSimulateIncoming",
        }
    }
}

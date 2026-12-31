//! Projection from internal state to the UI-facing [`UiState`].
//!
//! Everything the UI renders is derived here from plain in-memory data; no network or disk
//! access happens during projection.

use crate::core::Core;
use crate::state::{
    AttachmentView, BlockView, ChannelView, ConnectionUiState, ConnectionView, DeliveryState,
    FriendView, MemberView, MessageView, ReactionView, ReplyPreviewView, SpaceUnread, SpaceView,
    TypingView, UiState, UserView,
};
use crate::util::{
    color_for, format_size, format_time_label, is_image_type, now_ms, truncate_chars,
};
use blakevoicex_protocol::{
    compute_permissions, parse_markdown, Attachment, AttachmentId, Channel, ChannelId, ChannelKind,
    Member, Message, Permissions, PresenceStatus, Role, RoleId, Snapshot, User, UserId,
};
use std::collections::HashMap;

/// Display name for a user profile (display name if present, else username).
pub(crate) fn user_display(user: &User) -> String {
    user.display_name
        .clone()
        .unwrap_or_else(|| user.username.clone())
}

/// UI view of a user profile.
pub(crate) fn user_view(user: &User) -> UserView {
    UserView {
        id: user.id.clone(),
        username: user.username.clone(),
        display_name: user.display_name.clone(),
        color: color_for(user.id.as_str()),
    }
}

/// Look up a user in a snapshot.
pub(crate) fn find_user<'a>(snapshot: &'a Snapshot, id: &UserId) -> Option<&'a User> {
    snapshot.users.iter().find(|u| &u.id == id)
}

/// Display name for a user id, with a safe fallback.
pub(crate) fn display_name_of(snapshot: &Snapshot, id: &UserId) -> String {
    find_user(snapshot, id)
        .map(user_display)
        .unwrap_or_else(|| "Member".to_owned())
}

/// The role record of `user_id` inside `space_id`, when the member exists.
pub(crate) fn member_role<'a>(
    snapshot: &'a Snapshot,
    space_id: &blakevoicex_protocol::SpaceId,
    user_id: &UserId,
) -> Option<&'a Role> {
    let member = snapshot
        .members
        .iter()
        .find(|m| &m.space_id == space_id && &m.user_id == user_id)?;
    snapshot
        .roles
        .iter()
        .find(|r| r.id == member.role_id && &r.space_id == space_id)
}

/// Effective space-level permissions for any member (no channel overwrites are cached).
pub(crate) fn permissions_for(
    snapshot: &Snapshot,
    space_id: &blakevoicex_protocol::SpaceId,
    user_id: &UserId,
) -> Permissions {
    let Some(space) = snapshot.spaces.iter().find(|s| &s.id == space_id) else {
        return Permissions::NONE;
    };
    let base = member_role(snapshot, space_id, user_id)
        .map(|r| r.permissions)
        .unwrap_or(Permissions::NONE);
    compute_permissions(base, &space.owner_id == user_id, &[])
}

fn presence_of(snapshot: &Snapshot, user_id: &UserId) -> PresenceStatus {
    snapshot
        .presence
        .iter()
        .find(|p| &p.user_id == user_id)
        .map(|p| p.status)
        .unwrap_or(PresenceStatus::Offline)
}

pub(crate) fn attachment_view(
    attachment: &Attachment,
    local_paths: &HashMap<AttachmentId, String>,
) -> AttachmentView {
    let is_image = is_image_type(&attachment.content_type, &attachment.name);
    AttachmentView {
        id: attachment.id.clone(),
        name: attachment.name.clone(),
        size_bytes: attachment.size,
        size_label: format_size(attachment.size),
        content_type: attachment.content_type.clone(),
        is_image,
        local_path: local_paths.get(&attachment.id).cloned(),
    }
}

fn deliveries_match(delivery: &DeliveryState) -> bool {
    matches!(
        delivery,
        DeliveryState::Sent | DeliveryState::Pending | DeliveryState::Failed(_)
    )
}

impl Core {
    /// Coarse connection view derived from backup switch state and gateway phase.
    pub(crate) fn connection_view(&self) -> ConnectionView {
        if !self.state.auth.is_signed_in() || self.state.snapshot.is_none() {
            return ConnectionView::default();
        }
        let backup_active = self.backup.is_backup();
        let state = if backup_active {
            ConnectionUiState::Backup
        } else {
            match self.gateway_phase {
                crate::core::GatewayPhase::Online => ConnectionUiState::Online,
                crate::core::GatewayPhase::Connecting => ConnectionUiState::Connecting,
                crate::core::GatewayPhase::Reconnecting
                | crate::core::GatewayPhase::Disconnected => ConnectionUiState::Reconnecting,
            }
        };
        let detail = if backup_active {
            self.backup.detail().map(str::to_owned)
        } else if state == ConnectionUiState::Online {
            None
        } else {
            self.gateway_detail.clone()
        };
        ConnectionView {
            state,
            detail,
            transport: vec![
                self.backup.to_transport_mode(),
                self.voice_transport.clone(),
            ],
        }
    }

    /// Your effective permissions for the active space, DM, or channel.
    pub(crate) fn my_permissions(&self, snapshot: &Snapshot) -> Permissions {
        if let Some(space_id) = &self.state.active_space {
            return permissions_for(snapshot, space_id, &snapshot.user.id);
        }
        if let Some(channel) = self.active_channel_in(snapshot) {
            if channel.kind == ChannelKind::Dm {
                return Permissions::member_default();
            }
            if let Some(space_id) = &channel.space_id {
                return permissions_for(snapshot, space_id, &snapshot.user.id);
            }
        }
        Permissions::NONE
    }

    fn active_channel_in<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a Channel> {
        let id = self.state.active_channel.as_ref()?;
        snapshot.channels.iter().find(|c| &c.id == id)
    }

    fn channel_view(&self, channel: &Channel, snapshot: &Snapshot) -> ChannelView {
        let partner = if channel.kind == ChannelKind::Dm {
            self.state.dm_partners.get(&channel.id).cloned()
        } else {
            None
        };
        let name = if channel.kind == ChannelKind::Dm {
            partner
                .as_ref()
                .and_then(|id| find_user(snapshot, id))
                .map(user_display)
                .unwrap_or_else(|| channel.name.clone())
        } else {
            channel.name.clone()
        };
        let voice_participant_count = snapshot
            .voice_states
            .iter()
            .find(|v| v.channel_id == channel.id)
            .map(|v| v.participants.len() as u32)
            .unwrap_or(0);
        let dm_presence = partner.as_ref().map(|id| presence_of(snapshot, id));
        ChannelView {
            id: channel.id.clone(),
            space_id: channel.space_id.clone(),
            kind: channel.kind,
            name,
            unread: self.state.unread.get(&channel.id).copied().unwrap_or(0),
            is_active: self.state.active_channel.as_ref() == Some(&channel.id),
            voice_participant_count,
            topic: channel.topic.clone(),
            dm_user_id: partner,
            dm_presence,
        }
    }

    fn member_view(
        &self,
        member: &Member,
        snapshot: &Snapshot,
        space_owner: &UserId,
    ) -> MemberView {
        let user = find_user(snapshot, &member.user_id);
        let role = snapshot
            .roles
            .iter()
            .find(|r| r.id == member.role_id && r.space_id == member.space_id);
        MemberView {
            user_id: member.user_id.clone(),
            username: user
                .map(|u| u.username.clone())
                .unwrap_or_else(|| "unknown".to_owned()),
            display_name: user.and_then(|u| u.display_name.clone()),
            color: color_for(member.user_id.as_str()),
            role_name: role
                .map(|r| r.name.clone())
                .unwrap_or_else(|| "Member".to_owned()),
            role_id: member.role_id.clone(),
            permissions: role.map(|r| r.permissions).unwrap_or(Permissions::NONE),
            presence: presence_of(snapshot, &member.user_id),
            is_owner: &member.user_id == space_owner,
            is_me: member.user_id == snapshot.user.id,
        }
    }

    fn members_for(&self, snapshot: &Snapshot) -> Vec<MemberView> {
        if let Some(space_id) = &self.state.active_space {
            let Some(space) = snapshot.spaces.iter().find(|s| &s.id == space_id) else {
                return Vec::new();
            };
            let mut rows: Vec<MemberView> = snapshot
                .members
                .iter()
                .filter(|m| &m.space_id == space_id)
                .map(|m| self.member_view(m, snapshot, &space.owner_id))
                .collect();
            rows.sort_by(|a, b| {
                b.is_owner
                    .cmp(&a.is_owner)
                    .then_with(|| b.is_me.cmp(&a.is_me))
                    .then_with(|| a.username.cmp(&b.username))
            });
            return rows;
        }
        let Some(channel) = self.active_channel_in(snapshot) else {
            return Vec::new();
        };
        if channel.kind != ChannelKind::Dm {
            return Vec::new();
        }
        let Some(partner_id) = self.state.dm_partners.get(&channel.id) else {
            return Vec::new();
        };
        let user = find_user(snapshot, partner_id);
        vec![MemberView {
            user_id: partner_id.clone(),
            username: user
                .map(|u| u.username.clone())
                .unwrap_or_else(|| "member".to_owned()),
            display_name: user.and_then(|u| u.display_name.clone()),
            color: color_for(partner_id.as_str()),
            role_name: "Direct Message".to_owned(),
            role_id: RoleId::new(String::new()),
            permissions: Permissions::NONE,
            presence: presence_of(snapshot, partner_id),
            is_owner: false,
            is_me: false,
        }]
    }

    fn message_view(
        &self,
        message: &Message,
        delivery: &DeliveryState,
        snapshot: &Snapshot,
        permissions: Permissions,
        local_paths: &HashMap<AttachmentId, String>,
    ) -> MessageView {
        if !deliveries_match(delivery) {
            // Defensive: every delivery state is renderable; keep the original value.
        }
        let is_own = message.author_id == snapshot.user.id;
        let spans = parse_markdown(&message.text);
        let reply_to = message.reply_to.as_ref().map(|reply_id| {
            match self
                .state
                .messages
                .iter()
                .find(|stored| &stored.message.id == reply_id)
            {
                Some(original) => ReplyPreviewView {
                    id: reply_id.clone(),
                    author_name: display_name_of(snapshot, &original.message.author_id),
                    text: truncate_chars(&original.message.text.replace('\n', " "), 90),
                },
                None => ReplyPreviewView {
                    id: reply_id.clone(),
                    author_name: "Unknown".to_owned(),
                    text: "Original message is not loaded".to_owned(),
                },
            }
        });
        let attachments = message
            .attachments
            .iter()
            .map(|a| attachment_view(a, local_paths))
            .collect();
        let reactions = message
            .reactions
            .iter()
            .filter(|group| !group.users.is_empty())
            .map(|group| ReactionView {
                emoji: group.emoji.clone(),
                count: group.users.len() as u32,
                reacted_by_me: group.users.contains(&snapshot.user.id),
            })
            .collect();
        MessageView {
            id: message.id.clone(),
            channel_id: message.channel_id.clone(),
            author_id: message.author_id.clone(),
            author_name: display_name_of(snapshot, &message.author_id),
            author_color: color_for(message.author_id.as_str()),
            text: message.text.clone(),
            spans,
            created_at: message.created_at,
            time_label: format_time_label(message.created_at),
            edited: message.edited_at.is_some(),
            delivery: delivery.clone(),
            is_own,
            reply_to,
            attachments,
            reactions,
            // Failed deliveries must be retried or deleted before they can be edited.
            can_edit: is_own && !matches!(delivery, DeliveryState::Failed(_)),
            can_delete: is_own || permissions.contains(Permissions::MANAGE_MESSAGES),
        }
    }

    /// Build the complete UI snapshot.
    pub(crate) fn project(&self) -> UiState {
        let now = now_ms();
        let mut ui = UiState::default();
        ui.auth = self.state.auth.clone();
        ui.connection = self.connection_view();
        ui.toast = self.state.toast.clone();
        ui.invite = self.state.invite.clone();
        ui.voice = self.voice_view_for_project();
        ui.pending_attachments = self
            .state
            .pending_attachments
            .iter()
            .map(|p| AttachmentView {
                id: p.id.clone(),
                name: p.name.clone(),
                size_bytes: p.size,
                size_label: format_size(p.size),
                content_type: p.content_type.clone(),
                is_image: is_image_type(&p.content_type, &p.name),
                local_path: Some(p.local_path.clone()),
            })
            .collect();
        let Some(snapshot) = &self.state.snapshot else {
            return ui;
        };
        let me = &snapshot.user;
        ui.me = Some(user_view(me));

        // ---- spaces ----
        let space_unread = |space_id: &blakevoicex_protocol::SpaceId| -> u32 {
            snapshot
                .channels
                .iter()
                .filter(|c| c.space_id.as_deref() == Some(space_id.as_str()))
                .map(|c| self.state.unread.get(&c.id).copied().unwrap_or(0))
                .sum()
        };
        for space in &snapshot.spaces {
            let unread = space_unread(&space.id);
            ui.spaces.push(SpaceView {
                id: space.id.clone(),
                name: space.name.clone(),
                unread,
                is_active: self.state.active_space.as_ref() == Some(&space.id),
            });
            ui.unread_by_space.push(SpaceUnread {
                space_id: space.id.clone(),
                unread,
            });
        }
        let dm_unread: u32 = snapshot
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Dm && c.space_id.is_none())
            .map(|c| self.state.unread.get(&c.id).copied().unwrap_or(0))
            .sum();
        ui.unread_total = ui.unread_by_space.iter().map(|s| s.unread).sum::<u32>() + dm_unread;

        // ---- channels of the active space ----
        if let Some(active_space) = &self.state.active_space {
            let mut list: Vec<&Channel> = snapshot
                .channels
                .iter()
                .filter(|c| {
                    c.space_id.as_ref() == Some(active_space)
                        && matches!(c.kind, ChannelKind::Text | ChannelKind::Voice)
                })
                .collect();
            list.sort_by(|a, b| {
                let voice_a = a.kind == ChannelKind::Voice;
                let voice_b = b.kind == ChannelKind::Voice;
                voice_a
                    .cmp(&voice_b)
                    .then_with(|| a.position.cmp(&b.position))
                    .then_with(|| a.name.cmp(&b.name))
            });
            ui.channels = list
                .into_iter()
                .map(|c| self.channel_view(c, snapshot))
                .collect();
        }
        // ---- DMs ----
        let mut dms: Vec<&Channel> = snapshot
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Dm && c.space_id.is_none())
            .collect();
        dms.sort_by(|a, b| a.name.cmp(&b.name));
        ui.dms = dms
            .into_iter()
            .map(|c| self.channel_view(c, snapshot))
            .collect();

        ui.active_space = self.state.active_space.clone();
        ui.active_channel = self.state.active_channel.clone();
        if let Some(space_id) = &self.state.active_space {
            ui.current_space_name = snapshot
                .spaces
                .iter()
                .find(|s| &s.id == space_id)
                .map(|s| s.name.clone());
        }
        if let Some(channel) = self.active_channel_in(snapshot) {
            ui.active_channel_kind = Some(channel.kind);
            ui.active_channel_name = Some(if channel.kind == ChannelKind::Dm {
                self.state
                    .dm_partners
                    .get(&channel.id)
                    .and_then(|id| find_user(snapshot, id))
                    .map(user_display)
                    .unwrap_or_else(|| channel.name.clone())
            } else {
                channel.name.clone()
            });
        }

        // ---- members & permissions ----
        ui.members = self.members_for(snapshot);
        ui.friends = self
            .state
            .friends
            .iter()
            .map(|entry| {
                let status = self
                    .state
                    .friend_presence
                    .get(&entry.user.id)
                    .copied()
                    .unwrap_or_else(|| presence_of(snapshot, &entry.user.id));
                FriendView {
                    user_id: entry.user.id.clone(),
                    username: entry.user.username.clone(),
                    display_name: entry.user.display_name.clone(),
                    color: color_for(entry.user.id.as_str()),
                    presence: status,
                }
            })
            .collect();
        ui.blocks = self
            .state
            .blocks
            .iter()
            .map(|entry| BlockView {
                user_id: entry.user.id.clone(),
                username: entry.user.username.clone(),
                display_name: entry.user.display_name.clone(),
                color: color_for(entry.user.id.as_str()),
            })
            .collect();
        let permissions = self.my_permissions(snapshot);
        ui.permissions = permissions;

        // ---- messages ----
        ui.has_more_messages = self.state.has_more;
        ui.messages = self
            .state
            .messages
            .iter()
            .map(|stored| {
                self.message_view(
                    &stored.message,
                    &stored.delivery,
                    snapshot,
                    permissions,
                    &self.state.local_paths,
                )
            })
            .collect();

        // ---- typing indicators (auto-expiring) ----
        ui.typing = self
            .state
            .typing
            .iter()
            .filter(|t| t.expires_at > now && t.user_id != me.id)
            .map(|t| TypingView {
                user_id: t.user_id.clone(),
                user_name: display_name_of(snapshot, &t.user_id),
            })
            .collect();

        ui
    }

    fn voice_view_for_project(&self) -> crate::state::VoiceView {
        let Some(snapshot) = &self.state.snapshot else {
            return crate::state::VoiceView::default();
        };
        let Some(channel_id) = &self.state.voice.channel_id else {
            return crate::state::VoiceView::default();
        };
        let channel_name = snapshot
            .channels
            .iter()
            .find(|c| &c.id == channel_id)
            .map(|c| c.name.clone());
        let remote: Vec<_> = snapshot
            .voice_states
            .iter()
            .find(|v| &v.channel_id == channel_id)
            .map(|v| v.participants.clone())
            .unwrap_or_default();
        self.state
            .voice
            .build_view(channel_name, &remote, Some(&snapshot.user), &snapshot.users)
    }
}

//! In-process demo flows: spaces, channels, invites, DMs, voice and message persistence.
//!
//! Everything here operates on the seeded snapshot + SQLite cache; nothing touches the network
//! or the [`SecretStore`](crate::SecretStore).

use crate::cache;
use crate::core::Core;
use crate::demo;
use crate::state::DeliveryState;
use crate::util::now_ms;
use blakevoicex_protocol::{
    Channel, ChannelId, ChannelKind, Member, Message, Permissions, Role, RoleId, Space, SpaceId,
    UserId,
};

impl Core {
    // ---- spaces / channels / invites ---------------------------------------

    /// Demo: create a space owned by you with a default `#general` channel.
    pub(crate) async fn demo_create_space(&mut self, name: String) {
        let Some(me) = self.me() else {
            return;
        };
        let now = now_ms();
        let space = Space {
            id: SpaceId::generate(),
            owner_id: me.id.clone(),
            name,
            created_at: now,
        };
        let channel = Channel {
            id: ChannelId::generate(),
            space_id: Some(space.id.clone()),
            kind: ChannelKind::Text,
            name: "general".to_owned(),
            topic: Some("The start of your new space".to_owned()),
            position: 0,
            created_at: now,
        };
        let owner_role = Role {
            id: RoleId::generate(),
            space_id: space.id.clone(),
            name: "Owner".to_owned(),
            permissions: Permissions::all(),
            position: 2,
            is_default: false,
        };
        let member_role = Role {
            id: RoleId::generate(),
            space_id: space.id.clone(),
            name: "Member".to_owned(),
            permissions: Permissions::member_default(),
            position: 1,
            is_default: true,
        };
        let member = Member {
            space_id: space.id.clone(),
            user_id: me.id.clone(),
            role_id: owner_role.id.clone(),
            nickname: None,
            joined_at: now,
        };
        self.integrate_space_created(space, vec![channel], owner_role, member)
            .await;
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            snapshot.roles.push(member_role);
        }
        self.persist_snapshot().await;
        self.publish();
    }

    /// Demo: add a text or voice channel to an existing space.
    pub(crate) async fn demo_create_channel(
        &mut self,
        space_id: SpaceId,
        name: String,
        kind: ChannelKind,
    ) {
        let now = now_ms();
        let Some(snapshot) = self.state.snapshot.as_mut() else {
            return;
        };
        if !snapshot.spaces.iter().any(|s| s.id == space_id) {
            return;
        }
        let position = snapshot
            .channels
            .iter()
            .filter(|c| c.space_id.as_ref() == Some(&space_id))
            .count() as i32;
        let channel = Channel {
            id: ChannelId::generate(),
            space_id: Some(space_id),
            kind,
            name: name.clone(),
            topic: None,
            position,
            created_at: now,
        };
        snapshot.channels.push(channel);
        self.persist_snapshot().await;
        let label = match kind {
            ChannelKind::Voice => format!("Voice channel “{name}” created."),
            _ => format!("Channel #{name} created."),
        };
        self.toast_success(label);
        self.publish();
    }

    /// Demo: deterministic invite code for a space (not redeemable, just shown in the dialog).
    pub(crate) fn demo_invite_code(space_id: &SpaceId) -> String {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in space_id.as_str().as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        format!("BVX{:05X}", hash & 0xF_FFFF)
    }

    /// Demo: build an invite view for the active space.
    pub(crate) fn demo_create_invite(&mut self, space_id: SpaceId) {
        let Some(snapshot) = self.state.snapshot.as_ref() else {
            return;
        };
        let Some(space) = snapshot.spaces.iter().find(|s| s.id == space_id) else {
            return;
        };
        let code = Self::demo_invite_code(&space_id);
        let view = crate::state::InviteView {
            code: code.clone(),
            space_name: space.name.clone(),
            expires_label: Some("Demo invite — share the code with a friend".to_owned()),
        };
        let _ = (demo::DEMO_INVITE_CODE, self.state.invite.replace(view));
        self.toast_info(format!("Invite code {code} for {}.", space.name));
        self.publish();
    }

    /// Demo: redeem `DEMO01` to join Game Night, or report that you are already a member.
    pub(crate) async fn demo_join_space(&mut self, code: String) {
        let Some(me) = self.me() else {
            return;
        };
        let already = self
            .state
            .snapshot
            .as_ref()
            .map(|s| s.spaces.iter().any(|sp| sp.id.as_str() == demo::SPACE_GAME))
            .unwrap_or(false);
        if code == demo::DEMO_INVITE_CODE {
            if already {
                self.toast_info("You're already a member of Game Night.");
                self.publish();
                return;
            }
            let now = now_ms();
            let pack = demo::game_night_pack(&me, now);
            let space_id = pack.space.id.clone();
            let space_name = pack.space.name.clone();
            {
                let Some(snapshot) = self.state.snapshot.as_mut() else {
                    return;
                };
                snapshot.spaces.push(pack.space.clone());
                for channel in &pack.channels {
                    Self::upsert_channel_in(snapshot, channel.clone());
                }
                for member in &pack.members {
                    if !snapshot
                        .members
                        .iter()
                        .any(|m| m.space_id == member.space_id && m.user_id == member.user_id)
                    {
                        snapshot.members.push(member.clone());
                    }
                }
                for role in &pack.roles {
                    if !snapshot.roles.iter().any(|r| r.id == role.id) {
                        snapshot.roles.push(role.clone());
                    }
                }
                for user in &pack.users {
                    Self::upsert_user_in(snapshot, user.clone());
                }
                for voice in &pack.voice_states {
                    if !snapshot
                        .voice_states
                        .iter()
                        .any(|v| v.channel_id == voice.channel_id)
                    {
                        snapshot.voice_states.push(voice.clone());
                    }
                }
            }
            // Cache the seeded #lobby history so opening the channel shows it immediately.
            let messages = pack.messages.clone();
            let _ = self
                .db_exec(move |conn| {
                    for message in &messages {
                        cache::upsert_message(conn, message, &DeliveryState::Sent)?;
                    }
                    Ok(())
                })
                .await;
            self.persist_snapshot().await;
            self.state.invite = None;
            self.state.active_space = Some(space_id.clone());
            let snapshot = self.state.snapshot.clone();
            if let Some(snapshot) = snapshot {
                self.open_first_text_channel(&snapshot, &space_id).await;
            }
            self.toast_success(format!("Joined {space_name}!"));
            self.publish();
            return;
        }
        // Any other valid-looking code: explain if it belongs to a space you're already in.
        let already_name = self
            .state
            .snapshot
            .as_ref()
            .and_then(|s| {
                s.spaces.iter().find(|sp| {
                    Self::demo_invite_code(&sp.id) == code || sp.id.as_str() == demo::SPACE_HQ
                })
            })
            .map(|sp| sp.name.clone());
        match already_name {
            Some(name)
                if Self::demo_invite_code(&SpaceId::new(demo::SPACE_HQ.to_owned())) == code
                    || code == "DEMO00" =>
            {
                self.toast_info(format!("You're already a member of {name}."));
            }
            _ => {
                self.toast_error("That invite code isn't valid in demo mode. Try DEMO01.");
            }
        }
        self.publish();
    }

    /// Demo: open or create a DM channel with another member.
    pub(crate) async fn demo_create_dm(&mut self, user_id: UserId) {
        let now = now_ms();
        let Some(snapshot) = self.state.snapshot.clone() else {
            return;
        };
        let Some(user) = snapshot.users.iter().find(|u| u.id == user_id).cloned() else {
            self.toast_error("That member is not in your workspace yet.");
            self.publish();
            return;
        };
        let channel = Channel {
            id: ChannelId::generate(),
            space_id: None,
            kind: ChannelKind::Dm,
            name: user.username.clone(),
            topic: None,
            position: 0,
            created_at: now,
        };
        self.integrate_dm_channel(channel, user_id).await;
        self.publish();
    }

    // ---- voice ---------------------------------------------------------------

    /// Demo: join a voice channel with simulated participants (flags only, no audio).
    pub(crate) async fn demo_join_voice(&mut self, channel_id: ChannelId) {
        let Some(channel) = self.channel(&channel_id) else {
            return;
        };
        if channel.kind != ChannelKind::Voice {
            self.toast_error("That is not a voice channel.");
            self.publish();
            return;
        }
        self.state.voice.join_simulated(channel_id.clone());
        self.add_self_to_voice(&channel_id);
        if let Err(err) = self.open_channel_local(&channel_id).await {
            tracing::warn!(error = %err, "could not open voice channel view");
        }
        let name = channel.name.clone();
        self.toast_info(format!("Joined {name} (simulated voice)."));
        self.publish();
    }

    // ---- cache helpers ---------------------------------------------------------

    /// Persist a single demo message into the SQLite cache (best effort).
    pub(crate) async fn demo_persist_message(&self, message: &Message, delivery: &DeliveryState) {
        let message = message.clone();
        let delivery = delivery.clone();
        if let Err(err) = self
            .db_exec(move |conn| {
                cache::upsert_message(conn, &message, &delivery)?;
                Ok(())
            })
            .await
        {
            tracing::warn!(error = %err, "could not persist demo message");
        }
    }
}

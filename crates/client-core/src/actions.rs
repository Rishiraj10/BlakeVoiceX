//! Shared command flows for spaces, channels, invites, DMs, voice, presence and the outbox.
//!
//! Demo mode runs these in-process against the seeded cache; cloud mode spawns REST calls and
//! applies the results when the matching [`CoreEvent`] returns.

use crate::cache;
use crate::core::{Core, CoreEvent};
use crate::demo;
use crate::error::CoreError;
use crate::state::InviteView;
use crate::sync::retry_delay;
use crate::util::{format_date_label, now_ms};
use blakevoicex_protocol::{
    normalize_channel_name, normalize_invite_code, normalize_space_name, Channel, ChannelId,
    ChannelKind, CreateChannelRequest, CreateDmRequest, CreateInviteRequest, CreateSpaceRequest,
    Invite, JoinSpaceRequest, Presence, PresenceStatus, Space, SpaceId, User, UserId,
    VoiceParticipant, VoiceSessionId, VoiceState,
};
use std::time::Duration;

/// Which voice flag a command toggled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceFlag {
    /// Microphone mute.
    Muted(bool),
    /// Deafen.
    Deafened(bool),
    /// Push-to-talk held.
    PushToTalk(bool),
    /// Screen share active.
    ScreenSharing(bool),
}

impl Core {
    // ---- outbox -------------------------------------------------------------

    /// Spawn REST sends for pending outbox rows that are due. Returns true if rows remain.
    pub(crate) async fn retry_outbox(&mut self) -> bool {
        if self.is_demo() || !self.state.auth.is_signed_in() {
            return false;
        }
        let rows = match self.db_exec(|conn| cache::outbox_list_pending(conn)).await {
            Ok(rows) => rows,
            Err(err) => {
                tracing::warn!(error = %err, "could not list the outbox");
                return false;
            }
        };
        if rows.is_empty() {
            return false;
        }
        // Server-announced P2P or quota backup: hold outbox messages until cloud mode returns.
        if self.backup.is_backup()
            && self.backup.reason() != Some(blakevoicex_protocol::SwitchReason::RequestFailures)
        {
            return true;
        }
        let now = now_ms();
        for row in &rows {
            if self.inflight.contains(&row.id)
                || self.sync_pending.contains(&row.id)
                || self.backup_engine.queue().contains(&row.id)
            {
                continue;
            }
            if let Some(at) = self.next_send_at.get(&row.id) {
                if *at > now {
                    continue;
                }
            }
            self.cloud_spawn_send(row.channel_id.clone(), row.id.clone(), row.payload.clone());
        }
        true
    }

    /// Schedule the next outbox retry tick unless one is already scheduled.
    pub(crate) fn ensure_outbox_tick(&mut self) {
        if self.outbox_tick_scheduled || self.is_demo() {
            return;
        }
        self.outbox_tick_scheduled = true;
        let generation = self.generation;
        self.spawn_after(Duration::from_millis(700), move || CoreEvent::OutboxTick {
            generation,
        });
    }

    /// Retry everything in the outbox right now (used when cloud transport resumes).
    pub(crate) async fn kick_outbox_now(&mut self) {
        self.next_send_at.clear();
        if self.retry_outbox().await {
            self.ensure_outbox_tick();
        }
    }

    // ---- spaces / channels / invites ---------------------------------------

    pub(crate) async fn cmd_create_space(&mut self, name: String) {
        if self.me().is_none() {
            return;
        }
        let name = match normalize_space_name(&name) {
            Ok(name) => name,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        if self.is_demo() {
            self.demo_create_space(name).await;
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            return;
        };
        cloud.spawn(
            |rest| async move { rest.create_space(&CreateSpaceRequest { name }).await },
            |generation, result| CoreEvent::SpaceCreated { generation, result },
        );
    }

    pub(crate) async fn cmd_create_channel(&mut self, name: String, kind: ChannelKind) {
        if self.me().is_none() {
            return;
        }
        if !matches!(kind, ChannelKind::Text | ChannelKind::Voice) {
            self.toast_error("Choose a text or voice channel.");
            self.publish();
            return;
        }
        let Some(space_id) = self.state.active_space.clone() else {
            self.toast_error("Select a space first.");
            self.publish();
            return;
        };
        let name = match normalize_channel_name(&name) {
            Ok(name) => name,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        if self.is_demo() {
            self.demo_create_channel(space_id, name, kind).await;
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            return;
        };
        cloud.spawn(
            move |rest| async move {
                rest.create_channel(&space_id, &CreateChannelRequest { name, kind })
                    .await
            },
            |generation, result| CoreEvent::ChannelCreated { generation, result },
        );
    }

    pub(crate) async fn cmd_create_invite(&mut self) {
        let Some(space_id) = self.state.active_space.clone() else {
            self.toast_error("Select a space first.");
            self.publish();
            return;
        };
        if self.is_demo() {
            self.demo_create_invite(space_id);
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            return;
        };
        cloud.spawn(
            move |rest| async move {
                rest.create_invite(
                    &space_id,
                    &CreateInviteRequest {
                        expires_in_secs: None,
                    },
                )
                .await
            },
            |generation, result| CoreEvent::InviteCreated { generation, result },
        );
    }

    pub(crate) async fn cmd_join_space(&mut self, code: String) {
        if self.me().is_none() {
            return;
        }
        let code = match normalize_invite_code(&code) {
            Ok(code) => code,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        if self.is_demo() {
            self.demo_join_space(code).await;
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            return;
        };
        cloud.spawn(
            move |rest| async move { rest.join_space(&JoinSpaceRequest { code }).await },
            |generation, result| CoreEvent::SpaceJoined { generation, result },
        );
    }

    /// Show the invite dialog for an invite returned by the server or demo.
    pub(crate) fn show_invite(
        &mut self,
        code: &str,
        space_id: Option<&SpaceId>,
        expires_at: Option<i64>,
    ) {
        let space_name = space_id
            .and_then(|id| {
                self.state
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.spaces.iter().find(|sp| &sp.id == id))
                    .map(|sp| sp.name.clone())
            })
            .or_else(|| self.active_space_name())
            .unwrap_or_else(|| "this space".to_owned());
        let expires_label = expires_at.map(|ts| format!("Expires {}", format_date_label(ts)));
        self.state.invite = Some(InviteView {
            code: code.to_owned(),
            space_name,
            expires_label,
        });
    }

    pub(crate) fn active_space_name(&self) -> Option<String> {
        let space_id = self.state.active_space.as_ref()?;
        self.state
            .snapshot
            .as_ref()?
            .spaces
            .iter()
            .find(|s| &s.id == space_id)
            .map(|s| s.name.clone())
    }

    /// Merge a freshly created space (plus its default channels and roles) into the snapshot.
    pub(crate) async fn integrate_space_created(
        &mut self,
        space: Space,
        channels: Vec<Channel>,
        default_role: blakevoicex_protocol::Role,
        member: blakevoicex_protocol::Member,
    ) {
        let space_id = space.id.clone();
        {
            let Some(snapshot) = self.state.snapshot.as_mut() else {
                return;
            };
            if !snapshot.spaces.iter().any(|s| s.id == space.id) {
                snapshot.spaces.push(space);
            }
            for channel in channels {
                Self::upsert_channel_in(snapshot, channel);
            }
            if !snapshot.roles.iter().any(|r| r.id == default_role.id) {
                snapshot.roles.push(default_role);
            }
            if !snapshot
                .members
                .iter()
                .any(|m| m.space_id == member.space_id && m.user_id == member.user_id)
            {
                snapshot.members.push(member);
            }
        }
        self.persist_snapshot().await;
        // Clear any invite dialog and open the first channel of the new space.
        self.state.invite = None;
        self.state.active_space = Some(space_id.clone());
        let snapshot = self.state.snapshot.clone();
        if let Some(snapshot) = snapshot {
            self.open_first_text_channel(&snapshot, &space_id).await;
        }
        self.toast_success("Space created.");
        self.publish();
    }

    pub(crate) fn upsert_channel_in(
        snapshot: &mut blakevoicex_protocol::Snapshot,
        channel: Channel,
    ) {
        if let Some(existing) = snapshot.channels.iter_mut().find(|c| c.id == channel.id) {
            *existing = channel;
        } else {
            snapshot.channels.push(channel);
        }
    }

    pub(crate) fn upsert_user_in(snapshot: &mut blakevoicex_protocol::Snapshot, user: User) {
        if let Some(existing) = snapshot.users.iter_mut().find(|u| u.id == user.id) {
            *existing = user;
        } else {
            snapshot.users.push(user);
        }
    }

    /// Open the first text channel (by position, then name) of `space_id`, if any.
    pub(crate) async fn open_first_text_channel(
        &mut self,
        snapshot: &blakevoicex_protocol::Snapshot,
        space_id: &SpaceId,
    ) -> Option<ChannelId> {
        let mut channels: Vec<&Channel> = snapshot
            .channels
            .iter()
            .filter(|c| {
                c.space_id.as_ref() == Some(space_id)
                    && matches!(c.kind, ChannelKind::Text | ChannelKind::Voice)
            })
            .collect();
        channels.sort_by(|a, b| {
            let voice_a = a.kind == ChannelKind::Voice;
            let voice_b = b.kind == ChannelKind::Voice;
            voice_a
                .cmp(&voice_b)
                .then_with(|| a.position.cmp(&b.position))
                .then_with(|| a.name.cmp(&b.name))
        });
        let target = channels.first().map(|c| c.id.clone())?;
        if let Err(err) = self.open_channel_local(&target).await {
            tracing::warn!(error = %err, "could not open channel");
        }
        if !self.is_demo() {
            if let Some(channel) = self.channel(&target) {
                if matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
                    self.cloud_fetch_page(target.clone(), None, false);
                }
            }
        }
        Some(target)
    }

    // ---- DMs -----------------------------------------------------------------

    pub(crate) async fn cmd_create_dm(&mut self, user_id: blakevoicex_protocol::UserId) {
        let Some(me) = self.me() else {
            return;
        };
        if user_id == me.id {
            self.toast_error("You can't start a direct message with yourself.");
            self.publish();
            return;
        }
        let Some(snapshot) = self.state.snapshot.clone() else {
            return;
        };
        if !snapshot.users.iter().any(|u| u.id == user_id) {
            self.toast_error("That member is not in your workspace yet.");
            self.publish();
            return;
        }
        if let Some(existing) = snapshot
            .channels
            .iter()
            .find(|c| {
                c.kind == ChannelKind::Dm
                    && self
                        .state
                        .dm_partners
                        .get(&c.id)
                        .map(|p| p == &user_id)
                        .unwrap_or(false)
            })
            .map(|c| c.id.clone())
        {
            if let Err(err) = self.open_channel_local(&existing).await {
                self.toast_error(err.user_message());
                self.publish();
            } else if !self.is_demo() {
                self.cloud_fetch_page(existing.clone(), None, false);
                self.cloud_mark_read_remote(existing);
            }
            return;
        }
        if self.is_demo() {
            self.demo_create_dm(user_id).await;
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            return;
        };
        let partner = user_id.clone();
        cloud.spawn(
            move |rest| async move { rest.create_dm(&CreateDmRequest { user_id }).await },
            move |generation, result| CoreEvent::DmCreated {
                generation,
                user_id: partner,
                result,
            },
        );
    }

    /// Add or update a DM channel in the snapshot and remember its partner.
    pub(crate) async fn integrate_dm_channel(
        &mut self,
        channel: Channel,
        partner: blakevoicex_protocol::UserId,
    ) {
        {
            let Some(snapshot) = self.state.snapshot.as_mut() else {
                return;
            };
            Self::upsert_channel_in(snapshot, channel.clone());
        }
        self.state
            .dm_partners
            .insert(channel.id.clone(), partner.clone());
        let channel_for_db = channel.id.clone();
        let partner_for_db = partner;
        let snapshot = self.state.snapshot.clone();
        let saved = self
            .db_exec(move |conn| {
                cache::save_dm_partner(conn, &channel_for_db, &partner_for_db)?;
                if let Some(snapshot) = &snapshot {
                    cache::save_snapshot(conn, snapshot)?;
                }
                Ok(())
            })
            .await;
        if let Err(err) = saved {
            tracing::warn!(error = %err, "could not persist DM channel");
        }
        if let Err(err) = self.open_channel_local(&channel.id).await {
            self.toast_error(err.user_message());
        } else if !self.is_demo() {
            self.cloud_fetch_page(channel.id.clone(), None, false);
            self.cloud_mark_read_remote(channel.id.clone());
        }
        self.publish();
    }

    // ---- presence ------------------------------------------------------------

    pub(crate) async fn cmd_set_presence(&mut self, status: PresenceStatus) {
        let Some(me_id) = self.me_id() else {
            return;
        };
        let presence = Presence {
            user_id: me_id.clone(),
            status,
            last_seen_at: Some(now_ms()),
        };
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            if let Some(existing) = snapshot
                .presence
                .iter_mut()
                .find(|p| p.user_id == presence.user_id)
            {
                *existing = presence;
            } else {
                snapshot.presence.push(presence);
            }
        }
        // There is no REST endpoint for presence; the change is local until the next session
        // snapshot. Demo mode shows it immediately.
        self.publish();
        self.persist_snapshot().await;
    }

    // ---- voice ---------------------------------------------------------------

    /// Add yourself to the snapshot's voice participants for `channel_id`.
    pub(crate) fn add_self_to_voice(&mut self, channel_id: &ChannelId) {
        let voice = &self.state.voice;
        let Some(snapshot) = self.state.snapshot.as_mut() else {
            return;
        };
        let me = snapshot.user.clone();
        let participant = Self::voice_participant_for(&me, voice);
        let Some(state) = snapshot
            .voice_states
            .iter_mut()
            .find(|v| &v.channel_id == channel_id)
        else {
            snapshot.voice_states.push(VoiceState {
                channel_id: channel_id.clone(),
                participants: vec![participant],
            });
            return;
        };
        if !state.participants.iter().any(|p| p.user_id == me.id) {
            state.participants.push(participant);
        }
    }

    fn voice_participant_for(me: &User, voice: &crate::voice::VoiceSession) -> VoiceParticipant {
        VoiceParticipant {
            user_id: me.id.clone(),
            muted: voice.muted,
            deafened: voice.deafened,
            speaking: voice.speaking(),
            screen_sharing: voice.screen_sharing,
            joined_at: now_ms(),
            session_id: Some(VoiceSessionId::new(format!("session-{}", me.id))),
        }
    }

    /// Remove yourself from the snapshot's voice participants for `channel_id`.
    pub(crate) fn remove_self_from_voice(&mut self, channel_id: &ChannelId) {
        let Some(me_id) = self.me_id() else {
            return;
        };
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            if let Some(state) = snapshot
                .voice_states
                .iter_mut()
                .find(|v| &v.channel_id == channel_id)
            {
                state.participants.retain(|p| p.user_id != me_id);
            }
        }
    }

    /// Mirror local voice flags onto the snapshot participant (so the view shows them).
    pub(crate) fn sync_self_voice_flags(&mut self) {
        let Some(channel_id) = self.state.voice.channel_id.clone() else {
            return;
        };
        let Some(me_id) = self.me_id() else {
            return;
        };
        let muted = self.state.voice.muted;
        let deafened = self.state.voice.deafened;
        let speaking = self.state.voice.speaking();
        let screen_sharing = self.state.voice.screen_sharing;
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            if let Some(state) = snapshot
                .voice_states
                .iter_mut()
                .find(|v| v.channel_id == channel_id)
            {
                if let Some(me) = state.participants.iter_mut().find(|p| p.user_id == me_id) {
                    me.muted = muted;
                    me.deafened = deafened;
                    me.speaking = speaking;
                    me.screen_sharing = screen_sharing;
                }
            }
        }
    }

    pub(crate) async fn cmd_join_voice(&mut self, channel_id: ChannelId) {
        let Some(channel) = self.channel(&channel_id) else {
            return;
        };
        if channel.kind != ChannelKind::Voice {
            self.toast_error("That is not a voice channel.");
            self.publish();
            return;
        }
        if self.state.voice.channel_id.as_ref() == Some(&channel_id) {
            return;
        }
        if self.state.voice.is_connected() {
            self.cmd_leave_voice().await;
        }
        if self.is_demo() {
            self.demo_join_voice(channel_id).await;
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            return;
        };
        let join_id = channel_id.clone();
        cloud.spawn(
            move |rest| async move { rest.voice_join(&join_id).await },
            move |generation, result| CoreEvent::VoiceJoined {
                generation,
                channel_id,
                result,
            },
        );
    }

    pub(crate) async fn cmd_leave_voice(&mut self) {
        let Some(channel_id) = self.state.voice.channel_id.clone() else {
            return;
        };
        self.remove_self_from_voice(&channel_id);
        self.state.voice.leave();
        let _ = self.voice_creds_tx.send(None);
        if self.is_demo() {
            self.publish();
            return;
        }
        let Some(cloud) = CloudSender::from_core(self) else {
            self.publish();
            return;
        };
        cloud.spawn(
            move |rest| async move { rest.voice_leave(&channel_id).await },
            |generation, result| CoreEvent::VoiceUpdated { generation, result },
        );
        self.publish();
    }

    pub(crate) async fn cmd_voice_flag(&mut self, flag: VoiceFlag) {
        if !self.state.voice.is_connected() {
            return;
        }
        let changed = match flag {
            VoiceFlag::Muted(v) => self.state.voice.set_muted(v),
            VoiceFlag::Deafened(v) => self.state.voice.set_deafened(v),
            VoiceFlag::PushToTalk(v) => self.state.voice.set_ptt(v),
            VoiceFlag::ScreenSharing(v) => self.state.voice.set_screen_sharing(v),
        };
        if !changed {
            return;
        }
        self.sync_self_voice_flags();
        if !self.is_demo() {
            if let (Some(channel_id), Some(cloud)) = (
                self.state.voice.channel_id.clone(),
                CloudSender::from_core(self),
            ) {
                let state = self.state.voice.self_state();
                cloud.spawn(
                    move |rest| async move { rest.voice_patch(&channel_id, &state).await },
                    |generation, result| CoreEvent::VoiceUpdated { generation, result },
                );
            }
        }
        self.publish();
    }

    // ---- event helpers -------------------------------------------------------

    /// Persist the current snapshot to the cache (best effort).
    pub(crate) async fn persist_snapshot(&self) {
        let Some(snapshot) = self.state.snapshot.clone() else {
            return;
        };
        if let Err(err) = self
            .db_exec(move |conn| cache::save_snapshot(conn, &snapshot))
            .await
        {
            tracing::warn!(error = %err, "could not persist snapshot");
        }
    }

    /// Mark a channel read locally without re-opening it.
    pub(crate) async fn mark_channel_read(
        &mut self,
        channel_id: &ChannelId,
        last_id: &blakevoicex_protocol::MessageId,
    ) {
        self.clear_unread(channel_id);
        let Some(me_id) = self.me_id() else {
            return;
        };
        let now = now_ms();
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            if let Some(existing) = snapshot
                .read_states
                .iter_mut()
                .find(|r| &r.channel_id == channel_id && &r.user_id == &me_id)
            {
                existing.last_read_message_id = last_id.clone();
                existing.updated_at = now;
            } else {
                snapshot.read_states.push(blakevoicex_protocol::ReadState {
                    user_id: me_id.clone(),
                    channel_id: channel_id.clone(),
                    last_read_message_id: last_id.clone(),
                    updated_at: now,
                });
            }
        }
        let read_state = blakevoicex_protocol::ReadState {
            user_id: me_id.clone(),
            channel_id: channel_id.clone(),
            last_read_message_id: last_id.clone(),
            updated_at: now,
        };
        if let Err(err) = self
            .db_exec(move |conn| cache::save_read_state(conn, &read_state))
            .await
        {
            tracing::warn!(error = %err, "could not persist read state");
        }
        // Tell the server about the newest message we have now seen (cloud only).
        if !self.is_demo() {
            self.cloud_mark_read_remote(channel_id.clone());
        }
    }

    /// Retry delay for the next outbox attempt (helper used by event handling).
    pub(crate) fn outbox_retry_delay(attempts: u32) -> Duration {
        retry_delay(attempts)
    }

    /// Build an invite view for a demo invite.
    pub(crate) fn demo_invite_view(code: &str, space_id: &SpaceId, space_name: &str) -> InviteView {
        let _ = demo::DEMO_INVITE_CODE;
        let _ = space_id;
        InviteView {
            code: code.to_owned(),
            space_name: space_name.to_owned(),
            expires_label: Some("Demo invite — never expires".to_owned()),
        }
    }

    /// Convert an [`Invite`] into the UI view.
    pub(crate) fn invite_to_view(&self, invite: &Invite) -> InviteView {
        let space_name = self
            .state
            .snapshot
            .as_ref()
            .and_then(|s| s.spaces.iter().find(|sp| sp.id == invite.space_id))
            .map(|sp| sp.name.clone())
            .unwrap_or_else(|| "your space".to_owned());
        let expires_label = invite
            .expires_at
            .map(|ts| format!("Expires {}", format_date_label(ts)));
        InviteView {
            code: invite.code.clone(),
            space_name,
            expires_label,
        }
    }
}

/// Helper bundling the pieces needed to spawn a REST call and report back to the actor.
pub(crate) struct CloudSender {
    rest: crate::rest::RestClient,
    events: tokio::sync::mpsc::Sender<CoreEvent>,
    generation: u64,
}

impl CloudSender {
    /// Capture the REST client, event sender and current generation.
    pub(crate) fn from_core(core: &Core) -> Option<Self> {
        if core.is_demo() {
            return None;
        }
        let rest = core.rest.clone()?;
        Some(Self {
            rest,
            events: core.events.clone(),
            generation: core.generation,
        })
    }

    /// Spawn `call(rest)` and send the mapped event when it finishes.
    pub(crate) fn spawn<T, F, Fut, M>(self, call: F, map: M)
    where
        T: Send + 'static,
        F: FnOnce(crate::rest::RestClient) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<T, CoreError>> + Send + 'static,
        M: FnOnce(u64, Result<T, CoreError>) -> CoreEvent + Send + 'static,
    {
        let events = self.events;
        let generation = self.generation;
        let rest = self.rest;
        tokio::spawn(async move {
            let result = call(rest).await;
            let _ = events.send(map(generation, result)).await;
        });
    }
}

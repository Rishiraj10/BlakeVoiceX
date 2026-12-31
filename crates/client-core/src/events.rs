//! Event handling: auth/session results, REST results, demo timers and gateway frames.

use crate::cache::{self, StoredMessage};
use crate::core::{
    signed_out, AuthPurpose, Core, CoreEvent, GatewayPhase, PendingAttachment, SessionPurpose,
    TypingEntry,
};
use crate::demo;
use crate::error::CoreError;
use crate::state::{AuthView, DeliveryState};
use crate::sync::{classify_send_error, retry_delay, SendFailure};
use crate::util::now_ms;
use blakevoicex_protocol::{
    Attachment, Channel, ChannelId, ChannelKind, CreateSpaceResponse, ErrorCode, GatewayFrame,
    Invite, JoinSpaceResponse, Message, MessageId, MessagePage, Presence, ReactionGroup, Ready,
    ServerEvent, SessionResponse, Snapshot, SyncResponse, UserId, VoiceState,
    MAX_ATTACHMENTS_PER_MESSAGE,
};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::Duration;

impl Core {
    /// Handle one background event. Events from an older session generation are ignored.
    pub(crate) async fn handle_event(&mut self, event: CoreEvent) {
        match event {
            CoreEvent::GatewayConnected { generation } => {
                if generation != self.generation {
                    return;
                }
                tracing::debug!("gateway connected");
                self.gateway_phase = GatewayPhase::Online;
                self.gateway_detail = None;
                let outcome = self.backup.record_success();
                self.after_switch(outcome).await;
                self.publish();
            }
            CoreEvent::GatewayDisconnected { generation, reason } => {
                if generation != self.generation {
                    return;
                }
                tracing::debug!(reason = %reason, "gateway disconnected");
                self.gateway_phase = GatewayPhase::Reconnecting;
                self.gateway_detail = Some(reason);
                self.publish();
            }
            CoreEvent::GatewayFrame { generation, frame } => {
                if generation != self.generation {
                    return;
                }
                self.handle_gateway_frame(frame).await;
            }
            CoreEvent::Auth {
                generation,
                purpose,
                email,
                result,
            } => {
                if generation != self.generation && purpose != AuthPurpose::ResetPassword {
                    return;
                }
                self.handle_auth_event(purpose, email, result).await;
            }
            CoreEvent::Session {
                generation,
                purpose,
                email,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_session_event(purpose, email, result).await;
            }
            CoreEvent::Messages {
                generation,
                channel_id,
                older,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_messages_event(channel_id, older, result).await;
            }
            CoreEvent::Send {
                generation,
                channel_id,
                message_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_send_event(channel_id, message_id, result).await;
            }
            CoreEvent::Edit {
                generation,
                message_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_edit_event(message_id, result).await;
            }
            CoreEvent::Delete {
                generation,
                message_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        self.remove_message_local(&message_id).await;
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not delete the message: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::Reaction {
                generation,
                message_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_reaction_event(message_id, result).await;
            }
            CoreEvent::MarkRead {
                generation,
                channel_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(read_state) => {
                        if let Some(snapshot) = self.state.snapshot.as_mut() {
                            if let Some(existing) = snapshot.read_states.iter_mut().find(|r| {
                                r.channel_id == read_state.channel_id
                                    && r.user_id == read_state.user_id
                            }) {
                                *existing = read_state.clone();
                            } else {
                                snapshot.read_states.push(read_state.clone());
                            }
                        }
                        let _ = self
                            .db_exec(move |conn| cache::save_read_state(conn, &read_state))
                            .await;
                    }
                    Err(err) => {
                        tracing::debug!(channel = %channel_id, error = %err, "mark-read failed");
                    }
                }
            }
            CoreEvent::SpaceCreated { generation, result } => {
                if generation != self.generation {
                    return;
                }
                self.handle_space_created_event(result).await;
            }
            CoreEvent::ChannelCreated { generation, result } => {
                if generation != self.generation {
                    return;
                }
                self.handle_channel_created_event(result).await;
            }
            CoreEvent::InviteCreated { generation, result } => {
                if generation != self.generation {
                    return;
                }
                self.handle_invite_created_event(result).await;
            }
            CoreEvent::SpaceJoined { generation, result } => {
                if generation != self.generation {
                    return;
                }
                self.handle_space_joined_event(result).await;
            }
            CoreEvent::DmCreated {
                generation,
                user_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(channel) => {
                        self.integrate_dm_channel(channel, user_id).await;
                        self.record_cloud_success().await;
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not open the direct message: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::MemberKicked {
                generation,
                space_id,
                user_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        if let Some(snapshot) = self.state.snapshot.as_mut() {
                            snapshot
                                .members
                                .retain(|m| !(m.space_id == space_id && m.user_id == user_id));
                        }
                        self.persist_snapshot().await;
                        self.toast_success("Member removed from chatroom.");
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not kick member: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::FriendsLoaded { generation, result } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(payload) => {
                        self.apply_friends_response(payload);
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        tracing::debug!(error = %err, "could not load friends list");
                    }
                }
            }
            CoreEvent::FriendAdded { generation, result } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(payload) => {
                        self.apply_friends_response(payload);
                        self.persist_snapshot().await;
                        self.toast_success("Friend added!");
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not add friend: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::FriendRemoved {
                generation,
                user_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        self.state.friends.retain(|f| f.user.id != user_id);
                        self.toast_info("Friend removed.");
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not remove friend: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::UserBlocked {
                generation,
                user_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        self.state.friends.retain(|f| f.user.id != user_id);
                        self.cloud_fetch_friends();
                        self.toast_info("User blocked.");
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not block user: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::UserUnblocked {
                generation,
                user_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(()) => {
                        self.state.blocks.retain(|b| b.user.id != user_id);
                        self.toast_info("User unblocked.");
                        self.record_cloud_success().await;
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!(
                            "Could not unblock user: {}",
                            err.user_message()
                        ));
                        self.publish();
                    }
                }
            }
            CoreEvent::Uploaded {
                generation,
                channel_id,
                name,
                content_type,
                local_path,
                size,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_uploaded_event(
                    channel_id,
                    name,
                    content_type,
                    local_path,
                    size,
                    result,
                )
                .await;
            }
            CoreEvent::Downloaded {
                generation,
                attachment_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(path) => {
                        self.state
                            .local_paths
                            .insert(attachment_id.clone(), path.clone());
                        let id = attachment_id.clone();
                        let stored = path.clone();
                        let _ = self
                            .db_exec(move |conn| cache::save_local_attachment(conn, &id, &stored))
                            .await;
                        self.toast_success(format!("Attachment saved to {path}"));
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!("Download failed: {}", err.user_message()));
                        self.publish();
                    }
                }
            }
            CoreEvent::VoiceJoined {
                generation,
                channel_id,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                match result {
                    Ok(token) => {
                        let creds = crate::voice::VoiceCredentials {
                            channel_id: channel_id.clone(),
                            url: token.url.clone(),
                            token: token.token.clone(),
                        };
                        self.state.voice.join_cloud(channel_id.clone(), token);
                        let _ = self.voice_creds_tx.send(Some(creds));
                        self.add_self_to_voice(&channel_id);
                        if let Err(err) = self.open_channel_local(&channel_id).await {
                            tracing::warn!(error = %err, "could not open the voice channel view");
                        }
                        self.publish();
                    }
                    Err(err) => {
                        self.toast_error(format!("Could not join voice: {}", err.user_message()));
                        self.publish();
                    }
                }
            }
            CoreEvent::VoiceUpdated { generation, result } => {
                if generation != self.generation {
                    return;
                }
                if let Err(err) = result {
                    tracing::debug!(error = %err, "voice state update failed");
                }
            }
            CoreEvent::Synced {
                generation,
                batch,
                result,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_synced_event(batch, result).await;
            }
            CoreEvent::DemoConfirm {
                generation,
                channel_id,
                message_id,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_demo_confirm(channel_id, message_id).await;
            }
            CoreEvent::DemoReply {
                generation,
                channel_id,
                message_id,
                responder,
                text,
                reaction_emoji,
            } => {
                if generation != self.generation {
                    return;
                }
                self.handle_demo_reply(channel_id, message_id, responder, text, reaction_emoji)
                    .await;
            }
            CoreEvent::DemoReaction {
                generation,
                channel_id,
                message_id,
                emoji,
                user_id,
            } => {
                if generation != self.generation {
                    return;
                }
                self.apply_reaction_delta(&channel_id, &message_id, &emoji, &user_id)
                    .await;
                self.publish();
            }
            CoreEvent::TypingExpired {
                generation,
                channel_id,
                user_id,
            } => {
                if generation != self.generation {
                    return;
                }
                if self.state.active_channel.as_ref() == Some(&channel_id) {
                    self.state.typing.retain(|t| t.user_id != user_id);
                    self.publish();
                }
            }
            CoreEvent::OutboxTick { generation } => {
                if generation != self.generation {
                    return;
                }
                self.outbox_tick_scheduled = false;
                if self.is_demo() || !self.state.auth.is_signed_in() {
                    return;
                }
                if !self.backup.is_backup()
                    && !self.backup_engine.queue().is_empty()
                    && !self.sync_inflight
                {
                    self.start_sync_upload().await;
                }
                let pending = self.retry_outbox().await;
                let backlog = !self.backup_engine.queue().is_empty()
                    || !self.sync_pending.is_empty()
                    || self.sync_inflight;
                if pending || backlog {
                    self.ensure_outbox_tick();
                }
            }
        }
    }

    // ---- auth / session events ------------------------------------------------

    async fn handle_auth_event(
        &mut self,
        purpose: AuthPurpose,
        email: String,
        result: Result<Option<crate::auth::FirebaseTokens>, CoreError>,
    ) {
        match purpose {
            AuthPurpose::ResetPassword => match result {
                Ok(_) => {
                    self.set_signed_out(
                        false,
                        None,
                        Some(format!(
                            "If an account exists for {email}, a password reset link is on its way."
                        )),
                    );
                }
                Err(err) => {
                    self.set_signed_out(false, Some(err.user_message()), None);
                }
            },
            AuthPurpose::SignIn
            | AuthPurpose::GoogleSignIn
            | AuthPurpose::SignUp
            | AuthPurpose::Restore => match result {
                Ok(Some(tokens)) => {
                    let resolved_email = if email.is_empty() {
                        tokens.email.clone().unwrap_or_default()
                    } else {
                        email
                    };
                    if purpose == AuthPurpose::GoogleSignIn {
                        self.pending_email = Some(resolved_email.clone());
                    }
                    // The refresh token is persisted only once the session call succeeds
                    // (except Restore, where `refresh_with` already persisted the rotated one).
                    let session_purpose = match purpose {
                        AuthPurpose::Restore => SessionPurpose::Restore,
                        _ => SessionPurpose::SignIn,
                    };
                    self.begin_session(session_purpose, None, Some(resolved_email));
                }
                Ok(None) => {}
                Err(err) => {
                    let message = err.user_message();
                    let invalid = matches!(
                        err.api_code(),
                        Some(ErrorCode::InvalidToken) | Some(ErrorCode::Unauthorized)
                    );
                    if purpose == AuthPurpose::Restore {
                        if invalid {
                            if let Some(auth) = &self.auth {
                                auth.clear_memory();
                                let _ = auth.delete_stored_refresh_token();
                            }
                        }
                        self.set_signed_out(false, Some(message), None);
                    } else {
                        if invalid {
                            if let Some(auth) = &self.auth {
                                auth.clear_memory();
                            }
                        }
                        self.set_signed_out(false, Some(message), None);
                    }
                }
            },
        }
    }

    async fn handle_session_event(
        &mut self,
        purpose: SessionPurpose,
        email: Option<String>,
        result: Result<SessionResponse, CoreError>,
    ) {
        match result {
            Ok(response) => {
                // Session established: now persist the refresh token.
                if let Some(auth) = &self.auth {
                    if let Some(tokens) = auth.current_tokens() {
                        if let Err(err) = auth.persist_refresh_token(&tokens.refresh_token) {
                            tracing::warn!(error = %err, "could not persist refresh token");
                        }
                    }
                }
                self.pending_email = None;
                self.adopt_registered_device(&response.snapshot);
                let already_in = self.state.auth.is_signed_in();
                if purpose == SessionPurpose::Refresh || already_in {
                    self.apply_refreshed_snapshot(
                        response.snapshot,
                        purpose == SessionPurpose::Refresh,
                    )
                    .await;
                } else if let Err(err) = self.enter_workspace(response.snapshot, email, true).await
                {
                    tracing::error!(error = %err, "could not enter the workspace");
                    self.state.auth = signed_out(Some(err.user_message()), None);
                    self.publish();
                }
            }
            Err(err) => {
                let message = err.user_message();
                let in_needs_username = matches!(self.state.auth, AuthView::NeedsUsername { .. });
                match err.api_code() {
                    Some(ErrorCode::UsernameRequired) => {
                        let email = email
                            .or_else(|| self.pending_email.clone())
                            .unwrap_or_default();
                        self.state.auth = AuthView::NeedsUsername {
                            email,
                            busy: false,
                            error: None,
                        };
                        self.publish();
                    }
                    Some(ErrorCode::UsernameTaken) | Some(ErrorCode::UsernameInvalid) => {
                        let email = match &self.state.auth {
                            AuthView::NeedsUsername { email, .. } => email.clone(),
                            _ => email.unwrap_or_default(),
                        };
                        self.state.auth = AuthView::NeedsUsername {
                            email,
                            busy: false,
                            error: Some(message),
                        };
                        self.publish();
                    }
                    Some(ErrorCode::EmailNotVerified) => {
                        self.set_signed_out(false, Some(message), None);
                    }
                    Some(ErrorCode::InvalidToken) | Some(ErrorCode::Unauthorized) => {
                        if let Some(auth) = &self.auth {
                            auth.clear_memory();
                            if purpose == SessionPurpose::Restore {
                                let _ = auth.delete_stored_refresh_token();
                            }
                        }
                        if self.state.auth.is_signed_in() {
                            self.toast_error(message);
                            self.publish();
                        } else {
                            self.set_signed_out(false, Some(message), None);
                        }
                    }
                    _ => {
                        if purpose == SessionPurpose::SubmitUsername || in_needs_username {
                            let email = match &self.state.auth {
                                AuthView::NeedsUsername { email, .. } => email.clone(),
                                _ => email.unwrap_or_default(),
                            };
                            self.state.auth = AuthView::NeedsUsername {
                                email,
                                busy: false,
                                error: Some(message),
                            };
                            self.publish();
                        } else if self.state.auth.is_signed_in() {
                            self.toast_error(message);
                            self.publish();
                        } else {
                            self.set_signed_out(false, Some(message), None);
                        }
                    }
                }
            }
        }
    }

    /// Apply a refreshed session snapshot without leaving the workspace.
    async fn apply_refreshed_snapshot(&mut self, snapshot: Snapshot, fetch_active: bool) {
        let signed_in = self.state.auth.is_signed_in();
        if !signed_in {
            if let Err(err) = self.enter_workspace(snapshot, None, true).await {
                tracing::error!(error = %err, "could not enter the workspace after refresh");
                self.set_signed_out(false, Some(err.user_message()), None);
            }
            return;
        }
        let active = self.state.active_channel.clone();
        {
            let Some(current) = self.state.snapshot.as_mut() else {
                return;
            };
            if current.user.id != snapshot.user.id {
                return;
            }
            *current = snapshot.clone();
        }
        self.backup_engine.update_devices(snapshot.devices.clone());
        self.apply_transport_modes(&snapshot.transport).await;
        self.persist_snapshot().await;
        let mut still_valid = false;
        if let Some(channel_id) = &active {
            if let Some(channel) = snapshot.channels.iter().find(|c| &c.id == channel_id) {
                still_valid = true;
                if fetch_active && matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
                    self.cloud_fetch_page(channel_id.clone(), None, false);
                }
            }
        }
        if !still_valid {
            self.state.active_channel = None;
            self.state.messages.clear();
            self.state.has_more = false;
            self.state.typing.clear();
            if self
                .state
                .active_space
                .as_ref()
                .map(|sp| !snapshot.spaces.iter().any(|s| &s.id == sp))
                .unwrap_or(false)
            {
                self.state.active_space = None;
            }
        }
        self.record_cloud_success().await;
        self.publish();
    }

    // ---- message pages ---------------------------------------------------------

    async fn handle_messages_event(
        &mut self,
        channel_id: ChannelId,
        older: bool,
        result: Result<MessagePage, CoreError>,
    ) {
        if older {
            self.loading_older = false;
        }
        match result {
            Ok(page) => {
                let server_ids: HashSet<MessageId> =
                    page.messages.iter().map(|m| m.id.clone()).collect();
                if self.state.active_channel.as_ref() != Some(&channel_id) {
                    // Channel changed while the page was in flight; only cache it.
                    let messages = page.messages.clone();
                    let ids: Vec<MessageId> = server_ids.into_iter().collect();
                    let _ = self
                        .db_exec(move |conn| {
                            for m in &messages {
                                cache::upsert_message(conn, m, &DeliveryState::Sent)?;
                            }
                            for id in &ids {
                                cache::outbox_remove(conn, id)?;
                            }
                            Ok(())
                        })
                        .await;
                    return;
                }
                for id in &server_ids {
                    self.inflight.remove(id);
                    self.next_send_at.remove(id);
                    self.sync_pending.remove(id);
                }
                let server_rows: Vec<StoredMessage> = page
                    .messages
                    .iter()
                    .map(|m| StoredMessage {
                        message: m.clone(),
                        delivery: DeliveryState::Sent,
                    })
                    .collect();
                let mut merged: Vec<StoredMessage> = if older {
                    server_rows
                        .into_iter()
                        .chain(
                            self.state
                                .messages
                                .iter()
                                .filter(|m| !server_ids.contains(&m.message.id))
                                .cloned(),
                        )
                        .collect()
                } else {
                    // Latest page: keep local unsent echoes that the server does not know yet.
                    server_rows
                        .into_iter()
                        .chain(
                            self.state
                                .messages
                                .iter()
                                .filter(|m| {
                                    !matches!(m.delivery, DeliveryState::Sent)
                                        && !server_ids.contains(&m.message.id)
                                })
                                .cloned(),
                        )
                        .collect()
                };
                merged.sort_by(|a, b| {
                    a.message
                        .created_at
                        .cmp(&b.message.created_at)
                        .then_with(|| a.message.id.cmp(&b.message.id))
                });
                merged.dedup_by(|a, b| a.message.id == b.message.id);
                self.state.messages = merged;
                self.state.has_more = page.has_more;
                let messages = page.messages.clone();
                let ids: Vec<MessageId> = server_ids.iter().cloned().collect();
                if let Err(err) = self
                    .db_exec(move |conn| {
                        for m in &messages {
                            cache::upsert_message(conn, m, &DeliveryState::Sent)?;
                        }
                        for id in &ids {
                            cache::outbox_remove(conn, id)?;
                        }
                        Ok(())
                    })
                    .await
                {
                    tracing::warn!(error = %err, "could not cache message page");
                }
                if !older {
                    let newest = self
                        .state
                        .messages
                        .iter()
                        .rev()
                        .find(|m| matches!(m.delivery, DeliveryState::Sent))
                        .map(|m| m.message.id.clone());
                    if let Some(newest) = newest {
                        self.mark_channel_read(&channel_id, &newest).await;
                    }
                }
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                tracing::warn!(channel = %channel_id, older, error = %err, "could not fetch messages");
                if older || err.api_code().is_some() {
                    self.toast_error(err.user_message());
                    self.publish();
                }
            }
        }
    }

    /// Record a successful cloud exchange (resets the failure counter / local failure backup).
    pub(crate) async fn record_cloud_success(&mut self) {
        let outcome = self.backup.record_success();
        self.after_switch(outcome).await;
    }

    // ---- outgoing message events -----------------------------------------------

    async fn handle_send_event(
        &mut self,
        channel_id: ChannelId,
        message_id: MessageId,
        result: Result<Message, CoreError>,
    ) {
        self.inflight.remove(&message_id);
        let active = self.state.active_channel.as_ref() == Some(&channel_id);
        match result {
            Ok(server) => {
                self.next_send_at.remove(&message_id);
                let id = message_id.clone();
                let msg = server.clone();
                let _ = self
                    .db_exec(move |conn| {
                        cache::outbox_remove(conn, &id)?;
                        cache::upsert_message(conn, &msg, &DeliveryState::Sent)?;
                        Ok(())
                    })
                    .await;
                if active {
                    self.merge_active_message(StoredMessage {
                        message: server,
                        delivery: DeliveryState::Sent,
                    });
                }
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => match classify_send_error(&err) {
                SendFailure::Duplicate => {
                    // The server already has this id; treat the local echo as delivered.
                    self.next_send_at.remove(&message_id);
                    let id = message_id.clone();
                    let _ = self
                        .db_exec(move |conn| {
                            cache::outbox_remove(conn, &id)?;
                            cache::set_message_delivery(conn, &id, &DeliveryState::Sent)?;
                            Ok(())
                        })
                        .await;
                    if let Some(stored) = self
                        .state
                        .messages
                        .iter_mut()
                        .find(|m| m.message.id == message_id)
                    {
                        stored.delivery = DeliveryState::Sent;
                    }
                    self.record_cloud_success().await;
                    self.publish();
                }
                SendFailure::Permanent => {
                    let message = err.user_message();
                    let id = message_id.clone();
                    let reason = message.clone();
                    let _ = self
                        .db_exec(move |conn| {
                            cache::outbox_mark_failed(conn, &id, &reason)?;
                            cache::set_message_delivery(
                                conn,
                                &id,
                                &DeliveryState::Failed(reason.clone()),
                            )?;
                            Ok(())
                        })
                        .await;
                    if let Some(stored) = self
                        .state
                        .messages
                        .iter_mut()
                        .find(|m| m.message.id == message_id)
                    {
                        stored.delivery = DeliveryState::Failed(message.clone());
                    }
                    self.toast_error(format!("Message not sent: {message}"));
                    self.record_cloud_success().await;
                    self.publish();
                }
                SendFailure::Transient => {
                    let error_text = err.user_message();
                    let id = message_id.clone();
                    let reason = error_text.clone();
                    let attempts = self
                        .db_exec(move |conn| {
                            let next = cache::outbox_get(conn, &id)?
                                .map(|r| r.attempts + 1)
                                .unwrap_or(1);
                            cache::outbox_mark_attempt(conn, &id, &reason)?;
                            Ok(next)
                        })
                        .await
                        .unwrap_or(1);
                    let delay = retry_delay(attempts);
                    self.next_send_at
                        .insert(message_id.clone(), now_ms() + delay.as_millis() as i64);
                    let outcome = if crate::rest::is_quota_error(&err) {
                        self.backup.record_quota_error()
                    } else {
                        self.backup.record_failure()
                    };
                    tracing::warn!(
                        channel = %channel_id,
                        message = %message_id,
                        attempts,
                        delay_ms = delay.as_millis() as u64,
                        error = %error_text,
                        "message send failed; will retry"
                    );
                    self.after_switch(outcome).await;
                    self.ensure_outbox_tick();
                    self.publish();
                }
            },
        }
    }

    async fn handle_edit_event(
        &mut self,
        message_id: MessageId,
        result: Result<Message, CoreError>,
    ) {
        match result {
            Ok(message) => {
                let channel_id = message.channel_id.clone();
                let msg = message.clone();
                let _ = self
                    .db_exec(move |conn| {
                        cache::upsert_message(conn, &msg, &DeliveryState::Sent)?;
                        Ok(())
                    })
                    .await;
                if self.state.active_channel.as_ref() == Some(&channel_id) {
                    self.merge_active_message(StoredMessage {
                        message,
                        delivery: DeliveryState::Sent,
                    });
                }
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                tracing::warn!(message = %message_id, error = %err, "edit failed");
                self.toast_error(format!(
                    "Could not edit the message: {}",
                    err.user_message()
                ));
                self.publish();
            }
        }
    }

    async fn handle_reaction_event(
        &mut self,
        message_id: MessageId,
        result: Result<Message, CoreError>,
    ) {
        match result {
            Ok(message) => {
                let channel_id = message.channel_id.clone();
                let msg = message.clone();
                let _ = self
                    .db_exec(move |conn| {
                        cache::upsert_message(conn, &msg, &DeliveryState::Sent)?;
                        Ok(())
                    })
                    .await;
                if self.state.active_channel.as_ref() == Some(&channel_id) {
                    self.merge_active_message(StoredMessage {
                        message,
                        delivery: DeliveryState::Sent,
                    });
                }
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                tracing::warn!(message = %message_id, error = %err, "reaction failed");
                self.toast_error(format!(
                    "Could not update the reaction: {}",
                    err.user_message()
                ));
                self.publish();
            }
        }
    }

    // ---- space / channel / invite events ----------------------------------------

    async fn handle_space_created_event(&mut self, result: Result<CreateSpaceResponse, CoreError>) {
        match result {
            Ok(response) => {
                self.integrate_space_created(
                    response.space,
                    response.channels,
                    response.default_role,
                    response.member,
                )
                .await;
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                self.toast_error(format!(
                    "Could not create the space: {}",
                    err.user_message()
                ));
                self.publish();
            }
        }
    }

    async fn handle_channel_created_event(&mut self, result: Result<Channel, CoreError>) {
        match result {
            Ok(channel) => {
                let name = channel.name.clone();
                if let Some(snapshot) = self.state.snapshot.as_mut() {
                    Self::upsert_channel_in(snapshot, channel);
                }
                self.persist_snapshot().await;
                self.toast_success(format!("Channel #{name} created."));
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                self.toast_error(format!(
                    "Could not create the channel: {}",
                    err.user_message()
                ));
                self.publish();
            }
        }
    }

    async fn handle_invite_created_event(&mut self, result: Result<Invite, CoreError>) {
        match result {
            Ok(invite) => {
                let view = self.invite_to_view(&invite);
                self.state.invite = Some(view);
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                self.toast_error(format!(
                    "Could not create an invite: {}",
                    err.user_message()
                ));
                self.publish();
            }
        }
    }

    async fn handle_space_joined_event(&mut self, result: Result<JoinSpaceResponse, CoreError>) {
        match result {
            Ok(response) => {
                let space_id = response.space.id.clone();
                let space_name = response.space.name.clone();
                {
                    let Some(snapshot) = self.state.snapshot.as_mut() else {
                        return;
                    };
                    if !snapshot.spaces.iter().any(|s| s.id == response.space.id) {
                        snapshot.spaces.push(response.space.clone());
                    }
                    for channel in &response.channels {
                        Self::upsert_channel_in(snapshot, channel.clone());
                    }
                    for member in &response.members {
                        if !snapshot
                            .members
                            .iter()
                            .any(|m| m.space_id == member.space_id && m.user_id == member.user_id)
                        {
                            snapshot.members.push(member.clone());
                        }
                    }
                    for role in &response.roles {
                        if !snapshot.roles.iter().any(|r| r.id == role.id) {
                            snapshot.roles.push(role.clone());
                        }
                    }
                    for user in &response.users {
                        Self::upsert_user_in(snapshot, user.clone());
                    }
                }
                self.persist_snapshot().await;
                self.state.invite = None;
                self.state.active_space = Some(space_id.clone());
                let snapshot = self.state.snapshot.clone();
                if let Some(snapshot) = snapshot {
                    self.open_first_text_channel(&snapshot, &space_id).await;
                }
                self.toast_success(format!("Joined {space_name}!"));
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                self.toast_error(format!("Could not join: {}", err.user_message()));
                self.publish();
            }
        }
    }

    // ---- attachments -------------------------------------------------------------

    async fn handle_uploaded_event(
        &mut self,
        channel_id: ChannelId,
        name: String,
        content_type: String,
        local_path: String,
        size: u64,
        result: Result<Attachment, CoreError>,
    ) {
        match result {
            Ok(attachment) => {
                if self.state.active_channel.as_ref() != Some(&channel_id) {
                    self.toast_info(format!(
                        "{name} was uploaded, but you switched channels. Attach it again."
                    ));
                    self.publish();
                    return;
                }
                if self.state.pending_attachments.len() >= MAX_ATTACHMENTS_PER_MESSAGE {
                    self.toast_error("You can attach at most 4 files per message.");
                    self.publish();
                    return;
                }
                let id = attachment.id.clone();
                self.state
                    .local_paths
                    .insert(id.clone(), local_path.clone());
                let stored_path = local_path.clone();
                let _ = self
                    .db_exec(move |conn| cache::save_local_attachment(conn, &id, &stored_path))
                    .await;
                self.state.pending_attachments.push(PendingAttachment {
                    id: attachment.id.clone(),
                    name: if attachment.name.is_empty() {
                        name
                    } else {
                        attachment.name.clone()
                    },
                    size: if attachment.size == 0 {
                        size
                    } else {
                        attachment.size
                    },
                    content_type: if attachment.content_type.is_empty() {
                        content_type
                    } else {
                        attachment.content_type.clone()
                    },
                    local_path,
                });
                self.record_cloud_success().await;
                self.publish();
            }
            Err(err) => {
                self.toast_error(format!("Couldn't attach {name}: {}", err.user_message()));
                self.publish();
            }
        }
    }

    // ---- P2P sync upload result ----------------------------------------------------

    async fn handle_synced_event(
        &mut self,
        batch: Vec<Message>,
        result: Result<SyncResponse, CoreError>,
    ) {
        self.sync_inflight = false;
        for m in &batch {
            self.sync_pending.remove(&m.id);
        }
        match result {
            Ok(response) => {
                let accepted: HashSet<MessageId> = response.accepted.into_iter().collect();
                let rejected = response.rejected;
                for m in batch {
                    let id = m.id.clone();
                    if accepted.contains(&id) {
                        self.backup_engine.remove(&id);
                        let msg = m.clone();
                        let db_id = id.clone();
                        let _ = self
                            .db_exec(move |conn| {
                                cache::outbox_remove(conn, &db_id)?;
                                cache::upsert_message(conn, &msg, &DeliveryState::Sent)?;
                                Ok(())
                            })
                            .await;
                        if let Some(stored) = self
                            .state
                            .messages
                            .iter_mut()
                            .find(|st| st.message.id == id)
                        {
                            stored.message = m;
                            stored.delivery = DeliveryState::Sent;
                        }
                    } else {
                        self.backup_engine.remove(&id);
                        let reason = rejected
                            .iter()
                            .find(|r| r.id == id)
                            .map(|r| r.reason.clone())
                            .unwrap_or_else(|| {
                                "The server did not confirm this backup message.".to_owned()
                            });
                        let db_id = id.clone();
                        let db_reason = reason.clone();
                        let _ = self
                            .db_exec(move |conn| {
                                cache::outbox_mark_failed(conn, &db_id, &db_reason)?;
                                cache::set_message_delivery(
                                    conn,
                                    &db_id,
                                    &DeliveryState::Failed(db_reason.clone()),
                                )?;
                                Ok(())
                            })
                            .await;
                        if let Some(stored) = self
                            .state
                            .messages
                            .iter_mut()
                            .find(|st| st.message.id == id)
                        {
                            stored.delivery = DeliveryState::Failed(reason);
                        }
                    }
                }
                self.record_cloud_success().await;
                if !self.backup.is_backup()
                    && !self.backup_engine.queue().is_empty()
                    && !self.sync_inflight
                {
                    self.start_sync_upload().await;
                }
                self.publish();
            }
            Err(err) => {
                tracing::warn!(error = %err, "backup sync upload failed");
                self.backup_engine.requeue(batch);
                let outcome = if crate::rest::is_quota_error(&err) {
                    self.backup.record_quota_error()
                } else {
                    self.backup.record_failure()
                };
                self.after_switch(outcome).await;
                self.ensure_outbox_tick();
                self.publish();
            }
        }
    }

    // ---- demo auto-replies / reactions -------------------------------------------

    async fn handle_demo_confirm(&mut self, channel_id: ChannelId, message_id: MessageId) {
        let Some(index) = self
            .state
            .messages
            .iter()
            .position(|m| m.message.id == message_id && m.message.channel_id == channel_id)
        else {
            return;
        };
        if matches!(self.state.messages[index].delivery, DeliveryState::Sent) {
            return;
        }
        self.state.messages[index].delivery = DeliveryState::Sent;
        let message = self.state.messages[index].message.clone();
        self.demo_persist_message(&message, &DeliveryState::Sent)
            .await;

        let Some(snapshot) = self.state.snapshot.clone() else {
            self.publish();
            return;
        };
        let Some(channel) = self.channel(&channel_id) else {
            self.publish();
            return;
        };
        let partner = self.state.dm_partners.get(&channel_id).cloned();
        let Some(responder) =
            demo::responder_for(&channel, partner.as_ref(), &snapshot.user, &snapshot.users)
        else {
            self.publish();
            return;
        };
        let seq = self.bump_typing_seq();
        let reply = demo::build_reply(&channel, responder.clone(), seq);
        let now = now_ms();
        self.state.typing.retain(|t| t.user_id != responder);
        self.state.typing.push(TypingEntry {
            user_id: responder.clone(),
            expires_at: now + 2_800,
        });
        self.publish();
        let delay = Duration::from_millis(900 + (seq % 5) * 100);
        let generation = self.generation;
        let text = reply.text;
        let reaction_emoji = reply.reaction_emoji;
        self.spawn_after(delay, move || CoreEvent::DemoReply {
            generation,
            channel_id,
            message_id,
            responder,
            text,
            reaction_emoji,
        });
    }

    async fn handle_demo_reply(
        &mut self,
        channel_id: ChannelId,
        reply_to_message: MessageId,
        responder: UserId,
        text: String,
        reaction_emoji: Option<String>,
    ) {
        self.state.typing.retain(|t| t.user_id != responder);
        let Some(me) = self.me() else {
            return;
        };
        let now = now_ms();
        let message = Message {
            id: MessageId::generate(),
            channel_id: channel_id.clone(),
            author_id: responder.clone(),
            text,
            reply_to: None,
            created_at: now,
            edited_at: None,
            signature: None,
            attachments: Vec::new(),
            reactions: Vec::new(),
        };
        self.demo_persist_message(&message, &DeliveryState::Sent)
            .await;
        let active = self.state.active_channel.as_ref() == Some(&channel_id);
        if active {
            self.merge_active_message(StoredMessage {
                message: message.clone(),
                delivery: DeliveryState::Sent,
            });
            self.mark_channel_read(&channel_id, &message.id).await;
        } else if message.author_id != me.id {
            self.add_unread(&channel_id, 1);
        }
        if let Some(emoji) = reaction_emoji {
            self.apply_reaction_delta(&channel_id, &reply_to_message, &emoji, &responder)
                .await;
        }
        self.publish();
    }

    /// Add `user_id`'s reaction to a message in the active window and persist it.
    async fn apply_reaction_delta(
        &mut self,
        channel_id: &ChannelId,
        message_id: &MessageId,
        emoji: &str,
        user_id: &UserId,
    ) {
        let Some(index) = self
            .state
            .messages
            .iter()
            .position(|m| &m.message.id == message_id && &m.message.channel_id == channel_id)
        else {
            return;
        };
        {
            let stored = &mut self.state.messages[index];
            if let Some(group) = stored
                .message
                .reactions
                .iter_mut()
                .find(|g| g.emoji == emoji)
            {
                if !group.users.contains(user_id) {
                    group.users.push(user_id.clone());
                }
            } else {
                stored.message.reactions.push(ReactionGroup {
                    emoji: emoji.to_owned(),
                    users: vec![user_id.clone()],
                });
            }
        }
        let message = self.state.messages[index].message.clone();
        let delivery = self.state.messages[index].delivery.clone();
        let _ = self
            .db_exec(move |conn| {
                cache::upsert_message(conn, &message, &delivery)?;
                Ok(())
            })
            .await;
    }

    // ---- gateway frames ------------------------------------------------------------

    pub(crate) async fn handle_gateway_frame(&mut self, frame: GatewayFrame) {
        if matches!(frame.event, ServerEvent::Ready { .. }) {
            if let ServerEvent::Ready { ready } = frame.event {
                self.handle_ready(*ready).await;
            }
            return;
        }
        let seq = frame.seq;
        let last = self.last_seq.load(Ordering::SeqCst);
        if seq != 0 && seq <= last {
            tracing::trace!(seq, last, "ignoring stale gateway frame");
            return;
        }
        match frame.event {
            ServerEvent::Ready { .. } => return,
            ServerEvent::MessageCreatedOrUpdated { message } => {
                self.apply_message_event(*message).await
            }
            ServerEvent::MessageDeleted {
                channel_id,
                message_id,
            } => self.apply_message_deleted(channel_id, message_id).await,
            ServerEvent::Typing {
                channel_id,
                user_id,
                expires_at,
            } => self.apply_typing_event(channel_id, user_id, expires_at),
            ServerEvent::Presence { presence } => self.apply_presence_event(presence).await,
            ServerEvent::VoiceState { state } => self.apply_voice_state_event(state).await,
            ServerEvent::TransportMode { mode } => self.handle_transport_mode(mode).await,
            ServerEvent::ResyncRequired { reason } => self.apply_resync_required(reason).await,
        }
        if seq > 0 {
            let previous = self.last_seq.load(Ordering::SeqCst);
            if seq > previous {
                self.last_seq.store(seq, Ordering::SeqCst);
                self.persist_last_seq(seq).await;
            }
        }
    }

    async fn handle_ready(&mut self, ready: Ready) {
        if !blakevoicex_protocol::protocol_version_supported(ready.protocol_version) {
            tracing::warn!(
                version = ready.protocol_version,
                min = ready.min_supported_version,
                "gateway protocol version is not supported"
            );
        }
        tracing::debug!(
            latest_seq = ready.latest_seq,
            replay_from = ?ready.replay_from_seq,
            "gateway ready"
        );
        match ready.replay_from_seq {
            Some(resume_from) => {
                // Resume: replay frames with seq > resume_from follow; keep local state.
                self.last_seq.store(resume_from, Ordering::SeqCst);
                self.persist_last_seq(resume_from).await;
                self.gateway_phase = GatewayPhase::Online;
                self.gateway_detail = None;
                let outcome = self.backup.record_success();
                self.after_switch(outcome).await;
                self.publish();
            }
            None => {
                // Fresh connection or resync: the Ready snapshot replaces local state.
                self.last_seq.store(ready.latest_seq, Ordering::SeqCst);
                self.persist_last_seq(ready.latest_seq).await;
                self.apply_gateway_snapshot(ready.snapshot).await;
            }
        }
    }

    async fn apply_gateway_snapshot(&mut self, snapshot: Snapshot) {
        if !self.state.auth.is_signed_in() {
            return;
        }
        let Some(current) = self.state.snapshot.as_ref() else {
            return;
        };
        if current.user.id != snapshot.user.id {
            tracing::warn!("ignoring gateway snapshot for a different user");
            return;
        }
        self.state.snapshot = Some(snapshot.clone());
        self.adopt_registered_device(&snapshot);
        self.backup_engine.update_devices(snapshot.devices.clone());
        self.gateway_phase = GatewayPhase::Online;
        self.gateway_detail = None;
        self.persist_snapshot().await;
        self.apply_transport_modes(&snapshot.transport).await;
        let active = self.state.active_channel.clone();
        let mut still_valid = false;
        if let Some(channel_id) = &active {
            if let Some(channel) = snapshot.channels.iter().find(|c| &c.id == channel_id) {
                still_valid = true;
                if matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
                    self.cloud_fetch_page(channel_id.clone(), None, false);
                }
            }
        }
        if !still_valid {
            self.state.active_channel = None;
            self.state.messages.clear();
            self.state.has_more = false;
            self.state.typing.clear();
        }
        self.record_cloud_success().await;
        self.publish();
    }

    async fn apply_message_event(&mut self, message: Message) {
        let channel_id = message.channel_id.clone();
        let id = message.id.clone();
        let is_own = self.me_id().as_ref() == Some(&message.author_id);
        self.inflight.remove(&id);
        self.next_send_at.remove(&id);
        self.sync_pending.remove(&id);
        let existed_memory = self.state.messages.iter().any(|m| m.message.id == id);
        let active = self.state.active_channel.as_ref() == Some(&channel_id);
        let msg = message.clone();
        let existed_db = self
            .db_exec(move |conn| {
                let existed = cache::upsert_message(conn, &msg, &DeliveryState::Sent)?;
                if is_own {
                    cache::outbox_remove(conn, &msg.id)?;
                }
                Ok(existed)
            })
            .await
            .unwrap_or(false);
        if active {
            self.merge_active_message(StoredMessage {
                message: message.clone(),
                delivery: DeliveryState::Sent,
            });
            if !is_own {
                self.mark_channel_read(&channel_id, &id).await;
            }
        } else if !is_own && !existed_memory && !existed_db {
            self.add_unread(&channel_id, 1);
        }
        self.publish();
    }

    async fn apply_message_deleted(&mut self, channel_id: ChannelId, message_id: MessageId) {
        self.inflight.remove(&message_id);
        self.next_send_at.remove(&message_id);
        if self.state.active_channel.as_ref() == Some(&channel_id) {
            self.state.messages.retain(|m| m.message.id != message_id);
        }
        let id = message_id;
        let _ = self
            .db_exec(move |conn| {
                cache::delete_message(conn, &id)?;
                cache::outbox_remove(conn, &id)?;
                Ok(())
            })
            .await;
        self.publish();
    }

    fn apply_typing_event(&mut self, channel_id: ChannelId, user_id: UserId, expires_at: i64) {
        if self.me_id().as_ref() == Some(&user_id) {
            return;
        }
        if self.state.active_channel.as_ref() != Some(&channel_id) {
            return;
        }
        let now = now_ms();
        if expires_at <= now {
            return;
        }
        self.state.typing.retain(|t| t.user_id != user_id);
        self.state.typing.push(TypingEntry {
            user_id: user_id.clone(),
            expires_at,
        });
        self.publish();
        let wait = (expires_at - now).clamp(0, 60_000) as u64;
        let generation = self.generation;
        self.spawn_after(Duration::from_millis(wait), move || {
            CoreEvent::TypingExpired {
                generation,
                channel_id,
                user_id,
            }
        });
    }

    async fn apply_presence_event(&mut self, presence: Presence) {
        self.state
            .friend_presence
            .insert(presence.user_id.clone(), presence.status);
        let Some(snapshot) = self.state.snapshot.as_mut() else {
            return;
        };
        if let Some(existing) = snapshot
            .presence
            .iter_mut()
            .find(|p| p.user_id == presence.user_id)
        {
            *existing = presence;
        } else {
            snapshot.presence.push(presence);
        }
        self.persist_snapshot().await;
        self.publish();
    }

    async fn apply_voice_state_event(&mut self, state: VoiceState) {
        let Some(snapshot) = self.state.snapshot.as_mut() else {
            return;
        };
        if state.participants.is_empty() {
            snapshot
                .voice_states
                .retain(|v| v.channel_id != state.channel_id);
        } else if let Some(existing) = snapshot
            .voice_states
            .iter_mut()
            .find(|v| v.channel_id == state.channel_id)
        {
            *existing = state;
        } else {
            snapshot.voice_states.push(state);
        }
        self.persist_snapshot().await;
        self.publish();
    }

    fn apply_friends_response(&mut self, payload: blakevoicex_protocol::FriendsResponse) {
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            for entry in &payload.friends {
                Self::upsert_user_in(snapshot, entry.user.clone());
            }
            for entry in &payload.blocks {
                Self::upsert_user_in(snapshot, entry.user.clone());
            }
            for p in &payload.presence {
                self.state.friend_presence.insert(p.user_id.clone(), p.status);
                if let Some(existing) = snapshot
                    .presence
                    .iter_mut()
                    .find(|x| x.user_id == p.user_id)
                {
                    *existing = p.clone();
                } else {
                    snapshot.presence.push(p.clone());
                }
            }
        } else {
            for p in &payload.presence {
                self.state.friend_presence.insert(p.user_id.clone(), p.status);
            }
        }
        self.state.friends = payload.friends;
        self.state.blocks = payload.blocks;
    }

    async fn apply_resync_required(&mut self, reason: String) {
        tracing::info!(reason = %reason, "server requested a resync");
        self.loading_older = false;
        self.begin_session(SessionPurpose::Refresh, None, None);
        self.cloud_fetch_friends();
        if let Some(channel_id) = self.state.active_channel.clone() {
            if let Some(channel) = self.channel(&channel_id) {
                if matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
                    self.cloud_fetch_page(channel_id, None, false);
                }
            }
        }
    }

    async fn persist_last_seq(&self, seq: u64) {
        let Some(me_id) = self.me_id() else {
            return;
        };
        let key = cache::last_seq_key(&me_id);
        let value = seq.to_string();
        if let Err(err) = self
            .db_exec(move |conn| cache::meta_set(conn, &key, &value))
            .await
        {
            tracing::debug!(error = %err, "could not persist gateway sequence");
        }
    }
}

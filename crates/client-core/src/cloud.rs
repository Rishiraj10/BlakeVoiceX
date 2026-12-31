//! Cloud-mode orchestration for the actor.
//!
//! Every network call is spawned on the Tokio runtime and reports back as a generation-tagged
//! [`CoreEvent`], so the actor loop never blocks on I/O and stale results are dropped after a
//! sign-out.

use crate::auth::FirebaseAuth;
use crate::cache;
use crate::core::{signed_out, AuthPurpose, Core, CoreEvent, GatewayPhase, SessionPurpose};
use crate::error::CoreError;
use crate::p2p::{DeviceKey, SwitchOutcome};
use crate::secrets::{KEY_DEVICE_ID, KEY_DEVICE_SIGNING_KEY};
use crate::state::{AuthView, DeliveryState, ToastLevel};
use crate::transport::GatewayContext;
use blakevoicex_protocol::{
    normalize_device_name, ChannelId, ChannelKind, CreateMessageRequest, DeviceId,
    DeviceRegistration, EditMessageRequest, MarkReadRequest, MessageId, ReactionRequest,
    ServiceKind, SessionRequest, SessionResponse, Snapshot, SyncRequest, TransportMode,
    TransportPath, DEFAULT_MESSAGE_PAGE, GATEWAY_HEARTBEAT_INTERVAL_SECS,
    GATEWAY_MAX_MISSED_HEARTBEATS, MAX_SYNC_BATCH,
};
use std::sync::Arc;

impl Core {
    // ---- device identity ---------------------------------------------------

    /// Load or create the Ed25519 device key. The seed is persisted only in the SecretStore.
    pub(crate) fn ensure_device_key(&mut self) -> Result<DeviceKey, CoreError> {
        if let Some(key) = &self.device_key {
            return Ok(key.clone());
        }
        let stored = self.secrets.get(KEY_DEVICE_SIGNING_KEY)?;
        let key = match stored {
            Some(seed) if !seed.trim().is_empty() => match DeviceKey::from_seed_base64(&seed) {
                Ok(key) => key,
                Err(err) => {
                    tracing::warn!(error = %err, "stored device signing key was invalid; generating a new one");
                    let key = DeviceKey::generate();
                    self.secrets
                        .set(KEY_DEVICE_SIGNING_KEY, &key.seed_base64())?;
                    key
                }
            },
            _ => {
                let key = DeviceKey::generate();
                self.secrets
                    .set(KEY_DEVICE_SIGNING_KEY, &key.seed_base64())?;
                key
            }
        };
        self.device_key = Some(key.clone());
        Ok(key)
    }

    /// Stable local device id (persisted in the SecretStore; the server may assign its own).
    fn ensure_device_id(&mut self, key: &DeviceKey) -> Result<DeviceId, CoreError> {
        if let Some(id) = &self.device_id {
            return Ok(id.clone());
        }
        let stored = self.secrets.get(KEY_DEVICE_ID)?;
        let id = match stored {
            Some(id) if !id.trim().is_empty() => DeviceId::new(id),
            _ => {
                let fingerprint: String = key
                    .public_key_base64()
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(16)
                    .collect();
                let id = DeviceId::new(format!("dev_{fingerprint}"));
                self.secrets.set(KEY_DEVICE_ID, id.as_str())?;
                id
            }
        };
        self.device_id = Some(id.clone());
        Ok(id)
    }

    /// If the session snapshot lists our device (matched by public key), adopt its server id.
    pub(crate) fn adopt_registered_device(&mut self, snapshot: &Snapshot) {
        let Some(key) = &self.device_key else {
            return;
        };
        let public_key = key.public_key_base64();
        if let Some(device) = snapshot
            .devices
            .iter()
            .find(|d| d.public_key == public_key && d.user_id == snapshot.user.id)
        {
            if self.device_id.as_ref() != Some(&device.id) {
                self.device_id = Some(device.id.clone());
                if let Err(err) = self.secrets.set(KEY_DEVICE_ID, device.id.as_str()) {
                    tracing::warn!(error = %err, "could not persist the registered device id");
                }
            }
        }
    }

    // ---- Firebase authentication ------------------------------------------

    pub(crate) fn cloud_sign_in(&mut self, email: String, password: String) {
        let Some(auth) = self.auth.clone() else {
            return;
        };
        self.pending_email = Some(email.clone());
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = auth.sign_in(&email, &password).await.map(Some);
            let _ = events
                .send(CoreEvent::Auth {
                    generation,
                    purpose: AuthPurpose::SignIn,
                    email,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_sign_in_google(&mut self) {
        let Some(auth) = self.auth.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = auth.sign_in_with_google().await.map(Some);
            let _ = events
                .send(CoreEvent::Auth {
                    generation,
                    purpose: AuthPurpose::GoogleSignIn,
                    email: String::new(),
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_sign_up(&mut self, email: String, password: String) {
        let Some(auth) = self.auth.clone() else {
            return;
        };
        self.pending_email = Some(email.clone());
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = auth.sign_up(&email, &password).await.map(Some);
            let _ = events
                .send(CoreEvent::Auth {
                    generation,
                    purpose: AuthPurpose::SignUp,
                    email,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_reset_password(&mut self, email: String) {
        let Some(auth) = self.auth.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = auth.send_password_reset(&email).await;
            let _ = events
                .send(CoreEvent::Auth {
                    generation,
                    purpose: AuthPurpose::ResetPassword,
                    email,
                    result: result.map(|()| None),
                })
                .await;
        });
    }

    /// Finish first-time setup by requesting a session with the chosen username.
    pub(crate) fn cloud_submit_username(&mut self, username: String) {
        let email = match &self.state.auth {
            AuthView::NeedsUsername { email, .. } => Some(email.clone()),
            _ => None,
        };
        self.begin_session(SessionPurpose::SubmitUsername, Some(username), email);
    }

    /// Start `POST /v1/session` (registering/refreshing the device) and report back.
    pub(crate) fn begin_session(
        &mut self,
        purpose: SessionPurpose,
        username: Option<String>,
        email: Option<String>,
    ) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let key = match self.ensure_device_key() {
            Ok(key) => key,
            Err(err) => {
                self.session_failure(purpose, email, err);
                return;
            }
        };
        let device_id = match self.ensure_device_id(&key) {
            Ok(id) => id,
            Err(err) => {
                self.session_failure(purpose, email, err);
                return;
            }
        };
        let name = normalize_device_name(&self.config.device_name)
            .unwrap_or_else(|_| "BlakeVoiceX Client".to_owned());
        let request = SessionRequest {
            device: DeviceRegistration {
                device_id: Some(device_id),
                public_key: key.public_key_base64(),
                name,
            },
            username,
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.session(&request).await;
            let _ = events
                .send(CoreEvent::Session {
                    generation,
                    purpose,
                    email,
                    result,
                })
                .await;
        });
    }

    /// Surface a local failure that prevented the session request from being sent.
    fn session_failure(&mut self, purpose: SessionPurpose, email: Option<String>, err: CoreError) {
        let message = err.user_message();
        match purpose {
            SessionPurpose::SubmitUsername => {
                self.state.auth = AuthView::NeedsUsername {
                    email: email.unwrap_or_default(),
                    busy: false,
                    error: Some(message),
                };
            }
            _ => {
                self.state.auth = signed_out(Some(message), None);
            }
        }
        self.publish();
    }

    // ---- workspace start (gateway + outbox resume) --------------------------

    /// Called at the end of [`Core::enter_workspace`] for cloud sessions.
    pub(crate) async fn cloud_after_enter(&mut self) {
        let Some(user_id) = self.me_id() else {
            return;
        };
        // Resume sequence numbers from the cache so the gateway can replay missed events.
        let key = cache::last_seq_key(&user_id);
        let seq = match self.db_exec(move |conn| cache::meta_get(conn, &key)).await {
            Ok(Some(raw)) => raw.parse::<u64>().unwrap_or(0),
            _ => 0,
        };
        self.last_seq = Arc::new(std::sync::atomic::AtomicU64::new(seq));
        self.gateway_phase = GatewayPhase::Connecting;
        self.gateway_detail = None;
        self.spawn_gateway();
        self.cloud_fetch_friends();
        // Retry anything left in the outbox from a previous run.
        let _ = self.retry_outbox().await;
        self.publish();
    }

    /// Start (or restart) the gateway task for the current generation.
    pub(crate) fn spawn_gateway(&mut self) {
        if let Some(task) = self.gateway_task.take() {
            task.abort();
        }
        let (Some(auth), Some(rest)) = (self.auth.clone(), self.rest.clone()) else {
            return;
        };
        let Some(device_id) = self.device_id.clone() else {
            return;
        };
        let kick = Arc::new(tokio::sync::Notify::new());
        self.gateway_kick = Some(kick.clone());
        let ctx = GatewayContext {
            generation: self.generation,
            server_url: rest.base_url().to_owned(),
            device_id: device_id.as_str().to_owned(),
            auth,
            last_seq: self.last_seq.clone(),
            events: self.events.clone(),
            kick,
            heartbeat_secs: GATEWAY_HEARTBEAT_INTERVAL_SECS,
            max_missed: GATEWAY_MAX_MISSED_HEARTBEATS,
        };
        self.gateway_task = Some(tokio::spawn(crate::transport::run_gateway(ctx)));
    }

    /// Ask the gateway task to reconnect immediately (if it is running).
    pub(crate) fn kick_gateway(&self) {
        if let Some(kick) = &self.gateway_kick {
            kick.notify_one();
        }
    }

    // ---- transport switching ------------------------------------------------

    /// React to a backup/cloud switch decision.
    pub(crate) async fn after_switch(&mut self, outcome: SwitchOutcome) {
        match outcome {
            SwitchOutcome::Unchanged => {}
            SwitchOutcome::SwitchedToBackup {
                reason,
                detail,
                until,
            } => {
                tracing::info!(?reason, ?until, detail = ?detail, "switched to backup transport");
                if !self.is_demo() {
                    if let Some(detail) = detail {
                        self.toast(ToastLevel::Warning, detail);
                    }
                }
            }
            SwitchOutcome::SwitchedToCloud {
                reason,
                upload_backlog,
            } => {
                tracing::info!(?reason, upload_backlog, "cloud transport restored");
                if upload_backlog && !self.is_demo() {
                    self.start_sync_upload().await;
                    self.kick_outbox_now().await;
                }
            }
        }
    }

    /// Apply a transport-mode instruction from the gateway or a REST response.
    pub(crate) async fn handle_transport_mode(&mut self, mode: TransportMode) {
        if mode.service == ServiceKind::Voice {
            self.voice_transport = mode;
            self.publish();
            return;
        }
        let was_backup = self.backup.is_backup();
        let outcome = self.backup.apply_server_mode(&mode);
        self.after_switch(outcome).await;
        if was_backup && !self.backup.is_backup() {
            self.kick_gateway();
            self.publish();
        } else if mode.path == TransportPath::Cloud {
            self.kick_gateway();
        }
    }

    /// Apply the transport modes listed in a snapshot (e.g. on Ready).
    pub(crate) async fn apply_transport_modes(&mut self, modes: &[TransportMode]) {
        for mode in modes {
            match mode.service {
                ServiceKind::Voice => self.voice_transport = mode.clone(),
                ServiceKind::Text => {
                    let outcome = self.backup.apply_server_mode(mode);
                    self.after_switch(outcome).await;
                }
            }
        }
    }

    // ---- P2P backlog upload -------------------------------------------------

    /// Drain signed P2P messages in batches and upload them with `POST /v1/sync`.
    pub(crate) async fn start_sync_upload(&mut self) {
        if self.sync_inflight || self.is_demo() {
            return;
        }
        let batch = self.backup_engine.drain_for_sync(MAX_SYNC_BATCH);
        if batch.is_empty() {
            return;
        }
        let Some(rest) = self.rest.clone() else {
            self.backup_engine.requeue(batch);
            return;
        };
        self.sync_inflight = true;
        let generation = self.generation;
        let events = self.events.clone();
        let request = SyncRequest {
            messages: batch.clone(),
        };
        tokio::spawn(async move {
            let result = rest.sync(&request).await;
            let _ = events
                .send(CoreEvent::Synced {
                    generation,
                    batch,
                    result,
                })
                .await;
        });
        self.publish();
    }

    // ---- message pages ------------------------------------------------------

    /// Fetch one page of messages for `channel_id` (`older = true` prepends older history).
    pub(crate) fn cloud_fetch_page(
        &mut self,
        channel_id: ChannelId,
        before: Option<MessageId>,
        older: bool,
    ) {
        if self.is_demo() {
            return;
        }
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest
                .messages(&channel_id, before.as_ref(), DEFAULT_MESSAGE_PAGE)
                .await;
            let _ = events
                .send(CoreEvent::Messages {
                    generation,
                    channel_id,
                    older,
                    result,
                })
                .await;
        });
    }

    /// Tell the server the active channel was read up to `last_read` (if it moved).
    pub(crate) fn cloud_mark_read_remote(&mut self, channel_id: ChannelId) {
        let Some(last_id) = self
            .state
            .messages
            .iter()
            .rev()
            .find(|m| !matches!(m.delivery, DeliveryState::Failed(_)))
            .map(|m| m.message.id.clone())
        else {
            return;
        };
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest
                .mark_read(
                    &channel_id,
                    &MarkReadRequest {
                        message_id: last_id,
                    },
                )
                .await;
            let _ = events
                .send(CoreEvent::MarkRead {
                    generation,
                    channel_id,
                    result,
                })
                .await;
        });
    }

    /// Fire-and-forget typing notice (server throttles/expires it).
    pub(crate) fn cloud_send_typing(&mut self, channel_id: ChannelId) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        tokio::spawn(async move {
            if let Err(err) = rest.typing(&channel_id).await {
                tracing::debug!(error = %err, "typing notice failed");
            }
        });
    }

    /// Refresh session snapshot + active channel history.
    pub(crate) fn cloud_refresh(&mut self) {
        if self.is_demo() {
            return;
        }
        self.loading_older = false;
        self.begin_session(SessionPurpose::Refresh, None, None);
        self.cloud_fetch_friends();
    }

    // ---- message mutations --------------------------------------------------

    pub(crate) fn cloud_spawn_send(
        &mut self,
        channel_id: ChannelId,
        message_id: MessageId,
        payload: CreateMessageRequest,
    ) {
        if self.inflight.contains(&message_id) {
            return;
        }
        let Some(rest) = self.rest.clone() else {
            return;
        };
        self.inflight.insert(message_id.clone());
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.send_message(&channel_id, &payload).await;
            let _ = events
                .send(CoreEvent::Send {
                    generation,
                    channel_id,
                    message_id,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_edit_message(&mut self, message_id: MessageId, text: String) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest
                .edit_message(&message_id, &EditMessageRequest { text })
                .await;
            let _ = events
                .send(CoreEvent::Edit {
                    generation,
                    message_id,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_delete_message(&mut self, message_id: MessageId) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.delete_message(&message_id).await;
            let _ = events
                .send(CoreEvent::Delete {
                    generation,
                    message_id,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_toggle_reaction(
        &mut self,
        message_id: MessageId,
        emoji: String,
        remove: bool,
    ) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = if remove {
                rest.remove_reaction(&message_id, &emoji).await
            } else {
                rest.add_reaction(&message_id, &ReactionRequest { emoji })
                    .await
            };
            let _ = events
                .send(CoreEvent::Reaction {
                    generation,
                    message_id,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_kick_member(
        &mut self,
        space_id: blakevoicex_protocol::SpaceId,
        user_id: blakevoicex_protocol::UserId,
    ) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.kick_member(&space_id, &user_id).await;
            let _ = events
                .send(CoreEvent::MemberKicked {
                    generation,
                    space_id,
                    user_id,
                    result,
                })
                .await;
        });
    }

    // ---- friends & blocks -------------------------------------------------

    pub(crate) fn cloud_fetch_friends(&mut self) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.friends().await;
            let _ = events
                .send(CoreEvent::FriendsLoaded { generation, result })
                .await;
        });
    }

    pub(crate) fn cloud_add_friend(&mut self, username: String) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest
                .add_friend(&blakevoicex_protocol::AddFriendRequest { username })
                .await;
            let _ = events
                .send(CoreEvent::FriendAdded { generation, result })
                .await;
        });
    }

    pub(crate) fn cloud_remove_friend(&mut self, user_id: blakevoicex_protocol::UserId) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.remove_friend(&user_id).await;
            let _ = events
                .send(CoreEvent::FriendRemoved {
                    generation,
                    user_id,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_block_user(&mut self, user_id: blakevoicex_protocol::UserId) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest
                .block_user(&blakevoicex_protocol::BlockUserRequest {
                    user_id: user_id.clone(),
                })
                .await;
            let _ = events
                .send(CoreEvent::UserBlocked {
                    generation,
                    user_id,
                    result,
                })
                .await;
        });
    }

    pub(crate) fn cloud_unblock_user(&mut self, user_id: blakevoicex_protocol::UserId) {
        let Some(rest) = self.rest.clone() else {
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        tokio::spawn(async move {
            let result = rest.unblock_user(&user_id).await;
            let _ = events
                .send(CoreEvent::UserUnblocked {
                    generation,
                    user_id,
                    result,
                })
                .await;
        });
    }
}

/// Convenience alias so the actor can refer to the auth type without importing it twice.
pub(crate) type CloudAuth = FirebaseAuth;
/// Convenience alias for cloud-mode session results.
pub(crate) type CloudSession = SessionResponse;
/// Convenience alias for message page results.
pub(crate) type CloudPage = blakevoicex_protocol::MessagePage;
/// Convenience alias for outbox rows handled by the actor.
pub(crate) type CloudOutboxRow = cache::OutboxRow;
/// Convenience alias for cached messages handled by the actor.
pub(crate) type CloudStoredMessage = cache::StoredMessage;

//! Client runtime: [`ClientHandle`], the single-owner actor loop and its background events.
//!
//! The actor owns every piece of mutable state. UI commands arrive on a bounded mpsc channel;
//! background tasks (auth, REST, gateway, demo timers) report back as [`CoreEvent`]s tagged
//! with the session generation, so anything produced before a sign-out is discarded. After
//! every change the actor projects a fresh [`UiState`] and publishes it over a `watch` channel
//! (conflated by design: the UI always sees the latest state).

use crate::actions::VoiceFlag;
use crate::auth::FirebaseAuth;
use crate::cache::{self, DbHandle, OutboxRow, StoredMessage};
use crate::commands::Command;
use crate::config::{ClientConfig, ClientMode};
use crate::demo;
use crate::error::CoreError;
use crate::p2p::{BackupEngine, BackupSwitch, DeviceKey};
use crate::rest::RestClient;
use crate::secrets::SecretStore;
use crate::state::{AuthView, InviteView, ToastLevel, ToastView, UiState};
use crate::util::now_ms;
use crate::voice::VoiceSession;
use blakevoicex_protocol::{
    normalize_message_text, normalize_username, validate_emoji, AttachmentId, Channel, ChannelId,
    ChannelKind, DeviceId, GatewayFrame, Invite, JoinSpaceResponse, Message, MessageId,
    MessagePage, Permissions, ReadState, SessionResponse, Snapshot, SpaceId, TransportMode, User,
    UserId, VoiceTokenResponse, CLIENT_MEMORY_WINDOW, DEFAULT_MESSAGE_PAGE,
    MAX_ATTACHMENTS_PER_MESSAGE, MAX_FILE_BYTES,
};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch, Notify};

/// Capacity of the UI -> core command channel.
pub const COMMAND_CHANNEL_CAPACITY: usize = 256;
/// Capacity of the background -> core event channel.
pub(crate) const EVENT_CHANNEL_CAPACITY: usize = 1024;

/// Handle to a running client core.
///
/// `ClientHandle` is cheap to keep around: commands go through a bounded channel, state is
/// read from the latest [`UiState`] snapshot. Dropping the handle (or calling [`shutdown`])
/// stops the actor, the gateway socket and the database thread.
///
/// [`shutdown`]: ClientHandle::shutdown
pub struct ClientHandle {
    cmd_tx: mpsc::Sender<Command>,
    state_rx: watch::Receiver<Arc<UiState>>,
    voice_creds_rx: watch::Receiver<Option<crate::voice::VoiceCredentials>>,
    shutdown_tx: watch::Sender<bool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl std::fmt::Debug for ClientHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientHandle")
            .field("command_queue_capacity", &self.cmd_tx.capacity())
            .finish_non_exhaustive()
    }
}

impl ClientHandle {
    /// Start the client core in a dedicated thread with a 2-worker-thread Tokio runtime.
    ///
    /// Returns as soon as the runtime, cache database and startup session check are ready.
    pub fn spawn(config: ClientConfig, secrets: Arc<dyn SecretStore>) -> Result<Self, CoreError> {
        validate_config(&config)?;
        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>(COMMAND_CHANNEL_CAPACITY);
        let (events_tx, events_rx) = mpsc::channel::<CoreEvent>(EVENT_CHANNEL_CAPACITY);
        let (state_tx, state_rx) = watch::channel::<Arc<UiState>>(Arc::new(UiState::default()));
        let (voice_creds_tx, voice_creds_rx) =
            watch::channel::<Option<crate::voice::VoiceCredentials>>(None);
        let (shutdown_tx, shutdown_rx) = watch::channel::<bool>(false);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), CoreError>>();
        let thread_name = "bvx-core".to_owned();

        let thread = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .thread_name("bvx-worker")
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        let _ = ready_tx.send(Err(CoreError::Config(format!(
                            "could not start the client runtime: {err}"
                        ))));
                        return;
                    }
                };
                runtime.block_on(async move {
                    match Core::start(config, secrets, state_tx, voice_creds_tx, events_tx).await {
                        Ok(core) => {
                            let _ = ready_tx.send(Ok(()));
                            core.run(cmd_rx, events_rx, shutdown_rx).await;
                        }
                        Err(err) => {
                            let _ = ready_tx.send(Err(err));
                        }
                    }
                });
            })
            .map_err(|err| {
                CoreError::Config(format!("could not spawn the client thread: {err}"))
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                cmd_tx,
                state_rx,
                voice_creds_rx,
                shutdown_tx,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(CoreError::Config(
                    "client thread stopped before it finished starting".to_owned(),
                ))
            }
        }
    }

    /// Queue a command without blocking. Returns [`CoreError::Busy`] when the bounded command
    /// queue is full and [`CoreError::Shutdown`] when the core has stopped.
    pub fn send(&self, command: Command) -> Result<(), CoreError> {
        match self.cmd_tx.try_send(command) {
            Ok(()) => Ok(()),
            Err(mpsc::error::TrySendError::Full(_)) => Err(CoreError::Busy),
            Err(mpsc::error::TrySendError::Closed(_)) => Err(CoreError::Shutdown),
        }
    }

    /// The latest coalesced UI state.
    pub fn state(&self) -> Arc<UiState> {
        self.state_rx.borrow().clone()
    }

    /// Subscribe to state changes. The receiver always observes the latest value; use
    /// `changed().await` to wait for the next update.
    pub fn subscribe(&self) -> watch::Receiver<Arc<UiState>> {
        self.state_rx.clone()
    }

    /// Current in-memory LiveKit voice credentials (`None` when disconnected or in demo mode).
    pub fn voice_credentials(&self) -> Option<crate::voice::VoiceCredentials> {
        self.voice_creds_rx.borrow().clone()
    }

    /// Subscribe to LiveKit voice credential updates (in-memory only, never persisted).
    pub fn subscribe_voice_credentials(
        &self,
    ) -> watch::Receiver<Option<crate::voice::VoiceCredentials>> {
        self.voice_creds_rx.clone()
    }

    /// Stop the runtime and wait for its threads to finish.
    pub fn shutdown(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ClientHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        // Joining in Drop could block a UI thread; `shutdown()` is the explicit join point.
        let _ = self.thread.take();
    }
}

fn validate_config(config: &ClientConfig) -> Result<(), CoreError> {
    if config.cache_dir.as_os_str().is_empty() {
        return Err(CoreError::Config("cache_dir must not be empty".to_owned()));
    }
    if let ClientMode::Cloud(cloud) = &config.mode {
        if cloud.server_url.trim().is_empty() {
            return Err(CoreError::Config("server_url must not be empty".to_owned()));
        }
        if cloud.firebase_api_key.trim().is_empty() {
            return Err(CoreError::Config(
                "firebase_api_key must not be empty".to_owned(),
            ));
        }
        if cloud.firebase_identity_base_url.trim().is_empty()
            || cloud.firebase_securetoken_base_url.trim().is_empty()
        {
            return Err(CoreError::Config(
                "Firebase endpoint base URLs must not be empty".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Which Firebase action produced an auth result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthPurpose {
    /// `SignIn` from the auth screen.
    SignIn,
    /// Desktop Google OAuth 2.0 PKCE loopback -> Firebase `signInWithIdp`.
    GoogleSignIn,
    /// `SignUp` from the auth screen.
    SignUp,
    /// Password reset email.
    ResetPassword,
    /// Startup refresh-token restore.
    Restore,
}

/// What a `POST /v1/session` call was for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionPurpose {
    /// Session right after sign-in or sign-up.
    SignIn,
    /// Session after choosing a username.
    SubmitUsername,
    /// Startup restore from a stored refresh token.
    Restore,
    /// `Refresh` command / `ResyncRequired`.
    Refresh,
}

/// Coarse gateway socket state for the connection pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GatewayPhase {
    /// Not connected; no gateway task is running.
    Disconnected,
    /// First connection attempt in progress.
    Connecting,
    /// Socket is open and delivering events.
    Online,
    /// Socket dropped; the gateway task is reconnecting with backoff.
    Reconnecting,
}

/// Background results delivered to the actor. Every variant carries the session generation;
/// events from an older generation are ignored.
pub(crate) enum CoreEvent {
    /// A decoded gateway frame.
    GatewayFrame {
        generation: u64,
        frame: GatewayFrame,
    },
    /// The gateway WebSocket handshake succeeded.
    GatewayConnected { generation: u64 },
    /// The gateway socket closed or failed to connect.
    GatewayDisconnected { generation: u64, reason: String },
    /// Firebase auth call finished (`Ok(None)` for password-reset mails).
    Auth {
        generation: u64,
        purpose: AuthPurpose,
        email: String,
        result: Result<Option<crate::auth::FirebaseTokens>, CoreError>,
    },
    /// `POST /v1/session` finished.
    Session {
        generation: u64,
        purpose: SessionPurpose,
        email: Option<String>,
        result: Result<SessionResponse, CoreError>,
    },
    /// A message page was fetched.
    Messages {
        generation: u64,
        channel_id: ChannelId,
        older: bool,
        result: Result<MessagePage, CoreError>,
    },
    /// An outbox message was sent.
    Send {
        generation: u64,
        channel_id: ChannelId,
        message_id: MessageId,
        result: Result<Message, CoreError>,
    },
    /// An edit finished.
    Edit {
        generation: u64,
        message_id: MessageId,
        result: Result<Message, CoreError>,
    },
    /// A delete finished.
    Delete {
        generation: u64,
        message_id: MessageId,
        result: Result<(), CoreError>,
    },
    /// A reaction toggle finished.
    Reaction {
        generation: u64,
        message_id: MessageId,
        result: Result<Message, CoreError>,
    },
    /// A read-state update finished.
    MarkRead {
        generation: u64,
        channel_id: ChannelId,
        result: Result<ReadState, CoreError>,
    },
    /// A space was created.
    SpaceCreated {
        generation: u64,
        result: Result<blakevoicex_protocol::CreateSpaceResponse, CoreError>,
    },
    /// A channel was created.
    ChannelCreated {
        generation: u64,
        result: Result<Channel, CoreError>,
    },
    /// An invite was created.
    InviteCreated {
        generation: u64,
        result: Result<Invite, CoreError>,
    },
    /// A space was joined.
    SpaceJoined {
        generation: u64,
        result: Result<JoinSpaceResponse, CoreError>,
    },
    /// A DM channel was created or opened.
    DmCreated {
        generation: u64,
        user_id: UserId,
        result: Result<Channel, CoreError>,
    },
    /// A member was kicked from a space.
    MemberKicked {
        generation: u64,
        space_id: SpaceId,
        user_id: UserId,
        result: Result<(), CoreError>,
    },
    /// Friends & blocks fetched from `/v1/friends`.
    FriendsLoaded {
        generation: u64,
        result: Result<blakevoicex_protocol::FriendsResponse, CoreError>,
    },
    /// Friend added via `POST /v1/friends`.
    FriendAdded {
        generation: u64,
        result: Result<blakevoicex_protocol::FriendsResponse, CoreError>,
    },
    /// Friend removed via `DELETE /v1/friends/{user_id}`.
    FriendRemoved {
        generation: u64,
        user_id: UserId,
        result: Result<(), CoreError>,
    },
    /// User blocked via `POST /v1/blocks`.
    UserBlocked {
        generation: u64,
        user_id: UserId,
        result: Result<(), CoreError>,
    },
    /// User unblocked via `DELETE /v1/blocks/{user_id}`.
    UserUnblocked {
        generation: u64,
        user_id: UserId,
        result: Result<(), CoreError>,
    },
    /// File upload finished.
    Uploaded {
        generation: u64,
        channel_id: ChannelId,
        name: String,
        content_type: String,
        local_path: String,
        size: u64,
        result: Result<blakevoicex_protocol::Attachment, CoreError>,
    },
    /// File download finished.
    Downloaded {
        generation: u64,
        attachment_id: AttachmentId,
        result: Result<String, CoreError>,
    },
    /// LiveKit token acquired.
    VoiceJoined {
        generation: u64,
        channel_id: ChannelId,
        result: Result<VoiceTokenResponse, CoreError>,
    },
    /// Voice self-state patch finished.
    VoiceUpdated {
        generation: u64,
        result: Result<(), CoreError>,
    },
    /// P2P sync upload finished.
    Synced {
        generation: u64,
        batch: Vec<Message>,
        result: Result<blakevoicex_protocol::SyncResponse, CoreError>,
    },
    /// Demo: confirm a pending local message.
    DemoConfirm {
        generation: u64,
        channel_id: ChannelId,
        message_id: MessageId,
    },
    /// Demo: a member finished typing and posts a reply.
    DemoReply {
        generation: u64,
        channel_id: ChannelId,
        message_id: MessageId,
        responder: UserId,
        text: String,
        reaction_emoji: Option<String>,
    },
    /// Demo: a member reacts to your message.
    DemoReaction {
        generation: u64,
        channel_id: ChannelId,
        message_id: MessageId,
        emoji: String,
        user_id: UserId,
    },
    /// A typing indicator expired.
    TypingExpired {
        generation: u64,
        channel_id: ChannelId,
        user_id: UserId,
    },
    /// Periodic outbox retry tick.
    OutboxTick { generation: u64 },
}

/// One pending attachment attached to the next outgoing message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingAttachment {
    pub(crate) id: AttachmentId,
    pub(crate) name: String,
    pub(crate) size: u64,
    pub(crate) content_type: String,
    pub(crate) local_path: String,
}

/// One active typing indicator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TypingEntry {
    pub(crate) user_id: UserId,
    pub(crate) expires_at: i64,
}

/// Mutable in-memory state owned by the actor (everything the UI can observe lives here).
pub(crate) struct CoreState {
    pub(crate) auth: AuthView,
    pub(crate) snapshot: Option<Snapshot>,
    pub(crate) active_space: Option<SpaceId>,
    pub(crate) active_channel: Option<ChannelId>,
    pub(crate) messages: Vec<StoredMessage>,
    pub(crate) has_more: bool,
    pub(crate) unread: HashMap<ChannelId, u32>,
    pub(crate) typing: Vec<TypingEntry>,
    pub(crate) voice: VoiceSession,
    pub(crate) pending_attachments: Vec<PendingAttachment>,
    pub(crate) toast: Option<ToastView>,
    pub(crate) toast_counter: u64,
    pub(crate) invite: Option<InviteView>,
    pub(crate) dm_partners: HashMap<ChannelId, UserId>,
    pub(crate) local_paths: HashMap<AttachmentId, String>,
    pub(crate) friends: Vec<blakevoicex_protocol::FriendEntry>,
    pub(crate) blocks: Vec<blakevoicex_protocol::BlockEntry>,
    pub(crate) friend_presence: HashMap<UserId, blakevoicex_protocol::PresenceStatus>,
}

impl Default for CoreState {
    fn default() -> Self {
        Self {
            auth: AuthView::Restoring,
            snapshot: None,
            active_space: None,
            active_channel: None,
            messages: Vec::new(),
            has_more: false,
            unread: HashMap::new(),
            typing: Vec::new(),
            voice: VoiceSession::default(),
            pending_attachments: Vec::new(),
            toast: None,
            toast_counter: 0,
            invite: None,
            dm_partners: HashMap::new(),
            local_paths: HashMap::new(),
            friends: Vec::new(),
            blocks: Vec::new(),
            friend_presence: HashMap::new(),
        }
    }
}

/// The single-owner actor.
pub(crate) struct Core {
    pub(crate) config: ClientConfig,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) db: Option<DbHandle>,
    pub(crate) db_thread: Option<std::thread::JoinHandle<()>>,
    pub(crate) http: reqwest::Client,
    pub(crate) auth: Option<Arc<FirebaseAuth>>,
    pub(crate) rest: Option<RestClient>,
    pub(crate) events: mpsc::Sender<CoreEvent>,
    pub(crate) state_tx: watch::Sender<Arc<UiState>>,
    pub(crate) voice_creds_tx: watch::Sender<Option<crate::voice::VoiceCredentials>>,
    pub(crate) generation: u64,
    pub(crate) state: CoreState,
    pub(crate) gateway_phase: GatewayPhase,
    pub(crate) gateway_detail: Option<String>,
    pub(crate) gateway_task: Option<tokio::task::JoinHandle<()>>,
    pub(crate) gateway_kick: Option<Arc<Notify>>,
    pub(crate) backup: BackupSwitch,
    pub(crate) voice_transport: TransportMode,
    pub(crate) last_seq: Arc<AtomicU64>,
    pub(crate) backup_engine: BackupEngine,
    pub(crate) device_key: Option<DeviceKey>,
    pub(crate) device_id: Option<DeviceId>,
    pub(crate) inflight: HashSet<MessageId>,
    pub(crate) sync_pending: HashSet<MessageId>,
    pub(crate) next_send_at: HashMap<MessageId, i64>,
    pub(crate) outbox_tick_scheduled: bool,
    pub(crate) sync_inflight: bool,
    pub(crate) loading_older: bool,
    pub(crate) last_typing_sent: HashMap<ChannelId, i64>,
    pub(crate) pending_email: Option<String>,
    pub(crate) last_channel_by_space: HashMap<SpaceId, ChannelId>,
    pub(crate) typing_tokens: u64,
}

impl Core {
    /// Position in the projection module (keeps projection code out of this file).
    pub(crate) fn is_demo(&self) -> bool {
        self.config.is_demo()
    }

    async fn start(
        config: ClientConfig,
        secrets: Arc<dyn SecretStore>,
        state_tx: watch::Sender<Arc<UiState>>,
        voice_creds_tx: watch::Sender<Option<crate::voice::VoiceCredentials>>,
        events: mpsc::Sender<CoreEvent>,
    ) -> Result<Self, CoreError> {
        std::fs::create_dir_all(&config.cache_dir).map_err(|err| {
            CoreError::Cache(format!(
                "cannot create cache directory {}: {err}",
                config.cache_dir.display()
            ))
        })?;
        let (db, db_thread) = DbHandle::spawn(config.cache_dir.join("cache.sqlite"))?;
        let http = reqwest::Client::builder()
            .user_agent(concat!(
                "BlakeVoiceX-ClientCore/",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(25))
            .build()
            .map_err(|err| CoreError::Config(format!("could not build the HTTP client: {err}")))?;
        let (auth, rest) = match &config.mode {
            ClientMode::Cloud(cloud) => {
                let auth = Arc::new(FirebaseAuth::new(cloud, secrets.clone(), http.clone()));
                let rest =
                    RestClient::new(cloud.server_url.clone(), http.clone(), Some(auth.clone()));
                (Some(auth), Some(rest))
            }
            ClientMode::Demo => (None, None),
        };
        let mut core = Core {
            config,
            secrets,
            db: Some(db),
            db_thread: Some(db_thread),
            http,
            auth,
            rest,
            events,
            state_tx,
            voice_creds_tx,
            generation: 1,
            state: CoreState::default(),
            gateway_phase: GatewayPhase::Disconnected,
            gateway_detail: None,
            gateway_task: None,
            gateway_kick: None,
            backup: BackupSwitch::new(),
            voice_transport: TransportMode::cloud(blakevoicex_protocol::ServiceKind::Voice),
            last_seq: Arc::new(AtomicU64::new(0)),
            backup_engine: BackupEngine::new(Vec::new()),
            device_key: None,
            device_id: None,
            inflight: HashSet::new(),
            sync_pending: HashSet::new(),
            next_send_at: HashMap::new(),
            outbox_tick_scheduled: false,
            sync_inflight: false,
            loading_older: false,
            last_typing_sent: HashMap::new(),
            pending_email: None,
            last_channel_by_space: HashMap::new(),
            typing_tokens: 0,
        };
        core.publish();
        core.restore_on_startup().await;
        Ok(core)
    }

    /// Startup session restore (never blocks the UI thread).
    async fn restore_on_startup(&mut self) {
        if self.is_demo() {
            self.state.auth = signed_out(None, None);
            self.publish();
            return;
        }
        let stored = match &self.auth {
            Some(auth) => auth.stored_refresh_token(),
            None => Ok(None),
        };
        match stored {
            Ok(Some(token)) if !token.trim().is_empty() => {
                // Stay in `Restoring` while the refresh + session calls run.
                self.publish();
                let Some(auth) = self.auth.clone() else {
                    self.state.auth = signed_out(None, None);
                    self.publish();
                    return;
                };
                let events = self.events.clone();
                let generation = self.generation;
                tokio::spawn(async move {
                    let result = auth.refresh_with(&token).await.map(Some);
                    let email = auth.known_email().unwrap_or_default();
                    let _ = events
                        .send(CoreEvent::Auth {
                            generation,
                            purpose: AuthPurpose::Restore,
                            email,
                            result,
                        })
                        .await;
                });
            }
            Ok(_) => {
                self.state.auth = signed_out(None, None);
                self.publish();
            }
            Err(err) => {
                self.state.auth = signed_out(Some(err.user_message()), None);
                self.publish();
            }
        }
    }

    /// Main actor loop: commands and background events until shutdown.
    async fn run(
        mut self,
        mut cmd_rx: mpsc::Receiver<Command>,
        mut events_rx: mpsc::Receiver<CoreEvent>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) {
        loop {
            if *shutdown_rx.borrow() {
                break;
            }
            tokio::select! {
                biased;
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                command = cmd_rx.recv() => {
                    match command {
                        Some(command) => self.handle_command(command).await,
                        None => break,
                    }
                }
                event = events_rx.recv() => {
                    if let Some(event) = event {
                        self.handle_event(event).await;
                    }
                }
            }
        }
        if let Some(task) = self.gateway_task.take() {
            task.abort();
        }
        // Close the database channel and wait for its thread so file handles are released.
        self.db = None;
        if let Some(thread) = self.db_thread.take() {
            let _ = thread.join();
        }
        tracing::debug!("client core stopped");
    }

    /// Project and publish the current state.
    pub(crate) fn publish(&self) {
        let ui = self.project();
        self.state_tx.send_replace(Arc::new(ui));
    }

    /// Bump the session generation, cancelling every in-flight async result and timer.
    pub(crate) fn bump_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    // ---- toasts -----------------------------------------------------------

    pub(crate) fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.state.toast_counter = self.state.toast_counter.wrapping_add(1);
        self.state.toast = Some(ToastView {
            id: self.state.toast_counter,
            level,
            text: text.into(),
        });
    }

    pub(crate) fn toast_error(&mut self, text: impl Into<String>) {
        self.toast(ToastLevel::Error, text);
    }

    pub(crate) fn toast_success(&mut self, text: impl Into<String>) {
        self.toast(ToastLevel::Success, text);
    }

    pub(crate) fn toast_info(&mut self, text: impl Into<String>) {
        self.toast(ToastLevel::Info, text);
    }

    // ---- database helpers -------------------------------------------------

    pub(crate) async fn db_exec<F, T>(&self, job: F) -> Result<T, CoreError>
    where
        F: FnOnce(&mut rusqlite::Connection) -> Result<T, CoreError> + Send + 'static,
        T: Send + 'static,
    {
        match &self.db {
            Some(db) => db.execute(job).await,
            None => Err(CoreError::Shutdown),
        }
    }

    pub(crate) fn me(&self) -> Option<User> {
        self.state.snapshot.as_ref().map(|s| s.user.clone())
    }

    pub(crate) fn me_id(&self) -> Option<UserId> {
        self.state.snapshot.as_ref().map(|s| s.user.id.clone())
    }

    // ---- background task helpers -----------------------------------------

    /// Spawn a future that reports back through the event channel.
    pub(crate) fn spawn_event<F>(&self, future: F)
    where
        F: Future<Output = CoreEvent> + Send + 'static,
    {
        let events = self.events.clone();
        tokio::spawn(async move {
            let event = future.await;
            let _ = events.send(event).await;
        });
    }

    /// Spawn a generation-tagged timer event.
    pub(crate) fn spawn_after(
        &self,
        delay: Duration,
        make: impl FnOnce() -> CoreEvent + Send + 'static,
    ) {
        let events = self.events.clone();
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = events.send(make()).await;
        });
    }

    // ---- active channel / snapshot helpers --------------------------------

    pub(crate) fn channel(&self, id: &ChannelId) -> Option<Channel> {
        self.state
            .snapshot
            .as_ref()
            .and_then(|s| s.channels.iter().find(|c| &c.id == id).cloned())
    }

    pub(crate) fn active_channel_record(&self) -> Option<Channel> {
        let id = self.state.active_channel.clone()?;
        self.channel(&id)
    }

    /// Streaming/voice helpers -------------------------------------------------

    pub(crate) fn add_unread(&mut self, channel_id: &ChannelId, by: u32) {
        if by == 0 {
            return;
        }
        let entry = self.state.unread.entry(channel_id.clone()).or_insert(0);
        *entry = entry.saturating_add(by);
    }

    pub(crate) fn clear_unread(&mut self, channel_id: &ChannelId) {
        self.state.unread.insert(channel_id.clone(), 0);
    }

    // ---- command dispatch --------------------------------------------------

    async fn handle_command(&mut self, command: Command) {
        tracing::debug!(command = command.name(), "command");
        match command {
            Command::SignIn { email, password } => self.cmd_sign_in(email, password).await,
            Command::SignInWithGoogle => self.cmd_sign_in_google().await,
            Command::SignUp { email, password } => self.cmd_sign_up(email, password).await,
            Command::SubmitUsername { username } => self.cmd_submit_username(username).await,
            Command::ResetPassword { email } => self.cmd_reset_password(email),
            Command::SignOut => self.cmd_sign_out().await,
            Command::DismissToast => {
                self.state.toast = None;
                self.publish();
            }
            Command::SelectSpace { space_id } => self.cmd_select_space(space_id).await,
            Command::OpenChannel { channel_id } => self.cmd_open_channel(channel_id).await,
            Command::LoadOlder => self.cmd_load_older().await,
            Command::Refresh => self.cmd_refresh().await,
            Command::SendMessage { text, reply_to } => self.cmd_send_message(text, reply_to).await,
            Command::RetryMessage { message_id } => self.cmd_retry_message(message_id).await,
            Command::EditMessage { message_id, text } => {
                self.cmd_edit_message(message_id, text).await
            }
            Command::DeleteMessage { message_id } => self.cmd_delete_message(message_id).await,
            Command::ToggleReaction { message_id, emoji } => {
                self.cmd_toggle_reaction(message_id, emoji).await
            }
            Command::NotifyTyping => self.cmd_notify_typing(),
            Command::MarkRead => self.cmd_mark_read().await,
            Command::UploadAttachment { path } => self.cmd_upload_attachment(path),
            Command::RemovePendingAttachment { attachment_id } => {
                self.state
                    .pending_attachments
                    .retain(|pending| pending.id != attachment_id);
                self.publish();
            }
            Command::DownloadAttachment { attachment_id } => {
                self.cmd_download_attachment(attachment_id).await
            }
            Command::CreateSpace { name } => self.cmd_create_space(name).await,
            Command::CreateChannel { name, kind } => self.cmd_create_channel(name, kind).await,
            Command::CreateInvite => self.cmd_create_invite().await,
            Command::ClearInvite => {
                self.state.invite = None;
                self.publish();
            }
            Command::JoinSpace { code } => self.cmd_join_space(code).await,
            Command::CreateDm { user_id } => self.cmd_create_dm(user_id).await,
            Command::KickMember { user_id } => self.cmd_kick_member(user_id).await,
            Command::AddFriend { username } => self.cmd_add_friend(username).await,
            Command::RemoveFriend { user_id } => self.cmd_remove_friend(user_id).await,
            Command::BlockUser { user_id } => self.cmd_block_user(user_id).await,
            Command::UnblockUser { user_id } => self.cmd_unblock_user(user_id).await,
            Command::SetPresence { status } => self.cmd_set_presence(status).await,
            Command::JoinVoice { channel_id } => self.cmd_join_voice(channel_id).await,
            Command::LeaveVoice => self.cmd_leave_voice().await,
            Command::SetMuted { muted } => self.cmd_voice_flag(VoiceFlag::Muted(muted)).await,
            Command::SetDeafened { deafened } => {
                self.cmd_voice_flag(VoiceFlag::Deafened(deafened)).await
            }
            Command::SetPushToTalk { active } => {
                self.cmd_voice_flag(VoiceFlag::PushToTalk(active)).await
            }
            Command::SetScreenSharing { active } => {
                self.cmd_voice_flag(VoiceFlag::ScreenSharing(active)).await
            }
            Command::DemoSetBackup { enabled } => self.cmd_demo_set_backup(enabled),
            Command::DemoSimulateIncoming => self.cmd_demo_simulate_incoming().await,
        }
    }

    // ---- authentication ----------------------------------------------------

    pub(crate) fn set_signed_out(
        &mut self,
        busy: bool,
        error: Option<String>,
        notice: Option<String>,
    ) {
        self.state.auth = AuthView::SignedOut {
            busy,
            error,
            notice,
        };
        self.publish();
    }

    fn validate_credentials(&self, email: &str, password: &str) -> Result<String, String> {
        let email = email.trim();
        if !crate::util::is_valid_email(email) {
            return Err("Enter a valid email address.".to_owned());
        }
        if password.chars().count() < 6 {
            return Err("Password must be at least 6 characters.".to_owned());
        }
        Ok(email.to_owned())
    }

    async fn cmd_sign_in(&mut self, email: String, password: String) {
        if self.state.auth.is_signed_in() {
            return;
        }
        let email = match self.validate_credentials(&email, &password) {
            Ok(email) => email,
            Err(message) => {
                self.set_signed_out(false, Some(message), None);
                return;
            }
        };
        let previous_notice = match &self.state.auth {
            AuthView::SignedOut { notice, .. } => notice.clone(),
            _ => None,
        };
        if self.is_demo() {
            let username = crate::util::username_from_email(&email);
            self.demo_enter(&username, Some(email)).await;
            return;
        }
        self.bump_generation();
        self.set_signed_out(true, None, previous_notice);
        self.cloud_sign_in(email, password);
    }

    async fn cmd_sign_in_google(&mut self) {
        if self.state.auth.is_signed_in() {
            return;
        }
        if self.is_demo() {
            self.set_signed_out(
                false,
                Some(
                    "Cloud mode is not configured. Set BLAKEVOICEX_SERVER_URL, BLAKEVOICEX_FIREBASE_API_KEY, and BLAKEVOICEX_GOOGLE_CLIENT_ID in blakevoicex.env (or environment variables) to sign in with Google."
                        .to_owned(),
                ),
                None,
            );
            return;
        }
        if !self
            .auth
            .as_ref()
            .map(|a| a.has_google_oauth())
            .unwrap_or(false)
        {
            self.set_signed_out(
                false,
                Some(
                    "BLAKEVOICEX_GOOGLE_CLIENT_ID is not set. Add your Google OAuth Desktop Client ID to sign in."
                        .to_owned(),
                ),
                None,
            );
            return;
        }
        self.bump_generation();
        self.set_signed_out(
            true,
            None,
            Some("Complete Google sign-in in your browser…".to_owned()),
        );
        self.cloud_sign_in_google();
    }

    async fn cmd_kick_member(&mut self, user_id: UserId) {
        let Some(space_id) = self.state.active_space.clone() else {
            self.toast_error("Open a chatroom first to kick a member.");
            self.publish();
            return;
        };
        if self.me_id().as_ref() == Some(&user_id) {
            self.toast_error("You cannot kick yourself.");
            self.publish();
            return;
        }
        if self.is_demo() {
            self.toast_error("Kick requires the real Cloudflare Worker backend.");
            self.publish();
            return;
        }
        self.cloud_kick_member(space_id, user_id);
    }

    async fn cmd_add_friend(&mut self, username: String) {
        let trimmed = username.trim().trim_start_matches('@');
        if trimmed.is_empty() {
            self.toast_error("Enter a username to add.");
            self.publish();
            return;
        }
        let normalized = match normalize_username(trimmed) {
            Ok(u) => u,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        if self.is_demo() {
            self.toast_error("Friends require the real Cloudflare Worker backend.");
            self.publish();
            return;
        }
        self.cloud_add_friend(normalized);
    }

    async fn cmd_remove_friend(&mut self, user_id: UserId) {
        if self.is_demo() {
            self.toast_error("Friends require the real Cloudflare Worker backend.");
            self.publish();
            return;
        }
        self.cloud_remove_friend(user_id);
    }

    async fn cmd_block_user(&mut self, user_id: UserId) {
        if self.me_id().as_ref() == Some(&user_id) {
            self.toast_error("You cannot block yourself.");
            self.publish();
            return;
        }
        if self.is_demo() {
            self.toast_error("Blocking requires the real Cloudflare Worker backend.");
            self.publish();
            return;
        }
        self.cloud_block_user(user_id);
    }

    async fn cmd_unblock_user(&mut self, user_id: UserId) {
        if self.is_demo() {
            self.toast_error("Blocking requires the real Cloudflare Worker backend.");
            self.publish();
            return;
        }
        self.cloud_unblock_user(user_id);
    }

    async fn cmd_sign_up(&mut self, email: String, password: String) {
        if self.state.auth.is_signed_in() {
            return;
        }
        let email = match self.validate_credentials(&email, &password) {
            Ok(email) => email,
            Err(message) => {
                self.set_signed_out(false, Some(message), None);
                return;
            }
        };
        if self.is_demo() {
            self.pending_email = Some(email.clone());
            self.state.auth = AuthView::NeedsUsername {
                email,
                busy: false,
                error: None,
            };
            self.publish();
            return;
        }
        self.bump_generation();
        self.set_signed_out(true, None, None);
        self.cloud_sign_up(email, password);
    }

    async fn cmd_submit_username(&mut self, username: String) {
        let pending_email = match &self.state.auth {
            AuthView::NeedsUsername { email, .. } => email.clone(),
            _ => return,
        };
        let normalized = match normalize_username(&username) {
            Ok(value) => value,
            Err(err) => {
                self.state.auth = AuthView::NeedsUsername {
                    email: pending_email,
                    busy: false,
                    error: Some(err.to_string()),
                };
                self.publish();
                return;
            }
        };
        if self.is_demo() {
            let email = if pending_email.is_empty() {
                None
            } else {
                Some(pending_email)
            };
            self.demo_enter(&normalized, email).await;
            return;
        }
        self.state.auth = AuthView::NeedsUsername {
            email: pending_email,
            busy: true,
            error: None,
        };
        self.publish();
        self.cloud_submit_username(normalized);
    }

    fn cmd_reset_password(&mut self, email: String) {
        let email = email.trim().to_owned();
        if !crate::util::is_valid_email(&email) {
            self.set_signed_out(false, Some("Enter a valid email address.".to_owned()), None);
            return;
        }
        let notice =
            format!("If an account exists for {email}, a password reset link is on its way.");
        if self.is_demo() {
            self.set_signed_out(false, None, Some(notice));
            return;
        }
        self.set_signed_out(true, None, None);
        self.cloud_reset_password(email);
    }

    async fn cmd_sign_out(&mut self) {
        self.bump_generation();
        if let Some(task) = self.gateway_task.take() {
            task.abort();
        }
        if let Some(auth) = &self.auth {
            auth.clear_memory();
        }
        // Demo mode never writes secrets, so it must not touch the OS keychain on sign-out
        // either. Cloud mode clears the refresh token and device identity.
        if !self.is_demo() {
            for key in [
                crate::secrets::KEY_REFRESH_TOKEN,
                crate::secrets::KEY_DEVICE_ID,
                crate::secrets::KEY_DEVICE_SIGNING_KEY,
            ] {
                if let Err(err) = self.secrets.delete(key) {
                    tracing::warn!(key, error = %err, "failed to clear secret on sign-out");
                }
            }
        }
        if let Err(err) = self.db_exec(|conn| cache::clear_all(conn)).await {
            tracing::warn!(error = %err, "failed to clear cache on sign-out");
        }
        self.state = CoreState {
            auth: signed_out(None, None),
            ..CoreState::default()
        };
        let _ = self.voice_creds_tx.send(None);
        self.gateway_phase = GatewayPhase::Disconnected;
        self.gateway_detail = None;
        self.gateway_kick = None;
        self.backup = BackupSwitch::new();
        self.voice_transport = TransportMode::cloud(blakevoicex_protocol::ServiceKind::Voice);
        self.backup_engine = BackupEngine::new(Vec::new());
        self.last_seq = Arc::new(AtomicU64::new(0));
        self.device_key = None;
        self.device_id = None;
        self.inflight.clear();
        self.sync_pending.clear();
        self.next_send_at.clear();
        self.outbox_tick_scheduled = false;
        self.sync_inflight = false;
        self.loading_older = false;
        self.last_typing_sent.clear();
        self.pending_email = None;
        self.last_channel_by_space.clear();
        self.publish();
    }

    /// Demo mode: sign in locally and seed the SQLite cache.
    async fn demo_enter(&mut self, username: &str, email: Option<String>) {
        self.bump_generation();
        if let Some(task) = self.gateway_task.take() {
            task.abort();
        }
        let user = demo::demo_user(username);
        let now = now_ms();
        let seed = demo::seed_for(user.clone(), now);
        let snapshot = seed.snapshot.clone();
        let messages = seed.messages.clone();
        let dm_partners = seed.dm_partners.clone();
        let snapshot_for_db = snapshot.clone();
        let dm_partners_for_db = dm_partners.clone();
        let db_result = self
            .db_exec(move |conn| {
                cache::clear_all(conn)?;
                cache::save_snapshot(conn, &snapshot_for_db)?;
                for message in &messages {
                    cache::upsert_message(conn, message, &crate::state::DeliveryState::Sent)?;
                }
                for (channel_id, user_id) in &dm_partners_for_db {
                    cache::save_dm_partner(conn, channel_id, user_id)?;
                }
                Ok(())
            })
            .await;
        if let Err(err) = db_result {
            tracing::error!(error = %err, "failed to seed demo cache");
            self.set_signed_out(false, Some(err.user_message()), None);
            return;
        }
        // Demo mode never touches the SecretStore: the device key is ephemeral.
        self.device_key = Some(DeviceKey::generate());
        self.device_id = Some(DeviceId::new(format!("dev_{}", user.id.as_str())));
        self.state.dm_partners = dm_partners.into_iter().collect();
        if let Err(err) = self.enter_workspace(snapshot, email, false).await {
            tracing::error!(error = %err, "failed to enter demo workspace");
            self.set_signed_out(false, Some(err.user_message()), None);
        }
    }
}

pub(crate) fn signed_out(error: Option<String>, notice: Option<String>) -> AuthView {
    AuthView::SignedOut {
        busy: false,
        error,
        notice,
    }
}

impl Core {
    // ---- workspace entry & local cache loading -----------------------------

    /// Enter the signed-in workspace after a snapshot was obtained (cloud or demo).
    pub(crate) async fn enter_workspace(
        &mut self,
        snapshot: Snapshot,
        email: Option<String>,
        cloud: bool,
    ) -> Result<(), CoreError> {
        let user_id = snapshot.user.id.clone();
        self.state.snapshot = Some(snapshot.clone());
        self.state.messages.clear();
        self.state.has_more = false;
        self.state.typing.clear();
        self.state.pending_attachments.clear();
        self.state.invite = None;
        self.state.voice.leave();
        let _ = self.voice_creds_tx.send(None);
        self.state.active_space = None;
        self.state.active_channel = None;
        self.loading_older = false;
        self.inflight.clear();
        self.sync_pending.clear();
        self.next_send_at.clear();
        self.last_typing_sent.clear();
        self.outbox_tick_scheduled = false;
        self.sync_inflight = false;
        self.last_channel_by_space.clear();

        // Transport modes announced in the snapshot.
        self.backup = BackupSwitch::new();
        self.voice_transport = TransportMode::cloud(blakevoicex_protocol::ServiceKind::Voice);
        for mode in &snapshot.transport {
            match mode.service {
                blakevoicex_protocol::ServiceKind::Text => {
                    let _ = self.backup.apply_server_mode(mode);
                }
                blakevoicex_protocol::ServiceKind::Voice => {
                    self.voice_transport = mode.clone();
                }
            }
        }
        self.backup_engine = BackupEngine::new(snapshot.devices.clone());

        // DM partner mapping: persisted map + previously known + inference from names.
        let mut partners = self.state.dm_partners.clone();
        if let Ok(stored) = self.db_exec(|conn| cache::load_dm_partners(conn)).await {
            for (channel, user) in stored {
                partners
                    .entry(ChannelId::new(channel))
                    .or_insert_with(|| UserId::new(user));
            }
        }
        for channel in snapshot
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Dm)
        {
            if partners.contains_key(&channel.id) {
                continue;
            }
            let lowered = channel.name.to_ascii_lowercase();
            let inferred = snapshot.users.iter().find(|u| {
                u.id != user_id
                    && (u.username.eq_ignore_ascii_case(&lowered)
                        || u.display_name
                            .as_deref()
                            .map(|d| d.eq_ignore_ascii_case(&lowered))
                            .unwrap_or(false))
            });
            if let Some(user) = inferred {
                partners.insert(channel.id.clone(), user.id.clone());
            }
        }
        self.state.dm_partners = partners;
        let dm_partners_for_db = self.state.dm_partners.clone();
        let snapshot_for_db = snapshot.clone();
        self.db_exec(move |conn| {
            cache::save_snapshot(conn, &snapshot_for_db)?;
            for (channel_id, user_id) in &dm_partners_for_db {
                cache::save_dm_partner(conn, channel_id, user_id)?;
            }
            Ok(())
        })
        .await?;

        // Unread counts from cached messages + read states, and the last opened channel.
        let unread = self.compute_unread_counts(&snapshot).await?;
        self.state.unread = unread;

        let initial = self
            .initial_channel(&snapshot, &user_id)
            .await
            .unwrap_or(None);
        self.state.auth = AuthView::SignedIn {
            user_id: user_id.clone(),
            username: snapshot.user.username.clone(),
            email,
        };
        if let Some(channel_id) = initial {
            self.open_channel_local(&channel_id).await?;
            if cloud {
                // Show cached messages immediately, then refresh the page from the server.
                let text_like = self
                    .channel(&channel_id)
                    .map(|c| matches!(c.kind, ChannelKind::Text | ChannelKind::Dm))
                    .unwrap_or(false);
                if text_like {
                    self.cloud_fetch_page(channel_id.clone(), None, false);
                    self.cloud_mark_read_remote(channel_id.clone());
                }
            }
        } else {
            self.publish();
        }
        if cloud {
            self.cloud_after_enter().await;
        } else {
            self.gateway_phase = GatewayPhase::Online;
            self.gateway_detail = None;
            self.publish();
        }
        Ok(())
    }

    async fn compute_unread_counts(
        &self,
        snapshot: &Snapshot,
    ) -> Result<HashMap<ChannelId, u32>, CoreError> {
        let me_id = snapshot.user.id.clone();
        let channel_ids: Vec<ChannelId> = snapshot
            .channels
            .iter()
            .filter(|c| {
                matches!(c.kind, ChannelKind::Text | ChannelKind::Dm) && c.space_id.is_some()
                    || c.kind == ChannelKind::Dm
            })
            .map(|c| c.id.clone())
            .collect();
        let read_states: Vec<ReadState> = snapshot
            .read_states
            .iter()
            .filter(|r| r.user_id == me_id)
            .cloned()
            .collect();
        self.db_exec(move |conn| {
            let mut out = HashMap::new();
            for channel_id in channel_ids {
                let after = read_states
                    .iter()
                    .find(|r| r.channel_id == channel_id)
                    .map(|r| r.last_read_message_id.clone());
                let count = cache::count_unread(conn, &channel_id, after.as_ref(), &me_id)?;
                out.insert(channel_id, count);
            }
            Ok(out)
        })
        .await
    }

    async fn initial_channel(
        &self,
        snapshot: &Snapshot,
        user_id: &UserId,
    ) -> Result<Option<ChannelId>, CoreError> {
        let key = cache::last_channel_key(user_id);
        let remembered = self
            .db_exec(move |conn| cache::meta_get(conn, &key))
            .await?;
        let is_text_like = |id: &ChannelId| {
            snapshot
                .channels
                .iter()
                .find(|c| &c.id == id)
                .map(|c| matches!(c.kind, ChannelKind::Text | ChannelKind::Dm))
                .unwrap_or(false)
        };
        if let Some(raw) = remembered {
            let id = ChannelId::new(raw);
            if is_text_like(&id) {
                return Ok(Some(id));
            }
        }
        let mut spaces = snapshot.spaces.clone();
        spaces.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        for space in spaces {
            let mut channels: Vec<&Channel> = snapshot
                .channels
                .iter()
                .filter(|c| c.space_id.as_ref() == Some(&space.id) && c.kind == ChannelKind::Text)
                .collect();
            channels.sort_by(|a, b| {
                a.position
                    .cmp(&b.position)
                    .then_with(|| a.name.cmp(&b.name))
            });
            if let Some(first) = channels.first() {
                return Ok(Some(first.id.clone()));
            }
        }
        let mut dms: Vec<&Channel> = snapshot
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Dm)
            .collect();
        dms.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(dms.first().map(|c| c.id.clone()))
    }

    /// Load a channel from the local cache into the UI state (no network).
    pub(crate) async fn open_channel_local(
        &mut self,
        channel_id: &ChannelId,
    ) -> Result<(), CoreError> {
        let Some(channel) = self.channel(channel_id) else {
            return Ok(());
        };
        let previous_channel = self.state.active_channel.clone();
        if previous_channel.as_ref() != Some(channel_id) {
            self.state.pending_attachments.clear();
        }
        self.state.active_space = match channel.kind {
            ChannelKind::Dm => None,
            _ => channel.space_id.clone(),
        };
        self.state.active_channel = Some(channel_id.clone());
        self.state.messages.clear();
        self.state.has_more = false;
        self.state.typing.clear();
        self.loading_older = false;
        if let Some(space_id) = &channel.space_id {
            self.last_channel_by_space
                .insert(space_id.clone(), channel_id.clone());
        }
        let text_like = matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm);
        if text_like {
            let (messages, has_more) = self.channel_cache_load(channel_id).await?;
            self.state.messages = messages;
            self.state.has_more = has_more;
            self.clear_unread(channel_id);
        }
        if let Some(me_id) = self.me_id() {
            let key = cache::last_channel_key(&me_id);
            let value = channel_id.as_str().to_owned();
            let _ = self
                .db_exec(move |conn| cache::meta_set(conn, &key, &value))
                .await;
        }
        if text_like {
            self.mark_read_local(channel_id).await;
        }
        self.publish();
        Ok(())
    }

    pub(crate) async fn channel_cache_load(
        &self,
        channel_id: &ChannelId,
    ) -> Result<(Vec<StoredMessage>, bool), CoreError> {
        let channel = channel_id.clone();
        self.db_exec(move |conn| {
            // The UI window holds the latest page (50); older pages load on demand.
            let recent = cache::load_recent_messages(conn, &channel, DEFAULT_MESSAGE_PAGE)?;
            let has_more = match recent.first() {
                Some(first) => cache::has_older_messages(conn, &channel, &first.message.id)?,
                None => false,
            };
            Ok((recent, has_more))
        })
        .await
    }

    /// Update the local read state to the newest message in the channel and clear unread.
    pub(crate) async fn mark_read_local(&mut self, channel_id: &ChannelId) {
        self.clear_unread(channel_id);
        let Some(last_id) = self
            .state
            .messages
            .iter()
            .rev()
            .find(|stored| !matches!(stored.delivery, crate::state::DeliveryState::Failed(_)))
            .map(|stored| stored.message.id.clone())
        else {
            return;
        };
        let Some(me_id) = self.me_id() else {
            return;
        };
        let now = now_ms();
        if let Some(snapshot) = self.state.snapshot.as_mut() {
            if let Some(existing) = snapshot
                .read_states
                .iter_mut()
                .find(|r| r.channel_id == *channel_id && r.user_id == me_id)
            {
                existing.last_read_message_id = last_id.clone();
                existing.updated_at = now;
            } else {
                snapshot.read_states.push(ReadState {
                    user_id: me_id.clone(),
                    channel_id: channel_id.clone(),
                    last_read_message_id: last_id.clone(),
                    updated_at: now,
                });
            }
        }
        let read_state = ReadState {
            user_id: me_id,
            channel_id: channel_id.clone(),
            last_read_message_id: last_id,
            updated_at: now,
        };
        if let Err(err) = self
            .db_exec(move |conn| cache::save_read_state(conn, &read_state))
            .await
        {
            tracing::warn!(error = %err, "could not persist read state");
        }
    }

    /// Insert or replace a message in the active window (keeps chronological order and caps
    /// the in-memory window).
    pub(crate) fn merge_active_message(&mut self, stored: StoredMessage) {
        if let Some(existing) = self
            .state
            .messages
            .iter_mut()
            .find(|m| m.message.id == stored.message.id)
        {
            *existing = stored;
        } else {
            self.state.messages.push(stored);
            self.state
                .messages
                .sort_by(|a, b| a.message.id.cmp(&b.message.id));
        }
        while self.state.messages.len() > CLIENT_MEMORY_WINDOW {
            self.state.messages.remove(0);
            self.state.has_more = true;
        }
    }

    // ---- navigation --------------------------------------------------------

    async fn cmd_select_space(&mut self, space_id: SpaceId) {
        let Some(snapshot) = self.state.snapshot.clone() else {
            return;
        };
        if !snapshot.spaces.iter().any(|s| s.id == space_id) {
            return;
        }
        let mut channels: Vec<&Channel> = snapshot
            .channels
            .iter()
            .filter(|c| {
                c.space_id.as_ref() == Some(&space_id)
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
        let remembered = self
            .last_channel_by_space
            .get(&space_id)
            .filter(|id| channels.iter().any(|c| &&c.id == id))
            .cloned();
        let target = remembered.or_else(|| channels.first().map(|c| c.id.clone()));
        match target {
            Some(channel_id) => self.cmd_open_channel(channel_id).await,
            None => {
                self.state.active_space = Some(space_id);
                self.state.active_channel = None;
                self.state.messages.clear();
                self.state.has_more = false;
                self.state.typing.clear();
                self.publish();
            }
        }
    }

    async fn cmd_open_channel(&mut self, channel_id: ChannelId) {
        let Some(channel) = self.channel(&channel_id) else {
            return;
        };
        if let Err(err) = self.open_channel_local(&channel_id).await {
            self.toast_error(err.user_message());
            self.publish();
            return;
        }
        if matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) && !self.is_demo() {
            self.cloud_fetch_page(channel_id.clone(), None, false);
            self.cloud_mark_read_remote(channel_id);
        }
    }

    async fn cmd_load_older(&mut self) {
        let Some(channel_id) = self.state.active_channel.clone() else {
            return;
        };
        let Some(channel) = self.channel(&channel_id) else {
            return;
        };
        if !matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm)
            || !self.state.has_more
            || self.loading_older
        {
            return;
        }
        let Some(oldest) = self.state.messages.first().map(|m| m.message.id.clone()) else {
            self.state.has_more = false;
            self.publish();
            return;
        };
        if self.is_demo() {
            self.loading_older = true;
            let channel_for_db = channel_id.clone();
            let before = oldest.clone();
            let loaded = self
                .db_exec(move |conn| {
                    let rows = cache::load_messages_before(
                        conn,
                        &channel_for_db,
                        &before,
                        DEFAULT_MESSAGE_PAGE,
                    )?;
                    let has_more = match rows.first() {
                        Some(first) => {
                            cache::has_older_messages(conn, &channel_for_db, &first.message.id)?
                        }
                        None => false,
                    };
                    Ok((rows, has_more))
                })
                .await;
            self.loading_older = false;
            match loaded {
                Ok((rows, has_more)) => {
                    if self.state.active_channel.as_ref() == Some(&channel_id) {
                        let known: HashSet<MessageId> = self
                            .state
                            .messages
                            .iter()
                            .map(|m| m.message.id.clone())
                            .collect();
                        let mut fresh: Vec<StoredMessage> = rows
                            .into_iter()
                            .filter(|m| !known.contains(&m.message.id))
                            .collect();
                        fresh.extend(std::mem::take(&mut self.state.messages));
                        fresh.sort_by(|a, b| a.message.id.cmp(&b.message.id));
                        self.state.messages = fresh;
                        self.state.has_more = has_more;
                        self.publish();
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "could not load older messages");
                }
            }
            return;
        }
        self.loading_older = true;
        self.cloud_fetch_page(channel_id, Some(oldest), true);
    }

    async fn cmd_refresh(&mut self) {
        if self.is_demo() {
            if let Some(channel_id) = self.state.active_channel.clone() {
                if let Err(err) = self.open_channel_local(&channel_id).await {
                    tracing::warn!(error = %err, "demo refresh failed");
                }
            } else {
                self.publish();
            }
            return;
        }
        self.cloud_refresh();
    }

    fn cmd_notify_typing(&mut self) {
        if self.is_demo() {
            return;
        }
        let Some(channel_id) = self.state.active_channel.clone() else {
            return;
        };
        let Some(channel) = self.channel(&channel_id) else {
            return;
        };
        if !matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
            return;
        }
        let now = now_ms();
        if let Some(last) = self.last_typing_sent.get(&channel_id) {
            if now - *last < 3_000 {
                return;
            }
        }
        self.last_typing_sent.insert(channel_id.clone(), now);
        self.cloud_send_typing(channel_id);
    }

    async fn cmd_mark_read(&mut self) {
        let Some(channel_id) = self.state.active_channel.clone() else {
            return;
        };
        let Some(channel) = self.channel(&channel_id) else {
            return;
        };
        if !matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
            return;
        }
        self.mark_read_local(&channel_id).await;
        if !self.is_demo() {
            self.cloud_mark_read_remote(channel_id);
        }
        self.publish();
    }

    // ---- outgoing messages -------------------------------------------------

    async fn cmd_send_message(&mut self, text: String, reply_to: Option<MessageId>) {
        let Some(me) = self.me() else {
            return;
        };
        let Some(channel) = self.active_channel_record() else {
            self.toast_error("Open a channel before sending a message.");
            self.publish();
            return;
        };
        if !matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
            self.toast_error("You can only send messages in text channels.");
            self.publish();
            return;
        }
        if let Some(snapshot) = &self.state.snapshot {
            let permissions = self.my_permissions(snapshot);
            if !permissions.contains(Permissions::SEND) {
                self.toast_error("You don't have permission to send messages here.");
                self.publish();
                return;
            }
        }
        let text = match normalize_message_text(&text) {
            Ok(text) => text,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        let now = now_ms();
        let id = MessageId::generate();
        let pending = std::mem::take(&mut self.state.pending_attachments);
        let attachments: Vec<blakevoicex_protocol::Attachment> = pending
            .iter()
            .map(|p| blakevoicex_protocol::Attachment {
                id: p.id.clone(),
                channel_id: channel.id.clone(),
                message_id: Some(id.clone()),
                name: p.name.clone(),
                size: p.size,
                content_type: p.content_type.clone(),
                created_at: now,
            })
            .collect();
        let attachment_ids: Vec<AttachmentId> = pending.iter().map(|p| p.id.clone()).collect();
        let mut message = Message {
            id: id.clone(),
            channel_id: channel.id.clone(),
            author_id: me.id.clone(),
            text: text.clone(),
            reply_to: reply_to.clone(),
            created_at: now,
            edited_at: None,
            signature: None,
            attachments,
            reactions: Vec::new(),
        };
        if let Some(key) = &self.device_key {
            message = key.signed(message);
        } else if !self.is_demo() {
            match self.ensure_device_key() {
                Ok(key) => message = key.signed(message),
                Err(err) => tracing::warn!(error = %err, "could not sign outgoing message"),
            }
        }
        let payload = crate::sync::build_create_request(&message, attachment_ids);

        let db_message = message.clone();
        let db_payload = payload.clone();
        let db_channel = channel.id.clone();
        let persisted = self
            .db_exec(move |conn| {
                cache::upsert_message(conn, &db_message, &crate::state::DeliveryState::Pending)?;
                let row = OutboxRow {
                    id: db_message.id.clone(),
                    channel_id: db_channel,
                    payload: db_payload,
                    attempts: 0,
                    state: cache::OutboxState::Pending,
                    created_at: db_message.created_at,
                    last_error: None,
                };
                cache::outbox_insert(conn, &row)?;
                Ok(())
            })
            .await;
        let delivery = match persisted {
            Ok(()) => crate::state::DeliveryState::Pending,
            Err(err) => {
                tracing::warn!(error = %err, "could not persist outgoing message");
                self.toast_error(format!(
                    "Message kept in memory only: {}",
                    err.user_message()
                ));
                crate::state::DeliveryState::Failed(err.user_message())
            }
        };
        let delivered_ok = matches!(delivery, crate::state::DeliveryState::Pending);
        self.state.messages.push(StoredMessage {
            message: message.clone(),
            delivery,
        });
        self.state
            .messages
            .sort_by(|a, b| a.message.id.cmp(&b.message.id));
        while self.state.messages.len() > CLIENT_MEMORY_WINDOW {
            self.state.messages.remove(0);
            self.state.has_more = true;
        }
        self.publish();
        if !delivered_ok {
            return;
        }
        if self.is_demo() {
            let generation = self.generation;
            let channel_id = channel.id.clone();
            let message_id = id.clone();
            self.spawn_after(Duration::from_millis(180), move || CoreEvent::DemoConfirm {
                generation,
                channel_id,
                message_id,
            });
            return;
        }
        // Cloud: while a server-announced P2P backup is active, messages stay queued (signed)
        // and are uploaded with `/v1/sync` once cloud mode resumes.
        if self.backup.is_backup() && !self.backup.is_local_only() {
            if message.signature.is_none() {
                if let Ok(key) = self.ensure_device_key() {
                    message = key.signed(message);
                    let db_message = message.clone();
                    let _ = self
                        .db_exec(move |conn| {
                            cache::upsert_message(
                                conn,
                                &db_message,
                                &crate::state::DeliveryState::Pending,
                            )?;
                            Ok(())
                        })
                        .await;
                }
            }
            self.backup_engine.enqueue_local(message);
            self.ensure_outbox_tick();
            return;
        }
        self.cloud_spawn_send(channel.id.clone(), id, payload);
        self.ensure_outbox_tick();
    }

    async fn cmd_retry_message(&mut self, message_id: MessageId) {
        let Some(index) = self
            .state
            .messages
            .iter()
            .position(|m| m.message.id == message_id)
        else {
            return;
        };
        if !matches!(
            self.state.messages[index].delivery,
            crate::state::DeliveryState::Failed(_)
        ) {
            return;
        }
        let message = self.state.messages[index].message.clone();
        let fresh_payload = crate::sync::build_create_request(
            &message,
            message.attachments.iter().map(|a| a.id.clone()).collect(),
        );
        let id_for_db = message_id.clone();
        let channel_for_db = message.channel_id.clone();
        let created_at_for_db = message.created_at;
        let fresh_for_db = fresh_payload.clone();
        let requeued = self
            .db_exec(move |conn| {
                let requeued = cache::outbox_requeue(conn, &id_for_db)?;
                if !requeued {
                    // The outbox row may be missing (e.g. cache edited externally); recreate it.
                    let row = OutboxRow {
                        id: id_for_db.clone(),
                        channel_id: channel_for_db,
                        payload: fresh_for_db,
                        attempts: 0,
                        state: cache::OutboxState::Pending,
                        created_at: created_at_for_db,
                        last_error: None,
                    };
                    cache::outbox_insert(conn, &row)?;
                }
                cache::set_message_delivery(
                    conn,
                    &id_for_db,
                    &crate::state::DeliveryState::Pending,
                )?;
                Ok(())
            })
            .await;
        if let Err(err) = requeued {
            self.toast_error(err.user_message());
            self.publish();
            return;
        }
        self.state.messages[index].delivery = crate::state::DeliveryState::Pending;
        self.next_send_at.remove(&message_id);
        self.publish();
        if self.is_demo() {
            let generation = self.generation;
            let channel_id = message.channel_id.clone();
            self.spawn_after(Duration::from_millis(180), move || CoreEvent::DemoConfirm {
                generation,
                channel_id,
                message_id,
            });
        } else {
            self.retry_outbox().await;
            self.ensure_outbox_tick();
        }
    }

    async fn cmd_edit_message(&mut self, message_id: MessageId, text: String) {
        let Some(me) = self.me() else {
            return;
        };
        let text = match normalize_message_text(&text) {
            Ok(text) => text,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        let Some(index) = self
            .state
            .messages
            .iter()
            .position(|m| m.message.id == message_id)
        else {
            return;
        };
        if self.state.messages[index].message.author_id != me.id {
            self.toast_error("You can only edit your own messages.");
            self.publish();
            return;
        }
        let delivery = self.state.messages[index].delivery.clone();
        if matches!(delivery, crate::state::DeliveryState::Failed(_)) {
            self.toast_error("Retry or delete the failed message before editing it.");
            self.publish();
            return;
        }
        if self.is_demo() || !matches!(delivery, crate::state::DeliveryState::Sent) {
            // Local edit for demo mode and for not-yet-sent messages (outbox payload updated).
            let mut message = self.state.messages[index].message.clone();
            message.text = text;
            if matches!(delivery, crate::state::DeliveryState::Sent) {
                message.edited_at = Some(now_ms());
            }
            self.state.messages[index].message = message.clone();
            let new_delivery = delivery;
            let payload = crate::sync::build_create_request(
                &message,
                message.attachments.iter().map(|a| a.id.clone()).collect(),
            );
            let saved = self
                .db_exec(move |conn| {
                    cache::upsert_message(conn, &message, &new_delivery)?;
                    cache::outbox_update_payload(conn, &message.id, &payload)?;
                    Ok(())
                })
                .await;
            if let Err(err) = saved {
                self.toast_error(err.user_message());
            }
            self.publish();
            return;
        }
        self.cloud_edit_message(message_id, text);
    }

    async fn cmd_delete_message(&mut self, message_id: MessageId) {
        let Some(me) = self.me() else {
            return;
        };
        let Some(index) = self
            .state
            .messages
            .iter()
            .position(|m| m.message.id == message_id)
        else {
            return;
        };
        let message = self.state.messages[index].message.clone();
        let delivery = self.state.messages[index].delivery.clone();
        let is_own = message.author_id == me.id;
        let can_manage = self
            .state
            .snapshot
            .as_ref()
            .map(|s| {
                self.my_permissions(s)
                    .contains(Permissions::MANAGE_MESSAGES)
            })
            .unwrap_or(false);
        if !is_own && !can_manage {
            self.toast_error("You don't have permission to delete this message.");
            self.publish();
            return;
        }
        if self.is_demo() || !matches!(delivery, crate::state::DeliveryState::Sent) {
            self.remove_message_local(&message_id).await;
            self.publish();
            return;
        }
        self.cloud_delete_message(message_id);
    }

    /// Remove a message from memory, cache and outbox (no network).
    pub(crate) async fn remove_message_local(&mut self, message_id: &MessageId) {
        self.state.messages.retain(|m| &m.message.id != message_id);
        let id = message_id.clone();
        if let Err(err) = self
            .db_exec(move |conn| {
                cache::delete_message(conn, &id)?;
                cache::outbox_remove(conn, &id)?;
                Ok(())
            })
            .await
        {
            tracing::warn!(error = %err, "could not delete cached message");
        }
    }

    async fn cmd_toggle_reaction(&mut self, message_id: MessageId, emoji: String) {
        let Some(me) = self.me() else {
            return;
        };
        let emoji = match validate_emoji(&emoji) {
            Ok(emoji) => emoji,
            Err(err) => {
                self.toast_error(err.to_string());
                self.publish();
                return;
            }
        };
        let Some(index) = self
            .state
            .messages
            .iter()
            .position(|m| m.message.id == message_id)
        else {
            return;
        };
        if matches!(
            self.state.messages[index].delivery,
            crate::state::DeliveryState::Failed(_)
        ) {
            self.toast_error("Retry or delete the failed message before reacting to it.");
            self.publish();
            return;
        }
        let already_reacted = self.state.messages[index]
            .message
            .reactions
            .iter()
            .find(|g| g.emoji == emoji)
            .map(|g| g.users.contains(&me.id))
            .unwrap_or(false);
        if !self.is_demo() {
            if matches!(
                self.state.messages[index].delivery,
                crate::state::DeliveryState::Pending
            ) {
                self.toast_error("Wait until the message is sent before reacting.");
                self.publish();
                return;
            }
            self.cloud_toggle_reaction(message_id, emoji, already_reacted);
            return;
        }
        // Demo: apply the reaction immediately.
        {
            let stored = &mut self.state.messages[index];
            if already_reacted {
                for group in stored.message.reactions.iter_mut() {
                    if group.emoji == emoji {
                        group.users.retain(|u| u != &me.id);
                    }
                }
            } else if let Some(group) = stored
                .message
                .reactions
                .iter_mut()
                .find(|g| g.emoji == emoji)
            {
                if !group.users.contains(&me.id) {
                    group.users.push(me.id.clone());
                }
            } else {
                stored
                    .message
                    .reactions
                    .push(blakevoicex_protocol::ReactionGroup {
                        emoji: emoji.clone(),
                        users: vec![me.id.clone()],
                    });
            }
            stored.message.reactions.retain(|g| !g.users.is_empty());
        }
        let (message, delivery) = {
            let stored = &self.state.messages[index];
            (stored.message.clone(), stored.delivery.clone())
        };
        if let Err(err) = self
            .db_exec(move |conn| {
                cache::upsert_message(conn, &message, &delivery)?;
                Ok(())
            })
            .await
        {
            tracing::warn!(error = %err, "could not cache reaction");
        }
        self.publish();
    }

    // ---- attachments -------------------------------------------------------

    fn cmd_upload_attachment(&mut self, path: std::path::PathBuf) {
        let Some(channel) = self.active_channel_record() else {
            self.toast_error("Open a text channel before attaching a file.");
            self.publish();
            return;
        };
        if !matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
            self.toast_error("Attachments can only be sent to text channels.");
            self.publish();
            return;
        }
        if self.state.pending_attachments.len() >= MAX_ATTACHMENTS_PER_MESSAGE {
            self.toast_error(format!(
                "You can attach at most {MAX_ATTACHMENTS_PER_MESSAGE} files per message."
            ));
            self.publish();
            return;
        }
        let generation = self.generation;
        let events = self.events.clone();
        let demo = self.is_demo();
        let rest = self.rest.clone();
        let cache_dir = self.config.cache_dir.clone();
        let channel_id = channel.id.clone();
        tokio::spawn(async move {
            let raw_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file")
                .to_owned();
            let name = blakevoicex_protocol::sanitize_filename(&raw_name);
            let content_type = crate::util::guess_content_type(&name);
            let local_path = path.display().to_string();
            let (size, result) = upload_attachment_task(
                demo,
                rest,
                &cache_dir,
                &channel_id,
                &path,
                &name,
                &content_type,
            )
            .await;
            let _ = events
                .send(CoreEvent::Uploaded {
                    generation,
                    channel_id,
                    name,
                    content_type,
                    local_path,
                    size,
                    result,
                })
                .await;
        });
    }

    async fn cmd_download_attachment(&mut self, attachment_id: AttachmentId) {
        let attachment = self
            .state
            .messages
            .iter()
            .flat_map(|stored| stored.message.attachments.iter())
            .find(|a| a.id == attachment_id)
            .cloned();
        let Some(attachment) = attachment else {
            self.toast_error("Attachment not found in this channel.");
            self.publish();
            return;
        };
        if self.is_demo() {
            match self.state.local_paths.get(&attachment_id) {
                Some(path) if std::path::Path::new(path).is_file() => {
                    self.toast_info(format!("File is saved at {path}"));
                }
                Some(path) => {
                    let stored = path.clone();
                    let id = attachment_id.clone();
                    let _ = self
                        .db_exec(move |conn| cache::save_local_attachment(conn, &id, &stored))
                        .await;
                    self.toast_error(format!("The original file is no longer at {path}."));
                }
                None => {
                    self.toast_error("This demo attachment has no local file.");
                }
            }
            self.publish();
            return;
        }
        let Some(rest) = self.rest.clone() else {
            self.toast_error("Cloud transport is not configured.");
            self.publish();
            return;
        };
        let generation = self.generation;
        let events = self.events.clone();
        let cache_dir = self.config.cache_dir.clone();
        let name = attachment.name.clone();
        tokio::spawn(async move {
            let result = async {
                let bytes = rest.download_attachment(&attachment_id).await?;
                write_download(&cache_dir, &attachment_id, &name, &bytes).await
            }
            .await;
            let _ = events
                .send(CoreEvent::Downloaded {
                    generation,
                    attachment_id,
                    result,
                })
                .await;
        });
    }

    // ---- demo-only helpers -------------------------------------------------

    fn cmd_demo_set_backup(&mut self, enabled: bool) {
        if !self.is_demo() {
            self.toast_error("Demo backup is only available in demo mode.");
            self.publish();
            return;
        }
        if enabled {
            let outcome = self
                .backup
                .force_local_backup(true, Some(demo::demo_backup_detail()));
            tracing::debug!(?outcome, "demo backup enabled");
            self.toast_info("Demo backup path enabled.");
        } else {
            let _ = self.backup.force_local_backup(false, None);
            self.toast_info("Back to cloud path.");
        }
        self.publish();
    }

    async fn cmd_demo_simulate_incoming(&mut self) {
        if !self.is_demo() {
            self.toast_error("Simulated incoming messages are only available in demo mode.");
            self.publish();
            return;
        }
        let Some(snapshot) = self.state.snapshot.clone() else {
            return;
        };
        let Some(channel) = self.active_channel_record() else {
            self.toast_error("Open a text channel first.");
            self.publish();
            return;
        };
        if !matches!(channel.kind, ChannelKind::Text | ChannelKind::Dm) {
            self.toast_error("Open a text channel first.");
            self.publish();
            return;
        }
        let partner = self.state.dm_partners.get(&channel.id).cloned();
        let Some(responder) =
            demo::responder_for(&channel, partner.as_ref(), &snapshot.user, &snapshot.users)
        else {
            return;
        };
        let seq = self.bump_typing_seq();
        let text = demo::simulated_incoming_text(seq);
        let now = now_ms();
        let message = Message {
            id: MessageId::generate(),
            channel_id: channel.id.clone(),
            author_id: responder,
            text,
            reply_to: None,
            created_at: now,
            edited_at: None,
            signature: None,
            attachments: Vec::new(),
            reactions: Vec::new(),
        };
        let stored = StoredMessage {
            message,
            delivery: crate::state::DeliveryState::Sent,
        };
        self.merge_active_message(stored.clone());
        if let Some(channel_id) = self.state.active_channel.clone() {
            self.clear_unread(&channel_id);
        }
        self.demo_persist_message(&stored.message, &stored.delivery)
            .await;
        tracing::debug!(author = %stored.message.author_id, "simulated incoming message");
        self.publish();
    }

    pub(crate) fn bump_typing_seq(&mut self) -> u64 {
        self.typing_tokens = self.typing_tokens.wrapping_add(1);
        self.typing_tokens
    }
}

async fn upload_attachment_task(
    demo: bool,
    rest: Option<RestClient>,
    cache_dir: &std::path::Path,
    channel_id: &ChannelId,
    path: &std::path::Path,
    name: &str,
    content_type: &str,
) -> (u64, Result<blakevoicex_protocol::Attachment, CoreError>) {
    let meta = match tokio::fs::metadata(path).await {
        Ok(meta) => meta,
        Err(err) => {
            return (
                0,
                Err(CoreError::Validation(format!(
                    "Could not read the selected file: {err}"
                ))),
            )
        }
    };
    if !meta.is_file() {
        return (
            0,
            Err(CoreError::Validation(
                "Only regular files can be attached.".to_owned(),
            )),
        );
    }
    let size = meta.len();
    if size > MAX_FILE_BYTES {
        return (
            size,
            Err(CoreError::Validation(
                "File is larger than 1 MB.".to_owned(),
            )),
        );
    }
    if size == 0 {
        return (0, Err(CoreError::Validation("File is empty.".to_owned())));
    }
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(err) => {
            return (
                size,
                Err(CoreError::Validation(format!(
                    "Could not read the selected file: {err}"
                ))),
            )
        }
    };
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return (
            bytes.len() as u64,
            Err(CoreError::Validation(
                "File is larger than 1 MB.".to_owned(),
            )),
        );
    }
    if demo {
        return (
            bytes.len() as u64,
            Ok(blakevoicex_protocol::Attachment {
                id: AttachmentId::generate(),
                channel_id: channel_id.clone(),
                message_id: None,
                name: name.to_owned(),
                size: bytes.len() as u64,
                content_type: content_type.to_owned(),
                created_at: now_ms(),
            }),
        );
    }
    let Some(rest) = rest else {
        return (
            bytes.len() as u64,
            Err(CoreError::NotSupported(
                "Cloud transport is not configured.".to_owned(),
            )),
        );
    };
    let _ = cache_dir;
    let result = rest
        .upload_file(channel_id, name, content_type, bytes)
        .await;
    (size, result)
}

async fn write_download(
    cache_dir: &std::path::Path,
    attachment_id: &AttachmentId,
    name: &str,
    bytes: &[u8],
) -> Result<String, CoreError> {
    let dir = cache_dir.join("attachments");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|err| CoreError::Cache(format!("could not create attachments folder: {err}")))?;
    let file_name = format!(
        "{}_{}",
        blakevoicex_protocol::sanitize_filename(attachment_id.as_str()),
        blakevoicex_protocol::sanitize_filename(name)
    );
    let path = dir.join(file_name);
    tokio::fs::write(&path, bytes)
        .await
        .map_err(|err| CoreError::Cache(format!("could not save attachment: {err}")))?;
    Ok(path.display().to_string())
}

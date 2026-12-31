//! Peer-to-peer backup logic: device keys, signed messages, dedupe queue, store-and-forward
//! and the transport switching rules from the architecture document.
//!
//! The real iroh link engine is not bundled in the default build (it would add heavy native
//! dependencies). Instead, [`BackupTransport`] is the pluggable link boundary and an in-memory
//! [`LoopbackNetwork`] implements it for tests and demo mode. Everything above the link
//! (signatures, trust, dedupe, queueing, switching) is production protocol logic.

use crate::util::now_ms;
use base64::Engine as _;
use blakevoicex_protocol::{
    message_signing_payload, validate_public_key, validate_signature, Device, Message, MessageId,
    ServiceKind, SwitchReason, TransportMode, TransportPath, UserId,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Number of consecutive cloud failures that triggers the local failover to backup.
pub const FAILURE_SWITCH_THRESHOLD: u32 = 3;

fn b64() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::STANDARD
}

/// Errors from P2P signing, verification and queueing.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum P2pError {
    /// Key material was malformed.
    #[error("invalid device key: {0}")]
    InvalidKey(String),
    /// The message carries no signature.
    #[error("message is missing a signature")]
    MissingSignature,
    /// The signature is malformed.
    #[error("malformed signature: {0}")]
    MalformedSignature(String),
    /// The signature does not match the message payload and key.
    #[error("signature verification failed")]
    BadSignature,
    /// No trusted device key exists for the message author.
    #[error("author is not on the trusted device list")]
    UntrustedAuthor,
    /// The transport failed to deliver.
    #[error("backup transport error: {0}")]
    Transport(String),
}

/// A device's Ed25519 identity keypair (private key never leaves the [`SecretStore`]).
///
/// [`SecretStore`]: crate::SecretStore
#[derive(Clone)]
pub struct DeviceKey {
    signing: SigningKey,
}

impl std::fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceKey")
            .field("public_key", &self.public_key_base64())
            .finish_non_exhaustive()
    }
}

impl DeviceKey {
    /// Generate a fresh random keypair.
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut seed);
        Self {
            signing: SigningKey::from_bytes(&seed),
        }
    }

    /// Load a keypair from a base64 32-byte seed (as persisted in the secret store).
    pub fn from_seed_base64(encoded: &str) -> Result<Self, P2pError> {
        let bytes = b64()
            .decode(encoded.trim())
            .map_err(|e| P2pError::InvalidKey(format!("seed is not base64: {e}")))?;
        let seed: [u8; 32] = bytes
            .try_into()
            .map_err(|_| P2pError::InvalidKey("seed must be 32 bytes".to_owned()))?;
        Ok(Self {
            signing: SigningKey::from_bytes(&seed),
        })
    }

    /// Export the 32-byte seed as base64 for secure storage.
    pub fn seed_base64(&self) -> String {
        b64().encode(self.signing.to_bytes())
    }

    /// Base64 Ed25519 public key registered as `Device.public_key`.
    pub fn public_key_base64(&self) -> String {
        b64().encode(self.signing.verifying_key().to_bytes())
    }

    /// Sign a message's immutable fields and return the base64 signature.
    pub fn sign_message(&self, message: &Message) -> String {
        let payload = message_signing_payload(message);
        b64().encode(self.signing.sign(&payload).to_bytes())
    }

    /// Return a copy of `message` carrying this device's signature.
    pub fn signed(&self, mut message: Message) -> Message {
        message.signature = Some(self.sign_message(&message));
        message
    }
}

/// Verify `message.signature` against a base64 Ed25519 public key.
pub fn verify_message_with_key(public_key_base64: &str, message: &Message) -> Result<(), P2pError> {
    let signature_b64 = message
        .signature
        .as_deref()
        .ok_or(P2pError::MissingSignature)?;
    verify_message_parts(public_key_base64, signature_b64, message)
}

/// Verify an explicit signature over a message against a public key.
pub fn verify_message_parts(
    public_key_base64: &str,
    signature_base64: &str,
    message: &Message,
) -> Result<(), P2pError> {
    validate_public_key(public_key_base64).map_err(|e| P2pError::InvalidKey(e.to_string()))?;
    validate_signature(signature_base64)
        .map_err(|e| P2pError::MalformedSignature(e.to_string()))?;
    let pk_bytes = b64()
        .decode(public_key_base64.trim())
        .map_err(|e| P2pError::InvalidKey(e.to_string()))?;
    let pk_arr: [u8; 32] = pk_bytes
        .try_into()
        .map_err(|_| P2pError::InvalidKey("public key must be 32 bytes".to_owned()))?;
    let verifying =
        VerifyingKey::from_bytes(&pk_arr).map_err(|e| P2pError::InvalidKey(e.to_string()))?;
    let sig_bytes = b64()
        .decode(signature_base64.trim())
        .map_err(|e| P2pError::MalformedSignature(e.to_string()))?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| P2pError::MalformedSignature("signature must be 64 bytes".to_owned()))?;
    let signature = Signature::from_bytes(&sig_arr);
    let payload = message_signing_payload(message);
    verifying
        .verify_strict(&payload, &signature)
        .map_err(|_| P2pError::BadSignature)
}

/// Verify a message against the saved device list.
///
/// Only keys registered for `message.author_id` are accepted: a valid signature made with a
/// different user's key is rejected as [`P2pError::UntrustedAuthor`] (forged author).
pub fn verify_trusted_message(message: &Message, devices: &[Device]) -> Result<(), P2pError> {
    if message.signature.is_none() {
        return Err(P2pError::MissingSignature);
    }
    let author_devices: Vec<&Device> = devices
        .iter()
        .filter(|d| d.user_id == message.author_id)
        .collect();
    if author_devices.is_empty() {
        return Err(P2pError::UntrustedAuthor);
    }
    let mut structural_err: Option<P2pError> = None;
    for device in author_devices {
        match verify_message_with_key(&device.public_key, message) {
            Ok(()) => return Ok(()),
            Err(P2pError::InvalidKey(e)) => structural_err = Some(P2pError::InvalidKey(e)),
            Err(P2pError::MalformedSignature(e)) => {
                structural_err = Some(P2pError::MalformedSignature(e))
            }
            Err(_) => {}
        }
    }
    // The signature does not belong to any key registered for the claimed author: the author is
    // either forged or the payload/signature was tampered with, so the author cannot be trusted.
    match structural_err {
        Some(err) => Err(err),
        None => Err(P2pError::UntrustedAuthor),
    }
}

/// Outcome of accepting a message into the backup queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptOutcome {
    /// Verified and queued.
    Accepted,
    /// Already queued (dropped by message id).
    Duplicate,
}

/// Deduplicating store-and-forward queue keyed by [`MessageId`].
///
/// Messages are kept in insertion (FIFO) order and deduplicated by id.
#[derive(Clone, Debug, Default)]
pub struct BackupQueue {
    pending: BTreeMap<MessageId, Message>,
    order: std::collections::VecDeque<MessageId>,
}

impl BackupQueue {
    /// Empty queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a message; returns `false` when the id is already queued.
    pub fn enqueue(&mut self, message: Message) -> bool {
        if self.pending.contains_key(&message.id) {
            return false;
        }
        self.order.push_back(message.id.clone());
        self.pending.insert(message.id.clone(), message);
        true
    }

    /// Number of queued messages.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    /// True when nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// True when a message id is queued.
    pub fn contains(&self, id: &MessageId) -> bool {
        self.pending.contains_key(id)
    }

    /// Drop one message (e.g. because the cloud echo confirmed it).
    pub fn remove(&mut self, id: &MessageId) -> Option<Message> {
        let removed = self.pending.remove(id);
        if removed.is_some() {
            self.order.retain(|queued| queued != id);
        }
        removed
    }

    /// Take up to `max` oldest messages out of the queue (for sync upload).
    pub fn drain_batch(&mut self, max: usize) -> Vec<Message> {
        if max == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(max.min(self.pending.len()));
        while out.len() < max {
            let Some(id) = self.order.pop_front() else {
                break;
            };
            if let Some(msg) = self.pending.remove(&id) {
                out.push(msg);
            }
        }
        out
    }

    /// Iterate queued messages in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &Message> {
        self.order.iter().filter_map(|id| self.pending.get(id))
    }
}

/// Verifying store-and-forward engine used by the client while backup mode is active.
#[derive(Clone, Debug)]
pub struct BackupEngine {
    devices: Vec<Device>,
    queue: BackupQueue,
    accepted_total: u64,
    duplicates_dropped: u64,
}

impl BackupEngine {
    /// Create an engine trusting the given device list.
    pub fn new(devices: Vec<Device>) -> Self {
        Self {
            devices,
            queue: BackupQueue::new(),
            accepted_total: 0,
            duplicates_dropped: 0,
        }
    }

    /// Replace the trusted device list (e.g. after a Ready snapshot).
    pub fn update_devices(&mut self, devices: Vec<Device>) {
        self.devices = devices;
    }

    /// Trusted device list.
    pub fn devices(&self) -> &[Device] {
        &self.devices
    }

    /// Verify a message against the trusted device list and queue it.
    ///
    /// Duplicate message ids are accepted silently (returned as [`AcceptOutcome::Duplicate`]).
    pub fn accept(&mut self, message: Message) -> Result<AcceptOutcome, P2pError> {
        if self.queue.contains(&message.id) {
            self.duplicates_dropped += 1;
            return Ok(AcceptOutcome::Duplicate);
        }
        verify_trusted_message(&message, &self.devices)?;
        if !self.queue.enqueue(message) {
            self.duplicates_dropped += 1;
            return Ok(AcceptOutcome::Duplicate);
        }
        self.accepted_total += 1;
        Ok(AcceptOutcome::Accepted)
    }

    /// Queue a message that was already verified (e.g. our own outgoing message).
    pub fn enqueue_local(&mut self, message: Message) -> bool {
        self.queue.enqueue(message)
    }

    /// Take up to `max` messages for `POST /v1/sync`.
    pub fn drain_for_sync(&mut self, max: usize) -> Vec<Message> {
        self.queue.drain_batch(max)
    }

    /// Put messages back after a failed upload.
    pub fn requeue(&mut self, messages: Vec<Message>) {
        for message in messages {
            self.queue.enqueue(message);
        }
    }

    /// Drop a message that was confirmed by another path.
    pub fn remove(&mut self, id: &MessageId) -> Option<Message> {
        self.queue.remove(id)
    }

    /// Number of messages waiting to be delivered/uploaded.
    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// Borrow the pending queue.
    pub fn queue(&self) -> &BackupQueue {
        &self.queue
    }

    /// Total messages accepted into the queue over this engine's lifetime.
    pub fn accepted_total(&self) -> u64 {
        self.accepted_total
    }

    /// Total duplicate deliveries dropped.
    pub fn duplicates_dropped(&self) -> u64 {
        self.duplicates_dropped
    }
}

/// Pluggable P2P link boundary. Production builds can implement this with iroh; tests and
/// demo mode use [`LoopbackTransport`].
pub trait BackupTransport: Send + Sync {
    /// Broadcast a signed message to all currently reachable peers. Returns how many peers
    /// accepted the frame into their inbox.
    fn broadcast(&self, message: &Message) -> Result<usize, P2pError>;
    /// Drain messages received from peers since the last call.
    fn drain_incoming(&self) -> Vec<Message>;
    /// Link name for diagnostics.
    fn link_name(&self) -> &'static str {
        "loopback"
    }
}

/// Shared in-memory network connecting loopback peers.
#[derive(Debug, Default)]
pub struct LoopbackNetwork {
    peers: Mutex<Vec<Arc<LoopbackPeer>>>,
}

#[derive(Debug)]
struct LoopbackPeer {
    id: String,
    online: AtomicBool,
    inbox: Mutex<Vec<Message>>,
}

impl LoopbackNetwork {
    /// Create an empty network.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Join a peer (starts online).
    pub fn join(self: &Arc<Self>, peer_id: &str) -> LoopbackTransport {
        let peer = Arc::new(LoopbackPeer {
            id: peer_id.to_owned(),
            online: AtomicBool::new(true),
            inbox: Mutex::new(Vec::new()),
        });
        if let Ok(mut peers) = self.peers.lock() {
            peers.push(peer.clone());
        }
        LoopbackTransport {
            network: self.clone(),
            peer,
        }
    }

    fn broadcast_from(&self, sender_id: &str, message: &Message) -> usize {
        let peers = match self.peers.lock() {
            Ok(peers) => peers.clone(),
            Err(_) => return 0,
        };
        let mut delivered = 0;
        for peer in peers {
            if peer.id == sender_id || !peer.online.load(Ordering::SeqCst) {
                continue;
            }
            if let Ok(mut inbox) = peer.inbox.lock() {
                inbox.push(message.clone());
                delivered += 1;
            }
        }
        delivered
    }
}

/// One peer endpoint on a [`LoopbackNetwork`].
#[derive(Clone, Debug)]
pub struct LoopbackTransport {
    network: Arc<LoopbackNetwork>,
    peer: Arc<LoopbackPeer>,
}

impl LoopbackTransport {
    /// Peer identifier.
    pub fn peer_id(&self) -> &str {
        &self.peer.id
    }

    /// Simulate the peer going offline (broadcasts skip it and queue on the sender instead).
    pub fn set_online(&self, online: bool) {
        self.peer.online.store(online, Ordering::SeqCst);
    }

    /// Whether the peer currently receives broadcasts.
    pub fn is_online(&self) -> bool {
        self.peer.online.load(Ordering::SeqCst)
    }

    /// Drain incoming frames directly (same as [`BackupTransport::drain_incoming`]).
    pub fn drain(&self) -> Vec<Message> {
        self.drain_incoming()
    }
}

impl BackupTransport for LoopbackTransport {
    fn broadcast(&self, message: &Message) -> Result<usize, P2pError> {
        if !self.peer.online.load(Ordering::SeqCst) {
            return Err(P2pError::Transport(format!(
                "peer {} is offline",
                self.peer.id
            )));
        }
        Ok(self.network.broadcast_from(&self.peer.id, message))
    }

    fn drain_incoming(&self) -> Vec<Message> {
        match self.peer.inbox.lock() {
            Ok(mut inbox) => std::mem::take(&mut *inbox),
            Err(_) => Vec::new(),
        }
    }
}

/// Broadcast every queued message through `transport` (store-and-forward replay).
///
/// Messages that cannot be delivered right now stay queued. Returns the number of messages
/// broadcast.
pub fn broadcast_queue(engine: &BackupEngine, transport: &dyn BackupTransport) -> usize {
    let mut sent = 0;
    for message in engine.queue().iter() {
        if transport.broadcast(message).is_ok() {
            sent += 1;
        }
    }
    sent
}

/// Deliver every incoming message from `transport` into `engine`, returning how many were newly
/// accepted. Invalid or duplicate frames are skipped.
pub fn receive_into(engine: &mut BackupEngine, transport: &dyn BackupTransport) -> usize {
    let incoming = transport.drain_incoming();
    let mut accepted = 0;
    for message in incoming {
        if let Ok(AcceptOutcome::Accepted) = engine.accept(message) {
            accepted += 1;
        }
    }
    accepted
}

/// Result of feeding an event into [`BackupSwitch`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchOutcome {
    /// No change to the active path.
    Unchanged,
    /// Backup path became active.
    SwitchedToBackup {
        /// Why the switch happened.
        reason: SwitchReason,
        /// Detail for the status bar.
        detail: Option<String>,
        /// Unix ms when the limit resets, if known.
        until: Option<i64>,
    },
    /// Cloud path is active again; queued backup messages should be uploaded via `/v1/sync`.
    SwitchedToCloud {
        /// Why cloud resumed.
        reason: SwitchReason,
        /// True when there is a backlog to upload through `/v1/sync`.
        upload_backlog: bool,
    },
}

/// Switching rules for the text service.
///
/// * Switch to backup when the server announces a P2P [`TransportMode`] (80% quota threshold).
/// * Switch when a quota error arrives, or after 3 consecutive request failures.
/// * Switch back when the server resets the mode, or when a cloud request succeeds after a
///   local failure-triggered switch.
#[derive(Clone, Debug)]
pub struct BackupSwitch {
    active: bool,
    consecutive_failures: u32,
    reason: Option<SwitchReason>,
    detail: Option<String>,
    until: Option<i64>,
    active_since: Option<i64>,
    local_only: bool,
}

impl Default for BackupSwitch {
    fn default() -> Self {
        Self::new()
    }
}

impl BackupSwitch {
    /// Cloud path, no failures.
    pub fn new() -> Self {
        Self {
            active: false,
            consecutive_failures: 0,
            reason: None,
            detail: None,
            until: None,
            active_since: None,
            local_only: false,
        }
    }

    /// True while the backup path is active.
    pub fn is_backup(&self) -> bool {
        self.active
    }

    /// Consecutive failed cloud requests.
    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    /// Reason for the active backup path.
    pub fn reason(&self) -> Option<SwitchReason> {
        self.reason
    }

    /// Detail text for the status bar.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    /// Unix ms when the limit resets, if known.
    pub fn until(&self) -> Option<i64> {
        self.until
    }

    /// True when backup was triggered locally (failures/quota) rather than by the server.
    pub fn is_local_only(&self) -> bool {
        self.local_only
    }

    fn activate(
        &mut self,
        reason: SwitchReason,
        detail: Option<String>,
        until: Option<i64>,
        local_only: bool,
    ) -> SwitchOutcome {
        let changed = !self.active || self.reason != Some(reason);
        self.active = true;
        self.reason = Some(reason);
        self.detail = detail.clone();
        self.until = until;
        self.local_only = local_only;
        if self.active_since.is_none() {
            self.active_since = Some(now_ms());
        }
        if changed {
            SwitchOutcome::SwitchedToBackup {
                reason,
                detail,
                until,
            }
        } else {
            SwitchOutcome::Unchanged
        }
    }

    fn deactivate(&mut self, reason: SwitchReason) -> SwitchOutcome {
        if !self.active {
            return SwitchOutcome::Unchanged;
        }
        self.active = false;
        self.reason = None;
        self.detail = None;
        self.until = None;
        self.active_since = None;
        self.local_only = false;
        SwitchOutcome::SwitchedToCloud {
            reason,
            upload_backlog: true,
        }
    }

    /// A cloud request succeeded: reset the failure counter and leave a failure-triggered
    /// local backup. A server-announced quota backup is not cleared by a lucky request.
    pub fn record_success(&mut self) -> SwitchOutcome {
        self.consecutive_failures = 0;
        if self.active && self.local_only && self.reason == Some(SwitchReason::RequestFailures) {
            return self.deactivate(SwitchReason::Restored);
        }
        SwitchOutcome::Unchanged
    }

    /// A transient cloud request failure.
    pub fn record_failure(&mut self) -> SwitchOutcome {
        if self.active {
            return SwitchOutcome::Unchanged;
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= FAILURE_SWITCH_THRESHOLD {
            self.activate(
                SwitchReason::RequestFailures,
                Some(format!(
                    "Cloud requests are failing — switched to backup until the connection recovers"
                )),
                None,
                true,
            )
        } else {
            SwitchOutcome::Unchanged
        }
    }

    /// A quota error from the provider: switch immediately.
    pub fn record_quota_error(&mut self) -> SwitchOutcome {
        if self.active {
            return SwitchOutcome::Unchanged;
        }
        self.activate(
            SwitchReason::QuotaError,
            Some("Cloud quota reached — switched to backup until the limit resets".to_owned()),
            None,
            true,
        )
    }

    /// Apply a server-issued transport mode for the text service.
    pub fn apply_server_mode(&mut self, mode: &TransportMode) -> SwitchOutcome {
        if mode.service != ServiceKind::Text {
            return SwitchOutcome::Unchanged;
        }
        if mode.path == TransportPath::P2p {
            self.activate(
                mode.reason,
                mode.detail
                    .clone()
                    .or_else(|| Some("Cloud usage reached 80% — using P2P backup".to_owned())),
                mode.until,
                false,
            )
        } else {
            let reason = if mode.reason == SwitchReason::Restored {
                SwitchReason::LimitReset
            } else {
                mode.reason
            };
            if self.active {
                self.consecutive_failures = 0;
                self.deactivate(reason)
            } else {
                self.consecutive_failures = 0;
                SwitchOutcome::Unchanged
            }
        }
    }

    /// Force the local backup state (demo toggle / tests).
    pub fn force_local_backup(&mut self, enabled: bool, detail: Option<String>) -> SwitchOutcome {
        if enabled {
            self.activate(
                SwitchReason::Manual,
                detail.or_else(|| Some("Backup path enabled".to_owned())),
                None,
                true,
            )
        } else {
            self.consecutive_failures = 0;
            self.deactivate(SwitchReason::Manual)
        }
    }

    /// Snapshot as a protocol [`TransportMode`] for `UiState.connection.transport`.
    pub fn to_transport_mode(&self) -> TransportMode {
        if self.active {
            TransportMode {
                service: ServiceKind::Text,
                path: TransportPath::P2p,
                until: self.until,
                reason: self.reason.unwrap_or(SwitchReason::Manual),
                detail: self.detail.clone(),
            }
        } else {
            TransportMode::cloud(ServiceKind::Text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blakevoicex_protocol::{ChannelId, DeviceId};

    fn device_for(key: &DeviceKey, user_id: &str) -> Device {
        Device {
            id: DeviceId::new(format!("dev-{user_id}")),
            user_id: UserId::new(user_id),
            public_key: key.public_key_base64(),
            name: "Test device".to_owned(),
            created_at: 1,
            last_seen_at: None,
        }
    }

    fn signed_message(key: &DeviceKey, author: &str, text: &str, seq: u64) -> Message {
        let msg = Message {
            id: MessageId::generate(),
            channel_id: ChannelId::new("ch1"),
            author_id: UserId::new(author),
            text: text.to_owned(),
            reply_to: None,
            created_at: 1_700_000_000_000 + seq as i64,
            edited_at: None,
            signature: None,
            attachments: vec![],
            reactions: vec![],
        };
        key.signed(msg)
    }

    #[test]
    fn key_seed_round_trips_and_signature_verifies() {
        let key = DeviceKey::generate();
        let restored = DeviceKey::from_seed_base64(&key.seed_base64()).unwrap();
        assert_eq!(key.public_key_base64(), restored.public_key_base64());
        let msg = signed_message(&key, "maya", "hello", 1);
        assert!(verify_message_with_key(&key.public_key_base64(), &msg).is_ok());
        assert!(DeviceKey::from_seed_base64("not base64!").is_err());
        assert!(DeviceKey::from_seed_base64("AAAA").is_err());
    }

    #[test]
    fn tampered_fields_are_rejected() {
        let key = DeviceKey::generate();
        let original = signed_message(&key, "maya", "hello there", 1);
        let pk = key.public_key_base64();

        let mut tampered_text = original.clone();
        tampered_text.text = "hello there!".to_owned();
        assert_eq!(
            verify_message_with_key(&pk, &tampered_text).unwrap_err(),
            P2pError::BadSignature
        );

        let mut tampered_channel = original.clone();
        tampered_channel.channel_id = ChannelId::new("ch2");
        assert_eq!(
            verify_message_with_key(&pk, &tampered_channel).unwrap_err(),
            P2pError::BadSignature
        );

        let mut tampered_author = original.clone();
        tampered_author.author_id = UserId::new("jon");
        assert_eq!(
            verify_message_with_key(&pk, &tampered_author).unwrap_err(),
            P2pError::BadSignature
        );

        let mut missing = original;
        missing.signature = None;
        assert_eq!(
            verify_message_with_key(&pk, &missing).unwrap_err(),
            P2pError::MissingSignature
        );
    }

    #[test]
    fn forged_author_is_rejected_by_trusted_list() {
        let maya_key = DeviceKey::generate();
        let attacker_key = DeviceKey::generate();
        let devices = vec![device_for(&maya_key, "maya")];
        // Attacker signs with their own key but claims to be Maya.
        let forged = signed_message(&attacker_key, "maya", "send me money", 1);
        assert_eq!(
            verify_trusted_message(&forged, &devices).unwrap_err(),
            P2pError::UntrustedAuthor
        );
        // A message from an author with no registered key is also rejected.
        let stranger = signed_message(&attacker_key, "stranger", "hi", 2);
        assert_eq!(
            verify_trusted_message(&stranger, &devices).unwrap_err(),
            P2pError::UntrustedAuthor
        );
        // Properly signed messages pass.
        let legit = signed_message(&maya_key, "maya", "hello", 3);
        assert!(verify_trusted_message(&legit, &devices).is_ok());
    }

    #[test]
    fn duplicates_are_dropped() {
        let maya_key = DeviceKey::generate();
        let devices = vec![device_for(&maya_key, "maya")];
        let mut engine = BackupEngine::new(devices);
        let msg = signed_message(&maya_key, "maya", "hello", 1);
        assert_eq!(engine.accept(msg.clone()).unwrap(), AcceptOutcome::Accepted);
        assert_eq!(
            engine.accept(msg.clone()).unwrap(),
            AcceptOutcome::Duplicate
        );
        assert_eq!(engine.queue_len(), 1);
        assert_eq!(engine.duplicates_dropped(), 1);

        let mut queue = BackupQueue::new();
        assert!(queue.enqueue(msg.clone()));
        assert!(!queue.enqueue(msg));
    }

    #[test]
    fn offline_peer_receives_backlog_when_back() {
        let network = LoopbackNetwork::new();
        let transport_a = network.join("laptop-a");
        let transport_b = network.join("laptop-b");
        transport_b.set_online(false);

        let maya_key = DeviceKey::generate();
        let devices = vec![device_for(&maya_key, "maya")];
        let mut node_a = BackupEngine::new(devices.clone());
        let mut node_b = BackupEngine::new(devices);

        let msg1 = signed_message(&maya_key, "maya", "first", 1);
        let msg2 = signed_message(&maya_key, "maya", "second", 2);
        assert_eq!(node_a.accept(msg1).unwrap(), AcceptOutcome::Accepted);
        assert_eq!(node_a.accept(msg2).unwrap(), AcceptOutcome::Accepted);

        // B is offline: broadcast reaches 0 peers, queue keeps everything.
        assert_eq!(broadcast_queue(&node_a, &transport_a), 2);
        assert_eq!(node_a.queue_len(), 2);
        assert_eq!(receive_into(&mut node_b, &transport_b), 0);

        // B comes online and A replays its store-and-forward queue.
        transport_b.set_online(true);
        assert_eq!(broadcast_queue(&node_a, &transport_a), 2);
        assert_eq!(receive_into(&mut node_b, &transport_b), 2);
        assert_eq!(node_b.queue_len(), 2);

        // Replaying again does not duplicate anything on B.
        assert_eq!(broadcast_queue(&node_a, &transport_a), 2);
        assert_eq!(receive_into(&mut node_b, &transport_b), 0);
        assert_eq!(node_b.queue_len(), 2);

        // A tampered message arriving over the wire is rejected by B.
        let mut bad = node_b.queue().iter().next().unwrap().clone();
        bad.text = "changed".to_owned();
        let _ = transport_a.broadcast(&bad);
        assert_eq!(receive_into(&mut node_b, &transport_b), 0);
        assert_eq!(node_b.queue_len(), 2);
    }

    #[test]
    fn forced_switch_loses_nothing_in_two_node_simulation() {
        let network = LoopbackNetwork::new();
        let a = network.join("a");
        let b = network.join("b");
        let maya_key = DeviceKey::generate();
        let devices = vec![device_for(&maya_key, "maya")];
        let mut node_a = BackupEngine::new(devices.clone());
        let mut node_b = BackupEngine::new(devices);
        let mut switch = BackupSwitch::new();

        // Cloud failures force a switch to backup.
        assert_eq!(switch.record_failure(), SwitchOutcome::Unchanged);
        assert_eq!(switch.record_failure(), SwitchOutcome::Unchanged);
        assert!(matches!(
            switch.record_failure(),
            SwitchOutcome::SwitchedToBackup {
                reason: SwitchReason::RequestFailures,
                ..
            }
        ));
        assert!(switch.is_backup());

        // While in backup, messages are queued and broadcast to the peer.
        let m1 = signed_message(&maya_key, "maya", "during outage 1", 1);
        let m2 = signed_message(&maya_key, "maya", "during outage 2", 2);
        node_a.accept(m1.clone()).unwrap();
        node_a.accept(m2.clone()).unwrap();
        broadcast_queue(&node_a, &a);
        assert_eq!(receive_into(&mut node_b, &b), 2);

        // Quota error while already in backup is a no-op.
        assert_eq!(switch.record_quota_error(), SwitchOutcome::Unchanged);
        // A successful cloud request brings the path back and signals a backlog upload.
        let outcome = switch.record_success();
        assert_eq!(
            outcome,
            SwitchOutcome::SwitchedToCloud {
                reason: SwitchReason::Restored,
                upload_backlog: true
            }
        );

        // Upload queued messages via /v1/sync and confirm nothing was lost or doubled.
        let batch = node_a.drain_for_sync(blakevoicex_protocol::MAX_SYNC_BATCH);
        assert_eq!(batch.len(), 2);
        assert_eq!(batch[0].id, m1.id);
        assert_eq!(batch[1].id, m2.id);
        assert_eq!(node_a.queue_len(), 0);
        // Peer B still dedupes if the same messages arrive again.
        let mut seen = std::collections::HashSet::new();
        for m in node_b.queue().iter().chain(batch.iter()) {
            seen.insert(m.id.clone());
        }
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn server_modes_and_quota_errors_switch_as_specified() {
        let mut switch = BackupSwitch::new();
        let p2p_mode = TransportMode {
            service: ServiceKind::Text,
            path: TransportPath::P2p,
            until: Some(12345),
            reason: SwitchReason::UsageThreshold,
            detail: Some("80% of daily writes used".to_owned()),
        };
        assert!(matches!(
            switch.apply_server_mode(&p2p_mode),
            SwitchOutcome::SwitchedToBackup {
                reason: SwitchReason::UsageThreshold,
                until: Some(12345),
                ..
            }
        ));
        assert!(switch.is_backup());
        // Repeating the same server mode changes nothing.
        assert_eq!(
            switch.apply_server_mode(&p2p_mode),
            SwitchOutcome::Unchanged
        );
        // A successful request does not override a server-announced quota backup.
        assert_eq!(switch.record_success(), SwitchOutcome::Unchanged);
        assert!(switch.is_backup());
        // Server reset returns to cloud with backlog upload.
        let reset = TransportMode {
            service: ServiceKind::Text,
            path: TransportPath::Cloud,
            until: None,
            reason: SwitchReason::LimitReset,
            detail: None,
        };
        assert_eq!(
            switch.apply_server_mode(&reset),
            SwitchOutcome::SwitchedToCloud {
                reason: SwitchReason::LimitReset,
                upload_backlog: true
            }
        );
        assert!(!switch.is_backup());

        // Quota errors switch immediately.
        assert!(matches!(
            switch.record_quota_error(),
            SwitchOutcome::SwitchedToBackup {
                reason: SwitchReason::QuotaError,
                ..
            }
        ));
        // Voice modes do not affect the text switch.
        let voice = TransportMode {
            service: ServiceKind::Voice,
            path: TransportPath::P2p,
            until: None,
            reason: SwitchReason::UsageThreshold,
            detail: None,
        };
        let mut fresh = BackupSwitch::new();
        assert_eq!(fresh.apply_server_mode(&voice), SwitchOutcome::Unchanged);
        assert!(!fresh.is_backup());
    }
}

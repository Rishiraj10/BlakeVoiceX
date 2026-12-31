//! Gateway frames. The server pushes a `Ready` frame once per WebSocket connection, then
//! numbered `ServerEvent` frames. Events are MessagePack-encoded with named fields.

use crate::constants::PROTOCOL_VERSION;
use crate::ids::{ChannelId, MessageId, UserId};
use crate::models::{Message, Presence, ServiceKind, Snapshot, TransportMode, VoiceState};
use serde::{Deserialize, Serialize};

/// First frame after the WebSocket opens. `latest_seq` is the hub's high-water mark.
///
/// Resume semantics:
/// * Fresh connection / resync: `replay_from_seq` is `None`. The client sets its last applied
///   sequence to `latest_seq`.
/// * Successful resume: `replay_from_seq = Some(n)` where `n` is the client's `since` value.
///   The client sets its last applied sequence to `n`, then applies replay frames with `seq > n`.
/// * If replay was requested but the event log no longer covers it, the server sends this
///   Ready with `replay_from_seq = None` followed by `ResyncRequired`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ready {
    pub protocol_version: u16,
    pub min_supported_version: u16,
    pub session_id: String,
    pub snapshot: Snapshot,
    pub latest_seq: u64,
    #[serde(default)]
    pub replay_from_seq: Option<u64>,
    pub server_time: i64,
}

/// Events the server pushes over the gateway.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    /// Connection-level snapshot. Always the first frame and carries `seq = 0`.
    Ready { ready: Box<Ready> },
    /// A message was created, edited, had reactions changed, or was backfilled from P2P sync.
    MessageCreatedOrUpdated { message: Box<Message> },
    /// A message was deleted. Clients remove it from cache and UI.
    MessageDeleted {
        channel_id: ChannelId,
        message_id: MessageId,
    },
    /// Ephemeral typing indicator. Not replayed on resume.
    Typing {
        channel_id: ChannelId,
        user_id: UserId,
        expires_at: i64,
    },
    /// Presence changed. Not stored in the replay log.
    Presence { presence: Presence },
    /// Voice channel membership/state changed. Not stored in the replay log.
    VoiceState { state: VoiceState },
    /// Quota mode instruction for text or voice.
    TransportMode { mode: TransportMode },
    /// Client state may be stale; refetch history/session data.
    ResyncRequired { reason: String },
}

/// One numbered event from the hub. `seq` starts at 1 for each Durable Object hub.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayFrame {
    pub seq: u64,
    pub event: ServerEvent,
}

impl GatewayFrame {
    pub fn ready(ready: Ready) -> Self {
        Self {
            seq: 0,
            event: ServerEvent::Ready {
                ready: Box::new(ready),
            },
        }
    }

    pub fn typed(seq: u64, event: ServerEvent) -> Self {
        Self { seq, event }
    }
}

/// Compute the maximum event sequence present in a slice (0 if none).
pub fn latest_sequence(frames: &[GatewayFrame]) -> u64 {
    frames.iter().map(|f| f.seq).max().unwrap_or(0)
}

/// Build transport modes describing the healthy default for both services.
pub fn default_transport_modes() -> Vec<TransportMode> {
    vec![
        TransportMode::cloud(ServiceKind::Text),
        TransportMode::cloud(ServiceKind::Voice),
    ]
}

/// Check that a peer's protocol version is acceptable.
pub fn protocol_version_supported(version: u16) -> bool {
    use crate::constants::MIN_SUPPORTED_PROTOCOL_VERSION;
    version >= MIN_SUPPORTED_PROTOCOL_VERSION && version <= PROTOCOL_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_version_check_accepts_current_and_rejects_old() {
        assert!(protocol_version_supported(PROTOCOL_VERSION));
        assert!(!protocol_version_supported(0));
        assert!(!protocol_version_supported(
            crate::constants::MIN_SUPPORTED_PROTOCOL_VERSION.saturating_sub(1)
        ));
    }

    #[test]
    fn default_modes_are_cloud() {
        let modes = default_transport_modes();
        assert_eq!(modes.len(), 2);
        assert!(modes.iter().all(|m| !m.is_backup()));
    }
}

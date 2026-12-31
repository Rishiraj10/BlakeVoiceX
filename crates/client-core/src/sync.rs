//! Outbox classification and retry helpers shared by the core actor and unit tests.
//!
//! The persistent side of the outbox lives in [`crate::cache`] (`outbox` table). This module
//! keeps the send-result policy pure so it can be tested without a network or database:
//!
//! * transient errors keep the row `pending`, bump `attempts` and schedule a backoff retry;
//! * permanent errors (validation, permission, missing channel, ...) mark the row `failed` and
//!   surface `DeliveryState::Failed(reason)` so the user can retry or delete it;
//! * a duplicate-id `Conflict` means the server already has the message, so it counts as sent.

use crate::error::CoreError;
use blakevoicex_protocol::{
    AttachmentId, CreateMessageRequest, ErrorCode, Message, MAX_ATTACHMENTS_PER_MESSAGE,
};
use std::time::Duration;

/// Maximum retry delay for outbox sends (seconds).
pub const MAX_OUTBOX_RETRY_SECS: u64 = 30;

/// How a failed REST send should be treated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendFailure {
    /// Retry later; keep the message pending.
    Transient,
    /// Do not retry automatically; mark the message failed.
    Permanent,
    /// The server already stored this message id (idempotent duplicate).
    Duplicate,
}

/// Classify a REST send error.
pub fn classify_send_error(err: &CoreError) -> SendFailure {
    if let Some(code) = err.api_code() {
        return match code {
            ErrorCode::Conflict | ErrorCode::AlreadyMember => SendFailure::Duplicate,
            ErrorCode::BadRequest
            | ErrorCode::ValidationFailed
            | ErrorCode::Forbidden
            | ErrorCode::NotFound
            | ErrorCode::PayloadTooLarge
            | ErrorCode::Banned
            | ErrorCode::NotMember
            | ErrorCode::ProtocolUnsupported
            | ErrorCode::UsernameInvalid
            | ErrorCode::UsernameTaken
            | ErrorCode::UsernameRequired
            | ErrorCode::EmailNotVerified => SendFailure::Permanent,
            ErrorCode::RateLimited
            | ErrorCode::QuotaExceeded
            | ErrorCode::Internal
            | ErrorCode::VoiceUnavailable
            | ErrorCode::Unauthorized
            | ErrorCode::InvalidToken => SendFailure::Transient,
        };
    }
    match err {
        CoreError::Http { status, .. } => {
            if *status == 409 {
                SendFailure::Duplicate
            } else if *status == 408 || *status == 429 || *status >= 500 {
                SendFailure::Transient
            } else if (400..500).contains(status) {
                SendFailure::Permanent
            } else {
                SendFailure::Transient
            }
        }
        CoreError::Validation(_) | CoreError::Protocol(_) => SendFailure::Permanent,
        _ => SendFailure::Transient,
    }
}

/// True when the error is permanent.
pub fn is_permanent_send_error(err: &CoreError) -> bool {
    classify_send_error(err) == SendFailure::Permanent
}

/// True when the error means the message already exists on the server.
pub fn is_duplicate_send_error(err: &CoreError) -> bool {
    classify_send_error(err) == SendFailure::Duplicate
}

/// Delay before retrying an outbox row that has already failed `attempts` times (>= 1).
/// 1 s, 2 s, 4 s, ... capped at 30 s.
pub fn retry_delay(attempts: u32) -> Duration {
    let exponent = attempts.saturating_sub(1).min(5);
    let secs = (1u64 << exponent).min(MAX_OUTBOX_RETRY_SECS);
    Duration::from_secs(secs)
}

/// Build the REST payload for a locally created message.
pub fn build_create_request(
    message: &Message,
    attachment_ids: Vec<AttachmentId>,
) -> CreateMessageRequest {
    let attachment_ids = attachment_ids
        .into_iter()
        .take(MAX_ATTACHMENTS_PER_MESSAGE)
        .collect();
    CreateMessageRequest {
        id: message.id.clone(),
        text: message.text.clone(),
        reply_to: message.reply_to.clone(),
        attachment_ids,
        signature: message.signature.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blakevoicex_protocol::ApiError;

    #[test]
    fn permanent_and_transient_errors_are_classified() {
        let validation = CoreError::Api(ApiError::new(ErrorCode::ValidationFailed, "too long"));
        assert_eq!(classify_send_error(&validation), SendFailure::Permanent);
        let forbidden = CoreError::Api(ApiError::new(ErrorCode::Forbidden, "no"));
        assert!(is_permanent_send_error(&forbidden));
        let not_found = CoreError::Api(ApiError::new(ErrorCode::NotFound, "gone"));
        assert!(is_permanent_send_error(&not_found));

        let conflict = CoreError::Api(ApiError::new(ErrorCode::Conflict, "dup"));
        assert!(is_duplicate_send_error(&conflict));
        assert!(is_duplicate_send_error(&CoreError::Http {
            status: 409,
            body: String::new()
        }));

        let network = CoreError::Network("offline".into());
        assert_eq!(classify_send_error(&network), SendFailure::Transient);
        let quota = CoreError::Api(ApiError::new(ErrorCode::QuotaExceeded, "quota"));
        assert_eq!(classify_send_error(&quota), SendFailure::Transient);
        let rate = CoreError::Api(ApiError::new(ErrorCode::RateLimited, "slow"));
        assert_eq!(classify_send_error(&rate), SendFailure::Transient);
        assert_eq!(
            classify_send_error(&CoreError::Http {
                status: 503,
                body: String::new()
            }),
            SendFailure::Transient
        );
        assert_eq!(
            classify_send_error(&CoreError::Http {
                status: 429,
                body: String::new()
            }),
            SendFailure::Transient
        );
        assert_eq!(
            classify_send_error(&CoreError::Http {
                status: 413,
                body: String::new()
            }),
            SendFailure::Permanent
        );
    }

    #[test]
    fn retry_delay_doubles_and_caps() {
        assert_eq!(retry_delay(0), Duration::from_secs(1));
        assert_eq!(retry_delay(1), Duration::from_secs(1));
        assert_eq!(retry_delay(2), Duration::from_secs(2));
        assert_eq!(retry_delay(3), Duration::from_secs(4));
        assert_eq!(retry_delay(4), Duration::from_secs(8));
        assert_eq!(retry_delay(5), Duration::from_secs(16));
        assert_eq!(retry_delay(6), Duration::from_secs(30));
        assert_eq!(retry_delay(60), Duration::from_secs(30));
    }

    #[test]
    fn create_request_carries_id_text_reply_and_signature() {
        let msg = Message {
            id: blakevoicex_protocol::MessageId::new("m1"),
            channel_id: blakevoicex_protocol::ChannelId::new("c1"),
            author_id: blakevoicex_protocol::UserId::new("u1"),
            text: "hi".into(),
            reply_to: Some(blakevoicex_protocol::MessageId::new("m0")),
            created_at: 1,
            edited_at: None,
            signature: Some("sig".into()),
            attachments: vec![],
            reactions: vec![],
        };
        let ids: Vec<AttachmentId> = (0..6).map(|i| AttachmentId::new(format!("a{i}"))).collect();
        let req = build_create_request(&msg, ids.clone());
        assert_eq!(req.id, msg.id);
        assert_eq!(req.text, "hi");
        assert_eq!(req.reply_to, msg.reply_to);
        assert_eq!(req.signature.as_deref(), Some("sig"));
        assert_eq!(req.attachment_ids.len(), MAX_ATTACHMENTS_PER_MESSAGE);
    }
}

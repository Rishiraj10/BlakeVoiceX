//! BlakeVoiceX shared protocol.
//!
//! This crate is deliberately free of networking, database and UI code. The Cloudflare
//! Worker, the headless client core and the Slint shell all depend on these types so that
//! permissions and wire formats cannot drift apart.

pub mod constants;
pub mod events;
pub mod ids;
pub mod markdown;
pub mod models;
pub mod permissions;
pub mod rest;
pub mod validation;

pub use constants::*;
pub use events::*;
pub use ids::*;
pub use markdown::{parse_markdown, MarkdownSpan, SpanStyle};
pub use models::*;
pub use permissions::{compute_permissions, OverwriteTarget, PermissionOverwrite, Permissions};
pub use rest::*;
pub use validation::*;

/// Errors produced while encoding or decoding protocol frames.
#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("messagepack encode failed: {0}")]
    Encode(String),
    #[error("messagepack decode failed: {0}")]
    Decode(String),
    #[error("validation failed: {0}")]
    Validation(String),
}

/// Encode a gateway frame as named-field MessagePack.
///
/// Named fields cost a few bytes more than positional arrays but let old and new clients
/// ignore or default new fields without breaking the wire format.
pub fn encode_gateway_frame(frame: &GatewayFrame) -> Result<Vec<u8>, ProtocolError> {
    rmp_serde::to_vec_named(frame).map_err(|e| ProtocolError::Encode(e.to_string()))
}

/// Decode a gateway frame from MessagePack.
pub fn decode_gateway_frame(bytes: &[u8]) -> Result<GatewayFrame, ProtocolError> {
    rmp_serde::from_slice(bytes).map_err(|e| ProtocolError::Decode(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_version_is_positive() {
        assert!(PROTOCOL_VERSION >= MIN_SUPPORTED_PROTOCOL_VERSION);
        assert!(PROTOCOL_VERSION > 0);
    }
}

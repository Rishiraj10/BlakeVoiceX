//! Error type shared by the client core's public API.

use blakevoicex_protocol::{ApiError, ErrorCode};

/// Errors surfaced by the headless client core.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CoreError {
    /// Invalid configuration or usage of the core API.
    #[error("configuration error: {0}")]
    Config(String),
    /// The command queue is full; the UI should retry later.
    #[error("client command queue is busy")]
    Busy,
    /// The client runtime has stopped.
    #[error("client runtime is shut down")]
    Shutdown,
    /// Local SQLite cache failure.
    #[error("cache error: {0}")]
    Cache(String),
    /// Secure secret storage failure.
    #[error("secret store error: {0}")]
    Secret(String),
    /// Network / transport failure before a response was received.
    #[error("network error: {0}")]
    Network(String),
    /// Non-2xx HTTP response that did not carry a structured API error.
    #[error("server returned HTTP {status}: {body}")]
    Http {
        /// HTTP status code.
        status: u16,
        /// Truncated response body for diagnostics.
        body: String,
    },
    /// Structured API error returned by the Worker or auth service.
    #[error("{0:?}")]
    Api(ApiError),
    /// Authentication failed or could not be completed.
    #[error("authentication error: {0}")]
    Auth(String),
    /// Local validation rejected the action.
    #[error("{0}")]
    Validation(String),
    /// Encoding/decoding failure.
    #[error("protocol error: {0}")]
    Protocol(String),
    /// Feature is not supported in the current mode.
    #[error("not supported: {0}")]
    NotSupported(String),
}

impl CoreError {
    /// Build an API error.
    pub fn api(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Api(ApiError::new(code, message))
    }

    /// The structured API error, when this is one.
    pub fn api_error(&self) -> Option<&ApiError> {
        match self {
            Self::Api(err) => Some(err),
            _ => None,
        }
    }

    /// The protocol error code, when this is a structured API error.
    pub fn api_code(&self) -> Option<ErrorCode> {
        self.api_error().map(|e| e.code)
    }

    /// A user-presentable message (never contains debug formatting).
    pub fn user_message(&self) -> String {
        match self {
            Self::Api(err) => err.message.clone(),
            Self::Http { status, body } if body.trim().is_empty() => {
                format!("Server returned HTTP {status}.")
            }
            Self::Http { status, .. } => format!("Server returned HTTP {status}."),
            Self::Auth(msg) => msg.clone(),
            Self::Validation(msg) => msg.clone(),
            Self::Config(msg) => msg.clone(),
            Self::Busy => "The app is busy, please try again.".to_owned(),
            Self::Shutdown => "The app is shutting down.".to_owned(),
            Self::Cache(msg) => format!("Local cache error: {msg}"),
            Self::Secret(msg) => format!("Secure storage error: {msg}"),
            Self::Network(_) => "Could not reach the server. Check your connection.".to_owned(),
            Self::Protocol(msg) => format!("Protocol error: {msg}"),
            Self::NotSupported(msg) => msg.clone(),
        }
    }
}

impl From<blakevoicex_protocol::ProtocolError> for CoreError {
    fn from(value: blakevoicex_protocol::ProtocolError) -> Self {
        Self::Protocol(value.to_string())
    }
}

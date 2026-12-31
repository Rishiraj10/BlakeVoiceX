//! Client configuration: demo or cloud mode.

use std::path::PathBuf;

/// Default Firebase Identity Toolkit base URL.
pub const FIREBASE_IDENTITY_BASE: &str = "https://identitytoolkit.googleapis.com";
/// Default Firebase Secure Token base URL.
pub const FIREBASE_SECURETOKEN_BASE: &str = "https://securetoken.googleapis.com";

/// Cloud connection settings.
///
/// `server_url` is the base URL of the BlakeVoiceX Worker (for example
/// `https://blakevoicex.example.workers.dev`). The Firebase base URLs are configurable so
/// integration tests can point at a local mock; leave them at their defaults in production.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudConfig {
    /// BlakeVoiceX Worker base URL (http/https, no trailing slash required).
    pub server_url: String,
    /// Firebase Web API key.
    pub firebase_api_key: String,
    /// Optional LiveKit Cloud URL advertised to the UI (not required by the core).
    pub livekit_url: Option<String>,
    /// Optional Google OAuth 2.0 Desktop Client ID for native loopback sign-in.
    pub google_client_id: Option<String>,
    /// Optional Google OAuth 2.0 Desktop Client Secret (required by Google Desktop OAuth clients).
    pub google_client_secret: Option<String>,
    /// Base URL for Firebase Identity Toolkit calls.
    pub firebase_identity_base_url: String,
    /// Base URL for Firebase Secure Token refresh calls.
    pub firebase_securetoken_base_url: String,
}

impl CloudConfig {
    /// Create a cloud config with default Firebase endpoints.
    pub fn new(server_url: impl Into<String>, firebase_api_key: impl Into<String>) -> Self {
        Self {
            server_url: server_url.into(),
            firebase_api_key: firebase_api_key.into(),
            livekit_url: None,
            google_client_id: None,
            google_client_secret: None,
            firebase_identity_base_url: FIREBASE_IDENTITY_BASE.to_owned(),
            firebase_securetoken_base_url: FIREBASE_SECURETOKEN_BASE.to_owned(),
        }
    }

    /// Override the Firebase endpoints (used by tests with a local mock server).
    pub fn with_firebase_endpoints(
        mut self,
        identity_base_url: impl Into<String>,
        securetoken_base_url: impl Into<String>,
    ) -> Self {
        self.firebase_identity_base_url = identity_base_url.into();
        self.firebase_securetoken_base_url = securetoken_base_url.into();
        self
    }

    /// Set the optional LiveKit URL.
    pub fn with_livekit_url(mut self, livekit_url: impl Into<String>) -> Self {
        self.livekit_url = Some(livekit_url.into());
        self
    }

    /// Configure Google OAuth 2.0 Desktop credentials for native Google Sign-In.
    pub fn with_google_oauth(
        mut self,
        client_id: impl Into<String>,
        client_secret: Option<String>,
    ) -> Self {
        self.google_client_id = Some(client_id.into());
        self.google_client_secret = client_secret.filter(|s| !s.trim().is_empty());
        self
    }
}

/// Whether the client runs against the real cloud or the built-in demo backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientMode {
    /// Fully local, deterministic demo backend. No accounts, no network.
    Demo,
    /// Real Worker + Firebase authentication.
    Cloud(CloudConfig),
}

/// Top-level configuration for [`crate::ClientHandle::spawn`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientConfig {
    /// Demo or cloud mode.
    pub mode: ClientMode,
    /// Directory for `cache.sqlite`, downloaded attachments and other local state.
    pub cache_dir: PathBuf,
    /// Human-readable device name registered for P2P backup keys.
    pub device_name: String,
}

impl ClientConfig {
    /// Demo configuration with the default device name.
    pub fn demo(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            mode: ClientMode::Demo,
            cache_dir: cache_dir.into(),
            device_name: "BlakeVoiceX Desktop".to_owned(),
        }
    }

    /// Cloud configuration with the default device name.
    pub fn cloud(
        server_url: impl Into<String>,
        firebase_api_key: impl Into<String>,
        cache_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            mode: ClientMode::Cloud(CloudConfig::new(server_url, firebase_api_key)),
            cache_dir: cache_dir.into(),
            device_name: "BlakeVoiceX Desktop".to_owned(),
        }
    }

    /// Use custom cloud settings.
    pub fn cloud_with(cloud: CloudConfig, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            mode: ClientMode::Cloud(cloud),
            cache_dir: cache_dir.into(),
            device_name: "BlakeVoiceX Desktop".to_owned(),
        }
    }

    /// Override the device name.
    pub fn with_device_name(mut self, device_name: impl Into<String>) -> Self {
        self.device_name = device_name.into();
        self
    }

    /// True when running in demo mode.
    pub fn is_demo(&self) -> bool {
        matches!(self.mode, ClientMode::Demo)
    }
}

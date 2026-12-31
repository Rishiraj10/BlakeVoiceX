//! Secure storage abstraction.
//!
//! The UI shell implements [`SecretStore`] with Windows Credential Manager. The headless core
//! never writes secrets to plain files; only stable key names such as `"refresh_token"` and
//! `"device_signing_key"` are used.

use crate::error::CoreError;
use std::collections::HashMap;
use std::sync::Mutex;

/// Stable secret key for the Firebase refresh token (cloud mode only).
pub const KEY_REFRESH_TOKEN: &str = "refresh_token";
/// Stable secret key for the device Ed25519 signing key (base64 32-byte seed).
pub const KEY_DEVICE_SIGNING_KEY: &str = "device_signing_key";
/// Stable secret key for the registered device id.
pub const KEY_DEVICE_ID: &str = "device_id";

/// Secure storage abstraction implemented by the UI shell (Windows Credential Manager).
///
/// Keys are stable names such as `"refresh_token"` and `"device_signing_key"`.
pub trait SecretStore: Send + Sync {
    /// Read a secret. `Ok(None)` means the key is not present.
    fn get(&self, key: &str) -> Result<Option<String>, CoreError>;
    /// Store (or overwrite) a secret.
    fn set(&self, key: &str, value: &str) -> Result<(), CoreError>;
    /// Delete a secret. Deleting a missing key is not an error.
    fn delete(&self, key: &str) -> Result<(), CoreError>;
}

/// In-memory secret store for tests and demo mode.
///
/// Never used for real cloud tokens unless the caller explicitly passes it as the store.
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    values: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    /// Create an empty in-memory store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot of all stored keys (test helper).
    pub fn keys(&self) -> Vec<String> {
        self.values
            .lock()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Read a value (test helper, does not allocate errors).
    pub fn peek(&self, key: &str) -> Option<String> {
        self.values
            .lock()
            .ok()
            .and_then(|map| map.get(key).cloned())
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, CoreError> {
        self.values
            .lock()
            .map(|map| map.get(key).cloned())
            .map_err(|_| CoreError::Secret("in-memory secret store lock poisoned".to_owned()))
    }

    fn set(&self, key: &str, value: &str) -> Result<(), CoreError> {
        self.values
            .lock()
            .map(|mut map| {
                map.insert(key.to_owned(), value.to_owned());
            })
            .map_err(|_| CoreError::Secret("in-memory secret store lock poisoned".to_owned()))
    }

    fn delete(&self, key: &str) -> Result<(), CoreError> {
        self.values
            .lock()
            .map(|mut map| {
                map.remove(key);
            })
            .map_err(|_| CoreError::Secret("in-memory secret store lock poisoned".to_owned()))
    }
}

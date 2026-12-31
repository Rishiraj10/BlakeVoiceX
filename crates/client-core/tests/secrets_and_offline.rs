//! Cloud-mode offline startup and secret-handling tests.
//!
//! These tests never reach the internet: every endpoint points at a closed loopback port so
//! requests fail fast with a network error. They verify that refresh tokens live only in the
//! [`SecretStore`], never inside `cache_dir`, and that demo mode never touches secrets at all.

use blakevoicex_client_core::{
    AuthView, ClientConfig, ClientHandle, CloudConfig, Command, ConnectionUiState, CoreError,
    MemorySecretStore, SecretStore, KEY_DEVICE_ID, KEY_DEVICE_SIGNING_KEY, KEY_REFRESH_TOKEN,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Temp cache directory removed on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let unique = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "bvx-cloud-{label}-{}-{unique}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp cache dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Wraps a [`MemorySecretStore`] and counts every access, so tests can prove demo mode never
/// reads or writes the secret store.
#[derive(Debug, Default)]
struct CountingSecretStore {
    inner: MemorySecretStore,
    accesses: AtomicUsize,
}

impl CountingSecretStore {
    fn accesses(&self) -> usize {
        self.accesses.load(Ordering::SeqCst)
    }

    fn bump(&self) {
        self.accesses.fetch_add(1, Ordering::SeqCst);
    }
}

impl SecretStore for CountingSecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, CoreError> {
        self.bump();
        self.inner.get(key)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), CoreError> {
        self.bump();
        self.inner.set(key, value)
    }

    fn delete(&self, key: &str) -> Result<(), CoreError> {
        self.bump();
        self.inner.delete(key)
    }
}

/// `CloudConfig` whose Worker and Firebase endpoints all point at a closed loopback port.
fn offline_cloud_config() -> CloudConfig {
    CloudConfig::new("http://127.0.0.1:9", "test-api-key")
        .with_firebase_endpoints("http://127.0.0.1:9", "http://127.0.0.1:9")
}

fn wait_for<F>(
    handle: &ClientHandle,
    timeout: Duration,
    what: &str,
    pred: F,
) -> Arc<blakevoicex_client_core::UiState>
where
    F: Fn(&blakevoicex_client_core::UiState) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let state = handle.state();
        if pred(&state) {
            return state;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {what}; last state: {state:#?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Collect every file below `dir` (recursively), returning `(path, bytes)` pairs.
fn read_all_files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let entries = match std::fs::read_dir(&current) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.push((path, bytes));
            }
        }
    }
    out
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn memory_secret_store_round_trips_and_deletes() {
    let store = MemorySecretStore::new();
    assert!(store.keys().is_empty());
    assert!(store.get(KEY_REFRESH_TOKEN).unwrap().is_none());
    store.set(KEY_REFRESH_TOKEN, "one").unwrap();
    store.set(KEY_REFRESH_TOKEN, "two").unwrap();
    assert_eq!(store.peek(KEY_REFRESH_TOKEN).as_deref(), Some("two"));
    assert_eq!(
        store.get(KEY_REFRESH_TOKEN).unwrap().as_deref(),
        Some("two")
    );
    assert_eq!(store.keys(), vec![KEY_REFRESH_TOKEN.to_owned()]);
    store.delete(KEY_REFRESH_TOKEN).unwrap();
    // Deleting a missing key is not an error.
    store.delete(KEY_REFRESH_TOKEN).unwrap();
    assert!(store.get(KEY_REFRESH_TOKEN).unwrap().is_none());
    assert!(store.keys().is_empty());
}

#[test]
fn cloud_without_refresh_token_starts_signed_out_and_writes_no_secrets() {
    let dir = TempDir::new("fresh");
    let secrets = Arc::new(MemorySecretStore::new());
    let mut client = ClientHandle::spawn(
        ClientConfig::cloud_with(offline_cloud_config(), dir.path()),
        secrets.clone() as Arc<dyn SecretStore>,
    )
    .expect("spawn cloud client");

    // Without a refresh token there is no network call: we land on SignedOut immediately.
    let state = wait_for(&client, Duration::from_secs(3), "SignedOut", |s| {
        matches!(
            s.auth,
            AuthView::SignedOut {
                busy: false,
                error: None,
                notice: None
            }
        )
    });
    assert_eq!(state.connection.state, ConnectionUiState::Disconnected);
    assert!(state.spaces.is_empty());
    assert!(
        secrets.keys().is_empty(),
        "no secrets should be written at startup"
    );
    assert!(client.state().auth == state.auth);
    client.shutdown();
}

#[test]
fn cloud_restore_failure_keeps_refresh_token_in_secret_store_only() {
    let dir = TempDir::new("restore");
    const REFRESH: &str = "rt-super-secret-refresh-token-XYZ-42";
    let secrets = Arc::new(MemorySecretStore::new());
    secrets.set(KEY_REFRESH_TOKEN, REFRESH).unwrap();

    let mut client = ClientHandle::spawn(
        ClientConfig::cloud_with(offline_cloud_config(), dir.path()),
        secrets.clone() as Arc<dyn SecretStore>,
    )
    .expect("spawn cloud client");

    // Restore tries to refresh with the stored token, fails on the unreachable endpoint, and
    // reports the error while staying signed out.
    let state = wait_for(&client, Duration::from_secs(15), "restore failure", |s| {
        matches!(
            &s.auth,
            AuthView::SignedOut {
                busy: false,
                error: Some(_),
                ..
            }
        )
    });
    let AuthView::SignedOut { error, notice, .. } = &state.auth else {
        unreachable!()
    };
    assert!(error.as_deref().map(|e| !e.is_empty()).unwrap_or(false));
    assert!(notice.is_none());
    assert!(state.me.is_none());
    assert_eq!(state.connection.state, ConnectionUiState::Disconnected);

    // A transient network failure keeps the refresh token so a later launch can retry.
    assert_eq!(secrets.peek(KEY_REFRESH_TOKEN).as_deref(), Some(REFRESH));

    // The token must never appear in any file under cache_dir (SQLite, WAL, fixtures, ...).
    let files = read_all_files(dir.path());
    for (path, bytes) in &files {
        assert!(
            !contains_bytes(bytes, REFRESH.as_bytes()),
            "refresh token leaked into cache file {}",
            path.display()
        );
        assert!(
            !contains_bytes(bytes, b"rt-super-secret"),
            "refresh token prefix leaked into cache file {}",
            path.display()
        );
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(
            !name.contains("rt-super-secret"),
            "token in file name {name}"
        );
    }
    // The cache database itself should have been created on its own thread.
    assert!(
        dir.path().join("cache.sqlite").exists(),
        "cache.sqlite should exist in cache_dir; found: {:?}",
        files.iter().map(|(p, _)| p).collect::<Vec<_>>()
    );

    // Signing out clears stored secrets.
    client.send(Command::SignOut).expect("queue sign out");
    wait_for(&client, Duration::from_secs(3), "sign out", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    while secrets.peek(KEY_REFRESH_TOKEN).is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        secrets.peek(KEY_REFRESH_TOKEN).is_none(),
        "SignOut must delete the stored refresh token"
    );
    assert!(secrets.peek(KEY_DEVICE_SIGNING_KEY).is_none());
    assert!(secrets.peek(KEY_DEVICE_ID).is_none());
    client.shutdown();
}

#[test]
fn demo_mode_never_touches_the_secret_store() {
    let dir = TempDir::new("demo-secrets");
    let secrets = Arc::new(CountingSecretStore::default());
    let mut client = ClientHandle::spawn(
        ClientConfig::demo(dir.path()),
        secrets.clone() as Arc<dyn SecretStore>,
    )
    .expect("spawn demo client");

    wait_for(&client, Duration::from_secs(3), "initial SignedOut", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    client
        .send(Command::SignIn {
            email: "mikey@example.com".into(),
            password: "demo1234".into(),
        })
        .expect("sign in");
    wait_for(&client, Duration::from_secs(3), "SignedIn", |s| {
        matches!(s.auth, AuthView::SignedIn { .. })
    });
    client
        .send(Command::SendMessage {
            text: "demo should not persist secrets".into(),
            reply_to: None,
        })
        .expect("send");
    wait_for(&client, Duration::from_secs(3), "message sent", |s| {
        s.messages
            .iter()
            .any(|m| m.text == "demo should not persist secrets")
    });
    client.send(Command::SignOut).expect("sign out");
    wait_for(&client, Duration::from_secs(3), "signed out", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    client.shutdown();
    assert_eq!(
        secrets.accesses(),
        0,
        "demo mode must never read or write the secret store"
    );
}

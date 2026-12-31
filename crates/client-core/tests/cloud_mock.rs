//! Cloud-mode integration test against an in-process mock Firebase + Worker HTTP server.
//!
//! Exercises the real reqwest/REST path without any external network: sign-in, username
//! selection, session snapshot, history fetch, mark-read, send + dedupe, transient failures
//! switching to backup, recovery, permanent failures + retry, voice control, and sign-out.

use blakevoicex_client_core::{
    AuthView, ChannelId, ChannelKind, ClientConfig, ClientHandle, CloudConfig, Command,
    ConnectionUiState, DeliveryState, MemorySecretStore, SecretStore, UiState, KEY_DEVICE_ID,
    KEY_DEVICE_SIGNING_KEY, KEY_REFRESH_TOKEN, NO_MEDIA_ENGINE_WARNING,
};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const USER_ID: &str = "u_cloud";
const SPACE_ID: &str = "sp_cloud";
const CH_GENERAL: &str = "ch_general";
const CH_LOUNGE: &str = "ch_lounge";
const REFRESH_TOKEN: &str = "refresh-token-initial-secret";
const ID_TOKEN: &str = "id-token-initial";
const API_KEY: &str = "test-api-key";
const SEED_MESSAGE_ID: &str = "m_seed_0001";
const SEED_MESSAGE_TEXT: &str = "Welcome to the mock cloud";
const PROTOCOL_VERSION: &str = "1";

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
            "bvx-mock-{label}-{}-{unique}-{nanos}",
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

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl RecordedRequest {
    fn path_only(&self) -> &str {
        self.path.split('?').next().unwrap_or("")
    }

    fn query(&self) -> &str {
        self.path.split_once('?').map(|(_, q)| q).unwrap_or("")
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|s| s.as_str())
    }
}

const SEND_OK: u8 = 0;
const SEND_TRANSIENT: u8 = 1;
const SEND_REJECT: u8 = 2;

struct MockState {
    requests: Mutex<Vec<RecordedRequest>>,
    messages: Mutex<Vec<serde_json::Value>>,
    send_mode: AtomicU8,
    require_username: AtomicBool,
    username_chosen: Mutex<Option<String>>,
    stop: AtomicBool,
}

impl MockState {
    fn new() -> Self {
        let seed = serde_json::json!({
            "id": SEED_MESSAGE_ID,
            "channel_id": CH_GENERAL,
            "author_id": "u_maya",
            "text": SEED_MESSAGE_TEXT,
            "reply_to": null,
            "created_at": now_ms() - 60_000,
            "edited_at": null,
            "signature": null,
            "attachments": [],
            "reactions": [],
        });
        Self {
            requests: Mutex::new(Vec::new()),
            messages: Mutex::new(vec![seed]),
            send_mode: AtomicU8::new(SEND_OK),
            require_username: AtomicBool::new(false),
            username_chosen: Mutex::new(None),
            stop: AtomicBool::new(false),
        }
    }

    fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().map(|r| r.clone()).unwrap_or_default()
    }

    fn current_username(&self) -> String {
        self.username_chosen
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| "mikey".to_owned())
    }
}

struct MockServer {
    addr: SocketAddr,
    state: Arc<MockState>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn api_error(status: u16, code: &str, message: &str) -> (u16, String) {
    (
        status,
        serde_json::json!({ "error": { "code": code, "message": message } }).to_string(),
    )
}

fn snapshot_json(state: &MockState) -> serde_json::Value {
    let username = state.current_username();
    let created_at = 1_700_000_000_000i64;
    serde_json::json!({
        "user": {
            "id": USER_ID,
            "username": username,
            "display_name": "Cloudy",
            "created_at": created_at,
        },
        "spaces": [{
            "id": SPACE_ID,
            "owner_id": USER_ID,
            "name": "Cloud HQ",
            "created_at": created_at,
        }],
        "channels": [
            {
                "id": CH_GENERAL,
                "space_id": SPACE_ID,
                "kind": "text",
                "name": "general",
                "topic": "cloud test channel",
                "position": 0,
                "created_at": created_at,
            },
            {
                "id": CH_LOUNGE,
                "space_id": SPACE_ID,
                "kind": "voice",
                "name": "Lounge",
                "topic": null,
                "position": 1,
                "created_at": created_at,
            },
        ],
        "members": [{
            "space_id": SPACE_ID,
            "user_id": USER_ID,
            "role_id": "role_owner",
            "nickname": null,
            "joined_at": created_at,
        }],
        "roles": [{
            "id": "role_owner",
            "space_id": SPACE_ID,
            "name": "Owner",
            "permissions": 1023u64,
            "position": 0,
            "is_default": false,
        }],
        "users": [
            {
                "id": USER_ID,
                "username": username,
                "display_name": "Cloudy",
                "created_at": created_at,
            },
            {
                "id": "u_maya",
                "username": "maya",
                "display_name": "Maya",
                "created_at": created_at,
            },
        ],
        "devices": [],
        "read_states": [],
        "presence": [
            { "user_id": USER_ID, "status": "online" },
            { "user_id": "u_maya", "status": "away" },
        ],
        "voice_states": [],
        "transport": [],
    })
}

fn route(state: &MockState, req: &RecordedRequest) -> (u16, String) {
    let method = req.method.as_str();
    let path = req.path_only();
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method, path) {
        ("POST", "/v1/accounts:signInWithPassword") | ("POST", "/v1/accounts:signUp") => {
            if !req.query().contains(&format!("key={API_KEY}")) {
                return api_error(400, "bad_request", "missing api key");
            }
            let body = req.json();
            let email = body["email"]
                .as_str()
                .unwrap_or("mikey@example.com")
                .to_owned();
            (
                200,
                serde_json::json!({
                    "idToken": ID_TOKEN,
                    "refreshToken": REFRESH_TOKEN,
                    "expiresIn": "3600",
                    "localId": "firebase-uid-1",
                    "email": email,
                })
                .to_string(),
            )
        }
        ("POST", "/v1/token") => {
            if req.json()["grant_type"] != "refresh_token" {
                return api_error(400, "bad_request", "expected refresh_token grant");
            }
            (
                200,
                serde_json::json!({
                    "id_token": "id-token-refreshed",
                    "refresh_token": "refresh-token-rotated",
                    "expires_in": "3600",
                    "user_id": "firebase-uid-1",
                    "email": "mikey@example.com",
                })
                .to_string(),
            )
        }
        ("POST", "/v1/accounts:sendOobCode") => {
            let body = req.json();
            if body["requestType"] != "PASSWORD_RESET" {
                return api_error(400, "bad_request", "expected PASSWORD_RESET");
            }
            (
                200,
                serde_json::json!({ "email": body["email"] }).to_string(),
            )
        }
        ("POST", "/v1/session") => {
            if req.header("authorization") != Some(&format!("Bearer {ID_TOKEN}")) {
                return api_error(401, "unauthorized", "bad bearer token");
            }
            if req.header("x-protocol-version") != Some(PROTOCOL_VERSION) {
                return api_error(400, "protocol_unsupported", "missing protocol version");
            }
            let body = req.json();
            if state.require_username.load(Ordering::SeqCst) {
                match body["username"].as_str() {
                    None => {
                        return api_error(409, "username_required", "Choose a username first.");
                    }
                    Some("taken") => {
                        return api_error(409, "username_taken", "That username is taken.");
                    }
                    Some(name) => {
                        if let Ok(mut guard) = state.username_chosen.lock() {
                            *guard = Some(name.to_owned());
                        }
                    }
                }
            }
            (
                200,
                serde_json::json!({ "created": false, "snapshot": snapshot_json(state) })
                    .to_string(),
            )
        }
        ("GET", "/v1/health") => (
            200,
            serde_json::json!({ "ok": true, "protocol_version": 1 }).to_string(),
        ),
        ("GET", "/v1/gateway") => {
            // The gateway WebSocket is not mocked; returning 503 exercises the reconnect path.
            api_error(503, "internal", "mock gateway offline")
        }
        ("GET", "/v1/channels/ch_general/messages") => {
            let messages = state.messages.lock().map(|m| m.clone()).unwrap_or_default();
            (
                200,
                serde_json::json!({
                    "messages": messages,
                    "has_more": false,
                    "next_before": null,
                })
                .to_string(),
            )
        }
        ("POST", "/v1/channels/ch_general/messages") => {
            match state.send_mode.load(Ordering::SeqCst) {
                SEND_TRANSIENT => {
                    return api_error(503, "internal", "mock worker temporarily unavailable");
                }
                SEND_REJECT => {
                    return api_error(400, "validation_failed", "mock rejected this message");
                }
                _ => {}
            }
            let body = req.json();
            let message = serde_json::json!({
                "id": body["id"],
                "channel_id": CH_GENERAL,
                "author_id": USER_ID,
                "text": body["text"],
                "reply_to": body["reply_to"],
                "created_at": now_ms(),
                "edited_at": null,
                "signature": body["signature"],
                "attachments": [],
                "reactions": [],
            });
            if let Ok(mut messages) = state.messages.lock() {
                messages.push(message.clone());
            }
            (200, message.to_string())
        }
        ("PUT", "/v1/channels/ch_general/read") => {
            let body = req.json();
            (
                200,
                serde_json::json!({
                    "user_id": USER_ID,
                    "channel_id": CH_GENERAL,
                    "last_read_message_id": body["message_id"],
                    "updated_at": now_ms(),
                })
                .to_string(),
            )
        }
        ("POST", "/v1/channels/ch_general/typing") => (204, String::new()),
        ("POST", "/v1/channels/ch_lounge/voice") => (
            200,
            serde_json::json!({
                "url": "wss://livekit.invalid",
                "room": "cloud-hq-lounge",
                "token": "livekit-token-1",
                "identity": USER_ID,
                "expires_at": now_ms() + 600_000,
                "can_publish": true,
                "can_share_screen": true,
            })
            .to_string(),
        ),
        ("PATCH", "/v1/channels/ch_lounge/voice") => (204, String::new()),
        ("DELETE", "/v1/channels/ch_lounge/voice") => (204, String::new()),
        ("POST", "/v1/spaces") => {
            let body = req.json();
            let space_id = "sp_created";
            let space = serde_json::json!({
                "id": space_id,
                "owner_id": USER_ID,
                "name": body["name"],
                "created_at": now_ms(),
            });
            let channel = serde_json::json!({
                "id": "ch_created_general",
                "space_id": space_id,
                "kind": "text",
                "name": "general",
                "topic": null,
                "position": 0,
                "created_at": now_ms(),
            });
            let role = serde_json::json!({
                "id": "role_created_owner",
                "space_id": space_id,
                "name": "Owner",
                "permissions": 1023u64,
                "position": 0,
                "is_default": false,
            });
            let member = serde_json::json!({
                "space_id": space_id,
                "user_id": USER_ID,
                "role_id": "role_created_owner",
                "nickname": null,
                "joined_at": now_ms(),
            });
            (
                200,
                serde_json::json!({
                    "space": space,
                    "channels": [channel],
                    "default_role": role,
                    "member": member,
                })
                .to_string(),
            )
        }
        ("POST", "/v1/dms") => {
            let body = req.json();
            let partner = body["user_id"].as_str().unwrap_or("u_maya");
            (
                200,
                serde_json::json!({
                    "id": format!("dm_{partner}"),
                    "space_id": null,
                    "kind": "dm",
                    "name": "Maya",
                    "topic": null,
                    "position": 0,
                    "created_at": now_ms(),
                })
                .to_string(),
            )
        }
        _ => {
            let _ = segments;
            api_error(
                404,
                "not_found",
                &format!("no mock route for {method} {path}"),
            )
        }
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn read_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 || buf.len() > 128 * 1024 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut parts = lines.next()?.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);
    Some(RecordedRequest {
        method,
        path,
        headers,
        body,
    })
}

fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        503 => "Service Unavailable",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn spawn_mock() -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    listener
        .set_nonblocking(true)
        .expect("non-blocking listener");
    let addr = listener.local_addr().expect("mock address");
    let state = Arc::new(MockState::new());
    let thread_state = state.clone();
    let handle = std::thread::spawn(move || {
        while !thread_state.stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    if let Some(request) = read_request(&mut stream) {
                        if let Ok(mut log) = thread_state.requests.lock() {
                            log.push(request.clone());
                        }
                        let (status, body) = route(&thread_state, &request);
                        let _ = write_response(&mut stream, status, &body);
                    }
                }
                Err(ref err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(3));
                }
                Err(_) => break,
            }
        }
    });
    MockServer {
        addr,
        state,
        handle: Some(handle),
    }
}

fn wait_for<F>(handle: &ClientHandle, timeout: Duration, what: &str, pred: F) -> Arc<UiState>
where
    F: Fn(&UiState) -> bool,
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

fn wait_for_request<F>(
    mock: &MockState,
    timeout: Duration,
    what: &str,
    pred: F,
) -> Vec<RecordedRequest>
where
    F: Fn(&RecordedRequest) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let all = mock.recorded();
        let matching: Vec<RecordedRequest> = all.iter().filter(|r| pred(r)).cloned().collect();
        if !matching.is_empty() {
            return matching;
        }
        if Instant::now() >= deadline {
            let seen: Vec<String> = all
                .iter()
                .map(|r| format!("{} {}", r.method, r.path))
                .collect();
            panic!("timed out waiting for request {what}; seen: {seen:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn wait_until<F>(timeout: Duration, what: &str, mut pred: F)
where
    F: FnMut() -> bool,
{
    let deadline = Instant::now() + timeout;
    while !pred() {
        if Instant::now() >= deadline {
            panic!("timed out waiting for {what}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn cloud_flow_against_mock_firebase_and_worker() {
    let dir = TempDir::new("flow");
    let mock = spawn_mock();
    mock.state.require_username.store(true, Ordering::SeqCst);
    let base = format!("http://{}", mock.addr);
    let cloud = CloudConfig::new(&base, API_KEY).with_firebase_endpoints(&base, &base);
    let secrets = Arc::new(MemorySecretStore::new());
    let mut client = ClientHandle::spawn(
        ClientConfig::cloud_with(cloud, dir.path()),
        secrets.clone() as Arc<dyn SecretStore>,
    )
    .expect("spawn cloud client");

    // 1. No stored refresh token: quick SignedOut without any network call.
    wait_for(&client, Duration::from_secs(3), "initial SignedOut", |s| {
        matches!(
            s.auth,
            AuthView::SignedOut {
                busy: false,
                error: None,
                notice: None
            }
        )
    });
    assert!(mock.state.recorded().is_empty());

    // 2. Sign in → Firebase REST succeeds, session asks for a username.
    client
        .send(Command::SignIn {
            email: "mikey@example.com".into(),
            password: "correct-horse".into(),
        })
        .expect("queue sign in");
    let needs = wait_for(&client, Duration::from_secs(5), "NeedsUsername", |s| {
        matches!(s.auth, AuthView::NeedsUsername { .. })
    });
    match &needs.auth {
        AuthView::NeedsUsername { email, busy, error } => {
            assert_eq!(email, "mikey@example.com");
            assert!(!busy);
            assert!(error.is_none());
        }
        other => panic!("unexpected auth: {other:?}"),
    }
    // Refresh token is only persisted once a session is established.
    assert!(secrets.peek(KEY_REFRESH_TOKEN).is_none());
    assert!(secrets.peek(KEY_DEVICE_SIGNING_KEY).is_some());
    assert!(secrets.peek(KEY_DEVICE_ID).is_some());
    let sign_in_req = wait_for_request(
        &mock.state,
        Duration::from_secs(2),
        "firebase sign in",
        |r| r.method == "POST" && r.path_only() == "/v1/accounts:signInWithPassword",
    );
    assert_eq!(sign_in_req[0].json()["returnSecureToken"], true);
    assert_eq!(sign_in_req[0].json()["email"], "mikey@example.com");
    let session_req = wait_for_request(
        &mock.state,
        Duration::from_secs(2),
        "session device registration",
        |r| r.method == "POST" && r.path_only() == "/v1/session",
    );
    let device = &session_req[0].json()["device"];
    assert_eq!(device["name"], "BlakeVoiceX Desktop");
    assert!(!device["public_key"].as_str().unwrap_or("").is_empty());
    assert_eq!(
        device["device_id"].as_str(),
        secrets.peek(KEY_DEVICE_ID).as_deref()
    );
    assert!(session_req[0].json()["username"].is_null());

    // 3. Taken username keeps NeedsUsername with an inline error (no signed-out screen).
    client
        .send(Command::SubmitUsername {
            username: "Taken".into(),
        })
        .expect("queue taken username");
    let taken = wait_for(&client, Duration::from_secs(5), "taken error", |s| {
        matches!(&s.auth, AuthView::NeedsUsername { error: Some(_), .. })
    });
    match &taken.auth {
        AuthView::NeedsUsername { email, error, .. } => {
            assert_eq!(email, "mikey@example.com");
            assert_eq!(error.as_deref(), Some("That username is taken."));
        }
        other => panic!("unexpected auth: {other:?}"),
    }
    assert!(secrets.peek(KEY_REFRESH_TOKEN).is_none());

    // 4. A fresh username completes setup and enters the workspace.
    client
        .send(Command::SubmitUsername {
            username: "Cloudy".into(),
        })
        .expect("queue username");
    let signed = wait_for(&client, Duration::from_secs(5), "SignedIn", |s| {
        matches!(s.auth, AuthView::SignedIn { .. })
    });
    match &signed.auth {
        AuthView::SignedIn {
            user_id,
            username,
            email,
        } => {
            assert_eq!(user_id.as_str(), USER_ID);
            assert_eq!(username, "cloudy");
            assert_eq!(email.as_deref(), Some("mikey@example.com"));
        }
        other => panic!("unexpected auth: {other:?}"),
    }
    assert_eq!(
        secrets.peek(KEY_REFRESH_TOKEN).as_deref(),
        Some(REFRESH_TOKEN)
    );
    // The refresh token lives in the SecretStore only, never inside cache_dir.
    for entry in std::fs::read_dir(dir.path())
        .expect("read cache dir")
        .flatten()
    {
        if let Ok(bytes) = std::fs::read(entry.path()) {
            assert!(
                !contains_bytes(&bytes, REFRESH_TOKEN.as_bytes()),
                "refresh token leaked into {}",
                entry.path().display()
            );
            assert!(
                !contains_bytes(&bytes, b"refresh-token-initial"),
                "refresh token prefix leaked into {}",
                entry.path().display()
            );
        }
    }

    // 5. Snapshot projection + history page loaded for the default channel.
    let workspace = wait_for(&client, Duration::from_secs(5), "seeded history", |s| {
        s.messages.iter().any(|m| m.text == SEED_MESSAGE_TEXT)
    });
    assert_eq!(workspace.spaces.len(), 1);
    assert_eq!(workspace.spaces[0].name, "Cloud HQ");
    let channel_names: Vec<&str> = workspace.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(channel_names, vec!["general", "Lounge"]);
    assert_eq!(workspace.channels[1].kind, ChannelKind::Voice);
    assert_eq!(workspace.active_channel, Some(ChannelId::new(CH_GENERAL)));
    assert_eq!(workspace.active_channel_name.as_deref(), Some("general"));
    assert_eq!(workspace.current_space_name.as_deref(), Some("Cloud HQ"));
    let seeded = workspace
        .messages
        .iter()
        .find(|m| m.id.as_str() == SEED_MESSAGE_ID)
        .expect("seed message");
    assert_eq!(seeded.author_name, "Maya");
    assert!(!seeded.is_own);
    assert_eq!(seeded.delivery, DeliveryState::Sent);
    assert_eq!(
        workspace.me.as_ref().map(|m| m.username.as_str()),
        Some("cloudy")
    );
    // Mark-read was pushed after loading the latest page.
    wait_for_request(&mock.state, Duration::from_secs(2), "mark read", |r| {
        r.method == "PUT" && r.path_only() == "/v1/channels/ch_general/read"
    });
    // Gateway handshake attempted with the required headers (WS itself is unmocked).
    let gateway = wait_for_request(
        &mock.state,
        Duration::from_secs(3),
        "gateway upgrade",
        |r| r.method == "GET" && r.path_only() == "/v1/gateway",
    );
    assert_eq!(
        gateway[0].header("authorization"),
        Some(&*format!("Bearer {ID_TOKEN}"))
    );
    assert_eq!(
        gateway[0].header("x-protocol-version"),
        Some(PROTOCOL_VERSION)
    );
    assert_eq!(
        gateway[0].header("x-device-id"),
        secrets.peek(KEY_DEVICE_ID).as_deref()
    );
    assert!(gateway[0].query().contains("since="));
    // The gateway is offline in the mock, so the UI reports reconnecting (not Online).
    wait_for(
        &client,
        Duration::from_secs(3),
        "gateway reconnecting",
        |s| {
            matches!(
                s.connection.state,
                ConnectionUiState::Reconnecting | ConnectionUiState::Connecting
            )
        },
    );

    // 6. Send a message over REST: echo → Sent.
    client
        .send(Command::SendMessage {
            text: "hello over mock REST".into(),
            reply_to: None,
        })
        .expect("queue send");
    let sent = wait_for(&client, Duration::from_secs(5), "message sent", |s| {
        s.messages
            .iter()
            .any(|m| m.text == "hello over mock REST" && m.delivery == DeliveryState::Sent)
    });
    let first_msg = sent
        .messages
        .iter()
        .find(|m| m.text == "hello over mock REST")
        .expect("sent message")
        .clone();
    assert!(first_msg.is_own && first_msg.can_edit && first_msg.can_delete);
    let post_matches = |r: &RecordedRequest, id: &str| {
        r.method == "POST"
            && r.path_only() == "/v1/channels/ch_general/messages"
            && r.json()["id"] == id
    };
    let posted = wait_for_request(&mock.state, Duration::from_secs(2), "POST message", |r| {
        post_matches(r, first_msg.id.as_str())
    });
    assert_eq!(posted[0].json()["text"], "hello over mock REST");
    assert_eq!(
        posted[0].header("authorization"),
        Some(&*format!("Bearer {ID_TOKEN}"))
    );
    assert_eq!(posted[0].header("content-type"), Some("application/json"));

    // 7. Transient failures (503) → retries with backoff → local Backup after 3 failures.
    mock.state.send_mode.store(SEND_TRANSIENT, Ordering::SeqCst);
    client
        .send(Command::SendMessage {
            text: "sent while the worker is down".into(),
            reply_to: None,
        })
        .expect("queue offline send");
    let backup = wait_for(
        &client,
        Duration::from_secs(20),
        "backup after failures",
        |s| {
            s.connection.state == ConnectionUiState::Backup
                && s.messages
                    .iter()
                    .any(|m| m.text == "sent while the worker is down")
        },
    );
    let offline_msg = backup
        .messages
        .iter()
        .find(|m| m.text == "sent while the worker is down")
        .expect("offline echo")
        .clone();
    assert_eq!(offline_msg.delivery, DeliveryState::Pending);
    assert!(backup
        .connection
        .detail
        .as_deref()
        .map(|d| !d.is_empty())
        .unwrap_or(false));
    assert!(backup
        .connection
        .transport
        .iter()
        .any(|t| t.path == blakevoicex_client_core::TransportPath::P2p));
    let failed_attempts = wait_for_request(
        &mock.state,
        Duration::from_secs(20),
        "third failed attempt",
        |r| post_matches(r, offline_msg.id.as_str()),
    );
    // Wait until the mock has actually recorded at least 3 attempts for this id.
    wait_until(Duration::from_secs(20), "three send attempts", || {
        mock.state
            .recorded()
            .iter()
            .filter(|r| post_matches(r, offline_msg.id.as_str()))
            .count()
            >= 3
    });
    assert!(failed_attempts.len() >= 1);
    // While in backup the message stays visible and unsent.
    assert!(mock
        .state
        .messages
        .lock()
        .unwrap()
        .iter()
        .all(|m| m["id"] != offline_msg.id.as_str()));

    // 8. Worker recovers: the same message id is retried and delivered exactly once.
    mock.state.send_mode.store(SEND_OK, Ordering::SeqCst);
    let recovered = wait_for(&client, Duration::from_secs(25), "recovered message", |s| {
        s.messages
            .iter()
            .any(|m| m.id == offline_msg.id && m.delivery == DeliveryState::Sent)
    });
    assert!(recovered.connection.state != ConnectionUiState::Backup);
    let attempts = mock.state.recorded();
    let matching: Vec<_> = attempts
        .iter()
        .filter(|r| post_matches(r, offline_msg.id.as_str()))
        .collect();
    assert!(
        matching.len() >= 4,
        "expected retries with a stable id, got {}",
        matching.len()
    );
    let stored = mock
        .state
        .messages
        .lock()
        .unwrap()
        .iter()
        .filter(|m| m["id"] == offline_msg.id.as_str())
        .count();
    assert_eq!(
        stored, 1,
        "retries must reuse the message id so the server dedupes"
    );

    // 9. Permanent validation failure → Failed(reason), then RetryMessage re-sends it.
    mock.state.send_mode.store(SEND_REJECT, Ordering::SeqCst);
    client
        .send(Command::SendMessage {
            text: "this one is rejected".into(),
            reply_to: None,
        })
        .expect("queue rejected send");
    let failed = wait_for(&client, Duration::from_secs(5), "failed delivery", |s| {
        s.messages.iter().any(|m| {
            m.text == "this one is rejected" && matches!(m.delivery, DeliveryState::Failed(_))
        })
    });
    let rejected = failed
        .messages
        .iter()
        .find(|m| m.text == "this one is rejected")
        .expect("rejected echo")
        .clone();
    match &rejected.delivery {
        DeliveryState::Failed(reason) => assert!(reason.contains("mock rejected this message")),
        other => panic!("expected Failed, got {other:?}"),
    }
    // Failed messages cannot be edited or reacted to, but can be retried or deleted.
    assert!(!rejected.can_edit);
    mock.state.send_mode.store(SEND_OK, Ordering::SeqCst);
    client
        .send(Command::RetryMessage {
            message_id: rejected.id.clone(),
        })
        .expect("queue retry");
    wait_for(
        &client,
        Duration::from_secs(5),
        "retried message sent",
        |s| {
            s.messages
                .iter()
                .any(|m| m.id == rejected.id && m.delivery == DeliveryState::Sent)
        },
    );

    // 10. Cloud voice: token acquired, honest warning, flags PATCHed, leave sends DELETE.
    let lounge = ChannelId::new(CH_LOUNGE);
    client
        .send(Command::JoinVoice {
            channel_id: lounge.clone(),
        })
        .expect("queue voice join");
    let voice = wait_for(&client, Duration::from_secs(5), "cloud voice joined", |s| {
        s.voice.connected
    });
    assert!(!voice.voice.simulated);
    assert_eq!(voice.voice.channel_id.as_ref(), Some(&lounge));
    assert_eq!(voice.voice.channel_name.as_deref(), Some("Lounge"));
    assert_eq!(
        voice.voice.warning.as_deref(),
        Some(NO_MEDIA_ENGINE_WARNING)
    );
    assert!(voice.voice.participants.iter().any(|p| p.is_me));
    assert_eq!(voice.active_channel.as_ref(), Some(&lounge));

    client
        .send(Command::SetMuted { muted: true })
        .expect("queue mute");
    wait_for(&client, Duration::from_secs(3), "cloud muted", |s| {
        s.voice.muted
    });
    let patches = wait_for_request(&mock.state, Duration::from_secs(3), "voice PATCH", |r| {
        r.method == "PATCH" && r.path_only() == "/v1/channels/ch_lounge/voice"
    });
    assert_eq!(
        patches.last().map(|r| r.json()["muted"].clone()),
        Some(serde_json::json!(true))
    );

    client.send(Command::LeaveVoice).expect("queue leave voice");
    wait_for(&client, Duration::from_secs(3), "cloud voice left", |s| {
        !s.voice.connected
    });
    wait_for_request(&mock.state, Duration::from_secs(3), "voice DELETE", |r| {
        r.method == "DELETE" && r.path_only() == "/v1/channels/ch_lounge/voice"
    });

    // 11. Create space + open DM through the REST client.
    client
        .send(Command::CreateSpace {
            name: "Side Cloud".into(),
        })
        .expect("queue create space");
    wait_for(
        &client,
        Duration::from_secs(5),
        "cloud space created",
        |s| {
            s.spaces.iter().any(|sp| sp.name == "Side Cloud")
                && s.current_space_name.as_deref() == Some("Side Cloud")
        },
    );
    client
        .send(Command::CreateDm {
            user_id: blakevoicex_client_core::UserId::new("u_maya"),
        })
        .expect("queue create dm");
    wait_for(&client, Duration::from_secs(5), "cloud dm opened", |s| {
        s.dms.iter().any(|c| c.id.as_str() == "dm_u_maya")
    });

    // 12. Sign out clears in-memory state and the secret store.
    client.send(Command::SignOut).expect("queue sign out");
    let out = wait_for(&client, Duration::from_secs(5), "signed out", |s| {
        matches!(&s.auth, AuthView::SignedOut { error: None, .. })
    });
    assert!(out.spaces.is_empty());
    assert!(out.messages.is_empty());
    assert_eq!(out.connection.state, ConnectionUiState::Disconnected);
    wait_until(Duration::from_secs(3), "secret store cleared", || {
        secrets.peek(KEY_REFRESH_TOKEN).is_none()
            && secrets.peek(KEY_DEVICE_SIGNING_KEY).is_none()
            && secrets.peek(KEY_DEVICE_ID).is_none()
    });
    client.shutdown();
}

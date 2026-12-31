//! Firebase Authentication REST client and token management.
//!
//! Only the refresh token is persisted (via [`SecretStore`], key `"refresh_token"`). The ID
//! token and its expiry stay in memory and are refreshed automatically when close to expiry.

use crate::config::CloudConfig;
use crate::error::CoreError;
use crate::secrets::{SecretStore, KEY_REFRESH_TOKEN};
use crate::util::now_ms;
use blakevoicex_protocol::ErrorCode;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, RwLock};

/// Refresh the ID token when it expires within this many milliseconds.
const REFRESH_MARGIN_MS: i64 = 120_000;

/// In-memory Firebase tokens.
#[derive(Clone, Debug)]
pub struct FirebaseTokens {
    /// Firebase ID token used as `Authorization: Bearer`.
    pub id_token: String,
    /// Long-lived refresh token.
    pub refresh_token: String,
    /// Absolute expiry (Unix ms).
    pub expires_at_ms: i64,
    /// Firebase local id (uid).
    pub user_id: Option<String>,
    /// Account email when returned by Firebase.
    pub email: Option<String>,
}

impl FirebaseTokens {
    /// True when the token expires within the refresh margin.
    pub fn needs_refresh(&self, now: i64) -> bool {
        self.expires_at_ms.saturating_sub(now) <= REFRESH_MARGIN_MS
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityResponse {
    #[serde(default)]
    id_token: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<String>,
    #[serde(default)]
    local_id: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SecureTokenResponse {
    #[serde(default)]
    id_token: String,
    #[serde(default)]
    refresh_token: String,
    #[serde(default)]
    expires_in: Option<String>,
    #[serde(default)]
    user_id: Option<String>,
    #[serde(default)]
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
struct FirebaseErrorEnvelope {
    #[serde(default)]
    error: Option<FirebaseErrorBody>,
}

#[derive(Debug, Deserialize)]
struct FirebaseErrorBody {
    #[serde(default)]
    message: Option<String>,
}

fn parse_expires_in(raw: Option<&str>) -> i64 {
    raw.and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|s| *s > 0)
        .unwrap_or(3600)
        * 1000
}

/// Map a Firebase error response body to a friendly [`CoreError`].
pub fn parse_firebase_error(status: u16, body: &str) -> CoreError {
    let code = serde_json::from_str::<FirebaseErrorEnvelope>(body)
        .ok()
        .and_then(|env| env.error)
        .and_then(|err| err.message)
        .unwrap_or_default();
    let code_upper = code.to_ascii_uppercase();
    let message = if code_upper.contains("EMAIL_NOT_FOUND")
        || code_upper.contains("INVALID_PASSWORD")
        || code_upper.contains("INVALID_LOGIN_CREDENTIALS")
        || code_upper.contains("INVALID_EMAIL") && code_upper.contains("CREDENTIAL")
    {
        "Incorrect email or password.".to_owned()
    } else if code_upper.contains("EMAIL_EXISTS") {
        "An account with this email already exists. Try signing in.".to_owned()
    } else if code_upper.contains("WEAK_PASSWORD") {
        "Password must be at least 6 characters.".to_owned()
    } else if code_upper.contains("INVALID_EMAIL") || code_upper.contains("MISSING_EMAIL") {
        "That email address doesn't look valid.".to_owned()
    } else if code_upper.contains("USER_DISABLED") {
        "This account has been disabled.".to_owned()
    } else if code_upper.contains("TOO_MANY_ATTEMPTS") {
        "Too many attempts. Please try again in a few minutes.".to_owned()
    } else if code_upper.contains("INVALID_REFRESH_TOKEN")
        || code_upper.contains("TOKEN_EXPIRED")
        || code_upper.contains("INVALID_GRANT")
        || code_upper.contains("USER_NOT_FOUND")
        || code_upper.contains("USER_TOKEN_EXPIRED")
    {
        "Your session has expired. Please sign in again.".to_owned()
    } else if code_upper.contains("OPERATION_NOT_ALLOWED")
        || code_upper.contains("PASSWORD_LOGIN_DISABLED")
    {
        "Email/password sign-in is not enabled for this Firebase project.".to_owned()
    } else if status == 429 {
        "Too many attempts. Please try again in a few minutes.".to_owned()
    } else if let Some(stripped) = code.strip_prefix("EMAIL_NOT_FOUND") {
        format!("Account error: {stripped}")
    } else if !code.is_empty() {
        format!("Authentication failed ({code}).")
    } else {
        format!("Authentication failed (HTTP {status}).")
    };
    CoreError::Auth(message)
}

fn firebase_error_code(status: u16, body: &str) -> String {
    serde_json::from_str::<FirebaseErrorEnvelope>(body)
        .ok()
        .and_then(|env| env.error)
        .and_then(|err| err.message)
        .unwrap_or_default()
        .to_ascii_uppercase()
}

fn is_invalid_refresh(status: u16, body: &str) -> bool {
    let code = firebase_error_code(status, body);
    code.contains("INVALID_REFRESH_TOKEN")
        || code.contains("TOKEN_EXPIRED")
        || code.contains("INVALID_GRANT")
        || code.contains("USER_NOT_FOUND")
        || code.contains("USER_DISABLED")
}

async fn send_json(request: reqwest::RequestBuilder) -> Result<(u16, String), CoreError> {
    let response = request
        .send()
        .await
        .map_err(|e| CoreError::Network(format!("authentication request failed: {e}")))?;
    let status = response.status().as_u16();
    let body = response
        .text()
        .await
        .map_err(|e| CoreError::Network(format!("could not read authentication response: {e}")))?;
    Ok((status, body))
}

/// Firebase REST authentication + token holder.
pub struct FirebaseAuth {
    http: reqwest::Client,
    api_key: String,
    identity_base: String,
    securetoken_base: String,
    google_client_id: Option<String>,
    google_client_secret: Option<String>,
    secrets: Arc<dyn SecretStore>,
    tokens: RwLock<Option<FirebaseTokens>>,
}

impl std::fmt::Debug for FirebaseAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FirebaseAuth")
            .field("identity_base", &self.identity_base)
            .finish_non_exhaustive()
    }
}

impl FirebaseAuth {
    /// Create an auth client for a cloud configuration.
    pub fn new(cloud: &CloudConfig, secrets: Arc<dyn SecretStore>, http: reqwest::Client) -> Self {
        Self {
            http,
            api_key: cloud.firebase_api_key.clone(),
            identity_base: cloud
                .firebase_identity_base_url
                .trim_end_matches('/')
                .to_owned(),
            securetoken_base: cloud
                .firebase_securetoken_base_url
                .trim_end_matches('/')
                .to_owned(),
            google_client_id: cloud.google_client_id.clone(),
            google_client_secret: cloud.google_client_secret.clone(),
            secrets,
            tokens: RwLock::new(None),
        }
    }

    /// True when a Google OAuth Desktop Client ID is configured.
    pub fn has_google_oauth(&self) -> bool {
        self.google_client_id
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    }

    /// The refresh token currently stored in the secret store, if any.
    pub fn stored_refresh_token(&self) -> Result<Option<String>, CoreError> {
        self.secrets
            .get(KEY_REFRESH_TOKEN)
            .map_err(|e| CoreError::Secret(e.to_string()))
    }

    /// Delete the persisted refresh token.
    pub fn delete_stored_refresh_token(&self) -> Result<(), CoreError> {
        self.secrets
            .delete(KEY_REFRESH_TOKEN)
            .map_err(|e| CoreError::Secret(e.to_string()))
    }

    /// Clear in-memory tokens.
    pub fn clear_memory(&self) {
        if let Ok(mut guard) = self.tokens.write() {
            *guard = None;
        }
    }

    /// Snapshot of the current in-memory tokens.
    pub fn current_tokens(&self) -> Option<FirebaseTokens> {
        self.tokens.read().ok().and_then(|guard| guard.clone())
    }

    /// The account email known to this session, if any.
    pub fn known_email(&self) -> Option<String> {
        self.current_tokens().and_then(|t| t.email)
    }

    /// Sign in with email + password.
    pub async fn sign_in(&self, email: &str, password: &str) -> Result<FirebaseTokens, CoreError> {
        let url = format!(
            "{}/v1/accounts:signInWithPassword?key={}",
            self.identity_base, self.api_key
        );
        let body = serde_json::json!({
            "email": email,
            "password": password,
            "returnSecureToken": true,
        });
        let (status, text) = send_json(self.http.post(&url).json(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(parse_firebase_error(status, &text));
        }
        let parsed: IdentityResponse = serde_json::from_str(&text)
            .map_err(|e| CoreError::Auth(format!("unexpected sign-in response: {e}")))?;
        self.finish_identity(parsed, Some(email.to_owned()))
    }

    /// Create a new Firebase account.
    pub async fn sign_up(&self, email: &str, password: &str) -> Result<FirebaseTokens, CoreError> {
        let url = format!(
            "{}/v1/accounts:signUp?key={}",
            self.identity_base, self.api_key
        );
        let body = serde_json::json!({
            "email": email,
            "password": password,
            "returnSecureToken": true,
        });
        let (status, text) = send_json(self.http.post(&url).json(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(parse_firebase_error(status, &text));
        }
        let parsed: IdentityResponse = serde_json::from_str(&text)
            .map_err(|e| CoreError::Auth(format!("unexpected sign-up response: {e}")))?;
        self.finish_identity(parsed, Some(email.to_owned()))
    }

    fn finish_identity(
        &self,
        parsed: IdentityResponse,
        fallback_email: Option<String>,
    ) -> Result<FirebaseTokens, CoreError> {
        let id_token = parsed.id_token.filter(|t| !t.is_empty()).ok_or_else(|| {
            CoreError::Auth("Authentication response did not include a token.".to_owned())
        })?;
        let refresh_token = parsed
            .refresh_token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| {
                CoreError::Auth(
                    "Authentication response did not include a refresh token.".to_owned(),
                )
            })?;
        let tokens = FirebaseTokens {
            id_token,
            refresh_token,
            expires_at_ms: now_ms() + parse_expires_in(parsed.expires_in.as_deref()),
            user_id: parsed.local_id,
            email: parsed.email.or(fallback_email),
        };
        self.store_tokens(tokens.clone())?;
        Ok(tokens)
    }

    fn store_tokens(&self, tokens: FirebaseTokens) -> Result<(), CoreError> {
        if let Ok(mut guard) = self.tokens.write() {
            *guard = Some(tokens);
        }
        Ok(())
    }

    /// Persist the refresh token. Called once a session is established (or needs a username).
    pub fn persist_refresh_token(&self, refresh_token: &str) -> Result<(), CoreError> {
        self.secrets
            .set(KEY_REFRESH_TOKEN, refresh_token)
            .map_err(|e| CoreError::Secret(e.to_string()))
    }

    /// Refresh using the given refresh token (also updates and persists the rotated token).
    pub async fn refresh_with(&self, refresh_token: &str) -> Result<FirebaseTokens, CoreError> {
        let url = format!("{}/v1/token?key={}", self.securetoken_base, self.api_key);
        let body = serde_json::json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
        });
        let (status, text) = send_json(self.http.post(&url).json(&body)).await?;
        if !(200..300).contains(&status) {
            if is_invalid_refresh(status, &text) {
                return Err(CoreError::Api(blakevoicex_protocol::ApiError::new(
                    ErrorCode::InvalidToken,
                    "Your session has expired. Please sign in again.",
                )));
            }
            return Err(parse_firebase_error(status, &text));
        }
        let parsed: SecureTokenResponse = serde_json::from_str(&text)
            .map_err(|e| CoreError::Auth(format!("unexpected token refresh response: {e}")))?;
        if parsed.id_token.is_empty() {
            return Err(CoreError::Auth(
                "Token refresh returned no ID token.".to_owned(),
            ));
        }
        let rotated = if parsed.refresh_token.is_empty() {
            refresh_token.to_owned()
        } else {
            parsed.refresh_token
        };
        let previous = self.current_tokens();
        let tokens = FirebaseTokens {
            id_token: parsed.id_token,
            refresh_token: rotated,
            expires_at_ms: now_ms() + parse_expires_in(parsed.expires_in.as_deref()),
            user_id: parsed
                .user_id
                .or_else(|| previous.as_ref().and_then(|t| t.user_id.clone())),
            email: parsed
                .email
                .or_else(|| previous.as_ref().and_then(|t| t.email.clone())),
        };
        let _ = self.persist_refresh_token(&tokens.refresh_token);
        self.store_tokens(tokens.clone())?;
        Ok(tokens)
    }

    /// Return a valid ID token, refreshing it first when it is close to expiry.
    pub async fn ensure_id_token(&self) -> Result<String, CoreError> {
        let current = self
            .current_tokens()
            .ok_or_else(|| CoreError::Auth("Not signed in.".to_owned()))?;
        if !current.needs_refresh(now_ms()) {
            return Ok(current.id_token);
        }
        let refreshed = self.refresh_with(&current.refresh_token).await?;
        Ok(refreshed.id_token)
    }

    /// Force a refresh (used after a 401) and return the new ID token.
    pub async fn force_refresh(&self) -> Result<String, CoreError> {
        let current = self
            .current_tokens()
            .ok_or_else(|| CoreError::Auth("Not signed in.".to_owned()))?;
        let refreshed = self.refresh_with(&current.refresh_token).await?;
        Ok(refreshed.id_token)
    }

    /// Send a password reset email.
    pub async fn send_password_reset(&self, email: &str) -> Result<(), CoreError> {
        let url = format!(
            "{}/v1/accounts:sendOobCode?key={}",
            self.identity_base, self.api_key
        );
        let body = serde_json::json!({
            "requestType": "PASSWORD_RESET",
            "email": email,
        });
        let (status, text) = send_json(self.http.post(&url).json(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(parse_firebase_error(status, &text));
        }
        Ok(())
    }

    /// Sign in with Google using RFC 8252 desktop OAuth 2.0 PKCE loopback, then exchange the
    /// Google ID token with Firebase `accounts:signInWithIdp`.
    pub async fn sign_in_with_google(&self) -> Result<FirebaseTokens, CoreError> {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        use rand::RngCore;
        use sha2::{Digest, Sha256};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let client_id = self
            .google_client_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                CoreError::Config(
                    "BLAKEVOICEX_GOOGLE_CLIENT_ID is not set. Add your Google OAuth Desktop Client ID to sign in."
                        .to_owned(),
                )
            })?
            .to_owned();

        let mut verifier_bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut verifier_bytes);
        let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
        let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));

        let mut state_bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut state_bytes);
        let expected_state = URL_SAFE_NO_PAD.encode(state_bytes);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| CoreError::Network(format!("could not open local login callback: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| CoreError::Network(format!("could not read local callback port: {e}")))?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");

        let auth_url = url::Url::parse_with_params(
            "https://accounts.google.com/o/oauth2/v2/auth",
            &[
                ("client_id", client_id.as_str()),
                ("redirect_uri", redirect_uri.as_str()),
                ("response_type", "code"),
                ("scope", "openid email profile"),
                ("code_challenge", code_challenge.as_str()),
                ("code_challenge_method", "S256"),
                ("state", expected_state.as_str()),
                ("prompt", "select_account"),
            ],
        )
        .map_err(|e| CoreError::Config(format!("could not build Google OAuth URL: {e}")))?;

        open_system_browser(auth_url.as_str())?;

        // Wait up to 3 minutes for the loopback redirect (skipping favicon probes).
        let code = tokio::time::timeout(std::time::Duration::from_secs(180), async {
            loop {
                let (mut stream, _) = listener
                    .accept()
                    .await
                    .map_err(|e| CoreError::Network(format!("login callback failed: {e}")))?;
                let mut buf = [0u8; 4096];
                let n = stream
                    .read(&mut buf)
                    .await
                    .map_err(|e| CoreError::Network(format!("could not read login callback: {e}")))?;
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let target = first_line.split_whitespace().nth(1).unwrap_or("");
                if target.starts_with("/favicon") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await;
                    continue;
                }
                let parsed = parse_oauth_callback(target, &expected_state);
                let (status_line, heading, detail) = match &parsed {
                    Ok(_) => (
                        "200 OK",
                        "Signed in to BlakeVoiceX",
                        "You can close this browser tab and return to the app.",
                    ),
                    Err(err) => ("400 Bad Request", "Sign-in failed", err.as_str()),
                };
                let html = format!(
                    "<!doctype html><html><head><meta charset='utf-8'><title>BlakeVoiceX</title></head>\
                    <body style='background:#17191F;color:#F2F4F8;font-family:Segoe UI,sans-serif;\
                    display:flex;align-items:center;justify-content:center;height:100vh;margin:0'>\
                    <div style='background:#222630;border:1px solid #343A46;border-radius:10px;\
                    padding:28px 32px;max-width:420px;text-align:center'>\
                    <h2 style='margin:0 0 8px;color:#7189F5'>{heading}</h2>\
                    <p style='margin:0;color:#A8AFBD;font-size:14px'>{detail}</p>\
                    </div></body></html>"
                );
                let reply = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                    html.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.flush().await;
                return parsed.map_err(CoreError::Auth);
            }
        })
        .await
        .map_err(|_| CoreError::Auth("Google sign-in timed out. Please try again.".to_owned()))??;

        let form_body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("client_id", &client_id)
                .append_pair("code", &code)
                .append_pair("code_verifier", &code_verifier)
                .append_pair("redirect_uri", &redirect_uri)
                .append_pair("grant_type", "authorization_code");
            if let Some(secret) = self
                .google_client_secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                form.append_pair("client_secret", secret);
            }
            form.finish()
        };

        let (tok_status, tok_text) = send_json(
            self.http
                .post("https://oauth2.googleapis.com/token")
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(form_body),
        )
        .await?;
        if !(200..300).contains(&tok_status) {
            return Err(CoreError::Auth(format!(
                "Google token exchange failed (HTTP {tok_status}). Check your Desktop OAuth client ID/secret."
            )));
        }
        #[derive(Deserialize)]
        struct GoogleTokenResponse {
            #[serde(default)]
            id_token: Option<String>,
        }
        let google_tokens: GoogleTokenResponse = serde_json::from_str(&tok_text)
            .map_err(|e| CoreError::Auth(format!("unexpected Google token response: {e}")))?;
        let google_id_token = google_tokens
            .id_token
            .filter(|t| !t.is_empty())
            .ok_or_else(|| CoreError::Auth("Google did not return an ID token.".to_owned()))?;

        let idp_url = format!(
            "{}/v1/accounts:signInWithIdp?key={}",
            self.identity_base, self.api_key
        );
        let post_body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("id_token", &google_id_token)
            .append_pair("providerId", "google.com")
            .finish();
        let body = serde_json::json!({
            "postBody": post_body,
            "requestUri": "http://127.0.0.1",
            "returnIdpCredential": true,
            "returnSecureToken": true,
        });
        let (status, text) = send_json(self.http.post(&idp_url).json(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(parse_firebase_error(status, &text));
        }
        let parsed: IdentityResponse = serde_json::from_str(&text).map_err(|e| {
            CoreError::Auth(format!("unexpected Firebase Google sign-in response: {e}"))
        })?;
        self.finish_identity(parsed, None)
    }
}

fn parse_oauth_callback(target: &str, expected_state: &str) -> Result<String, String> {
    let full = format!("http://127.0.0.1{target}");
    let url = url::Url::parse(&full).map_err(|_| "Invalid OAuth callback URL.".to_owned())?;
    let mut code = None;
    let mut state = None;
    let mut error = None;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" => code = Some(v.into_owned()),
            "state" => state = Some(v.into_owned()),
            "error" => error = Some(v.into_owned()),
            _ => {}
        }
    }
    if let Some(err) = error {
        return Err(if err == "access_denied" {
            "Google sign-in was cancelled.".to_owned()
        } else {
            format!("Google sign-in error: {err}")
        });
    }
    if state.as_deref() != Some(expected_state) {
        return Err("OAuth state mismatch. Please retry sign-in.".to_owned());
    }
    code.filter(|c| !c.is_empty())
        .ok_or_else(|| "Google callback did not include an authorization code.".to_owned())
}

fn open_system_browser(url: &str) -> Result<(), CoreError> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("rundll32.exe")
            .arg("url.dll,FileProtocolHandler")
            .arg(url)
            .spawn()
            .map_err(|e| {
                CoreError::Auth(format!("could not open browser for Google sign-in: {e}"))
            })?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
        Err(CoreError::Auth(
            "Browser launch for Google sign-in is only configured on Windows.".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firebase_errors_are_mapped_to_friendly_messages() {
        let err =
            parse_firebase_error(400, r#"{"error":{"code":400,"message":"EMAIL_NOT_FOUND"}}"#);
        assert_eq!(err.user_message(), "Incorrect email or password.");

        let err = parse_firebase_error(
            400,
            r#"{"error":{"code":400,"message":"INVALID_PASSWORD"}}"#,
        );
        assert_eq!(err.user_message(), "Incorrect email or password.");

        let err = parse_firebase_error(400, r#"{"error":{"code":400,"message":"EMAIL_EXISTS"}}"#);
        assert!(err.user_message().contains("already exists"));

        let err = parse_firebase_error(400, r#"{"error":{"code":400,"message":"TOKEN_EXPIRED"}}"#);
        assert!(is_invalid_refresh(
            400,
            r#"{"error":{"message":"TOKEN_EXPIRED"}}"#
        ));
        assert!(err.user_message().contains("expired"));

        let err = parse_firebase_error(500, "not json");
        assert!(err.user_message().contains("HTTP 500"));
    }

    #[test]
    fn expiry_margin_triggers_refresh() {
        let tokens = FirebaseTokens {
            id_token: "x".into(),
            refresh_token: "y".into(),
            expires_at_ms: 1_000_000,
            user_id: None,
            email: None,
        };
        assert!(!tokens.needs_refresh(1_000_000 - 300_000));
        assert!(tokens.needs_refresh(1_000_000 - 60_000));
    }

    #[test]
    fn oauth_callback_parses_code_and_validates_state() {
        let ok = parse_oauth_callback("/callback?code=abc123&state=xyz", "xyz");
        assert_eq!(ok.unwrap(), "abc123");

        let bad_state = parse_oauth_callback("/callback?code=abc123&state=wrong", "xyz");
        assert!(bad_state.unwrap_err().contains("state mismatch"));

        let cancelled = parse_oauth_callback("/callback?error=access_denied&state=xyz", "xyz");
        assert!(cancelled.unwrap_err().contains("cancelled"));
    }
}

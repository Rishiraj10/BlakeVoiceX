//! Firebase ID-token verification at the Worker edge using Web Crypto (RS256).
//!
//! The Worker verifies the token, enforces a verified email, then forwards the request to
//! the Durable Object with trusted internal `x-auth-user-id` / `x-auth-email` headers.
//! Any client-supplied `x-auth-*` headers are stripped before forwarding.

use crate::http::AppError;
use crate::util::env_var;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use js_sys::futures::JsFuture;
use js_sys::{Array, Object, Reflect};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashMap;
use wasm_bindgen::{JsCast, JsValue};
use worker::{Env, Fetch, Request, Url};

pub const GOOGLE_JWKS_URL: &str =
    "https://www.googleapis.com/service_accounts/v1/jwk/securetoken@system.gserviceaccount.com";
const AUTH_HEADER: &str = "authorization";
const INTERNAL_USER_HEADER: &str = "x-auth-user-id";
const INTERNAL_EMAIL_HEADER: &str = "x-auth-email";

#[derive(Clone, Debug)]
pub struct AuthContext {
    pub user_id: String,
    pub email: Option<String>,
}

#[derive(Clone, Debug)]
struct JwksCache {
    expires_at_ms: i64,
    keys: HashMap<String, String>,
}

thread_local! {
    static JWKS_CACHE: RefCell<Option<JwksCache>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JwkSet {
    #[serde(default)]
    keys: Vec<Jwk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Jwk {
    #[serde(default)]
    kid: String,
    #[serde(default)]
    kty: String,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default)]
    r#use: Option<String>,
    // Keep the complete JWK so Web Crypto can import it directly.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Jwk {
    fn to_json(&self) -> String {
        let mut map = self.extra.clone();
        map.insert("kid".into(), serde_json::Value::String(self.kid.clone()));
        map.insert("kty".into(), serde_json::Value::String(self.kty.clone()));
        if let Some(alg) = &self.alg {
            map.insert("alg".into(), serde_json::Value::String(alg.clone()));
        }
        if let Some(use_) = &self.r#use {
            map.insert("use".into(), serde_json::Value::String(use_.clone()));
        }
        serde_json::Value::Object(map).to_string()
    }
}

fn now_ms() -> i64 {
    js_sys::Date::now() as i64
}

fn decode_segment(part: &str) -> Result<Vec<u8>, AppError> {
    URL_SAFE_NO_PAD
        .decode(part.trim_end_matches('='))
        .map_err(|_| AppError::invalid_token("malformed token encoding"))
}

fn parse_max_age(cache_control: Option<&str>) -> i64 {
    let Some(cc) = cache_control else {
        return 3_600;
    };
    for part in cc.split(',') {
        let piece = part.trim();
        if let Some(rest) = piece.strip_prefix("max-age=") {
            if let Ok(secs) = rest.trim().parse::<i64>() {
                return secs.clamp(60, 86_400);
            }
        }
    }
    3_600
}

/// Fetch (or reuse) Google's Firebase signing keys. Returns (keys by kid, from_fresh_fetch).
async fn load_jwks(force_refresh: bool) -> Result<(HashMap<String, String>, bool), AppError> {
    let now = now_ms();
    if !force_refresh {
        if let Some(cached) = JWKS_CACHE.with(|c| c.borrow().clone()) {
            if now < cached.expires_at_ms {
                return Ok((cached.keys, false));
            }
        }
    }

    let url: Url = GOOGLE_JWKS_URL
        .parse()
        .map_err(|_| AppError::internal("invalid Google JWKS URL"))?;
    let mut resp = Fetch::Url(url)
        .send()
        .await
        .map_err(|_| AppError::internal("unable to fetch Firebase signing keys"))?;
    if resp.status_code() != 200 {
        return Err(AppError::internal(format!(
            "Google signing keys endpoint returned HTTP {}",
            resp.status_code()
        )));
    }
    let cache_control = resp.headers().get("cache-control").ok().flatten();
    let max_age_ms = parse_max_age(cache_control.as_deref()).saturating_mul(1_000);
    let set: JwkSet = resp
        .json()
        .await
        .map_err(|_| AppError::internal("invalid Firebase signing keys response"))?;
    let mut keys = HashMap::new();
    for jwk in set.keys {
        if jwk.kid.is_empty() {
            continue;
        }
        if jwk.kty != "RSA" {
            continue;
        }
        if let Some(alg) = &jwk.alg {
            if alg != "RS256" {
                continue;
            }
        }
        if let Some(use_) = &jwk.r#use {
            if use_ != "sig" {
                continue;
            }
        }
        keys.insert(jwk.kid.clone(), jwk.to_json());
    }
    if keys.is_empty() {
        return Err(AppError::internal(
            "Firebase signing keys response contained no usable keys",
        ));
    }
    let fetched_at_ms = now_ms();
    JWKS_CACHE.with(|c| {
        *c.borrow_mut() = Some(JwksCache {
            expires_at_ms: fetched_at_ms.saturating_add(max_age_ms),
            keys: keys.clone(),
        });
    });
    Ok((keys, true))
}

async fn jwk_for_kid(kid: &str) -> Result<String, AppError> {
    let (keys, fresh) = load_jwks(false).await?;
    if let Some(jwk) = keys.get(kid) {
        return Ok(jwk.clone());
    }
    if fresh {
        return Err(AppError::invalid_token(
            "token signing key is not recognized",
        ));
    }
    let (keys, _) = load_jwks(true).await?;
    keys.get(kid)
        .cloned()
        .ok_or_else(|| AppError::invalid_token("token signing key is not recognized"))
}

fn js_error(context: &str, err: JsValue) -> AppError {
    worker::console_error!("{context}: {err:?}");
    AppError::invalid_token(context)
}

async fn verify_rs256(
    jwk_json: &str,
    signing_input: &str,
    signature: &[u8],
) -> Result<bool, AppError> {
    let subtle = crate::util::crypto()?.subtle();

    let jwk_value =
        js_sys::JSON::parse(jwk_json).map_err(|e| js_error("could not parse signing key", e))?;
    let jwk_obj = Object::from(jwk_value);

    let algorithm = Object::new();
    Reflect::set(
        &algorithm,
        &JsValue::from_str("name"),
        &JsValue::from_str("RSASSA-PKCS1-v1_5"),
    )
    .map_err(|e| js_error("could not build import algorithm", e))?;
    Reflect::set(
        &algorithm,
        &JsValue::from_str("hash"),
        &JsValue::from_str("SHA-256"),
    )
    .map_err(|e| js_error("could not build import algorithm", e))?;
    let usages = Array::of1(&JsValue::from_str("verify"));

    let import_promise = subtle
        .import_key_with_object("jwk", &jwk_obj, &algorithm, false, &usages)
        .map_err(|_| AppError::internal("could not import Firebase signing key"))?;
    let key_value = JsFuture::from(import_promise)
        .await
        .map_err(|_| AppError::internal("could not import Firebase signing key"))?;
    let key: web_sys::CryptoKey = key_value
        .dyn_into()
        .map_err(|_| AppError::internal("imported signing key has an unexpected type"))?;

    let verify_promise = subtle
        .verify_with_str_and_u8_array_and_u8_array(
            "RSASSA-PKCS1-v1_5",
            &key,
            signature,
            signing_input.as_bytes(),
        )
        .map_err(|_| AppError::internal("could not verify token signature"))?;
    let result = JsFuture::from(verify_promise)
        .await
        .map_err(|_| AppError::internal("could not verify token signature"))?;
    Ok(result.as_bool().unwrap_or(false))
}

fn is_local_host(req: &Request) -> bool {
    let Ok(url) = req.url() else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_matches(['[', ']']).to_ascii_lowercase();
    matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1")
}

fn bearer_token(req: &Request) -> Result<String, AppError> {
    let raw = req
        .headers()
        .get(AUTH_HEADER)
        .ok()
        .flatten()
        .ok_or_else(|| {
            AppError::unauthorized("missing Authorization: Bearer <Firebase ID token>")
        })?;
    let value = raw.trim();
    let Some(token) = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
    else {
        return Err(AppError::invalid_token(
            "Authorization header must use the Bearer scheme",
        ));
    };
    let token = token.trim();
    if token.is_empty() {
        return Err(AppError::invalid_token("bearer token is empty"));
    }
    Ok(token.to_owned())
}

fn dev_bypass_context(token: &str) -> AuthContext {
    // `dev:<user_id>[:<email>]` lets local tests impersonate users; anything else maps to dev-user.
    if let Some(rest) = token.strip_prefix("dev:") {
        let mut parts = rest.splitn(2, ':');
        let user_id = parts.next().unwrap_or("").trim();
        let email = parts.next().map(str::trim).filter(|e| !e.is_empty());
        if !user_id.is_empty() {
            return AuthContext {
                user_id: user_id.to_owned(),
                email: email.map(str::to_owned),
            };
        }
    }
    AuthContext {
        user_id: "dev-user".to_owned(),
        email: Some("dev@localhost".to_owned()),
    }
}

fn validate_claims(
    payload: &serde_json::Value,
    project_id: &str,
    now_secs: i64,
) -> Result<AuthContext, AppError> {
    let bad = |msg: &str| AppError::invalid_token(msg);

    let exp = payload
        .get("exp")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| bad("token is missing a numeric exp claim"))?;
    if now_secs >= exp {
        return Err(bad("token has expired"));
    }
    let iat = payload
        .get("iat")
        .and_then(serde_json::Value::as_i64)
        .ok_or_else(|| bad("token is missing a numeric iat claim"))?;
    if iat > now_secs + 300 {
        return Err(bad("token iat is in the future"));
    }
    if iat > exp {
        return Err(bad("token iat is after exp"));
    }

    let aud = payload
        .get("aud")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| bad("token is missing an aud claim"))?;
    if aud != project_id {
        return Err(bad("token audience does not match this project"));
    }
    let expected_iss = format!("https://securetoken.google.com/{project_id}");
    let iss = payload
        .get("iss")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| bad("token is missing an iss claim"))?;
    if iss != expected_iss {
        return Err(bad("token issuer does not match this project"));
    }

    let sub = payload
        .get("sub")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("token is missing a non-empty sub claim"))?;

    if payload
        .get("email_verified")
        .and_then(serde_json::Value::as_bool)
        != Some(true)
    {
        return Err(AppError::email_not_verified(
            "a verified email address is required",
        ));
    }
    let email = payload
        .get("email")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    Ok(AuthContext {
        user_id: sub.to_owned(),
        email,
    })
}

/// Authenticate a request as a Firebase user (or local dev-bypass user).
pub async fn authenticate(req: &Request, env: &Env) -> Result<AuthContext, AppError> {
    let token = bearer_token(req)?;

    if env_var(env, "DEV_AUTH_BYPASS").as_deref() == Some("1") {
        if is_local_host(req) {
            return Ok(dev_bypass_context(&token));
        }
        worker::console_warn!(
            "DEV_AUTH_BYPASS=1 is set but the request host is not localhost; ignoring bypass"
        );
    }

    let project_id = env_var(env, "FIREBASE_PROJECT_ID")
        .ok_or_else(|| AppError::internal("FIREBASE_PROJECT_ID is not configured on the Worker"))?;

    let mut parts = token.split('.');
    let (Some(header_part), Some(payload_part), Some(signature_part), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(AppError::invalid_token("ID token must have three segments"));
    };
    let header_bytes = decode_segment(header_part)?;
    let payload_bytes = decode_segment(payload_part)?;
    let signature = decode_segment(signature_part)?;

    let header: serde_json::Value = serde_json::from_slice(&header_bytes)
        .map_err(|_| AppError::invalid_token("token header is not valid JSON"))?;
    if header.get("alg").and_then(serde_json::Value::as_str) != Some("RS256") {
        return Err(AppError::invalid_token("token algorithm must be RS256"));
    }
    let kid = header
        .get("kid")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::invalid_token("token header is missing kid"))?;

    let payload: serde_json::Value = serde_json::from_slice(&payload_bytes)
        .map_err(|_| AppError::invalid_token("token payload is not valid JSON"))?;

    // Validate cheap claims before doing remote key lookup / crypto.
    let now_secs = now_ms() / 1000;
    let context = validate_claims(&payload, &project_id, now_secs)?;

    let jwk_json = jwk_for_kid(kid).await?;
    let signing_input = format!("{header_part}.{payload_part}");
    let valid = verify_rs256(&jwk_json, &signing_input, &signature).await?;
    if !valid {
        return Err(AppError::invalid_token("token signature is invalid"));
    }
    Ok(context)
}

/// Remove any client-supplied internal auth headers.
pub fn strip_internal_auth_headers(headers: &worker::Headers) {
    let keys: Vec<String> = headers
        .keys()
        .filter(|k| k.to_ascii_lowercase().starts_with("x-auth-"))
        .collect();
    for key in keys {
        let _ = headers.delete(&key);
    }
}

pub fn set_internal_auth_headers(
    headers: &worker::Headers,
    ctx: &AuthContext,
) -> Result<(), AppError> {
    headers
        .set(INTERNAL_USER_HEADER, &ctx.user_id)
        .map_err(|_| AppError::internal("could not set internal auth header"))?;
    match &ctx.email {
        Some(email) => {
            headers
                .set(INTERNAL_EMAIL_HEADER, email)
                .map_err(|_| AppError::internal("could not set internal auth header"))?;
        }
        None => {
            let _ = headers.delete(INTERNAL_EMAIL_HEADER);
        }
    }
    Ok(())
}

pub const INTERNAL_USER_HEADER_NAME: &str = INTERNAL_USER_HEADER;
pub const INTERNAL_EMAIL_HEADER_NAME: &str = INTERNAL_EMAIL_HEADER;

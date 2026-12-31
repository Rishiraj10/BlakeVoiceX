//! LiveKit token minting and webhook verification (HS256), kept pure for host tests.

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// Default LiveKit access-token lifetime: 15 minutes.
pub const LIVEKIT_TOKEN_TTL_SECS: i64 = 15 * 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MintedToken {
    pub token: String,
    pub expires_at: i64,
    pub room: String,
    pub can_publish: bool,
    pub can_share_screen: bool,
}

fn sign_hs256(secret: &str, signing_input: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(signing_input.as_bytes());
    URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

fn verify_hs256(secret: &str, signing_input: &str, signature: &str) -> Result<Vec<u8>, String> {
    let sig_bytes = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| "malformed signature".to_owned())?;
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(signing_input.as_bytes());
    mac.verify_slice(&sig_bytes)
        .map_err(|_| "signature mismatch".to_owned())?;
    Ok(sig_bytes)
}

/// Mint a LiveKit access token.
///
/// `can_speak` maps to microphone publishing, `can_share_screen` to screen-share publishing.
/// The LiveKit `canPublish` grant is true when either is allowed; when only one is allowed
/// `canPublishSources` restricts publication to that source.
#[allow(clippy::too_many_arguments)]
pub fn mint_livekit_token(
    api_key: &str,
    api_secret: &str,
    identity: &str,
    name: &str,
    room: &str,
    can_speak: bool,
    can_share_screen: bool,
    now_secs: i64,
    ttl_secs: i64,
) -> Result<MintedToken, String> {
    if api_key.trim().is_empty() || api_secret.is_empty() {
        return Err("LiveKit API key/secret is empty".to_owned());
    }
    if identity.trim().is_empty() {
        return Err("identity is empty".to_owned());
    }
    if room.trim().is_empty() {
        return Err("room is empty".to_owned());
    }
    if ttl_secs <= 0 {
        return Err("token lifetime must be positive".to_owned());
    }
    let can_publish = can_speak || can_share_screen;
    let exp = now_secs.saturating_add(ttl_secs);
    let mut video = serde_json::Map::new();
    video.insert("roomJoin".into(), Value::Bool(true));
    video.insert("room".into(), Value::String(room.to_owned()));
    video.insert("canPublish".into(), Value::Bool(can_publish));
    video.insert("canSubscribe".into(), Value::Bool(true));
    video.insert("canPublishData".into(), Value::Bool(true));
    if can_speak != can_share_screen {
        let source = if can_speak {
            "microphone"
        } else {
            "screen_share"
        };
        video.insert("canPublishSources".into(), json!([source]));
    }

    let header = json!({"alg": "HS256", "typ": "JWT"});
    let payload = json!({
        "iss": api_key,
        "sub": identity,
        "name": if name.trim().is_empty() { identity } else { name },
        "nbf": now_secs,
        "exp": exp,
        "video": Value::Object(video),
    });
    let header_b64 =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).map_err(|e| e.to_string())?);
    let payload_b64 =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).map_err(|e| e.to_string())?);
    let signing_input = format!("{header_b64}.{payload_b64}");
    let signature = sign_hs256(api_secret, &signing_input);
    Ok(MintedToken {
        token: format!("{signing_input}.{signature}"),
        expires_at: exp,
        room: room.to_owned(),
        can_publish,
        can_share_screen,
    })
}

fn decode_jwt(token: &str) -> Result<(Value, Value, String, String), String> {
    let mut parts = token.split('.');
    let (Some(header_b64), Some(payload_b64), Some(sig_b64), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err("token must have three dot-separated parts".to_owned());
    };
    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|_| "malformed token header".to_owned())?;
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| "malformed token payload".to_owned())?;
    let header: Value = serde_json::from_slice(&header_bytes)
        .map_err(|_| "invalid token header JSON".to_owned())?;
    let payload: Value = serde_json::from_slice(&payload_bytes)
        .map_err(|_| "invalid token payload JSON".to_owned())?;
    Ok((
        header,
        payload,
        format!("{header_b64}.{payload_b64}"),
        sig_b64.to_owned(),
    ))
}

/// Verify an HS256 JWT and return its payload.
pub fn verify_livekit_jwt(
    api_secret: &str,
    token: &str,
    now_secs: i64,
    leeway_secs: i64,
) -> Result<Value, String> {
    if api_secret.is_empty() {
        return Err("LiveKit API secret is empty".to_owned());
    }
    let (header, payload, signing_input, signature) = decode_jwt(token)?;
    if header.get("alg").and_then(Value::as_str) != Some("HS256") {
        return Err("unsupported JWT algorithm".to_owned());
    }
    verify_hs256(api_secret, &signing_input, &signature)?;
    if let Some(exp) = payload.get("exp").and_then(Value::as_i64) {
        if exp.saturating_add(leeway_secs) < now_secs {
            return Err("token expired".to_owned());
        }
    }
    if let Some(nbf) = payload.get("nbf").and_then(Value::as_i64) {
        if nbf > now_secs.saturating_add(leeway_secs) {
            return Err("token not yet valid".to_owned());
        }
    }
    Ok(payload)
}

/// Base64 (standard, padded) SHA-256 digest as used by LiveKit's webhook `sha256` claim.
pub fn body_sha256_claim(body: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(body))
}

/// Verify a LiveKit webhook: `Authorization: Bearer <jwt>`, HS256 signature, and the
/// token's `sha256` claim must equal the digest of the raw request body.
pub fn verify_livekit_webhook(
    api_secret: &str,
    authorization: Option<&str>,
    raw_body: &[u8],
    now_secs: i64,
) -> Result<Value, String> {
    let header = authorization.ok_or_else(|| "missing Authorization header".to_owned())?;
    let token = header
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| header.trim().strip_prefix("bearer "))
        .unwrap_or(header.trim())
        .trim();
    if token.is_empty() {
        return Err("missing webhook token".to_owned());
    }
    let payload = verify_livekit_jwt(api_secret, token, now_secs, 60)?;
    let claimed = payload
        .get("sha256")
        .and_then(Value::as_str)
        .ok_or_else(|| "webhook token is missing its sha256 claim".to_owned())?;
    let expected = body_sha256_claim(raw_body);
    if claimed != expected {
        return Err("webhook body hash does not match token".to_owned());
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_part(token: &str, idx: usize) -> Value {
        let part = token.split('.').nth(idx).unwrap();
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
    }

    #[test]
    fn minted_livekit_token_has_required_claims_and_valid_signature() {
        let t = mint_livekit_token(
            "devkey",
            "secret123",
            "firebase-uid",
            "mikey",
            "voice-chan1",
            true,
            true,
            1_700_000_000,
            LIVEKIT_TOKEN_TTL_SECS,
        )
        .unwrap();
        assert_eq!(t.expires_at, 1_700_000_900);
        assert_eq!(t.room, "voice-chan1");
        assert!(t.token.split('.').count() == 3);
        let header = decode_part(&t.token, 0);
        assert_eq!(header["alg"], "HS256");
        assert_eq!(header["typ"], "JWT");
        let payload = decode_part(&t.token, 1);
        assert_eq!(payload["iss"], "devkey");
        assert_eq!(payload["sub"], "firebase-uid");
        assert_eq!(payload["name"], "mikey");
        assert_eq!(payload["nbf"], 1_700_000_000);
        assert_eq!(payload["exp"], 1_700_000_900);
        assert_eq!(payload["video"]["roomJoin"], true);
        assert_eq!(payload["video"]["room"], "voice-chan1");
        assert_eq!(payload["video"]["canPublish"], true);
        assert_eq!(payload["video"]["canSubscribe"], true);
        assert_eq!(payload["video"]["canPublishData"], true);
        assert!(payload["video"].get("canPublishSources").is_none());
        let verified = verify_livekit_jwt("secret123", &t.token, 1_700_000_100, 0).unwrap();
        assert_eq!(verified["sub"], "firebase-uid");
        assert!(verify_livekit_jwt("wrong", &t.token, 1_700_000_100, 0).is_err());
        assert!(verify_livekit_jwt("secret123", &t.token, 1_700_001_000, 0).is_err());
    }

    #[test]
    fn partial_permissions_restrict_publish_sources() {
        let share_only =
            mint_livekit_token("k", "s", "u", "n", "voice-c", false, true, 100, 900).unwrap();
        assert!(share_only.can_publish);
        assert!(share_only.can_share_screen);
        let payload = decode_part(&share_only.token, 1);
        assert_eq!(payload["video"]["canPublish"], true);
        assert_eq!(
            payload["video"]["canPublishSources"],
            json!(["screen_share"])
        );

        let speak_only =
            mint_livekit_token("k", "s", "u", "n", "voice-c", true, false, 100, 900).unwrap();
        let payload = decode_part(&speak_only.token, 1);
        assert_eq!(payload["video"]["canPublishSources"], json!(["microphone"]));

        let listen_only =
            mint_livekit_token("k", "s", "u", "n", "voice-c", false, false, 100, 900).unwrap();
        let payload = decode_part(&listen_only.token, 1);
        assert_eq!(payload["video"]["canPublish"], false);
    }

    #[test]
    fn webhook_verification_checks_hash_and_signature() {
        let body = br#"{"event":"participant_left","room":{"name":"voice-c1"},"participant":{"identity":"u1"}}"#;
        let now = 1_700_000_000;
        let payload = json!({
            "iss": "devkey",
            "nbf": now - 5,
            "exp": now + 300,
            "sha256": body_sha256_claim(body),
        });
        let header_b64 = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
        let payload_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&payload).unwrap());
        let input = format!("{header_b64}.{payload_b64}");
        let token = format!("{input}.{}", sign_hs256("secret123", &input));
        let auth = format!("Bearer {token}");

        let verified = verify_livekit_webhook("secret123", Some(&auth), body, now).unwrap();
        assert_eq!(verified["sha256"], body_sha256_claim(body));
        assert!(verify_livekit_webhook("secret123", Some(&auth), b"tampered", now).is_err());
        assert!(verify_livekit_webhook("wrong", Some(&auth), body, now).is_err());
        assert!(verify_livekit_webhook("secret123", None, body, now).is_err());
        assert!(verify_livekit_webhook("secret123", Some(&auth), body, now + 400).is_err());
    }
}

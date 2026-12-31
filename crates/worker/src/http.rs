//! HTTP helpers: JSON responses, error mapping, request parsing.

use blakevoicex_protocol::{ApiErrorBody, ErrorCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use worker::{Request, Response};

#[derive(Clone, Debug)]
pub struct AppError {
    pub status: u16,
    pub code: ErrorCode,
    pub message: String,
}

impl AppError {
    pub fn new(status: u16, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(400, ErrorCode::BadRequest, message)
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(400, ErrorCode::ValidationFailed, message)
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(401, ErrorCode::Unauthorized, message)
    }

    pub fn invalid_token(message: impl Into<String>) -> Self {
        Self::new(401, ErrorCode::InvalidToken, message)
    }

    pub fn email_not_verified(message: impl Into<String>) -> Self {
        Self::new(403, ErrorCode::EmailNotVerified, message)
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(403, ErrorCode::Forbidden, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, ErrorCode::NotFound, message)
    }

    pub fn conflict(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(409, code, message)
    }

    pub fn payload_too_large(message: impl Into<String>) -> Self {
        Self::new(413, ErrorCode::PayloadTooLarge, message)
    }

    pub fn protocol_unsupported(message: impl Into<String>) -> Self {
        Self::new(426, ErrorCode::ProtocolUnsupported, message)
    }

    pub fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(429, ErrorCode::RateLimited, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(500, ErrorCode::Internal, message)
    }

    pub fn voice_unavailable(message: impl Into<String>) -> Self {
        Self::new(503, ErrorCode::VoiceUnavailable, message)
    }

    pub fn into_response(self) -> Response {
        let body = ApiErrorBody::new(self.code, self.message);
        error_response(self.status, &body)
    }
}

impl From<worker::Error> for AppError {
    fn from(err: worker::Error) -> Self {
        worker::console_error!("internal worker error: {err}");
        AppError::internal("internal server error")
    }
}

fn error_response(status: u16, body: &ApiErrorBody) -> Response {
    match Response::builder().with_status(status).from_json(body) {
        Ok(resp) => resp,
        Err(_) => Response::builder()
            .with_status(status)
            .fixed(br#"{"error":{"code":"internal","message":"failed to encode error"}}"#.to_vec()),
    }
}

pub fn json_response<T: Serialize>(status: u16, value: &T) -> Result<Response, AppError> {
    Response::builder()
        .with_status(status)
        .from_json(value)
        .map_err(AppError::from)
}

pub fn empty_response(status: u16) -> Result<Response, AppError> {
    Ok(Response::builder().with_status(status).empty())
}

pub async fn read_json<T: DeserializeOwned>(req: &mut Request) -> Result<T, AppError> {
    let text = req
        .text()
        .await
        .map_err(|_| AppError::bad_request("request body could not be read"))?;
    serde_json::from_str::<T>(&text)
        .map_err(|e| AppError::bad_request(format!("invalid JSON body: {e}")))
}

pub fn header(req: &Request, name: &str) -> Option<String> {
    req.headers()
        .get(name)
        .ok()
        .flatten()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decode a path segment. Unlike form decoding, `+` stays a plus.
pub fn percent_decode(input: &str) -> Result<String, AppError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(AppError::bad_request("malformed percent encoding in path"));
            }
            let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) else {
                return Err(AppError::bad_request("malformed percent encoding in path"));
            };
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| AppError::bad_request("path is not valid UTF-8"))
}

/// Percent-decoded path segments (without the leading empty segment).
pub fn path_segments(req: &Request) -> Result<Vec<String>, AppError> {
    let url = req
        .url()
        .map_err(|_| AppError::bad_request("invalid request URL"))?;
    let mut out = Vec::new();
    for seg in url.path_segments().into_iter().flatten() {
        out.push(percent_decode(seg)?);
    }
    Ok(out)
}

pub fn query_param(req: &Request, key: &str) -> Option<String> {
    let url = req.url().ok()?;
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

/// Require a protocol version when one is supplied (header or `?v=`).
/// Missing version is treated as the current version for backward compatibility.
pub fn check_protocol_version(req: &Request) -> Result<(), AppError> {
    let supplied = header(req, blakevoicex_protocol::PROTOCOL_VERSION_HEADER)
        .map(|v| ("X-Protocol-Version", v))
        .or_else(|| query_param(req, "v").map(|v| ("v", v)));
    if let Some((source, raw)) = supplied {
        let parsed = raw.trim().parse::<u16>().ok();
        let supported = parsed
            .map(blakevoicex_protocol::protocol_version_supported)
            .unwrap_or(false);
        if !supported {
            return Err(AppError::protocol_unsupported(format!(
                "unsupported protocol version in {source}: '{raw}' (this server supports version {})",
                blakevoicex_protocol::PROTOCOL_VERSION
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decoding_keeps_plus_and_decodes_utf8() {
        assert_eq!(percent_decode("%F0%9F%91%8D").unwrap(), "👍");
        assert_eq!(percent_decode("a+b").unwrap(), "a+b");
        assert!(percent_decode("%ZZ").is_err());
        assert!(percent_decode("%2").is_err());
    }
}

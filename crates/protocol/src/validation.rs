//! Server-side validation helpers. The UI may call them for instant feedback, but the Worker
//! always validates again before storing anything.

use crate::constants::{
    MAX_CHANNEL_NAME_CHARS, MAX_EMOJI_CHARS, MAX_FILENAME_CHARS, MAX_MESSAGE_CHARS,
    MAX_ROLE_NAME_CHARS, MAX_SPACE_NAME_CHARS, MAX_USERNAME_CHARS, MIN_USERNAME_CHARS,
};
use crate::ProtocolError;
use base64::Engine as _;

fn invalid(message: impl Into<String>) -> ProtocolError {
    ProtocolError::Validation(message.into())
}

fn char_count(s: &str) -> usize {
    s.chars().count()
}

fn contains_disallowed_control(s: &str, allow_newline_tab: bool) -> bool {
    s.chars().any(|c| {
        if allow_newline_tab && (c == '\n' || c == '\t') {
            false
        } else {
            c.is_control()
        }
    })
}

/// Normalize and validate a username. Usernames are lowercase ASCII and unique
/// case-insensitively. Allowed characters: `a-z`, `0-9`, `_`, `.`, `-`.
pub fn normalize_username(raw: &str) -> Result<String, ProtocolError> {
    let username = raw.trim().to_ascii_lowercase();
    let count = char_count(&username);
    if !(MIN_USERNAME_CHARS..=MAX_USERNAME_CHARS).contains(&count) {
        return Err(invalid(format!(
            "username must be {MIN_USERNAME_CHARS}-{MAX_USERNAME_CHARS} characters"
        )));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '.' | '-'))
    {
        return Err(invalid(
            "username may only contain letters, digits, '.', '_' and '-'",
        ));
    }
    if username.starts_with('.') || username.ends_with('.') || username.contains("..") {
        return Err(invalid(
            "username cannot start or end with '.' or contain '..'",
        ));
    }
    Ok(username)
}

/// Validate a space name, returning it trimmed.
pub fn normalize_space_name(raw: &str) -> Result<String, ProtocolError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(invalid("space name cannot be empty"));
    }
    if char_count(name) > MAX_SPACE_NAME_CHARS {
        return Err(invalid(format!(
            "space name must be at most {MAX_SPACE_NAME_CHARS} characters"
        )));
    }
    if contains_disallowed_control(name, false) {
        return Err(invalid("space name contains control characters"));
    }
    Ok(name.to_owned())
}

/// Validate a role name, returning it trimmed.
pub fn normalize_role_name(raw: &str) -> Result<String, ProtocolError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(invalid("role name cannot be empty"));
    }
    if char_count(name) > MAX_ROLE_NAME_CHARS {
        return Err(invalid(format!(
            "role name must be at most {MAX_ROLE_NAME_CHARS} characters"
        )));
    }
    if contains_disallowed_control(name, false) {
        return Err(invalid("role name contains control characters"));
    }
    Ok(name.to_owned())
}

/// Normalize a text/voice channel name: trimmed, lowercased, whitespace collapsed to `-`,
/// leading `#` removed, spaces replaced with `-`.
pub fn normalize_channel_name(raw: &str) -> Result<String, ProtocolError> {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    if trimmed.is_empty() {
        return Err(invalid("channel name cannot be empty"));
    }
    if contains_disallowed_control(trimmed, false) {
        return Err(invalid("channel name contains control characters"));
    }
    let mut out = String::new();
    let mut last_dash = false;
    for c in trimmed.chars() {
        let c = if c.is_whitespace() { '-' } else { c };
        if c == '-' {
            if last_dash {
                continue;
            }
            last_dash = true;
            out.push('-');
        } else if c.is_ascii_alphanumeric() || c == '_' {
            last_dash = false;
            out.push(c.to_ascii_lowercase());
        } else {
            return Err(invalid(
                "channel name may only contain letters, digits, spaces, '-' and '_'",
            ));
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        return Err(invalid("channel name cannot be empty"));
    }
    if char_count(&out) > MAX_CHANNEL_NAME_CHARS {
        return Err(invalid(format!(
            "channel name must be at most {MAX_CHANNEL_NAME_CHARS} characters"
        )));
    }
    Ok(out)
}

/// Validate and lightly normalize message text. HTML is never interpreted; it is displayed as
/// literal text and only the Markdown subset in [`crate::markdown`] is styled.
pub fn normalize_message_text(raw: &str) -> Result<String, ProtocolError> {
    // Normalize CRLF/CR line endings so signatures are stable across platforms.
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed_end = normalized.trim_end();
    if trimmed_end.trim().is_empty() {
        return Err(invalid("message cannot be empty"));
    }
    if char_count(trimmed_end) > MAX_MESSAGE_CHARS {
        return Err(invalid(format!(
            "message must be at most {MAX_MESSAGE_CHARS} characters"
        )));
    }
    if contains_disallowed_control(trimmed_end, true) {
        return Err(invalid("message contains disallowed control characters"));
    }
    Ok(trimmed_end.to_owned())
}

/// Validate a reaction emoji. Custom emoji are not part of version 1.
pub fn validate_emoji(raw: &str) -> Result<String, ProtocolError> {
    let emoji = raw.trim();
    if emoji.is_empty() {
        return Err(invalid("emoji cannot be empty"));
    }
    if char_count(emoji) > MAX_EMOJI_CHARS {
        return Err(invalid(format!(
            "emoji must be at most {MAX_EMOJI_CHARS} characters"
        )));
    }
    if emoji.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(invalid(
            "emoji cannot contain whitespace or control characters",
        ));
    }
    Ok(emoji.to_owned())
}

/// Produce a safe display/download filename from untrusted input.
///
/// Path components are stripped (both `/` and `\`), control characters removed, and the result
/// is capped in characters. It never returns an empty string.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("file").trim();
    let cleaned: String = base
        .chars()
        .filter(|c| {
            !c.is_control()
                && *c != '"'
                && *c != ':'
                && *c != '*'
                && *c != '?'
                && *c != '<'
                && *c != '>'
                && *c != '|'
        })
        .take(MAX_FILENAME_CHARS)
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "file".to_owned()
    } else {
        cleaned.to_owned()
    }
}

/// Validate that a string looks like a base64 Ed25519 public key (32 bytes).
pub fn validate_public_key(raw: &str) -> Result<(), ProtocolError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|_| invalid("device public key must be base64"))?;
    if bytes.len() != 32 {
        return Err(invalid("device public key must be 32 bytes"));
    }
    Ok(())
}

/// Validate a base64 Ed25519 signature (64 bytes).
pub fn validate_signature(raw: &str) -> Result<(), ProtocolError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw.trim())
        .map_err(|_| invalid("signature must be base64"))?;
    if bytes.len() != 64 {
        return Err(invalid("signature must be 64 bytes"));
    }
    Ok(())
}

/// Validate and trim a device name.
pub fn normalize_device_name(raw: &str) -> Result<String, ProtocolError> {
    let name = raw.trim();
    if name.is_empty() || char_count(name) > 64 || contains_disallowed_control(name, false) {
        return Err(invalid("device name must be 1-64 printable characters"));
    }
    Ok(name.to_owned())
}

/// Validate an invite code format (uppercase base32-ish, 6-32 chars).
pub fn normalize_invite_code(raw: &str) -> Result<String, ProtocolError> {
    let code = raw.trim().to_ascii_uppercase();
    if !(6..=32).contains(&code.len())
        || !code
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Err(invalid("invite code is not valid"));
    }
    Ok(code)
}

/// Canonical bytes signed by a device for a message. Only immutable message fields are covered;
/// edits and reactions are not signed by version 1.
///
/// Format: `"blakevoicex.message.v1\n{id}\n{channel_id}\n{author_id}\n{created_at}\n{reply_to}\n{text}"`
pub fn message_signing_payload(message: &crate::models::Message) -> Vec<u8> {
    format!(
        "blakevoicex.message.v1\n{}\n{}\n{}\n{}\n{}\n{}",
        message.id,
        message.channel_id,
        message.author_id,
        message.created_at,
        message.reply_to.as_ref().map(|r| r.as_str()).unwrap_or(""),
        message.text
    )
    .into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::STANDARD as B64;

    #[test]
    fn usernames_are_normalized_and_validated() {
        assert_eq!(normalize_username("  Mikey_01 ").unwrap(), "mikey_01");
        assert!(normalize_username("ab").is_err());
        assert!(normalize_username("has space").is_err());
        assert!(normalize_username(".hidden").is_err());
        assert!(normalize_username("a..b").is_err());
        assert!(normalize_username(&"a".repeat(33)).is_err());
    }

    #[test]
    fn space_and_channel_names() {
        assert_eq!(normalize_space_name("  My Space  ").unwrap(), "My Space");
        assert!(normalize_space_name("   ").is_err());
        assert_eq!(
            normalize_channel_name(" #General Chat ").unwrap(),
            "general-chat"
        );
        assert_eq!(normalize_channel_name("voice_1").unwrap(), "voice_1");
        assert!(normalize_channel_name("bad$name").is_err());
        assert!(normalize_channel_name("###").is_err());
    }

    #[test]
    fn messages_normalize_newlines_and_reject_empty_or_control() {
        assert_eq!(
            normalize_message_text("hello\r\nworld  ").unwrap(),
            "hello\nworld"
        );
        assert!(normalize_message_text("   \n ").is_err());
        assert!(normalize_message_text("bad\u{0000}text").is_err());
        assert!(normalize_message_text("has\ttab").is_ok());
        let long = "x".repeat(MAX_MESSAGE_CHARS + 1);
        assert!(normalize_message_text(&long).is_err());
    }

    #[test]
    fn filenames_are_sanitized() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\Users\\me\\photo.png"), "photo.png");
        assert_eq!(sanitize_filename("..."), "file");
        assert_eq!(sanitize_filename(""), "file");
        let long = format!("{}.txt", "a".repeat(300));
        assert!(char_count(&sanitize_filename(&long)) <= MAX_FILENAME_CHARS);
    }

    #[test]
    fn keys_and_signatures_check_length() {
        assert!(validate_public_key(&B64.encode([1u8; 32])).is_ok());
        assert!(validate_public_key(&B64.encode([1u8; 31])).is_err());
        assert!(validate_public_key("not base64!!!").is_err());
        assert!(validate_signature(&B64.encode([2u8; 64])).is_ok());
        assert!(validate_signature(&B64.encode([2u8; 63])).is_err());
    }

    #[test]
    fn emoji_and_invites() {
        assert_eq!(validate_emoji(" 👍 ").unwrap(), "👍");
        assert!(validate_emoji("two words").is_err());
        assert!(validate_emoji("").is_err());
        assert_eq!(normalize_invite_code(" ab12cd ").unwrap(), "AB12CD");
        assert!(normalize_invite_code("no").is_err());
        assert!(normalize_invite_code("bad-code").is_err());
    }
}

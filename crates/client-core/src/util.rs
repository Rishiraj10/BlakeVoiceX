//! Small pure helpers shared by the core modules.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Current Unix time in milliseconds.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Format a Unix-millisecond timestamp as a `HH:MM` UTC label.
///
/// The UI only needs a compact time label; using UTC keeps the core free of timezone
/// dependencies. (The shell may re-format `created_at` with Windows local time if desired.)
pub fn format_time_label(ts_ms: i64) -> String {
    let secs = ts_ms.div_euclid(1000);
    let day_secs = secs.rem_euclid(86_400);
    let hours = day_secs / 3600;
    let minutes = (day_secs % 3600) / 60;
    format!("{hours:02}:{minutes:02}")
}

/// Format a coarse day label (UTC) such as `2026-12-31`.
pub fn format_date_label(ts_ms: i64) -> String {
    let days = ts_ms.div_euclid(1000).div_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Deterministic friendly accent color (hex) derived from a stable identifier.
pub fn color_for(id: &str) -> String {
    const PALETTE: [&str; 12] = [
        "#89b4fa", "#f38ba8", "#a6e3a1", "#fab387", "#cba6f7", "#94e2d5", "#f9e2af", "#f5c2e7",
        "#74c7ec", "#eba0ac", "#b4befe", "#a6e3a1",
    ];
    // FNV-1a 64-bit.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let index = (hash % PALETTE.len() as u64) as usize;
    PALETTE[index].to_owned()
}

/// Human-readable byte size (e.g. `1.2 MB`).
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Best-effort content type from a file name.
pub fn guess_content_type(file_name: &str) -> String {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let ct = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    };
    ct.to_owned()
}

/// True when a content type (or file name fallback) is an image the UI can preview.
pub fn is_image_type(content_type: &str, file_name: &str) -> bool {
    if content_type.to_ascii_lowercase().starts_with("image/") {
        return true;
    }
    matches!(
        Path::new(file_name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    )
}

/// Pragmatic email syntax check (local@domain.tld, no whitespace).
pub fn is_valid_email(raw: &str) -> bool {
    let email = raw.trim();
    if email.is_empty()
        || email.len() > 254
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return false;
    }
    let mut parts = email.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    if local.is_empty() || domain.is_empty() || !domain.contains('.') {
        return false;
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return false;
    }
    !local.starts_with('.') && !local.ends_with('.')
}

/// Lowercase the local part of an email into something close to a username.
pub fn username_from_email(email: &str) -> String {
    let local = email
        .trim()
        .split('@')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let cleaned: String = local
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Collapse runs of underscores and drop leading/trailing ones.
    let mut collapsed = String::with_capacity(cleaned.len());
    for ch in cleaned.chars() {
        if ch == '_' && collapsed.ends_with('_') {
            continue;
        }
        collapsed.push(ch);
    }
    let trimmed = collapsed.trim_matches('_').to_owned();
    let candidate = if trimmed.len() >= 3 && trimmed.len() <= 32 {
        trimmed
    } else {
        let mut s = String::from("mikey");
        if !trimmed.is_empty() && trimmed.len() < 3 {
            s = format!("{trimmed}_user");
        }
        s
    };
    // Collapse ".." which usernames forbid.
    let mut out = String::with_capacity(candidate.len());
    for ch in candidate.chars() {
        if ch == '.' && out.ends_with('.') {
            continue;
        }
        out.push(ch);
    }
    let out = out.trim_matches('.').to_owned();
    if out.len() < 3 {
        "mikey".to_owned()
    } else {
        out
    }
}

/// Capitalize the first character of a word for display names / voice channel names.
pub fn title_case(raw: &str) -> String {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Truncate a string to at most `max_chars` characters (appending an ellipsis when cut).
pub fn truncate_chars(raw: &str, max_chars: usize) -> String {
    let count = raw.chars().count();
    if count <= max_chars {
        return raw.to_owned();
    }
    let take = max_chars.saturating_sub(1);
    let mut out: String = raw.chars().take(take).collect();
    out.push('…');
    out
}

/// Percent-encode a single path segment (RFC 3986 unreserved characters pass through).
pub fn percent_encode_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.as_bytes() {
        let b = *byte;
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Convert an `http(s)` base URL to a `ws(s)` URL (no trailing slash kept).
pub fn http_to_ws(base: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_labels_are_utc_hhmm() {
        assert_eq!(format_time_label(0), "00:00");
        assert_eq!(format_time_label(3_600_000 + 5 * 60_000), "01:05");
        assert_eq!(format_date_label(0), "1970-01-01");
    }

    #[test]
    fn colors_are_deterministic_and_hex() {
        let a = color_for("u_mikey");
        let b = color_for("u_mikey");
        assert_eq!(a, b);
        assert!(a.starts_with('#') && a.len() == 7);
        assert_ne!(a, "not-a-color");
    }

    #[test]
    fn emails_usernames_and_sizes() {
        assert!(is_valid_email("mikey@example.com"));
        assert!(!is_valid_email("nope"));
        assert!(!is_valid_email("a@b"));
        assert_eq!(username_from_email("mikey@example.com"), "mikey");
        assert_eq!(username_from_email("Mikey.K+dev@x.io"), "mikey_k_dev");
        assert!(username_from_email("a@b.co").len() >= 3);
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1024 * 1024), "1.00 MB");
        assert_eq!(percent_encode_segment("👍"), "%F0%9F%91%8D");
        assert_eq!(http_to_ws("https://example.com/"), "wss://example.com");
        assert_eq!(http_to_ws("http://127.0.0.1:8787"), "ws://127.0.0.1:8787");
    }
}

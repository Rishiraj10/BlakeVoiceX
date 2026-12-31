//! Attachment validation and safe download-header helpers.
//!
//! Uploads are stored only if they fit the 1 MB cap. Downloads are always served as
//! `application/octet-stream` with `Content-Disposition: attachment` and
//! `X-Content-Type-Options: nosniff`, regardless of the uploaded content type.

use blakevoicex_protocol::constants::MAX_FILENAME_CHARS;
use blakevoicex_protocol::sanitize_filename;

pub const GENERIC_CONTENT_TYPE: &str = "application/octet-stream";
pub const MAX_FILE_BYTES: u64 = blakevoicex_protocol::constants::MAX_FILE_BYTES;
pub const DISPOSITION_HEADER: &str = "content-disposition";
pub const NOSNIFF_HEADER: &str = "x-content-type-options";
pub const NOSNIFF_VALUE: &str = "nosniff";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSizeError {
    TooLarge { size: u64, max: u64 },
}

impl FileSizeError {
    pub fn message(self) -> String {
        match self {
            FileSizeError::TooLarge { size, max } => {
                format!("attachment is {size} bytes; the maximum is {max} bytes")
            }
        }
    }
}

/// Validate that an upload is within the protocol size cap.
pub fn validate_upload_size(len: u64) -> Result<(), FileSizeError> {
    if len > MAX_FILE_BYTES {
        Err(FileSizeError::TooLarge {
            size: len,
            max: MAX_FILE_BYTES,
        })
    } else {
        Ok(())
    }
}

/// The display/storage name derived from the untrusted upload header.
pub fn uploaded_filename(header: Option<&str>) -> String {
    let raw = header.unwrap_or("file");
    let sanitized = sanitize_filename(raw);
    if sanitized.is_empty() {
        "file".to_owned()
    } else {
        sanitized
    }
}

fn is_mime_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '!' | '#' | '$' | '&' | '^' | '_' | '.' | '+' | '-')
}

/// Normalize an uploaded MIME type for metadata. Anything malformed becomes the generic type.
pub fn normalize_content_type(raw: Option<&str>) -> String {
    let raw = raw.unwrap_or("").trim();
    let essence = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let Some((kind, subtype)) = essence.split_once('/') else {
        return GENERIC_CONTENT_TYPE.to_owned();
    };
    if kind.is_empty()
        || subtype.is_empty()
        || essence.len() > 127
        || !kind.chars().all(is_mime_token_char)
        || !subtype.chars().all(is_mime_token_char)
    {
        return GENERIC_CONTENT_TYPE.to_owned();
    }
    essence
}

/// ASCII-safe filename for the quoted `Content-Disposition` parameter.
pub fn header_safe_filename(name: &str) -> String {
    let sanitized = sanitize_filename(name);
    let mut out = String::new();
    for c in sanitized.chars() {
        if out.chars().count() >= MAX_FILENAME_CHARS {
            break;
        }
        if c.is_ascii_alphanumeric()
            || matches!(c, ' ' | '.' | '_' | '-' | '(' | ')' | '+' | ',' | '=' | '@')
        {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "file".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Build the forced-download header value. Quotes/backslashes/newlines can never appear.
pub fn content_disposition(filename: &str) -> String {
    format!(
        "attachment; filename=\"{}\"",
        header_safe_filename(filename)
    )
}

/// Headers that must accompany every attachment download.
pub fn download_headers(filename: &str, size: u64) -> Vec<(String, String)> {
    vec![
        ("content-type".to_owned(), GENERIC_CONTENT_TYPE.to_owned()),
        (DISPOSITION_HEADER.to_owned(), content_disposition(filename)),
        (NOSNIFF_HEADER.to_owned(), NOSNIFF_VALUE.to_owned()),
        ("content-length".to_owned(), size.to_string()),
        ("cache-control".to_owned(), "private, no-store".to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_limit_is_inclusive() {
        assert!(validate_upload_size(0).is_ok());
        assert!(validate_upload_size(MAX_FILE_BYTES).is_ok());
        assert!(matches!(
            validate_upload_size(MAX_FILE_BYTES + 1),
            Err(FileSizeError::TooLarge { .. })
        ));
    }

    #[test]
    fn filenames_are_sanitized_and_header_safe() {
        assert_eq!(uploaded_filename(Some("../../etc/passwd")), "passwd");
        assert_eq!(
            uploaded_filename(Some("C:\\Users\\me\\photo.png")),
            "photo.png"
        );
        assert_eq!(
            uploaded_filename(Some("\"bad\"\r\nname.txt")),
            "badname.txt"
        );
        assert_eq!(uploaded_filename(None), "file");
        let cd = content_disposition("report.pdf");
        assert_eq!(cd, "attachment; filename=\"report.pdf\"");
        let cd = content_disposition("evil\"\r\nX: y.txt");
        assert!(cd.starts_with("attachment; filename=\""));
        assert!(!cd.contains('\r') && !cd.contains('\n'));
        assert_eq!(cd.matches('"').count(), 2);
        let cd = content_disposition("résumé.pdf");
        assert!(cd.is_ascii());
        assert!(cd.contains("r_sum_.pdf"));
    }

    #[test]
    fn content_types_are_normalized_or_generic() {
        assert_eq!(
            normalize_content_type(Some("image/PNG; charset=x")),
            "image/png"
        );
        assert_eq!(normalize_content_type(Some("text/plain")), "text/plain");
        assert_eq!(
            normalize_content_type(Some("not a mime")),
            GENERIC_CONTENT_TYPE
        );
        assert_eq!(normalize_content_type(Some("")), GENERIC_CONTENT_TYPE);
        assert_eq!(normalize_content_type(None), GENERIC_CONTENT_TYPE);
    }

    #[test]
    fn download_headers_force_attachment() {
        let headers = download_headers("a b.txt", 12);
        let map: std::collections::HashMap<_, _> = headers.into_iter().collect();
        assert_eq!(map["content-type"], "application/octet-stream");
        assert_eq!(
            map["content-disposition"],
            "attachment; filename=\"a b.txt\""
        );
        assert_eq!(map["x-content-type-options"], "nosniff");
        assert_eq!(map["content-length"], "12");
    }
}

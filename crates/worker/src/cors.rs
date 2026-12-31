//! Small CORS header helper shared by the Worker entrypoint and tests.

pub const ALLOW_METHODS: &str = "GET, POST, PATCH, PUT, DELETE, OPTIONS";
pub const ALLOW_HEADERS: &str =
    "authorization, content-type, x-file-name, x-protocol-version, x-device-id, x-export-token";
pub const EXPOSE_HEADERS: &str = "content-disposition, x-content-type-options";

/// Permissive CORS headers for the JSON API. Authentication is bearer-token based, not
/// cookie based, so `*` is safe here; attachment responses still force downloads.
pub fn cors_headers(origin: Option<&str>) -> Vec<(&'static str, String)> {
    let allow_origin = origin
        .map(|o| o.trim())
        .filter(|o| !o.is_empty() && *o != "null")
        .unwrap_or("*");
    vec![
        ("access-control-allow-origin", allow_origin.to_owned()),
        ("access-control-allow-methods", ALLOW_METHODS.to_owned()),
        ("access-control-allow-headers", ALLOW_HEADERS.to_owned()),
        ("access-control-expose-headers", EXPOSE_HEADERS.to_owned()),
        ("access-control-max-age", "86400".to_owned()),
        ("vary", "Origin".to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cors_defaults_to_wildcard_and_echoes_valid_origin() {
        let headers = cors_headers(None);
        assert_eq!(headers[0], ("access-control-allow-origin", "*".to_owned()));
        let headers = cors_headers(Some("https://app.example"));
        assert_eq!(
            headers[0],
            (
                "access-control-allow-origin",
                "https://app.example".to_owned()
            )
        );
        let headers = cors_headers(Some("null"));
        assert_eq!(headers[0].1, "*");
    }
}

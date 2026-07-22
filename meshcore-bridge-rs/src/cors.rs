/// Mirrors the ALLOWED_ORIGIN_RE regex added to meshcore_bridge.py:
/// `^(null|https?://(localhost|127\.0\.0\.1)(:\d+)?)$`
///
/// Only reflect the CORS origin for same-machine callers: the `file://` case
/// (browsers send `Origin: null`), or a local dev server / the Android app's
/// webview on `localhost`/`127.0.0.1`. Anything else gets no CORS header.
pub fn is_allowed_origin(origin: &str) -> bool {
    if origin == "null" {
        return true;
    }
    for scheme in ["http://", "https://"] {
        let Some(rest) = origin.strip_prefix(scheme) else {
            continue;
        };
        let host_end = rest.find(':').unwrap_or(rest.len());
        let host = &rest[..host_end];
        if host != "localhost" && host != "127.0.0.1" {
            continue;
        }
        let remainder = &rest[host_end..];
        if remainder.is_empty() {
            return true;
        }
        if let Some(port) = remainder.strip_prefix(':') {
            if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::is_allowed_origin;

    #[test]
    fn allows_null_and_local_origins() {
        assert!(is_allowed_origin("null"));
        assert!(is_allowed_origin("http://localhost"));
        assert!(is_allowed_origin("http://localhost:8080"));
        assert!(is_allowed_origin("https://127.0.0.1:5199"));
    }

    #[test]
    fn rejects_remote_origins() {
        assert!(!is_allowed_origin("https://example.com"));
        assert!(!is_allowed_origin("http://localhost.evil.com"));
        assert!(!is_allowed_origin("http://127.0.0.1.evil.com"));
        assert!(!is_allowed_origin(""));
    }
}

//! Shared strict URL, host, and relative asset path validators.
//!
//! Single owner across `clipline-plugin-protocol`, `clipline-plugin-runtime`
//! (`clipline-plugin-test`), and `clipline-app`.

use std::net::IpAddr;
use std::path::{Component, Path};

pub const MAX_EXTERNAL_URL_LEN: usize = 2048;

/// Strict parser for `https://<host>[:<port>][/<path>...]` without an external
/// URL parser crate. Rejects userinfo (`@`), whitespace/control bytes,
/// non-https schemes, IP literals, `localhost`, single-label hosts, and overly
/// long URLs.
///
/// Returns `(normalized_origin, normalized_url)` where port `:443` is elided
/// and host is lowercased.
pub fn parse_https_url_and_origin(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_EXTERNAL_URL_LEN {
        return None;
    }
    if trimmed.bytes().any(|b| {
        b <= 0x20 || b == 0x7f || b == b'\\' || b == b'"' || b == b'\'' || b == b'<' || b == b'>'
    }) {
        return None;
    }
    let rest = trimmed.strip_prefix("https://")?;
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    // Reject bracketed IPv6 literals up front (including IPv4-mapped IPv6 like
    // `[::ffff:127.0.0.1]`).
    if authority.starts_with('[') || authority.contains(']') {
        return None;
    }

    let (host, port_str) = if let Some((h, p)) = authority.split_once(':') {
        if p.contains(':') {
            return None;
        }
        (h, Some(p))
    } else {
        (authority, None)
    };

    if !is_valid_host(host) {
        return None;
    }

    let mut origin = format!("https://{}", host.to_ascii_lowercase());
    if let Some(port_s) = port_str {
        if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u16 = port_s.parse().ok()?;
        if port == 0 {
            return None;
        }
        if port != 443 {
            origin.push(':');
            origin.push_str(&port.to_string());
        }
    }

    let suffix = &rest[auth_end..];
    let normalized_url = format!("{origin}{suffix}");
    Some((origin, normalized_url))
}

/// Validate a pure HTTPS origin (`https://<host>[:<port>]`, with no path,
/// query, or fragment) and return its canonical lowercased origin string.
pub fn normalize_https_origin(raw: &str) -> Option<String> {
    let (origin, normalized_url) = parse_https_url_and_origin(raw)?;
    if normalized_url != origin {
        return None;
    }
    Some(origin)
}

/// Validate an untrusted external link URL (e.g. `help_link`, `external_url`)
/// for safe opening by the host. Strictly requires `https://` with a valid
/// public hostname, no userinfo, and no whitespace or control characters.
pub fn validate_external_https_url(raw: &str) -> Option<String> {
    parse_https_url_and_origin(raw).map(|(_, normalized)| normalized)
}

/// Validate a public DNS hostname for plugin external URLs and remote image
/// origins. Explicitly rejects:
/// - IP literals (IPv4, IPv6, IPv4-mapped IPv6, numeric/hex IPv4 shorthands)
/// - `localhost` and `*.localhost`
/// - single-label internal hostnames (must have at least one dot)
pub fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.starts_with('[') || host.ends_with(']') || host.contains(':') {
        return false;
    }
    if host.parse::<IpAddr>().is_ok() {
        return false;
    }
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }

    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return false;
    }

    let labels: Vec<&str> = lower.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    if !labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }) {
        return false;
    }

    // Reject numeric/hex TLD labels (catches octal/decimal/hex IPv4 shorthands
    // like `0177.0.0.1`, `127.1`, `0x7f.0.0.1`).
    let tld = labels.last().copied().unwrap_or("");
    !(tld.bytes().all(|b| b.is_ascii_digit())
        || tld
            .strip_prefix("0x")
            .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())))
}

/// Normalize a manifest/plugin relative path using `/` separators.
/// Rejects empty paths, leading/trailing slashes, Windows drive prefixes,
/// backslashes, NUL bytes, `.` and `..` segments, and control characters.
pub fn normalize_relative_asset_path(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 256
        || raw.contains('\\')
        || raw.contains(':')
        || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }
    if raw.starts_with('/') || raw.ends_with('/') {
        return None;
    }
    let mut parts = Vec::new();
    for segment in raw.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        parts.push(segment);
    }
    if parts.is_empty() {
        return None;
    }
    let rel = Path::new(raw);
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

/// Normalize a relative path that MUST reside strictly inside the `assets/`
/// subtree (at least `assets/<file>`).
pub fn normalize_assets_subtree_path(raw: &str) -> Option<String> {
    let normalized = normalize_relative_asset_path(raw)?;
    let rest = normalized.strip_prefix("assets/")?;
    if rest.is_empty() {
        return None;
    }
    Some(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_valid_host_rejects_localhost_ip_literals_and_mapped_ipv6() {
        for valid in [
            "cdn.example.com",
            "ddragon.leagueoflegends.com",
            "assets.ppy.sh",
            "sub-1.cdn2.example.co.uk",
        ] {
            assert!(is_valid_host(valid), "{valid:?} should be valid");
        }

        for invalid in [
            "",
            "localhost",
            "LOCALHOST",
            "clipline-img.localhost",
            "foo.localhost",
            "intranet",
            "127.0.0.1",
            "10.0.0.1",
            "127.1",
            "0177.0.0.1",
            "0x7f.0.0.1",
            "2130706433",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "::1",
            "example..com",
            "-bad.example.com",
            "bad-.example.com",
        ] {
            assert!(!is_valid_host(invalid), "{invalid:?} must be rejected");
        }
    }

    #[test]
    fn normalize_https_origin_canonicalizes_and_rejects_paths_and_loopback() {
        assert_eq!(
            normalize_https_origin("https://CDN.Example.COM:443"),
            Some("https://cdn.example.com".to_string())
        );
        assert_eq!(
            normalize_https_origin("https://cdn.example.com:8443"),
            Some("https://cdn.example.com:8443".to_string())
        );
        for bad in [
            "https://cdn.example.com/path",
            "https://cdn.example.com?a=1",
            "https://cdn.example.com#frag",
            "http://cdn.example.com",
            "https://127.0.0.1",
            "https://localhost",
            "https://[::ffff:127.0.0.1]",
            "https://user@cdn.example.com",
        ] {
            assert_eq!(normalize_https_origin(bad), None, "{bad:?} must fail");
        }
    }

    #[test]
    fn normalize_assets_subtree_path_requires_assets_prefix() {
        assert_eq!(
            normalize_assets_subtree_path("assets/icon.png"),
            Some("assets/icon.png".to_string())
        );
        assert_eq!(
            normalize_assets_subtree_path("assets/icons/kill.webp"),
            Some("assets/icons/kill.webp".to_string())
        );
        for bad in [
            "icon.png",
            "transform.js",
            "assets",
            "assets/",
            "assets/../secret.png",
            "../assets/icon.png",
            "assets\\icon.png",
            "/assets/icon.png",
            "assets2/icon.png",
        ] {
            assert_eq!(normalize_assets_subtree_path(bad), None, "{bad:?} must fail");
        }
    }
}

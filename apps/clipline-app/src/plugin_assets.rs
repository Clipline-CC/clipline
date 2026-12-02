//! Host-enforced asset and URL security for game-tracker plugins.
//!
//! Every `asset:` path and remote `image_ref` URL emitted by a plugin is
//! validated against **that producer's** manifest allowlist before it reaches
//! the WebView:
//! - `asset:<rel>`: must be explicitly declared in the producer's manifest
//!   allowlist, must be a clean relative path with no traversal, must traverse
//!   zero symlinks or Windows reparse points, must be `<= 512 KiB`, must match
//!   PNG or WebP magic bytes and header structure (explicitly rejecting JPEG,
//!   SVG, HTML, EXE, etc.), and must have dimensions `1..=1024` x `1..=1024`.
//! - Remote `https://...` `image_ref`: origin must appear in **that producer's**
//!   `remote_image_origins` allowlist (so CS2 sidecars cannot piggyback on
//!   native osu! or League CDN origins even though those origins appear in CSP).
//! - External `url` links: must be `https://` with a valid host and no userinfo
//!   or control characters.
//! - Missing/uninstalled producer: resolves to `None` so the UI falls back
//!   cleanly to built-in glyphs/text.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io::Read;
use std::path::{Component, Path};
#[cfg(test)]
use std::path::PathBuf;

use base64::Engine as _;
#[cfg(test)]
use clipline_storage::is_link_or_reparse_point;

pub(crate) const MAX_PLUGIN_ASSET_BYTES: usize = 512 * 1024;
pub(crate) const MAX_PLUGIN_ASSET_DIMENSION: u32 = 1024;
const MAX_EXTERNAL_URL_LEN: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RasterFormat {
    Png,
    Webp,
}

impl RasterFormat {
    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Webp => "image/webp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedRaster {
    pub(crate) format: RasterFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) data_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AssetError {
    NotAllowlisted,
    InvalidPath,
    #[cfg(test)]
    LinkOrReparsePoint,
    #[cfg(test)]
    NotRegularFile,
    #[cfg(test)]
    Io(String),
    TooLarge { bytes: usize },
    UnsupportedFormat,
    InvalidDimensions { width: u32, height: u32 },
}

#[derive(Debug, Clone)]
pub(crate) enum PluginAssetSource {
    /// Embedded read-only bytes keyed by normalized relative path (`assets/icon.png`).
    Bundled(BTreeMap<String, &'static [u8]>),
    /// On-disk plugin package root directory (checked segment-by-segment for links/reparse points).
    #[cfg(test)]
    Directory(PathBuf),
}

#[derive(Debug, Clone)]
pub(crate) struct PluginAssetPolicy {
    pub(crate) allowed_assets: BTreeSet<String>,
    pub(crate) remote_image_origins: BTreeSet<String>,
    pub(crate) source: PluginAssetSource,
}

impl PluginAssetPolicy {
    pub(crate) fn bundled(
        assets: BTreeMap<String, &'static [u8]>,
        remote_image_origins: impl IntoIterator<Item = String>,
    ) -> Result<Self, String> {
        let mut allowed_assets = BTreeSet::new();
        let mut normalized_map = BTreeMap::new();
        for (raw_path, bytes) in assets {
            let norm = normalize_relative_asset_path(&raw_path)
                .ok_or_else(|| format!("invalid bundled asset path {raw_path:?}"))?;
            allowed_assets.insert(norm.clone());
            normalized_map.insert(norm, bytes);
        }
        let origins = normalize_origins(remote_image_origins)?;
        Ok(Self {
            allowed_assets,
            remote_image_origins: origins,
            source: PluginAssetSource::Bundled(normalized_map),
        })
    }

    #[cfg(test)]
    pub(crate) fn directory(
        root: PathBuf,
        allowed: impl IntoIterator<Item = String>,
        remote_image_origins: impl IntoIterator<Item = String>,
    ) -> Result<Self, String> {
        let mut allowed_assets = BTreeSet::new();
        for raw_path in allowed {
            let norm = normalize_relative_asset_path(&raw_path)
                .ok_or_else(|| format!("invalid manifest asset path {raw_path:?}"))?;
            allowed_assets.insert(norm);
        }
        let origins = normalize_origins(remote_image_origins)?;
        Ok(Self {
            allowed_assets,
            remote_image_origins: origins,
            source: PluginAssetSource::Directory(root),
        })
    }

    /// Resolve a `asset:<rel>` path against this producer's manifest allowlist
    /// and raster validation rules.
    pub(crate) fn resolve_asset(&self, asset_rel: &str) -> Result<ValidatedRaster, AssetError> {
        let norm = normalize_relative_asset_path(asset_rel).ok_or(AssetError::InvalidPath)?;
        if !self.allowed_assets.contains(&norm) {
            return Err(AssetError::NotAllowlisted);
        }

        let bytes = match &self.source {
            PluginAssetSource::Bundled(map) => map
                .get(&norm)
                .copied()
                .ok_or(AssetError::NotAllowlisted)?
                .to_vec(),
            #[cfg(test)]
            PluginAssetSource::Directory(root) => read_verified_file_under_root(root, &norm)?,
        };

        validate_raster_bytes(&bytes)
    }

    /// Validate a remote `image_ref` URL against **this producer's**
    /// `remote_image_origins` allowlist.
    pub(crate) fn validate_remote_image_url(&self, url: &str) -> Option<String> {
        let (origin, cleaned) = parse_https_url_and_origin(url)?;
        if self.remote_image_origins.contains(&origin) {
            Some(cleaned)
        } else {
            None
        }
    }
}

/// Resolve a plugin `image_ref` (`asset:<rel>` or `https://...`) using the
/// producer's policy. Returns `None` when the producer is missing/uninstalled
/// or when the reference violates any allowlist/format/security rule.
pub(crate) fn resolve_plugin_image_ref(
    policy: Option<&PluginAssetPolicy>,
    image_ref: &str,
) -> Option<String> {
    let policy = policy?;
    if let Some(rel) = image_ref.strip_prefix("asset:") {
        policy.resolve_asset(rel).ok().map(|v| v.data_url)
    } else if image_ref.starts_with("https://") {
        policy.validate_remote_image_url(image_ref)
    } else {
        None
    }
}

/// Validate an external clickable link (`https://` only, no userinfo/control chars).
pub(crate) fn validate_external_https_url(url: &str) -> Option<String> {
    parse_https_url_and_origin(url).map(|(_, cleaned)| cleaned)
}

fn normalize_origins(origins: impl IntoIterator<Item = String>) -> Result<BTreeSet<String>, String> {
    let mut set = BTreeSet::new();
    for raw in origins {
        let (origin, cleaned) = parse_https_url_and_origin(&raw)
            .ok_or_else(|| format!("invalid remote_image_origins entry {raw:?}"))?;
        if cleaned != origin {
            return Err(format!(
                "remote_image_origins entry {raw:?} must be an origin only (no path, query, or fragment)"
            ));
        }
        set.insert(origin);
    }
    Ok(set)
}

/// Strict parser for `https://<host>[:<port>][/<path>...]` without adding an
/// external URL parser crate. Rejects userinfo (`@`), whitespace/control bytes,
/// empty/invalid hosts, non-https schemes, and overly long URLs.
pub(crate) fn parse_https_url_and_origin(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_EXTERNAL_URL_LEN {
        return None;
    }
    if trimmed
        .bytes()
        .any(|b| b <= 0x20 || b == 0x7f || b == b'\\' || b == b'"' || b == b'\'' || b == b'<' || b == b'>')
    {
        return None;
    }
    let rest = trimmed.strip_prefix("https://")?;
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    let (host, port_str) = if let Some(bracket_end) = authority.strip_prefix('[').and_then(|s| s.find(']')) {
        // IPv6 literal `[::1]` or `[::1]:443`
        let host = &authority[..=bracket_end + 1];
        let after = &authority[bracket_end + 2..];
        if after.is_empty() {
            (host, None)
        } else if let Some(port) = after.strip_prefix(':') {
            (host, Some(port))
        } else {
            return None;
        }
    } else if let Some((h, p)) = authority.split_once(':') {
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

fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    if host.starts_with('[') && host.ends_with(']') {
        let inner = &host[1..host.len() - 1];
        return !inner.is_empty()
            && inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.');
    }
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Normalize a manifest/plugin relative asset path using `/` separators.
/// Rejects empty paths, leading slashes, Windows drive prefixes, backslashes,
/// NUL bytes, `.` and `..` segments, and control characters.
pub(crate) fn normalize_relative_asset_path(raw: &str) -> Option<String> {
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
    // Cross-check with `std::path::Path` component parsing so platform edge cases
    // (prefixes, root dirs, parent dirs) can never slip past string checks.
    let rel = Path::new(raw);
    for comp in rel.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
fn read_verified_file_under_root(root: &Path, normalized_rel: &str) -> Result<Vec<u8>, AssetError> {
    // Reject symlinks/reparse points on `root` itself and every segment down to the file.
    let root_meta = fs::symlink_metadata(root).map_err(|e| AssetError::Io(e.to_string()))?;
    if is_link_or_reparse_point(&root_meta) {
        return Err(AssetError::LinkOrReparsePoint);
    }
    if !root_meta.is_dir() {
        return Err(AssetError::NotRegularFile);
    }

    let mut current = root.to_path_buf();
    let segments: Vec<&str> = normalized_rel.split('/').collect();
    for (idx, seg) in segments.iter().enumerate() {
        current.push(seg);
        let meta = fs::symlink_metadata(&current).map_err(|e| AssetError::Io(e.to_string()))?;
        if is_link_or_reparse_point(&meta) {
            return Err(AssetError::LinkOrReparsePoint);
        }
        let is_last = idx + 1 == segments.len();
        if is_last {
            if !meta.is_file() {
                return Err(AssetError::NotRegularFile);
            }
            if meta.len() > MAX_PLUGIN_ASSET_BYTES as u64 {
                return Err(AssetError::TooLarge {
                    bytes: meta.len().min(usize::MAX as u64) as usize,
                });
            }
        } else if !meta.is_dir() {
            return Err(AssetError::NotRegularFile);
        }
    }

    let mut bytes = Vec::new();
    fs::File::open(&current)
        .and_then(|f| f.take((MAX_PLUGIN_ASSET_BYTES as u64) + 1).read_to_end(&mut bytes))
        .map_err(|e| AssetError::Io(e.to_string()))?;
    if bytes.len() > MAX_PLUGIN_ASSET_BYTES {
        return Err(AssetError::TooLarge { bytes: bytes.len() });
    }
    Ok(bytes)
}

/// Validate raw bytes as PNG or WebP (magic bytes + dimensions <= 1024x1024,
/// size <= 512 KiB) and produce a base64 data URL for WebView display.
pub(crate) fn validate_raster_bytes(bytes: &[u8]) -> Result<ValidatedRaster, AssetError> {
    if bytes.len() > MAX_PLUGIN_ASSET_BYTES {
        return Err(AssetError::TooLarge { bytes: bytes.len() });
    }
    let (format, width, height) = if let Some((w, h)) = parse_png_dimensions(bytes) {
        (RasterFormat::Png, w, h)
    } else if let Some((w, h)) = parse_webp_dimensions(bytes) {
        (RasterFormat::Webp, w, h)
    } else {
        return Err(AssetError::UnsupportedFormat);
    };

    if width == 0
        || height == 0
        || width > MAX_PLUGIN_ASSET_DIMENSION
        || height > MAX_PLUGIN_ASSET_DIMENSION
    {
        return Err(AssetError::InvalidDimensions { width, height });
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(ValidatedRaster {
        format,
        width,
        height,
        data_url: format!("data:{};base64,{encoded}", format.mime()),
    })
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    if bytes.len() < 24 || bytes[..8] != PNG_SIG {
        return None;
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    Some((width, height))
}

fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let chunk_type = &bytes[12..16];
    match chunk_type {
        b"VP8 " => {
            // Lossy VP8 bitstream: 3-byte frame tag at 20..23, 3-byte start code 0x9d 0x01 0x2a at 23..26,
            // then little-endian 16-bit width & height (low 14 bits) at 26..30.
            if bytes[23..26] != [0x9d, 0x01, 0x2a] {
                return None;
            }
            let raw_w = u16::from_le_bytes(bytes[26..28].try_into().ok()?);
            let raw_h = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
            Some((u32::from(raw_w & 0x3fff), u32::from(raw_h & 0x3fff)))
        }
        b"VP8L" => {
            // Lossless VP8L bitstream: signature byte 0x2f at offset 20,
            // packed 28-bit (width-1, height-1) in 4 bytes at 21..25.
            if bytes[20] != 0x2f {
                return None;
            }
            let bits = u32::from_le_bytes(bytes[21..25].try_into().ok()?);
            let width = (bits & 0x3fff) + 1;
            let height = ((bits >> 14) & 0x3fff) + 1;
            Some((width, height))
        }
        b"VP8X" => {
            // Extended VP8X chunk: 24-bit little-endian (canvas_width - 1) at 24..27,
            // (canvas_height - 1) at 27..30.
            let w_minus_1 =
                u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16);
            let h_minus_1 =
                u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16);
            Some((w_minus_1 + 1, h_minus_1 + 1))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth, color type, comp, filter, interlace
        out.extend_from_slice(&[0, 0, 0, 0]); // dummy CRC
        out
    }

    fn minimal_webp_vp8x(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0..4].copy_from_slice(b"RIFF");
        out[4..8].copy_from_slice(&22u32.to_le_bytes());
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8X");
        out[16..20].copy_from_slice(&10u32.to_le_bytes());
        let w = width - 1;
        let h = height - 1;
        out[24] = (w & 0xff) as u8;
        out[25] = ((w >> 8) & 0xff) as u8;
        out[26] = ((w >> 16) & 0xff) as u8;
        out[27] = (h & 0xff) as u8;
        out[28] = ((h >> 8) & 0xff) as u8;
        out[29] = ((h >> 16) & 0xff) as u8;
        out
    }

    fn minimal_webp_vp8l(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0..4].copy_from_slice(b"RIFF");
        out[4..8].copy_from_slice(&22u32.to_le_bytes());
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8L");
        out[16..20].copy_from_slice(&10u32.to_le_bytes());
        out[20] = 0x2f;
        let bits = ((width - 1) & 0x3fff) | (((height - 1) & 0x3fff) << 14);
        out[21..25].copy_from_slice(&bits.to_le_bytes());
        out
    }

    fn minimal_webp_vp8(width: u32, height: u32) -> Vec<u8> {
        let mut out = vec![0u8; 30];
        out[0..4].copy_from_slice(b"RIFF");
        out[4..8].copy_from_slice(&22u32.to_le_bytes());
        out[8..12].copy_from_slice(b"WEBP");
        out[12..16].copy_from_slice(b"VP8 ");
        out[16..20].copy_from_slice(&10u32.to_le_bytes());
        out[23..26].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        out[26..28].copy_from_slice(&(width as u16).to_le_bytes());
        out[28..30].copy_from_slice(&(height as u16).to_le_bytes());
        out
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "clipline-plugin-assets-{label}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn accepts_allowlisted_png_and_webp_variants_and_rejects_disallowed_formats() {
        let dir = temp_dir("formats");
        let assets = dir.join("assets");
        fs::create_dir_all(&assets).unwrap();

        fs::write(assets.join("ok.png"), minimal_png(64, 64)).unwrap();
        fs::write(assets.join("ok_vp8x.webp"), minimal_webp_vp8x(128, 128)).unwrap();
        fs::write(assets.join("ok_vp8l.webp"), minimal_webp_vp8l(32, 32)).unwrap();
        fs::write(assets.join("ok_vp8.webp"), minimal_webp_vp8(48, 48)).unwrap();
        // Disallowed formats per spec (JPEG, SVG, HTML, EXE)
        fs::write(assets.join("bad.jpg"), [0xff, 0xd8, 0xff, 0xe0, 0, 16]).unwrap();
        fs::write(assets.join("bad.svg"), b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        fs::write(assets.join("bad.html"), b"<html><script>alert(1)</script></html>").unwrap();
        fs::write(assets.join("bad.exe"), b"MZ\x90\x00\x03\x00\x00\x00").unwrap();
        // Unlisted file (not in manifest allowlist)
        fs::write(assets.join("unlisted.png"), minimal_png(16, 16)).unwrap();

        let policy = PluginAssetPolicy::directory(
            dir.clone(),
            [
                "assets/ok.png",
                "assets/ok_vp8x.webp",
                "assets/ok_vp8l.webp",
                "assets/ok_vp8.webp",
                "assets/bad.jpg",
                "assets/bad.svg",
                "assets/bad.html",
                "assets/bad.exe",
            ]
            .into_iter()
            .map(String::from),
            [],
        )
        .unwrap();

        let png = policy.resolve_asset("assets/ok.png").unwrap();
        assert_eq!(png.format, RasterFormat::Png);
        assert_eq!((png.width, png.height), (64, 64));
        assert!(png.data_url.starts_with("data:image/png;base64,"));

        for webp_name in [
            "assets/ok_vp8x.webp",
            "assets/ok_vp8l.webp",
            "assets/ok_vp8.webp",
        ] {
            let webp = policy.resolve_asset(webp_name).unwrap();
            assert_eq!(webp.format, RasterFormat::Webp);
            assert!(webp.data_url.starts_with("data:image/webp;base64,"));
        }

        for bad in [
            "assets/bad.jpg",
            "assets/bad.svg",
            "assets/bad.html",
            "assets/bad.exe",
        ] {
            assert_eq!(
                policy.resolve_asset(bad),
                Err(AssetError::UnsupportedFormat),
                "{bad} must be rejected"
            );
        }

        assert_eq!(
            policy.resolve_asset("assets/unlisted.png"),
            Err(AssetError::NotAllowlisted)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_traversal_absolute_paths_oversized_bytes_and_oversized_dimensions() {
        let dir = temp_dir("bounds");
        let assets = dir.join("assets");
        fs::create_dir_all(&assets).unwrap();

        let mut too_big_bytes = minimal_png(32, 32);
        too_big_bytes.resize(MAX_PLUGIN_ASSET_BYTES + 1, 0);
        fs::write(assets.join("heavy.png"), &too_big_bytes).unwrap();
        fs::write(assets.join("huge.png"), minimal_png(1025, 64)).unwrap();
        fs::write(assets.join("zero.png"), minimal_png(0, 64)).unwrap();
        fs::write(assets.join("exact_max.png"), minimal_png(1024, 1024)).unwrap();

        let policy = PluginAssetPolicy::directory(
            dir.clone(),
            [
                "assets/heavy.png",
                "assets/huge.png",
                "assets/zero.png",
                "assets/exact_max.png",
            ]
            .into_iter()
            .map(String::from),
            [],
        )
        .unwrap();

        for traversal in [
            "../secret.png",
            "assets/../secret.png",
            "/etc/passwd",
            "C:/Windows/win.ini",
            "assets\\ok.png",
            "./assets/exact_max.png",
        ] {
            assert_eq!(
                policy.resolve_asset(traversal),
                Err(AssetError::InvalidPath),
                "{traversal:?} must be rejected as InvalidPath"
            );
        }

        assert!(matches!(
            policy.resolve_asset("assets/heavy.png"),
            Err(AssetError::TooLarge { .. })
        ));
        assert_eq!(
            policy.resolve_asset("assets/huge.png"),
            Err(AssetError::InvalidDimensions {
                width: 1025,
                height: 64
            })
        );
        assert_eq!(
            policy.resolve_asset("assets/zero.png"),
            Err(AssetError::InvalidDimensions {
                width: 0,
                height: 64
            })
        );
        assert!(policy.resolve_asset("assets/exact_max.png").is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_symlinks_and_windows_junctions_on_asset_segments() {
        let dir = temp_dir("links");
        let outside = temp_dir("links-outside");
        let outside_png = outside.join("leak.png");
        fs::write(&outside_png, minimal_png(16, 16)).unwrap();

        let link_dir = dir.join("assets");
        #[cfg(windows)]
        {
            // Create a Windows directory junction (`mklink /J`) — works without SeCreateSymbolicLinkPrivilege!
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &link_dir.to_string_lossy(),
                    &outside.to_string_lossy(),
                ])
                .output()
                .expect("run mklink /J");
            assert!(
                status.status.success(),
                "mklink /J failed: {}",
                String::from_utf8_lossy(&status.stderr)
            );
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, &link_dir).expect("create symlink");
        }

        let policy = PluginAssetPolicy::directory(
            dir.clone(),
            ["assets/leak.png".to_string()],
            [],
        )
        .unwrap();
        assert_eq!(
            policy.resolve_asset("assets/leak.png"),
            Err(AssetError::LinkOrReparsePoint)
        );

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn per_producer_remote_image_origin_allowlist_blocks_native_cdns_for_cs2() {
        let mut bundled = BTreeMap::new();
        bundled.insert(
            "assets/icon.png".to_string(),
            include_bytes!("../plugin-seeds/cs2/assets/icon.png").as_slice(),
        );
        // CS2 has empty remote_image_origins.
        let cs2_policy = PluginAssetPolicy::bundled(bundled, []).unwrap();

        // Bundled CS2 PNG icon passes.
        let resolved_icon =
            resolve_plugin_image_ref(Some(&cs2_policy), "asset:assets/icon.png");
        assert!(resolved_icon
            .as_deref()
            .is_some_and(|u| u.starts_with("data:image/png;base64,")));

        // Native osu! and League CDNs MUST be rejected on CS2 sidecars despite CSP.
        assert_eq!(
            resolve_plugin_image_ref(
                Some(&cs2_policy),
                "https://assets.ppy.sh/beatmaps/12345/covers/cover.jpg"
            ),
            None
        );
        assert_eq!(
            resolve_plugin_image_ref(
                Some(&cs2_policy),
                "https://ddragon.leagueoflegends.com/cdn/14.1.1/img/champion/Ahri.png"
            ),
            None
        );

        // Missing/uninstalled producer falls back cleanly to None.
        assert_eq!(resolve_plugin_image_ref(None, "asset:assets/icon.png"), None);
        assert_eq!(
            resolve_plugin_image_ref(None, "https://cdn.example.com/icon.png"),
            None
        );

        // A producer that explicitly allowlists an origin allows only that exact origin.
        let allowlisted = PluginAssetPolicy::bundled(
            BTreeMap::new(),
            ["https://cdn.example.com".to_string()],
        )
        .unwrap();
        assert_eq!(
            resolve_plugin_image_ref(Some(&allowlisted), "https://cdn.example.com/a/b.png"),
            Some("https://cdn.example.com/a/b.png".to_string())
        );
        assert_eq!(
            resolve_plugin_image_ref(Some(&allowlisted), "https://evil.example.com/a/b.png"),
            None
        );
        assert_eq!(
            resolve_plugin_image_ref(Some(&allowlisted), "http://cdn.example.com/a/b.png"),
            None
        );
        assert_eq!(
            resolve_plugin_image_ref(Some(&allowlisted), "https://user@cdn.example.com/a.png"),
            None
        );
    }

    #[test]
    fn external_url_validation_requires_https_without_userinfo_or_scripts() {
        assert_eq!(
            validate_external_https_url("https://Example.COM/match/123?tab=stats"),
            Some("https://example.com/match/123?tab=stats".to_string())
        );
        for bad in [
            "http://example.com/match/123",
            "javascript:alert(1)",
            "file:///C:/Windows/System32/calc.exe",
            "data:text/html,<script>alert(1)</script>",
            "https://user:pass@example.com/",
            "https://example.com/bad\nheader",
            "",
        ] {
            assert_eq!(
                validate_external_https_url(bad),
                None,
                "{bad:?} must be rejected"
            );
        }
    }
}

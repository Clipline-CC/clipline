//! Host-enforced asset and URL security for game-tracker plugins.
//!
//! Every `asset:` path and remote `image_ref` URL emitted by a plugin is
//! validated against **that producer's** manifest allowlist before it reaches
//! the WebView:
//! - `asset:<rel>`: must be explicitly declared in the producer's manifest
//!   allowlist under `assets/`, must be a clean relative path with no traversal,
//!   must traverse zero symlinks or Windows reparse points (verified with
//!   handle-anchored opens at load/approval time and snapshotted into immutable
//!   in-memory bytes), must be `<= 512 KiB`, must match static PNG or WebP magic
//!   bytes and header structure (explicitly rejecting JPEG, SVG, HTML, EXE,
//!   truncated headers, and animated PNG/WebP), and must have dimensions
//!   `1..=1024` x `1..=1024`.
//! - Remote `https://...` `image_ref`: origin must appear in **that producer's**
//!   `remote_image_origins` allowlist (so CS2 sidecars cannot piggyback on
//!   native osu! or League CDN origins even though those origins appear in CSP).
//! - External `url` links: must be `https://` with a valid public host and no
//!   userinfo or control characters.
//! - Missing/uninstalled producer: resolves to `None` so the UI falls back
//!   cleanly to built-in glyphs/text.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
pub(crate) use clipline_plugin_protocol::urls::{
    normalize_assets_subtree_path, normalize_relative_asset_path, parse_https_url_and_origin,
    validate_external_https_url,
};
use clipline_storage::is_link_or_reparse_point;

pub(crate) const MAX_PLUGIN_ASSET_BYTES: usize = 512 * 1024;
pub(crate) const MAX_PLUGIN_ASSET_DIMENSION: u32 = 1024;
pub(crate) const MAX_PLUGIN_MANIFEST_BYTES: usize = 256 * 1024;
pub(crate) const MAX_PLUGIN_ASSET_COUNT: usize = 64;
pub(crate) const MAX_PLUGIN_AGGREGATE_ASSET_BYTES: usize = 8 * 1024 * 1024;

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
    LinkOrReparsePoint,
    NotRegularFile,
    Io(String),
    InvalidUtf8,
    TooLarge { bytes: usize },
    UnsupportedFormat,
    InvalidDimensions { width: u32, height: u32 },
}

impl std::fmt::Display for AssetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAllowlisted => write!(f, "asset path is not declared in manifest"),
            Self::InvalidPath => write!(f, "invalid relative asset path"),
            Self::LinkOrReparsePoint => write!(f, "symlinks and reparse points are not allowed"),
            Self::NotRegularFile => write!(f, "target is not a regular file"),
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::InvalidUtf8 => write!(f, "file is not valid UTF-8"),
            Self::TooLarge { bytes } => write!(f, "file exceeds byte limit ({bytes} bytes)"),
            Self::UnsupportedFormat => write!(f, "unsupported or malformed raster image format"),
            Self::InvalidDimensions { width, height } => {
                write!(f, "invalid image dimensions {width}x{height}")
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum PluginAssetSource {
    /// Embedded read-only bytes keyed by normalized relative path (`assets/icon.png`).
    /// Bundled first-party worker plugins no longer ship, so this source exists only
    /// for the frozen test fixtures.
    #[cfg(test)]
    Bundled(BTreeMap<String, &'static [u8]>),
    /// Immutable in-memory snapshot of validated local-folder assets captured at
    /// load/approval time (zero disk reads on clip scan, immune to post-load disk edits).
    Snapshot(Arc<BTreeMap<String, ValidatedRaster>>),
}

#[derive(Debug, Clone)]
pub(crate) struct PluginAssetPolicy {
    pub(crate) allowed_assets: BTreeSet<String>,
    pub(crate) remote_image_origins: BTreeSet<String>,
    pub(crate) source: PluginAssetSource,
}

impl PluginAssetPolicy {
    #[cfg(test)]
    pub(crate) fn bundled(
        assets: BTreeMap<String, &'static [u8]>,
        remote_image_origins: impl IntoIterator<Item = String>,
    ) -> Result<Self, String> {
        let mut allowed_assets = BTreeSet::new();
        let mut normalized_map = BTreeMap::new();
        for (raw_path, bytes) in assets {
            let norm = normalize_assets_subtree_path(&raw_path)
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

    /// Snapshot and validate every declared local asset under `canonical_root`
    /// into immutable in-memory bytes. Any invalid path, link/reparse point,
    /// format error, dimension violation, or count/byte limit violation rejects
    /// the entire candidate.
    #[cfg(test)]
    pub(crate) fn snapshot_from_directory(
        canonical_root: &Path,
        declared_assets: impl IntoIterator<Item = String>,
        remote_image_origins: impl IntoIterator<Item = String>,
    ) -> Result<Self, String> {
        let (policy, _) = Self::snapshot_from_directory_with_bytes(
            canonical_root,
            declared_assets,
            remote_image_origins,
        )?;
        Ok(policy)
    }

    /// Same as [`Self::snapshot_from_directory`], also returning the exact raw
    /// bytes read from disk for each normalized asset path so callers verifying
    /// `content_sha256` hash the exact bytes that were loaded (zero TOCTOU).
    pub(crate) fn snapshot_from_directory_with_bytes(
        canonical_root: &Path,
        declared_assets: impl IntoIterator<Item = String>,
        remote_image_origins: impl IntoIterator<Item = String>,
    ) -> Result<(Self, BTreeMap<String, Vec<u8>>), String> {
        let origins = normalize_origins(remote_image_origins)?;
        let mut allowed_assets = BTreeSet::new();
        let mut snapshot = BTreeMap::new();
        let mut raw_bytes = BTreeMap::new();
        let mut aggregate_bytes: usize = 0;

        for raw_path in declared_assets {
            let norm = normalize_assets_subtree_path(&raw_path).ok_or_else(|| {
                format!("manifest asset path {raw_path:?} must lie strictly under assets/")
            })?;
            if !allowed_assets.insert(norm.clone()) {
                continue;
            }
            if allowed_assets.len() > MAX_PLUGIN_ASSET_COUNT {
                return Err(format!(
                    "plugin declares more than {MAX_PLUGIN_ASSET_COUNT} assets"
                ));
            }
            let bytes =
                read_verified_bytes_under_root(canonical_root, &norm, MAX_PLUGIN_ASSET_BYTES)
                    .map_err(|err| format!("failed to load declared asset {norm:?}: {err}"))?;
            aggregate_bytes = aggregate_bytes.saturating_add(bytes.len());
            if aggregate_bytes > MAX_PLUGIN_AGGREGATE_ASSET_BYTES {
                return Err(format!(
                    "plugin declared assets exceed aggregate limit of {MAX_PLUGIN_AGGREGATE_ASSET_BYTES} bytes"
                ));
            }
            let validated = validate_raster_bytes(&bytes)
                .map_err(|err| format!("invalid declared asset {norm:?}: {err}"))?;
            snapshot.insert(norm.clone(), validated);
            raw_bytes.insert(norm, bytes);
        }

        Ok((
            Self {
                allowed_assets,
                remote_image_origins: origins,
                source: PluginAssetSource::Snapshot(Arc::new(snapshot)),
            },
            raw_bytes,
        ))
    }

    /// Resolve a `asset:<rel>` path against this producer's manifest allowlist
    /// and raster validation rules.
    pub(crate) fn resolve_asset(&self, asset_rel: &str) -> Result<ValidatedRaster, AssetError> {
        let norm = normalize_assets_subtree_path(asset_rel).ok_or(AssetError::InvalidPath)?;
        if !self.allowed_assets.contains(&norm) {
            return Err(AssetError::NotAllowlisted);
        }

        match &self.source {
            #[cfg(test)]
            PluginAssetSource::Bundled(map) => {
                let bytes = map.get(&norm).copied().ok_or(AssetError::NotAllowlisted)?;
                validate_raster_bytes(bytes)
            }
            PluginAssetSource::Snapshot(map) => {
                map.get(&norm).cloned().ok_or(AssetError::NotAllowlisted)
            }
        }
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
/// producer's policy. When the producer is missing/uninstalled (`policy == None`),
/// falls back to `is_cached_remote` for normalized `https://...` references so
/// warm scoped disk cache entries still render via `mode=cache` (zero outbound
/// network I/O), while uncached references and `asset:` paths degrade to `None`.
pub(crate) fn resolve_plugin_image_ref_with_cache(
    policy: Option<&PluginAssetPolicy>,
    image_ref: &str,
    cached_remote: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    if let Some(rel) = image_ref.strip_prefix("asset:") {
        let policy = policy?;
        return policy.resolve_asset(rel).ok().map(|v| v.data_url);
    }
    if image_ref.starts_with("https://") {
        if let Some(policy) = policy {
            return policy.validate_remote_image_url(image_ref);
        }
        let (_, normalized) = parse_https_url_and_origin(image_ref)?;
        return cached_remote(&normalized);
    }
    None
}

/// Resolve a plugin `image_ref` (`asset:<rel>` or `https://...`) using the
/// producer's policy. Returns `None` when the producer is missing/uninstalled
/// or when the reference violates any allowlist/format/security rule.
#[cfg(test)]
pub(crate) fn resolve_plugin_image_ref(
    policy: Option<&PluginAssetPolicy>,
    image_ref: &str,
) -> Option<String> {
    resolve_plugin_image_ref_with_cache(policy, image_ref, |_| None)
}

fn normalize_origins(origins: impl IntoIterator<Item = String>) -> Result<BTreeSet<String>, String> {
    let mut set = BTreeSet::new();
    for raw in origins {
        let origin = clipline_plugin_protocol::normalize_https_origin(&raw).ok_or_else(|| {
            format!("remote_image_origins entry {raw:?} must be a valid public https:// origin (no path, query, fragment, or IP/localhost)")
        })?;
        set.insert(origin);
    }
    Ok(set)
}

/// Canonicalize a local plugin root folder while rejecting symlinks and Windows
/// reparse points on the folder itself and every named ancestor component.
pub(crate) fn canonicalize_verified_root(root: &Path) -> Result<PathBuf, AssetError> {
    if root.as_os_str().is_empty() {
        return Err(AssetError::InvalidPath);
    }

    // Reject symlinks/reparse points on the caller-supplied root and every named ancestor.
    for ancestor in root.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor.file_name().is_none() {
            continue;
        }
        let meta = fs::symlink_metadata(ancestor).map_err(|e| AssetError::Io(e.to_string()))?;
        if is_link_or_reparse_point(&meta) {
            return Err(AssetError::LinkOrReparsePoint);
        }
    }

    let root_meta = fs::symlink_metadata(root).map_err(|e| AssetError::Io(e.to_string()))?;
    if is_link_or_reparse_point(&root_meta) {
        return Err(AssetError::LinkOrReparsePoint);
    }
    if !root_meta.is_dir() {
        return Err(AssetError::NotRegularFile);
    }

    let canonical = fs::canonicalize(root).map_err(|e| AssetError::Io(e.to_string()))?;
    for ancestor in canonical.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor.file_name().is_none() {
            continue;
        }
        let meta = fs::symlink_metadata(ancestor).map_err(|e| AssetError::Io(e.to_string()))?;
        if is_link_or_reparse_point(&meta) {
            return Err(AssetError::LinkOrReparsePoint);
        }
    }
    Ok(canonical)
}

/// Handle-anchored, bounded read of a relative file under a verified canonical
/// plugin root. Rejects symlinks/reparse points on the root, every intermediate
/// directory, and the opened leaf handle, and confirms the kernel's final
/// resolved path for the opened handle matches `canonical_root/<normalized_rel>`.
pub(crate) fn read_verified_bytes_under_root(
    canonical_root: &Path,
    normalized_rel: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, AssetError> {
    let rel = normalize_relative_asset_path(normalized_rel).ok_or(AssetError::InvalidPath)?;

    let root_meta =
        fs::symlink_metadata(canonical_root).map_err(|e| AssetError::Io(e.to_string()))?;
    if is_link_or_reparse_point(&root_meta) {
        return Err(AssetError::LinkOrReparsePoint);
    }
    if !root_meta.is_dir() {
        return Err(AssetError::NotRegularFile);
    }

    let mut current = canonical_root.to_path_buf();
    let segments: Vec<&str> = rel.split('/').collect();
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
            if meta.len() > max_bytes as u64 {
                return Err(AssetError::TooLarge {
                    bytes: meta.len().min(usize::MAX as u64) as usize,
                });
            }
        } else if !meta.is_dir() {
            return Err(AssetError::NotRegularFile);
        }
    }

    let file = open_verified_handle(&current, canonical_root, &segments, max_bytes)?;
    let mut bytes = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| AssetError::Io(e.to_string()))?;
    if bytes.len() > max_bytes {
        return Err(AssetError::TooLarge { bytes: bytes.len() });
    }
    Ok(bytes)
}

/// Handle-anchored UTF-8 text read under a verified canonical plugin root
/// (used for `clipline-plugin.json` and entry `transform.js`).
pub(crate) fn read_verified_text_under_root(
    canonical_root: &Path,
    normalized_rel: &str,
    max_bytes: usize,
) -> Result<String, AssetError> {
    let bytes = read_verified_bytes_under_root(canonical_root, normalized_rel, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| AssetError::InvalidUtf8)
}

#[cfg(windows)]
fn open_verified_handle(
    target: &Path,
    canonical_root: &Path,
    segments: &[&str],
    max_bytes: usize,
) -> Result<fs::File, AssetError> {
    let file = crate::windows::open_file_no_reparse(target)
        .map_err(|e| AssetError::Io(e.to_string()))?;
    let meta = file.metadata().map_err(|e| AssetError::Io(e.to_string()))?;
    if is_link_or_reparse_point(&meta) {
        return Err(AssetError::LinkOrReparsePoint);
    }
    if !meta.is_file() {
        return Err(AssetError::NotRegularFile);
    }
    if meta.len() > max_bytes as u64 {
        return Err(AssetError::TooLarge {
            bytes: meta.len().min(usize::MAX as u64) as usize,
        });
    }

    // Confirm the kernel's resolved path for this exact opened handle matches
    // `canonical_root/<segments>` — catching any concurrent ancestor or
    // intermediate-directory junction swap between check and open.
    let actual = crate::windows::final_path_from_handle(&file)
        .map_err(|e| AssetError::Io(e.to_string()))?;
    let mut expected = canonical_root.to_path_buf();
    for seg in segments {
        expected.push(seg);
    }
    if !paths_equal_windows(&actual, &expected) {
        return Err(AssetError::LinkOrReparsePoint);
    }

    Ok(file)
}

#[cfg(windows)]
pub(crate) fn paths_equal_windows(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p.to_string_lossy();
        if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{}", unc.to_ascii_lowercase());
        }
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

#[cfg(not(windows))]
fn open_verified_handle(
    target: &Path,
    canonical_root: &Path,
    segments: &[&str],
    max_bytes: usize,
) -> Result<fs::File, AssetError> {
    let file = fs::File::open(target).map_err(|e| AssetError::Io(e.to_string()))?;
    let meta = file.metadata().map_err(|e| AssetError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(AssetError::NotRegularFile);
    }
    if meta.len() > max_bytes as u64 {
        return Err(AssetError::TooLarge {
            bytes: meta.len().min(usize::MAX as u64) as usize,
        });
    }
    let actual = fs::canonicalize(target).map_err(|e| AssetError::Io(e.to_string()))?;
    let mut expected = canonical_root.to_path_buf();
    for seg in segments {
        expected.push(seg);
    }
    if actual != expected {
        return Err(AssetError::LinkOrReparsePoint);
    }
    Ok(file)
}

/// Validate raw bytes as static PNG or WebP (magic bytes + strict headers +
/// dimensions `1..=1024` x `1..=1024`, size `<= 512 KiB`) and produce a base64
/// data URL for WebView display.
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

/// Strict static PNG header parser:
/// - Requires at least a complete 33-byte PNG signature + `IHDR` chunk (including CRC).
/// - Validates IHDR bit depth, color type, compression, filter, and interlace values.
/// - Walks subsequent chunks (when present) to reject truncated chunks and animated
///   PNG (`acTL`) chunks.
pub(crate) fn parse_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    // 8 (sig) + 4 (len=13) + 4 ("IHDR") + 13 (IHDR data) + 4 (CRC) = 33 bytes
    if bytes.len() < 33 || bytes[..8] != PNG_SIG {
        return None;
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().ok()?);
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    let bit_depth = bytes[24];
    let color_type = bytes[25];
    let compression = bytes[26];
    let filter = bytes[27];
    let interlace = bytes[28];

    if compression != 0 || filter != 0 || interlace > 1 {
        return None;
    }
    let valid_depth = match color_type {
        0 => matches!(bit_depth, 1 | 2 | 4 | 8 | 16),
        2 | 4 | 6 => matches!(bit_depth, 8 | 16),
        3 => matches!(bit_depth, 1 | 2 | 4 | 8),
        _ => false,
    };
    if !valid_depth {
        return None;
    }

    // Walk remaining chunks (if any) to reject truncated chunks and APNG (`acTL`).
    let mut offset = 33usize;
    while offset < bytes.len() {
        if offset.checked_add(12)? > bytes.len() {
            return None;
        }
        let chunk_len = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        let chunk_type = &bytes[offset + 4..offset + 8];
        if chunk_type == b"acTL" {
            return None;
        }
        let next = offset.checked_add(12)?.checked_add(chunk_len)?;
        if next > bytes.len() {
            return None;
        }
        offset = next;
        if chunk_type == b"IEND" {
            break;
        }
    }

    Some((width, height))
}

/// Strict static WebP header parser:
/// - Validates `RIFF` / `WEBP` framing and RIFF payload size against `bytes.len()`.
/// - Rejects truncated chunks, animated WebP (`VP8X` animation flag or `ANIM`/`ANMF`),
///   and `VP8X` canvas dimensions that disagree with the embedded `VP8 `/`VP8L` payload.
pub(crate) fn parse_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 30 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().ok()?) as usize;
    if riff_size < 12 {
        return None;
    }
    let riff_end = 8usize.checked_add(riff_size)?;
    if riff_end > bytes.len() {
        return None;
    }

    let chunk_type = &bytes[12..16];
    let chunk_len = u32::from_le_bytes(bytes[16..20].try_into().ok()?) as usize;
    let payload_end = 20usize.checked_add(chunk_len)?;
    if payload_end > riff_end {
        return None;
    }

    match chunk_type {
        b"VP8 " => parse_vp8_payload_dimensions(&bytes[20..payload_end]),
        b"VP8L" => parse_vp8l_payload_dimensions(&bytes[20..payload_end]),
        b"VP8X" => {
            if chunk_len != 10 {
                return None;
            }
            let flags = bytes[20];
            // Reject animation flag (bit 1) and reserved bits (bits 0, 6, 7).
            if (flags & 0x02) != 0 || (flags & 0xc1) != 0 {
                return None;
            }
            let w_minus_1 =
                u32::from(bytes[24]) | (u32::from(bytes[25]) << 8) | (u32::from(bytes[26]) << 16);
            let h_minus_1 =
                u32::from(bytes[27]) | (u32::from(bytes[28]) << 8) | (u32::from(bytes[29]) << 16);
            let canvas_w = w_minus_1.checked_add(1)?;
            let canvas_h = h_minus_1.checked_add(1)?;

            // Walk subsequent chunks to reject ANIM/ANMF/truncation and verify
            // consistency between the VP8X canvas and the embedded image payload.
            let mut offset = 30usize;
            let mut found_image_payload = false;
            while offset < riff_end {
                if offset.checked_add(8)? > riff_end {
                    return None;
                }
                let sub_type = &bytes[offset..offset + 4];
                let sub_len =
                    u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
                let sub_start = offset + 8;
                let sub_end = sub_start.checked_add(sub_len)?;
                let padded_end = sub_end.checked_add(sub_len & 1)?;
                if sub_end > riff_end || padded_end > bytes.len() {
                    return None;
                }
                if sub_type == b"ANIM" || sub_type == b"ANMF" {
                    return None;
                }
                if sub_type == b"VP8 " {
                    let (pw, ph) = parse_vp8_payload_dimensions(&bytes[sub_start..sub_end])?;
                    if pw != canvas_w || ph != canvas_h {
                        return None;
                    }
                    found_image_payload = true;
                } else if sub_type == b"VP8L" {
                    let (pw, ph) = parse_vp8l_payload_dimensions(&bytes[sub_start..sub_end])?;
                    if pw != canvas_w || ph != canvas_h {
                        return None;
                    }
                    found_image_payload = true;
                }
                offset = padded_end;
            }

            if !found_image_payload {
                return None;
            }
            Some((canvas_w, canvas_h))
        }
        _ => None,
    }
}

fn parse_vp8_payload_dimensions(payload: &[u8]) -> Option<(u32, u32)> {
    // 3-byte frame tag (bit 0 == 0 for keyframe), 3-byte start code 0x9d 0x01 0x2a,
    // 2-byte little-endian width (low 14 bits), 2-byte little-endian height (low 14 bits).
    if payload.len() < 10 || (payload[0] & 1) != 0 || payload[3..6] != [0x9d, 0x01, 0x2a] {
        return None;
    }
    let raw_w = u16::from_le_bytes(payload[6..8].try_into().ok()?);
    let raw_h = u16::from_le_bytes(payload[8..10].try_into().ok()?);
    Some((u32::from(raw_w & 0x3fff), u32::from(raw_h & 0x3fff)))
}

fn parse_vp8l_payload_dimensions(payload: &[u8]) -> Option<(u32, u32)> {
    // Signature byte 0x2f followed by packed 28-bit (width-1, height-1).
    if payload.len() < 5 || payload[0] != 0x2f {
        return None;
    }
    let bits = u32::from_le_bytes(payload[1..5].try_into().ok()?);
    let width = (bits & 0x3fff) + 1;
    let height = ((bits >> 14) & 0x3fff) + 1;
    Some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // VP8X (18 bytes) + embedded matching VP8L chunk (14 bytes: 8 header + 5 payload + 1 pad)
        let mut out = vec![0u8; 44];
        out[0..4].copy_from_slice(b"RIFF");
        out[4..8].copy_from_slice(&36u32.to_le_bytes()); // 4 ("WEBP") + 18 (VP8X) + 14 (VP8L+pad)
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
        // Embedded VP8L chunk matching canvas
        out[30..34].copy_from_slice(b"VP8L");
        out[34..38].copy_from_slice(&5u32.to_le_bytes());
        out[38] = 0x2f;
        let bits = ((width - 1) & 0x3fff) | (((height - 1) & 0x3fff) << 14);
        out[39..43].copy_from_slice(&bits.to_le_bytes());
        out[43] = 0; // RIFF even-byte padding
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

    fn create_dir_link(link_path: &Path, target_dir: &Path) -> bool {
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &link_path.to_string_lossy(),
                    &target_dir.to_string_lossy(),
                ])
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target_dir, link_path).is_ok()
        }
    }

    #[test]
    fn snapshot_accepts_valid_png_and_webp_and_survives_disk_edits_or_deletion() {
        let dir = temp_dir("snapshot-ok");
        let assets = dir.join("assets");
        fs::create_dir_all(&assets).unwrap();

        fs::write(assets.join("ok.png"), minimal_png(64, 64)).unwrap();
        fs::write(assets.join("ok_vp8x.webp"), minimal_webp_vp8x(128, 128)).unwrap();
        fs::write(assets.join("ok_vp8l.webp"), minimal_webp_vp8l(32, 32)).unwrap();
        fs::write(assets.join("ok_vp8.webp"), minimal_webp_vp8(48, 48)).unwrap();
        fs::write(assets.join("unlisted.png"), minimal_png(16, 16)).unwrap();

        let root = canonicalize_verified_root(&dir).unwrap();
        let policy = PluginAssetPolicy::snapshot_from_directory(
            &root,
            [
                "assets/ok.png",
                "assets/ok_vp8x.webp",
                "assets/ok_vp8l.webp",
                "assets/ok_vp8.webp",
            ]
            .into_iter()
            .map(String::from),
            [],
        )
        .unwrap();

        // Delete the entire source directory after activation — snapshotted bytes remain intact.
        fs::remove_dir_all(&dir).unwrap();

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

        // Separate read-time sidecar assertions: unlisted or traversal refs degrade to None.
        assert_eq!(
            resolve_plugin_image_ref(Some(&policy), "asset:assets/unlisted.png"),
            None
        );
        for traversal in [
            "asset:../secret.png",
            "asset:assets/../secret.png",
            "asset:/etc/passwd",
            "asset:C:/Windows/win.ini",
            "asset:assets\\ok.png",
            "asset:./assets/ok.png",
            "asset:transform.js",
        ] {
            assert_eq!(
                resolve_plugin_image_ref(Some(&policy), traversal),
                None,
                "{traversal:?} must degrade to None at read time"
            );
        }
    }

    #[test]
    fn bad_declared_asset_rejects_candidate_at_load_time() {
        let dir = temp_dir("bad-declared");
        let assets = dir.join("assets");
        fs::create_dir_all(&assets).unwrap();

        fs::write(assets.join("bad.jpg"), [0xff, 0xd8, 0xff, 0xe0, 0, 16]).unwrap();
        fs::write(assets.join("bad.svg"), b"<svg xmlns='http://www.w3.org/2000/svg'/>").unwrap();
        fs::write(assets.join("bad.html"), b"<html><script>alert(1)</script></html>").unwrap();
        fs::write(assets.join("bad.exe"), b"MZ\x90\x00\x03\x00\x00\x00").unwrap();
        fs::write(dir.join("outside_assets.png"), minimal_png(16, 16)).unwrap();

        let mut too_big_bytes = minimal_png(32, 32);
        too_big_bytes.resize(MAX_PLUGIN_ASSET_BYTES + 1, 0);
        fs::write(assets.join("heavy.png"), &too_big_bytes).unwrap();
        fs::write(assets.join("huge.png"), minimal_png(1025, 64)).unwrap();
        fs::write(assets.join("zero.png"), minimal_png(0, 64)).unwrap();

        let root = canonicalize_verified_root(&dir).unwrap();
        for bad in [
            "assets/bad.jpg",
            "assets/bad.svg",
            "assets/bad.html",
            "assets/bad.exe",
            "outside_assets.png",
            "assets/heavy.png",
            "assets/huge.png",
            "assets/zero.png",
            "assets/missing.png",
        ] {
            assert!(
                PluginAssetPolicy::snapshot_from_directory(&root, [bad.to_string()], []).is_err(),
                "candidate with bad declared asset {bad:?} must be rejected"
            );
        }

        // Exact max dimension succeeds.
        fs::write(assets.join("exact_max.png"), minimal_png(1024, 1024)).unwrap();
        assert!(PluginAssetPolicy::snapshot_from_directory(
            &root,
            ["assets/exact_max.png".to_string()],
            []
        )
        .is_ok());

        // Handle-anchored UTF-8 text reads enforce UTF-8 validity and byte cap on all platforms.
        fs::write(dir.join("manifest.json"), r#"{"ok":true}"#).unwrap();
        assert_eq!(
            read_verified_text_under_root(&root, "manifest.json", MAX_PLUGIN_MANIFEST_BYTES),
            Ok(r#"{"ok":true}"#.to_string())
        );
        fs::write(dir.join("bad_utf8.txt"), [0xff, 0xfe, 0xfd]).unwrap();
        assert_eq!(
            read_verified_text_under_root(&root, "bad_utf8.txt", MAX_PLUGIN_MANIFEST_BYTES),
            Err(AssetError::InvalidUtf8)
        );
        fs::write(dir.join("oversized.txt"), vec![b'a'; MAX_PLUGIN_MANIFEST_BYTES + 1]).unwrap();
        assert!(matches!(
            read_verified_text_under_root(&root, "oversized.txt", MAX_PLUGIN_MANIFEST_BYTES),
            Err(AssetError::TooLarge { .. })
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tightened_png_and_webp_parsers_reject_truncated_animated_and_mismatched_headers() {
        // 24-byte truncated PNG (short of complete 33-byte IHDR chunk) must fail.
        let full_png = minimal_png(32, 32);
        assert_eq!(parse_png_dimensions(&full_png[..24]), None);
        assert_eq!(parse_png_dimensions(&full_png[..32]), None);
        assert_eq!(parse_png_dimensions(&full_png), Some((32, 32)));

        // APNG with `acTL` chunk must fail.
        let mut apng = minimal_png(32, 32);
        apng.extend_from_slice(&8u32.to_be_bytes());
        apng.extend_from_slice(b"acTL");
        apng.extend_from_slice(&[0u8; 8]);
        apng.extend_from_slice(&[0u8; 4]);
        assert_eq!(parse_png_dimensions(&apng), None);

        // Truncated trailing PNG chunk must fail.
        let mut trunc_chunk = minimal_png(32, 32);
        trunc_chunk.extend_from_slice(&100u32.to_be_bytes());
        trunc_chunk.extend_from_slice(b"IDAT");
        trunc_chunk.extend_from_slice(&[0u8; 4]);
        assert_eq!(parse_png_dimensions(&trunc_chunk), None);

        // Animated WebP (VP8X animation flag bit 1) must fail.
        let mut anim_webp = minimal_webp_vp8x(64, 64);
        anim_webp[20] |= 0x02;
        assert_eq!(parse_webp_dimensions(&anim_webp), None);

        // VP8X canvas mismatch vs embedded VP8L payload must fail.
        let mut mismatch_webp = minimal_webp_vp8x(64, 64);
        let wrong_bits: u32 = ((32 - 1) & 0x3fff) | (((32 - 1) & 0x3fff) << 14);
        mismatch_webp[39..43].copy_from_slice(&wrong_bits.to_le_bytes());
        assert_eq!(parse_webp_dimensions(&mismatch_webp), None);

        // VP8X without any image payload chunk must fail.
        let mut bare_vp8x = vec![0u8; 30];
        bare_vp8x[0..4].copy_from_slice(b"RIFF");
        bare_vp8x[4..8].copy_from_slice(&22u32.to_le_bytes());
        bare_vp8x[8..12].copy_from_slice(b"WEBP");
        bare_vp8x[12..16].copy_from_slice(b"VP8X");
        bare_vp8x[16..20].copy_from_slice(&10u32.to_le_bytes());
        assert_eq!(parse_webp_dimensions(&bare_vp8x), None);

        // Truncated RIFF size exceeding buffer must fail.
        let mut trunc_riff = minimal_webp_vp8l(32, 32);
        trunc_riff[4..8].copy_from_slice(&999u32.to_le_bytes());
        assert_eq!(parse_webp_dimensions(&trunc_riff), None);
    }

    #[test]
    fn rejects_symlinks_and_windows_junctions_on_root_ancestor_and_asset_segments() {
        let dir = temp_dir("links");
        let outside = temp_dir("links-outside");
        fs::write(outside.join("leak.png"), minimal_png(16, 16)).unwrap();

        // 1. Intermediate `assets/` directory junction.
        let link_assets = dir.join("assets");
        if !create_dir_link(&link_assets, &outside) {
            let _ = fs::remove_dir_all(&dir);
            let _ = fs::remove_dir_all(&outside);
            return;
        }
        let root = canonicalize_verified_root(&dir).unwrap();
        assert_eq!(
            read_verified_bytes_under_root(&root, "assets/leak.png", MAX_PLUGIN_ASSET_BYTES),
            Err(AssetError::LinkOrReparsePoint)
        );
        assert!(PluginAssetPolicy::snapshot_from_directory(
            &root,
            ["assets/leak.png".to_string()],
            []
        )
        .is_err());

        // 2. Root itself is a junction.
        let link_root = temp_dir("links-root-parent").join("plugin_link");
        let _ = fs::create_dir_all(link_root.parent().unwrap());
        if create_dir_link(&link_root, &outside) {
            assert_eq!(
                canonicalize_verified_root(&link_root),
                Err(AssetError::LinkOrReparsePoint)
            );
            // 3. Ancestor of root is a junction.
            let nested_real = outside.join("nested");
            fs::create_dir_all(&nested_real).unwrap();
            assert_eq!(
                canonicalize_verified_root(&link_root.join("nested")),
                Err(AssetError::LinkOrReparsePoint)
            );
        }

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(link_root.parent().unwrap());
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn snapshot_enforces_asset_count_and_aggregate_byte_caps() {
        let dir = temp_dir("caps");
        let assets = dir.join("assets");
        fs::create_dir_all(&assets).unwrap();

        let png = minimal_png(16, 16);
        let mut names = Vec::new();
        for idx in 0..=MAX_PLUGIN_ASSET_COUNT {
            let rel = format!("assets/icon_{idx}.png");
            fs::write(dir.join(&rel), &png).unwrap();
            names.push(rel);
        }
        let root = canonicalize_verified_root(&dir).unwrap();
        let err = PluginAssetPolicy::snapshot_from_directory(&root, names, [])
            .expect_err("more than MAX_PLUGIN_ASSET_COUNT assets must fail");
        assert!(err.contains("more than"), "{err}");

        // Aggregate byte cap: 17 files of 500 KiB each > 8 MiB.
        let agg_dir = temp_dir("agg-caps");
        fs::create_dir_all(agg_dir.join("assets")).unwrap();
        let mut big_png = minimal_png(32, 32);
        // Valid padding inside an ancillary tEXt chunk so PNG chunk parser accepts it.
        let payload_len = 500 * 1024;
        big_png.extend_from_slice(&(payload_len as u32).to_be_bytes());
        big_png.extend_from_slice(b"tEXt");
        big_png.resize(big_png.len() + payload_len + 4, 0);
        let mut agg_names = Vec::new();
        for idx in 0..17 {
            let rel = format!("assets/big_{idx}.png");
            fs::write(agg_dir.join(&rel), &big_png).unwrap();
            agg_names.push(rel);
        }
        let agg_root = canonicalize_verified_root(&agg_dir).unwrap();
        let agg_err = PluginAssetPolicy::snapshot_from_directory(&agg_root, agg_names, [])
            .expect_err("aggregate bytes > 8 MiB must fail");
        assert!(agg_err.contains("aggregate"), "{agg_err}");

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&agg_dir);
    }

    #[test]
    fn per_producer_remote_image_origin_allowlist_blocks_native_cdns_for_cs2() {
        let mut bundled = BTreeMap::new();
        bundled.insert(
            "assets/icon.png".to_string(),
            include_bytes!(
                "../../../crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/assets/icon.png"
            )
            .as_slice(),
        );
        // CS2 has empty remote_image_origins.
        let cs2_policy = PluginAssetPolicy::bundled(bundled, []).unwrap();

        // Frozen CS2 fixture PNG icon passes the tightened static PNG validator.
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

        // Missing/uninstalled producer falls back cleanly to None unless the
        // normalized https:// URL is already present in that producer's scoped disk cache.
        assert_eq!(resolve_plugin_image_ref(None, "asset:assets/icon.png"), None);
        assert_eq!(
            resolve_plugin_image_ref(None, "https://cdn.example.com/icon.png"),
            None
        );
        assert_eq!(
            resolve_plugin_image_ref_with_cache(
                None,
                "https://CDN.EXAMPLE.COM:443/icon.png",
                |norm| (norm == "https://cdn.example.com/icon.png").then(|| norm.to_string())
            ),
            Some("https://cdn.example.com/icon.png".to_string())
        );
        assert_eq!(
            resolve_plugin_image_ref_with_cache(
                None,
                "http://clipline-img.localhost/img?scope=x&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Ficon.png",
                |norm| Some(norm.to_string())
            ),
            None
        );
        assert_eq!(
            resolve_plugin_image_ref_with_cache(
                None,
                "clipline-img://localhost/img?scope=x&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Ficon.png",
                |norm| Some(norm.to_string())
            ),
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
            "https://127.0.0.1/admin",
            "https://localhost/admin",
            "https://[::ffff:127.0.0.1]/admin",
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

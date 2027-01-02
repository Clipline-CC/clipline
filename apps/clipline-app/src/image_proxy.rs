//! Per-producer-scoped asynchronous host image proxy (`clipline-img`),
//! single-file atomic disk LRU cache, tightened raster header sniffer,
//! SSRF/DNS-pinned fetcher, and non-blocking clip artwork prefetch/backfill.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use clipline_events::{ClipMarkers, MetadataGroup, ParsedPluginData};
use clipline_plugin_protocol::ids::{LEAGUE_OF_LEGENDS_ID, OSU_ID};
use clipline_plugin_protocol::urls::parse_https_url_and_origin;
use clipline_plugin_protocol::validate_plugin_id;
use clipline_storage::is_link_or_reparse_point;
use sha2::{Digest, Sha256};
use tokio::sync::{watch, Semaphore};

pub(crate) const IMAGE_PROXY_SCHEME: &str = "clipline-img";
#[cfg(feature = "tauri-shell")]
pub(crate) const IMAGE_PROXY_ALLOW_ORIGIN: &str = "http://tauri.localhost";
pub(crate) const IMAGE_CACHE_UPDATED_EVENT: &str = "image-cache-updated";

pub(crate) const MAX_REMOTE_IMAGE_BYTES: usize = 2 * 1024 * 1024;
pub(crate) const MAX_REMOTE_IMAGE_DIMENSION: u32 = 2048;
pub(crate) const MAX_IMAGE_CACHE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_IMAGE_CACHE_ENTRIES: usize = 2_000;
pub(crate) const MAX_CONCURRENT_FETCHES: usize = 4;
pub(crate) const MAX_PENDING_FETCHES: usize = 64;
pub(crate) const NEGATIVE_CACHE_TTL: Duration = Duration::from_secs(60);
pub(crate) const FETCH_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const MAX_PROXY_QUERY_BYTES: usize = 4096;
pub(crate) const MAX_PREFETCH_URLS_PER_CLIP: usize = 32;
pub(crate) const MAX_BACKFILL_URLS_PER_SCAN: usize = 64;

const LEAGUE_CDN_ORIGIN: &str = "https://ddragon.leagueoflegends.com";
const OSU_CDN_ORIGIN: &str = "https://assets.ppy.sh";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteRasterFormat {
    Png,
    Jpeg,
    Webp,
}

impl RemoteRasterFormat {
    pub(crate) fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SniffedRemoteRaster {
    pub(crate) format: RemoteRasterFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProxyMode {
    Cache,
    Fetch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProxyRequest {
    pub(crate) scope: String,
    pub(crate) mode: ProxyMode,
    pub(crate) origin: String,
    pub(crate) normalized_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProxyHttpResponse {
    pub(crate) status: u16,
    pub(crate) content_type: &'static str,
    pub(crate) cache_control: &'static str,
    pub(crate) body: Vec<u8>,
}

impl ProxyHttpResponse {
    pub(crate) fn ok(content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status: 200,
            content_type,
            cache_control: "private, max-age=86400",
            body,
        }
    }

    pub(crate) fn error(status: u16) -> Self {
        Self {
            status,
            content_type: "text/plain; charset=utf-8",
            cache_control: "no-store",
            body: Vec::new(),
        }
    }

    #[cfg(not(feature = "tauri-shell"))]
    fn into_ipc_response(self) -> serde_json::Value {
        use base64::Engine;
        serde_json::json!({
            "status": self.status,
            "contentType": self.content_type,
            "cacheControl": self.cache_control,
            "body": base64::engine::general_purpose::STANDARD.encode(self.body),
        })
    }

    #[cfg(feature = "tauri-shell")]
    pub(crate) fn into_tauri_http_response(self) -> tauri::http::Response<Vec<u8>> {
        // Unconditional `Access-Control-Allow-Origin: http://tauri.localhost`
        // with NO `Vary: Origin` so WebView2's HTTP cache does not split
        // `<img>` and CORS CSS `mask-image` requests for the same URL.
        tauri::http::Response::builder()
            .status(self.status)
            .header("Content-Type", self.content_type)
            .header("Cache-Control", self.cache_control)
            .header("X-Content-Type-Options", "nosniff")
            .header("Access-Control-Allow-Origin", IMAGE_PROXY_ALLOW_ORIGIN)
            .body(self.body)
            .unwrap_or_else(|_| {
                tauri::http::Response::builder()
                    .status(500)
                    .body(Vec::new())
                    .expect("fallback 500 response")
            })
    }
}

#[cfg(not(feature = "tauri-shell"))]
pub(crate) async fn image_response(app: &crate::ipc::AppHandle, uri: &str) -> serde_json::Value {
    let cache = app.state::<Arc<ImageProxyCache>>();
    match parse_proxy_request("GET", uri) {
        Ok(request) => cache.handle_request(request).await,
        Err(status) => ProxyHttpResponse::error(status),
    }.into_ipc_response()
}

/// Normalize and strictly validate a remote HTTPS image URL.
///
/// Rejects non-`https://` schemes (including `clipline-img://`, `http://`,
/// `data:`, `blob:`, `file:`), userinfo, fragments, control chars, IP literals,
/// `localhost` / `*.localhost`, and URLs longer than 2048 bytes.
pub(crate) fn normalize_remote_image_url(raw: &str) -> Option<(String, String)> {
    let (origin, cleaned) = parse_https_url_and_origin(raw)?;
    let parsed = reqwest::Url::parse(&cleaned).ok()?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?;
    if !clipline_plugin_protocol::is_valid_host(host) {
        return None;
    }
    let normalized = parsed.as_str().to_string();
    if normalized.len() > clipline_plugin_protocol::MAX_EXTERNAL_URL_LEN {
        return None;
    }
    Some((origin, normalized))
}

/// Producer-scoped cache key: `sha256(scope + "\0" + normalized_url)`.
pub(crate) fn cache_key(scope: &str, normalized_url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(scope.as_bytes());
    hasher.update(b"\0");
    hasher.update(normalized_url.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

pub(crate) fn is_valid_scope(scope: &str) -> bool {
    validate_plugin_id(scope).is_ok()
}

/// Check the normalized request again at each authorization boundary.
fn live_scope_allows_image(req: &ProxyRequest) -> bool {
    let origin = req.origin.as_str();
    match req.scope.as_str() {
        // Data Dragon only publishes the base Q/W/E art. Allow just
        // these specific alternate sprites, never arbitrary community URLs.
        LEAGUE_OF_LEGENDS_ID => {
            const MEGA_ART: &str =
                "https://raw.communitydragon.org/latest/game/assets/characters/gnar/hud/icons2d/";
            const LEE_ART: &str =
                "https://raw.communitydragon.org/latest/game/assets/characters/leesin/hud/icons2d/";
            const AATROX_ART: &str =
                "https://raw.communitydragon.org/latest/game/assets/characters/aatrox/hud/icons2d/";
            origin == LEAGUE_CDN_ORIGIN
                || matches!(
                    req.normalized_url.strip_prefix(AATROX_ART),
                    Some("aatrox_q2.png" | "aatrox_q3.png")
                )
                || matches!(
                    req.normalized_url.strip_prefix(LEE_ART),
                    Some("leesinq2.png" | "leesinw2.png" | "leesine2.png")
                )
                || matches!(
                    req.normalized_url.strip_prefix(MEGA_ART),
                    Some("gnarbig_q.png" | "gnarbig_w.png" | "gnarbig_e.png")
                )
        }
        OSU_ID => origin == OSU_CDN_ORIGIN,
        other => crate::game_plugins::asset_policy(other)
            .is_some_and(|policy| policy.remote_image_origins.contains(origin)),
    }
}

/// Strict single-pass RFC 3986 percent-decoding (never turns raw `+` into space
/// and never double-decodes `%25XX`).
fn percent_decode_strict(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Parse and validate an incoming `clipline-img` custom protocol request.
///
/// Accepts `GET` only on `clipline-img://localhost/img?...` (Wry's reversed
/// form of DOM `http://clipline-img.localhost/img?...`) or
/// `http://clipline-img.localhost/img?...`, with exact path `/img`, bounded
/// query length, and exact non-duplicate params `{scope, mode, url}`.
pub(crate) fn parse_proxy_request(method: &str, uri: &str) -> Result<ProxyRequest, u16> {
    if !method.eq_ignore_ascii_case("GET") {
        return Err(405);
    }
    let parsed = reqwest::Url::parse(uri).map_err(|_| 400u16)?;
    let valid_authority = match parsed.scheme() {
        IMAGE_PROXY_SCHEME => {
            parsed.host_str() == Some("localhost") && parsed.port().is_none()
        }
        "http" => {
            parsed.host_str() == Some("clipline-img.localhost") && parsed.port().is_none()
        }
        _ => false,
    };
    if !valid_authority
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/img"
    {
        return Err(400);
    }

    let query = parsed.query().ok_or(400u16)?;
    if query.is_empty() || query.len() > MAX_PROXY_QUERY_BYTES {
        return Err(400);
    }

    let mut scope: Option<String> = None;
    let mut mode: Option<ProxyMode> = None;
    let mut raw_url: Option<String> = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            return Err(400);
        }
        let (k, v) = pair.split_once('=').ok_or(400u16)?;
        let decoded_v = percent_decode_strict(v).ok_or(400u16)?;
        match k {
            "scope" => {
                if scope.is_some() {
                    return Err(400);
                }
                scope = Some(decoded_v);
            }
            "mode" => {
                if mode.is_some() {
                    return Err(400);
                }
                mode = Some(match decoded_v.as_str() {
                    "cache" => ProxyMode::Cache,
                    "fetch" => ProxyMode::Fetch,
                    _ => return Err(400),
                });
            }
            "url" => {
                if raw_url.is_some() {
                    return Err(400);
                }
                raw_url = Some(decoded_v);
            }
            _ => return Err(400),
        }
    }

    let scope = scope.ok_or(400u16)?;
    let mode = mode.ok_or(400u16)?;
    let raw_url = raw_url.ok_or(400u16)?;
    if !is_valid_scope(&scope) {
        return Err(400);
    }
    let (origin, normalized_url) = normalize_remote_image_url(&raw_url).ok_or(400u16)?;

    Ok(ProxyRequest {
        scope,
        mode,
        origin,
        normalized_url,
    })
}

/// Validate downloaded or cached remote raster bytes using strict header
/// sniffing only (zero full bitmap decode):
/// - Accepts static PNG, static WebP, and baseline/extended/progressive JPEG (`SOF0`/`SOF1`/`SOF2`)
/// - Enforces `<= 2 MiB` and `1..=2048` x `1..=2048`
/// - Rejects SVG, HTML, GIF, animated PNG/WebP, malformed segments, and dimension bombs.
pub(crate) fn validate_remote_raster_bytes(bytes: &[u8]) -> Option<SniffedRemoteRaster> {
    if bytes.is_empty() || bytes.len() > MAX_REMOTE_IMAGE_BYTES {
        return None;
    }
    let (format, width, height) =
        if let Some((w, h)) = crate::plugin_assets::parse_png_dimensions(bytes) {
            (RemoteRasterFormat::Png, w, h)
        } else if let Some((w, h)) = crate::plugin_assets::parse_webp_dimensions(bytes) {
            (RemoteRasterFormat::Webp, w, h)
        } else if let Some((w, h)) = parse_jpeg_dimensions(bytes) {
            (RemoteRasterFormat::Jpeg, w, h)
        } else {
            return None;
        };

    if width == 0
        || height == 0
        || width > MAX_REMOTE_IMAGE_DIMENSION
        || height > MAX_REMOTE_IMAGE_DIMENSION
    {
        return None;
    }

    Some(SniffedRemoteRaster {
        format,
        width,
        height,
    })
}

/// Strict JPEG header parser validating SOI, fill bytes, lengthless markers,
/// APP/COM/DQT/DHT/DRI segment framing, and baseline/extended/progressive
/// `SOF0` (`0xC0`), `SOF1` (`0xC1`), `SOF2` (`0xC2`) dimensions without decoding
/// entropy-coded pixel data.
pub(crate) fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    // Minimal JPEG with SOI + SOF + SOS + EOI is well over 16 bytes.
    if bytes.len() < 16 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }

    let mut pos = 2usize;
    let mut sof_dims: Option<(u32, u32)> = None;

    while pos < bytes.len() {
        if bytes[pos] != 0xFF {
            return None;
        }
        // Skip fill bytes (0xFF repeated).
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;

        match marker {
            // Byte-stuffed 0x00 or duplicate SOI outside scan is malformed.
            0x00 | 0xD8 => return None,
            // Lengthless markers: TEM (0x01) and RST0..=RST7 (0xD0..=0xD7).
            0x01 | 0xD0..=0xD7 => continue,
            // End of image before SOS or Start of Scan: require valid SOF seen!
            0xD9 => return sof_dims,
            0xDA => {
                // Validate SOS header length is in bounds before accepting.
                if pos + 2 > bytes.len() {
                    return None;
                }
                let sos_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                if sos_len < 6 || pos.checked_add(sos_len)? > bytes.len() {
                    return None;
                }
                return sof_dims;
            }
            // Baseline (SOF0), Extended Sequential (SOF1), Progressive (SOF2).
            0xC0..=0xC2 => {
                if pos + 2 > bytes.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                let seg_end = pos.checked_add(seg_len)?;
                if seg_len < 8 || seg_end > bytes.len() {
                    return None;
                }
                let precision = bytes[pos + 2];
                if !matches!(precision, 8 | 12) {
                    return None;
                }
                let height = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
                let width = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
                let components = bytes[pos + 7] as usize;
                if !matches!(components, 1 | 3 | 4) {
                    return None;
                }
                let expected_len = 8usize.checked_add(components.checked_mul(3)?)?;
                if seg_len != expected_len || width == 0 || height == 0 {
                    return None;
                }
                if let Some(prev) = sof_dims {
                    if prev != (width, height) {
                        return None;
                    }
                } else {
                    sof_dims = Some((width, height));
                }
                pos = seg_end;
            }
            // Known safe variable-length metadata/table segments:
            // DHT (0xC4), DAC (0xCC), DQT (0xDB), DNL (0xDC), DRI (0xDD),
            // EXP (0xDF), APP0..=APP15 (0xE0..=0xEF), COM (0xFE).
            0xC4 | 0xCC | 0xDB | 0xDC | 0xDD | 0xDF | 0xE0..=0xEF | 0xFE => {
                if pos + 2 > bytes.len() {
                    return None;
                }
                let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
                let seg_end = pos.checked_add(seg_len)?;
                if seg_len < 2 || seg_end > bytes.len() {
                    return None;
                }
                pos = seg_end;
            }
            // Reject lossless/arithmetic/hierarchical SOF markers and unknown markers.
            _ => return None,
        }
    }

    None
}

#[derive(Debug, Clone)]
struct CacheEntryMeta {
    size_bytes: u64,
    last_access_seq: u64,
}

struct LruIndex {
    entries: HashMap<String, CacheEntryMeta>,
    total_bytes: u64,
    next_seq: u64,
}

impl LruIndex {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
            next_seq: 1,
        }
    }

    fn bump_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    fn record_insert(&mut self, key: String, size_bytes: u64) {
        let seq = self.bump_seq();
        if let Some(prev) = self.entries.insert(
            key,
            CacheEntryMeta {
                size_bytes,
                last_access_seq: seq,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.size_bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(size_bytes);
    }

    fn remove(&mut self, key: &str) {
        if let Some(prev) = self.entries.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.size_bytes);
        }
    }

    fn touch(&mut self, key: &str) -> bool {
        let seq = self.bump_seq();
        if let Some(entry) = self.entries.get_mut(key) {
            entry.last_access_seq = seq;
            true
        } else {
            false
        }
    }

    fn pop_evictions(&mut self, max_bytes: u64, max_entries: usize) -> Vec<String> {
        let mut evicted = Vec::new();
        while self.total_bytes > max_bytes || self.entries.len() > max_entries {
            let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, meta)| meta.last_access_seq)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.remove(&oldest_key);
            evicted.push(oldest_key);
        }
        evicted
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CachedImage {
    pub(crate) bytes: Vec<u8>,
    pub(crate) mime: &'static str,
}

#[derive(Debug)]
enum FetchFailure {
    NegativeCache,
    Transient,
}

type ScopeAuthFn = Arc<dyn Fn(&ProxyRequest) -> bool + Send + Sync>;

#[cfg(test)]
type TestFetchFn = Arc<
    dyn Fn(&str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, u16>> + Send>>
        + Send
        + Sync,
>;

/// Single-file atomic disk LRU image cache + bounded SSRF/DNS-pinned fetcher.
pub(crate) struct ImageProxyCache {
    dir: PathBuf,
    max_bytes: u64,
    max_entries: usize,
    index: Mutex<LruIndex>,
    negative_cache: Mutex<HashMap<String, Instant>>,
    in_flight: Mutex<HashMap<String, watch::Receiver<bool>>>,
    fetch_semaphore: Arc<Semaphore>,
    authorizer: ScopeAuthFn,
    backfill_queued: Mutex<HashSet<String>>,
    #[cfg(test)]
    test_fetcher: Option<TestFetchFn>,
}

struct InFlightGuard<'a> {
    cache: &'a ImageProxyCache,
    key: String,
    tx: watch::Sender<bool>,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut map) = self.cache.in_flight.lock() {
            map.remove(&self.key);
        }
        let _ = self.tx.send(true);
    }
}

fn is_valid_cache_hex_key(stem: &str) -> bool {
    stem.len() == 64 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn ensure_safe_cache_dir(dir: &Path) -> Result<(), String> {
    // Reject symlinks/reparse points on existing ancestors and the target itself.
    for ancestor in dir.ancestors() {
        if ancestor.as_os_str().is_empty() || ancestor.file_name().is_none() {
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(ancestor) {
            if is_link_or_reparse_point(&meta) {
                return Err(format!(
                    "image cache path contains symlink/reparse point: {}",
                    ancestor.display()
                ));
            }
        }
    }
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if is_link_or_reparse_point(&meta) || !meta.is_dir() {
            return Err(format!(
                "image cache root is not a regular directory: {}",
                dir.display()
            ));
        }
    } else {
        fs::create_dir_all(dir)
            .map_err(|e| format!("create image cache directory {}: {e}", dir.display()))?;
    }
    Ok(())
}

fn read_regular_no_reparse_bounded(path: &Path, max_bytes: usize) -> std::io::Result<Vec<u8>> {
    let mut file = crate::windows::open_file_no_reparse(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || is_link_or_reparse_point(&meta) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "cached image exceeds byte cap",
        ));
    }
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "cached image exceeds byte cap",
        ));
    }
    Ok(buf)
}

impl ImageProxyCache {
    pub(crate) fn default_cache_dir() -> PathBuf {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Clipline")
            .join("image-cache")
    }

    pub(crate) fn open_default() -> Arc<Self> {
        let dir = Self::default_cache_dir();
        match Self::open(dir.clone(), MAX_IMAGE_CACHE_BYTES, MAX_IMAGE_CACHE_ENTRIES) {
            Ok(cache) => cache,
            Err(err) => {
                tracing::warn!(event = "image_cache_open_failed", error = %err);
                Arc::new(Self::uninitialized_fallback(dir))
            }
        }
    }

    fn uninitialized_fallback(dir: PathBuf) -> Self {
        Self {
            dir,
            max_bytes: MAX_IMAGE_CACHE_BYTES,
            max_entries: MAX_IMAGE_CACHE_ENTRIES,
            index: Mutex::new(LruIndex::new()),
            negative_cache: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            fetch_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES)),
            authorizer: Arc::new(live_scope_allows_image),
            backfill_queued: Mutex::new(HashSet::new()),
            #[cfg(test)]
            test_fetcher: None,
        }
    }

    pub(crate) fn open(
        dir: PathBuf,
        max_bytes: u64,
        max_entries: usize,
    ) -> Result<Arc<Self>, String> {
        Self::open_with_authorizer(
            dir,
            max_bytes,
            max_entries,
            Arc::new(live_scope_allows_image),
        )
    }

    pub(crate) fn open_with_authorizer(
        dir: PathBuf,
        max_bytes: u64,
        max_entries: usize,
        authorizer: ScopeAuthFn,
    ) -> Result<Arc<Self>, String> {
        ensure_safe_cache_dir(&dir)?;

        let mut scanned: Vec<(String, u64, SystemTime)> = Vec::new();
        if let Ok(read_dir) = fs::read_dir(&dir) {
            for entry in read_dir.flatten() {
                let path = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if is_link_or_reparse_point(&meta) {
                    continue;
                }
                let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if file_name.ends_with(".tmp") {
                    if meta.is_file() {
                        let _ = fs::remove_file(&path);
                    }
                    continue;
                }
                if !meta.is_file() {
                    continue;
                }
                let Some(stem) = file_name.strip_suffix(".img") else {
                    continue;
                };
                if !is_valid_cache_hex_key(stem) {
                    continue;
                }
                if meta.len() == 0 || meta.len() > MAX_REMOTE_IMAGE_BYTES as u64 {
                    let _ = fs::remove_file(&path);
                    continue;
                }
                let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                scanned.push((stem.to_string(), meta.len(), mtime));
            }
        }

        // Order oldest -> newest so startup eviction drops oldest entries first.
        scanned.sort_by_key(|(_, _, mtime)| *mtime);
        let mut lru = LruIndex::new();
        for (key, size_bytes, _) in scanned {
            lru.record_insert(key, size_bytes);
        }
        let evicted = lru.pop_evictions(max_bytes, max_entries);
        for key in evicted {
            let _ = fs::remove_file(dir.join(format!("{key}.img")));
        }

        Ok(Arc::new(Self {
            dir,
            max_bytes,
            max_entries,
            index: Mutex::new(lru),
            negative_cache: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            fetch_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_FETCHES)),
            authorizer,
            backfill_queued: Mutex::new(HashSet::new()),
            #[cfg(test)]
            test_fetcher: None,
        }))
    }

    #[cfg(test)]
    fn with_test_fetcher(
        dir: PathBuf,
        max_bytes: u64,
        max_entries: usize,
        authorizer: ScopeAuthFn,
        fetcher: TestFetchFn,
    ) -> Result<Arc<Self>, String> {
        let base = Self::open_with_authorizer(dir, max_bytes, max_entries, authorizer)?;
        let mut inner = Arc::try_unwrap(base).map_err(|_| "sole owner")?;
        inner.test_fetcher = Some(fetcher);
        Ok(Arc::new(inner))
    }

    fn entry_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.img"))
    }

    /// Pure in-memory scoped cache check (zero disk I/O, zero network I/O).
    /// Used by `scan.rs` / `get_clip_markers` to decide whether an uninstalled
    /// producer's normalized `https://` reference can still render locally.
    pub(crate) fn contains_cached(&self, scope: &str, normalized_url: &str) -> bool {
        self.contains_key(&cache_key(scope, normalized_url))
    }

    fn contains_key(&self, key: &str) -> bool {
        self.index
            .lock()
            .map(|lru| lru.entries.contains_key(key))
            .unwrap_or(false)
    }

    /// Read a scoped disk cache entry without performing any disk metadata
    /// writes or outbound network I/O. Re-sniffs raster headers on read for
    /// integrity and exact MIME type.
    pub(crate) fn read_cached(&self, scope: &str, normalized_url: &str) -> Option<CachedImage> {
        let key = cache_key(scope, normalized_url);
        if !self.contains_key(&key) {
            return None;
        }

        let path = self.entry_path(&key);
        let bytes = match read_regular_no_reparse_bounded(&path, MAX_REMOTE_IMAGE_BYTES) {
            Ok(bytes) => bytes,
            Err(err) => {
                // Eviction racing read (`NotFound`) or unreadable/corrupt file.
                if err.kind() != std::io::ErrorKind::NotFound {
                    let _ = fs::remove_file(&path);
                }
                if let Ok(mut lru) = self.index.lock() {
                    lru.remove(&key);
                }
                return None;
            }
        };

        let Some(sniffed) = validate_remote_raster_bytes(&bytes) else {
            // Corrupt file on disk: drop it and degrade cleanly to miss.
            let _ = fs::remove_file(&path);
            if let Ok(mut lru) = self.index.lock() {
                lru.remove(&key);
            }
            return None;
        };

        // Update only in-memory LRU access sequence (zero disk writes on scroll).
        if let Ok(mut lru) = self.index.lock() {
            lru.touch(&key);
        }

        Some(CachedImage {
            bytes,
            mime: sniffed.format.mime(),
        })
    }

    fn put_cached(&self, key: &str, bytes: &[u8]) -> Result<(), String> {
        ensure_safe_cache_dir(&self.dir)?;
        let tmp_path = self.dir.join(format!("{key}.{}.tmp", uuid::Uuid::new_v4()));
        let write_res = (|| -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)?;
            file.write_all(bytes)?;
            file.flush()?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("write image cache temp file: {err}"));
        }

        let target = self.entry_path(key);
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if is_link_or_reparse_point(&meta) {
                let _ = fs::remove_file(&tmp_path);
                return Err("refusing to overwrite symlink/reparse point in image cache".into());
            }
        }

        if let Err(err) = fs::rename(&tmp_path, &target) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("commit image cache entry: {err}"));
        }

        let evicted = {
            let mut lru = self
                .index
                .lock()
                .map_err(|_| "image cache index lock poisoned".to_string())?;
            lru.record_insert(key.to_string(), bytes.len() as u64);
            lru.pop_evictions(self.max_bytes, self.max_entries)
        };
        for evicted_key in evicted {
            let _ = fs::remove_file(self.entry_path(&evicted_key));
        }
        Ok(())
    }

    fn is_negatively_cached(&self, key: &str) -> bool {
        let Ok(mut map) = self.negative_cache.lock() else {
            return false;
        };
        if let Some(&expires_at) = map.get(key) {
            if Instant::now() < expires_at {
                return true;
            }
            map.remove(key);
        }
        false
    }

    fn record_negative_cache(&self, key: &str) {
        if let Ok(mut map) = self.negative_cache.lock() {
            // Bound negative cache size so hostile URLs cannot grow memory unboundedly.
            if map.len() >= 1024 {
                let now = Instant::now();
                map.retain(|_, exp| *exp > now);
                if map.len() >= 1024 {
                    map.clear();
                }
            }
            map.insert(key.to_string(), Instant::now() + NEGATIVE_CACHE_TTL);
        }
    }

    /// Handle a parsed `clipline-img` request (`mode=cache` or `mode=fetch`).
    pub(crate) async fn handle_request(&self, req: ProxyRequest) -> ProxyHttpResponse {
        match req.mode {
            ProxyMode::Cache => {
                // `mode=cache` serves valid scoped disk entries (including for
                // uninstalled producers) with ZERO outbound network I/O and
                // NEVER waits on an in-flight `mode=fetch`.
                match self.read_cached(&req.scope, &req.normalized_url) {
                    Some(img) => ProxyHttpResponse::ok(img.mime, img.bytes),
                    None => ProxyHttpResponse::error(404),
                }
            }
            ProxyMode::Fetch => self.handle_fetch(&req).await,
        }
    }

    async fn handle_fetch(&self, req: &ProxyRequest) -> ProxyHttpResponse {
        if !(self.authorizer)(req) {
            return ProxyHttpResponse::error(403);
        }
        if let Some(img) = self.read_cached(&req.scope, &req.normalized_url) {
            return ProxyHttpResponse::ok(img.mime, img.bytes);
        }
        let key = cache_key(&req.scope, &req.normalized_url);
        if self.is_negatively_cached(&key) {
            return ProxyHttpResponse::error(404);
        }

        // Single-flight deduplication + bounded pending queue (`MAX_PENDING_FETCHES` = 64).
        // Uses `watch::channel(false)` so followers never miss a leader completion
        // signal between dropping the map lock and awaiting completion.
        enum FlightRole {
            Leader(watch::Sender<bool>),
            Follower(watch::Receiver<bool>),
        }
        let role = {
            let Ok(mut flights) = self.in_flight.lock() else {
                return ProxyHttpResponse::error(503);
            };
            if let Some(existing_rx) = flights.get(&key) {
                FlightRole::Follower(existing_rx.clone())
            } else {
                if flights.len() >= MAX_PENDING_FETCHES {
                    return ProxyHttpResponse::error(503);
                }
                let (tx, rx) = watch::channel(false);
                flights.insert(key.clone(), rx);
                FlightRole::Leader(tx)
            }
        };

        let leader_tx = match role {
            FlightRole::Follower(mut rx) => {
                let _ = rx.wait_for(|&done| done).await;
                if !(self.authorizer)(req) {
                    return ProxyHttpResponse::error(403);
                }
                return match self.read_cached(&req.scope, &req.normalized_url) {
                    Some(img) => ProxyHttpResponse::ok(img.mime, img.bytes),
                    None => ProxyHttpResponse::error(404),
                };
            }
            FlightRole::Leader(tx) => tx,
        };

        let _guard = InFlightGuard {
            cache: self,
            key: key.clone(),
            tx: leader_tx,
        };

        let Ok(_permit) = self.fetch_semaphore.acquire().await else {
            return ProxyHttpResponse::error(503);
        };

        // Re-check revocation and cache right before hitting the network.
        if !(self.authorizer)(req) {
            return ProxyHttpResponse::error(403);
        }
        if let Some(img) = self.read_cached(&req.scope, &req.normalized_url) {
            return ProxyHttpResponse::ok(img.mime, img.bytes);
        }

        let downloaded = match self.fetch_remote_bytes(&req.normalized_url).await {
            Ok(bytes) => bytes,
            Err(FetchFailure::NegativeCache) => {
                self.record_negative_cache(&key);
                return ProxyHttpResponse::error(404);
            }
            Err(FetchFailure::Transient) => {
                return ProxyHttpResponse::error(404);
            }
        };

        let Some(sniffed) = validate_remote_raster_bytes(&downloaded) else {
            self.record_negative_cache(&key);
            return ProxyHttpResponse::error(404);
        };

        // In-flight revocation check: if the producer was unloaded or its
        // allowlist narrowed mid-fetch, refuse to cache or serve!
        if !(self.authorizer)(req) {
            return ProxyHttpResponse::error(403);
        }

        if let Err(err) = self.put_cached(&key, &downloaded) {
            tracing::warn!(event = "image_cache_store_failed", error = %err);
        }

        ProxyHttpResponse::ok(sniffed.format.mime(), downloaded)
    }

    async fn fetch_remote_bytes(&self, normalized_url: &str) -> Result<Vec<u8>, FetchFailure> {
        #[cfg(test)]
        if let Some(fetcher) = self.test_fetcher.as_ref() {
            return match fetcher(normalized_url).await {
                Ok(bytes) => Ok(bytes),
                Err(404 | 410 | 400 | 403 | 422) => Err(FetchFailure::NegativeCache),
                Err(_) => Err(FetchFailure::Transient),
            };
        }

        let url = reqwest::Url::parse(normalized_url).map_err(|_| FetchFailure::NegativeCache)?;
        let host = url.host_str().ok_or(FetchFailure::NegativeCache)?;
        let port = url.port_or_known_default().unwrap_or(443);

        // Resolve DNS and verify EVERY returned address is a public IP (blocks
        // loopback, private, link-local, IPv4-mapped IPv6, and mixed answers).
        let addrs: Vec<std::net::SocketAddr> =
            tokio::time::timeout(DNS_LOOKUP_TIMEOUT, tokio::net::lookup_host((host, port)))
                .await
                .map_err(|_| FetchFailure::Transient)?
                .map_err(|_| FetchFailure::Transient)?
                .collect();
        if addrs.is_empty()
            || addrs
                .iter()
                .any(|addr| !crate::cloud_upload::public_object_address(addr.ip()))
        {
            return Err(FetchFailure::NegativeCache);
        }

        // Dedicated unauthenticated client: no proxies, no redirects, no cookies,
        // no Referer, DNS pinned to the validated public addresses, 10s total timeout.
        let client = reqwest::Client::builder()
            .connect_timeout(DNS_LOOKUP_TIMEOUT)
            .timeout(FETCH_TOTAL_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .referer(false)
            .resolve_to_addrs(host, &addrs)
            .build()
            .map_err(|_| FetchFailure::Transient)?;

        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|_| FetchFailure::Transient)?;

        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::GONE
            || status == reqwest::StatusCode::BAD_REQUEST
            || status == reqwest::StatusCode::FORBIDDEN
        {
            return Err(FetchFailure::NegativeCache);
        }
        if !status.is_success() {
            return Err(FetchFailure::Transient);
        }

        crate::bounded_http::response_bytes_limited(resp, MAX_REMOTE_IMAGE_BYTES, "image proxy")
            .await
            .map_err(|_| FetchFailure::NegativeCache)
    }

    /// Prefetch a batch of `(scope, url)` pairs in the background, returning
    /// the number of newly cached images.
    pub(crate) async fn prefetch_pairs(&self, pairs: Vec<(String, String)>) -> usize {
        let mut newly_cached = 0usize;
        let mut seen = HashSet::new();
        for (scope, raw_url) in pairs {
            if !is_valid_scope(&scope) {
                continue;
            }
            let Some((origin, normalized_url)) = normalize_remote_image_url(&raw_url) else {
                continue;
            };
            let key = cache_key(&scope, &normalized_url);
            if !seen.insert(key.clone()) {
                continue;
            }
            if self.contains_cached(&scope, &normalized_url) {
                continue;
            }
            let resp = self
                .handle_request(ProxyRequest {
                    scope,
                    mode: ProxyMode::Fetch,
                    origin,
                    normalized_url,
                })
                .await;
            if resp.status == 200 {
                newly_cached += 1;
            }
        }
        newly_cached
    }

    /// Deduplicate and filter uncached `(scope, url)` pairs for background
    /// library gallery backfill so repeated `list_clips` calls do not re-queue
    /// the same URLs concurrently.
    pub(crate) fn claim_backfill_pairs(&self, candidates: Vec<(String, String)>) -> Vec<(String, String)> {
        let mut claimed = Vec::new();
        let Ok(mut queued) = self.backfill_queued.lock() else {
            return claimed;
        };
        for (scope, raw_url) in candidates {
            if claimed.len() >= MAX_BACKFILL_URLS_PER_SCAN {
                break;
            }
            if !is_valid_scope(&scope) {
                continue;
            }
            let Some((_, normalized_url)) = normalize_remote_image_url(&raw_url) else {
                continue;
            };
            let key = cache_key(&scope, &normalized_url);
            if self.contains_key(&key) || self.is_negatively_cached(&key) || !queued.insert(key) {
                continue;
            }
            claimed.push((scope, normalized_url));
        }
        claimed
    }

    pub(crate) fn release_backfill_pairs(&self, pairs: &[(String, String)]) {
        if let Ok(mut queued) = self.backfill_queued.lock() {
            for (scope, url) in pairs {
                queued.remove(&cache_key(scope, url));
            }
        }
    }
}

/// Spawn non-blocking background prefetch for a clip's remote images and emit
/// `image-cache-updated` if at least one new image was cached.
pub(crate) fn spawn_prefetch_for_markers(
    app: crate::ipc::AppHandle,
    cache: Arc<ImageProxyCache>,
    markers: &ClipMarkers,
) {
    let urls = collect_clip_remote_image_urls(markers);
    if urls.is_empty() {
        return;
    }
    crate::ipc::async_runtime::spawn(async move {
        let cached = cache.prefetch_pairs(urls).await;
        if cached > 0 {
            #[cfg(feature = "tauri-shell")]
            use tauri::Emitter as _;
            let _ = app.emit(IMAGE_CACHE_UPDATED_EVENT, cached);
        }
    });
}

/// Collect per-clip bounded, deduplicated `(scope, normalized_url)` pairs for a
/// batch of completed osu! enrichment clips (applying `MAX_PREFETCH_URLS_PER_CLIP`
/// per clip rather than truncating across the whole enrichment pass).
pub(crate) fn collect_remote_image_urls_for_enriched_osu_clips(
    per_clip_plays: &[Vec<clipline_events::ClipPlay>],
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for plays in per_clip_plays {
        let synthetic = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 0.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: plays.clone(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: None,
        };
        for (scope, url) in collect_clip_remote_image_urls(&synthetic) {
            if seen.insert(cache_key(&scope, &url)) {
                out.push((scope, url));
            }
        }
    }
    out
}

/// Spawn non-blocking background prefetch for completed osu! enrichment clips.
pub(crate) fn spawn_prefetch_for_enriched_osu_clips(
    app: crate::ipc::AppHandle,
    cache: Arc<ImageProxyCache>,
    per_clip_plays: Vec<Vec<clipline_events::ClipPlay>>,
) {
    let urls = collect_remote_image_urls_for_enriched_osu_clips(&per_clip_plays);
    if urls.is_empty() {
        return;
    }
    crate::ipc::async_runtime::spawn(async move {
        let cached = cache.prefetch_pairs(urls).await;
        if cached > 0 {
            #[cfg(feature = "tauri-shell")]
            use tauri::Emitter as _;
            let _ = app.emit(IMAGE_CACHE_UPDATED_EVENT, cached);
        }
    });
}

/// Spawn non-blocking low-priority gallery backfill after library scan,
/// emitting a single debounced `image-cache-updated` event when newly cached
/// artwork arrives.
pub(crate) fn spawn_gallery_backfill(
    app: crate::ipc::AppHandle,
    cache: Arc<ImageProxyCache>,
    candidates: Vec<(String, String)>,
) {
    let claimed = cache.claim_backfill_pairs(candidates);
    if claimed.is_empty() {
        return;
    }
    crate::ipc::async_runtime::spawn(async move {
        let mut total_cached = 0usize;
        let mut since_emit = 0usize;
        let mut last_emit = Instant::now();
        for (scope, url) in &claimed {
            if let Some((origin, normalized_url)) = normalize_remote_image_url(url) {
                let resp = cache
                    .handle_request(ProxyRequest {
                        scope: scope.clone(),
                        mode: ProxyMode::Fetch,
                        origin,
                        normalized_url,
                    })
                    .await;
                if resp.status == 200 {
                    total_cached += 1;
                    since_emit += 1;
                    if since_emit >= 6 || last_emit.elapsed() >= Duration::from_millis(400) {
                        #[cfg(feature = "tauri-shell")]
                        use tauri::Emitter as _;
                        let _ = app.emit(IMAGE_CACHE_UPDATED_EVENT, since_emit);
                        since_emit = 0;
                        last_emit = Instant::now();
                    }
                }
            }
        }
        cache.release_backfill_pairs(&claimed);
        if since_emit > 0 || (total_cached > 0 && since_emit > 0) {
            #[cfg(feature = "tauri-shell")]
            use tauri::Emitter as _;
            let _ = app.emit(IMAGE_CACHE_UPDATED_EVENT, since_emit);
        }
    });
}

// --- Rust <-> JS remote image URL collector (byte-identical to player-core.js) ---

fn data_dragon_lookup_key(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

fn data_dragon_champion_key(value: &str, aliases: &HashMap<String, String>) -> String {
    let raw = value.trim();
    if raw.is_empty() {
        return String::new();
    }
    let lookup = data_dragon_lookup_key(raw);
    if let Some(resolved) = aliases.get(&lookup) {
        if !resolved.is_empty() && resolved.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return resolved.clone();
        }
    }
    let mut out = String::new();
    let mut in_word = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if !in_word {
                out.push(ch.to_ascii_uppercase());
                in_word = true;
            } else {
                out.push(ch);
            }
        } else {
            in_word = false;
        }
    }
    out
}

fn summoner_spell_asset_key(name: &str, asset_key: Option<&str>) -> String {
    let key = asset_key.unwrap_or("").trim();
    if key.starts_with("SummonerFlash") {
        return "SummonerFlash".to_string();
    }
    let lookup = data_dragon_lookup_key(name);
    if matches!(
        lookup.as_str(),
        "flash" | "hexflash" | "hextechflashtraption"
    ) {
        return "SummonerFlash".to_string();
    }
    key.to_string()
}

struct LeagueDataDragonConfig {
    version: String,
    champion_aliases: HashMap<String, String>,
    max_items: usize,
}

fn current_league_data_dragon_config() -> Option<LeagueDataDragonConfig> {
    let reg = crate::game_plugins::registry();
    let profile = reg
        .profiles()
        .iter()
        .find(|p| p.id() == LEAGUE_OF_LEGENDS_ID)?;
    let presentation = profile.manifest.presentation.as_ref()?;
    let version = presentation.data_dragon.as_ref()?.version.trim().to_string();
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() != 3
        || !parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }

    let mut aliases = HashMap::new();
    let mut max_items = 7usize;

    let collect_aliases = |val: &serde_json::Value, out: &mut HashMap<String, String>| {
        if let Some(obj) = val.get("asset_aliases").and_then(|v| v.as_object()) {
            for (alias, target) in obj {
                if let Some(t) = target.as_str().map(str::trim) {
                    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        out.insert(data_dragon_lookup_key(alias), t.to_string());
                    }
                }
            }
        }
    };

    if let Some(card_icon) = presentation
        .gallery
        .as_ref()
        .and_then(|g| g.card.as_ref())
        .and_then(|c| c.icon.as_ref())
    {
        collect_aliases(card_icon, &mut aliases);
    }
    if let Some(panel) = presentation.metadata_panel.as_ref() {
        for field in &panel.fields {
            collect_aliases(field, &mut aliases);
            if field.get("type").and_then(|v| v.as_str()) == Some("item_build") {
                if let Some(limit) = field.get("max_items").and_then(|v| v.as_u64()) {
                    if limit > 0 {
                        max_items = limit as usize;
                    }
                }
            }
        }
    }

    Some(LeagueDataDragonConfig {
        version,
        champion_aliases: aliases,
        max_items,
    })
}

/// Collect bounded, deduplicated `(scope, normalized_url)` pairs for a clip's
/// gallery card + Review artwork (League Data Dragon, osu! covers, and plugin
/// `remote_image_origins`), capped at `MAX_PREFETCH_URLS_PER_CLIP` (32).
pub(crate) fn collect_clip_remote_image_urls(markers: &ClipMarkers) -> Vec<(String, String)> {
    collect_clip_remote_image_urls_with_registry(markers, &crate::game_plugins::registry())
}

fn collect_clip_remote_image_urls_with_registry(
    markers: &ClipMarkers,
    registry: &crate::game_plugins::GameRegistry,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    let mut push = |scope: &str, raw_url: &str| {
        if out.len() >= MAX_PREFETCH_URLS_PER_CLIP {
            return;
        }
        let Some((_, normalized)) = normalize_remote_image_url(raw_url) else {
            return;
        };
        let key = cache_key(scope, &normalized);
        if seen.insert(key) {
            out.push((scope.to_string(), normalized));
        }
    };

    // 1. League of Legends Data Dragon artwork (champion square, spells, items, participants).
    if let (Some(summary), Some(dd)) = (
        markers.player_summary.as_ref(),
        current_league_data_dragon_config(),
    ) {
        let champ_key = data_dragon_champion_key(&summary.champion_name, &dd.champion_aliases);
        if !champ_key.is_empty() && champ_key.bytes().all(|b| b.is_ascii_alphanumeric()) {
            push(
                LEAGUE_OF_LEGENDS_ID,
                &format!(
                    "{LEAGUE_CDN_ORIGIN}/cdn/{}/img/champion/{champ_key}.png",
                    dd.version
                ),
            );
        }
        for spell in summary.summoner_spells.iter().take(8) {
            let key = summoner_spell_asset_key(&spell.name, Some(spell.asset_key.as_str()));
            if key.starts_with("Summoner")
                && key.len() > "Summoner".len()
                && key.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                push(
                    LEAGUE_OF_LEGENDS_ID,
                    &format!("{LEAGUE_CDN_ORIGIN}/cdn/{}/img/spell/{key}.png", dd.version),
                );
            }
        }
        for item in summary.items.iter().take(dd.max_items) {
            if item.id > 0 {
                push(
                    LEAGUE_OF_LEGENDS_ID,
                    &format!(
                        "{LEAGUE_CDN_ORIGIN}/cdn/{}/img/item/{}.png",
                        dd.version, item.id
                    ),
                );
            }
        }
        for participant in &summary.participants {
            let p_key =
                data_dragon_champion_key(&participant.champion_name, &dd.champion_aliases);
            if !p_key.is_empty() && p_key.bytes().all(|b| b.is_ascii_alphanumeric()) {
                push(
                    LEAGUE_OF_LEGENDS_ID,
                    &format!(
                        "{LEAGUE_CDN_ORIGIN}/cdn/{}/img/champion/{p_key}.png",
                        dd.version
                    ),
                );
            }
        }
    }

    // 2. osu! beatmapset cover art (explicit https://assets.ppy.sh or generated list.jpg).
    for play in &markers.plays {
        if let Some(explicit) = play.cover_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((origin, normalized)) = normalize_remote_image_url(explicit) {
                if origin == OSU_CDN_ORIGIN {
                    push(OSU_ID, &normalized);
                }
            }
        } else if let Some(beatmapset_id) = play.beatmapset_id.filter(|&id| id > 0) {
            push(
                OSU_ID,
                &format!("{OSU_CDN_ORIGIN}/beatmaps/{beatmapset_id}/covers/list.jpg"),
            );
        }
    }

    // 3. Plugin data v1 remote image URLs allowed by that producer's live policy.
    if let ParsedPluginData::V1(v1) = clipline_events::parse_plugin_data(markers.plugin_data.as_deref()) {
        if let Some(policy) = registry.asset_policy(&v1.producer_id) {
            let mut push_plugin_ref = |raw_opt: Option<&str>| {
                if let Some(raw) = raw_opt {
                    if let Some(valid) = policy.validate_remote_image_url(raw) {
                        push(&v1.producer_id, &valid);
                    }
                }
            };
            if let Some(card) = v1.card.as_ref() {
                push_plugin_ref(card.icon_ref.as_deref());
            }
            for kind in v1.kinds.values() {
                push_plugin_ref(kind.icon_ref.as_deref());
            }
            for interval in &v1.intervals {
                push_plugin_ref(interval.image_ref.as_deref());
            }
            for group in &v1.metadata_groups {
                match group {
                    MetadataGroup::Portrait { image_ref, .. } => {
                        push_plugin_ref(image_ref.as_deref());
                    }
                    MetadataGroup::IconStrip { items, .. } => {
                        for item in items {
                            push_plugin_ref(item.icon_ref.as_deref());
                        }
                    }
                    MetadataGroup::Stats { .. } | MetadataGroup::KeyValues { .. } => {}
                }
            }
            for image_ref in v1.images.values() {
                push_plugin_ref(Some(image_ref));
            }
        }
    }

    out
}

/// Collect ONLY gallery-card remote image URLs for cold-cache library backfill
/// (champion square for League, first play cover for osu!, card icon_ref for plugins).
fn collect_gallery_card_remote_image_url(
    markers: &ClipMarkers,
    config: &std::cell::OnceCell<Option<LeagueDataDragonConfig>>,
) -> Option<(String, String)> {
    if let Some((summary, dd)) = markers.player_summary.as_ref().and_then(|summary| {
        Some((summary, config.get_or_init(current_league_data_dragon_config).as_ref()?))
    }) {
        let champ_key = data_dragon_champion_key(&summary.champion_name, &dd.champion_aliases);
        if !champ_key.is_empty() && champ_key.bytes().all(|b| b.is_ascii_alphanumeric()) {
            let url = format!(
                "{LEAGUE_CDN_ORIGIN}/cdn/{}/img/champion/{champ_key}.png",
                dd.version
            );
            return normalize_remote_image_url(&url)
                .map(|(_, norm)| (LEAGUE_OF_LEGENDS_ID.to_string(), norm));
        }
    }
    if let Some(play) = markers.plays.first() {
        if let Some(explicit) = play.cover_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((origin, norm)) = normalize_remote_image_url(explicit) {
                if origin == OSU_CDN_ORIGIN {
                    return Some((OSU_ID.to_string(), norm));
                }
            }
        } else if let Some(beatmapset_id) = play.beatmapset_id.filter(|&id| id > 0) {
            let url = format!("{OSU_CDN_ORIGIN}/beatmaps/{beatmapset_id}/covers/list.jpg");
            return normalize_remote_image_url(&url).map(|(_, norm)| (OSU_ID.to_string(), norm));
        }
    }
    if let ParsedPluginData::V1(v1) =
        clipline_events::parse_plugin_data(markers.plugin_data.as_deref())
    {
        if let (Some(card), Some(policy)) = (
            v1.card.as_ref(),
            crate::game_plugins::asset_policy(&v1.producer_id),
        ) {
            if let Some(raw) = card.icon_ref.as_deref() {
                if let Some(valid) = policy.validate_remote_image_url(raw) {
                    return Some((v1.producer_id, valid));
                }
            }
        }
    }
    None
}

/// Extract a manifest-declared `gallery.card.icon` asset URL (`src` or `url`),
/// mirroring `PlayerCore.galleryCardIcon` (`type === "asset"`).
pub(crate) fn manifest_gallery_card_asset_url(presentation: &serde_json::Value) -> Option<&str> {
    let icon = presentation.pointer("/gallery/card/icon")?.as_object()?;
    if icon.get("type").and_then(serde_json::Value::as_str).map(str::trim) != Some("asset") {
        return None;
    }
    icon.get("src")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            icon.get("url")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
}

/// Collect bounded gallery backfill `(scope, normalized_url)` pairs across
/// scanned clips, including manifest-declared remote `gallery.card.icon` assets.
pub(crate) fn collect_gallery_backfill_urls_for_clips(
    clips: &[crate::library::ClipInfo],
    catalog: &[crate::game_plugins::GamePluginInfo],
) -> Vec<(String, String)> {
    let presentations: HashMap<&str, &serde_json::Value> = catalog
        .iter()
        .filter_map(|plugin| {
            plugin
                .presentation
                .as_ref()
                .map(|pres| (plugin.id.as_str(), pres))
        })
        .collect();
    let config = std::cell::OnceCell::new();
    let mut backfill_candidates = Vec::new();
    for clip in clips {
        if let Some(markers) = clip.markers.as_ref() {
            if let Some(pair) = collect_gallery_card_remote_image_url(markers, &config) {
                backfill_candidates.push(pair);
            }
        }
        if let Some(summary) = clip.plugin_summary.as_ref() {
            if let Some(icon) = summary
                .card
                .as_ref()
                .and_then(|c| c.icon_ref.as_deref())
                .filter(|s| s.starts_with("https://"))
            {
                backfill_candidates.push((summary.producer_id.clone(), icon.to_string()));
            }
        }
        let producer_id = clip
            .plugin_summary
            .as_ref()
            .map(|s| s.producer_id.as_str())
            .or_else(|| clip.game.as_ref().map(|g| g.id.as_str()));
        if let Some(scope) = producer_id {
            if let Some(pres) = presentations.get(scope) {
                if let Some(raw_url) = manifest_gallery_card_asset_url(pres) {
                    if let Some((_, norm)) = normalize_remote_image_url(raw_url) {
                        backfill_candidates.push((scope.to_string(), norm));
                    }
                }
            }
        }
    }
    backfill_candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&[0u8; 4]); // CRC placeholder (header sniffer checks framing)
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"IEND");
        out.extend_from_slice(&[0u8; 4]);
        out
    }

    fn minimal_jpeg(width: u16, height: u16, sof_marker: u8) -> Vec<u8> {
        let mut out = Vec::new();
        // SOI
        out.extend_from_slice(&[0xFF, 0xD8]);
        // APP0 JFIF segment (length = 16)
        out.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        out.extend_from_slice(&[0u8; 14]);
        // Fill bytes + SOF0/SOF1/SOF2 (3 components -> length = 8 + 3*3 = 17)
        out.extend_from_slice(&[0xFF, 0xFF, sof_marker, 0x00, 0x11, 8]);
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.push(3);
        out.extend_from_slice(&[1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]);
        // SOS (length = 12) + dummy scan byte + EOI
        out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x0C]);
        out.extend_from_slice(&[0u8; 10]);
        out.extend_from_slice(&[0x00, 0xFF, 0xD9]);
        out
    }

    #[test]
    fn remote_raster_sniffer_accepts_valid_png_jpeg_webp_and_rejects_bombs_and_spoofs() {
        let png = minimal_png(64, 64);
        assert_eq!(
            validate_remote_raster_bytes(&png),
            Some(SniffedRemoteRaster {
                format: RemoteRasterFormat::Png,
                width: 64,
                height: 64,
            })
        );

        let jpg_baseline = minimal_jpeg(320, 180, 0xC0);
        assert_eq!(
            validate_remote_raster_bytes(&jpg_baseline),
            Some(SniffedRemoteRaster {
                format: RemoteRasterFormat::Jpeg,
                width: 320,
                height: 180,
            })
        );

        let jpg_progressive = minimal_jpeg(2048, 2048, 0xC2);
        assert_eq!(
            validate_remote_raster_bytes(&jpg_progressive),
            Some(SniffedRemoteRaster {
                format: RemoteRasterFormat::Jpeg,
                width: 2048,
                height: 2048,
            })
        );

        // Reject dimension bomb (2049x2048 and 65535x65535).
        assert!(validate_remote_raster_bytes(&minimal_jpeg(2049, 2048, 0xC0)).is_none());
        assert!(validate_remote_raster_bytes(&minimal_jpeg(65535, 65535, 0xC0)).is_none());
        assert!(validate_remote_raster_bytes(&minimal_png(2049, 100)).is_none());

        // Reject lossless SOF3 JPEG, truncated JPEG, SVG, HTML, GIF, oversized body.
        assert!(validate_remote_raster_bytes(&minimal_jpeg(64, 64, 0xC3)).is_none());
        assert!(validate_remote_raster_bytes(&jpg_baseline[..10]).is_none());
        assert!(validate_remote_raster_bytes(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>").is_none());
        assert!(validate_remote_raster_bytes(b"<html><body>not an image</body></html>").is_none());
        assert!(validate_remote_raster_bytes(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;").is_none());
        let mut oversized = minimal_png(64, 64);
        oversized.resize(MAX_REMOTE_IMAGE_BYTES + 1, 0);
        assert!(validate_remote_raster_bytes(&oversized).is_none());
    }

    #[test]
    fn alternate_combo_art_is_strictly_scoped_to_league_icons() {
        let ok = |scope: &str, tail: &str| {
            let (origin, normalized_url) = normalize_remote_image_url(&format!("https://raw.communitydragon.org/latest/game/assets/characters/{tail}")).unwrap();
            live_scope_allows_image(&ProxyRequest { scope: scope.into(), mode: ProxyMode::Fetch, origin, normalized_url })
        };
        for tail in ["leesin/hud/icons2d/leesinq2.png", "leesin/hud/icons2d/leesinw2.png", "leesin/hud/icons2d/leesine2.png",
                     "gnar/hud/icons2d/gnarbig_q.png", "gnar/hud/icons2d/gnarbig_w.png", "gnar/hud/icons2d/gnarbig_e.png",
                     "aatrox/hud/icons2d/aatrox_q2.png", "aatrox/hud/icons2d/aatrox_q3.png"] {
            assert!(ok(LEAGUE_OF_LEGENDS_ID, tail) && !ok(OSU_ID, tail));
        }
        for bad in ["aatrox/hud/icons2d/aatrox_q.png", "leesin/hud/icons2d/leesinq1.png", "leesin/hud/icons2d/leesine2.png?a", "gnar/hud/icons2d/gnarbig_r.png", "gnar/hud/icons2d/other/gnarbig_e.png"] {
            assert!(!ok(LEAGUE_OF_LEGENDS_ID, bad));
        }
    }

    #[test]
    fn request_parser_and_response_headers_enforce_exact_protocol_and_cors_contract() {
        // Wry reverses `http://clipline-img.localhost/img?...` to `clipline-img://localhost/img?...`.
        let req = parse_proxy_request(
            "GET",
            "clipline-img://localhost/img?scope=league_of_legends&mode=cache&url=https%3A%2F%2Fddragon.leagueoflegends.com%2Fcdn%2F16.13.1%2Fimg%2Fchampion%2FAhri.png%3Fv%3D1%2B2%26x%3D%2520",
        )
        .expect("valid request");
        assert_eq!(req.scope, "league_of_legends");
        assert_eq!(req.mode, ProxyMode::Cache);
        assert_eq!(req.origin, LEAGUE_CDN_ORIGIN);
        assert_eq!(
            req.normalized_url,
            "https://ddragon.leagueoflegends.com/cdn/16.13.1/img/champion/Ahri.png?v=1+2&x=%20"
        );

        // Reject non-GET, wrong host/path, duplicate/unknown params, proxy-in-proxy URL, loopback/IP.
        assert_eq!(parse_proxy_request("POST", "clipline-img://localhost/img?scope=osu&mode=cache&url=https%3A%2F%2Fassets.ppy.sh%2Fa.jpg"), Err(405));
        assert_eq!(parse_proxy_request("GET", "clipline-img://evil.localhost/img?scope=osu&mode=cache&url=https%3A%2F%2Fassets.ppy.sh%2Fa.jpg"), Err(400));
        assert_eq!(parse_proxy_request("GET", "clipline-img://localhost/other?scope=osu&mode=cache&url=https%3A%2F%2Fassets.ppy.sh%2Fa.jpg"), Err(400));
        assert_eq!(parse_proxy_request("GET", "clipline-img://localhost/img?scope=osu&mode=cache&mode=fetch&url=https%3A%2F%2Fassets.ppy.sh%2Fa.jpg"), Err(400));
        assert_eq!(parse_proxy_request("GET", "clipline-img://localhost/img?scope=osu&mode=cache&extra=1&url=https%3A%2F%2Fassets.ppy.sh%2Fa.jpg"), Err(400));
        assert_eq!(parse_proxy_request("GET", "clipline-img://localhost/img?scope=osu&mode=fetch&url=http%3A%2F%2Fclipline-img.localhost%2Fimg"), Err(400));
        assert_eq!(parse_proxy_request("GET", "clipline-img://localhost/img?scope=osu&mode=fetch&url=https%3A%2F%2F127.0.0.1%2Fa.png"), Err(400));

        #[cfg(feature = "tauri-shell")]
        {
            // Verify exact headers on 200 and error responses (unconditional ACAO, NO Vary: Origin!).
            let ok_resp = ProxyHttpResponse::ok("image/png", vec![1, 2, 3]).into_tauri_http_response();
            assert_eq!(ok_resp.status().as_u16(), 200);
            assert_eq!(ok_resp.headers().get("Content-Type").unwrap(), "image/png");
            assert_eq!(ok_resp.headers().get("Cache-Control").unwrap(), "private, max-age=86400");
            assert_eq!(ok_resp.headers().get("X-Content-Type-Options").unwrap(), "nosniff");
            assert_eq!(ok_resp.headers().get("Access-Control-Allow-Origin").unwrap(), "http://tauri.localhost");
            assert!(ok_resp.headers().get("Vary").is_none(), "must NOT send Vary: Origin");

            let err_resp = ProxyHttpResponse::error(404).into_tauri_http_response();
            assert_eq!(err_resp.status().as_u16(), 404);
            assert_eq!(err_resp.headers().get("Cache-Control").unwrap(), "no-store");
            assert_eq!(err_resp.headers().get("X-Content-Type-Options").unwrap(), "nosniff");
            assert_eq!(err_resp.headers().get("Access-Control-Allow-Origin").unwrap(), "http://tauri.localhost");
            assert!(err_resp.headers().get("Vary").is_none());
        }
        #[cfg(not(feature = "tauri-shell"))]
        {
            let ok = ProxyHttpResponse::ok("image/png", vec![1, 2, 3]).into_ipc_response();
            assert_eq!(ok["status"], 200);
            assert_eq!(ok["contentType"], "image/png");
            assert_eq!(ok["cacheControl"], "private, max-age=86400");
            assert_eq!(ok["body"], "AQID");
            let missing = ProxyHttpResponse::error(404).into_ipc_response();
            assert_eq!(missing["status"], 404);
            assert_eq!(missing["cacheControl"], "no-store");
        }
    }

    #[tokio::test]
    async fn scoped_cache_isolates_producers_evicts_lru_and_enforces_mode_cache_vs_fetch_and_revocation() {
        let dir = clipline_test_utils::TestDir::new("clipline-img-proxy", "scoped-lru");
        // Leave a stale .tmp file to verify startup cleanup.
        fs::write(dir.path().join("stale.tmp"), b"junk").unwrap();

        let allowed = Arc::new(AtomicBool::new(true));
        let allowed_auth = Arc::clone(&allowed);
        let fetch_count = Arc::new(AtomicUsize::new(0));
        let fetch_count_cb = Arc::clone(&fetch_count);
        let png_bytes = Arc::new(minimal_png(32, 32));
        let png_cb = Arc::clone(&png_bytes);
        let gate = Arc::new(Notify::new());
        let gate_cb = Arc::clone(&gate);
        let started_fetch = Arc::new(Notify::new());
        let started_cb = Arc::clone(&started_fetch);

        let cache = ImageProxyCache::with_test_fetcher(
            dir.path().to_path_buf(),
            // Tight byte cap for testing LRU eviction (holds 2 minimal PNGs, evicts on 3rd).
            (png_bytes.len() as u64) * 2 + 4,
            10,
            Arc::new(move |req| {
                let scope = req.scope.as_str();
                let origin = req.origin.as_str();
                if !allowed_auth.load(Ordering::Acquire) {
                    return false;
                }
                match scope {
                    "league_of_legends" => origin == LEAGUE_CDN_ORIGIN,
                    "my_plugin" => origin == "https://cdn.example.com",
                    _ => false,
                }
            }),
            Arc::new(move |url| {
                let count = Arc::clone(&fetch_count_cb);
                let png = Arc::clone(&png_cb);
                let gate = Arc::clone(&gate_cb);
                let started = Arc::clone(&started_cb);
                let url = url.to_string();
                Box::pin(async move {
                    count.fetch_add(1, Ordering::SeqCst);
                    if url.contains("slow-revoke") || url.contains("inflight-cache-race") {
                        started.notify_waiters();
                        gate.notified().await;
                    }
                    if url.contains("missing-404") {
                        return Err(404);
                    }
                    Ok((*png).clone())
                })
            }),
        )
        .unwrap();

        assert!(!dir.path().join("stale.tmp").exists(), "startup must sweep leftover .tmp files");

        // 1. Cross-scope denial: cs2 cannot fetch League CDN URL.
        let denied = cache
            .handle_request(ProxyRequest {
                scope: "cs2".into(),
                mode: ProxyMode::Fetch,
                origin: LEAGUE_CDN_ORIGIN.into(),
                normalized_url: format!("{LEAGUE_CDN_ORIGIN}/cdn/16.13.1/img/champion/Ahri.png"),
            })
            .await;
        assert_eq!(denied.status, 403);
        assert_eq!(fetch_count.load(Ordering::SeqCst), 0);

        // 2. mode=cache returns 404 immediately even while a mode=fetch for the SAME URL is in flight!
        let race_url = "https://cdn.example.com/inflight-cache-race.png".to_string();
        let cache_for_fetch = Arc::clone(&cache);
        let race_url_clone = race_url.clone();
        let fetch_task = tokio::spawn(async move {
            cache_for_fetch
                .handle_request(ProxyRequest {
                    scope: "my_plugin".into(),
                    mode: ProxyMode::Fetch,
                    origin: "https://cdn.example.com".into(),
                    normalized_url: race_url_clone,
                })
                .await
        });
        started_fetch.notified().await;

        let cache_miss = cache
            .handle_request(ProxyRequest {
                scope: "my_plugin".into(),
                mode: ProxyMode::Cache,
                origin: "https://cdn.example.com".into(),
                normalized_url: race_url.clone(),
            })
            .await;
        assert_eq!(cache_miss.status, 404, "mode=cache must return 404 immediately while mode=fetch is in flight");

        gate.notify_waiters();
        let fetch_ok = fetch_task.await.unwrap();
        assert_eq!(fetch_ok.status, 200);
        assert_eq!(fetch_ok.content_type, "image/png");

        // 3. Producer scoping: `my_plugin` cached entry is NOT visible to `other_plugin`.
        assert!(cache.contains_cached("my_plugin", &race_url));
        assert!(!cache.contains_cached("other_plugin", &race_url));

        // 4. Revocation on uninstalled producer: mode=cache STILL serves cached disk entry,
        //    while mode=fetch is denied with 403 and zero outbound requests!
        allowed.store(false, Ordering::Release);
        let uninstalled_cache_hit = cache
            .handle_request(ProxyRequest {
                scope: "my_plugin".into(),
                mode: ProxyMode::Cache,
                origin: "https://cdn.example.com".into(),
                normalized_url: race_url.clone(),
            })
            .await;
        assert_eq!(uninstalled_cache_hit.status, 200);
        let revoked_fetch = cache
            .handle_request(ProxyRequest {
                scope: "my_plugin".into(),
                mode: ProxyMode::Fetch,
                origin: "https://cdn.example.com".into(),
                normalized_url: "https://cdn.example.com/uncached.png".into(),
            })
            .await;
        assert_eq!(revoked_fetch.status, 403);

        // 5. Mid-flight revocation: revoke while fetch is in flight -> 403 and NOT written to cache!
        allowed.store(true, Ordering::Release);
        let slow_url = "https://cdn.example.com/slow-revoke.png".to_string();
        let cache_for_revoke = Arc::clone(&cache);
        let slow_url_clone = slow_url.clone();
        let revoke_task = tokio::spawn(async move {
            cache_for_revoke
                .handle_request(ProxyRequest {
                    scope: "my_plugin".into(),
                    mode: ProxyMode::Fetch,
                    origin: "https://cdn.example.com".into(),
                    normalized_url: slow_url_clone,
                })
                .await
        });
        started_fetch.notified().await;
        allowed.store(false, Ordering::Release);
        gate.notify_waiters();
        let revoked_inflight = revoke_task.await.unwrap();
        assert_eq!(revoked_inflight.status, 403);
        assert!(
            !cache.contains_cached("my_plugin", &slow_url),
            "mid-flight revoked fetch must NOT persist to disk cache"
        );

        // 6. Negative cache suppresses repeated 404 fetches for 60s.
        allowed.store(true, Ordering::Release);
        let before_404 = fetch_count.load(Ordering::SeqCst);
        for _ in 0..2 {
            let r = cache
                .handle_request(ProxyRequest {
                    scope: "my_plugin".into(),
                    mode: ProxyMode::Fetch,
                    origin: "https://cdn.example.com".into(),
                    normalized_url: "https://cdn.example.com/missing-404.png".into(),
                })
                .await;
            assert_eq!(r.status, 404);
        }
        assert_eq!(fetch_count.load(Ordering::SeqCst), before_404 + 1);

        // 7. LRU eviction: touch entry 1 (`race_url`), insert entry 2 and entry 3 -> entry 2 evicted, entry 1 retained!
        let url2 = "https://cdn.example.com/two.png".to_string();
        let url3 = "https://cdn.example.com/three.png".to_string();
        assert_eq!(
            cache
                .handle_request(ProxyRequest {
                    scope: "my_plugin".into(),
                    mode: ProxyMode::Fetch,
                    origin: "https://cdn.example.com".into(),
                    normalized_url: url2.clone(),
                })
                .await
                .status,
            200
        );
        // Touch `race_url` so `url2` is now the oldest.
        assert!(cache.read_cached("my_plugin", &race_url).is_some());
        assert_eq!(
            cache
                .handle_request(ProxyRequest {
                    scope: "my_plugin".into(),
                    mode: ProxyMode::Fetch,
                    origin: "https://cdn.example.com".into(),
                    normalized_url: url3.clone(),
                })
                .await
                .status,
            200
        );
        assert!(cache.contains_cached("my_plugin", &race_url), "recently accessed entry stays");
        assert!(cache.contains_cached("my_plugin", &url3), "newly inserted entry stays");
        assert!(!cache.contains_cached("my_plugin", &url2), "least recently used entry evicted");
    }

    #[test]
    fn rust_url_collector_matches_player_core_js_byte_for_byte() {
        use boa_engine::{Context, Source};
        use clipline_events::{
            ClipPlay, GameId, PlayerItem, PlayerParticipant, PlayerSummary, PlayerSummonerSpell,
        };

        let markers = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 120.0,
            player_summary: Some(PlayerSummary {
                champion_name: "Wukong".into(),
                kills: 5,
                deaths: 1,
                assists: 7,
                creep_score: Some(180),
                game_time_s: Some(1200),
                player_name: "Faker".into(),
                team: "ORDER".into(),
                participants: vec![
                    PlayerParticipant {
                        player_name: "Faker".into(),
                        champion_name: "Wukong".into(),
                        team: "ORDER".into(),
                    },
                    PlayerParticipant {
                        player_name: "Ally".into(),
                        champion_name: "Cho'Gath".into(),
                        team: "ORDER".into(),
                    },
                ],
                summoner_spells: vec![
                    PlayerSummonerSpell {
                        name: "Hextech Flashtraption".into(),
                        asset_key: "SummonerFlashPerksHextechFlashtraptionV2".into(),
                    },
                    PlayerSummonerSpell {
                        name: "Ignite".into(),
                        asset_key: "SummonerDot".into(),
                    },
                ],
                items: vec![PlayerItem {
                    can_use: false,
                    id: 3078,
                    name: "Trinity Force".into(),
                    slot: Some(0),
                }],
            }),
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: vec![
                ClipPlay {
                    game_id: GameId::Osu,
                    source: "osu_api".into(),
                    external_id: "1".into(),
                    url: None,
                    beatmap_id: Some(10),
                    beatmapset_id: Some(12345),
                    cover_url: Some("https://assets.ppy.sh/beatmaps/12345/covers/card.jpg".into()),
                    title: "Song A".into(),
                    artist: "Artist A".into(),
                    difficulty: "Hard".into(),
                    mapper: None,
                    star_rating: Some(5.2),
                    mods: Vec::new(),
                    rank: Some("S".into()),
                    passed: true,
                    accuracy: Some(0.99),
                    max_combo: Some(400),
                    total_score: Some(1_000_000),
                    pp: Some(250.0),
                    started_at: None,
                    ended_at: "2026-01-01T00:00:00Z".into(),
                    derived_start: false,
                    t_start_s: 0.0,
                    t_end_s: Some(60.0),
                },
                ClipPlay {
                    game_id: GameId::Osu,
                    source: "osu_api".into(),
                    external_id: "2".into(),
                    url: None,
                    beatmap_id: Some(20),
                    beatmapset_id: Some(67890),
                    cover_url: None,
                    title: "Song B".into(),
                    artist: "Artist B".into(),
                    difficulty: "Insane".into(),
                    mapper: None,
                    star_rating: Some(6.1),
                    mods: Vec::new(),
                    rank: Some("A".into()),
                    passed: true,
                    accuracy: Some(0.95),
                    max_combo: Some(300),
                    total_score: Some(800_000),
                    pp: Some(200.0),
                    started_at: None,
                    ended_at: "2026-01-01T00:02:00Z".into(),
                    derived_start: false,
                    t_start_s: 60.0,
                    t_end_s: Some(120.0),
                },
            ],
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: None,
        };

        let rust_urls = collect_clip_remote_image_urls(&markers);
        let league_profile = crate::game_plugins::registry()
            .profiles()
            .iter()
            .find(|p| p.id() == LEAGUE_OF_LEGENDS_ID)
            .unwrap()
            .clone();
        let league_presentation_json =
            serde_json::to_string(&league_profile.manifest.presentation).unwrap();
        let markers_json = serde_json::to_string(&markers).unwrap();

        let presentation_core_js = include_str!("../ui/presentation-core.js");
        let player_core_js = include_str!("../ui/player-core.js");
        let mut ctx = Context::default();
        ctx.eval(Source::from_bytes(presentation_core_js.as_bytes()))
            .expect("eval presentation-core.js");
        ctx.eval(Source::from_bytes(player_core_js.as_bytes()))
            .expect("eval player-core.js");
        let script = format!(
            r#"(function () {{
                const presentation = {league_presentation_json};
                const markers = {markers_json};
                const opts = {{ data_dragon: presentation.data_dragon }};
                const card = PlayerCore.resolveGalleryCard({{
                    name: "match.mp4",
                    markers,
                    game_id: "league_of_legends",
                }}, presentation, opts);
                const meta = PlayerCore.resolveMetadataGroups(
                    {{ markers }},
                    presentation,
                    opts,
                );
                const railItem = PlayerCore.gameEventRailItem(
                    {{ kind: "ChampionKill", actor: "Ally", victim: "Faker" }},
                    markers.player_summary,
                    presentation,
                    opts,
                );
                const urls = [];
                if (card && card.icon && card.icon.asset) urls.push(["league_of_legends", card.icon.asset]);
                for (const g of meta) {{
                    if (g.type === "portrait" && g.asset) urls.push(["league_of_legends", g.asset]);
                    if (Array.isArray(g.items)) {{
                        for (const item of g.items) if (item.asset) urls.push(["league_of_legends", item.asset]);
                    }}
                }}
                if (railItem && railItem.actor && railItem.actor.asset) urls.push(["league_of_legends", railItem.actor.asset]);
                if (railItem && railItem.victim && railItem.victim.asset) urls.push(["league_of_legends", railItem.victim.asset]);
                for (const play of markers.plays) {{
                    const cover = PlayerCore.playRailItem(play).coverUrl;
                    if (cover) urls.push(["osu", cover]);
                }}
                return JSON.stringify(urls);
            }})()"#
        );
        let js_out = ctx
            .eval(Source::from_bytes(script.as_bytes()))
            .unwrap_or_else(|e| panic!("eval parity script: {e}"))
            .as_string()
            .unwrap()
            .to_std_string_escaped();
        let js_pairs: Vec<(String, String)> = serde_json::from_str(&js_out).unwrap();

        let rust_set: HashSet<(String, String)> = rust_urls.into_iter().collect();
        let js_set: HashSet<(String, String)> = js_pairs.into_iter().collect();
        assert_eq!(
            rust_set, js_set,
            "Rust collect_clip_remote_image_urls must match player-core.js URLs byte-for-byte"
        );
        assert!(rust_set.iter().any(|(_, u)| u.ends_with("/champion/MonkeyKing.png")));
        assert!(rust_set.iter().any(|(_, u)| u.ends_with("/champion/Chogath.png")));
        assert!(rust_set.iter().any(|(_, u)| u.ends_with("/spell/SummonerFlash.png")));
        assert!(rust_set.iter().any(|(_, u)| u.ends_with("/spell/SummonerDot.png")));
        assert!(rust_set.iter().any(|(_, u)| u.ends_with("/item/3078.png")));
        assert!(rust_set.iter().any(|(s, u)| s == "osu" && u == "https://assets.ppy.sh/beatmaps/12345/covers/card.jpg"));
        assert!(rust_set.iter().any(|(s, u)| s == "osu" && u == "https://assets.ppy.sh/beatmaps/67890/covers/list.jpg"));
    }

    #[test]
    fn uninstalled_producer_sanitization_retains_cached_remote_url_and_degrades_uncached() {
        let dir = clipline_test_utils::TestDir::new("clipline-img-proxy", "uninstalled-sanitize");
        let cache = ImageProxyCache::open(dir.path().to_path_buf(), 1024 * 1024, 32).unwrap();
        let cached_url = "https://cdn.example.com/cached.png";
        cache
            .put_cached(&cache_key("removed_plugin", cached_url), &minimal_png(16, 16))
            .unwrap();
        // Unicode path canonicalized identically to reqwest::Url percent-encoding (`caf%C3%A9.png`).
        let (_, canonical_unicode_url) =
            normalize_remote_image_url("https://cdn.example.com/café.png").unwrap();
        assert_eq!(canonical_unicode_url, "https://cdn.example.com/caf%C3%A9.png");
        cache
            .put_cached(
                &cache_key("removed_plugin", &canonical_unicode_url),
                &minimal_png(16, 16),
            )
            .unwrap();

        let mut kinds = std::collections::BTreeMap::new();
        kinds.insert(
            "hit".into(),
            clipline_events::MarkerKindDef {
                category: "kill".into(),
                label: "Hit".into(),
                glyph: "star".into(),
                icon_ref: Some("https://CDN.EXAMPLE.COM:443/cached.png".into()),
            },
        );
        kinds.insert(
            "unicode_hit".into(),
            clipline_events::MarkerKindDef {
                category: "kill".into(),
                label: "Unicode".into(),
                glyph: "star".into(),
                icon_ref: Some("https://cdn.example.com/café.png".into()),
            },
        );
        kinds.insert(
            "miss".into(),
            clipline_events::MarkerKindDef {
                category: "info".into(),
                label: "Miss".into(),
                glyph: "dot".into(),
                icon_ref: Some("https://cdn.example.com/uncached.png".into()),
            },
        );
        kinds.insert(
            "spoof".into(),
            clipline_events::MarkerKindDef {
                category: "info".into(),
                label: "Spoof".into(),
                glyph: "dot".into(),
                icon_ref: Some("http://clipline-img.localhost/img?scope=removed_plugin&mode=cache&url=https%3A%2F%2Fcdn.example.com%2Fcached.png".into()),
            },
        );
        let data = clipline_events::PluginDataV1 {
            schema_version: 1,
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "removed_plugin".into(),
            producer_version: "1.0.0".into(),
            partial: false,
            kinds,
            images: std::collections::BTreeMap::from([
                ("cached".into(), "https://CDN.EXAMPLE.COM:443/cached.png".into()),
                ("miss".into(), "https://cdn.example.com/uncached.png".into()),
                ("asset".into(), "asset:assets/icon.png".into()),
            ]),
            markers: Vec::new(),
            intervals: Vec::new(),
            metadata_groups: Vec::new(),
            card: Some(clipline_events::CardSummary {
                title: "Removed".into(),
                subtitle: None,
                icon_ref: Some("https://cdn.example.com/café.png".into()),
                stats: Vec::new(),
                search_text: String::new(),
            }),
            facets: Vec::new(),
            recording_start_unix_ms: None,
            match_id: None,
            extra: Default::default(),
        };

        let sanitized = crate::library::sanitize_plugin_data_v1_with_cache(data, None, Some(&cache));
        assert_eq!(
            sanitized.images,
            std::collections::BTreeMap::from([("cached".into(), cached_url.into())])
        );
        assert_eq!(
            sanitized.kinds["hit"].icon_ref.as_deref(),
            Some("https://cdn.example.com/cached.png"),
            "cached remote ref for uninstalled producer must be retained normalized for mode=cache UI"
        );
        assert_eq!(
            sanitized.kinds["unicode_hit"].icon_ref.as_deref(),
            Some("https://cdn.example.com/caf%C3%A9.png"),
            "Unicode path cached under reqwest canonicalization must still hit after uninstall"
        );
        assert_eq!(sanitized.kinds["miss"].icon_ref, None);
        assert_eq!(sanitized.kinds["spoof"].icon_ref, None);
        assert_eq!(
            sanitized.card.as_ref().unwrap().icon_ref.as_deref(),
            Some("https://cdn.example.com/caf%C3%A9.png")
        );
    }

    #[test]
    fn osu_enrichment_per_clip_prefetch_preserves_covers_beyond_single_clip_cap() {
        let make_play = |id: u32| clipline_events::ClipPlay {
            game_id: clipline_events::GameId::Osu,
            source: "osu_api".into(),
            external_id: id.to_string(),
            url: None,
            beatmap_id: Some(id),
            beatmapset_id: Some(id),
            cover_url: None,
            title: format!("Map {id}"),
            artist: "Artist".into(),
            difficulty: "Hard".into(),
            mapper: None,
            star_rating: None,
            mods: Vec::new(),
            rank: None,
            passed: true,
            accuracy: None,
            max_combo: None,
            total_score: None,
            pp: None,
            started_at: None,
            ended_at: "2026-01-01T00:00:00Z".into(),
            derived_start: false,
            t_start_s: 0.0,
            t_end_s: Some(10.0),
        };
        let per_clip = vec![
            (1..=12).map(make_play).collect::<Vec<_>>(),
            (13..=24).map(make_play).collect::<Vec<_>>(),
            (25..=36).map(make_play).collect::<Vec<_>>(),
        ];
        let collected = collect_remote_image_urls_for_enriched_osu_clips(&per_clip);
        assert_eq!(
            collected.len(),
            36,
            "3 clips x 12 distinct beatmaps must keep all 36 covers (per-clip 32 cap, not flattened)"
        );
    }

    #[test]
    fn gallery_backfill_includes_manifest_declared_remote_card_asset_icons() {
        let catalog = vec![
            crate::game_plugins::GamePluginInfo {
                id: "acme_src".into(),
                name: "Acme Src".into(),
                summary: "Acme Src summary".into(),
                icon: None,
                default_enabled: true,
                default_recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
                replays_only: true,
                match_recording: false,
                default_review: Default::default(),
                event_markers: true,
                unreviewed_local: true,
                presentation: Some(serde_json::json!({
                    "gallery": {
                        "card": {
                            "icon": {
                                "type": "asset",
                                "src": "https://assets.ppy.sh/beatmaps/42/covers/list.jpg"
                            }
                        }
                    }
                })),
            },
            crate::game_plugins::GamePluginInfo {
                id: "acme_url".into(),
                name: "Acme Url".into(),
                summary: "Acme Url summary".into(),
                icon: None,
                default_enabled: true,
                default_recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
                replays_only: true,
                match_recording: false,
                default_review: Default::default(),
                event_markers: true,
                unreviewed_local: true,
                presentation: Some(serde_json::json!({
                    "gallery": {
                        "card": {
                            "icon": {
                                "type": "asset",
                                "url": "https://cdn.example.com/badge.png"
                            }
                        }
                    }
                })),
            },
        ];
        let make_clip = |game_id: &str| crate::library::ClipInfo {
            has_combo: false,
            name: format!("{game_id}.mp4"),
            title: None,
            kind: "replay".into(),
            path: format!("C:\\clips\\{game_id}.mp4"),
            size_mb: 1.0,
            modified_unix: 1_700_000_000,
            session: None,
            game: Some(crate::library::ClipGame {
                id: game_id.into(),
                name: game_id.into(),
                queue: None,
            }),
            favorite: false,
            group: None,
            duration_s: Some(30.0),
            markers: None,
            plugin_summary: None,
        };
        let clips = vec![make_clip("acme_src"), make_clip("acme_url"), make_clip("league")];
        let mut catalog = catalog;
        catalog.push(crate::game_plugins::GamePluginInfo {
            id: "league".into(),
            name: "Local League Plugin".into(),
            summary: "Distinct local plugin named league".into(),
            icon: None,
            default_enabled: false,
            default_recording_mode: crate::settings::GameRecordingMode::ReplaysOnly,
            replays_only: true,
            match_recording: false,
            default_review: Default::default(),
            event_markers: true,
            unreviewed_local: true,
            presentation: Some(serde_json::json!({
                "gallery": {
                    "card": {
                        "icon": {
                            "type": "asset",
                            "src": "https://cdn.example.com/local-league.png"
                        }
                    }
                }
            })),
        });
        let candidates = collect_gallery_backfill_urls_for_clips(&clips, &catalog);
        assert_eq!(
            candidates,
            vec![
                (
                    "acme_src".to_string(),
                    "https://assets.ppy.sh/beatmaps/42/covers/list.jpg".to_string()
                ),
                (
                    "acme_url".to_string(),
                    "https://cdn.example.com/badge.png".to_string()
                ),
                (
                    "league".to_string(),
                    "https://cdn.example.com/local-league.png".to_string()
                ),
            ]
        );
    }

    #[test]
    fn clip_prefetch_collects_unique_dictionary_urls_only_from_the_live_producer() {
        let mut package = crate::game_plugins::test_cs2_worker_plugin();
        package.manifest.remote_image_origins = vec!["https://cdn.example.com".into()];
        package.asset_policy.remote_image_origins.insert("https://cdn.example.com".into());
        let markers: ClipMarkers = serde_json::from_str(r#"{
            "recording_start_s":0,"duration_s":5,"markers":[],
            "plugin_data":{
                "schema_version":1,"game_key":"cs2","game_name":"Counter-Strike 2",
                "producer_id":"clipline_cs2","producer_version":"1.0.0",
                "images":{
                    "actor":"https://CDN.EXAMPLE.COM:443/icon.png",
                    "target":"https://cdn.example.com/icon.png",
                    "blocked":"https://other.example.com/icon.png",
                    "asset":"asset:assets/icon.png"
                }
            }
        }"#).unwrap();
        let installed = crate::game_plugins::GameRegistry::build(vec![], vec![package]).unwrap();
        assert_eq!(
            collect_clip_remote_image_urls_with_registry(&markers, &installed),
            vec![("clipline_cs2".into(), "https://cdn.example.com/icon.png".into())]
        );
        let removed = crate::game_plugins::GameRegistry::build(vec![], vec![]).unwrap();
        assert!(collect_clip_remote_image_urls_with_registry(&markers, &removed).is_empty());
    }
}

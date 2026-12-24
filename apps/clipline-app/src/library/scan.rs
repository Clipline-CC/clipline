use super::*;
use std::ffi::{OsStr, OsString};

const MAX_GALLERY_CARD_STATS: usize = 6;
const MAX_GALLERY_CARD_SEARCH_CHARS: usize = 512;
const MAX_GALLERY_FACETS: usize = clipline_events::DEFAULT_MAX_PLUGIN_FACETS;
const MAX_GALLERY_PREVIEW_TICKS: usize = 64;

#[crate::ipc::command]
pub fn open_plugin_external_url(url: String) -> Result<(), String> {
    let safe = crate::plugin_assets::validate_external_https_url(&url)
        .ok_or_else(|| "external plugin links must use https://".to_string())?;
    crate::windows::open_with_shell(std::ffi::OsStr::new(&safe), "plugin external link")
}

#[crate::ipc::command]
pub async fn get_clip_markers(
    app: AppHandle,
    path: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<Option<ClipMarkersDetail>, String> {
    let media_dir = settings.media_dir();
    let image_cache = app
        .try_state::<Arc<crate::image_proxy::ImageProxyCache>>()
        .map(|s| Arc::clone(&*s));
    let prefetch_app = app.clone();
    let prefetch_cache = image_cache.clone();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let target = validate_clip_path_in_root(&root, &path)?;
        let detail = load_clip_markers_detail_with_cache(&target, image_cache.as_deref());
        if detail.as_ref().is_some_and(|d| !d.combo_outdated && !d.markers.league_inputs.is_empty()) {
            queue_combo_analysis(&app, [path.as_str()], true);
        }
        if let (Some(detail_ref), Some(cache)) = (detail.as_ref(), prefetch_cache) {
            crate::image_proxy::spawn_prefetch_for_markers(
                prefetch_app,
                cache,
                &detail_ref.markers,
            );
        }
        Ok(detail)
    })
    .await
    .map_err(|e| format!("get clip markers task: {e}"))?
}

/// Non-blocking artwork prefetch for local clip Review open (covers League,
/// osu!, and plugin clips alike, not only clips that call `get_clip_markers`).
#[crate::ipc::command]
pub async fn prefetch_clip_images(
    app: AppHandle,
    path: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<(), String> {
    let Some(cache) = app
        .try_state::<Arc<crate::image_proxy::ImageProxyCache>>()
        .map(|s| Arc::clone(&*s))
    else {
        return Ok(());
    };
    let media_dir = settings.media_dir();
    let prefetch_app = app.clone();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let target = validate_clip_path_in_root(&root, &path)?;
        if let Some(markers) = read_scan_markers(&target) {
            crate::image_proxy::spawn_prefetch_for_markers(prefetch_app, cache, &markers);
        }
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| format!("prefetch clip images task: {e}"))?
}

#[cfg(test)]
pub(crate) fn load_clip_markers_detail(clip_path: &Path) -> Option<ClipMarkersDetail> {
    load_clip_markers_detail_with_cache(clip_path, None)
}

pub(crate) fn load_clip_markers_detail_with_cache(
    clip_path: &Path,
    image_cache: Option<&crate::image_proxy::ImageProxyCache>,
) -> Option<ClipMarkersDetail> {
    let markers = util::markers_with_inferred_audio_tracks(clip_path, read_scan_markers(clip_path))?;
    let plugin_data_v1 = match clipline_events::parse_plugin_data(markers.plugin_data.as_deref()) {
        clipline_events::ParsedPluginData::V1(v1) => {
            let policy = crate::game_plugins::asset_policy(&v1.producer_id);
            Some(sanitize_plugin_data_v1_with_cache(
                *v1,
                policy.as_ref(),
                image_cache,
            ))
        }
        _ => None,
    };
    let (combo_blocks, combo_outdated) = casts::stored_casts(clip_path, &markers);
    Some(ClipMarkersDetail {
        combo_lookback_s: (!markers.league_inputs.is_empty()).then(|| casts::profile_for(&markers).lookback(None)),
        combo_blocks,
        combo_outdated,
        markers,
        plugin_data_v1,
    })
}

pub(crate) fn sanitize_plugin_data_v1_with_cache(
    mut data: clipline_events::PluginDataV1,
    policy: Option<&crate::plugin_assets::PluginAssetPolicy>,
    image_cache: Option<&crate::image_proxy::ImageProxyCache>,
) -> clipline_events::PluginDataV1 {
    let producer_id = data.producer_id.clone();
    let resolve = |r: &str| {
        crate::plugin_assets::resolve_plugin_image_ref_with_cache(policy, r, |raw| {
            let cache = image_cache?;
            let (_, canonical) = crate::image_proxy::normalize_remote_image_url(raw)?;
            cache
                .contains_cached(&producer_id, &canonical)
                .then_some(canonical)
        })
    };
    let mut resolved_images = std::collections::HashMap::new();
    data.images = data
        .images
        .into_iter()
        .take(clipline_events::DEFAULT_MAX_PLUGIN_IMAGES)
        .filter_map(|(key, raw)| {
            let resolved = resolved_images
                .entry(raw.clone())
                .or_insert_with(|| resolve(&raw));
            resolved.clone().map(|image| (key, image))
        })
        .collect();
    for kind in data.kinds.values_mut() {
        kind.icon_ref = kind.icon_ref.as_deref().and_then(&resolve);
    }
    for interval in &mut data.intervals {
        interval.image_ref = interval.image_ref.as_deref().and_then(&resolve);
        interval.url = interval
            .url
            .as_deref()
            .and_then(crate::plugin_assets::validate_external_https_url);
    }
    for group in &mut data.metadata_groups {
        match group {
            clipline_events::MetadataGroup::Portrait { image_ref, .. } => {
                *image_ref = image_ref.as_deref().and_then(&resolve);
            }
            clipline_events::MetadataGroup::IconStrip { items, .. } => {
                for item in items {
                    item.icon_ref = item.icon_ref.as_deref().and_then(&resolve);
                }
            }
            clipline_events::MetadataGroup::Stats { .. }
            | clipline_events::MetadataGroup::KeyValues { .. } => {}
        }
    }
    if let Some(card) = data.card.as_mut() {
        card.icon_ref = card.icon_ref.as_deref().and_then(&resolve);
    }
    data
}

fn is_valid_sidecar_facet(producer_id: &str, facet: &clipline_events::StoredFacet) -> bool {
    let key = facet.key.trim();
    if key.is_empty()
        || key.len() > 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    {
        return false;
    }
    if producer_id != crate::game_plugins::LEAGUE_OF_LEGENDS_ID
        && matches!(key, "lol-type" | "loltype" | "lol_type")
    {
        return false;
    }
    if facet.value.trim().is_empty()
        || facet.label.trim().is_empty()
        || facet.value_label.trim().is_empty()
    {
        return false;
    }
    let has_markup = |s: &str| s.contains('<') || s.contains('>');
    !has_markup(&facet.label) && !has_markup(&facet.value) && !has_markup(&facet.value_label)
}

fn project_plugin_preview_ticks(v1: &clipline_events::PluginDataV1) -> Vec<PluginPreviewTick> {
    let mut indexed: Vec<(usize, u8, f64, &str)> = v1
        .markers
        .iter()
        .enumerate()
        .filter(|(_, m)| m.t_s.is_finite() && m.t_s >= 0.0)
        .map(|(idx, m)| {
            let category = v1
                .kinds
                .get(&m.kind)
                .map(|k| k.category.as_str())
                .filter(|c| {
                    matches!(
                        *c,
                        "kill" | "assist" | "death" | "spree" | "objective" | "structure" | "info"
                    )
                })
                .unwrap_or("info");
            (idx, m.importance, m.t_s, category)
        })
        .collect();
    if indexed.len() > MAX_GALLERY_PREVIEW_TICKS {
        // Keep the highest-importance markers first (deterministic tie-break by timestamp/index)
        // so kills/objectives remain visible on dense 1,800-marker sessions.
        indexed.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.2.total_cmp(&b.2))
                .then_with(|| a.0.cmp(&b.0))
        });
        indexed.truncate(MAX_GALLERY_PREVIEW_TICKS);
    }
    indexed.sort_by(|a, b| a.2.total_cmp(&b.2).then_with(|| a.0.cmp(&b.0)));
    indexed
        .into_iter()
        .map(|(_, _, t_s, category)| PluginPreviewTick {
            // Round to 0.01s to keep IPC JSON compact.
            t_s: (t_s * 100.0).round() / 100.0,
            category: category.to_owned(),
        })
        .collect()
}

pub(crate) fn summarize_plugin_data(markers: Option<&ClipMarkers>) -> Option<PluginClipSummary> {
    summarize_plugin_data_with_cache(markers, None)
}

pub(crate) fn summarize_plugin_data_with_cache(
    markers: Option<&ClipMarkers>,
    image_cache: Option<&crate::image_proxy::ImageProxyCache>,
) -> Option<PluginClipSummary> {
    let clipline_events::ParsedPluginData::V1(v1) =
        clipline_events::parse_plugin_data(markers?.plugin_data.as_deref())
    else {
        return None;
    };
    let ticks = project_plugin_preview_ticks(&v1);
    let policy = crate::game_plugins::asset_policy(&v1.producer_id);
    let producer_id_for_cache = v1.producer_id.clone();
    let card = v1.card.map(|mut card| {
        card.icon_ref = card.icon_ref.as_deref().and_then(|r| {
            crate::plugin_assets::resolve_plugin_image_ref_with_cache(policy.as_ref(), r, |raw| {
                let cache = image_cache?;
                let (_, canonical) = crate::image_proxy::normalize_remote_image_url(raw)?;
                cache
                    .contains_cached(&producer_id_for_cache, &canonical)
                    .then_some(canonical)
            })
        });
        card.stats.truncate(MAX_GALLERY_CARD_STATS);
        if card.search_text.chars().count() > MAX_GALLERY_CARD_SEARCH_CHARS {
            card.search_text = card
                .search_text
                .chars()
                .take(MAX_GALLERY_CARD_SEARCH_CHARS)
                .collect();
        }
        card
    });
    let producer_id = v1.producer_id;
    let mut facets: Vec<clipline_events::StoredFacet> = v1
        .facets
        .into_iter()
        .filter(|facet| is_valid_sidecar_facet(&producer_id, facet))
        .collect();
    facets.truncate(MAX_GALLERY_FACETS);
    Some(PluginClipSummary {
        schema_version: v1.schema_version,
        game_key: v1.game_key,
        game_name: v1.game_name,
        producer_id,
        producer_version: v1.producer_version,
        partial: v1.partial,
        card,
        facets,
        ticks,
        marker_count: v1.markers.len(),
        interval_count: v1.intervals.len(),
        has_detail: true,
    })
}

#[crate::ipc::command]
pub async fn list_clips(
    app: AppHandle,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<LocalClipScan, String> {
    let media_dir = settings.media_dir();
    let image_cache = app
        .try_state::<Arc<crate::image_proxy::ImageProxyCache>>()
        .map(|s| Arc::clone(&*s));
    crate::ipc::async_runtime::spawn_blocking(move || {
        let dir = clips_dir(&media_dir)?;
        let scope_root = dir.clone();
        let (mut scan, pending) = list_clips_from_dir_with_cache(dir, image_cache.as_deref())?;
        if pending {
            let retry_root = scope_root.clone();
            let enrichment_app = app.clone();
            crate::ipc::async_runtime::spawn(async move {
                if let Err(e) =
                    crate::osu_api::retry_pending_enrichment(&enrichment_app, retry_root).await
                {
                    tracing::warn!(event = "library_osu_enrichment_retry_failed", error = %e);
                }
            });
        }
        let canonical_scope_root = canonical_media_root(&scope_root)?;
        let mut folders = HashMap::new();
        retain_available_clips(&mut scan, |path| {
            allow_listed_clip_asset(&app, &canonical_scope_root, &mut folders, path)
        })?;
        queue_combo_analysis(
            &app,
            scan.clips.iter().filter(|c| c.has_combo).map(|c| c.path.as_str()),
            false,
        );
        // Bounded, deduped background gallery-card backfill so upgraded League/osu!
        // libraries or Data Dragon version bumps populate local disk cache cleanly.
        if let Some(cache) = image_cache {
            let registry = crate::game_plugins::registry();
            let backfill_candidates = crate::image_proxy::collect_gallery_backfill_urls_for_clips(
                &scan.clips,
                registry.catalog_base(),
            );
            crate::image_proxy::spawn_gallery_backfill(app.clone(), cache, backfill_candidates);
        }
        Ok(scan)
    })
    .await
    .map_err(|e| format!("list clips task: {e}"))?
}

#[cfg(test)]
pub(crate) fn list_clips_from_dir(dir: PathBuf) -> Result<LocalClipScan, String> {
    Ok(list_clips_from_dir_with_cache(dir, None)?.0)
}

/// Files of one folder from one directory listing. Windows returns sizes, times
/// and link flags with the names, while asking about a file by path costs a
/// round trip through antivirus filters, for thousands of files per scan.
pub(crate) struct FolderListing {
    files: HashMap<OsString, Option<VideoStamp>>,
    folded_favorites: HashSet<OsString>,
}

pub(crate) fn read_entries(dir: &Path) -> io::Result<Vec<std::fs::DirEntry>> {
    Ok(std::fs::read_dir(dir)?.flatten().collect())
}

impl FolderListing {
    pub(crate) fn new(entries: &[std::fs::DirEntry]) -> Self {
        // Only an exact name identifies a listed file: a Windows folder can be
        // case-sensitive, and a case-only rename can race the playback check.
        let mut files = HashMap::with_capacity(entries.len());
        let mut folded_favorites = HashSet::new();
        let suffix = clipline_storage::FAVORITE_MARKER_SUFFIX.as_bytes();
        for entry in entries {
            let name = entry.file_name();
            let bytes = name.as_encoded_bytes();
            if bytes[bytes.len().saturating_sub(suffix.len())..].eq_ignore_ascii_case(suffix) {
                folded_favorites.insert(name.to_ascii_lowercase());
            }
            let plain = entry.metadata().ok().filter(crate::windows::is_plain_file);
            files.insert(name, plain.and_then(|m| stamp_of(&m)));
        }
        Self { files, folded_favorites }
    }

    pub(crate) fn is_plain_file(&self, name: &OsStr) -> bool {
        matches!(self.files.get(name), Some(Some(_)))
    }

    /// A different spelling may still open on Windows. Read it uncached
    /// instead of associating its contents with another file's stamp.
    fn stamp(&self, sidecar: &Path) -> Option<VideoStamp> {
        match self.files.get(sidecar.file_name()?) {
            Some(Some(listed)) => Some(listed.clone()),
            Some(None) => stamp(sidecar),
            None => None,
        }
    }

    fn has_favorite(&self, clip: &Path) -> bool {
        if self.folded_favorites.is_empty() { return false; }
        let sidecar = favorite_marker_path(clip);
        let Some(name) = sidecar.file_name() else { return false };
        self.is_plain_file(name)
            || ((!name.is_ascii() || self.folded_favorites.contains(&name.to_ascii_lowercase()))
                && sidecar.is_file())
    }
}

#[derive(Default)]
struct ScanCache {
    entries: HashMap<PathBuf, (VideoStamp, ClipMarkers, bool)>,
    metadata: HashMap<PathBuf, (VideoStamp, ClipMetadata)>,
    /// Sidecar bytes behind both maps.
    bytes: u64,
    pending: bool,
}

const MAX_SCAN_CACHE_BYTES: u64 = 16 * 1024 * 1024;

impl ScanCache {
    /// `key` is the marker sidecar's stamp from before this call: a write that
    /// races the read then leaves a newer stamp, and the next scan reads again.
    fn markers(&mut self, path: &Path, key: Option<VideoStamp>) -> (Option<ClipMarkers>, bool) {
        if let Some((saved, markers, combo)) = self.entries.get(path) {
            if Some(saved) == key.as_ref() { return (Some(markers.clone()), *combo); }
        }
        if let Some((old, _, _)) = self.entries.remove(path) { self.bytes -= old.size; }
        let Some(mut markers) = read_scan_markers(path) else { return (None, false) };
        let combo = !markers.league_inputs.is_empty();
        markers.league_inputs = Vec::new();
        let Some(key) = key else { return (Some(markers), combo) };
        // Keep input histories and opaque plugin payloads out of the gallery cache.
        if markers.plugin_data.is_none() && self.bytes + key.size <= MAX_SCAN_CACHE_BYTES {
            self.bytes += key.size;
            self.entries.insert(path.into(), (key, markers.clone(), combo));
        }
        (Some(markers), combo)
    }

    /// `key` is the metadata sidecar's stamp from before this call.
    fn metadata(&mut self, path: &Path, key: Option<VideoStamp>) -> ClipMetadata {
        if let Some((saved, metadata)) = self.metadata.get(path) {
            if Some(saved) == key.as_ref() { return metadata.clone(); }
        }
        if let Some((old, _)) = self.metadata.remove(path) { self.bytes -= old.size; }
        // A sidecar that cannot be read or parsed now is tried again next scan.
        let Some(metadata) = read_clip_metadata(path) else { return ClipMetadata::default() };
        if let Some(key) = key.filter(|key| self.bytes + key.size <= MAX_SCAN_CACHE_BYTES) {
            self.bytes += key.size;
            self.metadata.insert(path.into(), (key, metadata.clone()));
        }
        metadata
    }
}

fn list_clips_from_dir_with_cache(
    dir: PathBuf,
    image_cache: Option<&crate::image_proxy::ImageProxyCache>,
) -> Result<(LocalClipScan, bool), String> {
    static CACHE: OnceLock<Mutex<ScanCache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    cache.pending = false;
    let scan = list_clips_from_dir_with_recovery(dir, |d, session, clips| {
        push_clips_from_with_cache(d, session, clips, image_cache, &mut cache)
    })?;
    let present: HashSet<_> = scan.clips.iter().map(|c| Path::new(&c.path)).collect();
    cache.entries.retain(|p, _| present.contains(p.as_path()));
    cache.metadata.retain(|p, _| present.contains(p.as_path()));
    cache.bytes = cache.entries.values().map(|(key, _, _)| key.size)
        .chain(cache.metadata.values().map(|(key, _)| key.size)).sum();
    Ok((scan, cache.pending))
}

fn list_clips_from_dir_with_recovery(
    dir: PathBuf,
    read_dir: impl FnMut(&Path, Option<String>, &mut Vec<ClipInfo>) -> Result<(), String>,
) -> Result<LocalClipScan, String> {
    // Match export publication so reservations and partial sidecars stay hidden.
    let mut scan = {
        let _guard = crate::gc::lock_clip_mutations();
        groups::recover_group_order_transaction_unlocked(&dir)?;
        list_clips_from_dir_with_child_reader(dir, read_dir)?
    };
    for clip in &mut scan.clips {
        clip.markers =
            util::markers_with_inferred_audio_tracks(Path::new(&clip.path), clip.markers.take());
    }
    Ok(scan)
}

fn retain_available_clips(
    scan: &mut LocalClipScan,
    mut allow: impl FnMut(&Path) -> Result<bool, String>,
) -> Result<(), String> {
    let mut clips = Vec::with_capacity(scan.clips.len());
    for clip in scan.clips.drain(..) {
        if allow(Path::new(&clip.path))? {
            clips.push(clip);
        }
    }
    scan.clips = clips;
    Ok(())
}

fn list_clips_from_dir_with_child_reader(
    dir: PathBuf,
    mut read_child: impl FnMut(&Path, Option<String>, &mut Vec<ClipInfo>) -> Result<(), String>,
) -> Result<LocalClipScan, String> {
    let mut clips = Vec::new();
    let mut warnings = Vec::new();
    read_child(&dir, None, &mut clips)?;
    for entry in std::fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!("Skipped an unreadable Library entry: {error}"));
                continue;
            }
        };
        let session = entry.file_name().to_string_lossy().into_owned();
        let is_dir = match entry.metadata() {
            Ok(metadata) => metadata.is_dir(),
            Err(error) => {
                warnings.push(format!(
                    "Skipped Library entry \"{session}\" because its metadata is unavailable: {error}"
                ));
                continue;
            }
        };
        if is_dir {
            if let Err(error) = read_child(&entry.path(), Some(session.clone()), &mut clips) {
                warnings.push(format!(
                    "Skipped Library session \"{session}\" because it could not be read: {error}"
                ));
            }
        }
    }
    for warning in &warnings {
        tracing::warn!(event = "library_scan_partial", message = %warning);
    }
    clips.sort_by_key(|c| std::cmp::Reverse(c.modified_unix));
    Ok(LocalClipScan { clips, warnings })
}

#[cfg(test)]
pub(crate) fn push_clips_from(
    dir: &Path,
    session: Option<String>,
    clips: &mut Vec<ClipInfo>,
) -> Result<(), String> {
    push_clips_from_with_cache(dir, session, clips, None, &mut ScanCache::default())
}

fn push_clips_from_with_cache(
    dir: &Path,
    session: Option<String>,
    clips: &mut Vec<ClipInfo>,
    image_cache: Option<&crate::image_proxy::ImageProxyCache>,
    cache: &mut ScanCache,
) -> Result<(), String> {
    // One game tag per session folder, shared by every clip inside it.
    let session_game: Option<ClipGame> = util::read_json_sidecar(&dir.join("clipline-session.json"))
        .ok().flatten();
    let entries = read_entries(dir).map_err(|e| e.to_string())?;
    let listing = FolderListing::new(&entries);
    for entry in entries {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("mp4") {
            cache.pending |= path.as_os_str().as_encoded_bytes()
                .ends_with(clipline_storage::OSU_ENRICHMENT_SUFFIX.as_bytes());
            continue;
        }
        let meta = entry.metadata().ok();
        if meta.as_ref().is_some_and(|m| !m.is_file()) {
            continue;
        }
        let modified_unix = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let size_mb = meta
            .map(|m| m.len() as f64 / (1024.0 * 1024.0))
            .unwrap_or(0.0);
        let (raw_markers, has_combo) = cache.markers(&path, listing.stamp(&path.with_extension("markers.json")));
        let clip_metadata = cache.metadata(&path, listing.stamp(&clip_metadata_path(&path)));
        let duration_s = raw_markers
            .as_ref()
            .map(|markers| markers.duration_s)
            .filter(|duration| duration.is_finite() && *duration >= 0.0);
        let title = clip_title_from_metadata(&clip_metadata);
        let kind = clip_kind_from_metadata(&path, &clip_metadata).to_string();
        let group = clip_metadata.group.clone();
        let source_group = clip_metadata.source_group.clone();
        let source_group_fingerprint = clip_metadata.source_group_fingerprint.clone();
        // Prefer the session sidecar; fall back to the game named in markers
        // (legacy events or `plugin_data` v1 game attribution) before stripping
        // raw `plugin_data` from the gallery summary payload.
        let plugin_summary = summarize_plugin_data_with_cache(raw_markers.as_ref(), image_cache);
        let game = session_game.clone().or_else(|| {
            game_from_markers(raw_markers.as_ref(), plugin_summary.as_ref(), has_combo)
        });
        let markers = raw_markers.map(|mut m| {
            m.plugin_data = None;
            m
        });
        clips.push(ClipInfo {
            has_combo,
            path: path.display().to_string(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            title,
            kind,
            favorite: listing.has_favorite(&path),
            session: session.clone(),
            size_mb,
            modified_unix,
            duration_s,
            markers,
            plugin_summary,
            game,
            group,
            source_group,
            source_group_fingerprint,
        });
    }
    Ok(())
}

/// Read review markers for a Library scan, recovering audio tracks and any
/// saved audio selection (`selected_audio_track_ids: []`) when an unfamiliar
/// legacy marker kind prevents full typed `ClipMarkers` deserialization.
fn read_scan_markers(path: &Path) -> Option<ClipMarkers> {
    util::read_markers_or_audio_fallback(path).map(filter_review_markers)
}

/// Fall back to the game named in a clip's markers when its session folder has
/// no game sidecar (clips recorded before session tagging existed, or
/// standalone plugin clips moved away from `clipline-session.json`).
fn game_from_markers(
    markers: Option<&ClipMarkers>,
    summary: Option<&PluginClipSummary>,
    has_combo: bool,
) -> Option<ClipGame> {
    let markers = markers?;
    if let Some(data) = summary {
        let key = data.game_key.trim();
        let name = data.game_name.trim();
        if !key.is_empty() && !name.is_empty() {
            return Some(ClipGame {
                id: key.to_string(),
                name: name.to_string(),
                queue: None,
            });
        }
    }
    if has_combo {
        return Some(ClipGame {
            id: crate::game_plugins::LEAGUE_OF_LEGENDS_ID.into(),
            name: "League of Legends".into(),
            queue: None,
        });
    }
    if let Some(game_id) = markers.markers.first().map(|marker| marker.event.game_id) {
        let plugin_id = crate::game_plugins::plugin_id_for_game_id(game_id);
        let name = crate::game_plugins::all()
            .into_iter()
            .find(|plugin| plugin.id() == plugin_id)
            .map(|plugin| plugin.manifest.name)?;
        return Some(ClipGame {
            id: plugin_id.to_string(),
            name,
            queue: None,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn plugin_image_dictionary_uses_the_producer_policy_and_keeps_marker_keys() {
        let package = crate::game_plugins::test_cs2_worker_plugin();
        let data = serde_json::from_value(serde_json::json!({
            "schema_version": 1, "game_key": "cs2", "game_name": "Counter-Strike 2",
            "producer_id": package.manifest.id,
            "producer_version": "1.0.0",
            "images": {
                "shared": "asset:assets/icon.png",
                "undeclared": "asset:assets/undeclared.png",
                "remote": "https://cdn.example.com/icon.png",
                "inline": "data:image/png;base64,AAAA"
            },
            "markers": [
                {"id":"a","kind":"kill","t_s":1,"importance":0,"involves_local_player":true,"image_key":"shared"},
                {"id":"b","kind":"kill","t_s":2,"importance":0,"involves_local_player":true,"target_image_key":"shared"}
            ]
        })).unwrap();
        let sanitized = super::sanitize_plugin_data_v1_with_cache(data, Some(&package.asset_policy), None);
        let encoded = serde_json::to_value(sanitized).unwrap();
        assert_eq!(encoded["images"].as_object().unwrap().len(), 1);
        assert!(encoded["images"]["shared"].as_str().unwrap().starts_with("data:image/png;base64,"));
        assert_eq!(encoded["markers"][0]["image_key"], "shared");
        assert_eq!(encoded["markers"][1]["target_image_key"], "shared");
        assert!(!encoded["markers"].to_string().contains("base64"));
    }

    use super::*;
    use clipline_test_utils::TestDir;
    use clipline_events::ClipMarkers;

    #[test]
    #[ignore = "requires CLIPLINE_BENCH_LIBRARY pointing to local media"]
    fn benchmark_gallery_marker_reads() {
        let root = PathBuf::from(std::env::var_os("CLIPLINE_BENCH_LIBRARY").unwrap());
        let mut clips = Vec::new();
        let sessions = std::fs::read_dir(&root).unwrap().flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path());
        for dir in std::iter::once(root.clone()).chain(sessions) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                if entry.path().extension().is_some_and(|ext| ext == "mp4") { clips.push(entry.path()); }
            }
        }
        let mut cache = ScanCache::default();
        for round in 0..=10 {
            let start = Instant::now();
            let uncached = clips.iter().filter_map(|p| read_scan_markers(p)).count();
            let uncached_ms = start.elapsed().as_secs_f64() * 1000.;
            let start = Instant::now();
            let cached = clips.iter().filter_map(|p| cache.markers(p, stamp(&p.with_extension("markers.json"))).0).count();
            assert_eq!(uncached, cached);
            eprintln!("round={round} clips={} entries={} uncached_ms={uncached_ms:.2} cached_ms={:.2}",
                clips.len(), cache.entries.len(), start.elapsed().as_secs_f64() * 1000.);
        }
    }

    #[test]
    fn refresh_reuses_only_unchanged_gallery_markers() {
        let dir = TestDir::new("clipline-library", "cached-markers");
        let clip = dir.path().join("clip.mp4");
        let sidecar = clip.with_extension("markers.json");
        let mut cache = ScanCache::default();
        std::fs::write(&sidecar, r#"{"duration_s":1,"recording_start_s":0,"markers":[]}"#).unwrap();
        let mut markers = || cache.markers(&clip, stamp(&sidecar)).0;
        assert_eq!(markers().unwrap().duration_s, 1.);
        std::fs::write(&sidecar, r#"{"duration_s":123,"recording_start_s":0,"markers":[]}"#).unwrap();
        assert_eq!(markers().unwrap().duration_s, 123.);
        std::fs::remove_file(&sidecar).unwrap();
        assert!(markers().is_none());
    }

    #[test]
    fn refresh_reuses_only_unchanged_clip_metadata() {
        let dir = TestDir::new("clipline-library", "cached-metadata");
        let clip = dir.path().join("clip.mp4");
        let title = |title: &str| ClipMetadata { title: Some(title.into()), ..Default::default() };
        let mut cache = ScanCache::default();
        // Stamps come from a folder listing, as in a real scan.
        let read = |cache: &mut ScanCache| {
            let listing = FolderListing::new(&read_entries(dir.path()).unwrap());
            cache.metadata(&clip, listing.stamp(&clip_metadata_path(&clip)))
        };
        assert_eq!(read(&mut cache), ClipMetadata::default());

        write_clip_metadata(&clip, &title("one")).unwrap();
        assert_eq!(read(&mut cache), title("one"));
        assert_eq!((read(&mut cache), cache.metadata.len()), (title("one"), 1));
        // Same length: only the times differ.
        write_clip_metadata(&clip, &title("two")).unwrap();
        assert_eq!(read(&mut cache), title("two"));

        std::fs::write(clip_metadata_path(&clip), b"not json").unwrap();
        assert_eq!(read(&mut cache), ClipMetadata::default());
        std::fs::remove_file(clip_metadata_path(&clip)).unwrap();
        assert_eq!(read(&mut cache), ClipMetadata::default());
        assert_eq!((cache.metadata.len(), cache.bytes), (0, 0));
    }

    #[test]
    fn playback_rechecks_the_real_name_after_a_case_only_change() {
        let dir = TestDir::new("clipline-library", "listed-clip-case");
        touch_mp4(&dir.path().join("Replay.mp4"));
        let previous = dir.path().join("replay.mp4");
        let root = canonical_media_root(dir.path()).unwrap();
        let listed = canonical_listed_clip(&root, &mut HashMap::new(), &previous).unwrap();
        assert_eq!(listed, canonical_media_asset(&root, &previous, &["mp4"]).unwrap());
    }

    #[test]
    fn listed_clips_resolve_like_the_full_check_and_cannot_escape_through_a_folder_link() {
        let dir = TestDir::new("clipline-library", "listed-clip-scope");
        let (library, outside) = (dir.path().join("library"), dir.path().join("outside"));
        let session = library.join("session");
        std::fs::create_dir_all(&session).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        for clip in [library.join("a.mp4"), session.join("b.mp4"), outside.join("c.mp4")] {
            touch_mp4(&clip);
        }
        let link = library.join("linked");
        assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
            .args([&link, &outside]).output().unwrap().status.success());

        let root = canonical_media_root(&library).unwrap();
        let mut folders = HashMap::new();
        let mut listed = |clip: &Path| canonical_listed_clip(&root, &mut folders, clip);
        for clip in [library.join("a.mp4"), session.join("b.mp4")] {
            let full = canonical_media_asset(&root, &clip, &["mp4"]).unwrap();
            assert!(full.is_some());
            assert_eq!(listed(&clip).unwrap(), full);
        }
        assert!(listed(&link.join("c.mp4")).unwrap_err().contains("escaped root"));
        assert_eq!(listed(&session.join("gone.mp4")).unwrap(), None);
        std::fs::remove_dir(&link).unwrap();
    }

    #[test]
    fn library_scoping_omits_a_clip_deleted_after_the_scan() {
        let dir = TestDir::new("clipline-library", "scan-vanished-clip");
        let keep = dir.path().join("keep.mp4");
        let gone = dir.path().join("gone.mp4");
        touch_mp4(&keep);
        touch_mp4(&gone);
        let mut scan = list_clips_from_dir(dir.path().to_path_buf()).unwrap();
        assert_eq!(scan.clips.len(), 2);
        std::fs::remove_file(gone).unwrap();

        let root = canonical_media_root(dir.path()).unwrap();
        let mut folders = HashMap::new();
        retain_available_clips(&mut scan, |path| {
            Ok(canonical_listed_clip(&root, &mut folders, path)?.is_some())
        })
        .unwrap();
        assert_eq!(scan.clips.len(), 1);
        assert_eq!(Path::new(&scan.clips[0].path), keep);
    }

    #[test]
    fn library_scan_excludes_in_progress_export_reservations() {
        use std::sync::mpsc;

        for publish in [true, false] {
            let dir = TestDir::new("clipline-library", "scan-export-reservation");
            let session = dir.path().join("session");
            std::fs::create_dir(&session).unwrap();
            let source = session.join("import.mp4");
            let input = two_real_opus_audio_mp4();
            std::fs::write(&source, &input).unwrap();
            let pending = unique_temp_export_path(&source).unwrap();
            let info = trim_keyframe_aligned_file(&source, &pending, 0.0, 0.5).unwrap();
            let expected = std::fs::read(&pending).unwrap();
            let (scanning_tx, scanning_rx) = mpsc::channel();
            let (resume_scan_tx, resume_scan_rx) = mpsc::channel();
            let (attempting_tx, attempting_rx) = mpsc::channel();
            let (reserved_tx, reserved_rx) = mpsc::channel();
            let (finish_tx, finish_rx) = mpsc::channel();

            let (scan, reserved_during_scan, target) = std::thread::scope(|scope| {
                let root = dir.path();
                let scan = scope.spawn(move || {
                    list_clips_from_dir_with_recovery(root.to_path_buf(), |path, session, clips| {
                        if session.is_none() { return push_clips_from(path, session, clips); }
                        // Recovery has completed; stop before enumerating this
                        // session so an export can try to reserve its final MP4.
                        scanning_tx.send(()).unwrap();
                        resume_scan_rx.recv().unwrap();
                        push_clips_from(path, session, clips)
                    })
                    .unwrap()
                });
                scanning_rx.recv().unwrap();
                let source = &source;
                let pending = &pending;
                let export = scope.spawn(move || {
                    attempting_tx.send(()).unwrap();
                    let _guard = crate::gc::lock_clip_mutations();
                    let target = unique_export_path(
                        source,
                        info.aligned_start_s,
                        info.aligned_end_s,
                        Some("Highlight".into()),
                    )
                    .unwrap();
                    assert_eq!(std::fs::metadata(&target).unwrap().len(), 0);
                    reserved_tx.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    if publish {
                        std::fs::rename(pending, &target).unwrap();
                        write_clip_metadata(
                            &target,
                            &ClipMetadata {
                                title: Some("Highlight".into()),
                                kind: Some("trim".into()),
                                group: Some(ClipGroup {
                                    name: "Highlights".into(),
                                    order: 0,
                                }),
                                ..ClipMetadata::default()
                            },
                        )
                        .unwrap();
                    } else {
                        remove_clip_files_unlocked(&target, root).unwrap();
                        std::fs::remove_file(pending).unwrap();
                    }
                    target
                });
                attempting_rx.recv().unwrap();
                let reserved_during_scan =
                    reserved_rx.recv_timeout(Duration::from_millis(200)).is_ok();
                resume_scan_tx.send(()).unwrap();
                let scan = scan.join().unwrap();
                finish_tx.send(()).unwrap();
                (scan, reserved_during_scan, export.join().unwrap())
            });

            assert!(
                !scan.clips.iter().any(|clip| clip.size_mb == 0.0),
                "Library exposed the export's zero-byte final reservation"
            );
            assert!(
                !reserved_during_scan,
                "export publication overlapped Library enumeration"
            );
            assert_eq!(scan.clips.len(), 1);
            assert_eq!(Path::new(&scan.clips[0].path), source.as_path());
            let completed = list_clips_from_dir(dir.path().to_path_buf()).unwrap();
            assert_eq!(completed.clips.len(), if publish { 2 } else { 1 });
            if publish {
                let clip = completed
                    .clips
                    .iter()
                    .find(|clip| Path::new(&clip.path) == target)
                    .unwrap();
                assert_eq!(std::fs::read(&target).unwrap(), expected);
                assert_eq!(clip.title.as_deref(), Some("Highlight"));
                assert_eq!(clip.kind, "trim");
                assert_eq!(clip.group.as_ref().unwrap().name, "Highlights");
                assert!(clipline_storage::is_clip_owned(&target));
            } else {
                assert!(!target.exists());
            }
            assert_eq!(std::fs::read(&source).unwrap(), input);
            assert!(!clipline_storage::is_clip_owned(&source));
            assert!(!pending.exists());
        }
    }

        #[test]
        fn list_clips_uses_marker_duration_without_parsing_mp4() {
            let dir = TestDir::new("clipline-library", "list-marker-duration");
            let media = dir.path().join("media");
            let clip = media.join("broken-but-listed.mp4");
            touch_mp4(&clip);
            let markers = ClipMarkers {
                league_inputs: Vec::new(),
                bookmarks: Vec::new(),
                recording_start_s: 0.0,
                duration_s: 42.5,
                player_summary: None,
                audio_tracks: Vec::new(),
                selected_audio_track_ids: None,
                plays: Vec::new(),
                markers: vec![marker(1.0)],
                plugin_data: None,
            };
            std::fs::write(
                clip.with_extension("markers.json"),
                serde_json::to_string(&markers).unwrap(),
            )
            .unwrap();

            let clips = list_clips_from_dir(media).unwrap().clips;

            assert_eq!(clips.len(), 1);
            assert_eq!(clips[0].duration_s, Some(42.5));
            assert_eq!(clips[0].markers.as_ref().unwrap().markers.len(), 1);
        }
        #[test]
        fn list_clips_preserves_optional_league_queue_metadata() {
            let dir = TestDir::new("clipline-library", "league-queue-metadata");
            let media = dir.path().join("media");
            let session = media.join("ranked-match");
            touch_mp4(&session.join("session_1.mp4"));
            std::fs::write(
                session.join("clipline-session.json"),
                r#"{
                  "id":"league_of_legends",
                  "name":"League of Legends",
                  "queue":{"id":420,"category":"ranked-solo-duo","label":"Ranked Solo/Duo"}
                }"#,
            )
            .unwrap();

            let clips = list_clips_from_dir(media).unwrap().clips;
            let queue = clips[0]
                .game
                .as_ref()
                .and_then(|game| game.queue.as_ref())
                .expect("queue metadata should survive the library scan");
            assert_eq!(queue.id, 420);
            assert_eq!(queue.label, "Ranked Solo/Duo");
        }
        #[test]
        fn list_clips_tolerates_unknown_league_queue_category_and_future_plugin_data() {
            let dir = TestDir::new("clipline-library", "unknown-queue-future-plugin");
            let media = dir.path().join("media");
            let session = media.join("future-match");
            let clip = session.join("session_1.mp4");
            touch_mp4(&clip);
            std::fs::write(
                session.join("clipline-session.json"),
                r#"{
                  "id":"league_of_legends",
                  "name":"League of Legends",
                  "queue":{"id":9999,"category":"future-unknown-mode","label":"Future Mode"}
                }"#,
            )
            .unwrap();
            std::fs::write(
                clip.with_extension("markers.json"),
                r#"{
                  "recording_start_s": 0.0,
                  "duration_s": 30.0,
                  "selected_audio_track_ids": [],
                  "markers": [],
                  "plugin_data": { "schema_version": 99, "future": true }
                }"#,
            )
            .unwrap();

            let clips = list_clips_from_dir(media).unwrap().clips;
            let game = clips[0]
                .game
                .as_ref()
                .expect("unknown queue category must not drop session game attribution");
            assert_eq!(game.id, "league_of_legends");
            assert_eq!(game.name, "League of Legends");
            assert!(game.queue.is_none());
            let markers = clips[0].markers.as_ref().expect("markers should parse");
            assert_eq!(markers.selected_audio_track_ids, Some(Vec::new()));
            assert!(
                markers.plugin_data.is_none(),
                "list_clips gallery payload strips raw plugin_data"
            );
            assert!(clips[0].plugin_summary.is_none());

            let detail = load_clip_markers_detail(&clip).expect("detail should load");
            assert!(detail.plugin_data_v1.is_none());
            let plugin_data: serde_json::Value =
                serde_json::from_str(detail.markers.plugin_data.as_ref().unwrap().get()).unwrap();
            assert_eq!(plugin_data["schema_version"], 99);
        }
        #[test]
        fn list_clips_treats_discovered_steam_game_meta_as_opaque_strings() {
            let dir = TestDir::new("clipline-library", "discovered-steam-meta");
            let media = dir.path().join("media");
            let session = media.join("friendslop-session");
            touch_mp4(&session.join("session_1.mp4"));
            std::fs::write(
                session.join("clipline-session.json"),
                r#"{"id":"steam-427520","name":"Friendslop"}"#,
            )
            .unwrap();

            let clips = list_clips_from_dir(media).unwrap().clips;
            let game = clips[0]
                .game
                .as_ref()
                .expect("discovered Steam session meta should surface a game");
            assert_eq!(game.id, "steam-427520");
            assert_eq!(game.name, "Friendslop");
            assert!(game.queue.is_none());
        }
        #[test]
        fn local_library_scan_keeps_readable_sessions_and_warns_about_denied_children() {
            let dir = TestDir::new("clipline-library", "partial-session-scan");
            let media = dir.path().join("media");
            let readable = media.join("readable-session");
            let denied = media.join("denied-session");
            touch_mp4(&readable.join("kept.mp4"));
            std::fs::create_dir_all(&denied).unwrap();

            let result = list_clips_from_dir_with_child_reader(media, |path, session, clips| {
                if path.ends_with("denied-session") {
                    Err("access denied by test".into())
                } else {
                    push_clips_from(path, session, clips)
                }
            })
            .unwrap();

            assert_eq!(result.clips.len(), 1);
            assert_eq!(result.clips[0].name, "kept.mp4");
            assert_eq!(result.warnings.len(), 1);
            assert!(result.warnings[0].contains("denied-session"));
            assert!(result.warnings[0].contains("access denied by test"));
        }
        #[test]
        fn local_library_scan_keeps_root_failures_fatal() {
            let dir = TestDir::new("clipline-library", "missing-root-scan");
            let missing = dir.path().join("missing");

            assert!(list_clips_from_dir(missing).is_err());
        }
        #[test]
        fn list_clips_infers_audio_tracks_for_legacy_multitrack_clip() {
            let dir = TestDir::new("clipline-library", "list-infer-audio-tracks");
            let clip = dir.path().join("legacy.mp4");
            std::fs::write(&clip, two_real_opus_audio_mp4()).unwrap();

            let clips = list_clips_from_dir(dir.path().to_path_buf()).unwrap().clips;

            assert_eq!(clips[0].duration_s, None);
            let tracks = &clips[0]
                .markers
                .as_ref()
                .expect("legacy clip gets inferred audio metadata")
                .audio_tracks;
            assert_eq!(tracks.len(), 2);
            assert_eq!(tracks[0].id, "audio:0");
            assert_eq!(tracks[0].track_index, 0);
            assert_eq!(tracks[0].label, "Audio Track 1");
            assert_eq!(tracks[1].id, "audio:1");
            assert_eq!(tracks[1].track_index, 1);
            assert_eq!(tracks[1].label, "Audio Track 2");
        }
        #[test]
        fn list_clips_does_not_sweep_emptied_session_folders() {
            let dir = TestDir::new("clipline-library", "list-no-sweep-empty-session");
            let media = dir.path().join("media");
            let leftover = media.join("2026-06-13 02-31");
            std::fs::create_dir_all(&leftover).unwrap();
            std::fs::write(leftover.join("clipline-session.json"), b"{}").unwrap();
            let keep = media.join("2026-06-13 03-00").join("clip.mp4");
            touch_mp4(&keep);

            let clips = list_clips_from_dir(media).unwrap().clips;

            assert_eq!(clips.len(), 1);
            assert!(
                leftover.exists(),
                "Library listing is a read path and must not restage or delete session folders"
            );
            assert!(keep.exists());
        }
        #[test]
        fn list_clips_preserves_saved_mute_with_unknown_marker_kind() {
            let dir = TestDir::new("clipline-library", "scan-mute-unknown-marker");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, two_real_opus_audio_mp4()).unwrap();
            let sidecar = clip.with_extension("markers.json");
            std::fs::write(
                &sidecar,
                r#"{
                  "recording_start_s": 0.0,
                  "duration_s": 12.0,
                  "markers": [{ "t_s": 3.0, "kind": "SomeUnknownFutureKind", "game_id": "SomeFutureGame" }]
                }"#,
            )
            .unwrap();

            audio_selection::set_clip_audio_selection_file(&clip, Vec::new()).unwrap();

            let clips = list_clips_from_dir(dir.path().to_path_buf()).unwrap().clips;
            let markers = clips[0]
                .markers
                .as_ref()
                .expect("scan must recover saved audio selection when marker kinds are unknown");
            assert_eq!(markers.selected_audio_track_ids, Some(Vec::new()));
            assert_eq!(markers.audio_tracks.len(), 2);
            let on_disk = std::fs::read_to_string(&sidecar).unwrap();
            assert!(on_disk.contains("SomeUnknownFutureKind"));
        }
        #[test]
        fn audio_preview_share_and_upload_match_scan_track_ids_with_unknown_marker_kind() {
            let dir = TestDir::new("clipline-library", "audio-resolvers-unknown-marker");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, two_real_opus_audio_mp4()).unwrap();
            let sidecar = clip.with_extension("markers.json");
            std::fs::write(
                &sidecar,
                r#"{
                  "recording_start_s": 0.0,
                  "duration_s": 12.0,
                  "audio_tracks": [
                    { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint" },
                    { "id": "microphone", "track_index": 1, "label": "Mic", "kind": "microphone" }
                  ],
                  "selected_audio_track_ids": ["microphone"],
                  "markers": [{ "t_s": 3.0, "kind": "SomeUnknownFutureKind", "game_id": "SomeFutureGame" }]
                }"#,
            )
            .unwrap();

            let selected = vec!["microphone".to_string()];
            let clips = list_clips_from_dir(dir.path().to_path_buf()).unwrap().clips;
            let scanned = clips[0].markers.as_ref().unwrap();
            assert_eq!(scanned.selected_audio_track_ids, Some(selected.clone()));

            let preview = audio_sidecars::resolve_audio_sidecar_tracks(&clip, &selected).unwrap();
            assert_eq!(preview.len(), 1);
            assert_eq!(preview[0].audio_track_id, "microphone");
            assert_eq!(preview[0].audio_stream_index, 1);

            let share_mode = share::clipboard_share_export_mode(&clip, Some(&selected)).unwrap();
            assert_eq!(share_mode, Some(ShareAudioExportMode::Remux(vec![1])));

            let upload_markers = util::read_markers_or_audio_fallback(&clip).unwrap();
            assert_eq!(
                util::selected_audio_track_indices(&upload_markers, &selected).unwrap(),
                vec![1]
            );
        }

        #[test]
        fn list_clips_with_200_large_plugin_sidecars_emits_bounded_gallery_summaries_and_detail_loads_full_data() {
            let dir = TestDir::new("clipline-library", "bounded-gallery-200");
            let media = dir.path().join("media");
            std::fs::create_dir_all(&media).unwrap();

            // Build one ~500 KiB valid plugin_data v1 sidecar payload.
            let mut markers_arr = Vec::with_capacity(1800);
            for idx in 0..1800 {
                markers_arr.push(serde_json::json!({
                    "id": format!("k-{idx:04}"),
                    "t_s": (idx as f64) * 0.1,
                    "kind": "kill",
                    "actor": "LocalPlayer",
                    "target": format!("OpponentPlayerNameWithExtraPadding_{idx:04}_XXXXXXXXXXXX"),
                    "badges": ["Headshot", "ThroughSmoke", "Wallbang", "NoScope"],
                    "importance": 7,
                    "involves_local_player": true
                }));
            }
            let sidecar_bytes = serde_json::to_vec(&serde_json::json!({
                "recording_start_s": 0.0,
                "duration_s": 180.0,
                "markers": [],
                "plugin_data": {
                    "schema_version": 1,
                    "game_key": "cs2",
                    "game_name": "Counter-Strike 2",
                    "producer_id": "cs2",
                    "producer_version": "1.0.0",
                    "partial": false,
                    "kinds": {
                        "kill": { "category": "kill", "label": "Kill", "glyph": "✕" }
                    },
                    "markers": markers_arr,
                    "intervals": [{
                        "id": "round-1",
                        "t_start_s": 0.0,
                        "t_end_s": 120.0,
                        "title": "Round 1",
                        "subtitle": "CT win"
                    }],
                    "card": {
                        "title": "de_inferno · 18/4/3",
                        "subtitle": "CT · Counter-Strike 2",
                        "icon_ref": "asset:assets/icon.png",
                        "stats": [{ "label": "K/D/A", "value": "18/4/3" }],
                        "search_text": "de_inferno mirage cs2"
                    },
                    "facets": [
                        { "key": "map", "label": "Map", "value": "de_inferno", "value_label": "Inferno" }
                    ]
                }
            }))
            .unwrap();
            assert!(
                sidecar_bytes.len() > 400 * 1024,
                "fixture sidecar should be ~500 KiB, got {} B",
                sidecar_bytes.len()
            );

            let mut total_raw_sidecars = 0usize;
            let mut first_clip = PathBuf::new();
            for i in 0..200 {
                let clip = media.join(format!("clip_{i:03}.mp4"));
                touch_mp4(&clip);
                std::fs::write(clip.with_extension("markers.json"), &sidecar_bytes).unwrap();
                total_raw_sidecars += sidecar_bytes.len();
                if i == 0 {
                    first_clip = clip;
                }
            }

            let scan = list_clips_from_dir(media).unwrap();
            assert_eq!(scan.clips.len(), 200);
            let ipc_bytes = serde_json::to_vec(&scan).unwrap().len();
            assert!(
                ipc_bytes * 20 < total_raw_sidecars,
                "gallery IPC payload ({ipc_bytes} B) must be << raw sidecar sum ({total_raw_sidecars} B)"
            );
            for clip in &scan.clips {
                assert!(
                    clip.markers.as_ref().unwrap().plugin_data.is_none(),
                    "gallery ClipInfo must not carry raw plugin_data"
                );
                let summary = clip.plugin_summary.as_ref().expect("bounded plugin summary");
                assert_eq!(summary.marker_count, 1800);
                assert_eq!(summary.ticks.len(), MAX_GALLERY_PREVIEW_TICKS);
                assert_eq!(summary.ticks[0].category, "kill");
                assert_eq!(summary.interval_count, 1);
                assert!(summary.has_detail);
                assert_eq!(summary.facets.len(), 1);
                // No producer asset policy ships in this binary, so `asset:` refs
                // fall back to the glyph instead of resolving to bytes.
                assert!(summary
                    .card
                    .as_ref()
                    .and_then(|c| c.icon_ref.as_deref())
                    .is_none());
            }

            let detail = load_clip_markers_detail(&first_clip).expect("detail loaded");
            let v1 = detail.plugin_data_v1.expect("full PluginDataV1");
            assert_eq!(v1.markers.len(), 1800);
            assert_eq!(v1.intervals.len(), 1);
        }

        #[test]
        fn standalone_interval_only_clip_with_unregistered_producer_resolves_game_attribution() {
            let dir = TestDir::new("clipline-library", "standalone-unregistered-plugin");
            let media = dir.path().join("media");
            std::fs::create_dir_all(&media).unwrap();
            let clip = media.join("moved_cs2_clip.mp4");
            touch_mp4(&clip);
            // Moved away from clipline-session.json; producer_id is unregistered; zero point markers.
            std::fs::write(
                clip.with_extension("markers.json"),
                serde_json::json!({
                    "recording_start_s": 0.0,
                    "duration_s": 40.0,
                    "markers": [],
                    "plugin_data": {
                        "schema_version": 1,
                        "game_key": "cs2",
                        "game_name": "Counter-Strike 2",
                        "producer_id": "uninstalled_cs2_plugin",
                        "producer_version": "0.9.0",
                        "intervals": [{
                            "id": "round-4",
                            "t_start_s": 5.0,
                            "t_end_s": 35.0,
                            "title": "Round 4",
                            "image_ref": "asset:assets/icon.png",
                            "url": "https://example.com/round/4"
                        }]
                    }
                })
                .to_string(),
            )
            .unwrap();

            let clips = list_clips_from_dir(media).unwrap().clips;
            let game = clips[0]
                .game
                .as_ref()
                .expect("standalone interval-only clip must resolve game attribution");
            assert_eq!(game.id, "cs2");
            assert_eq!(game.name, "Counter-Strike 2");

            let detail = load_clip_markers_detail(&clip).expect("detail");
            let v1 = detail.plugin_data_v1.expect("v1");
            // Unregistered producer -> image_ref falls back cleanly to None (glyph/text fallback),
            // while safe https:// link remains available.
            assert_eq!(v1.intervals[0].image_ref, None);
            assert_eq!(
                v1.intervals[0].url.as_deref(),
                Some("https://example.com/round/4")
            );
        }

        #[test]
        fn get_clip_markers_blocks_native_cdns_unsafe_urls_and_uninstalled_assets_on_cs2_sidecars() {
            let dir = TestDir::new("clipline-library", "cs2-asset-sanitization");
            let media = dir.path().join("media");
            std::fs::create_dir_all(&media).unwrap();
            let clip = media.join("cs2_clip.mp4");
            touch_mp4(&clip);
            std::fs::write(
                clip.with_extension("markers.json"),
                serde_json::json!({
                    "recording_start_s": 0.0,
                    "duration_s": 30.0,
                    "markers": [],
                    "plugin_data": {
                        "schema_version": 1,
                        "game_key": "cs2",
                        "game_name": "Counter-Strike 2",
                        "producer_id": "cs2",
                        "producer_version": "1.0.0",
                        "kinds": {
                            "kill": {
                                "category": "kill",
                                "label": "Kill",
                                "glyph": "✕",
                                "icon_ref": "https://ddragon.leagueoflegends.com/cdn/14.1.1/img/champion/Ahri.png"
                            },
                            "bomb": {
                                "category": "objective",
                                "label": "Bomb",
                                "glyph": "◆",
                                "icon_ref": "asset:assets/icon.png"
                            }
                        },
                        "intervals": [{
                            "id": "round-1",
                            "t_start_s": 0.0,
                            "t_end_s": 25.0,
                            "title": "Round 1",
                            "image_ref": "https://assets.ppy.sh/beatmaps/1/covers/cover.jpg",
                            "url": "javascript:alert(1)"
                        }]
                    }
                })
                .to_string(),
            )
            .unwrap();

            let detail = load_clip_markers_detail(&clip).expect("detail");
            let v1 = detail.plugin_data_v1.expect("v1");
            assert_eq!(v1.kinds["kill"].icon_ref, None, "League CDN blocked for CS2");
            assert_eq!(
                v1.kinds["bomb"].icon_ref, None,
                "uninstalled producers resolve no asset: refs (glyph fallback)"
            );
            assert_eq!(v1.intervals[0].image_ref, None, "osu! CDN blocked for CS2");
            assert_eq!(v1.intervals[0].url, None, "javascript: URL blocked");
        }

        #[test]
        fn summarize_plugin_data_preserves_32_facets_and_blocks_reserved_or_malformed_keys() {
            let mut facets: Vec<serde_json::Value> = (0..32)
                .map(|i| {
                    serde_json::json!({
                        "key": format!("facet_{i}"),
                        "label": format!("Facet {i}"),
                        "value": format!("val_{i}"),
                        "value_label": format!("Value {i}")
                    })
                })
                .collect();
            let raw_32 = serde_json::value::RawValue::from_string(
                serde_json::json!({
                    "schema_version": 1,
                    "game_key": "cs2",
                    "game_name": "Counter-Strike 2",
                    "producer_id": "cs2",
                    "producer_version": "1.0.0",
                    "facets": facets
                })
                .to_string(),
            )
            .unwrap();
            let markers_32 = ClipMarkers {
                recording_start_s: 0.0,
                duration_s: 20.0,
                markers: Vec::new(),
                plays: Vec::new(),
                player_summary: None,
                league_inputs: Vec::new(),
                bookmarks: Vec::new(),
                audio_tracks: Vec::new(),
                selected_audio_track_ids: None,
                plugin_data: Some(raw_32),
            };
            let summary_32 = summarize_plugin_data(Some(&markers_32)).expect("summary");
            assert_eq!(
                summary_32.facets.len(),
                32,
                "gallery summary must preserve up to DEFAULT_MAX_PLUGIN_FACETS (32) facets without truncating at 16"
            );

            // Spoofed native prefixes and invalid/markup facet keys are filtered out.
            facets = vec![
                serde_json::json!({"key": "lol-type", "label": "Spoof", "value": "aram", "value_label": "ARAM"}),
                serde_json::json!({"key": "loltype", "label": "Spoof2", "value": "aram", "value_label": "ARAM"}),
                serde_json::json!({"key": "bad key:1", "label": "Bad", "value": "x", "value_label": "X"}),
                serde_json::json!({"key": "map", "label": "<script>", "value": "de_mirage", "value_label": "Mirage"}),
                serde_json::json!({"key": "map", "label": "Map", "value": "de_mirage", "value_label": "Mirage"}),
                serde_json::json!({"key": "team", "label": "Team", "value": "CT", "value_label": "CT"}),
            ];
            let raw_mixed = serde_json::value::RawValue::from_string(
                serde_json::json!({
                    "schema_version": 1,
                    "game_key": "cs2",
                    "game_name": "Counter-Strike 2",
                    "producer_id": "cs2",
                    "producer_version": "1.0.0",
                    "facets": facets
                })
                .to_string(),
            )
            .unwrap();
            let markers_mixed = ClipMarkers {
                plugin_data: Some(raw_mixed),
                ..markers_32
            };
            let summary_mixed = summarize_plugin_data(Some(&markers_mixed)).expect("summary");
            let keys: Vec<&str> = summary_mixed.facets.iter().map(|f| f.key.as_str()).collect();
            assert_eq!(keys, vec!["map", "team"]);
        }

        #[test]
        fn mixed_standalone_sidecar_prefers_plugin_data_v1_identity_over_legacy_markers() {
            let dir = TestDir::new("clipline-library", "mixed-v1-precedence");
            let media = dir.path().join("media");
            std::fs::create_dir_all(&media).unwrap();
            let mixed_clip = media.join("mixed_cs2.mp4");
            touch_mp4(&mixed_clip);
            std::fs::write(
                mixed_clip.with_extension("markers.json"),
                serde_json::json!({
                    "recording_start_s": 0.0,
                    "duration_s": 30.0,
                    "markers": [{
                        "t_s": 5.0,
                        "game_id": "LeagueOfLegends",
                        "kind": "ChampionKill",
                        "actor": "Dain",
                        "victim": "Enemy",
                        "assisters": [],
                        "subtype": null,
                        "game_time_s": 120.0,
                        "recording_offset_s": 5.0,
                        "importance": 7,
                        "involves_local_player": true
                    }],
                    "plugin_data": {
                        "schema_version": 1,
                        "game_key": "cs2",
                        "game_name": "Counter-Strike 2",
                        "producer_id": "uninstalled_cs2_plugin",
                        "producer_version": "1.2.0",
                        "intervals": [{
                            "id": "round-1",
                            "t_start_s": 1.0,
                            "t_end_s": 25.0,
                            "title": "Round 1"
                        }]
                    }
                })
                .to_string(),
            )
            .unwrap();

            let unknown_clip = media.join("unknown_arena.mp4");
            touch_mp4(&unknown_clip);
            std::fs::write(
                unknown_clip.with_extension("markers.json"),
                serde_json::json!({
                    "recording_start_s": 0.0,
                    "duration_s": 20.0,
                    "markers": [],
                    "plugin_data": {
                        "schema_version": 1,
                        "game_key": "custom_arena",
                        "game_name": "Custom Arena",
                        "producer_id": "custom_arena_plugin",
                        "producer_version": "0.1.0",
                        "card": { "title": "Arena Match" }
                    }
                })
                .to_string(),
            )
            .unwrap();

            let clips = list_clips_from_dir(media).unwrap().clips;
            let mixed = clips
                .iter()
                .find(|c| c.name == "mixed_cs2.mp4")
                .expect("mixed clip");
            let mixed_game = mixed.game.as_ref().expect("mixed game");
            assert_eq!(mixed_game.id, "cs2");
            assert_eq!(mixed_game.name, "Counter-Strike 2");
            assert_eq!(
                mixed
                    .plugin_summary
                    .as_ref()
                    .map(|s| s.producer_id.as_str()),
                Some("uninstalled_cs2_plugin")
            );

            let unknown = clips
                .iter()
                .find(|c| c.name == "unknown_arena.mp4")
                .expect("unknown clip");
            let unknown_game = unknown.game.as_ref().expect("unknown game");
            assert_eq!(unknown_game.id, "custom_arena");
            assert_eq!(unknown_game.name, "Custom Arena");
            assert_eq!(
                unknown
                    .plugin_summary
                    .as_ref()
                    .map(|s| s.producer_id.as_str()),
                Some("custom_arena_plugin")
            );
        }
}

use super::*;

pub struct StorageSettings {
    quota_bytes: Mutex<Option<u64>>,
    media_dir: Mutex<PathBuf>,
}

#[derive(Clone, Default)]
pub struct ClipboardExportState {
    generation: Arc<AtomicU64>,
}

impl ClipboardExportState {
    pub(crate) fn begin(&self) -> ExportJob {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        ExportJob {
            generation,
            current: Arc::clone(&self.generation),
        }
    }

    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}

#[derive(Default)]
pub struct GroupCompilationState(ClipboardExportState);

impl GroupCompilationState {
    pub(crate) fn begin(&self) -> ExportJob {
        self.0.begin()
    }

    pub fn cancel(&self) {
        self.0.cancel();
    }
}

pub(crate) struct ExportJob {
    pub(crate) generation: u64,
    pub(crate) current: Arc<AtomicU64>,
}

impl ExportJob {
    pub(crate) fn is_cancelled(&self) -> bool {
        self.current.load(Ordering::Acquire) != self.generation
    }

    pub(crate) fn ensure_active(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err("shareable clipboard export cancelled".into())
        } else {
            Ok(())
        }
    }
}

impl StorageSettings {
    pub fn new(quota_bytes: Option<u64>, media_dir: PathBuf) -> Self {
        Self {
            quota_bytes: Mutex::new(quota_bytes),
            media_dir: Mutex::new(media_dir),
        }
    }

    pub fn quota_bytes(&self) -> Option<u64> {
        match self.quota_bytes.lock() {
            Ok(q) => *q,
            Err(e) => {
                tracing::error!(event = "storage_quota_lock_poisoned", error = %e);
                None
            }
        }
    }

    pub fn set_quota_bytes(&self, quota_bytes: Option<u64>) {
        match self.quota_bytes.lock() {
            Ok(mut q) => *q = quota_bytes,
            Err(e) => tracing::error!(event = "storage_quota_set_lock_poisoned", error = %e),
        }
    }

    pub fn media_dir(&self) -> PathBuf {
        match self.media_dir.lock() {
            Ok(dir) => dir.clone(),
            Err(e) => {
                tracing::error!(event = "media_directory_lock_poisoned", error = %e);
                default_clips_dir()
            }
        }
    }

    pub fn set_media_dir(&self, media_dir: PathBuf) {
        match self.media_dir.lock() {
            Ok(mut dir) => *dir = media_dir,
            Err(e) => tracing::error!(event = "media_directory_set_lock_poisoned", error = %e),
        }
    }
}

fn deserialize_optional_league_queue_lenient<'de, D>(
    deserializer: D,
) -> Result<Option<clipline_lol::LeagueQueue>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw: Option<serde_json::Value> = serde::Deserialize::deserialize(deserializer)?;
    Ok(raw.and_then(|value| serde_json::from_value(value).ok()))
}

/// The game a clip's session folder is attributed to (see
/// `clipline-session.json`). Drives the library's per-clip game icon.
#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct ClipGame {
    pub id: String,
    pub name: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_league_queue_lenient"
    )]
    pub queue: Option<clipline_lol::LeagueQueue>,
}

/// Compact timeline tick projected from `plugin_data` v1 markers so gallery
/// cards can tint preview ticks on initial scan without loading full detail.
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct PluginPreviewTick {
    pub t_s: f64,
    pub category: String,
}

/// Bounded gallery summary extracted from `plugin_data` v1 so `list_clips`
/// never ships full marker/interval arrays across IPC.
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
pub struct PluginClipSummary {
    pub schema_version: u32,
    pub game_key: String,
    pub game_name: String,
    pub producer_id: String,
    pub producer_version: String,
    pub partial: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<clipline_events::CardSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facets: Vec<clipline_events::StoredFacet>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ticks: Vec<PluginPreviewTick>,
    pub marker_count: usize,
    pub interval_count: usize,
    pub has_detail: bool,
}

/// Full clip markers detail returned on Review open via `get_clip_markers`.
#[derive(serde::Serialize)]
pub struct ClipMarkersDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub combo_lookback_s: Option<f64>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub combo_blocks: ComboBlocks,
    pub combo_outdated: bool,
    pub markers: ClipMarkers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_data_v1: Option<clipline_events::PluginDataV1>,
}

#[derive(serde::Serialize)]
pub struct ClipInfo {
    pub path: String,
    pub name: String,
    pub title: Option<String>,
    pub kind: String,
    /// User favorite; favorites are never auto-deleted by quota GC.
    pub favorite: bool,
    /// Session folder name; None for legacy clips at the library root.
    pub session: Option<String>,
    pub size_mb: f64,
    pub modified_unix: u64,
    pub duration_s: Option<f64>,
    pub markers: Option<ClipMarkers>,
    #[serde(default)]
    pub has_combo: bool,
    /// Compact summary extracted from `plugin_data` v1 for gallery cards/filtering.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_summary: Option<PluginClipSummary>,
    /// Game this clip's session belongs to, if recorded under a detected game.
    pub game: Option<ClipGame>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<ClipGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_group_fingerprint: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ClipGroup {
    pub name: String,
    pub order: u32,
}

#[derive(serde::Serialize)]
pub struct LocalClipScan {
    pub clips: Vec<ClipInfo>,
    pub warnings: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct StorageInfo {
    pub clip_count: usize,
    pub total_bytes: u64,
    pub quota_bytes: Option<u64>,
    pub over_quota: bool,
}

#[derive(serde::Serialize)]
pub struct ExportedClipInfo {
    pub path: String,
    pub name: String,
    pub size_mb: f64,
    pub modified_unix: u64,
    pub requested_start_s: f64,
    pub requested_end_s: f64,
    pub aligned_start_s: f64,
    pub aligned_end_s: f64,
    pub duration_s: f64,
    pub markers: Option<ClipMarkers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_summary: Option<PluginClipSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<ClipGroup>,
}

#[derive(serde::Serialize)]
pub struct RenamedClipInfo {
    pub old_path: String,
    pub path: String,
    pub name: String,
    pub title: Option<String>,
    pub kind: String,
}

#[derive(serde::Serialize)]
pub struct SetClipFavoriteInfo {
    pub path: String,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ShareAudioExportMode {
    Remux(Vec<u32>),
    Mix(Vec<u32>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShareVideoExportMode {
    Copy,
    Encode {
        encoder: String,
        backend: EncoderBackend,
    },
}

pub(crate) const SHARE_H264_BITRATE_BPS: u32 = 8_000_000;
pub(crate) const SHARE_H264_BUFSIZE_BITS: u64 = 16_000_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_and_compilation_cancel_independently() {
        let clipboard = ClipboardExportState::default();
        let compilation = GroupCompilationState::default();
        let copy = clipboard.begin();
        let compile = compilation.begin();
        assert!(!copy.is_cancelled());
        clipboard.cancel();
        assert!(!compile.is_cancelled());
        let next_copy = clipboard.begin();
        compilation.cancel();
        assert!(compile.is_cancelled());
        assert!(!next_copy.is_cancelled());
    }

    #[test]
    fn clipboard_export_generation_cancels_only_existing_jobs() {
        let state = ClipboardExportState::default();
        let first = state.begin();
        assert!(!first.is_cancelled());

            state.cancel();
            assert!(first.is_cancelled());

            let second = state.begin();
            assert!(!second.is_cancelled());
            state.cancel();
            assert!(second.is_cancelled());
        }
}

//! Data model types for persisted settings: capture, audio, video quality,
//! replay storage. Each type owns its `Default`, serde defaults, and pure
//! conversion methods. Field-extractor-based loading lives here because the
//! types own their field mapping; the extractors themselves are in
//! `super::persistence`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::service::{
    AudioChannelMode, AudioOptions, CaptureRegion, OutputResolution, OutputResolutionBounds,
    PlaybackSource, ReplayStorageOptions,
};

use super::persistence::{
    bool_field, clamp_u32, deserialize_field, f64_field, i32_field, integer_field,
    normalize_replay_cache_dir, optional_string_field, replay_cache_quota_bytes_from_gb,
};
use super::validation::{
    MAX_AUDIO_VOLUME, MAX_BITRATE_MBPS, MAX_CAPTURE_REGION_SIDE, MAX_EXACT_FPS,
    MIN_ADVANCED_OUTPUT_HEIGHT, MIN_ADVANCED_OUTPUT_WIDTH, MIN_BITRATE_MBPS,
    MIN_CAPTURE_REGION_SIDE, MIN_EXACT_FPS,
};

pub const MAX_ICON_DATA_URL_LEN: usize = 256 * 1024;

fn default_enabled() -> bool {
    true
}

fn default_volume() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CaptureMode {
    PrimaryMonitor,
    DisplayMonitor,
    WindowTitle,
    DisplayRegion,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CaptureRegionSettings {
    pub display_id: Option<String>,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Default for CaptureRegionSettings {
    fn default() -> Self {
        Self {
            display_id: None,
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }
    }
}

impl CaptureRegionSettings {
    pub(crate) fn load_from_value(value: Option<&Value>) -> Self {
        let defaults = Self::default();
        let Some(object) = value.and_then(Value::as_object) else {
            return defaults;
        };

        Self {
            display_id: optional_string_field(object, "display_id").unwrap_or(defaults.display_id),
            x: i32_field(object, "x").unwrap_or(defaults.x),
            y: i32_field(object, "y").unwrap_or(defaults.y),
            width: integer_field(object, "width")
                .map(|value| clamp_u32(value, MIN_CAPTURE_REGION_SIDE, MAX_CAPTURE_REGION_SIDE))
                .unwrap_or(defaults.width),
            height: integer_field(object, "height")
                .map(|value| clamp_u32(value, MIN_CAPTURE_REGION_SIDE, MAX_CAPTURE_REGION_SIDE))
                .unwrap_or(defaults.height),
        }
    }

    pub fn to_service_region(&self) -> CaptureRegion {
        CaptureRegion {
            display_id: self.display_id.clone(),
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AudioSettings {
    #[serde(default = "default_enabled")]
    pub output_enabled: bool,
    #[serde(default = "default_playback_sources")]
    pub playback_sources: Vec<PlaybackSource>,
    #[serde(default)]
    pub mic_enabled: bool,
    #[serde(default)]
    pub mic_device_id: Option<String>,
    #[serde(default = "default_volume")]
    pub mic_volume: f64,
    #[serde(default)]
    pub mic_channels: AudioChannelMode,
}

fn default_playback_sources() -> Vec<PlaybackSource> {
    vec![PlaybackSource::default()]
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            output_enabled: true,
            playback_sources: default_playback_sources(),
            mic_enabled: false,
            mic_device_id: None,
            mic_volume: 1.0,
            mic_channels: AudioChannelMode::Mono,
        }
    }
}

impl AudioSettings {
    pub(crate) fn load_from_value(value: Option<&Value>) -> Self {
        let defaults = Self::default();
        let Some(object) = value.and_then(Value::as_object) else {
            return defaults;
        };

        let legacy_device_id = optional_string_field(object, "output_device_id")
            .flatten()
            .filter(|id| !id.trim().is_empty());
        let legacy_volume = f64_field(object, "output_volume")
            .map(|value| value.clamp(0.0, MAX_AUDIO_VOLUME))
            .unwrap_or(1.0);
        let playback_sources = match object.get("playback_sources") {
            Some(value) => serde_json::from_value(value.clone()).unwrap_or_else(|_| {
                vec![PlaybackSource {
                    device_id: Some("\0".into()),
                    label: String::new(),
                    volume: 1.0,
                }]
            }),
            None => vec![PlaybackSource {
                device_id: legacy_device_id,
                label: "Output Audio".into(),
                volume: legacy_volume,
            }],
        };

        Self {
            output_enabled: bool_field(object, "output_enabled").unwrap_or(defaults.output_enabled),
            playback_sources,
            mic_enabled: bool_field(object, "mic_enabled").unwrap_or(defaults.mic_enabled),
            mic_device_id: optional_string_field(object, "mic_device_id")
                .unwrap_or(defaults.mic_device_id),
            mic_volume: f64_field(object, "mic_volume")
                .map(|value| value.clamp(0.0, MAX_AUDIO_VOLUME))
                .unwrap_or(defaults.mic_volume),
            mic_channels: deserialize_field(object, "mic_channels")
                .unwrap_or(defaults.mic_channels),
        }
    }

    pub fn to_service_options(&self) -> AudioOptions {
        AudioOptions {
            output_enabled: self.output_enabled,
            playback_sources: self.playback_sources.clone(),
            mic_enabled: self.mic_enabled,
            mic_device_id: self
                .mic_device_id
                .clone()
                .filter(|id| !id.trim().is_empty()),
            mic_volume: self.mic_volume,
            mic_channels: self.mic_channels,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct AdvancedRecordingSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_advanced_output_width")]
    pub output_width: u32,
    #[serde(default = "default_advanced_output_height")]
    pub output_height: u32,
    #[serde(default = "default_advanced_bitrate_mbps")]
    pub bitrate_mbps: f64,
    #[serde(default = "default_advanced_fps")]
    pub fps: u32,
}

fn default_advanced_output_width() -> u32 {
    1920
}

fn default_advanced_output_height() -> u32 {
    1080
}

fn default_advanced_bitrate_mbps() -> f64 {
    12.0
}

fn default_advanced_fps() -> u32 {
    60
}

impl Default for AdvancedRecordingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            output_width: default_advanced_output_width(),
            output_height: default_advanced_output_height(),
            bitrate_mbps: default_advanced_bitrate_mbps(),
            fps: default_advanced_fps(),
        }
    }
}

impl AdvancedRecordingSettings {
    pub(crate) fn load_from_value(value: Option<&Value>) -> Self {
        let defaults = Self::default();
        let Some(object) = value.and_then(Value::as_object) else {
            return defaults;
        };

        Self {
            enabled: bool_field(object, "enabled").unwrap_or(defaults.enabled),
            output_width: integer_field(object, "output_width")
                .map(repair_advanced_output_width)
                .unwrap_or(defaults.output_width),
            output_height: integer_field(object, "output_height")
                .map(repair_advanced_output_height)
                .unwrap_or(defaults.output_height),
            bitrate_mbps: f64_field(object, "bitrate_mbps")
                .map(repair_bitrate_mbps)
                .unwrap_or(defaults.bitrate_mbps),
            fps: integer_field(object, "fps")
                .map(repair_exact_fps)
                .unwrap_or(defaults.fps),
        }
    }

    pub(crate) fn repaired(self) -> Self {
        Self {
            enabled: self.enabled,
            output_width: repair_advanced_output_width(i64::from(self.output_width)),
            output_height: repair_advanced_output_height(i64::from(self.output_height)),
            bitrate_mbps: repair_bitrate_mbps(self.bitrate_mbps),
            fps: repair_exact_fps(i64::from(self.fps)),
        }
    }

    pub fn output_bounds(self) -> Option<OutputResolutionBounds> {
        self.enabled.then_some(OutputResolutionBounds {
            width: self.output_width,
            height: self.output_height,
        })
    }
}

fn repair_output_dimension(value: i64, min: u32) -> u32 {
    let value = clamp_u32(value, min, MAX_CAPTURE_REGION_SIDE);
    if value.is_multiple_of(2) {
        value
    } else {
        value.saturating_add(1).min(MAX_CAPTURE_REGION_SIDE)
    }
}

fn repair_advanced_output_width(value: i64) -> u32 {
    repair_output_dimension(value, MIN_ADVANCED_OUTPUT_WIDTH)
}

fn repair_advanced_output_height(value: i64) -> u32 {
    repair_output_dimension(value, MIN_ADVANCED_OUTPUT_HEIGHT)
}

fn repair_bitrate_mbps(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(MIN_BITRATE_MBPS, MAX_BITRATE_MBPS)
    } else {
        default_advanced_bitrate_mbps()
    }
}

fn repair_exact_fps(value: i64) -> u32 {
    clamp_u32(value, MIN_EXACT_FPS, MAX_EXACT_FPS)
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoRateControl {
    #[default]
    Variable,
    Constant,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoQuality {
    Compact,
    #[default]
    Balanced,
    Sharp,
    Maximum,
}

impl VideoQuality {
    pub fn bitrate_mbps(self, resolution: OutputResolution) -> f64 {
        let table = match resolution {
            OutputResolution::Source | OutputResolution::P1440 => [6.0, 12.0, 24.0, 40.0],
            OutputResolution::P1080 => [4.0, 8.0, 16.0, 24.0],
            OutputResolution::P720 => [2.5, 5.0, 8.0, 12.0],
            OutputResolution::P480 => [1.5, 3.0, 5.0, 8.0],
        };
        match self {
            Self::Compact => table[0],
            Self::Balanced => table[1],
            Self::Sharp => table[2],
            Self::Maximum => table[3],
        }
    }

    /// Calibrated quality target on the 0..=100 Media Foundation scale for
    /// quality-targeted VBR mode (empirically tuned on AMD RX 6700 XT).
    pub fn vbr_quality(self) -> u8 {
        match self {
            Self::Compact => 35,
            Self::Balanced => 50,
            Self::Sharp => 68,
            Self::Maximum => 85,
        }
    }
}

/// Map an Advanced-mode bitrate target + encoded dimensions to a calibrated 0..=100
/// VBR quality target so Variable mode still shrinks quiet scenes while
/// honoring the user's chosen bitrate scale.
pub(crate) fn vbr_quality_for_advanced(bitrate_mbps: f64, width: u32, height: u32) -> u8 {
    let pixels = u64::from(width) * u64::from(height);
    let bitrates = if pixels <= 854 * 480 {
        [1.5, 3.0, 5.0, 8.0]
    } else if pixels <= 1280 * 720 {
        [2.5, 5.0, 8.0, 12.0]
    } else if pixels <= 1920 * 1080 {
        [4.0, 8.0, 16.0, 24.0]
    } else {
        [6.0, 12.0, 24.0, 40.0]
    };
    let qualities = [35.0_f64, 50.0, 68.0, 85.0];
    let mbps = if bitrate_mbps.is_finite() {
        bitrate_mbps
    } else {
        bitrates[1]
    };
    let raw = if mbps <= bitrates[0] {
        let ratio = (mbps / bitrates[0]).clamp(0.0, 1.0);
        20.0 + ratio * (qualities[0] - 20.0)
    } else if mbps >= bitrates[3] {
        let extra = ((mbps - bitrates[3]) / bitrates[3]).clamp(0.0, 1.0);
        qualities[3] + extra * (95.0 - qualities[3])
    } else {
        let seg = if mbps <= bitrates[1] {
            0
        } else if mbps <= bitrates[2] {
            1
        } else {
            2
        };
        let t = (mbps - bitrates[seg]) / (bitrates[seg + 1] - bitrates[seg]);
        qualities[seg] + t * (qualities[seg + 1] - qualities[seg])
    };
    raw.round().clamp(20.0, 95.0) as u8
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReplayStorageMode {
    #[default]
    Memory,
    Disk,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplayStorageSettings {
    #[serde(default)]
    pub mode: ReplayStorageMode,
    #[serde(default)]
    pub disk_dir: String,
    #[serde(default = "default_replay_cache_quota_gb")]
    pub disk_quota_gb: f64,
    #[serde(default)]
    pub disk_acknowledged: bool,
}

fn default_replay_cache_quota_gb() -> f64 {
    super::DEFAULT_REPLAY_CACHE_QUOTA_GB
}

impl Default for ReplayStorageSettings {
    fn default() -> Self {
        Self {
            mode: ReplayStorageMode::Memory,
            disk_dir: super::persistence::local_cache_base()
                .join("replay-cache")
                .display()
                .to_string(),
            disk_quota_gb: default_replay_cache_quota_gb(),
            disk_acknowledged: false,
        }
    }
}

impl ReplayStorageSettings {
    pub fn to_service_options(&self) -> Result<ReplayStorageOptions, String> {
        match self.mode {
            ReplayStorageMode::Memory => Ok(ReplayStorageOptions::Memory),
            ReplayStorageMode::Disk => Ok(ReplayStorageOptions::Disk {
                dir: normalize_replay_cache_dir(&self.disk_dir)?,
                quota_bytes: replay_cache_quota_bytes_from_gb(self.disk_quota_gb)?,
            }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CustomGameSettings {
    pub id: String,
    /// Previous persisted ids retained only to resolve historical session icons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub legacy_ids: Vec<String>,
    pub name: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub exe_name: String,
    #[serde(default)]
    pub process_path: Option<String>,
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub recording_mode: super::games::GameRecordingMode,
    #[serde(default)]
    pub icon: Option<String>,
}

impl CustomGameSettings {
    pub fn normalize(&mut self) {
        self.id = self.id.trim().to_string();
        self.legacy_ids = std::mem::take(&mut self.legacy_ids)
            .into_iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty() && id.len() <= 256)
            .fold(Vec::new(), |mut ids, id| {
                if !ids.contains(&id) && ids.len() < 8 {
                    ids.push(id);
                }
                ids
            });
        self.name = self.name.trim().to_string();
        self.exe_name = self.exe_name.trim().to_string();
        self.window_title = self.window_title.trim().to_string();
        self.process_path = self
            .process_path
            .take()
            .map(|path| path.trim().to_string())
            .filter(|path| !path.is_empty());
        self.icon = self
            .icon
            .take()
            .filter(|icon| icon.starts_with("data:image/") && icon.len() <= MAX_ICON_DATA_URL_LEN);
    }

    pub fn has_match_identity(&self) -> bool {
        !self.exe_name.trim().is_empty()
            || self
                .process_path
                .as_deref()
                .is_some_and(|path| !path.trim().is_empty())
            || !self.window_title.trim().is_empty()
    }
}

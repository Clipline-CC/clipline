mod markers;
mod plugin_data;
mod schema;
mod sidecar;
mod sync;

pub use markers::{
    trim_combo, MAX_LEAGUE_INPUTS,
    ClipAudioTrack, ClipBookmark, ClipMarker, ClipMarkers, ClipPlay, LeagueAction, LeagueInput, MarkerLog, PlayerItem,
    PlayerParticipant, PlayerSummary, PlayerSummonerSpell,
};
pub use plugin_data::{
    crop_plugin_data_v1, encode_plugin_data_v1, fit_plugin_data_to_budget, parse_plugin_data,
    validate_recording_time, CardSummary, FieldUpdate, MarkerAllegiance, MarkerKindDef,
    MetadataGroup, MetadataIconItem, ParsedPluginData, PluginDataBudget, PluginDataV1,
    PluginInterval, PluginIntervalUpsert, PluginLogOp, PluginMarker, PluginMarkerLog,
    PluginMarkerUpsert, PluginProducerMeta, PluginSnapshotUpdate, PluginStat, StoredFacet,
    DEFAULT_CLOCK_SKEW_TOLERANCE_S, DEFAULT_MAX_PLUGIN_FACETS, DEFAULT_MAX_PLUGIN_IMAGES, DEFAULT_MAX_PLUGIN_INTERVALS,
    DEFAULT_MAX_PLUGIN_KINDS, DEFAULT_MAX_PLUGIN_MARKERS, DEFAULT_MAX_PLUGIN_METADATA_GROUPS,
    DEFAULT_MAX_TOTAL_SIDECAR_BYTES, MAX_PLUGIN_DATA_BYTES, PLUGIN_DATA_SCHEMA_VERSION_V1,
};
pub use schema::{is_review_event, EventKind, GameEvent, GameId};
pub use sidecar::{
    crop_markers, crop_play, extract_audio_metadata, has_marker_sidecar_content,
    patch_json_object_bytes, patch_marker_sidecar_bytes, AudioSidecarView, JsonObjectPatch,
};
pub use sync::{recording_offset_s, ClockAnchor, ClockSyncError};

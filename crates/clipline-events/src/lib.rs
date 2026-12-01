mod markers;
mod schema;
mod sidecar;
mod sync;

pub use markers::{
    ClipAudioTrack, ClipBookmark, ClipMarker, ClipMarkers, ClipPlay, MarkerLog, PlayerItem,
    PlayerParticipant, PlayerSummary, PlayerSummonerSpell,
};
pub use schema::{is_review_event, EventKind, GameEvent, GameId};
pub use sidecar::{
    crop_markers, crop_play, extract_audio_metadata, has_marker_sidecar_content,
    patch_json_object_bytes, patch_marker_sidecar_bytes, AudioSidecarView, JsonObjectPatch,
};
pub use sync::{recording_offset_s, ClockAnchor, ClockSyncError};

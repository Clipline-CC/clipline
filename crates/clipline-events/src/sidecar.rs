//! Platform-neutral sidecar JSON patching, checked audio-metadata extraction,
//! and trim-range projection helpers.
//!
//! In-place sidecar writers patch only the JSON keys they own so unknown
//! top-level fields, nested fields (such as future `bookmarks[].label`), and
//! opaque `plugin_data` sections survive round trips untouched. Derivative
//! trims project only time-bearing sections whose semantics are understood and
//! drop opaque `plugin_data`.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::markers::{ClipAudioTrack, ClipBookmark, ClipMarker, ClipMarkers, ClipPlay};

/// Narrow typed view of a `.markers.json` sidecar's audio metadata.
///
/// Parsed independently of `markers`, `plays`, `player_summary`, and
/// `plugin_data` so unsupported or malformed future plugin sections never hide
/// an explicit audio mute (`selected_audio_track_ids: []`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AudioSidecarView {
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub audio_tracks: Vec<ClipAudioTrack>,
    #[serde(default)]
    pub selected_audio_track_ids: Option<Vec<String>>,
}

/// Extract audio selection metadata from raw `.markers.json` bytes without
/// failing on unsupported `plugin_data` or unrelated marker fields.
///
/// Returns `Err` if the bytes are not valid UTF-8/JSON, not a JSON object, or
/// if the audio metadata fields themselves are malformed.
pub fn extract_audio_metadata(bytes: &[u8]) -> Result<AudioSidecarView, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|error| format!("parse audio metadata: {error}"))?;
    if !value.is_object() {
        return Err("parse audio metadata: expected JSON object".into());
    }
    serde_json::from_value(value).map_err(|error| format!("parse audio metadata: {error}"))
}

/// Patch owned keys in an existing JSON object (or a fresh object when
/// `existing` is `None`), preserving all other top-level and nested JSON
/// values.
pub fn patch_json_object_bytes(
    existing: Option<&[u8]>,
    patch: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let mut object = match existing {
        Some(bytes) => {
            let value: Value = serde_json::from_slice(bytes)
                .map_err(|error| format!("parse sidecar object: {error}"))?;
            match value {
                Value::Object(map) => map,
                _ => return Err("parse sidecar object: expected JSON object".into()),
            }
        }
        None => Map::new(),
    };
    patch(&mut object)?;
    serde_json::to_vec_pretty(&Value::Object(object))
        .map_err(|error| format!("serialize sidecar object: {error}"))
}

/// Patch owned keys in a `.markers.json` sidecar.
///
/// When `existing` is `None`, initializes the baseline marker document fields
/// (`recording_start_s`, `duration_s`, `markers`) before invoking `patch`.
pub fn patch_marker_sidecar_bytes(
    existing: Option<&[u8]>,
    patch: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    patch_json_object_bytes(existing, |object| {
        if existing.is_none() {
            object.insert("recording_start_s".into(), Value::from(0.0_f64));
            object.insert("duration_s".into(), Value::from(0.0_f64));
            object.insert("markers".into(), Value::Array(Vec::new()));
        }
        patch(object)
    })
}

pub fn has_marker_sidecar_content(markers: &ClipMarkers) -> bool {
    !markers.markers.is_empty()
        || !markers.bookmarks.is_empty()
        || markers.player_summary.is_some()
        || !markers.audio_tracks.is_empty()
        || markers.selected_audio_track_ids.is_some()
        || !markers.plays.is_empty()
        || markers.plugin_data.is_some()
}

/// Project a clip's markers, plays, and bookmarks into a keyframe-aligned trim
/// window `[start_s, end_s)`.
///
/// Opaque `plugin_data` (M1) is intentionally dropped so un-rebased
/// time-bearing plugin data is never copied into a trimmed derivative.
pub fn crop_markers(markers: &ClipMarkers, start_s: f64, end_s: f64) -> ClipMarkers {
    let cropped = markers
        .markers
        .iter()
        .filter(|m| m.t_s >= start_s && m.t_s < end_s)
        .map(|m| ClipMarker {
            t_s: m.t_s - start_s,
            event: m.event.clone(),
        })
        .collect();
    let plays = markers
        .plays
        .iter()
        .filter_map(|play| crop_play(play, start_s, end_s))
        .collect();
    let bookmarks = markers
        .bookmarks
        .iter()
        .filter(|bookmark| bookmark.t_s >= start_s && bookmark.t_s < end_s)
        .map(|bookmark| ClipBookmark {
            t_s: bookmark.t_s - start_s,
        })
        .collect();
    ClipMarkers {
        recording_start_s: markers.recording_start_s + start_s,
        duration_s: end_s - start_s,
        player_summary: markers.player_summary.clone(),
        audio_tracks: markers.audio_tracks.clone(),
        selected_audio_track_ids: markers.selected_audio_track_ids.clone(),
        plays,
        markers: cropped,
        bookmarks,
        plugin_data: None,
    }
}

pub fn crop_play(play: &ClipPlay, start_s: f64, end_s: f64) -> Option<ClipPlay> {
    if let Some(play_end_s) = play.t_end_s {
        if play_end_s <= start_s || play.t_start_s >= end_s {
            return None;
        }
        let mut cropped = play.clone();
        cropped.t_start_s = play.t_start_s.max(start_s) - start_s;
        cropped.t_end_s = Some(play_end_s.min(end_s) - start_s);
        Some(cropped)
    } else if play.t_start_s >= start_s && play.t_start_s < end_s {
        let mut cropped = play.clone();
        cropped.t_start_s -= start_s;
        Some(cropped)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{EventKind, GameEvent, GameId};
    use serde_json::json;

    #[test]
    fn clip_markers_round_trips_absent_future_and_malformed_plugin_data() {
        let empty = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: None,
        };
        let encoded = serde_json::to_string(&empty).unwrap();
        assert!(
            !encoded.contains("plugin_data"),
            "clips without plugin_data should omit the field"
        );

        let future = r#"{
            "recording_start_s": 0.0,
            "duration_s": 12.0,
            "markers": [],
            "selected_audio_track_ids": [],
            "plugin_data": { "schema_version": 99, "future_array": [1, "two"] }
        }"#;
        let parsed: ClipMarkers = serde_json::from_str(future).unwrap();
        assert_eq!(parsed.selected_audio_track_ids, Some(Vec::new()));
        assert_eq!(parsed.plugin_data.as_ref().unwrap()["schema_version"], 99);

        let malformed_plugin_data = r#"{
            "recording_start_s": 0.0,
            "duration_s": 12.0,
            "markers": [],
            "plugin_data": "not-an-object"
        }"#;
        let parsed: ClipMarkers = serde_json::from_str(malformed_plugin_data).unwrap();
        assert_eq!(parsed.plugin_data, Some(json!("not-an-object")));
    }

    #[test]
    fn extract_audio_metadata_preserves_mute_with_future_or_malformed_plugin_data() {
        let json = br#"{
            "recording_start_s": 0.0,
            "duration_s": 42.5,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint" },
                { "id": "microphone", "track_index": 1, "label": "Mic", "kind": "microphone" }
            ],
            "selected_audio_track_ids": [],
            "markers": [{ "t_s": 5.0, "kind": "SomeUnknownFutureKind", "game_id": "SomeFutureGame" }],
            "plugin_data": { "schema_version": 99, "unexpected": true }
        }"#;

        let view = extract_audio_metadata(json).unwrap();
        assert!((view.duration_s - 42.5).abs() < 1e-9);
        assert_eq!(view.audio_tracks.len(), 2);
        assert_eq!(view.selected_audio_track_ids, Some(Vec::new()));
    }

    #[test]
    fn extract_audio_metadata_rejects_corrupt_json_non_object_and_malformed_audio_fields() {
        assert!(extract_audio_metadata(b"{broken").is_err());
        assert!(extract_audio_metadata(b"[]").is_err());
        assert!(extract_audio_metadata(br#"{"selected_audio_track_ids": 123}"#).is_err());
    }

    #[test]
    fn patch_marker_sidecar_preserves_plugin_data_nested_bookmark_labels_and_extra_keys() {
        let existing = br#"{
            "recording_start_s": 5.0,
            "duration_s": 30.0,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game" }
            ],
            "markers": [],
            "bookmarks": [
                { "t_s": 4.2, "label": "insane clutch" }
            ],
            "plugin_data": {
                "schema_version": 99,
                "producer_id": "cs2",
                "nested": { "keep": true }
            },
            "future_top_level": ["a", "b"]
        }"#;

        let updated = patch_marker_sidecar_bytes(Some(existing), |obj| {
            obj.insert("selected_audio_track_ids".into(), json!([]));
            Ok(())
        })
        .unwrap();

        let value: Value = serde_json::from_slice(&updated).unwrap();
        assert_eq!(value["selected_audio_track_ids"], json!([]));
        assert_eq!(value["bookmarks"][0]["label"], json!("insane clutch"));
        assert_eq!(value["plugin_data"]["schema_version"], json!(99));
        assert_eq!(value["plugin_data"]["nested"]["keep"], json!(true));
        assert_eq!(value["future_top_level"], json!(["a", "b"]));
    }

    #[test]
    fn patch_marker_sidecar_initializes_defaults_when_creating_new_file() {
        let created = patch_marker_sidecar_bytes(None, |obj| {
            obj.insert("duration_s".into(), json!(15.0));
            obj.insert("selected_audio_track_ids".into(), json!(["playback:0"]));
            Ok(())
        })
        .unwrap();

        let parsed: ClipMarkers = serde_json::from_slice(&created).unwrap();
        assert_eq!(parsed.recording_start_s, 0.0);
        assert!((parsed.duration_s - 15.0).abs() < 1e-9);
        assert!(parsed.markers.is_empty());
        assert_eq!(
            parsed.selected_audio_track_ids,
            Some(vec!["playback:0".to_string()])
        );
    }

    #[test]
    fn patch_json_object_merges_session_fields_without_dropping_unknown_keys() {
        let existing = br#"{"id":"league_of_legends","name":"League of Legends","custom_meta":{"v":1}}"#;
        let updated = patch_json_object_bytes(Some(existing), |obj| {
            obj.insert("queue".into(), json!({"id": 420, "category": "ranked_solo_duo", "label": "Ranked Solo/Duo"}));
            Ok(())
        })
        .unwrap();

        let value: Value = serde_json::from_slice(&updated).unwrap();
        assert_eq!(value["id"], "league_of_legends");
        assert_eq!(value["queue"]["id"], 420);
        assert_eq!(value["custom_meta"]["v"], 1);
    }

    #[test]
    fn crop_markers_drops_opaque_plugin_data_and_rebases_understood_items() {
        let markers = ClipMarkers {
            recording_start_s: 10.0,
            duration_s: 60.0,
            player_summary: None,
            audio_tracks: vec![ClipAudioTrack {
                id: "playback:0".into(),
                track_index: 0,
                label: "Game".into(),
                kind: None,
            }],
            selected_audio_track_ids: Some(Vec::new()),
            plays: vec![
                ClipPlay {
                    game_id: GameId::Osu,
                    source: "osu_api".into(),
                    external_id: "closed".into(),
                    url: None,
                    beatmap_id: None,
                    beatmapset_id: None,
                    cover_url: None,
                    title: "Song".into(),
                    artist: "Artist".into(),
                    difficulty: "Insane".into(),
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
                    ended_at: "2026-12-01T00:00:00Z".into(),
                    derived_start: false,
                    t_start_s: 5.0,
                    t_end_s: Some(25.0),
                },
                ClipPlay {
                    game_id: GameId::Osu,
                    source: "osu_api".into(),
                    external_id: "point-outside".into(),
                    url: None,
                    beatmap_id: None,
                    beatmapset_id: None,
                    cover_url: None,
                    title: "Point".into(),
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
                    ended_at: "2026-12-01T00:00:00Z".into(),
                    derived_start: true,
                    t_start_s: 5.0,
                    t_end_s: None,
                },
            ],
            markers: vec![
                ClipMarker {
                    t_s: 10.0,
                    event: GameEvent {
                        game_id: GameId::LeagueOfLegends,
                        kind: EventKind::ChampionKill,
                        actor: "Me".into(),
                        victim: Some("Foe".into()),
                        assisters: Vec::new(),
                        subtype: None,
                        game_time_s: 100.0,
                        recording_offset_s: Some(20.0),
                        importance: 7,
                        involves_local_player: true,
                    },
                },
                ClipMarker {
                    t_s: 20.0,
                    event: GameEvent {
                        game_id: GameId::LeagueOfLegends,
                        kind: EventKind::ChampionDeath,
                        actor: "Foe".into(),
                        victim: Some("Me".into()),
                        assisters: Vec::new(),
                        subtype: None,
                        game_time_s: 110.0,
                        recording_offset_s: Some(30.0),
                        importance: 7,
                        involves_local_player: true,
                    },
                },
            ],
            bookmarks: vec![ClipBookmark { t_s: 12.5 }],
            plugin_data: Some(json!({ "schema_version": 99, "markers": [{ "t_s": 15.0 }] })),
        };

        assert!(has_marker_sidecar_content(&ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: Some(json!({ "schema_version": 1 })),
        }));

        let cropped = crop_markers(&markers, 10.0, 20.0);
        assert_eq!(cropped.recording_start_s, 20.0);
        assert_eq!(cropped.duration_s, 10.0);
        assert_eq!(cropped.selected_audio_track_ids, Some(Vec::new()));
        assert!(
            cropped.plugin_data.is_none(),
            "opaque plugin_data must be dropped on trim"
        );
        assert_eq!(cropped.markers.len(), 1, "half-open [10, 20) keeps t=10 and drops t=20");
        assert_eq!(cropped.markers[0].t_s, 0.0);
        assert_eq!(cropped.bookmarks, vec![ClipBookmark { t_s: 2.5 }]);
        assert_eq!(cropped.plays.len(), 1);
        assert_eq!(cropped.plays[0].external_id, "closed");
        assert_eq!(cropped.plays[0].t_start_s, 0.0);
        assert_eq!(cropped.plays[0].t_end_s, Some(10.0));
    }
}

//! Platform-neutral sidecar JSON patching, checked audio-metadata extraction,
//! and trim-range projection helpers.
//!
//! In-place sidecar writers patch only the JSON keys they own while keeping all
//! untouched fields as raw JSON slices (`RawValue`), so unknown top-level
//! fields, nested fields (such as future `bookmarks[].label` or extra
//! `audio_tracks` metadata), 128-bit integers, and opaque `plugin_data`
//! sections survive round trips without precision loss. Derivative trims
//! project only time-bearing sections whose semantics are understood and drop
//! opaque `plugin_data`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;

use crate::markers::{ClipAudioTrack, ClipBookmark, ClipMarker, ClipMarkers, ClipPlay};
use crate::plugin_data::{
    crop_plugin_data_v1, encode_plugin_data_v1, parse_plugin_data, ParsedPluginData,
};

/// Narrow typed view of a `.markers.json` sidecar's audio metadata.
///
/// Parsed directly from a JSON object independently of `markers`, `plays`,
/// `player_summary`, and `plugin_data` so unsupported or malformed future
/// plugin sections never hide an explicit audio mute
/// (`selected_audio_track_ids: []`), while non-object JSON and duplicate audio
/// keys are rejected.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioSidecarView {
    pub duration_s: f64,
    pub audio_tracks: Vec<ClipAudioTrack>,
    pub selected_audio_track_ids: Option<Vec<String>>,
}

impl<'de> Deserialize<'de> for AudioSidecarView {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct AudioSidecarVisitor;

        impl<'de> Visitor<'de> for AudioSidecarVisitor {
            type Value = AudioSidecarView;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a marker sidecar JSON object")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut duration_s: Option<f64> = None;
                let mut audio_tracks: Option<Vec<ClipAudioTrack>> = None;
                let mut selected_audio_track_ids: Option<Option<Vec<String>>> = None;

                while let Some(key) = map.next_key::<Cow<'de, str>>()? {
                    match key.as_ref() {
                        "duration_s" => {
                            if duration_s.is_some() {
                                return Err(de::Error::duplicate_field("duration_s"));
                            }
                            duration_s = Some(map.next_value()?);
                        }
                        "audio_tracks" => {
                            if audio_tracks.is_some() {
                                return Err(de::Error::duplicate_field("audio_tracks"));
                            }
                            audio_tracks = Some(map.next_value()?);
                        }
                        "selected_audio_track_ids" => {
                            if selected_audio_track_ids.is_some() {
                                return Err(de::Error::duplicate_field("selected_audio_track_ids"));
                            }
                            selected_audio_track_ids = Some(map.next_value()?);
                        }
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }

                Ok(AudioSidecarView {
                    duration_s: duration_s.unwrap_or(0.0),
                    audio_tracks: audio_tracks.unwrap_or_default(),
                    selected_audio_track_ids: selected_audio_track_ids.flatten(),
                })
            }
        }

        deserializer.deserialize_map(AudioSidecarVisitor)
    }
}

/// Raw-JSON-preserving object map for lossless in-place sidecar patching.
#[derive(Debug, Default)]
pub struct JsonObjectPatch {
    entries: BTreeMap<String, Box<RawValue>>,
}

impl JsonObjectPatch {
    pub fn contains_key(&self, key: &str) -> bool {
        self.entries.contains_key(key)
    }

    pub fn get_raw(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(|raw| raw.get())
    }

    pub fn insert_serialize<T: Serialize>(&mut self, key: impl Into<String>, value: &T) -> Result<(), String> {
        let json =
            serde_json::to_string(value).map_err(|error| format!("serialize sidecar field: {error}"))?;
        let raw = RawValue::from_string(json)
            .map_err(|error| format!("encode raw sidecar field: {error}"))?;
        self.entries.insert(key.into(), raw);
        Ok(())
    }

    pub fn remove(&mut self, key: &str) {
        self.entries.remove(key);
    }
}

/// Extract audio selection metadata from raw `.markers.json` bytes without
/// failing on unsupported `plugin_data` or unrelated marker fields.
///
/// Returns `Err` if the bytes are not valid UTF-8/JSON, not a JSON object,
/// repeat an owned audio field, or if the audio metadata fields themselves are
/// malformed.
pub fn extract_audio_metadata(bytes: &[u8]) -> Result<AudioSidecarView, String> {
    let json =
        std::str::from_utf8(bytes).map_err(|error| format!("parse audio metadata: {error}"))?;
    serde_json::from_str::<AudioSidecarView>(json)
        .map_err(|error| format!("parse audio metadata: {error}"))
}

#[derive(Deserialize)]
struct MarkerSidecarBaseline {
    #[allow(dead_code)]
    recording_start_s: f64,
    #[allow(dead_code)]
    duration_s: f64,
    #[allow(dead_code)]
    markers: Vec<Box<RawValue>>,
    #[serde(default)]
    #[allow(dead_code)]
    audio_tracks: Vec<ClipAudioTrack>,
    #[serde(default)]
    #[allow(dead_code)]
    selected_audio_track_ids: Option<Vec<String>>,
}

struct UniqueRawObject(BTreeMap<String, Box<RawValue>>);

impl<'de> Deserialize<'de> for UniqueRawObject {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct UniqueRawObjectVisitor;

        impl<'de> Visitor<'de> for UniqueRawObjectVisitor {
            type Value = UniqueRawObject;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a JSON object with unique keys")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut entries = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, Box<RawValue>>()? {
                    if entries.contains_key(&key) {
                        return Err(de::Error::custom(format!("duplicate JSON object key `{key}`")));
                    }
                    entries.insert(key, value);
                }
                Ok(UniqueRawObject(entries))
            }
        }

        deserializer.deserialize_map(UniqueRawObjectVisitor)
    }
}

/// Patch owned keys in an existing JSON object (or a fresh object when
/// `existing` is `None`), preserving all untouched top-level and nested JSON
/// values verbatim as raw JSON (including arbitrary-precision numbers).
pub fn patch_json_object_bytes(
    existing: Option<&[u8]>,
    patch: impl FnOnce(&mut JsonObjectPatch) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let entries = match existing {
        Some(bytes) => {
            let json = std::str::from_utf8(bytes)
                .map_err(|error| format!("parse sidecar object: {error}"))?;
            serde_json::from_str::<UniqueRawObject>(json)
                .map_err(|error| format!("parse sidecar object: {error}"))?
                .0
        }
        None => BTreeMap::new(),
    };
    let mut object = JsonObjectPatch { entries };
    patch(&mut object)?;
    serde_json::to_vec_pretty(&object.entries)
        .map_err(|error| format!("serialize sidecar object: {error}"))
}

/// Patch owned keys in a `.markers.json` sidecar.
///
/// Always backfills missing required baseline keys (`recording_start_s`,
/// `duration_s`, `markers`) without overwriting existing values, and verifies
/// that the resulting sidecar satisfies the structural baseline schema without
/// rejecting unfamiliar future event kinds inside `markers` or `plugin_data`.
pub fn patch_marker_sidecar_bytes(
    existing: Option<&[u8]>,
    patch: impl FnOnce(&mut JsonObjectPatch) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let bytes = patch_json_object_bytes(existing, |object| {
        if !object.contains_key("recording_start_s") {
            object.insert_serialize("recording_start_s", &0.0_f64)?;
        }
        if !object.contains_key("duration_s") {
            object.insert_serialize("duration_s", &0.0_f64)?;
        }
        if !object.contains_key("markers") {
            object.insert_serialize("markers", &Vec::<ClipMarker>::new())?;
        }
        patch(object)
    })?;
    let _: MarkerSidecarBaseline = serde_json::from_slice(&bytes)
        .map_err(|error| format!("validate patched marker sidecar: {error}"))?;
    Ok(bytes)
}

pub fn has_marker_sidecar_content(markers: &ClipMarkers) -> bool {
    !markers.markers.is_empty()
        || !markers.bookmarks.is_empty()
        || !markers.league_inputs.is_empty()
        || markers.player_summary.is_some()
        || !markers.audio_tracks.is_empty()
        || markers.selected_audio_track_ids.is_some()
        || !markers.plays.is_empty()
        || markers.plugin_data.is_some()
}

/// Project a clip's markers, plays, bookmarks, and supported `plugin_data` v1
/// into a keyframe-aligned trim window `[start_s, end_s)`.
///
/// Known `plugin_data` v1 is rebased (preserving game attribution and facets,
/// dropping whole-match card/metadata). Unsupported future `schema_version` or
/// malformed `plugin_data` is dropped so un-rebased time-bearing data is never
/// copied into a trimmed derivative.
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
    let plugin_data = match parse_plugin_data(markers.plugin_data.as_deref()) {
        ParsedPluginData::V1(v1) => {
            let rebased = crop_plugin_data_v1(&v1, start_s, end_s);
            encode_plugin_data_v1(&rebased).ok()
        }
        ParsedPluginData::Absent | ParsedPluginData::Unsupported => None,
    };
    ClipMarkers {
        recording_start_s: markers.recording_start_s + start_s,
        duration_s: end_s - start_s,
        player_summary: markers.player_summary.clone(),
        audio_tracks: markers.audio_tracks.clone(),
        selected_audio_track_ids: markers.selected_audio_track_ids.clone(),
        plays,
        markers: cropped,
        league_inputs: crate::markers::crop_inputs(&markers.league_inputs, start_s, end_s),
        bookmarks,
        plugin_data,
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
    use serde_json::{json, Value};

    #[test]
    fn clip_markers_round_trips_absent_future_out_of_range_and_malformed_plugin_data() {
        let empty = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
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
            "plugin_data": { "schema_version": 99, "huge_id": 170141183460469231731687303715884105727, "overflow": 1e400 }
        }"#;
        let parsed: ClipMarkers = serde_json::from_str(future).unwrap();
        assert_eq!(parsed.selected_audio_track_ids, Some(Vec::new()));
        let raw_plugin = parsed.plugin_data.as_ref().unwrap().get();
        assert!(raw_plugin.contains("170141183460469231731687303715884105727"));
        assert!(raw_plugin.contains("1e400"));

        let malformed_plugin_data = r#"{
            "recording_start_s": 0.0,
            "duration_s": 12.0,
            "markers": [],
            "plugin_data": "not-an-object"
        }"#;
        let parsed: ClipMarkers = serde_json::from_str(malformed_plugin_data).unwrap();
        assert_eq!(parsed.plugin_data.as_ref().unwrap().get(), r#""not-an-object""#);
    }

    #[test]
    fn extract_audio_metadata_preserves_mute_with_future_or_out_of_range_plugin_data() {
        let json = br#"{
            "recording_start_s": 0.0,
            "duration_s": 42.5,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint" },
                { "id": "microphone", "track_index": 1, "label": "Mic", "kind": "microphone" }
            ],
            "selected_audio_track_ids": [],
            "markers": [{ "t_s": 5.0, "kind": "SomeUnknownFutureKind", "game_id": "SomeFutureGame" }],
            "plugin_data": { "schema_version": 99, "overflow": 1e400, "unexpected": true }
        }"#;

        let view = extract_audio_metadata(json).unwrap();
        assert!((view.duration_s - 42.5).abs() < 1e-9);
        assert_eq!(view.audio_tracks.len(), 2);
        assert_eq!(view.selected_audio_track_ids, Some(Vec::new()));
    }

    #[test]
    fn extract_audio_metadata_rejects_corrupt_duplicate_non_object_and_malformed_audio_fields() {
        assert!(extract_audio_metadata(b"{broken").is_err());
        assert!(extract_audio_metadata(b"[]").is_err());
        assert!(extract_audio_metadata(br#"{"selected_audio_track_ids": 123}"#).is_err());
        assert!(
            extract_audio_metadata(
                br#"{"selected_audio_track_ids": [], "selected_audio_track_ids": ["playback:0"]}"#
            )
            .is_err(),
            "duplicate selected_audio_track_ids must be rejected"
        );
        let invalid_utf8 = b"{\"selected_audio_track_ids\": [], \"player_summary\": {\"player_name\": \"bad\xe9\"}}";
        assert!(
            extract_audio_metadata(invalid_utf8).is_err(),
            "invalid UTF-8 inside an ignored string must be rejected"
        );
    }

    #[test]
    fn patch_marker_sidecar_preserves_plugin_data_128bit_ints_nested_bookmarks_and_extra_keys() {
        let existing = br#"{
            "recording_start_s": 5.0,
            "duration_s": 30.0,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game", "language": "en" }
            ],
            "markers": [],
            "bookmarks": [
                { "t_s": 4.2, "label": "insane clutch" }
            ],
            "plugin_data": {
                "schema_version": 99,
                "producer_id": "cs2",
                "big_int": 170141183460469231731687303715884105727,
                "overflow": 1e400,
                "nested": { "keep": true }
            },
            "future_top_level": ["a", "b"]
        }"#;

        let updated = patch_marker_sidecar_bytes(Some(existing), |obj| {
            obj.insert_serialize("selected_audio_track_ids", &Vec::<String>::new())
        })
        .unwrap();

        let text = std::str::from_utf8(&updated).unwrap();
        assert!(
            text.contains("170141183460469231731687303715884105727"),
            "128-bit integer must be preserved verbatim: {text}"
        );
        assert!(
            text.contains("1e400"),
            "out-of-range JSON number in opaque field must be preserved verbatim: {text}"
        );
        assert!(text.contains(r#""language": "en""#));
        assert!(text.contains(r#""label": "insane clutch""#));
        assert!(text.contains(r#""future_top_level""#));
        let parsed: ClipMarkers = serde_json::from_slice(&updated).unwrap();
        assert_eq!(parsed.selected_audio_track_ids, Some(Vec::new()));
    }

    #[test]
    fn patch_marker_sidecar_backfills_missing_required_keys_and_rejects_corrupt_core_fields() {
        let partial = br#"{ "recording_start_s": 0.0, "duration_s": 15.0 }"#;
        let updated = patch_marker_sidecar_bytes(Some(partial), |obj| {
            obj.insert_serialize("selected_audio_track_ids", &Vec::<String>::new())
        })
        .unwrap();
        let parsed: ClipMarkers = serde_json::from_slice(&updated).unwrap();
        assert!(parsed.markers.is_empty());
        assert_eq!(parsed.selected_audio_track_ids, Some(Vec::new()));

        let corrupt_core = br#"{ "recording_start_s": 0.0, "duration_s": 15.0, "markers": "bad" }"#;
        assert!(
            patch_marker_sidecar_bytes(Some(corrupt_core), |obj| {
                obj.insert_serialize("selected_audio_track_ids", &Vec::<String>::new())
            })
            .is_err(),
            "patching a sidecar with corrupt core fields must fail rather than publish unreadable data"
        );

        let future_marker_kind = br#"{
            "recording_start_s": 0.0,
            "duration_s": 15.0,
            "markers": [{ "t_s": 3.0, "kind": "SomeUnknownFutureKind", "game_id": "SomeFutureGame" }]
        }"#;
        let patched_future = patch_marker_sidecar_bytes(Some(future_marker_kind), |obj| {
            obj.insert_serialize("selected_audio_track_ids", &Vec::<String>::new())
        })
        .unwrap();
        let view = extract_audio_metadata(&patched_future).unwrap();
        assert_eq!(view.selected_audio_track_ids, Some(Vec::new()));
        assert!(std::str::from_utf8(&patched_future)
            .unwrap()
            .contains("SomeUnknownFutureKind"));
    }

    #[test]
    fn patch_marker_sidecar_initializes_defaults_when_creating_new_file() {
        let created = patch_marker_sidecar_bytes(None, |obj| {
            obj.insert_serialize("duration_s", &15.0_f64)?;
            obj.insert_serialize("selected_audio_track_ids", &vec!["playback:0"])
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
        let existing =
            br#"{"id":"league_of_legends","name":"League of Legends","custom_meta":{"v":1}}"#;
        let updated = patch_json_object_bytes(Some(existing), |obj| {
            obj.insert_serialize(
                "queue",
                &json!({"id": 420, "category": "ranked_solo_duo", "label": "Ranked Solo/Duo"}),
            )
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
            league_inputs: Vec::new(),
            bookmarks: vec![ClipBookmark { t_s: 12.5 }],
            plugin_data: Some(
                RawValue::from_string(r#"{"schema_version":99,"markers":[{"t_s":15.0}]}"#.into())
                    .unwrap(),
            ),
        };

        assert!(has_marker_sidecar_content(&ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: Some(RawValue::from_string(r#"{"schema_version":1}"#.into()).unwrap()),
        }));

        let cropped = crop_markers(&markers, 10.0, 20.0);
        assert_eq!(cropped.recording_start_s, 20.0);
        assert_eq!(cropped.duration_s, 10.0);
        assert_eq!(cropped.selected_audio_track_ids, Some(Vec::new()));
        assert!(
            cropped.plugin_data.is_none(),
            "opaque plugin_data must be dropped on trim"
        );
        assert_eq!(
            cropped.markers.len(),
            1,
            "half-open [10, 20) keeps t=10 and drops t=20"
        );
        assert_eq!(cropped.markers[0].t_s, 0.0);
        assert_eq!(cropped.bookmarks, vec![ClipBookmark { t_s: 2.5 }]);
        assert_eq!(cropped.plays.len(), 1);
        assert_eq!(cropped.plays[0].external_id, "closed");
        assert_eq!(cropped.plays[0].t_start_s, 0.0);
        assert_eq!(cropped.plays[0].t_end_s, Some(10.0));
    }

    #[test]
    fn crop_markers_rebases_supported_v1_plugin_data() {
        let v1_json = r#"{
            "schema_version": 1,
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "producer_id": "cs2",
            "producer_version": "1.0.0",
            "kinds": {
                "kill": { "category": "combat", "label": "Kill", "glyph": "crosshair" }
            },
            "markers": [
                { "id": "k1", "t_s": 12.5, "kind": "kill", "importance": 7, "involves_local_player": true }
            ],
            "intervals": [
                { "id": "r1", "t_start_s": 5.0, "t_end_s": 25.0, "title": "Round 1", "estimated": false, "exportable": true }
            ],
            "card": { "title": "Whole Match" },
            "metadata_groups": [{ "kind": "stats", "title": "Match", "stats": [{ "label": "K", "value": "3" }] }],
            "facets": [{ "key": "map", "label": "Map", "value": "de_inferno", "value_label": "Inferno" }]
        }"#;
        let markers = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 30.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: Some(Vec::new()),
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: Some(RawValue::from_string(v1_json.into()).unwrap()),
        };

        let cropped = crop_markers(&markers, 10.0, 20.0);
        let ParsedPluginData::V1(rebased) = parse_plugin_data(cropped.plugin_data.as_deref())
        else {
            panic!("expected rebased PluginDataV1");
        };
        assert_eq!(rebased.game_key, "cs2");
        assert_eq!(rebased.game_name, "Counter-Strike 2");
        assert_eq!(rebased.markers.len(), 1);
        assert_eq!(rebased.markers[0].t_s, 2.5);
        assert_eq!(rebased.intervals.len(), 1);
        assert_eq!(rebased.intervals[0].t_start_s, 0.0);
        assert_eq!(rebased.intervals[0].t_end_s, Some(10.0));
        assert!(rebased.card.is_none());
        assert!(rebased.metadata_groups.is_empty());
        assert_eq!(rebased.facets.len(), 1);
    }
}

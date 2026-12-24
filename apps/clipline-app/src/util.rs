//! Shared helpers used by multiple app modules.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use clipline_events::{AudioSidecarView, ClipAudioTrack, ClipMarkers};

/// Read the `.markers.json` sidecar next to a clip file.
pub(crate) fn read_markers_raw(path: &Path) -> Option<ClipMarkers> {
    read_markers_checked(path).ok().flatten()
}

pub(crate) const MAX_JSON_SIDECAR_BYTES: u64 = 8 * 1024 * 1024;

pub(crate) fn serialize_json_sidecar<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|error| format!("serialize sidecar: {error}"))?;
    if bytes.len() as u64 > MAX_JSON_SIDECAR_BYTES {
        return Err("sidecar exceeds size limit".into());
    }
    Ok(bytes)
}

pub(crate) fn read_sidecar_bytes_bounded(path: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("read sidecar {path:?}: {error}")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_JSON_SIDECAR_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("read sidecar {path:?}: {error}"))?;
    if bytes.len() as u64 > MAX_JSON_SIDECAR_BYTES {
        return Err(format!("sidecar {path:?} exceeds size limit"));
    }
    Ok(Some(bytes))
}

pub(crate) fn read_json_sidecar<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let Some(bytes) = read_sidecar_bytes_bounded(path)? else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| format!("parse sidecar {path:?}: {error}"))
}

pub(crate) fn read_markers_checked(path: &Path) -> Result<Option<ClipMarkers>, String> {
    read_json_sidecar(&path.with_extension("markers.json"))
}

pub(crate) fn read_audio_metadata_checked(path: &Path) -> Result<Option<AudioSidecarView>, String> {
    let sidecar = path.with_extension("markers.json");
    let Some(bytes) = read_sidecar_bytes_bounded(&sidecar)? else {
        return Ok(None);
    };
    clipline_events::extract_audio_metadata(&bytes)
        .map(Some)
        .map_err(|error| format!("parse sidecar {sidecar:?}: {error}"))
}

/// Read `ClipMarkers`, falling back to audio metadata (`audio_tracks` and
/// `selected_audio_track_ids`) when an unfamiliar legacy marker kind prevents
/// full typed deserialization.
pub(crate) fn read_markers_or_audio_fallback(path: &Path) -> Option<ClipMarkers> {
    let bytes = read_sidecar_bytes_bounded(&path.with_extension("markers.json")).ok()??;
    if let Ok(markers) = serde_json::from_slice(&bytes) {
        return Some(markers);
    }
    let audio = clipline_events::extract_audio_metadata(&bytes).ok()?;
    if audio.audio_tracks.is_empty() && audio.selected_audio_track_ids.is_none() {
        return None;
    }
    Some(ClipMarkers {
        recording_start_s: 0.0,
        duration_s: if audio.duration_s.is_finite() && audio.duration_s >= 0.0 {
            audio.duration_s
        } else {
            0.0
        },
        player_summary: None,
        audio_tracks: audio.audio_tracks,
        selected_audio_track_ids: audio.selected_audio_track_ids,
        plays: Vec::new(),
        markers: Vec::new(),
        league_inputs: Vec::new(),
        bookmarks: Vec::new(),
        plugin_data: None,
    })
}

#[cfg(test)]
#[test]
fn security_scan_sidecar_read_is_bounded() {
    let dir = clipline_test_utils::TestDir::new("clipline-util", "bounded-sidecar");
    let path = dir.path().join("record.json");
    assert!(read_json_sidecar::<serde_json::Value>(&path).unwrap().is_none());
    let mut bytes = vec![b' '; MAX_JSON_SIDECAR_BYTES as usize];
    bytes[..2].copy_from_slice(b"{}");
    std::fs::write(&path, &bytes).unwrap();
    assert!(read_json_sidecar::<serde_json::Value>(&path).unwrap().is_some());
    bytes.push(b' ');
    std::fs::write(&path, bytes).unwrap();
    assert!(read_json_sidecar::<serde_json::Value>(&path).unwrap_err().contains("size limit"));
    assert!(serialize_json_sidecar(&"a".repeat(MAX_JSON_SIDECAR_BYTES as usize)).unwrap_err().contains("size limit"));
}

pub(crate) fn markers_with_inferred_audio_tracks(
    path: &Path,
    markers: Option<ClipMarkers>,
) -> Option<ClipMarkers> {
    if markers_have_audio_tracks(markers.as_ref()) {
        return markers;
    }
    let count = infer_audio_track_count(path).unwrap_or_default();
    markers_with_audio_track_count(markers, count)
}

fn markers_have_audio_tracks(markers: Option<&ClipMarkers>) -> bool {
    markers.is_some_and(|markers| !markers.audio_tracks.is_empty())
}

fn inferred_audio_tracks(count: usize) -> Vec<ClipAudioTrack> {
    (0..count)
        .map(|index| ClipAudioTrack {
            id: format!("audio:{index}"),
            track_index: index as u32,
            label: format!("Audio Track {}", index + 1),
            kind: Some("inferred".into()),
        })
        .collect()
}

pub(crate) fn audio_view_with_inferred_tracks(
    path: &Path,
    view: Option<AudioSidecarView>,
) -> Option<AudioSidecarView> {
    if view.as_ref().is_some_and(|v| !v.audio_tracks.is_empty()) {
        return view;
    }
    let count = infer_audio_track_count(path).unwrap_or_default();
    audio_view_with_track_count(view, count)
}

pub(crate) fn audio_view_with_track_count(
    view: Option<AudioSidecarView>,
    count: usize,
) -> Option<AudioSidecarView> {
    if view.as_ref().is_some_and(|v| !v.audio_tracks.is_empty()) {
        return view;
    }
    let audio_tracks = inferred_audio_tracks(count);
    if audio_tracks.is_empty() {
        return view;
    }
    Some(match view {
        Some(mut view) => {
            view.audio_tracks = audio_tracks;
            view
        }
        None => AudioSidecarView {
            duration_s: 0.0,
            audio_tracks,
            selected_audio_track_ids: None,
        },
    })
}

pub(crate) fn markers_with_audio_track_count(
    markers: Option<ClipMarkers>,
    count: usize,
) -> Option<ClipMarkers> {
    if markers_have_audio_tracks(markers.as_ref()) {
        return markers;
    }
    let audio_tracks = inferred_audio_tracks(count);
    if audio_tracks.is_empty() {
        return markers;
    }

    Some(match markers {
        Some(mut markers) => {
            markers.audio_tracks = audio_tracks;
            markers
        }
        None => ClipMarkers {
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            recording_start_s: 0.0,
            duration_s: 0.0,
            player_summary: None,
            audio_tracks,
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            plugin_data: None,
        },
    })
}

fn infer_audio_track_count(path: &Path) -> Result<usize, String> {
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};

    type FileStamp = (u64, SystemTime);
    static COUNTS: OnceLock<Mutex<HashMap<PathBuf, (FileStamp, usize)>>> = OnceLock::new();
    let stamp = match crate::windows::plain_file(path) {
        Ok(Some(file)) => Some((file.size, file.modified)),
        _ => std::fs::metadata(path)
            .ok()
            .and_then(|metadata| Some((metadata.len(), metadata.modified().ok()?))),
    };
    let cache = COUNTS.get_or_init(Mutex::default);
    let cached_count = stamp.and_then(|stamp| {
        let counts = cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        counts
            .get(path)
            .filter(|(stored, _)| *stored == stamp)
            .map(|(_, count)| *count)
    });
    match cached_count {
        Some(count) => Ok(count),
        None => {
            let count = clipline_mp4::media_track_counts_file(path).map(|counts| counts.audio);
            if let (Some(stamp), Ok(count)) = (stamp, &count) {
                let mut counts = cache
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if counts.len() >= 16_384 {
                    counts.clear();
                }
                counts.insert(path.to_path_buf(), (stamp, *count));
            }
            count.map_err(|error| error.to_string())
        }
    }
}

/// Current wall-clock time as seconds since the Unix epoch.
pub(crate) fn unix_now() -> u64 {
    unix_seconds_at(SystemTime::now())
}

pub(crate) fn unix_now_i64() -> i64 {
    unix_seconds_i64_at(SystemTime::now())
}

pub(crate) fn unix_now_ms_i64() -> i64 {
    unix_millis_i64_at(SystemTime::now())
}

fn unix_millis_i64_at(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or_default()
}

fn unix_seconds_at(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn unix_seconds_i64_at(time: SystemTime) -> i64 {
    i64::try_from(unix_seconds_at(time)).unwrap_or(i64::MAX)
}

/// Resolve user-facing audio track IDs to their MP4 track indices, validating
/// for duplicates and unknown IDs.
pub(crate) fn selected_audio_track_indices(
    markers: &ClipMarkers,
    selected_audio_track_ids: &[String],
) -> Result<Vec<u32>, String> {
    selected_audio_track_indices_from_tracks(&markers.audio_tracks, selected_audio_track_ids)
}

pub(crate) fn selected_audio_track_indices_from_tracks(
    audio_tracks: &[ClipAudioTrack],
    selected_audio_track_ids: &[String],
) -> Result<Vec<u32>, String> {
    let selected_ids: BTreeSet<&str> = selected_audio_track_ids
        .iter()
        .map(String::as_str)
        .collect();
    if selected_ids.len() != selected_audio_track_ids.len() {
        return Err("audio track selection contains duplicates".into());
    }
    let available: BTreeSet<&str> = audio_tracks
        .iter()
        .map(|track| track.id.as_str())
        .collect();
    if let Some(unknown) = selected_ids
        .iter()
        .find(|selected| !available.contains(**selected))
    {
        return Err(format!("unknown audio track {unknown:?}"));
    }
    Ok(audio_tracks
        .iter()
        .filter(|track| selected_ids.contains(track.id.as_str()))
        .map(|track| track.track_index)
        .collect())
}

pub(crate) fn effective_audio_track_ids_from_tracks(
    audio_tracks: &[ClipAudioTrack],
    selected_audio_track_ids: Option<&[String]>,
) -> Result<Vec<String>, String> {
    if let Some(selected) = selected_audio_track_ids {
        let _ = selected_audio_track_indices_from_tracks(audio_tracks, selected)?;
        let selected: BTreeSet<&str> = selected.iter().map(String::as_str).collect();
        return Ok(audio_tracks
            .iter()
            .filter(|track| selected.contains(track.id.as_str()))
            .map(|track| track.id.clone())
            .collect());
    }

    let has_mixed_output = audio_tracks
        .iter()
        .any(|track| track.id == "output" && track.kind.as_deref() == Some("output"));
    let has_process_output = audio_tracks.iter().any(|track| {
        track.kind.as_deref() == Some("process_output") || track.id.starts_with("process:")
    });
    Ok(audio_tracks
        .iter()
        .filter(|track| {
            !(has_mixed_output
                && has_process_output
                && (track.kind.as_deref() == Some("process_output")
                    || track.id.starts_with("process:")))
        })
        .map(|track| track.id.clone())
        .collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn unix_milliseconds_keep_the_subsecond_component() {
        let time = super::UNIX_EPOCH + std::time::Duration::from_micros(1_700_000_000_123_456);
        assert_eq!(super::unix_millis_i64_at(time), 1_700_000_000_123);
    }

    use super::*;
    use clipline_events::ClipAudioTrack;
    use clipline_mp4::{
        AudioTrackConfig, FragSample, HybridMp4Writer, TrackConfig, VideoTrackConfig,
    };
    use std::io::Cursor;

    #[test]
    fn signed_unix_seconds_clamps_pre_epoch_and_maps_normal_time() {
        assert_eq!(
            unix_seconds_i64_at(UNIX_EPOCH - std::time::Duration::from_secs(1)),
            0
        );
        assert_eq!(
            unix_seconds_i64_at(UNIX_EPOCH + std::time::Duration::from_secs(42)),
            42
        );
    }

    #[test]
    fn effective_audio_selection_preserves_legacy_fallback_and_saved_choice() {
        let mut markers = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: vec![
                ClipAudioTrack {
                    id: "output".into(),
                    track_index: 0,
                    label: "Output Audio".into(),
                    kind: Some("output".into()),
                },
                ClipAudioTrack {
                    id: "process:7".into(),
                    track_index: 1,
                    label: "Discord".into(),
                    kind: Some("process_output".into()),
                },
                ClipAudioTrack {
                    id: "microphone".into(),
                    track_index: 2,
                    label: "Microphone".into(),
                    kind: Some("microphone".into()),
                },
            ],
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: None,
        };

        assert_eq!(
            effective_audio_track_ids_from_tracks(
                &markers.audio_tracks,
                markers.selected_audio_track_ids.as_deref()
            )
            .unwrap(),
            ["output", "microphone"]
        );
        markers.selected_audio_track_ids = Some(vec!["process:7".into()]);
        assert_eq!(
            effective_audio_track_ids_from_tracks(
                &markers.audio_tracks,
                markers.selected_audio_track_ids.as_deref()
            )
            .unwrap(),
            ["process:7"]
        );
    }

    fn two_audio_fixture() -> Vec<u8> {
        let tracks = vec![
            TrackConfig::Video(VideoTrackConfig::h264(
                128,
                72,
                90_000,
                vec![0x67, 0x64, 0x00, 0x0A, 0xAC],
                vec![0x68, 0xEE, 0x38, 0x80],
            )),
            TrackConfig::Audio(AudioTrackConfig {
                channels: 2,
                sample_rate: 48_000,
                pre_skip: 312,
            }),
            TrackConfig::Audio(AudioTrackConfig {
                channels: 2,
                sample_rate: 48_000,
                pre_skip: 312,
            }),
        ];
        let mut writer = HybridMp4Writer::new_multi(Cursor::new(Vec::new()), tracks).unwrap();
        let video: Vec<_> = (0..10)
            .map(|i| FragSample {
                data: format!("V{i:05}").into_bytes(),
                duration: 9_000,
                is_sync: i == 0,
            })
            .collect();
        let audio = |prefix: &str| {
            (0..50)
                .map(|i| FragSample {
                    data: format!("{prefix}{i:05}").into_bytes(),
                    duration: 960,
                    is_sync: true,
                })
                .collect::<Vec<_>>()
        };
        writer
            .write_fragment_multi(&[&video, &audio("A"), &audio("B")])
            .unwrap();
        writer.finalize().unwrap().into_inner()
    }

    #[test]
    fn infer_audio_tracks_uses_file_track_counts_and_preserves_legacy_order() {
        let source = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/util.rs"),
        )
        .unwrap();
        let start = source
            .find("fn infer_audio_track_count")
            .expect("inference helper exists");
        let end = source[start..]
            .find("\n/// Current wall-clock")
            .map(|offset| start + offset)
            .expect("inference helper end marker exists");
        let body = &source[start..end];
        assert!(
            body.contains("media_track_counts_file"),
            "legacy inference must use bounded file metadata counts"
        );
        assert!(
            !body.contains("std::fs::read(path)"),
            "legacy inference must not read the full source file"
        );

        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "clipline-util-infer-audio-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("legacy.mp4");
        std::fs::write(&clip, two_audio_fixture()).unwrap();

        let inferred = markers_with_inferred_audio_tracks(&clip, None)
            .expect("legacy multitrack clip should gain inferred audio metadata");

        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(inferred.audio_tracks.len(), 2);
        assert_eq!(inferred.audio_tracks[0].id, "audio:0");
        assert_eq!(inferred.audio_tracks[0].track_index, 0);
        assert_eq!(inferred.audio_tracks[1].id, "audio:1");
        assert_eq!(inferred.audio_tracks[1].track_index, 1);
    }
}

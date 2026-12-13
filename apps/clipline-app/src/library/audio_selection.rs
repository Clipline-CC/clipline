use super::*;

#[derive(serde::Deserialize)]
pub struct SetClipAudioSelectionRequest {
    pub path: String,
    #[serde(default, rename = "audioTrackIds")]
    pub audio_track_ids: Vec<String>,
}

#[tauri::command]
pub async fn set_clip_audio_selection(
    request: SetClipAudioSelectionRequest,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<Vec<String>, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let source = validate_clip_path_in_root(&root, &request.path)?;
        set_clip_audio_selection_file(&source, request.audio_track_ids)
    })
    .await
    .map_err(|error| format!("set audio selection task: {error}"))?
}

pub(crate) fn set_clip_audio_selection_file(
    source: &Path,
    audio_track_ids: Vec<String>,
) -> Result<Vec<String>, String> {
    let _guard = crate::gc::lock_clip_mutations();
    let target = source.with_extension("markers.json");
    let existing = util::read_sidecar_bytes_bounded(&target)?;
    let parsed_audio = existing
        .as_deref()
        .map(|bytes| {
            clipline_events::extract_audio_metadata(bytes)
                .map_err(|error| format!("parse sidecar {target:?}: {error}"))
        })
        .transpose()?;
    let had_audio_tracks = parsed_audio
        .as_ref()
        .is_some_and(|view| !view.audio_tracks.is_empty());
    let had_valid_duration = parsed_audio
        .as_ref()
        .is_some_and(|view| view.duration_s.is_finite() && view.duration_s > 0.0);
    let mut audio = util::audio_view_with_inferred_tracks(source, parsed_audio)
        .ok_or_else(|| "this clip has no selectable audio tracks".to_string())?;
    if audio.audio_tracks.is_empty() {
        return Err("this clip has no selectable audio tracks".into());
    }
    if !had_valid_duration {
        audio.duration_s = clipline_mp4::movie_duration_s_file(source)
            .map_err(|error| format!("inspect clip duration: {error}"))?
            .filter(|duration| duration.is_finite() && *duration > 0.0)
            .ok_or_else(|| "this clip has no valid duration".to_string())?;
    }
    let _ = util::selected_audio_track_indices_from_tracks(&audio.audio_tracks, &audio_track_ids)?;
    let bytes = clipline_events::patch_marker_sidecar_bytes(existing.as_deref(), |object| {
        if !had_valid_duration {
            object.insert_serialize("duration_s", &audio.duration_s)?;
        }
        if !had_audio_tracks {
            object.insert_serialize("audio_tracks", &audio.audio_tracks)?;
        }
        object.insert_serialize("selected_audio_track_ids", &audio_track_ids)?;
        Ok(())
    })?;
    if bytes.len() as u64 > util::MAX_JSON_SIDECAR_BYTES {
        return Err("sidecar exceeds size limit".into());
    }
    write_marker_sidecar_bytes_atomically(source, &bytes)?;
    Ok(audio_track_ids)
}

pub(crate) fn write_marker_sidecar_atomically(
    source: &Path,
    markers: &ClipMarkers,
) -> Result<(), String> {
    let bytes = util::serialize_json_sidecar(markers)?;
    write_marker_sidecar_bytes_atomically(source, &bytes)
}

fn write_marker_sidecar_bytes_atomically(source: &Path, bytes: &[u8]) -> Result<(), String> {
    let target = source.with_extension("markers.json");
    let tmp = crate::settings::persistence::sibling_tmp_path(&target)?;
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|error| format!("create marker sidecar: {error}"))?;
        file.write_all(bytes)
            .map_err(|error| format!("write marker sidecar: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("sync marker sidecar: {error}"))?;
        crate::windows::replace_file(&tmp, &target)
            .map_err(|error| format!("publish marker sidecar: {error}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_events::ClipAudioTrack;
    use clipline_test_utils::TestDir;

    fn write_markers(source: &Path) {
        std::fs::write(source, b"mp4").unwrap();
        let markers = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: vec![
                ClipAudioTrack {
                    id: "playback:0".into(),
                    track_index: 0,
                    label: "Game".into(),
                    kind: Some("playback_endpoint".into()),
                },
                ClipAudioTrack {
                    id: "playback:1".into(),
                    track_index: 1,
                    label: "Chat".into(),
                    kind: Some("playback_endpoint".into()),
                },
            ],
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: None,
        };
        std::fs::write(
            source.with_extension("markers.json"),
            serde_json::to_vec_pretty(&markers).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn security_scan_audio_edits_preserve_malformed_and_oversized_sidecars() {
        let dir = TestDir::new("clipline-library", "unreadable-audio-selection");
        let source = dir.path().join("import.mp4");
        std::fs::write(&source, super::super::test_support::two_real_opus_audio_mp4()).unwrap();
        let sidecar = source.with_extension("markers.json");
        for bytes in [b"{".to_vec(), vec![b' '; util::MAX_JSON_SIDECAR_BYTES as usize + 1]] {
            std::fs::write(&sidecar, &bytes).unwrap();
            assert!(set_clip_audio_selection_file(&source, Vec::new()).is_err());
            assert_eq!(std::fs::read(&sidecar).unwrap(), bytes);
        }
    }

    #[test]
    fn security_scan_imported_audio_selection_does_not_adopt_media() {
        let dir = TestDir::new("clipline-library", "imported-audio-selection");
        let source = dir.path().join("my-video.mp4");
        std::fs::write(&source, super::super::test_support::two_real_opus_audio_mp4()).unwrap();
        assert!(!clipline_storage::is_clip_owned(&source));
        for selection in [vec!["audio:1".to_string()], Vec::new()] {
            set_clip_audio_selection_file(&source, selection.clone()).unwrap();
            assert_eq!(util::read_markers_raw(&source).unwrap().selected_audio_track_ids, Some(selection));
            assert!(!clipline_storage::is_clip_owned(&source));
            assert_eq!(clipline_storage::storage_status(dir.path(), Some(0)).unwrap().total_bytes, 0);
            clipline_storage::enforce_quota(dir.path(), Some(0), None).unwrap();
            clipline_storage::delete_all_managed_media(dir.path()).unwrap();
            assert!(source.exists());
        }
    }

    #[test]
    fn audio_selection_persists_subset_and_explicit_mute() {
        let dir = TestDir::new("clipline-library", "audio-selection");
        let source = dir.path().join("clip.mp4");
        write_markers(&source);

        set_clip_audio_selection_file(&source, vec!["playback:1".into()]).unwrap();
        assert_eq!(
            util::read_markers_raw(&source).unwrap().selected_audio_track_ids,
            Some(vec!["playback:1".into()])
        );

        set_clip_audio_selection_file(&source, Vec::new()).unwrap();
        assert_eq!(
            util::read_markers_raw(&source).unwrap().selected_audio_track_ids,
            Some(Vec::new())
        );
    }

    #[test]
    fn invalid_audio_selection_does_not_replace_existing_sidecar() {
        let dir = TestDir::new("clipline-library", "invalid-audio-selection");
        let source = dir.path().join("clip.mp4");
        write_markers(&source);
        let before = std::fs::read(source.with_extension("markers.json")).unwrap();

        assert!(set_clip_audio_selection_file(&source, vec!["missing".into()]).is_err());
        assert_eq!(
            std::fs::read(source.with_extension("markers.json")).unwrap(),
            before
        );
    }

    #[test]
    fn audio_selection_patches_in_place_preserving_plugin_data_track_fields_nested_bookmarks_and_extra_keys() {
        let dir = TestDir::new("clipline-library", "lossless-audio-selection");
        let source = dir.path().join("clip.mp4");
        std::fs::write(&source, b"mp4").unwrap();
        let sidecar = r#"{
            "recording_start_s": 0.0,
            "duration_s": 10.0,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint", "language": "en" },
                { "id": "playback:1", "track_index": 1, "label": "Chat", "kind": "playback_endpoint" }
            ],
            "markers": [],
            "bookmarks": [{ "t_s": 4.0, "label": "clutch" }],
            "plugin_data": {
                "schema_version": 99,
                "huge_id": 170141183460469231731687303715884105727,
                "overflow": 1e400,
                "nested": { "keep": true }
            },
            "future_key": "keep-me"
        }"#;
        std::fs::write(source.with_extension("markers.json"), sidecar).unwrap();

        set_clip_audio_selection_file(&source, Vec::new()).unwrap();

        let raw = std::fs::read_to_string(source.with_extension("markers.json")).unwrap();
        assert!(raw.contains("170141183460469231731687303715884105727"));
        assert!(raw.contains("1e400"));
        assert!(raw.contains(r#""language": "en""#));
        assert!(raw.contains(r#""label": "clutch""#));
        assert!(raw.contains(r#""future_key": "keep-me""#));
        let parsed = util::read_markers_raw(&source).unwrap();
        assert_eq!(parsed.selected_audio_track_ids, Some(Vec::new()));
    }

    #[test]
    fn audio_selection_backfills_missing_markers_and_rejects_corrupt_core_fields() {
        let dir = TestDir::new("clipline-library", "partial-and-corrupt-audio-selection");
        let source = dir.path().join("clip.mp4");
        std::fs::write(&source, b"mp4").unwrap();
        let sidecar = source.with_extension("markers.json");

        std::fs::write(
            &sidecar,
            r#"{
                "duration_s": 10.0,
                "audio_tracks": [
                    { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint" }
                ]
            }"#,
        )
        .unwrap();
        set_clip_audio_selection_file(&source, Vec::new()).unwrap();
        let parsed = util::read_markers_raw(&source).unwrap();
        assert!(parsed.markers.is_empty());
        assert_eq!(parsed.selected_audio_track_ids, Some(Vec::new()));

        let corrupt = br#"{
            "recording_start_s": 0.0,
            "duration_s": 10.0,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint" }
            ],
            "markers": "not-an-array"
        }"#;
        std::fs::write(&sidecar, corrupt).unwrap();
        assert!(set_clip_audio_selection_file(&source, Vec::new()).is_err());
        assert_eq!(std::fs::read(&sidecar).unwrap(), corrupt);
    }
}

//! Upload request construction, audio-selection payloads, and clip metadata.
use super::*;

pub(crate) struct UploadRequestInput<'a> {
    pub(crate) path: &'a Path,
    pub(crate) meta: &'a std::fs::Metadata,
    pub(crate) file_size_bytes: u64,
    pub(crate) duration_ms: Option<i64>,
    pub(crate) checksum: &'a str,
    pub(crate) visibility: &'a str,
    pub(crate) markers: Option<&'a ClipMarkers>,
    pub(crate) client_clip_id: &'a str,
    pub(crate) title: Option<&'a str>,
}

pub(crate) fn create_upload_request(
    input: UploadRequestInput<'_>,
) -> Result<CreateUploadRequest, String> {
    let game = read_clip_game(input.path, input.markers);
    Ok(CreateUploadRequest {
        client_clip_id: Some(input.client_clip_id.to_string()),
        title: upload_title(input.title, input.path),
        description: None,
        game_name: game.as_ref().map(|game| game.name.clone()),
        game_id: game.as_ref().map(|game| game.id.clone()),
        game_executable: None,
        source_type: Some(source_type(input.path)),
        recorded_at: input.meta.modified().ok().map(crate::time_format::timestamp_from_system),
        duration_ms: input.duration_ms,
        file_size_bytes: input.file_size_bytes,
        checksum_sha256: input.checksum.to_string(),
        container: "mp4".to_string(),
        video_codec: None,
        audio_codec: None,
        width: None,
        height: None,
        fps: None,
        visibility: Some(input.visibility.to_string()),
        markers: None,
    })
}

pub(crate) fn upload_title(title: Option<&str>, path: &Path) -> String {
    title
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| crate::library::clip_title_for_path(path))
}

pub(crate) fn normalize_upload_description(description: Option<&str>) -> Option<String> {
    description
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToString::to_string)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UploadAudioSelectionPlan {
    Original,
    Remux(Vec<u32>),
    Mix(Vec<u32>),
}

pub(crate) struct UploadPayload {
    path: PathBuf,
    owned: bool,
    source_lease: Option<crate::cloud_upload::UploadSourceLease>,
}

impl UploadPayload {
    pub(crate) fn original(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            owned: false,
            source_lease: None,
        }
    }

    pub(crate) fn owned(path: PathBuf) -> Self {
        Self {
            path,
            owned: true,
            source_lease: None,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn take_source_lease(&mut self) -> Option<crate::cloud_upload::UploadSourceLease> {
        self.source_lease.take()
    }
}

impl Drop for UploadPayload {
    fn drop(&mut self) {
        if self.owned {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub(crate) fn prepare_upload_payload(
    source_path: &Path,
    markers: Option<&ClipMarkers>,
    selected_audio_track_ids: Option<&[String]>,
    combo: Option<crate::library::combo_export::Overlay>,
) -> Result<UploadPayload, String> {
    // Protect the library original, including remux/mix preparation and the
    // later remote-processing wait, rather than only the transport payload.
    let source_lease =
        crate::cloud_upload::UploadSourceLease::acquire(source_path).map_err(cloud_error)?;
    let markers_with_audio = selected_audio_track_ids.and_then(|_| {
        crate::util::markers_with_inferred_audio_tracks(source_path, markers.cloned())
    });
    let selection_markers = markers_with_audio.as_ref().or(markers);
    let plan = upload_audio_selection_plan(selection_markers, selected_audio_track_ids)?;
    let mut payload = match plan {
        UploadAudioSelectionPlan::Original => UploadPayload::original(source_path),
        UploadAudioSelectionPlan::Remux(indices) => {
            let payload = UploadPayload::owned(reserve_upload_payload_path(source_path)?);
            clipline_mp4::remux_with_selected_audio_tracks_file(source_path, payload.path(), &indices)
                .map_err(|e| e.to_string())?;
            payload
        }
        UploadAudioSelectionPlan::Mix(indices) => {
            let payload = UploadPayload::owned(reserve_upload_payload_path(source_path)?);
            clipline_mp4::remux_with_mixed_audio_track_file(source_path, payload.path(), &indices)
                .map_err(|e| e.to_string())?;
            payload
        }
    };
    if let Some(overlay) = combo {
        // The replay owns the checkpoint. Only the audio-selected copy may
        // feed the encoder, and its output must never replace the replay.
        let end = clip_duration_s_file(source_path, markers)
            .filter(|seconds| *seconds > 0.0)
            .ok_or("Cannot determine clip duration for combo burn-in.")?;
        let actions = crate::library::casts_for_range(source_path, 0.0, end)?;
        if !actions.is_empty() {
            let rendered = UploadPayload::owned(reserve_upload_payload_path(source_path)?);
            crate::library::combo_export::burn(payload.path(), rendered.path(), &actions, overlay)?;
            payload = rendered;
        }
    }
    payload.source_lease = Some(source_lease);
    Ok(payload)
}

pub(crate) fn reserve_upload_payload_path(source: &Path) -> Result<PathBuf, String> {
    if source.file_name().is_none() {
        return Err("clip path must include a file name".into());
    }
    let directory = std::env::temp_dir()
        .join("Clipline")
        .join("upload-payloads");
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("create upload payload directory {directory:?}: {error}"))?;
    prune_abandoned_upload_payloads(&directory);
    for _ in 0..128 {
        let suffix = CLOUD_CACHE_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(
            "{UPLOAD_PAYLOAD_PREFIX}{}-{suffix}.mp4.tmp",
            std::process::id()
        ));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                drop(file);
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("reserve upload payload: {error}")),
        }
    }
    Err("could not reserve a unique upload payload path".into())
}

pub(crate) fn prune_abandoned_upload_payloads(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_upload_temp = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(UPLOAD_PAYLOAD_PREFIX) && name.ends_with(".tmp"));
        let abandoned = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age >= UPLOAD_PAYLOAD_MAX_AGE);
        if is_upload_temp && abandoned {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
fn upload_bytes_for_audio_selection(
    source_bytes: Vec<u8>,
    markers: Option<&ClipMarkers>,
    selected_audio_track_ids: Option<&[String]>,
) -> Result<Vec<u8>, String> {
    match upload_audio_selection_plan(markers, selected_audio_track_ids)? {
        UploadAudioSelectionPlan::Original => Ok(source_bytes),
        UploadAudioSelectionPlan::Remux(selected_indices) => {
            clipline_mp4::remux_with_selected_audio_tracks(&source_bytes, &selected_indices)
                .map_err(|e| e.to_string())
        }
        UploadAudioSelectionPlan::Mix(selected_indices) => {
            clipline_mp4::remux_with_mixed_audio_track(&source_bytes, &selected_indices)
                .map_err(|e| e.to_string())
        }
    }
}

/// The audio tracks to upload. A request without a selection (a bulk upload)
/// still honors the clip's saved Review selection, so a track the user
/// excluded never leaves the machine.
pub(crate) fn upload_audio_track_ids<'a>(
    requested: Option<&'a [String]>,
    markers: Option<&'a ClipMarkers>,
) -> Option<&'a [String]> {
    requested.or_else(|| markers.and_then(|markers| markers.selected_audio_track_ids.as_deref()))
}

pub(crate) fn upload_audio_selection_plan(
    markers: Option<&ClipMarkers>,
    selected_audio_track_ids: Option<&[String]>,
) -> Result<UploadAudioSelectionPlan, String> {
    let Some(selected_audio_track_ids) = selected_audio_track_ids else {
        return Ok(UploadAudioSelectionPlan::Original);
    };
    let tracks = markers.map(|m| m.audio_tracks.as_slice()).unwrap_or(&[]);
    if tracks.is_empty() {
        if selected_audio_track_ids.is_empty() {
            return Ok(UploadAudioSelectionPlan::Remux(Vec::new()));
        }
        return Err("this clip has no selectable audio track metadata".into());
    }

    let selected_indices =
        crate::util::selected_audio_track_indices(markers.unwrap(), selected_audio_track_ids)?;
    if selected_indices.len() > 1 {
        Ok(UploadAudioSelectionPlan::Mix(selected_indices))
    } else {
        Ok(UploadAudioSelectionPlan::Remux(selected_indices))
    }
}

pub(crate) fn read_clip_game(
    path: &Path,
    markers: Option<&ClipMarkers>,
) -> Option<crate::library::ClipGame> {
    path.parent()
        .and_then(|dir| std::fs::read_to_string(dir.join("clipline-session.json")).ok())
        .and_then(|json| serde_json::from_str::<crate::library::ClipGame>(&json).ok())
        .or_else(|| markers.and_then(game_from_markers))
}

pub(crate) fn game_from_markers(markers: &ClipMarkers) -> Option<crate::library::ClipGame> {
    if let clipline_events::ParsedPluginData::V1(data) =
        clipline_events::parse_plugin_data(markers.plugin_data.as_deref())
    {
        let key = data.game_key.trim();
        let name = data.game_name.trim();
        if !key.is_empty() && !name.is_empty() {
            return Some(crate::library::ClipGame {
                id: key.to_string(),
                name: name.to_string(),
                queue: None,
            });
        }
    }
    if let Some(game_id) = markers.markers.first().map(|marker| marker.event.game_id) {
        let id = crate::game_plugins::plugin_id_for_game_id(game_id);
        return Some(crate::library::ClipGame {
            id: id.to_string(),
            name: crate::game_plugins::display_name_for_game_id(game_id).to_string(),
            queue: None,
        });
    }
    None
}

fn clip_duration_s_file(path: &Path, markers: Option<&ClipMarkers>) -> Option<f64> {
    clipline_mp4::movie_duration_s_file(path)
        .ok()
        .flatten()
        .or_else(|| markers.map(|markers| markers.duration_s))
}

pub(crate) fn clip_duration_ms_file(path: &Path, markers: Option<&ClipMarkers>) -> Option<i64> {
    clip_duration_s_file(path, markers)
        .map(|seconds| (seconds * 1000.0).round())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value as i64)
}

pub(crate) fn source_type(path: &Path) -> String {
    crate::library::clip_kind_for_path(path)
}

pub(crate) fn local_clip_id(
    path: &Path,
    meta: &std::fs::Metadata,
    checksum: &str,
) -> Result<String, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("resolve clip path: {e}"))?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .unwrap_or_default();
    let payload = format!(
        "clipline-local-v1\0{}\0{}\0{}\0{}",
        canonical.display(),
        meta.len(),
        modified,
        checksum
    );
    Ok(format!("clipline-local-{}", sha256_hex(payload.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_type_falls_back_to_replay() {
        assert_eq!(source_type(Path::new("clipline-2026-06-16.mp4")), "replay");
        assert_eq!(source_type(Path::new("full-session.mp4")), "replay");
        assert_eq!(source_type(Path::new("ranked-trim.mp4")), "replay");
        assert_eq!(source_type(Path::new("session_1781377615.mp4")), "session");
        assert_eq!(
            source_type(Path::new("clip_1_trim_001000_002000.mp4")),
            "trim"
        );
    }

    #[test]
    fn an_upload_without_a_selection_keeps_the_clips_saved_selection() {
        let mut markers = audio_markers();
        markers.selected_audio_track_ids = Some(vec!["output".to_string()]);
        let ids = upload_audio_track_ids(None, Some(&markers));
        assert_eq!(
            upload_audio_selection_plan(Some(&markers), ids).unwrap(),
            UploadAudioSelectionPlan::Remux(vec![0]),
            "the deselected microphone never uploads"
        );
        let requested = vec!["microphone".to_string()];
        assert_eq!(
            upload_audio_track_ids(Some(&requested), Some(&markers)),
            Some(requested.as_slice())
        );
        assert_eq!(upload_audio_track_ids(None, Some(&audio_markers())), None);
    }

    #[test]
    fn upload_audio_selection_plan_mixes_multiple_selected_tracks() {
        let markers = audio_markers();
        let selected = vec!["output".to_string(), "microphone".to_string()];

        assert_eq!(
            upload_audio_selection_plan(Some(&markers), Some(&selected)).unwrap(),
            UploadAudioSelectionPlan::Mix(vec![0, 1])
        );
    }

    #[test]
    fn upload_audio_selection_remuxes_only_selected_track() {
        let source = two_audio_mp4();
        let markers = audio_markers();
        let selected = vec!["microphone".to_string()];

        let out =
            upload_bytes_for_audio_selection(source, Some(&markers), Some(&selected)).unwrap();

        assert!(out.windows(6).any(|w| w == b"V00000"));
        assert!(!out.windows(6).any(|w| w == b"A00000"));
        assert!(out.windows(6).any(|w| w == b"B00000"));
    }

    #[test]
    fn upload_audio_selection_rejects_unknown_track_id() {
        let source = two_audio_mp4();
        let markers = audio_markers();
        let selected = vec!["discord".to_string()];

        let err = upload_bytes_for_audio_selection(source, Some(&markers), Some(&selected))
            .expect_err("unknown track");

        assert!(err.contains("unknown audio track"), "{err}");
    }

    #[test]
    fn standalone_interval_only_plugin_clip_resolves_game_without_session_or_registered_producer() {
        let dir = std::env::temp_dir().join(format!(
            "clipline-upload-standalone-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let clip_path = dir.join("standalone_cs2.mp4");
        std::fs::write(&clip_path, b"mp4").unwrap();

        let plugin_raw = serde_json::value::RawValue::from_string(
            serde_json::json!({
                "schema_version": 1,
                "game_key": "uninstalled_arena",
                "game_name": "Uninstalled Arena",
                "producer_id": "uninstalled_arena_plugin",
                "producer_version": "0.1.0",
                "intervals": [{
                    "id": "round-1",
                    "t_start_s": 0.0,
                    "t_end_s": 25.0,
                    "title": "Round 1"
                }]
            })
            .to_string(),
        )
        .unwrap();
        let markers = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 25.0,
            markers: Vec::new(),
            plays: Vec::new(),
            player_summary: None,
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plugin_data: Some(plugin_raw),
        };

        // No clipline-session.json and producer_id is NOT registered anywhere.
        let game = read_clip_game(&clip_path, Some(&markers)).expect("game from plugin_data");
        assert_eq!(game.id, "uninstalled_arena");
        assert_eq!(game.name, "Uninstalled Arena");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mixed_standalone_sidecar_prefers_plugin_data_v1_identity_over_legacy_markers() {
        let dir = std::env::temp_dir().join(format!(
            "clipline-upload-mixed-v1-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let clip_path = dir.join("mixed_cs2.mp4");
        std::fs::write(&clip_path, b"mp4").unwrap();

        let markers: ClipMarkers = serde_json::from_value(serde_json::json!({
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
                "producer_version": "1.2.0"
            }
        }))
        .unwrap();

        let game = read_clip_game(&clip_path, Some(&markers)).expect("game from mixed sidecar");
        assert_eq!(game.id, "cs2");
        assert_eq!(game.name, "Counter-Strike 2");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

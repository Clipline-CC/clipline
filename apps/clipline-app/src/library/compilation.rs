use super::groups::{group_members_unrecovered, recover_group_order_transaction_unlocked, MAX_COMPILATION_CLIPS, windows_clip_path_key, GroupMember};
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompilationInput {
    pub(crate) path: PathBuf,
    pub(crate) audio_track_indices: Vec<u32>,
    pub(crate) duration_s: f64,
}

pub(crate) fn export_group_file(
    root: &Path,
    name: &str,
    job: &ExportJob,
) -> Result<ClipInfo, String> {
    let (fingerprint, inputs) = compilation_snapshot(root, name)?;
    let tmp = crate::settings::persistence::sibling_tmp_path(&root.join("group-compilation.mp4"))?;
    if let Err(error) = run_compilation_ffmpeg(&inputs, &tmp, job) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    if job.is_cancelled() {
        let _ = std::fs::remove_file(&tmp);
        return Err("group compilation cancelled".into());
    }
    publish_group_compilation(root, name, &fingerprint, &inputs, &tmp)
}

fn compilation_snapshot(
    root: &Path,
    name: &str,
) -> Result<(String, Vec<CompilationInput>), String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)?;
    let members = group_members_unrecovered(root, name)?;
    validate_compilation_size(&members)?;
    let mut fingerprints = Vec::with_capacity(members.len());
    let mut inputs = Vec::with_capacity(members.len());
    for member in &members {
        let (input, fingerprint) = compilation_input(member)?;
        inputs.push(input);
        fingerprints.push(fingerprint);
    }
    Ok((fingerprints.join("\0"), inputs))
}

fn publish_group_compilation(
    root: &Path,
    name: &str,
    fingerprint: &str,
    inputs: &[CompilationInput],
    tmp: &Path,
) -> Result<ClipInfo, String> {
    let _guard = crate::gc::lock_clip_mutations();
    let validate = (|| {
        recover_group_order_transaction_unlocked(root)?;
        if compilation_fingerprint(&group_members_unrecovered(root, name)?)? != fingerprint {
            return Err("group changed during compilation; try again".to_string());
        }
        Ok(())
    })();
    if let Err(error) = validate {
        let _ = std::fs::remove_file(tmp);
        return Err(error);
    }
    let target = match reserve_compilation_path(root, name) {
        Ok(target) => target,
        Err(error) => {
            let _ = std::fs::remove_file(tmp);
            return Err(error);
        }
    };
    if let Err(error) = std::fs::rename(tmp, &target) {
        let _ = std::fs::remove_file(tmp);
        let _ = std::fs::remove_file(&target);
        return Err(format!("publish compilation: {error}"));
    }
    let target = target.as_path();

    let title = format!("{name} compilation");
    let duration_s = compilation_duration_s(target, inputs);
    let markers = ClipMarkers {
        recording_start_s: 0.0,
        duration_s,
        player_summary: None,
        audio_tracks: Vec::new(),
        selected_audio_track_ids: None,
        plays: Vec::new(),
        markers: Vec::new(),
        bookmarks: Vec::new(),
    };
    let publish_metadata = (|| {
        write_clip_metadata(
            target,
            &ClipMetadata {
                title: Some(title.clone()),
                kind: Some("compilation".to_string()),
                group: None,
                source_group: Some(name.to_string()),
                source_group_fingerprint: Some(fingerprint.to_string()),
            },
        )?;
        write_marker_sidecar_atomically(target, &markers)
    })();
    if let Err(error) = publish_metadata {
        let _ = remove_clip_files_unlocked(target, root);
        return Err(error);
    }

    let metadata = std::fs::metadata(target)
        .map_err(|error| format!("read compilation metadata: {error}"))?;
    let modified_unix = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    Ok(ClipInfo {
        path: target.display().to_string(),
        name: target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        title: Some(title),
        kind: "compilation".to_string(),
        favorite: false,
        session: None,
        size_mb: metadata.len() as f64 / (1024.0 * 1024.0),
        modified_unix,
        duration_s: Some(duration_s),
        markers: Some(markers),
        game: None,
        group: None,
        source_group: Some(name.to_string()),
        source_group_fingerprint: Some(fingerprint.to_string()),
    })
}

pub(crate) fn compilation_duration_s(target: &Path, inputs: &[CompilationInput]) -> f64 {
    clipline_mp4::movie_duration_s_file(target)
        .ok()
        .flatten()
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .unwrap_or_else(|| inputs.iter().map(|input| input.duration_s).sum())
}

pub(crate) fn validate_compilation_size(members: &[GroupMember]) -> Result<(), String> {
    if members.is_empty() {
        return Err("group has no clips".into());
    }
    // ponytail: direct inputs keep this one FFmpeg job; switch to staged concat files if groups
    // routinely need more than the Windows command line can hold.
    if members.len() > MAX_COMPILATION_CLIPS {
        return Err(format!(
            "a compilation can contain at most {MAX_COMPILATION_CLIPS} clips"
        ));
    }
    Ok(())
}

pub(crate) fn compilation_fingerprint(members: &[GroupMember]) -> Result<String, String> {
    members
        .iter()
        .map(|member| {
            let selected = util::markers_with_inferred_audio_tracks(
                &member.path,
                util::read_markers_raw(&member.path),
            )
            .as_ref()
            .map(util::effective_audio_track_ids)
            .transpose()?
            .unwrap_or_default();
            Ok(compilation_member_fingerprint(&member.path, &selected))
        })
        .collect::<Result<Vec<_>, String>>()
        .map(|parts| parts.join("\0"))
}

fn compilation_member_fingerprint(path: &Path, audio_track_ids: &[String]) -> String {
    format!(
        "{}\u{1f}{}",
        windows_clip_path_key(path),
        audio_track_ids.join("\u{1e}")
    )
}

pub(crate) fn validate_compilation_command_line(ffmpeg: &Path, args: &[String]) -> Result<(), String> {
    const SAFE_WINDOWS_COMMAND_LINE_CHARS: usize = 32_000;
    let chars = ffmpeg.as_os_str().encode_wide().count()
        + 1
        + args
            .iter()
            .map(|arg| arg.encode_utf16().count() + 3)
            .sum::<usize>();
    if chars > SAFE_WINDOWS_COMMAND_LINE_CHARS {
        return Err(
            "group compilation command is too long; use fewer clips or a shorter media folder path"
                .into(),
        );
    }
    Ok(())
}

fn compilation_input(member: &GroupMember) -> Result<(CompilationInput, String), String> {
    let (counts, duration_s) =
        clipline_mp4::trim::media_track_counts_and_duration_file(&member.path)
            .map_err(|error| format!("inspect group clip {:?}: {error}", member.path))?;
    if counts.video != 1 {
        return Err(format!(
            "group clip {:?} must contain exactly one video track",
            member.path
        ));
    }
    let duration_s = duration_s
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| format!("group clip {:?} has no valid duration", member.path))?;
    let markers =
        util::markers_with_audio_track_count(util::read_markers_raw(&member.path), counts.audio);
    let audio_track_ids = markers
        .as_ref()
        .map(util::effective_audio_track_ids)
        .transpose()?
        .unwrap_or_default();
    let audio_track_indices = markers
        .as_ref()
        .map(|markers| util::selected_audio_track_indices(markers, &audio_track_ids))
        .transpose()?
        .unwrap_or_default();
    if audio_track_indices
        .iter()
        .any(|index| usize::try_from(*index).map_or(true, |index| index >= counts.audio))
    {
        return Err(format!(
            "group clip {:?} has invalid audio metadata",
            member.path
        ));
    }
    let fingerprint = compilation_member_fingerprint(&member.path, &audio_track_ids);
    Ok((
        CompilationInput {
            path: member.path.clone(),
            audio_track_indices,
            duration_s,
        },
        fingerprint,
    ))
}

fn reserve_compilation_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let stem = export_title_stem(name).unwrap_or_else(|| "Group".to_string());
    for suffix in 0..1000_u32 {
        let file_name = if suffix == 0 {
            format!("{stem} compilation.mp4")
        } else {
            format!("{stem} compilation {suffix}.mp4")
        };
        let candidate = root.join(file_name);
        if clip_sidecar_paths(&candidate)
            .iter()
            .any(|sidecar| sidecar.exists())
        {
            continue;
        }
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("reserve compilation {candidate:?}: {error}")),
        }
    }
    Err("could not choose an unused compilation filename".into())
}

pub(crate) fn run_compilation_ffmpeg(
    inputs: &[CompilationInput],
    target: &Path,
    job: &ExportJob,
) -> Result<(), String> {
    let ffmpeg = clipline_capture::ffmpeg::discover()
        .require("ffmpeg is not available for group compilation export")
        .map_err(|error| error.to_string())?;
    let encoders = available_h264_encoders();
    if encoders.is_empty() {
        return Err(
            "no usable FFmpeg H.264 encoder is available for group compilation export".into(),
        );
    }
    let duration_s: f64 = inputs.iter().map(|input| input.duration_s).sum();
    for (encoder, backend) in &encoders {
        validate_compilation_command_line(
            &ffmpeg,
            &ffmpeg_compilation_args(inputs, target, encoder, *backend),
        )?;
    }
    run_ffmpeg_fallback(
        &ffmpeg,
        target,
        share_export_timeout_for_duration(duration_s),
        encoders,
        "group compilation",
        || job.is_cancelled(),
        |(encoder, backend)| ffmpeg_compilation_args(inputs, target, encoder, *backend),
    )
}

pub(crate) fn ffmpeg_compilation_args(
    inputs: &[CompilationInput],
    target: &Path,
    encoder: &str,
    backend: EncoderBackend,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
    ];
    let mut stream_inputs = Vec::with_capacity(inputs.len());
    let mut next_input = 0_usize;
    for input in inputs {
        let video_input = next_input;
        args.extend(["-i".into(), input.path.display().to_string()]);
        next_input += 1;
        let audio_input = if !input.audio_track_indices.is_empty() {
            video_input
        } else {
            let audio_input = next_input;
            args.extend([
                "-f".into(),
                "lavfi".into(),
                "-t".into(),
                format!("{:.6}", input.duration_s),
                "-i".into(),
                "anullsrc=channel_layout=stereo:sample_rate=48000".into(),
            ]);
            next_input += 1;
            audio_input
        };
        stream_inputs.push((
            video_input,
            audio_input,
            input.audio_track_indices.clone(),
        ));
    }

    let mut filters = Vec::with_capacity(inputs.len() * 2 + 1);
    for (index, (video_input, audio_input, audio_track_indices)) in
        stream_inputs.iter().enumerate()
    {
        let duration_s = inputs[index].duration_s;
        filters.push(format!(
            "[{video_input}:v:0]scale=1920:1080:force_original_aspect_ratio=decrease,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps=60,format=nv12,tpad=stop_mode=clone:stop_duration={duration_s:.6},trim=duration={duration_s:.6},setpts=PTS-STARTPTS[v{index}]"
        ));
        if audio_track_indices.len() <= 1 {
            let track = audio_track_indices.first().copied().unwrap_or(0);
            filters.push(format!(
                "[{audio_input}:a:{track}]aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=stereo,apad=whole_dur={duration_s:.6},atrim=duration={duration_s:.6},asetpts=N/SR/TB[a{index}]"
            ));
        } else {
            let mut mix_inputs = String::new();
            for (selected_index, track) in audio_track_indices.iter().enumerate() {
                filters.push(format!(
                    "[{audio_input}:a:{track}]aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=stereo[a{index}_{selected_index}]"
                ));
                mix_inputs.push_str(&format!("[a{index}_{selected_index}]"));
            }
            let selected_count = audio_track_indices.len();
            filters.push(format!(
                "{mix_inputs}amix=inputs={selected_count}:duration=longest:dropout_transition=0:normalize=1,apad=whole_dur={duration_s:.6},atrim=duration={duration_s:.6},asetpts=N/SR/TB[a{index}]"
            ));
        }
    }
    let concat_inputs: String = (0..inputs.len())
        .map(|index| format!("[v{index}][a{index}]"))
        .collect();
    filters.push(format!(
        "{concat_inputs}concat=n={}:v=1:a=1[v][a]",
        inputs.len()
    ));
    args.extend([
        "-filter_complex".into(),
        filters.join(";"),
        "-map".into(),
        "[v]".into(),
        "-map".into(),
        "[a]".into(),
        "-map_metadata".into(),
        "-1".into(),
        "-map_chapters".into(),
        "-1".into(),
        "-c:v".into(),
        encoder.to_string(),
    ]);
    args.extend(clipline_capture::ffmpeg_encoder::backend_rate_control(
        backend,
        SHARE_H264_BITRATE_BPS,
        SHARE_H264_BUFSIZE_BITS,
    ));
    args.extend([
        "-pix_fmt".into(),
        "nv12".into(),
        "-c:a".into(),
        "libopus".into(),
        "-b:a".into(),
        "192k".into(),
        "-ac".into(),
        "2".into(),
        "-ar".into(),
        "48000".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-f".into(),
        "mp4".into(),
        target.display().to_string(),
    ]);
    args
}

#[cfg(test)]
impl CompilationInput {
    fn test(path: &str, audio_tracks: usize, duration_s: f64) -> Self {
        Self {
            path: PathBuf::from(path),
            audio_track_indices: (0..audio_tracks as u32).collect(),
            duration_s,
        }
    }
}
#[cfg(test)]
pub(crate) fn member_paths(members: &[GroupMember]) -> Vec<&str> {
    members
        .iter()
        .map(|member| member.path.to_str().unwrap())
        .collect()
}
#[cfg(test)]
mod tests {
    use super::super::groups::{group_members, remove_from_group_file};
    use super::groups::sort_group_members;
    use super::*;
        #[test]
        fn compilation_duration_falls_back_when_published_file_cannot_be_inspected() {
            let inputs = vec![
                CompilationInput::test("a.mp4", 1, 1.25),
                CompilationInput::test("b.mp4", 1, 2.5),
            ];
            assert_eq!(
                compilation_duration_s(Path::new("missing.mp4"), &inputs),
                3.75
            );
        }
        #[test]
        fn compilation_is_bounded_and_uses_group_order() {
            let mut members = vec![
                GroupMember::test("later.mp4", 4),
                GroupMember::test("first.mp4", 0),
            ];
            sort_group_members(&mut members);
            assert_eq!(member_paths(&members), ["first.mp4", "later.mp4"]);
            assert!(validate_compilation_size(&members).is_ok());
            assert!(validate_compilation_size(&vec![GroupMember::test("x.mp4", 0); 65]).is_err());
            assert!(
                validate_compilation_command_line(Path::new("ffmpeg.exe"), &["short".into()]).is_ok()
            );
            assert!(
                validate_compilation_command_line(Path::new("ffmpeg.exe"), &["x".repeat(32_000)])
                    .is_err()
            );
        }
        #[test]
        fn ffmpeg_compilation_args_normalize_video_and_supply_silent_audio() {
            let inputs = vec![
                CompilationInput::test("with.mp4", 2, 2.5),
                CompilationInput::test("silent.mp4", 0, 1.25),
            ];
            let args = ffmpeg_compilation_args(
                &inputs,
                Path::new("out.mp4"),
                "h264_mf",
                EncoderBackend::MfSoftware,
            );
            let joined = args.join(" ");

            assert!(joined.contains("scale=1920:1080:force_original_aspect_ratio=decrease"));
            assert!(joined.contains("tpad=stop_mode=clone"));
            assert!(joined.contains("trim=duration=2.500000"));
            assert!(joined.contains("anullsrc=channel_layout=stereo:sample_rate=48000"));
            assert!(joined.contains("[0:a:0]aresample=48000"));
            assert!(joined.contains("[0:a:1]aresample=48000"));
            assert!(joined.contains("amix=inputs=2:duration=longest:dropout_transition=0:normalize=1"));
            assert!(joined.contains("apad=whole_dur=2.500000,atrim=duration=2.500000"));
            assert!(joined.contains("asetpts=N/SR/TB[a0]"));
            assert!(joined.contains("concat=n=2:v=1:a=1"));
            assert!(joined.contains("-c:v h264_mf"));
            assert!(joined.contains("-c:a libopus"));
            assert!(joined.ends_with("out.mp4"));
        }
        #[test]
        fn ffmpeg_compilation_args_honor_a_nonzero_selected_audio_track() {
            let mut input = CompilationInput::test("selected.mp4", 2, 2.5);
            input.audio_track_indices = vec![1];
            let args = ffmpeg_compilation_args(
                &[input],
                Path::new("out.mp4"),
                "h264_mf",
                EncoderBackend::MfSoftware,
            )
            .join(" ");

            assert!(args.contains("[0:a:1]aresample=48000"));
            assert!(!args.contains("[0:a:0]aresample=48000"));
        }
        #[test]
        fn compilation_fingerprint_changes_with_saved_audio_selection() {
            let dir = clipline_test_utils::TestDir::new(
                "clipline-groups",
                "audio-selection-fingerprint",
            );
            let source = dir.path().join("member.mp4");
            std::fs::write(&source, b"member").unwrap();
            let member = GroupMember::test(source.to_str().unwrap(), 0);
            let mut markers = ClipMarkers {
                recording_start_s: 0.0,
                duration_s: 1.0,
                player_summary: None,
                audio_tracks: vec![
                    clipline_events::ClipAudioTrack {
                        id: "playback:0".into(),
                        track_index: 0,
                        label: "Game".into(),
                        kind: Some("playback_endpoint".into()),
                    },
                    clipline_events::ClipAudioTrack {
                        id: "playback:1".into(),
                        track_index: 1,
                        label: "Chat".into(),
                        kind: Some("playback_endpoint".into()),
                    },
                ],
                selected_audio_track_ids: Some(vec!["playback:0".into()]),
                plays: Vec::new(),
                markers: Vec::new(),
                bookmarks: Vec::new(),
            };
            std::fs::write(
                source.with_extension("markers.json"),
                serde_json::to_vec(&markers).unwrap(),
            )
            .unwrap();
            let before = compilation_fingerprint(std::slice::from_ref(&member)).unwrap();

            markers.selected_audio_track_ids = Some(vec!["playback:1".into()]);
            std::fs::write(
                source.with_extension("markers.json"),
                serde_json::to_vec(&markers).unwrap(),
            )
            .unwrap();

            assert_ne!(
                before,
                compilation_fingerprint(&[member]).unwrap(),
                "a changed saved mix must invalidate the old compilation"
            );
        }

    #[test]
    fn compilation_publication_preserves_an_existing_target() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "publish-collision");
        let tmp = dir.path().join("encoded.tmp");
        let target = dir.path().join("G compilation.mp4");
        std::fs::write(&tmp, b"new compilation").unwrap();
        std::fs::write(&target, b"prior compilation").unwrap();

        let result = publish_group_compilation(dir.path(), "G", "", &[], &tmp).unwrap();
        assert_ne!(Path::new(&result.path), target);
        assert_eq!(std::fs::read(&target).unwrap(), b"prior compilation");
        assert_eq!(std::fs::read(result.path).unwrap(), b"new compilation");
    }

    #[test]
    fn compilation_publication_rejects_changed_membership() {
        for remove in [false, true] {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "publish-changed");
            let member = dir.path().join("member.mp4");
            std::fs::write(&member, b"member").unwrap();
            write_clip_metadata(&member, &ClipMetadata {
                group: Some(ClipGroup { name: "G".into(), order: 0 }),
                ..ClipMetadata::default()
            }).unwrap();
            let fingerprint = compilation_fingerprint(&group_members(dir.path(), "G").unwrap()).unwrap();
            let tmp = dir.path().join("encoded.tmp");
            let target = dir.path().join("G compilation.mp4");
            std::fs::write(&tmp, b"encoded").unwrap();
            if remove {
                remove_from_group_file(dir.path(), &member).unwrap();
            } else {
                let added = dir.path().join("added.mp4");
                std::fs::write(&added, b"added").unwrap();
                write_clip_metadata(&added, &ClipMetadata {
                    group: Some(ClipGroup { name: "G".into(), order: 1 }),
                    ..ClipMetadata::default()
                }).unwrap();
            }
            let error = publish_group_compilation(dir.path(), "G", &fingerprint, &[], &tmp)
                .err()
                .expect("changed group must reject publication");
            assert!(error.contains("group changed"), "{error}");
            assert!(!tmp.exists());
            assert!(!target.exists());
            assert!(!clip_metadata_path(&target).exists());
        }
    }

}

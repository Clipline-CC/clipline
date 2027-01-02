use super::groups::{recover_group_order_transaction_unlocked, scan_group, GroupMember};
use super::*;
use clipline_storage::is_link_or_reparse_point;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const MAX_COMPILATION_CLIPS: usize = 64;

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
    on_progress: &dyn Fn(u8),
) -> Result<ClipInfo, String> {
    let inputs = compilation_snapshot(root, name)?;
    let tmp = crate::settings::persistence::sibling_tmp_path(&root.join("group-compilation.mp4"))?;
    if let Err(error) = run_compilation_ffmpeg(&inputs, &tmp, job, on_progress) {
        let _ = std::fs::remove_file(&tmp);
        return Err(error);
    }
    if job.is_cancelled() {
        let _ = std::fs::remove_file(&tmp);
        return Err("folder export cancelled".into());
    }
    publish_group_compilation(root, name, &inputs, &tmp)
}

/// The clips to export as they are now; later folder changes don't matter.
fn compilation_snapshot(root: &Path, name: &str) -> Result<Vec<CompilationInput>, String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)?;
    let (mut members, _) = scan_group(root, name)?;
    members.retain(|member| clip_kind_from_metadata(&member.path, &member.metadata) != "compilation");
    validate_compilation_size(&members)?;
    members.iter().map(compilation_input).collect()
}

fn publish_group_compilation(
    root: &Path,
    name: &str,
    inputs: &[CompilationInput],
    tmp: &Path,
) -> Result<ClipInfo, String> {
    let _guard = crate::gc::lock_clip_mutations();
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
        league_inputs: Vec::new(),
        bookmarks: Vec::new(),
        plugin_data: None,
    };
    let publish_metadata = (|| {
        write_clip_metadata(
            target,
            &ClipMetadata {
                title: Some(title.clone()),
                kind: Some("compilation".to_string()),
                group: None,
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
        has_combo: false,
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
        plugin_summary: None,
        game: None,
        group: None,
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
        return Err("This folder has no clips to export. Videos exported from a folder are left out.".into());
    }
    if members.len() > MAX_COMPILATION_CLIPS {
        return Err(format!(
            "One export can hold at most {MAX_COMPILATION_CLIPS} clips, and this folder has {}.",
            members.len()
        ));
    }
    Ok(())
}

fn validate_compilation_command_line(ffmpeg: &Path, args: &[String]) -> Result<(), String> {
    const SAFE_WINDOWS_COMMAND_LINE_CHARS: usize = 32_000;
    let chars = ffmpeg.as_os_str().encode_wide().count()
        + 1
        + args
            .iter()
            .map(|arg| arg.encode_utf16().count() + 3)
            .sum::<usize>();
    if chars > SAFE_WINDOWS_COMMAND_LINE_CHARS {
        return Err(
            "folder export command is too long; use a shorter media folder path".into(),
        );
    }
    Ok(())
}

fn compilation_input(member: &GroupMember) -> Result<CompilationInput, String> {
    let (counts, duration_s) =
        clipline_mp4::trim::media_track_counts_and_duration_file(&member.path)
            .map_err(|error| format!("inspect folder clip {:?}: {error}", member.path))?;
    if counts.video != 1 {
        return Err(format!(
            "folder clip {:?} must contain exactly one video track",
            member.path
        ));
    }
    let duration_s = duration_s
        .filter(|duration| duration.is_finite() && *duration > 0.0)
        .ok_or_else(|| format!("folder clip {:?} has no valid duration", member.path))?;
    if compilation_frames(duration_s) > i32::MAX as u64 {
        return Err(format!(
            "folder clip {:?} is too long to normalize",
            member.path
        ));
    }
    let audio = util::audio_view_with_track_count(
        util::read_audio_metadata_checked(&member.path)?,
        counts.audio,
    );
    let audio_track_ids = audio
        .as_ref()
        .map(|view| {
            util::effective_audio_track_ids_from_tracks(
                &view.audio_tracks,
                view.selected_audio_track_ids.as_deref(),
            )
        })
        .transpose()?
        .unwrap_or_default();
    let audio_track_indices = audio
        .as_ref()
        .map(|view| {
            util::selected_audio_track_indices_from_tracks(&view.audio_tracks, &audio_track_ids)
        })
        .transpose()?
        .unwrap_or_default();
    if audio_track_indices
        .iter()
        .any(|index| usize::try_from(*index).map_or(true, |index| index >= counts.audio))
    {
        return Err(format!(
            "folder clip {:?} has invalid audio metadata",
            member.path
        ));
    }
    Ok(CompilationInput {
        path: member.path.clone(),
        audio_track_indices,
        duration_s,
    })
}

fn reserve_compilation_path(root: &Path, name: &str) -> Result<PathBuf, String> {
    let stem = export_title_stem(name).unwrap_or_else(|| "Folder".to_string());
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

fn run_compilation_ffmpeg(
    inputs: &[CompilationInput],
    target: &Path,
    job: &ExportJob,
    on_progress: &dyn Fn(u8),
) -> Result<(), String> {
    let ffmpeg = clipline_capture::ffmpeg::discover()
        .require("ffmpeg is not available for folder export")
        .map_err(|error| error.to_string())?;
    let encoders = available_h264_encoders();
    let duration_s: f64 = inputs.iter().map(|input| input.duration_s).sum();
    let timeout = share_export_timeout_for_duration(duration_s);
    let deadline = Instant::now() + timeout;
    let mut last_error =
        "no usable FFmpeg H.264 encoder is available for folder export".to_string();
    for (encoder, backend) in encoders {
        let mut pending = inputs.iter();
        let mut finished_s = 0.0;
        let result =
            run_compilation_passes(inputs, target, job, &encoder, backend, |output, mut args| {
                // Only the segments take time. Joining them copies the streams.
                let segment_s = if output == target { 0.0 } else { pending.next().map_or(0.0, |input| input.duration_s) };
                let log = output.with_extension("progress");
                if segment_s > 0.0 {
                    args.splice(0..0, ["-progress".to_string(), log.display().to_string()]);
                }
                let checked = std::cell::Cell::new(Instant::now());
                let report = || {
                    if segment_s > 0.0 && checked.get().elapsed() >= Duration::from_millis(500) {
                        checked.set(Instant::now());
                        let encoded_s = finished_s + encoded_seconds(&log).min(segment_s);
                        on_progress((encoded_s / duration_s * 100.0).min(99.0) as u8);
                    }
                };
                validate_compilation_command_line(&ffmpeg, &args)?;
                let remaining = remaining_share_export_timeout(deadline, Instant::now())
                    .ok_or_else(|| {
                        format!(
                            "folder export exhausted its {} second timeout",
                            timeout.as_secs()
                        )
                    })?;
                run_ffmpeg_fallback(
                    &ffmpeg,
                    output,
                    remaining,
                    [()],
                    "folder export",
                    || {
                        report();
                        job.is_cancelled()
                    },
                    |()| args.clone(),
                )?;
                finished_s += segment_s;
                Ok(())
            });
        match result {
            Ok(()) => return Ok(()),
            Err(error)
                if job.is_cancelled()
                    || error.starts_with(clipline_capture::app_control::BLOCKED_MESSAGE_PREFIX)
                    || Instant::now() >= deadline =>
            {
                return Err(error);
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

/// How much FFmpeg has written, from the log its `-progress` option appends to.
fn encoded_seconds(log: &Path) -> f64 {
    std::fs::read_to_string(log).map_or(0.0, |log| last_progress_seconds(&log))
}

fn last_progress_seconds(log: &str) -> f64 {
    log.rsplit("out_time_us=")
        .filter_map(|rest| rest.split_once('\n')?.0.trim().parse::<f64>().ok())
        .next()
        .map_or(0.0, |micros| micros.max(0.0) / 1_000_000.0)
}

pub(super) struct CompilationTemps(pub(super) PathBuf);

const COMPILATION_DIR_PREFIX: &str = ".compilation-";
const COMPILATION_OWNER: &str = ".clipline-compilation-owner";
const VIDEO_FPS: u64 = 60;
const AUDIO_SAMPLE_RATE: u64 = 48_000;
const OPUS_PRIMING_SAMPLES: u64 = 120; // libopus application=lowdelay
const OPUS_PACKET_SAMPLES: u64 = 240; // 5 ms at 48 kHz

fn compilation_frames(seconds: f64) -> u64 {
    (seconds * VIDEO_FPS as f64).ceil() as u64
}

fn frame_boundary_us(frames: u64) -> u64 {
    (frames * 1_000_000 + VIDEO_FPS / 2) / VIDEO_FPS
}

impl CompilationTemps {
    pub(super) fn create(target: &Path) -> Result<Self, String> {
        let target = std::path::absolute(target)
            .map_err(|error| format!("resolve compilation target: {error}"))?;
        let path = target.with_file_name(format!(
            "{COMPILATION_DIR_PREFIX}{}",
            uuid::Uuid::new_v4()
        ));
        if let Some(dir) = path.parent() {
            sweep_stale_compilation_dirs(dir);
        }
        std::fs::create_dir(&path)
            .map_err(|error| format!("create compilation staging directory: {error}"))?;
        let temps = Self(path);
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(temps.0.join(COMPILATION_OWNER))
            .and_then(|mut file| writeln!(file, "pid={}", std::process::id()))
            .map_err(|error| format!("write compilation staging owner: {error}"))?;
        Ok(temps)
    }
}

fn sweep_stale_compilation_dirs(dir: &Path) {
    if !std::fs::symlink_metadata(dir)
        .is_ok_and(|metadata| metadata.is_dir() && !is_link_or_reparse_point(&metadata))
    {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|name| name.strip_prefix(COMPILATION_DIR_PREFIX))
        else {
            continue;
        };
        let path = entry.path();
        if id.len() != 36
            || uuid::Uuid::parse_str(id).is_err()
            || !std::fs::symlink_metadata(&path)
                .is_ok_and(|metadata| metadata.is_dir() && !is_link_or_reparse_point(&metadata))
        {
            continue;
        }
        let Some(pid) = compilation_owner_pid(&path) else {
            continue;
        };
        if pid == std::process::id() || !crate::windows::process_has_exited(pid) {
            continue;
        }
        if let Err(error) = std::fs::remove_dir_all(&path) {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!(event = "compilation_temp_cleanup_failed", error = %error);
            }
        }
    }
}

fn compilation_owner_pid(dir: &Path) -> Option<u32> {
    const MAX_OWNER_BYTES: usize = 32;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join(COMPILATION_OWNER))
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || is_link_or_reparse_point(&metadata) {
        return None;
    }
    let mut owner = String::new();
    file.take((MAX_OWNER_BYTES + 1) as u64)
        .read_to_string(&mut owner)
        .ok()?;
    if owner.len() > MAX_OWNER_BYTES {
        return None;
    }
    let pid = owner.strip_prefix("pid=")?.trim_end().parse().ok()?;
    (pid != 0).then_some(pid)
}

impl Drop for CompilationTemps {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!(event = "compilation_temp_cleanup_failed", error = %error);
        }
    }
}

fn run_compilation_passes(
    inputs: &[CompilationInput],
    target: &Path,
    job: &ExportJob,
    encoder: &str,
    backend: EncoderBackend,
    mut run: impl FnMut(&Path, Vec<String>) -> Result<(), String>,
) -> Result<(), String> {
    let check_cancelled = || {
        if job.is_cancelled() {
            Err("folder export cancelled".to_string())
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let temps = CompilationTemps::create(target)?;
    let mut segments = Vec::with_capacity(inputs.len());
    let total_steps = inputs.len() + 1;
    let mut encoded_frames = 0;
    tracing::info!(
        event = "group_compilation_progress",
        encoder,
        completed_steps = 0,
        total_steps
    );
    // If a backend fails, the next attempt re-encodes every segment with the
    // same backend so the concat stream has consistent H.264 parameters.
    for (index, input) in inputs.iter().enumerate() {
        check_cancelled()?;
        // The library scans session directories for .mp4 clips.
        let segment = temps.0.join(format!("segment-{index}.tmp"));
        run(
            &segment,
            ffmpeg_segment_args(input, &segment, encoder, backend),
        )?;
        let start_us = frame_boundary_us(encoded_frames);
        encoded_frames += compilation_frames(input.duration_s);
        let duration_us = frame_boundary_us(encoded_frames) - start_us;
        tracing::info!(
            event = "group_compilation_progress",
            encoder,
            phase = "normalize",
            completed_steps = index + 1,
            total_steps,
            encoded_frames
        );
        segments.push((segment, duration_us));
    }

    check_cancelled()?;
    let list = temps.0.join("segments.txt");
    std::fs::write(&list, concat_list(&segments)?)
        .map_err(|error| format!("write compilation concat list: {error}"))?;
    check_cancelled()?;
    let result = run(target, ffmpeg_concat_args(&list, target)).and_then(|()| check_cancelled());
    if result.is_err() {
        let _ = std::fs::remove_file(target);
    } else {
        tracing::info!(
            event = "group_compilation_progress",
            encoder,
            phase = "concat",
            completed_steps = total_steps,
            total_steps,
            encoded_frames
        );
    }
    result
}

fn concat_list(segments: &[(impl AsRef<Path>, u64)]) -> Result<String, String> {
    use std::fmt::Write as _;

    let mut list = "ffconcat version 1.0\n".to_string();
    for (segment, duration_us) in segments {
        let path = segment.as_ref();
        let segment = path
            .to_str()
            .filter(|segment| path.is_absolute() && !segment.contains(['\r', '\n', '\0']))
            .ok_or("invalid compilation segment path")?;
        // An explicit protocol bypasses URL resolution against the playlist path,
        // where a '#' in the media directory would be parsed as a fragment.
        // FFmpeg reads backslashes literally inside single quotes. Escape a
        // quote by closing the quoted span, escaping it, and reopening.
        list.push_str("file 'file:");
        list.push_str(&segment.replace('\'', "'\\''"));
        // Round cumulative frame boundaries so the concat demuxer's
        // microsecond durations never drift across a long list.
        writeln!(list, "'\nduration {duration_us}us").expect("write to string");
    }
    Ok(list)
}

fn ffmpeg_segment_args(
    input: &CompilationInput,
    target: &Path,
    encoder: &str,
    backend: EncoderBackend,
) -> Vec<String> {
    let frames = compilation_frames(input.duration_s);
    let samples = frames * (AUDIO_SAMPLE_RATE / VIDEO_FPS);
    // Shift the first packet's DTS to zero and keep only full Opus packets
    // within the video duration, so adjacent segments cannot overlap.
    let samples = (samples / OPUS_PACKET_SAMPLES) * OPUS_PACKET_SAMPLES - OPUS_PRIMING_SAMPLES;
    let mut filters = vec![format!(
        "[0:v:0]scale=1920:1080:force_original_aspect_ratio=decrease:force_divisible_by=2:out_color_matrix=bt709:out_range=tv,pad=1920:1080:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,fps={VIDEO_FPS},format=nv12,tpad=stop_mode=clone:stop={frames},trim=end_frame={frames},setpts=PTS-STARTPTS[v]"
    )];
    let resample =
        "aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=stereo";
    let audio = match input.audio_track_indices.as_slice() {
        [] => "anullsrc=channel_layout=stereo:sample_rate=48000,".to_string(),
        [track] => format!("[0:a:{track}]{resample},"),
        tracks => {
            let mut mix_inputs = String::new();
            for (index, track) in tracks.iter().enumerate() {
                filters.push(format!("[0:a:{track}]{resample}[mix{index}]"));
                mix_inputs.push_str(&format!("[mix{index}]"));
            }
            format!(
                "{mix_inputs}amix=inputs={}:duration=longest:dropout_transition=0:normalize=1,",
                tracks.len()
            )
        }
    };
    filters.push(format!(
        "{audio}apad=whole_len={samples},atrim=end_sample={samples},asetpts=(N+{OPUS_PRIMING_SAMPLES})/SR/TB[a]"
    ));
    let mut args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-i".into(),
        input.path.display().to_string(),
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
    ];
    args.extend(clipline_capture::ffmpeg_encoder::backend_rate_control(
        backend,
        SHARE_H264_BITRATE_BPS,
        SHARE_H264_BUFSIZE_BITS,
    ));
    // Media Foundation uses the numeric AVCodec profile ID.
    let high_profile = if backend == EncoderBackend::MfSoftware {
        "100"
    } else {
        "high"
    };
    args.extend([
        "-profile:v".into(),
        high_profile.into(),
        "-pix_fmt".into(),
        "nv12".into(),
        "-bf".into(),
        "0".into(),
        "-flags:v".into(),
        "-global_header".into(),
        "-bsf:v".into(),
        "extract_extradata=remove=1".into(),
        "-color_primaries".into(),
        "bt709".into(),
        "-color_trc".into(),
        "bt709".into(),
        "-colorspace".into(),
        "bt709".into(),
        "-color_range".into(),
        "tv".into(),
        "-video_track_timescale".into(),
        "48000".into(),
        "-movie_timescale".into(),
        "48000".into(),
        "-c:a".into(),
        "libopus".into(),
        "-b:a".into(),
        "192k".into(),
        "-application".into(),
        "lowdelay".into(),
        "-frame_duration".into(),
        "5".into(),
        "-ac".into(),
        "2".into(),
        "-ar".into(),
        "48000".into(),
        "-f".into(),
        "mp4".into(),
        target.display().to_string(),
    ]);
    args
}

fn ffmpeg_concat_args(list: &Path, target: &Path) -> Vec<String> {
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-nostdin".into(),
        "-y".into(),
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        list.display().to_string(),
        "-c".into(),
        "copy".into(),
        "-tag:v".into(),
        "avc1".into(),
        "-video_track_timescale".into(),
        "48000".into(),
        "-movie_timescale".into(),
        "48000".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-f".into(),
        "mp4".into(),
        target.display().to_string(),
    ]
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
    fn slice3_compilation_command_normalizes_only_one_member() {
        let args = ffmpeg_segment_args(
            &CompilationInput::test("with.mp4", 2, 2.5),
            Path::new("out.mp4"),
            "h264_mf",
            EncoderBackend::MfSoftware,
        );
        let joined = args.join(" ");

        assert_eq!(args.iter().filter(|arg| *arg == "-i").count(), 1);
        assert!(joined.contains("scale=1920:1080:force_original_aspect_ratio=decrease"));
        assert!(
            joined.contains("fps=60,format=nv12,tpad=stop_mode=clone:stop=150,trim=end_frame=150")
        );
        assert!(joined.contains("[0:a:0]aresample=48000"));
        assert!(joined.contains("[0:a:1]aresample=48000"));
        assert!(joined.contains("amix=inputs=2:duration=longest:dropout_transition=0:normalize=1"));
        assert!(joined
            .contains("apad=whole_len=119880,atrim=end_sample=119880,asetpts=(N+120)/SR/TB[a]"));
        assert!(joined.contains("-c:v h264_mf"));
        assert!(joined.contains("-profile:v 100 -pix_fmt nv12 -bf 0"));
        assert!(joined.contains("-bsf:v extract_extradata=remove=1"));
        assert!(joined.contains(
            "-c:a libopus -b:a 192k -application lowdelay -frame_duration 5 -ac 2 -ar 48000"
        ));
        assert!(joined.ends_with("out.mp4"));

        let silent = ffmpeg_segment_args(
            &CompilationInput::test("silent.mp4", 0, 1.25),
            Path::new("out.mp4"),
            "h264_mf",
            EncoderBackend::MfSoftware,
        );
        assert_eq!(silent.iter().filter(|arg| *arg == "-i").count(), 1);
        assert!(silent
            .iter()
            .any(|arg| arg.contains("anullsrc=channel_layout=stereo:sample_rate=48000")));
    }

    #[test]
    fn slice3_compilation_stages_clean_up_after_success_error_and_cancellation() {
        let inputs = [
            CompilationInput::test("first.mp4", 0, 1.0),
            CompilationInput::test("second.mp4", 0, 2.0),
        ];
        for (fail_at, cancel_after, expected_calls) in [
            (None, None, 3),
            (Some(2), None, 2),
            (Some(3), None, 3),
            (None, Some(1), 1),
            (None, Some(2), 2),
            (None, Some(3), 3),
        ] {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "staged-compilation");
            let output = dir.path().join("output.tmp");
            let state = GroupCompilationState::default();
            let job = state.begin();
            let mut calls = 0;
            let result = run_compilation_passes(
                &inputs,
                &output,
                &job,
                "h264_mf",
                EncoderBackend::MfSoftware,
                |target, args| {
                    calls += 1;
                    let input = args.iter().position(|arg| arg == "-i").unwrap();
                    if calls <= inputs.len() {
                        assert_eq!(args[input + 1], inputs[calls - 1].path.to_str().unwrap());
                        assert_ne!(target, output);
                    } else {
                        let list = Path::new(&args[input + 1]);
                        assert_eq!(target, output);
                        assert_eq!(
                            &args[input - 6..input],
                            ["-f", "concat", "-safe", "0", "-protocol_whitelist", "file"]
                        );
                        assert!(args.windows(2).any(|pair| pair == ["-c", "copy"]));
                        let contents = std::fs::read_to_string(list).unwrap();
                        assert_eq!(
                            contents,
                            concat_list(&[
                                (list.with_file_name("segment-0.tmp"), 1_000_000),
                                (list.with_file_name("segment-1.tmp"), 2_000_000),
                            ])
                            .unwrap()
                        );
                        for segment in ["segment-0.tmp", "segment-1.tmp"] {
                            assert!(list.with_file_name(segment).exists());
                        }
                        assert!(list_clips_from_dir(dir.path().to_path_buf())
                            .unwrap()
                            .clips
                            .is_empty());
                    }
                    std::fs::write(target, b"fixture").unwrap();
                    if cancel_after == Some(calls) {
                        state.cancel();
                    }
                    if fail_at == Some(calls) {
                        return Err("FFmpeg failure".into());
                    }
                    Ok(())
                },
            );
            assert_eq!(calls, expected_calls);
            let success = fail_at.is_none() && cancel_after.is_none();
            assert_eq!(result.is_ok(), success);
            assert_eq!(output.exists(), success);
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                usize::from(success)
            );
        }
    }

    #[test]
    fn compilation_concat_list_quotes_absolute_file_urls() {
        assert_eq!(
            concat_list(&[
                (r"D:\clips #1 test's\segment-0.tmp", 16_667),
                (r"\\server\share\segment-1.tmp", 16_666),
            ])
            .unwrap(),
            "ffconcat version 1.0\nfile 'file:D:\\clips #1 test'\\''s\\segment-0.tmp'\nduration 16667us\nfile 'file:\\\\server\\share\\segment-1.tmp'\nduration 16666us\n"
        );
        for invalid in ["D:\\a\nb", "D:\\a\rb", "D:\\a\0b", "segment-0.tmp"] {
            assert!(concat_list(&[(invalid, 1_000_000)]).is_err());
        }
    }

    #[test]
    fn compilation_concat_handles_hash_in_media_directory_with_ffmpeg() {
        if std::env::var_os("CI").is_some() {
            eprintln!("skipping real FFmpeg concat test under CI");
            return;
        }
        let Some(ffmpeg) = clipline_capture::ffmpeg::locate() else {
            eprintln!("skipping real FFmpeg concat test because FFmpeg is unavailable");
            return;
        };
        eprintln!("running real concat with {}", ffmpeg.display());

        let dir = clipline_test_utils::TestDir::new("clipline-groups", "clips #1 test's");
        let source = dir.path().join("source.mp4");
        let output = dir.path().join("output.tmp");
        let state = GroupCompilationState::default();
        let job = state.begin();
        let run = |target: &Path, args: Vec<String>| {
            run_ffmpeg_fallback(
                &ffmpeg,
                target,
                Duration::from_secs(30),
                [()],
                "real FFmpeg concat test",
                || job.is_cancelled(),
                |()| args.clone(),
            )
        };
        let mut fixture_args = [
            "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "0.1",
            "-c:a", "aac",
        ]
        .map(str::to_string)
        .to_vec();
        fixture_args.push(source.display().to_string());
        run(&source, fixture_args).unwrap();

        let input = CompilationInput::test(source.to_str().unwrap(), 1, 0.1);
        let inputs = [input.clone(), input];
        run_compilation_passes(
            &inputs,
            &output,
            &job,
            "h264_mf",
            EncoderBackend::MfSoftware,
            |target, args| {
                if target == output {
                    run(target, args)
                } else {
                    std::fs::copy(&source, target)
                        .map(|_| ())
                        .map_err(|error| error.to_string())
                }
            },
        )
        .unwrap();
        let duration = clipline_mp4::movie_duration_s_file(&output).unwrap().unwrap();
        assert!((0.19..0.25).contains(&duration), "duration: {duration}");
    }

    #[test]
    fn compilation_sweeps_only_staging_directories_owned_by_dead_processes() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "stale-compilation");
        let staging = || {
            let path = dir.path().join(format!(".compilation-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&path).unwrap();
            std::fs::write(path.join("segment-0.tmp"), b"fixture").unwrap();
            path
        };
        let live = staging();
        let dead = staging();
        let unowned = staging();
        let marker = ".clipline-compilation-owner";
        let live_owner = format!("pid={}\n", std::process::id());
        std::fs::write(live.join(marker), &live_owner).unwrap();
        std::fs::write(dead.join(marker), format!("pid={}\n", u32::MAX)).unwrap();

        let temps = CompilationTemps::create(&dir.path().join("output.tmp")).unwrap();
        assert!(!dead.exists());
        assert!(live.join("segment-0.tmp").is_file());
        assert!(unowned.join("segment-0.tmp").is_file());
        assert_eq!(
            std::fs::read_to_string(temps.0.join(marker)).unwrap(),
            live_owner
        );
    }

    #[test]
    fn compilation_duration_rounding_does_not_accumulate_at_segment_boundaries() {
        assert_eq!(compilation_frames(0.7), 42);
        assert_eq!(compilation_frames(0.701), 43);
        assert_eq!(
            (1..=64)
                .map(|index| frame_boundary_us(index * 43) - frame_boundary_us((index - 1) * 43))
                .sum::<u64>(),
            45_866_667
        );
    }

    #[test]
    fn ffmpeg_segment_args_honor_a_nonzero_selected_audio_track() {
        let mut input = CompilationInput::test("selected.mp4", 2, 2.5);
        input.audio_track_indices = vec![1];
        let args = ffmpeg_segment_args(
            &input,
            Path::new("out.mp4"),
            "h264_mf",
            EncoderBackend::MfSoftware,
        )
        .join(" ");

        assert!(args.contains("[0:a:1]aresample=48000"));
        assert!(!args.contains("[0:a:0]aresample=48000"));
    }

    #[test]
    fn export_progress_reads_the_last_complete_position() {
        assert_eq!(last_progress_seconds(""), 0.0);
        assert_eq!(last_progress_seconds("frame=0\nout_time_us=N/A\nprogress=continue\n"), 0.0);
        let log = "out_time_us=1500000\nprogress=continue\nout_time_us=2500000\nspeed=8x\nout_time_us=99";
        assert_eq!(last_progress_seconds(log), 2.5);
    }

    #[test]
    fn compilation_publication_preserves_an_existing_target() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "publish-collision");
        let tmp = dir.path().join("encoded.tmp");
        let target = dir.path().join("G compilation.mp4");
        std::fs::write(&tmp, b"new compilation").unwrap();
        std::fs::write(&target, b"prior compilation").unwrap();

        let result = publish_group_compilation(dir.path(), "G", &[], &tmp).unwrap();
        assert_ne!(Path::new(&result.path), target);
        assert_eq!(std::fs::read(&target).unwrap(), b"prior compilation");
        assert_eq!(std::fs::read(result.path).unwrap(), b"new compilation");
    }

    #[test]
    fn folder_export_skips_earlier_exports_and_survives_folder_changes() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "export-snapshot");
        let video = super::super::test_support::two_real_opus_audio_mp4();
        let add = |file: &str, kind: &str, order| {
            let path = dir.path().join(file);
            std::fs::write(&path, &video).unwrap();
            write_clip_metadata(&path, &ClipMetadata {
                kind: Some(kind.into()),
                group: Some(ClipGroup { name: "G".into(), order }),
                ..ClipMetadata::default()
            }).unwrap();
            path
        };
        let export = add("old export.mp4", "compilation", 0);
        assert!(compilation_snapshot(dir.path(), "G").unwrap_err().contains("no clips to export"));
        let second = add("second.mp4", "trim", 2);
        let first = add("first.mp4", "replay", 1);

        let inputs = compilation_snapshot(dir.path(), "G").unwrap();
        let paths: Vec<_> = inputs.iter().map(|input| &input.path).collect();
        assert_eq!(paths, [&first, &second], "earlier exports are left out");

        // The folder changes while the export is encoding.
        remove_clip_files(&second, dir.path()).unwrap();
        let tmp = dir.path().join("encoded.tmp");
        std::fs::write(&tmp, b"encoded").unwrap();
        let result = publish_group_compilation(dir.path(), "G", &inputs, &tmp).unwrap();
        remove_clip_files(&first, dir.path()).unwrap();

        let clips = list_clips_from_dir(dir.path().to_path_buf()).unwrap().clips;
        let listed = clips.iter().find(|clip| clip.path == result.path).unwrap();
        assert_eq!(listed.kind, "compilation");
        assert!(listed.group.is_none(), "an export lands in the main Library");
        assert!(export.is_file());
    }

    #[test]
    fn compilation_preserves_explicit_mute_with_future_plugin_data_and_unknown_markers() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "future-mute-safe");
        let source = dir.path().join("member.mp4");
        std::fs::write(&source, super::super::test_support::two_real_opus_audio_mp4()).unwrap();
        let sidecar = r#"{
            "recording_start_s": 0.0,
            "duration_s": 1.0,
            "audio_tracks": [
                { "id": "playback:0", "track_index": 0, "label": "Game", "kind": "playback_endpoint" },
                { "id": "microphone", "track_index": 1, "label": "Mic", "kind": "microphone" }
            ],
            "selected_audio_track_ids": [],
            "markers": [{ "t_s": 0.2, "kind": "FutureUnknownKind", "game_id": "FutureGame" }],
            "plugin_data": { "schema_version": 99, "nested": [1, 2] }
        }"#;
        std::fs::write(source.with_extension("markers.json"), sidecar).unwrap();
        let member = GroupMember::test(source.to_str().unwrap(), 0);

        let input = compilation_input(&member).unwrap();
        assert!(
            input.audio_track_indices.is_empty(),
            "explicit mute must survive future plugin_data and unknown marker kinds"
        );
    }

    #[test]
    fn compilation_fails_closed_on_corrupt_sidecar_instead_of_unmuting() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "corrupt-sidecar");
        let source = dir.path().join("member.mp4");
        std::fs::write(&source, super::super::test_support::two_real_opus_audio_mp4()).unwrap();
        std::fs::write(source.with_extension("markers.json"), b"{broken json").unwrap();
        let member = GroupMember::test(source.to_str().unwrap(), 0);

        assert!(
            compilation_input(&member).is_err(),
            "corrupt sidecar must fail compilation instead of unmuting"
        );
    }

    #[test]
    fn compilation_infers_default_audio_when_sidecar_is_absent() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "absent-sidecar");
        let source = dir.path().join("member.mp4");
        std::fs::write(&source, super::super::test_support::two_real_opus_audio_mp4()).unwrap();
        let member = GroupMember::test(source.to_str().unwrap(), 0);

        let input = compilation_input(&member).unwrap();
        assert_eq!(input.audio_track_indices, vec![0, 1]);
    }
}

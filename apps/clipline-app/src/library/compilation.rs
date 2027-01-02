use super::groups::{recover_group_order_transaction_unlocked, scan_group, GroupMember};
use super::*;
use clipline_mp4::{MediaVideoStream, VideoJoinKey};
use clipline_storage::is_link_or_reparse_point;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const MAX_COMPILATION_CLIPS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompilationInput {
    pub(crate) path: PathBuf,
    pub(crate) audio_track_indices: Vec<u32>,
    pub(crate) duration_s: f64,
    /// `None` if only FFmpeg can read the video.
    pub(crate) video: Option<MediaVideoStream>,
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
    let video = clipline_mp4::media_video_stream_file(&member.path).ok();
    // The movie clock can round a clip to less than its last frame needs.
    let duration_s = video.as_ref().map_or(duration_s, |video| duration_s.max(video.end_s));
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
        video,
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
    let duration_s: f64 = inputs.iter().map(|input| input.duration_s).sum();
    let timeout = share_export_timeout_for_duration(duration_s);
    let deadline = Instant::now() + timeout;
    let reported = std::cell::Cell::new(0.0_f64);
    run_compilation_passes(
        inputs,
        target,
        job,
        available_h264_encoders,
        |segment| {
            clipline_mp4::media_video_stream_file(segment)
                .map_err(|error| format!("inspect encoded folder clip: {error}"))
        },
        |pass, mut args| {
            // A retry reuses the name, and its old log would look finished.
            let _ = std::fs::remove_file(&pass.log);
            args.splice(0..0, ["-progress".to_string(), pass.log.display().to_string()]);
            validate_compilation_command_line(&ffmpeg, &args)?;
            let checked = std::cell::Cell::new(Instant::now());
            let report = || {
                if checked.get().elapsed() >= Duration::from_millis(500) {
                    checked.set(Instant::now());
                    let written = (encoded_seconds(&pass.log) / pass.seconds).min(1.0);
                    let done = pass.start + (pass.end - pass.start) * written;
                    // Re-encoding more clips than planned adds work.
                    reported.set(reported.get().max(done));
                    on_progress((reported.get() * 100.0).min(99.0) as u8);
                }
            };
            let remaining = remaining_share_export_timeout(deadline, Instant::now())
                .ok_or_else(|| {
                    format!(
                        "folder export exhausted its {} second timeout",
                        timeout.as_secs()
                    )
                })?;
            run_ffmpeg_fallback(
                &ffmpeg,
                &pass.output,
                remaining,
                [()],
                "folder export",
                || {
                    report();
                    job.is_cancelled()
                },
                |()| args.clone(),
            )
        },
    )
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
const AUDIO_SAMPLE_RATE: u32 = 48_000;
const OPUS_PRIMING_SAMPLES: u32 = 312; // libopus application=audio
const OPUS_BITRATE: &str = "160k";
const VIDEO_TIMESCALE: &str = "90000"; // what recordings use
/// Re-encoding a second of video takes about as long as joining this many.
const ENCODE_WORK: f64 = 8.0;

/// Where a clip that starts after `seconds` of the export begins.
fn audio_position(seconds: f64) -> u64 {
    (seconds * f64::from(AUDIO_SAMPLE_RATE)).round() as u64
}

/// The length of each clip in audio samples. Rounding the positions instead of
/// the lengths keeps a long export from drifting.
fn clip_lengths(inputs: &[CompilationInput]) -> Vec<u64> {
    let mut end_s = 0.0;
    let mut position = 0;
    inputs
        .iter()
        .map(|input| {
            end_s += input.duration_s;
            let end = audio_position(end_s);
            end - std::mem::replace(&mut position, end)
        })
        .collect()
}

/// The picture size of the export and which clips keep their video as it is.
#[derive(Debug, PartialEq)]
struct VideoPlan {
    width: u32,
    height: u32,
    copied: Vec<bool>,
}

fn plan_video(inputs: &[CompilationInput]) -> VideoPlan {
    let key = |input: &CompilationInput| input.video.as_ref()?.join_key.clone();
    let size = |input: &CompilationInput| {
        let video = input.video.as_ref()?;
        Some((u32::from(video.width), u32::from(video.height)))
    };
    let (width, height) = longest(inputs, size).unwrap_or((1920, 1080));
    if let Some(first) = key(&inputs[0]) {
        let same = |input| key(input).as_ref() == Some(&first) && size(input) == size(&inputs[0]);
        if inputs.iter().all(same) {
            return VideoPlan { width, height, copied: vec![true; inputs.len()] };
        }
    }
    let (width, height) = fit_h264_frame(width, height);
    let copyable = |input: &CompilationInput| {
        key(input).filter(|key| {
            matches!(key, VideoJoinKey::H264 { .. }) && size(input) == Some((width, height))
        })
    };
    let kept = longest(inputs, copyable);
    let copied = inputs
        .iter()
        .map(|input| kept.is_some() && copyable(input) == kept)
        .collect();
    VideoPlan { width, height, copied }
}

/// The value that covers the most playing time. The earliest clip wins a tie.
fn longest<T: PartialEq>(
    inputs: &[CompilationInput],
    value: impl Fn(&CompilationInput) -> Option<T>,
) -> Option<T> {
    let mut totals: Vec<(T, f64)> = Vec::new();
    for input in inputs {
        let Some(value) = value(input) else { continue };
        match totals.iter_mut().find(|(known, _)| *known == value) {
            Some((_, total)) => *total += input.duration_s,
            None => totals.push((value, input.duration_s)),
        }
    }
    totals
        .into_iter()
        .reduce(|best, next| if next.1 > best.1 { next } else { best })
        .map(|(value, _)| value)
}

/// Shrink a frame to what hardware H.264 encoders and level 5.2 accept.
fn fit_h264_frame(width: u32, height: u32) -> (u32, u32) {
    const MAX_SIDE: f64 = 4096.0;
    const MAX_PIXELS: f64 = 4096.0 * 2304.0;
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let scale = (MAX_SIDE / w.max(h)).min((MAX_PIXELS / (w * h)).sqrt()).min(1.0);
    let even = |side: f64| ((side * scale / 2.0) as u32 * 2).max(2);
    (even(w), even(h))
}

/// An average bitrate that keeps a re-encoded clip close to its source.
fn segment_bitrate_bps(input: &CompilationInput, width: u32, height: u32) -> u32 {
    let Some(video) = &input.video else {
        return SHARE_H264_BITRATE_BPS;
    };
    // A second encode loses detail, and HEVC and AV1 need fewer bits than H.264.
    let codec = if video.codec == MediaVideoCodec::H264 { 1.25 } else { 2.0 };
    let pixels = f64::from(video.width) * f64::from(video.height);
    let scale = (f64::from(width) * f64::from(height) / pixels.max(1.0)).min(1.0);
    let source = video.bytes as f64 * 8.0 / input.duration_s;
    (source * codec * scale).clamp(1_000_000.0, 50_000_000.0) as u32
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

/// One FFmpeg run of an export.
struct CompilationPass {
    output: PathBuf,
    log: PathBuf,
    /// How much video it writes.
    seconds: f64,
    /// Its part of the whole export, from 0 to 1.
    start: f64,
    end: f64,
}

/// A clip's video as it goes into the joined stream.
struct JoinedVideo {
    path: PathBuf,
    stream: MediaVideoStream,
}

fn run_compilation_passes(
    inputs: &[CompilationInput],
    target: &Path,
    job: &ExportJob,
    encoders: impl FnOnce() -> Vec<(String, EncoderBackend)>,
    inspect: impl Fn(&Path) -> Result<MediaVideoStream, String>,
    mut run: impl FnMut(&CompilationPass, Vec<String>) -> Result<(), String>,
) -> Result<(), String> {
    let check_cancelled = || {
        if job.is_cancelled() {
            Err("folder export cancelled".to_string())
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let plan = plan_video(inputs);
    let temps = CompilationTemps::create(target)?;
    let join_s: f64 = inputs.iter().map(|input| input.duration_s).sum();
    let mut done = 0.0;
    tracing::info!(
        event = "group_compilation_started",
        clips = inputs.len(),
        copied = plan.copied.iter().filter(|copied| **copied).count(),
        width = plan.width,
        height = plan.height
    );

    let mut encode = |encoder: &str, backend| -> Result<Vec<JoinedVideo>, String> {
        let mut copied = plan.copied.clone();
        let mut segments: Vec<Option<JoinedVideo>> = inputs.iter().map(|_| None).collect();
        loop {
            for (index, input) in inputs.iter().enumerate() {
                if copied[index] || segments[index].is_some() {
                    continue;
                }
                check_cancelled()?;
                let encode_s: f64 = (index..inputs.len())
                    .filter(|&index| !copied[index] && segments[index].is_none())
                    .map(|index| inputs[index].duration_s)
                    .sum();
                let total = done + encode_s * ENCODE_WORK + join_s;
                let start = done / total;
                done += input.duration_s * ENCODE_WORK;
                // The library scans session directories for .mp4 clips.
                let pass = CompilationPass {
                    output: temps.0.join(format!("segment-{index}.tmp")),
                    log: temps.0.join(format!("segment-{index}.progress")),
                    seconds: input.duration_s,
                    start,
                    end: done / total,
                };
                run(
                    &pass,
                    ffmpeg_segment_args(input, &plan, &pass.output, encoder, backend),
                )?;
                check_cancelled()?;
                let stream = inspect(&pass.output)?;
                tracing::info!(event = "group_compilation_encoded", encoder, clip = index);
                segments[index] = Some(JoinedVideo { path: pass.output, stream });
            }
            let stream = |index: usize| match &segments[index] {
                Some(segment) => Some(&segment.stream),
                None => inputs[index].video.as_ref(),
            };
            let key = |index| stream(index).and_then(|stream| stream.join_key.as_ref());
            let first = key(0);
            if first.is_some() && (1..inputs.len()).all(|index| key(index) == first) {
                return Ok(segments
                    .into_iter()
                    .zip(inputs)
                    .map(|(segment, input)| segment.unwrap_or_else(|| original_video(input)))
                    .collect());
            }
            if !copied.contains(&true) {
                return Err(format!("{encoder} changed its stream settings between clips"));
            }
            // This encoder can't continue the copied stream, so every clip has
            // to go through it.
            tracing::info!(event = "group_compilation_copy_rejected", encoder);
            copied.fill(false);
        }
    };
    let videos = if plan.copied.iter().all(|copied| *copied) {
        inputs.iter().map(original_video).collect()
    } else {
        let mut result =
            Err("no usable FFmpeg H.264 encoder is available for folder export".to_string());
        for (encoder, backend) in encoders() {
            result = encode(&encoder, backend);
            match &result {
                Err(error)
                    if !job.is_cancelled()
                        && !error
                            .starts_with(clipline_capture::app_control::BLOCKED_MESSAGE_PREFIX) => {}
                _ => break,
            }
        }
        result?
    };

    check_cancelled()?;
    let lengths = clip_lengths(inputs);
    let list = temps.0.join("segments.txt");
    std::fs::write(&list, concat_list(&videos, &lengths)?)
        .map_err(|error| format!("write compilation concat list: {error}"))?;
    let filters = temps.0.join("audio.txt");
    std::fs::write(&filters, audio_filters(inputs, &lengths))
        .map_err(|error| format!("write compilation audio filters: {error}"))?;
    let pass = CompilationPass {
        output: target.to_path_buf(),
        log: temps.0.join("join.progress"),
        seconds: join_s,
        start: done / (done + join_s),
        end: 1.0,
    };
    let result = run(&pass, ffmpeg_join_args(inputs, &videos, &list, &filters, target))
        .and_then(|()| check_cancelled());
    if result.is_err() {
        let _ = std::fs::remove_file(target);
    }
    result
}

fn original_video(input: &CompilationInput) -> JoinedVideo {
    JoinedVideo {
        path: input.path.clone(),
        stream: input.video.clone().expect("copied clips were inspected"),
    }
}

fn concat_list(videos: &[JoinedVideo], lengths: &[u64]) -> Result<String, String> {
    use std::fmt::Write as _;

    let micros = |samples: u64| samples * 1_000_000 / u64::from(AUDIO_SAMPLE_RATE);
    let mut list = "ffconcat version 1.0\n".to_string();
    let mut position = 0;
    for (video, length) in videos.iter().zip(lengths) {
        let path = video.path.as_path();
        let file = path
            .to_str()
            .filter(|file| path.is_absolute() && !file.contains(['\r', '\n', '\0']))
            .ok_or("invalid compilation segment path")?;
        // An explicit protocol bypasses URL resolution against the playlist path,
        // where a '#' in the media directory would be parsed as a fragment.
        // FFmpeg reads backslashes literally inside single quotes. Escape a
        // quote by closing the quoted span, escaping it, and reopening.
        list.push_str("file 'file:");
        list.push_str(&file.replace('\'', "'\\''"));
        // Round positions, not durations, so a long list never drifts.
        let start_us = micros(position);
        position += length;
        writeln!(list, "'\nduration {}us", micros(position) - start_us).expect("write to string");
    }
    Ok(list)
}

/// The H.264 video of one clip that can't be copied, in the export's size.
fn ffmpeg_segment_args(
    input: &CompilationInput,
    plan: &VideoPlan,
    target: &Path,
    encoder: &str,
    backend: EncoderBackend,
) -> Vec<String> {
    let VideoPlan { width, height, .. } = plan;
    // Frames keep their own times. The first one also covers any time before it.
    let filters = format!(
        "scale={width}:{height}:force_original_aspect_ratio=decrease:force_divisible_by=2:out_color_matrix=bt709:out_range=tv,pad={width}:{height}:(ow-iw)/2:(oh-ih)/2:color=black,setsar=1,format=nv12,trim=end={:.6},setpts=if(eq(N\\,0)\\,0\\,PTS)",
        input.duration_s
    );
    let fps = input.video.as_ref().map_or(60.0, |video| video.samples as f64 / input.duration_s);
    let gop = clipline_capture::full_session_gop_frames(fps.round().clamp(1.0, 240.0) as u32);
    let mut args: Vec<String> = [
        "-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i",
    ]
    .map(str::to_string)
    .to_vec();
    args.extend([
        input.path.display().to_string(),
        "-map".into(),
        "0:v:0".into(),
        "-vf".into(),
        filters,
        "-map_metadata".into(),
        "-1".into(),
        "-map_chapters".into(),
        "-1".into(),
        "-fps_mode".into(),
        "passthrough".into(),
        "-enc_time_base".into(),
        format!("1:{VIDEO_TIMESCALE}"),
        "-c:v".into(),
        encoder.to_string(),
    ]);
    args.extend(clipline_capture::ffmpeg_encoder::backend_average_rate_control(
        backend,
        segment_bitrate_bps(input, *width, *height),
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
        "-g".into(),
        gop.to_string(),
    ]);
    args.extend(
        [
            "-bf", "0", "-color_primaries", "bt709", "-color_trc", "bt709", "-colorspace", "bt709",
            "-color_range", "tv", "-video_track_timescale", VIDEO_TIMESCALE, "-f", "mp4",
        ]
        .map(str::to_string),
    );
    args.push(target.display().to_string());
    args
}

/// One continuous audio stream with each clip's selection, cut or padded to
/// exactly the clip's length. FFmpeg input 0 is the joined video, followed by
/// every clip that has audio selected.
fn audio_filters(inputs: &[CompilationInput], lengths: &[u64]) -> String {
    use std::fmt::Write as _;

    let resample =
        "aresample=48000:async=1:first_pts=0,aformat=sample_fmts=fltp:channel_layouts=stereo";
    let mut filters = String::new();
    let mut source = 0;
    for (clip, (input, samples)) in inputs.iter().zip(lengths).enumerate() {
        if !input.audio_track_indices.is_empty() {
            source += 1;
        }
        match input.audio_track_indices.as_slice() {
            [] => filters.push_str("anullsrc=channel_layout=stereo:sample_rate=48000,"),
            [track] => write!(filters, "[{source}:a:{track}]{resample},").expect("write to string"),
            tracks => {
                let mut mix_inputs = String::new();
                for (index, track) in tracks.iter().enumerate() {
                    let label = format!("[mix{clip}_{index}]");
                    writeln!(filters, "[{source}:a:{track}]{resample}{label};")
                        .expect("write to string");
                    mix_inputs.push_str(&label);
                }
                write!(
                    filters,
                    "{mix_inputs}amix=inputs={}:duration=longest:dropout_transition=0:normalize=1,",
                    tracks.len()
                )
                .expect("write to string");
            }
        }
        // A trim can keep an audio track that has no packets left. Its padding
        // has no timestamps, and concat fails on those.
        writeln!(
            filters,
            "apad=whole_len={samples},atrim=end_sample={samples},asetpts=N/SR/TB[clip{clip}];"
        )
        .expect("write to string");
    }
    for clip in 0..inputs.len() {
        write!(filters, "[clip{clip}]").expect("write to string");
    }
    // The encoder's priming comes first, and its first packet has to be at
    // zero. Dropping as much audio keeps the rest in sync.
    write!(
        filters,
        "concat=n={}:v=0:a=1,atrim=start_sample={OPUS_PRIMING_SAMPLES},asetpts=(N+{OPUS_PRIMING_SAMPLES})/SR/TB[a]",
        inputs.len()
    )
    .expect("write to string");
    filters
}

/// Join the clips' video without re-encoding it, and encode their audio.
fn ffmpeg_join_args(
    inputs: &[CompilationInput],
    videos: &[JoinedVideo],
    list: &Path,
    filters: &Path,
    target: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-f", "concat", "-safe", "0",
        "-protocol_whitelist", "file", "-i",
    ]
    .map(str::to_string)
    .to_vec();
    args.push(list.display().to_string());
    for input in inputs.iter().filter(|input| !input.audio_track_indices.is_empty()) {
        args.extend(["-i".into(), input.path.display().to_string()]);
    }
    // A file, because 64 clips can exceed the Windows command line limit.
    args.extend(["-/filter_complex".into(), filters.display().to_string()]);
    args.extend(
        [
            "-map", "0:v:0", "-map", "[a]", "-map_metadata", "-1", "-map_chapters", "-1", "-c:v",
            "copy",
        ]
        .map(str::to_string),
    );
    let mut levels = videos.iter().map(|video| video.stream.h264_level);
    if let Some(Some(first)) = levels.next() {
        args.extend(["-tag:v".into(), "avc1".into()]);
        let highest = levels.clone().flatten().fold(first, u8::max);
        if levels.any(|level| level != Some(first)) {
            args.extend(["-bsf:v".into(), format!("h264_metadata=level={highest}")]);
        }
    }
    args.extend(
        [
            "-video_track_timescale", VIDEO_TIMESCALE, "-movie_timescale", "48000", "-c:a",
            "libopus", "-b:a", OPUS_BITRATE, "-movflags", "+faststart", "-f", "mp4",
        ]
        .map(str::to_string),
    );
    args.push(target.display().to_string());
    args
}

#[cfg(test)]
impl CompilationInput {
    fn test(path: &str, audio_tracks: usize, duration_s: f64) -> Self {
        Self {
            path: PathBuf::from(path),
            audio_track_indices: (0..audio_tracks as u32).collect(),
            duration_s,
            video: None,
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
    fn h264(width: u16, height: u16, encoder: u8) -> MediaVideoStream {
        MediaVideoStream {
            codec: MediaVideoCodec::H264,
            width,
            height,
            samples: 60,
            bytes: 250_000,
            end_s: 1.0,
            h264_level: Some(32),
            join_key: Some(VideoJoinKey::H264 {
                timescale: 90_000,
                sps: vec![vec![100]],
                pps: vec![vec![encoder]],
            }),
        }
    }

    fn av1(width: u16, height: u16, encoder: u8) -> MediaVideoStream {
        MediaVideoStream {
            codec: MediaVideoCodec::Av1,
            h264_level: None,
            join_key: Some(VideoJoinKey::Av1 {
                timescale: 90_000,
                sequence_header_obu: vec![encoder],
            }),
            ..h264(width, height, 0)
        }
    }

    fn clip(path: &str, duration_s: f64, video: MediaVideoStream) -> CompilationInput {
        CompilationInput { video: Some(video), ..CompilationInput::test(path, 1, duration_s) }
    }

    #[test]
    fn matching_clips_keep_their_video_and_mixed_ones_follow_the_longest_format() {
        let plan = |clips: &[(f64, MediaVideoStream)]| {
            let inputs: Vec<_> =
                clips.iter().map(|(s, video)| clip("a.mp4", *s, video.clone())).collect();
            let plan = plan_video(&inputs);
            (plan.width, plan.height, plan.copied)
        };
        let hd = || h264(1280, 720, 1);
        let hevc = || MediaVideoStream {
            codec: MediaVideoCodec::Hevc,
            join_key: None,
            ..hd()
        };

        assert_eq!(plan(&[(1.0, hd()), (2.0, hd())]), (1280, 720, vec![true, true]));
        assert_eq!(
            plan(&[(1.0, hd()), (9.0, h264(1280, 720, 2)), (1.0, hd())]),
            (1280, 720, vec![false, true, false]),
            "the same size from another encoder needs its own decoder settings"
        );
        assert_eq!(
            plan(&[(5.0, h264(1920, 1080, 1)), (3.0, hd()), (4.0, hd())]),
            (1280, 720, vec![false, true, true]),
            "the size with the most footage wins"
        );
        assert_eq!(
            plan(&[(9.0, h264(640, 360, 1)), (1.0, h264(1920, 1080, 1))]),
            (640, 360, vec![true, false])
        );
        assert_eq!(plan(&[(1.0, hevc()), (1.0, hevc())]), (1280, 720, vec![false, false]));

        assert_eq!(
            plan(&[(1.0, av1(5120, 1440, 1)), (1.0, av1(5120, 1440, 1))]),
            (5120, 1440, vec![true, true]),
            "AV1 plays in the app, so matching clips stay AV1"
        );
        assert_eq!(
            plan(&[(9.0, av1(1280, 720, 1)), (1.0, hd())]),
            (1280, 720, vec![false, true]),
            "a mixed export is H.264"
        );
        assert_eq!(
            plan(&[(1.0, av1(5120, 1440, 1)), (1.0, av1(5120, 1440, 2))]),
            (4096, 1152, vec![false, false]),
            "too wide for H.264 encoders"
        );
    }

    #[test]
    fn re_encoded_clips_stay_close_to_their_source_bitrate() {
        let rate = |video: MediaVideoStream, width, height| {
            segment_bitrate_bps(&clip("a.mp4", 1.0, video), width, height)
        };
        // The source is 2 Mbit/s.
        assert_eq!(rate(h264(1280, 720, 1), 1280, 720), 2_500_000);
        assert_eq!(rate(av1(1280, 720, 1), 1280, 720), 4_000_000);
        assert_eq!(rate(h264(2560, 1440, 1), 1280, 720), 1_000_000, "fewer pixels");
        assert_eq!(rate(h264(640, 360, 1), 1280, 720), 2_500_000, "no more detail to keep");
    }

    #[test]
    fn compilation_passes_keep_a_joinable_stream_and_clean_up() {
        struct Case {
            name: &'static str,
            /// The stream each encoder writes, in the order they are tried.
            encoders: &'static [u8],
            fail: &'static [&'static str],
            cancel_at: Option<&'static str>,
            passes: &'static [&'static str],
            works: bool,
        }
        let case = |name, encoders, passes| Case {
            name,
            encoders,
            fail: &[],
            cancel_at: None,
            passes,
            works: true,
        };
        let cases = [
            case("encoder continues the copied stream", &[1], &["1:segment-1", "join"]),
            case(
                "encoder can't continue it",
                &[7],
                &["7:segment-1", "7:segment-0", "7:segment-2", "join"],
            ),
            Case {
                fail: &["7:segment-0"],
                ..case(
                    "next encoder starts over",
                    &[7, 1],
                    &["7:segment-1", "7:segment-0", "1:segment-1", "join"],
                )
            },
            Case {
                fail: &["1:segment-1"],
                works: false,
                ..case("no encoder works", &[1], &["1:segment-1"])
            },
            Case { works: false, ..case("no encoder exists", &[], &[]) },
            Case {
                fail: &["join"],
                works: false,
                ..case("join fails", &[1], &["1:segment-1", "join"])
            },
            Case {
                cancel_at: Some("7:segment-1"),
                works: false,
                ..case("cancelled while encoding", &[7, 1], &["7:segment-1"])
            },
            Case {
                cancel_at: Some("join"),
                works: false,
                ..case("cancelled while joining", &[1], &["1:segment-1", "join"])
            },
        ];
        for case in cases {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "staged-compilation");
            let source = |name: &str| dir.path().join(name).display().to_string();
            let inputs = [
                clip(&source("a.mp4"), 2.0, h264(1280, 720, 1)),
                clip(&source("b.mp4"), 1.0, h264(1280, 720, 9)),
                clip(&source("c.mp4"), 2.0, h264(1280, 720, 1)),
            ];
            let output = dir.path().join("output.tmp");
            let state = GroupCompilationState::default();
            let job = state.begin();
            let mut passes = Vec::new();
            let mut end = 0.0;
            let result = run_compilation_passes(
                &inputs,
                &output,
                &job,
                || {
                    let named = |id: &u8| (id.to_string(), EncoderBackend::MfSoftware);
                    case.encoders.iter().map(named).collect()
                },
                |segment| Ok(h264(1280, 720, std::fs::read(segment).unwrap()[0])),
                |pass, args| {
                    let name = if pass.output == output {
                        "join".to_string()
                    } else {
                        let encoder = args.iter().position(|arg| arg == "-c:v").unwrap() + 1;
                        let segment = pass.output.file_stem().unwrap().to_str().unwrap();
                        format!("{}:{segment}", args[encoder])
                    };
                    assert!(pass.start < pass.end && pass.end <= 1.0, "{}", case.name);
                    let id = name.split(':').next().unwrap().parse().unwrap_or(0);
                    std::fs::write(&pass.output, [id]).unwrap();
                    end = pass.end;
                    if case.cancel_at == Some(name.as_str()) {
                        state.cancel();
                    }
                    let failed = case.fail.contains(&name.as_str());
                    passes.push(name);
                    if failed { Err("FFmpeg failure".into()) } else { Ok(()) }
                },
            );
            assert_eq!(passes, case.passes, "{}", case.name);
            assert_eq!(result.is_ok(), case.works, "{}: {result:?}", case.name);
            assert_eq!(output.exists(), case.works, "{}", case.name);
            assert_eq!(
                std::fs::read_dir(dir.path()).unwrap().count(),
                usize::from(case.works),
                "{} left files behind",
                case.name
            );
            if case.works {
                assert_eq!(end, 1.0, "{}", case.name);
            }
        }
    }

    #[test]
    fn compilation_concat_list_quotes_paths_and_does_not_drift() {
        let videos = |paths: &[&str]| -> Vec<_> {
            paths
                .iter()
                .map(|path| JoinedVideo { path: path.into(), stream: h264(1280, 720, 1) })
                .collect()
        };
        assert_eq!(
            concat_list(
                &videos(&[r"D:\clips #1 test's\a.mp4", r"\\server\share\b.mp4", r"D:\c.mp4"]),
                &[1, 1, 1],
            )
            .unwrap(),
            "ffconcat version 1.0\nfile 'file:D:\\clips #1 test'\\''s\\a.mp4'\nduration 20us\nfile 'file:\\\\server\\share\\b.mp4'\nduration 21us\nfile 'file:D:\\c.mp4'\nduration 21us\n"
        );
        for invalid in ["D:\\a\nb", "D:\\a\rb", "D:\\a\0b", "segment-0.tmp"] {
            assert!(concat_list(&videos(&[invalid]), &[48_000]).is_err());
        }

        let inputs = vec![CompilationInput::test("a.mp4", 1, 1.00001); 64];
        assert_eq!(clip_lengths(&inputs).iter().sum::<u64>(), 3_072_031);
    }

    #[test]
    fn audio_filters_follow_each_clips_selection() {
        let select = |tracks: &[u32]| CompilationInput {
            audio_track_indices: tracks.to_vec(),
            ..CompilationInput::test("a.mp4", 0, 1.0)
        };
        let filters = audio_filters(&[select(&[1]), select(&[]), select(&[0, 2])], &[10, 20, 30]);

        // A muted clip isn't an FFmpeg input, so the third clip is input 2.
        assert!(filters.contains("[1:a:1]aresample"));
        assert!(!filters.contains("[1:a:0]"));
        for (clip, samples) in [10, 20, 30].into_iter().enumerate() {
            assert!(filters.contains(&format!(
                ",apad=whole_len={samples},atrim=end_sample={samples},asetpts=N/SR/TB[clip{clip}];"
            )));
        }
        assert!(filters.contains("anullsrc=channel_layout=stereo:sample_rate=48000,apad=whole_len=20,"));
        assert!(filters.contains("[2:a:0]aresample") && filters.contains("[2:a:2]aresample"));
        assert!(!filters.contains("[3:a"));
        assert!(filters.contains("[mix2_0][mix2_1]amix=inputs=2"));
        assert!(filters.contains("[clip0][clip1][clip2]concat=n=3:v=0:a=1,"));
    }

    fn real_ffmpeg() -> Option<PathBuf> {
        if std::env::var_os("CI").is_some() {
            eprintln!("skipping real FFmpeg join test under CI");
            return None;
        }
        let ffmpeg = clipline_capture::ffmpeg::locate();
        if ffmpeg.is_none() {
            eprintln!("skipping real FFmpeg join test because FFmpeg is unavailable");
        }
        ffmpeg
    }

    fn run_real_ffmpeg(ffmpeg: &Path, target: &Path, args: Vec<String>) -> Result<(), String> {
        run_ffmpeg_fallback(
            ffmpeg,
            target,
            Duration::from_secs(30),
            [()],
            "real FFmpeg join test",
            || false,
            |()| args.clone(),
        )
    }

    fn real_clip(ffmpeg: &Path, path: &Path, size: &str, video_s: &str, audio_s: &str) {
        let mut args: Vec<String> = [
            "-loglevel", "error", "-t", video_s, "-f", "lavfi", "-i",
            &format!("testsrc=s={size}:r=30"), "-t", audio_s, "-f", "lavfi", "-i",
            "sine=r=48000", "-c:v", "h264_mf", "-hw_encoding", "0", "-b:v", "1M", "-pix_fmt",
            "nv12", "-g", "15", "-bf", "0", "-c:a", "libopus",
            // Clipline's trims need edit lists that start on a packet.
            "-use_editlist", "0",
        ]
        .map(str::to_string)
        .to_vec();
        args.push(path.display().to_string());
        run_real_ffmpeg(ffmpeg, path, args).unwrap();
    }

    fn real_input(path: &Path) -> CompilationInput {
        compilation_input(&GroupMember::test(path.to_str().unwrap(), 0)).unwrap()
    }

    fn join_with_real_ffmpeg(ffmpeg: &Path, inputs: &[CompilationInput], output: &Path) {
        run_compilation_passes(
            inputs,
            output,
            &GroupCompilationState::default().begin(),
            || vec![("h264_mf".into(), EncoderBackend::MfSoftware)],
            |segment| clipline_mp4::media_video_stream_file(segment).map_err(|e| e.to_string()),
            |pass, args| run_real_ffmpeg(ffmpeg, &pass.output, args),
        )
        .unwrap();
    }

    #[test]
    fn compilation_joins_a_trim_with_an_empty_audio_track_with_ffmpeg() {
        let Some(ffmpeg) = real_ffmpeg() else { return };
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "empty-audio-track");
        let path = |name: &str| dir.path().join(name);
        real_clip(&ffmpeg, &path("a.mp4"), "320x240", "1", "1");
        real_clip(&ffmpeg, &path("source.mp4"), "320x240", "3", "0.3");
        // The audio ends before the trim starts, which leaves a track without packets.
        let trim = clipline_mp4::trim_keyframe_aligned_file(
            &path("source.mp4"),
            &path("trim.mp4"),
            1.0,
            3.0,
        )
        .unwrap();
        assert!(trim.aligned_start_s > 0.4, "{trim:?}");
        let first = real_input(&path("a.mp4"));
        let silent = real_input(&path("trim.mp4"));
        assert_eq!(silent.audio_track_indices, [0]);

        let inputs = [first.clone(), silent, first];
        let output = path("output.tmp");
        join_with_real_ffmpeg(&ffmpeg, &inputs, &output);

        let pcm = path("output.pcm");
        let mut args: Vec<String> = ["-loglevel", "error", "-i"].map(str::to_string).to_vec();
        args.push(output.display().to_string());
        args.extend(["-map", "0:a", "-ac", "1", "-f", "f32le"].map(str::to_string));
        args.push(pcm.display().to_string());
        run_real_ffmpeg(&ffmpeg, &pcm, args).unwrap();
        let pcm = std::fs::read(&pcm).unwrap();
        let loud: Vec<bool> = pcm
            .as_chunks::<4>()
            .0
            .iter()
            .map(|sample| f32::from_le_bytes(*sample).abs() > 0.02)
            .collect();
        let lengths = clip_lengths(&inputs);
        let gap = lengths[0] as usize..(lengths[0] + lengths[1]) as usize;
        let margin = 480; // 10 ms
        assert!(!loud[gap.start + 2 * margin..gap.end - margin].contains(&true));
        assert!(loud[gap.start - 5 * margin..gap.start].contains(&true));
        assert!(loud[gap.end..gap.end + 2 * margin].contains(&true), "the next clip starts on time");
    }

    #[test]
    fn compilation_joins_clips_from_a_folder_with_a_hash_with_ffmpeg() {
        let Some(ffmpeg) = real_ffmpeg() else { return };
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "clips #1 test's");
        let output = dir.path().join("output.tmp");
        let fixture = |name: &str, size: &str| {
            let path = dir.path().join(name);
            real_clip(&ffmpeg, &path, size, "1", "1");
            real_input(&path)
        };
        let inputs = [fixture("a.mp4", "320x240"), fixture("b.mp4", "320x240"), fixture("c.mp4", "640x360")];
        join_with_real_ffmpeg(&ffmpeg, &inputs, &output);

        let video = clipline_mp4::media_video_stream_file(&output).unwrap();
        assert_eq!((video.width, video.height, video.samples), (320, 240, 90));
        let expected: f64 = inputs.iter().map(|input| input.duration_s).sum();
        let duration = clipline_mp4::movie_duration_s_file(&output).unwrap().unwrap();
        assert!((duration - expected).abs() < 0.05, "{duration} instead of {expected}");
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

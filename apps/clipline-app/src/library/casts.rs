//! Local preview, export and background analysis. Only the bottom HUD is decoded into memory.
//! A seek and a burn-in always use the same block boundaries and pre-roll.
use super::*;
use crate::league_combo::hud::{
    Analysis, Detector, Profile, BLOCK, CONFIRM_FRAMES, FPS, FRAME_BYTES,
};
use clipline_events::LeagueInput;

#[path = "casts/store.rs"]
mod store;
#[path = "casts/worker.rs"]
mod worker;
pub(crate) use worker::*;

#[tauri::command]
pub async fn league_casts(
    path: String,
    block: u32,
    settings: tauri::State<'_, StorageSettings>,
) -> Result<Analysis, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let clip = validate_clip_path_in_root(&root, &path)?;
        let (inputs, profile) = read_inputs(&clip)?;
        if let Some(hit) = store::Snapshot::open(&clip, &inputs, profile).and_then(|s| s.get(block))
        {
            return Ok(hit);
        }
        Scan::new(&clip, &inputs, profile).analyze(block)
    })
    .await
    .map_err(|e| format!("Combo review failed ({e})"))?
}

fn read_inputs(clip: &Path) -> Result<(Vec<LeagueInput>, Profile), String> {
    let Some(markers) = util::read_markers_checked(clip)? else {
        return Ok((Vec::new(), Profile::Standard));
    };
    parse_inputs(markers)
}

fn parse_inputs(markers: ClipMarkers) -> Result<(Vec<LeagueInput>, Profile), String> {
    validate_inputs(&markers.league_inputs)?;
    let profile = profile_for(&markers);
    Ok((markers.league_inputs, profile))
}

fn profile_for(markers: &ClipMarkers) -> Profile {
    match markers
        .player_summary
        .as_ref()
        .map(|p| p.champion_name.as_str())
    {
        Some(name) if name.eq_ignore_ascii_case("Neeko") => Profile::Neeko,
        Some(name)
            if name.eq_ignore_ascii_case("Lee Sin") || name.eq_ignore_ascii_case("LeeSin") =>
        {
            Profile::LeeSin
        }
        Some(name) if name.eq_ignore_ascii_case("Kai'Sa") || name.eq_ignore_ascii_case("KaiSa") => {
            Profile::KaiSa
        }
        Some(name) if name.eq_ignore_ascii_case("Twitch") => Profile::Twitch,
        Some(name) if name.eq_ignore_ascii_case("Rakan") => Profile::Rakan,
        Some(name) if name.eq_ignore_ascii_case("Gnar") => Profile::Gnar,
        Some(name) if name.eq_ignore_ascii_case("Viktor") => Profile::Viktor,
        _ => Profile::Standard,
    }
}

fn validate_inputs(inputs: &[LeagueInput]) -> Result<(), String> {
    if inputs.len() > 32768
        || inputs.iter().any(|i| !(-12.0..=86400.0).contains(&i.t_s))
        || inputs.windows(2).any(|w| w[0].t_s > w[1].t_s)
    {
        return Err("Invalid combo timeline.".into());
    }
    Ok(())
}

pub(crate) type ComboBlocks = std::collections::BTreeMap<u32, Analysis>;

// Hydrate all saved sections with marker detail, never with gallery summaries.
pub(super) fn stored_casts(clip: &Path, markers: &ClipMarkers) -> ComboBlocks {
    let inputs = &markers.league_inputs;
    if validate_inputs(inputs).is_err() {
        return ComboBlocks::new();
    }
    let profile = profile_for(markers);
    let Some(file) = store::Snapshot::open(clip, inputs, profile) else {
        return ComboBlocks::new();
    };
    worker::candidates(inputs, profile)
        .into_iter()
        .filter_map(|b| file.get(b).map(|a| (b, a)))
        .collect()
}

pub(super) fn for_trim(clip: &Path, start: f64, end: f64) -> Result<Vec<LeagueInput>, String> {
    let (inputs, profile) = read_inputs(clip)?;
    let first = ((start - f64::from(BLOCK)).max(0.0) / f64::from(BLOCK)).floor() as u32;
    let last = (end / f64::from(BLOCK)).ceil() as u32;
    let blocks =
        (first..last.min(86400 / BLOCK)).filter(|&block| has_candidates(&inputs, block, profile));
    let saved = store::Snapshot::open(clip, &inputs, profile);
    let scan = Scan::new(clip, &inputs, profile);
    let casts = collect_blocks(blocks, |block| {
        if let Some(hit) = saved.as_ref().and_then(|s| s.get(block)) {
            return Ok(hit);
        }
        scan.analyze(block)
    })?;
    let visible = clipline_events::trim_combo(&casts, start, end);
    if visible.is_empty() {
        return Err(
            "No casts detected in this trim. Turn off combo burn-in to save this clip.".into(),
        );
    }
    Ok(visible)
}

fn has_candidates(inputs: &[LeagueInput], block: u32, profile: Profile) -> bool {
    let start = f64::from(block * BLOCK);
    let before = inputs.partition_point(|input| input.t_s < start - profile.lookback(None));
    inputs
        .get(before)
        .is_some_and(|input| input.t_s < start + f64::from(BLOCK) + 0.05)
}

// Pair independent blocks, preserving media order even if the second finishes first.
// Fail the whole trim on a decode error, just as for a single block.
fn collect_blocks(
    mut blocks: impl Iterator<Item = u32>,
    scan: impl Fn(u32) -> Result<Analysis, String> + Sync,
) -> Result<Vec<LeagueInput>, String> {
    let mut casts = Vec::new();
    while let Some(first) = blocks.next() {
        let Some(second) = blocks.next() else {
            casts.extend(scan(first)?.casts);
            break;
        };
        std::thread::scope(|scope| {
            let other = std::thread::Builder::new()
                .name("clipline-combo-export".into())
                .spawn_scoped(scope, || scan(second))
                .map_err(|e| e.to_string())?;
            let left = scan(first);
            let right = other.join().map_err(|_| "Combo analysis interrupted.")?;
            casts.extend(left?.casts);
            casts.extend(right?.casts);
            Ok::<_, String>(())
        })?;
    }
    Ok(casts)
}

fn block_inputs(inputs: &[LeagueInput], seek: f64, end: f64, profile: Profile) -> &[LeagueInput] {
    // A negative timestamp in an editable trim can precede a visible cast.
    // Keep the candidate even when the decoder cannot seek before frame zero.
    let first = inputs.partition_point(|input| input.t_s < seek - profile.lookback(None));
    let after = inputs.partition_point(|input| input.t_s < end + 0.05);
    &inputs[first..after]
}

// Keep recent results in memory only. Compare the exact candidate list so
// editing a binding or timestamp invalidates a block, but an unrelated
// sidecar edit (for example, changing the audio mix) does not.
const CACHE_BLOCKS: usize = 64;

#[derive(PartialEq, serde::Serialize)]
struct VideoStamp {
    size: u64,
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
}

fn stamp(path: &Path) -> Option<VideoStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(VideoStamp {
        size: meta.len(),
        modified: meta.modified().ok()?,
        created: meta.created().ok(),
    })
}

struct CachedBlock {
    path: PathBuf,
    video: VideoStamp,
    profile: Profile,
    block: u32,
    inputs: Vec<LeagueInput>,
    analysis: Analysis,
}

#[derive(Default)]
struct AnalysisCache {
    entries: Mutex<std::collections::VecDeque<CachedBlock>>,
    decoders: [Mutex<()>; 2],
}

impl AnalysisCache {
    fn lookup(
        &self,
        path: &Path,
        block: u32,
        inputs: &[LeagueInput],
        profile: Profile,
        video: &VideoStamp,
    ) -> Option<Analysis> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let index = entries.iter().position(|entry| {
            entry.path == path
                && entry.block == block
                && entry.profile == profile
                && &entry.video == video
                && entry.inputs == inputs
        })?;
        let entry = entries.remove(index)?;
        let result = entry.analysis.clone();
        entries.push_front(entry);
        Some(result)
    }

    fn resolve(
        &self,
        path: &Path,
        block: u32,
        inputs: &[LeagueInput],
        profile: Profile,
        decode: impl FnOnce() -> Result<Analysis, String>,
    ) -> Result<Analysis, String> {
        // A cache hit never waits for another block to finish decoding.
        if let Some(hit) = stamp(path).and_then(|v| self.lookup(path, block, inputs, profile, &v)) {
            return Ok(hit);
        }
        // Adjacent blocks can decode concurrently. Preview and export requests
        // for the same block serialize, then recheck before starting FFmpeg.
        let _permit = self.decoders[block as usize % 2]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if inputs.len() > 256 || inputs.iter().any(|i| i.binding.len() > 128) {
            return decode();
        }
        let Some(video) = stamp(path) else {
            return decode();
        };
        if let Some(hit) = self.lookup(path, block, inputs, profile, &video) {
            return Ok(hit);
        }
        let analysis = decode()?;
        if stamp(path).as_ref() == Some(&video) {
            let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            entries.push_front(CachedBlock {
                path: path.to_owned(),
                video,
                profile,
                block,
                inputs: inputs.to_vec(),
                analysis: analysis.clone(),
            });
            entries.truncate(CACHE_BLOCKS);
        }
        Ok(analysis)
    }
}

// Discover only on the first cache miss of a background job or trim.
// Every decode still verifies the selected runtime immediately before spawn.
struct Scan<'a> {
    clip: &'a Path,
    inputs: &'a [LeagueInput],
    profile: Profile,
    ffmpeg: OnceLock<Result<PathBuf, String>>,
}

impl<'a> Scan<'a> {
    fn new(clip: &'a Path, inputs: &'a [LeagueInput], profile: Profile) -> Self {
        Self {
            clip,
            inputs,
            profile,
            ffmpeg: OnceLock::new(),
        }
    }

    fn analyze(&self, block: u32) -> Result<Analysis, String> {
        let (clip, inputs, profile) = (self.clip, self.inputs, self.profile);
        if block >= 86400 / BLOCK {
            return Err("Invalid combo time range.".into());
        }
        let start = f64::from(block * BLOCK);
        let end = start + f64::from(BLOCK);
        if !has_candidates(inputs, block, profile) {
            return Ok(Analysis {
                calibrated: true,
                ..Default::default()
            });
        }
        let seek = profile.seek(start);
        let relevant = block_inputs(inputs, seek, end, profile);
        static CACHE: OnceLock<AnalysisCache> = OnceLock::new();
        CACHE
            .get_or_init(Default::default)
            .resolve(clip, block, relevant, profile, || {
                let ffmpeg = self.ffmpeg.get_or_init(|| {
                    clipline_capture::ffmpeg::discover()
                        .require("FFmpeg is needed to detect casts")
                        .map_err(|e| e.to_string())
                });
                let ffmpeg = ffmpeg.as_ref().map_err(String::clone)?;
                let (limit, full) = frame_limits(seek, end, relevant, profile);
                let decode =
                    |frames| decode_block(ffmpeg, clip, block, seek, frames, relevant, profile);
                let result = decode(limit)?;
                if !result.calibrated && limit < full {
                    // The HUD can first become visible during the idle tail.
                    // Keep the same "HUD unclear" decision as a full decode.
                    return decode(full);
                }
                Ok(result)
            })
    }
}

fn frame_limits(seek: f64, end: f64, relevant: &[LeagueInput], profile: Profile) -> (usize, usize) {
    // Allow the press window plus delayed confirmation to
    // cross a block boundary. The onset still owns the cast.
    let extra = if profile.delayed_action().is_some_and(|action| {
        let earliest = end - profile.lookback(Some(action)) - CONFIRM_FRAMES as f64 / FPS as f64;
        relevant
            .iter()
            .any(|i| i.action == action && i.t_s >= earliest)
    }) {
        CONFIRM_FRAMES
    } else {
        0
    };
    let full = ((end - seek) as usize) * FPS + 2 + extra;
    // An earlier input can outlast the final one (aiming or delayed confirmation).
    // Count the onset itself and allow two further samples for storm control
    // or Lee Sin's energy check. Never extend the original block boundary.
    let limit = relevant
        .iter()
        .map(|input| {
            let latest = input.t_s + profile.lookback(Some(input.action));
            let delay = if Some(input.action) == profile.delayed_action() {
                CONFIRM_FRAMES
            } else {
                0
            };
            ((latest - seek) * FPS as f64).ceil() as usize + 3 + delay
        })
        .max()
        .unwrap_or(full);
    (limit.min(full), full)
}

fn decode_block(
    ffmpeg: &Path,
    clip: &Path,
    block: u32,
    seek: f64,
    frames: usize,
    relevant: &[LeagueInput],
    profile: Profile,
) -> Result<Analysis, String> {
    let mut command = Command::new(ffmpeg);
    suppress_console(&mut command);
    let filter = format!(
        "fps={FPS}:start_time=0,crop=trunc(ih*4/9)*2:trunc(ih/10)*2:(iw-ow)/2:ih-oh,\
         scale=480:108:flags=area,format=rgb24"
    );
    command
        .args([
            "-v",
            "error",
            "-nostdin",
            "-ss",
            &seek.to_string(),
            "-threads",
            "3",
            "-i",
        ])
        .arg(clip)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", "1"])
        .args([
            "-vf",
            &filter,
            "-frames:v",
            &frames.to_string(),
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child =
        clipline_capture::ffmpeg::spawn_verified(&mut command).map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().expect("piped video output");
    std::thread::scope(|scope| {
        let reader = std::thread::Builder::new()
            .name("clipline-hud".into())
            .spawn_scoped(scope, move || {
                read_frames(stdout, block, relevant, frames, profile)
            })
            .map_err(|e| {
                let _ = child.kill();
                let _ = child.wait();
                e.to_string()
            })?;
        let status = crate::poster::wait_for_frame_extraction(&mut child, Duration::from_secs(30));
        let result = reader.join().map_err(|_| "Combo analysis interrupted.")?;
        match status.map_err(|e| e.to_string())? {
            crate::poster::FrameWait::Exited(s) if s.success() => result,
            crate::poster::FrameWait::Exited(_) => Err("Could not decode the League HUD.".into()),
            crate::poster::FrameWait::TimedOut => Err("League HUD analysis timed out.".into()),
        }
    })
}

fn read_frames(
    mut stream: impl Read,
    block: u32,
    inputs: &[LeagueInput],
    limit: usize,
    profile: Profile,
) -> Result<Analysis, String> {
    let mut detector = Detector::new(block, inputs, profile);
    let mut frame = vec![0; FRAME_BYTES];
    for _ in 0..limit {
        if stream.read(&mut frame[..1]).map_err(|e| e.to_string())? == 0 {
            break;
        }
        stream
            .read_exact(&mut frame[1..])
            .map_err(|_| "Incomplete HUD frame.")?;
        detector.observe(&frame);
    }
    Ok(detector.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_blocks_merge_in_timeline_order_including_an_odd_tail() {
        let casts = collect_blocks(2..5, |block| {
            Ok(Analysis {
                calibrated: true,
                casts: vec![LeagueInput {
                    t_s: f64::from(block),
                    action: clipline_events::LeagueAction::Q,
                    binding: String::new(),
                }],
            })
        })
        .unwrap();
        assert_eq!(
            casts.iter().map(|c| c.t_s).collect::<Vec<_>>(),
            [2., 3., 4.]
        );
    }

    #[test]
    fn any_failed_block_aborts_the_trim() {
        for failed in 0..3 {
            let result = collect_blocks(0..3, |block| {
                if block == failed {
                    Err("bad block".into())
                } else {
                    Ok(Analysis::default())
                }
            });
            assert_eq!(result.unwrap_err(), "bad block");
        }
    }

    #[test]
    fn concurrent_preview_and_export_only_decode_a_block_once() {
        let dir = clipline_test_utils::TestDir::new("clipline-library", "inflight-casts");
        let path = dir.path().join("video.mp4");
        std::fs::write(&path, [0]).unwrap();
        let cache = AnalysisCache::default();
        let calls = AtomicU64::new(0);
        let start = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    start.wait();
                    cache
                        .resolve(&path, 1, &[], Profile::Standard, || {
                            calls.fetch_add(1, Ordering::SeqCst);
                            Ok(Analysis::default())
                        })
                        .unwrap();
                });
            }
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    fn cached_count(
        cache: &AnalysisCache,
        path: &Path,
        block: u32,
        inputs: &[LeagueInput],
        calls: &mut u32,
    ) {
        cache
            .resolve(path, block, inputs, Profile::Standard, || {
                *calls += 1;
                Ok(Analysis::default())
            })
            .unwrap();
    }

    #[test]
    fn export_reuses_preview_only_for_same_media_block_and_inputs() {
        let dir = clipline_test_utils::TestDir::new("clipline-library", "cast-cache");
        let path = dir.path().join("video.mp4");
        std::fs::write(&path, [0]).unwrap();
        let cache = AnalysisCache::default();
        let mut calls = 0;
        let mut inputs = [LeagueInput {
            t_s: 0.5,
            action: clipline_events::LeagueAction::Q,
            binding: "Q".into(),
        }];
        cached_count(&cache, &path, 0, &inputs, &mut calls);
        cached_count(&cache, &path, 0, &inputs, &mut calls);
        assert_eq!(calls, 1);
        inputs[0].binding = "M4".into();
        cached_count(&cache, &path, 0, &inputs, &mut calls);
        assert_eq!(calls, 2);
        cached_count(&cache, &path, 1, &inputs, &mut calls);
        assert_eq!(calls, 3);
        std::fs::write(&path, [0, 1]).unwrap();
        cached_count(&cache, &path, 0, &inputs, &mut calls);
        assert_eq!(calls, 4);
    }

    #[test]
    fn changing_the_champion_profile_invalidates_an_otherwise_identical_block() {
        let dir = clipline_test_utils::TestDir::new("clipline-library", "cast-profile");
        let path = dir.path().join("video.mp4");
        std::fs::write(&path, [0]).unwrap();
        let cache = AnalysisCache::default();
        cache
            .resolve(&path, 1, &[], Profile::Standard, || Ok(Analysis::default()))
            .unwrap();
        let result = cache
            .resolve(&path, 1, &[], Profile::Neeko, || {
                Ok(Analysis {
                    calibrated: true,
                    casts: vec![],
                })
            })
            .unwrap();
        assert!(result.calibrated);
    }

    #[test]
    fn failed_decode_is_retried_and_old_blocks_are_evicted() {
        let dir = clipline_test_utils::TestDir::new("clipline-library", "cast-retry");
        let path = dir.path().join("video.mp4");
        std::fs::write(&path, [0]).unwrap();
        let cache = AnalysisCache::default();
        assert!(cache
            .resolve(&path, 0, &[], Profile::Standard, || Err("failure".into()))
            .is_err());
        let mut calls = 0;
        for i in 0..=CACHE_BLOCKS {
            cached_count(&cache, &path, i as u32, &[], &mut calls);
        }
        cached_count(&cache, &path, 0, &[], &mut calls);
        assert_eq!(calls as usize, CACHE_BLOCKS + 2);
    }

    #[test]
    fn first_block_accepts_a_recent_press_from_before_the_cut() {
        let input = |t_s| LeagueInput {
            t_s,
            action: clipline_events::LeagueAction::Q,
            binding: String::new(),
        };
        let inputs = [input(-1.0), input(-0.05), input(0.7)];
        assert_eq!(
            block_inputs(&inputs, 0.0, 12.0, Profile::Standard),
            &inputs[1..]
        );
    }

    #[test]
    fn gnar_w_keeps_the_next_block_and_trim_start_eligible() {
        let inputs = [LeagueInput {
            t_s: -0.7,
            action: clipline_events::LeagueAction::W,
            binding: String::new(),
        }];
        assert!(has_candidates(&inputs, 0, Profile::Gnar));
        assert!(!has_candidates(&inputs, 0, Profile::Standard));
        assert_eq!(block_inputs(&inputs, 0., 12., Profile::Gnar), &inputs);
    }

    #[test]
    fn viktor_e_can_start_aiming_before_a_trim_or_block_boundary() {
        let input = |t_s| LeagueInput {
            t_s,
            action: clipline_events::LeagueAction::E,
            binding: String::new(),
        };
        let inputs = [input(-3.01), input(-2.45)];
        assert_eq!(
            block_inputs(&inputs, 0., 12., Profile::Viktor),
            &inputs[1..]
        );
        assert!(has_candidates(&[input(9.55)], 1, Profile::Viktor));
        assert!(!has_candidates(&[input(8.99)], 1, Profile::Viktor));
        assert!(!has_candidates(&[input(10.3)], 1, Profile::Standard));
    }

    fn press(action: clipline_events::LeagueAction, t_s: f64) -> LeagueInput {
        LeagueInput {
            action,
            t_s,
            binding: String::new(),
        }
    }

    #[test]
    fn idle_tail_stops_after_the_last_possible_cast_and_energy_check() {
        let inputs = [press(clipline_events::LeagueAction::W, 14.)];
        assert_eq!(
            frame_limits(8., 24., &inputs, Profile::LeeSin),
            (6 * FPS + FPS / 2 + 3, 16 * FPS + 2)
        );
    }

    #[test]
    fn earlier_delayed_spell_outlasts_later_short_press() {
        use clipline_events::LeagueAction::*;
        let inputs = [press(Q, 9.), press(W, 10.)];
        assert_eq!(
            frame_limits(0., 12., &inputs, Profile::Rakan).0,
            11 * FPS + 3 * FPS / 4 + 3
        );
    }

    #[test]
    fn confirmation_can_cross_the_block_boundary() {
        let inputs = [press(clipline_events::LeagueAction::E, 11.9)];
        let full = 12 * FPS + 2 + CONFIRM_FRAMES;
        assert_eq!(frame_limits(0., 12., &inputs, Profile::KaiSa), (full, full));
    }

    #[test]
    fn early_stop_preserves_the_original_end_for_ordinary_spells() {
        let inputs = [press(clipline_events::LeagueAction::Q, 11.99)];
        let full = 12 * FPS + 2;
        assert_eq!(
            frame_limits(0., 12., &inputs, Profile::Standard),
            (full, full)
        );
    }

    #[test]
    fn truncated_frame_fails_cleanly() {
        assert!(read_frames(&[0; 32][..], 0, &[], 1, Profile::Standard).is_err());
    }

    #[test]
    fn empty_sections_need_no_decoder() {
        let scan = Scan::new(Path::new("absent.mp4"), &[], Profile::Standard);
        assert!(scan.analyze(2).unwrap().casts.is_empty());
        assert!(scan.ffmpeg.get().is_none());
    }

    #[test]
    #[ignore = "requires a local League recording with an input sidecar and FFmpeg"]
    fn review_local_hud() {
        let clip = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap());
        let (inputs, _) = read_inputs(&clip).unwrap();
        let end = inputs.last().unwrap().t_s + 1.0;
        let casts = for_trim(&clip, 0., end).unwrap();
        for event in &casts {
            println!("{:.3} {:?}", event.t_s, event.action);
        }
        assert!(casts.len() <= inputs.len());
    }
}

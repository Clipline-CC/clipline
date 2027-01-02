//! Local HUD cast analysis: on-demand preview, export, checkpoints and background worker.
use super::*;
#[cfg(feature = "tauri-shell")]
use tauri::Emitter;
use crate::league_combo::hud::{Analysis, Detector, Profile, BLOCK, FPS, FRAME_BYTES};
use crate::owned_file::sha256_hex;
use clipline_events::LeagueInput;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, RecvTimeoutError};

// HUD continuity, summoner timers and E-Flash order affect every champion.
const VERSION: u32 = 58;
const CACHE_BLOCKS: usize = 64;
const DECODER_THREADS: usize = 4;

pub(crate) type ComboBlocks = BTreeMap<u32, Analysis>;

#[derive(Clone, Serialize)]
pub(crate) struct ComboProgress { name: String, done: usize, total: usize, phase: &'static str }

#[derive(Default)]
pub(crate) struct ComboJobs(Mutex<Queue>);

#[derive(Default)]
struct Queue {
    pending: VecDeque<String>,
    queued: HashSet<String>,
    completed: HashMap<String, Completed>,
    active: Option<String>,
    priority: bool,
    running: bool,
    progress: Option<ComboProgress>,
    updates: HashMap<String, tokio::sync::oneshot::Sender<Result<ComboBlocks, String>>>,
}

impl Queue {
    fn add(&mut self, path: &str, priority: bool) {
        if self.active.as_deref() == Some(path) { return; }
        let new = self.queued.insert(path.into());
        if priority {
            if !new { self.pending.retain(|p| p != path); }
            self.pending.push_front(path.into());
            self.priority = true;
        } else if new {
            self.pending.push_back(path.into());
        }
    }
    fn next(&mut self) -> Option<String> {
        self.active = self.pending.pop_front();
        if let Some(p) = &self.active { self.queued.remove(p); }
        self.priority = false;
        self.running = self.active.is_some();
        self.active.clone()
    }
    fn yield_to_priority(&mut self) -> bool {
        if self.priority {
            if let Some(a) = self.active.take() {
                if self.queued.insert(a.clone()) { self.pending.insert(1, a); }
            }
            return true;
        }
        false
    }
}

impl ComboJobs {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }

    fn drain(&self, mut analyze: impl FnMut(&str)) {
        loop {
            // Drop the guard before analysis polls priority or reports progress.
            let next = self.lock().next();
            let Some(path) = next else { break };
            analyze(&path);
            self.lock().progress = None;
        }
    }
}

#[crate::ipc::command]
pub(crate) fn combo_analysis_status(jobs: crate::ipc::State<'_, ComboJobs>) -> Option<ComboProgress> { jobs.lock().progress.clone() }

#[crate::ipc::command]
pub async fn league_casts(path: String, block: u32, settings: crate::ipc::State<'_, StorageSettings>) -> Result<Analysis, String> {
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let clip = validate_clip_path_in_root(&clips_dir(&media_dir)?, &path)?;
        let (inputs, champion) = read_inputs(&clip)?;
        let profile = Profile::champion(&champion);
        if let Some(saved) = Snapshot::open(&clip, &inputs, &champion) {
            if let Some(hit) = saved.get(block) { return Ok(hit); }
            if saved.outdated() { return Ok(Analysis::default()); }
        }
        Scan::new(&clip, &inputs, profile).analyze(block)
    }).await.map_err(|e| format!("Combo review failed ({e})"))?
}

fn read_inputs(clip: &Path) -> Result<(Vec<LeagueInput>, String), String> {
    let Some(m) = util::read_markers_checked(clip)? else { return Ok(Default::default()) };
    validate_inputs(&m.league_inputs)?;
    Ok((m.league_inputs, m.player_summary.map_or_else(String::new, |p| p.champion_name)))
}

fn champion(m: &ClipMarkers) -> &str {
    m.player_summary.as_ref().map_or("", |p| &p.champion_name)
}

pub(super) fn profile_for(m: &ClipMarkers) -> Profile {
    Profile::champion(champion(m))
}

fn validate_inputs(inputs: &[LeagueInput]) -> Result<(), String> {
    if inputs.len() > clipline_events::MAX_LEAGUE_INPUTS || inputs.iter().any(|i| !(-12.0..=86400.0).contains(&i.t_s)) || inputs.windows(2).any(|w| w[0].t_s > w[1].t_s) {
        return Err("Invalid combo timeline.".into());
    }
    Ok(())
}

fn has_candidates(inputs: &[LeagueInput], block: u32, profile: Profile) -> bool {
    let start = f64::from(block * BLOCK);
    let idx = inputs.partition_point(|i| i.t_s < start - profile.lookback(None));
    inputs.get(idx).is_some_and(|i| i.t_s < start + f64::from(BLOCK) + 0.05)
}

fn candidates(inputs: &[LeagueInput], profile: Profile) -> Vec<u32> {
    let Some(last) = inputs.last() else { return vec![] };
    let end = ((last.t_s + profile.lookback(None)) / f64::from(BLOCK)).floor() as u32;
    (0..=end.min(86400 / BLOCK - 1)).filter(|&b| has_candidates(inputs, b, profile)).collect()
}

pub(super) fn stored_casts(clip: &Path, markers: &ClipMarkers) -> (ComboBlocks, bool) {
    let inputs = &markers.league_inputs;
    if validate_inputs(inputs).is_err() { return Default::default(); }
    let Some(file) = Snapshot::open(clip, inputs, champion(markers)) else { return Default::default() };
    (file.blocks(), file.outdated())
}

/// Takes the next blocks for one decoder. Blocks overlap, so reading neighbors in one pass
/// decodes fewer frames. Stretches get shorter towards the end, so that all workers finish together.
fn next_stretch(pending: &mut VecDeque<u32>, workers: usize) -> Option<Vec<u32>> {
    let longest = (pending.len() / (2 * workers)).clamp(1, 8);
    let first = *pending.front()?;
    let len = pending.iter().zip(first..).take(longest).take_while(|(b, next)| *b == next).count();
    Some(pending.drain(..len).collect())
}

/// How many decoders keep the whole CPU busy.
fn background_workers() -> usize {
    (std::thread::available_parallelism().map_or(1, usize::from) / DECODER_THREADS).clamp(1, 8)
}

pub(crate) fn casts_for_range(clip: &Path, start: f64, end: f64) -> Result<Vec<LeagueInput>, String> {
    let (inputs, champion) = read_inputs(clip)?;
    let scan = Scan::new(clip, &inputs, Profile::champion(&champion));
    let saved = Snapshot::open(clip, &inputs, &champion);
    trim_casts(&scan, saved.as_ref(), start, end)
}

/// The saved blocks a trim can use, and the ones it still has to scan.
fn trim_blocks(scan: &Scan<'_>, saved: Option<&Snapshot<'_>>, start: f64, end: f64) -> (ComboBlocks, Vec<u32>) {
    let first = ((start - f64::from(BLOCK)).max(0.0) / f64::from(BLOCK)).floor() as u32;
    let last = ((end / f64::from(BLOCK)).ceil() as u32).min(86400 / BLOCK);
    // Presses after the cut, or too early for the strip to carry into it, can't be missing
    // from the trim. The strip holds six casts that are less than 2s apart.
    let earliest = start - 12.05 - scan.profile.longest_delay();
    let index = |t: f64| scan.inputs.partition_point(|i| i.t_s < t);
    let inputs = &scan.inputs[index(earliest)..index(end + 0.05)];
    let split = |saved: Option<&Snapshot<'_>>| {
        let (mut hits, mut missing) = (ComboBlocks::new(), Vec::new());
        for b in first..last {
            if let Some(hit) = saved.and_then(|s| s.get(b)) {
                hits.insert(b, hit);
            } else if has_candidates(inputs, b, scan.profile) {
                missing.push(b);
            }
        }
        (hits, missing)
    };
    let (hits, missing) = split(saved);
    if missing.is_empty() || !saved.is_some_and(Snapshot::outdated) { return (hits, missing); }
    // Two detector versions can place a cast near a block's edge differently,
    // so don't fill the gaps of older results. Scan the whole range instead.
    split(None)
}

/// Keeps the casts that an older version found in blocks whose HUD can't be read now.
fn keep_saved(fresh: &mut ComboBlocks, unreadable: &[u32], saved: &Snapshot<'_>) {
    let mut kept = ComboBlocks::new();
    for &b in unreadable {
        let Some(mut old) = saved.get(b) else { continue };
        // The new version can place a cast on the other side of the edge. It's in already then.
        // If the older version had that neighbor too, they were always two casts.
        let near = |a: &LeagueInput, b: &LeagueInput| a.binding == b.binding && (a.t_s - b.t_s).abs() < 0.25;
        // Otherwise two casts need two presses, one of them between the casts. Hwei's two keys show one frame apart.
        let two = |a: &LeagueInput, b: &LeagueInput| {
            let (first, last) = (a.t_s.min(b.t_s), a.t_s.max(b.t_s));
            let presses = |from: f64| saved.inputs.iter().filter(|i| i.binding == a.binding && (from..=last).contains(&i.t_s)).count();
            presses(first - 0.5) > 1 && (last - first < 0.025 || presses(first) > 0)
        };
        for side in [b.wrapping_sub(1), b + 1] {
            let Some(next) = fresh.get(&side) else { continue };
            let before = saved.get(side);
            let known = |n: &LeagueInput| before.as_ref().is_some_and(|a| a.casts.iter().any(|o| near(o, n)));
            old.casts.retain(|c| !next.casts.iter().any(|n| near(n, c) && !known(n) && !two(n, c)));
        }
        kept.insert(b, old);
    }
    fresh.extend(kept);
}

fn trim_casts(scan: &Scan<'_>, saved: Option<&Snapshot<'_>>, start: f64, end: f64) -> Result<Vec<LeagueInput>, String> {
    let (mut by_block, missing) = trim_blocks(scan, saved, start, end);
    let (mut unreadable, mut missing) = (Vec::new(), VecDeque::from(missing));
    while let Some(g) = next_stretch(&mut missing, 1) {
        for (b, a) in g.iter().copied().zip(scan.group(&g, None)?) {
            if a.calibrated { by_block.insert(b, a); } else { unreadable.push(b); }
        }
    }
    if let Some(saved) = saved { keep_saved(&mut by_block, &unreadable, saved); }
    let casts: Vec<_> = by_block.into_values().flat_map(|a| a.casts).collect();
    Ok(clipline_events::trim_combo(&casts, start, end))
}

#[derive(Clone, PartialEq, Serialize)]
pub(super) struct VideoStamp { pub(super) size: u64, modified: std::time::SystemTime, created: Option<std::time::SystemTime> }

pub(super) fn stamp_of(m: &std::fs::Metadata) -> Option<VideoStamp> {
    Some(VideoStamp { size: m.len(), modified: m.modified().ok()?, created: m.created().ok() })
}

pub(super) fn stamp(path: &Path) -> Option<VideoStamp> {
    match crate::windows::plain_file(path) {
        Ok(Some(file)) => {
            return Some(VideoStamp {
                size: file.size, modified: file.modified, created: Some(file.created),
            })
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        _ => {}
    }
    stamp_of(&std::fs::metadata(path).ok()?)
}

#[derive(Clone, Copy)]
struct Section<'a> { block: u32, inputs: &'a [LeagueInput], limit: usize, full: usize }
struct CachedBlock { path: PathBuf, video: VideoStamp, profile: Profile, block: u32, inputs: Vec<LeagueInput>, analysis: Analysis }

#[derive(Default)]
struct AnalysisCache { entries: Mutex<VecDeque<CachedBlock>>, decoders: [Mutex<()>; 32] }

impl AnalysisCache {
    fn lookup(&self, path: &Path, block: u32, inputs: &[LeagueInput], profile: Profile, video: &VideoStamp) -> Option<Analysis> {
        let mut q = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let i = q.iter().position(|e| e.path == path && e.block == block && e.profile == profile && &e.video == video && e.inputs == inputs)?;
        let e = q.remove(i)?;
        let r = e.analysis.clone();
        q.push_front(e);
        Some(r)
    }

    /// Requests from Review for the same block wait for each other. They don't wait for a
    /// background stretch, which takes much longer than the one block they need.
    fn resolve(&self, path: &Path, sections: &[Section<'_>], profile: Profile, background: bool, decode: impl FnOnce(&[Section<'_>]) -> Result<Vec<Analysis>, String>) -> Result<Vec<Analysis>, String> {
        let hit = |s: &Section<'_>, v: &VideoStamp| self.lookup(path, s.block, s.inputs, profile, v);
        if let Some(all) = stamp(path).and_then(|v| sections.iter().map(|s| hit(s, &v)).collect::<Option<Vec<_>>>()) { return Ok(all); }
        let mut lanes: Vec<_> = sections.iter().map(|s| s.block as usize % self.decoders.len()).collect();
        lanes.sort_unstable(); lanes.dedup();
        if background { lanes.clear(); }
        let _permits: Vec<_> = lanes.into_iter().map(|l| self.decoders[l].lock().unwrap_or_else(|e| e.into_inner())).collect();
        let Some(video) = stamp(path) else { return decode(sections) };
        let mut results: Vec<_> = sections.iter().map(|s| hit(s, &video)).collect();
        let missing: Vec<_> = sections.iter().zip(&results).filter_map(|(s, h)| h.is_none().then_some(*s)).collect();
        if !missing.is_empty() {
            let fresh = decode(&missing)?;
            if fresh.len() != missing.len() { return Err("Incomplete combo analysis.".into()); }
            if stamp(path).as_ref() == Some(&video) {
                let mut q = self.entries.lock().unwrap_or_else(|e| e.into_inner());
                for (s, a) in missing.iter().zip(&fresh) {
                    if s.inputs.len() <= 256 && s.inputs.iter().all(|i| i.binding.len() <= 128) {
                        q.push_front(CachedBlock { path: path.to_owned(), video: video.clone(), profile, block: s.block, inputs: s.inputs.to_vec(), analysis: a.clone() });
                    }
                }
                q.truncate(CACHE_BLOCKS);
            }
            for (slot, res) in results.iter_mut().filter(|r| r.is_none()).zip(fresh) { *slot = Some(res); }
        }
        results.into_iter().collect::<Option<_>>().ok_or_else(|| "Incomplete combo analysis.".into())
    }
}

struct Scan<'a> { clip: &'a Path, inputs: &'a [LeagueInput], profile: Profile, ffmpeg: OnceLock<Result<PathBuf, String>> }

impl<'a> Scan<'a> {
    fn new(clip: &'a Path, inputs: &'a [LeagueInput], profile: Profile) -> Self { Self { clip, inputs, profile, ffmpeg: OnceLock::new() } }
    fn analyze(&self, block: u32) -> Result<Analysis, String> {
        if block >= 86400 / BLOCK { return Err("Invalid combo time range.".into()); }
        if !has_candidates(self.inputs, block, self.profile) { return Ok(Analysis { calibrated: true, ..Default::default() }); }
        self.group(&[block], None).map(|mut r| r.remove(0))
    }
    fn section(&self, block: u32) -> Section<'a> {
        let start = f64::from(block * BLOCK);
        let (seek, end) = (self.profile.seek(start), start + f64::from(BLOCK));
        let a = self.inputs.partition_point(|i| i.t_s < seek - self.profile.lookback(None));
        let inputs = &self.inputs[a..];
        let b = inputs.partition_point(|i| i.t_s < end);
        // Only earlier presses can extend the scan. Later ones can still own a
        // cooldown we see in the overlap, including on a full-length retry.
        let (limit, full) = frame_limits(seek, end, &inputs[..b], self.profile);
        let through = seek + full as f64 / FPS as f64;
        let count = b + inputs[b..].partition_point(|i| i.t_s < through);
        Section { block, inputs: &inputs[..count], limit, full }
    }
    fn group(&self, blocks: &[u32], stop: Option<&AtomicBool>) -> Result<Vec<Analysis>, String> {
        let sections: Vec<_> = blocks.iter().map(|&block| self.section(block)).collect();
        static CACHE: OnceLock<AnalysisCache> = OnceLock::new();
        CACHE.get_or_init(Default::default).resolve(self.clip, &sections, self.profile, stop.is_some(), |missing| {
            static FG: [Mutex<()>; 2] = [Mutex::new(()), Mutex::new(())];
            static NEVER: AtomicBool = AtomicBool::new(false);
            let _fg = stop.is_none().then(|| FG[missing[0].block as usize % 2].lock().unwrap_or_else(|e| e.into_inner()));
            let background = stop.is_some();
            let stop = stop.unwrap_or(&NEVER);
            if stop.load(Ordering::Relaxed) { return Err("Combo analysis interrupted.".into()); }
            let ffmpeg = self.ffmpeg.get_or_init(|| clipline_capture::ffmpeg::discover().require("FFmpeg is needed to detect casts").map_err(|e| e.to_string()));
            decode_sections(ffmpeg.as_ref().map_err(String::clone)?, self.clip, missing, self.profile, background, stop)
        })
    }
}

struct Window<'a> { section: Section<'a>, start: usize }

fn frame_limits(seek: f64, end: f64, relevant: &[LeagueInput], profile: Profile) -> (usize, usize) {
    let mut extra = 0;
    let limit = relevant.iter().map(|i| {
        let delay = profile.confirm_frames(i.action);
        let latest = i.t_s + profile.lookback(Some(i.action));
        // A cooldown after the end can still move its cast back into this block.
        let past = ((latest - end).max(0.) * FPS as f64).ceil() as usize;
        if latest + delay as f64 / FPS as f64 >= end && i.t_s < end { extra = extra.max(past + delay); }
        ((latest - seek) * FPS as f64).ceil() as usize + 3 + delay
    }).max();
    let full = ((end - seek) as usize) * FPS + 2 + extra;
    (limit.unwrap_or(full).min(full), full)
}

fn decode_sections(ffmpeg: &Path, clip: &Path, sections: &[Section<'_>], profile: Profile, background: bool, stop: &AtomicBool) -> Result<Vec<Analysis>, String> {
    let seek = profile.seek(f64::from(sections[0].block * BLOCK));
    let windows: Vec<_> = sections.iter().map(|&section| {
        let local = profile.seek(f64::from(section.block * BLOCK));
        Window { section, start: ((local - seek) * FPS as f64) as usize }
    }).collect();
    let windows = &windows[..];
    // Blocks missing in between are cached, but FFmpeg still has to read them.
    let blocks = u64::from(sections[sections.len() - 1].block - sections[0].block + 1);
    let frames = windows.iter().map(|w| w.start + w.section.full).max().unwrap_or(0);
    let filter = format!("fps={FPS}:start_time=0,crop=trunc(ih*4/9)*2:trunc(ih/10)*2:(iw-ow)/2:ih-oh,scale=480:108:flags=area,format=rgb24");
    let mut cmd = Command::new(ffmpeg);
    if background { clipline_capture::ffmpeg::run_in_background(&mut cmd) } else { suppress_console(&mut cmd) }
    cmd.args(["-v", "error", "-nostdin", "-ss", &seek.to_string(), "-threads", &DECODER_THREADS.to_string(), "-i"]).arg(clip)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", "1", "-vf", &filter, "-frames:v", &frames.to_string(), "-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = clipline_capture::ffmpeg::spawn_verified(&mut cmd).map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().expect("piped video output");
    let complete = AtomicBool::new(false);
    std::thread::scope(|s| {
        let reader = std::thread::Builder::new().name("clipline-hud".into())
            .spawn_scoped(s, || read_frames(stdout, windows, profile, &complete))
            .map_err(|e| { let _ = child.kill(); let _ = child.wait(); e.to_string() })?;
        let status = crate::poster::wait_for_frame_extraction_until(&mut child, Duration::from_secs(30 * blocks), || stop.load(Ordering::Relaxed) || complete.load(Ordering::Relaxed));
        let result = reader.join().map_err(|_| "Combo analysis interrupted.")?;
        let status = status.map_err(|e| e.to_string())?;
        // Most blocks are decided before FFmpeg reaches the last frame it may need.
        if complete.load(Ordering::Relaxed) { return result; }
        match status {
            crate::poster::FrameWait::Exited(s) if s.success() => result,
            crate::poster::FrameWait::Exited(_) => Err("Could not decode the League HUD.".into()),
            crate::poster::FrameWait::TimedOut => Err("League HUD analysis timed out.".into()),
        }
    })
}

/// Sets `complete` when no window needs more frames.
fn read_frames(mut stream: impl Read, windows: &[Window<'_>], profile: Profile, complete: &AtomicBool) -> Result<Vec<Analysis>, String> {
    let mut detectors: Vec<_> = windows.iter().map(|w| Detector::new(w.section.block, w.section.inputs, profile)).collect();
    let mut frame = vec![0; FRAME_BYTES];
    let mut ends: Vec<_> = windows.iter().map(|w| w.start + w.section.limit).collect();
    for idx in 0.. {
        for ((w, d), end) in windows.iter().zip(&detectors).zip(&mut ends) {
            // The HUD hasn't shown by the usual end. Read everything, in case it still does.
            if idx == w.start + w.section.limit && !d.calibrated() { *end = w.start + w.section.full; }
        }
        if ends.iter().all(|&end| idx >= end) {
            complete.store(true, Ordering::Relaxed);
            break;
        }
        if stream.read(&mut frame[..1]).map_err(|e| e.to_string())? == 0 { break; }
        stream.read_exact(&mut frame[1..]).map_err(|_| "Incomplete HUD frame.")?;
        for ((w, d), end) in windows.iter().zip(&mut detectors).zip(&ends) {
            if (w.start..*end).contains(&idx) { d.observe(&frame); }
        }
    }
    Ok(detectors.into_iter().map(Detector::finish).collect())
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    version: u32,
    fingerprint: String,
    // Older files folded the detector rules into the source fingerprint.
    rules: Option<String>,
    blocks: BTreeMap<u32, SavedBlock>,
}
#[derive(Serialize, Deserialize)]
struct SavedBlock { calibrated: bool, casts: Vec<SavedCast> }
#[derive(Serialize, Deserialize)]
struct SavedCast {
    frame: u32,
    source: usize,
    alternate: bool,
    /// Index into `Profile::alternates`. Omitted for the first so existing files stay valid.
    #[serde(default, skip_serializing_if = "is_first")]
    variant: usize,
}
fn is_first(variant: &usize) -> bool { *variant == 0 }

struct Snapshot<'a> {
    path: PathBuf,
    clip: &'a Path,
    video: VideoStamp,
    inputs: &'a [LeagueInput],
    profile: Profile,
    data: Checkpoint,
    replacement: Option<Checkpoint>,
    updating: bool,
}

fn checkpoint_root() -> PathBuf {
    crate::settings::persistence::local_cache_base().join("combo-analysis")
}

pub(super) fn checkpoint_id(clip: &Path) -> io::Result<String> {
    Ok(sha256_hex(clip.canonicalize()?.as_os_str().as_encoded_bytes()))
}

// The MP4 and markers have moved, but metadata can still fail. Keep the old
// checkpoint until the caller commits the rename. Validate it against the
// moved recording and its inputs before binding it to the new path.
pub(super) fn copy_renamed_checkpoint(old_id: &str, target: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
    let root = checkpoint_root();
    let old_path = root.join(format!("{old_id}.json"));
    // A cache that Review can't use must not prevent a file rename.
    let saved = match util::read_json_sidecar::<Checkpoint>(&old_path) {
        Ok(Some(saved)) => saved,
        Ok(None) => return Ok(None),
        Err(error) => {
            tracing::warn!(event = "rename_combo_checkpoint_unreadable", %error);
            return Ok(None);
        }
    };
    let (inputs, champion) = match read_inputs(target) {
        Ok(inputs) => inputs,
        Err(error) => {
            tracing::warn!(event = "rename_combo_inputs_unreadable", %error);
            return Ok(None);
        }
    };
    if inputs.is_empty() { return Ok(None); }
    let old = Snapshot::from_checkpoint(target, &inputs, &champion, old_path, old_id, Some(saved))
        .ok_or("Could not validate saved combos.")?;
    if old.data.blocks.is_empty() && !old.outdated() { return Ok(None); }
    let id = checkpoint_id(target).map_err(|e| e.to_string())?;
    if id == old_id { return Ok(None); }
    let path = root.join(format!("{id}.json"));
    let mut new = Snapshot::from_checkpoint(target, &inputs, &champion, path, &id, None)
        .ok_or("Could not rekey saved combos.")?;
    // Legacy checkpoints included the detector rules in their fingerprint.
    // Store them separately without upgrading the detector or rescanning.
    new.data.version = old.data.version;
    new.data.rules = Some(old.data.rules.unwrap_or_else(|| {
        Profile::legacy_rules(&champion, old.data.version).cache_key()
    }));
    new.data.blocks = old.data.blocks;
    new.persist()?;
    Ok(Some((old.path, new.path)))
}

impl<'a> Snapshot<'a> {
    fn open(clip: &'a Path, inputs: &'a [LeagueInput], champion: &str) -> Option<Self> {
        Self::open_in(&checkpoint_root(), clip, inputs, champion)
    }

    fn open_in(root: &Path, clip: &'a Path, inputs: &'a [LeagueInput], champion: &str) -> Option<Self> {
        if inputs.is_empty() { return None; }
        let id = checkpoint_id(clip).ok()?;
        let path = root.join(format!("{id}.json"));
        let saved = util::read_json_sidecar::<Checkpoint>(&path).ok().flatten();
        Self::from_checkpoint(clip, inputs, champion, path, &id, saved)
    }

    fn from_checkpoint(clip: &'a Path, inputs: &'a [LeagueInput], champion: &str, path: PathBuf,
                       id: &str, saved: Option<Checkpoint>) -> Option<Self> {
        let video = stamp(clip)?;
        let profile = Profile::champion(champion);
        let rules = profile.cache_key();
        let digest = |key: &str| serde_json::to_vec(&(&id, &video, key, inputs)).ok().map(|b| sha256_hex(&b));
        let fingerprint = digest(&format!("champion:{}", Profile::champion_key(champion)))?;
        let mut data = Checkpoint { version: VERSION, fingerprint, rules: Some(rules.clone()), blocks: BTreeMap::new() };
        let mut replacement = None;
        if let Some(saved) = saved.filter(|s| (1..=VERSION).contains(&s.version)) {
            let (same_source, same_rules) = match &saved.rules {
                Some(key) => (saved.fingerprint == data.fingerprint, *key == rules),
                None => {
                    let legacy = Profile::legacy_rules(champion, saved.version).cache_key();
                    let matches = saved.fingerprint == digest(&legacy)?
                        || (saved.version == 1 && saved.fingerprint == digest(Profile::original_key(champion))?);
                    (matches, legacy == rules)
                }
            };
            if same_source {
                if saved.version != VERSION || !same_rules {
                    replacement = Some(std::mem::replace(&mut data, saved));
                } else {
                    data.blocks = saved.blocks;
                }
            }
        }
        Some(Self { path, clip, video, inputs, profile, data, replacement, updating: false })
    }

    fn outdated(&self) -> bool { self.replacement.is_some() }

    fn begin_update(&mut self) -> Result<(), String> {
        self.data = self.replacement.take().ok_or("No combo update available.")?;
        self.updating = true;
        Ok(())
    }

    fn blocks(&self) -> ComboBlocks {
        self.data.blocks.keys().filter_map(|&b| self.get(b).map(|a| (b, a))).collect()
    }

    fn get(&self, block: u32) -> Option<Analysis> {
        let saved = self.data.blocks.get(&block)?;
        if block >= 86400 / BLOCK || (!saved.calibrated && !saved.casts.is_empty()) || saved.casts.len() > self.inputs.len() { return None; }
        let (mut casts, mut prev) = (Vec::with_capacity(saved.casts.len()), 0);
        for e in &saved.casts {
            let (input, t_s) = (self.inputs.get(e.source)?, f64::from(e.frame) / FPS as f64);
            if e.frame < prev || e.frame / (FPS as u32 * BLOCK) != block
                || !(-0.05..=self.profile.lookback(Some(input.action)) + 0.001).contains(&(t_s - input.t_s)) { return None; }
            prev = e.frame;
            let action = if e.alternate { *self.profile.alternates(input.action).get(e.variant)? } else { input.action };
            casts.push(LeagueInput { t_s, action, binding: input.binding.clone() });
        }
        Some(Analysis { calibrated: saved.calibrated, casts })
    }
    fn save(&mut self, block: u32, result: &Analysis) -> Result<(), String> {
        let casts = result.casts.iter().map(|c| {
            let end = self.inputs.partition_point(|i| i.t_s <= c.t_s + 0.05);
            let (source, input) = self.inputs[..end].iter().enumerate().rev()
                .take_while(|(_, i)| i.t_s >= c.t_s - 3.01)
                .find(|(_, i)| i.binding == c.binding && (c.action == i.action || self.profile.alternates(i.action).contains(&c.action)))
                .ok_or("No source for detected cast")?;
            let variant = self.profile.alternates(input.action).iter().position(|&a| a == c.action);
            Ok::<_, String>(SavedCast {
                frame: (c.t_s * FPS as f64).round() as u32, source,
                alternate: variant.is_some(), variant: variant.unwrap_or(0),
            })
        }).collect::<Result<_, _>>()?;
        self.data.blocks.insert(block, SavedBlock { calibrated: result.calibrated, casts });
        if self.get(block).is_none() { return Err("Invalid analysis block".into()); }
        // A requested refresh builds in memory. Readers keep seeing the previous
        // checkpoint until every block succeeds, including across pauses or exit.
        if self.updating { return Ok(()); }
        self.persist()
    }

    fn persist(&self) -> Result<(), String> {
        let bytes = serde_json::to_vec(&self.data).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > util::MAX_JSON_SIDECAR_BYTES { return Err("Analysis too large".into()); }
        std::fs::create_dir_all(self.path.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let res = (|| -> io::Result<()> {
            std::fs::File::create_new(&tmp)?.write_all(&bytes)?;
            if stamp(self.clip).as_ref() != Some(&self.video) { return Err(io::Error::other("Recording changed")); }
            crate::windows::replace_file(&tmp, &self.path)
        })();
        if res.is_err() { let _ = std::fs::remove_file(&tmp); }
        res.map_err(|e| e.to_string())
    }
}

fn fill_blocks(
    saved: &mut Snapshot<'_>,
    blocks: &[u32],
    mut budget: impl FnMut() -> Option<usize>,
    mut report: impl FnMut(&'static str, usize, usize),
    scan: impl Fn(&[u32], &AtomicBool) -> Result<Vec<Analysis>, String> + Sync,
) -> Result<bool, String> {
    if saved.outdated() { return Ok(false); }
    let total = blocks.len();
    let mut remaining: Vec<_> = blocks.iter().copied().filter(|&b| saved.get(b).is_none()).collect();
    if remaining.is_empty() {
        return Ok(!saved.updating);
    }
    let (mut done, mut paused) = (total - remaining.len(), false);
    while done < total {
        let Some(workers) = budget() else {
            report("idle", 0, 0);
            return Ok(false);
        };
        if workers == 0 {
            if !paused {
                report("paused", done, total);
                paused = true;
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        paused = false;
        report("running", done, total);
        let (count, pending, stop, mut failure) =
            (workers.min(remaining.len()), Mutex::new(VecDeque::from(remaining.clone())), AtomicBool::new(false), None);
        std::thread::scope(|s| {
            let (tx, rx) = mpsc::channel();
            for _ in 0..count {
                let (tx, stop, pending, scan) = (tx.clone(), &stop, &pending, &scan);
                if let Err(e) = std::thread::Builder::new().name("combo-decode".into()).spawn_scoped(s, move || {
                    while !stop.load(Ordering::Relaxed) {
                        let Some(g) = next_stretch(&mut pending.lock().unwrap(), workers) else { break };
                        let r = scan(&g, stop);
                        let failed = r.is_err();
                        if tx.send((g, r)).is_err() || failed {
                            break;
                        }
                    }
                }) {
                    failure = Some(e.to_string());
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
            drop(tx);
            loop {
                let msg = rx.recv_timeout(Duration::from_millis(75));
                if !stop.load(Ordering::Relaxed) && budget() != Some(workers) {
                    stop.store(true, Ordering::Relaxed);
                }
                let (g, res) = match msg {
                    Ok(v) => v,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => break,
                };
                if stop.load(Ordering::Relaxed) {
                    continue;
                }
                let step = res.and_then(|rs| {
                    if rs.len() != g.len() {
                        return Err("Incomplete combo analysis.".into());
                    }
                    for (b, a) in g.into_iter().zip(rs) {
                        saved.save(b, &a)?;
                        done += 1;
                        if done < total {
                            report("running", done, total);
                        }
                    }
                    Ok(())
                });
                if let Err(e) = step {
                    failure = Some(e);
                    stop.store(true, Ordering::Relaxed);
                }
            }
        });
        if let Some(e) = failure {
            return Err(e);
        }
        remaining.retain(|&b| saved.get(b).is_none());
    }
    if saved.updating { saved.persist()?; }
    report("complete", total, total);
    Ok(true)
}

#[derive(Clone)]
struct Completed {
    video: VideoStamp,
    markers: VideoStamp,
    checkpoint: PathBuf,
    saved: VideoStamp,
}

impl Completed {
    fn read(clip: &Path, checkpoint: &Path) -> Option<Self> {
        Some(Self {
            video: stamp(clip)?,
            markers: stamp(&clip.with_extension("markers.json"))?,
            checkpoint: checkpoint.into(),
            saved: stamp(checkpoint)?,
        })
    }

    fn current(&self, clip: &Path) -> bool {
        stamp(clip).as_ref() == Some(&self.video)
            && stamp(&clip.with_extension("markers.json")).as_ref() == Some(&self.markers)
            && stamp(&self.checkpoint).as_ref() == Some(&self.saved)
    }
}

pub(crate) fn queue_combo_analysis<'a>(
    app: &AppHandle,
    paths: impl IntoIterator<Item = &'a str>,
    priority: bool,
) {
    let Some(jobs) = app.try_state::<ComboJobs>() else { return };
    let paths: Vec<_> = paths.into_iter().collect();
    let mut todo = Vec::new();
    if !priority {
        let present: HashSet<_> = paths.iter().copied().collect();
        jobs.lock().completed.retain(|p, _| present.contains(p.as_str()));
    }
    for p in paths {
        let done = jobs.lock().completed.get(p).cloned();
        if !priority && done.is_some_and(|d| d.current(Path::new(p))) { continue; }
        todo.push(p);
    }
    let mut q = jobs.lock();
    for p in todo { q.add(p, priority); }
    start_worker(app, &mut q);
}

#[crate::ipc::command]
pub(crate) async fn update_combo_analysis(app: AppHandle, path: String) -> Result<ComboBlocks, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let jobs = app.state::<ComboJobs>();
        let mut q = jobs.lock();
        if q.updates.contains_key(&path) { return Err("Update already queued.".into()); }
        // An automatic pass for this path could already be finishing. Ensure
        // the worker sees the explicit request even in that case.
        q.pending.retain(|p| p != &path);
        q.queued.insert(path.clone());
        q.pending.push_front(path.clone());
        q.priority = true;
        q.updates.insert(path, tx);
        start_worker(&app, &mut q);
    }
    rx.await.map_err(|_| "Combo update interrupted.".to_string())?
}

fn start_worker(app: &AppHandle, q: &mut Queue) {
    if q.running || q.pending.is_empty() {
        return;
    }
    q.running = true;
    let app = app.clone();
    if std::thread::Builder::new()
        .name("combo-analysis".into())
        .spawn(move || {
            let jobs = app.state::<ComboJobs>();
            jobs.drain(|path| {
                let update = jobs.lock().updates.remove(path);
                let result = analyze_clip(&app, &jobs, path, update.is_some());
                if result.is_err() {
                    tracing::warn!(event = "combo_analysis_incomplete");
                    let progress = jobs.lock().progress.take();
                    if let Some(p) = progress {
                        let _ = app.emit("combo-analysis", ComboProgress { phase: "failed", ..p });
                    }
                }
                if let Some(tx) = update { let _ = tx.send(result); }
            });
        })
        .is_err()
    {
        q.running = false;
        q.updates.clear();
        tracing::warn!(event = "combo_worker_unavailable");
    }
}

fn analyze_clip(app: &AppHandle, jobs: &ComboJobs, path: &str, update: bool) -> Result<ComboBlocks, String> {
    let storage = app.state::<StorageSettings>();
    let media = storage.media_dir();
    let clip = validate_clip_path(&media, path)?;
    let skipped = || if update { Err("Combo analysis unavailable.".into()) } else { Ok(ComboBlocks::new()) };
    let before = stamp(&clip.with_extension("markers.json"));
    let Some(markers) = util::read_markers_checked(&clip)? else { return skipped() };
    let name: String = markers
        .player_summary
        .as_ref()
        .map(|p| p.champion_name.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| clip.file_stem()?.to_str())
        .unwrap_or("League")
        .chars()
        .take(64)
        .collect();
    let inputs = &markers.league_inputs;
    validate_inputs(inputs)?;
    let profile = profile_for(&markers);
    let Some(mut saved) = Snapshot::open(&clip, inputs, champion(&markers)) else { return skipped() };
    let remember = |saved: &Snapshot<'_>| {
        if let Some(done) = Completed::read(&clip, &saved.path) {
            if done.video == saved.video && Some(&done.markers) == before.as_ref() {
                jobs.lock().completed.insert(path.into(), done);
            }
        }
    };
    if update {
        saved.begin_update()?;
    } else if saved.outdated() {
        remember(&saved);
        return skipped();
    }
    let (blocks, runtime, scan) =
        (candidates(inputs, profile), app.state::<crate::app::RuntimeState>(), Scan::new(&clip, inputs, profile));
    let completed = fill_blocks(
        &mut saved,
        &blocks,
        || {
            // Finish an explicit update before switching clips. Its interim work
            // lives only in memory so the old file stays readable.
            if (!update && jobs.lock().priority) || storage.media_dir() != media || !clip.is_file() {
                return None;
            }
            let inner = runtime.0.lock().unwrap_or_else(|e| e.into_inner());
            if inner.exiting || inner.quit_requested {
                return None;
            }
            if inner.active_game.is_some() || inner.last_recorder_status.as_ref().is_some_and(|s| s.full_session) {
                return Some(0);
            }
            Some(background_workers())
        },
        |phase, done, total| {
            let p = ComboProgress { name: name.clone(), done, total, phase };
            jobs.lock().progress = Some(p.clone());
            let _ = app.emit("combo-analysis", p);
        },
        |g, stop| scan.group(g, Some(stop)),
    )?;
    if !completed {
        if update { return Err("Combo update interrupted.".into()); }
        jobs.lock().yield_to_priority();
    } else {
        remember(&saved);
    }
    Ok(if update { saved.blocks() } else { ComboBlocks::new() })
}

#[cfg(test)]
#[path = "casts/tests.rs"]
mod tests;

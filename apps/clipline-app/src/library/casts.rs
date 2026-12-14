//! Local HUD cast analysis: on-demand preview, export, checkpoints and background worker.
use super::*;
use crate::league_combo::hud::{Analysis, Detector, Profile, BLOCK, FPS, FRAME_BYTES};
use crate::owned_file::sha256_hex;
use clipline_events::LeagueInput;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, RecvTimeoutError};
use tauri::Emitter;

// Glowing spell borders could interrupt calibration for any champion.
const VERSION: u32 = 2;
const CACHE_BLOCKS: usize = 64;

pub(crate) type ComboBlocks = BTreeMap<u32, Analysis>;

#[derive(Clone, Serialize)]
pub(crate) struct ComboProgress { name: String, done: usize, total: usize, phase: &'static str }

#[derive(Default)]
pub(crate) struct ComboJobs(Mutex<Queue>);

#[derive(Default)]
struct Queue { pending: VecDeque<String>, active: Option<String>, priority: bool, running: bool, progress: Option<ComboProgress> }

impl Queue {
    fn add(&mut self, path: &str, priority: bool) {
        if self.active.as_deref() == Some(path) { return; }
        if priority { self.pending.retain(|p| p != path); self.pending.push_front(path.into()); self.priority = true; }
        else if !self.pending.iter().any(|p| p == path) { self.pending.push_back(path.into()); }
    }
    fn next(&mut self) -> Option<String> {
        self.active = self.pending.pop_front();
        self.priority = false;
        self.running = self.active.is_some();
        self.active.clone()
    }
    fn yield_to_priority(&mut self) -> bool {
        if self.priority { if let Some(a) = self.active.take() { self.pending.insert(1, a); } return true; }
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

#[tauri::command]
pub(crate) fn combo_analysis_status(jobs: tauri::State<'_, ComboJobs>) -> Option<ComboProgress> { jobs.lock().progress.clone() }

#[tauri::command]
pub async fn league_casts(path: String, block: u32, settings: tauri::State<'_, StorageSettings>) -> Result<Analysis, String> {
    let media_dir = settings.media_dir();
    tauri::async_runtime::spawn_blocking(move || {
        let clip = validate_clip_path_in_root(&clips_dir(&media_dir)?, &path)?;
        let (inputs, profile) = read_inputs(&clip)?;
        if let Some(hit) = Snapshot::open(&clip, &inputs, profile).and_then(|s| s.get(block)) { return Ok(hit); }
        Scan::new(&clip, &inputs, profile).analyze(block)
    }).await.map_err(|e| format!("Combo review failed ({e})"))?
}

fn read_inputs(clip: &Path) -> Result<(Vec<LeagueInput>, Profile), String> {
    match util::read_markers_checked(clip)? { Some(m) => parse_inputs(m), None => Ok((Vec::new(), Profile::default())) }
}

fn parse_inputs(m: ClipMarkers) -> Result<(Vec<LeagueInput>, Profile), String> {
    validate_inputs(&m.league_inputs)?;
    let p = profile_for(&m);
    Ok((m.league_inputs, p))
}

pub(super) fn profile_for(m: &ClipMarkers) -> Profile {
    Profile::champion(m.player_summary.as_ref().map_or("", |p| &p.champion_name))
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

pub(super) fn stored_casts(clip: &Path, markers: &ClipMarkers) -> ComboBlocks {
    let inputs = &markers.league_inputs;
    if validate_inputs(inputs).is_err() { return ComboBlocks::new(); }
    let profile = profile_for(markers);
    let Some(file) = Snapshot::open(clip, inputs, profile) else { return ComboBlocks::new() };
    candidates(inputs, profile).into_iter().filter_map(|b| file.get(b).map(|a| (b, a))).collect()
}

fn pair_blocks(blocks: &[u32], pair: bool) -> VecDeque<Vec<u32>> {
    let (mut out, mut it) = (VecDeque::new(), blocks.iter().copied().peekable());
    while let Some(a) = it.next() {
        let mut g = vec![a];
        if pair && it.peek() == Some(&(a + 1)) { g.push(it.next().unwrap()); }
        out.push_back(g);
    }
    out
}

pub(super) fn for_trim(clip: &Path, start: f64, end: f64) -> Result<Vec<LeagueInput>, String> {
    let (inputs, profile) = read_inputs(clip)?;
    let first = ((start - f64::from(BLOCK)).max(0.0) / f64::from(BLOCK)).floor() as u32;
    let last = (end / f64::from(BLOCK)).ceil() as u32;
    let blocks: Vec<_> = (first..last.min(86400 / BLOCK)).filter(|&b| has_candidates(&inputs, b, profile)).collect();
    let (saved, scan) = (Snapshot::open(clip, &inputs, profile), Scan::new(clip, &inputs, profile));
    let mut missing = Vec::new();
    let mut by_block = BTreeMap::new();
    for &b in &blocks {
        if let Some(hit) = saved.as_ref().and_then(|s| s.get(b)) { by_block.insert(b, hit); } else { missing.push(b); }
    }
    for g in pair_blocks(&missing, true) {
        for (b, a) in g.iter().copied().zip(scan.group(&g, None)?) { by_block.insert(b, a); }
    }
    let casts: Vec<_> = by_block.into_values().flat_map(|a| a.casts).collect();
    let visible = clipline_events::trim_combo(&casts, start, end);
    if visible.is_empty() { return Err("No casts detected in this trim. Turn off combo burn-in to save this clip.".into()); }
    Ok(visible)
}

#[derive(Clone, PartialEq, Serialize)]
struct VideoStamp { size: u64, modified: std::time::SystemTime, created: Option<std::time::SystemTime> }

fn stamp(path: &Path) -> Option<VideoStamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(VideoStamp { size: m.len(), modified: m.modified().ok()?, created: m.created().ok() })
}

#[derive(Clone, Copy)]
struct Section<'a> { block: u32, inputs: &'a [LeagueInput] }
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

    fn resolve(&self, path: &Path, sections: &[Section<'_>], profile: Profile, decode: impl FnOnce(&[Section<'_>]) -> Result<Vec<Analysis>, String>) -> Result<Vec<Analysis>, String> {
        let hit = |s: &Section<'_>, v: &VideoStamp| self.lookup(path, s.block, s.inputs, profile, v);
        if let Some(all) = stamp(path).and_then(|v| sections.iter().map(|s| hit(s, &v)).collect::<Option<Vec<_>>>()) { return Ok(all); }
        let mut lanes: Vec<_> = sections.iter().map(|s| s.block as usize % self.decoders.len()).collect();
        lanes.sort_unstable(); lanes.dedup();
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
    fn group(&self, blocks: &[u32], stop: Option<&AtomicBool>) -> Result<Vec<Analysis>, String> {
        let sections: Vec<_> = blocks.iter().map(|&block| {
            let (start, seek) = (f64::from(block * BLOCK), self.profile.seek(f64::from(block * BLOCK)));
            let a = self.inputs.partition_point(|i| i.t_s < seek - self.profile.lookback(None));
            let b = self.inputs.partition_point(|i| i.t_s < start + f64::from(BLOCK) + 0.05);
            Section { block, inputs: &self.inputs[a..b] }
        }).collect();
        static CACHE: OnceLock<AnalysisCache> = OnceLock::new();
        CACHE.get_or_init(Default::default).resolve(self.clip, &sections, self.profile, |missing| {
            static FG: [Mutex<()>; 2] = [Mutex::new(()), Mutex::new(())];
            static NEVER: AtomicBool = AtomicBool::new(false);
            let _fg = stop.is_none().then(|| FG[missing[0].block as usize % 2].lock().unwrap_or_else(|e| e.into_inner()));
            let stop = stop.unwrap_or(&NEVER);
            if stop.load(Ordering::Relaxed) { return Err("Combo analysis interrupted.".into()); }
            let ffmpeg = self.ffmpeg.get_or_init(|| clipline_capture::ffmpeg::discover().require("FFmpeg is needed to detect casts").map_err(|e| e.to_string()));
            decode_sections(ffmpeg.as_ref().map_err(String::clone)?, self.clip, missing, self.profile, stop)
        })
    }
}

struct Window<'a> { section: Section<'a>, start: usize, limit: usize, full: usize }

fn frame_limits(seek: f64, end: f64, relevant: &[LeagueInput], profile: Profile) -> (usize, usize) {
    let mut extra = 0;
    let limit = relevant.iter().map(|i| {
        let delay = profile.confirm_frames(i.action);
        let latest = i.t_s + profile.lookback(Some(i.action));
        if latest + delay as f64 / FPS as f64 >= end { extra = extra.max(delay); }
        ((latest - seek) * FPS as f64).ceil() as usize + 3 + delay
    }).max();
    let full = ((end - seek) as usize) * FPS + 2 + extra;
    (limit.unwrap_or(full).min(full), full)
}

fn decode_sections(ffmpeg: &Path, clip: &Path, sections: &[Section<'_>], profile: Profile, stop: &AtomicBool) -> Result<Vec<Analysis>, String> {
    let seek = profile.seek(f64::from(sections[0].block * BLOCK));
    let mut windows: Vec<_> = sections.iter().map(|&section| {
        let (start, local) = (f64::from(section.block * BLOCK), profile.seek(f64::from(section.block * BLOCK)));
        let (limit, full) = frame_limits(local, start + f64::from(BLOCK), section.inputs, profile);
        Window { section, start: ((local - seek) * FPS as f64) as usize, limit, full }
    }).collect();
    let mut out = decode_windows(ffmpeg, clip, seek, &windows, profile, stop)?;
    for (w, res) in windows.iter_mut().zip(&mut out) {
        if !res.calibrated && w.limit < w.full {
            w.start = 0; w.limit = w.full;
            *res = decode_windows(ffmpeg, clip, profile.seek(f64::from(w.section.block * BLOCK)), std::slice::from_ref(w), profile, stop)?.remove(0);
        }
    }
    Ok(out)
}

fn decode_windows(ffmpeg: &Path, clip: &Path, seek: f64, windows: &[Window<'_>], profile: Profile, stop: &AtomicBool) -> Result<Vec<Analysis>, String> {
    if stop.load(Ordering::Relaxed) { return Err("Combo analysis interrupted.".into()); }
    let frames = windows.iter().map(|w| w.start + w.limit).max().unwrap_or(0);
    let filter = format!("fps={FPS}:start_time=0,crop=trunc(ih*4/9)*2:trunc(ih/10)*2:(iw-ow)/2:ih-oh,scale=480:108:flags=area,format=rgb24");
    let mut cmd = Command::new(ffmpeg);
    suppress_console(&mut cmd);
    cmd.args(["-v", "error", "-nostdin", "-ss", &seek.to_string(), "-threads", "3", "-i"]).arg(clip)
        .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-filter_threads", "1", "-vf", &filter, "-frames:v", &frames.to_string(), "-f", "rawvideo", "pipe:1"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = clipline_capture::ffmpeg::spawn_verified(&mut cmd).map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().expect("piped video output");
    std::thread::scope(|s| {
        let reader = std::thread::Builder::new().name("clipline-hud".into())
            .spawn_scoped(s, move || read_frames(stdout, windows, frames, profile))
            .map_err(|e| { let _ = child.kill(); let _ = child.wait(); e.to_string() })?;
        let status = crate::poster::wait_for_frame_extraction_until(&mut child, Duration::from_secs(30 * windows.len() as u64), || stop.load(Ordering::Relaxed));
        let result = reader.join().map_err(|_| "Combo analysis interrupted.")?;
        match status.map_err(|e| e.to_string())? {
            crate::poster::FrameWait::Exited(s) if s.success() => result,
            crate::poster::FrameWait::Exited(_) => Err("Could not decode the League HUD.".into()),
            crate::poster::FrameWait::TimedOut => Err("League HUD analysis timed out.".into()),
        }
    })
}

fn read_frames(mut stream: impl Read, windows: &[Window<'_>], limit: usize, profile: Profile) -> Result<Vec<Analysis>, String> {
    let mut detectors: Vec<_> = windows.iter().map(|w| Detector::new(w.section.block, w.section.inputs, profile)).collect();
    let mut frame = vec![0; FRAME_BYTES];
    for idx in 0..limit {
        if stream.read(&mut frame[..1]).map_err(|e| e.to_string())? == 0 { break; }
        stream.read_exact(&mut frame[1..]).map_err(|_| "Incomplete HUD frame.")?;
        for (w, d) in windows.iter().zip(&mut detectors) {
            if (w.start..w.start + w.limit).contains(&idx) { d.observe(&frame); }
        }
    }
    Ok(detectors.into_iter().map(Detector::finish).collect())
}

#[derive(Serialize, Deserialize)]
struct Checkpoint { version: u32, fingerprint: String, blocks: BTreeMap<u32, SavedBlock> }
#[derive(Serialize, Deserialize)]
struct SavedBlock { calibrated: bool, casts: Vec<SavedCast> }
#[derive(Serialize, Deserialize)]
struct SavedCast { frame: u32, source: usize, alternate: bool }

struct Snapshot<'a> { path: PathBuf, clip: &'a Path, video: VideoStamp, inputs: &'a [LeagueInput], profile: Profile, data: Checkpoint }

impl<'a> Snapshot<'a> {
    fn open(clip: &'a Path, inputs: &'a [LeagueInput], profile: Profile) -> Option<Self> {
        Self::open_in(&crate::settings::persistence::local_cache_base().join("combo-analysis"), clip, inputs, profile)
    }
    fn open_in(root: &Path, clip: &'a Path, inputs: &'a [LeagueInput], profile: Profile) -> Option<Self> {
        if inputs.is_empty() { return None; }
        let (video, id) = (stamp(clip)?, sha256_hex(clip.canonicalize().ok()?.as_os_str().as_encoded_bytes()));
        let path = root.join(format!("{id}.json"));
        let fingerprint = sha256_hex(&serde_json::to_vec(&(&id, &video, profile.cache_key(), inputs)).ok()?);
        let data = util::read_json_sidecar::<Checkpoint>(&path).ok().flatten()
            .filter(|f| f.version == VERSION && f.fingerprint == fingerprint)
            .unwrap_or_else(|| Checkpoint { version: VERSION, fingerprint, blocks: BTreeMap::new() });
        Some(Self { path, clip, video, inputs, profile, data })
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
            casts.push(LeagueInput { t_s, action: if e.alternate { self.profile.alternate(input.action)? } else { input.action }, binding: input.binding.clone() });
        }
        Some(Analysis { calibrated: saved.calibrated, casts })
    }
    fn save(&mut self, block: u32, result: &Analysis) -> Result<(), String> {
        let casts = result.casts.iter().map(|c| {
            let end = self.inputs.partition_point(|i| i.t_s <= c.t_s + 0.05);
            let (source, input) = self.inputs[..end].iter().enumerate().rev()
                .take_while(|(_, i)| i.t_s >= c.t_s - 3.01)
                .find(|(_, i)| i.binding == c.binding && (c.action == i.action || self.profile.alternate(i.action) == Some(c.action)))
                .ok_or("No source for detected cast")?;
            Ok::<_, String>(SavedCast { frame: (c.t_s * FPS as f64).round() as u32, source, alternate: input.action != c.action })
        }).collect::<Result<_, _>>()?;
        self.data.blocks.insert(block, SavedBlock { calibrated: result.calibrated, casts });
        if self.get(block).is_none() { return Err("Invalid analysis block".into()); }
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
    let total = blocks.len();
    let mut remaining: Vec<_> = blocks.iter().copied().filter(|&b| saved.get(b).is_none()).collect();
    if remaining.is_empty() {
        return Ok(false);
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
        let groups = pair_blocks(&remaining, workers > 1);
        let (count, pending, stop, mut failure) =
            (workers.min(groups.len()), Mutex::new(groups), AtomicBool::new(false), None);
        std::thread::scope(|s| {
            let (tx, rx) = mpsc::channel();
            for _ in 0..count {
                let (tx, stop, pending, scan) = (tx.clone(), &stop, &pending, &scan);
                if let Err(e) = std::thread::Builder::new().name("combo-decode".into()).spawn_scoped(s, move || {
                    while !stop.load(Ordering::Relaxed) {
                        let Some(g) = pending.lock().unwrap().pop_front() else { break };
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
    report("complete", total, total);
    Ok(true)
}

pub(crate) fn queue_combo_analysis<'a, R: Runtime>(
    app: &AppHandle<R>,
    paths: impl IntoIterator<Item = &'a str>,
    priority: bool,
) {
    let Some(jobs) = app.try_state::<ComboJobs>() else { return };
    let mut q = jobs.lock();
    for p in paths {
        q.add(p, priority);
    }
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
                if analyze_clip(&app, &jobs, path).is_err() {
                    tracing::warn!(event = "combo_analysis_incomplete");
                    let progress = jobs.lock().progress.take();
                    if let Some(p) = progress {
                        let _ = app.emit("combo-analysis", ComboProgress { phase: "failed", ..p });
                    }
                }
            });
        })
        .is_err()
    {
        q.running = false;
        tracing::warn!(event = "combo_worker_unavailable");
    }
}

fn analyze_clip<R: Runtime>(app: &AppHandle<R>, jobs: &ComboJobs, path: &str) -> Result<(), String> {
    let storage = app.state::<StorageSettings>();
    let media = storage.media_dir();
    let clip = validate_clip_path(&media, path)?;
    let Some(markers) = util::read_markers_checked(&clip)? else { return Ok(()) };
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
    let (inputs, profile) = parse_inputs(markers)?;
    let Some(mut saved) = Snapshot::open(&clip, &inputs, profile) else { return Ok(()) };
    let (blocks, runtime, scan) =
        (candidates(&inputs, profile), app.state::<crate::app::RuntimeState>(), Scan::new(&clip, &inputs, profile));
    let completed = fill_blocks(
        &mut saved,
        &blocks,
        || {
            if jobs.lock().priority || storage.media_dir() != media || !clip.is_file() {
                return None;
            }
            let inner = runtime.0.lock().unwrap_or_else(|e| e.into_inner());
            if inner.exiting || inner.quit_requested {
                return None;
            }
            if inner.active_game.is_some() || inner.last_recorder_status.as_ref().is_some_and(|s| s.full_session) {
                return Some(0);
            }
            Some(usize::from(inner.settings.league.combo_decoders.clamp(1, 4)))
        },
        |phase, done, total| {
            let p = ComboProgress { name: name.clone(), done, total, phase };
            jobs.lock().progress = Some(p.clone());
            let _ = app.emit("combo-analysis", p);
        },
        |g, stop| scan.group(g, Some(stop)),
    )?;
    if !completed {
        jobs.lock().yield_to_priority();
    } else {
        tracing::info!(event = "combo_analysis_ready", blocks = blocks.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_events::LeagueAction::{self, *};
    use clipline_test_utils::TestDir;

    fn press(action: LeagueAction, t_s: f64) -> LeagueInput { LeagueInput { t_s, action, binding: "Shift+Q".into() } }

    #[test]
    fn auto_charge_end_survives_idle_tail_and_checkpoint_reload() {
        let dir = TestDir::new("combo", "casts");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let profile = Profile::champion("Galio");
        let keys = [press(W, 10.4)];
        assert_eq!(candidates(&keys, profile), [0, 1]);
        let seek = profile.seek(12.);
        let (limit, _) = frame_limits(seek, 24., &keys, profile);
        assert!(limit >= ((12.5 - seek) * FPS as f64) as usize + 2);
        let cast = press(W, 12.5);
        let mut saved = Snapshot::open_in(dir.path(), &clip, &keys, profile).unwrap();
        saved.save(1, &Analysis { calibrated: true, casts: vec![cast.clone()] }).unwrap();
        let reopened = Snapshot::open_in(dir.path(), &clip, &keys, profile).unwrap();
        assert_eq!(reopened.get(1).unwrap().casts, [cast]);
        assert!(Snapshot::open_in(dir.path(), &clip, &keys, Profile::default()).unwrap().get(1).is_none());
    }

    #[test]
    fn worker_allows_priority_and_status_updates_during_analysis() {
        let jobs = ComboJobs::default();
        for path in ["a", "b"] { jobs.lock().add(path, false); }
        let mut seen = Vec::new();
        jobs.drain(|path| {
            let mut q = jobs.0.try_lock().expect("analysis must release the queue");
            assert_eq!(q.active.as_deref(), Some(path));
            if path == "a" { q.add("c", true); }
            seen.push(path.to_owned());
        });
        assert_eq!(seen, ["a", "c", "b"]);
        assert!(!jobs.lock().running);
    }

    #[test]
    fn cached_half_of_pair_is_not_decoded_twice() {
        let dir = TestDir::new("combo", "casts");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let (cache, calls) = (AnalysisCache::default(), AtomicU64::new(0));
        let pair = [Section { block: 31, inputs: &[] }, Section { block: 32, inputs: &[] }];
        cache.resolve(&clip, &pair[1..], Profile::default(), |_| { calls.fetch_add(1, Ordering::SeqCst); Ok(vec![Analysis { calibrated: true, casts: vec![] }]) }).unwrap();
        let res = cache.resolve(&clip, &pair, Profile::default(), |m| { assert_eq!(m.len(), 1); calls.fetch_add(1, Ordering::SeqCst); Ok(vec![Analysis::default()]) }).unwrap();
        assert!(!res[0].calibrated && res[1].calibrated && calls.load(Ordering::SeqCst) == 2);
    }

    #[test]
    fn old_calibration_results_are_reanalyzed_even_for_standard_spells() {
        let dir = TestDir::new("combo", "calibration");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = [press(Q, 1.)];
        let open = || Snapshot::open_in(dir.path(), &clip, &keys, Profile::default()).unwrap();
        let mut old = open();
        old.data.version = 1;
        old.save(0, &Analysis { calibrated: true, casts: vec![] }).unwrap();
        assert!(open().get(0).is_none());
    }

    #[test]
    fn recasts_survive_restart_but_not_video_replacement() {
        let dir = TestDir::new("combo", "casts");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = [press(Q, 1.), press(Q, 14.), press(Q, 26.)];
        let mut s = Snapshot::open_in(dir.path(), &clip, &keys, Profile::champion("LeeSin")).unwrap();
        let cast = LeagueInput { action: RecastQ, ..press(Q, 1.25) };
        s.save(0, &Analysis { calibrated: true, casts: vec![cast.clone()] }).unwrap();
        assert!(!std::fs::read_to_string(&s.path).unwrap().contains("Shift+Q"));
        assert_eq!(Snapshot::open_in(dir.path(), &clip, &keys, Profile::champion("LeeSin")).unwrap().get(0).unwrap().casts, [cast]);
        std::fs::write(&clip, b"changed").unwrap();
        assert!(Snapshot::open_in(dir.path(), &clip, &keys, Profile::champion("LeeSin")).unwrap().get(0).is_none());
    }

    #[test]
    fn priority_resumes_interrupted_clip_first() {
        let mut q = Queue::default();
        for p in ["a", "b", "c"] { q.add(p, false); }
        assert_eq!(q.next().as_deref(), Some("a"));
        q.add("c", true); assert!(q.yield_to_priority());
        assert_eq!((q.next().as_deref(), q.next().as_deref()), (Some("c"), Some("a")));
    }

    #[test]
    fn speed_change_replans_only_remaining_blocks() {
        let dir = TestDir::new("combo", "casts");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = [press(Q, 1.), press(Q, 14.), press(Q, 26.)];
        let (workers, seen) = (std::cell::Cell::new(1), Mutex::new(Vec::new()));
        let mut saved = Snapshot::open_in(dir.path(), &clip, &keys, Profile::default()).unwrap();
        assert!(fill_blocks(&mut saved, &[0, 1, 2], || Some(workers.get()), |_, d, _| if d == 1 { workers.set(2); }, |g, _| {
            seen.lock().unwrap().push(g.to_vec()); Ok(vec![Analysis::default(); g.len()])
        }).unwrap());
        let seen = seen.lock().unwrap();
        assert!(seen.first() == Some(&vec![0]) && seen.last() == Some(&vec![1, 2]) && seen.iter().filter(|g| g.contains(&0)).count() == 1);
    }

    #[test]
    fn interrupted_decode_never_writes_a_checkpoint() {
        let dir = TestDir::new("combo", "casts");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = [press(Q, 1.), press(Q, 14.), press(Q, 26.)];
        let mut saved = Snapshot::open_in(dir.path(), &clip, &keys, Profile::default()).unwrap();
        let started = AtomicBool::new(false);
        let complete = fill_blocks(
            &mut saved, &[0],
            || (!started.load(Ordering::SeqCst)).then_some(1),
            |phase, _, _| assert_ne!(phase, "complete"),
            |_, stop| {
                started.store(true, Ordering::SeqCst);
                let start = Instant::now();
                while !stop.load(Ordering::Relaxed) {
                    assert!(start.elapsed() < Duration::from_secs(3));
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err("interrupted".into())
            },
        ).unwrap();
        assert!(!complete && !saved.path.exists());
    }

    #[test]
    fn shield_confirmation_can_cross_the_end_of_a_block() {
        let p = Profile::champion("Tahm Kench");
        let (limit, _) = frame_limits(11., 24., &[press(E, 23.8)], p);
        assert!(limit > 16 * FPS);
        assert_eq!(frame_limits(11., 24., &[press(W, 14.)], p), (3 * FPS + FPS / 2 + FPS / 3 + 3, 13 * FPS + 2));
    }

    #[test]
    fn idle_tail_includes_delayed_cast() {
        assert_eq!(frame_limits(8., 24., &[press(W, 14.)], Profile::champion("LeeSin")), (6 * FPS + FPS / 2 + 3, 16 * FPS + 2));
    }

    #[test]
    fn partial_frame_is_an_error() {
        assert!(read_frames(&[0; 32][..], &[], 1, Profile::default()).is_err());
    }

    #[test]
    fn empty_blocks_skip_the_decoder() {
        assert!(Scan::new(Path::new("absent.mp4"), &[], Profile::default()).analyze(2).unwrap().casts.is_empty());
    }

    #[test]
    #[ignore = "compare cold analysis with a prepared CLIPLINE_TEST_LEAGUE_VIDEO"]
    fn benchmark_local_combo() {
        clipline_capture::ffmpeg::set_candidate_check(crate::ffmpeg_runtime::candidate_allowed);
        let path = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap()).canonicalize().unwrap();
        let (inputs, profile) = read_inputs(&path).unwrap();
        let (saved, blocks, scan) = (Snapshot::open(&path, &inputs, profile).unwrap(), candidates(&inputs, profile), Scan::new(&path, &inputs, profile));
        let dir = TestDir::new("combo", "benchmark");
        let mut trial = Snapshot::open_in(dir.path(), &path, &inputs, profile).unwrap();
        let workers = std::env::var("CLIPLINE_TEST_DECODERS").map(|n| n.parse::<usize>().unwrap()).unwrap_or(1);
        let start = Instant::now();
        fill_blocks(&mut trial, &blocks, || Some(workers), |_, _, _| {}, |g, stop| scan.group(g, Some(stop))).unwrap();
        let mut count = 0;
        for &b in &blocks {
            let (got, exp) = (trial.get(b).unwrap(), saved.get(b).expect("prepare first"));
            assert_eq!((got.calibrated, got.casts.len()), (exp.calibrated, exp.casts.len()), "block {b}");
            for (c, e) in got.casts.iter().zip(&exp.casts) { assert_eq!((c.action, &c.binding), (e.action, &e.binding)); assert!((c.t_s - e.t_s).abs() < 1e-6); }
            count += got.casts.len();
        }
        println!("{} blocks, {count} casts in {:?}", blocks.len(), start.elapsed());
    }
}

//! One worker for saved matches and library backfill. A playhead request
//! still uses the foreground path and shares the same decoder permits.
use super::*;
use std::collections::VecDeque;
use tauri::Emitter;

#[derive(Clone, serde::Serialize)]
pub(crate) struct ComboProgress {
    name: String,
    done: usize,
    total: usize,
    phase: &'static str,
}

#[derive(Default)]
pub(crate) struct ComboJobs(Mutex<Queue>);

#[derive(Default)]
struct Queue {
    pending: VecDeque<String>,
    active: Option<String>,
    priority: bool,
    running: bool,
    progress: Option<ComboProgress>,
}

impl Queue {
    fn add(&mut self, path: &str, priority: bool) {
        if self.active.as_deref() == Some(path) {
            return;
        }
        if priority {
            self.pending.retain(|p| p != path);
            self.pending.push_front(path.into());
            self.priority = true;
        } else if !self.pending.iter().any(|p| p == path) {
            self.pending.push_back(path.into());
        }
    }

    fn next(&mut self) -> Option<String> {
        self.active = self.pending.pop_front();
        self.priority = false;
        self.running = self.active.is_some();
        self.active.clone()
    }

    fn yield_to_priority(&mut self) -> bool {
        if self.priority {
            if let Some(active) = self.active.take() {
                self.pending.insert(1, active);
            }
            return true;
        }
        false
    }
}

impl ComboJobs {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[tauri::command]
pub(crate) fn combo_analysis_status(jobs: tauri::State<'_, ComboJobs>) -> Option<ComboProgress> {
    jobs.lock().progress.clone()
}

pub(crate) fn queue_combo_analysis<'a, R: Runtime>(
    app: &AppHandle<R>,
    paths: impl IntoIterator<Item = &'a str>,
    priority: bool,
) {
    let Some(jobs) = app.try_state::<ComboJobs>() else {
        return;
    };
    let mut q = jobs.lock();
    for path in paths {
        q.add(path, priority);
    }
    if q.running || q.pending.is_empty() {
        return;
    }
    q.running = true;
    let app = app.clone();
    if std::thread::Builder::new()
        .name("combo-analysis".into())
        .spawn(move || run(app))
        .is_err()
    {
        q.running = false;
        tracing::warn!(event = "combo_worker_unavailable");
    }
}

fn run<R: Runtime>(app: AppHandle<R>) {
    let jobs = app.state::<ComboJobs>();
    loop {
        let next = jobs.lock().next();
        let Some(path) = next else {
            return;
        };
        if analyze_clip(&app, &jobs, &path).is_err() {
            tracing::warn!(event = "combo_analysis_incomplete");
            let last = jobs.lock().progress.take();
            if let Some(p) = last {
                let _ = app.emit(
                    "combo-analysis",
                    ComboProgress {
                        phase: "failed",
                        ..p
                    },
                );
            }
        }
        jobs.lock().progress = None;
    }
}

// Count only sections with potential casts, including the next block
// when an input can be confirmed beyond a block boundary.
pub(super) fn candidates(inputs: &[LeagueInput], profile: Profile) -> Vec<u32> {
    let Some(last) = inputs.last() else {
        return vec![];
    };
    let end = ((last.t_s + profile.lookback(None)) / f64::from(BLOCK)).floor() as u32;
    (0..=end.min(86400 / BLOCK - 1))
        .filter(|&b| has_candidates(inputs, b, profile))
        .collect()
}

fn fill(
    saved: &mut store::Snapshot<'_>,
    blocks: &[u32],
    mut proceed: impl FnMut(usize, usize) -> bool,
    mut scan: impl FnMut(u32) -> Result<Analysis, String>,
) -> Result<bool, String> {
    let missing: Vec<_> = blocks
        .iter()
        .copied()
        .filter(|&b| saved.get(b).is_none())
        .collect();
    if missing.is_empty() {
        return Ok(false);
    }
    let total = blocks.len();
    let already_saved = total - missing.len();
    for (done, block) in (already_saved..).zip(missing) {
        if !proceed(done, total) {
            return Ok(false);
        }
        let result = scan(block)?;
        saved.save(block, &result)?;
    }
    proceed(total, total);
    Ok(true)
}

fn analyze_clip<R: Runtime>(
    app: &AppHandle<R>,
    jobs: &ComboJobs,
    path: &str,
) -> Result<(), String> {
    let storage = app.state::<StorageSettings>();
    let media = storage.media_dir();
    let clip = validate_clip_path(&media, path)?;
    let Some(markers) = util::read_markers_checked(&clip)? else {
        return Ok(());
    };
    let name = markers
        .player_summary
        .as_ref()
        .map(|p| p.champion_name.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| clip.file_stem()?.to_str())
        .unwrap_or("League")
        .chars()
        .take(64)
        .collect::<String>();
    let (inputs, profile) = parse_inputs(markers)?;
    let Some(mut saved) = store::Snapshot::open(&clip, &inputs, profile) else {
        return Ok(());
    };
    let blocks = candidates(&inputs, profile);
    let runtime = app.state::<crate::app::RuntimeState>();
    let report = |phase, done, total| {
        let p = ComboProgress {
            name: name.clone(),
            done,
            total,
            phase,
        };
        jobs.lock().progress = Some(p.clone());
        let _ = app.emit("combo-analysis", p);
    };
    let mut interrupted = false;
    let scan = Scan::new(&clip, &inputs, profile);
    let completed = fill(
        &mut saved,
        &blocks,
        |done, total| {
            if done == total {
                report("complete", done, total);
                return true;
            }
            let mut paused = false;
            loop {
                if jobs.lock().yield_to_priority()
                    || storage.media_dir() != media
                    || !clip.is_file()
                {
                    interrupted = true;
                    return false;
                }
                let busy = {
                    let inner = runtime.0.lock().unwrap_or_else(|e| e.into_inner());
                    if inner.exiting || inner.quit_requested {
                        return false;
                    }
                    inner.active_game.is_some()
                        || inner
                            .last_recorder_status
                            .as_ref()
                            .is_some_and(|s| s.full_session)
                };
                if !busy {
                    break;
                }
                if !paused {
                    report("paused", done, total);
                    paused = true;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            report("running", done, total);
            true
        },
        |block| scan.analyze(block),
    )?;
    if interrupted {
        report("idle", 0, 0);
    }
    if completed {
        tracing::info!(event = "combo_analysis_ready", blocks = blocks.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_events::LeagueAction;

    fn presses(times: &[f64]) -> Vec<LeagueInput> {
        times
            .iter()
            .map(|&t_s| LeagueInput {
                t_s,
                action: LeagueAction::Q,
                binding: "Q".into(),
            })
            .collect()
    }

    // Run in isolation, since the Windows app's launch policy is process-wide.
    #[test]
    #[ignore = "compare cold analysis with a prepared CLIPLINE_TEST_LEAGUE_VIDEO"]
    fn benchmark_local_combo() {
        clipline_capture::ffmpeg::set_candidate_check(crate::ffmpeg_runtime::candidate_allowed);
        let path = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap())
            .canonicalize()
            .unwrap();
        let (inputs, profile) = read_inputs(&path).unwrap();
        let saved = store::Snapshot::open(&path, &inputs, profile).unwrap();
        let mut blocks = candidates(&inputs, profile);
        if let Ok(limit) = std::env::var("CLIPLINE_TEST_BLOCKS") {
            blocks.truncate(limit.parse().unwrap());
        }
        assert!(!blocks.is_empty());
        let scan = Scan::new(&path, &inputs, profile);
        let mut count = 0;
        let start = Instant::now();
        for &block in &blocks {
            let timer = Instant::now();
            let result = scan.analyze(block).unwrap();
            let reference = saved.get(block).expect("prepare the recording first");
            assert_eq!(result.calibrated, reference.calibrated, "block {block}");
            assert_eq!(result.casts.len(), reference.casts.len(), "block {block}");
            for (cast, expected) in result.casts.iter().zip(&reference.casts) {
                assert_eq!(cast.action, expected.action);
                assert_eq!(cast.binding, expected.binding);
                assert!((cast.t_s - expected.t_s).abs() < 1e-6);
            }
            count += result.casts.len();
            println!("block {block} in {:?}", timer.elapsed());
        }
        println!(
            "{} blocks, {count} casts in {:?}",
            blocks.len(),
            start.elapsed()
        );
    }

    #[test]
    #[ignore = "writes the app-local analysis cache for CLIPLINE_TEST_LEAGUE_VIDEO"]
    fn prepare_local_recording() {
        let path = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap())
            .canonicalize()
            .unwrap();
        let (inputs, profile) = read_inputs(&path).unwrap();
        let mut saved = store::Snapshot::open(&path, &inputs, profile).unwrap();
        let blocks = candidates(&inputs, profile);
        let scan = Scan::new(&path, &inputs, profile);
        let mut count = 0;
        let start = Instant::now();
        fill(
            &mut saved,
            &blocks,
            |_, _| true,
            |block| {
                count += 1;
                scan.analyze(block)
            },
        )
        .unwrap();
        println!(
            "{} decoded of {} in {:?}",
            count,
            blocks.len(),
            start.elapsed()
        );
        let markers = util::read_markers_checked(&path).unwrap().unwrap();
        let start = Instant::now();
        let restored = stored_casts(&path, &markers);
        assert_eq!(restored.len(), blocks.len());
        println!(
            "Restored {} blocks in {:?}",
            restored.len(),
            start.elapsed()
        );
        let expected = restored
            .values()
            .flat_map(|b| b.casts.iter().cloned())
            .collect::<Vec<_>>();
        let start = Instant::now();
        let original = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap());
        let casts = for_trim(&original, 0., markers.duration_s).unwrap();
        assert_eq!(casts, expected);
        println!("Export read {} casts in {:?}", casts.len(), start.elapsed());
    }

    #[test]
    fn only_candidate_blocks_count_including_a_delayed_cast_at_the_boundary() {
        assert_eq!(
            candidates(&presses(&[10.9, 48.3]), Profile::Rakan),
            [0, 1, 4]
        );
        assert_eq!(
            candidates(&presses(&[10.9, 48.3]), Profile::Standard),
            [0, 4]
        );
        assert!(candidates(&[], Profile::Standard).is_empty());
    }

    #[test]
    fn a_new_open_preempts_between_blocks_without_duplicating_active_work() {
        let mut q = Queue::default();
        q.add("a", false);
        q.add("b", false);
        q.add("c", false);
        assert_eq!(q.next().as_deref(), Some("a"));
        q.add("a", false);
        q.add("c", true);
        assert!(q.yield_to_priority());
        assert_eq!(q.next().as_deref(), Some("c"));
        assert!(!q.yield_to_priority());
        assert_eq!(q.next().as_deref(), Some("a"));
        assert_eq!(q.next().as_deref(), Some("b"));
        assert!(q.next().is_none());
    }

    #[test]
    fn restart_skips_saved_blocks_and_retries_failed_work() {
        let dir = clipline_test_utils::TestDir::new("combo", "resume");
        let clip = dir.path().join("test.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = presses(&[2., 26., 54.]);
        let open =
            || store::Snapshot::open_in(dir.path(), &clip, &keys, Profile::Standard).unwrap();
        let blocks = candidates(&keys, Profile::Standard);
        let mut saved = open();
        let mut progress = Vec::new();
        let result = fill(
            &mut saved,
            &blocks,
            |done, total| {
                progress.push((done, total));
                true
            },
            |b| {
                if b == 2 {
                    Err("decode failed".into())
                } else {
                    Ok(Analysis::default())
                }
            },
        );
        assert!(result.is_err());
        assert_eq!(progress, [(0, 3), (1, 3)]);
        let mut decoded = Vec::new();
        let mut saved = open();
        assert!(fill(
            &mut saved,
            &blocks,
            |_, _| true,
            |b| {
                decoded.push(b);
                Ok(Analysis::default())
            }
        )
        .unwrap());
        assert_eq!(decoded, [2, 4]);
        assert!(!fill(&mut open(), &blocks, |_, _| panic!(), |_| panic!()).unwrap());
    }
}

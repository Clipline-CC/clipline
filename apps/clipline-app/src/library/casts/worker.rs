//! One checkpoint writer for saved matches and library backfill. Background
//! decoders and playhead requests share in-flight sections and the RAM cache.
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
    let scan = Scan::new(&clip, &inputs, profile);
    let completed = pool::fill(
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
            if inner.active_game.is_some()
                || inner
                    .last_recorder_status
                    .as_ref()
                    .is_some_and(|s| s.full_session)
            {
                return Some(0);
            }
            Some(usize::from(
                inner.settings.league.combo_decoders.clamp(1, 4),
            ))
        },
        report,
        |group, stop| scan.group(group, Some(stop)),
    )?;
    if !completed {
        jobs.lock().yield_to_priority();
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
        let dir = clipline_test_utils::TestDir::new("combo", "benchmark");
        let mut trial = store::Snapshot::open_in(dir.path(), &path, &inputs, profile).unwrap();
        let workers = std::env::var("CLIPLINE_TEST_DECODERS")
            .map(|n| n.parse::<usize>().unwrap())
            .unwrap_or(1);
        assert!((1..=4).contains(&workers));
        let start = Instant::now();
        pool::fill(
            &mut trial,
            &blocks,
            || Some(workers),
            |_, _, _| {},
            |group, stop| scan.group(group, Some(stop)),
        )
        .unwrap();
        let elapsed = start.elapsed();
        for &block in &blocks {
            let result = trial.get(block).unwrap();
            let reference = saved.get(block).expect("prepare the recording first");
            assert_eq!(result.calibrated, reference.calibrated, "block {block}");
            assert_eq!(result.casts.len(), reference.casts.len(), "block {block}");
            for (cast, expected) in result.casts.iter().zip(&reference.casts) {
                assert_eq!(cast.action, expected.action);
                assert_eq!(cast.binding, expected.binding);
                assert!((cast.t_s - expected.t_s).abs() < 1e-6);
            }
            count += result.casts.len();
        }
        println!("{} blocks, {count} casts in {:?}", blocks.len(), elapsed);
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
        let start = Instant::now();
        let mut count = 0;
        pool::fill(
            &mut saved,
            &blocks,
            || Some(1),
            |_, done, total| {
                if done < total {
                    count += 1;
                }
            },
            |group, stop| scan.group(group, Some(stop)),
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
    fn pairing_respects_saved_gaps_and_the_low_preset() {
        let blocks = [1, 2, 3, 5, 7, 8];
        assert_eq!(pool::groups(&blocks, 1).len(), blocks.len());
        assert_eq!(
            pool::groups(&blocks, 2),
            [vec![1, 2], vec![3], vec![5], vec![7, 8]]
        );
    }

    #[test]
    fn two_workers_scan_distinct_groups_and_save_each_section_once() {
        let dir = clipline_test_utils::TestDir::new("combo", "parallel");
        let clip = dir.path().join("test.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = presses(&[2., 14., 26., 38.]);
        let mut saved =
            store::Snapshot::open_in(dir.path(), &clip, &keys, Profile::Standard).unwrap();
        let calls = AtomicU64::new(0);
        let mut progress = Vec::new();
        let blocks = [0, 1, 2, 3];
        assert!(pool::fill(
            &mut saved,
            &blocks,
            || Some(2),
            |_, done, _| progress.push(done),
            |group, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                let start = Instant::now();
                while calls.load(Ordering::SeqCst) < 2 {
                    assert!(start.elapsed() < Duration::from_secs(3));
                    std::thread::yield_now();
                }
                Ok(vec![Analysis::default(); group.len()])
            }
        )
        .unwrap());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(progress, [0, 1, 2, 3, 4]);
        assert!(blocks.iter().all(|b| saved.get(*b).is_some()));
    }

    #[test]
    fn interrupted_scan_is_cancelled_and_never_checkpointed() {
        let dir = clipline_test_utils::TestDir::new("combo", "cancel");
        let clip = dir.path().join("test.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = presses(&[2.]);
        let mut saved =
            store::Snapshot::open_in(dir.path(), &clip, &keys, Profile::Standard).unwrap();
        let started = AtomicBool::new(false);
        assert!(!pool::fill(
            &mut saved,
            &[0],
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
            }
        )
        .unwrap());
        assert!(saved.get(0).is_none());
    }

    #[test]
    fn changing_speed_keeps_finished_sections_and_replans_the_rest() {
        let dir = clipline_test_utils::TestDir::new("combo", "speed");
        let clip = dir.path().join("test.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = presses(&[2., 14., 26.]);
        let mut saved =
            store::Snapshot::open_in(dir.path(), &clip, &keys, Profile::Standard).unwrap();
        let workers = std::cell::Cell::new(1);
        let seen = Mutex::new(Vec::new());
        assert!(pool::fill(
            &mut saved,
            &[0, 1, 2],
            || Some(workers.get()),
            |_, done, _| {
                if done == 1 {
                    workers.set(2);
                }
            },
            |group, _| {
                seen.lock().unwrap().push(group.to_vec());
                Ok(vec![Analysis::default(); group.len()])
            }
        )
        .unwrap());
        let seen = seen.lock().unwrap();
        assert_eq!(seen.first().unwrap(), &[0]);
        assert_eq!(seen.last().unwrap(), &[1, 2]);
        assert_eq!(seen.iter().filter(|group| group.contains(&0)).count(), 1);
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
        let result = pool::fill(
            &mut saved,
            &blocks,
            || Some(1),
            |_, done, _| progress.push(done),
            |group, _| {
                if group == [2] {
                    Err("decode failed".into())
                } else {
                    Ok(vec![Analysis::default()])
                }
            },
        );
        assert!(result.is_err());
        assert_eq!(progress, [0, 1]);
        let decoded = Mutex::new(Vec::new());
        let mut saved = open();
        assert!(pool::fill(
            &mut saved,
            &blocks,
            || Some(1),
            |_, _, _| {},
            |group, _| {
                decoded.lock().unwrap().push(group[0]);
                Ok(vec![Analysis::default()])
            }
        )
        .unwrap());
        assert_eq!(*decoded.lock().unwrap(), [2, 4]);
        assert!(!pool::fill(
            &mut open(),
            &blocks,
            || panic!(),
            |_, _, _| panic!(),
            |_, _| panic!()
        )
        .unwrap());
    }
}

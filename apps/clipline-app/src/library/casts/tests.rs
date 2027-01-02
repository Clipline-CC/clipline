use super::*;
use clipline_events::LeagueAction::{self, *};
use clipline_test_utils::TestDir;

fn press(action: LeagueAction, t_s: f64) -> LeagueInput { LeagueInput { t_s, action, binding: "Shift+Q".into() } }

#[test]
fn upload_reads_updated_casts_from_the_replay_even_when_audio_is_remuxed() {
    let dir = TestDir::new("combo", "upload");
    let clip = dir.path().join("old.mp4");
    let video = crate::cloud::two_audio_mp4();
    std::fs::write(&clip, &video).unwrap();
    let mut markers = crate::cloud::audio_markers();
    markers.league_inputs.push(press(Q, 0.25));
    write_marker_sidecar_atomically(&clip, &markers).unwrap();
    let open = || Snapshot::open(&clip, &markers.league_inputs, "").unwrap();
    let mut old = open();
    old.data.version = 2;
    old.save(0, &Analysis { calibrated: true, casts: vec![] }).unwrap();
    let upload = |selected| crate::cloud::prepare_upload_payload(
        &clip, Some(&markers), selected,
        Some(combo_export::Overlay { tiles: HashMap::new(), corner: Default::default(), size_percent: 100 }),
    );
    // No casts: a checked strip needs neither artwork nor a new video.
    assert_eq!(upload(None).unwrap().path(), clip);
    let mut refreshed = open();
    refreshed.begin_update().unwrap();
    refreshed.save(0, &Analysis { calibrated: true, casts: vec![press(Q, 0.5)] }).unwrap();
    refreshed.persist().unwrap();
    // Reject missing artwork before FFmpeg, rather than uploading a bare video.
    let selected = ["output".to_string()];
    for tracks in [None, Some(selected.as_slice())] {
        let error = upload(tracks).err().expect("updated Q requires artwork");
        assert!(error.contains("Missing combo artwork"), "{error}");
    }
    std::fs::remove_file(refreshed.path).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), video);
    assert_eq!(read_inputs(&clip).unwrap().0, markers.league_inputs);
}

#[test]
fn file_rename_preserves_saved_casts_for_review_and_upload_including_older_rules() {
    for legacy in [false, true] {
        let dir = TestDir::new("combo", "rename");
        let source = dir.path().join("game.mp4");
        let target = dir.path().join("renamed.mp4");
        std::fs::write(&source, crate::cloud::two_audio_mp4()).unwrap();
        let mut markers = crate::cloud::audio_markers();
        markers.league_inputs.push(press(Q, 0.25));
        write_marker_sidecar_atomically(&source, &markers).unwrap();
        let keys = &markers.league_inputs;
        let mut saved = Snapshot::open(&source, keys, "").unwrap();
        let expected = Analysis { calibrated: true, casts: vec![press(Q, 0.5)] };
        if legacy {
            saved.data.version = 1;
            saved.data.rules = None;
            let id = sha256_hex(source.canonicalize().unwrap().as_os_str().as_encoded_bytes());
            let bytes = serde_json::to_vec(&(&id, &saved.video, Profile::original_key(""), keys)).unwrap();
            saved.data.fingerprint = sha256_hex(&bytes);
        }
        saved.save(0, &expected).unwrap();
        let rename = || rename_clip_files(source.clone(), source.display().to_string(), "renamed.mp4".into());
        // Force the final metadata write to fail after moving the replay.
        let obstacle = clip_metadata_path(&target).with_extension("clipline.json.tmp");
        std::fs::create_dir(&obstacle).unwrap();
        assert!(rename().err().unwrap().contains("create clip metadata"));
        assert!(!target.exists());
        assert_eq!(casts_for_range(&source, 0., 1.).unwrap(), expected.casts);
        std::fs::remove_dir(obstacle).unwrap();

        rename().unwrap();
        let details = load_clip_markers_detail(&target).unwrap();
        assert_eq!(details.combo_outdated, legacy);
        assert_eq!(details.combo_blocks[&0].casts, expected.casts);
        assert_eq!(casts_for_range(&target, 0., 1.).unwrap(), expected.casts);
        assert!(!saved.path.exists());
        std::fs::remove_file(Snapshot::open(&target, keys, "").unwrap().path).unwrap();
    }
}

#[test]
fn corrupt_combo_cache_does_not_block_file_rename() {
    let dir = TestDir::new("combo", "rename-corrupt-cache");
    let source = dir.path().join("game.mp4");
    let target = dir.path().join("renamed.mp4");
    std::fs::write(&source, b"video").unwrap();
    let mut markers = crate::cloud::audio_markers();
    markers.league_inputs.push(press(Q, 0.25));
    write_marker_sidecar_atomically(&source, &markers).unwrap();
    let path = Snapshot::open(&source, &markers.league_inputs, "").unwrap().path;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"{").unwrap();
    rename_clip_files(source.clone(), source.display().to_string(), "renamed.mp4".into()).unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"video");
    assert_eq!(read_inputs(&target).unwrap().0, markers.league_inputs);
    assert!(load_clip_markers_detail(&target).unwrap().combo_blocks.is_empty());
    std::fs::remove_file(path).unwrap();
}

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
    let mut saved = Snapshot::open_in(dir.path(), &clip, &keys, "Galio").unwrap();
    saved.save(1, &Analysis { calibrated: true, casts: vec![cast.clone()] }).unwrap();
    let reopened = Snapshot::open_in(dir.path(), &clip, &keys, "Galio").unwrap();
    assert_eq!(reopened.get(1).unwrap().casts, [cast]);
    assert!(Snapshot::open_in(dir.path(), &clip, &keys, "").unwrap().get(1).is_none());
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
    let scan = Scan::new(&clip, &[], Profile::default());
    let pair = [scan.section(31), scan.section(32)];
    cache.resolve(&clip, &pair[1..], Profile::default(), true, |_| { calls.fetch_add(1, Ordering::SeqCst); Ok(vec![Analysis { calibrated: true, casts: vec![] }]) }).unwrap();
    let res = cache.resolve(&clip, &pair, Profile::default(), true, |m| { assert_eq!(m.len(), 1); calls.fetch_add(1, Ordering::SeqCst); Ok(vec![Analysis::default()]) }).unwrap();
    assert!(!res[0].calibrated && res[1].calibrated && calls.load(Ordering::SeqCst) == 2);
}

#[test]
fn review_does_not_wait_for_a_background_stretch() {
    let dir = TestDir::new("combo", "casts");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let (cache, scan) = (AnalysisCache::default(), Scan::new(&clip, &[], Profile::default()));
    let stretch = [scan.section(0), scan.section(1)];
    let one = |_: &[Section<'_>]| Ok(vec![Analysis::default()]);
    cache.resolve(&clip, &stretch, Profile::default(), true, |_| {
        // Would deadlock if the stretch held block 0.
        cache.resolve(&clip, &stretch[..1], Profile::default(), false, one).unwrap();
        Ok(vec![Analysis::default(); 2])
    }).unwrap();
}

#[test]
fn older_results_survive_open_and_automatic_analysis_even_when_partial() {
    let dir = TestDir::new("combo", "calibration");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(W, 14.)];
    let open = || Snapshot::open_in(dir.path(), &clip, &keys, "").unwrap();
    let mut old = open();
    old.data.version = 2;
    old.save(0, &Analysis { calibrated: true, casts: vec![keys[0].clone()] }).unwrap();
    let before = std::fs::read(&old.path).unwrap();
    let mut saved = open();
    assert!(saved.outdated());
    assert_eq!(saved.get(0).unwrap().casts, keys[..1]);
    assert!(!fill_blocks(&mut saved, &[0, 1], || Some(1), |_, _, _| panic!("unexpected work"),
        |_, _| panic!("unexpected decode")).unwrap());
    assert_eq!(std::fs::read(&old.path).unwrap(), before);
}

#[test]
fn legacy_profile_digests_still_require_the_same_recording_and_inputs() {
    let dir = TestDir::new("combo", "legacy");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.)];
    let id = sha256_hex(clip.canonicalize().unwrap().as_os_str().as_encoded_bytes());
    for (champion, version, key) in [
        ("Lee Sin", 1, "LeeSin"),
        ("Ezreal", 1, "Standard"),
        ("Tahm Kench", 1, "Standard"),
        ("Ezreal", 2, "[Standard, Standard, Standard, Windup]"),
        ("Vayne", 2, "Standard"),
    ] {
        let open = || Snapshot::open_in(dir.path(), &clip, &keys, champion).unwrap();
        let path = open().path;
        let bytes = serde_json::to_vec(&(&id, stamp(&clip).unwrap(), key, keys.as_slice())).unwrap();
        let fixture = serde_json::json!({
            "version": version, "fingerprint": sha256_hex(&bytes),
            "blocks": {"0": {"calibrated": true, "casts": [{"frame": 60, "source": 0, "alternate": false}]}}
        });
        std::fs::write(&path, fixture.to_string()).unwrap();
        assert_eq!(open().outdated(), version < VERSION);
        assert_eq!(open().get(0).unwrap().casts, keys);
        let changed = [press(W, 1.)];
        assert!(Snapshot::open_in(dir.path(), &clip, &changed, champion).unwrap().get(0).is_none());
    }
}

#[test]
fn burn_in_keeps_older_casts_only_when_they_cover_the_whole_trim() {
    let dir = TestDir::new("combo", "trim");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(W, 14.)];
    let open = || Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    let mut old = open();
    old.data.rules = Some("older rules".into());
    old.save(0, &Analysis { calibrated: true, casts: vec![press(Q, 1.25)] }).unwrap();
    let saved = open();
    assert!(saved.outdated());
    let scan = Scan::new(&clip, &keys, saved.profile);
    assert_eq!(trim_casts(&scan, Some(&saved), 0.5, 11.).unwrap(), [press(Q, 0.75)]);
    assert!(scan.ffmpeg.get().is_none());
    // W comes after this cut, so nothing is missing.
    assert_eq!(trim_casts(&scan, Some(&saved), 0.5, 13.).unwrap(), [press(Q, 0.75)]);
    // W was never analyzed. Scan both blocks again instead of dropping it.
    let (hits, missing) = trim_blocks(&scan, Some(&saved), 0.5, 16.);
    assert!(hits.is_empty());
    assert_eq!(missing, [0, 1]);
    // If the HUD can't be read this time, the older casts are still better than none.
    let kept = |fresh: Option<(u32, LeagueInput)>, unreadable: &[u32]| {
        let mut blocks: ComboBlocks = fresh.into_iter().map(|(b, c)| (b, Analysis { calibrated: true, casts: vec![c] })).collect();
        keep_saved(&mut blocks, unreadable, &saved);
        blocks.into_values().flat_map(|a| a.casts).collect::<Vec<_>>()
    };
    assert_eq!(kept(None, &[0, 1]), [press(Q, 1.25)]);
    assert_eq!(kept(Some((1, press(W, 14.25))), &[0]), [press(Q, 1.25), press(W, 14.25)]);

    // Current results only need their gap filled.
    let mut current = open();
    current.begin_update().unwrap();
    current.save(0, &Analysis { calibrated: true, casts: vec![press(Q, 1.25)] }).unwrap();
    let (hits, missing) = trim_blocks(&scan, Some(&current), 0.5, 16.);
    assert_eq!(hits.into_keys().collect::<Vec<_>>(), [0]);
    assert_eq!(missing, [1]);
}

#[test]
fn a_press_too_early_for_the_strip_is_not_a_gap() {
    let dir = TestDir::new("combo", "trim-early");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 13.), press(W, 34.)];
    let open = || Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    let mut old = open();
    old.data.rules = Some("older rules".into());
    old.save(2, &Analysis { calibrated: true, casts: vec![press(W, 34.25)] }).unwrap();
    let saved = open();
    let scan = Scan::new(&clip, &keys, saved.profile);
    let missing = |start| trim_blocks(&scan, Some(&saved), start, 36.).1;
    assert!(missing(32.).is_empty());
    let missing_for = |champion, t| {
        let keys = [press(Q, t), press(W, 34.)];
        trim_blocks(&Scan::new(&clip, &keys, Profile::champion(champion)), None, 32., 36.).1
    };
    // Only a charge can still turn into a cast this late.
    assert_eq!(missing_for("Ezreal", 16.), [2]);
    assert_eq!(missing_for("Galio", 16.), [1, 2]);
    // It can still be on screen, or carried by later casts, at an earlier cut.
    assert_eq!(missing(24.), [1, 2]);
}

#[test]
fn a_cast_at_the_edge_of_an_unreadable_block_is_not_burned_in_twice() {
    let dir = TestDir::new("combo", "trim-edge");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 11.8), press(Q, 13.)];
    let mut old = Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    old.save(1, &Analysis { calibrated: true, casts: vec![press(Q, 12.05), press(Q, 13.25)] }).unwrap();
    // The new version moved the first cast into block 0.
    let mut blocks = ComboBlocks::from([(0, Analysis { calibrated: true, casts: vec![press(Q, 11.95)] })]);
    keep_saved(&mut blocks, &[1], &old);
    assert_eq!(blocks[&1].casts, [press(Q, 13.25)]);

    // Tapping again before the cast shows doesn't make it two.
    let keys = [press(Q, 11.7), press(Q, 11.92)];
    let mut old = Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    old.save(0, &Analysis { calibrated: true, casts: vec![] }).unwrap();
    old.save(1, &Analysis { calibrated: true, casts: vec![press(Q, 12.05)] }).unwrap();
    let mut blocks = ComboBlocks::from([(0, Analysis { calibrated: true, casts: vec![press(Q, 11.95)] })]);
    keep_saved(&mut blocks, &[1], &old);
    assert!(blocks[&1].casts.is_empty());

    // Two quick presses are two casts, even beside the edge.
    let keys = [press(Q, 11.7), press(Q, 11.95)];
    let mut old = Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    let one = |t| Analysis { calibrated: true, casts: vec![press(Q, t)] };
    old.save(1, &one(12.05)).unwrap();
    let mut blocks = ComboBlocks::from([(0, one(11.9))]);
    keep_saved(&mut blocks, &[1], &old);
    assert_eq!(blocks[&1].casts, [press(Q, 12.05)]);
    // Hwei's two keys show one frame apart, after both presses.
    let keys = [press(Q, 11.7), press(Q, 11.85)];
    let mut hwei = Snapshot::open_in(dir.path(), &clip, &keys, "Hwei").unwrap();
    hwei.save(0, &one(719. / 60.)).unwrap();
    hwei.save(1, &one(12.)).unwrap();
    let mut blocks = ComboBlocks::from([(0, one(719. / 60.))]);
    keep_saved(&mut blocks, &[1], &hwei);
    assert_eq!(blocks[&1].casts.len(), 1);

    // Also when the older version missed the first key.
    let mut missed = Snapshot::open_in(dir.path(), &clip, &keys, "Hwei").unwrap();
    missed.save(0, &Analysis { calibrated: true, casts: vec![] }).unwrap();
    missed.save(1, &one(12.)).unwrap();
    let mut blocks = ComboBlocks::from([(0, one(719. / 60.))]);
    keep_saved(&mut blocks, &[1], &missed);
    assert_eq!(blocks[&1].casts.len(), 1);

    // Two frames apart isn't Hwei. This cast moved to before a Flash.
    let mut ahri = Snapshot::open_in(dir.path(), &clip, &keys, "Ahri").unwrap();
    ahri.save(0, &Analysis { calibrated: true, casts: vec![] }).unwrap();
    ahri.save(1, &one(721. / 60.)).unwrap();
    let mut blocks = ComboBlocks::from([(0, one(719. / 60.))]);
    keep_saved(&mut blocks, &[1], &ahri);
    assert!(blocks[&1].casts.is_empty());

    // Combo can show a cast just before its press, to put it before a Flash.
    let keys = [press(Q, 11.99)];
    let mut flash = Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    flash.save(1, &one(12.05)).unwrap();
    let mut blocks = ComboBlocks::from([(0, one(719. / 60.))]);
    keep_saved(&mut blocks, &[1], &flash);
    assert!(blocks[&1].casts.is_empty());

    // Saved blocks are never compared with each other.
    old.save(0, &one(11.9)).unwrap();
    let mut blocks = ComboBlocks::new();
    keep_saved(&mut blocks, &[0, 1], &old);
    assert_eq!(blocks.len(), 2);
    assert!(blocks.values().all(|a| a.casts.len() == 1));
}

#[test]
fn failed_update_preserves_disk_results_until_a_successful_retry() {
    let dir = TestDir::new("combo", "update");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(W, 14.)];
    let open = || Snapshot::open_in(dir.path(), &clip, &keys, "Ezreal").unwrap();
    let mut old = open();
    old.data.version = 1;
    old.save(0, &Analysis { calibrated: true, casts: vec![keys[0].clone()] }).unwrap();
    let original = std::fs::read(&old.path).unwrap();
    let mut trial = open();
    trial.begin_update().unwrap();
    let run = |s: &mut Snapshot<'_>, fail| fill_blocks(s, &[0, 1], || Some(1), |_, _, _| {}, |g, _| {
        if fail && g == [1] { return Err("decode failed".into()); }
        let mut cast = keys[g[0] as usize].clone();
        cast.t_s += 0.25;
        Ok(vec![Analysis { calibrated: true, casts: vec![cast] }])
    });
    assert_eq!(run(&mut trial, true).unwrap_err(), "decode failed");
    assert_eq!(trial.get(0).unwrap().casts, [press(Q, 1.25)]);
    assert_eq!(std::fs::read(&old.path).unwrap(), original);
    let mut retry = open();
    retry.begin_update().unwrap();
    assert!(run(&mut retry, false).unwrap());
    let mut updated = open();
    assert!(!updated.outdated());
    assert_eq!(updated.get(0).unwrap().casts, [press(Q, 1.25)]);
    assert_eq!(updated.get(1).unwrap().casts, [press(W, 14.25)]);
    assert!(updated.begin_update().is_err());
}

#[test]
fn recasts_survive_restart_but_not_video_replacement() {
    let dir = TestDir::new("combo", "casts");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(Q, 14.), press(Q, 26.)];
    let mut s = Snapshot::open_in(dir.path(), &clip, &keys, "LeeSin").unwrap();
    let cast = LeagueInput { action: RecastQ, ..press(Q, 1.25) };
    s.save(0, &Analysis { calibrated: true, casts: vec![cast.clone()] }).unwrap();
    assert!(!std::fs::read_to_string(&s.path).unwrap().contains("Shift+Q"));
    assert_eq!(Snapshot::open_in(dir.path(), &clip, &keys, "LeeSin").unwrap().get(0).unwrap().casts, [cast]);
    std::fs::write(&clip, b"changed").unwrap();
    assert!(Snapshot::open_in(dir.path(), &clip, &keys, "LeeSin").unwrap().get(0).is_none());
}

#[test]
fn aatrox_stages_survive_restart_and_older_files_offer_an_update() {
    let dir = TestDir::new("combo", "casts");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(Q, 2.), press(Q, 3.)];
    let open = || Snapshot::open_in(dir.path(), &clip, &keys, "Aatrox").unwrap();
    let casts = vec![press(Q, 1.25), LeagueInput { action: RecastQ, ..press(Q, 2.25) }, LeagueInput { action: FinalQ, ..press(Q, 3.25) }];
    open().save(0, &Analysis { calibrated: true, casts: casts.clone() }).unwrap();
    assert_eq!(open().get(0).unwrap().casts, casts);

    let mut old = open();
    old.data.rules = Some("Standard".into());
    let plain = vec![press(Q, 1.25), press(Q, 2.25), press(Q, 3.25)];
    old.save(0, &Analysis { calibrated: true, casts: plain.clone() }).unwrap();
    assert!(!std::fs::read_to_string(&old.path).unwrap().contains("variant"));
    let old = open();
    assert!(old.outdated());
    assert_eq!(old.get(0).unwrap().casts, plain);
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
fn stretches_join_neighbors_and_shrink_so_workers_finish_together() {
    let take = |blocks: &[u32], workers| {
        let mut pending = VecDeque::from(blocks.to_vec());
        std::iter::from_fn(move || next_stretch(&mut pending, workers)).collect::<Vec<_>>()
    };
    assert_eq!(take(&[0, 1, 2, 5, 6], 1), [vec![0, 1], vec![2], vec![5], vec![6]]);
    let all: Vec<u32> = (0..90).collect();
    let match_ = take(&all, 4);
    assert_eq!(match_.concat(), all);
    assert!(match_[0].len() == 8 && match_[match_.len() - 4..].iter().all(|s| s.len() == 1));
}

#[test]
fn hud_that_shows_late_is_read_without_a_second_pass() {
    use crate::league_combo::hud::tests::{paint_slot, rail, BLUE};
    let keys = [press(Q, 0.8)];
    let section = |limit| Section { block: 0, inputs: &keys, limit, full: 90 };
    let blank = vec![0; FRAME_BYTES * 90];
    let read = |bytes: &[u8]| {
        let complete = AtomicBool::new(false);
        let out = read_frames(bytes, &[Window { section: section(30), start: 0 }], Profile::default(), &complete).unwrap();
        (out[0].calibrated, out[0].casts.len(), complete.into_inner())
    };
    assert_eq!(read(&blank), (false, 0, true));
    // FFmpeg stopped while the block still needed frames.
    assert_eq!(read(&blank[..FRAME_BYTES * 60]), (false, 0, false));
    // The bar shows after the usual end, and the cast 15 frames later.
    let ready = rail(57);
    let mut cooling = ready.clone();
    paint_slot(&mut cooling, 57, 0, BLUE, None);
    let late = [&blank[..FRAME_BYTES * 35], &ready.repeat(15), &cooling.repeat(40)].concat();
    assert_eq!(read(&late), (true, 1, true));
}

#[test]
fn a_different_budget_replans_only_remaining_blocks() {
    let dir = TestDir::new("combo", "casts");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(Q, 14.), press(Q, 26.)];
    let (workers, seen) = (std::cell::Cell::new(1), Mutex::new(Vec::new()));
    let mut saved = Snapshot::open_in(dir.path(), &clip, &keys, "").unwrap();
    assert!(fill_blocks(&mut saved, &[0, 1, 2], || Some(workers.get()), |_, d, _| if d == 1 { workers.set(2); }, |g, _| {
        seen.lock().unwrap().push(g.to_vec()); Ok(vec![Analysis::default(); g.len()])
    }).unwrap());
    let seen = seen.lock().unwrap();
    assert!(seen.first() == Some(&vec![0]) && seen.iter().filter(|g| g.contains(&0)).count() == 1);
}

#[test]
fn interrupted_decode_never_writes_a_checkpoint() {
    let dir = TestDir::new("combo", "casts");
    let clip = dir.path().join("game.mp4");
    std::fs::write(&clip, b"fixture").unwrap();
    let keys = [press(Q, 1.), press(Q, 14.), press(Q, 26.)];
    let mut saved = Snapshot::open_in(dir.path(), &clip, &keys, "").unwrap();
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
fn competing_hook_presses_reach_both_detectors_without_extending_the_scan() {
    let keys = [press(E, 11.90), press(F, 11.95), press(E, 12.10), press(E, 15.)];
    let scan = Scan::new(Path::new("game.mp4"), &keys, Profile::champion("Akshan"));
    let first = scan.section(0);
    assert_eq!(first.inputs, &keys[..3]);
    assert_eq!(scan.section(1).inputs, &keys);
    assert_eq!((first.limit, first.full), frame_limits(0., 12., &keys[..2], scan.profile));
}

#[test]
fn akshan_hook_after_flash_has_time_to_confirm_in_the_previous_block() {
    let keys = [press(E, 11.85), press(F, 11.95)];
    let (limit, _) = frame_limits(0., 12., &keys, Profile::champion("Akshan"));
    // Flash at 12.000 and the hook at 12.050; confirmation needs frame 724.
    assert!(limit > 724);
}

#[test]
fn shield_confirmation_can_cross_the_end_of_a_block() {
    let p = Profile::champion("Tahm Kench");
    let (limit, _) = frame_limits(11., 24., &[press(E, 23.8)], p);
    assert!(limit > 16 * FPS);
    assert_eq!(frame_limits(11., 24., &[press(W, 14.)], p), (3 * FPS + FPS / 2 + FPS / 3 + 3, 13 * FPS + 2));
}

#[test]
fn belveth_can_walk_to_a_coral_across_the_end_of_a_block() {
    // R shows at 12.1s.
    assert_eq!(candidates(&[press(R, 9.9)], Profile::champion("Bel'Veth")), [0, 1]);
}

#[test]
fn yuumi_can_land_on_an_ally_in_the_next_block() {
    // Dark from frame 735, and back at 774 after a long jump.
    let (limit, _) = frame_limits(0., 12., &[press(W, 11.8)], Profile::champion("Yuumi"));
    assert!(limit > 774);
}

#[test]
fn belveth_e_can_flash_in_the_next_block() {
    // Lock at 11.95s; the flash at 12.70s confirms a cast owned by block zero.
    let (limit, _) = frame_limits(0., 12., &[press(E, 11.48)], Profile::champion("Bel'Veth"));
    assert!(limit > 12 * FPS + 42);
}

#[test]
fn held_cooldown_can_finish_fading_across_a_block_boundary() {
    let p = Profile::champion("Varus");
    // The cooldown starts on the last frame of the block and can take 12 frames to confirm.
    let (limit, _) = frame_limits(11., 24., &[press(Q, 23.5)], p);
    assert!(limit >= 13 * FPS + 11);
}

#[test]
fn idle_tail_includes_delayed_cast() {
    assert_eq!(frame_limits(8., 24., &[press(W, 14.)], Profile::champion("LeeSin")), (6 * FPS + FPS / 2 + 3 + 12, 16 * FPS + 2));
}

#[test]
fn block_reads_on_until_a_slow_cast_can_show() {
    // R pressed at 11.85s shows by 13.1s, and a Flash before that moves it back into this block.
    let (_, full) = frame_limits(0., 12., &[press(R, 11.85)], Profile::champion("Cassiopeia"));
    assert!(full >= 13 * FPS + FPS / 10);
}

#[test]
fn partial_frame_is_an_error() {
    assert!(read_frames(&[0; 32][..], &[Window { section: Section { block: 0, inputs: &[], limit: 1, full: 1 }, start: 0 }], Profile::default(), &AtomicBool::default()).is_err());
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
    let (inputs, champion) = read_inputs(&path).unwrap();
    let profile = Profile::champion(&champion);
    let (saved, blocks, scan) = (Snapshot::open(&path, &inputs, &champion).unwrap(), candidates(&inputs, profile), Scan::new(&path, &inputs, profile));
    let dir = TestDir::new("combo", "benchmark");
    let mut trial = Snapshot::open_in(dir.path(), &path, &inputs, &champion).unwrap();
    let workers = std::env::var("CLIPLINE_TEST_DECODERS").map_or_else(|_| background_workers(), |n| n.parse().unwrap());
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

#[test]
#[ignore = "print casts the current rules find in CLIPLINE_TEST_LEAGUE_VIDEO"]
fn print_local_combo() {
    clipline_capture::ffmpeg::set_candidate_check(crate::ffmpeg_runtime::candidate_allowed);
    let path = PathBuf::from(std::env::var_os("CLIPLINE_TEST_LEAGUE_VIDEO").unwrap()).canonicalize().unwrap();
    let (inputs, champion) = read_inputs(&path).unwrap();
    let profile = Profile::champion(&champion);
    let (blocks, scan, dir) = (candidates(&inputs, profile), Scan::new(&path, &inputs, profile), TestDir::new("combo", "print"));
    let mut trial = Snapshot::open_in(dir.path(), &path, &inputs, &champion).unwrap();
    fill_blocks(&mut trial, &blocks, || Some(2), |_, _, _| {}, |g, stop| scan.group(g, Some(stop))).unwrap();
    for &b in &blocks {
        for c in &trial.get(b).unwrap().casts { println!("cast\t{:.3}\t{:?}\t{}", c.t_s, c.action, c.binding); }
    }
}

#[test]
fn completed_analysis_requires_unchanged_source_markers_and_checkpoint() {
    let dir = TestDir::new("combo", "completed");
    let clip = dir.path().join("clip.mp4");
    let markers = clip.with_extension("markers.json");
    let checkpoint = dir.path().join("saved.json");
    for file in [&clip, &markers, &checkpoint] { std::fs::write(file, "1").unwrap(); }
    for file in [&clip, &markers, &checkpoint] {
        let done = Completed::read(&clip, &checkpoint).unwrap();
        assert!(done.current(&clip));
        std::fs::write(file, "changed").unwrap();
        assert!(!done.current(&clip));
    }
    std::fs::remove_file(&checkpoint).unwrap();
    assert!(Completed::read(&clip, &checkpoint).is_none());
}

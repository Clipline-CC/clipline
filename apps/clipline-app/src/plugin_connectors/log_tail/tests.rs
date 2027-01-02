use super::*;
use std::fs;
use std::io::Write as _;

fn fixture() -> (clipline_test_utils::TestDir, PathBuf, CanonicalLogFileTail) {
    let dir = clipline_test_utils::TestDir::new("clipline-log-tail", "connector");
    let path = dir.path().join("ShooterGame.log");
    let spec = CanonicalLogFileTail {
        known_locations: vec![],
        line_prefixes: vec!["LogMatch:".into()],
        backscan_bytes: 64,
        ..Default::default()
    };
    (dir, path, spec)
}

#[test]
fn tail_discards_partial_backscan_and_filters_and_redacts_complete_lines() {
    let (_dir, path, spec) = fixture();
    fs::write(
        &path,
        format!(
            "LogMatch: {}\nUnrelated Chat\nLogMatch: map=Ascent token=secret\nLogMatch: unfinished",
            "X".repeat(96)
        ),
    )
    .unwrap();
    let mut reader = TailReader::open(&path, spec.backscan_bytes).unwrap();
    let mut batch = Batch::default();
    assert!(reader.drain(&spec, &mut batch).unwrap());
    let (event, dropped) = batch.take().unwrap();
    assert!(!dropped);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&event).unwrap(),
        serde_json::json!({
            "lines": ["LogMatch: map=Ascent token=[REDACTED]"]
        })
    );
    let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(writer, " complete").unwrap();
    assert!(reader.drain(&spec, &mut batch).unwrap());
    assert!(batch.take().unwrap().0.contains("unfinished complete"));
}

#[test]
fn tail_explicitly_rejects_bom_and_bomless_utf16() {
    let (_dir, path, spec) = fixture();
    for prefix in [vec![0xff, 0xfe], vec![0xfe, 0xff], vec![]] {
        let be = prefix.starts_with(&[0xfe]);
        let mut bytes = prefix;
        for unit in "LogMatch: match started\n".encode_utf16() {
            bytes.extend(if be {
                unit.to_be_bytes()
            } else {
                unit.to_le_bytes()
            });
        }
        fs::write(&path, bytes).unwrap();
        let error = TailReader::open(&path, spec.backscan_bytes)
            .err()
            .expect("reject UTF-16");
        assert!(error.to_string().contains("UTF-16"));
    }
}

#[test]
fn tail_batches_by_escaped_json_size_and_marks_dropped_history() {
    let mut batch = Batch::default();
    for i in 0..320 {
        batch.push(&format!("LogMatch: {i} {}", "\\\"".repeat(100)));
    }
    let (event, dropped) = batch.take().unwrap();
    let event_value: serde_json::Value = serde_json::from_str(&event).unwrap();
    let lines = event_value["lines"].as_array().unwrap();
    assert!(event.len() <= 64 * 1024 && lines.len() <= 256);
    assert!(lines
        .last()
        .unwrap()
        .as_str()
        .unwrap()
        .starts_with("LogMatch: 319"));
    assert!(dropped);
}

#[test]
fn tail_starts_at_eof_and_recovers_after_in_place_truncation() {
    let (_dir, path, mut spec) = fixture();
    spec.backscan_bytes = 0;
    fs::write(&path, format!("LogMatch: old {}\n", "x".repeat(128))).unwrap();
    let mut poller = TailPoller::new(path.clone(), spec, None);
    let mut batch = Batch::default();
    assert!(poller.poll(&mut batch).unwrap());
    assert!(batch.take().is_none());
    fs::write(&path, "LogMatch: truncated\n").unwrap();
    assert!(poller.poll(&mut batch).unwrap());
    assert!(batch.take().unwrap().0.contains("truncated"));
}

#[test]
fn tail_drains_old_file_and_opens_replacement_after_share_delete_rotation() {
    let (_dir, path, spec) = fixture();
    fs::write(&path, "LogMatch: original\n").unwrap();
    let mut poller = TailPoller::new(path.clone(), spec, None);
    let mut batch = Batch::default();
    assert!(poller.poll(&mut batch).unwrap());
    batch.take().unwrap();
    let rotated = path.with_extension("old");
    fs::rename(&path, &rotated).unwrap();
    let mut writer = fs::OpenOptions::new().append(true).open(&rotated).unwrap();
    writeln!(writer, "LogMatch: final from old file").unwrap();
    drop(writer);
    fs::write(&path, "LogMatch: first from new file\n").unwrap();
    assert!(poller.poll(&mut batch).unwrap());
    assert_eq!(
        batch.take().unwrap().0,
        r#"{"lines":["LogMatch: final from old file","LogMatch: first from new file"]}"#
    );
    fs::remove_file(rotated).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn discovered_nested_fixed_and_rotating_sources_open_and_follow_new_filenames() {
    use clipline_plugin_protocol::{KnownLogLocation, LogLocationRoot};
    let root = clipline_test_utils::TestDir::new("clipline-log-tail", "nested-discovery");
    let logs_dir = root.path().join("MyGame").join("Saved").join("Logs");
    fs::create_dir_all(&logs_dir).unwrap();
    let fixed_file = logs_dir.join("Game.log");
    fs::write(&fixed_file, "LogMatch: fixed-line\n").unwrap();
    let first_rot = logs_dir.join("WoWCombatLog-01.txt");
    fs::write(&first_rot, "LogMatch: rot-01\n").unwrap();

    let roots = [root.path().to_owned()];

    // 1. Nested fixed filename discovers native path that open_verified accepts.
    let fixed_loc = KnownLogLocation {
        root: LogLocationRoot::LocalAppdata,
        rel: "MyGame/Saved/Logs".into(),
        filename_glob: "Game.log".into(),
    };
    let fixed_candidates = log_discovery::discover_in(std::slice::from_ref(&fixed_loc), |_| &roots);
    assert_eq!(fixed_candidates.len(), 1);
    assert!(fixed_candidates[0].scope.is_none());
    let mut fixed_poller = TailPoller::new(
        fixed_candidates[0].path.clone(),
        CanonicalLogFileTail {
            known_locations: vec![fixed_loc],
            line_prefixes: vec!["LogMatch:".into()],
            backscan_bytes: 1024,
            ..Default::default()
        },
        None,
    );
    let mut batch = Batch::default();
    assert!(fixed_poller.poll(&mut batch).unwrap());
    assert!(batch.take().unwrap().0.contains("fixed-line"));

    // 2. Nested wildcard glob discovers the verified folder and picks up a newly rotated basename.
    let rot_loc = KnownLogLocation {
        root: LogLocationRoot::Documents,
        rel: "MyGame/Saved/Logs".into(),
        filename_glob: "WoWCombatLog-*.txt".into(),
    };
    let rot_candidates = log_discovery::discover_in(std::slice::from_ref(&rot_loc), |_| &roots);
    assert_eq!(rot_candidates.len(), 1);
    assert_eq!(rot_candidates[0].path, logs_dir);
    assert_eq!(
        rot_candidates[0].scope.as_deref(),
        Some("Folder matching WoWCombatLog-*.txt")
    );
    let mut rot_poller = TailPoller::new(
        rot_candidates[0].path.clone(),
        CanonicalLogFileTail {
            known_locations: vec![rot_loc],
            line_prefixes: vec!["LogMatch:".into()],
            backscan_bytes: 1024,
            ..Default::default()
        },
        None,
    );
    assert!(rot_poller.poll(&mut batch).unwrap());
    assert!(batch.take().unwrap().0.contains("rot-01"));

    // Wait briefly or bump mtime by creating a newer rotated basename beside the old one.
    std::thread::sleep(std::time::Duration::from_millis(25));
    let second_rot = logs_dir.join("WoWCombatLog-02.txt");
    fs::write(&second_rot, "LogMatch: rot-02\n").unwrap();
    assert!(rot_poller.poll(&mut batch).unwrap());
    assert!(batch.take().unwrap().0.contains("rot-02"));
}

/// A path the user confirmed can name the log through an alias, such as an
/// 8.3 short name in a profile folder. The opened file still lives there.
#[cfg(windows)]
#[test]
fn tail_opens_a_log_confirmed_through_a_short_name_alias() {
    let dir = clipline_test_utils::TestDir::new("clipline-log-tail", "short-name-alias");
    let long_dir = dir.path().join("Riot Games Long Folder");
    fs::create_dir(&long_dir).unwrap();
    fs::write(long_dir.join("ShooterGame.log"), "LogMatch: ready
").unwrap();
    let short_dir = crate::windows::short_path_name(&long_dir).unwrap();
    if short_dir == long_dir {
        eprintln!("skipping: this volume has no 8.3 short names");
        return;
    }
    let reader = TailReader::open(&short_dir.join("ShooterGame.log"), 64);
    assert!(reader.is_ok(), "{:?}", reader.err());
}

/// Unaliasing the confirmed path must not follow a link inside it: if a
/// parent were swapped for a junction mid-open, the redirected handle has to
/// disagree with the path, not match it.
#[cfg(windows)]
#[test]
fn unaliasing_a_confirmed_path_keeps_a_junction_under_its_own_name() {
    let dir = clipline_test_utils::TestDir::new("clipline-log-tail", "unalias-junction");
    let target = dir.path().join("elsewhere");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("game.log"), "LogMatch: ready
").unwrap();
    let junction = dir.path().join("Confirmed Folder");
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));

    let confirmed = junction.join("game.log");
    let unaliased = super::unaliased_path(&confirmed).unwrap();
    let redirected = fs::canonicalize(&confirmed).unwrap();
    assert!(!crate::plugin_assets::paths_equal_windows(&unaliased, &redirected));
    assert!(unaliased.ends_with("Confirmed Folder/game.log"));
    assert!(TailReader::open(&confirmed, 64).is_err());
}

/// Game libraries can nest a log past `MAX_PATH`; unaliasing it must not
/// depend on the process opting into long Win32 paths.
#[cfg(windows)]
#[test]
fn tail_opens_a_confirmed_log_whose_path_exceeds_max_path() {
    let dir = clipline_test_utils::TestDir::new("clipline-log-tail", "long-path");
    let mut deep = dir.path().to_path_buf();
    while deep.as_os_str().len() < 300 {
        deep.push("a-deeply-nested-steam-library-folder");
    }
    fs::create_dir_all(&deep).unwrap();
    let log = deep.join("game.log");
    fs::write(&log, "LogMatch: ready\n").unwrap();
    assert!(log.as_os_str().len() > 260);
    let reader = TailReader::open(&log, 64);
    assert!(reader.is_ok(), "{:?}", reader.err());
}

#[test]
fn unreal_lines_are_compared_after_their_timestamp_and_passed_on_whole() {
    let (_dir, path, mut spec) = fixture();
    spec.line_format = LogLineFormat::Unreal;
    spec.backscan_bytes = 4096;
    let stamped = "[2027.01.02-09.35.03:503][ 83]LogMatch: started";
    fs::write(
        &path,
        format!("{stamped}\r\n[2027.01.02-09.35.03:503][ 83]LogChat: LogMatch: hi\r\n[a]LogMatch: no\r\nLogMatch: early\r\n"),
    )
    .unwrap();
    let mut poller = TailPoller::new(path.clone(), spec.clone(), None);
    let mut batch = Batch::default();
    assert!(poller.poll(&mut batch).unwrap());
    let event: serde_json::Value = serde_json::from_str(&batch.take().unwrap().0).unwrap();
    assert_eq!(event["lines"], serde_json::json!([stamped, "LogMatch: early"]));
    assert!(poller.take_state().is_none());

    spec.line_format = LogLineFormat::Plain;
    let mut plain = TailPoller::new(path, spec, None);
    assert!(plain.poll(&mut batch).unwrap());
    assert_eq!(batch.take().unwrap().0, r#"{"lines":["LogMatch: early"]}"#);
}

#[test]
fn state_comes_once_and_the_tail_goes_on_right_after_it() {
    let (_dir, path, mut spec) = fixture();
    spec.backscan_bytes = 0;
    spec.state_prefixes = vec!["LogMatch: state ".into()];
    let old = format!("LogMatch: state menu\nLogMatch: state playing\n{}", "LogMatch: round\n".repeat(20_000));
    fs::write(&path, format!("{old}LogMatch: state me")).unwrap();
    let mut poller = TailPoller::new(path.clone(), spec.clone(), None);
    let mut batch = Batch::default();
    assert!(poller.poll(&mut batch).unwrap());
    assert_eq!(poller.take_state().unwrap().0, r#"{"lines":[],"state_lines":["LogMatch: state playing"]}"#);
    assert!(batch.take().is_none(), "earlier lines stay out");
    let mut writer = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(writer, "nu").unwrap();
    assert!(poller.poll(&mut batch).unwrap());
    assert_eq!(batch.take().unwrap().0, r#"{"lines":["LogMatch: state menu"]}"#);
    assert!(poller.take_state().is_none());

    // An earlier run of the game wrote this log.
    let later = SystemTime::now() + std::time::Duration::from_secs(60);
    spec.backscan_bytes = 4096;
    let mut stale = TailPoller::new(path, spec, Some(later));
    assert!(stale.poll(&mut batch).unwrap());
    assert!(stale.take_state().is_none() && batch.take().is_none());
    writeln!(writer, "LogMatch: fresh").unwrap();
    assert!(stale.poll(&mut batch).unwrap());
    assert_eq!(batch.take().unwrap().0, r#"{"lines":["LogMatch: fresh"]}"#);
}

#[test]
fn a_log_rewritten_before_anything_was_read_starts_over() {
    let (_dir, path, mut spec) = fixture();
    spec.backscan_bytes = 0;
    spec.state_prefixes = vec!["LogMatch: state ".into()];
    let later = SystemTime::now() + std::time::Duration::from_secs(60);
    for game_started in [None, Some(later)] {
        fs::write(&path, "LogMatch: state Menu\n").unwrap();
        let mut poller = TailPoller::new(path.clone(), spec.clone(), game_started);
        let mut batch = Batch::default();
        assert!(poller.poll(&mut batch).unwrap());
        // The same file, and longer than before.
        fs::write(&path, "LogMatch: state InGame\nLogMatch: round 1\n").unwrap();
        assert!(poller.poll(&mut batch).unwrap());
        assert_eq!(
            batch.take().unwrap().0,
            r#"{"lines":["LogMatch: state InGame","LogMatch: round 1"]}"#
        );
    }
}

#[test]
fn the_state_event_stays_within_its_limit() {
    let (_dir, path, mut spec) = fixture();
    spec.line_prefixes = vec!["S".into()];
    spec.state_prefixes = (0..8).map(|i| format!("S00{i}:")).collect();
    let log: String = (0..8).map(|i| format!("S00{i}:{}\n", "\\".repeat(4091))).collect();
    fs::write(&path, log).unwrap();
    let mut poller = TailPoller::new(path, spec, None);
    poller.poll(&mut Batch::default()).unwrap();
    let (event, dropped) = poller.take_state().unwrap();
    assert!(event.len() <= MAX_BATCH_BYTES && dropped, "{}", event.len());
}

#[cfg(windows)]
#[test]
fn a_log_that_cannot_be_opened_yet_still_starts_at_its_end() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_dir, path, mut spec) = fixture();
    spec.backscan_bytes = 0;
    spec.state_prefixes = vec!["LogMatch: state ".into()];
    fs::write(&path, "LogMatch: state playing\nLogMatch: round\n").unwrap();
    let locked = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
    let mut poller = TailPoller::new(path, spec, None);
    let mut batch = Batch::default();
    assert!(poller.poll(&mut batch).is_err());
    drop(locked);
    assert!(poller.poll(&mut batch).unwrap());
    assert!(poller.take_state().unwrap().0.contains("state playing") && batch.take().is_none());
}

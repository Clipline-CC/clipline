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
        setup_hint: None,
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
    assert!(reader.drain(&spec.line_prefixes, &mut batch).unwrap());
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
    assert!(reader.drain(&spec.line_prefixes, &mut batch).unwrap());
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
    let mut poller = TailPoller::new(path.clone(), spec);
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
    let mut poller = TailPoller::new(path.clone(), spec);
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

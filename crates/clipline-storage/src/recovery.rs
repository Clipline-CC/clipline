//! Crash recovery and full media wipe.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::checked::CheckedMp4s;
use crate::empty_sessions::{
    remove_emptied_session_dir_after_clip_in_root, sweep_emptied_session_dirs,
};
use crate::files::{
    clip_sidecars, is_cloud_placeholder, is_link_or_reparse_point, is_mp4, is_recording_mp4,
    is_regular_sidecar, recording_final_path, remove_file_if_exists, visit_media_dirs,
};
use crate::inventory::{collect_clips, delete_inventoried_clip_with};
use crate::ownership::{
    clip_ownership_marker_path, ensure_clip_owned, is_managed_clip_with, remove_clip_ownership_marker,
};

fn has_ownership_sidecar(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| is_regular_sidecar(&meta))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingRecoveryReport {
    pub recovered: Vec<PathBuf>,
    pub deleted_empty: usize,
    /// Owned MP4s an earlier build recovered without finalizing, now finalized.
    pub repaired: Vec<PathBuf>,
    /// Recordings that could not be finalized; kept exactly as found, and a
    /// `.recording` keeps its name so the next launch retries it.
    pub unfinalized: Vec<(PathBuf, String)>,
}

/// What a recovery finalizer did with one owned recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingFinalization {
    /// Not an interrupted recording; left as it was.
    Unchanged,
    /// An interrupted recording that holds no media.
    NoMedia,
    /// Finalized in place.
    Finalized,
}

/// Recover what a killed recorder left behind. `finalize` completes an
/// interrupted recording in place; each owned `.recording` goes through it
/// before being published under its final name, and owned `.mp4` files go
/// through it so recordings earlier builds published unfinished get repaired.
/// `checked` skips `.mp4` files an earlier run found complete.
pub fn recover_recording_files(
    dir: &Path,
    checked: &mut CheckedMp4s,
    mut finalize: impl FnMut(&Path) -> io::Result<RecordingFinalization>,
) -> io::Result<RecordingRecoveryReport> {
    let mut report = RecordingRecoveryReport {
        recovered: Vec::new(),
        deleted_empty: 0,
        repaired: Vec::new(),
        unfinalized: Vec::new(),
    };
    visit_media_dirs(dir, |media_dir| {
        for entry in fs::read_dir(media_dir)? {
            let entry = entry?;
            let path = entry.path();
            let recording = is_recording_mp4(&path);
            if !recording && !is_mp4(&path) {
                continue;
            }
            let meta = entry.metadata()?;
            if !meta.is_file()
                || is_cloud_placeholder(&meta)
                || meta.file_type().is_symlink()
            {
                continue;
            }
            let key = if recording { None } else { CheckedMp4s::key(&path, &meta) };
            if checked.reuse(key) || !is_managed_clip_with(&path, has_ownership_sidecar) {
                continue;
            }
            if !recording {
                match finalize(&path) {
                    Ok(RecordingFinalization::Finalized) => report.repaired.push(path),
                    Ok(RecordingFinalization::Unchanged) => checked.insert(key),
                    Ok(RecordingFinalization::NoMedia) => {}
                    Err(error) => report.unfinalized.push((path, error.to_string())),
                }
                continue;
            }
            let old_marker = clip_ownership_marker_path(&path)?;
            let finalized = if meta.len() == 0 {
                Ok(RecordingFinalization::NoMedia)
            } else {
                finalize(&path)
            };
            match finalized {
                Ok(RecordingFinalization::NoMedia) => {
                    remove_file_if_exists(&path)?;
                    remove_clip_ownership_marker(&path)?;
                    report.deleted_empty += 1;
                    continue;
                }
                // Never publish what couldn't be finalized: it may be damaged
                // or still in use. Keep it exactly as found and retry later.
                Err(error) => {
                    report.unfinalized.push((path, error.to_string()));
                    continue;
                }
                Ok(_) => {}
            }
            if !has_ownership_sidecar(&old_marker) {
                ensure_clip_owned(&path)?;
            }
            let final_path = recording_final_path(&path)
                .map(|candidate| unique_recovered_path(&candidate, &old_marker))
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "invalid recording name"))?;
            let final_marker = clip_ownership_marker_path(&final_path)?;
            fs::rename(&path, &final_path)?;
            if old_marker != final_marker {
                if let Err(marker_error) = fs::rename(&old_marker, &final_marker) {
                    if let Err(rollback_error) = fs::rename(&final_path, &path) {
                        return Err(io::Error::new(
                            marker_error.kind(),
                            format!(
                                "move recovery marker {old_marker:?} to {final_marker:?}: \
                                 {marker_error}; restore recording {final_path:?} to {path:?}: \
                                 {rollback_error}"
                            ),
                        ));
                    }
                    return Err(marker_error);
                }
            }
            report.recovered.push(final_path);
        }
        Ok(())
    })?;
    Ok(report)
}

/// Delete every Clipline-owned saved or in-progress clip below `dir` while
/// preserving unrelated files and the media root itself.
pub fn delete_all_managed_media(dir: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(dir)?;
    if is_link_or_reparse_point(&metadata) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "refusing to delete media through a link or reparse point",
        ));
    }

    let mut clips = Vec::new();
    let mut first_error = None;
    if let Err(error) = collect_clips(dir, None, &mut clips) {
        first_error.get_or_insert(error);
    }
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        first_error.get_or_insert(error);
                        continue;
                    }
                };
                let path = entry.path();
                let metadata = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        first_error.get_or_insert(error);
                        continue;
                    }
                };
                if metadata.is_dir() && !is_link_or_reparse_point(&metadata) {
                    if let Err(error) = collect_clips(&path, None, &mut clips) {
                        first_error.get_or_insert(error);
                    }
                }
            }
        }
        Err(error) => {
            first_error.get_or_insert(error);
        }
    }

    let canonical_root = dir.canonicalize()?;
    for mut clip in clips {
        if clip.recording {
            let sidecar_clip =
                recording_final_path(&clip.path).unwrap_or_else(|| clip.path.clone());
            match clip_sidecars(&sidecar_clip) {
                Ok((sidecars, sidecar_bytes)) => {
                    clip.sidecars = sidecars;
                    clip.sidecar_bytes = sidecar_bytes;
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        if let Err(error) = delete_inventoried_clip_with(
            &clip,
            &canonical_root,
            remove_emptied_session_dir_after_clip_in_root,
        ) {
            first_error.get_or_insert(error);
        }
    }
    if let Err(error) = sweep_emptied_session_dirs(dir) {
        first_error.get_or_insert(error);
    }
    first_error.map_or(Ok(()), Err)
}

pub(crate) fn unique_recovered_path(candidate: &Path, current_marker: &Path) -> PathBuf {
    if recovery_destination_available(candidate, current_marker) {
        return candidate.to_path_buf();
    }
    let parent = candidate.parent().unwrap_or_else(|| Path::new(""));
    let stem = candidate
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session");
    for attempt in 0u32..1024 {
        let name = if attempt == 0 {
            format!("{stem}_recovered.mp4")
        } else {
            format!("{stem}_recovered_{attempt}.mp4")
        };
        let recovered = parent.join(name);
        if recovery_destination_available(&recovered, current_marker) {
            return recovered;
        }
    }
    parent.join(format!(
        "{stem}_recovered_{}.mp4",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ))
}

pub(crate) fn recovery_destination_available(path: &Path, current_marker: &Path) -> bool {
    !path.exists()
        && clip_ownership_marker_path(path)
            .is_ok_and(|marker| marker == current_marker || !marker.exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;

fn mark_owned(path: &Path) {
    std::fs::write(clip_ownership_marker_path(path).unwrap(), b"").unwrap();
}

fn write_owned(dir: &TestDir, relative: &str, bytes: usize) -> PathBuf {
    let path = dir.write(relative, bytes);
    mark_owned(&path);
    path
}

#[test]
fn recover_recording_files_renames_non_empty_and_deletes_empty() {
    let dir = TestDir::new("clipline-storage", "recording-recovery");
    let recording = dir.write("2026-06-13 15-04/session_1.mp4.recording", 10);
    let empty = dir.write("empty.mp4.recording", 0);
    mark_owned(&recording);
    mark_owned(&empty);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    assert_eq!(report.deleted_empty, 1);
    assert!(!recording.exists());
    assert!(!empty.exists());
    assert_eq!(report.recovered.len(), 1);
    assert_eq!(
        report.recovered[0]
            .file_name()
            .and_then(|name| name.to_str()),
        Some("session_1.mp4")
    );
    assert!(report.recovered[0].exists());
}

#[test]
fn recovery_ignores_unmarked_recording_files() {
    let dir = TestDir::new("clipline-storage", "ignore-unowned-recording");
    let unrelated = dir.write("unrelated.mp4.recording", 10);
    let owned = dir.write("2026-07-18 12-00/session_1.mp4.recording", 10);
    dir.write("2026-07-18 12-00/session_1.clipline.json", 2);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

        assert!(unrelated.exists());
        assert!(!owned.exists());
        assert_eq!(report.recovered.len(), 1);
        assert_eq!(
            report.recovered[0]
                .file_name()
                .and_then(|name| name.to_str()),
            Some("session_1.mp4")
        );
    }

    #[test]
    fn failed_recovery_does_not_adopt_an_unmarked_legacy_recording() {
        let dir = TestDir::new("clipline-storage", "recovery-marker-order");
        let recording = dir.write("clip_1234567890.mp4.recording", 20);
        let marker = clip_ownership_marker_path(&recording).unwrap();
        let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), |path| {
            assert_eq!(path, recording);
            assert!(!marker.exists());
            Err(io::Error::other("finalize failed"))
        })
        .unwrap();
        assert_eq!(report.unfinalized.len(), 1);
        assert!(recording.exists());
        assert!(!marker.exists());
    }

#[test]
fn recovery_adopts_unmarked_legacy_clipline_recording() {
    let dir = TestDir::new("clipline-storage", "legacy-recording-recovery");
    let recording = dir.write("2026-07-20 01-31/session_1784525638.mp4.recording", 10);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    let recovered = dir.path().join("2026-07-20 01-31/session_1784525638.mp4");
    assert!(!recording.exists());
    assert_eq!(report.recovered, vec![recovered.clone()]);
    assert!(recovered.exists());
    assert!(recovered.with_extension("clipline.json").is_file());
}

#[test]
fn recovery_handles_mixed_case_recording_suffixes() {
    let dir = TestDir::new("clipline-storage", "mixed-case-recording");
    let recording = dir.write("Session.MP4.RECORDING", 10);
    dir.write("Session.clipline.json", 2);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    assert!(!recording.exists());
    assert_eq!(report.recovered, vec![dir.path().join("Session.MP4")]);
    assert!(report.recovered[0].exists());
}

#[test]
fn recovery_moves_ownership_marker_to_a_unique_destination() {
    let dir = TestDir::new("clipline-storage", "recovery-marker-collision");
    let recording = dir.write("session.mp4.recording", 10);
    mark_owned(&recording);
    dir.write("session.mp4", 5);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    let recovered = dir.path().join("session_recovered.mp4");
    assert_eq!(report.recovered, vec![recovered.clone()]);
    assert!(recovered.exists());
    assert!(recovered.with_extension("clipline.json").exists());
    assert!(!dir.path().join("session.clipline.json").exists());
}

#[test]
fn a_later_run_checks_only_new_changed_and_failed_mp4s() {
    let dir = TestDir::new("clipline-storage", "checked-mp4s");
    let state = dir.path().join("state/checked.bin");
    let media = dir.path().join("media");
    let clip = |name: &str, bytes: usize| write_owned(&dir, &format!("media/session/{name}"), bytes);
    let run = || {
        let mut checked = CheckedMp4s::load(&state);
        let mut seen = Vec::new();
        recover_recording_files(&media, &mut checked, |path| {
            let name = path.file_name().unwrap().to_str().unwrap().to_owned();
            let failed = name == "bad.mp4";
            seen.push(name);
            if failed { Err(io::Error::other("in use")) } else { Ok(RecordingFinalization::Unchanged) }
        })
        .unwrap();
        checked.save(&state).unwrap();
        seen.sort();
        seen
    };
    clip("a.mp4", 10);
    clip("b.mp4", 10);
    clip("bad.mp4", 10);
    assert_eq!(run(), ["a.mp4", "b.mp4", "bad.mp4"]);
    assert_eq!(run(), ["bad.mp4"], "a failure is retried, finished clips are not");

    clip("b.mp4", 11);
    clip("new.mp4", 10);
    assert_eq!(run(), ["b.mp4", "bad.mp4", "new.mp4"]);
    // A recording from a crash is never skipped, whatever its history.
    clip("a.mp4.recording", 10);
    assert_eq!(run(), ["a.mp4.recording", "bad.mp4"]);

    std::fs::write(&state, b"damaged").unwrap();
    let checked = run();
    for name in ["a_recovered.mp4", "b.mp4", "bad.mp4", "new.mp4"] {
        assert!(checked.iter().any(|item| item == name), "not rechecked: {name}");
    }
}

/// The finalizer the app supplies.
fn finalize_with_mp4(path: &Path) -> io::Result<RecordingFinalization> {
    use clipline_mp4::InterruptedRecording;
    Ok(match clipline_mp4::finalize_interrupted_recording_file(path)? {
        InterruptedRecording::NotInterrupted => RecordingFinalization::Unchanged,
        InterruptedRecording::Empty => RecordingFinalization::NoMedia,
        InterruptedRecording::Finalized { .. } => RecordingFinalization::Finalized,
    })
}

/// A full-session recording with `fragments` fragments, finalized or left
/// as a killed recorder leaves it.
fn hybrid_recording(fragments: u32, finalize: bool) -> Vec<u8> {
    use clipline_mp4::{FragSample, HybridMp4Writer, VideoTrackConfig};
    let cfg = VideoTrackConfig::h264(
        64,
        64,
        90_000,
        vec![0x67, 0x64, 0x00, 0x0A, 0xAC],
        vec![0x68, 0xEE, 0x38, 0x80],
    );
    let mut writer = HybridMp4Writer::new(io::Cursor::new(Vec::new()), cfg).unwrap();
    for fragment in 0..fragments {
        let samples: Vec<FragSample> = (0..3)
            .map(|i| FragSample {
                data: format!("fragment-{fragment}-sample-{i}").into_bytes(),
                duration: 3000,
                is_sync: i == 0,
            })
            .collect();
        writer.write_fragment(&samples).unwrap();
    }
    if finalize {
        writer.finalize().unwrap().into_inner()
    } else {
        writer.into_inner().into_inner()
    }
}

fn write_bytes(dir: &TestDir, relative: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.write(relative, 0);
    fs::write(&path, bytes).unwrap();
    path
}

#[cfg(windows)]
#[test]
fn recovery_rechecks_a_replaced_mp4_with_preserved_size_and_mtime() {
    use std::os::windows::fs::FileTimesExt;
    use std::time::Duration;

    let dir = TestDir::new("clipline-storage", "replaced-mp4");
    let state = dir.path().join("checked.bin");
    let complete = hybrid_recording(2, true);
    let path = write_bytes(&dir, "session_1.mp4", &complete);
    mark_owned(&path);
    let original = fs::metadata(&path).unwrap();
    let mut checked = CheckedMp4s::default();
    recover_recording_files(dir.path(), &mut checked, finalize_with_mp4).unwrap();
    checked.save(&state).unwrap();

    // A backup taken after the final moov landed but before the header flip
    // has exactly the finished file's size. Restore it with its old mtime.
    let mut interrupted = hybrid_recording(2, false);
    interrupted.extend_from_slice(&complete[interrupted.len()..]);
    fs::remove_file(&path).unwrap();
    fs::write(&path, interrupted).unwrap();
    let times = fs::FileTimes::new()
        .set_modified(original.modified().unwrap())
        .set_created(original.created().unwrap() - Duration::from_secs(3600));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_times(times)
        .unwrap();

    let mut next = CheckedMp4s::load(&state);
    let report = recover_recording_files(dir.path(), &mut next, finalize_with_mp4).unwrap();
    assert_eq!(fs::read(&path).unwrap(), complete);
    assert_eq!(report.repaired, [path]);
}

#[test]
fn recovery_finalizes_interrupted_recordings_before_renaming_them() {
    let dir = TestDir::new("clipline-storage", "finalize-interrupted-recording");
    let recording = write_bytes(
        &dir,
        "2026-09-30 18-02/session_1.mp4.recording",
        &hybrid_recording(3, false),
    );
    mark_owned(&recording);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    let recovered = dir.path().join("2026-09-30 18-02/session_1.mp4");
    assert_eq!(report.recovered, vec![recovered.clone()]);
    assert!(fs::read(&recovered).unwrap() == hybrid_recording(3, true));
    assert!(report.unfinalized.is_empty());
}

#[test]
fn recovery_deletes_interrupted_recordings_that_hold_no_media() {
    let dir = TestDir::new("clipline-storage", "interrupted-recording-no-media");
    let recording = write_bytes(&dir, "session_1.mp4.recording", &hybrid_recording(0, false));
    mark_owned(&recording);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    assert_eq!(report.deleted_empty, 1);
    assert!(report.recovered.is_empty());
    assert!(!recording.exists());
}

#[test]
fn recovery_repairs_owned_mp4s_that_older_builds_left_unfinalized() {
    let dir = TestDir::new("clipline-storage", "repair-unfinalized-mp4");
    let unfinalized = write_bytes(&dir, "2026-09-30 18-02/session_1.mp4", &hybrid_recording(3, false));
    mark_owned(&unfinalized);
    let finalized = write_bytes(&dir, "2026-09-30 18-02/session_2.mp4", &hybrid_recording(2, true));
    mark_owned(&finalized);
    let foreign = write_bytes(&dir, "foreign.mp4", &hybrid_recording(3, false));

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    assert_eq!(report.repaired, vec![unfinalized.clone()]);
    assert!(fs::read(&unfinalized).unwrap() == hybrid_recording(3, true));
    assert!(fs::read(&finalized).unwrap() == hybrid_recording(2, true));
    assert!(
        fs::read(&foreign).unwrap() == hybrid_recording(3, false),
        "unowned MP4s are user files"
    );
    assert!(report.recovered.is_empty());
}

#[test]
fn recovery_keeps_and_reports_recordings_it_cannot_finalize() {
    let dir = TestDir::new("clipline-storage", "unfinalizable-recording");
    let mut bytes = hybrid_recording(3, false);
    let avc1 = bytes.windows(4).position(|w| w == b"avc1").unwrap();
    bytes[avc1..avc1 + 4].copy_from_slice(b"xvid");
    let recording = write_bytes(&dir, "session_1.mp4.recording", &bytes);
    mark_owned(&recording);
    let damaged_mp4 = write_bytes(&dir, "session_2.mp4", &bytes);
    mark_owned(&damaged_mp4);
    // Failures must not stop recovery of the files around them.
    let healthy_recording =
        write_bytes(&dir, "session_3.mp4.recording", &hybrid_recording(2, false));
    mark_owned(&healthy_recording);
    let healthy_mp4 = write_bytes(&dir, "session_4.mp4", &hybrid_recording(2, false));
    mark_owned(&healthy_mp4);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    let healthy_recovered = dir.path().join("session_3.mp4");
    assert_eq!(report.recovered, vec![healthy_recovered.clone()]);
    assert!(fs::read(&recording).unwrap() == bytes, "kept exactly as found, unpublished");
    assert!(!dir.path().join("session_1.mp4").exists());
    assert!(fs::read(&damaged_mp4).unwrap() == bytes);
    let mut unfinalized: Vec<_> = report.unfinalized.iter().map(|(path, _)| path.clone()).collect();
    unfinalized.sort();
    assert_eq!(unfinalized, vec![recording, damaged_mp4]);
    assert!(fs::read(&healthy_recovered).unwrap() == hybrid_recording(2, true));
    assert_eq!(report.repaired, vec![healthy_mp4.clone()]);
    assert!(fs::read(&healthy_mp4).unwrap() == hybrid_recording(2, true));
}

#[test]
fn recovery_publishes_a_recording_finalized_just_before_a_crash() {
    let dir = TestDir::new("clipline-storage", "finalized-recording-not-renamed");
    let recording = write_bytes(&dir, "session_1.mp4.recording", &hybrid_recording(2, true));
    mark_owned(&recording);

    let report = recover_recording_files(dir.path(), &mut CheckedMp4s::default(), finalize_with_mp4).unwrap();

    let recovered = dir.path().join("session_1.mp4");
    assert_eq!(report.recovered, vec![recovered.clone()]);
    assert!(fs::read(&recovered).unwrap() == hybrid_recording(2, true));
    assert!(report.unfinalized.is_empty() && report.repaired.is_empty());
}

#[test]
fn delete_all_managed_media_removes_owned_clips_recordings_and_sidecars_only() {
    let dir = TestDir::new("clipline-storage", "delete-all-managed");
    let saved = write_owned(&dir, "saved.mp4", 10);
    let saved_markers = dir.write("saved.markers.json", 2);
    let saved_osu = dir.write("saved.osu-enrichment.json", 3);
    let saved_poster = dir.write("saved.poster.jpg", 4);
    let recording = dir.write("2026-08-16 12-00/active.mp4.recording", 20);
    mark_owned(&recording);
    let recording_markers = dir.write("2026-08-16 12-00/active.markers.json", 2);
    let recording_osu = dir.write("2026-08-16 12-00/active.osu-enrichment.json", 3);
    let recording_poster = dir.write("2026-08-16 12-00/active.poster.jpg", 4);
    let session = dir.write("2026-08-16 12-00/clipline-session.json", 5);
    let legacy = dir.write("clip_1786900000.mp4", 7);
    let legacy_recording = dir.write("session_1786900001_1.mp4.recording", 8);
    let foreign = dir.write("foreign.mp4", 30);
    let foreign_poster = dir.write("foreign.poster.jpg", 6);

    delete_all_managed_media(dir.path()).unwrap();

    for removed in [
        saved,
        saved_markers,
        saved_osu,
        saved_poster,
        recording,
        recording_markers,
        recording_osu,
        recording_poster,
        session,
        legacy,
        legacy_recording,
    ] {
        assert!(
            !removed.exists(),
            "managed file was left behind: {removed:?}"
        );
    }
    assert!(foreign.exists(), "unmarked MP4s are user files");
    assert!(
        foreign_poster.exists(),
        "a poster alone does not prove Clipline ownership"
    );
    assert!(dir.path().exists(), "the media root belongs to the caller");
}

#[test]
fn delete_all_managed_media_does_not_follow_linked_session_directories() {
    let root = TestDir::new("clipline-storage", "delete-all-symlink-root");
    let outside = TestDir::new("clipline-storage", "delete-all-symlink-outside");
    let external = write_owned(&outside, "external.mp4", 90);
    let link = root.path().join("linked-session");
    let linked = {
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(outside.path(), &link)
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.path(), &link)
        }
    };
    if let Err(error) = linked {
        eprintln!("skipping symlink containment test: {error}");
        return;
    }

    delete_all_managed_media(root.path()).unwrap();

    assert!(external.exists());
}

#[cfg(unix)]
#[test]
fn delete_all_managed_media_continues_past_an_unreadable_session_directory() {
    use std::os::unix::fs::PermissionsExt;

    let root = TestDir::new("clipline-storage", "delete-all-unreadable-session");
    let owned = write_owned(&root, "owned.mp4", 10);
    let unreadable = root.path().join("unreadable-session");
    fs::create_dir_all(&unreadable).unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();

    let result = delete_all_managed_media(root.path());

    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err(), "the partial failure remains observable");
    assert!(
        !owned.exists(),
        "accessible managed clips are still deleted"
    );
}
}

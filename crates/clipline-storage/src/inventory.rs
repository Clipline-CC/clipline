//! Clip inventory, deletion, and storage accounting.

use std::collections::HashMap;
#[cfg(windows)]
use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
use crate::empty_sessions::remove_emptied_session_dir_after_clip_in_root;
use crate::files::{
    clip_sidecar_path, is_cloud_placeholder, is_mp4, is_recording_mp4, is_regular_sidecar,
    remove_file_if_exists, visit_media_dirs, CLIP_SIDECAR_SUFFIXES,
};
use crate::ownership::is_managed_clip_with;

#[cfg(all(test, windows))]
#[path = "windows/cloud_fixture.rs"]
mod cloud_fixture;
#[cfg(windows)]
#[path = "windows/placeholder_path.rs"]
mod placeholder_path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageStatus {
    pub clip_count: usize,
    pub total_bytes: u64,
    pub quota_bytes: Option<u64>,
}

impl StorageStatus {
    pub fn is_over_quota(&self) -> bool {
        self.quota_bytes
            .is_some_and(|quota| self.total_bytes > quota)
    }
}

pub fn storage_status(dir: &Path, quota_bytes: Option<u64>) -> io::Result<StorageStatus> {
    let clips = inventory(dir, None)?;
    Ok(status_from_clips(&clips, quota_bytes))
}

#[derive(Debug, Clone)]
pub(crate) struct ClipFile {
    pub(crate) path: PathBuf,
    /// Files that live and die with the clip: markers, clip metadata, pending
    /// osu! enrichment, and the cached poster frame. Each is removed alongside
    /// the clip during quota GC so a leftover never keeps an emptied session
    /// folder alive.
    pub(crate) sidecars: Vec<PathBuf>,
    pub(crate) mp4_bytes: u64,
    pub(crate) sidecar_bytes: u64,
    pub(crate) modified: SystemTime,
    pub(crate) recording: bool,
    protected: bool,
}

impl ClipFile {
    pub(crate) fn total_bytes(&self) -> u64 {
        self.mp4_bytes + self.sidecar_bytes
    }

    pub(crate) fn can_delete(&self, additionally_protected: bool) -> bool {
        !self.recording && !self.protected && !additionally_protected
    }
}

/// Clips live at the root (legacy) or one level down in session folders.
pub(crate) fn inventory(dir: &Path, include: Option<&Path>) -> io::Result<Vec<ClipFile>> {
    let mut clips = Vec::new();
    let canonical = include.map(resolve_protected_clip).transpose()?;
    visit_media_dirs(dir, |media_dir| {
        collect_clips(media_dir, include.zip(canonical.as_deref()), &mut clips)
    })?;
    Ok(clips)
}

pub(crate) fn collect_clips(
    dir: &Path,
    protect: Option<(&Path, &Path)>,
    clips: &mut Vec<ClipFile>,
) -> io::Result<()> {
    let mut entries = Vec::new();
    let mut sidecar_candidates = HashMap::new();
    #[cfg(windows)]
    let mut possible_aliases = HashSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let path = Path::new(&name);
        let clip = is_mp4(path) || is_recording_mp4(path);
        let name_bytes = name.as_encoded_bytes();
        if !clip
            && !CLIP_SIDECAR_SUFFIXES.iter().any(|suffix| {
                name_bytes[name_bytes.len().saturating_sub(suffix.len())..]
                    .eq_ignore_ascii_case(suffix.as_bytes())
            })
        {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        if clip {
            entries.push((entry.path(), meta));
        } else {
            #[cfg(windows)]
            possible_aliases.insert(name.to_string_lossy().to_uppercase());
            sidecar_candidates.insert(name, meta.len());
        }
    }
    let sidecar = |path: &Path| {
        let name = path.file_name()?;
        if let Some(&bytes) = sidecar_candidates.get(name) {
            return Some(bytes);
        }
        #[cfg(windows)]
        if possible_aliases.contains(&name.to_string_lossy().to_uppercase()) {
            // The directory controls case sensitivity. A folded spelling
            // only tells us whether the filesystem lookup is worth doing.
            let meta = fs::symlink_metadata(path).ok()?;
            return is_regular_sidecar(&meta).then_some(meta.len());
        }
        None
    };
    let canonical_dir = protect.and_then(|_| dir.canonicalize().ok());
    for (path, meta) in entries {
        let recording = is_recording_mp4(&path);
        let protected = protect.is_some_and(|(original, canonical)| {
            path == original
                || canonical_dir.as_ref().is_some_and(|dir| {
                    Some(dir.as_path()) == canonical.parent()
                        && canonical.file_name() == path.file_name()
                })
        });
        if !protected && !is_managed_clip_with(&path, |proof| sidecar(proof).is_some()) {
            continue;
        }
        let mut sidecars = Vec::new();
        let mut sidecar_bytes = 0;
        if !recording {
            for suffix in CLIP_SIDECAR_SUFFIXES {
                let candidate = clip_sidecar_path(&path, suffix);
                if let Some(bytes) = sidecar(&candidate) {
                    sidecar_bytes += bytes;
                    sidecars.push(candidate);
                }
            }
        }
        clips.push(ClipFile {
            path,
            sidecars,
            mp4_bytes: meta.len(),
            sidecar_bytes,
            modified: meta.modified().unwrap_or(UNIX_EPOCH),
            recording,
            protected,
        });
    }
    Ok(())
}

fn resolve_protected_clip(path: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    if fs::symlink_metadata(path).is_ok_and(|meta| is_cloud_placeholder(&meta)) {
        // If the stored spelling cannot be determined, stop before quota GC
        // can mistake the protected clip for a deletion candidate.
        return placeholder_path::canonicalize(path);
    }
    Ok(path.canonicalize().unwrap_or_else(|_| path.to_owned()))
}

pub(crate) fn status_from_clips(clips: &[ClipFile], quota_bytes: Option<u64>) -> StorageStatus {
    StorageStatus {
        clip_count: clips.iter().filter(|clip| !clip.recording).count(),
        total_bytes: clips.iter().map(ClipFile::total_bytes).sum(),
        quota_bytes,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeletedClip {
    Removed {
        cleanup_error: Option<String>,
    },
    /// Inventoried MP4 vanished before we could delete it.
    AlreadyGone,
    /// Still present but protected (upload lease / active mutation).
    Skipped,
}

#[cfg(test)]
fn delete_inventoried_clip(clip: &ClipFile, media_root: &Path) -> io::Result<DeletedClip> {
    let root = media_root.canonicalize()?;
    delete_inventoried_clip_with(clip, &root, remove_emptied_session_dir_after_clip_in_root)
}

pub(crate) fn delete_inventoried_clip_with(
    clip: &ClipFile,
    canonical_root: &Path,
    cleanup: impl Fn(&Path, &Path) -> io::Result<bool>,
) -> io::Result<DeletedClip> {
    // Never delete through a directory symlink/junction that escaped the
    // configured media root (or any path that no longer resolves under it).
    if !is_within_media_root(&clip.path, canonical_root) {
        return Ok(DeletedClip::Skipped);
    }

    match fs::remove_file(&clip.path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            // Another task already moved or deleted the MP4 (rename/delete).
            // Do not touch the inventoried sidecars — they may still belong
            // to the renamed clip, and the other task owns their cleanup.
            return Ok(DeletedClip::AlreadyGone);
        }
        Err(error) => return Err(error),
    }

    // The MP4 is gone; clip-attached sidecars are best-effort so a transient
    // sidecar error cannot abort collection of remaining over-quota clips.
    for sidecar in &clip.sidecars {
        if fs::symlink_metadata(sidecar).is_ok_and(|meta| is_regular_sidecar(&meta)) {
            let _ = remove_file_if_exists(sidecar);
        }
    }
    // The primary deletion succeeded. Session cleanup is diagnostic only: it
    // must not turn a removed clip into a failed deletion or abort quota GC.
    let cleanup_error = clip.path.parent().and_then(|parent| {
        cleanup(parent, canonical_root)
            .err()
            .map(|error| error.to_string())
    });
    Ok(DeletedClip::Removed { cleanup_error })
}

pub(crate) fn is_within_media_root(path: &Path, media_root: &Path) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|meta| is_cloud_placeholder(&meta)) {
        if let Ok(path) = path.canonicalize() {
            return path.starts_with(media_root);
        }
    }
    // Use the parent for offline clips and clips that may have already moved
    // or vanished since inventory.
    let Some(parent) = path.parent() else {
        return false;
    };
    match parent.canonicalize() {
        Ok(parent) => parent.starts_with(media_root),
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
    use crate::ownership::clip_ownership_marker_path;

#[test]
fn inventory_excludes_directories_named_like_sidecars() {
    let dir = TestDir::new("clipline-storage", "sidecar-directory");
    let clip = write_owned(&dir, "clip.mp4", 17);
    let fake_sidecar = crate::clip_sidecar_path(&clip, crate::MARKERS_SUFFIX);
    fs::create_dir(&fake_sidecar).unwrap();
    let unowned = dir.write("unowned.mp4", 29);
    let fake_marker = clip_ownership_marker_path(&unowned).unwrap();
    fs::create_dir(&fake_marker).unwrap();
    let clips = inventory(dir.path(), None).unwrap();
    assert_eq!(clips.len(), 1);
    assert!(!clips[0].sidecars.contains(&fake_sidecar));
    assert!(!crate::files::clip_sidecars(&clip).unwrap().0.contains(&fake_sidecar));
    assert!(!crate::is_clip_owned(&unowned));
    crate::delete_all_managed_media(dir.path()).unwrap();
    assert!(!clip.exists());
    assert!(fake_sidecar.is_dir());
    assert!(unowned.is_file());
    assert!(fake_marker.is_dir());
}

#[cfg(windows)]
#[test]
fn quota_protects_offline_clip_with_differently_cased_path() {
    let dir = TestDir::new("clipline-storage", "protect-offline-clip");
    let Some(_sync_root) = register_test_sync_root(dir.path()) else {
        return;
    };
    let clip = write_owned(&dir, "clips/Clip.mp4", 17);
    cloud_fixture::convert_to_placeholder(&clip, true).unwrap();
    let protect = clip.with_file_name("clip.mp4");
    assert!(is_cloud_placeholder(&fs::symlink_metadata(&protect).unwrap()));

    let report = crate::enforce_quota(clip.parent().unwrap(), Some(0), Some(&protect)).unwrap();

    assert_eq!(report.deleted_clips, 0, "the offline clip is protected");
    assert!(report.status.is_over_quota());
    assert!(is_cloud_placeholder(&fs::symlink_metadata(&clip).unwrap()));
}

#[cfg(windows)]
#[test]
fn quota_distinguishes_offline_clips_that_differ_only_by_case() {
    let dir = TestDir::new("clipline-storage", "protect-offline-case-sensitive");
    let Some(_sync_root) = register_test_sync_root(dir.path()) else {
        return;
    };
    let library = dir.path().join("clips");
    fs::create_dir(&library).unwrap();
    if !enable_case_sensitivity(&library) {
        return;
    }
    let other = write_owned(&dir, "clips/Clip.mp4", 29);
    let protect = write_owned(&dir, "clips/clip.mp4", 17);
    for clip in [&other, &protect] {
        cloud_fixture::convert_to_placeholder(clip, true).unwrap();
        assert!(is_cloud_placeholder(&fs::symlink_metadata(clip).unwrap()));
    }

    let report = crate::enforce_quota(&library, Some(17), Some(&protect)).unwrap();

    assert_eq!(report.deleted_clips, 1);
    assert_eq!(report.freed_bytes, 29);
    assert!(!other.exists());
    assert!(is_cloud_placeholder(&fs::symlink_metadata(&protect).unwrap()));
}

#[cfg(windows)]
fn register_test_sync_root(path: &Path) -> Option<cloud_fixture::SyncRoot> {
    match cloud_fixture::SyncRoot::register(path) {
        Ok(root) => Some(root),
        // CI hosts may have a temporary volume without Cloud Files support.
        Err(0x8007_0001 | 0x8007_0032 | 0x8007_017b) => {
            eprintln!("Cloud Files is unavailable on the temporary volume");
            None
        }
        Err(result) => panic!("CfRegisterSyncRoot failed: {result:#010x}"),
    }
}

#[cfg(windows)]
#[test]
fn reparse_sidecars_prove_ownership_count_toward_quota_and_are_deleted() {
    use std::os::windows::fs::MetadataExt;

    const REPARSE: u32 = 0x400;
    const ARCHIVE: u32 = 0x20;
    let dir = TestDir::new("clipline-storage", "cloud-sidecars");
    let Some(_sync_root) = register_test_sync_root(dir.path()) else {
        return;
    };
    let library = dir.path().join("clips");
    fs::create_dir(&library).unwrap();
    for wipe in [false, true] {
        let clip = dir.write("clips/match.mp4", 17);
        let mut sidecars = Vec::new();
        for (index, suffix) in CLIP_SIDECAR_SUFFIXES.into_iter().enumerate() {
            let sidecar = dir.write(&format!("clips/match{suffix}"), 100);
            let offline = (index % 2 == 0) == wipe;
            cloud_fixture::convert_to_placeholder(&sidecar, offline).unwrap();
            let meta = fs::symlink_metadata(&sidecar).unwrap();
            let iterator_meta = fs::read_dir(&library)
                .unwrap()
                .map(Result::unwrap)
                .find(|entry| entry.path() == sidecar)
                .unwrap()
                .metadata()
                .unwrap();
            assert_eq!(
                iterator_meta.file_attributes() & (REPARSE | ARCHIVE),
                REPARSE | ARCHIVE
            );
            assert_eq!(is_cloud_placeholder(&meta), offline);
            assert_eq!(is_cloud_placeholder(&iterator_meta), offline);
            sidecars.push(sidecar);
        }

        assert!(crate::is_clip_owned(&clip));
        assert!(!crate::ensure_clip_owned(&clip).unwrap());
        assert_eq!(
            crate::files::clip_sidecars(&clip).unwrap(),
            (sidecars.clone(), 500)
        );
        assert_eq!(storage_status(&library, None).unwrap().total_bytes, 517);
        if wipe {
            crate::delete_all_managed_media(&library).unwrap();
        } else {
            // The MP4 alone fits. Counting sidecars must trigger quota GC.
            assert_eq!(
                crate::enforce_quota(&library, Some(17), None)
                    .unwrap()
                    .deleted_clips,
                1
            );
        }
        for path in sidecars.iter().chain(std::iter::once(&clip)) {
            assert_eq!(
                fs::symlink_metadata(path).unwrap_err().kind(),
                ErrorKind::NotFound
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn inventory_and_wipe_exclude_junctions_named_like_sidecars() {
    let dir = TestDir::new("clipline-storage", "sidecar-junction");
    let outside = TestDir::new("clipline-storage", "outside-sidecar-junction");
    let target = outside.write("external", 200);
    let clip = write_owned(&dir, "clip.mp4", 17);
    let junction = crate::clip_sidecar_path(&clip, crate::MARKERS_SUFFIX);
    let result = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(outside.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );

    assert_eq!(inventory(dir.path(), None).unwrap()[0].total_bytes(), 17);
    assert!(!crate::files::clip_sidecars(&clip).unwrap().0.contains(&junction));
    crate::delete_all_managed_media(dir.path()).unwrap();
    assert!(!clip.exists());
    assert_eq!(fs::metadata(target).unwrap().len(), 200);
    fs::remove_dir(junction).unwrap();
}

#[cfg(windows)]
#[test]
fn quota_respects_sidecar_case_in_a_case_sensitive_directory() {
    let dir = TestDir::new("clipline-storage", "case-sensitive-sidecar");
    if !enable_case_sensitivity(dir.path()) {
        return;
    }
    let owned = write_owned(&dir, "Match.mp4", 17);
    let unrelated = dir.write("match.mp4", 29);
    assert_ne!(
        fs::metadata(&owned).unwrap().len(),
        fs::metadata(&unrelated).unwrap().len()
    );

    let report = crate::enforce_quota(dir.path(), Some(0), None).unwrap();
    assert_eq!(report.deleted_clips, 1);
    assert!(!owned.exists());
    assert!(unrelated.exists());
}

#[cfg(windows)]
fn enable_case_sensitivity(path: &Path) -> bool {
    let enabled = std::process::Command::new("fsutil")
        .args(["file", "setCaseSensitiveInfo"])
        .arg(path)
        .arg("enable")
        .output()
        .is_ok_and(|result| result.status.success());
    if !enabled {
        eprintln!("case-sensitive directories are unavailable");
    }
    enabled
}

#[cfg(any(unix, windows))]
#[test]
fn inventory_and_direct_sidecar_probe_exclude_links_to_external_files() {
    let dir = TestDir::new("clipline-storage", "sidecar-links");
    let outside = TestDir::new("clipline-storage", "outside-sidecar");
    let clip = write_owned(&dir, "clip.mp4", 17);
    let link = crate::clip_sidecar_path(&clip, crate::MARKERS_SUFFIX);
    let target = outside.write("external", 200);
    #[cfg(unix)]
    use std::os::unix::fs::symlink as symlink_file;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file;
    #[cfg(windows)]
    match symlink_file(&target, &link) {
        // Windows requires Developer Mode or a privilege for file symlinks.
        Err(error) if error.raw_os_error() == Some(1314) => {
            eprintln!("file symlinks are unavailable");
            return;
        }
        result => result.unwrap(),
    }
    #[cfg(unix)]
    symlink_file(&target, &link).unwrap();
    let unowned = dir.write("unowned.mp4", 29);
    let linked_marker = clip_ownership_marker_path(&unowned).unwrap();
    symlink_file(&target, &linked_marker).unwrap();
    assert_eq!(inventory(dir.path(), None).unwrap()[0].total_bytes(), 17);
    assert!(!crate::files::clip_sidecars(&clip).unwrap().0.contains(&link));
    assert!(!crate::is_clip_owned(&unowned));
    crate::delete_all_managed_media(dir.path()).unwrap();
    assert!(!clip.exists());
    assert!(unowned.is_file());
    for path in [link, linked_marker] {
        assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
    }
    assert_eq!(fs::metadata(target).unwrap().len(), 200);
}

#[test]
fn status_counts_clip_metadata_and_other_sidecars() {
    let dir = TestDir::new("clipline-storage", "status-counts");
    dir.write("a.mp4", 10);
    dir.write("a.markers.json", 3);
    dir.write("a.clipline.json", 5);
    write_owned(&dir, "b.mp4", 7);

    let status = storage_status(dir.path(), Some(100)).unwrap();

    assert_eq!(status.clip_count, 2);
    assert_eq!(status.total_bytes, 25);
    assert_eq!(status.quota_bytes, Some(100));
    assert!(!status.is_over_quota());
}

#[test]
fn status_counts_recording_bytes_without_counting_a_clip() {
    let dir = TestDir::new("clipline-storage", "status-recording");
    write_owned(&dir, "saved.mp4", 10);
    let recording = dir.write("session.mp4.recording", 90);
    mark_owned(&recording);

    let status = storage_status(dir.path(), Some(100)).unwrap();

    assert_eq!(status.clip_count, 1);
    assert_eq!(status.total_bytes, 100);
}

#[test]
fn quota_status_is_observational_even_when_usage_exceeds_the_limit() {
    let dir = TestDir::new("clipline-storage", "status-never-deletes");
    let old = write_owned(&dir, "old.mp4", 10);
    let markers = dir.write("old.markers.json", 3);
    let recording = dir.write("session.mp4.recording", 7);
    mark_owned(&recording);

    let status = storage_status(dir.path(), Some(1)).unwrap();

    assert!(status.is_over_quota());
    assert_eq!(std::fs::read(&old).unwrap().len(), 10);
    assert_eq!(std::fs::read(&markers).unwrap().len(), 3);
    assert_eq!(std::fs::read(&recording).unwrap().len(), 7);
}

#[test]
fn inventory_ignores_non_mp4_files() {
    let dir = TestDir::new("clipline-storage", "ignore-non-mp4");
    dir.write("notes.txt", 99);
    write_owned(&dir, "clip.mp4", 4);

    let status = storage_status(dir.path(), None).unwrap();

    assert_eq!(status.clip_count, 1);
    assert_eq!(status.total_bytes, 4);
}

#[test]
fn status_ignores_unmarked_mp4_files_in_root_and_child_directories() {
    let dir = TestDir::new("clipline-storage", "ignore-unowned-mp4");
    dir.write("unrelated.mp4", 90);
    dir.write("Movies/also-unrelated.mp4", 80);
    dir.write("2026-07-18 12-00/owned.mp4", 10);
    dir.write("2026-07-18 12-00/owned.clipline.json", 2);

    let status = storage_status(dir.path(), None).unwrap();

    assert_eq!(status.clip_count, 1);
    assert_eq!(status.total_bytes, 12);
}

#[test]
fn status_counts_unmarked_legacy_clipline_filenames() {
    let dir = TestDir::new("clipline-storage", "legacy-generated-status");
    dir.write("clip_1784525638.mp4", 10);
    dir.write("2026-07-20 01-31/session_1784525639_1.mp4", 12);
    dir.write("ordinary.mp4", 90);

    let status = storage_status(dir.path(), None).unwrap();

    assert_eq!(status.clip_count, 2);
    assert_eq!(status.total_bytes, 22);
}

#[test]
fn status_counts_clips_inside_session_folders() {
    let dir = TestDir::new("clipline-storage", "session-status");
    write_owned(&dir, "legacy.mp4", 10);
    write_owned(&dir, "2026-06-12 14-30/clip.mp4", 7);
    dir.write("2026-06-12 14-30/clip.markers.json", 3);

    let status = storage_status(dir.path(), Some(100)).unwrap();

    assert_eq!(status.clip_count, 2);
    assert_eq!(status.total_bytes, 20);
}

#[test]
fn delete_inventoried_clip_skips_sidecars_when_mp4_already_gone() {
    let dir = TestDir::new("clipline-storage", "gc-rename-race");
    let old = write_owned(&dir, "old.mp4", 40);
    let old_meta = dir.path().join("old.clipline.json");
    let old_markers = dir.write("old.markers.json", 3);
    let clip = ClipFile {
        path: old.clone(),
        sidecars: vec![old_meta.clone(), old_markers.clone()],
        mp4_bytes: 40,
        sidecar_bytes: 3,
        modified: UNIX_EPOCH,
        recording: false,
        protected: false,
    };

    // Concurrent rename already moved the MP4; inventoried sidecar paths
    // must be left alone so the renamer can finish moving them.
    std::fs::rename(&old, dir.path().join("renamed.mp4")).unwrap();

    let outcome = delete_inventoried_clip(&clip, dir.path()).unwrap();

    assert_eq!(outcome, DeletedClip::AlreadyGone);
    assert!(old_meta.exists());
    assert!(old_markers.exists());
}

#[test]
fn deleted_clip_reports_session_cleanup_error_without_becoming_a_failure() {
    let dir = TestDir::new("clipline-storage", "gc-cleanup-error");
    let clip_path = write_owned(&dir, "2026-08-30 01-00/old.mp4", 40);
    let marker = clip_ownership_marker_path(&clip_path).unwrap();
    let clip = ClipFile {
        path: clip_path.clone(),
        sidecars: vec![marker],
        mp4_bytes: 40,
        sidecar_bytes: 2,
        modified: UNIX_EPOCH,
        recording: false,
        protected: false,
    };

    let outcome = delete_inventoried_clip_with(&clip, &dir.path().canonicalize().unwrap(), |_, _| {
        Err(io::Error::other("simulated cleanup failure"))
    })
    .unwrap();

    let DeletedClip::Removed { cleanup_error } = outcome else {
        panic!("the MP4 deletion must remain successful");
    };
    assert!(!clip_path.exists());
    assert!(cleanup_error
        .as_deref()
        .is_some_and(|error| error.contains("simulated cleanup failure")));
}

#[test]
fn enforce_quota_skips_clips_outside_canonical_media_root() {
    let root = TestDir::new("clipline-storage", "containment-root");
    let outside = TestDir::new("clipline-storage", "containment-outside");
    let external = write_owned(&outside, "external.mp4", 40);
    let clip = ClipFile {
        path: external.clone(),
        sidecars: Vec::new(),
        mp4_bytes: 40,
        sidecar_bytes: 0,
        modified: UNIX_EPOCH,
        recording: false,
        protected: false,
    };

    let outcome = delete_inventoried_clip(&clip, root.path()).unwrap();

    assert_eq!(outcome, DeletedClip::Skipped);
    assert!(external.exists());
}

fn mark_owned(path: &Path) {
    std::fs::write(clip_ownership_marker_path(path).unwrap(), b"").unwrap();
}

fn write_owned(dir: &TestDir, relative: &str, bytes: usize) -> PathBuf {
    let path = dir.write(relative, bytes);
    mark_owned(&path);
    path
}
}

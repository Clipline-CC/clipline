use super::*;
use clipline_test_utils::TestDir;
use std::{fs, io::ErrorKind};

struct TestBin<'a> {
    dir: &'a Path,
    refuse_recycle: Option<&'static str>,
    refuse_restore: Option<&'static str>,
}

impl RecycleBin for TestBin<'_> {
    type Entry = (PathBuf, same_file::Handle);

    fn recycle(&self, path: &Path) -> Result<Self::Entry, RecycleError> {
        let name = path.file_name().unwrap();
        if self.refuse_recycle.is_some_and(|refused| refused == name) {
            return Err(RecycleError::Unavailable(RecycleUnavailable::TooLarge));
        }
        let entry = self.dir.join(name);
        let identity = same_file::Handle::from_path(path).map_err(|error| error.to_string())?;
        fs::rename(path, &entry).map_err(|error| error.to_string())?;
        Ok((entry, identity))
    }

    fn needs_restore(&self, path: &Path, entry: &Self::Entry) -> Result<bool, String> {
        match same_file::Handle::from_path(path) {
            Ok(identity) if identity == entry.1 => Ok(false),
            Ok(_) => Err("restore collision".into()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
            Err(error) => Err(error.to_string()),
        }
    }

    fn restore(&self, path: &Path, entry: &Self::Entry) -> Result<(), String> {
        if self
            .refuse_restore
            .is_some_and(|refused| path.ends_with(refused))
        {
            return Err("restore failed".into());
        }
        fs::rename(&entry.0, path).map_err(|error| error.to_string())
    }
}

fn fixture() -> (TestDir, PathBuf, PathBuf, PathBuf) {
    let test = TestDir::new("clipline-recycle", "files");
    let bin = test.path().join("bin");
    fs::create_dir(&bin).unwrap();
    let clip = test.path().join("clip.mp4");
    let sidecar = test.path().join("clip.markers.json");
    fs::write(&clip, b"video").unwrap();
    fs::write(&sidecar, b"markers").unwrap();
    (test, bin, clip, sidecar)
}

#[test]
fn unavailable_recycle_reasons_have_stable_ui_codes() {
    use RecycleUnavailable::*;
    assert_eq!(
        serde_json::to_string(&[
            TooLarge,
            DriveUnavailable,
            PathTooLong,
            UnsupportedFilesystem,
            Declined
        ])
        .unwrap(),
        r#"["too_large","drive_unavailable","path_too_long","unsupported_filesystem","declined"]"#
    );
}

#[test]
fn undo_restores_missing_sidecars_when_the_clip_is_already_back() {
    let (_test, dir, clip, sidecar) = fixture();
    let bin = TestBin {
        dir: &dir,
        refuse_recycle: None,
        refuse_restore: None,
    };
    let files = recycle_files(&bin, vec![sidecar.clone(), clip.clone()]).unwrap();
    fs::rename(dir.join("clip.mp4"), &clip).unwrap();
    assert!(restore_clip(&bin, &files).failures.is_empty());
    assert!(restore_clip(&bin, &files).failures.is_empty());
    assert_eq!(fs::read(clip).unwrap(), b"video");
    assert_eq!(fs::read(sidecar).unwrap(), b"markers");
}

#[test]
fn restore_collision_leaves_both_versions_and_sidecars_intact() {
    let (_test, dir, clip, sidecar) = fixture();
    let bin = TestBin {
        dir: &dir,
        refuse_recycle: None,
        refuse_restore: None,
    };
    let files = recycle_files(&bin, vec![sidecar.clone(), clip.clone()]).unwrap();
    fs::write(&clip, b"replacement").unwrap();
    assert!(!restore_clip(&bin, &files).media_restored);
    assert_eq!(fs::read(clip).unwrap(), b"replacement");
    assert_eq!(fs::read(dir.join("clip.mp4")).unwrap(), b"video");
    assert!(dir.join("clip.markers.json").is_file());
    assert!(!sidecar.exists());
}

#[test]
fn undo_restores_media_and_markers_even_when_an_optional_sidecar_collides() {
    let (_test, dir, clip, sidecar) = fixture();
    let poster = clip.with_extension("poster.jpg");
    fs::write(&poster, b"old poster").unwrap();
    let bin = TestBin {
        dir: &dir,
        refuse_recycle: None,
        refuse_restore: None,
    };
    let files = recycle_files(&bin, vec![sidecar.clone(), poster.clone(), clip.clone()]).unwrap();
    fs::write(&poster, b"new poster").unwrap();
    let restored = restore_clip(&bin, &files);
    assert!(restored.media_restored);
    assert_eq!(restored.failures.len(), 1);
    assert!(restored.failures[0].contains("clip.poster.jpg"));
    assert_eq!(fs::read(&clip).unwrap(), b"video");
    assert_eq!(fs::read(&sidecar).unwrap(), b"markers");
    assert_eq!(fs::read(&poster).unwrap(), b"new poster");
}

#[test]
fn failed_recycle_restores_the_sidecars_it_already_moved() {
    let (_test, dir, clip, sidecar) = fixture();
    let bin = TestBin {
        dir: &dir,
        refuse_recycle: Some("clip.mp4"),
        refuse_restore: None,
    };
    assert!(matches!(
        recycle_files(&bin, vec![sidecar.clone(), clip.clone()]),
        Err(RecycleError::Unavailable(RecycleUnavailable::TooLarge))
    ));
    assert!(clip.is_file());
    assert!(sidecar.is_file());
}

#[test]
fn failed_rollback_preserves_the_recycled_file_and_reports_where_to_recover_it() {
    let (_test, dir, clip, sidecar) = fixture();
    let bin = TestBin {
        dir: &dir,
        refuse_recycle: Some("clip.mp4"),
        refuse_restore: Some("clip.markers.json"),
    };
    let error = recycle_files(&bin, vec![sidecar, clip.clone()]).unwrap_err();
    let RecycleError::Failed(error) = error else {
        panic!("partial rollback must not offer permanent deletion");
    };
    assert!(error.contains("Recycle Bin") && error.contains("restore failed"));
    assert!(clip.is_file());
    assert_eq!(fs::read(dir.join("clip.markers.json")).unwrap(), b"markers");
}

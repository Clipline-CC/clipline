use super::*;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AudioPreviewPruneReport {
    removed_files: usize,
    removed_bytes: u64,
    reusable_bytes: u64,
}

pub(crate) fn is_audio_preview_mp4(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("audio-preview-") && name.ends_with(".mp4"))
}

pub(crate) fn is_audio_preview_partial(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("audio-preview-") && name.ends_with(".tmp"))
}

#[derive(Debug)]
struct CachedAudioPreview {
    path: PathBuf,
    len: u64,
    modified: std::time::SystemTime,
}

const AUDIO_PREVIEW_PARTIAL_MAX_AGE: Duration = Duration::from_secs(3600);
static AUDIO_PREVIEW_START_TIME: OnceLock<std::time::SystemTime> = OnceLock::new();
static AUDIO_PREVIEW_FLIGHTS: std::sync::LazyLock<Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashSet::new()));
static AUDIO_PREVIEW_AVAILABLE: std::sync::Condvar = std::sync::Condvar::new();

pub(crate) fn note_audio_preview_startup() {
    AUDIO_PREVIEW_START_TIME.get_or_init(std::time::SystemTime::now);
}

#[derive(Debug)]
pub(crate) struct AudioPreviewFlight(Vec<PathBuf>);

impl AudioPreviewFlight {
    pub(crate) fn acquire(paths: &[PathBuf]) -> Result<Self, String> {
        let mut flights = AUDIO_PREVIEW_FLIGHTS
            .lock()
            .map_err(|_| "audio preview cache lock poisoned")?;
        while paths.iter().any(|path| flights.contains(path)) {
            flights = AUDIO_PREVIEW_AVAILABLE
                .wait(flights)
                .map_err(|_| "audio preview cache lock poisoned")?;
        }
        flights.extend(paths.iter().cloned());
        Ok(Self(paths.to_vec()))
    }
}

impl Drop for AudioPreviewFlight {
    fn drop(&mut self) {
        let mut flights = AUDIO_PREVIEW_FLIGHTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for path in &self.0 {
            flights.remove(path);
        }
        AUDIO_PREVIEW_AVAILABLE.notify_all();
    }
}

pub(crate) fn prune_audio_preview_cache(
    dir: &Path,
    protected: &[PathBuf],
    max_bytes: u64,
) -> Result<AudioPreviewPruneReport, String> {
    prune_audio_preview_cache_before(dir, protected, max_bytes, None)
}

fn prune_audio_preview_cache_before(
    dir: &Path,
    protected: &[PathBuf],
    max_bytes: u64,
    startup_cutoff: Option<std::time::SystemTime>,
) -> Result<AudioPreviewPruneReport, String> {
    // Exclude active flight changes for the entire scan and eviction pass.
    let flights = AUDIO_PREVIEW_FLIGHTS
        .lock()
        .map_err(|_| "audio preview cache lock poisoned")?;
    let protected: HashSet<_> = protected
        .iter()
        .chain(flights.iter())
        .flat_map(|path| [Some(path.clone()), path.canonicalize().ok()])
        .flatten()
        .collect();
    let now = std::time::SystemTime::now();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(format!("read audio preview cache {dir:?}: {error}")),
    };
    let mut report = AudioPreviewPruneReport::default();
    let mut total_bytes = 0_u64;
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("read audio preview cache entry: {error}"))?;
        let path = entry.path();
        let partial = is_audio_preview_partial(&path);
        if !partial && !is_audio_preview_mp4(&path) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(metadata) if metadata.is_file() => metadata,
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("read audio preview metadata {path:?}: {error}")),
        };
        let len = metadata.len();
        let modified = metadata.modified();
        if partial {
            if modified
                .ok()
                .and_then(|time| now.duration_since(time).ok())
                .is_some_and(|age| age >= AUDIO_PREVIEW_PARTIAL_MAX_AGE)
                && std::fs::remove_file(&path).is_ok()
            {
                report.removed_files += 1;
                report.removed_bytes = report.removed_bytes.saturating_add(len);
            }
            continue;
        }
        total_bytes = total_bytes.saturating_add(len);
        let modified = modified.unwrap_or(std::time::UNIX_EPOCH);
        if startup_cutoff.is_some_and(|cutoff| modified >= cutoff)
            || protected.contains(&path)
            || path
                .canonicalize()
                .is_ok_and(|path| protected.contains(&path))
        {
            continue;
        }
        report.reusable_bytes = report.reusable_bytes.saturating_add(len);
        candidates.push(CachedAudioPreview {
            path,
            len,
            modified,
        });
    }
    candidates.sort_by(|left, right| {
        left.modified
            .cmp(&right.modified)
            .then_with(|| left.path.cmp(&right.path))
    });
    for candidate in candidates {
        if total_bytes <= max_bytes {
            break;
        }
        if std::fs::remove_file(&candidate.path).is_ok() {
            report.removed_files += 1;
            report.removed_bytes = report.removed_bytes.saturating_add(candidate.len);
            report.reusable_bytes = report.reusable_bytes.saturating_sub(candidate.len);
            total_bytes = total_bytes.saturating_sub(candidate.len);
        }
    }
    Ok(report)
}

pub(crate) fn touch_audio_preview(path: &Path) -> Result<(), String> {
    std::fs::File::options()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(std::time::SystemTime::now()))
        .map_err(|error| format!("refresh audio preview recency {path:?}: {error}"))
}

pub(crate) fn prune_audio_preview_cache_on_startup() -> Result<AudioPreviewPruneReport, String> {
    let dir = crate::settings::audio_preview_cache_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("create audio preview cache {dir:?}: {e}"))?;
    let cutoff = *AUDIO_PREVIEW_START_TIME.get_or_init(std::time::SystemTime::now);
    prune_audio_preview_cache_before(&dir, &[], AUDIO_PREVIEW_CACHE_MAX_BYTES, Some(cutoff))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
    #[test]
    fn audio_preview_cache_prunes_lru_and_partials_but_preserves_protected_file() {
        let dir = TestDir::new("clipline-library", "audio-preview-cache-lru");
        let oldest = dir.path().join("audio-preview-0001.mp4");
        let newest = dir.path().join("audio-preview-0002.mp4");
        let protected = dir.path().join("audio-preview-0003.mp4");
        let partial = dir.path().join("audio-preview-0004.mp4.1.2.tmp");
        std::fs::write(&oldest, [0_u8; 6]).unwrap();
        std::fs::write(&newest, [0_u8; 6]).unwrap();
        std::fs::write(&protected, [0_u8; 20]).unwrap();
        std::fs::write(&partial, [0_u8; 3]).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&partial)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&oldest)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
            .unwrap();
        std::fs::File::options()
            .write(true)
            .open(&newest)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(2))
            .unwrap();

            let report =
                prune_audio_preview_cache(dir.path(), std::slice::from_ref(&protected), 26).unwrap();

            assert!(!oldest.exists());
            assert!(newest.exists());
            assert!(protected.exists());
            assert!(!partial.exists());
            assert_eq!(report.reusable_bytes, 6);
        }
        #[test]
        fn audio_preview_cache_keeps_oversized_protected_and_evicts_all_reusable() {
            let dir = TestDir::new(
                "clipline-library",
                "audio-preview-cache-oversized-protected",
            );
            let oldest = dir.path().join("audio-preview-0001.mp4");
            let newest = dir.path().join("audio-preview-0002.mp4");
            let protected = dir.path().join("audio-preview-0003.mp4");
            std::fs::write(&oldest, [0_u8; 6]).unwrap();
            std::fs::write(&newest, [0_u8; 6]).unwrap();
            std::fs::write(&protected, [0_u8; 20]).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&oldest)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
                .unwrap();
            std::fs::File::options()
                .write(true)
                .open(&newest)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(2))
                .unwrap();

            let report =
                prune_audio_preview_cache(dir.path(), std::slice::from_ref(&protected), 10).unwrap();

        assert!(!oldest.exists());
        assert!(!newest.exists());
        assert!(protected.exists());
        assert_eq!(report.reusable_bytes, 0);
    }
    #[test]
    fn audio_preview_prune_preserves_a_fresh_partial() {
        let dir = TestDir::new("clipline-library", "audio-preview-active");
        let partial = dir.path().join("audio-preview-current.mp4.1.tmp");
        std::fs::write(&partial, b"active").unwrap();
        prune_audio_preview_cache(dir.path(), &[], 0).unwrap();
        assert!(partial.exists());
    }

    #[test]
    fn startup_prune_only_evicts_preexisting_previews() {
        let dir = TestDir::new("clipline-library", "startup-preview-cutoff");
        let old = dir.path().join("audio-preview-old.mp4");
        let new = dir.path().join("audio-preview-new.mp4");
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        let start = std::time::UNIX_EPOCH + Duration::from_secs(100);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(start - Duration::from_secs(1))
            .unwrap();

        prune_audio_preview_cache_before(dir.path(), &[], 0, Some(start)).unwrap();
        assert!(!old.exists());
        assert!(new.exists());
    }

    #[test]
    fn audio_preview_cache_hit_refreshes_recency() {
        let dir = TestDir::new("clipline-library", "audio-preview-cache-touch");
        let preview = dir.path().join("audio-preview-abcd.mp4");
        std::fs::write(&preview, b"preview").unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
        std::fs::File::options()
            .write(true)
            .open(&preview)
            .unwrap()
            .set_modified(old)
            .unwrap();

            touch_audio_preview(&preview).unwrap();

            assert!(std::fs::metadata(&preview).unwrap().modified().unwrap() > old);
        }
}

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RecycleUnavailable {
    TooLarge,
    DriveUnavailable,
    PathTooLong,
    UnsupportedFilesystem,
    Declined,
}

#[derive(Debug)]
pub(crate) enum RecycleError {
    Unavailable(RecycleUnavailable),
    Failed(String),
}

impl std::fmt::Display for RecycleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Failed(error) => f.write_str(error),
            Self::Unavailable(reason) => f.write_str(match reason {
                RecycleUnavailable::TooLarge => "A file is too large for the Recycle Bin",
                RecycleUnavailable::DriveUnavailable => {
                    "The Recycle Bin is unavailable on this drive"
                }
                RecycleUnavailable::PathTooLong => "A file path is too long for the Recycle Bin",
                RecycleUnavailable::UnsupportedFilesystem => {
                    "This drive cannot recycle the file safely"
                }
                RecycleUnavailable::Declined => "Windows declined to recycle the file",
            }),
        }
    }
}

impl From<String> for RecycleError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

pub(crate) trait RecycleBin {
    type Entry;

    fn recycle(&self, path: &Path) -> Result<Self::Entry, RecycleError>;
    /// Release any extra recovery state only after the entire clip is recycled.
    fn commit_recycle(&self, _entry: &mut Self::Entry) {}
    fn rollback_recycle(&self, path: &Path, entry: &Self::Entry) -> Result<(), String> {
        self.restore(path, entry)
    }
    /// True when a restore is needed, false when this exact file is already back.
    fn needs_restore(&self, path: &Path, entry: &Self::Entry) -> Result<bool, String>;
    fn restore(&self, path: &Path, entry: &Self::Entry) -> Result<(), String>;
}

pub(crate) type RecycledFiles<T> = Vec<(PathBuf, T)>;

pub(crate) fn recycle_files<B: RecycleBin>(
    bin: &B,
    paths: Vec<PathBuf>,
) -> Result<RecycledFiles<B::Entry>, RecycleError> {
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        match bin.recycle(&path) {
            Ok(entry) => files.push((path, entry)),
            Err(error) => {
                let failures: Vec<_> = files
                    .iter()
                    .rev()
                    .filter_map(|(path, entry)| {
                        bin.rollback_recycle(path, entry)
                            .err()
                            .map(|error| format!("{}: {error}", path.display()))
                    })
                    .collect();
                return if failures.is_empty() {
                    Err(error)
                } else {
                    Err(RecycleError::Failed(format!(
                        "{error}. Some files could not be returned from the Recycle Bin: {}",
                        failures.join("; ")
                    )))
                };
            }
        }
    }
    for (_, entry) in &mut files {
        bin.commit_recycle(entry);
    }
    Ok(files)
}

#[derive(Default)]
pub(crate) struct RestoredClip {
    pub(crate) media_restored: bool,
    pub(crate) failures: Vec<String>,
}

/// Media is last in the recycle order, after the clip metadata, markers and
/// optional sidecars. Only attach sidecars if our original MP4 is back.
pub(crate) fn restore_clip<B: RecycleBin>(bin: &B, files: &[(PathBuf, B::Entry)]) -> RestoredClip {
    let Some((media, sidecars)) = files.split_last() else {
        return RestoredClip::default();
    };
    match restore_file(bin, media) {
        Ok(()) => RestoredClip {
            media_restored: true,
            failures: restore_sidecars(bin, sidecars.iter()),
        },
        Err(error) => RestoredClip {
            media_restored: false,
            failures: vec![error],
        },
    }
}

fn restore_file<B: RecycleBin>(bin: &B, (path, entry): &(PathBuf, B::Entry)) -> Result<(), String> {
    (|| {
        if bin.needs_restore(path, entry)? {
            bin.restore(path, entry)?;
        }
        Ok::<(), String>(())
    })()
    .map_err(|error| format!("{}: {error}", path.display()))
}

fn restore_sidecars<'a, B: RecycleBin>(
    bin: &B,
    files: impl Iterator<Item = &'a (PathBuf, B::Entry)>,
) -> Vec<String>
where
    B::Entry: 'a,
{
    files
        .filter_map(|file| restore_file(bin, file).err())
        .collect()
}

#[cfg(test)]
#[path = "recycle_tests.rs"]
mod tests;

use std::path::{Path, PathBuf};

pub(crate) trait RecycleBin {
    type Entry;

    fn recycle(&self, path: &Path) -> Result<Self::Entry, String>;
    /// True when a restore is needed, false when this exact file is already back.
    fn needs_restore(&self, path: &Path, entry: &Self::Entry) -> Result<bool, String>;
    fn restore(&self, path: &Path, entry: &Self::Entry) -> Result<(), String>;
}

pub(crate) type RecycledFiles<T> = Vec<(PathBuf, T)>;

pub(crate) fn recycle_files<B: RecycleBin>(
    bin: &B,
    paths: Vec<PathBuf>,
) -> Result<RecycledFiles<B::Entry>, String> {
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        match bin.recycle(&path) {
            Ok(entry) => files.push((path, entry)),
            Err(error) => {
                let failures = restore_sidecars(bin, files.iter().rev());
                return if failures.is_empty() {
                    Err(error)
                } else {
                    Err(format!(
                        "{error}. Some files could not be returned from the Recycle Bin: {}",
                        failures.join("; ")
                    ))
                };
            }
        }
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
pub(crate) fn restore_clip<B: RecycleBin>(
    bin: &B,
    files: &[(PathBuf, B::Entry)],
) -> RestoredClip {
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
    files.filter_map(|file| restore_file(bin, file).err()).collect()
}

#[cfg(test)]
#[path = "recycle_tests.rs"]
mod tests;

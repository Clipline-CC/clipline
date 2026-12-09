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
                return match restore_files(bin, &files) {
                    Ok(()) => Err(error),
                    Err(restore) => Err(format!(
                        "{error}. Some files are still in the Recycle Bin: {restore}"
                    )),
                };
            }
        }
    }
    Ok(files)
}

pub(crate) fn restore_files<B: RecycleBin>(
    bin: &B,
    files: &RecycledFiles<B::Entry>,
) -> Result<(), String> {
    let mut pending = Vec::new();
    // Check the entire clip before moving any of it back. The platform also
    // checks each move because Explorer may change the destination meanwhile.
    for (path, entry) in files {
        if bin.needs_restore(path, entry)? {
            pending.push((path, entry));
        }
    }
    for (path, entry) in pending {
        bin.restore(path, entry)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "recycle_tests.rs"]
mod tests;

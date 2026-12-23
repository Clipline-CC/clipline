//! Which finished MP4s startup recovery has already checked. Checking opens
//! the file, which for a large library on a hard drive is thousands of seeks
//! before the window can appear.

use std::collections::HashSet;
use std::fs::{self, Metadata};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io;
use std::path::Path;

/// Path, size and file times of every MP4 that needed no recovery.
/// Losing this file, or a changed hash function, only repeats the checks.
#[derive(Default)]
pub struct CheckedMp4s {
    previous: HashSet<u64>,
    current: HashSet<u64>,
}

impl CheckedMp4s {
    pub fn load(file: &Path) -> Self {
        let bytes = fs::read(file).unwrap_or_default();
        let previous = bytes.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
        Self { previous, current: HashSet::new() }
    }

    /// Keep only what this run saw, so deleted clips do not accumulate.
    pub fn save(&self, file: &Path) -> io::Result<()> {
        if self.current == self.previous {
            return Ok(());
        }
        let bytes: Vec<u8> = self.current.iter().flat_map(|key| key.to_le_bytes()).collect();
        let tmp = file.with_extension("tmp");
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, file)
    }

    /// `None` for a file without a modification time: always check it.
    pub(crate) fn key(path: &Path, meta: &Metadata) -> Option<u64> {
        let mut hasher = DefaultHasher::new();
        // A restored copy can keep both size and modification time, even
        // when its final header flip was lost. Use the creation time too
        // where the directory entry supplies it, without reopening the file.
        (path, meta.len(), meta.modified().ok()?, meta.created().ok()).hash(&mut hasher);
        Some(hasher.finish())
    }

    /// Whether an earlier run checked exactly this file; remembers it if so.
    pub(crate) fn reuse(&mut self, key: Option<u64>) -> bool {
        let Some(key) = key.filter(|key| self.previous.contains(key)) else {
            return false;
        };
        self.current.insert(key);
        true
    }

    pub(crate) fn insert(&mut self, key: Option<u64>) {
        self.current.extend(key);
    }
}

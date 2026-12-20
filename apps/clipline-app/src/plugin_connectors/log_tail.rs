use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use clipline_plugin_protocol::CanonicalLogFileTail;
use clipline_storage::is_link_or_reparse_point;
use same_file::Handle;

use super::{log_discovery, redact};

const MAX_BACKSCAN: u64 = 64 * 1024;
const MAX_BATCH_BYTES: usize = 64 * 1024;
const MAX_BATCH_LINES: usize = 256;
const MAX_READ_PER_POLL: u64 = 1024 * 1024;
const EMPTY_EVENT: &str = r#"{"lines":[]}"#;

#[derive(Default)]
pub(super) struct Batch {
    lines: VecDeque<String>,
    bytes: usize,
    pub(super) dropped: bool,
}

impl Batch {
    fn push(&mut self, line: &str) {
        let encoded = serde_json::to_string(line).expect("serializing a string cannot fail");
        let bytes = encoded.len() + 1;
        if bytes + EMPTY_EVENT.len() - 1 > MAX_BATCH_BYTES {
            self.dropped = true;
            return;
        }
        self.bytes += bytes;
        self.lines.push_back(encoded);
        while self.lines.len() > MAX_BATCH_LINES
            || self.bytes + EMPTY_EVENT.len() - 1 > MAX_BATCH_BYTES
        {
            self.bytes -= self
                .lines
                .pop_front()
                .expect("an oversized batch has lines")
                .len()
                + 1;
            self.dropped = true;
        }
    }

    pub(super) fn take(&mut self) -> Option<(String, bool)> {
        if self.lines.is_empty() {
            return None;
        }
        let mut result = String::with_capacity(self.bytes + EMPTY_EVENT.len() - 1);
        result.push_str(r#"{"lines":["#);
        for (idx, line) in self.lines.drain(..).enumerate() {
            if idx > 0 {
                result.push(',');
            }
            result.push_str(&line);
        }
        result.push_str("]}");
        self.bytes = 0;
        Some((result, std::mem::take(&mut self.dropped)))
    }
}

struct TailReader {
    identity: Handle,
    offset: u64,
    pending: Vec<u8>,
    discard_line: bool,
    checkpoint: Vec<u8>,
}

impl TailReader {
    #[cfg(test)]
    fn open(path: &Path, backscan: u32) -> io::Result<Self> {
        Self::new(open_verified(path)?, Some(backscan))
    }

    fn new(mut identity: Handle, backscan: Option<u32>) -> io::Result<Self> {
        let file = identity.as_file_mut();
        let mut sample = Vec::new();
        file.take(512).read_to_end(&mut sample)?;
        if sample.starts_with(&[0xFF, 0xFE])
            || sample.starts_with(&[0xFE, 0xFF])
            || sample.contains(&0)
        {
            return Err(unsupported_encoding());
        }
        let len = file.metadata()?.len();
        let offset = backscan.map_or(0, |bytes| {
            len.saturating_sub(u64::from(bytes).min(MAX_BACKSCAN))
        });
        let discard_line = if offset > 0 {
            file.seek(SeekFrom::Start(offset - 1))?;
            let mut byte = [0];
            file.read_exact(&mut byte)?;
            byte[0] != b'\n'
        } else {
            false
        };
        file.seek(SeekFrom::Start(offset))?;
        Ok(Self {
            identity,
            offset,
            pending: Vec::new(),
            discard_line,
            checkpoint: Vec::new(),
        })
    }

    fn drain(&mut self, prefixes: &[String], batch: &mut Batch) -> io::Result<bool> {
        let len = self.identity.as_file().metadata()?.len();
        if len < self.offset || !self.checkpoint_matches()? {
            self.seek(0)?;
        } else if len == self.offset {
            // Check the tail even at the same length to detect truncate-and-rewrite.
            return Ok(true);
        }
        if len.saturating_sub(self.offset) > MAX_READ_PER_POLL {
            self.seek(len - MAX_READ_PER_POLL)?;
            self.discard_line = true;
            batch.dropped = true;
        }
        let end = self.offset + MAX_READ_PER_POLL;
        let mut buffer = [0; 8192];
        while self.offset < end {
            let max = (end - self.offset).min(buffer.len() as u64) as usize;
            let n = self.identity.as_file_mut().read(&mut buffer[..max])?;
            if n == 0 {
                return Ok(true);
            }
            self.offset += n as u64;
            let bytes = &buffer[..n];
            if bytes.contains(&0)
                || (self.offset == n as u64
                    && (bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF])))
            {
                self.seek(0)?;
                return Err(unsupported_encoding());
            }
            self.checkpoint.clear();
            self.checkpoint
                .extend_from_slice(&bytes[n.saturating_sub(32)..]);
            self.feed(bytes, prefixes, batch);
        }
        Ok(self.identity.as_file().metadata()?.len() <= self.offset)
    }

    fn seek(&mut self, offset: u64) -> io::Result<()> {
        self.identity.as_file_mut().seek(SeekFrom::Start(offset))?;
        self.offset = offset;
        self.pending.clear();
        self.checkpoint.clear();
        self.discard_line = false;
        Ok(())
    }

    fn checkpoint_matches(&mut self) -> io::Result<bool> {
        if self.checkpoint.is_empty() {
            return Ok(true);
        }
        let mut sample = [0; 32];
        let sample = &mut sample[..self.checkpoint.len()];
        self.identity.as_file_mut()
            .seek(SeekFrom::Start(self.offset - sample.len() as u64))?;
        let read = self.identity.as_file_mut().read_exact(sample);
        self.identity.as_file_mut().seek(SeekFrom::Start(self.offset))?;
        match read {
            Ok(()) => Ok(sample == self.checkpoint),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn feed(&mut self, bytes: &[u8], prefixes: &[String], batch: &mut Batch) {
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let ending = part.ends_with(b"\n");
            if !self.discard_line {
                if self.pending.len() + part.len() <= MAX_BATCH_BYTES {
                    self.pending.extend_from_slice(part);
                } else {
                    self.pending.clear();
                    self.discard_line = true;
                    batch.dropped = true;
                }
            }
            if ending {
                if !self.discard_line {
                    self.push_line(prefixes, batch);
                }
                self.discard_line = false;
                self.pending.clear();
            }
        }
    }

    fn push_line(&self, prefixes: &[String], batch: &mut Batch) {
        let bytes = self.pending.strip_suffix(b"\n").unwrap_or(&self.pending);
        let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
        let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        if prefixes
            .iter()
            .any(|prefix| bytes.starts_with(prefix.as_bytes()))
        {
            match std::str::from_utf8(bytes) {
                Ok(line) => batch.push(&redact::redact(line)),
                Err(_) => batch.dropped = true,
            }
        }
    }
}

fn unsupported_encoding() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "UTF-16 or binary log data is unsupported. Choose a UTF-8 log.",
    )
}

fn open_verified(path: &Path) -> io::Result<Handle> {
    if !log_discovery::verified_path(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose a regular log file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        options
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_link_or_reparse_point(&metadata) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Log file changed during opening",
        ));
    }
    log_discovery::verified_path(path)?;
    // The handle must still name the confirmed location: a parent swapped
    // for a junction while opening redirects the handle elsewhere.
    #[cfg(windows)]
    if !crate::plugin_assets::paths_equal_windows(
        &crate::windows::final_path_from_handle(&file)?,
        &unaliased_path(path)?,
    ) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Log file resolved outside the confirmed path",
        ));
    }
    let identity = Handle::from_file(file)?;
    #[cfg(not(windows))]
    if Handle::from_path(path)? != identity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Log file changed during opening",
        ));
    }
    Ok(identity)
}

/// The confirmed path as the kernel reports an opened handle's path, without
/// following any link inside it. 8.3 short names are expanded, and only the
/// drive root is resolved, so a `subst` or mapped drive maps to its target.
/// Re-resolving the whole path instead would follow a parent directory an
/// attacker swapped for a junction, agreeing with the redirected handle.
#[cfg(windows)]
pub(super) fn unaliased_path(path: &Path) -> io::Result<PathBuf> {
    use std::path::Component;

    let long = crate::windows::long_path_name(path)?;
    let mut parts = long.components();
    let mut root = PathBuf::new();
    for part in parts.by_ref() {
        root.push(part);
        if part == Component::RootDir {
            break;
        }
    }
    let mut real = std::fs::canonicalize(&root)?;
    for part in parts {
        match part {
            Component::Normal(name) => real.push(name),
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Choose an absolute log path",
                ))
            }
        }
    }
    Ok(real)
}

pub(super) struct TailPoller {
    path: PathBuf,
    directory: Option<bool>,
    spec: CanonicalLogFileTail,
    globs: Vec<String>,
    reader: Option<TailReader>,
    initial: bool,
}

impl TailPoller {
    pub(super) fn new(path: PathBuf, spec: CanonicalLogFileTail) -> Self {
        let directory = log_discovery::verified_path(&path)
            .ok()
            .map(|meta| meta.is_dir());
        let globs = spec
            .known_locations
            .iter()
            .map(|location| location.filename_glob.clone())
            .collect();
        Self {
            path,
            directory,
            spec,
            globs,
            reader: None,
            initial: true,
        }
    }

    pub(super) fn poll(&mut self, batch: &mut Batch) -> io::Result<bool> {
        if self.directory.is_none() {
            self.directory = log_discovery::verified_path(&self.path)
                .ok()
                .map(|meta| meta.is_dir());
        }
        let selected = if self.directory == Some(true) {
            log_discovery::newest_matching(&self.path, &self.globs)
        } else {
            Ok(Some(self.path.clone()))
        };
        let next = selected.and_then(|path| path.map(|path| open_verified(&path)).transpose());
        let backscan = self.initial.then_some(self.spec.backscan_bytes);
        self.initial = false;
        let replacement = match next {
            Ok(Some(identity))
                if self
                    .reader
                    .as_ref()
                    .is_none_or(|current| current.identity != identity) =>
            {
                Some(identity)
            }
            Ok(Some(_)) => None,
            Ok(None) if self.reader.is_some() => None,
            Ok(None) => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Waiting for a matching log file.",
                ))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound && self.reader.is_some() => None,
            Err(error) => return Err(error),
        };
        if let Some(identity) = replacement {
            if let Some(reader) = &mut self.reader {
                // The share-delete handle can still contain final lines from
                // the former file after the game has renamed it.
                if !reader
                    .drain(&self.spec.line_prefixes, batch)
                    .unwrap_or_else(|_| {
                        batch.dropped = true;
                        true
                    })
                {
                    return Ok(false);
                }
            }
            self.reader = Some(TailReader::new(identity, backscan)?);
        }
        self.reader
            .as_mut()
            .expect("a verified log reader is open")
            .drain(&self.spec.line_prefixes, batch)
    }
}

#[cfg(test)]
mod tests;

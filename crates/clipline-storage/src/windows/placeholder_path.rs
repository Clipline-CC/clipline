//! Resolve the stored path of an offline file through its reparse point.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, RawHandle};
use std::path::{Path, PathBuf};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFinalPathNameByHandleW(file: RawHandle, path: *mut u16, capacity: u32, flags: u32)
        -> u32;
}

pub(super) fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_NAME_NORMALIZED: u32 = 0;

    // Open the placeholder itself with no data access, so the filesystem
    // resolves the name under the directory's own case-sensitivity rules.
    let file = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut path = vec![0; 260];
    loop {
        // SAFETY: The file owns a live handle and the buffer is writable for
        // the specified number of UTF-16 code units.
        let len = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                path.as_mut_ptr(),
                path.len() as u32,
                FILE_NAME_NORMALIZED,
            )
        } as usize;
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        if len < path.len() {
            return Ok(OsString::from_wide(&path[..len]).into());
        }
        // For a short buffer the returned size includes the terminator.
        path.resize(len, 0);
    }
}

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
use std::os::windows::{
    ffi::{OsStrExt, OsStringExt},
    fs::OpenOptionsExt,
    io::AsRawHandle,
};
use std::path::{Path, PathBuf};

use windows::core::{implement, Error, Ref, HRESULT, PCWSTR};
use windows::Win32::{
    Foundation::E_ABORT,
    System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED,
    },
    UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
        IShellItem, SHCreateItemFromParsingName, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE,
        FOF_NOERRORUI, FOF_NO_UI, FOF_SILENT, FOF_WANTNUKEWARNING, SIGDN_DESKTOPABSOLUTEPARSING,
        TSF_DELETE_RECYCLE_IF_POSSIBLE,
    },
};
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandleEx, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
    FILE_READ_ATTRIBUTES,
};

use crate::recycle::RecycleBin;

pub(crate) struct ShellRecycleBin {
    // COM initialization and all Shell interfaces belong to this apartment.
    _thread_bound: std::marker::PhantomData<std::rc::Rc<()>>,
}

impl ShellRecycleBin {
    pub(crate) fn new() -> Result<Self, String> {
        // SAFETY: no reserved argument. Drop balances both S_OK and S_FALSE on this thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(|error| format!("open Windows Recycle Bin: {error}"))?;
        Ok(Self {
            _thread_bound: std::marker::PhantomData,
        })
    }
}

impl Drop for ShellRecycleBin {
    fn drop(&mut self) {
        // SAFETY: new initialized COM on this same thread.
        unsafe { CoUninitialize() };
    }
}

pub(crate) struct RecycleEntry {
    name: Vec<u16>,
    identity: (u64, [u8; 16]),
}

impl RecycleBin for ShellRecycleBin {
    type Entry = RecycleEntry;

    fn recycle(&self, path: &Path) -> Result<RecycleEntry, String> {
        let result = || -> windows::core::Result<RecycleEntry> {
            let identity = file_identity(path)?;
            let source = shell_path(path)?;
            let sink = RecycleProgress::default();
            let outcome = sink.recycled.clone();
            let sink: IFileOperationProgressSink = sink.into();
            // SAFETY: the apartment is initialized and the Shell arguments live through the call.
            unsafe {
                let operation: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                operation
                    .SetOperationFlags(FOF_NO_UI | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE)?;
                operation.DeleteItem(&source, &sink)?;
                operation.PerformOperations()?;
                let name = outcome.take().ok_or_else(|| Error::from(E_ABORT))??;
                Ok(RecycleEntry { name, identity })
            }
        };
        result().map_err(|error| {
            format!(
                "Could not move {} to the Recycle Bin: {error}",
                path.display()
            )
        })
    }

    fn needs_restore(&self, path: &Path, entry: &RecycleEntry) -> Result<bool, String> {
        match file_identity(path) {
            Ok(identity) if identity == entry.identity => Ok(false),
            Ok(_) => Err(format!(
                "A different file already exists at {}.",
                path.display()
            )),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let parent = path.parent().expect("a validated clip has a parent");
                // Reject missing or replaced parent folders instead of restoring through a junction.
                if parent.canonicalize().ok().as_deref() != Some(parent) {
                    return Err(format!(
                        "The original folder is unavailable: {}",
                        parent.display()
                    ));
                }
                Ok(true)
            }
            Err(error) => Err(format!("Could not check {}: {error}", path.display())),
        }
    }

    fn restore(&self, path: &Path, entry: &RecycleEntry) -> Result<(), String> {
        if !self.needs_restore(path, entry)? {
            return Ok(());
        }
        let parent = path.parent().expect("a validated clip has a parent");
        let name = wide(path.file_name().expect("a validated clip has a name"));
        let restore = || -> windows::core::Result<()> {
            let destination = shell_path(parent)?;
            let sink: IFileOperationProgressSink = RecycleProgress {
                destination: Some(path.to_owned()),
                ..RecycleProgress::default()
            }
            .into();
            // SAFETY: both strings are NUL-terminated and all interfaces stay on this apartment.
            unsafe {
                let source: IShellItem =
                    SHCreateItemFromParsingName(PCWSTR(entry.name.as_ptr()), None)?;
                let operation: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                // Leave collision confirmation enabled so the Shell never silently replaces a file.
                operation.SetOperationFlags(FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE)?;
                operation.MoveItem(&source, &destination, PCWSTR(name.as_ptr()), &sink)?;
                operation.PerformOperations()?;
                if operation.GetAnyOperationsAborted()?.as_bool() {
                    return Err(Error::from(E_ABORT));
                }
            }
            Ok(())
        };
        restore().map_err(|error| {
            format!(
                "Could not restore {} from the Recycle Bin: {error}",
                path.display()
            )
        })?;
        if self.needs_restore(path, entry)? {
            return Err(format!("Windows did not restore {}.", path.display()));
        }
        Ok(())
    }
}

fn file_identity(path: &Path) -> io::Result<(u64, [u8; 16])> {
    let file = std::fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut identity = FILE_ID_INFO::default();
    // SAFETY: the open handle is live and the output is a correctly sized FILE_ID_INFO.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&mut identity as *mut FILE_ID_INFO).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((identity.VolumeSerialNumber, identity.FileId.Identifier))
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn shell_path(path: &Path) -> windows::core::Result<IShellItem> {
    let wide_path = wide(path.as_os_str());
    let prefix = wide(OsStr::new(r"\\?\"));
    let name = wide_path.strip_prefix(&prefix[..4]).unwrap_or(&wide_path);
    // SAFETY: the path is a NUL-terminated local, canonical path from the filesystem.
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }
}

type RecycleResult = std::rc::Rc<RefCell<Option<windows::core::Result<Vec<u16>>>>>;

#[derive(Default)]
#[implement(IFileOperationProgressSink)]
struct RecycleProgress {
    recycled: RecycleResult,
    destination: Option<PathBuf>,
}

type Item<'a> = Ref<'a, IShellItem>;
type ShellResult = windows::core::Result<()>;

#[allow(non_snake_case)] // COM callback names
impl IFileOperationProgressSink_Impl for RecycleProgress_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item<'_>) -> ShellResult {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return Err(Error::from(E_ABORT));
        }
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Item<'_>,
        result: HRESULT,
        recycled: Item<'_>,
    ) -> ShellResult {
        let result = result.ok().and_then(|()| {
            let item = recycled.as_ref().ok_or_else(|| Error::from(E_ABORT))?;
            // SAFETY: Shell-allocated, NUL-terminated string. Copy before freeing it.
            unsafe {
                let name = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?;
                let value = wide(&OsString::from_wide(name.as_wide()));
                CoTaskMemFree(Some(name.0.cast()));
                Ok(value)
            }
        });
        self.recycled.replace(Some(result));
        Ok(())
    }

    fn PreMoveItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> ShellResult {
        if self.destination.as_ref().is_some_and(|path| {
            !matches!(
                std::fs::symlink_metadata(path),
                Err(error) if error.kind() == ErrorKind::NotFound
            )
        }) {
            return Err(Error::from(E_ABORT));
        }
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: Item<'_>,
        _: &PCWSTR,
        result: HRESULT,
        _: Item<'_>,
    ) -> ShellResult {
        result.ok()
    }
    fn StartOperations(&self) -> ShellResult {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> ShellResult {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> ShellResult {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        _: HRESULT,
        _: Item<'_>,
    ) -> ShellResult {
        Ok(())
    }
    fn PreCopyItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> ShellResult {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: Item<'_>,
        _: &PCWSTR,
        _: HRESULT,
        _: Item<'_>,
    ) -> ShellResult {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Item<'_>, _: &PCWSTR) -> ShellResult {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Item<'_>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Item<'_>,
    ) -> ShellResult {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> ShellResult {
        Ok(())
    }
    fn ResetTimer(&self) -> ShellResult {
        Ok(())
    }
    fn PauseTimer(&self) -> ShellResult {
        Ok(())
    }
    fn ResumeTimer(&self) -> ShellResult {
        Ok(())
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires an enabled Windows Recycle Bin in an interactive session"]
fn shell_recycles_and_restores_the_exact_file() {
    let dir = clipline_test_utils::TestDir::new("clipline-recycle", "shell");
    let clip = dir.path().join("name with spaces.mp4");
    std::fs::write(&clip, b"first").unwrap();
    let clip = clip.canonicalize().unwrap();
    let bin = ShellRecycleBin::new().unwrap();
    let first = bin.recycle(&clip).unwrap();
    std::fs::write(&clip, b"second").unwrap();
    let second = bin.recycle(&clip).unwrap();

    bin.restore(&clip, &first).unwrap();
    bin.restore(&clip, &first).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), b"first");
    assert!(bin.restore(&clip, &second).is_err());
    std::fs::remove_file(&clip).unwrap();
    bin.restore(&clip, &second).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), b"second");
}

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
        IShellItem, SHCreateItemFromParsingName, COPYENGINE_E_RECYCLE_BIN_NOT_FOUND,
        COPYENGINE_E_RECYCLE_FORCE_NUKE, COPYENGINE_E_RECYCLE_PATH_TOO_LONG,
        COPYENGINE_E_RECYCLE_SIZE_TOO_BIG, FOFX_EARLYFAILURE, FOFX_NOCOPYHOOKS,
        FOFX_RECYCLEONDELETE, FOF_NO_UI, FOF_RENAMEONCOLLISION, SIGDN_DESKTOPABSOLUTEPARSING,
        TSF_DELETE_RECYCLE_IF_POSSIBLE,
    },
};
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx, MoveFileExW,
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES,
};

use crate::recycle::{RecycleBin, RecycleError, RecycleUnavailable};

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
    identity: FileIdentity,
    backup: Option<PathBuf>,
}

impl RecycleBin for ShellRecycleBin {
    type Entry = RecycleEntry;

    fn recycle(&self, path: &Path) -> Result<RecycleEntry, RecycleError> {
        guarded_recycle(path, || {
            let source = shell_path(path).map_err(recycle_error)?;
            let sink = RecycleProgress::default();
            let outcome = sink.recycled.clone();
            let sink: IFileOperationProgressSink = sink.into();
            let perform = || unsafe {
                // SAFETY: the apartment is initialized and the arguments live through the call.
                let operation: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                operation.SetOperationFlags(
                    FOF_NO_UI | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE | FOFX_NOCOPYHOOKS,
                )?;
                operation.DeleteItem(&source, &sink)?;
                operation.PerformOperations()
            };
            let performed = perform();
            match outcome.take() {
                Some(result) => result,
                None => {
                    performed.map_err(recycle_error)?;
                    Err(RecycleError::Unavailable(RecycleUnavailable::Declined))
                }
            }
        })
    }

    fn commit_recycle(&self, entry: &mut RecycleEntry) {
        if let Some(backup) = entry.backup.take() {
            remove_recycle_backup(&backup);
        }
    }

    fn rollback_recycle(&self, path: &Path, entry: &RecycleEntry) -> Result<(), String> {
        let restored = self.restore(path, entry);
        let Some(backup) = &entry.backup else {
            return restored;
        };
        recover_original(path, backup, entry.identity)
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
        let staging = parent.join(format!(".clipline-restore-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&staging).map_err(|error| format!("create restore folder: {error}"))?;
        let filename = path.file_name().expect("a validated clip has a name");
        let staged = staging.join(filename);
        let name = wide(filename);
        let move_from_bin = || -> windows::core::Result<()> {
            let destination = shell_path(&staging)?;
            let sink: IFileOperationProgressSink = RecycleProgress::default().into();
            // SAFETY: both strings are NUL-terminated and all interfaces stay on this apartment.
            unsafe {
                let source: IShellItem =
                    SHCreateItemFromParsingName(PCWSTR(entry.name.as_ptr()), None)?;
                let operation: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                operation.SetOperationFlags(
                    FOF_NO_UI | FOF_RENAMEONCOLLISION | FOFX_EARLYFAILURE | FOFX_NOCOPYHOOKS,
                )?;
                operation.MoveItem(&source, &destination, PCWSTR(name.as_ptr()), &sink)?;
                operation.PerformOperations()?;
                if operation.GetAnyOperationsAborted()?.as_bool() {
                    return Err(Error::from(E_ABORT));
                }
            }
            Ok(())
        };
        let moved = move_from_bin();
        let result = if file_identity(&staged).is_ok_and(|identity| identity == entry.identity) {
            move_file_without_replacing(&staged, path).map_err(|error| {
                format!(
                    "Could not move the restored file to its original name. The file is at {}. {error}",
                    staged.display()
                )
            })
        } else {
            Err(moved.err().map_or_else(
                || "Windows did not return the expected file from the Recycle Bin.".into(),
                |error| format!("Could not restore the file from the Recycle Bin. {error}"),
            ))
        };
        match std::fs::remove_dir(&staging) {
            Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => {
                result.map_err(|error| format!("{error} Restore folder {}.", staging.display()))
            }
            _ => result,
        }
    }
}

fn recycle_error(error: Error) -> RecycleError {
    use RecycleUnavailable::*;
    let reason = match error.code() {
        COPYENGINE_E_RECYCLE_SIZE_TOO_BIG => TooLarge,
        COPYENGINE_E_RECYCLE_BIN_NOT_FOUND | COPYENGINE_E_RECYCLE_FORCE_NUKE => DriveUnavailable,
        COPYENGINE_E_RECYCLE_PATH_TOO_LONG => PathTooLong,
        E_ABORT => Declined,
        _ => return RecycleError::Failed(error.to_string()),
    };
    RecycleError::Unavailable(reason)
}

fn guarded_recycle(
    path: &Path,
    operation: impl FnOnce() -> Result<Vec<u16>, RecycleError>,
) -> Result<RecycleEntry, RecycleError> {
    let identity = file_identity(path).map_err(|error| error.to_string())?;
    // A link protects the bytes if Shell declines recycling after accepting the
    // delete. Keep it until the whole clip and its sidecars have moved.
    let backup = path.with_file_name(format!(".clipline-recycle-{}.backup", uuid::Uuid::new_v4()));
    std::fs::hard_link(path, &backup).map_err(|error| {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED};
        match error.raw_os_error().map(|value| value as u32) {
            Some(ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED) => {
                RecycleError::Unavailable(RecycleUnavailable::UnsupportedFilesystem)
            }
            _ => RecycleError::Failed(format!(
                "Could not protect the file before recycling. {error}"
            )),
        }
    })?;
    if file_identity(&backup).ok() != Some(identity) || file_identity(path).ok() != Some(identity) {
        return Err(RecycleError::Failed(format!(
            "The file changed before recycling. A recovery link is at {}.",
            backup.display()
        )));
    }
    match operation() {
        Ok(name) => Ok(RecycleEntry {
            name,
            identity,
            backup: Some(backup),
        }),
        Err(error) => match recover_original(path, &backup, identity) {
            Ok(()) => Err(error),
            Err(restore) => Err(RecycleError::Failed(format!("{error}. {restore}"))),
        },
    }
}

fn recover_original(path: &Path, backup: &Path, identity: FileIdentity) -> Result<(), String> {
    match file_identity(path) {
        Ok(current) if current == identity => remove_recycle_backup(backup),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            move_file_without_replacing(backup, path).map_err(|error| {
                format!(
                    "Could not put the file back. Recover it from {}. {error}",
                    backup.display()
                )
            })?;
        }
        _ => {
            return Err(format!(
                "The original path is occupied or unavailable. Recover the file from {}.",
                backup.display()
            ))
        }
    }
    Ok(())
}

fn remove_recycle_backup(backup: &Path) {
    if let Err(error) = std::fs::remove_file(backup) {
        tracing::warn!(event = "recycle_backup_cleanup_failed", ?backup, %error);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileIdentity {
    Modern(u64, [u8; 16]),
    Legacy {
        volume: u32,
        index: u64,
        created: u64,
    },
}

pub(crate) fn file_identity(path: &Path) -> io::Result<FileIdentity> {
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
    if ok != 0 {
        return Ok(FileIdentity::Modern(
            identity.VolumeSerialNumber,
            identity.FileId.Identifier,
        ));
    }
    // Filesystems without 128-bit IDs can still identify a file for permanent
    // confirmation, even if they cannot create the hard link recycling needs.
    let mut legacy = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the same live handle and a correctly sized output struct.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut legacy) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = (u64::from(legacy.nFileIndexHigh) << 32) | u64::from(legacy.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::new(
            ErrorKind::Unsupported,
            "the drive returned no file identity",
        ));
    }
    let created = (u64::from(legacy.ftCreationTime.dwHighDateTime) << 32)
        | u64::from(legacy.ftCreationTime.dwLowDateTime);
    Ok(FileIdentity::Legacy {
        volume: legacy.dwVolumeSerialNumber,
        index,
        created,
    })
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

pub(crate) fn move_file_without_replacing(staged: &Path, original: &Path) -> io::Result<()> {
    let staged = wide(staged.as_os_str());
    let original = wide(original.as_os_str());
    // SAFETY: both UTF-16 paths are NUL-terminated. Zero flags require an
    // atomic same-volume move and reject a destination created after staging.
    let moved = unsafe { MoveFileExW(staged.as_ptr(), original.as_ptr(), 0) };
    if moved != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn shell_path(path: &Path) -> windows::core::Result<IShellItem> {
    let wide_path = wide(path.as_os_str());
    let prefix = wide(OsStr::new(r"\\?\"));
    let name = wide_path.strip_prefix(&prefix[..4]).unwrap_or(&wide_path);
    // SAFETY: the path is a NUL-terminated local, canonical path from the filesystem.
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }
}

type RecycleResult = std::rc::Rc<RefCell<Option<Result<Vec<u16>, RecycleError>>>>;

#[derive(Default)]
#[implement(IFileOperationProgressSink)]
struct RecycleProgress {
    recycled: RecycleResult,
}

type Item<'a> = Ref<'a, IShellItem>;
type ShellResult = windows::core::Result<()>;

#[allow(non_snake_case)] // COM callback names
impl IFileOperationProgressSink_Impl for RecycleProgress_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Item<'_>) -> ShellResult {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            self.recycled.replace(Some(Err(RecycleError::Unavailable(
                RecycleUnavailable::Declined,
            ))));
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
        if self.recycled.borrow().is_some() && recycled.as_ref().is_none() {
            return Ok(());
        }
        let result = result.ok().map_err(recycle_error).and_then(|()| {
            let item = recycled
                .as_ref()
                .ok_or(RecycleError::Unavailable(RecycleUnavailable::Declined))?;
            // SAFETY: Shell-allocated, NUL-terminated string. Copy before freeing it.
            unsafe {
                let name = item
                    .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)
                    .map_err(recycle_error)?;
                let value = wide(&OsString::from_wide(name.as_wide()));
                CoTaskMemFree(Some(name.0.cast()));
                Ok(value)
            }
        });
        self.recycled.replace(Some(result));
        Ok(())
    }

    fn PreMoveItem(&self, _: u32, _: Item<'_>, _: Item<'_>, _: &PCWSTR) -> ShellResult {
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
fn restore_install_keeps_a_file_created_after_staging() {
    let dir = clipline_test_utils::TestDir::new("clipline-recycle", "late-collision");
    let original = dir.path().join("clip.mp4");
    let staged = dir.path().join("staged.mp4");
    std::fs::write(&original, b"racing file").unwrap();
    std::fs::write(&staged, b"recycled file").unwrap();

    assert!(move_file_without_replacing(&staged, &original).is_err());
    assert_eq!(std::fs::read(&original).unwrap(), b"racing file");
    assert_eq!(std::fs::read(&staged).unwrap(), b"recycled file");
}

#[cfg(test)]
#[test]
fn recycle_fallback_returns_the_original_even_if_shell_removed_its_name() {
    let dir = clipline_test_utils::TestDir::new("clipline-recycle", "shell-declined");
    let clip = dir.path().join("clip.mp4");
    std::fs::write(&clip, b"video").unwrap();
    let original = file_identity(&clip).unwrap();

    let result = guarded_recycle(&clip, || {
        std::fs::remove_file(&clip).unwrap();
        Err(recycle_error(Error::from(
            COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
        )))
    });
    assert!(matches!(
        result,
        Err(RecycleError::Unavailable(RecycleUnavailable::TooLarge))
    ));
    assert_eq!(file_identity(&clip).unwrap(), original);
    assert_eq!(std::fs::read(&clip).unwrap(), b"video");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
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
    let mut first = bin.recycle(&clip).unwrap();
    bin.commit_recycle(&mut first);
    std::fs::write(&clip, b"second").unwrap();
    let mut second = bin.recycle(&clip).unwrap();
    bin.commit_recycle(&mut second);

    bin.restore(&clip, &first).unwrap();
    bin.restore(&clip, &first).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), b"first");
    assert!(bin.restore(&clip, &second).is_err());
    std::fs::remove_file(&clip).unwrap();
    bin.restore(&clip, &second).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), b"second");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

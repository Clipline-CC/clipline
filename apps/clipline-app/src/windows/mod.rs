//! Safe wrappers for the small Win32 surface owned by the application shell.

mod credential_store;
mod error_mode;
#[cfg(feature = "tauri-shell")]
pub(crate) mod encoder_alert;
pub(crate) mod priority;
pub(crate) mod league_combo;
pub(crate) mod recycle_bin;
pub(crate) mod registry;
#[cfg(feature = "tauri-shell")]
mod webview_memory;

use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) use credential_store::{
    targets_with_prefixes as credential_targets_with_prefixes, CredentialStore,
};
pub(crate) use error_mode::suppress_critical_error_dialogs;
#[cfg(feature = "tauri-shell")]
pub(crate) use webview_memory::{configure_webview_settings, set_memory_target, MemoryTarget};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_INVALID_PARAMETER, FILETIME, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetFileAttributesExW, GetFileExInfoStandard, GetFinalPathNameByHandleW,
    MoveFileExW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_FLAG_OPEN_REPARSE_POINT, WIN32_FILE_ATTRIBUTE_DATA,
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, VOLUME_NAME_DOS,
};
use windows_sys::Win32::System::Memory::{GetProcessHeap, HeapCompact, SetProcessWorkingSetSizeEx};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken, WaitForSingleObject, INFINITE,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const ELEVATED_AFTER_ARGUMENT: &str = "--clipline-elevated-after";
const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;
const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
const STATUS_SUCCESS: i32 = 0;
const STATUS_INFO_LENGTH_MISMATCH: i32 = -1073741820; // 0xC000_0004
const AUTOSTART_KEYS: [&str; 2] = [
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
];

#[link(name = "ntdll")]
extern "system" {
    fn NtQueryInformationProcess(
        process_handle: HANDLE,
        process_information_class: u32,
        process_information: *mut c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcessIdentity {
    process_id: u32,
    creation_time: u64,
}

pub(crate) struct OwnedHandle(pub(crate) HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct OwnedRegistryKey(HKEY);

impl Drop for OwnedRegistryKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

// Run and StartupApproved are shared by all installs. Only the executable
// currently registered to start at login owns either value.
fn owns_autostart(command: &str, executable: &Path) -> bool {
    let command = command.trim();
    let program = if let Some(quoted) = command.strip_prefix('"') {
        let Some((path, _)) = quoted.split_once('"') else { return false; };
        path
    } else {
        command.strip_suffix(" --autostart").unwrap_or(command)
    };
    executable.to_str().is_some_and(|path| program.eq_ignore_ascii_case(path))
}

#[test]
fn uninstall_leaves_other_installations_startup_entries_alone() {
    let shell = Path::new(r"C:\Programs\Clipline Electron\Clipline Electron.exe");
    assert!(owns_autostart(r#""c:\Programs\Clipline Electron\Clipline Electron.exe" --autostart"#, shell));
    assert!(!owns_autostart(r#""C:\Programs\Clipline\clipline-app.exe" --autostart"#, shell));
    assert!(!owns_autostart(r#""D:\Programs\Clipline Electron\Clipline Electron.exe" --autostart"#, shell));
    assert!(owns_autostart(r"C:\Clipline\clipline-app.exe --autostart", Path::new(r"C:\Clipline\clipline-app.exe")));
}

pub(crate) fn delete_autostart_value(value_name: &str) -> Result<(), String> {
    let Some(command) = registry::read_string(&format!(r"HKCU\{}", AUTOSTART_KEYS[0]), value_name) else {
        return Ok(());
    };
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(feature = "electron")]
    let executable = executable.ancestors().nth(4)
        .ok_or("missing Electron installation directory")?.join("Clipline Electron.exe");
    if !owns_autostart(&command, &executable) {
        return Ok(());
    }
    let value_name = wide_null_checked(OsStr::new(value_name), "autostart value")?;
    let mut first_error = None;
    for subkey in AUTOSTART_KEYS {
        if let Err(error) = delete_registry_value(subkey, &value_name) {
            first_error.get_or_insert(error);
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn delete_registry_value(subkey: &str, value_name: &[u16]) -> Result<(), String> {
    let subkey_w = wide_null_checked(OsStr::new(subkey), "registry subkey")?;
    let mut key = std::ptr::null_mut();
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut key,
        )
    };
    if opened == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    if opened != windows_sys::Win32::Foundation::ERROR_SUCCESS {
        return Err(format!(
            "open autostart registry key {subkey}: Windows error {opened}"
        ));
    }
    let key = OwnedRegistryKey(key);
    let deleted = unsafe { RegDeleteValueW(key.0, value_name.as_ptr()) };
    if deleted == windows_sys::Win32::Foundation::ERROR_SUCCESS
        || deleted == windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND
    {
        Ok(())
    } else {
        Err(format!(
            "delete autostart registry value in {subkey}: Windows error {deleted}"
        ))
    }
}

/// Borrowed pseudohandle; never wrap it in an OwnedHandle.
pub(crate) fn current_process_handle() -> HANDLE {
    // SAFETY: GetCurrentProcess takes no arguments and always returns a valid pseudohandle.
    unsafe { GetCurrentProcess() }
}

pub(crate) fn trim_current_process_memory() {
    // SAFETY: only use the process-owned heap if its handle is valid. Flags 0
    // leave heap serialization enabled.
    unsafe {
        let heap = GetProcessHeap();
        if !heap.is_null() {
            HeapCompact(heap, 0);
        }
    }
    trim_working_set(current_process_handle());
}

#[cfg(not(feature = "tauri-shell"))]
pub(crate) fn trim_shell_working_sets(processes: &[(u32, u64)]) {
    const UNIX_EPOCH_MS: u64 = 11_644_473_600_000;
    for &(pid, started_ms) in processes {
        // SAFETY: OpenProcess returns an owned handle or null. The GPU process
        // can exit during teardown; never trim a replacement with a reused PID.
        let process = OwnedHandle(unsafe {
            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | windows_sys::Win32::System::Threading::PROCESS_SET_QUOTA, 0, pid)
        });
        if process.0.is_null() {
            continue;
        }
        if let Ok(created) = process_creation_time_from_handle(pid, process.0) {
            if (created / 10_000).checked_sub(UNIX_EPOCH_MS) == Some(started_ms) {
                trim_working_set(process.0);
            }
        }
    }
}

fn trim_working_set(process: HANDLE) {
    // Return cold resident pages to Windows without discarding committed state.
    // SAFETY: the handle is live and both limits use the working-set trim sentinel.
    unsafe { SetProcessWorkingSetSizeEx(process, usize::MAX, usize::MAX, 0) };
}

pub fn current_process_is_elevated() -> Result<bool, String> {
    static ELEVATED: OnceLock<bool> = OnceLock::new();
    if let Some(&elevated) = ELEVATED.get() {
        return Ok(elevated);
    }
    let elevated = process_is_elevated(std::process::id())?;
    Ok(*ELEVATED.get_or_init(|| elevated))
}

pub fn process_is_elevated(process_id: u32) -> Result<bool, String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Err(last_error(format!("open process {process_id}")));
    }
    let process = OwnedHandle(process);

    let mut token = std::ptr::null_mut();
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) } == 0 {
        return Err(last_error(format!("open process token {process_id}")));
    }
    let token = OwnedHandle(token);

    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    if unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    } == 0
    {
        return Err(last_error(format!("query process elevation {process_id}")));
    }
    if returned < std::mem::size_of::<TOKEN_ELEVATION>() as u32 {
        return Err(format!(
            "query process elevation {process_id}: Windows returned {returned} bytes"
        ));
    }
    Ok(elevation.TokenIsElevated != 0)
}

pub fn process_instance_id(process_id: u32) -> Result<String, String> {
    let identity = query_process_identity(process_id)?;
    Ok(format!(
        "{}:{}",
        identity.process_id, identity.creation_time
    ))
}

/// Best-effort Win32 command line for `process_id`. `None` when the process
/// cannot be opened or the query is unavailable (protected processes, older OS).
pub fn process_command_line(process_id: u32) -> Option<String> {
    if process_id == 0 {
        return None;
    }
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return None;
    }
    let process = OwnedHandle(process);
    let mut needed = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    if needed == 0 {
        return None;
    }
    if status != STATUS_INFO_LENGTH_MISMATCH && status != STATUS_SUCCESS {
        return None;
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(std::mem::size_of::<u64>())];
    let mut returned = 0u32;
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            PROCESS_COMMAND_LINE_INFORMATION,
            buf.as_mut_ptr().cast(),
            needed,
            &mut returned,
        )
    };
    if status != STATUS_SUCCESS {
        return None;
    }
    let byte_count = returned.min(needed) as usize;
    if byte_count < std::mem::size_of::<UnicodeString>() {
        return None;
    }
    // SAFETY: a successful query initialized the header inside this buffer.
    let unicode = unsafe { buf.as_ptr().cast::<UnicodeString>().read_unaligned() };
    decode_process_command_line(&buf, byte_count, &unicode)
}

fn decode_process_command_line(
    buf: &[u64],
    byte_count: usize,
    unicode: &UnicodeString,
) -> Option<String> {
    let byte_len = unicode.length as usize;
    if unicode.buffer.is_null()
        || !unicode.buffer.is_aligned()
        || byte_len == 0
        || !byte_len.is_multiple_of(2)
    {
        return None;
    }
    let offset = unicode.buffer.addr().checked_sub(buf.as_ptr().addr())?;
    if offset.checked_add(byte_len)? > byte_count.min(std::mem::size_of_val(buf)) {
        return None;
    }
    // SAFETY: the checked range is inside the initialized allocation and
    // aligned for u16. Derive the slice pointer from the allocation itself.
    let slice = unsafe {
        std::slice::from_raw_parts(
            buf.as_ptr().cast::<u8>().add(offset).cast::<u16>(),
            byte_len / 2,
        )
    };
    Some(String::from_utf16_lossy(slice))
}

/// Launch this exact Clipline executable through the UAC `runas` verb. The
/// elevated child verifies and waits for this exact process instance before
/// starting Tauri, so it cannot overlap the existing single-instance owner.
#[cfg(feature = "tauri-shell")]
pub fn launch_elevated_after(parent_process_id: u32) -> Result<(), String> {
    let executable = std::env::current_exe()
        .map_err(|e| format!("locate Clipline executable for administrator restart: {e}"))?;
    let parent = query_process_identity(parent_process_id)?;
    launch_elevated_executable(&executable, parent)
}

#[cfg(feature = "tauri-shell")]
fn launch_elevated_executable(executable: &Path, parent: ProcessIdentity) -> Result<(), String> {
    let verb = wide_null_checked(OsStr::new("runas"), "shell operation")?;
    let executable = wide_null_checked(executable.as_os_str(), "Clipline executable")?;
    let parameters = elevation_restart_parameters(parent);
    let parameters = wide_null_checked(OsStr::new(&parameters), "restart parameters")?;
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            executable.as_ptr(),
            parameters.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        return Err(
            "Administrator restart was cancelled or denied; Clipline is still running normally."
                .into(),
        );
    }
    Ok(())
}

pub fn wait_for_elevation_parent_from_args() -> Result<(), String> {
    let Some(parent) = elevation_parent_from_args(std::env::args())? else {
        return Ok(());
    };
    wait_for_process_exit(parent)
}

fn elevation_parent_from_args<I>(args: I) -> Result<Option<ProcessIdentity>, String>
where
    I: IntoIterator,
    I::Item: AsRef<str>,
{
    let mut args = args.into_iter();
    while let Some(argument) = args.next() {
        if argument.as_ref() != ELEVATED_AFTER_ARGUMENT {
            continue;
        }
        let raw_process_id = args
            .next()
            .ok_or_else(|| format!("{ELEVATED_AFTER_ARGUMENT} requires a process id"))?;
        let process_id = raw_process_id
            .as_ref()
            .parse::<u32>()
            .map_err(|_| format!("invalid parent process id: {}", raw_process_id.as_ref()))?;
        let raw_creation_time = args
            .next()
            .ok_or_else(|| format!("{ELEVATED_AFTER_ARGUMENT} requires a creation timestamp"))?;
        let creation_time = raw_creation_time.as_ref().parse::<u64>().map_err(|_| {
            format!(
                "invalid parent process creation timestamp: {}",
                raw_creation_time.as_ref()
            )
        })?;
        return Ok(Some(ProcessIdentity {
            process_id,
            creation_time,
        }));
    }
    Ok(None)
}

fn wait_for_process_exit(parent: ProcessIdentity) -> Result<(), String> {
    let process = unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            parent.process_id,
        )
    };
    if process.is_null() {
        return parent_open_failure(parent.process_id, unsafe { GetLastError() });
    }
    let process = OwnedHandle(process);
    let actual = process_identity_from_handle(parent.process_id, process.0)?;
    if !process_identity_matches(parent, actual) {
        return Ok(());
    }
    let result = unsafe { WaitForSingleObject(process.0, INFINITE) };
    if result == u32::MAX {
        return Err(last_error(format!(
            "wait for Clipline process {}",
            parent.process_id
        )));
    }
    Ok(())
}

fn parent_open_failure(process_id: u32, error_code: u32) -> Result<(), String> {
    if error_code == ERROR_INVALID_PARAMETER {
        // The parent completed between ShellExecute returning and this child
        // reaching main, leaving no process to wait for.
        Ok(())
    } else {
        Err(format!(
            "open Clipline process {process_id} for handoff: Windows error {error_code}"
        ))
    }
}

#[cfg(any(feature = "tauri-shell", test))]
fn elevation_restart_parameters(parent: ProcessIdentity) -> String {
    format!(
        "{ELEVATED_AFTER_ARGUMENT} {} {}",
        parent.process_id, parent.creation_time
    )
}

fn query_process_identity(process_id: u32) -> Result<ProcessIdentity, String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
    if process.is_null() {
        return Err(last_error(format!("open process {process_id}")));
    }
    let process = OwnedHandle(process);
    process_identity_from_handle(process_id, process.0)
}

fn process_identity_from_handle(
    process_id: u32,
    process: HANDLE,
) -> Result<ProcessIdentity, String> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    if unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) } == 0 {
        return Err(last_error(format!(
            "query process creation time {process_id}"
        )));
    }
    Ok(ProcessIdentity {
        process_id,
        creation_time: (u64::from(creation.dwHighDateTime) << 32)
            | u64::from(creation.dwLowDateTime),
    })
}

pub(crate) fn process_creation_time_from_handle(pid: u32, handle: HANDLE) -> Result<u64, String> {
    process_identity_from_handle(pid, handle).map(|identity| identity.creation_time)
}

pub(crate) fn process_creation_time(pid: u32) -> Result<u64, String> {
    query_process_identity(pid).map(|identity| identity.creation_time)
}

/// Confirm that a nonzero PID is absent or its process has exited.
pub(crate) fn process_has_exited(pid: u32) -> bool {
    // SAFETY: OpenProcess takes a PID and returns an owned handle or null.
    let process = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if process.is_null() {
        // SAFETY: Read the calling thread's error from OpenProcess immediately.
        return (unsafe { GetLastError() }) == ERROR_INVALID_PARAMETER;
    }
    let process = OwnedHandle(process);
    // SAFETY: The live process handle has SYNCHRONIZE access for a zero-timeout wait.
    (unsafe { WaitForSingleObject(process.0, 0) }) == WAIT_OBJECT_0
}

fn process_identity_matches(expected: ProcessIdentity, actual: ProcessIdentity) -> bool {
    expected == actual
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlainFile {
    pub(crate) size: u64,
    pub(crate) modified: SystemTime,
    pub(crate) created: SystemTime,
}

/// Size and times of an ordinary file without opening it: antivirus filters
/// make every open and close expensive, and a Library scan asks about thousands
/// of files. `Ok(None)` means "ask the file system the usual way": a directory,
/// a link or other reparse point, or a path this call does not handle.
pub(crate) fn plain_file(path: &Path) -> std::io::Result<Option<PlainFile>> {
    // Longer paths need the verbatim form that `std::fs` applies.
    const MAX_SHORT_PATH: usize = 248;
    let wide = wide_null(path.as_os_str());
    if wide.len() > MAX_SHORT_PATH || wide[..wide.len() - 1].contains(&0) {
        return Ok(None);
    }
    let mut data = WIN32_FILE_ATTRIBUTE_DATA::default();
    // SAFETY: `wide` is null-terminated and `data` is the structure this
    // information level fills.
    let ok = unsafe {
        GetFileAttributesExW(wide.as_ptr(), GetFileExInfoStandard, (&raw mut data).cast())
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    if data.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Ok(None);
    }
    Ok(system_time(data.ftLastWriteTime)
        .zip(system_time(data.ftCreationTime))
        .map(|(modified, created)| PlainFile {
            size: u64::from(data.nFileSizeHigh) << 32 | u64::from(data.nFileSizeLow),
            modified,
            created,
        }))
}

/// Whether metadata from a directory listing describes an ordinary file.
pub(crate) fn is_plain_file(metadata: &std::fs::Metadata) -> bool {
    metadata.file_attributes() & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) == 0
}

fn system_time(time: FILETIME) -> Option<SystemTime> {
    const UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;
    let ticks = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    let since = ticks.checked_sub(UNIX_EPOCH_100NS)?;
    Some(UNIX_EPOCH + Duration::new(since / 10_000_000, (since % 10_000_000) as u32 * 100))
}

pub(crate) fn wide_null(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

fn wide_null_checked(value: &OsStr, label: &str) -> Result<Vec<u16>, String> {
    let mut wide: Vec<_> = value.encode_wide().collect();
    if wide.contains(&0) {
        return Err(format!("{label} contains an embedded null"));
    }
    wide.push(0);
    Ok(wide)
}

pub(crate) fn last_os_error(action: &str) -> String {
    format!("{action}: {}", std::io::Error::last_os_error())
}

pub(crate) fn open_with_shell(target: &OsStr, context: &str) -> Result<(), String> {
    let operation = wide_null_checked(OsStr::new("open"), "shell operation")?;
    let target = wide_null_checked(target, "shell target")?;
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    classify_shell_result(result as isize, context)
}

fn classify_shell_result(result: isize, context: &str) -> Result<(), String> {
    if result <= 32 {
        Err(format!("{context} failed with shell code {result}"))
    } else {
        Ok(())
    }
}

pub(crate) fn reserve_replay_space(file: &std::fs::File, len: u64) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        SetFileInformationByHandle, FileAllocationInfo, FILE_ALLOCATION_INFO,
    };
    let info = FILE_ALLOCATION_INFO {
        AllocationSize: len.try_into().map_err(|_| std::io::ErrorKind::InvalidInput)?,
    };
    // SAFETY: the fresh output handle is writable and the input structure
    // matches FileAllocationInfo. Allocation does not advance logical EOF.
    if unsafe {
        SetFileInformationByHandle(file.as_raw_handle(), FileAllocationInfo,
            (&info as *const FILE_ALLOCATION_INFO).cast(), size_of::<FILE_ALLOCATION_INFO>() as u32)
    } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn reclaimable_file_bytes(path: &Path) -> std::io::Result<u64> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandleEx, FileStandardInfo, FILE_STANDARD_INFO, FILE_READ_ATTRIBUTES,
    };
    let file = std::fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(path)?;
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the handle and the matching output buffer remain live for this call.
    if unsafe {
        GetFileInformationByHandleEx(file.as_raw_handle(), FileStandardInfo,
            (&mut info as *mut FILE_STANDARD_INFO).cast(), size_of::<FILE_STANDARD_INFO>() as u32)
    } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(if info.NumberOfLinks == 1 { info.AllocationSize.max(0) as u64 } else { 0 })
}

pub(crate) fn volume_cluster_bytes(path: &Path) -> std::io::Result<u64> {
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceW, GetVolumePathNameW};
    let path = wide_null(path.as_os_str());
    let mut root = vec![0u16; 32768];
    let (mut sectors, mut bytes, mut free, mut total) = (0, 0, 0, 0);
    // SAFETY: both paths are terminated wide strings and all outputs live through the calls.
    unsafe {
        if GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) == 0
            || GetDiskFreeSpaceW(root.as_ptr(), &mut sectors, &mut bytes, &mut free, &mut total) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    let cluster = u64::from(sectors) * u64::from(bytes);
    if cluster == 0 {
        return Err(std::io::Error::other("invalid allocation unit on replay drive"));
    }
    Ok(cluster)
}

pub(crate) fn available_space_bytes(path: &Path, context: &str) -> Result<u64, String> {
    let path = if path.as_os_str().is_empty() {
        OsStr::new(".")
    } else {
        path.as_os_str()
    };
    let wide = wide_null(path);
    let mut available = 0_u64;
    let result = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        return Err(last_os_error(context));
    }
    Ok(available)
}

pub(crate) fn replace_file(from: &Path, to: &Path) -> std::io::Result<()> {
    let from = wide_null(from.as_os_str());
    let to = wide_null(to.as_os_str());
    let result = unsafe {
        MoveFileExW(
            from.as_ptr(),
            to.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Open a file without following a leaf symlink/reparse point. Callers should
/// inspect the opened handle's metadata (`is_link_or_reparse_point`) and
/// `final_path_from_handle` before trusting the bytes.
pub(crate) fn open_file_no_reparse(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Query the kernel's final resolved DOS path for an already-opened file handle.
pub(crate) fn final_path_from_handle(file: &std::fs::File) -> std::io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;

    let handle = file.as_raw_handle() as HANDLE;
    // First call with empty buffer returns required UTF-16 length including NUL.
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, VOLUME_NAME_DOS) };
    if needed == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buf = vec![0u16; needed as usize];
    let written = unsafe {
        GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), needed, VOLUME_NAME_DOS)
    };
    if written == 0 || written >= needed {
        return Err(std::io::Error::last_os_error());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &buf[..written as usize],
    )))
}

/// Expand any 8.3 short names in an existing path. Windows substitutes only
/// directory-entry names, never a link's target, so the result names the
/// same components as the input (a junction stays under its own name).
pub(crate) fn long_path_name(path: &Path) -> std::io::Result<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::GetLongPathNameW;
    let path = extended_length_path(path)?;
    // SAFETY: `path_name_with` hands valid NUL-terminated input and an output
    // buffer of the stated length.
    path_name_with(&path, |input, output, len| unsafe { GetLongPathNameW(input, output, len) })
}

/// Rewrite an absolute path in `\\?\` form so Win32 calls accept it past
/// `MAX_PATH` without the long-path opt-in. That form skips normalization, so
/// the path is rebuilt from its components with `\` separators; `..` is
/// refused rather than passed through literally.
fn extended_length_path(path: &Path) -> std::io::Result<PathBuf> {
    use std::path::{Component, Prefix};

    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "Choose an absolute path");
    let mut parts = path.components();
    let mut out = std::ffi::OsString::new();
    match parts.next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::Disk(drive) => out.push(format!(r"\\?\{}:", drive as char)),
            Prefix::UNC(server, share) => {
                out.push(r"\\?\UNC\");
                out.push(server);
                out.push(r"\");
                out.push(share);
            }
            Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(..) => out.push(prefix.as_os_str()),
            _ => return Err(invalid()),
        },
        _ => return Err(invalid()),
    }
    if parts.next() != Some(Component::RootDir) {
        return Err(invalid());
    }
    let mut named = false;
    for part in parts {
        match part {
            Component::Normal(name) => {
                out.push(r"\");
                out.push(name);
                named = true;
            }
            Component::CurDir => {}
            _ => return Err(invalid()),
        }
    }
    if !named {
        out.push(r"\");
    }
    Ok(PathBuf::from(out))
}

/// The 8.3 short form of an existing path (unchanged on volumes without short
/// names). Tests use it to build aliased paths.
#[cfg(test)]
pub(crate) fn short_path_name(path: &Path) -> std::io::Result<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    // SAFETY: as in `long_path_name`.
    path_name_with(path, |input, output, len| unsafe { GetShortPathNameW(input, output, len) })
}

/// Drive a `Get{Long,Short}PathNameW`-shaped call: it returns the written
/// length without the NUL, or the needed length with it when the buffer is
/// too small, or 0 on failure.
fn path_name_with(
    path: &Path,
    call: impl Fn(*const u16, *mut u16, u32) -> u32,
) -> std::io::Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;

    let input: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut buf = vec![0u16; 260];
    loop {
        let len = call(input.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) as usize;
        if len == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if len < buf.len() {
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len])));
        }
        buf.resize(len, 0);
    }
}

fn last_error(context: String) -> String {
    let code = unsafe { GetLastError() };
    format!("{context}: Windows error {code}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_file_agrees_with_std_and_defers_everything_unusual() {
        let dir = clipline_test_utils::TestDir::new("clipline-windows", "plain-file");
        let file = dir.path().join("clip.mp4");
        std::fs::write(&file, b"12345").unwrap();
        let std = std::fs::metadata(&file).unwrap();
        let plain = plain_file(&file).unwrap().unwrap();
        assert_eq!(plain.size, 5);
        assert_eq!(plain.modified, std.modified().unwrap());
        assert_eq!(plain.created, std.created().unwrap());

        assert_eq!(plain_file(dir.path()).unwrap(), None, "directory");
        let missing = plain_file(&dir.path().join("missing.mp4")).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
        // A path past MAX_PATH exists as far as std knows; never call it missing.
        let long = dir.path().join("d".repeat(120)).join("e".repeat(120));
        std::fs::create_dir_all(&long).unwrap();
        std::fs::write(long.join("clip.mp4"), b"1").unwrap();
        assert_eq!(plain_file(&long.join("clip.mp4")).unwrap(), None);
    }

    #[test]
    fn long_path_name_expands_a_short_name_alias() {
        let program_files = Path::new(r"C:\Program Files");
        if !program_files.is_dir() {
            return;
        }
        let short = short_path_name(program_files).unwrap();
        if short == program_files {
            eprintln!("skipping: Program Files has no 8.3 short name here");
            return;
        }
        assert_eq!(
            long_path_name(&short).unwrap(),
            Path::new(r"\\?\C:\Program Files")
        );
    }

    #[test]
    fn extended_length_paths_are_rebuilt_from_components() {
        let cases = [
            (r"C:\Games\log.txt", r"\\?\C:\Games\log.txt"),
            ("C:/Games/./sub/log.txt", r"\\?\C:\Games\sub\log.txt"),
            (r"C:\", r"\\?\C:\"),
            (r"\\server\share\logs\a.log", r"\\?\UNC\server\share\logs\a.log"),
            (r"\\server\share", r"\\?\UNC\server\share\"),
            (r"\\?\D:\x\y.log", r"\\?\D:\x\y.log"),
            (r"\\?\UNC\server\share\z", r"\\?\UNC\server\share\z"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                extended_length_path(Path::new(input)).unwrap(),
                Path::new(expected),
                "{input}"
            );
        }
        for rejected in [r"Games\log.txt", r"C:Games", r"\Games", r"C:\Games\..\x", r"\\.\pipe\x"] {
            assert!(extended_length_path(Path::new(rejected)).is_err(), "{rejected}");
        }
    }

    #[test]
    fn bh10_file_copy_replaces_text_in_private_window_station() {
        use crate::library::{copy_file_to_clipboard, copy_text_to_clipboard_native};
        use std::ptr;
        use windows_sys::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};

        const CHILD: &str = "CLIPLINE_TEST_PRIVATE_CLIPBOARD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "windows::tests::bh10_file_copy_replaces_text_in_private_window_station", "--nocapture"])
                .env(CHILD, "1")
                .status().unwrap();
            assert!(
                status.success(),
                "isolated native clipboard regression failed"
            );
            return;
        }

        // Keep process-wide station changes in a child. No clipboard API runs
        // until both its private station and desktop have been selected.
        // These test-only declarations avoid adding a windows-sys feature.
        #[link(name = "user32")]
        unsafe extern "system" {
            fn CreateWindowStationW(
                name: *const u16,
                flags: u32,
                access: u32,
                attributes: *const windows_sys::Win32::Security::SECURITY_ATTRIBUTES,
            ) -> HANDLE;
            fn SetProcessWindowStation(station: HANDLE) -> i32;
            fn GetProcessWindowStation() -> HANDLE;
            fn GetUserObjectInformationW(
                object: HANDLE,
                index: i32,
                info: *mut std::ffi::c_void,
                length: u32,
                needed: *mut u32,
            ) -> i32;
            fn CreateDesktopW(
                name: *const u16,
                device: *const u16,
                mode: *const windows_sys::Win32::Graphics::Gdi::DEVMODEW,
                flags: u32,
                access: u32,
                attributes: *const windows_sys::Win32::Security::SECURITY_ATTRIBUTES,
            ) -> HANDLE;
            fn SetThreadDesktop(desktop: HANDLE) -> i32;
        }
        use windows_sys::Win32::System::DataExchange::IsClipboardFormatAvailable;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_POPUP,
        };

        unsafe {
            // Windows supplies a noninteractive service station without elevation.
            // Verify its name before selecting it or calling any clipboard API.
            let created = CreateWindowStationW(ptr::null(), 0, 0x037f, ptr::null());
            let (station, select_station) = if created.is_null() {
                // A non-admin service (e.g. a self-hosted CI runner) already runs
                // in its logon session's noninteractive station, so creating it
                // again is denied. Reuse it; the name check below still refuses
                // anything but a service station.
                let error = std::io::Error::last_os_error();
                assert_eq!(
                    error.raw_os_error(),
                    Some(5),
                    "create private window station: {error}"
                );
                (GetProcessWindowStation(), false)
            } else {
                (created, true)
            };
            assert!(!station.is_null(), "{}", last_os_error("get window station"));
            let mut station_name = [0_u16; 256];
            assert_ne!(
                GetUserObjectInformationW(
                    station,
                    2,
                    station_name.as_mut_ptr().cast(),
                    std::mem::size_of_val(&station_name) as u32,
                    ptr::null_mut()
                ),
                0
            );
            let station_name = String::from_utf16_lossy(&station_name);
            assert!(
                station_name.starts_with("Service-"),
                "refusing interactive clipboard: {station_name}"
            );
            if select_station {
                assert_ne!(
                    SetProcessWindowStation(station),
                    0,
                    "{}",
                    last_os_error("select private window station")
                );
            }
            let desktop_name = crate::windows::wide_null(std::ffi::OsStr::new(&format!(
                "CliplineClipboardTest-{}",
                std::process::id()
            )));
            let desktop = CreateDesktopW(
                desktop_name.as_ptr(),
                ptr::null(),
                ptr::null(),
                0,
                0x0083,
                ptr::null(),
            );
            assert!(
                !desktop.is_null(),
                "{}",
                last_os_error("create private desktop")
            );
            assert_ne!(
                SetThreadDesktop(desktop),
                0,
                "{}",
                last_os_error("select private desktop")
            );
            let owner = CreateWindowExW(
                0,
                windows_sys::core::w!("STATIC"),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            );
            assert!(
                !owner.is_null(),
                "{}",
                last_os_error("create private clipboard owner")
            );
            copy_text_to_clipboard_native("old share link", owner).unwrap();
            assert_ne!(IsClipboardFormatAvailable(CF_UNICODETEXT as u32), 0);
            copy_file_to_clipboard(Path::new(r"C:\private-test.mp4"), owner).unwrap();
            assert_ne!(IsClipboardFormatAvailable(CF_HDROP as u32), 0);
            assert_eq!(
                IsClipboardFormatAvailable(CF_UNICODETEXT as u32),
                0,
                "file copy retained obsolete text"
            );
            DestroyWindow(owner);
        }
        // Exiting the child releases its station and desktop handles.
    }

    #[test]
    fn elevated_restart_argument_round_trips_parent_process_instance() {
        let parent = ProcessIdentity {
            process_id: 4242,
            creation_time: 987_654_321,
        };
        let parameters = elevation_restart_parameters(parent);
        let args = ["clipline-app.exe", parameters.as_str()]
            .into_iter()
            .flat_map(str::split_whitespace);

        assert_eq!(elevation_parent_from_args(args).unwrap(), Some(parent));
    }

    #[test]
    fn recycled_parent_pid_does_not_match_original_process_instance() {
        let original = ProcessIdentity {
            process_id: 4242,
            creation_time: 100,
        };
        let recycled = ProcessIdentity {
            process_id: 4242,
            creation_time: 200,
        };

        assert!(!process_identity_matches(original, recycled));
    }

    #[test]
    fn ordinary_launch_has_no_elevation_parent() {
        assert_eq!(
            elevation_parent_from_args(["clipline-app.exe", "--autostart"]).unwrap(),
            None
        );
    }

    #[test]
    fn parent_open_failure_only_ignores_a_gone_process() {
        assert!(parent_open_failure(
            4242,
            windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER
        )
        .is_ok());
        assert!(
            parent_open_failure(4242, windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED).is_err()
        );
    }

    #[test]
    fn current_process_elevation_is_queryable() {
        current_process_is_elevated().expect("query this test process token");
    }

    #[test]
    fn current_process_instance_is_queryable() {
        let identity = query_process_identity(std::process::id())
            .expect("query this test process creation time");
        assert_eq!(identity.process_id, std::process::id());
        assert_ne!(identity.creation_time, 0);
    }

    #[test]
    fn command_line_rejects_misaligned_utf16_from_nt_query() {
        let words = [0u64; 8];
        let mut text = UnicodeString {
            length: 2,
            maximum_length: 2,
            buffer: words.as_ptr().cast::<u8>().wrapping_add(1).cast(),
        };
        assert_eq!(decode_process_command_line(&words, 64, &text), None);
        text.buffer = words.as_ptr().cast();
        assert_eq!(
            decode_process_command_line(&words, 64, &text).as_deref(),
            Some("\0")
        );
    }

    #[test]
    fn current_process_command_line_is_queryable() {
        let command_line = process_command_line(std::process::id())
            .expect("query this test process command line");
        assert!(
            command_line.to_ascii_lowercase().contains("clipline")
                || command_line.to_ascii_lowercase().contains("deps"),
            "command line should name the test binary: {command_line}"
        );
        assert!(process_command_line(0).is_none());
    }

    #[test]
    fn wide_strings_are_null_terminated_and_checked_inputs_reject_interior_nulls() {
        assert_eq!(
            wide_null(OsStr::new("Clipline")),
            [67, 108, 105, 112, 108, 105, 110, 101, 0]
        );
        assert!(wide_null_checked(OsStr::new("bad\0target"), "target").is_err());
    }

    #[test]
    fn shell_result_codes_follow_the_win32_success_boundary() {
        assert!(classify_shell_result(33, "open target").is_ok());
        assert_eq!(
            classify_shell_result(32, "open target").unwrap_err(),
            "open target failed with shell code 32"
        );
    }
}

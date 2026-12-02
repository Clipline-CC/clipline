//! Safe Windows Job Object and worker-process wrappers.
//!
//! All `unsafe` Win32 calls for `clipline-plugin-host` live in this module.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, SetHandleInformation, FALSE, FILETIME, HANDLE, HANDLE_FLAG_INHERIT,
    INVALID_HANDLE_VALUE, STILL_ACTIVE, TRUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Diagnostics::Debug::{
    SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicUIRestrictions,
    JobObjectCpuRateControlInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetActiveProcessorCount, GetExitCodeProcess,
    GetProcessId, GetProcessTimes, InitializeProcThreadAttributeList, OpenProcess, ResumeThread,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject, ALL_PROCESSOR_GROUPS,
    BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES, STARTUPINFOEXW,
};

use crate::cpu_rate_for_logical_cores;

pub const WORKER_UI_RESTRICTIONS: u32 = JOB_OBJECT_UILIMIT_DESKTOP
    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
    | JOB_OBJECT_UILIMIT_EXITWINDOWS
    | JOB_OBJECT_UILIMIT_GLOBALATOMS
    | JOB_OBJECT_UILIMIT_HANDLES
    | JOB_OBJECT_UILIMIT_READCLIPBOARD
    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD;

/// Suppress Windows Error Reporting / critical-error modal dialogs in the
/// worker process so a crash terminates cleanly without spawning WerFault UI.
pub fn suppress_worker_error_dialogs() {
    // SAFETY: `SetErrorMode` is a process-wide Win32 call taking a bitmask.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
    }
}

/// Query total active logical processors across all Windows processor groups.
pub fn active_logical_core_count() -> u32 {
    // SAFETY: `ALL_PROCESSOR_GROUPS` is a valid constant group selector.
    let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    count.max(1)
}

/// Return the Windows PID for a valid process handle.
pub fn process_id_from_handle(proc_handle: BorrowedHandle<'_>) -> u32 {
    // SAFETY: `BorrowedHandle` guarantees `proc_handle` is open for this call.
    unsafe { GetProcessId(proc_handle.as_raw_handle() as HANDLE) }
}

/// Return `true` if a Windows process with `pid` is still active (`STILL_ACTIVE`).
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` is read-only.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return false;
    }
    let mut code = 0u32;
    // SAFETY: `handle` is valid and closed immediately below.
    let ok = unsafe { GetExitCodeProcess(handle, &raw mut code) };
    unsafe {
        CloseHandle(handle);
    }
    ok != 0 && code == STILL_ACTIVE as u32
}

#[derive(Debug, Clone, Copy)]
pub struct JobConfig {
    pub memory_limit_bytes: usize,
    pub cpu_rate_units: u32,
    pub enforce_ui_restrictions: bool,
}

impl Default for JobConfig {
    fn default() -> Self {
        Self {
            memory_limit_bytes: 128 * 1024 * 1024,
            cpu_rate_units: cpu_rate_for_logical_cores(active_logical_core_count()),
            enforce_ui_restrictions: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobCpuRateStatus {
    pub control_flags: u32,
    pub cpu_rate: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobExtendedLimitStatus {
    pub limit_flags: u32,
    pub active_process_limit: u32,
    pub process_memory_limit: usize,
}

/// Bitmask of the four required extended Job limits enforced on every worker.
pub const REQUIRED_EXTENDED_LIMIT_FLAGS: u32 = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
    | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
    | JOB_OBJECT_LIMIT_PROCESS_MEMORY;

/// Bitmask of the required Job CPU hard-cap flags.
pub const REQUIRED_CPU_RATE_FLAGS: u32 =
    JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP;

pub struct PluginJob {
    handle: HANDLE,
}

// SAFETY: Windows Job Object handles are kernel objects safe to send across threads.
unsafe impl Send for PluginJob {}

impl PluginJob {
    pub fn create(config: JobConfig) -> io::Result<Self> {
        // SAFETY: Creating an anonymous Job Object with default security attributes.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let job = Self { handle };

        let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        ext.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
            | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
            | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
            | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        ext.BasicLimitInformation.ActiveProcessLimit = 1;
        ext.ProcessMemoryLimit = config.memory_limit_bytes;

        // SAFETY: `ext` is fully initialized with exact struct size.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectExtendedLimitInformation,
                (&raw const ext).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let cpu_info = JOBOBJECT_CPU_RATE_CONTROL_INFORMATION {
            ControlFlags: JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
            Anonymous: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0 {
                CpuRate: config.cpu_rate_units.clamp(1, 10_000),
            },
        };
        // SAFETY: `cpu_info` is fully initialized with exact struct size.
        let ok = unsafe {
            SetInformationJobObject(
                job.handle,
                JobObjectCpuRateControlInformation,
                (&raw const cpu_info).cast(),
                size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        if config.enforce_ui_restrictions {
            let ui_info = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: WORKER_UI_RESTRICTIONS,
            };
            // SAFETY: `ui_info` is fully initialized with exact struct size.
            let ok = unsafe {
                SetInformationJobObject(
                    job.handle,
                    JobObjectBasicUIRestrictions,
                    (&raw const ui_info).cast(),
                    size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
        }

        Ok(job)
    }

    pub fn assign_process_handle(&self, proc_handle: BorrowedHandle<'_>) -> io::Result<()> {
        // SAFETY: `self.handle` is our owned Job handle; `BorrowedHandle` guarantees
        // `proc_handle` is open for this call.
        let ok =
            unsafe { AssignProcessToJobObject(self.handle, proc_handle.as_raw_handle() as HANDLE) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn query_cpu_rate(&self) -> io::Result<JobCpuRateStatus> {
        let mut info: JOBOBJECT_CPU_RATE_CONTROL_INFORMATION = unsafe { zeroed() };
        let mut returned = 0u32;
        // SAFETY: `info` is valid output storage matching `JobObjectCpuRateControlInformation`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectCpuRateControlInformation,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_CPU_RATE_CONTROL_INFORMATION>() as u32,
                &raw mut returned,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let cpu_rate = unsafe { info.Anonymous.CpuRate };
        Ok(JobCpuRateStatus {
            control_flags: info.ControlFlags,
            cpu_rate,
        })
    }

    pub fn query_ui_restrictions(&self) -> io::Result<u32> {
        let mut info: JOBOBJECT_BASIC_UI_RESTRICTIONS = unsafe { zeroed() };
        let mut returned = 0u32;
        // SAFETY: `info` is valid output storage matching `JobObjectBasicUIRestrictions`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectBasicUIRestrictions,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                &raw mut returned,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(info.UIRestrictionsClass)
    }

    pub fn query_extended_limits(&self) -> io::Result<JobExtendedLimitStatus> {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        let mut returned = 0u32;
        // SAFETY: `info` is valid output storage matching `JobObjectExtendedLimitInformation`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.handle,
                JobObjectExtendedLimitInformation,
                (&raw mut info).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                &raw mut returned,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(JobExtendedLimitStatus {
            limit_flags: info.BasicLimitInformation.LimitFlags,
            active_process_limit: info.BasicLimitInformation.ActiveProcessLimit,
            process_memory_limit: info.ProcessMemoryLimit,
        })
    }

    /// Spawn a suspended probe process (`cmd.exe /c exit 0`) and attempt to
    /// assign it to `self` to verify `ActiveProcessLimit = 1` blocks any second
    /// process from entering the Job. Always terminates and cleans up the probe.
    pub fn probe_second_process_assignment_blocked(&self) -> io::Result<bool> {
        let mut cmd_w: Vec<u16> = "cmd.exe /c exit 0"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut si: STARTUPINFOEXW = unsafe { zeroed() };
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
        // SAFETY: Valid UTF-16 command buffer and output `PROCESS_INFORMATION`.
        let ok = unsafe {
            CreateProcessW(
                std::ptr::null(),
                cmd_w.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                FALSE,
                CREATE_NO_WINDOW | CREATE_SUSPENDED,
                std::ptr::null(),
                std::ptr::null(),
                &raw const si.StartupInfo,
                &raw mut pi,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Owned handles from `CreateProcessW`.
        let proc_owned = unsafe { OwnedHandle::from_raw_handle(pi.hProcess.cast()) };
        let _thread_owned = unsafe { OwnedHandle::from_raw_handle(pi.hThread.cast()) };

        let assign_res = self.assign_process_handle(proc_owned.as_handle());
        // SAFETY: Always kill suspended probe before returning.
        unsafe {
            TerminateProcess(proc_owned.as_raw_handle() as HANDLE, 1);
            WaitForSingleObject(proc_owned.as_raw_handle() as HANDLE, 5000);
        }
        Ok(assign_res.is_err())
    }

    pub fn terminate(&self, exit_code: u32) -> io::Result<()> {
        // SAFETY: `self.handle` is a valid Job Object handle.
        let ok = unsafe { TerminateJobObject(self.handle, exit_code) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl Drop for PluginJob {
    fn drop(&mut self) {
        if !self.handle.is_null() && self.handle != INVALID_HANDLE_VALUE {
            // SAFETY: Owned Job Object handle closed once on drop.
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// An isolated Windows child process spawned suspended, assigned to its
/// `PluginJob` with stdio-only handle inheritance (`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`),
/// and resumed only after all Job restrictions are active.
pub struct IsolatedChild {
    process: OwnedHandle,
    pid: u32,
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
}

impl IsolatedChild {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn working_set_bytes(&self) -> io::Result<usize> {
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let proc_handle = self.process.as_raw_handle() as HANDLE;
        // SAFETY: `proc_handle` is valid and `counters.cb` matches the struct size.
        let ok = unsafe { GetProcessMemoryInfo(proc_handle, &raw mut counters, counters.cb) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(counters.WorkingSetSize)
    }

    /// Total kernel + user CPU time consumed by this child process so far.
    pub fn query_cpu_time(&self) -> io::Result<Duration> {
        let mut creation: FILETIME = unsafe { zeroed() };
        let mut exit: FILETIME = unsafe { zeroed() };
        let mut kernel: FILETIME = unsafe { zeroed() };
        let mut user: FILETIME = unsafe { zeroed() };
        let proc_handle = self.process.as_raw_handle() as HANDLE;
        // SAFETY: `proc_handle` is valid and all four FILETIME pointers are valid writable memory.
        let ok = unsafe {
            GetProcessTimes(
                proc_handle,
                &raw mut creation,
                &raw mut exit,
                &raw mut kernel,
                &raw mut user,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let ticks = filetime_to_u64(kernel).saturating_add(filetime_to_u64(user));
        // FILETIME is in 100-nanosecond intervals.
        Ok(Duration::from_nanos(ticks.saturating_mul(100)))
    }

    pub fn wait_timeout(&self, timeout: Duration) -> io::Result<Option<u32>> {
        let ms = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
        let proc_handle = self.process.as_raw_handle() as HANDLE;
        // SAFETY: `proc_handle` is valid.
        let wait = unsafe { WaitForSingleObject(proc_handle, ms) };
        if wait == WAIT_TIMEOUT {
            return Ok(None);
        }
        if wait != WAIT_OBJECT_0 {
            return Err(io::Error::last_os_error());
        }
        let mut code = 0u32;
        // SAFETY: `proc_handle` is valid and exited.
        let ok = unsafe { GetExitCodeProcess(proc_handle, &raw mut code) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(code))
    }

    pub fn is_alive(&self) -> bool {
        let proc_handle = self.process.as_raw_handle() as HANDLE;
        let mut code = 0u32;
        // SAFETY: `proc_handle` is valid.
        let ok = unsafe { GetExitCodeProcess(proc_handle, &raw mut code) };
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

fn create_pipe_pair(child_is_read_end: bool) -> io::Result<(File, OwnedHandle)> {
    let mut read_h: HANDLE = std::ptr::null_mut();
    let mut write_h: HANDLE = std::ptr::null_mut();
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: FALSE,
    };
    // SAFETY: `CreatePipe` writes two valid handles on success.
    let ok = unsafe { CreatePipe(&raw mut read_h, &raw mut write_h, &raw const sa, 0) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: Immediately wrap both raw handles in `OwnedHandle` so errors never leak.
    let read_owned = unsafe { OwnedHandle::from_raw_handle(read_h.cast()) };
    let write_owned = unsafe { OwnedHandle::from_raw_handle(write_h.cast()) };

    let (parent_owned, child_owned) = if child_is_read_end {
        (write_owned, read_owned)
    } else {
        (read_owned, write_owned)
    };

    // Mark ONLY the child end inheritable; parent end stays non-inheritable.
    // SAFETY: `child_owned` is a valid open pipe handle.
    let ok = unsafe {
        SetHandleInformation(
            child_owned.as_raw_handle() as HANDLE,
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok((File::from(parent_owned), child_owned))
}

struct ProcThreadAttrList {
    buf: Vec<u64>,
    initialized: bool,
}

impl ProcThreadAttrList {
    fn new(handles: &[HANDLE]) -> io::Result<Self> {
        let mut byte_len: usize = 0;
        // SAFETY: First call queries required attribute-list byte size.
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &raw mut byte_len);
        }
        if byte_len == 0 {
            return Err(io::Error::last_os_error());
        }
        let words = byte_len.div_ceil(size_of::<u64>());
        let mut list = Self {
            buf: vec![0u64; words],
            initialized: false,
        };
        // SAFETY: `buf` is 8-byte aligned and at least `byte_len` bytes long.
        let ok = unsafe {
            InitializeProcThreadAttributeList(list.buf.as_mut_ptr().cast(), 1, 0, &raw mut byte_len)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        list.initialized = true;

        // SAFETY: `handles` slice stays alive across `CreateProcessW` in the caller.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list.buf.as_mut_ptr().cast(),
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(handles),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buf.as_mut_ptr().cast()
    }
}

impl Drop for ProcThreadAttrList {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: Matches a successful `InitializeProcThreadAttributeList`.
            unsafe {
                DeleteProcThreadAttributeList(self.buf.as_mut_ptr().cast());
            }
        }
    }
}

fn wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Spawn `worker_exe` suspended, with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`
/// restricted strictly to its three stdio pipes, assign it to a hardened
/// `PluginJob` (memory limit, `ActiveProcessLimit = 1`, `KILL_ON_JOB_CLOSE`,
/// `DIE_ON_UNHANDLED_EXCEPTION`, CPU hard cap, UI restrictions), and resume it
/// **only** if Job assignment succeeds.
pub fn spawn_isolated_worker(
    worker_exe: &Path,
    config: JobConfig,
) -> io::Result<(PluginJob, IsolatedChild)> {
    spawn_isolated_worker_with_hook(worker_exe, config, |job, proc_handle| {
        job.assign_process_handle(proc_handle)
    })
}

/// Same as [`spawn_isolated_worker`], with an injectable Job-assignment hook so
/// tests can exercise fail-closed cleanup when an incompatible outer Job
/// rejects assignment.
pub fn spawn_isolated_worker_with_hook<F>(
    worker_exe: &Path,
    config: JobConfig,
    assign_fn: F,
) -> io::Result<(PluginJob, IsolatedChild)>
where
    F: FnOnce(&PluginJob, BorrowedHandle<'_>) -> io::Result<()>,
{
    let job = PluginJob::create(config)?;
    let (parent_stdin, child_stdin) = create_pipe_pair(true)?;
    let (parent_stdout, child_stdout) = create_pipe_pair(false)?;
    let (parent_stderr, child_stderr) = create_pipe_pair(false)?;

    let inherit_handles = [
        child_stdin.as_raw_handle() as HANDLE,
        child_stdout.as_raw_handle() as HANDLE,
        child_stderr.as_raw_handle() as HANDLE,
    ];
    let mut attr_list = ProcThreadAttrList::new(&inherit_handles)?;

    let mut startup: STARTUPINFOEXW = unsafe { zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherit_handles[0];
    startup.StartupInfo.hStdOutput = inherit_handles[1];
    startup.StartupInfo.hStdError = inherit_handles[2];
    startup.lpAttributeList = attr_list.as_mut_ptr();

    let app_w = wide_null(worker_exe.as_os_str());
    let mut cmd_w: Vec<u16> = format!("\"{}\"", worker_exe.display())
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };

    let flags = EXTENDED_STARTUPINFO_PRESENT
        | CREATE_NO_WINDOW
        | BELOW_NORMAL_PRIORITY_CLASS
        | CREATE_SUSPENDED;

    // SAFETY: All pointers, buffers, and the `inherit_handles` array stay valid
    // throughout `CreateProcessW`.
    let ok = unsafe {
        CreateProcessW(
            app_w.as_ptr(),
            cmd_w.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            TRUE,
            flags,
            std::ptr::null(),
            std::ptr::null(),
            &raw const startup.StartupInfo,
            &raw mut pi,
        )
    };
    // Keep `attr_list` and `inherit_handles` alive until `CreateProcessW` returns.
    drop(attr_list);
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    // Wrap returned process and thread handles immediately so nothing can leak.
    // SAFETY: `CreateProcessW` succeeded and returned valid owned handles.
    let proc_owned = unsafe { OwnedHandle::from_raw_handle(pi.hProcess.cast()) };
    let thread_owned = unsafe { OwnedHandle::from_raw_handle(pi.hThread.cast()) };

    // Close child pipe ends in parent immediately after CreateProcessW.
    drop(child_stdin);
    drop(child_stdout);
    drop(child_stderr);

    // Assign suspended child to Job BEFORE it executes a single instruction!
    if let Err(err) = assign_fn(&job, proc_owned.as_handle()) {
        // SAFETY: Terminate suspended child immediately so zero worker instructions run.
        unsafe {
            TerminateProcess(proc_owned.as_raw_handle() as HANDLE, 1);
            WaitForSingleObject(proc_owned.as_raw_handle() as HANDLE, 5000);
        }
        // Keep the kind (for the Settings hint) but say which step failed.
        return Err(io::Error::new(
            err.kind(),
            format!("could not apply plugin worker Job Object isolation: {err}"),
        ));
    }

    // Resume child now that all Job restrictions are active.
    // SAFETY: `thread_owned` is the primary suspended thread handle.
    let resume_res = unsafe { ResumeThread(thread_owned.as_raw_handle() as HANDLE) };
    if resume_res == u32::MAX {
        let err = io::Error::last_os_error();
        let _ = job.terminate(1);
        return Err(err);
    }

    Ok((
        job,
        IsolatedChild {
            process: proc_owned,
            pid: pi.dwProcessId,
            stdin: Some(parent_stdin),
            stdout: Some(parent_stdout),
            stderr: Some(parent_stderr),
        },
    ))
}

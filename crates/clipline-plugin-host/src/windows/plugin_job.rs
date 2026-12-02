//! Safe Windows Job Object and worker-process wrappers.
//!
//! All `unsafe` Win32 calls for `clipline-plugin-host` live in this module.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SetErrorMode, SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectCpuRateControlInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_CPU_RATE_CONTROL_INFORMATION,
    JOBOBJECT_CPU_RATE_CONTROL_INFORMATION_0, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_CPU_RATE_CONTROL_ENABLE, JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP,
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
};
use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetActiveProcessorCount, ALL_PROCESSOR_GROUPS, BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW,
};

use crate::cpu_rate_for_logical_cores;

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

#[derive(Debug, Clone, Copy)]
pub struct JobConfig {
    pub memory_limit_bytes: usize,
    pub cpu_rate_units: u32,
}

impl Default for JobConfig {
    fn default() -> Self {
        Self {
            memory_limit_bytes: 128 * 1024 * 1024,
            cpu_rate_units: cpu_rate_for_logical_cores(active_logical_core_count()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobCpuRateStatus {
    pub control_flags: u32,
    pub cpu_rate: u32,
}

pub struct PluginJob {
    handle: HANDLE,
}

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

        Ok(job)
    }

    pub fn assign_child(&self, child: &Child) -> io::Result<()> {
        let proc_handle = child.as_raw_handle() as HANDLE;
        // SAFETY: Both `self.handle` and `proc_handle` are valid live OS handles.
        let ok = unsafe { AssignProcessToJobObject(self.handle, proc_handle) };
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

/// Spawn `worker_exe` with piped stdio under a freshly configured `PluginJob`.
pub fn spawn_capped_worker(worker_exe: &Path, config: JobConfig) -> io::Result<(PluginJob, Child)> {
    let job = PluginJob::create(config)?;
    let mut child = Command::new(worker_exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS)
        .spawn()?;
    if let Err(err) = job.assign_child(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }
    Ok((job, child))
}

/// Query current working-set (RSS) bytes for a live child process.
pub fn child_working_set_bytes(child: &Child) -> io::Result<usize> {
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let proc_handle = child.as_raw_handle() as HANDLE;
    // SAFETY: `proc_handle` is valid and `counters.cb` matches the struct size.
    let ok = unsafe { GetProcessMemoryInfo(proc_handle, &raw mut counters, counters.cb) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(counters.WorkingSetSize)
}

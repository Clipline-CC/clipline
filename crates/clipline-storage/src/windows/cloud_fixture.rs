//! Test-only Cloud Files fixtures in an isolated temporary sync root.

use std::ffi::c_void;
use std::fs::OpenOptions;
use std::io;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::{Mutex, MutexGuard};

// Windows Cloud Filter (`cldflt.sys`) races with `0x80070490` (`ERROR_NOT_FOUND`)
// when multiple tests concurrently register/unregister sync roots using the same
// test provider identity. Serialize sync-root lifetimes across tests.
static SYNC_ROOT_LOCK: Mutex<()> = Mutex::new(());

// Layouts from the Windows SDK's cfapi.h.
#[repr(C)]
struct Registration {
    size: u32,
    provider_name: *const u16,
    provider_version: *const u16,
    sync_root_identity: *const c_void,
    sync_root_identity_len: u32,
    file_identity: *const c_void,
    file_identity_len: u32,
    provider_id: [u32; 4],
}

#[repr(C)]
struct Policies {
    size: u32,
    hydration: [u16; 2],
    population: [u16; 2],
    in_sync: u32,
    hard_link: u32,
    placeholder_management: u32,
}

#[link(name = "cldapi")]
unsafe extern "system" {
    fn CfRegisterSyncRoot(
        path: *const u16,
        registration: *const Registration,
        policies: *const Policies,
        flags: u32,
    ) -> i32;
    fn CfUnregisterSyncRoot(path: *const u16) -> i32;
    fn CfConvertToPlaceholder(
        file: *mut c_void,
        identity: *const u8,
        identity_len: u32,
        flags: u32,
        usn: *mut i64,
        overlapped: *mut c_void,
    ) -> i32;
}

pub(super) struct SyncRoot {
    path: Vec<u16>,
    // Held through `Drop::drop` (which runs before fields drop) so
    // `CfUnregisterSyncRoot` finishes before another test registers a root.
    _guard: MutexGuard<'static, ()>,
}

impl SyncRoot {
    pub(super) fn register(path: &Path) -> Result<Self, u32> {
        let guard = SYNC_ROOT_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        let name: Vec<_> = "Clipline storage test\0".encode_utf16().collect();
        let version = [b'1' as u16, 0];
        let registration = Registration {
            size: size_of::<Registration>() as u32,
            provider_name: name.as_ptr(),
            provider_version: version.as_ptr(),
            sync_root_identity: std::ptr::null(),
            sync_root_identity_len: 0,
            file_identity: std::ptr::null(),
            file_identity_len: 0,
            provider_id: [0; 4],
        };
        let policies = Policies {
            size: size_of::<Policies>() as u32,
            hydration: [2, 0],  // CF_HYDRATION_POLICY_FULL
            population: [3, 0], // CF_POPULATION_POLICY_ALWAYS_FULL
            in_sync: 0,
            hard_link: 0,
            placeholder_management: 0,
        };
        const DISABLE_ON_DEMAND_POPULATION_ON_ROOT: u32 = 2;
        // SAFETY: All structures and NUL-terminated strings live through the call.
        let result = unsafe {
            CfRegisterSyncRoot(
                path.as_ptr(),
                &registration,
                &policies,
                DISABLE_ON_DEMAND_POPULATION_ON_ROOT,
            )
        };
        if result < 0 {
            return Err(result as u32);
        }
        Ok(Self {
            path,
            _guard: guard,
        })
    }
}

impl Drop for SyncRoot {
    fn drop(&mut self) {
        // SAFETY: The owned path is the same NUL-terminated string used to register.
        unsafe { CfUnregisterSyncRoot(self.path.as_ptr()) };
    }
}

pub(super) fn convert_to_placeholder(path: &Path, offline: bool) -> io::Result<()> {
    let file = OpenOptions::new().write(true).share_mode(0).open(path)?;
    const MARK_IN_SYNC: u32 = 1;
    const DEHYDRATE: u32 = 2;
    let flags = MARK_IN_SYNC | if offline { DEHYDRATE } else { 0 };
    // SAFETY: The exclusive synchronous handle and identity remain valid for the call.
    let result = unsafe {
        CfConvertToPlaceholder(
            file.as_raw_handle(),
            b"test".as_ptr(),
            4,
            flags,
            null_mut(),
            null_mut(),
        )
    };
    if result < 0 {
        return Err(io::Error::other(format!(
            "CfConvertToPlaceholder failed: {result:#010x}"
        )));
    }
    Ok(())
}

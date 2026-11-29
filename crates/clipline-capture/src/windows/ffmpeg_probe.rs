use std::io;
use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, IDXGIFactory1};
use windows::Win32::System::Threading::WaitForSingleObject;

pub(crate) fn wait_for_exit(child: &Child, timeout: Duration) -> io::Result<bool> {
    let started = Instant::now();
    loop {
        let remaining = timeout.saturating_sub(started.elapsed());
        let millis = remaining
            .as_nanos()
            .div_ceil(1_000_000)
            .min(u128::from(u32::MAX - 1)) as u32;
        // SAFETY: The borrowed Child keeps its waitable process handle open.
        match unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), millis) } {
            WAIT_OBJECT_0 => return Ok(true),
            WAIT_TIMEOUT if started.elapsed() < timeout => continue,
            WAIT_TIMEOUT => return Ok(false),
            _ => return Err(io::Error::last_os_error()),
        }
    }
}

pub(crate) fn adapter_vendors() -> windows::core::Result<Vec<u32>> {
    // SAFETY: The typed wrapper supplies the IDXGIFactory1 IID and output storage.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut vendors = Vec::new();
    for index in 0.. {
        // SAFETY: The factory is live and DXGI handles out-of-range indices.
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error),
        };
        // SAFETY: The adapter is live and the wrapper supplies the descriptor buffer.
        let desc = unsafe { adapter.GetDesc1()? };
        vendors.push(desc.VendorId);
    }
    vendors.sort_unstable();
    vendors.dedup();
    Ok(vendors)
}

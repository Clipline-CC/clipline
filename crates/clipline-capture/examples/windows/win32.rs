//! Safe wrappers around the Win32 calls `record_bench` needs.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::Foundation::{E_INVALIDARG, FILETIME, HANDLE};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JobObjectBasicAccountingInformation, QueryInformationJobObject,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::Result;

/// A GPU texture holding `pixels`, tightly packed BGRA rows.
pub fn bgra_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    pixels: &[u32],
) -> Result<ID3D11Texture2D> {
    let pitch = width.checked_mul(4).ok_or(E_INVALIDARG)?;
    if pixels.len() as u64 != u64::from(width) * u64::from(height) {
        return Err(E_INVALIDARG.into());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: pitch,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    // SAFETY: `pixels` was checked to cover every row and outlives the call.
    unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture))? };
    Ok(texture.expect("texture out-param set on Ok"))
}

/// CPU time of this process and of everything it starts.
pub struct CpuClock {
    job: OwnedHandle,
}

impl CpuClock {
    /// Puts this process in a new job, which later children join.
    pub fn new() -> Result<Self> {
        // SAFETY: CreateJobObjectW returned a handle that nothing else owns.
        let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, None)?.0) };
        // SAFETY: both handles are live. The job sets no limits, so closing
        // its handle later leaves the process running.
        unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), GetCurrentProcess())? };
        Ok(Self { job })
    }

    /// (whole tree, this process alone)
    pub fn read(&self) -> Result<(Duration, Duration)> {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        // SAFETY: the job handle is live and every out-parameter is a local
        // of the size its call expects.
        unsafe {
            QueryInformationJobObject(
                Some(HANDLE(self.job.as_raw_handle())),
                JobObjectBasicAccountingInformation,
                (&raw mut info).cast(),
                size_of_val(&info) as u32,
                None,
            )?;
            GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user)?;
        }
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Ok((
            Duration::from_nanos((info.TotalUserTime + info.TotalKernelTime) as u64 * 100),
            Duration::from_nanos((ticks(kernel) + ticks(user)) * 100),
        ))
    }
}

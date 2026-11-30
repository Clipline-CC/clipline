use super::*;

pub fn enumerate_audio_devices() -> Result<AudioDeviceList, CaptureError> {
    std::thread::Builder::new()
        .name("clipline-audio-devices".into())
        .spawn(enumerate_in_mta)
        .map_err(|error| CaptureError::Init(format!("spawn WASAPI enumeration: {error}")))?
        .join()
        .map_err(|_| CaptureError::Init("WASAPI enumeration worker panicked".into()))?
}

fn enumerate_in_mta() -> Result<AudioDeviceList, CaptureError> {
    let _com = init_com()?;
    // SAFETY: standard MMDevice enumeration; all COM results are checked.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(init)?;
        Ok(AudioDeviceList {
            outputs: enumerate_endpoints(&enumerator, eRender)?,
            inputs: enumerate_endpoints(&enumerator, eCapture)?,
        })
    }
}

/// The OS build number via `RtlGetVersion` (the manifest-independent source of
/// truth). `None` if the query somehow fails.
pub fn windows_build_number() -> Option<u32> {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: RtlGetVersion fills the OSVERSIONINFOW we own; its size is set and
    // the call returns STATUS_SUCCESS on all supported systems.
    let status = unsafe { RtlGetVersion(&mut info) };
    status.is_ok().then_some(info.dwBuildNumber)
}

pub(crate) fn endpoint_device(
    enumerator: &IMMDeviceEnumerator,
    dataflow: EDataFlow,
    device_id: Option<&str>,
) -> windows::core::Result<IMMDevice> {
    // SAFETY: the optional PCWSTR is null-terminated for the duration of GetDevice.
    unsafe {
        if let Some(id) = device_id.filter(|id| !id.trim().is_empty()) {
            let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
            enumerator.GetDevice(PCWSTR(wide.as_ptr()))
        } else {
            enumerator.GetDefaultAudioEndpoint(dataflow, eConsole)
        }
    }
}

fn enumerate_endpoints(
    enumerator: &IMMDeviceEnumerator,
    dataflow: EDataFlow,
) -> Result<Vec<AudioDeviceInfo>, CaptureError> {
    // SAFETY: collection count and indexed access are checked by the COM methods.
    unsafe {
        let default_id = enumerator
            .GetDefaultAudioEndpoint(dataflow, eConsole)
            .ok()
            .and_then(|device| device_id_string(&device).ok());
        let collection = enumerator
            .EnumAudioEndpoints(dataflow, DEVICE_STATE_ACTIVE)
            .map_err(init)?;
        let mut devices = Vec::new();
        for i in 0..collection.GetCount().map_err(init)? {
            let device = collection.Item(i).map_err(init)?;
            let id = device_id_string(&device)?;
            let name = friendly_name(&device).unwrap_or_else(|| id.clone());
            devices.push(AudioDeviceInfo {
                is_default: default_id.as_deref() == Some(id.as_str()),
                id,
                name,
            });
        }
        Ok(devices)
    }
}

pub(crate) fn device_id_string(device: &IMMDevice) -> Result<String, CaptureError> {
    // SAFETY: IMMDevice::GetId returns a CoTaskMem-allocated null-terminated string.
    unsafe {
        let raw = device.GetId().map_err(init)?;
        pwstr_to_string_and_free(raw)
            .map_err(|e| CaptureError::Init(format!("device id utf16: {e}")))
    }
}

fn friendly_name(device: &IMMDevice) -> Option<String> {
    // SAFETY: property store and PROPVARIANT lifecycle follow the Windows API contract.
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let mut prop = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let mut buf = [0u16; 256];
        let result = PropVariantToString(&prop, &mut buf)
            .ok()
            .map(|_| utf16z_from_buf(&buf))
            .filter(|s| !s.trim().is_empty());
        let _ = PropVariantClear(&mut prop);
        result
    }
}

pub(crate) fn pwstr_to_string_and_free(raw: PWSTR) -> Result<String, std::string::FromUtf16Error> {
    // SAFETY: callers pass PWSTRs returned by Windows APIs and release them with CoTaskMemFree.
    let value = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0 as *const _)) };
    value
}

pub(crate) fn utf16z_from_buf(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Owns a COM initialization on the current thread. COM must be uninitialized
/// on that thread, so the guard cannot be sent to another thread.
pub(super) struct ComMtaGuard(std::marker::PhantomData<*mut ()>);

pub(super) fn init_com() -> Result<ComMtaGuard, CaptureError> {
    // SAFETY: a successful initialization on this thread is balanced by the guard.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr == S_OK || hr == S_FALSE {
        Ok(ComMtaGuard(std::marker::PhantomData))
    } else {
        Err(CaptureError::Init(format!(
            "WASAPI requires an MTA thread (CoInitializeEx: {hr})"
        )))
    }
}

impl Drop for ComMtaGuard {
    fn drop(&mut self) {
        // SAFETY: this guard owns one successful COM initialization on this thread.
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_com_init_balances_both_successful_calls() {
        std::thread::spawn(|| {
            use windows::Win32::Foundation::{S_FALSE, S_OK};
            use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoUninitialize};

            {
                let _first = init_com().unwrap();
                let _second = init_com().unwrap();
            }

            // SAFETY: this is a fresh test thread; balance a successful call below.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr == S_OK || hr == S_FALSE {
                // SAFETY: the STA initialization above succeeded on this thread.
                unsafe { CoUninitialize() };
            }
            assert_eq!(hr, S_OK, "the MTA scopes must both have been released");
        })
        .join()
        .unwrap();
    }

    #[test]
    fn changed_mode_keeps_the_callers_sta_initialized() {
        std::thread::spawn(|| {
            use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;

            // SAFETY: initialize STA on this new test thread and balance it below.
            let first = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            assert_eq!(first, S_OK);
            let mta = init_com();
            let refused = mta.is_err();
            drop(mta);

            // SAFETY: a second STA initialization succeeds on this test thread.
            let second = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if second == S_OK || second == S_FALSE {
                // SAFETY: the second initialization succeeded, and S_FALSE
                // also confirms the first one is still active.
                unsafe {
                    CoUninitialize();
                    if second == S_FALSE {
                        CoUninitialize();
                    }
                }
            }
            assert!(refused);
            assert_eq!(second, S_FALSE);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn enumerates_audio_endpoints_when_available() {
        if std::env::var_os("CI").is_some() {
            eprintln!("SKIP: audio endpoint test");
            return;
        }
        let devices = match enumerate_audio_devices() {
            Ok(devices) => devices,
            Err(e) => {
                eprintln!("SKIP: audio endpoint enumeration unavailable: {e}");
                return;
            }
        };
        for device in devices.outputs.iter().chain(devices.inputs.iter()) {
            assert!(!device.id.is_empty());
            assert!(!device.name.is_empty());
        }
    }
}

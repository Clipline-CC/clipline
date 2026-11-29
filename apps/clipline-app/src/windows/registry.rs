use std::ffi::OsStr;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};

use super::wide_null;

pub(crate) fn read_string(key: &str, value_name: &str) -> Option<String> {
    let (hive, subkey) = key.split_once('\\')?;
    let root = match hive {
        "HKCU" => HKEY_CURRENT_USER,
        "HKLM" => HKEY_LOCAL_MACHINE,
        _ => return None,
    };
    let subkey = wide_null(OsStr::new(subkey));
    let name = wide_null(OsStr::new(value_name));
    if subkey[..subkey.len() - 1].contains(&0) || name[..name.len() - 1].contains(&0) {
        return None;
    }
    let mut bytes = 0;
    // Query the byte count first so registry values can exceed MAX_PATH.
    // SAFETY: Both strings are NUL-terminated and bytes is writable. The data
    // and type outputs may be null for a size query.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS || bytes == 0 {
        return None;
    }
    let mut value = vec![0u16; (bytes as usize).div_ceil(2) + 1];
    bytes = u32::try_from(value.len() * 2).ok()?;
    // SAFETY: The strings remain live and bytes is the writable buffer's size.
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = value.iter().position(|&unit| unit == 0)?;
    if length == 0 {
        return None;
    }
    String::from_utf16(&value[..length]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        REG_SZ, RegCloseKey, RegCreateKeyW, RegDeleteKeyW, RegSetValueExW,
    };

    #[test]
    fn registry_strings_preserve_spaces_and_unicode() {
        let subkey = format!(r"Software\Clipline-test-{}", uuid::Uuid::new_v4());
        let key = wide_null(OsStr::new(&subkey));
        let value = r"C:\My  Games\日本語\Steam";
        let wide_value = wide_null(OsStr::new(value));
        let name = wide_null(OsStr::new("SteamPath"));
        let mut handle = null_mut();
        // SAFETY: The key is NUL-terminated and handle is a writable out parameter.
        let created = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, key.as_ptr(), &mut handle) };
        assert_eq!(created, ERROR_SUCCESS);
        // SAFETY: Creation returned an open key. The name and value buffers are
        // live and their lengths match what the registry call reads.
        let written = unsafe {
            let status = RegSetValueExW(
                handle,
                name.as_ptr(),
                0,
                REG_SZ,
                wide_value.as_ptr().cast(),
                (wide_value.len() * 2) as u32,
            );
            RegCloseKey(handle);
            status
        };
        let actual = read_string(&format!(r"HKCU\{subkey}"), "SteamPath");
        // SAFETY: The NUL-terminated key path remains live.
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, key.as_ptr()) };
        assert_eq!(written, ERROR_SUCCESS);
        assert_eq!(actual.as_deref(), Some(value));
    }
}

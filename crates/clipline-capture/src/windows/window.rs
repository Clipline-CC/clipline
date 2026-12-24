//! Visible top-level window enumeration and lookup. `FindWindowW` is exact
//! match only, so Clipline enumerates windows and matches the metadata it
//! needs for capture and custom-game detection.

use std::collections::HashMap;
use std::mem::size_of;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};

use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, STILL_ACTIVE};
use windows::Win32::Graphics::Dwm::{
    DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, GWL_EXSTYLE, GW_OWNER,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use crate::fallback_policy::ScreenRect;
use crate::window_picker::{has_pickable_size, is_pickable_window, WindowTraits};
use crate::windows::nv12::CropRect;

struct Search {
    needle_lower: String,
    found: Option<HWND>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturableWindow {
    pub handle: isize,
    pub title: String,
    pub process_id: u32,
    pub exe_name: String,
    pub exe_path: Option<String>,
    /// Whether Alt-Tab would list this window ([`is_pickable_window`]).
    /// Computed for picker enumeration and `steamapps\common` paths.
    /// Other windows default to `false`.
    pub pickable: bool,
}

/// Window handle, owning thread and process. A window keeps its owner for life,
/// so one seen in consecutive scans still belongs to the same process instance;
/// a recycled handle or process id does not repeat all three.
type WindowKey = (isize, u32, u32);

/// Full process queries stay this many scans apart while nothing changes (30 s
/// of game detection), so an executable renamed while it runs is still noticed.
const PATH_REUSE_SCANS: u32 = 60;

/// Process paths carried from one detection scan to the next. Opening every
/// process twice a second was most of the cost of game detection. This keeps
/// the text only, never a handle to someone else's process.
#[derive(Default)]
struct KnownPaths {
    paths: HashMap<WindowKey, String>,
    reused: u32,
}

#[derive(Default)]
struct WindowEnumeration {
    windows: Vec<PickableWindow>,
    picker: bool,
    known_paths: HashMap<WindowKey, String>,
    seen_paths: HashMap<WindowKey, String>,
    process_paths: HashMap<u32, Option<String>>,
    path_buffer: Vec<u16>,
}

impl WindowEnumeration {
    fn process_path(&mut self, process_id: u32) -> Option<String> {
        // Scan-local: a process id alone does not identify an instance.
        self.process_paths
            .entry(process_id)
            .or_insert_with(|| {
                // SAFETY: process_path owns/closes the query handle and bounds
                // Win32's output to this enumeration's reusable path buffer.
                unsafe { process_path(process_id, &mut self.path_buffer) }
            })
            .clone()
    }

    fn window_process_path(&mut self, key: WindowKey) -> Option<String> {
        if self.picker {
            return self.process_path(key.2);
        }
        // Failed queries are not carried over: the next scan tries again.
        let path = match self.known_paths.remove(&key) {
            Some(path) => path,
            None => self.process_path(key.2)?,
        };
        self.seen_paths.insert(key, path.clone());
        Some(path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowClientCrop {
    Client(CropRect),
    FullFrame,
}

pub fn find_window_by_title(needle: &str) -> Option<HWND> {
    let mut search = Search {
        needle_lower: needle.to_lowercase(),
        found: None,
    };
    // SAFETY: the callback only runs during this call; lparam points at
    // `search`, which outlives it. EnumWindows returns Err when the
    // callback stops enumeration early — our found case, not an error.
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut search as *mut Search as isize));
    }
    search.found
}

pub fn window_from_raw_handle(raw: isize) -> Option<HWND> {
    if raw == 0 {
        return None;
    }
    let hwnd = HWND(raw as *mut core::ffi::c_void);
    // SAFETY: `hwnd` is a borrowed OS handle. We only validate it with
    // read-only window-manager queries before passing it to WGC.
    unsafe {
        if IsWindow(Some(hwnd)).as_bool() && IsWindowVisible(hwnd).as_bool() {
            Some(hwnd)
        } else {
            None
        }
    }
}

/// A window the custom-game picker offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickableWindow {
    pub window: CapturableWindow,
    pub minimized: bool,
}

/// The capturable windows Alt-Tab would offer. Game detection keeps using the
/// unfiltered [`enumerate_capturable_windows`].
pub fn enumerate_pickable_windows() -> Vec<PickableWindow> {
    enumerate_windows(true, HashMap::new()).0
}

/// The process that owns `raw` right now, or `None` once it is gone. Window
/// handles are recycled, so callers holding an old handle confirm the owner.
pub fn window_process_id(raw: isize) -> Option<u32> {
    let hwnd = window_from_raw_handle(raw)?;
    let mut process_id = 0u32;
    // SAFETY: read-only query on a validated window handle.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut process_id)) };
    (process_id != 0).then_some(process_id)
}

pub fn enumerate_capturable_windows() -> Vec<CapturableWindow> {
    static KNOWN: LazyLock<Mutex<KnownPaths>> = LazyLock::new(Default::default);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let mut paths = std::mem::take(&mut known.paths);
    known.reused += 1;
    if known.reused >= PATH_REUSE_SCANS {
        known.reused = 0;
        paths.clear();
    }
    // Window-title queries can dispatch messages to our own UI thread.
    // Don't hold the cache lock across them.
    drop(known);
    let (windows, seen) = enumerate_windows(false, paths);
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner).paths = seen;
    windows.into_iter().map(|entry| entry.window).collect()
}

/// The windows, and the process paths to hand to the next scan.
fn enumerate_windows(
    picker: bool,
    known_paths: HashMap<WindowKey, String>,
) -> (Vec<PickableWindow>, HashMap<WindowKey, String>) {
    let mut enumeration = WindowEnumeration {
        picker,
        known_paths,
        ..WindowEnumeration::default()
    };
    // SAFETY: the callback only runs during this call; lparam points at
    // `enumeration`, which outlives it.
    unsafe {
        let _ = EnumWindows(
            Some(enum_capturable_proc),
            LPARAM(&mut enumeration as *mut WindowEnumeration as isize),
        );
    }
    (enumeration.windows, enumeration.seen_paths)
}

pub(super) fn window_client_crop_state(hwnd: HWND) -> Option<WindowClientCrop> {
    // SAFETY: `hwnd` is a borrowed OS handle. The calls below are read-only
    // window-manager queries used to describe the visible client area.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return None;
        }
        let frame = window_frame_rect(hwnd)?;
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        let client_width = client.right.checked_sub(client.left)?;
        let client_height = client.bottom.checked_sub(client.top)?;
        let mut client_origin = POINT {
            x: client.left,
            y: client.top,
        };
        if !ClientToScreen(hwnd, &mut client_origin).as_bool() {
            return None;
        }
        client_crop_from_rects(frame, client_origin, client_width, client_height)
    }
}

/// The client area in screen coordinates (physical pixels in a per-monitor
/// DPI-aware process): what a client-cropped window capture shows.
pub(super) fn window_client_screen_rect(hwnd: HWND) -> Option<ScreenRect> {
    // SAFETY: `hwnd` is a borrowed OS handle; these are read-only queries.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return None;
        }
        let mut client = RECT::default();
        GetClientRect(hwnd, &mut client).ok()?;
        let mut origin = POINT {
            x: client.left,
            y: client.top,
        };
        if !ClientToScreen(hwnd, &mut origin).as_bool() {
            return None;
        }
        Some(ScreenRect {
            left: origin.x,
            top: origin.y,
            right: origin.x.checked_add(client.right.checked_sub(client.left)?)?,
            bottom: origin.y.checked_add(client.bottom.checked_sub(client.top)?)?,
        })
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the `Search` pointer passed by find_window_by_title
    // on this same thread, alive for the whole enumeration.
    let search = unsafe { &mut *(lparam.0 as *mut Search) };
    // SAFETY: hwnd comes from the enumeration; these are read-only queries.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut buf = [0u16; 512];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len == 0 {
            return BOOL(1);
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]).to_lowercase();
        if title.contains(&search.needle_lower) {
            search.found = Some(hwnd);
            return BOOL(0); // stop enumeration
        }
    }
    BOOL(1)
}

unsafe extern "system" fn enum_capturable_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the enumeration passed by enumerate_capturable_windows
    // on this same thread, alive for the whole enumeration.
    let enumeration = unsafe { &mut *(lparam.0 as *mut WindowEnumeration) };
    // SAFETY: hwnd comes from the enumeration; these are read-only queries.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let Some(title) = window_title(hwnd) else {
            return BOOL(1);
        };
        if title.trim().is_empty() {
            return BOOL(1);
        }
        let mut process_id = 0u32;
        let thread_id = GetWindowThreadProcessId(hwnd, Some(&mut process_id));
        let exe_path =
            enumeration.window_process_path((hwnd.0 as isize, thread_id, process_id));
        let exe_name = exe_path
            .as_deref()
            .and_then(exe_name_from_path)
            .unwrap_or_default();
        let (pickable, minimized) =
            if enumeration.picker || exe_path.as_deref().is_some_and(is_steam_game_path) {
                let (traits, minimized) = window_traits(hwnd);
                (is_pickable_window(&traits), minimized)
            } else {
                (false, false)
            };
        if !enumeration.picker || pickable {
            enumeration.windows.push(PickableWindow {
                window: CapturableWindow {
                    handle: hwnd.0 as isize,
                    title,
                    process_id,
                    exe_name,
                    exe_path,
                    pickable,
                },
                minimized,
            });
        }
    }
    BOOL(1)
}

fn is_steam_game_path(path: &str) -> bool {
    [b"steamapps\\common".as_slice(), b"steamapps/common"]
        .into_iter()
        .any(|needle| {
            path.as_bytes()
                .windows(needle.len())
                .any(|part| part.eq_ignore_ascii_case(needle))
        })
}

/// Picker traits plus whether the window is minimized.
unsafe fn window_traits(hwnd: HWND) -> (WindowTraits, bool) {
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.ok().filter(|owner| !owner.is_invalid());
    let mut cloaked = 0u32;
    let cloaked = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut core::ffi::c_void,
            size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0;
    let minimized = unsafe { IsIconic(hwnd) }.as_bool();
    let mut rect = RECT::default();
    let has_area = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
        && has_pickable_size(rect.right - rect.left, rect.bottom - rect.top, minimized);
    let traits = WindowTraits {
        visible: unsafe { IsWindowVisible(hwnd) }.as_bool(),
        cloaked,
        has_title: true, // enumerate_capturable_windows only keeps titled windows
        has_area,
        tool_window: ex_style & WS_EX_TOOLWINDOW.0 != 0,
        app_window: ex_style & WS_EX_APPWINDOW.0 != 0,
        owned: owner.is_some(),
        owner_visible: owner.is_some_and(|owner| unsafe { IsWindowVisible(owner) }.as_bool()),
    };
    (traits, minimized)
}

unsafe fn window_title(hwnd: HWND) -> Option<String> {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

pub(super) unsafe fn process_path(process_id: u32, buf: &mut Vec<u16>) -> Option<String> {
    if process_id == 0 {
        return None;
    }
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()? };
    buf.resize(32_768, 0);
    let path = unsafe { query_process_path(handle, buf) };
    // SAFETY: handle came from OpenProcess and is no longer used afterwards.
    let _ = unsafe { CloseHandle(handle) };
    path
}

unsafe fn query_process_path(
    handle: windows::Win32::Foundation::HANDLE,
    buf: &mut [u16],
) -> Option<String> {
    let mut len = buf.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(buf.get(..len as usize)?))
}

/// Whether `process_id` is still a live process running the executable at
/// `exe_path` (compared case-insensitively). An exited process (even one a
/// handle keeps around) or a recycled id now running another exe reads as gone.
pub fn process_running(process_id: u32, exe_path: &str) -> bool {
    if process_id == 0 {
        return false;
    }
    // SAFETY: read-only queries on a handle this function opens and closes.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) else {
            return false;
        };
        let mut exit_code = 0u32;
        let alive = GetExitCodeProcess(handle, &mut exit_code).is_ok()
            && exit_code == STILL_ACTIVE.0 as u32;
        let path = if alive {
            let mut buf = [0u16; 512];
            query_process_path(handle, &mut buf)
                .or_else(|| query_process_path(handle, &mut vec![0u16; 32_768]))
        } else {
            None
        };
        let _ = CloseHandle(handle);
        path.is_some_and(|path| path.eq_ignore_ascii_case(exe_path.trim()))
    }
}

fn exe_name_from_path(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_string())
}

pub(super) unsafe fn window_frame_rect(hwnd: HWND) -> Option<RECT> {
    let mut frame = RECT::default();
    let dwm_frame = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut frame as *mut _ as *mut _,
            size_of::<RECT>() as u32,
        )
    };
    if dwm_frame.is_ok() && rect_has_area(frame) {
        return Some(frame);
    }

    let mut frame = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut frame).ok()? };
    rect_has_area(frame).then_some(frame)
}

fn rect_has_area(rect: RECT) -> bool {
    rect.right > rect.left && rect.bottom > rect.top
}

fn client_crop_from_rects(
    frame: RECT,
    client_origin: POINT,
    client_width: i32,
    client_height: i32,
) -> Option<WindowClientCrop> {
    let frame_width = frame.right.checked_sub(frame.left)?;
    let frame_height = frame.bottom.checked_sub(frame.top)?;
    let x = client_origin.x.checked_sub(frame.left)?;
    let y = client_origin.y.checked_sub(frame.top)?;
    let crop =
        CropRect::from_i32_in_frame(x, y, client_width, client_height, frame_width, frame_height)?;
    if crop.is_full_frame(
        u32::try_from(frame_width).ok()?,
        u32::try_from(frame_height).ok()?,
    ) {
        return Some(WindowClientCrop::FullFrame);
    }
    Some(WindowClientCrop::Client(crop))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_running_requires_a_live_process_at_the_same_exe() {
        let pid = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let exe = exe.to_str().unwrap();
        assert!(process_running(pid, exe));
        assert!(process_running(pid, &exe.to_ascii_uppercase()), "paths compare case-insensitively");
        assert!(!process_running(pid, r"C:\Elsewhere\Other.exe"), "a recycled id runs another exe");
        assert!(!process_running(0, exe));
    }

    #[test]
    fn process_queries_reuse_metadata_and_scratch_only_within_one_scan() {
        let pid = std::process::id();
        let mut scan = WindowEnumeration::default();
        let path = scan.process_path(pid).expect("query this live process");
        let scratch = scan.path_buffer.as_ptr();
        assert_eq!(scan.path_buffer.len(), 32_768);

        // A repeated PID must not query Win32 again: that would overwrite this
        // scratch buffer. The cache must also retain failed queries.
        scan.path_buffer.fill(0x2603);
        assert_eq!(scan.process_path(pid), Some(path.clone()));
        assert!(scan.path_buffer.iter().all(|value| *value == 0x2603));
        assert_eq!(scan.path_buffer.as_ptr(), scratch);
        scan.process_paths.insert(pid, None);
        assert_eq!(scan.process_path(pid), None);
        assert!(scan.path_buffer.iter().all(|value| *value == 0x2603));

        assert_eq!(scan.process_path(0), None);
        assert!(scan.process_paths.contains_key(&0));
        assert_eq!(scan.path_buffer.as_ptr(), scratch);

        // No stale success or failure survives a new enumeration.
        let mut next_scan = WindowEnumeration::default();
        assert_eq!(next_scan.process_path(pid), Some(path));
    }

    #[test]
    fn only_the_same_window_instance_reuses_a_path_from_the_previous_scan() {
        let pid = std::process::id();
        let mut scan = WindowEnumeration {
            known_paths: HashMap::from([((1, 2, pid), "previous scan".into())]),
            ..WindowEnumeration::default()
        };
        assert_eq!(scan.window_process_path((1, 2, pid)).as_deref(), Some("previous scan"));
        assert!(scan.path_buffer.is_empty(), "no process was opened");

        // A recycled handle belongs to another thread or process: ask Windows.
        let live = scan.window_process_path((1, 3, pid)).expect("query this live process");
        assert_ne!(live, "previous scan");
        assert_eq!(scan.window_process_path((1, 2, 0)), None);

        // The next scan inherits what this one saw, and no failures.
        assert_eq!(
            scan.seen_paths,
            HashMap::from([((1, 2, pid), "previous scan".into()), ((1, 3, pid), live)])
        );
    }

    #[test]
    fn no_match_returns_none() {
        assert!(find_window_by_title("no window is named this 5f2c9a").is_none());
    }

    #[test]
    fn invalid_raw_window_handle_returns_none() {
        assert!(window_from_raw_handle(0).is_none());
    }

    #[test]
    fn enumeration_path_does_not_crash() {
        // Result depends on the session (CI may have no titled windows);
        // this just exercises EnumWindows + the callback end to end.
        let _ = find_window_by_title("");
        let _ = enumerate_capturable_windows();
    }

    #[test]
    fn client_crop_skips_undecorated_full_frame() {
        let frame = RECT {
            left: 100,
            top: 200,
            right: 900,
            bottom: 700,
        };
        let origin = POINT { x: 100, y: 200 };

        assert_eq!(
            client_crop_from_rects(frame, origin, 800, 500),
            Some(WindowClientCrop::FullFrame)
        );
    }

    #[test]
    fn client_crop_removes_window_chrome() {
        let frame = RECT {
            left: 100,
            top: 200,
            right: 900,
            bottom: 700,
        };
        let origin = POINT { x: 108, y: 231 };

        assert_eq!(
            client_crop_from_rects(frame, origin, 784, 461),
            Some(WindowClientCrop::Client(CropRect {
                x: 8,
                y: 31,
                width: 784,
                height: 461,
            }))
        );
    }

    #[test]
    fn client_crop_rejects_rects_outside_frame() {
        let frame = RECT {
            left: 100,
            top: 200,
            right: 900,
            bottom: 700,
        };
        let origin = POINT { x: 108, y: 231 };

        assert_eq!(client_crop_from_rects(frame, origin, 900, 461), None);
    }
}

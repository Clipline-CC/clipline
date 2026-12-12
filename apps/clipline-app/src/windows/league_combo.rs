//! Only sample fixed controls for the foreground game launch. No hooks.
use crate::{league_combo::Sample, service::GameProcess};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

pub(crate) fn sample(game: GameProcess) -> Option<Sample> {
    let mut pid = 0;
    // SAFETY: The foreground HWND is borrowed, and pid is valid for the call.
    let window = unsafe { GetForegroundWindow() };
    if window.is_null()
        || unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0
        || pid != game.pid
        || super::process_creation_time(pid).ok()? != game.creation_time
    {
        return None;
    }
    // SAFETY: Only query documented virtual keys. Ignore the unreliable low bit.
    let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) < 0 };
    let sample = Sample {
        actions: [
            VK_Q, VK_W, VK_E, VK_R, VK_D, VK_F, VK_1, VK_2, VK_3, VK_4, VK_5, VK_6, VK_7,
        ]
        .map(down),
        enter: down(VK_RETURN),
        slash: down(VK_OEM_2),
        escape: down(VK_ESCAPE),
        modified: [VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
            .into_iter()
            .any(down),
    };
    // Discard a sample straddling a focus switch.
    (unsafe { GetForegroundWindow() } == window).then_some(sample)
}

//! Sample only the keys resolved for a focused League game window.
use crate::league_combo::Sample;
use clipline_lol::bindings::{Key, Modifiers};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::*,
    WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

pub(crate) struct GameWindow {
    hwnd: isize,
    pid: u32,
    thread: u32,
}

impl GameWindow {
    // Bind to the exact captured window and its owning thread. Process creation
    // time can be unavailable even when Windows has identified the game window.
    pub(crate) fn new(hwnd: isize, pid: u32, creation_time: Option<u64>) -> Option<Self> {
        if hwnd == 0 || pid == 0 {
            return None;
        }
        if let (Some(expected), Ok(actual)) = (creation_time, super::process_creation_time(pid)) {
            if expected != actual {
                return None;
            }
        }
        let (thread, owner) = owner(hwnd);
        (thread != 0 && owner == pid).then_some(Self { hwnd, pid, thread })
    }

    fn focused(&self) -> bool {
        // SAFETY: GetForegroundWindow returns a borrowed handle, never dereferenced here.
        (unsafe { GetForegroundWindow() as isize == self.hwnd })
            && owner(self.hwnd) == (self.thread, self.pid)
    }

    pub(crate) fn sample(&self, keys: &[Key]) -> Option<Sample> {
        if !self.focused() {
            return None;
        }
        // SAFETY: Only query documented virtual keys. Ignore the unreliable low bit.
        let down = |vk: u16| unsafe { GetAsyncKeyState(i32::from(vk)) < 0 };
        let sample = Sample {
            enter: down(VK_RETURN),
            slash: down(VK_OEM_2),
            escape: down(VK_ESCAPE),
            system: down(VK_LWIN) || down(VK_RWIN),
            modifiers: Modifiers {
                ctrl: down(VK_CONTROL),
                shift: down(VK_SHIFT),
                alt: down(VK_MENU),
            },
            held: keys
                .iter()
                .copied()
                .filter(|key| down(virtual_key(*key)))
                .collect(),
        };
        self.focused().then_some(sample)
    }
}

fn owner(hwnd: isize) -> (u32, u32) {
    let mut pid = 0;
    // SAFETY: pid is valid for the call and a stale window returns zero.
    let thread = unsafe { GetWindowThreadProcessId(hwnd as _, &mut pid) };
    (thread, pid)
}

fn virtual_key(key: Key) -> u16 {
    use Key::*;
    match key {
        Character(c) => u16::from(c),
        Function(n) => VK_F1 + u16::from(n) - 1,
        Numpad(n) => VK_NUMPAD0 + u16::from(n),
        Mouse(n) => match n {
            1 => VK_LBUTTON,
            2 => VK_RBUTTON,
            3 => VK_MBUTTON,
            4 => VK_XBUTTON1,
            5 => VK_XBUTTON2,
            _ => unreachable!("validated League button"),
        },
        Space => VK_SPACE,
        Tab => VK_TAB,
        CapsLock => VK_CAPITAL,
        Backspace => VK_BACK,
        Backtick => VK_OEM_3,
        Minus => VK_OEM_MINUS,
        Equals => VK_OEM_PLUS,
        LeftBracket => VK_OEM_4,
        RightBracket => VK_OEM_6,
        Backslash => VK_OEM_5,
        Comma => VK_OEM_COMMA,
        Period => VK_OEM_PERIOD,
        Semicolon => VK_OEM_1,
        Quote => VK_OEM_7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_named_buttons_to_real_windows_constants() {
        assert_eq!(virtual_key(Key::Mouse(4)), VK_XBUTTON1);
        assert_eq!(virtual_key(Key::Mouse(5)), VK_XBUTTON2);
        assert_eq!(virtual_key(Key::Character(b'T')), VK_T);
    }

    #[test]
    fn missing_window_never_matches() {
        assert!(GameWindow::new(0, std::process::id(), None).is_none());
        assert!(GameWindow::new(1, 0, None).is_none());
    }
}

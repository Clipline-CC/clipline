//! Scheduling priority while recording. A game that keeps every core busy
//! otherwise starves the encoder and capture threads that Windows and the GPU
//! driver run inside this process, and the recording stutters exactly when the
//! action peaks. Those threads are not ours to raise one by one, so raise the
//! process one class and hold our own background work where it was.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, GetPriorityClass, OpenThread, SetPriorityClass,
    SetThreadPriority, ABOVE_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL, THREAD_SET_LIMITED_INFORMATION,
};

use super::OwnedHandle;

#[derive(Default)]
struct State {
    recordings: usize,
    raised: bool,
    /// Ids of live background threads; each leaves the set before it exits.
    background: HashSet<u32>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Default::default);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Held for a recording made with a hardware encoder, which needs little CPU
/// but needs it on time. A software encoder must not outrank the game.
pub(crate) struct RecordingPriority(());

impl RecordingPriority {
    pub(crate) fn raise() -> Self {
        let mut state = state();
        state.recordings += 1;
        // Leave any other class alone: someone chose it for this process.
        if !state.raised && process_class() == NORMAL_PRIORITY_CLASS {
            state.set_background(THREAD_PRIORITY_LOWEST);
            state.raised = set_process_class(ABOVE_NORMAL_PRIORITY_CLASS);
            if !state.raised {
                state.set_background(THREAD_PRIORITY_NORMAL);
            }
        }
        Self(())
    }
}

impl Drop for RecordingPriority {
    fn drop(&mut self) {
        let mut state = state();
        state.recordings -= 1;
        if state.recordings == 0 && state.raised {
            if process_class() == ABOVE_NORMAL_PRIORITY_CLASS {
                set_process_class(NORMAL_PRIORITY_CLASS);
            }
            state.set_background(THREAD_PRIORITY_NORMAL);
            state.raised = false;
        }
    }
}

impl State {
    /// The lowest level of the raised class equals the normal level of the
    /// normal class.
    fn set_background(&self, priority: i32) {
        for &thread in &self.background {
            set_thread_priority(thread, priority);
        }
    }
}

/// Library scans, exports and uploads run on the calling thread: keep it at the
/// normal level during recordings too.
pub(crate) fn background_thread_started() {
    // SAFETY: a trivial query of the calling thread.
    let thread = unsafe { GetCurrentThreadId() };
    let mut state = state();
    state.background.insert(thread);
    if state.raised {
        set_thread_priority(thread, THREAD_PRIORITY_LOWEST);
    }
}

pub(crate) fn background_thread_stopping() {
    // SAFETY: a trivial query of the calling thread.
    state().background.remove(&unsafe { GetCurrentThreadId() });
}

fn process_class() -> u32 {
    // SAFETY: the current-process pseudohandle is always valid.
    unsafe { GetPriorityClass(GetCurrentProcess()) }
}

fn set_process_class(class: u32) -> bool {
    // SAFETY: the current-process pseudohandle is always valid.
    unsafe { SetPriorityClass(GetCurrentProcess(), class) != 0 }
}

fn set_thread_priority(thread: u32, priority: i32) {
    // SAFETY: the id belongs to a live thread of this process; OpenThread
    // returns an owned handle or null.
    let handle = OwnedHandle(unsafe { OpenThread(THREAD_SET_LIMITED_INFORMATION, 0, thread) });
    if !handle.0.is_null() {
        // SAFETY: the handle is live and has the access this call needs.
        unsafe { SetThreadPriority(handle.0, priority) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};

    #[test]
    fn recordings_raise_the_process_but_not_background_threads() {
        fn priority() -> i32 {
            // SAFETY: the current-thread pseudohandle is always valid.
            unsafe { GetThreadPriority(GetCurrentThread()) }
        }
        if process_class() != NORMAL_PRIORITY_CLASS {
            return; // The test runner was started at another priority.
        }
        let (ask, asked) = std::sync::mpsc::channel::<()>();
        let (tell, told) = std::sync::mpsc::channel();
        let early = std::thread::spawn(move || {
            background_thread_started();
            for () in asked {
                tell.send(priority()).unwrap();
            }
            background_thread_stopping();
        });
        let background = || { ask.send(()).unwrap(); told.recv().unwrap() };
        assert_eq!(background(), THREAD_PRIORITY_NORMAL);

        let first = RecordingPriority::raise();
        let second = RecordingPriority::raise(); // A restart overlaps the old recorder.
        assert_eq!(process_class(), ABOVE_NORMAL_PRIORITY_CLASS);
        assert_eq!((background(), priority()), (THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL));
        std::thread::spawn(|| {
            background_thread_started();
            assert_eq!(priority(), THREAD_PRIORITY_LOWEST, "started during a recording");
            background_thread_stopping();
        })
        .join()
        .unwrap();

        drop(first);
        assert_eq!(process_class(), ABOVE_NORMAL_PRIORITY_CLASS);
        drop(second);
        assert_eq!((process_class(), background()), (NORMAL_PRIORITY_CLASS, THREAD_PRIORITY_NORMAL));

        set_process_class(ABOVE_NORMAL_PRIORITY_CLASS);
        drop(RecordingPriority::raise());
        assert_eq!(process_class(), ABOVE_NORMAL_PRIORITY_CLASS, "a chosen priority is kept");
        set_process_class(NORMAL_PRIORITY_CLASS);
        drop(ask);
        early.join().unwrap();
    }
}

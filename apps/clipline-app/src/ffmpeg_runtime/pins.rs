//! Hashing the managed FFmpeg tree reads about 140 MB, and every launch needs
//! that proof. While launches keep coming, hold the hashed files open without
//! write or delete sharing: Windows then refuses to modify, rename or replace
//! them, so the earlier hash still describes the bytes about to run.

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

use super::{ManagedRuntimeInfo, ManagedVerification};

/// Idle pins are released so another process can repair or remove the tree.
const IDLE_RELEASE: Duration = Duration::from_secs(60);

/// Files opened while verifying one tree.
#[derive(Default)]
pub(super) struct HeldFiles {
    files: Vec<(String, File)>,
    /// Another process had a file open in a way that cannot be locked out.
    shared: bool,
}

impl HeldFiles {
    pub(super) fn open(&mut self, dir: &Path, name: &str) -> std::io::Result<&mut File> {
        let path = dir.join(name);
        let file = match OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(&path) {
            Ok(file) => file,
            Err(_) => {
                self.shared = true;
                File::open(&path)?
            }
        };
        self.files.push((name.to_owned(), file));
        Ok(&mut self.files.last_mut().expect("just pushed").1)
    }
}

struct PinnedTree {
    dir: PathBuf,
    info: ManagedRuntimeInfo,
    files: Vec<(String, same_file::Handle)>,
    last_used: Instant,
}

impl PinnedTree {
    fn new(dir: &Path, info: &ManagedRuntimeInfo, held: HeldFiles) -> Option<Self> {
        if held.shared {
            return None;
        }
        let files = held
            .files
            .into_iter()
            .map(|(name, file)| Some((name, same_file::Handle::from_file(file).ok()?)))
            .collect::<Option<_>>()?;
        Some(Self { dir: dir.to_owned(), info: info.clone(), files, last_used: Instant::now() })
    }

    /// The path still leads to the held files, with nothing planted beside them.
    fn still_current(&self, dir: &Path) -> bool {
        if self.dir != dir {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir) else { return false };
        for entry in entries {
            let Ok(entry) = entry else { return false };
            let name = entry.file_name();
            let known = name.eq_ignore_ascii_case("README.md")
                || self.files.iter().any(|(held, _)| name == held.as_str());
            if !known || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                return false;
            }
        }
        self.files
            .iter()
            .all(|(name, held)| same_file::Handle::from_path(dir.join(name)).is_ok_and(|now| now == *held))
    }
}

#[derive(Default)]
struct State {
    tree: Option<PinnedTree>,
    suspended: usize,
    releasing: bool,
}

pub(super) struct RuntimePins(Mutex<State>);

static PINS: RuntimePins = RuntimePins::new();

impl RuntimePins {
    const fn new() -> Self {
        Self(Mutex::new(State { tree: None, suspended: 0, releasing: false }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Concurrent launches wait for one verification instead of repeating it.
    fn check(
        &'static self,
        dir: &Path,
        idle: Duration,
        verify: impl FnOnce() -> Result<(ManagedRuntimeInfo, HeldFiles), super::ManagedRuntimeVerifyError>,
    ) -> ManagedVerification {
        let mut state = self.lock();
        if let Some(tree) = state.tree.as_mut().filter(|tree| tree.still_current(dir)) {
            tree.last_used = Instant::now();
            return Ok(tree.info.clone());
        }
        state.tree = None;
        let (info, held) = verify()?;
        if state.suspended == 0 && (state.releasing || self.start_release(idle)) {
            state.releasing = true;
            state.tree = PinnedTree::new(dir, &info, held);
        }
        Ok(info)
    }

    fn start_release(&'static self, idle: Duration) -> bool {
        std::thread::Builder::new()
            .name("clipline-ffmpeg-unpin".into())
            .spawn(move || {
                let mut wait = idle;
                loop {
                    std::thread::sleep(wait);
                    let mut state = self.lock();
                    let used = state.tree.as_ref().map(|tree| tree.last_used.elapsed());
                    match used {
                        Some(used) if used < idle => wait = idle - used,
                        _ => {
                            state.tree = None;
                            state.releasing = false;
                            return;
                        }
                    }
                }
            })
            .is_ok()
    }

    fn suspend(&'static self) -> PinsSuspended {
        let mut state = self.lock();
        state.tree = None;
        state.suspended += 1;
        PinsSuspended(self)
    }
}

/// While alive, nothing holds the runtime tree open, so it can be renamed.
#[must_use]
pub(crate) struct PinsSuspended(&'static RuntimePins);

impl Drop for PinsSuspended {
    fn drop(&mut self) {
        self.0.lock().suspended -= 1;
    }
}

/// Release the tree for a swap. Take this inside `publish_when_idle`, where no
/// other launch can verify or run FFmpeg.
pub(crate) fn suspend() -> PinsSuspended {
    PINS.suspend()
}

pub(super) fn check(
    dir: &Path,
    verify: impl FnOnce() -> Result<(ManagedRuntimeInfo, HeldFiles), super::ManagedRuntimeVerifyError>,
) -> ManagedVerification {
    PINS.check(dir, IDLE_RELEASE, verify)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg_runtime::ManagedRuntimeVerifyError;
    use clipline_test_utils::TestDir;
    use std::cell::Cell;

    struct Fixture {
        pins: &'static RuntimePins,
        dir: TestDir,
        verified: Cell<usize>,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let dir = TestDir::new("clipline-ffmpeg-pins", label);
            fs::create_dir(dir.path().join("ffmpeg")).unwrap();
            for name in ["ffmpeg.exe", "avcodec.dll"] {
                fs::write(dir.path().join("ffmpeg").join(name), name).unwrap();
            }
            Self { pins: Box::leak(Box::new(RuntimePins::new())), dir, verified: Cell::new(0) }
        }

        fn tree(&self) -> PathBuf {
            self.dir.path().join("ffmpeg")
        }

        fn check(&self, idle: Duration) -> bool {
            let dir = self.tree();
            self.pins
                .check(&dir, idle, || {
                    self.verified.set(self.verified.get() + 1);
                    if fs::read_dir(&dir).unwrap().count() != 2 {
                        return Err(ManagedRuntimeVerifyError::UnexpectedFile { name: "extra".into() });
                    }
                    let mut held = HeldFiles::default();
                    held.open(&dir, "ffmpeg.exe")?;
                    held.open(&dir, "avcodec.dll")?;
                    let info = ManagedRuntimeInfo {
                        superseded: false,
                        dir: dir.clone(),
                        ffmpeg_exe: dir.join("ffmpeg.exe"),
                        release_tag: String::new(),
                        archive_sha256: String::new(),
                        manifest_sha256: String::new(),
                    };
                    Ok((info, held))
                })
                .is_ok()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Pinned files cannot be deleted, so release them before `dir` cleans up.
            drop(self.pins.suspend());
        }
    }

    const LONG: Duration = Duration::from_secs(600);

    #[test]
    fn pinned_files_cannot_change_and_skip_repeated_hashing() {
        let f = Fixture::new("reuse");
        assert!(f.check(LONG) && f.check(LONG));
        assert_eq!(f.verified.get(), 1);
        assert!(fs::write(f.tree().join("avcodec.dll"), "evil").is_err());
        assert!(fs::remove_file(f.tree().join("avcodec.dll")).is_err());
        assert!(fs::rename(f.tree().join("avcodec.dll"), f.tree().join("old.dll")).is_err());
        assert!(fs::rename(f.tree(), f.dir.path().join("moved")).is_err());
        let dir = f.dir.path().to_owned();
        drop(f);
        assert!(!dir.exists(), "the fixture must release its pins before cleanup");
    }

    #[test]
    fn a_planted_library_forces_verification_to_reject_the_tree() {
        let f = Fixture::new("planted");
        assert!(f.check(LONG));
        fs::write(f.tree().join("version.dll"), "evil").unwrap();
        assert!(!f.check(LONG));
        assert_eq!(f.verified.get(), 2);
    }

    #[test]
    fn a_file_open_for_writing_is_verified_on_every_launch() {
        let f = Fixture::new("writer");
        let _writer = OpenOptions::new().append(true).open(f.tree().join("avcodec.dll")).unwrap();
        assert!(f.check(LONG) && f.check(LONG));
        assert_eq!(f.verified.get(), 2);
    }

    #[test]
    fn suspension_frees_the_tree_and_does_not_pin_during_the_swap() {
        let f = Fixture::new("suspend");
        assert!(f.check(LONG));
        let suspended = f.pins.suspend();
        // The installer runs the new copy, then may still roll it back.
        assert!(f.check(LONG));
        let moved = f.dir.path().join("moved");
        fs::rename(f.tree(), &moved).unwrap();
        fs::rename(&moved, f.tree()).unwrap();
        drop(suspended);
        assert!(f.check(LONG) && f.check(LONG));
        assert_eq!(f.verified.get(), 3);
    }

    #[test]
    fn idle_pins_are_released() {
        let f = Fixture::new("idle");
        assert!(f.check(Duration::from_millis(50)));
        let deadline = Instant::now() + Duration::from_secs(10);
        while f.pins.lock().tree.is_some() {
            assert!(Instant::now() < deadline, "pins outlived their idle limit");
            std::thread::sleep(Duration::from_millis(10));
        }
        fs::write(f.tree().join("avcodec.dll"), "repaired").unwrap();
    }
}

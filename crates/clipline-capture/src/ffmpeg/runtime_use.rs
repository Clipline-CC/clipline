//! Keep verified child launches and the managed runtime swap mutually exclusive.
//! The installer waits without preventing new launches during a long recording.
use std::ops::{Deref, DerefMut};
use std::process::Child;
use std::sync::{Condvar, LazyLock, Mutex, PoisonError};
use std::time::Duration;

static USAGE: LazyLock<RuntimeUse> = LazyLock::new(RuntimeUse::default);

#[derive(Default, Debug)]
struct RuntimeUse {
    active: Mutex<usize>,
    idle: Condvar,
}

#[derive(Debug)]
pub(super) struct Lease<'a>(&'a RuntimeUse);

impl RuntimeUse {
    fn acquire(&self) -> Lease<'_> {
        *self.active.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        Lease(self)
    }

    fn when_idle(
        &self,
        cancelled: &dyn Fn() -> bool,
        publish: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        while *active != 0 {
            if cancelled() {
                return Err("ffmpeg install cancelled".into());
            }
            (active, _) = self
                .idle
                .wait_timeout(active, Duration::from_millis(200))
                .unwrap_or_else(PoisonError::into_inner);
        }
        if cancelled() {
            return Err("ffmpeg install cancelled".into());
        }
        // Keep the lock across the final rename so no launch can verify the
        // old files and then spawn against a different or incomplete tree.
        publish()
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut active = self.0.active.lock().unwrap_or_else(PoisonError::into_inner);
        *active -= 1;
        if *active == 0 {
            self.0.idle.notify_all();
        }
    }
}

/// A child and its runtime lease. Callers reap the child before dropping it.
#[derive(Debug)]
pub struct VerifiedChild {
    pub(super) child: Child,
    pub(super) _lease: Lease<'static>,
}

impl Deref for VerifiedChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl DerefMut for VerifiedChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

pub(super) fn acquire() -> Lease<'static> {
    USAGE.acquire()
}

/// Swap between child lifetimes. The supplied bounded, integrity-checked probe
/// runs under the existing exclusive lock. Normal launch APIs would deadlock.
pub fn publish_when_idle(
    cancelled: &dyn Fn() -> bool,
    publish: impl FnOnce(&dyn Fn(&std::path::Path) -> bool) -> Result<(), String>,
) -> Result<(), String> {
    USAGE.when_idle(cancelled, || {
        publish(&|path| {
            matches!(
                super::candidate_while_locked(path),
                super::CandidateRun::Runs
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_waits_for_every_lease_and_excludes_new_spawns() {
        let usage = RuntimeUse::default();
        let first = usage.acquire();
        let second = usage.acquire();
        drop(first);
        std::thread::scope(|scope| {
            let (started, waiting) = std::sync::mpsc::channel();
            let usage = &usage;
            let task = scope.spawn(move || {
                usage.when_idle(
                    &|| {
                        started.send(()).unwrap();
                        false
                    },
                    || {
                        assert!(usage.active.try_lock().is_err());
                        Ok(())
                    },
                )
            });
            waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(!task.is_finished());
            drop(second);
            task.join().unwrap().unwrap();
        });
    }

    #[test]
    fn cancellation_while_busy_skips_the_swap() {
        let usage = RuntimeUse::default();
        let _lease = usage.acquire();
        assert!(
            usage
                .when_idle(&|| true, || panic!("must not publish"))
                .is_err()
        );
    }
}

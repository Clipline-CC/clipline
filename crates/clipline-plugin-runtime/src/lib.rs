//! Hardened, synchronous, deterministic JavaScript plugin runtime backed by
//! `boa_engine`.
//!
//! Security & determinism guarantees:
//! - Rejecting `ModuleLoader` (no `import(...)` or filesystem access).
//! - Deterministic `Date.now()` / `new Date()` driven by host `now_unix_ms`.
//! - Deterministic `Math.random()` reseeded per step from `(rng_seed, step_seq)`,
//!   so a restarted worker reproduces the same stream.
//! - No `unsafe`: sandbox natives are `fn` pointers over GC-traced context data.
//! - `WeakRef` and `FinalizationRegistry` removed; no `fetch`/`WebSocket`/`setTimeout`/`XMLHttpRequest`.
//! - Hand-rolled bounded `console.{log,warn,error}` (no `boa_runtime`).
//! - Strict synchronous execution: returning a `Promise` or enqueuing any
//!   microtask/promise job fails the step cleanly.

#![forbid(unsafe_code)]

mod engine;
mod sandbox;

pub use engine::{PluginRuntime, PluginStepResult, RuntimeConfig, StepInput};

/// Runs `work` with enough stack for the JavaScript parser. A nested but
/// ordinary plugin can need more than the 1 MiB of a Windows main thread.
pub fn with_engine_stack<T: Send>(work: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("plugin-engine".into())
            .stack_size(8 * 1024 * 1024)
            .spawn_scoped(scope, work)?;
        Ok(thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

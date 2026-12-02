//! Hardened, synchronous, deterministic JavaScript plugin runtime backed by
//! `boa_engine`.
//!
//! Security & determinism guarantees:
//! - Rejecting `ModuleLoader` (no `import(...)` or filesystem access).
//! - Deterministic `Date.now()` / `new Date()` driven by host `now_unix_ms`.
//! - Deterministic seeded `Math.random()`.
//! - `WeakRef` and `FinalizationRegistry` removed; no `fetch`/`WebSocket`/`setTimeout`/`XMLHttpRequest`.
//! - Hand-rolled bounded `console.{log,warn,error}` (no `boa_runtime`).
//! - Strict synchronous execution: returning a `Promise` or enqueuing any
//!   microtask/promise job fails the step cleanly.

mod console;
mod engine;

pub use engine::{PluginRuntime, PluginStepResult, RuntimeConfig, StepInput};

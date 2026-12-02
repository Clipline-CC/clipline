//! Host-owned sandbox state behind the deterministic `Date.now()`,
//! `Math.random()`, and bounded `console.{log,warn,error}` natives.
//!
//! The state is stored in the Boa context (`Context::insert_data`) as a
//! GC-traceable value and the natives are plain `fn` pointers that read it back,
//! so no closure has to be registered through Boa's `unsafe` closure API.

use std::cell::Cell;

use boa_engine::object::ObjectInitializer;
use boa_engine::prelude::{Finalize, JsData, Trace};
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsNativeError, JsResult, JsValue, NativeFunction};
use boa_gc::GcRefCell;
use clipline_plugin_protocol::{
    ConsoleEntry, ConsoleLevel, MAX_CONSOLE_ENTRIES_PER_STEP, MAX_CONSOLE_MESSAGE_BYTES,
};

const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

#[derive(Trace, Finalize, JsData)]
struct SandboxState {
    clock_ms: Cell<Option<i64>>,
    rng: Cell<Option<u64>>,
    /// `(level, message)`; `ConsoleLevel` is not GC-traceable, so it is stored
    /// as its index.
    console: GcRefCell<Vec<(u8, String)>>,
}

fn sandbox(ctx: &Context) -> JsResult<&SandboxState> {
    ctx.get_data::<SandboxState>().ok_or_else(|| {
        JsNativeError::error()
            .with_message("Clipline sandbox state is not installed")
            .into()
    })
}

fn splitmix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Random-stream position for a step: a pure function of the session seed and
/// the host's step sequence, so it survives worker restarts.
fn rng_state_for(rng_seed: u64, step_seq: u64) -> u64 {
    let seed = if rng_seed == 0 {
        GOLDEN_GAMMA
    } else {
        rng_seed
    };
    splitmix64(seed ^ splitmix64(step_seq.wrapping_add(GOLDEN_GAMMA)))
}

/// Register the sandbox state and the global `console` object.
pub(crate) fn install(context: &mut Context, now_unix_ms: i64, rng_seed: u64) -> JsResult<()> {
    context.insert_data(SandboxState {
        clock_ms: Cell::new(Some(now_unix_ms)),
        rng: Cell::new(Some(rng_state_for(rng_seed, 0))),
        console: GcRefCell::new(Vec::new()),
    });

    let console_obj = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(console_log),
            js_string!("log"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(console_warn),
            js_string!("warn"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(console_error),
            js_string!("error"),
            0,
        )
        .build();
    context.register_global_property(
        js_string!("console"),
        console_obj,
        Attribute::WRITABLE | Attribute::CONFIGURABLE,
    )
}

/// Native backing `Date.now()` / `new Date()`.
pub(crate) fn host_now_fn() -> NativeFunction {
    NativeFunction::from_fn_ptr(host_now)
}

/// Native backing `Math.random()`.
pub(crate) fn host_random_fn() -> NativeFunction {
    NativeFunction::from_fn_ptr(host_random)
}

/// Pin the clock, reseed the random stream, and clear console capture before a
/// step runs.
pub(crate) fn begin_step(
    ctx: &Context,
    now_unix_ms: i64,
    rng_seed: u64,
    step_seq: u64,
) -> Result<(), String> {
    let state = sandbox(ctx).map_err(|e| e.to_string())?;
    state.clock_ms.set(Some(now_unix_ms));
    state.rng.set(Some(rng_state_for(rng_seed, step_seq)));
    state.console.borrow_mut().clear();
    Ok(())
}

/// Clear console capture (e.g. after bundle evaluation, before `init()`).
pub(crate) fn clear_console(ctx: &Context) {
    if let Ok(state) = sandbox(ctx) {
        state.console.borrow_mut().clear();
    }
}

/// Drain captured console entries.
pub(crate) fn take_console(ctx: &Context) -> Vec<ConsoleEntry> {
    let Ok(state) = sandbox(ctx) else {
        return Vec::new();
    };
    std::mem::take(&mut *state.console.borrow_mut())
        .into_iter()
        .map(|(level, message)| ConsoleEntry {
            level: level_from_index(level),
            message,
        })
        .collect()
}

fn host_now(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ms = sandbox(ctx)?.clock_ms.get().unwrap_or(0);
    Ok(JsValue::from(ms as f64))
}

fn host_random(_this: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let state = sandbox(ctx)?;
    // SplitMix64 step -> 53-bit IEEE-754 uniform float in [0, 1).
    let z = state
        .rng
        .get()
        .unwrap_or(GOLDEN_GAMMA)
        .wrapping_add(GOLDEN_GAMMA);
    state.rng.set(Some(z));
    let bits = splitmix64(z) >> 11;
    Ok(JsValue::from((bits as f64) * (1.0 / ((1u64 << 53) as f64))))
}

fn console_log(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    capture(ConsoleLevel::Log, this, args, ctx)
}

fn console_warn(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    capture(ConsoleLevel::Warn, this, args, ctx)
}

fn console_error(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    capture(ConsoleLevel::Error, this, args, ctx)
}

fn capture(
    level: ConsoleLevel,
    _this: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    if sandbox(ctx)?.console.borrow().len() >= MAX_CONSOLE_ENTRIES_PER_STEP {
        return Ok(JsValue::undefined());
    }
    let mut parts = Vec::with_capacity(args.len());
    for arg in args {
        let text = arg
            .to_string(ctx)
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_else(|_| "<unprintable>".into());
        parts.push(text);
    }
    let message = truncate_utf8(&parts.join(" "), MAX_CONSOLE_MESSAGE_BYTES);
    let state = sandbox(ctx)?;
    let mut entries = state.console.borrow_mut();
    // Re-check: an argument's toString() may itself have logged.
    if entries.len() < MAX_CONSOLE_ENTRIES_PER_STEP {
        entries.push((level_index(level), message));
    }
    Ok(JsValue::undefined())
}

fn level_index(level: ConsoleLevel) -> u8 {
    match level {
        ConsoleLevel::Log => 0,
        ConsoleLevel::Warn => 1,
        ConsoleLevel::Error => 2,
    }
}

fn level_from_index(index: u8) -> ConsoleLevel {
    match index {
        1 => ConsoleLevel::Warn,
        2 => ConsoleLevel::Error,
        _ => ConsoleLevel::Log,
    }
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_stream_position_depends_only_on_seed_and_step_sequence() {
        assert_eq!(rng_state_for(42, 7), rng_state_for(42, 7));
        assert_ne!(rng_state_for(42, 7), rng_state_for(42, 8));
        assert_ne!(rng_state_for(42, 7), rng_state_for(43, 7));
        assert_eq!(rng_state_for(0, 3), rng_state_for(GOLDEN_GAMMA, 3));
    }
}

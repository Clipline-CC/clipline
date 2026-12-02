//! Bounded hand-rolled `console.{log,warn,error}` capture (no `boa_runtime`).

use std::cell::RefCell;
use std::rc::Rc;

use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, JsResult, JsValue, NativeFunction};
use clipline_plugin_protocol::{
    ConsoleEntry, ConsoleLevel, MAX_CONSOLE_ENTRIES_PER_STEP, MAX_CONSOLE_MESSAGE_BYTES,
};

#[derive(Default, Clone)]
pub(crate) struct ConsoleCapture {
    entries: Rc<RefCell<Vec<ConsoleEntry>>>,
}

impl ConsoleCapture {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn clear(&self) {
        self.entries.borrow_mut().clear();
    }

    pub(crate) fn take(&self) -> Vec<ConsoleEntry> {
        std::mem::take(&mut *self.entries.borrow_mut())
    }

    pub(crate) fn install(&self, context: &mut Context) -> JsResult<()> {
        let log_fn = make_console_fn(self.entries.clone(), ConsoleLevel::Log);
        let warn_fn = make_console_fn(self.entries.clone(), ConsoleLevel::Warn);
        let error_fn = make_console_fn(self.entries.clone(), ConsoleLevel::Error);

        let console_obj = ObjectInitializer::new(context)
            .function(log_fn, js_string!("log"), 0)
            .function(warn_fn, js_string!("warn"), 0)
            .function(error_fn, js_string!("error"), 0)
            .build();

        context.register_global_property(
            js_string!("console"),
            console_obj,
            Attribute::WRITABLE | Attribute::CONFIGURABLE,
        )?;
        Ok(())
    }
}

fn make_console_fn(
    entries: Rc<RefCell<Vec<ConsoleEntry>>>,
    level: ConsoleLevel,
) -> NativeFunction {
    // SAFETY: `entries` holds no `Gc` pointers and is never traced by Boa's GC.
    unsafe {
        NativeFunction::from_closure(move |_this, args, ctx| {
            if entries.borrow().len() >= MAX_CONSOLE_ENTRIES_PER_STEP {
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
            let joined = parts.join(" ");
            let message = truncate_utf8(&joined, MAX_CONSOLE_MESSAGE_BYTES);
            entries.borrow_mut().push(ConsoleEntry { level, message });
            Ok(JsValue::undefined())
        })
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

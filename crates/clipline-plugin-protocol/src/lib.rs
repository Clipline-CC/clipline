//! Neutral protocol definitions, plugin ID validation, and bounded pre-newline
//! JSONL framing shared between the Clipline host and `clipline-plugin-host`.

pub mod framing;
pub mod ids;
pub mod messages;

pub use framing::{
    read_bounded_line, write_bounded_line, FrameError, MAX_INIT_FRAME_BYTES, MAX_STEP_FRAME_BYTES,
};
pub use ids::validate_plugin_id;
pub use messages::{
    encode_init_frame, encode_step_frame, validate_hello, validate_ready, validate_step_result,
    ConsoleEntry, ConsoleLevel, HostMessage, StepOutputOp, WorkerMessage, MAX_BUNDLE_BYTES,
    MAX_CONSOLE_ENTRIES_PER_STEP, MAX_CONSOLE_MESSAGE_BYTES, MAX_EVENT_BYTES,
    MAX_OUTPUTS_PER_STEP, MAX_STATE_BYTES, PROTOCOL_VERSION,
};

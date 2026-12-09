//! Hardened Boa execution engine for Clipline plugins.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use boa_engine::builtins::promise::Promise;
use boa_engine::context::ContextBuilder;
use boa_engine::job::{Job, JobExecutor};
use boa_engine::module::{Module, ModuleLoader, Referrer};
use boa_engine::object::JsObject;
use boa_engine::property::Attribute;
use boa_engine::vm::RuntimeLimits;
use boa_engine::{js_string, Context, JsNativeError, JsResult, JsString, JsValue, Source};
use clipline_plugin_protocol::{
    ConsoleEntry, StepOutputOp, MAX_BUNDLE_BYTES, MAX_EVENT_BYTES, MAX_OUTPUTS_PER_STEP,
    MAX_STATE_BYTES,
};
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::sandbox;

struct RejectingModuleLoader;

impl ModuleLoader for RejectingModuleLoader {
    async fn load_imported_module(
        self: Rc<Self>,
        _referrer: Referrer,
        _specifier: JsString,
        _context: &RefCell<&mut Context>,
    ) -> JsResult<Module> {
        Err(JsNativeError::error()
            .with_message("module imports are disabled in Clipline plugins")
            .into())
    }
}

#[derive(Default)]
struct StrictSyncJobExecutor {
    enqueued: Cell<usize>,
}

impl StrictSyncJobExecutor {
    fn reset(&self) {
        self.enqueued.set(0);
    }

    fn count(&self) -> usize {
        self.enqueued.get()
    }
}

impl JobExecutor for StrictSyncJobExecutor {
    fn enqueue_job(self: Rc<Self>, _job: Job, _context: &mut Context) {
        self.enqueued.set(self.enqueued.get().saturating_add(1));
    }

    fn run_jobs(self: Rc<Self>, _context: &mut Context) -> JsResult<()> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RuntimeConfig {
    pub recursion_limit: usize,
    pub stack_size_limit: usize,
    pub backtrace_limit: usize,
    /// Optional loop iteration cap (`None` disables the engine-side loop limit,
    /// e.g. when testing the external process watchdog against an infinite loop).
    pub loop_iteration_limit: Option<u64>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            recursion_limit: 256,
            stack_size_limit: 8 * 1024,
            backtrace_limit: 20,
            loop_iteration_limit: Some(50_000_000),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StepInput<'a> {
    pub now_unix_ms: i64,
    /// Monotonic step sequence owned by the host (the supervisor's `req_id`).
    /// `Math.random()` is reseeded from `(rng_seed, step_seq)` at the start of
    /// every step, so a respawned worker reproduces the same random stream.
    pub step_seq: u64,
    pub obs_recording_s: f64,
    pub telemetry_dropped: bool,
    pub state_json: &'a str,
    pub event_json: &'a str,
}

#[derive(Debug, Clone)]
pub struct PluginStepResult {
    pub state_json: Box<RawValue>,
    pub outputs: Vec<StepOutputOp>,
    pub console: Vec<ConsoleEntry>,
}

pub struct PluginRuntime {
    context: Context,
    job_executor: Rc<StrictSyncJobExecutor>,
    rng_seed: u64,
    initial_state_json: Box<RawValue>,
    init_console: Vec<ConsoleEntry>,
}

const SANDBOX_BOOTSTRAP_JS: &str = r#"
(function (hostNowMs, hostRandom) {
  "use strict";
  const RealDate = globalThis.Date;
  function DeterministicDate(...args) {
    if (new.target) {
      if (args.length === 0) {
        return new RealDate(hostNowMs());
      }
      return new RealDate(...args);
    }
    return new RealDate(hostNowMs()).toString();
  }
  DeterministicDate.prototype = RealDate.prototype;
  DeterministicDate.now = function () {
    return hostNowMs();
  };
  DeterministicDate.parse = RealDate.parse.bind(RealDate);
  DeterministicDate.UTC = RealDate.UTC.bind(RealDate);
  Object.defineProperty(globalThis, "Date", {
    value: DeterministicDate,
    writable: false,
    enumerable: false,
    configurable: false,
  });

  Object.defineProperty(Math, "random", {
    value: function () {
      return hostRandom();
    },
    writable: false,
    enumerable: false,
    configurable: false,
  });

  try { delete globalThis.WeakRef; } catch (_) {}
  try { delete globalThis.FinalizationRegistry; } catch (_) {}
})
"#;

const INVOKER_HELPER_JS: &str = r#"
(function () {
  "use strict";
  let activePlugin = null;
  globalThis.__cliplineInit = function (pluginId, pluginVersion, settingsJson) {
    if (typeof globalThis.createPlugin !== "function") {
      throw new Error("plugin bundle must define global function createPlugin(ctx)");
    }
    const settings = JSON.parse(settingsJson);
    const plugin = globalThis.createPlugin({
      pluginId,
      pluginVersion,
      settings,
    });
    if (!plugin || typeof plugin.step !== "function") {
      throw new Error("createPlugin(ctx) must return an object with step(state, event, meta)");
    }
    activePlugin = plugin;
    let initialState = {};
    if (typeof plugin.init === "function") {
      const res = plugin.init(settings);
      if (res && typeof res.then === "function") {
        throw new Error("plugin init() must be synchronous and must not return a Promise");
      }
      if (res !== undefined) {
        initialState = res;
      }
    }
    const encoded = JSON.stringify(initialState);
    if (typeof encoded !== "string") {
      throw new Error("plugin init() must return JSON-serializable state");
    }
    return encoded;
  };

  globalThis.__cliplineStep = function (stateJson, eventJson, nowUnixMs, obsRecordingS, telemetryDropped) {
    if (!activePlugin) {
      throw new Error("plugin is not initialized");
    }
    const state = JSON.parse(stateJson);
    const event = JSON.parse(eventJson);
    const out = activePlugin.step(state, event, {
      now_unix_ms: nowUnixMs,
      obs_recording_s: obsRecordingS,
      telemetry_dropped: telemetryDropped,
    });
    if (out && typeof out.then === "function") {
      throw new Error("plugin step() must be synchronous and must not return a Promise");
    }
    if (!out || typeof out !== "object") {
      throw new Error("plugin step() must return an object { state, outputs }");
    }
    const nextState = out.state === undefined ? state : out.state;
    const outputs = out.outputs === undefined ? [] : out.outputs;
    if (!Array.isArray(outputs)) {
      throw new Error("plugin step() outputs must be an array");
    }
    return JSON.stringify({ state: nextState, outputs });
  };
})();
"#;

impl PluginRuntime {
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        plugin_id: &str,
        plugin_version: &str,
        bundle_js: &str,
        settings_json: &str,
        now_unix_ms: i64,
        rng_seed: u64,
        config: RuntimeConfig,
    ) -> Result<Self, String> {
        Self::load_with_console(
            plugin_id,
            plugin_version,
            bundle_js,
            settings_json,
            now_unix_ms,
            rng_seed,
            config,
        )
        .map_err(|(err, _)| err)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn load_with_console(
        plugin_id: &str,
        plugin_version: &str,
        bundle_js: &str,
        settings_json: &str,
        now_unix_ms: i64,
        rng_seed: u64,
        config: RuntimeConfig,
    ) -> Result<Self, (String, Vec<ConsoleEntry>)> {
        if bundle_js.len() > MAX_BUNDLE_BYTES {
            return Err((
                format!(
                    "plugin bundle size {} exceeds {MAX_BUNDLE_BYTES}-byte limit",
                    bundle_js.len()
                ),
                Vec::new(),
            ));
        }

        let job_executor = Rc::new(StrictSyncJobExecutor::default());
        let mut context = ContextBuilder::new()
            .module_loader(Rc::new(RejectingModuleLoader))
            .job_executor(job_executor.clone())
            .build()
            .map_err(|e| (format!("create Boa context: {e}"), Vec::new()))?;

        let mut limits = RuntimeLimits::default();
        limits.set_recursion_limit(config.recursion_limit);
        limits.set_stack_size_limit(config.stack_size_limit);
        limits.set_backtrace_limit(config.backtrace_limit);
        match config.loop_iteration_limit {
            Some(cap) => limits.set_loop_iteration_limit(cap),
            None => limits.disable_loop_iteration_limit(),
        }
        context.set_runtime_limits(limits);

        sandbox::install(&mut context, now_unix_ms, rng_seed)
            .map_err(|e| (format!("install sandbox: {e}"), Vec::new()))?;
        install_determinism_and_hardening(&mut context).map_err(|e| (e, Vec::new()))?;

        context
            .eval(Source::from_bytes(INVOKER_HELPER_JS))
            .map_err(|e| (format!("install plugin invoker: {e}"), Vec::new()))?;

        job_executor.reset();
        sandbox::clear_console(&context);

        let eval_val = context
            .eval(Source::from_bytes(bundle_js))
            .map_err(|e| (format!("evaluate plugin bundle: {e}"), sandbox::take_console(&context)))?;
        if let Err(err) = ensure_sync_clean(&eval_val, &job_executor, "bundle evaluation") {
            return Err((err, sandbox::take_console(&context)));
        }

        let init_fn = match get_global_fn(&mut context, "__cliplineInit") {
            Ok(f) => f,
            Err(err) => return Err((err, sandbox::take_console(&context))),
        };
        let init_args = [
            JsValue::from(js_string!(plugin_id)),
            JsValue::from(js_string!(plugin_version)),
            JsValue::from(js_string!(settings_json)),
        ];
        let init_res = init_fn
            .call(&JsValue::undefined(), &init_args, &mut context)
            .map_err(|e| (format!("plugin init failed: {e}"), sandbox::take_console(&context)))?;
        if let Err(err) = ensure_sync_clean(&init_res, &job_executor, "init()") {
            return Err((err, sandbox::take_console(&context)));
        }

        let init_console = sandbox::take_console(&context);

        let state_str = match init_res.as_string() {
            Some(s) => s.to_std_string_escaped(),
            None => return Err(("plugin init did not return JSON string".to_string(), init_console)),
        };
        if state_str.len() > MAX_STATE_BYTES {
            return Err((
                format!(
                    "initial state size {} exceeds {MAX_STATE_BYTES}-byte limit",
                    state_str.len()
                ),
                init_console,
            ));
        }
        let initial_state_json = RawValue::from_string(state_str)
            .map_err(|e| (format!("initial state is not valid JSON: {e}"), init_console.clone()))?;

        Ok(Self {
            context,
            job_executor,
            rng_seed,
            initial_state_json,
            init_console,
        })
    }

    pub fn initial_state_json(&self) -> &RawValue {
        self.initial_state_json.as_ref()
    }

    pub fn init_console(&self) -> &[ConsoleEntry] {
        &self.init_console
    }

    pub fn step(&mut self, input: StepInput<'_>) -> Result<PluginStepResult, String> {
        if input.state_json.len() > MAX_STATE_BYTES {
            return Err(format!(
                "step state size {} exceeds {MAX_STATE_BYTES}-byte limit",
                input.state_json.len()
            ));
        }
        if input.event_json.len() > MAX_EVENT_BYTES {
            return Err(format!(
                "step event size {} exceeds {MAX_EVENT_BYTES}-byte limit",
                input.event_json.len()
            ));
        }

        sandbox::begin_step(
            &self.context,
            input.now_unix_ms,
            self.rng_seed,
            input.step_seq,
        )?;
        self.job_executor.reset();

        let step_fn = get_global_fn(&mut self.context, "__cliplineStep")?;
        let args = [
            JsValue::from(js_string!(input.state_json)),
            JsValue::from(js_string!(input.event_json)),
            JsValue::from(input.now_unix_ms as f64),
            JsValue::from(input.obs_recording_s),
            JsValue::from(input.telemetry_dropped),
        ];
        let step_res = step_fn
            .call(&JsValue::undefined(), &args, &mut self.context)
            .map_err(|e| format!("plugin step failed: {e}"))?;
        ensure_sync_clean(&step_res, &self.job_executor, "step()")?;

        let raw_envelope = step_res
            .as_string()
            .ok_or_else(|| "plugin step did not return JSON string".to_string())?
            .to_std_string_escaped();

        #[derive(Deserialize)]
        struct StepEnvelope {
            state: Box<RawValue>,
            outputs: Vec<StepOutputOp>,
        }
        let envelope: StepEnvelope = serde_json::from_str(&raw_envelope)
            .map_err(|e| format!("parse plugin step output: {e}"))?;

        if envelope.state.get().len() > MAX_STATE_BYTES {
            return Err(format!(
                "step returned state of {} bytes, exceeding {MAX_STATE_BYTES}-byte limit",
                envelope.state.get().len()
            ));
        }
        if envelope.outputs.len() > MAX_OUTPUTS_PER_STEP {
            return Err(format!(
                "step returned {} outputs, exceeding {MAX_OUTPUTS_PER_STEP} limit",
                envelope.outputs.len()
            ));
        }

        Ok(PluginStepResult {
            state_json: envelope.state,
            outputs: envelope.outputs,
            console: sandbox::take_console(&self.context),
        })
    }

    pub fn take_console(&self) -> Vec<ConsoleEntry> {
        sandbox::take_console(&self.context)
    }
}

fn install_determinism_and_hardening(context: &mut Context) -> Result<(), String> {
    let now_fn = sandbox::host_now_fn();
    let rand_fn = sandbox::host_random_fn();

    let bootstrap_fn = context
        .eval(Source::from_bytes(SANDBOX_BOOTSTRAP_JS))
        .map_err(|e| format!("evaluate sandbox bootstrap: {e}"))?;
    let bootstrap_obj = bootstrap_fn
        .as_callable()
        .ok_or_else(|| "sandbox bootstrap did not return a function".to_string())?;
    let now_obj = now_fn.to_js_function(context.realm());
    let rand_obj = rand_fn.to_js_function(context.realm());
    bootstrap_obj
        .call(
            &JsValue::undefined(),
            &[JsValue::from(now_obj), JsValue::from(rand_obj)],
            context,
        )
        .map_err(|e| format!("apply sandbox bootstrap: {e}"))?;

    // Hide internal bootstrap names from enumeration.
    let _ = context.register_global_property(
        js_string!("__cliplineSandbox"),
        JsValue::undefined(),
        Attribute::empty(),
    );
    Ok(())
}

fn get_global_fn(context: &mut Context, name: &str) -> Result<JsObject, String> {
    let val = context
        .global_object()
        .get(js_string!(name), context)
        .map_err(|e| format!("lookup {name}: {e}"))?;
    val.as_callable()
        .ok_or_else(|| format!("global {name} is not callable"))
}

fn ensure_sync_clean(
    value: &JsValue,
    executor: &StrictSyncJobExecutor,
    phase: &str,
) -> Result<(), String> {
    if value.as_object().is_some_and(|obj| obj.is::<Promise>()) {
        return Err(format!("{phase} must not return a Promise"));
    }
    if executor.count() > 0 {
        return Err(format!(
            "{phase} enqueued {} async/promise job(s); plugins must be strictly synchronous",
            executor.count()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_plugin_protocol::ConsoleLevel;

    fn load_plugin(bundle: &str) -> Result<PluginRuntime, String> {
        PluginRuntime::load(
            "test_plugin",
            "1.0.0",
            bundle,
            "{}",
            1_700_000_000_000,
            12345,
            RuntimeConfig::default(),
        )
    }

    #[test]
    fn loads_and_steps_pure_synchronous_es2020_plugin_with_bounded_console() {
        let bundle = r#"
            function createPlugin(ctx) {
                return {
                    init() { return { count: 0 }; },
                    step(state, event, meta) {
                        console.log("saw", event.kind, meta.obs_recording_s);
                        console.warn("warn-msg");
                        const next = { count: state.count + 1 };
                        return {
                            state: next,
                            outputs: [
                                { op: "start_match" },
                                {
                                    op: "upsert_marker",
                                    id: "m-" + next.count,
                                    kind: "kill",
                                    importance: 7,
                                    involves_local_player: true
                                }
                            ]
                        };
                    }
                };
            }
        "#;
        let mut rt = load_plugin(bundle).unwrap();
        assert_eq!(rt.initial_state_json().get(), r#"{"count":0}"#);

        let res = rt
            .step(StepInput {
                now_unix_ms: 1_700_000_001_000,
                step_seq: 1,
                obs_recording_s: 4.5,
                telemetry_dropped: false,
                state_json: r#"{"count":0}"#,
                event_json: r#"{"kind":"kill"}"#,
            })
            .unwrap();
        assert_eq!(res.state_json.get(), r#"{"count":1}"#);
        assert_eq!(res.outputs.len(), 2);
        assert!(matches!(
            res.outputs[1],
            StepOutputOp::UpsertMarker {
                importance: Some(7),
                involves_local_player: Some(true),
                ..
            }
        ));
        assert_eq!(res.console.len(), 2);
        assert_eq!(res.console[0].level, ConsoleLevel::Log);
        assert_eq!(res.console[0].message, "saw kill 4.5");
        assert_eq!(res.console[1].level, ConsoleLevel::Warn);
    }

    #[test]
    fn sandbox_blocks_imports_removes_weakref_stubs_date_and_random_and_lacks_web_apis() {
        let bundle = r#"
            function createPlugin() {
                return {
                    init() { return {}; },
                    step(state, event) {
                        const d0 = Date.now();
                        const d1 = new Date().getTime();
                        const r0 = Math.random();
                        const r1 = Math.random();
                        const missing = [
                            typeof fetch,
                            typeof WebSocket,
                            typeof setTimeout,
                            typeof XMLHttpRequest,
                            typeof WeakRef,
                            typeof FinalizationRegistry,
                        ];
                        return {
                            state: { d0, d1, r0, r1, missing },
                            outputs: [],
                        };
                    }
                };
            }
        "#;
        let mut rt1 = load_plugin(bundle).unwrap();
        let mut rt2 = load_plugin(bundle).unwrap();
        let r1 = rt1
            .step(StepInput {
                now_unix_ms: 1_700_000_123_456,
                step_seq: 1,
                obs_recording_s: 1.0,
                telemetry_dropped: false,
                state_json: "{}",
                event_json: "{}",
            })
            .unwrap();
        let r2 = rt2
            .step(StepInput {
                now_unix_ms: 1_700_000_123_456,
                step_seq: 1,
                obs_recording_s: 1.0,
                telemetry_dropped: false,
                state_json: "{}",
                event_json: "{}",
            })
            .unwrap();
        assert_eq!(
            r1.state_json.get(),
            r2.state_json.get(),
            "Date.now(), new Date(), and Math.random() must be 100% deterministic"
        );
        let val: serde_json::Value = serde_json::from_str(r1.state_json.get()).unwrap();
        assert_eq!(val["d0"], 1_700_000_123_456_i64);
        assert_eq!(val["d1"], 1_700_000_123_456_i64);
        assert_eq!(
            val["missing"],
            serde_json::json!([
                "undefined",
                "undefined",
                "undefined",
                "undefined",
                "undefined",
                "undefined"
            ])
        );

        // Static import fails cleanly.
        assert!(load_plugin(r#"import fs from "fs"; function createPlugin() {}"#).is_err());

        // Dynamic import() enqueues async job / returns Promise -> fails cleanly.
        let dyn_import_bundle = r#"
            function createPlugin() {
                return {
                    step() {
                        const p = import("fs");
                        return { state: { has: !!p }, outputs: [] };
                    }
                };
            }
        "#;
        let mut rt_dyn = load_plugin(dyn_import_bundle).unwrap();
        assert!(rt_dyn
            .step(StepInput {
                now_unix_ms: 1_700_000_000_000,
                step_seq: 1,
                obs_recording_s: 1.0,
                telemetry_dropped: false,
                state_json: "{}",
                event_json: "{}",
            })
            .is_err());
    }

    #[test]
    fn rejects_promise_returns_and_pending_microtasks() {
        let returning_promise = r#"
            function createPlugin() {
                return {
                    async step() { return { state: {}, outputs: [] }; }
                };
            }
        "#;
        let mut rt1 = load_plugin(returning_promise).unwrap();
        assert!(rt1
            .step(StepInput {
                now_unix_ms: 1_700_000_000_000,
                step_seq: 1,
                obs_recording_s: 1.0,
                telemetry_dropped: false,
                state_json: "{}",
                event_json: "{}",
            })
            .is_err());

        let pending_microtask = r#"
            function createPlugin() {
                return {
                    step(state) {
                        Promise.resolve(1).then(() => {});
                        return { state, outputs: [] };
                    }
                };
            }
        "#;
        let mut rt2 = load_plugin(pending_microtask).unwrap();
        assert!(rt2
            .step(StepInput {
                now_unix_ms: 1_700_000_000_000,
                step_seq: 1,
                obs_recording_s: 1.0,
                telemetry_dropped: false,
                state_json: "{}",
                event_json: "{}",
            })
            .is_err());
    }

    #[test]
    fn deterministic_state_round_trip_across_fresh_contexts_matches_continuous_run() {
        let bundle = r#"
            function createPlugin() {
                return {
                    init() { return { sum: 0, seq: 0 }; },
                    step(state, event, meta) {
                        const next = {
                            sum: state.sum + event.v,
                            seq: state.seq + 1,
                            rnd: Math.random(),
                        };
                        return {
                            state: next,
                            outputs: [{
                                op: "upsert_marker",
                                id: "e-" + next.seq,
                                t_recording_s: meta.obs_recording_s,
                                kind: "score",
                                label_override: "sum=" + next.sum,
                                importance: 5,
                                involves_local_player: true
                            }]
                        };
                    }
                };
            }
        "#;
        let events = [r#"{"v":2}"#, r#"{"v":5}"#, r#"{"v":11}"#, r#"{"v":3}"#];

        // Continuous run in one context.
        let mut continuous = load_plugin(bundle).unwrap();
        let mut cont_state = continuous.initial_state_json().get().to_string();
        let mut cont_outputs = Vec::new();
        for (i, ev) in events.iter().enumerate() {
            let res = continuous
                .step(StepInput {
                    now_unix_ms: 1_700_000_000_000 + (i as i64) * 1000,
                    step_seq: i as u64 + 1,
                    obs_recording_s: i as f64,
                    telemetry_dropped: false,
                    state_json: &cont_state,
                    event_json: ev,
                })
                .unwrap();
            cont_state = res.state_json.get().to_string();
            cont_outputs.extend(res.outputs);
        }

        // Split run: fresh Boa context at midpoint k = 2.
        let mut part1 = load_plugin(bundle).unwrap();
        let mut split_state = part1.initial_state_json().get().to_string();
        let mut split_outputs = Vec::new();
        for (i, ev) in events[..2].iter().enumerate() {
            let res = part1
                .step(StepInput {
                    now_unix_ms: 1_700_000_000_000 + (i as i64) * 1000,
                    step_seq: i as u64 + 1,
                    obs_recording_s: i as f64,
                    telemetry_dropped: false,
                    state_json: &split_state,
                    event_json: ev,
                })
                .unwrap();
            split_state = res.state_json.get().to_string();
            split_outputs.extend(res.outputs);
        }
        drop(part1);

        let mut part2 = load_plugin(bundle).unwrap();
        for (offset, ev) in events[2..].iter().enumerate() {
            let i = 2 + offset;
            let res = part2
                .step(StepInput {
                    now_unix_ms: 1_700_000_000_000 + (i as i64) * 1000,
                    step_seq: i as u64 + 1,
                    obs_recording_s: i as f64,
                    telemetry_dropped: false,
                    state_json: &split_state,
                    event_json: ev,
                })
                .unwrap();
            split_state = res.state_json.get().to_string();
            split_outputs.extend(res.outputs);
        }

        assert_eq!(split_state, cont_state);
        assert_eq!(split_outputs, cont_outputs);
    }

    #[test]
    fn load_with_console_captures_init_logs_on_both_success_and_error() {
        let ok_bundle = r#"
            console.log("eval-banner");
            function createPlugin() {
              return {
                init() { console.warn("init-warn"); return { ready: true }; },
                step(s) { return { state: s, outputs: [] }; }
              };
            }
        "#;
        let rt = PluginRuntime::load_with_console(
            "test_plugin",
            "1.0.0",
            ok_bundle,
            "{}",
            1_700_000_000_000,
            42,
            RuntimeConfig::default(),
        )
        .expect("ok bundle loads");
        let msgs: Vec<&str> = rt.init_console().iter().map(|c| c.message.as_str()).collect();
        assert_eq!(msgs, vec!["eval-banner", "init-warn"]);

        let err_bundle = r#"
            function createPlugin() {
              return {
                init() { console.error("about-to-fail"); throw new Error("bad init"); },
                step(s) { return { state: s, outputs: [] }; }
              };
            }
        "#;
        let (err, console) = PluginRuntime::load_with_console(
            "test_plugin",
            "1.0.0",
            err_bundle,
            "{}",
            1_700_000_000_000,
            42,
            RuntimeConfig::default(),
        )
        .err()
        .expect("failing init must return Err");
        assert!(err.contains("bad init"), "{err}");
        assert_eq!(console.len(), 1);
        assert_eq!(console[0].message, "about-to-fail");
    }
}

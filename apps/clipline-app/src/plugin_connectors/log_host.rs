use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use clipline_plugin_protocol::CanonicalLogFileTail;

use super::log_tail::{Batch, TailPoller};
use crate::plugin_driver::PluginIngressHandle;

const POLL_PERIOD: Duration = Duration::from_millis(100);

#[derive(Clone, Default)]
pub(crate) struct PluginLogHost(Arc<Mutex<LogHostState>>);

#[derive(Default)]
struct LogHostState {
    sources: BTreeMap<String, String>,
    sessions: BTreeMap<String, Session>,
}

struct Session {
    generation: u64,
    ingress: PluginIngressHandle,
    spec: CanonicalLogFileTail,
    /// Used until the user picks another source.
    default_source: Option<String>,
    game_started: Option<SystemTime>,
    diagnostic: Arc<Mutex<Option<&'static str>>>,
    tailer: Option<Tailer>,
}

pub(crate) struct LogAttachment {
    host: PluginLogHost,
    producer: String,
    diagnostic: Arc<Mutex<Option<&'static str>>>,
}

impl Drop for LogAttachment {
    fn drop(&mut self) {
        let mut state = lock(&self.host.0);
        if state
            .sessions
            .get(&self.producer)
            .is_some_and(|session| Arc::ptr_eq(&session.diagnostic, &self.diagnostic))
        {
            state.sessions.remove(&self.producer);
        }
    }
}

impl PluginLogHost {
    pub(crate) fn sync_sources(&self, sources: &BTreeMap<String, String>) {
        let mut state = lock(&self.0);
        let LogHostState {
            sources: old,
            sessions,
        } = &mut *state;
        for (producer, session) in sessions {
            if old.get(producer) != sources.get(producer) {
                session.change_source(sources.get(producer));
            }
        }
        old.clone_from(sources);
    }

    pub(crate) fn attach(
        &self,
        producer: &str,
        generation: u64,
        ingress: PluginIngressHandle,
        spec: CanonicalLogFileTail,
        default_source: Option<String>,
        game_started: Option<SystemTime>,
    ) -> LogAttachment {
        let mut state = lock(&self.0);
        let diagnostic = Arc::new(Mutex::new(None));
        let mut session = Session {
            generation,
            ingress,
            spec,
            default_source,
            game_started,
            diagnostic: Arc::clone(&diagnostic),
            tailer: None,
        };
        state.sessions.remove(producer);
        session.change_source(state.sources.get(producer));
        state.sessions.insert(producer.into(), session);
        LogAttachment {
            host: self.clone(),
            producer: producer.into(),
            diagnostic,
        }
    }

    pub(crate) fn diagnostic(&self, producer: &str) -> Option<&'static str> {
        lock(&self.0)
            .sessions
            .get(producer)
            .and_then(|session| *lock(&session.diagnostic))
    }
}

impl Session {
    fn change_source(&mut self, source: Option<&String>) {
        drop(self.tailer.take());
        *lock(&self.diagnostic) = None;
        if let Some(source) = source.or(self.default_source.as_ref()) {
            self.tailer = Tailer::spawn(
                TailPoller::new(PathBuf::from(source), self.spec.clone(), self.game_started),
                self.ingress.clone(),
                self.generation,
                Arc::clone(&self.diagnostic),
            )
            .map_err(|_| {
                *lock(&self.diagnostic) = Some("Could not start the log reader.");
            })
            .ok();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Tailer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Tailer {
    fn spawn(
        mut poller: TailPoller,
        ingress: PluginIngressHandle,
        generation: u64,
        diagnostic: Arc<Mutex<Option<&'static str>>>,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("clipline-plugin-log-tail".into())
            .spawn(move || {
                let mut batch = Batch::default();
                let mut last_eof: Option<(std::time::Instant, i64)> = None;
                while !cancellation.load(Ordering::Relaxed) {
                    let poll_started = super::ingress_time();
                    let progress = poller.poll(&mut batch);
                    let eof_time = super::ingress_time();
                    if cancellation.load(Ordering::Relaxed) {
                        break;
                    }
                    *lock(&diagnostic) = progress.as_ref().err().map(|error| match error.kind() {
                        io::ErrorKind::InvalidData => {
                            "UTF-16 or binary log data is unsupported. Choose a UTF-8 log."
                        }
                        io::ErrorKind::NotFound => "Waiting for the log file.",
                        _ => "Could not read the confirmed log path. Check access and links.",
                    });
                    let accept = |at: (std::time::Instant, i64), dropped, json| {
                        ingress.accept_observation(generation, at.0, at.1, dropped, json)
                    };
                    if let Some((json, dropped)) = poller.take_state() {
                        if !accept(poll_started, dropped, json) {
                            break;
                        }
                    }
                    if let Some((json, dropped)) = batch.take() {
                        // Lines read during this poll were written between the
                        // prior EOF boundary and `eof_time`. Stamp the batch
                        // with the prior EOF instant so a batch that crosses a
                        // save cutoff retains its markers inside `[start_s, end_s)`
                        // while EOF progress advances independently to `eof_time`.
                        if !accept(last_eof.unwrap_or(poll_started), dropped, json) {
                            break;
                        }
                    }
                    if matches!(progress, Ok(true)) {
                        last_eof = Some(eof_time);
                        if !ingress.report_watermark(generation, eof_time.0) {
                            break;
                        }
                    }
                    thread::park_timeout(POLL_PERIOD);
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Tailer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

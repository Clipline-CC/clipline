use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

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
    ) -> LogAttachment {
        let mut state = lock(&self.0);
        let diagnostic = Arc::new(Mutex::new(None));
        let mut session = Session {
            generation,
            ingress,
            spec,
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
        if let Some(source) = source {
            self.tailer = Tailer::spawn(
                PathBuf::from(source),
                self.spec.clone(),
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
        path: PathBuf,
        spec: CanonicalLogFileTail,
        ingress: PluginIngressHandle,
        generation: u64,
        diagnostic: Arc<Mutex<Option<&'static str>>>,
    ) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancellation = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("clipline-plugin-log-tail".into())
            .spawn(move || {
                let mut poller = TailPoller::new(path, spec);
                let mut batch = Batch::default();
                while !cancellation.load(Ordering::Relaxed) {
                    let progress = poller.poll(&mut batch);
                    let (received_at, unix_ms) = super::ingress_time();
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
                    if let Some((json, dropped)) = batch.take() {
                        if !ingress.accept_observation(
                            generation,
                            received_at,
                            unix_ms,
                            dropped,
                            json,
                        ) {
                            break;
                        }
                    }
                    if matches!(progress, Ok(true))
                        && !ingress.report_watermark(generation, received_at)
                    {
                        break;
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

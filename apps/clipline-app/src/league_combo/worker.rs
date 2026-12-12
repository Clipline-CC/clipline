//! A recording owns one sampler, including its control channel and shutdown.
//! Only resolved actions cross back to the recorder. No window hooks.
use super::{Combo, Sample};
use crate::{
    service::{CaptureSource, ServiceOptions},
    windows::league_combo::GameWindow,
};
use clipline_events::{LeagueInput, MarkerLog, PlayerItem, PlayerSummary};
use clipline_lol::bindings::{config_dir, Bindings, Key, Overrides, Profiles};
use std::{
    sync::mpsc::{self, Receiver, Sender, SyncSender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_millis(4);
const MAX_AGE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, serde::Serialize, Debug)]
pub(crate) struct Status {
    state: &'static str,
    count: usize,
}

struct Live {
    updated: Instant,
    champion: String,
    items: Vec<PlayerItem>,
}

enum Update {
    State(&'static str),
    Input(LeagueInput),
}

pub(crate) struct Recorder {
    live: Option<Sender<Option<Live>>>,
    updates: Receiver<Update>,
    thread: Option<JoinHandle<()>>,
    pub status: Status,
}

impl Recorder {
    pub fn start(opts: &ServiceOptions, origin: Instant) -> Option<Self> {
        let game = opts.active_game.as_ref()?;
        if game.identity.plugin_id() != Some(crate::game_plugins::LEAGUE_OF_LEGENDS_ID) {
            return None;
        }
        tracing::info!(
            event = "combo_capture_configured",
            enabled = opts.record_combo_inputs
        );
        if !opts.record_combo_inputs {
            return None;
        }
        let window = match opts.capture_source {
            CaptureSource::WindowHandle { hwnd, .. } => game
                .process_id
                .and_then(|pid| GameWindow::new(hwnd, pid, game.process_creation_time)),
            _ => None,
        };
        let (tx, updates) = mpsc::sync_channel(256);
        let (live, rx) = mpsc::channel();
        let exe = game.exe_path.clone();
        let overrides = opts.combo_overrides.clone();
        let thread = window.and_then(|window| {
            thread::Builder::new()
                .name("clipline-combo".into())
                .spawn(move || {
                    run(
                        origin,
                        rx,
                        tx,
                        Profiles::new(config_dir(exe.as_deref())),
                        overrides,
                        |keys| window.sample(keys),
                    );
                })
                .map_err(|e| tracing::warn!(event="combo_sampler_start_failed",error=%e))
                .ok()
        });
        let state = if thread.is_some() {
            "waiting"
        } else {
            "unavailable"
        };
        Some(Self {
            live: Some(live),
            updates,
            thread,
            status: Status { state, count: 0 },
        })
    }

    pub fn update(&self, summary: Option<&PlayerSummary>) {
        if let Some(tx) = &self.live {
            let _ = tx.send(summary.map(|p| Live {
                updated: Instant::now(),
                champion: p.champion_name.clone(),
                items: p.items.clone(),
            }));
        }
    }

    pub fn drain(&mut self, log: &mut MarkerLog) {
        for update in self.updates.try_iter().take(256) {
            match update {
                Update::State(state) => self.status.state = state,
                Update::Input(input) => {
                    log.push_bound_input(input);
                    self.status.count += 1;
                }
            }
        }
        if self.thread.as_ref().is_some_and(|t| t.is_finished()) {
            self.status.state = "unavailable";
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.live.take();
        if let Some(worker) = self.thread.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
        tracing::info!(
            event = "combo_capture_finished",
            count = self.status.count,
            state = self.status.state
        );
    }
}

fn run(
    origin: Instant,
    updates: Receiver<Option<Live>>,
    out: SyncSender<Update>,
    mut profiles: Profiles,
    manual: Overrides,
    mut sample: impl FnMut(&[Key]) -> Option<Sample>,
) {
    let mut live: Option<Live> = None;
    let mut combo = Combo::default();
    let mut bindings = Bindings(Vec::new());
    let mut keys = Vec::new();
    let mut state = "waiting";
    let mut focused = false;
    loop {
        loop {
            match updates.try_recv() {
                Ok(Some(next)) => {
                    let changed = profiles.refresh();
                    if changed || live.as_ref().is_none_or(|p| p.champion != next.champion) {
                        let resolved =
                            Bindings::resolve(profiles.profile(), &next.champion, &manual);
                        if bindings != resolved {
                            combo.previous = None;
                            bindings = resolved;
                            keys.clear();
                            for (shortcut, _) in &bindings.0 {
                                if !keys.contains(&shortcut.key) {
                                    keys.push(shortcut.key);
                                }
                            }
                            tracing::info!(
                                event = "combo_bindings_loaded",
                                source = profiles.source(),
                                controls = keys.len()
                            );
                        }
                    }
                    live = Some(next);
                }
                Ok(None) => {
                    live = None;
                    combo = Combo::default();
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        let next = match live.as_ref() {
            None => "waiting",
            Some(data) if data.updated.elapsed() >= MAX_AGE => {
                combo.previous = None;
                "stale"
            }
            Some(_) if keys.is_empty() => "unbound",
            Some(data) => {
                let snapshot = sample(&keys);
                focused |= snapshot.is_some();
                combo.update(
                    snapshot,
                    &bindings,
                    &data.items,
                    origin.elapsed().as_secs_f64(),
                    |input| {
                        let _ = out.try_send(Update::Input(input));
                    },
                )
            }
        };
        if state != next && out.try_send(Update::State(next)).is_ok() {
            state = next;
            tracing::debug!(event = "combo_capture_state", state, focused);
        }
        thread::park_timeout(if matches!(state, "waiting" | "stale") {
            Duration::from_millis(40)
        } else {
            INTERVAL
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_taps_arrive_without_any_video_frame_and_shutdown_joins() {
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::sync_channel(32);
        let origin = Instant::now();
        let worker = thread::spawn(move || {
            let mut tick = 0;
            run(
                origin,
                rx,
                out,
                Profiles::new(None),
                Default::default(),
                |_| {
                    tick += 1;
                    let held = if matches!(tick, 2 | 4) {
                        vec![Key::Character(b'Q')]
                    } else {
                        vec![]
                    };
                    Some(Sample {
                        held,
                        ..Default::default()
                    })
                },
            );
        });
        tx.send(Some(Live {
            updated: Instant::now(),
            champion: "Ezreal".into(),
            items: vec![],
        }))
        .unwrap();
        let mut taps = vec![];
        while taps.len() < 2 {
            if let Update::Input(input) = events.recv_timeout(Duration::from_secs(2)).unwrap() {
                taps.push(input);
            }
        }
        drop(tx);
        worker.join().unwrap();
        assert!(taps[0].t_s < taps[1].t_s);
        assert_eq!(taps[1].binding, "Q");
    }

    #[test]
    fn stale_match_data_never_samples_controls() {
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::sync_channel(4);
        tx.send(Some(Live {
            updated: Instant::now() - MAX_AGE,
            champion: "Ezreal".into(),
            items: vec![],
        }))
        .unwrap();
        let thread = thread::spawn(move || {
            run(
                Instant::now(),
                rx,
                out,
                Profiles::new(None),
                Default::default(),
                |_| panic!("stale sample"),
            )
        });
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)),
            Ok(Update::State("stale"))
        ));
        drop(tx);
        thread.join().unwrap();
    }
}

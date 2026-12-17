//! Convert focused League game control edges into semantic actions (no window hooks).
use clipline_events::{LeagueAction, LeagueInput, PlayerItem};
use clipline_lol::bindings::{Bindings, Key, Modifiers, Slot};

pub(crate) mod hud;
mod chat;

#[derive(Default)]
pub(crate) struct Sample {
    pub held: Vec<Key>,
    pub modifiers: Modifiers,
    pub enter: bool,
    pub slash: bool,
    pub escape: bool,
    pub system: bool,
}

#[derive(Default)]
struct Combo {
    previous: Option<Sample>,
    chat: chat::Guard,
    profile: hud::Profile,
    charging: Vec<(Key, LeagueInput)>,
}

impl Combo {
    #[cfg(windows)]
    fn reset_edges(&mut self, time: f64) {
        self.chat.lost_focus(time);
        self.charging.clear();
        self.previous = None;
    }

    fn update(
        &mut self,
        sample: Option<Sample>,
        bindings: &Bindings,
        items: &[PlayerItem],
        t_s: f64,
        mut emit: impl FnMut(LeagueInput),
    ) -> &'static str {
        let prev = std::mem::replace(&mut self.previous, sample);
        let Some(now) = &self.previous else {
            self.chat.lost_focus(t_s);
            self.charging.clear();
            return "focus";
        };
        let chatting = self.chat.keys(now, prev.as_ref(), t_s);
        if chatting || now.system || now.escape || now.enter || now.slash {
            self.charging.clear();
            return if chatting { "chat" } else { "ready" };
        }
        let Some(last) = prev else { return "ready" };
        // The stored timestamp is the release candidate. A timeout can show a
        // full cooldown without firing, so discard it even if the key comes up.
        self.charging.retain(|(key, input)| {
            let Some(limit) = self.profile.release_limit(input.action) else { return false };
            if t_s >= input.t_s + limit { return false; }
            if now.held.contains(key) { return true; }
            self.chat.input(LeagueInput { t_s, ..input.clone() }, &mut emit);
            false
        });
        for &(shortcut, slot) in &bindings.0 {
            if shortcut.modifiers != now.modifiers || !now.held.contains(&shortcut.key) || last.held.contains(&shortcut.key) {
                continue;
            }
            let action = match slot {
                Slot::Spell(spell) => spell,
                Slot::Item(s) => {
                    let Some(item) = items.iter().find(|i| i.slot == Some(u32::from(s)) && i.can_use && i.id > 0) else { continue };
                    LeagueAction::Item { slot: s, id: item.id }
                }
            };
            let input = LeagueInput { t_s, action, binding: shortcut.label() };
            if self.profile.release_limit(action).is_some() {
                self.charging.push((shortcut.key, input));
            } else {
                self.chat.input(input, &mut emit);
            }
        }
        "ready"
    }
}

#[cfg(windows)]
mod sampler {
    use super::*;
    use crate::{service::{CaptureSource, ServiceOptions}, windows::league_combo::GameWindow};
    use clipline_events::{MarkerLog, PlayerSummary};
    use clipline_capture::{Frame, FrameData, windows::{ID3D11Device, d3d11, nv12::thumbnail::ThumbnailProbe}};
    use clipline_lol::bindings::{config_dir, Overrides, Profiles};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use std::{sync::mpsc::{self, Receiver, Sender, SyncSender}, thread::{self, JoinHandle}, time::{Duration, Instant}};

    const INTERVAL: Duration = Duration::from_millis(4);
    const MAX_AGE: Duration = Duration::from_secs(3);

    #[derive(Clone, Copy, serde::Serialize, Debug)]
    pub(crate) struct Status { state: &'static str, count: usize, dropped: usize }

    struct Live { updated: Instant, champion: String, items: Vec<PlayerItem> }
    enum Signal { Player(Option<Live>), Chat(f64, chat::View) }
    enum Update { State(&'static str), Input(LeagueInput) }

    #[derive(Default)]
    struct Visual {
        probe: ThumbnailProbe,
        detector: chat::Detector,
        next: f64,
    }

    pub(crate) struct Recorder {
        live: Option<Sender<Signal>>,
        visual: Option<Visual>,
        updates: Receiver<Update>,
        overflow: Arc<AtomicUsize>,
        thread: Option<JoinHandle<()>>,
        pub status: Status,
    }

    impl Recorder {
        pub fn start(opts: &ServiceOptions, origin: Instant) -> Option<Self> {
            let game = opts.active_game.as_ref()?;
            if game.identity.plugin_id() != Some(crate::game_plugins::LEAGUE_OF_LEGENDS_ID) { return None; }
            tracing::info!(event = "combo_capture_configured", enabled = opts.record_combo_inputs);
            if !opts.record_combo_inputs { return None; }
            let window = match opts.capture_source {
                CaptureSource::WindowHandle { hwnd, .. } => {
                    game.process_id.and_then(|pid| GameWindow::new(hwnd, pid, game.process_creation_time))
                }
                _ => None,
            };
            let ((tx, updates), (live, rx)) = (mpsc::sync_channel(256), mpsc::channel());
            let (exe, overrides) = (game.exe_path.clone(), opts.combo_overrides.clone());
            let overflow = Arc::new(AtomicUsize::new(0));
            let thread = window.and_then(|w| {
                let dropped = Arc::clone(&overflow);
                thread::Builder::new().name("clipline-combo".into())
                    .spawn(move || run(origin, rx, tx, &dropped, Profiles::new(config_dir(exe.as_deref())), overrides, |k| w.sample(k)))
                    .map_err(|e| tracing::warn!(event = "combo_sampler_start_failed", error = %e)).ok()
            });
            let state = if thread.is_some() { "waiting" } else { "unavailable" };
            Some(Self { live: Some(live), visual: Some(Visual::default()), updates, overflow, thread, status: Status { state, count: 0, dropped: 0 } })
        }

        pub fn update(&self, summary: Option<&PlayerSummary>) {
            if let Some(tx) = &self.live {
                let _ = tx.send(Signal::Player(summary.map(|p| Live { updated: Instant::now(), champion: p.champion_name.clone(), items: p.items.clone() })));
            }
        }

        pub fn observe(&mut self, device: &ID3D11Device, frame: &Frame) {
            if !matches!(self.status.state, "ready" | "chat") { return; }
            let (Some(visual), Some(tx), FrameData::Gpu(texture)) = (&mut self.visual, &self.live, &frame.data) else { return };
            let result = (|| {
                if let Some(t) = visual.probe.poll()? {
                    let view = visual.detector.observe(t.nv12, t.width, t.height);
                    let _ = tx.send(Signal::Chat(t.pts_s, view));
                }
                if frame.pts_s < visual.next { return Ok(()); }
                visual.next = frame.pts_s + 0.12;
                let (w, h) = d3d11::texture_size(texture);
                let width = (w * 432 / h.max(1)).clamp(100, 1280) & !1;
                visual.probe.submit(device, texture, frame.pts_s, (width, 432))
            })();
            if let Err(error) = result {
                tracing::debug!(event = "combo_chat_probe_unavailable", %error);
                self.visual = None;
            }
        }

        /// Signal the first loss once, even when later state changes report ready.
        pub fn drain(&mut self, log: &mut MarkerLog) -> bool {
            let was_complete = self.status.dropped == 0;
            self.status.dropped += self.overflow.swap(0, Ordering::Relaxed);
            for u in self.updates.try_iter().take(256) {
                match u {
                    Update::State(s) => self.status.state = s,
                    Update::Input(i) => {
                        self.status.dropped += usize::from(log.push_bound_input(i));
                        self.status.count += 1;
                    }
                }
            }
            if self.thread.as_ref().is_some_and(|t| t.is_finished()) { self.status.state = "unavailable"; }
            was_complete && self.status.dropped > 0
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            self.live.take();
            if let Some(w) = self.thread.take() { w.thread().unpark(); let _ = w.join(); }
            let dropped = self.status.dropped + self.overflow.load(Ordering::Relaxed);
            tracing::info!(event = "combo_capture_finished", count = self.status.count, state = self.status.state, dropped);
        }
    }

    fn run(
        origin: Instant,
        updates: Receiver<Signal>,
        out: SyncSender<Update>,
        overflow: &AtomicUsize,
        mut profiles: Profiles,
        manual: Overrides,
        mut sample: impl FnMut(&[Key]) -> Option<Sample>,
    ) {
        let (mut live, mut combo, mut bindings, mut keys, mut state, mut focused): (Option<Live>, _, _, Vec<Key>, _, _) =
            (None, Combo::default(), Bindings(Vec::new()), Vec::new(), "waiting", false);
        let emit = |i| {
            if let Err(mpsc::TrySendError::Full(_)) = out.try_send(Update::Input(i)) {
                overflow.fetch_add(1, Ordering::Relaxed);
            }
        };
        loop {
            loop {
                match updates.try_recv() {
                    Ok(Signal::Chat(at, view)) => {
                        let now = origin.elapsed().as_secs_f64();
                        if combo.previous.is_some() && (0.0..0.5).contains(&(now - at)) {
                            combo.chat.frame(at, view, emit);
                        }
                    }
                    Ok(Signal::Player(Some(next))) => {
                        let changed = live.as_ref().is_none_or(|p| p.champion != next.champion);
                        if profiles.refresh() || changed {
                            let resolved = Bindings::resolve(profiles.profile(), &next.champion, &manual);
                            if changed || bindings != resolved {
                                combo.reset_edges(origin.elapsed().as_secs_f64());
                                combo.profile = hud::Profile::champion(&next.champion);
                                bindings = resolved;
                                keys.clear();
                                for (s, _) in &bindings.0 { if !keys.contains(&s.key) { keys.push(s.key); } }
                                tracing::info!(event = "combo_bindings_loaded", source = profiles.source(), controls = keys.len());
                            }
                        }
                        live = Some(next);
                    }
                    Ok(Signal::Player(None)) => { live = None; combo = Combo::default(); }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                }
            }
            let next = match live.as_ref() {
                None => "waiting",
                Some(d) if d.updated.elapsed() >= MAX_AGE => { combo.reset_edges(origin.elapsed().as_secs_f64()); "stale" }
                Some(_) if keys.is_empty() => "unbound",
                Some(d) => {
                    let snap = sample(&keys);
                    focused |= snap.is_some();
                    combo.update(snap, &bindings, &d.items, origin.elapsed().as_secs_f64(), emit)
                }
            };
            if state != next && out.try_send(Update::State(next)).is_ok() {
                state = next;
                tracing::debug!(event = "combo_capture_state", state, focused);
            }
            thread::park_timeout(if matches!(state, "waiting" | "stale") { Duration::from_millis(40) } else { INTERVAL });
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn full_queue_reports_loss_once_and_continues_sampling() {
            let (tx, rx) = mpsc::channel();
            let (out, updates) = mpsc::sync_channel(1);
            let mut recorder = Recorder {
                live: None, visual: None, thread: None, updates, overflow: Arc::default(),
                status: Status { state: "waiting", count: 0, dropped: 0 },
            };
            tx.send(Signal::Player(Some(Live { updated: Instant::now(), champion: "Ezreal".into(), items: vec![] }))).unwrap();
            // The first state update fills the only slot. Both taps must still be sampled.
            let mut tx = Some(tx);
            let mut tick = 0;
            run(Instant::now(), rx, out.clone(), &recorder.overflow, Profiles::new(None), Default::default(), |_| {
                tick += 1;
                if tick == 4 { tx.take(); }
                let held = if matches!(tick, 2 | 4) { vec![Key::Character(b'Q')] } else { vec![] };
                Some(Sample { held, ..Default::default() })
            });
            let mut log = MarkerLog::new();
            assert!(recorder.drain(&mut log));
            assert_eq!(recorder.status.dropped, 2);
            let tap = LeagueInput { t_s: 1., action: LeagueAction::Q, binding: "Q".into() };
            out.try_send(Update::Input(tap.clone())).unwrap();
            assert!(!recorder.drain(&mut log));
            assert_eq!(log.clip_markers(0., 2.).league_inputs, [tap]);
        }

        #[test]
        fn sampler_emits_taps_and_skips_stale_data() {
            let ((tx, rx), (out, ev)) = (mpsc::channel(), mpsc::sync_channel(16));
            let w = thread::spawn(move || {
                let mut tick = 0;
                run(Instant::now(), rx, out, &AtomicUsize::default(), Profiles::new(None), Default::default(), |_| {
                    tick += 1;
                    Some(Sample { held: if matches!(tick, 2 | 4) { vec![Key::Character(b'Q')] } else { vec![] }, ..Default::default() })
                });
            });
            tx.send(Signal::Player(Some(Live { updated: Instant::now(), champion: "Ezreal".into(), items: vec![] }))).unwrap();
            let mut taps = vec![];
            while taps.len() < 2 {
                if let Update::Input(i) = ev.recv_timeout(Duration::from_secs(2)).unwrap() { taps.push(i); }
            }
            drop(tx);
            w.join().unwrap();
            assert!(taps[0].t_s < taps[1].t_s && taps[1].binding == "Q");

            let ((tx, rx), (out, ev)) = (mpsc::channel(), mpsc::sync_channel(4));
            tx.send(Signal::Player(Some(Live { updated: Instant::now() - MAX_AGE, champion: "Ezreal".into(), items: vec![] }))).unwrap();
            let w = thread::spawn(move || run(Instant::now(), rx, out, &AtomicUsize::default(), Profiles::new(None), Default::default(), |_| panic!("stale")));
            assert!(matches!(ev.recv_timeout(Duration::from_secs(2)), Ok(Update::State("stale"))));
            drop(tx);
            w.join().unwrap();
        }
    }
}

#[cfg(windows)]
pub(crate) use sampler::{Recorder, Status};

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_lol::bindings::Profile;

    fn press(k: u8) -> Sample { Sample { held: vec![Key::Character(k)], ..Default::default() } }

    fn record<const N: usize>(champion: &str, samples: [(f64, Option<Sample>); N]) -> Vec<LeagueInput> {
        let mut combo = Combo { profile: hud::Profile::champion(champion), ..Default::default() };
        let bindings = Bindings::resolve(&Profile::ini("[GameEvents]\nevtCastSpell1=[q],[Button 4]").unwrap(), champion, &Default::default());
        let mut inputs = vec![];
        for (time, sample) in samples {
            combo.update(sample, &bindings, &[], time, |i| inputs.push(i));
        }
        inputs
    }

    #[test]
    fn charged_release_preserves_the_binding_and_intervening_spells() {
        let mouse = || Some(Sample { held: vec![Key::Mouse(4)], ..Default::default() });
        let mut both = press(b'E');
        both.held.push(Key::Mouse(4));
        let inputs = record("Vi", [(0., Some(Sample::default())), (0.1, mouse()), (0.5, Some(both)), (1., mouse()), (1.4, Some(Sample::default()))]);
        let actual: Vec<_> = inputs.iter().map(|i| (i.t_s, i.action, i.binding.as_str())).collect();
        assert_eq!(actual, [(0.5, LeagueAction::E, "E"), (1.4, LeagueAction::Q, "M4")]);
    }

    #[test]
    fn viego_borrowed_instant_w_is_available_before_key_up() {
        let inputs = record("Viego", [
            (0., Some(Sample::default())), (0.1, Some(press(b'W'))),
            (0.8, Some(press(b'W'))), (0.9, Some(Sample::default())),
        ]);
        assert_eq!(inputs, [LeagueInput { t_s: 0.1, action: LeagueAction::W, binding: "W".into() }]);
    }

    #[test]
    fn each_manual_charge_expires_at_its_own_deadline_and_can_be_tapped_again() {
        for (champion, key, limit) in [
            ("Pyke", b'Q', 3.), ("Xerath", b'Q', 3.),
            ("Pantheon", b'Q', 4.), ("Poppy", b'R', 4.), ("Varus", b'Q', 4.),
            ("Vi", b'Q', 4.25), ("Zac", b'E', 4.5),
        ] {
            let inputs = record(champion, [
                (0., Some(Sample::default())), (1., Some(press(key))), (1. + limit, Some(Sample::default())),
                (6., Some(press(key))), (6.04, Some(Sample::default())),
                (10., Some(press(key))), (10. + limit - 0.01, Some(Sample::default())),
            ]);
            assert_eq!(inputs.iter().map(|i| i.t_s).collect::<Vec<_>>(), [6.04, 10. + limit - 0.01], "{champion}");
        }
    }

    #[test]
    fn late_vi_dash_is_a_candidate_but_longer_holds_expire() {
        for (held, expected) in [(4.1, 1), (4.4, 0), (4.5, 0)] {
            let inputs = record("Vi", [(0., Some(Sample::default())), (1., Some(press(b'Q'))),
                (4.99, Some(press(b'Q'))), (1. + held, Some(Sample::default()))]);
            assert_eq!(inputs.len(), expected);
        }
    }

    #[test]
    fn losing_focus_or_entering_chat_drops_a_pending_charge() {
        for gap in [None, Some(Sample { enter: true, ..Default::default() }), Some(Sample { system: true, ..Default::default() })] {
            assert!(record("Vi", [(0., Some(Sample::default())), (0.1, Some(press(b'Q'))), (0.3, gap),
                         (0.4, Some(Sample::default()))]).is_empty());
        }
    }

    #[test]
    fn chat_submit_while_slash_is_held_resumes_on_the_next_fresh_press() {
        let inputs = record("KSante", [
            (0., Some(Sample::default())),
            (0.1, Some(Sample { enter: true, ..Default::default() })),
            (0.2, Some(press(b'Q'))),
            (0.3, Some(Sample { slash: true, ..Default::default() })),
            (0.4, Some(Sample { enter: true, slash: true, ..Default::default() })),
            (0.5, Some(Sample { slash: true, ..press(b'E') })),
            (0.6, Some(press(b'E'))),
            (0.7, Some(press(b'Q'))),
        ]);
        assert_eq!(inputs, [LeagueInput { t_s: 0.7, action: LeagueAction::Q, binding: "Q".into() }]);
    }

    #[test]
    fn chat_stays_private_across_focus_loss_with_enter_held() {
        let inputs = record("KSante", [
            (0., Some(Sample::default())),
            (0.1, Some(Sample { slash: true, ..Default::default() })),
            (0.2, Some(press(b'Q'))),
            (0.3, None),
            (0.4, Some(Sample { enter: true, ..Default::default() })),
            (0.5, Some(Sample::default())),
            (330., Some(press(b'E'))),
        ]);
        assert!(inputs.is_empty());
    }

    #[test]
    fn edges_chat_modifiers_alternates_and_items() {
        let mut c = Combo::default();
        let b = Bindings::resolve(&Profile::ini("[GameEvents]\nevtCastSpell1=[q],[Button 4]\nevtSmartCastSpell1=[Shift][q]\nevtUseItem4=[t]").unwrap(), "", &Default::default());
        let items = [
            PlayerItem { slot: Some(6), id: 3340, can_use: true, name: String::new() },
            PlayerItem { slot: Some(0), id: 1056, can_use: false, name: String::new() },
            PlayerItem { slot: Some(3), id: 3157, can_use: true, name: String::new() },
        ];
        let mut out = Vec::new();
        let mut shift_q = press(b'Q');
        shift_q.modifiers.shift = true;
        let both = Sample { held: vec![Key::Character(b'Q'), Key::Mouse(4)], ..Default::default() };
        for s in [
            Some(press(b'Q')), Some(Sample::default()), Some(press(b'Q')), Some(both),
            Some(Sample { enter: true, ..Default::default() }), Some(press(b'Q')), None,
            Some(Sample { escape: true, ..Default::default() }), Some(shift_q), Some(press(b'Q')),
            Some(press(b'1')), Some(press(b'4')), Some(press(b'T')),
        ] {
            c.update(s, &b, &items, 1.0, |i| out.push(i));
        }
        let summary: Vec<_> = out.iter().map(|i| (i.action, i.binding.as_str())).collect();
        assert_eq!(summary, [
            (LeagueAction::Q, "Q"),
            (LeagueAction::Q, "M4"),
            (LeagueAction::Q, "Shift+Q"),
            (LeagueAction::Item { slot: 6, id: 3340 }, "4"),
            (LeagueAction::Item { slot: 3, id: 3157 }, "T"),
        ]);
    }
}

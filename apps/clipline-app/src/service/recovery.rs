//! Bounded restarts on the same recorder thread and command channel.
use super::*;

pub(super) fn alert(events: &Sender<Event>, status: &str, detail: &str) {
    let _ = events.send(Event::EncoderTimeout {
        title: "Video encoder timed out",
        message: format!(
            "{status} Lower in-game graphics or switch encoders in Settings → Recording. {detail}"
        ),
    });
}

#[derive(Clone, Copy, Default)]
pub(super) struct Attempt {
    resizes: u32,
    timeouts: u8,
    /// The user stopped full recording while the recorder restarted.
    user_stopped: bool,
    excluded: Option<EncoderCandidate>,
}

impl Attempt {
    pub(super) fn recovering(self) -> bool {
        self.timeouts > 0
    }

    pub(super) fn user_stopped(self) -> bool {
        self.user_stopped
    }

    pub(super) fn first(self) -> bool {
        self.resizes == 0 && self.timeouts == 0
    }

    pub(super) fn allow_resize(self) -> bool {
        // A startup resize discards footage. Never do that to a resumed session.
        self.timeouts == 0 && self.resizes < startup_resize::MAX_STARTUP_RESTARTS
    }

    pub(super) fn accepts(self, candidate: EncoderCandidate) -> bool {
        self.excluded != Some(candidate)
    }

    /// Close the gap between the post-shutdown drain and the first frame
    /// of the replacement recorder. Keep controls in order for normal handling.
    pub(super) fn setup_commands(
        self,
        commands: &Receiver<Cmd>,
        events: &Sender<Event>,
    ) -> std::collections::VecDeque<Cmd> {
        let mut pending = std::collections::VecDeque::new();
        if self.recovering() {
            let mut rejected = false;
            for cmd in commands.try_iter() {
                match cmd {
                    Cmd::Save | Cmd::Bookmark { .. } => rejected = true,
                    control => pending.push_back(control),
                }
            }
            if rejected {
                alert(events, "Recording restarted.", "A replay or bookmark requested during restart could not be saved.");
            }
        }
        pending
    }

    pub(super) fn report_fallback(
        self,
        events: &Sender<Event>,
        requested: &str,
        selected: &str,
        reason: &str,
    ) {
        if self.recovering() {
            alert(events, &format!("Switching to {selected}."), "The replay buffer resets.");
        } else {
            warn_user(events, format!("{requested} encoder unavailable ({reason}); using {selected} instead"));
        }
    }
}

pub(super) fn record_until_stopped(
    mut opts: ServiceOptions,
    events: &Sender<Event>,
    commands: &Receiver<Cmd>,
    mut record: impl FnMut(ServiceOptions, Attempt) -> Result<RunEnd, String>,
) -> Result<(), String> {
    let mut attempt = Attempt::default();
    loop {
        let ended = record(opts.clone(), attempt);
        // Only a game gets more tries later.
        if let (Err(error), true, None) = (&ended, attempt.recovering(), &opts.active_game) {
            let _ = events.send(Event::EncoderTimeout { title: "Recording stopped", message: error.clone() });
        }
        attempt.user_stopped = false;
        let resume_full = match ended? {
            RunEnd::Stopped => return Ok(()),
            RunEnd::StartupResize { full_session } => {
                attempt.resizes += 1;
                let _ = events.send(Event::FootageDiscarded);
                full_session
            }
            RunEnd::InputTimeout {
                active,
                mut full_session,
            } => {
                // Finalizing the old file can take seconds. Do not reopen a
                // stopped source or attach old commands to the new timeline.
                loop {
                    match commands.try_recv() {
                        Ok(Cmd::Stop { announce }) => {
                            if announce {
                                send_stopped(events);
                            }
                            return Ok(());
                        }
                        Ok(Cmd::StartFullSession) => full_session = true,
                        // These never leave the recorder that made them.
                        Ok(Cmd::StartMatchRecording | Cmd::StopMatchRecording) => {}
                        Ok(Cmd::StopFullSession) => {
                            full_session = false;
                            attempt.user_stopped = true;
                        }
                        Ok(Cmd::Save | Cmd::Bookmark { .. }) => warn_user(
                            events,
                            "Could not save while the video encoder was restarting.".into(),
                        ),
                        Err(TryRecvError::Disconnected) => return Ok(()),
                        Err(TryRecvError::Empty) => break,
                    }
                }
                attempt.timeouts += 1;
                let action = match attempt.timeouts {
                    1 => "Restarting recording automatically.",
                    2 => {
                        attempt.excluded = Some(active);
                        "Trying a different encoder automatically."
                    }
                    _ => {
                        alert(
                            events,
                            "Recording stopped.",
                            "The encoder timed out repeatedly.",
                        );
                        send_stopped(events);
                        return Ok(());
                    }
                };
                let detail = if full_session {
                    "The replay buffer resets. Recording resumes in a new file."
                } else {
                    "The replay buffer resets."
                };
                alert(events, action, detail);
                let _ = events.send(Event::Restarting);
                full_session
            }
        };
        opts.recover_abandoned_recordings = false;
        opts.recording_mode = if resume_full {
            RecordingMode::FullSession
        } else {
            RecordingMode::ReplaysOnly
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AMD: EncoderCandidate = EncoderCandidate {
        api: EncoderApi::Mft,
        backend: EncoderBackend::Amf,
        codec: Codec::H264,
    };

    #[test]
    fn replacement_setup_rejects_old_timeline_commands_and_preserves_controls() {
        let (events, alerts) = mpsc::channel();
        let (send, commands) = mpsc::channel();
        send.send(Cmd::Save).unwrap();
        send.send(Cmd::StartFullSession).unwrap();
        send.send(Cmd::Bookmark { pressed_at: Instant::now() }).unwrap();
        send.send(Cmd::StopFullSession).unwrap();
        send.send(Cmd::Stop { announce: true }).unwrap();
        let attempt = Attempt { timeouts: 1, ..Attempt::default() };
        let mut pending = attempt.setup_commands(&commands, &events);
        assert!(matches!(pending.pop_front(), Some(Cmd::StartFullSession)));
        assert!(matches!(pending.pop_front(), Some(Cmd::StopFullSession)));
        assert!(matches!(pending.pop_front(), Some(Cmd::Stop { announce: true })));
        assert!(pending.is_empty());
        assert!(matches!(alerts.try_recv(), Ok(Event::EncoderTimeout { .. })));
        send.send(Cmd::Save).unwrap();
        assert!(matches!(commands.try_recv(), Ok(Cmd::Save)));
    }

    #[test]
    fn explicit_fallback_keeps_timeout_guidance_only_during_recovery() {
        let (events, alerts) = mpsc::channel();
        Attempt::default().report_fallback(&events, "AMD", "software", "unavailable");
        assert!(matches!(alerts.try_recv(), Ok(Event::Error { .. })));
        let retry = Attempt { timeouts: 2, ..Attempt::default() };
        retry.report_fallback(&events, "AMD", "software", "unavailable");
        let Event::EncoderTimeout { message, .. } = alerts.try_recv().unwrap() else {
            panic!("recovery must retain the settings shortcut");
        };
        assert!(message.contains("software") && message.contains("graphics"));
        assert!(!message.contains("unavailable"));
        assert!(alerts.try_recv().is_err());
    }

    #[test]
    fn alert_explains_recovery_and_offers_both_mitigations() {
        let (tx, rx) = mpsc::channel();
        let (_send, commands) = mpsc::channel();
        record_until_stopped(ServiceOptions::default(), &tx, &commands, |_, attempt| {
            if attempt.first() {
                return Ok(RunEnd::InputTimeout {
                    active: AMD,
                    full_session: true,
                });
            }
            Ok(RunEnd::Stopped)
        })
        .unwrap();
        let Event::EncoderTimeout { title, message } = rx.try_recv().unwrap() else {
            panic!("expected a dedicated timeout alert");
        };
        assert_eq!(title, "Video encoder timed out");
        for detail in [
            "automatically",
            "graphics",
            "switch encoders",
            "new file",
            "replay buffer",
        ] {
            assert!(message.contains(detail), "{message}");
        }
        assert!(matches!(rx.try_recv(), Ok(Event::Restarting)));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_restart_that_fails_without_a_game_says_that_recording_stopped() {
        let (tx, rx) = mpsc::channel();
        let (_send, commands) = mpsc::channel();
        let result = record_until_stopped(ServiceOptions::default(), &tx, &commands, |_, attempt| {
            if attempt.first() {
                return Ok(RunEnd::InputTimeout { active: AMD, full_session: true });
            }
            Err("init: no frame arrived within 5s".into())
        });
        assert!(result.is_err());
        let events: Vec<_> = rx.try_iter().collect();
        assert!(matches!(
            &events[..],
            [Event::EncoderTimeout { .. }, Event::Restarting, Event::EncoderTimeout { title: "Recording stopped", message }] if message.contains("no frame")
        ));
    }

    #[test]
    fn stop_during_finalization_cancels_recovery() {
        let (tx, rx) = mpsc::channel();
        let (send, commands) = mpsc::channel();
        record_until_stopped(ServiceOptions::default(), &tx, &commands, |_, attempt| {
            assert!(attempt.first());
            send.send(Cmd::Stop { announce: true }).unwrap();
            Ok(RunEnd::InputTimeout {
                active: AMD,
                full_session: true,
            })
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Status {
                recording: false,
                ..
            })
        ));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn stopping_full_session_during_recovery_resumes_only_replays() {
        let (tx, _rx) = mpsc::channel();
        let (send, commands) = mpsc::channel();
        record_until_stopped(
            ServiceOptions::default(),
            &tx,
            &commands,
            |opts, attempt| {
                if attempt.first() {
                    send.send(Cmd::StopFullSession).unwrap();
                    return Ok(RunEnd::InputTimeout {
                        active: AMD,
                        full_session: true,
                    });
                }
                assert_eq!(opts.recording_mode, RecordingMode::ReplaysOnly);
                assert!(attempt.user_stopped(), "a match must not bring it back");
                Ok(RunEnd::Stopped)
            },
        )
        .unwrap();
    }

    #[test]
    fn input_timeout_retries_then_skips_only_the_failed_api() {
        let (tx, rx) = mpsc::channel();
        let mut attempts = 0;
        let (_send, commands) = mpsc::channel();
        record_until_stopped(
            ServiceOptions::default(),
            &tx,
            &commands,
            |opts, attempt| {
                attempts += 1;
                if attempts > 1 {
                    assert!(!opts.recover_abandoned_recordings);
                    assert!(!attempt.allow_resize());
                }
                match attempts {
                    1 => Ok(RunEnd::InputTimeout {
                        active: AMD,
                        full_session: true,
                    }),
                    2 => {
                        assert_eq!(opts.recording_mode, RecordingMode::FullSession);
                        assert!(attempt.accepts(AMD));
                        Ok(RunEnd::InputTimeout {
                            active: AMD,
                            full_session: false,
                        })
                    }
                    3 => {
                        assert_eq!(opts.recording_mode, RecordingMode::ReplaysOnly);
                        assert!(!attempt.accepts(AMD));
                        assert!(attempt.accepts(EncoderCandidate {
                            api: EncoderApi::Ffmpeg,
                            ..AMD
                        }));
                        Ok(RunEnd::Stopped)
                    }
                    _ => panic!("restarted after stop"),
                }
            },
        )
        .unwrap();
        assert_eq!(attempts, 3);
        assert!(!rx.try_iter().any(|e| matches!(
            e,
            Event::Status {
                recording: false,
                ..
            }
        )));
    }

    #[test]
    fn repeated_timeouts_are_bounded_even_after_a_resize() {
        let (tx, rx) = mpsc::channel();
        let mut attempts = 0;
        let (_send, commands) = mpsc::channel();
        record_until_stopped(ServiceOptions::default(), &tx, &commands, |_, _| {
            attempts += 1;
            assert!(attempts <= 4);
            if attempts == 1 {
                return Ok(RunEnd::StartupResize {
                    full_session: false,
                });
            }
            Ok(RunEnd::InputTimeout {
                active: AMD,
                full_session: false,
            })
        })
        .unwrap();
        assert_eq!(attempts, 4);
        assert!(matches!(rx.try_recv(), Ok(Event::FootageDiscarded)));
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.iter().filter(|e| matches!(e, Event::Restarting)).count(), 2);
        let alerts: Vec<_> = events.into_iter().filter(|e| !matches!(e, Event::Restarting)).collect();
        assert!(
            matches!(&alerts[1], Event::EncoderTimeout { message, .. } if message.contains("different encoder"))
        );
        assert!(
            matches!(&alerts[2], Event::EncoderTimeout { message, .. } if message.contains("Recording stopped"))
        );
        assert!(matches!(
            alerts.last(),
            Some(Event::Status {
                recording: false,
                ..
            })
        ));
    }

    #[test]
    fn other_failures_never_restart_the_recorder() {
        let (tx, _rx) = mpsc::channel();
        let mut attempts = 0;
        let (_send, commands) = mpsc::channel();
        let result = record_until_stopped(ServiceOptions::default(), &tx, &commands, |_, _| {
            attempts += 1;
            Err("finish failed".into())
        });
        assert_eq!(result, Err("finish failed".into()));
        assert_eq!(attempts, 1);
    }
}

//! Full recordings that follow the matches a plugin reports.

use super::*;
use crate::plugin_driver::PluginSessionController;

/// Every supported source sends something well before this, in menus too.
const NO_DATA_AFTER: Duration = Duration::from_secs(180);

/// Decides when full recordings start and finish as matches come and go. A
/// recording the user started is theirs: matches never stop or split it.
///
/// Lives as long as the plugin session, which outlives a recorder restart and
/// won't report a running match again.
pub(super) struct MatchRecording {
    enabled: bool,
    /// Unknown until the plugin has read the game's state.
    in_match: Option<bool>,
    /// The user stopped the recording of this match. While the state is
    /// unknown, it's about a match that turns out to be running.
    declined: bool,
    /// What the user stopped is over, and the app doesn't know yet.
    released: bool,
    /// The running full recording was started by a match.
    owns_recording: bool,
    stop: bool,
    start: bool,
    since: Instant,
    /// Told the user that the plugin has stopped working.
    warned: bool,
    /// Told the user about a start without data, which can still recover.
    warned_at_start: bool,
}

impl MatchRecording {
    pub(super) fn new(opts: &ServiceOptions) -> Self {
        Self {
            enabled: opts.record_matches,
            in_match: None,
            declined: opts.match_declined,
            released: false,
            owns_recording: false,
            stop: false,
            start: false,
            since: Instant::now(),
            warned: false,
            warned_at_start: false,
        }
    }

    /// Call when a recorder starts, before its first `next_command`.
    pub(super) fn recorder_started(&mut self) {
        (self.owns_recording, self.stop) = (false, false);
        self.start = self.enabled && self.in_match == Some(true) && !self.declined;
    }

    pub(super) fn match_started(&mut self) {
        // Another match replaced the one the user stopped.
        if self.in_match.replace(true) == Some(true) {
            self.release();
        }
        self.stop |= self.owns_recording;
        self.start = self.enabled && !self.declined;
    }

    pub(super) fn match_ended(&mut self) {
        (self.in_match, self.start) = (Some(false), false);
        self.release();
        self.stop |= self.owns_recording;
    }

    /// The plugin has read the game's state for the first time. If it hasn't
    /// reported a match before this, the one the user stopped is over.
    pub(super) fn plugin_has_read_state(&mut self) {
        if !*self.in_match.get_or_insert(false) {
            self.release();
        }
    }

    fn release(&mut self) {
        self.released |= std::mem::take(&mut self.declined);
    }

    /// True once after the match that the user stopped is over. The app has to
    /// know: it tells the next recorder what not to record.
    pub(super) fn take_release(&mut self) -> bool {
        std::mem::take(&mut self.released) && self.enabled
    }

    /// What the recorder has to do next. Call after everything the plugin
    /// reported and after the user's own commands, so that a match that is
    /// already over doesn't start anything.
    pub(super) fn next_command(&mut self) -> Option<Cmd> {
        if std::mem::take(&mut self.stop) && self.owns_recording {
            return Some(Cmd::StopMatchRecording);
        }
        std::mem::take(&mut self.start).then_some(Cmd::StartMatchRecording)
    }

    /// The user stopped full recording.
    pub(super) fn user_stopped(&mut self) {
        (self.owns_recording, self.start) = (false, false);
        // Stopping a recording of the menu says nothing about the next match.
        let in_menu = self.in_match == Some(false);
        (self.declined, self.released) = (!in_menu, in_menu);
    }

    /// Call when a full recording has started or stopped.
    pub(super) fn set_owns_recording(&mut self, owns: bool) {
        self.owns_recording = owns;
    }

    pub(super) fn owns_recording(&self) -> bool {
        self.owns_recording
    }

    /// What to tell the user when the plugin can't report matches, once.
    pub(super) fn problem(
        &mut self,
        plugin: Option<&PluginSessionController>,
        game: &str,
    ) -> Option<Event> {
        if !self.enabled {
            return None;
        }
        let failure = plugin.map_or_else(
            || Some("Its plugin is not available.".to_owned()),
            PluginSessionController::failure,
        );
        let already_warned = match failure {
            Some(_) => &mut self.warned,
            None => &mut self.warned_at_start,
        };
        if *already_warned {
            return None;
        }
        let event = match failure {
            Some(reason) if self.owns_recording => Event::MatchRecordingProblem {
                title: "This recording may run too long",
                message: format!(
                    "Clipline can't tell when this {game} match ends. It keeps recording until you stop it or close the game. {reason}"
                ),
            },
            Some(reason) => Event::MatchRecordingProblem {
                title: "Matches aren't being recorded in full",
                message: format!("Replays of {game} still work. {reason}"),
            },
            None if self.in_match != Some(true)
                && plugin.is_some_and(PluginSessionController::state_lost) =>
            {
                Event::MatchRecordingProblem {
                    title: "This match may not be recorded in full",
                    message: format!("Clipline couldn't tell whether a {game} match is already running. Replays still work, and the next match is recorded."),
                }
            }
            None if self.since.elapsed() >= NO_DATA_AFTER
                && plugin.is_some_and(|plugin| !plugin.has_data()) =>
            {
                Event::MatchRecordingProblem {
                    title: "Matches aren't being recorded in full",
                    message: format!("{game} hasn't sent any data. Replays still work. Check its setup in Settings → Games."),
                }
            }
            None => return None,
        };
        *already_warned = true;
        Some(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Game(MatchRecording);

    impl Game {
        fn new(record_matches: bool, match_declined: bool) -> Self {
            let mut matches = MatchRecording::new(&ServiceOptions {
                record_matches,
                match_declined,
                ..ServiceOptions::default()
            });
            matches.recorder_started();
            Self(matches)
        }

        /// What the recorder does once the plugin has reported all of `matches`.
        fn after(&mut self, matches: &[bool]) -> Vec<&'static str> {
            for &started in matches {
                if started { self.0.match_started() } else { self.0.match_ended() }
            }
            std::iter::from_fn(|| {
                let start = matches!(self.0.next_command()?, Cmd::StartMatchRecording);
                self.0.set_owns_recording(start);
                Some(if start { "start" } else { "stop" })
            })
            .collect()
        }

        fn restart_recorder(&mut self) {
            self.0.recorder_started();
        }
    }

    const START: bool = true;
    const END: bool = false;
    const NOTHING: [&str; 0] = [];

    #[test]
    fn a_recording_follows_each_match() {
        let mut game = Game::new(true, false);
        assert_eq!(game.after(&[]), NOTHING, "nothing to record in the menu");
        assert_eq!(game.after(&[START]), ["start"]);
        // A new match without an end in between gets its own recording.
        assert_eq!(game.after(&[START]), ["stop", "start"]);
        assert_eq!(game.after(&[END]), ["stop"]);
        assert_eq!(game.after(&[END]), NOTHING);
    }

    #[test]
    fn matches_reported_together_leave_only_the_last_state() {
        let mut game = Game::new(true, false);
        assert_eq!(game.after(&[START, END]), NOTHING, "it's already over");
        assert_eq!(game.after(&[START, END, START]), ["start"]);
        assert_eq!(game.after(&[END, START, END]), ["stop"]);
        assert_eq!(game.after(&[START]), ["start"]);
        assert_eq!(game.after(&[END, START]), ["stop", "start"]);
    }

    #[test]
    fn a_restarted_recorder_continues_the_running_match() {
        let mut game = Game::new(true, false);
        game.after(&[START]);
        game.restart_recorder();
        assert_eq!(game.after(&[]), ["start"]);

        game.restart_recorder();
        assert_eq!(game.after(&[END]), NOTHING, "it ended in the meantime");
    }

    #[test]
    fn a_match_never_ends_a_recording_the_user_started() {
        let mut game = Game::new(true, false);
        game.after(&[START]);
        game.0.set_owns_recording(false);
        assert_eq!(game.after(&[END]), NOTHING);
    }

    #[test]
    fn stop_holds_for_the_running_match_only() {
        let mut game = Game::new(true, false);
        game.after(&[START]);
        game.0.user_stopped();
        game.restart_recorder();
        assert_eq!(game.after(&[]), NOTHING);
        assert!(!game.0.take_release(), "the match is still running");
        assert_eq!(game.after(&[START]), ["start"], "another match");
        assert!(game.0.take_release() && !game.0.take_release());

        // Pressed while the recorder was restarting.
        game.restart_recorder();
        game.0.user_stopped();
        assert_eq!(game.after(&[]), NOTHING);

        // And one of the menu.
        assert_eq!(game.after(&[END]), NOTHING);
        assert!(game.0.take_release());
        game.0.user_stopped();
        assert!(game.0.take_release());
        assert_eq!(game.after(&[START]), ["start"]);
    }

    #[test]
    fn a_new_plugin_session_skips_the_match_the_user_stopped() {
        let mut game = Game::new(true, true);
        assert_eq!(game.after(&[START]), NOTHING);
        assert_eq!(game.after(&[END, START]), ["start"]);
        // The old decline doesn't come back with the next recorder.
        game.restart_recorder();
        assert_eq!(game.after(&[]), ["start"]);

        // That match was over before the new session began.
        let mut game = Game::new(true, true);
        game.0.plugin_has_read_state();
        assert_eq!(game.after(&[START]), ["start"]);
    }

    #[test]
    fn stop_before_the_plugin_knows_the_state_is_about_a_running_match() {
        let mut game = Game::new(true, false);
        game.0.user_stopped();
        assert!(!game.0.take_release());
        game.0.match_started();
        game.0.plugin_has_read_state();
        assert_eq!(game.after(&[]), NOTHING, "it was running all along");
        assert_eq!(game.after(&[END, START]), ["start"]);

        let mut game = Game::new(true, false);
        game.0.user_stopped();
        game.0.plugin_has_read_state();
        // Nothing else has looked at it before the next match is reported.
        assert_eq!(game.after(&[START]), ["start"]);
        assert!(game.0.take_release(), "it was the menu");
    }

    #[test]
    fn without_the_setting_matches_change_nothing() {
        let mut game = Game::new(false, false);
        assert_eq!(game.after(&[START]), NOTHING);
        game.restart_recorder();
        assert_eq!(game.after(&[END]), NOTHING);
        assert!(game.0.problem(None, "CS2").is_none());
    }

    #[test]
    fn a_broken_plugin_is_reported_once_and_honestly() {
        let problem = |game: &mut Game| match game.0.problem(None, "CS2") {
            Some(Event::MatchRecordingProblem { title, .. }) => title,
            _ => "",
        };
        let mut idle = Game::new(true, false);
        assert!(problem(&mut idle).contains("aren't being recorded"));
        assert_eq!(problem(&mut idle), "");

        let mut playing = Game::new(true, false);
        playing.after(&[START]);
        assert!(problem(&mut playing).contains("run too long"));
    }
}

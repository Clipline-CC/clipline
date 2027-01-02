//! Full recordings that follow the matches a plugin reports.

use super::*;
use crate::plugin_driver::PluginSessionController;

/// Every supported source sends something well before this, in menus too.
const NO_DATA_AFTER: Duration = Duration::from_secs(180);

/// Starts and finishes full recordings as matches come and go. A recording the
/// user started is theirs: matches never stop or split it.
pub(super) struct MatchRecording {
    enabled: bool,
    /// The running full recording was started by a match.
    owns_recording: bool,
    /// The plugin session outlives a recorder restart and won't report a
    /// running match again, so this recorder has to pick it up.
    resume: bool,
    /// The user stopped this match's recording before the recorder restarted.
    declined: bool,
    since: Instant,
    warned: bool,
}

impl MatchRecording {
    pub(super) fn new(opts: &ServiceOptions, in_match: bool) -> Self {
        Self {
            enabled: opts.record_matches,
            owns_recording: false,
            resume: in_match && !opts.match_declined,
            declined: opts.match_declined && !in_match,
            since: Instant::now(),
            warned: false,
        }
    }

    pub(super) fn match_started(&mut self, commands: &mut VecDeque<Cmd>) {
        self.resume = false;
        if !self.enabled || std::mem::take(&mut self.declined) {
            return;
        }
        self.match_ended(commands);
        commands.push_back(Cmd::StartMatchRecording);
    }

    pub(super) fn match_ended(&mut self, commands: &mut VecDeque<Cmd>) {
        (self.resume, self.declined) = (false, false);
        if self.owns_recording {
            commands.push_back(Cmd::StopMatchRecording);
        }
    }

    /// Call after handling what the plugin reported. `outside`: it has read
    /// the game's state by now, and no match is running.
    pub(super) fn settle(&mut self, outside: bool, commands: &mut VecDeque<Cmd>) {
        if outside {
            self.declined = false;
        }
        if std::mem::take(&mut self.resume) && self.enabled {
            commands.push_back(Cmd::StartMatchRecording);
        }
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
    ) -> Option<String> {
        if !self.enabled || self.warned {
            return None;
        }
        let failure = plugin.map_or_else(
            || Some("Its plugin is not available.".to_owned()),
            PluginSessionController::failure,
        );
        let message = match failure {
            Some(reason) if self.owns_recording => format!(
                "Clipline can't tell when this {game} match ends. It keeps recording until you stop it or close the game. {reason}"
            ),
            Some(reason) => {
                format!("{game} matches aren't being recorded in full. Replays still work. {reason}")
            }
            None if self.since.elapsed() >= NO_DATA_AFTER
                && plugin.is_some_and(|plugin| !plugin.has_data()) =>
            {
                format!("{game} matches aren't being recorded in full, because the game hasn't sent any data. Replays still work. Check its setup in Settings → Games.")
            }
            None => return None,
        };
        self.warned = true;
        Some(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Game {
        matches: MatchRecording,
        commands: VecDeque<Cmd>,
    }

    impl Game {
        fn new(record_matches: bool, match_declined: bool, in_match: bool) -> Self {
            let opts = ServiceOptions { record_matches, match_declined, ..ServiceOptions::default() };
            Self { matches: MatchRecording::new(&opts, in_match), commands: VecDeque::new() }
        }

        /// Runs what the recorder was told, and lists it.
        fn told(&mut self) -> Vec<&'static str> {
            let mut names = Vec::new();
            for cmd in self.commands.drain(..) {
                let start = matches!(cmd, Cmd::StartMatchRecording);
                self.matches.set_owns_recording(start);
                names.push(if start { "start" } else { "stop" });
            }
            names
        }

        fn start(&mut self) -> Vec<&'static str> {
            self.matches.match_started(&mut self.commands);
            self.told()
        }

        fn end(&mut self) -> Vec<&'static str> {
            self.matches.match_ended(&mut self.commands);
            self.told()
        }

        fn settle(&mut self, outside: bool) -> Vec<&'static str> {
            self.matches.settle(outside, &mut self.commands);
            self.told()
        }
    }

    const NOTHING: [&str; 0] = [];

    #[test]
    fn a_recording_follows_each_match() {
        let mut game = Game::new(true, false, false);
        assert_eq!(game.settle(true), NOTHING, "nothing to record in the menu");
        assert_eq!(game.start(), ["start"]);
        // A new match without an end in between gets its own recording.
        assert_eq!(game.start(), ["stop", "start"]);
        assert_eq!(game.end(), ["stop"]);
        assert_eq!(game.end(), NOTHING);
    }

    #[test]
    fn a_restarted_recorder_continues_the_running_match() {
        let mut game = Game::new(true, false, true);
        assert_eq!(game.settle(false), ["start"]);
        assert_eq!(game.settle(false), NOTHING, "only once");
    }

    #[test]
    fn a_match_that_ended_during_a_restart_is_not_continued_in_the_menu() {
        let mut game = Game::new(true, false, true);
        assert_eq!(game.end(), NOTHING);
        assert_eq!(game.settle(true), NOTHING);
    }

    #[test]
    fn a_match_never_ends_a_recording_the_user_started() {
        let mut game = Game::new(true, false, false);
        assert_eq!(game.start(), ["start"]);
        // Pressing Record during a match takes the recording over.
        game.matches.set_owns_recording(false);
        assert_eq!(game.end(), NOTHING);
    }

    #[test]
    fn stopping_a_match_holds_for_that_match_only() {
        // A new plugin session reports the running match again.
        let mut game = Game::new(true, true, false);
        assert_eq!(game.start(), NOTHING);
        assert_eq!(game.end(), NOTHING);
        assert_eq!(game.start(), ["start"]);

        // The stopped match was over before the recorder restarted.
        let mut game = Game::new(true, true, false);
        assert_eq!(game.settle(false), NOTHING);
        assert_eq!(game.settle(true), NOTHING);
        assert_eq!(game.start(), ["start"]);
    }

    #[test]
    fn without_the_setting_matches_change_nothing() {
        let mut game = Game::new(false, false, true);
        assert_eq!(game.settle(false), NOTHING);
        assert_eq!(game.start(), NOTHING);
        assert_eq!(game.end(), NOTHING);
        assert_eq!(game.matches.problem(None, "CS2"), None);
    }

    #[test]
    fn a_broken_plugin_is_reported_once_and_honestly() {
        let mut idle = Game::new(true, false, false);
        assert!(idle.matches.problem(None, "CS2").unwrap().contains("aren't being recorded"));
        assert_eq!(idle.matches.problem(None, "CS2"), None);

        let mut playing = Game::new(true, false, false);
        playing.start();
        assert!(playing.matches.problem(None, "CS2").unwrap().contains("keeps recording"));
    }
}

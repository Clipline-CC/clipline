//! Whether VALORANT is in a match, read from the log it writes itself. One
//! window covers menus, agent select and matches, so window metadata can't tell.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Seek, SeekFrom};
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Without a readable state for this long (log missing, or its format changed),
/// VALORANT counts as in a match: recording menus beats missing matches.
const UNKNOWN_STATE_GRACE: Duration = Duration::from_secs(180);

const STATE_CHANGE: &str = "Broadcasting state changed to ";

#[derive(Default)]
pub(crate) struct MatchWatcher {
    followed: Option<FollowedGame>,
}

/// One launch of the game. PIDs are recycled, so it is the PID plus the
/// process creation time.
struct FollowedGame {
    process_id: u32,
    created: Option<u64>,
    first_seen: Instant,
    log: LogFollower,
    in_match: Option<bool>,
    gave_up: bool,
}

impl MatchWatcher {
    pub(crate) fn in_match(&mut self, process_id: u32) -> bool {
        let created = crate::windows::process_creation_time(process_id).ok();
        self.poll(log_path().as_deref(), process_id, created, Instant::now())
    }

    fn poll(
        &mut self,
        log: Option<&Path>,
        process_id: u32,
        created: Option<u64>,
        now: Instant,
    ) -> bool {
        if !self
            .followed
            .as_ref()
            .is_some_and(|game| game.process_id == process_id && game.created == created)
        {
            self.followed = None;
        }
        let game = self.followed.get_or_insert(FollowedGame {
            process_id,
            created,
            first_seen: now,
            log: LogFollower::default(),
            in_match: None,
            gave_up: false,
        });
        if let Some(log) = log {
            // A missing or briefly locked log is retried on the next poll.
            let _ = game.read_new_lines(log);
        }
        game.in_match.unwrap_or_else(|| {
            let give_up = now.duration_since(game.first_seen) >= UNKNOWN_STATE_GRACE;
            if give_up && !game.gave_up {
                game.gave_up = true;
                tracing::warn!(event = "valorant_match_state_unknown");
            }
            give_up
        })
    }
}

impl FollowedGame {
    fn read_new_lines(&mut self, log: &Path) -> io::Result<()> {
        let Some(created) = self.created else {
            return Ok(());
        };
        let mut in_match = self.in_match;
        let restarted = self.log.read_new_lines(log, created, |line| {
            if let Some(state) = state_change(line) {
                in_match = Some(enter(in_match, state));
            }
        });
        self.in_match = if matches!(restarted, Ok(true)) { None } else { in_match };
        restarted.map(drop)
    }
}

fn enter(was_in_match: Option<bool>, state: &str) -> bool {
    let in_match = match state {
        "InGame" => true,
        // Loading: into a match, or back into the same one.
        "TransitionToInGame" => was_in_match.unwrap_or(false),
        _ => false,
    };
    if was_in_match != Some(in_match) {
        tracing::info!(event = "valorant_match_state", state, in_match);
    }
    in_match
}

/// Reads the lines added to a log since the last look.
#[derive(Default)]
pub(crate) struct LogFollower {
    offset: u64,
}

impl LogFollower {
    /// Ignores a log last written before `written_since` (a file time): an
    /// earlier launch left it, and may have crashed in a match. True when the
    /// log started over, to be read from its first line next time.
    pub(crate) fn read_new_lines(
        &mut self,
        log: &Path,
        written_since: u64,
        mut on_line: impl FnMut(&str),
    ) -> io::Result<bool> {
        let mut file = File::open(log)?;
        let metadata = file.metadata()?;
        if metadata.last_write_time() < written_since {
            return Ok(false);
        }
        if metadata.len() < self.offset {
            self.offset = 0;
            return Ok(true);
        }
        if metadata.len() == self.offset {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file);
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = reader.read_until(b'\n', &mut line)?;
            // A line still being written is read again once it is complete.
            if line.last() != Some(&b'\n') {
                return Ok(false);
            }
            self.offset += read as u64;
            on_line(&String::from_utf8_lossy(&line));
        }
    }
}

pub(crate) fn state_change(line: &str) -> Option<&str> {
    let (source, state) = line.split_once(STATE_CHANGE)?;
    source
        .contains("]LogGameFlowStateManager: ")
        .then(|| state.trim_end())
}

pub(crate) fn log_path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join(r"VALORANT\Saved\Logs\ShooterGame.log"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
    use std::io::Write;

    const PID: u32 = 42;

    struct Game {
        dir: TestDir,
        watcher: MatchWatcher,
        start: Instant,
    }

    impl Game {
        fn new() -> Self {
            Self {
                dir: TestDir::new("clipline-valorant-match", "log"),
                watcher: MatchWatcher::default(),
                start: Instant::now(),
            }
        }

        fn log(&self) -> PathBuf {
            self.dir.path().join("ShooterGame.log")
        }

        fn write(&self, text: &str) {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.log())
                .unwrap()
                .write_all(text.as_bytes())
                .unwrap();
        }

        fn poll_launch(&mut self, created: u64, after: Duration) -> bool {
            let log = self.log();
            self.watcher.poll(Some(&log), PID, Some(created), self.start + after)
        }

        fn in_match(&mut self) -> bool {
            self.poll_launch(1, Duration::ZERO)
        }

        fn in_match_after(&mut self, state: &str) -> bool {
            self.write(&state_line(state));
            self.in_match()
        }
    }

    fn state_line(state: &str) -> String {
        format!("[2027.01.02-09.35.03:503][ 83]LogGameFlowStateManager: [PlatformTime: 111.326565] Broadcasting state changed to {state}\r\n")
    }

    #[test]
    fn a_match_runs_from_in_game_until_the_menu() {
        let mut game = Game::new();
        for (state, in_match) in [
            ("TransitionToMainMenu", false),
            ("MainMenu", false),
            ("TransitionToPregame", false),
            ("Pregame", false),
            ("TransitionToInGame", false),
            ("InGame", true),
            ("TransitionToMainMenu", false),
            ("MainMenu", false),
            ("TransitionToWatchingReplay", false),
            ("WatchingReplay", false),
        ] {
            assert_eq!(game.in_match_after(state), in_match, "{state}");
        }
    }

    #[test]
    fn loading_back_into_a_match_does_not_end_it() {
        let mut game = Game::new();
        assert!(game.in_match_after("InGame"));
        assert!(game.in_match_after("TransitionToInGame"));
        assert!(game.in_match_after("InGame"));
        assert!(!game.in_match_after("PlatformFaulted"));
    }

    #[test]
    fn starting_clipline_during_a_match_finds_it() {
        let mut game = Game::new();
        game.write("\u{feff}Log file open, 01/02/27 01:34:25\r\n");
        for state in ["MainMenu", "TransitionToInGame", "InGame"] {
            game.write(&state_line(state));
        }
        game.write("[2027.01.02-09.35.03:507][ 83]LogGameFlowStateManager: Reconcile called with the current state: InGame. No action taken.\r\n");
        assert!(game.in_match());
    }

    #[test]
    fn a_line_counts_only_once_it_is_complete() {
        let mut game = Game::new();
        assert!(game.in_match_after("InGame"));
        let line = state_line("TransitionToInGame");
        // Cut so the unfinished line names another state.
        let (head, tail) = line.split_at(line.find("InGame").unwrap());
        game.write(head);
        assert!(game.in_match());
        game.write(tail);
        assert!(game.in_match());
        assert!(!game.in_match_after("MainMenu"));
    }

    #[test]
    fn similar_text_from_other_sources_is_ignored() {
        let mut game = Game::new();
        assert!(!game.in_match_after("MainMenu"));
        game.write("[2027.01.02-09.35.03:503][ 83]LogChat: Broadcasting state changed to InGame\r\n");
        assert!(!game.in_match());
    }

    #[test]
    fn a_log_left_in_a_match_by_a_crash_does_not_count_for_the_next_launch() {
        let mut game = Game::new();
        assert!(game.in_match_after("InGame"));
        let next_launch = std::fs::metadata(game.log()).unwrap().last_write_time() + 1;
        assert!(!game.poll_launch(next_launch, Duration::ZERO));

        std::fs::remove_file(game.log()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        game.write(&state_line("MainMenu"));
        game.write(&state_line("InGame"));
        assert!(game.poll_launch(next_launch, Duration::ZERO), "its own log counts");
    }

    #[test]
    fn a_game_without_a_readable_state_is_recorded_after_a_while() {
        let mut game = Game::new();
        assert!(!game.poll_launch(1, Duration::ZERO), "no log yet");
        game.write("LogInit: a format nobody knows\r\n");
        assert!(!game.poll_launch(1, UNKNOWN_STATE_GRACE - Duration::from_secs(1)));
        assert!(game.poll_launch(1, UNKNOWN_STATE_GRACE));
        game.write(&state_line("MainMenu"));
        assert!(!game.poll_launch(1, UNKNOWN_STATE_GRACE), "a real state wins");
        assert!(!game.poll_launch(1, UNKNOWN_STATE_GRACE * 2));
    }
}

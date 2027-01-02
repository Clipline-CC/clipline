//! The newest line of each kind from anywhere in a log. Clipline can start in
//! the middle of a match, long after the game logged which state it is in.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};

use clipline_plugin_protocol::CanonicalLogFileTail;

use super::log_tail::{log_entry, trim_line, MAX_BATCH_BYTES};
use super::redact;

const CHUNK: u64 = 256 * 1024;
const MAX_SCAN: u64 = 64 * 1024 * 1024;
const MAX_LINE: usize = MAX_BATCH_BYTES / 16;
/// How far ahead the line at the cut may end.
const MAX_CUT: u64 = 2 * MAX_BATCH_BYTES as u64;

pub(super) struct State {
    /// In the order the game wrote them.
    pub(super) lines: Vec<String>,
    /// Where the tail goes on. Nothing from here on was considered.
    pub(super) end: u64,
}

/// Searches the lines before `cut`, newest first, so a state that changed
/// recently is cheap. A line across the cut belongs to the search, unless the
/// game is still writing it: then it's left for the tail.
pub(super) fn read(file: &mut File, cut: u64, spec: &CanonicalLogFileTail) -> io::Result<State> {
    let line_end = end_of_line_at(file, cut)?;
    let end = line_end.unwrap_or(cut);
    let floor = end.saturating_sub(MAX_SCAN);
    let mut missing: Vec<_> = spec.state_prefixes.iter().map(|state| StatePrefix::new(state)).collect();
    let mut lines = Vec::new();
    let mut tail = line_end;
    let mut start = end;
    // The end of a line whose beginning is in an earlier chunk.
    let mut rest = Vec::new();
    let mut skipping_long_line = false;
    while start > floor && (!missing.is_empty() || tail.is_none()) {
        let from = start.saturating_sub(CHUNK).max(floor);
        let mut chunk = vec![0; (start - from) as usize];
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut chunk)?;
        start = from;
        if tail.is_none() {
            // The last line can still be growing.
            let Some(newline) = chunk.iter().rposition(|&byte| byte == b'\n') else { continue };
            chunk.truncate(newline + 1);
            tail = Some(from + chunk.len() as u64);
        }
        if skipping_long_line {
            let Some(newline) = chunk.iter().rposition(|&byte| byte == b'\n') else { continue };
            chunk.truncate(newline + 1);
            skipping_long_line = false;
        }
        chunk.append(&mut rest);
        let complete = if from == 0 {
            0
        } else {
            chunk.iter().position(|&byte| byte == b'\n').map_or(chunk.len(), |newline| newline + 1)
        };
        for line in chunk[complete..].split_inclusive(|&byte| byte == b'\n').rev() {
            let line = trim_line(line);
            let entry = log_entry(line, spec.line_format);
            if line.len() > MAX_LINE || !missing.iter().any(|state| state.matches(entry)) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(line) else { continue };
            missing.retain(|state| !state.matches(entry));
            lines.push(redact::redact(text));
        }
        chunk.truncate(complete);
        rest = chunk;
        if rest.len() > MAX_LINE {
            rest = Vec::new();
            skipping_long_line = true;
        }
    }
    lines.reverse();
    Ok(State { lines, end: tail.unwrap_or(start) })
}

/// `Start of the line*text after it`. Without a `*`, only the start counts.
struct StatePrefix<'a> {
    start: &'a [u8],
    then: &'a [u8],
}

impl<'a> StatePrefix<'a> {
    fn new(state: &'a str) -> Self {
        let (start, then) = state.split_once('*').unwrap_or((state, ""));
        Self { start: start.as_bytes(), then: then.as_bytes() }
    }

    fn matches(&self, entry: &[u8]) -> bool {
        entry.strip_prefix(self.start).is_some_and(|rest| {
            self.then.is_empty() || rest.windows(self.then.len()).any(|part| part == self.then)
        })
    }
}

fn end_of_line_at(file: &mut File, cut: u64) -> io::Result<Option<u64>> {
    if cut == 0 {
        return Ok(Some(0));
    }
    file.seek(SeekFrom::Start(cut - 1))?;
    let mut ahead = Vec::new();
    file.take(MAX_CUT).read_to_end(&mut ahead)?;
    Ok(ahead.iter().position(|&byte| byte == b'\n').map(|newline| cut + newline as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_plugin_protocol::LogLineFormat;
    use clipline_test_utils::TestDir;

    fn read_log(log: &[u8], spec: &CanonicalLogFileTail) -> State {
        read_before(log, log.len(), spec)
    }

    fn read_before(log: &[u8], cut: usize, spec: &CanonicalLogFileTail) -> State {
        let dir = TestDir::new("clipline-log-state", "log");
        let path = dir.path().join("Game.log");
        std::fs::write(&path, log).unwrap();
        read(&mut File::open(&path).unwrap(), cut as u64, spec).unwrap()
    }

    fn states(prefixes: &[&str]) -> CanonicalLogFileTail {
        CanonicalLogFileTail {
            state_prefixes: prefixes.iter().map(|prefix| (*prefix).into()).collect(),
            line_format: LogLineFormat::Unreal,
            ..Default::default()
        }
    }

    #[test]
    fn finds_the_newest_of_each_kind_far_back_and_in_file_order() {
        let time = "[2027.01.02-09.35.03:503][ 83]";
        let mut log = format!("{time}LogState: Menu\r\n{time}LogMap: Ascent token=secret\r\n{time}LogState: InGame\r\n");
        let noise = format!("{time}LogNet: {}\r\n", "x".repeat(200));
        // Long enough for lines to straddle several chunks.
        log.push_str(&noise.repeat(5_000));
        let complete = log.len() as u64;
        log.push_str("[2027.01.02-09.35.04:503][ 84]LogState: Me");

        let state = read_log(log.as_bytes(), &states(&["LogState: ", "LogMap: ", "LogAgent: "]));
        assert_eq!(
            state.lines,
            [format!("{time}LogMap: Ascent token=[REDACTED]"), format!("{time}LogState: InGame")]
        );
        assert_eq!(state.end, complete, "the growing line is left for the tail");
    }

    #[test]
    fn a_star_skips_other_lines_with_the_same_start() {
        let log = b"LogFlow: [1.5] changed to InGame\nLogFlow: [2.5] changed to Loading\nLogFlow: [3.5] checked InGame\n";
        let spec = states(&["LogFlow: [*] changed to InGame", "LogFlow: [*] changed to "]);
        assert_eq!(
            read_log(log, &spec).lines,
            ["LogFlow: [1.5] changed to InGame", "LogFlow: [2.5] changed to Loading"]
        );
    }

    #[test]
    fn a_log_without_state_or_lines_is_fine() {
        for (log, end) in [("", 0), ("LogNet: a\n", 10), ("LogState: cut off", 0)] {
            let state = read_log(log.as_bytes(), &states(&["LogState: "]));
            assert!(state.lines.is_empty(), "{log}");
            assert_eq!(state.end, end, "{log}");
        }
    }

    #[test]
    fn a_line_across_the_cut_is_searched_but_not_followed_again() {
        let log = b"LogState: InGame\nLogRound: 5\nLogRound: 6\n";
        let spec = states(&["LogState: ", "LogRound: "]);
        // In the middle of round 5, and right before it.
        for (cut, newest) in [(20, "LogRound: 5"), (17, "LogState: InGame")] {
            let state = read_before(log, cut, &spec);
            assert_eq!(state.lines.last().unwrap(), newest);
            assert_eq!(state.end, if cut == 20 { 29 } else { 17 });
        }
    }

    #[test]
    fn lines_stay_whole_across_chunks_and_long_ones_are_skipped() {
        let line = "LogState: InGame\n";
        let (chunk, spec) = (CHUNK as usize, states(&["LogState: "]));
        for bytes_after in chunk - 20..chunk + 3 {
            let short = format!("LogNet: a\n{line}{}", "x\n".repeat(bytes_after / 2));
            assert_eq!(read_log(short.as_bytes(), &spec).lines, [line.trim()], "{bytes_after}");
            for long in [bytes_after, 3 * chunk + bytes_after] {
                let long = format!("{line}LogState: {}\n", "x".repeat(long));
                assert_eq!(read_log(long.as_bytes(), &spec).lines, [line.trim()], "{bytes_after}");
            }
        }
    }
}

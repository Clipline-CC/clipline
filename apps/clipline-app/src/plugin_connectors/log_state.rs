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

pub(super) struct State {
    /// In the order the game wrote them.
    pub(super) lines: Vec<String>,
    /// Where the next line starts. Anything from here on hasn't been read.
    pub(super) end: u64,
}

/// Searches backwards from `end`, so a state that changed recently is cheap.
pub(super) fn read(file: &mut File, end: u64, spec: &CanonicalLogFileTail) -> io::Result<State> {
    let floor = end.saturating_sub(MAX_SCAN);
    let mut missing: Vec<_> = spec.state_prefixes.iter().map(String::as_bytes).collect();
    let mut lines = Vec::new();
    let mut tail = None;
    let mut start = end;
    // The end of a line whose beginning is in an earlier chunk.
    let mut rest = Vec::new();
    while start > floor && (!missing.is_empty() || tail.is_none()) && rest.len() < CHUNK as usize {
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
        chunk.append(&mut rest);
        let complete = if from == 0 {
            0
        } else {
            chunk.iter().position(|&byte| byte == b'\n').map_or(chunk.len(), |newline| newline + 1)
        };
        for line in chunk[complete..].split_inclusive(|&byte| byte == b'\n').rev() {
            let line = trim_line(line);
            let entry = log_entry(line, spec.line_format);
            if line.len() > MAX_LINE || !missing.iter().any(|prefix| entry.starts_with(prefix)) {
                continue;
            }
            let Ok(text) = std::str::from_utf8(line) else { continue };
            missing.retain(|prefix| !entry.starts_with(prefix));
            lines.push(redact::redact(text));
        }
        chunk.truncate(complete);
        rest = chunk;
    }
    lines.reverse();
    Ok(State { lines, end: tail.unwrap_or(start) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_plugin_protocol::LogLineFormat;
    use clipline_test_utils::TestDir;

    fn read_log(log: &[u8], spec: &CanonicalLogFileTail) -> State {
        let dir = TestDir::new("clipline-log-state", "log");
        let path = dir.path().join("Game.log");
        std::fs::write(&path, log).unwrap();
        read(&mut File::open(&path).unwrap(), log.len() as u64, spec).unwrap()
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
    fn a_log_without_state_or_lines_is_fine() {
        for (log, end) in [("", 0), ("LogNet: a\n", 10), ("LogState: cut off", 0)] {
            let state = read_log(log.as_bytes(), &states(&["LogState: "]));
            assert!(state.lines.is_empty(), "{log}");
            assert_eq!(state.end, end, "{log}");
        }
    }

    #[test]
    fn every_chunk_boundary_keeps_lines_whole() {
        let line = "LogState: InGame\n";
        for padding in CHUNK as usize - 20..CHUNK as usize + 3 {
            let log = format!("LogNet: a\n{line}{}\n", "x".repeat(padding));
            let log = format!("{log}{line}{}", "LogNet: b\n".repeat(padding / 10));
            assert_eq!(read_log(log.as_bytes(), &states(&["LogState: "])).lines, ["LogState: InGame"], "{padding}");
        }
    }
}

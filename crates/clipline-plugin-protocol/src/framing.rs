//! Bounded pre-newline JSONL framing.
//!
//! Never buffers past `max_bytes` while scanning for `\n`, preventing OOM from
//! newline-less floods. Plan-defined encoded-frame caps:
//! - Step/reply frames: **1 MiB** (`MAX_STEP_FRAME_BYTES`)
//! - Init frames: **2 MiB** (`MAX_INIT_FRAME_BYTES`)

use std::fmt;
use std::io::{self, BufRead, Write};

pub const MAX_STEP_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_INIT_FRAME_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum FrameError {
    Io(io::Error),
    FrameTooLarge { limit: usize },
    InvalidUtf8(std::string::FromUtf8Error),
    Truncated,
    ContainsNewline,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "frame I/O error: {err}"),
            Self::FrameTooLarge { limit } => {
                write!(f, "JSONL frame exceeds {limit}-byte limit")
            }
            Self::InvalidUtf8(err) => write!(f, "JSONL frame is not valid UTF-8: {err}"),
            Self::Truncated => write!(f, "JSONL frame truncated before newline"),
            Self::ContainsNewline => write!(f, "JSONL payload contains an embedded newline"),
        }
    }
}

impl std::error::Error for FrameError {}

impl From<io::Error> for FrameError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Read a single `\n`-terminated UTF-8 line whose payload (excluding trailing
/// `\r\n` or `\n`) is at most `max_bytes`.
///
/// - Returns `Ok(None)` on clean EOF at the start of a line.
/// - Returns `Err(FrameError::Truncated)` on EOF after reading >= 1 byte without `\n`.
/// - Returns `Err(FrameError::FrameTooLarge)` **before** reading past `max_bytes + 2`
///   bytes, so a newline-less flood cannot allocate unbounded memory.
pub fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, FrameError> {
    let mut buf = Vec::new();
    let hard_cap = max_bytes.saturating_add(2); // room for optional `\r\n`

    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(FrameError::Truncated);
        }

        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len().saturating_add(take) > hard_cap {
                reader.consume(take);
                return Err(FrameError::FrameTooLarge { limit: max_bytes });
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);

            // Strip trailing '\n' and optional '\r'.
            if buf.last() == Some(&b'\n') {
                buf.pop();
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            if buf.len() > max_bytes {
                return Err(FrameError::FrameTooLarge { limit: max_bytes });
            }
            return String::from_utf8(buf)
                .map(Some)
                .map_err(FrameError::InvalidUtf8);
        }

        let len = available.len();
        if buf.len().saturating_add(len) > hard_cap {
            let consume_now = hard_cap.saturating_sub(buf.len()).max(1).min(len);
            reader.consume(consume_now);
            return Err(FrameError::FrameTooLarge { limit: max_bytes });
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
}

/// Write a single JSONL frame whose encoded byte length is at most `max_bytes`.
pub fn write_bounded_line<W: Write>(
    writer: &mut W,
    json_bytes: &[u8],
    max_bytes: usize,
) -> Result<(), FrameError> {
    if json_bytes.len() > max_bytes {
        return Err(FrameError::FrameTooLarge { limit: max_bytes });
    }
    if json_bytes.iter().any(|&b| b == b'\n' || b == b'\r') {
        return Err(FrameError::ContainsNewline);
    }
    writer.write_all(json_bytes)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Cursor};

    #[test]
    fn read_bounded_line_enforces_exact_boundary_and_rejects_floods_without_newline() {
        let exact = format!("{}\n", "a".repeat(16));
        let mut reader = BufReader::new(Cursor::new(exact.as_bytes()));
        assert_eq!(read_bounded_line(&mut reader, 16).unwrap().unwrap().len(), 16);
        assert_eq!(read_bounded_line(&mut reader, 16).unwrap(), None);

        let crlf_exact = format!("{}\r\n", "b".repeat(16));
        let mut reader = BufReader::new(Cursor::new(crlf_exact.as_bytes()));
        assert_eq!(read_bounded_line(&mut reader, 16).unwrap().unwrap().len(), 16);

        let over_by_one = format!("{}\n", "c".repeat(17));
        let mut reader = BufReader::new(Cursor::new(over_by_one.as_bytes()));
        assert!(matches!(
            read_bounded_line(&mut reader, 16),
            Err(FrameError::FrameTooLarge { limit: 16 })
        ));

        // 4 MiB without any newline must fail immediately at the 16-byte cap.
        let flood = vec![b'x'; 4 * 1024 * 1024];
        let mut reader = BufReader::with_capacity(8, Cursor::new(flood));
        assert!(matches!(
            read_bounded_line(&mut reader, 16),
            Err(FrameError::FrameTooLarge { limit: 16 })
        ));
    }

    #[test]
    fn read_bounded_line_rejects_truncated_reply_and_invalid_utf8() {
        let mut truncated = BufReader::new(Cursor::new(b"{\"type\":\"ready\""));
        assert!(matches!(
            read_bounded_line(&mut truncated, 1024),
            Err(FrameError::Truncated)
        ));

        let mut bad_utf8 = BufReader::new(Cursor::new(b"{\"bad\":\"\xff\"}\n"));
        assert!(matches!(
            read_bounded_line(&mut bad_utf8, 1024),
            Err(FrameError::InvalidUtf8(_))
        ));
    }

    #[test]
    fn write_bounded_line_enforces_limit_and_rejects_newlines() {
        let mut out = Vec::new();
        write_bounded_line(&mut out, b"{\"ok\":true}", 16).unwrap();
        assert_eq!(out, b"{\"ok\":true}\n");

        assert!(matches!(
            write_bounded_line(&mut out, &[b'a'; 17], 16),
            Err(FrameError::FrameTooLarge { limit: 16 })
        ));
        assert!(matches!(
            write_bounded_line(&mut out, b"{\"a\":1}\n{\"b\":2}", 64),
            Err(FrameError::ContainsNewline)
        ));
    }
}

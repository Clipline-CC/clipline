//! Timestamp strings Clipline writes to disk and logs. They keep the exact
//! formats chrono produced before the move to `jiff`, so support bundles,
//! diagnostics and marker sidecars written by older builds stay consistent
//! with new ones.

use std::time::SystemTime;

use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::Offset;
use jiff::Timestamp;

/// chrono's `SecondsFormat::AutoSi`: 0, 3, 6 or 9 fractional digits,
/// whichever represents the value exactly.
fn auto_si_digits(timestamp: Timestamp) -> u8 {
    let nanos = timestamp.subsec_nanosecond().unsigned_abs();
    if nanos == 0 {
        0
    } else if nanos.is_multiple_of(1_000_000) {
        3
    } else if nanos.is_multiple_of(1_000) {
        6
    } else {
        9
    }
}

/// RFC 3339 in UTC with a `+00:00` offset, as chrono's `to_rfc3339()` wrote
/// it: `2015-10-21T07:28:00+00:00`, `2015-10-21T07:28:00.120+00:00`.
pub(crate) fn rfc3339_utc(timestamp: Timestamp) -> String {
    DateTimePrinter::new()
        .precision(Some(auto_si_digits(timestamp)))
        .timestamp_with_offset_to_string(&timestamp, Offset::UTC)
}

/// RFC 3339 in UTC with exactly three fractional digits and a `Z` suffix:
/// `2015-10-21T07:28:00.000Z`. Diagnostics log lines use this.
pub(crate) fn rfc3339_utc_millis(timestamp: Timestamp) -> String {
    DateTimePrinter::new()
        .precision(Some(3))
        .timestamp_to_string(&timestamp)
}

/// A system time as a timestamp. Times outside jiff's ±9999-year range
/// saturate rather than fail; real file and clock times never get there.
pub(crate) fn timestamp_from_system(time: SystemTime) -> Timestamp {
    Timestamp::try_from(time).unwrap_or_else(|_| {
        if time < SystemTime::UNIX_EPOCH {
            Timestamp::MIN
        } else {
            Timestamp::MAX
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn rfc3339_utc_matches_chronos_to_rfc3339() {
        for (input, expected) in [
            ("2015-10-21T07:28:00Z", "2015-10-21T07:28:00+00:00"),
            ("2015-10-21T07:28:00.12Z", "2015-10-21T07:28:00.120+00:00"),
            ("2015-10-21T07:28:00.000001Z", "2015-10-21T07:28:00.000001+00:00"),
            ("2015-10-21T07:28:00.123456789Z", "2015-10-21T07:28:00.123456789+00:00"),
            ("2015-10-21T02:28:00-05:00", "2015-10-21T07:28:00+00:00"),
            ("1969-12-31T23:59:59.5Z", "1969-12-31T23:59:59.500+00:00"),
        ] {
            assert_eq!(rfc3339_utc(at(input)), expected, "{input}");
        }
    }

    #[test]
    fn diagnostics_timestamps_always_carry_milliseconds() {
        assert_eq!(rfc3339_utc_millis(at("2015-10-21T07:28:00Z")), "2015-10-21T07:28:00.000Z");
        assert_eq!(
            rfc3339_utc_millis(at("2015-10-21T07:28:00.123456789Z")),
            "2015-10-21T07:28:00.123Z"
        );
    }

    #[test]
    fn system_times_convert_exactly_and_saturate_at_the_edges() {
        let time = SystemTime::UNIX_EPOCH + Duration::new(1_445_412_480, 120_000_000);
        assert_eq!(timestamp_from_system(time), at("2015-10-21T07:28:00.12Z"));
        let far = SystemTime::UNIX_EPOCH + Duration::from_secs(400_000_000_000);
        assert_eq!(timestamp_from_system(far), Timestamp::MAX);
    }
}

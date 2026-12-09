use std::{fs, path::Path};

use clipline_plugin_protocol::MAX_EVENT_BYTES;

use super::{TimedEvent, DEFAULT_T0_UNIX_MS};
#[derive(Clone, Copy)]
enum ObsAnchor {
    /// Exact integer millisecond recording offset (used for synthetic and `ts_ms`-derived clocks
    /// so sums like `60ms + 3 * 200ms` produce `0.66` without floating-point accumulation drift).
    Millis(i64),
    /// Explicit floating-point `obs_recording_s` preserving any sub-millisecond precision.
    ExactSeconds(f64),
}

impl ObsAnchor {
    fn from_seconds(s: f64) -> Self {
        let rounded = (s * 1000.0).round();
        if rounded.is_finite() && rounded >= 0.0 && rounded <= (i64::MAX as f64) {
            let ms = rounded as i64;
            if (ms as f64 / 1000.0) == s {
                return Self::Millis(ms);
            }
        }
        Self::ExactSeconds(s)
    }

    fn add_ms(self, delta_ms: i64) -> Self {
        match self {
            Self::Millis(ms) => Self::Millis(ms.saturating_add(delta_ms).max(0)),
            Self::ExactSeconds(s) => Self::ExactSeconds((s + delta_ms as f64 / 1000.0).max(0.0)),
        }
    }

    fn as_seconds(self) -> f64 {
        match self {
            Self::Millis(ms) => ms as f64 / 1000.0,
            Self::ExactSeconds(s) => s,
        }
    }
}

pub(super) fn load_fixture_events(path: &Path, step_ms: u64) -> Result<Vec<TimedEvent>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("read capture fixture {}: {e}", path.display()))?;
    // Strip optional UTF-8 BOM (e.g. files written by Windows PowerShell 5.1 Set-Content -Encoding utf8).
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut events = Vec::new();
    let step_ms_i64 = i64::try_from(step_ms).unwrap_or(i64::MAX);
    let mut last_now_unix_ms: Option<i64> = None;
    let mut synthetic_obs_anchor: Option<(ObsAnchor, u64)> = None;
    let mut ts_anchor: Option<(i64, ObsAnchor)> = None;

    for (line_idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let line_no = line_idx + 1;
        if trimmed.len() > MAX_EVENT_BYTES {
            return Err(format!(
                "fixture line {line_no} size {} exceeds {MAX_EVENT_BYTES}-byte limit",
                trimmed.len()
            ));
        }
        let val: serde_json::Value = serde_json::from_str(trimmed)
            .map_err(|e| format!("fixture line {line_no} is not valid JSON: {e}"))?;

        let default_now = last_now_unix_ms
            .map(|prev| prev.saturating_add(step_ms_i64))
            .unwrap_or(DEFAULT_T0_UNIX_MS);
        let next_synthetic_obs = |anchor: &mut Option<(ObsAnchor, u64)>| -> ObsAnchor {
            match anchor {
                Some((base, steps)) => {
                    *steps = steps.saturating_add(1);
                    let delta_ms = i64::try_from(steps.saturating_mul(step_ms)).unwrap_or(i64::MAX);
                    base.add_ms(delta_ms)
                }
                None => {
                    let initial = ObsAnchor::Millis(1000);
                    *anchor = Some((initial, 0));
                    initial
                }
            }
        };

        let ts_ms = val.get("ts_ms").and_then(|v| {
            v.as_i64().or_else(|| {
                v.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.round() as i64)
            })
        });
        let explicit_now = val.get("now_unix_ms").and_then(|v| v.as_i64());
        let explicit_obs = val
            .get("obs_recording_s")
            .and_then(|v| v.as_f64())
            .filter(|f| f.is_finite() && *f >= 0.0);

        let now_unix_ms = explicit_now.or(ts_ms).unwrap_or(default_now);
        let obs_anchor = if let Some(obs) = explicit_obs {
            let exact = ObsAnchor::from_seconds(obs);
            if let Some(ts) = ts_ms {
                // Always refresh the anchor when a row provides both clocks.
                ts_anchor = Some((ts, exact));
            }
            synthetic_obs_anchor = Some((exact, 0));
            exact
        } else if let Some(ts) = ts_ms {
            let (base_ts, base_obs) = match ts_anchor {
                Some(anchor) => anchor,
                None => {
                    // First row starting with `ts_ms` anchors at 0 ms; if leading
                    // untimed rows already advanced the clock, anchor at the next
                    // synthetic timestamp so recording time never rewinds.
                    let anchor_obs = if synthetic_obs_anchor.is_some() {
                        next_synthetic_obs(&mut synthetic_obs_anchor)
                    } else {
                        ObsAnchor::Millis(0)
                    };
                    ts_anchor = Some((ts, anchor_obs));
                    (ts, anchor_obs)
                }
            };
            let obs = base_obs.add_ms(ts.saturating_sub(base_ts));
            synthetic_obs_anchor = Some((obs, 0));
            obs
        } else {
            next_synthetic_obs(&mut synthetic_obs_anchor)
        };

        last_now_unix_ms = Some(now_unix_ms);

        events.push(TimedEvent {
            line_no,
            raw_json: trimmed.to_string(),
            now_unix_ms,
            obs_recording_s: obs_anchor.as_seconds(),
        });
    }

    Ok(events)
}

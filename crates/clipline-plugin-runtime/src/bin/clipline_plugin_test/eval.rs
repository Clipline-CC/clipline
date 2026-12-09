use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use clipline_events::PluginMarker;
use serde::{Deserialize, Serialize};

use super::read_json;

#[derive(Deserialize)]
pub(super) struct GroundTruthFile {
    events: Vec<GroundTruthEvent>,
}

#[derive(Deserialize)]
struct GroundTruthEvent {
    kind: String,
    t_s: f64,
    #[serde(rename = "label")]
    _label: Option<String>,
}

impl GroundTruthFile {
    pub fn load(path: &Path) -> Result<Self, String> {
        let truth: Self = read_json(path)?;
        for (index, event) in truth.events.iter().enumerate() {
            if event.kind.trim().is_empty() || !event.t_s.is_finite() || event.t_s < 0.0 {
                return Err(format!(
                    "ground truth {} event {} requires a nonempty kind and a finite, nonnegative t_s",
                    path.display(),
                    index + 1
                ));
            }
        }
        Ok(truth)
    }
}

#[derive(Serialize)]
pub(super) struct EvaluationReport<'a> {
    tolerance_ms: f64,
    overall: Metrics,
    per_kind: BTreeMap<&'a str, Metrics>,
}

#[derive(Serialize)]
struct Metrics {
    tp: usize,
    fp: usize,
    #[serde(rename = "fn")]
    fn_count: usize,
    precision: f64,
    recall: f64,
    f1: f64,
    median_abs_err_ms: Option<f64>,
    max_abs_err_ms: Option<f64>,
    unmatched_fp_s: Vec<f64>,
    unmatched_fn_s: Vec<f64>,
}

#[derive(Default)]
struct Matches {
    errors_ms: Vec<f64>,
    unmatched_fp_s: Vec<f64>,
    unmatched_fn_s: Vec<f64>,
}

impl Matches {
    fn metrics(mut self) -> Metrics {
        let tp = self.errors_ms.len();
        let fp = self.unmatched_fp_s.len();
        let fn_count = self.unmatched_fn_s.len();
        self.errors_ms.sort_by(f64::total_cmp);
        self.unmatched_fp_s.sort_by(f64::total_cmp);
        self.unmatched_fn_s.sort_by(f64::total_cmp);
        let median_abs_err_ms = tp
            .checked_sub(1)
            .map(|last| self.errors_ms[last / 2] / 2.0 + self.errors_ms[tp / 2] / 2.0);
        Metrics {
            tp,
            fp,
            fn_count,
            precision: tp as f64 / (tp + fp).max(1) as f64,
            recall: tp as f64 / (tp + fn_count).max(1) as f64,
            f1: (2 * tp) as f64 / (2 * tp + fp + fn_count).max(1) as f64,
            median_abs_err_ms,
            max_abs_err_ms: self.errors_ms.last().copied(),
            unmatched_fp_s: self.unmatched_fp_s,
            unmatched_fn_s: self.unmatched_fn_s,
        }
    }
}

#[derive(Default)]
struct EventTimes {
    truth: Vec<f64>,
    predictions: Vec<f64>,
}

impl EventTimes {
    fn match_nearest(mut self, tolerance_s: f64) -> Matches {
        self.truth.sort_by(f64::total_cmp);
        self.predictions.sort_by(f64::total_cmp);
        let mut candidates = Vec::new();
        for (ti, &truth) in self.truth.iter().enumerate() {
            // Allow roundoff at a decimal boundary such as 1.1 - 1.0 versus 0.1.
            let tolerance = tolerance_s + f64::EPSILON * truth * f64::from(tolerance_s > 0.0);
            let first = self
                .predictions
                .partition_point(|&p| p < truth && truth - p > tolerance);
            for (pi, &prediction) in self.predictions.iter().enumerate().skip(first) {
                let error = (prediction - truth).abs();
                if error > tolerance {
                    break;
                }
                candidates.push((error, ti, pi));
            }
        }
        candidates
            .sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));

        let mut truth_matched = vec![false; self.truth.len()];
        let mut prediction_matched = vec![false; self.predictions.len()];
        let mut result = Matches::default();
        for (error, ti, pi) in candidates {
            if !truth_matched[ti] && !prediction_matched[pi] {
                truth_matched[ti] = true;
                prediction_matched[pi] = true;
                result.errors_ms.push(error * 1000.0);
            }
        }
        result.unmatched_fn_s = unmatched(self.truth, truth_matched);
        result.unmatched_fp_s = unmatched(self.predictions, prediction_matched);
        result
    }
}

fn unmatched(times: Vec<f64>, matched: Vec<bool>) -> Vec<f64> {
    times
        .into_iter()
        .zip(matched)
        .filter_map(|(t, matched)| (!matched).then_some(t))
        .collect()
}

pub(super) fn evaluate_predictions<'a>(
    truth: &'a GroundTruthFile,
    predicted_markers: &'a [PluginMarker],
    tolerance_s: f64,
) -> EvaluationReport<'a> {
    let mut kinds = BTreeMap::<&str, EventTimes>::new();
    for event in &truth.events {
        kinds.entry(&event.kind).or_default().truth.push(event.t_s);
    }
    for marker in predicted_markers {
        kinds
            .entry(&marker.kind)
            .or_default()
            .predictions
            .push(marker.t_s);
    }
    let mut overall = Matches::default();
    let mut per_kind = BTreeMap::new();
    for (kind, times) in kinds {
        let matches = times.match_nearest(tolerance_s);
        overall.errors_ms.extend_from_slice(&matches.errors_ms);
        overall
            .unmatched_fp_s
            .extend_from_slice(&matches.unmatched_fp_s);
        overall
            .unmatched_fn_s
            .extend_from_slice(&matches.unmatched_fn_s);
        per_kind.insert(kind, matches.metrics());
    }
    EvaluationReport {
        tolerance_ms: tolerance_s * 1000.0,
        overall: overall.metrics(),
        per_kind,
    }
}

impl fmt::Display for EvaluationReport<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "Ground truth evaluation (tolerance {:.3} ms)",
            self.tolerance_ms
        )?;
        writeln!(
            f,
            "{:<20} {:>5} {:>5} {:>5} {:>9} {:>9} {:>9} {:>10} {:>10}",
            "Kind", "TP", "FP", "FN", "Precision", "Recall", "F1", "Median ms", "Max ms"
        )?;
        let timing = |error: Option<f64>| error.map_or_else(|| "-".into(), |ms| format!("{ms:.3}"));
        let rows = self.per_kind.iter().map(|(&kind, m)| (kind, m));
        for (kind, m) in rows.clone().chain([("Overall", &self.overall)]) {
            writeln!(
                f,
                "{kind:<20} {:>5} {:>5} {:>5} {:>9.3} {:>9.3} {:>9.3} {:>10} {:>10}",
                m.tp,
                m.fp,
                m.fn_count,
                m.precision,
                m.recall,
                m.f1,
                timing(m.median_abs_err_ms),
                timing(m.max_abs_err_ms)
            )?;
        }
        for (kind, m) in rows {
            if !m.unmatched_fp_s.is_empty() {
                writeln!(f, "{kind} unmatched FP (s) {:?}", m.unmatched_fp_s)?;
            }
            if !m.unmatched_fn_s.is_empty() {
                writeln!(f, "{kind} unmatched FN (s) {:?}", m.unmatched_fn_s)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "eval_tests.rs"]
mod tests;

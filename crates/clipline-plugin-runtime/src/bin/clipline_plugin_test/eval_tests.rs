use super::*;

fn truth(events: &[(&str, f64)]) -> GroundTruthFile {
    let events = events
        .iter()
        .map(|(kind, t_s)| serde_json::json!({"kind":kind,"t_s":t_s,"label":"optional"}))
        .collect::<Vec<_>>();
    serde_json::from_value(serde_json::json!({"events":events})).unwrap()
}

fn markers(events: &[(&str, f64)]) -> Vec<PluginMarker> {
    events
        .iter()
        .enumerate()
        .map(|(id, (kind, t_s))| {
            serde_json::from_value(serde_json::json!({
                "id": id.to_string(), "kind": kind, "t_s": t_s,
                "importance": 10, "involves_local_player": true
            }))
            .unwrap()
        })
        .collect()
}

#[test]
fn metrics_are_per_kind_and_micro_averaged() {
    let expected = truth(&[("kill", 1.0), ("kill", 2.0), ("plant", 3.0)]);
    let predicted = markers(&[
        ("kill", 1.125),
        ("kill", 4.0),
        ("plant", 3.0625),
        ("end", 5.0),
    ]);
    let report = evaluate_predictions(&expected, &predicted, 0.25);
    let kill = &report.per_kind["kill"];
    assert_eq!((kill.tp, kill.fp, kill.fn_count), (1, 1, 1));
    assert_eq!((kill.precision, kill.recall, kill.f1), (0.5, 0.5, 0.5));
    assert_eq!(kill.unmatched_fp_s, [4.0]);
    assert_eq!(kill.unmatched_fn_s, [2.0]);
    assert_eq!(
        (
            report.overall.tp,
            report.overall.fp,
            report.overall.fn_count
        ),
        (2, 2, 1)
    );
    assert_eq!(report.overall.precision, 0.5);
    assert_eq!(report.overall.recall, 2.0 / 3.0);
    assert_eq!(report.overall.f1, 4.0 / 7.0);
    assert_eq!(report.overall.median_abs_err_ms, Some(93.75));
    assert_eq!(report.overall.max_abs_err_ms, Some(125.0));
    assert!(report.to_string().contains("Median ms"));
    assert_eq!(serde_json::to_value(&report).unwrap()["overall"]["fn"], 1);
}

#[test]
fn nearest_pairs_win_and_equal_errors_prefer_earlier_truth() {
    let expected = truth(&[("kill", 1.5), ("kill", 1.0), ("kill", 3.0)]);
    let predicted = markers(&[("kill", 1.25), ("kill", 2.75), ("kill", 3.0)]);
    let report = evaluate_predictions(&expected, &predicted, 0.25);
    assert_eq!(report.overall.unmatched_fn_s, [1.5]);
    assert_eq!(report.overall.unmatched_fp_s, [2.75]);
}

#[test]
fn duplicate_predictions_count_as_false_positives() {
    let expected = truth(&[("kill", 1.0)]);
    let predicted = markers(&[("kill", 1.0), ("kill", 1.0)]);
    let report = evaluate_predictions(&expected, &predicted, 0.0);
    assert_eq!(report.overall.tp, 1);
    assert_eq!(report.overall.unmatched_fp_s, [1.0]);
}

#[test]
fn tolerance_includes_decimal_boundary() {
    let expected = truth(&[("kill", 1.0)]);
    let predicted = markers(&[("kill", 1.1)]);
    let report = evaluate_predictions(&expected, &predicted, 0.1);
    assert_eq!(report.overall.tp, 1);
    let predicted = markers(&[("kill", 1.1001)]);
    let report = evaluate_predictions(&expected, &predicted, 0.1);
    assert_eq!(report.overall.tp, 0);
}

#[test]
fn empty_sets_have_zero_rates_and_no_timing_error() {
    let expected = truth(&[]);
    let report = evaluate_predictions(&expected, &[], 0.1);
    assert!(report.per_kind.is_empty());
    assert_eq!(
        (
            report.overall.precision,
            report.overall.recall,
            report.overall.f1
        ),
        (0.0, 0.0, 0.0)
    );
    assert_eq!(report.overall.median_abs_err_ms, None);
    assert_eq!(report.overall.max_abs_err_ms, None);
}

#[test]
fn ground_truth_rejects_negative_timestamps() {
    let path = std::env::temp_dir().join(format!("clipline-truth-{}.json", std::process::id()));
    std::fs::write(&path, r#"{"events":[{"kind":"kill","t_s":-0.1}]}"#).unwrap();
    let result = GroundTruthFile::load(&path);
    std::fs::remove_file(path).unwrap();
    assert!(result.err().unwrap().contains("nonnegative t_s"));
}

#[cfg(any(feature = "tauri-shell", test))]
pub(crate) fn webview_additional_browser_args() -> String {
    // Custom args replace wry's defaults. Keep its three disabled features
    // in the same switch as ours, and keep autoplay for Review.
    concat!(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,",
        "SpareRendererForSitePerProcess,BackForwardCache,Translate,OptimizationHints,",
        "MediaRouter,DialMediaRouteProvider,AutofillServerCommunication,",
        "HeavyAdIntervention,PrivacySandboxSettings4 ",
        "--autoplay-policy=no-user-gesture-required ",
        "--disable-extensions --disable-component-update --disable-background-networking ",
        "--disable-sync --disable-default-apps --no-first-run --metrics-recording-only ",
        "--renderer-process-limit=1",
    )
    .to_owned()
}

pub(crate) fn should_trim_process_memory(recording: bool) -> bool {
    !recording
}

pub(crate) fn should_trim_on_transition(was_recording: bool, recording: bool) -> bool {
    was_recording && should_trim_process_memory(recording)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_args_preserve_defaults_and_disable_unused_features() {
        let args = webview_additional_browser_args();
        let mut feature_switches = args
            .split_ascii_whitespace()
            .filter_map(|arg| arg.strip_prefix("--disable-features="));
        let features: Vec<_> = feature_switches
            .next()
            .expect("disabled features")
            .split(',')
            .collect();
        assert_eq!(
            feature_switches.next(),
            None,
            "duplicate --disable-features"
        );
        for feature in [
            "msWebOOUI",
            "msPdfOOUI",
            "msSmartScreenProtection",
            "SpareRendererForSitePerProcess",
            "BackForwardCache",
            "Translate",
            "OptimizationHints",
            "MediaRouter",
            "DialMediaRouteProvider",
            "AutofillServerCommunication",
            "HeavyAdIntervention",
            "PrivacySandboxSettings4",
        ] {
            assert!(features.contains(&feature), "missing feature {feature}");
        }
    }

    #[test]
    fn browser_args_preserve_autoplay_and_include_budget_switches() {
        let args = webview_additional_browser_args();
        for switch in [
            "--autoplay-policy=no-user-gesture-required",
            "--disable-extensions",
            "--disable-component-update",
            "--disable-background-networking",
            "--disable-sync",
            "--disable-default-apps",
            "--no-first-run",
            "--metrics-recording-only",
            "--renderer-process-limit=1",
        ] {
            assert!(
                args.split_ascii_whitespace().any(|arg| arg == switch),
                "missing switch {switch}"
            );
        }
    }

    #[test]
    fn browser_args_keep_gpu_decode_and_default_renderer_limits() {
        let args = webview_additional_browser_args();
        for switch in [
            "--disable-gpu",
            "--use-gl=disabled",
            "--disable-accelerated-video-decode",
            "--in-process-gpu",
            "--enable-low-end-device-mode",
            "--js-flags",
        ] {
            assert!(
                !args.split_ascii_whitespace().any(|arg| {
                    arg == switch
                        || arg
                            .strip_prefix(switch)
                            .is_some_and(|rest| rest.starts_with('='))
                }),
                "forbidden switch {switch}"
            );
        }
    }

    #[test]
    fn browser_args_are_stable_across_recreates() {
        let args = webview_additional_browser_args();
        for _ in 0..10 {
            assert_eq!(webview_additional_browser_args(), args);
        }
    }

    #[test]
    fn process_memory_trim_requires_idle() {
        assert!(should_trim_process_memory(false));
        assert!(!should_trim_process_memory(true));
    }

    #[test]
    fn service_status_trims_only_after_recording_stops() {
        assert!(should_trim_on_transition(true, false));
        assert!(!should_trim_on_transition(true, true));
        assert!(!should_trim_on_transition(false, false));
        assert!(!should_trim_on_transition(false, true));
    }
}

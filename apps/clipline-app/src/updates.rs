use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[cfg(any(feature = "tauri-shell", test))]
pub const NIGHTLY_UPDATE_ENDPOINT: &str =
    "https://github.com/Clipline-CC/clipline/releases/download/nightly/latest.json";
#[cfg(any(feature = "tauri-shell", test))]
pub const STABLE_UPDATE_ENDPOINT: &str =
    "https://github.com/Clipline-CC/clipline/releases/latest/download/latest.json";

// Standalone builds bundle a fixed WebView2 runtime instead of installing the
// Evergreen runtime system-wide. They must update into the standalone
// installer: the regular one would run the WebView2 bootstrapper on a machine
// whose owner chose not to have WebView2 installed.
#[cfg(any(feature = "tauri-shell", test))]
pub const NIGHTLY_STANDALONE_UPDATE_ENDPOINT: &str =
    "https://github.com/Clipline-CC/clipline/releases/download/nightly/latest-standalone.json";
#[cfg(any(feature = "tauri-shell", test))]
pub const STABLE_STANDALONE_UPDATE_ENDPOINT: &str =
    "https://github.com/Clipline-CC/clipline/releases/latest/download/latest-standalone.json";

/// Official human-readable changelog for both channels. The update dialog
/// links here instead of inlining a truncated notes preview.
pub const CHANGELOG_URL: &str = "https://clipline.cc/changelog";

// Stable GitHub releases publish latest.json as a non-prerelease asset.
pub const STABLE_CHANNEL_ENABLED: bool = true;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    Stable,
    Nightly,
}

impl UpdateChannel {
    /// The update channel this install package was built to track. Release
    /// workflows bake `CLIPLINE_DEFAULT_UPDATE_CHANNEL` at build time, so a
    /// Stable download starts on Stable and a Nightly download on Nightly;
    /// local dev builds default to Nightly. A user's saved choice always wins.
    pub fn install_default() -> Self {
        match env!("CLIPLINE_DEFAULT_UPDATE_CHANNEL") {
            "stable" => Self::Stable,
            _ => Self::Nightly,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        }
    }

    #[cfg(feature = "electron")]
    pub fn electron_endpoint(self) -> &'static str {
        match self {
            Self::Stable => "https://github.com/Clipline-CC/clipline/releases/latest/download/latest-electron.json",
            Self::Nightly => "https://github.com/Clipline-CC/clipline/releases/download/nightly/latest-electron.json",
        }
    }

    #[cfg(any(feature = "tauri-shell", test))]
    /// `standalone` is whether this build bundles a fixed WebView2 runtime
    /// (derived from the Tauri config baked into the binary, so an installed
    /// app keeps its variant across updates).
    pub fn endpoint(self, standalone: bool) -> &'static str {
        match (self, standalone) {
            (Self::Stable, false) => STABLE_UPDATE_ENDPOINT,
            (Self::Stable, true) => STABLE_STANDALONE_UPDATE_ENDPOINT,
            (Self::Nightly, false) => NIGHTLY_UPDATE_ENDPOINT,
            (Self::Nightly, true) => NIGHTLY_STANDALONE_UPDATE_ENDPOINT,
        }
    }

    pub fn enabled(self) -> bool {
        match self {
            Self::Stable => STABLE_CHANNEL_ENABLED,
            Self::Nightly => true,
        }
    }
}

// Both shells use the same signing key. The manifest itself is unsigned, so
// check the expected URL AND the filename authenticated by the signature.
// The downloader must still verify that signature over the installer bytes.
pub(crate) fn installer_signature(
    channel: UpdateChannel,
    version: &str,
    suffix: &str,
    url: &str,
    encoded: &str,
) -> Result<minisign_verify::Signature, String> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let filename = format!("Clipline_{version}_x64{suffix}-setup.exe");
    let tag = match channel {
        UpdateChannel::Stable => format!("v{version}"),
        UpdateChannel::Nightly => "nightly".into(),
    };
    if url != format!("https://github.com/Clipline-CC/clipline/releases/download/{tag}/{filename}") {
        return Err(format!("update does not point to the expected installer: {filename}"));
    }
    let bytes = STANDARD.decode(encoded.trim()).map_err(|e| e.to_string())?;
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    let signature = minisign_verify::Signature::decode(text)
        .map_err(|e| format!("invalid update signature: {e}"))?;
    let signed_name = signature.trusted_comment().split('\t').find_map(|s| s.strip_prefix("file:"));
    if signed_name != Some(filename.as_str()) {
        return Err("update signature is for a different installer".into());
    }
    Ok(signature)
}

impl Default for UpdateChannel {
    fn default() -> Self {
        Self::install_default()
    }
}

pub fn normalize_channel(channel: UpdateChannel) -> UpdateChannel {
    if channel.enabled() {
        channel
    } else {
        UpdateChannel::Nightly
    }
}

/// Marker file asking the next launch to show the window even when argv says
/// autostart. The Windows installer relaunches Clipline with the argv of the
/// process it replaced, so a copy the autostart entry started comes back with
/// `--autostart` and would settle into the tray alone — but whoever pressed
/// Install was looking at the window and expects it back.
pub const UPDATE_RELAUNCH_MARKER_NAME: &str = "pending-update-relaunch";

/// How long a marker stays meaningful. The installer takes over within
/// seconds of writing it; anything older is debris from an install that never
/// finished, and must not surprise some later autostart launch with a window.
pub const UPDATE_RELAUNCH_MAX_AGE: Duration = Duration::from_secs(600);

pub fn update_relaunch_marker_path() -> PathBuf {
    crate::settings::persistence::local_cache_base().join(UPDATE_RELAUNCH_MARKER_NAME)
}

fn unix_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

/// Whether a marker stamped at `written_unix_secs` still describes this
/// launch. The window is symmetric: NTP correcting a fast clock between
/// writing the marker and the relaunch puts the stamp slightly ahead, which
/// must still count, but a stamp days ahead is a broken clock rather than a
/// restart anyone asked for.
pub fn update_relaunch_marker_is_fresh(written_unix_secs: u64, now: SystemTime) -> bool {
    unix_secs(now).abs_diff(written_unix_secs) <= UPDATE_RELAUNCH_MAX_AGE.as_secs()
}

pub fn request_window_on_update_relaunch_at(path: &Path, now: SystemTime) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, unix_secs(now).to_string())
}

pub fn clear_update_relaunch_request_at(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            tracing::warn!(event = "update_relaunch_marker_clear_failed", error = %error);
        }
    }
}

/// Read the marker and delete it, reporting whether the installer started
/// this launch. Deleting unconditionally is the point: a marker left behind
/// by an install that failed must not reopen the window days later.
pub fn take_update_relaunch_request_at(path: &Path, now: SystemTime) -> bool {
    let recorded = std::fs::read_to_string(path).ok();
    clear_update_relaunch_request_at(path);
    recorded
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .is_some_and(|written| update_relaunch_marker_is_fresh(written, now))
}

pub fn request_window_on_update_relaunch() -> std::io::Result<()> {
    request_window_on_update_relaunch_at(&update_relaunch_marker_path(), SystemTime::now())
}

pub fn clear_update_relaunch_request() {
    clear_update_relaunch_request_at(&update_relaunch_marker_path());
}

pub fn take_update_relaunch_request() -> bool {
    take_update_relaunch_request_at(&update_relaunch_marker_path(), SystemTime::now())
}

/// Whether a launch should settle into the tray without building a window.
/// Autostart launches do — unless the installer started this one, because
/// then a person pressed Install and is waiting for the window to come back.
pub fn should_start_in_tray(launched_by_autostart: bool, relaunched_after_update: bool) -> bool {
    launched_by_autostart && !relaunched_after_update
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_installer_signature_cannot_follow_a_renamed_or_swapped_asset() {
        // Public signature from the throwaway-key signing fixture, regular 1.1.8.
        const REGULAR: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVSeUYxcFdWQi9aSzYxQTJLUXZxeU5TeU5CdDRWR3REaHJGTUpWKzJObU0yczVtWjlDZzFlaGg0enhDdkJjSENJemxnaTNDdmtheXNYMUlydEhtekNLNEh1THpNM2FCWVFBPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk4MDYwNTMzCWZpbGU6Q2xpcGxpbmVfMS4xLjhfeDY0LXNldHVwLmV4ZQpKMDZ5bndFWXFjY0FLa2cwckwydG1venlJbGlWdVYzQlJJVUdBd2hXWVBCbnh3NFh1YmZ1Q3c4RDBkQjBsOXRiUnlFOHRudjIxSWhqVmFvclY4Z3RCUT09Cg==";
        for (channel, tag) in [(UpdateChannel::Stable, "v1.1.8"), (UpdateChannel::Nightly, "nightly")] {
            let prefix = format!("https://github.com/Clipline-CC/clipline/releases/download/{tag}/Clipline_1.1.8_x64");
            let regular = format!("{prefix}-setup.exe");
            assert!(installer_signature(channel, "1.1.8", "", &regular, REGULAR).is_ok());
            for suffix in ["-standalone", "-electron"] {
                let other = format!("{prefix}{suffix}-setup.exe");
                assert!(installer_signature(channel, "1.1.8", "", &other, REGULAR).is_err());
                assert!(installer_signature(channel, "1.1.8", suffix, &other, REGULAR).is_err());
            }
        }
    }

    #[test]
    fn stable_channel_is_enabled_and_kept_on_load() {
        assert!(UpdateChannel::Stable.enabled());
        assert_eq!(
            normalize_channel(UpdateChannel::Stable),
            UpdateChannel::Stable
        );
    }

    #[test]
    fn stable_channel_points_at_github_latest_endpoint() {
        assert_eq!(
            UpdateChannel::Stable.endpoint(false),
            "https://github.com/Clipline-CC/clipline/releases/latest/download/latest.json"
        );
    }

    #[test]
    fn nightly_channel_points_at_fixed_github_prerelease_endpoint() {
        assert_eq!(
            UpdateChannel::Nightly.endpoint(false),
            "https://github.com/Clipline-CC/clipline/releases/download/nightly/latest.json"
        );
    }

    #[test]
    fn standalone_installs_update_from_the_standalone_manifest() {
        assert_eq!(
            UpdateChannel::Nightly.endpoint(true),
            "https://github.com/Clipline-CC/clipline/releases/download/nightly/latest-standalone.json"
        );
        assert_eq!(
            UpdateChannel::Stable.endpoint(true),
            "https://github.com/Clipline-CC/clipline/releases/latest/download/latest-standalone.json"
        );
    }

    #[test]
    fn an_update_relaunch_opens_the_window_even_with_autostart_argv() {
        assert!(should_start_in_tray(true, false));
        assert!(!should_start_in_tray(true, true));
        assert!(!should_start_in_tray(false, false));
        assert!(!should_start_in_tray(false, true));
    }

    #[test]
    fn taking_a_fresh_marker_asks_for_the_window_and_consumes_it() {
        let dir = clipline_test_utils::TestDir::new("clipline-updates", "fresh-marker");
        let path = dir.path().join(UPDATE_RELAUNCH_MARKER_NAME);
        let now = SystemTime::now();

        request_window_on_update_relaunch_at(&path, now).unwrap();

        assert!(take_update_relaunch_request_at(&path, now));
        assert!(
            !path.exists(),
            "the marker must not survive the launch it described"
        );
        assert!(!take_update_relaunch_request_at(&path, now));
    }

    #[test]
    fn a_marker_left_by_an_abandoned_install_expires() {
        let dir = clipline_test_utils::TestDir::new("clipline-updates", "stale-marker");
        let path = dir.path().join(UPDATE_RELAUNCH_MARKER_NAME);
        let written = SystemTime::now();
        request_window_on_update_relaunch_at(&path, written).unwrap();

        let much_later = written + UPDATE_RELAUNCH_MAX_AGE + Duration::from_secs(1);
        assert!(!take_update_relaunch_request_at(&path, much_later));
        assert!(!path.exists(), "an expired marker is still cleared");
    }

    #[test]
    fn a_small_backwards_clock_correction_keeps_the_marker_fresh() {
        let written = unix_secs(SystemTime::now());
        let slightly_earlier = SystemTime::now() - Duration::from_secs(30);
        assert!(update_relaunch_marker_is_fresh(written, slightly_earlier));
    }

    #[test]
    fn a_marker_stamped_far_in_the_future_expires() {
        // A clock set days ahead while the marker was written, then corrected
        // back, must not leave one that survives to open the window at some
        // unrelated later launch.
        let now = SystemTime::now();
        let far_future = unix_secs(now + Duration::from_secs(7 * 24 * 3600));
        assert!(!update_relaunch_marker_is_fresh(far_future, now));
    }

    #[test]
    fn clearing_a_marker_that_was_never_written_is_not_an_error() {
        let dir = clipline_test_utils::TestDir::new("clipline-updates", "missing-marker");
        clear_update_relaunch_request_at(&dir.path().join(UPDATE_RELAUNCH_MARKER_NAME));
    }

    #[test]
    fn a_corrupt_marker_does_not_force_the_window_open() {
        let dir = clipline_test_utils::TestDir::new("clipline-updates", "corrupt-marker");
        let path = dir.path().join(UPDATE_RELAUNCH_MARKER_NAME);
        std::fs::write(&path, "not a timestamp").unwrap();

        assert!(!take_update_relaunch_request_at(&path, SystemTime::now()));
        assert!(!path.exists());
    }
}

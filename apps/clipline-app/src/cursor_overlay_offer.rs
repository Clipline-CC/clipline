//! Platform-neutral rules for the one-time YoloMouse cursor-effects offer
//! (#326), tested on every CI OS. The Windows prompt lives in
//! `app/cursor_overlay_prompt.rs`.

use std::path::PathBuf;

/// Offer only once YoloMouse is seen and the user has never answered.
pub(crate) fn should_offer(answered: bool, yolomouse_detected: bool) -> bool {
    yolomouse_detected && !answered
}

/// Whether any Steam library holds the app's manifest.
pub(crate) fn steam_app_installed_in(libraries: &[PathBuf], app_id: u32) -> bool {
    let manifest = format!("appmanifest_{app_id}.acf");
    libraries
        .iter()
        .any(|library| library.join("steamapps").join(&manifest).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_when_detected_and_unanswered() {
        assert!(should_offer(false, true));
        assert!(!should_offer(false, false));
        assert!(!should_offer(true, true));
        assert!(!should_offer(true, false));
    }

    #[test]
    fn manifest_in_any_library_counts_as_installed() {
        let dir = clipline_test_utils::TestDir::new("cursor-overlay-offer", "manifests");
        let first = dir.path().join("Steam");
        let second = dir.path().join("SteamLibrary");
        std::fs::create_dir_all(first.join("steamapps")).unwrap();
        std::fs::create_dir_all(second.join("steamapps")).unwrap();
        std::fs::write(second.join("steamapps").join("appmanifest_1283970.acf"), "").unwrap();

        let libraries = vec![first.clone(), second];
        assert!(steam_app_installed_in(&libraries, 1_283_970));
        assert!(!steam_app_installed_in(&[first], 1_283_970));
        assert!(!steam_app_installed_in(&libraries, 427_520));
    }
}

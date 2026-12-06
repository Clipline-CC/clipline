//! Neutral worker-hosted plugin manifest (`clipline-plugin.json`) schema and
//! validation shared between `clipline-app` and `clipline-plugin-test`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ids::{reserved_built_in_id, validate_plugin_id, CS2_ID};
use crate::presentation::{HostPresentationCapabilities, PluginTrust, PresentationManifest};
use crate::urls::{
    normalize_assets_subtree_path, normalize_https_origin, normalize_relative_asset_path,
};

pub const GAME_PROFILE_SCHEMA_VERSION: u32 = 1;
pub const CS2_GSI_EVENT_SOURCE: &str = "cs2_gsi";

pub fn is_plugin_hosted_event_source(source: &str) -> bool {
    source == CS2_GSI_EVENT_SOURCE
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestRecordingMode {
    #[default]
    ReplaysOnly,
    FullSession,
}

/// Manifest describing a worker-hosted JS game-tracker plugin package
/// (`clipline-plugin.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkerPluginManifest {
    pub schema_version: u32,
    pub id: String,
    pub version: String,
    pub game_key: String,
    pub game_name: String,
    pub summary: String,
    #[serde(default)]
    pub default_enabled: bool,
    pub recording_mode: ManifestRecordingMode,
    pub executable_names: Vec<String>,
    pub telemetry_source: String,
    pub entry: String,
    #[serde(default)]
    pub remote_image_origins: Vec<String>,
    #[serde(default)]
    pub assets: BTreeMap<String, String>,
    #[serde(default)]
    pub presentation: Option<PresentationManifest>,
}

impl WorkerPluginManifest {
    pub fn from_json(
        json: &str,
        trust: PluginTrust,
        caps: &HostPresentationCapabilities,
    ) -> Result<Self, String> {
        let manifest: Self = serde_json::from_str(json).map_err(|e| e.to_string())?;
        manifest.validate(trust, caps)?;
        Ok(manifest)
    }

    pub fn validate(
        &self,
        trust: PluginTrust,
        caps: &HostPresentationCapabilities,
    ) -> Result<(), String> {
        if self.schema_version != GAME_PROFILE_SCHEMA_VERSION {
            return Err(format!(
                "unsupported worker plugin schema {}; expected {}",
                self.schema_version, GAME_PROFILE_SCHEMA_VERSION
            ));
        }
        validate_plugin_id(&self.id)
            .map_err(|e| format!("invalid worker plugin id {:?}: {e}", self.id))?;
        validate_plugin_id(&self.game_key)
            .map_err(|e| format!("invalid worker plugin game_key {:?}: {e}", self.game_key))?;
        if trust == PluginTrust::LocalUnreviewed && reserved_built_in_id(&self.id).is_some() {
            return Err(format!(
                "local plugin id {:?} is reserved for a built-in game; choose a distinct id",
                self.id
            ));
        }
        if self.version.trim().is_empty() {
            return Err("worker plugin version is required".into());
        }
        if self.game_name.trim().is_empty() {
            return Err("worker plugin game_name is required".into());
        }
        if self.summary.trim().is_empty() {
            return Err("worker plugin summary is required".into());
        }
        if self.executable_names.is_empty()
            || self.executable_names.iter().any(|exe| exe.trim().is_empty())
        {
            return Err(
                "worker plugin executable_names must contain at least one non-empty exe".into(),
            );
        }
        if !is_plugin_hosted_event_source(&self.telemetry_source) {
            return Err(format!(
                "unsupported plugin telemetry source {:?}",
                self.telemetry_source
            ));
        }
        if trust == PluginTrust::LocalUnreviewed
            && self.telemetry_source == CS2_GSI_EVENT_SOURCE
            && self.game_key != CS2_ID
        {
            return Err(format!(
                "local plugin {:?} using telemetry_source {:?} must declare game_key {:?}",
                self.id, CS2_GSI_EVENT_SOURCE, CS2_ID
            ));
        }
        if normalize_relative_asset_path(&self.entry).is_none() {
            return Err(format!("invalid worker plugin entry path {:?}", self.entry));
        }
        for (asset_key, rel_path) in &self.assets {
            if asset_key.trim().is_empty() {
                return Err("worker plugin assets key cannot be blank".into());
            }
            if normalize_assets_subtree_path(rel_path).is_none() {
                return Err(format!(
                    "worker plugin asset {asset_key:?} path {rel_path:?} must lie strictly under assets/"
                ));
            }
        }
        for origin in &self.remote_image_origins {
            if normalize_https_origin(origin).is_none() {
                return Err(format!(
                    "worker plugin remote_image_origins entry {origin:?} must be a valid public https:// origin"
                ));
            }
        }
        if let Some(presentation) = self.presentation.as_ref() {
            presentation.validate(&self.id, trust, caps)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{LEAGUE_OF_LEGENDS_ID, OSU_ID, VALORANT_ID};

    fn sample_local_manifest(id: &str, game_key: &str) -> WorkerPluginManifest {
        WorkerPluginManifest {
            schema_version: 1,
            id: id.into(),
            version: "0.1.0".into(),
            game_key: game_key.into(),
            game_name: "Counter-Strike 2".into(),
            summary: "Volunteer CS2 tracker".into(),
            default_enabled: false,
            recording_mode: ManifestRecordingMode::ReplaysOnly,
            executable_names: vec!["cs2.exe".into()],
            telemetry_source: CS2_GSI_EVENT_SOURCE.into(),
            entry: "transform.js".into(),
            remote_image_origins: vec!["https://cdn.example.com".into()],
            assets: BTreeMap::from([("icon".into(), "assets/icon.png".into())]),
            presentation: None,
        }
    }

    #[test]
    fn local_manifest_rejects_all_four_reserved_built_in_ids() {
        let caps = HostPresentationCapabilities::none_for_local();
        for reserved in [LEAGUE_OF_LEGENDS_ID, VALORANT_ID, OSU_ID, CS2_ID] {
            let manifest = sample_local_manifest(reserved, CS2_ID);
            let err = manifest
                .validate(PluginTrust::LocalUnreviewed, &caps)
                .expect_err("reserved built-in ID must be rejected for local plugin");
            assert!(err.contains("reserved"), "unexpected error: {err}");
        }
    }

    #[test]
    fn local_cs2_gsi_manifest_rejects_spoofed_game_key() {
        let caps = HostPresentationCapabilities::none_for_local();
        let manifest = sample_local_manifest("my_cs2_tracker", LEAGUE_OF_LEGENDS_ID);
        let err = manifest
            .validate(PluginTrust::LocalUnreviewed, &caps)
            .expect_err("cs2_gsi local plugin must require game_key == cs2");
        assert!(err.contains("game_key"), "unexpected error: {err}");
    }

    #[test]
    fn manifest_rejects_assets_outside_assets_subtree_and_bad_origins() {
        let caps = HostPresentationCapabilities::none_for_local();
        let mut bad_asset = sample_local_manifest("my_cs2_tracker", CS2_ID);
        bad_asset.assets.insert("leak".into(), "transform.js".into());
        assert!(bad_asset
            .validate(PluginTrust::LocalUnreviewed, &caps)
            .is_err());

        for bad_origin in [
            "https://127.0.0.1",
            "https://localhost",
            "https://[::ffff:127.0.0.1]",
            "https://cdn.example.com/with-path",
            "http://cdn.example.com",
        ] {
            let mut bad = sample_local_manifest("my_cs2_tracker", CS2_ID);
            bad.remote_image_origins = vec![bad_origin.into()];
            assert!(
                bad.validate(PluginTrust::LocalUnreviewed, &caps).is_err(),
                "{bad_origin:?} must be rejected"
            );
        }

        let valid = sample_local_manifest("my_cs2_tracker", CS2_ID);
        assert!(valid.validate(PluginTrust::LocalUnreviewed, &caps).is_ok());
    }
}

//! Neutral worker-hosted plugin manifest (`clipline-plugin.json`) schema and
//! validation shared between `clipline-app` and `clipline-plugin-test`.

use std::collections::BTreeMap;

use semver::Version;
use serde::{Deserialize, Serialize};

use crate::ids::{reserved_built_in_id, validate_plugin_id, CS2_ID, VALORANT_ID};
use crate::presentation::{HostPresentationCapabilities, PluginTrust, PresentationManifest};
use crate::urls::{
    normalize_assets_subtree_path, normalize_https_origin, normalize_relative_asset_path,
};

mod telemetry;
pub use telemetry::{
    is_plugin_hosted_event_source, CanonicalLogFileTail, CanonicalLoopbackHttpPush, LogLineFormat,
    CanonicalTelemetry, HttpPushAuthMode, KnownLogLocation, LogLocationRoot, TelemetryManifestSpec,
};

pub const GAME_PROFILE_SCHEMA_VERSION: u32 = 1;
pub const CS2_GSI_EVENT_SOURCE: &str = "cs2_gsi";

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_clipline_version: Option<String>,
    pub game_key: String,
    pub game_name: String,
    pub summary: String,
    #[serde(default)]
    pub default_enabled: bool,
    pub recording_mode: ManifestRecordingMode,
    /// The plugin's `start_match` and `end_match` may start and stop full
    /// recordings, once the user picks Full matches for the game.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub match_recording: bool,
    pub executable_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry: Option<TelemetryManifestSpec>,
    pub entry: String,
    #[serde(default)]
    pub remote_image_origins: Vec<String>,
    #[serde(default)]
    pub assets: BTreeMap<String, String>,
    #[serde(default)]
    pub presentation: Option<PresentationManifest>,
}

impl WorkerPluginManifest {
    pub fn telemetry(&self) -> Result<CanonicalTelemetry, String> {
        match (self.telemetry_source.as_deref(), &self.telemetry) {
            (Some(_), Some(_)) => {
                Err("worker plugin cannot specify both telemetry_source and telemetry".into())
            }
            (None, None) => Err("worker plugin telemetry_source or telemetry is required".into()),
            (Some(CS2_GSI_EVENT_SOURCE), None) => Ok(CanonicalTelemetry::Cs2Gsi),
            (Some(source), None) => Err(format!("unsupported plugin telemetry source {source:?}")),
            (None, Some(spec)) => spec.canonicalize(),
        }
    }

    pub fn claims_cs2_executable(&self) -> bool {
        self.executable_names
            .iter()
            .any(|exe| exe.trim().eq_ignore_ascii_case("cs2.exe"))
    }

    fn minimum_host_version(&self) -> Result<Option<Version>, String> {
        self.min_clipline_version
            .as_deref()
            .map(|raw| {
                Version::parse(raw)
                    .ok()
                    .filter(|v| v.pre.is_empty() && v.build.is_empty())
                    .ok_or_else(|| {
                        format!("invalid min_clipline_version {raw:?}, expected MAJOR.MINOR.PATCH")
                    })
            })
            .transpose()
    }

    pub fn check_min_clipline_version(&self, host_version: &str) -> Result<(), String> {
        let Some(minimum) = self.minimum_host_version()? else {
            return Ok(());
        };
        let host = Version::parse(host_version)
            .map_err(|err| format!("invalid Clipline host version {host_version:?}: {err}"))?;
        if host.cmp_precedence(&minimum).is_lt() {
            return Err(format!(
                "plugin {:?} requires Clipline {minimum} or later (running {host}). Update Clipline or install a compatible plugin version.",
                self.id
            ));
        }
        Ok(())
    }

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
        self.minimum_host_version()?;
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
        let telemetry = self.telemetry()?;
        if trust == PluginTrust::LocalUnreviewed {
            match reserved_built_in_id(&self.game_key) {
                None => {}
                Some(CS2_ID) if telemetry.is_cs2_gsi() && self.claims_cs2_executable() => {}
                Some(VALORANT_ID)
                    if matches!(self.executable_names.as_slice(),
                        [exe] if exe.eq_ignore_ascii_case("VALORANT-Win64-Shipping.exe")) => {}
                Some(CS2_ID) => {
                    return Err(
                        "reserved game_key \"cs2\" requires cs2_gsi telemetry and cs2.exe in executable_names".into(),
                    );
                }
                Some(VALORANT_ID) => {
                    return Err(
                        "reserved game_key \"valorant\" requires exactly VALORANT-Win64-Shipping.exe in executable_names".into(),
                    );
                }
                Some(key) => {
                    return Err(format!(
                        "local plugin game_key {key:?} is reserved for a built-in game"
                    ));
                }
            }
            if telemetry.is_cs2_gsi() && self.game_key != CS2_ID {
                return Err(format!(
                    "local plugin {:?} using telemetry_source {:?} must declare game_key {:?}",
                    self.id,
                    telemetry.as_source_str(),
                    CS2_ID
                ));
            }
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
            min_clipline_version: None,
            game_key: game_key.into(),
            game_name: "Counter-Strike 2".into(),
            summary: "Volunteer CS2 tracker".into(),
            default_enabled: false,
            recording_mode: ManifestRecordingMode::ReplaysOnly,
            match_recording: false,
            executable_names: vec!["cs2.exe".into()],
            telemetry_source: Some(CS2_GSI_EVENT_SOURCE.into()),
            telemetry: None,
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
    fn legacy_cs2_source_has_a_canonical_telemetry_value() {
        let manifest = sample_local_manifest("my_cs2_tracker", CS2_ID);
        let telemetry = manifest.telemetry().unwrap();
        assert_eq!(telemetry, CanonicalTelemetry::Cs2Gsi);
        assert_eq!(telemetry.as_source_str(), "cs2_gsi");
    }

    fn typed_manifest(telemetry: serde_json::Value) -> serde_json::Value {
        let mut manifest =
            serde_json::to_value(sample_local_manifest("local_tracker", VALORANT_ID)).unwrap();
        manifest.as_object_mut().unwrap().remove("telemetry_source");
        manifest["executable_names"] = serde_json::json!(["VALORANT-Win64-Shipping.exe"]);
        manifest["telemetry"] = telemetry;
        manifest
    }

    fn parse_manifest(value: &serde_json::Value) -> Result<WorkerPluginManifest, String> {
        WorkerPluginManifest::from_json(
            &value.to_string(),
            PluginTrust::LocalUnreviewed,
            &HostPresentationCapabilities::none_for_local(),
        )
    }

    #[test]
    fn typed_telemetry_supports_valorant_and_preserves_reserved_game_pins() {
        for (spec, source) in [
            (
                serde_json::json!({"type": "loopback_http_push"}),
                "loopback_http_push",
            ),
            (
                serde_json::json!({"type": "log_file_tail", "known_locations": [],
                "line_prefixes": ["LogMatch: "]}),
                "log_file_tail",
            ),
        ] {
            let mut manifest = typed_manifest(spec);
            assert!(parse_manifest(&manifest).is_ok(), "{manifest}");
            assert!(is_plugin_hosted_event_source(source));
            for key in [CS2_ID, OSU_ID, LEAGUE_OF_LEGENDS_ID] {
                manifest["game_key"] = key.into();
                assert!(parse_manifest(&manifest).unwrap_err().contains("reserved"));
            }
        }
    }

    #[test]
    fn manifest_requires_one_telemetry_source_and_reserves_legacy_cs2_syntax() {
        let mut manifest = typed_manifest(serde_json::json!({"type": "loopback_http_push"}));
        manifest["telemetry_source"] = "cs2_gsi".into();
        assert!(parse_manifest(&manifest).unwrap_err().contains("both"));
        manifest.as_object_mut().unwrap().remove("telemetry_source");
        manifest.as_object_mut().unwrap().remove("telemetry");
        assert!(parse_manifest(&manifest).unwrap_err().contains("required"));
        manifest["telemetry"] = serde_json::json!({"type": "cs2_gsi"});
        assert!(parse_manifest(&manifest).is_err());
    }

    #[test]
    fn http_telemetry_validates_auth_pointer_and_host_owned_routing() {
        let mut spec = serde_json::json!({"type": "loopback_http_push", "auth_mode": "body_token"});
        assert!(parse_manifest(&typed_manifest(spec.clone())).is_err());
        for invalid in [
            "",
            "token",
            "/bad~",
            "/bad~2",
            &format!("/{}", "x".repeat(128)),
        ] {
            spec["body_token_pointer"] = invalid.into();
            assert!(
                parse_manifest(&typed_manifest(spec.clone())).is_err(),
                "{invalid:?}"
            );
        }
        spec["body_token_pointer"] = "/auth~1config/~0token".into();
        assert!(parse_manifest(&typed_manifest(spec.clone())).is_ok());
        spec["auth_mode"] = "bearer_header".into();
        assert!(parse_manifest(&typed_manifest(spec.clone())).is_err());
        spec.as_object_mut().unwrap().remove("body_token_pointer");
        for field in ["path", "setup_hint"] {
            spec[field] = " ".into();
            assert!(parse_manifest(&typed_manifest(spec.clone())).is_err());
            spec.as_object_mut().unwrap().remove(field);
        }
    }

    #[test]
    fn log_telemetry_rejects_unsafe_locations_and_unbounded_prefixes() {
        let valid = serde_json::json!({
            "type": "log_file_tail",
            "known_locations": [{"root": "local_appdata", "rel": "Game/Saved/Logs",
                "filename_glob": "Game*.log"}],
            "line_prefixes": ["LogMatch: "],
            "backscan_bytes": 65536
        });
        assert!(parse_manifest(&typed_manifest(valid.clone())).is_ok());
        for (key, value) in [
            ("root", "temp"),
            ("rel", "/logs"),
            ("rel", "\\logs"),
            ("rel", "C:logs"),
            ("rel", "Game/../logs"),
            ("rel", "Game\\..\\logs"),
            ("rel", "Logs\u{0000}"),
            ("filename_glob", "../*.log"),
            ("filename_glob", "Logs\\*.log"),
            ("filename_glob", "*.log:stream"),
            ("filename_glob", ""),
        ] {
            let mut spec = valid.clone();
            spec["known_locations"][0][key] = value.into();
            assert!(
                parse_manifest(&typed_manifest(spec)).is_err(),
                "{key} {value:?}"
            );
        }
        for (key, value) in [
            ("line_prefixes", serde_json::json!([])),
            ("line_prefixes", serde_json::json!(["\t "])),
            ("line_prefixes", serde_json::json!(["abc", "abc"])),
            ("line_prefixes", serde_json::json!(["a".repeat(129)])),
            (
                "line_prefixes",
                serde_json::json!((0..17).map(|i| i.to_string()).collect::<Vec<_>>()),
            ),
            ("state_prefixes", serde_json::json!(["LogChat: "])),
            ("state_prefixes", serde_json::json!(["*LogMatch: "])),
            ("state_prefixes", serde_json::json!(["LogMatch: *a*b"])),
            ("state_prefixes", serde_json::json!(["LogMatch: ", "LogMatch: "])),
            (
                "state_prefixes",
                serde_json::json!((0..9).map(|i| format!("LogMatch: {i}")).collect::<Vec<_>>()),
            ),
            ("line_format", serde_json::json!("regex")),
            ("backscan_bytes", serde_json::json!(65537)),
            (
                "known_locations",
                serde_json::json!(vec![valid["known_locations"][0].clone(); 9]),
            ),
        ] {
            let mut spec = valid.clone();
            spec[key] = value;
            assert!(parse_manifest(&typed_manifest(spec)).is_err(), "{key}");
        }
    }

    #[test]
    fn reading_further_back_in_a_log_is_part_of_the_permission() {
        let canonical = |extra: serde_json::Value| {
            let mut spec = serde_json::json!({
                "type": "log_file_tail", "known_locations": [], "line_prefixes": ["LogMatch: "],
            });
            spec.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            parse_manifest(&typed_manifest(spec)).unwrap().telemetry().unwrap()
        };
        let plain = canonical(serde_json::json!({}));
        // Approvals saved before these fields existed stay valid.
        let saved = serde_json::to_value(&plain).unwrap();
        assert!(saved.get("state_prefixes").is_none() && saved.get("line_format").is_none());
        assert_eq!(serde_json::from_value::<CanonicalTelemetry>(saved).unwrap(), plain);

        let more = canonical(serde_json::json!({
            "line_format": "unreal", "state_prefixes": ["LogMatch: *state "],
        }));
        assert_ne!(more, plain);
        let summary = more.canonical_summary();
        assert!(summary.contains("Unreal timestamps") && summary.contains("LogMatch: *state "), "{summary}");
    }

    #[test]
    fn local_manifest_rejects_spoofed_reserved_game_keys() {
        let caps = HostPresentationCapabilities::none_for_local();
        for (game_key, exes) in [
            (OSU_ID, vec!["osu!.exe"]),
            (LEAGUE_OF_LEGENDS_ID, vec!["League of Legends.exe"]),
            (CS2_ID, vec!["fake_cs2.exe"]),
            (VALORANT_ID, vec!["fake_valorant.exe"]),
            (
                VALORANT_ID,
                vec!["VALORANT-Win64-Shipping.exe", "extra.exe"],
            ),
        ] {
            let mut manifest = sample_local_manifest("local_tracker", game_key);
            manifest.executable_names = exes.into_iter().map(String::from).collect();
            let error = manifest
                .validate(PluginTrust::LocalUnreviewed, &caps)
                .unwrap_err();
            assert!(
                error.contains("reserved") && error.contains(game_key),
                "{error}"
            );
        }
    }

    #[test]
    fn local_cs2_game_key_requires_canonical_telemetry_and_the_game_executable() {
        let caps = HostPresentationCapabilities::none_for_local();
        let mut manifest = sample_local_manifest("my_cs2_tracker", CS2_ID);
        manifest.executable_names = vec!["launcher.exe".into(), "CS2.EXE".into()];
        assert!(manifest
            .validate(PluginTrust::LocalUnreviewed, &caps)
            .is_ok());
        manifest.telemetry_source = Some("other_source".into());
        assert!(manifest
            .validate(PluginTrust::LocalUnreviewed, &caps)
            .is_err());
    }

    #[test]
    fn min_clipline_version_requires_strict_major_minor_patch() {
        let caps = HostPresentationCapabilities::none_for_local();
        let mut manifest = sample_local_manifest("my_cs2_tracker", CS2_ID);
        for invalid in [
            "",
            "1.2",
            "1.2.3.4",
            "v1.2.3",
            "01.2.3",
            "1.2.3-beta",
            "1.2.3+build",
            " 1.2.3",
        ] {
            manifest.min_clipline_version = Some(invalid.into());
            let error = manifest
                .validate(PluginTrust::LocalUnreviewed, &caps)
                .unwrap_err();
            assert!(error.contains("min_clipline_version"), "{error}");
        }
    }

    #[test]
    fn min_clipline_version_accepts_equal_or_newer_hosts_and_explains_rejection() {
        let mut manifest = sample_local_manifest("my_cs2_tracker", CS2_ID);
        manifest.min_clipline_version = Some("1.2.10".into());
        for host in ["1.2.10", "1.10.0", "2.0.0", "1.2.10+build"] {
            assert!(manifest.check_min_clipline_version(host).is_ok(), "{host}");
        }
        for host in ["1.2.9", "1.2.10-beta"] {
            let error = manifest.check_min_clipline_version(host).unwrap_err();
            assert!(
                error.contains("1.2.10")
                    && error.contains(host)
                    && error.contains("Update Clipline"),
                "{error}"
            );
        }
    }

    #[test]
    fn manifest_rejects_assets_outside_assets_subtree_and_bad_origins() {
        let caps = HostPresentationCapabilities::none_for_local();
        let mut bad_asset = sample_local_manifest("my_cs2_tracker", CS2_ID);
        bad_asset
            .assets
            .insert("leak".into(), "transform.js".into());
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

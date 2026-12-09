use std::{fs, path::Path};

use clipline_plugin_protocol::{
    encode_init_frame, normalize_relative_asset_path, HostMessage, HostPresentationCapabilities,
    PluginTrust, WorkerPluginManifest, MAX_BUNDLE_BYTES, PROTOCOL_VERSION,
};
use serde_json::value::RawValue;

const MAX_MANIFEST_BYTES: usize = 256 * 1024;

pub(super) fn load_plugin(
    plugin_dir: &Path,
    bundled: bool,
    settings_json: &str,
) -> Result<(WorkerPluginManifest, String), String> {
    let manifest_path = plugin_dir.join("clipline-plugin.json");
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|e| format!("read plugin manifest {}: {e}", manifest_path.display()))?;
    if manifest_bytes.len() > MAX_MANIFEST_BYTES {
        return Err(format!(
            "plugin manifest {} exceeds {MAX_MANIFEST_BYTES}-byte limit",
            manifest_path.display()
        ));
    }
    let manifest_raw = String::from_utf8(manifest_bytes)
        .map_err(|e| format!("plugin manifest is not valid UTF-8: {e}"))?;
    let manifest: WorkerPluginManifest = serde_json::from_str(&manifest_raw)
        .map_err(|e| format!("invalid clipline-plugin.json: {e}"))?;

    let (trust, caps) = if bundled {
        (
            PluginTrust::BundledFirstParty,
            HostPresentationCapabilities::for_first_party(&manifest.id),
        )
    } else {
        (
            PluginTrust::LocalUnreviewed,
            HostPresentationCapabilities::none_for_local(),
        )
    };
    manifest
        .validate(trust, &caps)
        .map_err(|e| format!("manifest validation failed: {e}"))?;

    let entry_rel = normalize_relative_asset_path(&manifest.entry)
        .ok_or_else(|| format!("invalid entry path {:?}", manifest.entry))?;
    let entry_path = plugin_dir.join(&entry_rel);
    let bundle_bytes = fs::read(&entry_path)
        .map_err(|e| format!("read plugin entry {}: {e}", entry_path.display()))?;
    if bundle_bytes.len() > MAX_BUNDLE_BYTES {
        return Err(format!(
            "plugin bundle {} size {} exceeds {MAX_BUNDLE_BYTES}-byte limit",
            entry_path.display(),
            bundle_bytes.len()
        ));
    }
    let bundle_js = String::from_utf8(bundle_bytes).map_err(|e| {
        format!(
            "plugin entry {} is not valid UTF-8: {e}",
            entry_path.display()
        )
    })?;

    for (asset_key, rel_path) in &manifest.assets {
        let asset_path = plugin_dir.join(rel_path);
        if !asset_path.is_file() {
            return Err(format!(
                "manifest asset {asset_key:?} ({rel_path:?}) not found at {}",
                asset_path.display()
            ));
        }
    }

    // Worst-case Init frame fit check matching host enforcement.
    let settings_raw = RawValue::from_string(settings_json.to_string())
        .map_err(|e| format!("invalid settings JSON: {e}"))?;
    let init_probe = HostMessage::Init {
        protocol_version: PROTOCOL_VERSION,
        session_generation: u64::MAX,
        plugin_id: manifest.id.clone(),
        plugin_version: manifest.version.clone(),
        bundle_js: bundle_js.clone(),
        settings_json: settings_raw,
        now_unix_ms: i64::MIN,
        rng_seed: u64::MAX,
    };
    encode_init_frame(&init_probe)
        .map_err(|e| format!("plugin init frame exceeds protocol limits: {e}"))?;

    Ok((manifest, bundle_js))
}

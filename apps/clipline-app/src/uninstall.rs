use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use clipline_storage::is_link_or_reparse_point;

const CLEANUP_ARGUMENT: &str = "--uninstall-cleanup";
const KEEP_DATA_ARGUMENT: &str = "--keep-data";
const DELETE_RECORDINGS_ARGUMENT: &str = "--delete-recordings";
const CREDENTIAL_PREFIXES: [&str; 2] = ["Clipline Cloud:", "Clipline osu!:"];
const AUTOSTART_NAMES: [&str; 2] = ["clipline-app", "Clipline"];
const REPLAY_CACHE_OWNER_MAX_BYTES: u64 = 4096;

#[derive(Debug, Clone)]
struct CleanupLayout {
    config_dir: PathBuf,
    local_cache_dir: PathBuf,
    temp_dir: PathBuf,
    local_identifier_dir: PathBuf,
    roaming_identifier_dir: PathBuf,
    profile_dir: PathBuf,
    default_media_dir: PathBuf,
}

#[cfg(windows)]
impl CleanupLayout {
    fn system() -> Self {
        let identifier = if cfg!(feature = "tauri-shell") {
            "io.clipline.app"
        } else {
            "Clipline-Electron"
        };
        let config_dir = crate::settings::persistence::config_base();
        let local_cache_dir = crate::settings::persistence::local_cache_base();
        let roaming_base = config_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| config_dir.clone());
        let local_base = local_cache_dir
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| local_cache_dir.clone());
        let profile_dir = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_default();
        Self {
            config_dir,
            local_cache_dir,
            temp_dir: std::env::temp_dir().join("Clipline"),
            // Electron uses only the roaming userData path, not a local profile.
            local_identifier_dir: local_base.join("io.clipline.app"),
            roaming_identifier_dir: roaming_base.join(identifier),
            profile_dir,
            default_media_dir: crate::service::default_clips_dir(),
        }
    }
}

#[derive(Debug, Default)]
struct SavedCleanupSettings {
    media_dir: Option<PathBuf>,
    replay_dir: Option<PathBuf>,
    credential_targets: Vec<String>,
    cs2_gsi_cfg: Option<(PathBuf, String)>,
}

#[derive(Debug)]
struct CleanupPlan {
    remove_trees: Vec<PathBuf>,
    replay_trees: Vec<PathBuf>,
    media_dirs: Vec<PathBuf>,
    default_media_dir: Option<PathBuf>,
    delete_recordings: bool,
    credential_targets: Vec<String>,
    /// The CS2 GSI cfg Clipline wrote and its recorded SHA-256; removed only
    /// while unchanged.
    cs2_gsi_cfg: Option<(PathBuf, String)>,
}

#[derive(Debug, PartialEq, Eq)]
enum CleanupRequest {
    KeepData,
    RemoveData { delete_recordings: bool },
}

fn cleanup_request<I, S>(args: I) -> Option<CleanupRequest>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut cleanup = false;
    let mut keep_data = false;
    let mut delete_recordings = false;
    for arg in args {
        match arg.as_ref() {
            CLEANUP_ARGUMENT => cleanup = true,
            KEEP_DATA_ARGUMENT => keep_data = true,
            DELETE_RECORDINGS_ARGUMENT => delete_recordings = true,
            _ => {}
        }
    }
    cleanup.then_some(if keep_data {
        CleanupRequest::KeepData
    } else {
        CleanupRequest::RemoveData { delete_recordings }
    })
}

fn dispatch_cleanup<Guard>(
    request: CleanupRequest,
    lock_recorder: impl FnOnce() -> std::io::Result<Guard>,
    mut delete_autostart: impl FnMut(&str) -> Result<(), String>,
    remove_data: impl FnOnce(bool),
) -> std::io::Result<()> {
    // A blocked removal must leave both the profile and startup registration intact.
    if let CleanupRequest::RemoveData { delete_recordings } = request {
        let _recorder = lock_recorder()?;
        remove_data(delete_recordings);
    }
    // Remove only this installation's startup entries even if the other shell
    // is running or the user keeps all shared data.
    for name in AUTOSTART_NAMES {
        let _ = delete_autostart(name);
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn run_if_requested() -> Option<std::process::ExitCode> {
    let request = cleanup_request(std::env::args())?;
    Some(match dispatch_cleanup(
        request,
        crate::lock_recorder,
        crate::windows::delete_autostart_value,
        remove_data,
    ) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Cannot lock Clipline's recording profile for cleanup: {error}");
            std::process::ExitCode::FAILURE
        }
    })
}

#[cfg(windows)]
fn remove_data(delete_recordings: bool) {
    let plan = build_cleanup_plan(&CleanupLayout::system(), delete_recordings);
    let swept =
        crate::windows::credential_targets_with_prefixes(&CREDENTIAL_PREFIXES).unwrap_or_default();
    execute_cleanup_plan_with(&plan, swept.iter().map(String::as_str), |target| {
        crate::windows::CredentialStore::new("Clipline credential").delete_if_present(target)
    });
}

fn build_cleanup_plan(layout: &CleanupLayout, delete_recordings: bool) -> CleanupPlan {
    let settings = load_saved_settings(&layout.config_dir);
    let configured_media = settings
        .media_dir
        .unwrap_or_else(|| layout.default_media_dir.clone());
    let default_media_dir =
        safe_media_dir(&layout.default_media_dir, layout).then(|| layout.default_media_dir.clone());
    let mut media_dirs = [configured_media, layout.default_media_dir.clone()]
        .into_iter()
        .filter(|media| safe_media_dir(media, layout))
        .collect::<Vec<_>>();
    dedup_paths(&mut media_dirs);

    let mut remove_trees = vec![layout.config_dir.clone(), layout.temp_dir.clone()];
    remove_trees.extend(
        [
            "ffmpeg-staging",
            "cloud-cache",
            "image-cache",
            "support-staging",
        ]
        .map(|child| layout.local_cache_dir.join(child)),
    );
    if cfg!(feature = "tauri-shell") {
        remove_trees.push(layout.local_cache_dir.join("EBWebView"));
        remove_trees.push(layout.local_identifier_dir.clone());
    }
    // The managed runtime directory doubles as Standalone's installed FFmpeg
    // payload. Electron uninstall must not remove another installation's files.
    if cfg!(feature = "tauri-shell") || !layout.local_cache_dir.join("clipline-app.exe").is_file() {
        remove_trees.push(layout.local_cache_dir.join("ffmpeg"));
    }
    remove_trees.push(layout.roaming_identifier_dir.clone());

    let mut replay_trees = Vec::new();
    if let Some(replay_dir) = settings.replay_dir.as_deref() {
        let overlaps_media = media_dirs
            .iter()
            .any(|media| same_or_nested(replay_dir, media));
        if safe_replay_dir(replay_dir, layout) && (!overlaps_media || delete_recordings) {
            collect_replay_run_dirs(replay_dir, &mut replay_trees);
        }
    }

    dedup_paths(&mut remove_trees);
    dedup_paths(&mut replay_trees);
    CleanupPlan {
        remove_trees,
        replay_trees,
        media_dirs,
        default_media_dir,
        delete_recordings,
        credential_targets: settings.credential_targets,
        cs2_gsi_cfg: settings.cs2_gsi_cfg,
    }
}

fn load_saved_settings(config_dir: &Path) -> SavedCleanupSettings {
    [
        config_dir.join("settings.json"),
        config_dir.join("settings.json.bak"),
    ]
    .into_iter()
    .find_map(|path| {
        let bytes = fs::read(path).ok()?;
        let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        value.as_object()?;
        Some(saved_settings_from_json(&value))
    })
    .unwrap_or_default()
}

fn saved_settings_from_json(value: &serde_json::Value) -> SavedCleanupSettings {
    let path_at = |pointer: &str| {
        value
            .pointer(pointer)
            .and_then(serde_json::Value::as_str)
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
    };
    let replay_dir = (value
        .pointer("/replay_storage/mode")
        .and_then(|v| v.as_str())
        == Some("disk"))
    .then(|| path_at("/replay_storage/disk_dir"))
    .flatten();
    let mut credential_targets = Vec::new();
    for section in ["cloud", "osu"] {
        if let Some(target) = value
            .pointer(&format!("/{section}/credential_target"))
            .and_then(serde_json::Value::as_str)
        {
            push_unique_credential(&mut credential_targets, target);
        }
        if let Some(targets) = value
            .pointer(&format!("/{section}/credential_cleanup_targets"))
            .and_then(serde_json::Value::as_array)
        {
            for target in targets.iter().filter_map(serde_json::Value::as_str) {
                push_unique_credential(&mut credential_targets, target);
            }
        }
    }
    let cs2_gsi_cfg = path_at("/games/cs2_gsi/installed_cfg/path")
        .filter(|path| crate::owned_file::is_cs2_gsi_cfg_location(path))
        .zip(
            value
                .pointer("/games/cs2_gsi/installed_cfg/sha256")
                .and_then(serde_json::Value::as_str)
                .filter(|sha256| !sha256.is_empty())
                .map(str::to_owned),
        );
    SavedCleanupSettings {
        media_dir: path_at("/media_dir"),
        replay_dir,
        credential_targets,
        cs2_gsi_cfg,
    }
}

fn safe_media_dir(path: &Path, layout: &CleanupLayout) -> bool {
    safe_absolute_non_root(path)
        && ![
            &layout.config_dir,
            &layout.local_cache_dir,
            &layout.temp_dir,
            &layout.local_identifier_dir,
            &layout.roaming_identifier_dir,
            &layout.profile_dir,
        ]
        .into_iter()
        .any(|protected| same_path(path, protected) || same_or_nested(protected, path))
}

fn safe_replay_dir(path: &Path, layout: &CleanupLayout) -> bool {
    safe_absolute_non_root(path)
        && ![
            &layout.config_dir,
            &layout.local_cache_dir,
            &layout.profile_dir,
        ]
        .into_iter()
        .any(|protected| same_path(path, protected) || same_or_nested(protected, path))
}

fn safe_absolute_non_root(path: &Path) -> bool {
    path.is_absolute() && path.parent().is_some()
}

fn collect_replay_run_dirs(root: &Path, output: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.is_dir()
            || is_link_or_reparse_point(&metadata)
            || !has_valid_replay_cache_owner(&path, name)
        {
            continue;
        }
        output.push(path);
    }
}

fn has_valid_replay_cache_owner(run_dir: &Path, run_name: &str) -> bool {
    let Some((run_created_at_nanos, run_pid)) =
        clipline_storage::replay_cache_run_identity(run_name)
    else {
        return false;
    };
    let owner_path = run_dir.join(clipline_storage::REPLAY_CACHE_OWNER_FILE);
    let Ok(metadata) = fs::symlink_metadata(&owner_path) else {
        return false;
    };
    if !metadata.is_file()
        || is_link_or_reparse_point(&metadata)
        || metadata.len() > REPLAY_CACHE_OWNER_MAX_BYTES
    {
        return false;
    }
    let Ok(bytes) = fs::read(owner_path) else {
        return false;
    };
    let Ok(owner) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    let Some((owner_pid, process_created_at)) = owner
        .get("process_instance_id")
        .and_then(serde_json::Value::as_str)
        .and_then(clipline_storage::replay_cache_owner_identity)
    else {
        return false;
    };
    owner_pid == run_pid
        && process_creation_predates_run(process_created_at, run_created_at_nanos)
        && owner
            .get("created_at_unix")
            .and_then(serde_json::Value::as_u64)
            .is_some_and(|created_at| {
                run_created_at_nanos / 1_000_000_000 == u128::from(created_at)
            })
}

fn process_creation_predates_run(process_created_at: u64, run_created_at_nanos: u128) -> bool {
    const WINDOWS_TO_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    process_created_at
        .checked_sub(WINDOWS_TO_UNIX_EPOCH_TICKS)
        .is_some_and(|ticks| u128::from(ticks) * 100 <= run_created_at_nanos)
}

fn execute_cleanup_plan_with<'a, I>(
    plan: &CleanupPlan,
    enumerated_credentials: I,
    mut delete_credential: impl FnMut(&str) -> Result<(), String>,
) where
    I: IntoIterator<Item = &'a str>,
{
    if plan.delete_recordings {
        for media_dir in &plan.media_dirs {
            let _ = clipline_storage::delete_all_managed_media(media_dir);
        }
    }
    for path in &plan.replay_trees {
        remove_replay_run_best_effort(path);
    }
    for path in &plan.remove_trees {
        remove_tree_best_effort_except(path, &plan.media_dirs);
    }
    if plan.delete_recordings {
        if let Some(default_media_dir) = plan.default_media_dir.as_deref() {
            let _ = fs::remove_dir(default_media_dir);
        }
    }

    if let Some((path, sha256)) = &plan.cs2_gsi_cfg {
        let _ = crate::owned_file::remove_if_unchanged(path, sha256);
    }

    let mut seen = HashSet::new();
    for target in &plan.credential_targets {
        if is_clipline_credential_target(target) && seen.insert(target.to_owned()) {
            let _ = delete_credential(target);
        }
    }
    for target in enumerated_credentials {
        if is_clipline_credential_target(target) && seen.insert(target.to_owned()) {
            let _ = delete_credential(target);
        }
    }
}

fn remove_replay_run_best_effort(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if !metadata.is_dir() || is_link_or_reparse_point(&metadata) {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let entry_path = entry.path();
        let Some(name) = entry_path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name != clipline_storage::REPLAY_CACHE_OWNER_FILE && !is_replay_segment_file_name(name) {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&entry_path) else {
            continue;
        };
        if metadata.is_file() && !is_link_or_reparse_point(&metadata) {
            let _ = fs::remove_file(entry_path);
        }
    }
    let _ = fs::remove_dir(path);
}

fn is_replay_segment_file_name(name: &str) -> bool {
    let Some(stem) = name
        .strip_suffix(".bin")
        .or_else(|| name.strip_suffix(".tmp"))
    else {
        return false;
    };
    let Some(id) = stem.strip_prefix("seg_") else {
        return false;
    };
    id.len() >= 8 && id.bytes().all(|byte| byte.is_ascii_digit()) && id.parse::<u64>().is_ok()
}

fn remove_tree_best_effort_except(path: &Path, protected_roots: &[PathBuf]) {
    if protected_roots
        .iter()
        .any(|protected| same_or_nested(path, protected))
    {
        return;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if is_link_or_reparse_point(&metadata) {
        let _ = fs::remove_file(path).or_else(|_| fs::remove_dir(path));
    } else if metadata.is_dir() {
        let contains_protected = protected_roots
            .iter()
            .any(|protected| same_or_nested(protected, path));
        if contains_protected {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    remove_tree_best_effort_except(&entry.path(), protected_roots);
                }
            }
            let _ = fs::remove_dir(path);
        } else {
            let _ = fs::remove_dir_all(path);
        }
    } else {
        let _ = fs::remove_file(path);
    }
}

fn same_path(left: &Path, right: &Path) -> bool {
    path_key(left) == path_key(right)
}

fn same_or_nested(path: &Path, root: &Path) -> bool {
    let path = path_key(path);
    let root = path_key(root);
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|suffix| suffix.starts_with(['/', '\\']))
}

fn path_key(path: &Path) -> String {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    path.to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_ascii_lowercase()
}

fn dedup_paths(paths: &mut Vec<PathBuf>) {
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path_key(path)));
}

fn is_clipline_credential_target(target: &str) -> bool {
    CREDENTIAL_PREFIXES
        .iter()
        .any(|prefix| target.starts_with(prefix))
}

fn push_unique_credential(targets: &mut Vec<String>, target: &str) {
    if is_clipline_credential_target(target) && !targets.iter().any(|existing| existing == target) {
        targets.push(target.to_owned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
    use std::cell::RefCell;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn layout(root: &Path) -> CleanupLayout {
        CleanupLayout {
            config_dir: root.join("Roaming/Clipline"),
            local_cache_dir: root.join("Local/Clipline"),
            temp_dir: root.join("Temp/Clipline"),
            local_identifier_dir: root.join("Local/io.clipline.app"),
            roaming_identifier_dir: root.join(if cfg!(feature = "tauri-shell") {
                "Roaming/io.clipline.app"
            } else {
                "Roaming/Clipline-Electron"
            }),
            profile_dir: root.join("Users/Alice"),
            default_media_dir: root.join("Users/Alice/Videos/Clipline"),
        }
    }

    fn write_settings(layout: &CleanupLayout, json: &str) {
        fs::create_dir_all(&layout.config_dir).unwrap();
        fs::write(layout.config_dir.join("settings.json"), json).unwrap();
    }

    fn contains_path(paths: &[PathBuf], expected: &Path) -> bool {
        paths.iter().any(|path| path == expected)
    }

    #[test]
    fn cleanup_request_is_routed_before_normal_app_startup() {
        assert_eq!(
            cleanup_request(["Clipline.exe", "--uninstall-cleanup"]),
            Some(CleanupRequest::RemoveData { delete_recordings: false })
        );
        assert_eq!(
            cleanup_request(["Clipline.exe", "--uninstall-cleanup", "--delete-recordings",]),
            Some(CleanupRequest::RemoveData { delete_recordings: true })
        );
        assert_eq!(cleanup_request(["Clipline.exe", "--autostart"]), None);
    }

    #[test]
    fn keeping_shared_data_only_cleans_up_startup_even_with_conflicting_flags() {
        let request = cleanup_request(["--uninstall-cleanup", "--keep-data", "--delete-recordings"])
            .unwrap();
        let mut startup = Vec::new();
        dispatch_cleanup(
            request,
            || -> std::io::Result<()> { panic!("keep-data must not require the profile lock") },
            |name| {
                startup.push(name.to_owned());
                Ok(())
            },
            |_| panic!("must not touch shared data"),
        )
        .unwrap();
        assert_eq!(startup, ["clipline-app", "Clipline"]);
    }

    #[test]
    fn busy_profile_fails_uninstall_before_deleting_data_or_registration() {
        let error = dispatch_cleanup(
            CleanupRequest::RemoveData { delete_recordings: true },
            || Err::<(), _>(std::io::ErrorKind::WouldBlock.into()),
            |_| panic!("must preserve startup when uninstall is blocked"),
            |_| panic!("must preserve shared data while recording"),
        )
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    }

    #[cfg(feature = "electron")]
    #[test]
    fn removing_electron_preserves_tauri_runtime_and_profiles() {
        let root = TestDir::new("clipline-uninstall", "sibling-tauri");
        let layout = layout(root.path());
        let protected = [
            layout.local_cache_dir.join("clipline-app.exe"),
            layout.local_cache_dir.join("ffmpeg/ffmpeg.exe"),
            layout.local_cache_dir.join("EBWebView/Cache/data"),
            layout.local_identifier_dir.join("state"),
            root.path().join("Roaming/io.clipline.app/state"),
            root.path().join("Local/Clipline-Electron/unrelated"),
        ];
        for file in &protected {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"not owned by Electron").unwrap();
        }
        fs::create_dir_all(&layout.roaming_identifier_dir).unwrap();
        let plan = build_cleanup_plan(&layout, true);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));
        assert!(!layout.roaming_identifier_dir.exists());
        for file in protected {
            assert!(file.is_file(), "removed {}", file.display());
        }
    }

    #[test]
    fn plan_wipes_only_known_residue_and_preserves_recordings_by_default() {
        let root = TestDir::new("clipline-uninstall", "known-residue");
        let layout = layout(root.path());
        let media = root.path().join("Custom Media");
        write_settings(
            &layout,
            &format!(r#"{{"media_dir":{:?}}}"#, media.display().to_string()),
        );

        let plan = build_cleanup_plan(&layout, false);

        assert!(contains_path(&plan.remove_trees, &layout.config_dir));
        assert!(contains_path(&plan.remove_trees, &layout.temp_dir));
        for child in [
            "ffmpeg",
            "ffmpeg-staging",
            "cloud-cache",
            "support-staging",
        ] {
            assert!(contains_path(
                &plan.remove_trees,
                &layout.local_cache_dir.join(child)
            ));
        }
        assert!(!contains_path(&plan.remove_trees, &layout.local_cache_dir));
        assert!(!plan.delete_recordings);
        assert!(contains_path(&plan.media_dirs, &media));
        assert!(!plan
            .remove_trees
            .iter()
            .any(|path| { path.ends_with(Path::new("Microsoft").join("EdgeWebView")) }));
    }

    #[test]
    fn opted_in_cleanup_deletes_managed_media_but_leaves_foreign_files_and_custom_root() {
        let root = TestDir::new("clipline-uninstall", "delete-recordings");
        let layout = layout(root.path());
        let media = root.path().join("Custom Media");
        let managed = media.join("owned.mp4");
        let foreign = media.join("foreign.mp4");
        fs::create_dir_all(&media).unwrap();
        fs::write(&managed, b"owned").unwrap();
        fs::write(managed.with_extension("clipline.json"), b"{}").unwrap();
        fs::write(&foreign, b"foreign").unwrap();
        write_settings(
            &layout,
            &format!(r#"{{"media_dir":{:?}}}"#, media.display().to_string()),
        );

        let plan = build_cleanup_plan(&layout, true);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(!managed.exists());
        assert!(foreign.exists());
        assert!(media.exists(), "custom media directories are user-owned");
    }

    #[test]
    fn executor_removes_known_residue_without_removing_local_cache_root() {
        let root = TestDir::new("clipline-uninstall", "execute-residue");
        let layout = layout(root.path());
        write_settings(&layout, "{}");
        for path in [
            layout.temp_dir.join("logs/clipline.log"),
            layout.local_cache_dir.join("ffmpeg/ffmpeg.exe"),
            layout.local_cache_dir.join("image-cache/abc123.img"),
            layout.local_cache_dir.join("EBWebView/Cache/data"),
            layout.local_identifier_dir.join("cache/data"),
            layout.roaming_identifier_dir.join("state/data"),
        ] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"residue").unwrap();
        }
        let unrelated = layout.local_cache_dir.join("leave-me.txt");
        fs::write(&unrelated, b"unrelated").unwrap();

        let plan = build_cleanup_plan(&layout, false);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(!layout.config_dir.exists());
        assert!(!layout.temp_dir.exists());
        assert_eq!(layout.local_identifier_dir.exists(), !cfg!(feature = "tauri-shell"));
        assert_eq!(layout.local_cache_dir.join("EBWebView").exists(), !cfg!(feature = "tauri-shell"));
        assert!(!layout.roaming_identifier_dir.exists());
        assert!(!layout.local_cache_dir.join("image-cache").exists());
        assert!(layout.local_cache_dir.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn uninstall_removes_versioned_github_plugin_directories() {
        let root = TestDir::new("clipline-uninstall", "github-plugins");
        let layout = layout(root.path());
        write_settings(&layout, "{}");
        // `%APPDATA%\Clipline\plugins\<producer_id>\<sha12>\clipline-plugin.json`
        // is the installed GitHub plugin layout owned entirely by Clipline.
        let version_dir = layout
            .config_dir
            .join("plugins")
            .join("clipline_cs2")
            .join("0123456789ab");
        let manifest = version_dir.join("clipline-plugin.json");
        fs::create_dir_all(&version_dir).unwrap();
        fs::write(&manifest, br#"{"id":"clipline_cs2","version":"1.0.0"}"#).unwrap();
        fs::write(version_dir.join("transform.js"), b"function createPlugin() {}").unwrap();

        let plan = build_cleanup_plan(&layout, false);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(
            !manifest.exists(),
            "uninstall must remove installed GitHub plugin versions"
        );
        assert!(!layout.config_dir.join("plugins").exists());
        assert!(!layout.config_dir.exists());
    }

    #[test]
    fn cleanup_removes_the_cs2_gsi_cfg_only_while_it_is_unchanged() {
        use sha2::{Digest, Sha256};
        let root = TestDir::new("clipline-uninstall", "cs2-gsi-cfg");
        let layout = layout(root.path());
        let cs2 = root.path().join("CS2");
        let cfg_dir = cs2.join("game/csgo/cfg");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::create_dir_all(cs2.join("game/bin/win64")).unwrap();
        fs::write(cs2.join("game/bin/win64/cs2.exe"), b"MZ").unwrap();
        let ours = cfg_dir.join("gamestate_integration_clipline.cfg");
        let content = b"\"Clipline\" { \"uri\" \"http://127.0.0.1:27893/\" }";
        let sha256: String = Sha256::digest(content)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let settings = |path: &Path| {
            serde_json::json!({
                "games": { "cs2_gsi": {
                    "port": 27893,
                    "token": "abcdef0123456789ABCDEF",
                    "installed_cfg": { "path": path, "sha256": sha256 }
                }}
            })
            .to_string()
        };

        // Edited by the user since install: kept.
        fs::write(&ours, b"user edited").unwrap();
        write_settings(&layout, &settings(&ours));
        let plan = build_cleanup_plan(&layout, false);
        assert_eq!(plan.cs2_gsi_cfg.as_ref().map(|c| c.0.as_path()), Some(ours.as_path()));
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));
        assert!(ours.exists(), "a modified cfg must survive uninstall");

        // Unchanged Clipline cfg: removed; sibling user cfgs untouched.
        fs::write(&ours, content).unwrap();
        let autoexec = cfg_dir.join("autoexec.cfg");
        fs::write(&autoexec, b"bind x y").unwrap();
        write_settings(&layout, &settings(&ours));
        let plan = build_cleanup_plan(&layout, false);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));
        assert!(!ours.exists(), "the unchanged Clipline cfg is removed");
        assert!(autoexec.exists());

        // Settings are user-writable: a matching hash never authorizes
        // deleting a file outside a CS2 cfg folder or under another name.
        let elsewhere = root.path().join("Protected");
        fs::create_dir_all(&elsewhere).unwrap();
        for decoy in [
            elsewhere.join("gamestate_integration_clipline.cfg"),
            cfg_dir.join("important.cfg"),
        ] {
            fs::write(&decoy, content).unwrap();
            write_settings(&layout, &settings(&decoy));
            let plan = build_cleanup_plan(&layout, false);
            assert!(plan.cs2_gsi_cfg.is_none(), "{decoy:?} must not be a cleanup target");
            execute_cleanup_plan_with(&plan, [], |_| Ok(()));
            assert!(decoy.exists(), "{decoy:?} must survive uninstall");
        }
    }

    #[test]
    fn opted_in_cleanup_removes_only_an_empty_default_media_root() {
        let root = TestDir::new("clipline-uninstall", "default-media-root");
        let layout = layout(root.path());
        let clip = layout.default_media_dir.join("owned.mp4");
        fs::create_dir_all(&layout.default_media_dir).unwrap();
        fs::write(&clip, b"owned").unwrap();
        fs::write(clip.with_extension("clipline.json"), b"{}").unwrap();
        write_settings(&layout, "{}");

        let plan = build_cleanup_plan(&layout, true);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(!layout.default_media_dir.exists());

        fs::create_dir_all(&layout.default_media_dir).unwrap();
        let foreign = layout.default_media_dir.join("foreign.mp4");
        fs::write(&foreign, b"foreign").unwrap();
        let plan = build_cleanup_plan(&layout, true);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(foreign.exists());
        assert!(layout.default_media_dir.exists());
    }

    #[test]
    fn backup_settings_supply_media_replay_and_credential_cleanup_targets() {
        let root = TestDir::new("clipline-uninstall", "backup-settings");
        let layout = layout(root.path());
        let media = root.path().join("Media");
        let replay = root.path().join("Replay");
        let replay_run = replay.join("clipline-replay-cache-123000000000-456-0");
        fs::create_dir_all(&replay_run).unwrap();
        fs::write(
            replay_run.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"456:116444737220000000","created_at_unix":123}"#,
        )
        .unwrap();
        fs::create_dir_all(&layout.config_dir).unwrap();
        fs::write(layout.config_dir.join("settings.json"), b"not json").unwrap();
        fs::write(
            layout.config_dir.join("settings.json.bak"),
            format!(
                r#"{{
                    "media_dir": {:?},
                    "replay_storage": {{"mode":"disk","disk_dir":{:?}}},
                    "cloud": {{
                        "credential_target":"Clipline Cloud:current",
                        "credential_cleanup_targets":["Clipline Cloud:old"]
                    }},
                    "osu": {{
                        "credential_target":"Clipline osu!:current",
                        "credential_cleanup_targets":["Clipline osu!:old"]
                    }}
                }}"#,
                media.display().to_string(),
                replay.display().to_string(),
            ),
        )
        .unwrap();

        let plan = build_cleanup_plan(&layout, false);

        assert!(contains_path(&plan.replay_trees, &replay_run));
        assert_eq!(
            plan.credential_targets,
            [
                "Clipline Cloud:current",
                "Clipline Cloud:old",
                "Clipline osu!:current",
                "Clipline osu!:old",
            ]
        );
    }

    #[test]
    fn replay_runs_inside_media_are_removed_only_with_recording_consent() {
        let root = TestDir::new("clipline-uninstall", "replay-media-overlap");
        let layout = layout(root.path());
        let media = root.path().join("Media");
        let replay_run = media.join("clipline-replay-cache-123000000000-456-0");
        fs::create_dir_all(&replay_run).unwrap();
        fs::write(
            replay_run.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"456:116444737220000000","created_at_unix":123}"#,
        )
        .unwrap();
        write_settings(
            &layout,
            &format!(
                r#"{{
                    "media_dir": {:?},
                    "replay_storage": {{"mode":"disk","disk_dir":{:?}}}
                }}"#,
                media.display().to_string(),
                media.display().to_string(),
            ),
        );

        let keep = build_cleanup_plan(&layout, false);
        let delete = build_cleanup_plan(&layout, true);

        assert!(!contains_path(&keep.replay_trees, &replay_run));
        assert!(contains_path(&delete.replay_trees, &replay_run));
    }

    #[test]
    fn replay_cleanup_requires_the_generated_run_name_shape() {
        let root = TestDir::new("clipline-uninstall", "strict-replay-run-name");
        let layout = layout(root.path());
        let replay = root.path().join("Replay");
        let valid = replay.join("clipline-replay-cache-123000000000-456-0");
        let unowned = replay.join("clipline-replay-cache-123000000000-457-0");
        let malformed = replay.join("clipline-replay-cache-123000000000-458-0");
        let mismatched = replay.join("clipline-replay-cache-123000000000-459-0");
        let wrong_timestamp = replay.join("clipline-replay-cache-123000000000-460-0");
        let impossible_process_time = replay.join("clipline-replay-cache-123000000000-461-0");
        let unrelated = replay.join("clipline-replay-cache-backup");
        fs::create_dir_all(&valid).unwrap();
        fs::write(
            valid.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"456:116444737220000000","created_at_unix":123}"#,
        )
        .unwrap();
        fs::create_dir_all(&wrong_timestamp).unwrap();
        fs::write(
            wrong_timestamp.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"460:116444737220000000","created_at_unix":999}"#,
        )
        .unwrap();
        fs::create_dir_all(&impossible_process_time).unwrap();
        fs::write(
            impossible_process_time.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"461:116444737240000000","created_at_unix":123}"#,
        )
        .unwrap();
        fs::create_dir_all(&unowned).unwrap();
        fs::create_dir_all(&malformed).unwrap();
        fs::write(
            malformed.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            b"{}",
        )
        .unwrap();
        fs::create_dir_all(&mismatched).unwrap();
        fs::write(
            mismatched.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"999:116444737220000000","created_at_unix":123}"#,
        )
        .unwrap();
        fs::create_dir_all(&unrelated).unwrap();
        write_settings(
            &layout,
            &format!(
                r#"{{"replay_storage":{{"mode":"disk","disk_dir":{:?}}}}}"#,
                replay.display().to_string(),
            ),
        );

        let plan = build_cleanup_plan(&layout, false);

        assert!(contains_path(&plan.replay_trees, &valid));
        assert!(!contains_path(&plan.replay_trees, &unowned));
        assert!(!contains_path(&plan.replay_trees, &malformed));
        assert!(!contains_path(&plan.replay_trees, &mismatched));
        assert!(!contains_path(&plan.replay_trees, &wrong_timestamp));
        assert!(!contains_path(&plan.replay_trees, &impossible_process_time));
        assert!(!contains_path(&plan.replay_trees, &unrelated));
    }

    #[test]
    fn replay_cleanup_never_recursively_deletes_unknown_files() {
        let root = TestDir::new("clipline-uninstall", "replay-foreign-file");
        let layout = layout(root.path());
        let replay = root.path().join("Replay");
        let run = replay.join("clipline-replay-cache-123000000000-456-0");
        let owned_only_run = replay.join("clipline-replay-cache-123000000000-457-0");
        let segment = run.join("seg_00000000.bin");
        let temporary_segment = run.join("seg_00000001.tmp");
        let foreign = run.join("keep-me.txt");
        fs::create_dir_all(&run).unwrap();
        fs::write(
            run.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"456:116444737220000000","created_at_unix":123}"#,
        )
        .unwrap();
        fs::write(&segment, b"owned").unwrap();
        fs::write(&temporary_segment, b"owned").unwrap();
        fs::write(&foreign, b"foreign").unwrap();
        fs::create_dir_all(&owned_only_run).unwrap();
        fs::write(
            owned_only_run.join(clipline_storage::REPLAY_CACHE_OWNER_FILE),
            br#"{"process_instance_id":"457:116444737220000000","created_at_unix":123}"#,
        )
        .unwrap();
        fs::write(owned_only_run.join("seg_00000000.bin"), b"owned").unwrap();
        write_settings(
            &layout,
            &format!(
                r#"{{"replay_storage":{{"mode":"disk","disk_dir":{:?}}}}}"#,
                replay.display().to_string(),
            ),
        );

        let plan = build_cleanup_plan(&layout, false);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(!segment.exists());
        assert!(!temporary_segment.exists());
        assert!(!run.join(clipline_storage::REPLAY_CACHE_OWNER_FILE).exists());
        assert!(foreign.exists());
        assert!(run.exists());
        assert!(!owned_only_run.exists());
    }

    #[test]
    fn cleanup_preserves_a_custom_media_tree_nested_under_app_residue() {
        let root = TestDir::new("clipline-uninstall", "nested-custom-media");
        let layout = layout(root.path());
        let media = layout.config_dir.join("Media");
        let clip = media.join("owned.mp4");
        let foreign = media.join("foreign.txt");
        fs::create_dir_all(&media).unwrap();
        fs::write(&clip, b"owned").unwrap();
        fs::write(clip.with_extension("clipline.json"), b"{}").unwrap();
        fs::write(&foreign, b"foreign").unwrap();
        write_settings(
            &layout,
            &format!(r#"{{"media_dir":{:?}}}"#, media.display().to_string()),
        );

        let plan = build_cleanup_plan(&layout, false);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(clip.exists());
        assert!(foreign.exists());
        assert!(media.exists());
        assert!(!layout.config_dir.join("settings.json").exists());
    }

    #[test]
    fn opted_in_cleanup_includes_configured_and_default_media_roots() {
        let root = TestDir::new("clipline-uninstall", "fallback-media");
        let layout = layout(root.path());
        let custom = root.path().join("Custom Media");
        let custom_clip = custom.join("custom.mp4");
        let fallback_clip = layout.default_media_dir.join("fallback.mp4");
        for clip in [&custom_clip, &fallback_clip] {
            fs::create_dir_all(clip.parent().unwrap()).unwrap();
            fs::write(clip, b"owned").unwrap();
            fs::write(clip.with_extension("clipline.json"), b"{}").unwrap();
        }
        write_settings(
            &layout,
            &format!(r#"{{"media_dir":{:?}}}"#, custom.display().to_string()),
        );

        let plan = build_cleanup_plan(&layout, true);
        execute_cleanup_plan_with(&plan, [], |_| Ok(()));

        assert!(!custom_clip.exists());
        assert!(custom.exists());
        assert!(!fallback_clip.exists());
        assert!(!layout.default_media_dir.exists());
    }

    #[test]
    fn dangerous_media_and_replay_roots_are_rejected() {
        let root = TestDir::new("clipline-uninstall", "dangerous-roots");
        let layout = layout(root.path());
        let replay_run = layout
            .local_cache_dir
            .join("clipline-replay-cache-123-456-0");
        fs::create_dir_all(&replay_run).unwrap();
        write_settings(
            &layout,
            &format!(
                r#"{{
                    "media_dir": {:?},
                    "replay_storage": {{"mode":"disk","disk_dir":{:?}}}
                }}"#,
                layout.profile_dir.display().to_string(),
                layout.local_cache_dir.display().to_string(),
            ),
        );

        let plan = build_cleanup_plan(&layout, true);

        assert!(!contains_path(&plan.media_dirs, &layout.profile_dir));
        assert!(contains_path(&plan.media_dirs, &layout.default_media_dir));
        assert!(!contains_path(&plan.replay_trees, &replay_run));
        assert!(!contains_path(&plan.remove_trees, &layout.local_cache_dir));
    }

    #[test]
    fn executor_sweeps_enumerated_credentials() {
        let root = TestDir::new("clipline-uninstall", "system-cleanup-callbacks");
        let layout = layout(root.path());
        write_settings(
            &layout,
            r#"{
                "cloud":{
                    "credential_target":"Clipline Cloud:settings",
                    "credential_cleanup_targets":["Unrelated credential"]
                }
            }"#,
        );
        let plan = build_cleanup_plan(&layout, false);
        let credentials = RefCell::new(Vec::new());

        execute_cleanup_plan_with(
            &plan,
            [
                "Clipline Cloud:swept",
                "Clipline osu!:swept",
                "Another unrelated credential",
            ],
            |target| {
                credentials.borrow_mut().push(target.to_owned());
                Ok(())
            },
        );

        assert_eq!(
            credentials.into_inner(),
            [
                "Clipline Cloud:settings",
                "Clipline Cloud:swept",
                "Clipline osu!:swept",
            ]
        );
    }
}

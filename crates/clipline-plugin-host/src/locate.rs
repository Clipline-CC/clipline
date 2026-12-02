//! Locate the bundled worker executable and turn launch failures into an
//! actionable, user-facing diagnostic.
//!
//! The worker is optional: when it is missing or Windows refuses to start it,
//! game-event plugins are unavailable but capture and recording continue.

use std::io;
use std::path::{Path, PathBuf};

/// File stem shared by the dev build (`target/<profile>/`), the staged Tauri
/// sidecar (`bin/clipline-plugin-host-<triple>.exe`), and the installed copy
/// next to `Clipline.exe`.
pub const WORKER_STEM: &str = "clipline-plugin-host";

/// Where the worker was looked for, and whether it was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkerLocation {
    Found(PathBuf),
    Missing { searched: Vec<PathBuf> },
}

const RECORDING_CONTINUES: &str =
    "Game event plugins are unavailable. Recording continues normally.";

impl WorkerLocation {
    /// Settings-facing diagnostic when the worker is missing; `None` when found.
    pub fn diagnostic(&self) -> Option<String> {
        let Self::Missing { searched } = self else {
            return None;
        };
        let looked_in = if searched.is_empty() {
            "the Clipline install folder could not be determined".to_string()
        } else {
            searched
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        };
        Some(format!(
            "{RECORDING_CONTINUES} The plugin worker {WORKER_STEM}{suffix} was not found \
             (looked for: {looked_in}). Reinstall Clipline to restore it; for a local \
             development build, run `cargo build -p clipline-plugin-host`.",
            suffix = std::env::consts::EXE_SUFFIX,
        ))
    }
}

/// Tauri bundles `externalBin` sidecars from `<name>-<target-triple>.exe`;
/// the installer strips the suffix, but a sidecar copied verbatim keeps it.
#[cfg(all(windows, any(target_arch = "x86_64", target_arch = "aarch64")))]
fn target_triple_file_name() -> Option<String> {
    Some(format!(
        "{WORKER_STEM}-{}-pc-windows-msvc{}",
        std::env::consts::ARCH,
        std::env::consts::EXE_SUFFIX
    ))
}

#[cfg(not(all(windows, any(target_arch = "x86_64", target_arch = "aarch64"))))]
fn target_triple_file_name() -> Option<String> {
    None
}

/// Candidate worker paths beside the running app, most specific first: the
/// installed / dev-build plain name, then the target-triple sidecar name.
pub fn worker_candidates(app_dir: &Path) -> Vec<PathBuf> {
    let plain = format!("{WORKER_STEM}{}", std::env::consts::EXE_SUFFIX);
    std::iter::once(plain)
        .chain(target_triple_file_name())
        .map(|name| app_dir.join(name))
        .collect()
}

/// Find the worker beside the app executable in `app_dir`.
pub fn locate_worker(app_dir: &Path) -> WorkerLocation {
    let searched = worker_candidates(app_dir);
    match searched
        .iter()
        .find(|candidate| std::fs::metadata(candidate).is_ok_and(|m| m.is_file()))
    {
        Some(found) => WorkerLocation::Found(found.clone()),
        None => WorkerLocation::Missing { searched },
    }
}

/// Find the worker beside the currently running executable.
pub fn locate_worker_for_current_exe() -> WorkerLocation {
    match std::env::current_exe() {
        Ok(exe) => match exe.parent() {
            Some(dir) => locate_worker(dir),
            None => WorkerLocation::Missing {
                searched: Vec::new(),
            },
        },
        Err(_) => WorkerLocation::Missing {
            searched: Vec::new(),
        },
    }
}

/// One actionable sentence explaining why the worker could not be launched.
pub fn launch_failure_hint(err: &io::Error) -> &'static str {
    #[cfg(windows)]
    {
        match err.raw_os_error() {
            // ERROR_VIRUS_INFECTED / ERROR_VIRUS_DELETED
            Some(225 | 226) => {
                return "Your antivirus blocked or removed the plugin worker. Allow \
                        clipline-plugin-host.exe or reinstall Clipline. Recording continues normally.";
            }
            // ERROR_ACCESS_DISABLED_BY_POLICY, ERROR_SYSTEM_INTEGRITY_* (code integrity
            // and reputation verdicts used by Smart App Control / App Control for Business).
            Some(1260 | 4551..=4559 | 4580..=4582) => {
                return "A Windows app control policy (Smart App Control, App Control for \
                        Business, or AppLocker) blocked the plugin worker. Recording continues normally.";
            }
            _ => {}
        }
    }
    match err.kind() {
        io::ErrorKind::NotFound => {
            "The plugin worker is missing. Reinstall Clipline to restore it. Recording continues normally."
        }
        io::ErrorKind::PermissionDenied => {
            "Windows denied launching or isolating the plugin worker, usually because of \
             antivirus or because Clipline was started inside another app's restricted job. \
             Recording continues normally."
        }
        _ => RECORDING_CONTINUES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "clipline-plugin-host-locate-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn plain_name() -> String {
        format!("{WORKER_STEM}{}", std::env::consts::EXE_SUFFIX)
    }

    #[test]
    fn finds_installed_worker_next_to_the_app() {
        let dir = temp_dir("installed");
        let exe = dir.join(plain_name());
        fs::write(&exe, b"stub").unwrap();
        assert_eq!(locate_worker(&dir), WorkerLocation::Found(exe));
        assert_eq!(locate_worker(&dir).diagnostic(), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plain_name_is_searched_before_any_target_triple_fallback() {
        let dir = temp_dir("order");
        let candidates = worker_candidates(&dir);
        assert_eq!(candidates.first(), Some(&dir.join(plain_name())));
        assert!(candidates.iter().all(|c| c.parent() == Some(dir.as_path())));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn falls_back_to_target_triple_sidecar_name() {
        let dir = temp_dir("triple");
        let exe = dir.join("clipline-plugin-host-x86_64-pc-windows-msvc.exe");
        fs::write(&exe, b"stub").unwrap();
        assert_eq!(locate_worker(&dir), WorkerLocation::Found(exe));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_directory_with_the_worker_name_is_not_a_worker() {
        let dir = temp_dir("dir");
        fs::create_dir_all(dir.join(plain_name())).unwrap();
        assert!(matches!(
            locate_worker(&dir),
            WorkerLocation::Missing { .. }
        ));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_worker_reports_where_it_looked_and_that_recording_continues() {
        let dir = temp_dir("missing");
        let location = locate_worker(&dir);
        let WorkerLocation::Missing { searched } = &location else {
            panic!("expected Missing, got {location:?}");
        };
        assert_eq!(searched, &worker_candidates(&dir));
        let diag = location
            .diagnostic()
            .expect("missing worker has a diagnostic");
        assert!(diag.contains(&plain_name()), "{diag}");
        assert!(diag.contains(&dir.display().to_string()), "{diag}");
        assert!(diag.contains("Reinstall Clipline"), "{diag}");
        assert!(
            diag.contains("cargo build -p clipline-plugin-host"),
            "{diag}"
        );
        assert!(diag.contains("Recording continues"), "{diag}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn launch_failures_map_to_actionable_hints() {
        let not_found = io::Error::from(io::ErrorKind::NotFound);
        assert!(launch_failure_hint(&not_found).contains("Reinstall Clipline"));
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(launch_failure_hint(&denied).contains("antivirus"));
        let other = io::Error::other("boom");
        assert!(launch_failure_hint(&other).contains("Recording continues"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_policy_and_antivirus_blocks_are_named() {
        for code in [225, 226] {
            let hint = launch_failure_hint(&io::Error::from_raw_os_error(code));
            assert!(hint.contains("antivirus"), "{code}: {hint}");
        }
        for code in [1260, 4551, 4556, 4580] {
            let hint = launch_failure_hint(&io::Error::from_raw_os_error(code));
            assert!(hint.contains("Smart App Control"), "{code}: {hint}");
        }
    }
}

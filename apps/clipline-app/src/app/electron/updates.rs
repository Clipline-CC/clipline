use std::fs::{self, File};
use std::io::{self, Read};
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use reqwest::{StatusCode, blocking::Client};
use semver::Version;
use serde::Deserialize;
use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
use windows_sys::Win32::System::Threading::DETACHED_PROCESS;

use super::{MicTestState, RuntimeState, window};
use crate::ipc::{AppHandle, async_runtime};
use crate::updates::UpdateChannel;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASE_KEY: &str = "RWTm5ksml1DgiXheR48k0mC5ue9mQsnaK0Pa3S8G8virP7ar6HIOLunZ";
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
// Only one install may own the staged file, including while it is reopened
// read-only for verification or cleaned up after a failed download.
static INSTALLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(serde::Serialize)]
pub(crate) struct UpdateCheckResult {
    pub(crate) channel: UpdateChannel,
    pub(crate) channel_label: &'static str,
    pub(crate) current_version: &'static str,
    pub(crate) available: bool,
    pub(crate) version: Option<String>,
    pub(crate) date: Option<String>,
    pub(crate) endpoint: &'static str,
    pub(crate) status: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    pub_date: Option<String>,
    platforms: Platforms,
}

#[derive(Deserialize)]
struct Platforms {
    #[serde(rename = "windows-x86_64")]
    windows: Asset,
}

#[derive(Deserialize)]
struct Asset {
    url: String,
    signature: String,
}

struct Update {
    version: String,
    date: Option<String>,
    url: String,
    signature: Signature,
}

fn select_update(channel: UpdateChannel, manifest: Manifest) -> Result<Option<Update>, String> {
    let version = manifest
        .version
        .strip_prefix('v')
        .unwrap_or(&manifest.version);
    let release = Version::parse(version).map_err(|e| format!("invalid update version: {e}"))?;
    let current = Version::parse(VERSION).expect("Cargo package version is semver");
    if !release.cmp_precedence(&current).is_gt() {
        return Ok(None);
    }

    // The manifest is not signed. Bind the version and installer family to
    // both the release URL and the filename in the signed minisign comment.
    let filename = format!("Clipline_{version}_x64-electron-setup.exe");
    let tag = match channel {
        UpdateChannel::Stable => format!("v{version}"),
        UpdateChannel::Nightly => "nightly".into(),
    };
    let asset = manifest.platforms.windows;
    let expected = format!("https://github.com/Clipline-CC/clipline/releases/download/{tag}/{filename}");
    if asset.url != expected {
        return Err("update does not point to the expected Clipline Electron installer".into());
    }
    let encoded = STANDARD
        .decode(asset.signature.trim())
        .map_err(|e| e.to_string())?;
    let signature = Signature::decode(std::str::from_utf8(&encoded).map_err(|e| e.to_string())?)
        .map_err(|e| format!("invalid update signature: {e}"))?;
    let signed_name = signature
        .trusted_comment()
        .split('\t')
        .find_map(|s| s.strip_prefix("file:"));
    if signed_name != Some(filename.as_str()) {
        return Err("update signature is for a different installer".into());
    }
    Ok(Some(Update {
        version: version.to_owned(),
        date: manifest.pub_date,
        url: asset.url,
        signature,
    }))
}

fn update_client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .https_only(true)
        .user_agent(concat!("Clipline-Electron/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .build()
}

async fn check_update_for_channel(
    channel: UpdateChannel,
) -> Result<(Option<Update>, Option<String>), String> {
    if !channel.enabled() {
        return Err(format!("{} updates are not available yet", channel.label()));
    }
    async_runtime::spawn_blocking(move || {
        let response = update_client()
            .and_then(|client| {
                client
                    .get(channel.electron_endpoint())
                    .timeout(Duration::from_secs(20))
                    .send()
            })
            .map_err(|e| format!("check for updates: {e}"))?;
        if matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::NO_CONTENT
        ) {
            return Ok((None, Some(missing_release_metadata_message(channel))));
        }
        let response = response.error_for_status().map_err(|e| e.to_string())?;
        let manifest = serde_json::from_reader(io::BufReader::new(response.take(1024 * 1024)))
            .map_err(|e| format!("invalid update manifest: {e}"))?;
        Ok((select_update(channel, manifest)?, None))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn installer_path() -> PathBuf {
    crate::settings::persistence::local_cache_base()
        .join("updates")
        .join("Clipline-electron-setup.exe")
}

fn download_update(update: Update, path: &Path) -> Result<File, Box<dyn std::error::Error>> {
    let key = PublicKey::from_base64(RELEASE_KEY)?;
    let mut verifier = key.verify_stream(&update.signature)?;
    let response = update_client()?
        .get(update.url)
        .timeout(Duration::from_secs(30 * 60))
        .send()?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|n| n > MAX_INSTALLER_BYTES)
    {
        return Err("update exceeds installer size limit".into());
    }

    fs::create_dir_all(path.parent().unwrap())?;
    let _ = fs::remove_file(path);
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(path)?;
    let size = io::copy(&mut response.take(MAX_INSTALLER_BYTES + 1), &mut file)?;
    drop(file);
    if size > MAX_INSTALLER_BYTES {
        return Err("update exceeds installer size limit".into());
    }

    // Verify exactly what will be executed. Keep the read lease through
    // CreateProcess so the file cannot be modified or replaced after hashing.
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let mut buffer = [0; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        verifier.update(&buffer[..read]);
    }
    verifier.finalize()?;
    Ok(file)
}

/// How long after launch the first background update check runs. Long enough
/// that it does not compete with recorder startup, short enough that someone
/// who just opened Clipline learns about a waiting build.
pub(crate) const UPDATE_POLL_FIRST_DELAY: Duration = Duration::from_secs(30);

/// Gap between background update checks. The endpoint is a GitHub release
/// asset served from their CDN, not the rate-limited REST API, so ~144 checks
/// a day of a roughly 1 KB JSON costs nothing worth saving.
pub(crate) const UPDATE_POLL_INTERVAL: Duration = Duration::from_secs(600);

/// Whether a completed check should end the poll. Finding an update is
/// terminal: the rail button stays until the user acts on it, and someone who
/// declined the install should not be asked again every ten minutes.
pub(crate) fn update_poll_is_done(result: &UpdateCheckResult) -> bool {
    result.available
}

/// Poll for a newer build in the background and announce the first one found.
/// The renderer cannot own this: the window closes to tray while the recorder
/// keeps running, and a closed window would stop checking.
pub(crate) fn spawn_update_poller(app: AppHandle) {
    async_runtime::spawn(async move {
        tokio::time::sleep(UPDATE_POLL_FIRST_DELAY).await;
        // The previous installer had to survive shutdown. Remove it once
        // the relaunched app has settled, unless a new install is underway.
        if let Ok(_guard) = INSTALLING.try_lock() {
            let _ = fs::remove_file(installer_path());
        }
        loop {
            let channel = app.state::<RuntimeState>().settings().update_channel;
            // A channel with nothing published behind it is not an error worth
            // reporting every ten minutes.
            if !channel.enabled() {
                tokio::time::sleep(UPDATE_POLL_INTERVAL).await;
                continue;
            }

            match update_check_result(channel).await {
                Ok(result) => {
                    if update_poll_is_done(&result) {
                        tracing::info!(
                            event = "update_available",
                            version = result.version.as_deref().unwrap_or("unknown")
                        );
                        let _ = app.emit("update-available", &result);
                        return;
                    }
                }
                // Offline, DNS down, GitHub blipping — all expected. Keep the
                // same interval rather than retrying tighter.
                Err(error) => {
                    tracing::debug!(event = "update_check_failed", error = %error);
                }
            }
            tokio::time::sleep(UPDATE_POLL_INTERVAL).await;
        }
    });
}

pub(crate) fn missing_release_metadata_message(channel: UpdateChannel) -> String {
    format!(
        "No {} release metadata is published yet. Publish a {} release first.",
        channel.label(),
        channel.label()
    )
}

/// One update check, shaped for both the Settings button and the background
/// poll so the two can never disagree about what "available" means.
async fn update_check_result(channel: UpdateChannel) -> Result<UpdateCheckResult, String> {
    let (update, status) = check_update_for_channel(channel).await?;
    let (version, date) = match update {
        Some(update) => (Some(update.version), update.date),
        None => (None, None),
    };
    Ok(UpdateCheckResult {
        channel,
        channel_label: channel.label(),
        current_version: VERSION,
        available: version.is_some(),
        version,
        date,
        endpoint: channel.electron_endpoint(),
        status,
    })
}

/// A manual Check must honor the channel shown in Settings, which can differ
/// from the saved value until Save is pressed; launch and background checks
/// have no selection in hand and always use the saved channel.
pub(crate) fn resolve_update_channel(selected: Option<UpdateChannel>, saved: UpdateChannel) -> UpdateChannel {
    selected.unwrap_or(saved)
}

#[crate::ipc::command]
pub(crate) async fn check_for_updates(
    state: crate::ipc::State<'_, RuntimeState>,
    channel: Option<UpdateChannel>,
) -> Result<UpdateCheckResult, String> {
    let channel = resolve_update_channel(channel, state.settings().update_channel);
    update_check_result(channel).await
}

#[crate::ipc::command]
pub(crate) async fn install_update(
    app: AppHandle,
    state: crate::ipc::State<'_, RuntimeState>,
    channel: Option<UpdateChannel>,
) -> Result<(), String> {
    let _install = INSTALLING.try_lock().map_err(|_| "already installing an update")?;
    let settings = state.settings();
    let channel = resolve_update_channel(channel, settings.update_channel);
    let reopen_window = settings.reopen_window_after_update;
    drop(settings);
    let (update, status) = check_update_for_channel(channel).await?;
    let Some(update) = update else {
        return Err(status.unwrap_or_else(|| "no update is available".into()));
    };
    let (installer, _lease) = async_runtime::spawn_blocking(move || {
        let path = installer_path();
        let file = download_update(update, &path).map_err(|e| {
            let _ = fs::remove_file(&path);
            format!("download and verify update: {e}")
        })?;
        Ok::<_, String>((path, file))
    })
    .await
    .map_err(|e| e.to_string())??;

    app.state::<MicTestState>().stop();
    let shutdown = state
        .prepare_exit(false)
        .ok_or("the app is already shutting down")?;
    let shutdown_error = match async_runtime::spawn_blocking(move || shutdown.wait()).await {
        Ok(true) => None,
        Ok(false) => Some("timed out while finalizing the recording; try installing again".into()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(error) = shutdown_error {
        if let Some((completion, generation)) = state.update_exit_failed(|| window::exit_app(&app))
        {
            RuntimeState::resume_after_failed_restart(app, completion, generation);
        }
        return Err(error);
    }
    if state.quit_requested() {
        window::exit_app(&app);
        return Ok(());
    }

    // The installer relaunches with --updated, which normally opens to tray.
    if reopen_window {
        if let Err(error) = crate::updates::request_window_on_update_relaunch() {
            tracing::warn!(event = "update_relaunch_marker_write_failed", error = %error);
        }
    }

    // NSIS --updated waits for the running app to close. Don't inherit the
    // IPC pipes or a working directory inside the installation it replaces.
    let launched = Command::new(&installer)
        .args(["--updated", "/S", "--force-run"])
        .current_dir(installer.parent().unwrap())
        .creation_flags(DETACHED_PROCESS)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if let Err(error) = launched {
        if reopen_window {
            crate::updates::clear_update_relaunch_request();
        }
        if state
            .update_exit_failed(|| window::exit_app(&app))
            .is_some()
        {
            let _ = state.start_recording(app.clone());
        }
        return Err(format!("launch update installer: {error}"));
    }
    window::exit_app(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_and_nightly_channels_can_check_updates() {
        assert!(UpdateChannel::Stable.enabled());
        assert!(UpdateChannel::Nightly.enabled());
    }

    #[test]
    fn missing_release_metadata_message_names_channel_workflow() {
        assert_eq!(
            missing_release_metadata_message(UpdateChannel::Nightly),
            "No Nightly release metadata is published yet. Publish a Nightly release first."
        );
        assert_eq!(
            missing_release_metadata_message(UpdateChannel::Stable),
            "No Stable release metadata is published yet. Publish a Stable release first."
        );
    }

    #[test]
    fn shared_release_channel_never_offers_another_installer_family() {
        for suffix in ["setup.exe", "standalone-setup.exe"] {
            let manifest = Manifest {
                version: "9999.0.0".into(),
                pub_date: None,
                platforms: Platforms {
                    windows: Asset {
                        url: format!("https://github.com/Clipline-CC/clipline/releases/download/nightly/Clipline_9999.0.0_x64-{suffix}"),
                        signature: String::new(),
                    },
                },
            };
            let Err(error) = select_update(UpdateChannel::Nightly, manifest) else {
                panic!("unexpected installer offered");
            };
            assert!(error.contains("Electron installer"));
        }
    }

    #[test]
    fn manual_channel_selection_overrides_saved_channel() {
        assert_eq!(
            resolve_update_channel(Some(UpdateChannel::Stable), UpdateChannel::Nightly),
            UpdateChannel::Stable
        );
        assert_eq!(
            resolve_update_channel(None, UpdateChannel::Stable),
            UpdateChannel::Stable
        );
    }
}

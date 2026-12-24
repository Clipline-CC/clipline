use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use reqwest::multipart::{Form, Part};
use serde::Serialize;
use crate::sha256_writer::Sha256Writer;
use crate::ipc::State;
use tokio_util::io::ReaderStream;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zip::write::SimpleFileOptions;

use super::{
    build_commit, hex_sha256, json_bytes, rfc3339, runtime_snapshot, safe_settings,
    support_report_url, system_snapshot, validate_description, BundleRedactor, PreparedBugReport,
    SubmittedBugReport, SupportState, ABANDONED_STAGE_AGE, MAX_BUNDLE_BYTES, PREPARED_LIFETIME,
};
use super::super::{diagnostics, RuntimeState};
use crate::settings::AppSettings;
#[derive(Clone)]
pub(crate) struct PreparedReport {
    pub(super) directory: PathBuf,
    pub(super) bundle: PathBuf,
    pub(super) submission_id: Uuid,
    pub(super) description: String,
    pub(super) sha256: String,
    pub(super) compressed_bytes: u64,
    pub(super) created_at: jiff::Timestamp,
    pub(super) expires_at: SystemTime,
    pub(super) cancel: UploadCancellation,
}

#[derive(Clone, Default)]
pub(super) struct UploadCancellation {
    pub(super) token: Arc<Mutex<CancellationToken>>,
}

impl UploadCancellation {
    pub(super) fn token(&self) -> Result<CancellationToken, String> {
        self.token
            .lock()
            .map(|token| token.clone())
            .map_err(|_| "bug report cancellation lock was poisoned".to_string())
    }

    pub(super) fn cancel(&self) -> Result<(), String> {
        self.token
            .lock()
            .map_err(|_| "bug report cancellation lock was poisoned".to_string())?
            .cancel();
        Ok(())
    }

    pub(super) fn reset(&self) {
        if let Ok(mut token) = self.token.lock() {
            *token = CancellationToken::new();
        }
    }
}
#[derive(Serialize)]
struct UploadMetadata<'a> {
    schema_version: u32,
    submission_id: Uuid,
    description: &'a str,
    app_version: &'static str,
    build_commit: &'static str,
    generated_at: String,
    bundle_sha256: &'a str,
    bundle_bytes: u64,
}
#[crate::ipc::command(async)]
pub async fn prepare_bug_report(
    state: State<'_, SupportState>,
    runtime: State<'_, RuntimeState>,
    description: String,
) -> Result<PreparedBugReport, String> {
    validate_description(&description)?;
    remove_expired_prepared(&state);
    let settings = runtime.settings();
    let runtime_snapshot = runtime_snapshot(&runtime);
    let token = Uuid::new_v4().to_string();
    let submission_id = Uuid::new_v4();
    let directory = staging_root().join(&token);
    let bundle = directory.join("clipline-support.zip");
    let build_directory = directory.clone();
    let build_bundle = bundle.clone();
    let staging_sweep = state.staging_sweep.clone();
    let build = crate::ipc::async_runtime::spawn_blocking(move || {
        staging_sweep.call_once(prune_abandoned_staging);
        build_support_bundle(
            &build_directory,
            &build_bundle,
            &settings,
            runtime_snapshot,
            submission_id,
        )
    })
    .await
    .map_err(|error| format!("support bundle task failed: {error}"))??;
    let created_at = jiff::Timestamp::now();
    let expires_at = SystemTime::now() + PREPARED_LIFETIME;
    let prepared = PreparedReport {
        directory,
        bundle,
        submission_id,
        description,
        sha256: build.sha256,
        compressed_bytes: build.compressed_bytes,
        created_at,
        expires_at,
        cancel: UploadCancellation::default(),
    };
    state
        .prepared
        .lock()
        .map_err(|_| "prepared report state lock was poisoned".to_string())?
        .insert(token.clone(), prepared);
    tracing::info!(
        event = "bug_report_prepared",
        submission_id = %submission_id,
        compressed_bytes = build.compressed_bytes,
        files = build.files.len()
    );
    Ok(PreparedBugReport {
        token,
        submission_id,
        files: build.files,
        compressed_bytes: build.compressed_bytes,
        expires_at: rfc3339(expires_at),
    })
}

#[crate::ipc::command]
pub async fn submit_bug_report(
    state: State<'_, SupportState>,
    token: String,
) -> Result<SubmittedBugReport, String> {
    let prepared = prepared_report(&state, &token)?;
    let cancel = prepared.cancel.token()?;
    if cancel.is_cancelled() {
        prepared.cancel.reset();
        return Err("bug report upload cancelled".into());
    }
    let endpoint = support_report_url()?;
    let file = tokio::fs::File::open(&prepared.bundle)
        .await
        .map_err(|error| format!("open prepared support bundle: {error}"))?;
    let stream = ReaderStream::new(file);
    let bundle = Part::stream_with_length(
        reqwest::Body::wrap_stream(stream),
        prepared.compressed_bytes,
    )
    .file_name("clipline-support.zip")
    .mime_str("application/zip")
    .map_err(|error| format!("build support attachment: {error}"))?;
    let metadata = UploadMetadata {
        schema_version: 1,
        submission_id: prepared.submission_id,
        description: &prepared.description,
        app_version: env!("CARGO_PKG_VERSION"),
        build_commit: build_commit(),
        generated_at: crate::time_format::rfc3339_utc(prepared.created_at),
        bundle_sha256: &prepared.sha256,
        bundle_bytes: prepared.compressed_bytes,
    };
    let metadata = Part::text(
        serde_json::to_string(&metadata)
            .map_err(|error| format!("serialize bug report metadata: {error}"))?,
    )
    .mime_str("application/json")
    .map_err(|error| format!("build support metadata: {error}"))?;
    let form = Form::new()
        .part("metadata", metadata)
        .part("bundle", bundle);
    let request = crate::bounded_http::authenticated_stream_client()?
        .post(endpoint)
        .header("Idempotency-Key", prepared.submission_id.to_string())
        .timeout(crate::bounded_http::upload_timeout(
            prepared.compressed_bytes,
        ))
        .multipart(form)
        .send();
    let response = tokio::select! {
        response = request => response.map_err(|error| format!("send private bug report: {error}"))?,
        () = cancel.cancelled() => {
            prepared.cancel.reset();
            return Err("bug report upload cancelled".into());
        },
    };
    let status = response.status();
    if !status.is_success() {
        let message =
            crate::bounded_http::response_error_message(response, status, "bug report").await;
        tracing::warn!(
            event = "bug_report_upload_failed",
            submission_id = %prepared.submission_id,
            status = %status
        );
        return Err(format!("bug report was not accepted: {message}"));
    }
    let submitted: SubmittedBugReport = crate::bounded_http::response_json_limited(
        response,
        crate::bounded_http::ERROR_BODY_MAX_BYTES,
        "bug report",
    )
    .await?;
    if let Err(error) = remove_prepared(&state, &token).await {
        tracing::warn!(
            event = "bug_report_staging_cleanup_failed",
            submission_id = %prepared.submission_id,
            error = %error
        );
    }
    tracing::info!(
        event = "bug_report_submitted",
        submission_id = %prepared.submission_id,
        report_id = %submitted.report_id
    );
    Ok(submitted)
}
struct BundleBuild {
    files: Vec<String>,
    compressed_bytes: u64,
    sha256: String,
}

struct StagingBuildGuard {
    directory: PathBuf,
    preserve: bool,
}

impl StagingBuildGuard {
    fn new(directory: &Path) -> Self {
        Self {
            directory: directory.to_path_buf(),
            preserve: false,
        }
    }

    fn preserve(&mut self) {
        self.preserve = true;
    }
}

impl Drop for StagingBuildGuard {
    fn drop(&mut self) {
        if !self.preserve {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }
}

fn build_support_bundle(
    directory: &Path,
    bundle: &Path,
    settings: &AppSettings,
    runtime: serde_json::Value,
    submission_id: Uuid,
) -> Result<BundleBuild, String> {
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("create support staging directory: {error}"))?;
    let mut staging_guard = StagingBuildGuard::new(directory);
    let snapshot = directory.join("snapshot");
    let log_files = diagnostics::snapshot_to(&snapshot)?;
    let result = write_support_archive(
        bundle,
        &BundleRedactor::from_settings(settings),
        [
            ("runtime.json", runtime),
            ("settings.redacted.json", safe_settings(settings)),
            ("system.json", system_snapshot()),
        ],
        submission_id,
        log_files,
        MAX_BUNDLE_BYTES,
    )?;
    let _ = std::fs::remove_dir_all(snapshot);
    staging_guard.preserve();
    Ok(result)
}

fn write_support_archive(
    bundle: &Path,
    redactor: &BundleRedactor,
    summaries: [(&str, serde_json::Value); 3],
    submission_id: Uuid,
    log_files: Vec<PathBuf>,
    max_bytes: u64,
) -> Result<BundleBuild, String> {
    let file = File::create(bundle)
        .map_err(|error| format!("create support bundle {bundle:?}: {error}"))?;
    let mut archive = zip::ZipWriter::new(file);
    let mut log_files = log_files;
    log_files.sort_by(|left, right| left.file_name().cmp(&right.file_name()));
    let mut files = Vec::new();
    for path in log_files {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let name = format!("logs/{name}");
        start_bundle_entry(&mut archive, &name)?;
        let (bytes, sha256) = stream_redacted_log(&mut archive, &path, redactor)?;
        files.push(serde_json::json!({ "path": name, "bytes": bytes, "sha256": sha256 }));
    }
    for (name, value) in summaries {
        let bytes = json_bytes(&value)?;
        start_bundle_entry(&mut archive, name)?;
        archive
            .write_all(&bytes)
            .map_err(|error| format!("write support bundle entry {name}: {error}"))?;
        files.push(serde_json::json!({
            "path": name,
            "bytes": bytes.len(),
            "sha256": hex_sha256(&bytes),
        }));
    }
    let names = files
        .iter()
        .filter_map(|file| file["path"].as_str().map(str::to_owned));
    let reported_files = std::iter::once("manifest.json".to_string())
        .chain(names)
        .collect();
    let manifest = serde_json::json!({
        "schema_version": 1,
        "submission_id": submission_id,
        "generated_at": crate::time_format::rfc3339_utc(jiff::Timestamp::now()),
        "app": {
            "version": env!("CARGO_PKG_VERSION"),
            "build_commit": build_commit(),
            "channel": "desktop",
        },
        "logger": {
            "dropped_lines": diagnostics::dropped_lines(),
            "write_errors": diagnostics::write_errors(),
            "max_local_bytes": diagnostics::max_local_bytes(),
        },
        "redactions": [
            "paths", "window_titles", "device_ids", "account_fields",
            "credentials", "email_addresses", "url_queries"
        ],
        "files": files,
    });
    start_bundle_entry(&mut archive, "manifest.json")?;
    archive
        .write_all(&json_bytes(&manifest)?)
        .map_err(|error| format!("write support bundle entry manifest.json: {error}"))?;
    let file = archive
        .finish()
        .map_err(|error| format!("finish support bundle: {error}"))?;
    file.sync_all()
        .map_err(|error| format!("sync support bundle: {error}"))?;
    let compressed_bytes = file
        .metadata()
        .map_err(|error| format!("read support bundle size: {error}"))?
        .len();
    if compressed_bytes > max_bytes {
        return Err(format!(
            "support bundle is too large ({compressed_bytes} bytes; limit {max_bytes})"
        ));
    }
    let bundle_file =
        File::open(bundle).map_err(|error| format!("open support bundle for hashing: {error}"))?;
    let mut reader = BufReader::new(bundle_file);
    let mut digest = Sha256Writer::default();
    std::io::copy(&mut reader, &mut digest)
        .map_err(|error| format!("hash support bundle: {error}"))?;
    let sha256 = digest.finish_hex();
    Ok(BundleBuild {
        files: reported_files,
        compressed_bytes,
        sha256,
    })
}

fn start_bundle_entry(archive: &mut zip::ZipWriter<File>, name: &str) -> Result<(), String> {
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .unix_permissions(0o600);
    archive
        .start_file(name, options)
        .map_err(|error| format!("start support bundle entry {name}: {error}"))
}

fn stream_redacted_log(
    output: &mut impl Write,
    path: &Path,
    redactor: &BundleRedactor,
) -> Result<(u64, String), String> {
    const MAX_RECORD_BYTES: usize = 1024 * 1024;

    let read_error = |error| format!("read diagnostic snapshot {path:?}: {error}");
    let mut reader = BufReader::new(File::open(path).map_err(read_error)?);
    let mut raw = Vec::new();
    let mut digest = Sha256Writer::default();
    let mut bytes = 0;
    loop {
        let limit = (MAX_RECORD_BYTES + 1 - raw.len()) as u64;
        let read = (&mut reader)
            .take(limit)
            .read_until(b'\n', &mut raw)
            .map_err(read_error)?;
        if raw.len() > MAX_RECORD_BYTES {
            return Err(format!(
                "diagnostic snapshot {path:?} contains a record over {MAX_RECORD_BYTES} bytes"
            ));
        }
        let record = std::str::from_utf8(&raw)
            .map_err(|error| read_error(io::Error::new(io::ErrorKind::InvalidData, error)))?;
        if let Some(redacted) = redactor.redact_record(record, read == 0) {
            output
                .write_all(redacted.as_bytes())
                .map_err(|error| format!("write diagnostic snapshot {path:?}: {error}"))?;
            digest.update(redacted.as_bytes());
            bytes += redacted.len() as u64;
            raw.clear();
        }
        if read == 0 {
            break;
        }
    }
    Ok((bytes, digest.finish_hex()))
}
pub(super) fn prepared_report(state: &SupportState, token: &str) -> Result<PreparedReport, String> {
    remove_expired_prepared(state);
    state
        .prepared
        .lock()
        .map_err(|_| "prepared report state lock was poisoned".to_string())?
        .get(token)
        .cloned()
        .ok_or_else(|| "prepared bug report is missing or expired".to_string())
}

pub(super) async fn remove_prepared(state: &SupportState, token: &str) -> Result<(), String> {
    let report = state
        .prepared
        .lock()
        .map_err(|_| "prepared report state lock was poisoned".to_string())?
        .remove(token)
        .ok_or_else(|| "prepared bug report is missing or expired".to_string())?;
    crate::ipc::async_runtime::spawn_blocking(move || {
        std::fs::remove_dir_all(report.directory)
            .map_err(|error| format!("remove prepared support bundle: {error}"))
    })
    .await
    .map_err(|error| format!("remove prepared support bundle task: {error}"))?
}

pub(super) fn remove_expired_prepared(state: &SupportState) {
    let Ok(mut prepared) = state.prepared.lock() else {
        return;
    };
    let now = SystemTime::now();
    let expired = prepared
        .iter()
        .filter_map(|(token, report)| (report.expires_at <= now).then_some(token.clone()))
        .collect::<Vec<_>>();
    let directories: Vec<_> = expired
        .into_iter()
        .filter_map(|token| prepared.remove(&token))
        .map(|report| report.directory)
        .collect();
    drop(prepared);
    if !directories.is_empty() {
        crate::ipc::async_runtime::spawn_blocking(move || {
            for directory in directories {
                let _ = std::fs::remove_dir_all(directory);
            }
        });
    }
}

pub(super) fn staging_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Clipline")
        .join("support-staging")
}

pub(super) fn prune_abandoned_staging() {
    let root = staging_root();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let abandoned = entry
            .metadata()
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| SystemTime::now().duration_since(modified).ok())
            .is_some_and(|age| age >= ABANDONED_STAGE_AGE);
        if abandoned && path.is_dir() {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
    use std::time::Duration;
    #[tokio::test]
    async fn upload_cancellation_requested_before_wait_registration_is_sticky() {
        let cancel = UploadCancellation::default();
        cancel.cancel().unwrap();
        let token = cancel.token().unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(20), token.cancelled())
                .await
                .is_ok(),
            "a cancellation requested during upload setup must still stop the later request"
        );
        cancel.reset();
        assert!(
            !cancel.token().unwrap().is_cancelled(),
            "a completed cancelled attempt must leave the prepared report retryable"
        );
    }

    #[test]
    fn failed_bundle_build_removes_staging_directory() {
        let root = TestDir::new("clipline-app", "support-bundle-failure-cleanup");
        let directory = root.path().join("prepared");
        let bundle = directory.join("clipline-support.zip");
        let result = build_support_bundle(
            &directory,
            &bundle,
            &AppSettings::default(),
            serde_json::json!({}),
            Uuid::new_v4(),
        );
        assert!(
            result.is_err(),
            "diagnostics are intentionally uninitialized"
        );
        assert!(
            !directory.exists(),
            "failed preparation must not retain copied diagnostic data"
        );
    }
    #[test]
    fn slice3_bundle_manifest_describes_exact_redacted_bytes_and_is_written_last() {
        let directory = TestDir::new("clipline-app", "support-bundle-fixture");
        let bundle = directory.path().join("report.zip");
        let log = directory.path().join("clipline.log");
        std::fs::write(&log, "hello Café GRANDMASTER-99\r\nPRIVATE\r\nNAME\r\nAuthorization:\r\n Bearer\r\n hunter2\r\n\r\nhttps://example.com/a?x=1").unwrap();
        let mut settings = AppSettings::default();
        settings.cloud.connected_username = Some("grandmaster-99".into());
        settings.cloud.connected_display_name = Some("Private\r\nName".into());
        let report = write_support_archive(
            &bundle,
            &BundleRedactor::from_settings(&settings),
            [
                (
                    "runtime.json",
                    serde_json::json!({"nested": ["user@example.com"]}),
                ),
                ("settings.redacted.json", safe_settings(&settings)),
                ("system.json", serde_json::json!({"windows_build": 1})),
            ],
            Uuid::new_v4(),
            vec![log],
            MAX_BUNDLE_BYTES,
        )
        .unwrap();

        assert_eq!(report.sha256, hex_sha256(&std::fs::read(&bundle).unwrap()));
        let file = std::fs::File::open(bundle).unwrap();
        assert_eq!(report.compressed_bytes, file.metadata().unwrap().len());
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let names = (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().unwrap().to_string())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                "logs/clipline.log",
                "runtime.json",
                "settings.redacted.json",
                "system.json",
                "manifest.json"
            ]
        );
        let manifest: serde_json::Value =
            serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
        let files = manifest["files"].as_array().unwrap();
        assert_eq!(files.len(), names.len() - 1);
        for (entry, name) in files.iter().zip(&names) {
            assert_eq!(entry["path"], *name);
            let mut bytes = Vec::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            assert_eq!(entry["bytes"], bytes.len());
            assert_eq!(entry["sha256"], hex_sha256(&bytes));
            if name == "logs/clipline.log" {
                assert_eq!(String::from_utf8(bytes).unwrap(), "hello Café <private:1>\r\n<private:2>\r\nAuthorization=<redacted>\r\n\r\nhttps://example.com/a?<query-redacted>");
            } else if name == "runtime.json" {
                assert_eq!(
                    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
                    serde_json::json!({"nested": ["<email>"]})
                );
            }
        }
    }

    #[test]
    fn slice3_bundle_rejects_a_zip_above_the_compressed_size_limit() {
        let directory = TestDir::new("clipline-app", "support-bundle-cap");
        let result = write_support_archive(
            &directory.path().join("report.zip"),
            &BundleRedactor::from_settings(&AppSettings::default()),
            ["runtime.json", "settings.redacted.json", "system.json"]
                .map(|name| (name, serde_json::json!({}))),
            Uuid::new_v4(),
            Vec::new(),
            32,
        );
        assert!(matches!(result, Err(error) if error.contains("limit 32")));
    }

    #[test]
    fn slice3_log_stream_caps_records_before_utf8_decoding() {
        let limit = 1024 * 1024;
        let directory = TestDir::new("clipline-app", "support-log-record-cap");
        let log = directory.path().join("clipline.log");
        let redactor = BundleRedactor::from_settings(&AppSettings::default());
        let continued = " Authorization:\n";
        for contents in [
            "x".repeat(limit + 1),
            "é".repeat(limit / 2 + 1),
            "x".repeat(limit - continued.len()) + continued + "é\n",
        ] {
            std::fs::write(&log, contents).unwrap();
            let mut output = Vec::new();
            let error = stream_redacted_log(&mut output, &log, &redactor).unwrap_err();
            assert!(error.contains("record over 1048576 bytes"), "{error}");
            assert!(output.is_empty());
        }
    }
    #[test]
    fn configured_report_url_is_the_exact_official_intake_route() {
        assert_eq!(
            support_report_url().unwrap().as_str(),
            "https://support.dain.cafe/api/v1/reports"
        );
    }
}

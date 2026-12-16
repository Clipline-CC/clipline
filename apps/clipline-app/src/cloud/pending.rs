//! Follow completed transfers after the interactive readiness wait ends.
use super::*;

static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();
const FIRST_CHECK: Duration = Duration::from_secs(5);
const MAX_DELAY: Duration = Duration::from_secs(300);

pub(super) fn wake() {
    WAKE.notify_one();
}

pub(super) fn needs_check(record: &CloudUploadRecord) -> bool {
    record.remote_clip_id.as_deref().is_some_and(|id| !id.is_empty())
        && matches!(record.upload_status.as_str(), "processing" | "uploaded_processing")
        // Recheck legacy readiness errors once with typed classification.
        // New permanent errors and visibility failures don't match.
        && record.error.as_deref().is_none_or(|error| {
            error.starts_with("cloud upload completed, but cloud processing did not become ready within ")
                || error.starts_with("cloud upload completed, but checking cloud processing failed:")
        })
}

async fn check_record(
    client: &CloudClient,
    token: &str,
    record: &CloudUploadRecord,
) -> Option<CloudUploadRecord> {
    let id = record.remote_clip_id.as_deref()?;
    let clip = match bounded_cloud_get_clip(client, token, id).await {
        Ok(clip) => clip,
        Err(error) if retryable_readiness(&error) => return None,
        Err(error) => {
            let mut updated = record.clone();
            mark_readiness_error(&mut updated, error);
            return Some(updated);
        }
    };
    if clip.id != id || !matches!(clip.status.as_str(), "ready" | "failed") {
        return None;
    }
    let mut updated = record.clone();
    apply_remote_clip_to_record(&mut updated, &clip);
    Some(updated)
}

// Only a terminal response may change local state. Never resume the original
// command's visibility update, clipboard action or local cleanup.
async fn check_pending<R: Runtime>(app: &AppHandle<R>) -> bool {
    let state = app.state::<RuntimeState>();
    let cloud = state.settings().cloud;
    if !cloud.connected() || !cloud.uploads.values().any(needs_check) {
        return false;
    }
    let Ok(Ok(token)) = state.with_cloud_account(&cloud, || {
        read_credential(cloud.credential_target.as_deref().unwrap_or_default())
    }) else {
        return true;
    };
    let Ok(client) = connected_client(&cloud, &token) else {
        return true;
    };
    let mut retry = false;
    for record in cloud.uploads.values().filter(|r| needs_check(r)) {
        if UploadCommandGuard::active(&cloud, &record.path) {
            retry = true;
            continue;
        }
        if state.with_cloud_account(&cloud, || ()).is_err() {
            return true;
        }
        let Some(updated) = check_record(&client, &token, record).await else {
            retry = true;
            continue;
        };
        match persist_record_sync(&state, &cloud, record, Some(&updated)) {
            Ok(Some(current)) if current == updated => {
                let _ = app.emit(
                    "cloud-upload-settled",
                    serde_json::json!({
                        "account_key": cloud_account_key(&cloud),
                        "record": updated,
                    }),
                );
            }
            _ => retry = true, // A concurrent save may have superseded our snapshot.
        }
    }
    retry
}

pub(crate) fn spawn_pending_upload_checks<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let mut delay = FIRST_CHECK;
        loop {
            if check_pending(&app).await {
                if tokio::time::timeout(delay, WAKE.notified()).await.is_err() {
                    delay = (delay * 2).min(MAX_DELAY);
                    continue;
                }
            } else {
                WAKE.notified().await;
            }
            // Give the interactive command time to return its pending result.
            tokio::time::sleep(FIRST_CHECK).await;
            delay = FIRST_CHECK;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use httpmock::prelude::*;

    fn pending() -> CloudUploadRecord {
        let mut record = upload_record("local", "D:\\Videos\\clip.mp4", "uploaded_processing", 10);
        record.remote_clip_id = Some("remote".into());
        record
    }

    #[test]
    fn startup_resumes_interrupted_waits_and_legacy_readiness_errors_only() {
        let mut record = pending();
        record.error = Some(
            "cloud upload completed, but cloud processing did not become ready within 30 seconds"
                .into(),
        );
        assert!(needs_check(&record));
        record.error = Some("cloud upload completed, but checking cloud processing failed: HTTP client error".into());
        assert!(needs_check(&record));
        record.error = Some("visibility update failed".into());
        assert!(!needs_check(&record));
        record.error = None;
        record.upload_status = "processing".into();
        assert!(needs_check(&record));
        record.remote_clip_id = None;
        assert!(!needs_check(&record));
    }

    #[tokio::test]
    async fn processing_then_ready_only_publishes_the_verified_terminal_record() {
        let server = MockServer::start();
        let client = test_cloud_client(&server);
        let mock = |status| {
            server.mock(|when, then| {
                when.method(GET).path("/api/v1/clips/remote");
                then.status(200).json_body_obj(&clip_detail(
                    "remote",
                    "unlisted",
                    status,
                    Some("https://clips.example/c/real"),
                ));
            })
        };
        let mut processing = mock("processing");
        let record = pending();
        assert!(check_record(&client, "token", &record).await.is_none());
        processing.assert_calls(1);
        processing.delete();
        let ready = mock("ready");
        let result = check_record(&client, "token", &record).await.unwrap();
        ready.assert_calls(1);
        assert_eq!(result.upload_status, "uploaded_public");
        assert_eq!(
            result.remote_url.as_deref(),
            Some("https://clips.example/c/real")
        );
        assert_eq!(result.visibility, "unlisted");
        assert!(!needs_check(&result));
    }

    #[tokio::test]
    async fn interrupted_interactive_check_resumes_without_changing_private_visibility() {
        let server = MockServer::start();
        let client = test_cloud_client(&server);
        let mut unavailable = server.mock(|when, then| {
            when.method(GET);
            then.status(503);
        });
        let result = wait_for_ready_clip_with_policy(&client, "token", "remote", 3, Duration::ZERO).await;
        assert!(matches!(result, Ok(ReadyClipOutcome::Pending)));
        unavailable.assert_calls(1);
        unavailable.delete();
        server.mock(|when, then| {
            when.method(GET);
            then.status(200).json_body_obj(&clip_detail("remote", "private", "ready", None));
        });
        let result = check_record(&client, "token", &pending()).await.unwrap();
        assert_eq!(result.upload_status, "uploaded_private");
        assert!(result.remote_url.is_none());
    }

    #[tokio::test]
    async fn forbidden_status_does_not_retry_or_erase_the_remote_identity() {
        let server = MockServer::start();
        let client = test_cloud_client(&server);
        server.mock(|when, then| {
            when.method(GET);
            then.status(403);
        });
        assert!(wait_for_ready_clip_with_policy(&client, "token", "remote", 3, Duration::ZERO).await.is_err());
        let result = check_record(&client, "token", &pending()).await.unwrap();
        assert!(result.error.is_some() && !needs_check(&result));
        assert_eq!(result.remote_clip_id.as_deref(), Some("remote"));
    }

    #[tokio::test]
    async fn transient_errors_retry_but_remote_failure_stops() {
        let server = MockServer::start();
        let client = test_cloud_client(&server);
        let record = pending();
        let mut unavailable = server.mock(|when, then| {
            when.method(GET);
            then.status(503);
        });
        assert!(check_record(&client, "token", &record).await.is_none());
        unavailable.delete();
        server.mock(|when, then| {
            when.method(GET);
            then.status(200)
                .json_body_obj(&clip_detail("remote", "public", "failed", None));
        });
        let failed = check_record(&client, "token", &record).await.unwrap();
        assert_eq!(failed.upload_status, "failed");
        assert!(failed.error.is_some());
        assert!(!needs_check(&failed));
    }
}

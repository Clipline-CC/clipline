//! `upload_clip_to_cloud` command orchestration and post-upload bookkeeping.
use super::*;

static ACTIVE_UPLOAD_COMMANDS: Mutex<BTreeSet<(String, String)>> = Mutex::new(BTreeSet::new());

/// One command owns a clip through payload preparation, processing and cleanup.
struct UploadCommandGuard((String, String));

impl UploadCommandGuard {
    fn acquire(account: &CloudSettings, path: &Path) -> Result<Self, String> {
        let path = path.to_string_lossy();
        let key = (
            cloud_account_key(account),
            windows_clip_path_key(&path).unwrap_or_else(|| path.into_owned()),
        );
        let mut active = ACTIVE_UPLOAD_COMMANDS
            .lock()
            .map_err(|_| "upload command lock poisoned")?;
        if !active.insert(key.clone()) {
            return Err(
                "this clip is already uploading; wait for processing to finish before retrying".into(),
            );
        }
        Ok(Self(key))
    }
}

impl Drop for UploadCommandGuard {
    fn drop(&mut self) {
        ACTIVE_UPLOAD_COMMANDS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.0);
    }
}

#[tauri::command]
pub async fn upload_clip_to_cloud<R: Runtime>(
    app: AppHandle<R>,
    state: tauri::State<'_, RuntimeState>,
    request: UploadClipCommandRequest,
) -> Result<CloudUploadResult, String> {
    let lookup_app = app.clone();
    let requested_path = request.path.clone();
    let expected_account = request.expected_account.clone();
    let (target, media_root, cloud, command, meta, markers) =
        tauri::async_runtime::spawn_blocking(move || {
            let state = lookup_app.state::<RuntimeState>();
            let storage = lookup_app.state::<StorageSettings>();
            let media_root = storage.media_dir();
            let target = validate_clip_path(&media_root, &requested_path)?;
            let cloud = state.settings().cloud;
            let command = UploadCommandGuard::acquire(&cloud, &target)?;
            // An earlier command may have finished between the snapshot and acquisition.
            let cloud = state.with_cloud_account(&cloud, || state.settings().cloud)?;
            if !expected_account.matches(&cloud) {
                return Err(
                    "the Cloud account changed after this upload was confirmed; the clip was not uploaded"
                        .into(),
                );
            }
            let meta =
                std::fs::metadata(&target).map_err(|e| format!("read clip metadata: {e}"))?;
            if meta.len() == 0 {
                return Err("clip file is empty".into());
            }
            let markers = crate::util::read_markers_or_audio_fallback(&target);
            Ok::<_, String>((target, media_root, cloud, command, meta, markers))
        })
        .await
        .map_err(|error| format!("prepare cloud upload task: {error}"))??;
    let payload = upload_payload_for_audio_selection_from_path(
        &target,
        markers.as_ref(),
        upload_audio_track_ids(request.audio_track_ids.as_deref(), markers.as_ref()),
    )
    .await?;
    let id_path = target.clone();
    let (prepared, meta, local_clip_id) = tauri::async_runtime::spawn_blocking(move || {
        let source = crate::cloud_upload::PreparedUploadSource::acquire(payload.path())
            .map_err(cloud_error)?;
        let local_clip_id = local_clip_id(&id_path, &meta, &source.checksum)?;
        // Release the transport lease before dropping a possibly temporary payload.
        Ok::<_, String>(((source, payload), meta, local_clip_id))
    })
    .await
    .map_err(|error| format!("hash upload source task: {error}"))??;
    let mut payload = prepared.1;
    let source = prepared.0;
    let payload_size = source.size;
    if let Some(record) = existing_uploaded_record(&cloud, Some(&local_clip_id), &request.path) {
        return Ok(CloudUploadResult {
            record,
            clip: None,
            local_deleted: false,
        });
    }
    let token_target = cloud
        .credential_target
        .clone()
        .ok_or_else(|| "connect to Clipline Cloud first".to_string())?;
    let token = read_credential(&token_target)?;
    let client = connected_client(&cloud, &token)?;
    let visibility = request
        .visibility
        .as_deref()
        .map(normalize_cloud_visibility)
        .unwrap_or_else(|| cloud.default_visibility.clone());
    let description = normalize_upload_description(request.description.as_deref());
    let mut record = CloudUploadRecord {
        local_clip_id: local_clip_id.clone(),
        // Store the path exactly as `list_clips` emits it (non-canonical), so the
        // UI can pair this record to its clip row by string equality. `target` is
        // the canonicalized form (`\\?\D:\…` on Windows) and is used only for I/O.
        path: request.path.clone(),
        remote_clip_id: None,
        remote_url: None,
        visibility: visibility.clone(),
        upload_status: existing_retry_status(&cloud, &local_clip_id, &request.path),
        error: None,
        updated_at_unix: unix_now(),
    };
    persist_record(&state, &cloud, &record)?;
    emit_upload_progress(&app, &cloud, &record, 0, payload_size, None);

    let upload_request = create_upload_request(UploadRequestInput {
        path: &target,
        meta: &meta,
        file_size_bytes: payload_size,
        duration_ms: clip_duration_ms_file(payload.path(), markers.as_ref()),
        checksum: &source.checksum,
        visibility: &visibility,
        markers: markers.as_ref(),
        client_clip_id: &local_clip_id,
        title: request.title.as_deref(),
    })?;
    let progress_path = request.path.clone();
    let upload_result = crate::cloud_upload::upload_prepared_mp4_file_with_progress(
        &client,
        &token,
        &upload_request,
        description.as_deref(),
        source,
        |progress| {
            let status = if progress.status == "completed" {
                "processing"
            } else {
                "uploading"
            };
            let event = CloudUploadProgressEvent {
                account_key: cloud_account_key(&cloud),
                local_clip_id: local_clip_id.clone(),
                path: progress_path.clone(),
                upload_status: status.to_string(),
                received_size_bytes: progress.received_size_bytes,
                file_size_bytes: progress.file_size_bytes,
                remote_clip_id: Some(progress.clip_id.clone()),
                remote_url: None,
                error: None,
            };
            let _ = app.emit(CLOUD_UPLOAD_PROGRESS_EVENT, event);
        },
    )
    .await;

    let progress = match upload_result {
        Ok(progress) => progress,
        Err(error) => {
            record.upload_status = "failed".to_string();
            record.error = Some(cloud_error(error));
            record.updated_at_unix = unix_now();
            persist_record(&state, &cloud, &record)?;
            emit_upload_progress(&app, &cloud, &record, 0, payload_size, record.error.clone());
            return Ok(CloudUploadResult {
                record,
                clip: None,
                local_deleted: false,
            });
        }
    };

    record.remote_clip_id = Some(progress.clip_id.clone());
    record.remote_url = None;
    record.upload_status = "processing".to_string();
    record.error = None;
    record.updated_at_unix = unix_now();
    persist_record(&state, &cloud, &record)?;
    emit_upload_progress(
        &app,
        &cloud,
        &record,
        progress.received_size_bytes,
        progress.file_size_bytes,
        None,
    );

    let clip = match wait_for_ready_clip(&client, &token, &progress.clip_id).await {
        Ok(ReadyClipOutcome::Ready(clip)) => clip,
        Ok(ReadyClipOutcome::Failed(clip)) => {
            apply_remote_clip_to_record(&mut record, &clip);
            record.upload_status = "failed".to_string();
            record.error = Some(
                "cloud upload completed, but cloud media processing failed; the local clip was preserved"
                    .to_string(),
            );
            record.updated_at_unix = unix_now();
            persist_post_upload_record(&app, &state, &cloud, &record, progress.file_size_bytes)?;
            return Ok(CloudUploadResult {
                record,
                clip: None,
                local_deleted: false,
            });
        }
        Ok(ReadyClipOutcome::TimedOut) => {
            mark_ready_timeout(&mut record);
            persist_post_upload_record(&app, &state, &cloud, &record, progress.file_size_bytes)?;
            return Ok(CloudUploadResult {
                record,
                clip: None,
                local_deleted: false,
            });
        }
        Err(error) => {
            mark_post_upload_problem(
                &mut record,
                format!(
                    "cloud upload completed, but checking cloud processing failed: {}; the local clip was preserved",
                    cloud_error(error)
                ),
            );
            persist_post_upload_record(&app, &state, &cloud, &record, progress.file_size_bytes)?;
            return Ok(CloudUploadResult {
                record,
                clip: None,
                local_deleted: false,
            });
        }
    };

    let clip = if visibility == "private" {
        clip
    } else {
        match update_cloud_clip_visibility(&client, &token, &clip.id, &visibility).await {
            Ok(updated) if updated.status == "ready" => updated,
            Ok(updated) => {
                apply_remote_clip_to_record(&mut record, &updated);
                mark_post_upload_problem(
                    &mut record,
                    format!(
                        "cloud upload completed, but visibility update returned status {:?}; the local clip was preserved",
                        updated.status
                    ),
                );
                persist_post_upload_record(
                    &app,
                    &state,
                    &cloud,
                    &record,
                    progress.file_size_bytes,
                )?;
                return Ok(CloudUploadResult {
                    record,
                    clip: None,
                    local_deleted: false,
                });
            }
            Err(error) => {
                mark_post_upload_problem(
                    &mut record,
                    format!(
                        "cloud upload completed, but updating visibility failed: {}; the local clip was preserved",
                        cloud_error(error)
                    ),
                );
                persist_post_upload_record(
                    &app,
                    &state,
                    &cloud,
                    &record,
                    progress.file_size_bytes,
                )?;
                return Ok(CloudUploadResult {
                    record,
                    clip: None,
                    local_deleted: false,
                });
            }
        }
    };

    apply_remote_clip_to_record(&mut record, &clip);
    persist_post_upload_record(&app, &state, &cloud, &record, progress.file_size_bytes)?;

    if cloud.delete_local_after_upload {
        if let Err(error) = verify_ready_cloud_media(&cloud, &token, &clip.id).await {
            mark_post_upload_problem(
                &mut record,
                format!(
                    "cloud reported the upload ready, but its media could not be verified: {error}; the local clip was preserved"
                ),
            );
            persist_post_upload_record(&app, &state, &cloud, &record, progress.file_size_bytes)?;
            return Ok(CloudUploadResult {
                record,
                clip: Some(clip),
                local_deleted: false,
            });
        }
        let cleanup_app = app.clone();
        let cleanup_cloud = cloud.clone();
        let (cleanup_result, local_deleted) = tauri::async_runtime::spawn_blocking(move || {
            let _command = command;
            let state = cleanup_app.state::<RuntimeState>();
            let cleanup_result = state.with_cloud_account(&cleanup_cloud, || {
                delete_uploaded_local_files(&target, &media_root, payload.take_source_lease())
            })?;
            let local_deleted = cleanup_result.is_ok() || matches!(target.try_exists(), Ok(false));
            Ok::<_, String>((cleanup_result, local_deleted))
        })
        .await
        .map_err(|error| format!("cloud upload cleanup task: {error}"))??;
        if let Err(error) = cleanup_result {
            record.error = Some(format!(
                "cloud upload is ready, but local cleanup failed: {error}"
            ));
            record.updated_at_unix = unix_now();
            persist_post_upload_record(&app, &state, &cloud, &record, progress.file_size_bytes)?;
        }
        return Ok(CloudUploadResult {
            record,
            clip: Some(clip),
            local_deleted,
        });
    }

    Ok(CloudUploadResult {
        record,
        clip: Some(clip),
        local_deleted: false,
    })
}

pub(crate) fn mark_ready_timeout(record: &mut CloudUploadRecord) {
    record.upload_status = "uploaded_processing".to_string();
    record.error = Some(format!(
        "cloud upload completed, but cloud processing did not become ready within {} seconds; the local clip was preserved and a public share link will remain unavailable until a later status refresh",
        READY_POLL_ATTEMPTS as u64 * READY_POLL_DELAY.as_secs()
    ));
    record.updated_at_unix = unix_now();
}

pub(crate) fn mark_post_upload_problem(record: &mut CloudUploadRecord, message: String) {
    if record.upload_status != "failed" {
        record.upload_status = "uploaded_processing".to_string();
    }
    record.error = Some(message);
    record.updated_at_unix = unix_now();
}

pub(crate) fn persist_post_upload_record<R: Runtime>(
    app: &AppHandle<R>,
    state: &RuntimeState,
    account: &CloudSettings,
    record: &CloudUploadRecord,
    file_size_bytes: u64,
) -> Result<(), String> {
    persist_record(state, account, record)?;
    emit_upload_progress(
        app,
        account,
        record,
        file_size_bytes,
        file_size_bytes,
        record.error.clone(),
    );
    Ok(())
}

pub(crate) fn emit_upload_progress<R: Runtime>(
    app: &AppHandle<R>,
    account: &CloudSettings,
    record: &CloudUploadRecord,
    received_size_bytes: u64,
    file_size_bytes: u64,
    error: Option<String>,
) {
    let _ = app.emit(
        CLOUD_UPLOAD_PROGRESS_EVENT,
        CloudUploadProgressEvent {
            account_key: cloud_account_key(account),
            local_clip_id: record.local_clip_id.clone(),
            path: record.path.clone(),
            upload_status: record.upload_status.clone(),
            received_size_bytes,
            file_size_bytes,
            remote_clip_id: record.remote_clip_id.clone(),
            remote_url: record.remote_url.clone(),
            error,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;

    #[test]
    fn overlapping_upload_commands_cannot_replace_an_active_attempt() {
        let dir = TestDir::new("clipline-cloud", "command-owner");
        let path = dir.path().join("clip.mp4");
        let account = CloudSettings::default();
        let first = UploadCommandGuard::acquire(&account, &path).unwrap();
        assert!(UploadCommandGuard::acquire(&account, &path).is_err());
        let alias = PathBuf::from(path.to_string_lossy().to_ascii_uppercase());
        assert!(UploadCommandGuard::acquire(&account, &alias).is_err());
        let mut other_account = account.clone();
        other_account.connected_user_id = Some("another-user".into());
        let other = UploadCommandGuard::acquire(&other_account, &path).unwrap();
        drop(first); // Success, failure and cancellation all release ownership.
        let retry = UploadCommandGuard::acquire(&account, &path).unwrap();
        assert!(UploadCommandGuard::acquire(&account, &path).is_err());
        drop(retry);
        drop(other);
    }

    #[test]
    fn upload_metadata_uses_clip_title_and_kind_sidecar() {
        let dir = TestDir::new("clipline-cloud", "clip-metadata-upload");
        let clip = dir.path().join("Ranked win.mp4");
        std::fs::write(&clip, b"mp4").unwrap();
        std::fs::write(
            clip.with_extension("clipline.json"),
            r#"{"title":"Ranked win vs Lux","kind":"session"}"#,
        )
        .unwrap();

        assert_eq!(upload_title(None, &clip), "Ranked win vs Lux");
        assert_eq!(source_type(&clip), "session");

        std::fs::write(
            clip.with_extension("clipline.json"),
            r#"{"title":"Highlights compilation","kind":"compilation"}"#,
        )
        .unwrap();
        assert_eq!(upload_title(None, &clip), "Highlights compilation");
        assert_eq!(source_type(&clip), "compilation");
    }

    #[test]
    fn owned_upload_payload_is_removed_but_original_is_preserved() {
        let dir = TestDir::new("clipline-cloud", "upload-payload-ownership");
        let original = dir.path().join("original.mp4");
        let temporary = dir.path().join("temporary.mp4");
        std::fs::write(&original, b"original").unwrap();
        std::fs::write(&temporary, b"temporary").unwrap();

        drop(UploadPayload::original(&original));
        drop(UploadPayload::owned(temporary.clone()));

        assert!(original.exists());
        assert!(!temporary.exists());
    }

    #[tokio::test]
    async fn selected_audio_upload_uses_and_cleans_file_backed_payload() {
        let dir = TestDir::new("clipline-cloud", "selected-upload-payload");
        let source = dir.path().join("source.mp4");
        std::fs::write(&source, two_audio_mp4()).unwrap();
        let markers = audio_markers();
        let selected = vec!["microphone".to_string()];

        let payload =
            upload_payload_for_audio_selection_from_path(&source, Some(&markers), Some(&selected))
                .await
                .unwrap();
        let payload_path = payload.path().to_path_buf();
        let payload_bytes = std::fs::read(&payload_path).unwrap();

        assert_ne!(payload_path, source);
        assert_ne!(
            payload_path.parent(),
            source.parent(),
            "upload payloads must not keep a source session folder alive"
        );
        assert!(payload_bytes.windows(6).any(|window| window == b"V00000"));
        assert!(!payload_bytes.windows(6).any(|window| window == b"A00000"));
        assert!(payload_bytes.windows(6).any(|window| window == b"B00000"));
        drop(payload);
        assert!(!payload_path.exists());
        assert!(source.exists());
    }

    #[tokio::test]
    async fn upload_payload_protects_original_during_transport_and_processing() {
        for selected in [None, Some(vec!["microphone".to_string()])] {
            let dir = TestDir::new("clipline-cloud", "upload-original-quota");
            let source = dir.path().join("source.mp4");
            std::fs::write(&source, two_audio_mp4()).unwrap();
            clipline_storage::ensure_clip_owned(&source).unwrap();
            let markers = audio_markers();
            let payload = upload_payload_for_audio_selection_from_path(
                &source,
                Some(&markers),
                selected.as_deref(),
            )
            .await
            .unwrap();
            let transport =
                crate::cloud_upload::UploadSourceLease::acquire(payload.path()).unwrap();
            assert_eq!(
                crate::gc::enforce_quota_with_clip_policy(dir.path(), Some(0), None)
                    .unwrap()
                    .deleted_clips,
                0
            );
            drop(transport);
            assert_eq!(
                crate::gc::enforce_quota_with_clip_policy(dir.path(), Some(0), None)
                    .unwrap()
                    .deleted_clips,
                0
            );
            assert!(
                source.exists(),
                "the original must survive remote processing"
            );
            drop(payload);
            assert_eq!(
                crate::gc::enforce_quota_with_clip_policy(dir.path(), Some(0), None)
                    .unwrap()
                    .deleted_clips,
                1
            );
        }
    }

    #[test]
    fn abandoned_upload_payload_prune_is_scoped_and_age_gated() {
        let dir = TestDir::new("clipline-cloud", "upload-payload-prune");
        let abandoned = dir.path().join("clipline-upload-1-1.mp4.tmp");
        let active = dir.path().join("clipline-upload-1-2.mp4.tmp");
        let unrelated = dir.path().join("editor.tmp");
        for path in [&abandoned, &active, &unrelated] {
            std::fs::write(path, b"temp").unwrap();
        }
        std::fs::File::options()
            .write(true)
            .open(&abandoned)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();

        prune_abandoned_upload_payloads(dir.path());

        assert!(!abandoned.exists());
        assert!(active.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn ready_timeout_keeps_remote_identity_without_fabricating_share_url() {
        let mut record = upload_record("local", "D:\\Videos\\clip.mp4", "processing", 10);
        record.remote_clip_id = Some("remote-1".into());

        mark_ready_timeout(&mut record);

        assert_eq!(record.upload_status, "uploaded_processing");
        assert_eq!(record.remote_clip_id.as_deref(), Some("remote-1"));
        assert_eq!(record.remote_url, None);
        assert!(
            record
                .error
                .as_deref()
                .is_some_and(|error| error.contains("processing") && !error.contains("retry the upload")),
            "timeout should explain that cloud processing is still pending without forcing a reupload"
        );
    }

    #[test]
    fn post_upload_problem_keeps_remote_identity_for_reconciliation() {
        let mut record = upload_record("local", "D:\\Videos\\clip.mp4", "processing", 10);
        record.remote_clip_id = Some("remote-1".into());
        record.remote_url = Some("https://clips.example.com/c/c_existing".into());

        mark_post_upload_problem(&mut record, "visibility update failed".into());

        assert_eq!(record.upload_status, "uploaded_processing");
        assert_eq!(record.remote_clip_id.as_deref(), Some("remote-1"));
        assert_eq!(
            record.remote_url.as_deref(),
            Some("https://clips.example.com/c/c_existing")
        );
        assert_eq!(record.error.as_deref(), Some("visibility update failed"));
    }
}

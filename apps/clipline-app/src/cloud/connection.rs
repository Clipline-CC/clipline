//! Cloud connection state, credentials, and bounded API request helpers.
use super::*;

static CLOUD_CONNECTION_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn cloud_account_key(cloud: &CloudSettings) -> String {
    format!(
        "{}|{}|{}",
        cloud.host_url,
        cloud.connected_user_id.as_deref().unwrap_or_default(),
        cloud.credential_target.as_deref().unwrap_or_default()
    )
}

#[tauri::command]
pub async fn cloud_status<R: Runtime>(app: AppHandle<R>) -> Result<CloudConnectionStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _connection = CLOUD_CONNECTION_LOCK
            .lock()
            .map_err(|_| "cloud connection lock poisoned")?;
        let state = app.state::<RuntimeState>();
        if let Err(error) = reconcile_cloud_credential_cleanup(&state) {
            tracing::warn!(event = "cloud_pending_credential_reconcile_failed", error = %error);
        }
        Ok(connection_status(&state.settings().cloud))
    })
    .await
    .map_err(|error| format!("cloud status task: {error}"))?
}

fn connect_visibility(value: Option<&str>) -> String {
    value
        .map(normalize_cloud_visibility)
        .unwrap_or_else(|| CloudSettings::default().default_visibility)
}

#[tauri::command]
pub async fn cloud_connect<R: Runtime>(
    app: AppHandle<R>,
    request: CloudConnectRequest,
) -> Result<CloudConnectionStatus, String> {
    let visibility = connect_visibility(request.default_visibility.as_deref());
    let device_name = request
        .device_name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_DEVICE_NAME)
        .to_string();

    let base_url = clipline_cloud_api::validate_cloud_host(
        request.host_url.trim(),
        request.plain_http_confirmed,
    )
    .map_err(cloud_error)?;
    let discovery: DiscoveryResponse = bounded_cloud_json(
        cloud_request(
            &base_url,
            None,
            reqwest::Method::GET,
            ".well-known/clipline-cloud",
        )?,
        "discover Clipline Cloud",
    )
    .await
    .map_err(cloud_error)?;
    clipline_cloud_api::ensure_compatible_discovery(&discovery).map_err(cloud_error)?;
    let device_token: CreateDeviceTokenResponse = bounded_cloud_json(
        cloud_request(
            &base_url,
            None,
            reqwest::Method::POST,
            "api/v1/auth/device-token",
        )?
        .json(&CreateDeviceTokenRequest {
            username: request.username.trim().to_string(),
            password: request.password,
            name: device_name,
        }),
        "create cloud device token",
    )
    .await
    .map_err(cloud_error)?;
    let me: MeResponse = bounded_cloud_json(
        cloud_request(
            &base_url,
            Some(&device_token.token),
            reqwest::Method::GET,
            "api/v1/auth/me",
        )?,
        "load connected cloud identity",
    )
    .await
    .map_err(cloud_error)?;

    let host_url = base_url.as_str().trim_end_matches('/').to_string();
    let public_url = discovery
        .public_url
        .trim()
        .trim_end_matches('/')
        .to_string();
    tauri::async_runtime::spawn_blocking(move || {
        let _connection = CLOUD_CONNECTION_LOCK
            .lock()
            .map_err(|_| "cloud connection lock poisoned")?;
        let state = app.state::<RuntimeState>();
        let target = credential_target(&host_url, &me.user.id);
        let previous_target_secret = read_credential(&target).ok();
        let settings = crate::credential_transaction::write_then_persist(
            &target,
            &me.user.username,
            &device_token.token,
            previous_target_secret.as_deref(),
            write_credential,
            delete_credential_if_present,
            || {
                state.update_cloud(|cloud| {
                    select_account(cloud, &host_url, &me.user.id);
                    cloud.public_url = Some(public_url.clone());
                    cloud.connected_username = Some(me.user.username.clone());
                    cloud.connected_display_name = me
                        .user
                        .display_name
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string);
                    if let Some(old) = cloud.credential_target.replace(target.clone()) {
                        if old != target {
                            cloud.credential_cleanup_targets.push(old);
                        }
                    }
                    cloud.credential_cleanup_targets.retain(|old| old != &target);
                    cloud.default_visibility = visibility.clone();
                })
            },
        )?;
        if let Err(error) = reconcile_cloud_credential_cleanup(&state) {
            tracing::warn!(event = "cloud_old_credential_reconcile_failed", error = %error);
        }

        pending::wake();
        Ok(connection_status(&settings.cloud))
    })
    .await
    .map_err(|error| format!("cloud connection task: {error}"))?
}

#[tauri::command]
pub async fn cloud_disconnect<R: Runtime>(
    app: AppHandle<R>,
) -> Result<CloudConnectionStatus, String> {
    tauri::async_runtime::spawn_blocking(move || {
        cloud_disconnect_blocking(&app.state::<RuntimeState>())
    })
    .await
    .map_err(|error| format!("cloud disconnect task: {error}"))?
}

fn upload_owner(host: &str, user: &str) -> String {
    sha256_hex(format!("{host}\0{user}").as_bytes())
}

fn select_account(cloud: &mut CloudSettings, host: &str, user: &str) {
    let previous = cloud.disconnected_upload_owner.take();
    let same_account = match &cloud.connected_user_id {
        Some(id) => cloud.host_url == host && id == user,
        None => previous.is_some_and(|owner| owner == upload_owner(host, user)),
    };
    if !same_account {
        cloud.uploads.clear();
    } else if cloud.connected_user_id.is_none() {
        // A transfer that finished while signed out couldn't persist its remote ID.
        // It may be on the server already, so only offer a manual retry.
        for record in cloud.uploads.values_mut() {
            if record.remote_clip_id.is_none()
                && matches!(record.upload_status.as_str(), "queued" | "retrying" | "uploading")
            {
                record.upload_status = "failed".into();
                record.error = Some(
                    "Sign-out interrupted upload tracking. Check Cloud for this clip before retrying."
                        .into(),
                );
            }
        }
    }
    cloud.host_url = host.into();
    cloud.connected_user_id = Some(user.into());
}

fn disconnect_account(cloud: &mut CloudSettings) {
    if let Some(id) = cloud.connected_user_id.take() {
        cloud.disconnected_upload_owner = (!cloud.uploads.is_empty())
            .then(|| upload_owner(&cloud.host_url, &id));
    }
    cloud.connected_username = None;
    cloud.connected_display_name = None;
    if let Some(target) = cloud.credential_target.clone() {
        cloud.credential_cleanup_targets.push(target);
    }
}

fn cloud_disconnect_blocking(state: &RuntimeState) -> Result<CloudConnectionStatus, String> {
    let _connection = CLOUD_CONNECTION_LOCK
        .lock()
        .map_err(|_| "cloud connection lock poisoned")?;
    let settings = state.update_cloud(disconnect_account)?;
    if let Err(error) = reconcile_cloud_credential_cleanup(state) {
        tracing::warn!(event = "cloud_disconnected_credential_reconcile_failed", error = %error);
    }
    Ok(connection_status(&settings.cloud))
}

pub(crate) fn reconcile_cloud_credential_cleanup(state: &RuntimeState) -> Result<(), String> {
    let targets = state.settings().cloud.credential_cleanup_targets;
    if targets.is_empty() {
        return Ok(());
    }
    let report =
        crate::credential_transaction::cleanup_targets(targets, delete_credential_if_present);
    let deleted = report.deleted;
    if !deleted.is_empty() {
        state.update_cloud(|cloud| {
            cloud
                .credential_cleanup_targets
                .retain(|target| !deleted.contains(target));
            if cloud.connected_user_id.is_none()
                && cloud
                    .credential_target
                    .as_ref()
                    .is_some_and(|target| deleted.contains(target))
            {
                cloud.credential_target = None;
            }
        })?;
    }
    if report.failures.is_empty() {
        Ok(())
    } else {
        Err(report.failures.join(", "))
    }
}

pub(crate) fn connection_status(cloud: &CloudSettings) -> CloudConnectionStatus {
    let token_present = cloud
        .credential_target
        .as_deref()
        .is_some_and(|target| read_credential(target).is_ok());
    CloudConnectionStatus {
        connected: cloud.connected() && token_present,
        token_present,
        host_url: cloud.host_url.clone(),
        public_url: cloud.public_url.clone(),
        username: cloud.connected_username.clone(),
        display_name: cloud.connected_display_name.clone(),
        user_id: cloud.connected_user_id.clone(),
        default_visibility: cloud.default_visibility.clone(),
        delete_local_after_upload: cloud.delete_local_after_upload,
        auto_upload_rules: cloud.auto_upload_rules,
    }
}

pub(crate) fn connected_client(cloud: &CloudSettings, token: &str) -> Result<CloudClient, String> {
    if !cloud.connected() {
        return Err("connect to Clipline Cloud first".into());
    }
    let base_url =
        clipline_cloud_api::validate_cloud_host(&cloud.host_url, true).map_err(cloud_error)?;
    Ok(CloudClient::with_device_token(base_url, token))
}

pub(crate) fn cloud_request(
    base_url: &reqwest::Url,
    token: Option<&str>,
    method: reqwest::Method,
    path: &str,
) -> Result<reqwest::RequestBuilder, String> {
    let url = base_url
        .join(path.trim_start_matches('/'))
        .map_err(|error| format!("build cloud request URL: {error}"))?;
    let request = crate::bounded_http::control_client()?.request(method, url);
    Ok(match token {
        Some(token) => request.bearer_auth(token),
        None => request,
    })
}

pub(crate) fn cloud_clip_request(
    base_url: &reqwest::Url,
    token: &str,
    method: reqwest::Method,
    clip_id: &str,
    suffix: Option<&str>,
) -> Result<reqwest::RequestBuilder, String> {
    let mut url = base_url
        .join("api/v1/clips/")
        .map_err(|error| format!("build cloud clip URL: {error}"))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| "build cloud clip URL path".to_string())?;
        segments.pop_if_empty().push(clip_id);
        if let Some(suffix) = suffix {
            segments.push(suffix);
        }
    }
    Ok(crate::bounded_http::control_client()?
        .request(method, url)
        .bearer_auth(token))
}

pub(crate) async fn bounded_cloud_json<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    context: &str,
) -> Result<T, CloudApiError> {
    let response = request.send().await?;
    let status = response.status();
    if !status.is_success() {
        let message = crate::bounded_http::response_error_message(response, status, context).await;
        return Err(CloudApiError::Api { status, message });
    }
    crate::bounded_http::response_json_limited(
        response,
        crate::bounded_http::CONTROL_JSON_MAX_BYTES,
        context,
    )
    .await
    .map_err(|message| CloudApiError::Api { status, message })
}

pub(crate) async fn bounded_cloud_get_clip(
    client: &CloudClient,
    token: &str,
    clip_id: &str,
) -> Result<ClipDetailResponse, CloudApiError> {
    let request = cloud_clip_request(
        client.base_url(),
        token,
        reqwest::Method::GET,
        clip_id,
        None,
    )
    .map_err(CloudApiError::InvalidUpload)?;
    bounded_cloud_json(request, "get cloud clip").await
}

pub(crate) async fn update_cloud_clip_visibility(
    client: &CloudClient,
    token: &str,
    clip_id: &str,
    visibility: &str,
) -> Result<ClipDetailResponse, CloudApiError> {
    let request = cloud_clip_request(
        client.base_url(),
        token,
        reqwest::Method::POST,
        clip_id,
        Some("visibility"),
    )
    .map_err(CloudApiError::InvalidUpload)?
    .json(&UpdateVisibilityRequest {
        visibility: visibility.to_string(),
    });
    let updated: ClipDetailResponse =
        bounded_cloud_json(request, "update cloud clip visibility").await?;
    match bounded_cloud_get_clip(client, token, clip_id).await {
        Ok(refreshed) => Ok(refreshed),
        Err(error) => {
            tracing::warn!(
                event = "cloud_visibility_refresh_failed",
                clip_id,
                error = %error,
                "visibility changed, but refreshing the canonical public URL failed"
            );
            if updated.visibility != "private" && updated.public_url.is_none() {
                Err(CloudApiError::InvalidUpload(format!(
                    "visibility changed, but refreshing the canonical public URL failed: {error}"
                )))
            } else {
                Ok(updated)
            }
        }
    }
}

pub(crate) fn credential_target(host_url: &str, user_id: &str) -> String {
    format!("Clipline Cloud:{host_url}:{user_id}")
}

pub(crate) fn write_credential(target: &str, username: &str, token: &str) -> Result<(), String> {
    CLOUD_CREDENTIALS.write(target, username, token)
}

pub(crate) fn read_credential(target: &str) -> Result<String, String> {
    CLOUD_CREDENTIALS.read(target)
}

pub(crate) fn delete_credential_if_present(target: &str) -> Result<(), String> {
    CLOUD_CREDENTIALS.delete_if_present(target)
}

pub(crate) fn cloud_error(error: CloudApiError) -> String {
    error.to_string()
}

pub(crate) fn cloud_error_is_not_found(error: &CloudApiError) -> bool {
    matches!(error, CloudApiError::Api { status, .. } if status.as_u16() == 404)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_keeps_uploads_only_for_their_verified_owner() {
        let mut cloud = CloudSettings {
            host_url: "https://one.example".into(),
            connected_user_id: Some("user".into()),
            ..CloudSettings::default()
        };
        let mut record = upload_record("local", "one.mp4", "uploaded_processing", 10);
        record.remote_clip_id = Some("remote".into());
        replace_upload_record(&mut cloud, record);
        disconnect_account(&mut cloud);
        disconnect_account(&mut cloud);
        let saved = serde_json::to_string(&cloud).unwrap();
        for (host, id, keep) in [
            ("https://one.example", "user", true),
            ("https://two.example", "user", false),
            ("https://one.example", "other", false),
        ] {
            let mut loaded: CloudSettings = serde_json::from_str(&saved).unwrap();
            assert!(!loaded.connected());
            select_account(&mut loaded, host, id);
            assert_eq!(loaded.uploads.values().any(pending::needs_check), keep);
        }
    }

    #[test]
    fn reconnect_allows_retry_when_sign_out_interrupted_upload_tracking() {
        for status in ["queued", "retrying", "uploading"] {
            let mut cloud = CloudSettings::default();
            select_account(&mut cloud, "https://one.example", "user");
            replace_upload_record(&mut cloud, upload_record("local", "one.mp4", status, 10));
            disconnect_account(&mut cloud);
            select_account(&mut cloud, "https://one.example", "user");
            let record = &cloud.uploads["local"];
            assert_eq!(record.upload_status, "failed");
            assert!(record.error.as_deref().unwrap().contains("Check Cloud"));
            assert!(!pending::needs_check(record));
        }
    }

    #[test]
    fn legacy_signed_out_records_have_no_verified_owner() {
        let mut cloud = CloudSettings { host_url: "https://one.example".into(), ..Default::default() };
        replace_upload_record(&mut cloud, upload_record("local", "one.mp4", "uploaded_processing", 10));
        select_account(&mut cloud, "https://one.example", "user");
        assert!(cloud.uploads.is_empty());
    }

    #[test]
    fn cloud_connect_uses_the_settings_default_only_when_visibility_is_omitted() {
        assert_eq!(
            connect_visibility(None),
            CloudSettings::default().default_visibility
        );
        assert_eq!(connect_visibility(Some("private")), "private");
        assert_eq!(connect_visibility(Some("public")), "public");
    }

    #[test]
    fn credential_target_includes_server_and_user() {
        assert_eq!(
            credential_target("https://clips.example.com", "user_1"),
            "Clipline Cloud:https://clips.example.com:user_1"
        );
    }

    #[test]
    fn cloud_connection_status_includes_display_name() {
        let cloud = CloudSettings {
            connected_display_name: Some("Dain".into()),
            connected_username: Some("dain98".into()),
            ..CloudSettings::default()
        };

        let status = connection_status(&cloud);

        assert_eq!(status.display_name.as_deref(), Some("Dain"));
        assert_eq!(status.username.as_deref(), Some("dain98"));
    }
}

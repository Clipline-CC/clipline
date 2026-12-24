//! Cloud clip asset download, cache-backed open, and asset URLs.
use super::*;
use std::io::Write;

#[crate::ipc::command]
pub async fn cloud_clip_thumbnail(
    app: AppHandle,
    request: CloudClipAssetRequest,
) -> Result<Option<String>, String> {
    let app_for_context = app.clone();
    let (cloud, token) = crate::ipc::async_runtime::spawn_blocking(move || {
        cloud_asset_context(&app_for_context.state::<RuntimeState>())
    })
    .await
    .map_err(|error| format!("cloud asset account task: {error}"))??;
    let Some(path) = download_cloud_asset_to_cache(
        &cloud,
        &token,
        CloudAssetDownload {
            remote_clip_id: &request.remote_clip_id,
            asset: "thumbnail",
            extension: "jpg",
            version: request.updated_at_unix,
            expected_size_bytes: None,
            max_size_bytes: CLOUD_THUMBNAIL_MAX_BYTES,
            missing_ok: true,
        },
    )
    .await?
    else {
        return Ok(None);
    };
    crate::ipc::async_runtime::spawn_blocking(move || {
        allow_cloud_cache_asset(&app, &path)?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(|error| format!("cloud thumbnail scope task: {error}"))?
}

#[crate::ipc::command]
pub async fn cache_cloud_clip_media(
    app: AppHandle,
    request: CloudClipAssetRequest,
) -> Result<CachedCloudClip, String> {
    let app_for_context = app.clone();
    let (cloud, token) = crate::ipc::async_runtime::spawn_blocking(move || {
        cloud_asset_context(&app_for_context.state::<RuntimeState>())
    })
    .await
    .map_err(|error| format!("cloud asset account task: {error}"))??;
    let path = download_cloud_asset_to_cache(
        &cloud,
        &token,
        CloudAssetDownload {
            remote_clip_id: &request.remote_clip_id,
            asset: "media",
            extension: "mp4",
            version: request.updated_at_unix,
            expected_size_bytes: request.file_size_bytes,
            max_size_bytes: cloud_media_cache_max_bytes(request.file_size_bytes),
            missing_ok: false,
        },
    )
    .await?
    .ok_or_else(|| "cloud clip media is not available".to_string())?;
    crate::ipc::async_runtime::spawn_blocking(move || {
        allow_cloud_cache_asset(&app, &path)?;
        cached_cloud_clip_from_path(&path, &request)
    })
    .await
    .map_err(|error| format!("cloud media scope task: {error}"))?
}

#[crate::ipc::command]
pub fn open_cloud_clip(
    state: crate::ipc::State<RuntimeState>,
    remote_clip_id: String,
) -> Result<(), String> {
    let cloud = state.settings().cloud;
    let url = cloud_owner_clip_page_url(&cloud, &remote_clip_id)?;
    open_cloud_url(url.as_str(), "cloud clip page")
}

pub(crate) fn open_cloud_url(url: &str, context: &str) -> Result<(), String> {
    crate::windows::open_with_shell(std::ffi::OsStr::new(url), context)
}

pub(crate) fn cloud_asset_context(
    state: &crate::ipc::State<'_, RuntimeState>,
) -> Result<(CloudSettings, String), String> {
    let cloud = state.settings().cloud;
    let token_target = cloud
        .credential_target
        .as_deref()
        .ok_or_else(|| "Clipline Cloud is not connected".to_string())?;
    let token = read_credential(token_target)?;
    Ok((cloud, token))
}

pub(crate) async fn download_cloud_asset_to_cache(
    cloud: &CloudSettings,
    token: &str,
    request: CloudAssetDownload<'_>,
) -> Result<Option<PathBuf>, String> {
    let target = cloud_clip_cache_path(
        cloud,
        request.remote_clip_id,
        request.asset,
        request.extension,
        request.version,
    )?;
    let url = cloud_clip_asset_url(cloud, request.remote_clip_id, request.asset)?;
    let cache_root = cloud_clip_cache_root_dir();
    download_cloud_asset_at(&cache_root, target, url, token, request, true).await
}

const CLOUD_CACHE_RESERVATION_INCREMENT: u64 = 64 * 1024 * 1024;
const CLOUD_CACHE_WRITE_BATCH_BYTES: usize = 1024 * 1024;

fn cloud_download_reservation(content_length: Option<u64>, max_size: u64) -> u64 {
    content_length
        .unwrap_or(CLOUD_CACHE_RESERVATION_INCREMENT)
        .min(max_size)
}

async fn acquire_cloud_cache_flight(target: &Path) -> tokio::sync::OwnedMutexGuard<()> {
    type Flight = tokio::sync::Mutex<()>;
    static FLIGHTS: Mutex<BTreeMap<PathBuf, std::sync::Weak<Flight>>> = Mutex::new(BTreeMap::new());
    let flight = {
        let mut flights = FLIGHTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        flights.retain(|_, flight| flight.strong_count() != 0);
        if let Some(flight) = flights.get(target).and_then(std::sync::Weak::upgrade) {
            flight
        } else {
            let flight = std::sync::Arc::new(Flight::new(()));
            flights.insert(target.to_path_buf(), std::sync::Arc::downgrade(&flight));
            flight
        }
    };
    flight.lock_owned().await
}

async fn download_cloud_asset_at(
    cache_root: &Path,
    target: PathBuf,
    url: reqwest::Url,
    token: &str,
    request: CloudAssetDownload<'_>,
    migrate_legacy: bool,
) -> Result<Option<PathBuf>, String> {
    let flight = acquire_cloud_cache_flight(&target).await;
    let lookup_path = target.clone();
    let expected = request.expected_size_bytes;
    let hit = crate::ipc::async_runtime::spawn_blocking(move || {
        let _guard = cloud_cache_lock()
            .lock()
            .map_err(|_| "cloud cache lock is poisoned")?;
        lease_cloud_cache_path(&lookup_path);
        let mut hit = cached_asset_matches(&lookup_path, expected);
        if !hit && migrate_legacy {
            prepare_cloud_cache_root()?;
            hit = cached_asset_matches(&lookup_path, expected);
        }
        if hit {
            touch_cloud_cache_entry(&lookup_path)?;
        }
        Ok::<_, String>(hit)
    })
    .await
    .map_err(|error| format!("look up cloud cache task: {error}"))??;
    if hit {
        return Ok(Some(target));
    }
    let response = crate::bounded_http::authenticated_stream_client()?
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("download cloud {}: {e}", request.asset))?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND && request.missing_ok {
        return Ok(None);
    }
    if !status.is_success() {
        let message = crate::bounded_http::response_error_message(
            response,
            status,
            &format!("cloud {}", request.asset),
        )
        .await;
        return Err(format!(
            "download cloud {} failed with {status}: {message}",
            request.asset
        ));
    }
    if response
        .content_length()
        .is_some_and(|length| length > request.max_size_bytes)
    {
        return Err(format!(
            "download cloud {} is too large (limit {:.1} MB)",
            request.asset,
            request.max_size_bytes as f64 / (1024.0 * 1024.0)
        ));
    }
    let mut reserved =
        cloud_download_reservation(response.content_length(), request.max_size_bytes);
    let root = cache_root.to_path_buf();
    let file_target = target.clone();
    let mut download = crate::ipc::async_runtime::spawn_blocking(move || {
        if let Some(parent) = file_target.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("create cloud cache: {error}"))?;
        }
        let mut reservation = CloudCacheReservation::new(cloud_clip_cache_tmp_path(&file_target)?);
        reservation.resize(&root, &file_target, reserved)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&reservation.path)
            .map_err(|error| format!("create cloud cache file: {error}"))?;
        reservation.temp = Some(OwnedCloudCacheTemp::new(reservation.path.clone()));
        Ok::<_, String>((file, reservation))
    })
    .await
    .map_err(|error| format!("reserve cloud cache task: {error}"))??;
    let mut response = response;
    let mut received = 0_u64;
    let mut buffer = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("read cloud {}: {e}", request.asset))?
    {
        received += chunk.len() as u64;
        if received > request.max_size_bytes {
            return Err(format!(
                "download cloud {} is too large (limit {:.1} MB)",
                request.asset,
                request.max_size_bytes as f64 / (1024.0 * 1024.0)
            ));
        }
        let grow = if received > reserved {
            reserved = reserved
                .saturating_add(CLOUD_CACHE_RESERVATION_INCREMENT)
                .max(received)
                .min(request.max_size_bytes);
            Some((cache_root.to_path_buf(), target.clone()))
        } else {
            None
        };
        buffer.extend_from_slice(&chunk);
        if buffer.len() < CLOUD_CACHE_WRITE_BATCH_BYTES && grow.is_none() {
            continue;
        }
        // Keep the file and its reservation together if the caller is cancelled mid-write.
        (download, buffer) = crate::ipc::async_runtime::spawn_blocking(move || {
            let mut download = download;
            let (file, reservation) = &mut download;
            if let Some((root, target)) = grow {
                reservation.resize(&root, &target, reserved)?;
            }
            file.write_all(&buffer)
                .map_err(|error| format!("write cloud cache file: {error}"))?;
            buffer.clear();
            Ok::<_, String>((download, buffer))
        })
        .await
        .map_err(|error| format!("write cloud cache task: {error}"))??;
    }
    if received == 0 {
        return Err(format!(
            "download cloud {} returned an empty body",
            request.asset
        ));
    }

    let root = cache_root.to_path_buf();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let _flight = flight;
        download
            .0
            .write_all(&buffer)
            .map_err(|error| format!("write final cloud cache bytes: {error}"))?;
        let (file, reservation) = download;
        drop(file);
        let _cache_guard = cloud_cache_lock()
            .lock()
            .map_err(|_| "cloud cache lock is poisoned")?;
        if cached_asset_matches(&target, expected) {
            touch_cloud_cache_entry(&target)?;
            lease_cloud_cache_path(&target);
            return Ok(Some(target));
        }
        if target.exists() {
            let _ = std::fs::remove_file(cloud_cache_marker_path(&target));
            std::fs::remove_file(&target)
                .map_err(|error| format!("remove invalid cloud cache entry: {error}"))?;
        }
        reservation.resize_unlocked(&root, &target, received)?;
        reservation.publish_unlocked(&target, received)?;
        touch_cloud_cache_entry(&target)?;
        lease_cloud_cache_path(&target);
        Ok(Some(target))
    })
    .await
    .map_err(|error| format!("publish cloud cache task: {error}"))?
}

pub(crate) fn cloud_clip_asset_url(
    cloud: &CloudSettings,
    remote_clip_id: &str,
    asset: &str,
) -> Result<reqwest::Url, String> {
    let remote_clip_id = validate_cloud_cache_component(remote_clip_id, "remote clip id")?;
    let asset = validate_cloud_cache_component(asset, "cloud asset")?;
    let base =
        clipline_cloud_api::validate_cloud_host(&cloud.host_url, true).map_err(cloud_error)?;
    base.join(&format!("api/v1/clips/{remote_clip_id}/{asset}"))
        .map_err(|e| format!("cloud asset URL is invalid: {e}"))
}

pub(crate) fn allow_cloud_cache_asset(app: &AppHandle, path: &Path) -> Result<(), String> {
    let cache_dir = cloud_clip_cache_root_dir();
    let canonical_dir = cache_dir
        .canonicalize()
        .map_err(|e| format!("canonicalize cloud cache {cache_dir:?}: {e}"))?;
    let canonical_path = path
        .canonicalize()
        .map_err(|e| format!("canonicalize cloud cache asset {path:?}: {e}"))?;
    if !canonical_path.starts_with(&canonical_dir) {
        return Err(format!(
            "cloud cache asset {canonical_path:?} escaped cache {canonical_dir:?}"
        ));
    }
    app.asset_protocol_scope()
        .allow_file(&canonical_path)
        .map_err(|e| format!("scope cloud cache asset for playback: {e}"))
}

pub(crate) fn cached_cloud_clip_from_path(
    path: &Path,
    request: &CloudClipAssetRequest,
) -> Result<CachedCloudClip, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("read cached cloud clip: {e}"))?;
    let modified_unix = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or_else(unix_now);
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .unwrap_or("Cloud clip");
    let name = if title.to_ascii_lowercase().ends_with(".mp4") {
        title.to_string()
    } else {
        format!("{title}.mp4")
    };
    Ok(CachedCloudClip {
        path: path.display().to_string(),
        name,
        size_mb: meta.len() as f64 / (1024.0 * 1024.0),
        modified_unix,
        duration_s: request
            .duration_ms
            .filter(|duration| *duration >= 0)
            .map(|duration| duration as f64 / 1000.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;

    #[test]
    fn cloud_clip_asset_url_uses_api_host_and_safe_clip_ids() {
        let cloud = CloudSettings {
            host_url: "https://clips.example.com/base".into(),
            ..CloudSettings::default()
        };
        let url = cloud_clip_asset_url(&cloud, "remote-1_ABC", "media").expect("asset URL");
        assert_eq!(
            url.as_str(),
            "https://clips.example.com/base/api/v1/clips/remote-1_ABC/media"
        );
        assert!(cloud_clip_asset_url(&cloud, "../escape", "media").is_err());
        assert!(cloud_clip_asset_url(&cloud, "remote/escape", "thumbnail").is_err());
    }

    fn download_request(max_size_bytes: u64) -> CloudAssetDownload<'static> {
        CloudAssetDownload {
            remote_clip_id: "clip",
            asset: "media",
            extension: "mp4",
            version: None,
            expected_size_bytes: None,
            max_size_bytes,
            missing_ok: false,
        }
    }

    #[tokio::test]
    async fn cloud_cache_hit_skips_recursive_pruning() {
        let dir = TestDir::new("clipline-cloud", "hit-skips-prune");
        let target = dir.path().join("clip.mp4");
        let stale = dir.path().join("unrelated.mp4");
        std::fs::write(&target, b"cached").unwrap();
        std::fs::write(&stale, b"unrelated").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1))
            .unwrap();
        let url = "http://127.0.0.1:1/unused".parse().unwrap();

        let result = download_cloud_asset_at(
            dir.path(),
            target.clone(),
            url,
            "",
            download_request(8),
            false,
        )
        .await
        .unwrap();
        assert_eq!(result, Some(target));
        assert!(stale.exists());
    }

    #[tokio::test]
    async fn concurrent_cache_requests_fetch_the_asset_once() {
        use httpmock::prelude::*;

        let dir = TestDir::new("clipline-cloud", "asset-single-flight");
        let target = dir.path().join("clip.mp4");
        let server = MockServer::start_async().await;
        let bytes = vec![b'a'; CLOUD_CACHE_WRITE_BATCH_BYTES + 13];
        let asset = server
            .mock_async(|when, then| {
                when.method(GET).path("/media");
                then.delay(Duration::from_millis(150)).body(&bytes);
            })
            .await;
        let url: reqwest::Url = server.url("/media").parse().unwrap();
        let (first, second) = tokio::join!(
            download_cloud_asset_at(
                dir.path(),
                target.clone(),
                url.clone(),
                "",
                download_request(bytes.len() as u64),
                false
            ),
            download_cloud_asset_at(
                dir.path(),
                target.clone(),
                url,
                "",
                download_request(bytes.len() as u64),
                false
            ),
        );
        assert_eq!(first.unwrap().as_ref(), Some(&target));
        assert_eq!(second.unwrap().as_ref(), Some(&target));
        asset.assert_calls_async(1).await;
        assert!(cloud_cache_marker_matches(&target, bytes.len() as u64));
        assert!(std::fs::read(&target).unwrap() == bytes);
    }

    #[tokio::test]
    async fn chunked_cloud_asset_reserves_increment_and_checks_streamed_bytes() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        assert_eq!(
            cloud_download_reservation(None, 4 * 1024 * 1024 * 1024),
            64 * 1024 * 1024
        );
        let dir = TestDir::new("clipline-cloud", "asset-chunked-limit");
        let target = dir.path().join("clip.mp4");
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/media", socket.local_addr().unwrap())
            .parse()
            .unwrap();
        let serve = tokio::spawn(async move {
            let (mut connection, _) = socket.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(connection.read_u8().await.unwrap());
            }
            connection.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n4\r\n1234\r\n4\r\n5678\r\n0\r\n\r\n").await.unwrap();
        });
        let error = download_cloud_asset_at(
            dir.path(),
            target.clone(),
            url,
            "",
            download_request(7),
            false,
        )
        .await
        .unwrap_err();
        serve.await.unwrap();
        assert!(error.contains("too large"), "{error}");
        assert!(!target.exists());
        assert!(!cloud_cache_marker_path(&target).exists());
    }

    #[test]
    fn cached_asset_marker_accepts_actual_download_size() {
        let dir = TestDir::new("clipline-cloud", "cached-asset-marker");
        let asset = dir.path().join("remote-media-42.mp4");
        std::fs::write(&asset, b"served bytes").unwrap();
        std::fs::write(cloud_cache_marker_path(&asset), b"12").unwrap();

        assert!(
            cached_asset_matches(&asset, Some(999)),
            "a completed cloud-cache download should not be invalidated by a stale server size"
        );
    }

    #[test]
    fn cloud_clip_cache_path_is_namespaced_by_account() {
        let first = CloudSettings {
            host_url: "https://clips.example.com".into(),
            connected_user_id: Some("user-1".into()),
            ..CloudSettings::default()
        };
        let second = CloudSettings {
            host_url: "https://clips.example.com".into(),
            connected_user_id: Some("user-2".into()),
            ..CloudSettings::default()
        };

        let first_path =
            cloud_clip_cache_path(&first, "remote-1", "media", "mp4", Some(1)).unwrap();
        let second_path =
            cloud_clip_cache_path(&second, "remote-1", "media", "mp4", Some(1)).unwrap();

        assert_ne!(first_path.parent(), second_path.parent());
        assert_eq!(
            first_path.file_name().and_then(|name| name.to_str()),
            second_path.file_name().and_then(|name| name.to_str())
        );
    }

    #[test]
    fn cloud_clip_cache_path_keeps_remote_ids_inside_cache() {
        let cloud = CloudSettings {
            host_url: "https://clips.example.com".into(),
            connected_user_id: Some("user-1".into()),
            ..CloudSettings::default()
        };
        let path = cloud_clip_cache_path(&cloud, "remote-1_ABC", "media", "mp4", Some(42))
            .expect("cache path");
        assert!(path.ends_with("remote-1_ABC-media-42.mp4"));
        assert!(cloud_clip_cache_path(&cloud, "../escape", "media", "mp4", None).is_err());
        assert!(cloud_clip_cache_path(&cloud, "remote-1", "../asset", "mp4", None).is_err());
    }

}
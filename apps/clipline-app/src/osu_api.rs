//! Direct osu! API integration for play-block enrichment.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

use serde::{Deserialize, Serialize};
use crate::ipc::AppHandle;
#[cfg(feature = "tauri-shell")]
use tauri::{Emitter, Manager};

use crate::app::RuntimeState;
use crate::library::StorageSettings;
use crate::settings::OsuApiSettings;
use crate::windows::CredentialStore;

pub mod connect;

const OSU_TOKEN_URL: &str = "https://osu.ppy.sh/oauth/token";
const OSU_API_VERSION: &str = "20220705";
const RECENT_LIMIT: usize = 100;
const RECENT_SCORE_CEILING: usize = 500;
const OSU_RECENT_MODE: &str = "osu";
const CREDENTIAL_PREFIX: &str = "Clipline osu!";
/// osu! asks not to poll the same user more than once a minute.
const FETCH_INTERVAL: Duration = Duration::from_secs(60);
/// Returned instead of osu!'s own text when it doesn't accept the access token.
const TOKEN_REFUSED: &str = "osu! refused the access token";
static LAST_FETCHES: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
static OSU_CREDENTIAL_SETTINGS_LOCK: Mutex<()> = Mutex::new(());
const OSU_CREDENTIALS: CredentialStore = CredentialStore::new("osu! client secret");
static ENRICHMENT_PASSES: OnceLock<Mutex<HashMap<PathBuf, mpsc::Sender<()>>>> = OnceLock::new();

#[cfg(test)]
#[tokio::test]
async fn enrichment_triggers_coalesce_and_wake_a_delayed_pass() {
    let root = clipline_test_utils::TestDir::new("clipline-osu-api", "rerun");
    let mut lease = EnrichmentPassLease::try_acquire(root.path())
        .unwrap()
        .unwrap();
    for _ in 0..3 {
        assert!(EnrichmentPassLease::try_acquire(root.path())
            .unwrap()
            .is_none());
    }
    assert!(lease.rerun_or_release());
    let acquire = async {
        tokio::task::yield_now().await;
        assert!(EnrichmentPassLease::try_acquire(root.path())
            .unwrap()
            .is_none());
    };
    tokio::time::timeout(std::time::Duration::from_secs(1), async {
        tokio::join!(acquire, lease.wait(std::time::Duration::from_secs(60)));
    })
    .await
    .unwrap();
    assert!(!lease.rerun_or_release());
}

struct EnrichmentPassLease {
    root: PathBuf,
    wake: mpsc::Receiver<()>,
    released: bool,
}

fn enrichment_pass_registry() -> &'static Mutex<HashMap<PathBuf, mpsc::Sender<()>>> {
    ENRICHMENT_PASSES.get_or_init(|| Mutex::new(HashMap::new()))
}

impl EnrichmentPassLease {
    fn try_acquire(root: &Path) -> Result<Option<Self>, String> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("canonicalize osu! enrichment worker root {root:?}: {e}"))?;
        let mut active = enrichment_pass_registry()
            .lock()
            .map_err(|e| format!("lock osu! enrichment worker registry: {e}"))?;
        if let Some(wake) = active.get(&root) {
            let _ = wake.try_send(());
            return Ok(None);
        }
        let (sender, wake) = mpsc::channel(1);
        active.insert(root.clone(), sender);
        Ok(Some(Self {
            root,
            wake,
            released: false,
        }))
    }

    fn rerun_or_release(&mut self) -> bool {
        let mut active = enrichment_pass_registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.wake.try_recv().is_ok() {
            return true;
        }
        active.remove(&self.root);
        self.released = true;
        false
    }

    async fn wait(&mut self, delay: Duration) {
        tokio::select! {
            _ = self.wake.recv() => {}
            _ = tokio::time::sleep(delay) => {}
        }
    }
}

impl Drop for EnrichmentPassLease {
    fn drop(&mut self) {
        if !self.released {
            enrichment_pass_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&self.root);
        }
    }
}

#[derive(Deserialize)]
pub struct SaveOsuApiSettingsRequest {
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    pub user: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OsuApiConnectionStatus {
    pub configured: bool,
    pub secret_present: bool,
    pub client_id: Option<String>,
    pub user: Option<String>,
    pub credential_target: Option<String>,
    pub username: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OsuApiConnectionTestResult {
    pub status: OsuApiConnectionStatus,
    pub score_count: usize,
    pub failed_count: usize,
    pub started_at_count: usize,
    pub ended_at_count: usize,
    pub pagination_ceiling_reached: bool,
}

#[derive(Clone)]
struct OsuApiConfig {
    client_id: String,
    client_secret: String,
    user: String,
}

/// How scores are fetched: for the connected account, or with the user's own
/// osu! application.
enum OsuAccess<'a> {
    Connected {
        state: &'a RuntimeState,
        user: ResolvedOsuUser,
    },
    OwnApp(OsuApiConfig),
}

#[derive(Debug, Clone)]
struct OsuRecentFetch {
    user_id: String,
    scores: Vec<crate::osu_enrichment::OsuProxyScore>,
    failed_count: usize,
    started_at_count: usize,
    ended_at_count: usize,
    pagination_ceiling_reached: bool,
    username: Option<String>,
}

#[crate::ipc::command]
pub async fn osu_api_status(
    app: AppHandle,
) -> Result<OsuApiConnectionStatus, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        osu_api_status_blocking(&app.state::<RuntimeState>())
    })
    .await
    .map_err(|error| format!("osu api status task: {error}"))?
}

fn osu_api_status_blocking(state: &RuntimeState) -> Result<OsuApiConnectionStatus, String> {
    let _credentials = OSU_CREDENTIAL_SETTINGS_LOCK
        .lock()
        .map_err(|_| "osu! credential lock poisoned")?;
    if let Err(error) = reconcile_osu_credential_cleanup(state) {
        tracing::warn!(event = "osu_pending_credential_reconcile_failed", error = %error);
    }
    Ok(status_from_settings(&state.settings().osu))
}

#[crate::ipc::command]
pub async fn save_osu_api_settings(
    app: AppHandle,
    request: SaveOsuApiSettingsRequest,
) -> Result<OsuApiConnectionStatus, String> {
    crate::ipc::async_runtime::spawn_blocking(move || {
        save_osu_api_settings_blocking(&app.state::<RuntimeState>(), request)
    })
    .await
    .map_err(|error| format!("save osu api settings task: {error}"))?
}

fn save_osu_api_settings_blocking(
    state: &RuntimeState,
    request: SaveOsuApiSettingsRequest,
) -> Result<OsuApiConnectionStatus, String> {
    let client_id = clean_required(&request.client_id, "osu! client id")?;
    if client_id.parse::<u64>().is_err() {
        return Err("osu! client id must be a number".into());
    }
    let user = clean_required(&request.user, "osu! user id or username")?;
    let secret = request
        .client_secret
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());

    let _credentials = OSU_CREDENTIAL_SETTINGS_LOCK
        .lock()
        .map_err(|_| "osu! credential lock poisoned")?;
    let old_target = state.settings().osu.credential_target;
    let old_secret = if secret.is_none() {
        old_target
            .as_deref()
            .and_then(|target| read_secret(target).ok())
    } else {
        None
    };
    let plan = plan_osu_credential_save(
        &client_id,
        &user,
        secret,
        old_target.as_deref(),
        old_secret.as_deref(),
    )?;
    let persist = || {
        state.update_osu(|osu| {
            osu.client_id = Some(client_id.clone());
            osu.user = Some(user.clone());
            osu.credential_target = Some(plan.target.clone());
            osu.credential_cleanup_targets.retain(|old| old != &plan.target);
            if let Some(delete_target) = plan.delete_target.clone() {
                osu.credential_cleanup_targets.push(delete_target);
            }
            if old_target.as_deref() != Some(plan.target.as_str()) {
                osu.last_connected_username = None;
            }
        })
    };
    let settings = if let Some(secret) = plan.secret_to_write.as_deref() {
        let previous_target_secret = read_secret(&plan.target).ok();
        crate::credential_transaction::write_then_persist(
            &plan.target,
            &user,
            secret,
            previous_target_secret.as_deref(),
            write_secret,
            delete_secret_if_present,
            persist,
        )?
    } else {
        persist()?
    };
    if let Err(error) = reconcile_osu_credential_cleanup(state) {
        tracing::warn!(event = "osu_old_credential_reconcile_failed", error = %error);
    }
    Ok(status_from_settings(&settings.osu))
}

#[crate::ipc::command]
pub async fn test_osu_api_connection(
    app: AppHandle,
    state: crate::ipc::State<'_, RuntimeState>,
    storage: crate::ipc::State<'_, StorageSettings>,
) -> Result<OsuApiConnectionTestResult, String> {
    let settings = state.settings().osu;
    let config = config_from_settings(&settings)?;
    let fetch = fetch_recent_scores(&OsuAccess::OwnApp(config.clone()), None)
        .await
        .map_err(|error| match error {
            FetchError::TooSoon(wait) => format!(
                "osu! allows one check per minute. Try again in {} seconds.",
                wait.as_secs().max(1)
            ),
            FetchError::Failed(error) => error,
        })?;
    let username = fetch.username.clone();
    let user_id = fetch.user_id.clone();
    let target = credential_target(&config.client_id, &user_id);
    let old_target = settings.credential_target.clone();
    let persist = || {
        state.update_osu(|osu| {
            osu.user = Some(user_id.clone());
            osu.credential_target = Some(target.clone());
            if let Some(old) = old_target.as_deref().filter(|old| *old != target) {
                osu.credential_cleanup_targets.push(old.to_string());
            }
            if let Some(username) = username.clone() {
                osu.last_connected_username = Some(username);
            }
        })
    };
    let next = if old_target.as_deref() != Some(target.as_str()) {
        let previous_target_secret = read_secret(&target).ok();
        crate::credential_transaction::write_then_persist(
            &target,
            &user_id,
            &config.client_secret,
            previous_target_secret.as_deref(),
            write_secret,
            delete_secret_if_present,
            persist,
        )?
    } else {
        persist()?
    };
    connect::clean_up(&state);
    let status = status_from_settings(&next.osu);
    let media_root = storage.media_dir();
    crate::ipc::async_runtime::spawn(async move {
        if let Err(e) = retry_pending_enrichment(&app, media_root).await {
            tracing::warn!(event = "osu_enrichment_retry_failed", error = %e);
        }
    });
    Ok(OsuApiConnectionTestResult {
        status,
        score_count: fetch.scores.len(),
        failed_count: fetch.failed_count,
        started_at_count: fetch.started_at_count,
        ended_at_count: fetch.ended_at_count,
        pagination_ceiling_reached: fetch.pagination_ceiling_reached,
    })
}

#[crate::ipc::command]
pub fn open_osu_api_setup_guide() -> Result<(), String> {
    let path = crate::settings::persistence::config_base().join("osu-api-setup-guide.html");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create osu! guide dir: {e}"))?;
    }
    std::fs::write(&path, osu_setup_guide_html())
        .map_err(|e| format!("write osu! setup guide: {e}"))?;
    open_path(&path, "osu! API setup guide")
}

pub async fn retry_pending_enrichment(
    app: &AppHandle,
    media_root: PathBuf,
) -> Result<(), String> {
    let Some(mut lease) = EnrichmentPassLease::try_acquire(&media_root)? else {
        return Ok(());
    };
    loop {
        let state = app.state::<RuntimeState>();
        let settings = state.settings().osu;
        let (updated, enriched_clip_plays, retry_after) =
            enrichment_pass(&settings, Some(&state), &media_root).await?;
        let current = state.settings().osu;
        if current.connection_expired && !settings.connection_expired {
            let _ = app.emit("osu-connection-expired", ());
        }
        if updated {
            let _ = app.emit("osu-enrichment-updated", ());
            if !enriched_clip_plays.is_empty() {
                if let Some(cache) = app
                    .try_state::<std::sync::Arc<crate::image_proxy::ImageProxyCache>>()
                    .map(|s| std::sync::Arc::clone(&*s))
                {
                    crate::image_proxy::spawn_prefetch_for_enriched_osu_clips(
                        app.clone(),
                        cache,
                        enriched_clip_plays,
                    );
                }
            }
        }
        if let Some(delay) = retry_after {
            lease.wait(delay).await;
        } else if !lease.rerun_or_release() {
            return Ok(());
        }
    }
}

#[cfg(test)]
async fn retry_pending_enrichment_with_settings(
    settings: &OsuApiSettings,
    media_root: PathBuf,
) -> Result<bool, String> {
    Ok(enrichment_pass(settings, None, &media_root).await?.0)
}

async fn enrichment_pass(
    settings: &OsuApiSettings,
    state: Option<&RuntimeState>,
    media_root: &Path,
) -> Result<(bool, Vec<Vec<clipline_events::ClipPlay>>, Option<Duration>), String> {
    // Recordings of another account wait until that one is connected again.
    let due = || {
        let now = crate::util::unix_now_i64();
        crate::osu_enrichment::discover_pending(media_root).map(|mut jobs| {
            jobs.retain(|job| {
                job.scores_available(now)
                    && job
                        .record()
                        .account
                        .as_deref()
                        .is_some_and(|account| settings.is_account(account))
            });
            jobs
        })
    };
    let jobs = due()?;
    if jobs.is_empty() {
        return Ok((false, Vec::new(), None));
    }
    let access = match access_from_settings(settings, state) {
        Ok(access) => access,
        Err(e) => {
            tracing::warn!(event = "osu_enrichment_pending", error = %e);
            return Ok((false, Vec::new(), None));
        }
    };
    let now = crate::util::unix_now();
    let (pending, mut next_retry): (Vec<_>, Vec<_>) = jobs
        .into_iter()
        .filter_map(|job| Some((job.retry_at()?, job)))
        .partition(|(retry_at, _)| *retry_at <= now);
    let (updated, enriched_plays) = if pending.is_empty() {
        (false, Vec::new())
    } else {
        let pending: Vec<_> = pending.into_iter().map(|(_, job)| job).collect();
        let earliest = pending
            .iter()
            .map(|job| job.record().recording_start_unix)
            .min();
        let fetch = match fetch_recent_scores(&access, earliest).await {
            // Not an attempt: nothing was asked, so come back when it's time.
            Err(FetchError::TooSoon(wait)) => {
                return Ok((false, Vec::new(), Some(wait.max(Duration::from_secs(1)))));
            }
            Err(FetchError::Failed(error)) => Err(error),
            // These scores must not reach another account's recordings.
            Ok(_) if state.is_some_and(|state| {
                state.settings().osu.account() != settings.account()
            }) => Err("the osu! account was changed".into()),
            Ok(fetch) => Ok(fetch),
        };
        let res =
            match apply_pending_fetch(pending, std::future::ready(fetch)).await {
                Ok(res) => res,
                Err(error) => {
                    tracing::warn!(event = "osu_enrichment_fetch_failed", %error);
                    (false, Vec::new())
                }
            };
        next_retry = due()?
            .into_iter()
            .filter_map(|job| Some((job.retry_at()?, job)))
            .collect();
        res
    };
    let now = crate::util::unix_now();
    let retry_after = next_retry
        .into_iter()
        .map(|(retry_at, _)| retry_at)
        .min()
        .map(|retry_at| Duration::from_secs(retry_at.saturating_sub(now).max(1)));
    Ok((updated, enriched_plays, retry_after))
}

async fn apply_pending_fetch(
    pending: Vec<crate::osu_enrichment::DiscoveredPendingEnrichment>,
    fetch: impl std::future::Future<Output = Result<OsuRecentFetch, String>>,
) -> Result<(bool, Vec<Vec<clipline_events::ClipPlay>>), String> {
    let fetch = match fetch.await {
        Ok(fetch) => fetch,
        Err(error) => {
            for job in &pending {
                let _ = crate::osu_enrichment::mark_pending_retry(
                    job,
                    &format!("osu! API fetch failed; retrying later: {error}"),
                );
            }
            return Err(error);
        }
    };
    let mut updated = false;
    let mut enriched_clip_plays = Vec::new();
    for job in pending {
        match crate::osu_enrichment::apply_scores_to_pending(
            &job,
            &fetch.scores,
            fetch.pagination_ceiling_reached,
        ) {
            Ok(mapped) => {
                if !mapped.plays.is_empty() {
                    updated = true;
                    enriched_clip_plays.push(mapped.plays.clone());
                }
                tracing::info!(
                    event = "osu_enrichment_complete",
                    plays = mapped.plays.len()
                );
            }
            Err(e) => {
                tracing::warn!(event = "osu_enrichment_failed", error = %e);
                let _ = crate::osu_enrichment::mark_pending_failed(&job, &e);
            }
        }
    }
    Ok((updated, enriched_clip_plays))
}

#[derive(Debug)]
enum FetchError {
    /// Another fetch for this user was less than a minute ago.
    TooSoon(Duration),
    Failed(String),
}

impl From<String> for FetchError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

/// How long until this user's scores may be fetched again.
fn time_until_next_fetch(user_id: &str) -> Option<Duration> {
    LAST_FETCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()?
        .get(user_id)
        .and_then(|last| FETCH_INTERVAL.checked_sub(last.elapsed()))
}

/// Claims this minute's fetch for a user ID, or says how long to wait.
fn reserve_fetch(user_id: &str) -> Result<(), Duration> {
    let mut fetches = LAST_FETCHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fetches = fetches.get_or_insert_default();
    fetches.retain(|_, last| last.elapsed() < FETCH_INTERVAL);
    if let Some(last) = fetches.get(user_id) {
        return Err(FETCH_INTERVAL.saturating_sub(last.elapsed()));
    }
    fetches.insert(user_id.to_string(), Instant::now());
    Ok(())
}

async fn fetch_recent_scores(
    access: &OsuAccess<'_>,
    stop_before_unix: Option<i64>,
) -> Result<OsuRecentFetch, FetchError> {
    // Checked before asking for a token or a name, and claimed further down.
    let known = match access {
        OsuAccess::Connected { user, .. } => Some(user.clone()),
        OsuAccess::OwnApp(config) => known_osu_user(&config.user),
    };
    if let Some(wait) = known.and_then(|user| time_until_next_fetch(&user.id)) {
        return Err(FetchError::TooSoon(wait));
    }
    let client = crate::bounded_http::control_client()?;
    let (token, user) = match access {
        OsuAccess::Connected { state, user } => {
            (connect::access_token(state, &user.id).await?, user.clone())
        }
        OsuAccess::OwnApp(config) => {
            let token = request_app_token(client, config).await?;
            let user = resolve_osu_user(client, &token, &config.user).await?;
            (token, user)
        }
    };
    // By ID, because the same player can be set up by name too.
    reserve_fetch(&user.id).map_err(FetchError::TooSoon)?;
    let fetched = fetch_recent_pages(client, &token, user, stop_before_unix).await;
    if matches!((&fetched, access), (Err(error), OsuAccess::Connected { .. }) if error == TOKEN_REFUSED)
    {
        connect::forget_access_token(&token).await;
    }
    fetched.map_err(FetchError::Failed)
}

async fn fetch_recent_pages(
    client: &reqwest::Client,
    token: &str,
    resolved_user: ResolvedOsuUser,
    stop_before_unix: Option<i64>,
) -> Result<OsuRecentFetch, String> {
    let mut offset = 0usize;
    let mut scores = Vec::new();
    let mut failed_count = 0usize;
    let mut started_at_count = 0usize;
    let mut ended_at_count = 0usize;
    let mut username = resolved_user.username.clone();
    let mut pagination_ceiling_reached = false;

    while offset < RECENT_SCORE_CEILING {
        let raw = request_recent_page(client, token, &resolved_user.id, offset).await?;
        if raw.is_empty() {
            break;
        }
        let page_len = raw.len();
        let mut oldest_ended_at = None;
        for score in raw {
            if let Some(name) = score
                .user
                .as_ref()
                .and_then(|user| clean_optional(user.username.clone()))
            {
                username = Some(name);
            }
            if !score.passed {
                failed_count += 1;
            }
            if score.started_at.is_some() {
                started_at_count += 1;
            }
            if score.ended_at.is_some() {
                ended_at_count += 1;
            }
            match normalize_score(score) {
                Ok(score) => {
                    oldest_ended_at = Some(
                        oldest_ended_at
                            .map(|oldest: i64| oldest.min(score.ended_at_unix))
                            .unwrap_or(score.ended_at_unix),
                    );
                    scores.push(score);
                }
                Err(e) => tracing::warn!(event = "osu_recent_score_skipped", error = %e),
            }
        }
        offset += RECENT_LIMIT;
        if page_len < RECENT_LIMIT {
            break;
        }
        if let (Some(stop), Some(oldest)) = (stop_before_unix, oldest_ended_at) {
            if oldest < stop.saturating_sub(5) {
                break;
            }
        }
        if offset >= RECENT_SCORE_CEILING {
            pagination_ceiling_reached = true;
        }
    }

    Ok(OsuRecentFetch {
        user_id: resolved_user.id,
        scores,
        failed_count,
        started_at_count,
        ended_at_count,
        pagination_ceiling_reached,
        username,
    })
}

/// User names looked up since Clipline started, without `@` and in lower case.
static RESOLVED_USERS: Mutex<Option<HashMap<String, ResolvedOsuUser>>> = Mutex::new(None);

fn user_name_key(user: &str) -> String {
    user.trim().trim_start_matches('@').to_lowercase()
}

/// The user's ID, if it's known without asking osu!.
fn known_osu_user(user: &str) -> Option<ResolvedOsuUser> {
    let user = user.trim();
    if user.chars().all(|ch| ch.is_ascii_digit()) {
        return Some(ResolvedOsuUser {
            id: user.to_string(),
            username: None,
        });
    }
    RESOLVED_USERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()?
        .get(&user_name_key(user))
        .cloned()
}

fn remember_osu_user(name: &str, user: &ResolvedOsuUser) {
    RESOLVED_USERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get_or_insert_default()
        .insert(user_name_key(name), user.clone());
}

#[derive(Debug, Clone)]
struct ResolvedOsuUser {
    id: String,
    username: Option<String>,
}

async fn resolve_osu_user(
    client: &reqwest::Client,
    token: &str,
    user: &str,
) -> Result<ResolvedOsuUser, String> {
    let name = user.trim();
    if let Some(known) = known_osu_user(name) {
        return Ok(known);
    }

    #[derive(Deserialize)]
    struct UserResponse {
        id: u64,
        #[serde(default)]
        username: Option<String>,
    }

    let mut url = reqwest::Url::parse(&format!("{}/api/v2/users", connect::osu_origin()))
        .map_err(|e| format!("build osu! user lookup URL: {e}"))?;
    url.path_segments_mut()
        .map_err(|_| "build osu! user lookup URL path".to_string())?
        .push(&osu_user_lookup_segment(name))
        .push(OSU_RECENT_MODE);

    let response = client
        .get(url)
        .bearer_auth(token)
        .header("x-api-version", OSU_API_VERSION)
        .send()
        .await
        .map_err(|e| format!("resolve osu! user: {e}"))?;
    let status = response.status();
    let user: UserResponse = osu_json_response(response, status, "resolve osu! user").await?;
    let user = ResolvedOsuUser {
        id: user.id.to_string(),
        username: user.username,
    };
    remember_osu_user(name, &user);
    Ok(user)
}

async fn request_app_token(
    client: &reqwest::Client,
    config: &OsuApiConfig,
) -> Result<String, String> {
    #[derive(Deserialize)]
    struct TokenResponse {
        access_token: String,
    }

    let response = client
        .post(OSU_TOKEN_URL)
        .form(&[
            ("client_id", config.client_id.as_str()),
            ("client_secret", config.client_secret.as_str()),
            ("grant_type", "client_credentials"),
            ("scope", "public"),
        ])
        .send()
        .await
        .map_err(|e| format!("request osu! token: {e}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err("osu! didn't accept the Client ID and Client Secret".into());
    }
    let token: TokenResponse = osu_json_response(response, status, "request osu! token").await?;
    Ok(token.access_token)
}

async fn request_recent_page(
    client: &reqwest::Client,
    token: &str,
    user: &str,
    offset: usize,
) -> Result<Vec<RawOsuScore>, String> {
    let mut url = reqwest::Url::parse(&format!("{}/api/v2/users", connect::osu_origin()))
        .map_err(|e| format!("build osu! recent URL: {e}"))?;
    url.path_segments_mut()
        .map_err(|_| "build osu! recent URL path".to_string())?
        .push(user)
        .push("scores")
        .push("recent");
    url.query_pairs_mut()
        .append_pair("include_fails", "1")
        .append_pair("legacy_only", "0")
        .append_pair("mode", OSU_RECENT_MODE)
        .append_pair("limit", &RECENT_LIMIT.to_string())
        .append_pair("offset", &offset.to_string());

    let response = client
        .get(url)
        .bearer_auth(token)
        .header("x-api-version", OSU_API_VERSION)
        .send()
        .await
        .map_err(|e| format!("fetch osu! recent scores: {e}"))?;
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(TOKEN_REFUSED.into());
    }
    osu_json_response(response, status, "fetch osu! recent scores").await
}

async fn osu_json_response<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    status: reqwest::StatusCode,
    context: &str,
) -> Result<T, String> {
    if !status.is_success() {
        // Errors end up in logs and next to recordings, so osu!'s text stays out.
        return Err(format!("{context} failed with {status}"));
    }
    crate::bounded_http::response_json_limited(
        response,
        crate::bounded_http::CONTROL_JSON_MAX_BYTES,
        context,
    )
    .await
}

#[derive(Debug, Deserialize)]
struct RawOsuScore {
    id: serde_json::Value,
    #[serde(default)]
    beatmap: Option<RawOsuBeatmap>,
    #[serde(default)]
    beatmapset: Option<RawOsuBeatmapset>,
    #[serde(default)]
    mods: Vec<RawOsuMod>,
    #[serde(default)]
    rank: Option<String>,
    #[serde(default)]
    passed: bool,
    #[serde(default)]
    accuracy: Option<f64>,
    #[serde(default)]
    max_combo: Option<u32>,
    #[serde(default)]
    total_score: Option<u64>,
    #[serde(default)]
    score: Option<u64>,
    #[serde(default)]
    pp: Option<f64>,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    ended_at: Option<String>,
    #[serde(default)]
    user: Option<RawOsuUser>,
}

#[derive(Debug, Default, Deserialize)]
struct RawOsuBeatmap {
    #[serde(default)]
    id: Option<u32>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    difficulty_rating: Option<f64>,
    #[serde(default)]
    total_length: Option<f64>,
}

#[derive(Debug, Default, Deserialize)]
struct RawOsuBeatmapset {
    #[serde(default)]
    id: Option<u32>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    artist: Option<String>,
    #[serde(default)]
    creator: Option<String>,
    #[serde(default)]
    covers: RawOsuBeatmapsetCovers,
}

#[derive(Debug, Default, Deserialize)]
struct RawOsuBeatmapsetCovers {
    #[serde(default)]
    list: Option<String>,
    #[serde(default)]
    card: Option<String>,
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    slimcover: Option<String>,
    #[serde(default, rename = "list@2x")]
    list_2x: Option<String>,
    #[serde(default, rename = "card@2x")]
    card_2x: Option<String>,
    #[serde(default, rename = "cover@2x")]
    cover_2x: Option<String>,
    #[serde(default, rename = "slimcover@2x")]
    slimcover_2x: Option<String>,
}

impl RawOsuBeatmapsetCovers {
    fn best_rail_cover(self) -> Option<String> {
        [
            self.list,
            self.card,
            self.cover,
            self.slimcover,
            self.list_2x,
            self.card_2x,
            self.cover_2x,
            self.slimcover_2x,
        ]
        .into_iter()
        .flatten()
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
    }
}

#[derive(Debug, Deserialize)]
struct RawOsuUser {
    #[serde(default)]
    username: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawOsuMod {
    Object { acronym: String },
    Text(String),
}

fn normalize_score(score: RawOsuScore) -> Result<crate::osu_enrichment::OsuProxyScore, String> {
    let id = score_id(score.id)?;
    let ended_at_unix = parse_required_time(score.ended_at.as_deref(), "ended_at")?;
    let started_at_unix = score
        .started_at
        .as_deref()
        .map(|value| parse_required_time(Some(value), "started_at"))
        .transpose()?;
    let beatmap = score.beatmap.unwrap_or_default();
    let beatmapset = score.beatmapset.unwrap_or_default();
    Ok(crate::osu_enrichment::OsuProxyScore {
        url: Some(format!("https://osu.ppy.sh/scores/osu/{id}")),
        id,
        beatmap_id: beatmap.id,
        beatmapset_id: beatmapset.id,
        cover_url: beatmapset.covers.best_rail_cover(),
        title: beatmapset.title.unwrap_or_else(|| "Unknown beatmap".into()),
        artist: beatmapset.artist.unwrap_or_else(|| "Unknown artist".into()),
        difficulty: beatmap
            .version
            .unwrap_or_else(|| "Unknown difficulty".into()),
        mapper: beatmapset.creator,
        star_rating: beatmap.difficulty_rating,
        mods: score.mods.into_iter().map(mod_acronym).collect(),
        rank: score.rank,
        passed: score.passed,
        accuracy: score.accuracy,
        max_combo: score.max_combo,
        total_score: score.total_score.or(score.score),
        pp: score.pp,
        started_at_unix,
        ended_at_unix,
        beatmap_total_length_s: beatmap.total_length,
    })
}

fn mod_acronym(value: RawOsuMod) -> String {
    match value {
        RawOsuMod::Object { acronym } => acronym,
        RawOsuMod::Text(value) => value,
    }
}

fn score_id(value: serde_json::Value) -> Result<String, String> {
    match value {
        serde_json::Value::Number(number) => number
            .as_u64()
            .map(|value| value.to_string())
            .ok_or_else(|| "score id is not an unsigned integer".to_string()),
        serde_json::Value::String(value) if !value.trim().is_empty() => Ok(value),
        _ => Err("score id is missing".into()),
    }
}

fn parse_required_time(value: Option<&str>, field: &str) -> Result<i64, String> {
    let value = value.ok_or_else(|| format!("score {field} is missing"))?;
    value
        .parse::<jiff::Timestamp>()
        .map(|timestamp| timestamp.as_second())
        .map_err(|e| format!("score {field} is invalid: {e}"))
}

fn access_from_settings<'a>(
    settings: &OsuApiSettings,
    state: Option<&'a RuntimeState>,
) -> Result<OsuAccess<'a>, String> {
    let Some(user_id) = &settings.connected_user_id else {
        return config_from_settings(settings).map(OsuAccess::OwnApp);
    };
    if settings.connection_expired {
        return Err("the osu! sign-in has expired".into());
    }
    Ok(OsuAccess::Connected {
        state: state.ok_or("the osu! sign-in isn't available here")?,
        user: ResolvedOsuUser {
            id: user_id.clone(),
            username: settings.connected_username.clone(),
        },
    })
}

fn config_from_settings(settings: &OsuApiSettings) -> Result<OsuApiConfig, String> {
    let client_id = settings
        .client_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "osu! client id is not configured".to_string())?
        .to_string();
    let user = settings
        .user
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "osu! user id or username is not configured".to_string())?
        .to_string();
    let target = settings
        .credential_target
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "osu! client secret is not stored".to_string())?;
    let client_secret = read_secret(target)?;
    Ok(OsuApiConfig {
        client_id,
        client_secret,
        user,
    })
}

fn status_from_settings(settings: &OsuApiSettings) -> OsuApiConnectionStatus {
    let secret_present = settings
        .credential_target
        .as_deref()
        .is_some_and(|target| read_secret(target).is_ok());
    let configured = settings.client_id.is_some() && settings.user.is_some() && secret_present;
    OsuApiConnectionStatus {
        configured,
        secret_present,
        client_id: settings.client_id.clone(),
        user: settings.user.clone(),
        credential_target: settings.credential_target.clone(),
        username: settings.last_connected_username.clone(),
    }
}

fn clean_required(value: &str, label: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{label} is required"));
    }
    Ok(trimmed.to_string())
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn credential_target(client_id: &str, user: &str) -> String {
    format!("{CREDENTIAL_PREFIX}:{client_id}:{user}")
}

#[derive(PartialEq, Eq)]
struct OsuCredentialSavePlan {
    target: String,
    secret_to_write: Option<String>,
    delete_target: Option<String>,
}

fn plan_osu_credential_save(
    client_id: &str,
    user: &str,
    new_secret: Option<&str>,
    old_target: Option<&str>,
    old_secret: Option<&str>,
) -> Result<OsuCredentialSavePlan, String> {
    let target = credential_target(client_id, user);
    if let Some(new_secret) = new_secret {
        let delete_target = old_target
            .filter(|old_target| *old_target != target)
            .map(str::to_string);
        return Ok(OsuCredentialSavePlan {
            target,
            secret_to_write: Some(new_secret.to_string()),
            delete_target,
        });
    }

    if old_target == Some(target.as_str()) {
        return Ok(OsuCredentialSavePlan {
            target,
            secret_to_write: None,
            delete_target: None,
        });
    }

    let Some(old_secret) = old_secret else {
        return Err(
            "osu! client secret is required because the saved secret is missing".to_string(),
        );
    };
    Ok(OsuCredentialSavePlan {
        target,
        secret_to_write: Some(old_secret.to_string()),
        delete_target: old_target.map(str::to_string),
    })
}

fn osu_user_lookup_segment(user: &str) -> String {
    let user = user.trim();
    if user.starts_with('@') || user.chars().all(|ch| ch.is_ascii_digit()) {
        user.to_string()
    } else {
        format!("@{user}")
    }
}

fn write_secret(target: &str, username: &str, secret: &str) -> Result<(), String> {
    OSU_CREDENTIALS.write(target, username, secret)
}

fn read_secret(target: &str) -> Result<String, String> {
    OSU_CREDENTIALS.read(target)
}

fn delete_secret_if_present(target: &str) -> Result<(), String> {
    OSU_CREDENTIALS.delete_if_present(target)
}

fn reconcile_osu_credential_cleanup(state: &RuntimeState) -> Result<(), String> {
    let osu = state.settings().osu;
    let connected = osu.connected_user_id.as_deref().map(connect::account_target);
    // One that is in use again stays.
    let targets: Vec<_> = osu
        .credential_cleanup_targets
        .into_iter()
        .filter(|target| {
            Some(target) != connected.as_ref() && Some(target) != osu.credential_target.as_ref()
        })
        .collect();
    if targets.is_empty() {
        return Ok(());
    }
    let report = crate::credential_transaction::cleanup_targets(targets, delete_secret_if_present);
    let deleted = report.deleted;
    if !deleted.is_empty() {
        state.update_osu(|osu| {
            osu.credential_cleanup_targets
                .retain(|target| !deleted.contains(target));
        })?;
    }
    if report.failures.is_empty() {
        Ok(())
    } else {
        Err(report.failures.join(", "))
    }
}

fn open_path(path: &std::path::Path, context: &str) -> Result<(), String> {
    crate::windows::open_with_shell(path.as_os_str(), context)
}

fn osu_setup_guide_html() -> &'static str {
    r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>Clipline osu! API setup</title>
  <style>
    :root { color-scheme: dark; font-family: Inter, Segoe UI, sans-serif; background: #111317; color: #f5f7fb; }
    body { margin: 0; padding: 32px; line-height: 1.5; }
    main { max-width: 780px; margin: 0 auto; }
    h1 { margin: 0 0 8px; font-size: 28px; }
    h2 { margin-top: 28px; font-size: 18px; }
    a { color: #ff8ac6; }
    code { padding: 2px 5px; border-radius: 4px; background: #20242c; }
    li { margin: 8px 0; }
    .note { padding: 12px 14px; border: 1px solid #343946; border-radius: 8px; background: #181b22; }
  </style>
</head>
<body>
<main>
  <h1>Clipline osu! API setup</h1>
  <p class="note">Clipline uses an osu! OAuth app with the client credentials grant. Your client secret is stored locally in Windows Credential Manager and is never written to settings.json.</p>
  <h2>Create the osu! OAuth app</h2>
  <ol>
    <li>Open <a href="https://osu.ppy.sh/home/account/edit#oauth" target="_blank" rel="noreferrer">osu! account OAuth settings</a>.</li>
    <li>Create a new OAuth application.</li>
    <li>Name it <code>Clipline</code> or another name you recognize.</li>
    <li>For Application Callback URL, enter <code>http://127.0.0.1</code>. Clipline does not use the callback for this direct API mode, but osu! requires a value.</li>
    <li>Copy the Client ID and Client Secret into Clipline.</li>
    <li>Enter your osu! user id or username, then click <strong>Test osu! API connection</strong>.</li>
  </ol>
  <h2>What Clipline reads</h2>
  <p>Clipline requests only the public scope and fetches recent osu!standard scores, including failed submitted plays when osu! returns them.</p>
</main>
</body>
</html>
"#
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod stale_worker_tests {
    use super::*;
    use crate::osu_enrichment::{
        discover_pending, pending_path, write_pending_for_saved_clip, OsuPendingEnrichment,
        OsuSavedClip, OsuTitleEvent,
    };
    use clipline_test_utils::TestDir;

    async fn delayed_worker(mutation: &str) {
        for outcome in ["scores", "empty", "fetch_error", "marker_error"] {
            let dir = TestDir::new("clipline-osu", &format!("stale-{mutation}-{outcome}"));
            let session = dir.path().join("2026-09-30 12-00");
            std::fs::create_dir(&session).unwrap();
            std::fs::write(session.join("clipline-session.json"), br#"{"id":"osu"}"#).unwrap();
            let clip = session.join("session.mp4");
            std::fs::write(&clip, b"mp4").unwrap();
            write_pending_for_saved_clip(&OsuSavedClip {
                path: clip.clone(),
                seconds: 30.0,
                full_session: true,
                recording_start_unix: Some(100),
                recording_end_unix: Some(130),
                title_events: vec![OsuTitleEvent {
                    unix_s: 101,
                    title: "osu! - xi - Blue Zenith [Hard]".into(),
                }],
                account: None,
            })
            .unwrap()
            .expect("pending record");
            if outcome == "marker_error" {
                std::fs::write(clip.with_extension("markers.json"), b"invalid JSON").unwrap();
            }
            let pending = discover_pending(dir.path()).unwrap();
            assert_eq!(pending.len(), 1);
            let stale_job = pending[0].clone();
            let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
            let (fetch_tx, fetch_rx) = tokio::sync::oneshot::channel();
            let worker = tokio::spawn(async move {
                apply_pending_fetch(pending, async {
                    ready_tx.send(()).unwrap();
                    fetch_rx.await.unwrap()
                })
                .await
            });
            ready_rx.await.unwrap();

            let current_clip = match mutation {
                "deleted" => {
                    crate::library::remove_clip_files(&clip, dir.path()).unwrap();
                    assert!(!session.exists(), "last-clip deletion removes its session");
                    None
                }
                "renamed" => {
                    crate::library::rename_clip_files(
                        clip.clone(),
                        clip.display().to_string(),
                        "renamed.mp4".into(),
                    )
                    .unwrap();
                    Some(session.join("renamed.mp4"))
                }
                "replaced" => {
                    let _guard = crate::gc::lock_clip_mutations();
                    let mut next: OsuPendingEnrichment =
                        crate::util::read_json_sidecar(&pending_path(&clip))
                            .unwrap()
                            .unwrap();
                    next.recording_start_unix += 1;
                    std::fs::write(pending_path(&clip), serde_json::to_vec(&next).unwrap())
                        .unwrap();
                    Some(clip.clone())
                }
                "nonregular" => {
                    let _guard = crate::gc::lock_clip_mutations();
                    std::fs::remove_file(&clip).unwrap();
                    std::fs::create_dir(&clip).unwrap();
                    Some(clip.clone())
                }
                _ => panic!("unknown mutation"),
            };
            let before = current_clip.as_ref().map(|path| {
                (
                    std::fs::read(pending_path(path)).unwrap(),
                    std::fs::read(path.with_extension("markers.json")).unwrap(),
                )
            });
            let fetch = if outcome == "fetch_error" {
                Err("delayed test fetch failed".into())
            } else {
                let scores = if outcome == "empty" {
                    Vec::new()
                } else {
                    vec![serde_json::from_value(serde_json::json!({
                        "id": "score", "title": "Blue Zenith", "artist": "xi",
                        "difficulty": "Hard", "passed": true,
                        "started_at_unix": 101, "ended_at_unix": 120
                    }))
                    .unwrap()]
                };
                Ok(OsuRecentFetch {
                    user_id: "1".into(),
                    scores,
                    failed_count: 0,
                    started_at_count: 0,
                    ended_at_count: 0,
                    pagination_ceiling_reached: false,
                    username: None,
                })
            };
            fetch_tx.send(fetch).unwrap();
            let result = worker.await.unwrap();
            // A marker write can fail before another clip mutation wins the lock
            // for the worker's subsequent failure-journal update.
            crate::osu_enrichment::mark_pending_failed(&stale_job, "delayed marker write failed")
                .unwrap();
            if outcome == "fetch_error" {
                assert_eq!(result.unwrap_err(), "delayed test fetch failed");
            } else {
                assert!(
                    !result.unwrap().0,
                    "stale {mutation}/{outcome} must not report an update"
                );
            }
            if let (Some(path), Some((pending_before, markers_before))) = (current_clip, before) {
                assert_eq!(
                    std::fs::read(pending_path(&path)).unwrap(),
                    pending_before,
                    "stale {mutation}/{outcome} changed the pending record"
                );
                assert_eq!(
                    std::fs::read(path.with_extension("markers.json")).unwrap(),
                    markers_before,
                    "stale {mutation}/{outcome} changed the marker sidecar"
                );
            }
            if mutation == "deleted" {
                assert!(
                    !session.exists(),
                    "stale {outcome} resurrected the deleted session"
                );
            }
            if mutation == "renamed" {
                assert!(!clip.exists());
                assert!(!pending_path(&clip).exists());
                assert!(!clip.with_extension("markers.json").exists());
                let restarted = discover_pending(dir.path()).unwrap();
                assert_eq!(restarted.len(), 1);
                assert_eq!(
                    restarted[0].clip_path(),
                    session.join("renamed.mp4").canonicalize().unwrap()
                );
            }
        }
    }

    #[tokio::test]
    async fn stale_worker_does_not_resurrect_deleted_session() {
        delayed_worker("deleted").await;
    }

    #[tokio::test]
    async fn stale_worker_does_not_recreate_renamed_paths() {
        delayed_worker("renamed").await;
    }

    #[tokio::test]
    async fn stale_worker_does_not_overwrite_replacement_job() {
        delayed_worker("replaced").await;
    }

    #[tokio::test]
    async fn stale_worker_requires_a_regular_source_mp4() {
        delayed_worker("nonregular").await;
    }
}

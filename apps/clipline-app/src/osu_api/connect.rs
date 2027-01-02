//! "Connect with osu!": sign-in through Clipline's account helper.
//!
//! The helper holds the client secret of Clipline's osu! application. The app
//! opens it in the browser, gets the result back on a loopback port and keeps
//! the refresh token in Windows Credential Manager. Access tokens stay in
//! memory. Scores are fetched from osu! directly.

use std::time::Instant;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

use super::*;

const HELPER_ORIGIN: &str = "https://auth.clipline.cc";
const OSU_ORIGIN: &str = "https://osu.ppy.sh";
const ACCOUNT_CREDENTIALS: CredentialStore = CredentialStore::new("osu! sign-in");
/// A little longer than the helper allows, so its own message is seen first.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60 + 15);
/// How long the "Connect as ...?" question can stay open.
const CONFIRM_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Renewed early, so a token doesn't run out between two requests.
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

/// Held while connecting, refreshing or disconnecting. Two refreshes at once
/// would invalidate each other's refresh token.
static SESSION: tokio::sync::Mutex<Option<AccessToken>> = tokio::sync::Mutex::const_new(None);
static ATTEMPT: Mutex<Option<CancellationToken>> = Mutex::new(None);
static UNCONFIRMED: Mutex<Option<Unconfirmed>> = Mutex::new(None);

struct AccessToken {
    user_id: String,
    token: String,
    valid_until: Instant,
}

struct Unconfirmed {
    account: OsuAccount,
    tokens: Tokens,
    received: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OsuAccount {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OsuConnectionStatus {
    /// Whether the helper currently offers osu! sign-in.
    pub available: bool,
    pub account: Option<OsuAccount>,
    /// osu! no longer accepts the saved sign-in.
    pub expired: bool,
    /// A finished sign-in that still has to be confirmed.
    pub unconfirmed: Option<OsuAccount>,
    /// Whose scores are added to recordings, including with an own application.
    /// Here the ID can also be a user name.
    pub scores_from: Option<OsuAccount>,
    /// Recent recordings that don't say whose they are.
    pub unassigned: usize,
}

#[derive(Debug, Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: u64,
}

#[derive(Debug, PartialEq, Eq)]
enum HelperError {
    ReconnectRequired,
    Other(&'static str),
}

fn origin(variable: &str, default: &str) -> String {
    if cfg!(debug_assertions) {
        if let Ok(origin) = std::env::var(variable) {
            return origin;
        }
    }
    default.to_string()
}

fn helper_origin() -> String {
    origin("CLIPLINE_HELPER_ORIGIN", HELPER_ORIGIN)
}

pub(super) fn osu_origin() -> String {
    origin("CLIPLINE_OSU_ORIGIN", OSU_ORIGIN)
}

/// Starts with the prefix the uninstaller cleans up.
pub(super) fn account_target(user_id: &str) -> String {
    format!("{CREDENTIAL_PREFIX}:account:{user_id}")
}

#[crate::ipc::command]
pub async fn osu_connection_status(
    state: crate::ipc::State<'_, RuntimeState>,
    storage: crate::ipc::State<'_, StorageSettings>,
) -> Result<OsuConnectionStatus, String> {
    let settings = state.settings().osu;
    let media_root = storage.media_dir();
    let unassigned = crate::ipc::async_runtime::spawn_blocking(move || {
        crate::osu_enrichment::count_unassigned(&media_root)
    })
    .await
    .map_err(|error| format!("count osu! recordings: {error}"))?
    .unwrap_or(0);
    let account = connected_account(&settings);
    Ok(OsuConnectionStatus {
        // A connected account can always be disconnected, so don't ask then.
        available: account.is_some() && !settings.connection_expired || helper_offers_osu().await,
        scores_from: account.clone().or_else(|| {
            let id = settings.user.clone()?;
            let name = settings.last_connected_username.clone();
            Some(OsuAccount {
                name: name.unwrap_or_else(|| id.clone()),
                id,
            })
        }),
        unconfirmed: lock(&UNCONFIRMED)
            .as_ref()
            .filter(|waiting| waiting.received.elapsed() < CONFIRM_TIMEOUT)
            .map(|waiting| waiting.account.clone()),
        account,
        expired: settings.connection_expired,
        unassigned,
    })
}

fn connected_account(settings: &OsuApiSettings) -> Option<OsuAccount> {
    let id = settings.connected_user_id.clone()?;
    Some(OsuAccount {
        name: settings
            .connected_username
            .clone()
            .unwrap_or_else(|| id.clone()),
        id,
    })
}

async fn helper_offers_osu() -> bool {
    #[derive(Deserialize)]
    struct Providers {
        osu: bool,
    }

    let request = async {
        let response = crate::bounded_http::control_client()
            .ok()?
            .get(format!("{}/providers", helper_origin()))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        crate::bounded_http::response_json_limited::<Providers>(
            response,
            crate::bounded_http::ERROR_BODY_MAX_BYTES,
            "sign-in options",
        )
        .await
        .ok()
    };
    request.await.is_some_and(|providers| providers.osu)
}

/// Signs in through the browser and returns the account. Nothing is saved until
/// `osu_connect_confirm`.
#[crate::ipc::command]
pub async fn osu_connect() -> Result<OsuAccount, String> {
    let attempt = CancellationToken::new();
    if let Some(previous) = lock(&ATTEMPT).replace(attempt.clone()) {
        previous.cancel();
    }
    lock(&UNCONFIRMED).take();
    let (account, tokens) = tokio::select! {
        () = attempt.cancelled() => return Err("Cancelled.".into()),
        result = tokio::time::timeout(SIGN_IN_TIMEOUT, sign_in()) => {
            result.map_err(|_| "The sign-in took too long. Try again.")??
        }
    };
    // Cancelling between the last step and here must not leave a question open.
    let cancelled = {
        let mut unconfirmed = lock(&UNCONFIRMED);
        if attempt.is_cancelled() {
            Some(tokens)
        } else {
            *unconfirmed = Some(Unconfirmed {
                account: account.clone(),
                tokens,
                received: Instant::now(),
            });
            None
        }
    };
    if let Some(tokens) = cancelled {
        revoke(&tokens.access_token).await;
        return Err("Cancelled.".into());
    }
    Ok(account)
}

#[crate::ipc::command]
pub async fn osu_connect_cancel() {
    if let Some(attempt) = lock(&ATTEMPT).take() {
        attempt.cancel();
    }
    // The sign-in may have finished just before.
    let finished = lock(&UNCONFIRMED).take();
    if let Some(finished) = finished {
        revoke(&finished.tokens.access_token).await;
    }
}

/// Answers "Connect as ...?" for the account with this ID.
#[crate::ipc::command]
pub async fn osu_connect_confirm(
    app: AppHandle,
    state: crate::ipc::State<'_, RuntimeState>,
    storage: crate::ipc::State<'_, StorageSettings>,
    user_id: String,
    accept: bool,
) -> Result<(), String> {
    let Unconfirmed {
        account, tokens, ..
    } = lock(&UNCONFIRMED)
        .take_if(|waiting| waiting.account.id == user_id)
        .filter(|waiting| waiting.received.elapsed() < CONFIRM_TIMEOUT)
        .ok_or("This sign-in has expired. Connect again.")?;
    if !accept {
        revoke(&tokens.access_token).await;
        return Ok(());
    }
    let mut session = SESSION.lock().await;
    save_connection(&state, &account, &tokens.refresh_token)?;
    *session = Some(access_token_from(&account.id, &tokens));
    drop(session);
    clean_up(&state);
    fetch_scores(app, storage.media_dir());
    Ok(())
}

fn save_connection(
    state: &RuntimeState,
    account: &OsuAccount,
    refresh_token: &str,
) -> Result<(), String> {
    // A cleanup running now could delete the credential written here.
    let _credentials = OSU_CREDENTIAL_SETTINGS_LOCK
        .lock()
        .map_err(|_| "osu! credential lock poisoned")?;
    let previous = state.settings().osu.connected_user_id;
    let target = account_target(&account.id);
    ACCOUNT_CREDENTIALS.write(&target, &account.name, refresh_token)?;
    let saved = state.update_osu(|osu| {
        osu.connected_user_id = Some(account.id.clone());
        osu.connected_username = Some(account.name.clone());
        osu.connection_expired = false;
        osu.credential_cleanup_targets.retain(|old| *old != target);
        if let Some(previous) = previous.as_ref().filter(|id| **id != account.id) {
            osu.credential_cleanup_targets.push(account_target(previous));
        }
    });
    if let Err(error) = saved {
        // For the same account, this token replaced one that may be used up.
        if previous.as_ref() != Some(&account.id) {
            let _ = ACCOUNT_CREDENTIALS.delete_if_present(&target);
        }
        return Err(error);
    }
    Ok(())
}

#[crate::ipc::command]
pub async fn osu_disconnect(
    state: crate::ipc::State<'_, RuntimeState>,
) -> Result<(), String> {
    let mut session = SESSION.lock().await;
    let Some(user_id) = state.settings().osu.connected_user_id else {
        return Ok(());
    };
    let target = account_target(&user_id);
    let refresh_token = ACCOUNT_CREDENTIALS.read(&target).ok();
    // First here, then at osu!: if this can't be saved, the account stays
    // connected and needs its tokens.
    state.update_osu(|osu| {
        osu.connected_user_id = None;
        osu.connected_username = None;
        osu.connection_expired = false;
        osu.credential_cleanup_targets.push(target);
    })?;
    clean_up(&state);
    // Best effort, for example when offline.
    let token = match session
        .take()
        .filter(|session| session.is_valid_for(&user_id))
    {
        Some(session) => Some(session.token),
        None => match refresh_token {
            Some(refresh_token) => refresh(&refresh_token)
                .await
                .ok()
                .map(|tokens| tokens.access_token),
            None => None,
        },
    };
    if let Some(token) = token {
        revoke(&token).await;
    }
    Ok(())
}

/// The account whose sign-in expired, once. Asked for when a window is visible.
#[crate::ipc::command]
pub fn osu_take_expiry_notice(
    state: crate::ipc::State<'_, RuntimeState>,
) -> Result<Option<String>, String> {
    take_expiry_notice(&state, crate::settings::AppSettings::save)
}

fn take_expiry_notice(
    state: &RuntimeState,
    save: impl FnOnce(&crate::settings::AppSettings) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let osu = state.settings().osu;
    if !osu.connection_expired || osu.expiry_announced {
        return Ok(None);
    }
    state.update_osu_with(|osu| osu.expiry_announced = true, save)?;
    Ok(connected_account(&osu).map(|account| account.name))
}

/// Adds `account`, as shown to the player, to recent recordings that have none.
#[crate::ipc::command]
pub async fn osu_assign_recordings(
    app: AppHandle,
    state: crate::ipc::State<'_, RuntimeState>,
    storage: crate::ipc::State<'_, StorageSettings>,
    account: String,
) -> Result<usize, String> {
    if state.settings().osu.account() != Some(&account) {
        return Err("The osu! account was changed. Nothing was added.".into());
    }
    let media_root = storage.media_dir();
    let root = media_root.clone();
    let assigned = crate::ipc::async_runtime::spawn_blocking(move || {
        crate::osu_enrichment::assign_account(&root, &account)
    })
    .await
    .map_err(|error| format!("assign osu! recordings: {error}"))??;
    fetch_scores(app, media_root);
    Ok(assigned)
}

pub(super) fn clean_up(state: &RuntimeState) {
    let _credentials = OSU_CREDENTIAL_SETTINGS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Err(error) = reconcile_osu_credential_cleanup(state) {
        tracing::warn!(event = "osu_old_credential_reconcile_failed", error = %error);
    }
}

fn fetch_scores(app: AppHandle, media_root: PathBuf) {
    crate::ipc::async_runtime::spawn(async move {
        if let Err(error) = retry_pending_enrichment(&app, media_root).await {
            tracing::warn!(event = "osu_enrichment_retry_failed", error = %error);
        }
    });
}

/// An access token for the connected account, renewed if needed.
pub(super) async fn access_token(state: &RuntimeState, user_id: &str) -> Result<String, String> {
    let mut session = SESSION.lock().await;
    // The account may have changed while this waited for its turn.
    if state.settings().osu.connected_user_id.as_deref() != Some(user_id) {
        return Err("The osu! account was changed.".into());
    }
    if let Some(session) = session
        .as_ref()
        .filter(|session| session.is_valid_for(user_id))
    {
        return Ok(session.token.clone());
    }
    *session = None;
    let target = account_target(user_id);
    // A failed read can work again later. Only a missing one is final.
    let refreshed = match ACCOUNT_CREDENTIALS.read_if_present(&target)? {
        Some(refresh_token) => refresh(&refresh_token).await,
        None => Err(HelperError::ReconnectRequired),
    };
    let tokens = match refreshed {
        Ok(tokens) => tokens,
        Err(HelperError::ReconnectRequired) => {
            state.update_osu(|osu| osu.connection_expired = true)?;
            return Err("The osu! sign-in has expired.".into());
        }
        Err(HelperError::Other(message)) => return Err(message.into()),
    };
    // Saved before anything else: osu! no longer accepts the old one, so this
    // must not be rolled back either.
    ACCOUNT_CREDENTIALS.write(&target, user_id, &tokens.refresh_token)?;
    let renewed = access_token_from(user_id, &tokens);
    let token = renewed.token.clone();
    *session = Some(renewed);
    Ok(token)
}

/// Makes the next request renew a token that osu! refused.
pub(super) async fn forget_access_token(token: &str) {
    let mut session = SESSION.lock().await;
    if session
        .as_ref()
        .is_some_and(|session| session.token == token)
    {
        *session = None;
    }
}

impl AccessToken {
    fn is_valid_for(&self, user_id: &str) -> bool {
        self.user_id == user_id && Instant::now() < self.valid_until
    }
}

fn access_token_from(user_id: &str, tokens: &Tokens) -> AccessToken {
    let lifetime = Duration::from_secs(tokens.expires_in.min(7 * 24 * 60 * 60));
    AccessToken {
        user_id: user_id.into(),
        token: tokens.access_token.clone(),
        valid_until: Instant::now() + lifetime.saturating_sub(EXPIRY_MARGIN),
    }
}

async fn sign_in() -> Result<(OsuAccount, Tokens), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|error| format!("prepare the osu! sign-in: {error}"))?;
    let port = listener
        .local_addr()
        .map_err(|error| format!("prepare the osu! sign-in: {error}"))?
        .port();
    let verifier = random_token()?;
    let path = random_token()?;
    let url = format!(
        "{}/connect/osu?port={port}&path={path}&challenge={}",
        helper_origin(),
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
    );
    crate::windows::open_with_shell(std::ffi::OsStr::new(&url), "osu! sign-in")?;
    let code = match wait_for_browser(listener, port, &path).await? {
        Returned::Code(code) => code,
        Returned::Denied => return Err("Cancelled on osu!'s page.".into()),
        Returned::Failed => return Err("osu! didn't complete the sign-in. Try again.".into()),
    };
    let tokens = ask_helper(
        "token",
        &serde_json::json!({ "code": code, "verifier": verifier }),
    )
    .await
    .map_err(|error| match error {
        HelperError::ReconnectRequired => "The sign-in has expired. Try again.",
        HelperError::Other(message) => message,
    })?;
    let account = own_account(&tokens.access_token).await?;
    Ok((account, tokens))
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("prepare the osu! sign-in: {error}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

async fn refresh(refresh_token: &str) -> Result<Tokens, HelperError> {
    ask_helper(
        "refresh",
        &serde_json::json!({ "refresh_token": refresh_token }),
    )
    .await
}

async fn ask_helper(action: &str, body: &serde_json::Value) -> Result<Tokens, HelperError> {
    let unreachable = HelperError::Other("Clipline's sign-in service can't be reached.");
    let Ok(client) = crate::bounded_http::control_client() else {
        return Err(unreachable);
    };
    let Ok(response) = client
        .post(format!("{}/{action}/osu", helper_origin()))
        .json(body)
        .send()
        .await
    else {
        return Err(unreachable);
    };
    let status = response.status();
    let Ok(body) = crate::bounded_http::response_json_limited::<serde_json::Value>(
        response,
        crate::bounded_http::ERROR_BODY_MAX_BYTES,
        "sign-in",
    )
    .await
    else {
        return Err(unreachable);
    };
    if status.is_success() {
        return serde_json::from_value(body).map_err(|_| unreachable);
    }
    Err(helper_error(body["error"].as_str().unwrap_or_default()))
}

fn helper_error(code: &str) -> HelperError {
    match code {
        "reconnect_required" => HelperError::ReconnectRequired,
        "sign_in_invalid" => HelperError::Other("The sign-in has expired. Try again."),
        "busy" => HelperError::Other("Too many sign-ins right now. Try again in a minute."),
        "not_available" => HelperError::Other("Connecting with osu! isn't available right now."),
        _ => HelperError::Other("osu! can't be reached right now. Try again later."),
    }
}

async fn own_account(token: &str) -> Result<OsuAccount, String> {
    #[derive(Deserialize)]
    struct OwnData {
        id: u64,
        username: String,
    }

    let response = crate::bounded_http::control_client()?
        .get(format!("{}/api/v2/me/{OSU_RECENT_MODE}", osu_origin()))
        .bearer_auth(token)
        .header("x-api-version", OSU_API_VERSION)
        .send()
        .await
        .map_err(|_| "osu! can't be reached right now. Try again later.")?;
    let status = response.status();
    let own: OwnData = osu_json_response(response, status, "read the osu! account").await?;
    Ok(OsuAccount {
        id: own.id.to_string(),
        name: own.username,
    })
}

async fn revoke(token: &str) {
    let Ok(client) = crate::bounded_http::control_client() else {
        return;
    };
    let result = client
        .delete(format!("{}/api/v2/oauth/tokens/current", osu_origin()))
        .bearer_auth(token)
        .send()
        .await;
    if !result.is_ok_and(|response| response.status().is_success()) {
        tracing::warn!(event = "osu_revoke_failed");
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Returned {
    Code(String),
    Denied,
    Failed,
}

/// Waits until the browser comes back to our address. Other requests, such as
/// connections a browser opens ahead of time, don't hold it up.
async fn wait_for_browser(
    listener: TcpListener,
    port: u16,
    path: &str,
) -> Result<Returned, String> {
    let (sender, mut receiver) = mpsc::channel(1);
    let path: std::sync::Arc<str> = path.into();
    loop {
        tokio::select! {
            Some(returned) = receiver.recv() => return Ok(returned),
            accepted = listener.accept() => {
                let (stream, _) = accepted
                    .map_err(|error| format!("wait for the osu! sign-in: {error}"))?;
                let sender = sender.clone();
                let path = path.clone();
                tokio::spawn(async move {
                    let answer = answer_browser(stream, port, &path);
                    if let Ok(Some(returned)) = tokio::time::timeout(REQUEST_TIMEOUT, answer).await {
                        let _ = sender.send(returned).await;
                    }
                });
            }
        }
    }
}

async fn answer_browser(mut stream: TcpStream, port: u16, path: &str) -> Option<Returned> {
    let mut request = Vec::new();
    while !request.windows(4).any(|end| end == b"\r\n\r\n") {
        if request.len() >= MAX_REQUEST_BYTES || stream.read_buf(&mut request).await.ok()? == 0 {
            return None;
        }
    }
    let returned = parse_return(&request, port, path);
    let (status, title, text) = match &returned {
        Some(Returned::Code(_)) => (
            "200 OK",
            "Almost done",
            "Go back to Clipline and confirm your account. You can close this window.",
        ),
        Some(_) => (
            "200 OK",
            "Not connected",
            "Go back to Clipline to try again. You can close this window.",
        ),
        None => ("404 Not Found", "Not found", ""),
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>{title} · Clipline</title>\
         <style>body{{font:16px system-ui;background:#14110d;color:#f2ece0;max-width:32rem;\
         margin:20vh auto;padding:0 1.5rem}}</style><h1>{title}</h1><p>{text}</p></html>"
    );
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    // The sign-in counts even if the browser doesn't wait for the page.
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
    returned
}

fn parse_return(request: &[u8], port: u16, path: &str) -> Option<Returned> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut headers);
    parsed.parse(request).ok()?.is_complete().then_some(())?;
    let host = format!("127.0.0.1:{port}");
    let mut hosts = parsed
        .headers
        .iter()
        .filter(|header| header.name.eq_ignore_ascii_case("host"));
    if parsed.method != Some("GET")
        || hosts.next()?.value != host.as_bytes()
        || hosts.next().is_some()
    {
        return None;
    }
    let url = reqwest::Url::parse(&format!("http://{host}{}", parsed.path?)).ok()?;
    if url.path().strip_prefix('/') != Some(path) {
        return None;
    }
    let mut query = url.query_pairs();
    let (key, value) = query.next()?;
    if query.next().is_some() {
        return None;
    }
    match (key.as_ref(), value.as_ref()) {
        ("code", code) if !code.is_empty() => Some(Returned::Code(code.to_string())),
        ("error", "denied") => Some(Returned::Denied),
        ("error", _) => Some(Returned::Failed),
        _ => None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(line: &str, host: &str) -> Vec<u8> {
        format!("{line} HTTP/1.1\r\nHost: {host}\r\n\r\n").into_bytes()
    }

    #[test]
    fn only_our_own_address_ends_the_wait() {
        let parse = |line: &str, host: &str| parse_return(&request(line, host), 50123, "secret");
        let here = "127.0.0.1:50123";
        assert_eq!(
            parse("GET /secret?code=abc", here),
            Some(Returned::Code("abc".into()))
        );
        assert_eq!(parse("GET /secret?error=denied", here), Some(Returned::Denied));
        assert_eq!(parse("GET /secret?error=failed", here), Some(Returned::Failed));
        for (line, host) in [
            ("GET /favicon.ico", here),
            ("GET /other?code=abc", here),
            ("GET /secret", here),
            ("GET /secret?code=", here),
            ("GET /secret?code=a&code=b", here),
            ("POST /secret?code=abc", here),
            ("GET /secret?code=abc", "evil.example:50123"),
            ("GET /secret?code=abc", "localhost:50123"),
        ] {
            assert_eq!(parse(line, host), None, "{line} {host}");
        }
    }

    #[tokio::test]
    async fn an_idle_connection_does_not_hold_up_the_sign_in() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let waiting = tokio::spawn(async move { wait_for_browser(listener, port, "secret").await });
        let host = format!("127.0.0.1:{port}");
        for (line, status) in [
            ("GET /favicon.ico", "HTTP/1.1 404"),
            ("GET /secret?code=abc", "HTTP/1.1 200"),
        ] {
            let mut browser = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            browser.write_all(&request(line, &host)).await.unwrap();
            let mut page = String::new();
            browser.read_to_string(&mut page).await.unwrap();
            assert!(page.starts_with(status), "{page}");
            assert!(!page.contains("abc"));
        }
        let returned = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("finishes despite the idle connection");
        assert_eq!(returned.unwrap().unwrap(), Returned::Code("abc".into()));
    }

    #[test]
    fn only_a_refused_sign_in_asks_to_connect_again() {
        assert_eq!(
            helper_error("reconnect_required"),
            HelperError::ReconnectRequired
        );
        for code in ["busy", "provider_unavailable", "not_available", "", "new_code"] {
            assert!(matches!(helper_error(code), HelperError::Other(_)), "{code}");
        }
    }

    #[test]
    fn an_expired_sign_in_is_announced_once_each_time() {
        let state = RuntimeState::new(crate::settings::AppSettings::default(), None);
        let take = || take_expiry_notice(&state, |_| Ok(())).unwrap();
        let set = |expired: bool| {
            state
                .update_osu_with(
                    |osu| {
                        osu.connected_user_id = Some("7".into());
                        osu.connected_username = Some("Dain".into());
                        osu.connection_expired = expired;
                    },
                    |_| Ok(()),
                )
                .unwrap();
        };
        set(false);
        assert_eq!(take(), None);
        set(true);
        assert_eq!(take().as_deref(), Some("Dain"));
        assert_eq!(take(), None);
        set(false);
        set(true);
        assert_eq!(take().as_deref(), Some("Dain"), "expired again after reconnecting");
    }

    #[test]
    fn the_uninstaller_finds_the_saved_sign_in() {
        assert!(account_target("3426414").starts_with("Clipline osu!:"));
    }
}

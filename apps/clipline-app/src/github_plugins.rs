//! Developer Mode **Install from GitHub** engine: strict repository URL parsing,
//! SHA-pinned GitHub resolution, in-memory allowlist zip extraction, content
//! hashing, and content-addressed versioned storage.
//!
//! Security boundary:
//! - Only `https://github.com/<owner>/<repo>` (or `owner/repo` shorthand) is
//!   accepted; non-HTTPS, foreign hosts, userinfo, query/fragment, traversal,
//!   and extra path segments are rejected before any network I/O happens.
//! - Resolution pins an immutable 40-hex commit SHA (`/commits/{tag|branch}`)
//!   and downloads the zipball strictly by that SHA, so a moved tag can never
//!   change what the user reviewed. Redirects are followed manually (max 3
//!   hops) on a `Policy::none()` + `no_proxy()` client and are only allowed
//!   between the two fixed GitHub origins. Test endpoint overrides are
//!   `#[cfg(test)]`-only and unreachable from commands, settings, or env.
//! - The archive is opened in memory. Only the single wrapper directory is
//!   stripped, duplicate/symlink/traversal entries are rejected, and only the
//!   manifest allowlist is decompressed with counted reads (`take(limit + 1)`)
//!   that never trust declared uncompressed sizes.
//! - `content_sha256` covers the canonical manifest + entry + sorted asset
//!   bytes, so the same package always maps to the same `<sha12>` directory and
//!   startup hydration can detect on-disk tampering.
//! - Nothing here derives a filesystem path from an archive entry name: the
//!   writer only ever joins validated manifest paths under
//!   `plugins/<producer_id>/<sha12>/` and verifies every byte it wrote.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clipline_plugin_protocol::{
    normalize_assets_subtree_path, normalize_relative_asset_path, HostPresentationCapabilities,
    PluginTrust, WorkerPluginManifest, MAX_BUNDLE_BYTES,
};
use clipline_storage::is_link_or_reparse_point;
use reqwest::{header::HeaderMap, StatusCode, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::bounded_http::{response_bytes_limited, ERROR_BODY_MAX_BYTES};
use crate::plugin_assets::{
    canonicalize_verified_root, read_verified_bytes_under_root, validate_raster_bytes,
    MAX_PLUGIN_ASSET_BYTES, MAX_PLUGIN_ASSET_COUNT, MAX_PLUGIN_AGGREGATE_ASSET_BYTES,
    MAX_PLUGIN_MANIFEST_BYTES,
};

/// Hard cap on the downloaded zipball (`bounded_http::response_bytes_limited`).
pub(crate) const MAX_PLUGIN_ZIP_BYTES: usize = 10 * 1024 * 1024;
/// Generous central-directory cap so real repositories with `README.md`,
/// `fixtures/`, and `.github/` are never rejected, while decompression-bomb
/// archives stay bounded.
const MAX_ARCHIVE_CENTRAL_DIR_ENTRIES: usize = 4096;
/// `zip` entry-name cap; GitHub wrapper prefixes plus repository paths are far
/// shorter than this.
const MAX_ARCHIVE_ENTRY_NAME_LEN: usize = 1024;
/// Entry JS cap, matching the local-folder loader (`MAX_BUNDLE_BYTES`).
pub(crate) const MAX_TRANSFORM_JS_BYTES: usize = MAX_BUNDLE_BYTES;
/// GitHub JSON payload cap (repository/release/commit metadata).
const MAX_GITHUB_JSON_BYTES: usize = 1024 * 1024;
const GITHUB_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECT_HOPS: usize = 3;
const MAX_REPO_URL_INPUT_LEN: usize = 256;
const MAX_GIT_REF_LEN: usize = 255;
const GITHUB_USER_AGENT: &str = "Clipline";
const GITHUB_HOST: &str = "github.com";
const GITHUB_WEB_BASE: &str = "https://github.com";
const GITHUB_API_BASE: &str = "https://api.github.com";
const GITHUB_CODELOAD_BASE: &str = "https://codeload.github.com";
const MANIFEST_FILE_NAME: &str = "clipline-plugin.json";
const CONTENT_HASH_DOMAIN: &[u8] = b"clipline-plugin-v1\0";
const GIT_LFS_POINTER_PREFIX: &str = "version https://git-lfs.github.com/spec/v1";
const SYMLINK_FILE_TYPE: u32 = 0o120000;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const VERSION_DIR_NAME_LEN: usize = 12;

/// Typed, user-facing failures for the Developer Mode GitHub install path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GithubPluginError {
    InvalidUrl(String),
    NotFoundOrPrivate {
        repo: String,
    },
    RateLimited {
        reset_unix: Option<u64>,
    },
    EmptyRepository {
        repo: String,
    },
    DisallowedRedirect {
        url: String,
    },
    TooManyRedirects,
    OversizeArchive {
        limit_bytes: usize,
    },
    OversizeFile {
        path: String,
        limit_bytes: usize,
    },
    MissingManifest,
    GitLfsPointerAsset {
        path: String,
    },
    UnsafeArchive(String),
    InvalidPlugin(String),
    Network(String),
    Io(String),
}

impl std::fmt::Display for GithubPluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUrl(reason) => write!(
                f,
                "Enter a GitHub repository URL such as https://github.com/owner/repo ({reason})"
            ),
            Self::NotFoundOrPrivate { repo } => write!(
                f,
                "{repo} was not found on GitHub, or the repository is private"
            ),
            Self::RateLimited {
                reset_unix: Some(reset),
            } => write!(
                f,
                "GitHub rate limit reached; try again after {reset} (unix time)"
            ),
            Self::RateLimited { reset_unix: None } => {
                write!(f, "GitHub rate limit reached; try again later")
            }
            Self::EmptyRepository { repo } => {
                write!(f, "{repo} is an empty repository with no commits")
            }
            Self::DisallowedRedirect { url } => {
                write!(f, "GitHub redirected to a disallowed location: {url}")
            }
            Self::TooManyRedirects => write!(f, "GitHub returned too many redirects"),
            Self::OversizeArchive { limit_bytes } => write!(
                f,
                "The plugin archive is larger than the {limit_bytes}-byte download limit"
            ),
            Self::OversizeFile {
                path,
                limit_bytes,
            } => write!(
                f,
                "The plugin archive file {path} is larger than the {limit_bytes}-byte limit"
            ),
            Self::MissingManifest => write!(
                f,
                "The repository has no root {MANIFEST_FILE_NAME}; it is not a Clipline plugin"
            ),
            Self::GitLfsPointerAsset { path } => write!(
                f,
                "{path} is a Git LFS pointer instead of the image itself; commit the real image file"
            ),
            Self::UnsafeArchive(reason) => {
                write!(f, "The plugin archive is not safe to extract: {reason}")
            }
            Self::InvalidPlugin(reason) => write!(f, "The plugin package is invalid: {reason}"),
            Self::Network(reason) => write!(f, "The GitHub request failed: {reason}"),
            Self::Io(reason) => write!(f, "The plugin files could not be stored: {reason}"),
        }
    }
}

/// A validated `owner/repo` pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GithubRepoSpec {
    owner: String,
    repo: String,
}

impl GithubRepoSpec {
    /// Canonical `owner/repo` identity reported by (and compared against) the
    /// GitHub API.
    pub(crate) fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// Canonical public web URL for this repository.
    #[cfg(test)]
    pub(crate) fn source_url(&self) -> String {
        format!("{GITHUB_WEB_BASE}/{}", self.full_name())
    }
}

/// Strict GitHub repository URL parser.
///
/// Accepts `https://github.com/<owner>/<repo>` (optional trailing `/` and `.git`
/// suffix) or the `<owner>/<repo>` shorthand. Rejects non-HTTPS schemes, foreign
/// hosts, userinfo (`@`), query (`?`), fragment (`#`), whitespace, extra path
/// segments, and traversal segments.
pub(crate) fn parse_github_repo_url(raw: &str) -> Result<GithubRepoSpec, GithubPluginError> {
    if raw.is_empty() || raw.len() > MAX_REPO_URL_INPUT_LEN {
        return Err(GithubPluginError::InvalidUrl(
            "the URL is empty or too long".into(),
        ));
    }
    if raw
        .bytes()
        .any(|byte| byte.is_ascii_whitespace() || byte < 0x20 || byte == 0x7f)
    {
        return Err(GithubPluginError::InvalidUrl(
            "the URL contains whitespace or control characters".into(),
        ));
    }

    let owner_repo = match raw.split_once("://") {
        Some((scheme, rest)) => {
            if !scheme.eq_ignore_ascii_case("https") {
                return Err(GithubPluginError::InvalidUrl(format!(
                    "the {scheme}:// scheme is not allowed; use https://"
                )));
            }
            let (authority, path) = match rest.find('/') {
                Some(index) => (&rest[..index], &rest[index + 1..]),
                None => (rest, ""),
            };
            if !authority.eq_ignore_ascii_case(GITHUB_HOST) {
                return Err(GithubPluginError::InvalidUrl(format!(
                    "{authority:?} is not {GITHUB_HOST}"
                )));
            }
            path
        }
        None => raw,
    };

    parse_owner_repo_path(owner_repo)
}

fn parse_owner_repo_path(path: &str) -> Result<GithubRepoSpec, GithubPluginError> {
    if path.is_empty() {
        return Err(GithubPluginError::InvalidUrl(
            "the URL is missing an owner and repository".into(),
        ));
    }
    if path.contains('?') || path.contains('#') {
        return Err(GithubPluginError::InvalidUrl(
            "query strings and fragments are not allowed".into(),
        ));
    }
    if path.contains('@') {
        return Err(GithubPluginError::InvalidUrl(
            "userinfo (`@`) is not allowed".into(),
        ));
    }
    if path.contains('\\') {
        return Err(GithubPluginError::InvalidUrl(
            "backslash path separators are not allowed".into(),
        ));
    }
    if path.contains(':') {
        return Err(GithubPluginError::InvalidUrl(
            "`:` is not allowed in a repository URL".into(),
        ));
    }

    let path = path.strip_suffix('/').unwrap_or(path);
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut segments = path.split('/');
    let owner = segments.next().unwrap_or_default();
    let Some(repo) = segments.next() else {
        return Err(GithubPluginError::InvalidUrl(
            "the URL must contain both an owner and a repository".into(),
        ));
    };
    if segments.next().is_some() {
        return Err(GithubPluginError::InvalidUrl(
            "extra path segments are not allowed; link the repository root".into(),
        ));
    }
    if !valid_owner(owner) {
        return Err(GithubPluginError::InvalidUrl(format!(
            "{owner:?} is not a valid GitHub owner"
        )));
    }
    if !valid_repo(repo) {
        return Err(GithubPluginError::InvalidUrl(format!(
            "{repo:?} is not a valid GitHub repository name"
        )));
    }
    Ok(GithubRepoSpec {
        owner: owner.to_string(),
        repo: repo.to_string(),
    })
}

/// `^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$`
fn valid_owner(owner: &str) -> bool {
    let bytes = owner.as_bytes();
    if bytes.is_empty() || bytes.len() > 39 || !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

/// `^[A-Za-z0-9._-]{1,100}$`, rejecting `.` and `..`.
fn valid_repo(repo: &str) -> bool {
    if repo.is_empty() || repo.len() > 100 || repo == "." || repo == ".." {
        return false;
    }
    repo.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Fully validated, immutable in-memory plugin content read from an archive.
#[derive(Debug, Clone)]
pub(crate) struct ExtractedPluginContent {
    pub(crate) manifest_bytes: Vec<u8>,
    pub(crate) entry_rel_path: String,
    pub(crate) entry_bytes: Vec<u8>,
    pub(crate) asset_files: BTreeMap<String, Vec<u8>>,
    pub(crate) manifest: WorkerPluginManifest,
    pub(crate) content_sha256: String,
}

/// Immutable staged GitHub plugin candidate held in memory until the user
/// approves it (zero stage→approve TOCTOU on disk).
#[derive(Debug, Clone)]
pub(crate) struct StagedGithubPluginPackage {
    pub(crate) repo_id: u64,
    pub(crate) full_name: String,
    pub(crate) source_url: String,
    pub(crate) installed_ref: String,
    pub(crate) is_release_tag: bool,
    pub(crate) commit_sha: String,
    pub(crate) content_sha256: String,
    pub(crate) manifest_bytes: Vec<u8>,
    pub(crate) entry_rel_path: String,
    pub(crate) entry_bytes: Vec<u8>,
    pub(crate) asset_files: BTreeMap<String, Vec<u8>>,
    pub(crate) manifest: WorkerPluginManifest,
}

impl StagedGithubPluginPackage {
    pub(crate) fn producer_id(&self) -> &str {
        &self.manifest.id
    }

    /// Content-addressed storage directory name (`<sha12>`).
    pub(crate) fn version_dir(&self) -> String {
        version_dir_name(&self.commit_sha, &self.content_sha256)
    }
}

#[derive(Debug, Deserialize)]
struct GithubRepoJson {
    id: u64,
    full_name: String,
    default_branch: String,
}

#[derive(Debug, Deserialize)]
struct GithubReleaseJson {
    tag_name: String,
}

#[derive(Debug, Deserialize)]
struct GithubCommitJson {
    sha: String,
}

/// Resolve the pinned commit of an already-parsed repository, download the
/// zipball by SHA, and return the allowlist-extracted candidate.
///
/// The endpoint bases are hardcoded here; nothing in `settings.json`, commands,
/// or the environment can point this client somewhere else.
pub(crate) async fn resolve_and_stage_github_plugin(
    spec: &GithubRepoSpec,
) -> Result<StagedGithubPluginPackage, GithubPluginError> {
    resolve_and_stage_with_bases(spec, GITHUB_API_BASE, GITHUB_CODELOAD_BASE).await
}

async fn resolve_and_stage_with_bases(
    spec: &GithubRepoSpec,
    api_base: &str,
    codeload_base: &str,
) -> Result<StagedGithubPluginPackage, GithubPluginError> {
    let origins = GithubOrigins::new(api_base, codeload_base)?;
    let client = github_client()?;
    let requested = spec.full_name();

    let repo_json: GithubRepoJson = get_json_required(
        &client,
        &origins,
        &origins.api_url(&spec.owner, &spec.repo, ""),
        &requested,
        "GitHub repository",
    )
    .await?;
    if repo_json.id == 0 {
        return Err(GithubPluginError::Network(
            "GitHub returned repository id 0".into(),
        ));
    }
    let full_name = normalize_full_name(&repo_json.full_name).ok_or_else(|| {
        GithubPluginError::Network(format!(
            "GitHub returned an unexpected repository name {:?}",
            repo_json.full_name
        ))
    })?;

    let latest_release = get_optional_json::<GithubReleaseJson>(
        &client,
        &origins,
        &origins.api_url(&spec.owner, &spec.repo, "/releases/latest"),
        &requested,
        "GitHub latest release",
    )
    .await?;

    // `/releases/latest` has no commit SHA: resolve the tag (or, when the repo
    // has no published release, the default branch) to an immutable commit.
    let (installed_ref, is_release_tag) = match latest_release {
        Some(release) => (release.tag_name, true),
        None => (repo_json.default_branch, false),
    };
    let commit_ref = encode_git_ref(&installed_ref)?;
    let commit: GithubCommitJson = get_json_required(
        &client,
        &origins,
        &origins.api_url(&spec.owner, &spec.repo, &format!("/commits/{commit_ref}")),
        &requested,
        "GitHub commit",
    )
    .await?;
    let commit_sha = validate_commit_sha(&commit.sha)?;

    let zip_url = format!(
        "{}/{}/{}/zip/{commit_sha}",
        origins.codeload.as_str().trim_end_matches('/'),
        spec.owner,
        spec.repo
    );
    let response = get_with_manual_redirects(&client, &origins, &zip_url).await?;
    if !response.status().is_success() {
        return Err(github_error_for_status(response, &requested).await);
    }
    let archive_bytes = read_archive_bytes(response).await?;
    let ExtractedPluginContent {
        manifest_bytes,
        entry_rel_path,
        entry_bytes,
        asset_files,
        manifest,
        content_sha256,
    } = extract_plugin_from_zip_bytes(&archive_bytes)?;

    Ok(StagedGithubPluginPackage {
        repo_id: repo_json.id,
        source_url: format!("{GITHUB_WEB_BASE}/{full_name}"),
        full_name,
        installed_ref,
        is_release_tag,
        commit_sha,
        content_sha256,
        manifest_bytes,
        entry_rel_path,
        entry_bytes,
        asset_files,
        manifest,
    })
}

pub(crate) fn normalize_full_name(raw: &str) -> Option<String> {
    let (owner, repo) = raw.split_once('/')?;
    if valid_owner(owner) && valid_repo(repo) {
        Some(format!("{owner}/{repo}"))
    } else {
        None
    }
}

/// The two origins Clipline will ever contact for a plugin install. Redirects
/// are validated against exactly these `(scheme, host, port)` triples.
struct GithubOrigins {
    api: Url,
    codeload: Url,
}

impl GithubOrigins {
    fn new(api_base: &str, codeload_base: &str) -> Result<Self, GithubPluginError> {
        let parse = |base: &str, label: &str| {
            Url::parse(base).map_err(|error| {
                GithubPluginError::Network(format!("invalid {label} endpoint {base:?}: {error}"))
            })
        };
        Ok(Self {
            api: parse(api_base, "GitHub API")?,
            codeload: parse(codeload_base, "GitHub codeload")?,
        })
    }

    fn allows(&self, target: &Url) -> bool {
        same_origin(target, &self.api) || same_origin(target, &self.codeload)
    }

    fn api_url(&self, owner: &str, repo: &str, suffix: &str) -> String {
        format!(
            "{}/repos/{owner}/{repo}{suffix}",
            self.api.as_str().trim_end_matches('/')
        )
    }
}

fn same_origin(candidate: &Url, base: &Url) -> bool {
    candidate.scheme() == base.scheme()
        && candidate.host_str() == base.host_str()
        && candidate.port_or_known_default() == base.port_or_known_default()
}

fn github_client() -> Result<reqwest::Client, GithubPluginError> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .referer(false)
        .timeout(GITHUB_REQUEST_TIMEOUT)
        .user_agent(GITHUB_USER_AGENT)
        .build()
        .map_err(|error| GithubPluginError::Network(format!("build GitHub client: {error}")))
}

/// Issue a GET and follow at most [`MAX_REDIRECT_HOPS`] redirects by hand,
/// rejecting every hop that leaves the two allowlisted GitHub origins.
async fn get_with_manual_redirects(
    client: &reqwest::Client,
    origins: &GithubOrigins,
    url: &str,
) -> Result<reqwest::Response, GithubPluginError> {
    let mut current = Url::parse(url).map_err(|error| {
        GithubPluginError::Network(format!("invalid GitHub URL {url:?}: {error}"))
    })?;
    if !origins.allows(&current) {
        return Err(GithubPluginError::DisallowedRedirect {
            url: current.to_string(),
        });
    }

    let mut hops = 0usize;
    loop {
        let response = client
            .get(current.clone())
            .send()
            .await
            .map_err(|error| GithubPluginError::Network(format!("GET {current}: {error}")))?;
        if !response.status().is_redirection() {
            return Ok(response);
        }

        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let Some(location) = location else {
            return Err(GithubPluginError::Network(format!(
                "GitHub returned a {} redirect without a Location header",
                response.status()
            )));
        };
        let target = current.join(&location).map_err(|_| {
            GithubPluginError::DisallowedRedirect {
                url: location.clone(),
            }
        })?;
        if !origins.allows(&target) {
            return Err(GithubPluginError::DisallowedRedirect {
                url: target.to_string(),
            });
        }
        if hops >= MAX_REDIRECT_HOPS {
            return Err(GithubPluginError::TooManyRedirects);
        }
        hops += 1;
        current = target;
    }
}

async fn get_json_required<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    origins: &GithubOrigins,
    url: &str,
    repo: &str,
    context: &str,
) -> Result<T, GithubPluginError> {
    let response = get_with_manual_redirects(client, origins, url).await?;
    if !response.status().is_success() {
        return Err(github_error_for_status(response, repo).await);
    }
    parse_json_body(response, context).await
}

/// `None` when GitHub reports 404 (e.g. a repository with no published
/// release); every other non-success status becomes a typed error.
async fn get_optional_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    origins: &GithubOrigins,
    url: &str,
    repo: &str,
    context: &str,
) -> Result<Option<T>, GithubPluginError> {
    let response = get_with_manual_redirects(client, origins, url).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(github_error_for_status(response, repo).await);
    }
    parse_json_body(response, context).await.map(Some)
}

async fn parse_json_body<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    context: &str,
) -> Result<T, GithubPluginError> {
    let bytes = response_bytes_limited(response, MAX_GITHUB_JSON_BYTES, context)
        .await
        .map_err(GithubPluginError::Network)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| GithubPluginError::Network(format!("parse {context}: {error}")))
}

async fn github_error_for_status(response: reqwest::Response, repo: &str) -> GithubPluginError {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response_bytes_limited(response, ERROR_BODY_MAX_BYTES, "GitHub error")
        .await
        .unwrap_or_default();
    let detail = serde_json::from_slice::<serde_json::Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .get("message")
                .and_then(|message| message.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| String::from_utf8_lossy(&body).trim().to_string());

    match status {
        StatusCode::NOT_FOUND => GithubPluginError::NotFoundOrPrivate {
            repo: repo.to_string(),
        },
        StatusCode::CONFLICT => GithubPluginError::EmptyRepository {
            repo: repo.to_string(),
        },
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => {
            rate_limit_error(&headers, &detail).unwrap_or(GithubPluginError::NotFoundOrPrivate {
                repo: repo.to_string(),
            })
        }
        _ => {
            if detail.is_empty() {
                GithubPluginError::Network(format!("GitHub returned {status}"))
            } else {
                GithubPluginError::Network(format!("GitHub returned {status}: {detail}"))
            }
        }
    }
}

fn rate_limit_error(headers: &HeaderMap, detail: &str) -> Option<GithubPluginError> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
    };
    let exhausted = header("x-ratelimit-remaining") == Some("0");
    let retry_after = header("retry-after").is_some();
    let reset_unix = header("x-ratelimit-reset").and_then(|value| value.parse::<u64>().ok());
    let mentions_rate_limit = detail.to_ascii_lowercase().contains("rate limit");
    if !(exhausted || retry_after || reset_unix.is_some() || mentions_rate_limit) {
        return None;
    }
    Some(GithubPluginError::RateLimited { reset_unix })
}

async fn read_archive_bytes(
    response: reqwest::Response,
) -> Result<Vec<u8>, GithubPluginError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_PLUGIN_ZIP_BYTES as u64)
    {
        return Err(GithubPluginError::OversizeArchive {
            limit_bytes: MAX_PLUGIN_ZIP_BYTES,
        });
    }
    response_bytes_limited(response, MAX_PLUGIN_ZIP_BYTES, "GitHub plugin archive")
        .await
        .map_err(|error| {
            if error.contains("too large") {
                GithubPluginError::OversizeArchive {
                    limit_bytes: MAX_PLUGIN_ZIP_BYTES,
                }
            } else {
                GithubPluginError::Network(error)
            }
        })
}

/// Validate a pinned commit SHA: strictly 40 ASCII hex characters.
fn validate_commit_sha(sha: &str) -> Result<String, GithubPluginError> {
    let trimmed = sha.trim();
    if trimmed.len() != 40 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GithubPluginError::InvalidPlugin(format!(
            "GitHub returned {sha:?} instead of a pinned 40-character commit SHA"
        )));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// Validate and percent-encode a git ref (release tag or branch name) for use
/// as a single `/commits/{ref}` path segment.
fn encode_git_ref(reference: &str) -> Result<String, GithubPluginError> {
    let unsafe_ref = || {
        GithubPluginError::InvalidPlugin(format!(
            "GitHub returned an unusable release or branch reference {reference:?}"
        ))
    };
    if reference.is_empty()
        || reference.len() > MAX_GIT_REF_LEN
        || reference.starts_with('/')
        || reference.ends_with('/')
        || reference
            .bytes()
            .any(|byte| byte < 0x20 || byte == 0x7f)
    {
        return Err(unsafe_ref());
    }
    if reference
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(unsafe_ref());
    }
    Ok(percent_encode_ref(reference))
}

/// Percent-encode every byte outside the RFC 3986 unreserved set (uppercase
/// hex), so tags like `release/1.0.0 beta` become one safe path segment.
fn percent_encode_ref(raw: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    encoded
}

/// Open a zipball **in memory**, strip the single GitHub wrapper directory, and
/// decompress only the manifest allowlist with counted reads.
pub(crate) fn extract_plugin_from_zip_bytes(
    bytes: &[u8],
) -> Result<ExtractedPluginContent, GithubPluginError> {
    if bytes.is_empty() {
        return Err(GithubPluginError::UnsafeArchive("the archive is empty".into()));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|error| GithubPluginError::UnsafeArchive(format!("invalid zip archive: {error}")))?;
    if archive.is_empty() {
        return Err(GithubPluginError::UnsafeArchive(
            "the archive declares no entries".into(),
        ));
    }
    if archive.len() > MAX_ARCHIVE_CENTRAL_DIR_ENTRIES {
        return Err(GithubPluginError::UnsafeArchive(format!(
            "the archive declares {} entries, above the {MAX_ARCHIVE_CENTRAL_DIR_ENTRIES}-entry limit",
            archive.len()
        )));
    }
    // `ZipArchive` collapses exact duplicate names into one entry, so the
    // central-directory flag is the only place a duplicate stays observable.
    if archive.has_duplicate_names() {
        return Err(GithubPluginError::UnsafeArchive(
            "the archive contains duplicate entry names".into(),
        ));
    }

    let entry_indexes = scan_archive_entries(&mut archive)?;

    let manifest_index = *entry_indexes
        .get(MANIFEST_FILE_NAME)
        .ok_or(GithubPluginError::MissingManifest)?;
    let manifest_bytes = read_zip_entry(
        &mut archive,
        manifest_index,
        MAX_PLUGIN_MANIFEST_BYTES,
        MANIFEST_FILE_NAME,
    )?;
    let manifest_json = std::str::from_utf8(&manifest_bytes).map_err(|_| {
        GithubPluginError::InvalidPlugin(format!("{MANIFEST_FILE_NAME} is not valid UTF-8"))
    })?;
    let manifest = WorkerPluginManifest::from_json(
        manifest_json,
        PluginTrust::LocalUnreviewed,
        &HostPresentationCapabilities::none_for_local(),
    )
    .map_err(GithubPluginError::InvalidPlugin)?;
    manifest
        .check_min_clipline_version(env!("CARGO_PKG_VERSION"))
        .map_err(GithubPluginError::InvalidPlugin)?;

    let entry_rel_path = normalize_relative_asset_path(&manifest.entry).ok_or_else(|| {
        GithubPluginError::InvalidPlugin(format!(
            "invalid plugin entry path {:?}",
            manifest.entry
        ))
    })?;
    validate_writable_rel_path(&entry_rel_path)?;
    let entry_index = *entry_indexes.get(&entry_rel_path).ok_or_else(|| {
        GithubPluginError::InvalidPlugin(format!(
            "the declared plugin entry {entry_rel_path:?} is missing from the archive"
        ))
    })?;
    let entry_bytes = read_zip_entry(
        &mut archive,
        entry_index,
        MAX_TRANSFORM_JS_BYTES,
        &entry_rel_path,
    )?;
    std::str::from_utf8(&entry_bytes).map_err(|_| {
        GithubPluginError::InvalidPlugin(format!("the plugin entry {entry_rel_path:?} is not valid UTF-8"))
    })?;

    let mut asset_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut aggregate_bytes = 0usize;
    for (asset_key, raw_path) in &manifest.assets {
        let normalized = normalize_assets_subtree_path(raw_path).ok_or_else(|| {
            GithubPluginError::InvalidPlugin(format!(
                "asset {asset_key:?} path {raw_path:?} must lie strictly under assets/"
            ))
        })?;
        validate_writable_rel_path(&normalized)?;
        if asset_files.contains_key(&normalized) {
            continue;
        }
        if asset_files.len() >= MAX_PLUGIN_ASSET_COUNT {
            return Err(GithubPluginError::InvalidPlugin(format!(
                "the plugin declares more than {MAX_PLUGIN_ASSET_COUNT} assets"
            )));
        }
        let index = *entry_indexes.get(&normalized).ok_or_else(|| {
            GithubPluginError::InvalidPlugin(format!(
                "the declared asset {normalized:?} (key {asset_key:?}) is missing from the archive"
            ))
        })?;
        let asset_bytes =
            read_zip_entry(&mut archive, index, MAX_PLUGIN_ASSET_BYTES, &normalized)?;
        if asset_bytes.starts_with(GIT_LFS_POINTER_PREFIX.as_bytes()) {
            return Err(GithubPluginError::GitLfsPointerAsset { path: normalized });
        }
        validate_raster_bytes(&asset_bytes).map_err(|error| {
            GithubPluginError::InvalidPlugin(format!(
                "asset {normalized:?} is not a valid static PNG/WebP image: {error}"
            ))
        })?;
        aggregate_bytes = aggregate_bytes.saturating_add(asset_bytes.len());
        if aggregate_bytes > MAX_PLUGIN_AGGREGATE_ASSET_BYTES {
            return Err(GithubPluginError::InvalidPlugin(format!(
                "the declared assets exceed the {MAX_PLUGIN_AGGREGATE_ASSET_BYTES}-byte aggregate limit"
            )));
        }
        asset_files.insert(normalized, asset_bytes);
    }

    let content_sha256 =
        content_sha256_hex(&manifest_bytes, &entry_rel_path, &entry_bytes, &asset_files);

    Ok(ExtractedPluginContent {
        manifest_bytes,
        entry_rel_path,
        entry_bytes,
        asset_files,
        manifest,
        content_sha256,
    })
}

/// Pass 1 over the central directory: strip the single wrapper directory and
/// reject unsafe, duplicate, or symlinked entries. Returns wrapper-relative
/// paths mapped to their archive index. No entry body is decompressed here.
fn scan_archive_entries<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Result<BTreeMap<String, usize>, GithubPluginError> {
    let mut prefixes: BTreeSet<String> = BTreeSet::new();
    let mut root_files: Vec<String> = Vec::new();
    let mut entry_indexes: BTreeMap<String, usize> = BTreeMap::new();
    let mut folded_paths: BTreeMap<String, String> = BTreeMap::new();

    for index in 0..archive.len() {
        let entry = archive.by_index_data(index).map_err(|error| {
            GithubPluginError::UnsafeArchive(format!("read archive entry {index}: {error}"))
        })?;
        let name = entry
            .name()
            .map_err(|error| {
                GithubPluginError::UnsafeArchive(format!(
                    "archive entry {index} has an undecodable name: {error}"
                ))
            })?
            .into_owned();
        validate_archive_entry_name(&name)?;

        if let Some(mode) = entry.unix_mode() {
            if mode & UNIX_FILE_TYPE_MASK == SYMLINK_FILE_TYPE {
                return Err(GithubPluginError::UnsafeArchive(format!(
                    "archive entry {name:?} is a symlink"
                )));
            }
        }

        let is_dir = entry.is_dir();
        let normalized = name.trim_end_matches('/');
        let segments: Vec<&str> = normalized.split('/').collect();
        if segments[0].is_empty() {
            return Err(GithubPluginError::UnsafeArchive(format!(
                "archive entry {name:?} is an absolute path"
            )));
        }
        prefixes.insert(segments[0].to_string());

        if segments.len() == 1 {
            if !is_dir {
                root_files.push(normalized.to_string());
            }
            continue;
        }
        if is_dir {
            continue;
        }

        let rel_path = segments[1..].join("/");
        let fold_key = fold_path_key(&rel_path);
        if let Some(existing) = folded_paths.insert(fold_key, rel_path.clone()) {
            return Err(GithubPluginError::UnsafeArchive(format!(
                "the archive contains duplicate entries {existing:?} and {rel_path:?}"
            )));
        }
        if entry_indexes.contains_key(&rel_path) {
            return Err(GithubPluginError::UnsafeArchive(format!(
                "the archive contains duplicate entries {rel_path:?}"
            )));
        }
        entry_indexes.insert(rel_path, index);
    }

    if let Some(root_file) = root_files.first() {
        return Err(GithubPluginError::UnsafeArchive(format!(
            "the archive contains {root_file:?} outside its wrapper directory"
        )));
    }
    if prefixes.len() != 1 {
        return Err(GithubPluginError::UnsafeArchive(format!(
            "the archive must contain exactly one top-level wrapper directory, found {}",
            prefixes.len()
        )));
    }
    for rel_path in entry_indexes.keys() {
        let mut ancestor = String::new();
        let segments: Vec<&str> = rel_path.split('/').collect();
        for segment in &segments[..segments.len() - 1] {
            if !ancestor.is_empty() {
                ancestor.push('/');
            }
            ancestor.push_str(segment);
            if entry_indexes.contains_key(&ancestor) {
                return Err(GithubPluginError::UnsafeArchive(format!(
                    "the archive contains both a file and a directory named {ancestor:?}"
                )));
            }
        }
    }

    Ok(entry_indexes)
}

fn validate_archive_entry_name(name: &str) -> Result<(), GithubPluginError> {
    let reject = |reason: &str| {
        Err(GithubPluginError::UnsafeArchive(format!(
            "archive entry {name:?} {reason}"
        )))
    };
    if name.is_empty() || name.len() > MAX_ARCHIVE_ENTRY_NAME_LEN {
        return reject("has an empty or over-long name");
    }
    if name.contains('\\') {
        return reject("contains a backslash path separator");
    }
    if name.bytes().any(|byte| byte < 0x20 || byte == 0x7f) {
        return reject("contains control characters");
    }
    if name.starts_with('/') || name.contains(':') {
        return reject("is an absolute path");
    }
    for segment in name.trim_end_matches('/').split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return reject("contains an empty, `.` or `..` path segment");
        }
        if segment.ends_with('.') || segment.ends_with(' ') {
            return reject("contains a path segment ending in `.` or a space");
        }
    }
    Ok(())
}

/// Case- and trailing-dot-insensitive key used only for duplicate detection.
fn fold_path_key(rel_path: &str) -> String {
    rel_path
        .split('/')
        .map(|segment| {
            segment
                .trim_end_matches(['.', ' '])
                .to_ascii_lowercase()
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Reject allowlisted output paths that Windows would resolve somewhere other
/// than their literal spelling (reserved device names).
fn validate_writable_rel_path(rel_path: &str) -> Result<(), GithubPluginError> {
    if rel_path.split('/').any(is_windows_reserved_component) {
        return Err(GithubPluginError::UnsafeArchive(format!(
            "plugin path {rel_path:?} uses a reserved Windows device name"
        )));
    }
    Ok(())
}

fn is_windows_reserved_component(segment: &str) -> bool {
    let stem = segment
        .split('.')
        .next()
        .unwrap_or(segment)
        .trim_end_matches(['.', ' ']);
    let lower = stem.to_ascii_lowercase();
    if matches!(lower.as_str(), "con" | "prn" | "aux" | "nul") {
        return true;
    }
    let bytes = lower.as_bytes();
    bytes.len() == 4
        && (lower.starts_with("com") || lower.starts_with("lpt"))
        && bytes[3].is_ascii_digit()
        && bytes[3] != b'0'
}

/// Counted read: `take(limit + 1)` so a lying archive header can never make us
/// buffer more than `limit` bytes.
fn read_zip_entry<R: Read + Seek>(
    archive: &mut zip::ZipArchive<R>,
    index: usize,
    limit_bytes: usize,
    rel_path: &str,
) -> Result<Vec<u8>, GithubPluginError> {
    let entry = archive.by_index(index).map_err(|error| {
        GithubPluginError::UnsafeArchive(format!("read archive entry {rel_path:?}: {error}"))
    })?;
    if let Some(mode) = entry.unix_mode() {
        if mode & UNIX_FILE_TYPE_MASK == SYMLINK_FILE_TYPE {
            return Err(GithubPluginError::UnsafeArchive(format!(
                "archive entry {rel_path:?} is a symlink"
            )));
        }
    }

    let mut bytes = Vec::new();
    entry
        .take(limit_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            GithubPluginError::UnsafeArchive(format!(
                "decompress archive entry {rel_path:?}: {error}"
            ))
        })?;
    if bytes.len() > limit_bytes {
        return Err(GithubPluginError::OversizeFile {
            path: rel_path.to_string(),
            limit_bytes,
        });
    }
    Ok(bytes)
}

/// Deterministic lowercase-hex SHA-256 over the canonical manifest, entry, and
/// sorted declared asset bytes.
pub(crate) fn content_sha256_hex(
    manifest_bytes: &[u8],
    entry_rel_path: &str,
    entry_bytes: &[u8],
    asset_files: &BTreeMap<String, Vec<u8>>,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(CONTENT_HASH_DOMAIN);
    hasher.update((manifest_bytes.len() as u64).to_le_bytes());
    hasher.update(manifest_bytes);
    hasher.update((entry_rel_path.len() as u64).to_le_bytes());
    hasher.update(entry_rel_path.as_bytes());
    hasher.update((entry_bytes.len() as u64).to_le_bytes());
    hasher.update(entry_bytes);
    for (rel_path, bytes) in asset_files {
        hasher.update((rel_path.len() as u64).to_le_bytes());
        hasher.update(rel_path.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(bytes);
    }
    hex_lower(&hasher.finalize())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 0x0f) as usize] as char);
    }
    hex
}

/// Deterministic `<sha12>` version directory name.
///
/// Content-addressed by default (first 12 hex characters of `content_sha256`)
/// so re-installing identical bytes reuses the same directory. The commit SHA
/// seeds a defensive fallback so the function is total and collision-free even
/// if a caller ever passes a malformed content hash.
pub(crate) fn version_dir_name(commit_sha: &str, content_sha256: &str) -> String {
    if content_sha256.len() == 64 && content_sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return content_sha256[..VERSION_DIR_NAME_LEN].to_ascii_lowercase();
    }
    let mut hasher = Sha256::new();
    hasher.update(commit_sha.as_bytes());
    hasher.update([0u8]);
    hasher.update(content_sha256.as_bytes());
    hex_lower(&hasher.finalize())[..VERSION_DIR_NAME_LEN].to_string()
}

/// Recompute the `content_sha256` of an on-disk plugin folder exactly as
/// [`extract_plugin_from_zip_bytes`] did, using handle-anchored no-reparse reads
/// for every allowlisted file.
///
/// Startup hydration compares this against the persisted record to detect
/// on-disk tampering before a version directory is activated.
pub(crate) fn compute_loaded_package_content_sha256(
    root: &Path,
) -> Result<String, GithubPluginError> {
    let canonical = canonicalize_verified_root(root).map_err(|error| {
        GithubPluginError::InvalidPlugin(format!(
            "the plugin folder is invalid or uses a symlink/junction: {error}"
        ))
    })?;

    let manifest_bytes = read_verified_bytes_under_root(
        &canonical,
        MANIFEST_FILE_NAME,
        MAX_PLUGIN_MANIFEST_BYTES,
    )
    .map_err(|error| {
        GithubPluginError::InvalidPlugin(format!(
            "failed to read {MANIFEST_FILE_NAME}: {error}"
        ))
    })?;
    let manifest_json = std::str::from_utf8(&manifest_bytes).map_err(|_| {
        GithubPluginError::InvalidPlugin(format!("{MANIFEST_FILE_NAME} is not valid UTF-8"))
    })?;
    let manifest = WorkerPluginManifest::from_json(
        manifest_json,
        PluginTrust::LocalUnreviewed,
        &HostPresentationCapabilities::none_for_local(),
    )
    .map_err(GithubPluginError::InvalidPlugin)?;

    let entry_rel_path = normalize_relative_asset_path(&manifest.entry).ok_or_else(|| {
        GithubPluginError::InvalidPlugin(format!(
            "invalid plugin entry path {:?}",
            manifest.entry
        ))
    })?;
    let entry_bytes =
        read_verified_bytes_under_root(&canonical, &entry_rel_path, MAX_TRANSFORM_JS_BYTES)
            .map_err(|error| {
                GithubPluginError::InvalidPlugin(format!(
                    "failed to read plugin entry {entry_rel_path:?}: {error}"
                ))
            })?;

    let mut asset_files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (asset_key, raw_path) in &manifest.assets {
        let normalized = normalize_assets_subtree_path(raw_path).ok_or_else(|| {
            GithubPluginError::InvalidPlugin(format!(
                "asset {asset_key:?} path {raw_path:?} must lie strictly under assets/"
            ))
        })?;
        if asset_files.contains_key(&normalized) {
            continue;
        }
        let asset_bytes =
            read_verified_bytes_under_root(&canonical, &normalized, MAX_PLUGIN_ASSET_BYTES)
            .map_err(|error| {
                GithubPluginError::InvalidPlugin(format!(
                    "failed to read declared asset {normalized:?}: {error}"
                ))
            })?;
        asset_files.insert(normalized, asset_bytes);
    }

    Ok(content_sha256_hex(
        &manifest_bytes,
        &entry_rel_path,
        &entry_bytes,
        &asset_files,
    ))
}

/// Write the allowlisted files of a staged package into
/// `plugins_root/<producer_id>/<sha12>/` and verify the result byte for byte.
///
/// The new version directory is the only thing touched: an error removes the
/// partially written `<sha12>` directory and leaves every previously active
/// version untouched.
pub(crate) fn write_versioned_plugin_dir_and_verify(
    plugins_root: &Path,
    staged: &StagedGithubPluginPackage,
) -> Result<PathBuf, GithubPluginError> {
    let producer_id = staged.producer_id();
    let dir_name = staged.version_dir();
    let requested_version_dir = plugins_root.join(producer_id).join(&dir_name);
    // Every write is anchored on reparse-verified canonical directories; the
    // returned path keeps the caller's (display-friendly) spelling.
    let root = ensure_plain_directory(plugins_root)?;
    let producer_dir = ensure_plain_directory(&root.join(producer_id))?;
    let version_dir = producer_dir.join(&dir_name);

    match fs::symlink_metadata(&version_dir) {
        Ok(metadata) => {
            if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
                return Err(GithubPluginError::Io(format!(
                    "{} is not a plain directory",
                    version_dir.display()
                )));
            }
            // Content-addressed: identical bytes already on disk are reused.
            if compute_loaded_package_content_sha256(&version_dir).ok().as_deref()
                == Some(staged.content_sha256.as_str())
            {
                canonicalize_verified_root(&version_dir).map_err(|error| {
                    GithubPluginError::Io(format!(
                        "verify {}: {error}",
                        version_dir.display()
                    ))
                })?;
                return Ok(requested_version_dir);
            }
            fs::remove_dir_all(&version_dir).map_err(|error| {
                GithubPluginError::Io(format!(
                    "replace stale plugin version {}: {error}",
                    version_dir.display()
                ))
            })?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(GithubPluginError::Io(format!(
                "inspect {}: {error}",
                version_dir.display()
            )))
        }
    }

    match write_staged_file_tree(&version_dir, staged) {
        Ok(()) => Ok(requested_version_dir),
        Err(error) => {
            let _ = fs::remove_dir_all(&version_dir);
            Err(error)
        }
    }
}

fn write_staged_file_tree(
    version_dir: &Path,
    staged: &StagedGithubPluginPackage,
) -> Result<(), GithubPluginError> {
    let version_dir = ensure_plain_directory(version_dir)?;
    write_verified_file(&version_dir, MANIFEST_FILE_NAME, &staged.manifest_bytes)?;
    write_verified_file(&version_dir, &staged.entry_rel_path, &staged.entry_bytes)?;
    for (rel_path, bytes) in &staged.asset_files {
        write_verified_file(&version_dir, rel_path, bytes)?;
    }

    let written_sha256 = compute_loaded_package_content_sha256(&version_dir)?;
    if written_sha256 != staged.content_sha256 {
        return Err(GithubPluginError::InvalidPlugin(format!(
            "the stored plugin folder hashes to {written_sha256} instead of {}",
            staged.content_sha256
        )));
    }
    // Full loader acceptance on disk: the bytes just written must load through
    // the exact path a Developer Mode local folder uses, so an install can never
    // commit a version directory that later fails to hydrate.
    crate::dev_plugins::load_local_plugin_folder(&version_dir, None).map_err(|error| {
        GithubPluginError::InvalidPlugin(format!(
            "the stored plugin folder is not accepted by the local plugin loader: {error}"
        ))
    })?;
    Ok(())
}

fn write_verified_file(
    version_dir: &Path,
    rel_path: &str,
    bytes: &[u8],
) -> Result<(), GithubPluginError> {
    let normalized = normalize_relative_asset_path(rel_path).ok_or_else(|| {
        GithubPluginError::UnsafeArchive(format!(
            "refusing to write unsafe relative plugin path {rel_path:?}"
        ))
    })?;
    validate_writable_rel_path(&normalized)?;

    let segments: Vec<&str> = normalized.split('/').collect();
    let mut target = version_dir.to_path_buf();
    for (index, segment) in segments.iter().enumerate() {
        target.push(segment);
        if index + 1 < segments.len() {
            ensure_plain_directory(&target)?;
        }
    }

    fs::write(&target, bytes).map_err(|error| {
        GithubPluginError::Io(format!("write {}: {error}", target.display()))
    })?;

    // Handle-anchored read-back: the bytes that landed on disk are the bytes we
    // hashed, or the install fails closed.
    let read_back = read_verified_bytes_under_root(version_dir, &normalized, bytes.len())
        .map_err(|error| {
            GithubPluginError::InvalidPlugin(format!(
                "failed to read back {normalized:?}: {error}"
            ))
        })?;
    if read_back != bytes {
        return Err(GithubPluginError::InvalidPlugin(format!(
            "the bytes read back from {normalized:?} do not match the staged package"
        )));
    }
    Ok(())
}

fn ensure_plain_directory(path: &Path) -> Result<PathBuf, GithubPluginError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if is_link_or_reparse_point(&metadata) {
                return Err(GithubPluginError::Io(format!(
                    "{} is a symlink or reparse point",
                    path.display()
                )));
            }
            if !metadata.is_dir() {
                return Err(GithubPluginError::Io(format!(
                    "{} is not a directory",
                    path.display()
                )));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|error| {
                GithubPluginError::Io(format!("create {}: {error}", path.display()))
            })?;
            let metadata = fs::symlink_metadata(path).map_err(|error| {
                GithubPluginError::Io(format!("inspect {}: {error}", path.display()))
            })?;
            if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
                return Err(GithubPluginError::Io(format!(
                    "{} is not a plain directory",
                    path.display()
                )));
            }
        }
        Err(error) => {
            return Err(GithubPluginError::Io(format!(
                "inspect {}: {error}",
                path.display()
            )))
        }
    }
    canonicalize_verified_root(path)
        .map_err(|error| GithubPluginError::Io(format!("verify {}: {error}", path.display())))
}

/// Best-effort startup sweep of `<sha12>` version directories that no installed
/// record references.
///
/// Safety invariants:
/// - Never follows symlinks or Windows reparse points.
/// - Only deletes `<sha12>` (12-char lowercase hex) version directories created
///   by the GitHub installer, and only removes an empty producer directory
///   non-recursively — never wipes unrecognized directories such as a local
///   developer checkout placed under `plugins/`.
/// - Explicitly protects `protected_local_folder` and any ancestor/descendant
///   of it.
/// - Never propagates an error into startup.
pub(crate) fn sweep_unreferenced_plugin_versions(
    plugins_root: &Path,
    kept_versions: &HashMap<String, BTreeSet<String>>,
    protected_local_folder: Option<&Path>,
) {
    let Ok(root_metadata) = fs::symlink_metadata(plugins_root) else {
        return;
    };
    if is_link_or_reparse_point(&root_metadata) || !root_metadata.is_dir() {
        return;
    }
    let protected_canon = protected_local_folder.and_then(|p| fs::canonicalize(p).ok());
    let Ok(producers) = fs::read_dir(plugins_root) else {
        return;
    };

    for producer in producers.flatten() {
        let producer_path = producer.path();
        let Ok(metadata) = fs::symlink_metadata(&producer_path) else {
            continue;
        };
        if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
            continue;
        }
        if path_overlaps_protected(&producer_path, protected_local_folder, protected_canon.as_deref())
        {
            continue;
        }
        let Some(producer_id) = producer.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if clipline_plugin_protocol::validate_plugin_id(&producer_id).is_err() {
            continue;
        }

        let kept_for_producer = kept_versions.get(&producer_id);
        let Ok(versions) = fs::read_dir(&producer_path) else {
            continue;
        };
        let mut swept_any_version = false;
        for version in versions.flatten() {
            let version_path = version.path();
            let Ok(metadata) = fs::symlink_metadata(&version_path) else {
                continue;
            };
            if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
                continue;
            }
            let Some(version_name) = version.file_name().to_str().map(str::to_string) else {
                continue;
            };
            // Only sweep directories with the GitHub installer's `<sha12>`
            // naming shape; never delete arbitrary folders a user placed here.
            if !is_sha12_dir_name(&version_name) {
                continue;
            }
            if kept_for_producer.is_some_and(|kept| kept.contains(&version_name)) {
                continue;
            }
            if path_overlaps_protected(
                &version_path,
                protected_local_folder,
                protected_canon.as_deref(),
            ) {
                continue;
            }
            remove_dir_best_effort(&version_path);
            swept_any_version = true;
        }

        if swept_any_version && kept_for_producer.is_none_or(BTreeSet::is_empty) {
            let is_empty = fs::read_dir(&producer_path)
                .map(|mut entries| entries.next().is_none())
                .unwrap_or(false);
            if is_empty {
                let _ = fs::remove_dir(&producer_path);
            }
        }
    }
}

/// Best-effort removal of a single app-managed `<sha12>` version directory
/// (used for failed-handover rollback and post-update cleanup). Respects the
/// same reparse-point and local-folder overlap protections as the startup sweep.
pub(crate) fn remove_managed_version_dir(
    version_dir: &Path,
    protected_local_folder: Option<&Path>,
) {
    let Ok(metadata) = fs::symlink_metadata(version_dir) else {
        return;
    };
    if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
        return;
    }
    let Some(name) = version_dir.file_name().and_then(|n| n.to_str()) else {
        return;
    };
    if !is_sha12_dir_name(name) {
        return;
    }
    let protected_canon = protected_local_folder.and_then(|p| fs::canonicalize(p).ok());
    if path_overlaps_protected(version_dir, protected_local_folder, protected_canon.as_deref()) {
        return;
    }
    remove_dir_best_effort(version_dir);
}

/// Best-effort removal of a removed GitHub plugin's app-managed `<sha12>`
/// version directories under `plugins/<producer_id>/`, removing the producer
/// directory itself only when it becomes empty. Never deletes unrelated files
/// or a configured local plugin folder placed inside `plugins/<producer_id>/`.
pub(crate) fn remove_managed_producer_versions(
    producer_dir: &Path,
    protected_local_folder: Option<&Path>,
) {
    let Ok(metadata) = fs::symlink_metadata(producer_dir) else {
        return;
    };
    if is_link_or_reparse_point(&metadata) || !metadata.is_dir() {
        return;
    }
    let protected_canon = protected_local_folder.and_then(|p| fs::canonicalize(p).ok());
    let Ok(entries) = fs::read_dir(producer_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let child = entry.path();
        let Ok(child_meta) = fs::symlink_metadata(&child) else {
            continue;
        };
        if is_link_or_reparse_point(&child_meta) || !child_meta.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !is_sha12_dir_name(&name) {
            continue;
        }
        if path_overlaps_protected(&child, protected_local_folder, protected_canon.as_deref()) {
            continue;
        }
        remove_dir_best_effort(&child);
    }
    if !path_overlaps_protected(producer_dir, protected_local_folder, protected_canon.as_deref()) {
        let is_empty = fs::read_dir(producer_dir)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false);
        if is_empty {
            let _ = fs::remove_dir(producer_dir);
        }
    }
}

fn is_sha12_dir_name(name: &str) -> bool {
    name.len() == 12
        && name
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn path_overlaps_protected(
    candidate: &Path,
    raw_protected: Option<&Path>,
    canon_protected: Option<&Path>,
) -> bool {
    let overlaps = |a: &Path, b: &Path| a == b || a.starts_with(b) || b.starts_with(a);
    if let Some(raw) = raw_protected {
        if overlaps(candidate, raw) {
            return true;
        }
    }
    if let Some(canon_p) = canon_protected {
        if let Ok(canon_c) = fs::canonicalize(candidate) {
            if overlaps(&canon_c, canon_p) {
                return true;
            }
        }
    }
    false
}

fn remove_dir_best_effort(path: &Path) {
    if let Err(error) = fs::remove_dir_all(path) {
        tracing::warn!(
            event = "github_plugin_version_sweep_failed",
            path = %path.display(),
            error = %error
        );
    }
}

/// Test-only fixture builder: run the real in-memory extraction over a
/// synthesized zipball so tests in other modules get a byte-exact staged
/// package (content hash included) without duplicating the extractor.
#[cfg(test)]
pub(crate) fn test_staged_package(
    producer_id: &str,
    repo_id: u64,
    version: &str,
    executable_names: &[&str],
) -> StagedGithubPluginPackage {
    use std::io::Write as _;

    let manifest = serde_json::json!({
        "schema_version": 1,
        "id": producer_id,
        "version": version,
        "game_key": "cs2",
        "game_name": "Counter-Strike 2",
        "summary": "Volunteer CS2 tracker",
        "default_enabled": false,
        "recording_mode": "full_session",
        "executable_names": executable_names,
        "telemetry_source": "cs2_gsi",
        "entry": "transform.js",
        "remote_image_origins": [],
        "assets": {},
    });
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .system(zip::System::Unix)
        .external_attributes(0o100644 << 16);
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("plugin-main/clipline-plugin.json", options)
        .unwrap();
    writer
        .write_all(&serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    writer.start_file("plugin-main/transform.js", options).unwrap();
    writer
        .write_all(
            b"function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }",
        )
        .unwrap();
    let archive = writer.finish().unwrap().into_inner();

    let content = extract_plugin_from_zip_bytes(&archive).expect("extract the fixture plugin");
    StagedGithubPluginPackage {
        repo_id,
        full_name: "Clipline-CC/clipline-plugin-cs2".into(),
        source_url: "https://github.com/Clipline-CC/clipline-plugin-cs2".into(),
        installed_ref: "v1.0.0".into(),
        is_release_tag: true,
        // Distinct content gives distinct commits, like a real GitHub update.
        commit_sha: content.content_sha256[..40].to_string(),
        content_sha256: content.content_sha256,
        manifest_bytes: content.manifest_bytes,
        entry_rel_path: content.entry_rel_path,
        entry_bytes: content.entry_bytes,
        asset_files: content.asset_files,
        manifest: content.manifest,
    }
}

/// Test-only GitHub endpoint overrides.
///
/// Production resolution hardcodes `https://api.github.com` and
/// `https://codeload.github.com`; this struct exists **only** under
/// `#[cfg(test)]` so `httpmock` servers can stand in for them. It is
/// unreachable from Tauri commands, settings, and environment variables.
#[cfg(test)]
struct GithubEndpoints {
    api_base: String,
    codeload_base: String,
}

#[cfg(test)]
impl GithubEndpoints {
    fn httpmock(api: &httpmock::MockServer, codeload: &httpmock::MockServer) -> Self {
        Self {
            api_base: api.base_url(),
            codeload_base: codeload.base_url(),
        }
    }

    async fn resolve(
        &self,
        source: &str,
    ) -> Result<StagedGithubPluginPackage, GithubPluginError> {
        let spec = parse_github_repo_url(source)?;
        resolve_and_stage_with_bases(&spec, &self.api_base, &self.codeload_base).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_test_utils::TestDir;
    use httpmock::prelude::*;
    use serde_json::json;
    use std::io::Write;

    const COMMIT_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const ENTRY_JS: &str =
        "function createPlugin() { return { step(s) { return { state: s, outputs: [] }; } }; }";

    fn minimal_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n']);
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }

    fn sample_manifest(id: &str) -> serde_json::Value {
        json!({
            "schema_version": 1,
            "id": id,
            "version": "1.0.0",
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "summary": "Volunteer CS2 tracker",
            "default_enabled": false,
            "recording_mode": "replays_only",
            "executable_names": ["cs2.exe"],
            "telemetry_source": "cs2_gsi",
            "entry": "transform.js",
            "assets": { "icon": "assets/icon.png" }
        })
    }

    enum ZipEntry {
        File {
            name: String,
            bytes: Vec<u8>,
            mode: u32,
        },
        Dir {
            name: String,
        },
    }

    impl ZipEntry {
        fn file(name: String, bytes: Vec<u8>) -> Self {
            Self::File {
                name,
                bytes,
                mode: 0o100644,
            }
        }

        fn with_mode(name: String, bytes: Vec<u8>, mode: u32) -> Self {
            Self::File { name, bytes, mode }
        }

        fn dir(name: String) -> Self {
            Self::Dir { name }
        }
    }

    fn build_zip(entries: Vec<ZipEntry>) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for entry in entries {
            match entry {
                ZipEntry::File { name, bytes, mode } => {
                    // GitHub zipballs are produced on Unix and carry Unix modes;
                    // without `System::Unix` the reader interprets the external
                    // attributes as DOS flags and symlink modes become invisible.
                    let options = zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated)
                        .system(zip::System::Unix)
                        .external_attributes(mode << 16);
                    writer.start_file(name, options).unwrap();
                    writer.write_all(&bytes).unwrap();
                }
                ZipEntry::Dir { name } => {
                    let options = zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Stored);
                    writer.add_directory(name, options).unwrap();
                }
            }
        }
        writer.finish().unwrap().into_inner()
    }

    /// `zip::ZipWriter` refuses duplicate names, so rewrite one equal-length
    /// entry name in both the local header and the central directory to forge
    /// the duplicate-name archive the extractor must reject.
    fn replace_equal_length(haystack: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
        assert_eq!(from.len(), to.len());
        let mut out = Vec::with_capacity(haystack.len());
        let mut index = 0;
        while index < haystack.len() {
            if haystack[index..].starts_with(from) {
                out.extend_from_slice(to);
                index += from.len();
            } else {
                out.push(haystack[index]);
                index += 1;
            }
        }
        out
    }

    fn duplicate_entry_archive() -> Vec<u8> {
        let archive = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file("repo-main/aa.js".into(), ENTRY_JS.as_bytes().to_vec()),
            ZipEntry::file("repo-main/bb.js".into(), ENTRY_JS.as_bytes().to_vec()),
        ]);
        replace_equal_length(&archive, b"repo-main/bb.js", b"repo-main/aa.js")
    }

    #[test]
    fn staging_rejects_a_plugin_requiring_a_newer_clipline() {
        let mut manifest = sample_manifest("clipline_cs2");
        manifest["min_clipline_version"] = json!("999.0.0");
        let archive = build_zip(vec![ZipEntry::file(
            "repo-main/clipline-plugin.json".into(),
            manifest.to_string().into_bytes(),
        )]);
        let error = extract_plugin_from_zip_bytes(&archive).unwrap_err();
        assert!(matches!(error, GithubPluginError::InvalidPlugin(ref message)
            if message.contains("999.0.0") && message.contains("Update Clipline")), "{error}");
    }

    /// Entries shaped like a GitHub zipball: no directory entries, one wrapper
    /// prefix, plus the docs/fixtures/CI a real repository carries.
    fn plugin_archive(wrapper: &str) -> Vec<u8> {
        build_zip(vec![
            ZipEntry::file(
                format!("{wrapper}/clipline-plugin.json"),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                format!("{wrapper}/transform.js"),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file(format!("{wrapper}/assets/icon.png"), minimal_png(64, 64)),
            ZipEntry::file(format!("{wrapper}/README.md"), b"# cs2".to_vec()),
            ZipEntry::file(
                format!("{wrapper}/.github/workflows/ci.yml"),
                b"on: push".to_vec(),
            ),
            ZipEntry::file(
                format!("{wrapper}/fixtures/casual-round.jsonl"),
                b"{}\n".to_vec(),
            ),
        ])
    }

    fn staged_from_archive(wrapper: &str) -> StagedGithubPluginPackage {
        let content = extract_plugin_from_zip_bytes(&plugin_archive(wrapper)).unwrap();
        StagedGithubPluginPackage {
            repo_id: 424242,
            full_name: "Clipline-CC/clipline-plugin-cs2".into(),
            source_url: "https://github.com/Clipline-CC/clipline-plugin-cs2".into(),
            installed_ref: "v1.0.0".into(),
            is_release_tag: true,
            commit_sha: COMMIT_SHA.into(),
            content_sha256: content.content_sha256,
            manifest_bytes: content.manifest_bytes,
            entry_rel_path: content.entry_rel_path,
            entry_bytes: content.entry_bytes,
            asset_files: content.asset_files,
            manifest: content.manifest,
        }
    }

    fn create_dir_link(link_path: &Path, target_dir: &Path) -> bool {
        std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_path.to_string_lossy(),
                &target_dir.to_string_lossy(),
            ])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    fn repo_json(id: u64, full_name: &str, default_branch: &str) -> serde_json::Value {
        json!({
            "id": id,
            "full_name": full_name,
            "default_branch": default_branch,
            "name": "clipline-plugin-cs2",
            "private": false,
        })
    }

    #[test]
    fn repo_url_parser_accepts_canonical_https_and_shorthand_forms() {
        for input in [
            "https://github.com/Clipline-CC/clipline-plugin-cs2",
            "https://github.com/Clipline-CC/clipline-plugin-cs2/",
            "https://github.com/Clipline-CC/clipline-plugin-cs2.git",
            "https://github.com/Clipline-CC/clipline-plugin-cs2.git/",
            "Clipline-CC/clipline-plugin-cs2",
            "Clipline-CC/clipline-plugin-cs2.git",
            "HTTPS://GitHub.COM/Clipline-CC/clipline-plugin-cs2",
        ] {
            let spec = parse_github_repo_url(input)
                .unwrap_or_else(|error| panic!("{input:?} must parse: {error}"));
            assert_eq!(spec.full_name(), "Clipline-CC/clipline-plugin-cs2");
            assert_eq!(
                spec.source_url(),
                "https://github.com/Clipline-CC/clipline-plugin-cs2"
            );
        }

        // Owner/repo grammar edges that GitHub actually allows.
        let dotted = parse_github_repo_url("a/repo.with.dots_and-dashes").unwrap();
        assert_eq!(dotted.full_name(), "a/repo.with.dots_and-dashes");
        let longest_owner = "a".repeat(39);
        assert!(parse_github_repo_url(&format!("https://github.com/{longest_owner}/r")).is_ok());
    }

    #[test]
    fn repo_url_parser_rejects_non_github_unsafe_and_ambiguous_forms() {
        for input in [
            "",
            "   ",
            "github.com/owner/repo",
            "http://github.com/owner/repo",
            "git://github.com/owner/repo",
            "ftp://github.com/owner/repo",
            "ssh://github.com/owner/repo",
            "git@github.com:owner/repo",
            "https://gitlab.com/owner/repo",
            "https://github.com.evil.example/owner/repo",
            "https://evil.example/github.com/owner/repo",
            "https://user@github.com/owner/repo",
            "https://github.com:443/owner/repo",
            "https://github.com/owner/repo?tab=readme",
            "https://github.com/owner/repo#readme",
            "https://github.com/owner/repo//",
            "https://github.com/owner/repo/tree/main",
            "https://github.com/owner",
            "https://github.com/",
            "https://github.com",
            "owner",
            "owner/",
            "/repo",
            "owner/repo/extra",
            "../repo",
            "owner/..",
            "owner/.",
            "https://github.com/../repo",
            "https://github.com/owner/..",
            "owner_with_underscore/repo",
            "-leading-dash/repo",
            "owner/repo with space",
            " owner/repo",
            "owner/repo ",
            "owner\\repo",
            "owner:repo",
            "owner/repo\u{7f}",
        ] {
            let error = parse_github_repo_url(input)
                .err()
                .unwrap_or_else(|| panic!("{input:?} must be rejected"));
            assert!(
                matches!(error, GithubPluginError::InvalidUrl(_)),
                "{input:?} produced {error:?}"
            );
        }

        let too_long_owner = format!("https://github.com/{}/repo", "a".repeat(40));
        assert!(parse_github_repo_url(&too_long_owner).is_err());
        let too_long_repo = format!("https://github.com/owner/{}", "a".repeat(101));
        assert!(parse_github_repo_url(&too_long_repo).is_err());
    }

    #[test]
    fn zipball_extraction_reads_only_the_manifest_allowlist_and_hashes_deterministically() {
        let content = extract_plugin_from_zip_bytes(&plugin_archive("cs2-abc1234")).unwrap();

        assert_eq!(content.manifest.id, "clipline_cs2");
        assert_eq!(content.manifest.version, "1.0.0");
        assert_eq!(content.entry_rel_path, "transform.js");
        assert_eq!(content.entry_bytes, ENTRY_JS.as_bytes());
        assert_eq!(
            content.asset_files.keys().collect::<Vec<_>>(),
            vec!["assets/icon.png"],
            "only manifest-declared assets may be extracted"
        );
        assert_eq!(content.asset_files["assets/icon.png"], minimal_png(64, 64));
        assert_eq!(content.content_sha256.len(), 64);
        assert!(content
            .content_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));

        // Same allowlisted bytes under a different GitHub wrapper directory,
        // with extra non-plugin files, hash identically (content addressing).
        let repacked = extract_plugin_from_zip_bytes(&plugin_archive("other-wrapper-name")).unwrap();
        assert_eq!(repacked.content_sha256, content.content_sha256);

        // Any allowlisted byte change changes the hash.
        let tampered = extract_plugin_from_zip_bytes(&build_zip(vec![
            ZipEntry::file(
                "cs2-abc1234/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "cs2-abc1234/transform.js".into(),
                format!("{ENTRY_JS} ").into_bytes(),
            ),
            ZipEntry::file(
                "cs2-abc1234/assets/icon.png".into(),
                minimal_png(64, 64),
            ),
        ]))
        .unwrap();
        assert_ne!(tampered.content_sha256, content.content_sha256);

        // A different declared asset changes the hash as well.
        let different_icon = extract_plugin_from_zip_bytes(&build_zip(vec![
            ZipEntry::file(
                "cs2-abc1234/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "cs2-abc1234/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file(
                "cs2-abc1234/assets/icon.png".into(),
                minimal_png(48, 48),
            ),
        ]))
        .unwrap();
        assert_ne!(different_icon.content_sha256, content.content_sha256);
    }

    #[test]
    fn zipball_allows_real_repositories_with_docs_ci_and_many_fixtures() {
        let mut entries = vec![
            ZipEntry::dir("repo-main/".into()),
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file("repo-main/assets/icon.png".into(), minimal_png(64, 64)),
        ];
        for index in 0..200 {
            entries.push(ZipEntry::file(
                format!("repo-main/fixtures/scenario-{index}.jsonl"),
                b"{}\n".to_vec(),
            ));
            entries.push(ZipEntry::file(
                format!("repo-main/.github/workflows/job-{index}.yml"),
                b"on: push".to_vec(),
            ));
        }

        let content =
            extract_plugin_from_zip_bytes(&build_zip(entries)).expect("large real repo accepted");

        assert_eq!(content.entry_rel_path, "transform.js");
        assert_eq!(content.asset_files.len(), 1);
    }

    #[test]
    fn zipball_rejects_missing_manifest_duplicate_wrapper_and_root_files() {
        let missing_manifest = build_zip(vec![
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file("repo-main/assets/icon.png".into(), minimal_png(64, 64)),
        ]);
        assert_eq!(
            extract_plugin_from_zip_bytes(&missing_manifest).unwrap_err(),
            GithubPluginError::MissingManifest
        );

        let two_wrappers = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "other-root/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&two_wrappers).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));

        let root_level_file = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file("transform.js".into(), ENTRY_JS.as_bytes().to_vec()),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&root_level_file).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));
    }

    #[test]
    fn zipball_rejects_duplicate_symlink_and_traversal_entries() {
        let manifest = sample_manifest("clipline_cs2").to_string().into_bytes();

        let duplicate = duplicate_entry_archive();
        assert!(matches!(
            extract_plugin_from_zip_bytes(&duplicate).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));

        let case_folded_duplicate = build_zip(vec![
            ZipEntry::file("repo-main/clipline-plugin.json".into(), manifest.clone()),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file(
                "repo-main/TRANSFORM.JS".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&case_folded_duplicate).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));

        let symlink = build_zip(vec![
            ZipEntry::file("repo-main/clipline-plugin.json".into(), manifest.clone()),
            ZipEntry::with_mode(
                "repo-main/transform.js".into(),
                b"../../etc/passwd".to_vec(),
                0o120777,
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&symlink).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));

        for traversal in [
            "repo-main/../../evil.js",
            "repo-main/assets/../../evil.png",
            "repo-main//transform.js",
            "/repo-main/transform.js",
            "repo-main\\transform.js",
            "repo-main/./transform.js",
        ] {
            let archive = build_zip(vec![
                ZipEntry::file("repo-main/clipline-plugin.json".into(), manifest.clone()),
                ZipEntry::file(traversal.into(), ENTRY_JS.as_bytes().to_vec()),
            ]);
            assert!(
                matches!(
                    extract_plugin_from_zip_bytes(&archive).unwrap_err(),
                    GithubPluginError::UnsafeArchive(_)
                ),
                "{traversal:?} must be rejected"
            );
        }

        let file_and_directory_collision = build_zip(vec![
            ZipEntry::file("repo-main/clipline-plugin.json".into(), manifest),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file("repo-main/assets".into(), b"not a directory".to_vec()),
            ZipEntry::file(
                "repo-main/assets/icon.png".into(),
                minimal_png(64, 64),
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&file_and_directory_collision).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));
    }

    #[test]
    fn zipball_rejects_oversize_manifest_entry_and_asset() {
        let oversize_manifest = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                vec![b'{'; MAX_PLUGIN_MANIFEST_BYTES + 1],
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&oversize_manifest).unwrap_err(),
            GithubPluginError::OversizeFile { .. }
        ));

        let oversize_entry = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                vec![b'x'; MAX_TRANSFORM_JS_BYTES + 1],
            ),
        ]);
        assert_eq!(
            extract_plugin_from_zip_bytes(&oversize_entry).unwrap_err(),
            GithubPluginError::OversizeFile {
                path: "transform.js".into(),
                limit_bytes: MAX_TRANSFORM_JS_BYTES
            }
        );

        let mut oversize_asset = minimal_png(16, 16);
        oversize_asset.resize(MAX_PLUGIN_ASSET_BYTES + 1, 0);
        let archive = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file("repo-main/assets/icon.png".into(), oversize_asset),
        ]);
        assert_eq!(
            extract_plugin_from_zip_bytes(&archive).unwrap_err(),
            GithubPluginError::OversizeFile {
                path: "assets/icon.png".into(),
                limit_bytes: MAX_PLUGIN_ASSET_BYTES
            }
        );
    }

    #[test]
    fn zipball_rejects_git_lfs_pointer_and_invalid_image_assets() {
        let lfs_pointer = format!("{GIT_LFS_POINTER_PREFIX}\noid sha256:abc\nsize 70\n");
        let archive = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file(
                "repo-main/assets/icon.png".into(),
                lfs_pointer.into_bytes(),
            ),
        ]);
        assert_eq!(
            extract_plugin_from_zip_bytes(&archive).unwrap_err(),
            GithubPluginError::GitLfsPointerAsset {
                path: "assets/icon.png".into()
            }
        );

        for bad_image in [
            vec![0xff, 0xd8, 0xff, 0xe0, 0, 16],
            b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
            minimal_png(2048, 64),
        ] {
            let archive = build_zip(vec![
                ZipEntry::file(
                    "repo-main/clipline-plugin.json".into(),
                    sample_manifest("clipline_cs2").to_string().into_bytes(),
                ),
                ZipEntry::file(
                    "repo-main/transform.js".into(),
                    ENTRY_JS.as_bytes().to_vec(),
                ),
                ZipEntry::file("repo-main/assets/icon.png".into(), bad_image),
            ]);
            assert!(matches!(
                extract_plugin_from_zip_bytes(&archive).unwrap_err(),
                GithubPluginError::InvalidPlugin(_)
            ));
        }

        // A declared asset the archive never contains fails closed.
        let missing_asset = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                sample_manifest("clipline_cs2").to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&missing_asset).unwrap_err(),
            GithubPluginError::InvalidPlugin(_)
        ));

        // A manifest that fails protocol validation is rejected as invalid.
        let mut bad_manifest = sample_manifest("cs2");
        bad_manifest["id"] = json!("cs2");
        let archive = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                bad_manifest.to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file("repo-main/assets/icon.png".into(), minimal_png(64, 64)),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&archive).unwrap_err(),
            GithubPluginError::InvalidPlugin(_)
        ));
    }

    #[test]
    fn zipball_rejects_windows_reserved_device_names_in_allowlisted_paths() {
        let mut manifest = sample_manifest("clipline_cs2");
        manifest["assets"] = json!({ "icon": "assets/aux.png" });
        let archive = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                manifest.to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
            ZipEntry::file("repo-main/assets/aux.png".into(), minimal_png(64, 64)),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&archive).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));

        let mut nested_manifest = sample_manifest("clipline_cs2");
        nested_manifest["entry"] = json!("con/transform.js");
        let nested = build_zip(vec![
            ZipEntry::file(
                "repo-main/clipline-plugin.json".into(),
                nested_manifest.to_string().into_bytes(),
            ),
            ZipEntry::file(
                "repo-main/con/transform.js".into(),
                ENTRY_JS.as_bytes().to_vec(),
            ),
        ]);
        assert!(matches!(
            extract_plugin_from_zip_bytes(&nested).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));
    }

    #[test]
    fn zipball_rejects_invalid_zip_and_central_directory_over_cap() {
        assert!(matches!(
            extract_plugin_from_zip_bytes(b"not a zip archive").unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));
        assert!(matches!(
            extract_plugin_from_zip_bytes(&[]).unwrap_err(),
            GithubPluginError::UnsafeArchive(_)
        ));

        let mut entries = vec![ZipEntry::file(
            "repo-main/clipline-plugin.json".into(),
            sample_manifest("clipline_cs2").to_string().into_bytes(),
        )];
        for index in 0..=MAX_ARCHIVE_CENTRAL_DIR_ENTRIES {
            entries.push(ZipEntry::file(
                format!("repo-main/fixtures/{index}.jsonl"),
                Vec::new(),
            ));
        }
        let error = extract_plugin_from_zip_bytes(&build_zip(entries)).unwrap_err();
        assert!(
            matches!(error, GithubPluginError::UnsafeArchive(ref reason) if reason.contains("entries")),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn release_tag_resolution_pins_commit_and_downloads_zipball_by_sha() {
        let api = MockServer::start();
        let codeload = MockServer::start();

        let repo_mock = api.mock(|when, then| {
            when.method(GET)
                .path("/repos/Clipline-CC/clipline-plugin-cs2")
                .header("user-agent", GITHUB_USER_AGENT);
            then.status(200).json_body(repo_json(
                424242,
                "Clipline-CC/clipline-plugin-cs2",
                "main",
            ));
        });
        let release_mock = api.mock(|when, then| {
            when.method(GET)
                .path("/repos/Clipline-CC/clipline-plugin-cs2/releases/latest");
            then.status(200).json_body(json!({ "tag_name": "v1.0.0" }));
        });
        let commit_mock = api.mock(|when, then| {
            when.method(GET)
                .path("/repos/Clipline-CC/clipline-plugin-cs2/commits/v1.0.0");
            then.status(200).json_body(json!({ "sha": COMMIT_SHA }));
        });
        let zip_mock = codeload.mock(|when, then| {
            when.method(GET)
                .path(format!("/Clipline-CC/clipline-plugin-cs2/zip/{COMMIT_SHA}"));
            then.status(200)
                .body(plugin_archive("Clipline-CC-clipline-plugin-cs2-deadbee"));
        });
        let branch_commit_mock = api.mock(|when, then| {
            when.method(GET)
                .path("/repos/Clipline-CC/clipline-plugin-cs2/commits/main");
            then.status(500);
        });

        let staged = GithubEndpoints::httpmock(&api, &codeload)
            .resolve("https://github.com/Clipline-CC/clipline-plugin-cs2")
            .await
            .expect("release install resolves");

        assert_eq!(staged.repo_id, 424242);
        assert_eq!(staged.full_name, "Clipline-CC/clipline-plugin-cs2");
        assert_eq!(
            staged.source_url,
            "https://github.com/Clipline-CC/clipline-plugin-cs2"
        );
        assert_eq!(staged.installed_ref, "v1.0.0");
        assert!(staged.is_release_tag);
        assert_eq!(staged.commit_sha, COMMIT_SHA);
        assert_eq!(staged.producer_id(), "clipline_cs2");
        assert_eq!(staged.manifest.version, "1.0.0");
        assert_eq!(staged.asset_files.len(), 1);

        repo_mock.assert();
        release_mock.assert();
        commit_mock.assert();
        zip_mock.assert();
        assert_eq!(
            branch_commit_mock.calls(),
            0,
            "the default branch must not be resolved when a release exists"
        );
    }

    #[tokio::test]
    async fn missing_release_falls_back_to_the_default_branch_commit() {
        let api = MockServer::start();
        let codeload = MockServer::start();

        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/cs2-tracker");
            then.status(200)
                .json_body(repo_json(99, "acme/cs2-tracker", "feature/nested-branch"));
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/cs2-tracker/releases/latest");
            then.status(404).json_body(json!({ "message": "Not Found" }));
        });
        let branch_mock = api.mock(|when, then| {
            when.method(GET)
                .path("/repos/acme/cs2-tracker/commits/feature%2Fnested-branch");
            then.status(200).json_body(json!({ "sha": COMMIT_SHA }));
        });
        codeload.mock(|when, then| {
            when.method(GET)
                .path(format!("/acme/cs2-tracker/zip/{COMMIT_SHA}"));
            then.status(200).body(plugin_archive("cs2-tracker-main"));
        });

        let staged = GithubEndpoints::httpmock(&api, &codeload)
            .resolve("acme/cs2-tracker")
            .await
            .expect("branch install resolves");

        assert_eq!(staged.repo_id, 99);
        assert_eq!(staged.installed_ref, "feature/nested-branch");
        assert!(!staged.is_release_tag);
        assert_eq!(staged.commit_sha, COMMIT_SHA);
        branch_mock.assert();
    }

    #[tokio::test]
    async fn typed_errors_cover_not_found_empty_repository_and_rate_limits() {
        let api = MockServer::start();
        let codeload = MockServer::start();
        let endpoints = GithubEndpoints::httpmock(&api, &codeload);

        api.mock(|when, then| {
            when.method(GET).path("/repos/nobody/missing");
            then.status(404).json_body(json!({ "message": "Not Found" }));
        });
        assert_eq!(
            endpoints.resolve("nobody/missing").await.unwrap_err(),
            GithubPluginError::NotFoundOrPrivate {
                repo: "nobody/missing".into()
            }
        );

        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/empty");
            then.status(200).json_body(repo_json(7, "acme/empty", "main"));
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/empty/releases/latest");
            then.status(404);
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/empty/commits/main");
            then.status(409)
                .json_body(json!({ "message": "Git Repository is empty." }));
        });
        assert_eq!(
            endpoints.resolve("acme/empty").await.unwrap_err(),
            GithubPluginError::EmptyRepository {
                repo: "acme/empty".into()
            }
        );

        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/limited");
            then.status(403)
                .header("x-ratelimit-remaining", "0")
                .header("x-ratelimit-reset", "1735689600")
                .json_body(json!({ "message": "API rate limit exceeded" }));
        });
        assert_eq!(
            endpoints.resolve("acme/limited").await.unwrap_err(),
            GithubPluginError::RateLimited {
                reset_unix: Some(1735689600)
            }
        );

        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/busy");
            then.status(429).header("retry-after", "60");
        });
        assert_eq!(
            endpoints.resolve("acme/busy").await.unwrap_err(),
            GithubPluginError::RateLimited { reset_unix: None }
        );

        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/blocked");
            then.status(403)
                .json_body(json!({ "message": "Repository access blocked" }));
        });
        assert_eq!(
            endpoints.resolve("acme/blocked").await.unwrap_err(),
            GithubPluginError::NotFoundOrPrivate {
                repo: "acme/blocked".into()
            }
        );
    }

    #[tokio::test]
    async fn redirects_are_followed_only_between_allowlisted_github_hosts() {
        let api = MockServer::start();
        let codeload = MockServer::start();
        let foreign = MockServer::start();
        let endpoints = GithubEndpoints::httpmock(&api, &codeload);

        // A rename redirect inside the API host is followed.
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/moved");
            then.status(301).header("location", "/repos/acme/renamed");
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/renamed");
            then.status(200).json_body(repo_json(5, "acme/renamed", "main"));
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/moved/releases/latest");
            then.status(404);
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/moved/commits/main");
            then.status(200).json_body(json!({ "sha": COMMIT_SHA }));
        });
        codeload.mock(|when, then| {
            when.method(GET)
                .path(format!("/acme/moved/zip/{COMMIT_SHA}"));
            then.status(200).body(plugin_archive("acme-moved"));
        });
        let staged = endpoints.resolve("acme/moved").await.unwrap();
        assert_eq!(staged.full_name, "acme/renamed");

        // A redirect to a foreign host is refused and never contacted.
        let foreign_mock = foreign.mock(|when, then| {
            when.method(GET);
            then.status(200).json_body(repo_json(1, "evil/repo", "main"));
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/evil");
            then.status(302)
                .header("location", format!("{}/steal", foreign.base_url()));
        });
        let error = endpoints.resolve("acme/evil").await.unwrap_err();
        assert!(
            matches!(error, GithubPluginError::DisallowedRedirect { .. }),
            "{error:?}"
        );
        assert_eq!(foreign_mock.calls(), 0);

        // A protocol downgrade on the allowlisted host is refused too.
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/downgrade");
            then.status(302)
                .header("location", "http://api.github.com/repos/acme/downgrade");
        });
        assert!(matches!(
            endpoints.resolve("acme/downgrade").await.unwrap_err(),
            GithubPluginError::DisallowedRedirect { .. }
        ));

        // The fourth hop is refused.
        for index in 0..4 {
            let target = format!("/loop{}", index + 1);
            api.mock(move |when, then| {
                when.method(GET).path(format!("/loop{index}"));
                then.status(307).header("location", target.clone());
            });
        }
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/looping");
            then.status(302).header("location", "/loop0");
        });
        assert_eq!(
            endpoints.resolve("acme/looping").await.unwrap_err(),
            GithubPluginError::TooManyRedirects
        );
    }

    #[tokio::test]
    async fn oversize_archive_is_rejected_before_extraction() {
        let api = MockServer::start();
        let codeload = MockServer::start();

        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/huge");
            then.status(200).json_body(repo_json(11, "acme/huge", "main"));
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/huge/releases/latest");
            then.status(404);
        });
        api.mock(|when, then| {
            when.method(GET).path("/repos/acme/huge/commits/main");
            then.status(200).json_body(json!({ "sha": COMMIT_SHA }));
        });
        codeload.mock(|when, then| {
            when.method(GET).path(format!("/acme/huge/zip/{COMMIT_SHA}"));
            then.status(200)
                .body(vec![0u8; MAX_PLUGIN_ZIP_BYTES + 1]);
        });

        assert_eq!(
            GithubEndpoints::httpmock(&api, &codeload)
                .resolve("acme/huge")
                .await
                .unwrap_err(),
            GithubPluginError::OversizeArchive {
                limit_bytes: MAX_PLUGIN_ZIP_BYTES
            }
        );
    }

    #[test]
    fn production_entry_point_uses_only_the_fixed_github_origins() {
        assert_eq!(GITHUB_API_BASE, "https://api.github.com");
        assert_eq!(GITHUB_CODELOAD_BASE, "https://codeload.github.com");

        let origins = GithubOrigins::new(GITHUB_API_BASE, GITHUB_CODELOAD_BASE).unwrap();
        for allowed in [
            "https://api.github.com/repos/acme/cs2",
            "https://codeload.github.com/acme/cs2/zip/0123456789abcdef0123456789abcdef01234567",
        ] {
            assert!(
                origins.allows(&Url::parse(allowed).unwrap()),
                "{allowed:?} must be allowed"
            );
        }
        for denied in [
            "http://api.github.com/repos/acme/cs2",
            "https://api.github.com.evil.example/repos/acme/cs2",
            "https://evil.example/repos/acme/cs2",
            "https://github.com/acme/cs2",
            "https://127.0.0.1:8080/repos/acme/cs2",
            "https://api.github.com:8443/repos/acme/cs2",
        ] {
            assert!(
                !origins.allows(&Url::parse(denied).unwrap()),
                "{denied:?} must be rejected"
            );
        }
    }

    #[test]
    fn version_dir_name_is_content_addressed_and_total() {
        let digest = "abcdef0123456789".repeat(4);
        assert_eq!(version_dir_name(COMMIT_SHA, &digest), "abcdef012345");
        assert_eq!(
            version_dir_name("ffffffffffffffffffffffffffffffffffffffff", &digest),
            "abcdef012345",
            "the directory name must be content-addressed, not commit-addressed"
        );
        assert_eq!(
            version_dir_name(COMMIT_SHA, &digest.to_ascii_uppercase()),
            "abcdef012345"
        );

        let fallback = version_dir_name(COMMIT_SHA, "not-a-content-hash");
        assert_eq!(fallback.len(), VERSION_DIR_NAME_LEN);
        assert!(fallback
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
        assert_eq!(fallback, version_dir_name(COMMIT_SHA, "not-a-content-hash"));
        assert_ne!(
            fallback,
            version_dir_name(COMMIT_SHA, "another-bad-content-hash")
        );
    }

    #[test]
    fn versioned_write_verifies_and_rewrites_content_addressed_directories() {
        let dir = TestDir::new("clipline-github-plugins", "write-verify");
        let root = dir.path().join("plugins");
        let staged = staged_from_archive("cs2-wrapper");

        let version_dir = write_versioned_plugin_dir_and_verify(&root, &staged).unwrap();
        assert_eq!(
            version_dir,
            root.join("clipline_cs2").join(staged.version_dir())
        );
        assert_eq!(staged.version_dir(), &staged.content_sha256[..12]);
        assert_eq!(
            fs::read(version_dir.join("clipline-plugin.json")).unwrap(),
            staged.manifest_bytes
        );
        assert_eq!(
            fs::read(version_dir.join("transform.js")).unwrap(),
            staged.entry_bytes
        );
        assert_eq!(
            fs::read(version_dir.join("assets/icon.png")).unwrap(),
            staged.asset_files["assets/icon.png"]
        );
        assert!(
            !version_dir.join("README.md").exists(),
            "non-allowlisted archive files must never be written"
        );
        assert_eq!(
            compute_loaded_package_content_sha256(&version_dir).unwrap(),
            staged.content_sha256
        );

        // Re-writing identical content is idempotent.
        assert_eq!(
            write_versioned_plugin_dir_and_verify(&root, &staged).unwrap(),
            version_dir
        );

        // On-disk tampering is detected...
        fs::write(version_dir.join("assets/icon.png"), minimal_png(32, 32)).unwrap();
        assert_ne!(
            compute_loaded_package_content_sha256(&version_dir).unwrap(),
            staged.content_sha256
        );

        // ...and a fresh write replaces the tampered directory with verified bytes.
        let repaired = write_versioned_plugin_dir_and_verify(&root, &staged).unwrap();
        assert_eq!(repaired, version_dir);
        assert_eq!(
            compute_loaded_package_content_sha256(&version_dir).unwrap(),
            staged.content_sha256
        );

        // A missing folder is reported as an invalid package, not a panic.
        fs::remove_dir_all(&version_dir).unwrap();
        assert!(matches!(
            compute_loaded_package_content_sha256(&version_dir).unwrap_err(),
            GithubPluginError::InvalidPlugin(_)
        ));
    }

    #[test]
    fn versioned_write_cleans_up_a_partial_version_directory_on_error() {
        let dir = TestDir::new("clipline-github-plugins", "write-cleanup");
        let root = dir.path().join("plugins");
        let mut staged = staged_from_archive("cs2-wrapper");

        // A staged entry that must be both a file and a directory fails mid-write.
        staged
            .asset_files
            .insert("assets".to_string(), minimal_png(16, 16));

        let error = write_versioned_plugin_dir_and_verify(&root, &staged).unwrap_err();
        assert!(
            matches!(error, GithubPluginError::Io(_)),
            "unexpected error: {error:?}"
        );
        assert!(
            !root
                .join("clipline_cs2")
                .join(staged.version_dir())
                .exists(),
            "the partial version directory must be removed"
        );
        assert!(root.exists(), "the plugins root itself must survive");
    }

    #[test]
    fn sweep_removes_unreferenced_versions_and_empty_producer_directories() {
        let dir = TestDir::new("clipline-github-plugins", "sweep");
        let root = dir.path().join("plugins");
        let active = root.join("clipline_cs2").join("aaaaaaaaaaaa");
        let stale = root.join("clipline_cs2").join("bbbbbbbbbbbb");
        let orphan = root.join("abandoned").join("cccccccccccc");
        for path in [&active, &stale, &orphan] {
            fs::create_dir_all(path).unwrap();
            fs::write(path.join("clipline-plugin.json"), b"{}").unwrap();
        }

        let kept_versions = HashMap::from([(
            "clipline_cs2".to_string(),
            BTreeSet::from(["aaaaaaaaaaaa".to_string()]),
        )]);
        let local_checkout = root.join("my_local_checkout");
        fs::create_dir_all(&local_checkout).unwrap();
        fs::write(local_checkout.join("clipline-plugin.json"), b"{}").unwrap();
        fs::write(local_checkout.join("notes.txt"), b"local source").unwrap();

        let protected_sha_checkout = root.join("protected_dev").join("eeeeeeeeeeee");
        fs::create_dir_all(&protected_sha_checkout).unwrap();
        fs::write(protected_sha_checkout.join("clipline-plugin.json"), b"{}").unwrap();

        sweep_unreferenced_plugin_versions(&root, &kept_versions, Some(&protected_sha_checkout));

        assert!(active.exists(), "the referenced version must survive");
        assert!(!stale.exists(), "unreferenced versions must be removed");
        assert!(!orphan.exists(), "uninstalled producers must be removed");
        assert!(!root.join("abandoned").exists());
        assert!(
            local_checkout.join("notes.txt").exists(),
            "unrecognized local plugin checkouts under plugins/ must never be deleted"
        );
        assert!(
            protected_sha_checkout.join("clipline-plugin.json").exists(),
            "the configured local plugin folder must be excluded from sweep"
        );

        // A missing root is a no-op.
        sweep_unreferenced_plugin_versions(&root.join("does-not-exist"), &kept_versions, None);
    }

    #[test]
    fn sweep_never_follows_reparse_points() {
        let dir = TestDir::new("clipline-github-plugins", "sweep-links");
        let root = dir.path().join("plugins");
        let outside = dir.path().join("outside");
        fs::create_dir_all(root.join("linked").join("dddddddddddd")).unwrap();
        fs::create_dir_all(outside.join("dddddddddddd")).unwrap();
        fs::write(outside.join("keep.txt"), b"keep me").unwrap();

        let link = root.join("linked").join("dddddddddddd");
        if create_dir_link(&link, &outside) {
            sweep_unreferenced_plugin_versions(&root, &HashMap::new(), None);
            assert!(
                outside.join("keep.txt").exists(),
                "a junction inside the plugins root must never be traversed"
            );
        }
        let _ = fs::remove_dir_all(&outside);
    }
}

use serde::{Deserialize, Serialize};

use super::{normalize_relative_asset_path, CS2_GSI_EVENT_SOURCE};

const LOOPBACK_HTTP_PUSH: &str = "loopback_http_push";
const LOG_FILE_TAIL: &str = "log_file_tail";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TelemetryManifestSpec {
    LoopbackHttpPush {
        #[serde(default)]
        auth_mode: HttpPushAuthMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body_token_pointer: Option<String>,
        #[serde(default)]
        ack_unauthorized_200: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup_hint: Option<String>,
    },
    LogFileTail {
        known_locations: Vec<KnownLogLocation>,
        line_prefixes: Vec<String>,
        #[serde(default)]
        backscan_bytes: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup_hint: Option<String>,
    },
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpPushAuthMode {
    #[default]
    BearerHeader,
    BodyToken,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownLogLocation {
    pub root: LogLocationRoot,
    pub rel: String,
    pub filename_glob: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogLocationRoot {
    LocalAppdata,
    Appdata,
    Documents,
    SteamLibrary,
}

impl LogLocationRoot {
    fn label(self) -> &'static str {
        match self {
            Self::LocalAppdata => "Local AppData",
            Self::Appdata => "AppData",
            Self::Documents => "Documents",
            Self::SteamLibrary => "Steam Library",
        }
    }
}

/// Validated manifest telemetry and its serialized permission snapshot shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CanonicalTelemetry {
    Cs2Gsi,
    LoopbackHttpPush(CanonicalLoopbackHttpPush),
    LogFileTail(CanonicalLogFileTail),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalLoopbackHttpPush {
    pub auth_mode: HttpPushAuthMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_token_pointer: Option<String>,
    pub ack_unauthorized_200: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_hint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalLogFileTail {
    pub known_locations: Vec<KnownLogLocation>,
    pub line_prefixes: Vec<String>,
    pub backscan_bytes: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_hint: Option<String>,
}

impl CanonicalTelemetry {
    pub const fn as_source_str(&self) -> &'static str {
        match self {
            Self::Cs2Gsi => CS2_GSI_EVENT_SOURCE,
            Self::LoopbackHttpPush(_) => LOOPBACK_HTTP_PUSH,
            Self::LogFileTail(_) => LOG_FILE_TAIL,
        }
    }

    pub const fn is_cs2_gsi(&self) -> bool {
        matches!(self, Self::Cs2Gsi)
    }

    pub const fn requires_explicit_watermark(&self) -> bool {
        matches!(self, Self::LogFileTail(_))
    }

    pub fn canonical_summary(&self) -> String {
        let (mut summary, setup_hint) = match self {
            Self::Cs2Gsi => return "CS2 Game State Integration".into(),
            Self::LoopbackHttpPush(spec) => {
                let auth = match spec.auth_mode {
                    HttpPushAuthMode::BearerHeader => "bearer header".into(),
                    HttpPushAuthMode::BodyToken => {
                        format!(
                            "body token at {:?}",
                            spec.body_token_pointer.as_deref().unwrap_or_default()
                        )
                    }
                };
                let mut summary = format!("Local HTTP Push ({auth})");
                if spec.ack_unauthorized_200 {
                    summary.push_str(", returns HTTP 200 for unauthorized requests");
                }
                (summary, &spec.setup_hint)
            }
            Self::LogFileTail(spec) => {
                let locations = spec
                    .known_locations
                    .iter()
                    .map(|loc| format!("{} / {}/{}", loc.root.label(), loc.rel, loc.filename_glob))
                    .collect::<Vec<_>>();
                let location_label = if locations.is_empty() {
                    "manual browse".into()
                } else {
                    locations.join(", ")
                };
                let mut summary = format!(
                    "Local Log File Tail (prefixes {:?}, locations {location_label})",
                    spec.line_prefixes
                );
                if spec.backscan_bytes > 0 {
                    summary.push_str(&format!(", backscan up to {} bytes", spec.backscan_bytes));
                }
                (summary, &spec.setup_hint)
            }
        };
        if let Some(hint) = setup_hint {
            summary.push_str(&format!(", setup {hint:?}"));
        }
        summary
    }
}

pub fn is_plugin_hosted_event_source(source: &str) -> bool {
    matches!(
        source,
        CS2_GSI_EVENT_SOURCE | LOOPBACK_HTTP_PUSH | LOG_FILE_TAIL
    )
}

impl TelemetryManifestSpec {
    pub(super) fn canonicalize(&self) -> Result<CanonicalTelemetry, String> {
        match self {
            Self::LoopbackHttpPush {
                auth_mode,
                body_token_pointer,
                ack_unauthorized_200,
                setup_hint,
            } => {
                match auth_mode {
                    HttpPushAuthMode::BodyToken
                        if !body_token_pointer
                            .as_deref()
                            .is_some_and(is_body_token_pointer) =>
                    {
                        return Err("body_token auth requires a JSON Pointer starting with / (at most 128 bytes) in body_token_pointer".into());
                    }
                    HttpPushAuthMode::BearerHeader if body_token_pointer.is_some() => {
                        return Err(
                            "body_token_pointer is only allowed with body_token auth".into()
                        );
                    }
                    _ => {}
                }
                Ok(CanonicalTelemetry::LoopbackHttpPush(
                    CanonicalLoopbackHttpPush {
                        auth_mode: *auth_mode,
                        body_token_pointer: body_token_pointer.clone(),
                        ack_unauthorized_200: *ack_unauthorized_200,
                        setup_hint: canonical_hint(setup_hint.as_deref())?,
                    },
                ))
            }
            Self::LogFileTail {
                known_locations,
                line_prefixes,
                backscan_bytes,
                setup_hint,
            } => {
                if known_locations.len() > 8 {
                    return Err("log_file_tail known_locations allows at most 8 entries".into());
                }
                if !(1..=16).contains(&line_prefixes.len())
                    || line_prefixes.iter().any(|prefix| {
                        prefix.trim().is_empty()
                            || prefix.len() > 128
                            || prefix.chars().any(|ch| ch.is_control() && ch != '\t')
                    })
                {
                    return Err("log_file_tail requires 1 to 16 non-blank line_prefixes of at most 128 bytes each".into());
                }
                // Prefixes are a case-sensitive allowlist. Preserve literal spaces.
                let mut prefixes = line_prefixes.clone();
                prefixes.sort_unstable();
                if prefixes.windows(2).any(|pair| pair[0] == pair[1]) {
                    return Err("log_file_tail line_prefixes must be unique".into());
                }
                if *backscan_bytes > 64 * 1024 {
                    return Err("log_file_tail backscan_bytes cannot exceed 64 KiB".into());
                }
                Ok(CanonicalTelemetry::LogFileTail(CanonicalLogFileTail {
                    known_locations: known_locations
                        .iter()
                        .map(canonical_location)
                        .collect::<Result<_, _>>()?,
                    line_prefixes: prefixes,
                    backscan_bytes: *backscan_bytes,
                    setup_hint: canonical_hint(setup_hint.as_deref())?,
                }))
            }
        }
    }
}

fn is_body_token_pointer(pointer: &str) -> bool {
    pointer.len() <= 128
        && pointer.starts_with('/')
        && pointer
            .split('~')
            .skip(1)
            .all(|part| part.starts_with(['0', '1']))
}

fn canonical_hint(hint: Option<&str>) -> Result<Option<String>, String> {
    hint.map(|hint| {
        let trimmed = hint.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 512 {
            return Err("telemetry setup_hint must contain 1 to 512 characters".into());
        }
        Ok(trimmed.to_owned())
    })
    .transpose()
}

fn canonical_location(location: &KnownLogLocation) -> Result<KnownLogLocation, String> {
    let rel = normalize_relative_asset_path(&location.rel.replace('\\', "/"))
        .filter(|rel| {
            !rel.contains(['<', '>', '"', '|', '*', '?'])
                && !rel.chars().any(char::is_control)
                && rel.split('/').all(|part| !part.ends_with(['.', ' ']))
        })
        .ok_or_else(|| format!("invalid log_file_tail relative path {:?}", location.rel))?;
    let glob = &location.filename_glob;
    if glob.trim().is_empty()
        || glob.len() > 128
        || glob.contains("..")
        || glob.ends_with(['.', ' '])
        || !glob
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b" ._-*?()".contains(&b))
    {
        return Err(format!("invalid log_file_tail filename_glob {glob:?}"));
    }
    Ok(KnownLogLocation {
        rel,
        ..location.clone()
    })
}

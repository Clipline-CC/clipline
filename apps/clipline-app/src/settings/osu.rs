//! osu! API settings persisted in `settings.json`.
//!
//! The OAuth client secret is intentionally not part of this struct. It is
//! stored in Windows Credential Manager under `credential_target`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OsuApiSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_target: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_cleanup_targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_username: Option<String>,
    /// The account connected through Clipline's own osu! application. It takes
    /// precedence over the user's own application above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_username: Option<String>,
    /// osu! no longer accepts the saved sign-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub connection_expired: bool,
}

impl OsuApiSettings {
    pub fn normalize(&mut self) {
        self.client_id = clean_optional(self.client_id.take());
        self.user = clean_optional(self.user.take());
        self.credential_target = clean_optional(self.credential_target.take());
        self.credential_cleanup_targets = std::mem::take(&mut self.credential_cleanup_targets)
            .into_iter()
            .filter_map(|value| clean_optional(Some(value)))
            .collect();
        self.credential_cleanup_targets.sort();
        self.credential_cleanup_targets.dedup();
        self.last_connected_username = clean_optional(self.last_connected_username.take());
        self.connected_user_id = clean_optional(self.connected_user_id.take());
        self.connected_username = clean_optional(self.connected_username.take());
        if self.connected_user_id.is_none() {
            self.connected_username = None;
            self.connection_expired = false;
        }
    }

    /// Whose recordings are being made. With an own application this can be a
    /// user name until the connection was tested.
    pub fn account(&self) -> Option<&str> {
        self.connected_user_id.as_deref().or(self.user.as_deref())
    }

    /// Whether a recording made for `account` belongs to the current one.
    pub fn is_account(&self, account: &str) -> bool {
        if let Some(connected) = &self.connected_user_id {
            return connected == account;
        }
        [&self.user, &self.last_connected_username]
            .into_iter()
            .flatten()
            .any(|own| own.trim_start_matches('@').eq_ignore_ascii_case(account.trim_start_matches('@')))
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Some(client_id) = self.client_id.as_deref() {
            if client_id.parse::<u64>().is_err() {
                return Err("osu! client id must be a number".into());
            }
        }
        Ok(())
    }
}

fn clean_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

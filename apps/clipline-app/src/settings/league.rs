//! League of Legends recording gates and combo strip settings.
//!
//! When any category is switched off, automatic recording of detected League
//! games consults the local client's queue tag before starting. Manual
//! session recording always bypasses the gate.

use clipline_lol::LeagueQueueCategory;
use serde::{Deserialize, Serialize};

fn record_default() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ComboCorner {
    TopLeft,
    TopRight,
    #[default]
    BottomLeft,
    BottomRight,
}

impl ComboCorner {
    pub(crate) fn right(self) -> bool {
        matches!(self, Self::TopRight | Self::BottomRight)
    }

    pub(crate) fn top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }
}

fn single_decoder() -> u8 {
    1
}

fn default_combo_size_percent() -> u8 {
    100
}

/// Categories and combo recording default on unless explicitly disabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeagueModeSettings {
    #[serde(default = "record_default")]
    pub record_combo_inputs: bool,
    #[serde(default)]
    pub combo_corner: ComboCorner,
    #[serde(default = "default_combo_size_percent")]
    pub combo_size_percent: u8,
    #[serde(default = "single_decoder")]
    pub combo_decoders: u8,
    /// Omitted actions follow League's bindings. Overrides never enable recording.
    #[serde(default)]
    pub combo_overrides: clipline_lol::bindings::Overrides,
    #[serde(default = "record_default")]
    pub record_ranked_solo_duo: bool,
    #[serde(default = "record_default")]
    pub record_ranked_flex: bool,
    #[serde(default = "record_default")]
    pub record_normal: bool,
    #[serde(default = "record_default")]
    pub record_aram: bool,
    #[serde(default = "record_default")]
    pub record_arena: bool,
    #[serde(default = "record_default")]
    pub record_custom: bool,
    #[serde(default = "record_default")]
    pub record_replay: bool,
    #[serde(default = "record_default")]
    pub record_other: bool,
    /// Policy when the local client lookup fails or is unavailable.
    #[serde(default = "record_default")]
    pub record_unknown: bool,
}

impl Default for LeagueModeSettings {
    fn default() -> Self {
        Self {
            record_combo_inputs: true,
            combo_corner: ComboCorner::default(),
            combo_size_percent: default_combo_size_percent(),
            combo_decoders: single_decoder(),
            combo_overrides: Default::default(),
            record_ranked_solo_duo: true,
            record_ranked_flex: true,
            record_normal: true,
            record_aram: true,
            record_arena: true,
            record_custom: true,
            record_replay: true,
            record_other: true,
            record_unknown: true,
        }
    }
}

impl LeagueModeSettings {
    /// Only category settings determine whether a queue verdict is still valid.
    pub(crate) fn queue_policy(&self) -> [bool; 9] {
        [
            self.record_ranked_solo_duo,
            self.record_ranked_flex,
            self.record_normal,
            self.record_aram,
            self.record_arena,
            self.record_custom,
            self.record_replay,
            self.record_other,
            self.record_unknown,
        ]
    }

    /// A gate exists only when at least one category is switched off.
    pub fn has_gate(&self) -> bool {
        self.queue_policy().contains(&false)
    }

    /// Whether a detected game with this queue tag may be recorded
    /// automatically. `None` is the unknown tag (lookup failure).
    pub fn allows(&self, category: Option<&LeagueQueueCategory>) -> bool {
        match category {
            Some(LeagueQueueCategory::RankedSoloDuo) => self.record_ranked_solo_duo,
            Some(LeagueQueueCategory::RankedFlex) => self.record_ranked_flex,
            Some(LeagueQueueCategory::Normal) => self.record_normal,
            Some(LeagueQueueCategory::Aram) => self.record_aram,
            Some(LeagueQueueCategory::Arena) => self.record_arena,
            Some(LeagueQueueCategory::Custom) => self.record_custom,
            Some(LeagueQueueCategory::Replay) => self.record_replay,
            Some(LeagueQueueCategory::Other) => self.record_other,
            None => self.record_unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ComboCorner, LeagueModeSettings};
    use crate::settings::AppSettings;
    use clipline_lol::bindings::Overrides;
    use clipline_test_utils::TestDir;

    #[test]
    fn combo_settings_defaults_round_trip_and_validation() {
        let legacy: LeagueModeSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy.combo_size_percent, 100);
        assert!(legacy.record_combo_inputs && legacy.combo_corner == ComboCorner::BottomLeft && legacy.combo_decoders == 1);

        let dir = TestDir::new("clipline-settings", "league-combo");
        let path = dir.path().join("settings.json");
        let mut s = AppSettings::default();
        s.league.record_combo_inputs = false;
        s.league.combo_corner = ComboCorner::TopRight;
        s.league.combo_size_percent = 75;
        s.league.combo_decoders = 3;
        s.league.combo_overrides = Overrides::from([("q".into(), "Q, Ctrl+Shift+M4".into()), ("vision".into(), "off".into())]);
        s.save_to(&path).unwrap();
        let loaded = AppSettings::load_from(&path).unwrap();
        assert_eq!(loaded.league, s.league);
        let opts = loaded.to_service_options(None).unwrap();
        assert!(!opts.record_combo_inputs && opts.combo_overrides == s.league.combo_overrides);

        for bad in [0, 5, u8::MAX] {
            let mut invalid = AppSettings::default();
            invalid.league.combo_decoders = bad;
            assert!(invalid.validate().is_err());
        }
        let mut dup = AppSettings::default();
        dup.league.combo_overrides = Overrides::from([("d".into(), "D, Shift+M5".into()), ("f".into(), "shift+Mouse5".into())]);
        assert!(dup.validate().is_err());
        dup.league.combo_overrides = Overrides::from([("attack".into(), "A".into())]);
        assert!(dup.save_to(&path).is_err());
    }

    #[test]
    fn combo_size_accepts_only_display_presets() {
        let mut settings = AppSettings::default();
        for percent in [0, 49, 50, 75, 99, 100, 125, 126, u8::MAX] {
            settings.league.combo_size_percent = percent;
            assert_eq!(settings.validate().is_ok(), matches!(percent, 50 | 75 | 100 | 125));
        }
    }
}

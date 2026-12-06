//! Plugin ID grammar: `[a-z0-9][a-z0-9_]{0,63}`.
//!
//! Disjoint from `custom-*` and `steam-*` by construction (hyphens disallowed)
//! and aligned with `game_plugins::validate_game_profile_id` and settings keys.

pub const MAX_PLUGIN_ID_LEN: usize = 64;

pub const LEAGUE_OF_LEGENDS_ID: &str = "league_of_legends";
pub const VALORANT_ID: &str = "valorant";
pub const CS2_ID: &str = "cs2";
pub const OSU_ID: &str = "osu";

pub const RESERVED_BUILT_IN_IDS: &[&str] = &[LEAGUE_OF_LEGENDS_ID, VALORANT_ID, CS2_ID, OSU_ID];

pub fn reserved_built_in_id(id: &str) -> Option<&'static str> {
    RESERVED_BUILT_IN_IDS
        .iter()
        .copied()
        .find(|built_in| *built_in == id)
}

pub fn validate_plugin_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_PLUGIN_ID_LEN {
        return Err(format!(
            "plugin id {id:?} must be between 1 and {MAX_PLUGIN_ID_LEN} characters"
        ));
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err(format!(
            "plugin id {id:?} must start with an ASCII lowercase letter or digit"
        ));
    }
    if bytes[1..]
        .iter()
        .any(|b| !(b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_'))
    {
        return Err(format!(
            "plugin id {id:?} may contain only ASCII lowercase letters, digits, and '_'"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_grammar_accepts_valid_and_rejects_invalid_ids() {
        for valid in ["a", "0", "cs2", "league_of_legends", "a__b", "a_b"] {
            assert!(validate_plugin_id(valid).is_ok(), "{valid} should be valid");
        }
        let max_len = "a".repeat(64);
        assert!(validate_plugin_id(&max_len).is_ok());

        let too_long = "a".repeat(65);
        for invalid in [
            "",
            "_leading",
            "my-game",
            "custom-1",
            "steam-730",
            "CS2",
            "cs2/evil",
            "cs2\\evil",
            "cs2.json",
            "cs2 game",
            &too_long,
        ] {
            assert!(
                validate_plugin_id(invalid).is_err(),
                "{invalid:?} must be rejected"
            );
        }
    }
}

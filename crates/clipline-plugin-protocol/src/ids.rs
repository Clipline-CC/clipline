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

/// Windows reserves these stems for devices, with or without an extension, in every
/// directory. Plugin ids double as directory and icon-cache file names, so they must
/// never collide with them.
const WINDOWS_RESERVED_DEVICE_STEMS: &[&str] = &["con", "prn", "aux", "nul"];

pub fn reserved_built_in_id(id: &str) -> Option<&'static str> {
    RESERVED_BUILT_IN_IDS
        .iter()
        .copied()
        .find(|built_in| *built_in == id)
}

/// Returns true for `con`, `prn`, `aux`, `nul`, `com1`..`com9`, and `lpt1`..`lpt9`.
/// Ids are already lowercase by grammar, so no case folding is needed.
fn is_windows_reserved_device_name(id: &str) -> bool {
    if WINDOWS_RESERVED_DEVICE_STEMS.contains(&id) {
        return true;
    }
    ["com", "lpt"].iter().any(|prefix| {
        id.strip_prefix(prefix).is_some_and(|digit| {
            matches!(digit, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
        })
    })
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
    if is_windows_reserved_device_name(id) {
        return Err(format!(
            "plugin id {id:?} collides with a reserved Windows device name"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_id_rejects_windows_reserved_device_names() {
        for reserved in ["con", "prn", "aux", "nul"] {
            assert_eq!(
                validate_plugin_id(reserved),
                Err(format!(
                    "plugin id {reserved:?} collides with a reserved Windows device name"
                )),
                "{reserved} must be rejected"
            );
        }
        for index in 1..=9 {
            for stem in ["com", "lpt"] {
                let reserved = format!("{stem}{index}");
                assert!(
                    validate_plugin_id(&reserved).is_err(),
                    "{reserved} must be rejected"
                );
            }
        }
        // Only the exact device names are reserved; similar-looking ids stay legal.
        for allowed in ["console", "com0", "com10", "lpt0", "lpt10", "auxiliary", "nulls"] {
            assert!(
                validate_plugin_id(allowed).is_ok(),
                "{allowed} should stay valid"
            );
        }
    }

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

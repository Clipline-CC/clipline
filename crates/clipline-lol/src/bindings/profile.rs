use super::{Shortcut, CONTROLS};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

const MAX_BYTES: usize = 1024 * 1024;
const MAX_CHAMPIONS: usize = 512;
const INI: &str = "input.ini";
const JSON: &str = "PersistedSettings.json";
const METADATA: &str =
    "Riot Games/Metadata/league_of_legends.live/league_of_legends.live.product_settings.yaml";

static EVENTS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    CONTROLS
        .iter()
        .flat_map(|c| c.events())
        .map(|(event, _)| event)
        .collect()
});

pub(super) fn champion_key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

// The empty key is reserved for global settings. Never let a malformed
// champion section collapse into that key.
fn section(name: &str) -> Option<String> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("GameEvents") {
        return Some(String::new());
    }
    let (group, champion) = name.split_once('.')?;
    if !group.eq_ignore_ascii_case("GameEvents") || champion.contains('.') || champion.len() > 64 {
        return None;
    }
    let key = champion_key(champion);
    (!key.is_empty()).then_some(key)
}

fn field<'a>(object: &'a Value, name: &str) -> Option<&'a Value> {
    object
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v)
}

// Compare the parsed keys before conflicts are resolved. A manual override
// can free a shortcut that is shadowed in the automatic preview.
#[derive(Clone, Debug, Eq)]
struct Assignment(String);

impl PartialEq for Assignment {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0 || Shortcut::alternates(&self.0).eq(Shortcut::alternates(&other.0))
    }
}

type Events = BTreeMap<String, Assignment>;

/// A single save, including any per-champion overrides in that save.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    global: Events,
    champions: BTreeMap<String, Events>,
}

impl Profile {
    pub fn ini(text: &str) -> Option<Self> {
        if text.len() > MAX_BYTES {
            return None;
        }
        let mut profile = Self::default();
        let mut current = None;
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with([';', '#']) {
                continue;
            }
            if line.starts_with('[') {
                current = section(line.strip_prefix('[')?.strip_suffix(']')?);
            } else if let Some(champion) = &current {
                let (name, value) = line.split_once('=')?;
                profile.insert(champion, name, Some(value))?;
            }
        }
        profile.valid()
    }

    pub fn persisted(text: &str) -> Option<Self> {
        if text.len() > MAX_BYTES {
            return None;
        }
        let root: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let mut profile = Self::default();
        for file in field(&root, "files")?.as_array()? {
            if !field(file, "name")?.as_str()?.eq_ignore_ascii_case(INI) {
                continue;
            }
            for group in field(file, "sections")?.as_array()? {
                let Some(champion) = section(field(group, "name")?.as_str()?) else {
                    continue;
                };
                for setting in field(group, "settings")?.as_array()? {
                    let name = field(setting, "name")?.as_str()?;
                    profile.insert(
                        &champion,
                        name,
                        field(setting, "value").and_then(Value::as_str),
                    )?;
                }
            }
        }
        profile.valid()
    }

    fn valid(self) -> Option<Self> {
        (!self.global.is_empty() || !self.champions.is_empty()).then_some(self)
    }

    fn insert(&mut self, champion: &str, name: &str, value: Option<&str>) -> Option<()> {
        let name = name.trim().to_ascii_lowercase();
        if !EVENTS.contains(&name) {
            return Some(());
        }
        let value = value?.trim();
        // An empty assignment or an unsupported complete key suppresses
        // defaults. An unfinished bracket group signals a torn save.
        if value.len() > 256
            || value.split(',').any(|raw| {
                let raw = raw.trim();
                !raw.is_empty() && (raw.starts_with('[') != raw.ends_with(']'))
            })
        {
            return None;
        }
        let events = if champion.is_empty() {
            &mut self.global
        } else {
            self.champions.entry(champion.to_owned()).or_default()
        };
        events.insert(name, Assignment(value.to_owned()));
        (self.champions.len() <= MAX_CHAMPIONS).then_some(())
    }

    pub fn get(&self, champion: &str, event: &str) -> Option<&str> {
        self.lookup(&champion_key(champion), &event.to_ascii_lowercase())
            .map(|(value, _)| value)
    }

    // Resolve an already normalized name and retain its priority.
    pub(super) fn lookup(&self, champion: &str, event: &str) -> Option<(&str, bool)> {
        if let Some(value) = self
            .champions
            .get(champion)
            .and_then(|events| events.get(event))
        {
            return Some((&value.0, true));
        }
        self.global
            .get(event)
            .map(|value| (value.0.as_str(), false))
    }
}

/// Keep the last complete save while League rewrites its settings.
pub struct Profiles {
    config_dir: Option<PathBuf>,
    profile: Profile,
    source: &'static str,
    modified: Option<SystemTime>,
}

impl Profiles {
    pub fn new(config_dir: Option<PathBuf>) -> Self {
        let mut profiles = Self {
            config_dir,
            profile: Profile::default(),
            source: "Defaults",
            modified: None,
        };
        profiles.refresh();
        profiles
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    pub fn source(&self) -> &'static str {
        self.source
    }

    /// Reload entire snapshots, including for same-timestamp rewrites.
    /// PersistedSettings wins a tie. Never merge an older champion section.
    pub fn refresh(&mut self) -> bool {
        let Some(dir) = &self.config_dir else {
            return false;
        };
        let mut candidates = [JSON, INI].map(|name| {
            let path = dir.join(name);
            let modified = path.metadata().and_then(|m| m.modified()).ok();
            (modified, name, path)
        });
        candidates.sort_by_key(|(time, _, _)| std::cmp::Reverse(*time));
        for (modified, name, path) in candidates {
            let Some(time) = modified else { continue };
            // Keep the last successful snapshot ahead of any older fallback
            // while the winning file is missing or only partly written.
            if name != self.source
                && (modified, name == JSON) < (self.modified, self.source == JSON)
            {
                continue;
            }
            let Some(text) = read_bounded(&path, time) else {
                continue;
            };
            let parsed = if name == JSON {
                Profile::persisted(&text)
            } else {
                Profile::ini(&text)
            };
            if let Some(profile) = parsed {
                let changed = self.profile != profile;
                self.profile = profile;
                self.modified = modified;
                self.source = name;
                return changed;
            }
        }
        false
    }
}

fn read_bounded(path: &Path, modified: SystemTime) -> Option<String> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return None;
    }
    let mut contents = String::new();
    (&file)
        .take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut contents)
        .ok()?;
    (contents.len() as u64 == meta.len() && file.metadata().ok()?.modified().ok()? == modified)
        .then_some(contents)
}

/// Use the running installation when known. Otherwise consult Riot's live
/// product metadata, without probing any game files or scanning drives.
pub fn config_dir(executable: Option<&Path>) -> Option<PathBuf> {
    if let Some(exe) = executable {
        let game = exe.parent()?;
        if exe
            .file_name()?
            .eq_ignore_ascii_case("League of Legends.exe")
            && game.file_name()?.eq_ignore_ascii_case("Game")
        {
            return Some(game.parent()?.join("Config"));
        }
        return None;
    }
    let program_data =
        std::env::var_os("ProgramData").or_else(|| std::env::var_os("PROGRAMDATA"))?;
    config_from_metadata(Path::new(&program_data))
}

fn config_from_metadata(program_data: &Path) -> Option<PathBuf> {
    let metadata = program_data.join(METADATA);
    let text = read_bounded(&metadata, metadata.metadata().ok()?.modified().ok()?)?;
    install_root(&text).map(|root| root.join("Config"))
}

fn install_root(text: &str) -> Option<PathBuf> {
    for line in text.trim_start_matches('\u{feff}').lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name
            .trim()
            .eq_ignore_ascii_case("product_install_full_path")
        {
            continue;
        }
        let value = value.trim();
        let path = if value.starts_with('"') {
            serde_json::from_str::<String>(value).ok()?
        } else if value.starts_with('\'') {
            value
                .strip_prefix('\'')?
                .strip_suffix('\'')?
                .replace("''", "'")
        } else {
            value.split(" #").next()?.trim().to_owned()
        };
        let root = PathBuf::from(path);
        return root.is_absolute().then_some(root);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn metadata_fallback_reads_only_the_live_product_installation() {
        // Keep the fixture inside the test build, independent of ProgramData.
        let exe = std::env::current_exe().unwrap();
        let dir = exe
            .parent()
            .unwrap()
            .join(format!("metadata-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let metadata = dir.join("Riot Games/Metadata/league_of_legends.live/league_of_legends.live.product_settings.yaml");
        fs::create_dir_all(metadata.parent().unwrap()).unwrap();
        let root = dir.join("Riot Games").join("League of Legends");
        let quoted = serde_json::to_string(&root).unwrap();
        fs::write(
            metadata,
            format!("---\nproduct_install_root: ignored\nProduct_Install_Full_Path: {quoted}\n"),
        )
        .unwrap();
        let config = config_from_metadata(&dir);
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(config, Some(root.join("Config")));
    }

    #[test]
    fn missing_relative_and_incomplete_install_paths_are_ignored() {
        for text in [
            "product_install_root: elsewhere",
            "product_install_full_path: ../League",
            "product_install_full_path: \"unfinished",
        ] {
            assert!(install_root(text).is_none());
        }
    }

    #[cfg(windows)]
    #[test]
    fn escaped_windows_path_in_product_settings_is_decoded() {
        assert_eq!(
            install_root(r#"product_install_full_path: "D:\\Riot Games\\League of Legends""#),
            Some(PathBuf::from(r"D:\Riot Games\League of Legends"))
        );
    }
}

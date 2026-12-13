//! Resolve League's cast and inventory controls (global, per-champion, manual overrides).
use clipline_events::LeagueAction;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

pub type Overrides = BTreeMap<String, String>;

const MAX_BYTES: usize = 1024 * 1024;
const INI: &str = "input.ini";
const JSON: &str = "PersistedSettings.json";
const METADATA: &str = "Riot Games/Metadata/league_of_legends.live/league_of_legends.live.product_settings.yaml";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Key {
    Character(u8), Function(u8), Numpad(u8), Mouse(u8),
    Space, Tab, Backtick, Minus, Equals, LeftBracket, RightBracket, Backslash, Comma, Period, Semicolon, Quote, CapsLock, Backspace,
}

const SPECIALS: &[(Key, &str, &[&str])] = &[
    (Key::Space, "Space", &["SPACE", "SPACEBAR"]), (Key::Tab, "Tab", &["TAB"]),
    (Key::CapsLock, "Caps", &["CAPSLOCK", "CAPS"]), (Key::Backspace, "Backspace", &["BACKSPACE"]),
    (Key::Backtick, "`", &["BACKTICK", "TILDE", "`"]), (Key::Minus, "-", &["MINUS", "-"]),
    (Key::Equals, "=", &["EQUALS", "="]), (Key::LeftBracket, "[", &["LBRACKET", "["]),
    (Key::RightBracket, "]", &["RBRACKET", "]"]), (Key::Backslash, "\\", &["BACKSLASH", "\\"]),
    (Key::Comma, "Comma", &["COMMA"]), (Key::Period, ".", &["PERIOD", "."]),
    (Key::Semicolon, ";", &["SEMICOLON", ";"]), (Key::Quote, "'", &["QUOTE", "'"]),
];

impl Key {
    fn parse(raw: &str) -> Option<Self> {
        let key = raw.trim().to_ascii_uppercase().replace(' ', "");
        let num = |p: &str, lo, hi| key.strip_prefix(p)?.parse::<u8>().ok().filter(|n| (lo..=hi).contains(n));
        if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() { return Some(Self::Character(key.as_bytes()[0])); }
        if let Some(n) = num("F", 1, 12) { return Some(Self::Function(n)); }
        if let Some(n) = num("NUMPAD", 0, 9).or_else(|| num("NUM", 0, 9)) { return Some(Self::Numpad(n)); }
        if let Some(n) = ["BUTTON", "MOUSE", "M"].into_iter().find_map(|p| num(p, 1, 5)) { return Some(Self::Mouse(n)); }
        SPECIALS.iter().find_map(|&(k, _, aliases)| aliases.contains(&key.as_str()).then_some(k))
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Modifiers { pub ctrl: bool, pub shift: bool, pub alt: bool }

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Shortcut { pub key: Key, pub modifiers: Modifiers }

impl Shortcut {
    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split('+').map(str::trim);
        let (key, mut modifiers) = (Key::parse(parts.next_back()?)?, Modifiers::default());
        for part in parts {
            let flag = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut modifiers.ctrl, "shift" => &mut modifiers.shift, "alt" => &mut modifiers.alt, _ => return None,
            };
            if std::mem::replace(flag, true) { return None; }
        }
        Some(Self { key, modifiers })
    }
    fn alternates(value: &str) -> impl Iterator<Item = Self> + '_ {
        value.split(',').take(2).filter_map(|raw| {
            let inner = raw.trim().strip_prefix('[')?.strip_suffix(']')?;
            Self::parse(&inner.split(']').map(|s| s.trim_start().trim_start_matches('[')).collect::<Vec<_>>().join("+"))
        })
    }
    pub fn label(self) -> String {
        let mut out = String::new();
        for (on, name) in [(self.modifiers.ctrl, "Ctrl+"), (self.modifiers.shift, "Shift+"), (self.modifiers.alt, "Alt+")] {
            if on { out.push_str(name); }
        }
        match self.key {
            Key::Character(c) => out.push(char::from(c)), Key::Function(n) => out.push_str(&format!("F{n}")),
            Key::Numpad(n) => out.push_str(&format!("Num{n}")), Key::Mouse(n) => out.push_str(&format!("M{n}")),
            k => out.push_str(SPECIALS.iter().find(|&&(sk, _, _)| sk == k).unwrap().1),
        }
        out
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot { Spell(LeagueAction), Item(u8) }

use LeagueAction::{D, E, F, Q, R, W};
use Slot::{Item, Spell};

const CONTROLS: [(&str, &str, &str, Slot); 13] = [
    ("q", "Spell1", "Q", Spell(Q)), ("w", "Spell2", "W", Spell(W)), ("e", "Spell3", "E", Spell(E)), ("r", "Spell4", "R", Spell(R)),
    ("d", "AvatarSpell1", "D", Spell(D)), ("f", "AvatarSpell2", "F", Spell(F)),
    ("item1", "Item1", "1", Item(0)), ("item2", "Item2", "2", Item(1)), ("item3", "Item3", "3", Item(2)),
    ("vision", "VisionItem", "4", Item(6)),
    ("item4", "Item4", "5", Item(3)), ("item5", "Item5", "6", Item(4)), ("item6", "Item6", "7", Item(5)),
];

fn control_events(suffix: &str, slot: Slot) -> impl Iterator<Item = (String, Option<&'static str>)> + '_ {
    let primary = if matches!(slot, Item(_)) { "Use" } else { "Cast" };
    [(primary, Some("")), ("NormalCast", None), ("SmartCast", Some("Shift+")), ("SmartCastWithIndicator", None),
     ("SelfCast", Some("Alt+")), ("SmartPlusSelfCast", None), ("SmartPlusSelfCastWithIndicator", None)]
        .into_iter().map(move |(p, m)| (format!("evt{p}{suffix}").to_ascii_lowercase(), m))
}

static EVENTS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    CONTROLS.iter().flat_map(|&(_, suf, _, slot)| control_events(suf, slot).map(|(e, _)| e)).collect()
});

pub fn validate_overrides(overrides: &Overrides) -> Result<(), String> {
    let mut claimed = HashSet::new();
    for (id, value) in overrides {
        if !CONTROLS.iter().any(|&(cid, ..)| cid == id) { return Err("Unknown League combo action.".into()); }
        if value.eq_ignore_ascii_case("off") { continue; }
        if value.len() > 64 || value.split(',').count() > 2 { return Err(format!("Choose at most two shortcuts for {id}.")); }
        for raw in value.split(',') {
            let s = Shortcut::parse(raw).ok_or_else(|| format!("Unsupported League shortcut for {id}."))?;
            if !claimed.insert(s) { return Err(format!("{} is assigned twice in League combo overrides.", s.label())); }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bindings(pub Vec<(Shortcut, Slot)>);

impl Bindings {
    pub fn resolve(profile: &Profile, champion: &str, manual: &Overrides) -> Self {
        let (mut out, mut claimed, mut specific, mut configured, mut defaults) = (Vec::new(), HashSet::new(), Vec::new(), Vec::new(), Vec::new());
        let mut assign = |s, slot| if claimed.insert(s) { out.push((s, slot)); };
        let champ = champion_key(champion);
        for (id, suffix, default, slot) in CONTROLS {
            if let Some(m) = manual.get(id) { for s in m.split(',').take(2).filter_map(Shortcut::parse) { assign(s, slot); } continue; }
            for (event, modifier) in control_events(suffix, slot) {
                if let Some((val, is_champ)) = profile.lookup(&champ, &event) {
                    (if is_champ { &mut specific } else { &mut configured }).extend(Shortcut::alternates(val).map(|s| (s, slot)));
                } else if let Some(m) = modifier {
                    defaults.push((Shortcut::parse(&format!("{m}{default}")).unwrap(), slot));
                }
            }
        }
        for (s, slot) in specific.into_iter().chain(configured).chain(defaults) { assign(s, slot); }
        Self(out)
    }

    pub fn labels(&self, id: &str) -> String {
        let Some(&(_, _, _, target)) = CONTROLS.iter().find(|&&(cid, ..)| cid == id) else { return String::new() };
        self.0.iter().filter(|(_, s)| *s == target).map(|(k, _)| k.label()).collect::<Vec<_>>().join(", ")
    }
}

fn champion_key(name: &str) -> String { name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect() }

fn section(name: &str) -> Option<String> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("GameEvents") { return Some(String::new()); }
    let (group, champ) = name.split_once('.')?;
    if !group.eq_ignore_ascii_case("GameEvents") || champ.contains('.') || champ.len() > 64 { return None; }
    let key = champion_key(champ);
    (!key.is_empty()).then_some(key)
}

fn field<'a>(obj: &'a Value, name: &str) -> Option<&'a Value> {
    obj.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
}

#[derive(Clone, Debug, Eq)]
struct Assignment(String);
impl PartialEq for Assignment {
    fn eq(&self, o: &Self) -> bool { self.0 == o.0 || Shortcut::alternates(&self.0).eq(Shortcut::alternates(&o.0)) }
}

type Events = BTreeMap<String, Assignment>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile { global: Events, champions: BTreeMap<String, Events> }

impl Profile {
    pub fn ini(text: &str) -> Option<Self> {
        if text.len() > MAX_BYTES { return None; }
        let (mut p, mut cur) = (Self::default(), None);
        for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with([';', '#']) { continue; }
            if line.starts_with('[') { cur = section(line.strip_prefix('[')?.strip_suffix(']')?); }
            else if let Some(champ) = &cur { let (k, v) = line.split_once('=')?; p.insert(champ, k, Some(v))?; }
        }
        (!p.global.is_empty() || !p.champions.is_empty()).then_some(p)
    }

    pub fn persisted(text: &str) -> Option<Self> {
        if text.len() > MAX_BYTES { return None; }
        let (root, mut p): (Value, _) = (serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?, Self::default());
        for file in field(&root, "files")?.as_array()? {
            if !field(file, "name")?.as_str()?.eq_ignore_ascii_case(INI) { continue; }
            for group in field(file, "sections")?.as_array()? {
                let Some(champ) = section(field(group, "name")?.as_str()?) else { continue };
                for s in field(group, "settings")?.as_array()? {
                    p.insert(&champ, field(s, "name")?.as_str()?, field(s, "value").and_then(Value::as_str))?;
                }
            }
        }
        (!p.global.is_empty() || !p.champions.is_empty()).then_some(p)
    }

    fn insert(&mut self, champ: &str, name: &str, value: Option<&str>) -> Option<()> {
        let name = name.trim().to_ascii_lowercase();
        if !EVENTS.contains(&name) { return Some(()); }
        let val = value?.trim();
        if val.len() > 256 || val.split(',').any(|r| { let r = r.trim(); !r.is_empty() && (r.starts_with('[') != r.ends_with(']')) }) { return None; }
        (if champ.is_empty() { &mut self.global } else { self.champions.entry(champ.to_owned()).or_default() }).insert(name, Assignment(val.to_owned()));
        (self.champions.len() <= 512).then_some(())
    }

    pub fn get(&self, champion: &str, event: &str) -> Option<&str> { self.lookup(&champion_key(champion), &event.to_ascii_lowercase()).map(|(v, _)| v) }
    fn lookup(&self, champ: &str, event: &str) -> Option<(&str, bool)> {
        self.champions.get(champ).and_then(|e| e.get(event)).map(|v| (v.0.as_str(), true))
            .or_else(|| self.global.get(event).map(|v| (v.0.as_str(), false)))
    }
}

pub struct Profiles { config_dir: Option<PathBuf>, profile: Profile, source: &'static str, modified: Option<SystemTime> }

impl Profiles {
    pub fn new(config_dir: Option<PathBuf>) -> Self {
        let mut p = Self { config_dir, profile: Profile::default(), source: "Defaults", modified: None };
        p.refresh();
        p
    }
    pub fn profile(&self) -> &Profile { &self.profile }
    pub fn source(&self) -> &'static str { self.source }

    pub fn refresh(&mut self) -> bool {
        let Some(dir) = &self.config_dir else { return false };
        let mut files = [JSON, INI].map(|name| {
            let path = dir.join(name);
            let modified = path.metadata().and_then(|m| m.modified());
            (modified, name, path)
        });
        let missing = |m: &std::io::Result<SystemTime>| m.as_ref().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        // A confirmed deletion allows immediate fallback to the other file.
        let deleted = files.iter().any(|(m, name, _)| *name == self.source && missing(m));
        if deleted && files.iter().all(|(m, _, _)| missing(m)) {
            self.source = "Defaults";
            self.modified = None;
            self.profile = Profile::default();
            return true;
        }
        files.sort_by_key(|(t, _, _)| std::cmp::Reverse(t.as_ref().ok().copied()));
        for (modified, name, path) in files {
            let Ok(time) = modified else { continue };
            if !deleted && name != self.source && (Some(time), name == JSON) < (self.modified, self.source == JSON) {
                continue;
            }
            let Some(text) = read_bounded(&path, time) else { continue };
            if let Some(profile) = if name == JSON { Profile::persisted(&text) } else { Profile::ini(&text) } {
                let changed = self.profile != profile;
                self.profile = profile;
                self.modified = Some(time);
                self.source = name;
                return changed;
            }
        }
        // Keep the last good bindings through a torn write. If the next refresh
        // also fails to read this source, allow an older valid alternative.
        self.modified = None;
        false
    }
}

fn read_bounded(path: &Path, modified: SystemTime) -> Option<String> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 { return None; }
    let mut text = String::new();
    (&file).take(MAX_BYTES as u64 + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 == meta.len() && file.metadata().ok()?.modified().ok()? == modified).then_some(text)
}

pub fn config_dir(executable: Option<&Path>) -> Option<PathBuf> {
    if let Some(exe) = executable {
        let game = exe.parent()?;
        return (exe.file_name()?.eq_ignore_ascii_case("League of Legends.exe") && game.file_name()?.eq_ignore_ascii_case("Game"))
            .then(|| game.parent().map(|r| r.join("Config")))?;
    }
    let pd = std::env::var_os("ProgramData").or_else(|| std::env::var_os("PROGRAMDATA"))?;
    let meta = Path::new(&pd).join(METADATA);
    let text = read_bounded(&meta, meta.metadata().ok()?.modified().ok()?)?;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        if !k.trim().eq_ignore_ascii_case("product_install_full_path") { continue; }
        let v = v.trim();
        let path = if v.starts_with('"') { serde_json::from_str::<String>(v).ok()? }
            else if v.starts_with('\'') { v.strip_prefix('\'')?.strip_suffix('\'')?.replace("''", "'") }
            else { v.split(" #").next()?.trim().to_owned() };
        let root = PathBuf::from(path);
        return root.is_absolute().then(|| root.join("Config"));
    }
    None
}

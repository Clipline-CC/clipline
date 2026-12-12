//! Resolve only League's cast and inventory events. No attack, movement,
//! leveling, UI, or chat settings participate in the combo strip.
mod profile;
use clipline_events::LeagueAction;
pub use profile::{config_dir, Profile, Profiles};
use std::collections::{BTreeMap, HashSet};

pub type Overrides = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Key {
    Character(u8),
    Function(u8),
    Numpad(u8),
    Mouse(u8),
    Space,
    Tab,
    Backtick,
    Minus,
    Equals,
    LeftBracket,
    RightBracket,
    Backslash,
    Comma,
    Period,
    Semicolon,
    Quote,
    CapsLock,
    Backspace,
}

impl Key {
    fn parse(key: &str) -> Option<Self> {
        let key = key.trim().to_ascii_uppercase().replace(' ', "");
        let number = |prefix: &str, min, max| {
            key.strip_prefix(prefix)?
                .parse::<u8>()
                .ok()
                .filter(|n| (min..=max).contains(n))
        };
        if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
            return Some(Self::Character(key.as_bytes()[0]));
        }
        if let Some(n) = number("F", 1, 12) {
            return Some(Self::Function(n));
        }
        if let Some(n) = number("NUMPAD", 0, 9).or_else(|| number("NUM", 0, 9)) {
            return Some(Self::Numpad(n));
        }
        if let Some(n) = ["BUTTON", "MOUSE", "M"]
            .iter()
            .find_map(|p| number(p, 1, 5))
        {
            return Some(Self::Mouse(n));
        }
        Some(match key.as_str() {
            "SPACE" | "SPACEBAR" => Self::Space,
            "TAB" => Self::Tab,
            "CAPSLOCK" | "CAPS" => Self::CapsLock,
            "BACKSPACE" => Self::Backspace,
            "BACKTICK" | "TILDE" | "`" => Self::Backtick,
            "MINUS" | "-" => Self::Minus,
            "EQUALS" | "=" => Self::Equals,
            "LBRACKET" | "[" => Self::LeftBracket,
            "RBRACKET" | "]" => Self::RightBracket,
            "BACKSLASH" | "\\" => Self::Backslash,
            "COMMA" => Self::Comma,
            "PERIOD" | "." => Self::Period,
            "SEMICOLON" | ";" => Self::Semicolon,
            "QUOTE" | "'" => Self::Quote,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct Shortcut {
    pub key: Key,
    pub modifiers: Modifiers,
}

impl Shortcut {
    fn parse(raw: &str) -> Option<Self> {
        let mut parts = raw.split('+').map(str::trim);
        let key = Key::parse(parts.next_back()?)?;
        let mut modifiers = Modifiers::default();
        for part in parts {
            let flag = match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut modifiers.ctrl,
                "shift" => &mut modifiers.shift,
                "alt" => &mut modifiers.alt,
                _ => return None,
            };
            if *flag {
                return None;
            }
            *flag = true;
        }
        Some(Self { key, modifiers })
    }

    fn alternates(value: &str) -> impl Iterator<Item = Self> + '_ {
        value.split(',').take(2).filter_map(Self::riot)
    }

    fn riot(raw: &str) -> Option<Self> {
        let raw = raw.trim().strip_prefix('[')?.strip_suffix(']')?;
        let joined = raw
            .split(']')
            .map(|s| s.trim_start().trim_start_matches('['))
            .collect::<Vec<_>>()
            .join("+");
        Self::parse(&joined)
    }

    pub fn label(self) -> String {
        use Key::*;
        let mut text = String::new();
        if self.modifiers.ctrl {
            text.push_str("Ctrl+");
        }
        if self.modifiers.shift {
            text.push_str("Shift+");
        }
        if self.modifiers.alt {
            text.push_str("Alt+");
        }
        text.push_str(&match self.key {
            Character(c) => char::from(c).to_string(),
            Function(n) => format!("F{n}"),
            Numpad(n) => format!("Num{n}"),
            Mouse(n) => format!("M{n}"),
            Space => "Space".into(),
            Tab => "Tab".into(),
            CapsLock => "Caps".into(),
            Backspace => "Backspace".into(),
            Backtick => "`".into(),
            Minus => "-".into(),
            Equals => "=".into(),
            LeftBracket => "[".into(),
            RightBracket => "]".into(),
            Backslash => "\\".into(),
            Comma => "Comma".into(),
            Period => ".".into(),
            Semicolon => ";".into(),
            Quote => "'".into(),
        });
        text
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Slot {
    Spell(LeagueAction),
    Item(u8),
}

struct Control {
    id: &'static str,
    suffix: &'static str,
    default: &'static str,
    slot: Slot,
}

use LeagueAction::{D, E, F, Q, R, W};
use Slot::{Item, Spell};

const fn control(
    id: &'static str,
    suffix: &'static str,
    default: &'static str,
    slot: Slot,
) -> Control {
    Control {
        id,
        suffix,
        default,
        slot,
    }
}

const CONTROLS: [Control; 13] = [
    control("q", "Spell1", "Q", Spell(Q)),
    control("w", "Spell2", "W", Spell(W)),
    control("e", "Spell3", "E", Spell(E)),
    control("r", "Spell4", "R", Spell(R)),
    control("d", "AvatarSpell1", "D", Spell(D)),
    control("f", "AvatarSpell2", "F", Spell(F)),
    control("item1", "Item1", "1", Item(0)),
    control("item2", "Item2", "2", Item(1)),
    control("item3", "Item3", "3", Item(2)),
    control("vision", "VisionItem", "4", Item(6)),
    control("item4", "Item4", "5", Item(3)),
    control("item5", "Item5", "6", Item(4)),
    control("item6", "Item6", "7", Item(5)),
];

impl Control {
    fn events(&self) -> impl Iterator<Item = (String, Option<&'static str>)> + '_ {
        let primary = if matches!(self.slot, Item(_)) {
            "Use"
        } else {
            "Cast"
        };
        [
            (primary, Some("")),
            ("NormalCast", None),
            ("SmartCast", Some("Shift+")),
            ("SmartCastWithIndicator", None),
            ("SelfCast", Some("Alt+")),
            ("SmartPlusSelfCast", None),
            ("SmartPlusSelfCastWithIndicator", None),
        ]
        .into_iter()
        .map(|(prefix, modifier)| {
            (
                format!("evt{prefix}{}", self.suffix).to_ascii_lowercase(),
                modifier,
            )
        })
    }
}

pub fn validate_overrides(overrides: &Overrides) -> Result<(), String> {
    let mut claimed = HashSet::new();
    for (id, value) in overrides {
        if !CONTROLS.iter().any(|c| c.id == id) {
            return Err("Unknown League combo action.".into());
        }
        if value.eq_ignore_ascii_case("off") {
            continue;
        }
        if value.len() > 64 || value.split(',').count() > 2 {
            return Err(format!("Choose at most two shortcuts for {id}."));
        }
        for raw in value.split(',') {
            let shortcut = Shortcut::parse(raw)
                .ok_or_else(|| format!("Unsupported League shortcut for {id}."))?;
            if !claimed.insert(shortcut) {
                return Err(format!(
                    "{} is assigned twice in League combo overrides.",
                    shortcut.label()
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bindings(pub Vec<(Shortcut, Slot)>);

impl Bindings {
    pub fn resolve(profile: &Profile, champion: &str, manual: &Overrides) -> Self {
        let mut bindings = Vec::new();
        let mut claimed = HashSet::new();
        let mut assign = |shortcut, slot| {
            if claimed.insert(shortcut) {
                bindings.push((shortcut, slot));
            }
        };
        let mut defaults = Vec::new();
        let mut configured = Vec::new();
        let mut specific = Vec::new();
        let champion = profile::champion_key(champion);
        for c in CONTROLS {
            if let Some(replacement) = manual.get(c.id) {
                for shortcut in replacement.split(',').take(2).filter_map(Shortcut::parse) {
                    assign(shortcut, c.slot);
                }
                continue;
            }
            for (event, modifier) in c.events() {
                if let Some((value, is_specific)) = profile.lookup(&champion, &event) {
                    let target = if is_specific {
                        &mut specific
                    } else {
                        &mut configured
                    };
                    for shortcut in Shortcut::alternates(value) {
                        target.push((shortcut, c.slot));
                    }
                } else if let Some(modifier) = modifier {
                    let shortcut = Shortcut::parse(&format!("{modifier}{}", c.default)).unwrap();
                    defaults.push((shortcut, c.slot));
                }
            }
        }
        // Manual assignments already claimed their keys. Prefer the champion's
        // explicit bindings over global settings, then fill in defaults.
        for (shortcut, slot) in specific.into_iter().chain(configured).chain(defaults) {
            assign(shortcut, slot);
        }
        Self(bindings)
    }

    pub fn labels(&self, id: &str) -> String {
        let Some(control) = CONTROLS.iter().find(|c| c.id == id) else {
            return String::new();
        };
        self.0
            .iter()
            .filter(|(_, slot)| *slot == control.slot)
            .map(|(key, _)| key.label())
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn preview(&self) -> BTreeMap<&'static str, String> {
        CONTROLS.iter().map(|c| (c.id, self.labels(c.id))).collect()
    }
}

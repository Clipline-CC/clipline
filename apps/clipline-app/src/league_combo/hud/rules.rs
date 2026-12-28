//! Per-slot behavior. The CSV is compiled into Clipline, never loaded from a clip.
use super::{slot, FPS};
use clipline_events::LeagueAction;
use std::{collections::BTreeMap, sync::OnceLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub(super) enum Rule {
    #[default]
    Standard,
    /// Like `Standard`, but the champion first walks to a target that's out of range.
    Targeted,
    /// Like `Targeted`, and a kill resets it with a burst that covers the next cast.
    Chain,
    Buffered,
    Queued,
    Windup,
    /// Like `Windup`, but the cooldown only shows after she has eaten a coral. Bel'Veth R.
    Devour,
    /// A windup that needs no target, so its first press after the last cooldown counts.
    UntargetedWindup,
    Duration,
    SlowDuration,
    Recast,
    Recast3,
    Empowered,
    Delayed,
    ShieldDelay,
    Transformation,
    Form,
    Curtain,
    Finale,
    DarkActivation,
    Rearm,
    SlowRearm,
    Channel,
    Burial,
    Mist,
    Spent,
    Burst,
    Toggle,
    Palette,
    Storm,
    Cards,
    Charges,
    Drop,
    Descent,
    Blink,
    Tint,
    Possess,
    /// Like `Standard`, but attaching to an ally only darkens the icon.
    Attach,
    Ferocity,
    Reset,
    Pull,
    Veil,
    Hue,
    Rappel,
    Release3,
    Release4,
    Release4250ms,
    Release4500ms,
    AutoCharge2,
    // Variants with specific visual evidence or dedicated artwork.
    GreenRecast,
    GlacialPath,
    LeeRecast,
    Mega,
    DarkinBlade,
    MarkDash,
    Boomerang,
    Camouflage,
    Swing,
    /// Like `Standard`, but Q and E change as it starts to cool down.
    Burrow,
    WeaponShot,
    WeaponSwap,
    BuffDelay,
    FadeDelay,
    HealDelay,
    Aim,
    /// Only keeps the key of old saved results. Viktor R uses `Blink` now.
    #[cfg(windows)]
    Pulse,
    Purple,
}

impl Rule {
    pub(super) fn rearms(self) -> bool { matches!(self, Self::Rearm | Self::SlowRearm) }

    /// The icon dims alone while the spell is active.
    pub(super) fn dims(self) -> bool { matches!(self, Self::Channel | Self::Burial | Self::Mist | Self::Spent) }

    pub(super) fn tracks_flash(self) -> bool {
        matches!(self, Self::Standard | Self::Targeted | Self::Chain | Self::Attach | Self::Burrow | Self::Ferocity | Self::Storm | Self::Cards | Self::Form | Self::Curtain | Self::Buffered | Self::Queued | Self::Windup | Self::Devour | Self::UntargetedWindup | Self::Aim | Self::DarkinBlade)
    }

    /// A press before a summoner spell started this cast first. Buffered and
    /// aimed spells can start later, so their press order proves nothing.
    /// `delay` is the time from the press to the visible cast, and `usual` the
    /// time it takes when nothing holds it up, if known.
    pub(super) fn starts_on_press(self, delay: f64, usual: Option<f64>) -> bool {
        // A bad connection adds up to 0.1s.
        if let (Self::Drop | Self::Buffered, Some(usual)) = (self, usual) {
            return delay <= usual + 0.1;
        }
        match self {
            // A Flash during the walk really came first.
            Self::Targeted | Self::Chain => delay <= 0.5,
            Self::Standard | Self::Attach | Self::Burrow | Self::Ferocity | Self::Reset | Self::Pull | Self::Veil | Self::Hue | Self::SlowDuration | Self::Form | Self::Curtain | Self::DarkinBlade | Self::Boomerang | Self::Camouflage | Self::Rearm | Self::SlowRearm | Self::Channel | Self::Burial | Self::Mist | Self::Spent | Self::Storm | Self::Cards | Self::Toggle | Self::Charges | Self::Tint | Self::Possess | Self::Rappel | Self::Windup | Self::UntargetedWindup => true,
            // Karthus Q can wait for the last one, and Kai'Sa Q for her E.
            Self::Drop | Self::Descent | Self::Buffered => delay <= 0.2,
            // Gwen's second R can wait for the lock of the first.
            Self::Burst => delay <= 0.45,
            // Akali Q and E react 0.3–0.38s after a direct press and no sooner
            // than 0.55s after one that waited for a dash or cooldown.
            Self::Queued | Self::MarkDash | Self::Blink => delay <= 0.45,
            // Rakan Q shows 0.35–0.45s after the press.
            Self::HealDelay => delay <= 0.5,
            Self::Swing => true,
            _ => false,
        }
    }

    /// Upper bound on the physical hold. The HUD must still confirm release.
    pub(super) fn release_limit(self) -> Option<f64> {
        match self {
            Self::Release3 => Some(3.0),
            Self::Release4 => Some(4.0),
            // Vi's late dash had a 4.1s bar. The apparent timeouts lasted 4.4–4.5s.
            Self::Release4250ms => Some(4.25),
            Self::Release4500ms => Some(4.5),
            _ => None,
        }
    }

    pub(super) fn confirm_frames(self) -> usize {
        match self {
            Self::ShieldDelay => 3 * FPS,
            // Ahri's gold border trails the dark icon by up to 8 frames.
            Self::DarkActivation => FPS / 5,
            Self::Boomerang | Self::Swing => 2,
            // Akshan W shows its gold border up to 0.3s after the first flash.
            Self::Camouflage => FPS * 3 / 5,
            // Bel'Veth E flashes 0.75s after it starts.
            Self::Rearm | Self::SlowRearm => FPS,
            Self::WeaponSwap => 6,
            Self::Channel | Self::Burial | Self::Mist => super::channel::LATE as usize,
            Self::Spent => super::channel::SPENT as usize,
            Self::Charges => super::charges::SETTLE + 1,
            Self::Tint => super::tint::HELD + 2,
            Self::Possess => FPS * 6 / 5,
            Self::Attach => FPS * 3 / 2,
            Self::Veil | Self::Hue => super::veil::HELD as usize,
            Self::Finale => FPS * 4,
            Self::Reset => super::RESET,
            // Whether Taliyah rides her wall is clear up to 1.3s after the press.
            Self::Rappel => FPS,
            Self::Toggle => super::toggle::HELD as usize,
            Self::WeaponShot => super::weapons::ONSLAUGHT,
            Self::Delayed | Self::BuffDelay | Self::FadeDelay | Self::HealDelay | Self::MarkDash => FPS * 3 / 2,
            _ => 0,
        }
    }

    pub(super) fn lookback(self, i: usize) -> f64 {
        match self {
            Self::LeeRecast if i == 2 => 0.65,
            // Singed walked for 1.55s before E.
            Self::Windup | Self::Targeted | Self::Chain => 2.0,
            // Yuumi can walk for 2s before her W starts.
            Self::Attach => 2.5,
            Self::Devour => 3.0,
            // Cho'Gath can walk for a while before R.
            Self::UntargetedWindup | Self::Queued | Self::HealDelay => WINDUP,
            Self::Mega if i == 1 => 0.85,
            Self::Buffered | Self::MarkDash | Self::Camouflage | Self::WeaponShot | Self::Charges | Self::Drop | Self::Descent | Self::Burst => 0.85,
            // The orb has to land first.
            Self::Blink => 1.0,
            // K'Sante R turns gold 0.6–0.9s after the press.
            Self::Duration if i == 3 => 1.1,
            // Senna E.
            Self::SlowDuration => 1.25,
            // Rek'Sai Q can wait for her to surface.
            Self::Channel => 0.7,
            // Draven R locks 0.6s after the press.
            Self::SlowRearm => 0.75,
            // Naafiri Q's border can be a little late.
            Self::Storm | Self::Cards => 0.7,
            Self::Finale => super::finale::LONGEST,
            // W waits for Onslaught to end.
            Self::WeaponSwap => 2.0,
            Self::Aim | Self::Palette => 3.0,
            Self::AutoCharge2 => 2.75,
            _ => 0.5,
        }
    }
}

const SUMMONER_WAIT: f64 = 0.89;
/// A press this old can start a slow spell even if there are newer ones.
pub(super) const WINDUP: f64 = 1.25;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// The rule of each ability, and the frames it usually takes to show a cooldown after
/// the press, or 0 if unknown.
pub(crate) struct Profile(pub(super) [Rule; 4], pub(super) [u8; 4]);

const ROSTER: &str = include_str!("../../../league-abilities.csv");
/// Seconds, measured in Practice Tool recordings from casts with a single press. Spells that
/// walk into range have the time without the walk.
const CAST_TIMES: &str = include_str!("../../../league-cast-times.csv");
type Roster = BTreeMap<String, Profile>;

fn key(name: &str) -> String {
    let normalized: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    match normalized.as_str() {
        "monkeyking" => "wukong".into(),
        "nunu" => "nunuwillump".into(),
        "renata" => "renataglasc".into(),
        _ => normalized,
    }
}

fn parse(csv: &str) -> Result<Roster, String> {
    use serde::Deserialize;
    let mut rows = csv.trim_start_matches('\u{feff}').lines();
    if rows.next() != Some("Champion,Q,W,E,R") {
        return Err("Expected Champion,Q,W,E,R".into());
    }
    let mut roster = Roster::new();
    for line in rows {
        let mut cells = line.split(',').map(str::trim);
        let name = key(cells.next().unwrap_or_default());
        let mut profile = Profile::default();
        for (i, rule) in profile.0.iter_mut().enumerate() {
            let cell = cells
                .next()
                .ok_or_else(|| format!("Missing slot in {line}"))?;
            if cell.is_empty() {
                continue;
            }
            *rule = Rule::deserialize(
                serde::de::value::StrDeserializer::<serde::de::value::Error>::new(cell),
            )
            .map_err(|e| format!("{name}: {e}"))?;
            // These rules depend on one champion's icons.
            if (*rule == Rule::LeeRecast && (i == 3 || name != "leesin"))
                || (*rule == Rule::Mega && (i == 3 || name != "gnar"))
                || (*rule == Rule::DarkinBlade && (i != 0 || name != "aatrox"))
                || (*rule == Rule::MarkDash && (i != 2 || name != "akali"))
                || (*rule == Rule::Boomerang && (i != 0 || name != "akshan"))
                || (*rule == Rule::Camouflage && (i != 1 || name != "akshan"))
                || (*rule == Rule::Burrow && (i != 1 || name != "reksai"))
                || (*rule == Rule::Swing && (i != 2 || name != "akshan"))
                || (*rule == Rule::WeaponSwap && (i != 1 || name != "aphelios"))
                || (*rule == Rule::WeaponShot && (i != 0 || name != "aphelios"))
            {
                return Err(format!("Unsupported alternate artwork in {line}"));
            }
        }
        if name.is_empty() || cells.next().is_some() || roster.insert(name, profile).is_some() {
            return Err(format!("Invalid or duplicate row: {line}"));
        }
    }
    Ok(roster)
}

fn add_cast_times(roster: &mut Roster, csv: &str) -> Result<(), String> {
    for line in csv.lines().skip(1) {
        let mut cells = line.split(',');
        let name = key(cells.next().unwrap_or_default());
        let profile = roster.get_mut(&name).ok_or_else(|| format!("Unknown champion in {line}"))?;
        for frames in &mut profile.1 {
            let cell = cells.next().ok_or_else(|| format!("Missing slot in {line}"))?;
            if cell.is_empty() { continue; }
            let seconds: f64 = cell.parse().map_err(|e| format!("{line}: {e}"))?;
            *frames = (seconds * FPS as f64).round() as u8;
        }
    }
    Ok(())
}

impl Profile {
    #[cfg(windows)]
    pub(crate) fn champion_key(name: &str) -> String { key(name) }

    // Nightly 1.1.1 used these names before the per-slot table shipped.
    #[cfg(windows)]
    pub(crate) fn original_key(name: &str) -> &'static str {
        match key(name).as_str() {
            "neeko" => "Neeko", "leesin" => "LeeSin", "kaisa" => "KaiSa",
            "twitch" => "Twitch", "rakan" => "Rakan", "gnar" => "Gnar",
            "viktor" => "Viktor", _ => "Standard",
        }
    }

    // Frozen keys for files written before source identity and rules were
    // separated. Future CSV edits must still match the old source digest.
    #[cfg(windows)]
    pub(crate) fn legacy_rules(name: &str, version: u32) -> Self {
        use Rule::{Standard as S, *};
        Self(match key(name).as_str() {
            "blitzcrank" => [S, S, Empowered, S],
            "braum" => [S, S, Duration, S],
            "ezreal" if version == 2 => [S, S, S, Windup],
            "galio" => [S, AutoCharge2, S, S],
            "gnar" => [Mega, Mega, Mega, S],
            "kaisa" => [S, S, BuffDelay, S],
            "leesin" => [LeeRecast, LeeRecast, LeeRecast, S],
            "neeko" => [S, Purple, S, S],
            "pantheon" | "varus" => [Release4, S, S, S],
            "poppy" => [S, S, S, Release4],
            "pyke" | "xerath" => [Release3, S, S, S],
            "rakan" => [HealDelay, S, GreenRecast, Duration],
            "tahmkench" if version == 2 => [Buffered, S, ShieldDelay, S],
            "twitch" => [FadeDelay, S, S, S],
            "vi" => [Release4250ms, S, S, S],
            "viktor" => [S, S, Aim, Pulse],
            "zac" => [S, S, Release4500ms, S],
            _ => [S; 4],
        }, [0; 4])
    }

    pub(crate) fn champion(name: &str) -> Self {
        static TABLE: OnceLock<Roster> = OnceLock::new();
        let table = TABLE.get_or_init(|| {
            let mut roster = parse(ROSTER).expect("invalid bundled league-abilities.csv");
            add_cast_times(&mut roster, CAST_TIMES).expect("invalid bundled league-cast-times.csv");
            roster
        });
        table.get(&key(name)).copied().unwrap_or_default()
    }

    pub(super) fn rule(self, i: usize) -> Rule {
        self.0.get(i).copied().unwrap_or_default()
    }

    /// Seconds from the press to the cooldown when nothing holds the spell up.
    pub(super) fn usual(self, i: usize) -> Option<f64> {
        self.1.get(i).filter(|&&frames| frames > 0).map(|&frames| f64::from(frames) / FPS as f64)
    }

    #[cfg(windows)]
    pub(crate) fn confirm_frames(self, action: LeagueAction) -> usize {
        slot(action).filter(|&i| i < 4).map_or(0, |i| {
            let rule = self.rule(i);
            if rule.tracks_flash() && rule != Rule::Attach { super::flash::MAX_GAP } else { rule.confirm_frames().max(super::ONSET_FRAMES.into()) }
        })
    }

    pub(crate) fn release_limit(self, action: LeagueAction) -> Option<f64> {
        self.rule(slot(action)?).release_limit()
    }

    pub(crate) fn seek(self, start: f64) -> f64 {
        let seconds = self
            .0
            .iter()
            .enumerate()
            .map(|(i, &r)| match r {
                // Nasus Q lasts 10s.
                Rule::Channel if i == 0 => 11,
                // Cho'Gath E lasts 6s.
                Rule::Channel | Rule::Burial | Rule::Mist | Rule::Spent | Rule::Possess => 7,
                // Kayn E lasts up to 8s.
                Rule::Tint => 9,
                Rule::Windup | Rule::Targeted | Rule::Chain | Rule::Attach => 3,
                Rule::Devour => 4,
                // A cast can show 1.25s after the press.
                Rule::UntargetedWindup | Rule::Queued | Rule::HealDelay | Rule::SlowDuration | Rule::Blink => 2,
                Rule::LeeRecast | Rule::Rappel | Rule::Finale => 4,
                // Skarner can hold Q for 5.5s.
                Rule::Storm => 6,
                // The cards take turns for 6s.
                Rule::Cards => 7,
                Rule::Curtain => 12,
                Rule::AutoCharge2 => 3,
                Rule::Swing => 4,
                Rule::Camouflage | Rule::WeaponShot => 2,
                _ => r.recast().map_or(1, |window| window.preroll),
            })
            .max()
            .unwrap_or(1);
        (start - seconds as f64).max(0.0)
    }

    pub(crate) fn lookback(self, action: Option<LeagueAction>) -> f64 {
        if let Some(a) = action {
            // Flash waits for a cast that blocks it, such as Blitzcrank Q.
            return slot(a).map_or(0.5, |i| if matches!(i, 4 | 5) { SUMMONER_WAIT } else { self.rule(i).lookback(i) });
        }
        self.0
            .iter()
            .enumerate()
            .map(|(i, r)| r.lookback(i))
            .fold(SUMMONER_WAIT, f64::max)
    }

    /// Longest time from a press to its cast. Galio can charge W for 2.2s after a press that
    /// is already 2.3s old, which `lookback` leaves out.
    #[cfg(windows)]
    pub(crate) fn longest_delay(self) -> f64 {
        let charge = if self.0.contains(&Rule::AutoCharge2) { 4.5 } else { 0.0 };
        self.lookback(None).max(charge)
    }

    /// Artwork variants a press can resolve to. Checkpoints store the index, so keep the order.
    pub(crate) fn alternates(self, input: LeagueAction) -> &'static [LeagueAction] {
        use LeagueAction::*;
        const RECAST: [LeagueAction; 3] = [RecastQ, RecastW, RecastE];
        const MEGA: [LeagueAction; 3] = [MegaQ, MegaW, MegaE];
        let Some(i) = slot(input) else { return &[] };
        match self.rule(i) {
            Rule::LeeRecast => RECAST.get(i..=i).unwrap_or_default(),
            Rule::Mega => MEGA.get(i..=i).unwrap_or_default(),
            Rule::DarkinBlade => &[RecastQ, FinalQ],
            _ => &[],
        }
    }

    pub(crate) fn cache_key(self) -> String {
        // Keep existing standard checkpoints valid, including newly reviewed Standard cells.
        if self.0 == [Rule::Standard; 4] {
            "Standard".into()
        } else if self.0.contains(&Rule::Empowered) {
            // Recheck arming when the cast spends the last mana.
            format!("empowered-v2:{:?}", self.0)
        } else if self.0.iter().any(|r| r.release_limit().is_some()) {
            // Invalidate any Release4 blocks from before repeat suppression.
            format!("manual-v2:{:?}", self.0)
        } else {
            format!("{:?}", self.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Rule::*;

    #[test]
    fn roster_normalizes_names_and_preserves_default_slots() {
        let table = parse(ROSTER).unwrap();
        assert_eq!(table["braum"].0[2], Duration);
        assert_eq!(Profile::champion("Kai’Sa").0[2], BuffDelay);
        assert_eq!(Profile::champion("Lee Sin").0[0], LeeRecast);
        assert_eq!(key("Nunu & Willump"), key("Nunu"));
        assert_eq!(key("Wukong"), key("MonkeyKing"));
        assert_eq!(key("Renata Glasc"), key("Renata"));
        assert_eq!(Profile::champion("unknown"), Profile::default());
    }

    #[test]
    fn malformed_assignments_are_rejected() {
        for bad in [
            "A,Duration,,,Typo",
            "A,,,",
            "A,,,,,",
            "A,,,,\na,,,,",
            "A,Mega,,,",
            "LeeSin,,,,LeeRecast",
            "Aatrox,,DarkinBlade,,",
            "Riven,DarkinBlade,,,",
            "Riven,,,MarkDash,",
        ] {
            assert!(parse(&format!("Champion,Q,W,E,R\n{bad}")).is_err(), "{bad}");
        }
    }

    #[test]
    fn changing_one_slot_changes_only_its_profile_and_never_items_or_summoners() {
        let map = parse("Champion,Q,W,E,R\nA,,Duration,,\nB,Standard,,,").unwrap();
        assert_ne!(map["a"].cache_key(), map["b"].cache_key());
        assert_eq!(map["b"].cache_key(), "Standard");
        assert_eq!(map["a"].rule(1), Duration);
        for i in [0, 2, 3, 4, 5, 6, 12] {
            assert_eq!(map["a"].rule(i), Standard);
        }
    }
}

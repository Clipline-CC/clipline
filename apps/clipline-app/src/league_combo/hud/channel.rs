//! Spells whose icon goes dim while they are active, such as Aurelion Sol Q.
//! The cooldown only starts when they end, if it shows at all.
use super::{Layout, Rule, FPS};
use clipline_events::LeagueInput;

/// Frames an icon must look ready before it dims.
const SETTLED: u8 = 6;
/// Frames it must stay dim. A cast time dims some icons for less.
pub(super) const HELD: u16 = FPS as u16 / 5;
/// Zoe R dims the other icons too, but they are back within 0.7s.
pub(super) const LATE: u16 = FPS as u16 * 4 / 5;
/// It can stay dim for less if a white flash ends it.
const HIT: u16 = FPS as u16 * 2 / 15;
/// Shyvana R dims other spells for 0.8s, but only R stays dim until her fury is back.
pub(super) const SPENT: u16 = FPS as u16 * 5 / 4;
/// Longest fade of the flash after a cooldown, in frames.
const FADE: u8 = FPS as u8 * 3 / 4;

#[derive(Default)]
struct Icon<'a> {
    /// Brightness of the last three frames.
    recent: [i32; 3],
    ready: u8,
    dim: u16,
    dim_light: i32,
    /// Brightness before it dimmed.
    bright: i32,
    press: Option<(&'a LeagueInput, f64)>,
    active: bool,
    /// Frames left in which a drop is a flash fading, not the icon dimming.
    flash: u8,
    /// The current dim began as a fading flash.
    fading: bool,
}

#[derive(Default)]
pub(super) struct Channel<'a>([Icon<'a>; 4]);

impl<'a> Channel<'a> {
    /// Returns a confirmed cast for each slot that uses the rule.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], rules: [Rule; 4], now: f64, taps: [super::Taps<'a>; 4]) -> [Option<(&'a LeagueInput, f64)>; 4] {
        let mut hit = [false; 4];
        for (i, icon) in self.0.iter_mut().enumerate() {
            let (color, white, area) = l.icon_color(rgb, i);
            if white * 10 >= area * 7 {
                // Vex R flashes as soon as it hits, before a normal cast would be sure.
                hit[i] = icon.flash < FADE && icon.dim >= HIT && icon.dim < HELD;
                icon.flash = FADE;
                // Yasuo can dash again before the flash is gone.
                if i == 2 && !l.shared_flash(rgb, i) && std::mem::take(&mut icon.active) {
                    (icon.ready, icon.dim, icon.recent) = (SETTLED, 0, [icon.bright; 3]);
                }
                continue;
            }
            icon.flash = icon.flash.saturating_sub(1);
            if scores[i] >= 36 {
                (icon.ready, icon.dim, icon.press) = (0, 0, None);
                continue;
            }
            let light = color.iter().sum::<i32>();
            // A finished cooldown's flash can fade as fast as an icon dims, which
            // leaves a ready icon marked as dim.
            let settled = icon.ready >= SETTLED || icon.dim > HELD && !icon.active;
            if settled && light * 10 <= icon.recent[0] * 7 {
                icon.fading = icon.flash > 0;
                // Vex R takes up to 0.38s.
                icon.press = super::tap_within(taps[i], now, 0.02..=if i == 3 { 0.45 } else { 0.35 }).map(|p| (p, now));
                (icon.ready, icon.dim, icon.dim_light, icon.bright) = (0, 1, light, icon.recent[0]);
            } else if icon.dim > 0 && light * 4 <= icon.dim_light * 5 {
                icon.dim = icon.dim.saturating_add(1);
                icon.dim_light = icon.dim_light.min(light);
            } else {
                icon.ready = icon.ready.saturating_add(1);
                (icon.dim, icon.press, icon.active) = (0, None, false);
            }
            icon.recent = [icon.recent[1], icon.recent[2], light];
        }
        // Crowd control and other casts dim several icons at once, but without a gold border.
        let alone = self.0.iter().filter(|icon| (HELD - 3..=HELD + 3).contains(&icon.dim)).count() == 1;
        let dimmed = self.0.iter().filter(|icon| icon.dim >= HIT - 3).count();
        let last = self.0.iter().filter(|icon| icon.dim > 0).count() == 1;
        let dims: [u16; 4] = std::array::from_fn(|n| self.0[n].dim);
        std::array::from_fn(|i| {
            let icon = &mut self.0[i];
            let spent = rules[i] == Rule::Spent;
            if hit[i] && rules[i] == Rule::Channel && dimmed == 1 { return icon.press.take(); }
            let late = i == 3 && last && rules[i] == Rule::Channel && icon.dim == LATE && !icon.active;
            let held = icon.dim == if spent { SPENT } else { HELD };
            // A stun can last that long too, but then the others are still dim.
            if spent && held && (0..4).any(|n| n != i && dims[n].abs_diff(SPENT) <= 3) { return None; }
            if !rules[i].dims() || !(late || held && (spent || alone || l.gold_shown(rgb, i))) { return None; }
            icon.active = !icon.fading || icon.press.is_some();
            icon.press.take()
        })
    }

    /// The cooldown at the end isn't another cast.
    pub(super) fn active(&self, i: usize) -> bool { self.0[i].active }

    /// Something else already counted this slot's press.
    pub(super) fn forget(&mut self, i: usize) { self.0[i].press = None; }
}

//! Slot-local recast windows. An icon change can enable another press without
//! itself being a cast. Cooldown at expiry is automatic.
use super::{Layout, Rule, Signal, Spell, FPS};
use std::ops::Range;

#[derive(Clone, Copy, Default)]
pub(super) enum Stage {
    #[default]
    Idle,
    InFlight(usize),
    Open(usize),
}

pub(super) struct Window {
    rule: Rule,
    pub(super) preroll: usize,
    follow: Range<usize>,
    press_age: f64,
}

impl Rule {
    pub(super) fn recast(self) -> Option<Window> {
        // Measure the usable interval from the visible opening, not the key
        // press. Leave a margin before the earliest observed automatic expiry.
        let (preroll, follow, press_age) = match self {
            Self::Recast | Self::GreenRecast => (5, 0..5 * FPS - 6, 0.5),
            Self::Recast3 => (3, 0..3 * FPS - 6, 0.5),
            Self::GlacialPath => (2, FPS * 3 / 10..FPS * 5 / 3, 0.25),
            Self::TimerRecast => (2, FPS / 5..FPS * 5 / 6, 0.18),
            Self::HitRecast => (3, FPS / 2..FPS * 7 / 5, 0.25),
            _ => return None,
        };
        Some(Window {
            rule: self,
            preroll,
            follow,
            press_age,
        })
    }
}

pub(super) struct Cue {
    opened: bool,
    cooldown: bool,
    direct: bool,
}

impl Window {
    pub(super) fn sample(
        &self,
        layout: Layout,
        rgb: &[u8],
        i: usize,
        score: u8,
        spell: &mut Spell,
        signal: &mut Signal,
    ) -> Cue {
        let mut direct = false;
        let active = match self.rule {
            Rule::GreenRecast => layout.green_icon(rgb, i),
            Rule::GlacialPath => {
                let ([r, g, b], white, area) = layout.icon_color(rgb, i);
                // Some claws go straight from saturated blue to full cooldown.
                let ready = b > 115 && b > r + 75 && b > g + 40;
                direct = spell.confirm.edge(i, if ready { 0 } else { score.max(36) });
                white * 15 >= area
                    && (50..=85).contains(&r)
                    && (80..=120).contains(&b)
                    && g > r + 5
                    && b > g + 10
                    && b - r < 50
            }
            Rule::TimerRecast => layout.pale_icon(rgb, i) && !layout.other_pale_icon(rgb, i),
            _ => layout.control_border(rgb, i),
        };
        let opened = spell.windup.edge(i, if active { 100 } else { 0 });
        let cooldown = signal.edge(i, if score >= 36 { 100 } else { 0 });
        Cue {
            opened,
            cooldown,
            direct,
        }
    }

    pub(super) fn triggered(
        &self,
        stage: &mut Stage,
        frame: usize,
        cue: Cue,
        age: Option<f64>,
    ) -> bool {
        use Stage::*;
        if matches!(*stage, Open(start) | InFlight(start) if frame - start > self.preroll * FPS) {
            *stage = Idle;
        }
        if let Open(start) = *stage {
            if !cue.cooldown {
                return false;
            }
            *stage = Idle;
            return self.follow.contains(&(frame - start))
                && age.is_some_and(|dt| dt <= self.press_age);
        }
        if matches!(stage, InFlight(_)) {
            // The hit starts the follow-up window.
            if cue.opened {
                *stage = Open(frame);
            }
            return false;
        }
        if age.is_none_or(|dt| dt > 0.5) {
            return false;
        }
        if self.rule == Rule::HitRecast {
            if !cue.cooldown {
                return false;
            }
            *stage = InFlight(frame);
        } else if cue.opened {
            *stage = Open(frame);
        } else {
            return cue.direct && age.is_some_and(|dt| dt <= self.press_age);
        }
        true
    }
}

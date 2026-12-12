//! Review-only HUD detector. Presses nominate slots, never create icons by
//! themselves. The frame clock belongs to the video, independent of playback.
use clipline_events::{LeagueAction, LeagueInput};

pub(crate) const BLOCK: u32 = 12;
pub(crate) const FPS: usize = 60;
const WIDTH: usize = 480;
const HEIGHT: usize = 108;
pub(crate) const FRAME_BYTES: usize = WIDTH * HEIGHT * 3;
const SLOTS: usize = 13;

// Centers relative to the middle of the bottom edge, measured at 540p.
// The rail, not the recorded resolution, determines actual icon spacing.
const CENTERS: [(i32, i32); SLOTS] = [
    (-67, 35),
    (-45, 35),
    (-23, 35),
    (-1, 35),
    (21, 39),
    (39, 39),
    (61, 38),
    (77, 38),
    (93, 38),
    (61, 22),
    (77, 22),
    (93, 22),
    (109, 38),
];

fn slot(action: LeagueAction) -> Option<usize> {
    use LeagueAction::*;
    Some(match action {
        Q => 0,
        W => 1,
        E => 2,
        R => 3,
        D => 4,
        F => 5,
        Item {
            slot: s @ 0..=6, ..
        } => 6 + usize::from(s),
        Item { .. } => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    Standard,
    Neeko,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    span: i32,
}

impl Layout {
    fn from_top(top: i32) -> Self {
        Self {
            span: HEIGHT as i32 - top,
        }
    }

    fn scaled(self, n: i32) -> i32 {
        (n * self.span + 25).div_euclid(51)
    }

    fn center(self, x: i32, y: i32) -> (usize, usize) {
        (
            (WIDTH as i32 / 2 + self.scaled(x)) as usize,
            (HEIGHT as i32 - self.scaled(y)) as usize,
        )
    }

    // Each divider gets five samples. The adjacent columns tolerate rounding
    // when a scaled boundary falls between pixels.
    fn divider(self, rgb: &[u8], dx: i32) -> usize {
        let tolerance = self.scaled(1) as usize;
        (29..=41)
            .step_by(3)
            .filter(|&dy| {
                let (x, y) = self.center(dx, dy);
                (x - tolerance..=x + tolerance).any(|col| {
                    let [r, g, b] = pixel(rgb, col, y);
                    r < 34 && g < 45 && b < 51
                })
            })
            .count()
    }

    fn find(rgb: &[u8]) -> Option<Self> {
        let mut best = 0;
        let mut found = None;
        for top in 6..=71 {
            let layout = Self::from_top(top);
            let mut gold = 0;
            let mut contrast = 0;
            let below = (top + layout.scaled(3)) as usize;
            for x in (-77..=42).step_by(3) {
                let col = layout.center(x, 0).0;
                let [r, g, b] = pixel(rgb, col, top as usize);
                if r >= 55 && r >= g && g >= b + 5 && r > b + 18 {
                    gold += 1;
                }
                // Effects can tint the bronze edge. Check for the bright
                // horizontal line immediately above the dark panel as well.
                if r >= 64 && g >= 55 {
                    let [dr, dg, db] = pixel(rgb, col, below);
                    if dr < 40 && dg < 50 && db < 55 && r + g - dr - dg >= 70 {
                        contrast += 1;
                    }
                }
            }
            // Level-up arrows can cover half of the 40 rail samples.
            if gold < 20 && contrast < 18 {
                continue;
            }
            let gaps = [-78, -56, -34, -12, 10].map(|dx| layout.divider(rgb, dx));
            let total = gaps.iter().sum::<usize>();
            let ordinary = gold >= 24 && total >= 19;
            // One glowing ability can cover both of its neighbors. Require
            // three intact dividers plus both summoner boundaries to replace them.
            let supported = || {
                gaps.iter().filter(|&&hits| hits >= 4).count() >= 3
                    && [30, 49].iter().all(|&dx| layout.divider(rgb, dx) >= 4)
            };
            // Prefer the true edge over a more golden neighboring row.
            // Switching rows would reset the clear interval for every slot.
            let score = gold + contrast + total * 2;
            if score > best && (ordinary || supported()) {
                best = score;
                found = Some(layout);
            }
        }
        found
    }

    fn activation(self, rgb: &[u8], index: usize, profile: Profile) -> u8 {
        let (dx, dy) = CENTERS[index];
        let (x, y) = self.center(dx, dy);
        let radius = self.scaled(match index {
            0..=3 => 7,
            4..=5 => 6,
            _ => 5,
        }) as usize;
        // Shapesplitter changes to purple while the clone is controllable.
        // The later blue cooldown can coincide with a command to move it.
        let clone_icon = profile == Profile::Neeko && index == 1;
        let mut purple = 0;
        let mut blue = 0;
        let mut timer_blue = 0;
        let timer_x = 3 * radius / 4;
        let timer_y = radius / 2;
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let [r, g, b] = pixel(rgb, col, row);
                if clone_icon {
                    if r > g + 35 && b > g + 55 && b > 105 {
                        purple += 1;
                    }
                    continue;
                }
                // The blue radial cooldown wipe is brightest at its onset.
                // Count a region, so text, key labels and compression are tolerable.
                if r < 44
                    && (32..=101).contains(&g)
                    && (79..=151).contains(&b)
                    && b >= r + 68
                    && (25..=69).contains(&(b - g))
                {
                    blue += 1;
                    if row.abs_diff(y) <= timer_y && col.abs_diff(x) <= timer_x {
                        timer_blue += 1;
                    }
                }
            }
        }
        let area = (2 * radius + 1).pow(2);
        if clone_icon {
            return if purple * 4 >= area { 100 } else { 0 };
        }
        let full = 100 * blue / area;
        // Short recasts can show a decimal timer over the wipe from frame one.
        // Only accept evidence around the digits if half the slot is already
        // blue. Keep the full score for spells without text and smaller slots.
        // Round half down to a whole pixel for the odd-sized sample.
        if index >= 4 || blue < area / 2 {
            return full as u8;
        }
        let around = area - (2 * timer_x + 1) * (2 * timer_y + 1);
        full.max(100 * (blue - timer_blue) / around) as u8
    }
}

fn pixel(rgb: &[u8], x: usize, y: usize) -> [i32; 3] {
    let offset = (y * WIDTH + x) * 3;
    [
        rgb[offset].into(),
        rgb[offset + 1].into(),
        rgb[offset + 2].into(),
    ]
}

#[derive(Clone, serde::Serialize, Default)]
pub(crate) struct Analysis {
    pub calibrated: bool,
    pub casts: Vec<LeagueInput>,
}

#[derive(Clone, Copy, Default)]
struct Signal {
    clear: u8,
    pending: Option<u8>,
}

impl Signal {
    // Require a new edge after a clear interval and two consecutive samples.
    // No per-spell timer: genuine cooldown resets can rearm immediately.
    fn edge(&mut self, slot: usize, score: u8) -> bool {
        let (floor, peak) = if slot < 4 { (55, 62) } else { (36, 36) };
        if score < floor {
            // A fading effect can gradually reveal an existing cooldown.
            // Intermediate blue coverage is neither clear nor a new onset.
            self.clear = if score < 36 {
                self.clear.saturating_add(1)
            } else {
                0
            };
            self.pending = None;
            return false;
        }
        let prior = self.pending.take();
        if self.clear >= 6 {
            self.pending = Some(score);
        }
        self.clear = 0;
        prior.is_some_and(|p| p.max(score) >= peak)
    }
}

pub(crate) struct Detector<'a> {
    profile: Profile,
    inputs: &'a [LeagueInput],
    start: f64,
    frame: usize,
    layout: Option<Layout>,
    signals: [Signal; SLOTS],
    latest: [Option<&'a LeagueInput>; SLOTS],
    used: [bool; SLOTS],
    result: Analysis,
}

impl<'a> Detector<'a> {
    pub fn new(block: u32, inputs: &'a [LeagueInput], profile: Profile) -> Self {
        let mut used = [false; SLOTS];
        for input in inputs {
            if let Some(i) = slot(input.action) {
                used[i] = true;
            }
        }
        Self {
            inputs,
            profile,
            start: f64::from(block) * f64::from(BLOCK),
            frame: 0,
            layout: None,
            signals: [Signal::default(); SLOTS],
            latest: [None; SLOTS],
            used,
            result: Analysis::default(),
        }
    }

    pub fn observe(&mut self, rgb: &[u8]) {
        let layout = if self.frame.is_multiple_of(15) || self.layout.is_none() {
            Layout::find(rgb)
        } else {
            self.layout
        };
        let mut scores = [0; SLOTS];
        if let Some(geometry) = layout {
            for (i, score) in scores.iter_mut().enumerate() {
                if self.used[i] {
                    *score = geometry.activation(rgb, i, self.profile);
                }
            }
        }
        self.step(self.frame, layout, scores);
        self.frame += 1;
    }

    fn step(&mut self, frame: usize, layout: Option<Layout>, scores: [u8; SLOTS]) {
        if self.layout != layout {
            self.signals = [Signal::default(); SLOTS];
            self.layout = layout;
        }
        if layout.is_none() {
            return;
        }
        self.result.calibrated = true;
        // The confirmation frame follows the observed onset by one video tick.
        let time = (self.start - 1.0).max(0.0) + frame.saturating_sub(1) as f64 / FPS as f64;
        while let Some((input, rest)) = self.inputs.split_first() {
            if input.t_s > time + 1.0 / FPS as f64 {
                break;
            }
            self.inputs = rest;
            if let Some(i) = slot(input.action) {
                self.latest[i] = Some(input);
            }
        }
        for (i, score) in scores.into_iter().enumerate() {
            if !self.signals[i].edge(i, score) {
                continue;
            }
            let Some(input) = self.latest[i].take() else {
                continue;
            };
            if time - input.t_s > 0.5 || time < self.start || time >= self.start + f64::from(BLOCK)
            {
                continue;
            }
            self.result.casts.push(LeagueInput {
                t_s: time,
                ..input.clone()
            });
        }
    }

    pub fn finish(self) -> Analysis {
        self.result
    }
}

#[cfg(test)]
mod tests;

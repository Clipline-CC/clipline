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
        Item { .. } | MegaQ | MegaW | MegaE | RecastQ | RecastW | RecastE => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Profile {
    Standard,
    Neeko,
    LeeSin,
    Rakan,
    KaiSa,
    Twitch,
    Gnar,
    Viktor,
}

impl Profile {
    // Replay the opening of a recast window even when the second cast
    // or automatic expiry belongs to the next block.
    pub(crate) fn seek(self, start: f64) -> f64 {
        let pre_roll = match self {
            Self::Rakan => 5.0,
            Self::LeeSin => 4.0,
            _ => 1.0,
        };
        (start - pre_roll).max(0.0)
    }

    // These casts still use the observed cooldown time. Only extend
    // how far back we can pair that edge with a matching input.
    // A block query (None) must include the longest window for the profile.
    pub(crate) fn lookback(self, action: Option<LeagueAction>) -> f64 {
        match (self, action) {
            (Self::LeeSin, None | Some(LeagueAction::E)) => 0.65, // Tempest to Cripple
            (Self::Rakan, None | Some(LeagueAction::Q)) => 1.25,  // buffered during W
            (Self::Gnar, None | Some(LeagueAction::W)) => 0.85,   // Wallop's slam
            (Self::Viktor, None | Some(LeagueAction::E)) => 3.0,  // drag to aim the laser
            _ => 0.5,
        }
    }

    pub(crate) fn delayed_action(self) -> Option<LeagueAction> {
        match self {
            Self::KaiSa => Some(LeagueAction::E),
            Self::Rakan | Self::Twitch => Some(LeagueAction::Q),
            _ => None,
        }
    }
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
        self.vertical_hits(rgb, dx, |[r, g, b]| r < 34 && g < 45 && b < 51)
    }

    fn glowing_spell(self, rgb: &[u8]) -> bool {
        CENTERS[..4].iter().any(|&(x, _)| {
            [x - 9, x + 9].into_iter().all(|edge| {
                self.vertical_hits(rgb, edge, |[r, g, b]| g > 90 && g > r + 30 && b > r + 30) >= 4
            })
        })
    }

    fn vertical_hits(self, rgb: &[u8], dx: i32, matches: impl Fn([i32; 3]) -> bool) -> usize {
        let tolerance = self.scaled(1) as usize;
        (29..=41)
            .step_by(3)
            .filter(|&dy| {
                let (x, y) = self.center(dx, dy);
                (x - tolerance..=x + tolerance).any(|col| matches(pixel(rgb, col, y)))
            })
            .count()
    }

    fn find(rgb: &[u8], tracking: Option<Self>) -> Option<Self> {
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
            // Level-up prompts can leave only a third of the edge visible.
            let obscured = gold < 20 && contrast < 18;
            if obscured && (contrast < 12 || (gold < 12 && contrast < 16)) {
                continue;
            }
            let gaps = [-78, -56, -34, -12, 10].map(|dx| layout.divider(rgb, dx));
            let total = gaps.iter().sum::<usize>();
            let ordinary = gold >= 24 && total >= 19;
            // A weaker rail needs extra independent evidence from both
            // summoner boundaries and at least four spell separators.
            let supported = || {
                if ![30, 49].iter().all(|&dx| layout.divider(rgb, dx) >= 4) {
                    return false;
                }
                let intact = gaps.iter().filter(|&&hits| hits >= 4).count();
                if obscured {
                    // Under level-up arrows the remaining edge can be
                    // tinted. Require every divider in that case.
                    return intact == 5 || (gold >= 12 && intact >= 4);
                }
                // A level-up flash can cover a third divider mid-cast.
                // Only retain the same scale under a strong, continuous rail.
                let strong = gold >= 32 && contrast >= 30;
                // An illuminated ability replaces its two dark dividers
                // with parallel cyan lines just inside the icon.
                intact >= 3
                    || (strong && tracking == Some(layout) && intact == 2)
                    || (contrast >= 18 && total >= 8 && intact >= 1 && layout.glowing_spell(rgb))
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

    // Mini's passive W stays tan. Mega's W is red (even when dimmed)
    // or covered by a blue cooldown. Rage alone is gray in both forms.
    fn gnar_action(self, rgb: &[u8], action: LeagueAction) -> LeagueAction {
        use LeagueAction::*;
        let mega = match action {
            W => return MegaW,
            Q => MegaQ,
            E => MegaE,
            _ => return action,
        };
        let (x, y) = self.center(-45, 35);
        let radius = self.scaled(7) as usize;
        let mut matches = 0;
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let [r, g, b] = pixel(rgb, col, row);
                let red = r > g + 10 && r > b + 8 && (r > g + 40 || (g < 55 && b < 55));
                let blue = b > r + 35 && b > g + 15;
                matches += usize::from(red || blue);
            }
        }
        if matches * 2 >= (2 * radius + 1).pow(2) {
            mega
        } else {
            action
        }
    }

    // Sample each side separately so a bright timer or a neighboring spell
    // cannot supply the whole signal. One edge can be lost during scaling.
    fn control_border(self, rgb: &[u8], index: usize) -> bool {
        let (dx, dy) = CENTERS[index];
        let (x, y) = self.center(dx, dy);
        let near = self.scaled(8) as usize;
        let far = self.scaled(11) as usize;
        let mut hits = [0; 4];
        for offset in (-6..=6).step_by(2) {
            let (col, row) = self.center(dx + offset, dy - offset);
            let mut found = [false; 4];
            for d in near..=far {
                for (i, (cx, cy)) in [(col, y - d), (col, y + d), (x - d, row), (x + d, row)]
                    .into_iter()
                    .enumerate()
                {
                    let [r, g, b] = pixel(rgb, cx, cy);
                    found[i] |= r > 155 && g > 130 && r > b + 45 && g > b + 25;
                }
            }
            for (i, hit) in found.into_iter().enumerate() {
                hits[i] += i32::from(hit);
            }
        }
        hits.into_iter().filter(|&count| count >= 4).count() >= 3
    }

    // Twitch Q dims during the windup, then turns almost black in
    // camouflage. The blue cooldown may be many seconds later.
    fn ambush(self, rgb: &[u8]) -> (bool, bool) {
        let (x, y) = self.center(-67, 35);
        let radius = self.scaled(7) as usize;
        let area = (2 * radius + 1).pow(2);
        let mut dark = 0;
        let mut teal = 0;
        let mut blue = 0;
        for row in y - radius..=y + radius {
            for col in x - radius..=x + radius {
                let [r, g, b] = pixel(rgb, col, row);
                dark += usize::from(r < 40 && g < 55 && b < 62);
                teal += usize::from(g > r + 38 && b > r + 32 && g > 75);
                blue += usize::from(cooldown_blue(r, g, b));
            }
        }
        if teal * 10 >= area || blue * 10 >= area {
            return (false, false);
        }
        let coverage = 100 * dark / area;
        ((48..80).contains(&coverage), coverage >= 85)
    }

    fn activation(self, rgb: &[u8], index: usize, profile: Profile) -> u8 {
        let (dx, dy) = CENTERS[index];
        let (x, y) = self.center(dx, dy);
        let radius = self.scaled(match index {
            0..=3 => 7,
            4..=5 => 6,
            _ => 5,
        }) as usize;
        // The Quickness opens a gold border. Its blue cooldown starts
        // when Rakan stops charming enemies, sometimes at death.
        if profile == Profile::Rakan && index == 3 {
            return if self.control_border(rgb, index) {
                100
            } else {
                0
            };
        }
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
                if cooldown_blue(r, g, b) {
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
        if index >= 4 || (blue < area / 2 && (index != 3 || full < 45)) {
            return full as u8;
        }
        let around = area - (2 * timer_x + 1) * (2 * timer_y + 1);
        let masked = 100 * (blue - timer_blue) / around;
        // Long ultimate timers can obscure slightly more than half the icon.
        // A partial wipe may start a pair but cannot supply its required peak.
        if blue < area / 2 {
            return full.max(masked.min(55)) as u8;
        }
        full.max(masked) as u8
    }
}

fn cooldown_blue(r: i32, g: i32, b: i32) -> bool {
    r < 44
        && (32..=101).contains(&g)
        && (79..=151).contains(&b)
        && b >= r + 68
        && (25..=69).contains(&(b - g))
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
        self.edge_after(slot, score, 6)
    }

    fn edge_after(&mut self, slot: usize, score: u8, clear_frames: u8) -> bool {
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
        if self.clear >= clear_frames {
            self.pending = Some(score);
        }
        self.clear = 0;
        prior.is_some_and(|p| p.max(score) >= peak)
    }
}

// A new purple buff marks the start of Kai'Sa E. Other purple buffs
// can share this row, so wait for the E cooldown before publishing it.
#[derive(Default)]
struct Supercharge {
    buffs: [[Signal; 6]; 3],
}

impl Supercharge {
    fn onset(&mut self, layout: Layout, rgb: &[u8]) -> bool {
        // Buffs wrap, and level-up prompts lift the row. The highest
        // row can be partially cropped. Require at least half a sample.
        let radius = layout.scaled(4);
        let mut appeared = false;
        for (signals, height) in self.buffs.iter_mut().zip([58, 71, 85]) {
            let y = HEIGHT as i32 - layout.scaled(height);
            let top = (y - radius).max(0);
            let bottom = y + radius;
            if bottom - top + 1 < radius {
                continue;
            }
            let area = (bottom - top + 1) * (2 * radius + 1);
            for (slot, signal) in signals.iter_mut().enumerate() {
                let x = layout.center(-97 + 13 * slot as i32, 0).0 as i32;
                let mut purple = 0;
                for row in top..=bottom {
                    for col in x - radius..=x + radius {
                        let [r, g, b] = pixel(rgb, col as usize, row as usize);
                        if r > g + 25 && b > g + 55 && b > 95 {
                            purple += 1;
                        }
                    }
                }
                let score = if purple * 5 >= area { 100 } else { 0 };
                appeared |= signal.edge(2, score);
            }
        }
        appeared
    }
}

pub(crate) const CONFIRM_FRAMES: usize = FPS * 3 / 2;

#[derive(Default)]
struct DelayedCast {
    pending: Option<LeagueInput>,
}

impl DelayedCast {
    fn observe(
        &mut self,
        time: f64,
        profile: Profile,
        onset: bool,
        input: Option<&LeagueInput>,
        confirmed: bool,
    ) -> Option<LeagueInput> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| time - p.t_s > CONFIRM_FRAMES as f64 / FPS as f64)
        {
            self.pending = None;
        }
        if confirmed && profile != Profile::Rakan {
            return self.pending.take().filter(|p| time - p.t_s >= 0.35);
        }
        if onset && self.pending.is_none() {
            if let Some(input) = input.filter(|i| time - i.t_s <= profile.lookback(Some(i.action)))
            {
                self.pending = Some(LeagueInput {
                    t_s: time,
                    ..input.clone()
                });
            }
        }
        // A point-blank quill can be confirmed on the launch itself.
        if confirmed {
            self.pending.take()
        } else {
            None
        }
    }
}

pub(crate) struct Detector<'a> {
    profile: Profile,
    inputs: &'a [LeagueInput],
    start: f64,
    frame: usize,
    layout: Option<Layout>,
    signals: [Signal; SLOTS],
    storm: storm::Storm,
    lee: lee::Stages,
    dance: rakan::BattleDance,
    charge: Supercharge,
    windup: Signal,
    delayed: DelayedCast,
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
            storm: storm::Storm::default(),
            lee: lee::Stages::default(),
            dance: rakan::BattleDance::default(),
            charge: Supercharge::default(),
            windup: Signal::default(),
            delayed: DelayedCast::default(),
            latest: [None; SLOTS],
            used,
            result: Analysis::default(),
        }
    }

    pub fn observe(&mut self, rgb: &[u8]) {
        let layout = if self.frame.is_multiple_of(15) || self.layout.is_none() {
            Layout::find(rgb, self.layout.filter(|_| self.delayed.pending.is_some()))
        } else {
            self.layout
        };
        let mut scores = [0; SLOTS];
        if let Some(geometry) = layout {
            for (i, score) in scores.iter_mut().enumerate() {
                if self.used[i] && !(self.profile == Profile::Twitch && i == 0) {
                    *score = geometry.activation(rgb, i, self.profile);
                }
            }
        }
        self.step(self.frame, layout, scores, rgb);
        self.frame += 1;
    }

    fn step(&mut self, frame: usize, layout: Option<Layout>, scores: [u8; SLOTS], rgb: &[u8]) {
        if self.layout != layout {
            self.signals = [Signal::default(); SLOTS];
            self.storm = storm::Storm::default();
            self.lee = lee::Stages::default();
            self.dance.reset_signals();
            self.charge = Supercharge::default();
            self.windup = Signal::default();
            self.delayed = DelayedCast::default();
            self.layout = layout;
        }
        let Some(layout) = layout else { return };
        self.result.calibrated = true;
        // The confirmation frame follows the observed onset by one video tick.
        let seek = self.profile.seek(self.start);
        let time = seek + frame.saturating_sub(1) as f64 / FPS as f64;
        let frame_time = seek + frame as f64 / FPS as f64;
        let mut stages = [None; 3];
        if self.profile == Profile::LeeSin {
            self.collect_inputs(time);
            self.lee.sample_energy(layout, rgb, &mut self.result.casts);
            for (i, stage) in stages.iter_mut().enumerate() {
                if self.used[i] {
                    *stage = self
                        .lee
                        .observe(i, frame, layout, rgb, scores[i])
                        .map(|action| (action, self.latest[i].take()));
                }
            }
        } else if self.profile == Profile::Rakan && self.used[2] {
            self.collect_inputs(time);
            if self.dance.observe(frame, layout, rgb, scores[2]) {
                let prior = self.latest[2]
                    .take()
                    .filter(|press| time - press.t_s <= self.profile.lookback(Some(press.action)));
                stages[2] = Some(((LeagueAction::E, false), prior));
            }
        }
        self.collect_inputs(frame_time);
        for (i, score) in scores.into_iter().enumerate() {
            if !self.used[i] {
                continue;
            }
            if Some(i) == self.profile.delayed_action().and_then(slot) {
                let (onset, confirmed) = if self.profile == Profile::Rakan {
                    let (launch, heal_or_cooldown) = layout.quill(rgb, score);
                    (
                        self.windup.edge(i, launch),
                        self.signals[i].edge(i, if heal_or_cooldown { 100 } else { 0 }),
                    )
                } else if self.profile == Profile::Twitch {
                    let (dim, hidden) = layout.ambush(rgb);
                    (
                        self.windup.edge(i, if dim { 100 } else { 0 }),
                        self.signals[i].edge(i, if hidden { 100 } else { 0 }),
                    )
                } else {
                    (
                        self.charge.onset(layout, rgb),
                        self.signals[i].edge(i, score),
                    )
                };
                let press = if onset { self.latest[i].take() } else { None };
                if let Some(cast) =
                    self.delayed
                        .observe(time, self.profile, onset, press, confirmed)
                {
                    if cast.t_s >= self.start && cast.t_s < self.start + f64::from(BLOCK) {
                        self.result.casts.push(cast);
                    }
                }
                continue;
            }
            if self.profile == Profile::Viktor && i == 3 {
                if let Some(cast) =
                    self.storm
                        .observe(frame_time, layout, rgb, score, &mut self.latest[i])
                {
                    if cast.t_s >= self.start && cast.t_s < self.start + f64::from(BLOCK) {
                        self.result.casts.push(cast);
                    }
                }
                continue;
            }
            let (input, action, pending) = if (self.profile == Profile::LeeSin && i < 3)
                || (self.profile == Profile::Rakan && i == 2)
            {
                // A new press on the confirmation frame may be a second cast.
                let Some(((action, pending), prior)) = stages[i] else {
                    continue;
                };
                let Some(input) = prior.or_else(|| self.latest[i].take()) else {
                    continue;
                };
                (input, action, pending)
            } else {
                if !self.signals[i].edge(i, score) {
                    continue;
                }
                let Some(input) = self.latest[i].take() else {
                    continue;
                };
                (input, input.action, false)
            };
            if time - input.t_s > self.profile.lookback(Some(input.action))
                || time < self.start
                || time >= self.start + f64::from(BLOCK)
            {
                continue;
            }
            let cast = LeagueInput {
                t_s: time,
                action: if self.profile == Profile::Gnar {
                    layout.gnar_action(rgb, action)
                } else {
                    action
                },
                ..input.clone()
            };
            if pending {
                self.lee.pending.push(cast);
            } else {
                self.result.casts.push(cast);
            }
        }
    }

    fn collect_inputs(&mut self, until: f64) {
        while let Some((input, rest)) = self.inputs.split_first() {
            if input.t_s > until {
                break;
            }
            self.inputs = rest;
            if let Some(i) = slot(input.action) {
                self.latest[i] = Some(input);
            }
        }
    }

    pub fn finish(mut self) -> Analysis {
        if self.profile.delayed_action().is_some()
            || matches!(
                self.profile,
                Profile::Gnar | Profile::Viktor | Profile::LeeSin
            )
        {
            // Wallop finishes just as a buffered Q can fire. On a shared
            // frame show the slam first without inventing an earlier timestamp.
            self.result.casts.sort_by(|a, b| {
                a.t_s.total_cmp(&b.t_s).then_with(|| {
                    (b.action == LeagueAction::MegaW).cmp(&(a.action == LeagueAction::MegaW))
                })
            });
        }
        self.result
    }
}

mod lee;
mod rakan;
mod storm;
#[cfg(test)]
mod tests;

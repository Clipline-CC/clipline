//! Review-only HUD detector. Presses nominate slots; visible HUD transitions confirm casts.
use clipline_events::{LeagueAction, LeagueInput};

pub(crate) const BLOCK: u32 = 12;
pub(crate) const FPS: usize = 60;
pub(crate) const CONFIRM_FRAMES: usize = FPS * 3 / 2;
const WIDTH: usize = 480;
const HEIGHT: usize = 108;
pub(crate) const FRAME_BYTES: usize = WIDTH * HEIGHT * 3;
const SLOTS: usize = 13;

// Centers relative to bottom-center at 540p; rail height scales actual icon spacing.
const CENTERS: [(i32, i32); SLOTS] = [
    (-67, 35), (-45, 35), (-23, 35), (-1, 35), (21, 39), (39, 39),
    (61, 38), (77, 38), (93, 38), (61, 22), (77, 22), (93, 22), (109, 38),
];

fn slot(action: LeagueAction) -> Option<usize> {
    use LeagueAction::*;
    Some(match action {
        Q => 0, W => 1, E => 2, R => 3, D => 4, F => 5,
        Item { slot: s @ 0..=6, .. } => 6 + usize::from(s),
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Profile { Standard, Neeko, LeeSin, Rakan, KaiSa, Twitch, Gnar, Viktor, Blitzcrank, Braum }

impl Profile {
    pub(crate) fn seek(self, start: f64) -> f64 {
        (start - match self { Self::Rakan => 5.0, Self::LeeSin => 4.0, _ => 1.0 }).max(0.0)
    }
    pub(crate) fn lookback(self, action: Option<LeagueAction>) -> f64 {
        use LeagueAction::*;
        match (self, action) {
            (Self::LeeSin, None | Some(E)) => 0.65, (Self::Rakan, None | Some(Q)) => 1.25,
            (Self::Gnar, None | Some(W)) => 0.85, (Self::Viktor, None | Some(E)) => 3.0, _ => 0.5,
        }
    }
    pub(crate) fn delayed_action(self) -> Option<LeagueAction> {
        match self { Self::KaiSa => Some(LeagueAction::E), Self::Rakan | Self::Twitch => Some(LeagueAction::Q), _ => None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout { span: i32 }

impl Layout {
    fn from_top(top: i32) -> Self { Self { span: HEIGHT as i32 - top } }
    fn scaled(self, n: i32) -> i32 { (n * self.span + 25).div_euclid(51) }
    fn center(self, x: i32, y: i32) -> (usize, usize) {
        ((WIDTH as i32 / 2 + self.scaled(x)) as usize, (HEIGHT as i32 - self.scaled(y)) as usize)
    }
    fn scan_box(self, rgb: &[u8], dx: i32, dy: i32, r_units: i32, mut f: impl FnMut(usize, usize, [i32; 3])) -> usize {
        let ((x, y), r) = (self.center(dx, dy), self.scaled(r_units) as usize);
        for row in y - r..=y + r { for col in x - r..=x + r { f(col, row, pixel(rgb, col, row)); } }
        (2 * r + 1).pow(2)
    }
    fn vertical_hits(self, rgb: &[u8], dx: i32, m: impl Fn([i32; 3]) -> bool) -> usize {
        let tol = self.scaled(1) as usize;
        (29..=41).step_by(3).filter(|&dy| {
            let (x, y) = self.center(dx, dy);
            (x - tol..=x + tol).any(|c| m(pixel(rgb, c, y)))
        }).count()
    }
    fn divider(self, rgb: &[u8], dx: i32) -> usize {
        self.vertical_hits(rgb, dx, |[r, g, b]| r < 34 && g < 45 && b < 51)
    }
    fn glowing_spell(self, rgb: &[u8]) -> bool {
        CENTERS[..4].iter().any(|&(x, _)| [x - 9, x + 9].into_iter().all(|e| self.vertical_hits(rgb, e, |[r, g, b]| g > 90 && g > r + 30 && b > r + 30) >= 4))
    }

    fn find(rgb: &[u8], tracking: Option<Self>) -> Option<Self> {
        let (mut best, mut found) = (0, None);
        for top in 6..=71 {
            let (l, mut gold, mut contrast) = (Self::from_top(top), 0, 0);
            let below = (top + l.scaled(3)) as usize;
            for x in (-77..=42).step_by(3) {
                let col = l.center(x, 0).0;
                let [r, g, b] = pixel(rgb, col, top as usize);
                if r >= 55 && r >= g && g >= b + 5 && r > b + 18 { gold += 1; }
                if r >= 64 && g >= 55 {
                    let [dr, dg, db] = pixel(rgb, col, below);
                    if dr < 40 && dg < 50 && db < 55 && r + g - dr - dg >= 70 { contrast += 1; }
                }
            }
            let obscured = gold < 20 && contrast < 18;
            if obscured && (contrast < 12 || (gold < 12 && contrast < 16)) { continue; }
            let gaps = [-78, -56, -34, -12, 10].map(|dx| l.divider(rgb, dx));
            let total: usize = gaps.iter().sum();
            let supported = || {
                if ![30, 49].iter().all(|&dx| l.divider(rgb, dx) >= 4) { return false; }
                let intact = gaps.iter().filter(|&&h| h >= 4).count();
                if obscured { return intact == 5 || (gold >= 12 && intact >= 4); }
                intact >= 3 || (gold >= 32 && contrast >= 30 && tracking == Some(l) && intact == 2)
                    || (contrast >= 18 && total >= 8 && intact >= 1 && l.glowing_spell(rgb))
            };
            let score = gold + contrast + total * 2;
            if score > best && ((gold >= 24 && total >= 19) || supported()) { best = score; found = Some(l); }
        }
        found
    }

    fn gnar_action(self, rgb: &[u8], action: LeagueAction) -> LeagueAction {
        use LeagueAction::*;
        let mega = match action { W => return MegaW, Q => MegaQ, E => MegaE, _ => return action };
        let mut hits = 0;
        let area = self.scan_box(rgb, -45, 35, 7, |_, _, [r, g, b]| {
            hits += usize::from((r > g + 10 && r > b + 8 && (r > g + 40 || (g < 55 && b < 55))) || (b > r + 35 && b > g + 15));
        });
        if hits * 2 >= area { mega } else { action }
    }

    fn control_border(self, rgb: &[u8], index: usize) -> bool {
        let (dx, dy) = CENTERS[index];
        let ((x, y), near, far, mut hits) = (self.center(dx, dy), self.scaled(8) as usize, self.scaled(11) as usize, [0; 4]);
        for off in (-6..=6).step_by(2) {
            let ((col, row), mut found) = (self.center(dx + off, dy - off), [false; 4]);
            for d in near..=far {
                for (i, (cx, cy)) in [(col, y - d), (col, y + d), (x - d, row), (x + d, row)].into_iter().enumerate() {
                    let [r, g, b] = pixel(rgb, cx, cy);
                    found[i] |= r > 155 && g > 130 && r > b + 45 && g > b + 25;
                }
            }
            for (h, f) in hits.iter_mut().zip(found) { *h += i32::from(f); }
        }
        hits.into_iter().filter(|&c| c >= 4).count() >= 3
    }

    fn ambush(self, rgb: &[u8]) -> (bool, bool) {
        let (mut dark, mut teal, mut blue) = (0, 0, 0);
        let area = self.scan_box(rgb, -67, 35, 7, |_, _, [r, g, b]| {
            dark += usize::from(r < 40 && g < 55 && b < 62);
            teal += usize::from(g > r + 38 && b > r + 32 && g > 75);
            blue += usize::from(cooldown_blue(r, g, b));
        });
        if teal * 10 >= area || blue * 10 >= area { return (false, false); }
        let cov = 100 * dark / area;
        ((48..80).contains(&cov), cov >= 85)
    }

    fn iron_will(self, rgb: &[u8]) -> u8 {
        let (mut red, mut teal) = (0, 0);
        let area = self.scan_box(rgb, -45, 35, 7, |_, _, [r, g, b]| {
            red += usize::from(r > g + 25 && r > b + 12 && r < 155);
            teal += usize::from(g > r + 25 && b > r + 30 && g > 75);
        });
        if red * 5 >= area * 2 && teal * 10 < area { 100 } else { 0 }
    }

    fn quill(self, rgb: &[u8], blue: u8) -> (u8, bool) {
        if blue >= 55 { return (100, true); }
        let (mut orange, mut gray, mut light) = (0, 0, 0);
        let area = self.scan_box(rgb, CENTERS[0].0, CENTERS[0].1, 7, |_, _, [r, g, b]| {
            let low = r.min(g).min(b);
            let chroma = r.max(g).max(b) - low;
            orange += usize::from(r > g + 20 && g > b + 30);
            gray += usize::from(chroma < 25);
            light += usize::from(low > 115 && chroma < 55);
        });
        if orange * 5 >= area { (0, false) } else if gray * 5 >= area * 2 { (100, light * 5 >= area) } else { (45, false) }
    }

    fn dance_ready(self, rgb: &[u8]) -> bool {
        let mut green = 0;
        let area = self.scan_box(rgb, CENTERS[2].0, CENTERS[2].1, 7, |_, _, [r, g, b]| green += usize::from(g > 95 && g > r + 15 && g > b + 30));
        green * 3 >= area
    }

    fn power_fist_armed(self, rgb: &[u8]) -> bool {
        // Power Fist dims to warm gray before the hit. Reject the bright ready
        // icon, red CC cross and blue cooldown by their mean color.
        let (mut r, mut g, mut b, mut white) = (0, 0, 0, 0);
        let (dx, dy) = CENTERS[2];
        let area = self.scan_box(rgb, dx, dy, 7, |_, _, [red, green, blue]| {
            r += red;
            g += green;
            b += blue;
            white += i32::from(red.min(green).min(blue) > 120);
        }) as i32;
        let (r, g, b) = (r / area, g / area, b / area);
        // The last fraction of cooldown can be equally dark but still has white digits.
        if white * 20 >= area || !(32..=58).contains(&g) || !(0..=24).contains(&(r - g)) || b > g + 12 {
            return false;
        }
        // Death also dims E but immediately empties the mana bar.
        (-88..=-75).any(|dx| {
            let (x, y) = self.center(dx, 8);
            let [r, g, b] = pixel(rgb, x, y);
            b > 80 && b > g + 30 && b > r + 55
        })
    }

    fn activation(self, rgb: &[u8], index: usize, profile: Profile) -> u8 {
        // Share one edge with the cooldown so even an immediate hit counts once.
        if profile == Profile::Blitzcrank && index == 2 && self.power_fist_armed(rgb) { return 100; }
        // The gold border marks activation. Cooldown starts when the effect ends.
        if matches!((profile, index), (Profile::Braum, 2) | (Profile::Rakan, 3)) {
            return if self.control_border(rgb, index) { 100 } else { 0 };
        }
        let (dx, dy) = CENTERS[index];
        let ((x, y), r_units) = (self.center(dx, dy), match index { 0..=3 => 7, 4..=5 => 6, _ => 5 });
        let r = self.scaled(r_units) as usize;
        let ((tx, ty), clone) = ((3 * r / 4, r / 2), profile == Profile::Neeko && index == 1);
        let (mut purple, mut blue, mut t_blue) = (0, 0, 0);
        let area = self.scan_box(rgb, dx, dy, r_units, |col, row, [r, g, b]| {
            if clone { purple += usize::from(r > g + 35 && b > g + 55 && b > 105); }
            else if cooldown_blue(r, g, b) { blue += 1; t_blue += usize::from(row.abs_diff(y) <= ty && col.abs_diff(x) <= tx); }
        });
        if clone { return if purple * 4 >= area { 100 } else { 0 }; }
        let full = 100 * blue / area;
        if index >= 4 || (blue < area / 2 && (index != 3 || full < 45)) { return full as u8; }
        let masked = 100 * (blue - t_blue) / (area - (2 * tx + 1) * (2 * ty + 1));
        full.max(if blue < area / 2 { masked.min(55) } else { masked }) as u8
    }
}

fn cooldown_blue(r: i32, g: i32, b: i32) -> bool {
    r < 44 && (32..=101).contains(&g) && (79..=151).contains(&b) && b >= r + 68 && (25..=69).contains(&(b - g))
}
fn pixel(rgb: &[u8], x: usize, y: usize) -> [i32; 3] {
    let o = (y * WIDTH + x) * 3;
    [rgb[o].into(), rgb[o + 1].into(), rgb[o + 2].into()]
}

#[derive(Clone, serde::Serialize, Default)]
pub(crate) struct Analysis { pub calibrated: bool, pub casts: Vec<LeagueInput> }

#[derive(Clone, Copy, Default)]
struct Signal { clear: u8, pending: Option<u8> }

impl Signal {
    fn edge(&mut self, slot: usize, score: u8) -> bool { self.edge_after(slot, score, 6) }
    fn edge_after(&mut self, slot: usize, score: u8, clear_frames: u8) -> bool {
        let (floor, peak) = if slot < 4 { (55, 62) } else { (36, 36) };
        if score < floor {
            self.clear = if score < 36 { self.clear.saturating_add(1) } else { 0 };
            self.pending = None;
            return false;
        }
        let prior = self.pending.take();
        if self.clear >= clear_frames { self.pending = Some(score); }
        self.clear = 0;
        prior.is_some_and(|p| p.max(score) >= peak)
    }
}

#[derive(Default)]
struct Storm { clear: u8, wipe: u8, pending: Option<LeagueInput> }

impl Storm {
    fn observe(&mut self, time: f64, l: Layout, rgb: &[u8], score: u8, input: &mut Option<&LeagueInput>) -> Option<LeagueInput> {
        if score >= 45 {
            if self.clear >= 6 {
                self.pending = input.take().filter(|i| time - i.t_s <= Profile::Viktor.lookback(Some(i.action)))
                    .map(|i| LeagueInput { t_s: time, ..i.clone() });
            }
            self.clear = 0;
            self.wipe = self.wipe.saturating_add(1);
            return None;
        }
        let wipe = std::mem::take(&mut self.wipe);
        self.clear = if score < 36 { self.clear.saturating_add(1) } else { 0 };
        self.pending.take().filter(|_| wipe <= 2 && l.control_border(rgb, 3))
    }
}

#[derive(Default)]
struct LeeStages {
    border: [Signal; 3], cooldown: [Signal; 3], iron: Signal, energy: [usize; 6],
    pending: Vec<LeagueInput>, ready: [Option<usize>; 3], last_wipe: [Option<usize>; 3],
}

impl LeeStages {
    fn sample_energy(&mut self, l: Layout, rgb: &[u8], casts: &mut Vec<LeagueInput>) {
        self.energy.rotate_left(1);
        self.energy[5] = (-88..=46).filter(|&dx| (7..=9).filter(|&dy| {
            let (x, y) = l.center(dx, dy);
            let [r, g, b] = pixel(rgb, x, y);
            r > b + 50 && g > b + 45
        }).count() >= 2).count();
        if !self.pending.is_empty() {
            if self.spent_energy() { casts.append(&mut self.pending); } else { self.pending.clear(); }
        }
    }
    fn spent_energy(&self) -> bool {
        (7..=28).contains(&self.energy[..4].iter().max().copied().unwrap_or(0).saturating_sub(self.energy[5]))
    }
    fn observe(&mut self, i: usize, frame: usize, l: Layout, rgb: &[u8], score: u8) -> Option<(LeagueAction, bool)> {
        use LeagueAction::*;
        let gold = l.control_border(rgb, i);
        let opened = self.border[i].edge(i, if gold { 100 } else { 0 });
        let iron = i == 1 && self.iron.edge(i, l.iron_will(rgb));
        let recent = |at: Option<usize>, w| at.is_some_and(|at| frame - at <= w);
        let (marked, launched) = (recent(self.ready[i], FPS * 3 + 15), i == 0 && recent(self.last_wipe[i], FPS * 4));
        if self.cooldown[i].edge_after(i, score, if launched && (gold || marked) { 3 } else { 6 }) {
            let (second, late) = (marked || launched || (i == 0 && gold), marked && !recent(self.ready[i], FPS * 5 / 2));
            self.last_wipe[i] = (!second).then_some(frame);
            self.ready[i] = None;
            if second && i != 0 && self.energy[5] == 0 && self.energy[0] > 30 { return None; }
            let action = if second { [RecastQ, RecastW, RecastE][i] } else { [Q, W, E][i] };
            return Some((action, i != 0 && late && !self.spent_energy()));
        }
        if (opened || iron) && !marked {
            self.ready[i] = Some(frame);
            if i != 0 && !recent(self.last_wipe[i], FPS / 3) { return Some(([Q, W, E][i], false)); }
        }
        None
    }
}

#[derive(Default)]
struct Trackers {
    signals: [Signal; SLOTS],
    storm: Storm,
    lee: LeeStages,
    buffs: [[Signal; 6]; 3],
    windup: Signal,
    delayed: Option<LeagueInput>,
    dance_green: Signal,
    dance_cd: Signal,
}

impl Trackers {
    fn supercharge(&mut self, l: Layout, rgb: &[u8]) -> bool {
        let (r, mut appeared) = (l.scaled(4), false);
        for (signals, h) in self.buffs.iter_mut().zip([58, 71, 85]) {
            let y = HEIGHT as i32 - l.scaled(h);
            let (top, bottom) = ((y - r).max(0), y + r);
            if bottom - top + 1 < r { continue; }
            let area = (bottom - top + 1) * (2 * r + 1);
            for (s, sig) in signals.iter_mut().enumerate() {
                let (x, mut purple) = (l.center(-97 + 13 * s as i32, 0).0 as i32, 0);
                for row in top..=bottom {
                    for col in x - r..=x + r {
                        let [pr, pg, pb] = pixel(rgb, col as usize, row as usize);
                        purple += i32::from(pr > pg + 25 && pb > pg + 55 && pb > 95);
                    }
                }
                appeared |= sig.edge(2, if purple * 5 >= area { 100 } else { 0 });
            }
        }
        appeared
    }
}

pub(crate) struct Detector<'a> {
    profile: Profile,
    inputs: &'a [LeagueInput],
    start: f64,
    frame: usize,
    layout: Option<Layout>,
    t: Trackers,
    dance_opened: Option<usize>,
    latest: [Option<&'a LeagueInput>; SLOTS],
    used: [bool; SLOTS],
    result: Analysis,
}

impl<'a> Detector<'a> {
    pub fn new(block: u32, inputs: &'a [LeagueInput], profile: Profile) -> Self {
        let mut used = [false; SLOTS];
        for i in inputs { if let Some(s) = slot(i.action) { used[s] = true; } }
        Self {
            profile, inputs, start: f64::from(block) * f64::from(BLOCK), frame: 0, layout: None,
            t: Trackers::default(), dance_opened: None, latest: [None; SLOTS], used, result: Analysis::default(),
        }
    }

    pub fn observe(&mut self, rgb: &[u8]) {
        let layout = if self.frame.is_multiple_of(15) || self.layout.is_none() {
            Layout::find(rgb, self.layout.filter(|_| self.t.delayed.is_some()))
        } else { self.layout };
        let mut scores = [0; SLOTS];
        if let Some(g) = layout {
            for (i, score) in scores.iter_mut().enumerate() {
                if self.used[i] && !(self.profile == Profile::Twitch && i == 0) { *score = g.activation(rgb, i, self.profile); }
            }
        }
        self.step(self.frame, layout, scores, rgb);
        self.frame += 1;
    }

    fn in_block(&self, t: f64) -> bool { t >= self.start && t < self.start + f64::from(BLOCK) }

    fn step(&mut self, frame: usize, layout: Option<Layout>, scores: [u8; SLOTS], rgb: &[u8]) {
        if self.layout != layout { self.t = Trackers::default(); self.layout = layout; }
        let Some(l) = layout else { return };
        self.result.calibrated = true;
        let seek = self.profile.seek(self.start);
        let (time, frame_time) = (seek + frame.saturating_sub(1) as f64 / FPS as f64, seek + frame as f64 / FPS as f64);
        let mut stages = [None; 3];
        if self.profile == Profile::LeeSin {
            self.collect_inputs(time);
            self.t.lee.sample_energy(l, rgb, &mut self.result.casts);
            for (i, st) in stages.iter_mut().enumerate() {
                if self.used[i] { *st = self.t.lee.observe(i, frame, l, rgb, scores[i]).map(|a| (a, self.latest[i].take())); }
            }
        } else if self.profile == Profile::Rakan && self.used[2] {
            self.collect_inputs(time);
            let green = self.t.dance_green.edge(2, if l.dance_ready(rgb) { 100 } else { 0 });
            let triggered = if self.t.dance_cd.edge(2, if scores[2] >= 36 { 100 } else { 0 }) {
                self.dance_opened.take().is_some_and(|s| frame - s < 5 * FPS - 6)
            } else if green && self.dance_opened.is_none_or(|s| frame - s > 5 * FPS) {
                self.dance_opened = Some(frame);
                true
            } else { false };
            if triggered {
                let prior = self.latest[2].take().filter(|p| time - p.t_s <= self.profile.lookback(Some(p.action)));
                stages[2] = Some(((LeagueAction::E, false), prior));
            }
        }
        self.collect_inputs(frame_time);
        for (i, score) in scores.into_iter().enumerate() {
            if !self.used[i] { continue; }
            if Some(i) == self.profile.delayed_action().and_then(slot) {
                let (onset, confirmed) = match self.profile {
                    Profile::Rakan => { let (ln, ok) = l.quill(rgb, score); (self.t.windup.edge(i, ln), self.t.signals[i].edge(i, if ok { 100 } else { 0 })) }
                    Profile::Twitch => { let (dm, hd) = l.ambush(rgb); (self.t.windup.edge(i, if dm { 100 } else { 0 }), self.t.signals[i].edge(i, if hd { 100 } else { 0 })) }
                    _ => (self.t.supercharge(l, rgb), self.t.signals[i].edge(i, score)),
                };
                if self.t.delayed.as_ref().is_some_and(|p| time - p.t_s > CONFIRM_FRAMES as f64 / FPS as f64) { self.t.delayed = None; }
                let cast = if confirmed && self.profile != Profile::Rakan {
                    self.t.delayed.take().filter(|p| time - p.t_s >= 0.35)
                } else {
                    if onset {
                        let press = self.latest[i].take();
                        if self.t.delayed.is_none() {
                            if let Some(inp) = press.filter(|p| time - p.t_s <= self.profile.lookback(Some(p.action))) {
                                self.t.delayed = Some(LeagueInput { t_s: time, ..inp.clone() });
                            }
                        }
                    }
                    if confirmed { self.t.delayed.take() } else { None }
                };
                if let Some(c) = cast.filter(|c| self.in_block(c.t_s)) { self.result.casts.push(c); }
                continue;
            }
            if self.profile == Profile::Viktor && i == 3 {
                if let Some(c) = self.t.storm.observe(frame_time, l, rgb, score, &mut self.latest[i]).filter(|c| self.in_block(c.t_s)) {
                    self.result.casts.push(c);
                }
                continue;
            }
            let (input, action, pending) = if (self.profile == Profile::LeeSin && i < 3) || (self.profile == Profile::Rakan && i == 2) {
                let Some(((a, p), prior)) = stages[i] else { continue };
                let Some(inp) = prior.or_else(|| self.latest[i].take()) else { continue };
                (inp, a, p)
            } else {
                if !self.t.signals[i].edge(i, score) { continue; }
                let Some(inp) = self.latest[i].take() else { continue };
                (inp, inp.action, false)
            };
            if time - input.t_s > self.profile.lookback(Some(input.action)) || !self.in_block(time) { continue; }
            let cast = LeagueInput { t_s: time, action: if self.profile == Profile::Gnar { l.gnar_action(rgb, action) } else { action }, ..input.clone() };
            if pending { self.t.lee.pending.push(cast); } else { self.result.casts.push(cast); }
        }
    }

    fn collect_inputs(&mut self, until: f64) {
        while let Some((input, rest)) = self.inputs.split_first() {
            if input.t_s > until { break; }
            self.inputs = rest;
            if let Some(i) = slot(input.action) { self.latest[i] = Some(input); }
        }
    }

    pub fn finish(mut self) -> Analysis {
        if self.profile.delayed_action().is_some() || matches!(self.profile, Profile::Gnar | Profile::Viktor | Profile::LeeSin) {
            self.result.casts.sort_by(|a, b| a.t_s.total_cmp(&b.t_s).then_with(|| (b.action == LeagueAction::MegaW).cmp(&(a.action == LeagueAction::MegaW))));
        }
        self.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_events::LeagueAction::*;

    const BLUE: [u8; 3] = [8, 62, 112];
    const GOLD: [u8; 3] = [240, 198, 71];
    fn press(t_s: f64, action: LeagueAction) -> LeagueInput { LeagueInput { t_s, action, binding: "T".into() } }

    fn rail(top: i32) -> Vec<u8> {
        let (mut f, l) = (vec![120; FRAME_BYTES], Layout::from_top(top));
        for x in 0..WIDTH { f[(top as usize * WIDTH + x) * 3..][..3].copy_from_slice(&[97, 82, 42]); }
        for dx in [-78, -56, -34, -12, 10] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); f[(y * WIDTH + x) * 3..][..3].fill(15); } }
        f
    }
    fn paint_slot(rgb: &mut [u8], top: i32, idx: usize, color: [u8; 3], partial_w: Option<usize>) {
        let l = Layout::from_top(top);
        let ((x, y), r) = (l.center(CENTERS[idx].0, CENTERS[idx].1), l.scaled(7) as usize);
        for row in y - r..=y + r { for col in x - r..x - r + partial_w.unwrap_or(2 * r + 1) { rgb[(row * WIDTH + col) * 3..][..3].copy_from_slice(&color); } }
    }
    fn paint_border(rgb: &mut [u8], top: i32, idx: usize, sides: usize) {
        let l = Layout::from_top(top);
        let ((x, y), r, e) = (l.center(CENTERS[idx].0, CENTERS[idx].1), l.scaled(7) as usize, l.scaled(10) as usize);
        for n in x - r..=x + r {
            let m = y + n - x;
            for &(cx, cy) in &[(n, y - e), (n, y + e), (x - e, m), (x + e, m)][..sides] { rgb[(cy * WIDTH + cx) * 3..][..3].copy_from_slice(&GOLD); }
        }
    }
    fn run_scores(profile: Profile, block: u32, inputs: &[LeagueInput], flashes: &[(usize, usize, usize)]) -> Vec<LeagueInput> {
        let (mut d, l) = (Detector::new(block, inputs, profile), Layout::from_top(57));
        for f in 0..200 {
            let mut s = [0; SLOTS];
            for &(sl, a, b) in flashes { if (a..b).contains(&f) { s[sl] = 80; } }
            d.step(f, Some(l), s, &[]);
        }
        d.finish().casts
    }
    fn run_phases(profile: Profile, block: u32, inputs: &[LeagueInput], phases: &[(usize, &[u8])]) -> Analysis {
        let mut d = Detector::new(block, inputs, profile);
        for &(n, rgb) in phases { for _ in 0..n { d.observe(rgb); } }
        d.finish()
    }

    #[test]
    fn standard_scaled_and_obscured_detection() {
        assert_eq!(run_scores(Profile::Standard, 0, &[press(0.15, Q), press(0.16, W), press(0.27, Q)], &[(0, 24, 60)]), [press(0.4, Q)]);
        assert_eq!(run_scores(Profile::Standard, 0, &[press(0.2, Q), press(0.58, Q)], &[(0, 15, 20), (0, 39, 46)]), [press(0.25, Q), press(0.65, Q)]);
        assert!(run_scores(Profile::Standard, 0, &[press(0.2, R)], &[(3, 16, 17)]).is_empty());
        let mut sig = Signal::default();
        for s in [0, 0, 0, 0, 0, 0, 23, 28, 33, 43, 44, 56, 70, 70] { assert!(!sig.edge(2, s)); }
        assert_eq!(run_scores(Profile::Standard, 1, &[press(11.95, F)], &[(5, 60, 80)]), [press(12.0, F)]);
        assert!(run_scores(Profile::Standard, 1, &[press(11.95, F)], &[(5, 59, 80)]).is_empty());
        let item = Item { slot: 3, id: 3157 };
        assert_eq!(run_scores(Profile::Standard, 0, &[press(0.16, item)], &[(9, 15, 70)]), [press(0.25, item)]);
        let blank = vec![0; FRAME_BYTES];
        let res = run_phases(Profile::Standard, 0, &[press(0.12, Q)], &[(22, &blank)]);
        assert!(!res.calibrated && res.casts.is_empty());
        for top in [6, 31, 57, 71] {
            let (base, mut wiped) = (rail(top), rail(top));
            paint_slot(&mut wiped, top, 2, BLUE, None);
            assert_eq!(run_phases(Profile::Standard, 0, &[press(0.10, E), press(0.10, W)], &[(12, &base), (8, &wiped)]).casts, [press(0.2, E)]);
        }
        let (l, mut rgb) = (Layout::from_top(57), rail(57));
        for dx in [-78, -56, -12] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); rgb[(y * WIDTH + x) * 3..][..3].fill(120); } }
        for dx in [30, 49] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); rgb[(y * WIDTH + x) * 3..][..3].fill(15); } }
        rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(20);
        assert!(Layout::find(&rgb, None).is_none() && Layout::find(&rgb, Some(l)) == Some(l));
    }

    #[test]
    fn viktor_aim_and_storm_reposition() {
        assert_eq!(run_scores(Profile::Viktor, 7, &[press(84.03, E), press(84.04, W)], &[(2, 119, 125), (1, 119, 125)]), [press(83.0 + 119.0 / 60.0, E)]);
        let (base, mut blue, mut gold) = (rail(57), rail(57), rail(57));
        paint_slot(&mut blue, 57, 3, BLUE, None);
        paint_border(&mut gold, 57, 3, 3);
        assert_eq!(run_phases(Profile::Viktor, 0, &[press(0.05, R), press(0.5, R)], &[(24, &base), (1, &blue), (19, &gold)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.4]);
    }

    #[test]
    fn mega_gnar_buffered_w_precedes_q() {
        let (mut gnar_rgb, g_keys) = (rail(57), [press(11.3, W), press(11.9, Q)]);
        paint_slot(&mut gnar_rgb, 57, 1, [160, 45, 40], None);
        let mut gd = Detector::new(1, &g_keys, Profile::Gnar);
        for f in 0..63 { let mut s = [0; SLOTS]; if f >= 60 { s[..2].fill(80); } gd.step(f, Some(Layout::from_top(57)), s, &gnar_rgb); }
        assert_eq!(gd.finish().casts, [press(12.0, MegaW), press(12.0, MegaQ)]);
    }

    #[test]
    fn braum_e_counts_shield_raise_once_and_ignores_expiry() {
        for top in [31, 57, 65] {
            let (ready, mut shield, mut cooldown) = (rail(top), rail(top), rail(top));
            paint_border(&mut shield, top, 2, 3);
            paint_slot(&mut cooldown, top, 2, BLUE, None);
            let keys = [press(0.1, E), press(0.25, E), press(3.1, E)];
            let phases = [(12, &ready[..]), (180, &shield[..]), (10, &cooldown[..])];
            assert_eq!(run_phases(Profile::Braum, 0, &keys, &phases).casts, [press(0.2, E)]);
        }
    }

    #[test]
    fn blitz_e_uses_arming_time_once_even_if_spammed_through_the_hit() {
        for top in [57, 65] {
            let ready = rail(top);
            let mut armed = ready.clone();
            paint_slot(&mut armed, top, 2, [54, 47, 48], None);
            for dx in -88..=-55 {
                let (x, y) = Layout::from_top(top).center(dx, 8);
                armed[(y * WIDTH + x) * 3..][..3].copy_from_slice(&BLUE);
            }
            let mut hit = armed.clone();
            paint_slot(&mut hit, top, 2, BLUE, None);
            let keys = [press(0.1, E), press(0.3, E), press(1.1, E)];
            let phases = [(12, &ready[..]), (60, &armed[..]), (10, &hit[..])];
            assert_eq!(run_phases(Profile::Blitzcrank, 0, &keys, &phases).casts, [press(0.2, E)]);
            assert_eq!(run_phases(Profile::Standard, 0, &keys, &phases).casts, [press(1.2, E)]);
        }
    }

    #[test]
    fn blitz_e_rejects_decimal_countdown_on_a_dark_icon() {
        let ready = rail(57);
        let mut countdown = ready.clone();
        paint_slot(&mut countdown, 57, 2, [54, 47, 48], None);
        paint_slot(&mut countdown, 57, 2, [190; 3], Some(1));
        let (x, y) = Layout::from_top(57).center(-85, 8);
        countdown[(y * WIDTH + x) * 3..][..3].copy_from_slice(&BLUE);
        let phases = [(12, &ready[..]), (10, &countdown[..]), (12, &ready[..])];
        assert!(run_phases(Profile::Blitzcrank, 0, &[press(0.1, E)], &phases).casts.is_empty());
    }

    #[test]
    fn blitz_e_ignores_death_dimming_and_still_accepts_an_instant_hit() {
        let ready = rail(57);
        let mut dim = ready.clone();
        paint_slot(&mut dim, 57, 2, [54, 47, 48], None);
        let mut hit = ready.clone();
        paint_slot(&mut hit, 57, 2, BLUE, None);
        let phases = [(12, &ready[..]), (30, &dim[..]), (12, &ready[..]), (5, &hit[..])];
        assert_eq!(run_phases(Profile::Blitzcrank, 0, &[press(0.1, E), press(0.8, E)], &phases).casts, [press(0.9, E)]);
    }

    #[test]
    fn kaisa_times_e_at_buff_start() {
        let base = rail(57);
        let (mut buff, mut e_blue) = (rail(57), rail(57));
        let (bx, by) = Layout::from_top(57).center(-97, 58);
        for row in by - 4..=by + 4 { for col in bx - 4..=bx + 4 { buff[(row * WIDTH + col) * 3..][..3].copy_from_slice(&[130, 40, 180]); } }
        paint_slot(&mut e_blue, 57, 2, BLUE, None);
        assert_eq!(run_phases(Profile::KaiSa, 0, &[press(0.1, E)], &[(12, &base), (30, &buff), (10, &e_blue)]).casts, [press(0.2, E)]);
    }

    #[test]
    fn twitch_times_q_before_camouflage() {
        let base = rail(57);
        let (mut dim, mut camo) = (rail(57), rail(57));
        paint_slot(&mut dim, 57, 0, [20, 20, 20], Some(9));
        paint_slot(&mut camo, 57, 0, [20, 20, 20], None);
        assert_eq!(run_phases(Profile::Twitch, 0, &[press(0.1, Q)], &[(12, &base), (30, &dim), (10, &camo)]).casts, [press(0.2, Q)]);
    }

    #[test]
    fn neeko_w_uses_purple_transition() {
        let base = rail(57);
        let mut purple = rail(57);
        paint_slot(&mut purple, 57, 1, [140, 40, 180], None);
        assert_eq!(run_phases(Profile::Neeko, 0, &[press(0.1, W)], &[(12, &base), (10, &purple)]).casts, [press(0.2, W)]);
    }

    #[test]
    fn lee_e_recast_requires_energy_spend() {
        let fill_energy = |rgb: &mut [u8], cols: usize| { for row in 99..=101 { rgb[(row * WIDTH + 152) * 3..][..cols * 3].as_chunks_mut::<3>().0.fill([158, 127, 10]); } };
        let (mut l_base, mut l_spent) = (rail(57), rail(57));
        fill_energy(&mut l_base, 120);
        let mut l_gold = l_base.clone();
        paint_border(&mut l_gold, 57, 2, 4);
        paint_slot(&mut l_spent, 57, 2, BLUE, None);
        fill_energy(&mut l_spent, 104);
        assert_eq!(run_phases(Profile::LeeSin, 0, &[press(0.12, E), press(2.72, E)], &[(12, &l_base), (70, &l_gold), (86, &l_base), (10, &l_spent)]).casts.iter().map(|c| c.action).collect::<Vec<_>>(), [E, RecastE]);
    }

    #[test]
    fn rakan_dash_recast_ultimate_and_delayed_heal() {
        let base = rail(57);
        let (mut ready, mut green, mut r_blue, mut r_gold, mut q_ready, mut q_gray, mut q_heal) = (rail(57), rail(57), rail(57), rail(57), rail(57), rail(57), rail(57));
        paint_slot(&mut ready, 57, 2, [236, 149, 20], None); paint_slot(&mut green, 57, 2, [112, 180, 55], None);
        paint_slot(&mut r_blue, 57, 2, BLUE, Some(7)); paint_border(&mut r_gold, 57, 3, 4);
        paint_slot(&mut q_ready, 57, 0, [236, 149, 20], None); paint_slot(&mut q_gray, 57, 0, [73, 69, 67], None); paint_slot(&mut q_heal, 57, 0, [183, 181, 169], None);
        assert_eq!(run_phases(Profile::Rakan, 0, &[press(0.11, E), press(0.15, E), press(2.12, E)], &[(12, &ready), (120, &green), (10, &r_blue)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.2, 2.2]);
        assert_eq!(run_phases(Profile::Rakan, 0, &[press(0.1, R), press(4.1, R)], &[(12, &base), (150, &r_gold), (90, &base)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.2]);
        assert_eq!(run_phases(Profile::Rakan, 0, &[press(0.1, Q), press(0.8, Q)], &[(30, &q_ready), (18, &q_gray), (180, &q_heal)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.5]);
    }
}

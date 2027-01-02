//! Review-only HUD detector. Presses nominate slots; visible HUD transitions confirm casts.
use clipline_events::{LeagueAction, LeagueInput};

pub(crate) const BLOCK: u32 = 12;
pub(crate) const FPS: usize = 60;
/// Frames after a reset in which its burst can hide a new cooldown.
const RESET: usize = FPS * 3 / 4;
/// From the start of Bel'Veth's R to its cooldown, in seconds. It took 0.95 to 0.98. A bit less
/// keeps the cast behind a Flash that brought her into range.
const EATING: f64 = 0.93;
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

mod rules;
mod cards;
mod charge;
mod mark;
mod possess;
mod ferocity;
mod weapons;
mod akshan;
mod attach;
mod rearm;
mod blink;
mod chain;
mod channel;
mod charges;
mod curtain;
mod finale;
mod drop;
mod lock;
mod tint;
mod toggle;
mod veil;
mod swapback;
mod rappel;
mod recast;
mod flash;
pub(crate) use rules::Profile;
use rules::Rule;

const SPELLS: [LeagueAction; 4] = [LeagueAction::Q, LeagueAction::W, LeagueAction::E, LeagueAction::R];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    span: i32,
    /// Aphelios has his own ability bar.
    weapons: bool,
}

impl Layout {
    fn from_top(top: i32) -> Self { Self { span: HEIGHT as i32 - top, weapons: false } }
    fn icon(self, i: usize) -> (i32, i32) {
        match i {
            0 if self.weapons => (-61, 35),
            1 if self.weapons => (-36, 35),
            3 if self.weapons => (-2, 35),
            _ => CENTERS[i],
        }
    }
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
    fn still_visible(self, rgb: &[u8]) -> bool {
        let dividers = |hits| [-78, -56, -34, -12, 10, 30, 49].into_iter().filter(|&dx| self.divider(rgb, dx) >= hits).count();
        match (self.has_health(rgb), self.has_mana(rgb)) {
            // Evelynn's sparks cover most of the dividers.
            (true, true) => dividers(3) >= 2,
            (false, false) => false,
            _ => dividers(4) >= 3,
        }
    }
    fn glowing_spell(self, rgb: &[u8]) -> bool {
        CENTERS[..4].iter().any(|&(x, _)| [x - 9, x + 9].into_iter().all(|e| self.vertical_hits(rgb, e, |[r, g, b]| g > 90 && g > r + 30 && b > r + 30) >= 4))
    }

    /// How many of 40 samples along the top rail are gold, and how many stand out from below.
    fn rail(self, rgb: &[u8]) -> (usize, usize) {
        let (mut gold, mut contrast) = (0, 0);
        let top = HEIGHT as i32 - self.span;
        let below = (top + self.scaled(3)) as usize;
        for x in (-77..=42).step_by(3) {
            let col = self.center(x, 0).0;
            let [r, g, b] = pixel(rgb, col, top as usize);
            if r >= 55 && r >= g && g >= b + 5 && r > b + 18 { gold += 1; }
            if r >= 64 && g >= 55 {
                let [dr, dg, db] = pixel(rgb, col, below);
                if dr < 40 && dg < 50 && db < 55 && r + g - dr - dg >= 70 { contrast += 1; }
            }
        }
        (gold, contrast)
    }
    fn find(rgb: &[u8], tracking: Option<Self>) -> Option<Self> {
        let (mut best, mut found) = (0, None);
        for top in 6..=71 {
            let l = Self::from_top(top);
            let (gold, contrast) = l.rail(rgb);
            let obscured = gold < 20 && contrast < 18;
            let gaps = || [-78, -56, -34, -12, 10].map(|dx| l.divider(rgb, dx));
            if obscured && (contrast < 12 || (gold < 12 && contrast < 16)) {
                // Kha'Zix's evolve buttons cover most of the rail, and bright ground hides the rest.
                let covered = gold >= 12 && contrast >= 4 && l.has_health(rgb) && gaps() == [5; 5];
                if !covered { continue; }
            }
            let gaps = gaps();
            let total: usize = gaps.iter().sum();
            let supported = || {
                // Bright summoner icons can wash out part of one of their dividers.
                if [30, 49].iter().map(|&dx| l.divider(rgb, dx)).sum::<usize>() < 8 { return false; }
                let intact = gaps.iter().filter(|&&h| h >= 4).count();
                if obscured {
                    // Level-up arrows cover the rail while a glowing spell hides two dividers.
                    return intact == 5 || (gold >= 12 && intact >= 4)
                        || (intact == 3 && contrast >= 16 && l.glowing_spell(rgb));
                }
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
        self.gold_sides(rgb, index).into_iter().filter(|&c| c >= 4).count() >= 3
    }

    /// Whether a gold border surrounds a slot. Braum E often shows only its
    /// bottom and right sides at first.
    fn gold_shown(self, rgb: &[u8], index: usize) -> bool {
        let sides = self.gold_sides(rgb, index);
        let shown = |least, count| sides.iter().filter(|&&n| n >= least).count() >= count;
        shown(4, 3) || shown(6, 2)
    }

    /// The yellow burst that covers an icon when a stage is used. The flash of
    /// a finished cooldown is grayer.
    fn burst(self, rgb: &[u8], i: usize) -> bool {
        let ([r, g, b], _, _) = self.icon_color(rgb, i);
        r >= 220 && g >= 220 && b + 25 <= g
    }

    /// Gold samples out of seven along the top, bottom, left and right borders.
    fn gold_sides(self, rgb: &[u8], index: usize) -> [i32; 4] {
        let (dx, dy) = self.icon(index);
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
        hits
    }

    /// Stage of Aatrox Q shown on an icon that is off cooldown. Both recasts
    /// have a gold border, and the last one also has a "2" in the corner.
    /// `prior` is the stage and the last frame with gold on the left side.
    fn blade_stage(self, rgb: &[u8], frame: usize, prior: Option<(LeagueAction, usize)>) -> Option<(LeagueAction, usize)> {
        use LeagueAction::*;
        // The border drains clockwise from the top center: up the left side, then
        // along the top left corner. Level-up arrows also put gold at the top, so
        // the top only extends a known recast, for about a quarter of its 4s window.
        let [top, _, left, _] = self.gold_sides(rgb, 0);
        if left < 4 {
            let (stage, seen) = prior?;
            if left > 0 { return Some((stage, frame)); }
            return (top > 0 && frame - seen <= FPS * 5 / 4).then_some((stage, seen));
        }
        let (_, white, area) = self.icon_color(rgb, 0);
        // The ready flash whitens the corner too. Keep the stage seen before it.
        if white * 3 >= area { return Some((prior.map_or(RecastQ, |p| p.0), frame)); }
        let mut badge = 0;
        let corner = self.scan_box(rgb, -61, 28, 2, |_, _, [r, g, b]| {
            let low = r.min(g).min(b);
            badge += usize::from(low > 110 && r.max(g).max(b) - low < 50);
        });
        Some((if badge * 8 >= corner { FinalQ } else { RecastQ }, frame))
    }

    fn dark_percent(self, rgb: &[u8], i: usize) -> usize {
        let (mut dark, mut teal, mut blue) = (0, 0, 0);
        let (x, y) = self.icon(i);
        let area = self.scan_box(rgb, x, y, 7, |_, _, [r, g, b]| {
            dark += usize::from(r < 40 && g < 55 && b < 62);
            teal += usize::from(g > r + 38 && b > r + 32 && g > 75);
            blue += usize::from(cooldown_blue(r, g, b));
        });
        if teal * 10 >= area || blue * 10 >= area { return 0; }
        100 * dark / area
    }

    fn iron_will(self, rgb: &[u8]) -> u8 {
        let (mut red, mut teal) = (0, 0);
        let area = self.scan_box(rgb, -45, 35, 7, |_, _, [r, g, b]| {
            red += usize::from(r > g + 25 && r > b + 12 && r < 155);
            teal += usize::from(g > r + 25 && b > r + 30 && g > 75);
        });
        if red * 5 >= area * 2 && teal * 10 < area { 100 } else { 0 }
    }

    fn quill(self, rgb: &[u8], i: usize, blue: u8) -> (u8, bool) {
        if blue >= 55 { return (100, true); }
        let (mut orange, mut gray, mut light) = (0, 0, 0);
        let (x, y) = self.icon(i);
        let area = self.scan_box(rgb, x, y, 7, |_, _, [r, g, b]| {
            let low = r.min(g).min(b);
            let chroma = r.max(g).max(b) - low;
            orange += usize::from(r > g + 20 && g > b + 30);
            gray += usize::from(chroma < 25);
            light += usize::from(low > 115 && chroma < 55);
        });
        if orange * 5 >= area { (0, false) } else if gray * 5 >= area * 2 { (100, light * 5 >= area) } else { (41, false) }
    }

    fn green_icon(self, rgb: &[u8], i: usize) -> bool {
        let mut green = 0;
        let (x, y) = self.icon(i);
        let area = self.scan_box(rgb, x, y, 7, |_, _, [r, g, b]| green += usize::from(g > 95 && g > r + 15 && g > b + 30));
        green * 3 >= area
    }

    fn icon_color(self, rgb: &[u8], i: usize) -> ([i32; 3], i32, i32) {
        let (mut r, mut g, mut b, mut white) = (0, 0, 0, 0);
        let (dx, dy) = self.icon(i);
        let area = self.scan_box(rgb, dx, dy, 7, |_, _, [red, green, blue]| {
            r += red;
            g += green;
            b += blue;
            white += i32::from(red.min(green).min(blue) > 120);
        }) as i32;
        ([r / area, g / area, b / area], white, area)
    }

    fn empowered(self, rgb: &[u8], i: usize) -> bool {
        // Power Fist dims to warm gray before the hit. Reject the bright ready
        // icon, red CC cross and blue cooldown by their mean color.
        let ([r, g, b], white, area) = self.icon_color(rgb, i);
        // The last fraction of cooldown can be equally dark but still has white digits.
        white * 20 < area && (32..=58).contains(&g) && (0..=24).contains(&(r - g)) && b <= g + 12
    }

    fn has_mana(self, rgb: &[u8]) -> bool {
        (-88..=-75).any(|dx| {
            let (x, y) = self.center(dx, 8);
            let [r, g, b] = pixel(rgb, x, y);
            b > 80 && b > g + 30 && b > r + 55
        })
    }

    fn has_health(self, rgb: &[u8]) -> bool {
        (-88..=-75).any(|dx| {
            let (x, y) = self.center(dx, 14);
            let [r, g, b] = pixel(rgb, x, y);
            g > 70 && g > r + 35 && g > b + 35
        })
    }

    fn activation(self, rgb: &[u8], index: usize, rule: Rule) -> u8 {
        // Share one edge with the cooldown so even an immediate hit counts once.
        if rule == Rule::Empowered && self.empowered(rgb, index) && (self.has_mana(rgb) || self.has_health(rgb)) { return 100; }
        // The gold border marks activation. Cooldown starts when the effect ends.
        if matches!(rule, Rule::Duration | Rule::SlowDuration) { return if self.gold_shown(rgb, index) { 100 } else { 0 }; }
        let (dx, dy) = self.icon(index);
        let ((x, y), r_units) = (self.center(dx, dy), match index { 0..=3 => 7, 4..=5 => 6, _ => 5 });
        let r = self.scaled(r_units) as usize;
        let ((tx, ty), clone) = ((3 * r / 4, r / 2), rule == Rule::Purple);
        let (mut purple, mut blue, mut t_blue, mut digits) = (0, 0, 0, 0);
        // The left corners, clear of the timer, cost and charge digits. The
        // cooldown sweep reaches them last.
        let (mut corners, mut corner_blue, mut bluish) = (0, 0, 0);
        let area = self.scan_box(rgb, dx, dy, r_units, |col, row, [r, g, b]| {
            if clone { purple += usize::from(r > g + 35 && b > g + 55 && b > 105); return; }
            let corner = usize::from(col + ty <= x && row.abs_diff(y) > ty);
            corners += corner;
            bluish += usize::from(r < 90 && b >= r + 45 && b >= g + 15);
            if cooldown_blue(r, g, b) { blue += 1; corner_blue += corner; t_blue += usize::from(row.abs_diff(y) <= ty && col.abs_diff(x) <= tx); }
            else if matches!(index, 3..=5) && row.abs_diff(y) <= ty {
                let low = r.min(g).min(b);
                digits += usize::from(low > 120 && r.max(g).max(b) - low < 90);
            }
        });
        if clone { return if purple * 4 >= area { 100 } else { 0 }; }
        // Three-digit summoner timers cover much of the small blue cooldown.
        // Require both the blue background and bright central digits for this path.
        // Ultimates have a bigger icon but the same digits, such as 1:10.
        // A cost such as 200 covers more of it, but leaves the left corners.
        if (index == 3 && digits * 25 >= area
                && (blue * 20 >= area * 7 || (blue * 4 >= area && corner_blue * 20 >= corners * 11)
                    // Compression can leave the rest of a 2:00 icon a paler blue.
                    || (blue * 6 >= area && digits * 12 >= area && bluish * 5 >= area * 2)))
            || (index >= 4 && blue * 5 >= area && digits * 30 >= area) { return 100; }
        // A blurry 5:00 can hide more, but then the whole icon has turned bluish.
        if matches!(index, 4 | 5) && blue * 12 >= area && digits * 45 >= area && bluish * 5 >= area * 2 { return 100; }
        // The curved frames of Aphelios's Q and R cover some of the blue.
        if self.weapons && corner_blue * 2 >= corners
            && ((index == 0 && blue * 10 >= area * 3) || (index == 3 && blue * 5 >= area && digits * 25 >= area)) { return 100; }
        let mut full = 100 * blue / area;
        // Charge and cost digits together can hold a full cooldown at 52.
        // The last charge of Azir W starts partway through its timer, at 40.
        // A half-second lock between charges, such as Caitlyn W, sweeps past at once.
        let locked = rule == Rule::Charges && full >= 30 && corner_blue * 5 >= corners * 3;
        if locked || index < 3 && ((full >= 45 && corner_blue * 5 >= corners * 4) || (full >= 35 && corner_blue * 10 >= corners * 9)) { full = full.max(60); }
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

const SPELL_FLOOR: u8 = 55;

#[derive(Clone, Copy, Default)]
struct Signal { clear: u8, last: u8, onset: Option<Onset>, held: u8 }

/// The unused presses of a key, newest first.
type Taps<'a> = [Option<&'a LeagueInput>; 5];

/// The time just before the casts in `started` that were pressed later but showed first.
fn before_later(started: &[Option<(f64, f64)>], pressed: f64, time: f64) -> f64 {
    started.iter().flatten().filter(|&&(press, cast)| press > pressed && cast <= time)
        .map(|&(_, cast)| cast - 1.0 / FPS as f64).fold(time, f64::min)
}

/// The newest press that is `age` old. One right before an icon changes didn't cause it.
fn tap_within<'a>(taps: Taps<'a>, now: f64, age: std::ops::RangeInclusive<f64>) -> Option<&'a LeagueInput> {
    taps.into_iter().flatten().find(|p| age.contains(&(now - p.t_s)))
}

/// The same for the oldest press. Tapping again while a spell takes effect changes nothing.
fn oldest_within<'a>(taps: Taps<'a>, now: f64, age: std::ops::RangeInclusive<f64>) -> Option<&'a LeagueInput> {
    taps.into_iter().rev().flatten().find(|p| age.contains(&(now - p.t_s)))
}

/// The press whose age is closest to the time a spell usually takes, the older one if two are.
/// A bad connection adds to it, so there's more room for that.
fn closest_to<'a>(taps: Taps<'a>, now: f64, usual: f64, longest: f64) -> Option<&'a LeagueInput> {
    let error = |p: &&LeagueInput| (now - p.t_s - usual).abs();
    taps.into_iter().rev().flatten().filter(|p| (usual - 0.05..=(usual + 0.1).min(longest)).contains(&(now - p.t_s)))
        .min_by(|a, b| error(a).total_cmp(&error(b)))
}

/// Longest wait for a rising score to settle.
const ONSET_FRAMES: u8 = 12;

/// Zed and LeBlanc, whose W and R can both be used again.
fn shadows(p: Profile) -> bool { matches!(p.0, [_, Rule::Storm, Rule::Standard, Rule::Storm]) }
/// Gangplank.
const BARRELS: [Rule; 4] = [Rule::Targeted, Rule::Standard, Rule::Charges, Rule::Standard];
/// Janna. Two quick taps fire her Q before its border can show.
const GALE: [Rule; 4] = [Rule::Storm, Rule::Targeted, Rule::Targeted, Rule::Standard];

/// Galio W dims Q, E, R and Flash.
const CHARGE_LOCKS: lock::Locks = lock::Locks { spells: &[0, 2, 3], needed: 1, summoners: false, maybe: &[], own: 80 };

/// A rising score that may turn out to be a cooldown.
#[derive(Clone, Copy)]
struct Onset { frames: u8, full: u8, best: u8, lowest: u8 }

impl Signal {
    fn edge(&mut self, slot: usize, score: u8) -> bool { self.edge_after(slot, score, 6) }
    fn edge_after(&mut self, slot: usize, score: u8, clear_frames: u8) -> bool {
        // Compression can hold a real cooldown at 60.
        let (floor, peak) = if slot < 4 { (SPELL_FLOOR, 58) } else { (36, 36) };
        let jump = score.saturating_sub(std::mem::replace(&mut self.last, score));
        let prior = self.onset.take();
        if score < 36 {
            self.clear = self.clear.saturating_add(1);
            // A summoner timer can flicker for one frame before settling.
            // Keep the preceding clear run until a second frame confirms it.
            if matches!(slot, 4 | 5) && prior.is_some() { self.clear = clear_frames; }
            return false;
        }
        let clear = std::mem::take(&mut self.clear) >= clear_frames;
        // The first cooldown frames can be half drawn or fade in over a pale
        // icon. A slow rise is a refill or an effect, not a cooldown.
        let sudden = jump >= 36;
        let Some(start) = prior.or_else(|| (clear && (score >= floor || sudden))
            .then_some(Onset { frames: 0, full: 0, best: 0, lowest: u8::MAX })) else { return false };
        let onset = Onset {
            frames: start.frames + 1,
            full: start.full + u8::from(score >= floor),
            best: start.best.max(score),
            lowest: if start.frames == 0 { u8::MAX } else { start.lowest.min(score) },
        };
        if (onset.full >= 2 && onset.best >= peak) || (onset.frames >= 6 && onset.lowest >= 42) {
            self.held = onset.frames - 1;
            return true;
        }
        if onset.frames < ONSET_FRAMES { self.onset = Some(onset); }
        false
    }
    /// True on the first frame of a possible cooldown.
    fn begins(&self) -> bool { self.onset.is_some_and(|o| o.frames == 1) }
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

// A form change replaces multiple icons at once. Compare color, not brightness,
// across two stable frames on either side, so a global dim cannot count as a swap.
#[derive(Default)]
struct Form {
    previous: [[i32; 2]; 4],
    changed: [bool; 4],
    stable: [bool; 4],
}

/// Ability icons whose color jumped on the previous frame, and those that then
/// stayed the same.
#[derive(Default)]
struct Swaps { started: usize, stable: usize }

impl Form {
    fn observe(&mut self, l: Layout, rgb: &[u8]) -> Swaps {
        let mut swaps = Swaps { started: self.changed.iter().filter(|&&c| c).count(), stable: 0 };
        for (i, &(dx, dy)) in CENTERS[..4].iter().enumerate() {
            let (mut r, mut g, mut b) = (0, 0, 0);
            l.scan_box(rgb, dx, dy, 7, |_, _, [red, green, blue]| {
                r += red;
                g += green;
                b += blue;
            });
            let sum = (r + g + b).max(1);
            let color = [255 * r / sum, 255 * b / sum];
            let [x, y] = self.previous[i];
            let delta = (color[0] - x).abs() + (color[1] - y).abs();
            swaps.stable += usize::from(self.changed[i] && delta < 12);
            // Heimerdinger W changes by 53.
            self.changed[i] = self.stable[i] && delta >= 48;
            self.stable[i] = delta < 12;
            self.previous[i] = color;
        }
        swaps
    }
}

#[derive(Default)]
struct Trackers {
    signals: [Signal; SLOTS],
    spells: [Spell; 4],
    lee: LeeStages,
    form: Form,
    /// Aatrox recast on the icon and the last frame its left border was gold.
    blade: Option<(LeagueAction, usize)>,
}

#[derive(Default)]
struct Spell {
    flash: flash::Flash,
    pending_arm: Option<LeagueInput>,
    charge: charge::AutoCharge,
    buffs: [[Signal; 6]; 3],
    windup: Signal,
    confirm: Signal,
    delayed: Option<LeagueInput>,
    /// When the key of the last delayed cast was pressed.
    pressed: f64,
}

impl Spell {
    fn confirm_delay(&mut self, i: usize, rule: Rule, time: f64, input: &mut Option<&LeagueInput>, onset: bool, confirmed: bool) -> Option<LeagueInput> {
        if self.delayed.as_ref().is_some_and(|p| time - p.t_s > rule.confirm_frames() as f64 / FPS as f64) {
            self.delayed = None;
        }
        if confirmed && rule != Rule::HealDelay {
            return self.delayed.take().filter(|p| matches!(rule, Rule::Delayed | Rule::ShieldDelay) || time - p.t_s >= 0.35);
        }
        if onset {
            let press = input.take().filter(|p| time - p.t_s <= rule.lookback(i));
            if self.delayed.is_none() {
                self.pressed = press.map_or(0.0, |p| p.t_s);
                self.delayed = press.map(|p| LeagueInput { t_s: time, ..p.clone() });
            }
        }
        if confirmed { self.delayed.take() } else { None }
    }

    fn supercharge(&mut self, i: usize, l: Layout, rgb: &[u8]) -> bool {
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
                appeared |= sig.edge(i, if purple * 5 >= area { 100 } else { 0 });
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
    missed_frames: usize,
    t: Trackers,
    recasts: [recast::Stage; 4],
    mark: mark::MarkDash<'a>,
    akshan: akshan::Akshan<'a>,
    weapons: weapons::Weapons<'a>,
    rearm: [rearm::Rearm<'a>; 4],
    channel: channel::Channel<'a>,
    charges: [charges::Charges<'a>; 4],
    drops: [drop::Drop; 4],
    blinks: [blink::Blink; 4],
    tints: [tint::Tint<'a>; 4],
    possess: possess::Possess<'a>,
    attach: attach::Attach<'a>,
    chain: chain::Chain,
    /// A Q of Yuumi's that R may have locked instead.
    unsure: Option<(&'a LeagueInput, f64)>,
    ferocity: ferocity::Ferocity<'a>,
    rappel: rappel::Rappel<'a>,
    lock: lock::Lock,
    burst: [bool; 4],
    /// When Vel'Koz Q last left, before any Flash moved it.
    launched: f64,
    /// When each ability was last pressed while ready, once that press can show.
    tapped: [f64; 4],
    /// Whether a summoner spell had a red or yellow icon.
    warm: [bool; 2],
    /// The last frame each `Pull` icon was white.
    white: [usize; 4],
    veil: veil::Veil<'a>,
    cards: cards::Cards<'a>,
    finale: finale::Finale<'a>,
    swapback: swapback::Swapback<'a>,
    /// When a burst last showed that something reset the spell.
    reset: [Option<f64>; 4],
    /// A gold border, the press that opened it and when it was last seen to open.
    gold: [(Signal, Option<&'a LeagueInput>); 4],
    gold_seen: [Option<f64>; 4],
    /// The frame R last started to cool down.
    form_changed: Option<usize>,
    /// The first blue frame of each ability's last possible cooldown.
    began: [usize; 4],
    curtain: curtain::Curtain<'a>,
    toggles: [toggle::Toggle<'a>; 4],
    last_release_edge: [Option<usize>; 4],
    flash_input: [Option<&'a LeagueInput>; 4],
    /// The newest press when a possible cooldown first showed.
    onset_input: [Option<&'a LeagueInput>; SLOTS],
    latest: [Option<&'a LeagueInput>; SLOTS],
    /// Unused presses before `latest`, newest first.
    older: [[Option<&'a LeagueInput>; 4]; SLOTS],
    /// The newest press of each stance that was already checked.
    stance_taps: [Option<f64>; 4],
    /// When the last cooldown of each icon ended, and for how many frames it has been blue.
    ready_since: [f64; 4],
    blue: [u8; 4],
    /// The frame on which the last counted cast of a slot showed.
    counted: [usize; 4],
    used: [bool; SLOTS],
    /// Press and cast times of the last cast in each slot, including those outside the block.
    started: [Option<(f64, f64)>; 6],
    result: Analysis,
}

impl<'a> Detector<'a> {
    pub fn new(block: u32, inputs: &'a [LeagueInput], profile: Profile) -> Self {
        let mut used = [false; SLOTS];
        for i in inputs { if let Some(s) = slot(i.action) { used[s] = true; } }
        Self {
            profile, inputs, start: f64::from(block) * f64::from(BLOCK), frame: 0, layout: None, missed_frames: 0,
            t: Trackers::default(), recasts: Default::default(), mark: Default::default(), akshan: Default::default(), weapons: Default::default(), rearm: Default::default(), channel: Default::default(), charges: Default::default(), drops: Default::default(), blinks: Default::default(), tints: Default::default(), possess: Default::default(), attach: Default::default(), chain: Default::default(), unsure: None, ferocity: Default::default(), rappel: Default::default(), lock: Default::default(), burst: [false; 4], launched: f64::NEG_INFINITY, tapped: [f64::NEG_INFINITY; 4], warm: [false; 2], white: [0; 4], veil: Default::default(), cards: Default::default(), finale: Default::default(), swapback: Default::default(), reset: [None; 4], gold: Default::default(), gold_seen: [None; 4], form_changed: None, began: [0; 4], curtain: Default::default(), toggles: Default::default(), last_release_edge: [None; 4],
            flash_input: [None; 4], onset_input: [None; SLOTS], latest: [None; SLOTS], older: [[None; 4]; SLOTS], stance_taps: [None; 4], ready_since: [f64::NEG_INFINITY; 4], blue: [0; 4], counted: [usize::MAX; 4], used, started: [None; 6], result: Analysis::default(),
        }
    }

    pub fn observe(&mut self, rgb: &[u8]) {
        let layout = if let Some(held) = self.curtain.layout() {
            let now = self.profile.seek(self.start) + self.frame as f64 / FPS as f64;
            self.curtain.check(Layout::find(rgb, None).is_some(), now);
            Some(held)
        } else if self.frame.is_multiple_of(15) || self.layout.is_none() || self.missed_frames > 0 {
            let found = if self.profile.0.contains(&Rule::WeaponSwap) { Layout::find_weapons(rgb) }
                else { Layout::find(rgb, self.layout.filter(|_| self.t.spells.iter().any(|s| s.delayed.is_some()))) };
            // Effects can hide the top rail mid-cast. Recheck every frame during
            // a short gap and never establish a new layout from dividers alone.
            self.missed_frames = if found.is_some() { 0 } else { self.missed_frames + 1 };
            // Gold borders, such as those of Zed W and R, can hide the dividers for longer.
            found.or_else(|| self.layout.filter(|l| l.rail(rgb).1 >= 38 || self.missed_frames <= 2 * FPS && l.still_visible(rgb)))
        } else { self.layout };
        let mut scores = [0; SLOTS];
        // A lock shows on the other icons.
        let compared = if [Rule::Rappel, Rule::AutoCharge2, Rule::Toggle].iter().any(|r| self.profile.0.contains(r)) { 6 } else { 0 };
        if let Some(g) = layout {
            for (i, score) in scores.iter_mut().enumerate() {
                let rule = self.profile.rule(i);
                if (self.used[i] || i < compared) && rule != Rule::FadeDelay { *score = g.activation(rgb, i, rule); }
                // The video can keep the wrong colors for a second. Flash and Ignite have
                // warm icons, so a clear turn to blue is a cooldown too.
                if self.used[i] && matches!(i, 4 | 5) {
                    let ([r, green, b], white, area) = g.icon_color(rgb, i);
                    let warm = &mut self.warm[i - 4];
                    *warm |= b + 30 <= r;
                    if *warm && *score < 36 && b >= r + 40 && b >= green + 8 && white * 5 < area { *score = 100; }
                }
            }
        }
        self.step(self.frame, layout, scores, rgb);
        self.frame += 1;
    }

    fn step(&mut self, frame: usize, layout: Option<Layout>, scores: [u8; SLOTS], rgb: &[u8]) {
        if self.layout != layout { self.t = Trackers::default(); self.layout = layout; }
        let Some(l) = layout else { return };
        self.result.calibrated = true;
        let seek = self.profile.seek(self.start);
        let (time, frame_time) = (seek + frame.saturating_sub(1) as f64 / FPS as f64, seek + frame as f64 / FPS as f64);
        let mut stages = [None; 4];
        self.collect_inputs(time);
        if self.profile.0.contains(&Rule::LeeRecast) {
            self.t.lee.sample_energy(l, rgb, &mut self.result.casts);
        }
        for (i, stage) in stages.iter_mut().enumerate() {
            if !self.used[i] { continue; }
            let rule = self.profile.rule(i);
            if rule.tracks_flash() {
                let flash = &mut self.t.spells[i].flash;
                flash.observe(frame, scores[i], || l.shared_flash(rgb, i));
                if flash.paused == Some(frame) {
                    // A flash can end ready. Only consume the press on confirmation.
                    // A cooldown that just began has its press already, or none.
                    self.flash_input[i] = if self.t.signals[i].onset.is_some() { self.onset_input[i] } else { self.latest[i] };
                }
                if rule == Rule::DarkinBlade && scores[i] < 36 && flash.paused.is_none() {
                    self.t.blade = l.blade_stage(rgb, frame, self.t.blade);
                }
            } else if rule == Rule::LeeRecast {
                *stage = self.t.lee.observe(i, frame, l, rgb, scores[i]).map(|a| (a, self.latest[i].take()));
            } else if let Some(window) = rule.recast() {
                let cue = window.sample(l, rgb, i, scores[i], &mut self.t.spells[i], &mut self.t.signals[i]);
                if window.triggered(&mut self.recasts[i], frame, cue, self.latest[i].map(|p| time - p.t_s)) {
                    *stage = Some(((SPELLS[i], false), self.latest[i].take()));
                }
            }
        }
        self.collect_inputs(frame_time);
        let swaps = if self.profile.0.iter().any(|r| matches!(r, Rule::Transformation | Rule::Toggle)) { self.t.form.observe(l, rgb) } else { Swaps::default() };
        let weapon = if l.weapons { self.weapons.observe(l, rgb, frame_time) } else { None };
        // Q's new icon can look like Onslaught, so match W before looking at it.
        let swap = weapon.and_then(|at| Some((tap_within(self.taps(1), at, 0.03..=self.weapons.swap_wait(at))?, at)));
        if self.weapons.hides_cooldown() { self.t.signals[0] = Signal::default(); }
        let channels = if self.profile.0.iter().any(|r| r.dims()) {
            self.channel.observe(l, rgb, &scores, self.profile.0, frame_time, std::array::from_fn(|i| self.taps(i)))
        } else { [None; 4] };
        if self.profile.0.contains(&Rule::Ferocity) {
            let change = self.ferocity.observe(l, rgb, &scores, frame_time, std::array::from_fn(|i| self.taps(i)));
            // Presses that already counted are gone from the taps by now.
            // A spell that was already cooling down can't use a tap from before the change.
            if let Some((at, cooling)) = self.ferocity.stale.take() {
                for i in (0..3).filter(|&i| cooling[i]) {
                    self.latest[i].take_if(|p| p.t_s <= at);
                    for older in &mut self.older[i] { older.take_if(|p| p.t_s <= at); }
                }
            }
            let newest = change.and_then(|(at, presses)| {
                let unused = (0..3).filter_map(|i| Some((i, presses[i].filter(|p| self.taps(i).contains(&Some(*p)))?)));
                unused.max_by(|a, b| a.1.t_s.total_cmp(&b.1.t_s)).map(|(i, press)| (i, press, at))
            });
            if let Some((i, press, at)) = newest {
                self.claim(i, press);
                self.onset_input[i] = None;
                self.channel.forget(i);
                let t_s = before_later(&self.started[4..], press.t_s, at);
                self.started[i] = Some((press.t_s, t_s));
                self.result.casts.push(LeagueInput { t_s, ..press.clone() });
            }
        }
        let stances = self.profile.0 == [Rule::Storm; 4];
        // A tap while its spell was cooling down did nothing.
        for i in (0..4).filter(|_| stances) {
            let newest = self.latest[i].map(|p| p.t_s);
            if newest.is_none() || self.stance_taps[i] == newest { continue; }
            self.stance_taps[i] = newest;
            if scores[i] >= 36 { self.latest[i] = None; }
        }
        for i in (0..4).filter(|_| stances) {
            if let Some(p) = tap_within(self.taps(i), frame_time, 0.06..=f64::INFINITY) { self.tapped[i] = p.t_s; }
        }
        for (i, score) in scores.into_iter().enumerate() {
            if !self.used[i] { continue; }
            let rule = self.profile.rule(i);
            if i < 4 {
                // Some first casts show a frame or two of blue.
                if score < 36 && self.blue[i] >= 6 { self.ready_since[i] = frame_time; }
                self.blue[i] = if score >= 36 { self.blue[i].saturating_add(1) } else { 0 };
            }
            if i != 3 && self.curtain.faded() { continue; }
            if i == 3 && self.curtain.layout().is_some() {
                if let Some((press, at)) = self.curtain.shot(l, rgb, frame_time, self.profile.rule(0) == Rule::Release3, self.taps(3)) {
                    self.claim(3, press);
                    self.result.casts.push(LeagueInput { t_s: at, ..press.clone() });
                }
                continue;
            }
            if rule == Rule::Empowered {
                if let Some(cast) = self.t.spells[i].pending_arm.take() {
                    if score >= 55 { self.result.casts.push(cast); }
                }
            }
            if rule == Rule::Finale {
                let ended = self.t.signals[i].edge(i, score)
                    .then(|| frame_time - f64::from(self.t.signals[i].held) / FPS as f64);
                if let Some(press) = self.finale.observe(frame_time, score >= 36, ended, self.latest[i]) {
                    // It locks Q about 0.1s after the press.
                    self.result.casts.push(LeagueInput { t_s: press.t_s + 0.1, ..press.clone() });
                }
                continue;
            }
            let score = if rule == Rule::Attach {
                let (taps, left) = (self.taps(i), self.attach.left);
                if let Some((press, at)) = self.attach.observe(l, rgb, i, score, frame_time, taps) {
                    self.claim(i, press);
                    // If a cooldown cut the jump short, it isn't another cast.
                    self.t.signals[i] = Signal::default();
                    self.onset_input[i] = None;
                    self.result.casts.push(LeagueInput { t_s: at, ..press.clone() });
                    continue;
                }
                self.attach.hold(left, score)
            } else { score };
            if rule == Rule::AutoCharge2 {
                let cooldown = self.t.signals[i].edge(i, score);
                // K'Sante R is scored by its gold border. The lock needs its cooldown too.
                let ready: [u8; SLOTS] = std::array::from_fn(|n| if self.profile.rule(n) == Rule::Duration { scores[n].max(l.activation(rgb, n, Rule::Standard)) } else { scores[n] });
                let locked = self.lock.observe(l, rgb, &ready, i, &CHARGE_LOCKS);
                let cast = self.t.spells[i].charge.observe(time, locked, cooldown, self.lock.blind, &mut self.latest[i]);
                self.result.casts.extend(cast);
                continue;
            }
            if rule == Rule::DarkActivation {
                // Ahri W starts its cooldown when the flames hit or expire, and R
                // after its last dash or timeout. Neither says when it was cast.
                let dark = l.dark_percent(rgb, i) >= 40;
                let spell = &mut self.t.spells[i];
                if spell.windup.edge_after(i, if dark { 100 } else { 0 }, 2) {
                    let press = self.latest[i].filter(|p| time - p.t_s <= rule.lookback(i));
                    spell.pressed = press.map_or(0.0, |p| p.t_s);
                    spell.delayed = press.map(|p| LeagueInput { t_s: time, ..p.clone() });
                }
                // Crowd control darkens icons too, without the border.
                let active = spell.delayed.is_some() && l.gold_sides(rgb, i).into_iter().any(|n| n >= 3);
                let pressed = spell.pressed;
                if let Some(mut c) = spell.delayed.take_if(|c| active || time - c.t_s > rule.confirm_frames() as f64 / FPS as f64) {
                    if active {
                        c.t_s = before_later(&self.started[4..], pressed, c.t_s);
                        self.latest[i] = None;
                        self.result.casts.push(c);
                    }
                }
                continue;
            }
            // Gwen W locks for half a second under a pale blue that is easy to miss,
            // but its gold border shows at once. The second cast darkens the icon.
            // Janna Q has only the border until its second cast or its end.
            let mut bordered = None;
            if matches!(rule, Rule::Mist | Rule::Storm | Rule::Cards) {
                let gold = l.gold_shown(rgb, i) && l.dark_percent(rgb, i) < 40;
                let signal = &mut self.gold[i].0;
                let opened = signal.edge(0, if gold { 100 } else { 0 });
                if signal.begins() {
                    // A second tap can already be in when the border shows.
                    let taps = self.taps(i);
                    // Syndra W and LeBlanc's W and R show it 0.1–0.2s after the press, so an older one
                    // failed. Twisted Fate W takes up to 0.3s.
                    let quick = match (rule, i) {
                        (Rule::Storm, 1) => 0.25,
                        (Rule::Storm, 3) if shadows(self.profile) => 0.25,
                        (Rule::Cards, 1) => 0.35,
                        _ => 0.0,
                    };
                    // A tap from its last cooldown failed.
                    let ready = (frame_time - self.ready_since[i] + 0.05).min(rule.lookback(i));
                    self.gold[i].1 = oldest_within(taps, frame_time, 0.06..=ready.min(quick))
                        .or(oldest_within(taps, frame_time, 0.03..=ready));
                }
                if opened {
                    self.gold_seen[i] = Some(time);
                    let taps = self.taps(i);
                    bordered = self.gold[i].1.take().filter(|p| taps.contains(&Some(p))).map(|p| (p, time));
                    if bordered.is_some() { self.onset_input[i] = None; }
                }
            }
            if rule == Rule::Reset && l.burst(rgb, i) && !std::mem::replace(&mut self.burst[i], true) { self.reset[i] = Some(frame_time); }
            else if rule == Rule::Reset { self.burst[i] = l.burst(rgb, i); }
            // A cooldown comes through slowly while the burst fades.
            let fading = rule == Rule::Reset && score < SPELL_FLOOR && self.reset[i].is_some_and(|at| frame_time - at <= RESET as f64 / FPS as f64);
            // So does the one after Skarner's second Q, over its pale art.
            let armed = rule == Rule::Storm && score < 40 && self.t.signals[i].onset.is_none() && self.gold_seen[i].is_some_and(|at| frame_time - at <= 6.0);
            let score = if fading || armed { 0 } else { score };
            let mark = if rule == Rule::Burst {
                let burst = l.burst(rgb, i);
                if !burst || std::mem::replace(&mut self.burst[i], burst) { self.burst[i] = burst; continue; }
                let Some(press) = tap_within(self.taps(i), frame_time, 0.03..=rule.lookback(i)) else { continue };
                Some((press, frame_time))
            } else if rule == Rule::Chain {
                let taps = self.taps(i);
                let cast = self.chain.observe(l, rgb, i, frame_time, taps).map(|p| (p, frame_time));
                if self.chain.counted() && cast.is_none() { self.t.signals[i] = Signal::default(); continue; }
                cast
            } else if rule == Rule::Toggle {
                // Switching Heimerdinger R on can skip the dim icon, but it changes the others.
                let taps = self.taps(i);
                let toggle = &mut self.toggles[i];
                let dimmed = toggle.observe(l, rgb, &scores, i, frame_time, taps);
                let swapped = || tap_within(taps, time, 0.02..=0.35).map(|p| (p, time));
                let Some(cast) = dimmed.or_else(|| if swaps.stable > 0 && swaps.started > 1 { swapped() } else { None }) else { continue };
                toggle.press = None;
                Some(cast)
            } else if rule == Rule::MarkDash {
                let Some(cast) = self.mark.observe(l, rgb, i, score, frame_time, &mut self.latest[i]) else { continue };
                Some(cast)
            } else if matches!(rule, Rule::Boomerang | Rule::Camouflage | Rule::Swing) {
                let Some(cast) = self.akshan.observe(l, rgb, i, score, frame_time, self.latest[i]) else { continue };
                Some(cast)
            } else if rule == Rule::Veil {
                let Some(cast) = self.veil.observe(l, rgb, (i, score), frame_time, veil::Color::Blue, self.taps(i)) else { continue };
                Some(cast)
            } else if rule == Rule::Hue {
                self.veil.observe(l, rgb, (i, score), frame_time, veil::Color::Red, self.taps(i))
            } else if rule == Rule::WeaponSwap {
                // The orb also changes by itself when a weapon runs out.
                let Some(cast) = swap else { continue };
                Some(cast)
            } else if rule == Rule::WeaponShot {
                let ran_out = weapon.filter(|_| swap.is_none());
                let attack = self.weapons.onslaught(l, rgb, score, frame_time, self.taps(i));
                attack.or_else(|| self.weapons.last_shot(ran_out))
            } else if rule.dims() {
                if self.channel.active(i) { self.t.signals[i] = Signal::default(); }
                // A press that Gwen W's border counted isn't the channel's too.
                if bordered.is_some() { self.channel.forget(i); }
                let raised = if rule == Rule::Burial { self.veil.observe(l, rgb, (i, score), frame_time, veil::Color::Green, self.taps(i)) } else { None };
                if raised.is_some() { self.channel.forget(i); }
                let mut cast = channels[i];
                if i == 0 && self.profile.rule(3) == Rule::Finale {
                    // Yuumi's R also darkens Q, for 3.5s. Only a Q that was cast turns blue, within 2s.
                    if score >= 36 { cast = self.unsure.take().filter(|&(_, at)| frame_time - at < 2.5); }
                    else if let Some((press, at)) = cast {
                        let locked = scores[3] < 36 && self.taps(3).into_iter().flatten().any(|r| r.t_s < press.t_s && at - r.t_s < 0.2);
                        if locked { self.unsure = cast.take(); }
                    }
                    // It's ready again, so R only locked it.
                    else if !self.channel.active(i) { self.unsure = None; }
                }
                cast.or(bordered).or(raised)
            } else if rule == Rule::Storm {
                // Their W brings them back.
                let shadow = i == 1 && shadows(self.profile);
                bordered.or(if shadow { self.swapback.observe(l, rgb, &scores, i, frame_time, self.taps(i)) } else { None })
            } else if rule == Rule::Cards {
                bordered.or(self.cards.observe(l, rgb, i, score, frame_time, self.taps(i)))
            } else if rule == Rule::Rappel {
                self.rappel.rides_wall = i == 3 && self.profile.rule(0) != Rule::AutoCharge2;
                self.rappel.observe(l, rgb, &scores, i, frame_time, self.taps(i))
            } else if rule == Rule::Tint {
                let taps = self.taps(i);
                let active = self.tints[i].active();
                let cast = self.tints[i].observe(l, rgb, i, score, frame_time, taps);
                if self.tints[i].active() { self.t.signals[i] = Signal::default(); }
                // Kha'Zix can use R again as soon as its blue lock is over.
                else if active && i == 3 { self.t.signals[i].clear = 6; }
                cast
            } else if rule == Rule::Possess {
                let taps = self.taps(i);
                let cast = self.possess.observe(l, rgb, i, score, frame_time, taps);
                if self.possess.active() { self.t.signals[i] = Signal::default(); }
                cast
            } else if rule == Rule::Blink {
                let taps = self.taps(i);
                let cast = self.blinks[i].observe(l, rgb, i, score, frame_time, taps).map(|p| (p, frame_time));
                if self.blinks[i].undecided() { continue; }
                cast
            } else if matches!(rule, Rule::Drop | Rule::Descent) {
                let taps = self.taps(i);
                let cast = self.drops[i].observe(l, rgb, (i, score), frame_time, rule == Rule::Descent, taps)
                    .map(|press| self.profile.usual(i).filter(|_| i == 3).and_then(|usual| closest_to(taps, frame_time, usual, rule.lookback(i))).unwrap_or(press));
                // A shared flash only covers the icon.
                if self.drops[i].covered() { continue; }
                if cast.is_some() {
                    self.began[i] = frame;
                    // The other form's icon can be darker.
                    if i < 3 && self.form_changed.is_some_and(|at| at.abs_diff(frame) <= 1) { continue; }
                }
                cast.map(|p| (p, frame_time))
            } else if rule == Rule::Charges {
                self.charges[i].always_locks = self.profile.0 == BARRELS;
                self.charges[i].observe(l, rgb, i, score, frame_time, self.taps(i))
            } else if rule.rearms() {
                let cast = self.rearm[i].observe(l, rgb, i, score, frame_time, tap_within(self.taps(i), frame_time, 0.03..=rule.lookback(i)));
                if let Some((press, _)) = cast {
                    self.claim(i, press);
                    // A second cast's cooldown can start on this very frame.
                    self.t.signals[i].edge(i, score);
                    if self.t.signals[i].begins() { self.onset_input[i] = self.latest[i]; }
                }
                cast
            } else { None };
            if let (Some((press, _)), Rule::WeaponSwap | Rule::WeaponShot | Rule::Charges | Rule::Drop | Rule::Descent | Rule::Blink | Rule::Tint | Rule::Possess | Rule::Channel | Rule::Burial | Rule::Mist | Rule::Spent | Rule::Rappel | Rule::Burst | Rule::Chain | Rule::Toggle | Rule::Veil | Rule::Hue | Rule::Storm | Rule::Cards) = (mark, rule) { self.claim(i, press); }
            if mark.is_some() && (matches!(rule, Rule::Charges | Rule::Drop | Rule::Descent) || rule == Rule::Cards && score >= 36) {
                // The lock is blue too. A tap during it isn't another cast. Zac Q can still be fading in.
                self.t.signals[i] = Signal::default();
                self.onset_input[i] = None;
            }
            // The pale icon turns into the full cooldown of the same cast.
            if rule == Rule::Descent && self.drops[i].settling() { self.t.signals[i] = Signal::default(); }
            if mark.is_none() && !matches!(rule, Rule::Attach | Rule::Rearm | Rule::SlowRearm | Rule::WeaponShot | Rule::Channel | Rule::Burial | Rule::Mist | Rule::Spent | Rule::Hue | Rule::Storm | Rule::Cards | Rule::Charges | Rule::Drop | Rule::Descent | Rule::Blink | Rule::Tint | Rule::Possess | Rule::Reset | Rule::Rappel) && rule.confirm_frames() > 0 {
                let first_cast = oldest_within(self.taps(i), time, 0.3..=0.5);
                let spell = &mut self.t.spells[i];
                let (onset, confirmed) = match rule {
                    Rule::HealDelay => {
                        let (level, healed) = l.quill(rgb, i, score);
                        (spell.windup.edge(i, level), spell.confirm.edge(i, if healed { 100 } else { 0 }))
                    }
                    Rule::BuffDelay => (spell.supercharge(i, l, rgb), spell.confirm.edge(i, score)),
                    _ => {
                        let dark = l.dark_percent(rgb, i);
                        let dim = if rule == Rule::ShieldDelay { dark >= 75 } else { (48..80).contains(&dark) };
                        let done = if rule == Rule::FadeDelay { if dark >= 85 { 100 } else { 0 } } else { score };
                        (spell.windup.edge(i, if dim { 100 } else { 0 }), spell.confirm.edge(i, done))
                    }
                };
                // Rakan Q takes 0.35–0.45s, so a newer tap did nothing.
                if let Some(press) = first_cast.filter(|_| rule == Rule::HealDelay && onset) { self.latest[i] = Some(press); }
                let cast = spell.confirm_delay(i, rule, time, &mut self.latest[i], onset, confirmed);
                let start = spell.pressed;
                self.result.casts.extend(cast.map(|mut cast| {
                    if rule.starts_on_press(cast.t_s - start, None) {
                        cast.t_s = before_later(&self.started[4..], start, cast.t_s);
                    }
                    cast
                }));
                continue;
            }
            let resuming = mark.is_none() && i < 4 && self.t.spells[i].flash.paused.is_some();
            let time = if resuming {
                let Some(at) = self.t.spells[i].flash.confirmation_frame(frame) else { continue };
                seek + at.saturating_sub(1) as f64 / FPS as f64
            } else { mark.map_or(time, |(_, at)| at) };
            let (mut faded, mut opener) = (0, None);
            let (input, action, pending) = if let Some((inp, _)) = mark {
                (inp, inp.action, false)
            } else if rule == Rule::LeeRecast || rule.recast().is_some() {
                let Some(((a, p), prior)) = stages[i] else { continue };
                let Some(inp) = prior.or_else(|| self.latest[i].take()) else { continue };
                (inp, a, p)
            } else {
                // A spell that waited can finish its lock within a frame or two. The
                // flash of the finished cooldown then follows the blue at once. So does the
                // flash of the time that Pantheon gets back for a quick Q.
                let finished = score < 36 && self.t.signals[i].onset.is_some_and(|o| o.best >= 45) && {
                    let (_, white, area) = l.icon_color(rgb, i);
                    white * 20 >= area * 9
                };
                let shown = self.t.signals[i].onset.map_or(0, |o| o.frames);
                // Swain E and Thresh Q can be used again as soon as the flash of a hit shows.
                if rule == Rule::Pull && score < 36 {
                    let (_, white, area) = l.icon_color(rgb, i);
                    if white * 20 >= area * 9 { self.white[i] = frame; }
                }
                let clear = if rule == Rule::Pull && self.white[i] > 0 && frame - self.white[i] <= 12 { 1 } else { 6 };
                let settled = self.t.signals[i].edge_after(i, score, clear);
                if finished { self.t.signals[i].held = shown; }
                let activated = if rule == Rule::Transformation { swaps.stable >= 2 } else { settled || finished };
                if self.t.signals[i].begins() {
                    // One between the last blue frame and the first ready one can count.
                    let ready = (frame_time - self.ready_since[i.min(3)] + 1.0 / FPS as f64).min(rule.lookback(i));
                    // A press can wait for the end of the last cooldown.
                    let waited = (ready + 0.3).min(rule.lookback(i));
                    // A press as old as the spell usually takes beats mashing and failed ones.
                    let latency = self.latency(frame_time);
                    let usual = self.profile.usual(i).map(|usual| usual + latency.unwrap_or(0.0));
                    // Without a target, nothing but the first one that fits can have started it.
                    let late = if latency.is_some() || rule == Rule::Buffered { 0.1 } else { 0.2 };
                    let first = usual.and_then(|usual| oldest_within(self.taps(i), frame_time, usual - 0.05..=(usual + late).min(ready)));
                    // Anivia Q also ends by itself. A press just before that was too late.
                    self.onset_input[i] = if rule.rearms() { tap_within(self.taps(i), frame_time, 0.05..=0.5) }
                        // The first blue frames were held back.
                        else if rule == Rule::Blink { tap_within(self.taps(i), frame_time - f64::from(blink::LEAD_IN) / FPS as f64, 0.0..=1.0) }
                        else if rule == Rule::Rappel && i == 2 && self.rappel.lands(frame_time) || rule == Rule::Cards && self.cards.locked { None }
                        // Tapping again during a long cast or behind a burst changes nothing.
                        else if matches!(rule, Rule::SlowDuration | Rule::UntargetedWindup) {
                            first.or(oldest_within(self.taps(i), frame_time, 0.06..=ready))
                                .or(oldest_within(self.taps(i), frame_time, 0.06..=waited)).or(self.latest[i])
                        }
                        // These need a target, so an older tap can have failed out of range. They take 0.5s
                        // or more, or a bit less if Flash cuts them short, so a newer one did nothing.
                        else if matches!(rule, Rule::Windup | Rule::Devour) {
                            usual.and_then(|usual| closest_to(self.taps(i), frame_time, usual, ready))
                                .or(tap_within(self.taps(i), frame_time, 0.45..=ready.min(rules::WINDUP)))
                                .or(oldest_within(self.taps(i), frame_time, 0.06..=ready.min(rules::WINDUP)))
                                .or(oldest_within(self.taps(i), frame_time, 0.06..=waited.min(rules::WINDUP))).or(self.latest[i])
                        }
                        // A border that ends by itself can follow a tap that came too late. Nocturne's
                        // second R shows at once.
                        else if rule == Rule::Storm && self.gold_seen[i.min(3)].is_some_and(|at| time - at <= 6.0) {
                            tap_within(self.taps(i), frame_time, 0.05..=if i == 3 { 0.3 } else { rule.lookback(i) })
                        }
                        else if let (Rule::Reset, Some(at)) = (rule, self.reset[i.min(3)]) { oldest_within(self.taps(i), time, 0.0..=time - at + 0.1).filter(|_| time - at <= RESET as f64 / FPS as f64).or(self.latest[i]) }
                        else if rule == Rule::Buffered { first.or(self.latest[i]) }
                        else { self.latest[i] };
                }
                // Each of Udyr's stances locks the others, so only the newest press can be a cast.
                if stances && i < 4 && self.t.signals[i].begins() {
                    let newest = self.tapped.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    self.onset_input[i] = tap_within(self.taps(i), frame_time, 0.04..=rule.lookback(i)).filter(|p| p.t_s >= newest);
                }
                if i < 4 && self.t.signals[i].begins() { self.began[i] = frame; }
                if !activated { continue; }
                // Another stance that just opened locked this one.
                if stances && i < 4 && (0..4).any(|n| n != i && scores[n] < 36 && l.gold_shown(rgb, n)) { continue; }
                if rule == Rule::Curtain { self.curtain.start(l, time); }
                // The other form can already be cooling down when its icons appear.
                if i < 3 && self.form_changed.is_some_and(|at| at.abs_diff(self.began[i]) <= 1) { continue; }
                // Rek'Sai's W changes Q and E as it starts to cool down.
                if matches!(i, 0 | 2) && self.profile.rule(1) == Rule::Burrow && self.onset_input[i].is_some_and(|p| self.surfaced(i, p.t_s)) { continue; }
                if rule == Rule::Palette {
                    // Hwei's first key opens a list of three spells and the second casts
                    // one of them. Only the first key's icon cools down.
                    let at = time - f64::from(self.t.signals[i].held.saturating_sub(1)) / FPS as f64;
                    // The key right after it picks the spell, and one after that opens the next
                    // list. R closes a list.
                    let closed = self.taps(3);
                    let mut taps: Vec<_> = (0..3).flat_map(|n| self.taps(n)).flatten().collect();
                    taps.sort_by(|a, b| a.t_s.total_cmp(&b.t_s));
                    let ready = (at - self.ready_since[i] + 0.05).min(rule.lookback(i));
                    // The spells show 0.05–0.4s after the second key.
                    let pair = [0.45, 0.75].into_iter().find_map(|longest| self.taps(i).into_iter().rev().flatten().filter(|p| at - p.t_s <= ready).find_map(|first| {
                        let second = *taps.iter().find(|p| p.t_s > first.t_s)?;
                        let open = !closed.iter().flatten().any(|r| (first.t_s..second.t_s).contains(&r.t_s));
                        (open && (0.03..=longest).contains(&(at - second.t_s))).then_some((first, second))
                    }));
                    let Some((first, second)) = pair else { continue };
                    // Keep them before a Flash pressed during the cast time.
                    let at = self.started[4..].iter().flatten().filter(|&&(pressed, cast)| pressed > second.t_s && cast <= at)
                        .map(|&(_, cast)| cast - 1.0 / FPS as f64).fold(at, f64::min);
                    for (n, press) in [(1, first), (0, second)] {
                        self.claim(slot(press.action).expect("ability"), press);
                        let t_s = at - f64::from(n) / FPS as f64;
                        self.result.casts.push(LeagueInput { t_s, ..press.clone() });
                    }
                    continue;
                }
                let (taps, shown) = (self.taps(i), i < 4 && self.gold_seen[i].is_some_and(|at| time - at <= 6.0));
                let first_tap = |second: Option<&LeagueInput>| second.filter(|_| i == 0 && !shown && self.profile.0 == GALE)
                    .and_then(|second| taps.into_iter().flatten().find(|p| p.t_s < second.t_s && time - p.t_s <= 0.6));
                // A steady cooldown settles the press. A flash after it isn't another cast.
                let slow = self.rearm.get_mut(i).and_then(|rearm| rearm.cast.take());
                let candidate = if resuming {
                    let frozen = self.flash_input[i].take();
                    opener = first_tap(frozen);
                    if self.latest[i] == frozen { self.latest[i] = None; }
                    frozen
                } else if rule == Rule::Transformation { self.latest[i].take() } else {
                    // A tap after the cooldown appeared didn't cause it.
                    let first = self.onset_input[i].take()
                        .or(slow.filter(|(p, at)| at - p.t_s >= 0.05).map(|(press, _)| press));
                    opener = first_tap(first);
                    if let Some(press) = first { self.claim(i, press); }
                    // Taps during confirmation did nothing, so they can't count when the same
                    // timer returns. Other rules can have a second cast by then.
                    if matches!(rule, Rule::Standard | Rule::Targeted | Rule::Chain | Rule::Attach | Rule::Burrow | Rule::Windup | Rule::Devour | Rule::UntargetedWindup) { (self.latest[i], self.older[i]) = (None, [None; 4]); }
                    first
                };
                // Varus Q can flash twice, 20–33 frames apart at 60 fps.
                // Remember even unmatched edges during pre-roll so a late tap
                // cannot claim the second flash when seeking into the next block.
                if rule.release_limit().is_some() && self.last_release_edge[i]
                    .replace(frame).is_some_and(|prev| frame - prev <= FPS * 3 / 5)
                {
                    continue;
                }
                let Some(inp) = candidate else { continue };
                if !resuming && rule != Rule::Transformation { faded = self.t.signals[i].held.saturating_sub(1); }
                (inp, inp.action, false)
            };
            if rule == Rule::Blink && mark.is_none() { faded += blink::LEAD_IN; }
            let time = time - f64::from(faded) / FPS as f64;
            // Ryze Q shows 0.08s after a press, unless the burst of its reset is in the way.
            let time = self.reset[i.min(3)].filter(|&at| rule == Rule::Reset && time - at <= RESET as f64 / FPS as f64)
                .map_or(time, |at| (input.t_s.max(at) + 0.08).min(time));
            if time - input.t_s > self.profile.lookback(Some(input.action)) { continue; }
            // Leaving an ally shows at once. Only the way to one can take longer.
            if rule == Rule::Attach && time - input.t_s > 0.7 { continue; }
            // Viktor's storm only cools down when it ends. Moving it isn't a cast.
            if rule == Rule::Blink && self.profile.rule(2) == Rule::Aim && mark.is_none() { continue; }
            // Vel'Koz Q splits right after the press. An older tap came during its short lock.
            // The bolt splits by itself 0.83s after the launch.
            if let (Rule::Blink, 0, Some((_, at))) = (rule, i, mark) { self.launched = at; }
            let launched = time - self.launched;
            let locked = time - input.t_s > 0.3 || time - input.t_s > launched - 0.09;
            if rule == Rule::Blink && i == 0 && mark.is_none() && (locked || launched >= 0.83) { continue; }
            // Cooldown starts after the cast time, but Flash is instant. Put E-Flash
            // just before the Flash so it doesn't read as Flash-E. Other spells can
            // also be used during a long cast time, such as W during Darius Q.
            // Lux's second E waits for the orb to land.
            let landed = rule == Rule::Blink && mark.is_none() && time - input.t_s > 0.2;
            let time = if rule == Rule::Devour {
                // She started eating this long ago. Without a walk that was right at the press, which takes 1.08s in all.
                let walked = time - input.t_s > 1.12;
                if walked { time - EATING } else { before_later(&self.started[4..], input.t_s, time - EATING) }
            } else if i < 4 && !landed && rule.starts_on_press(time - input.t_s, self.profile.usual(i)) {
                before_later(&self.started[if matches!(rule, Rule::Windup | Rule::UntargetedWindup) { 0 } else { 4 }..], input.t_s, time)
            } else { time };
            if let Some(started) = self.started.get_mut(i) { *started = Some((input.t_s, time)); }
            // The border of a stance can show just after the others are locked. Then the lock
            // wasn't a cast.
            if stances && mark.is_some() { self.result.casts.retain(|c| slot(c.action).is_none_or(|n| n == i || n > 3) || time - c.t_s > 0.12); }
            if i < 4 { self.counted[i] = self.began[i]; }
            self.result.casts.extend(opener.map(|p| LeagueInput { t_s: before_later(&self.started[4..], p.t_s, time - 1.0 / FPS as f64), ..p.clone() }));
            if rule == Rule::Form {
                self.form_changed = Some(self.began[3]);
                // Those that were quicker to confirm are already in, maybe moved before a Flash.
                for j in (0..3).filter(|&j| self.counted[j].abs_diff(self.began[3]) <= 1) {
                    let Some((_, cast)) = self.started[j] else { continue };
                    self.result.casts.retain(|c| slot(c.action) != Some(j) || c.t_s != cast);
                }
            }
            // The same for Rek'Sai's spells that turned blue just before W did.
            if rule == Rule::Burrow {
                for j in [0, 2].into_iter().filter(|&j| self.counted[j] == self.began[j]) {
                    let Some((_, cast)) = self.started[j].filter(|&(pressed, _)| self.surfaced(j, pressed)) else { continue };
                    self.result.casts.retain(|c| slot(c.action) != Some(j) || c.t_s != cast);
                }
            }
            // Flash takes a frame or two to confirm, so a spell it followed can already be in.
            if matches!(i, 4 | 5) {
                for (j, &(pressed, cast)) in self.started[..4].iter().enumerate().filter_map(|(j, s)| Some((j, s.as_ref()?))) {
                    if pressed >= input.t_s || cast <= time || !self.profile.rule(j).starts_on_press(cast - pressed, self.profile.usual(j)) { continue; }
                    let earlier = time - 1.0 / FPS as f64;
                    if let Some(c) = self.result.casts.iter_mut().rfind(|c| slot(c.action) == Some(j) && c.t_s == cast) { c.t_s = earlier; }
                }
            }
            // Channel confirms late, so a long cast this one followed can already be in.
            if mark.is_some() {
                for (j, &(pressed, cast)) in self.started[..4].iter().enumerate().filter_map(|(j, s)| Some((j, s.as_ref()?))) {
                    if j == i || pressed >= input.t_s || cast < time || !matches!(self.profile.rule(j), Rule::Windup | Rule::UntargetedWindup) { continue; }
                    let earlier = time - 1.0 / FPS as f64;
                    if let Some(c) = self.result.casts.iter_mut().rfind(|c| slot(c.action) == Some(j) && c.t_s == cast) { c.t_s = earlier; }
                }
            }
            let action = match rule {
                Rule::Mega => l.gnar_action(rgb, action),
                Rule::DarkinBlade => self.t.blade.take().map_or(action, |b| b.0),
                _ => action,
            };
            let cast = LeagueInput { t_s: time, action, ..input.clone() };
            // Death can leave two green health frames after mana vanishes. Require
            // one more armed or cooldown frame, keeping the original arming time.
            if rule == Rule::Empowered && !l.has_mana(rgb) && l.empowered(rgb, i) {
                self.t.spells[i].pending_arm = Some(cast);
            } else if pending { self.t.lee.pending.push(cast); } else { self.result.casts.push(cast); }
        }
    }

    fn collect_inputs(&mut self, until: f64) {
        while let Some((input, rest)) = self.inputs.split_first() {
            if input.t_s > until { break; }
            self.inputs = rest;
            if let Some(i) = slot(input.action) { 
                let Some(before) = self.latest[i].replace(input) else { continue };
                self.older[i].rotate_right(1);
                self.older[i][0] = Some(before);
            }
        }
    }

    fn taps(&self, i: usize) -> Taps<'a> { 
        let [a, b, c, d] = self.older[i];
        [self.latest[i], a, b, c, d]
    }

    /// How much later than usual the last Flash or Ignite showed. Other spells are as late then.
    /// One that's much later had to wait for a cast, so it says nothing.
    fn latency(&self, now: f64) -> Option<f64> {
        self.started[4..].iter().flatten().filter(|&&(_, cast)| now - cast < 1.5)
            .map(|&(pressed, cast)| (cast, cast - pressed - 0.1)).filter(|&(_, late)| late <= 0.15)
            .max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, late)| late.max(0.0))
    }

    /// Whether the cooldown on Rek'Sai's Q or E came with the icons of her other form. Only an
    /// old press can be wrong. A newer one can be a real cast that ended just then.
    fn surfaced(&self, i: usize, pressed: f64) -> bool {
        let shown = self.profile.seek(self.start) + self.began[i] as f64 / FPS as f64;
        self.began[1].abs_diff(self.began[i]) <= 2 && shown - pressed > if i == 0 { 0.5 } else { rules::WINDUP }
    }

    /// Uses up a press and any before it. Later ones can still cause a second cast.
    fn claim(&mut self, i: usize, press: &LeagueInput) {
        self.cards.forget(press);
        self.latest[i].take_if(|p| *p == press);
        for older in &mut self.older[i] { older.take_if(|p| p.t_s <= press.t_s); }
    }

    /// Whether the ability bar has shown so far.
    #[cfg(windows)]
    pub fn calibrated(&self) -> bool { self.result.calibrated }

    pub fn finish(mut self) -> Analysis {
        // A later cast can still move an earlier one across the edge of the block.
        // Saved analyses count whole frames.
        let frame = |t: f64| (t * FPS as f64).round();
        let block = frame(self.start)..frame(self.start + f64::from(BLOCK));
        self.result.casts.retain(|c| block.contains(&frame(c.t_s)));
        self.result.casts.sort_by(|a, b| a.t_s.total_cmp(&b.t_s).then_with(|| (b.action == LeagueAction::MegaW).cmp(&(a.action == LeagueAction::MegaW))));
        for cast in &mut self.result.casts { cast.t_s = frame(cast.t_s) / FPS as f64; }
        self.result
    }
}

#[cfg(test)]
pub(crate) mod tests {
    mod abilities;
    use super::*;
    use clipline_events::LeagueAction::*;

    pub(crate) const BLUE: [u8; 3] = [8, 62, 112];
    const GOLD: [u8; 3] = [240, 198, 71];
    fn press(t_s: f64, action: LeagueAction) -> LeagueInput { LeagueInput { t_s, action, binding: "T".into() } }

    pub(crate) fn rail(top: i32) -> Vec<u8> {
        let (mut f, l) = (vec![120; FRAME_BYTES], Layout::from_top(top));
        for x in 0..WIDTH { f[(top as usize * WIDTH + x) * 3..][..3].copy_from_slice(&[97, 82, 42]); }
        for dx in [-78, -56, -34, -12, 10] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); f[(y * WIDTH + x) * 3..][..3].fill(15); } }
        f
    }
    pub(crate) fn paint_slot(rgb: &mut [u8], top: i32, idx: usize, color: [u8; 3], partial_w: Option<usize>) {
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
        let (mut d, l, rgb) = (Detector::new(block, inputs, profile), Layout::from_top(57), rail(57));
        for f in 0..260 {
            let mut s = [0; SLOTS];
            for &(sl, a, b) in flashes { if (a..b).contains(&f) { s[sl] = 80; } }
            d.step(f, Some(l), s, &rgb);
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
        assert_eq!(run_scores(Profile::default(), 0, &[press(0.15, Q), press(0.16, W), press(0.27, Q)], &[(0, 24, 60)]), [press(0.4, Q)]);
        assert_eq!(run_scores(Profile::default(), 0, &[press(0.2, Q), press(0.58, Q)], &[(0, 15, 20), (0, 39, 46)]), [press(0.25, Q), press(0.65, Q)]);
        assert!(run_scores(Profile::default(), 0, &[press(0.2, R)], &[(3, 16, 17)]).is_empty());
        let mut sig = Signal::default();
        for s in [0, 0, 0, 0, 0, 0, 23, 28, 33, 43, 44, 56, 70, 70] { assert!(!sig.edge(2, s)); }
        // A weak spell frame is a full timer for summoners and items.
        for slot in 4..SLOTS {
            for score in 36..40 {
                let mut timer = Signal::default();
                assert!([0, 0, 0, 0, 0, 0, score].into_iter().all(|s| !timer.edge(slot, s)));
                assert!(timer.begins());
                assert!(timer.edge(slot, score));
                assert!(!timer.edge(slot, 0));
            }
        }
        // The first cooldown frame can be half drawn. One such frame is not a slow rise.
        let mut half_drawn = Signal::default();
        assert!([0, 0, 0, 0, 0, 0, 44, 60].into_iter().all(|s| !half_drawn.edge(0, s)));
        assert!(half_drawn.edge(0, 60));
        for first in 36..44 {
            let mut weak = Signal::default();
            assert!([0, 0, 0, 0, 0, 0, first, 80].into_iter().all(|s| !weak.edge(0, s)));
            assert!(weak.edge(0, 80));
        }
        // Amumu W fades in over a pale icon.
        let mut fading = Signal::default();
        assert!([0, 0, 0, 0, 0, 0, 57, 57, 56].into_iter().all(|s| !fading.edge(0, s)));
        assert!(fading.edge(0, 66));
        // Anivia's effects keep a new cooldown faint for up to 0.2s.
        let mut faint = Signal::default();
        assert!([0, 0, 0, 0, 0, 0, 48, 48, 47, 48, 48].into_iter().all(|s| !faint.edge(0, s)));
        assert!(faint.edge(0, 48));
        assert!([48, 63, 70, 70].into_iter().all(|s| !faint.edge(0, s)));
        // A jump that stays below that is an effect, even if blue follows later.
        let mut effect = Signal::default();
        for s in [[0; 12], [41; 12]].concat().into_iter().chain([70, 70]) { assert!(!effect.edge(0, s)); }
        assert_eq!(run_scores(Profile::default(), 1, &[press(11.95, F)], &[(5, 60, 80)]), [press(12.0, F)]);
        assert!(run_scores(Profile::default(), 1, &[press(11.95, F)], &[(5, 59, 80)]).is_empty());
        let item = Item { slot: 3, id: 3157 };
        assert_eq!(run_scores(Profile::default(), 0, &[press(0.16, item)], &[(9, 15, 70)]), [press(0.25, item)]);
        let blank = vec![0; FRAME_BYTES];
        let res = run_phases(Profile::default(), 0, &[press(0.12, Q)], &[(22, &blank)]);
        assert!(!res.calibrated && res.casts.is_empty());
        for top in [6, 31, 57, 71] {
            let (base, mut wiped) = (rail(top), rail(top));
            paint_slot(&mut wiped, top, 2, BLUE, None);
            assert_eq!(run_phases(Profile::default(), 0, &[press(0.10, E), press(0.10, W)], &[(12, &base), (8, &wiped)]).casts, [press(0.2, E)]);
        }
        let (l, mut rgb) = (Layout::from_top(57), rail(57));
        for dx in [-78, -56, -12] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); rgb[(y * WIDTH + x) * 3..][..3].fill(120); } }
        for dx in [30, 49] { for dy in 29..=41 { let (x, y) = l.center(dx, dy); rgb[(y * WIDTH + x) * 3..][..3].fill(15); } }
        rgb[60 * WIDTH * 3..61 * WIDTH * 3].fill(20);
        assert!(Layout::find(&rgb, None).is_none() && Layout::find(&rgb, Some(l)) == Some(l));
    }

    #[test]
    fn finds_a_faded_rail_beside_a_bright_summoner_icon() {
        // Ambessa over the pale base floor: the rail is bright but not gold, and
        // the D divider shows in three of five rows.
        let (l, mut rgb) = (Layout::from_top(57), rail(57));
        for x in 0..WIDTH { rgb[(57 * WIDTH + x) * 3..][..3].copy_from_slice(&[95, 96, 90]); }
        for x in 0..WIDTH { rgb[(60 * WIDTH + x) * 3..][..3].fill(20); }
        let hide = |rgb: &mut [u8], dx: i32, rows: std::ops::RangeInclusive<i32>| for dy in 29..=41 {
            let (x, y) = l.center(dx, dy);
            rgb[(y * WIDTH + x) * 3..][..3].fill(if rows.contains(&dy) { 15 } else { 120 });
        };
        hide(&mut rgb, 30, 29..=36);
        hide(&mut rgb, 49, 29..=41);
        assert_eq!(Layout::find(&rgb, None), Some(l));
        hide(&mut rgb, 30, 29..=33);
        assert_eq!(Layout::find(&rgb, None), None);
    }

    #[test]
    fn a_fading_cooldown_keeps_its_first_frame_and_press() {
        // A tap after the cooldown appeared belongs to nothing.
        let keys = [press(0.95, W), press(0.96, E), press(61.5 / 60.0, W)];
        let (mut d, l, rgb) = (Detector::new(0, &keys, Profile::default()), Layout::from_top(57), rail(57));
        for f in 0..90 {
            let mut s = [0; SLOTS];
            s[1] = match f { 0..60 => 0, 60 | 61 => 57, 62 => 56, _ => 66 };
            s[2] = if f < 61 { 0 } else { 80 };
            d.step(f, Some(l), s, &rgb);
        }
        assert_eq!(d.finish().casts, [press(1.0, W), press(61.0 / 60.0, E)]);
    }

    #[test]
    fn viktor_aim_and_storm_reposition() {
        assert_eq!(run_scores(Profile::champion("Viktor"), 7, &[press(84.03, E), press(84.04, W)], &[(2, 239, 245), (1, 239, 245)]), [press(81.0 + 239.0 / 60.0, E)]);
        let (base, mut blue, mut gold) = (rail(57), rail(57), rail(57));
        paint_slot(&mut blue, 57, 3, BLUE, None);
        paint_border(&mut gold, 57, 3, 3);
        assert_eq!(run_phases(Profile::champion("Viktor"), 0, &[press(0.05, R), press(0.5, R)], &[(24, &base), (1, &blue), (19, &gold)]).casts.len(), 1);
        assert_eq!(run_phases(Profile::champion("Viktor"), 0, &[press(0.05, R), press(0.95, R)], &[(24, &base), (1, &blue), (38, &gold), (40, &blue)]).casts.len(), 1);
    }

    #[test]
    fn mega_gnar_buffered_w_precedes_q() {
        let (mut gnar_rgb, g_keys) = (rail(57), [press(11.3, W), press(11.9, Q)]);
        paint_slot(&mut gnar_rgb, 57, 1, [160, 45, 40], None);
        let mut gd = Detector::new(1, &g_keys, Profile::champion("Gnar"));
        for f in 0..63 { let mut s = [0; SLOTS]; if f >= 60 { s[..2].fill(80); } gd.step(f, Some(Layout::from_top(57)), s, &gnar_rgb); }
        assert_eq!(gd.finish().casts, [press(12.0, MegaW), press(12.0, MegaQ)]);
    }

    #[test]
    fn braum_e_counts_shield_raise_once_and_ignores_expiry() {
        for (top, sides) in [(31, 3), (57, 3), (65, 3), (57, 2)] {
            let (ready, mut shield, mut cooldown) = (rail(top), rail(top), rail(top));
            paint_border(&mut shield, top, 2, sides);
            paint_slot(&mut cooldown, top, 2, BLUE, None);
            let keys = [press(0.1, E), press(0.25, E), press(3.1, E)];
            let phases = [(12, &ready[..]), (180, &shield[..]), (10, &cooldown[..])];
            assert_eq!(run_phases(Profile::champion("Braum"), 0, &keys, &phases).casts, [press(0.2, E)]);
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
            assert_eq!(run_phases(Profile::champion("Blitzcrank"), 0, &keys, &phases).casts, [press(0.2, E)]);
            assert_eq!(run_phases(Profile::default(), 0, &keys, &phases).casts, [press(1.2, E)]);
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
        assert!(run_phases(Profile::champion("Blitzcrank"), 0, &[press(0.1, E)], &phases).casts.is_empty());
    }

    #[test]
    fn blitz_e_ignores_death_dimming_and_still_accepts_an_instant_hit() {
        let ready = rail(57);
        let mut dim = ready.clone();
        paint_slot(&mut dim, 57, 2, [54, 47, 48], None);
        let mut hit = ready.clone();
        paint_slot(&mut hit, 57, 2, BLUE, None);
        let phases = [(12, &ready[..]), (30, &dim[..]), (12, &ready[..]), (5, &hit[..])];
        assert_eq!(run_phases(Profile::champion("Blitzcrank"), 0, &[press(0.1, E), press(0.8, E)], &phases).casts, [press(0.9, E)]);
    }

    #[test]
    fn kaisa_times_e_at_buff_start() {
        let base = rail(57);
        let (mut buff, mut e_blue) = (rail(57), rail(57));
        let (bx, by) = Layout::from_top(57).center(-97, 58);
        for row in by - 4..=by + 4 { for col in bx - 4..=bx + 4 { buff[(row * WIDTH + col) * 3..][..3].copy_from_slice(&[130, 40, 180]); } }
        paint_slot(&mut e_blue, 57, 2, BLUE, None);
        assert_eq!(run_phases(Profile::champion("KaiSa"), 0, &[press(0.1, E)], &[(12, &base), (30, &buff), (10, &e_blue)]).casts, [press(0.2, E)]);
    }

    #[test]
    fn twitch_times_q_before_camouflage() {
        let base = rail(57);
        let (mut dim, mut camo) = (rail(57), rail(57));
        paint_slot(&mut dim, 57, 0, [20, 20, 20], Some(9));
        paint_slot(&mut camo, 57, 0, [20, 20, 20], None);
        assert_eq!(run_phases(Profile::champion("Twitch"), 0, &[press(0.1, Q)], &[(12, &base), (30, &dim), (10, &camo)]).casts, [press(0.2, Q)]);
    }

    #[test]
    fn neeko_w_uses_purple_transition() {
        let base = rail(57);
        let mut purple = rail(57);
        paint_slot(&mut purple, 57, 1, [140, 40, 180], None);
        assert_eq!(run_phases(Profile::champion("Neeko"), 0, &[press(0.1, W)], &[(12, &base), (10, &purple)]).casts, [press(0.2, W)]);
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
        assert_eq!(run_phases(Profile::champion("LeeSin"), 0, &[press(0.12, E), press(2.72, E)], &[(12, &l_base), (70, &l_gold), (86, &l_base), (10, &l_spent)]).casts.iter().map(|c| c.action).collect::<Vec<_>>(), [E, RecastE]);
    }

    #[test]
    fn rakan_dash_recast_ultimate_and_delayed_heal() {
        let base = rail(57);
        let (mut ready, mut green, mut r_blue, mut r_gold, mut q_ready, mut q_gray, mut q_heal) = (rail(57), rail(57), rail(57), rail(57), rail(57), rail(57), rail(57));
        paint_slot(&mut ready, 57, 2, [236, 149, 20], None); paint_slot(&mut green, 57, 2, [112, 180, 55], None);
        paint_slot(&mut r_blue, 57, 2, BLUE, Some(7)); paint_border(&mut r_gold, 57, 3, 4);
        paint_slot(&mut q_ready, 57, 0, [236, 149, 20], None); paint_slot(&mut q_gray, 57, 0, [73, 69, 67], None); paint_slot(&mut q_heal, 57, 0, [183, 181, 169], None);
        assert_eq!(run_phases(Profile::champion("Rakan"), 0, &[press(0.11, E), press(0.15, E), press(2.12, E)], &[(12, &ready), (120, &green), (10, &r_blue)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.2, 2.2]);
        assert_eq!(run_phases(Profile::champion("Rakan"), 0, &[press(0.1, R), press(4.1, R)], &[(12, &base), (150, &r_gold), (90, &base)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.2]);
        assert_eq!(run_phases(Profile::champion("Rakan"), 0, &[press(0.1, Q), press(0.8, Q)], &[(30, &q_ready), (18, &q_gray), (180, &q_heal)]).casts.iter().map(|c| c.t_s).collect::<Vec<_>>(), [0.5]);
        // Q takes a moment to show, so a Flash during it shows first.
        let (mut flash_ready, mut flash_gray) = (q_ready.clone(), q_gray.clone());
        for icon in [&mut flash_ready, &mut flash_gray] { paint_slot(icon, 57, 5, BLUE, None); }
        let casts = run_phases(Profile::champion("Rakan"), 0, &[press(0.4, Q), press(0.5, F)], &[(35, &q_ready), (10, &flash_ready), (60, &flash_gray), (60, &q_heal)]).casts;
        assert_eq!(casts.iter().map(|c| c.action).collect::<Vec<_>>(), [Q, F]);
        let mut mixed = rail(57);
        paint_slot(&mut mixed, 57, 0, [140, 80, 100], None);
        let phases = [(30, &q_ready[..]), (1, &mixed), (17, &q_gray), (30, &q_heal)];
        // The mixed frame starts the edge; the first gray frame dates the cast.
        assert_eq!(run_phases(Profile::champion("Rakan"), 0, &[press(0.1, Q)], &phases).casts, [press(31. / FPS as f64, Q)]);
    }
}

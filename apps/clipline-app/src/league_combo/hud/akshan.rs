//! Akshan Q, W and E. None of them show a steady cooldown when they are cast.
use super::{Layout, Rule, FPS};
use clipline_events::LeagueInput;

const FRAME: f64 = 1.0 / FPS as f64;
/// The fastest icon change seen after a key press took 0.063s. One that comes
/// sooner was already changing by itself.
const REACTION: f64 = 3.5 * FRAME;
/// Q's cast time plus the HUD's reaction. Measured at 0.33–0.37s.
const THROW_DELAY: std::ops::RangeInclusive<f64> = 0.3..=0.4;
/// A hook that finds no terrain turns blue at the edges first.
const COOLING: u8 = 40;
/// Frames an icon must look ready before a change counts as a cast.
const SETTLED: u8 = 6;

type Cast<'a> = Option<(&'a LeagueInput, f64)>;

#[derive(Default)]
pub(super) struct Akshan<'a> {
    boomerang: Boomerang<'a>,
    camouflage: Camouflage<'a>,
    swing: Swing<'a>,
}

impl<'a> Akshan<'a> {
    /// Returns a confirmed cast and its time. `now` is the time of this frame.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: Option<&'a LeagueInput>) -> Cast<'a> {
        match i {
            0 => self.boomerang.observe(l, rgb, i, score, now, latest),
            1 => self.camouflage.observe(l, rgb, i, score, now, latest),
            _ => self.swing.observe(l, rgb, i, score, now, latest),
        }
    }
}

/// The newest press old enough to have caused a change in this frame.
#[derive(Default)]
struct Key<'a> { newest: Option<&'a LeagueInput>, held: Option<&'a LeagueInput> }

impl<'a> Key<'a> {
    fn update(&mut self, now: f64, latest: Option<&'a LeagueInput>) {
        // A quick second tap must not replace the first before it is old enough.
        if let Some(p) = self.newest.filter(|p| now - p.t_s >= REACTION || latest != Some(*p)) { self.held = Some(p); }
        self.newest = latest;
    }
    fn within(&self, now: f64, limit: f64) -> Option<&'a LeagueInput> {
        self.newest.filter(|p| now - p.t_s >= REACTION).or(self.held)
            .filter(|p| (REACTION..=limit).contains(&(now - p.t_s)))
    }
    /// For changes that only a press can cause, however quickly they follow it.
    fn before(&self, at: f64, limit: f64) -> Option<&'a LeagueInput> {
        [self.newest, self.held].into_iter().flatten().find(|p| (0.0..=limit).contains(&(at - p.t_s)))
    }
}

/// Q turns blue for up to two frames, flashes white and stays dark until the
/// boomerang returns. Only then does the cooldown start. The recording can miss
/// the blue and white frames.
#[derive(Default)]
struct Boomerang<'a> {
    key: Key<'a>,
    /// The last few taps. Those made before Q is ready or during its cast time do nothing.
    taps: [Option<&'a LeagueInput>; 4],
    ready_since: f64,
    ready: u8,
    pending: Cast<'a>,
    thrown: Option<f64>,
}

impl<'a> Boomerang<'a> {
    fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: Option<&'a LeagueInput>) -> Cast<'a> {
        self.key.update(now, latest);
        if latest.is_some() && latest != self.taps[3] {
            self.taps.rotate_left(1);
            self.taps[3] = latest;
        }
        let changed = score >= 36 || l.white_flash(rgb, i);
        let dark = !changed && l.dark_percent(rgb, i) >= 40;
        // The end of a cooldown is neither blue nor dark, but not yet warm either.
        let ([r, _, b], _, _) = l.icon_color(rgb, i);
        let ready = !changed && !dark && r >= 70 && r > b + 15;
        if ready && self.ready == 0 { self.ready_since = now; }
        let settled = self.ready >= SETTLED;
        self.ready = if ready { self.ready.saturating_add(1) } else { 0 };
        if let Some(cast) = self.pending.take() {
            if ready { return None; }
            self.thrown = Some(cast.1);
            return Some(cast);
        }
        // A quick catch can start the cooldown while the flash still fades.
        if !ready && settled && self.thrown.is_none_or(|at| now - at >= 1.0) {
            let thrown = self.taps.into_iter().flatten().find(|p| p.t_s >= self.ready_since - 0.05 && THROW_DELAY.contains(&(now - p.t_s)));
            let press = if changed {
                thrown.or_else(|| self.key.within(now, Rule::Boomerang.lookback(i)))
            } else {
                // E, R and crowd control darken W too.
                thrown.filter(|_| l.dark_percent(rgb, 1) < 40)
            };
            self.pending = press.map(|p| (p, now));
        }
        None
    }
}

/// W flashes blue or white after its cast time, then keeps a gold border until
/// the camouflage ends and the cooldown starts.
#[derive(Default)]
struct Camouflage<'a> {
    key: Key<'a>,
    ready: u8,
    /// First changed frame, and the press that caused it.
    started: Option<(f64, Option<&'a LeagueInput>)>,
    /// When the active camouflage started, if that was seen.
    active: Option<Option<f64>>,
    cooling: u8,
    ending: Option<&'a LeagueInput>,
}

impl<'a> Camouflage<'a> {
    /// It can end early one second after the cast, less a margin for frame timing.
    const LOCKED: f64 = 0.95;

    fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: Option<&'a LeagueInput>) -> Cast<'a> {
        self.key.update(now, latest);
        let blue = score >= 36;
        let border = l.gold_sides(rgb, i).into_iter().filter(|&n| n >= 6).count() >= 2;
        let changed = blue || l.white_flash(rgb, i);
        let settled = self.ready >= SETTLED;
        self.ready = if changed || border { 0 } else { self.ready.saturating_add(1) };
        if let Some((at, press)) = self.started {
            // An attack or spell can end it before the border shows.
            let ended = blue && now - at > 0.1;
            if border || ended {
                self.started = None;
                self.active = (!ended).then_some(Some(at));
                return press.map(|p| (p, at));
            }
            if now - at > 0.6 { self.started = None; }
            return None;
        }
        if self.active.is_none() && border && !blue { self.active = Some(None); }
        let Some(since) = self.active else {
            if changed && settled { self.started = Some((now, self.key.within(now, Rule::Camouflage.lookback(i)))); }
            return None;
        };
        if score < super::SPELL_FLOOR { self.cooling = 0; return None; }
        self.cooling += 1;
        if self.cooling == 1 {
            self.ending = self.key.within(now, 0.5).filter(|p| since.is_none_or(|at| p.t_s >= at + Self::LOCKED));
            return None;
        }
        (self.active, self.cooling) = (None, 0);
        self.ending.take().map(|p| (p, now - FRAME))
    }
}

#[derive(Clone, Copy, Default)]
enum Stage {
    /// Nothing seen yet. The video can open on a hook.
    #[default]
    Unknown,
    Spent,
    Ready,
    /// When the hook was fired, if that was seen.
    Hooked(Option<f64>),
    Swinging(f64),
}

/// E swaps to the swing icon when the hook is fired. Swinging starts a short
/// cooldown. The full one starts at the jump, or when the swing ends by itself.
#[derive(Default)]
struct Swing<'a> {
    key: Key<'a>,
    stage: Stage,
    hook: u8,
    swing: u8,
    cooling: u8,
    clear: u8,
    peak: u8,
    previous: u8,
    press: Option<&'a LeagueInput>,
}

impl<'a> Swing<'a> {
    fn observe(&mut self, l: Layout, rgb: &[u8], i: usize, score: u8, now: f64, latest: Option<&'a LeagueInput>) -> Cast<'a> {
        self.key.update(now, latest);
        let ([r, g, b], _, _) = l.icon_color(rgb, i);
        let hook = score < 36 && (90..=120).contains(&r) && (80..=98).contains(&g) && b >= 48;
        let swing = score < 36 && (80..=122).contains(&r) && (55..=78).contains(&g) && b <= 45;
        self.hook = if hook { self.hook.saturating_add(1) } else { 0 };
        self.swing = if swing { self.swing.saturating_add(1) } else { 0 };
        if self.hook >= SETTLED { self.stage = Stage::Ready; }

        // The short swing lock can run straight into the full timer. At
        // unlock, a single clear frame or a change from the solid blue lock
        // to the less blue full timer is enough to start a new candidate.
        let unlocked = matches!(self.stage, Stage::Swinging(at) if now - at >= 0.5);
        let previous = std::mem::replace(&mut self.previous, score);
        let new_timer = unlocked && self.cooling > 2 && previous >= 88
            && (super::SPELL_FLOOR..88).contains(&score) && previous - score >= 10;
        if new_timer { self.cooling = 0; }
        let fresh = self.clear >= 2 || (unlocked && self.clear == 1) || new_timer;
        self.clear = if score < COOLING { self.clear.saturating_add(1) } else { 0 };
        if score < COOLING { self.cooling = 0; }
        else if self.cooling > 0 || fresh {
            self.cooling = self.cooling.saturating_add(1);
            // The first frame settles the press. The second only confirms it.
            if self.cooling == 1 { (self.peak, self.press) = (score, self.key.within(now, 0.5)); }
        }
        let onset = now - FRAME;
        match self.stage {
            Stage::Ready => {
                if self.swing != 2 { return None; }
                self.stage = Stage::Hooked(Some(onset));
                self.key.before(onset, Rule::Swing.lookback(i)).map(|p| (p, onset))
            }
            Stage::Hooked(at) => {
                if self.cooling != 2 { return None; }
                // A hook that finds no terrain returns within 0.4s, and an unused
                // one expires after 2s. Neither hides the mana cost, so less of the
                // icon turns blue than after a swing.
                let swung = self.peak.max(score) >= 88 || at.is_some_and(|at| (0.5..1.95).contains(&(onset - at)));
                self.stage = if swung { Stage::Swinging(onset) } else { Stage::Spent };
                self.press.take().filter(|p| swung && at.is_none_or(|at| p.t_s > at)).map(|p| (p, onset))
            }
            Stage::Swinging(at) => {
                if self.cooling != 2 { return None; }
                self.stage = Stage::Spent;
                // The jump unlocks half a second into the swing.
                self.press.take().filter(|p| p.t_s >= at + 0.4).map(|p| (p, onset))
            }
            Stage::Unknown => {
                if self.swing >= SETTLED { self.stage = Stage::Hooked(None); }
                None
            }
            Stage::Spent => None,
        }
    }
}

impl Layout {
    fn white_flash(self, rgb: &[u8], i: usize) -> bool {
        let (_, white, area) = self.icon_color(rgb, i);
        white * 100 >= area * 30 && !self.shared_flash(rgb, i)
    }
}

//! Spells that lock the others while they last. The other icons dim together
//! and the spell's own icon stays bright.
use super::Layout;

const SUMMONERS: [usize; 2] = [4, 5];

/// Which icons a spell dims. Those cooling down can't show it.
pub(super) struct Locks {
    pub(super) spells: &'static [usize],
    /// How many spells must be ready to tell without a summoner spell.
    pub(super) needed: usize,
    /// Both summoner spells dim too. Otherwise only some do, such as Flash.
    pub(super) summoners: bool,
    /// Spells that only some champions lock. They prove a lock, but it doesn't need them.
    pub(super) maybe: &'static [usize],
    /// How much of its brightness the spell's own icon keeps, in percent.
    pub(super) own: i32,
}

#[derive(Default)]
pub(super) struct Lock {
    /// Brightness of the last three frames, and the brightness before the lock.
    recent: [[i32; 6]; 3],
    pub(super) before: [i32; 6],
    /// The icons that were ready before the lock. Others can't show it.
    pub(super) ready: [bool; 6],
    /// Frames since the lock was last seen. One unclear frame does not end it.
    off: u8,
    /// Too many of the other icons are cooling down to tell.
    pub(super) blind: bool,
}

impl Lock {
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, locks: &Locks) -> bool {
        let light: [i32; 6] = std::array::from_fn(|n| l.icon_color(rgb, n).0.iter().sum());
        if self.off > 2 { (self.before, self.ready) = (self.recent[0], std::array::from_fn(|n| scores[n] < 36)); }
        let before = &self.before;
        let ready = |n: usize| scores[n] < 36 && self.ready[n];
        let dim = |n: usize| light[n] * 10 <= before[n] * 7;
        let spells = || locks.spells.iter().copied().filter(|&n| n != i && ready(n));
        let summoners = || SUMMONERS.into_iter().filter(|&n| ready(n));
        self.blind = spells().count() < locks.needed && !summoners().chain(locks.maybe.iter().copied().filter(|&n| ready(n))).any(dim);
        let on = !self.blind && scores[i] < 36 && light[i] * 100 >= before[i] * locks.own
            && spells().all(dim) && (!locks.summoners || summoners().all(dim));
        self.recent = [self.recent[1], self.recent[2], light];
        self.off = if on { 0 } else { self.off.saturating_add(1) };
        on
    }
}

//! Spells that lock the others while they last. The other icons dim together
//! and the spell's own icon stays bright.
use super::Layout;

#[derive(Default)]
pub(super) struct Lock {
    /// Brightness of the last three frames, and the brightness before the lock.
    recent: [[i32; 6]; 3],
    before: [i32; 6],
    /// Frames since the lock was last seen. One unclear frame does not end it.
    off: u8,
    /// Too many of the other icons are cooling down to tell.
    pub(super) blind: bool,
}

impl Lock {
    /// Whether every slot in `others` that isn't cooling down is dim while slot
    /// `i` isn't. At least `needed` of them must be.
    pub(super) fn observe(&mut self, l: Layout, rgb: &[u8], scores: &[u8], i: usize, others: &[usize], needed: usize) -> bool {
        let light: [i32; 6] = std::array::from_fn(|n| l.icon_color(rgb, n).0.iter().sum());
        if self.off > 2 { self.before = self.recent[0]; }
        let before = &self.before;
        let mut ready = others.iter().filter(|&&n| scores[n] < 36);
        self.blind = ready.clone().count() < needed;
        let on = !self.blind && scores[i] < 36 && light[i] * 5 >= before[i] * 4
            && ready.all(|&n| light[n] * 10 <= before[n] * 7);
        self.recent = [self.recent[1], self.recent[2], light];
        self.off = if on { 0 } else { self.off.saturating_add(1) };
        on
    }
}

use super::{Layout, CENTERS, FPS, SPELL_FLOOR};

pub(super) const MAX_GAP: usize = FPS / 3;

#[derive(Default)]
pub(super) struct Flash {
    blue: bool,
    pub(super) paused: Option<usize>,
}

impl Flash {
    // Freeze the input before the first bright frame can replace it with a later tap.
    pub(super) fn observe(&mut self, frame: usize, score: u8, shared: impl FnOnce() -> bool) {
        let was_blue = std::mem::replace(&mut self.blue, score >= SPELL_FLOOR);
        if was_blue && !self.blue && shared() {
            self.paused = Some(frame);
        }
    }

    pub(super) fn confirmation_frame(&mut self, frame: usize) -> Option<usize> {
        let start = self.paused?;
        if !self.blue && frame - start < MAX_GAP {
            return None;
        }
        self.paused.take()
    }
}

impl Layout {
    pub(super) fn pale_icon(self, rgb: &[u8], i: usize) -> bool {
        let (x, y) = CENTERS[i];
        let mut count = 0;
        let area = self.scan_box(rgb, x, y, 7, |_, _, [r, g, b]| {
            count += usize::from((60..=165).contains(&r) && g >= r + 10 && b >= g + 8 && b >= r + 25);
        });
        count * 100 >= area * 45
    }

    pub(super) fn other_pale_icon(self, rgb: &[u8], slot: usize) -> bool {
        (0..4).any(|i| i != slot && self.pale_icon(rgb, i))
    }

    pub(super) fn shared_flash(self, rgb: &[u8], slot: usize) -> bool {
        self.pale_icon(rgb, slot) && self.other_pale_icon(rgb, slot)
    }
}

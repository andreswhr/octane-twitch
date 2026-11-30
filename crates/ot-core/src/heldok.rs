//! OK held on a tile (bolli views/held-ok.ts and views/favorites/hold.ts), the part without a screen.
//!
//! A held OK repeats its keydown, so after OK opened something the repeats would act on what is focused there. OK is
//! latched after such a press and its repeats are ignored until it is released: its keyup, another key, or a pause
//! longer than a remote waits before its first repeat (a release that never came). On a tile that stands for a
//! channel OK acts on its release instead: released within [`HOLD_MS`] the tile opens, held that long the channel's
//! menu opens. The press is timed from OK's first keydown; repeats are told apart from a new press by the keydowns
//! themselves (OK already down and the last one less than [`GAP_MS`] ago), not by SDL's repeat flag.

/// OK down this long is held (bolli hold.ts HOLD_MS: Android's own long press).
pub const HOLD_MS: u64 = 400;
/// Longer than a remote's delay before its first repeat (about 500 ms on webOS).
pub const GAP_MS: u64 = 700;

/// OK's state as the keys tell it.
#[derive(Debug, Default, Clone)]
pub struct HeldOk {
    down: bool,
    last: u64,
    latched: bool,
}

impl HeldOk {
    /// An OK keydown at `now` (ms): true when it is a repeat of the OK that is down; a new press drops the latch.
    pub fn down(&mut self, now: u64) -> bool {
        let repeat = self.down && now.saturating_sub(self.last) < GAP_MS;
        self.down = true;
        self.last = now;
        if !repeat {
            self.latched = false;
        }
        repeat
    }

    /// OK's keyup.
    pub fn up(&mut self) {
        self.down = false;
        self.latched = false;
    }

    /// Another key: OK's repeats are not ignored any more.
    pub fn other(&mut self) {
        self.latched = false;
    }

    /// OK did its thing (opened a screen, a menu): its repeats are ignored until it is released.
    pub fn latch(&mut self) {
        if self.down {
            self.latched = true;
        }
    }

    /// A repeat at this point is ignored.
    pub fn latched(&self) -> bool {
        self.latched
    }
}

/// A press that started at `since` (ms) is held at `now`.
pub fn is_held(since: u64, now: u64) -> bool {
    now.saturating_sub(since) >= HOLD_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_latch_and_release() {
        let mut ok = HeldOk::default();
        assert!(!ok.down(1000));
        ok.latch();
        // repeats of the latched press
        assert!(ok.down(1500) && ok.latched());
        assert!(ok.down(1580) && ok.latched());
        // released: the next keydown is a new press, not latched
        ok.up();
        assert!(!ok.down(1700) && !ok.latched());
        // latched again, then another key releases the latch (OK may still be down)
        ok.latch();
        ok.other();
        assert!(ok.down(1750) && !ok.latched());
        // a release that never came: a keydown after the gap is a new press
        ok.latch();
        assert!(!ok.down(1750 + GAP_MS) && !ok.latched());
        // latch without OK down does nothing
        ok.up();
        ok.latch();
        assert!(!ok.latched());
        assert!(!is_held(0, HOLD_MS - 1) && is_held(0, HOLD_MS));
    }
}

//! Which keys are down, from the window's messages: no poll and no queue. A press is kept until it
//! has been read once, so that a tap shorter than a frame is one press; of several taps between
//! two reads one is left.

/// A set of codes: a key's (its `KEY_*` parameter, 0 to 0xFF) or a mouse button's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bits([u64; 4]);

impl Bits {
    pub(crate) const fn new() -> Self {
        Bits([0; 4])
    }

    pub(crate) fn has(&self, code: u8) -> bool {
        self.0[usize::from(code >> 6)] >> (code & 63) & 1 != 0
    }

    pub(crate) fn set(&mut self, code: u8, on: bool) {
        let bit = 1 << (code & 63);
        let word = &mut self.0[usize::from(code >> 6)];
        if on { *word |= bit } else { *word &= !bit }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0 == [0; 4]
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = u8> {
        (0..=255u8).filter(move |&code| self.has(code))
    }

    pub(crate) fn or(self, other: Bits) -> Bits {
        self.each(other, |a, b| a | b)
    }

    pub(crate) fn and(self, other: Bits) -> Bits {
        self.each(other, |a, b| a & b)
    }

    /// These without those of `other`.
    pub(crate) fn without(self, other: Bits) -> Bits {
        self.each(other, |a, b| a & !b)
    }

    fn each(self, other: Bits, f: impl Fn(u64, u64) -> u64) -> Bits {
        Bits(std::array::from_fn(|i| f(self.0[i], other.0[i])))
    }
}

/// The keys as one reader sees them.
#[derive(Clone, Copy, Debug, Default)]
struct Reader {
    /// Pressed since the last read.
    pressed: Bits,
    /// Let go since the last read.
    released: Bits,
    /// Down in the last read.
    shown: Bits,
}

impl Reader {
    const fn new() -> Self {
        Reader { pressed: Bits::new(), released: Bits::new(), shown: Bits::new() }
    }

    /// What this read shows of `down`: also each key pressed since the last read, up again or not.
    /// A key let go and pressed again since a read that showed it down is up in this one and down
    /// in the next.
    fn read(&mut self, down: Bits) -> Bits {
        let again = self.shown.and(self.released).and(self.pressed);
        self.shown = down.or(self.pressed).without(again);
        self.pressed = again;
        self.released = Bits::new();
        self.shown
    }
}

/// Keys or mouse buttons, with the two readers there are: the title, and our own menu.
#[derive(Debug, Default)]
pub(crate) struct Keys {
    down: Bits,
    /// Held since something else had the input: not the title's until let go.
    barred: Bits,
    blocked: bool,
    /// Down here and up in Windows at the last [`Keys::let_go_lost`].
    doubted: Bits,
    title: Reader,
    menu: Reader,
}

impl Keys {
    pub(crate) const fn new() -> Self {
        Keys { down: Bits::new(), barred: Bits::new(), blocked: false, doubted: Bits::new(), title: Reader::new(), menu: Reader::new() }
    }

    /// A key went down (`on`) or up. One that is so already changes nothing, but that a new press
    /// is no lost one.
    pub(crate) fn change(&mut self, code: u8, on: bool) {
        self.doubted.set(code, false);
        if self.down.has(code) == on {
            return;
        }
        self.down.set(code, on);
        if on {
            self.menu.pressed.set(code, true);
            if self.blocked {
                self.barred.set(code, true);
            } else {
                self.title.pressed.set(code, true);
            }
        } else {
            self.menu.released.set(code, true);
            self.title.released.set(code, true);
            self.barred.set(code, false);
        }
    }

    /// The focus is lost: every key is up, whatever becomes of it elsewhere.
    pub(crate) fn clear(&mut self) {
        let blocked = self.blocked;
        *self = Keys { blocked, ..Keys::new() };
    }

    /// Every key down here, the title's or not.
    pub(crate) fn down(&self) -> Bits {
        self.down
    }

    /// Lets go of the keys that were `up` in Windows this time and the last, down here all the
    /// while: their release went to somebody else. Answers which. (Once is not enough: the message
    /// of a release may still be on its way.)
    pub(crate) fn let_go_lost(&mut self, up: Bits) -> Bits {
        let up = up.and(self.down);
        let lost = up.and(self.doubted);
        for code in lost.iter() {
            self.change(code, false);
        }
        self.doubted = up.without(lost);
        lost
    }

    /// Something else has the input (`on`), or gives it back. A key held over either change is the
    /// title's again only once it is pressed anew.
    pub(crate) fn block(&mut self, on: bool) {
        if self.blocked == on {
            return;
        }
        self.blocked = on;
        self.barred = self.down;
        self.title = Reader::new();
    }

    pub(crate) fn blocked(&self) -> bool {
        self.blocked
    }

    /// What the title is shown now.
    pub(crate) fn read(&mut self) -> Bits {
        self.title.read(self.down.without(self.barred))
    }

    /// What our menu is shown now.
    pub(crate) fn read_menu(&mut self) -> Bits {
        self.menu.read(self.down)
    }

    /// Down now and the title's: for a question between two reads.
    pub(crate) fn held(&self) -> Bits {
        self.down.without(self.barred)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u8 = b'W';

    fn tap(keys: &mut Keys, code: u8) {
        keys.change(code, true);
        keys.change(code, false);
    }

    fn reads(keys: &mut Keys, n: usize) -> Vec<bool> {
        (0..n).map(|_| keys.read().has(W)).collect()
    }

    #[test]
    fn a_held_key_is_down_until_it_is_up() {
        let mut keys = Keys::new();
        keys.change(W, true);
        assert_eq!(reads(&mut keys, 3), [true, true, true]);
        keys.change(W, false);
        assert_eq!(reads(&mut keys, 2), [false, false]);
    }

    #[test]
    fn a_tap_between_two_reads_is_one_press() {
        let mut keys = Keys::new();
        tap(&mut keys, W);
        assert_eq!(reads(&mut keys, 3), [true, false, false]);
    }

    #[test]
    fn two_taps_between_two_reads_are_one_press() {
        let mut keys = Keys::new();
        tap(&mut keys, W);
        tap(&mut keys, W);
        assert_eq!(reads(&mut keys, 3), [true, false, false]);
    }

    #[test]
    fn let_go_and_pressed_again_between_two_reads_shows_the_release() {
        let mut keys = Keys::new();
        keys.change(W, true);
        assert!(keys.read().has(W));
        keys.change(W, false);
        keys.change(W, true);
        assert_eq!(reads(&mut keys, 3), [false, true, true]);
        // And as a tap.
        keys.change(W, false);
        tap(&mut keys, W);
        assert_eq!(reads(&mut keys, 3), [false, true, false]);
    }

    #[test]
    fn the_keyboards_own_repeat_changes_nothing() {
        let mut keys = Keys::new();
        keys.change(W, true);
        keys.read();
        keys.change(W, true);
        assert_eq!(reads(&mut keys, 2), [true, true]);
    }

    #[test]
    fn focus_loss_lets_go_of_everything_and_a_late_release_is_nothing() {
        let mut keys = Keys::new();
        keys.change(W, true);
        keys.read();
        keys.clear();
        assert!(keys.read().is_empty());
        keys.change(W, false);
        assert!(keys.read().is_empty());
        keys.change(W, true);
        assert!(keys.read().has(W));
    }

    fn only(code: u8) -> Bits {
        let mut bits = Bits::new();
        bits.set(code, true);
        bits
    }

    #[test]
    fn a_key_whose_release_was_lost_is_let_go_and_its_next_press_counts() {
        let mut keys = Keys::new();
        keys.change(W, true);
        keys.change(b'D', true);
        assert_eq!(reads(&mut keys, 2), [true, true]);
        assert!(keys.let_go_lost(only(W)).is_empty(), "once may be a message on its way");
        assert!(keys.read().has(W));
        assert_eq!(keys.let_go_lost(only(W)), only(W));
        assert_eq!(keys.read(), only(b'D'), "the other key stays");
        // The release after all, then a press.
        keys.change(W, false);
        keys.change(W, true);
        assert_eq!(reads(&mut keys, 2), [true, true]);
    }

    #[test]
    fn a_key_down_in_windows_or_pressed_anew_is_not_let_go() {
        let mut keys = Keys::new();
        keys.change(W, true);
        for up in [only(W), Bits::new(), only(W)] {
            assert!(keys.let_go_lost(up).is_empty(), "never twice running");
        }
        tap(&mut keys, b'D');
        keys.change(W, false);
        keys.change(W, true);
        assert!(keys.let_go_lost(only(W)).is_empty(), "another press than the one doubted");
        // Its release lost, and pressed again: doubted anew, not let go.
        keys.change(W, true);
        assert!(keys.let_go_lost(only(W)).is_empty());
        assert!(keys.read().has(W));
        keys.change(W, false);
        assert!(keys.let_go_lost(only(W)).is_empty(), "up here too");
    }

    #[test]
    fn a_lost_release_over_our_menu_does_not_bar_the_key() {
        let mut keys = Keys::new();
        keys.change(W, true);
        keys.block(true);
        keys.let_go_lost(only(W));
        keys.let_go_lost(only(W));
        keys.block(false);
        keys.change(W, true);
        assert!(keys.read().has(W));
    }

    #[test]
    fn while_blocked_the_title_sees_nothing_and_our_menu_everything() {
        let mut keys = Keys::new();
        keys.change(W, true);
        assert!(keys.read().has(W));
        keys.block(true);
        assert!(keys.read().is_empty());
        assert!(keys.read_menu().has(W));
        keys.change(0x1B, true);
        assert!(keys.read_menu().has(0x1B));
        // Still held when the menu closes: not a press of the title's.
        keys.block(false);
        assert!(keys.read().is_empty());
        keys.change(W, false);
        keys.change(0x1B, false);
        keys.change(W, true);
        assert_eq!(keys.read().iter().collect::<Vec<_>>(), [W]);
    }

    #[test]
    fn the_two_readers_do_not_take_each_others_presses() {
        let mut keys = Keys::new();
        tap(&mut keys, W);
        assert!(keys.read_menu().has(W));
        assert!(keys.read().has(W));
        assert!(keys.read_menu().is_empty());
    }
}

//! The keyboard and the mouse as the title's input device 0. The keys go to the title in its own
//! keyboard reading; the mouse, of which this build of the title reads nothing, as the events its
//! device update would send for it: that update has the calls still, and gives them zeros.

use std::time::{Duration, Instant};

use super::keyset::Bits;

/// The kinds of a source's event.
const PRESSED: u32 = 7;
const RELEASED: u32 = 11;
const MOVED: u32 = 3;

const MOUSE_LEFT: u32 = 0x1000;
/// Down with the left button.
const CURSOR_ACCEPT: u32 = 0x2002;
const WHEEL_UP: u32 = 0x1008;
const WHEEL_DOWN: u32 = 0x1009;
const MOUSE_X: u32 = 0x100A;
const MOUSE_Y: u32 = 0x100B;

/// The keyboard's number in the title's registry of devices.
pub(super) const KEYBOARD: u8 = 0;

/// The value of an axis for one count of the mouse.
const PER_COUNT: f32 = 1.0 / 127.0;

/// A source's event as the title lays it out.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Event {
    /// The source above the low byte, the device in it.
    source: u32,
    kind: u32,
    zero: u32,
    value: f32,
}

impl Event {
    fn of(source: u32, kind: u32, value: f32) -> Event {
        Event { source: source << 8 | u32::from(KEYBOARD), kind, zero: 0, value }
    }

    fn button(source: u32, on: bool) -> Event {
        if on { Event::of(source, PRESSED, 1.0) } else { Event::of(source, RELEASED, 0.0) }
    }
}

/// What this needs of the title's mapper.
pub(super) trait Mapper {
    /// The devices it listens to, 0xFF for none.
    fn listens_to(&self) -> [u8; 8];
    /// Whether the keyboard is in the registry.
    fn has_keyboard(&self) -> bool;
    fn listen(&self, device: u8);
    fn send(&self, event: Event);
}

/// Has the mapper listen to the keyboard when it does not (a new player's, or a new input
/// system's). Whether it does after.
pub(super) fn listen(mapper: &dyn Mapper) -> bool {
    if mapper.listens_to().contains(&KEYBOARD) {
        return true;
    }
    if !mapper.has_keyboard() {
        return false;
    }
    mapper.listen(KEYBOARD);
    let listens = mapper.listens_to().contains(&KEYBOARD);
    if listens {
        tracing::info!("native keys: the title's mapper listens to the keyboard");
    }
    listens
}

/// The mouse as the title was told of it last.
#[derive(Debug, Default)]
pub(super) struct Mouse {
    buttons: Bits,
    /// Motion right and down, the wheel up and down.
    axes: [f32; 4],
}

/// The mouse since the last update.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Moved {
    pub(super) buttons: Bits,
    /// The wheel's notch, up positive ([`Wheel::notch`]).
    pub(super) notches: i32,
    pub(super) by: (i32, i32),
}

/// The wheel's turn the title was not told of yet, 120 a notch, up positive.
#[derive(Debug, Default)]
pub(super) struct Wheel {
    turned: i32,
    /// The title was told of a notch last: now of the wheel at rest.
    rest: bool,
    turned_at: Option<Instant>,
    asked_at: Option<Instant>,
}

/// After so long without an update (a load) what waits is old.
const WHEEL_OLD: Duration = Duration::from_millis(500);
/// The most notches that wait: a quick spin's, not a long scroll's.
const WHEEL_WAITS: i32 = 8;

impl Wheel {
    pub(super) const fn new() -> Wheel {
        Wheel { turned: 0, rest: false, turned_at: None, asked_at: None }
    }

    /// The wheel turned. Turned back, what waited of the other way is dropped.
    pub(super) fn turn(&mut self, by: i32, now: Instant) {
        self.turned_at = Some(now);
        if self.turned.signum() == -by.signum() {
            self.turned = 0;
        }
        self.turned = self.turned.saturating_add(by).clamp(-WHEEL_WAITS * 120, WHEEL_WAITS * 120);
    }

    /// The notch of this update, 1, -1 or 0: after each one the wheel rests for an update, since
    /// notches in updates on end are one value that does not change, and so one press.
    /// Of what was turned while the title did not ask for [`WHEEL_OLD`], one notch is left if the
    /// wheel still turned just now, else none. (A slow frame rate alone makes none old.)
    pub(super) fn notch(&mut self, now: Instant) -> i32 {
        let old = |at: Option<Instant>| at.is_some_and(|at| now.saturating_duration_since(at) > WHEEL_OLD);
        if old(self.asked_at.replace(now)) {
            self.turned = if old(self.turned_at) { 0 } else { self.turned.clamp(-120, 120) };
        }
        if std::mem::take(&mut self.rest) || self.turned.abs() < 120 {
            return 0;
        }
        let notch = self.turned.signum();
        self.turned -= 120 * notch;
        self.rest = true;
        notch
    }

    /// What waits is dropped; a notch told of last is still followed by a rest.
    pub(super) fn drop_waiting(&mut self) {
        self.turned = 0;
    }
}

impl Mouse {
    /// Tells the mapper what changed, an axis' return to rest too.
    pub(super) fn update(&mut self, mapper: &dyn Mapper, now: Moved) {
        let changed = |new: Bits, old: Bits| new.without(old).iter();
        for (buttons, down) in [(changed(now.buttons, self.buttons), true), (changed(self.buttons, now.buttons), false)] {
            for button in buttons {
                mapper.send(Event::button(MOUSE_LEFT + u32::from(button), down));
                if button == 0 {
                    mapper.send(Event::button(CURSOR_ACCEPT, down));
                }
            }
        }
        self.buttons = now.buttons;
        let axes = [
            (MOUSE_X, now.by.0 as f32 * PER_COUNT),
            (MOUSE_Y, now.by.1 as f32 * PER_COUNT),
            (WHEEL_UP, now.notches.max(0) as f32),
            (WHEEL_DOWN, (-now.notches).max(0) as f32),
        ];
        for (was, (source, value)) in self.axes.iter_mut().zip(axes) {
            if std::mem::replace(was, value) != value {
                mapper.send(Event::of(source, MOVED, value));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Fake {
        slots: Cell<[u8; 8]>,
        there: bool,
        asked: Cell<u32>,
        sent: RefCell<Vec<(u32, u32, f32)>>,
    }

    impl Fake {
        fn new(slots: [u8; 8]) -> Fake {
            Fake { slots: Cell::new(slots), there: true, asked: Cell::new(0), sent: RefCell::new(Vec::new()) }
        }
        fn take(&self) -> Vec<(u32, u32, f32)> {
            self.sent.take()
        }
    }

    impl Mapper for Fake {
        fn listens_to(&self) -> [u8; 8] {
            self.slots.get()
        }
        fn has_keyboard(&self) -> bool {
            self.there
        }
        fn listen(&self, device: u8) {
            self.asked.set(self.asked.get() + 1);
            let mut slots = self.slots.get();
            if let Some(free) = slots.iter_mut().find(|s| **s == 0xFF) {
                *free = device;
            }
            self.slots.set(slots);
        }
        fn send(&self, event: Event) {
            assert_eq!(event.source & 0xFF, 0);
            self.sent.borrow_mut().push((event.source >> 8, event.kind, event.value));
        }
    }

    #[test]
    fn the_keyboard_is_subscribed_once_and_again_after_it_is_gone() {
        let title = Fake::new([1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
        assert!(listen(&title));
        assert!(listen(&title));
        assert_eq!(title.asked.get(), 1);
        title.slots.set([0xFF; 8]);
        assert!(listen(&title));
        assert_eq!(title.asked.get(), 2);
    }

    #[test]
    fn no_keyboard_in_the_registry_or_no_free_slot_is_not_listening() {
        let title = Fake { there: false, ..Fake::new([0xFF; 8]) };
        assert!(!listen(&title));
        assert_eq!(title.asked.get(), 0);
        assert!(!listen(&Fake::new([1, 2, 3, 4, 5, 6, 7, 8])));
    }

    fn buttons(codes: &[u8]) -> Moved {
        let mut moved = Moved::default();
        for &code in codes {
            moved.buttons.set(code, true);
        }
        moved
    }

    #[test]
    fn a_button_is_an_event_down_and_one_up() {
        let (title, mut mouse) = (Fake::new([0; 8]), Mouse::default());
        mouse.update(&title, buttons(&[0]));
        mouse.update(&title, buttons(&[0, 1]));
        mouse.update(&title, buttons(&[1]));
        mouse.update(&title, buttons(&[1]));
        assert_eq!(
            title.take(),
            [(0x1000, 7, 1.0), (0x2002, 7, 1.0), (0x1001, 7, 1.0), (0x1000, 11, 0.0), (0x2002, 11, 0.0)]
        );
    }

    #[test]
    fn the_wheel_is_two_axes_that_rest_after_a_turn() {
        let (title, mut mouse) = (Fake::new([0; 8]), Mouse::default());
        for notches in [2, 0, 0, -1, 0] {
            mouse.update(&title, Moved { notches, ..Moved::default() });
        }
        assert_eq!(title.take(), [(0x1008, 3, 2.0), (0x1008, 3, 0.0), (0x1009, 3, 1.0), (0x1009, 3, 0.0)]);
    }

    /// The presses of wheel up and of wheel down the title is told of in `updates` updates.
    fn presses(wheel: &mut Wheel, updates: usize) -> (usize, usize) {
        let now = Instant::now();
        let (title, mut mouse) = (Fake::new([0; 8]), Mouse::default());
        for _ in 0..updates {
            mouse.update(&title, Moved { notches: wheel.notch(now), ..Moved::default() });
        }
        let sent = title.take();
        let of = |source| sent.iter().filter(|e| e.0 == source && e.2 == 1.0).count();
        assert_eq!(sent.len(), 2 * (of(WHEEL_UP) + of(WHEEL_DOWN)), "each has its rest");
        (of(WHEEL_UP), of(WHEEL_DOWN))
    }

    #[test]
    fn each_notch_is_a_press_of_its_own() {
        let (now, mut wheel) = (Instant::now(), Wheel::new());
        wheel.turn(3 * 120, now);
        assert_eq!(presses(&mut wheel, 10), (3, 0), "three in one update");
        let given: Vec<i32> = (0..6)
            .map(|update| {
                wheel.turn(if update < 2 { -120 } else { 0 }, now);
                wheel.notch(now)
            })
            .collect();
        assert_eq!(given, [-1, 0, -1, 0, 0, 0], "two in updates on end");
    }

    #[test]
    fn at_most_eight_notches_wait_and_none_once_the_wheel_turns_back() {
        let (now, mut wheel) = (Instant::now(), Wheel::new());
        wheel.turn(50 * 120, now);
        assert_eq!(presses(&mut wheel, 100), (8, 0));
        wheel.turn(5 * 120, now);
        wheel.turn(-120, now);
        assert_eq!(presses(&mut wheel, 100), (0, 1));
        wheel.turn(5 * 120, now);
        wheel.drop_waiting();
        assert_eq!(presses(&mut wheel, 100), (0, 0));
    }

    #[test]
    fn notches_turned_while_the_title_did_not_ask_are_old() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let given = |wheel: &mut Wheel, from: u64, step: u64| (0..20).map(|n| wheel.notch(at(from + n * step))).sum::<i32>();
        let mut wheel = Wheel::new();
        assert_eq!(wheel.notch(at(0)), 0);
        wheel.turn(5 * 120, at(100));
        assert_eq!(given(&mut wheel, 5_000, 16), 0, "turned early in a load");
        wheel.turn(5 * 120, at(9_900));
        assert_eq!(given(&mut wheel, 10_000, 16), 1, "turned at the end of a hitch");
        wheel.turn(8 * 120, at(10_400));
        assert_eq!(given(&mut wheel, 10_410, 100), 8, "ten frames a second");
    }

    #[test]
    fn a_part_of_a_notch_waits_for_the_rest_of_it() {
        let (now, mut wheel) = (Instant::now(), Wheel::new());
        for _ in 0..3 {
            wheel.turn(30, now);
            assert_eq!(wheel.notch(now), 0);
        }
        wheel.turn(30, now);
        assert_eq!([wheel.notch(now), wheel.notch(now), wheel.notch(now)], [1, 0, 0]);
    }

    #[test]
    fn a_notch_after_the_waiting_ones_are_dropped_still_comes_after_a_rest() {
        let (now, mut wheel) = (Instant::now(), Wheel::new());
        wheel.turn(120, now);
        assert_eq!(wheel.notch(now), 1);
        wheel.drop_waiting();
        wheel.turn(120, now);
        assert_eq!([wheel.notch(now), wheel.notch(now)], [0, 1]);
    }

    #[test]
    fn motion_ends_with_a_rest() {
        let (title, mut mouse) = (Fake::new([0; 8]), Mouse::default());
        mouse.update(&title, Moved { by: (254, 0), ..Moved::default() });
        mouse.update(&title, Moved::default());
        mouse.update(&title, Moved::default());
        assert_eq!(title.take(), [(0x100A, 3, 2.0), (0x100A, 3, 0.0)]);
    }
}

//! Kept shadow maps for lamps that carry the title's mark "moving" and stand still
//! (`LARP_LAMP_MAPS=1`, off by default).
//!
//! The title keeps a shadow map of the unmoving things round each lamp and draws only the moving
//! ones on top, every frame. It draws the kept map again when those things or the lamp change. A
//! lamp marked "moving" (a cutscene's, one that is carried) is left out of this: all its light
//! falls on is drawn in every frame, also while it hangs still.
//!
//! Here such a lamp that has stood still for some updates of the title's shadow manager is told
//! to be an unmarked one, at the four calls that decide on the kept map and nowhere else. From
//! there on the title's own rules hold, its compare of lamp and kept map among them. The first
//! update that finds the lamp elsewhere sees the mark again.
//!
//! - Only lamps that throw shadows of unmoving and of moving things. The title makes one new kept
//!   map a frame for lamps with unmoving things alone and takes the slot of those past it.
//! - The wait has a second use: what is drawn into a kept map stays, and so does what is missing
//!   there because its pipeline was still being made.
//! - A lamp without a kept map of its size gets one only where that size and the smallest have an
//!   entry to give, and one lamp an update. The title has few large ones: the log counts the other
//!   lamps that got a smaller map while such a lamp held one of their size.
//!
//! `apps/larp` `lampmaps` places the calls and reads the title's data; here are the choice and the
//! counts.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The updates a lamp stands still before it gets a kept map, unless `LARP_LAMP_MAPS` says more
/// than 1.
const WAIT: u32 = 30;
/// The updates between two log lines.
const LINE_EVERY: u32 = 600;
/// A lamp not seen for so many updates is forgotten.
const FORGOTTEN: u32 = 120;

fn wait_from(value: Option<&str>) -> Option<u32> {
    match value?.trim().parse().ok()? {
        1 => Some(WAIT),
        n @ 2..=600 => Some(n),
        _ => None,
    }
}

/// The wait in updates, or `None` with the switch off.
pub fn wait() -> Option<u32> {
    static AT: OnceLock<Option<u32>> = OnceLock::new();
    *AT.get_or_init(|| {
        let value = std::env::var("LARP_LAMP_MAPS").ok();
        let wait = wait_from(value.as_deref());
        if let Some(v) = value.filter(|v| wait.is_none() && !matches!(v.trim(), "" | "0")) {
            tracing::warn!("lamps' kept shadow maps: LARP_LAMP_MAPS={v:?} is not known (0, 1, or 2 to 600 updates): as the title's");
        }
        wait
    })
}

/// All that a lamp's shadow map depends on, bit for bit: place, axis, tangent, cone, reach, kind.
pub type Figures = [u32; 16];

/// A lamp marked "moving", as the gather of an update meets it.
#[derive(Clone, Copy, Debug)]
pub struct Lamp {
    pub key: u64,
    pub figures: Figures,
    /// It throws shadows of unmoving things, and of moving ones.
    pub unmoving: bool,
    pub moving: bool,
}

#[derive(Clone, Copy, Debug)]
struct Seen {
    figures: Figures,
    /// The updates since they changed.
    still: u32,
    update: u32,
    /// Told to be an unmarked lamp in that update.
    told: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    updates: u32,
    marked: u64,
    told: u64,
    /// Lamps that got a kept map, and that moved while they had one.
    given: u64,
    moved: u64,
    /// Times a lamp with a slot had to wait for an entry, or for another lamp's turn.
    waited: u64,
    /// Lamps with shadows of unmoving things alone.
    unmoving_only: u64,
    slots: Slots,
}

/// The slots of an update that draw a map with unmoving things, by why these are drawn whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Slots {
    /// From their kept map.
    pub kept: u64,
    /// Whole: no kept map, or one the lamp has moved away from (or that is new).
    pub without: u64,
    pub changed: u64,
    /// Of other lamps: with a map smaller than their size, while a lamp told to be an unmarked one
    /// holds one of that size.
    pub smaller: u64,
}

#[derive(Default)]
struct Lamps {
    update: u32,
    seen: HashMap<u64, Seen>,
    /// This update's turn to give a kept map is still there.
    turn: bool,
    counts: Counts,
}

impl Lamps {
    fn begin(&mut self) {
        self.update = self.update.wrapping_add(1);
        self.turn = true;
        self.counts.updates += 1;
        if self.update % FORGOTTEN == 0 {
            let now = self.update;
            self.seen.retain(|_, s| now.wrapping_sub(s.update) < FORGOTTEN);
        }
    }

    /// Whether the marked `lamp` is told to be an unmarked one in this update.
    fn stands_still(&mut self, lamp: &Lamp, wait: u32) -> bool {
        self.counts.marked += 1;
        if !lamp.unmoving || lamp.key == 0 {
            return false;
        }
        if !lamp.moving {
            self.counts.unmoving_only += 1;
            return false;
        }
        let update = self.update;
        let new = Seen { figures: lamp.figures, still: 0, update, told: false };
        let Some(s) = self.seen.get_mut(&lamp.key) else {
            self.seen.insert(lamp.key, new);
            return false;
        };
        let same = s.figures == lamp.figures;
        let gap = update.wrapping_sub(s.update);
        // The same lamp met twice in one update: the first answer holds.
        if same && gap == 0 {
            return s.told;
        }
        if !same || gap > 1 {
            self.counts.moved += u64::from(s.told && !same);
            *s = new;
            return false;
        }
        s.still = s.still.saturating_add(1);
        s.update = update;
        s.told = false;
        if s.still < wait {
            return false;
        }
        s.told = true;
        self.counts.told += 1;
        true
    }

    /// Whether the lamp of `key`, which has a slot, may have a kept map: it `has` one that stays its
    /// own, or there is `room` for a new one.
    fn may_keep(&mut self, key: u64, has: bool, room: bool) -> bool {
        if !self.told(key) {
            return false;
        }
        if !has {
            if !self.turn || !room {
                self.counts.waited += 1;
                return false;
            }
            self.turn = false;
            self.counts.given += 1;
        }
        true
    }

    fn told(&self, key: u64) -> bool {
        self.seen.get(&key).is_some_and(|s| s.told && s.update == self.update)
    }

    fn end(&mut self, slots: Slots) -> Option<String> {
        let c = &mut self.counts;
        c.slots.kept += slots.kept;
        c.slots.without += slots.without;
        c.slots.changed += slots.changed;
        c.slots.smaller += slots.smaller;
        (c.updates >= LINE_EVERY).then(|| line(&std::mem::take(c)))
    }
}

fn line(c: &Counts) -> String {
    let per = |n: u64| n as f64 / f64::from(c.updates.max(1));
    format!(
        "lamps' kept shadow maps (LARP_LAMP_MAPS) over {} updates, per update: marked moving {:.2}, of them standing still and \
         kept {:.2}, with unmoving things alone {:.2}; in all {} got a kept map, {} moved away from theirs, {} waited for an \
         entry; slots with unmoving things: from a kept map {:.2}, drawn whole without one {:.2}, drawn whole because the lamp \
         changed {:.2}; other lamps on a smaller map while one of these held theirs {:.2} ({} in all)",
        c.updates,
        per(c.marked),
        per(c.told),
        per(c.unmoving_only),
        c.given,
        c.moved,
        c.waited,
        per(c.slots.kept),
        per(c.slots.without),
        per(c.slots.changed),
        per(c.slots.smaller),
        c.slots.smaller,
    )
}

/// One of the title's kept maps: whose it is (0 nobody's) and the updates since its lamp was seen.
#[derive(Clone, Copy, Debug, Default)]
pub struct Entry {
    pub key: u64,
    pub unseen: u16,
}

/// The size (3 large, 2 middle, 1 small) of the title's kept map number `map`. `sizes` are how many
/// it has of the large ones, which come first, and of the middle ones, which follow.
pub fn size_of(map: usize, sizes: [u16; 2]) -> u8 {
    let large = usize::from(sizes[0]);
    match map {
        m if m < large => 3,
        m if m < large + usize::from(sizes[1]) => 2,
        _ => 1,
    }
}

/// Whether map number `map` (negative: none) is still the lamp's of `key` and of `size`. Where not,
/// the title drops the number and looks for another.
pub fn is_its_own(entries: &[Entry], sizes: [u16; 2], map: i32, key: u64, size: u8) -> bool {
    usize::try_from(map).ok().is_some_and(|m| entries.get(m).is_some_and(|e| e.key == key) && size_of(m, sizes) == size)
}

/// Whether `size` has an entry the title can give without taking one from a lamp in view, and the
/// smallest too, which it goes down to.
pub fn room(entries: &[Entry], sizes: [u16; 2], size: u8) -> bool {
    let free = |of: u8| entries.iter().enumerate().any(|(m, e)| size_of(m, sizes) == of && (e.key == 0 || e.unseen != 0));
    free(size) && free(1)
}

/// Whether a lamp meant for `size` that has map number `map` went down because one of the maps of
/// its size is held by a lamp `told` picks out.
pub fn pushed_down(entries: &[Entry], sizes: [u16; 2], map: usize, size: u8, told: impl Fn(u64) -> bool) -> bool {
    size_of(map, sizes) < size && entries.iter().enumerate().any(|(m, e)| size_of(m, sizes) == size && e.key != 0 && told(e.key))
}

static LAMPS: Mutex<Option<Lamps>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Lamps) -> R) -> R {
    f(LAMPS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Lamps::default))
}

/// Before an update of the title's shadow manager.
pub fn begin() {
    with(Lamps::begin);
}

/// Whether the marked `lamp` is told to be an unmarked one in this update.
pub fn stands_still(lamp: &Lamp) -> bool {
    wait().is_some_and(|wait| with(|l| l.stands_still(lamp, wait)))
}

/// Whether the lamp of `key`, which has a slot, may have a kept map in this update: it `has` one
/// that stays its own ([`is_its_own`]), or there is [`room`] for a new one.
pub fn may_keep(key: u64, has: bool, room: bool) -> bool {
    with(|l| l.may_keep(key, has, room))
}

/// Whether the lamp of `key` was told so in this update.
pub fn told(key: u64) -> bool {
    with(|l| l.told(key))
}

/// After the update, with its slots.
pub fn end(slots: Slots) {
    if let Some(line) = with(|l| l.end(slots)) {
        tracing::info!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAMP: Lamp = Lamp { key: 7, figures: [1; 16], unmoving: true, moving: true };

    fn update(l: &mut Lamps, lamp: &Lamp) -> bool {
        l.begin();
        l.stands_still(lamp, 3)
    }

    #[test]
    fn a_lamp_is_kept_once_it_has_stood_still() {
        let mut l = Lamps::default();
        assert_eq!([0; 5].map(|_| update(&mut l, &LAMP)), [false, false, false, true, true]);
        assert!(l.told(7) && !l.told(8));
        // Met again in the same update: the same answer.
        assert!(l.stands_still(&LAMP, 3));
        assert_eq!(l.counts.told, 2);
        l.begin();
        assert!(!l.told(7), "not yet asked in this update");
    }

    #[test]
    fn one_figure_moved_or_an_update_missed_begins_the_wait_again() {
        for which in 0..16 {
            let mut l = Lamps::default();
            for _ in 0..4 {
                update(&mut l, &LAMP);
            }
            let mut moved = LAMP;
            moved.figures[which] = 2;
            assert_eq!([0; 4].map(|_| update(&mut l, &moved)), [false, false, false, true], "{which}");
            assert_eq!(l.counts.moved, 1);
        }
        let mut l = Lamps::default();
        for _ in 0..4 {
            update(&mut l, &LAMP);
        }
        l.begin();
        assert!(!update(&mut l, &LAMP));
        assert_eq!(l.counts.moved, 0);
    }

    #[test]
    fn a_new_kept_map_waits_for_room_and_its_turn() {
        let mut l = Lamps::default();
        let other = Lamp { key: 8, ..LAMP };
        for i in 0..4 {
            l.begin();
            assert_eq!([l.stands_still(&LAMP, 3), l.stands_still(&other, 3)], [i == 3; 2]);
        }
        assert!(!l.may_keep(7, false, false) && l.may_keep(8, true, false), "no room for a new one");
        l.begin();
        assert!(!l.may_keep(7, false, true), "not yet asked in this update");
        assert!(l.stands_still(&LAMP, 3) && l.stands_still(&other, 3));
        assert!(l.may_keep(8, false, true) && !l.may_keep(7, false, true) && l.may_keep(7, true, true), "one new one an update");
        assert_eq!((l.counts.given, l.counts.waited), (1, 2));
    }

    #[test]
    fn lamps_without_both_kinds_of_shadow_are_the_titles() {
        let mut l = Lamps::default();
        for lamp in [Lamp { moving: false, ..LAMP }, Lamp { unmoving: false, ..LAMP }, Lamp { key: 0, ..LAMP }] {
            assert!((0..9).all(|_| !update(&mut l, &lamp)));
        }
        assert_eq!((l.counts.marked, l.counts.unmoving_only), (27, 9));
    }

    /// Two large maps, three middle ones, three small.
    const SIZES: [u16; 2] = [2, 3];

    #[test]
    fn a_new_map_needs_an_entry_of_its_size_and_a_small_one() {
        assert_eq!([0, 1, 2, 4, 5, 7].map(|m| size_of(m, SIZES)), [3, 3, 2, 2, 1, 1]);
        let mut e = [Entry { key: 5, unseen: 0 }; 8];
        e[1] = Entry::default();
        assert!(!room(&e, SIZES, 3), "no small one");
        e[7].unseen = 1;
        assert_eq!([3, 2, 1].map(|size| room(&e, SIZES, size)), [true, false, true]);
    }

    #[test]
    fn a_map_number_counts_only_while_the_map_is_the_lamps_and_of_its_size() {
        let mut e = [Entry::default(); 8];
        e[3].key = 9;
        let own = |map, key, size| is_its_own(&e, SIZES, map, key, size);
        assert!(own(3, 9, 2));
        assert!(!own(3, 9, 3) && !own(3, 9, 1), "its size changed");
        assert!(!own(3, 8, 2) && !own(2, 9, 2), "another lamp's, or nobody's");
        assert!(!own(-1, 9, 2) && !own(8, 9, 1));
    }

    #[test]
    fn a_lamp_is_pushed_down_only_by_a_marked_one_on_its_size() {
        let mut e = [Entry { key: 5, unseen: 0 }; 8];
        e[1].key = 9;
        let pushed = |map, size| pushed_down(&e, SIZES, map, size, |key| key == 9);
        assert!(pushed(2, 3) && pushed(6, 3));
        assert!(!pushed(0, 3), "has its size");
        assert!(!pushed(6, 2), "unmarked ones hold that size");
    }

    #[test]
    fn a_line_after_enough_updates_and_the_counts_begin_again() {
        let mut l = Lamps::default();
        for i in 1..=LINE_EVERY {
            update(&mut l, &LAMP);
            let line = l.end(Slots { kept: 1, without: 2, changed: 0, smaller: 1 });
            assert_eq!(line.is_some(), i == LINE_EVERY);
            if let Some(line) = line {
                assert!(line.contains("over 600 updates") && line.contains("kept map 1.00, drawn whole without one 2.00") && line.contains("(600 in all)"), "{line}");
            }
        }
        assert_eq!(l.counts, Counts::default());
    }

    #[test]
    fn the_switch() {
        assert_eq!([None, Some("0"), Some(""), Some("no"), Some("601")].map(wait_from), [None; 5]);
        assert_eq!([Some("1"), Some(" 2 "), Some("600")].map(wait_from), [Some(30), Some(2), Some(600)]);
    }
}

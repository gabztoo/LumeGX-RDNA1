//! Loads the title asks for while its loader is full, for the log: how long until the first try.
//!
//! The loader takes a bounded number of loads. With as many in it the title drops the requests it was
//! about to hand over and makes them again at its next update. Such a request has had no try yet, so
//! nothing that goes by a load's refusals knows it: not its age ([`super::LATE`]), not the waits by kind.
//!
//! It is counted from the first hand-over that finds the loader full with it in the lists. (One that is
//! left over at a hand-over the loader still had some room at is seen at the next.) Costs one walk over
//! the requests, and only at a hand-over with the loader full, under the lock for [`PART`] of them at a
//! time; a load's own way asks whether any is
//! known, under the lock it takes anyway, and the clock only where it is one of them.

use super::clips::NUMBER;
use super::totals::Total;
use super::*;

/// Held back so long is said.
const LONG_BACK: Duration = Duration::from_secs(1);
/// Not asked for in this time: what comes after is another request. (The title asks at every update.)
const GAP: Duration = Duration::from_secs(1);
/// The most that are known at once: twice what the title keeps ready in one of its lanes.
const MOST: usize = 4096;
/// Those not asked for any more are looked for among them at most this often, and only for want of room.
const SWEEP: Duration = Duration::from_secs(1);
/// How many requests are gone through under one hold of the lock: refused loads take it too.
const PART: usize = 128;

struct Back {
    store: u8,
    animation: bool,
    since: Instant,
    seen: Instant,
}

/// With what is known of the loads ([`Known`]), under its lock.
#[derive(Default)]
pub(super) struct Held {
    back: std::collections::HashMap<u32, Back>,
    /// All since the start, by store.
    all: BTreeMap<u8, Total>,
    swept: Option<Instant>,
    /// Requests there was no room for, at each hand-over anew.
    not_followed: u64,
    #[cfg(test)]
    sweeps: u32,
}

/// Since the animations' line was last said: how many began to be held back, how many of them got to
/// [`LONG_BACK`], the longest, in ms over the store's eight bits, and that of an animation in ms.
static RECENT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The above for the line: the third as seconds and the store.
pub(super) struct Recent {
    pub(super) held: u64,
    pub(super) long: u64,
    pub(super) longest_s: f64,
    pub(super) store: u8,
    pub(super) animation_s: f64,
}

/// Whether one was held back for long since the last line, or still is.
pub(super) fn any_long() -> bool {
    u128::from(RECENT[2].load(Relaxed) >> 8) >= LONG_BACK.as_millis()
}

pub(super) fn recent() -> Recent {
    let [held, long, longest, animation] = std::array::from_fn(|i| RECENT[i].swap(0, Relaxed));
    let (longest_s, animation_s) = ((longest >> 8) as f64 / 1e3, animation as f64 / 1e3);
    Recent { held, long, longest_s, store: longest as u8, animation_s }
}

impl Back {
    /// It is held back for `long` now, or was when it `came`; [`Total::goes_on`] knows it up to its last
    /// request.
    fn goes_on(&self, all: &mut BTreeMap<u8, Total>, long: Duration, came: bool) {
        let before = self.seen.duration_since(self.since);
        all.entry(self.store).or_default().goes_on(before, long, came);
        let ms = long.as_millis() as u64;
        RECENT[1].fetch_add(u64::from(before < LONG_BACK && long >= LONG_BACK), Relaxed);
        RECENT[2].fetch_max(ms << 8 | u64::from(self.store), Relaxed);
        if self.animation {
            RECENT[3].fetch_max(ms, Relaxed);
        }
    }
}

impl Held {
    /// The load `id` is asked for at `now` and the loader is full; `store` looks its store up.
    fn asked(&mut self, id: u32, animation: bool, now: Instant, store: impl FnOnce() -> u8) {
        if let Some(b) = self.back.get_mut(&id) {
            if now.duration_since(b.seen) >= GAP {
                *b = Back { store: b.store, animation, since: now, seen: now };
                let store = b.store;
                self.begins(store);
                return;
            }
            // (What is short is counted as it ends.)
            let long = now.duration_since(b.since);
            if long >= LONG_BACK {
                b.goes_on(&mut self.all, long, false);
            }
            b.seen = now;
            return;
        }
        if self.back.len() >= MOST && self.swept.is_none_or(|at| now.duration_since(at) >= SWEEP) {
            self.swept = Some(now);
            self.back.retain(|_, b| now.duration_since(b.seen) < GAP);
            #[cfg(test)]
            {
                self.sweeps += 1;
            }
        }
        if self.back.len() >= MOST {
            self.not_followed += 1;
            return;
        }
        let store = store();
        self.back.insert(id, Back { store, animation, since: now, seen: now });
        self.begins(store);
    }

    fn age(&self, id: u32, now: Instant) -> Duration {
        let b = self.back.get(&id).filter(|b| now.duration_since(b.seen) < GAP);
        b.map_or(Duration::ZERO, |b| now.duration_since(b.since))
    }

    fn begins(&mut self, store: u8) {
        self.all.entry(store).or_default().waited += 1;
        RECENT[0].fetch_add(1, Relaxed);
    }

    /// The loader tries the load `id` for the first time, or again.
    pub(super) fn tried(&mut self, id: u32) {
        if self.back.is_empty() {
            return;
        }
        if let Some(b) = self.back.remove(&(id & NUMBER)) {
            self.ends(&b, Instant::now());
        }
    }

    /// How many are held back at `now`: those no longer asked for stay known until room is wanted.
    fn waiting(&self, now: Instant) -> usize {
        self.back.values().filter(|b| now.duration_since(b.seen) < GAP).count()
    }

    fn ends(&mut self, b: &Back, now: Instant) {
        // Long not asked for: it was not held back up to now.
        let to = if now.duration_since(b.seen) < GAP { now } else { b.seen };
        b.goes_on(&mut self.all, to.duration_since(b.since), true);
    }
}

/// The title is about to hand its requests over at `now`, with its loader full.
///
/// # Safety
/// As [`before_issue`].
pub(super) unsafe fn before_issue(manager: *const u8, now: Instant) -> Duration {
    let mut asked = Vec::new();
    // SAFETY: the lists the title is about to read, on this thread, as in [`keep_needed`].
    unsafe {
        let lists = manager.add(LISTS).cast::<u32>().read_unaligned() as usize;
        let first = manager.add(LIST_AT).cast::<*const u8>().read_unaligned();
        for i in 0..lists {
            let list = first.add(i * LIST_SIZE);
            let n = list.add(LIST_COUNT).cast::<u32>().read_unaligned() as usize;
            if n == 0 {
                continue;
            }
            let requests = list.add(LIST_REQUESTS).cast::<*const u8>().read_unaligned();
            for r in (0..n).map(|r| requests.add(r * REQUEST)) {
                let id = r.cast::<u32>().read_unaligned() & NUMBER;
                let animation = ANIMATIONS.contains(&r.add(REQUEST_SOURCE).cast::<u16>().read_unaligned());
                asked.push((id, animation));
            }
        }
    }
    left(&asked, now).into_iter().max().unwrap_or_default()
}

/// These, numbers and whether for an animation, are not handed over at `now`: for how long each is held
/// back so far.
pub(super) fn left(asked: &[(u32, bool)], now: Instant) -> Vec<Duration> {
    let mut ages = Vec::with_capacity(asked.len());
    for part in asked.chunks(PART) {
        let mut k = known();
        for &(id, animation) in part {
            k.held.asked(id, animation, now, || store_of(id));
            ages.push(k.held.age(id, now));
        }
    }
    ages
}

/// For how long each of these is held back at `now`, if it is.
pub(super) fn ages(ids: impl Iterator<Item = u32>, now: Instant) -> Vec<Duration> {
    let k = known();
    ids.map(|id| k.held.age(id, now)).collect()
}

/// The run ends: what was held back in it, by kind. (Not where the lock is held: that thread may be gone.)
pub(in super::super) fn at_end() {
    let Some(known) = KNOWN.get().and_then(|k| k.try_lock().ok()) else { return };
    let (all, waiting, not_followed) = (known.held.all.clone(), known.held.waiting(Instant::now()), known.held.not_followed);
    drop(known);
    if all.is_empty() {
        return;
    }
    let mut all: Vec<_> = all.into_iter().collect();
    all.sort_by_key(|(_, t)| std::cmp::Reverse((t.long, t.longest)));
    let kinds = all.iter().map(|(store, t)| {
        format!("{} {}/{}/{:.2}", index_name(*store), t.waited, t.long, t.longest.as_secs_f64())
    });
    let kinds = kinds.collect::<Vec<_>>().join(", ");
    tracing::info!(
        kinds,
        waiting,
        not_followed,
        "loads held back by the game's full loader before their first try, in the whole run (kinds: how many, how many of \
         them for a second or more, the longest in seconds; not_followed: requests past the {MOST} known at once, counted \
         at each hand-over)"
    );
}

/// Nothing of another test's lines.
#[cfg(test)]
pub(super) fn clear() {
    RECENT.iter().for_each(|n| n.store(0, Relaxed));
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Manager, full, try_load};
    use super::*;

    const UPDATE: Duration = Duration::from_millis(20);

    /// From the first request at a full loader to the first try, once for each second passed; one that is
    /// asked for again after a gap begins anew.
    #[test]
    fn a_load_is_counted_from_its_request() {
        let _serial = full();
        let (start, mut h) = (Instant::now(), Held::default());
        let at = |n: u32| start + UPDATE * n;
        for n in 0..=100 {
            h.asked(7, true, at(n), || if n == 0 { 3 } else { panic!("looked up once") });
            if n % 60 == 0 {
                h.asked(8, false, at(n), || 4);
            }
        }
        assert_eq!((h.all[&3].waited, h.all[&3].long, h.all[&3].longest), (1, 1, UPDATE * 100));
        assert_eq!((h.all[&4].waited, h.all[&4].long), (2, 0), "gone between");
        let b = h.back.remove(&7).unwrap();
        h.ends(&b, at(110));
        assert_eq!((h.all[&3].long, h.all[&3].longest, h.all[&3].all), (1, UPDATE * 110, UPDATE * 110));
        // Tried long after it was last held back: up to then.
        let b = h.back.remove(&8).unwrap();
        h.ends(&b, at(60) + GAP * 9);
        assert_eq!(h.all[&4].longest, Duration::ZERO);
        let r = recent();
        assert_eq!((r.held, r.long, r.store), (3, 1, 3));
        assert_eq!((r.longest_s, r.animation_s), (2.2, 2.2));
        assert!(!any_long());
    }

    #[test]
    fn no_more_than_the_most_are_known_and_old_ones_make_room() {
        let _serial = full();
        let (start, mut h) = (Instant::now(), Held::default());
        for id in 0..MOST as u32 + 10 {
            h.asked(id, false, start, || 1);
        }
        assert_eq!((h.back.len(), h.all[&1].waited), (MOST, MOST as u64));
        h.asked(MOST as u32 + 5, false, start + GAP, || 1);
        assert_eq!((h.back.len(), h.not_followed), (1, 10));
    }

    /// A title that asks for more than are known: the known ones are gone through once a second, not for
    /// each request there is no room for.
    #[test]
    fn a_full_table_is_swept_once_a_second() {
        let _serial = full();
        let (start, mut h) = (Instant::now(), Held::default());
        let mut hand_over = |n: u32| {
            for id in 0..MOST as u32 + 1024 {
                h.asked(id, false, start + UPDATE * n, || 1);
            }
            (h.back.len(), h.sweeps, h.not_followed)
        };
        assert_eq!(hand_over(0), (MOST, 1, 1024));
        for n in 1..50 {
            assert_eq!(hand_over(n), (MOST, 1, 1024 * u64::from(n + 1)));
        }
        assert_eq!(hand_over(50), (MOST, 2, 1024 * 51));
        // One known that comes back after a gap needs no room.
        h.asked(0, false, start + UPDATE * 50 + GAP, || panic!("looked up once"));
        assert_eq!((h.back.len(), h.sweeps, h.all[&1].waited), (MOST, 2, MOST as u64 + 1));
        assert_eq!(h.waiting(start + UPDATE * 50 + GAP), 1, "the others are known and not asked for any more");
    }

    /// All of a long list, over several holds of the lock.
    #[test]
    fn a_long_list_is_gone_through_in_parts() {
        let _serial = full();
        let many = [6u16; 2 * PART + 7];
        Manager::new(0, 512, &[&many]).issue();
        assert_eq!(known().held.back.len(), many.len());
    }

    /// At a hand-over with room nothing is noted; at a full loader every request is, also one that no
    /// loan and no refusal knows, until its first try.
    #[test]
    fn a_full_loaders_requests_have_an_age_before_their_first_try() {
        let _serial = full();
        Manager::new(0, 511, &[&[6, 17]]).issue();
        assert!(known().held.back.is_empty());
        let mut m = Manager::new(0, 512, &[&[6, 17], &[], &[2]]);
        m.issue();
        m.issue();
        {
            let k = known();
            assert_eq!(k.held.back.len(), 2, "the numbers are 0 and 1, the third is 0 too");
            assert!(k.held.back[&1].animation && !k.held.back[&0].animation);
            assert!(k.waits.is_empty(), "never tried");
        }
        assert!(!try_load(0xF000_0001, 17, 1 << 20), "refused: held back no more, it waits for memory");
        let k = known();
        assert!(!k.held.back.contains_key(&1) && k.held.back.contains_key(&0));
        assert_eq!(k.waits.len(), 1);
        assert_eq!(k.held.all.values().map(|t| t.waited).sum::<u64>(), 2);
    }
}

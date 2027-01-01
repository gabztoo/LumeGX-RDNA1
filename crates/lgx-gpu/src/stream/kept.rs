//! Kept textures: a texture the title gave back stays on the card under the name of its content, so the same levels
//! asked again need no read, no staging and no upload. Off unless `LGX_KEPT_MB` is set.
//!
//! A name is the content (the title's file path hash and index in the file) and the first level held; the
//! description must match too. Never an address: the title puts other textures at the same ones (spec X-2).
//!
//! An entry has users (handles that show it, or will) and is idle with none. Only idle ones count against the cap and
//! only they are dropped, the longest idle first: past the cap, or while the card has no room for new images
//! ([`Store::look`]).
//! A texture is served once the card has been given its writes (`ready`), and kept only if whole and in card memory
//! (`measure`).
//!
//! The store is a leaf under a handle shard's lock: it calls nothing but its two functions. What it lets go is put in
//! the caller's `gone`, dropped after the locks.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

/// How long dropped bytes count as on their way out: the card's use falls only once their last use retires and an
/// emptied block has aged (`mem::heap::KEEP_EMPTY`), and dropping again before then would empty the store.
pub const GOING: Duration = Duration::from_secs(3);

/// The card's state, for [`Store::look`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    /// Bytes the card is past the point where its image heap may still grow (0: it may).
    pub over: u64,
    /// Bytes free inside the image heap's card blocks: new images go there with no growth.
    pub free: u64,
}

/// What Windows is to have left to give out (memory and page file). Card memory counts against it whole.
pub const COMMIT_LEFT: u64 = 6 << 30;

impl Room {
    /// The same with `left` bytes of commit left: short of [`COMMIT_LEFT`], idle textures go for that too. Gaps in the
    /// heap's blocks are no help then, as a block counts whole.
    pub fn with_commit(self, left: u64) -> Room {
        let short = COMMIT_LEFT.saturating_sub(left);
        if short > self.over { Room { over: short, free: 0 } } else { self }
    }
}

/// The commit left in the system now; none if it cannot be told.
pub fn commit_left() -> Option<u64> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a local of the size it says.
    unsafe { GlobalMemoryStatusEx(&mut m) }.ok().map(|()| m.ullAvailPageFile)
}

/// A texture's content but its first level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Content {
    pub path: u32,
    pub index: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Name {
    pub content: Content,
    pub first: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Idle textures now, their bytes, and the most bytes they may hold.
    pub idle: u64,
    pub idle_bytes: u64,
    pub limit: u64,
    /// Asked and served: from an idle texture, from one another handle shows.
    pub from_idle: u64,
    pub from_shown: u64,
    /// Asked and not served: no such name, another description, not whole or not on the card yet.
    pub unknown: u64,
    pub other_desc: u64,
    pub not_ready: u64,
    pub dropped: u64,
    pub dropped_bytes: u64,
}

struct Entry<T> {
    texture: Arc<T>,
    desc: [u32; 14],
    users: u32,
    /// Its place in the idle order, and its bytes there (while `users` is 0).
    since: u64,
    bytes: u64,
}

pub struct Store<T> {
    entries: HashMap<Name, Entry<T>>,
    idle: BTreeMap<u64, Name>,
    idle_bytes: u64,
    tick: u64,
    cap: u64,
    /// The cap, or 0 until the card's budget is known.
    limit: u64,
    going: VecDeque<(Duration, u64)>,
    /// The time of the last look.
    now: Duration,
    measure: fn(&T) -> Option<u64>,
    ready: fn(&T) -> bool,
    stats: Stats,
}

impl<T> Store<T> {
    /// A store of at most `cap` idle bytes. `measure`: a texture's card bytes, none if it must not be kept. `ready`:
    /// the card has been given its writes.
    pub fn new(cap: u64, measure: fn(&T) -> Option<u64>, ready: fn(&T) -> bool) -> Self {
        Store {
            entries: HashMap::new(),
            idle: BTreeMap::new(),
            idle_bytes: 0,
            tick: 0,
            cap,
            limit: 0,
            going: VecDeque::new(),
            now: Duration::ZERO,
            measure,
            ready,
            stats: Stats::default(),
        }
    }

    pub fn stats(&self) -> Stats {
        Stats { idle: self.idle.len() as u64, idle_bytes: self.idle_bytes, limit: self.limit, ..self.stats }
    }

    /// The texture of `name`, with one more user; the caller gives it back with [`Store::release`].
    pub fn find(&mut self, name: Name, desc: &[u32; 14]) -> Option<Arc<T>> {
        let Some(e) = self.entries.get_mut(&name) else {
            self.stats.unknown += 1;
            return None;
        };
        if e.desc != *desc {
            self.stats.other_desc += 1;
            return None;
        }
        if (self.measure)(&e.texture).is_none() || !(self.ready)(&e.texture) {
            self.stats.not_ready += 1;
            return None;
        }
        if e.users == 0 {
            self.idle.remove(&e.since);
            self.idle_bytes -= e.bytes;
            self.stats.from_idle += 1;
        } else {
            self.stats.from_shown += 1;
        }
        e.users += 1;
        Some(e.texture.clone())
    }

    /// `texture` is whole and shown by one handle: it goes by `name` from now on. An idle texture of the name makes
    /// way; one in use keeps it, and `texture` stays its handle's alone.
    pub fn enter(&mut self, name: Name, desc: [u32; 14], texture: &Arc<T>, gone: &mut Vec<Arc<T>>) {
        if self.entries.get(&name).is_some_and(|e| e.users > 0) {
            return;
        }
        if let Some(old) = self.remove(name) {
            self.going.push_back((self.now, old.bytes));
            gone.push(old.texture);
        }
        self.entries.insert(name, Entry { texture: texture.clone(), desc, users: 1, since: 0, bytes: 0 });
    }

    /// A handle is done with `texture`. One the store does not know by `name` is not its business.
    pub fn release(&mut self, name: Name, texture: &Arc<T>, gone: &mut Vec<Arc<T>>) {
        let Some(e) = self.entries.get_mut(&name).filter(|e| Arc::ptr_eq(&e.texture, texture)) else { return };
        e.users = e.users.saturating_sub(1);
        if e.users > 0 {
            return;
        }
        match (self.measure)(&e.texture) {
            Some(bytes) if bytes <= self.limit => {
                self.tick += 1;
                (e.since, e.bytes) = (self.tick, bytes);
                self.idle.insert(self.tick, name);
                self.idle_bytes += bytes;
                while self.idle_bytes > self.limit && self.drop_oldest(gone).is_some() {}
            }
            _ => gone.extend(self.entries.remove(&name).map(|e| e.texture)),
        }
    }

    /// The card's state at `now` (none: the budget is not known, nothing is kept). While its heap may not grow, idle
    /// textures go until the gaps in the heap and what is on its way out cover what it is over by. The gaps count
    /// because a dropped texture mostly leaves one in a block that others share: the card's use does not fall, and
    /// going by the use alone would empty the store for nothing.
    pub fn look(&mut self, room: Option<Room>, now: Duration, gone: &mut Vec<Arc<T>>) {
        self.now = now;
        self.limit = if room.is_some() { self.cap } else { 0 };
        while self.going.front().is_some_and(|&(at, _)| now.saturating_sub(at) >= GOING) {
            self.going.pop_front();
        }
        while self.idle_bytes > self.limit && self.drop_oldest(gone).is_some() {}
        let Room { over, free } = room.unwrap_or_default();
        if over == 0 {
            return;
        }
        let mut covered = free + self.going.iter().map(|g| g.1).sum::<u64>();
        while covered < over {
            let Some(bytes) = self.drop_oldest(gone) else { break };
            covered += bytes;
        }
    }

    /// Takes the entry of `name` out, and out of the idle order.
    fn remove(&mut self, name: Name) -> Option<Entry<T>> {
        let e = self.entries.remove(&name)?;
        if e.users == 0 && self.idle.remove(&e.since).is_some() {
            self.idle_bytes -= e.bytes;
        }
        Some(e)
    }

    fn drop_oldest(&mut self, gone: &mut Vec<Arc<T>>) -> Option<u64> {
        let (_, &name) = self.idle.first_key_value()?;
        let e = self.remove(name)?;
        self.stats.dropped += 1;
        self.stats.dropped_bytes += e.bytes;
        self.going.push_back((self.now, e.bytes));
        gone.push(e.texture);
        Some(e.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tex {
        bytes: Option<u64>,
        ready: bool,
    }

    const D: [u32; 14] = [1; 14];

    fn name(index: u32, first: u32) -> Name {
        Name { content: Content { path: 7, index }, first }
    }

    fn tex(bytes: u64) -> Arc<Tex> {
        Arc::new(Tex { bytes: Some(bytes), ready: true })
    }

    #[test]
    fn little_commit_left_counts_as_a_full_card() {
        const GB: u64 = 1 << 30;
        let card = Room { over: GB, free: 5 };
        assert_eq!(Room::default().with_commit(COMMIT_LEFT), Room::default());
        assert_eq!(Room::default().with_commit(COMMIT_LEFT - 3), Room { over: 3, free: 0 });
        assert_eq!((card.with_commit(COMMIT_LEFT - 3), card.with_commit(0)), (card, Room { over: COMMIT_LEFT, free: 0 }));
        assert!(commit_left().is_some_and(|b| b > 0));
    }

    fn store(cap: u64) -> Store<Tex> {
        let mut s = Store::new(cap, |t: &Tex| t.bytes, |t: &Tex| t.ready);
        s.look(Some(Room::default()), Duration::ZERO, &mut Vec::new());
        s
    }

    /// Enters a texture and lets it go idle.
    fn idle(s: &mut Store<Tex>, n: Name, t: &Arc<Tex>) -> Vec<Arc<Tex>> {
        let mut gone = Vec::new();
        s.enter(n, D, t, &mut gone);
        s.release(n, t, &mut gone);
        gone
    }

    #[test]
    fn a_texture_given_back_is_found_by_content_first_level_and_description() {
        let mut s = store(100);
        let t = tex(40);
        assert!(idle(&mut s, name(1, 2), &t).is_empty());
        assert_eq!((s.stats().idle, s.stats().idle_bytes), (1, 40));
        assert!(s.find(name(1, 3), &D).is_none(), "another first level");
        assert!(s.find(name(2, 2), &D).is_none(), "another content");
        assert!(s.find(name(1, 2), &[2; 14]).is_none(), "another description");
        assert!(Arc::ptr_eq(&s.find(name(1, 2), &D).expect("kept"), &t));
        let st = s.stats();
        assert_eq!((st.idle, st.idle_bytes, st.from_idle, st.unknown, st.other_desc), (0, 0, 1, 2, 1));
    }

    #[test]
    fn a_texture_in_use_is_shared_and_goes_idle_with_its_last_user() {
        let mut s = store(100);
        let (t, mut gone) = (tex(40), Vec::new());
        s.enter(name(1, 0), D, &t, &mut gone);
        assert!(s.find(name(1, 0), &D).is_some());
        assert_eq!(s.stats().from_shown, 1);
        s.release(name(1, 0), &t, &mut gone);
        assert_eq!(s.stats().idle, 0, "one handle still shows it");
        s.release(name(1, 0), &t, &mut gone);
        assert_eq!(s.stats().idle, 1);
        assert!(gone.is_empty());
    }

    #[test]
    fn past_the_cap_the_longest_idle_go_first_and_one_in_use_never() {
        let mut s = store(100);
        let (a, b, c, used) = (tex(40), tex(40), tex(40), tex(90));
        s.enter(name(9, 0), D, &used, &mut Vec::new());
        idle(&mut s, name(1, 0), &a);
        idle(&mut s, name(2, 0), &b);
        // Found and given back: `a` is now the last to have been used.
        s.find(name(1, 0), &D).expect("kept");
        s.release(name(1, 0), &a, &mut Vec::new());
        let gone = idle(&mut s, name(3, 0), &c);
        assert_eq!(gone.len(), 1);
        assert!(Arc::ptr_eq(&gone[0], &b));
        assert_eq!((s.stats().idle_bytes, s.stats().dropped_bytes), (80, 40));
        assert!(s.find(name(9, 0), &D).is_some());
        assert_eq!(idle(&mut s, name(4, 0), &tex(101)).len(), 1, "larger than the cap: not kept, and nothing else goes");
        assert_eq!(s.stats().idle, 2);
    }

    #[test]
    fn a_texture_not_whole_is_not_kept_and_one_not_sent_yet_is_not_served() {
        let mut s = store(100);
        assert_eq!(idle(&mut s, name(1, 0), &Arc::new(Tex { bytes: None, ready: true })).len(), 1);
        assert!(idle(&mut s, name(2, 0), &Arc::new(Tex { bytes: Some(4), ready: false })).is_empty());
        assert!(s.find(name(2, 0), &D).is_none());
        assert_eq!((s.stats().not_ready, s.stats().idle), (1, 1), "it stays, for when it is");
    }

    #[test]
    fn a_name_in_use_stays_with_its_texture_and_an_idle_one_makes_way() {
        let mut s = store(100);
        let (a, b, c, mut gone) = (tex(10), tex(10), tex(10), Vec::new());
        s.enter(name(1, 0), D, &a, &mut gone);
        s.enter(name(1, 0), D, &b, &mut gone);
        s.release(name(1, 0), &b, &mut gone);
        assert!(Arc::ptr_eq(&s.find(name(1, 0), &D).expect("in use"), &a), "b was never the store's");
        s.release(name(1, 0), &a, &mut gone);
        s.release(name(1, 0), &a, &mut gone);
        assert!(gone.is_empty());
        s.enter(name(1, 0), D, &c, &mut gone);
        assert!(gone.len() == 1 && Arc::ptr_eq(&gone[0], &a));
        assert_eq!((s.stats().idle, s.stats().idle_bytes), (0, 0));
    }

    #[test]
    fn with_no_room_idle_textures_go_once_for_the_same_bytes_and_with_no_budget_all_go() {
        let mut s = store(1000);
        for i in 0..10 {
            idle(&mut s, name(i, 0), &tex(50));
        }
        let mut gone = Vec::new();
        let over = |over| Some(Room { over, free: 0 });
        s.look(over(120), Duration::from_secs(10), &mut gone);
        assert_eq!(gone.len(), 3, "150 bytes cover 120");
        s.look(over(120), Duration::from_secs(11), &mut gone);
        assert_eq!(gone.len(), 3, "still on their way out");
        s.look(over(120), Duration::from_secs(10) + GOING, &mut gone);
        assert_eq!(gone.len(), 6, "the card is still over: more go");
        s.look(None, Duration::from_secs(20), &mut gone);
        assert_eq!((gone.len(), s.stats().idle, s.stats().limit), (10, 0, 0));
        assert_eq!(idle(&mut s, name(1, 0), &tex(1)).len(), 1, "nothing is kept without a budget");
    }

    /// The card stays over its budget, but what was dropped left gaps in the heap's blocks: they are room enough.
    #[test]
    fn gaps_in_the_heap_cover_what_the_card_is_over_by_and_the_store_is_not_emptied() {
        let mut s = store(1000);
        for i in 0..10 {
            idle(&mut s, name(i, 0), &tex(50));
        }
        let mut gone = Vec::new();
        s.look(Some(Room { over: 120, free: 30 }), Duration::from_secs(10), &mut gone);
        assert_eq!(gone.len(), 2, "30 free and 100 on its way out");
        for at in [14, 20, 60] {
            s.look(Some(Room { over: 120, free: 130 }), Duration::from_secs(at), &mut gone);
        }
        assert_eq!((gone.len(), s.stats().idle), (2, 8));
    }

    #[test]
    fn bytes_dropped_by_the_cap_count_as_on_their_way_out() {
        let mut s = store(100);
        s.look(Some(Room::default()), Duration::from_secs(5), &mut Vec::new());
        idle(&mut s, name(1, 0), &tex(60));
        assert_eq!(idle(&mut s, name(2, 0), &tex(60)).len(), 1);
        let mut gone = Vec::new();
        s.look(Some(Room { over: 50, free: 0 }), Duration::from_secs(6), &mut gone);
        assert!(gone.is_empty());
    }
}

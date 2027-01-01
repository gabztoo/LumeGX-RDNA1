//! Who rewrites the title's shared tables of views (`crate::hooks` `global_table_bound`), with a
//! lock for each block's table in place of one for all.
//!
//! The first bind of a global block in a frame rewrites the block's table; a thread that comes for
//! the same table meanwhile waits until it is whole. With one lock for every table it also waited
//! for tables it did not come for, about half of the time. The title itself lets different tables
//! be rewritten side by side.
//!
//! **Why it does not lock up.** A block's setter may bind another block, so a thread may ask for a
//! lock with one held. The orders in which that happens are noted, before the wait
//! ([`Locks::nests`]). While they make no loop, threads cannot wait in a circle. The title should
//! have none: one thread alone would never come out of it. The bind that closes one turns to one
//! lock for all from then on, said in the log. (Noting the orders and going back to one lock on a
//! loop is Mandy's design.)
//!
//! **No wait is given up lightly:** a thread that went on would record from a table half written (an
//! entry is first written as the null view). A wait with a lock held ends after [`LONG`], far past any
//! pause: it can only be a circle through a lock of the title's own, which nothing here can see. (That
//! 50 ms were too short a limit is clancy-larp's finding.) Where a loop is known the wait ends after
//! [`SHORT`]: at most once, for the threads already in it. A thread that holds none waits as it did
//! for the one lock.
//!
//! `LARP_GLOBAL_TABLE_LOCKS` (on; 0: one lock for all, as before; it may take turns). With one lock a
//! thread also takes the table's own, which nobody else has then: so the two ways can meet at a
//! frame's end.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

use larp_core::turns::Switch;
use larp_gpu::timeline;

pub static APART: Switch = Switch::new("LARP_GLOBAL_TABLE_LOCKS", true);

/// The blocks a lock each is for (the title has 62).
pub const MOST: usize = 64;
/// First binds between two lines of the log: some 270 frames of a full street.
const BINDS_PER_LINE: u64 = 1 << 16;
const LONG: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(50);

thread_local! {
    /// The blocks whose tables this thread rewrites, a bit each.
    static MINE: Cell<u64> = const { Cell::new(0) };
}

/// On cache lines of its own: neighbours are taken by different threads.
#[repr(align(128))]
struct Table(Mutex<()>);

/// The lock if it is free. (A thread that ended with it leaves it as the others found it.)
fn free(lock: &Mutex<()>) -> Option<MutexGuard<'_, ()>> {
    match lock.try_lock() {
        Ok(held) => Some(held),
        Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

pub struct Locks {
    all: Mutex<()>,
    tables: [Table; MOST],
    /// For each block, those bound inside its bind so far.
    inside: [AtomicU64; MOST],
    looped: AtomicBool,
    /// With one lock for all, and with one for each table: first binds, those that found another
    /// thread in their way, those inside another bind; the nanoseconds waited.
    counts: [[AtomicU64; 4]; 2],
}

impl Locks {
    pub const fn new() -> Locks {
        Locks {
            all: Mutex::new(()),
            tables: [const { Table(Mutex::new(())) }; MOST],
            inside: [const { AtomicU64::new(0) }; MOST],
            looped: AtomicBool::new(false),
            counts: [const { [const { AtomicU64::new(0) }; 4] }; 2],
        }
    }

    /// `bind`, the first of `block` in a frame, with no other thread in a bind of the same block; with
    /// `apart` off, in none of any.
    pub fn first(&self, apart: bool, block: usize, bind: impl FnOnce() -> u64) -> u64 {
        let mine = MINE.get();
        // (The title's own way round a block inside itself.)
        if block >= MOST || mine >> block & 1 != 0 {
            return bind();
        }
        let side = &self.counts[usize::from(apart)];
        if (side[0].fetch_add(1, Relaxed) + 1).is_multiple_of(BINDS_PER_LINE) && asked() {
            tracing::info!("{}", self.said());
        }
        let within = |bind: &mut dyn FnMut() -> u64| {
            MINE.set(mine | 1 << block);
            let result = bind();
            MINE.set(mine);
            result
        };
        let mut bind = Some(bind);
        let mut bind = || bind.take().expect("once")();
        if mine == 0 {
            let _all = (!apart || self.looped.load(SeqCst)).then(|| self.wait(&self.all, block, side));
            let _own = self.wait(&self.tables[block].0, block, side);
            return within(&mut bind);
        }
        side[2].fetch_add(1, Relaxed);
        self.nests(mine, block);
        let own = self.wait_holding(block, side);
        let result = within(&mut bind);
        drop(own);
        result
    }

    fn wait<'a>(&self, lock: &'a Mutex<()>, block: usize, side: &[AtomicU64; 4]) -> MutexGuard<'a, ()> {
        free(lock).unwrap_or_else(|| {
            waits(side, block);
            let (began, since) = (Instant::now(), timeline::since());
            let held = lock.lock().unwrap_or_else(|e| e.into_inner());
            side[3].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
            timeline::long(since, timeline::TABLES_WAITED, block as u64);
            held
        })
    }

    /// What was waited for since the start, by side.
    #[cold]
    fn said(&self) -> String {
        let mut line = String::from("global tables (LARP_GLOBAL_TABLE_LOCKS), first binds since the start");
        for (name, side) in ["one lock", "a lock for each"].iter().zip(&self.counts) {
            let [binds, waits, nested, ns] = side.each_ref().map(|c| c.load(Relaxed));
            if binds > 0 {
                line += &format!("; {name}: {binds}, {waits} of them waited, {:.1} ms in all, {nested} inside another", ns as f64 / 1e6);
            }
        }
        if self.looped.load(Relaxed) {
            line += "; they made a loop: one lock";
        }
        line
    }

    /// The lock of `block`'s table for a thread that holds others; none if the wait does not end.
    fn wait_holding(&self, block: usize, side: &[AtomicU64; 4]) -> Option<MutexGuard<'_, ()>> {
        let lock = &self.tables[block].0;
        if let Some(held) = free(lock) {
            return Some(held);
        }
        waits(side, block);
        let (began, since) = (Instant::now(), timeline::since());
        let mut turns = 0u32;
        loop {
            if let Some(held) = free(lock) {
                side[3].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
                timeline::long(since, timeline::TABLES_WAITED, block as u64);
                return Some(held);
            }
            turns += 1;
            if turns < 64 {
                std::thread::yield_now();
                continue;
            }
            std::thread::sleep(Duration::from_micros(100));
            let looped = self.looped.load(SeqCst);
            if began.elapsed() > if looped { SHORT } else { LONG } {
                self.looped.store(true, SeqCst);
                tracing::error!(
                    block,
                    looped,
                    "global tables: threads that rewrite tables waited for each other and one went on; one lock for all from now \
                     on (please report it; LARP_GLOBAL_TABLE_LOCKS=0 avoids it)"
                );
                return None;
            }
        }
    }

    /// Notes that `block` is bound inside the blocks `mine`. If the orders so far make a loop: one lock for all from now on.
    fn nests(&self, mine: u64, block: usize) {
        let mut new = 0;
        for outer in (0..MOST).filter(|o| mine >> o & 1 != 0) {
            // (All `SeqCst`: of two threads that note half of a loop each, one sees it whole.)
            if self.inside[outer].load(SeqCst) >> block & 1 == 0 && self.inside[outer].fetch_or(1 << block, SeqCst) >> block & 1 == 0 {
                new |= 1u64 << outer;
                tracing::debug!("global tables: block {block} is bound inside block {outer}");
            }
        }
        if new == 0 {
            return;
        }
        // All that is bound inside `block`, at any depth.
        let (mut below, mut todo) = (0u64, 1u64 << block);
        while todo != 0 {
            let at = todo.trailing_zeros() as usize;
            todo &= todo - 1;
            let more = self.inside[at].load(SeqCst) & !below;
            below |= more;
            todo |= more;
        }
        if below & mine != 0 && !self.looped.swap(true, SeqCst) {
            tracing::warn!(
                "global tables: the blocks bound inside each other make a loop (block {block}, inside {mine:#x}): one lock for all \
                 from now on (LARP_GLOBAL_TABLE_LOCKS)"
            );
        }
    }
}

/// Whether the switch is set to anything: only then does the log say what was waited for.
fn asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| larp_core::switch::is_set(APART.name()))
}

fn waits(side: &[AtomicU64; 4], block: usize) {
    let waited = side[1].fetch_add(1, Relaxed) + 1;
    if waited.is_power_of_two() {
        tracing::debug!(
            "global tables: a frame's first bind found another thread in its way {waited} times so far (block {block}), of {} \
             first binds, {} of them inside another",
            side[0].load(Relaxed),
            side[2].load(Relaxed)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;
    use std::sync::atomic::AtomicUsize;

    /// Tables as the title's binds treat them: `written`, and per table entries first cleared, then
    /// set to the frame's number. A block's setter binds the blocks `inner` names.
    struct Title {
        locks: Locks,
        written: [AtomicBool; MOST],
        entries: Vec<[AtomicU64; 16]>,
        inner: fn(usize) -> &'static [usize],
        half: AtomicUsize,
        rewrites: AtomicUsize,
        both: AtomicUsize,
        inside: AtomicUsize,
    }

    impl Title {
        fn new(inner: fn(usize) -> &'static [usize]) -> Title {
            Title {
                locks: Locks::new(),
                written: [const { AtomicBool::new(false) }; MOST],
                entries: (0..MOST).map(|_| [const { AtomicU64::new(0) }; 16]).collect(),
                inner,
                half: AtomicUsize::new(0),
                rewrites: AtomicUsize::new(0),
                both: AtomicUsize::new(0),
                inside: AtomicUsize::new(0),
            }
        }
        fn bind(&self, apart: bool, block: usize, frame: u64) {
            if !self.written[block].load(Acquire) {
                self.locks.first(apart, block, || {
                    if !self.written[block].load(Acquire) {
                        self.both.fetch_max(self.inside.fetch_add(1, SeqCst) + 1, SeqCst);
                        self.rewrites.fetch_add(1, Relaxed);
                        for (i, e) in self.entries[block].iter().enumerate() {
                            e.store(0, Relaxed);
                            if i == 7 {
                                (self.inner)(block).iter().for_each(|&b| self.bind(apart, b, frame));
                                std::thread::yield_now();
                            }
                            e.store(frame, Relaxed);
                        }
                        self.inside.fetch_sub(1, SeqCst);
                        self.written[block].store(true, Release);
                    }
                    0
                });
            }
            // A draw reads the table.
            let half = self.entries[block].iter().any(|e| e.load(Relaxed) != frame);
            self.half.fetch_add(usize::from(half), Relaxed);
        }
    }

    fn frames(title: &Title, threads: usize, frames: u64, apart: impl Fn(u64, usize) -> bool + Sync) {
        let gate = Barrier::new(threads);
        std::thread::scope(|s| {
            for t in 0..threads {
                let (title, gate, apart) = (title, &gate, &apart);
                s.spawn(move || {
                    let mut r = 0x9E37 + t as u64;
                    for frame in 1..=frames {
                        if gate.wait().is_leader() {
                            title.written.iter().for_each(|w| w.store(false, Relaxed));
                        }
                        gate.wait();
                        for n in 0..24 {
                            r ^= r << 13;
                            r ^= r >> 7;
                            r ^= r << 17;
                            title.bind(apart(frame, n), (r % 12) as usize, frame);
                        }
                    }
                });
            }
        });
    }

    /// 0 binds 3 and 4, 1 binds 4, 3 binds 5, 7 binds 0: threads cross on them, none in a circle.
    fn nested(block: usize) -> &'static [usize] {
        match block {
            0 => &[3, 4],
            1 => &[4],
            3 => &[5],
            7 => &[0],
            _ => &[],
        }
    }

    #[test]
    fn crossing_and_nested_blocks_are_read_whole_and_nothing_locks_up() {
        let title = Title::new(nested);
        frames(&title, 8, 600, |_, _| true);
        assert_eq!(title.half.load(Relaxed), 0, "tables read half written");
        assert!(!title.locks.looped.load(Relaxed));
        assert!(title.both.load(Relaxed) > 1, "never two tables side by side");
        assert!(title.rewrites.load(Relaxed) <= 600 * 12, "a table rewritten twice in a frame");
    }

    #[test]
    fn one_lock_lets_one_thread_in_and_the_two_ways_may_change_between_binds() {
        let one = Title::new(|_| &[]);
        frames(&one, 8, 200, |_, _| false);
        assert_eq!((one.half.load(Relaxed), one.both.load(Relaxed)), (0, 1));
        let both = Title::new(nested);
        frames(&both, 8, 600, |frame, n| (frame + n as u64 / 5) % 2 == 0);
        assert_eq!(both.half.load(Relaxed), 0);
        // Each side has its own sums.
        let binds = both.locks.counts.each_ref().map(|side| side[0].load(Relaxed));
        assert!(binds[0] > 0 && binds[1] > 0 && one.locks.counts[1][0].load(Relaxed) == 0);
        let said = both.locks.said();
        assert!(binds.iter().zip(["one lock", "a lock for each"]).all(|(n, name)| said.contains(&format!("; {name}: {n}, "))), "{said}");
        assert!(!one.locks.said().contains("a lock for each"));
        assert!(!both.locks.looped.load(Relaxed));
    }

    /// 1 binds 2 on one thread as 2 binds 1 on another, each with its own held: it ends, soon, and
    /// from then on there is one lock.
    #[test]
    fn a_circle_ends_and_leaves_one_lock() {
        let locks = Locks::new();
        let (both, began) = (Barrier::new(2), Instant::now());
        std::thread::scope(|s| {
            for (outer, inner) in [(1, 2), (2, 1)] {
                let (locks, both) = (&locks, &both);
                s.spawn(move || {
                    locks.first(true, outer, || {
                        both.wait();
                        locks.first(true, inner, || 0)
                    })
                });
            }
        });
        assert!(began.elapsed() < Duration::from_secs(5));
        assert!(locks.looped.load(SeqCst));
        assert_eq!(MINE.get(), 0);
        // One lock now: a first bind waits for one of another block.
        let (inside, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for t in 0..6 {
                let (locks, inside, most) = (&locks, &inside, &most);
                s.spawn(move || {
                    for _ in 0..200 {
                        locks.first(true, 10 + t, || {
                            most.fetch_max(inside.fetch_add(1, SeqCst) + 1, SeqCst);
                            std::thread::yield_now();
                            inside.fetch_sub(1, SeqCst);
                            0
                        });
                    }
                });
            }
        });
        assert_eq!(most.load(SeqCst), 1);
    }

    /// Orders that make a loop only one after another are seen before any thread waits in it; a circle of three too.
    #[test]
    fn a_loop_is_seen_from_the_orders_alone() {
        let locks = Locks::new();
        let nest = |a, b| locks.first(true, a, || locks.first(true, b, || 7));
        assert_eq!(nest(1, 2), 7);
        nest(2, 3);
        nest(1, 3);
        assert!(!locks.looped.load(SeqCst));
        nest(3, 1);
        assert!(locks.looped.load(SeqCst));
        assert_eq!(nest(3, 1), 7);
        assert_eq!(locks.first(true, 9, || locks.first(true, 9, || 5)), 5, "a block inside itself");
    }

    /// A writer long off its processor is waited for by a thread that holds a table of its own.
    #[test]
    fn a_nested_wait_lasts_as_long_as_the_writer() {
        let (locks, taken, done) = (Locks::new(), Barrier::new(2), AtomicBool::new(false));
        std::thread::scope(|s| {
            s.spawn(|| {
                locks.first(true, 5, || {
                    taken.wait();
                    std::thread::sleep(Duration::from_millis(200));
                    done.store(true, SeqCst);
                    0
                })
            });
            taken.wait();
            locks.first(true, 6, || locks.first(true, 5, || u64::from(done.load(SeqCst))));
            assert!(done.load(SeqCst));
        });
        assert!(!locks.looped.load(SeqCst));
    }
}

//! The buffer of the limbs of people and animals, sent only as far as it is used.
//!
//! It is the title's largest buffer object: 2.6 MB, three of them in turn. At the close of its lock
//! the whole of it was copied (`crate::shadow::object_written`), on the thread the update ends on,
//! however few people are about. The title hands out ranges of it and keeps a table of them, and at the
//! close the table is still that of the bytes just written: the ranges are packed together only behind the
//! unlock (0x142BD2570). A writer (0x144299DD0, read whole) stores 16 bytes for each vertex, eight at a
//! time, and two rows of a byte a vertex behind them; a range is asked for with room for just that.
//! So nothing that is drawn lies behind the highest end in the table, and what lies there is not sent.
//!
//! The highest end of *any* entry is taken, also of one given back since: its bytes may be in a list
//! already recorded. The title's own count of free units is not used: after a request it could not
//! meet it can be too high.
//!
//! What is sent whole as before: a first use, bytes that were owed, a submission with the lock still
//! open (the table is another thread's then), and any close where the table says nothing of use. What the copy on the card
//! holds behind the front is what an earlier close left there.
//!
//! **Watched in play** ([`Guard`]): at each close 4 KB right behind the front and 4 KB further on, another place each time,
//! are kept, and what of them is still behind the front is compared at the same buffer's next close. Were
//! anything ever written there, the log says so and the buffer is sent whole from then on. Where they cannot be read,
//! nothing is known, and that close sends all. It is a sample: what is written once, elsewhere, can be missed.
//!
//! `LARP_ENTITY_FRONT` (on; 0: all is sent; it may take turns). `=check`: all is sent, and at each close the bytes that would
//! have been left out are compared with those of the same buffer's last close: any that changed were
//! written behind the front, and the log says where.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use larp_core::turns::Switch;

static FRONT: Switch = Switch::new("LARP_ENTITY_FRONT", true);

/// Where the table is, and how it is laid out (`larp_game::hooks::EntityBuffer`).
#[derive(Clone, Copy)]
pub struct Table {
    /// The address of the title's pointer to it.
    pub at: usize,
    pub count: usize,
    pub stride: usize,
    pub end_at: usize,
    pub unit: usize,
    /// The buffer's size.
    pub bytes: usize,
}

static TABLE: OnceLock<Table> = OnceLock::new();

fn checks() -> bool {
    static CHECKS: OnceLock<bool> = OnceLock::new();
    *CHECKS.get_or_init(|| std::env::var("LARP_ENTITY_FRONT").is_ok_and(|v| v.trim().eq_ignore_ascii_case("check")))
}

/// The build's table is known: before the title runs.
pub fn place(table: Table) {
    let _ = TABLE.set(table);
    if checks() {
        tracing::info!("the limbs' buffer: sent whole, and what lies behind its used part watched (LARP_ENTITY_FRONT=check)");
    }
}

thread_local! {
    /// This thread closes the buffer's lock now.
    static CLOSING: Cell<bool> = const { Cell::new(false) };
}

/// `close`, the close of the limbs' buffer's own lock.
pub fn closing<R>(close: impl FnOnce() -> R) -> R {
    CLOSING.set(true);
    let result = close();
    CLOSING.set(false);
    result
}

/// The highest end of the ranges of `count` entries at `table`, in bytes; none where it is no use.
///
/// # Safety
/// `table` is such a table, readable.
unsafe fn front(t: &Table, table: usize) -> Option<usize> {
    // SAFETY: by the contract; other threads may write an entry meanwhile, a dword at a time.
    let end = (0..t.count).map(|i| unsafe { ((table + i * t.stride + t.end_at) as *const u32).read_volatile() }).max()?;
    let bytes = end as usize * t.unit;
    // (None handed out yet, or no table of ours.)
    (bytes > 0 && bytes <= t.bytes).then_some(bytes)
}

/// How many of the `len` bytes of the buffer object at `start` are to go up at this close.
pub(crate) fn sent(start: u64, len: u64) -> u64 {
    if !CLOSING.get() {
        return len;
    }
    let checks = checks();
    let Some(t) = TABLE.get().filter(|t| t.bytes as u64 == len) else { return len };
    if !checks && (!FRONT.on() || WRITTEN_BEHIND.load(Relaxed)) {
        guards().forget(start);
        return len;
    }
    // SAFETY: the title's global, eight bytes in its image: the table is made before the buffer.
    let table = unsafe { (t.at as *const usize).read_volatile() };
    if table == 0 {
        return len;
    }
    // SAFETY: the title's table, kept until it ends.
    let Some(used) = (unsafe { front(t, table) }) else {
        guards().forget(start);
        return len;
    };
    if asked() {
        note(used as u64, len, checks);
    }
    if checks {
        watch(start, len, used);
        return len;
    }
    let read = |at: usize, into: &mut [u8]| crate::buildreads::in_place(start + at as u64, into);
    let seen = guards().of(start).close(used, len as usize, read);
    match seen {
        Seen::Clean => used as u64,
        Seen::Written(at) => {
            WRITTEN_BEHIND.store(true, Relaxed);
            tracing::warn!(
                "the limbs' buffer: something was written at {at}, behind its used part ({used} of {len} bytes): it is sent whole \
                 from now on (please report it; LARP_ENTITY_FRONT=0 does so from the start)"
            );
            len
        }
        Seen::Unread => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!("the limbs' buffer: what lies behind its used part could not be read: it is sent whole at each such close (LARP_ENTITY_FRONT)");
            });
            len
        }
    }
}

/// Whether the switch is set to anything: only then does the log say how much is in use.
fn asked() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    *ASKED.get_or_init(|| larp_core::switch::is_set(FRONT.name()))
}

/// Something was found written behind the front ([`Guard`]).
static WRITTEN_BEHIND: AtomicBool = AtomicBool::new(false);
static GUARDS: Mutex<Guards> = Mutex::new(Guards([const { (0, Guard::new()) }; BUFFERS], 0));

fn guards() -> std::sync::MutexGuard<'static, Guards> {
    GUARDS.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title has three of them; made anew they may lie elsewhere.
const BUFFERS: usize = 4;
const PART: usize = 4096;

/// By buffer, 0: none; and which place is taken next. In place: nothing is allocated at a close.
struct Guards([(u64, Guard); BUFFERS], usize);

impl Guards {
    fn of(&mut self, start: u64) -> &mut Guard {
        let n = self.0.iter().position(|g| g.0 == start).unwrap_or_else(|| {
            let n = self.1;
            self.1 = (n + 1) % BUFFERS;
            self.0[n].0 = start;
            self.0[n].1.forget();
            n
        });
        &mut self.0[n].1
    }

    fn forget(&mut self, start: u64) {
        if let Some(g) = self.0.iter_mut().find(|g| g.0 == start) {
            g.1.forget();
        }
    }
}

/// What a close found behind the front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Clean,
    /// Another byte than at the last close, here.
    Written(usize),
    /// It could not be read.
    Unread,
}

/// Two parts of a buffer that lay behind the front at its last close: where, and their bytes then.
struct Guard {
    at: [Option<usize>; 2],
    bytes: [[u8; PART]; 2],
    closes: usize,
}

impl Guard {
    const fn new() -> Guard {
        Guard { at: [None; 2], bytes: [[0; PART]; 2], closes: 0 }
    }

    fn forget(&mut self) {
        self.at = [None; 2];
    }

    /// The buffer's close, `used` of its `len` bytes in use, `read` a part of it. Of each part kept, what is
    /// still behind the front is compared; then two are kept anew.
    fn close(&mut self, used: usize, len: usize, read: impl Fn(usize, &mut [u8]) -> bool) -> Seen {
        let mut seen = Seen::Clean;
        let mut now = [0; PART];
        for (at, was) in self.at.iter().zip(&self.bytes) {
            let Some(at) = *at else { continue };
            let from = used.saturating_sub(at);
            if from >= PART {
                continue;
            }
            let (was, now) = (&was[from..], &mut now[from..]);
            if !read(at + from, now) {
                seen = Seen::Unread;
            } else if let Some(n) = was.iter().zip(&*now).position(|(a, b)| a != b) {
                self.forget();
                return Seen::Written(at + from + n);
            }
        }
        let behind = len.saturating_sub(used) / PART;
        let further = (behind > 1).then(|| 1 + self.closes % (behind - 1));
        self.closes += 1;
        for (n, part) in [(behind > 0).then_some(0), further].into_iter().enumerate() {
            let at = part.map(|p| used + p * PART);
            self.at[n] = at.filter(|&at| read(at, &mut self.bytes[n]));
            if self.at[n] != at {
                seen = Seen::Unread;
            }
        }
        seen
    }
}

/// Closes, their used bytes and the most used, since the last line.
static USED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
const CLOSES_PER_LINE: u64 = 600;

fn note(used: u64, len: u64, checks: bool) {
    USED[1].fetch_add(used, Relaxed);
    USED[2].fetch_max(used, Relaxed);
    if USED[0].fetch_add(1, Relaxed) + 1 < CLOSES_PER_LINE {
        return;
    }
    let [closes, bytes, most] = USED.each_ref().map(|n| n.swap(0, Relaxed));
    let part = |n: f64| 100.0 * n / len as f64;
    tracing::info!(
        "the limbs' buffer (LARP_ENTITY_FRONT{}): of {len} bytes in use {:.1} % on average, {:.1} % at the most, over {closes} closes",
        if checks { "=check" } else { "" },
        part(bytes as f64 / closes as f64),
        part(most as f64)
    );
}

/// With the check: each buffer's bytes at its last close.
static LAST: Mutex<BTreeMap<u64, Vec<u8>>> = Mutex::new(BTreeMap::new());
static BEHIND: AtomicU64 = AtomicU64::new(0);

fn watch(start: u64, len: u64, used: usize) {
    let mut now = vec![0; len as usize];
    if !crate::host::read_title(start as *const u8, &mut now) {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((first, bytes)) = last.get(&start).and_then(|was| changed_behind(was, &now, used)) {
        let times = BEHIND.fetch_add(1, Relaxed) + 1;
        if times.is_power_of_two() {
            tracing::warn!(
                "the limbs' buffer: {bytes} bytes behind the used part ({used}) were written since the last close, the first at {first} \
                 ({times} closes with such so far): LARP_ENTITY_FRONT would have left them out"
            );
        }
    }
    last.insert(start, now);
}

/// The first byte from `used` on that is another than it was, and how many are.
fn changed_behind(was: &[u8], now: &[u8], used: usize) -> Option<(usize, usize)> {
    if was.get(used..)? == now.get(used..)? {
        return None;
    }
    let mut other = (used..now.len()).filter(|&i| was[i] != now[i]);
    other.next().map(|first| (first, 1 + other.count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNT: usize = 1280;
    const UNITS: u32 = 163_840;

    /// The title's allocator as its code has it (0x1402C0C30, 0x145431E00): five dwords an entry
    /// (number, uses, start, end, given back), the free units, the free numbers, the ranges given back that may be
    /// taken as they are.
    struct Ranges {
        table: Vec<[u32; 5]>,
        free: u32,
        numbers: Vec<usize>,
        back: Vec<usize>,
        pack: bool,
    }

    impl Ranges {
        fn new() -> Ranges {
            Ranges { table: vec![[0; 5]; COUNT], free: UNITS, numbers: (0..COUNT).rev().collect(), back: Vec::new(), pack: false }
        }
        fn take(&mut self, units: u32) -> Option<usize> {
            while let Some(i) = self.back.pop() {
                let has = self.table[i][3] - self.table[i][2];
                if has >= units && 80 * has / 100 <= units {
                    (self.table[i][1], self.table[i][4]) = (1, 0);
                    return Some(i);
                }
            }
            if self.free < units {
                self.pack = true;
                return None;
            }
            let start = UNITS - self.free;
            self.free -= units;
            let Some(i) = self.numbers.pop() else {
                self.pack = true;
                // Given back though another may have been handed out behind it meanwhile.
                self.free += units;
                return None;
            };
            self.table[i] = [i as u32 | 1 << 24, 1, start, start + units, 0];
            Some(i)
        }
        fn give(&mut self, i: usize) {
            self.table[i][4] = 1;
            self.back.push(i);
        }
        fn pack(&mut self) {
            if !std::mem::take(&mut self.pack) {
                return;
            }
            self.back.clear();
            let mut at = 0;
            for i in 0..COUNT {
                let e = &mut self.table[i];
                if e[0] == 0 {
                    continue;
                }
                let units = e[3] - e[2];
                if e[4] != 0 {
                    self.free += units;
                    *e = [0; 5];
                    self.numbers.push(i);
                } else {
                    (e[2], e[3]) = (at, at + units);
                    at += units;
                }
            }
        }
    }

    fn table(bytes: usize) -> Table {
        Table { at: 0, count: COUNT, stride: 20, end_at: 12, unit: 16, bytes }
    }

    #[test]
    fn every_range_in_use_lies_before_the_front_whatever_the_titles_count_says() {
        let mut r = 77u64;
        let mut next = |n: usize| {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            (r % n as u64) as usize
        };
        let t = table(UNITS as usize * 16);
        let (mut ranges, mut live) = (Ranges::new(), Vec::new());
        let (mut count_was_wrong, mut shortest) = (0, usize::MAX);
        for close in 0..4_000 {
            // Crowds that come and go; small ranges at times, so that the numbers run out before the room.
            let crowd = [40, 300, 1600][close / 500 % 3];
            for _ in 0..next(60) {
                if live.len() < crowd && next(3) > 0 {
                    live.extend(ranges.take(2 * (1 + next(if crowd == 1600 { 40 } else { 300 })) as u32));
                } else if !live.is_empty() {
                    let i = live.swap_remove(next(live.len()));
                    ranges.give(i);
                }
            }
            if ranges.numbers.is_empty() && close % 7 == 0 {
                // Two threads at once: one is refused for want of a number after the other took units behind it.
                if let Some(&i) = ranges.back.first() {
                    let units = 64.min(ranges.free / 2);
                    let start = UNITS - ranges.free + units;
                    ranges.back.retain(|&b| b != i);
                    ranges.table[i] = [i as u32 | 1 << 24, 1, start, start + units, 0];
                    ranges.free -= units;
                    live.push(i);
                }
            }
            // SAFETY: the table of this test.
            let used = unsafe { front(&t, ranges.table.as_ptr() as usize) };
            let highest = live.iter().map(|&i| ranges.table[i][3] as usize * 16).max().unwrap_or(0);
            assert!(highest <= used.unwrap_or(t.bytes), "close {close}");
            count_was_wrong += usize::from(highest > (UNITS - ranges.free) as usize * 16);
            shortest = shortest.min(used.unwrap_or(t.bytes));
            ranges.pack();
        }
        assert!(count_was_wrong > 0, "the case the count gets wrong came up");
        assert!(shortest < t.bytes / 2);
    }

    #[test]
    fn a_table_of_no_use_sends_all() {
        let t = table(4096);
        let mut entries = vec![[0u32; 5]; COUNT];
        // SAFETY: the tables of this test.
        let of = |e: &Vec<[u32; 5]>| unsafe { front(&t, e.as_ptr() as usize) };
        assert_eq!(of(&entries), None);
        entries[1279][3] = 256;
        assert_eq!(of(&entries), Some(4096));
        entries[3][3] = 257;
        assert_eq!(of(&entries), None);
        // And no close of that buffer at all.
        assert_eq!(sent(0x1000, 4096), 4096);
    }

    const LEN: usize = 40 * PART;

    fn close(g: &mut Guard, bytes: &[u8], used: usize) -> Seen {
        g.close(used, bytes.len(), |at, into| {
            into.copy_from_slice(&bytes[at..at + into.len()]);
            true
        })
    }

    #[test]
    fn the_guard_finds_what_is_written_behind_the_front_and_nothing_else() {
        let mut bytes = vec![0u8; LEN];
        let mut g = Guard::new();
        // The used part grows, shrinks and is written anew each time: no alarm, also where the front passes the parts kept.
        for n in 0..500usize {
            let used = 16 * (1 + n * 7919 % (LEN / 16));
            bytes[..used].fill(n as u8);
            assert_eq!(close(&mut g, &bytes, used), Seen::Clean, "{n}");
        }
        // Right behind the front: at the next close.
        let used = 5 * PART + 16;
        close(&mut g, &bytes, used);
        bytes[used] ^= 1;
        assert_eq!(close(&mut g, &bytes, used), Seen::Written(used));
        // A writer that goes there again and again is met wherever it writes, once its part's turn comes.
        let far = LEN - PART;
        let met = (0..80).any(|_| {
            bytes[far] ^= 1;
            close(&mut g, &bytes, used) != Seen::Clean
        });
        assert!(met);
        // All in use: nothing to look at.
        assert_eq!([close(&mut g, &bytes, LEN), close(&mut g, &bytes, LEN)], [Seen::Clean; 2]);
    }

    /// The front moves into a part kept: what lies behind the new one is looked at all the same.
    #[test]
    fn a_growing_front_hides_nothing_behind_it() {
        let used = 3 * PART + 32;
        for grown in [0, 16, 128, PART - 16] {
            for beyond in [0, 1, 128, PART - 1] {
                let (mut bytes, mut g) = (vec![3u8; LEN], Guard::new());
                close(&mut g, &bytes, used);
                let (new, dirty) = (used + grown, used + grown + beyond);
                bytes[used..new].fill(9);
                bytes[dirty] ^= 1;
                let kept = dirty < used + 2 * PART;
                assert_eq!(close(&mut g, &bytes, new), if kept { Seen::Written(dirty) } else { Seen::Clean }, "{grown} {beyond}");
            }
        }
        // Past the part whole: its bytes are in use now.
        let (mut bytes, mut g) = (vec![3u8; LEN], Guard::new());
        close(&mut g, &bytes, used);
        bytes[used..used + 2 * PART].fill(9);
        assert_eq!(close(&mut g, &bytes, used + 2 * PART), Seen::Clean);
    }

    /// What could not be read is not taken for clean, neither when it is compared nor when it is to be kept.
    #[test]
    fn a_read_that_fails_is_not_taken_for_clean() {
        let (bytes, mut g) = (vec![3u8; LEN], Guard::new());
        assert_eq!(g.close(PART, LEN, |_, _| false), Seen::Unread);
        // Nothing was kept: the next is a first one.
        assert_eq!(close(&mut g, &bytes, PART), Seen::Clean);
        assert_eq!(g.close(PART, LEN, |_, _| false), Seen::Unread);
        for good in 0..4 {
            assert_eq!(close(&mut g, &bytes, PART), Seen::Clean);
            let reads = Cell::new(0);
            let seen = g.close(PART, LEN, |at, into| {
                into.copy_from_slice(&bytes[at..at + into.len()]);
                reads.replace(reads.get() + 1) != good
            });
            assert_eq!(seen, Seen::Unread, "read {good} fails");
        }
    }

    #[test]
    fn each_buffer_has_a_guard_of_its_own() {
        let mut all = Guards([const { (0, Guard::new()) }; BUFFERS], 0);
        let bytes = vec![3u8; LEN];
        for start in 1..=3 {
            close(all.of(start), &bytes, PART);
        }
        assert!((1..=3).all(|start| all.of(start).at[0] == Some(PART)));
        all.forget(2);
        assert_eq!([1, 2, 3].map(|start| all.of(start).at[0].is_some()), [true, false, true]);
        // Others at new places take the places in turn, with nothing left of those before.
        assert!((10..14).all(|start| all.of(start).at == [None; 2]));
    }

    #[test]
    fn a_byte_written_behind_the_front_is_found() {
        let was = vec![7u8; 1000];
        let mut now = was.clone();
        now[10] = 1;
        assert_eq!(changed_behind(&was, &now, 600), None);
        now[600] = 1;
        now[999] = 1;
        assert_eq!(changed_behind(&was, &now, 600), Some((600, 2)));
        assert_eq!(changed_behind(&was, &now, 1000), None);
    }
}

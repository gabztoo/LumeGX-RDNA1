//! The title's pools of wait events and of locks (`larp_game::hooks::WaitPools`), with an answer
//! for the moment when all are taken.
//!
//! A batch of jobs takes one of 40 events to wait on and gives it back at its end; a kind of hash
//! table takes one of 16 locks for as long as it lives. Which are free stands in a 64-bit mask.
//! The title's takers have two faults (title+0x55D43A0, title+0xAD5DB0). They clear the bit with a
//! 32-bit rotation, so whoever takes event 31 takes 32 to 39 out of the pool as well, for the rest
//! of the run. And they do not look whether the mask is empty: they then hand out place 64, which
//! is no event. A wait on it can end at once, its batch goes while workers still hold it, and
//! giving it back frees event 0, which is someone else's.
//!
//! [`install`] puts takers of ours in their place, which clear the one bit, and hand out an event or
//! a lock of ours when the title's are all taken. The functions that give back are replaced too, as
//! the title's work the place out from the address and would free the wrong one.
//!
//! Nobody waits for a free one here. The holder of an event waits for jobs, a job may begin a batch
//! of its own, and a table's lock is held for the table's life: a wait for either to come back could
//! be a wait for oneself. (Only where Windows makes no event any more is there nothing else to do.)
//!
//! `LARP_WAIT_POOLS=0`: the title's own functions stay.
//!
//! PengVIn found both faults (3480e17); the code here is our own.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use larp_game::hooks::{WaitPool, WaitPools};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent};

/// Takes the lowest set bit of `mask` among `of`, and only that one.
fn take_bit(mask: &AtomicU64, of: u64) -> Option<usize> {
    let mut free = mask.load(Ordering::Relaxed);
    loop {
        let bit = std::num::NonZeroU64::new(free & of)?.trailing_zeros();
        match mask.compare_exchange_weak(free, free & !(1 << bit), Ordering::AcqRel, Ordering::Relaxed) {
            Ok(_) => return Some(bit as usize),
            Err(now) => free = now,
        }
    }
}

/// One of ours: an event's handle in the first word, or a lock as the title lays it out.
#[derive(Default)]
#[repr(align(64))]
struct Spare([AtomicU64; 4]);

const SPARES: usize = 256;

struct Pool {
    what: &'static str,
    /// The title's mask and its first event or lock, as addresses, with their distance and count.
    mask: AtomicUsize,
    first: AtomicUsize,
    stride: usize,
    count: usize,
    /// Which of ours are free. They are never let go, so that one read late is still an event.
    free: [AtomicU64; SPARES / 64],
    spares: [Spare; SPARES],
    /// Makes one of ours ready to be handed out; false if Windows refuses.
    ready: fn(&Spare) -> bool,
    said: Once,
}

impl Pool {
    const fn new(what: &'static str, stride: usize, count: usize, ready: fn(&Spare) -> bool) -> Pool {
        Pool {
            what,
            mask: AtomicUsize::new(0),
            first: AtomicUsize::new(0),
            stride,
            count,
            free: [const { AtomicU64::new(!0) }; SPARES / 64],
            spares: [const { Spare([const { AtomicU64::new(0) }; 4]) }; SPARES],
            ready,
            said: Once::new(),
        }
    }

    /// The title's mask.
    fn mask(&self) -> &AtomicU64 {
        // SAFETY: stored before the hooks were placed; the title's data stays mapped, and all that
        // writes it does so with a locked instruction.
        unsafe { &*(self.mask.load(Ordering::Relaxed) as *const AtomicU64) }
    }

    fn take(&self) -> usize {
        loop {
            if let Some(i) = take_bit(self.mask(), (1 << self.count) - 1) {
                return self.first.load(Ordering::Relaxed) + i * self.stride;
            }
            self.said.call_once(|| {
                tracing::info!("the title's {} {} are all taken for the first time: more of ours are handed out", self.count, self.what);
            });
            if let Some(at) = self.take_spare() {
                return at;
            }
            std::thread::yield_now();
        }
    }

    fn take_spare(&self) -> Option<usize> {
        for (word, free) in self.free.iter().enumerate() {
            let Some(bit) = take_bit(free, !0) else { continue };
            let spare = &self.spares[word * 64 + bit];
            if (self.ready)(spare) {
                return Some(spare as *const Spare as usize);
            }
            free.fetch_or(1 << bit, Ordering::Release);
            return None;
        }
        // All of ours too: one more, which is not used again (`give` does not know it).
        let spare = Box::new(Spare::default());
        (self.ready)(&spare).then(|| Box::leak(spare) as *const Spare as usize)
    }

    fn give(&self, at: usize) {
        let place = |first: usize, stride: usize, count: usize| {
            at.checked_sub(first).map(|from| from / stride).filter(|&i| i < count)
        };
        if let Some(i) = place(self.first.load(Ordering::Relaxed), self.stride, self.count) {
            self.mask().fetch_or(1 << i, Ordering::Release);
        } else if let Some(i) = place(self.spares.as_ptr() as usize, size_of::<Spare>(), SPARES) {
            self.free[i / 64].fetch_or(1 << (i % 64), Ordering::Release);
        }
    }
}

/// An event as the title makes its own: it goes back by itself once a wait has ended.
fn ready_event(spare: &Spare) -> bool {
    let handle = spare.0[0].load(Ordering::Relaxed);
    // SAFETY: no name and no attributes; the handle is ours and never closed.
    unsafe {
        if handle != 0 {
            return ResetEvent(handle as HANDLE) != 0;
        }
        let made = CreateEventW(std::ptr::null(), 0, 0, std::ptr::null());
        spare.0[0].store(made as u64, Ordering::Release);
        !made.is_null()
    }
}

/// A lock as the title sets up its own (title+0x1CD7940). Like those it is not touched again when
/// it is handed out another time.
fn ready_lock(spare: &Spare) -> bool {
    const FRESH: [u64; 4] = [0xFFFF_FFFF_0000_0000, 127, 0, 1000 << 32];
    if spare.0[1].load(Ordering::Relaxed) == 0 {
        for (word, value) in spare.0.iter().zip(FRESH) {
            word.store(value, Ordering::Release);
        }
    }
    true
}

static EVENTS: Pool = Pool::new("wait events", 8, 40, ready_event);
static LOCKS: Pool = Pool::new("table locks", 32, 16, ready_lock);

extern "system" fn take_event() -> usize {
    EVENTS.take()
}
extern "system" fn give_event(at: usize) {
    EVENTS.give(at);
}
extern "system" fn take_lock() -> usize {
    LOCKS.take()
}
extern "system" fn give_lock(at: usize) {
    LOCKS.give(at);
}

/// Puts the functions above in place of the title's, if it is a build we have them for. Call before
/// the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(pools) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.wait_pools.as_ref()) else { return };
    if std::env::var("LARP_WAIT_POOLS").is_ok_and(|v| matches!(v.trim(), "0" | "off")) {
        tracing::info!("hook: the title's pools of wait events and table locks stay its own (LARP_WAIT_POOLS=0)");
        return;
    }
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; no title code runs yet.
    match unsafe { place(pools, base) } {
        Ok(()) => tracing::debug!("hook: the title's pools of wait events and table locks do not run dry"),
        Err(e) => tracing::warn!("hook: the title's pools of wait events and table locks not patched: {e}"),
    }
}

/// # Safety
/// `base` is where the title's image is mapped, and nothing of it runs.
unsafe fn place(pools: &WaitPools, base: usize) -> Result<(), String> {
    let each: [(&Pool, &WaitPool, usize, usize); 2] = [
        (&EVENTS, &pools.events, take_event as *const () as usize, give_event as *const () as usize),
        (&LOCKS, &pools.locks, take_lock as *const () as usize, give_lock as *const () as usize),
    ];
    // All four are compared whole before any is written: a taker of ours needs its giver.
    for (_, of, ..) in &each {
        for (rva, code) in [of.take, of.give] {
            // SAFETY: mapped code, by contract.
            if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, code.len()) } != code {
                return Err(format!("other code at title+{rva:#x}"));
            }
        }
    }
    for (pool, of, take, give) in each {
        pool.mask.store(base + of.mask, Ordering::Relaxed);
        pool.first.store(base + of.first, Ordering::Relaxed);
        // The giver first: alone it does what the title's does.
        for ((rva, code), hook) in [(of.give, give), (of.take, take)] {
            // SAFETY: a whole function, compared above, whose first instruction is seven bytes long;
            // ours has its signature, and nothing runs in it yet.
            unsafe { larp_loader::replace(base + rva, &code[..7], hook) }.map_err(|e| format!("title+{rva:#x}: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::sync::Barrier;
    use std::sync::atomic::AtomicU32;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_NOACCESS, VirtualAlloc};
    use windows_sys::Win32::System::Threading::{SetEvent, WaitForSingleObject};

    const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

    /// A pool with a mask and places of its own, never read.
    fn pool(mask: &AtomicU64, count: usize) -> Pool {
        let pool = Pool::new("test", 8, count, ready_event);
        pool.mask.store(mask as *const AtomicU64 as usize, Ordering::Relaxed);
        pool.first.store(0x1000, Ordering::Relaxed);
        pool
    }

    #[test]
    fn one_bit_is_taken_and_no_other() {
        let mask = AtomicU64::new((1 << 40) - 1);
        for i in 0..40 {
            assert_eq!(take_bit(&mask, (1 << 40) - 1), Some(i));
            assert_eq!(mask.load(Ordering::Relaxed), ((1 << 40) - 1) & !((2 << i) - 1), "after {i}");
        }
        assert_eq!(take_bit(&mask, (1 << 40) - 1), None);
        // A bit past the pool's places is none of them.
        mask.store(1 << 45, Ordering::Relaxed);
        assert_eq!(take_bit(&mask, (1 << 40) - 1), None);
    }

    /// Past the title's, ours; past ours, one more each time; each comes back to where it was.
    #[test]
    fn a_dry_pool_hands_out_events_of_ours() {
        let mask = AtomicU64::new((1 << 40) - 1);
        let pool = pool(&mask, 40);
        let taken: Vec<usize> = (0..40 + SPARES + 3).map(|_| pool.take()).collect();
        assert_eq!(taken.iter().collect::<HashSet<_>>().len(), taken.len());
        for (i, &at) in taken[..40].iter().enumerate() {
            assert_eq!(at, 0x1000 + 8 * i);
        }
        // SAFETY: those of ours hold a handle; a second `SetEvent` before a wait counts once.
        unsafe {
            for &at in &taken[40..] {
                let event = *(at as *const u64) as HANDLE;
                assert_eq!(WaitForSingleObject(event, 0), 0x102);
                assert_ne!(SetEvent(event), 0);
                assert_eq!(WaitForSingleObject(event, 0), 0);
                assert_eq!(WaitForSingleObject(event, 0), 0x102);
                SetEvent(event);
            }
        }
        // One of ours given back leaves the title's as they are, is taken next, and is not set.
        pool.give(taken[50]);
        assert_eq!(mask.load(Ordering::Relaxed), 0);
        assert_eq!(pool.take(), taken[50]);
        // SAFETY: as above.
        assert_eq!(unsafe { WaitForSingleObject(*(taken[50] as *const u64) as HANDLE, 0) }, 0x102);
        for &at in &taken {
            pool.give(at);
        }
        assert_eq!(mask.load(Ordering::Relaxed), (1 << 40) - 1);
        assert!(pool.free.iter().all(|w| w.load(Ordering::Relaxed) == !0));
    }

    /// Many threads, each with several at once, so that the pool runs dry all the time: nobody ever
    /// has what another has, and all are back at the end.
    #[test]
    fn many_threads_never_share_one() {
        const THREADS: usize = 24;
        let mask = AtomicU64::new((1 << 40) - 1);
        let pool = pool(&mask, 40);
        let held: Vec<AtomicU32> = (0..40 + SPARES).map(|_| AtomicU32::new(0)).collect();
        let place = |at: usize| match at.checked_sub(pool.spares.as_ptr() as usize) {
            Some(from) if from < size_of_val(&pool.spares) => 40 + from / size_of::<Spare>(),
            _ => (at - 0x1000) / 8,
        };
        let start = Barrier::new(THREADS);
        let ours = AtomicU32::new(0);
        std::thread::scope(|s| {
            for t in 0..THREADS {
                let (pool, held, start, ours) = (&pool, &held, &start, &ours);
                s.spawn(move || {
                    start.wait();
                    for round in 0..2000 {
                        let mine: Vec<usize> = (0..1 + (t + round) % 7).map(|_| pool.take()).collect();
                        for &at in &mine {
                            assert_eq!(held[place(at)].fetch_add(1, Ordering::AcqRel), 0, "{at:#x} is held already");
                            ours.fetch_add(u32::from(place(at) >= 40), Ordering::Relaxed);
                        }
                        for &at in &mine {
                            held[place(at)].fetch_sub(1, Ordering::AcqRel);
                            pool.give(at);
                        }
                    }
                });
            }
        });
        assert!(ours.load(Ordering::Relaxed) > 0, "the pool never ran dry: the test shows nothing");
        assert_eq!(mask.load(Ordering::Relaxed), (1 << 40) - 1);
        assert!(pool.free.iter().all(|w| w.load(Ordering::Relaxed) == !0));
    }

    /// The title's own four functions at their places in an image of nothing else: the faults as
    /// they are, then ours in their place. Another build's bytes are left alone.
    #[test]
    fn the_titles_functions_and_ours_in_their_place() {
        let pools = larp_game::hooks::hooks(BUILD).expect("the build").wait_pools.as_ref().expect("the build's pools");
        let size = pools.locks.mask + 0x1000;
        // SAFETY: a reserved range with the pages used in it committed; the functions are whole and
        // touch only the masks.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), size, MEM_RESERVE, PAGE_NOACCESS) as usize;
            assert_ne!(base, 0);
            let commit = |rva: usize| {
                assert!(!VirtualAlloc((base + rva) as *const _, 0x100, MEM_COMMIT, PAGE_EXECUTE_READWRITE).is_null());
            };
            for of in [&pools.events, &pools.locks] {
                commit(of.mask);
                commit(of.first);
                for (rva, code) in [of.take, of.give] {
                    commit(rva);
                    std::ptr::copy_nonoverlapping(code.as_ptr(), (base + rva) as *mut u8, code.len());
                }
            }
            let taker = |of: &WaitPool| std::mem::transmute::<usize, extern "system" fn() -> usize>(base + of.take.0);
            let giver = |of: &WaitPool| std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(base + of.give.0);
            let (events, locks) = (&pools.events, &pools.locks);
            let mask = |of: &WaitPool| &*((base + of.mask) as *const AtomicU64);
            let full = |of: &WaitPool| (1u64 << of.count) - 1;

            // The title's: event 31 takes 32 to 39 with it, then place 64 is handed out, and giving
            // that back frees event 0.
            mask(events).store(full(events), Ordering::Relaxed);
            for i in 0..32 {
                assert_eq!(taker(events)(), base + events.first + 8 * i);
            }
            assert_eq!(mask(events).load(Ordering::Relaxed), 0);
            assert_eq!(taker(events)(), base + events.first + 8 * 64);
            giver(events)(base + events.first + 8 * 64);
            assert_eq!(mask(events).load(Ordering::Relaxed), 1);
            mask(locks).store(0, Ordering::Relaxed);
            assert_eq!(taker(locks)(), base + locks.first + 32 * 64);

            // One byte of another build: nothing is written.
            let odd = (base + locks.give.0 + 20) as *mut u8;
            let was = odd.read();
            odd.write(was ^ 1);
            assert!(place(pools, base).is_err());
            assert_eq!(std::slice::from_raw_parts((base + events.take.0) as *const u8, events.take.1.len()), events.take.1);
            odd.write(was);

            place(pools, base).expect("placed");
            for of in [events, locks] {
                mask(of).store(full(of), Ordering::Relaxed);
                let taken: Vec<usize> = (0..of.count + 10).map(|_| taker(of)()).collect();
                for (i, &at) in taken[..of.count].iter().enumerate() {
                    assert_eq!(at, base + of.first + of.stride * i);
                }
                assert!(taken[of.count..].iter().all(|at| !(base..base + size).contains(at)));
                assert_eq!(taken.iter().collect::<HashSet<_>>().len(), taken.len());
                for &at in &taken {
                    giver(of)(at);
                }
                assert_eq!(mask(of).load(Ordering::Relaxed), full(of));
            }
            let lock = LOCKS.spares[0].0.each_ref().map(|w| w.load(Ordering::Relaxed));
            assert_eq!(lock, [0xFFFF_FFFF_0000_0000, 127, 0, 1000 << 32]);
        }
    }
}

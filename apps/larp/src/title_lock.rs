//! The title's own lock (`larp_game::hooks::TitleLock`), so that a thread that runs may take it.
//!
//! It guards the title's main heap among much else. While nobody waits for it, it is one exchange.
//! Once one thread sleeps for it, though, the title's hands it on: whoever gives it wakes the next
//! in line, the lock counts as taken until that thread has run, and every thread that comes meanwhile
//! goes to the end of the line. Where all processors are busy, a thread that was woken waits its
//! turn for one. So a lock that is held for less than a microsecond at a time is passed down a row of
//! sleepers, each of them milliseconds late, and all of the title's jobs that want a piece of
//! memory stand still. A console has a processor free for each of its workers and does not see this.
//!
//! Here the lock is free the moment it is given. A thread that runs takes it; the one that was woken
//! tries when it gets its turn, and sleeps again if somebody has it. Who comes first when two want it
//! is no more certain in the title's.
//!
//! The word keeps its form (the holder in the high half, -1 for nobody; the low half not 0 while it
//! is held), as the title's look-without-waiting reads and writes it too: low 1 is held, 2 held
//! with somebody asleep for it. A free lock is always the same word, so it can be taken by one
//! exchange by any of them. The semaphore at +8 is not used any more.
//!
//! A giver wakes one sleeper, and where all processors are busy that one has to wait for its turn while the
//! lock is free and the others sleep on. So nobody sleeps longer than about a millisecond (`LOOK_AGAIN_MS`)
//! before it looks for itself: the thread that mixes the sound has the highest priority of the title's, gets a
//! processor at once and must not be left to a job worker's turn.
//!
//! Not set: on with `FEW_PROCESSORS` or fewer for this process. `LARP_TITLE_LOCK=1`: on whatever the
//! processor; `0`: the title's own.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

use larp_game::hooks::TitleLock;
use windows_sys::Win32::System::Threading::{GetCurrentThreadId, WaitOnAddress, WakeByAddressSingle};

/// A lock as the title lays it out.
#[repr(C)]
struct Lock {
    word: AtomicU64,
    _semaphore: AtomicU64,
    /// How often its holder took it: written by the holder alone.
    times: AtomicU32,
    _pad: [u32; 2],
    /// How often the title looks again before it sleeps.
    looks: u32,
}

const NOBODY: u64 = 0xFFFF_FFFF_0000_0000;
const HELD: u64 = 1;
const AWAITED: u64 = 2;
const LOW: u64 = 0xFFFF_FFFF;

/// At most this many looks before a thread sleeps: longer than the title holds its heap's lock, and
/// far shorter than a sleep.
const MOST_LOOKS: u32 = 100;

/// The longest sleep before a thread looks for itself (the process asks Windows for 1 ms clocks at its start).
const LOOK_AGAIN_MS: u32 = 1;

/// With this many hardware threads or fewer for the process, the title's workers keep each other off them.
const FEW_PROCESSORS: usize = 8;

impl Lock {
    fn take(&self) {
        // SAFETY: no arguments.
        let me = u64::from(unsafe { GetCurrentThreadId() }) << 32;
        match self.word.compare_exchange(NOBODY, me | HELD, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => self.times.store(1, Ordering::Relaxed),
            // Only this thread writes its own number there.
            Err(now) if now & !LOW == me => self.times.store(self.times.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed),
            Err(_) => self.take_contended(me),
        }
    }

    /// The word once nobody has it, or somebody sleeps for it, or it was looked at often enough.
    fn look(&self) -> u64 {
        for _ in 0..self.looks.min(MOST_LOOKS) {
            let now = self.word.load(Ordering::Relaxed);
            if now & LOW != HELD {
                return now;
            }
            std::hint::spin_loop();
        }
        self.word.load(Ordering::Relaxed)
    }

    #[cold]
    fn take_contended(&self, me: u64) {
        let mut now = self.look();
        // One that has not slept leaves nobody behind that it knows of.
        let mut mine = me | HELD;
        let mut slept_from = None;
        loop {
            if now == NOBODY {
                match self.word.compare_exchange(NOBODY, mine, Ordering::Acquire, Ordering::Relaxed) {
                    Ok(_) => {
                        self.times.store(1, Ordering::Relaxed);
                        if let Some(since) = slept_from {
                            SLEPT.count(since);
                        }
                        return;
                    }
                    Err(other) => {
                        now = other;
                        continue;
                    }
                }
            }
            let awaited = now & !LOW | AWAITED;
            if now != awaited
                && let Err(other) = self.word.compare_exchange(now, awaited, Ordering::Relaxed, Ordering::Relaxed)
            {
                now = other;
                continue;
            }
            slept_from.get_or_insert_with(Instant::now);
            // SAFETY: the lock's word and a value to compare it with, eight bytes each.
            let woken = unsafe { WaitOnAddress((&raw const self.word).cast(), (&raw const awaited).cast(), 8, LOOK_AGAIN_MS) } != 0;
            // Others may still sleep: whoever slept takes it as awaited, so that its giver wakes one.
            mine = me | AWAITED;
            now = self.look();
            if !woken && now == NOBODY {
                SLEPT.by_itself.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn give(&self) {
        let times = self.times.load(Ordering::Relaxed);
        self.times.store(times.wrapping_sub(1), Ordering::Relaxed);
        if times == 1 && self.word.swap(NOBODY, Ordering::Release) & LOW == AWAITED {
            // SAFETY: the address alone is used; the lock may be gone by now.
            unsafe { WakeByAddressSingle((&raw const self.word).cast()) };
            SLEPT.line();
        }
    }
}

/// Since the last line: how often a thread had to sleep until it had a lock, the microseconds from its first sleep
/// until then, together and the longest, and how often one that nobody woke found the lock free; when the line was.
struct Slept {
    times: AtomicU64,
    us: AtomicU64,
    longest_us: AtomicU64,
    by_itself: AtomicU64,
    line_at_ms: AtomicU64,
}

static SLEPT: Slept = Slept {
    times: AtomicU64::new(0),
    us: AtomicU64::new(0),
    longest_us: AtomicU64::new(0),
    by_itself: AtomicU64::new(0),
    line_at_ms: AtomicU64::new(0),
};

impl Slept {
    fn count(&self, since: Instant) {
        let us = since.elapsed().as_micros() as u64;
        self.times.fetch_add(1, Ordering::Relaxed);
        self.us.fetch_add(us, Ordering::Relaxed);
        self.longest_us.fetch_max(us, Ordering::Relaxed);
    }

    /// Once a minute, by a thread that has just given a lock.
    fn line(&self) {
        static BEGAN: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        let now = BEGAN.elapsed().as_millis() as u64;
        let last = self.line_at_ms.load(Ordering::Relaxed);
        if now < last + 60_000 || self.line_at_ms.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
            return;
        }
        let take = |of: &AtomicU64| of.swap(0, Ordering::Relaxed);
        tracing::info!(
            "the title's own locks (LARP_TITLE_LOCK), in {} s: {} waits asleep for one, {} ms together, {} ms at most; {} times one that nobody woke found it free",
            (now - last) / 1000,
            take(&self.times),
            take(&self.us) / 1000,
            take(&self.longest_us) / 1000,
            take(&self.by_itself)
        );
    }
}

/// # Safety
/// `at` is a lock of the title's.
unsafe fn lock<'a>(at: usize) -> &'a Lock {
    // SAFETY: by the contract; all its code reads and writes the fields as here.
    unsafe { &*(at as *const Lock) }
}

extern "system" fn take(at: usize) {
    // SAFETY: the title's callers give a lock.
    unsafe { lock(at) }.take();
}

extern "system" fn give(at: usize) {
    // SAFETY: as above.
    unsafe { lock(at) }.give();
}

extern "system" fn take_made(at: usize) {
    // SAFETY: as above, or one not set up yet.
    let lock = unsafe { lock(at) };
    if lock.word.load(Ordering::Relaxed) != 0 {
        lock.take();
    }
}

extern "system" fn give_made(at: usize) {
    // SAFETY: as above.
    let lock = unsafe { lock(at) };
    if lock.word.load(Ordering::Relaxed) != 0 {
        lock.give();
    }
}

/// Puts the functions above in place of the title's, on a processor with few threads or if asked for, and if it is
/// a build we have them for. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let processors = larp_gpu::threadpol::usable_processors();
    if !larp_core::switch::on_or("LARP_TITLE_LOCK", processors <= FEW_PROCESSORS) {
        return;
    }
    let Some(of) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.title_lock.as_ref()) else {
        if larp_core::switch::is_set("LARP_TITLE_LOCK") {
            tracing::warn!("hook: LARP_TITLE_LOCK has nothing to do: the lock of this build is not known");
        }
        return;
    };
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; no title code runs yet.
    match unsafe { place(of, base) } {
        Ok(()) => tracing::info!("hook: the title's own lock goes to a thread that runs, not to the next in line ({processors} hardware threads; LARP_TITLE_LOCK=0 leaves it as it was)"),
        Err(e) => tracing::warn!("hook: the title's own lock stays as it is: {e}"),
    }
}

/// # Safety
/// `base` is where the title's image is mapped, and nothing of it runs.
unsafe fn place(of: &TitleLock, base: usize) -> Result<(), String> {
    let each = [
        (of.take, take as *const () as usize),
        (of.give, give as *const () as usize),
        (of.take_made, take_made as *const () as usize),
        (of.give_made, give_made as *const () as usize),
    ];
    // All are compared before any is written: a lock taken in one way cannot be given in the other.
    for ((rva, code), _) in each {
        // SAFETY: mapped code, by contract.
        if unsafe { std::slice::from_raw_parts((base + rva) as *const u8, code.len()) } != code {
            return Err(format!("other code at title+{rva:#x}"));
        }
    }
    for ((rva, code), hook) in each {
        // SAFETY: a whole function of the title's, compared above; ours has its signature and nothing
        // runs in it yet. One that fails after another went in must not go on.
        unsafe { larp_loader::replace(base + rva, code, hook) }.unwrap_or_else(|e| panic!("the title's lock is replaced in part: title+{rva:#x}: {e}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;

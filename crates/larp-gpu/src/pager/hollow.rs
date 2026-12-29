//! The arena's pages that hold only loaded textures' bytes, given back to
//! the system once those are on the card (`crate::streamed::placed`).
//!
//! Such a page stays part of a chunk the title holds, with nothing in it. Its
//! content given up alone (`DiscardVirtualMemory`) leaves it committed: some
//! 240 MB of Windows' commit limit in play. So the pages are decommitted, a
//! hollow in their block. That is also the cheaper call: 1 MB in 0.05 ms
//! against 0.3 (Windows 11).
//!
//! **When they come back.** A hand-out commits the whole of what it hands out
//! ([`super::State::commit`]), so a block freed and taken again is whole, or
//! the hand-out is refused as ever. Only blocks of two pages (64 KiB) and more
//! are made hollow: a block of one page can become a small page
//! ([`super::State::unslot`]), whose slots are handed out with no commit.
//! What is no such block has its content given up as before.
//!
//! **What may still look there.** Nothing needs the bytes (they were given up
//! before, too), but a look must not fail as a whole or end the run:
//! - the kernel, for us or the title (a copy that passes over a chunk, a read
//!   of a file, a write back of what the card made), faults nowhere: the pages
//!   are committed ahead of it ([`fill`], by `crate::wcdemand::touch`, which
//!   all of those go through);
//! - code of the title's or ours faults, and the handler commits the page
//!   ([`install`]); counted, the first ones said.
//!
//! At the commit limit the system may refuse to have a page back. It is then
//! asked for again for some seconds, with the memory reserve let go and the
//! page file asked to grow (`crate::shortmem::block_refused`, as for any block
//! the run cannot do without); refused still, the page is said and named in a
//! crash record (`larp_core::refused`), as the access that needs it ends the
//! run at an address that says nothing of memory.
//!
//! Windows' record of written pages covers a range whether committed or not.
//!
//! **Marked before gone.** A page is marked as long as some of it may be gone:
//! the handler, which takes no lock, leaves an access of any other to end the run.
//! A kernel's look at a neighbour in the same 64 KiB commits what is there still
//! and takes the mark away; between the mark and the pages' going that left them
//! gone and unmarked. So the two take turns ([`GATE`]), and the mark is set
//! again right before the pages go. A kernel's read that failed is made again
//! under the gate ([`with_whole`]), as others of its pages may go at any time.
//!
//! `LARP_ARENA_DECOMMIT=0`: the pages stay committed.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::{ARENA, COMMITTED, DECOMMITS, PAGE, SYSTEM_NS, State, add, in_arena, state};

/// The pages (64 KiB) an arena has at most here: 32 GiB. One further up is
/// not made hollow.
const PAGES: usize = (32 << 30) / PAGE;
/// By page of the arena: whether some of it was decommitted in a live block.
static HOLLOW: [AtomicU64; PAGES / 64] = [const { AtomicU64::new(0) }; PAGES / 64];
/// Since the start: bytes decommitted, times a kernel's look had pages
/// committed again and accesses that did.
static COUNT: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Held while a range's pages are marked and go, and while marked ones are
/// committed again and their mark is taken. Nothing else is taken under it; the
/// handler for an access does not take it.
static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn gate() -> std::sync::MutexGuard<'static, ()> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// For tests: run by [`empty`] once its ranges are noted and none is gone yet.
#[cfg(test)]
static NOTED: std::sync::Mutex<Option<Box<dyn Fn() + Send>>> = std::sync::Mutex::new(None);

const EMPTIED: usize = 0;
const FILLED: usize = 1;
const TOUCHED: usize = 2;

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_ARENA_DECOMMIT", "loaded textures' emptied pages in the streaming arena decommitted")
}

/// The page of the arena `at` lies in, if its state is kept.
fn page_of(at: usize) -> Option<usize> {
    let base = ARENA[0].load(Relaxed);
    in_arena(at, 1).then(|| (at - base) / PAGE).filter(|&p| p < PAGES)
}

fn is(page: usize) -> bool {
    HOLLOW[page / 64].load(Relaxed) >> (page % 64) & 1 != 0
}

/// Marks the pages `[a, b)` lies in: false if their state is not kept.
fn mark(a: usize, b: usize) -> bool {
    let Some((from, to)) = page_of(a).zip(page_of(b - 1)) else { return false };
    for page in from..=to {
        HOLLOW[page / 64].fetch_or(1 << (page % 64), Relaxed);
    }
    true
}

/// The pages of `[at, at + len)`, a block that is live no more or was filled:
/// whole or gone, and none is hollow.
pub(super) fn clear(at: usize, len: usize) {
    for page in (at..at + len).step_by(PAGE).filter_map(page_of) {
        if is(page) {
            HOLLOW[page / 64].fetch_and(!(1 << (page % 64)), Relaxed);
        }
    }
}

/// Decommits what lies in blocks of several pages of `ranges` (4 KiB pages of
/// chunks the title has just placed, sorted and apart, which nothing needs
/// again): what is left to be given up another way, and the bytes done.
pub(crate) fn empty(ranges: &[(usize, usize)]) -> (Vec<(usize, usize)>, u64) {
    use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
    if ranges.is_empty() || !on() {
        return (ranges.to_vec(), 0);
    }
    install();
    let mine: Vec<bool> = {
        let mut state = state();
        let Some(st) = state.as_mut() else { return (ranges.to_vec(), 0) };
        ranges.iter().map(|&(a, b)| st.hollow(a, b)).collect()
    };
    #[cfg(test)]
    if let Some(noted) = NOTED.lock().unwrap().as_ref() {
        noted();
    }
    let (mut left, mut done) = (Vec::new(), 0);
    let started = std::time::Instant::now();
    for (&(a, b), mine) in ranges.iter().zip(mine) {
        // SAFETY: committed pages of a live block of the arena's, whose chunk
        // the title is placing on this thread, so that it is not freed
        // meanwhile; nothing needs their bytes (the caller's).
        let gone = mine && {
            let _gate = gate();
            // (A look since they were noted may have taken the marks.)
            mark(a, b);
            unsafe { VirtualFree(a as *mut _, b - a, MEM_DECOMMIT) != 0 }
        };
        if gone {
            add(DECOMMITS, 1);
            done += (b - a) as u64;
        } else {
            if mine {
                state().as_mut().into_iter().for_each(|st| st.solid(a, b));
            }
            left.push((a, b));
        }
    }
    add(SYSTEM_NS, started.elapsed().as_nanos() as u64);
    COMMITTED.fetch_sub(done, Relaxed);
    COUNT[EMPTIED].fetch_add(done, Relaxed);
    (left, done)
}

impl State {
    /// The live block `[a, b)` lies in, by its first page, if it has several.
    fn several(&self, a: usize, b: usize) -> Option<u32> {
        let page = self.page_of(a)?;
        let (&first, block) = self.blocks.range(..=page).next_back()?;
        let end = self.address(first) + block.committed as usize * PAGE;
        (block.order > 0 && a >= self.address(first) && b <= end).then_some(first)
    }

    /// Notes `[a, b)` as about to be decommitted: false if it is not to be.
    fn hollow(&mut self, a: usize, b: usize) -> bool {
        let Some(first) = self.several(a, b) else { return false };
        if !mark(a, b) {
            return false;
        }
        *self.holes.entry(first).or_default() += b - a;
        true
    }

    /// `[a, b)`, noted by [`State::hollow`], stayed committed.
    fn solid(&mut self, a: usize, b: usize) {
        if let Some(bytes) = self.several(a, b).and_then(|first| self.holes.get_mut(&first)) {
            *bytes = bytes.saturating_sub(b - a);
        }
    }
}

/// The marked pages `[at, at + len)` touches; none before anything was emptied.
fn marked(at: usize, len: usize) -> impl Iterator<Item = usize> {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    let (from, to) = (at.max(base), at.saturating_add(len).min(base + size));
    let none = COUNT[EMPTIED].load(Relaxed) == 0 || len == 0 || from >= to;
    let pages = if none { 0..0 } else { (from - base) / PAGE..((to - base).div_ceil(PAGE)).min(PAGES) };
    pages.filter(|&p| is(p))
}

/// The kernel is about to read or write `[at, at + len)`: what of it was
/// decommitted in a live block is committed again (zeros, as after a page's
/// content was given up). Whether some was.
#[inline]
pub(crate) fn fill(at: usize, len: usize) -> bool {
    marked(at, len).next().is_some() && back([(at, len)], || ()).is_some_and(|(filled, ())| filled)
}

/// `run`, with all of `ranges` committed and none of it going until it is done:
/// for a kernel's read that failed. `None` where they do not touch the arena, or
/// a page stays gone. (To have the pages back and read again was not enough: a
/// range is emptied once, but a placement empties many, and the next one in the
/// same read or the same 64 KiB could go between the two. And where another
/// thread had the pages back first, there was nothing to do and no second read.)
pub(crate) fn with_whole<const N: usize, T>(ranges: [(usize, usize); N], run: impl FnMut() -> T) -> Option<T> {
    let any = COUNT[EMPTIED].load(Relaxed) != 0 && ranges.iter().any(|&(at, len)| touches_arena(at, len));
    if any { back(ranges, run).map(|(_, done)| done) } else { None }
}

fn touches_arena(at: usize, len: usize) -> bool {
    let (base, size) = (ARENA[0].load(Relaxed), ARENA[1].load(Relaxed));
    len != 0 && at < base + size && at.saturating_add(len) > base
}

/// The marked pages of `ranges` committed, then `run`, with the gate held over
/// both: whether there were any, and its answer. `None`: a page stays gone (said).
/// The gate is let go between two tries: pages that go meanwhile are commit for
/// this one.
fn back<const N: usize, T>(ranges: [(usize, usize); N], mut run: impl FnMut() -> T) -> Option<(bool, T)> {
    let base = ARENA[0].load(Relaxed);
    let (mut filled, mut last) = (false, 0);
    let done = insisted(PAGE, || {
        let _gate = gate();
        for page in ranges.iter().flat_map(|&(at, len)| marked(at, len)) {
            last = base + page * PAGE;
            commit(last, PAGE)?;
            HOLLOW[page / 64].fetch_and(!(1 << (page % 64)), Relaxed);
            COUNT[FILLED].fetch_add(1, Relaxed);
            filled = true;
        }
        Ok(run())
    });
    match done {
        Ok(done) => Some((filled, done)),
        Err(error) => {
            stays_gone(last, error);
            None
        }
    }
}

/// Pages of a live block committed; the system's error where it refuses.
fn commit(at: usize, len: usize) -> Result<(), u32> {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, PAGE_READWRITE, VirtualAlloc};
    #[cfg(test)]
    if let Some(error) = tests::made_up() {
        return Err(error);
    }
    // SAFETY: pages of the arena's reservation, in what a live block has
    // committed but for its hollows; a committed page stays as it is.
    if unsafe { VirtualAlloc(at as *const _, len, MEM_COMMIT, PAGE_READWRITE) }.is_null() {
        // SAFETY: a plain call.
        return Err(unsafe { GetLastError() });
    }
    Ok(())
}

/// `ask`, for `size` bytes, made again while the system lacks memory for it
/// (module notes); another error does not pass with time. Called in a fault:
/// takes no lock a faulting thread may hold, allocates nothing.
fn insisted<T>(size: usize, mut ask: impl FnMut() -> Result<T, u32>) -> Result<T, u32> {
    use windows_sys::Win32::Foundation::{ERROR_COMMITMENT_LIMIT, ERROR_NO_SYSTEM_RESOURCES, ERROR_NOT_ENOUGH_MEMORY};
    let mut tries = 0;
    loop {
        match ask() {
            Err(ERROR_COMMITMENT_LIMIT | ERROR_NO_SYSTEM_RESOURCES | ERROR_NOT_ENOUGH_MEMORY)
                if crate::shortmem::block_refused(size, tries) =>
            {
                tries += 1;
            }
            done => return done,
        }
    }
}

/// The page at `at` was refused for good.
#[cold]
fn stays_gone(at: usize, error: u32) {
    let left = crate::commitmem::left();
    let n = larp_core::refused::note(at, error, left);
    if n <= 4 || n.is_power_of_two() {
        tracing::error!(
            n,
            at = format_args!("{at:#x}"),
            error,
            "streamed memory: Windows does not give a page of emptied texture memory back, {} MB of commit left. What \
             needs it fails, and the game may close. A larger page file (or one Windows manages), or closing other \
             programs, prevents it (LARP_ARENA_DECOMMIT=0 keeps such pages)",
            left >> 20
        );
    }
}

/// Whether the 4 KiB page at `at` can be read and written.
fn whole(at: usize) -> bool {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery};
    // SAFETY: plain data the query fills in.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a sized out structure.
    let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    got != 0 && info.State == MEM_COMMIT && info.Protect == PAGE_READWRITE
}

/// Installs the handler for an access of a hollow page, once.
fn install() {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
    };
    unsafe extern "system" fn touched(info: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: the system passes the exception being dispatched.
        let r = unsafe { &*(*info).ExceptionRecord };
        if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
            return EXCEPTION_CONTINUE_SEARCH;
        }
        let (what, at) = (r.ExceptionInformation[0], r.ExceptionInformation[1]);
        // (No lock: the thread may hold any. The page stays marked, as the
        // rest of its 64 KiB may be gone still.)
        let Some(page) = page_of(at).filter(|_| what <= 1) else { return EXCEPTION_CONTINUE_SEARCH };
        let small = at & !0xFFF;
        // (Another thread may have had the page back since the access, or between two tries.)
        let mut had = false;
        let back = insisted(0x1000, || {
            if is(page) {
                return commit(small, 0x1000).map(|()| true);
            }
            had = true;
            Ok(whole(small))
        });
        match back {
            Ok(true) => {}
            Ok(false) => return EXCEPTION_CONTINUE_SEARCH,
            Err(error) => {
                stays_gone(small, error);
                return EXCEPTION_CONTINUE_SEARCH;
            }
        }
        if had {
            return EXCEPTION_CONTINUE_EXECUTION;
        }
        let n = COUNT[TOUCHED].fetch_add(1, Relaxed) + 1;
        if n <= 4 || n.is_power_of_two() {
            // (Not on a thread at its very end, which has no thread-locals for it.)
            larp_core::tls::with(|| {
                tracing::warn!(
                    n,
                    at = format_args!("{at:#x}"),
                    code = format_args!("{:#x}", r.ExceptionAddress as usize),
                    write = what == 1,
                    "streamed memory: an access of a loaded texture's page given back to the system, the page committed again"
                );
            });
        }
        EXCEPTION_CONTINUE_EXECUTION
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // SAFETY: a handler that reads the record it is given and commits pages of
    // the arena's.
    ONCE.call_once(|| unsafe {
        AddVectoredExceptionHandler(1, Some(touched));
    });
}

/// For the account's line: the arena's bytes committed now, those of live
/// blocks that are decommitted, and [`COUNT`].
pub(crate) fn figures() -> [u64; 5] {
    let holes = state().as_ref().map_or(0, |s| s.holes.values().sum::<usize>() as u64);
    let count = |i: usize| COUNT[i].load(Relaxed);
    [COMMITTED.load(Relaxed), holes, count(EMPTIED), count(FILLED), count(TOUCHED)]
}

#[cfg(test)]
mod tests {
    use super::super::{Buddy, Kind, tests::title_of_statics};
    use super::*;
    use std::sync::atomic::AtomicU32;
    use windows_sys::Win32::Foundation::{ERROR_COMMITMENT_LIMIT, ERROR_INVALID_ADDRESS};
    use windows_sys::Win32::System::Memory::*;

    /// How many of the next commits are refused, and with what. (One test commits here at a time,
    /// `title_of_statics`.)
    static REFUSE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

    pub(super) fn made_up() -> Option<u32> {
        let refused = REFUSE[0].fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1)).is_ok();
        refused.then(|| REFUSE[1].load(Relaxed))
    }

    fn refuse(times: u32, error: u32) {
        REFUSE[1].store(error, Relaxed);
        REFUSE[0].store(times, Relaxed);
        // (The next access may be answered by the handler, on this thread.)
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }

    fn refusals_left() -> u32 {
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
        REFUSE[0].load(Relaxed)
    }

    #[test]
    fn a_refused_page_is_asked_for_again_only_for_want_of_memory() {
        let asked = |refusals: u32, error: u32| {
            let mut asks = 0;
            let got = insisted(PAGE, || {
                asks += 1;
                if asks <= refusals { Err(error) } else { Ok(asks) }
            });
            (got, asks)
        };
        assert_eq!(asked(0, ERROR_COMMITMENT_LIMIT), (Ok(1), 1));
        assert_eq!(asked(2, ERROR_COMMITMENT_LIMIT), (Ok(3), 3));
        assert_eq!(asked(2, ERROR_INVALID_ADDRESS), (Err(ERROR_INVALID_ADDRESS), 1));
    }

    /// The bytes of `[at, at + len)` committed, as the system says.
    fn committed(at: usize, len: usize) -> usize {
        let (mut from, mut sum) = (at, 0);
        while from < at + len {
            // SAFETY: plain data the query fills in.
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            // SAFETY: a sized out structure.
            unsafe { VirtualQuery(from as *const _, &mut info, size_of_val(&info)) };
            let end = (info.BaseAddress as usize + info.RegionSize).min(at + len);
            if info.State == MEM_COMMIT {
                sum += end - from;
            }
            from = end;
        }
        sum
    }

    #[test]
    fn emptied_pages_leave_the_commit_and_come_back_whole() {
        const KB: usize = 1 << 10;
        let _serial = title_of_statics(0, 2000 << 20);
        const LEN: usize = 64 * PAGE;
        const WATCHED: u32 = 0x20_0000;
        // SAFETY: a new reservation, the test's own, watched as the arena is.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | WATCHED, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let arena = [ARENA[0].swap(base, Relaxed), ARENA[1].swap(LEN, Relaxed)];
        *state() = Some(State::new(base, 64));
        let with = |f: &mut dyn FnMut(&mut State)| f(state().as_mut().unwrap());
        let (mut large, mut one) = (0, 0);
        with(&mut |st| {
            large = st.block(5 * PAGE as u64, Kind::Gpu).unwrap();
            one = st.block(PAGE as u64, Kind::Gpu).unwrap();
        });
        let before = COMMITTED.load(Relaxed);
        for at in (large..large + 5 * PAGE).step_by(4 * KB) {
            // SAFETY: the block's committed pages.
            unsafe { (at as *mut u8).write_volatile(7) };
        }
        // Two runs in the large block, one in a block of one page and one in none.
        let runs = [
            (large + 4 * KB, large + 100 * KB),
            (large + 2 * PAGE, large + 4 * PAGE),
            (one + 4 * KB, one + 8 * KB),
            (base + 40 * PAGE, base + 41 * PAGE),
        ];
        let gone = 96 * KB + 2 * PAGE;
        let (left, done) = empty(&runs);
        assert_eq!((left, done), (runs[2..].to_vec(), gone as u64));
        assert_eq!(committed(large, 5 * PAGE), 5 * PAGE - gone);
        assert_eq!(before - COMMITTED.load(Relaxed), gone as u64);
        // The title's other bytes there stay.
        // SAFETY: committed pages of the block.
        assert!([large, large + 100 * KB, large + 4 * PAGE].iter().all(|&at| unsafe { (at as *const u8).read_volatile() } == 7));

        // A copy by the kernel that passes over it all.
        let mut bytes = vec![1u8; 5 * PAGE];
        assert!(crate::host::read_into(large as *const u8, &mut bytes));
        assert_eq!((bytes[0], bytes[8 * KB], bytes[3 * PAGE], bytes[4 * PAGE]), (7, 0, 0, 7));
        assert_eq!(committed(large, 5 * PAGE), 5 * PAGE);

        // An access of the title's.
        with(&mut |st| assert!(st.hollow(large + 2 * PAGE, large + 4 * PAGE)));
        // SAFETY: the pages noted as hollow.
        unsafe { VirtualFree((large + 2 * PAGE) as *mut _, 2 * PAGE, MEM_DECOMMIT) };
        // SAFETY: inside the block; the handler commits it.
        unsafe {
            assert_eq!(((large + 3 * PAGE) as *const u8).read_volatile(), 0);
            ((large + 3 * PAGE) as *mut u8).write_volatile(9);
            assert_eq!(((large + 3 * PAGE) as *const u8).read_volatile(), 9);
        }
        assert_eq!(committed(large + 2 * PAGE, 2 * PAGE), 4 * KB);

        // Refused a few times: an access and a kernel's look have their page all the same.
        assert_eq!(larp_core::refused::line(), "");
        refuse(2, ERROR_COMMITMENT_LIMIT);
        // SAFETY: inside the block; the handler commits it.
        assert_eq!(unsafe { ((large + 2 * PAGE) as *const u8).read_volatile() }, 0);
        assert_eq!((refusals_left(), committed(large + 2 * PAGE, 2 * PAGE)), (0, 8 * KB));
        refuse(1, ERROR_COMMITMENT_LIMIT);
        assert!(fill(large + 3 * PAGE, 1));
        assert_eq!((refusals_left(), committed(large + 3 * PAGE, PAGE)), (0, PAGE));
        assert_eq!(larp_core::refused::line(), "");
        // Refused for good (an error that no waiting mends): a crash record will name the page.
        refuse(1, ERROR_INVALID_ADDRESS);
        assert!(!fill(large + 2 * PAGE, 1));
        let line = larp_core::refused::line();
        assert!(line.contains(&format!("{:#x} (error {ERROR_INVALID_ADDRESS}", large + 2 * PAGE)), "{line}");
        assert!(is(page_of(large + 2 * PAGE).unwrap()), "gone still, and marked");

        // A look at a neighbour in the same 64 KiB between the note of a range and its
        // going: the page stays marked, so a stray access finds its bytes, not the end.
        let was = (COMMITTED.load(Relaxed), state().as_ref().unwrap().holes.clone());
        let (run, neighbour) = ((large + 8 * KB, large + 16 * KB), large + 32 * KB);
        let filled = COUNT[FILLED].load(Relaxed);
        assert!(crate::host::read_into(large as *const u8, &mut bytes));
        *NOTED.lock().unwrap() = Some(Box::new(move || {
            let mut four = [1u8; 4];
            assert!(crate::host::read_into(neighbour as *const u8, &mut four));
            assert!(!is(page_of(neighbour).unwrap()), "the look took the mark");
        }));
        assert_eq!(empty(&[run]).1, 8 * KB as u64);
        *NOTED.lock().unwrap() = None;
        assert!(COUNT[FILLED].load(Relaxed) > filled);
        assert_eq!(committed(run.0, 8 * KB), 0);
        assert!(is(page_of(run.0).unwrap()), "gone and not marked");
        // SAFETY: inside the block; the handler commits it.
        assert_eq!(unsafe { (run.0 as *const u8).read_volatile() }, 0);

        // Pages that go between a read's look and the read, neighbours of one 64 KiB and a run
        // further on, each time it looks: the read has them all back, and none goes meanwhile.
        let far = (large + 2 * PAGE, large + 3 * PAGE);
        for _ in 0..20 {
            assert!(empty(&[run, (neighbour, neighbour + 4 * KB), far]).0.is_empty());
            assert_eq!(with_whole([(large, 5 * PAGE)], || committed(large, 5 * PAGE)), Some(5 * PAGE));
            // Another thread had them back first: the read is made again all the same.
            assert_eq!(with_whole([(large, 5 * PAGE)], || 1), Some(1));
        }
        assert_eq!(with_whole([(base + 64 * PAGE, 1)], || 1), None, "past the arena");

        // Several at once empty and read the same pages, more than one empty to a read.
        std::thread::scope(|s| {
            for at in [run, (neighbour, neighbour + 4 * KB), far] {
                s.spawn(move || (0..2000).for_each(|_| assert!(empty(&[at]).0.is_empty())));
            }
            for _ in 0..3 {
                s.spawn(|| {
                    let mut all = vec![1u8; 5 * PAGE];
                    for round in 0..500 {
                        assert!(crate::host::read_into(large as *const u8, &mut all), "round {round}");
                    }
                });
            }
        });

        // Both at once, over and over: what is not whole is marked, and each look is served.
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Relaxed) {
                    let mut some = [1u8; 64 * KB];
                    assert!(crate::host::read_into(large as *const u8, &mut some));
                }
            });
            for round in 0..3000 {
                assert!(empty(&[run]).0.is_empty());
                let marked = {
                    let _gate = gate();
                    is(page_of(run.0).unwrap()) || committed(run.0, 8 * KB) == 8 * KB
                };
                if !marked {
                    stop.store(true, Relaxed);
                    panic!("round {round}: gone and not marked");
                }
            }
            stop.store(true, Relaxed);
        });
        // (The account as before the rounds: a range is emptied once in a block's life.)
        COMMITTED.store(was.0, Relaxed);
        with(&mut |st| st.holes = was.1.clone());
        assert!(crate::host::read_into(large as *const u8, &mut bytes));

        // Freed: none of it is committed or marked, and the next hand-out has all of it.
        with(&mut |st| {
            st.unblock(large, 5 * PAGE as u64, Kind::Gpu, "a test").unwrap();
            assert!(st.holes.is_empty());
            assert_eq!(committed(large, 8 * PAGE), 0);
            assert!((0..8).all(|p| !is(p)));
            assert_eq!(st.block(8 * PAGE as u64, Kind::Cpu), Some(large));
            assert_eq!(committed(large, 8 * PAGE), 8 * PAGE);
            st.unblock(large, 8 * PAGE as u64, Kind::Cpu, "a test").unwrap();
            st.unblock(one, PAGE as u64, Kind::Gpu, "a test").unwrap();
            // All of the arena is one free block again.
            assert_eq!(st.buddy.free, Buddy::new(64).free);
        });
        *state() = None;
        ARENA[0].store(arena[0], Relaxed);
        ARENA[1].store(arena[1], Relaxed);
        // SAFETY: the reservation made above.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}

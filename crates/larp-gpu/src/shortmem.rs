//! What the layer does when the host refuses it memory (`E_OUTOFMEMORY`):
//! mostly Windows' commit limit, at times a card with nothing left to move.
//!
//! **Memory given back at once** ([`give_back`]). `crate::commitmem` lets the
//! caches go on a look once a second; a refusal comes between two looks, in a
//! burst. So a refusal of something large asks for the same cuts now: the
//! empty heaps of placed buffers, the kept mip textures, the host copies of
//! windows nothing names, the command allocators not used for a while. The
//! level goes to critical with it, so that the
//! caches cut on their own threads (upload arenas) cut at their next look.
//!
//! The cuts take locks of the shadows' and the mip handles', which a thread
//! that asks for memory may hold, or may wait for behind another. So a thread
//! of its own makes them, holding nothing before; who asked waits for it for
//! a bounded time only and never needs it to end. That thread is started with
//! the watch of the commit, not at the refusal. What the cuts let go and the
//! card may still read goes as the submissions land (`crate::host::retire`),
//! by the threads that land them, which wait for no one that asks here.
//!
//! **Asked again** ([`again`]). A page file Windows manages grows after a
//! refusal, and landed submissions free what they held: the same ask is often
//! granted a moment later. Bounded by [`PATIENCE`].
//!
//! **When to ask again** ([`may_ask`]). What asks at each of its uses (a host
//! copy a draw reads, a heap for placed buffers, the streaming arena's pages)
//! asked for one refused size over a thousand times in two seconds. One rule
//! for all of them, by kind of memory: after a refusal ([`refused`]) an ask as
//! large or larger is not made for 100 ms, twice as long after each further
//! refusal, 2 s at most; smaller ones are. It ends when the commit left has
//! risen by the size asked for, or an ask that large was granted
//! ([`granted`]). What asks only once (a list's memory, what
//! a submission waits for) does not ask the rule: held back, it would be
//! without its memory for good, or the frame would. Its refusals and grants
//! count all the same. (A texture object asks by [`pressed`].)
//!
//! **What is left for the driver** ([`leaves_room`]). The driver takes system
//! memory of its own while a list records, and what it is refused there fails
//! the whole list at its close. After one large refusal the layer's many small
//! asks took what commit was left within a frame, and the driver's next was
//! the one refused. So an ask the layer can do without for a while is not made
//! when it would leave under [`FLOOR`]: it counts as refused.
//!
//! The streaming arena's pages are what the title waits for, not something to
//! do without: with that floor a PC that rests at 200 MB left got no model and
//! no menu any more. They go lower: to [`STREAM_FLOOR`], and those of a load
//! the player waits for ([`Of::ArenaWaited`]) to [`DRIVER`], with the reserve
//! let go for them. So the driver's part is there through all of it. (An ask
//! for more than is left is not made of Windows by the thread that needs it,
//! but by the page file's: it can wait for the file to grow, a second, and
//! every thread that maps or first touches a page waits with it.)
//!
//! **The page file grown ahead** ([`page_file`]). One Windows manages grows
//! only when a commit does not fit. While the commit left is low a thread
//! commits a block that does not fit and frees it at once, untouched: Windows
//! grows the file for it, and the next ask finds the room. A refusal of the
//! block costs nothing (it is granted whole or not at all).
//!
//! From tight on ([`page_file_ahead`]), as a load takes the last 2 GB in a few
//! seconds and the file takes up to two to grow: once enough is left again for
//! the caches' cuts to end, no more is asked for. A file that did not grow is
//! left alone for [`AHEAD_AGAIN`] unless the commit left turns critical, when
//! a smaller block is asked for. Never where the drive of the page file would
//! be left with too little room ([`ROOM_LEFT`]). `LARP_PAGE_FILE_AHEAD=0`:
//! only at critical.
//!
//! **Memory held back for a refusal** ([`RESERVE`]): committed at the start,
//! let go at the first refusal of something the run cannot do without, or for a
//! load the player waits for, taken again once the commit left is no longer
//! critical.
//!
//! **What the run cannot do without** ([`repeated`]): asked again for
//! [`INSIST`], after the reserve and the caches are let go.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Whether `error` says there was no memory: the runtime's own code, or the
/// system's for the commit limit.
pub(crate) fn for_want_of_memory(error: &windows::core::Error) -> bool {
    use windows::Win32::Foundation::{E_OUTOFMEMORY, ERROR_COMMITMENT_LIMIT, ERROR_NOT_ENOUGH_MEMORY};
    let code = error.code();
    code == E_OUTOFMEMORY || code == ERROR_COMMITMENT_LIMIT.to_hresult() || code == ERROR_NOT_ENOUGH_MEMORY.to_hresult()
}

/// What one round of cuts let go: a count and bytes each.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Given {
    /// Empty heaps of placed buffers.
    pub(crate) heaps: [u64; 2],
    /// Host copies of windows of title memory.
    pub(crate) copies: [u64; 2],
    /// Kept mip textures.
    pub(crate) kept: [u64; 2],
    /// Command allocators; what they held the host does not say.
    pub(crate) allocators: u64,
}

struct Desk {
    /// Rounds asked for, rounds made.
    asked: u64,
    made: u64,
    last: Given,
}

static DESK: Mutex<Desk> =
    Mutex::new(Desk { asked: 0, made: 0, last: Given { heaps: [0; 2], copies: [0; 2], kept: [0; 2], allocators: 0 } });
static ASKED: Condvar = Condvar::new();
static MADE: Condvar = Condvar::new();

fn desk() -> std::sync::MutexGuard<'static, Desk> {
    DESK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts the thread that gives back, once.
pub(crate) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Err(e) = std::thread::Builder::new().name("larp-give-back".into()).spawn(give_back_thread) {
            tracing::warn!(error = %e, "refused memory: no thread to let the caches go at a refusal; they go at the look once a second");
        }
        if let Err(e) = std::thread::Builder::new().name("larp-page-file".into()).spawn(page_file_thread) {
            tracing::warn!(error = %e, "refused memory: no thread to have the page file grown ahead");
        }
        take_reserve();
    });
}

fn give_back_thread() {
    larp_core::stack::commit();
    loop {
        let round = {
            let mut desk = desk();
            while desk.asked == desk.made {
                desk = ASKED.wait(desk).unwrap_or_else(|e| e.into_inner());
            }
            // (Asks that come meanwhile want another round: more may be idle.)
            desk.asked
        };
        // No lock held.
        let given = Given {
            heaps: crate::heaps::let_go_empty(),
            kept: crate::mips::let_go_kept(),
            copies: crate::shadow::let_go_idle(),
            allocators: crate::allocators::let_go_idle(),
        };
        // What went was partly the process's own blocks.
        crate::ownheap::give_back();
        let mut desk = desk();
        (desk.made, desk.last) = (round, given);
        drop(desk);
        MADE.notify_all();
    }
}

/// Asks for a round of cuts and waits for it, `most` at most: what it let go,
/// none if it is not done by then (it goes on). With the caches told to stay
/// (`LARP_COMMIT_PRESSURE=0`) nothing is cut.
pub(crate) fn give_back(most: Duration) -> Option<Given> {
    if !crate::commitmem::refused() {
        return None;
    }
    start();
    let until = Instant::now() + most;
    let mut desk = desk();
    desk.asked += 1;
    let round = desk.asked;
    ASKED.notify_one();
    while desk.made < round {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        desk = MADE.wait_timeout(desk, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    Some(desk.last)
}

/// The commit the layer's own asks leave to the driver, which records lists
/// with it, and to the title: several times what a frame's lists take.
const FLOOR: u64 = 256 << 20;
/// What the streaming arena's pages leave.
const STREAM_FLOOR: u64 = 128 << 20;
/// What the driver needs at once, which nothing the layer asks for by itself
/// goes under. An allocator with its list takes some 1.1 MB at once on an
/// RDNA 4 card's driver, all of the 26 alive in play 29 MB, and kept ones are
/// reused (`commitmem`'s test `what_recording_commits`): so this is twice a
/// whole new set, and
/// what is refused past it costs one list and not the run (`crate::lostlist`).
const DRIVER: u64 = 64 << 20;
/// Asks from this size on read the commit left each time; smaller ones only
/// while it is low.
const LARGE: u64 = 16 << 20;

/// Whether `size` bytes more leave the driver its part ([`FLOOR`]) with
/// `left` bytes of commit left (0: not known).
fn room_for(size: u64, left: u64) -> bool {
    room_over(size, left, FLOOR)
}

fn room_over(size: u64, left: u64, floor: u64) -> bool {
    left == 0 || left >= size.saturating_add(floor)
}

/// Whether `size` bytes of `of` may be taken with `left` bytes of commit left,
/// `reserve` bytes being held back; and whether only with those let go.
fn fits(of: Of, size: u64, left: u64, reserve: u64) -> (bool, bool) {
    let room = room_over(size, left, of.floor());
    let with = !room && of == Of::ArenaWaited && room_over(size, left.saturating_add(reserve), of.floor());
    (room || with, with)
}

/// [`fits`] as things are now.
fn fits_now(of: Of, size: u64) -> (bool, bool) {
    if size == 0 || !crate::commitmem::watched() || (size < LARGE && !crate::commitmem::tight()) {
        return (true, false);
    }
    fits(of, size, crate::commitmem::left(), reserve_held())
}

/// Whether `size` bytes may be taken without leaving the driver short
/// (module notes). For what the layer can do without for a while; always
/// where the commit is not watched (`crate::commitmem`).
pub(crate) fn leaves_room(size: u64) -> bool {
    if size == 0 || !crate::commitmem::watched() || (size < LARGE && !crate::commitmem::tight()) {
        return true;
    }
    let left = crate::commitmem::left();
    let fits = room_for(size, left);
    if !fits {
        page_file(size);
    }
    fits
}

/// The error of an ask not made ([`leaves_room`]): as the host's refusal.
pub(crate) fn no_room() -> windows::core::Error {
    windows::core::Error::from_hresult(windows::Win32::Foundation::E_OUTOFMEMORY)
}

/// Memory committed and not touched ([`commit`]); 0: none.
static RESERVE: Mutex<usize> = Mutex::new(0);
const RESERVE_BYTES: usize = 128 << 20;

/// Commits `bytes` untouched; `None` where the system refuses.
///
/// As a section and not as pages of the process: a commit that does not fit
/// waits for the page file to grow, up to a second, and one made with
/// `VirtualAlloc` holds the process's address space for as long, so that
/// every thread that maps, commits or first touches a page waits with it.
pub(crate) fn commit(bytes: usize) -> Option<usize> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE, SEC_COMMIT};
    let (high, low) = ((bytes as u64 >> 32) as u32, bytes as u32);
    // SAFETY: a nameless section of the page file's; plain numbers.
    let section = unsafe {
        CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE | SEC_COMMIT, high, low, std::ptr::null())
    };
    (!section.is_null()).then_some(section as usize)
}

/// The bytes of the reserve, 0 where it was let go.
fn reserve_held() -> u64 {
    if *RESERVE.lock().unwrap_or_else(|e| e.into_inner()) != 0 { RESERVE_BYTES as u64 } else { 0 }
}

/// Frees what [`commit`] gave.
fn free(section: usize) {
    use windows_sys::Win32::Foundation::CloseHandle;
    // SAFETY: a handle of [`commit`]'s, mapped nowhere.
    unsafe { CloseHandle(section as _) };
}

/// Takes the reserve if it is not held.
pub(crate) fn take_reserve() {
    let mut held = RESERVE.lock().unwrap_or_else(|e| e.into_inner());
    if *held == 0 {
        *held = commit(RESERVE_BYTES).unwrap_or(0);
    }
}

/// Lets the reserve go: whether there was one. Allocates nothing (it is
/// called where an allocation was refused, [`crate::Insisting`]).
fn use_reserve() -> bool {
    let at = std::mem::take(&mut *RESERVE.lock().unwrap_or_else(|e| e.into_inner()));
    if at != 0 {
        free(at);
    }
    at != 0
}

/// What the page file's thread is asked for: whether, and the most bytes an
/// ask that did not fit was for ([`Want`]).
static WANTED: Mutex<Option<Want>> = Mutex::new(None);
static WANTS: Condvar = Condvar::new();

/// Has the page file grown for `size` bytes that did not fit, by the thread
/// for it (module notes). Returns at once.
pub(crate) fn page_file(size: u64) {
    want(Want::Now(size));
}

/// Has the page file grown while there is still commit left, on a look that
/// finds it tight (module notes). Returns at once.
pub(crate) fn page_file_ahead() {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if crate::perf_flags::env_bool(&ON, "LARP_PAGE_FILE_AHEAD", "the page file grown from 2 GB of commit left on") {
        want(Want::Ahead);
    }
}

/// Why the page file is to grow: for so many bytes that did not fit (0: the
/// commit left is critical), or ahead of that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Want {
    Ahead,
    Now(u64),
}

fn want(what: Want) {
    let mut wanted = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    *wanted = with(*wanted, what, crate::commitmem::page_file_is_fixed());
    WANTS.notify_one();
}

/// What is asked for with `what` too: the larger need; nothing for a page file
/// that is to be of a `fixed` size.
fn with(wanted: Option<Want>, what: Want, fixed: bool) -> Option<Want> {
    if fixed { None } else { wanted.max(Some(what)) }
}

/// How long a page file that did not grow ahead of need is not asked again.
const AHEAD_AGAIN: Duration = Duration::from_secs(300);
/// More than the end of tight, by what the driver takes meanwhile.
const AHEAD_OVER: u64 = 256 << 20;

/// [`block_for`] ahead of need: enough for tight to end.
fn block_ahead(left: u64) -> Option<u64> {
    use crate::commitmem::{TIGHT_LEFT, TIGHT_UNDER};
    (left < TIGHT_UNDER).then_some(TIGHT_LEFT + AHEAD_OVER)
}

/// What the page file's drive keeps free whatever the need, and ahead of it.
const ROOM_LEFT: [u64; 2] = [2 << 30, 10 << 30];

/// Whether the page file may grow so that `block` fits with `left` of commit
/// left, on a drive with `free` bytes (`None`: not known, then for need only).
fn drive_has_room(ahead: bool, block: u64, left: u64, free: Option<u64>) -> bool {
    match free {
        None => !ahead,
        Some(free) => free >= block.saturating_sub(left).saturating_add(ROOM_LEFT[usize::from(ahead)]),
    }
}

/// The bytes free on the drive of the page file, of several the most: what
/// this process may use there.
fn page_file_drive() -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::ProcessStatus::{ENUM_PAGE_FILE_INFORMATION, K32EnumPageFilesW};
    unsafe extern "system" fn each(
        most: *mut core::ffi::c_void,
        _: *mut ENUM_PAGE_FILE_INFORMATION,
        name: windows_sys::core::PCWSTR,
    ) -> i32 {
        // SAFETY: a terminated path (`C:\pagefile.sys`), of which the first three
        // characters are read up to its end; `most` is the caller's own.
        unsafe {
            let mut root = [0u16; 4];
            for (i, to) in root[..3].iter_mut().enumerate() {
                match *name.add(i) {
                    0 => return 1,
                    c => *to = c,
                }
            }
            let mut free = 0u64;
            if GetDiskFreeSpaceExW(root.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) != 0 {
                let most = &mut *most.cast::<Option<u64>>();
                *most = (*most).max(Some(free));
            }
        }
        1
    }
    let mut most: Option<u64> = None;
    // SAFETY: the function above, and a variable that outlives the call.
    unsafe { K32EnumPageFilesW(Some(each), (&raw mut most).cast()) };
    most
}

/// How much more than is left the block asks for.
const GROW: u64 = 512 << 20;

/// The block that has the page file grown for `size` bytes with `left` bytes
/// of commit left: more than is left, and enough for the ask, the driver's
/// part and the caches' level to end. `None`: there is room.
fn block_for(size: u64, left: u64) -> Option<u64> {
    let needed = size.saturating_add(FLOOR).max(crate::commitmem::CRITICAL_UNDER);
    (left < needed).then(|| needed.max(left) + GROW)
}

/// Whether an ask of `size` bytes that was refused with `left` bytes of commit left was refused
/// for that, and not for the card's memory.
pub(crate) fn lacks_commit(size: u64, left: u64) -> bool {
    block_for(size, left).is_some()
}

fn page_file_thread() {
    larp_core::stack::commit();
    // How long a refused block is not asked for again: a file that cannot
    // grow (a fixed one, a full disk) stays as it is.
    let mut wait = Duration::from_secs(1);
    let (mut grown, mut said, mut said_room) = (0u64, false, false);
    let mut not_ahead: Option<Instant> = None;
    loop {
        let what = {
            let mut wanted = WANTED.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match wanted.take() {
                    Some(what) => break what,
                    None => wanted = WANTS.wait(wanted).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        let [left, limit] = crate::commitmem::left_of();
        let ahead = what == Want::Ahead;
        let block = match what {
            Want::Ahead if not_ahead.is_some_and(|at| at.elapsed() < AHEAD_AGAIN) => None,
            Want::Ahead => block_ahead(left),
            Want::Now(size) => block_for(size, left),
        };
        let Some(block) = block else { continue };
        let room = page_file_drive();
        if !drive_has_room(ahead, block, left, room) {
            if ahead {
                not_ahead = Some(Instant::now());
            }
            if !said_room {
                said_room = true;
                let room = room.map_or_else(|| "an unknown number of".to_owned(), |b| (b >> 20).to_string());
                tracing::warn!("page file: not grown{}, its drive has {room} MB free: a commit limit of {} MB, {} MB left",
                    if ahead { " ahead of need" } else { "" }, limit >> 20, left >> 20);
            }
            continue;
        }
        let start = Instant::now();
        let got = commit(block as usize);
        if let Some(at) = got {
            free(at);
        }
        let [_, now] = crate::commitmem::left_of();
        if now > limit {
            wait = Duration::from_secs(1);
            grown += now - limit;
            tracing::info!(
                "page file: grown by {} MB ahead of need in {} ms ({} MB since the start): a commit limit of {} MB, {} MB left; \
                 asked for with {} MB left",
                (now - limit) >> 20,
                start.elapsed().as_millis(),
                grown >> 20,
                now >> 20,
                crate::commitmem::left() >> 20,
                left >> 20
            );
        } else if got.is_none() {
            if ahead {
                // At critical a smaller block may still be had.
                not_ahead = Some(Instant::now());
                tracing::info!("page file: it did not grow ahead of need: a commit limit of {} MB, {} MB left", limit >> 20, left >> 20);
                continue;
            }
            if !said {
                said = true;
                tracing::warn!(
                    "page file: it did not grow (a fixed size, its largest size or a full disk): a commit limit of {} MB, \
                     {} MB left. A page file Windows manages, on a disk with room, lets the game go on",
                    limit >> 20,
                    left >> 20
                );
            }
            std::thread::sleep(wait);
            wait = (wait * 2).min(Duration::from_secs(30));
        }
    }
}

/// How long what the run cannot do without is asked for again.
pub(crate) const INSIST: Duration = Duration::from_secs(8);

/// Runs `make`, which the run cannot do without, again while it fails for
/// want of memory, [`INSIST`] at most (module notes): what came of the last
/// one. `make` starts from the beginning each time. `what` names it in the
/// log. Where no memory was refused this is the one call.
pub(crate) fn repeated<T>(what: &str, mut make: impl FnMut() -> windows::core::Result<T>) -> windows::core::Result<T> {
    let made = make();
    match &made {
        Err(e) if for_want_of_memory(e) => insist(what, make),
        _ => made,
    }
}

/// Why the card was lost, if it was.
fn removed() -> Option<windows::core::Error> {
    let host = crate::host::host()?;
    // SAFETY: a plain query.
    unsafe { host.device.GetDeviceRemovedReason() }.err()
}

/// `make`, whose failure is the lost card's once the card is: nothing more is
/// had from it, and an ask for it says no memory, or only that it has none.
fn unless_removed<T>(
    mut make: impl FnMut() -> windows::core::Result<T>,
    removed: impl Fn() -> Option<windows::core::Error>,
) -> impl FnMut() -> windows::core::Result<T> {
    move || make().map_err(|e| removed().unwrap_or(e))
}

#[cold]
fn insist<T>(what: &str, make: impl FnMut() -> windows::core::Result<T>) -> windows::core::Result<T> {
    let start = Instant::now();
    let left = crate::commitmem::left();
    crate::commitmem::note_short(0);
    let reserve = use_reserve();
    page_file(0);
    // (Bounded: the caller may hold what the cuts wait for.)
    let given = give_back(Duration::from_millis(200));
    let (made, asks) = again_for(INSIST, unless_removed(make, removed), || start.elapsed(), std::thread::sleep);
    tracing::warn!(
        "refused memory: {what}: {}, after {asks} more tries and {} ms; the reserve of {} MB {}; caches let go: {given:?}; \
         commit left {} MB, now {} MB",
        if made.is_ok() { "had when asked again" } else { "refused still" },
        start.elapsed().as_millis(),
        RESERVE_BYTES >> 20,
        if reserve { "let go for it" } else { "was let go before" },
        left >> 20,
        crate::commitmem::left() >> 20
    );
    made
}

/// Lets go what can be let go at once for something nothing can go on without, and has the page file
/// grown: for one that asks again itself.
pub(crate) fn make_room() {
    use_reserve();
    if crate::commitmem::watched() {
        page_file(0);
    }
    give_back(Duration::from_millis(200));
}

/// [`repeated`] for a maker that says only that it has none: asked again only
/// while the commit left is low.
pub(crate) fn repeated_some<T>(what: &str, mut make: impl FnMut() -> Option<T>) -> Option<T> {
    let made = make();
    if made.is_some() || !crate::commitmem::tight() {
        return made;
    }
    insist(what, || make().ok_or_else(no_room)).ok()
}

/// What the layer can do without for a while and would rather have now (a
/// title's texture object): `ask` made unless it would leave the driver
/// short; refused, the caches are let go and it is asked again for
/// [`PATIENCE`], by one thread at a time and not again for 5 s after that did
/// not help, so that a burst of them does not wait one behind another.
pub(crate) fn pressed<H>(of: Of, size: u64, mut ask: impl FnMut() -> windows::core::Result<H>) -> windows::core::Result<H> {
    static ONE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut ask = || if leaves_room(size) { ask() } else { Err(no_room()) };
    let mut made = ask();
    if made.as_ref().is_err_and(for_want_of_memory)
        && let Ok(mut not_before) = ONE.try_lock()
        && not_before.is_none_or(|t| Instant::now() >= t)
    {
        page_file(size);
        give_back(Duration::from_millis(200));
        let start = Instant::now();
        made = again(ask, || start.elapsed(), std::thread::sleep).0;
        *not_before = made.is_err().then(|| Instant::now() + Duration::from_secs(5));
    }
    match &made {
        Ok(_) => granted(of, size),
        Err(e) => refused(of, size, e),
    }
    made
}

/// The title was refused `size` bytes of commit ([`crate::commit_refused`]).
pub(crate) fn title_refused(size: u64) {
    // (The size may not be known, and the refusal was the commit limit's for certain.)
    larp_core::refused::memory(size.max(1 << 30), crate::commitmem::left());
    crate::commitmem::note_short(size);
    use_reserve();
    if crate::commitmem::refused() && crate::commitmem::watched() {
        page_file(size);
    }
}

/// Times work was lost ([`lost`]).
static LOST: AtomicU64 = AtomicU64::new(0);

/// How often work was lost ([`lost`]).
pub(crate) fn times_lost() -> u64 {
    LOST.load(Relaxed)
}

/// `what` was lost for want of memory and the run goes on without it: said,
/// the first times and then every hundredth.
#[cold]
pub(crate) fn lost(what: &str) {
    let n = LOST.fetch_add(1, Relaxed) + 1;
    crate::commitmem::note_short(0);
    use_reserve();
    if crate::commitmem::watched() {
        page_file(0);
    }
    if n <= 20 || n % 100 == 0 {
        let [left, limit] = crate::commitmem::left_of();
        tracing::error!(
            "out of memory: {what} was lost, the game goes on without it (time {n}); {} MB of commit left of a limit of {} MB. \
             A larger page file (or one Windows manages), or closing other programs, prevents it",
            left >> 20,
            limit >> 20
        );
    }
}

/// Where a refusal can be made up, to try what follows one
/// (`LARP_TEST_REFUSE`).
#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Point {
    /// A host list's close.
    Close = 0,
    /// The sends ahead of a submission.
    Ahead = 1,
    /// The copy queue's lists.
    Copies = 2,
    /// A title's texture object.
    Texture = 3,
    /// A list beside a host list (fills, late copies, copies back).
    Side = 4,
}

const POINTS: [&str; 7] = ["close", "ahead", "copies", "texture", "side", "resident", "water"];
/// Not a [`Point`] of every so many times: evicted heaps are refused for so many seconds each time
/// they are to come back ([`resident_refused_for`]).
const RESIDENT: usize = 5;
/// Nor this: each texture the title's processor reads has neither memory nor a readback buffer for
/// so many seconds from the first ask on ([`water_refused_for`]).
const WATER: usize = 6;

/// `LARP_TEST_REFUSE` read: every how many times each point fails, 0 never.
fn points(text: &str) -> [u64; 7] {
    let mut every = [0; 7];
    for (name, n) in text.split(',').filter_map(|p| p.split_once('=')) {
        if let (Some(i), Ok(n)) = (POINTS.iter().position(|p| *p == name.trim()), n.trim().parse()) {
            every[i] = n;
        }
    }
    every
}

static EVERY: LazyLock<Option<[u64; 7]>> =
    LazyLock::new(|| std::env::var("LARP_TEST_REFUSE").ok().map(|t| points(&t)).filter(|e| *e != [0; 7]));

/// How long evicted heaps are refused each time, by `LARP_TEST_REFUSE` (`resident=15`: seconds).
pub(crate) fn resident_refused_for() -> Duration {
    Duration::from_secs(EVERY.map_or(0, |e| e[RESIDENT]))
}

/// How long what the title's processor reads is refused, by `LARP_TEST_REFUSE` (`water=20`: seconds).
pub(crate) fn water_refused_for() -> Duration {
    Duration::from_secs(EVERY.map_or(0, |e| e[WATER]))
}

/// For tests on a PC with memory enough: a made-up refusal at every so many
/// passes of `point`, by `LARP_TEST_REFUSE` (`close=500,ahead=200`); else
/// `Ok`.
pub(crate) fn injected(point: Point) -> windows::core::Result<()> {
    static PASSED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
    let Some(every) = &*EVERY else { return Ok(()) };
    let (n, i) = (every[point as usize], point as usize);
    if n != 0 && PASSED[i].fetch_add(1, Relaxed) % n == n - 1 { Err(no_room()) } else { Ok(()) }
}

/// A block of the process's own allocator was refused, for the `tries`th
/// time: what is let go for it and the pause before the next try. False once
/// it is not to be asked for again. Allocates nothing.
pub(crate) fn block_refused(size: usize, tries: u32) -> bool {
    const PAUSE_MS: u32 = 50;
    if u128::from(tries * PAUSE_MS) >= INSIST.as_millis() {
        return false;
    }
    crate::commitmem::note_short(size as u64);
    use_reserve();
    // Here and not by the thread: it may be the one that asks. The block is
    // freed at once, see the module notes.
    if tries % 10 == 0
        && !crate::commitmem::page_file_is_fixed()
        && let Some(at) = commit(size.saturating_add(GROW as usize))
    {
        free(at);
    }
    // SAFETY: a plain call.
    unsafe { windows_sys::Win32::System::Threading::Sleep(PAUSE_MS) };
    true
}

/// How long a refused ask is made again.
pub(crate) const PATIENCE: Duration = Duration::from_secs(1);
/// The first pause before an ask is made again, and the longest: each twice
/// the one before.
const PAUSE: Duration = Duration::from_millis(25);
const LONGEST_PAUSE: Duration = Duration::from_millis(200);

/// Makes a refused ask again until it is granted, fails for another cause
/// than memory, or [`PATIENCE`] is over: what came of it, and the asks made.
/// `now` and `pause` are the clock (the tests' own).
pub(crate) fn again<H>(
    ask: impl FnMut() -> windows::core::Result<H>,
    now: impl Fn() -> Duration,
    pause: impl FnMut(Duration),
) -> (windows::core::Result<H>, u32) {
    again_for(PATIENCE, ask, now, pause)
}

/// [`again`] with a patience of its own.
pub(crate) fn again_for<H>(
    patience: Duration,
    mut ask: impl FnMut() -> windows::core::Result<H>,
    now: impl Fn() -> Duration,
    mut pause: impl FnMut(Duration),
) -> (windows::core::Result<H>, u32) {
    let until = now() + patience;
    let (mut asks, mut wait) = (0, PAUSE);
    loop {
        asks += 1;
        let got = ask();
        let left = until.saturating_sub(now());
        match &got {
            Err(e) if for_want_of_memory(e) && !left.is_zero() => {}
            _ => return (got, asks),
        }
        pause(wait.min(left));
        wait = (wait * 2).min(LONGEST_PAUSE);
    }
}

/// Kinds of memory, each with a rule of its own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub(crate) enum Of {
    /// The card's.
    Card = 0,
    /// The PC's, for the card to read or write.
    Pc = 1,
    /// The streaming arena's pages (`crate::pager`).
    Arena = 2,
    /// The same for a load the player waits for (`crate::pager::needed`).
    /// Apart, as what is refused to the others is no reason to refuse these.
    ArenaWaited = 3,
}

impl Of {
    /// The commit an ask leaves.
    fn floor(self) -> u64 {
        match self {
            Of::Card | Of::Pc => FLOOR,
            Of::Arena => STREAM_FLOOR,
            Of::ArenaWaited => DRIVER,
        }
    }
}

const KINDS: usize = 4;
const NAMES: [&str; KINDS] = [
    "the card's memory",
    "the PC's memory for the card",
    "the streaming arena's pages",
    "the streaming arena's pages for loads the player waits for",
];

/// The first wait after a refusal, in ms, and the longest.
const WAIT: u64 = 100;
const LONGEST_WAIT: u64 = 2_000;
/// How often the beginning of refusals is said at the most, in ms.
const SAY: u64 = 10_000;
/// How often the commit left is read while asks are held back, in ms.
const LOOK: u64 = 10;

/// What was refused of a kind, and until when it is not asked for again.
#[derive(Default)]
struct Rule {
    /// The smallest size refused; 0: nothing is held back.
    least: u64,
    /// Not before (ms), and the wait that was set.
    until: u64,
    wait: u64,
    /// The commit left at the refusal, and when it was last read.
    left: u64,
    looked: u64,
    /// The commit left as last read.
    seen: u64,
    /// The last refusal was ours, for the floor, and not the host's: it ends
    /// as soon as there is room.
    ours: bool,
    /// Since the first refusal: when that was, refusals, asks held back.
    since: u64,
    refusals: u64,
    held: u64,
}

/// What a rule has to say when it begins or ends.
#[derive(PartialEq, Eq, Debug)]
enum Said {
    Begins,
    /// Held back for `ms`, with the refusals and the asks held back.
    Ends { ms: u64, refusals: u64, held: u64 },
}

impl Rule {
    const fn new() -> Rule {
        Rule { least: 0, until: 0, wait: 0, left: 0, looked: 0, seen: 0, ours: false, since: 0, refusals: 0, held: 0 }
    }

    fn end(&mut self, now: u64) -> Option<Said> {
        let was = std::mem::take(self);
        (was.least != 0).then(|| Said::Ends { ms: now.saturating_sub(was.since), refusals: was.refusals, held: was.held })
    }

    /// Whether `size` bytes may be asked for at `now`, `left` giving the
    /// commit left and `fits` whether that is room for them. (What was read
    /// counts for all who ask until the next reading: else the first of a
    /// row of loads would take every reading, and those behind it had none.)
    fn may(
        &mut self,
        size: u64,
        now: u64,
        left: impl FnOnce() -> u64,
        fits: impl FnOnce(u64) -> bool,
    ) -> (bool, Option<Said>) {
        if self.least == 0 || size < self.least || now >= self.until {
            return (true, None);
        }
        if now >= self.looked + LOOK {
            (self.looked, self.seen) = (now, left());
        }
        if self.seen >= self.left.saturating_add(size) {
            return (true, self.end(now));
        }
        if self.ours && fits(self.seen) {
            return (true, None);
        }
        self.held += 1;
        (false, None)
    }

    /// `size` bytes were refused at `now`, with `left` of commit left, by us
    /// (`ours`) or by the host. The
    /// wait grows by refusals after it was over, not by those of one moment.
    fn refused(&mut self, size: u64, now: u64, left: u64, ours: bool) -> Option<Said> {
        let begins = self.least == 0;
        if begins {
            self.since = now;
            self.least = size;
        }
        self.least = self.least.min(size);
        self.refusals += 1;
        (self.left, self.seen, self.ours) = (left, left, ours);
        self.looked = now;
        if begins || now >= self.until {
            self.wait = if begins { WAIT } else { (self.wait * 2).min(LONGEST_WAIT) };
            self.until = now + self.wait;
        }
        begins.then_some(Said::Begins)
    }

    /// `size` bytes were granted at `now`.
    fn granted(&mut self, size: u64, now: u64) -> Option<Said> {
        if self.least != 0 && size >= self.least { self.end(now) } else { None }
    }
}

static RULES: [Mutex<Rule>; KINDS] = [const { Mutex::new(Rule::new()) }; KINDS];
/// Whether each rule holds anything back: the one load of an ask in good
/// times.
static HOLDS: [AtomicBool; KINDS] = [const { AtomicBool::new(false) }; KINDS];

pub(crate) fn now_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

fn with_rule<R>(of: Of, size: u64, f: impl FnOnce(&mut Rule, u64) -> (R, Option<Said>)) -> R {
    let (out, said, left) = {
        let mut rule = RULES[of as usize].lock().unwrap_or_else(|e| e.into_inner());
        let (out, said) = f(&mut rule, now_ms());
        HOLDS[of as usize].store(rule.least != 0, Relaxed);
        (out, said, rule.left)
    };
    let name = NAMES[of as usize];
    // Begins and ends come and go with the commit left: said at most every
    // [`SAY`], an end where its beginning was.
    static SAID: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];
    static OPEN: [AtomicBool; KINDS] = [const { AtomicBool::new(false) }; KINDS];
    let (at, open) = (&SAID[of as usize], &OPEN[of as usize]);
    let said = said.filter(|s| match s {
        Said::Begins => {
            let (now, last) = (now_ms().max(1), at.load(Relaxed));
            let say = last == 0 || now >= last + SAY;
            if say {
                at.store(now, Relaxed);
                open.store(true, Relaxed);
            }
            say
        }
        Said::Ends { .. } => open.swap(false, Relaxed),
    });
    match said {
        Some(Said::Begins) => tracing::warn!(
            "refused memory: {} KB of {name}, {} MB of commit left: what asks at each use asks for as much or more again \
             after 100 ms, then after twice as long, 2 s at most",
            size >> 10,
            left >> 20
        ),
        Some(Said::Ends { ms, refusals, held }) => {
            tracing::info!("refused memory: {name} is to be had again after {ms} ms: {refusals} asks were refused, {held} held back");
        }
        None => {}
    }
    out
}

/// No streamed page was refused, for the next test.
#[cfg(test)]
pub(crate) fn forget_streamed() {
    for of in [Of::Arena, Of::ArenaWaited] {
        with_rule(of, 0, |r, _| {
            *r = Rule::new();
            ((), None)
        });
    }
}

/// Whether `size` bytes may be asked for now by one that asks again at its
/// next use (module notes, "When to ask again").
pub(crate) fn may_ask(of: Of, size: u64) -> bool {
    if !not_held(of, size) {
        return false;
    }
    let (room, with_reserve) = fits_now(of, size);
    if !room {
        page_file(size);
        note_refused(of, size, true);
    } else if with_reserve && use_reserve() {
        tracing::info!(
            "refused memory: the reserve of {} MB is let go for {} KB of {}, {} MB of commit left",
            RESERVE_BYTES >> 20,
            size >> 10,
            NAMES[of as usize],
            crate::commitmem::left() >> 20
        );
    }
    room
}

/// Whether nothing holds an ask of `size` bytes back ([`Rule`]).
fn not_held(of: Of, size: u64) -> bool {
    !HOLDS[of as usize].load(Relaxed)
        || with_rule(of, size, |r, now| {
            r.may(size, now, crate::commitmem::left, |left| fits(of, size, left, reserve_held()).0)
        })
}

/// Whether [`may_ask`] would say yes for `size` bytes now, for one that was
/// refused and has all its work to do again for the next try: nothing is
/// noted and nothing let go.
pub(crate) fn worth_asking(of: Of, size: u64) -> bool {
    not_held(of, size) && fits_now(of, size).0
}

/// The host refused `size` bytes with `error`: noted if for want of memory.
pub(crate) fn refused(of: Of, size: u64, error: &windows::core::Error) {
    if for_want_of_memory(error) {
        if crate::commitmem::watched() {
            page_file(size);
        }
        note_refused(of, size, false);
    }
}

fn note_refused(of: Of, size: u64, ours: bool) {
    crate::commitmem::note_ask(size, !ours);
    let left = crate::commitmem::left();
    with_rule(of, size, |r, now| ((), r.refused(size, now, left, ours)));
}

/// The host granted `size` bytes.
pub(crate) fn granted(of: Of, size: u64) {
    if HOLDS[of as usize].load(Relaxed) {
        with_rule(of, size, |r, now| ((), r.granted(size, now)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    /// A maker that asks at each of its uses, one a millisecond, for `ms`:
    /// when it asked the host, which refuses until `from`.
    fn uses(rule: &mut Rule, size: u64, ms: std::ops::Range<u64>, from: u64, left: impl Fn(u64) -> u64) -> Vec<u64> {
        let mut asked = Vec::new();
        for now in ms {
            if !rule.may(size, now, || left(now), |_| false).0 {
                continue;
            }
            asked.push(now);
            if now >= from {
                rule.granted(size, now);
                break;
            }
            rule.refused(size, now, left(now), false);
        }
        asked
    }

    /// The notice in play goes by `commitmem::note_short`: every load left out is one it is told of.
    #[test]
    fn a_streamed_load_left_out_counts_as_memory_run_short() {
        for of in [Of::Arena, Of::ArenaWaited] {
            for size in [64 << 10, 4 << 20, 200 << 20, 2 << 30] {
                for left in (1..4096u64).map(|mb| mb << 20) {
                    assert!(fits(of, size, left, 0).0 || lacks_commit(size, left), "{of:?} {size} {left}");
                }
            }
        }
    }

    #[test]
    fn a_refused_size_is_asked_for_after_100_ms_and_then_twice_as_long_each_time() {
        let mut rule = Rule::default();
        let asked = uses(&mut rule, 52 * MB, 0..8_000, u64::MAX, |_| 0);
        assert_eq!(asked, [0, 100, 300, 700, 1_500, 3_100, 5_100, 7_100]);
        assert_eq!(rule.refusals, 8);
        assert_eq!(rule.held, 8_000 - 8);
    }

    /// A refusal with commit enough left is the card's, and Windows' memory is not blamed for it.
    #[test]
    fn a_refusal_is_for_want_of_commit_only_where_little_is_left() {
        const MB: u64 = 1 << 20;
        assert!(lacks_commit(MB, 0) && lacks_commit(MB, 250 * MB) && lacks_commit(2048 * MB, 2200 * MB));
        assert!(!lacks_commit(MB, 6000 * MB) && !lacks_commit(64 * MB, 1100 * MB));
    }

    #[test]
    fn an_ask_leaves_the_driver_its_part() {
        // A burst of small asks at 454 MB left, each granted by the host:
        // they stop with the driver's part still there.
        let mut left = 454 * MB;
        let mut made = 0;
        for _ in 0..10_000 {
            if room_for(2 * MB, left) {
                left -= 2 * MB;
                made += 1;
            }
        }
        assert_eq!(made, 99);
        assert!(left >= FLOOR);
        assert!(!room_for(1256 * MB, 454 * MB));
        assert!(room_for(1256 * MB, 1512 * MB));
        assert!(room_for(MB, 0), "a system that does not say what is left");
    }

    #[test]
    fn the_page_file_is_grown_by_a_block_that_does_not_fit() {
        assert_eq!(block_for(0, 4096 * MB), None);
        assert_eq!(block_for(0, 454 * MB), Some(1536 * MB));
        assert_eq!(block_for(1256 * MB, 454 * MB), Some((1256 + 256 + 512) * MB));
        for left in [1, 300, 1023] {
            assert!(block_for(0, left * MB).unwrap() > left * MB);
        }
    }

    #[test]
    fn ahead_of_need_the_block_ends_tight_and_a_need_goes_first() {
        assert_eq!(block_ahead(2048 * MB), None);
        for left in [1024, 2047] {
            let block = block_ahead(left * MB).unwrap();
            assert!(block > crate::commitmem::TIGHT_LEFT && block > left * MB);
            // What is left once it is freed is no longer tight.
            assert_eq!(crate::commitmem::step(crate::commitmem::Pressure::Tight, block), crate::commitmem::Pressure::None);
        }
        let asked = |fixed| [Want::Now(0), Want::Ahead, Want::Now(MB), Want::Now(0)].iter().fold(None, |was, &w| with(was, w, fixed));
        assert_eq!(asked(false), Some(Want::Now(MB)));
        assert_eq!(with(with(None, Want::Ahead, false), Want::Now(0), false), Some(Want::Now(0)));
        // A test's page file of a fixed size is never asked to grow.
        assert_eq!(asked(true), None);
    }

    #[test]
    fn the_page_file_stays_where_its_drive_has_too_little_room() {
        const GB: u64 = 1024 * MB;
        // Ahead of need 10 GB stay free after it, for a need 2.
        assert!(drive_has_room(true, 3 * GB, 2 * GB, Some(11 * GB)));
        assert!(!drive_has_room(true, 3 * GB, 2 * GB, Some(11 * GB - 1)));
        assert!(drive_has_room(false, 3 * GB, 2 * GB, Some(3 * GB)));
        assert!(!drive_has_room(false, 3 * GB, 2 * GB, Some(3 * GB - 1)));
        // Not known: only for a need, as Windows then says no by itself.
        assert!(!drive_has_room(true, 3 * GB, 2 * GB, None) && drive_has_room(false, 3 * GB, 2 * GB, None));
    }

    #[test]
    fn the_page_files_drive_is_found() {
        // (a PC may have none; one that has says a figure that a drive can have)
        if let Some(free) = page_file_drive() {
            assert!(free < 1 << 50, "{free}");
        }
    }

    #[test]
    fn what_the_run_needs_is_made_again_from_the_start_until_there_is_memory() {
        let mut tries = 0;
        let made = repeated("a list", || {
            tries += 1;
            if tries < 4 { Err(no_room()) } else { Ok(tries) }
        });
        assert_eq!(made.unwrap(), 4);
        // Another failure is not asked again.
        let mut tries = 0;
        let made: windows::core::Result<()> = repeated("a list", || {
            tries += 1;
            Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG))
        });
        assert!(made.is_err());
        assert_eq!(tries, 1);
    }

    #[test]
    fn the_test_variable_names_points_and_how_often() {
        assert_eq!(points("close=500, ahead=20"), [500, 20, 0, 0, 0, 0, 0]);
        assert_eq!(points("nothing=3,copies=x,texture=7,resident=15,water=20"), [0, 0, 0, 7, 0, 15, 20]);
        assert_eq!(points(""), [0; 7]);
    }

    /// The reserve, and the commit left as a test has it, are the process's.
    static ONE: Mutex<()> = Mutex::new(());

    /// A PC that rests at 200 MB left: the title's loads get their memory, where what the layer can
    /// do without still leaves the driver its 256 MB.
    #[test]
    fn a_pc_with_200_mb_left_gets_its_streamed_loads() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::commitmem::left_for_test(Some(200 * MB));
        assert!(may_ask(Of::Arena, MB) && may_ask(Of::ArenaWaited, MB));
        assert!(!leaves_room(MB));
        crate::commitmem::left_for_test(None);
    }

    /// Streamed pages taken one after another until none is granted, with the reserve or without: the
    /// driver's part is there at the end, and what the player waits for gets more.
    #[test]
    fn streamed_loads_leave_the_driver_its_part() {
        for reserve in [128 * MB, 0] {
            let mut ends = Vec::new();
            for of in [Of::Arena, Of::ArenaWaited] {
                let (mut left, mut held, mut made) = (454 * MB, reserve, 0);
                while let (true, with) = fits(of, MB, left, held) {
                    if with {
                        left += std::mem::take(&mut held);
                    }
                    left -= MB;
                    made += 1;
                    assert!(left >= DRIVER);
                }
                ends.push((made, left / MB, held / MB));
            }
            let r = reserve / MB;
            assert_eq!(ends, [(454 - 128, 128, r), (454 - 64 + r, 64, 0)]);
        }
        // With none left Windows is still asked for a waited load, out of the reserve.
        assert_eq!(fits(Of::ArenaWaited, MB, 1, 128 * MB), (true, true));
        assert_eq!(fits(Of::ArenaWaited, 65 * MB, 1, 128 * MB), (false, false));
    }

    /// What was refused for the floor alone is let through as there is room for it, whoever read the
    /// commit left; the host's refusals keep their time.
    #[test]
    fn a_refusal_for_the_floor_ends_as_there_is_room() {
        let room = |size: u64| move |left: u64| room_over(size, left, DRIVER);
        let mut rule = Rule::default();
        rule.refused(MB, 0, 64 * MB, true);
        // A larger load ahead of it takes the reading.
        assert!(!rule.may(40 * MB, LOOK, || 65 * MB - 1, room(40 * MB)).0);
        assert!(!rule.may(MB, LOOK, || unreachable!(), room(MB)).0);
        rule.refused(8 * MB, 11, 70 * MB, true);
        assert!(!rule.may(40 * MB, 21, || 73 * MB, room(40 * MB)).0);
        assert!(rule.may(8 * MB, 21, || unreachable!(), room(8 * MB)).0, "3 MB more than at the refusal, and room");
        rule.refused(8 * MB, 22, 72 * MB, false);
        assert!(!rule.may(8 * MB, 32, || 75 * MB, room(8 * MB)).0, "the host said no");
    }

    #[test]
    fn the_reserve_is_let_go_once_and_taken_again() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        take_reserve();
        take_reserve();
        assert!(use_reserve());
        assert!(!use_reserve());
        take_reserve();
        assert!(use_reserve());
    }

    #[test]
    fn only_as_much_or_more_is_held_back() {
        let mut rule = Rule::default();
        assert_eq!(rule.refused(52 * MB, 0, 0, false), Some(Said::Begins));
        assert!(!rule.may(52 * MB, 1, || 0, |_| false).0);
        assert!(!rule.may(128 * MB, 1, || 0, |_| false).0);
        assert!(rule.may(51 * MB, 1, || 0, |_| false).0);
        // A smaller one refused too: from there on.
        assert_eq!(rule.refused(MB, 2, 0, false), None);
        assert!(!rule.may(51 * MB, 3, || 0, |_| false).0);
        // Refusals of one moment do not lengthen the wait.
        (3..50).for_each(|now| _ = rule.refused(MB, now, 0, false));
        assert!(rule.may(MB, 100, || 0, |_| false).0);
    }

    #[test]
    fn it_ends_when_the_commit_left_rises_by_the_size_or_as_much_is_granted() {
        let mut rule = Rule::default();
        let asked = uses(&mut rule, 52 * MB, 0..1_000, 40, |now| if now < 40 { 10 * MB } else { 62 * MB });
        assert_eq!(asked, [0, 40]);
        assert_eq!(rule.least, 0);
        // Not by less than the size.
        let asked = uses(&mut rule, 52 * MB, 0..150, 40, |now| if now < 40 { 10 * MB } else { 61 * MB });
        assert_eq!(asked, [0, 100]);
        // A grant of less ends nothing; of as much, to one that did not wait, does.
        rule.refused(52 * MB, 200, 0, false);
        assert_eq!(rule.granted(MB, 210), None);
        assert_eq!(rule.granted(60 * MB, 220), Some(Said::Ends { ms: 20, refusals: 1, held: 0 }));
        assert!(rule.may(52 * MB, 221, || 0, |_| false).0);
    }
    use std::cell::Cell;
    use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};

    /// A host that refuses the first `refusals` asks with `code`, each ask
    /// taking `each` ms: what came of it, the asks, and the time in ms.
    fn host(refusals: u32, code: windows::core::HRESULT, each: u64) -> (bool, u32, u128) {
        let (clock, seen) = (Cell::new(Duration::ZERO), Cell::new(0));
        let (got, asks) = again(
            || {
                clock.set(clock.get() + Duration::from_millis(each));
                seen.set(seen.get() + 1);
                if seen.get() <= refusals { Err(code.into()) } else { Ok(()) }
            },
            || clock.get(),
            |d| clock.set(clock.get() + d),
        );
        (got.is_ok(), asks, clock.get().as_millis())
    }

    #[test]
    fn a_heap_refused_once_or_twice_is_had_a_moment_later() {
        assert_eq!(host(0, E_OUTOFMEMORY, 0), (true, 1, 0));
        assert_eq!(host(1, E_OUTOFMEMORY, 0), (true, 2, 25));
        assert_eq!(host(2, E_OUTOFMEMORY, 0), (true, 3, 75));
    }

    #[test]
    fn a_heap_always_refused_is_given_up_after_a_second() {
        let (got, asks, ms) = host(u32::MAX, E_OUTOFMEMORY, 0);
        assert!(!got && asks < 12);
        assert_eq!(ms, PATIENCE.as_millis());
        // Slow refusals: no more than the last ask past the second.
        let (got, _, ms) = host(u32::MAX, E_OUTOFMEMORY, 400);
        assert!(!got && ms <= 1_400);
    }

    #[test]
    fn another_failure_is_not_asked_again() {
        assert_eq!(host(u32::MAX, E_INVALIDARG, 0), (false, 1, 0));
    }

    #[test]
    fn the_commit_limit_is_want_of_memory() {
        use windows::Win32::Foundation::ERROR_COMMITMENT_LIMIT;
        assert!(for_want_of_memory(&ERROR_COMMITMENT_LIMIT.to_hresult().into()));
        assert!(for_want_of_memory(&E_OUTOFMEMORY.into()));
        assert!(!for_want_of_memory(&E_INVALIDARG.into()));
    }

    /// The thread takes the shadows' lock: held by one who asks, or by one
    /// who waits for one who asks, the ask ends in its time all the same.
    #[test]
    fn an_ask_ends_in_its_time_with_the_caches_locks_held() {
        let start = Instant::now();
        let held = crate::shadow::hold_windows_for_test();
        let given = give_back(Duration::from_millis(100));
        assert_eq!(given, None);
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(held);
        // And with it let go the next round is made.
        assert!(give_back(Duration::from_secs(20)).is_some());
    }

    /// A card that is lost gives nothing, and says so: it is not asked for
    /// again, and its reason is what comes back.
    #[test]
    fn a_lost_card_is_not_asked_again() {
        use windows::Win32::Graphics::Dxgi::DXGI_ERROR_DEVICE_HUNG;
        let asks = std::cell::Cell::new(0);
        let lost_at = |n: u32| {
            asks.set(0);
            let ask = || {
                asks.set(asks.get() + 1);
                Err::<(), _>(no_room())
            };
            let removed = || (asks.get() >= n).then(|| windows::core::Error::from_hresult(DXGI_ERROR_DEVICE_HUNG));
            let clock = std::cell::Cell::new(Duration::ZERO);
            let made = again_for(INSIST, unless_removed(ask, removed), || clock.get(), |d| clock.set(clock.get() + d)).0;
            (asks.get(), made.unwrap_err().code())
        };
        assert_eq!(lost_at(1), (1, DXGI_ERROR_DEVICE_HUNG));
        assert_eq!(lost_at(3), (3, DXGI_ERROR_DEVICE_HUNG));
        assert_eq!(lost_at(u32::MAX).1, no_room().code());
    }
}

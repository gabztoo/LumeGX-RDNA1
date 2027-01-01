//! The title's graphics heap as one buffer in the card's memory, fed from
//! title memory at the moments the title states a range of it written.
//!
//! Title memory stays what the title reads and writes. The heap's title
//! buffer (the title's resource over its transient pool, frame heaps and
//! pools) gets one buffer in the card's memory, which shaders bind and
//! which is the layer's only copy of it (`crate::shadow`, the fed heap).
//! Its whole range goes up once when it is made ([`fill`]). After that the
//! title-side hooks call [`written`] with each range the title announces:
//! the bytes are taken from title memory into upload memory at once, on the
//! caller's thread, and a copy of them into the card buffer is queued.
//! Ahead of every host submission the copies queued so far go to the copy
//! queue (`crate::host`, `Host::copy_send`), and the submission's queue
//! waits for them (`Host::behind_copies`). Nothing comes back from the card
//! and nothing is compared: the card's own writes live in the card buffer
//! alone, and the ranges the card alone writes (the title's frame heaps 4
//! and 5, [`cards_own`]) are never a copy's destination.
//!
//! The feed knows nothing of the title's structures: the hooks turn the
//! title's calls into byte ranges.
//!
//! In card memory the CPU maps (`LARP_FED_MAPPED`) the bytes go straight
//! into the card buffer, each part of the heap (`LARP_FEED_RANGES`)
//! under a lock of its own (`ranges`, with the order of the locks). With
//! `LARP_FEED_RANGES_COPIED` the copied form has those locks too, and the
//! feed's own covers no copy of bytes but the first fill's.
//!
//! The feed's lock protects what the feed holds; upload memory is made with
//! no lock held, since every submission takes the lock, and the range it
//! was made for is worked out again under the lock before it is cut
//! (`Feed`).
//!
//! Diagnostics builds, `LARP_HEAP_CHECK=1`: the feed keeps a model in
//! the PC's memory of every byte it queued, the first fill's included, and
//! at each flip ([`flipped`]) compares title memory with it over the heap's
//! range but the transient pool ([`transient_pool`]), whose pages of
//! contexts still recording differ rightly. A difference is a CPU write no
//! announcement carried; one in the card's own ranges is a CPU write where
//! the design has the CPU write nothing. And at each list's submission
//! ([`Reads`]) it compares title memory with the model over the ranges of
//! the heap the list's binds read, the transient pool's included: a
//! difference there is bytes a list is sent to read that had not gone up
//! as they are, announced after the list or written after their
//! announcement.
//!
//! Such a difference is one of three things, which the submission alone
//! cannot tell apart: bytes the title wrote for the list's frame and
//! announced only after the submission (the card is stale for the list);
//! bytes inside a wide view that no shader of the list reads; bytes the
//! title already wrote for a later frame, or a list submitted late (a part
//! a queue held behind a wait). So each differing range is said with the
//! list's host queue, whether it is a released part, how many frame-heap
//! flips lie between the recording of its binds and its submission, the
//! program whose bind asked and the runs of differing bytes in it (where in
//! a view they lie); and it is followed ([`Follow`]) to the announcements
//! that cover its runs afterwards: which announcement, before the list's
//! flight landed or by which flip, and whether it carried the bytes the
//! list was sent beside, or never within [`FOLLOW_FLIPS`] flips.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use crate::host::{CopyClass, CopyUp};
use crate::shadow::Shadow;
use crate::staging::{Made, Piece, Staging, Want};

#[cfg(feature = "diagnostics")]
mod poolcheck;
pub mod poolnarrow;
mod ranges;

/// What the title's announcement was (for the counts only).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A cache write-back of cached heap memory.
    WriteBack,
    /// The frame heaps' flip: what was allocated after the write-back job.
    Flip,
    /// A transient page released.
    TransientRelease,
    /// A kept transient page at a kick, up to its cursor.
    TransientKick,
    /// A transient page its context retired and still holds, at the enqueue
    /// of lists that read it.
    TransientRetired,
    /// The material constants pool.
    Material,
    /// The record pool.
    RecordPool,
    /// The instance lists a view's finish job fills (frame heap 5).
    InstanceLists,
    /// A write of the layer's own into title memory ([`layer_wrote`]).
    Layer,
}

#[cfg(feature = "diagnostics")]
impl Event {
    /// The announcement in words, for the check's lines.
    fn words(self) -> &'static str {
        match self {
            Event::WriteBack => "a cache write-back",
            Event::Flip => "the frame heaps' flip",
            Event::TransientRelease => "a transient release",
            Event::TransientKick => "a transient kick",
            Event::TransientRetired => "a retired transient page at an enqueue",
            Event::Material => "the material constants",
            Event::RecordPool => "the record pool",
            Event::InstanceLists => "a view's instance lists",
            Event::Layer => "a write of ours",
        }
    }
}

/// How many [`Event`]s there are.
const EVENTS: usize = 9;

/// Whether the title-side hooks are all in ([`hooked`]).
static HOOKED: AtomicBool = AtomicBool::new(false);

/// Whether the heap is not fed: said once, at the first ask for its title
/// buffer that finds it cannot be ([`feeding`], [`refused`]).
static NOT_FED: AtomicBool = AtomicBool::new(false);

/// The title-side hooks are all in: announcements will come. Without this
/// the heap is not fed.
pub fn hooked() {
    HOOKED.store(true, Ordering::Relaxed);
}

/// Whether the heap is fed here (or is to be, once its title buffer is
/// asked for): otherwise a hook has nothing to tell.
pub fn on() -> bool {
    HOOKED.load(Ordering::Relaxed) && !NOT_FED.load(Ordering::Acquire)
}

/// A title buffer `[start, start + len)` of the graphics heap is asked for
/// a copy (`crate::shadow`): whether the heap is fed. Says once why not.
pub(crate) fn feeding(start: u64, len: u64) -> bool {
    if NOT_FED.load(Ordering::Acquire) {
        return false;
    }
    if made() {
        return true;
    }
    if !HOOKED.load(Ordering::Relaxed) {
        refused(
            start,
            len,
            "the heap events' hooks, the title's statements that a range of the heap is written, are not all in \
             for this build (`apps/larp` `heap_events`)",
        );
        return false;
    }
    if !crate::titleviews::shown(start as usize, len as usize) {
        refused(start, len, "the runtime's views do not show all of its memory");
        return false;
    }
    true
}

/// The heap is not fed from now on, for `why`: each title buffer in it has
/// a host copy of its own, as other title memory (said once).
pub(crate) fn refused(start: u64, len: u64, why: &str) {
    if !NOT_FED.swap(true, Ordering::AcqRel) {
        tracing::warn!("the title's graphics heap {start:#x}+{len:#x} is not fed, its buffers have host copies of their own: {why}");
    }
}

/// Whether the card buffer is made ([`fill`]).
pub(crate) fn made() -> bool {
    RANGE[1].load(Ordering::Acquire) != 0
}

/// A title buffer `[start, start + len)` of the graphics heap that the fed
/// heap does not hold has a host copy of its own beside it (said once: the
/// heap has one title buffer over all of it, and that is what is fed).
pub(crate) fn beside(start: u64, len: u64) {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!(
            "the title's graphics heap: a title buffer {start:#x}+{len:#x} outside the fed heap's range has a host copy of its own (said once)"
        )
    });
}

/// A named part of the heap's title memory, `[from, to)`, for the check's
/// report ([`regions`]).
#[derive(Clone, Copy, Debug)]
pub struct Region {
    pub name: &'static str,
    pub from: usize,
    pub to: usize,
}

/// A copy queued: `len` bytes from `offset` of upload buffer `buffer` (cut
/// from arena `arena`, `crate::staging::Piece`), to offset `at` of the card
/// buffer.
pub(crate) struct Queued {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) offset: u64,
    pub(crate) arena: Option<usize>,
    pub(crate) at: u64,
    pub(crate) len: u64,
}

/// The card buffer and what it is of.
struct Heap {
    /// Title memory `[start, end)`: the heap's title buffer.
    start: usize,
    end: usize,
    /// Its copy, the fed heap (`Shadow::fed`), which holds the card buffer.
    shadow: Arc<Shadow>,
}

/// What the feed holds, under one lock: an announcement takes its bytes and
/// queues its copy under it, so the copies are queued in the order the
/// bytes were taken, whatever threads announce.
///
/// The lock protects what the feed holds; the host's calls that make memory
/// (upload memory, `crate::staging`) are made with no lock held, since every
/// submission takes this lock ([`send`]). Where a range needs upload memory
/// not yet made, the announcement lets the lock go, has it made, takes the
/// lock again and goes on from that range ([`written`], [`fill`]).
struct Feed {
    heap: Option<Heap>,
    /// The card buffer's first byte as the CPU maps it, where it lies in card
    /// memory the CPU maps (`Shadow::fed_mapped`): the first fill goes there
    /// at once, and no copy is queued; so do the announcements behind it,
    /// but by [`RANGED`] where that is set. 0: fed by copies.
    mapped: usize,
    queued: Vec<Queued>,
    /// Pieces cut whose bytes are being copied with the lock let go
    /// ([`queue_apart`]): queued when they are there.
    copying: u32,
    staging: Staging,
    /// The ranges the card alone writes, `[from, to)`, sorted and apart
    /// ([`cards_own`]).
    cards_own: Vec<(usize, usize)>,
    /// The heap's named parts ([`regions`]), for the check's report.
    #[cfg(feature = "diagnostics")]
    regions: Vec<Region>,
    /// With the check ([`check_on`]): the heap's bytes as the feed queued
    /// them, from the heap's start.
    #[cfg(feature = "diagnostics")]
    model: Option<Vec<u8>>,
    /// With the check: the differing ranges of lists' reads being followed
    /// to the announcements that cover them.
    #[cfg(feature = "diagnostics")]
    follow: Follow,
    /// With the check: the records left out of the pool region's last
    /// write-back ([`left_out`]), sorted: `[from, to)` and the address of
    /// the title's byte whose bit 0 says that the record is in use.
    #[cfg(feature = "diagnostics")]
    left_out: Vec<(usize, usize, usize)>,
    /// The title's pools and their records that differ at lists' submissions.
    #[cfg(feature = "diagnostics")]
    records: poolcheck::Records,
}

/// Whether `at` lies in a record left out as free ([`Feed::left_out`]) that
/// is free still.
#[cfg(feature = "diagnostics")]
fn still_free(left_out: &[(usize, usize, usize)], at: usize) -> bool {
    let i = left_out.partition_point(|r| r.1 <= at);
    // SAFETY: a byte of a title pool's map, kept for the run.
    left_out.get(i).is_some_and(|&(from, _, used)| from <= at && unsafe { (used as *const u8).read_volatile() } & 1 == 0)
}

/// With the check: differing bytes in free records left out, found at the
/// flips and at lists' submissions, since the last line. They are no fault
/// and are in no other count.
#[cfg(feature = "diagnostics")]
static IN_FREE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether the check is on (`LARP_HEAP_CHECK=1`, diagnostics builds).
pub fn checking() -> bool {
    #[cfg(feature = "diagnostics")]
    return check_on();
    #[cfg(not(feature = "diagnostics"))]
    false
}

/// With the check: the records left out of the pool region's write-back.
pub fn left_out(records: Vec<(usize, usize, usize)>) {
    #[cfg(feature = "diagnostics")]
    {
        let mut records = records;
        records.sort_unstable();
        feed().left_out = records;
    }
    #[cfg(not(feature = "diagnostics"))]
    drop(records);
}

/// With the check: the title's pools inside its pool region, each with the address of its map (a byte
/// a record, bit 0 set while it is in use, kept for the run).
pub fn title_pools(pools: &[(poolnarrow::Pool, usize)]) {
    #[cfg(feature = "diagnostics")]
    feed().records.pools(pools);
    #[cfg(not(feature = "diagnostics"))]
    let _ = pools;
}

static FEED: Mutex<Feed> = Mutex::new(Feed::new());

/// The transient pool's title range `[from, to)` ([`transient_pool`]).
static TRANSIENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The title's transient pool is `[range.0, range.1)` of title memory: the
/// check leaves it out ([`flipped`]).
pub fn transient_pool(range: (usize, usize)) {
    TRANSIENT[0].store(range.0 as u64, Ordering::Relaxed);
    TRANSIENT[1].store(range.1 as u64, Ordering::Relaxed);
}

/// `LARP_HEAP_CHECK=1` (diagnostics builds): the check of what went up
/// against title memory, at each flip and at each list's submission.
#[cfg(feature = "diagnostics")]
pub(crate) fn check_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LARP_HEAP_CHECK").is_some_and(|v| v == "1"))
}

fn feed() -> std::sync::MutexGuard<'static, Feed> {
    FEED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The heap's title range `[start, end)` once its card buffer is made (0, 0
/// before): asked with no lock. Set once, under the feed's lock.
static RANGE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The heap with a lock for each part of it: set once, when the first fill
/// is done, still under the feed's lock. In card memory the CPU maps unset
/// with `LARP_FEED_RANGES=0` and with the check (its model is under the
/// feed's lock); fed by copies set with `LARP_FEED_RANGES_COPIED=1` alone,
/// with the check too ([`queue_apart`] keeps its model).
static RANGED: OnceLock<ranges::Ranged> = OnceLock::new();

/// Whether copies are queued (asked at every submission).
static QUEUED: AtomicBool = AtomicBool::new(false);

/// Since the last frame line: per [`Event`], copies queued and their bytes;
/// then ranges refused (in the card's own memory) and their bytes; ranges
/// dropped before the card buffer was made and their bytes; reads of title
/// memory that faulted and went through the kernel; microseconds the
/// feed's lock, or a range's ([`RANGED`]), was held by announcements.
static COUNTS: [AtomicU64; 2 * EVENTS + 6] = [const { AtomicU64::new(0) }; 2 * EVENTS + 6];
const REFUSED: usize = 2 * EVENTS;
const DROPPED: usize = 2 * EVENTS + 2;
const FAULTED: usize = 2 * EVENTS + 4;
const HELD_US: usize = 2 * EVENTS + 5;

fn count(at: usize, n: u64) {
    COUNTS[at].fetch_add(n, Ordering::Relaxed);
}

/// Upload buffers made for the feed since the start: arenas, buffers of
/// their own; and their bytes.
static MADE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// [`Staging`]'s note of an upload buffer made.
fn uploads_made(arena: bool, bytes: u64) {
    let i = usize::from(!arena);
    MADE[i].fetch_add(1, Ordering::Relaxed);
    MADE[2 + i].fetch_add(bytes, Ordering::Relaxed);
}

/// Copies `len` bytes of title memory at `src` into `dst` (upload memory
/// of ours). The source lies in the heap's range, which the runtime's views
/// showed whole when the card buffer was made and which stays reserved for
/// the run, so it is read where it is; a fault all the same goes to the
/// kernel's read, and a range the kernel cannot read either is zeros.
fn take(src: usize, dst: *mut u8, len: usize) {
    if crate::safecopy::copy_known(src as *const u8, dst, len) {
        return;
    }
    count(FAULTED, 1);
    // SAFETY: `dst` is mapped upload memory of `len` bytes, or as much of the
    // mapped card buffer, written only by this thread under the feed's lock
    // or its range's.
    let into = unsafe { std::slice::from_raw_parts_mut(dst, len) };
    if !crate::host::read_title(src as *const u8, into) {
        into.fill(0);
    }
}

impl Feed {
    const fn new() -> Feed {
        Feed {
            heap: None,
            mapped: 0,
            queued: Vec::new(),
            copying: 0,
            staging: Staging::new("upload memory of the fed graphics heap", uploads_made),
            cards_own: Vec::new(),
            #[cfg(feature = "diagnostics")]
            regions: Vec::new(),
            #[cfg(feature = "diagnostics")]
            model: None,
            #[cfg(feature = "diagnostics")]
            follow: Follow::new(),
            #[cfg(feature = "diagnostics")]
            left_out: Vec::new(),
            #[cfg(feature = "diagnostics")]
            records: poolcheck::Records::new(),
        }
    }

    /// Title bytes `[from, to)` of the heap into upload memory, and their
    /// copy queued, in this one section of the feed's lock. `made`: upload
    /// memory made for this range's [`Want`] with the lock let go, taken
    /// first; what of it is not used stays there for the caller to drop
    /// with the lock let go. `Err`: the range needs upload memory not yet
    /// made, and nothing was taken or queued.
    fn queue(&mut self, start: usize, from: usize, to: usize, made: &mut Option<Made>) -> Result<(), Want> {
        if self.mapped != 0 {
            // Straight into the card buffer (card memory the CPU maps): no upload memory, no copy.
            let into = (self.mapped + (from - start)) as *mut u8;
            #[cfg(feature = "diagnostics")]
            if let Some(model) = &mut self.model {
                let beside = &mut model[from - start..to - start];
                take(from, beside.as_mut_ptr(), to - from);
                // SAFETY: `into` is the mapped card buffer's range for `[from, to)`, apart from the model.
                unsafe { std::ptr::copy_nonoverlapping(beside.as_ptr(), into, to - from) };
                written_through();
                return Ok(());
            }
            take(from, into, to - from);
            written_through();
            return Ok(());
        }
        let len = (to - from) as u64;
        let Piece { buffer, offset, data, arena } = self.staging.cut_from(len, made)?;
        // With the check: taken into the model, and from there into the
        // upload memory (write-combined: not read back).
        #[cfg(feature = "diagnostics")]
        if let Some(model) = &mut self.model {
            let beside = &mut model[from - start..to - start];
            take(from, beside.as_mut_ptr(), to - from);
            // SAFETY: `data` is mapped upload memory of `to - from` bytes,
            // apart from the model.
            unsafe { std::ptr::copy_nonoverlapping(beside.as_ptr(), data, to - from) };
            self.queued.push(Queued { buffer, offset, arena, at: (from - start) as u64, len });
            QUEUED.store(true, Ordering::Release);
            return Ok(());
        }
        take(from, data, to - from);
        self.queued.push(Queued { buffer, offset, arena, at: (from - start) as u64, len });
        QUEUED.store(true, Ordering::Release);
        Ok(())
    }
}

/// Title bytes `[from, to)`, inside one range of [`RANGED`] whose lock the
/// caller holds, into upload memory, and then their copy queued: the feed's
/// lock is held for the cut and for the queueing, not while the bytes are
/// copied. `made` and `Err` as for [`Feed::queue`].
fn queue_apart(feed: &Mutex<Feed>, start: usize, from: usize, to: usize, event: Event, made: &mut Option<Made>) -> Result<(), Want> {
    let piece = locked(feed, event, to - from).cut_apart((to - from) as u64, made)?;
    // With the check: beside first (upload memory is not read back), and
    // into the model as the piece is queued.
    #[cfg(feature = "diagnostics")]
    if check_on() {
        let mut beside = vec![0u8; to - from];
        take(from, beside.as_mut_ptr(), to - from);
        // SAFETY: `data` is mapped upload memory of `to - from` bytes, this
        // piece's alone, apart from `beside`.
        unsafe { std::ptr::copy_nonoverlapping(beside.as_ptr(), piece.data, to - from) };
        written_through();
        let mut feed = locked(feed, event, to - from);
        if let Feed { follow, records, model: Some(model), .. } = &mut *feed {
            model[from - start..to - start].copy_from_slice(&beside);
            follow.stated(from, to, event, model, start);
            records.covered(from, to);
        }
        feed.queue_piece(piece, (from - start) as u64, (to - from) as u64);
        return Ok(());
    }
    take(from, piece.data, to - from);
    // The bytes are out of this processor before any thread finds the piece.
    written_through();
    locked(feed, event, to - from).queue_piece(piece, (from - start) as u64, (to - from) as u64);
    Ok(())
}

/// [`queue_apart`] for `pieces`, all inside the one range whose lock the caller holds: the feed's
/// lock is taken once for all their cuts and once to queue them all. How many are queued: the
/// others want upload memory not yet made. (Not with the check: [`go_together`].)
fn queue_apart_together(feed: &Mutex<Feed>, start: usize, pieces: &[(usize, usize)], event: Event) -> usize {
    let bytes = pieces.iter().map(|&(a, b)| b - a).sum();
    let mut cut = Vec::with_capacity(pieces.len());
    {
        let mut feed = locked(feed, event, bytes);
        for &(a, b) in pieces {
            let Ok(piece) = feed.cut_apart((b - a) as u64, &mut None) else { break };
            cut.push(piece);
        }
    }
    for (piece, &(a, b)) in cut.iter().zip(pieces) {
        take(a, piece.data, b - a);
    }
    // The bytes are out of this processor before any thread finds the pieces.
    written_through();
    let went = cut.len();
    if went > 0 {
        let mut feed = locked(feed, event, bytes);
        for (piece, &(a, b)) in cut.into_iter().zip(pieces) {
            feed.queue_piece(piece, (a - start) as u64, (b - a) as u64);
        }
    }
    went
}

/// The feed's lock for an announcement's cut or piece, its long waits in the
/// timeline.
fn locked(feed: &Mutex<Feed>, event: Event, len: usize) -> std::sync::MutexGuard<'_, Feed> {
    let waiting = crate::timeline::since();
    let feed = feed.lock().unwrap_or_else(|e| e.into_inner());
    crate::timeline::long(waiting, crate::timeline::FEED_WAITED + event as u32, len as u64);
    feed
}

impl Feed {
    /// A piece for `len` bytes that the caller copies with the lock let go,
    /// then to [`Feed::queue_piece`]. Until that its arena is held.
    fn cut_apart(&mut self, len: u64, made: &mut Option<Made>) -> Result<Piece, Want> {
        let piece = self.staging.cut_from(len, made)?;
        self.copying += 1;
        Ok(piece)
    }

    /// The bytes of `piece` ([`Feed::cut_apart`]) are all in it: its copy to
    /// `at` of the card buffer is queued.
    fn queue_piece(&mut self, piece: Piece, at: u64, len: u64) {
        self.copying -= 1;
        self.queued.push(Queued { buffer: piece.buffer, offset: piece.offset, arena: piece.arena, at, len });
        QUEUED.store(true, Ordering::Release);
    }

    /// All that is queued, taken by submission `number`, and the arenas idle
    /// long enough (for [`crate::staging::let_go`], unlocked).
    fn take_queued(&mut self, number: u64) -> (Vec<Queued>, Vec<ID3D12Resource>) {
        QUEUED.store(false, Ordering::Release);
        let queued = std::mem::take(&mut self.queued);
        TAKES[0].fetch_add(1, Ordering::Relaxed);
        if self.copying > 0 {
            TAKES[1].fetch_add(1, Ordering::Relaxed);
            TAKES[2].fetch_add(u64::from(self.copying), Ordering::Relaxed);
        }
        for q in &queued {
            self.staging.taken(q.arena, number);
        }
        (queued, self.staging.trim_now())
    }
}

/// Bytes went straight into the mapped card buffer: the CPU's write-combined
/// stores are drained before the lock is let go, so that a submission
/// made after the announcement sees them (a store fence: write-combined
/// stores are not ordered by the lock alone).
fn written_through() {
    #[cfg(target_arch = "x86_64")]
    // SAFETY: a plain store fence; SSE is in every x86-64 CPU.
    unsafe {
        std::arch::x86_64::_mm_sfence()
    };
    #[cfg(not(target_arch = "x86_64"))]
    std::sync::atomic::fence(Ordering::SeqCst);
}

/// Whether the fed heap is written straight into card memory the CPU maps.
fn feed_mapped_now() -> bool {
    feed().mapped != 0
}

/// Who is told once, as the fed heap is made, whether it is written straight
/// into card memory ([`when_made`]).
static WHEN_MADE: OnceLock<fn(bool)> = OnceLock::new();

/// Calls `told` once, when the fed heap is made and full, on the thread that
/// made it and with no lock of the feed held: with whether it is written
/// straight into card memory the CPU maps (not: through upload memory and
/// the copy queue). The graphics device is known by then. Call before the
/// title runs; the first caller stays.
pub fn when_made(told: fn(bool)) {
    let _ = WHEN_MADE.set(told);
}

/// No upload memory could be made for a range of the heap: it did not go
/// up (said once).
fn no_upload_memory() {
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| tracing::warn!("the fed graphics heap: no upload memory; a range goes up later (said once)"));
}

/// Ranges of the heap announced and not gone up, for want of upload memory.
/// The title announces what it wrote once (a material's constants, a record):
/// left out, the card would read what was there before for as long as the
/// title keeps it. Sent ahead of the next submission there is memory for
/// ([`pay_owed`]), with the bytes title memory has then.
static OWED: Mutex<Owed> = Mutex::new(Owed(std::collections::BTreeMap::new()));
/// The bytes in [`OWED`], asked at every submission.
static OWES: AtomicU64 = AtomicU64::new(0);

/// Ranges by their start (their end, and the last announcement of them),
/// apart from one another.
struct Owed(std::collections::BTreeMap<usize, (usize, Event)>);

impl Owed {
    /// More than this are held as one, from the first to the last.
    const MOST: usize = 4096;

    /// `[from, to)` is owed too: one with those it meets.
    fn add(&mut self, mut from: usize, mut to: usize, event: Event) {
        while let Some((&a, &(b, _))) = self.0.range(..=to).next_back()
            && b >= from
        {
            self.0.remove(&a);
            (from, to) = (from.min(a), to.max(b));
        }
        self.0.insert(from, (to, event));
        if self.0.len() > Self::MOST
            && let (Some((&a, _)), Some((_, &(b, _)))) = (self.0.first_key_value(), self.0.last_key_value())
        {
            self.0.clear();
            self.0.insert(a, (b, event));
        }
    }

    fn bytes(&self) -> u64 {
        self.0.iter().map(|(a, (b, _))| (b - a) as u64).sum()
    }
}

/// The bytes announced that have not gone up yet, for want of upload memory.
pub(crate) fn owed() -> u64 {
    OWES.load(Ordering::Relaxed)
}

fn owe(from: usize, to: usize, event: Event) {
    if from >= to {
        return;
    }
    let mut owed = OWED.lock().unwrap_or_else(|e| e.into_inner());
    owed.add(from, to, event);
    OWES.store(owed.bytes(), Ordering::Release);
}

/// Sends what is owed ([`OWED`]), ahead of the submission about to start, as
/// far as upload memory may be asked for and is had.
pub(crate) fn pay_owed() {
    if OWES.load(Ordering::Acquire) == 0
        || !crate::shortmem::may_ask(crate::shortmem::Of::Pc, crate::staging::ARENA)
    {
        return;
    }
    let (all, bytes) = {
        let mut owed = OWED.lock().unwrap_or_else(|e| e.into_inner());
        let bytes = owed.bytes();
        OWES.store(0, Ordering::Release);
        (std::mem::take(&mut owed.0), bytes)
    };
    let mut had = true;
    for (from, (to, event)) in all {
        // (One that finds none is owed again, from where it stopped.)
        if had {
            had = goes_up(from, to - from, event);
        } else {
            owe(from, to, event);
        }
    }
    tracing::info!("the fed graphics heap: {} KB that had no upload memory went up late, {} KB still owed", bytes.saturating_sub(owed()) >> 10, owed() >> 10);
}

/// The fed heap `shadow` (`Shadow::fed`) is made: it is registered, and its
/// whole range goes up from title memory, under the feed's lock (an
/// announcement is then either before it, and inside it, or after it, and
/// queued). Its upload memory is made first with no lock held
/// ([`Feed`]); the lock is then taken again, and if another fill came first
/// what was made is dropped with the lock let go. False if no upload memory
/// could be had for it (the heap is then not fed), or if another fill came
/// first.
pub(crate) fn fill(shadow: &Arc<Shadow>) -> bool {
    let (start, len) = shadow.span();
    let (start, end) = (start as usize, (start + len) as usize);
    let mut made: Option<Made> = None;
    loop {
        let mut feed = feed();
        if feed.heap.is_some() || LAYER.load(Ordering::Acquire) {
            drop(feed);
            drop(made);
            return false;
        }
        #[cfg(feature = "diagnostics")]
        if check_on() {
            feed.model = Some(vec![0; end - start]);
        }
        feed.mapped = shadow.fed_mapped().map_or(0, |m| m as usize);
        if let Err(want) = feed.queue(start, start, end, &mut made) {
            #[cfg(feature = "diagnostics")]
            {
                feed.model = None;
            }
            drop(feed);
            drop(made.take());
            match want.make() {
                Some(m) => {
                    made = Some(m);
                    continue;
                }
                None => {
                    no_upload_memory();
                    return false;
                }
            }
        }
        #[cfg(feature = "diagnostics")]
        if check_on() {
            tracing::debug!(
                "the fed graphics heap's check (LARP_HEAP_CHECK=1): title memory against what went up, at each flip and at \
                 each list's submission over the ranges its binds read"
            );
        }
        feed.heap = Some(Heap { start, end, shadow: shadow.clone() });
        // (Before the range: a caller that finds the range finds the copy.)
        let _ = FED.set(shadow.clone());
        let by_range = if feed.mapped != 0 { ranges::on() && !checking() } else { ranges::copied_on() };
        if by_range {
            // SAFETY: 0, or the card buffer's mapping, of the heap's length;
            // the heap keeps it for the run. All is copied, and an announcement
            // that waits for the feed's lock now looks here first.
            let _ = RANGED.set(unsafe { ranges::Ranged::new(start, end, feed.mapped, &feed.cards_own) });
        }
        RANGE[0].store(start as u64, Ordering::Release);
        RANGE[1].store(end as u64, Ordering::Release);
        drop(feed);
        drop(made);
        let mapped = feed_mapped_now();
        if mapped {
            tracing::info!(
                "the title's graphics heap {start:#x}+{len:#x}: one buffer in card memory the CPU maps, written from title \
                 memory at the title's announcements (LARP_FED_MAPPED); no copies, nothing compared, nothing fetched back; {}",
                match RANGED.get() {
                    Some(_) => format!("a lock for each {} KB (LARP_FEED_RANGES)", ranges::BYTES >> 10),
                    None => "one lock".to_owned(),
                }
            );
        } else {
            tracing::info!(
                "the title's graphics heap {start:#x}+{len:#x}: one buffer in the card's memory, fed from title memory at the \
                 title's announcements through the copy queue; nothing compared, nothing fetched back, no guards; {}",
                match RANGED.get() {
                    Some(_) => format!("a lock for each {} KB (LARP_FEED_RANGES_COPIED)", ranges::BYTES >> 10),
                    None => "one lock".to_owned(),
                }
            );
        }
        if let Some(told) = WHEN_MADE.get() {
            told(mapped);
        }
        return true;
    }
}

/// The fed heap, if it holds title memory `[start, start + len)`: another
/// title buffer inside the heap's shares its copy.
pub(crate) fn holding(start: u64, len: u64) -> Option<Arc<Shadow>> {
    holds(start, len).then(|| feed().heap.as_ref().map(|h| h.shadow.clone())).flatten()
}

/// Whether title memory `[at, at + len)` lies in the fed heap (two loads).
pub(crate) fn holds(at: u64, len: u64) -> bool {
    let end = RANGE[1].load(Ordering::Acquire);
    end != 0 && at >= RANGE[0].load(Ordering::Acquire) && at.saturating_add(len) <= end
}

/// The fed heap's copy once its card buffer is made, with no lock: it is
/// made once and never let go (the feed holds it for the run), so what
/// is made on its buffer or answers with it needs no count of its own.
static FED: OnceLock<Arc<Shadow>> = OnceLock::new();

/// [`FED`], if title memory `[at, at + len)` lies in the fed heap.
pub(crate) fn copy_holding(at: u64, len: u64) -> Option<&'static Arc<Shadow>> {
    if !holds(at, len) {
        return None;
    }
    FED.get()
}

/// The fed heap over title memory `[start, end)` with copy `shadow`, for a test: nothing is fed.
#[cfg(test)]
pub(crate) fn fed_for_test(shadow: Arc<Shadow>, start: u64, end: u64) {
    let _ = FED.set(shadow);
    RANGE[0].store(start, Ordering::Release);
    RANGE[1].store(end, Ordering::Release);
}

/// The card buffer, with the title range it is of (start, bytes), once it
/// is made.
pub(crate) fn card_buffer() -> Option<(ID3D12Resource, u64, u64)> {
    let feed = feed();
    let heap = feed.heap.as_ref()?;
    Some((heap.shadow.buffer.clone(), heap.start as u64, (heap.end - heap.start) as u64))
}

/// The announcements from this size up are remembered for [`note_repeat`].
const REPEAT_FROM: usize = 64 * 1024;
/// How many of a frame's large announcements [`note_repeat`] remembers.
const REPEAT_RANGES: usize = 16;
/// `LARP_COPY_SIZES`: the last large announcements since the frame's flip (a ring),
/// and the next slot to write.
static RECENT: std::sync::Mutex<([(usize, usize); REPEAT_RANGES], usize)> = std::sync::Mutex::new(([(0, 0); REPEAT_RANGES], 0));
/// `LARP_COPY_SIZES`: bytes announced again, by [`Event`]: the part of a large
/// announcement that lies in one of [`RECENT`]'s earlier ranges (each earlier
/// range counted by itself, so a range that overlaps several may count a byte twice,
/// never more than the announcement's length), and the announcements that overlapped.
static REPEATED: [AtomicU64; 2 * EVENTS] = [const { AtomicU64::new(0) }; 2 * EVENTS];

/// `LARP_COPY_SIZES`: a large announcement of `[address, end)`, counted against
/// the earlier large ones since the frame's flip, then remembered.
fn note_repeat(address: usize, end: usize, event: Event) {
    let mut recent = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let overlap: usize = recent.0.iter().map(|&(a, b)| end.min(b).saturating_sub(address.max(a))).sum::<usize>().min(end - address);
    if overlap > 0 {
        REPEATED[2 * event as usize].fetch_add(1, Ordering::Relaxed);
        REPEATED[2 * event as usize + 1].fetch_add(overlap as u64, Ordering::Relaxed);
    }
    let at = recent.1;
    recent.0[at % REPEAT_RANGES] = (address, end);
    recent.1 = at + 1;
}

/// `[from, to)` without the ranges in `skip` (sorted and apart), in order.
fn outside(from: usize, to: usize, skip: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = from;
    for &(a, b) in skip.iter().filter(|&&(a, b)| a < to && b > from) {
        if a > at {
            out.push((at, a));
        }
        at = at.max(b);
    }
    if at < to {
        out.push((at, to));
    }
    out
}

/// These bytes of title memory, `[address, address + len)`, are final now
/// (`event`: what the title's announcement was). Cut to the heap's range:
/// their copy into the card buffer is queued, with the bytes as they are
/// now, ahead of the next host submission; what lies in the card's own
/// ranges ([`cards_own`]) is refused (counted). Before the card buffer is
/// made they are dropped (counted): its first fill carries them. Called
/// from any title thread.
///
/// Where a range needs upload memory not yet made, the feed's lock is let
/// go while it is made ([`Feed`]) and the announcement goes on from that
/// range with the lock taken again, the ranges worked out again with the
/// card's own ranges as they are then. Each range's bytes are taken and
/// its copy queued in one section of the lock, so a later copy of the same
/// bytes holds later bytes.
///
/// Where none can be made, the rest of it is owed ([`OWED`]).
pub fn written(address: usize, len: usize, event: Event) {
    goes_up(address, len, event);
}

/// Announcements kept back and made together ([`written_together`]): the times that was done, the
/// ranges announced so, and the pieces they came to.
static TOGETHER: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// `ranges` of title memory (`[from, to)`, in any order) are final now, as [`written`] says of one:
/// what a job of the title's announced one by one, told once at its end. Ranges that touch or meet
/// go as one, and those under one lock go with that lock taken once. The bytes are read here, under
/// the lock, as for any announcement: an older one of the same bytes cannot land behind. Leaves
/// `ranges` empty.
pub fn written_together(ranges: &mut Vec<(usize, usize)>, event: Event) {
    if ranges.is_empty() {
        return;
    }
    TOGETHER[0].fetch_add(1, Ordering::Relaxed);
    TOGETHER[1].fetch_add(ranges.len() as u64, Ordering::Relaxed);
    join(ranges);
    TOGETHER[2].fetch_add(ranges.len() as u64, Ordering::Relaxed);
    if on() {
        go_together(ranges, event);
    }
    ranges.clear();
}

/// Sorts `ranges` and makes one of those that touch or meet.
fn join(ranges: &mut Vec<(usize, usize)>) {
    ranges.sort_unstable();
    ranges.dedup_by(|next, last| {
        let meet = next.0 <= last.1;
        if meet {
            last.1 = last.1.max(next.1);
        }
        meet
    });
}

fn go_together(ranges: &mut Vec<(usize, usize)>, event: Event) {
    let (start, stop) = (RANGE[0].load(Ordering::Acquire) as usize, RANGE[1].load(Ordering::Acquire) as usize);
    // Before there is a card buffer, and with the check, which follows each: one by one.
    if stop == 0 || checking() {
        for &(from, to) in ranges.iter() {
            goes_up(from, to - from, event);
        }
        return;
    }
    // (Outside the heap: nothing.)
    ranges.retain(|&(from, to)| from < stop && to > start);
    let Some(ranged) = RANGED.get() else {
        let mut feed = feed();
        let held = std::time::Instant::now();
        let left = feed.queue_all(ranges, event);
        drop(feed);
        count(HELD_US, held.elapsed().as_micros() as u64);
        for &(from, to) in &ranges[left..] {
            goes_up(from, to - from, event);
        }
        return;
    };
    // (What found no upload memory made: one by one, which makes it.)
    for (from, to) in ranged.written_together(ranges, event) {
        by_range(ranged, from, to, event);
    }
}

impl Feed {
    /// `ranges` (sorted and apart) queued, or written where the card buffer is mapped, in this one
    /// section of the feed's lock. How many went whole: the rest wants upload memory not yet made.
    fn queue_all(&mut self, ranges: &[(usize, usize)], event: Event) -> usize {
        let Some((start, end)) = self.heap.as_ref().map(|h| (h.start, h.end)) else { return 0 };
        self.queue_apart_from_own(start, end, ranges, event)
    }

    fn queue_apart_from_own(&mut self, start: usize, end: usize, ranges: &[(usize, usize)], event: Event) -> usize {
        let (mut pieces, mut bytes, mut refused) = (0, 0, [0; 2]);
        let mut went = 0;
        'all: for &(from, to) in ranges {
            let (from, to) = (from.max(start), to.min(end));
            let mut kept = 0;
            for (a, b) in outside(from, to, &self.cards_own) {
                if self.queue(start, a, b, &mut None).is_err() {
                    break 'all;
                }
                pieces += 1;
                kept += b - a;
            }
            bytes += kept;
            if kept < to - from {
                refused = [refused[0] + 1, refused[1] + (to - from - kept)];
            }
            went += 1;
        }
        for (at, n) in [(2 * event as usize, pieces), (2 * event as usize + 1, bytes), (REFUSED, refused[0]), (REFUSED + 1, refused[1])] {
            if n > 0 {
                count(at, n as u64);
            }
        }
        went
    }
}

/// [`written`]: false if some of it is owed.
fn goes_up(address: usize, len: usize, event: Event) -> bool {
    if len == 0 || !on() {
        return true;
    }
    let end = address.saturating_add(len);
    // Outside the heap, once its range is known: no lock.
    let (start, stop) = (RANGE[0].load(Ordering::Acquire) as usize, RANGE[1].load(Ordering::Acquire) as usize);
    if stop != 0 && (address >= stop || end <= start) {
        return true;
    }
    if len >= REPEAT_FROM && crate::safecopy::sizes::on() {
        note_repeat(address, end, event);
    }
    if let Some(ranged) = RANGED.get() {
        return by_range(ranged, address, end, event);
    }
    // Where the bytes not yet queued begin, and upload memory made for the
    // range there.
    let mut at = address;
    let mut made: Option<Made> = None;
    // Whether this announcement is counted among those refused in part.
    let mut refused = false;
    loop {
        let waiting = crate::timeline::since();
        let mut feed = feed();
        crate::timeline::long(waiting, crate::timeline::FEED_WAITED + event as u32, len as u64);
        let held = std::time::Instant::now();
        let since = crate::timeline::since();
        // Made while this waited: under the ranges' locks, as those that came
        // after it, or its bytes could land behind newer ones. (Asked before
        // the heap, which there is none of where a layer has the feed: the fill
        // may have passed these bytes before they were written.)
        if let Some(ranged) = RANGED.get() {
            drop(feed);
            return by_range(ranged, address, end, event);
        }
        let Some(heap) = &feed.heap else {
            drop(feed);
            drop(made);
            count(DROPPED, 1);
            count(DROPPED + 1, len as u64);
            return true;
        };
        let (start, from, to) = (heap.start, at.max(heap.start), end.min(heap.end));
        // The range that wants upload memory, and where it begins.
        let mut wanted: Option<(Want, usize)> = None;
        if from < to {
            let pieces = outside(from, to, &feed.cards_own);
            let mut kept = 0;
            for (a, b) in pieces {
                match feed.queue(start, a, b, &mut made) {
                    Ok(()) => {
                        kept += b - a;
                        count(2 * event as usize, 1);
                        count(2 * event as usize + 1, (b - a) as u64);
                        // With the check: the differing runs this covers are stated.
                        #[cfg(feature = "diagnostics")]
                        if let Feed { follow, records, model: Some(model), .. } = &mut *feed {
                            follow.stated(a, b, event, model, start);
                            records.covered(a, b);
                        }
                    }
                    Err(want) => {
                        wanted = Some((want, a));
                        break;
                    }
                }
            }
            // The card's own bytes passed over in this section.
            let passed = wanted.as_ref().map_or(to, |w| w.1) - from;
            if kept < passed {
                if !refused {
                    count(REFUSED, 1);
                    refused = true;
                }
                count(REFUSED + 1, (passed - kept) as u64);
            }
        }
        drop(feed);
        count(HELD_US, held.elapsed().as_micros() as u64);
        crate::timeline::long(since, crate::timeline::FEED_HELD + event as u32, (to.max(from) - from) as u64);
        // Made for a range that came out otherwise: dropped unlocked.
        drop(made.take());
        let Some((want, a)) = wanted else { return true };
        match want.make() {
            Some(m) => made = Some(m),
            None => {
                no_upload_memory();
                owe(a, to, event);
                return false;
            }
        }
        at = a;
    }
}

/// [`goes_up`] with a lock for each part of the heap.
fn by_range(ranged: &ranges::Ranged, from: usize, to: usize, event: Event) -> bool {
    let Err(at) = ranged.written(from, to, event) else { return true };
    no_upload_memory();
    owe(at, to.min(RANGE[1].load(Ordering::Acquire) as usize), event);
    false
}

/// The layer itself wrote title memory `[at, at + len)` on the CPU (a value
/// a title list writes when it has run, what a card wrote put back, a title
/// copy carried out in memory: `crate::watch::our_write`,
/// `crate::queue::Written`): what of it lies in the fed heap goes up to the
/// card buffer as an announcement does, since title memory is the truth of
/// every byte the CPU writes there.
pub(crate) fn layer_wrote(at: usize, len: usize) {
    let (start, end) = (RANGE[0].load(Ordering::Acquire) as usize, RANGE[1].load(Ordering::Acquire) as usize);
    if end != 0 && at < end && at.saturating_add(len) > start {
        written(at, len, Event::Layer);
    }
}

/// The set of title address ranges `[from, to)` the card alone writes (the
/// title's frame heaps 4 and 5) is now `ranges`: what an announcement holds
/// there is refused ([`written`]). The hooks tell it at each frame flip.
pub fn cards_own(ranges: &[(usize, usize)]) {
    if crate::safecopy::sizes::on() {
        // A new frame (the flip tells the ranges once a frame): `note_repeat`'s ranges are the frame's.
        *RECENT.lock().unwrap_or_else(|e| e.into_inner()) = ([(0, 0); REPEAT_RANGES], 0);
    }
    let mut own: Vec<(usize, usize)> = ranges.iter().copied().filter(|&(a, b)| a < b).collect();
    own.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::with_capacity(own.len());
    for (a, b) in own {
        match joined.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    if let Some(ranged) = RANGED.get() {
        ranged.cards_own(&joined);
        // (The check asks the feed for them.)
        if checking() {
            feed().cards_own = joined;
        }
        return;
    }
    let mut feed = feed();
    feed.cards_own = joined;
    // Made while this waited.
    if let Some(ranged) = RANGED.get() {
        let own = feed.cards_own.clone();
        drop(feed);
        ranged.cards_own(&own);
    }
}

/// The heap's named parts are now `named` (the title's frame heaps' buffers
/// and pools, as the hooks know them): the check reports the bytes that
/// differ by them. The hooks tell it at each frame flip.
pub fn regions(named: &[Region]) {
    #[cfg(feature = "diagnostics")]
    if check_on() {
        let mut feed = feed();
        if feed.regions.len() != named.len() || feed.regions.iter().zip(named).any(|(a, b)| (a.from, a.to) != (b.from, b.to)) {
            feed.regions = named.to_vec();
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = named;
}

/// With the check: how many bytes of title memory `[from, to)` differ from
/// what went up of them, for an announcer that told them earlier than the
/// title did and wants to know that nothing was written since. 0 without
/// the check, and outside the heap.
pub fn unlike(from: usize, to: usize) -> usize {
    #[cfg(feature = "diagnostics")]
    if check_on() && from < to {
        let feed = feed();
        if let Feed { heap: Some(heap), model: Some(model), .. } = &*feed
            && from >= heap.start
            && to <= heap.end
        {
            let mut now = vec![0; to - from];
            if crate::host::read_title(from as *const u8, &mut now) {
                return now.iter().zip(&model[from - heap.start..to - heap.start]).filter(|(a, b)| a != b).count();
            }
        }
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = (from, to);
    0
}

/// A render layer has card memory of its own for the title's frame heaps and will have it fed ([`feed_layer`]): this one
/// makes no buffer for them any more. False if the title is not heard, or there is one already.
pub fn claimed_by_layer() -> bool {
    let feed = feed();
    on() && feed.heap.is_none() && RANGED.get().is_none() && !LAYER.swap(true, Ordering::AcqRel)
}

/// Whether [`claimed_by_layer`] was answered with yes.
static LAYER: AtomicBool = AtomicBool::new(false);

/// The layer that has [`claimed_by_layer`] is recording the first list that reads title memory `[start, end)`; its card
/// memory for it is mapped at `into`. All of it goes up now, once, and from here on what the title announces: as [`fill`]
/// does it, under the feed's lock, so that an announcement is either before the fill, and inside it, or after it.
///
/// # Safety
/// As for [`ranges::Ranged::new`]; called once, by that layer.
pub unsafe fn feed_layer(start: usize, end: usize, into: usize) {
    let began = std::time::Instant::now();
    let feed = feed();
    assert!(LAYER.load(Ordering::Acquire) && feed.heap.is_none(), "the frame heaps are fed to one layer");
    take(start, into as *mut u8, end - start);
    // SAFETY: by the contract.
    assert!(RANGED.set(unsafe { ranges::Ranged::new(start, end, into, &feed.cards_own) }).is_ok(), "the frame heaps are fed once");
    RANGE[0].store(start as u64, Ordering::Release);
    RANGE[1].store(end as u64, Ordering::Release);
    drop(feed);
    tracing::info!("the title's frame heaps {start:#x}+{:#x}: first read by a list; filled in {} ms, and written at the title's announcements from here on", end - start, began.elapsed().as_millis());
}

/// The title's frame heaps flipped (after the flip's own [`written`]
/// calls): with the check, title memory is compared with what went up, the
/// flip is counted ([`FLIPS`]), and the differing ranges of lists' reads
/// that are followed far enough are settled ([`Follow::flipped`]).
pub fn flipped() {
    #[cfg(feature = "diagnostics")]
    crate::passrec::flip();
    #[cfg(feature = "diagnostics")]
    if check_on() && on() {
        check();
        let flips = FLIPS.fetch_add(1, Ordering::Relaxed) + 1;
        let (lines, records) = {
            let mut feed = feed();
            (feed.follow.flipped(flips), feed.records.flipped(flips))
        };
        for line in lines {
            tracing::debug!("{line}");
        }
        for line in records {
            tracing::warn!("{line}");
        }
    }
}

/// The check's counts since the last report: flips checked, bytes that
/// differed, the 4 KiB pages they lay in, and of the bytes those in the
/// card's own ranges.
#[cfg(feature = "diagnostics")]
static CHECKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// At a flip, with the check: title memory over the heap's range but the
/// transient pool against the model, under the feed's lock (no announcement
/// changes either meanwhile). One line when something differs: the bytes,
/// the 4 KiB pages they lie in, those in the card's own ranges, and the
/// first sixteen differing bytes with what went up and what is there now.
#[cfg(feature = "diagnostics")]
fn check() {
    const CHUNK: usize = 1 << 20;
    let feed = feed();
    let (Some(heap), Some(model)) = (&feed.heap, &feed.model) else { return };
    let transient = (TRANSIENT[0].load(Ordering::Relaxed) as usize, TRANSIENT[1].load(Ordering::Relaxed) as usize);
    // Not before the transient pool is known: its pages would be compared.
    if transient.0 >= transient.1 {
        return;
    }
    let skip = [transient];
    // The bytes that differ, by named part; the last count is of those in
    // none.
    let mut by_part = vec![0u64; feed.regions.len() + 1];
    let own = |at: usize| {
        let i = feed.cards_own.partition_point(|&(_, b)| b <= at);
        feed.cards_own.get(i).is_some_and(|&(a, _)| a <= at)
    };
    let mut now = vec![0u8; CHUNK];
    let (mut bytes, mut pages, mut in_own, mut unread) = (0u64, 0u64, 0u64, 0u64);
    let mut last_page = usize::MAX;
    // The first differing bytes: the address, what went up, what title
    // memory holds.
    let mut first: Vec<(usize, u8, u8)> = Vec::new();
    for (a, b) in outside(heap.start, heap.end, &skip) {
        let mut at = a;
        while at < b {
            let n = (b - at).min(CHUNK);
            let now = &mut now[..n];
            if !crate::safecopy::copy_known(at as *const u8, now.as_mut_ptr(), n) && !crate::host::read_title(at as *const u8, now) {
                unread += n as u64;
                at += n;
                continue;
            }
            let was = &model[at - heap.start..at - heap.start + n];
            if now != was {
                for (i, (&is, &went)) in now.iter().zip(was).enumerate().filter(|(_, (x, y))| x != y) {
                    let address = at + i;
                    if still_free(&feed.left_out, address) {
                        IN_FREE[0].fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    bytes += 1;
                    if address >> 12 != last_page {
                        last_page = address >> 12;
                        pages += 1;
                    }
                    in_own += u64::from(own(address));
                    let part = feed.regions.iter().position(|r| (r.from..r.to).contains(&address));
                    by_part[part.unwrap_or(feed.regions.len())] += 1;
                    if first.len() < 16 {
                        first.push((address, went, is));
                    }
                }
            }
            at += n;
        }
    }
    let parts: Vec<String> = by_part
        .iter()
        .enumerate()
        .filter(|(_, n)| **n > 0)
        .map(|(i, n)| format!("{} {n}", feed.regions.get(i).map_or("elsewhere in the heap", |r| r.name)))
        .collect();
    drop(feed);
    for (c, v) in CHECKED.iter().zip([1, bytes, pages, in_own]) {
        c.fetch_add(v, Ordering::Relaxed);
    }
    if bytes > 0 || unread > 0 {
        let first: Vec<String> = first.iter().map(|(a, went, is)| format!("{a:#x} {went:02x}>{is:02x}")).collect();
        tracing::debug!(
            "the fed graphics heap at the flip: {bytes} bytes of title memory differ from what went up, in {pages} pages \
             of 4 KiB, {in_own} of them in the card's own ranges; by part: {}; the first (address, the byte that went \
             up > the byte there now) {}; {unread} bytes could not be read",
            parts.join(", "),
            first.join(", ")
        );
    }
}

/// The frame heaps' flips since the check began ([`flipped`]): the clock
/// the check measures lists and announcements by. The title records the
/// lists of frame k between the flip that begins k and the next one, and
/// states frame k's frame-heap bytes final at its write-back job (after
/// the first flip) and at the next flip's ranges.
#[cfg(feature = "diagnostics")]
static FLIPS: AtomicU64 = AtomicU64::new(0);

/// A program whose bind asked for a range: its stage and the first 8 bytes
/// of its hash, as other lines print programs.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Program {
    stage: &'static str,
    hash: u64,
}

#[cfg(feature = "diagnostics")]
fn program_words(program: Option<Program>) -> String {
    match program {
        Some(p) => format!("{} {:016x}", p.stage, p.hash),
        None => "no program (a bind outside a stage's roots and tables)".to_owned(),
    }
}

#[cfg(feature = "diagnostics")]
thread_local! {
    /// With the check: the program whose stage this thread binds
    /// ([`Binding`]).
    static PROGRAM: std::cell::Cell<Option<Program>> = const { std::cell::Cell::new(None) };
    /// With the check: the submission this thread prepares: its host
    /// queue ([`Submitting`], `usize::MAX` none), and whether its lists are
    /// a part a queue held behind a wait and released ([`Released`]).
    static SUBMITTING: std::cell::Cell<(usize, bool)> = const { std::cell::Cell::new((usize::MAX, false)) };
}

/// With the check, while a stage of a draw or dispatch is bound
/// (`crate::draw`, `State::bind`): the asks of the fed heap this thread
/// makes meanwhile are that stage's program's. Nothing without the check.
#[cfg(feature = "diagnostics")]
#[must_use]
pub(crate) struct Binding(Option<Option<Program>>);

#[cfg(feature = "diagnostics")]
impl Binding {
    /// The stage `stage` of the program whose hash is `hash` (as logged).
    pub(crate) fn stage(stage: &'static str, hash: &str) -> Binding {
        if !check_on() {
            return Binding(None);
        }
        let hash = hash.get(..16).and_then(|h| u64::from_str_radix(h, 16).ok()).unwrap_or(0);
        Binding(Some(PROGRAM.replace(Some(Program { stage, hash }))))
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Binding {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            PROGRAM.set(before);
        }
    }
}

/// With the check, while `Host::submit` prepares a submission on this
/// thread: the host queue its lists go to (`crate::queues`).
#[cfg(feature = "diagnostics")]
#[must_use]
pub(crate) struct Submitting(Option<usize>);

#[cfg(feature = "diagnostics")]
impl Submitting {
    pub(crate) fn to(queue: usize) -> Submitting {
        if !check_on() {
            return Submitting(None);
        }
        let (before, held) = SUBMITTING.get();
        SUBMITTING.set((queue, held));
        Submitting(Some(before))
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Submitting {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            SUBMITTING.set((before, SUBMITTING.get().1));
        }
    }
}

/// With the check, while a part a queue held behind a wait is submitted
/// (`crate::queue::release_held`): its lists are such a part.
#[cfg(feature = "diagnostics")]
#[must_use]
pub(crate) struct Released(Option<bool>);

#[cfg(feature = "diagnostics")]
impl Released {
    pub(crate) fn part() -> Released {
        if !check_on() {
            return Released(None);
        }
        let (queue, before) = SUBMITTING.get();
        SUBMITTING.set((queue, true));
        Released(Some(before))
    }
}

#[cfg(feature = "diagnostics")]
impl Drop for Released {
    fn drop(&mut self) {
        if let Some(before) = self.0.take() {
            SUBMITTING.set((SUBMITTING.get().0, before));
        }
    }
}

/// Who asked for a range: the bind's kind (`crate::askwhy`), and the
/// program whose bind it was.
#[cfg(feature = "diagnostics")]
type Asker = (&'static str, Option<Program>);

/// With the check: the ranges of the fed heap a list's binds read (each
/// ask of the fed heap's copy, `Shadow::refresh`), each once, compared with
/// the model at the list's submission ([`Reads::check`]). Left out: asks
/// that declare no size, asks of what the card writes (unordered views, a
/// copy's destination), asks spanning a whole copy, and asks of more than
/// [`reads::WIDEST`] bytes (a view of a pool, a frame heap or the heap
/// itself that its stage reads a part of by an index: most of it is other
/// lists' memory, some still being written), each counted. A range asked
/// for twice in a list is its first asker's.
#[cfg(feature = "diagnostics")]
#[derive(Default)]
pub(crate) struct Reads {
    /// The first address, the bytes, and who asked.
    ranges: Vec<(u64, u64, Asker)>,
    seen: std::collections::HashSet<(u64, u64)>,
    /// [`FLIPS`] when the first range was noted: the frame the list's
    /// binds were recorded in.
    recorded: u64,
}

/// The reads' counts since the last report: ranges compared and their
/// bytes; ranges that differed, their differing bytes, and of the ranges
/// those in the transient pool; asks left out for no size, for their kind;
/// ranges cut for the card's own memory; ranges that could not be read;
/// asks left out for their width.
#[cfg(feature = "diagnostics")]
static READS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
#[cfg(test)]
mod owed_tests {
    use super::{Event, Owed};

    fn held(owed: &Owed) -> Vec<(usize, usize)> {
        owed.0.iter().map(|(&a, &(b, _))| (a, b)).collect()
    }

    #[test]
    fn what_did_not_go_up_is_owed_once_whatever_the_order() {
        let mut owed = Owed(std::collections::BTreeMap::new());
        for (a, b) in [(100, 200), (400, 500), (150, 250), (100, 200), (0, 50)] {
            owed.add(a, b, Event::Material);
        }
        assert_eq!(held(&owed), [(0, 50), (100, 250), (400, 500)]);
        assert_eq!(owed.bytes(), 300);
        // One over all of them, and one that only touches.
        owed.add(40, 450, Event::Layer);
        assert_eq!(held(&owed), [(0, 500)]);
        owed.add(500, 600, Event::Layer);
        assert_eq!(held(&owed), [(0, 600)]);
    }

    #[test]
    fn very_many_are_held_as_one_and_none_is_left_out() {
        let mut owed = Owed(std::collections::BTreeMap::new());
        for i in 0..=Owed::MOST {
            owed.add(i * 100, i * 100 + 10, Event::Material);
        }
        assert_eq!(held(&owed), [(0, Owed::MOST * 100 + 10)]);
    }
}

#[cfg(feature = "diagnostics")]
mod reads {
    pub(super) const RANGES: usize = 0;
    pub(super) const BYTES: usize = 1;
    pub(super) const DIFFER: usize = 2;
    pub(super) const DIFFER_BYTES: usize = 3;
    pub(super) const DIFFER_TRANSIENT: usize = 4;
    pub(super) const NO_SIZE: usize = 5;
    pub(super) const KIND: usize = 6;
    pub(super) const OWN: usize = 7;
    pub(super) const UNREAD: usize = 8;
    pub(super) const WIDE: usize = 9;
    /// The bytes of the widest ask compared.
    pub(super) const WIDEST: u64 = 1 << 20;
    /// The differing ranges said in full between two reports, at most:
    /// this many for each part of the heap, none of them said before (the
    /// ranges of a run's start do not use up the world's).
    pub(super) const SAID_MOST: u32 = 8;
    /// And in a whole run, at most: each differing range is looked for
    /// among those said.
    pub(super) const SAID_IN_ALL: usize = 1024;
    /// The readers the report names, the most differing ranges first.
    pub(super) const READERS_SAID: usize = 16;
}

/// The list being submitted, for the check ([`Reads::check`]): its host
/// queue (`usize::MAX`: not known), whether it is a part a queue held and
/// released, its submission's number (`crate::host::started`), and
/// [`FLIPS`] when its binds were recorded.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct Sent {
    queue: usize,
    held: bool,
    number: u64,
    recorded: u64,
}

/// A reader of a differing range in the tally: who asked, the heap's part,
/// the host queue, whether the list was a released part, and whether it was
/// submitted after a flip that followed the recording of its binds.
#[cfg(feature = "diagnostics")]
type ReaderKey = (Asker, &'static str, usize, bool, bool);

/// The differing ranges and their differing bytes since the last report, by
/// reader.
#[cfg(feature = "diagnostics")]
static READS_BY: Mutex<Vec<(ReaderKey, (u64, u64))>> = Mutex::new(Vec::new());

/// The differing ranges said in full so far (their first address and
/// bytes), and how many of each part of the heap since the last report
/// ([`reads::SAID_MOST`]).
#[cfg(feature = "diagnostics")]
type Said = (Vec<(usize, usize)>, Vec<(&'static str, u32)>);
#[cfg(feature = "diagnostics")]
static READS_SAID: Mutex<Said> = Mutex::new((Vec::new(), Vec::new()));

/// Whether the differing range `[a, b)` in `part` is to be said in full:
/// not said before, and its part's count not full.
#[cfg(feature = "diagnostics")]
fn say(a: usize, b: usize, part: &'static str) -> bool {
    let mut said = READS_SAID.lock().unwrap_or_else(|e| e.into_inner());
    let (ranges, parts) = &mut *said;
    if ranges.len() >= reads::SAID_IN_ALL || ranges.contains(&(a, b - a)) {
        return false;
    }
    let at = match parts.iter().position(|(p, _)| *p == part) {
        Some(at) => at,
        None => {
            parts.push((part, 0));
            parts.len() - 1
        }
    };
    if parts[at].1 >= reads::SAID_MOST {
        return false;
    }
    parts[at].1 += 1;
    ranges.push((a, b - a));
    true
}

#[cfg(feature = "diagnostics")]
impl Reads {
    /// A bind asks for `len` bytes at title address `address` of the fed
    /// heap (cut to the heap's end), by `ask`, for the program this thread
    /// binds ([`Binding`]).
    pub(crate) fn note(&mut self, address: u64, len: u64, ask: crate::askwhy::Ask) {
        use crate::askwhy::Who;
        if matches!(ask.who(), Who::RootUav | Who::TableUav | Who::CopyDest | Who::HeapViews | Who::RtWhole) {
            READS[reads::KIND].fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(declared) = ask.declared() else {
            READS[reads::NO_SIZE].fetch_add(1, Ordering::Relaxed);
            return;
        };
        let len = len.min(declared);
        if len > reads::WIDEST {
            READS[reads::WIDE].fetch_add(1, Ordering::Relaxed);
            return;
        }
        if len != 0 && self.seen.insert((address, len)) {
            if self.ranges.is_empty() {
                self.recorded = FLIPS.load(Ordering::Relaxed);
            }
            self.ranges.push((address, len, (ask.who_words(), PROGRAM.get())));
        }
    }

    /// At the list's submission, before the copies queued are sent: each
    /// range's bytes in title memory against the model, the submission
    /// as this thread prepares it ([`Submitting`], [`Released`]).
    pub(crate) fn check(&mut self) {
        if !self.ranges.is_empty() {
            let (queue, held) = SUBMITTING.get();
            compare(&self.ranges, Sent { queue, held, number: crate::host::started(), recorded: self.recorded });
        }
        self.ranges.clear();
        self.seen.clear();
    }

    /// At the list's reset.
    pub(crate) fn reuse(&mut self) {
        use crate::host::Reuse;
        self.ranges.reuse();
        self.seen.reuse();
    }
}

/// Differing bytes less than this far apart are one run.
#[cfg(feature = "diagnostics")]
const RUN_GAP: usize = 16;
/// The runs of a differing range said and followed, at most: its first.
#[cfg(feature = "diagnostics")]
const RUNS: usize = 8;
/// The bytes of title memory kept from a run's start at the submission,
/// against which an announcement's are held ([`Stated::same`]).
#[cfg(feature = "diagnostics")]
const SAMPLE: usize = 16;
/// The flips after a submission over which its differing ranges are
/// followed: as many as a frame heap has buffers at most, so a range of a
/// frame heap is not followed into its buffer's next frame.
#[cfg(feature = "diagnostics")]
const FOLLOW_FLIPS: u64 = 3;
/// The differing ranges followed at once, at most; more are counted.
#[cfg(feature = "diagnostics")]
const FOLLOW_MOST: usize = 4096;

/// An announcement ([`written`]) that covered the first byte of a run of
/// differing bytes after the list's submission.
#[cfg(feature = "diagnostics")]
#[derive(Clone, Copy)]
struct Stated {
    event: Event,
    /// Whether the list's flight had landed (`crate::host::finished`).
    landed: bool,
    /// Flips between the submission and the announcement.
    flips: u64,
    /// Whether the announcement carried, from the run's start, the bytes
    /// title memory held at the submission: the bytes the list was sent
    /// beside are the ones the title stated final then.
    same: bool,
}

/// A run of differing bytes of a followed range: title memory `[from, to)`,
/// the first [`SAMPLE`] bytes from `from` at the submission (`n` of them),
/// and the first announcement that covered `from`.
#[cfg(feature = "diagnostics")]
struct Run {
    from: usize,
    to: usize,
    now: [u8; SAMPLE],
    n: u8,
    /// Whether the first byte is of a free record that differs by its link
    /// alone ([`poolcheck`]).
    link: bool,
    stated: Option<Stated>,
}

/// A differing range of a list's reads, followed from the list's
/// submission until each of its runs is stated or [`FOLLOW_FLIPS`] flips
/// have passed.
#[cfg(feature = "diagnostics")]
struct Followed {
    /// Its number in the lines.
    id: u64,
    /// Whether the range was said in full: its outcome is said too.
    said: bool,
    /// Title memory `[at, at + len)`, in the heap's part `part`.
    at: usize,
    len: usize,
    part: &'static str,
    asker: Asker,
    sent: Sent,
    /// [`FLIPS`] at the submission.
    flip: u64,
    runs: Vec<Run>,
    /// The range's runs beyond those followed.
    more: u32,
}

#[cfg(feature = "diagnostics")]
impl Followed {
    /// The line said when a range said in full is settled.
    fn line(&self) -> String {
        let stated = self.runs.iter().filter(|r| r.stated.is_some()).count();
        let runs: Vec<String> = self
            .runs
            .iter()
            .map(|r| {
                let place = format!("+{:#x} ({} bytes)", r.from - self.at, r.to - r.from);
                match r.stated {
                    None if r.link => format!("{place}: not stated, a free record's link alone"),
                    None => format!("{place}: not stated"),
                    Some(s) => format!(
                        "{place}: {} {} {} flips after the submission, {} bytes",
                        s.event.words(),
                        if s.landed { "after its flight landed," } else { "before its flight landed," },
                        s.flips,
                        if s.same { "the same" } else { "other" },
                    ),
                }
            })
            .collect();
        format!(
            "the fed graphics heap's range {} ({:#x} bytes at {:#x} in {}, read by a {} of {}, submission {}) followed to the \
             title's statements: {stated} of its first {} runs of differing bytes (of {}) stated by the flip {FOLLOW_FLIPS} \
             after the submission: {}",
            self.id,
            self.len,
            self.at,
            self.part,
            self.asker.0,
            program_words(self.asker.1),
            self.sent.number,
            self.runs.len(),
            self.runs.len() + self.more as usize,
            runs.join(", "),
        )
    }
}

/// The outcome of a settled range, by its first run: stated before the
/// list's flight landed (the same bytes, other bytes), after it landed and
/// before the next flip (same, other), by flip [`FOLLOW_FLIPS`] (same,
/// other), or not by then: as another difference, or as a free record's
/// link alone.
#[cfg(feature = "diagnostics")]
const OUTCOMES: usize = 8;

#[cfg(feature = "diagnostics")]
fn outcome(stated: Option<Stated>, link: bool) -> usize {
    match stated {
        Some(s) if !s.landed => usize::from(!s.same),
        Some(s) if s.flips == 0 => 2 + usize::from(!s.same),
        Some(s) => 4 + usize::from(!s.same),
        None => 6 + usize::from(link),
    }
}

/// The ranges settled since the last report, by the heap's part, whether
/// the list was submitted after a flip that followed its recording, and
/// whether it was a released part ([`outcome`]); and the differing ranges
/// not followed ([`FOLLOW_MOST`]).
#[cfg(feature = "diagnostics")]
type OutcomeKey = (&'static str, bool, bool);
#[cfg(feature = "diagnostics")]
static SETTLED: Mutex<Vec<(OutcomeKey, [u64; OUTCOMES])>> = Mutex::new(Vec::new());
#[cfg(feature = "diagnostics")]
static UNFOLLOWED: AtomicU64 = AtomicU64::new(0);

/// The differing ranges being followed, under the feed's lock: a range is
/// added at its list's submission ([`compare`]), every announcement queued
/// marks the runs whose first byte it covers ([`Follow::stated`]), and at
/// each flip the ranges whose runs are all stated, or whose
/// [`FOLLOW_FLIPS`] flips have passed, are settled ([`Follow::flipped`]).
#[cfg(feature = "diagnostics")]
struct Follow {
    ranges: Vec<Followed>,
    /// Each followed run's first byte, its range's place in `ranges` and
    /// its place in that range's runs; sorted by the first byte when
    /// `sorted`.
    index: Vec<(usize, u32, u8)>,
    sorted: bool,
    next: u64,
}

#[cfg(feature = "diagnostics")]
impl Follow {
    const fn new() -> Follow {
        Follow { ranges: Vec::new(), index: Vec::new(), sorted: true, next: 0 }
    }

    /// A differing range `[at, at + now.len())` of a list's reads at its
    /// submission: `runs` its first runs of differing bytes (offsets from
    /// `at`), `more` the others, `now` title memory over it. Its number,
    /// unless [`FOLLOW_MOST`] are followed already.
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        at: usize,
        now: &[u8],
        part: &'static str,
        asker: Asker,
        sent: Sent,
        runs: &[(usize, usize, bool)],
        more: u32,
        said: bool,
    ) -> Option<u64> {
        if self.ranges.len() >= FOLLOW_MOST {
            UNFOLLOWED.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let id = self.next;
        self.next += 1;
        let place = self.ranges.len() as u32;
        let index = &mut self.index;
        let runs = runs
            .iter()
            .enumerate()
            .map(|(k, &(from, to, link))| {
                let n = SAMPLE.min(now.len() - from);
                let mut sample = [0; SAMPLE];
                sample[..n].copy_from_slice(&now[from..from + n]);
                index.push((at + from, place, k as u8));
                Run { from: at + from, to: at + to, now: sample, n: n as u8, link, stated: None }
            })
            .collect();
        self.sorted = false;
        self.ranges.push(Followed {
            id,
            said,
            at,
            len: now.len(),
            part,
            asker,
            sent,
            flip: FLIPS.load(Ordering::Relaxed),
            runs,
            more,
        });
        Some(id)
    }

    /// An announcement `event` of `[from, to)` was queued, its bytes now in
    /// `model` (the heap's from `start`): each followed run whose first
    /// byte it covers and that nothing stated yet is stated by it.
    fn stated(&mut self, from: usize, to: usize, event: Event, model: &[u8], start: usize) {
        if self.index.is_empty() {
            return;
        }
        if !self.sorted {
            self.index.sort_unstable_by_key(|r| r.0);
            self.sorted = true;
        }
        let Follow { ranges, index, .. } = self;
        let (flips, finished) = (FLIPS.load(Ordering::Relaxed), crate::host::finished());
        let first = index.partition_point(|r| r.0 < from);
        for &(at, place, k) in index[first..].iter().take_while(|r| r.0 < to) {
            let range = &mut ranges[place as usize];
            let run = &mut range.runs[usize::from(k)];
            if run.stated.is_some() {
                continue;
            }
            let n = usize::from(run.n).min(to - at);
            run.stated = Some(Stated {
                event,
                landed: finished >= range.sent.number,
                flips: flips.saturating_sub(range.flip),
                same: model[at - start..at - start + n] == run.now[..n],
            });
        }
    }

    /// Flip `now` ([`FLIPS`]): the ranges whose runs are all stated, or
    /// whose [`FOLLOW_FLIPS`] flips have passed, are settled and counted;
    /// the lines of those said in full come back.
    fn flipped(&mut self, now: u64) -> Vec<String> {
        let mut lines = Vec::new();
        let before = self.ranges.len();
        let mut settled = SETTLED.lock().unwrap_or_else(|e| e.into_inner());
        self.ranges.retain(|r| {
            if now < r.flip + FOLLOW_FLIPS && r.runs.iter().any(|run| run.stated.is_none()) {
                return true;
            }
            let key = (r.part, r.flip > r.sent.recorded, r.sent.held);
            let at = match settled.iter().position(|(k, _)| *k == key) {
                Some(at) => at,
                None => {
                    settled.push((key, [0; OUTCOMES]));
                    settled.len() - 1
                }
            };
            settled[at].1[outcome(r.runs.first().and_then(|run| run.stated), r.runs.first().is_some_and(|run| run.link))] += 1;
            if r.said {
                lines.push(r.line());
            }
            false
        });
        if self.ranges.len() != before {
            self.index.clear();
            for (place, r) in self.ranges.iter().enumerate() {
                for (k, run) in r.runs.iter().enumerate() {
                    self.index.push((run.from, place as u32, k as u8));
                }
            }
            self.sorted = false;
        }
        lines
    }
}

/// The ranges a list being submitted reads in the fed heap (the first
/// address, the bytes, who asked), outside the card's own: title memory now
/// against the model, under the feed's lock (every announcement so far is
/// in the model, and its copy goes ahead of the submission). A range that
/// differs is counted by its reader ([`ReaderKey`]), followed ([`Follow`]),
/// and the first [`reads::SAID_MOST`] apart ones of each part since the
/// last report are said with
/// the list's submission, the runs of differing bytes, and sixteen bytes of
/// both from the first that differs.
#[cfg(feature = "diagnostics")]
fn compare(ranges: &[(u64, u64, Asker)], sent: Sent) {
    let add = |at: usize, n: u64| {
        READS[at].fetch_add(n, Ordering::Relaxed);
    };
    let mut feed = feed();
    let Feed { heap, model, follow, cards_own, regions, left_out, records, .. } = &mut *feed;
    let (Some(heap), Some(model)) = (heap.as_ref(), model.as_ref()) else { return };
    let transient = (TRANSIENT[0].load(Ordering::Relaxed) as usize, TRANSIENT[1].load(Ordering::Relaxed) as usize);
    let late = FLIPS.load(Ordering::Relaxed).saturating_sub(sent.recorded);
    let mut now: Vec<u8> = Vec::new();
    let mut found: Vec<poolcheck::Differs> = Vec::new();
    for &(address, len, asker) in ranges {
        let (from, to) = ((address as usize).max(heap.start), (address.saturating_add(len) as usize).min(heap.end));
        if from >= to {
            continue;
        }
        let pieces = outside(from, to, cards_own.as_slice());
        if pieces.iter().map(|&(a, b)| b - a).sum::<usize>() < to - from {
            add(reads::OWN, 1);
        }
        for (a, b) in pieces {
            now.resize(b - a, 0);
            if !crate::safecopy::copy_known(a as *const u8, now.as_mut_ptr(), b - a) && !crate::host::read_title(a as *const u8, &mut now) {
                add(reads::UNREAD, 1);
                continue;
            }
            add(reads::RANGES, 1);
            add(reads::BYTES, (b - a) as u64);
            let went = &model[a - heap.start..b - heap.start];
            if now.as_slice() == went {
                continue;
            }
            // The differing bytes, and their runs (offsets from `a`): the
            // first [`RUNS`] kept, the others counted.
            let mut runs: Vec<(usize, usize)> = Vec::new();
            found.clear();
            let (mut differing, mut more, mut end, mut kept) = (0u64, 0u32, None::<usize>, false);
            for (i, _) in now.iter().zip(went).enumerate().filter(|(_, (x, y))| x != y) {
                if still_free(left_out, a + i) {
                    IN_FREE[1].fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                differing += 1;
                records.differs(a + i, &mut found);
                if end.is_some_and(|e| i < e + RUN_GAP) {
                    if kept && let Some(run) = runs.last_mut() {
                        run.1 = i + 1;
                    }
                } else {
                    kept = runs.len() < RUNS;
                    if kept {
                        runs.push((i, i + 1));
                    } else {
                        more += 1;
                    }
                }
                end = Some(i + 1);
            }
            if differing == 0 {
                continue;
            }
            poolcheck::Records::tell(&mut found, a, &now);
            records.submitted(&found, a, &now, went, asker, sent, late, crate::frame::current(), FLIPS.load(Ordering::Relaxed));
            let runs: Vec<(usize, usize, bool)> =
                runs.iter().map(|&(from, to)| (from, to, poolcheck::Records::by_link(&found, a + from))).collect();
            let first = runs.first().map_or(0, |r| r.0);
            let in_transient = (transient.0..transient.1).contains(&a);
            let part = if in_transient {
                "the transient pool"
            } else {
                regions.iter().find(|r| (r.from..r.to).contains(&a)).map_or("elsewhere in the heap", |r| r.name)
            };
            add(reads::DIFFER, 1);
            add(reads::DIFFER_BYTES, differing);
            add(reads::DIFFER_TRANSIENT, u64::from(in_transient));
            {
                let key = (asker, part, sent.queue, sent.held, late > 0);
                let mut by = READS_BY.lock().unwrap_or_else(|e| e.into_inner());
                match by.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, n)) => {
                        n.0 += 1;
                        n.1 += differing;
                    }
                    None => by.push((key, (1, differing))),
                }
            }
            let said = say(a, b, part);
            let id = follow.add(a, &now, part, asker, sent, &runs, more, said);
            if said {
                let hex = |bytes: &[u8]| bytes[first..bytes.len().min(first + 16)].iter().map(|b| format!("{b:02x}")).collect::<String>();
                let places: Vec<String> = runs.iter().map(|&(x, y, _)| format!("+{x:#x} ({} bytes)", y - x)).collect();
                tracing::warn!(
                    "the fed graphics heap at a list's submission (frame {}, submission {} to the {} queue{}, {late} flips after \
                     its binds were recorded): the {:#x} bytes at {a:#x} in {part} that a {} of {} reads differ from what \
                     went up in {differing} bytes, in {} runs (bytes under {RUN_GAP} apart are one run), the first {}; at \
                     +{first:#x}: went up {}, there now {}; the ask was {len:#x} bytes at {address:#x}; {}",
                    crate::frame::current(),
                    sent.number,
                    queue_words(sent.queue),
                    if sent.held { ", a part held behind a wait and released" } else { "" },
                    b - a,
                    asker.0,
                    program_words(asker.1),
                    runs.len() + more as usize,
                    places.join(", "),
                    hex(went),
                    hex(&now),
                    match id {
                        Some(id) => format!("followed as range {id}"),
                        None => format!("not followed ({FOLLOW_MOST} are)"),
                    },
                );
            }
        }
    }
}

/// A host queue's name for the check's lines.
#[cfg(feature = "diagnostics")]
fn queue_words(queue: usize) -> &'static str {
    if queue == usize::MAX { "unknown" } else { crate::queues::name(queue) }
}

/// The diagnostics report's lines of the check ([`CHECKED`], [`READS`],
/// [`SETTLED`]), per frame.
#[cfg(feature = "diagnostics")]
pub(crate) fn report(frames: f64) {
    if !check_on() {
        return;
    }
    let [flips, bytes, pages, own] = CHECKED.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    tracing::debug!(
        "the fed graphics heap's check per frame: {flips:.2} flips checked, {bytes:.0} bytes of title memory differing \
         from what went up, in {pages:.1} pages of 4 KiB, {own:.0} of the bytes in the card's own ranges"
    );
    let free = IN_FREE.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    tracing::debug!(
        "the fed graphics heap's check per frame: differing bytes in free records left out (LARP_FED_POOL_NARROW), in no \
         other count: {:.0} at the flips, {:.0} in what lists' binds span",
        free[0],
        free[1]
    );
    let c = feed().records.report();
    tracing::debug!(
        "the fed graphics heap's check: records of the title's pools that differ at lists' submissions, since the last line: by \
         a free record's link alone {} (once a bind, no fault); others {}, each once: covered by a later send {}, never \
         covered and free {FOLLOW_FLIPS} flips later {}, never covered and in use {}; not followed {}",
        c.link,
        c.others,
        c.covered,
        c.freed,
        c.in_use,
        c.unfollowed,
    );
    let r = READS.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    let mut by = std::mem::take(&mut *READS_BY.lock().unwrap_or_else(|e| e.into_inner()));
    by.sort_unstable_by_key(|&(_, (ranges, _))| std::cmp::Reverse(ranges));
    let (named, rest) = by.split_at(by.len().min(reads::READERS_SAID));
    let mut readers: Vec<String> = named
        .iter()
        .map(|&(((who, program), part, queue, held, late), (ranges, bytes))| {
            format!(
                "a {who} of {} in {part}, {} queue{}{}: {ranges} ({bytes} bytes)",
                program_words(program),
                queue_words(queue),
                if held { ", released parts" } else { "" },
                if late { ", submitted after a flip since their recording" } else { "" },
            )
        })
        .collect();
    if !rest.is_empty() {
        readers.push(format!(
            "{} other readers: {} ({} bytes)",
            rest.len(),
            rest.iter().map(|(_, (n, _))| n).sum::<u64>(),
            rest.iter().map(|(_, (_, b))| b).sum::<u64>()
        ));
    }
    tracing::debug!(
        "the fed graphics heap's reads at lists' submissions per frame: {:.1} ranges ({:.2} MB) of binds compared with \
         what went up, {:.2} differing ({:.1} bytes), {:.2} of them in the transient pool; not compared: {:.1} asks with \
         no size, {:.1} of what the card writes or of a whole copy, {:.1} wider than {} bytes, {:.2} ranges cut for the \
         card's own memory, {:.2} not readable; differing since the last line, by reader (ranges, not per frame): [{}]; \
         said in full since the start {} (at most {} apart ones of each part between two lines)",
        r[reads::RANGES],
        r[reads::BYTES] / 1e6,
        r[reads::DIFFER],
        r[reads::DIFFER_BYTES],
        r[reads::DIFFER_TRANSIENT],
        r[reads::NO_SIZE],
        r[reads::KIND],
        r[reads::WIDE],
        reads::WIDEST,
        r[reads::OWN],
        r[reads::UNREAD],
        readers.join(", "),
        READS_SAID.lock().unwrap_or_else(|e| e.into_inner()).0.len(),
        reads::SAID_MOST,
    );
    READS_SAID.lock().unwrap_or_else(|e| e.into_inner()).1.clear();
    let settled = std::mem::take(&mut *SETTLED.lock().unwrap_or_else(|e| e.into_inner()));
    let settled: Vec<String> = settled
        .iter()
        .map(|&((part, late, held), n)| {
            format!(
                "{part}, lists submitted {}{}: before their flights landed {}/{}, after and before the next flip {}/{}, by \
                 flip {FOLLOW_FLIPS} {}/{}, not stated {} and by a free record's link alone {}",
                if late { "after a flip since their recording" } else { "in the frame they were recorded in" },
                if held { ", released parts" } else { "" },
                n[0],
                n[1],
                n[2],
                n[3],
                n[4],
                n[5],
                n[6],
                n[7],
            )
        })
        .collect();
    tracing::debug!(
        "the fed graphics heap's differing ranges settled since the last line (ranges, not per frame), by the first \
         announcement after the submission that covered the first byte of their first run of differing bytes, the \
         same/other bytes as title memory held there at the submission: [{}]; {} differing ranges not followed",
        settled.join("; "),
        UNFOLLOWED.swap(0, Ordering::Relaxed),
    );
}

/// For the frame line, when the heap is fed: per frame, the copies queued
/// and their megabytes by [`Event`], the ranges refused and dropped, and
/// the microseconds announcements held the feed's lock. (What the copy
/// queue was sent, and the submissions put behind it: `crate::host`
/// `copy_line`.)
pub(crate) fn line(frames: f64) {
    let c: [u64; 2 * EVENTS + 6] = std::array::from_fn(|i| COUNTS[i].swap(0, Ordering::Relaxed));
    let waits = ranges::waits();
    let takes = TAKES.each_ref().map(|t| t.swap(0, Ordering::Relaxed));
    let together = TOGETHER.each_ref().map(|t| t.swap(0, Ordering::Relaxed) as f64 / frames);
    if together[0] > 0.0 {
        tracing::info!(
            "the fed graphics heap per frame: draw records announced at their job's end (LARP_FEED_JOB_END): {:.1} jobs, {:.0} \
             announcements made {:.0} pieces",
            together[0],
            together[1],
            together[2]
        );
    }
    if !made() {
        return;
    }
    let n = |v: u64| v as f64 / frames;
    if let Some(ranged) = RANGED.get() {
        // (With the switch and without it, to be compared: `LARP_FEED_JOB_END`.)
        static TAKEN: AtomicU64 = AtomicU64::new(0);
        let taken = ranged.taken();
        tracing::info!(
            "the fed graphics heap per frame: locks of {} KB taken {:.0}, waited for {:.1} ({:.0} microseconds, the longest {:.0})",
            ranges::BYTES >> 10,
            n(taken - TAKEN.swap(taken, Ordering::Relaxed).min(taken)),
            n(waits[0]),
            n(waits[1]) / 1e3,
            waits[2] as f64 / 1e3
        );
    }
    if RANGED.get().is_some_and(ranges::Ranged::copied) {
        tracing::info!(
            "the fed graphics heap by copies with a lock for each {} KB (LARP_FEED_RANGES_COPIED), per frame: {:.1} announcements, \
             {:.2} MB; waits for a range's lock {:.1} ({:.0} microseconds, the longest {:.0}); sends that took the queue {:.1}, {:.2} of \
             them while {:.2} pieces were being copied",
            ranges::BYTES >> 10,
            n((0..EVENTS).map(|e| c[2 * e]).sum()),
            n((0..EVENTS).map(|e| c[2 * e + 1]).sum()) / 1e6,
            n(waits[0]),
            n(waits[1]) / 1e3,
            waits[2] as f64 / 1e3,
            n(takes[0]),
            n(takes[1]),
            n(takes[2]),
        );
    }
    let mb = |v: u64| v as f64 / 1e6 / frames;
    let e = |event: Event| (n(c[2 * event as usize]), mb(c[2 * event as usize + 1]));
    let [w, f, r, k, t, m, p, i, l] = [
        Event::WriteBack,
        Event::Flip,
        Event::TransientRelease,
        Event::TransientKick,
        Event::TransientRetired,
        Event::Material,
        Event::RecordPool,
        Event::InstanceLists,
        Event::Layer,
    ]
    .map(e);
    let text = format!(
        "the fed graphics heap per frame: copies queued (MB) at cache write-backs {:.1} ({:.2}), the frame heaps' flip \
         {:.1} ({:.2}), transient releases {:.1} ({:.2}), transient kicks {:.1} ({:.2}), retired transient pages still held at an \
         enqueue {:.1} ({:.2}), the material constants {:.1} \
         ({:.2}), the record pool {:.1} ({:.2}), views' instance lists {:.1} ({:.2}), writes of ours {:.1} ({:.2}); ranges refused in the card's own \
         memory {:.2} ({:.3} MB), dropped before \
         the card buffer was made {:.2} ({:.3} MB); the feed's lock held by announcements {:.0} microseconds; waits for a \
         range's lock {:.1} ({:.0} microseconds, the longest {:.0}); reads of title memory that faulted {:.2}",
        w.0,
        w.1,
        f.0,
        f.1,
        r.0,
        r.1,
        k.0,
        k.1,
        t.0,
        t.1,
        m.0,
        m.1,
        p.0,
        p.1,
        i.0,
        i.1,
        l.0,
        l.1,
        n(c[REFUSED]),
        mb(c[REFUSED + 1]),
        n(c[DROPPED]),
        mb(c[DROPPED + 1]),
        n(c[HELD_US]),
        n(waits[0]),
        n(waits[1]) / 1e3,
        waits[2] as f64 / 1e3,
        n(c[FAULTED]),
    );
    if crate::safecopy::sizes::on() {
        tracing::info!("{text}");
        let names = ["write-backs", "flips", "transient releases", "transient kicks", "retired transient", "materials", "record pool", "instance lists", "layer"];
        let repeats: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, name)| format!("{name} {:.1} ({:.2} MB)", n(REPEATED[2 * i].swap(0, Ordering::Relaxed)), mb(REPEATED[2 * i + 1].swap(0, Ordering::Relaxed))))
            .collect();
        tracing::info!("announced again in the same frame (large announcements, last {REPEAT_RANGES} kept): {}", repeats.join(", "));
    } else {
        tracing::debug!("{text}");
    }
    lie_line(frames);
}

/// How the copies of the sends since the last line lie in the card buffer
/// ([`lie`]): sends, their copies; of the copies, sorted by where they go
/// in their send and each held against the furthest byte those before it
/// reach, those that begin before it, at it (and of these, those whose
/// upload piece also begins where that copy's ends), within [`LIE_NEAR`]
/// bytes behind it and those bytes, within [`LIE_CLOSE`] and those bytes,
/// and further.
static LIE: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
const LIE_NEAR: u64 = 64;
const LIE_CLOSE: u64 = 4096;

/// Counts how the copies of one send lie in the card buffer ([`LIE`]), for
/// what fewer and larger copies could be: copies that touch are one copy
/// if their upload pieces touch as well; copies with a gap between are one
/// only by a copy that writes the gap too.
fn lie(queued: &[Queued]) {
    let mut order: Vec<&Queued> = queued.iter().collect();
    order.sort_unstable_by_key(|q| q.at);
    let mut counts = [0u64; 10];
    (counts[0], counts[1]) = (1, order.len() as u64);
    // The copy before that reaches furthest.
    let mut reach: Option<&Queued> = None;
    for q in order {
        if let Some(r) = reach {
            let end = r.at + r.len;
            match q.at.checked_sub(end) {
                None => counts[2] += 1,
                Some(0) => {
                    counts[3] += 1;
                    counts[4] += u64::from(q.buffer == r.buffer && q.offset == r.offset + r.len);
                }
                Some(gap) if gap <= LIE_NEAR => (counts[5], counts[6]) = (counts[5] + 1, counts[6] + gap),
                Some(gap) if gap <= LIE_CLOSE => (counts[7], counts[8]) = (counts[7] + 1, counts[8] + gap),
                Some(_) => counts[9] += 1,
            }
            if q.at + q.len <= end {
                continue;
            }
        }
        reach = Some(q);
    }
    for (sum, n) in LIE.iter().zip(counts) {
        sum.fetch_add(n, Ordering::Relaxed);
    }
}

/// Behind [`line`], where sends were counted ([`lie`]).
fn lie_line(frames: f64) {
    let c = LIE.each_ref().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames);
    if c[0] == 0.0 {
        return;
    }
    tracing::info!(
        "the fed graphics heap's copies by where they lie (LARP_CARD_TIMES), per frame: {:.1} sends of {:.1} copies; sorted by where they go in their send, each against the furthest byte those before it reach: {:.1} begin          before it, {:.1} at it ({:.1} of them with their upload pieces touching too), {:.1} within {LIE_NEAR} bytes          behind it ({:.0} bytes between), {:.1} within {LIE_CLOSE} ({:.1} KB between), {:.1} further; the first of          each send and those further make {:.1} blocks",
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
        c[6],
        c[7],
        c[8] / 1e3,
        c[9],
        c[0] + c[9],
    );
}

/// With [`RANGED`] and copies, since the last line: the sends that took the
/// queue, those that did while pieces were being copied (under the one lock
/// they waited for them), and those pieces.
static TAKES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether copies wait for a submission ([`send`]).
pub(crate) fn queued() -> bool {
    QUEUED.load(Ordering::Acquire)
}

/// Drains queued fed-heap copies for submission `number` so `Host::submit`
/// can batch them with disjoint `small_send` copies in one `copy_send` call.
pub(crate) fn take_for_send(number: u64) -> Option<(Vec<Queued>, ID3D12Resource)> {
    let (queued, buffer, idle) = {
        let mut feed = feed();
        let (queued, idle) = feed.take_queued(number);
        let buffer = feed.heap.as_ref().map(|heap| heap.shadow.buffer.clone());
        (queued, buffer, idle)
    };
    crate::staging::let_go(idle);
    let buffer = buffer?;
    if queued.is_empty() {
        return None;
    }
    if crate::cardzones::times() {
        lie(&queued);
    }
    Some((queued, buffer))
}

/// Ahead of host submission `number`'s lists: every copy queued so far goes
/// to the copy queue (`Host::copy_send`), in the order queued, the staging
/// pieces taken by `number`. The submission's queue goes behind them where
/// its lists are sent (`Host::behind_copies`).
pub(crate) fn send(host: &crate::host::Host, number: u64) {
    let (queued, buffer, idle) = {
        let mut feed = feed();
        let (queued, idle) = feed.take_queued(number);
        let buffer = feed.heap.as_ref().map(|heap| heap.shadow.buffer.clone());
        (queued, buffer, idle)
    };
    crate::staging::let_go(idle);
    let Some(buffer) = buffer else { return };
    if queued.is_empty() {
        return;
    }
    if crate::cardzones::times() {
        lie(&queued);
    }
    let copies: Vec<CopyUp> = queued
        .iter()
        .map(|q| CopyUp {
            class: CopyClass::Heap,
            to: buffer.clone(),
            from: q.buffer.clone(),
            offset: q.offset,
            at: q.at,
            len: q.len,
        })
        .collect();
    host.copy_send(number, &copies);
    // A buffer of its own is kept until this submission has finished (its
    // queue ran behind the copy); an arena's piece by its arena.
    for q in queued {
        if q.arena.is_none() {
            crate::host::retire(q.buffer);
        }
    }
}

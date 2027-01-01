//! Which memory the alias pool really lies in on a nearly full card.
//!
//! The heap the title's targets lie in ([`crate::poolheap`]) is made again at
//! the title's frame reset, right after the old one went. Where it is larger
//! than what went and the card is full, it finds no room and is placed in the
//! PC's memory: the system moves nothing else out for it. The use does not say
//! so ([`crate::demoted`] asks what was moved, for the log): it counts it as
//! the card's, and is even under the budget. Every pass
//! over the targets then goes through the bus (12 to 16 GB/s inside such a
//! heap against 400 on an RDNA 4 card; 280 ms a frame against 42 in play on
//! an RDNA 1 card of 8 GB), and it stays so until something else gives up as
//! much memory: at `D3D12_RESIDENCY_PRIORITY_HIGH` a pool made so was there
//! still after 8 s of use. Waiting before it is made changes nothing, nor
//! does evicting it and having it back.
//!
//! A card with room is no safe case: a pool of 857 MB went to the PC's memory
//! on that card with 1.5 GB of its budget free. So every heap of the pool is
//! ranked and asked about, and:
//! - **room first** ([`make_room`]): once the reset's old copies went, the
//!   streamed textures' heaps are evicted. The new pool, and the targets the
//!   title makes beside it, are made with that room. The first submission
//!   after brings the heaps back ([`entering`]);
//! - **ranked before it is placed** ([`make`]): the heap is made not
//!   resident, given the highest priority, then made resident. A pool of that
//!   priority the system also brings back by itself, in 3 to 5 s;
//! - **asked, not assumed** ([`Probe`]): the card copies some MB out of the
//!   new heap and times it against a buffer of its own memory and one of the
//!   PC's. On a full card a heap in the PC's memory is kept and said: made again, with the
//!   streamed textures evicted, it lay there again in each of 37 cases on an
//!   RX 5700 XT, for a pause of 0.4 to 1.3 s ([`makes_most`]). With room on the card for two of
//!   them another is made while the bad one is still held ([`mend`]), for up to 5 s at the first
//!   pool of a start, behind the loading picture: some starts on that card had their
//!   first pool there with 5 GB free, and ran at 4 fps to their end. An earlier
//!   placement's heap is taken again only if it is not there ([`keeps`]). Where the two known ones are read alike,
//!   or the PC's far below what it was read at before ([`Bus`]), the check is blind: it
//!   says so, and nothing is made again or moved on its word;
//! - **looked at after** ([`Watch`]): once a second for a minute, by the
//!   frames' times against those before the reset, on a card nearly full.
//!   Twice bad in a row, the queues are waited for, the streamed textures are
//!   evicted again and the pool alone is used until the system has moved it
//!   back ([`draw_in`]: 0.3 to 2 s, and not every time: the reason to look
//!   before anything lies in the heap). A line says how it stands.
//!
//! **Nothing is asked of the card while the pool is in use.** The copies read
//! the heap through a buffer over all of it, and of resources that share
//! memory "only a single overlapping resource can be used at a time"
//! (`CreatePlacedResource`). So the heap is read before anything lies in it,
//! and by [`draw_in`] with every queue run dry and none sent to.
//! (1.0.12 and 1.0.13 read it once a second in play too.)
//!
//! A heap the system moves to the PC's memory in play while the card has room is so
//! not moved back: slow frames then are only said ([`Act::Doubt`]).
//! It is at the title's next frame reset, with nothing in it: [`keeps`]
//! refuses it, and a new one is made ([`make`]). One that was seen there as it was made is:
//! frames of over 100 ms are enough then, full card or not, whatever they were before.
//!
//! **No list reads what is evicted.** Every submission of the layer's passes
//! [`entering`], which holds [`GATE`] shared while the lists are handed over
//! and first brings back what is away. Evicting takes the gate alone, then
//! waits until the layer's queues have run all they were given ([`drain`]);
//! if that takes too long nothing is evicted. A heap the system refuses to
//! bring back keeps the gate shut ([`resident`]): it is asked for again for up
//! to a minute, which the log says every 5 s, and then the run ends with the
//! reason; a list that named it would lose the card.
//!
//! Evicting for a new pool is after clancy's alias pool, which evicts the
//! heaps it lets go of; a priority given before the memory is made resident
//! after fatality. `LARP_POOL_SEAT=0`: none of this.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

use crate::host::Host;

const MB: u64 = 1 << 20;

pub(crate) fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_POOL_SEAT", "the alias pool kept in the card's memory over a frame reset")
}

/// Whether the check's objects ([`Probe`], 36 MB of the card's) stay for the run (`LARP_POOL_CHECK_KEEP`, on
/// unless `0`). They went at the first frame after the last look, a minute after each frame reset, with
/// their last list run by its fence: four players' runs on an RX 5700 XT lost the card within a second
/// of just that, three of them with a page fault inside a buffer that had gone, at nearly the
/// same address each time.
fn kept() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_POOL_CHECK_KEEP"))
}

fn on(host: &Host) -> bool {
    asked() && !host.caps.uma
}

/// Held shared while lists are handed to a queue, alone while heaps go away
/// or come back.
static GATE: RwLock<()> = RwLock::new(());
/// The heaps evicted now, and whether there are any.
static AWAY: Mutex<Vec<ID3D12Heap>> = Mutex::new(Vec::new());
static ANY_AWAY: AtomicBool = AtomicBool::new(false);

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// To be held while lists are handed to a queue: what is away is resident
/// again when this returns, and nothing goes away while it is held.
pub(crate) fn entering() -> RwLockReadGuard<'static, ()> {
    loop {
        let gate = GATE.read().unwrap_or_else(|e| e.into_inner());
        if !ANY_AWAY.load(Ordering::Acquire) {
            return gate;
        }
        drop(gate);
        bring_back();
    }
}

fn pages(heaps: &[ID3D12Heap]) -> Vec<Option<ID3D12Pageable>> {
    heaps.iter().map(|h| h.cast().ok()).collect()
}

fn bytes(heaps: &[ID3D12Heap]) -> u64 {
    // SAFETY: plain queries on live heaps.
    heaps.iter().map(|h| unsafe { h.GetDesc() }.SizeInBytes).sum()
}

/// How long evicted heaps are asked back for before the run ends: a minute with no frame is a hang
/// to who plays, and nothing can be drawn without them.
const NEVER: Duration = Duration::from_secs(60);
/// How often it is said that they are asked for still.
const SAY: Duration = Duration::from_secs(5);

/// Makes `heaps` resident with `make`, asked again and again, `between` two rounds with those that
/// are not and why (it frees memory and rests). What was had is not asked for again: where all do not
/// fit at once, each is taken as there is room for it. `Err`: the ones that are away still, after
/// [`NEVER`] or with the card `lost`.
fn bring<H>(
    mut heaps: Vec<H>,
    mut make: impl FnMut(&[H]) -> windows::core::Result<()>,
    lost: impl Fn() -> bool,
    now: impl Fn() -> Duration,
    mut between: impl FnMut(&[H], &windows::core::Error),
) -> Result<(), (Vec<H>, windows::core::Error)> {
    loop {
        if heaps.is_empty() || make(&heaps).is_ok() {
            return Ok(());
        }
        let mut why = None;
        heaps.retain(|h| make(std::slice::from_ref(h)).map_err(|e| why = Some(e)).is_err());
        let Some(why) = why else { return Ok(()) };
        if lost() || now() >= NEVER {
            return Err((heaps, why));
        }
        between(&heaps, &why);
    }
}

/// [`bring`] on the card. A list that names a heap that is not resident loses the device, and any
/// may name one: so the lists stand at the gate for as long as this takes, and it does not end with
/// a heap away but for a card that is lost. What a list could free by running cannot be had
/// meanwhile (the title thins its textures by frames): only the caches, the empty heaps and the
/// reserve go.
fn resident(host: &Host, heaps: Vec<ID3D12Heap>) -> Result<(), (Vec<ID3D12Heap>, windows::core::Error)> {
    let refused = crate::shortmem::resident_refused_for();
    made_resident(&host.device, heaps, pages, bytes, "evicted heaps of streamed textures", refused)
}

/// Makes `things`, live and each evicted or made not resident once before, resident: [`bring`] with
/// what frees memory between two rounds. `pages`, `bytes`: their objects and how much they take;
/// `what`: they, for the log. The caller lets no list run that names one of those `Err` gives back.
/// For tests: the system refuses them for `refused`.
pub(crate) fn made_resident<H>(
    device: &ID3D12Device,
    things: Vec<H>,
    pages: impl Fn(&[H]) -> Vec<Option<ID3D12Pageable>>,
    bytes: impl Fn(&[H]) -> u64,
    what: &str,
    refused: Duration,
) -> Result<(), (Vec<H>, windows::core::Error)> {
    let start = Instant::now();
    crate::lastchanges::note(crate::lastchanges::Kind::Resident, bytes(&things) >> 10);
    let mut said = None;
    let lost = || {
        // SAFETY: a plain query.
        unsafe { device.GetDeviceRemovedReason() }.is_err()
    };
    bring(
        things,
        |things| {
            if start.elapsed() < refused {
                return Err(crate::shortmem::no_room());
            }
            // SAFETY: the caller's: live objects, each evicted or made not resident once before.
            unsafe { device.MakeResident(&pages(things)) }
        },
        lost,
        || start.elapsed(),
        |things, why| {
            if said.is_none_or(|at: Instant| at.elapsed() >= SAY) {
                said = Some(Instant::now());
                tracing::warn!(
                    error = %why,
                    "card memory: {} {what}, {} MB, are refused still after {:.1} s: no list is sent \
                     until they are back; {} MB of commit left (asked for {} s at the most)",
                    things.len(),
                    bytes(things) / MB,
                    start.elapsed().as_secs_f64(),
                    crate::commitmem::left() / MB,
                    NEVER.as_secs()
                );
            }
            // (The title's watchdog ends the run after 30 s of a frame in which nothing is done.)
            crate::stall::progress();
            crate::shortmem::make_room();
            std::thread::sleep(Duration::from_millis(50));
        },
    )
}

/// Why the run ends with `n` heaps of `mb` MB away still after `seconds`. (The launcher shows the
/// first 300 characters of what ended a run: what happened and what helps come first.)
fn not_back(seconds: u64, n: usize, mb: u64, left: u64, why: &windows::core::Error) -> String {
    format!(
        "out of memory after a change of the graphics settings: Windows did not give the textures' memory back for {seconds} s, \
         and nothing can be drawn without it. Closing other programs, a larger page file or lower settings prevent it. \
         ({n} heaps of streamed textures, {mb} MB, evicted for new render targets, not resident again; {left} MB of commit \
         left; {why}; LARP_POOL_SEAT=0: textures are not moved)"
    )
}

fn bring_back() {
    let _gate = GATE.write().unwrap_or_else(|e| e.into_inner());
    let heaps = std::mem::take(&mut *lock(&AWAY));
    if let Some(host) = crate::host::host().filter(|_| !heaps.is_empty()) {
        let start = Instant::now();
        let (n, mb) = (heaps.len(), bytes(&heaps) / MB);
        match resident(host, heaps) {
            Ok(()) => tracing::info!(
                "card memory: {n} heaps of streamed textures, {mb} MB, resident again in {} ms",
                start.elapsed().as_millis()
            ),
            // SAFETY: a plain query.
            Err((_, why)) if unsafe { host.device.GetDeviceRemovedReason() }.is_err() => {
                // (Whoever sends the next list finds the card lost and says why.)
                tracing::error!(error = %why, "card memory: evicted heaps were not made resident again: the card is lost");
            }
            Err((heaps, why)) => {
                let (n, mb) = (heaps.len(), bytes(&heaps) / MB);
                // The gate stays shut for any list still to come.
                lock(&AWAY).extend(heaps);
                let text = not_back(start.elapsed().as_secs(), n, mb, crate::commitmem::left() / MB, &why);
                crate::host::fail(format_args!("{text}"));
            }
        }
    }
    ANY_AWAY.store(false, Ordering::Release);
}

/// Evicts `heaps`, with the gate held alone and the queues drained. Whether they are away.
fn send_away(device: &ID3D12Device, heaps: Vec<ID3D12Heap>) -> bool {
    // SAFETY: live heaps that no list handed over still reads (the caller's drain).
    if heaps.is_empty() || unsafe { device.Evict(&pages(&heaps)) }.is_err() {
        return false;
    }
    crate::lastchanges::note(crate::lastchanges::Kind::Evicted, bytes(&heaps) >> 10);
    lock(&AWAY).extend(heaps);
    ANY_AWAY.store(true, Ordering::Release);
    true
}

/// Whether the layer's queues have run all they were given, waited for up to `most` (a queue may
/// wait for a value the title has yet to signal). With the gate held alone.
fn drain(host: &Host, most: Duration) -> bool {
    static FENCE: Mutex<Option<(ID3D12Fence, u64)>> = Mutex::new(None);
    let mut fence = lock(&FENCE);
    let start = Instant::now();
    for queue in host.all_queues() {
        if fence.is_none() {
            // SAFETY: plain creation.
            *fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok().map(|f| (f, 0));
        }
        let Some((f, at)) = fence.as_mut() else { return false };
        *at += 1;
        // SAFETY: a live queue and fence.
        if unsafe { queue.Signal(&*f, *at) }.is_err() {
            return false;
        }
        // SAFETY: a plain query.
        while unsafe { f.GetCompletedValue() } < *at {
            if start.elapsed() > most {
                // (The signal is still to come: the next drain has a fence of its own. The queue
                // holds this one until then.)
                std::mem::forget(fence.take());
                return false;
            }
            std::thread::sleep(Duration::from_micros(200));
        }
    }
    true
}

/// How long the queues are waited for before anything is evicted.
const DRAIN: Duration = Duration::from_millis(250);

/// Whether the pool the title makes next may find no room: `before` and `after` of the card's
/// memory in use as the old copies went, a pool a quarter larger than what went, and `target`.
fn needs_room(before: u64, after: u64, target: u64) -> bool {
    after + before.saturating_sub(after) / 4 * 5 > target
}

fn target(budget: u64) -> u64 {
    budget - budget / 16
}

/// At the title's frame reset, its old copies gone (`crate::poolheap::pool_reserved`; the card has
/// run what it was sent): the streamed textures' heaps go away if the new pool may need the room.
/// `before`: the card's memory in use before the old copies went.
pub(crate) fn make_room(before: u64) {
    let Some(host) = crate::host::host().filter(|h| on(h)) else { return };
    let Some([own, _]) = host.video_memory_groups() else { return };
    if own[0] == 0 || !needs_room(before, own[1], target(own[0])) {
        return;
    }
    let start = Instant::now();
    let (away, n, mb) = evict(host, crate::texheap::movable_heaps());
    tracing::info!(
        away,
        ms = start.elapsed().as_millis() as u64,
        "alias pool: {} MB of the card's {} MB in use as its new heap is to be made: {n} heaps of streamed textures, {mb} MB, \
         evicted until the next submission (LARP_POOL_SEAT)",
        own[1] / MB,
        own[0] / MB,
    );
}

/// `heaps` away until the next submission, unless some are already or the queues are busy too long:
/// whether they are, how many, their MB. Not with [`STATE`] held.
fn evict(host: &Host, heaps: Vec<ID3D12Heap>) -> (bool, usize, u64) {
    let (n, mb) = (heaps.len(), bytes(&heaps) / MB);
    let _gate = GATE.write().unwrap_or_else(|e| e.into_inner());
    let away = !ANY_AWAY.load(Ordering::Acquire) && drain(host, DRAIN) && send_away(&host.device, heaps);
    (away, n, mb)
}

/// A heap of the pool's, and a buffer over it for the probe to read (none where the host's heaps
/// hold no buffers beside textures).
struct Seat {
    heap: ID3D12Heap,
    over: Option<ID3D12Resource>,
}

impl Seat {
    fn new(host: &Host, heap: ID3D12Heap) -> Seat {
        let over = host.uav_buffer_from(&heap, 0, bytes(std::slice::from_ref(&heap)));
        Seat { heap, over }
    }
}

struct State {
    pool: Vec<Seat>,
    /// Heaps of a pool that went while the probe's last list, which reads them, had not run:
    /// let go once it has.
    read: Vec<Seat>,
    probe: Option<Probe>,
    watch: Watch,
    /// When it is said where the pool lies in play ([`said_in_play`]).
    in_play: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { pool: Vec::new(), read: Vec::new(), probe: None, watch: Watch::NEW, in_play: None });

impl State {
    /// The pool's heaps go, waited for up to `most` where the probe's list reads them; one that has
    /// not run by then keeps them ([`State::let_read_go`]).
    fn let_pool_go(&mut self, most: Duration) {
        if self.probe.as_ref().is_none_or(|p| p.wait(most)) {
            self.read.clear();
            self.pool.clear();
        } else {
            tracing::warn!(
                heaps = self.pool.len(),
                "alias pool: the check of its old heaps has not run after {} ms: they stay until it has",
                most.as_millis()
            );
            self.read.append(&mut self.pool);
        }
    }

    fn let_read_go(&mut self) {
        if !self.read.is_empty() && self.probe.as_ref().is_none_or(|p| p.wait(Duration::ZERO)) {
            self.read.clear();
        }
    }
}

/// The title reserves its pool again: nothing here holds the old heaps (but for a check still
/// running), and the frames' times from here on are held against those before.
pub(crate) fn pool_goes() {
    let mut state = lock(&STATE);
    state.let_pool_go(Duration::from_secs(1));
    state.watch.reset(Instant::now());
    state.in_play = asks_in_play(crate::poolheap::targets_below_pool(), crate::heaps::small()).then(|| Instant::now() + IN_PLAY);
}

/// When after a frame reset the pool is asked about in play: past the looks of [`Watch`].
const IN_PLAY: Duration = Duration::from_secs(62);

/// Whether it is: a test's, on the small cards with `LARP_TARGETS_BELOW_POOL` set, to either value.
fn asks_in_play(below: Option<bool>, small: bool) -> bool {
    small && below.is_some()
}

/// One line, a minute after a frame reset: where the pool lies then, the frames' times and the memory in
/// use. The pool may not be read while lists use it, so the queues are run dry first: one long frame.
/// Where is what timed copies say ([`Probe`]), never Windows' count of what is in use: on a full RX 5700 XT
/// that called all of it the card's while a third of the textures were read at the bus's speed. Of the other
/// render targets nothing can be said: a texture in use cannot be read so without knowing its state.
/// On the presenting thread, no list being handed over by it.
fn said_in_play(host: &Host) {
    let start = Instant::now();
    crate::host::settle_for_fence();
    let gate = GATE.write().unwrap_or_else(|e| e.into_inner());
    let mut state = lock(&STATE);
    let State { pool, probe, watch, .. } = &mut *state;
    let Some(probe) = probe.as_mut().filter(|_| !pool.is_empty()) else { return };
    let (at, rates) = if drain(host, DRAIN) { (place(probe.ask_awake(pool)), probe.rates()) } else { ("memory not asked about, the card was busy", String::new()) };
    drop(gate);
    let [own, shared] = host.video_memory_groups().unwrap_or_default();
    tracing::info!(
        "alias pool: {:.0} s after the title's frame reset its {} MB lie in {at}{rates}; frames of {:.1} ms, {:.1} before the reset; by Windows' count, which does not \
         tell where memory lies, {} MB in use of a budget of {} MB and {} MB of the PC's; the other render targets are not \
         asked about; asked in {} ms \
         (LARP_TARGETS_BELOW_POOL)",
        watch.since(Instant::now()),
        pool.iter().map(|s| bytes(std::slice::from_ref(&s.heap))).sum::<u64>() / MB,
        watch.median(),
        watch.before,
        own[1] / MB,
        own[0] / MB,
        shared[1] / MB,
        start.elapsed().as_millis(),
    );
}

/// The times a heap found in the PC's memory is made in all: once. `LARP_POOL_MAKES`, 1 to 3: for a test
/// (3: as in 1.0.12 to 1.0.14).
fn makes_most() -> u32 {
    static MOST: OnceLock<u32> = OnceLock::new();
    *MOST.get_or_init(|| makes_of(std::env::var("LARP_POOL_MAKES").ok().as_deref()))
}

fn makes_of(asked: Option<&str>) -> u32 {
    asked.and_then(|v| v.trim().parse().ok()).filter(|n| (1..=3).contains(n)).unwrap_or(1)
}

/// A heap of `desc` for the pool, ranked above the rest ([`crate::poolheap::stay_on_card`]) with
/// `high` and seen to be in the card's memory: some ms of the card's time.
pub(crate) fn make(host: &Host, desc: &D3D12_HEAP_DESC, high: bool) -> windows::core::Result<ID3D12Heap> {
    if on(host) {
        return make_seated(host, desc, high, true, makes_most(), &crate::texheap::movable_heaps);
    }
    let heap = create(host, desc)?;
    if high {
        crate::poolheap::stay_on_card(host, &heap);
    }
    Ok(heap)
}

fn create(host: &Host, desc: &D3D12_HEAP_DESC) -> windows::core::Result<ID3D12Heap> {
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    unsafe { host.device.CreateHeap(desc, &mut heap) }?;
    crate::lastchanges::note(crate::lastchanges::Kind::OtherHeapMade, desc.SizeInBytes >> 10);
    heap.ok_or_else(windows::core::Error::empty)
}

/// What becomes of a heap found in the PC's memory as it was made, with nothing in it yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mend {
    /// It serves as it is.
    Keep,
    /// Another is made while it is held: the new one cannot get the same place.
    Beside,
    /// It goes first, and what may be evicted with it; then another is made.
    After,
}

/// The most heaps made in all with room for one beside another, two of them alive at once.
const MEND_MAKES: u32 = 3;
/// How long such a pool is made again, the first of a start and one of a frame reset: the first
/// is made behind the loading picture, before anybody plays.
const MEND_FIRST: Duration = Duration::from_secs(5);
const MEND_LATER: Duration = Duration::from_millis(800);

/// `makes` heaps made in `spent`, the last in the PC's memory; `room`: the card and the PC have
/// room for one more beside it; `most`: [`makes_most`].
fn mend(makes: u32, spent: Duration, room: bool, first: bool, most: u32) -> Mend {
    if room && makes < MEND_MAKES && spent < mend_for(first) {
        Mend::Beside
    } else if !room && makes < most {
        Mend::After
    } else {
        Mend::Keep
    }
}

fn mend_for(first: bool) -> Duration {
    if first { MEND_FIRST } else { MEND_LATER }
}

/// What is rested before the make after `makes`, `None` if no time is left for it: the second comes at once.
fn mend_rest(makes: u32, spent: Duration, first: bool) -> Option<Duration> {
    let rest = if makes < 2 { Duration::ZERO } else { mend_for(first) / 4 };
    (spent + rest < mend_for(first)).then_some(rest)
}

/// Whether the card has room for `size` more by its budget, and the PC for its commit.
fn room_beside(host: &Host, size: u64) -> bool {
    let own = host.video_memory_groups().map_or([0; 4], |g| g[0]);
    fits_beside(own[0], own[1], size) && crate::shortmem::leaves_room(size)
}

fn fits_beside(budget: u64, used: u64, size: u64) -> bool {
    budget != 0 && used + size <= target(budget)
}

/// [`make`]: the first heap `ranked` before it is placed (the later ones always are), made `most` times
/// at the most, `movable` what may be evicted for a second.
fn make_seated(
    host: &Host,
    desc: &D3D12_HEAP_DESC,
    high: bool,
    ranked: bool,
    most: u32,
    movable: &dyn Fn() -> Vec<ID3D12Heap>,
) -> windows::core::Result<ID3D12Heap> {
    let start = Instant::now();
    let rank = |heap: ID3D12Heap| {
        if high {
            crate::poolheap::stay_on_card(host, &heap);
        }
        heap
    };
    let created = std::cell::Cell::new(Duration::ZERO);
    let placed_ranked = || -> windows::core::Result<ID3D12Heap> {
        let desc = D3D12_HEAP_DESC { Flags: desc.Flags | D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, ..*desc };
        let start = Instant::now();
        let heap = rank(create(host, &desc)?);
        created.set(start.elapsed());
        // SAFETY: a live heap.
        unsafe { host.device.MakeResident(&pages(std::slice::from_ref(&heap))) }?;
        Ok(heap)
    };
    let first = crate::regions::pool_placements() <= 1;
    let moved = || crate::demoted::now().map_or(-1, |bytes| (bytes / MB) as i64);
    let (mut makes, mut evicted) = (0, 0);
    let mut refused = None;
    let mut one = |makes: u32| -> windows::core::Result<(Seat, Option<bool>, String)> {
        let (moved_before, start) = (moved(), Instant::now());
        created.set(Duration::ZERO);
        let heap = if ranked || makes > 1 { placed_ranked() } else { create(host, desc).map(rank) };
        let mut placed = start.elapsed();
        let mut plain = Duration::ZERO;
        let heap = heap.or_else(|e| {
            refused = Some(e);
            let heap = create(host, desc).map(rank);
            plain = start.elapsed() - placed;
            placed += plain;
            heap
        })?;
        let seat = Seat::new(host, heap);
        let (at, rates) = asked_about(host, &seat);
        if at != Some(true) {
            // (Not the last word on the pool: that is the line below.)
            tracing::info!(
                makes,
                first,
                moved_mb = moved(),
                moved_mb_before = moved_before,
                create_ms = created.get().as_millis() as u64,
                resident_ms = (placed - created.get() - plain).as_millis() as u64,
                plain_ms = plain.as_millis() as u64,
                asked_ms = (start.elapsed() - placed).as_millis() as u64,
                "alias pool: make {makes} of {} MB, not the last word: {}{rates} (LARP_POOL_SEAT)",
                desc.SizeInBytes / MB,
                if at.is_none() { "not told" } else { "not on the card" },
            );
        }
        Ok((seat, at, rates))
    };
    // (Nothing lies in a heap that goes here; the check's list may read it still.)
    let let_go = |seat: Seat| {
        let mut state = lock(&STATE);
        state.read.push(seat);
        state.let_read_go();
    };
    makes += 1;
    let (mut seat, mut at, mut rates) = one(makes)?;
    while at == Some(false) {
        match mend(makes, start.elapsed(), room_beside(host, desc.SizeInBytes), first, most) {
            Mend::Keep => break,
            Mend::Beside => {
                let Some(rest) = mend_rest(makes, start.elapsed(), first) else { break };
                std::thread::sleep(rest);
                // (As it is after the rest; and no third heap while the check's list may hold a second.)
                let gone = {
                    let mut state = lock(&STATE);
                    state.let_read_go();
                    state.read.is_empty()
                };
                if !gone || mend(makes, start.elapsed(), room_beside(host, desc.SizeInBytes), first, most) != Mend::Beside {
                    break;
                }
                makes += 1;
                // (The PC's refusal of one more leaves the one there is.)
                let Ok(made) = one(makes) else { break };
                if made.1 == Some(true) {
                    let_go(std::mem::replace(&mut seat, made.0));
                    (at, rates) = (made.1, made.2);
                } else {
                    // (One not seen on the card is no better than the one known to lie wrong, which is looked after.)
                    let_go(made.0);
                }
            }
            Mend::After => {
                let_go(seat);
                if makes == 1 {
                    let (away, _, mb) = evict(host, movable());
                    evicted = if away { mb } else { 0 };
                }
                makes += 1;
                (seat, at, rates) = one(makes)?;
            }
        }
    }
    if let Some(e) = &refused {
        tracing::warn!(error = %e, "alias pool: a heap ranked before it is placed was refused, and made plainly instead");
    }
    tracing::info!(
        makes,
        first,
        evicted_mb = evicted,
        ms = start.elapsed().as_millis() as u64,
        "alias pool: its new heap of {} MB lies in {}{rates} (LARP_POOL_SEAT)",
        desc.SizeInBytes / MB,
        place(at),
    );
    let heap = seat.heap.clone();
    let mut state = lock(&STATE);
    state.watch.placed(Instant::now(), at);
    state.pool.push(seat);
    Ok(heap)
}

/// Where `seat` lies, asked until the check is awake, and the figures for a line.
fn asked_about(host: &Host, seat: &Seat) -> (Option<bool>, String) {
    let mut state = lock(&STATE);
    if state.probe.is_none() {
        state.probe = Probe::new(host);
    }
    let Some(probe) = &mut state.probe else { return (None, String::new()) };
    let at = probe.ask_awake(std::slice::from_ref(seat));
    (at, probe.rates())
}

/// Whether `heap`, of an earlier placement, may serve the pool again: not if it lies in the PC's
/// memory. If it may, it is looked at like a new one.
pub(crate) fn keeps(host: &Host, heap: &ID3D12Heap) -> bool {
    if !on(host) {
        return true;
    }
    let seat = Seat::new(host, heap.clone());
    let (at, rates) = asked_about(host, &seat);
    tracing::info!("alias pool: an earlier heap of {} MB lies in {}{rates} (LARP_POOL_SEAT)", bytes(&[heap.clone()]) / MB, place(at));
    if at == Some(false) {
        return false;
    }
    lock(&STATE).pool.push(seat);
    true
}

fn place(on_card: Option<bool>) -> &'static str {
    match on_card {
        Some(true) => "the card's memory",
        Some(false) => "the PC's memory",
        None => "memory it cannot tell",
    }
}

/// The longest [`draw_in`] goes on: a hitch, against minutes of frames many times longer.
const DRAW_IN: Duration = Duration::from_millis(1500);

/// With the streamed textures away and no other work on the card, the pool's heaps are used until
/// the system has moved them to the card's memory: whether they are there by the last answer, `None`
/// if the probe cannot tell (they are used all the same, for as long as the move takes at the most).
fn draw_in(pool: &[Seat], probe: &mut Probe) -> Option<bool> {
    let start = Instant::now();
    let mut at = None;
    while start.elapsed() < DRAW_IN {
        at = probe.ask(pool);
        if at == Some(true) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    at
}

/// A frame was presented, `us` after the one before. On the presenting thread, no list being
/// handed over by it.
pub(crate) fn frame(us: u32) {
    let now = Instant::now();
    let mut held = lock(&STATE);
    let state = &mut *held;
    state.let_read_go();
    state.watch.frame(us);
    if state.in_play.is_some_and(|at| now >= at) {
        state.in_play = None;
        // (With the state let go: a settle waits for threads that may want it.)
        drop(held);
        if let Some(host) = crate::host::host().filter(|h| on(h)) {
            said_in_play(host);
        }
        return;
    }
    if !state.watch.due(now) || state.pool.is_empty() {
        if !kept() && state.watch.next.is_none() && state.probe.as_ref().is_some_and(|p| p.wait(Duration::ZERO)) {
            state.probe = None;
        }
        return;
    }
    let Some(host) = crate::host::host().filter(|h| on(h)) else { return };
    let Some([own, _]) = host.video_memory_groups() else { return };
    let full = own[0] != 0 && own[1] > own[0] / 100 * 80;
    if state.watch.misplaced {
        // (Nothing of the whole process: then nothing of the pool.)
        if crate::demoted::now() == Some(0) {
            state.watch.misplaced = false;
            tracing::info!("alias pool: Windows has moved all of it to the card's memory by itself (LARP_POOL_SEAT)");
        }
    }
    let median = state.watch.median();
    let act = state.watch.looked(now, full);
    let mut done = None;
    if act == Act::Seat {
        // (With the state let go: a settle waits for threads that may want it.)
        drop(held);
        let start = Instant::now();
        crate::host::settle_for_fence();
        // (With room on the card nothing is in the pool's way.)
        let heaps = if full { crate::texheap::movable_heaps() } else { Vec::new() };
        let mb = bytes(&heaps) / MB;
        let gate = GATE.write().unwrap_or_else(|e| e.into_inner());
        held = lock(&STATE);
        let state = &mut *held;
        if let Some(probe) = &mut state.probe
            && drain(host, DRAIN)
        {
            send_away(&host.device, heaps);
            done = Some((mb, draw_in(&state.pool, probe), start.elapsed().as_millis()));
        }
        drop(gate);
        state.watch.seated(Instant::now(), done.and_then(|d| d.1));
    }
    let state = &mut *held;
    if act == Act::Nothing {
        return;
    }
    if act == Act::Doubt {
        tracing::warn!(
            "card memory: {:.0} s after the title's frame reset: frames of {:.1} ms, {:.1} before it, with {} MB in use of a \
             budget of {} MB: the render targets' memory may lie in the PC's. The card has room, so nothing is moved \
             before the next change of graphics settings (LARP_POOL_SEAT, said once a reset)",
            state.watch.since(now),
            median,
            state.watch.before,
            own[1] / MB,
            own[0] / MB,
        );
        return;
    }
    let bad = act == Act::Seat || !state.watch.good;
    let line = format!(
        "card memory: {:.0} s after the title's frame reset: {}: frames of {:.1} ms, {:.1} before it; {} MB \
         in use of a budget of {} MB{}",
        state.watch.since(now),
        if bad { "slow" } else { "good" },
        median,
        state.watch.before,
        own[1] / MB,
        own[0] / MB,
        match (&act, done) {
            (Act::Seat, Some((mb, moved, ms))) => format!(
                "; with {mb} MB of streamed textures evicted for {ms} ms the pool {} (LARP_POOL_SEAT)",
                if moved == Some(true) { "is in the card's memory" } else { "was not seen to move there" }
            ),
            (Act::Seat, None) => "; the card was busy too long to move the pool".to_owned(),
            _ => String::new(),
        }
    );
    if bad {
        tracing::warn!("{line}");
    } else {
        tracing::info!("{line}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    /// How it stands is said.
    Say,
    /// The pool is seated again.
    Seat,
    /// Frames are as long as with the pool in the PC's memory, on a card with room: only said.
    Doubt,
}

/// The frames held against those before a reset: when to look, what to do.
struct Watch {
    /// The last frames' times in us, of before the reset until one, then of after.
    last: VecDeque<u32>,
    from: Option<Instant>,
    next: Option<Instant>,
    /// When the next line is due.
    say: Option<Instant>,
    before: f64,
    good: bool,
    bad: u32,
    seats: u32,
    /// The last seating left the pool in the PC's memory.
    away: bool,
    /// A heap of the pool was seen in the PC's memory as it was made, and not since on the card.
    misplaced: bool,
    /// Looks in a row with slow frames on a card with room; past two it was said.
    doubts: u32,
}

/// The frames a median is of.
const LAST: usize = 15;
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// How long after a reset it is looked at, and when the first line comes (frame generation is back
/// by then and has taken its memory, unless frames are slow).
const LOOK_FOR: Duration = Duration::from_secs(60);

/// [`LOOK_FOR`], or `LARP_POOL_CHECK_SECONDS`: a few seconds with `LARP_POOL_CHECK_KEEP=0` lets the check's
/// objects go after each of many resets in close succession (a test).
fn look_for() -> Duration {
    static FOR: OnceLock<Duration> = OnceLock::new();
    *FOR.get_or_init(|| {
        std::env::var("LARP_POOL_CHECK_SECONDS").ok().and_then(|v| v.trim().parse().ok()).map_or(LOOK_FOR, Duration::from_secs)
    })
}

const SAY_AFTER: Duration = Duration::from_secs(5);
/// A frame this long, in ms, with a pool known to lie in the PC's memory: that is why.
const FAR: f64 = 100.0;
/// After a seating that did not help such a pool, times the seatings so far.
const AGAIN_AFTER: Duration = Duration::from_secs(10);
/// The most times one reset's pool is seated again: each is a hitch of up to a second or two.
const SEATS: u32 = 3;

impl Watch {
    const NEW: Watch = Watch {
        last: VecDeque::new(),
        from: None,
        next: None,
        say: None,
        before: 0.0,
        good: true,
        bad: 0,
        seats: 0,
        away: false,
        misplaced: false,
        doubts: 0,
    };

    fn frame(&mut self, us: u32) {
        if self.last.len() == LAST {
            self.last.pop_front();
        }
        self.last.push_back(us);
    }

    /// In ms; 0 with no frame.
    fn median(&self) -> f64 {
        let mut last: Vec<u32> = self.last.iter().copied().collect();
        last.sort_unstable();
        last.get(last.len() / 2).map_or(0.0, |&us| f64::from(us) / 1e3)
    }

    fn reset(&mut self, now: Instant) {
        // (Two resets in a row: what counts is before the first.)
        let before = if self.from.is_some() && self.last.len() < LAST { self.before } else { self.median() };
        *self = Watch { before, from: Some(now), next: Some(now + LOOK_EVERY), say: Some(now + SAY_AFTER), ..Watch::NEW };
    }

    fn since(&self, now: Instant) -> f64 {
        self.from.map_or(0.0, |from| (now - from).as_secs_f64())
    }

    fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|next| now >= next)
    }

    /// Whether the frames are far longer than before the reset. (A dearer setting alone may double
    /// a frame.)
    fn slow(&self) -> bool {
        self.last.len() >= 5 && self.before > 0.0 && self.median() > (self.before * 2.5).max(self.before + 50.0)
    }

    /// A heap of the pool was made or taken again, and lies there by the check. The first pool of a
    /// start has no reset before it: the looks begin here where it lies wrong.
    fn placed(&mut self, now: Instant, on_card: Option<bool>) {
        if on_card == Some(false) {
            self.misplaced = true;
            self.from.get_or_insert(now);
            self.next.get_or_insert(now + LOOK_EVERY);
        }
    }

    /// Whether the frames are as long as with the pool in the PC's memory, where it is known to lie.
    fn far(&self) -> bool {
        self.misplaced && self.last.len() >= 5 && self.median() > FAR
    }

    /// A look: `full` whether the card's memory is nearly full.
    fn looked(&mut self, now: Instant, full: bool) -> Act {
        let Some(from) = self.from else { return Act::Nothing };
        // (A pool that lies wrong is looked at until it is right or was tried for: the menu runs well
        // with it, and the world may come minutes later.)
        let wrong = self.misplaced && self.seats < SEATS;
        self.next = (now - from < look_for() || wrong).then(|| now + LOOK_EVERY);
        let bad = self.far() || full && self.slow();
        self.bad = if bad { self.bad + 1 } else { 0 };
        self.good = !bad;
        // (Slow frames may have another reason: tried for again only where a try left the pool in the
        // PC's memory.)
        if self.bad >= 2 && self.seats < if self.away || self.misplaced { SEATS } else { 1 } {
            return Act::Seat;
        }
        if self.doubts < 2 {
            self.doubts = if self.slow() && !full && !self.misplaced { self.doubts + 1 } else { 0 };
            if self.doubts == 2 {
                return Act::Doubt;
            }
        }
        if self.say.is_some_and(|at| now >= at) {
            self.say = None;
            return Act::Say;
        }
        Act::Nothing
    }

    fn seated(&mut self, now: Instant, on_card: Option<bool>) {
        self.seats += 1;
        self.bad = 0;
        self.last.clear();
        self.misplaced &= on_card != Some(true);
        self.next = Some(now + if self.misplaced { AGAIN_AFTER * self.seats } else { LOOK_EVERY });
        self.say = Some(now + SAY_AFTER);
        self.away = on_card == Some(false);
    }
}

/// Copies out of the pool's heaps, timed by the card: whether each lies in its own memory.
///
/// A list of ours on a queue of ours reads [`SAMPLES`] pieces of each heap, spread over it, into a
/// small buffer; before that, as much out of a buffer of the card's memory, none of it twice (a
/// piece read again comes from the card's cache, five times faster), and some out of one of the PC's. The two known ones show what this card's copies can tell apart at that moment
/// ([`lies`]). What the bytes are does not matter, and nothing of the pool's is written.
struct Probe {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    sent: u64,
    /// The heaps the last list asked about; 0: none, or its answer was taken.
    asked: usize,
    times: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// Copied to.
    to: ID3D12Resource,
    /// Copied from as memory of the card's.
    own: ID3D12Resource,
    /// Copied from as memory of the PC's.
    pcs: ID3D12Resource,
    ticks: f64,
    /// The last answer in bytes a second: the card's memory, the PC's, the slowest heap.
    last: [f64; 3],
    bus: Bus,
    /// Why the last answer tells nothing.
    blind: Option<&'static str>,
}
// SAFETY: D3D12 objects are free-threaded, and the state's lock is held to use them.
unsafe impl Send for Probe {}

const SAMPLES: u64 = 8;
/// As many are enough over the bus: half a millisecond.
const PCS_SAMPLES: u64 = 2;
const PIECE: u64 = 4 * MB;
/// The heaps a probe asks about at the most.
const HEAPS: usize = 4;

/// The timed groups before the heaps': the PC's memory, the card's.
const KNOWN: usize = 2;
/// How long a blind check is made again: the card's clocks are down after a second without work.
const AWAKE: Duration = Duration::from_millis(100);

/// Whether memory read at `rate` bytes a second is the card's, with the card's own read at `own` and
/// the PC's at `pcs`: the nearer of the two, by ratio. `None`, the check is blind, unless those two are
/// well apart (its own buffers lie in the PC's memory themselves, the card's clocks are down, or its
/// copies are no faster than the bus).
fn lies(rate: f64, own: f64, pcs: f64) -> Option<bool> {
    (own > pcs * 3.0).then(|| rate * rate > own * pcs)
}

/// The best the PC's memory was read at in this run, in bytes a second; 0: never yet.
///
/// Right after a heap was placed on a full card the PC's memory was read at next to nothing for a list or
/// so (nine times on an RX 5700 XT, whose bus gives 13 to 14 GB/s), and the card's own at a tenth of
/// its speed. Between those two [`lies`] takes any heap for the card's: all nine were read at 11
/// GB/s, the bus's speed. So an answer counts only where the PC's memory is read as fast as this
/// PC reads it. No fixed limit does: a card on four lanes of PCIe 3 never sees 4 GB/s.
#[derive(Clone, Copy, Default)]
struct Bus(f64);

const ALIKE: &str = "the two known ones are read alike";
const UNKNOWN: &str = "how fast this PC's memory is read is not known yet";
const STALLED: &str = "the PC's memory is read at less than half of what it was before";

impl Bus {
    /// [`lies`], with why not where it is blind. The first answer of a run counts for the bus alone.
    fn lies(&mut self, rate: f64, own: f64, pcs: f64) -> Result<bool, &'static str> {
        let on_card = lies(rate, own, pcs).ok_or(ALIKE)?;
        let best = self.0;
        self.0 = best.max(pcs);
        if best == 0.0 {
            Err(UNKNOWN)
        } else if pcs * 2.0 < best {
            Err(STALLED)
        } else {
            Ok(on_card)
        }
    }
}

impl Probe {
    fn new(host: &Host) -> Option<Probe> {
        Probe::with(host, D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() })
    }

    /// `own`: what its buffers of the card's memory are made in.
    fn with(host: &Host, own: D3D12_HEAP_PROPERTIES) -> Option<Probe> {
        let d = &host.device;
        let kind = |kind| D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
        let small = |heap: D3D12_HEAP_PROPERTIES, flags, size: u64, state| -> windows::core::Result<ID3D12Resource> {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation.
            unsafe { d.CreateCommittedResource(&heap, flags, &desc, state, None, &mut made) }?;
            let made = made.ok_or_else(windows::core::Error::empty)?;
            crate::bufferbook::made(&made, String::new);
            crate::host::name_kind(&made, || format!("alias pool check, {size} bytes"));
            Ok(made)
        };
        let made = || -> windows::core::Result<Probe> {
            // SAFETY: plain creation.
            unsafe {
                let queue: ID3D12CommandQueue = d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })?;
                let allocator: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                let list: ID3D12GraphicsCommandList =
                    d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                list.Close()?;
                let mut times: Option<ID3D12QueryHeap> = None;
                let count = 2 * (HEAPS + KNOWN) as u32;
                d.CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 },
                    &mut times,
                )?;
                // (Ranked before they are placed, as the pool's heap is: made plainly on a full card
                // they would lie in the PC's memory themselves.)
                let ranked = |size| -> windows::core::Result<ID3D12Resource> {
                    let one = small(own, D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, size, D3D12_RESOURCE_STATE_COMMON)?;
                    crate::poolheap::stay_on_card(host, &one);
                    d.MakeResident(&[Some(one.cast()?)])?;
                    Ok(one)
                };
                Ok(Probe {
                    ticks: queue.GetTimestampFrequency()? as f64,
                    last: [0.0; 3],
                    bus: Bus::default(),
                    blind: Some(UNKNOWN),
                    queue,
                    allocator,
                    list,
                    fence: d.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                    sent: 0,
                    asked: 0,
                    times: times.ok_or_else(windows::core::Error::empty)?,
                    back: small(kind(D3D12_HEAP_TYPE_READBACK), D3D12_HEAP_FLAG_NONE, u64::from(count) * 8, D3D12_RESOURCE_STATE_COPY_DEST)?,
                    to: ranked(PIECE)?,
                    own: ranked(SAMPLES * PIECE)?,
                    pcs: small(kind(D3D12_HEAP_TYPE_UPLOAD), D3D12_HEAP_FLAG_NONE, PIECE, D3D12_RESOURCE_STATE_GENERIC_READ)?,
                })
            }
        };
        made().inspect_err(|e| tracing::warn!(error = %e, "alias pool: where its heap lies cannot be asked")).ok()
    }

    /// Asks about `pool`; not while the last list still runs.
    fn send(&mut self, pool: &[Seat]) {
        if !self.wait(Duration::ZERO) {
            return;
        }
        let over: Vec<&ID3D12Resource> = pool.iter().filter_map(|s| s.over.as_ref()).take(HEAPS).collect();
        self.asked = 0;
        if over.is_empty() {
            return;
        }
        // SAFETY: the allocator's last list has run; live resources, ranges inside them; the pool's
        // heaps are resident until the caller has waited for this.
        let sent = unsafe {
            (|| -> windows::core::Result<()> {
                self.allocator.Reset()?;
                self.list.Reset(&self.allocator, None)?;
                let timed = |n: usize, copies: &dyn Fn()| {
                    self.list.EndQuery(&self.times, D3D12_QUERY_TYPE_TIMESTAMP, 2 * n as u32);
                    copies();
                    self.list.EndQuery(&self.times, D3D12_QUERY_TYPE_TIMESTAMP, 2 * n as u32 + 1);
                };
                timed(0, &|| {
                    for _ in 0..PCS_SAMPLES {
                        self.list.CopyBufferRegion(&self.to, 0, &self.pcs, 0, PIECE);
                    }
                });
                timed(1, &|| {
                    for i in 0..SAMPLES {
                        self.list.CopyBufferRegion(&self.to, 0, &self.own, i * PIECE, PIECE);
                    }
                });
                for (n, from) in over.iter().enumerate() {
                    let size = from.GetDesc().Width;
                    let piece = PIECE.min(size);
                    timed(n + KNOWN, &|| {
                        for i in 0..SAMPLES {
                            let at = (size - piece) / (SAMPLES - 1) * i / 256 * 256;
                            self.list.CopyBufferRegion(&self.to, 0, *from, at, piece);
                        }
                    });
                }
                let count = 2 * (over.len() + KNOWN) as u32;
                self.list.ResolveQueryData(&self.times, D3D12_QUERY_TYPE_TIMESTAMP, 0, count, &self.back, 0);
                self.list.Close()?;
                self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
                self.queue.Signal(&self.fence, self.sent + 1)
            })()
        };
        if sent.is_ok() {
            self.sent += 1;
            self.asked = over.len();
        }
    }

    /// Whether the last list has run, waited for up to `most`.
    fn wait(&self, most: Duration) -> bool {
        // SAFETY: plain calls on a live fence.
        unsafe {
            if self.fence.GetCompletedValue() >= self.sent {
                return true;
            }
            if most.is_zero() {
                return false;
            }
            let Ok(event) = windows::Win32::System::Threading::CreateEventW(None, false, false, None) else { return false };
            let _ = self.fence.SetEventOnCompletion(self.sent, event);
            windows::Win32::System::Threading::WaitForSingleObject(event, most.as_millis() as u32);
            let _ = windows::Win32::Foundation::CloseHandle(event);
            self.fence.GetCompletedValue() >= self.sent
        }
    }

    /// The last answer's figures, for a line.
    fn rates(&self) -> String {
        let [own, pcs, heap] = self.last.map(|r| r / 1e9);
        let blind = self.blind.map_or(String::new(), |why| format!(": cannot tell, {why}"));
        format!(", read at {heap:.0} GB/s, the card's memory at {own:.0}, the PC's at {pcs:.0}{blind}")
    }

    /// The last list's answer, once it has run: whether every heap lies in the card's memory.
    fn done(&mut self) -> Option<bool> {
        if self.asked == 0 || !self.wait(Duration::ZERO) {
            return None;
        }
        let heaps = std::mem::take(&mut self.asked);
        let mut at = [0u64; 2 * (HEAPS + KNOWN)];
        let mut data = std::ptr::null_mut();
        // SAFETY: a read-back buffer of as many values, whose writer has run.
        unsafe {
            self.back.Map(0, None, Some(&mut data)).ok()?;
            std::ptr::copy_nonoverlapping(data.cast::<u64>(), at.as_mut_ptr(), at.len());
            self.back.Unmap(0, None);
        }
        let rate = |n: usize, pieces: u64| {
            (pieces * PIECE) as f64 * self.ticks / at[2 * n + 1].saturating_sub(at[2 * n]).max(1) as f64
        };
        let heap = (KNOWN..KNOWN + heaps).map(|n| rate(n, SAMPLES)).fold(f64::MAX, f64::min);
        self.last = [rate(1, SAMPLES), rate(0, PCS_SAMPLES), heap];
        let on_card = self.bus.lies(heap, self.last[0], self.last[1]);
        self.blind = on_card.err();
        on_card.ok()
    }

    /// [`Probe::send`] and its answer, waited for.
    fn ask(&mut self, pool: &[Seat]) -> Option<bool> {
        self.wait(Duration::from_secs(1));
        self.send(pool);
        self.wait(Duration::from_secs(1));
        self.done()
    }

    /// [`Probe::ask`], again for up to [`AWAKE`] while the check is blind, and once at the least: the
    /// first list on a full card can take that long by itself. The PC's memory is an answer
    /// only three times in a row: one read is slow now and then as the card's clocks change.
    fn ask_awake(&mut self, pool: &[Seat]) -> Option<bool> {
        let start = Instant::now();
        let (mut slow, mut asked, mut seen) = (0, 0, 0.0f64);
        loop {
            let at = self.ask(pool);
            asked += 1;
            seen = seen.max(self.last[1]);
            slow = if at == Some(false) { slow + 1 } else { 0 };
            if at == Some(true) || slow == 3 || pool.iter().all(|s| s.over.is_none()) {
                return at;
            }
            if asked > 1 && start.elapsed() > AWAKE {
                if self.blind == Some(STALLED) {
                    // (A bus that stays slower does not leave the check blind for good.)
                    self.bus = Bus(seen);
                }
                return at;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pool_is_asked_about_in_play_in_a_test_alone() {
        assert!(IN_PLAY > LOOK_FOR);
        assert!([Some(false), Some(true)].into_iter().all(|below| asks_in_play(below, true) && !asks_in_play(below, false)));
        assert!(!asks_in_play(None, true));
    }

    #[test]
    fn room_is_made_only_on_a_card_nearly_full() {
        // As seen on a card of 8 GB: 1,012 MB went, and the new pool of 1,138 MB found no room.
        assert!(needs_room(6918 * MB, 5906 * MB, target(6969 * MB)));
        // A card with room is left alone.
        assert!(!needs_room(9000 * MB, 7900 * MB, target(15000 * MB)));
        assert!(!needs_room(4500 * MB, 3500 * MB, target(6969 * MB)));
    }

    /// Heaps 0 to 3 asked back from a system that has room for `room` of them at each second: what came
    /// of it, those had, and the seconds it took.
    fn brought(room: impl Fn(u64) -> usize, lost: impl Fn(u64) -> bool) -> (Option<Vec<u32>>, Vec<u32>, u64) {
        use std::cell::{Cell, RefCell};
        let (clock, had) = (Cell::new(Duration::ZERO), RefCell::new(Vec::new()));
        let end = bring(
            vec![0, 1, 2, 3],
            |heaps: &[u32]| {
                if had.borrow().len() + heaps.len() > room(clock.get().as_secs()) {
                    return Err(crate::shortmem::no_room());
                }
                had.borrow_mut().extend(heaps);
                Ok(())
            },
            || lost(clock.get().as_secs()),
            || clock.get(),
            |_, _| clock.set(clock.get() + Duration::from_millis(500)),
        );
        (end.err().map(|(away, _)| away), had.into_inner(), clock.get().as_secs())
    }

    #[test]
    fn the_end_says_what_helps_within_what_the_launcher_shows() {
        let text = format!("larp: host GPU failure: {}", not_back(60, 31, 2048, 40, &crate::shortmem::no_room()));
        let shown: String = text.chars().take(300).collect();
        assert!(shown.contains("page file or lower settings prevent it."), "{shown}");
    }

    #[test]
    fn no_list_runs_with_a_heap_away_however_long_it_is_refused() {
        assert_eq!(brought(|_| 4, |_| false), (None, vec![0, 1, 2, 3], 0));
        // Refused for longer than the 10 s after which lists ran without them.
        assert_eq!(brought(|s| if s < 30 { 0 } else { 4 }, |_| false), (None, vec![0, 1, 2, 3], 30));
        // Never room for all at once: each as there is some.
        assert_eq!(brought(|s| (s / 10) as usize, |_| false), (None, vec![0, 1, 2, 3], 40));
        // Never: the ones that are away are told, after a minute.
        assert_eq!(brought(|_| 1, |_| false), (Some(vec![1, 2, 3]), vec![0], NEVER.as_secs()));
        // A lost card is not asked further.
        assert_eq!(brought(|_| 0, |s| s >= 3), (Some(vec![0, 1, 2, 3]), vec![], 3));
    }

    #[test]
    fn memory_behind_the_bus_is_told_from_the_cards() {
        assert_eq!(lies(430e9, 700e9, 14e9), Some(true));
        assert_eq!(lies(13e9, 700e9, 14e9), Some(false));
        // The card busy with other work: all are slower.
        assert_eq!(lies(25e9, 60e9, 8e9), Some(true));
        assert_eq!(lies(7e9, 60e9, 8e9), Some(false));
    }

    #[test]
    fn a_check_that_reads_the_cards_memory_at_the_buss_speed_is_blind() {
        // As seen on a card of 8 GB behind PCIe 3.0: called the card's memory once.
        assert_eq!(lies(16e9, 17e9, 14e9), None);
        assert_eq!(lies(3e9, 17e9, 14e9), None);
        assert_eq!(lies(f64::MAX, 0.0, 0.0), None);
    }

    /// On a full RX 5700 XT, nine times in the logs: the heap at 11 GB/s, the card's memory at 15 to 36, the PC's near 0.
    #[test]
    fn a_bus_that_stands_still_does_not_make_a_heap_the_cards() {
        // What was said of it, and what is.
        assert_eq!(lies(11e9, 22e9, 0.3e9), Some(true));
        let mut bus = Bus(14e9);
        for own in [15e9, 17e9, 18e9, 22e9, 36e9] {
            assert_eq!(bus.lies(11e9, own, 0.3e9), Err(STALLED));
            // (The bus is back, the card's clocks not yet.)
            assert_eq!(bus.lies(11e9, own, 14e9), Err(ALIKE));
        }
        assert_eq!(bus.lies(13e9, 200e9, 14e9), Ok(false));
        // As a run's first answer, with nothing to hold it against: asked again.
        let mut bus = Bus::default();
        assert_eq!(bus.lies(11e9, 22e9, 0.3e9), Err(UNKNOWN));
        assert_eq!(bus.lies(13e9, 200e9, 14e9), Ok(false));
        assert_eq!(bus.lies(11e9, 22e9, 0.3e9), Err(STALLED));
    }

    #[test]
    fn every_bus_is_held_against_itself() {
        // An RX 5700 XT behind PCIe 3 x16, its clocks down and up; the last with the PC's memory a little slow.
        let mut bus = Bus::default();
        assert_eq!(bus.lies(139e9, 143e9, 13e9), Err(UNKNOWN));
        for (heap, own, pcs) in [(141e9, 46e9, 14e9), (108e9, 49e9, 13e9), (199e9, 202e9, 13e9), (142e9, 47e9, 8e9)] {
            assert_eq!(bus.lies(heap, own, pcs), Ok(true));
        }
        assert_eq!(bus.lies(12e9, 109e9, 14e9), Ok(false));
        // Four lanes of PCIe 3, and a card of a quarter of that one's memory speed: its clocks up and down.
        let mut bus = Bus::default();
        assert_eq!(bus.lies(45e9, 45e9, 3.3e9), Err(UNKNOWN));
        for (heap, own, on_card) in [(45e9, 45e9, true), (3.2e9, 45e9, false), (30e9, 13e9, true), (3.2e9, 13e9, false)] {
            assert_eq!(bus.lies(heap, own, 3.4e9), Ok(on_card));
        }
        // Two known ones read alike say nothing of the bus.
        let mut bus = Bus::default();
        assert_eq!(bus.lies(16e9, 17e9, 14e9), Err(ALIKE));
        assert_eq!(bus.0, 0.0);
    }

    #[test]
    fn a_heap_is_made_once_unless_a_test_asks_for_more() {
        assert_eq!([None, Some(""), Some("0"), Some("4"), Some("x"), Some("1"), Some(" 3 ")].map(makes_of), [1, 1, 1, 1, 1, 1, 3]);
    }

    #[test]
    fn a_misplaced_pool_is_made_again_beside_itself_while_there_is_room() {
        let ms = Duration::from_millis;
        // The first pool of a start: three in all within 5 s. As seen: 870 MB, 2,177 of 7,382 MB in use.
        assert!(fits_beside(7382 * MB, 2177 * MB, 870 * MB));
        assert_eq!([(1, 300), (2, 4999)].map(|(n, t)| mend(n, ms(t), true, true, 1)), [Mend::Beside; 2]);
        assert_eq!([(3, 900), (2, 5000)].map(|(n, t)| mend(n, ms(t), true, true, 1)), [Mend::Keep; 2]);
        assert_eq!([(1, 4999), (2, 3749), (2, 3750)].map(|(n, t)| mend_rest(n, ms(t), true)), [Some(ms(0)), Some(ms(1250)), None]);
        assert_eq!([(1, 799), (2, 599), (2, 600)].map(|(n, t)| mend_rest(n, ms(t), false)), [Some(ms(0)), Some(ms(200)), None]);
        // At a reset, in play: under a second.
        assert_eq!([300, 799, 800].map(|t| mend(2, ms(t), true, false, 1)), [Mend::Beside, Mend::Beside, Mend::Keep]);
        // A full card: as before, once, or as often as a test asks.
        assert!(!fits_beside(6969 * MB, 5906 * MB, 1138 * MB) && !fits_beside(0, 0, MB));
        assert_eq!(mend(1, ms(60), false, true, 1), Mend::Keep);
        assert_eq!([1, 2, 3].map(|n| mend(n, ms(60), false, false, 3)), [Mend::After, Mend::After, Mend::Keep]);
    }

    /// The start of 30 December: no reset before it, a quick menu for minutes, then a world at 230 ms.
    #[test]
    fn a_first_pool_in_the_pcs_memory_is_seated_when_the_world_comes() {
        let (mut w, t) = (Watch::NEW, Instant::now());
        let at = |s: u64| t + Duration::from_secs(s);
        let frames = |w: &mut Watch, us| (0..15).for_each(|_| w.frame(us));
        w.placed(t, Some(false));
        frames(&mut w, 17_000);
        for s in 1..200 {
            assert!(w.due(at(s)));
            assert!(matches!(w.looked(at(s), false), Act::Nothing | Act::Say), "{s}");
        }
        frames(&mut w, 230_000);
        assert_eq!([200, 201].map(|s| w.looked(at(s), false)), [Act::Nothing, Act::Seat]);
        // It did not help: again after 10 s and after 20 more, then no more.
        for (seated, next) in [(202, 212), (215, 235)] {
            w.seated(at(seated), Some(false));
            frames(&mut w, 230_000);
            assert!(!w.due(at(next - 1)) && w.due(at(next)));
            assert_ne!(w.looked(at(next), false), Act::Seat);
            assert_eq!(w.looked(at(next + 1), false), Act::Seat);
        }
        w.seated(at(240), Some(false));
        frames(&mut w, 230_000);
        assert!((270..300).all(|s| w.looked(at(s), false) != Act::Seat));
        assert!(!w.due(at(400)));
    }

    #[test]
    fn a_pool_that_came_to_the_card_is_not_moved_for_long_frames() {
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        let mut w = Watch::NEW;
        w.placed(t, Some(true));
        w.placed(t, None);
        assert!(!w.due(at(100)));
        w.placed(t, Some(false));
        w.seated(at(5), Some(true));
        (0..15).for_each(|_| w.frame(230_000));
        assert!((6..60).all(|s| w.looked(at(s), false) != Act::Seat));
        // A reset makes a new one: what was known of the old counts no more.
        w.placed(t, Some(false));
        w.reset(at(70));
        assert!(!w.misplaced);
    }

    #[test]
    fn a_blind_check_moves_nothing_unless_frames_are_slow() {
        let at = |t: Instant, s: u64| t + Duration::from_secs(s);
        let (mut w, t) = watch(42_000);
        (0..15).for_each(|_| w.frame(52_000));
        assert!((1..60).all(|s| w.looked(at(t, s), true) != Act::Seat));
        let (mut w, t) = watch(42_000);
        let mut seats = 0;
        for s in 1..60 {
            (0..15).for_each(|_| w.frame(282_000));
            if w.looked(at(t, s), true) == Act::Seat {
                w.seated(at(t, s), None);
                seats += 1;
            }
        }
        assert_eq!(seats, 1);
    }

    fn watch(before_us: u32) -> (Watch, Instant) {
        let (mut w, t) = (Watch::NEW, Instant::now());
        (0..20).for_each(|_| w.frame(before_us));
        w.reset(t);
        (w, t)
    }

    #[test]
    fn slow_frames_seat_the_pool_at_the_second_look_and_the_looks_end() {
        let (mut w, t) = watch(42_000);
        let at = |s: u64| t + Duration::from_secs(s);
        let frames = |w: &mut Watch, us| (0..15).for_each(|_| w.frame(us));
        assert!(!w.due(t) && w.due(at(1)));
        frames(&mut w, 282_000);
        assert_eq!(w.looked(at(1), true), Act::Nothing);
        assert_eq!(w.looked(at(2), true), Act::Seat);
        w.seated(at(3), Some(true));
        // It is good then, and said once.
        frames(&mut w, 42_000);
        let acts: Vec<Act> = (4..12).map(|s| w.looked(at(s), true)).collect();
        assert_eq!(acts.iter().filter(|&&a| a == Act::Say).count(), 1);
        assert!(!acts.contains(&Act::Seat) && w.good);
        w.looked(at(61), true);
        assert!(!w.due(at(100)));
    }

    #[test]
    fn frames_far_longer_than_before_count_on_a_full_card_alone() {
        let (mut w, t) = watch(42_000);
        let at = |s: u64| t + Duration::from_secs(s);
        (0..5).for_each(|_| w.frame(282_000));
        // With room on the card it is said, once, and nothing moved.
        assert_eq!(w.looked(at(1), false), Act::Nothing);
        assert_eq!(w.looked(at(2), false), Act::Doubt);
        assert_eq!(w.looked(at(3), true), Act::Nothing);
        assert_eq!(w.looked(at(4), true), Act::Seat);
        w.seated(at(4), Some(true));
        // With the pool on the card it is tried once.
        (0..5).for_each(|_| w.frame(282_000));
        assert!((5..30).all(|s| w.looked(at(s), true) != Act::Seat));
        // A setting that costs a fifth more is no fault.
        let (mut w, t) = watch(42_000);
        (0..15).for_each(|_| w.frame(52_000));
        assert_eq!(w.looked(t + LOOK_EVERY, true), Act::Nothing);
        assert_eq!(w.looked(t + LOOK_EVERY * 2, true), Act::Nothing);
        assert!(w.good);
    }

    #[test]
    fn slow_frames_on_a_card_with_room_are_said_once_and_move_nothing() {
        let (mut w, t) = watch(42_000);
        let acts: Vec<Act> = (1..60u64)
            .map(|s| {
                (0..15).for_each(|_| w.frame(282_000));
                w.looked(t + Duration::from_secs(s), false)
            })
            .collect();
        let of = |act| acts.iter().filter(|&&a| a == act).count();
        assert_eq!([Act::Doubt, Act::Say, Act::Seat].map(of), [1, 1, 0]);
    }

    #[test]
    fn seating_is_tried_again_only_where_the_pool_stayed_away() {
        let seats = |left: Option<bool>| {
            let (mut w, t) = watch(42_000);
            (1..60u64)
                .filter(|&s| {
                    let now = t + Duration::from_secs(s);
                    (0..15).for_each(|_| w.frame(282_000));
                    let seat = w.looked(now, true) == Act::Seat;
                    if seat {
                        w.seated(now, left);
                    }
                    seat
                })
                .count()
        };
        assert_eq!([Some(false), None, Some(true)].map(seats), [SEATS as usize, 1, 1]);
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;

    /// Evicted heaps are resident again, and the gate open, after the way a submission goes.
    #[test]
    #[ignore = "a test of the card and its driver"]
    fn a_submission_finds_evicted_heaps_resident() {
        let host = crate::host::host().expect("a host device");
        assert!(send_away(&host.device, (0..4).map(|_| heap(host, 64)).collect()));
        assert!(ANY_AWAY.load(Ordering::Acquire));
        drop(entering());
        assert!(!ANY_AWAY.load(Ordering::Acquire) && lock(&AWAY).is_empty());
    }

    fn desc(mb: u64) -> D3D12_HEAP_DESC {
        D3D12_HEAP_DESC {
            SizeInBytes: mb * MB,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 65536,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        }
    }

    fn heap(host: &Host, mb: u64) -> ID3D12Heap {
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        unsafe { host.device.CreateHeap(&desc(mb), &mut heap) }.unwrap();
        heap.unwrap()
    }

    /// The pool goes while the check's list has not run: its heaps stay until it has.
    #[test]
    fn a_pool_the_check_still_reads_is_let_go_after_it() {
        let Some(host) = crate::host::host() else {
            eprintln!("no host GPU; skipped");
            return;
        };
        let Some(probe) = Probe::new(host) else {
            eprintln!("no probe; skipped");
            return;
        };
        // SAFETY: plain creation; a queue of the probe's own, let go on below.
        let gate: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        // SAFETY: a live queue and fence.
        unsafe { probe.queue.Wait(&gate, 1) }.unwrap();
        let mut state =
            State { pool: vec![Seat::new(host, heap(host, 16))], read: Vec::new(), probe: Some(probe), watch: Watch::NEW, in_play: None };
        let State { pool, probe, .. } = &mut state;
        probe.as_mut().unwrap().send(pool);
        state.let_pool_go(Duration::from_millis(1));
        state.let_read_go();
        assert_eq!((state.pool.len(), state.read.len()), (0, 1));
        // SAFETY: a live fence.
        unsafe { gate.Signal(1) }.unwrap();
        assert!(state.probe.as_ref().unwrap().wait(Duration::from_secs(20)));
        state.let_read_go();
        assert!(state.read.is_empty());
    }

    /// The check on a card with room: right after a rest, awake, and with its own buffers in the PC's
    /// memory (where it must say that it cannot tell, of either memory).
    #[test]
    #[ignore = "a test of the card and its driver"]
    fn a_blind_check_says_so() {
        let host = crate::host::host().expect("a host device");
        let pool = Seat::new(host, heap(host, 256));
        let pool = std::slice::from_ref(&pool);
        let mut probe = Probe::new(host).unwrap();
        for rest in [0, 1000, 2000, 5000] {
            std::thread::sleep(Duration::from_millis(rest));
            for n in 0..6 {
                let at = probe.ask(pool);
                eprintln!("after {rest} ms, {n}: {at:?}{}", probe.rates());
            }
            std::thread::sleep(Duration::from_millis(rest));
            let start = Instant::now();
            assert_eq!(probe.ask_awake(pool), Some(true));
            eprintln!("awake after {} ms{}", start.elapsed().as_millis(), probe.rates());
        }
        let pcs = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_COMBINE,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let mut blind = Probe::with(host, pcs).unwrap();
        let start = Instant::now();
        assert_eq!(blind.ask_awake(pool), None);
        eprintln!("blind, {} ms{}", start.elapsed().as_millis(), blind.rates());
    }

    /// The title's reset on a full card, without the title: a pool of 1,078 MB in use beside heaps
    /// that fill the card goes, one of 1,138 MB is made at once, all is used, and so back and
    /// forth. `SEAT_WAY`: `plain` as before (the fault: the larger pool lies in the PC's memory),
    /// `seat` as now, `new` as now with nothing evicted before, `again` the same with the first heap
    /// placed as before (what the check and the second making do), `cure` made as before, then
    /// [`draw_in`]. `seat`, `new` and `again` must end in the card's memory (`draw_in` fails now and then,
    /// `cure` is only told). `SEAT_OVER`: MB in use past the
    /// budget, below 0 a card with room.
    #[test]
    #[ignore = "fills the card's memory for some seconds, and as much of the PC's commit"]
    fn a_pool_made_on_a_full_card_lies_in_the_cards_memory() {
        let host = crate::host::host().expect("a host device");
        let own = || host.video_memory_groups().unwrap()[0];
        let set = |name: &str, or: i64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        let (rounds, over) = (set("SEAT_ROUNDS", 6), set("SEAT_OVER", 300));
        let ways = std::env::var("SEAT_WAY").unwrap_or("seat new again cure".into());
        let fill = own()[0].saturating_add_signed(over * MB as i64);
        let needs = fill - own()[1] + 3000 * MB;
        if crate::commitmem::left() < needs {
            eprintln!("{} MB of commit left, {} MB wanted: skipped", crate::commitmem::left() / MB, needs / MB);
            return;
        }
        let mut probe = Probe::new(host).unwrap();
        let plain = |mb: u64| {
            let heap = heap(host, mb);
            crate::poolheap::rank(host, &heap, D3D12_RESIDENCY_PRIORITY_HIGH);
            Seat::new(host, heap)
        };
        let mut pool = plain(1078);
        let mut cold: Vec<ID3D12Heap> = Vec::new();
        while own()[1] + 128 * MB < fill {
            cold.push(heap(host, 128));
        }
        let all: Vec<Seat> = cold.iter().cloned().map(|h| Seat::new(host, h)).collect();
        eprintln!("{} of {} MB in use", own()[1] / MB, own()[0] / MB);
        let firsts = std::cell::Cell::new(0);
        let mut bad = 0;
        for way in ways.split_whitespace() {
            for round in 0..rounds {
                // All of it is read, as frames do: memory never used takes no room on the card.
                let read = |probe: &mut Probe| all.chunks(HEAPS).for_each(|c| {
                    probe.ask(c);
                });
                read(&mut probe);
                probe.ask(std::slice::from_ref(&pool));
                let mb = if bytes(std::slice::from_ref(&pool.heap)) == 1078 * MB { 1138 } else { 1078 };
                let start = Instant::now();
                drop(pool);
                if matches!(way, "seat" | "new" | "again") {
                    if way == "seat" {
                        assert!(send_away(&host.device, cold[..8].to_vec()));
                    }
                    let heap = make_seated(host, &desc(mb), true, way != "again", 3, &|| {
                        firsts.set(firsts.get() + 1);
                        cold[..8].to_vec()
                    });
                    let heap = heap.unwrap();
                    lock(&STATE).pool.clear();
                    pool = Seat::new(host, heap);
                    drop(entering());
                } else {
                    pool = plain(mb);
                }
                let made = probe.ask_awake(std::slice::from_ref(&pool));
                let ms = start.elapsed().as_millis();
                let mut cured = None;
                if way == "cure" && made == Some(false) {
                    // (As the layer ranks it now.)
                    crate::poolheap::stay_on_card(host, &pool.heap);
                    assert!(send_away(&host.device, cold[..8].to_vec()));
                    cured = draw_in(std::slice::from_ref(&pool), &mut probe);
                    drop(entering());
                }
                read(&mut probe);
                let end = probe.ask_awake(std::slice::from_ref(&pool));
                eprintln!("{way} {round}: {mb} MB on the card {made:?} after {ms} ms, moved in {cured:?}, in the end {end:?}{}", probe.rates());
                bad += u32::from(!matches!(way, "plain" | "cure") && end != Some(true));
            }
        }
        eprintln!("{} first heaps lay in the PC's memory and were made again", firsts.get());
        assert_eq!(bad, 0);
    }

    /// The check's list has run: only then may what it reads go. Where it has not after 30 s the test ends
    /// here, with nothing let go by us (no value of ours is dropped by an exit).
    fn has_run(probe: &Probe) {
        if !probe.wait(Duration::from_secs(30)) {
            eprintln!("the check's list has not run after 30 s: the test ends, FAILED, with all its memory left as it is");
            std::process::exit(1);
        }
    }

    /// Whether a test may fill a card of this budget and `dedicated` bytes (a large card's budget is small while
    /// others use it): a small one alone. On 32 GB it would take as much of the PC's commit.
    fn may_be_filled(budget: u64, dedicated: u64) -> bool {
        budget != 0 && budget.max(dedicated) < crate::cardmem::SMALL_CARD
    }

    #[test]
    fn only_a_small_card_is_filled() {
        let gb = |budget: u64, dedicated: u64| may_be_filled(budget << 30, dedicated << 30);
        assert!(gb(5, 6) && gb(7, 8) && gb(7, 0));
        assert!(!gb(0, 8) && !gb(10, 0) && !gb(31, 32) && !gb(7, 32));
    }

    /// The title's reset among other render targets, without the title: `parts` times a heap of 32 MB of
    /// rank `targets`, as those have memory of their own, and one of 64 MB that Windows may move, so that the first
    /// lie scattered with no more than 64 MB between two. A pool goes, one of the other size of `sizes` is
    /// made as in the game with the movable heaps evicted, all is used, `rounds` times. Those not on the card at their
    /// first make, and those not there in the end.
    fn made_among(host: &Host, targets: D3D12_RESIDENCY_PRIORITY, parts: usize, sizes: [u64; 2], rounds: usize) -> (u32, u32) {
        let mut probe = Probe::new(host).unwrap();
        let mut make = |mb: u64, evicted: &[ID3D12Heap]| {
            let again = std::cell::Cell::new(0);
            let heap = make_seated(host, &desc(mb), true, true, 3, &|| {
                again.set(again.get() + 1);
                evicted.to_vec()
            });
            let mut state = lock(&STATE);
            state.probe.iter().for_each(has_run);
            state.pool.clear();
            (Seat::new(host, heap.unwrap()), again.get())
        };
        let (mut pool, _) = make(sizes[0], &[]);
        let (mut all, mut cold) = (Vec::new(), Vec::new());
        for _ in 0..parts {
            let target = heap(host, 32);
            crate::poolheap::rank(host, &target, targets);
            all.push(Seat::new(host, target));
            cold.push(heap(host, 64));
            all.push(Seat::new(host, cold[cold.len() - 1].clone()));
        }
        // (As much as a reset in play evicts, or all there is.)
        let evicted = &cold[..cold.len().min(22)];
        let (mut first, mut bad) = (0, 0);
        for round in 0..rounds {
            // All of it is read, as frames do: memory never used takes no room on the card.
            all.chunks(HEAPS).for_each(|c| {
                probe.ask(c);
            });
            probe.ask(std::slice::from_ref(&pool));
            has_run(&probe);
            drop(pool);
            assert!(send_away(&host.device, evicted.to_vec()));
            let mb = sizes[(round + 1) % 2];
            let (made, again) = make(mb, evicted);
            pool = made;
            drop(entering());
            let at = probe.ask_awake(std::slice::from_ref(&pool));
            has_run(&probe);
            eprintln!("{round}: {mb} MB, made again: {}, in the end on the card: {at:?}{}", again != 0, probe.rates());
            first += u32::from(again != 0);
            bad += u32::from(at != Some(true));
        }
        // SAFETY: a plain query.
        assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
        (first, bad)
    }

    /// [`made_among`] on a full card, a third of it render targets outside the pool. `SEAT_TARGETS`: `high`, their
    /// rank below the pool (`LARP_TARGETS_BELOW_POOL=1`), which must find every pool on the card at its
    /// first make; `maximum`, ranked as the pool (`0`), which is expected to fail. After icyFri's test.
    #[test]
    #[ignore = "fills the card's memory for some seconds, and as much of the PC's commit: not on a PC in use"]
    fn a_pool_finds_room_among_scattered_targets_on_a_full_card() {
        let host = crate::host::host().expect("a host device");
        let targets = match std::env::var("SEAT_TARGETS").as_deref() {
            Ok("maximum") => D3D12_RESIDENCY_PRIORITY_MAXIMUM,
            Ok("high") | Err(_) => D3D12_RESIDENCY_PRIORITY_HIGH,
            Ok(other) => panic!("SEAT_TARGETS is high or maximum, not {other}"),
        };
        let set = |name: &str, or: i64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
        let [budget, used, ..] = host.video_memory_groups().unwrap()[0];
        let dedicated = host.caps.dedicated_memory;
        assert!(
            may_be_filled(budget, dedicated),
            "refused: a card of {} MB with a budget of {} MB, and this fills it: only under 10 GiB",
            dedicated / MB,
            budget / MB
        );
        let sizes = [1078, 1138];
        let room = budget.saturating_add_signed(set("SEAT_OVER", 300) * MB as i64).saturating_sub(used + sizes[0] * MB);
        let needs = room + 3000 * MB;
        // (Not a pass: nothing was tested.)
        assert!(crate::commitmem::left() >= needs, "refused: {} MB of commit left, {} MB wanted", crate::commitmem::left() / MB, needs / MB);
        let parts = (room / (96 * MB)) as usize;
        eprintln!("{parts} render targets of 32 MB at rank {:#x} in a budget of {} MB", targets.0, budget / MB);
        assert_eq!(made_among(host, targets, parts, sizes, set("SEAT_ROUNDS", 12) as usize), (0, 0));
    }

    /// The same steps small, on the software device: that they run and lose no device. (Where memory lies
    /// it cannot tell.)
    #[test]
    #[ignore = "the software device: LARP_WARP=1; run alone"]
    fn pools_are_made_among_targets_of_either_rank() {
        let _one = crate::softdevice::one();
        assert_eq!(std::env::var("LARP_WARP").as_deref(), Ok("1"));
        let host = crate::host::host().expect("a host device");
        for targets in [D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_MAXIMUM] {
            made_among(host, targets, 3, [48, 56], 4);
        }
        // The line of a minute after a reset, with a pool there and with none.
        let seat = Seat::new(host, heap(host, 48));
        lock(&STATE).pool.push(seat);
        lock(&STATE).probe = Probe::new(host);
        said_in_play(host);
        lock(&STATE).pool.clear();
        said_in_play(host);
        assert!(!ANY_AWAY.load(Ordering::Acquire));
        // SAFETY: a plain query.
        assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    }

    /// The check's own objects let go as soon as its last list has run, as they were a minute after a
    /// frame reset, while other queues of the device have work: on an RX 5700 XT the card was lost
    /// within a second of it, with a page fault inside a buffer that had gone. `SEAT_SECONDS` (10) for each of `SEAT_GO`: `all`
    /// (all of it at once), `queue` (its queue and list alone), `buffers` (its buffers alone), `none`.
    #[test]
    #[ignore = "a test of the card and its driver: some seconds of full work"]
    fn the_card_stays_as_a_check_is_let_go() {
        let host = crate::host::host().expect("a host device");
        let d = &host.device;
        let seconds = std::env::var("SEAT_SECONDS").ok().and_then(|v| v.parse().ok()).unwrap_or(10u64);
        let ways = std::env::var("SEAT_GO").unwrap_or("none all queue buffers".into());
        let pool = Seat::new(host, heap(host, 256));
        let from = Seat::new(host, heap(host, 256));
        let (from, to) = (from.over.clone().unwrap(), Seat::new(host, heap(host, 256)));
        let to = to.over.clone().unwrap();
        const AHEAD: u64 = 11;
        // SAFETY: plain creations; every list is waited for before its allocator is used again.
        unsafe {
            for way in ways.split_whitespace() {
                let stop = AtomicBool::new(false);
                let went = std::thread::scope(|s| {
                    // Two queues with lists waiting, as the title's and frame generation's.
                    for kind in [D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_LIST_TYPE_COMPUTE] {
                        let (stop, from, to) = (&stop, from.clone(), to.clone());
                        s.spawn(move || {
                            let queue: ID3D12CommandQueue =
                                d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }).unwrap();
                            let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
                            let lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList)> = (0..AHEAD)
                                .map(|_| {
                                    let alloc: ID3D12CommandAllocator = d.CreateCommandAllocator(kind).unwrap();
                                    let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, kind, &alloc, None).unwrap();
                                    list.Close().unwrap();
                                    (alloc, list)
                                })
                                .collect();
                            let mut value = 0u64;
                            while !stop.load(Ordering::Relaxed) && d.GetDeviceRemovedReason().is_ok() {
                                value += 1;
                                while fence.GetCompletedValue() + AHEAD < value {
                                    std::thread::yield_now();
                                }
                                let (alloc, list) = &lists[(value % AHEAD) as usize];
                                if alloc.Reset().is_err() || list.Reset(alloc, None).is_err() {
                                    break;
                                }
                                for k in 0..40u64 {
                                    list.CopyBufferRegion(&to, (k * 7919 % 60) * 4 * MB, &from, ((k + value) * 104_729 % 60) * 4 * MB, 4 * MB);
                                }
                                if list.Close().is_err() {
                                    break;
                                }
                                queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
                                let _ = queue.Signal(&fence, value);
                            }
                            while fence.GetCompletedValue() < value {
                                std::thread::yield_now();
                            }
                        });
                    }
                    let (start, mut went) = (Instant::now(), 0u32);
                    while start.elapsed() < Duration::from_secs(seconds) && d.GetDeviceRemovedReason().is_ok() {
                        let Some(mut probe) = Probe::new(host) else { break };
                        for _ in 0..1 + went % 3 {
                            probe.ask(std::slice::from_ref(&pool));
                        }
                        probe.send(std::slice::from_ref(&pool));
                        while !probe.wait(Duration::ZERO) {
                            std::thread::yield_now();
                        }
                        match way {
                            "all" => drop(probe),
                            // (Kept for the run otherwise, some of them: the memory is the card's.)
                            "queue" => std::mem::forget((probe.back.clone(), probe.to.clone(), probe.own.clone(), probe.pcs.clone())),
                            "buffers" => std::mem::forget((probe.queue.clone(), probe.allocator.clone(), probe.list.clone(), probe.fence.clone(), probe.times.clone())),
                            _ => {
                                while start.elapsed() < Duration::from_secs(seconds) && d.GetDeviceRemovedReason().is_ok() {
                                    probe.ask(std::slice::from_ref(&pool));
                                    went += 1;
                                }
                            }
                        }
                        went += 1;
                        if matches!(way, "queue" | "buffers") && went >= 100 {
                            break;
                        }
                    }
                    stop.store(true, Ordering::Relaxed);
                    went
                });
                eprintln!("{way}: {went} checks let go, the card: {:?}", d.GetDeviceRemovedReason());
                assert!(d.GetDeviceRemovedReason().is_ok(), "lost with {way} after {went}{}", host.removal_data(&[]));
            }
        }
    }
}

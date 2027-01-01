//! The title's alias pool on the host: its resources' host copies share
//! memory where the title has them share physical pages.
//!
//! The title's render targets, the other textures its passes write and its
//! pass-lifetime buffers lie in one reservation, the alias pool, whose
//! address pages show few physical pages: resources whose passes do not
//! overlap are given the same pages.
//! A drive as a Series S had 1,739 MiB of addresses over 360 MiB of pages.
//! A host copy of memory of its own for each resource holds what the
//! addresses come to, not what the pages do: 1,072 MiB for the 530
//! resources used in one run, 1,645 for all 644.
//!
//! Here the pool's resources are placed in one heap, and two of them
//! overlap in it only if the title has them share a physical page. That
//! restriction is what makes the title's own records enough: the title
//! takes a resource into use by a barrier from the undefined layout, with
//! the discard flag or a clear behind it for a texture, and at that barrier
//! puts every resource that shares a page with it back to undefined
//! (`crate::barriers` passes them unchanged), which is what D3D12 asks of
//! resources that share memory. Two resources the title does not have
//! share get no such barriers between them, however far apart their passes
//! are, so they never overlap here. The title's pages cannot be followed
//! page by page: it gives a resource pages that are not next to each
//! other, and a placed resource is one range of its heap. So the layer
//! packs them itself under the restriction, which came to 387 MiB for
//! those 530 resources and 476 for the 644.
//!
//! **The members** are the title's objects at addresses in the pool
//! ([`member`], at `crate::resource` `create_at_address`; [`gone`] at their
//! end). The title places the pool and creates every object of it before
//! any is used, at start-up and again at a frame reset, where it frees the
//! reservation and takes a new one.
//!
//! **The layout** of a reservation is made at the first host copy asked
//! for in it ([`texture`], [`buffer`]): each member's size and alignment
//! from the device, the physical pages under it from `larp_hle`
//! (`crate::regions::pool_pages`), the members packed each at the lowest
//! offset where everything it would overlap shares a page with it, in the
//! best of several orders ([`packing::pack`]), and a heap of what that comes
//! to. That is well above the pages: the title gives a member the next free
//! pages after the last it gave, all round the pool, so most members whose
//! passes are apart have no page in common and may not overlap here. A host whose heaps hold one kind
//! of resource gets a heap for targets, one for other textures and one for
//! buffers. A member made after the layout, or whose description is not
//! the one laid out, gets memory of its own as before (counted).
//!
//! **One member shares with none**: the copy of the scene the title makes for
//! what is seen through water and glass. Its water reads that of the frame
//! before, past the end of the life the title gives it. On the console only
//! those of its pages that another member takes meanwhile are other bytes by
//! then, here the whole overlap, and its texels lie elsewhere in memory. Other
//! projects saw it as coloured dots along waterlines and as blue water, on one
//! card also where the title shares all of the pages (clancy-larp e5167c56 and
//! adae0edb, vodka-rdna 56eaa08). They keep every R11G11B10 texture apart, 60 of
//! them; this one is told by what it is ([`read_next_frame`]) and costs its own
//! size. `LARP_ALIAS_OWN=0`: it overlaps as the others do.
//!
//! A placed resource holds its heap (private data), so a layout whose
//! reservation the title freed is dropped here and its heap goes with the
//! last resource in it.
//!
//! **The title's frame reset** (a change of the upscaler, its mode, the
//! TAA or motion blur in the layer's menu) places the pool again: the title
//! releases every object of it and makes them anew in the next
//! reservation. The host copies of the earlier placement then stay only
//! where something of the layer's still holds them, and with them that
//! placement's heap: 600 MB on a Series S drive. One holder outlives the
//! rest. A title slot of the shader-visible view heap holds the host
//! resource it shows until the title writes the slot again
//! (`crate::descriptor::host` `HostHeap`'s `kept`: a stale slot a shader
//! still reads must not be a freed resource), and the title does not write
//! again every slot it gave views of the first placement's textures. On an
//! 8 GB card (RX 5700 XT) that heap put the card's use 500 MB past its
//! budget, for the rest of the run. So once the title
//! has released every object of the earlier placements, the slots that
//! still show those copies are made null ([`let_go_stale`]): a shader that
//! reads one reads nothing, where the console reads stale memory.
//!
//! That is done as the title reserves the next pool ([`pool_reserved`]). In
//! a reset the title waits for its frames, releases the pool's objects, runs
//! the callbacks that make its other targets again, and only then reserves
//! the pool. A host copy is made at its first use, so at that moment the
//! earlier copies are all of no use and none of the new ones is made. Let go
//! there, the two never lie on the card together: done up to a second of
//! frames later, as it was, both did, 8.2 to 9.3 GB in use on a card of 8.
//! The targets outside the pool that the reset released go the same way
//! ([`ENDED`]). What the title has not released by then waits for
//! [`let_go_stale`].
//!
//! The slots are not the only holders, and one copy is enough to keep a heap.
//! The others let go by counts of frames or at their next use, which on a
//! full card is a trap: two pools stood on one of 8 GB, the system moved
//! memory at every frame, a frame took 280 ms for it, and the 45 or so frames
//! to the last holder's turn took 14 s. So all of them let go here
//! ([`let_go_of`]):
//! - the staged views tables name (`crate::descriptor::stage`), swept a
//!   quarter every fourth frame, and each thread's set of views of per-frame
//!   memory, kept to its next frame;
//! - host lists that ran, which kept the copies their card copies wrote until
//!   their next submission, a turn of the title's ring of lists away
//!   (`crate::host::HostList`: now given back as the list is), and those the
//!   thread that gives lists back had not come to
//!   (`crate::host::landed_let_go`), with the lists sent ahead of
//!   submissions;
//! - the pass over the buffer views shaders pick by index (`crate::draw`), to
//!   its next run, and copies numbered for shaders that read by address
//!   (`crate::memory`).
//!
//! None of it frees what the card may still read. The submissions sent have
//! landed ([`pool_reserved`] settles them first); a view that ends goes only
//! when no list recorded before is still to run (the order of lists), a copy
//! only when the submissions running at that moment have finished
//! (`crate::host::retire`), and a list the title recorded and has not
//! submitted holds what it names itself. What stays for one of these goes
//! with it, by the card's fence.
//!
//! An earlier heap is also of use: the new placement's
//! copies go into the heap of any earlier one, where one is of
//! its size ([`best`]): nothing the title has lies in them any more, and the
//! card is done with all of it. One that does not serve is let go before a
//! new one is made ([`Making::fill`]). Of the last placement's alone, a run of
//! changes that make the pool larger and smaller in turn left a heap a
//! change behind: 9.5 GB of them after 150.
//!
//! **A heap the host refuses** for want of memory is not given up for the
//! placement at once: every member would then ask for memory of its own, 2.5
//! GB in one run where the heap was 0.9, just when there is least. The
//! caches are let go (`crate::shortmem`), an earlier heap of any larger size
//! is taken, and else the ask is made again for a second, with the earlier
//! heaps that do not serve let go. All that with [`STATE`] let go: a thread
//! that ends an object, and the look once a second, take it. A thread that
//! asks for a place meanwhile waits for the outcome ([`ASKED`]), also for a
//! bounded time, as its copy made on its own would be more memory asked for.
//! What gives memory back (the thread that lands submissions, the one that
//! cuts the caches) waits for neither.
//!
//! Refused still, the members are not made one by one either: that asked for
//! up to 1.65 GB more than the heap, of a PC that had less than the heap. They
//! have no copy yet ([`Answer::Later`]), as any texture there is no memory for:
//! what draws into them or reads them shows nothing, so the picture is black
//! or lacks most of what is in it, and the notice of the memory tells why
//! (`crate::pipeline::notice`). The heap is asked for again, once each
//! [`EACH`], by who next wants a copy, without a wait. Once it is there the
//! title is asked for one more frame reset ([`Remade`]). A texture the title's
//! CPU reads by address is the exception ([`alone`]): the game cannot go on
//! without it. `LARP_POOL_INSIST=0`: each member gets memory of its own.
//!
//! With `LARP_POOL_USED` a member that no play here has used has no place in the
//! heap ([`used`]).
//!
//! Sharing is for a card that has no room for a host copy each
//! (`crate::cardmem::share_pool`); with room, nothing here is used.
//!
//! Lock order: [`STATE`] is taken under a texture's own lock
//! (`crate::resource` `hosted`); a buffer's copy asks for its place with no
//! lock of `crate::shadow`'s held. Under it only the reservations' lock
//! (`crate::regions`) is taken, and `larp_hle`'s table of pages is
//! asked without waiting for it. A place is fixed per member and nothing
//! is reserved by asking: a copy made and let go unused (another thread's
//! was stored first) leaves nothing behind.

mod packing;
pub(crate) mod used;

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::core::Interface;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_FLAGS, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESIDENCY_PRIORITY, D3D12_RESIDENCY_PRIORITY_HIGH, D3D12_RESIDENCY_PRIORITY_MAXIMUM, D3D12_RESOURCE_HEAP_TIER_2,
    ID3D12Heap, ID3D12Resource,
};

const PAGE: usize = 64 << 10;

/// A title object at an address of the pool.
struct Member {
    /// The object (several may be made at one address; the last is the
    /// member).
    object: usize,
    /// The end of its title memory.
    end: usize,
    /// Its host copy's description (a buffer's: its bytes on 64 KiB), and
    /// the formats a texture's host copy is made castable to
    /// (`crate::formatviews::casts_for`).
    desc: D3D12_RESOURCE_DESC,
    casts: Box<[u32]>,
}

/// Where a member's host copy lies.
struct Place {
    heap: usize,
    offset: u64,
    desc: D3D12_RESOURCE_DESC,
}

/// A reservation's layout.
struct Layout {
    range: (usize, usize),
    /// Which placement of the pool it is of
    /// (`crate::regions::pool_placements`).
    placement: u64,
    heaps: Vec<ID3D12Heap>,
    places: HashMap<usize, Place>,
    /// With `LARP_POOL_USED`: its name, and every member's number, kind and size by address.
    named: Option<(String, HashMap<usize, (u32, u64, u64)>)>,
}

#[derive(Default)]
struct State {
    /// By address.
    members: BTreeMap<usize, Member>,
    /// How often `members` changed.
    changes: u64,
    remade: Remade,
    /// Every member by object, also one a later member at its address took
    /// the place of in `members`: the placement it was made in
    /// (`crate::regions::pool_placements`), until it ends.
    objects: HashMap<usize, u64>,
    layouts: Vec<Layout>,
    /// Reservations (with their placement) no heap could be made for: not
    /// tried again.
    refused: Vec<(usize, usize, u64)>,
    /// Reservations (as `refused`) the host has no memory for now.
    later: Vec<((usize, usize, u64), Later)>,
    /// Reservations (as `refused`) a thread asks the host again for a heap
    /// of, with the lock let go.
    asking: Vec<(usize, usize, u64)>,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// A reservation left [`State::asking`].
static ASKED: std::sync::Condvar = std::sync::Condvar::new();

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

// Since the start.
const LAID_OUT: usize = 0;
const PLACED_TEXTURES: usize = 1;
const PLACED_BUFFERS: usize = 2;
/// A host copy asked for at a pool address that the layout does not have
/// (made after it), and one whose description is not the one laid out.
const LATE: usize = 3;
const UNLIKE: usize = 4;
/// The pages could not be asked without waiting; a heap was refused; a
/// placement was refused (the caller then makes the copy on its own).
const BUSY: usize = 5;
const NO_HEAP: usize = 6;
const REFUSED: usize = 7;
const COUNTS: usize = 8;
static COUNT: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];
/// Of the layout made last: members, the bytes of a host copy each, the
/// heaps' bytes.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The title made `object`, of host description `desc`, at `[address,
/// end)` (a buffer's: its bytes on 64 KiB): a member, if the address is in
/// the pool.
/// `casts`: the formats a texture's host copy is made castable to.
pub(crate) fn member(object: usize, address: usize, end: usize, desc: D3D12_RESOURCE_DESC, casts: Box<[u32]>) {
    if crate::regions::pool_range_of(address).is_none() {
        return;
    }
    let mut g = state();
    let s = g.get_or_insert_with(State::default);
    s.objects.insert(object, crate::regions::pool_placements());
    s.members.insert(address, Member { object, end, desc, casts });
    s.changes += 1;
}

/// `object` at `address` ended.
pub(crate) fn gone(object: usize, address: usize) {
    let mut g = state();
    let Some(s) = g.as_mut() else { return };
    s.objects.remove(&object);
    if s.members.get(&address).is_some_and(|m| m.object == object) {
        s.members.remove(&address);
        s.changes += 1;
    }
}

/// The title's objects of the pool's placements before `placement` that
/// are still alive.
fn earlier_objects(placement: u64) -> usize {
    state().as_ref().map_or(0, |s| s.objects.values().filter(|&&p| p < placement).count())
}

/// Where a host copy is placed. A copy counts to the placement whose layout
/// it is of, for what lets an earlier one's go: the title may have placed the
/// pool anew before the copy is made.
pub(crate) struct Spot {
    pub(crate) heap: ID3D12Heap,
    pub(crate) offset: u64,
    pub(crate) placement: u64,
}

/// Where a host copy goes.
pub(crate) enum Answer {
    Placed(Spot),
    /// It is made with memory of its own.
    Own,
    /// It is not made now: the host has no memory for the pool's heap, which
    /// is asked for again (module notes).
    Later,
}

impl Answer {
    fn of(spot: Option<Spot>) -> Answer {
        spot.map_or(Answer::Own, Answer::Placed)
    }
}

/// A heap the host has no memory for, asked for again.
struct Later {
    since: Instant,
    /// Not before.
    next: Instant,
    asks: u32,
    /// The layout it is for, while the pool's members are as they were.
    kept: Option<Making>,
}

/// How often a refused heap is asked for again: more often than a texture
/// asks (`crate::resource`, once a second), so that it finds the heap there.
const EACH: Duration = Duration::from_millis(500);

impl Later {
    fn new(now: Instant) -> Later {
        Later { since: now, next: now + EACH, asks: 0, kept: None }
    }

    /// Whether it is asked for at `now`; if so not again for [`EACH`].
    fn due(&mut self, now: Instant) -> bool {
        let due = now >= self.next;
        if due {
            (self.next, self.asks) = (now + EACH, self.asks + 1);
        }
        due
    }
}

/// How many frame resets in a row are asked of the title for a heap that came
/// late ([`Remade`]).
const REMADE_MOST: u32 = 3;

/// A heap that came late finds the title run on without the pool: what it
/// wrote there once, as it made its targets, went nowhere, and it does not
/// write it again. So it is asked for one more frame reset, which makes all of
/// it anew in the heap that is there now. Not without end: a heap refused at
/// each of [`REMADE_MOST`] resets in a row is asked for one no more until there
/// is commit again ([`Owing`]).
#[derive(Default)]
struct Remade {
    in_a_row: u32,
}

impl Remade {
    /// The heap was had, `late` or as the title placed the pool: whether the
    /// title is asked for a frame reset.
    fn had(&mut self, late: bool) -> bool {
        self.in_a_row = if late { self.in_a_row + 1 } else { 0 };
        late && self.in_a_row <= REMADE_MOST
    }
}

/// A frame reset still owed to the title: what it wrote once into targets that
/// had no memory is lost, and was not asked for right away. Asked for once
/// commit is there again, [`Owing::FIRST`] after it came to be owed, twice that
/// after each one that ended in the same place; after [`Owing::MOST`] of them no
/// more until the pool has its heap in time again.
#[derive(Default)]
struct Owing {
    /// When it came to be owed.
    since: Option<Instant>,
    asked: u32,
}

impl Owing {
    const FIRST: Duration = Duration::from_secs(60);
    const MOST: u32 = 5;

    /// False if as many as may be were asked for: it is not owed.
    fn owe(&mut self, now: Instant) -> bool {
        let more = self.asked < Self::MOST;
        if more {
            self.since.get_or_insert(now);
        }
        more
    }

    /// The pool had its heap as the title placed it: nothing is lost.
    fn none(&mut self) {
        *self = Owing::default();
    }

    /// Whether the reset is asked for at `now`; `room`: commit is not short,
    /// and the pool does not wait for its heap (which asks for one itself, or
    /// comes to owe one, once it is there).
    fn due(&mut self, now: Instant, room: bool) -> bool {
        let due = room && self.since.is_some_and(|s| now.saturating_duration_since(s) >= Self::FIRST * (1 << self.asked));
        if due {
            (self.since, self.asked) = (None, self.asked + 1);
        }
        due
    }
}

static OWING: Mutex<Owing> = Mutex::new(Owing { since: None, asked: 0 });

fn owing() -> std::sync::MutexGuard<'static, Owing> {
    OWING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Once a second (`crate::hostmem::second`): the frame reset still owed
/// ([`Owing`]), once there is memory for it.
pub(crate) fn owed_reset() {
    if owing().since.is_none() {
        return;
    }
    // (Asked before [`OWING`] is held: `spot` takes that under the state's lock.)
    let room = !crate::commitmem::tight() && waits_for().is_none();
    if owing().due(Instant::now(), room) {
        let asked = crate::dlss::reset_wanted();
        tracing::warn!(
            "alias pool: there is memory again ({} MB of commit left), and what the game wrote into its targets without \
             is still lost: {}",
            crate::commitmem::left() >> 20,
            if asked { "it is asked for a frame reset" } else { "no frame reset can be asked for" }
        );
    }
}

thread_local! {
    /// Whether this thread's copies are made on their own where the heap is
    /// refused ([`alone`]).
    static ALONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `make` with its host copies on their own where the pool's heap is refused:
/// for one the title cannot go on without.
pub(crate) fn alone<R>(make: impl FnOnce() -> R) -> R {
    let was = ALONE.replace(true);
    let made = make();
    ALONE.set(was);
    made
}

/// `LARP_POOL_INSIST` (module notes).
fn insists() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_POOL_INSIST", "a refused heap of the alias pool asked for until it is there, its members not made one by one")
}

/// For tests: `LARP_TEST_POOL_REFUSED` seconds from the first ask of each
/// placement but the first, its heap is refused.
fn made_up(placement: u64) -> bool {
    static SECONDS: std::sync::LazyLock<u64> = std::sync::LazyLock::new(|| {
        std::env::var("LARP_TEST_POOL_REFUSED").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    });
    static FIRST: Mutex<Option<(u64, Instant, bool)>> = Mutex::new(None);
    if *SECONDS == 0 {
        return false;
    }
    let mut first = FIRST.lock().unwrap_or_else(|e| e.into_inner());
    let (of, since, is_first) = *first.get_or_insert((placement, Instant::now(), true));
    if of != placement {
        *first = Some((placement, Instant::now(), false));
        return true;
    }
    !is_first && since.elapsed().as_secs() < *SECONDS
}

/// Where the host copy of the texture at `address`, of host description
/// `desc`, is placed.
pub(crate) fn texture(address: usize, desc: &D3D12_RESOURCE_DESC) -> Answer {
    let found = place(address, desc);
    if matches!(found, Answer::Placed(_)) {
        COUNT[PLACED_TEXTURES].fetch_add(1, Relaxed);
    }
    found
}

/// As [`texture`], for the host copy of the buffer at `address` of `size`
/// bytes (on 64 KiB).
pub(crate) fn buffer(address: usize, size: u64) -> Answer {
    let found = place(address, &buffer_desc(size));
    if matches!(found, Answer::Placed(_)) {
        COUNT[PLACED_BUFFERS].fetch_add(1, Relaxed);
    }
    found
}

/// A placement the host refused: the caller made the copy on its own.
pub(crate) fn refused() {
    COUNT[REFUSED].fetch_add(1, Relaxed);
}

/// What a resource placed in a heap of the pool's is the host copy of
/// ([`hold`]): a title texture (`crate::resource`) or title memory of a
/// buffer (`crate::shadow`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Texture,
    Buffer,
    /// A copy outside the pool that holds a heap shared with other such
    /// copies (`crate::ownedslab`): it is of no placement, and a frame reset
    /// does not end it.
    Slab,
}

/// The resources placed in the pool's heaps, alive now, by their
/// [`Holder`]: the placement of the heap (`crate::regions::pool_placements`),
/// their [`Kind`], and the resource (its interface pointer, which names it
/// while it lives: the holder ends with it).
static PLACED_ALIVE: Mutex<BTreeMap<usize, (u64, Kind, usize)>> = Mutex::new(BTreeMap::new());

/// The heaps of placements before `placement` that something placed in them
/// still keeps, each once.
fn earlier_heaps(placement: u64) -> Vec<ID3D12Heap> {
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    for (&holder, &(p, kind, _)) in placed_alive().iter() {
        if p < placement && kind != Kind::Slab {
            // SAFETY: a holder takes itself out of the map, under its lock,
            // before it is freed.
            let heap = unsafe { &(*(holder as *const Holder))._heap };
            if !heaps.contains(heap) {
                heaps.push(heap.clone());
            }
        }
    }
    heaps
}

fn placed_alive() -> std::sync::MutexGuard<'static, BTreeMap<usize, (u64, Kind, usize)>> {
    PLACED_ALIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The private data under which a placed resource holds its heap ([`hold`]).
// {8E0B2F64-6C1D-4E57-9A33-51D0C7A4E2B9}
const KEY: windows::core::GUID = windows::core::GUID::from_u128(0x8e0b2f64_6c1d_4e57_9a33_51d0c7a4e2b9);

/// Whether host resource `resource` was placed in a pool's heap ([`hold`]):
/// its memory is other members' too, so what it held before the title took
/// it into use again is not what it was left with (#4307, from the
/// Imontlaji/larp RDNA 1 line).
pub(crate) fn pooled(resource: &ID3D12Resource) -> bool {
    let mut size = 0u32;
    // SAFETY: a plain query on a live object; no data is asked for, only its size.
    let asked = unsafe { resource.GetPrivateData(&KEY, &mut size, None) };
    held(&asked, size)
}

/// Whether a size query of private data ([`pooled`]) found some: the runtime
/// answers it with S_OK and the size; an answer of DXGI_ERROR_MORE_DATA (the
/// contract of a buffer too small) with a size is taken as found too, so the
/// answer does not hang on which of the two a runtime gives.
fn held(asked: &windows::core::Result<()>, size: u32) -> bool {
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_MORE_DATA;
    size != 0 && asked.as_ref().map_or_else(|e| e.code() == DXGI_ERROR_MORE_DATA, |()| true)
}

#[cfg(test)]
mod reset_tests {
    use super::{D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, ENDED_FOR, Ended, LetGo, best, fits, kept_free, large_enough, let_go_when};
    use std::time::{Duration, Instant};

    #[test]
    fn an_earlier_heap_serves_if_it_is_large_enough_and_not_much_larger() {
        let of = |mb: u64| D3D12_HEAP_DESC { SizeInBytes: mb << 20, Alignment: 64 << 10, ..Default::default() };
        assert!(fits(&of(800), &of(800)));
        assert!(fits(&of(1000), &of(800)));
        assert!(!fits(&of(1001), &of(800)));
        assert!(!fits(&of(799), &of(800)));
        assert!(!fits(&of(800), &D3D12_HEAP_DESC { Alignment: 4 << 20, ..of(800) }));
        assert!(!fits(&of(800), &D3D12_HEAP_DESC { Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, ..of(800) }));
    }

    #[test]
    fn the_smallest_earlier_heap_that_serves_is_taken() {
        let of = |mb: u64| D3D12_HEAP_DESC { SizeInBytes: mb << 20, Alignment: 64 << 10, ..Default::default() };
        // As the heaps of a run of changes between two sizes: neither makes a third.
        let there = [of(805), of(1000), of(860)];
        assert_eq!(best(&there, &of(805)), Some(0));
        assert_eq!(best(&there, &of(859)), Some(2));
        assert_eq!(best(&there, &of(900)), Some(1));
        assert_eq!(best(&there, &of(1100)), None);
        assert_eq!(best(&[], &of(805)), None);
    }

    #[test]
    fn a_heap_refused_still_is_asked_for_twice_a_second_whoever_asks() {
        let start = std::time::Instant::now();
        let at = |ms: u64| start + std::time::Duration::from_millis(ms);
        let mut later = super::Later::new(start);
        // Hundreds of copies wanted a frame, 60 frames a second, for 10 s.
        let asked = (0..10_000).filter(|&ms| (0..10).any(|_| later.due(at(ms)))).count();
        assert_eq!((asked, later.asks), (19, 19));
        assert_eq!(later.since, start);
    }

    #[test]
    fn what_was_written_while_the_heap_was_refused_is_written_again_once_it_is_there() {
        // The title writes once as it places the pool; what it writes with no heap goes nowhere.
        let start = Instant::now();
        let (mut remade, mut later) = (super::Remade::default(), None);
        let (mut heap, mut written, mut placements, mut reset) = (false, false, 0, true);
        for ms in 0..20_000u64 {
            let now = start + Duration::from_millis(ms);
            if std::mem::take(&mut reset) {
                placements += 1;
                written = heap;
                if heap {
                    assert!(!remade.had(false), "had as the pool was placed: no more resets");
                } else {
                    later = Some(super::Later::new(now));
                }
            }
            // Granted after 17 s; the earlier placement's heap serves the next.
            if later.as_mut().is_some_and(|l: &mut super::Later| l.due(now)) && ms >= 17_000 {
                (heap, later) = (true, None);
                reset = remade.had(true);
            }
        }
        assert_eq!((heap, written, placements), (true, true, 2));
    }

    #[test]
    fn a_heap_late_at_every_reset_does_not_reset_for_ever() {
        let mut remade = super::Remade::default();
        assert_eq!((0..10).filter(|_| remade.had(true)).count(), 3);
        assert!(!remade.had(false));
        assert!(remade.had(true), "one had at once in between: asked again");
    }

    #[test]
    fn past_the_third_reset_the_next_waits_for_memory_and_ever_longer() {
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        let mut owing = super::Owing::default();
        assert!(!owing.due(at(1000), true), "nothing is owed");
        owing.owe(at(0));
        assert!((0..600).all(|s| !owing.due(at(s), false)), "no memory yet");
        assert!(owing.due(at(600), true));
        // Late again each time: owed again at once.
        let mut asks = Vec::new();
        owing.owe(at(600));
        for s in 600..6000 {
            if owing.due(at(s), true) {
                asks.push(s - 600);
                owing.owe(at(s));
            }
        }
        // Five in all, then no more.
        assert_eq!(asks, [120, 360, 840, 1800]);
        assert!(!owing.owe(at(6000)));
        // Had as the pool was placed.
        owing.none();
        assert!(!owing.due(at(100_000), true));
        owing.owe(at(100_000));
        assert!(owing.due(at(100_060), true));
    }

    #[test]
    fn a_layout_is_kept_between_asks_while_members_and_pages_are_the_same() {
        let pages = vec![(0x10000, [1, 2]), (0x20000, [1, 3])];
        let making = || super::Making {
            layout: super::Layout { range: (0, 1), placement: 2, heaps: Vec::new(), places: Default::default(), named: None },
            asked: Vec::new(),
            free: Vec::new(),
            members: 2,
            own: 0,
            listed: 2,
            changes: 7,
            pages: pages.clone(),
        };
        let kept = making().kept().expect("no heap of it was had");
        assert!(kept.stands(7, &pages));
        assert!(!kept.stands(8, &pages), "a member came or went");
        assert!(!kept.stands(7, &pages[..1]), "the title moved its pages");
    }

    #[test]
    fn what_the_game_cannot_do_without_is_made_on_its_own() {
        assert!(!super::ALONE.get());
        super::alone(|| {
            assert!(super::ALONE.get());
            super::alone(|| ());
            assert!(super::ALONE.get(), "the outer one goes on");
        });
        assert!(!super::ALONE.get());
    }

    #[test]
    fn a_refused_heap_takes_any_earlier_one_large_enough() {
        let of = |mb: u64| D3D12_HEAP_DESC { SizeInBytes: mb << 20, Alignment: 64 << 10, ..Default::default() };
        let there = [of(1600), of(613), of(1200)];
        assert_eq!(best(&there, &of(800)), None);
        assert_eq!(large_enough(&there, &of(800)), Some(2));
        assert_eq!(large_enough(&there, &of(613)), Some(1));
        assert_eq!(large_enough(&there, &of(1601)), None);
        assert_eq!(large_enough(&there, &D3D12_HEAP_DESC { Alignment: 4 << 20, ..of(800) }), None);
    }

    #[test]
    fn targets_are_kept_from_the_first_of_the_pool_that_ends() {
        let now = Instant::now();
        let mut open: Option<Ended<u32>> = None;
        // Outside a reset nothing is kept, nor asked for.
        Ended::note(&mut open, false, now, || unreachable!());
        assert!(open.is_none());
        Ended::note(&mut open, true, now, || vec![1]);
        Ended::note(&mut open, false, now, || vec![2, 3]);
        Ended::note(&mut open, true, now, Vec::new);
        assert_eq!(open.as_ref().map(|e| e.held.clone()), Some(vec![1, 2, 3]));
        assert!(Ended::over(&mut open, now + ENDED_FOR).is_empty());
        assert_eq!(Ended::over(&mut open, now + ENDED_FOR + Duration::from_millis(1)), [1, 2, 3]);
        assert!(open.is_none());
    }

    #[test]
    fn the_switch_names_when() {
        assert_eq!(let_go_when(None), LetGo::AtReset);
        assert_eq!(let_go_when(Some("1")), LetGo::AtReset);
        assert_eq!(let_go_when(Some("late")), LetGo::Late);
        assert_eq!(let_go_when(Some("slots")), LetGo::Slots);
        assert_eq!(let_go_when(Some("0")), LetGo::Never);
    }

    #[test]
    fn an_earlier_heap_of_no_use_goes_before_the_new_one_is_made() {
        let of = |mb: u64| D3D12_HEAP_DESC { SizeInBytes: mb << 20, Alignment: 64 << 10, ..Default::default() };
        // A larger pool than before: the old heap is too small for it, and goes unless a copy holds it.
        assert_eq!(kept_free(&[of(1078), of(1078)], &[false, true], &[of(1138)]), [false, true]);
        // One that serves a heap still to come stays.
        assert_eq!(kept_free(&[of(300)], &[false], &[of(1138), of(290)]), [true]);
        // Much too large is of no use either.
        assert_eq!(kept_free(&[of(1600)], &[false], &[of(805)]), [false]);
    }
}

#[cfg(test)]
mod card_tests {
    use super::*;
    use std::sync::Arc;

    /// Every kind of holder left after a reset has a copy placed in one heap: the heap goes as they
    /// are told, with no frame begun.
    #[test]
    #[ignore = "requires D3D12, no title"]
    fn an_earlier_heap_goes_with_no_frame_begun() {
        let host = crate::host::host().expect("a host device");
        const MB: u64 = 1 << 20;
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: 64 * MB,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: PAGE as u64,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        unsafe { host.device.CreateHeap(&desc, &mut heap) }.unwrap();
        let heap = heap.unwrap();
        let placed = |n: u64, kind: Kind| {
            let buffer = host.uav_buffer_from(&heap, n * MB, MB).unwrap();
            assert!(hold(&buffer, &heap, kind, crate::regions::pool_placements()));
            buffer
        };
        let shadow = |n: u64| Arc::new(crate::shadow::Shadow::for_test(&placed(n, Kind::Buffer), n * MB, MB, false, false));
        let alone = crate::host::references(&heap);
        let frame = crate::frame::current();
        let next = crate::regions::pool_placements() + 1;
        // (A list keeps its own till it is given back.)
        let list = crate::host::lists_that_ran_for_test(shadow(0), shadow(1));
        assert_eq!(earlier_copies(next, Kind::Buffer).len(), 1, "a list given back holds nothing");
        crate::descriptor::stage::tests::ended_view_of(5, placed(2, Kind::Texture));
        crate::host::reap_now(0, placed(3, Kind::Texture));
        assert!(earlier_copies(next, Kind::Texture).len() + earlier_copies(next, Kind::Buffer).len() >= 2);

        crate::host::settle_for_fence();
        assert!(crate::host::landed_let_go(LET_GO_WAIT));
        let went = let_go_of(&stale_copies(next).into_iter().collect());
        assert!(crate::host::reaped(Duration::from_secs(5)));
        assert_eq!((went.views, went.waiting), (1, 0));
        assert_eq!(crate::frame::current(), frame);
        assert!(stale_copies(next).is_empty() && earlier_heaps(next).is_empty());
        assert_eq!(crate::host::references(&heap), alone, "only the test holds the heap");
        drop(list);
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAGS};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    /// Members as a 1080p layout has them, by size, levels, format and flags.
    fn of(size: [u32; 2], levels: u16, format: i32, flags: i32) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: size[0].into(),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: levels,
            Format: DXGI_FORMAT(format),
            Flags: D3D12_RESOURCE_FLAGS(flags),
            ..Default::default()
        }
    }

    #[test]
    fn the_scenes_copy_is_told_from_the_others_of_its_format() {
        let members = [
            of([1920, 1072], 1, 26, 0x5),
            of([1920, 1072], 1, 26, 0x4),
            of([3840, 2160], 1, 26, 0x1),
            of([480, 270], 8, 26, 0x5),
            of([128, 128], 5, 26, 0x4),
            of([960, 536], 5, 26, 0x4),
            of([1920, 1072], 6, 26, 0x4),
            of([1920, 1072], 6, 10, 0x4),
            D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D, DepthOrArraySize: 68, ..of([4000, 4000], 2, 26, 0x4) },
            buffer_desc(1 << 30),
        ];
        let alone = read_next_frame(&members);
        assert_eq!((0..members.len()).filter(|&i| alone[i]).collect::<Vec<_>>(), [6]);
        assert_eq!(read_next_frame(&members[..3]), [false; 3], "none there: nothing kept apart");
    }
}

#[cfg(test)]
mod held_tests {
    use super::held;
    use windows::Win32::Graphics::Dxgi::{DXGI_ERROR_MORE_DATA, DXGI_ERROR_NOT_FOUND};

    /// A size query that found data says so by either answer, with a size; none
    /// found (DXGI_ERROR_NOT_FOUND, or no size) is not held.
    #[test]
    fn found_by_either_answer_with_a_size() {
        assert!(held(&Ok(()), 8));
        assert!(held(&Err(DXGI_ERROR_MORE_DATA.into()), 8));
        assert!(!held(&Ok(()), 0));
        assert!(!held(&Err(DXGI_ERROR_MORE_DATA.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 0));
        assert!(!held(&Err(DXGI_ERROR_NOT_FOUND.into()), 8));
    }
}

/// `resource`, a host copy of `kind` placed in `heap` by the layout of
/// `placement` ([`Spot`]), holds it until the host destroys it, and is in [`PLACED_ALIVE`] till then.
/// `false` where it cannot be made to (said once): the caller lets the
/// resource go and makes the copy on its own.
pub(crate) fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap, kind: Kind, placement: u64) -> bool {
    let holder = Box::into_raw(Box::new(Holder { methods: &HOLDER_METHODS, refs: AtomicU32::new(1), _heap: heap.clone() }));
    placed_alive().insert(holder as usize, (placement, kind, resource.as_raw() as usize));
    // SAFETY: a COM object of ours, its first field its method table; the
    // `IUnknown` made here owns the reference it was made with, and lets
    // it go at the end of this call (the holder with it, on a refusal).
    let holder = unsafe { windows::core::IUnknown::from_raw(holder.cast()) };
    // SAFETY: a plain call on a live object; the host takes a reference of
    // its own to the holder, and so to the heap, and releases it when it
    // destroys the resource.
    match unsafe { resource.SetPrivateDataInterface(&KEY, &holder) } {
        Ok(()) => true,
        Err(e) => {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| tracing::warn!(error = %e, "alias pool: a resource placed in its heap could not be made to hold the heap: made on its own (said once)"));
            false
        }
    }
}

/// A placed resource's hold of its heap ([`hold`]): private data of the
/// resource, a minimal COM object (its first field the table of
/// `IUnknown`'s three methods) whose last release, as the host destroys
/// the resource, lets the heap go and takes the resource out of
/// [`PLACED_ALIVE`].
#[repr(C)]
struct Holder {
    methods: &'static HolderMethods,
    refs: AtomicU32,
    _heap: ID3D12Heap,
}

#[repr(C)]
struct HolderMethods {
    query: unsafe extern "system" fn(*mut c_void, *const windows::core::GUID, *mut *mut c_void) -> windows::core::HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

static HOLDER_METHODS: HolderMethods =
    HolderMethods { query: Holder::query, add_ref: Holder::add_ref, release: Holder::release };

impl Holder {
    unsafe extern "system" fn query(
        this: *mut c_void,
        iid: *const windows::core::GUID,
        out: *mut *mut c_void,
    ) -> windows::core::HRESULT {
        if out.is_null() {
            return windows::Win32::Foundation::E_POINTER;
        }
        // SAFETY: the caller's pointers; `this` is a live `Holder`.
        unsafe {
            if !iid.is_null() && *iid == windows::core::IUnknown::IID {
                Holder::add_ref(this);
                *out = this;
                return windows::Win32::Foundation::S_OK;
            }
            *out = std::ptr::null_mut();
        }
        windows::Win32::Foundation::E_NOINTERFACE
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        unsafe { &*this.cast::<Holder>() }.refs.fetch_add(1, Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        // SAFETY: a live `Holder`.
        let left = unsafe { &*this.cast::<Holder>() }.refs.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            placed_alive().remove(&(this as usize));
            // SAFETY: the last reference: made by `Box::into_raw` in `hold`.
            drop(unsafe { Box::from_raw(this.cast::<Holder>()) });
        }
        left
    }
}

/// The placement whose earlier placements' textures [`let_go_stale`] last
/// let the view slots go of.
static LET_GO: AtomicU64 = AtomicU64::new(0);
/// The latest placement of the pool that was reserved with every object of
/// the ones before it released and the card done with every list sent.
static DONE_WITH: AtomicU64 = AtomicU64::new(0);

/// `LARP_POOL_LET_GO_STALE`: when the view slots let an earlier placement's
/// copies go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LetGo {
    /// `0`: never.
    Never,
    /// `late`: at the once-a-second look only.
    Late,
    /// `slots`: as [`LetGo::AtReset`], the view slots of textures alone; the
    /// other holders in their own time.
    Slots,
    /// As the title reserves the next pool, and at that look what was not
    /// released by then.
    AtReset,
}

fn let_go_when(value: Option<&str>) -> LetGo {
    match value.map(str::trim) {
        Some("0") => LetGo::Never,
        Some("late") => LetGo::Late,
        Some("slots") => LetGo::Slots,
        _ => LetGo::AtReset,
    }
}

fn let_go() -> LetGo {
    static WHEN: std::sync::LazyLock<LetGo> =
        std::sync::LazyLock::new(|| let_go_when(std::env::var("LARP_POOL_LET_GO_STALE").ok().as_deref()));
    *WHEN
}

/// Whether every holder lets an earlier placement's copies go, not the view
/// slots alone.
pub(crate) fn whole() -> bool {
    matches!(let_go(), LetGo::AtReset | LetGo::Late)
}

/// How long the title's reset waits at the longest for each of the layer's two
/// threads that let go of what landed: a wait that runs out costs memory for a
/// while, not correctness.
const LET_GO_WAIT: Duration = Duration::from_millis(50);

/// What [`let_go_of`] did: view slots made null; staged views ended, what of
/// them waits for lists yet to run; slots of the pass over buffer views, copies
/// numbered.
#[derive(Default)]
struct Went {
    slots: u64,
    views: usize,
    waiting: usize,
    picks: usize,
    numbered: usize,
}

/// Every holder of the host resources `stale` (by interface pointer), whose
/// title objects are released, lets them go (module notes, "The title's frame
/// reset").
fn let_go_of(stale: &std::collections::HashSet<usize>) -> Went {
    // The slots first: what looks at them after finds them null.
    let mut went = Went { slots: crate::descriptor::unmake_showing(stale), ..Default::default() };
    if whole() {
        went.picks = crate::draw::heap_pass_let_go(stale);
        went.numbered = crate::memory::let_go_of(stale);
        [went.views, went.waiting] = crate::descriptor::stage::let_go_of(stale);
    }
    went
}

/// The host copies an earlier placement than `placement` may still have
/// somewhere: of its textures, and with [`whole`] of its buffers.
fn stale_copies(placement: u64) -> Vec<usize> {
    let mut stale = earlier_copies(placement, Kind::Texture);
    if whole() {
        stale.extend(earlier_copies(placement, Kind::Buffer));
    }
    stale
}

/// How long [`ENDED`] keeps what it was given when no pool is reserved.
const ENDED_FOR: Duration = Duration::from_secs(5);

/// The host copies of targets whose title objects ended since `since`.
struct Ended<T> {
    since: Instant,
    held: Vec<T>,
}

impl<T> Ended<T> {
    /// A target's object ended at `now`, a `member` of the pool or not. A
    /// member's end is the start of a reset; other targets are kept only
    /// from then on.
    fn note(open: &mut Option<Self>, member: bool, now: Instant, host: impl FnOnce() -> Vec<T>) {
        if open.is_none() && member {
            *open = Some(Ended { since: now, held: Vec::new() });
        }
        if let Some(e) = open {
            e.held.extend(host());
        }
    }

    /// What is held, if that is for longer than [`ENDED_FOR`] at `now`.
    fn over(open: &mut Option<Self>, now: Instant) -> Vec<T> {
        open.take_if(|e| now.saturating_duration_since(e.since) > ENDED_FOR).map_or_else(Vec::new, |e| e.held)
    }
}

/// The host copies of the targets the title released since a reset began,
/// kept until it reserves the pool ([`pool_reserved`]): a view slot is then
/// asked for them by address, which names them only while they live. None
/// outside a reset.
static ENDED: Mutex<Option<Ended<ID3D12Resource>>> = Mutex::new(None);

fn ended() -> std::sync::MutexGuard<'static, Option<Ended<ID3D12Resource>>> {
    ENDED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The title's `object` ends, a texture the card writes with these host
/// textures (`crate::resource`; called before they are let go and before
/// [`gone`]).
pub(crate) fn ending(object: usize, host: impl FnOnce() -> Vec<ID3D12Resource>) {
    if !matches!(let_go(), LetGo::AtReset | LetGo::Slots) {
        return;
    }
    let member = state().as_ref().is_some_and(|s| s.objects.contains_key(&object));
    Ended::note(&mut ended(), member, Instant::now(), host);
}

/// The host copies of `kind` placed in the heaps of placements before
/// `placement` and alive.
fn earlier_copies(placement: u64, kind: Kind) -> Vec<usize> {
    placed_alive().values().filter(|&&(p, k, _)| p < placement && k == kind).map(|&(_, _, resource)| resource).collect()
}

/// The title reserved its pool (`crate::regions`; on its render thread, no
/// lock held): what the reset released goes now, before a copy of the new
/// placement is made (module notes, "The title's frame reset").
pub(crate) fn pool_reserved() {
    let held = ended().take().map_or_else(Vec::new, |e| e.held);
    let placement = crate::regions::pool_placements();
    if placement > 1 {
        crate::bufferbook::reset(&held);
        crate::ownheap::reset_begins();
        crate::seat::pool_goes();
    }
    crate::keptatlas::pool_gone();
    pool_let_go(placement, held);
    if placement > 1 {
        crate::smallkeep::reset();
        crate::ownheap::reset_let_go();
    }
}

/// [`pool_reserved`]'s letting go, for `placement`; `held`: what the title
/// released since its reset began.
fn pool_let_go(placement: u64, held: Vec<ID3D12Resource>) {
    if !matches!(let_go(), LetGo::AtReset | LetGo::Slots) || placement <= 1 {
        held.into_iter().for_each(crate::host::retire);
        return;
    }
    let objects = earlier_objects(placement);
    let start = Instant::now();
    let in_use = || crate::host::host().and_then(|h| h.video_memory_groups()).map_or(0, |[own, _]| own[1] >> 20);
    let before = in_use();
    // The card is done with every list sent, so what the slots let go of
    // ends at once.
    crate::host::settle_for_fence();
    let settled = start.elapsed();
    let mut in_time = !whole() || crate::host::landed_let_go(LET_GO_WAIT);
    // (After the wait: what the lists that landed held alone is gone.)
    let mut stale: std::collections::HashSet<usize> = held.iter().map(|r| r.as_raw() as usize).collect();
    let targets = stale.len();
    if objects == 0 {
        stale.extend(stale_copies(placement));
        DONE_WITH.store(placement, Relaxed);
    }
    if stale.is_empty() {
        return;
    }
    let went = let_go_of(&stale);
    held.into_iter().for_each(crate::host::retire);
    in_time &= !whole() || crate::host::reaped(LET_GO_WAIT);
    let left = [Kind::Texture, Kind::Buffer].map(|kind| earlier_copies(placement, kind).len());
    let heaps = descs(&earlier_heaps(placement));
    tracing::info!(
        placement,
        copies = stale.len(),
        targets,
        slots = went.slots,
        views = went.views,
        waiting_for_lists = went.waiting,
        picks = went.picks,
        numbered = went.numbered,
        in_time,
        objects_left = objects,
        textures_left = left[0],
        buffers_left = left[1],
        heaps_held = heaps.len(),
        heaps_held_mb = heaps.iter().map(|d| d.SizeInBytes).sum::<u64>() >> 20,
        settled_ms = settled.as_millis() as u64,
        ms = start.elapsed().as_millis() as u64,
        "alias pool: the title reserves it again: the host copies its frame reset released let go before the new ones \
         are made; the card's own memory in use {before} -> {} MB (LARP_POOL_LET_GO_STALE)",
        in_use()
    );
    if objects == 0 {
        crate::seat::make_room(before << 20);
    }
}

/// Once a second (`crate::hostmem::second`), for what [`pool_reserved`] did
/// not find released yet: once the title has released
/// every object of the pool's earlier placements, whatever still holds their
/// host copies lets them go ([`let_go_of`]) and, with the last of
/// them, the earlier placements' heaps (module notes, "The title's frame
/// reset"). Once per placement. `LARP_POOL_LET_GO_STALE=0`: the slots keep
/// them.
pub(crate) fn let_go_stale() {
    let over = Ended::over(&mut ended(), Instant::now());
    over.into_iter().for_each(crate::host::retire);
    let placement = crate::regions::pool_placements();
    if let_go() == LetGo::Never || placement <= 1 || LET_GO.load(Relaxed) >= placement || earlier_objects(placement) > 0 {
        return;
    }
    LET_GO.store(placement, Relaxed);
    let stale: std::collections::HashSet<usize> = stale_copies(placement).into_iter().collect();
    if stale.is_empty() {
        return;
    }
    let went = let_go_of(&stale);
    tracing::info!(
        placement,
        copies = stale.len(),
        slots = went.slots,
        views = went.views,
        waiting_for_lists = went.waiting,
        "alias pool: the title released its earlier placement's objects, and some of their host copies were held \
         still: the view slots and views showing them let go, and with the last of them their heap goes \
         (LARP_POOL_LET_GO_STALE)"
    );
}

/// For the card's line (`crate::hostmem`): what of the pool's earlier
/// placements is still alive, if anything: the title's objects, and the
/// host copies still placed in those placements' heaps, which hold them.
pub(crate) fn earlier_alive() -> Option<String> {
    let placement = crate::regions::pool_placements();
    let objects = earlier_objects(placement);
    let [textures, buffers] = [Kind::Texture, Kind::Buffer].map(|k| earlier_copies(placement, k).len());
    (objects + textures + buffers > 0).then(|| {
        format!(
            "the alias pool's earlier placements: {objects} title objects alive, host copies still placed in their \
             heaps {textures} of textures and {buffers} of buffers"
        )
    })
}

/// The description of a host buffer of `size` bytes, as
/// `Host::uav_buffer_from` makes it.
pub(crate) fn buffer_desc(size: u64) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    (a.Dimension, a.Width, a.Height, a.DepthOrArraySize, a.MipLevels, a.Format, a.SampleDesc.Count, a.SampleDesc.Quality, a.Flags)
        == (b.Dimension, b.Width, b.Height, b.DepthOrArraySize, b.MipLevels, b.Format, b.SampleDesc.Count, b.SampleDesc.Quality, b.Flags)
}

fn place(address: usize, desc: &D3D12_RESOURCE_DESC) -> Answer {
    let mut later = false;
    let spot = spot(address, desc, &mut later);
    if later && !ALONE.get() { Answer::Later } else { Answer::of(spot) }
}

/// For how many seconds a heap of the pool has been asked for in vain, if one
/// is (`crate::missing`).
pub(crate) fn waits_for() -> Option<u64> {
    let placement = crate::regions::pool_placements();
    let g = state();
    g.as_ref()?.later.iter().filter(|(r, _)| r.2 == placement).map(|(_, l)| l.since.elapsed().as_secs()).max()
}

/// [`place`]: `later` set where there is no place yet and there will be.
fn spot(address: usize, desc: &D3D12_RESOURCE_DESC, later: &mut bool) -> Option<Spot> {
    let range = crate::regions::pool_range_of(address)?;
    if !crate::cardmem::share_pool() {
        return None;
    }
    let placement = crate::regions::pool_placements();
    let this = (range.0, range.1, placement);
    let mut g = state();
    let mut until: Option<Instant> = None;
    while g.as_ref()?.asking.contains(&this) {
        let left = until.get_or_insert_with(|| Instant::now() + ASKED_FOR).saturating_duration_since(Instant::now());
        if left.is_zero() {
            COUNT[BUSY].fetch_add(1, Relaxed);
            *later = insists();
            return None;
        }
        g = ASKED.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    // (A wait may outlast the placement: its layouts would drop the next one's.)
    if until.is_some() && crate::regions::pool_placements() != placement {
        return None;
    }
    let s = g.as_mut()?;
    if !s.layouts.iter().any(|l| l.range == range && l.placement == placement) {
        // The layouts of placements before this one go, and of reservations
        // the title freed: their heaps stay with what is still placed in
        // them.
        let live = crate::regions::pool_ranges();
        let free: Vec<ID3D12Heap> = if DONE_WITH.load(Relaxed) == placement {
            let mut free: Vec<ID3D12Heap> =
                s.layouts.iter().filter(|l| l.placement < placement).flat_map(|l| l.heaps.iter().cloned()).collect();
            for heap in earlier_heaps(placement) {
                if !free.contains(&heap) {
                    free.push(heap);
                }
            }
            free
        } else {
            Vec::new()
        };
        s.layouts.retain(|l| l.placement == placement && live.contains(&l.range));
        s.refused.retain(|r| r.2 == placement && live.contains(&(r.0, r.1)));
        if s.refused.contains(&this) {
            return None;
        }
        s.later.retain(|(r, _)| r.2 == placement && live.contains(&(r.0, r.1)));
        let refused = s.later.iter_mut().find(|(r, _)| *r == this).map(|(_, l)| l);
        let again = refused.is_some();
        if refused.is_some_and(|l| !l.due(Instant::now())) {
            *later = true;
            return None;
        }
        let host = crate::host::host()?;
        let Some(pages) = crate::regions::pool_pages(range.0, range.1) else {
            COUNT[BUSY].fetch_add(1, Relaxed);
            // (Not made on its own while the rest waits for the heap.)
            *later = again;
            return None;
        };
        let kept = s.later.iter_mut().find(|(r, _)| *r == this).and_then(|(_, l)| l.kept.take());
        let mut making = match kept.filter(|kept| kept.stands(s.changes, &pages)) {
            Some(kept) => Making { free, ..kept },
            None => lay_out(host, &s.members, range, placement, free, pages, s.changes),
        };
        let mut made = if again { making.fill_once(host) } else { making.fill(host) };
        if let Err(e) = &made
            && !again
            && crate::shortmem::for_want_of_memory(e)
        {
            // (Module notes, "A heap the host refuses".)
            s.asking.push(this);
            drop(g);
            made = making.fill_short(host);
            g = state();
            g.as_mut()?.asking.retain(|a| *a != this);
            ASKED.notify_all();
            // The title took the pool away meanwhile: nothing to keep.
            if crate::regions::pool_placements() != placement {
                return None;
            }
        }
        let s = g.as_mut()?;
        let waited = s.later.iter().position(|(r, _)| *r == this);
        match made {
            Ok(()) => {
                if let Some(l) = waited.map(|i| s.later.swap_remove(i).1) {
                    tracing::warn!(
                        "alias pool: its heap is there after {:.1} s and {} more asks: the game's targets are made now",
                        l.since.elapsed().as_secs_f64(),
                        l.asks
                    );
                }
                let late = waited.is_some();
                let remade = s.remade.had(late);
                if !late {
                    owing().none();
                } else if !remade {
                    let more = owing().owe(Instant::now());
                    tracing::warn!(
                        "alias pool: late at {REMADE_MOST} frame resets in a row and more: {}. Until then what the game wrote \
                         once into its targets is missing from the picture",
                        if more {
                            "the next is asked for once there is memory again"
                        } else {
                            "no more are asked for, a change of a graphics setting makes them anew"
                        }
                    );
                }
                if remade {
                    let asked = crate::dlss::reset_wanted();
                    tracing::warn!(
                        "alias pool: what the game wrote into its targets while they had no memory is lost: {}",
                        if asked { "it is asked for a frame reset, which makes them anew" } else { "no frame reset can be asked for" }
                    );
                }
                s.layouts.push(making.done());
            }
            Err(e) if crate::shortmem::for_want_of_memory(&e) && insists() => {
                *later = true;
                let size = making.asked.iter().map(|d| d.SizeInBytes).sum();
                // (The notice in play goes by it.)
                crate::commitmem::note_short(size);
                let asks = waited.map(|i| s.later[i].1.asks);
                if waited.is_none() {
                    COUNT[NO_HEAP].fetch_add(1, Relaxed);
                    s.later.push((this, Later::new(Instant::now())));
                }
                let own = making.own;
                if let Some((_, l)) = s.later.iter_mut().find(|(r, _)| *r == this) {
                    // (No earlier heap is held for it between two asks.)
                    l.kept = making.kept();
                }
                if asks.is_none_or(|n| n.is_multiple_of(20)) {
                    tracing::error!(
                        "alias pool: no memory for its heap of {} MB, which is asked for every {} ms until it is there ({} \
                         more asks so far); {} MB of commit left. Until then the game's targets have no copy on the card and \
                         the picture is black or incomplete. Closing other programs or a larger page file ends it \
                         (LARP_POOL_INSIST=0 makes each target on its own, {} MB in all)",
                        size >> 20,
                        EACH.as_millis(),
                        asks.unwrap_or(0),
                        crate::commitmem::left() >> 20,
                        own >> 20
                    );
                }
                return None;
            }
            Err(e) => {
                tracing::warn!(error = %e, "alias pool: no heap for its host copies: each gets memory of its own");
                COUNT[NO_HEAP].fetch_add(1, Relaxed);
                s.refused.push(this);
                return None;
            }
        }
    }
    let layout = g.as_ref()?.layouts.iter().find(|l| l.range == range && l.placement == placement)?;
    if let Some((name, members)) = &layout.named
        && let Some(&member) = members.get(&address)
    {
        used::wanted(name, member, layout.places.contains_key(&address), desc);
    }
    let Some(place) = layout.places.get(&address) else {
        COUNT[LATE].fetch_add(1, Relaxed);
        return None;
    };
    if !same(&place.desc, desc) {
        COUNT[UNLIKE].fetch_add(1, Relaxed);
        return None;
    }
    Some(Spot { heap: layout.heaps[place.heap].clone(), offset: place.offset, placement })
}

/// How long a thread waits for another that asks for the heap again: longer
/// than that one takes ([`Making::fill_short`]).
const ASKED_FOR: Duration = Duration::from_secs(5);

/// How long a refused heap is asked for again: longer than other asks, as a
/// page file takes a moment to grow by that much, and what is made without
/// the heap takes more memory than it.
const PATIENCE: Duration = Duration::from_secs(3);

/// A layout whose heaps are being had, in order.
struct Making {
    layout: Layout,
    /// What each heap of the layout must be.
    asked: Vec<D3D12_HEAP_DESC>,
    /// Heaps of earlier placements that nothing of the title's lies in any
    /// more.
    free: Vec<ID3D12Heap>,
    /// The members, the bytes of a host copy each, and the members with or
    /// without pages: for the counts and the line.
    members: usize,
    own: u64,
    listed: usize,
    /// What it was made from: the count of changes of the members, and the
    /// pages under them.
    changes: u64,
    pages: Vec<(usize, [usize; 2])>,
}

/// The heaps' descriptions.
fn descs(heaps: &[ID3D12Heap]) -> Vec<D3D12_HEAP_DESC> {
    // SAFETY: plain queries on live heaps.
    let desc = |heap: &ID3D12Heap| unsafe { heap.GetDesc() };
    // (How it was made is no part of what it is.)
    let same = |d: D3D12_HEAP_DESC| D3D12_HEAP_DESC { Flags: d.Flags & !D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT, ..d };
    heaps.iter().map(|heap| same(desc(heap))).collect()
}

impl Making {
    /// Whether the members (their count of changes) and the pages under them
    /// are those it was made from.
    fn stands(&self, changes: u64, pages: &[(usize, [usize; 2])]) -> bool {
        self.changes == changes && self.pages == pages
    }

    /// It for the next ask, if no heap of it was had: one had is let go with
    /// it, as it may be what the PC lacks.
    fn kept(mut self) -> Option<Making> {
        self.free.clear();
        self.layout.heaps.is_empty().then_some(self)
    }

    /// Takes the heaps still lacking: each an earlier one that [`fits`], or
    /// one made. The host's error at the first it refuses.
    fn fill(&mut self, host: &crate::host::Host) -> windows::core::Result<()> {
        while let Some(asked) = self.asked.get(self.layout.heaps.len()).copied() {
            let heap = match best(&descs(&self.free), &asked) {
                // (One the system has moved to the PC's memory is slower than a new one is to make.)
                Some(at) if !crate::seat::keeps(host, &self.free[at]) => {
                    self.free.swap_remove(at);
                    continue;
                }
                Some(at) => self.earlier(at, &asked),
                None => {
                    self.let_go_unfit();
                    self.make(host, &asked)?
                }
            };
            self.layout.heaps.push(heap);
        }
        Ok(())
    }

    /// [`Making::fill`] at a later ask for heaps the host refused: any earlier
    /// one large enough is taken, and nothing is waited for.
    fn fill_once(&mut self, host: &crate::host::Host) -> windows::core::Result<()> {
        while let Some(asked) = self.asked.get(self.layout.heaps.len()).copied() {
            let heap = match large_enough(&descs(&self.free), &asked) {
                Some(at) => self.earlier(at, &asked),
                None => self.make(host, &asked)?,
            };
            self.layout.heaps.push(heap);
        }
        Ok(())
    }

    /// Before a heap is made: the earlier ones that serve for none still
    /// lacking and that no copy lies in any more go, so that the old and the
    /// new do not stand on the card together. (One a copy still holds would
    /// not go for that; it stays of use if the host refuses the new one.)
    fn let_go_unfit(&mut self) {
        if !whole() || self.free.is_empty() {
            return;
        }
        let held = earlier_heaps(self.layout.placement);
        let held: Vec<bool> = self.free.iter().map(|heap| held.contains(heap)).collect();
        let keep = kept_free(&descs(&self.free), &held, &self.asked[self.layout.heaps.len()..]);
        let mut keep = keep.into_iter();
        self.free.retain(|_| keep.next().unwrap_or(true));
    }

    /// [`Making::fill`] after the host refused a heap for want of memory
    /// (module notes, "A heap the host refuses"). Called with no lock of
    /// this module's held. Said in one line.
    fn fill_short(&mut self, host: &crate::host::Host) -> windows::core::Result<()> {
        let start = Instant::now();
        let left = crate::commitmem::left();
        let needed: u64 = self.asked[self.layout.heaps.len()..].iter().map(|d| d.SizeInBytes).sum();
        let given = crate::shortmem::give_back(GIVE_BACK_FOR);
        let (mut larger, mut let_go, mut asks) = (0u64, 0usize, 0u32);
        let mut made = Ok(());
        while let Some(asked) = self.asked.get(self.layout.heaps.len()).copied() {
            if let Some(at) = large_enough(&descs(&self.free), &asked) {
                let heap = self.earlier(at, &asked);
                self.layout.heaps.push(heap);
                larger += 1;
                continue;
            }
            // Those no heap still lacking can take only hold memory now.
            let lacking = &self.asked[self.layout.heaps.len()..];
            let before = self.free.len();
            self.free.retain(|heap| {
                // SAFETY: a plain query on a live heap.
                let there = unsafe { heap.GetDesc() };
                lacking.iter().any(|asked| large_enough(&[there], asked).is_some())
            });
            let_go += before - self.free.len();
            let (got, n) =
                crate::shortmem::again_for(PATIENCE, || self.make(host, &asked), || start.elapsed(), std::thread::sleep);
            asks += n;
            match got {
                Ok(heap) => self.layout.heaps.push(heap),
                Err(e) => {
                    made = Err(e);
                    break;
                }
            }
        }
        let outcome = match (&made, larger, asks) {
            (Err(_), ..) => "refused still",
            (Ok(()), 1.., 0) => "an earlier placement's larger heap taken",
            (Ok(()), 1.., _) => "had, one of them an earlier placement's larger heap",
            (Ok(()), ..) => "had when asked again",
        };
        let g = given.unwrap_or_default();
        tracing::warn!(
            "alias pool: the host refused {} MB of heap for want of memory: {outcome}, after {asks} more asks and {} ms; \
             let go for it{}: {} empty heaps {} MB, {} kept mip textures {} MB, {} host copies {} MB, {let_go} heaps of \
             earlier placements; commit left {} MB, now {} MB",
            needed >> 20,
            start.elapsed().as_millis(),
            if given.is_none() { " (none, or not done yet)" } else { "" },
            g.heaps[0],
            g.heaps[1] >> 20,
            g.kept[0],
            g.kept[1] >> 20,
            g.copies[0],
            g.copies[1] >> 20,
            left >> 20,
            crate::commitmem::left() >> 20,
        );
        made
    }

    /// The free heap `at`, for `asked`.
    fn earlier(&mut self, at: usize, asked: &D3D12_HEAP_DESC) -> ID3D12Heap {
        let heap = self.free.swap_remove(at);
        // SAFETY: a plain query on a live heap.
        let bytes = unsafe { heap.GetDesc() }.SizeInBytes;
        tracing::info!(
            "alias pool: placement {} takes the heap of an earlier one, {} MB for the {} MB it needs",
            self.layout.placement,
            bytes >> 20,
            asked.SizeInBytes >> 20
        );
        heap
    }

    /// A heap made for `desc`.
    fn make(&self, host: &crate::host::Host, desc: &D3D12_HEAP_DESC) -> windows::core::Result<ID3D12Heap> {
        let (range, n) = (self.layout.range, self.layout.heaps.len());
        // (Without it each member gets memory of its own, more in all: with
        // the heap leaving the driver short, the caches go and the page file
        // is grown first.)
        if made_up(self.layout.placement) || !crate::shortmem::leaves_room(desc.SizeInBytes) {
            return Err(crate::shortmem::no_room());
        }
        // larpcity #3789 / #4650 (also in VODKA 0.5.3): the pool's members are the title's
        // render targets and depth buffers. Left at WDDM's default priority on a card of
        // under 10 GiB, this heap is the first thing the system moves to PC memory when a
        // new heap needs room, and the card then waits ~100 ms a frame on it (#4650: 25.9
        // -> 7.7 fps). Kept above the rest (`LARP_RESIDENCY_ALIAS_POOL=0` leaves the default).
        let heap = crate::seat::make(host, desc, alias_pool_high())?;
        crate::shortmem::granted(crate::shortmem::Of::Card, desc.SizeInBytes);
        crate::hostmem::heap(crate::hostmem::Pool::AliasPool, &heap);
        crate::host::name(&heap, || format!("the alias pool {:#x}+{:#x}, heap {n}", range.0, range.1 - range.0));
        Ok(heap)
    }

    /// The layout with all its heaps, counted.
    fn done(self) -> Layout {
        let held: u64 = descs(&self.layout.heaps).iter().map(|d| d.SizeInBytes).sum();
        COUNT[LAID_OUT].fetch_add(1, Relaxed);
        LAST[0].store(self.members as u64, Relaxed);
        LAST[1].store(self.own, Relaxed);
        LAST[2].store(held, Relaxed);
        let range = self.layout.range;
        tracing::debug!(
            "alias pool: {:#x}+{:#x} laid out on the host: {} members of {} with pages under them, {} MB with memory of its \
             own each, {} MB in {} heap(s), members overlapping only where the title has them share a page",
            range.0,
            range.1 - range.0,
            self.members,
            self.listed,
            self.own >> 20,
            held >> 20,
            self.layout.heaps.len(),
        );
        self.layout
    }
}

/// How long a refused heap waits for the caches to be let go before it is
/// asked for again; they go on after it.
const GIVE_BACK_FOR: Duration = Duration::from_millis(250);

/// Whether the heap `there` serves for the heap `asked`: of its kind and
/// alignment, no smaller, and no more than a quarter larger.
fn fits(there: &D3D12_HEAP_DESC, asked: &D3D12_HEAP_DESC) -> bool {
    let sizes = asked.SizeInBytes..=asked.SizeInBytes.saturating_add(asked.SizeInBytes / 4);
    there.Flags == asked.Flags && there.Alignment >= asked.Alignment && sizes.contains(&there.SizeInBytes)
}

/// Which of the heaps `there` serves for the heap `asked`: the smallest that
/// [`fits`].
fn best(there: &[D3D12_HEAP_DESC], asked: &D3D12_HEAP_DESC) -> Option<usize> {
    (0..there.len()).filter(|&i| fits(&there[i], asked)).min_by_key(|&i| there[i].SizeInBytes)
}

/// Which of the earlier heaps `there` stay while a new one is made: those a
/// copy holds (`held`), and those that serve for one `lacking`.
fn kept_free(there: &[D3D12_HEAP_DESC], held: &[bool], lacking: &[D3D12_HEAP_DESC]) -> Vec<bool> {
    there.iter().zip(held).map(|(t, &held)| held || lacking.iter().any(|asked| fits(t, asked))).collect()
}

/// [`best`] with no bound on how much larger: for a heap the host refused.
fn large_enough(there: &[D3D12_HEAP_DESC], asked: &D3D12_HEAP_DESC) -> Option<usize> {
    (0..there.len())
        .filter(|&i| {
            let t = &there[i];
            t.Flags == asked.Flags && t.Alignment >= asked.Alignment && t.SizeInBytes >= asked.SizeInBytes
        })
        .min_by_key(|&i| there[i].SizeInBytes)
}

/// Which heap a resource of `desc` goes in on a host whose heaps hold one
/// kind: targets, other textures, buffers.
fn kind(desc: &D3D12_RESOURCE_DESC) -> usize {
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else if (desc.Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)).0 != 0 {
        0
    } else {
        1
    }
}

/// Which of the members `descs` is the copy of the scene the next frame's water
/// reads (module comment). Nothing says so when the pool is laid out: no frame
/// was drawn yet, and the life the title notes for it ends with its own frame's
/// use. But the title has one such texture: R11G11B10, as large as the picture
/// it renders, with a chain of smaller levels that compute programs write
/// (`CS_AlphTransmissionPrefilterMip`). Its others of that format and size have
/// one level, and those with a chain (bloom, the half size copy, sky) are
/// smaller, or drawn to.
fn read_next_frame(descs: &[D3D12_RESOURCE_DESC]) -> Vec<bool> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT;
    let texels = |d: &D3D12_RESOURCE_DESC| d.Width * u64::from(d.Height);
    let chain = |d: &D3D12_RESOURCE_DESC| {
        d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && d.Format == DXGI_FORMAT_R11G11B10_FLOAT
            && d.DepthOrArraySize == 1
            && d.MipLevels > 1
            && (d.Flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).0 != 0
            && (d.Flags & D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET).0 == 0
    };
    let largest = descs.iter().filter(|d| chain(d)).map(texels).max();
    descs.iter().map(|d| chain(d) && Some(texels(d)) == largest).collect()
}

/// `LARP_ALIAS_OWN` (module comment).
fn copy_apart() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_ALIAS_OWN", "the scene's copy for water and glass shares no memory in the alias pool")
}

/// A member to be laid out ([`lay_out`]).
#[derive(Clone)]
struct One {
    address: usize,
    desc: D3D12_RESOURCE_DESC,
    size: u64,
    alignment: u64,
    heap: usize,
    title: usize,
    pages: Vec<[usize; 2]>,
}

/// Members laid out together ([`pack_ones`]).
struct Together {
    by_page: HashMap<[usize; 2], Vec<usize>>,
    /// The end of each heap, and of all with the largest placed first.
    tops: Vec<u64>,
    largest_first: u64,
    offsets: Vec<Option<u64>>,
}

/// Where `ones` lie in their heaps, of which there are `heaps_n`; `said`: what is kept apart is said in the log.
fn pack_ones(ones: &[One], heaps_n: usize, said: bool) -> Together {
    let mut by_page: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (i, one) in ones.iter().enumerate() {
        for &page in &one.pages {
            by_page.entry(page).or_default().push(i);
        }
    }
    let mut shares: Vec<Vec<bool>> = vec![vec![false; ones.len()]; ones.len()];
    for there in by_page.values() {
        for &i in there {
            for &j in there {
                shares[i][j] = i != j;
            }
        }
    }
    if crate::keptatlas::on() {
        // The sun cascades' depth texture is still there in the next frame (`crate::keptatlas`).
        let alone: Vec<bool> = ones
            .iter()
            .map(|o| {
                let d = &o.desc;
                let depth = (d.Flags & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL).0 != 0;
                crate::keptatlas::is_atlas(d.Format.0 as u32, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, depth)
            })
            .collect();
        packing::keep_apart(&mut shares, &alone);
        for one in ones.iter().zip(&alone).filter(|(_, alone)| **alone && said).map(|(one, _)| one) {
            tracing::info!(
                "alias pool: a depth texture of the sun cascades' shape, {}x{}, shares its {} MB with nothing (LARP_CASCADE_TURNS)",
                one.desc.Width,
                one.desc.Height,
                one.size >> 20
            );
        }
    }
    if copy_apart() {
        let alone = read_next_frame(&ones.iter().map(|o| o.desc).collect::<Vec<_>>());
        packing::keep_apart(&mut shares, &alone);
        for one in ones.iter().zip(&alone).filter(|(_, alone)| **alone && said).map(|(one, _)| one) {
            tracing::info!(
                "alias pool: the scene's copy for water and glass, {}x{} with {} levels, shares its {} MB with nothing (LARP_ALIAS_OWN)",
                one.desc.Width,
                one.desc.Height,
                one.desc.MipLevels,
                one.size >> 20
            );
        }
    }
    // In each heap the best of several orders, each member at the lowest
    // offset (0, or the end of one placed) where everything placed that it
    // would overlap shares a page with it.
    let mut tops = vec![0u64; heaps_n];
    let mut largest_first = 0u64;
    // (None: sizes no heap has; those members get memory of their own.)
    let mut offsets: Vec<Option<u64>> = vec![None; ones.len()];
    for (heap, top) in tops.iter_mut().enumerate() {
        let here: Vec<usize> = (0..ones.len()).filter(|&i| ones[i].heap == heap).collect();
        let items: Vec<packing::Item> =
            here.iter().map(|&i| packing::Item { size: ones[i].size, alignment: ones[i].alignment }).collect();
        let shares: Vec<Vec<bool>> = here.iter().map(|&i| here.iter().map(|&j| shares[i][j]).collect()).collect();
        if let Some(packed) = packing::pack(&items, &shares) {
            *top = packed.top;
            largest_first += packed.largest_first;
            for (&i, &at) in here.iter().zip(&packed.offsets) {
                offsets[i] = Some(at);
            }
        }
    }
    Together { by_page, tops, largest_first, offsets }
}

/// The layout of reservation `range`, the pool's `placement`th, for
/// `members` (module comment).
/// `free`: heaps of earlier placements that nothing of the title's lies in
/// any more, the [`best`] of them taken. Its heaps are had after
/// ([`Making::fill`]).
fn lay_out(
    host: &crate::host::Host,
    members: &BTreeMap<usize, Member>,
    range: (usize, usize),
    placement: u64,
    free: Vec<ID3D12Heap>,
    pages: Vec<(usize, [usize; 2])>,
    changes: u64,
) -> Making {
    // (The pages come in address order.)
    let under = |from: usize, to: usize| {
        let first = pages.partition_point(|p| p.0 < from & !(PAGE - 1));
        pages[first..].iter().take_while(move |p| p.0 < to).map(|p| p.1)
    };
    let one_heap = host.caps.resource_heap_tier >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let mut ones: Vec<One> = Vec::new();
    for (&address, m) in members.range(range.0..range.1) {
        // One the title gave no pages has no memory of the pool's.
        let mine: Vec<[usize; 2]> = under(address, m.end).collect();
        if mine.is_empty() {
            continue;
        }
        let (size, alignment) = if m.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
            (m.desc.Width.next_multiple_of(PAGE as u64), PAGE as u64)
        } else {
            // SAFETY: a plain query on a live device.
            let info = unsafe { host.device.GetResourceAllocationInfo(0, &[m.desc]) };
            if info.SizeInBytes == u64::MAX || info.Alignment == 0 {
                continue;
            }
            // What it takes made castable, where the host says: no less
            // than that.
            let castable = castable_info(host, &m.desc, &m.casts);
            (
                info.SizeInBytes.max(castable.map_or(0, |c| c.0)),
                info.Alignment.max(castable.map_or(0, |c| c.1)).max(PAGE as u64),
            )
        };
        let heap = if one_heap { 0 } else { kind(&m.desc) };
        ones.push(One { address, desc: m.desc, size, alignment, heap, title: m.end - address, pages: mine });
    }
    let heaps_n = if one_heap { 1 } else { 3 };
    // With `LARP_POOL_USED` those no play has used are left out, once that is known of this layout.
    let mut whole = None;
    let mut named = None;
    if used::on() {
        let kinds: Vec<u64> = ones.iter().map(|o| used::kind(&o.desc, o.size)).collect();
        let name = used::mark(&kinds);
        let textures = ones.iter().map(|o| o.desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER);
        let used::Placed { now: placed, would } = used::placed(&name, placement, &textures.zip(kinds.iter().copied()).collect::<Vec<_>>());
        named = Some((name, ones.iter().zip(&kinds).zip(0..).map(|((o, &kind), n)| (o.address, (n, kind, o.size))).collect()));
        let heap_mb = |ones: &[One]| pack_ones(ones, heaps_n, false).tops.iter().sum::<u64>();
        if let Some(would) = would {
            let of_list: Vec<One> = ones.iter().zip(&would).filter(|(_, placed)| **placed).map(|(o, _)| o.clone()).collect();
            tracing::info!(
                "alias pool: with the list as it is now {} of {} members would have a place: {} MB of heap, {} with all (LARP_POOL_USED)",
                of_list.len(),
                ones.len(),
                heap_mb(&of_list) >> 20,
                heap_mb(&ones) >> 20
            );
        }
        if placed.contains(&false) {
            whole = Some((ones.len(), heap_mb(&ones)));
            let mut placed = placed.into_iter();
            ones.retain(|_| placed.next().unwrap_or(true));
        }
    }
    let start = Instant::now();
    let Together { by_page, tops, largest_first, offsets } = pack_ones(&ones, heaps_n, true);
    if let Some((members, bytes)) = whole {
        tracing::info!(
            "alias pool: laid out for {} of its {members} members: {} MB of heap, {} with all (LARP_POOL_USED)",
            ones.len(),
            tops.iter().sum::<u64>() >> 20,
            bytes >> 20
        );
    }
    let sum = |of: &dyn Fn(&One) -> u64| ones.iter().map(of).sum::<u64>() >> 20;
    tracing::info!(
        "alias pool: {} members packed in {} ms: {} MB of heap ({} MB placed largest first alone) over {} MB of the title's \
         pages; with memory of its own each {} MB, of the title's {} MB",
        ones.len(),
        start.elapsed().as_millis(),
        tops.iter().sum::<u64>() >> 20,
        largest_first >> 20,
        (by_page.len() * PAGE) >> 20,
        sum(&|o| o.size),
        sum(&|o| o.title as u64),
    );
    if *DUMP {
        let mut names: Vec<[usize; 2]> = by_page.keys().copied().collect();
        names.sort_unstable();
        for (one, at) in ones.iter().zip(&offsets) {
            let pages = one.pages.iter().map(|page| names.binary_search(page).unwrap_or(usize::MAX));
            let (d, at) = (&one.desc, at.map_or(-1, |at| at as i64));
            tracing::info!(
                "{MEMBER_LINE}{}x{}x{} dim {} mips {} f{} flags {:#x} samples {} host {} on {} title {} heap {} at {at} pages {} address {:#x}",
                d.Width,
                d.Height,
                d.DepthOrArraySize,
                d.Dimension.0,
                d.MipLevels,
                d.Format.0,
                d.Flags.0,
                d.SampleDesc.Count,
                one.size,
                one.alignment,
                one.title,
                one.heap,
                runs(pages),
                one.address,
            );
            if one.size >= 4 * one.title as u64 && one.size >= 1 << 20 {
                tracing::info!("alias pool: that member made otherwise would take: {}", otherwise(host, d));
            }
        }
    }
    let flags: [D3D12_HEAP_FLAGS; 3] = if one_heap {
        [D3D12_HEAP_FLAG_NONE; 3]
    } else {
        [D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS]
    };
    let asked = tops
        .iter()
        .enumerate()
        .map(|(n, &top)| {
            let top = top.max(PAGE as u64).next_multiple_of(PAGE as u64);
            let alignment = ones.iter().filter(|o| o.heap == n).map(|o| o.alignment).max().unwrap_or(PAGE as u64);
            D3D12_HEAP_DESC {
                SizeInBytes: top.next_multiple_of(alignment),
                Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                Alignment: alignment,
                Flags: flags[n],
            }
        })
        .collect();
    let places = ones
        .iter()
        .zip(&offsets)
        .filter_map(|(o, at)| Some((o.address, Place { heap: o.heap, offset: (*at)?, desc: o.desc })))
        .collect();
    Making {
        layout: Layout { range, placement, heaps: Vec::new(), places, named },
        asked,
        free,
        members: ones.len(),
        own: ones.iter().map(|o| o.size).sum(),
        listed: members.range(range.0..range.1).count(),
        changes,
        pages,
    }
}

/// `LARP_ALIAS_POOL_DUMP=1`: with it, a line for each member as the pool is
/// laid out ([`lay_out`]), in every build: what is needed to pack them again
/// offline (`tests::a_dumped_pool_packed_again`).
static DUMP: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var("LARP_ALIAS_POOL_DUMP").is_ok_and(|v| v.trim() == "1"));
const MEMBER_LINE: &str = "alias pool member: ";

/// Numbers as runs, `a-b` or `a`, with commas.
fn runs(numbers: impl Iterator<Item = usize>) -> String {
    let mut out: Vec<(usize, usize)> = Vec::new();
    for n in numbers {
        match out.last_mut() {
            Some(run) if run.1.checked_add(1) == Some(n) => run.1 = n,
            _ => out.push((n, n)),
        }
    }
    let one = |&(a, b): &(usize, usize)| if a == b { a.to_string() } else { format!("{a}-{b}") };
    out.iter().map(one).collect::<Vec<_>>().join(",")
}

/// What a texture of `desc` takes on this card with other flags or another
/// layout, for the dump: an RDNA 1 card gives a small volume that shaders
/// write 64 KiB for each of its slices, an RDNA 4 card a sixteenth of that.
fn otherwise(host: &crate::host::Host, desc: &D3D12_RESOURCE_DESC) -> String {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_TEXTURE_LAYOUT_64KB_STANDARD_SWIZZLE,
    };
    let kinds = [
        ("without unordered access", D3D12_RESOURCE_DESC { Flags: desc.Flags & !D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..*desc }),
        ("with simultaneous access", D3D12_RESOURCE_DESC { Flags: desc.Flags | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, ..*desc }),
        ("with the standard swizzle", D3D12_RESOURCE_DESC { Layout: D3D12_TEXTURE_LAYOUT_64KB_STANDARD_SWIZZLE, ..*desc }),
    ];
    let one = |(name, desc): &(&str, D3D12_RESOURCE_DESC)| {
        // SAFETY: a plain query on a live device.
        let bytes = unsafe { host.device.GetResourceAllocationInfo(0, &[*desc]) }.SizeInBytes;
        if bytes == u64::MAX { format!("{name} refused") } else { format!("{name} {} KB", bytes >> 10) }
    };
    kinds.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Whether the alias pool's heaps are kept at the highest residency priority, so the
/// system pages other memory out first when the card is short of room
/// (`LARP_RESIDENCY_ALIAS_POOL`: on unless `0`).
pub(crate) fn alias_pool_high() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = std::env::var("LARP_RESIDENCY_ALIAS_POOL").map_or(true, |v| v.trim() != "0");
        tracing::info!(on, "alias pool: heaps at the highest residency priority (LARP_RESIDENCY_ALIAS_POOL)");
        on
    });
    *ON
}

/// `object`, a heap or a committed resource, is among the last the system
/// moves to the PC's memory when the card is past its budget, and brought back if it is there.
/// (At `D3D12_RESIDENCY_PRIORITY_HIGH`, as before, a pool once there stayed: `crate::seat`.)
pub(crate) fn stay_on_card(host: &crate::host::Host, object: &impl windows::core::Interface) {
    rank(host, object, rank_of_pool(crate::seat::asked()));
}

fn rank_of_pool(seated: bool) -> D3D12_RESIDENCY_PRIORITY {
    if seated { D3D12_RESIDENCY_PRIORITY_MAXIMUM } else { D3D12_RESIDENCY_PRIORITY_HIGH }
}

/// `LARP_TARGETS_BELOW_POOL`, where it is set: whether the textures the card writes that lie in memory of
/// their own rank below the pool, on the cards on which they are ranked at all (`crate::heaps::small`).
/// Unset they do ([`below_pool`]); what is set by hand has the pool asked about in play too (`crate::seat`).
pub(crate) fn targets_below_pool() -> Option<bool> {
    static BELOW: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    *BELOW.get_or_init(|| below_of(std::env::var("LARP_TARGETS_BELOW_POOL").ok().as_deref()))
}

fn below_of(asked: Option<&str>) -> Option<bool> {
    match asked?.trim() {
        "1" | "on" => Some(true),
        "0" | "off" => Some(false),
        _ => None,
    }
}

/// Whether they do, by [`targets_below_pool`]: unless `0` is asked for. Ranked as the pool, as in 1.0.14, they
/// are in its way when it is made anew on a full card, and it lands in the PC's memory: held to 6 GB, an RX 5700 XT
/// had 22 of its 118 pools made in play there or taken for the card's wrongly, and none of 63 ranked above them.
fn below_pool(asked: Option<bool>) -> bool {
    asked.unwrap_or(true)
}

/// The rank of the other textures the card writes ([`below_pool`]).
pub(crate) fn rank_of_targets() -> D3D12_RESIDENCY_PRIORITY {
    static SAID: std::sync::Once = std::sync::Once::new();
    let below = below_pool(targets_below_pool());
    SAID.call_once(|| {
        tracing::info!(
            "card memory: render targets outside the shared pool rank {} it (LARP_TARGETS_BELOW_POOL={})",
            if below { "below" } else { "as high as" },
            u8::from(below)
        );
    });
    rank_beside_pool(below, crate::seat::asked())
}

fn rank_beside_pool(below: bool, seated: bool) -> D3D12_RESIDENCY_PRIORITY {
    if below { D3D12_RESIDENCY_PRIORITY_HIGH } else { rank_of_pool(seated) }
}

#[test]
fn targets_rank_below_the_pool_unless_asked_not_to() {
    let below = |v| below_pool(below_of(v));
    assert_eq!([None, Some(""), Some("x"), Some("1"), Some(" on ")].map(below), [true; 5]);
    assert_eq!([Some("0"), Some(" off ")].map(below), [false; 2]);
    // By itself it does not have the pool asked about in play: a long frame.
    assert_eq!([None, Some(""), Some("0"), Some("1")].map(|v| below_of(v).is_some()), [false, false, true, true]);
    assert_eq!(rank_beside_pool(false, true), rank_of_pool(true));
    assert!(rank_beside_pool(true, true).0 < rank_of_pool(true).0);
    // Without the seat the pool is no higher than they are, either way.
    assert_eq!([false, true].map(|below| rank_beside_pool(below, false)), [rank_of_pool(false); 2]);
}

pub(crate) fn rank(
    host: &crate::host::Host,
    object: &impl windows::core::Interface,
    priority: windows::Win32::Graphics::Direct3D12::D3D12_RESIDENCY_PRIORITY,
) {
    use windows::Win32::Graphics::Direct3D12::*;
    let (Ok(device), Ok(pageable)) = (host.device.cast::<ID3D12Device1>(), object.cast::<ID3D12Pageable>()) else {
        return;
    };
    // SAFETY: one live pageable and one priority for it.
    let asked = unsafe {
        device.SetResidencyPriority(1, [Some(pageable)].as_ptr(), [priority].as_ptr())
    };
    if let Err(error) = asked {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(?error, "card memory: a residency priority stays the default (said once)"));
    }
}

/// The size and alignment of a texture of `desc` made castable to `casts`,
/// where there are any and the host has the call that says.
fn castable_info(host: &crate::host::Host, desc: &D3D12_RESOURCE_DESC, casts: &[u32]) -> Option<(u64, u64)> {
    use windows::Win32::Graphics::Direct3D12::{D3D12_MIP_REGION, D3D12_RESOURCE_DESC1, ID3D12Device12};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::Interface;
    if casts.is_empty() {
        return None;
    }
    let device: ID3D12Device12 = host.device.cast().ok()?;
    let desc1 = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    };
    let formats: Vec<DXGI_FORMAT> = casts.iter().map(|&f| DXGI_FORMAT(f as i32)).collect();
    let (count, list) = (formats.len() as u32, formats.as_ptr());
    // SAFETY: one description, its one list of `count` formats.
    let info = unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1, Some(&count), Some(&list), None) };
    (info.SizeInBytes != u64::MAX && info.Alignment != 0).then_some((info.SizeInBytes, info.Alignment))
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let c: [u64; COUNTS] = std::array::from_fn(|i| COUNT[i].load(Relaxed));
    let members = state().as_ref().map_or(0, |s| s.members.len());
    tracing::debug!(
        "memory of the alias pool, shared on the host (on: {}): {members} title objects in it now; layouts made {}, the last \
         of {} members, {} MB with memory of its own each, {} MB in its heaps; host copies placed in a heap since the start: \
         {} textures, {} buffers; made with memory of their own: {} not in the layout (made after it), {} of another \
         description than laid out, {} whose placement the host refused (each expected 0); layouts put off because the \
         pages' table was busy {}, heaps refused {}",
        u8::from(crate::cardmem::share_pool()),
        c[LAID_OUT],
        LAST[0].load(Relaxed),
        LAST[1].load(Relaxed) >> 20,
        LAST[2].load(Relaxed) >> 20,
        c[PLACED_TEXTURES],
        c[PLACED_BUFFERS],
        c[LATE],
        c[UNLIKE],
        c[REFUSED],
        c[BUSY],
        c[NO_HEAP],
    );
}

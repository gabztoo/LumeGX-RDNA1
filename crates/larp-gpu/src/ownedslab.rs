//! Host copies of memory the GPU owns outside the title's alias pool
//! (`crate::shadow`'s owned copies), placed in heaps shared by many.
//!
//! Each such copy was a committed buffer of its own. Making one is a call
//! into the kernel, 1 to 3 ms on an RTX 5060, on the title's render thread
//! that binds the view asking for it. A frame reset made about 210 of them
//! in one frame (190 to 370 ms of the reset's stall), and the world's entry
//! 2,320 (640 ms). Placing a buffer in a heap made already takes
//! microseconds.
//!
//! A copy is placed at the next free offset of the heap made last, and a
//! range is never placed twice: a heap is zeroed when it is made, so a copy
//! starts with zeroed bytes, as a committed buffer did. When a copy does not
//! fit, a new heap is made and the last one is let go here: each placed copy
//! holds its heap (`crate::poolheap::hold`), so a heap goes with the last
//! copy in it, after the card is done with that copy. A copy larger than
//! [`LARGEST`] is committed as before, and so is one whose heap or placement
//! the host refuses.
//!
//! **What heaps keep.** A copy that lives on keeps its whole heap, with the
//! ranges of copies gone before it. So the bytes of the copies alive
//! (`Counts::live`) and of the heaps they keep (`Counts::kept`) are
//! counted, and a heap is made only while the heaps kept, with it, stay
//! within twice the copies alive and [`SLACK`] ([`Shape::may_grow`]; five
//! times for the small ones below). Past that a
//! copy is committed on its own until copies are let go. So the heaps
//! kept never pass twice the most bytes of copies alive at once, the slack
//! and the heap being filled; a committed buffer each kept the bytes alive.
//!
//! # Small ones sharing their 64 KiB (`LARP_SHARE_WRITTEN`, on by default on AMD cards with memory of their own)
//!
//! D3D12 places a buffer on 64 KiB, and nine in ten of these copies are of
//! 4 KiB or less. With the switch those are parts of one buffer of 2 MB
//! ([`SMALL`]), each `base` bytes in, behind the one before it.
//!
//! **One buffer, not one each over the same 64 KiB.** Buffers placed so must
//! never be in use together, whatever bytes each is used for: "only a single
//! overlapping resource can be used at a time" (`CreatePlacedResource`), and
//! what is invalidated "cannot go any smaller than resource alignment
//! granularities", 64 KiB for a buffer. Parts of one buffer may be: "any
//! number of read operations and up to one write operation concurrently as
//! long as the read regions do not intersect the write regions" (Enhanced
//! Barriers, "Single-Queue Simultaneous Access").
//!
//! The buffer is made without a resource state (`crate::host` `parts_buffer`):
//! with one, a list could not have it read and written at once.
//!
//! **One queue writes.** Two queues must not write one buffer at the same
//! time, and which copies a shader writes is not known for all. So with the
//! switch the title's compute queues' lists run on the graphics queue
//! (`crate::queues`), what the CPU wrote goes up there too and not on the
//! copy queue (`crate::host`), and with the title's async compute asked for
//! nothing is shared.
//!
//! **What names a copy by its buffer.** The title's barriers of buffers name
//! no resource on the host: they are global barriers with the title's own
//! sync and access (`crate::barriers`). A title copy between two such copies
//! is within one resource and goes through a buffer of the list's
//! (`crate::list`); the layer's card copies, which hold each buffer in one
//! state, leave them out; the width a view is cut at is the copy's end
//! (`crate::shadow`, `host_shape`).
//!
//! **Zeroed.** As above: a range is given out once, of a buffer made zeroed.
//!
//! **Views.** Bytes begin on [`GRID`]: of 512 (a texture's bytes copied out
//! of or into a buffer), 256 (constants), 16 (raw views, which structured
//! views are made as) and 12 (the typed element that is no power of two). A
//! view shaders write through ends with its copy ([`crate::shadow`], `left`),
//! root views too, so no write reaches a neighbour; a hidden counter is never
//! given to the host.
//!
//! **Past the end.** As uploaded copies: [`ZEROS`] behind each, the last
//! 64 KiB of the buffer nobody's, and none of it where `LARP_ROOT_END=0` lets
//! root buffers be read without an end.
//!
//! What the CPU reads back (`crate::copyback`), windows and the alias pool's
//! buffers are not packed.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, ID3D12Heap, ID3D12Resource,
};

/// The bytes of a heap.
const HEAP: u64 = 16 << 20;
/// The largest copy placed: one heap holds 16 of them at least.
const LARGEST: u64 = 1 << 20;
/// A buffer's placement alignment.
const ALIGN: u64 = 1 << 16;
/// What the heaps kept may hold past twice the copies alive.
const SLACK: u64 = 64 << 20;
/// The largest copy that shares its 64 KiB.
const SMALL: u64 = 4 << 10;
/// What the bytes of one that does begin on in its buffer (module notes).
const GRID: u64 = 1536;
/// The zeros behind them that are the copy's too: past every offset the
/// title's programs with root views name (`crate::uppack`).
const ZEROS: u64 = 3 << 10;
/// What such a copy ends on: a constant view's step.
const TAIL: u64 = 256;

const _: () = assert!(GRID.is_multiple_of(512) && GRID.is_multiple_of(12));

/// How copies are placed: a buffer each, on [`ALIGN`], or as parts of one.
struct Shape {
    /// The bytes of a heap (of the one buffer), and of it those given out.
    heap: u64,
    given: u64,
    /// The largest copy placed.
    largest: u64,
    /// What the heaps kept may come to: so many times the copies alive, and `slack`.
    times: u64,
    slack: u64,
    share: bool,
}

const APART: Shape = Shape { heap: HEAP, given: HEAP, largest: LARGEST, times: 2, slack: SLACK, share: false };
/// (A constant view reads 64 KiB from where it begins: the last are nobody's.)
/// (One that finds no room takes 64 KiB, nine times its bytes at the least. So the buffers may keep more
/// than the larger copies' heaps: at twice the copies alive, a third of them were on 64 KiB again after an
/// hour in a model of players' runs, and at five times what is kept is little over half of that at the most.)
const SHARED: Shape =
    Shape { heap: 2 << 20, given: (2 << 20) - ALIGN, largest: SMALL, times: 5, slack: 8 << 20, share: true };
/// The most bytes of its buffer a small copy takes.
const TAKES: u64 = (SMALL + ZEROS).next_multiple_of(TAIL);
const _: () = assert!(9 * TAKES <= ALIGN);

/// Where a copy goes in a heap: its buffer from `line` on, the copy's bytes
/// in that from `base` to `width`; `next`: the first byte after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Spot {
    line: u64,
    base: u64,
    width: u64,
    next: u64,
}

/// The bytes of copies placed and alive, and of the heaps that hold them
/// (with the one placed in now).
#[derive(Default)]
struct Counts {
    live: AtomicU64,
    kept: AtomicU64,
}

static COUNTS: Counts = Counts {
    live: AtomicU64::new(0),
    kept: AtomicU64::new(0),
};

/// A heap's share of `Counts::kept`, given back when the last copy in it
/// and the heap's turn as the one placed in are over.
struct Book {
    counts: &'static Counts,
    heap: u64,
}

impl Drop for Book {
    fn drop(&mut self) {
        self.counts.kept.fetch_sub(self.heap, Relaxed);
    }
}

/// A copy's place: kept with the copy, it counts the copy's bytes as alive
/// and its heap as kept until the copy is let go.
pub(crate) struct Placed {
    book: Arc<Book>,
    bytes: u64,
    /// Its share of the counts of true bytes ([`place`]).
    _true: Option<crate::truebytes::Counted>,
}

impl Drop for Placed {
    fn drop(&mut self) {
        self.book.counts.live.fetch_sub(self.bytes, Relaxed);
    }
}

impl Shape {
    /// Where in a heap whose next free offset is `next` a buffer of `size`
    /// bytes goes; `None` if it does not fit.
    fn fit(&self, next: u64, size: u64) -> Option<Spot> {
        let (line, base, width) = if self.share {
            let base = next.checked_next_multiple_of(GRID)?;
            (0, base, base.checked_add(size.checked_add(ZEROS)?.checked_next_multiple_of(TAIL)?)?)
        } else {
            (next.checked_next_multiple_of(ALIGN)?, 0, size.checked_next_multiple_of(ALIGN)?)
        };
        let end = line.checked_add(width)?;
        (end <= self.given).then_some(Spot { line, base, width, next: end })
    }

    /// Whether one more heap may be made for a copy that takes `size` bytes,
    /// with `live` bytes of copies alive and `kept` bytes of heaps kept.
    fn may_grow(&self, live: u64, kept: u64, size: u64) -> bool {
        kept.saturating_add(self.heap) <= live.saturating_add(size).saturating_mul(self.times).saturating_add(self.slack)
    }
}

/// The heap placed in now, and its next free offset.
struct Now<H> {
    heap: H,
    next: u64,
    book: Arc<Book>,
}

/// The heaps copies are placed in, of `H` (a host heap; the one buffer of
/// small copies; a stand-in in the tests).
struct Slabs<H> {
    shape: Shape,
    counts: &'static Counts,
    now: Option<Now<H>>,
}

/// What a placement gave: the heap, the place in it and the place to keep with
/// the copy (`None`: commit it on its own), and the heap placed in before,
/// if it was let go, to drop once the lock is let go: it may be the last
/// reference to the heap, and its release waits in the driver.
struct Placing<H> {
    placed: Option<(H, Spot, Placed)>,
    gone: Option<H>,
}

impl<H: Clone> Slabs<H> {
    /// A heap and an offset in it, never placed before, for a buffer of
    /// `size` bytes, made by `make` if the last does not hold it; no
    /// placement for a copy to commit on its own.
    fn place(&mut self, size: u64, make: impl FnOnce() -> Option<H>) -> Placing<H> {
        let mut out = Placing { placed: None, gone: None };
        if size == 0 || size > self.shape.largest {
            return out;
        }
        let counts = self.counts;
        let placed = |book: &Arc<Book>, spot: &Spot| {
            let bytes = spot.width - spot.base;
            counts.live.fetch_add(bytes, Relaxed);
            Placed { book: book.clone(), bytes, _true: None }
        };
        if let Some(n) = self.now.as_mut()
            && let Some(spot) = self.shape.fit(n.next, size)
        {
            n.next = spot.next;
            out.placed = Some((n.heap.clone(), spot, placed(&n.book, &spot)));
            return out;
        }
        // The last heap is let go here: the copies in it hold it. Its book
        // goes now (an atomic); the heap after the lock.
        out.gone = self.now.take().map(|n| n.heap);
        let Some(spot) = self.shape.fit(0, size) else { return out };
        if !self.shape.may_grow(counts.live.load(Relaxed), counts.kept.load(Relaxed), spot.width) {
            return out;
        }
        let Some(heap) = make() else { return out };
        counts.kept.fetch_add(self.shape.heap, Relaxed);
        let book = Arc::new(Book { counts, heap: self.shape.heap });
        out.placed = Some((heap.clone(), spot, placed(&book, &spot)));
        self.now = Some(Now { heap, next: spot.next, book });
        out
    }
}

static SLABS: Mutex<Slabs<ID3D12Heap>> = Mutex::new(Slabs { shape: APART, counts: &COUNTS, now: None });
/// The small ones' buffers, and their counts.
static SMALLS: Mutex<Slabs<ID3D12Resource>> = Mutex::new(Slabs { shape: SHARED, counts: &SMALL_COUNTS, now: None });
static SMALL_COUNTS: Counts = Counts { live: AtomicU64::new(0), kept: AtomicU64::new(0) };

/// Whether small copies share their 64 KiB (`LARP_SHARE_WRITTEN`): by the card, once ([`chosen`]).
pub(crate) fn shares() -> bool {
    SHARES.on(|| chosen(None).on)
}

pub(crate) static SHARES: crate::memsaves::Choice = crate::memsaves::Choice::new();

/// `LARP_SHARE_WRITTEN`: `auto`, on AMD cards with memory of their own; `1`, on any; `0`. Never where root buffers have
/// no end (`LARP_ROOT_END=0`), nor with the title's async compute asked for (`LARP_ASYNC_COMPUTE=1`): one queue writes
/// (module notes). `caps`: none where the card is not known yet.
pub(crate) fn chosen(caps: Option<&crate::caps::Caps>) -> crate::caps::Resolved {
    use crate::caps::Switch;
    let auto = match caps {
        None => (false, "the card is not known"),
        Some(caps) if !crate::memsaves::own_memory(caps) => (false, "no card memory of its own, or it does not tell"),
        Some(caps) if !caps.amd() => (false, "not an AMD card: measured on those alone"),
        Some(_) => (true, "an AMD card with memory of its own"),
    };
    let never = never(larp_shader::emit::root_end(), std::env::var("LARP_ASYNC_COMPUTE").ok().as_deref());
    crate::memsaves::choose("LARP_SHARE_WRITTEN", Switch::from_env_or("LARP_SHARE_WRITTEN", Switch::Auto), auto, never)
}

/// What rules sharing out.
fn never(root_end: bool, async_compute: Option<&str>) -> Option<&'static str> {
    match async_compute.map(str::trim) {
        _ if !root_end => Some("LARP_ROOT_END=0"),
        Some("1" | "on") => Some("LARP_ASYNC_COMPUTE=1"),
        _ => None,
    }
}

/// Small copies that found no place in a shared buffer since the start: each took 64 KiB.
static NO_PLACE: AtomicU64 = AtomicU64::new(0);

/// For the card's memory lines, with `LARP_SHARE_WRITTEN` on: what the shared buffers take on the card, whole,
/// beside what lies in them.
pub(crate) fn line() -> Option<String> {
    let [live, kept] = [&SMALL_COUNTS.live, &SMALL_COUNTS.kept].map(|c| c.load(Relaxed));
    shares().then(|| said(live, kept, NO_PLACE.load(Relaxed), crate::uppack::read_as_root_constants()))
}

fn said(live: u64, kept: u64, no_place: u64, constants: u64) -> String {
    format!(
        "small copies the card writes, parts of shared buffers (LARP_SHARE_WRITTEN): {} buffers take {} MB of the card, {:.1} MB \
         of it copies alive; since the start {no_place} found no place there and took 64 KB; parts read as root constants \
         {constants} (should be 0)",
        kept / SHARED.heap,
        kept >> 20,
        live as f64 / f64::from(1 << 20)
    )
}

/// What a copy's bytes lie in.
pub(crate) enum In {
    /// A buffer of its own, to be placed at `at` of `heap`.
    Heap { heap: ID3D12Heap, at: u64 },
    /// A buffer shared with others.
    Buffer(ID3D12Resource),
}

/// A copy's place.
pub(crate) struct Place {
    pub(crate) place: In,
    /// Where the copy's bytes begin in its buffer, and where they end.
    pub(crate) base: u64,
    pub(crate) width: u64,
    /// To keep with the copy.
    pub(crate) placed: Placed,
}

/// A place never given before for a buffer of `size` bytes, among small ones
/// sharing their 64 KiB if it `may_share`; `None` for a copy to commit on
/// its own.
pub(crate) fn place(size: u64, may_share: bool) -> Option<Place> {
    let small = || {
        let whole = || crate::host::host()?.parts_buffer(crate::hostmem::Pool::Copies, SHARED.heap);
        let (buffer, spot, placed) = place_in(&SMALLS, size, || {
            crate::shortmem::may_ask(crate::shortmem::Of::Card, SHARED.heap).then(whole).flatten().inspect(|b| {
                crate::host::name(b, || "small copies of memory the GPU owns".to_owned());
            })
        })?;
        Some(Place { place: In::Buffer(buffer), base: spot.base, width: spot.width, placed })
    };
    let own = || {
        let (heap, spot, placed) = place_in(&SLABS, size, || make(APART.heap))?;
        Some(Place { place: In::Heap { heap, at: spot.line }, base: 0, width: spot.width, placed })
    };
    if may_share && size <= SMALL && shares() {
        let shared = small();
        NO_PLACE.fetch_add(shared.is_none().into(), Relaxed);
        return shared.or_else(own);
    }
    own()
}

fn place_in<H: Clone>(slabs: &Mutex<Slabs<H>>, size: u64, make: impl FnOnce() -> Option<H>) -> Option<(H, Spot, Placed)> {
    let p = slabs.lock().unwrap_or_else(|e| e.into_inner()).place(size, make);
    // After the lock: the heap let go may be released here.
    drop(p.gone);
    let (heap, spot, mut placed) = p.placed?;
    placed._true = Some(crate::truebytes::count(crate::truebytes::Of::Written, size, placed.bytes));
    Some((heap, spot, placed))
}

fn make(bytes: u64) -> Option<ID3D12Heap> {
    let host = crate::host::host()?;
    if !crate::shortmem::may_ask(crate::shortmem::Of::Card, bytes) {
        return None;
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: 0,
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    };
    let mut heap: Option<ID3D12Heap> = None;
    let _made = crate::slowframes::making();
    // SAFETY: plain creation.
    let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        if let Err(e) = &made {
            crate::shortmem::refused(crate::shortmem::Of::Card, bytes, e);
        }
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(error = ?made.err(), "host copies: no heap to place them in: each is made on its own (said once)")
        });
        return None;
    };
    crate::shortmem::granted(crate::shortmem::Of::Card, bytes);
    crate::lastchanges::note(crate::lastchanges::Kind::OtherHeapMade, bytes >> 10);
    crate::hostmem::heap(crate::hostmem::Pool::Copies, &heap);
    crate::host::name(&heap, || "host copies of memory the GPU owns".to_owned());
    tracing::debug!(
        mb = bytes >> 20,
        live_mb = COUNTS.live.load(Relaxed) >> 20,
        kept_mb = COUNTS.kept.load(Relaxed) >> 20,
        small_live_mb = SMALL_COUNTS.live.load(Relaxed) >> 20,
        small_kept_mb = SMALL_COUNTS.kept.load(Relaxed) >> 20,
        "host copies: a heap made for copies of memory the GPU owns"
    );
    Some(heap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn counts() -> &'static Counts {
        Box::leak(Box::default())
    }

    #[test]
    fn copies_are_placed_one_after_another_on_64_kib() {
        let fit = |next, size| APART.fit(next, size).map(|s| (s.line, s.next));
        assert_eq!(fit(0, 1), Some((0, ALIGN)));
        assert_eq!(fit(ALIGN, 3 * ALIGN), Some((ALIGN, 4 * ALIGN)));
        assert_eq!(fit(ALIGN + 1, ALIGN), Some((2 * ALIGN, 3 * ALIGN)));
    }

    #[test]
    fn a_copy_that_does_not_fit_asks_for_a_new_heap() {
        let fit = |next, size| APART.fit(next, size).map(|s| (s.line, s.next));
        assert_eq!(fit(HEAP - ALIGN, ALIGN), Some((HEAP - ALIGN, HEAP)));
        assert_eq!(fit(HEAP - ALIGN, ALIGN + 1), None);
        assert_eq!(fit(HEAP, 1), None);
        assert_eq!(fit(u64::MAX - 1, ALIGN), None);
    }

    #[test]
    fn the_largest_copy_fits_a_fresh_heap_many_times() {
        const { assert!(LARGEST <= HEAP / 16) };
        assert_eq!(APART.fit(0, LARGEST), Some(Spot { line: 0, base: 0, width: LARGEST, next: LARGEST }));
    }

    #[test]
    fn copies_and_heaps_are_counted_until_let_go() {
        let c = counts();
        let mut slabs = Slabs::<u32> {
            shape: APART,
            counts: c,
            now: None,
        };
        let a = slabs.place(1, || Some(1)).placed.unwrap();
        let b = slabs.place(ALIGN + 1, || unreachable!()).placed.unwrap();
        assert_eq!((a.0, a.1.line, b.0, b.1.line), (1, 0, 1, ALIGN));
        assert_eq!(
            (c.live.load(Relaxed), c.kept.load(Relaxed)),
            (3 * ALIGN, HEAP)
        );
        assert!(slabs.place(LARGEST + 1, || unreachable!()).placed.is_none());
        drop((a, b));
        assert_eq!(c.live.load(Relaxed), 0);
        // The heap placed in now is still kept.
        assert_eq!(c.kept.load(Relaxed), HEAP);
        slabs.now = None;
        assert_eq!(c.kept.load(Relaxed), 0);
    }

    /// The heap let go for a new one comes back to the caller (to be
    /// dropped after the lock), also when no new heap may be made; its
    /// share of the heaps kept goes at once.
    #[test]
    fn the_heap_let_go_is_handed_back() {
        let c = counts();
        let mut slabs = Slabs::<u32> {
            shape: APART,
            counts: c,
            now: None,
        };
        let first = slabs.place(LARGEST, || Some(1));
        assert!(first.gone.is_none());
        let (_, _, keep) = first.placed.unwrap();
        // Fill heap 1, then one more: heap 2 is made and heap 1 handed back.
        let mut alive = vec![keep];
        while slabs.now.as_ref().is_some_and(|n| APART.fit(n.next, LARGEST).is_some()) {
            alive.push(slabs.place(LARGEST, || unreachable!()).placed.unwrap().2);
        }
        let second = slabs.place(LARGEST, || Some(2));
        assert_eq!(second.gone, Some(1));
        assert_eq!(second.placed.as_ref().map(|p| (p.0, p.1.line)), Some((2, 0)));
        drop(alive);
        drop(second);
        // No new heap may be made (nothing alive, the bound reached): the
        // heap let go still comes back.
        c.kept.store(4 * HEAP + SLACK, Relaxed);
        while slabs.now.as_ref().is_some_and(|n| APART.fit(n.next, LARGEST).is_some()) {
            drop(slabs.place(LARGEST, || unreachable!()));
        }
        let refused = slabs.place(LARGEST, || unreachable!());
        assert!(refused.placed.is_none());
        assert_eq!(refused.gone, Some(2));
    }

    /// Places 200,000 copies of 64 KiB, the `n`th let go `life(n)` copies
    /// later (never for `None`), and checks after each that the heaps kept
    /// stay within twice the most copies alive so far, the slack and the
    /// heap being filled. Returns the copies placed, those left to commit,
    /// and the bytes of copies alive and of heaps kept at the end.
    fn churn(life: impl Fn(u32) -> Option<u32>) -> (u32, u32, u64, u64) {
        let c = counts();
        let mut slabs = Slabs::<u32> {
            shape: APART,
            counts: c,
            now: None,
        };
        let mut alive: std::collections::BTreeMap<u32, Vec<Placed>> = Default::default();
        let mut forever = Vec::new();
        let (mut placed, mut committed, mut most) = (0, 0, 0);
        for n in 0..200_000u32 {
            alive.remove(&n);
            match slabs.place(ALIGN, || Some(n)).placed {
                Some((_, _, p)) => {
                    placed += 1;
                    match life(n) {
                        Some(l) => alive.entry(n + l.max(1)).or_default().push(p),
                        None => forever.push(p),
                    }
                }
                None => committed += 1,
            }
            let (live, kept) = (c.live.load(Relaxed), c.kept.load(Relaxed));
            most = most.max(live);
            assert!(
                kept <= 2 * most + SLACK + HEAP,
                "kept {kept} most alive {most} at {n}"
            );
        }
        (
            placed,
            committed,
            c.live.load(Relaxed),
            c.kept.load(Relaxed),
        )
    }

    /// Copies let go after a few hundred others, as a frame's are: all are
    /// placed.
    #[test]
    fn short_lived_copies_are_all_placed() {
        let (placed, committed, _, kept) = churn(|n| Some(200 + n % 300));
        assert_eq!((placed, committed), (200_000, 0));
        // The copies of about two heaps alive at the end.
        assert!(kept <= 3 * HEAP, "kept {kept}");
    }

    /// Lifetimes from one copy to about 100,000, spread: the heaps kept stay
    /// within the bound, and every copy is placed or committed.
    #[test]
    fn staggered_lifetimes_stay_within_the_bound() {
        let (placed, committed, _, _) = churn(|n| Some(n.wrapping_mul(2_654_435_761) % 100_000));
        assert_eq!(placed + committed, 200_000);
    }

    /// One copy in seven kept for good pins every heap: past the bound the
    /// rest are committed on their own, and the heaps kept stay within it.
    #[test]
    fn copies_kept_for_good_fall_back_to_their_own_buffers() {
        let (placed, committed, _, _) = churn(|n| (n % 7 != 0).then_some(300));
        assert!(
            placed > 0 && committed > 0,
            "placed {placed} committed {committed}"
        );
    }

    #[test]
    fn small_copies_lie_behind_each_other_on_the_grid_of_their_buffer() {
        let spot = |base, size: u64| {
            let width = base + (size + ZEROS).next_multiple_of(TAIL);
            Some(Spot { line: 0, base, width, next: width })
        };
        assert_eq!(SHARED.fit(0, 48), spot(0, 48));
        assert_eq!(SHARED.fit(3328, 4096), spot(4608, 4096));
        // One grid from the buffer's start on, across its lines of 64 KiB.
        assert_eq!(SHARED.fit(64_512, 16), spot(64_512, 16));
        assert_eq!(SHARED.fit(64_513, 16), spot(66_048, 16));
        // Never into the heap's last 64 KiB.
        assert!(SHARED.fit(SHARED.given - 7168, 4096).is_some_and(|s| s.next <= SHARED.given));
        assert_eq!(SHARED.fit(SHARED.given - 4096, 4096), None);
    }

    /// The line goes by the buffers, not by what was given out of them: a buffer with one copy left counts whole.
    #[test]
    fn the_line_counts_whole_buffers() {
        let c = counts();
        let mut slabs = Slabs::<u32> { shape: SHARED, counts: c, now: None };
        let mut heaps = 0;
        let mut all: Vec<Placed> = Vec::new();
        while heaps < 4 {
            let made = slabs.place(SMALL, || {
                heaps += 1;
                Some(heaps)
            });
            all.push(made.placed.expect("a place").2);
        }
        all.truncate(1);
        let line = said(c.live.load(Relaxed), c.kept.load(Relaxed), 3, 0);
        assert!(line.contains(": 2 buffers take 4 MB of the card, 0.0 MB of it") && line.contains(" 3 found no place"), "{line}");
    }

    #[test]
    fn small_copies_share_only_where_reads_end_and_one_queue_writes() {
        assert!([None, Some(""), Some("0"), Some("off")].iter().all(|a| never(true, *a).is_none()));
        assert_eq!(never(false, None), Some("LARP_ROOT_END=0"), "a root buffer with no end reads a neighbour");
        assert!([" 1 ", "on"].iter().all(|a| never(true, Some(a)) == Some("LARP_ASYNC_COMPUTE=1")), "two queues would write one buffer");
    }

    /// Wherever a root constant view begins in a copy, the 64 KiB it is read to lie in the buffer; and
    /// the offsets the title's programs name past a copy lie in zeros of its own.
    #[test]
    fn a_constant_view_of_a_small_copy_never_leaves_its_buffer() {
        let mut next = 0;
        let mut last = None;
        while let Some(s) = SHARED.fit(next, 1 + next % SMALL) {
            let size = 1 + next % SMALL;
            assert!(s.base + size + ALIGN <= SHARED.heap && s.width - (s.base + size) >= 2_960, "{s:?}");
            assert!(s.base >= next, "a neighbour's");
            (next, last) = (s.next, Some(s));
        }
        assert!(last.is_some_and(|s| s.next > SHARED.given - 2 * (SMALL + ZEROS + GRID)), "filled to its end");
    }

    /// The sizes of the copies alive in play (in the city: 251 of 24 KB, 3,031
    /// of 7,246 KB) with some made anew: no byte is two copies' or given out
    /// twice in a heap, views of every kind stay on their grid, and what they
    /// take is a tenth of 64 KiB each.
    #[test]
    fn no_byte_is_two_small_copies_and_none_is_given_out_twice() {
        let c = counts();
        let mut slabs = Slabs::<u32> { shape: SHARED, counts: c, now: None };
        let (mut heaps, mut end, mut random, mut left) = (0u32, HashMap::new(), 7u64, 0);
        let mut alive = std::collections::VecDeque::new();
        for n in 0..6_000u64 {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let size = if n % 13 == 0 { 97 } else { 300 + (random >> 33) % 3796 };
            let made = slabs.place(size, || {
                heaps += 1;
                Some(heaps)
            });
            let Some((heap, s, keep)) = made.placed else {
                left += 1;
                continue;
            };
            assert!(s.line == 0 && s.width == s.next && s.next <= SHARED.given);
            assert!([512, 256, 16, 12].iter().all(|&e| s.base.is_multiple_of(e)));
            assert!(s.width - s.base >= size + ZEROS && keep.bytes == s.width - s.base);
            let end = end.entry(heap).or_insert(0);
            assert!(s.base >= *end, "given out before");
            *end = s.next;
            alive.push_back(keep);
            if alive.len() > 3_282 {
                alive.pop_front();
            }
        }
        let kept = c.kept.load(Relaxed);
        assert_eq!(left, 0);
        assert!(kept <= 26 << 20 && kept * 7 < alive.len() as u64 * ALIGN, "{} MB for {}", kept >> 20, alive.len());
        drop(alive);
        assert_eq!((c.live.load(Relaxed), c.kept.load(Relaxed)), (0, SHARED.heap));
        slabs.now = None;
        assert_eq!(c.kept.load(Relaxed), 0);
        assert!(slabs.place(SMALL + 1, || unreachable!()).placed.is_none());
    }

    /// One small copy in 300 kept for good pins its heap: the heaps stay within the bound, the
    /// rest go the way they went before.
    #[test]
    fn small_copies_kept_for_good_stay_within_the_bound() {
        let c = counts();
        let mut slabs = Slabs::<u32> { shape: SHARED, counts: c, now: None };
        let (mut forever, mut most, mut left) = (Vec::new(), 0, 0);
        for n in 0..100_000u32 {
            match slabs.place(2_400, || Some(n)).placed {
                Some((_, _, p)) if n % 300 == 0 => forever.push(p),
                Some(_) => {}
                None => left += 1,
            }
            most = most.max(c.live.load(Relaxed));
            assert!(c.kept.load(Relaxed) <= SHARED.times * most + SHARED.slack + SHARED.heap);
        }
        assert!(left > 0 && !forever.is_empty());
    }

    /// Hours of play as players' logs have it: 2,900 alive, half of them for good, 95 made a minute. The
    /// buffers they leave behind never have more than a few of the rest on 64 KiB again.
    #[test]
    fn small_copies_stay_packed_through_hours_of_play() {
        let c = counts();
        let mut slabs = Slabs::<u32> { shape: SHARED, counts: c, now: None };
        let (mut heaps, mut left, mut random) = (0, 0u32, 7u64);
        let mut alive: Vec<Option<Placed>> = Vec::new();
        for n in 0..2_900 + 4 * 60 * 95 {
            random = random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let made = slabs.place(300 + (random >> 33) % 3796, || {
                heaps += 1;
                Some(heaps)
            });
            left += u32::from(made.placed.is_none());
            let keep = made.placed.map(|p| p.2);
            // (The first half stays; one of the others goes for each new one.)
            match n < 2_900 {
                true => alive.push(keep),
                false => alive[1_450 + (random >> 40) as usize % 1_450] = keep,
            }
        }
        let kept = c.kept.load(Relaxed);
        assert!(left * 50 < 22_800, "{left} on 64 KiB");
        assert!(kept * 2 < alive.len() as u64 * ALIGN, "{} MB kept", kept >> 20);
    }

    /// On the system's software device with the debug layer, or with `LARP_TEST_ON_CARD=1` on the largest card: small copies that are parts of one buffer, each written
    /// through a raw view (stores, atomics, and stores past its end) while the one before it is read as a
    /// root buffer and the one behind it as constants, in one dispatch; then, behind the global barrier the
    /// title's buffer barriers become, each is read. Every copy starts zeroed, has what it was given and no
    /// neighbour's, and the zeros behind it stay.
    #[test]
    #[ignore = "sets the debug layer for the process; the software device or the card, by name"]
    fn parts_of_a_buffer_are_written_while_their_neighbours_are_read() {
        use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, Fxc::D3DCompile};
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        use windows::core::{Interface, s};
        const N: usize = 90;
        const SOURCE: &str = "
            RWByteAddressBuffer own : register(u0);
            RWByteAddressBuffer said : register(u1);
            ByteAddressBuffer before : register(t0);
            cbuffer behind : register(b0) { uint4 c[256]; }
            cbuffer k : register(b1) { uint words; uint seed; uint at; uint round; }
            [numthreads(64, 1, 1)] void main(uint i : SV_DispatchThreadID) {
                uint old;
                if (round == 0) {
                    said.InterlockedOr(at, own.Load(i % words * 4) | before.Load(0) & 0 | c[0].x & 0, old);
                    if (i + 1 < words) own.Store(i * 4, seed + i);
                    own.InterlockedAdd((words - 1) * 4, 1, old);
                    own.Store(words * 4 + i * 4, 0xdeadbeef);
                } else {
                    said.Store(at + i * 4, own.Load(i * 4));
                }
            }";
        let on_card = std::env::var("LARP_TEST_ON_CARD").is_ok_and(|v| v == "1");
        // SAFETY: plain creations on the software adapter; everything lives until its fence is reached.
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).expect("the debug layer");
            debug.expect("the debug layer").EnableDebugLayer();
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter =
                if on_card { crate::uppack::largest_card(&factory) } else { factory.EnumWarpAdapter().expect("an adapter") };
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let info: ID3D12InfoQueue = device.cast().expect("the debug layer's messages");
            info.SetMessageCountLimit(u64::MAX).expect("every message kept");
            let heap_of = |kind, bytes| {
                let desc = D3D12_HEAP_DESC {
                    SizeInBytes: bytes,
                    Properties: D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() },
                    Alignment: 0,
                    Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                };
                let mut heap: Option<ID3D12Heap> = None;
                device.CreateHeap(&desc, &mut heap).expect("a heap");
                heap
            };
            // What is said: a word a copy, then all its bytes and the zeros behind them.
            const ROOM: u64 = 8 << 10;
            let bytes = (N as u64 + 1) * ROOM;
            let out = crate::host::placed_buffer(&device, &heap_of(D3D12_HEAP_TYPE_DEFAULT, 4 << 20).expect("a heap"), 0, bytes).expect("a buffer");
            // The copies, by the slab's own placing.
            let mut slabs = Slabs::<ID3D12Resource> { shape: SHARED, counts: counts(), now: None };
            let copies: Vec<_> = (0..N as u32)
                .map(|n| {
                    let words = 65 + n * 37 % 900;
                    let whole = || {
                        let desc = D3D12_RESOURCE_DESC { Width: SHARED.heap, ..out.GetDesc() };
                        let kind = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                        Some(crate::host::stateless_buffer(&device, &kind, &desc).expect("a buffer"))
                    };
                    let (buffer, spot, keep) = slabs.place(u64::from(words) * 4, whole).placed.expect("a place");
                    (buffer, spot, words, keep)
                })
                .collect();
            assert!(copies.iter().all(|c| c.0 == copies[0].0), "one buffer");
            // One more, written by a copy out of the first in the list that read and wrote the others.
            let (into, spare, _keep) = slabs.place(u64::from(copies[0].2) * 4, || None).placed.expect("a place");
            let back: ID3D12Resource = {
                let desc = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..out.GetDesc() };
                let kind = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
                let mut made = None;
                device
                    .CreateCommittedResource(&kind, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made)
                    .expect("a buffer");
                made.expect("a buffer")
            };
            let views: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2 * N as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                })
                .expect("a view heap");
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            for (n, (buffer, spot, words, ..)) in copies.iter().enumerate() {
                // First as the title's views are, ending with the copy; then over all that is its own.
                for (k, count) in [(0, *words), (1, ((spot.width - spot.base) / 4) as u32)] {
                    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_UAV {
                                FirstElement: spot.base / 4,
                                NumElements: count,
                                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                                ..Default::default()
                            },
                        },
                    };
                    let at = views.GetCPUDescriptorHandleForHeapStart().ptr + (2 * n + k) * step;
                    device.CreateUnorderedAccessView(buffer, None::<&ID3D12Resource>, Some(&desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at });
                }
            }
            let range = D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                NumDescriptors: 1,
                ..Default::default()
            };
            let root = |kind, register| D3D12_ROOT_PARAMETER {
                ParameterType: kind,
                Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 0 } },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            };
            let params = [
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
                root(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
                root(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                root(D3D12_ROOT_PARAMETER_TYPE_CBV, 0),
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 0, Num32BitValues: 4 },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
            ];
            let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 5, pParameters: params.as_ptr(), ..Default::default() };
            let mut blob = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).expect("a root signature");
            let blob = blob.expect("a root signature");
            let code = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let signature: ID3D12RootSignature = device.CreateRootSignature(0, code).expect("a root signature");
            let mut code = None;
            D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), None, None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None)
                .expect("the program");
            let code = code.expect("the program");
            let mut pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::ManuallyDrop::new(Some(signature.clone())),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
                ..Default::default()
            };
            let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&pso).expect("a pipeline");
            std::mem::ManuallyDrop::drop(&mut pso.pRootSignature);
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList7 =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).expect("a list");
            // All writes before, all accesses behind: what the title's own entries come to at most.
            let every = || {
                let g = D3D12_GLOBAL_BARRIER {
                    SyncBefore: D3D12_BARRIER_SYNC_ALL,
                    SyncAfter: D3D12_BARRIER_SYNC_ALL,
                    AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
                    AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
                };
                list.Barrier(&[D3D12_BARRIER_GROUP {
                    Type: D3D12_BARRIER_TYPE_GLOBAL,
                    NumBarriers: 1,
                    Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &g },
                }]);
            };
            let copied = || {
                let g = D3D12_GLOBAL_BARRIER {
                    SyncBefore: D3D12_BARRIER_SYNC_COPY,
                    SyncAfter: D3D12_BARRIER_SYNC_ALL,
                    AccessBefore: D3D12_BARRIER_ACCESS_COPY_DEST,
                    AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
                };
                list.Barrier(&[D3D12_BARRIER_GROUP {
                    Type: D3D12_BARRIER_TYPE_GLOBAL,
                    NumBarriers: 1,
                    Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &g },
                }]);
            };
            let seed = |n: usize| (n as u32 + 1) << 16;
            list.SetDescriptorHeaps(&[Some(views.clone())]);
            list.SetComputeRootSignature(&signature);
            list.SetPipelineState(&pipeline);
            let gpu = |n: usize| copies[n].0.GetGPUVirtualAddress() + copies[n].1.base;
            for round in 0..2u32 {
                // Every third in one go with no barrier among them, so that no copy is read as it is written.
                for third in 0..if round == 0 { 3 } else { 1 } {
                    for n in (0..N).filter(|n| round == 1 || n % 3 == third) {
                        let (_, spot, words, ..) = &copies[n];
                        let table = views.GetGPUDescriptorHandleForHeapStart().ptr + ((2 * n + round as usize) * step) as u64;
                        list.SetComputeRootDescriptorTable(0, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table });
                        list.SetComputeRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
                        list.SetComputeRootShaderResourceView(2, gpu((n + N - 1) % N));
                        list.SetComputeRootConstantBufferView(3, gpu((n + 1) % N));
                        let at = n as u32 * ROOM as u32 + 4 * round;
                        let k = [*words, seed(n), at, round];
                        list.SetComputeRoot32BitConstants(4, 4, k.as_ptr().cast(), 0);
                        let threads = if round == 0 { *words } else { ((spot.width - spot.base) / 4) as u32 };
                        list.Dispatch(threads.div_ceil(64), 1, 1);
                    }
                    every();
                }
            }
            let said = || -> Vec<String> { (0..info.GetNumStoredMessages())
                .filter_map(|i| {
                    let mut len = 0;
                    info.GetMessage(i, None, &mut len).ok()?;
                    let mut bytes = vec![0u64; len.div_ceil(8)];
                    let m = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    info.GetMessage(i, Some(m), &mut len).ok()?;
                    let m = &*m;
                    let bad = m.Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0;
                    bad.then(|| std::ffi::CStr::from_ptr(m.pDescription.cast()).to_string_lossy().into_owned())
                })
                .collect() };
            list.CopyBufferRegion(&into, spare.base, &copies[0].0, copies[0].1.base, u64::from(copies[0].2) * 4);
            copied();
            list.CopyBufferRegion(&back, N as u64 * ROOM, &into, spare.base, spare.width - spare.base);
            list.CopyBufferRegion(&back, 0, &out, 0, N as u64 * ROOM);
            list.Close().unwrap_or_else(|e| panic!("the list does not close: {e}\n{}", said().join("\n")));
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            queue.Signal(&fence, 1).expect("a signal");
            fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).expect("the wait");
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).expect("mapped");
            let row = |n: usize| std::slice::from_raw_parts(at.cast::<u32>().add(n * ROOM as usize / 4), ROOM as usize / 4);
            let words = copies[0].2 as usize;
            assert!(row(N)[..words] == row(0)[1..=words] && row(N)[words..][..ZEROS as usize / 4].iter().all(|&w| w == 0), "copied");
            for (n, (_, spot, words, ..)) in copies.iter().enumerate() {
                let own = ((spot.width - spot.base) / 4) as usize;
                let got = std::slice::from_raw_parts(at.cast::<u32>().add(n * ROOM as usize / 4), 1 + own);
                let threads = words.next_multiple_of(64);
                let want: Vec<u32> =
                    (0..own as u32).map(|i| if i + 1 < *words { seed(n) + i } else if i + 1 == *words { threads } else { 0 }).collect();
                // (The first word: what the copy held as its own threads began, or'ed: nothing of a neighbour's.
                // Some see what others of its dispatch wrote already.)
                let mine = want.iter().take(*words as usize).fold(0xFFFF, |all, &w| all | w);
                assert_eq!(got[0] & !mine, 0, "copy {n} at {spot:?} did not start with zeros");
                assert!(got[1..] == want[..], "copy {n} at {spot:?}");
            }
            let said = said();
            assert!(said.is_empty(), "{}", said.join("\n"));
        }
    }
}

//! The heaps of streamed models' chunks on a small card ([`Kind::Models`], `LARP_MODEL_HEAPS`; on, `0`: from the shared heaps).
//!
//! A model's bytes lie in reserved buffers whose memory comes in chunks of 1 or 2 MiB
//! (`crate::pieces`, `crate::sparse`). Cut from the 32 MiB heaps all buffers share, a chunk that
//! stays when its neighbours leave holds a whole heap: 90 MB stood free so in the middle of play,
//! 160 and more behind a load. Here a heap is [`SIZE`], one chunk or two, or a chunk's
//! size where that is more ([`usual`]), and holds nothing else.
//! It has to be that small: chunks come and go in no order, and in a model of a drive heaps of
//! four chunks stood as empty behind it as those of 32 (`a_drive_makes_few_heaps`, below).
//! (vodka-rdna and Darner have their models' heaps apart too.)
//!
//! **How many.** The fullest is filled first, as in every pool. Past [`MANY`] heaps the next is as
//! large as the others', so that the system never has thousands to keep.
//!
//! **Making and letting go are a thread's** ([`run`]), not that of whoever wants a chunk or gives one
//! back, who may be recording or submitting the frame. [`floor`] empty ones stand ready, more for a
//! moment after somebody had to make one. An empty heap beyond them rests [`RESTS_MS`] before it goes
//! back to the system, a tenth of that while the card is short: a street driven through is wanted
//! again at the next corner, and a late read of the memory still finds some. What rests is bounded
//! ([`RESTING`]). Where the system refuses one, a chunk takes what the shared heaps have free
//! ([`tiles`]), and none is made ahead for a while.

use super::*;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

const KIND: usize = Kind::Models as usize;
/// A heap's bytes: a chunk of an 8 GB card, two of a 6 GB one's; no less, as the card maps its
/// memory best in pages of so much. Where the chunks are larger (4 MiB on a card of 10 GB and more
/// whose budget is under that) the heaps are of their size, those made ahead too ([`usual`]).
const SIZE: u64 = 2 << 20;
/// How many heaps of [`usual`] size at most: 1 GB of models and more.
const MANY: usize = 512;
/// Empty heaps of [`SIZE`] that stand ready, of larger ones as many bytes ([`stands`]), and in the [`BUSY_MS`] after one had to be made by who wanted it.
const READY: [usize; 2] = [4, 12];
const BUSY_MS: u64 = 3_000;
/// How long an empty heap beyond them rests, and while the card is short.
const RESTS_MS: [u64; 2] = [10_000, 1_000];
/// The most bytes that rest: with those that stand ready, the 32 MiB the one spare of the shared
/// heaps took.
const RESTING: u64 = 24 << 20;
/// After a refusal none is made ahead.
const REFUSED: Duration = Duration::from_secs(10);

/// Whether the card was short at the last look ([`second`]): not asked under the pools' lock.
static SHORT: AtomicBool = AtomicBool::new(false);
/// When a chunk's taker last had to make a heap ([`now_ms`], one more: 0 is never).
static MISSED: AtomicU64 = AtomicU64::new(0);
/// Heaps made by who wanted a chunk, made ahead, refused ahead, given back to the system.
static DONE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// [`usual`].
static USUAL: AtomicU64 = AtomicU64::new(SIZE);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// The kind the chunks of streamed models are cut from: their own on a small card, where the thread
/// runs, unless turned off; else the shared one. Asked with the device made and its heaps settled;
/// `chunk` is the bytes of a chunk, the same for all.
pub(crate) fn of_models(device: &ID3D12Device, chunk: u64) -> Kind {
    static OWN: OnceLock<bool> = OnceLock::new();
    let own = *OWN.get_or_init(|| {
        let asked = asked(std::env::var("LARP_MODEL_HEAPS").ok().as_deref());
        // (Before the thread makes the first.)
        USUAL.store(usual_for(chunk), Ordering::Relaxed);
        let on = asked && small() && start(device);
        tracing::info!(on, asked, "streamed models: their memory in heaps of {} MB of their own on a small card (LARP_MODEL_HEAPS)", usual() >> 20);
        on
    });
    if own { Kind::Models } else { Kind::Card }
}

/// Unless `LARP_MODEL_HEAPS` says no.
fn asked(value: Option<&str>) -> bool {
    !matches!(value.map(|v| v.trim().to_ascii_lowercase()).as_deref(), Some("0" | "off" | "false" | "no"))
}

fn start(device: &ID3D12Device) -> bool {
    let device = device.clone();
    let spawned = std::thread::Builder::new().name("larp-model-heaps".into()).spawn(move || {
        larp_core::stack::commit();
        run(&device);
    });
    if let Err(e) = &spawned {
        tracing::warn!(error = %e, "streamed models: no thread for heaps of their own");
    }
    spawned.is_ok()
}

/// The bytes of nearly every heap, and of those made ahead: a chunk fits.
fn usual() -> u64 {
    USUAL.load(Ordering::Relaxed)
}

fn usual_for(chunk: u64) -> u64 {
    SIZE.max(chunk)
}

/// `heaps` of [`SIZE`] in heaps of `size`: as many bytes, one at least.
fn stands(heaps: usize, size: u64) -> usize {
    if heaps == 0 { 0 } else { (heaps as u64 * SIZE).div_ceil(size) as usize }
}

/// The size of the next heap, for a chunk of `len` bytes, with so many there of `usual` bytes.
fn size_for(len: u64, heaps: usize, usual: u64) -> u64 {
    if heaps < MANY { usual } else { SMALL_HEAP }.max(len)
}

pub(super) fn heap_size(len: u64) -> u64 {
    size_for(len, pools()[KIND].heaps.iter().flatten().count(), usual())
}

/// Empty heaps that stand ready at `now`: none while Windows' commit is low, as those would be let go
/// each second ([`let_go_empty`]).
fn floor_at(now: u64, missed: u64, short: bool, tight: bool) -> usize {
    match (tight, short, missed != 0 && now < missed + BUSY_MS) {
        (true, ..) => 0,
        (_, false, true) => READY[1],
        _ => READY[0],
    }
}

fn floor() -> usize {
    stands(floor_at(now_ms(), MISSED.load(Ordering::Relaxed), SHORT.load(Ordering::Relaxed), crate::commitmem::tight()), usual())
}

/// Takes out of `pool` the empty heaps that go at `now`, `floor` of the `usual` size standing ready
/// beside them; and whether others rest, to be looked at again.
fn take_rested<H>(pool: &mut Pool<H>, usual: u64, now: u64, floor: usize, short: bool) -> (Vec<Heap<H>>, bool) {
    let mut empty: Vec<(bool, u64, usize)> = pool
        .heaps
        .iter()
        .enumerate()
        .filter_map(|(n, h)| h.as_ref().filter(|h| h.empty()).map(|h| (h.size == usual, h.emptied, n)))
        .collect();
    // Those of the usual size first, latest first.
    empty.sort_unstable_by_key(|&e| std::cmp::Reverse(e));
    let (mut gone, mut kept) = (Vec::new(), 0);
    for &(_, since, n) in empty.iter().skip(floor) {
        let size = pool.heaps[n].as_ref().map_or(0, |h| h.size);
        if now.saturating_sub(since) < RESTS_MS[usize::from(short)] && kept + size <= RESTING {
            kept += size;
        } else {
            gone.extend(pool.heaps[n].take());
        }
    }
    (gone, kept != 0)
}

/// A chunk found no room and its taker makes a heap.
pub(super) fn missed() {
    MISSED.store(now_ms() + 1, Ordering::Relaxed);
    DONE[0].fetch_add(1, Ordering::Relaxed);
}

/// A chunk was taken, or a heap was left empty: the thread looks.
pub(super) fn changed() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_one();
}

/// Once a second.
pub(super) fn second() {
    SHORT.store(crate::cardmem::short(), Ordering::Relaxed);
}

fn run(device: &ID3D12Device) {
    let (mut rests, mut refused) = (false, None::<Instant>);
    loop {
        {
            let mut woken = WAKE.0.lock().unwrap_or_else(|e| e.into_inner());
            while !std::mem::take(&mut *woken) {
                if rests {
                    woken = WAKE.1.wait_timeout(woken, Duration::from_millis(500)).unwrap_or_else(|e| e.into_inner()).0;
                    break;
                }
                woken = WAKE.1.wait(woken).unwrap_or_else(|e| e.into_inner());
            }
            *woken = false;
        }
        if refused.is_none_or(|at| at.elapsed() >= REFUSED) {
            let before = DONE[2].load(Ordering::Relaxed);
            while POOLS.put_ahead(KIND, usual(), floor(), |_| make(device, usual())) {}
            refused = (DONE[2].load(Ordering::Relaxed) != before).then(Instant::now);
        }
        let gone;
        (gone, rests) = take_rested(&mut pools()[KIND], usual(), now_ms(), floor(), SHORT.load(Ordering::Relaxed));
        DONE[3].fetch_add(gone.len() as u64, Ordering::Relaxed);
        for h in gone {
            release(KIND, h);
        }
    }
}

/// A heap for the chunks to come. A refusal is no refusal of a chunk's: nothing is given up for it.
fn make(device: &ID3D12Device, size: u64) -> Option<ID3D12Heap> {
    match create_heap(device, Kind::Models, size) {
        Ok(heap) => {
            count_heap(&heap, Kind::Models, size, std::panic::Location::caller());
            DONE[1].fetch_add(1, Ordering::Relaxed);
            Some(heap)
        }
        Err(e) => {
            if DONE[2].fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::info!(error = %e, "streamed models: a heap asked for ahead was refused; none for ten seconds (said once)");
            }
            None
        }
    }
}

/// For the card's memory line ([`super::line`]); nothing where the models have no heaps of their own.
pub(super) fn line() -> String {
    let (heaps, bytes, free) = pools()[KIND].heaps.iter().flatten().fold((0, 0, 0), |(n, b, f), h| (n + 1, b + h.size, f + h.free_bytes));
    let [wanted, ahead, refused, gone] = DONE.each_ref().map(|c| c.load(Ordering::Relaxed));
    if wanted + ahead + refused == 0 {
        return String::new();
    }
    format!(
        "; of these the streamed models' own (LARP_MODEL_HEAPS) {heaps} of {} MB, {} MB free in them, {wanted} made by who wanted one, \
         {ahead} ahead, {refused} refused ahead, {gone} given back",
        bytes >> 20,
        free >> 20
    )
}

/// Every empty heap back to the system at once: a test's.
#[cfg(test)]
pub(crate) fn let_all_go() {
    let gone = take_rested(&mut pools()[KIND], usual(), u64::MAX, 0, true).0;
    for h in gone {
        release(KIND, h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn pool(emptied: &[u64]) -> Pool<u32> {
        let mut pool = Pool::new();
        for &at in emptied {
            let n = pool.install(0, SIZE, 0);
            pool.heaps[n].as_mut().unwrap().emptied = at;
        }
        pool
    }

    fn left(pool: &Pool<u32>) -> Vec<u64> {
        pool.heaps.iter().flatten().map(|h| h.emptied).collect()
    }

    #[test]
    fn on_unless_turned_off() {
        assert!([None, Some(""), Some("1"), Some("auto")].into_iter().all(asked));
        assert!(![Some("0"), Some(" 0 "), Some("off")].into_iter().any(asked));
    }

    #[test]
    fn the_last_emptied_stand_ready_and_others_rest_a_while() {
        let mut p = pool(&[1, 2, 3, 4]);
        let (gone, rests) = take_rested(&mut p, SIZE, 9_000, 2, false);
        assert!(gone.is_empty() && rests);
        // The longest empty has rested; while the card is short, both.
        let (gone, rests) = take_rested(&mut p, SIZE, 10_001, 2, false);
        assert_eq!((gone.len(), rests, left(&p)), (1, true, vec![2, 3, 4]));
        let (gone, rests) = take_rested(&mut p, SIZE, 1_003, 2, true);
        assert_eq!((gone.len(), rests, left(&p)), (1, false, vec![3, 4]));
        // Those that stand ready stay however long, and go with no floor.
        assert!(take_rested(&mut p, SIZE, 1 << 40, 2, true).0.is_empty());
        assert_eq!(take_rested(&mut p, SIZE, 1 << 40, 0, true).0.len(), 2);
    }

    #[test]
    fn no_more_than_the_old_spare_lies_empty() {
        let mut p = pool(&(0..40).collect::<Vec<_>>());
        take_rested(&mut p, SIZE, 41, READY[0], false);
        assert_eq!(p.heaps.iter().flatten().map(|h| h.size).sum::<u64>(), READY[0] as u64 * SIZE + RESTING);
        assert_eq!(READY[0] as u64 * SIZE + RESTING, SMALL_HEAP);
        // Of a larger one, made past the many, none stands ready while there are others.
        let n = p.install(0, SMALL_HEAP, 0);
        p.heaps[n].as_mut().unwrap().emptied = 41;
        let (gone, _) = take_rested(&mut p, SIZE, 41, READY[0], false);
        assert_eq!(gone.iter().map(|h| h.size).collect::<Vec<_>>(), [SMALL_HEAP]);
    }

    #[test]
    fn heaps_are_many_but_not_without_end() {
        assert_eq!([0, MANY - 1, MANY].map(|n| size_for(MB, n, SIZE)), [SIZE, SIZE, SMALL_HEAP]);
        assert_eq!(size_for(4 * MB, 0, SIZE), 4 * MB);
        // 4 GB of models would take 512 of 2 MB and 96 of 32.
        assert_eq!(MANY as u64 * SIZE + 96 * SMALL_HEAP, 4 << 30);
    }

    /// Heaps made ahead serve the chunks there are, larger ones too, and are as many bytes.
    #[test]
    fn what_is_made_ahead_holds_a_chunk() {
        for (chunk, size, ready) in [(256 << 10, SIZE, READY), (MB, SIZE, READY), (SIZE, SIZE, READY), (4 * MB, 4 * MB, [2, 6])] {
            let usual = usual_for(chunk);
            assert_eq!((usual, READY.map(|n| stands(n, usual)), stands(0, usual)), (size, ready, 0));
            let table = Table::<u32>::new();
            while table.put_ahead(KIND, usual, ready[0], |_| Some(0)) {}
            for _ in 0..ready[0] {
                assert!(table.take(KIND, chunk, usual, || unreachable!("there is one ready")).is_some());
            }
            // Empty again, they stand as the usual ones, ahead of a large one.
            let mut p = Pool::<u32>::new();
            for bytes in [usual, usual, SMALL_HEAP] {
                let n = p.install(0, bytes, 0);
                p.heaps[n].as_mut().unwrap().emptied = 1;
            }
            let (gone, _) = take_rested(&mut p, usual, 1 << 40, 2, false);
            assert_eq!(gone.iter().map(|h| h.size).collect::<Vec<_>>(), [SMALL_HEAP]);
        }
    }

    #[test]
    fn more_stand_ready_after_a_miss_unless_memory_is_short() {
        assert_eq!(floor_at(5_000, 0, false, false), READY[0]);
        assert_eq!(floor_at(5_000, 4_000, false, false), READY[1]);
        assert_eq!(floor_at(7_000, 4_000, false, false), READY[0]);
        assert_eq!(floor_at(5_000, 4_000, true, false), READY[0]);
        assert_eq!(floor_at(5_000, 4_000, false, true), 0);
    }

    /// A drive: 700 MB in chunks of `chunk`, of which 8 MB leave and as much comes five times a
    /// second for two minutes; then 200 MB leave. How many heaps are made, by whom, and what stays free.
    fn drive(size: u64, chunk: u64, own: bool) -> (u64, u64, u64) {
        let run = (8 * MB / chunk) as usize;
        let table = Table::<u32>::new();
        let mut seed = 1u64;
        let mut any = |n: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % n
        };
        let (made, ahead) = (AtomicU64::new(0), AtomicU64::new(0));
        let take = || {
            let (_, heap, at) = table
                .take(KIND, chunk, size, || {
                    made.fetch_add(1, Ordering::Relaxed);
                    Some(0)
                })
                .unwrap();
            (heap, at)
        };
        let look = |now: u64| {
            if own {
                let there: Vec<bool> = table.lock()[KIND].heaps.iter().map(|h| h.is_some()).collect();
                while table.put_ahead(KIND, SIZE, READY[0], |_| {
                    ahead.fetch_add(1, Ordering::Relaxed);
                    Some(0)
                }) {}
                // (Made now by the drive's clock, not by this program's.)
                for (n, h) in table.lock()[KIND].heaps.iter_mut().enumerate() {
                    if let Some(h) = h.as_mut().filter(|_| !there.get(n).is_some_and(|&t| t)) {
                        h.emptied = now;
                    }
                }
                take_rested(&mut table.lock()[KIND], SIZE, now, READY[0], false);
            } else {
                // One spare, the others at once.
                take_rested(&mut table.lock()[KIND], size, u64::MAX, 1, false);
            }
        };
        let leave = |live: &mut Vec<(usize, u64)>, n: usize, now: u64| {
            let (heap, at) = live.remove(n);
            let mut pools = table.lock();
            if pools[KIND].back(heap, at, chunk).unwrap() {
                pools[KIND].heaps[heap].as_mut().unwrap().emptied = now;
            }
        };
        let mut live: Vec<_> = (0..700 * MB / chunk).map(|_| take()).collect();
        look(0);
        made.store(0, Ordering::Relaxed);
        ahead.store(0, Ordering::Relaxed);
        for step in 1..=600u64 {
            let now = step * 200;
            let from = any(live.len() - run);
            for _ in 0..run {
                leave(&mut live, from, now);
            }
            look(now);
            live.extend((0..run).map(|_| take()));
            look(now);
        }
        for _ in 0..25 {
            let from = any(live.len() - run);
            for _ in 0..run {
                leave(&mut live, from, 120_000);
            }
        }
        look(1 << 40);
        let free = table.lock()[KIND].heaps.iter().flatten().map(|h| h.free_bytes).sum::<u64>();
        // Nothing was given twice.
        live.sort_unstable();
        assert!(live.windows(2).all(|p| p[0] != p[1]));
        (made.into_inner(), ahead.into_inner(), free >> 20)
    }

    #[test]
    fn a_drive_makes_few_heaps_and_what_leaves_comes_back() {
        for (chunk, of, most) in [(MB, 4, 3), (2 * MB, 10, 1)] {
            let (wanted, ahead, free) = drive(SIZE, chunk, true);
            let (_, _, before) = drive(SMALL_HEAP, chunk, false);
            println!("chunks of {} MB: made by who wanted one {wanted}, ahead {ahead}, free {free} MB; in heaps of 32 MB {before} MB", chunk >> 20);
            assert_eq!(wanted, 0);
            assert!(ahead <= 120, "one a second at most: {ahead}");
            assert!(free * of <= before * most, "{free} against {before}");
        }
    }

    /// On Windows' software device: chunks come from heaps of their own, and heaps come back.
    #[test]
    fn chunks_lie_in_heaps_of_the_models_alone() {
        let Some(host) = crate::host::host() else { return };
        let take = |len| tiles(&host.device, Kind::Models, crate::hostmem::Pool::Geometry, len).expect("a chunk");
        let chunks: Vec<Tiles> = (0..9).map(|_| take(2 * MB)).collect();
        for c in &chunks {
            // SAFETY: a plain query of a live heap.
            assert_eq!(unsafe { c.heap().GetDesc() }.SizeInBytes, SIZE);
            assert!(c.kind == Kind::Models && c.at() + 2 * MB <= SIZE);
        }
        let mut at: Vec<_> = chunks.iter().map(|c| (c.number, c.at())).collect();
        at.sort_unstable();
        assert!(at.windows(2).all(|p| p[0] != p[1]));
        drop(chunks);
        let pools = pools();
        assert!(pools[KIND].heaps.iter().flatten().filter(|h| h.empty()).count() >= 9);
        drop(pools);
        let_all_go();
    }
}

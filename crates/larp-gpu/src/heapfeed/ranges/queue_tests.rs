//! The copied form on threads: writers announce, a submission takes the
//! queue as it goes on. The feed, its upload memory and the ranges are the
//! layer's own; the card is a vector here, written as a submission's copies
//! run, some submissions after they were taken.

use super::*;
use crate::heapfeed::{Feed, Queued, queue_apart, queue_apart_together};
use crate::staging::{ARENA, Staging};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32};
use windows::Win32::Graphics::Direct3D12::*;

const LEN: usize = 61 * 1024 + 40;
/// Ranges of 4 KiB here: more edges, and more writers in one.
const TEST_SHIFT: u32 = 12;

/// Every arena made, by its buffer: where it is mapped.
struct Memory {
    arenas: Mutex<Vec<(ID3D12Resource, usize)>>,
    device: ID3D12Device,
    /// (Last, so that it goes last.)
    _one: MutexGuard<'static, ()>,
}

impl Memory {
    fn new() -> Memory {
        use windows::Win32::Graphics::{Direct3D::D3D_FEATURE_LEVEL_12_0, Dxgi::*};
        let _one = crate::softdevice::one();
        let mut device = None;
        // SAFETY: plain creation calls on the software adapter.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
        }
        Memory { _one, device: device.unwrap(), arenas: Mutex::new(Vec::new()) }
    }

    fn make(&self, want: Want) -> Option<Made> {
        // (Upload memory the processor caches: the test reads it back.)
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        };
        let (mut buffer, mut data) = (None::<ID3D12Resource>, std::ptr::null_mut());
        // SAFETY: plain creation of an upload buffer, mapped whole and kept.
        unsafe {
            let d = D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_NONE, ..crate::poolheap::buffer_desc(ARENA) };
            self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &d, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer).unwrap();
            buffer.as_ref().unwrap().Map(0, None, Some(&mut data)).unwrap();
        }
        let buffer = buffer.unwrap();
        self.arenas.lock().unwrap().push((buffer.clone(), data as usize));
        Some(want.arena_for_test(buffer, data.cast()))
    }

    fn at(&self, buffer: &ID3D12Resource) -> usize {
        self.arenas.lock().unwrap().iter().find(|a| a.0 == *buffer).expect("an arena made here").1
    }
}

fn feed(finished: fn() -> u64) -> Mutex<Feed> {
    let mut feed = Feed::new();
    feed.staging = Staging::for_test(|_, _| {}, finished);
    Mutex::new(feed)
}

/// `[from, to)` announced to `ranged`, through `feed`.
fn announce(ranged: &Ranged, feed: &Mutex<Feed>, memory: &Memory, from: usize, to: usize) {
    let up = &mut |a, b, made: &mut Option<Made>| queue_apart(feed, ranged.start, a, b, Event::WriteBack, made);
    ranged.written_by(from, to, Event::WriteBack, up, |w| memory.make(w)).unwrap();
}

/// The copies `queued` run on the card.
fn run(queued: &[Queued], memory: &Memory, card: &mut [u8]) {
    for q in queued {
        let from = (memory.at(&q.buffer) + q.offset as usize) as *const u8;
        // SAFETY: a piece's bytes in an arena of the test's, never unmapped.
        unsafe { std::ptr::copy_nonoverlapping(from, card[q.at as usize..][..q.len as usize].as_mut_ptr(), q.len as usize) };
    }
}

fn below(r: &mut u64, n: usize) -> usize {
    *r ^= *r << 13;
    *r ^= *r >> 7;
    *r ^= *r << 17;
    (*r % n as u64) as usize
}

fn title() -> Vec<AtomicU8> {
    (0..LEN).map(|i| AtomicU8::new((i * 31 >> 3) as u8)).collect()
}

fn ranged(title: &[AtomicU8], own: &[(usize, usize)]) -> Ranged {
    let start = title.as_ptr() as usize;
    let own: Vec<_> = own.iter().map(|&(a, b)| (start + a, start + b)).collect();
    // SAFETY: nothing is mapped: the bytes go by a feed.
    unsafe { Ranged::with(start, start + LEN, 0, TEST_SHIFT, &own) }
}

#[test]
fn one_thread_queues_what_the_one_lock_queues() {
    let (title, memory) = (title(), Memory::new());
    let own = [(100, 4000), (5000, 8200), (20_000, 20_016)];
    let ranged = ranged(&title, &own);
    let start = ranged.start;
    let (one, many) = (feed(|| 0), feed(|| 0));
    let (mut a, mut b) = (vec![0xEE; LEN], vec![0xEE; LEN]);
    let mut r = 11;
    for n in 0..600u64 {
        let from = below(&mut r, LEN);
        let to = (from + 1 + below(&mut r, if n % 5 == 0 { LEN } else { 300 })).min(LEN);
        title[from].store(n as u8, Ordering::Relaxed);
        announce(&ranged, &many, &memory, start + from, start + to);
        let mut made = None;
        for (x, y) in outside(from, to, &own) {
            while let Err(want) = one.lock().unwrap().queue(start, start + x, start + y, &mut made) {
                made = memory.make(want);
            }
        }
        if n % 7 == 0 {
            for (feed, card) in [(&one, &mut a), (&many, &mut b)] {
                run(&feed.lock().unwrap().take_queued(n).0, &memory, card);
            }
            assert!(a == b, "announcement {n}");
        }
    }
    assert!(own.iter().all(|&(x, y)| b[x..y].iter().all(|&v| v == 0xEE)));
}

/// A job's announcements at its end, by the two copied forms (a lock for each range, one lock):
/// what the same announcements leave on the card one by one, with upload memory running out between.
#[test]
fn a_jobs_announcements_go_together_by_both_copied_forms() {
    let (title, memory) = (title(), Memory::new());
    let own = [(100, 4000), (5000, 8200), (20_000, 20_016)];
    let ranged = ranged(&title, &own);
    let start = ranged.start;
    let feeds = [feed(|| 0), feed(|| 0), feed(|| 0)];
    feeds[2].lock().unwrap().cards_own = own.iter().map(|&(a, b)| (start + a, start + b)).collect();
    let mut cards = [vec![0xEE; LEN], vec![0xEE; LEN], vec![0xEE; LEN]];
    let mut r = 5;
    let (mut short, mut whole) = (0, 0);
    for job in 0..400u64 {
        let mut kept = Vec::new();
        for n in 0..below(&mut r, 40) {
            let from = below(&mut r, LEN);
            let to = (from + 1 + below(&mut r, 300)).min(LEN);
            title[from].store((job as usize + n) as u8, Ordering::Relaxed);
            announce(&ranged, &feeds[0], &memory, start + from, start + to);
            kept.push((start + from, start + to));
        }
        crate::heapfeed::join(&mut kept);
        let left = ranged.together_by(&kept, Event::WriteBack, &mut |p| queue_apart_together(&feeds[1], start, p, Event::WriteBack));
        short += left.len();
        for (a, b) in left {
            announce(&ranged, &feeds[1], &memory, a, b);
        }
        let went = feeds[2].lock().unwrap().queue_apart_from_own(start, start + LEN, &kept, Event::WriteBack);
        whole += went;
        for &(a, b) in &kept[went..] {
            for (x, y) in outside(a, b, &own.map(|(a, b)| (start + a, start + b))) {
                let mut made = None;
                while let Err(want) = feeds[2].lock().unwrap().queue(start, x, y, &mut made) {
                    made = memory.make(want);
                }
            }
        }
        if job % 3 == 0 {
            for (feed, card) in feeds.iter().zip(&mut cards) {
                run(&feed.lock().unwrap().take_queued(job).0, &memory, card);
                assert_eq!(feed.lock().unwrap().copying, 0);
            }
            assert!(cards[0] == cards[1] && cards[0] == cards[2], "job {job}");
        }
    }
    assert!(short > 0 && whole > 0, "both ways were gone");
    assert!(own.iter().all(|&(x, y)| cards[1][x..y].iter().all(|&v| v == 0xEE)));
}

#[test]
fn a_piece_whose_bytes_are_not_there_is_in_no_submission_and_holds_only_its_range() {
    let (title, memory) = (title(), Memory::new());
    let ranged = ranged(&title, &[]);
    let (start, feed) = (ranged.start, feed(|| u64::MAX));
    let (cut, go) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
    let behind = AtomicBool::new(false);
    let mut card = vec![0; LEN];
    title[50].store(1, Ordering::Relaxed);
    title[5000].store(3, Ordering::Relaxed);
    std::thread::scope(|s| {
        s.spawn(|| {
            // Held up between the cut and the copy.
            let up = &mut |a: usize, b: usize, made: &mut Option<Made>| {
                let piece = feed.lock().unwrap().cut_apart((b - a) as u64, made)?;
                cut.wait();
                go.wait();
                take(a, piece.data, b - a);
                feed.lock().unwrap().queue_piece(piece, (a - start) as u64, (b - a) as u64);
                Ok(())
            };
            ranged.written_by(start + 40, start + 60, Event::WriteBack, up, |w| memory.make(w)).unwrap();
        });
        cut.wait();
        // (What fails here is told once the writer held up is let go on.)
        let meanwhile = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // Another range is not held up, and goes with the next submission, alone.
            announce(&ranged, &feed, &memory, start + 5000, start + 5010);
            let mut feed = feed.lock().unwrap();
            let (queued, _) = feed.take_queued(1);
            assert_eq!(queued.iter().map(|q| (q.at, q.len)).collect::<Vec<_>>(), [(5000, 10)]);
            run(&queued, &memory, &mut card);
            assert_eq!((card[5000], feed.copying), (3, 1));
            // The arena is full and another current; all submissions have finished and nothing is to be kept: the arena
            // of the piece under way stays.
            let mut made = None;
            for _ in 0..4 {
                let piece = loop {
                    match feed.staging.cut_from(ARENA / 4, &mut made) {
                        Ok(piece) => break piece,
                        Err(want) => made = memory.make(want),
                    }
                };
                feed.staging.taken(piece.arena, 1);
            }
            assert_eq!(memory.arenas.lock().unwrap().len(), 2);
            assert!((0..3).all(|n| feed.staging.trim(u64::MAX, n * 100, (true, 0)).is_empty()));
        }));
        // An announcement of the same bytes waits for it.
        let second = s.spawn(|| {
            announce(&ranged, &feed, &memory, start + 45, start + 55);
            behind.store(true, Ordering::Release);
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
        let waits = !behind.load(Ordering::Acquire);
        title[50].store(2, Ordering::Relaxed);
        go.wait();
        meanwhile.unwrap();
        assert!(waits);
        second.join().unwrap();
        while feed.lock().unwrap().queued.len() < 2 {
            std::thread::yield_now();
        }
        let (queued, _) = feed.lock().unwrap().take_queued(2);
        assert_eq!(queued.iter().map(|q| q.at).collect::<Vec<_>>(), [40, 45], "in the order they were read");
        run(&queued, &memory, &mut card);
        assert_eq!(card[50], 2);
        // Taken, and its submission finished: it goes.
        let gone: Vec<_> = (3..6).flat_map(|n| feed.lock().unwrap().staging.trim(u64::MAX, n * 100, (true, 0))).collect();
        assert!(gone.len() == 1 && gone[0] == memory.arenas.lock().unwrap()[0].0);
    });
}

#[test]
fn without_upload_memory_the_rest_is_told_and_nothing_of_it_went() {
    let (title, memory) = (title(), Memory::new());
    let ranged = ranged(&title, &[]);
    let (start, feed) = (ranged.start, feed(|| 0));
    let up = &mut |a, b, made: &mut Option<Made>| queue_apart(&feed, start, a, b, Event::WriteBack, made);
    assert_eq!(ranged.written_by(start + 9, start + 5000, Event::WriteBack, up, |_| None), Err(start + 9));
    {
        let feed = feed.lock().unwrap();
        assert_eq!((feed.queued.len(), feed.copying), (0, 0));
    }
    // The arena runs out within an announcement.
    announce(&ranged, &feed, &memory, start, start + 16);
    let mut from = 0;
    loop {
        let up = &mut |a, b, made: &mut Option<Made>| queue_apart(&feed, start, a, b, Event::WriteBack, made);
        if let Err(at) = ranged.written_by(start, start + LEN, Event::WriteBack, up, |_| None) {
            assert!(at > start && (at - start) % (1 << TEST_SHIFT) == 0, "a range goes whole or not at all");
            let feed = feed.lock().unwrap();
            assert_eq!(feed.queued[from..].iter().map(|q| q.len as usize).sum::<usize>(), at - start);
            break;
        }
        from = feed.lock().unwrap().queued.len();
    }
}

/// The last submission the race's card finished.
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// Eight writers and a submitting thread. A writer writes a byte of its own,
/// announces it with others' bytes about it, and says so once the call is
/// back. The submitting thread notes what was said, takes the queue, and
/// runs the copies up to three submissions later. Then the card must hold
/// each byte at least as new as was said before its submission began, and
/// never older than it held. An arena let go is overwritten at once, as one
/// cut anew is by the writers.
#[test]
fn a_submission_has_all_that_was_announced_before_it_and_no_older_byte_lands_later() {
    const WRITERS: usize = 8;
    const EACH: usize = 48;
    const ROUNDS: usize = 9_000;
    let (title, memory) = (title(), Memory::new());
    let ranged = ranged(&title, &[]);
    let (start, feed) = (ranged.start, feed(|| FINISHED.load(Ordering::Acquire)));
    // The bytes watched: about the ranges' edges and in their middles; each with its last version written and announced.
    let place = |k: usize| {
        let (range, n) = (k / 2 % 15, k / 2 / 15);
        if k % 2 == 0 { (range + 1 << TEST_SHIFT) - 6 + n } else { (range << TEST_SHIFT) + 2048 + n }
    };
    let places: Vec<usize> = (0..WRITERS * EACH).map(place).collect();
    assert_eq!(places.iter().collect::<std::collections::HashSet<_>>().len(), places.len());
    let versions = || (0..places.len()).map(|_| AtomicU32::new(0)).collect::<Vec<_>>();
    let (written, said) = (versions(), versions());
    places.iter().for_each(|&p| title[p].store(0, Ordering::Relaxed));
    announce(&ranged, &feed, &memory, start, start + LEN);
    let left = AtomicU32::new(WRITERS as u32);
    let mut card = vec![0u8; LEN];
    let (mut sent, mut during, mut gone) = (0u64, 0u64, 0);
    std::thread::scope(|s| {
        for t in 0..WRITERS {
            let (title, memory, ranged, feed, places, written, said, left) = (&title, &memory, &ranged, &feed, &places, &written, &said, &left);
            s.spawn(move || {
                let mut r = t as u64 * 977 + 13;
                for n in 0..ROUNDS {
                    let k = below(&mut r, EACH) * WRITERS + t;
                    let v = written[k].load(Ordering::Relaxed) + 1;
                    // (The version first: the card may show the byte at once.)
                    written[k].store(v, Ordering::SeqCst);
                    title[places[k]].store(v as u8, Ordering::SeqCst);
                    let wide = if n % 8 == 0 { LEN } else { 700 };
                    let (from, to) = (places[k].saturating_sub(below(&mut r, wide)), (places[k] + 1 + below(&mut r, wide)).min(LEN));
                    announce(ranged, feed, memory, start + from, start + to);
                    said[k].store(v, Ordering::SeqCst);
                }
                left.fetch_sub(1, Ordering::SeqCst);
            });
        }
        let mut flights: std::collections::VecDeque<(Vec<u32>, Vec<Queued>)> = Default::default();
        let mut held = vec![0u32; places.len()];
        loop {
            let last = left.load(Ordering::SeqCst) == 0;
            let before: Vec<u32> = said.iter().map(|v| v.load(Ordering::SeqCst)).collect();
            sent += 1;
            let (queued, idle) = {
                let mut feed = feed.lock().unwrap();
                during += u64::from(feed.copying > 0);
                let queued = feed.take_queued(sent).0;
                (queued, feed.staging.trim(FINISHED.load(Ordering::Acquire), sent * 4, (true, 0)))
            };
            for arena in idle {
                gone += 1;
                // SAFETY: an arena of the test's, never unmapped; nothing may read or write it any more.
                unsafe { std::ptr::write_bytes(memory.at(&arena) as *mut u8, 0xDD, ARENA as usize) };
            }
            flights.push_back((before, queued));
            while flights.len() > if last { 0 } else { 3 } {
                let (before, queued) = flights.pop_front().unwrap();
                run(&queued, &memory, &mut card);
                for (k, &p) in places.iter().enumerate() {
                    let now = written[k].load(Ordering::SeqCst);
                    // (Fewer than 256 versions of a byte lie between.)
                    let v = now - u32::from((now as u8).wrapping_sub(card[p]));
                    assert!(v >= before[k], "byte {p}: version {v} on the card, {} announced before the submission", before[k]);
                    assert!(v >= held[k], "byte {p}: version {v} landed behind {}", held[k]);
                    held[k] = v;
                }
                FINISHED.fetch_add(1, Ordering::AcqRel);
            }
            if last {
                break;
            }
        }
    });
    let feed = feed.lock().unwrap();
    assert_eq!((feed.queued.len(), feed.copying), (0, 0));
    assert!(card.iter().zip(&title).all(|(a, b)| *a == b.load(Ordering::Relaxed)), "title memory at the end");
    let arenas = memory.arenas.lock().unwrap().len();
    println!("{sent} submissions, {during} while bytes were being copied; {arenas} arenas made, {gone} let go");
    assert!(during > 0, "no submission met a copy under way");
}

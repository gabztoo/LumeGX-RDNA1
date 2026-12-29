//! The words of the host lists' indirect-work budgets (`HostList::budget`):
//! 68 bytes on the card and as many in memory the CPU maps, for each list
//! that clamps indirect work, some hundreds of them.
//!
//! Each was a committed buffer of its own, which the driver gives 256 KiB: a
//! hundred megabytes and more on the card for a few KB, and a second one in
//! the PC's memory.
//!
//! **On the card** each is a buffer of its own still, 64 KiB, the least D3D12
//! places, in heaps of this module's alone. Its list moves it through its
//! states by barriers that name the whole resource, on either host queue, so
//! two lists cannot share one that way. The heaps are not `crate::heaps`':
//! these buffers live as long as their list, which is kept for the run, and
//! one in each of those heaps would keep it from going back.
//!
//! With `LARP_BUDGETS_SHARED=1` 256 lists have 256 bytes each of one buffer
//! of 64 KiB: 900 lists take 256 KiB in place of 57 MB. That buffer has no
//! resource state (`crate::host` `parts_buffer`), and nothing names it in a barrier: global ones ([`crate::barriers::Wait`]) stand where
//! the changes of state do else, two of the three, as what the last leads to
//! is a read. D3D12 lets one buffer be read by many and written by one kind
//! of access at a time where the regions are apart ("Single-Queue
//! Simultaneous Access"); a list's zeros, written as a copy, therefore wait
//! for the shaders of the lists before. One queue writes: with the switch the
//! title's compute queues' lists run on the graphics queue
//! (`crate::queues`), and with its async compute asked for nothing is
//! shared. (Until 23 December 2026 these were 256 buffers placed over one
//! 64 KiB, which D3D12 forbids to use together: `crate::uppack`.)
//!
//! **In mapped memory** they are places of one buffer: no list names it in a
//! barrier. It is promoted from the common state, to a copy's destination by
//! the lists with words on the card and to unordered access by those without;
//! the two kinds have buffers of their own ([`mapped`]), so that no
//! submission asks one buffer for both. And so have the two host queues'
//! lists, where the title's compute lists run on a queue of their own: D3D12
//! lets one queue at a time write a buffer, wherever in it (the debug layer's
//! message 1047).
//!
//! A list gives its places back when it is dropped, which is once the card is
//! done with it, as its buffers were let go then, and before that once it has
//! run and is given back whole (`HostList::release_whole`, [`back`]): of some
//! 900 lists alive two in three stand with the title's own until those are
//! recorded again, and each held its place meanwhile. Places go to the next list
//! that asks; their memory stays, at the most there were at once. What a
//! place held before is not looked at: the list zeroes its words in each
//! recording before the first clamp. (What a clamp noted in the mapped words is
//! taken by whichever list has the place next; it is only summed.)
//!
//! **The lists' indirect arguments** ([`Arguments`]) come and go the same way: a
//! buffer of 64 KiB and more each, written by a list's clamps ahead of the
//! executions that fetch there. One a list outgrows while it records stays the
//! list's until the card is done with it ([`Held::leave`]): it is not free then.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;

use crate::hostmem::Pool;

/// A buffer's bytes on the card and the heap they are cut from: 64 lists'.
const PLACED: u64 = 64 << 10;
const HEAP: u64 = 4 << 20;
/// A list's place in mapped memory, and the buffer they are cut from: 256
/// lists'.
const PLACE: u64 = 256;
const MAPPED: u64 = 64 << 10;

/// A list's words on the card: the buffer, and where they begin there.
pub(crate) struct Card {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) base: u64,
    /// The buffer is other lists' too: no barrier may name it.
    pub(crate) shared: bool,
}

impl Card {
    /// The host address of its words.
    pub(crate) fn gpu(&self) -> u64 {
        // SAFETY: a live buffer.
        unsafe { self.buffer.GetGPUVirtualAddress() + self.base }
    }
}

/// Whether lists share a buffer on the card (`LARP_BUDGETS_SHARED=1`; else each has its own). Not
/// with the title's async compute (`LARP_ASYNC_COMPUTE=1`): one queue writes (module notes).
pub(crate) fn shares() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("LARP_BUDGETS_SHARED").is_ok_and(|v| v.trim() == "1");
        let on = asked && std::env::var("LARP_ASYNC_COMPUTE").map_or(true, |v| v.trim() != "1");
        if asked && !on {
            tracing::warn!("indirect budgets: a buffer each: LARP_BUDGETS_SHARED=1 is not used with LARP_ASYNC_COMPUTE=1");
        }
        tracing::info!(on, "indirect budgets: 256 lists share one buffer of 64 KiB on the card (LARP_BUDGETS_SHARED)");
        on
    })
}

// (A list's words end before the next one's, and a place begins where any view may.)
const _: () = assert!(crate::indirect::BUDGET_WORDS as u64 * 4 <= PLACE && PLACE.is_multiple_of(256) && PLACED.is_multiple_of(PLACE));

/// The 256 lists' parts of `buffer`, of [`PLACED`] bytes.
fn parts(buffer: &ID3D12Resource) -> Vec<Card> {
    (0..PLACED / PLACE).map(|i| Card { buffer: buffer.clone(), base: i * PLACE, shared: true }).collect()
}

/// Records, before a list's first use of its words `card`, their zeroing: ahead of it a wait for what
/// may write or read them, behind it all that follows waits.
pub(crate) fn zeroed(list: &ID3D12GraphicsCommandList7, card: &Card) {
    use crate::barriers::Wait;
    let (at, buffer) = (card.gpu(), &card.buffer);
    let zeros: [_; crate::indirect::BUDGET_WORDS] =
        std::array::from_fn(|k| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: at + k as u64 * 4, Value: 0 });
    let state = |before, after| crate::host::transition(buffer, before, after);
    let (common, copy, unordered) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    // SAFETY: an open list; the words are the list's own, and a buffer of its own is in the common
    // state at the start of every recording.
    unsafe {
        if card.shared { crate::barriers::wait_on(list, Wait::CopyBefore) } else { list.ResourceBarrier(&[state(common, copy)]) }
        list.WriteBufferImmediate(zeros.len() as u32, zeros.as_ptr(), None);
        if card.shared { crate::barriers::wait_on(list, Wait::CopyAfter) } else { list.ResourceBarrier(&[state(copy, unordered)]) }
    }
}

/// Records, behind a list's last use of its words `card`, their copy to `at` of the mapped `to`.
pub(crate) fn copied_out(list: &ID3D12GraphicsCommandList7, card: &Card, to: &ID3D12Resource, at: u64) {
    let state = |before, after| crate::host::transition(&card.buffer, before, after);
    let (common, copy, unordered) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    // SAFETY: an open list; the words and the place in `to` are the list's own.
    unsafe {
        if card.shared {
            crate::barriers::wait_on(list, crate::barriers::Wait::CopyBefore);
        } else {
            list.ResourceBarrier(&[state(unordered, copy)]);
        }
        list.CopyBufferRegion(to, at, &card.buffer, card.base, crate::indirect::BUDGET_WORDS as u64 * 4);
        // (Nothing waits for a read of these words but the list's next recording, once this has run.)
        if !card.shared {
            list.ResourceBarrier(&[state(copy, common)]);
        }
    }
}

/// Whether a list that has run gives its places back at once (`LARP_LIST_BUFFERS_BACK`, on; `0`: it
/// keeps them for its next recording, as before).
pub(crate) fn back() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_LIST_BUFFERS_BACK", "a finished list's indirect budget and argument buffers go to the next list that asks")
}

/// Places no list holds, and which of those given back are kept.
pub(crate) struct Places<T>(Mutex<Vec<T>>, fn(&T) -> bool);

/// A place a list holds; given back when dropped.
pub(crate) struct Held<T: 'static> {
    place: Option<T>,
    from: &'static Places<T>,
}

impl<T> std::ops::Deref for Held<T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.place.as_ref().expect("held until dropped")
    }
}

impl<T> Drop for Held<T> {
    fn drop(&mut self) {
        // (One not kept ends with no lock held.)
        if let Some(place) = self.place.take().filter(self.from.1) {
            self.from.lock().push(place);
        }
    }
}

impl<T> Held<T> {
    /// What is held, for its holder to let go in its own time: the place does not come back.
    pub(crate) fn leave(mut self) -> T {
        self.place.take().expect("held until dropped")
    }
}

impl<T> Places<T> {
    const fn new() -> Self {
        Self::keeping(|_| true)
    }

    const fn keeping(keeps: fn(&T) -> bool) -> Self {
        Self(Mutex::new(Vec::new()), keeps)
    }

    /// How many are free.
    fn free(&self) -> usize {
        self.lock().len()
    }

    /// The free place given back last of those that `fit`, or the one `make` makes (with no lock
    /// held: a driver call).
    fn take_fit(&'static self, fit: impl Fn(&T) -> bool, make: impl FnOnce() -> Option<T>) -> Option<Held<T>> {
        let free = {
            let mut free = self.lock();
            free.iter().rposition(fit).map(|at| free.remove(at))
        };
        Some(Held { place: Some(free.or_else(make)?), from: self })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<T>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A free place, or one of those `more` makes (with no lock held: a
    /// driver call). None if it makes none.
    fn take(&'static self, more: impl FnOnce() -> Vec<T>) -> Option<Held<T>> {
        let free = self.lock().pop();
        let place = match free {
            Some(place) => place,
            None => {
                let mut made = more();
                let place = made.pop()?;
                self.lock().append(&mut made);
                place
            }
        };
        Some(Held { place: Some(place), from: self })
    }
}

/// A place in a mapped buffer.
pub(crate) struct Words {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) offset: u64,
    /// Its first byte for the CPU.
    pub(crate) data: usize,
}

/// A buffer on the card for a list's bounded indirect arguments.
pub(crate) struct Arguments {
    pub(crate) buffer: ID3D12Resource,
    pub(crate) bytes: u64,
}

/// The largest kept for another list: a few lists need more, and all would come to hold such.
const ARGUMENTS_KEPT: u64 = 256 << 10;

static ARGUMENTS: Places<Arguments> = Places::keeping(|a| a.bytes <= ARGUMENTS_KEPT);
/// Argument buffers that lists or the pool have, and their bytes.
static ALIVE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Places made on the card, and the bytes they take there.
static MADE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

impl Arguments {
    pub(crate) fn new(buffer: ID3D12Resource, bytes: u64) -> Self {
        ALIVE[0].fetch_add(1, Relaxed);
        ALIVE[1].fetch_add(bytes, Relaxed);
        Arguments { buffer, bytes }
    }
}

impl Drop for Arguments {
    fn drop(&mut self) {
        ALIVE[0].fetch_sub(1, Relaxed);
        ALIVE[1].fetch_sub(self.bytes, Relaxed);
    }
}

/// An argument buffer of at least `bytes` that no list uses, or the one `make` makes.
pub(crate) fn arguments(bytes: u64, make: impl FnOnce() -> Option<Arguments>) -> Option<Held<Arguments>> {
    ARGUMENTS.take_fit(|a| a.bytes >= bytes, make)
}

/// For the card's memory lines (`crate::hostmem`): what the lists' indirect work holds there.
pub(crate) fn line() -> String {
    let [[places, taken], [buffers, bytes]] = [&MADE, &ALIVE].map(|c| [0, 1].map(|i| c[i].load(Relaxed)));
    format!(
        "indirect work of the host lists (LARP_LIST_BUFFERS_BACK={}): {places} budgets take {} KB, {} of them free; \
         {buffers} argument buffers take {} KB, {} of them free",
        u8::from(back()),
        taken >> 10,
        CARD.free(),
        bytes >> 10,
        ARGUMENTS.free()
    )
}

static CARD: Places<Card> = Places::new();
/// By host queue (`crate::queues`): of lists with words on the card, and without.
static WORDS: [[Places<Words>; 2]; 2] = [const { [const { Places::new() }; 2] }; 2];

/// A buffer on the card for a list's words, in the common state; not zeroed.
pub(crate) fn on_card() -> Option<Held<Card>> {
    CARD.take(|| {
        let Some(host) = crate::host::host() else { return Vec::new() };
        let counted = |taken| {
            MADE[0].fetch_add(1, Relaxed);
            MADE[1].fetch_add(taken, Relaxed);
            // (Kept for the run, as the places are.)
            std::mem::forget(crate::truebytes::count(crate::truebytes::Of::Budgets, 4 * crate::indirect::BUDGET_WORDS as u64, taken));
        };
        if shares() {
            let Some(buffer) = host.parts_buffer(Pool::Bind, PLACED) else { return Vec::new() };
            crate::host::name(&buffer, || "indirect budgets, shared".to_owned());
            return parts(&buffer).into_iter().inspect(|_| counted(PLACE)).collect();
        }
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: HEAP,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Alignment: 0,
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        let made = unsafe { host.device.CreateHeap(&desc, &mut heap) };
        let Some(heap) = made.as_ref().ok().and(heap) else {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                tracing::warn!(error = ?made.err(), "indirect budgets: no heap on the card; lists that asked count in mapped memory, slower (said once)");
            });
            return Vec::new();
        };
        crate::made::at("heap of indirect budgets", HEAP);
        crate::hostmem::heap(Pool::Bind, &heap);
        crate::host::name(&heap, || "indirect budgets".to_owned());
        let places = (0..HEAP / PLACED)
            .filter_map(|i| Some(Card { buffer: host.uav_buffer_from(&heap, i * PLACED, PLACED)?, base: 0, shared: false }))
            .inspect(|c| crate::host::name(&c.buffer, || "indirect budget".to_owned()))
            .inspect(|_| counted(PLACED))
            .collect();
        // Kept for the run: a placed buffer does not hold its heap.
        std::mem::forget(heap);
        places
    })
}

/// A place in mapped memory, for a list with words on the card (`copied`) or
/// without, that runs on host queue `queue`; zeroed when its buffer was made.
pub(crate) fn mapped(queue: usize, copied: bool) -> Option<Held<Words>> {
    WORDS[queue][usize::from(!copied)].take(|| {
        let Some((buffer, data)) = crate::host::host().and_then(|h| h.shared_buffer(Pool::Bind, MAPPED)) else {
            return Vec::new();
        };
        crate::host::name(&buffer, || "indirect budgets, mapped".to_owned());
        (0..MAPPED / PLACE)
            .map(|i| Words { buffer: buffer.clone(), offset: i * PLACE, data: data as usize + (i * PLACE) as usize })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::Places;

    #[test]
    fn a_place_is_one_lists_until_it_is_dropped() {
        static PLACES: Places<u32> = Places::new();
        let a = PLACES.take(|| vec![1, 2, 3]).unwrap();
        let b = PLACES.take(|| unreachable!()).unwrap();
        let c = PLACES.take(|| unreachable!()).unwrap();
        let mut held = [*a, *b, *c];
        held.sort_unstable();
        assert_eq!(held, [1, 2, 3]);
        // None left: more are made, or none are had.
        assert!(PLACES.take(Vec::new).is_none());
        let was = *b;
        drop(b);
        assert_eq!(*PLACES.take(|| unreachable!()).unwrap(), was);
        let more: Vec<_> = (0..3).map(|_| PLACES.take(|| vec![4, 5]).unwrap()).collect();
        let mut all: Vec<u32> = more.iter().map(|p| **p).chain([*a, *c]).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 5);
    }

    #[test]
    fn as_many_places_as_lists_have_at_once() {
        static PLACES: Places<u32> = Places::new();
        let made = std::cell::Cell::new(0);
        // 900 recordings, of which 170 are not done with at any time.
        let mut out = std::collections::VecDeque::new();
        for _ in 0..900 {
            if out.len() == 170 {
                out.pop_front();
            }
            let place = PLACES.take(|| {
                let from = made.replace(made.get() + 64);
                (from..from + 64).collect()
            });
            out.push_back(place.unwrap());
            let mut held: Vec<u32> = out.iter().map(|p| **p).collect();
            held.sort_unstable();
            assert!(held.windows(2).all(|p| p[0] != p[1]), "one place, two lists");
        }
        assert_eq!(made.get(), 170u32.next_multiple_of(64));
    }

    #[test]
    fn one_outgrown_is_nobodys_until_its_list_lets_it_go() {
        static BUFFERS: Places<std::sync::Arc<u64>> = Places::keeping(|b| **b <= 256);
        let made = std::cell::Cell::new(0);
        let take = |bytes: u64| {
            BUFFERS
                .take_fit(|b| **b >= bytes, || {
                    made.set(made.get() + 1);
                    Some(std::sync::Arc::new(bytes))
                })
                .unwrap()
        };
        let small = take(64);
        // Outgrown in mid-recording: the list keeps it beside the new one, and it is not free.
        let outgrown = small.leave();
        assert_eq!(BUFFERS.free(), 0);
        let grown = take(128);
        assert!(!std::sync::Arc::ptr_eq(&take(64), &outgrown), "still read by the list");
        // The list has run: the grown one comes back, for whoever it is large enough for.
        let was = std::sync::Arc::as_ptr(&grown);
        drop(grown);
        let next = take(100);
        assert_eq!(std::sync::Arc::as_ptr(&next), was);
        // One larger than is kept ends with its list.
        let free = BUFFERS.free();
        drop(take(4096));
        assert_eq!((BUFFERS.free(), made.get()), (free, 4));
        // None made: none held, and asked for again the next time.
        assert!(BUFFERS.take_fit(|b| **b >= 9000, || None).is_none());
        assert_eq!(*take(9000).leave(), 9000);
    }

    /// A list that has run gives its budget and arguments to the next, which zeroes and counts for
    /// itself; one that was only recorded or reset keeps them.
    #[test]
    fn a_list_that_has_run_hands_its_buffers_on() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::Interface;
        let Some(host) = crate::host::host() else { return };
        if !super::back() {
            return;
        }
        let record = |list: &crate::host::HostList| {
            let budget = list.budget().expect("a budget");
            let (args, at) = list.indirect_slot(256).expect("a place for arguments");
            assert_eq!(at, 0);
            // A second place, past the first buffer's end: the list grows, and the first is not free.
            let (grown, _) = list.indirect_slot(64 << 10).expect("a larger buffer");
            assert_ne!(args.as_raw(), grown.as_raw());
            (budget, args, grown)
        };
        // SAFETY: a queue and a fence of the test's; lists closed before they are sent.
        let run = |list: &crate::host::HostList| unsafe {
            list.close();
            let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&desc).unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(list.object().cast().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            while fence.GetCompletedValue() < 1 {
                std::thread::yield_now();
            }
            host.device.GetDeviceRemovedReason().unwrap();
        };
        let mut first = host.new_list().unwrap();
        let mut other = host.new_list().unwrap();
        let had = record(&first);
        let beside = record(&other);
        assert!(had.0 != beside.0 && had.2.as_raw() != beside.2.as_raw() && had.1.as_raw() != beside.2.as_raw());
        run(&first);
        first.release_whole();
        assert_eq!(first.card_kept()[1], 0);
        let mut next = host.new_list().unwrap();
        let budget = next.budget().expect("a budget");
        let (args, _) = next.indirect_slot(100 << 10).expect("arguments");
        // (Other tests' lists may take from the same pool meanwhile: never one that is held.)
        assert!(budget != beside.0 && args.as_raw() != beside.2.as_raw());
        run(&next);
        next.release_whole();
        // Reset, not given back: its own still.
        run(&other);
        other.reset();
        assert_eq!(other.budget(), Some(beside.0));
        other.close();
        other.release_whole();
        assert!(super::line().contains("LARP_LIST_BUFFERS_BACK=1"));
    }

    /// On Windows' software device with the debug layer: 256 lists with parts of one buffer, in one
    /// submission, each zeroing its own, counting there in a program and copying it out, by the layer's own
    /// global barriers. No list finds another's words, and the layer finds nothing wrong.
    #[test]
    #[ignore = "sets the debug layer for the process; the software device or the card, by name"]
    fn lists_that_share_a_buffer_keep_their_own_words() {
        let _one = crate::softdevice::one();
        use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, Fxc::D3DCompile};
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
        use windows::core::{Interface, s};
        const WORDS: usize = crate::indirect::BUDGET_WORDS;
        const { assert!(WORDS as u64 * 4 <= super::PLACE) };
        const SOURCE: &str = "
            RWByteAddressBuffer own : register(u0);
            cbuffer k : register(b0) { uint words; uint add; }
            [numthreads(64, 1, 1)] void main(uint i : SV_DispatchThreadID) { own.InterlockedAdd(i % words * 4, add); }";
        // SAFETY: plain creations on the adapter; everything lives until the fence is reached.
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).expect("the debug layer");
            debug.expect("the debug layer").EnableDebugLayer();
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let on_card = std::env::var("LARP_TEST_ON_CARD").is_ok_and(|v| v == "1");
            let adapter: IDXGIAdapter =
                if on_card { crate::uppack::largest_card(&factory) } else { factory.EnumWarpAdapter().unwrap() };
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let info: ID3D12InfoQueue = device.cast().unwrap();
            let buffer = |kind, bytes, flags, state| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                };
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                let Some(state) = state else { return crate::host::stateless_buffer(&device, &heap, &desc).unwrap() };
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).unwrap();
                made.unwrap()
            };
            let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            let cards = super::parts(&buffer(D3D12_HEAP_TYPE_DEFAULT, super::PLACED, uav, None));
            assert!(cards.len() == 256 && cards.windows(2).all(|c| c[1].base - c[0].base == super::PLACE));
            assert_eq!(cards[255].base + super::PLACE, super::PLACED);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, super::PLACED, D3D12_RESOURCE_FLAG_NONE, Some(D3D12_RESOURCE_STATE_COPY_DEST));
            let params = [
                D3D12_ROOT_PARAMETER { ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV, ..Default::default() },
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 2 },
                    },
                    ..Default::default()
                },
            ];
            let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 2, pParameters: params.as_ptr(), ..Default::default() };
            let mut blob = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
            let blob = blob.unwrap();
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).unwrap();
            let mut code = None;
            D3DCompile(SOURCE.as_ptr().cast(), SOURCE.len(), None, None, None, s!("main"), s!("cs_5_1"), 0, 0, &mut code, None).unwrap();
            let code = code.unwrap();
            let mut pso = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.GetBufferPointer(), BytecodeLength: code.GetBufferSize() },
                ..Default::default()
            };
            let pipeline: ID3D12PipelineState = device.CreateComputePipelineState(&pso).unwrap();
            std::mem::ManuallyDrop::drop(&mut pso.pRootSignature);
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            // Twice, so that the zeros have something to clear.
            for turn in 0..2u32 {
                let (mut kept, mut lists) = (Vec::new(), Vec::new());
                for (i, card) in cards.iter().enumerate() {
                    let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
                    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
                    let list: ID3D12GraphicsCommandList7 = device.CreateCommandList(0, kind, &allocator, None).unwrap();
                    super::zeroed(&list, card);
                    list.SetComputeRootSignature(&root);
                    list.SetPipelineState(&pipeline);
                    list.SetComputeRootUnorderedAccessView(0, card.gpu());
                    let k = [WORDS as u32, i as u32 + 1 + turn];
                    list.SetComputeRoot32BitConstants(1, 2, k.as_ptr().cast(), 0);
                    list.Dispatch(WORDS as u32, 1, 1);
                    super::copied_out(&list, card, &back, i as u64 * super::PLACE);
                    list.Close().unwrap();
                    lists.push(Some(list.cast::<ID3D12CommandList>().unwrap()));
                    kept.push(allocator);
                }
                queue.ExecuteCommandLists(&lists);
                queue.Signal(&fence, u64::from(turn) + 1).unwrap();
                fence.SetEventOnCompletion(u64::from(turn) + 1, windows::Win32::Foundation::HANDLE::default()).unwrap();
                device.GetDeviceRemovedReason().unwrap();
                let mut from = std::ptr::null_mut();
                back.Map(0, None, Some(&mut from)).unwrap();
                for i in 0..cards.len() {
                    let read = std::slice::from_raw_parts(from.cast::<u32>().add(i * super::PLACE as usize / 4), WORDS);
                    // (64 times as many threads as words, 64 on each.)
                    assert!(read.iter().all(|&w| w == 64 * (i as u32 + 1 + turn)), "turn {turn}, list {i}: {read:?}");
                }
            }
            let said: Vec<String> = (0..info.GetNumStoredMessages())
                .filter_map(|i| {
                    let mut len = 0;
                    info.GetMessage(i, None, &mut len).ok()?;
                    let mut bytes = vec![0u64; len.div_ceil(8)];
                    let m = bytes.as_mut_ptr().cast::<D3D12_MESSAGE>();
                    info.GetMessage(i, Some(m), &mut len).ok()?;
                    let m = &*m;
                    (m.Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0)
                        .then(|| std::ffi::CStr::from_ptr(m.pDescription.cast()).to_string_lossy().into_owned())
                })
                .collect();
            assert!(said.is_empty(), "{}", said.join("\n"));
        }
    }

    /// On the device: places apart in one buffer, zeroed; buffers on the card
    /// apart in one heap.
    #[test]
    #[ignore = "makes a device"]
    fn places_on_the_device_lie_apart() {
        let words: Vec<_> = (0..300).map(|_| super::mapped(crate::queues::GRAPHICS, false).unwrap()).collect();
        // SAFETY: live buffers.
        let mut at: Vec<u64> = words.iter().map(|w| unsafe { w.buffer.GetGPUVirtualAddress() } + w.offset).collect();
        at.sort_unstable();
        assert!(at.windows(2).all(|p| p[1] - p[0] >= super::PLACE));
        // SAFETY: a mapped place's words, which nothing else writes.
        assert!(words.iter().all(|w| (0..64).all(|k| unsafe { (w.data as *const u32).add(k).read_volatile() } == 0)));
        let card: Vec<_> = (0..70).map(|_| super::on_card().unwrap()).collect();
        // SAFETY: live buffers.
        let mut at: Vec<u64> = card.iter().map(|c| c.gpu()).collect();
        at.sort_unstable();
        assert!(at.windows(2).all(|p| p[1] - p[0] >= super::PLACE));
    }

    /// On the card: two lists that zero their words there and copy them out
    /// at their close write 68 bytes at their own places alone.
    #[test]
    #[ignore = "makes a device"]
    fn lists_copy_their_words_to_their_own_places() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::Interface;
        let host = crate::host::host().unwrap();
        // Places marked, then free again: the lists take from them.
        let marked: Vec<_> = (0..super::MAPPED / super::PLACE).map(|_| super::mapped(crate::queues::GRAPHICS, true).unwrap()).collect();
        let at: Vec<usize> = marked.iter().map(|w| w.data).collect();
        // SAFETY: mapped places of ours, which no list uses now.
        let word = |at: usize, k: usize| unsafe { (at as *mut u32).add(k) };
        for &a in &at {
            (0..64).for_each(|k| unsafe { word(a, k).write_volatile(7) });
        }
        drop(marked);
        let lists = [host.new_list().unwrap(), host.new_list().unwrap()];
        for list in &lists {
            assert!(list.budget().is_some());
            list.close();
        }
        // SAFETY: closed lists of ours on a queue of the test's, waited for.
        unsafe {
            let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&desc).unwrap();
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&lists.each_ref().map(|l| Some(l.object().cast().unwrap())));
            queue.Signal(&fence, 1).unwrap();
            while fence.GetCompletedValue() < 1 {
                std::thread::yield_now();
            }
            host.device.GetDeviceRemovedReason().unwrap();
        }
        let zeroed: Vec<usize> = at.iter().copied().filter(|&a| unsafe { word(a, 0).read_volatile() } == 0).collect();
        assert_eq!(zeroed.len(), 2);
        for &a in &at {
            let wants = if zeroed.contains(&a) { 0 } else { 7 };
            assert!((0..crate::indirect::BUDGET_WORDS).all(|k| unsafe { word(a, k).read_volatile() } == wants));
            assert!((crate::indirect::BUDGET_WORDS..64).all(|k| unsafe { word(a, k).read_volatile() } == 7));
        }
    }
}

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
pub(crate) const PLACE: u64 = 256;
const MAPPED: u64 = 64 << 10;

/// A list's words on the card: a buffer of its own.
pub(crate) struct Card {
    pub(crate) buffer: ID3D12Resource,
}

impl Card {
    /// The host address of its words.
    pub(crate) fn gpu(&self) -> u64 {
        // SAFETY: a live buffer.
        unsafe { self.buffer.GetGPUVirtualAddress() }
    }
}

// (A list's words end before the next one's in mapped memory, and a place begins where any view may.)
const _: () = assert!(crate::indirect::BUDGET_WORDS as u64 * 4 <= PLACE && PLACE.is_multiple_of(256));

/// Records, before a list's first use of its words `card`, their zeroing: ahead of it a wait for what
/// may write or read them, behind it all that follows waits.
pub(crate) fn zeroed(list: &ID3D12GraphicsCommandList7, card: &Card) {
    let (at, buffer) = (card.gpu(), &card.buffer);
    let zeros: [_; crate::indirect::BUDGET_WORDS] =
        std::array::from_fn(|k| D3D12_WRITEBUFFERIMMEDIATE_PARAMETER { Dest: at + k as u64 * 4, Value: 0 });
    let state = |before, after| crate::host::transition(buffer, before, after);
    let (common, copy, unordered) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    // SAFETY: an open list; the words are the list's own, and a buffer of its own is in the common
    // state at the start of every recording.
    unsafe {
        list.ResourceBarrier(&[state(common, copy)]);
        list.WriteBufferImmediate(zeros.len() as u32, zeros.as_ptr(), None);
        list.ResourceBarrier(&[state(copy, unordered)]);
    }
}

/// Records, behind a list's last use of its words `card`, their copy to `at` of the mapped `to`.
pub(crate) fn copied_out(list: &ID3D12GraphicsCommandList7, card: &Card, to: &ID3D12Resource, at: u64) {
    let state = |before, after| crate::host::transition(&card.buffer, before, after);
    let (common, copy, unordered) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    // SAFETY: an open list; the words and the place in `to` are the list's own.
    unsafe {
        list.ResourceBarrier(&[state(unordered, copy)]);
        list.CopyBufferRegion(to, at, &card.buffer, 0, crate::indirect::BUDGET_WORDS as u64 * 4);
        // (Nothing waits for a read of these words but the list's next recording, once this has run.)
        list.ResourceBarrier(&[state(copy, common)]);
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
            .filter_map(|i| Some(Card { buffer: host.uav_buffer_from(&heap, i * PLACED, PLACED)? }))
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

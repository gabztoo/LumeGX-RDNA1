//! The title's 32-bit block in card memory (`LGX_RING_ON_CARD`): the view heap, the descriptor tables, the per-draw
//! constants, the memory of its indirect arguments and the frame arenas (0x141E86440, 185 MiB). All the processor hands
//! the card in a frame goes through it, and after a barrier the card reads a table there from RAM in 1.2 us, from its
//! own memory in 0.3.
//!
//! The title cuts its block into five pieces with protections of their own: 10 MiB (the view heap), then 1, 27 and 47
//! MiB write-combined, then 100 MiB cached. Before it runs, mapped card memory is put where the three write-combined
//! ones will lie, which it never reads; should it cut otherwise, they are RAM as before. It copies descriptors out of
//! the view heap for every table, so that is RAM for the processor, and the card sees memory of its own there, to which
//! our writers (all there are) store each descriptor too. The layer's own draw tables lie in card memory behind it all.
//!
//! The cached piece holds the frame heaps and record pools that both sides use: instance data, light lists, the input and
//! output of the culling programs. The title reads there too, and a read of card memory takes the processor a
//! microsecond, so with `LGX_FRAME_HEAPS_ON_CARD=1` it stays RAM for the processor and the card sees memory of its own at
//! the same addresses: the title says of each range when it is written (on the console it writes its caches back), and
//! the bytes go to the card then ([`Feed`]). What the card writes there stays there, and nothing is compared or copied
//! back.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Once, OnceLock};

use super::class::WRITE_COMBINE;
use super::sys::{free_placeholder, reserve_placeholder_at, split_placeholder};
use lgx_vk::mem::TitleMemory as CardMemory;
use windows_sys::Win32::System::Memory::{
    MEM_FREE, MEM_RELEASE, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualAlloc, VirtualFree, VirtualQuery,
};

pub const RING_ON_CARD: &str = "LGX_RING_ON_CARD";
pub const FRAME_HEAPS: &str = "LGX_FRAME_HEAPS_ON_CARD";

const MIB: u64 = 1 << 20;
/// The title's block, and the write-combined pieces in it. The cached piece follows them to the block's end.
const BLOCK: u64 = 185 * MIB;
const COMBINED: Range<u64> = 10 * MIB..85 * MIB;
const FRAMES: Range<u64> = COMBINED.end..BLOCK;
/// The layer's draw tables, behind the block.
const TABLES: Range<u64> = 192 * MIB..224 * MIB;
/// (The driver cuts memory of 16 MiB and less from a block it has mapped already, wherever that lies.)
const _: () = assert!(COMBINED.end - COMBINED.start >= 32 * MIB && TABLES.end - TABLES.start >= 32 * MIB);

struct Ring {
    base: u64,
    card: Arc<CardMemory>,
    /// The title has asked for its block.
    taken: AtomicBool,
    /// Bytes of draw tables handed out.
    tables: AtomicU64,
}

static RING: OnceLock<Ring> = OnceLock::new();

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(RING_ON_CARD))
}

/// Whether the title is to be heard about what it writes in the cached piece. (`2`, as it was asked for before, too.)
pub fn feeds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on() && (larp_core::switch::on(FRAME_HEAPS) || std::env::var(FRAME_HEAPS).is_ok_and(|v| v.trim() == "2")))
}

/// Who hears the title: kept above this crate.
pub struct Feed {
    /// Whether all that the title tells is heard, and will be for this layer. Else the piece stays RAM.
    pub claim: fn() -> bool,
    /// The card's memory for title addresses from the first to the second is written at the third from now on: all of it
    /// once, then each range as the title tells.
    pub start: fn(u64, u64, u64),
    /// The layer wrote so many bytes at a title address itself.
    pub wrote: fn(u64, u64),
}

static FEED: OnceLock<Feed> = OnceLock::new();
/// The piece that is fed: its start, its end, and where the processor writes the card's memory for it.
static FED: OnceLock<(u64, u64, u64)> = OnceLock::new();

pub fn feed_by(feed: Feed) {
    let _ = FEED.set(feed);
}

/// Whether the card sees memory of its own at `at`, fed from the title's.
pub fn fed(at: u64) -> bool {
    FED.get().is_some_and(|&(from, to, _)| from <= at && at < to)
}

/// A list being recorded reads or writes `[at, at + len)`. The first that names the piece has it filled, with all that
/// was written there so far: no work reads it before, and none on the card has written there. True: it is filled.
pub(super) fn used(at: u64, len: u64) -> bool {
    static ONCE: Once = Once::new();
    let (Some(&(from, to, into)), Some(feed)) = (FED.get(), FEED.get()) else { return false };
    if at < to && at.saturating_add(len) > from {
        ONCE.call_once(|| {
            (feed.start)(from, to, into);
            super::proof::holds(super::proof::FRAMES);
        });
    }
    ONCE.is_completed()
}

/// A view was made in the piece: a program may pick it by number, which no list names.
static VIEWED: AtomicBool = AtomicBool::new(false);

pub(crate) fn viewed(at: u64, len: u64) {
    if FED.get().is_some_and(|&(from, to, _)| at < to && at.saturating_add(len) > from) {
        VIEWED.store(true, Ordering::Release);
    }
}

/// Ahead of the title's submissions: none that could reach the piece by a view runs before it is filled.
pub(crate) fn ahead() {
    if super::uses_wanted() && VIEWED.load(Ordering::Acquire) {
        if let Some(&(from, to, _)) = FED.get() {
            super::used(from, to - from);
        }
    }
}

fn ring() -> Option<&'static Ring> {
    RING.get()
}

/// Free address space held while the driver maps, so that the one range left is where it is to go. Ranges too
/// small for that stay free, and the largest range keeps some of those, for what the driver allocates meanwhile.
pub(super) struct Held(Vec<u64>);

const SMALL: u64 = 2 * MIB;
/// Room for a thread's stack, too small for either part.
const STACK: u64 = 24 * MIB;

impl Held {
    pub(super) fn all() -> Held {
        let mut free = Vec::new();
        let mut at = 0x1_0000u64;
        while at < 0x7fff_ffff_0000 {
            let mut info = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: queries our own address space into a local record.
            if unsafe { VirtualQuery(at as _, &mut info, size_of_val(&info)) } == 0 {
                break;
            }
            let end = info.BaseAddress as u64 + info.RegionSize as u64;
            let (lo, hi) = (at.next_multiple_of(0x1_0000), end & !0xffff);
            if info.State == MEM_FREE && hi >= lo + SMALL {
                free.push((lo, hi));
            }
            at = end;
        }
        let mut held = Held(Vec::new());
        let largest = free.iter().map(|(lo, hi)| hi - lo).max().unwrap_or(0);
        for (lo, mut hi) in free {
            if hi - lo == largest && largest > 1 << 30 {
                // (Small ones, and some for the stacks of threads: none that either part fits in.)
                for hole in std::iter::repeat_n(SMALL / 2, 128).chain(std::iter::repeat_n(STACK, 32)) {
                    hi -= hole;
                    held.hold(hi, 0x1_0000);
                }
            }
            held.hold(lo, hi - lo);
        }
        held
    }

    /// The free addresses right beside `[at, at + len)`, which [`Held::all`] leaves for being small. Once that range is
    /// given up, one below it and the range are one free place, and the driver's mapping begins at its lower end.
    fn beside(at: u64, len: u64) -> Held {
        let mut held = Held(Vec::new());
        for (lo, n) in super::sys::free_ranges(at.saturating_sub(SMALL), at + len + SMALL) {
            if lo + n == at || lo == at + len {
                held.hold(lo, n);
            }
        }
        held
    }

    fn hold(&mut self, at: u64, len: u64) {
        // SAFETY: reserves only; where another thread was faster it fails and holds nothing.
        if !unsafe { VirtualAlloc(at as _, len as usize, MEM_RESERVE, PAGE_NOACCESS) }.is_null() {
            self.0.push(at);
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        for &at in &self.0 {
            // SAFETY: a reservation of ours, released once.
            unsafe { VirtualFree(at as _, 0, MEM_RELEASE) };
        }
    }
}

/// Puts card memory at `[at, at + len)`, a placeholder of its own and the one free place of that size once given up. What
/// another thread asks for in that moment (a stack) may lie there for a while: tried again for two seconds. Not where the
/// card has no memory left: that does not pass, and the caller holds the process's free addresses meanwhile.
pub(super) fn put(card: &CardMemory, at: u64, len: u64) -> Result<(), lgx_vk::Error> {
    // Only a placeholder of ours is ever given up here, never what another thread has there.
    let mut ours = true;
    let mut last = None;
    let started = std::time::Instant::now();
    while started.elapsed().as_secs() < 2 {
        let _sides = Held::beside(at, len);
        if ours && free_placeholder(at) {
            match card.map_card(at, len) {
                Ok(()) => return Ok(()),
                Err(e @ lgx_vk::Error::Vk(ash::vk::Result::ERROR_OUT_OF_DEVICE_MEMORY | ash::vk::Result::ERROR_TOO_MANY_OBJECTS)) => {
                    let _ = reserve_placeholder_at(at, len);
                    return Err(e);
                }
                Err(e) => last = Some(e),
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        ours = reserve_placeholder_at(at, len).is_ok();
    }
    Err(last.unwrap_or(lgx_vk::Error::Mem(format!("{at:#x} was never free"))))
}

/// Puts card memory at the start of the G slot, before the title runs. Where it does not work out the block is RAM.
pub fn place(card: &Arc<CardMemory>) {
    if !on() || ring().is_some() {
        return;
    }
    let started = std::time::Instant::now();
    let len = TABLES.end;
    let Ok(base) = super::title().take_g(len, 0) else {
        tracing::warn!("lgx ring: no room in the G slot; the title's 32-bit block stays in RAM");
        return;
    };
    // The one placeholder is cut around the two parts, which are given up as their turns come.
    for part in [COMBINED, TABLES] {
        split_placeholder(base + part.start, part.end - part.start);
    }
    let result = {
        let _rest = Held::all();
        [COMBINED, TABLES].into_iter().try_for_each(|part| put(card, base + part.start, part.end - part.start))
    };
    if let Err(e) = result {
        tracing::warn!("lgx ring: the title's 32-bit block stays in RAM: {e}");
        // (The addresses are not used again: the G slot has 2 GiB of them.)
        for part in [COMBINED, TABLES] {
            card.unmap_card(base + part.start);
        }
        return;
    }
    let _ = RING.set(Ring { base, card: card.clone(), taken: AtomicBool::new(false), tables: AtomicU64::new(TABLES.start) });
    tracing::info!(at = format_args!("{base:#x}"), ms = started.elapsed().as_millis() as u64, "lgx ring: card memory in the G slot");
}

/// The title's block of `len` bytes, if this is the request for it.
pub(super) fn take(len: u64, align: u64) -> Option<u64> {
    let r = ring()?;
    if len != BLOCK || !r.base.is_multiple_of(align.max(1)) || r.taken.swap(true, Ordering::AcqRel) {
        return None;
    }
    // SAFETY: mapped card memory nobody else has.
    unsafe { std::ptr::write_bytes((r.base + COMBINED.start) as *mut u8, 0, (COMBINED.end - COMBINED.start) as usize) };
    Some(r.base)
}

/// `at` is in the title's block, and it has asked for it.
fn within(r: &Ring, at: u64) -> bool {
    at.wrapping_sub(r.base) < BLOCK && r.taken.load(Ordering::Acquire)
}

/// Whether `at` is in the title's block here, in card memory or not.
pub fn owns(at: u64) -> bool {
    ring().is_some_and(|r| within(r, at))
}

/// Whether card memory lies at `at` for the CPU.
pub fn on_card(at: u64) -> bool {
    ring().is_some_and(|r| within(r, at) && r.card.card_mapped(at).is_some())
}

/// The title gave the piece `[at, at + len)` of its block the protection `protect`.
pub fn piece(at: u64, len: u64, protect: u32) {
    let cached = len == FRAMES.end - FRAMES.start && protect & WRITE_COMBINE == 0;
    if cached {
        super::touch::region(at, len);
    }
    let Some(r) = ring().filter(|r| within(r, at)) else { return };
    let (from, to) = (r.base + COMBINED.start, r.base + COMBINED.end);
    let inside = from <= at && at + len <= to;
    tracing::info!(at = format_args!("{at:#x}"), kib = len >> 10, protect = format_args!("{protect:#x}"), inside, "lgx ring: a piece of the title's 32-bit block");
    if inside && protect & WRITE_COMBINE != 0 {
        return;
    }
    if at < to && from < at + len && r.card.unmap_card(from) {
        tracing::warn!("lgx ring: the title cuts its 32-bit block otherwise than known; all of it is RAM");
        super::proof::void("the title's 32-bit block lies in RAM");
        if let Err(e) = reserve_placeholder_at(from, to - from) {
            tracing::error!("lgx ring: addresses of the title's block were lost: {e}");
        }
    }
    if cached && feeds() && at == r.base + FRAMES.start {
        if !FEED.get().is_some_and(|f| (f.claim)()) {
            tracing::warn!("lgx ring: the title is not heard about its frame heaps; the card reads them in RAM");
            super::proof::void("the frame heaps lie in RAM");
            return;
        }
        match r.card.shadow(at, len) {
            Ok(into) => {
                let _ = FED.set((at, at + len, into));
                super::USES.fetch_or(super::RING_WAITS, Ordering::Release);
                tracing::info!(mib = len >> 20, "lgx ring: the frame heaps have card memory of their own, written as the title tells");
            }
            Err(e) => {
                tracing::warn!("lgx ring: no card memory for the frame heaps; the card reads them in RAM: {e}");
                super::proof::void("the frame heaps lie in RAM");
            }
        }
    }
    if at == r.base && protect & WRITE_COMBINE == 0 {
        match r.card.shadow(at, len) {
            Ok(_) => check(r, at),
            Err(e) => {
                tracing::warn!("lgx ring: the view heap stays in RAM for the card: {e}");
                super::proof::void("the title's view heap lies in RAM");
            }
        }
    }
}

/// The parts of `[at, at + len)` that are not card memory, or `None` if none of it is.
pub fn ram_parts(at: u64, len: u64) -> Option<Vec<(u64, u64)>> {
    let r = ring()?;
    let (from, to, end) = (r.base + COMBINED.start, r.base + COMBINED.end, at + len);
    if at >= to || end <= from || !on_card(from) {
        return None;
    }
    Some([(at, from.min(end)), (at.max(to), end)].into_iter().filter(|(s, e)| s < e).map(|(s, e)| (s, e - s)).collect())
}

/// The CPU wrote `[at, at + len)` through one of our writers.
pub(super) fn written(at: u64, len: u64) {
    if let (Some(&(from, to, _)), Some(feed)) = (FED.get(), FEED.get())
        && at < to
        && at + len > from
    {
        return (feed.wrote)(at, len);
    }
    if let Some(r) = ring().filter(|r| within(r, at)) {
        r.card.store(at, len);
    }
}

/// `len` bytes for draw tables in card memory, shown to the card.
pub fn tables(len: u64) -> Option<u64> {
    let r = ring()?;
    let at = r.tables.fetch_add(len, Ordering::Relaxed);
    let at = (at + len <= TABLES.end).then_some(r.base + at)?;
    super::title().show_card_memory(at, len).then_some(at)
}

/// What the card reads at each of `at` (a word), for tests: waited for.
#[doc(hidden)]
pub fn card_words(at: &[u64]) -> Vec<u32> {
    use ash::vk;
    let host = crate::host::vk().expect("a card");
    super::title().flush_remaps();
    host.memory.flush_binds().unwrap();
    let back = lgx_vk::HostBuffer::new(&host.dev, 4 * at.len() as u64, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
    let submit = lgx_vk::submit::Submitter::new(&host.dev).unwrap();
    let cmd = submit.begin().unwrap();
    for (k, &va) in at.iter().enumerate() {
        let (from, offset, _) = host.memory.buffer_at(va).unwrap();
        let region = [vk::BufferCopy { src_offset: offset, dst_offset: 4 * k as u64, size: 4 }];
        // SAFETY: a recording command buffer, live buffers, a word inside each.
        unsafe { host.dev.raw.cmd_copy_buffer(cmd.cb, from, back.buffer, &region) };
    }
    submit.submit_wait(cmd).unwrap();
    back.bytes().chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

/// The view heap as the title has it and as the card sees it, into `dir`, for a card that stands: `heap-title.bin` and
/// `heap-card.bin`, and in the log how many descriptors in use differ.
pub fn say_heap(dir: &std::path::Path) {
    let Some(r) = ring() else { return };
    let mut title = Vec::new();
    let mut card = Vec::new();
    let mut differ = Vec::new();
    let done = r.card.each_shadowed(r.base, |slot, theirs, ours| {
        card.extend(theirs.iter().flat_map(|w| w.to_le_bytes()));
        title.extend(ours.iter().flat_map(|w| w.to_le_bytes()));
        if theirs != ours && !crate::desc::slots::is_free(slot) {
            differ.push(slot);
        }
    });
    if done.is_none() {
        return;
    }
    let first: Vec<String> = differ.iter().take(16).map(|s| format!("{s:#x}")).collect();
    tracing::error!(at = format_args!("{:#x}", r.base), in_use_and_different = differ.len(), first = %first.join(" "), "lgx stall: the view heap");
    let _ = std::fs::write(dir.join("heap-title.bin"), title);
    let _ = std::fs::write(dir.join("heap-card.bin"), card);
}

/// `LGX_RING_CHECK=1`: the card's view heap is compared with the title's every 20 seconds, on a thread of its own. A
/// descriptor written while it is looked at counts too, so a few that change from one time to the next mean nothing.
fn check(r: &'static Ring, at: u64) {
    if !larp_core::switch::on("LGX_RING_CHECK") {
        return;
    }
    let _ = std::thread::Builder::new().name("lgx ring check".into()).spawn(move || {
        // Those in use that differed the last time. (One that a writer is at right now differs once.)
        let mut before = std::collections::HashMap::new();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(20));
            let (mut free, mut now) = (0u64, std::collections::HashMap::new());
            let compared = r.card.compare_shadow(at, |slot, card, title| match crate::desc::slots::is_free(slot) {
                true => free += 1,
                false => _ = now.insert(slot, (card, title)),
            });
            if compared.is_none() {
                return;
            }
            let mut stay: Vec<_> = now.iter().filter(|(slot, words)| before.get(*slot) == Some(*words)).collect();
            stay.sort();
            tracing::info!(free, in_use = now.len(), stay = stay.len(), "lgx ring: descriptors the card sees otherwise than the title");
            for (slot, (card, title)) in stay.iter().take(12) {
                tracing::info!("lgx ring: {slot:#x}: the card has {card:x?}, the title {title:x?}");
            }
            before = now;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is free right below a range and right above it is held while the range is given up, and free again after.
    #[test]
    fn the_small_gaps_beside_a_range_are_held_with_it() {
        use crate::mem::sys::{free_placeholder, free_ranges, reserve_placeholder, split_placeholder};
        const PAGE: u64 = 0x1_0000;
        let (gap, len) = (5 * PAGE, 32 * MIB);
        let whole = reserve_placeholder(len + 4 * MIB, 0x10_0000_0000, 0x1f_ffff_ffff, 2 * MIB).unwrap();
        // gap | the range | gap, between two ends that stay taken.
        let (low, at) = (whole + 2 * MIB - gap, whole + 2 * MIB);
        for (from, n) in [(low, gap), (at, len), (at + len, gap)] {
            assert!(split_placeholder(from, n));
        }
        assert!(free_placeholder(low) && free_placeholder(at + len));
        let free = || free_ranges(whole, whole + len + 4 * MIB);
        assert_eq!(free(), [(low, gap), (at + len, gap)]);
        let sides = Held::beside(at, len);
        assert!(free().is_empty());
        assert!(free_placeholder(at));
        assert_eq!(free(), [(at, len)], "the range alone is free, and nothing joins it");
        drop(sides);
        assert_eq!(free(), [(low, len + 2 * gap)], "without them it would begin below");
        for end in [whole, at + len + gap] {
            assert!(free_placeholder(end));
        }
    }
}

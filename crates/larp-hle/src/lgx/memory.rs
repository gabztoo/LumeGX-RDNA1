//! The memory hooks the system layer keeps under lgx, handing what each one hears to the
//! layer's receivers (`lgx_gpu::mem::receivers`). The hooks in `apps/larp` call here only when lgx is selected
//! ([`super::on`]); under beta2 they take their own paths and nothing here is reached.
//!
//! - **Pager** (`stream_pager`): the title's pager entry points are replaced, with the layer's [`Pager`] behind them:
//!   one arena of title memory (`Pager::open`), published as both windows. The map functions follow the title's
//!   `xmem_pager_alloc_resource_map` 0x14014C640 and `xmem_pager_free_resource_map` 0x144F8ED40: the title's lock
//!   around each; the estimate (blocks by 64 KiB, small chunks by 4 KiB slots summed and rounded to 64 KiB) against
//!   `g_mem_stream_pool_budget`, a refusal setting `g_mem_stream_starved`; every chunk or none (what was handed out
//!   goes back); `g_mem_stream_pool_used` takes a block's 64 KiB-rounded size at the map's success and gives it back
//!   at its release; the peak kept; the map's base is its first chunk's address. A map with a page count (+2, `kept`)
//!   gives back its last virtual chunk but its first `kept` slots. Virtual chunks are the CPU's, physical ones the
//!   GPU's. A chunk a storage read still writes rests until the read is done (`dstorage::destination_in_flight`). Not
//!   kept: the small pages' share of the used count (the title's slot allocator adds 64 KiB per new small page; here
//!   they are not counted, a few MiB at most), and the title's category counts (`sub_1400F7C20`, U).
//! - **Streamed chunks** (`streamed_final`): physical chunks placed and released go to `streamed_placed` /
//!   `streamed_released`. What the title writes into one later is told ([`written`]) where the card has a copy of it.
//! - **Mips**: the title's own mip residency logic runs; its memory is lgx's, and its charges go to the title's used
//!   count as the title's own charge puts them ([`super::mips`]). A storage read that landed in title memory announces its range (`mips_landed`): textures
//!   there go up.
//! - **Video planes**: a decoded frame's present planes are announced (`video_written`), each from its address.
//! - **Copyback**: a readback item over a texture the card writes gets a block of the title's heap read in the plain
//!   layout (as under beta2), and the copy into it is recorded in the title's list from the host texture
//!   (`receivers::copyback`).
//! - **Water** ([`cpu_view`]): the water's textures, which the title's CPU reads by address, have a buffer each that the
//!   card fills (`LGX_WATER_READS`).

use std::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use lgx_gpu::mem::receivers::{self, PAGE, Pager};
use lgx_gpu_common::object::This;

/// The title's small-chunk limit: a chunk of at most this many bytes gets 4 KiB slots (0x14014C640).
pub const SMALL: u64 = 61441;
const SLOT: u64 = 4096;

fn round64k(bytes: u64) -> u64 {
    bytes.wrapping_add(0xFFFF) & !0xFFFF
}

/// Bytes asked of the layer's pager for a chunk of `size`: a title small chunk at its size (one slot at least), a
/// chunk of one 64 KiB page or less as 16 slots in a small page (so that a trim can give slots back), else its size.
fn pager_bytes(size: u64) -> u64 {
    if size <= SMALL { size.max(1) } else if size <= PAGE { PAGE - 1 } else { size }
}

/// The title's pager counters and lock (what the beta2 replacement is handed too), as addresses.
#[derive(Debug, Clone, Copy)]
pub struct PagerTitle {
    pub lock: usize,
    pub lock_fn: usize,
    pub unlock_fn: usize,
    pub used: usize,
    pub budget: usize,
    pub starved: usize,
    pub peak: usize,
}

/// The title's counters the map functions keep.
pub trait Counters {
    fn used(&self) -> u64;
    fn set_used(&mut self, used: u64);
    fn budget(&self) -> u64;
    /// `g_mem_stream_starved` set.
    fn starve(&mut self);
    /// The peak raised to the used count.
    fn peak(&mut self);
}

/// The title's own counters.
pub(super) struct TitleCounters(PagerTitle);

impl TitleCounters {
    /// Whether `g_mem_stream_starved` is set (the title clears it once a frame).
    pub(super) fn starved(&self) -> bool {
        // SAFETY: the title's byte.
        unsafe { (self.0.starved as *const u8).read_volatile() != 0 }
    }
}

impl Counters for TitleCounters {
    fn used(&self) -> u64 {
        // SAFETY: the title's global, eight bytes, under the title's lock.
        unsafe { (self.0.used as *const u64).read_volatile() }
    }
    fn set_used(&mut self, used: u64) {
        // SAFETY: as above.
        unsafe { (self.0.used as *mut u64).write_volatile(used) }
    }
    fn budget(&self) -> u64 {
        // SAFETY: as above.
        unsafe { (self.0.budget as *const u64).read_volatile() }
    }
    fn starve(&mut self) {
        // SAFETY: the title's byte.
        unsafe { (self.0.starved as *mut u8).write_volatile(1) }
    }
    fn peak(&mut self) {
        let used = self.used();
        // SAFETY: the title's global, eight bytes.
        unsafe {
            let peak = self.0.peak as *mut u64;
            if peak.read_volatile() < used {
                peak.write_volatile(used);
            }
        }
    }
}

/// A resource map's chunks (0x14014C640): counts at +0 (virtual) and +1 (physical), the page count at +2, the base at
/// +8, chunks of 24 bytes from +16 with the address at +8 and the size at +16.
pub struct Map(pub *mut u8);

impl Map {
    fn virtuals(&self) -> usize {
        // SAFETY: the title's map, alive for the call (the callers' contract).
        usize::from(unsafe { self.0.read() })
    }
    fn physicals(&self) -> usize {
        // SAFETY: as above.
        usize::from(unsafe { self.0.add(1).read() })
    }
    fn kept(&self) -> u16 {
        // SAFETY: as above.
        unsafe { self.0.add(2).cast::<u16>().read_unaligned() }
    }
    fn chunk(&self, i: usize) -> *mut u64 {
        // SAFETY: as above; the chunk is one the counts name.
        unsafe { self.0.add(16 + 24 * i).cast::<u64>() }
    }
    fn address(&self, i: usize) -> u64 {
        // SAFETY: as above.
        unsafe { self.chunk(i).add(1).read_unaligned() }
    }
    fn set_address(&self, i: usize, at: u64) {
        // SAFETY: as above.
        unsafe { self.chunk(i).add(1).write_unaligned(at) }
    }
    fn size(&self, i: usize) -> u64 {
        // SAFETY: as above.
        unsafe { self.chunk(i).add(2).read_unaligned() }
    }
}

/// Maps refused, trims of a block (a shape the title is not seen to make), as the hooks counted them.
pub static REFUSED: AtomicU64 = AtomicU64::new(0);

fn refused() {
    REFUSED.fetch_add(1, Ordering::Relaxed);
    lgx_gpu::counters::bump(lgx_gpu::counters::Counter::StreamRefused);
}
pub static BLOCK_TRIMS: AtomicU64 = AtomicU64::new(0);

/// Chunks given back while a storage read still wrote them: (address, bytes, GPU), given to the pager once the read
/// is done (the title's pager holds a block while a read into it runs).
static RESTING: std::sync::Mutex<Vec<(u64, u64, bool)>> = std::sync::Mutex::new(Vec::new());

/// Chunks that rested for a read in flight, as counted.
pub static RESTED: AtomicU64 = AtomicU64::new(0);

pub(super) fn in_flight(at: u64, len: u64) -> bool {
    crate::modules::dstorage::destination_in_flight(at as usize, len as usize)
}

/// Gives a chunk back to `pager`, or rests it while a storage read writes it.
pub(super) fn give_back(pager: &Pager, at: u64, len: u64, gpu: bool) {
    if in_flight(at, len) {
        RESTED.fetch_add(1, Ordering::Relaxed);
        RESTING.lock().unwrap_or_else(|e| e.into_inner()).push((at, len, gpu));
    } else {
        pager.free(at, len, gpu);
    }
}

/// The rested chunks whose reads are done go to `pager`.
pub(super) fn retry_resting(pager: &Pager) {
    let mut resting = RESTING.lock().unwrap_or_else(|e| e.into_inner());
    if resting.is_empty() {
        return;
    }
    resting.retain(|&(at, len, gpu)| {
        let busy = in_flight(at, len);
        if !busy {
            pager.free(at, len, gpu);
        }
        busy
    });
}

/// In place of `xmem_pager_alloc_resource_map`: every chunk of `map` from `pager`, or none. True if they were.
///
/// # Safety
/// `map` is the title's resource map, alive and the caller's for the call.
pub unsafe fn alloc_map(pager: &Pager, t: &mut impl Counters, map: &Map) -> bool {
    retry_resting(pager);
    let (virtuals, n) = (map.virtuals(), map.virtuals() + map.physicals());
    let (mut slots, mut blocks) = (0u32, 0u64);
    for i in 0..n {
        let s = map.size(i);
        if s.wrapping_add(4095) < 0x10000 {
            slots = slots.wrapping_add((s.wrapping_add(4095) & 0xF000) as u32);
        } else {
            blocks = blocks.wrapping_add(round64k(s));
        }
    }
    let total = blocks.wrapping_add(u64::from(slots.wrapping_add(0xFFFF) & 0xFFFF_0000));
    if t.used().wrapping_add(total) > t.budget() {
        t.starve();
        refused();
        return false;
    }
    // Each chunk's address goes straight into the map (the title reads none before the map's success); on a refusal
    // the ones handed out go back, as the title's.
    let mut got = 0;
    while got < n {
        match pager.alloc(pager_bytes(map.size(got)), got >= virtuals) {
            Some(at) => map.set_address(got, at),
            None => break,
        }
        got += 1;
    }
    if got < n {
        for i in (0..got).rev() {
            pager.free(map.address(i), pager_bytes(map.size(i)), i >= virtuals);
            map.set_address(i, 0);
        }
        refused();
        return false;
    }
    for i in 0..n {
        if map.size(i) > SMALL {
            t.set_used(t.used().wrapping_add(round64k(map.size(i))));
        }
    }
    lgx_gpu::counters::bump(lgx_gpu::counters::Counter::StreamRequested);
    t.peak();
    if n != 0 {
        // SAFETY: the map's base, as the title writes it.
        unsafe { map.0.add(8).cast::<u64>().write_unaligned(map.address(0)) };
    }
    true
}

/// In place of `xmem_pager_free_resource_map`: the map's chunks go back to `pager`; with a page count the last
/// virtual chunk keeps its first `kept` slots.
///
/// # Safety
/// As [`alloc_map`].
pub unsafe fn free_map(pager: &Pager, t: &mut impl Counters, map: &Map) {
    // rested chunks are retried when chunks are taken, not on every release (each retry asks the storage scheduler)
    lgx_gpu::counters::bump(lgx_gpu::counters::Counter::StreamReleased);
    let (mut virtuals, physicals, kept) = (map.virtuals(), map.physicals(), map.kept());
    let mut trimmed = None;
    if kept != 0 && virtuals != 0 {
        virtuals -= 1;
        trimmed = Some(virtuals);
        if physicals != 0 {
            tracing::warn!(physicals, "lgx pager: a map with a page count and physical chunks; the trimmed chunk is skipped");
        }
    }
    if let Some(i) = trimmed {
        let (at, size) = (map.address(i), map.size(i));
        let keep = ((u64::from(kept) << 12) + 0xFFFF) & 0x1FFF_0000;
        let gone = (size.wrapping_add(4095) & !0xFFFF).wrapping_sub(keep);
        if size > PAGE {
            // Pages past the kept slots' go back (and leave the used count); slots in a block's page are not
            // given back one by one (counted).
            if gone != 0 && gone < size {
                give_back(pager, at + keep, gone, false);
                t.set_used(t.used().wrapping_sub(gone));
            }
            if kept & 0xF != 0 {
                BLOCK_TRIMS.fetch_add(1, Ordering::Relaxed);
            }
        } else if size > SMALL && u64::from(kept) < 16 {
            // A chunk of one page (16 slots here): the slots past the kept go back; the page leaves the used
            // count once, as the title's trim moves it to its slot allocator.
            give_back(pager, at + (u64::from(kept) << 12), (16 - u64::from(kept)) * SLOT, false);
            t.set_used(t.used().wrapping_sub(PAGE));
        }
    }
    for i in (0..virtuals).chain(map.virtuals()..map.virtuals() + physicals) {
        let (at, size) = (map.address(i), map.size(i));
        give_back(pager, at, pager_bytes(size), i >= map.virtuals());
        if size > SMALL {
            t.set_used(t.used().wrapping_sub(round64k(size)));
        }
    }
}

/// The streaming budget lgx goes by, in bytes; `None` for the title's own. `asked` is the launch's (`--stream-budget`,
/// [`larp_gpu::pager::AUTO_BUDGET`] for auto); with none asked, a card `LGX_CARD_GIB` stands for that has a small
/// card's plan gets the automatic one. `card_mib` is the card's local memory, used by auto where the variable names none.
pub fn stream_budget(asked: Option<u64>, card_gib: u64, card_mib: u64, console: larp_gpu::console::Console) -> Option<u64> {
    let small = lgx_gpu::mem::heap::plan(card_gib).is_some();
    let asked = asked.or(small.then_some(larp_gpu::pager::AUTO_BUDGET))?;
    if asked != larp_gpu::pager::AUTO_BUDGET {
        return Some(asked);
    }
    let card = if small { card_gib << 10 } else { card_mib };
    Some(larp_gpu::pager::auto_budget_mb(card, console).0 << 20)
}

/// [`stream_budget`] put on the title's category budgets ([`larp_gpu::pager::lower_categories`]), and said.
///
/// # Safety
/// As `lower_categories`: the title's pool and category budgets, no hand-out made yet.
pub unsafe fn apply_stream_budget(asked: Option<u64>, budget: usize, categories: usize) {
    let card_mib = lgx_gpu::host::vk_made().map_or(0, |h| {
        let p = &h.dev.mem_props;
        let local = p.memory_heaps[..p.memory_heap_count as usize].iter().filter(|m| m.flags.as_raw() & 1 != 0);
        local.map(|m| m.size >> 20).max().unwrap_or(0)
    });
    let Some(want) = stream_budget(asked, lgx_gpu::mem::heap::card_gib(), card_mib, larp_gpu::console::current()) else { return };
    // SAFETY: the caller's.
    match unsafe { larp_gpu::pager::lower_categories(budget, categories, want) } {
        Some((own, before, after)) => tracing::info!(
            "lgx pager: texture category budgets lowered for a pool of {} MB where the title's is {} MB (the pool's own stays): \
             {} MB of categories to {} MB",
            want >> 20,
            own >> 20,
            before.iter().sum::<u64>() >> 20,
            after.iter().sum::<u64>() >> 20
        ),
        None => tracing::info!(asked_mb = want >> 20, "lgx pager: the streaming budget asked for is not below the title's, which stays"),
    }
}

/// The pager under lgx, and the title's counters (set by [`open_pager`]).
static PAGER: OnceLock<(Pager, PagerTitle)> = OnceLock::new();

/// In place of `xmem_pager_init`: the layer's pager over `len` bytes of title memory, for the title's counters at
/// `title`. Its arena's base (both windows), or `None` (said) when it cannot be reserved or is open already.
pub fn open_pager(len: u64, title: PagerTitle) -> Option<u64> {
    if PAGER.get().is_some() {
        return None;
    }
    match Pager::open(len) {
        Ok(p) => {
            let base = p.range().start;
            tracing::info!(base = format_args!("{base:#x}"), len, "lgx pager: arena of title memory, both windows");
            lgx_gpu::mem::report::also(report);
            PAGER.set((p, title)).ok().map(|()| base)
        }
        Err(e) => {
            tracing::error!(len, "lgx pager: arena not reserved: {e}");
            None
        }
    }
}

/// Where the streaming memory is, for the memory report.
fn report() {
    let Some((pager, title)) = PAGER.get() else { return };
    let (rest, bytes) = {
        let r = RESTING.lock().unwrap_or_else(|e| e.into_inner());
        (r.len(), r.iter().map(|r| r.1).sum::<u64>())
    };
    let b = super::mips::blocks();
    let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
    tracing::info!(
        title_counts_mib = TitleCounters(*title).used() >> 20,
        mip_blocks_mib = n(&b.bytes) >> 20,
        mip_blocks = n(&b.handed) - n(&b.freed),
        resting = rest,
        resting_mib = bytes >> 20,
        rested = n(&RESTED),
        trims = n(&BLOCK_TRIMS),
        "lgx pager: {}",
        pager.state()
    );
}

/// The pager, once [`open_pager`] made it.
pub(super) fn pager() -> Option<&'static Pager> {
    PAGER.get().map(|(p, _)| p)
}

fn locked<R>(f: impl FnOnce(&Pager, &mut TitleCounters) -> R) -> Option<R> {
    let (pager, title) = PAGER.get()?;
    // SAFETY: the title's lock functions of one argument (the lock), from the build's table.
    type LockFn = extern "system" fn(usize);
    let (lock, unlock) =
        unsafe { (std::mem::transmute::<usize, LockFn>(title.lock_fn), std::mem::transmute::<usize, LockFn>(title.unlock_fn)) };
    lock(title.lock);
    let r = f(pager, &mut TitleCounters(*title));
    unlock(title.lock);
    Some(r)
}

/// `f` on the title's pager counters under the title's pager lock (the mip charge and release, `super::mips`); `None`
/// when the pager is not open. `f` makes no title call.
pub(super) fn with_counters<R>(f: impl FnOnce(&mut TitleCounters) -> R) -> Option<R> {
    locked(|_, t| f(t))
}

/// `xmem_pager_alloc_resource_map` under lgx: false when the pager is not open.
///
/// # Safety
/// `map` is the title's resource map, alive and the caller's for the call.
pub unsafe fn title_alloc_map(map: *mut u8) -> bool {
    // SAFETY: the caller's contract.
    locked(|p, t| unsafe { alloc_map(p, t, &Map(map)) }).unwrap_or(false)
}

/// `xmem_pager_free_resource_map` under lgx.
///
/// # Safety
/// As [`title_alloc_map`].
pub unsafe fn title_free_map(map: *mut u8) {
    // SAFETY: the caller's contract.
    let _ = locked(|p, t| unsafe { free_map(p, t, &Map(map)) });
}

/// The pager queue's page mapping (`0x1428CB9B0`) under lgx: nothing to map, the arena being backed where a chunk was
/// handed out; the first calls are said, for the record of which ops the title asks.
pub fn pager_queue_map(op: u32, at: u64, bytes: u64) {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed) + 1;
    if n <= 4 || n.is_power_of_two() {
        tracing::info!(op, at = format_args!("{at:#x}"), bytes, n, "lgx pager: a queue page mapping, nothing to map");
    }
}

fn ranges(chunks: &[(usize, usize)]) -> Vec<Range<u64>> {
    chunks.iter().filter(|c| c.0 != 0).map(|&(at, len)| at as u64..(at + len) as u64).collect()
}

/// Physical chunks placed (`xmem_pager_writeback_ranges_if_unaliased_q`): (address, size) each. `caller`: the offset in
/// the title's image the call returns to; `family`: the chunks' kind, if those placed there are final;
/// `textures`: they are textures and nothing else; `trees`: ray-tracing structures.
pub fn chunks_placed(chunks: &[(usize, usize)], caller: usize, family: Option<&'static str>, textures: bool, trees: bool) -> usize {
    receivers::streamed_placed(&ranges(chunks), lgx_gpu::mem::moved::Placer { caller, family, textures, trees })
}

/// Whether placed chunks go to card memory (`LGX_STREAM_ON_CARD`), and so the title's writes to them have to be told.
pub fn chunks_on_card() -> bool {
    super::on() && larp_core::switch::on(lgx_gpu::mem::moved::STREAM_ON_CARD)
}

/// Chunks stay in RAM after all, for `why`. Before the title runs.
pub fn keep_chunks_in_ram(why: &'static str) {
    lgx_gpu::mem::moved::keep_in_ram(why);
}

/// The title's CPU wrote `[at, at + len)`.
pub fn written(at: usize, len: usize) {
    lgx_gpu::mem::moved::written(at as u64, len as u64);
}

/// Physical chunks released.
pub fn chunks_released(chunks: &[(usize, usize)]) {
    receivers::streamed_released(&ranges(chunks));
}

/// A storage read landed in title memory at `[at, at + len)`: textures there go up.
pub fn storage_landed(at: usize, len: usize) -> usize {
    receivers::mips_landed(at as u64..(at + len) as u64)
}

/// A decoded video frame's present planes, by address: textures starting there go up.
pub fn video_planes(planes: &[usize]) -> usize {
    let ranges: Vec<_> = planes.iter().filter(|&&p| p != 0).map(|&p| p as u64..p as u64 + 1).collect();
    receivers::video_written(&ranges)
}

/// Whether the title resource object `resource` is a texture the card writes (render target, depth or unordered
/// access): its CPU readers read a copy.
pub fn card_written(resource: usize) -> bool {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    let Some(desc) = lgx_gpu::obj::resource::desc(resource as This) else { return false };
    let writes = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER && (desc.Flags & writes).0 != 0
}

/// Records in title list `list`, at its point, the copy of `[level, slice]` of texture `resource` into the `room` bytes at
/// `dst`, its rows `pitch` bytes apart. The rows copied; none when the layer refuses it (the caller then copies as the title
/// does).
///
/// # Safety
/// `list` and `resource` are null or live title objects; the calling thread records `list`.
pub unsafe fn copyback(list: usize, resource: usize, part: [u32; 2], dst: u64, room: u64, pitch: u32) -> Option<u32> {
    // SAFETY: the caller's contract.
    unsafe { receivers::copyback(list as This, resource as This, part, dst, room, pitch) }
}

/// Whether the title is given buffers for the water's textures.
pub fn water_on() -> bool {
    lgx_gpu::rec::home::water_on()
}

/// Where the title's CPU reads what the card writes into texture `resource`.
pub fn cpu_view(resource: usize) -> Option<usize> {
    receivers::cpu_view(resource as This)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: u64 = 0x20_0000_0000;

    #[derive(Default)]
    struct Fake {
        used: u64,
        budget: u64,
        starved: bool,
        peak: u64,
    }

    impl Counters for Fake {
        fn used(&self) -> u64 {
            self.used
        }
        fn set_used(&mut self, used: u64) {
            self.used = used;
        }
        fn budget(&self) -> u64 {
            self.budget
        }
        fn starve(&mut self) {
            self.starved = true;
        }
        fn peak(&mut self) {
            self.peak = self.peak.max(self.used);
        }
    }

    /// A map of the title's layout: `v` virtual then `p` physical chunks of these sizes.
    fn map(virtuals: &[u64], physicals: &[u64], kept: u16) -> Vec<u8> {
        let n = virtuals.len() + physicals.len();
        let mut m = vec![0u8; 16 + 24 * n];
        m[0] = virtuals.len() as u8;
        m[1] = physicals.len() as u8;
        m[2..4].copy_from_slice(&kept.to_le_bytes());
        for (i, &s) in virtuals.iter().chain(physicals).enumerate() {
            m[16 + 24 * i + 16..16 + 24 * i + 24].copy_from_slice(&s.to_le_bytes());
        }
        m
    }

    fn at(m: &[u8], i: usize) -> u64 {
        u64::from_le_bytes(m[16 + 24 * i + 8..16 + 24 * i + 16].try_into().unwrap())
    }

    /// The title's rules: CPU chunks low, GPU high, the base the first chunk's, the used count by blocks, the
    /// release giving everything back.
    #[test]
    fn a_map_gets_every_chunk_and_gives_them_back() {
        let p = Pager::over(BASE, 256 * PAGE);
        let mut t = Fake { budget: u64::MAX, ..Fake::default() };
        let mut m = map(&[3 * PAGE + 5, 100], &[PAGE, 70_000], 0);
        // SAFETY: a local map of the title's layout.
        assert!(unsafe { alloc_map(&p, &mut t, &Map(m.as_mut_ptr())) });
        assert_eq!(at(&m, 0), BASE, "a CPU chunk from the low end");
        assert!(at(&m, 2) >= BASE + 200 * PAGE && at(&m, 3) >= BASE + 200 * PAGE, "GPU chunks from the high end");
        assert_eq!(u64::from_le_bytes(m[8..16].try_into().unwrap()), BASE, "the map's base");
        assert_eq!(t.used, 4 * PAGE + PAGE + 2 * PAGE, "blocks by 64 KiB (the small chunk not counted)");
        assert_eq!(t.peak, t.used);
        // SAFETY: as above.
        unsafe { free_map(&p, &mut t, &Map(m.as_mut_ptr())) };
        assert_eq!(t.used, 0);
        let u = p.usage();
        assert_eq!((u.used, u.free), (0, 256 * PAGE), "every chunk back");
    }

    #[test]
    fn a_map_over_the_budget_is_refused_and_starves() {
        let p = Pager::over(BASE, 64 * PAGE);
        let mut t = Fake { budget: 2 * PAGE, ..Fake::default() };
        let mut m = map(&[2 * PAGE + 1], &[], 0);
        // SAFETY: a local map.
        assert!(!unsafe { alloc_map(&p, &mut t, &Map(m.as_mut_ptr())) });
        assert!(t.starved);
        assert_eq!(p.usage().used, 0);
        // A map the arena cannot hold whole hands out nothing.
        let mut t = Fake { budget: u64::MAX, ..Fake::default() };
        let mut m = map(&[PAGE * 2], &[PAGE * 63], 0);
        // SAFETY: a local map.
        assert!(!unsafe { alloc_map(&p, &mut t, &Map(m.as_mut_ptr())) });
        assert!(!t.starved);
        assert_eq!((p.usage().used, t.used), (0, 0), "what was handed out went back");
    }

    /// A page count trims the last virtual chunk (one page) to its first slots; they stay handed out, and once
    /// they go back as a small chunk the arena is whole again.
    #[test]
    fn a_page_count_keeps_the_first_slots_of_the_last_virtual_chunk() {
        let p = Pager::over(BASE, 16 * PAGE);
        let mut t = Fake { budget: u64::MAX, ..Fake::default() };
        let mut m = map(&[2 * PAGE, PAGE], &[], 3);
        // SAFETY: a local map.
        assert!(unsafe { alloc_map(&p, &mut t, &Map(m.as_mut_ptr())) });
        let page = at(&m, 1);
        // SAFETY: as above.
        unsafe { free_map(&p, &mut t, &Map(m.as_mut_ptr())) };
        assert_eq!(p.usage().used, 3 * SLOT, "the three kept slots");
        assert_eq!(t.used, 0);
        let mut small = map(&[3 * SLOT], &[], 0);
        small[16 + 8..16 + 16].copy_from_slice(&page.to_le_bytes());
        // SAFETY: a local map naming the kept slots.
        unsafe { free_map(&p, &mut t, &Map(small.as_mut_ptr())) };
        assert_eq!(p.usage().free, 16 * PAGE, "the arena whole again");
    }

    #[test]
    fn chunk_shapes_follow_the_title() {
        assert_eq!(pager_bytes(0), 1);
        assert_eq!(pager_bytes(SMALL), SMALL);
        assert_eq!(pager_bytes(SMALL + 1), PAGE - 1);
        assert_eq!(pager_bytes(PAGE), PAGE - 1);
        assert_eq!(pager_bytes(PAGE + 1), PAGE + 1);
        assert_eq!(ranges(&[(0, 8), (0x1000, 0x20)]), vec![0x1000..0x1020]);
    }

    /// The receivers count what the hooks hand them; a texture nobody made is no copyback.
    #[test]
    fn receivers_hear_the_hooks() {
        let c = receivers::counts();
        let (placed, released, videos) =
            (c.streamed_placed.load(Ordering::Relaxed), c.streamed_released.load(Ordering::Relaxed), c.video_frames.load(Ordering::Relaxed));
        let mips = c.mips_landed.load(Ordering::Relaxed);
        assert_eq!(chunks_placed(&[(0x7000_0000, 0x1000), (0, 4)], 0, None, false, false), 0);
        chunks_released(&[(0x7000_0000, 0x1000)]);
        assert_eq!(storage_landed(0x7000_0000, 0x1000), 0);
        assert_eq!(video_planes(&[0x7000_0000, 0]), 0);
        assert!(c.streamed_placed.load(Ordering::Relaxed) > placed);
        assert!(c.streamed_released.load(Ordering::Relaxed) > released);
        assert!(c.video_frames.load(Ordering::Relaxed) > videos);
        assert!(c.mips_landed.load(Ordering::Relaxed) > mips);
        let block = [0u64; 8];
        assert!(!card_written(block.as_ptr() as usize), "not one of the layer's");
        // SAFETY: null objects are refused before use.
        assert_eq!(unsafe { copyback(0, 0, [0, 0], 0x1000, 0x1000, 256) }, None);
    }

    /// beta2 (the default): the pager under lgx is never opened by a hook, and its title entry points answer as a
    /// closed pager does.
    #[test]
    fn beta2_takes_none_of_the_lgx_memory_paths() {
        assert!(!super::super::on());
        assert!(PAGER.get().is_none(), "no hook opened the lgx pager");
        let mut m = map(&[PAGE], &[], 0);
        // SAFETY: a local map; the closed pager reads nothing of it.
        assert!(!unsafe { title_alloc_map(m.as_mut_ptr()) });
        assert_eq!(at(&m, 0), 0, "nothing written");
    }
}

#[cfg(test)]
mod budget_tests {
    use larp_gpu::console::Console::SeriesS;
    use larp_gpu::pager::AUTO_BUDGET;

    use super::stream_budget;

    #[test]
    fn the_title_keeps_its_budget_unless_asked_or_the_card_is_small() {
        let mb = |m: u64| Some(m << 20);
        assert_eq!(stream_budget(None, 0, 32768, SeriesS), None);
        assert_eq!(stream_budget(None, 16, 32768, SeriesS), None);
        assert_eq!(stream_budget(None, 8, 32768, SeriesS), mb(3000));
        assert_eq!(stream_budget(None, 6, 32768, SeriesS), mb(2500));
        assert_eq!(stream_budget(mb(2000), 8, 32768, SeriesS), mb(2000));
        assert_eq!(stream_budget(Some(AUTO_BUDGET), 0, 8176, SeriesS), mb(3000));
        assert_eq!(stream_budget(Some(AUTO_BUDGET), 8, 32768, SeriesS), mb(3000));
    }
}

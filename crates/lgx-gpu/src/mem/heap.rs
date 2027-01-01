//! Card memory for images: 16 MiB blocks, images placed inside them, the card's budget deciding growth.
//!
//! The heap's model:
//! - blocks of [`BLOCK`] per (memory type, class), classes [`Class::Small`] (at most [`SMALL_MOST`]) and
//!   [`Class::Large`]; an image over a block gets memory of its own;
//! - where card memory is ranked (`LGX_MEMORY_PRIORITY`), images the card writes have blocks of a class of their own
//!   ([`Class::Target`]), as a block has one rank, and they do not spill;
//! - a place is the best-fitting gap of the fullest block that has one; gaps are kept by offset and by size, and
//!   merged when a place is given back;
//! - a new block is taken only if the heap's use, the block and the headroom fit the budget
//!   (`VK_EXT_memory_budget`); otherwise any class's gap in a card block is used, then a host memory type (spill);
//! - empty blocks are kept [`KEEP_EMPTY`], one per key always (the spare), then freed ([`trim`]).
//!
//! Places come back through `crate::mem::retire` (after the card is past the image's last use), never at drop.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;
use lgx_vk::ledger::Owner;

pub const BLOCK: u64 = 16 << 20;
pub const SMALL_MOST: u64 = 128 << 10;
pub const KEEP_EMPTY: Duration = Duration::from_secs(2);
/// The budget is read at most this often (and after every block taken or freed).
const BUDGET_EVERY: Duration = Duration::from_millis(16);

pub static BLOCKS: AtomicU64 = AtomicU64::new(0);
pub static BLOCK_BYTES: AtomicU64 = AtomicU64::new(0);
pub static PLACED_BYTES: AtomicU64 = AtomicU64::new(0);
pub static OWN_BYTES: AtomicU64 = AtomicU64::new(0);
pub static SPILLED_BYTES: AtomicU64 = AtomicU64::new(0);
pub static REFUSED_FOR_BUDGET: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Class {
    Small,
    Large,
    /// Images the card writes, of any size, where memory is ranked.
    Target,
}

impl Class {
    pub fn of(size: u64) -> Class {
        if size <= SMALL_MOST { Class::Small } else { Class::Large }
    }

    /// The classes whose gaps are used when it may have no new block, in order. None uses those of targets: a target takes a
    /// new block whatever the budget says, so each gap a texture filled there cost the card another block, without end.
    fn others(self) -> &'static [Class] {
        match self {
            Class::Small => &[Class::Large],
            Class::Large => &[Class::Small],
            Class::Target => &[Class::Large, Class::Small],
        }
    }

    fn owner(self) -> Owner {
        if self == Class::Target { Owner::Targets } else { Owner::Images }
    }
}

/// The free gaps of one block.
#[derive(Debug)]
pub struct Ranges {
    by_offset: BTreeMap<u64, u64>,
    by_size: BTreeSet<(u64, u64)>,
    free: u64,
}

impl Ranges {
    pub fn new(len: u64) -> Ranges {
        let mut r = Ranges { by_offset: BTreeMap::new(), by_size: BTreeSet::new(), free: 0 };
        r.insert(0, len);
        r
    }

    fn insert(&mut self, off: u64, len: u64) {
        self.by_offset.insert(off, len);
        self.by_size.insert((len, off));
        self.free += len;
    }

    fn remove(&mut self, off: u64, len: u64) {
        self.by_offset.remove(&off);
        self.by_size.remove(&(len, off));
        self.free -= len;
    }

    pub fn free(&self) -> u64 {
        self.free
    }

    /// The smallest gap that holds `size` at `align`: its aligned offset (the gap's head and tail stay free).
    pub fn take(&mut self, size: u64, align: u64) -> Option<u64> {
        let align = align.max(1);
        let (len, off, at) = self.by_size.range((size, 0)..).find_map(|&(len, off)| {
            let at = off.next_multiple_of(align);
            (at + size <= off + len).then_some((len, off, at))
        })?;
        self.remove(off, len);
        if at > off {
            self.insert(off, at - off);
        }
        let end = at + size;
        if end < off + len {
            self.insert(end, off + len - end);
        }
        Some(at)
    }

    /// Gives `[off, off + len)` back, merged with the gaps next to it.
    pub fn give(&mut self, off: u64, len: u64) {
        let (mut off, mut len) = (off, len);
        if let Some((&p, &pl)) = self.by_offset.range(..off).next_back()
            && p + pl == off
        {
            self.remove(p, pl);
            off = p;
            len += pl;
        }
        if let Some(&nl) = self.by_offset.get(&(off + len)) {
            self.remove(off + len, nl);
            len += nl;
        }
        self.insert(off, len);
    }

    #[cfg(test)]
    fn gaps(&self) -> Vec<(u64, u64)> {
        self.by_offset.iter().map(|(&o, &l)| (o, l)).collect()
    }
}

struct Block {
    memory: vk::DeviceMemory,
    ranges: Ranges,
    /// When it became empty (none while it holds a place).
    empty_since: Option<Instant>,
}

/// Where an image's memory is.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub memory: vk::DeviceMemory,
    pub offset: u64,
    pub size: u64,
    /// The block's key and index, or none for memory of its own.
    block: Option<(Key, usize)>,
    pub spilled: bool,
}

// SAFETY: Vulkan handles.
unsafe impl Send for Place {}

type Key = (u32, Class);

#[derive(Default)]
struct Heap {
    blocks: BTreeMap<Key, Vec<Option<Block>>>,
}

// SAFETY: Vulkan handles, used under the heap's lock.
unsafe impl Send for Heap {}

fn heap() -> &'static Mutex<Heap> {
    static H: OnceLock<Mutex<Heap>> = OnceLock::new();
    H.get_or_init(Mutex::default)
}

/// Headroom kept free under the card's budget: max(heap/32, the reserve), the reserve max(VRAM/8, 2 GiB) on cards of
/// 15 GiB or more, else 1.25 GiB. [`RESERVE_MIB`] says it for the run.
pub fn headroom(vram: u64) -> u64 {
    static ASKED: OnceLock<Option<u64>> = OnceLock::new();
    if let Some(asked) = *ASKED.get_or_init(|| std::env::var(RESERVE_MIB).ok().and_then(|v| reserve_asked(&v))) {
        return asked;
    }
    headroom_by_size(vram)
}

fn headroom_by_size(vram: u64) -> u64 {
    let reserve = if vram >= 15 << 30 { (vram / 8).max(2 << 30) } else { 5 << 28 };
    (vram / 32).max(reserve)
}

/// The card memory kept free under the budget, in MiB: textures and streamed chunks are refused a new block past it.
const RESERVE_MIB: &str = "LGX_CARD_RESERVE_MIB";

/// MiB as bytes, 128 at least; none for what is no number.
fn reserve_asked(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()?.max(128).checked_mul(1 << 20)
}

/// What a run that plays a small card (`LGX_CARD_GIB` under 15) gives the parts of card memory that do not follow the
/// budget by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Budget to be left beside the title's mapped heap for it to be made.
    pub beside_mapped: u64,
    /// The most textures the title gave back may hold.
    pub kept: u64,
    /// The most the slabs of streamed chunks take together.
    pub slabs: u64,
}

/// The plan for a card of `gib` GiB; none for 0 (not asked) and for cards of 15 GiB or more, which keep their rules.
pub fn plan(gib: u64) -> Option<Plan> {
    let size = gib.checked_mul(1 << 30)?;
    (gib != 0 && gib < 15).then(|| Plan { beside_mapped: 5 << 29, kept: size / 32, slabs: size / 16 })
}

/// The most the slabs of streamed chunks take together, if the run says so ([`SLABS_MIB`]).
pub fn slabs_most() -> Option<u64> {
    static MOST: OnceLock<Option<u64>> = OnceLock::new();
    *MOST.get_or_init(|| std::env::var(SLABS_MIB).ok().and_then(|v| slabs_asked(&v)))
}

/// MiB as bytes; none for what is no number.
fn slabs_asked(value: &str) -> Option<u64> {
    value.trim().parse::<u64>().ok()?.checked_mul(1 << 20)
}

pub const SLABS_MIB: &str = "LGX_SLABS_MIB";

/// GiB of the card this run plays, 0 for the card as it is.
pub fn card_gib() -> u64 {
    static GIB: OnceLock<u64> = OnceLock::new();
    *GIB.get_or_init(|| std::env::var(CARD_GIB).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(0))
}

pub const CARD_GIB: &str = "LGX_CARD_GIB";

/// The device-local heap's (usage, budget, size), read at most every [`BUDGET_EVERY`] unless `fresh`.
pub(super) fn card_budget(dev: &lgx_vk::Device, fresh: bool) -> (u64, u64, u64) {
    static LAST: Mutex<Option<(Instant, (u64, u64, u64))>> = Mutex::new(None);
    let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if !fresh && let Some((at, v)) = *l && at.elapsed() < BUDGET_EVERY {
        return v;
    }
    let mut v = (0, u64::MAX, 0);
    for (i, (used, budget, local)) in dev.heap_budgets().into_iter().enumerate() {
        if local {
            let size = dev.mem_props.memory_heaps[i].size;
            if size > v.2 {
                v = (used, budget, size);
            }
        }
    }
    *l = Some((Instant::now(), v));
    v
}

fn fits(dev: &lgx_vk::Device, need: u64) -> bool {
    let (used, budget, size) = card_budget(dev, false);
    used + need + headroom(size) <= budget
}

/// Whether images still find card memory: the bytes the card is past the point where a block may be taken ([`fits`];
/// 0: it may), and then the bytes free in the card's blocks (not counted while a block may be taken). None when no
/// budget is known.
pub fn room(dev: &lgx_vk::Device) -> Option<(u64, u64)> {
    let (used, budget, size) = card_budget(dev, false);
    if size == 0 || budget == u64::MAX {
        return None;
    }
    let over = (used + BLOCK + headroom(size)).saturating_sub(budget);
    if over == 0 {
        return Some((0, 0));
    }
    let h = heap().lock().unwrap_or_else(|e| e.into_inner());
    Some((over, h.blocks.iter().filter(|(key, _)| !is_spill(**key)).flat_map(|(_, b)| b.iter().flatten()).map(|b| b.ranges.free()).sum()))
}

/// Bytes free in the blocks of images on the card.
pub fn free_on_card() -> u64 {
    let h = heap().lock().unwrap_or_else(|e| e.into_inner());
    h.blocks.iter().filter(|(key, _)| !is_spill(**key)).flat_map(|(_, b)| b.iter().flatten()).map(|b| b.ranges.free()).sum()
}

/// `LGX_GIVE_BACK`: on a card that is nearly full, what is held and not used makes way: textures nobody shows
/// (`crate::stream::kept`), and the room in the slabs of streamed chunks ([`super::moved`]).
const GIVE_BACK: &str = "LGX_GIVE_BACK";

pub fn gives_back() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(GIVE_BACK))
}

/// An image of `size` bytes, made as `ci`, lies in system memory: said once for each kind of image, 40 lines at most.
pub fn tell_spilled(ci: &vk::ImageCreateInfo, size: u64) {
    super::proof::void("an image was given the PC's memory");
    const LINES: usize = 40;
    type Kind = (i32, [u32; 3], [u32; 3], u32, u32);
    static TOLD: Mutex<BTreeSet<Kind>> = Mutex::new(BTreeSet::new());
    let extent = [ci.extent.width, ci.extent.height, ci.extent.depth];
    let kind = (ci.format.as_raw(), extent, [ci.mip_levels, ci.array_layers, ci.samples.as_raw()], ci.usage.as_raw(), ci.flags.as_raw());
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if told.len() < LINES && told.insert(kind) {
        let n = told.len();
        drop(told);
        tracing::info!(n, ?extent, mips = ci.mip_levels, layers = ci.array_layers, samples = ?ci.samples, format = ?ci.format, usage = ?ci.usage, flags = ?ci.flags, kib = size >> 10, "lgx tex: an image in system memory, the card's budget being spent");
    }
}

/// Whether `need` more bytes of system memory stay 4 GiB under its budget.
fn host_fits(dev: &lgx_vk::Device, need: u64) -> bool {
    dev.heap_budgets().into_iter().filter(|&(_, _, local)| !local).all(|(used, budget, _)| used + need + (4 << 30) <= budget)
}

/// Memory for an image with requirements `req`: a place in a card block, memory of its own, or a host type when the
/// card's budget is spent. None when no memory type could hold it. `target`: the card writes it. Where memory is ranked such
/// an image goes to the card whatever the budget says: what has a lower rank makes room.
pub fn place(dev: &lgx_vk::Device, req: &vk::MemoryRequirements, target: bool) -> Option<Place> {
    let card = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
    let target = target && lgx_vk::ledger::ranked();
    let class = if target { Class::Target } else { Class::of(req.size) };
    if req.size > BLOCK {
        let mut spill = !target && !fits(dev, req.size);
        let ty = if spill { host_type(dev, req.memory_type_bits).unwrap_or(card) } else { card };
        let mut memory = allocate(dev, req.size, ty, class.owner()).or_else(|| (ty != card).then(|| allocate(dev, req.size, card, class.owner())).flatten());
        if memory.is_none() && target {
            spill = true;
            memory = host_type(dev, req.memory_type_bits).and_then(|ty| allocate(dev, req.size, ty, class.owner()));
        }
        let memory = memory?;
        OWN_BYTES.fetch_add(req.size, Ordering::Relaxed);
        return Some(Place { memory, offset: 0, size: req.size, block: None, spilled: spill });
    }
    let mut h = heap().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(p) = h.take_in((card, class), req) {
        return Some(p);
    }
    let fits = fits(dev, BLOCK);
    // (A target past the budget: gaps between textures first.)
    if target && !fits && let Some(p) = class.others().iter().find_map(|&other| h.take_in((card, other), req)) {
        return Some(p);
    }
    let may_grow = target || fits;
    if may_grow {
        if let Some(p) = h.grow(dev, (card, class), req, false) {
            return Some(p);
        }
    } else {
        REFUSED_FOR_BUDGET.fetch_add(1, Ordering::Relaxed);
    }
    if !may_grow || target {
        // Any class's gap in a card block before spilling.
        if let Some(p) = class.others().iter().find_map(|&other| h.take_in((card, other), req)) {
            return Some(p);
        }
    }
    // Spill only while system memory has room too (its budget less 4 GiB for the title and the rest of the machine).
    let host = host_type(dev, req.memory_type_bits).filter(|_| host_fits(dev, BLOCK));
    if let Some(ty) = host {
        if let Some(p) = h.take_in((ty, class), req) {
            return Some(p);
        }
        if let Some(p) = h.grow(dev, (ty, class), req, true) {
            return Some(p);
        }
    }
    // Out of host memory too: the card's budget is advice, the card may still take it.
    h.grow(dev, (card, class), req, false)
}

/// A host memory type in `bits` (not device-local), for spilling.
fn host_type(dev: &lgx_vk::Device, bits: u32) -> Option<u32> {
    (0..dev.mem_props.memory_type_count).find(|&i| {
        let f = dev.mem_props.memory_types[i as usize].property_flags;
        bits & (1 << i) != 0 && !f.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL) && f.contains(vk::MemoryPropertyFlags::HOST_VISIBLE)
    })
}

fn allocate(dev: &lgx_vk::Device, size: u64, ty: u32, owner: Owner) -> Option<vk::DeviceMemory> {
    // SAFETY: a plain allocation on a live device.
    unsafe { lgx_vk::ledger::allocate(&dev.raw, &dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(size).memory_type_index(ty), owner) }.ok()
}

impl Heap {
    /// A place in the fullest block of `key` that has a gap for it.
    fn take_in(&mut self, key: Key, req: &vk::MemoryRequirements) -> Option<Place> {
        let blocks = self.blocks.get_mut(&key)?;
        let i = blocks
            .iter()
            .enumerate()
            .filter_map(|(i, b)| b.as_ref().filter(|b| b.ranges.free() >= req.size).map(|b| (b.ranges.free(), i)))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .find_map(|(_, i)| {
                let b = blocks[i].as_mut()?;
                let off = b.ranges.take(req.size, req.alignment)?;
                Some((i, off))
            });
        let (i, offset) = i?;
        let b = blocks[i].as_mut()?;
        b.empty_since = None;
        PLACED_BYTES.fetch_add(req.size, Ordering::Relaxed);
        let spilled = is_spill(key);
        if spilled {
            SPILLED_BYTES.fetch_add(req.size, Ordering::Relaxed);
        }
        Some(Place { memory: b.memory, offset, size: req.size, block: Some((key, i)), spilled })
    }

    /// A new block for `key`, and the place in it.
    fn grow(&mut self, dev: &lgx_vk::Device, key: Key, req: &vk::MemoryRequirements, spill: bool) -> Option<Place> {
        let memory = allocate(dev, BLOCK, key.0, key.1.owner())?;
        card_budget(dev, true);
        BLOCKS.fetch_add(1, Ordering::Relaxed);
        BLOCK_BYTES.fetch_add(BLOCK, Ordering::Relaxed);
        if spill {
            SPILL_KEYS.lock().unwrap_or_else(|e| e.into_inner()).insert(key);
        }
        let blocks = self.blocks.entry(key).or_default();
        let b = Block { memory, ranges: Ranges::new(BLOCK), empty_since: None };
        match blocks.iter().position(Option::is_none) {
            Some(i) => blocks[i] = Some(b),
            None => blocks.push(Some(b)),
        }
        self.take_in(key, req)
    }
}

static SPILL_KEYS: Mutex<BTreeSet<Key>> = Mutex::new(BTreeSet::new());

fn is_spill(key: Key) -> bool {
    SPILL_KEYS.lock().unwrap_or_else(|e| e.into_inner()).contains(&key)
}

/// Gives a place back. Only once the card is past the image's last use (`crate::mem::retire`).
pub fn give(d: &ash::Device, p: Place) {
    match p.block {
        None => {
            OWN_BYTES.fetch_sub(p.size, Ordering::Relaxed);
            // SAFETY: the image's own memory; the image is destroyed.
            unsafe { lgx_vk::ledger::free(d, p.memory) };
        }
        Some((key, i)) => {
            PLACED_BYTES.fetch_sub(p.size, Ordering::Relaxed);
            if p.spilled {
                SPILLED_BYTES.fetch_sub(p.size, Ordering::Relaxed);
            }
            let mut h = heap().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(Some(b)) = h.blocks.get_mut(&key).and_then(|v| v.get_mut(i)) {
                b.ranges.give(p.offset, p.size);
                if b.ranges.free() == BLOCK {
                    b.empty_since = Some(Instant::now());
                }
            }
        }
    }
}

/// Frees blocks empty for [`KEEP_EMPTY`], keeping one empty block per key (spilled keys keep none). From the prologue.
pub fn trim(d: &ash::Device) {
    let mut h = heap().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    for (&key, blocks) in h.blocks.iter_mut() {
        let mut spare = !is_spill(key);
        for slot in blocks.iter_mut() {
            let Some(b) = slot else { continue };
            let Some(since) = b.empty_since else { continue };
            if spare {
                spare = false;
                continue;
            }
            if now.duration_since(since) >= KEEP_EMPTY {
                // SAFETY: an empty block: no image is bound in it any more (every place came back through retire).
                unsafe { lgx_vk::ledger::free(d, b.memory) };
                BLOCKS.fetch_sub(1, Ordering::Relaxed);
                BLOCK_BYTES.fetch_sub(BLOCK, Ordering::Relaxed);
                *slot = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Random takes and gives against a model of the bytes in use: no overlap, every place aligned, and every gap
    /// merged once all are given back.
    #[test]
    fn a_small_card_has_a_plan_and_a_large_one_keeps_its_rules() {
        assert_eq!([0, 15, 32].map(plan), [None; 3]);
        assert_eq!(["256", " 768 ", "0", "", "x"].map(slabs_asked), [Some(256 << 20), Some(768 << 20), Some(0), None, None]);
        assert_eq!(plan(8), Some(Plan { beside_mapped: 5 << 29, kept: 256 << 20, slabs: 512 << 20 }));
    }

    /// A target and a texture of one size: with ranks in blocks of their own, without in one kind of block, as before.
    #[test]
    fn targets_have_blocks_of_their_own_where_memory_is_ranked() {
        let Some(host) = crate::host::vk() else { return println!("skipped: no card") };
        let req = vk::MemoryRequirements { size: 1 << 20, alignment: 1 << 16, memory_type_bits: u32::MAX };
        let [target, texture] = [true, false].map(|t| place(&host.dev, &req, t).unwrap());
        let class = |p: &Place| p.block.unwrap().0.1;
        let ranked = lgx_vk::ledger::ranked();
        println!("ranked: {ranked}");
        if larp_core::switch::is_set("LGX_MEMORY_PRIORITY") {
            assert_eq!(ranked, larp_core::switch::on("LGX_MEMORY_PRIORITY"), "the driver has no VK_EXT_memory_priority");
        }
        assert_eq!((class(&target), class(&texture)), (if ranked { Class::Target } else { Class::Large }, Class::Large));
        assert!(!ranked || target.memory != texture.memory);
        give(&host.dev.raw, target);
        give(&host.dev.raw, texture);
    }

    /// Without ranks nothing is a target, and a small image refused a block looks where it did before.
    #[test]
    fn other_classes_are_asked_in_order() {
        assert_eq!(Class::Small.others()[0], Class::Large);
        assert_eq!(Class::Large.others()[0], Class::Small);
        assert!([Class::Small, Class::Large, Class::Target].iter().all(|c| !c.others().contains(&Class::Target)));
    }

    #[test]
    fn ranges_model() {
        let mut r = Ranges::new(BLOCK);
        let mut live: Vec<(u64, u64)> = Vec::new();
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            if live.is_empty() || next() % 3 != 0 {
                let size = 256 * (1 + next() % 2048);
                let align = [256, 4096, 65536][(next() % 3) as usize];
                if let Some(at) = r.take(size, align) {
                    assert_eq!(at % align, 0);
                    assert!(at + size <= BLOCK);
                    assert!(live.iter().all(|&(o, l)| at + size <= o || o + l <= at), "overlap at {at:#x}");
                    live.push((at, size));
                }
            } else {
                let (o, l) = live.swap_remove((next() % live.len() as u64) as usize);
                r.give(o, l);
            }
            assert_eq!(r.free() + live.iter().map(|&(_, l)| l).sum::<u64>(), BLOCK);
        }
        for (o, l) in live.drain(..) {
            r.give(o, l);
        }
        assert_eq!(r.gaps(), vec![(0, BLOCK)]);
    }

    #[test]
    fn best_fit_and_classes() {
        let mut r = Ranges::new(1 << 20);
        let a = r.take(256 << 10, 256).unwrap();
        let b = r.take(64 << 10, 256).unwrap();
        r.give(a, 256 << 10);
        // Gaps now: the freed head [0, 256 KiB) and the tail [320 KiB, 1 MiB).
        let c = r.take(64 << 10, 256).unwrap();
        assert_eq!(c, 0, "the smallest fitting gap is the freed head, not the larger tail");
        assert_eq!(b, 256 << 10);
        assert_eq!(Class::of(128 << 10), Class::Small);
        assert_eq!(Class::of((128 << 10) + 1), Class::Large);
        assert_eq!(["512", " 0 ", "", "x"].map(reserve_asked), [Some(512 << 20), Some(128 << 20), None, None]);
        assert_eq!(headroom_by_size(32 << 30), 4 << 30);
        assert_eq!(headroom_by_size(8 << 30), 5 << 28);
    }
}

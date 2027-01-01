//! Card memory for title pages: taken from the driver in blocks, handed out in whole pages.

use super::records::VramRange;
use super::{PAGE, lock};
use crate::queues::Shared;
use crate::{Device, Result};
use ash::vk;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

/// Memory is taken from the driver in blocks of this many MiB (more for a larger request): a power of two, 16 to 256.
/// What the last block has over is lost to the card's other users, which counts on a small card. Under 256 the zeros
/// beneath empty pages are 16 MiB, not 64.
pub const BLOCK_MIB: &str = "LGX_TITLE_BLOCK_MIB";

/// The bytes of a block and of the zeros, for [`BLOCK_MIB`] as it is set.
fn sizes_for(asked: Option<&str>) -> (u64, u64) {
    let usual = (256 << 20, 64 << 20);
    let Some(asked) = asked.map(str::trim).filter(|v| !v.is_empty()) else { return usual };
    match asked.parse::<u64>() {
        Ok(256) => usual,
        Ok(mib) if mib.is_power_of_two() && (16..256).contains(&mib) => (mib << 20, 16 << 20),
        _ => {
            tracing::warn!("{BLOCK_MIB}: {asked:?} is no power of two from 16 to 256; 256 is used");
            usual
        }
    }
}

fn sizes() -> (u64, u64) {
    static SIZES: OnceLock<(u64, u64)> = OnceLock::new();
    *SIZES.get_or_init(|| sizes_for(std::env::var(BLOCK_MIB).ok().as_deref()))
}

/// The bytes of the zeros beneath the empty pages of the claimed windows.
pub(super) fn zeros() -> u64 {
    sizes().1
}

/// Memory of the card's, and a plain buffer over the whole of it. New pages are zeroed and split views filled through
/// the buffer and not through the title's address, where other memory (the zeros of empty pages, the title's own RAM)
/// may lie by the time the card gets to it.
struct Block {
    mem: vk::DeviceMemory,
    buf: vk::Buffer,
    len: u64,
    /// Free ranges, apart from each other: offset -> len.
    free: BTreeMap<u64, u64>,
}

/// A physical page of the title's, as whoever maps them names it.
pub type Page = [usize; 2];

/// Card pages that several addresses show, because the title has those addresses show one physical page.
#[derive(Default)]
struct Holders {
    /// Where the card page of a title page lies: block and offset.
    at: HashMap<Page, (usize, u64)>,
    /// How many addresses show a card page, and for which title page.
    held: HashMap<(usize, u64), (u32, Page)>,
}

impl Holders {
    /// One more address shows `page`: the card page it has, if any.
    fn join(&mut self, page: Page) -> Option<(usize, u64)> {
        let place = *self.at.get(&page)?;
        self.held.get_mut(&place)?.0 += 1;
        Some(place)
    }

    /// The first address that shows `page` has the card page at `place`.
    fn first(&mut self, page: Page, place: (usize, u64)) {
        self.at.insert(page, place);
        self.held.insert(place, (1, page));
    }

    /// An address shows the card page at `place` no more. Whether none does now.
    fn leave(&mut self, place: (usize, u64)) -> bool {
        let Some((n, page)) = self.held.get_mut(&place) else { return true };
        *n -= 1;
        if *n > 0 {
            return false;
        }
        let page = *page;
        self.held.remove(&place);
        self.at.remove(&page);
        true
    }
}

/// Blocks are kept to the end.
pub(super) struct Vram {
    dev: Arc<Device>,
    /// Taken before `blocks`.
    shared: Mutex<Holders>,
    blocks: Mutex<Vec<Block>>,
}

impl Vram {
    pub fn new(dev: &Arc<Device>) -> Arc<Vram> {
        Arc::new(Vram { dev: dev.clone(), shared: Mutex::default(), blocks: Mutex::default() })
    }

    /// (Bytes taken from the driver, bytes handed out.)
    pub fn bytes(&self) -> (u64, u64) {
        let blocks = lock(&self.blocks);
        let taken: u64 = blocks.iter().map(|b| b.len).sum();
        let free: u64 = blocks.iter().map(|b| b.free.values().sum::<u64>()).sum();
        (taken, taken - free)
    }

    /// `len` bytes, in as many pieces as it takes. The driver is asked for a new block outside the lock.
    pub fn take(&self, len: u64) -> Result<Vec<VramRange>> {
        let mut out = Vec::new();
        let mut need = len;
        loop {
            for (block, b) in lock(&self.blocks).iter_mut().enumerate() {
                while need > 0
                    && let Some((offset, len)) = take_first(&mut b.free, need)
                {
                    out.push(VramRange { block, mem: b.mem, buf: b.buf, offset, len });
                    need -= len;
                }
            }
            if need == 0 {
                return Ok(out);
            }
            let len = sizes().0.max(need.next_multiple_of(PAGE));
            match block(&self.dev, len) {
                Ok((mem, buf)) => lock(&self.blocks).push(Block { mem, buf, len, free: BTreeMap::from([(0, len)]) }),
                Err(e) => {
                    out.into_iter().for_each(|v| self.back(v));
                    return Err(e);
                }
            }
        }
    }

    /// Memory for addresses in a row, [`PAGE`] bytes each, that show the title's `pages` (none: memory of its own): those
    /// of one page get one card page. Also the pieces that no address had before.
    pub fn take_for(&self, pages: &[Option<Page>]) -> Result<(Vec<VramRange>, Vec<VramRange>)> {
        let (mut all, mut new): (Vec<VramRange>, Vec<VramRange>) = (Vec::new(), Vec::new());
        let mut shared = lock(&self.shared);
        for page in pages {
            if let Some((block, offset)) = page.and_then(|p| shared.join(p)) {
                let (mem, buf) = {
                    let b = &lock(&self.blocks)[block];
                    (b.mem, b.buf)
                };
                join(&mut all, VramRange { block, mem, buf, offset, len: PAGE });
                continue;
            }
            match self.take(PAGE) {
                // (Blocks are handed out in whole pages: one piece.)
                Ok(got) => got.into_iter().for_each(|v| {
                    if let Some(p) = page {
                        shared.first(*p, (v.block, v.offset));
                    }
                    join(&mut all, v);
                    join(&mut new, v);
                }),
                Err(e) => {
                    drop(shared);
                    all.into_iter().for_each(|v| self.give(v));
                    return Err(e);
                }
            }
        }
        Ok((all, new))
    }

    /// (Addresses that show a card page by the title's page, such card pages), in bytes.
    pub fn shared(&self) -> (u64, u64) {
        let s = lock(&self.shared);
        (s.held.values().map(|h| u64::from(h.0)).sum::<u64>() * PAGE, s.held.len() as u64 * PAGE)
    }

    /// An address has no more use for `v`. What others show stays.
    pub fn give(&self, v: VramRange) {
        let mut shared = lock(&self.shared);
        if shared.held.is_empty() {
            return self.back(v);
        }
        for offset in (v.offset..v.offset + v.len).step_by(PAGE as usize) {
            if shared.leave((v.block, offset)) {
                self.back(VramRange { offset, len: PAGE, ..v });
            }
        }
    }

    fn back(&self, v: VramRange) {
        give_back(&mut lock(&self.blocks)[v.block].free, v.offset, v.len);
    }
}

impl Drop for Vram {
    fn drop(&mut self) {
        for b in lock(&self.blocks).drain(..) {
            // SAFETY: nothing holds a range of it any more, and the card is idle (its owner waited).
            unsafe {
                self.dev.raw.destroy_buffer(b.buf, None);
                crate::ledger::free(&self.dev.raw, b.mem);
            }
        }
    }
}

/// `v` behind the last of `out`, as one piece with it where it goes on there.
fn join(out: &mut Vec<VramRange>, v: VramRange) {
    match out.last_mut() {
        Some(last) if last.block == v.block && last.offset + last.len == v.offset => last.len += v.len,
        _ => out.push(v),
    }
}

/// Up to `need` bytes of the first free range: (offset, length).
fn take_first(free: &mut BTreeMap<u64, u64>, need: u64) -> Option<(u64, u64)> {
    let (at, len) = free.pop_first()?;
    let n = len.min(need);
    if n < len {
        free.insert(at + n, len - n);
    }
    Some((at, n))
}

fn give_back(free: &mut BTreeMap<u64, u64>, mut at: u64, mut len: u64) {
    if let Some((&before, &n)) = free.range(..at).next_back()
        && before + n == at
    {
        free.remove(&before);
        at = before;
        len += n;
    }
    if let Some(n) = free.remove(&(at + len)) {
        len += n;
    }
    free.insert(at, len);
}

/// `len` bytes of the card's memory, and a buffer over them.
pub(super) fn block(dev: &Device, len: u64) -> Result<(vk::DeviceMemory, vk::Buffer)> {
    let d = &dev.raw;
    let mut flags = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
    let info = vk::MemoryAllocateInfo::default().allocation_size(len).memory_type_index(dev.caps.vram_type).push_next(&mut flags);
    let usage = vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC;
    // SAFETY: plain creations on a live device; the first is undone where a later one fails.
    unsafe {
        let mem = crate::ledger::allocate(d, &dev.mem_props, &info, crate::ledger::Owner::TitleBlocks)?;
        match buffer_over(d, mem, &vk::BufferCreateInfo::default().size(len).usage(usage).shared()) {
            Ok(buf) => Ok((mem, buf)),
            Err(e) => {
                crate::ledger::free(d, mem);
                Err(e.into())
            }
        }
    }
}

/// A buffer over `mem`, from its start.
///
/// # Safety
/// `mem` is live memory of `d` that a buffer made with `info` can lie in, and as long.
pub(super) unsafe fn buffer_over(d: &ash::Device, mem: vk::DeviceMemory, info: &vk::BufferCreateInfo) -> ash::prelude::VkResult<vk::Buffer> {
    // SAFETY: the caller's.
    unsafe {
        let buf = d.create_buffer(info, None)?;
        if let Err(e) = d.bind_buffer_memory(buf, mem, 0) {
            d.destroy_buffer(buf, None);
            return Err(e);
        }
        Ok(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_as_large_as_asked_and_as_before_without_a_word() {
        let usual = (256 << 20, 64 << 20);
        for asked in [None, Some(""), Some("256"), Some("0"), Some("8"), Some("24"), Some("512"), Some("big")] {
            assert_eq!(sizes_for(asked), usual, "{asked:?}");
        }
        assert_eq!([" 16 ", "32", "128"].map(|a| sizes_for(Some(a))), [16, 32, 128].map(|m| (m << 20, 16 << 20)));
    }

    /// Requests larger than a block, and ones over the end of one, get all their bytes, no two the same, and give all
    /// back; what the driver was asked for exceeds what is in use by less than a block.
    #[test]
    fn requests_spread_over_blocks() {
        let Some(dev) = Device::shared() else { return };
        let v = Vram::new(&dev);
        let block = sizes().0;
        let mut held = Vec::new();
        let mut asked = 0;
        for len in [PAGE, block / 2 + PAGE, 3 * PAGE, block + 5 * PAGE, block / 2, 7 * PAGE] {
            let got = v.take(len).unwrap();
            assert_eq!(got.iter().map(|r| r.len).sum::<u64>(), len);
            (held, asked) = ([held, got].concat(), asked + len);
            assert_eq!(v.bytes().1, asked);
            assert!(v.bytes().0 - asked < block, "{} for {asked}", v.bytes().0);
        }
        let mut at: Vec<_> = held.iter().map(|r| (r.block, r.offset, r.len)).collect();
        at.sort_unstable();
        assert!(at.windows(2).all(|w| w[0].0 != w[1].0 || w[0].1 + w[0].2 <= w[1].1), "{at:?}");
        println!("block {} MiB: {} MiB taken for {} MiB", block >> 20, v.bytes().0 >> 20, asked >> 20);
        held.into_iter().for_each(|r| v.give(r));
        assert_eq!(v.bytes().1, 0);
        assert!(lock(&v.blocks).iter().all(|b| b.free.iter().eq([(&0, &b.len)])));
    }

    #[test]
    fn a_shared_page_goes_with_the_last_address_that_shows_it() {
        let mut s = Holders::default();
        let (a, b) = ([1, 7], [1, 8]);
        assert_eq!(s.join(a), None);
        s.first(a, (0, 0));
        s.first(b, (0, PAGE));
        assert_eq!((s.join(a), s.join(a), s.join(b)), (Some((0, 0)), Some((0, 0)), Some((0, PAGE))));
        assert_eq!([(); 3].map(|()| s.leave((0, 0))), [false, false, true]);
        assert_eq!(s.join(a), None, "its memory may be another's now");
        assert!(s.leave((3, 0)), "what nobody shares goes at once");
        assert!(!s.leave((0, PAGE)) && s.leave((0, PAGE)) && s.held.is_empty() && s.at.is_empty());
    }

    #[test]
    fn pieces_in_a_row_are_one() {
        let piece = |block, offset| VramRange { block, mem: vk::DeviceMemory::null(), buf: vk::Buffer::null(), offset, len: PAGE };
        let mut out = Vec::new();
        [(0, 0), (0, PAGE), (1, 2 * PAGE), (1, 0), (1, PAGE)].into_iter().for_each(|(b, o)| join(&mut out, piece(b, o)));
        let seen: Vec<_> = out.iter().map(|v| (v.block, v.offset, v.len)).collect();
        assert_eq!(seen, [(0, 0, 2 * PAGE), (1, 2 * PAGE, PAGE), (1, 0, 2 * PAGE)]);
    }

    /// Addresses of one title page have one card page; it is free again when the last of them is done.
    #[test]
    fn addresses_of_one_page_share_its_memory() {
        let Some(dev) = Device::shared() else { return };
        let v = Vram::new(&dev);
        let (a, new) = v.take_for(&[Some([1, 1]), Some([1, 2]), None]).unwrap();
        assert_eq!((v.bytes().1, new.iter().map(|r| r.len).sum::<u64>()), (3 * PAGE, 3 * PAGE));
        let (b, new) = v.take_for(&[Some([1, 2]), Some([1, 3])]).unwrap();
        assert_eq!((v.bytes().1, new.iter().map(|r| r.len).sum::<u64>(), v.shared()), (4 * PAGE, PAGE, (4 * PAGE, 3 * PAGE)));
        a.into_iter().for_each(|r| v.give(r));
        assert_eq!(v.bytes().1, 2 * PAGE);
        b.into_iter().for_each(|r| v.give(r));
        assert_eq!((v.bytes().1, v.shared()), (0, (0, 0)));
    }

    #[test]
    fn ranges_are_split_and_joined() {
        let mut free = BTreeMap::from([(0, 100)]);
        assert_eq!(take_first(&mut free, 30), Some((0, 30)));
        assert_eq!(take_first(&mut free, 30), Some((30, 30)));
        assert_eq!(free, BTreeMap::from([(60, 40)]));
        give_back(&mut free, 0, 30);
        assert_eq!(free, BTreeMap::from([(0, 30), (60, 40)]));
        assert_eq!(take_first(&mut free, 50), Some((0, 30)));
        give_back(&mut free, 0, 30);
        give_back(&mut free, 30, 30);
        assert_eq!(free, BTreeMap::from([(0, 100)]));
        assert_eq!((take_first(&mut free, 100), take_first(&mut free, 1)), (Some((0, 100)), None));
    }
}

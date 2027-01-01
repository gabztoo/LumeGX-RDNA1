//! Which buffer of the card's shows a title address: asked on every indexed draw, copy and descriptor write, changed
//! only where a reservation comes or goes. So a reader takes no lock: it reads a sorted table that is never changed,
//! and a change puts a new table in its place.

use super::Placement;
use arc_swap::ArcSwap;
use ash::vk;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// A reservation, as readers see it.
pub(super) struct Area {
    pub base: u64,
    pub len: u64,
    /// `None`: ReBAR memory.
    pub placement: Option<Placement>,
    /// The title's RAM in place: one bit per page that shows card memory instead ([`super::TitleMemory::show_card`]).
    pub moved: Box<[AtomicU64]>,
}

impl Area {
    pub fn new(base: u64, len: u64, placement: Option<Placement>) -> Arc<Area> {
        let pages = if placement == Some(Placement::Host) { len / super::PAGE } else { 0 };
        Arc::new(Area { base, len, placement, moved: words(pages) })
    }

    pub fn is_moved(&self, at: u64) -> bool {
        let page = (at - self.base) / super::PAGE;
        self.moved.get((page / 64) as usize).is_some_and(|w| w.load(Ordering::Acquire) >> (page % 64) & 1 != 0)
    }

    /// The pages `[from, to)` show card memory (`moved`), or do not any more.
    pub fn set_moved(&self, from: u64, to: u64, moved: bool) {
        if self.moved.is_empty() {
            return;
        }
        for (w, mask) in bit_words((from - self.base) / super::PAGE, (to - self.base) / super::PAGE) {
            if moved {
                self.moved[w].fetch_or(mask, Ordering::AcqRel);
            } else {
                self.moved[w].fetch_and(!mask, Ordering::AcqRel);
            }
        }
    }

    pub fn end(&self) -> u64 {
        self.base + self.len
    }
}

/// `[from, to)` of a reservation, shown by `buffer`, whose first byte is at title address `base`.
pub(super) struct Piece {
    pub from: u64,
    pub to: u64,
    pub buffer: vk::Buffer,
    pub base: u64,
    pub area: Arc<Area>,
    /// The buffer is never destroyed, so any command buffer may name it at any time.
    pub stays: bool,
}

#[derive(Default)]
pub(super) struct Map(Vec<Piece>, Option<Arc<[vk::Buffer]>>);

impl Map {
    fn new(pieces: Vec<Piece>) -> Map {
        let all = pieces.iter().all(|p| p.stays).then(|| {
            let mut all: Vec<_> = pieces.iter().map(|p| p.buffer).collect();
            all.sort_unstable();
            all.dedup();
            all.into()
        });
        Map(pieces, all)
    }

    /// Every buffer over title memory, each once. `None`: one of them may be destroyed while a list names it.
    pub fn buffers(&self) -> Option<Arc<[vk::Buffer]>> {
        self.1.clone()
    }

    pub fn at(&self, at: u64) -> Option<&Piece> {
        let k = self.0.partition_point(|p| p.from <= at);
        self.0[..k].last().filter(|p| at < p.to)
    }
}

/// The table in use. One that was replaced lives as long as somebody reads it.
#[derive(Default)]
pub(super) struct Shared {
    now: ArcSwap<Map>,
    changes: AtomicU64,
}

impl Shared {
    /// The tables replaced so far.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    pub fn read(&self) -> arc_swap::Guard<Arc<Map>> {
        self.now.load()
    }

    /// `pieces`, apart from each other, take the place of what was there. The caller holds the lock of what they were
    /// made from, so that a newer table is never replaced by an older one.
    pub fn publish(&self, mut pieces: Vec<Piece>) {
        pieces.sort_unstable_by_key(|p| p.from);
        self.now.store(Arc::new(Map::new(pieces)));
        // (After the table: one who reads the old number with the new table looks once more, and no harm is done.)
        self.changes.fetch_add(1, Ordering::AcqRel);
    }
}

/// `n` bits, none set.
pub(super) fn words(n: u64) -> Box<[AtomicU64]> {
    (0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect()
}

/// The words that hold the bits `[lo, hi)`, and which bits of each.
pub fn bit_words(lo: u64, hi: u64) -> impl Iterator<Item = (usize, u64)> {
    let mut at = lo;
    std::iter::from_fn(move || {
        (at < hi).then(|| {
            let (word, first) = (at / 64, at % 64);
            let n = (hi - at).min(64 - first);
            at += n;
            (word as usize, u64::MAX >> (64 - n) << first)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;

    /// All buffers, each once; none at all while one of them may be destroyed.
    #[test]
    fn the_buffers_of_all_pieces_are_known() {
        let one = |from, buffer| piece(from, from + 0x1000, buffer);
        assert_eq!(Map::new(vec![one(0x1000, 7), one(0x3000, 5), one(0x5000, 7)]).buffers().unwrap()[..], [5, 7].map(vk::Buffer::from_raw));
        let goes = Piece { stays: false, ..one(0x3000, 5) };
        assert!(Map::new(vec![one(0x1000, 7), goes]).buffers().is_none());
    }

    fn piece(from: u64, to: u64, buffer: u64) -> Piece {
        Piece { from, to, buffer: vk::Buffer::from_raw(buffer), base: from & !0xFFF, area: Area::new(from, to - from, Some(Placement::Host)), stays: true }
    }

    #[test]
    fn moved_pages_are_known_one_by_one() {
        use super::super::PAGE;
        let base = 0x40_0001_0000;
        let a = Area::new(base, 200 * PAGE, Some(Placement::Host));
        let seen = |a: &Area| (0..200).filter(|p| a.is_moved(base + p * PAGE + 5)).collect::<Vec<u64>>();
        a.set_moved(base + 62 * PAGE, base + 66 * PAGE, true);
        a.set_moved(base + 199 * PAGE, base + 200 * PAGE, true);
        assert_eq!(seen(&a), [62, 63, 64, 65, 199]);
        a.set_moved(base + 63 * PAGE, base + 65 * PAGE, false);
        assert_eq!(seen(&a), [62, 65, 199]);
        // Card memory anyway: nothing is moved there.
        let vram = Area::new(base, 200 * PAGE, Some(Placement::Vram));
        vram.set_moved(base, base + PAGE, true);
        assert!(seen(&vram).is_empty());
    }

    #[test]
    fn an_address_is_found_in_its_piece_only() {
        let s = Shared::default();
        assert!(s.read().at(0x5000).is_none());
        s.publish(vec![piece(0x9000, 0xA000, 3), piece(0x2000, 0x4000, 1), piece(0x4000, 0x5000, 2)]);
        let buffer = |at: u64| s.read().at(at).map(|p| p.buffer.as_raw());
        assert_eq!([0x1FFF, 0x2000, 0x3FFF, 0x4000, 0x4FFF, 0x5000, 0x8FFF, 0x9FFF, 0xA000].map(buffer), [None, Some(1), Some(1), Some(2), Some(2), None, None, Some(3), None]);
    }

    /// Readers see one table or the other, never a mix, and one read before a change stays good.
    #[test]
    fn readers_go_on_through_changes() {
        let s = Shared::default();
        s.publish(vec![piece(0x1000, 0x2000, 1), piece(0x2000, 0x3000, 1)]);
        let first = s.read();
        std::thread::scope(|t| {
            for _ in 0..3 {
                t.spawn(|| {
                    for _ in 0..20_000 {
                        let m = s.read();
                        assert_eq!(m.at(0x1800).unwrap().buffer, m.at(0x2800).unwrap().buffer);
                    }
                });
            }
            for k in 2..300 {
                s.publish(vec![piece(0x1000, 0x2000, k), piece(0x2000, 0x3000, k)]);
            }
        });
        assert_eq!(first.at(0x1800).unwrap().buffer.as_raw(), 1);
        assert_eq!((s.read().at(0x1800).unwrap().buffer.as_raw(), s.changes()), (299, 299));
    }

    #[test]
    fn old_maps_live_only_while_pinned() {
        let s = Shared::default();
        let first = piece(0x1000, 0x2000, 1);
        let old = Arc::downgrade(&first.area);
        s.publish(vec![first]);
        let reader = s.read();
        for k in 2..1002 {
            s.publish(vec![piece(0x1000, 0x2000, k)]);
        }
        assert!(old.upgrade().is_some());
        drop(reader);
        assert!(old.upgrade().is_none());
    }
}

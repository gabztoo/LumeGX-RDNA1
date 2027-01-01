//! A transient table bound in one flat pass (`LARP_TABLE_FLAT`, on; `0` turns it off): what `crate::tabledirect`
//! does for such a table with a published record, a duty list, a list-local group and a completion
//! step, with one row of bits for 64 entries at its root slot. Persistent tables are not bound so.
//!
//! At a fill's first bind each record is read once and its word found with one look; the entries
//! the list resolves for itself come after them; the words are written once into the buffer of
//! published lists. Then, and at every later bind, the entries the stage reads whose memory is not
//! ready in the list are worked, by slot ([`State::read_entry`]). That order (looks, own entries,
//! work by slot) is the published path's: a use noted by one entry may ask whether the same command
//! wrote the texture before (`CAST_USE`).
//!
//! **What must stand while the card may read:**
//! - *The words.* The list holds their page before anything names them ([`State::direct_hold`]) and
//!   lets go at its reset or release, after its last submission has finished. They are never written
//!   again. The page is the recording thread's, not the state's: an idle list keeps none.
//! - *The slots they name.* The state is live before the first look (`stage::Live`), and a slot
//!   looked at by a live list is given to no other view until that list ends. The count of moved
//!   slots is read before the looks; once it moved, the next bind makes the pass again and writes
//!   other words, and the ones before stay for the draws that name them.
//! - *The list's own slots.* They go back when the title's list has run or is reset, and every table
//!   of the state is forgotten there (`SlotTable::reuse_lists`).
//! - *The memory behind the views.* Held or noted by `readable`, as for any other table. A bit says
//!   that it was, and is emptied by the counts it stands under.
//!
//! A table is known by all of [`Key`] and by its fill: a new fill at the root slot, at the same
//! address too, forgets it ([`Flat::forget`]). The key is set last, so a pass that failed leaves none.

use super::direct::Bound;
use super::{Counts, HostList, Lasts, Reads, State, Who, entries_in, entry_kind, hold_fed};
use crate::descriptor::{View, stage};
use crate::pipeline::host::{Plan, TablePlan};
use crate::tabledirect::{self as td, Why};
use crate::tablefill::{self, Described};
use larp_native::context::Class;
use larp_native::row::Row;
use larp_shader::ResourceType;

/// 64 entries of a table, a bit each.
#[derive(Clone, Copy, Default)]
struct Row64 {
    /// Those a list may have work for, and of them those the layout names as unordered access and
    /// as constants.
    member: u64,
    uav: u64,
    cbv: u64,
    /// Work done for a read, and for unordered access (which a read's never stands for), by how
    /// long it stands ([`Lasts`]).
    read: [u64; 4],
    unordered: [u64; 4],
    /// Of the pass alone: those done as the look found them ready, which stands at their turn unless
    /// the work of one before them moved a count.
    looked: u64,
}

fn any(sets: &[u64; 4]) -> u64 {
    sets[0] | sets[1] | sets[2] | sets[3]
}

impl Row64 {
    fn add(&mut self, bit: u64, kind: ResourceType) {
        self.member |= bit;
        match kind {
            ResourceType::Uav => self.uav |= bit,
            ResourceType::Cbv => self.cbv |= bit,
            _ => {}
        }
    }

    fn kind(&self, bit: u64) -> ResourceType {
        if self.uav & bit != 0 {
            ResourceType::Uav
        } else if self.cbv & bit != 0 {
            ResourceType::Cbv
        } else {
            ResourceType::Srv
        }
    }

    /// The entries of `named` with work to do, `writes` those the stage writes.
    fn owed(&self, named: u64, writes: u64) -> u64 {
        let named = named & self.member;
        let unordered = named & self.uav & writes;
        (named & !unordered & !any(&self.read)) | (unordered & !any(&self.unordered))
    }

    /// The work of the entry at `bit` is done, for a use the stage writes by or not.
    /// (What was said of it before goes: it stands as this says alone.)
    fn done(&mut self, bit: u64, written: bool, lasts: Lasts) {
        let put = |sets: &mut [u64; 4]| {
            sets.iter_mut().for_each(|s| *s &= !bit);
            sets[lasts as usize] |= bit;
        };
        put(&mut self.read);
        if written && self.uav & bit != 0 {
            put(&mut self.unordered);
        }
    }

    /// What stood `lasts` is owed again.
    fn undo(&mut self, lasts: Lasts) {
        self.read[lasts as usize] = 0;
        self.unordered[lasts as usize] = 0;
    }
}

/// What a table's words and rows stand under. No list has it by default (a live serial is not 0).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Key {
    list: u64,
    live: u64,
    part: u64,
    heap: usize,
    table: u64,
    layout: u64,
    moved: u64,
}

/// A root slot's table as its list bound it.
#[derive(Default)]
pub(super) struct Flat {
    key: Key,
    /// Its words are written. Else the pass stopped before the list's own entries, as the stage
    /// takes one of `bytes` as a slot alone: another stage may bind it.
    whole: bool,
    offset: u32,
    /// The counts of buffers', textures' and objects' bits emptied that the rows stand under.
    counts: [u64; 3],
    words: Vec<u32>,
    /// Entries named by their bytes' place.
    bytes: Vec<u64>,
    rows: Vec<Row64>,
}

/// Rows and bytes' bits of a table being filled.
#[derive(Default)]
pub(super) struct Row64s {
    rows: Vec<Row64>,
    bytes: Vec<u64>,
}

impl Row64s {
    /// Those of `kept`, emptied, for a table of `len` slots.
    fn take(kept: &mut Row64s, len: usize) -> Row64s {
        let mut new = std::mem::take(kept);
        new.rows.clear();
        new.rows.resize(len.div_ceil(64), Row64::default());
        new.bytes.clear();
        new.bytes.resize(len.div_ceil(64), 0);
        new
    }
}

/// Words and rows of memory a root slot keeps from one list to the next (2 KB, 0.7 KB).
const KEEP: (usize, usize) = (512, 8);

impl Flat {
    /// The table is no longer known: the next bind makes its pass.
    pub(super) fn forget(&mut self) {
        self.key = Key::default();
    }

    /// [`Flat::forget`] at a list's end, large memory let go.
    pub(super) fn reuse(&mut self) {
        self.forget();
        if self.words.capacity() > KEEP.0 {
            self.words = Vec::new();
        }
        if self.rows.capacity() > KEEP.1 {
            (self.rows, self.bytes) = (Vec::new(), Vec::new());
        }
    }

    fn counts_now(&mut self, counts: [u64; 3]) {
        for (k, lasts) in [Lasts::Counts, Lasts::Textures, Lasts::Opening].into_iter().enumerate() {
            if counts[k] != self.counts[k] {
                self.rows.iter_mut().for_each(|r| {
                    r.looked = 0;
                    r.undo(lasts);
                });
            }
        }
        self.counts = counts;
    }
}

/// The table of a bind.
pub(super) struct Of<'a> {
    pub(super) list: &'a HostList,
    pub(super) host: &'a crate::descriptor::host::HostHeap,
    pub(super) heap: &'static crate::descriptor::Heap,
    pub(super) heap_key: usize,
    pub(super) table: u64,
    /// Its first descriptor in the heap.
    pub(super) first: u32,
    pub(super) layout: u64,
}

impl Of<'_> {
    fn handle(&self, k: u32) -> u64 {
        self.table + u64::from(k) * 32
    }
}

/// The entries of 64 at `w` that a stage reads.
fn named_at(reads: &Reads<'_>, w: usize) -> u64 {
    let named = reads.bits.get(w).copied().unwrap_or(0);
    reads.picks.iter().filter(|&&k| k as usize / 64 == w).fold(named, |n, &k| n | 1 << (k % 64))
}

/// Whether the stage takes one of the entries `bytes` as a slot alone.
fn alone(bytes: &[u64], (plan, table): (&Plan, &TablePlan), reads: &Reads<'_>) -> bool {
    (table.slot_alone || table.every_slot) && td::slot_alone(bytes, plan.slot_bits(table), table.every_slot, reads.bits, reads.picks)
}

impl State {
    /// The transient table `of`, at root parameter `slot` of graphics or compute, bound for a stage
    /// that reads `reads` of it: where. `Err` as [`State::direct_table`]'s.
    pub(super) fn flat_table(
        &mut self,
        of: &Of<'_>,
        (compute, slot): (bool, u8),
        plan: (&Plan, &TablePlan),
        reads: &Reads<'_>,
        now: Counts,
    ) -> Result<Bound, Why> {
        let at = (usize::from(compute), usize::from(slot));
        let mut flat = std::mem::take(&mut self.table_slots[at.0][at.1].direct.flat);
        let bound = self.flat_bind(&mut flat, of, plan, reads, now);
        self.table_slots[at.0][at.1].direct.flat = flat;
        bound
    }

    fn flat_bind(&mut self, flat: &mut Flat, of: &Of<'_>, plan: (&Plan, &TablePlan), reads: &Reads<'_>, now: Counts) -> Result<Bound, Why> {
        let key = Key {
            list: of.list.id(),
            live: self.live.serial(),
            part: self.part,
            heap: of.heap_key,
            table: of.table,
            layout: of.layout,
            moved: now.moved,
        };
        let writes = plan.0.write_bits(plan.1);
        let writes_at = |w: usize| writes.get(w).copied().unwrap_or(0);
        let reach = (reads.named.len() as u32).max(reads.picks.last().map_or(0, |&k| k + 1)) as usize;
        if flat.key == key {
            if reach > flat.words.len() {
                return Err(Why::Reach);
            }
            if alone(&flat.bytes, plan, reads) {
                return Err(Why::SlotAlone);
            }
        }
        if flat.key == key && flat.whole {
            // (The list's counts now, not `now`'s of the stage: a table of the stage before this one may
            // have written what this one read.)
            self.flat_counts(flat, of.list);
        } else {
            if flat.whole && flat.key == (Key { moved: flat.key.moved, ..key }) {
                td::add(td::C::Republished, 1);
            }
            flat.forget();
            flat.whole = false;
            let mut scratch = std::mem::take(&mut self.direct.flat_scratch);
            let filled = self.flat_fill(flat, &mut scratch, of, plan, reads, reach);
            self.direct.flat_scratch = scratch;
            match filled {
                Ok(()) => flat.whole = true,
                // (Known, not whole.)
                Err(Why::SlotAlone) => {}
                Err(why) => return Err(why),
            }
            flat.key = key;
            if !flat.whole {
                return Err(Why::SlotAlone);
            }
        }
        let stood = |list: &HostList| (list.refresh_key().1, list.texture_writes());
        let before = stood(of.list);
        for w in 0..flat.rows.len() {
            let row = &mut flat.rows[w];
            if row.member == 0 {
                continue;
            }
            let looked = std::mem::take(&mut row.looked);
            let mut todo = row.owed(named_at(reads, w), writes_at(w)) | looked;
            while todo != 0 {
                let (k, bit) = (w as u32 * 64 + todo.trailing_zeros(), todo & todo.wrapping_neg());
                todo &= todo - 1;
                if looked & bit != 0 && stood(of.list) == before {
                    continue;
                }
                td::add(td::C::Members, 1);
                let kind = flat.rows[w].kind(bit);
                match self.read_entry(of.list, Some(of.first + k), flat.words[k as usize], of.handle(k), kind, true, None) {
                    Some(lasts) => flat.rows[w].done(bit, writes_at(w) & bit != 0, lasts),
                    None => td::add(td::C::EveryBind, 1),
                }
            }
        }
        td::add(td::C::Direct, 1);
        Ok((flat.offset, flat.words.len()))
    }

    /// The words of the native recorder's table `i` of `row`, just filled, written and held, as [`State::flat_fill`] writes those
    /// of a table the title filled: with no record read again, and no look for a view whose word the row knows. Whether
    /// `flat` was these words already, and stands with the work done for it. Where they cannot be written the table is not
    /// known: the bind makes its pass.
    pub(super) fn own_words(&mut self, list: &HostList, flat: &mut Flat, row: &mut Row, i: usize, layout: u64) -> bool {
        let written = self.own_words_or(list, flat, row, i, layout);
        if written.is_none() {
            flat.forget();
        }
        written.unwrap_or(false)
    }

    fn own_words_or(&mut self, list: &HostList, flat: &mut Flat, row: &mut Row, i: usize, layout: u64) -> Option<bool> {
        if !(td::on() && td::flat() && crate::cardspace::settles()) || self.heaps[0] == 0 {
            return None;
        }
        let heap = crate::descriptor::heap(self.heaps[0] as super::This);
        let host = heap.host()?;
        if !stage::region_in(&host.heap) {
            return None;
        }
        // The state live, then the count of moved slots, then the looks: in the order of a bind.
        let live = self.live.begin();
        self.seen.begin(list, live);
        let (moved, frame) = (stage::moved(), stage::use_frame());
        let heap_key = std::ptr::from_ref(heap) as usize;
        // (By the frame too: a view no look finds for some frames is let go.)
        row.under([moved, frame, heap_key as u64]);
        let of = Of { list, host, heap, heap_key, table: row.address(i), first: 0, layout };
        let (mut words, mut own) = std::mem::take(&mut self.direct.flat_scratch);
        words.clear();
        own.clear();
        let len = row.entries(i).1.max(1);
        words.resize(len, host.title_null());
        let key = Key { list: list.id(), live, part: self.part, heap: heap_key, table: of.table, layout, moved };
        // (Bits for what is another table now: said by the words alone, before any is written.)
        let mut fresh = Row64s::take(&mut self.direct.own_rows, len);
        let mut fed = false;
        for n in 0..row.entries(i).0.len() {
            let entry = row.entries(i).0[n];
            let k = usize::from(entry.at);
            let (w, bit) = (k / 64, 1u64 << (k % 64));
            let (class, kind) = match entry.class {
                Class::View => (tablefill::SRV, ResourceType::Srv),
                Class::Unordered => (tablefill::UAV, ResourceType::Uav),
                Class::Constant => (tablefill::CBV, ResourceType::Cbv),
            };
            if let Some((word, work)) = row.word(entry) {
                words[k] = word;
                if work {
                    fresh.rows[w].add(bit, kind);
                }
                continue;
            }
            let record = *row.record(i, entry.at);
            let word = match crate::descriptor::staged_of(&record) {
                Some(r) => match stage::carried_bytes(&r) {
                    Some((at, bytes)) => self.flat_fed(&mut fed, &of, at, bytes, Who::TableSrv).map(|units| {
                        fresh.bytes[w] |= bit;
                        larp_shader::emit::BYTES_IN_HEAP | units
                    }),
                    None => stage::looked(&r, &self.live, frame).map(|q| {
                        if !q.settled {
                            fresh.rows[w].add(bit, kind);
                        }
                        // (A slot of a thread's set for the frame goes by its record, not by the count of moved ones.)
                        if !q.carried {
                            row.found(entry, q.index, !q.settled);
                        }
                        q.index
                    }),
                },
                None => match crate::descriptor::view_of(&record) {
                    None => continue,
                    Some(View::Constant(at, size)) if at != 0 && size != 0 => {
                        self.flat_fed(&mut fed, &of, at, size, Who::TableCbv).map(|units| larp_shader::emit::CONSTANTS_IN_HEAP | units)
                    }
                    Some(View::Constant(..)) => host.zeros(),
                    Some(_) => None,
                },
            };
            match word {
                Some(word) => words[k] = word,
                None => own.push((entry.at as u32 | class << tablefill::CLASS_SHIFT, record)),
            }
        }
        let stands = own.is_empty() && flat.whole && flat.key == key && flat.words == words;
        let mut written = Some(stands);
        if !stands {
            std::mem::swap(&mut flat.words, &mut words);
            std::mem::swap(&mut flat.rows, &mut fresh.rows);
            std::mem::swap(&mut flat.bytes, &mut fresh.bytes);
            flat.forget();
            flat.whole = false;
            if self.own_words_written(flat, &of, &own, len).is_some() {
                (flat.key, flat.whole) = (key, true);
            } else {
                written = None;
            }
        }
        self.direct.own_rows = fresh;
        self.direct.flat_scratch = (words, own);
        written
    }

    /// The entries `own` that the list has for itself, then all words of the recorder's table into the buffer of published
    /// lists.
    fn own_words_written(&mut self, flat: &mut Flat, of: &Of<'_>, own: &[(u32, [u64; 4])], len: usize) -> Option<()> {
        self.arena_view(of.heap_key, of.host)?;
        flat.counts = [self.seen.buffers_emptied, self.seen.textures_emptied, self.seen.objects_emptied];
        for (e, record) in own {
            let (k, kind) = (e & tablefill::INDEX, entry_kind(*e));
            // (No stage reads it yet: its memory is made readable at the bind of one that does.)
            let entry = self.list_entry(of.list, Some(k), of.host, of.heap_key, true, of.handle(k), kind, false, None, Some(record))?;
            flat.words[k as usize] = entry.word;
            let (row, bit) = (&mut flat.rows[k as usize / 64], 1u64 << (k % 64));
            row.add(bit, kind);
            if !entry.owed {
                row.done(bit, false, entry.lasts);
            }
        }
        self.flat_counts(flat, of.list);
        let (span, to) = td::thread_room(len)?;
        if !self.direct_hold(of.list, &span) {
            return None;
        }
        // SAFETY: room for these words in a page of this thread's, named by nothing yet.
        unsafe { std::ptr::copy_nonoverlapping(flat.words.as_ptr(), to, len) };
        flat.offset = span.offset;
        td::add(td::C::Flat, 1);
        Some(())
    }

    /// The table's rows under `list`'s counts as they are now.
    fn flat_counts(&mut self, flat: &mut Flat, list: &HostList) {
        self.seen.refreshes_now(list);
        self.seen.textures_now(list);
        flat.counts_now([self.seen.buffers_emptied, self.seen.textures_emptied, self.seen.objects_emptied]);
    }

    /// The pass at a fill's first bind: every entry's word, those of the list's own last, written
    /// and held. An entry the stage reads whose memory the list made ready before is done.
    fn flat_fill(
        &mut self,
        flat: &mut Flat,
        (entries, own): &mut (Vec<u32>, Vec<(u32, [u64; 4])>),
        of: &Of<'_>,
        plan: (&Plan, &TablePlan),
        reads: &Reads<'_>,
        reach: usize,
    ) -> Result<(), Why> {
        entries.clear();
        own.clear();
        let len = tablefill::entries(Described::Transient(of.layout), entries).ok_or(Why::NoLayout)?.max(1) as usize;
        if reach > len {
            return Err(Why::Reach);
        }
        let writes = plan.0.write_bits(plan.1);
        let frame = stage::use_frame();
        let in_heap = entries_in(of.heap, of.table);
        flat.words.clear();
        flat.words.resize(len, of.host.title_null());
        flat.rows.clear();
        flat.rows.resize(len.div_ceil(64), Row64::default());
        flat.bytes.clear();
        flat.bytes.resize(len.div_ceil(64), 0);
        let mut fed = false;
        for &e in entries.iter() {
            let k = e & tablefill::INDEX;
            if k >= in_heap || k as usize >= len {
                continue;
            }
            let (w, bit) = (k as usize / 64, 1u64 << (k % 64));
            // SAFETY: an entry of the table in the view heap, 32 bytes, which the title wrote at its
            // fill and does not write again before the list is submitted.
            let record = unsafe { (of.handle(k) as *const [u64; 4]).read_unaligned() };
            let word = match crate::descriptor::staged_of(&record) {
                Some(r) => match stage::carried_bytes(&r) {
                    Some((at, bytes)) => self.flat_fed(&mut fed, of, at, bytes, Who::TableSrv).map(|units| {
                        flat.bytes[w] |= bit;
                        larp_shader::emit::BYTES_IN_HEAP | units
                    }),
                    None => stage::looked(&r, &self.live, frame).map(|q| {
                        if !q.settled {
                            let kind = entry_kind(e);
                            flat.rows[w].add(bit, kind);
                            if reads.has(k)
                                && let Some(n) = stage::numbered(q.index)
                                && self.seen.named.test(n)
                                && let Some(lasts) = self.seen.ready(of.list, n, kind, q.texture)
                            {
                                flat.rows[w].looked |= bit;
                                flat.rows[w].done(bit, writes.get(w).is_some_and(|b| b & bit != 0), lasts);
                            }
                        }
                        q.index
                    }),
                },
                None => match crate::descriptor::view_of(&record) {
                    None => continue,
                    Some(View::Constant(at, size)) if at != 0 && size != 0 => {
                        self.flat_fed(&mut fed, of, at, size, Who::TableCbv).map(|units| larp_shader::emit::CONSTANTS_IN_HEAP | units)
                    }
                    // (No address or no bytes: zeros, for every list the same slot.)
                    Some(View::Constant(..)) if crate::cardspace::settles() => of.host.zeros(),
                    Some(_) => None,
                },
            };
            match word {
                Some(word) => flat.words[k as usize] = word,
                None => own.push((e, record)),
            }
        }
        if alone(&flat.bytes, plan, reads) {
            return Err(Why::SlotAlone);
        }
        flat.counts = [self.seen.buffers_emptied, self.seen.textures_emptied, self.seen.objects_emptied];
        for (e, record) in own.iter() {
            let (k, kind) = (e & tablefill::INDEX, entry_kind(*e));
            let entry = self
                .list_entry(of.list, Some(of.first + k), of.host, of.heap_key, true, of.handle(k), kind, reads.has(k), None, Some(record))
                .ok_or(Why::Single)?;
            flat.words[k as usize] = entry.word;
            let (row, bit) = (&mut flat.rows[k as usize / 64], 1u64 << (k % 64));
            row.add(bit, kind);
            if !entry.owed {
                // (For a read alone: a use that writes is declared by the work below.)
                row.done(bit, false, entry.lasts);
            }
        }
        // (What was done before one of the list's own entries moved a count is asked again.)
        self.flat_counts(flat, of.list);
        let (span, to) = td::thread_room(len).ok_or(Why::Room)?;
        if !self.direct_hold(of.list, &span) {
            return Err(Why::Room);
        }
        // SAFETY: room for these words in a page of this thread's, named by nothing yet.
        unsafe { std::ptr::copy_nonoverlapping(flat.words.as_ptr(), to, len) };
        flat.offset = span.offset;
        td::add(td::C::Flat, 1);
        td::add(td::C::AtPublication, own.len() as u64);
        if kinds::on() {
            kinds::count(of, entries, len, reads);
        }
        Ok(())
    }

    /// The place in the heap view of `len` bytes of the fed heap at `at`, its copy held by the list
    /// (`fed`: it is already, by an entry before). None if they do not lie there.
    fn flat_fed(&mut self, fed: &mut bool, of: &Of<'_>, at: u64, len: u32, who: Who) -> Option<u32> {
        let copy = crate::heapfeed::copy_holding(at, u64::from(len))?;
        let units = of.host.heap_view(at, len)?;
        if !*fed {
            hold_fed(&mut self.fed_held, of.list, copy, at, u64::from(len), who);
            *fed = crate::fedonce::on();
        }
        Some(units)
    }
}

pub(crate) mod kinds;
#[cfg(test)]
pub(super) mod source;
#[cfg(test)]
pub(super) mod row;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::{AccessGroup, GroupEntry, Groups, ListEpochs, Stands, Use};

    struct List([u64; 2]);

    impl ListEpochs for List {
        fn list_id(&self) -> u64 {
            1
        }
        fn refresh_epoch(&self) -> u64 {
            self.0[0]
        }
        fn texture_writes(&self) -> u64 {
            self.0[1]
        }
    }

    /// The rows owe what an access group of the same entries asks for, whatever is read, written, done
    /// and moved between.
    #[test]
    fn the_rows_owe_what_a_group_asks() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..200 {
            let (member, uav) = ([next() & next(), next() & next()], [next(), next()]);
            let entries: Vec<_> = (0..128u32)
                .map(|k| (k, member[k as usize / 64] >> (k % 64) & 1 != 0, uav[k as usize / 64] >> (k % 64) & 1 != 0))
                .map(|(slot, member, unordered)| GroupEntry { slot, unordered, member })
                .collect();
            let group = AccessGroup::of(&entries);
            let mut flat = Flat { rows: vec![Row64::default(); 2], ..Default::default() };
            for e in entries.iter().filter(|e| e.member) {
                let kind = if e.unordered { ResourceType::Uav } else { ResourceType::Srv };
                flat.rows[e.slot as usize / 64].add(1 << (e.slot % 64), kind);
            }
            let (mut groups, mut list, mut opened) = (Groups::default(), List([0; 2]), 0);
            for _ in 0..40 {
                match next() % 6 {
                    0 => list.0[0] += 1,
                    1 => list.0[1] += 1,
                    2 => opened += 1,
                    _ => {}
                }
                flat.counts_now([list.0[0], list.0[1], opened]);
                let reads = [next(), next()];
                let writes = [reads[0] & next(), reads[1] & next()];
                let mut asked = Vec::new();
                groups.ask(&list, 1, opened, &group, &reads, &writes, &[], &mut asked);
                asked.resize(2, 0);
                for w in 0..2 {
                    let mut todo = flat.rows[w].owed(reads[w], writes[w]);
                    assert_eq!(todo, asked[w]);
                    while todo != 0 {
                        let (n, bit) = (todo.trailing_zeros(), todo & todo.wrapping_neg());
                        todo &= todo - 1;
                        let (lasts, stands) = match next() % 5 {
                            0 => (Lasts::Counts, Stands::Buffers),
                            1 => (Lasts::Textures, Stands::Textures),
                            2 => (Lasts::Opening, Stands::Opening),
                            3 => (Lasts::List, Stands::List),
                            // (Left to every bind.)
                            _ => continue,
                        };
                        let (k, written) = (w as u32 * 64 + n, writes[w] & bit != 0);
                        flat.rows[w].done(bit, written, lasts);
                        groups.mark(&group, k, if written && group.unordered(k) { Use::Unordered } else { Use::Read }, stands);
                    }
                }
            }
        }
    }
}

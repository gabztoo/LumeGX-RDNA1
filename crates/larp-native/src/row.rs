//! What is set for the next draw, in one plain row: the title's tables as copies of its views' own records.
//!
//! A table of the title's is four runs of words that name slots of its context; here each word's slot is followed to the
//! object there and that object's record copied into the row, with no table of the title's filled and none read back. The
//! copy is what a table of the title's is: the record as it was when the slot was served. The object may be another's by
//! a later draw that goes on with the same table.
//!
//! **A slot's word.** What the programs read is not the record but the number of a descriptor. It is kept by the slot
//! ([`Known`]), found once: while the slot's record is the same and no descriptor moved, the next table that names the slot
//! has its word with the record's compare alone. Whoever finds words ([`Row::found`]) says when none of them holds any
//! more ([`Row::under`]).

use crate::context::{self, Class, Context, Line, Null, at, programs};
use crate::title::Title;

/// Tables a program takes, and the most entries one has.
pub const TABLES: usize = 4;
pub const ENTRIES: usize = 1024;

/// A table for the next draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Table {
    #[default]
    None,
    /// The row's own, as `layout` lays it out.
    Own { layout: u64 },
    /// One the pass brought, finished, by its address.
    Brought(u64),
}

type Records = [[u64; 4]; ENTRIES];

/// What is known of a slot of the context: the record last seen in it, and the word found for that.
#[derive(Clone, Copy, Default)]
struct Known {
    record: [u64; 4],
    word: u32,
    /// Whether a list has work to do before it reads by the word.
    work: bool,
    /// The turn it was found in; 0: not found.
    turn: u32,
}

/// An entry of a table of the row's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub at: u16,
    pub class: Class,
    /// Its word is kept at this place of [`Row::known`]; [`NOWHERE`]: it is not kept.
    place: u16,
}

impl Entry {
    /// The place of its slot among the context's, where one is kept: below the number of view and unordered slots.
    pub fn place(self) -> Option<usize> {
        (self.place != NOWHERE).then_some(self.place.into())
    }
}

const NOWHERE: u16 = u16::MAX;
/// Views and unordered views have a place each. Constants have none: another block is another record at each draw.
const PLACES: usize = context::VIEW_SLOTS + context::UNORDERED_SLOTS;

/// What the words of a row were found under: descriptors moved, the frame, the heap.
pub type Under = [u64; 3];

/// A recorder's row.
pub struct Row {
    records: Box<[Records; TABLES]>,
    /// By the program's number of the table: its root slot, and the table.
    pub tables: [(u8, Table); TABLES],
    /// By root slot, the program's number of the table that was bound there last; [`programs::NONE`]: something else was.
    owners: [u8; SLOTS],
    /// The entries of the row's own tables, and how many slots each table has.
    entries: [(Vec<Entry>, usize); TABLES],
    /// Where the host put the row's own tables as they are now; 0: nowhere yet.
    placed: [u64; TABLES],
    known: Box<[Known]>,
    under: Under,
    turn: u32,
}

/// Root slots a program has at most (D3D12's limit of a root signature's dwords).
const SLOTS: usize = 64;

impl Default for Row {
    fn default() -> Row {
        Row {
            // SAFETY: records of zeros are records, of no view.
            records: unsafe { Box::new_zeroed().assume_init() },
            tables: [(programs::NONE, Table::None); TABLES],
            owners: [programs::NONE; SLOTS],
            entries: Default::default(),
            placed: [0; TABLES],
            known: vec![Known::default(); PLACES].into(),
            under: [0; 3],
            turn: 1,
        }
    }
}

impl Row {
    /// From where to where the row's own tables lie.
    pub fn own(&self) -> (u64, u64) {
        let start = self.records.as_ptr() as u64;
        (start, start + size_of::<[Records; TABLES]>() as u64)
    }

    /// The address of own table `i`.
    pub fn address(&self, i: usize) -> u64 {
        self.records[i].as_ptr() as u64
    }

    /// The entries of own table `i`, and how many slots it has.
    pub fn entries(&self, i: usize) -> (&[Entry], usize) {
        (&self.entries[i].0, self.entries[i].1)
    }

    /// The record of entry `at` of own table `i`.
    pub fn record(&self, i: usize, at: u16) -> &[u64; 4] {
        &self.records[i][usize::from(at)]
    }

    /// Where the host put own table `i`, if it did since the table was filled.
    pub fn placed(&self, i: usize) -> Option<u64> {
        Some(self.placed[i]).filter(|&at| at != 0)
    }

    /// The host put own table `i`, as it is now, at `at`: the list's until its end.
    pub fn place(&mut self, i: usize, at: u64) {
        self.placed[i] = at;
    }

    /// Words are asked for and found under `under` from here on: those found under anything else hold no more.
    pub fn under(&mut self, under: Under) {
        if self.under != under {
            self.under = under;
            self.turn = self.turn.wrapping_add(1);
            if self.turn == 0 {
                self.known.fill(Known::default());
                self.turn = 1;
            }
        }
    }

    /// The word of `entry`, just filled, and whether a list has work for it, if it is known.
    #[inline]
    pub fn word(&self, entry: Entry) -> Option<(u32, bool)> {
        let k = self.known.get(usize::from(entry.place))?;
        (k.turn == self.turn).then_some((k.word, k.work))
    }

    /// The word of `entry`, just filled, was found.
    pub fn found(&mut self, entry: Entry, word: u32, work: bool) {
        if let Some(k) = self.known.get_mut(usize::from(entry.place)) {
            (k.word, k.work, k.turn) = (word, work, self.turn);
        }
    }

    /// No list has any of the row's tables.
    pub(crate) fn forget(&mut self) {
        (self.tables, self.owners) = ([(programs::NONE, Table::None); TABLES], [programs::NONE; SLOTS]);
    }

    /// Whether root slot `slot` still has the program's table `i`: another program may have put a table or a view of its own
    /// there since.
    pub(crate) fn has(&self, slot: u8, i: usize) -> bool {
        self.owners.get(usize::from(slot)).is_some_and(|&o| usize::from(o) == i)
    }

    /// The root slots of `slots`, a bit each, have something that is no table.
    pub(crate) fn taken(&mut self, mut slots: u64) {
        while slots != 0 {
            self.owners[slots.trailing_zeros() as usize] = programs::NONE;
            slots &= slots - 1;
        }
    }

    fn bound(&mut self, slot: u8, i: usize) {
        if let Some(owner) = self.owners.get_mut(usize::from(slot)) {
            *owner = i as u8;
        }
    }

    /// Own table `i` is filled anew, with `slots` slots.
    pub fn begin(&mut self, i: usize, slots: usize) {
        self.entries[i].0.clear();
        self.placed[i] = 0;
        self.entries[i].1 = slots;
    }

    /// Entry `at` of own table `i` names what the context's slot `slot` holds: `record`.
    #[inline]
    pub fn put(&mut self, i: usize, class: Class, slot: u16, at: u16, record: [u64; 4]) {
        self.records[i][usize::from(at)] = record;
        let place = match class {
            Class::View if usize::from(slot) < context::VIEW_SLOTS => slot,
            Class::Unordered if usize::from(slot) < context::UNORDERED_SLOTS => context::VIEW_SLOTS as u16 + slot,
            _ => NOWHERE,
        };
        if let Some(k) = self.known.get_mut(usize::from(place))
            && k.record != record
        {
            (k.record, k.turn) = (record, 0);
        }
        let (entries, slots) = &mut self.entries[i];
        if usize::from(at) < *slots {
            entries.push(Entry { at, class, place });
        }
    }

    /// The table a draw binds at the program's number `i`; none if it has no entries. (What it had stays then, as the
    /// title leaves such a slot alone.)
    pub(crate) fn fill(&mut self, title: &Title, c: Context, i: usize, (slot, layout): (u8, u64)) -> bool {
        let brought: u64 = c.get(at::TABLES + 8 * i);
        if brought != 0 {
            self.tables[i] = (slot, Table::Brought(brought));
            self.bound(slot, i);
            return true;
        }
        // SAFETY: the layout the programs' record names, the title's data.
        let size = unsafe { ((layout + 8) as *const u16).read_unaligned() };
        if size == 0 {
            return false;
        }
        self.begin(i, size.into());
        // SAFETY: as above.
        unsafe {
            context::each_line(layout, |class, line| {
                if usize::from(line.entry) < ENTRIES {
                    self.put(i, class, line.slot, line.entry, record(title, c, class, line));
                }
            });
        }
        self.tables[i] = (slot, Table::Own { layout });
        self.bound(slot, i);
        true
    }
}

/// The record a line of a layout names: of the object in its slot, whose bytes are sent first where the title still has
/// to; the title's null record of the line's kind where there is none.
///
/// # Safety
/// The context's slots hold objects of the title's, or bytes where a count says so.
#[inline(always)]
unsafe fn record(title: &Title, c: Context, class: Class, line: Line) -> [u64; 4] {
    let slot = usize::from(line.slot);
    let (slots, owed, at) = match class {
        Class::View => (context::VIEWS, context::VIEWS_OWED, context::VIEW_RECORD),
        Class::Unordered => (context::UNORDERED, usize::MAX, context::VIEW_RECORD),
        Class::Constant => (context::CONSTANTS, context::CONSTANTS_OWED, context::CONSTANT_RECORD),
    };
    let place = slots + 8 * slot;
    let mut object: u64 = c.get(place);
    if owed != usize::MAX {
        let owed = owed + 2 * slot;
        let bytes: u16 = c.get(owed);
        if bytes != 0 {
            c.set(owed, 0u16);
            let send = if class == Class::View { title.send_view } else { title.send_constants };
            object = send(c.address(), slot as u64, object, bytes.into());
            c.set(place, object);
        }
    }
    let record = if object != 0 {
        // SAFETY: an object of the title's.
        unsafe { ((object as usize + at) as *const u64).read() }
    } else {
        let n = match line.null {
            Null::Kind(n) => usize::from(n),
            Null::Marked => 4,
        };
        match class {
            Class::View => title.null(title.null_views, n),
            Class::Unordered => title.null(title.null_unordered, n),
            Class::Constant => title.null(title.null_constants, 0),
        }
    };
    // SAFETY: a record of the title's, 32 bytes.
    unsafe { (record as *const [u64; 4]).read_unaligned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_known_while_its_record_is_the_same_and_nothing_moved() {
        let mut row = Row::default();
        let entry = Entry { at: 0, class: Class::View, place: 7 };
        row.under([1, 1, 1]);
        assert_eq!(row.word(entry), None);
        row.found(entry, 40, true);
        assert_eq!(row.word(entry), Some((40, true)));
        row.under([1, 1, 1]);
        assert_eq!(row.word(entry), Some((40, true)));
        // Moved, another frame, another heap; and back: gone each time.
        for under in [[2, 1, 1], [1, 2, 1], [1, 1, 2], [1, 1, 1]] {
            row.under(under);
            assert_eq!(row.word(entry), None);
            row.found(entry, 41, false);
        }
        // Constants are kept nowhere.
        let block = Entry { at: 0, class: Class::Constant, place: NOWHERE };
        row.found(block, 9, false);
        assert_eq!(row.word(block), None);
        // The turns begin anew: nothing of the first ones is taken for theirs.
        row.turn = u32::MAX;
        row.under([5, 5, 5]);
        assert_eq!((row.turn, row.word(entry)), (1, None));
    }

    #[test]
    fn a_table_filled_anew_has_no_place() {
        let mut row = Row::default();
        row.begin(1, 4);
        row.place(1, 0x4000);
        assert_eq!((row.placed(0), row.placed(1)), (None, Some(0x4000)));
        row.begin(0, 4);
        assert_eq!(row.placed(1), Some(0x4000));
        row.begin(1, 4);
        assert_eq!(row.placed(1), None);
    }

    #[test]
    fn a_slot_keeps_its_word_from_one_table_to_the_next_until_it_holds_another_record() {
        let mut row = Row::default();
        row.under([1, 1, 1]);
        let fill = |row: &mut Row, i: usize, at: u16, record: u64| {
            row.begin(i, 4);
            row.put(i, Class::View, 9, at, [record; 4]);
            row.put(i, Class::Unordered, 9, at + 1, [record + 1; 4]);
            // (Past the table's end: no entry of it.)
            row.put(i, Class::View, 10, 5, [3; 4]);
            row.entries(i).0.to_vec()
        };
        let of = fill(&mut row, 0, 0, 70);
        assert_eq!((of.len(), row.entries(0).1), (2, 4));
        assert_eq!(row.record(0, 1), &[71; 4]);
        row.found(of[0], 500, false);
        row.found(of[1], 501, true);
        // Another table, another entry: the same slots.
        let of = fill(&mut row, 1, 2, 70);
        assert_eq!((of[0].at, row.word(of[0]), row.word(of[1])), (2, Some((500, false)), Some((501, true))));
        // Another record in them, and the first again: looked for anew.
        let of = fill(&mut row, 1, 2, 80);
        assert_eq!((row.word(of[0]), row.word(of[1])), (None, None));
        let of = fill(&mut row, 0, 0, 70);
        assert_eq!((row.word(of[0]), row.word(of[1])), (None, None));
    }
}

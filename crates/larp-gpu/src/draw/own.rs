//! Tables of the native recorder (`larp_native::row`): copies of the views' records in memory of its own, bound at the
//! title's root slots in place of a table in the view heap. They are described by their layout, as a table the title has
//! just filled is, and read by the same passes ([`super::flat`]). Only their place in the heap is missing.
//!
//! What the programs read of them is written here, as the table is filled ([`State::set_own_words`]): the bind finds the words
//! done, reads no record and looks for no view. A table whose words are those it had before is left as the list has it.

use larp_native::row::Row;

use super::{HostList, HostPipeline, Root, SlotTable, State, This, set};
use crate::pipeline::host::UserWord;
use crate::tablefill::Described;

/// The recorder's tables of a list, for its draws or its dispatches.
#[derive(Clone, Copy, Default)]
pub(super) struct Own {
    /// Where they lie; empty: none.
    from: u64,
    to: u64,
    /// The root slots whose tables the bound pipeline reads by their place in the heap; none: not looked at yet.
    in_heap: Option<u32>,
}

impl Own {
    pub(super) fn start(&self) -> u64 {
        self.from
    }

    pub(super) fn holds(&self, table: u64) -> bool {
        (self.from..self.to).contains(&table)
    }

    /// Another pipeline was set.
    pub(super) fn another_pipeline(&mut self) {
        self.in_heap = None;
    }
}

/// The root slots of tables `p` reads by their place, a bit each: a stage without lists has nothing else to find a table
/// by.
fn by_place(p: &HostPipeline) -> u32 {
    let stages = p.stages.iter().chain(p.records.iter().flat_map(|r| &r.cs.stages));
    stages.filter(|s| !s.plan.lists).flat_map(|s| &s.plan.user).fold(0, |slots, w| match *w {
        UserWord::Table { slot, .. } if slot < 32 => slots | 1 << slot,
        _ => slots,
    })
}

impl State {
    /// The recorder's table `i`, laid out by `layout`, at root parameter `slot` of the draws or the dispatches, with its words. Where they cannot be
    /// written now the table is set alone, and the first bind makes them.
    pub(crate) fn set_own_words(&mut self, list: &HostList, compute: bool, slot: u32, row: &mut Row, i: usize, layout: u64) {
        let table = row.address(i);
        let kind = usize::from(compute);
        (self.own[kind].from, self.own[kind].to) = row.own();
        let has = matches!(self.roots_ref(compute).get(slot as usize), Some(Root::Table(t)) if *t == table)
            && self.table_slots[kind].get(slot as usize).is_some_and(|at| at.table == table && at.described == Described::Transient(layout));
        if !has {
            self.set_own_table(compute, slot, table, layout, row.own());
        }
        let mut flat = std::mem::take(&mut self.table_slots[kind][slot as usize].direct.flat);
        let stands = self.own_words(list, &mut flat, row, i, layout);
        if has && !stands {
            // (As at any other fill: nothing known of it before holds.)
            self.set_own_table(compute, slot, table, layout, row.own());
        }
        self.table_slots[kind][slot as usize].direct.flat = flat;
    }

    /// The recorder's table at `table`, laid out by `layout`, at root parameter `slot`. All of its tables of that kind lie in
    /// `own`. It was filled just now: nothing known of what was there before holds.
    pub(crate) fn set_own_table(&mut self, compute: bool, slot: u32, table: u64, layout: u64, own: (u64, u64)) {
        let kind = usize::from(compute);
        (self.own[kind].from, self.own[kind].to) = own;
        let slots = &mut self.table_slots[kind];
        if slots.len() <= slot as usize {
            slots.resize_with(slot as usize + 1, SlotTable::default);
        }
        let at = &mut slots[slot as usize];
        at.built.prior = at.built.made;
        (at.table, at.described, at.built.made) = (table, Described::Transient(layout), false);
        at.direct.refilled();
        set(self.roots(compute), slot, Root::Table(table));
    }

    /// Whether the bound pipeline would read one of the recorder's tables by its place in the heap.
    pub(crate) fn own_table_in_heap(&mut self, compute: bool) -> bool {
        let kind = usize::from(compute);
        let slots = match self.own[kind].in_heap {
            Some(slots) => slots,
            None => {
                let Some(p) = crate::pipeline::host_pipeline(self.pipeline as This) else { return false };
                *self.own[kind].in_heap.insert(by_place(p))
            }
        };
        slots != 0 && self.roots_ref(compute).iter().enumerate().any(|(slot, r)| slot < 32 && slots >> slot & 1 != 0 && matches!(r, Root::Table(t) if self.own[kind].holds(*t)))
    }

    /// The recorder is done with the list: none of its tables is named any more. (The title binds all of its own again.)
    pub(crate) fn own_tables_gone(&mut self) {
        for (kind, own) in std::mem::take(&mut self.own).into_iter().enumerate() {
            for root in self.roots(kind == 1) {
                if matches!(root, Root::Table(t) if own.holds(*t)) {
                    *root = Root::None;
                }
            }
            for at in self.table_slots[kind].iter_mut().filter(|at| own.holds(at.table)) {
                (at.table, at.described, at.built.made, at.built.prior) = (0, Described::None, false, false);
                at.direct.refilled();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_of_the_recorders_is_named_after_it_left() {
        let mut s = State::default();
        let row = [0u64; 64];
        let (from, title) = (row.as_ptr() as u64, 0x5000u64);
        set(&mut s.graphics, 0, Root::Table(title));
        s.set_own_table(false, 2, from + 256, 0x9000, (from, from + 512));
        assert!(matches!(s.graphics[2], Root::Table(t) if t == from + 256));
        assert_eq!(s.table_slots[0][2].described, Described::Transient(0x9000));
        s.own_tables_gone();
        assert!(matches!(s.graphics[2], Root::None) && matches!(s.graphics[0], Root::Table(t) if t == title));
        assert_eq!((s.table_slots[0][2].table, s.table_slots[0][2].described), (0, Described::None));
        assert!(!s.own[0].holds(from));
    }
}

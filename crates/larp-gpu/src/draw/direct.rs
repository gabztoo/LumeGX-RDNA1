//! A stage's bind of a table through its published list (`crate::tabledirect`,
//! `LARP_TABLE_DIRECT`): the offset of the list's words in the buffer of published lists, and
//! the list's work owed for the entries the stage reads, as a standing built list's
//! ([`State::stand`]'s owed entries, through [`State::read_entry`]). No list is built, no
//! entry walked and no word copied for a bind of a list that stands.

use std::sync::Arc;

use super::{Counts, HostList, Lasts, Reads, State, Who, entries_in, entry_kind, hold_fed};
use crate::tabledirect::{self as td, Duties, Pub, Why};
use crate::tablefill::{self, Described};

/// The chunk `State::list_views` keeps the raw view of the buffer of published lists under
/// (no buffer of a list's scratch memory is at 1).
pub(super) const ARENA: usize = 1;

/// A draw state's part: its page of the buffer, the pages the host list holds for it, the
/// persistent tables' published lists it bound with its work for each.
#[derive(Default)]
pub(super) struct OnState {
    writer: td::OwnWriter,
    held: (u64, Vec<u32>),
    persistent: crate::host::FastMap<u32, (Arc<Pub>, Duties)>,
    scratch: td::Scratch,
    /// `super::flat`'s: a table's entries, and those the list resolves for itself with their records.
    pub(super) flat_scratch: (Vec<u32>, Vec<(u32, [u64; 4])>),
}

impl OnState {
    /// What dropping it did, its page kept for the next recording.
    pub(super) fn clear(&mut self) {
        self.held = (0, Vec::new());
        self.persistent.clear();
    }
}

/// A root slot's part: the published list of its table's fill, and the list's work for it.
#[derive(Default)]
pub(super) struct OnSlot {
    published: Option<Arc<Pub>>,
    duties: Duties,
    /// With `LARP_TABLE_FLAT` in place of both.
    pub(super) flat: super::flat::Flat,
}

impl OnSlot {
    /// The root slot has another table, or its table was filled anew.
    pub(super) fn refilled(&mut self) {
        self.published = None;
        self.flat.forget();
    }

    /// The list ended.
    pub(super) fn reuse(&mut self) {
        (self.published, self.duties) = Default::default();
        self.flat.reuse();
    }
}

/// Where a bind reads a table, if through its published list: offset in words, length.
pub(super) type Bound = (u32, usize);

/// How long work done stands, as `crate::tabledirect`'s read codes give it (a texture read
/// kept apart, `LARP_ACCESS_CLASSES`; owed again at either count where groups are off).
fn lasting(lasts: Lasts) -> u8 {
    match lasts {
        Lasts::Counts => td::UNTIL_COUNTS,
        Lasts::Textures => td::READ_TEXTURES,
        Lasts::Opening => td::UNTIL_OPENING,
        Lasts::List => td::FOR_THE_LIST,
    }
}

/// A direct bind's work for `crate::tabledirect::bind`: the state, its host list, the table.
struct Doing<'a> {
    state: &'a mut State,
    list: &'a HostList,
    host: &'a crate::descriptor::host::HostHeap,
    heap_key: usize,
    table: u64,
    first: u32,
    in_heap: u32,
}

impl Doing<'_> {
    fn title(&self, k: u32) -> Option<u32> {
        (k < self.in_heap).then_some(self.first + k)
    }

    fn handle(&self, k: u32) -> u64 {
        self.table + u64::from(k) * 32
    }
}

impl td::Work for Doing<'_> {
    fn hold(&mut self, span: &crate::tablespans::Span) -> bool {
        self.state.direct_hold(self.list, span)
    }

    fn fed(&mut self, at: u64, len: u32, bytes: bool) {
        if let Some(copy) = crate::heapfeed::copy_holding(at, u64::from(len)) {
            let who = if bytes { Who::TableSrv } else { Who::TableCbv };
            hold_fed(&mut self.state.fed_held, self.list, copy, at, u64::from(len), who);
        }
    }

    fn verify(&mut self, entry: u32, word: u32, kept: Option<&[u64; 4]>) -> Option<bool> {
        use crate::descriptor::stage;
        let record = kept.copied().unwrap_or_else(|| crate::descriptor::whole_record(self.handle(entry & tablefill::INDEX)));
        let frame = stage::use_frame();
        let live = &self.state.live;
        crate::descriptor::staged_of(&record).and_then(|r| match stage::quick(&r) {
            Some(q) if q.carried => (q.index == word).then_some(true),
            _ => stage::published(&r, live, frame).filter(|s| s.index == word).map(|s| !s.settled),
        })
    }

    fn resolve(&mut self, entry: u32, read: bool, kept: Option<&[u64; 4]>) -> Option<(u32, bool, u8)> {
        let k = entry & tablefill::INDEX;
        let (title, handle) = (self.title(k), self.handle(k));
        let known = title.map(|_| kept.copied().unwrap_or_else(|| crate::descriptor::whole_record(handle)));
        let e = self.state.list_entry(self.list, title, self.host, self.heap_key, true, handle, entry_kind(entry), read, None, known.as_ref())?;
        Some((e.word, e.owed, lasting(e.lasts)))
    }

    fn copy(&mut self, words: &[u32]) -> Option<u32> {
        let (offset, to) = self.state.direct_room(self.list, words.len())?;
        // SAFETY: room for these words, the state's own, named by nothing yet.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), to, words.len()) };
        Some(offset)
    }

    fn read(&mut self, entry: u32, word: u32, kept: Option<&[u64; 4]>) -> Option<u8> {
        let k = entry & tablefill::INDEX;
        let (title, handle) = (self.title(k), self.handle(k));
        self.state.read_entry(self.list, title, word, handle, entry_kind(entry), true, kept).map(lasting)
    }

    fn groups(&self) -> bool {
        crate::access::groups()
    }

    fn ask(&mut self, group: &crate::access::AccessGroup, reads: &[u64], writes: &[u64], picks: &[u32], todo: &mut Vec<u64>) -> u32 {
        let live = self.state.live.serial();
        self.state.seen.groups.ask(self.list, live, crate::bufobj::opened(), group, reads, writes, picks, todo)
    }

    fn mark(&mut self, group: &crate::access::AccessGroup, k: u32, used: crate::access::Use, stands: crate::access::Stands) {
        self.state.seen.groups.mark(group, k, used, stands);
    }

    fn local(&mut self, members: &[crate::access::LocalMember], scope: [u64; 2]) -> (crate::access::Local, bool) {
        self.state.seen.groups.local(members, scope)
    }

    fn ask_local(&mut self, group: crate::access::Local, reads: &[u64], writes: &[u64], picks: &[u32], todo: &mut Vec<u64>) -> Option<u32> {
        let live = self.state.live.serial();
        self.state.seen.groups.ask_local(self.list, live, crate::bufobj::opened(), group, reads, writes, picks, todo)
    }

    fn mark_local(&mut self, group: crate::access::Local, k: u32, used: crate::access::Use, stands: crate::access::Stands) {
        self.state.seen.groups.mark_local(group, k, used, stands);
    }

    fn seed(&mut self, group: &crate::access::AccessGroup, k: u32, stands: crate::access::Stands) {
        let live = self.state.live.serial();
        self.state.seen.groups.seed(self.list, live, crate::bufobj::opened(), group, k, stands);
    }

    fn seed_local(&mut self, group: crate::access::Local, k: u32, stands: crate::access::Stands) {
        let live = self.state.live.serial();
        self.state.seen.groups.seed_local(self.list, live, crate::bufobj::opened(), group, k, stands);
    }
}

/// The bind that publishes its transient table (`crate::tabledirect::Completion`): `reads` says
/// which exceptions are read now.
struct Publishing<'a, 'r> {
    doing: Doing<'a>,
    reads: &'r Reads<'r>,
}

impl td::Binding for Publishing<'_, '_> {
    fn live(&self) -> &crate::descriptor::stage::Live {
        &self.doing.state.live
    }

    fn resolve(&mut self, entry: u32) -> Option<(u32, bool, u8)> {
        td::Work::resolve(&mut self.doing, entry, self.reads.has(entry & tablefill::INDEX), None)
    }
}

/// `lists`' entry `i`, found once and used where it lies: its list if `current`, else one `made`
/// anew, with the work kept for the one before. None is left where none can be made.
fn kept<P, D: Default>(
    lists: &mut crate::host::FastMap<u32, (P, D)>,
    i: u32,
    current: impl FnOnce(&P) -> bool,
    made: impl FnOnce() -> Result<P, Why>,
) -> Result<&mut (P, D), Why> {
    use std::collections::hash_map::Entry;
    match lists.entry(i) {
        Entry::Occupied(mut e) => {
            if !current(&e.get().0) {
                match made() {
                    Ok(p) => e.get_mut().0 = p,
                    Err(why) => {
                        e.remove();
                        return Err(why);
                    }
                }
            }
            Ok(e.into_mut())
        }
        Entry::Vacant(e) => Ok(e.insert((made()?, D::default()))),
    }
}

impl State {
    /// The host list's hold of `span`'s page, once per host list.
    pub(super) fn direct_hold(&mut self, list: &HostList, span: &crate::tablespans::Span) -> bool {
        let id = list.id();
        let held = &mut self.direct.held;
        if held.0 != id {
            held.0 = id;
            held.1.clear();
        }
        if held.1.contains(&span.page()) {
            return true;
        }
        if !td::hold(span) {
            return false;
        }
        list.table_holds.add(span.page());
        if held.1.len() < 32 {
            held.1.push(span.page());
        }
        true
    }

    /// Room for `n` words in the buffer of published lists, held by `list`: their offset in
    /// words and where to write them, before any of them is named.
    pub(super) fn direct_room(&mut self, list: &HostList, n: usize) -> Option<(u32, *mut u32)> {
        let (span, to) = self.direct.writer.room(n)?;
        self.direct_hold(list, &span).then_some((span.offset, to))
    }

    /// The slot of the raw view of the buffer of published lists in `host`, kept with the
    /// state's views of chunks.
    pub(super) fn arena_view(&mut self, heap_key: usize, host: &crate::descriptor::host::HostHeap) -> Option<u32> {
        if let Some(&view) = self.list_views.get(&(heap_key, ARENA)) {
            return Some(view);
        }
        let view = td::view_in(host)?;
        self.list_views.insert((heap_key, ARENA), view);
        Some(view)
    }

    /// The table at `table` (descriptor `first` of `heap`), bound at root parameter `slot`
    /// of graphics or compute, read through its published list by a stage that reads `reads`
    /// of it: where. `Err` with why it is built as before; nothing the bind does is left
    /// half done for the next (the list's work done stands, as the builder's).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn direct_table(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap: &'static crate::descriptor::Heap,
        heap_key: usize,
        (table, first, described): (u64, u32, Described),
        (compute, slot): (bool, u8),
        (plan, table_plan): (&crate::pipeline::host::Plan, &crate::pipeline::host::TablePlan),
        reads: &Reads<'_>,
        now: Counts,
    ) -> Result<Bound, Why> {
        if !plan.half_dwords(table_plan).is_empty() {
            return Err(Why::Halves);
        }
        self.arena_view(heap_key, host).ok_or(Why::Room)?;
        if let Described::Persistent(i) = described {
            // Selected as current only under the table's mark whole: the count the list was
            // read under, and no copy into the table under way (`Pub::current`); else the
            // published one is asked for, which publishes coherently or sends this bind to
            // the builder (`tabledirect::persistent`), before any of the bind's work.
            // A copy that begins after this: the bind goes on with the selected list, whose
            // work reads the records it was made from (`Pub::records`), not the table's
            // bytes, so its words and its work agree; the next bind finds the mark moved.
            let mark = tablefill::mark(i);
            // (The lists are out of the state while one is bound: nothing of a bind asks for them.)
            let mut lists = std::mem::take(&mut self.direct.persistent);
            let of = kept(&mut lists, i, |p| p.current(mark, now.moved, table, heap_key), || td::persistent(i, table, heap, now.moved));
            let bound = of.and_then(|(p, duties)| {
                let bound = self.direct_bind(list, host, heap, heap_key, (table, first), p, duties, (plan, table_plan), reads, now);
                if bound.is_err() {
                    // (Begun anew at the next bind.)
                    duties.key = Default::default();
                }
                bound
            });
            self.direct.persistent = lists;
            return bound;
        }
        let (p, mut duties) = match described {
            Described::Transient(layout) if td::flat() => {
                let of = super::flat::Of { list, host, heap, heap_key, table, first, layout };
                return self.flat_table(&of, (compute, slot), (plan, table_plan), reads, now);
            }
            Described::Transient(layout) => {
                let at = &mut self.table_slots[usize::from(compute)][usize::from(slot)].direct;
                let duties = std::mem::take(&mut at.duties);
                match at.published.take() {
                    Some(p) if p.moved == now.moved && p.heap == heap_key && p.table == table && p.layout == layout => (p, duties),
                    // The fill's first bind, on the thread that records it (the list is live):
                    // its one pass. Or a staged slot may have moved since: published again.
                    // The records read are the fill's as the build at this bind would read them:
                    // the title writes nothing into a filled table, and a list's calls written
                    // down are recorded before its submission (`crate::thin`, the module notes:
                    // memory a call names is as the call found it until then). A reset settles
                    // the stream before it (`thin::written_reset`, `settle`) and then empties the
                    // note: a bind after it has no note of that fill and publishes nothing. A
                    // transient page the title
                    // recycled before the submission would be read as the build reads it: no
                    // worse than today, and nothing here can tell such bytes apart.
                    // Its exceptions are resolved there for this list, before the span is
                    // written (`tabledirect::Completion`), where this bind takes the list.
                    was => {
                        let reach = (reads.named.len() as u32).max(reads.picks.last().map_or(0, |&k| k + 1)) as usize;
                        let fits = |len: usize, bytes: &[u64]| {
                            reach <= len
                                && !((table_plan.slot_alone || table_plan.every_slot)
                                    && td::slot_alone(bytes, plan.slot_bits(table_plan), table_plan.every_slot, reads.bits, reads.picks))
                        };
                        let at = ((list.id(), self.live.serial(), self.part, heap_key), (now.buffers, now.textures, now.objects));
                        let in_heap = entries_in(heap, table);
                        let doing = Doing { state: self, list, host, heap_key, table, first, in_heap };
                        let mut binding = Publishing { doing, reads };
                        let completion = td::Completion { fits: &fits, list: &mut binding, at };
                        let again = td::publish(described, table, heap, 0, false, Some(completion))?;
                        if was.is_some() {
                            td::add(td::C::Republished, 1);
                        }
                        (again, Duties::default())
                    }
                }
            }
            Described::Persistent(_) | Described::None => return Err(Why::NoList),
        };
        let bound = self.direct_bind(list, host, heap, heap_key, (table, first), &p, &mut duties, (plan, table_plan), reads, now);
        if bound.is_err() {
            // (Begun anew at the next bind.)
            duties.key = Default::default();
        }
        let at = &mut self.table_slots[usize::from(compute)][usize::from(slot)].direct;
        (at.published, at.duties) = (Some(p), duties);
        bound
    }

    /// [`State::direct_table`] with its published list `p` and the list's work for it: the
    /// plan's checks, then `crate::tabledirect::bind`.
    #[allow(clippy::too_many_arguments)]
    fn direct_bind(
        &mut self,
        list: &HostList,
        host: &crate::descriptor::host::HostHeap,
        heap: &'static crate::descriptor::Heap,
        heap_key: usize,
        (table, first): (u64, u32),
        p: &Pub,
        duties: &mut Duties,
        (plan, table_plan): (&crate::pipeline::host::Plan, &crate::pipeline::host::TablePlan),
        reads: &Reads<'_>,
        now: Counts,
    ) -> Result<Bound, Why> {
        let len = p.span.len as usize;
        let reach = (reads.named.len() as u32).max(reads.picks.last().map_or(0, |&k| k + 1));
        if reach as usize > len {
            return Err(Why::Reach);
        }
        if table_plan.slot_alone || table_plan.every_slot {
            if td::slot_alone(&p.parts.bytes, plan.slot_bits(table_plan), table_plan.every_slot, reads.bits, reads.picks) {
                return Err(Why::SlotAlone);
            }
        }
        let key = (p.id, list.id(), self.live.serial(), self.part, heap_key);
        let counts = (now.buffers, now.textures, now.objects);
        let reading = td::Reading { bits: reads.bits, writes: plan.write_bits(table_plan), picks: reads.picks };
        let mut scratch = std::mem::take(&mut self.direct.scratch);
        let in_heap = entries_in(heap, table);
        let mut doing = Doing { state: self, list, host, heap_key, table, first, in_heap };
        let bound = td::bind(&mut doing, p, duties, key, counts, reading, &mut scratch);
        self.direct.scratch = scratch;
        Ok((bound?, len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Lists = crate::host::FastMap<u32, (u64, Vec<u32>)>;

    /// As it was: out of the map and into it again, each bind.
    fn moved(lists: &mut Lists, i: u32, current: impl FnOnce(&u64) -> bool, made: impl FnOnce() -> Result<u64, Why>) -> Result<(u64, Vec<u32>), Why> {
        match lists.remove(&i) {
            Some((p, d)) if current(&p) => Ok((p, d)),
            other => Ok((made()?, other.map(|o| o.1).unwrap_or_default())),
        }
    }

    /// Any order of binds, changed tables and lists that cannot be made leaves the same lists with the
    /// same work as when each was moved out and in.
    #[test]
    fn a_list_kept_in_place_is_the_one_moved_out_and_in() {
        let (mut old, mut new) = (Lists::default(), Lists::default());
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let (mut refused, mut stood) = (0, 0);
        for step in 0..20_000u32 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let (i, now, fails) = ((seed % 37) as u32, seed >> 8 & 3, seed >> 16 & 7 == 0);
            let made = || if fails { Err(Why::Written) } else { Ok(now) };
            let a = moved(&mut old, i, |p| *p == now, made).map(|(p, mut d)| {
                stood += u32::from(!d.is_empty());
                d.push(step);
                old.insert(i, (p, d.clone()));
                (p, d)
            });
            let b = kept(&mut new, i, |p| *p == now, made).map(|(p, d)| {
                d.push(step);
                (*p, d.clone())
            });
            refused += u32::from(a.is_err());
            assert_eq!((a.ok(), &old), (b.ok(), &new), "step {step}");
        }
        assert!(refused > 100 && stood > 1000);
    }

    /// The price of finding a list with its work, both ways, in turns.
    #[test]
    #[ignore = "a bench: prints times"]
    fn what_a_list_kept_in_place_saves() {
        type Real = crate::host::FastMap<u32, (Arc<u64>, Duties)>;
        const BINDS: u32 = 2_000_000;
        let mut lists: Real = (0..200).map(|i| (i * 7, (Arc::new(1), Duties::default()))).collect();
        for _ in 0..4 {
            let began = std::time::Instant::now();
            for n in 0..BINDS {
                let i = n % 200 * 7;
                let (p, mut d) = lists.remove(&i).unwrap();
                d.offset = std::hint::black_box(n);
                lists.insert(i, (p, d));
            }
            let moved = began.elapsed();
            let began = std::time::Instant::now();
            let mut state = std::hint::black_box(std::mem::take(&mut lists));
            for n in 0..BINDS {
                let mut out = std::mem::take(&mut state);
                let (_, d) = kept(&mut out, n % 200 * 7, |p| **p == 1, || Err(Why::Written)).ok().unwrap();
                d.offset = std::hint::black_box(n);
                state = std::hint::black_box(out);
            }
            let here = began.elapsed();
            lists = state;
            let each = |t: std::time::Duration| t.as_nanos() as f64 / f64::from(BINDS);
            println!("a persistent table's list, ns a bind: moved out and in {:.1}, in place {:.1}", each(moved), each(here));
        }
    }
}

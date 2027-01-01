//! A form of a draw's bind that is measured, not used (`super::super::callbench`): one fixed row a recorder, with a bit
//! for each thing set, bound through a flat plan of the pipeline. It is filled by the title's list calls, its tables read
//! from where the title wrote them; or straight from the title's context by its own marks, with no table written.
//!
//! What was not set and stands under unmoved counts is not looked at; an entry whose work stands for no later bind is
//! asked at each, as today. Resolving, readiness, holds and lasting tables are today's own code.

use super::*;
use crate::callparts::{Gave, Part, gave, part};
use crate::draw::{Arg, Asker, changed_span, set_constants};
use windows::Win32::Graphics::Direct3D12::D3D12_GPU_DESCRIPTOR_HANDLE;

/// Nothing is known of a root argument.
const ARG_NONE: u64 = u64::MAX;
use crate::object::This;

pub(in crate::draw) const TABLES: usize = 3;
pub(in crate::draw) const STAGES: usize = 2;
pub(in crate::draw) const VIEWS: usize = 4;
pub(in crate::draw) const WORDS: usize = 16;
pub(in crate::draw) const PARAMS: usize = 16;
/// A stage that reads no table.
pub(in crate::draw) const NO_PARAM: u8 = u8::MAX;
/// The root parameter of the title's constants.
pub(in crate::draw) const CONSTANTS: usize = 8;

/// What was set, a bit each: the tables from bit 0 on.
pub(in crate::draw) const SET_TABLES: u32 = (1 << TABLES) - 1;
pub(in crate::draw) const SET_VIEWS: u32 = 1 << 8;
pub(in crate::draw) const SET_WORDS: u32 = 1 << 9;
pub(in crate::draw) const SET_PIPELINE: u32 = 1 << 10;

/// Where a user dword comes from.
#[derive(Clone, Copy)]
pub(in crate::draw) enum Word {
    Table(u8),
    Constant(u8),
    /// The end of the view at this slot.
    End(u8),
}

#[derive(Clone, Copy)]
pub(in crate::draw) struct StagePlan {
    pub(in crate::draw) plan: *const Plan,
    /// Root slot, place in the plan's tables.
    pub(in crate::draw) tables: [(u8, u8); TABLES],
    pub(in crate::draw) tables_n: u8,
    pub(in crate::draw) lists_param: u8,
    pub(in crate::draw) words_param: u8,
    pub(in crate::draw) words_n: u8,
    pub(in crate::draw) words: [Word; WORDS],
    /// Root slot, parameter.
    pub(in crate::draw) views: [(u8, u8); VIEWS],
    pub(in crate::draw) views_n: u8,
}

/// A pipeline's plan.
pub(in crate::draw) struct RowPlan {
    pub(in crate::draw) stages: [StagePlan; STAGES],
    pub(in crate::draw) stages_n: usize,
}

/// The title's context, by its address.
#[derive(Clone, Copy)]
pub(in crate::draw) struct Context(pub(in crate::draw) u64);

impl Context {
    pub(in crate::draw) const VIEWS: u64 = 0x40;
    pub(in crate::draw) const UNORDERED: u64 = 0x39C0;
    pub(in crate::draw) const CONSTANTS: u64 = 0x5540;
    pub(in crate::draw) const VIEWS_OWED: u64 = 0x6200;
    pub(in crate::draw) const CONSTANTS_OWED: u64 = 0x70C0;
    /// The marks: raised by setters, and those a draw takes them into.
    const PENDING: u64 = 0x20;
    const DRAW_MARKS: u64 = 0x12520;
    const DISPATCH_MARKS: u64 = 0x12528;
    const CALL_BACK: u64 = 0x122C0;
    const SHADING_RATE: u64 = 0x12380;
    const USED: u64 = 0x121A4;
    const BARRIERS: u64 = 0x2D920;
    const TABLES_BOUND: u64 = 0x32180;
    /// Where a field's copy of what was sent lies behind it.
    const SENT: u64 = 0x80;
    pub(in crate::draw) const PIPELINE_AT: u64 = 0x12330;
    pub(in crate::draw) const VIEWPORT_AT: u64 = 0x12338;
    pub(in crate::draw) const SCISSOR_AT: u64 = 0x12350;
    pub(in crate::draw) const BYTES: usize = 0x32200;

    pub(in crate::draw) const PROGRAMS: u64 = 1 << 16;
    pub(in crate::draw) const VIEWPORT: u64 = 1 << 27;
    pub(in crate::draw) const SCISSOR: u64 = 1 << 28;
    pub(in crate::draw) const PIPELINE: u64 = 1 << 35;
    pub(in crate::draw) const ROOT_VIEWS: u64 = 1 << 36;
    pub(in crate::draw) const ROOT_CONSTANTS: u64 = 1 << 38;
    const OF_A_DRAW: u64 = 0x3FF_FFFD_FFFF;
    const OF_A_DISPATCH: u64 = 0x372_0002_F0FF;

    pub(in crate::draw) const fn table(slot: usize) -> u64 {
        0x1011 << slot
    }

    /// A field of the bench's context.
    fn at<T>(self, field: u64) -> *mut T {
        std::hint::black_box((self.0 + field) as *mut T)
    }

    /// A setter raised `marks`.
    #[inline(always)]
    pub(in crate::draw) fn mark(self, marks: u64) {
        // SAFETY: this thread's context, here and below.
        unsafe { *self.at::<u64>(Self::PENDING) |= marks };
    }

    /// A list was opened: no table is bound.
    pub(in crate::draw) fn opened(self) {
        // SAFETY: as above.
        unsafe { self.at::<[u64; 4]>(Self::TABLES_BOUND).write([0; 4]) };
    }

    /// The marks a draw serves, taken as each of the title's draws takes them: into both words by their masks, the call
    /// before the draw asked for, the shading rate compared, the segment used.
    #[inline(always)]
    pub(in crate::draw) fn taken(self) -> u64 {
        // SAFETY: as above.
        unsafe {
            let pending = self.at::<u64>(Self::PENDING).replace(0);
            let marks = *self.at::<u64>(Self::DRAW_MARKS) | pending & Self::OF_A_DRAW;
            *self.at::<u64>(Self::DISPATCH_MARKS) |= pending & Self::OF_A_DISPATCH;
            if marks >> 40 & 3 != 0 && *self.at::<u64>(Self::CALL_BACK) != 0 {
                unreachable!("a pass that wants to be called: none in a bench");
            }
            self.at::<u64>(Self::DRAW_MARKS).write(0);
            let rate = *self.at::<u32>(Self::SHADING_RATE);
            if (rate ^ *self.at::<u32>(Self::SHADING_RATE + Self::SENT)) & 0xFF_FFFF != 0 {
                unreachable!("another shading rate: none in a bench");
            }
            self.at::<u8>(Self::USED).write(1);
            marks
        }
    }

    /// The copy of what was sent, of the `words` at `field`.
    #[inline(always)]
    pub(in crate::draw) fn sent(self, field: u64, words: usize) {
        for k in 0..words as u64 {
            // SAFETY: as above.
            unsafe { *self.at::<u64>(field + Self::SENT + 8 * k) = *self.at::<u64>(field + 8 * k) };
        }
    }

    /// Barriers that wait are sent before a draw.
    #[inline(always)]
    pub(in crate::draw) fn barriers(self) {
        // SAFETY: as above.
        assert!(unsafe { *self.at::<u32>(Self::BARRIERS) } == 0, "none in a bench");
    }

    #[inline(always)]
    pub(in crate::draw) fn bound_table(self, slot: usize) -> u64 {
        // SAFETY: as above.
        unsafe { *self.at::<u64>(Self::TABLES_BOUND + 8 * slot as u64) }
    }

    #[inline(always)]
    pub(in crate::draw) fn bind_table(self, slot: usize, table: u64) {
        // SAFETY: as above.
        unsafe { *self.at::<u64>(Self::TABLES_BOUND + 8 * slot as u64) = table };
    }

    /// The record a layout's word names: as the title's fill finds it, bytes still to be sent first (none in a bench)
    /// and an empty slot's null record by its kind.
    #[inline(always)]
    pub(in crate::draw) fn record(self, word: u32, class: u32) -> u64 {
        let slot = u64::from(word & 0x7FF);
        let (base, owed, at) = match class {
            tablefill::SRV => (Self::VIEWS, Self::VIEWS_OWED, 0x18),
            tablefill::UAV => (Self::UNORDERED, 0, 0x18),
            _ => (Self::CONSTANTS, Self::CONSTANTS_OWED, 0x38),
        };
        // SAFETY: a context of the bench's, and objects of its own.
        unsafe {
            if owed != 0 && ((self.0 + owed + 2 * slot) as *const u16).read() != 0 {
                unreachable!("bytes still to be sent");
            }
            let object = ((self.0 + base + 8 * slot) as *const u64).read();
            if object == 0 { null_record(word, class) } else { ((object + at) as *const u64).read() }
        }
    }
}

/// The title's null records: five of views, five of unordered access, one of constants.
static NULLS: [[u64; 4]; 11] = [[0; 4]; 11];

fn null_record(word: u32, class: u32) -> u64 {
    let kind = if word & 0x8000 != 0 { 4 } else { word as usize >> 12 & 3 };
    let at = match class {
        tablefill::SRV => kind,
        tablefill::UAV => 5 + kind,
        _ => 10,
    };
    std::ptr::from_ref(&NULLS[at]) as u64
}

/// A row: what is set for the next draw, and what the list has.
pub(in crate::draw) struct CallRow {
    pub(in crate::draw) set: u32,
    pub(in crate::draw) pipeline: This,
    pub(in crate::draw) table: [u64; TABLES],
    /// Of a table filled for one draw; 0 for a lasting one.
    pub(in crate::draw) layout: [u64; TABLES],
    lasting: [Described; TABLES],
    pub(in crate::draw) view: [(u64, u64); VIEWS],
    pub(in crate::draw) word: [u32; WORDS],
    pub(in crate::draw) words_n: usize,
    plan: *const RowPlan,
    under: [u64; 8],
    /// In words from the start of the published lists' buffer.
    offset: [u32; TABLES],
    first: [u32; TABLES],
    /// By stage, the tables with an entry to ask at every bind.
    left: [u32; STAGES],
    flat: [Flat; TABLES],
    records: [Vec<u64>; TABLES],
    /// The root arguments the list has: views and tables, constants.
    had: [u64; PARAMS],
    view_gpu: [u64; VIEWS],
    end: [u32; VIEWS],
    had_words: [[u32; WORDS]; STAGES],
    had_n: [usize; STAGES],
}

impl Default for CallRow {
    fn default() -> CallRow {
        CallRow {
            set: 0,
            pipeline: std::ptr::null(),
            table: [0; TABLES],
            layout: [0; TABLES],
            lasting: [Described::None; TABLES],
            view: [(0, 0); VIEWS],
            word: [0; WORDS],
            words_n: 0,
            plan: std::ptr::null(),
            under: [0; 8],
            offset: [0; TABLES],
            first: [0; TABLES],
            left: [0; STAGES],
            flat: Default::default(),
            records: Default::default(),
            had: [ARG_NONE; PARAMS],
            view_gpu: [0; VIEWS],
            end: [0; VIEWS],
            had_words: [[0; WORDS]; STAGES],
            had_n: [0; STAGES],
        }
    }
}

/// The title's list calls, as they write the row.
impl CallRow {
    /// Empty, with the memory it has.
    pub(in crate::draw) fn begun(mut self) -> CallRow {
        let (mut flat, records) = (std::mem::take(&mut self.flat), std::mem::take(&mut self.records));
        flat.iter_mut().for_each(Flat::forget);
        CallRow { flat, records, ..Default::default() }
    }

    pub(in crate::draw) extern "system" fn set_pipeline(&mut self, pipeline: This) {
        crate::pipeline::bound(pipeline);
        if self.pipeline != pipeline {
            self.pipeline = pipeline;
            self.set |= SET_PIPELINE;
        }
    }

    pub(in crate::draw) extern "system" fn set_table(&mut self, slot: u32, handle: u64) {
        let s = slot as usize;
        if let Some(layout) = tablefill::noted(handle) {
            (self.table[s], self.layout[s]) = (handle, layout);
        } else if self.table[s] != handle {
            self.lasting_table(s, handle);
        } else {
            return;
        }
        self.set |= 1 << s;
    }

    pub(in crate::draw) extern "system" fn set_view(&mut self, slot: u32, address: u64) {
        let size = crate::rootsize::bound(false, false, slot, address).unwrap_or(0);
        let view = (crate::memory::original(address), size);
        if self.view[slot as usize] != view {
            self.view[slot as usize] = view;
            self.set |= SET_VIEWS;
        }
    }

    /// `values` at `offset` of the title's constants.
    pub(in crate::draw) extern "system" fn set_words(&mut self, _slot: u32, count: u32, values: *const u32, offset: u32) {
        let (from, n) = (offset as usize, count as usize);
        // SAFETY: the caller gives `count` words; the row has room or this panics.
        self.word[from..from + n].copy_from_slice(unsafe { std::slice::from_raw_parts(values, n) });
        self.words_n = self.words_n.max(from + n);
        self.set |= SET_WORDS;
    }

    #[inline]
    pub(in crate::draw) fn lasting_table(&mut self, s: usize, handle: u64) {
        (self.table[s], self.layout[s], self.lasting[s]) = (handle, 0, tablefill::unfilled(handle));
    }
}

impl State {
    /// A draw's bind from `row`, its tables' records from `from` or from where the title wrote them. False: the draw
    /// must not run.
    #[inline(never)]
    pub(in crate::draw) fn row_bind(&mut self, row: &mut CallRow, list: &HostList, from: Option<Context>, (indexed, slots): (bool, u32)) -> bool {
        list.names_pieces.begin();
        let kept = part(Part::State);
        // (A pass of ours between, or another heap: today's way sets all again. None in a bench.)
        assert!(!list.pass_state_left() && !list.heaps_left() && self.quad_mask.is_none());
        let live = self.live.begin();
        self.seen.begin(list, live);
        let moved = stage::moved();
        self.seen.refreshes_now(list);
        self.seen.textures_now(list);
        self.seen.objects_now();
        let now = Counts { moved, buffers: self.seen.buffers_emptied, textures: self.seen.textures_emptied, objects: self.seen.objects_emptied };
        let under = [now.moved, now.buffers, now.textures, now.objects, live, list.id(), stage::seq(), crate::frame::current()];
        let again = under != row.under;
        let mut fill = row.set & SET_TABLES;
        if again {
            if (row.under[0], row.under[4], row.under[5]) != (under[0], live, under[5]) {
                fill = SET_TABLES;
            }
            row.under = under;
        }
        let set = std::mem::take(&mut row.set);
        let turned = set & SET_PIPELINE != 0;
        if turned {
            let Some(p) = crate::pipeline::host_pipeline(row.pipeline) else { return false };
            self.pipeline = row.pipeline as usize;
            let root = self.host_roots[0];
            self.bind_head(list, p, false);
            if self.host_roots[0] != root {
                row.had = [ARG_NONE; PARAMS];
                row.had_n = [0; STAGES];
            }
            row.plan = crate::pipeline::beside_for_test(row.pipeline) as *const RowPlan;
        } else {
            super::super::CAST_USE.with_borrow_mut(super::super::CastUse::clear);
        }
        drop(kept);
        // SAFETY: a plan that lives as long as its pipeline.
        let plan = unsafe { &*row.plan };
        let heap: &'static crate::descriptor::Heap = crate::descriptor::heap(self.heaps[0] as This);
        let Some(host) = heap.host() else { return false };
        let heap_key = std::ptr::from_ref(heap) as usize;
        let mut views_known = false;
        for (s, stage) in plan.stages[..plan.stages_n].iter().enumerate() {
            // SAFETY: as above.
            let of_stage = unsafe { &*stage.plan };
            let tables = &stage.tables[..usize::from(stage.tables_n)];
            let mut words_due = turned || set & SET_WORDS != 0;
            for &(slot, at) in tables {
                let t = usize::from(slot);
                let bit = 1u32 << t;
                if !(again || turned) && (set | row.left[s]) & bit == 0 {
                    continue;
                }
                let table_plan = &of_stage.tables[usize::from(at)];
                let reads = Reads { named: of_stage.named(table_plan), bits: of_stage.named_bits(table_plan), picks: &[] };
                let table = row.table[t];
                let was = row.offset[t];
                let left;
                if row.layout[t] != 0 {
                    let _part = part(Part::Filled);
                    let mut flat = std::mem::take(&mut row.flat[t]);
                    if fill & bit != 0 {
                        let Some(first) = heap.index(table).or(from.map(|_| 0)) else { return false };
                        row.first[t] = first;
                        let of = Of { list, host, heap, heap_key, table, first, layout: row.layout[t] };
                        if self.row_fill(&mut flat, &mut row.records[t], &of, from, (of_stage, table_plan), &reads).is_err() {
                            return false;
                        }
                        fill &= !bit;
                        row.offset[t] = flat.offset;
                    }
                    if flat.words.len() < reads.named.len() || alone(&flat.bytes, (of_stage, table_plan), &reads) {
                        return false;
                    }
                    left = self.row_ask(&mut flat, &row.records[t], list, row.first[t], (of_stage, table_plan), &reads);
                    row.flat[t] = flat;
                } else {
                    let Some(first) = heap.index(table) else { return false };
                    self.direct.left = 0;
                    let plans = (of_stage, table_plan);
                    let bound = self.direct_table(list, host, heap, heap_key, (table, first, row.lasting[t]), (false, slot), plans, &reads, now);
                    let Ok((offset, _)) = bound else { return false };
                    row.offset[t] = offset;
                    left = self.direct.left != 0;
                }
                row.left[s] = row.left[s] & !bit | if left { bit } else { 0 };
                words_due |= row.offset[t] != was || set & bit != 0;
            }
            let _part = part(Part::Roots);
            if (set & SET_VIEWS != 0 || turned || again) && stage.views_n != 0 {
                words_due = true;
                if !views_known {
                    views_known = true;
                    self.row_views(row, list, plan);
                }
            }
            if words_due && stage.words_n != 0 {
                self.row_words(row, list, s, stage);
            }
            let lists = usize::from(stage.lists_param);
            if stage.lists_param != NO_PARAM && row.had[lists] == ARG_NONE {
                let Some(view) = self.arena_view(heap_key, host) else { return false };
                let at = host.gpu_handle(view).ptr;
                row.had[lists] = at;
                gave(|| Gave::Arg(lists as u32, Arg::Table as u8, at));
                // SAFETY: an open list with the parameter's root signature; a slot of its view heap.
                crate::drawcalls::timed(crate::drawcalls::Call::RootTable, || unsafe {
                    list.list().SetGraphicsRootDescriptorTable(lists as u32, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: at });
                });
            }
            for &(slot, param) in &stage.views[..usize::from(stage.views_n)] {
                let gpu = row.view_gpu[usize::from(slot)];
                if row.had[usize::from(param)] != gpu {
                    row.had[usize::from(param)] = gpu;
                    gave(|| Gave::Arg(param.into(), Arg::Srv as u8, gpu));
                    // SAFETY: as above; an address in a copy the list holds, or in the buffer of zeros.
                    crate::drawcalls::timed(crate::drawcalls::Call::RootSrv, || unsafe {
                        list.list().SetGraphicsRootShaderResourceView(param.into(), gpu);
                    });
                }
            }
        }
        if !self.input_buffers(list, slots, indexed) {
            return false;
        }
        self.targets_used(list);
        true
    }

    /// Where the views the row names lie on the card and how far they go, each looked up once.
    fn row_views(&mut self, row: &mut CallRow, list: &HostList, plan: &RowPlan) {
        let mut done = 0u32;
        for stage in &plan.stages[..plan.stages_n] {
            for &(slot, _) in &stage.views[..usize::from(stage.views_n)] {
                let v = usize::from(slot);
                if done >> v & 1 != 0 {
                    continue;
                }
                done |= 1 << v;
                let (address, size) = row.view[v];
                (row.view_gpu[v], row.end[v]) = (crate::shadow::zeros().unwrap_or(0), 0);
                assert!(self.upload_blocks.is_empty(), "a block the list handed out: none in a bench");
                if crate::shadow::in_null_page(address) {
                    continue;
                }
                let Some(copy) = self.memo.named(address, 1, Asker::RootSrv) else { continue };
                let left = copy.left(address);
                super::super::refresh_root_srv(list, &copy, address, size, left);
                if copy.offset(address) & 15 == 0 {
                    (row.view_gpu[v], row.end[v]) = (copy.gpu(address), super::super::end_word(0, left, false));
                }
            }
        }
    }

    fn row_words(&mut self, row: &mut CallRow, list: &HostList, s: usize, stage: &StagePlan) {
        let n = usize::from(stage.words_n);
        let mut words = [0u32; WORDS];
        for (to, from) in words[..n].iter_mut().zip(&stage.words[..n]) {
            *to = match *from {
                Word::Table(t) => row.offset[usize::from(t)] * 32,
                Word::Constant(k) => row.word[usize::from(k)],
                Word::End(v) => row.end[usize::from(v)],
            };
        }
        let param = u32::from(stage.words_param);
        let had = &mut row.had_words[s];
        let span = if row.had_n[s] == n {
            if had[..n] == words[..n] {
                return;
            }
            changed_span(&had[..n], &words[..n], None)
        } else {
            None
        };
        (*had, row.had_n[s]) = (words, n);
        gave(|| Gave::Words(param, words[..n].to_vec(), span));
        // SAFETY: an open list with the parameter's root signature, which has `n` dwords there.
        crate::drawcalls::timed(crate::drawcalls::Call::RootConstants, || unsafe { set_constants(&list.list(), false, param, &words[..n], span) });
    }

    /// The work a stage's entries are owed, of a table with its words written: whether an entry asks at every bind.
    fn row_ask(&mut self, flat: &mut Flat, records: &[u64], list: &HostList, first: u32, plan: (&Plan, &TablePlan), reads: &Reads<'_>) -> bool {
        self.flat_counts(flat, list);
        let writes = plan.0.write_bits(plan.1);
        let stood = |list: &HostList| (list.refresh_key().1, list.texture_writes());
        let before = stood(list);
        let mut left = false;
        for w in 0..flat.rows.len() {
            let row = &mut flat.rows[w];
            if row.member == 0 {
                continue;
            }
            let written = writes.get(w).copied().unwrap_or(0);
            let looked = std::mem::take(&mut row.looked);
            let mut todo = row.owed(named_at(reads, w), written) | looked;
            while todo != 0 {
                let (k, bit) = (w as u32 * 64 + todo.trailing_zeros(), todo & todo.wrapping_neg());
                todo &= todo - 1;
                if looked & bit != 0 && stood(list) == before {
                    continue;
                }
                td::add(td::C::Members, 1);
                let kind = flat.rows[w].kind(bit);
                let at = records[k as usize];
                // SAFETY: a record of the bench's, in the title's table or its own.
                let record = unsafe { (at as *const [u64; 4]).read_unaligned() };
                match self.read_entry(list, Some(first + k), flat.words[k as usize], at, kind, true, Some(&record)) {
                    Some(lasts) => flat.rows[w].done(bit, written & bit != 0, lasts),
                    None => {
                        left = true;
                        td::add(td::C::EveryBind, 1);
                    }
                }
            }
        }
        left
    }

    /// [`State::flat_fill`] with the records where `from` has them, or in the title's table.
    fn row_fill(
        &mut self,
        flat: &mut Flat,
        records: &mut Vec<u64>,
        of: &Of<'_>,
        from: Option<Context>,
        plan: (&Plan, &TablePlan),
        reads: &Reads<'_>,
    ) -> Result<(), Why> {
        let mut own = std::mem::take(&mut self.direct.flat_scratch.1);
        own.clear();
        // SAFETY: a layout of the bench's.
        let len = usize::from(unsafe { ((of.layout + 8) as *const u16).read() }).max(1);
        if reads.named.len() > len {
            return Err(Why::Reach);
        }
        let writes = plan.0.write_bits(plan.1);
        let frame = stage::use_frame();
        flat.words.clear();
        flat.words.resize(len, of.host.title_null());
        flat.rows.clear();
        flat.rows.resize(len.div_ceil(64), Row64::default());
        flat.bytes.clear();
        flat.bytes.resize(len.div_ceil(64), 0);
        if records.len() < len {
            records.resize(len, 0);
        }
        let mut fed = false;
        for (word, class) in super::source::layout_words(of.layout) {
            let k = word >> 16 & 0x3FF;
            if k as usize >= len {
                continue;
            }
            let (w, bit) = (k as usize / 64, 1u64 << (k % 64));
            let at = match from {
                Some(context) => context.record(word, class),
                None => of.handle(k),
            };
            records[k as usize] = at;
            // SAFETY: a record of the bench's.
            let record = unsafe { (at as *const [u64; 4]).read_unaligned() };
            let found = match crate::descriptor::staged_of(&record) {
                Some(r) => match stage::carried_bytes(&r) {
                    Some((at, bytes)) => self.flat_fed(&mut fed, of, at, bytes, Who::TableSrv).map(|units| {
                        flat.bytes[w] |= bit;
                        larp_shader::emit::BYTES_IN_HEAP | units
                    }),
                    None => stage::looked(&r, &self.live, frame).map(|q| {
                        if !q.settled {
                            let kind = entry_kind(class << tablefill::CLASS_SHIFT);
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
                    Some(_) => None,
                },
            };
            match found {
                Some(found) => flat.words[k as usize] = found,
                None => own.push((k | class << tablefill::CLASS_SHIFT, record)),
            }
        }
        flat.counts = [self.seen.buffers_emptied, self.seen.textures_emptied, self.seen.objects_emptied];
        for (e, record) in own.iter() {
            let (k, kind) = (e & tablefill::INDEX, entry_kind(*e));
            let entry = self
                .list_entry(of.list, Some(of.first + k), of.host, of.heap_key, true, records[k as usize], kind, reads.has(k), None, Some(record))
                .ok_or(Why::Single)?;
            flat.words[k as usize] = entry.word;
            let (row, bit) = (&mut flat.rows[k as usize / 64], 1u64 << (k % 64));
            row.add(bit, kind);
            if !entry.owed {
                row.done(bit, false, entry.lasts);
            }
        }
        self.direct.flat_scratch.1 = own;
        self.flat_counts(flat, of.list);
        let (span, to) = td::thread_room(len).ok_or(Why::Room)?;
        if !self.direct_hold(of.list, &span) {
            return Err(Why::Room);
        }
        // SAFETY: room for these words in a page of this thread's, named by nothing yet.
        unsafe { std::ptr::copy_nonoverlapping(flat.words.as_ptr(), to, len) };
        flat.offset = span.offset;
        td::add(td::C::Flat, 1);
        td::add(td::C::AtPublication, self.direct.flat_scratch.1.len() as u64);
        Ok(())
    }
}

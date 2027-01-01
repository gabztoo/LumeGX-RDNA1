//! The native recorder's draws and dispatches, from the title's state to the host list (`LARP_NATIVE_BIND`).
//!
//! The other ways to a host list go through one bind for everything ([`State::bind`]): it asks at each draw what the programs
//! are, walks their tables, and finds for every table a list built, published or kept somewhere. Here a pipeline is laid out
//! once ([`Layout`]), the recorder's tables are written as it fills them ([`State::fill_native`]), and a draw is this:
//!
//! 1. [`State::record`]: the pipeline's layout, and nothing about the draw that only the other way does.
//! 2. [`State::now`]: whether what was found for this list still stands: one number ([`At::turn`]).
//! 3. [`State::head`]: the heaps, the root signature, the pipeline.
//! 4. [`State::stage`]: per stage where each table's words lie, the work its views ask of a list, the constants, the views.
//! 5. The input buffers, the targets, and the call.
//!
//! **Tables.** The words of a table are descriptor numbers, in the buffer of published lists. The recorder's own are written
//! at the fill, each found with its slot of the title's context ([`larp_native::row`]). The title's lasting ones are published once for all
//! lists; a list takes one at its first use of it ([`State::take_lasting`]), with what it has to find for itself.
//!
//! **Work.** Most views ask nothing of a list that uses them. For those that do a table keeps a [`Duty`], with what it is
//! about found at the fill: a texture's use is noted, a buffer's writes are declared. A read's stands until its count moves.
//!
//! **What stands how long.** The state is live before any look and the count of moved slots is read before it
//! (`crate::descriptor::stage`), so a slot found is not given away while the list may name it. When anything it was found
//! under changes the turn does, and each table is found anew at its next use. The words' pages are held by the list.
//!
//! **What the layer adds.** Programs that read title memory by address, trace structures, take halves or a view by its slot alone
//! are laid out like all others ([`Takes`]), and what the layer does of its own ahead of a command or behind it is done around the
//! same call ([`super::around`]). Mesh programs run as records bind both of their pipelines so ([`State::bind_laid`]).
//!
//! **What goes the other way**, with nothing recorded: a pipeline that is not made yet, one with more tables or constants than
//! are counted on here, a table nothing described or one the title is writing. Both ways set the same record of what the list
//! has, so they may take turns.

use super::*;
use crate::descriptor::stage::{self as staged, Taken};
use crate::pipeline::host::{Plan, Stage, TablePlan, UserWord};
use crate::tabledirect as td;
use crate::tablefill;
use larp_native::border::Work;
use larp_native::context::Class;
use larp_native::row::{self, Row};
use larp_shader::emit::{
    BYTES_IN_HEAP, CONSTANTS_IN_HEAP, SLOT_FAULTS, SLOT_MEMORY, SLOT_MESH_INDICES, SLOT_MESH_PLACE, SLOT_MESH_RECORDS, SLOT_SHIFTS,
    SLOT_STRIDES, SLOT_TABLES, USER_BOX_THREADS, USER_GROUP_BASE, USER_QUAD_MASK, USER_ROOT_VIEW, sites,
};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, OnceLock};

/// The most dwords a root signature has.
const WORDS: usize = 64;
/// The most tables a program of the title's reads.
const TABLES: usize = 8;

/// Whether draws go this way: `LARP_NATIVE_BIND`, on unless `0`. It rests on views that hold their buffers and on tables read
/// through words. (Diagnostics builds and the census note more of a draw than there is here.)
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if let Some(on) = HERE.get() {
        return on;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = cfg!(not(feature = "diagnostics"))
            && std::env::var("LARP_NATIVE_BIND").map_or(true, |v| v.trim() != "0")
            && crate::cardspace::settles()
            && td::on()
            && !crate::census::on();
        if crate::cardspace::settles() {
            tracing::info!("native recorder: its draws reach the host list {} (LARP_NATIVE_BIND)", if on { "by their own way" } else { "through the bind of all others" });
        }
        on
    })
}

#[cfg(test)]
thread_local! {
    /// [`on`] for the calling thread, for a test.
    pub(super) static HERE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// A dword of a stage's constants, and where it comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Word {
    /// The title's root constant.
    Constant { slot: u8, dword: u32 },
    /// The place of the stage's table at this number of its plan; the title's own value where that lies in another heap.
    Table { at: u8, slot: u8 },
    /// The early bytes of a root shader resource view of the stage's, and the bytes behind its address.
    Early { slot: u8 },
    End { slot: u8, biased: bool },
    /// Those of any other root view.
    EarlyOf { slot: u8 },
    EndOf { slot: u8, biased: bool },
    /// The slot of a view of the root view's memory, which the program writes through by it.
    Writes { slot: u8 },
    QuadMask,
    /// Written later, by what sends a dispatch in parts.
    Zero,
    /// Asked for as it is ([`State::host_word`], [`State::user_value`]).
    Asked { kind: u32, slot: u8, dword: u32 },
    Title { root: RootType, slot: u8, dword: u32 },
}

/// A root shader resource view of a stage.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RootView {
    /// The words of the tables; the view heap's strides; its shifts.
    Tables,
    Strides,
    Shifts,
    /// The directory of title memory by address; the host's structure of structure view `k`.
    Memory,
    Structure { k: u8 },
    /// The title's; the program adds its early bytes.
    Title { slot: u8, biased: bool },
}

/// A root unordered view of a stage.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RootWrite {
    Title { slot: u8 },
    /// The layer's: a mesh's index list, its place, its records; the positions of structures or the instances of view `k`; counters;
    /// the pages found empty.
    MeshIndices,
    MeshPlace,
    MeshRecords,
    Positions,
    Instances { k: u8 },
    Counters,
    Faults,
}

/// What a stage takes, in the order it is sent.
struct Takes {
    constants: Option<(u32, Box<[Word]>)>,
    views: Box<[(RootView, u32)]>,
    writes: Box<[(RootWrite, u32)]>,
    /// It reads its tables through words ([`Plan::lists`]).
    lists: bool,
    /// It writes buffers or textures; it writes title memory by address.
    stores: bool,
    stores_by_address: bool,
    /// It reads title memory by address, but for what it traces, whose structures nothing builds.
    unbuilt: bool,
    /// The light's holds look at the textures it uses (`crate::ambient`).
    seen: bool,
}

/// What a pipeline's programs take ([`Layout::of`]).
pub(crate) struct Layout {
    stages: Box<[Takes]>,
    /// Its first group's number is a constant: it can run in parts.
    parts: bool,
    /// Its record is bounded by itself (`crate::indirect::alone`).
    alone: Option<u32>,
    /// The layer has passes of its own around it, or notes what it binds.
    around: bool,
}

impl Layout {
    /// None: more than is counted on here.
    pub(crate) fn of(p: &HostPipeline) -> Option<Layout> {
        let stages: Option<Vec<Takes>> = p.stages.iter().map(takes).collect();
        Some(Layout {
            stages: stages?.into(),
            parts: group_base(p).is_some(),
            alone: crate::indirect::alone(p.stages.iter().map(|s| s.shader.hash.as_str())),
            around: p.stages.iter().any(|s| ours(&s.shader.hash)),
        })
    }
}

/// Whether the layer does something of its own at a use of program `hash`, or may with some setting.
fn ours(hash: &str) -> bool {
    crate::screenprobes::touches(hash)
        || crate::ambient::touches(hash)
        || crate::hairtables::resolves(hash)
        || crate::spared::BAKE == hash
        || crate::upscaledepth::PROGRAM == hash
        || crate::barriers::after_dispatch(hash).is_some()
        || crate::indirect::LOOKED.contains(&hash)
        || crate::swrttitle::SHADE == hash
        || crate::swrtfill::ROOMS == hash
        || crate::swrtfill::HARMONICS == hash
        || crate::swrtfill::GATHER.contains(&hash)
        || crate::swrtsun::TRACE.contains(&hash)
        || crate::swrtworld::ROOMS == hash
        || crate::swrtworld::FILTER == hash
        || crate::swrtworld::GATHER.contains(&hash)
}

fn takes(stage: &Stage) -> Option<Takes> {
    let plan = &stage.plan;
    if plan.tables.len() > TABLES {
        return None;
    }
    // (In the order of a bind of any other draw.)
    let views = stage
        .root_srvs
        .iter()
        .map(|&(slot, param)| {
            let view = match slot {
                SLOT_MEMORY => RootView::Memory,
                slot if sites::is_rtas_slot(slot) => RootView::Structure { k: slot - sites::SLOT_RTAS },
                SLOT_TABLES => RootView::Tables,
                SLOT_STRIDES => RootView::Strides,
                SLOT_SHIFTS => RootView::Shifts,
                slot => RootView::Title { slot, biased: plan.biased(slot) },
            };
            (view, param)
        })
        .collect();
    let writes = stage
        .root_uavs
        .iter()
        .map(|&(slot, param)| {
            let view = match slot {
                SLOT_MESH_INDICES => RootWrite::MeshIndices,
                SLOT_MESH_PLACE => RootWrite::MeshPlace,
                SLOT_MESH_RECORDS => RootWrite::MeshRecords,
                slot if crate::rt::is_positions_slot(slot) => match crate::rt::instances_view(slot) {
                    Some(k) => RootWrite::Instances { k: k as u8 },
                    None => RootWrite::Positions,
                },
                sites::SLOT_RT_COUNTS => RootWrite::Counters,
                SLOT_FAULTS => RootWrite::Faults,
                slot => RootWrite::Title { slot },
            };
            (view, param)
        })
        .collect();
    let constants = match stage.user_data {
        None => None,
        Some((_, dwords)) if dwords as usize > WORDS => return None,
        Some((param, dwords)) => {
            let reads = |slot: u8| stage.root_srvs.iter().any(|v| v.0 == slot);
            let mut words = vec![Word::Zero; dwords as usize];
            for w in &plan.user {
                let (index, word) = word(w, &plan.tables, reads);
                *words.get_mut(index as usize)? = word;
            }
            Some((param, words.into()))
        }
    };
    let t = stage.translated();
    Some(Takes {
        constants,
        views,
        writes,
        lists: plan.lists,
        stores: t.stores,
        stores_by_address: t.stores && t.stores_by_address,
        unbuilt: plan.memory && !plan.structures && !larp_shader::emit::lowered_walks(),
        seen: crate::ambient::touches(&stage.shader.hash),
    })
}

/// `srv`: whether a root slot is a shader resource view of the stage's.
fn word(w: &UserWord, tables: &[TablePlan], srv: impl Fn(u8) -> bool) -> (u32, Word) {
    match *w {
        UserWord::Bias { index, slot } => (index, if srv(slot) { Word::Early { slot } } else { Word::EarlyOf { slot } }),
        UserWord::End { index, slot, biased } => (index, if srv(slot) { Word::End { slot, biased } } else { Word::EndOf { slot, biased } }),
        UserWord::Table { index, slot, dword } => match tables.iter().position(|t| t.slot == slot) {
            Some(at) => (index, Word::Table { at: at as u8, slot }),
            None => (index, Word::Title { root: RootType::Table, slot, dword }),
        },
        UserWord::Value { index, slot, root: RootType::Constants, dword } => (index, Word::Constant { slot, dword }),
        UserWord::Value { index, slot, root, dword } => (index, Word::Title { root, slot, dword }),
        UserWord::Host { index, kind: USER_ROOT_VIEW, slot, .. } => (index, Word::Writes { slot }),
        UserWord::Host { index, kind: USER_GROUP_BASE | USER_BOX_THREADS, .. } => (index, Word::Zero),
        UserWord::Host { index, kind: USER_QUAD_MASK, .. } => (index, Word::QuadMask),
        UserWord::Host { index, kind, slot, dword } => (index, Word::Asked { kind, slot, dword }),
    }
}

/// What a use of a view asks of the list. The pointers are of a view a live list found: it is let go only after the list ends,
/// and a [`Duty`] is used in the turn it was found in alone.
#[derive(Clone, Copy)]
enum Asks {
    /// A texture's read or write is noted.
    Reads { texture: usize, copy: *const Arc<crate::resource::HostTexture> },
    Writes { texture: usize, copy: *const Arc<crate::resource::HostTexture> },
    /// Whatever [`readable`] does for it: buffers, casts, aliases, textures with a twin.
    View(Taken),
    /// The same, of a view at a slot of the list's own ([`Filled::views`]).
    Own(u16),
}

/// The work of an entry's view.
#[derive(Clone, Copy)]
struct Duty {
    at: u16,
    kind: ResourceType,
    /// The place of the entry's slot in the title's context ([`larp_native::row::Entry::place`]); [`NOWHERE`]: none.
    place: u16,
    /// Whose slots: the draws' (0), the dispatches' (1).
    of: u8,
    asks: Asks,
    /// For a read: it is done, and stands while this count is this.
    done: Option<(Lasts, u64)>,
}

const NOWHERE: u16 = u16::MAX;
const PLACES: usize = larp_native::context::VIEW_SLOTS + larp_native::context::UNORDERED_SLOTS;

/// A table as the list has it.
#[derive(Default)]
struct Filled {
    /// The turn its words were found in; 0: none.
    turn: u64,
    address: u64,
    /// The layout of one of the recorder's.
    layout: u64,
    /// Of a lasting one: the mark it was read under.
    mark: (u64, bool),
    /// Where the words lie in the buffer of published lists.
    offset: u32,
    len: u32,
    /// The words (of a lasting table: only where the list has its own of them).
    words: Vec<u32>,
    /// Entries named by their bytes' place, a bit each.
    bytes: Vec<u64>,
    duties: Vec<Duty>,
    /// The views at slots of the list's own.
    views: Vec<View>,
    /// The published list of a lasting one.
    of: Option<Arc<td::Pub>>,
    /// The words again with some that a stage's program takes another way: by the stage's plan of the table, where they lie.
    copies: Vec<(usize, u32)>,
}

/// What all that was found stands under.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Under {
    list: u64,
    live: u64,
    part: u64,
    heap: usize,
    moved: u64,
    frame: u64,
}

/// The draw under way: its heap, and the turn what it uses must be of.
#[derive(Clone, Copy)]
struct At {
    heap: &'static crate::descriptor::Heap,
    host: &'static crate::descriptor::host::HostHeap,
    heap_key: usize,
    frame: u64,
    moved: u64,
    turn: u64,
}

/// What a root view found by its address stands under: the list, its refreshes emptied, the changes told, the frame, the write
/// locks opened.
type Fresh = [u64; 5];

/// A root shader resource view, looked up.
#[derive(Clone, Copy)]
struct Srv {
    address: u64,
    size: u64,
    fresh: Fresh,
    seen: rootview::Seen,
}

#[derive(Clone, Copy, Default)]
struct Cbv {
    address: u64,
    size: u64,
    fresh: Fresh,
    gpu: u64,
}

/// Why draws went the other way, counted.
#[derive(Clone, Copy)]
#[repr(usize)]
enum Went {
    Here,
    Pipeline,
    Table,
    Arguments,
}

const WAYS: usize = 4;
static WENT: [AtomicU64; WAYS] = [const { AtomicU64::new(0) }; WAYS];

/// For the recorder's line in the log: draws and dispatches since the last ask.
pub fn line() -> String {
    let [here, pipeline, table, arguments] = WENT.each_ref().map(|n| n.swap(0, Relaxed));
    format!(
        "{here} straight to the host list; the other way {pipeline} for their pipeline, \
         {table} for a table, {arguments} for their arguments"
    )
}

/// What became of a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ran {
    Recorded,
    /// None of it exists: a mask leaves it no pixel.
    Nothing,
    /// Left out, as something it needs is not there.
    Dropped,
}

/// A state's part.
#[derive(Default)]
pub(super) struct OnState {
    under: Under,
    turn: u64,
    /// The recorder's tables, of the draws and the dispatches.
    own: [[Filled; row::TABLES]; 2],
    /// The title's lasting ones the list uses, and where each is by its address.
    lasting: Vec<Filled>,
    lasting_at: crate::host::FastMap<u64, usize>,
    /// By root slot.
    srvs: [Vec<Option<Srv>>; 2],
    cbvs: [Vec<Cbv>; 2],
    words: Vec<u32>,
    picks: Vec<u32>,
    went: [u32; WAYS],
}

// SAFETY: its pointers are of kept views, which any thread may read ([`Asks`]).
unsafe impl Send for OnState {}

impl OnState {
    /// The list ended: nothing found for it is used again.
    pub(super) fn clear(&mut self) {
        (self.under, self.turn) = (Under::default(), 0);
        self.own.iter_mut().flatten().for_each(Filled::end);
        self.lasting.clear();
        self.lasting_at.clear();
        self.srvs.iter_mut().for_each(Vec::clear);
        self.cbvs.iter_mut().for_each(Vec::clear);
        for (all, here) in WENT.iter().zip(&mut self.went) {
            if *here != 0 {
                all.fetch_add(u64::from(std::mem::take(here)), Relaxed);
            }
        }
    }

    fn went(&mut self, why: Went) {
        self.went[why as usize] += 1;
    }
}

impl Filled {
    fn end(&mut self) {
        self.turn = 0;
        self.duties.clear();
        self.views.clear();
        self.copies.clear();
        self.of = None;
    }

    /// Nothing is found for it yet; `len` slots.
    fn begin(&mut self, len: usize) {
        self.end();
        self.len = len as u32;
        self.bytes.clear();
    }

    fn note_bytes(&mut self, at: u16) {
        let k = usize::from(at);
        self.bytes.resize(self.bytes.len().max(k / 64 + 1), 0);
        self.bytes[k / 64] |= 1 << (k % 64);
    }
}

thread_local! {
    /// By the slot of the title's context (the draws' recorder, the dispatches'): the turn its view's work was found in, and it.
    /// The next table with the slot has it from here, with what was done of it.
    static SLOTS: std::cell::RefCell<[Vec<(u64, Option<Duty>)>; 2]> = const { std::cell::RefCell::new([Vec::new(), Vec::new()]) };
}

/// Turns, each given once.
static TURNS: AtomicU64 = AtomicU64::new(1);

fn kind_of(class: Class) -> ResourceType {
    match class {
        Class::View => ResourceType::Srv,
        Class::Unordered => ResourceType::Uav,
        Class::Constant => ResourceType::Cbv,
    }
}

impl State {
    /// What was found for the list in the bound heap, if it stands; a new turn if not. None: no heap the words are of.
    fn now(&mut self, list: &HostList) -> Option<At> {
        if self.heaps[0] == 0 {
            return None;
        }
        let heap = crate::descriptor::heap(self.heaps[0] as This);
        let host = heap.host()?;
        if !staged::region_in(&host.heap) {
            return None;
        }
        // The state live, then the count of moved slots, then the looks.
        let live = self.live.begin();
        let (moved, frame) = (staged::moved(), staged::use_frame());
        let heap_key = std::ptr::from_ref(heap) as usize;
        let under = Under { list: list.id(), live, part: self.part, heap: heap_key, moved, frame };
        if self.native.under != under {
            (self.native.under, self.native.turn) = (under, TURNS.fetch_add(1, Relaxed));
        }
        Some(At { heap, host, heap_key, frame, moved, turn: self.native.turn })
    }

    /// The recorder's table `i`, laid out by `layout`, just filled, at root slot `slot`: its words written.
    pub(crate) fn fill_native(&mut self, list: &HostList, compute: bool, slot: u32, row: &mut Row, i: usize, layout: u64) {
        self.set_own_table(compute, slot, row.address(i), layout, row.own());
        // (Where they cannot be the draw finds them missing, and goes the other way.)
        match self.now(list) {
            Some(at) => _ = self.fill(list, &at, compute, row, i, layout),
            None => self.native.own[usize::from(compute)][i].turn = 0,
        }
    }

    fn fill(&mut self, list: &HostList, at: &At, compute: bool, row: &mut Row, i: usize, layout: u64) -> Option<()> {
        let kind = usize::from(compute);
        let mut f = std::mem::take(&mut self.native.own[kind][i]);
        let filled = SLOTS.with_borrow_mut(|slots| {
            slots[kind].resize(PLACES, (0, None));
            self.fill_of(list, at, row, i, layout, &mut f, &mut slots[kind], kind as u8)
        });
        if filled.is_none() {
            f.end();
        }
        self.native.own[kind][i] = f;
        filled
    }

    #[allow(clippy::too_many_arguments)]
    fn fill_of(
        &mut self,
        list: &HostList,
        at: &At,
        row: &mut Row,
        i: usize,
        layout: u64,
        f: &mut Filled,
        slots: &mut [(u64, Option<Duty>)],
        of: u8,
    ) -> Option<()> {
        // (By the frame too: a view no look finds for some frames is let go.)
        row.under([at.moved, at.frame, at.heap_key as u64]);
        let (n, len) = (row.entries(i).0.len(), row.entries(i).1.max(1));
        let was = (f.turn, f.layout, f.offset);
        f.begin(len);
        let mut words = std::mem::take(&mut self.native.words);
        words.clear();
        words.resize(len, at.host.title_null());
        let mut whole = Some(());
        for n in 0..n {
            let entry = row.entries(i).0[n];
            let (k, kind) = (entry.at, kind_of(entry.class));
            if let Some((word, work)) = row.word(entry) {
                words[usize::from(k)] = word;
                if !work {
                    continue;
                }
                let place = entry.place().map(|p| &mut slots[p]);
                let known = place.as_ref().filter(|p| p.0 == at.turn).map(|p| p.1);
                let duty = match known {
                    Some(duty) => duty,
                    None => {
                        let taken = staged::find(&whole_of(row.record(i, k))?, &self.live).filter(|t| t.index() == word);
                        // (Ended since the word was found: the next draw finds it moved.)
                        taken.and_then(|t| asks(t, kind)).map(|asks| Duty { at: k, kind, place: entry.place().map_or(NOWHERE, |p| p as u16), of, asks, done: None })
                    }
                };
                if let Some(place) = place {
                    *place = (at.turn, duty);
                }
                f.duties.extend(duty.map(|d| Duty { at: k, ..d }));
                continue;
            }
            let record = *row.record(i, k);
            let before = f.duties.len();
            let Some(found) = self.find_word(list, at, &record, kind, k, f) else {
                whole = None;
                break;
            };
            words[usize::from(k)] = found.word;
            if found.stays {
                row.found(entry, found.word, found.work);
            }
            // (The slot holds another record than before: so is its work.)
            if let Some(p) = entry.place() {
                let duty = f.duties.get_mut(before).filter(|_| found.stays).map(|d| {
                    (d.place, d.of) = (p as u16, of);
                    *d
                });
                slots[p] = if found.stays { (at.turn, duty) } else { (0, None) };
            }
        }
        whole = whole.and_then(|()| {
            // (The words it had are left where they are.)
            if was.0 == at.turn && was.1 == layout && f.words == words {
                f.offset = was.2;
                return Some(());
            }
            std::mem::swap(&mut f.words, &mut words);
            f.offset = self.write_words(list, &f.words)?;
            Some(())
        });
        self.native.words = words;
        whole?;
        (f.turn, f.address, f.layout) = (at.turn, row.address(i), layout);
        Some(())
    }

    /// `words` in the buffer of published lists, held by the list: where.
    fn write_words(&mut self, list: &HostList, words: &[u32]) -> Option<u32> {
        let (span, to) = td::thread_room(words.len())?;
        if !self.direct_hold(list, &span) {
            return None;
        }
        // SAFETY: room for these words in a page of this thread's, named by nothing yet.
        unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), to, words.len()) };
        Some(span.offset)
    }

    /// The word of `record`, entry `k` of `f`, which its layout names as `kind`, with the work its view asks for put in `f`.
    /// None: there is no slot for it.
    fn find_word(&mut self, list: &HostList, at: &At, record: &[u64; 4], kind: ResourceType, k: u16, f: &mut Filled) -> Option<FoundWord> {
        let alone = |word| Some(FoundWord { word, stays: false, work: false });
        let Some(r) = crate::descriptor::staged_of(record) else {
            return match crate::descriptor::view_of(record) {
                None => alone(at.host.title_null()),
                Some(view) => alone(self.own_word(list, at, view, kind, k, f)?),
            };
        };
        if let Some((from, len)) = staged::carried_bytes(&r)
            && let Some(units) = self.fed_word(list, at, from, len, Who::TableSrv)
        {
            f.note_bytes(k);
            return alone(BYTES_IN_HEAP | units);
        }
        let mut works = |taken: Taken| {
            let asks = asks(taken, kind);
            f.duties.extend(asks.map(|asks| Duty { at: k, kind, place: NOWHERE, of: 0, asks, done: None }));
        };
        if let Some(q) = staged::looked(&r, &self.live, at.frame) {
            let taken = if q.settled { None } else { Some(staged::find(&r, &self.live).filter(|t| t.index() == q.index)) };
            match taken {
                None => return Some(FoundWord { word: q.index, stays: !q.carried, work: false }),
                Some(Some(taken)) => {
                    works(taken);
                    return Some(FoundWord { word: q.index, stays: !q.carried, work: true });
                }
                // (Ended between the looks: taken as it is now.)
                Some(None) => {}
            }
        }
        match staged::take(&r, &self.live) {
            staged::Got::Staged(taken) => {
                works(taken);
                alone(taken.index())
            }
            staged::Got::Direct(view) | staged::Got::Other(view) => alone(self.own_word(list, at, view, kind, k, f)?),
            staged::Got::Refused(view) => {
                let index = self.single(at.heap_key, at.host)?;
                at.host.make_null_for(index, &view);
                own_view(f, view, kind, k);
                alone(index)
            }
            staged::Got::Gone => alone(at.host.title_null()),
        }
    }

    /// The word of a view with no slot that lasts: constants by their place, else at a slot of the list's own.
    fn own_word(&mut self, list: &HostList, at: &At, view: View, kind: ResourceType, k: u16, f: &mut Filled) -> Option<u32> {
        let View::Constant(address, size) = view else {
            let index = self.single(at.heap_key, at.host)?;
            if let Some(resource) = at.host.make_held(index, &view) {
                self.held.push(HeldResource(resource));
            }
            own_view(f, view, kind, k);
            return Some(index);
        };
        if address == 0 || size == 0 {
            return at.host.zeros().or_else(|| self.null_constants(at.heap_key, at.host));
        }
        if let Some(units) = self.fed_word(list, at, address, size, Who::TableCbv) {
            return Some(CONSTANTS_IN_HEAP | units);
        }
        match table_constants(list, at.host, &mut self.memo, &mut self.fed_held, address, size) {
            Some(Constants::InHeap(units)) => Some(CONSTANTS_IN_HEAP | units),
            Some(Constants::At(buffer, offset)) => {
                let index = self.single(at.heap_key, at.host)?;
                at.host.raw_at(index, &buffer, offset, u64::from(size).next_multiple_of(256));
                Some(index)
            }
            None => Some(at.host.title_null()),
        }
    }

    /// The place in the heap view of `len` bytes of the fed heap at `from`, its copy held by the list.
    #[inline]
    fn fed_word(&mut self, list: &HostList, at: &At, from: u64, len: u32, who: Who) -> Option<u32> {
        let copy = crate::heapfeed::copy_holding(from, u64::from(len))?;
        let units = at.host.heap_view(from, len)?;
        hold_fed(&mut self.fed_held, list, copy, from, u64::from(len), who);
        Some(units)
    }

    /// The title's lasting table `i` at `table`, as this list reads it: its number in [`OnState::lasting`].
    fn take_lasting(&mut self, list: &HostList, at: &At, i: u32, table: u64) -> Option<usize> {
        let n = match self.native.lasting_at.get(&table) {
            Some(&n) => n,
            None => {
                self.native.lasting.push(Filled::default());
                *self.native.lasting_at.entry(table).or_insert(self.native.lasting.len() - 1)
            }
        };
        // (Read with the list live. A copy into the table under way makes it another.)
        let mark = tablefill::mark(i);
        let f = &self.native.lasting[n];
        if f.turn == at.turn && f.mark == mark && !mark.1 {
            return Some(n);
        }
        let mut f = std::mem::take(&mut self.native.lasting[n]);
        let read = self.read_lasting(list, at, i, table, &mut f);
        if read.is_none() {
            f.end();
        }
        self.native.lasting[n] = f;
        read.map(|()| n)
    }

    fn read_lasting(&mut self, list: &HostList, at: &At, i: u32, table: u64, f: &mut Filled) -> Option<()> {
        let p = td::persistent(i, table, at.heap, at.moved).ok()?;
        if !self.direct_hold(list, &p.span) {
            return None;
        }
        f.begin(p.span.len as usize);
        f.bytes.extend_from_slice(&p.parts.bytes);
        for &(from, len, bytes) in &p.parts.fed {
            if let Some(copy) = crate::heapfeed::copy_holding(from, u64::from(len)) {
                hold_fed(&mut self.fed_held, list, copy, from, u64::from(len), if bytes { Who::TableSrv } else { Who::TableCbv });
            }
        }
        // The entries a list looks at for itself: those whose views ask something of it, and those with no word for all lists.
        let mut others: Vec<(u16, u32)> = Vec::new();
        let looked = p.parts.needs.iter().chain(&p.parts.verify).map(|&(e, word)| (e, Some(word)));
        for (e, word) in looked.chain(p.parts.exceptions.iter().map(|&e| (e, None))) {
            let k = e & tablefill::INDEX;
            let found = self.find_word(list, at, p.record(k)?, entry_kind(e), k as u16, f)?;
            if word != Some(found.word) {
                others.push((k as u16, found.word));
            }
        }
        f.offset = p.span.offset;
        if !others.is_empty() {
            // (Whoever has entries of either kind kept the words.)
            f.words.clear();
            match &p.words {
                Some(words) => f.words.extend_from_slice(words),
                None => f.words.extend_from_slice(td::words_from(p.span.offset, p.span.len as usize)),
            }
            for (k, word) in others {
                *f.words.get_mut(usize::from(k))? = word;
            }
            f.offset = self.write_words(list, &f.words)?;
        }
        (f.turn, f.address, f.mark) = (at.turn, table, (p.writes, false));
        f.of = Some(p);
        Some(())
    }

    /// The work the views of `f` that a stage reads ask of the list.
    fn work(&mut self, list: &HostList, f: &mut Filled, reads: &Reads<'_>, writes: &[u64], seen: bool) {
        for d in &mut f.duties {
            let k = u32::from(d.at);
            if !reads.has(k) {
                continue;
            }
            // (A write is declared at each use.)
            let written = d.kind == ResourceType::Uav && writes.get(k as usize / 64).is_some_and(|w| w >> (k % 64) & 1 != 0);
            if !written && d.done.is_some_and(|(lasts, at)| count_of(list, lasts) == at) {
                continue;
            }
            const SHADER_READ: u32 = 0x40 | 0x80;
            const UNORDERED_ACCESS: u32 = 0x8;
            let lasts = match d.asks {
                Asks::Reads { texture, copy } => {
                    // SAFETY: of a kept view found in this turn ([`Asks`]).
                    let copy = unsafe { &*copy };
                    if seen {
                        crate::ambient::seen(copy, false);
                    }
                    list.uses(texture as This, copy, SHADER_READ);
                    Some(Lasts::Textures)
                }
                Asks::Writes { texture, copy } => {
                    // SAFETY: as above.
                    let copy = unsafe { &*copy };
                    if seen {
                        crate::ambient::seen(copy, true);
                    }
                    list.uses(texture as This, copy, UNORDERED_ACCESS);
                    CAST_USE.with_borrow_mut(|c| c.wrote(texture));
                    None
                }
                Asks::View(taken) => readable(list, d.kind, taken.view(), Some(&taken)).map(Steady::lasts),
                Asks::Own(n) => readable(list, d.kind, &f.views[usize::from(n)], None).map(Steady::lasts),
            };
            d.done = lasts.map(|lasts| (lasts, count_of(list, lasts)));
            if d.place != NOWHERE && d.done.is_some() {
                SLOTS.with_borrow_mut(|slots| {
                    if let Some((turn, Some(known))) = slots[usize::from(d.of)].get_mut(usize::from(d.place))
                        && *turn == f.turn
                    {
                        known.done = d.done;
                    }
                });
            }
        }
    }

    /// Where the words of each table of `plan` lie, as a program takes it, and their views' work done. None: a table has to be
    /// read another way.
    #[allow(clippy::too_many_arguments)]
    fn tables(
        &mut self,
        list: &HostList,
        at: &At,
        mut row: Option<&mut Row>,
        plan: &Plan,
        compute: bool,
        seen: bool,
        places: &mut [Option<u32>; TABLES],
    ) -> Option<()> {
        const TABLE: usize = size_of::<[[u64; 4]; row::ENTRIES]>();
        let kind = usize::from(compute);
        for (t, place) in plan.tables.iter().zip(places) {
            let slot = usize::from(t.slot);
            let Some(&Root::Table(table)) = self.roots_ref(compute).get(slot) else { continue };
            let own = self.own[kind].holds(table);
            if !own && at.heap.index(table).is_none() {
                // (Of the sampler heap: its entries' slots are made as the title's records say.)
                for u in &t.used {
                    if !self.past_host(u, compute) {
                        self.table_entry(list, u, compute);
                    }
                }
                continue;
            }
            let described = self.table_slots[kind].get(slot).filter(|s| s.table == table).map_or(Described::None, |s| s.described);
            let mut f = match described {
                Described::Transient(layout) if own => {
                    let i = (table - self.own[kind].start()) as usize / TABLE;
                    let f = &self.native.own[kind][i];
                    if (f.turn, f.address, f.layout) != (at.turn, table, layout) {
                        // Something moved since the fill: found again from the records it left.
                        let row = row.as_deref_mut()?;
                        if row.tables[i].1 != (row::Table::Own { layout }) {
                            return None;
                        }
                        self.fill(list, at, compute, row, i, layout)?;
                    }
                    std::mem::take(&mut self.native.own[kind][i])
                }
                Described::Persistent(i) => {
                    let n = self.take_lasting(list, at, i, table)?;
                    std::mem::take(&mut self.native.lasting[n])
                }
                _ => return None,
            };
            let mut picks = std::mem::take(&mut self.native.picks);
            let picked: &[u32] = if t.fixed_picks {
                plan.halves(t)
            } else {
                picks.clear();
                picks.extend(t.indexed.iter().map(|index| {
                    let constant = self.user_value(compute, index.constant_slot, RootType::Constants, index.constant_dword);
                    index.byte_offset.wrapping_add(constant << index.shift) / 32
                }));
                picks.extend_from_slice(plan.halves(t));
                picks.sort_unstable();
                picks.dedup();
                &picks
            };
            let reads = Reads { named: plan.named(t), bits: plan.named_bits(t), picks: picked };
            let reach = (reads.named.len() as u32).max(picked.last().map_or(0, |&k| k + 1));
            if !f.duties.is_empty() {
                self.work(list, &mut f, &reads, plan.write_bits(t), seen);
            }
            // A program that takes an entry as a slot alone cannot be given its bytes' place; one that moves halves is shown the
            // unsigned view; one that reaches past the table reads the null slot there.
            let alone = (t.slot_alone || t.every_slot) && td::slot_alone(&f.bytes, plan.slot_bits(t), t.every_slot, reads.bits, reads.picks);
            let offset = if alone || reach > f.len || !plan.half_dwords(t).is_empty() {
                self.copy_for(list, at, described, &mut f, plan, t, &reads, reach)
            } else {
                Some(f.offset)
            };
            // (In words from the buffer's start; a program takes the byte times 8.)
            *place = offset.map(|offset| offset.wrapping_mul(32));
            self.native.picks = picks;
            match described {
                Described::Persistent(_) => {
                    let n = self.native.lasting_at[&table];
                    self.native.lasting[n] = f;
                }
                _ => {
                    let i = (table - self.own[kind].start()) as usize / TABLE;
                    self.native.own[kind][i] = f;
                }
            }
            offset?;
        }
        Some(())
    }

    /// The words of `f` for a stage whose program takes some of them another way, once a turn: where. None: no slot or room.
    #[allow(clippy::too_many_arguments)]
    fn copy_for(&mut self, list: &HostList, at: &At, described: Described, f: &mut Filled, plan: &Plan, t: &TablePlan, reads: &Reads<'_>, reach: u32) -> Option<u32> {
        let key = std::ptr::from_ref(t) as usize;
        // (What a program picks by a constant is another entry at the next draw.)
        if t.fixed_picks
            && let Some(&(_, offset)) = f.copies.iter().find(|c| c.0 == key)
        {
            return Some(offset);
        }
        let mut words = match f.words.len() == f.len as usize {
            true => f.words.clone(),
            false => td::words_from(f.offset, f.len as usize).to_vec(),
        };
        words.resize(words.len().max(reach as usize), at.host.title_null());
        let mut entries = Vec::new();
        tablefill::entries(described, &mut entries)?;
        let kind = |k: u32| entries.iter().find(|&&e| e & tablefill::INDEX == k).map(|&e| entry_kind(e));
        for (k, view, twin) in half_twins(at.heap, &self.live, f.address, plan.half_dwords(t)) {
            // (A place the layout does not name reads the null slot.)
            if let Some(kind) = kind(k) {
                words[k as usize] = self.twin_entry(list, at.host, at.heap_key, &view, &twin, kind)?;
            }
        }
        for k in 0..f.len {
            let (w, bit) = (k as usize / 64, 1u64 << (k % 64));
            let has = |bits: &[u64]| bits.get(w).is_some_and(|b| b & bit != 0);
            if has(&f.bytes)
                && (t.every_slot || has(plan.slot_bits(t)))
                && reads.has(k)
                && let Some(kind) = kind(k)
            {
                words[k as usize] = self.view_entry(list, at.host, at.heap_key, f.address + u64::from(k) * 32, kind)?;
            }
        }
        let offset = self.write_words(list, &words)?;
        if t.fixed_picks {
            f.copies.push((key, offset));
        }
        Some(offset)
    }

    /// The root shader resource view at `slot`, looked up once for as long as `fresh` stands; none: the title set none.
    fn srv(&mut self, list: &HostList, slot: u8, compute: bool, fresh: &Fresh) -> Option<(u64, rootview::Seen)> {
        let Some(&Root::View(address, size)) = self.roots_ref(compute).get(usize::from(slot)) else { return None };
        let k = usize::from(slot);
        if let Some(Some(v)) = self.native.srvs[usize::from(compute)].get(k)
            && (v.address, v.size, &v.fresh) == (address, size, fresh)
        {
            return Some((address, v.seen));
        }
        let seen = self.see_root_srv(list, slot, address, size);
        let srvs = &mut self.native.srvs[usize::from(compute)];
        srvs.resize(srvs.len().max(k + 1), None);
        srvs[k] = Some(Srv { address, size, fresh: *fresh, seen });
        Some((address, seen))
    }

    /// Sends the root constant buffer view at `slot`. False: there is nothing to send.
    fn cbv(&mut self, list: &HostList, slot: u8, param: u32, compute: bool, fresh: &Fresh) -> bool {
        let view = match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::View(address, size)) => (address, size),
            _ => {
                once!(slot, "root view: a shader reads one the title did not set");
                return self.root_constants(list, None, param, compute);
            }
        };
        let (kind, k) = (usize::from(compute), usize::from(slot));
        if let Some(v) = self.native.cbvs[kind].get(k)
            && v.gpu != 0
            && ((v.address, v.size), &v.fresh) == (view, fresh)
        {
            return root_cbv_at(&mut self.sent, list, Some(v.gpu), param, compute);
        }
        if !self.root_constants(list, Some(view), param, compute) {
            return false;
        }
        // One read where its bytes lie stands. (Bytes copied for the list are as they were at this place in it.)
        let gpu = self.sent.at(compute, param).value;
        let stands = !self.in_upload_block(view.0) && self.memo.named(view.0, 1, Asker::RootCbv).is_some_and(|s| s.gpu(view.0) == gpu);
        let cbvs = &mut self.native.cbvs[kind];
        cbvs.resize(cbvs.len().max(k + 1), Cbv::default());
        cbvs[k] = Cbv { address: view.0, size: view.1, fresh: *fresh, gpu: if stands { gpu } else { 0 } };
        true
    }

    /// The heaps, the root signature and the pipeline, where the list has others.
    fn head(&mut self, list: &HostList, p: &HostPipeline, compute: bool) {
        // Passes of the layer's own left a state of theirs.
        if list.pass_state_left() {
            self.set_again(list);
        }
        if list.heaps_left() {
            (self.host_heaps, self.host_roots) = ([0; 2], [0; 2]);
        }
        // (What was only noted for a batch is not on the list.)
        if self.sent.ahead && !self.sent.quiet {
            self.sent.ahead = false;
            self.host_roots = [0; 2];
        }
        let gathering = GATHERING.get();
        if gathering && batch_names() {
            // (Nothing of it runs here: the batch's marks name it.)
        } else if compute || p.apart || crate::cardzones::draws_by_pipeline() {
            crate::cardzones::mark(list, p.pso.as_raw() as u64, || crate::cardzones::pipeline(p));
        } else {
            crate::cardzones::mark(list, self.targets_key | 2, || {
                if crate::cardzones::on() { self.targets_name() } else { crate::cardzones::pipeline(p) }
            });
        }
        let l = list.list();
        // (Heaps first: a root signature with directly indexed heaps is set after them.)
        if self.host_heaps != self.heaps {
            let mut heaps: [Option<ID3D12DescriptorHeap>; 2] = [None, None];
            let mut n = 0;
            for &h in self.heaps.iter().filter(|&&h| h != 0) {
                if let Some(host) = crate::descriptor::heap(h as This).host() {
                    list.keep(&host.heap);
                    heaps[n] = Some(host.heap.clone());
                    n += 1;
                }
            }
            // SAFETY: an open list and shader-visible heaps.
            unsafe { l.SetDescriptorHeaps(&heaps[..n]) };
            (self.host_heaps, self.host_roots) = (self.heaps, [0; 2]);
        }
        let root = p.root.as_raw() as usize;
        if self.host_roots[usize::from(compute)] != root {
            if self.sent.quiet {
                self.sent.left += 1;
            } else {
                // SAFETY: an open list and a live root signature.
                unsafe {
                    if compute {
                        l.SetComputeRootSignature(&p.root);
                    } else {
                        l.SetGraphicsRootSignature(&p.root);
                    }
                }
            }
            self.host_roots[usize::from(compute)] = root;
            self.sent.begin(compute);
        }
        if gathering {
            // Its batch's replay sets it; none stands as set meanwhile.
            self.host_pipeline = Bound::default();
            list.used_pipeline_by(p.pso.as_raw() as usize, p.name);
            list.keep_pair(&p.pso, &p.root);
            return;
        }
        let next = if compute { Bound::new(p.pso.as_raw() as usize, None) } else { self.with_bias(p) };
        let (pipeline, bias) = self.host_pipeline.turn(next);
        if pipeline {
            // SAFETY: an open list and a live pipeline.
            unsafe { p.first_bind().run(|| l.SetPipelineState(&p.pso)) };
            list.used_pipeline_by(p.pso.as_raw() as usize, p.name);
            // The title may release the pipeline before it submits the list.
            list.keep_pair(&p.pso, &p.root);
        }
        if let Some(bias) = bias {
            bias.set(list.list9());
        }
    }

    /// Sends what `stage` takes. Whether the command can run; none: the other way has to.
    #[allow(clippy::too_many_arguments)]
    fn stage(
        &mut self,
        list: &HostList,
        at: &At,
        row: Option<&mut Row>,
        stage: &Stage,
        takes: &Takes,
        compute: bool,
        fresh: &Fresh,
        near: &mut builder::Near,
    ) -> Option<bool> {
        let (plan, hash) = (&stage.plan, stage.shader.hash.as_str());
        if plan.exposure {
            self.exposure_constants(plan, compute);
        }
        if stage.walks_listed {
            crate::rt::walks_bound(hash);
        }
        // Structures it picks from the view heap: kept for the list, or the dispatch is left out before the host side is ready.
        if stage.heap_structures && !crate::rt::heap_structures(list, hash) {
            return Some(false);
        }
        if takes.unbuilt {
            crate::rt::walks_unbuilt(hash);
        }
        let mut places = [None; TABLES];
        if takes.lists {
            STORES.set(takes.stores);
            if takes.seen {
                crate::ambient::binding(Some(hash));
            }
            let read = self.tables(list, at, row, plan, compute, takes.seen, &mut places);
            // (What a stage without stores names is not written; a root view says so itself.)
            STORES.set(true);
            if takes.seen {
                crate::ambient::binding(None);
            }
            read?;
        } else if !plan.table_used.is_empty() {
            self.sampler_tables(list, &plan.table_used, compute);
        }
        // Title memory by address: what the program finds it by.
        let memory = if plan.memory {
            let ready = match near.again(list, at.host, takes.stores_by_address) {
                Some(ready) => Some(ready),
                None => {
                    let ready = self.memory_ready(list, compute, takes.stores_by_address, &stage.translated().host.user_data);
                    near.keep(list, at.host, takes.stores_by_address, ready);
                    ready
                }
            };
            if ready.is_none() {
                once!("draw: dropped, its shader reads title memory by address and no view heap holds its views");
                return Some(false);
            }
            ready
        } else {
            None
        };
        if let Some((param, words)) = &takes.constants {
            let mut values = [0u32; WORDS];
            for (value, &word) in values.iter_mut().zip(words) {
                *value = match word {
                    Word::Writes { slot } => {
                        // (One the title did not set is empty. One set to memory with no copy would lose what is written.)
                        let address = self.root_at(slot, compute).filter(|&a| a != 0);
                        match self.root_uav_slot_in(list, (at.heap, at.host), address, takes.stores, Some(near)) {
                            Some((view, _, there)) if there || address.is_none() => view,
                            _ => {
                                once!(slot, address = format_args!("{address:x?}"), "root view: a program writes memory that has no copy; it is left out");
                                return Some(false);
                            }
                        }
                    }
                    word => self.word(list, word, &places, compute, fresh, memory.as_ref()),
                };
            }
            // SAFETY: an open list; as many values as the parameter has.
            unsafe { self.sent.constants(list, compute, *param, &values[..words.len()]) };
        }
        for &(slot, param) in &stage.root_cbvs {
            if !self.cbv(list, slot, param, compute, fresh) {
                return Some(false);
            }
        }
        // The instance arrays of the structures bound, from the same look.
        let mut arrays = [None; sites::RTAS_VIEWS as usize];
        for &(view, param) in &takes.views {
            let (kind, value) = match view {
                RootView::Tables if takes.lists => (Arg::Table, at.host.gpu_handle(self.arena_view(at.heap_key, at.host)?).ptr),
                RootView::Tables => continue,
                RootView::Strides => (Arg::Srv, self.heap_buffers(list)?),
                RootView::Shifts => (Arg::Srv, self.view_shifts(list)?),
                RootView::Memory => match &memory {
                    Some(m) => (Arg::Srv, m.directory),
                    None => continue,
                },
                RootView::Structure { k } => {
                    let title = plan.structure_user[usize::from(k)].and_then(|(slot, dword)| self.structure_view_address(compute, slot, dword));
                    let Some((gpu, array)) = crate::rt::structure(list, title, hash, k.into()) else { return Some(false) };
                    arrays[usize::from(k)] = Some(array);
                    (Arg::Srv, gpu)
                }
                RootView::Title { slot, biased } => {
                    let gpu = match self.srv(list, slot, compute, fresh) {
                        Some((address, seen)) => seen.bound(address, biased),
                        None => {
                            once!(slot, "root view: a shader reads one the title did not set");
                            None
                        }
                    };
                    if !root_srv_at(&mut self.sent, list, gpu, param, compute) {
                        return Some(false);
                    }
                    continue;
                }
            };
            // SAFETY: an open list; what the layer gives lives as long as the process, or the list holds it.
            unsafe { self.sent.set(list, compute, param, kind, value) };
        }
        for &(view, param) in &takes.writes {
            let gpu = match view {
                RootWrite::Title { slot } => {
                    let address = self.root_at(slot, compute);
                    if address.is_none() {
                        once!(slot, "root view: a shader writes through one the title did not set");
                    }
                    let Some((_, handle, _)) = self.root_uav_slot_in(list, (at.heap, at.host), address, takes.stores, Some(near)) else {
                        return Some(false);
                    };
                    // SAFETY: an open list; the slot is in the bound view heap.
                    unsafe { self.sent.set(list, compute, param, Arg::Table, handle) };
                    continue;
                }
                RootWrite::MeshIndices => crate::meshrecords::indices().map(|ix| ix.gpu),
                // (Outside a batch the place is always 0.)
                RootWrite::MeshPlace => crate::indirect::mesh_place(None),
                RootWrite::MeshRecords => crate::meshrecords::records().map(|r| r.gpu),
                RootWrite::Positions => crate::rt::pool(),
                RootWrite::Instances { k } => arrays.get(usize::from(k)).copied().flatten(),
                RootWrite::Counters => crate::rt::counters(),
                RootWrite::Faults => match &memory {
                    Some(m) => Some(m.faults),
                    None => continue,
                },
            };
            let Some(gpu) = gpu else {
                once!(?view, "draw: left out, its shader writes a buffer of the layer's that is not there");
                return Some(false);
            };
            // SAFETY: an open list; the buffer lives as long as the process, or the list holds it.
            unsafe { self.sent.set(list, compute, param, Arg::Uav, gpu) };
        }
        Some(true)
    }

    fn root_at(&self, slot: u8, compute: bool) -> Option<u64> {
        match self.roots_ref(compute).get(usize::from(slot)) {
            Some(&Root::View(address, _)) => Some(address),
            _ => None,
        }
    }

    #[inline]
    fn word(
        &mut self,
        list: &HostList,
        word: Word,
        places: &[Option<u32>; TABLES],
        compute: bool,
        fresh: &Fresh,
        memory: Option<&crate::memory::Ready>,
    ) -> u32 {
        match word {
            Word::Constant { slot, dword } => match self.roots_ref(compute).get(usize::from(slot)) {
                Some(Root::Constants(c)) => c.get(dword as usize).copied().unwrap_or(0),
                _ => self.user_value(compute, slot, RootType::Constants, dword),
            },
            Word::Table { at, slot } => places[usize::from(at)].unwrap_or_else(|| self.user_value(compute, slot, RootType::Table, 0)),
            Word::Early { slot } => self.srv(list, slot, compute, fresh).map_or(0, |(_, s)| s.early()),
            Word::End { slot, biased } => self.srv(list, slot, compute, fresh).map_or(0, |(_, s)| s.end(biased)),
            Word::EarlyOf { slot } => {
                let roots = if compute { &self.compute } else { &self.graphics };
                view_bias(roots, &self.upload_blocks, slot, |a| self.memo.named(a, 1, Asker::ViewBias))
            }
            Word::EndOf { slot, biased } => {
                self.upload_placed(list, compute, slot);
                let roots = if compute { &self.compute } else { &self.graphics };
                view_end(roots, &self.upload_blocks, slot, biased, |a| self.memo.named(a, 1, Asker::ViewBias))
            }
            Word::QuadMask => self.quad_bits,
            // ([`State::stage`] has the first.)
            Word::Writes { .. } | Word::Zero => 0,
            Word::Asked { kind, slot, dword } => self.host_word(compute, kind, slot, dword, memory),
            Word::Title { root, slot, dword } => self.user_value(compute, slot, root, dword),
        }
    }

    /// The heaps, the pipeline and all that its programs take. Whether the command can run; none: the other way has to, from
    /// the first (what was sent is noted as sent). `row`: the recorder's, for tables that have to be found again.
    fn set_all(&mut self, list: &HostList, mut row: Option<&mut Row>, p: &HostPipeline, layout: &Layout, compute: bool) -> Option<bool> {
        // Before any address is looked up (`HostList::hold_copy`).
        list.names_pieces.begin();
        CAST_USE.with_borrow_mut(CastUse::clear);
        self.head(list, p, compute);
        let at = self.now(list)?;
        let (id, refreshes) = list.refresh_key();
        let fresh = [id, refreshes, staged::seq(), crate::frame::current(), crate::bufobj::opened()];
        // (Lent out: what follows needs the rest of the state.)
        let mut near = std::mem::take(&mut self.near);
        let mut ran = Some(true);
        for (stage, takes) in p.stages.iter().zip(&layout.stages) {
            ran = self.stage(list, &at, row.as_deref_mut(), stage, takes, compute, &fresh, &mut near);
            if ran != Some(true) {
                break;
            }
        }
        self.near = near;
        if ran == Some(false) {
            crate::slotsout::bound(false);
        }
        ran
    }

    /// Both ends of a mesh pipeline run as records are bound so, with the tables as the recorder filled them; the bind of all
    /// others where that cannot be.
    pub(super) fn bind_laid(&mut self, list: &HostList, p: &HostPipeline, compute: bool) -> bool {
        if on()
            && !self.shade.any()
            && let Some(layout) = p.native.get_or_init(|| Layout::of(p))
            && let Some(bound) = self.set_all(list, None, p, layout, compute)
        {
            return bound;
        }
        self.bind(list, p, compute)
    }

    /// The draws' root arguments and tables in the dispatches' place, and the other way round.
    pub(super) fn swap_native(&mut self) {
        self.own.swap(0, 1);
        self.native.own.swap(0, 1);
        self.native.srvs.swap(0, 1);
        self.native.cbvs.swap(0, 1);
    }

    /// `work`, with the title's state as the recorder set it, straight to the host list: what became of it. None: it goes the other
    /// way, nothing of it recorded.
    pub(crate) fn record(&mut self, list: &HostList, row: &mut Row, work: Work) -> Option<Ran> {
        if !on() {
            return None;
        }
        match self.recorded(list, row, work) {
            Ok(ran) => {
                self.native.went(Went::Here);
                Some(ran)
            }
            Err(why) => {
                self.native.went(why);
                None
            }
        }
    }

    fn recorded(&mut self, list: &HostList, row: &mut Row, work: Work) -> Result<Ran, Went> {
        let this = self.pipeline as This;
        let p = crate::pipeline::host_pipeline(this).ok_or(Went::Pipeline)?;
        let layout = p.native.get_or_init(|| Layout::of(p)).as_ref().ok_or(Went::Pipeline)?;
        let (compute, mesh, direct) = match work {
            Work::Vertices { .. } | Work::Indices { .. } => (false, false, true),
            Work::Groups(_) => (false, true, true),
            Work::Dispatch(_) => (true, false, true),
            Work::Arguments { kind, .. } => (!kind.draws(), p.mesh, false),
        };
        if p.compute != compute || p.mesh != mesh || self.shade.any() {
            return Err(Went::Pipeline);
        }
        if crate::pipeline::is_skipped(this) || compute && crate::pipeline::is_builder(this) || !direct && crate::slotsout::rests() {
            return Ok(Ran::Dropped);
        }
        if p.records.is_some() {
            return self.records(list, p, work);
        }
        if !self.deferred.is_empty() {
            self.flush_mesh(list);
        }
        // (A mask that leaves no pixel: nothing of the draw exists.)
        if !compute && self.masked_out() {
            return Ok(Ran::Nothing);
        }
        let hash = p.stages.first().map_or("", |s| s.shader.hash.as_str());
        if compute {
            return self.dispatched(list, row, (p, layout, hash), work);
        }
        let arguments = match work {
            Work::Arguments { signature, buffer, offset, .. } => match self.arguments(list, p, layout, (signature, buffer, offset))? {
                Some(arguments) => Some(arguments),
                None => return Ok(Ran::Dropped),
            },
            _ => None,
        };
        let indexed = matches!(work, Work::Indices { .. }) || arguments.as_ref().is_some_and(|a| a.kind == INDEXED);
        // Rectangles are completed by the pipeline's geometry stage, or made here of the vertices of a plain draw.
        let mut made = None;
        if self.topology == RECTANGLES && !p.rects {
            match work {
                Work::Vertices { vertices, first, .. } => made = Some((vertices, first)),
                // (Their count is the card's: the first triangle, where no vertex is read.)
                Work::Arguments { .. } if !indexed && !p.inputs.iter().any(|e| !e.per_instance) => {
                    once!("rectangles: indirect ones without vertex inputs drawn as their first triangle");
                }
                _ => {
                    once!("rectangles: indexed ones not drawn");
                    return Ok(Ran::Dropped);
                }
            }
        }
        // The picture ahead of the title's interface (`crate::hudless`, `crate::fgbars`).
        if direct && !mesh && (crate::hudless::wanted() || crate::fgbars::wanted()) {
            self.before_shown_target(list, matches!(work, Work::Vertices { vertices: 3, instances: 1, .. }));
        }
        // A mirror's picture about to be shaded.
        if p.mirror && crate::screenprobes::mirrorroom::on() {
            let views = self.table_views(p, false);
            crate::screenprobes::mirrorroom::mirror(list, self, &views);
        }
        let (drawn, layout) = match self.quad_mask {
            Some(_) => {
                let v = self.quad_pipeline(p);
                (v, v.native.get_or_init(|| Layout::of(v)).as_ref().ok_or(Went::Pipeline)?)
            }
            None => (p, layout),
        };
        if !self.set_all(list, Some(row), drawn, layout, false).ok_or(Went::Table)? || !self.input_buffers(list, drawn.slots, indexed) {
            return Ok(Ran::Dropped);
        }
        self.targets_used(list);
        // (A slot may have been missing since the first look.)
        if !direct && crate::slotsout::rests() {
            return Ok(Ran::Dropped);
        }
        let work = match (work, made) {
            (Work::Vertices { instances, .. }, Some((vertices, first))) => {
                let made = self.rectangles(list, vertices, first);
                // (They have vertex buffers of their own.)
                self.input_vertex = None;
                if !made {
                    return Ok(Ran::Dropped);
                }
                Work::Vertices { vertices: vertices / 3 * 6, instances, first: 0 }
            }
            _ => work,
        };
        if let Work::Vertices { vertices, first, .. } = work
            && crate::portals::on()
        {
            self.portal_drawn(list, vertices, first);
        }
        list.note_program(|| self.program_text("native"));
        self.call(list, p, work, arguments);
        list.counts.drew();
        if !direct && crate::screenprobes::score_on() && p.stages.iter().any(|s| s.shader.hash == crate::screenprobes::SCORE_LIT_PROGRAM) {
            crate::screenprobes::score_drawn(self.targets.first().copied());
        }
        Ok(Ran::Recorded)
    }

    /// A dispatch, with what the layer does of its own around it.
    fn dispatched(&mut self, list: &HostList, row: &mut Row, (p, layout, hash): (&HostPipeline, &Layout, &str), work: Work) -> Result<Ran, Went> {
        let arguments = match work {
            Work::Arguments { signature, buffer, offset, .. } => match self.arguments(list, p, layout, (signature, buffer, offset))? {
                Some(arguments) => Some(arguments),
                None => return Ok(Ran::Dropped),
            },
            _ => None,
        };
        let around = layout.around;
        let mut resolves = false;
        if around {
            if arguments.is_some() {
                self.ahead_of_indirect(list, p);
            } else if crate::screenprobes::raycap::before(hash) {
                let views = self.table_views(p, true);
                crate::screenprobes::raycap::capped(list, self, &views);
            }
            resolves = self.light_put_back(list, p);
        }
        let bound = self.set_all(list, Some(&mut *row), p, layout, true).ok_or(Went::Table)?;
        if crate::pipeline::builds_trees(self.pipeline as This) {
            crate::trees::stage(bound, || crate::pipeline::programs(self.pipeline as This));
        }
        if !bound || arguments.is_some() && crate::slotsout::rests() {
            return Ok(Ran::Dropped);
        }
        if around {
            self.note_bound(p);
            if let Work::Dispatch(groups) = work
                && let Some(ran) = self.stands_in(list, row, (p, layout, hash), groups)
            {
                return Ok(ran);
            }
        }
        list.note_program(|| self.program_text("native"));
        if let Some(a) = &arguments
            && hash == crate::indirect::SIZES_OF
            && crate::indirect::sizes_kept()
        {
            let views = self.table_views(p, true);
            let counters = crate::indirect::counters_in(&views).and_then(crate::descriptor::host::buffer_copy);
            let counters = counters.as_ref().filter(|(_, _, len)| *len >= 32).map(|(copy, at, _)| (&copy.buffer, copy.offset(*at)));
            crate::indirect::keep_sizes(list, (&a.buffer, a.at), counters);
        }
        let place = arguments.as_ref().filter(|_| around).map(|a| (a.buffer.clone(), a.at));
        self.call(list, p, work, arguments);
        list.counts.dispatched();
        if around {
            order_after_dispatch(list, p);
            self.behind_dispatch(list, p, resolves, place.as_ref().map(|(buffer, at)| (buffer, *at)));
        }
        Ok(Ran::Recorded)
    }

    /// What takes the place of a dispatch that is bound, if something does.
    fn stands_in(&mut self, list: &HostList, row: &mut Row, (p, layout, hash): (&HostPipeline, &Layout, &str), groups: [u32; 3]) -> Option<Ran> {
        // Written by our own pass (`crate::screenprobes`).
        if crate::screenprobes::replaced(hash)
            && let Some(stage) = p.stages.first()
        {
            let views = self.shared_too(p, stage);
            match crate::screenprobes::dispatched(list, self, hash, &views) {
                crate::screenprobes::Done::Written => return Some(Ran::Nothing),
                // (Our own bindings went over the title's.)
                crate::screenprobes::Done::Fed if self.set_all(list, Some(row), p, layout, true) != Some(true) => {
                    crate::screenprobes::unfed(list, self, hash, &views);
                    return Some(Ran::Nothing);
                }
                _ => {}
            }
        }
        // The tone curve's table, already baked from these inputs.
        if crate::spared::bakes(hash) && crate::spared::baked(&self.table_views(p, true), groups) {
            return Some(Ran::Nothing);
        }
        // The depth at the picture's size, which nothing is seen to read.
        if crate::upscaledepth::leaves_out(hash)
            && let Some((copy, twin)) = crate::upscaledepth::target(&self.table_views(p, true))
        {
            list.leave_upscale(copy, twin);
            return Some(Ran::Nothing);
        }
        None
    }

    /// A mesh draw whose program runs as a compute pass that writes records, drawn after it (`crate::meshrecords`).
    fn records(&mut self, list: &HostList, p: &HostPipeline, work: Work) -> Result<Ran, Went> {
        if self.masked_out() {
            return Ok(Ran::Nothing);
        }
        let ran = match work {
            // Into the batch, but inside an occlusion query.
            Work::Groups(groups) if !list.queries().open() && self.defer_direct_mesh(list, groups) => true,
            Work::Groups(groups) => {
                crate::meshsteps::reason(crate::meshsteps::Ctr::R_DIRECT);
                self.flush_mesh(list);
                self.dispatch_mesh_records(list, groups.min(crate::indirect::PART))
            }
            Work::Arguments { signature, buffer, offset, .. } => match self.record_of(list, p, (signature, buffer, offset)) {
                Some((copy, at, MESH, stride)) => self.mesh_records_indirect(list, (&copy.buffer, at), None, stride, 1),
                _ => false,
            },
            _ => return Err(Went::Pipeline),
        };
        if ran {
            list.counts.drew();
        }
        Ok(if ran { Ran::Recorded } else { Ran::Dropped })
    }

    /// The copy of the title's one command in `buffer`, `offset` bytes in: the copy, how far into it, the command's kind and
    /// its bytes. None: it cannot be run with pipeline `p`.
    fn record_of(&mut self, list: &HostList, p: &HostPipeline, (signature, buffer, offset): (u64, u64, u64)) -> Option<(Arc<crate::shadow::Shadow>, u64, u32, u32)> {
        let (stride, [[kind, ..]]) = crate::signature::layout(signature as This)? else { return None };
        let (start, _) = crate::resource::buffer_bytes(buffer as This)?;
        // (A signature of a dispatch alone has a number of its own.)
        let kind = if *kind == 105 { DISPATCH } else { *kind };
        let fits = match kind {
            DRAW | INDEXED => !p.compute && !p.mesh,
            MESH => p.mesh,
            DISPATCH => p.compute,
            _ => false,
        };
        let address = start as u64 + offset;
        let copy = self.memo.find(address, stride.into(), Asker::Indirect).filter(|_| fits)?;
        copy.refresh(list, address, stride.into(), Ask::sized(Who::Indirect, stride.into()));
        let at = copy.offset(address);
        Some((copy, at, kind, stride))
    }

    /// The title's one command, as the host runs it: where it lies in the title's buffer, or bounded or in parts in memory of
    /// the list's. None: it is left out.
    fn arguments(&mut self, list: &HostList, p: &HostPipeline, layout: &Layout, title: (u64, u64, u64)) -> Result<Option<Arguments>, Went> {
        let Some((copy, at, kind, stride)) = self.record_of(list, p, title) else { return Ok(None) };
        let hash = p.stages.first().map_or("-", |s| s.shader.hash.as_str());
        let signature = host_signature(kind, stride).ok_or(Went::Arguments)?;
        let plain = Arguments { kind, signature, buffer: copy.buffer.clone(), at, parts: 1 };
        let parts = if layout.parts { crate::indirect::parts_of(hash, crate::dlss::rendered) } else { 1 };
        let bounded = if parts > 1 {
            let signature = host_signature(DISPATCH, crate::indirect::PART_BYTES as u32).ok_or(Went::Arguments)?;
            crate::indirect::bound_split(list, (&copy.buffer, at), parts).map(|(buffer, at)| Arguments { kind, signature, buffer, at, parts })
        } else {
            let alone = layout.alone.or_else(|| crate::indirect::unsure(kind == DISPATCH)).filter(|_| kind != MESH);
            if alone.is_none() && (kind == MESH || !crate::indirect::clamp_all()) {
                return Ok(Some(plain));
            }
            // Their records as they are, for the report of a lost card.
            if alone.is_some()
                && let Some(which) = crate::indirect::looked(p.stages.iter().map(|s| s.shader.hash.as_str()))
            {
                crate::indirect::keep_record(list, which, (&copy.buffer, at), if kind == DISPATCH { 3 } else { 4 });
            }
            let (src, spec) = ((&copy.buffer, at), (kind, stride, 1));
            let bounded = match alone {
                Some(of) => crate::indirect::bound_alone(list, src, None, spec, of),
                None => crate::indirect::bound(list, src, None, spec),
            };
            match bounded {
                Ok((buffer, at)) => Some(Arguments { buffer, at, ..plain }),
                Err(why) => {
                    crate::indirect::not_bounded(why, hash);
                    None
                }
            }
        };
        // (What bounds them bound a pipeline and a root signature of its own.)
        self.host_pipeline = Bound::default();
        self.host_roots[1] = 0;
        Ok(bounded)
    }

    /// The host's call.
    fn call(&mut self, list: &HostList, p: &HostPipeline, work: Work, arguments: Option<Arguments>) {
        const MOST: u32 = crate::indirect::PART;
        let l = list.list();
        // SAFETY: an open list with everything set; the arguments' copy is held by the list, their signature for the run.
        unsafe {
            match work {
                Work::Vertices { vertices, instances, first } => l.DrawInstanced(vertices, instances, first, 0),
                Work::Indices { indices, instances, first, base } => l.DrawIndexedInstanced(indices, instances, first, base, 0),
                Work::Groups(groups) => {
                    if groups > MOST {
                        once!(groups, "a mesh dispatch over 65,535 groups is cut to 65,535");
                    }
                    list.list7().DispatchMesh(groups.min(MOST), 1, 1);
                }
                Work::Dispatch(groups) => {
                    let base = group_base(p);
                    let ([x, y, z], cut) = clamp_direct_dispatch(groups, base.is_some());
                    if cut {
                        once!(?groups, pipeline = %p.name, "dispatch: more than 65,535 groups in a dimension, past D3D12's limit, cut to 65,535");
                    }
                    match base {
                        // More than the host runs in one dimension: in parts.
                        Some((param, dword)) if x > MOST => {
                            let mut from = 0;
                            while from < x {
                                l.SetComputeRoot32BitConstant(param, from, dword);
                                l.Dispatch((x - from).min(MOST), y, z);
                                from += MOST;
                            }
                            l.SetComputeRoot32BitConstant(param, 0, dword);
                            self.sent.forget(true, param);
                        }
                        _ => l.Dispatch(x, y, z),
                    }
                }
                Work::Arguments { .. } => {
                    let Some(a) = arguments else { return };
                    match group_base(p).filter(|_| a.parts > 1) {
                        Some((param, dword)) => {
                            for part in 0..a.parts {
                                l.SetComputeRoot32BitConstant(param, part * MOST, dword);
                                l.ExecuteIndirect(a.signature, 1, &a.buffer, a.at + u64::from(part) * crate::indirect::PART_BYTES, None, 0);
                            }
                            l.SetComputeRoot32BitConstant(param, 0, dword);
                            self.sent.forget(true, param);
                        }
                        None => l.ExecuteIndirect(a.signature, 1, &a.buffer, a.at, None, 0),
                    }
                }
            }
        }
    }
}

const DRAW: u32 = 0;
const INDEXED: u32 = 1;
const DISPATCH: u32 = 2;
const MESH: u32 = 10;

struct Arguments {
    kind: u32,
    signature: &'static ID3D12CommandSignature,
    /// (The list holds it.)
    buffer: ID3D12Resource,
    at: u64,
    /// Those of a dispatch lie one behind the other.
    parts: u32,
}

#[cfg(test)]
impl State {
    /// Where a draw's stage with `plan` finds the words of its one table, and how many: its work done.
    pub(super) fn table_for_test(&mut self, list: &HostList, row: &mut Row, plan: &Plan) -> Option<(u32, usize)> {
        let at = self.now(list)?;
        let mut places = [None; TABLES];
        self.tables(list, &at, Some(row), plan, false, false, &mut places)?;
        let len = self.native.own[0].iter().find(|f| f.turn == at.turn && Some(f.offset.wrapping_mul(32)) == places[0])?.len;
        Some((places[0]? / 32, len as usize))
    }
}

/// An entry's word as found.
struct FoundWord {
    word: u32,
    /// It is the word of the slot's record for as long as nothing moved.
    stays: bool,
    /// Its view asks something of the list.
    work: bool,
}

fn whole_of(record: &[u64; 4]) -> Option<crate::descriptor::Record> {
    crate::descriptor::staged_of(record)
}

/// `view`, at a slot of the list's own, is entry `k` of `f`.
fn own_view(f: &mut Filled, view: View, kind: ResourceType, k: u16) {
    f.duties.push(Duty { at: k, kind, place: NOWHERE, of: 0, asks: Asks::Own(f.views.len() as u16), done: None });
    f.views.push(view);
}

/// What a use of `taken` as `kind` asks of the list; none: nothing.
fn asks(taken: Taken, kind: ResourceType) -> Option<Asks> {
    if taken.settled() || staged::of_nothing(taken.view()) {
        return None;
    }
    let Some(t) = taken.texture() else { return Some(Asks::View(taken)) };
    let side = &t.side;
    if side.cast || side.alias.is_some() || side.twin.is_some() {
        return Some(Asks::View(taken));
    }
    let copy = side.copy.as_ref().map(std::ptr::from_ref);
    match (t.placed.as_ref().unwrap_or(taken.view()), kind) {
        (&View::Shader(texture, _), ResourceType::Srv) => copy.map(|copy| Asks::Reads { texture, copy }),
        (&View::Unordered(texture, ..), ResourceType::Uav) => copy.map(|copy| Asks::Writes { texture, copy }),
        // (A view of another kind than its layout says: noted by nothing.)
        _ => None,
    }
}

/// The count that work which `lasts` so long stands until.
#[inline]
fn count_of(list: &HostList, lasts: Lasts) -> u64 {
    match lasts {
        Lasts::Counts => list.refresh_key().1,
        Lasts::Textures => list.texture_writes(),
        Lasts::Opening => crate::bufobj::opened(),
        Lasts::List => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_shader::emit::{SLOT_MEMORY, USER_VIEW_BIAS, USER_VIEW_END, UserData};

    fn stage(srvs: &[u8], uavs: &[u8], words: &[(RootType, u8, u32)]) -> Stage {
        let mut host = Stage::nothing_for_test();
        (host.root_srvs, host.root_uavs) = (srvs.to_vec(), uavs.to_vec());
        host.user_data = words.iter().zip(0..).map(|(&(root, slot, dword), index)| UserData { index, root, slot, dword }).collect();
        Stage::of_host_for_test(host, true, false)
    }

    /// Every dword of a stage's constants comes from where the bind of all others takes it: a view's early bytes from the look
    /// at the view where the stage reads it as one, else from a look of their own.
    #[test]
    fn a_stage_is_laid_out_once() {
        let (early, end) = (RootType::Other(USER_VIEW_BIAS), RootType::Other(USER_VIEW_END));
        let s = stage(&[4], &[5], &[(RootType::Constants, 2, 1), (early, 4, 0), (end, 4, 0), (early, 5, 0), (RootType::Other(USER_GROUP_BASE), 0, 0)]);
        let t = takes(&s).unwrap();
        let words = [
            Word::Constant { slot: 2, dword: 1 },
            Word::Early { slot: 4 },
            Word::End { slot: 4, biased: true },
            Word::EarlyOf { slot: 5 },
            Word::Zero,
        ];
        assert_eq!(t.constants.as_ref().map(|(param, w)| (*param, &w[..])), Some((2, &words[..])));
        assert_eq!(&t.views[..], [(RootView::Title { slot: 4, biased: true }, 0)]);
        assert!(t.stores && !t.lists);
    }

    #[test]
    fn what_the_layer_gives_a_stage_is_laid_out_too() {
        // (As the title's structure builder: memory by address, and views it takes by their number in the heap.)
        let t = takes(&stage(&[SLOT_MEMORY, 3], &[SLOT_FAULTS, 6], &[(RootType::Other(USER_ROOT_VIEW), 1, 0)])).unwrap();
        assert_eq!(t.views[..].iter().map(|v| v.0).collect::<Vec<_>>(), [RootView::Memory, RootView::Title { slot: 3, biased: false }]);
        assert_eq!(t.writes[..].iter().map(|v| v.0).collect::<Vec<_>>(), [RootWrite::Faults, RootWrite::Title { slot: 6 }]);
        assert_eq!(t.constants.unwrap().1[..], [Word::Writes { slot: 1 }]);
    }

    #[test]
    fn programs_the_layer_has_work_of_its_own_for_are_known() {
        for hash in [crate::barriers::WINDOW_CULLING, crate::swrtworld::ROOMS, crate::spared::BAKE, crate::upscaledepth::PROGRAM, "940c2635dc1312f4"] {
            assert!(ours(hash), "{hash}");
        }
        assert!(!ours("0123456789abcdef") && !ours(crate::screenprobes::SCORE_LIT_PROGRAM));
    }

    #[test]
    fn a_turn_ends_what_was_found_in_it() {
        let mut on = OnState { turn: 7, ..Default::default() };
        on.own[1][2].turn = 7;
        on.own[1][2].note_bytes(70);
        assert_eq!(on.own[1][2].bytes, [0, 1 << 6]);
        on.lasting.push(Filled { turn: 7, ..Default::default() });
        on.lasting_at.insert(0x40, 0);
        on.clear();
        assert!(on.turn == 0 && on.own[1][2].turn == 0 && on.lasting.is_empty() && on.lasting_at.is_empty());
    }
}

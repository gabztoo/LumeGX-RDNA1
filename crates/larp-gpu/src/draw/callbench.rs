//! One whole draw call, from the title's flush to the host's draw, in the real list and state on Windows' software
//! device, in three forms: as in play; through a row of fixed size that the title's list calls fill (`flat::row`); and
//! through the same row filled from the title's context by its marks of what changed, without its flush and table fill.
//!
//! The calls are those of captured frames, list by list: which table lies where, whose fill it is, what each stage reads
//! of it, root views, constants, pipelines. They are read from a file (`LARP_BENCH_DRAWS`, a line each: pipelines `P`,
//! lists `L`, draws `D`, tables `T`), which is no part of the source. Without it both tests pass and say so.
//! `LARP_BENCH_KIND=mesh`: they are mesh dispatches, else indexed draws.
//! `LARP_WARP=1 LARP_BENCH_DRAWS=... cargo test --release -p larp-gpu --lib draw::callbench -- --ignored --test-threads=1 --nocapture`

use super::flat::row::{self, CallRow, Context, RowPlan, StagePlan, Word};
use super::flatbench::{Bench, FED, bench_of, bits, constant, placed_buffer, views};
use super::*;
use crate::callparts::{self as parts, Gave, PARTS, Part, part};
use crate::descriptor::stage;
use crate::pipeline::host::Stage;
use crate::tabledirect as td;
use crate::tablefill;
use larp_shader::emit::{SLOT_TABLES, USER_VIEW_END, UserData};
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

const THREADS: usize = 6;
/// Records of the ring a thread fills its tables in.
const RING: u32 = 1 << 16;
const LASTING: u32 = 1 << 15;
/// Title memory with a copy of its own the root views lie in: not of the fed heap, so each is looked up by address.
const VIEWED: (u64, u64) = (0x00e6_0000_0000, 1 << 26);

/// What no capture says, for a low and a high answer.
#[derive(Clone, Copy, Debug)]
struct Guess {
    /// Entries a layout names that no stage reads, of 100 tables.
    unread: u32,
    /// Constants outside the fed heap beside those captured, of 100 tables: a slot of the list's own each.
    own: u32,
    /// Placed views asked about at every bind, of 100.
    every: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
struct Entry {
    at: u32,
    class: u32,
    kind: u8,
    object: u32,
}

struct ShapeStage {
    slots: Vec<u32>,
    /// Slot, entry, class.
    reads: Vec<(u32, u32, u32)>,
    views: Vec<u32>,
    words: u32,
}

struct Drawn {
    shape: usize,
    rects: u32,
    tables: Vec<(u32, u64)>,
    views: Vec<(u32, u64)>,
    words: Vec<u32>,
}

struct Sheet {
    shapes: Vec<Vec<ShapeStage>>,
    /// Whether it lasts, and what it holds.
    tables: HashMap<u64, (bool, Vec<Entry>)>,
    lists: Vec<Vec<Drawn>>,
}

fn class_of(c: &str) -> u32 {
    match c {
        "S" => tablefill::SRV,
        "U" => tablefill::UAV,
        _ => tablefill::CBV,
    }
}

fn sheet() -> Option<Sheet> {
    let path = std::env::var_os("LARP_BENCH_DRAWS")?;
    let text = std::fs::read_to_string(path).expect("the draws' file");
    let mut sheet = Sheet { shapes: Vec::new(), tables: HashMap::new(), lists: Vec::new() };
    fn n(w: &mut std::str::SplitWhitespace<'_>) -> u32 {
        w.next().unwrap().parse().unwrap()
    }
    fn pair<'a>(w: &mut std::str::SplitWhitespace<'a>) -> (u32, &'a str) {
        let (a, b) = w.next().unwrap().split_once(':').unwrap();
        (a.parse().unwrap(), b)
    }
    for line in text.lines() {
        let w = &mut line.split_whitespace();
        match w.next().unwrap() {
            "L" => sheet.lists.push(Vec::new()),
            "P" => {
                assert_eq!(n(w) as usize, sheet.shapes.len());
                let stages = (0..n(w))
                    .map(|_| {
                        assert_eq!(w.next(), Some("S"));
                        let slots = (0..n(w)).map(|_| n(w)).collect();
                        let views = (0..n(w)).map(|_| n(w)).collect();
                        let words = n(w);
                        let reads = (0..n(w))
                            .map(|_| {
                                let t: Vec<&str> = w.next().unwrap().split(':').collect();
                                (t[0].parse().unwrap(), t[1].parse().unwrap(), class_of(t[2]))
                            })
                            .collect();
                        ShapeStage { slots, reads, views, words }
                    })
                    .collect();
                sheet.shapes.push(stages);
            }
            "D" => {
                let (shape, rects) = (n(w) as usize, n(w));
                let tables = (0..n(w)).map(|_| pair(w)).map(|(s, t)| (s, t.parse().unwrap())).collect();
                let views = (0..n(w)).map(|_| pair(w)).map(|(s, a)| (s, u64::from_str_radix(a, 16).unwrap())).collect();
                let words = w.map(|v| u64::from_str_radix(v, 16).unwrap() as u32).collect();
                sheet.lists.last_mut().unwrap().push(Drawn { shape, rects, tables, views, words });
            }
            "T" => {
                let (id, lasting) = (w.next().unwrap().parse().unwrap(), w.next() == Some("L"));
                let entries = w
                    .map(|t| {
                        let t: Vec<&str> = t.split(':').collect();
                        Entry { at: t[0].parse().unwrap(), class: class_of(t[1]), kind: t[2].as_bytes()[0], object: t[3].parse().unwrap() }
                    })
                    .collect();
                sheet.tables.insert(id, (lasting, entries));
            }
            other => panic!("{other}"),
        }
    }
    sheet.lists.retain(|l| !l.is_empty());
    Some(sheet)
}

/// A number made of `n`, the same each time.
fn mixed(n: u64) -> u64 {
    let n = (n ^ n >> 31).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (n ^ n >> 29).wrapping_mul(0xBF58_476D_1CE4_E5B9) >> 8
}

/// An object of the title's: a view names its record at 0x18, a block of constants at 0x38.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Object([u64; 8]);

fn object_of(record: u64) -> Object {
    Object([0, 0, 0, record, 0, 0, 0, record])
}

/// A layout as the title lays one out, and its entries.
struct Layout {
    words: Box<[u32]>,
    len: u32,
    entries: Vec<Entry>,
}

/// What the threads share: pipelines, lasting tables, lasting views.
struct Shared {
    b: Bench,
    pipelines: Vec<This>,
    plans: Vec<&'static RowPlan>,
    roots: Vec<ID3D12RootSignature>,
    psos: Vec<ID3D12PipelineState>,
    lasting: HashMap<u64, (u64, Layout)>,
    /// The context's slot of a class, root slot and entry.
    slots: HashMap<(u32, u32, u32), u32>,
    views: Vec<Object>,
    guess: Guess,
    mesh: bool,
}

// SAFETY: made once and read alone.
unsafe impl Sync for Shared {}

fn is_view(kind: u8) -> bool {
    matches!(kind, b'r' | b't' | b'p')
}

/// The record of a view that lasts, among those of the bench's.
fn view_record(object: u32, kind: u8, guess: Guess) -> &'static [u64; 4] {
    let v = views();
    let n = object as usize * 7 % 4096;
    if kind == b'r' {
        &v.entries[n]
    } else if mixed(u64::from(object)) % 100 < u64::from(guess.every) {
        &v.every[n]
    } else {
        &v.placed[n]
    }
}

/// The record of an object made for its draws.
fn made_record(object: u32, kind: u8, outside: u64) -> [u64; 4] {
    let fed = FED.0 + mixed(u64::from(object)) % 0x3f_0000 * 256;
    match kind {
        b'b' => placed_buffer(false, true, fed, 256),
        b'h' => constant(fed, 256),
        b'o' => constant(outside + u64::from(object % 64) * 256, 256),
        b'n' => constant(0, 0),
        _ => [0; 4],
    }
}

fn layout(entries: &[Entry], slots: &mut HashMap<(u32, u32, u32), u32>, root: u32) -> Layout {
    let len = entries.iter().map(|e| e.at + 1).max().unwrap_or(1);
    let mut words = vec![0u32; 6 + entries.len()];
    words[2] = len;
    let mut sorted = Vec::new();
    for (class, byte) in [(tablefill::SRV, 11), (tablefill::UAV, 13), (tablefill::CBV, 15)] {
        let run: Vec<&Entry> = entries.iter().filter(|e| e.class == class).collect();
        assert!(run.len() < 256);
        words[byte / 4] |= (run.len() as u32) << (byte % 4 * 8);
        for e in run {
            let next = slots.keys().filter(|k| k.0 == class).count() as u32;
            let slot = *slots.entry((class, root, e.at)).or_insert(next);
            words[6 + sorted.len()] = e.at << 16 | slot;
            sorted.push(*e);
        }
    }
    Layout { words: words.into(), len, entries: sorted }
}

/// The entries of a table with those no capture shows (`object` of no number; `R`: a view that lasts).
fn with_guesses(entries: &[Entry], guess: Guess) -> Vec<Entry> {
    let mut all = entries.to_vec();
    let of = entries.iter().fold(entries.len() as u64, |h, e| mixed(h ^ u64::from(e.at) << 8 ^ u64::from(e.class)));
    let about = |per100: u32, h: u64| per100 / 100 + u32::from(h % 100 < u64::from(per100 % 100));
    let mut at = entries.iter().map(|e| e.at + 1).max().unwrap_or(0);
    for k in 0..about(guess.unread, of) {
        let kind = if mixed(of ^ u64::from(k)) % 3 < 2 { b'b' } else { b'R' };
        all.push(Entry { at, class: tablefill::SRV, kind, object: u32::MAX });
        at += 1;
    }
    for _ in 0..about(guess.own, mixed(of)) {
        all.push(Entry { at, class: tablefill::CBV, kind: b'o', object: u32::MAX });
        at += 1;
    }
    all
}

fn root_of(device: &ID3D12Device, params: &[(D3D12_ROOT_PARAMETER_TYPE, u32)]) -> ID3D12RootSignature {
    let range = |k: usize| D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: k as u32,
        RegisterSpace: 7,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let ranges: Vec<_> = (0..params.len()).map(range).collect();
    let made: Vec<_> = params
        .iter()
        .enumerate()
        .map(|(k, &(kind, n))| match kind {
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => crate::host::root_param_constants(k as u32, n),
            D3D12_ROOT_PARAMETER_TYPE_SRV => crate::host::root_param_descriptor(kind, k as u32),
            _ => D3D12_ROOT_PARAMETER {
                ParameterType: kind,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &ranges[k] },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        })
        .collect();
    crate::host::root_signature_from_params(device, &made).expect("a root signature")
}

/// The stages of a pipeline with their part of its row's plan; its root parameters.
fn stages_of(shape: &[ShapeStage]) -> (Vec<(Stage, StagePlan)>, Vec<(D3D12_ROOT_PARAMETER_TYPE, u32)>) {
    let mut params = Vec::new();
    let stages = shape
        .iter()
        .map(|of| {
            let mut param = |kind, n| {
                params.push((kind, n));
                params.len() as u32 - 1
            };
            let n = (of.slots.len() + of.views.len()) as u32 + of.words;
            // (As the layer's: no parameter for what a program does not read.)
            let words_param = if n == 0 { 0 } else { param(D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, n) };
            let mut srvs = Vec::new();
            let lists_param = if of.slots.is_empty() { u32::from(row::NO_PARAM) } else { param(D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, 1) };
            if !of.slots.is_empty() {
                srvs.push((SLOT_TABLES, lists_param));
            }
            srvs.extend(of.views.iter().map(|&v| (v as u8, param(D3D12_ROOT_PARAMETER_TYPE_SRV, 0))));
            let mut user = Vec::new();
            let mut words = [Word::Constant(0); row::WORDS];
            let mut word = |slot: u32, root, dword, from| {
                words[user.len()] = from;
                user.push(UserData { index: user.len() as u32, slot: slot as u8, root, dword });
            };
            of.slots.iter().for_each(|&s| word(s, RootType::Table, 0, Word::Table(s as u8)));
            of.views.iter().for_each(|&v| word(v, RootType::Other(USER_VIEW_END), 0, Word::End(v as u8)));
            (0..of.words).for_each(|k| word(row::CONSTANTS as u32, RootType::Constants, k, Word::Constant(k as u8)));
            let kind = |c: u32| match c {
                tablefill::SRV => ResourceType::Srv,
                tablefill::UAV => ResourceType::Uav,
                _ => ResourceType::Cbv,
            };
            let used = |&(slot, k, c): &(u32, u32, u32)| UsedResource {
                kind: kind(c),
                root: RootType::Table,
                table_offset_dwords: 8 * k,
                lower_bound: 0,
                stride: 0,
                dwords: 8,
                user_data: 0,
                slot: slot as u8,
            };
            let stage = Stage::of_tables_for_test(of.reads.iter().map(used).collect(), srvs.clone(), (user, words_param, n));
            let mut plan = StagePlan {
                plan: std::ptr::null(),
                tables: [(0, 0); row::TABLES],
                tables_n: stage.plan.tables.len() as u8,
                lists_param: lists_param as u8,
                words_param: words_param as u8,
                words_n: n as u8,
                words,
                views: [(0, 0); row::VIEWS],
                views_n: of.views.len() as u8,
            };
            for (k, t) in stage.plan.tables.iter().enumerate() {
                plan.tables[k] = (t.slot, k as u8);
            }
            for (to, &(slot, param)) in plan.views.iter_mut().zip(srvs.iter().filter(|v| v.0 != SLOT_TABLES)) {
                *to = (slot, param as u8);
            }
            (stage, plan)
        })
        .collect();
    (stages, params)
}

fn shared(sheet: &Sheet, guess: Guess) -> Shared {
    let b = bench_of(RING * (THREADS as u32 + 1) + LASTING);
    let device = &crate::host::host().unwrap().device;
    let (buffer, _) = crate::host::host().unwrap().upload_buffer(crate::hostmem::Pool::Bind, 65536).unwrap();
    crate::shadow::Shadow::known_for_test(&buffer, 0, VIEWED.0, VIEWED.1);
    let mesh = std::env::var("LARP_BENCH_KIND").is_ok_and(|k| k == "mesh");
    // (Root signatures of one form are one object, as the layer's are.)
    let mut known: HashMap<Vec<(i32, u32)>, ID3D12RootSignature> = HashMap::new();
    let (mut roots, mut made) = (Vec::new(), Vec::new());
    for shape in &sheet.shapes {
        let (stages, params) = stages_of(shape);
        let key = params.iter().map(|p| (p.0.0, p.1)).collect();
        roots.push(known.entry(key).or_insert_with(|| root_of(device, &params)).clone());
        made.push(stages);
    }
    let psos = crate::pipeline::host::draws_for_test(device, &roots, mesh);
    let (mut pipelines, mut plans) = (Vec::new(), Vec::new());
    for ((stages, root), pso) in made.into_iter().zip(&roots).zip(&psos) {
        let mut made = HostPipeline::for_test(false, pso, root, &[], None);
        made.mesh = mesh;
        let plan: &'static mut RowPlan = Box::leak(Box::new(RowPlan { stages: [stages[0].1; row::STAGES], stages_n: stages.len() }));
        made.stages = stages
            .into_iter()
            .enumerate()
            .map(|(k, (stage, of))| {
                plan.stages[k] = of;
                stage
            })
            .collect();
        let this = crate::pipeline::for_test(made, std::ptr::from_ref(plan) as usize);
        let host = crate::pipeline::host_pipeline(this).unwrap();
        for (to, from) in plan.stages.iter_mut().zip(&host.stages) {
            to.plan = &raw const from.plan;
        }
        pipelines.push(this);
        plans.push(&*plan);
    }
    // The lasting tables, in the heap behind the threads' rings.
    let mut at = b.start + u64::from(RING * (THREADS as u32 + 1)) * 32;
    let mut ids: Vec<_> = sheet.tables.iter().filter(|t| t.1.0).map(|t| *t.0).collect();
    ids.sort_unstable();
    let (mut lasting, mut objects) = (HashMap::new(), Vec::new());
    for id in ids {
        let of = layout(&sheet.tables[&id].1, &mut HashMap::new(), 0);
        for e in &of.entries {
            let record = if is_view(e.kind) { *view_record(e.object, e.kind, guess) } else { made_record(e.object, e.kind, b.outside) };
            // SAFETY: an entry of the bench's heap.
            unsafe { ((at + u64::from(e.at) * 32) as *mut [u64; 4]).write(record) };
        }
        objects.push(Box::leak(Box::new([of.words.as_ptr() as u64, at])).as_ptr() as usize);
        let len = u64::from(of.len);
        lasting.insert(id, (at, of));
        at += len * 32;
    }
    assert!(at <= b.start + u64::from(RING * (THREADS as u32 + 1) + LASTING) * 32);
    static MADE: u8 = 1;
    let objects: &'static [usize] = Box::leak(objects.into_boxed_slice());
    tablefill::persistent_tables(objects.as_ptr() as usize, objects.len(), &raw const MADE as usize, 0, 8);
    let all = || sheet.tables.values().flat_map(|t| &t.1);
    let mut views = vec![object_of(0); all().map(|e| e.object as usize + 1).max().unwrap_or(0)];
    for e in all().filter(|e| is_view(e.kind)) {
        views[e.object as usize] = object_of(std::ptr::from_ref(view_record(e.object, e.kind, guess)) as u64);
    }
    // (Every slot of the context gets its number once, for all threads.)
    let mut slots = HashMap::new();
    for &(root, id) in sheet.lists.iter().flatten().flat_map(|d| &d.tables) {
        if !sheet.tables[&id].0 {
            layout(&with_guesses(&sheet.tables[&id].1, guess), &mut slots, root);
        }
    }
    let most = |class| slots.keys().filter(|k| k.0 == class).count();
    assert!(most(tablefill::SRV) < 1800 && most(tablefill::UAV) < 880 && most(tablefill::CBV) < 400);
    Shared { b, pipelines, plans, roots, psos, lasting, slots, views, guess, mesh }
}

/// A call as the title's context and its program hold it at the draw.
struct Call {
    pipeline: This,
    shape: usize,
    /// The title's own marks ([`Context::ROOT_VIEWS`] and its like).
    marks: u64,
    /// By root slot: a filled one's layout and length, else a lasting one's address (layout 0); neither: no table.
    layout: [u64; row::TABLES],
    len: [u32; row::TABLES],
    lasting: [u64; row::TABLES],
    id: [u64; row::TABLES],
    view: [u64; row::VIEWS],
    views: u32,
    word: [u32; row::WORDS],
    words_n: u32,
    /// What the title put into its context for the call: place, object.
    bound: Vec<(u32, u64)>,
}

/// A thread's calls, the objects made for them, and its context.
struct Title {
    /// Each list's calls, and the objects made for it.
    lists: Vec<(Vec<Call>, Vec<u32>)>,
    layouts: Vec<Layout>,
    /// Whose addresses the calls hold.
    _objects: Vec<Object>,
    records: Vec<[u64; 4]>,
    /// By object: what its record is written as before each list.
    made: Vec<[u64; 4]>,
    context: Vec<u64>,
    ring: (u64, u32),
}

/// Records for the guessed entries: half bytes, half constants elsewhere.
const EXTRA: usize = 1024;

fn title(sheet: &Sheet, s: &Shared, thread: usize) -> Title {
    let most = s.views.len();
    let kinds: HashMap<u32, u8> = sheet.tables.values().flat_map(|t| &t.1).map(|e| (e.object, e.kind)).collect();
    let mut made: Vec<[u64; 4]> = (0..most as u32).map(|n| made_record(n, *kinds.get(&n).unwrap_or(&b'z'), s.b.outside)).collect();
    made.extend((0..EXTRA).map(|n| made_record((most + n) as u32, if n < EXTRA / 2 { b'b' } else { b'o' }, s.b.outside)));
    let records = made.clone();
    let objects: Vec<Object> = records.iter().map(|r| object_of(std::ptr::from_ref(r) as u64)).collect();
    let lasting: Vec<u64> = s.views.iter().filter(|v| v.0[3] != 0).map(|v| std::ptr::from_ref(v) as u64).collect();
    let mut layouts: Vec<Layout> = Vec::new();
    let mut known: HashMap<(u32, Vec<(u32, u32)>), usize> = HashMap::new();
    let mut slots = s.slots.clone();
    let mut extra = thread as u64;
    let mut lists = Vec::new();
    for l in &sheet.lists {
        let mut fresh = Vec::new();
        let mut calls: Vec<Call> = Vec::new();
        for d in l {
            let mut c = Call {
                pipeline: s.pipelines[d.shape],
                shape: d.shape,
                marks: 0,
                layout: [0; row::TABLES],
                len: [0; row::TABLES],
                lasting: [0; row::TABLES],
                id: [u64::MAX; row::TABLES],
                view: [0; row::VIEWS],
                views: 0,
                word: [0; row::WORDS],
                words_n: 0,
                bound: Vec::new(),
            };
            let was = calls.last();
            if d.rects & 1 != 0 {
                c.marks |= Context::VIEWPORT;
            }
            if d.rects & 2 != 0 {
                c.marks |= Context::SCISSOR;
            }
            if was.is_none_or(|w| w.shape != c.shape) {
                // (A new pipeline has the root arguments sent again.)
                c.marks |= Context::PIPELINE | Context::PROGRAMS | Context::ROOT_CONSTANTS;
            }
            for &(root, id) in &d.tables {
                let t = root as usize;
                c.id[t] = id;
                let new = was.is_none_or(|w| w.id[t] != id);
                if new {
                    c.marks |= 1 << t;
                }
                let (lasts, entries) = &sheet.tables[&id];
                if *lasts {
                    c.lasting[t] = s.lasting[&id].0;
                    continue;
                }
                let all = with_guesses(entries, s.guess);
                let shape = (root, all.iter().map(|e| (e.at, e.class)).collect::<Vec<_>>());
                let n = *known.entry(shape).or_insert_with(|| {
                    layouts.push(layout(&all, &mut slots, root));
                    layouts.len() - 1
                });
                (c.layout[t], c.len[t]) = (layouts[n].words.as_ptr() as u64, layouts[n].len);
                for e in all.iter().filter(|_| new) {
                    let base = match e.class {
                        tablefill::SRV => Context::VIEWS,
                        tablefill::UAV => Context::UNORDERED,
                        _ => Context::CONSTANTS,
                    };
                    let object = match e.kind {
                        b'z' => 0,
                        b'R' => {
                            extra += 1;
                            lasting[(mixed(extra) % lasting.len() as u64) as usize]
                        }
                        kind if is_view(kind) => std::ptr::from_ref(&s.views[e.object as usize]) as u64,
                        kind => {
                            let n = if e.object == u32::MAX {
                                extra += 1;
                                most + mixed(extra) as usize % (EXTRA / 2) + if kind == b'o' { EXTRA / 2 } else { 0 }
                            } else {
                                e.object as usize
                            };
                            fresh.push(n as u32);
                            std::ptr::from_ref(&objects[n]) as u64
                        }
                    };
                    c.bound.push((base as u32 + 8 * slots[&(e.class, root, e.at)], object));
                }
            }
            for &(v, address) in &d.views {
                c.view[v as usize] = VIEWED.0 + (address & (VIEWED.1 - 1) & !15);
                c.views |= 1 << v;
            }
            // (The title marks its root views at every draw, whether another or not.)
            if c.views != 0 {
                c.marks |= Context::ROOT_VIEWS;
            }
            // (Each stage names its dwords from the first on; those of the stage with most are the title's.)
            let mut at = 0;
            for stage in &sheet.shapes[d.shape] {
                let words = &d.words[at..at + stage.words as usize];
                at += words.len();
                if words.len() > c.words_n as usize {
                    c.word[..words.len()].copy_from_slice(words);
                    c.words_n = words.len() as u32;
                }
            }
            if c.words_n == 0 {
                c.marks &= !Context::ROOT_CONSTANTS;
            } else if was.is_none_or(|w| (w.word, w.words_n) != (c.word, c.words_n)) {
                c.marks |= Context::ROOT_CONSTANTS;
            }
            calls.push(c);
        }
        fresh.sort_unstable();
        fresh.dedup();
        lists.push((calls, fresh));
    }
    let ring = (s.b.start + thread as u64 * u64::from(RING) * 32, 0);
    Title { lists, layouts, _objects: objects, records, made, context: vec![0; Context::BYTES / 8], ring }
}

/// The title's fill of a table from its context.
#[inline(never)]
fn fill(context: Context, layout: u64, table: u64) {
    for (word, class) in super::flat::source::layout_words(layout) {
        let at = context.record(word, class);
        // SAFETY: a record of the bench's to an entry of this thread's ring.
        unsafe { ((table + (u64::from(word) >> 11 & 0x7FE0)) as *mut [u64; 4]).write_unaligned((at as *const [u64; 4]).read_unaligned()) };
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// The title putting objects and marks into its context: above the cut.
    Around,
    Today,
    Row,
    Ours,
    /// The host's calls alone, as today's way made them.
    Host,
}
const WAYS: [Way; 5] = [Way::Around, Way::Today, Way::Row, Way::Ours, Way::Host];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cold {
    Warm,
    /// Gone from the core's own caches when a list begins.
    Core,
    /// Views' objects, records and entries in memory alone.
    Memory,
}

/// A host call to be made again.
enum Op {
    Heaps,
    Root,
    Pipeline,
    Table(u32, u64),
    View(u32, u64),
    Words(u32, Vec<u32>, Option<(usize, usize)>),
    Index,
}

type SetPipeline = extern "system" fn(This, This);
type SetAddress = extern "system" fn(This, u32, u64);
type SetWords = extern "system" fn(This, u32, u32, *const u32, u32);
type SetViewports = extern "system" fn(This, u32, *const D3D12_VIEWPORT);
type SetScissors = extern "system" fn(This, u32, *const RECT);
type SetIndex = extern "system" fn(This, *const IndexView);
type DrawIndexed = extern "system" fn(This, u32, u32, u32, i32, u32);
type DrawMesh = extern "system" fn(This, u32, u32, u32);

/// The methods the title calls, by their slots.
#[derive(Clone, Copy)]
struct Methods {
    viewports: SetViewports,
    scissors: SetScissors,
    pipeline: SetPipeline,
    table: SetAddress,
    words: SetWords,
    view: SetAddress,
    index: SetIndex,
    indexed: DrawIndexed,
    mesh: DrawMesh,
}

fn methods() -> Methods {
    let f = std::hint::black_box(crate::list::newer_functions());
    // SAFETY: the slots' own types (`crate::list`).
    unsafe {
        use std::mem::transmute as of;
        Methods {
            viewports: of::<*const (), SetViewports>(f[21]),
            scissors: of::<*const (), SetScissors>(f[22]),
            pipeline: of::<*const (), SetPipeline>(f[25]),
            table: of::<*const (), SetAddress>(f[36]),
            words: of::<*const (), SetWords>(f[40]),
            view: of::<*const (), SetAddress>(f[44]),
            index: of::<*const (), SetIndex>(f[47]),
            indexed: of::<*const (), DrawIndexed>(f[13]),
            mesh: of::<*const (), DrawMesh>(f[129]),
        }
    }
}

/// The row's own, called as the title would: through pointers.
#[derive(Clone, Copy)]
struct RowMethods {
    pipeline: extern "system" fn(&mut CallRow, This),
    table: extern "system" fn(&mut CallRow, u32, u64),
    view: extern "system" fn(&mut CallRow, u32, u64),
    words: extern "system" fn(&mut CallRow, u32, u32, *const u32, u32),
}

const AREAS: [D3D12_VIEWPORT; 2] = [
    D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: 64.0, Height: 64.0, MinDepth: 0.0, MaxDepth: 1.0 },
    D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: 32.0, Height: 64.0, MinDepth: 0.0, MaxDepth: 1.0 },
];
const CUTS: [RECT; 2] = [RECT { left: 0, top: 0, right: 64, bottom: 64 }, RECT { left: 0, top: 0, right: 32, bottom: 64 }];

fn flush(at: u64) {
    // SAFETY: an address of the bench's or of a table that lives as long as the process.
    unsafe { std::arch::x86_64::_mm_clflush(at as *const u8) };
}

/// The host list and the state of a title list of the bench's, for as long as this thread alone records it.
fn within(this: This) -> (*const HostList, *mut State) {
    let mut got = (std::ptr::null(), std::ptr::null_mut());
    crate::list::with_state_lazy(this, |list, state| got = (std::ptr::from_ref(list), std::ptr::from_mut(state)));
    got
}

/// A row's draw: what the list's own method does around it, without the state's lock.
#[inline(never)]
fn row_draw((this, list, state): (This, *const HostList, *mut State), row: &mut CallRow, from: Option<Context>, mesh: bool) {
    crate::phases::command(if mesh { crate::phases::Kind::Mesh } else { crate::phases::Kind::Draw });
    crate::framewaits::happened(crate::framewaits::Then::Draw);
    // SAFETY: this thread's list and its state, which nothing else has while it records.
    let (list, state) = unsafe { (&*list, &mut *state) };
    if !mesh && crate::hudless::wanted() {
        state.before_shown_target(list, false);
    }
    assert!(state.row_bind(row, list, from, (!mesh, 0)), "a draw left out");
    #[cfg(not(feature = "diagnostics"))]
    list.note_program(|| state.program_text("row"));
    if mesh {
        let _part = part(Part::Host);
        // SAFETY: an open list with everything set.
        unsafe { list.list7().DispatchMesh(1, 1, 1) };
    } else {
        // SAFETY: as above.
        crate::drawcalls::timed(crate::drawcalls::Call::DrawIndexed, || unsafe { list.list().DrawIndexedInstanced(36, 1, 0, 0, 0) });
    }
    list.counts.drew();
    state.queried(list, true);
}

/// The title's flush: marks taken, tables filled, everything marked told to the list or to the row.
#[inline(never)]
fn title_flush(this: This, m: &Methods, row: Option<(&mut CallRow, &RowMethods)>, context: Context, c: &Call, ring: &mut (u64, u32), i: usize) {
    let _own = part(Part::Title);
    let mut row = row;
    let marks = context.taken();
    if marks & Context::PIPELINE != 0 {
        context.sent(Context::PIPELINE_AT, 1);
        let _part = part(Part::Setters);
        match &mut row {
            Some((row, m)) => (m.pipeline)(row, c.pipeline),
            None => (m.pipeline)(this, c.pipeline),
        }
    }
    // (Left to the list's own methods in every form: 2 to 7 of 100 draws have them.)
    if marks & Context::SCISSOR != 0 {
        context.sent(Context::SCISSOR_AT, 2);
        let _part = part(Part::Setters);
        (m.scissors)(this, 1, &CUTS[i % 2]);
    }
    if marks & Context::VIEWPORT != 0 {
        context.sent(Context::VIEWPORT_AT, 3);
        let _part = part(Part::Setters);
        (m.viewports)(this, 1, &AREAS[i % 2]);
    }
    context.barriers();
    for g in 0..row::TABLES {
        if c.layout[g] == 0 && c.lasting[g] == 0 {
            continue;
        }
        let table = if marks & Context::table(g) != 0 || context.bound_table(g) == 0 {
            let table = if c.layout[g] == 0 {
                c.lasting[g]
            } else {
                if ring.1 + c.len[g] > RING {
                    ring.1 = 0;
                }
                let table = ring.0 + u64::from(ring.1) * 32;
                ring.1 += c.len[g];
                fill(context, c.layout[g], table);
                tablefill::filled(table, c.layout[g]);
                table
            };
            context.bind_table(g, table);
            table
        } else if marks & Context::PROGRAMS != 0 {
            context.bound_table(g)
        } else {
            continue;
        };
        let _part = part(Part::Setters);
        match &mut row {
            Some((row, m)) => (m.table)(row, g as u32, table),
            None => (m.table)(this, g as u32, table),
        }
    }
    if marks & (Context::ROOT_VIEWS | Context::PROGRAMS) != 0 && c.views != 0 {
        let _part = part(Part::Setters);
        for v in (0..row::VIEWS).filter(|v| c.views >> v & 1 != 0) {
            match &mut row {
                Some((row, m)) => (m.view)(row, v as u32, c.view[v]),
                None => (m.view)(this, v as u32, c.view[v]),
            }
        }
    }
    if marks & Context::ROOT_CONSTANTS != 0 {
        let _part = part(Part::Setters);
        let slot = row::CONSTANTS as u32;
        match &mut row {
            Some((row, m)) => (m.words)(row, slot, c.words_n, c.word.as_ptr(), 0),
            None => (m.words)(this, slot, c.words_n, c.word.as_ptr(), 0),
        }
    }
}

/// What the title marked since its last draw, put into the row from its context and program; the marks served as its own
/// flush leaves them.
#[inline(never)]
fn from_context(this: This, m: &Methods, row: &mut CallRow, context: Context, c: &Call, i: usize) {
    let _part = part(Part::Title);
    let marks = context.taken();
    if marks & Context::PIPELINE != 0 {
        context.sent(Context::PIPELINE_AT, 1);
        crate::pipeline::bound(c.pipeline);
        if row.pipeline != c.pipeline {
            row.pipeline = c.pipeline;
            row.set |= row::SET_PIPELINE;
        }
    }
    if marks & Context::SCISSOR != 0 {
        context.sent(Context::SCISSOR_AT, 2);
        (m.scissors)(this, 1, &CUTS[i % 2]);
    }
    if marks & Context::VIEWPORT != 0 {
        context.sent(Context::VIEWPORT_AT, 3);
        (m.viewports)(this, 1, &AREAS[i % 2]);
    }
    context.barriers();
    for t in 0..row::TABLES {
        if marks & Context::table(t) == 0 {
            continue;
        }
        if c.layout[t] != 0 {
            (row.table[t], row.layout[t]) = (0, c.layout[t]);
            row.set |= 1 << t;
        } else if c.lasting[t] != 0 && row.table[t] != c.lasting[t] {
            row.lasting_table(t, c.lasting[t]);
            row.set |= 1 << t;
        }
    }
    if marks & Context::ROOT_VIEWS != 0 {
        for v in (0..row::VIEWS).filter(|v| c.views >> v & 1 != 0) {
            let size = crate::rootsize::bound(false, false, v as u32, c.view[v]).unwrap_or(0);
            let view = (crate::memory::original(c.view[v]), size);
            if row.view[v] != view {
                row.view[v] = view;
                row.set |= row::SET_VIEWS;
            }
        }
    }
    if marks & Context::ROOT_CONSTANTS != 0 {
        let n = c.words_n as usize;
        row.word[..n].copy_from_slice(&c.word[..n]);
        row.words_n = row.words_n.max(n);
        row.set |= row::SET_WORDS;
    }
}

struct Recorder {
    way: Way,
    this: This,
    row: Box<CallRow>,
    m: Methods,
    r: RowMethods,
    /// By list and call.
    host: Vec<Vec<Vec<Op>>>,
}

impl Recorder {
    fn new(way: Way) -> Recorder {
        let r = RowMethods { pipeline: CallRow::set_pipeline, table: CallRow::set_table, view: CallRow::set_view, words: CallRow::set_words };
        Recorder { way, this: crate::list::test_list_on_card(), row: Default::default(), m: methods(), r: std::hint::black_box(r), host: Vec::new() }
    }

    /// List `l`'s calls: ns. `out`: what each gave the host.
    fn list(&mut self, s: &Shared, t: &mut Title, l: usize, (cold, walk): (Cold, &mut [u64]), mut out: Option<&mut Vec<Vec<Gave>>>) -> u64 {
        if cold != Cold::Warm {
            for w in walk.iter_mut().step_by(8) {
                *w = w.wrapping_add(1);
            }
        }
        let (calls, fresh) = &t.lists[l];
        if cold == Cold::Memory {
            for &(_, object) in calls.iter().flat_map(|c| &c.bound).filter(|b| b.1 != 0) {
                // SAFETY: an object of the bench's, and its record.
                let (at, record) = unsafe {
                    let at = ((object + 0x18) as *const u64).read();
                    (at, (at as *const [u64; 4]).read())
                };
                if let Some(r) = crate::descriptor::staged_of(&record) {
                    stage::lines_for_test(&r).into_iter().filter(|&a| a != 0).for_each(|a| flush(a as u64));
                    flush(object);
                    flush(at);
                }
            }
            // SAFETY: a fence.
            unsafe { std::arch::x86_64::_mm_mfence() };
        }
        // (What the title makes for the list's own draws, just before them.)
        for &n in fresh {
            let n = n as usize;
            // SAFETY: a record of this thread's.
            unsafe { t.records.as_mut_ptr().add(n).write_volatile(t.made[n]) };
        }
        let heap = std::ptr::from_ref(s.b.heap).cast::<crate::object::Object>();
        crate::list::with_state_lazy(self.this, |list, state| {
            state.set_heaps(&[heap]);
            state.set_topology(list, 4);
        });
        if !s.mesh {
            let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT.0 as u32;
            (self.m.index)(self.this, &IndexView { address: FED.0 + 0x1000, size: 0x1000, format });
        }
        *self.row = std::mem::take(&mut *self.row).begun();
        let (list, state) = within(self.this);
        let context = Context(t.context.as_mut_ptr() as u64);
        context.opened();
        let (this, m, r, row, way) = (self.this, self.m, self.r, &mut *self.row, self.way);
        parts::begin();
        let began = Instant::now();
        if way == Way::Host {
            // SAFETY: the list is open, and the calls are those recorded before.
            unsafe { again(&*list, s, calls, &self.host[l]) };
            return began.elapsed().as_nanos() as u64;
        }
        for (i, c) in calls.iter().enumerate() {
            for &(at, object) in &c.bound {
                // SAFETY: a slot of this thread's context.
                unsafe { ((context.0 + u64::from(at)) as *mut u64).write(object) };
            }
            context.mark(c.marks);
            match way {
                Way::Around | Way::Host => {
                    std::hint::black_box(context.0);
                    continue;
                }
                Way::Today => {
                    title_flush(this, &m, None, context, c, &mut t.ring, i);
                    if s.mesh { (m.mesh)(this, 1, 1, 1) } else { (m.indexed)(this, 36, 1, 0, 0, 0) }
                }
                Way::Row => {
                    title_flush(this, &m, Some((row, &r)), context, c, &mut t.ring, i);
                    row_draw((this, list, state), row, None, s.mesh);
                }
                Way::Ours => {
                    from_context(this, &m, row, context, c, i);
                    row_draw((this, list, state), row, Some(context), s.mesh);
                }
            }
            if let Some(out) = &mut out {
                out.push(parts::taken());
            }
        }
        began.elapsed().as_nanos() as u64
    }

    fn end(&mut self) {
        crate::list::with_state_lazy(self.this, |list, state| {
            list.close();
            state.clear();
            list.reset();
        });
    }
}

/// The host's calls of a list, made again.
///
/// # Safety
/// An open list, and calls it was given before.
unsafe fn again(list: &HostList, s: &Shared, calls: &[Call], ops: &[Vec<Op>]) {
    let g = list.list();
    // SAFETY: the caller's.
    unsafe {
        for (i, (c, ops)) in calls.iter().zip(ops).enumerate() {
            for op in ops {
                match op {
                    Op::Heaps => g.SetDescriptorHeaps(&[Some(s.b.heap.host().unwrap().heap.clone())]),
                    Op::Root => g.SetGraphicsRootSignature(&s.roots[c.shape]),
                    Op::Pipeline => g.SetPipelineState(&s.psos[c.shape]),
                    Op::Table(p, v) => g.SetGraphicsRootDescriptorTable(*p, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: *v }),
                    Op::View(p, v) => g.SetGraphicsRootShaderResourceView(*p, *v),
                    Op::Words(p, words, span) => set_constants(&g, false, *p, words, *span),
                    Op::Index => g.IASetIndexBuffer(Some(&D3D12_INDEX_BUFFER_VIEW {
                        BufferLocation: crate::shadow::zeros().unwrap_or(0),
                        SizeInBytes: 0x1000,
                        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_UINT,
                    })),
                }
            }
            if c.marks & Context::VIEWPORT != 0 {
                g.RSSetViewports(&AREAS[i % 2..=i % 2]);
            }
            if c.marks & Context::SCISSOR != 0 {
                g.RSSetScissorRects(&CUTS[i % 2..=i % 2]);
            }
            if s.mesh { list.list7().DispatchMesh(1, 1, 1) } else { g.DrawIndexedInstanced(36, 1, 0, 0, 0) }
        }
    }
}

fn ops(gave: &[Gave]) -> Vec<Op> {
    use crate::drawcalls::Call as C;
    let kind = |k: usize| match k {
        k if k == C::SetHeaps as usize => Some(Op::Heaps),
        k if k == C::SetRootSignature as usize => Some(Op::Root),
        k if k == C::SetPipeline as usize => Some(Op::Pipeline),
        k if k == C::IndexBuffer as usize => Some(Op::Index),
        _ => None,
    };
    gave.iter()
        .filter_map(|g| match g {
            Gave::Arg(p, k, v) if *k == Arg::Table as u8 => Some(Op::Table(*p, *v)),
            Gave::Arg(p, _, v) => Some(Op::View(*p, *v)),
            Gave::Words(p, w, span) => Some(Op::Words(*p, w.clone(), *span)),
            Gave::Kind(k) => kind(*k),
        })
        .collect()
}

/// All three, and today's with its root views looked up once (`super::rootview`), give the host the same calls with the
/// same arguments, and tables of the same words, and leave the state's bits alike. (Of an entry with a slot of the list's own only that it has one.)
#[test]
#[ignore = "the software device: LARP_WARP=1, LARP_BENCH_DRAWS; run alone"]
fn the_three_forms_give_the_host_the_same() {
    let _one = crate::softdevice::one();
    let Some(sheet) = sheet() else { return println!("no LARP_BENCH_DRAWS: nothing done") };
    parts::ASKING.store(false, Relaxed);
    let s = shared(&sheet, Guess { unread: 210, own: 50, every: 30 });
    let mut t = title(&sheet, &s, 0);
    let mut ways = [Way::Today, Way::Row, Way::Ours, Way::Today].map(Recorder::new);
    let (mut same, mut words, mut own, mut draws) = (0u64, 0u64, 0u64, 0u64);
    parts::LOGGING.store(true, Relaxed);
    for l in 0..sheet.lists.len() {
        let mut got: [Vec<Vec<Gave>>; 4] = Default::default();
        for (k, (w, got)) in ways.iter_mut().zip(&mut got).enumerate() {
            parts::taken();
            super::rootview::ONCE.set(k == 3);
            w.list(&s, &mut t, l, (Cold::Warm, &mut []), Some(got));
        }
        for other in [1, 2, 3] {
            for (i, c) in t.lists[l].0.iter().enumerate() {
                let (a, b) = (&got[0][i], &got[other][i]);
                let at = || format!("list {l} call {i} {:?}:\n{a:?}\n{b:?}", ways[other].way);
                assert_eq!(a.len(), b.len(), "{}", at());
                draws += 1;
                for (a, b) in a.iter().zip(b) {
                    same += 1;
                    match (a, b) {
                        // (Each list reads its words through a view of its own.)
                        (Gave::Arg(p, k, _), Gave::Arg(q, m, _)) if *k == Arg::Table as u8 => assert_eq!((p, k), (q, m), "{}", at()),
                        (Gave::Words(p, x, sent), Gave::Words(q, y, also)) => {
                            assert_eq!((p, x.len(), sent), (q, y.len(), also), "{}", at());
                            let stage = s.plans[c.shape].stages.iter().find(|s| s.words_n != 0 && u32::from(s.words_param) == *p).unwrap();
                            for (k, from) in stage.words[..x.len()].iter().enumerate() {
                                let Word::Table(slot) = *from else {
                                    assert_eq!(x[k], y[k], "word {k}, {}", at());
                                    continue;
                                };
                                let slot = usize::from(slot);
                                let table = match c.layout[slot] {
                                    0 => &s.lasting[&c.id[slot]].1,
                                    layout => t.layouts.iter().find(|l| l.words.as_ptr() as u64 == layout).unwrap(),
                                };
                                let of = |word: u32| td::words_from(word / 32, table.len as usize);
                                // (A constant with no place in the heap has a slot of each list's own. Its kind is its fill's.)
                                let constants = |n: usize| table.entries.iter().any(|e| e.at as usize == n && e.class == tablefill::CBV);
                                let slot_alone = |w: u32| w & (larp_shader::emit::BYTES_IN_HEAP | larp_shader::emit::CONSTANTS_IN_HEAP) == 0;
                                for (n, (x, y)) in of(x[k]).iter().zip(of(y[k])).enumerate() {
                                    let own_slot = constants(n) && slot_alone(*x) && slot_alone(*y);
                                    assert!(x == y || own_slot, "table {slot} entry {n}: {x:#x} {y:#x}, {}", at());
                                    own += u64::from(own_slot);
                                    words += 1;
                                }
                            }
                        }
                        _ => assert_eq!(a, b, "{}", at()),
                    }
                }
            }
            // SAFETY: lists of this thread's, at rest.
            let of = |r: &Recorder| bits(unsafe { &(*within(r.this).1).seen });
            assert_eq!(of(&ways[0]), of(&ways[other]), "list {l}, {:?}", ways[other].way);
        }
        ways.iter_mut().for_each(Recorder::end);
    }
    parts::LOGGING.store(false, Relaxed);
    println!("{draws} calls, {same} host calls and arguments the same, {words} words of tables, {own} of them a slot of the list's own");
    assert!(same > 1000 && words > 10_000);
}

windows::core::link!("kernel32.dll" "system" fn GetCurrentProcess() -> isize);
windows::core::link!("kernel32.dll" "system" fn SetProcessAffinityMask(process: isize, mask: usize) -> i32);
windows::core::link!("kernel32.dll" "system" fn GetProcessAffinityMask(process: isize, own: *mut usize, system: *mut usize) -> i32);

type Splits = [[f64; PARTS]; 5];

/// One case: the middle of each way's ns a call, over the rounds of all threads; with `split` the share of each part.
fn case(sheet: &Sheet, s: &Shared, (threads, load): (usize, usize), cold: Cold, rounds: usize, split: bool) -> ([f64; 5], Splits) {
    let gate = std::sync::Barrier::new(threads);
    let done = std::sync::atomic::AtomicBool::new(false);
    let (gate, done) = (&gate, &done);
    let draws: usize = sheet.lists.iter().map(Vec::len).sum();
    let lists = sheet.lists.len();
    let one = move |n: usize| {
        let mut t = title(sheet, s, n);
        let mut walk = vec![0u64; 1 << 19];
        let mut ways = WAYS.map(Recorder::new);
        // What today's way gives the host, for the way that gives that alone.
        parts::LOGGING.store(true, Relaxed);
        gate.wait();
        for l in 0..lists {
            let mut got = Vec::new();
            parts::taken();
            ways[1].list(s, &mut t, l, (Cold::Warm, &mut walk), Some(&mut got));
            ways[1].end();
            ways[4].host.push(got.iter().map(|g| ops(g)).collect());
        }
        gate.wait();
        parts::LOGGING.store(false, Relaxed);
        parts::TIMING.store(split, Relaxed);
        gate.wait();
        parts::taken();
        // The clock's own price, a turn.
        let from = parts::clock();
        for _ in 0..10_000 {
            std::hint::black_box(part(Part::Host));
        }
        let turn = (parts::clock() - from) as f64 / 20_000.0;
        let mut times: [Vec<f64>; 5] = Default::default();
        let mut splits: Splits = Default::default();
        for round in 0..rounds {
            gate.wait();
            let mut sum = [0u64; 5];
            for l in 0..lists {
                // (Threads at different lists, as in play.)
                let l = (l + n * lists / threads) % lists;
                for w in 0..5 {
                    let w = (w + l + round) % 5;
                    let ns = ways[w].list(s, &mut t, l, (cold, &mut walk), None);
                    if split && round > 0 {
                        for (to, (clocks, turns)) in splits[w].iter_mut().zip(parts::sums()) {
                            *to += clocks as f64 - turns as f64 * turn;
                        }
                    }
                    ways[w].end();
                    sum[w] += ns;
                }
            }
            if round > 0 {
                (0..5).for_each(|w| times[w].push(sum[w] as f64 / draws as f64));
            }
        }
        gate.wait();
        parts::TIMING.store(false, Relaxed);
        (times, splits)
    };
    let got: Vec<([Vec<f64>; 5], Splits)> = std::thread::scope(|scope| {
        let busy: Vec<_> = (0..load)
            .map(|_| {
                scope.spawn(move || {
                    let mut mine = vec![1u64; 1 << 20];
                    while !done.load(Relaxed) {
                        for w in mine.iter_mut().step_by(8) {
                            *w = w.wrapping_mul(31).wrapping_add(7);
                        }
                        std::hint::black_box(&mine);
                    }
                })
            })
            .collect();
        let run: Vec<_> = (0..threads).map(|n| scope.spawn(move || one(n))).collect();
        let got: Vec<_> = run.into_iter().map(|r| r.join()).collect();
        done.store(true, Relaxed);
        busy.into_iter().for_each(|b| b.join().unwrap());
        got.into_iter().map(|g| g.unwrap()).collect()
    });
    let middle = std::array::from_fn(|w| {
        let mut all: Vec<f64> = got.iter().flat_map(|g| g.0[w].iter().copied()).collect();
        all.sort_unstable_by(f64::total_cmp);
        all[all.len() / 2]
    });
    // (Shares alone: the clock's rate falls out.)
    let splits = std::array::from_fn(|w| {
        let sums: [f64; PARTS] = std::array::from_fn(|p| got.iter().map(|g| g.1[w][p]).sum());
        let all: f64 = sums.iter().sum();
        sums.map(|p| p / all.max(1.0))
    });
    (middle, splits)
}

/// ns a call, the forms in turns on each thread, without what the title does above the cut. The last cases: 6 threads
/// on the first eight processors, four more threads at work there. `LARP_BENCH_ROUNDS`: rounds of the lists;
/// `LARP_BENCH_GUESS=unread,own,every` (own `none`: not the captured ones either); `LARP_BENCH_QUICK`: six threads alone.
#[test]
#[ignore = "the software device: LARP_WARP=1, LARP_BENCH_DRAWS; run alone"]
fn benchmark_whole_calls() {
    let _one = crate::softdevice::one();
    let Some(mut sheet) = sheet() else { return println!("no LARP_BENCH_DRAWS: nothing done") };
    parts::ASKING.store(false, Relaxed);
    let rounds: usize = std::env::var("LARP_BENCH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(9);
    let guess = std::env::var("LARP_BENCH_GUESS").unwrap_or_else(|_| "0,0,30".into());
    // (Without any: the captured ones lie in the fed heap instead, as making views costs what the software device takes.)
    let no_own = guess.split(',').nth(1) == Some("none");
    if no_own {
        sheet.tables.values_mut().flat_map(|t| &mut t.1).filter(|e| e.kind == b'o').for_each(|e| e.kind = b'h');
    }
    let guess: Vec<u32> = guess.split(',').map(|v| if v == "none" { 0 } else { v.parse().unwrap() }).collect();
    let guess = Guess { unread: guess[0], own: guess[1], every: guess[2] };
    let quick = std::env::var_os("LARP_BENCH_QUICK").is_some();
    let s = shared(&sheet, guess);
    let (mut all, mut system) = (0usize, 0usize);
    // SAFETY: this process, the out pointers ours.
    assert!(unsafe { GetProcessAffinityMask(GetCurrentProcess(), &raw mut all, &raw mut system) } != 0);
    println!("{guess:?}, own views left out {no_own}, mesh {}, {} calls in {} lists", s.mesh, sheet.lists.iter().map(Vec::len).sum::<usize>(), sheet.lists.len());
    for (threads, load) in [(1, 0), (THREADS, 0), (THREADS, 4)] {
        if quick && (threads, load) != (THREADS, 0) {
            continue;
        }
        if load != 0 {
            // SAFETY: this process, eight of its processors.
            assert!(unsafe { SetProcessAffinityMask(GetCurrentProcess(), 0xFF) } != 0);
        }
        for cold in [Cold::Warm, Cold::Core, Cold::Memory] {
            let ([around, today, row, ours, host], _) = case(&sheet, &s, (threads, load), cold, rounds, false);
            let (t, r, o) = (today - around, row - around, ours - around);
            let less = |a: f64, b: f64| format!("{:.1} % ({:.1})", 100.0 * (1.0 - a / b), 100.0 * (1.0 - (a - host) / (b - host)));
            println!(
                "{threads} thr{} {cold:?}: around {around:.0}, host {host:.0} | today {t:.0}, row {r:.0}, ours {o:.0} | less, and without the host's: ours of today {}, row of today {}, ours of row {}",
                if load != 0 { " of 8, loaded" } else { "" },
                less(o, t),
                less(r, t),
                less(o, r),
            );
            if threads != THREADS || load != 0 || cold == Cold::Memory {
                continue;
            }
            const COUNTED: [td::C; 4] = [td::C::Members, td::C::EveryBind, td::C::Direct, td::C::Flat];
            let before = COUNTED.map(td::counted);
            let (_, splits) = case(&sheet, &s, (threads, load), cold, 4, true);
            let after = COUNTED.map(td::counted);
            for (name, w, ns) in [("today", 1, today), ("row", 2, row), ("ours", 3, ours)] {
                let names = ["rest", "title", "setters", "filled tables", "lasting tables", "roots", "state", "host"];
                // (What is around lies in the rest.)
                let ns = |p: usize| splits[w][p] * ns - if p == 0 { around } else { 0.0 };
                let text: Vec<String> = names.iter().enumerate().map(|(p, name)| format!("{name} {:.0}", ns(p))).collect();
                println!("    {name:5}: {}", text.join(", "));
            }
            let [members, every, direct, flat]: [u64; 4] = std::array::from_fn(|k| after[k] - before[k]);
            println!("    all forms together: {members} entries worked, {every} of them left to every bind; {direct} binds as today's, {flat} fills");
        }
        if load != 0 {
            // SAFETY: as above, all of them again.
            assert!(unsafe { SetProcessAffinityMask(GetCurrentProcess(), all) } != 0);
        }
    }
}

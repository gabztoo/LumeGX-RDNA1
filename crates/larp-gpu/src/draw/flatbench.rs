//! A transient table bound through its published list and in one flat pass (`super::flat`), both by
//! [`State::direct_table`], in the real `State`, on a real host list of Windows' software device, with the
//! real records, staged views and resolvers: the same words, readiness and work, and what each takes.
//! `LARP_WARP=1 cargo test --release -p larp-gpu --lib draw::flatbench -- --ignored --test-threads=1 --nocapture`

use super::*;
use crate::descriptor::stage;
use crate::pipeline::host::Plan;
use crate::tabledirect as td;
use crate::tablefill;
use larp_native::context::Class;
use larp_native::row::Row;
use std::time::Instant;

const SLOTS: usize = 6;
const LISTED: usize = 51;
/// Records a thread's tables lie in, for one list.
const REGION: u32 = 4096;
const THREADS: usize = 6;
// (As low as the title's memory: a record names a view of it whole.)
pub(super) const FED: (u64, u64) = (0x00f0_0000_0000, 0x00f0_4000_0000);
/// Mean 16.5, the captured words a published list. (Their spread is a guess.)
const SIZES: [u32; 12] = [2, 4, 4, 8, 8, 12, 16, 16, 24, 32, 40, 32];

/// The mix a table of the bench is drawn from.
#[derive(Clone, Copy, Debug)]
struct Mix {
    name: &'static str,
    /// Tables with any entry a list has work for, of 100.
    grouped: u32,
    /// Of those, per 100 tables: views by a resource's entry; of placed memory; the latter's part asked at every bind; exceptions.
    needs: u32,
    verify: u32,
    every: u32,
    exceptions: u32,
    /// The exceptions are constants of memory outside the fed heap (a copy and a view made), else null ones.
    made: bool,
    /// Binds that read the table again with the same program, and with another, of 100 tables.
    again: u32,
    other: u32,
    /// Views a list draws its tables' from.
    pool: u32,
}

const CITY: Mix = Mix { name: "city", grouped: 65, needs: 150, verify: 118, every: 40, exceptions: 77, made: true, again: 70, other: 60, pool: 64 };

fn mixes() -> Vec<Mix> {
    vec![
        CITY,
        Mix { name: "city, cheap exceptions", made: false, ..CITY },
        Mix { name: "few views", needs: 50, verify: 60, exceptions: 40, ..CITY },
        Mix { name: "many views", needs: 400, ..CITY },
        Mix { name: "each view new to its list", pool: 4096, ..CITY },
        Mix { name: "bound once", again: 0, other: 0, ..CITY },
        Mix { name: "bound often", again: 150, other: 150, ..CITY },
    ]
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as u32
    }
    fn of(&mut self, n: u32) -> u32 {
        self.next() % n
    }
    /// `per100` / 100 on average.
    fn about(&mut self, per100: u32) -> u32 {
        per100 / 100 + u32::from(self.of(100) < per100 % 100)
    }
}

struct Table {
    layout: Box<[u32]>,
    records: Vec<[u64; 4]>,
    /// By entry: resolved to a slot of the list's own.
    own: Vec<bool>,
    /// The two programs that read it.
    plans: [&'static Plan; 2],
    binds: Vec<u8>,
}

pub(super) struct Views {
    pub(super) entries: Vec<[u64; 4]>,
    pub(super) placed: Vec<[u64; 4]>,
    pub(super) every: Vec<[u64; 4]>,
}

/// A layout as the title lays one out.
fn layout_of(slots: u32, srv: u32, cbv: u32) -> Box<[u32]> {
    let mut words = vec![0u32; 6 + slots as usize];
    words[2] = slots | srv << 24;
    words[3] = cbv << 24;
    for k in 0..srv + cbv {
        words[6 + k as usize] = k << 16;
    }
    words.into()
}

/// The staged views, once a process: kept textures of the device.
pub(super) fn views() -> &'static Views {
    static V: std::sync::OnceLock<Views> = std::sync::OnceLock::new();
    V.get_or_init(|| {
        use crate::descriptor::{host::{TextureSide, TextureUse}, stage::tests as staged};
        let device = &crate::host::host().unwrap().device;
        let base = staged::region_base();
        let copies: Vec<_> = (0..1024)
            .map(|_| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: 4,
                    Height: 4,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                let own = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let mut t: Option<ID3D12Resource> = None;
                // SAFETY: a plain creation; the out pointer is ours.
                unsafe { device.CreateCommittedResource(&own, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut t) }.unwrap();
                std::sync::Arc::new(crate::resource::HostTexture::for_test(t.unwrap()))
            })
            .collect();
        let used = |n: u32, placed: bool| TextureUse {
            placed: placed.then(|| View::Shader(0x7e10_0000_0000 + n as usize * 64, None)),
            side: TextureSide { copy: Some(copies[n as usize % copies.len()].clone()), ..Default::default() },
        };
        let words = |r| crate::descriptor::test_words(&r);
        let entries = (0..4096).map(|n| words(staged::stage_texture(None, 0x10_0000 + n * 7, base + 100 + n, used(n, false)))).collect();
        let placed = |from: u32, every: bool| {
            (0..4096)
                .map(|n| {
                    let r = staged::placed_record(0x20_0000 + from + n, 0x7a00_0000_0000 + u64::from(from + n) * 0x1_0000);
                    words(staged::stage_texture(Some(&r), 0x20_0000 + from + n, base + 100 + from + n, used(n, every)))
                })
                .collect()
        };
        Views { entries, placed: placed(4096, false), every: placed(8192, true) }
    })
}

fn plan(srv: u32, cbv: u32, which: u32) -> &'static Plan {
    static PLANS: std::sync::Mutex<Vec<((u32, u32, u32), &'static Plan)>> = std::sync::Mutex::new(Vec::new());
    let mut plans = PLANS.lock().unwrap();
    if let Some(p) = plans.iter().find(|p| p.0 == (srv, cbv, which)) {
        return p.1;
    }
    // (Each reads seven entries of ten, four of them both.)
    let reads = |k: &u32| if which == 0 { k % 10 < 7 } else { k % 10 >= 3 || *k == 0 };
    let named: Vec<_> = (0..srv + cbv).filter(reads).map(|k| (k, if k < srv { ResourceType::Srv } else { ResourceType::Cbv })).collect();
    let made: &'static Plan = Box::leak(Box::new(Plan::of_table(&named)));
    plans.push(((srv, cbv, which), made));
    made
}

pub(super) fn constant(at: u64, size: u32) -> [u64; 4] {
    let mut to = [0u64; 4];
    crate::descriptor::create_cbv(std::ptr::null_mut(), &[at as u32, (at >> 32) as u32, size, 0], (&raw mut to) as u64);
    to
}

fn tables(mix: Mix, seed: u64, outside: u64) -> Vec<Table> {
    let (v, mut rng) = (views(), Rng(seed | 1));
    let mut pool = [0u32; 4096];
    (0..LISTED * 40)
        .map(|t| {
            if t % LISTED == 0 {
                pool.fill_with(|| rng.of(4096));
            }
            let size = SIZES[rng.of(12) as usize];
            let mut kinds: Vec<([u64; 4], bool)> = Vec::new();
            let mut tail = Vec::new();
            if rng.of(100) < mix.grouped {
                let one = |rng: &mut Rng| pool[rng.of(mix.pool) as usize] as usize;
                for _ in 0..rng.about(mix.needs) {
                    kinds.push((v.entries[one(&mut rng)], false));
                }
                for _ in 0..rng.about(mix.verify) {
                    let from = if rng.of(100) < mix.every { &v.every } else { &v.placed };
                    kinds.push((from[one(&mut rng)], false));
                }
                for _ in 0..rng.about(mix.exceptions) {
                    let at = if mix.made { constant(outside + u64::from(rng.of(64)) * 256, 256) } else { constant(0, 0) };
                    tail.push((at, true));
                }
                if kinds.is_empty() && tail.is_empty() {
                    kinds.push((v.entries[one(&mut rng)], false));
                }
            }
            let srv = kinds.len() as u32;
            let size = size.max(srv + tail.len() as u32);
            let cbv = size - srv;
            for _ in 0..cbv - tail.len() as u32 {
                kinds.push((constant(FED.0 + u64::from(rng.of(0x3f_0000)) * 256, 256), false));
            }
            // (Where an exception stands among the constants: anywhere.)
            for e in tail {
                let at = srv as usize + rng.of(kinds.len() as u32 - srv + 1) as usize;
                kinds.insert(at, e);
            }
            let mut binds = vec![0u8];
            binds.extend((0..rng.about(mix.again)).map(|_| 0));
            binds.extend((0..rng.about(mix.other)).map(|n| 1 - (n % 2) as u8));
            Table {
                layout: layout_of(size, srv, cbv),
                records: kinds.iter().map(|k| k.0).collect(),
                own: kinds.iter().map(|k| k.1).collect(),
                plans: [plan(srv, cbv, 0), plan(srv, cbv, 1)],
                binds,
            }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Form {
    /// What both do around it: the table set, the state live, the counts.
    Neither,
    Today,
    Flat,
    /// The native recorder's: its words written at the fill.
    Own,
    /// Its draws' own way (`super::native`), with none of the binds above.
    Native,
}

impl State {
    /// What a stage does before its tables: the state live, the counts, the table's first descriptor.
    fn ready_for_test(&mut self, list: &HostList, heap: &crate::descriptor::Heap, table: u64) -> (u32, Counts) {
        let live = self.live.begin();
        self.seen.begin(list, live);
        let moved = stage::moved();
        self.seen.refreshes_now(list);
        self.seen.textures_now(list);
        self.seen.objects_now();
        let (buffers, textures, objects) = (self.seen.buffers_emptied, self.seen.textures_emptied, self.seen.objects_emptied);
        (heap.index(table).unwrap(), Counts { moved, buffers, textures, objects })
    }
}

#[allow(clippy::too_many_arguments)]
fn bind_one(
    state: &mut State,
    list: &HostList,
    heap: &'static crate::descriptor::Heap,
    table: u64,
    slot: usize,
    plan: &Plan,
    picks: &[u32],
    form: Form,
) -> Result<(u32, usize), td::Why> {
    let now = state.ready_for_test(list, heap, if form == Form::Own { heap.start } else { table }).1;
    bind_under(state, list, heap, table, slot, plan, picks, form, now)
}

/// [`bind_one`] behind a stage's look at the counts: `now`.
#[allow(clippy::too_many_arguments)]
fn bind_under(
    state: &mut State,
    list: &HostList,
    heap: &'static crate::descriptor::Heap,
    table: u64,
    slot: usize,
    plan: &Plan,
    picks: &[u32],
    form: Form,
    now: Counts,
) -> Result<(u32, usize), td::Why> {
    let first = heap.index(table).unwrap_or(0);
    let described = state.table_slots[0][slot].described;
    let table_plan = &plan.tables[0];
    let reads = Reads { named: plan.named(table_plan), bits: plan.named_bits(table_plan), picks };
    td::FLAT_HERE.set(Some(form != Form::Today));
    let heap_key = std::ptr::from_ref(heap) as usize;
    state.direct_table(list, heap.host().unwrap(), heap, heap_key, (table, first, described), (false, slot as u8), (plan, table_plan), &reads, now)
}

struct Recorder {
    form: Form,
    state: Box<State>,
    list: HostList,
}

impl Recorder {
    fn new(form: Form) -> Recorder {
        Recorder {
            form,
            state: Default::default(),
            list: crate::host::host().unwrap().new_list().unwrap(),
        }
    }

    /// One list's tables, each filled already at `start`: ns. `out`: what each bind gave.
    fn list(&mut self, heap: &'static crate::descriptor::Heap, start: u64, tables: &[Table], mut out: Option<&mut Vec<(u32, usize)>>) -> u64 {
        self.state.set_heaps(&[std::ptr::from_ref(heap).cast_mut().cast()]);
        let mut to = start;
        for t in tables {
            // SAFETY: records of the bench's heap, this thread's own.
            unsafe { std::ptr::copy_nonoverlapping(t.records.as_ptr(), to as *mut [u64; 4], t.records.len()) };
            to += t.records.len() as u64 * 32;
        }
        assert!(to <= start + u64::from(REGION) * 32);
        let (state, list) = (&mut *self.state, &self.list);
        let mut table = start;
        let began = Instant::now();
        for (i, t) in tables.iter().enumerate() {
            let slot = i % SLOTS;
            tablefill::note(table, t.layout.as_ptr() as u64);
            state.set_table(false, slot as u32, table);
            for &b in &t.binds {
                let plan = t.plans[usize::from(b)];
                let bound = match self.form {
                    Form::Neither => Ok((state.ready_for_test(list, heap, table).0, 0)),
                    form => bind_one(state, list, heap, table, slot, plan, &[], form),
                };
                let bound = bound.unwrap_or_else(|_| panic!("a table not bound"));
                std::hint::black_box(bound);
                if let Some(out) = &mut out {
                    out.push(bound);
                }
            }
            table += t.records.len() as u64 * 32;
        }
        began.elapsed().as_nanos() as u64
    }

    fn end(&mut self) {
        self.list.close();
        self.state.clear();
        self.list.reset();
    }
}

pub(super) struct Bench {
    pub(super) heap: &'static crate::descriptor::Heap,
    pub(super) start: u64,
    pub(super) outside: u64,
}

// SAFETY: the threads read the heap's address and host side alone, as recording threads do.
unsafe impl Sync for Bench {}

fn bench() -> Bench {
    bench_of(REGION * (THREADS as u32 + 1))
}

/// A bench whose heap has `count` records.
pub(super) fn bench_of(count: u32) -> Bench {
    td::set_on(true);
    let records: &'static mut [[u64; 4]] = Box::leak(vec![[0u64; 4]; count as usize].into_boxed_slice());
    let start = records.as_mut_ptr() as u64;
    let heap: &'static crate::descriptor::Heap = Box::leak(crate::descriptor::test_view_heap_of(start, count));
    // (Known as the title's are, so that lists' own slots are given back.)
    crate::descriptor::heap_known_for_test(heap);
    let host = heap.host().expect("a host heap");
    assert!(stage::region_in(&host.heap));
    let device = crate::host::host().unwrap();
    let (buffer, _) = device.upload_buffer(crate::hostmem::Pool::Bind, 65536).unwrap();
    let fed = crate::shadow::Shadow::fed_for_test(&buffer, FED.0, FED.1 - FED.0);
    crate::heapfeed::fed_for_test(std::sync::Arc::new(fed), FED.0, FED.1);
    host.heap_view_for_test(FED.0, FED.1);
    let outside: &'static [u64] = Box::leak(vec![0x55u64; 4096].into_boxed_slice());
    Bench { heap, start, outside: (outside.as_ptr() as u64).next_multiple_of(256) }
}

/// The state's bits of what it named and made ready.
pub(super) fn bits(s: &Seen) -> [Vec<(usize, u64)>; 7] {
    let of = |b: &Bits| b.words.iter().enumerate().filter(|w| *w.1 != 0).map(|(k, w)| (k, *w)).collect::<Vec<_>>();
    [of(&s.named), of(&s.read), of(&s.write), of(&s.texture), of(&s.owned_read), of(&s.owned_write), of(&s.object_read)]
}

/// The mixes of the bench: the flat pass names what the published path names at every bind, and leaves the state's bits as it does.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn the_flat_pass_gives_todays_words() {
    let _one = crate::softdevice::one();
    let b = bench();
    for mix in mixes() {
        let all = tables(mix, 77, b.outside);
        let (mut today, mut flat) = (Recorder::new(Form::Today), Recorder::new(Form::Flat));
        for tables in all.chunks(LISTED) {
            let (mut a, mut c) = (Vec::new(), Vec::new());
            today.list(b.heap, b.start, tables, Some(&mut a));
            flat.list(b.heap, b.start, tables, Some(&mut c));
            let mut at = 0;
            for t in tables {
                for _ in &t.binds {
                    let (x, y) = (td::words_from(a[at].0, a[at].1), td::words_from(c[at].0, c[at].1));
                    assert_eq!(x.len(), y.len());
                    for (k, (x, y)) in x.iter().zip(y).enumerate() {
                        assert!(x == y || t.own[k], "{}: entry {k}: {x:#x} {y:#x}", mix.name);
                    }
                    at += 1;
                }
            }
            assert_eq!(bits(&today.state.seen), bits(&flat.state.seen), "{}", mix.name);
            assert!(!bits(&flat.state.seen)[3].is_empty() || mix.name == "few views");
            today.end();
            flat.end();
        }
    }
}

/// ns a table with its binds, in turns on the same thread. `LARP_BENCH_ROUNDS`: rounds of 40 lists.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn benchmark_flat() {
    let _one = crate::softdevice::one();
    let b = bench();
    let rounds: usize = std::env::var("LARP_BENCH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    for mix in mixes() {
        for threads in [1, THREADS] {
            let gate = std::sync::Barrier::new(threads);
            let (b, gate) = (&b, &gate);
            let one = move |n: usize| {
                let b: &Bench = b;
                let all = tables(mix, 1000 + n as u64 * 7919, b.outside);
                let mut forms = [Form::Neither, Form::Today, Form::Flat].map(Recorder::new);
                let mut times: [Vec<f64>; 3] = Default::default();
                let start = b.start + (n as u64 * u64::from(REGION)) * 32;
                let counted = [
                    td::C::Direct, td::C::Published, td::C::LocalHit, td::C::LocalMiss, td::C::NoGroup, td::C::LookedOnce,
                    td::C::AtPublication, td::C::AsksIdle, td::C::AsksWork, td::C::Members, td::C::EveryBind,
                ];
                let before = counted.map(td::counted);
                gate.wait();
                for round in 0..rounds {
                    for (l, tables) in all.chunks(LISTED).enumerate() {
                        for f in 0..3 {
                            let f = (f + l + round) % 3;
                            let ns = forms[f].list(b.heap, start, tables, None);
                            forms[f].end();
                            if round > 0 {
                                times[f].push(ns as f64 / LISTED as f64);
                            }
                        }
                    }
                }
                let n = (rounds * all.len()) as f64;
                let after = counted.map(td::counted);
                let counts: Vec<f64> = after.iter().zip(before).map(|(a, b)| (a - b) as f64 / n).collect();
                (times, counts)
            };
            let got: Vec<_> = std::thread::scope(|s| {
                let run: Vec<_> = (0..threads).map(|n| s.spawn(move || one(n))).collect();
                run.into_iter().map(|r| r.join().unwrap()).collect()
            });
            let middle = |f: usize| {
                let mut all: Vec<f64> = got.iter().flat_map(|g| g.0[f].iter().copied()).collect();
                all.sort_unstable_by(f64::total_cmp);
                all[all.len() / 2]
            };
            let [none, today, flat] = [0, 1, 2].map(middle);
            println!(
                "{:26} {threads} thr: around {none:5.0}  today {today:5.0}  flat {flat:5.0} ns a table | {:4.1} % less with what is around, {:4.1} % without",
                mix.name,
                100.0 * (1.0 - flat / today),
                100.0 * (1.0 - (flat - none) / (today - none)),
            );
            if threads == 1 {
                let c: Vec<String> = got[0].1.iter().map(|v| format!("{v:.2}")).collect();
                println!("    a table: binds, published, group found, made, no group, looked once, exceptions, asks idle, with work, members, every bind = {}", c.join(" "));
            }
        }
    }
}

// ---- What the mixes leave out ----

/// A view of memory the title placed: raw bytes, or typed ones.
pub(super) fn placed_buffer(unordered: bool, raw: bool, at: u64, bytes: u32) -> [u64; 4] {
    let (lo, hi) = (at as u32, (at >> 32) as u32);
    let (mut resource, mut desc) = ([0u32; 14], [0u32; 16]);
    (resource[0], resource[4], resource[6], resource[7], resource[9], resource[11]) = (1, bytes, 1, 1 << 16 | 1, 1, 1);
    (desc[0], desc[1]) = (if raw { 39 } else { 42 }, 1);
    if unordered {
        (desc[4], desc[8]) = (bytes / 4, u32::from(raw));
    } else {
        (desc[2], desc[6], desc[8]) = (0x1688, bytes / 4, u32::from(raw));
    }
    (desc[10], desc[11]) = (lo, hi);
    let mut to = [0u64; 4];
    let handle = (&raw mut to) as u64;
    if unordered {
        crate::descriptor::create_placed_uav(std::ptr::null_mut(), &resource, &desc, handle);
    } else {
        crate::descriptor::create_placed_srv(std::ptr::null_mut(), &resource, &desc, handle);
    }
    to
}

const SHARED: u32 = 6;
/// Entry numbers and heap slots of the cases' views, past the bench's.
const CASES: u32 = 0x30_0000;

/// The records of the cases, by class, and whether a list resolves one for itself.
struct Cases {
    textures: Vec<std::sync::Arc<crate::resource::HostTexture>>,
    of: [Vec<([u64; 4], bool)>; 3],
}

/// View `n` of textures the list also writes: read as it is, read through another format, written. `other`: at another slot.
fn stage_case(textures: &[std::sync::Arc<crate::resource::HostTexture>], n: u32, other: bool) -> crate::descriptor::Record {
    use crate::descriptor::host::{TextureSide, TextureUse};
    let resource = 0x7e20_0000_0000 + (n % SHARED) as usize * 64;
    let placed = match n / SHARED % 3 {
        0 => None,
        1 => Some(View::Shader(resource, None)),
        _ => Some(View::Unordered(resource, 0, None)),
    };
    let side = TextureSide { cast: placed.is_some(), copy: Some(textures[(n % SHARED) as usize].clone()), ..Default::default() };
    let index = stage::tests::region_base() + 20_000 + n + if other { 1_000 } else { 0 };
    stage::tests::stage_texture(None, CASES + n, index, TextureUse { placed, side })
}

fn cases(b: &Bench) -> Cases {
    let device = &crate::host::host().unwrap().device;
    let textures: Vec<_> = (0..SHARED)
        .map(|_| {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 4,
                Height: 4,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let own = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut t: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation; the out pointer is ours.
            unsafe { device.CreateCommittedResource(&own, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut t) }.unwrap();
            std::sync::Arc::new(crate::resource::HostTexture::for_test(t.unwrap()))
        })
        .collect();
    let mut of: [Vec<([u64; 4], bool)>; 3] = Default::default();
    for n in 0..SHARED * 3 {
        let class = if n / SHARED == 2 { 1 } else { 0 };
        of[class].push((crate::descriptor::test_words(&stage_case(&textures, n, false)), false));
    }
    // A buffer of the title's in memory of its own.
    windows::core::link!("kernel32.dll" "system" fn VirtualAlloc(at: *const u8, bytes: usize, kind: u32, protect: u32) -> *mut u8);
    let title = 0x00e0_0000_0000u64;
    // SAFETY: fresh pages (reserved and committed, to read and write) at a free address, kept for the run.
    let got = unsafe { VirtualAlloc(title as *const u8, 65536, 0x3000, 4) };
    assert_eq!(got as u64, title);
    crate::shadow::register(0x7e30_0000_0000, title, 65536);
    for n in 0..8u64 {
        let fed = FED.0 + 0x10_0000 + n * 4096;
        // Bytes by their place; of an address no place names; typed ones; of the title's buffer.
        of[0].push((placed_buffer(false, true, fed, 256), false));
        of[0].push((placed_buffer(false, true, fed + 4, 256), true));
        of[0].push((placed_buffer(false, false, fed, 256), false));
        of[0].push((placed_buffer(false, true, title + n * 256, 256), false));
        of[1].push((placed_buffer(true, true, fed, 256), false));
        of[1].push((placed_buffer(true, true, title + 32768 + n * 256, 256), false));
        of[2].push((constant(fed, 256), false));
        of[2].push((constant(title + 16384 + n * 256, 256), true));
        of[2].push((constant(b.outside + n * 256, 256), true));
    }
    for class in &mut of {
        // No view.
        class.push(([0; 4], false));
    }
    of[2].push((constant(0, 0), true));
    Cases { textures, of }
}

/// What comes before a bind.
#[derive(Clone, Copy, Debug)]
enum Event {
    Nothing,
    /// A copy of the title's in the list; a texture written; a lock opened; a view's slot moved.
    Copied,
    Written(u32),
    Locked,
    Moved(u32),
    /// The host list is cut; the list's slots were given back and it goes on.
    Cut,
    GivenBack,
}

struct Case {
    slot: usize,
    layout: std::sync::Arc<[u32]>,
    records: Vec<([u64; 4], bool)>,
    /// A new list before it.
    anew: bool,
    binds: Vec<(Event, usize, Vec<u32>)>,
    plans: Vec<&'static Plan>,
}

impl Case {
    /// The same table filled again, and bound as before, in the same list.
    fn again(&self) -> Case {
        Case { slot: self.slot, layout: self.layout.clone(), records: self.records.clone(), anew: false, binds: self.binds.clone(), plans: self.plans.clone() }
    }
}

fn case(c: &Cases, rng: &mut Rng, refusing: bool) -> Case {
    let slots = [1, 7, 30, 64, 65, 100][rng.of(6) as usize] + rng.of(8);
    // (The layout names its slots in any order, and not all of them.)
    let mut order: Vec<u32> = (0..slots).collect();
    for k in (1..slots as usize).rev() {
        order.swap(k, rng.of(k as u32 + 1) as usize);
    }
    let named = slots - rng.of(slots.min(4));
    let runs = [named / 2, named / 4, named - named / 2 - named / 4];
    let mut layout = vec![0u32; 6 + slots as usize];
    layout[2] = slots | runs[0] << 24;
    layout[3] = runs[1] << 8 | runs[2] << 24;
    let mut records = vec![([0u64; 4], false); slots as usize];
    let mut entries = Vec::new();
    for (class, n) in runs.into_iter().enumerate() {
        for _ in 0..n {
            let k = order[entries.len()];
            layout[6 + entries.len()] = k << 16;
            records[k as usize] = c.of[class][rng.of(c.of[class].len() as u32) as usize];
            entries.push((k, [ResourceType::Srv, ResourceType::Uav, ResourceType::Cbv][class]));
        }
    }
    let plans = (0..3)
        .map(|n| {
            // (A stage may read what the layout names as written: a read then.)
            let mut named: Vec<_> = entries
                .iter()
                .filter_map(|&(k, kind)| {
                    let (read, alone) = (rng.of(10) < 6, rng.of(4) == 0);
                    read.then_some((k, if kind == ResourceType::Uav && alone { ResourceType::Srv } else { kind }))
                })
                .collect();
            if refusing && n == 2 && rng.of(4) == 0 {
                named.push((slots + 1, ResourceType::Srv));
            } else if named.is_empty() {
                named.push((0, ResourceType::Srv));
            }
            let mut plan = Plan::of_table(&named);
            plan.tables[0].every_slot = refusing && n == 1 && rng.of(2) == 0;
            &*Box::leak(Box::new(plan))
        })
        .collect();
    let binds = (0..1 + rng.of(6))
        .map(|_| {
            let event = match rng.of(16) {
                0 | 1 => Event::Copied,
                2 | 3 => Event::Written(rng.of(SHARED)),
                4 => Event::Locked,
                5 | 6 => Event::Moved(rng.of(SHARED * 3)),
                7 => Event::Cut,
                8 => Event::GivenBack,
                _ => Event::Nothing,
            };
            let mut picks: Vec<u32> = (0..rng.of(3)).map(|_| rng.next() % (slots + u32::from(refusing))).collect();
            picks.sort_unstable();
            picks.dedup();
            (event, rng.of(3) as usize, picks)
        })
        .collect();
    Case { slot: rng.of(SLOTS as u32) as usize, layout: layout.into(), records, anew: rng.of(20) == 0, binds, plans }
}

/// What a bind gave and left: its words or why none, the list's uses and steps, the state's bits.
#[derive(Clone, PartialEq, Debug)]
struct Left {
    words: Result<Vec<u32>, td::Why>,
    uses: [u64; 3],
    steps: [usize; 5],
    last: Vec<Option<u32>>,
    bits: [Vec<(usize, u64)>; 7],
}

/// `other`: which views are at their other slot.
fn happens(event: Event, r: &mut Recorder, c: &Cases, other: &mut [bool]) {
    match event {
        Event::Nothing => {}
        Event::Copied => r.list.defer(|| {}),
        Event::Written(n) => {
            r.list.uses((0x7e20_0000_0000 + n as usize * 64) as This, &c.textures[n as usize], 0x8);
        }
        Event::Locked => crate::bufobj::opened_for_test(),
        Event::Moved(n) => {
            other[n as usize] ^= true;
            stage_case(&c.textures, n, other[n as usize]);
        }
        Event::Cut => r.state.part += 1,
        Event::GivenBack => {
            r.state.tables_done();
            r.state.tables_gone = false;
        }
    }
}

fn run_cases(b: &Bench, c: &Cases, all: &[Case], form: Form) -> Vec<Left> {
    let mut other = vec![false; SHARED as usize * 3];
    for n in 0..SHARED * 3 {
        stage_case(&c.textures, n, false);
    }
    let mut r = Recorder::new(form);
    let mut left = Vec::new();
    // What the list's binds named: whole until it ends, whatever came after.
    let mut named: Vec<(u32, Vec<u32>)> = Vec::new();
    let whole = |named: &mut Vec<(u32, Vec<u32>)>| {
        for (offset, words) in named.drain(..) {
            assert_eq!(td::words_from(offset, words.len()), words);
        }
    };
    r.state.set_heaps(&[std::ptr::from_ref(b.heap).cast_mut().cast()]);
    let mut row = Row::default();
    let mut steps = 0;
    // The steps since the last call.
    let since = |list: &HostList, steps: &mut usize| {
        let mut now = list.steps_for_test();
        (now[0], *steps) = (now[0] - *steps, now[0]);
        now
    };
    for case in all {
        if case.anew {
            whole(&mut named);
            r.end();
            r.state.set_heaps(&[std::ptr::from_ref(b.heap).cast_mut().cast()]);
            steps = 0;
        }
        // (A root slot's fills all lie at one address; the last slot's run past the heap's end.)
        let end = b.heap.end();
        let table = if case.slot == SLOTS - 1 { end - 8 * 32 } else { b.start + case.slot as u64 * 256 * 32 };
        for (k, record) in case.records.iter().enumerate().take(((end - table) / 32) as usize) {
            // SAFETY: records of the bench's heap, which this test alone uses now.
            unsafe { (table as *mut [u64; 4]).add(k).write(record.0) };
        }
        let layout = case.layout.as_ptr() as u64;
        let table = if matches!(form, Form::Own | Form::Native) {
            td::FLAT_HERE.set(Some(true));
            row.begin(case.slot, case.layout[2] as usize & 0xFFFF);
            for e in {
                let mut of = Vec::new();
                tablefill::entries(tablefill::Described::Transient(layout), &mut of).unwrap();
                of
            } {
                let (k, class) = (e & tablefill::INDEX, e >> tablefill::CLASS_SHIFT);
                let class = [Class::View, Class::Unordered, Class::Constant][class as usize];
                // (The slots of a context: a few, so that they hold the same view again, and another.)
                row.put(case.slot, class, (k % 24) as u16, k as u16, case.records[k as usize].0);
            }
            if form == Form::Native {
                // (A plan of the cases reads root slot 0.)
                row.tables[case.slot] = (0, larp_native::row::Table::Own { layout });
                r.state.fill_native(&r.list, false, 0, &mut row, case.slot, layout);
            } else {
                r.state.set_own_words(&r.list, false, case.slot as u32, &mut row, case.slot, layout);
            }
            row.address(case.slot)
        } else {
            tablefill::note(table, layout);
            r.state.set_table(false, case.slot as u32, table);
            table
        };
        for (event, plan, picks) in &case.binds {
            happens(*event, &mut r, c, &mut other);
            CAST_USE.with_borrow_mut(CastUse::clear);
            let bound = if form == Form::Native {
                r.state.table_for_test(&r.list, &mut row, case.plans[*plan]).ok_or(td::Why::Single)
            } else {
                bind_one(&mut r.state, &r.list, b.heap, table, case.slot, case.plans[*plan], picks, form)
            };
            let words = bound.map(|(offset, len)| {
                let words = td::words_from(offset, len).to_vec();
                named.push((offset, words.clone()));
                // (A slot of the list's own is another in each list: null or not.)
                let null = b.heap.host().unwrap().title_null();
                words.iter().enumerate().map(|(k, &w)| if case.records[k].1 && w != null && w >> 30 == 0 { u32::MAX } else { w }).collect()
            });
            left.push(Left {
                words,
                uses: [r.list.uses_key().1, r.list.texture_writes(), r.list.refresh_key().1],
                steps: since(&r.list, &mut steps),
                last: c.textures.iter().map(|t| r.list.last_use(t)).collect(),
                bits: bits(&r.state.seen),
            });
        }
    }
    whole(&mut named);
    r.end();
    left
}

/// Written views, buffers by their place and by a copy, entries picked by a constant, stages that cannot take a
/// table so, tables past the heap's end, a root slot filled again at one address, and every count that moves
/// between two binds: the flat pass gives the words, the uses, the steps and the bits of the published path (the
/// words alone behind a stage that cannot).
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn the_flat_pass_does_todays_work_in_every_case() {
    let _one = crate::softdevice::one();
    let b = bench();
    let c = cases(&b);
    let mut rng = Rng(0x1234_5678_9abc_def1);
    let (mut seen, mut fell, mut binds) = ([0usize; 5], [0usize; 2], 0);
    for round in 0..120 {
        // (The later rounds have stages that cannot take a table so.)
        let refusing = round >= 60;
        let all: Vec<Case> = (0..60).map(|_| case(&c, &mut rng, refusing)).collect();
        // (Host copies made at their first use are there for both.)
        if round == 0 {
            run_cases(&b, &c, &all, Form::Today);
        }
        let (again, flats) = (td::counted(td::C::Republished), td::counted(td::C::Flat));
        let flat = run_cases(&b, &c, &all, Form::Flat);
        seen[0] += (td::counted(td::C::Republished) - again) as usize;
        assert!(td::counted(td::C::Flat) > flats);
        let flats = td::counted(td::C::Flat);
        let mut today = run_cases(&b, &c, &all, Form::Today);
        assert_eq!(td::counted(td::C::Flat), flats);
        let mut at = 0;
        for (n, case) in all.iter().enumerate() {
            for (m, bind) in case.binds.iter().enumerate() {
                if refusing {
                    // (Behind a stage that could not take a table the published path makes the list's own entries
                    // again and asks for each entry again, the flat pass has them. So the words and the refusals are
                    // compared, and which textures the list has noted, not how often.)
                    let noted = |l: &Left| l.last.iter().map(Option::is_some).collect::<Vec<_>>();
                    assert_eq!(noted(&today[at]), noted(&flat[at]));
                    let Left { words, .. } = std::mem::replace(&mut today[at], flat[at].clone());
                    today[at].words = words;
                }
                if today[at] != flat[at] {
                    // (What a fault needs: the layout's entries, and for each bind what its stage reads and writes.)
                    println!("entries {:x?}", &case.layout[2..]);
                    for (k, b) in case.binds.iter().enumerate() {
                        let (plan, from) = (case.plans[b.1], at - m + k);
                        let of = &plan.tables[0];
                        println!("{b:?} reads {:x?} writes {:x?}: {:?} {:?}", plan.named_bits(of), plan.write_bits(of), today[from].steps, flat[from].steps);
                    }
                }
                assert_eq!(today[at], flat[at], "round {round}, table {n}, bind {m}, {bind:?}");
                match &flat[at].words {
                    Err(why) if !refusing => panic!("{why:?}"),
                    Err(td::Why::Reach) => fell[0] += 1,
                    Err(td::Why::SlotAlone) => fell[1] += 1,
                    Err(why) => panic!("{why:?}"),
                    Ok(words) => {
                        seen[1] += usize::from(words.contains(&u32::MAX));
                        // (By the class of the entry: both are places in the heap view.)
                        for (k, &w) in words.iter().enumerate() {
                            if w != u32::MAX && w & larp_shader::emit::BYTES_IN_HEAP != 0 {
                                seen[if crate::descriptor::staged_of(&case.records[k].0).is_some() { 2 } else { 3 }] += 1;
                            }
                        }
                    }
                }
                at += 1;
                binds += 1;
            }
        }
        seen[4] += flat.iter().map(|f| f.steps[0]).sum::<usize>();
    }
    println!("{binds} binds; passes again, own slots, bytes, constants by place, steps {seen:?}; past the end, slot alone {fell:?}");
    assert!(seen.iter().chain(&fell).all(|&n| n > 20));
}

/// The words the native recorder writes as it fills a table are those the bind's own pass finds in the same records, with the
/// same uses, steps and bits after each bind, whatever moves between.
#[test]
#[ignore = "the software device: LARP_WARP=1 LARP_NATIVE=1; run alone"]
fn the_recorders_words_are_the_flat_passs() {
    let _one = crate::softdevice::one();
    assert!(crate::cardspace::settles());
    let b = bench();
    let c = cases(&b);
    let mut rng = Rng(0x1357_9bdf_0246_8ace);
    let mut binds = 0;
    for round in 0..120 {
        let mut all: Vec<Case> = (0..90).map(|_| case(&c, &mut rng, round >= 60)).filter(|c| c.slot < larp_native::row::TABLES).collect();
        // (Tables filled again just as they were: left as they are.)
        for n in (1..all.len()).step_by(3) {
            if !all[n].anew {
                all[n] = all[n - 1].again();
            }
        }
        if round == 0 {
            run_cases(&b, &c, &all, Form::Flat);
        }
        let flat = run_cases(&b, &c, &all, Form::Flat);
        let own = run_cases(&b, &c, &all, Form::Own);
        assert_eq!(flat.len(), own.len());
        for (at, (flat, own)) in flat.iter().zip(&own).enumerate() {
            assert_eq!(flat, own, "round {round}, bind {at}");
        }
        binds += own.len();
    }
    println!("{binds} binds");
}

/// The native recorder's own way to the list, against the published path of all other draws: the same words for the programs,
/// the same last use of each texture and the same writes counted behind each bind, the same steps for the list's memory,
/// whatever moves between.
#[test]
#[ignore = "the software device: LARP_WARP=1 LARP_NATIVE=1; run alone"]
fn the_recorders_own_way_leaves_what_the_published_path_does() {
    let _one = crate::softdevice::one();
    assert!(crate::cardspace::settles());
    let b = bench();
    let c = cases(&b);
    let mut rng = Rng(0x2468_ace0_1357_9bdf);
    let mut binds = 0;
    for round in 0..120 {
        let mut all: Vec<Case> = (0..90).map(|_| case(&c, &mut rng, false)).filter(|c| c.slot < larp_native::row::TABLES).collect();
        for n in (1..all.len()).step_by(3) {
            if !all[n].anew {
                all[n] = all[n - 1].again();
            }
        }
        // (What a program picks by a constant it takes from the title's constants here.)
        all.iter_mut().flat_map(|c| &mut c.binds).for_each(|b| b.2.clear());
        if round == 0 {
            run_cases(&b, &c, &all, Form::Flat);
        }
        let flat = run_cases(&b, &c, &all, Form::Flat);
        let native = run_cases(&b, &c, &all, Form::Native);
        assert_eq!(flat.len(), native.len());
        for (at, (flat, native)) in flat.iter().zip(&native).enumerate() {
            assert!(native.words.is_ok(), "round {round}, bind {at}");
            assert_eq!(flat.words, native.words, "round {round}, bind {at}");
            assert_eq!((flat.uses[1], &flat.last, flat.steps), (native.uses[1], &native.last, native.steps), "round {round}, bind {at}");
        }
        binds += native.len();
    }
    println!("{binds} binds");
}

/// Tables a stage of [`run_stages`] binds.
const TOGETHER: usize = 3;

/// As [`run_cases`], but each stage binds all of its tables (`TOGETHER` cases, in an order of its own) under one
/// look at the counts, as `State::stage_lists` does. Also how many tables found a texture written since that look.
fn run_stages(b: &Bench, c: &Cases, all: &[Case], form: Form) -> (Vec<Left>, usize) {
    let mut other = vec![false; SHARED as usize * 3];
    for n in 0..SHARED * 3 {
        stage_case(&c.textures, n, false);
    }
    let mut r = Recorder::new(form);
    let (mut left, mut written, mut steps) = (Vec::new(), 0, 0);
    r.state.set_heaps(&[std::ptr::from_ref(b.heap).cast_mut().cast()]);
    for set in all.chunks_exact(TOGETHER) {
        if set[0].anew {
            r.end();
            r.state.set_heaps(&[std::ptr::from_ref(b.heap).cast_mut().cast()]);
            steps = 0;
        }
        let table = |slot: usize| b.start + slot as u64 * 256 * 32;
        for (slot, case) in set.iter().enumerate() {
            for (k, record) in case.records.iter().enumerate() {
                // SAFETY: records of the bench's heap, which this test alone uses now.
                unsafe { (table(slot) as *mut [u64; 4]).add(k).write(record.0) };
            }
            tablefill::note(table(slot), case.layout.as_ptr() as u64);
            r.state.set_table(false, slot as u32, table(slot));
        }
        for (turn, (event, plan, picks)) in set.iter().flat_map(|case| &case.binds).enumerate() {
            happens(*event, &mut r, c, &mut other);
            CAST_USE.with_borrow_mut(CastUse::clear);
            let now = r.state.ready_for_test(&r.list, b.heap, table(0)).1;
            let writes = r.list.texture_writes();
            for n in 0..TOGETHER {
                let slot = (turn + n) % TOGETHER;
                let case = &set[slot];
                let picks: Vec<u32> = picks.iter().copied().filter(|&k| (k as usize) < case.records.len()).collect();
                written += usize::from(r.list.texture_writes() != writes);
                let words = bind_under(&mut r.state, &r.list, b.heap, table(slot), slot, case.plans[*plan], &picks, form, now).map(|(offset, len)| {
                    let null = b.heap.host().unwrap().title_null();
                    let words = td::words_from(offset, len);
                    words.iter().enumerate().map(|(k, &w)| if case.records[k].1 && w != null && w >> 30 == 0 { u32::MAX } else { w }).collect()
                });
                let mut now = r.list.steps_for_test();
                (now[0], steps) = (now[0] - steps, now[0]);
                // (A path may leave bits a count has emptied to the next that asks for them.)
                r.state.seen.refreshes_now(&r.list);
                r.state.seen.textures_now(&r.list);
                left.push(Left {
                    words,
                    uses: [r.list.uses_key().1, r.list.texture_writes(), r.list.refresh_key().1],
                    steps: now,
                    last: c.textures.iter().map(|t| r.list.last_use(t)).collect(),
                    bits: bits(&r.state.seen),
                });
            }
        }
    }
    r.end();
    (left, written)
}

/// Several tables of one stage, one of which writes what another read before: the counts move inside the bind, and
/// the flat pass still does what the published path does, table by table.
///
/// The published path has room here for each table's group. Where another table's takes its place (one of 256, by a hash
/// of addresses that are others in each run) it does all of the table's work again, and so notes a read it had left
/// out behind a write of the same command. The flat pass has no such places: it does the work once, as that path does
/// where nothing takes the place.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn the_flat_pass_does_todays_work_with_several_tables_a_stage() {
    let _one = crate::softdevice::one();
    let b = bench();
    let c = cases(&b);
    let mut rng = Rng(0x0fed_cba9_8765_4321);
    crate::access::PLACES_FOR_TEST.set(1 << 16);
    let (mut binds, mut moved, mut differ) = (0, 0, 0);
    let mut first = None;
    for round in 0..60 {
        let all: Vec<Case> = (0..60).map(|_| case(&c, &mut rng, false)).collect();
        if round == 0 {
            run_stages(&b, &c, &all, Form::Today);
        }
        let flats = td::counted(td::C::Flat);
        let (flat, written) = run_stages(&b, &c, &all, Form::Flat);
        assert!(td::counted(td::C::Flat) > flats);
        let (today, _) = run_stages(&b, &c, &all, Form::Today);
        assert_eq!(today.len(), flat.len());
        for (n, (t, f)) in today.iter().zip(&flat).enumerate() {
            assert!(f.words.is_ok(), "{:?}", f.words);
            if t != f {
                differ += 1;
                first.get_or_insert_with(|| format!("round {round}, bind {n}: {t:?}\n{f:?}"));
            }
        }
        binds += flat.len();
        moved += written;
    }
    println!("{binds} binds, {moved} behind a texture written in the same stage, {differ} differ");
    crate::access::PLACES_FOR_TEST.set(256);
    assert_eq!(differ, 0, "{}", first.unwrap_or_default());
    assert!(moved > 100);
}

/// The one case by itself: table B reads a texture at stages before, table A then writes it in the stage that binds B
/// again behind it, under one look at the counts. Table C reads another texture, and is as it was throughout.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn a_table_read_before_and_written_in_the_stage_is_done_as_today() {
    let _one = crate::softdevice::one();
    let b = bench();
    let c = cases(&b);
    let make = |srv: &[u32], uav: Option<u32>, plans: [&[(u32, ResourceType)]; 2]| {
        let mut layout = vec![0u32; 6];
        let mut records = Vec::new();
        for &n in srv {
            records.push(c.of[0][n as usize]);
        }
        if let Some(n) = uav {
            records.push(c.of[1][n as usize]);
        }
        layout.extend((0..records.len() as u32).map(|k| k << 16));
        layout[2] = records.len() as u32 | (srv.len() as u32) << 24;
        layout[3] = u32::from(uav.is_some()) << 8;
        // (Three stages of reads, the third with A last; then A writes ahead of B; then as before, and once more.)
        let binds = [0, 0, 0, 1, 0, 0, 1].map(|plan| (Event::Nothing, plan, Vec::new())).to_vec();
        Case { slot: 0, layout: layout.into(), records, anew: true, binds, plans: plans.map(|p| &*Box::leak(Box::new(Plan::of_table(p)))).to_vec() }
    };
    let (read, write) = (ResourceType::Srv, ResourceType::Uav);
    let mut failed = Vec::new();
    for n in 0..SHARED {
        let (far, own) = ((n + 1) % SHARED, (n + 2) % SHARED);
        for (what, seen) in [("as it is", vec![n]), ("through another format", vec![SHARED + n]), ("both, beside another", vec![n, SHARED + n, far])] {
            for written in [n, own] {
                let reads: Vec<_> = (0..seen.len() as u32).map(|k| (k, read)).collect();
                let mut a = make(&[own], Some(written), [&[(0, read)], &[(1, write)]]);
                let mut t = make(&seen, None, [&reads, &reads]);
                let mut other = make(&[far, SHARED + far], None, [&[(0, read), (1, read)]; 2]);
                (t.binds, other.binds) = (Vec::new(), Vec::new());
                // (The stages are A's list; the other tables have none of their own.)
                a.anew = true;
                t.anew = false;
                other.anew = false;
                let set = [a, t, other];
                let (flat, moved) = run_stages(&b, &c, &set, Form::Flat);
                let (today, _) = run_stages(&b, &c, &set, Form::Today);
                assert!(moved > 0, "a texture is written inside a stage");
                for (k, (t, f)) in today.iter().zip(&flat).enumerate() {
                    assert!(f.words.is_ok());
                    if t != f {
                        failed.push(format!("texture {n} {what}, {} written: stage {}, table {}: uses {:?} {:?}, steps {:?} {:?}, last {:?} {:?}, bits the same {}",
                            if written == n { "it is" } else { "another is" }, k / TOGETHER, (k / TOGETHER + k) % TOGETHER, t.uses, f.uses, t.steps, f.steps, t.last, f.last, t.bits == f.bits));
                    }
                }
            }
        }
    }
    println!("{} binds differ", failed.len());
    assert!(failed.is_empty(), "{:#?}", &failed[..failed.len().min(4)]);
}

#[path = "flatbench_source.rs"]
mod source;

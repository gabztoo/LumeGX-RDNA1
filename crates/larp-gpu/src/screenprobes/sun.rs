//! The sun in the title's cache (`crate::swrtsun`, `swrt_sun.hlsli`): behind the title's program that asks for each of its cells whether
//! the sun reaches it, which without ray tracing says "yes" for all, ours asks our tree and writes its answers over the title's.
use super::places::{CELLS_A_LEVEL, Kind, LEVELS_LEAST, Place};
use super::rays::{SHADED, readback, wait};
use super::*;
use crate::draw::State;

static CODE: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/sun_begin.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/sun_pick.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/sun_walk.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/sun_write.dxil")),
];
/// The rays a frame (`SUN_ASKED`), the cells of the title's grid, and our own buffer: the head, the asks, two words a cell of two levels.
const ASKED: u64 = 1024;
const CELLS: u64 = 5 * 32768;
const BYTES: u64 = 80 + ASKED * 4 + 2 * 32768 * 8;
/// Which of the title's counts is that of the cells rays have asked for that have no light of their own yet: its root constant for that
/// list, plain numbers. The other list is that of all cells in use, two words each, and comes first in a frame.
const ASKED_FOR: u32 = 16;
/// The slots of the trace's constants (`value`, `count`, `width`, `probes`, `unused3`).
const C_FRAME: u32 = 0;
const C_COUNT: u32 = 1;
const C_WIDTH: u32 = 2;
const C_PROBES: u32 = 4;
const C_BYTES: u32 = 20;
const ROOT_CONSTANTS: u32 = 0;
const ROOT_TREE: u32 = 1;
const ROOT_TABLE: u32 = 2;
const ROOT_READ: u32 = 3;
const ROOT_OWN: u32 = 7;
const ALL: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON);

pub(super) struct Passes {
    root: ID3D12RootSignature,
    begin: ID3D12PipelineState,
    pick: ID3D12PipelineState,
    walk: ID3D12PipelineState,
    write: ID3D12PipelineState,
    own: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

pub(super) fn passes(device: &ID3D12Device) -> Option<&'static Passes> {
    static MADE: OnceLock<Option<Passes>> = OnceLock::new();
    MADE.get_or_init(|| {
        if CODE.iter().any(|c| c.is_empty()) {
            tracing::error!("daylight: this build has no programs for it (no dxc when it was made)");
            return None;
        }
        Passes::new(device, CODE).map_err(|e| tracing::error!("daylight: its programs or memory could not be had ({e}): the sun in rooms from the cascades (LARP_SWRT_DAYLIGHT)")).ok()
    })
    .as_ref()
}

impl Passes {
    fn new(device: &ID3D12Device, code: [&'static [u8]; 4]) -> windows::core::Result<Passes> {
        // The cells' bytes (u5).
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: 1,
            BaseShaderRegister: 5,
            RegisterSpace: 3,
            OffsetInDescriptorsFromTableStart: 0,
        };
        let ours = |kind, register| D3D12_ROOT_PARAMETER {
            ParameterType: kind,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 3 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        let mut params = vec![
            crate::host::root_param_constants(0, CONSTANTS),
            root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 7),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        params.extend((0..4).map(|k| ours(D3D12_ROOT_PARAMETER_TYPE_SRV, k)));
        params.push(ours(D3D12_ROOT_PARAMETER_TYPE_UAV, 0));
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() };
        // SAFETY: the description points at live parameters and their range; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (device.CreateRootSignature(0, bytes)?, bytes.to_vec())
        };
        let made = |k: usize| crate::pipeline::ours_compute(device, &root, &bytes, code[k]);
        Ok(Passes { begin: made(0)?, pick: made(1)?, walk: made(2)?, write: made(3)?, own: stateless(device, BYTES)?, root })
    }

    /// Our root signature with all bound: the table with the bytes' view, the tree with its bytes, the title's list, frame constants,
    /// counts and sun, and which list it is.
    fn bind(&self, l: &ID3D12GraphicsCommandList, (heap, table): (&ID3D12DescriptorHeap, u64), (tree, bytes): (&ID3D12Resource, u32), reads: [u64; 4], of: &Of) {
        // SAFETY: an open list; live buffers, which the caller's list keeps.
        unsafe {
            l.SetDescriptorHeaps(&[Some(heap.clone())]);
            l.SetComputeRootSignature(&self.root);
            l.SetComputeRootDescriptorTable(ROOT_TABLE, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table });
            l.SetComputeRootUnorderedAccessView(ROOT_TREE, tree.GetGPUVirtualAddress());
            for (p, at) in (ROOT_READ..).zip(reads) {
                l.SetComputeRootShaderResourceView(p, at);
            }
            l.SetComputeRootUnorderedAccessView(ROOT_OWN, self.own.GetGPUVirtualAddress());
            for (at, v) in [(C_FRAME, of.frame), (C_COUNT, of.count), (C_WIDTH, u32::from(of.count != ASKED_FOR)), (C_PROBES, of.room), (C_BYTES, bytes)] {
                l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, v, at);
            }
        }
    }
}

/// A list of the title's: which of its counts is its own, the words it has room for, and the frame.
struct Of {
    count: u32,
    room: u32,
    frame: u32,
}

/// The frames without a gap in which our answers were written, first and last.
static SINCE: Mutex<(u64, u64)> = Mutex::new((0, 0));
/// From the third of them on the card's own word counts, whether every cell in reach has an answer (`SUN_THERE`: 6,000 of them at the
/// couch, 512 a frame); and so many frames are no gap.
const UNTIL: u64 = 2;
const GAP: u64 = 4;
fn since(had: (u64, u64), now: u64) -> (u64, u64) {
    if had.1 != 0 && now.saturating_sub(had.1) <= GAP { (had.0, now) } else { (now, now) }
}
fn there(had: (u64, u64), now: u64) -> bool {
    had.1 != 0 && now.saturating_sub(had.1) <= GAP && now - had.0 >= UNTIL
}
/// What the passes over the title's cache and world probes are told in the low bits beside the tree's bytes: 1 the cells' bytes for the
/// sun are ours, once the card finds an answer for all of them (until then it stays with the cascades), 2 the sky is where a room's rays leave upwards,
/// 4 cloth is lit from behind; and 8, whatever the others, cells inside walls are known.
pub(super) fn told() -> u32 {
    let inside = u32::from(crate::swrtsun::inside()) << 3;
    if !crate::swrtsun::on() {
        return inside;
    }
    inside | 2 | u32::from(crate::swrtsun::cloth()) << 2 | u32::from(there(*SINCE.lock().unwrap_or_else(|e| e.into_inner()), crate::frame::current()))
}

/// Of the title's table: the list (of all cells in use, two words each: the cell and its tile), its frame's constants, its counts, the
/// sun, and the cells' bytes, which alone it writes.
pub(super) const IN_USE: [Place; 5] = [
    Place(1, 0, Kind::Read, 8, 8, "list of cells"),
    Place(0, 20, Kind::Read, 0, 0x734, "frame's constants"),
    Place(1, 2, Kind::Read, 0, 17 * 4, "counts"),
    Place(1, 1, Kind::Read, 0, 284, "sun"),
    Place(1, 6, Kind::Written, 0, LEVELS_LEAST * CELLS_A_LEVEL, "cells' bytes"),
];
/// The same with the list of the cells only asked for: a word each.
pub(super) const ASKED_ONLY: [Place; 5] = [Place(1, 5, Kind::Read, 4, 4, "list of cells asked for"), IN_USE[1], IN_USE[2], IN_USE[3], IN_USE[4]];

/// The title has just dispatched its cells' rays to the sun with `args` (its arguments and where they lie), over the list whose count is
/// the `count`th: ours over its answers.
pub(crate) fn traced(list: &HostList, state: &mut State, views: &Views, args: (&ID3D12Resource, u64), count: u32) {
    let _time = titlelamps::span(titlelamps::Part::Bounce);
    // (The title has just written "lit" for all: where ours do not follow it, the cascades have the sun again at once.)
    if over(list, state, views, args, count).is_none() {
        *SINCE.lock().unwrap_or_else(|e| e.into_inner()) = (0, 0);
    }
}
fn over(list: &HostList, state: &mut State, views: &Views, args: (&ID3D12Resource, u64), count: u32) -> Option<()> {
    let device = &crate::host::host()?.device;
    let (pass, t, (tree, bytes)) = (pass(device)?, passes(device)?, crate::swrt::buffer()?);
    let in_use = count != ASKED_FOR;
    let places = if in_use { &IN_USE } else { &ASKED_ONLY };
    let of = |k: usize| MISSING.or_say(places::words_at(list, views, &places[k]), &places[k], PASS, SO);
    let (items, grid, many, sun, cells) = (of(0)?, of(1)?, of(2)?, of(3)?, of(4)?);
    if many.len < (u64::from(count) + 1) * 4 {
        MISSING.say(PASS, "count of the list", SO);
        return None;
    }
    let list7 = list.list().cast::<ID3D12GraphicsCommandList7>().ok()?;
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    let now = crate::frame::current();
    let of = Of { count, room: (items.len / if in_use { 8 } else { 4 }).min(CELLS) as u32, frame: now as u32 };
    let counts = crate::swrttitle::counts();
    // SAFETY: a slot of our heap; live resources, which the list keeps below; an open list.
    unsafe {
        device.CreateUnorderedAccessView(&cells.shadow.buffer, None::<&ID3D12Resource>, Some(&bounce::marks_view(&cells)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu });
        wait(&list7, ALL, ALL);
        crate::cardzones::own(list, "layer: title light, cache's sun");
        t.bind(l, (&pass.heap_of(table), table), (tree, crate::swrt::told_of(bytes) & !31 | if counts { 0 } else { crate::swrttitle::UNCOUNTED }), [items.gpu(), grid.gpu(), many.gpu(), sun.gpu()], &of);
        l.SetPipelineState(&t.begin);
        l.Dispatch(1, 1, 1);
        wait(&list7, SHADED, SHADED);
        l.SetPipelineState(&t.pick);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, args.0, args.1, None, 0);
        wait(&list7, SHADED, SHADED);
        l.SetPipelineState(&t.walk);
        l.Dispatch(ASKED as u32 / 64, 1, 1);
        wait(&list7, SHADED, SHADED);
        l.SetPipelineState(&t.write);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, args.0, args.1, None, 0);
        wait(&list7, ALL, ALL);
    }
    if in_use {
        counted(list, device, &list7, &t.own, counts);
        let mut kept = SINCE.lock().unwrap_or_else(|e| e.into_inner());
        *kept = since(*kept, now);
    }
    list.keep(tree);
    list.keep(&t.own);
    list.keep(args.0);
    cells.shadow.gpu_writes(list, cells.address, cells.len);
    for w in [&items, &grid, &many, &sun, &cells] {
        list.hold_copy(&w.shadow);
    }
    state.after_foreign(list);
    Some(())
}

static MISSING: places::Missing = places::Missing::new();
const PASS: &str = "daylight";
const SO: &str = "there the sun in rooms is the cascades' (LARP_SWRT_DAYLIGHT)";

/// The words of the head, and the first of the counts in it (`SUN_COUNTS`).
const WORDS: usize = 16;
const COUNTS: usize = 4;
const OLDEST: usize = 12;
/// The counts, back from the card every few seconds.
struct Counted(ID3D12Resource, u64);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Counted {}
impl Drop for Counted {
    fn drop(&mut self) {
        // SAFETY: our readback buffer of so many words, which nothing writes any more.
        let now = unsafe {
            let mut data = std::ptr::null_mut();
            if self.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 4 * WORDS }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let words = data.cast::<[u32; WORDS]>().read_unaligned();
            self.0.Unmap(0, Some(&D3D12_RANGE::default()));
            words
        };
        // (They only grow, and go round.)
        static LAST: Mutex<Option<([u32; WORDS], u64)>> = Mutex::new(None);
        let Some((before, frame)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((now, self.1)).filter(|l| l.1 < self.1) else { return };
        let of = self.1 - frame;
        // (All but the last are of one frame of them, `crate::swrttitle::counts`.)
        let each = |k: usize| f64::from(now[COUNTS + k].wrapping_sub(before[COUNTS + k])) / if k == 6 { of as f64 } else { 1.0 };
        tracing::info!(
            "daylight: a frame of the last {of}: {:.1} rays to the sun, {:.1} of them stopped, the oldest answer {} frames old; of the title's cells {:.0} written as lit, {:.0} as in shade, {:.0} as not known (too far, too coarse, or new); {:.0} new ones had to wait for their ray; in {:.0} % of the frames all had their answer, in the others the sun is the cascades'. \
             Card time (LARP_CARD_TIMES=1) is under layer: title light, cache's sun",
            each(0), each(1), now[OLDEST], each(2), each(3), each(4), each(5), each(6) * 100.0,
        );
    }
}
fn counted(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, own: &ID3D12Resource, counts: bool) {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let frame = FRAMES.fetch_add(1, Relaxed) + 1;
    if !counts {
        return;
    }
    let Some(back) = readback(device, 4 * WORDS as u64) else { return };
    // SAFETY: an open list; both buffers live, the range inside them.
    unsafe { list.list().CopyBufferRegion(&back, 0, own, 0, 4 * WORDS as u64) };
    wait(list7, ALL, ALL);
    list.hold(Box::new(Counted(back, frame)));
}

#[cfg(test)]
mod tests {
    use super::super::worldcache::tests::Card;
    use super::*;
    use crate::swrt::tree::{Triangle, tests as trees};
    use bounce::tests::{a_tree, house, open_house};

    #[test]
    fn the_cells_answers_are_taken_once_all_have_one() {
        let mut had = (0, 0);
        assert!(!there(had, 100));
        assert!(!there(since((100, 100), 101), 101));
        for now in (100..=118).chain([121]) {
            had = since(had, now);
        }
        assert_eq!(had, (100, 121));
        assert!(there(had, 121) && there(had, 125) && !there(had, 126), "until they are no longer written");
        had = since(had, 130);
        assert!(had == (130, 130) && !there(had, 131), "and then from the start again");
    }

    /// The buffers the title's two programs for it have in their tables, by the resource lists in the programs themselves and as wide as
    /// recorded: all are found there, and none is taken for one of another kind or width.
    #[test]
    fn the_titles_table_has_what_we_ask_for() {
        use places::{Wrong, tests::placed, view_at};
        let at = |k: u64| (1 << 24) + (k << 20);
        // (The program with the far things has one more, which we do not read: 3.)
        for far in [true, false] {
            let mut table: Vec<(&'static str, u8, u32, View)> = vec![("compute", 0, 20, placed(false, at(20), 1, 2044)), ("compute", 1, 0, placed(false, at(0), 32768, 8)), ("compute", 1, 1, placed(false, at(1), 1, 340))];
            table.extend([(2u32, 64, 4), (4, 32768, 4), (5, 163_840, 4)].map(|(k, n, stride)| ("compute", 1, k, placed(false, at(u64::from(k)), n, stride))));
            table.extend(far.then(|| ("compute", 1, 3, placed(false, at(3), 64, 4))));
            table.push(("compute", 1, 6, placed(true, at(6), 163_840, 1)));
            table.push(("compute", 1, 7, View::Constant(at(7), 256)));
            for place in IN_USE.iter().chain(&ASKED_ONLY) {
                assert!(view_at(&table, place).is_ok(), "{place:?}: {:?}", view_at(&table, place).err());
            }
            for (at, with, why) in [((1, 1), View::Constant(0x1000, 4096), Wrong::Kind), ((1, 0), placed(false, at(0), 65536, 4), Wrong::Width(4)), ((1, 6), placed(false, at(6), 163_840, 1), Wrong::Kind)] {
                let mut other = table.clone();
                other.iter_mut().find(|v| (v.1, v.2) == at).expect("it is there").3 = with;
                let wrong: Vec<Wrong> = IN_USE.iter().filter_map(|p| view_at(&other, p).err()).collect();
                assert_eq!(wrong, [why]);
            }
        }
    }

    /// The rooms of `bounce::tests`, one open above, and the sun high at the side: each cell in use of the two finest levels has within
    /// some frames what asking each triangle says of its middle, coarser ones "not known", and no other is written. A window of the title's
    /// that has moved with the camera asks for none of them again; a ceiling that has come is there sixteen frames later.
    #[test]
    fn the_sun_reaches_what_nothing_stands_before() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [CODE[0], CODE[1], include_bytes!(concat!(env!("OUT_DIR"), "/sun_walk_small.dxil")), include_bytes!(concat!(env!("OUT_DIR"), "/sun_write_small.dxil"))];
        if small[2].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_sun(Card::software(), small);
    }
    /// The same on the card, by the programs of play.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_sun"]
    fn the_cards_sun_reaches_what_nothing_stands_before() {
        the_sun(Card::new(), CODE);
    }

    fn the_sun(card: Card, code: [&'static [u8]; 4]) {
        let (eye, about) = ([100.0f32, 200.0, 10.0], [100.25f32, 199.75, 10.125]);
        // The title's grid: levels of 32 cells a side, half a metre wide, a metre, and so on, each about a place on whole cells.
        let mids = |moved: f32| -> [[f32; 4]; 5] { std::array::from_fn(|l| if l == 0 { [3.0 + moved, 4.5, 1.5, 8.0] } else { [4.0, 4.0, 2.0, 8.0 * (1 << l) as f32] }) };
        let grid = |moved: f32| {
            let mut grid = vec![0u32; 0x734 / 4];
            let mut put = |at: usize, v: &[u32]| grid[at / 4..][..v.len()].copy_from_slice(v);
            put(944, &eye.map(f32::to_bits));
            put(0x58c, &[32, 32]);
            mids(moved).iter().enumerate().for_each(|(l, m)| put(0x594 + l * 16, &m.map(f32::to_bits)));
            mids(moved).iter().enumerate().for_each(|(l, m)| put(0x5f0 + l * 16, &[m[3].to_bits()]));
            grid
        };
        let place = |word: u32| -> [f32; 3] {
            let (m, at) = (mids(0.0)[word as usize / 32768], word % 32768);
            std::array::from_fn(|k| m[k] + m[3] * (([at >> 10, at >> 5 & 31, at & 31][k] as f32 + 0.5) / 16.0 - 1.0))
        };
        // (Every eleventh cell of the finest level but those at its first side, some of the next, and a few of a coarse one.)
        let used: Vec<u32> = (2048..32768).step_by(11).chain((32768..65536).step_by(37)).chain((98304..98400).step_by(3)).collect();
        let light = [0.3f32, -0.4, -0.85];
        let mut sun = vec![0u32; 80];
        sun[68..71].copy_from_slice(&light.map(f32::to_bits));
        let mut many = vec![0u32; 20];
        (many[11], many[ASKED_FOR as usize]) = (used.len() as u32, 5);

        // (The list of all cells in use: the level in the upper bits, then the cell's tile, which is no cell. As recorded.)
        let pairs = |of: &[u32]| -> Vec<u32> { of.iter().flat_map(|w| [w / 32768 << 29 | w % 32768, 5]).collect() };
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let buffer = |w: &[u32]| card.buffer(&bytes(w));
        let t = Passes::new(&card.device, code).expect("the programs");
        let (items, many, sun, cells) = (buffer(&pairs(&used)), buffer(&many), buffer(&sun), card.buffer(&vec![7u8; CELLS as usize]));
        let (cpu, table) = card.pass.table(&card.device);
        let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R8_UINT,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: CELLS as u32, ..Default::default() } },
        };
        // SAFETY: a slot of the pass's heap; a live buffer.
        unsafe { card.device.CreateUnorderedAccessView(&cells, None::<&ID3D12Resource>, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu }) };
        let at = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let run = |tree: &(ID3D12Resource, u32), grid: &ID3D12Resource, items: &ID3D12Resource, of: Of, steps: &[(&ID3D12PipelineState, u32)]| {
            t.bind(&card.list, (&card.pass.heap_of(table), table), (&tree.0, tree.1), [at(items), at(grid), at(&many), at(&sun)], &of);
            for &(pso, groups) in steps {
                // SAFETY: an open list with all bound.
                unsafe {
                    card.list.SetPipelineState(pso);
                    card.list.Dispatch(groups, 1, 1);
                }
                card.uav_barrier();
            }
            card.run();
        };
        let trees_of = |house: &[Vec<Triangle>]| {
            let all = a_tree(house, eye, about);
            (buffer(&all), all.len() as u32 * 4)
        };
        // (More groups than the list has cells for: the rest does nothing.)
        let groups = used.len() as u32 / 32 + 9;
        let frame = |tree: &(ID3D12Resource, u32), grid: &ID3D12Resource, items: &ID3D12Resource, frame: u32| {
            let of = Of { count: 11, room: used.len() as u32, frame };
            run(tree, grid, items, of, &[(&t.begin, 1), (&t.pick, groups), (&t.walk, ASKED as u32 / 64), (&t.write, groups)]);
        };
        let toward = light.map(|v| -v / trees::dot(light, light).sqrt());
        let right = |house: &[Vec<Triangle>], what: &str| {
            let now = card.read(&cells, 0, CELLS);
            let (mut lit, mut stopped, mut other) = (0, 0, 0);
            for &w in &used {
                let is = now[w as usize];
                if w >= 65536 {
                    assert_eq!(is, 255, "{what}: a coarse cell");
                    continue;
                }
                let from = place(w);
                let off: [f32; 3] = std::array::from_fn(|k| from[k] + eye[k] - about[k]);
                if trees::dot(off, off).sqrt() > 24.0 {
                    assert_eq!(is, 255, "{what}: a cell the tree does not reach");
                    continue;
                }
                let met = house.iter().flatten().any(|t| trees::meets(from, toward, t).is_some());
                (lit, stopped) = (lit + u32::from(!met), stopped + u32::from(met));
                other += u32::from(is != if met { 0 } else { 128 });
            }
            println!("{what}: {lit} lit, {stopped} stopped, {other} otherwise than each triangle asked");
            assert!(lit > 300 && stopped > 300 && other <= 4, "{what}");
            assert!((0..CELLS as u32).filter(|w| used.binary_search(w).is_err()).all(|w| now[w as usize] == 7), "{what}: no other cell is written");
        };

        let (open, closed) = (open_house(), house());
        let (open_at, closed_at, still) = (trees_of(&open), trees_of(&closed), buffer(&grid(0.0)));
        frame(&open_at, &still, &items, 1);
        let now = card.read(&cells, 0, CELLS);
        assert_eq!(used.iter().filter(|&&w| now[w as usize] != 255).count(), 512, "as many new ones as there are rays for them");
        let all_there = |tree: &(ID3D12Resource, u32)| u32::from_le_bytes(card.read(&tree.0, u64::from(tree.1) - 262_144 - 16, 4).try_into().expect("a word"));
        frame(&open_at, &still, &items, 2);
        assert_eq!(all_there(&open_at), 0, "cells wait: the sun is the cascades'");
        (3..=9).for_each(|k| frame(&open_at, &still, &items, k));
        assert_eq!(all_there(&open_at), 0, "it waits for so many whole lists");
        (10..=32).for_each(|k| frame(&open_at, &still, &items, k));
        right(&open, "one room open");
        assert_eq!(all_there(&open_at), 1, "all have their answer");

        // The window a metre on: the same places under other numbers.
        let moved = buffer(&grid(1.0));
        let there: Vec<u32> = used.iter().map(|&w| if w < 32768 { w - 2048 } else { w }).collect();
        frame(&open_at, &moved, &buffer(&pairs(&there)), 33);
        let head = |k: u64| u32::from_le_bytes(card.read(&t.own, k * 4, 4).try_into().expect("a word"));
        assert_eq!(head(0), 0, "none is new");
        assert!((1..=512).contains(&head(1)), "a sixteenth asks again: {}", head(1));

        // A cut to a place next door: the cascades from the next frame on, and ours again only once all have been there for ten frames.
        let next_door = buffer(&grid(16.0));
        (34..=35).for_each(|k| frame(&open_at, &next_door, &items, k));
        assert_eq!(all_there(&open_at), 0, "a cut: the sun is the cascades'");
        let back = (36..=80).find(|&k| {
            frame(&open_at, &next_door, &items, k);
            all_there(&open_at) == 1
        });
        assert!(back.is_some_and(|k| (54..=70).contains(&k)), "and then ours again: {back:?}");

        // A tree not whole as far as the sun is asked: what it does not stop has no answer, and is the cascades'.
        let mut short = a_tree(&open, eye, about);
        short[crate::swrt::tree::WHOLE] = 14f32.to_bits();
        let short = (buffer(&short), short.len() as u32 * 4);
        let forgotten = card.buffer(&vec![0u8; BYTES as usize]);
        // SAFETY: an open list; live buffers of that size.
        unsafe { card.list.CopyBufferRegion(&t.own, 0, &forgotten, 0, BYTES) };
        card.run();
        (81..=114).for_each(|k| frame(&short, &still, &items, k));
        assert_eq!(all_there(&short), 0, "no answer: the sun is the cascades'");

        let none = card.buffer(&vec![7u8; CELLS as usize]);
        // SAFETY: an open list; live buffers of that size.
        unsafe { card.list.CopyBufferRegion(&cells, 0, &none, 0, CELLS) };
        card.run();
        (115..=150).for_each(|k| frame(&closed_at, &still, &items, k));
        right(&closed, "the ceiling is there");

        // The title's other list, plain numbers: five cells, of which one is of a coarse level and one of none.
        let (fine, coarse) = (used[100], *used.iter().find(|&&w| w > 32768 + 16000).expect("one of the next level"));
        let new = buffer(&[used[0], fine, coarse, 3 * 32768 + 9, 6 * 32768 + 9, 77]);
        run(&closed_at, &still, &new, Of { count: ASKED_FOR, room: 6, frame: 151 }, &[(&t.write, 1)]);
        let after = card.read(&cells, 0, CELLS);
        assert_eq!((after[3 * 32768 + 9], after[77], after[9]), (255, 7, 7));
        assert!([used[0], fine, coarse].iter().all(|&w| after[w as usize] != 7));
    }
}

//! The further bounce (`crate::swrtfill`, `swrt_fill.hlsli`): behind the title's program for its cache's rays, which without ray
//! tracing writes "nothing met" for each, ours walks the same rays through our tree and writes what they meet, for cells in rooms.
//! Before the title gives the cells their rooms ours says what those hits said. The title's programs light, filter and keep it.
use super::places::{CACHE_LEAST, CELLS_A_LEVEL, Kind, LEVELS_LEAST, Place};
use super::rays::{SHADED, readback, wait};
use super::*;
use crate::draw::State;

static CODE: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/fill_vote.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/fill_ask.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/fill_sum.dxil")),
];
/// The same where cells outdoors are filled too, by night (`LARP_SWRT_STREET`).
static STREET: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_street.dxil")),
    CODE[1],
    include_bytes!(concat!(env!("OUT_DIR"), "/fill_ask_street.dxil")),
    CODE[3],
];
/// The probes a frame there is room for (`FILL_MOST`) and the bytes of our own buffer: the counts, then three words a probe.
const PROBES: u64 = 1024;
const BYTES: u64 = 4 * WORDS as u64 + PROBES * 12;
/// The words of counts, and the first of those of the cells' light (`FILL_LIGHT`).
const WORDS: usize = 48;
const LIGHT: usize = 16;
/// The slot of the trace's constants with the tree's bytes (`unused3`).
const C_BYTES: u32 = 20;
const ROOT_CONSTANTS: u32 = 0;
const ROOT_TREE: u32 = 1;
const ROOT_TABLE: u32 = 2;
/// The first of the title's buffers read (t0 to t4) and written (u0 to u5) of the shader's space 1.
const ROOT_READ: u32 = 3;
const ROOT_WRITTEN: u32 = 8;
const ALL: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON);

pub(super) struct Passes {
    root: ID3D12RootSignature,
    walk: ID3D12PipelineState,
    vote: ID3D12PipelineState,
    ask: ID3D12PipelineState,
    sum: ID3D12PipelineState,
    own: ID3D12Resource,
    spare: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

pub(super) fn passes(device: &ID3D12Device) -> Option<&'static Passes> {
    static MADE: OnceLock<Option<Passes>> = OnceLock::new();
    MADE.get_or_init(|| {
        if CODE.iter().any(|c| c.is_empty()) {
            tracing::error!("bounce: this build has no programs for it (no dxc when it was made)");
            return None;
        }
        Passes::new(device, if crate::swrtstreet::on() { STREET } else { CODE }).map_err(|e| tracing::error!("bounce: its programs or memory could not be had ({e}): no light from surface to surface (LARP_SWRT_BOUNCE)")).ok()
    })
    .as_ref()
}

fn in_space(kind: D3D12_ROOT_PARAMETER_TYPE, register: u32) -> D3D12_ROOT_PARAMETER {
    D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 1 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

impl Passes {
    fn new(device: &ID3D12Device, code: [&'static [u8]; 4]) -> windows::core::Result<Passes> {
        // The cells' marks (u6) and the distances (u7).
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
            NumDescriptors: 2,
            BaseShaderRegister: 6,
            RegisterSpace: 1,
            OffsetInDescriptorsFromTableStart: 0,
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
        params.extend((0..5).map(|k| in_space(D3D12_ROOT_PARAMETER_TYPE_SRV, k)));
        params.extend((0..6).map(|k| in_space(D3D12_ROOT_PARAMETER_TYPE_UAV, k)));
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
        Ok(Passes { walk: made(0)?, vote: made(1)?, ask: made(2)?, sum: made(3)?, own: stateless(device, BYTES)?, spare: stateless(device, 65536)?, root })
    }

    /// Our root signature with every buffer view set: `views` by root parameter, a spare buffer elsewhere.
    fn bind(&self, l: &ID3D12GraphicsCommandList, table: Option<(&ID3D12DescriptorHeap, u64)>, views: &[(u32, u64)]) {
        // SAFETY: an open list; live buffers, which the caller's list keeps.
        unsafe {
            if let Some((heap, _)) = table {
                l.SetDescriptorHeaps(&[Some(heap.clone())]);
            }
            l.SetComputeRootSignature(&self.root);
            if let Some((_, at)) = table {
                l.SetComputeRootDescriptorTable(ROOT_TABLE, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: at });
            }
            let spare = self.spare.GetGPUVirtualAddress();
            let of = |p: u32| views.iter().find(|v| v.0 == p).map_or(spare, |v| v.1);
            l.SetComputeRootUnorderedAccessView(ROOT_TREE, of(ROOT_TREE));
            for p in ROOT_READ..ROOT_WRITTEN {
                l.SetComputeRootShaderResourceView(p, of(p));
            }
            for p in ROOT_WRITTEN..ROOT_WRITTEN + 6 {
                l.SetComputeRootUnorderedAccessView(p, of(p));
            }
        }
    }
}

/// The cells' marks as the last gather bound them, and its frame. The title keeps them in one place; its lists are recorded by several
/// threads, so the gather this frame's marks belong to may be recorded behind them.
static MARKS: Mutex<Option<(Words, u64)>> = Mutex::new(None);
/// How many frames old they may be.
const MARKS_AGE: u64 = 3;

pub(super) fn marks_view(marks: &Words) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R8_UINT,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { FirstElement: marks.shadow.offset(marks.address), NumElements: marks.len as u32, ..Default::default() },
        },
    }
}

/// A constant view's bytes where the card has them: the title's programs write this block.
pub(super) fn constants(list: &HostList, views: &Views, slot: u8, entry: u32) -> Option<Words> {
    let &View::Constant(address, len) = view(views, slot, entry)? else { return None };
    let len = u64::from(len);
    let shadow: Arc<crate::shadow::Shadow> = (*crate::shadow::found(address, len)?).clone();
    shadow.refresh(list, address, len, crate::askwhy::Ask::sized(crate::askwhy::Who::TableCbv, len));
    Some(Words { shadow, address, len })
}

/// Of the program's own table: the list (a cell and its tile; it has room for as many as we take in a frame, for the card reads it without a
/// check of its end), the frame's constants, its own, the records, the marks, the counts and the distances.
pub(super) const PLACES: [Place; 7] = [
    Place(1, 0, Kind::Read, 8, PROBES * 8, "cache's list"),
    Place(0, 20, Kind::Read, 0, 0x734, "frame's constants"),
    Place(1, 17, Kind::Constants, 0, 0x58, "cache's constants"),
    Place(1, 10, Kind::Written, 0, CACHE_LEAST * 384, "cache's records"),
    Place(1, 8, Kind::Written, 0, LEVELS_LEAST * CELLS_A_LEVEL, "cache's marks"),
    Place(1, 9, Kind::Written, 0, CACHE_LEAST * 4, "cache's counts"),
    Place(1, 15, Kind::Written, 0, 0, "cache's distances"),
];

/// The title has just dispatched its cache's rays with `args` (its arguments and where they lie): ours over them.
pub(crate) fn gathered(list: &HostList, state: &mut State, views: &Views, args: (&ID3D12Resource, u64)) {
    let _time = titlelamps::span(titlelamps::Part::Bounce);
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let (Some(pass), Some(t), Some((tree, bytes))) = (pass(device), passes(device), crate::swrt::buffer()) else { return };
    let of = |k: usize| MISSING.or_say(places::words_at(list, views, &PLACES[k]), &PLACES[k], PASS, SO);
    let (Some(items), Some(grid), Some(told), Some(records), Some(marks), Some(counts)) = (of(0), of(1), of(2), of(3), of(4), of(5)) else { return };
    let Some(far) = MISSING.or_say(places::picture_at(views, &PLACES[6]), &PLACES[6], PASS, SO) else { return };
    if !places::laid_out(&far.texture, 10) {
        return missing("distances, tiles of ten");
    }
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    let slot = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * pass.step) as usize };
    let logged = crate::swrttitle::counts();
    // SAFETY: slots of our heap; live resources, which the list keeps below; an open list.
    unsafe {
        device.CreateUnorderedAccessView(&marks.shadow.buffer, None::<&ID3D12Resource>, Some(&marks_view(&marks)), slot(0));
        device.CreateUnorderedAccessView(&far.texture, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16_FLOAT)), slot(1));
        wait(&list7, ALL, ALL);
        crate::cardzones::own(list, "layer: title light, bounce's rays");
        let views = [
            (ROOT_TREE, tree.GetGPUVirtualAddress()),
            (ROOT_READ, items.gpu()),
            (ROOT_READ + 1, grid.gpu()),
            (ROOT_READ + 3, args.0.GetGPUVirtualAddress() + args.1),
            (ROOT_WRITTEN, records.gpu()),
            (ROOT_WRITTEN + 1, counts.gpu()),
            (ROOT_WRITTEN + 2, t.own.GetGPUVirtualAddress()),
            (ROOT_WRITTEN + 3, told.gpu()),
        ];
        t.bind(l, Some((&pass.heap_of(table), table)), &views);
        l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, crate::swrt::told_of(bytes) & !31 | sun::told() | if logged { 0 } else { crate::swrttitle::UNCOUNTED }, C_BYTES);
        l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, places::entries(&[(records.len, 384), (counts.len, 4)], 32768) | crate::swrtstreet::by_day(), places::C_ENTRIES);
        l.SetPipelineState(&t.walk);
        // (As many groups as the title's own, of which ours need half: the shader leaves the rest.)
        l.ExecuteIndirect(&pass.trace.dispatch, 1, args.0, args.1, None, 0);
        wait(&list7, ALL, ALL);
    }
    if logged {
        counted(list, device, &list7, &t.own);
        SUMS.store(true, Relaxed);
    }
    list.keep(tree);
    list.keep(&t.own);
    list.keep(&t.spare);
    list.keep(args.0);
    list.keep(&far.texture);
    for w in [&records, &marks, &counts, &told] {
        w.shadow.gpu_writes(list, w.address, w.len);
    }
    for w in [&items, &grid, &told, &records, &marks, &counts] {
        list.hold_copy(&w.shadow);
    }
    *MARKS.lock().unwrap_or_else(|e| e.into_inner()) = Some((marks, crate::frame::current()));
    state.after_foreign(list);
}

/// The title is about to give the cells their rooms: what our hits say of them first. (Recorded in every frame, whether the gather's
/// list was recorded before this one or not: on the card it comes first, and in a frame without it there is nothing to say.)
pub(crate) fn rooms(list: &HostList, state: &mut State, views: &Views) {
    let _time = titlelamps::span(titlelamps::Part::Bounce);
    if let Some(t) = crate::host::host().and_then(|h| passes(&h.device)) {
        told(list, state, views, &t.own, CACHE_LEAST);
    }
}

/// [`rooms`] from the rows in `own`, for the title's program of `tiles` probes at least (its world probes' is the same but for that).
pub(super) fn told(list: &HostList, state: &mut State, views: &Views, own: &ID3D12Resource, tiles: u64) {
    let Some(t) = crate::host::host().and_then(|h| passes(&h.device)) else { return };
    // (The program only reads them; they are what the title's materials write.)
    let (Some(rooms), Some(nearest)) = (words(views, 1, 3, false), words(views, 1, 5, false)) else { return missing("the cells' rooms") };
    if rooms.len < tiles * 4 || nearest.len < tiles * 4 {
        return missing("room for the cells' rooms");
    }
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    wait(&list7, ALL, ALL);
    // SAFETY: an open list; live buffers and pipelines, which the list keeps.
    unsafe {
        t.bind(l, None, &[(ROOT_WRITTEN + 2, own.GetGPUVirtualAddress()), (ROOT_WRITTEN + 4, rooms.gpu()), (ROOT_WRITTEN + 5, nearest.gpu())]);
        l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, places::entries(&[(rooms.len, 4), (nearest.len, 4)], 32768), places::C_ENTRIES);
        l.SetPipelineState(&t.vote);
        l.Dispatch(PROBES as u32 / 64, 1, 1);
    }
    wait(&list7, ALL, ALL);
    list.keep(own);
    list.keep(&t.spare);
    for w in [&rooms, &nearest] {
        w.shadow.gpu_writes(list, w.address, w.len);
        list.hold_copy(&w.shadow);
    }
    state.after_foreign(list);
}

/// Whether the light of the cells filled in this frame is to be summed up ([`summed`]): a frame that is counted.
static SUMS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub(crate) fn sums() -> bool {
    SUMS.load(Relaxed)
}
/// The title has just made the harmonics of its cache's light: what the cells filled have come to, for the log alone. (The mark it takes
/// off a row, "told", is only that no cell counts twice there and says its rooms twice in [`told`]; the next gather's rows are new ones.)
pub(crate) fn summed(list: &HostList, state: &mut State, views: &Views) {
    if !SUMS.swap(false, Relaxed) {
        return;
    }
    let Some(t) = crate::host::host().and_then(|h| passes(&h.device)) else { return };
    let Some(kept) = words(views, 1, 3, true).filter(|w| w.len >= CACHE_LEAST * 56) else { return missing("harmonics (only for this log's light)") };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    wait(&list7, ALL, ALL);
    // SAFETY: an open list; live buffers and pipelines, which the list keeps.
    unsafe {
        t.bind(l, None, &[(ROOT_WRITTEN, kept.gpu()), (ROOT_WRITTEN + 2, t.own.GetGPUVirtualAddress())]);
        l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, places::entries(&[(kept.len, 56)], 32768), places::C_ENTRIES);
        l.SetPipelineState(&t.sum);
        l.Dispatch(PROBES as u32 / 64, 1, 1);
    }
    wait(&list7, ALL, ALL);
    list.keep(&t.own);
    list.keep(&t.spare);
    list.hold_copy(&kept.shadow);
    state.after_foreign(list);
}

/// The middle of the cells' light by `steps`, how many there are of each doubling from 2^-20 on: within its step evenly spread.
fn middle(steps: &[u32]) -> f64 {
    let mut left = steps.iter().map(|&n| f64::from(n)).sum::<f64>() / 2.0;
    for (k, &n) in steps.iter().enumerate() {
        if n != 0 && left <= f64::from(n) {
            return (k as f64 - 20.0 + left / f64::from(n)).exp2();
        }
        left -= f64::from(n);
    }
    0.0
}

/// The cells that the hits of our rooms' rays ask for: over their records (`hits`), by the rays' own dispatch, in the grid of the frame's
/// constants (`globals`). The list is left with
/// our root signature; whoever calls sets its own again.
pub(super) fn ask(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, hits: &ID3D12Resource, globals: u64) {
    if !crate::swrtfill::on() || globals == 0 {
        return;
    }
    let now = crate::frame::current();
    let marks = MARKS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|m| now.saturating_sub(m.1) <= MARKS_AGE).map(|(m, _)| Words { shadow: m.shadow.clone(), address: m.address, len: m.len });
    let Some(marks) = marks else {
        static WITHOUT: AtomicU64 = AtomicU64::new(0);
        let n = WITHOUT.fetch_add(1, Relaxed) + 1;
        if n.is_power_of_two() && n >= 64 {
            tracing::warn!(frames = n, "bounce: frames whose hits could ask no cell of the title's cache (its rays were not seen)");
        }
        return;
    };
    let Some(t) = passes(device) else { return };
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    // SAFETY: a slot of our heap; live resources, which the list keeps; an open list.
    unsafe {
        device.CreateUnorderedAccessView(&marks.shadow.buffer, None::<&ID3D12Resource>, Some(&marks_view(&marks)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu });
        t.bind(l, Some((&pass.heap_of(table), table)), &[(ROOT_READ + 1, globals), (ROOT_READ + 4, hits.GetGPUVirtualAddress())]);
        l.SetPipelineState(&t.ask);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
    }
    wait(list7, SHADED, ALL);
    list.keep(&t.spare);
    marks.shadow.gpu_writes(list, marks.address, marks.len);
    list.hold_copy(&marks.shadow);
}

static MISSING: places::Missing = places::Missing::new();
const PASS: &str = "bounce";
const SO: &str = "there is no light from surface to surface then (LARP_SWRT_BOUNCE)";
fn missing(what: &str) {
    MISSING.say(PASS, &format!("cache: {what}"), SO);
}

/// The counts, back from the card in the frames that are counted.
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
        // (One of them is counted, `crate::swrttitle::counts`; of the light the one before it, which is summed behind the copy.)
        let since: [u32; WORDS] = std::array::from_fn(|k| now[k].wrapping_sub(before[k]));
        let each = |k: usize| f64::from(since[k]);
        let mean = f64::from(since[LIGHT + 1]) / 65536.0 / f64::from(since[LIGHT].max(1));
        tracing::info!(
            "bounce: a frame of the last {of}: {:.0} cells of the title's cache walked, {:.1} of them in rooms and filled; {:.0} of their rays met a surface, {:.1} left the tree (dark, but for {:.1} up to the sky: LARP_SWRT_DAYLIGHT=1); {:.1} cells in rooms left out, the tree is not whole there. \
             Of the filled: {:.1} cells over 16 m from the tree's middle, {:.1} rays of theirs left; {:.1} lost over a quarter of their rays, {:.1} rays; \
             {:.1} on the grid's coarser levels, {:.1} rays. \
             {:.1} cells outdoors filled (LARP_SWRT_STREET=1), {:.0} of their rays met a surface, {:.0} the sky. \
             Light of those in rooms, in the title's picture's units: mean {mean:.2e}, middle {:.2e} ({:.1} cells a frame). \
             Card time (LARP_CARD_TIMES=1) is under layer: title light, bounce's rays",
            each(0), each(1), each(2), each(3), each(15), each(4), each(5), each(6), each(7), each(9), each(10), each(11), each(12), each(13), each(14), middle(&since[LIGHT + 2..]), each(LIGHT),
        );
    }
}
fn counted(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, own: &ID3D12Resource) {
    let frame = crate::frame::current();
    let Some(back) = readback(device, 4 * WORDS as u64) else { return };
    // SAFETY: an open list; both buffers live, the range inside them.
    unsafe { list.list().CopyBufferRegion(&back, 0, own, 0, 4 * WORDS as u64) };
    wait(list7, ALL, ALL);
    list.hold(Box::new(Counted(back, frame)));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::swrt::tree::{self, Instance, Triangle, tests as trees};

    /// Two rooms with a corner between them, one behind the wall, and a cell outdoors: every ray ends where asking each triangle says,
    /// round the corner and never through a wall; the records name the things' rooms, the cell's for a thing that has none, and 0 for
    /// one that stands in no room; the border goes round the tile; the cells' votes are theirs, told once; outdoors stays the title's.
    #[test]
    fn a_cells_rays_go_round_the_corner_and_through_no_wall() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_small.dxil")), CODE[1], CODE[1], CODE[3]];
        if small[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        // (No marks by our rooms' rays here: their program takes waves of 32 alone.)
        the_corner(super::super::worldcache::tests::Card::software(), small, None, None, false);
        the_corner(super::super::worldcache::tests::Card::software(), small, None, None, true);
    }
    /// The same where the street has light of ours (`LARP_SWRT_STREET`): by night the cell outdoors holds what its rays met, and the sky
    /// where they left; it has no room, and by day it stays the title's, unless
    /// it is asked for then too (`LARP_SWRT_OUTDOORS`; here a night below 0).
    #[test]
    fn a_cell_outdoors_is_filled_by_night() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_street_small.dxil")), CODE[1], CODE[1], CODE[3]];
        if small[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        // (And at dusk, where the sky begins half as steep.)
        for night in [1.0, 0.5, 0.0, -1.0] {
            the_corner(super::super::worldcache::tests::Card::software(), small, Some(night), None, false);
            the_corner(super::super::worldcache::tests::Card::software(), small, Some(night), None, true);
        }
    }
    /// What stands in the title's cells for long is made as if no vehicle were there: a car that parked and has left leaves no trace, and what
    /// was behind it is known all the while. The two boxes of the house as vehicles, in rooms and outdoors, against the house without them.
    #[test]
    fn a_parked_car_leaves_nothing_in_the_cells() {
        let _one = crate::softdevice::one();
        let small: [[&[u8]; 4]; 2] = [include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_small.dxil")).as_slice(), include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_street_small.dxil")).as_slice()].map(|w| [w, CODE[1], CODE[1], CODE[3]]);
        if small[0][0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_corner_with(super::super::worldcache::tests::Card::software(), small[0], None, None, false, true, false);
        the_corner_with(super::super::worldcache::tests::Card::software(), small[1], Some(1.0), None, false, true, false);
    }

    #[test]
    #[ignore = "runs on the default device: cargo test --release -p larp-gpu --lib the_cards_cells_see -- --ignored --nocapture"]
    fn the_cards_cells_see_what_stands_farther_off() {
        for night in [1.0, 0.5, -1.0] {
            the_corner_with(super::super::worldcache::tests::Card::new(), STREET, Some(night), None, false, false, true);
        }
    }
    /// A ray that leaves the tree goes on to what stands farther off, and where that ends it is as it was at the tree's end.
    #[test]
    fn a_cell_outdoors_sees_what_stands_farther_off() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_street_small.dxil")), CODE[1], CODE[1], CODE[3]];
        if small[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_corner_with(super::super::worldcache::tests::Card::software(), small, Some(1.0), None, false, false, true);
        the_corner_with(super::super::worldcache::tests::Card::software(), small, Some(-1.0), None, false, false, true);
    }
    /// One of the rooms without its ceiling: with `LARP_SWRT_DAYLIGHT` a ray that leaves there has met the title's sky, and the title
    /// is told to take the cells' own bytes for the sun; without it the ray is dark.
    #[test]
    fn what_leaves_a_room_upwards_meets_the_sky() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [include_bytes!(concat!(env!("OUT_DIR"), "/fill_walk_small.dxil")), CODE[1], CODE[1], CODE[3]];
        if small[0].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        for sky in [true, false] {
            the_corner(super::super::worldcache::tests::Card::software(), small, None, Some(sky), false);
        }
    }
    /// The same on the card, by the programs of play.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_cells"]
    fn the_cards_cells_look_round_the_corner() {
        for walls in [false, true] {
            the_corner(super::super::worldcache::tests::Card::new(), CODE, None, None, walls);
            the_corner(super::super::worldcache::tests::Card::new(), STREET, Some(1.0), None, walls);
            the_corner(super::super::worldcache::tests::Card::new(), CODE, None, Some(true), walls);
            the_corner(super::super::worldcache::tests::Card::new(), STREET, Some(1.0), Some(true), walls);
        }
    }

    pub(in crate::screenprobes) const SIDES: [u32; 5] = [0x61, 0x62, 0x63, crate::swrttitle::NO_ROOM, 0];
    /// The rooms from the camera, and two boxes: (which of [`SIDES`], its triangles).
    pub(in crate::screenprobes) fn house() -> Vec<Vec<Triangle>> {
        fn quad(axis: usize, at: f32, u: [f32; 2], v: [f32; 2]) -> [Triangle; 2] {
            let p = |a: f32, b: f32| {
                let mut p = [0.0; 3];
                (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (at, a, b);
                p
            };
            [[p(u[0], v[0]), p(u[1], v[0]), p(u[1], v[1])], [p(u[0], v[0]), p(u[1], v[1]), p(u[0], v[1])]]
        }
        // (Axis 0: y, z; axis 1: z, x; axis 2: x, y.)
        let z = [0.0, 2.6];
        let floors = |x: [f32; 2], y: [f32; 2]| [quad(2, z[0], x, y), quad(2, z[1], x, y)];
        let mut a = floors([0.0, 6.0], [0.0, 2.95]).to_vec();
        a.extend([quad(1, 0.0, z, [0.0, 6.0]), quad(1, 2.95, z, [0.0, 3.05]), quad(0, 0.0, [0.0, 2.95], z), quad(0, 6.0, [0.0, 2.95], z)]);
        let mut b = floors([3.05, 6.0], [2.95, 9.0]).to_vec();
        b.extend([quad(1, 9.0, z, [3.05, 6.0]), quad(0, 3.05, [2.95, 9.0], z), quad(0, 6.0, [2.95, 9.0], z)]);
        let cube = |x: [f32; 2], y: [f32; 2], z: [f32; 2]| vec![quad(0, x[0], y, z), quad(0, x[1], y, z), quad(1, y[0], z, x), quad(1, y[1], z, x), quad(2, z[0], x, y), quad(2, z[1], x, y)];
        let c = cube([0.0, 2.95], [3.05, 9.0], z);
        [a, b, c, cube([0.6, 1.5], [0.3, 1.3], [0.3, 0.7]), cube([3.2, 4.0], [0.3, 1.1], [0.2, 1.4])].map(|q| q.concat()).to_vec()
    }
    /// The same with the second room open above.
    pub(in crate::screenprobes) fn open_house() -> Vec<Vec<Triangle>> {
        let mut house = house();
        house[1].retain(|t| !t.iter().all(|p| (p[2] - 2.6).abs() < 1e-4));
        house
    }
    /// The middle of a texel's way, as the title's octahedron has it.
    fn way(lane: usize) -> [f32; 3] {
        let [x, y] = [lane & 7, lane >> 3].map(|k| (k as f32 + 0.5) * 0.25 - 1.0);
        let d = 1.0 - x.abs() - y.abs();
        let r = 1.0 - d.abs();
        let turn = if r > 0.0 { std::f32::consts::FRAC_PI_4 * ((y.abs() - x.abs()) / r + 1.0) } else { 0.0 };
        let k = r * (2.0 - r * r).sqrt();
        [turn.cos().abs().copysign(x) * k, turn.sin().abs().copysign(y) * k, (1.0 - r * r).abs().copysign(d)]
    }

    /// The tree of `house`, which lies about a camera at `eye`, for one of its own at `about`: the top level's place first, as in play.
    pub(in crate::screenprobes) fn a_tree(house: &[Vec<Triangle>], eye: [f32; 3], about: [f32; 3]) -> Vec<u32> {
        a_tree_with(house, eye, about, false)
    }
    /// `cars`: its two boxes are vehicles.
    fn a_tree_with(house: &[Vec<Triangle>], eye: [f32; 3], about: [f32; 3], cars: bool) -> Vec<u32> {
        let (mut all, mut instances) = (vec![0u32; crate::swrt::TOP_BYTES as usize / 4], Vec::new());
        // (The second thing is of cloth: a third of the light goes through, whatever its triangles' geometry. The third is of walls with
        // one side, which nothing asks but `LARP_SWRT_INSIDE`.)
        all[crate::swrt::RUNS_AT as usize / 4..][..256].fill(1 << 31 | 0x1234 << 16 | 2 << 3);
        all[crate::swrt::RUNS_AT as usize / 4 + 256..][..256].fill(1 << 31 | 0x1234 << 16 | 1 << 2);
        for (k, (part, room)) in house.iter().zip(SIDES).enumerate() {
            let moved: Vec<Triangle> = part.iter().map(|t| t.map(|p| std::array::from_fn(|k| p[k] + eye[k] - about[k]))).collect();
            let mut w = tree::structure(&moved, true).expect("a tree");
            let root = w.placed(all.len() as u64 * 4);
            instances.push(Instance { bounds: w.bounds, into: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0], root, room, run: if k == 1 || k == 2 { crate::swrt::RUNS_AT as u32 + 1024 * (k as u32 - 1) } else { 0 }, mask: crate::swrt::tree::EVERY, person: false, car: cars && k >= 3 });
            all.extend(w.words);
            all.resize(all.len().next_multiple_of(64), 0);
        }
        let mut top = tree::top(&instances).expect("a top level");
        let root = top.placed(crate::swrt::TOP_AT);
        all[crate::swrt::TOP_AT as usize / 4..][..top.words.len()].copy_from_slice(&top.words);
        let head = tree::header(root, house.iter().map(|p| p.len() as u32).sum(), instances.len() as u32, about, 24.0);
        all[..head.len()].copy_from_slice(&head);
        all.resize(all.len() + 128 + 65536, 0);
        sun_there(&mut all);
        all
    }

    /// The words that say every cell of the cache has its answer for the sun, and that it is day (`SUN_THERE`, `DAY_THERE`).
    fn sun_there(tree: &mut [u32]) {
        let at = tree.len() - 65536 - 4;
        (tree[at], tree[at - 1]) = (1, 1);
    }

    /// `tree` with room for the pieces behind it, and the word there that says whether it is night (`STREET_NIGHT`).
    pub(in crate::screenprobes) fn by_night(mut tree: Vec<u32>, night: f32) -> Vec<u32> {
        const BYTES: usize = 12 << 20;
        tree.resize(BYTES / 4, 0);
        sun_there(&mut tree);
        tree[(BYTES - 262_144 - 20) / 4] = u32::from(night <= 0.0);
        tree[(BYTES - 5_242_880 + 32_768 * (48 + 80) + 16 + 131_072 * 4 + 16 + 28) / 4] = night.to_bits();
        tree
    }

    /// What a picture of 16-bit floats, at most 128 wide, holds, by rows.
    pub(in crate::screenprobes) fn halves(card: &super::super::worldcache::tests::Card, of: &ID3D12Resource, wide: u32, high: u32) -> Vec<f32> {
        let back = card.made(D3D12_HEAP_TYPE_READBACK, 256 * u64::from(high), false, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; live resources; mapped after the run.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(back.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R16_FLOAT, Width: wide, Height: high, Depth: 1, RowPitch: 256 } },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(of.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            drop(std::mem::ManuallyDrop::into_inner(to.pResource));
            drop(std::mem::ManuallyDrop::into_inner(from.pResource));
            card.run();
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).expect("mapped");
            let v = std::slice::from_raw_parts(p.cast::<u8>(), 256 * high as usize).chunks_exact(256).flat_map(|row| row[..2 * wide as usize].chunks_exact(2)).map(|h| {
                let h = u32::from(u16::from_le_bytes([h[0], h[1]]));
                if h == 0 { 0.0 } else { f32::from_bits(((h & 0x7FFF) + (112 << 10)) << 13) }
            });
            let v = v.collect();
            back.Unmap(0, None);
            v
        }
    }

    fn the_corner(card: super::super::worldcache::tests::Card, code: [&'static [u8]; 4], street: Option<f32>, open: Option<bool>, walls: bool) {
        the_corner_with(card, code, street, open, walls, false, false);
    }
    /// `cars`: the boxes are vehicles, and the cells are to be as if there were none. `ring`: four walls stand 40 m about the house (`swrt/ring.rs`).
    fn the_corner_with(card: super::super::worldcache::tests::Card, code: [&'static [u8]; 4], street: Option<f32>, open: Option<bool>, walls: bool, cars: bool, ring: bool) {
        // (`walls`: the cell inside the closed box is told to be so, by its walls' backs.)
        let (eye, about) = ([100.0f32, 200.0, 10.0], [100.25f32, 199.75, 10.125]);
        // (`open`: whether what leaves it is the sky's.)
        let (house, sky) = (if open.is_some() { open_house() } else { house() }, open == Some(true));
        let mut all = a_tree_with(&house, eye, about, cars);
        let mut yard = Vec::new();
        if ring {
            let corner = |k: usize, z: f32| -> [f32; 3] { [[-40.0, 40.0, 40.0, -40.0][k % 4], [-40.0, -40.0, 40.0, 40.0][k % 4], z] };
            yard = (0..4).flat_map(|k| [[corner(k, -30.0), corner(k + 1, -30.0), corner(k + 1, 30.0)], [corner(k, -30.0), corner(k + 1, 30.0), corner(k, 30.0)]]).collect::<Vec<Triangle>>();
            // (About another camera than the tree is.)
            let from = [about[0] + 3.0, about[1] - 1.0, about[2]];
            let moved: Vec<Triangle> = yard.iter().map(|t| t.map(|p| std::array::from_fn(|k| p[k] + eye[k] - from[k]))).collect();
            let mut put = |mut w: tree::Words| -> u32 {
                let (at, root) = (all.len() - 65536 - 128, w.placed((all.len() as u64 - 65536 - 128) * 4));
                all.splice(at..at, w.words);
                all.resize(all.len().next_multiple_of(64), 0);
                root
            };
            let (w, one) = (tree::structure(&moved, true).expect("a tree"), [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0]);
            let bounds = w.bounds;
            let root = put(w);
            let root = put(tree::top(&[Instance { bounds, into: one, root, room: 0, run: 0, mask: crate::swrt::tree::EVERY, person: false, car: false }]).expect("a top level"));
            all[655_296 / 4..][..8].copy_from_slice(&tree::header(root, 8, 1, from, 64.0));
        }
        let house: Vec<Vec<Triangle>> = house.into_iter().enumerate().map(|(k, part)| if cars && k >= 3 { Vec::new() } else { part }).collect();
        let all = if let Some(night) = street { by_night(all, night.max(0.0)) } else { all };
        // (The sky begins the lower the less it is night: by day at the level.)
        let steep = 0.5 * street.unwrap_or(1.0).max(0.0);
        let night = street.is_some_and(|n| n != 0.0);
        let by_day = if street.is_some_and(|n| n < 0.0) { 1 << 31 } else { 0 };

        // The title's grid: one level of 8 x 8 x 4 cells of 1.5 x 1.5 x 1 m, and its list: in either room, behind the wall, outdoors.
        let mut grid = vec![0u32; 0x734 / 4];
        let mut put = |at: usize, v: &[u32]| grid[at / 4..][..v.len()].copy_from_slice(v);
        put(944, &eye.map(f32::to_bits));
        put(0x58c, &[8, 4]);
        put(0x594, &[3.0f32, 4.5, 1.5, 6.0].map(f32::to_bits));
        put(0x5f0, &[2.0f32.to_bits()]);
        put(0x730, &[1]);
        let cells: [([u32; 3], u32); 4] = [([3, 1, 1], 2), ([4, 3, 1], 0), ([3, 5, 1], 3), ([0, 1, 1], 1)];
        let place = |c: [u32; 3]| -> [f32; 3] { [1.5 * c[0] as f32 - 2.25, 1.5 * c[1] as f32 - 0.75, c[2] as f32] };
        // (More of them than there is room for in a frame; the first four are asked for at first.)
        let list: Vec<u32> = cells.iter().cycle().take(PROBES as usize + 8).flat_map(|&([x, y, z], tile)| [z + 4 * (y + 8 * x), tile]).collect();
        let mut told = vec![0u32; 64];
        told[0x54 / 4] = 0x1050_08E7;

        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let buffer = |w: &[u32]| card.buffer(&bytes(w));
        let words = |b: &ID3D12Resource, n: usize| -> Vec<u32> { card.read(b, 0, n as u64 * 4).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let t = Passes::new(&card.device, code).expect("the programs");
        let (tree_at, items, grid, args, told) = (buffer(&all), buffer(&list), buffer(&grid), buffer(&[8, 1, 1, 0]), buffer(&told));
        let (records, counts, rooms, nearest, marks) = (buffer(&[7; 384]), buffer(&[0; 64]), buffer(&[0; 64]), buffer(&[u32::MAX; 64]), buffer(&[0; 64]));
        // (Behind our buffer's end words that nothing may touch.)
        let mut own = vec![0; BYTES as usize / 4];
        own.resize(own.len() + 4096, 0xABAB_ABAB);
        let own = buffer(&own);
        let far = card.texture(64, 16, DXGI_FORMAT_R16_FLOAT, 2, &[0u8; 64 * 16 * 2], true);
        let (cpu, table) = card.pass.table(&card.device);
        // SAFETY: slots of the pass's heap; live resources.
        unsafe {
            let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R8_UINT,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: 256, ..Default::default() } },
            };
            card.device.CreateUnorderedAccessView(&marks, None::<&ID3D12Resource>, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu });
            card.device.CreateUnorderedAccessView(&far, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16_FLOAT)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize });
        }
        let (entries, quiet) = (std::cell::Cell::new(0u32), std::cell::Cell::new(0u32));
        let run = |pso: &ID3D12PipelineState, records: &ID3D12Resource, groups: u32| {
            let at = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
            // SAFETY: an open list; live buffers and pipelines.
            unsafe {
                let views = [
                    (ROOT_TREE, at(&tree_at)), (ROOT_READ, at(&items)), (ROOT_READ + 1, at(&grid)), (ROOT_READ + 3, at(&args)), (ROOT_WRITTEN, at(records)),
                    (ROOT_WRITTEN + 1, at(&counts)), (ROOT_WRITTEN + 2, at(&own)), (ROOT_WRITTEN + 3, at(&told)), (ROOT_WRITTEN + 4, at(&rooms)), (ROOT_WRITTEN + 5, at(&nearest)),
                ];
                t.bind(&card.list, Some((&card.pass.heap_of(table), table)), &views);
                card.list.SetComputeRoot32BitConstant(ROOT_CONSTANTS, all.len() as u32 * 4 | if sky { 7 } else { 0 } | if walls { 8 } else { 0 } | quiet.get(), C_BYTES);
                card.list.SetComputeRoot32BitConstant(ROOT_CONSTANTS, entries.get() | by_day, places::C_ENTRIES);
                card.list.SetPipelineState(pso);
                card.list.Dispatch(groups, 1, 1);
            }
            card.run();
        };
        // (Of a title whose buffers were shorter than its list says nothing is written, and nothing told.)
        run(&t.walk, &records, 8);
        run(&t.vote, &records, 16);
        assert!(card.read(&records, 0, 4 * 384).chunks_exact(4).all(|w| w == [7, 0, 0, 0]), "no record past the end");
        assert_eq!((words(&counts, 4), words(&rooms, 4), words(&nearest, 4)), (vec![0; 4], vec![0; 4], vec![u32::MAX; 4]));
        entries.set(4);
        run(&t.walk, &records, 8);
        // (Told twice, counted once.)
        run(&t.vote, &records, 16);
        run(&t.vote, &records, 16);
        // Light of 0.25, 0.5 and 1 in the three cells, by the first of 28 halves a tile, and of 8 outdoors.
        let half = |v: f32| -> u32 { (v.to_bits() >> 13) - (112 << 10) };
        let mut light = vec![0u32; 4 * 14];
        for (tile, l) in [(2, 0.25f32), (0, 0.5), (3, 1.0), (1, 8.0)] {
            let h = half(l * 3.544_907_7);
            (light[tile * 14], light[tile * 14 + 1]) = (h | h << 16, h);
        }
        run(&t.sum, &buffer(&light), 16);

        let far = halves(&card, &far, 64, 16);
        let texel = |tile: u32, x: usize, y: usize| far[y * 64 + tile as usize * 10 + x];
        let (records, rooms, nearest) = (card.read(&records, 0, 4 * 384), words(&rooms, 4), words(&nearest, 4));
        let (mut met_in, mut left, mut turned) = ([[0u32; 5]; 3], 0, [0u32; 2]);
        for (n, &(cell, tile)) in cells.iter().enumerate() {
            let from = place(cell);
            let rays: Vec<(f32, usize)> = (0..64)
                .map(|i| {
                    let d = way(i);
                    house.iter().enumerate().flat_map(|(k, part)| part.iter().filter_map(move |t| trees::meets(from, d, t)).map(move |t| (t, k))).fold((f32::INFINITY, 0), |a, b| if b.0 < a.0 { b } else { a })
                })
                .collect();
            let numbered = |k: usize| k < 3;
            if n == 3 {
                assert!(rays.iter().filter(|r| r.0.is_finite() && numbered(r.1)).count() <= 31, "outdoors less than half of what is seen is of rooms");
                if night {
                    let (mut sky, mut low, mut yards) = (0, 0, 0);
                    // (From the ring's camera.)
                    let farther = |t: f32, i: usize| -> [f32; 3] { std::array::from_fn(|k| from[k] + way(i)[k] * t - [3.25, -1.25, 0.125][k]) };
                    for (i, &(t, k)) in rays.iter().enumerate() {
                        let r = &records[tile as usize * 384 + i * 6..][..6];
                        let got = texel(tile, 1 + i % 8, 1 + i / 8);
                        if t.is_finite() {
                            assert!((got - t).abs() < 0.003 + 0.002 * t && r[3] & 0x80 != 0, "outdoors, ray {i}: {got} m of {t}");
                            assert_eq!(u32::from(r[4] & 63) | u32::from(r[5]) << 6, if k >= 3 { 0 } else { SIDES[k] }, "outdoors, ray {i}");
                        } else if let Some(t) = yard.iter().filter_map(|t| trees::meets(from, way(i), t)).min_by(f32::total_cmp).filter(|&t| trees::dot(farther(t, i), farther(t, i)) < 64.0 * 64.0) {
                            assert!((got - t).abs() < 0.003 + 0.002 * t && r[3] == 0xA9 && r[4..] == [0, 0], "outdoors, ray {i} goes on to a wall farther off: {got} m of {t}, {r:?}");
                            yards += 1;
                        } else {
                            sky += 1;
                            // (Steep it meets the sky; low it may meet a house farther off: a plain wall where the tree ends.)
                            low += u32::from(way(i)[2] <= steep);
                            let is = if way(i)[2] > steep { got > 9900.0 && r == [0, 0, 0xFF, 0xFF, 0, 0] } else { (if ring { 58.0..70.0 } else { 17.0..24.1 }).contains(&got) && (r[2], r[3]) == (0, 0x80) && r[4..] == [0, 0] };
                            assert!(is, "outdoors, ray {i} leaves the tree: {got} {r:?}");
                        }
                    }
                    assert!((16..60).contains(&(sky + yards)) && (yards > 12) == ring, "{sky} of 64 leave the house, {yards} meet what is farther off");
                    assert_eq!(words(&counts, 4)[tile as usize], 64 - sky + low, "its hits are counted for the title's light");
                    assert_eq!((rooms[tile as usize], nearest[tile as usize]), (0, u32::MAX), "outdoors has no room");
                    assert_eq!(words(&own, 15)[12..], [1, 64 - sky, sky]);
                    continue;
                }
                assert!((0..10).all(|k| texel(tile, k, k) == 0.0) && records[tile as usize * 384..][..384].chunks_exact(4).all(|w| w == [7, 0, 0, 0]), "outdoors stays the title's");
                assert_eq!((rooms[tile as usize], nearest[tile as usize]), (0, u32::MAX));
                continue;
            }
            if walls && n == 2 {
                // (Every quad looks the same way along its axis: of the six walls three show their backs.)
                let c = words(&counts, 4)[tile as usize];
                let (backs, fronts) = (c / 128, c % 128);
                assert!(backs + fronts == 64 && (16..=48).contains(&backs), "inside the walls: {backs} backs, {fronts} fronts");
                assert_eq!((rooms[tile as usize], nearest[tile as usize]), (0, u32::MAX), "and no room");
                assert!((0..10).all(|k| texel(tile, k, k) == 0.0) && records[tile as usize * 384..][..384].chunks_exact(4).all(|w| w == [7, 0, 0, 0]), "nor any record of ours");
                continue;
            }
            let own = rays.iter().filter(|r| numbered(r.1)).fold((f32::INFINITY, 0), |a, b| if b.0 < a.0 { *b } else { a });
            for (i, &(t, k)) in rays.iter().enumerate() {
                let r = &records[tile as usize * 384 + i * 6..][..6];
                let got = texel(tile, 1 + i % 8, 1 + i / 8);
                if t.is_infinite() {
                    left += 1;
                    assert!(open.is_some() && way(i)[2] > 0.0, "cell {n}, ray {i} leaves a closed house");
                    let is = if sky { got > 9900.0 && r == [0, 0, 0xFF, 0xFF, 0, 0] } else { (17.0..24.1).contains(&got) && r == [0; 6] };
                    assert!(is, "cell {n}, ray {i} leaves upwards: {got} {r:?}");
                    continue;
                }
                assert!((got - t).abs() < 0.003 + 0.002 * t, "cell {n}, ray {i}: {got} m, every triangle asked: {t} of {k}");
                assert!(r[3] & 0x80 != 0, "cell {n}, ray {i}: a surface");
                assert!(k != 1 || r[0] & 0x3F == if sky && street.is_none_or(|night| night <= 0.0) { 0x0A } else { 0x10 }, "cell {n}, ray {i}: cloth, lit from behind by day alone: {:#x}", r[0]);
                if k == 1 {
                    // (Its normal: to the ray, and by day away from it in half of them.)
                    let (y, x) = ((f32::from(r[0] >> 6 | (r[1] & 7) << 2)) / 15.5 - 1.0, f32::from(r[1] >> 3) / 15.5 - 1.0);
                    let z = 1.0 - x.abs() - y.abs();
                    let over = (-z).max(0.0);
                    let away = trees::dot([x - over.copysign(x), y - over.copysign(y), z], way(i)) > 0.0;
                    assert!(sky && street.is_none_or(|night| night <= 0.0) || !away, "cloth's normal is turned by day alone");
                    turned[usize::from(away)] += 1;
                }
                let room = u32::from(r[4] & 63) | u32::from(r[5]) << 6;
                assert_eq!(room, if k == 3 { SIDES[own.1] } else { SIDES[k] }, "cell {n}, ray {i}: the room of {k}");
                met_in[n][k] += 1;
            }
            // The border is the edge the other way round.
            for k in 0..8 {
                assert_eq!([texel(tile, 0, 8 - k), texel(tile, 9, 8 - k), texel(tile, 8 - k, 0), texel(tile, 8 - k, 9)], [texel(tile, 1, 1 + k), texel(tile, 8, 1 + k), texel(tile, 1 + k, 1), texel(tile, 1 + k, 8)]);
            }
            assert_eq!([texel(tile, 0, 0), texel(tile, 9, 0), texel(tile, 0, 9), texel(tile, 9, 9)], [texel(tile, 8, 8), texel(tile, 1, 8), texel(tile, 8, 1), texel(tile, 1, 1)]);
            assert_eq!(rooms[tile as usize], rays.iter().filter(|r| r.0.is_finite() && numbered(r.1)).count() as u32, "cell {n}: its vote, once");
            assert_eq!(nearest[tile as usize] & 0x1FFF, SIDES[own.1]);
        }
        println!("met by the cells of the two rooms and the one behind the wall, by thing: {met_in:?}");
        if sky && street.is_none_or(|night| night <= 0.0) {
            assert!(turned[0].abs_diff(turned[1]) * 4 < turned[0] + turned[1], "cloth on either side alike: {turned:?}");
        }
        assert!(met_in[0][1] > 0 && met_in[1][0] > 0, "round the corner, either way");
        assert!(met_in[0][2] == 0 && met_in[1][2] == 0 && met_in[2] == [0, 0, if walls { 0 } else { 64 }, 0, 0], "through no wall");
        assert!(cars || (met_in[0][3] > 0 && met_in[0][4] > 0), "both boxes are seen");
        assert_eq!(words(&told, 64)[0x54 / 4], if sky { 0x1050_08E7 } else { 0x0050_08E7 });
        assert_eq!(left > 8, open.is_some(), "{left} rays leave");
        let marks = card.read(&marks, 0, 256);
        assert!(marks.iter().filter(|&&m| m == 64).count() > 10 && marks.iter().all(|&m| m == 0 || m == 64));
        let own_at = &own;
        let own = words(own_at, WORDS);
        assert_eq!((own[0], own[1], own[2], own[3], own[4], own[15]), (4, 3 - u32::from(walls), if walls { 128 } else { 192 } - left, left, 0, if sky { left } else { 0 }));
        assert_eq!(own[LIGHT], 3 - u32::from(walls), "the light of the three filled, not of the one outdoors");
        assert!((f64::from(own[LIGHT + 1]) / 65536.0 - if walls { 0.75 } else { 1.75 }).abs() < 0.005);
        assert_eq!(own[LIGHT + 2..].iter().sum::<u32>(), 3 - u32::from(walls));

        // A frame in which nothing is counted for the log has the same records, rows and hits for the title, and its counts stay.
        let sides = [0, crate::swrttitle::UNCOUNTED].map(|bit| {
            let (before, had) = (words(own_at, WORDS), words(&counts, 4));
            let records = buffer(&[7; 384]);
            quiet.set(bit);
            run(&t.walk, &records, 8);
            let (now, has) = (words(own_at, BYTES as usize / 4), words(&counts, 4));
            let added: Vec<u32> = (0..WORDS).map(|k| now[k].wrapping_sub(before[k])).collect();
            let hits: Vec<u32> = (0..4).map(|k| has[k] - had[k]).collect();
            (card.read(&records, 0, 4 * 384), now[WORDS..].to_vec(), hits, added)
        });
        quiet.set(0);
        let [counted, uncounted] = &sides;
        assert!((&counted.0, &counted.1, &counted.2) == (&uncounted.0, &uncounted.1, &uncounted.2), "what is not counted changes the light");
        assert!(counted.3[0] == 4 && uncounted.3.iter().all(|&n| n == 0), "{:?}", uncounted.3);

        // More cells than there is room for: as many as there is, and nothing is written behind our buffer's end.
        let more = buffer(&[(PROBES as u32 + 8) * 2, 1, 1, 0]);
        // SAFETY: an open list; live buffers.
        unsafe { card.list.CopyBufferRegion(&args, 0, &more, 0, 16) };
        card.run();
        run(&t.walk, &buffer(&[7; 384]), (PROBES as u32 + 8) * 2);
        assert_eq!(words(own_at, 1)[0], 8 + PROBES as u32);
        assert!(card.read(own_at, BYTES, 4096 * 4).iter().all(|&b| b == 0xAB), "written behind the end");
    }

    #[test]
    fn the_middle_lies_in_the_step_with_half_the_cells() {
        let mut steps = [0u32; 30];
        assert_eq!(super::middle(&steps), 0.0);
        (steps[10], steps[12], steps[14]) = (4, 8, 4);
        assert!((super::middle(&steps).log2() + 7.5).abs() < 1e-9);
    }
}

//! The title's world probes (`crate::swrtworld`, `swrt_world.hlsli`): behind the title's program for their rays, which without ray
//! tracing writes "nothing met" for each, ours walks the same rays through our tree and writes what they meet, for probes in rooms;
//! before the title gives them their rooms ours says what those hits said (`bounce::told`). Later in the frame our rooms' rays that go
//! farther than the title's own would take their light from them.
use super::places::{CELLS_A_LEVEL, Kind, LEVELS_LEAST, Place, WORLD_LEAST};
use super::rays::{SHADED, readback, wait};
use super::*;
use crate::draw::State;

const CODE: [&[u8]; 4] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/world_clear.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/world_walk.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/world_settle.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/world_end.dxil")),
];
/// The same where outdoors has probes of ours too (`LARP_SWRT_STREET`).
pub(super) static STREET: [&[u8]; 4] = [
    CODE[0],
    include_bytes!(concat!(env!("OUT_DIR"), "/world_walk_street.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/world_settle_street.dxil")),
    include_bytes!(concat!(env!("OUT_DIR"), "/world_end_street.dxil")),
];
/// The probes a frame there is room for (`WORLD_MOST`) and the bytes of our own buffer: its head as the cache's, then the tallies, the
/// rays, and the names of the cells.
const PROBES: u64 = 128;
const BYTES: u64 = 12480 + PROBES * 16 + PROBES * 256 * 12 + 4096 * 32;
/// What probes that were ours keep of their hits ([`holds`]), behind them (`WORLD_HELD`), and the bit beside the tree's bytes that says so.
const HELD_BYTES: u64 = 1024 * 2080;
/// Both.
#[cfg(test)]
pub(super) const ALL_BYTES: u64 = BYTES + HELD_BYTES;
const HOLDS: u32 = 16;
/// The title's: probes there are at most, cells of the grid's levels.
const TILES: u64 = 4096;
pub(super) const CELLS: u64 = 5 * 32768;
/// The slots of the trace's constants with the frame (`exit_frame`) and the tree's bytes (`unused3`).
const C_FRAME: u32 = 13;
const C_BYTES: u32 = 20;
/// The one with the frame before which no hits are kept (`unused4`).
const C_ANEW: u32 = 21;
/// The one with how many entries of the title's list are looked at for their tags alone (`probe_sets`).
pub(super) const C_LISTED: u32 = 23;
pub(super) const ROOT_CONSTANTS: u32 = 0;
pub(super) const ROOT_TREE: u32 = 1;
const ROOT_TABLE: u32 = 2;
/// The first of the title's buffers read (t0 to t3) and written (u0 to u4) of the shader's space 2.
pub(super) const ROOT_READ: u32 = 3;
pub(super) const ROOT_WRITTEN: u32 = 7;
pub(super) const ALL: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON);

pub(super) struct Passes {
    pub(super) root: ID3D12RootSignature,
    pub(super) root_bytes: Vec<u8>,
    pub(super) clear: ID3D12PipelineState,
    pub(super) walk: ID3D12PipelineState,
    pub(super) settle: ID3D12PipelineState,
    pub(super) end: ID3D12PipelineState,
    pub(super) own: ID3D12Resource,
    pub(super) spare: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

/// What holds where `LARP_SWRT_WORLD_HOLD` is not set.
const HOLD_DEFAULT: bool = true;
/// Whether a probe that was ours keeps what its rays met last while the tree is not whole about it, and while our rays rest for a
/// moment ([`goes_on`]); and whether one that is partly in a room, by a large window or in a doorway, is told of what it meets there.
/// Without it the title takes the sky for all rays of such a probe, and the glass near it reads that (`PS_Textured_Eight` reads these
/// probes for the light on a pane's dirt).
fn holds() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_SWRT_WORLD_HOLD", HOLD_DEFAULT);
        if on {
            tracing::info!("world probes: one that was ours keeps what its rays met while the tree is not whole about it (LARP_SWRT_WORLD_HOLD=0: it goes back to the title's word)");
        }
        on
    })
}
/// Whether the passes over the title's probes run in this frame: with the title's light over our hits, and with [`holds`] for some
/// seconds after it, unless our rays ended for the run or the simple light is drawn.
pub(crate) fn goes_on() -> bool {
    title::in_use() || (holds() && !crate::swrt::ended() && !simple::on() && title::last_used().is_some_and(|last| bridged(last, crate::frame::current(), ANEW.load(Relaxed))))
}
/// Whether a pause since the frame `last`, that our rays were last asked in, is gone on over: not a long one, nor one with a cut in it.
fn bridged(last: u64, now: u64, anew: u64) -> bool {
    last >= anew && now.saturating_sub(last) <= PAUSE
}
/// The frame of the last cut of the camera that the upscaler was told of, or gap in the picture (a load): what was kept before it is
/// let go. (With the title's own upscaler a cut without a gap is not noticed.)
pub(super) static ANEW: AtomicU64 = AtomicU64::new(0);
/// There is one in this frame.
pub(super) fn anew() {
    ANEW.store(crate::frame::current(), Relaxed);
}
/// The frame the clock was last set in, as far as [`cutword::hours`] tells (0: not in this run): the title keeps its world probes over that, and one
/// lit before has the light of another hour. A cut alone is none: the light of a place is still its light.
struct Hour(Option<u32>, u64);
impl Hour {
    fn of(&mut self, hours: u32, now: u64) -> u64 {
        // (The first count seen is no change.)
        if self.0.replace(hours).is_some_and(|before| before != hours) {
            self.1 = now;
        }
        self.1
    }
}
static HOUR: Mutex<Hour> = Mutex::new(Hour(None, 0));
fn hour() -> u64 {
    let hours = cutword::hours();
    HOUR.lock().unwrap_or_else(|e| e.into_inner()).of(hours, crate::frame::current())
}
/// Frames after that in which our near rays go their whole way: by then the title has lit the world probes about the camera anew.
const RELIT: u64 = 60;
/// Whether the world probes about can answer for what is past the title's own length of a ray.
pub(super) fn relit() -> bool {
    settled(hour(), crate::frame::current())
}
pub(super) fn settled(hour: u64, now: u64) -> bool {
    hour == 0 || now.saturating_sub(hour) >= RELIT
}
/// Frames a pause of our rays is taken for one.
const PAUSE: u64 = 150;

pub(super) fn passes(device: &ID3D12Device) -> Option<&'static Passes> {
    static MADE: OnceLock<Option<Passes>> = OnceLock::new();
    MADE.get_or_init(|| {
        if CODE.iter().any(|c| c.is_empty()) {
            tracing::error!("world probes: this build has no programs for them (no dxc when it was made)");
            return None;
        }
        Passes::new(device, if crate::swrtstreet::on() { STREET } else { CODE }).map_err(|e| tracing::error!("world probes: their programs or memory could not be had ({e}): rays go on as without LARP_SWRT_WORLD")).ok()
    })
    .as_ref()
}

impl Passes {
    pub(super) fn new(device: &ID3D12Device, code: [&'static [u8]; 4]) -> windows::core::Result<Passes> {
        // The marks, twice, and the distances (u5 to u7); the distances and the light to read (t4, t5).
        let range = |kind, count, register, from| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: register,
            RegisterSpace: 2,
            OffsetInDescriptorsFromTableStart: from,
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 3, 5, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 2, 4, 3)];
        let ours = |kind, register| D3D12_ROOT_PARAMETER {
            ParameterType: kind,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 2 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        let mut params = vec![
            crate::host::root_param_constants(0, CONSTANTS),
            root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 7),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        params.extend((0..4).map(|k| ours(D3D12_ROOT_PARAMETER_TYPE_SRV, k)));
        params.extend((0..5).map(|k| ours(D3D12_ROOT_PARAMETER_TYPE_UAV, k)));
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() };
        // SAFETY: the description points at live parameters and their ranges; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (device.CreateRootSignature(0, bytes)?, bytes.to_vec())
        };
        let made = |k: usize| crate::pipeline::ours_compute(device, &root, &bytes, code[k]);
        Ok(Passes { clear: made(0)?, walk: made(1)?, settle: made(2)?, end: made(3)?, own: stateless(device, BYTES + if holds() { HELD_BYTES } else { 0 })?, spare: stateless(device, 65536)?, root, root_bytes: bytes })
    }

    /// Our root signature with every buffer view set: `views` by root parameter, a spare buffer elsewhere. `entries`: how many the title's
    /// buffers behind them have ([`places::entries`]); the card reads them without a check of their end, so no pass goes without it.
    pub(super) fn bind(&self, l: &ID3D12GraphicsCommandList, (heap, table): (&ID3D12DescriptorHeap, u64), views: &[(u32, u64)], (frame, tree, anew, entries): (u32, u32, u32, u32)) {
        // SAFETY: an open list; live buffers, which the caller's list keeps.
        unsafe {
            l.SetDescriptorHeaps(&[Some(heap.clone())]);
            l.SetComputeRootSignature(&self.root);
            l.SetComputeRootDescriptorTable(ROOT_TABLE, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table });
            let spare = self.spare.GetGPUVirtualAddress();
            let of = |p: u32| views.iter().find(|v| v.0 == p).map_or(spare, |v| v.1);
            l.SetComputeRootUnorderedAccessView(ROOT_TREE, of(ROOT_TREE));
            for p in ROOT_READ..ROOT_WRITTEN {
                l.SetComputeRootShaderResourceView(p, of(p));
            }
            for p in ROOT_WRITTEN..ROOT_WRITTEN + 5 {
                l.SetComputeRootUnorderedAccessView(p, of(p));
            }
            l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, frame, C_FRAME);
            l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, tree, C_BYTES);
            l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, anew, C_ANEW);
            l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, entries | crate::swrtstreet::by_day(), places::C_ENTRIES);
            l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, uncounted(), C_LISTED);
        }
    }
}

/// The marks of the cells as the last two gathers bound them, with their frames: the title has two buffers in turns, and its lists are
/// recorded by several threads, so which of them is this frame's is not known; the other is written anew before it is read.
static MARKS: Mutex<Vec<(Words, u64)>> = Mutex::new(Vec::new());
/// The probes of a frame, as the title's program that filters their light has them bound.
#[derive(Clone)]
pub(super) struct Lit {
    pub(super) cells: Words,
    pub(super) far: Arc<crate::resource::HostTexture>,
    pub(super) light: Arc<crate::resource::HostTexture>,
}
/// The title has two sets of table, distances and light in turns, and names the turn in its frame's constants. Its lists are recorded by
/// several threads: where our rays end before this frame's set was seen, it is the one seen under the same turn two frames before.
struct Turns<T>(Vec<(u32, u64, T)>);
/// A set not seen for longer than this many frames is not taken.
const TURN_FRESH: u64 = 4;
impl<T> Turns<T> {
    fn note(&mut self, turn: u32, now: u64, set: T) {
        self.0.retain(|s| s.0 != turn && now.saturating_sub(s.1) <= TURN_FRESH);
        self.0.push((turn, now, set));
    }
    /// The set of `turn` and the frames since it was seen; none from before the frame `since`, the last cut's.
    fn of(&self, turn: u32, now: u64, since: u64) -> Option<(&T, u64)> {
        self.0.iter().find(|s| s.0 == turn && s.1 >= since).map(|s| (&s.2, now.saturating_sub(s.1))).filter(|s| s.1 <= TURN_FRESH)
    }
}
static LIT: Mutex<Turns<Lit>> = Mutex::new(Turns(Vec::new()));
/// The set of `turn` for a pass in this frame, with the frames since it was seen. (A picture whose memory is others' too holds only in
/// its own frame.)
pub(super) fn lit_of(turn: u32) -> Option<(Lit, u64)> {
    let lit = LIT.lock().unwrap_or_else(|e| e.into_inner()).of(turn, crate::frame::current(), ANEW.load(Relaxed)).map(|(l, age)| (l.clone(), age));
    lit.filter(|(l, age)| *age == 0 || ![&l.far, &l.light].iter().any(|t| crate::poolheap::pooled(&t.texture)))
}
/// Frames, since the last line of the log, whose long rays took a set seen in an earlier frame, and those that had none.
static BEFORE: AtomicU64 = AtomicU64::new(0);
static LEFT: AtomicU64 = AtomicU64::new(0);

/// Where the title's constants name the picture of the probes' light of this frame, among all its pictures, and of the other turn.
const TURN: u64 = 0x568;
/// The turn the frame's constants name; None where they cannot be read or name none.
pub(super) fn turn_of(globals: &Words) -> Option<u32> {
    if globals.len < TURN + 16 {
        return None;
    }
    let from = crate::pieces::readable(globals.address + TURN, 16, crate::pieces::Reader::Constants);
    let mut b = [0u8; 16];
    crate::safecopy::copy_known(from as *const u8, b.as_mut_ptr(), 16).then(|| turn_in(&b)).flatten()
}
fn turn_in(b: &[u8; 16]) -> Option<u32> {
    let [now, other] = [0, 12].map(|k| u32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]));
    (now != other).then_some(now)
}

const _: () = assert!(WORLD_LEAST <= TILES && LEVELS_LEAST * CELLS_A_LEVEL <= CELLS);

/// Where they say how many levels the probes' grid has, and that number; None where it cannot be read.
const LEVELS: u64 = 0x72c;
fn levels_of(globals: &Words) -> Option<u64> {
    if globals.len < LEVELS + 4 {
        return None;
    }
    let from = crate::pieces::readable(globals.address + LEVELS, 4, crate::pieces::Reader::Constants);
    let mut b = [0u8; 4];
    crate::safecopy::copy_known(from as *const u8, b.as_mut_ptr(), 4).then(|| u64::from(u32::from_le_bytes(b)))
}

fn marks_view(marks: &Words) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R8_UINT,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { FirstElement: marks.shadow.offset(marks.address), NumElements: marks.len as u32, ..Default::default() },
        },
    }
}
pub(super) fn again(w: &Words) -> Words {
    Words { shadow: w.shadow.clone(), address: w.address, len: w.len }
}

/// The title has just dispatched its world probes' rays with `args` (its arguments and where they lie): ours over them.
pub(crate) fn gathered(list: &HostList, state: &mut State, views: &Views, args: (&ID3D12Resource, u64)) {
    let _time = titlelamps::span(titlelamps::Part::World);
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let (Some(pass), Some(t), Some((tree, bytes))) = (pass(device), passes(device), crate::swrt::buffer()) else { return };
    let of = |k: usize| MISSING.or_say(places::words_at(list, views, &PLACES[k]), &PLACES[k], PASS, SO);
    let (Some(items), Some(grid), Some(told), Some(records), Some(marks), Some(counts)) = (of(0), of(1), of(2), of(3), of(4), of(5)) else { return };
    let Some(far) = MISSING.or_say(places::picture_at(views, &PLACES[6]), &PLACES[6], PASS, SO) else { return };
    if !places::laid_out(&far.texture, 18) {
        return OTHER_RAYS.say(PASS, "world probes: rays, 256 a probe", SO);
    }
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    // (Asked before these are lit, so that what is lit in the frame of a new hour is of that hour.)
    hour();
    let now = crate::frame::current();
    // SAFETY: slots of our heap; live resources, which the list keeps below; an open list.
    unsafe {
        views_of(device, pass, cpu, [None, None], Some(&far.texture), None);
        wait(&list7, ALL, ALL);
        crate::cardzones::own(list, "layer: title light, world probes' rays");
        let at = |r: &ID3D12Resource| r.GetGPUVirtualAddress();
        let views = [
            (ROOT_TREE, at(tree)),
            (ROOT_READ, items.gpu()),
            (ROOT_READ + 1, grid.gpu()),
            (ROOT_READ + 2, at(args.0) + args.1),
            (ROOT_WRITTEN, records.gpu()),
            (ROOT_WRITTEN + 1, counts.gpu()),
            (ROOT_WRITTEN + 2, at(&t.own)),
            (ROOT_WRITTEN + 3, told.gpu()),
        ];
        t.bind(l, (&pass.heap_of(table), table), &views, (now as u32, crate::swrt::told_of(bytes) & !31 | sun::told() | if holds() { HOLDS } else { 0 }, ANEW.load(Relaxed) as u32, places::entries(&[(records.len, 1536), (counts.len, 4)], TILES)));
        let open = mirror::open(device);
        if let Some(open) = open {
            l.SetComputeRootUnorderedAccessView(ROOT_WRITTEN + 4, at(open));
            list.keep(open);
        }
        // (Those listed past what we walk are told to be none of ours, or a room's rays would take the sky the title says of them.)
        l.SetComputeRoot32BitConstant(ROOT_CONSTANTS, places::entries(&[(items.len, 8)], CELLS) | u32::from(open.is_some()) << 31 | uncounted(), C_LISTED);
        l.SetPipelineState(&t.clear);
        l.Dispatch(PROBES as u32 / 64, 1, 1);
        // (As many groups as the title's own, of which ours need half: the shader leaves the rest.)
        for pipe in [&t.walk, &t.settle] {
            wait(&list7, SHADED, SHADED);
            l.SetPipelineState(pipe);
            l.ExecuteIndirect(&pass.trace.dispatch, 1, args.0, args.1, None, 0);
        }
        wait(&list7, ALL, ALL);
    }
    counted(list, device, &list7, &t.own);
    list.keep(tree);
    list.keep(&t.own);
    list.keep(&t.spare);
    list.keep(args.0);
    list.keep(&far.texture);
    for w in [&records, &counts, &told] {
        w.shadow.gpu_writes(list, w.address, w.len);
    }
    for w in [&items, &grid, &told, &records, &counts] {
        list.hold_copy(&w.shadow);
    }
    let mut kept = MARKS.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|m| m.0.address != marks.address && now.saturating_sub(m.1) <= 4);
    kept.push((marks, now));
    if kept.len() > 2 {
        kept.remove(0);
    }
    drop(kept);
    state.after_foreign(list);
}

/// The slots of a table of ours: the marks (u5, u6), the distances to write (u7) or to read (t4) and the light (t5).
///
/// # Safety
/// `cpu` is a table of the pass's heap; the resources live as long as the list that uses it.
pub(super) unsafe fn views_of(device: &ID3D12Device, pass: &Pass, cpu: usize, marks: [Option<&Words>; 2], far: Option<&ID3D12Resource>, read: Option<(&ID3D12Resource, &ID3D12Resource)>) {
    let slot = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * pass.step) as usize };
    let nothing = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R8_UINT,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV::default() },
    };
    // SAFETY: the caller's.
    unsafe {
        for (k, m) in marks.into_iter().enumerate() {
            match m {
                Some(m) => device.CreateUnorderedAccessView(&m.shadow.buffer, None::<&ID3D12Resource>, Some(&marks_view(m)), slot(k as u32)),
                None => device.CreateUnorderedAccessView(None::<&ID3D12Resource>, None::<&ID3D12Resource>, Some(&nothing), slot(k as u32)),
            }
        }
        device.CreateUnorderedAccessView(far, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16_FLOAT)), slot(2));
        device.CreateShaderResourceView(read.map(|r| r.0), Some(&srv(DXGI_FORMAT_R16_FLOAT, 0)), slot(3));
        device.CreateShaderResourceView(read.map(|r| r.1), Some(&srv(DXGI_FORMAT_R32_UINT, 0)), slot(4));
    }
}

/// The title is about to give the probes their rooms: what our hits say of them first.
pub(crate) fn rooms(list: &HostList, state: &mut State, views: &Views) {
    let _time = titlelamps::span(titlelamps::Part::World);
    if let Some(t) = crate::host::host().and_then(|h| passes(&h.device)) {
        bounce::told(list, state, views, &t.own, WORLD_LEAST);
    }
}

/// Whether the title's table of the probes, `len` bytes, has room for the `levels` its constants name; and, where either is not as in the
/// frame before (`last`), a line about them, unless all was and is well.
///
/// It can be short by the title's own doing (0x140CD3B40): a frame reset makes the tables for the number of levels of before it, and only
/// then takes the new number over. So from "low" (three) to a higher global illumination quality (five) two are missing until the next
/// frame reset; from a higher one to low there are two too many.
fn table_of(last: &mut Option<(u64, u64)>, len: u64, levels: u64) -> (bool, Option<String>) {
    let (now, needs) = ((len, levels), levels * CELLS_A_LEVEL * 4);
    let whole = len >= needs;
    let before = last.replace(now);
    if before == Some(now) || (whole && before.is_none_or(|(len, levels)| len >= levels * CELLS_A_LEVEL * 4)) {
        return (whole, None);
    }
    let sizes = format!("world probes: the title's table has {len} bytes, {} levels; its constants name {levels} levels, {needs} bytes", len / (CELLS_A_LEVEL * 4));
    let so = if whole { "our long rays end in them again" } else { "it made the table before it took the new number of levels over, so until its next frame reset our long rays go on as without them (LARP_SWRT_WORLD)" };
    (whole, Some(format!("{sizes}: {so}")))
}

/// The title is about to filter its probes' light, the last it does with them: where they lie in this frame, for [`end`].
pub(crate) fn noted(views: &Views) {
    let _time = titlelamps::span(titlelamps::Part::World);
    let Some(turn) = words(views, 0, 20, false).as_ref().and_then(turn_of) else { return missing("turn") };
    let now = crate::frame::current();
    // (Dispatched twice a frame, over the same.)
    if LIT.lock().unwrap_or_else(|e| e.into_inner()).of(turn, now, 0).is_some_and(|s| s.1 == 0) {
        return;
    }
    let (Some(cells), Some((_, far)), Some((_, light))) = (words(views, 0, 37, false), view(views, 1, 2).and_then(texture_of), view(views, 1, 5).and_then(texture_of)) else {
        return missing("table or pictures");
    };
    // (The card reads it without a check of its end, as far as the constants say it goes.)
    let levels = words(views, 0, 20, false).as_ref().and_then(levels_of).map_or(CELLS / CELLS_A_LEVEL, |n| n.min(CELLS / CELLS_A_LEVEL));
    static ROOM: Mutex<Option<(u64, u64)>> = Mutex::new(None);
    let (whole, said) = table_of(&mut ROOM.lock().unwrap_or_else(|e| e.into_inner()), cells.len, levels);
    if let Some(said) = said {
        tracing::info!("{said}");
    }
    if !whole {
        return;
    }
    if !places::laid_out(&far.texture, 18) {
        return OTHER_RAYS.say(PASS, "world probes: rays, 256 a probe", SO);
    }
    LIT.lock().unwrap_or_else(|e| e.into_inner()).note(turn, now, Lit { cells, far, light });
}

/// Our rooms' rays, walked and not yet lit (`hits`): those that go farther than the title's own end in its world probes. `globals`: the
/// frame's constants, `turn`: which of the title's two sets they name. Left out, and counted, where that set is not known. The list is left with our root signature.
pub(super) fn end(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7, hits: &ID3D12Resource, (globals, turn): (u64, Option<u32>)) {
    if !crate::swrtworld::on() {
        return;
    }
    if globals == 0 {
        LEFT.fetch_add(1, Relaxed);
        return missing("grid");
    }
    let now = crate::frame::current();
    let Some((Lit { cells, far, light }, age)) = turn.and_then(lit_of) else {
        LEFT.fetch_add(1, Relaxed);
        return missing("light in this frame");
    };
    if age != 0 {
        BEFORE.fetch_add(1, Relaxed);
    }
    let (Some(t), Some((tree, bytes))) = (passes(device), crate::swrt::buffer()) else { return };
    let marks: Vec<Words> = MARKS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|m| now.saturating_sub(m.1) <= 4).map(|m| again(&m.0)).collect();
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    wait(list7, SHADED, ALL);
    crate::cardzones::own(list, "layer: title light, rays end in world probes");
    // SAFETY: slots of our heap; live resources, which the list keeps; an open list.
    unsafe {
        views_of(device, pass, cpu, [marks.first(), marks.get(1)], None, Some((&far.texture, &light.texture)));
        let at = |r: &ID3D12Resource| r.GetGPUVirtualAddress();
        let views = [(ROOT_TREE, at(tree)), (ROOT_READ + 1, globals), (ROOT_READ + 3, cells.gpu()), (ROOT_WRITTEN + 2, at(&t.own)), (ROOT_WRITTEN + 4, at(hits))];
        // (The table's own end, not that of this frame's grid: it may be of a frame before, when the grid had fewer levels.)
        t.bind(l, (&pass.heap_of(table), table), &views, (now as u32, crate::swrt::told_of(bytes) & !31, hour() as u32, places::entries(&[(cells.len, 4)], CELLS)));
        l.SetPipelineState(&t.end);
        l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0);
    }
    wait(list7, SHADED, ALL);
    list.keep(tree);
    list.keep(&t.own);
    list.keep(&t.spare);
    list.keep(&far.texture);
    list.keep(&light.texture);
    list.hold_copy(&cells.shadow);
    for m in &marks {
        m.shadow.gpu_writes(list, m.address, m.len);
        list.hold_copy(&m.shadow);
    }
}

static MISSING: places::Missing = places::Missing::new();
/// Said by itself: it holds for as long as the title's highest quality is set, and another word of the same minute would hide it.
static OTHER_RAYS: places::Missing = places::Missing::new();
const PASS: &str = "world probes";
const SO: &str = "rays go on as without them then (LARP_SWRT_WORLD)";
fn missing(what: &str) {
    MISSING.say(PASS, &format!("world probes: {what}"), SO);
}
/// Of the program's own table: the list (a cell and its tile; it has room for as many as we take in a frame, for the card reads it without a
/// check of its end), the frame's constants, its own, the records, the marks, the counts and the distances.
pub(super) const PLACES: [Place; 7] = [
    Place(1, 0, Kind::Read, 8, PROBES * 8, "world probes' list"),
    Place(0, 20, Kind::Read, 0, 0x734, "frame's constants"),
    Place(1, 17, Kind::Constants, 0, 0x58, "world probes' constants"),
    Place(1, 10, Kind::Written, 0, WORLD_LEAST * 1536, "world probes' records"),
    Place(0, 91, Kind::Written, 0, LEVELS_LEAST * CELLS_A_LEVEL, "cache's marks"),
    Place(1, 9, Kind::Written, 0, WORLD_LEAST * 4, "world probes' counts"),
    Place(1, 15, Kind::Written, 0, 0, "world probes' distances"),
];

/// The bytes of counts at our buffer's start.
const COUNTED: usize = 72;
/// What says beside the entries of the title's list that nothing is counted in this frame (`world_uncounted`).
fn uncounted() -> u32 {
    u32::from(!crate::swrttitle::counts()) << 30
}
const _: () = assert!(CELLS < 1 << 30);
/// The counts, back from the card in the frames that are counted.
struct Counted(ID3D12Resource, u64);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Counted {}
impl Drop for Counted {
    fn drop(&mut self) {
        // SAFETY: our readback buffer of so many words, which nothing writes any more.
        let now = unsafe {
            let mut data = std::ptr::null_mut();
            if self.0.Map(0, Some(&D3D12_RANGE { Begin: 0, End: COUNTED }), Some(&mut data)).is_err() || data.is_null() {
                return;
            }
            let words = data.cast::<[u32; COUNTED / 4]>().read_unaligned();
            self.0.Unmap(0, Some(&D3D12_RANGE::default()));
            words
        };
        // (They only grow, and go round.)
        static LAST: Mutex<Option<([u32; COUNTED / 4], u64)>> = Mutex::new(None);
        let Some((before, frame)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).replace((now, self.1)).filter(|l| l.1 < self.1) else { return };
        let of = self.1 - frame;
        let since: [u32; COUNTED / 4] = std::array::from_fn(|k| now[k].wrapping_sub(before[k]));
        // (One of them is counted, `crate::swrttitle::counts`.)
        let each = |k: usize| f64::from(since[k]);
        tracing::info!(
            "world probes: a frame of the last {of}: {:.0} cells about our probes asked for (with repeats), {:.1} probes in the title's list, {:.1} of them walked, {:.1} of them in rooms and filled, {:.1} outdoors and filled (LARP_SWRT_STREET=1), {:.1} left out where the tree is not whole, {:.1} inside walls (LARP_SWRT_INSIDE=1); with LARP_SWRT_WORLD_HOLD {:.2} kept what they had while the tree is not whole there, {:.2} went back to the title's and {:.2} are partly in a room; {:.0} of their rays met a surface, {:.1} left the tree (dark, but for {:.1} of rooms up to the sky: LARP_SWRT_DAYLIGHT=1). \
             Of our rays {:.0} went farther than the title's, {:.0} of them ended there with a probe's light, {:.2e} on average in its picture's units; {:.0} went on. \
             Of these frames {} took the probes' pictures as seen under the same turn before, {} had none and let every ray go on. \
             Card times (LARP_CARD_TIMES=1) are under layer: title light, world probes' rays / rays end in world probes",
            each(10), each(9), each(0), each(1) - each(11), each(11), each(4), each(13), each(14), each(16), each(17), each(2), each(3), each(12), each(5), each(6), f64::from(since[7]) / 65536.0 / f64::from(since[6].max(1)), each(5) - each(6),
            BEFORE.swap(0, Relaxed), LEFT.swap(0, Relaxed),
        );
    }
}
fn counted(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, own: &ID3D12Resource) {
    if !crate::swrttitle::counts() {
        return;
    }
    let frame = crate::frame::current();
    let Some(back) = readback(device, COUNTED as u64) else { return };
    // SAFETY: an open list; both buffers live, the range inside them.
    unsafe { list.list().CopyBufferRegion(&back, 0, own, 0, COUNTED as u64) };
    wait(list7, ALL, ALL);
    list.hold(Box::new(Counted(back, frame)));
}

#[cfg(test)]
pub(super) mod tests {
    /// The programs of play, or those for the software device, for the tests of a pass beside these.
    pub(in crate::screenprobes) fn code(play: bool) -> [&'static [u8]; 4] {
        [CODE[0], if play { CODE[1] } else { include_bytes!(concat!(env!("OUT_DIR"), "/world_walk_small.dxil")) }, CODE[2], CODE[3]]
    }

    use super::super::worldcache::tests::Card;
    use super::*;
    use crate::swrt::tree::tests as trees;
    use bounce::tests::{SIDES, a_tree, by_night, halves, house};

    /// Our rays end before the title's filter was seen, and after it, and with our count of frames moved on between the two: each time
    /// it is the set the frame's constants name, and none where that was not seen lately. The words are those of recorded frames.
    #[test]
    fn end_before_noted_takes_the_set_of_its_turn() {
        let constants = |now: u32, other: u32| {
            let mut b = [0u8; 16];
            for (at, w) in [(0, now), (4, now + 3), (8, now + 6), (12, other)] {
                b[at..at + 4].copy_from_slice(&w.to_le_bytes());
            }
            b
        };
        let (even, odd) = (turn_in(&constants(810, 880)).expect("a turn"), turn_in(&constants(880, 810)).expect("a turn"));
        assert_eq!((even, odd, turn_in(&[0; 16])), (810, 880, None));
        let mut sets = Turns(Vec::new());
        assert!(sets.of(even, 3482, 0).is_none());
        sets.note(even, 3482, "even");
        // The other turn's first frame, its end before its set was seen: none, not the last frame's.
        assert!(sets.of(odd, 3483, 0).is_none());
        sets.note(odd, 3483, "odd");
        // End before noted: this frame's own set, not the last frame's.
        assert_eq!(sets.of(even, 3484, 0), Some((&"even", 2)));
        sets.note(even, 3484, "even again");
        assert_eq!(sets.of(even, 3484, 0), Some((&"even again", 0)));
        assert_eq!(sets.of(even, 3485, 0), Some((&"even again", 1)), "the count moved on between the two");
        assert_eq!(sets.of(odd, 3485, 0), Some((&"odd", 2)));
        assert_eq!(sets.0.len(), 2);
        // Not seen for long: none.
        assert!(sets.of(odd, 3488, 0).is_none());
        // A cut in frame 3490: what was seen before it is of another place; what is seen in its own frame counts.
        sets.note(even, 3489, "before");
        assert!(sets.of(even, 3490, 3490).is_none() && sets.of(even, 3490, 0).is_some());
        sets.note(even, 3490, "after");
        assert_eq!(sets.of(even, 3490, 3490), Some((&"after", 0)));
        sets.note(even, 3488, "even");
        assert_eq!(sets.0.len(), 1);
    }

    /// The quality low, then medium for good, then a frame reset, then low: said once for each change, and not again while it stays.
    #[test]
    fn a_table_made_too_short_is_told_once_a_change() {
        let bytes = |levels: u64| levels * CELLS_A_LEVEL * 4;
        let mut last = None;
        let mut frames = |table: u64, levels: u64| -> (bool, Vec<String>) {
            let seen: Vec<_> = (0..900).map(|_| table_of(&mut last, bytes(table), levels)).collect();
            assert!(seen.iter().all(|s| s.0 == seen[0].0));
            (seen[0].0, seen.into_iter().filter_map(|s| s.1).collect())
        };
        // A start at low: the game's program comes with five levels, so the first table has room for them.
        assert_eq!(frames(5, 3), (true, Vec::new()));
        assert_eq!(frames(3, 3), (true, Vec::new()));
        let (whole, said) = frames(3, 5);
        assert!(!whole && said.len() == 1, "{said:?}");
        assert!(said[0].contains("393216 bytes, 3 levels") && said[0].contains("5 levels, 655360 bytes"), "{said:?}");
        let (whole, said) = frames(5, 5);
        assert!(whole && said.len() == 1 && said[0].ends_with("again"), "{said:?}");
        assert_eq!(frames(5, 3), (true, Vec::new()));
        // And a second time.
        assert_eq!(frames(3, 5).1.len(), 1);
    }

    /// The quality from low to medium and back while our rays end in a set of frames before: the card is told how far that set's own table
    /// goes, whatever levels the grid has by then.
    #[test]
    fn an_older_table_is_read_as_far_as_it_goes() {
        let bytes = |levels: u64| levels * CELLS_A_LEVEL * 4;
        let cells = |s: Option<(&u64, u64)>| s.map(|(len, age)| (u64::from(places::entries(&[(*len, 4)], CELLS)) / CELLS_A_LEVEL, age));
        let mut sets = Turns(Vec::new());
        sets.note(810, 100, bytes(3));
        sets.note(880, 101, bytes(3));
        // Medium from frame 102 on, its sets not seen yet: up to four frames the old ones stand, with their three levels.
        assert_eq!([102, 104].map(|now| cells(sets.of(810, now, 0))), [Some((3, 2)), Some((3, 4))]);
        assert_eq!(cells(sets.of(810, 105, 0)), None);
        sets.note(810, 104, bytes(5));
        assert_eq!((cells(sets.of(810, 104, 0)), cells(sets.of(880, 105, 0))), (Some((5, 0)), Some((3, 4))));
        // And low again: five levels under a grid of three are all there.
        assert_eq!(cells(sets.of(810, 106, 0)), Some((5, 2)));
        sets.note(810, 106, bytes(3));
        assert_eq!(cells(sets.of(810, 107, 0)), Some((3, 1)));
        assert_eq!(places::entries(&[(3072 * 1536, 1536), (3000 * 4, 4)], TILES), 3000);
    }

    /// The house of `bounce::tests` with a world probe in either room, one behind the wall and one outdoors: every ray of theirs ends
    /// where asking each triangle says, their records name the things' rooms, and outdoors stays the title's. Then a room's probe looks
    /// along the house: what it meets within the title's length stays as it is, what lies farther takes the light of the probe about
    /// its start, none of the one behind the wall or outdoors; and where no light of ours is, all stays.
    #[test]
    fn rays_end_in_the_probes_of_their_room() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [CODE[0], include_bytes!(concat!(env!("OUT_DIR"), "/world_walk_small.dxil")), CODE[2], CODE[3]];
        if small[1].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_house(Card::software(), small, false, false, false);
        the_house(Card::software(), small, false, false, true);
    }
    /// The same on the card, by the programs of play.
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_rays_end"]
    fn the_cards_rays_end_in_the_probes_of_their_room() {
        for sky in [false, true] {
            for walls in [false, true] {
                the_house(Card::new(), CODE, false, sky, walls);
                the_house(Card::new(), STREET, true, sky, walls);
            }
        }
    }
    /// The same where the street has probes of ours too: the one outdoors holds what its rays met, and the sky where they left; a probe
    /// in the street takes its light and none of a room's, and rooms' rays end as before.
    #[test]
    fn rays_of_the_street_end_in_the_probes_outdoors() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [CODE[0], include_bytes!(concat!(env!("OUT_DIR"), "/world_walk_street_small.dxil")), STREET[2], STREET[3]];
        if small[1].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_house(Card::software(), small, true, false, false);
        the_house(Card::software(), small, true, false, true);
        // By day the same programs do what they do without the switch.
        the_house(Card::software(), small, false, false, false);
    }

    /// One room open above (`LARP_SWRT_DAYLIGHT`): what leaves it has met the title's sky.
    #[test]
    fn what_leaves_a_room_upwards_meets_the_sky() {
        let _one = crate::softdevice::one();
        let small: [&[u8]; 4] = [CODE[0], include_bytes!(concat!(env!("OUT_DIR"), "/world_walk_small.dxil")), CODE[2], CODE[3]];
        if small[1].is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_house(Card::software(), small, false, true, false);
    }

    /// The middle of the way of texel (x, y) of sixteen by sixteen, as the title's octahedron has it.
    fn way(x: usize, y: usize) -> [f32; 3] {
        let [x, y] = [x, y].map(|k| (k as f32 + 0.5) * 0.125 - 1.0);
        let d = 1.0 - x.abs() - y.abs();
        let r = 1.0 - d.abs();
        let turn = if r > 0.0 { std::f32::consts::FRAC_PI_4 * ((y.abs() - x.abs()) / r + 1.0) } else { 0.0 };
        let k = r * (2.0 - r * r).sqrt();
        [turn.cos().abs().copysign(x) * k, turn.sin().abs().copysign(y) * k, (1.0 - r * r).abs().copysign(d)]
    }

    /// The first count is no change, a new one is of its own frame, for all that ask in it and after; near rays are long for a while then.
    #[test]
    fn a_set_clock_is_known_by_its_frame() {
        let mut h = Hour(None, 0);
        assert_eq!([(3, 10), (3, 11), (4, 12), (4, 12), (4, 90), (5, 91)].map(|(hours, now)| h.of(hours, now)), [0, 0, 12, 12, 12, 91]);
        assert_eq!([(0, 5), (12, 12), (12, 71), (12, 72)].map(|(hour, now)| settled(hour, now)), [true, false, false, true]);
    }

    #[test]
    fn a_pause_is_gone_on_over_unless_it_is_long_or_has_a_cut_in_it() {
        assert_eq!([(100, 0), (249, 0), (251, 0), (120, 100), (120, 101)].map(|(now, anew)| bridged(100, now, anew)), [true, true, false, true, false]);
    }

    fn the_house(card: Card, code: [&'static [u8]; 4], street: bool, sky: bool, walls: bool) {
        // (`walls`: the probe inside the closed box is told to be so, by its walls' backs.)
        let (eye, about) = ([100.0f32, 200.0, 10.0], [100.25f32, 199.75, 10.125]);
        // (`sky`: one room is open above, and what leaves there is the sky's.)
        let house = if sky { bounce::tests::open_house() } else { house() };
        let all = a_tree(&house, eye, about);
        let all = by_night(all, if street { 1.0 } else { 0.0 });
        let nearest = |from: [f32; 3], d: [f32; 3]| {
            house.iter().enumerate().flat_map(|(k, part)| part.iter().filter_map(move |t| trees::meets(from, d, t)).map(move |t| (t, k))).fold((f32::INFINITY, 0), |a, b| if b.0 < a.0 { b } else { a })
        };
        // The probes' grid: one level of 8 x 8 x 4 cells of 1.5 x 1.5 x 1 m; so a ray's length is 5.196 m.
        let mut grid = vec![0u32; 0x734 / 4];
        let mut put = |at: usize, v: &[u32]| grid[at / 4..][..v.len()].copy_from_slice(v);
        put(944, &eye.map(f32::to_bits));
        put(0x408, &[8, 4]);
        put(0x410, &[3.0f32, 4.5, 1.5, 6.0].map(f32::to_bits));
        put(0x46c, &[2.0f32.to_bits()]);
        put(0x72c, &[1]);
        let most = 6.928_203f32 * 0.75;
        let cells: [([u32; 3], u32); 4] = [([3, 1, 1], 2), ([4, 3, 1], 0), ([3, 5, 1], 3), ([0, 1, 1], 1)];
        let place = |c: [u32; 3]| -> [f32; 3] { [1.5 * c[0] as f32 - 2.25, 1.5 * c[1] as f32 - 0.75, c[2] as f32] };
        let index = |[x, y, z]: [u32; 3]| z + 4 * (y + 8 * x);
        // (More of them than there is room for in a frame; the first four are asked for at first.)
        let list: Vec<u32> = cells.iter().cycle().take(PROBES as usize + 8).flat_map(|&(c, tile)| [index(c), tile]).collect();
        let mut told = vec![0u32; 64];
        told[0x54 / 4] = 0x1050_08E7;
        // The title's table: each cell's tile and room, none elsewhere.
        let mut table = vec![u32::MAX; CELLS as usize];
        for (k, &(c, tile)) in cells.iter().enumerate() {
            table[index(c) as usize] = tile | if k < 3 { SIDES[k] << 17 } else { 0 };
        }

        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let buffer = |w: &[u32]| card.buffer(&bytes(w));
        let words = |b: &ID3D12Resource, n: usize| -> Vec<u32> { card.read(b, 0, n as u64 * 4).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect() };
        let t = Passes::new(&card.device, code).expect("the programs");
        let (tree_at, items, grid, args, told, table) = (buffer(&all), buffer(&list), buffer(&grid), buffer(&[32, 1, 1, 0]), buffer(&told), buffer(&table));
        let (records, counts, marks) = (buffer(&[7; 4 * 384]), buffer(&[0; 64]), [buffer(&[0; 64]), buffer(&[0; 64])]);
        let own = |_: ()| buffer(&vec![0; (BYTES + HELD_BYTES) as usize / 4]);
        let ours = own(());
        let far = card.texture(72, 18, DXGI_FORMAT_R16_FLOAT, 2, &[0u8; 72 * 18 * 2], true);
        // Their light: 0.25, 4, 64 and 1000 by tile 2, 0, 3 and 1, as nine bits and a power of two.
        let e5 = |v: f32| -> u32 {
            let e = v.log2().floor() as i32 + 1;
            let m = (v / 2f32.powi(e - 9)) as u32;
            m | m << 9 | m << 18 | ((e + 15) as u32) << 27
        };
        // (What the title's buffers have: of probes, and for the last step of cells.)
        let entries = std::cell::Cell::new([0u32, 256]);
        let listed = std::cell::Cell::new(0u32);
        let lights = [4.0f32, 1000.0, 0.25, 64.0];
        let picture: Vec<u32> = (0..18 * 72).map(|k| e5(lights[k % 72 / 18])).collect();
        let light = card.texture(72, 18, DXGI_FORMAT_R32_UINT, 4, &bytes(&picture), false);
        // (The frame, the tree, whether a probe that was ours keeps its hits, and the distances' picture: the later frames change them.)
        let now = std::cell::RefCell::new((77u32, tree_at, false, far.clone(), 0u32));
        let list_now = std::cell::RefCell::new((items, args.clone()));
        let run = |own: &ID3D12Resource, hits: Option<&ID3D12Resource>, steps: &[(&ID3D12PipelineState, u32)]| {
            let (cpu, table_at) = card.pass.table(&card.device);
            let at = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
            let (frame, tree_at, hold, far, anew) = &*now.borrow();
            let (items, args) = &*list_now.borrow();
            // SAFETY: slots of the pass's heap; live resources; an open list.
            unsafe {
                views_of(&card.device, &card.pass, cpu, [None, None], hits.is_none().then_some(far), hits.map(|_| (far, &light)));
                for (k, m) in marks.iter().enumerate() {
                    let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT_R8_UINT,
                        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { NumElements: 256, ..Default::default() } },
                    };
                    card.device.CreateUnorderedAccessView(m, None::<&ID3D12Resource>, Some(&view), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + k * card.pass.step as usize });
                }
                for &(pso, groups) in steps {
                    let mut views = vec![
                        (ROOT_TREE, at(tree_at)), (ROOT_READ, at(items)), (ROOT_READ + 1, at(&grid)), (ROOT_READ + 2, at(args)), (ROOT_READ + 3, at(&table)),
                        (ROOT_WRITTEN, at(&records)), (ROOT_WRITTEN + 1, at(&counts)), (ROOT_WRITTEN + 2, at(own)), (ROOT_WRITTEN + 3, at(&told)),
                    ];
                    views.extend(hits.map(|h| (ROOT_WRITTEN + 4, at(h))));
                    t.bind(&card.list, (&card.pass.heap_of(table_at), table_at), &views, (*frame, all.len() as u32 * 4 | if sky { 7 } else { 0 } | if walls { 8 } else { 0 } | if *hold { HOLDS } else { 0 }, *anew, entries.get()[usize::from(hits.is_some())]));
                    card.list.SetComputeRoot32BitConstant(ROOT_CONSTANTS, listed.get(), C_LISTED);
                    card.list.SetPipelineState(pso);
                    card.list.Dispatch(groups, 1, 1);
                    card.uav_barrier();
                }
            }
            card.run();
        };
        // Of a title whose buffers were shorter than its list says nothing is written, and nothing told.
        let short = own(());
        run(&short, None, &[(&t.clear, 2), (&t.walk, 32), (&t.settle, 32)]);
        assert!(card.read(&records, 0, 4 * 1536).chunks_exact(4).all(|w| w == [7, 0, 0, 0]), "no record past the end");
        assert_eq!((words(&counts, 4), words(&short, 48 + 12)[48..].iter().all(|&w| w == 0)), (vec![0; 4], true));
        entries.set([4, 256]);
        run(&ours, None, &[(&t.clear, 2), (&t.walk, 32), (&t.settle, 32)]);

        let far_now = halves(&card, &far, 72, 18);
        let texel = |tile: u32, x: usize, y: usize| far_now[y * 72 + tile as usize * 18 + x];
        let record = card.read(&records, 0, 4 * 1536);
        let rows = words(&ours, 48 + 12);
        let (mut left, mut turned) = (0, [0u32; 2]);
        for (n, &(cell, tile)) in cells.iter().enumerate() {
            let from = place(cell);
            let row = &rows[48 + n * 3..][..3];
            assert_eq!(row[0], tile);
            if n == 3 && street {
                assert_eq!(row[1], 0, "outdoors has no room");
                let mut sky = 0;
                for i in 0..256usize {
                    let (t, k) = nearest(from, way(i & 15, i >> 4));
                    let r = &record[tile as usize * 1536 + i * 6..][..6];
                    let got = texel(tile, 1 + (i & 15), 1 + (i >> 4));
                    if t.is_finite() {
                        assert!((got - t).abs() < 0.003 + 0.002 * t && r[3] & 0x80 != 0, "outdoors, ray {i}: {got} m of {t}");
                        assert_eq!(u32::from(r[4] & 63) | u32::from(r[5]) << 6, if k >= 3 { 0 } else { SIDES[k] });
                    } else {
                        sky += 1;
                        // (A low one may meet a house farther off than the tree knows: no surface, no sky.)
                        let is = if way(i & 15, i >> 4)[2] > 0.5 { got > 9900.0 && r == [0, 0, 0xFF, 0xFF, 0, 0] } else { (17.0..24.1).contains(&got) && r == [0; 6] };
                        assert!(is, "outdoors, ray {i} leaves the tree: {got} {r:?}");
                    }
                }
                assert!((64..250).contains(&sky), "{sky} of 256 leave the house: some must meet it");
                continue;
            }
            if n == 3 {
                assert_eq!(row[1], 0, "outdoors has no room");
                assert!((0..18).all(|k| texel(tile, k, k) == 0.0) && record[tile as usize * 1536..][..1536].chunks_exact(4).all(|w| w == [7, 0, 0, 0]), "outdoors stays the title's");
                continue;
            }
            if walls && n == 2 {
                // (Every quad looks the same way along its axis: of the six walls three show their backs.)
                let c = card.read(&counts, u64::from(tile) * 4, 4);
                let c = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                let (backs, fronts) = (c / 512, c % 512);
                assert!(backs + fronts == 256 && (64..=192).contains(&backs), "inside the walls: {backs} backs, {fronts} fronts");
                assert_eq!(row[1], 0, "and no room");
                assert!((0..18).all(|k| texel(tile, k, k) == 0.0) && record[tile as usize * 1536..][..1536].chunks_exact(4).all(|w| w == [7, 0, 0, 0]), "nor any record of ours");
                continue;
            }
            let (mut own, mut numbered) = ((f32::INFINITY, 0), 0);
            let rays: Vec<(f32, usize)> = (0..256).map(|i| nearest(from, way(i & 15, i >> 4))).collect();
            for &(t, k) in rays.iter().filter(|r| r.0.is_finite() && r.1 < 3) {
                numbered += 1;
                own = if t < own.0 { (t, k) } else { own };
            }
            assert_eq!((row[1], row[2] & 0x1FFF), (numbered, SIDES[own.1]), "probe {n}: its vote");
            for (i, &(t, k)) in rays.iter().enumerate() {
                let r = &record[tile as usize * 1536 + i * 6..][..6];
                let got = texel(tile, 1 + (i & 15), 1 + (i >> 4));
                if t.is_infinite() {
                    left += 1;
                    assert!(sky && way(i & 15, i >> 4)[2] > 0.0 && got > 9900.0 && r == [0, 0, 0xFF, 0xFF, 0, 0], "probe {n}, ray {i} leaves upwards: {got} {r:?}");
                    continue;
                }
                assert!((got - t).abs() < 0.003 + 0.002 * t, "probe {n}, ray {i}: {got} m, every triangle asked: {t} of {k}");
                assert!(r[3] & 0x80 != 0);
                assert!(k != 1 || r[0] & 0x3F == if sky && !street { 0x0A } else { 0x10 }, "probe {n}, ray {i}: cloth, lit from behind by day alone");
                if k == 1 {
                    // (Its normal: to the ray, and by day away from it in half of them.)
                    let (y, x) = ((f32::from(r[0] >> 6 | (r[1] & 7) << 2)) / 15.5 - 1.0, f32::from(r[1] >> 3) / 15.5 - 1.0);
                    let z = 1.0 - x.abs() - y.abs();
                    let over = (-z).max(0.0);
                    let away = trees::dot([x - over.copysign(x), y - over.copysign(y), z], way(i & 15, i >> 4)) > 0.0;
                    assert!(sky && !street || !away, "cloth's normal is turned by day alone");
                    turned[usize::from(away)] += 1;
                }
                assert_eq!(u32::from(r[4] & 63) | u32::from(r[5]) << 6, if k == 3 { SIDES[own.1] } else { SIDES[k] }, "probe {n}, ray {i}: the room of {k}");
            }
            for k in 0..16 {
                assert_eq!([texel(tile, 0, 16 - k), texel(tile, 17, 16 - k), texel(tile, 16 - k, 0), texel(tile, 16 - k, 17)], [texel(tile, 1, 1 + k), texel(tile, 16, 1 + k), texel(tile, 1 + k, 1), texel(tile, 1 + k, 16)]);
            }
            assert_eq!([texel(tile, 0, 0), texel(tile, 17, 0), texel(tile, 0, 17), texel(tile, 17, 17)], [texel(tile, 16, 16), texel(tile, 1, 16), texel(tile, 16, 1), texel(tile, 1, 1)]);
        }
        if street {
            assert_eq!((rows[0], rows[1], rows[11], rows[2] + rows[3], rows[4]), (4, 4 - u32::from(walls), 1, if walls { 768 } else { 1024 }, 0));
        } else {
            assert_eq!(rows[..5], if walls { [4, 2, 512 - left, left, 0] } else { [4, 3, 768 - left, left, 0] });
        }
        assert_eq!(rows[13], u32::from(walls));
        assert_eq!(words(&told, 64)[0x54 / 4], if sky { 0x1050_08E7 } else { 0x0050_08E7 });
        if sky && !street {
            assert!(turned[0].abs_diff(turned[1]) * 8 < turned[0] + turned[1], "cloth on either side alike: {turned:?}");
        }
        assert_eq!((left > 30, words(&ours, 13)[12]), (sky, left), "{left} rays leave");
        if sky {
            return;
        }

        // The tree is whole nowhere for a while, as when a door opens on what is not built yet: the title's word (here 9s and no distance)
        // stands for every probe, or with the hold each of ours has the hits it had, its room and its count, for so many frames.
        if !walls {
            let mut torn = all.clone();
            torn[3] = 0;
            let (whole, torn) = (now.borrow().1.clone(), buffer(&torn));
            let said = |b: &ID3D12Resource| card.read(b, 0, 4 * 1536);
            let nines = buffer(&[9; 4 * 384]);
            let own = own(());
            let steps = [(&t.clear, 2), (&t.walk, 32), (&t.settle, 32)];
            let mut shown = Vec::new();
            for (frame, tree, hold, anew) in
                [(77, &whole, true, 0), (78, &torn, false, 0), (79, &whole, true, 0), (80, &torn, true, 0), (81, &torn, true, 79), (79 + 601, &torn, true, 0), (82, &torn, true, 80)]
            {
                let away = card.texture(72, 18, DXGI_FORMAT_R16_FLOAT, 2, &[0u8; 72 * 18 * 2], true);
                // SAFETY: an open list; live buffers.
                unsafe { card.list.CopyBufferRegion(&records, 0, &nines, 0, 4 * 1536) };
                card.run();
                *now.borrow_mut() = (frame, tree.clone(), hold, away.clone(), anew);
                run(&own, None, &steps);
                shown.push((said(&records), halves(&card, &away, 72, 18), words(&own, 48 + 12)[48..].to_vec()));
            }
            for tile in [0, 2, 3] {
                let of = |r: &[u8]| r[tile * 1536..][..1536].to_vec();
                assert!(of(&shown[0].0) == of(&record), "tile {tile}: keeping changes nothing where the tree is whole");
            }
            assert_eq!(shown[0].2, rows[48..]);
            // The one outside, by day: what it meets of the house's rooms is told, the sky stays everywhere else.
            let mut halves_of = 0;
            if !street {
                let rays: Vec<(f32, usize)> = (0..256).map(|i| nearest(place(cells[3].0), way(i & 15, i >> 4))).collect();
                let numbered = rays.iter().filter(|r| r.0.is_finite() && r.1 < 3).count();
                println!("the probe outside meets the rooms in {numbered} of 256 rays");
                assert!((16..128).contains(&numbered));
                halves_of = 1;
                for (i, &(t, k)) in rays.iter().enumerate() {
                    let (r, away) = (&shown[0].0[1536 + i * 6..][..6], shown[0].1[(1 + (i >> 4)) * 72 + 18 + 1 + (i & 15)]);
                    if t.is_finite() && k < 3 {
                        assert!((away - t).abs() < 0.003 + 0.002 * t && r[3] & 0x80 != 0, "ray {i} meets a room: {away} of {t} m, {r:?}");
                        assert_eq!(u32::from(r[4] & 63) | u32::from(r[5]) << 6, SIDES[k]);
                    } else {
                        assert!(away > 9900.0 && r == [0, 0, 0xFF, 0xFF, 0, 0], "ray {i} meets the sky: {away} {r:?}");
                    }
                }
            }
            assert!(shown[1].0.chunks_exact(4).all(|w| w == [9, 0, 0, 0]) && shown[1].1.iter().all(|v| *v == 0.0), "without it all go back to the title's word");
            // (A distance is kept as a half, cut and not rounded.)
            let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.001 * b);
            for k in [3, 4] {
                assert!(shown[k].0 == shown[2].0 && shown[k].2 == shown[2].2 && near(&shown[k].1, &shown[2].1), "frame {k}: each has what it had");
            }
            assert!(shown[2] == shown[0]);
            assert_eq!(shown[5].0, shown[1].0, "and not for ever");
            assert!(shown[6].0 == shown[1].0 && shown[6].1 == shown[1].1, "nor over a cut or a load");
            let head = words(&own, 18);
            assert_eq!(head[17], 2 * halves_of);
            assert_eq!((head[14], head[16]), (8, 0), "kept in two frames, given back by none in time");
            *now.borrow_mut() = (77, whole, false, far.clone(), 0);
        }

        // A room's probe at the south wall, looking along the house and through the opening into the other room.
        let from = [2.6f32, 0.2, 1.1];
        let ways: Vec<[f32; 3]> = (0..64)
            .map(|i| {
                let (x, z) = (((i & 7) as f32 - 3.5) * 0.25, ((i >> 3) as f32 - 3.5) * 0.1);
                let l = (x * x + 1.0 + z * z).sqrt();
                [x / l, 1.0 / l, z / l]
            })
            .collect();
        let met: Vec<(f32, usize)> = ways.iter().map(|&d| nearest(from, d)).collect();
        let mut hits = vec![0u32; title::BYTES as usize / 4];
        for (i, (d, m)) in ways.iter().zip(&met).enumerate() {
            let r = [from[0], from[1], from[2], d[0], d[1], d[2], m.0].map(f32::to_bits);
            hits[i * 12..][..7].copy_from_slice(&r);
            hits[i * 12 + 7..][..5].copy_from_slice(&[0x8000_0000, 5, 1, 6, 7]);
        }
        let look = |own: &ID3D12Resource| {
            let h = buffer(&hits);
            run(own, Some(&h), &[(&t.end, 1)]);
            words(&h, 64 * 12)
        };
        // A table of a frame before with no room for the level the grid has now (its 8 x 8 x 4 cells): it is not read, every ray stays.
        entries.set([4, 255]);
        assert_eq!(look(&ours), hits[..64 * 12]);
        entries.set([4, 256]);
        let counted = |o: &ID3D12Resource| words(o, 8)[5];
        assert_eq!(counted(&ours), 0);
        let ends = look(&ours);
        // The clock set since these were lit (in frame 77): none of them answers, every ray stays as it is. Set in that very frame, before: all do.
        let same = now.borrow().4;
        let took = card.read(&ours, 0, 32);
        for (hour, answers) in [(78, false), (77, true)] {
            now.borrow_mut().4 = hour;
            assert_eq!(look(&ours) == ends, answers, "the hour of frame {hour}");
            assert!(answers || look(&ours) == hits[..64 * 12], "light of another hour");
        }
        now.borrow_mut().4 = same;
        // (Its counts as they were, for what follows.)
        let up = card.buffer(&took);
        // SAFETY: an open list; live buffers.
        unsafe { card.list.CopyBufferRegion(&ours, 0, &up, 0, 32) };
        card.run();
        let mut ended = 0;
        for (i, m) in met.iter().enumerate() {
            let (was, now) = (&hits[i * 12..][..12], &ends[i * 12..][..12]);
            if m.0 <= most || now[9] == 1 {
                assert_eq!(now, was, "ray {i} ends at {} as it did", m.0);
                continue;
            }
            ended += 1;
            assert_eq!((now[6], now[7], now[9], now[10]), (10000f32.to_bits(), 0, 4, most.to_bits()), "ray {i}");
            let l = [now[0], now[1], now[2]].map(f32::from_bits);
            // (The probe of the other room stands in view of the start too; the one behind the wall and the one outdoors would show.)
            assert!(l.iter().all(|v| (0.249..=4.01).contains(v)), "ray {i}: {l:?}");
        }
        let long = met.iter().filter(|m| m.0 > most).count();
        println!("{long} of 64 rays go farther than {most} m, {ended} of them end in a probe");
        assert!(long > 5 && ended * 10 > long * 7);
        let now = words(&ours, 8);
        assert_eq!((now[5], now[6]), (long as u32, ended as u32));
        for m in &marks {
            let m = card.read(m, 0, 256);
            let asked: Vec<usize> = (0..256).filter(|&k| m[k] != 0).collect();
            assert!(asked.len() == 4 && asked.iter().all(|&k| m[k] == 8 && k / 4 % 8 == 1), "the cells before it are asked for: {asked:?}");
        }
        if !street {
            // A room's probe half a cell from the grid's edge, some of whose cells lie outside it: no light, and no read past the table
            // (which costs the card).
            let mut out = hits.clone();
            for (i, d) in ways.iter().enumerate() {
                out[i * 12..][..7].copy_from_slice(&[-2.6, 0.2, 1.1, d[0], d[1], d[2], 10000.0].map(f32::to_bits));
                out[i * 12 + 9] = 2;
            }
            let h = buffer(&out);
            run(&ours, Some(&h), &[(&t.end, 1)]);
            assert_eq!(words(&h, 64 * 12), out[..64 * 12]);
        }
        if street {
            // A probe of the street beside the house, whose rays go along it and meet nothing (6); one has no answer (8).
            let mut out = hits.clone();
            for (i, d) in ways.iter().enumerate() {
                let r = [-2.6, 0.2, 1.1, d[0], d[1], d[2], 10000.0].map(f32::to_bits);
                out[i * 12..][..7].copy_from_slice(&r);
                out[i * 12 + 7..][..5].copy_from_slice(&[0, 0, if i == 9 { 8 } else { 6 }, 6, 7]);
            }
            let h = buffer(&out);
            run(&ours, Some(&h), &[(&t.end, 1)]);
            let now = words(&h, 64 * 12);
            for i in 0..64 {
                let (was, now) = (&out[i * 12..][..12], &now[i * 12..][..12]);
                if i == 9 {
                    assert_eq!(now, was);
                    continue;
                }
                assert_eq!((now[9], now[10]), (7, most.to_bits()), "ray {i}");
                assert!((f32::from_bits(now[0]) - 1000.0).abs() < 2.0, "ray {i}: the light of the probe outdoors: {}", f32::from_bits(now[0]));
            }
        }
        // A probe the title's list has behind those there is room for has the title's word, so no light of ours any more; asked about no
        // more entries than the list has.
        {
            let own = own(());
            run(&own, None, &[(&t.clear, 2), (&t.walk, 32), (&t.settle, 32)]);
            let its = |k: usize| {
                let m = place(cells[k].0);
                let n: [u32; 3] = std::array::from_fn(|a| ((m[a] + eye[a]) / [1.5, 1.5, 1.0][a]).floor() as u32);
                let name = 1u32 << 31 | (n[0] & 1023) << 18 | (n[1] & 1023) << 8 | (n[2] & 255);
                let tags = words(&own, (BYTES / 4) as usize)[(12480 + PROBES as usize * (16 + 256 * 12)) / 4..].to_vec();
                tags.chunks_exact(2).find(|t| t[0] == name).map(|t| t[1])
            };
            assert_eq!([its(0), its(1)], [Some(77); 2]);
            let last = PROBES as usize;
            let long: Vec<u32> = (0..last + 2).flat_map(|k| { let (c, tile) = cells[if k == 0 { 0 } else if k < last { 3 } else { k - last + 1 }]; [index(c), tile] }).collect();
            let was = list_now.replace((buffer(&long), buffer(&[(last as u32 + 2) * 8, 1, 1, 0])));
            let groups = (last as u32 + 2) * 8;
            for (asked, left) in [(0, true), (last as u32 + 1, false)] {
                listed.set(asked);
                run(&own, None, &[(&t.settle, groups)]);
                assert_eq!([its(0), its(1)], [Some(77), if left { Some(77) } else { Some(0) }], "{asked} asked about");
                assert!(its(2).is_some_and(|f| f != 0) || walls, "past the list's end nothing is looked at");
            }
            listed.set(0);
            list_now.replace(was);
        }
        // Without light of ours nothing is changed.
        assert_eq!(look(&own(())), hits[..64 * 12]);

        // At each face of the grid, nearer to it than half a cell: some of the cells about the start lie outside the table, and nothing
        // is read there (a root view has no end: such a read lost the card). What a ray takes is light there is, or it goes on.
        for axis in 0..3 {
            for high in [false, true] {
                let (mid, half) = ([3.0f32, 4.5, 1.5][axis], [6.0f32, 6.0, 2.0][axis]);
                let mut start = [3.75f32, 3.75, 1.0];
                start[axis] = if high { mid + half - 0.05 } else { mid - half + 0.05 };
                let mut far_off = hits.clone();
                for (i, d) in ways.iter().enumerate() {
                    let mut way = [0.0; 3];
                    (way[axis], way[(axis + 1) % 3], way[(axis + 2) % 3]) = (if high { -d[1] } else { d[1] }, d[0], d[2]);
                    let r = [start[0], start[1], start[2], way[0], way[1], way[2], 20.0].map(f32::to_bits);
                    far_off[i * 12..][..7].copy_from_slice(&r);
                }
                let h = buffer(&far_off);
                run(&ours, Some(&h), &[(&t.end, 1)]);
                let now = words(&h, 64 * 12);
                for i in 0..64 {
                    let (was, now) = (&far_off[i * 12..][..12], &now[i * 12..][..12]);
                    let l = [now[0], now[1], now[2]].map(f32::from_bits);
                    assert!(now == was || now[9] == 4 && l.iter().all(|v| (0.249..=1001.0).contains(v)), "axis {axis}, high {high}, ray {i}: {now:?}");
                }
            }
        }

        // More probes than there is room for: as many as there is, and nothing is written behind our buffer's end.
        const BEHIND: u32 = 0xABAB_ABAB;
        let mut full = vec![0u32; BYTES as usize / 4];
        full.resize(full.len() + 4096, BEHIND);
        let full = buffer(&full);
        let more = buffer(&[(PROBES as u32 + 8) * 8, 1, 1, 0]);
        // SAFETY: an open list; live buffers.
        unsafe { card.list.CopyBufferRegion(&args, 0, &more, 0, 16) };
        card.run();
        let groups = (PROBES as u32 + 8) * 4;
        run(&full, None, &[(&t.clear, 2), (&t.walk, groups), (&t.settle, groups)]);
        assert_eq!(words(&full, 1)[0], PROBES as u32);
        assert!(card.read(&full, BYTES, 4096 * 4).iter().all(|&b| b == 0xAB), "written behind the end");
    }
}

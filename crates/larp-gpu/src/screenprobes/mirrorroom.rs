//! The room in a mirror without ray tracing (`LARP_MIRROR_ROOM=1`, `mirrorlight.hlsl`). A mirror's picture is the title's own second
//! draw of the room, and all it is lit with but for lamps is the title's world probes with the room's number. The title takes a probe's
//! number from what its rays meet: without ray tracing none has one, and a mirror in a room whose lamp is off is black. While a mirror
//! is in view and the camera is indoors, this gives the finest probes about the camera the numbers of the things about them, as rays
//! would, and the light our own light keeps by its place ([`super::kept`]) in place of their rays', which met nothing and have the
//! sky's. The title's programs do the rest as they are.
//!
//! In a frame, by the title's programs: at the mirror's shading its picture is looked at, and behind the activation of the screen
//! probes the camera's: which rooms' things stand where; behind the world probes' gather cells are asked for and this frame's probes
//! picked; before the probes get their rooms ours are named; behind the title's last two steps for its probes every probe with a number of
//! ours has all that a material reads of it written over (the title shades, copies and mixes probes by lists of its own, and what of
//! that is ours by then would not be known). No mirror for [`FRESH`] frames: nothing is recorded, and the
//! title's next round makes the probes its own.
use super::*;
use crate::draw::State;

/// `PS_MIRROR_PBR_MATERIAL_STANDARD`: shades a mirror's picture from its G-buffer.
const MIRROR: &str = "6ae44005bc936404";
/// `CS_Primary_GatherVBuffer_WithFar` and the same without the far things: the probes' rays.
const GATHER: [&str; 2] = ["3592426e3e9142d8", "aeb93e0888250bd3"];
/// `CS_Primary_InsideGeometryCheck`: each probe's room.
const ROOMS: &str = "fb351395fc26d2d8";
/// `CS_Primary_PrefilterAndIntegrateIrradianceSH`: the title's last step for the probes it shaded (twice a frame).
const LAST: &str = "5ed77e9e8f084dea";
/// `CS_Primary_SpatialFilter`: the step before it, which writes the light by way it is made from (twice a frame).
const FILTER: &str = "27eda70a9b51b1b7";

pub(super) const SOURCE: &str = include_str!("../mirrorlight.hlsl");
/// Frames the room stands without a mirror (the shader's), and between two looks at the mirror's picture.
const FRESH: u64 = 30;
const LOOK_EVERY: u64 = 8;
/// The probes a frame there is room for, the title's probes at most, cells of its grid's five levels and of the finest.
const PROBES: u32 = 128;
const TILES: u64 = 4096;
const CELLS: u64 = 5 * 32768;
const FINEST: u32 = 32768;
const OWN: u64 = 80 + PROBES as u64 * 16 + 2 * (4096 + 64) * 4 + 32 * 32 * 32 * 12 + TURNED as u64 * 8;
/// The groups the title gives a probe at its filter, and at its last step.
const FILTER_GROUPS: u32 = 8;
const LAST_GROUPS: u32 = 1;
/// The most probes of a list of the title's that are looked through (it was seen to shade 6 to 54), and the groups of `fill`: those, this
/// frame's rows, and the cells whose turn it is.
const SHADED: u32 = 256;
const FILLED: u32 = SHADED + PROBES + TURNED;
/// The cells whose turn it is in a frame.
const TURNED: u32 = FINEST / 64;
/// A cell has its turn once in so many frames (what it asks the title for stands for eight), and is searched for its room in one of so
/// many of its turns. One without a room is searched for in each of them for the first frames of a mirror ([`NEW`]).
const TURNS: u32 = 4;
const SEARCHED: u32 = 4;
const NEW: u64 = 60;
/// (Room for the grid's head, which is read where there is no grid.)
const SPARE: u64 = 64 * 64 * 64 * 4 + 256;
const PORTALS: usize = 64;
const PORTALS_REACH: f32 = 12.0;

const CONSTANTS: u32 = 8;
const ROOT_TABLE: u32 = 1;
const ROOT_READ: u32 = 2;
const READ: u32 = 7;
const ROOT_WRITTEN: u32 = ROOT_READ + READ;
/// Where in the table a picture's depth is.
const DEPTH_SLOT: u32 = 5;
/// The registers of the buffers written, ours first; the last is the occupancy grid.
const WRITTEN: [u32; 5] = [0, 1, 2, 3, 7];
const ALL: (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) = (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON);

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}
/// Whether it works in this frame: chosen for the run, and no rays of ours fill the same probes, which then have their rooms and light
/// from them. (Taking over, it finds the mirror not seen for a while, and looks at once.)
pub(crate) fn on() -> bool {
    static ASIDE: AtomicU64 = AtomicU64::new(0);
    // (Also over a pause of theirs that their world probes go on over.)
    chosen() && !aside(&ASIDE, crate::frame::current(), || crate::swrtworld::on() && world::goes_on())
}
/// Whether it leaves frame `now` to our rays, which go on as if it were not there: from the first step in which they are at work
/// (`theirs`) to the frame's end. (The title records the steps of its probes on several threads, and the rays can start or end
/// between two of them.) `last`: the last such frame, plus one. One in which they lacked something and wrote nothing is theirs too.
fn aside(last: &AtomicU64, now: u64, theirs: impl Fn() -> bool) -> bool {
    if last.load(Relaxed) > now {
        return true;
    }
    let is = theirs();
    if is {
        last.fetch_max(now + 1, Relaxed);
    }
    is
}
/// Asked for, and the title's rays are left out (with ray tracing its probes have their rooms and light themselves).
fn chosen() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = asked(std::env::var("LARP_MIRROR_ROOM").ok().as_deref()) && lights();
        if on {
            tracing::info!("mirrors: the room in them has the light kept by its place while one is in view (LARP_MIRROR_ROOM=1)");
        }
        on
    })
}

/// The frame a mirror was last shaded in, plus one (0: none yet).
static SEEN: AtomicU64 = AtomicU64::new(0);
/// The frame it came into view in.
static CAME: AtomicU64 = AtomicU64::new(0);
fn in_view(now: u64) -> bool {
    let seen = SEEN.load(Relaxed);
    seen != 0 && now.saturating_sub(seen - 1) <= FRESH
}

struct Passes {
    root: ID3D12RootSignature,
    vote: ID3D12PipelineState,
    settle: ID3D12PipelineState,
    ask: ID3D12PipelineState,
    pick: ID3D12PipelineState,
    number: ID3D12PipelineState,
    turned: ID3D12PipelineState,
    fill: ID3D12PipelineState,
    own: ID3D12Resource,
    spare: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Passes {}
// SAFETY: as above.
unsafe impl Sync for Passes {}

fn passes(device: &ID3D12Device) -> Option<&'static Passes> {
    static MADE: OnceLock<Option<Passes>> = OnceLock::new();
    MADE.get_or_init(|| Passes::new(device).map_err(|e| tracing::error!("mirrors: the passes for the room in them could not be made ({e}); it stays as the title has it")).ok()).as_ref()
}
/// Its programs with the others, before a mirror is met.
pub(super) fn warm(device: &ID3D12Device) {
    if chosen() {
        passes(device);
    }
}

impl Passes {
    fn new(device: &ID3D12Device) -> windows::core::Result<Passes> {
        use windows::core::s;
        let range = |kind, register, count, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: register,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 7, 2, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 4, 3, 2), range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 9, 1, DEPTH_SLOT), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 8, 2, DEPTH_SLOT + 1)];
        let mut params = vec![
            crate::host::root_param_constants(0, CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        params.extend((0..READ).map(|k| root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, k)));
        params.extend(WRITTEN.map(|k| root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, k)));
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() };
        // SAFETY: the description points at live parameters and ranges; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (device.CreateRootSignature(0, bytes)?, bytes.to_vec())
        };
        let codes = crate::ours::codes(SOURCE, &[s!("vote"), s!("settle"), s!("ask"), s!("pick"), s!("number"), s!("turned"), s!("fill")], s!("cs_5_1"))?;
        let made = |k: usize| crate::pipeline::ours_compute(device, &root, &bytes, &codes[k]);
        Ok(Passes {
            vote: made(0)?,
            settle: made(1)?,
            ask: made(2)?,
            pick: made(3)?,
            number: made(4)?,
            turned: made(5)?,
            fill: made(6)?,
            own: stateless(device, OWN)?,
            spare: stateless(device, SPARE)?,
            root,
        })
    }

    /// Our root signature with every root view set: `read` and `written` by register, a spare buffer elsewhere.
    fn bind(&self, l: &ID3D12GraphicsCommandList, constants: [u32; CONSTANTS as usize], table: Option<(&ID3D12DescriptorHeap, u64)>, read: &[(u32, u64)], written: &[(u32, u64)]) {
        // SAFETY: an open list; live buffers, which the caller's list keeps.
        unsafe {
            if let Some((heap, _)) = table {
                l.SetDescriptorHeaps(&[Some(heap.clone())]);
            }
            l.SetComputeRootSignature(&self.root);
            l.SetComputeRoot32BitConstants(0, CONSTANTS, constants.as_ptr().cast(), 0);
            if let Some((_, at)) = table {
                l.SetComputeRootDescriptorTable(ROOT_TABLE, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: at });
            }
            let spare = self.spare.GetGPUVirtualAddress();
            let of = |views: &[(u32, u64)], k: u32| views.iter().find(|v| v.0 == k).map_or(spare, |v| v.1);
            for k in 0..READ {
                l.SetComputeRootShaderResourceView(ROOT_READ + k, of(read, k));
            }
            l.SetComputeRootUnorderedAccessView(ROOT_WRITTEN, self.own.GetGPUVirtualAddress());
            for (at, k) in (ROOT_WRITTEN..).zip(WRITTEN).skip(1) {
                l.SetComputeRootUnorderedAccessView(at, of(written, k));
            }
        }
    }
}

fn wait(list7: &ID3D12GraphicsCommandList7) {
    let g = D3D12_GLOBAL_BARRIER { SyncBefore: ALL.0, SyncAfter: ALL.0, AccessBefore: ALL.1, AccessAfter: ALL.1 };
    let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_GLOBAL, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &g } };
    // SAFETY: an open list; a group pointing at a live barrier.
    unsafe { list7.Barrier(&[group]) };
}

fn missing(what: &str) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 8 {
        tracing::warn!("mirrors: the room in them stays as the title has it for now: no {what}");
    }
}
fn slot(cpu: usize, step: u32, k: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * step) as usize }
}
fn bytes_view(format: DXGI_FORMAT, first: u64, count: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: D3D12_BUFFER_UAV { FirstElement: first, NumElements: count, ..Default::default() } },
    }
}

/// Whether a graphics program of `hash` shades a mirror's picture: asked once for each pipeline, when it is made.
pub(crate) fn shades(hash: &str) -> bool {
    hash == MIRROR
}

/// Where a picture's inputs are bound (slot, entry): which thing a pixel shows, the depth with its stencil, the things' records, the
/// objects' they are of; its view (the terms of its depth at byte 8), and what holds the place it is drawn from and its ways.
struct Bound {
    ids: Place,
    depth: Place,
    things: Place,
    objects: Place,
    view: Place,
    from: Place,
    ways: Place,
}
/// As what a program of the title's names a place of its tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Read,
    Written,
    Constants,
}
/// A place of the title's tables: slot, entry, as what its program names it, and the bytes read there at least (0 for a texture).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place(u8, u32, Kind, u64);
/// The title memory bound at a place, if what is bound is of the place's kind and long enough.
fn range(views: &Views, Place(slot, entry, kind, bytes): Place) -> Option<(u64, u64)> {
    let v = view(views, slot, entry)?;
    let written = matches!(v, View::Unordered(..) | View::Placed(true, ..));
    let is = match (kind, v) {
        (Kind::Constants, &View::Constant(address, len)) => Some((address, u64::from(len))),
        (Kind::Read, v) if !written => crate::descriptor::host::buffer_range(v),
        (Kind::Written, v) if written => crate::descriptor::host::buffer_range(v),
        _ => None,
    };
    is.filter(|r| r.1 >= bytes)
}
/// The card's copy of it. A constants block is brought up to date for `list`; the program's own bind does that for the rest.
fn copy(list: &HostList, views: &Views, at: Place) -> Option<Words> {
    let (address, len) = range(views, at)?;
    if at.2 != Kind::Constants {
        return words(views, at.0, at.1, at.2 == Kind::Written);
    }
    let shadow: Arc<crate::shadow::Shadow> = (*crate::shadow::found(address, len)?).clone();
    shadow.refresh(list, address, len, crate::askwhy::Ask::sized(crate::askwhy::Who::TableCbv, len));
    Some(Words { shadow, address, len })
}
/// The title's list of probes: two words each. One laid out otherwise is not taken.
fn items(list: &HostList, views: &Views) -> Option<Words> {
    let pairs = view(views, LIST.0, LIST.1).and_then(crate::descriptor::host::view_stride) == Some(8);
    if pairs { copy(list, views, LIST) } else { None }
}
/// The view of a picture, the place it is drawn from and its ways, by `at`; or which of them is not there.
fn stands(list: &HostList, views: &Views, at: &Bound) -> Result<[Words; 3], &'static str> {
    let of = |place, what| copy(list, views, place).ok_or(what);
    Ok([of(at.view, "view")?, of(at.from, "place it is drawn from")?, of(at.ways, "ways")?])
}
use Kind::{Constants, Read, Written};
const MIRRORS: Bound = Bound {
    ids: Place(0, 125, Read, 0),
    depth: Place(0, 54, Read, 0),
    things: Place(0, 42, Read, 48),
    objects: Place(0, 7, Read, 32),
    view: Place(1, 1, Read, 52),
    from: Place(1, 3, Constants, 0xcc),
    ways: Place(0, 24, Read, 0x2d4),
};
/// (Of `CS_ScreenProbes_ActivateProbes`, which names all four and runs in every frame, with the simple light too. The program for the
/// probes' rays that meet nothing names three of them, but does not run there.)
const CAMERAS: Bound = Bound {
    ids: Place(0, 95, Read, 0),
    depth: Place(DEPTH_AT.0, DEPTH_AT.1, Read, 0),
    things: Place(0, 49, Read, 48),
    objects: Place(0, 8, Read, 32),
    view: Place(1, 1, Read, 52),
    from: Place(0, 28, Read, 956),
    ways: Place(1, 1, Read, 52),
};
/// Of the probes' rays, their rooms and their shading: the list, the frame's constants, the two buffers of marks; the counts and the
/// nearest rooms; the exposure.
const LIST: Place = Place(1, 0, Read, SHADED as u64 * 8);
const FRAME: Place = Place(0, 20, Read, 0x734);
const MARKS: [Place; 2] = [Place(0, 91, Written, CELLS), Place(1, 8, Written, CELLS)];
const COUNTS: Place = Place(1, 3, Read, TILES * 4);
const NEAREST: Place = Place(1, 5, Read, TILES * 4);
const EXPOSURE: Place = Place(0, 17, Read, 16);
/// The title's table of this frame at its rooms' program: a word a cell, the probe's tile in it.
const TABLE_NOW: Place = Place(1, 6, Written, CELLS * 4);
/// Of the title's last step: what a probe gives a surface.
const EVEN: Place = Place(1, 1, Written, TILES * 56);
/// A probe's light by way in tiles of 16 and a border at the filter, of 8 and of 4 at the last step, with the slot of ours it goes into (each
/// bound as numbers and as packed words, one picture).
type ByWay = ([Place; 2], u32, u32);
const AT_FILTER: [ByWay; 1] = [([Place(1, 4, Written, 0), Place(1, 5, Written, 0)], 18, 4)];
const AT_LAST: [ByWay; 2] = [
    ([Place(1, 3, Written, 0), Place(1, 4, Written, 0)], 10, DEPTH_SLOT + 1),
    ([Place(1, 2, Written, 0), Place(1, 5, Written, 0)], 6, DEPTH_SLOT + 2),
];

/// Whether a picture is due to be looked at, [`LOOK_EVERY`] frames after the last time; `anew`: at once.
fn due(looked: &AtomicU64, now: u64, anew: bool) -> bool {
    let last = looked.load(Relaxed);
    anew || last == 0 || now.saturating_sub(last - 1) >= LOOK_EVERY
}
static LOOKED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The title is about to shade a mirror's picture: what it shows.
pub(crate) fn mirror(list: &HostList, state: &mut State, views: &Views) {
    let now = crate::frame::current();
    let before = SEEN.swap(now + 1, Relaxed);
    let anew = before == 0 || now.saturating_sub(before - 1) > FRESH;
    if anew {
        CAME.store(now, Relaxed);
    }
    if due(&LOOKED[0], now, anew) && look(list, state, views, &MIRRORS, 0, now) {
        LOOKED[0].store(now + 1, Relaxed);
    }
}

/// Looks at the picture `views` have bound: rooms' numbers, and whether it is of indoors. Whether it could.
fn look(list: &HostList, state: &mut State, views: &Views, at: &Bound, side: u32, now: u64) -> bool {
    let whose = ["mirror", "camera"][side as usize];
    let Some(host) = crate::host::host() else { return false };
    let device = &host.device;
    let (Some(pass), Some(t)) = (pass(device), passes(device)) else { return false };
    let not = |what: &str| {
        missing(&format!("{what} for the picture of the {whose}"));
        false
    };
    let records = |at: Place| Some((copy(list, views, at)?, crate::descriptor::host::view_stride(view(views, at.0, at.1)?)?));
    let (Some((things, thing)), Some((objects, object))) = (records(at.things), records(at.objects)) else { return not("records of things") };
    let of = |at: Place| view(views, at.0, at.1).and_then(texture_of);
    let (Some((ids_of, ids)), Some((depth_of, depth))) = (of(at.ids), of(at.depth)) else { return not("things or stencil") };
    // SAFETY: live resources.
    let (d, z) = unsafe { (ids.texture.GetDesc(), depth.texture.GetDesc()) };
    let (plane, stencil) = depth_views(z.Format).map_or((None, None), |v| (Some(v.0), v.1));
    let plain = |d: &D3D12_RESOURCE_DESC| d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D && d.SampleDesc.Count == 1;
    let good = matches!(d.Format, DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM) && plain(&d) && plain(&z);
    let Some(stencil) = stencil.filter(|_| good && thing >= 16 && object >= 12 && thing % 4 == 0 && object % 4 == 0) else {
        return not(&format!("input of a kind known here (formats {} and {}, samples {} and {}, records of {thing} and {object} bytes)", d.Format.0, z.Format.0, d.SampleDesc.Count, z.SampleDesc.Count));
    };
    // Where its things stand; without it only their numbers are counted.
    let stands = match stands(list, views, at) {
        Ok(found) => plane.map(|p| (p, found)),
        Err(what) => {
            missing(&format!("{what} of the picture of the {whose}: the things in it have no place"));
            None
        }
    };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return false };
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_or(1 << side, Relaxed) & 1 << side == 0 {
        // (The sizes the title's own table gives: 48 and 32 in every program read.)
        tracing::info!(things = thing, objects = object, "mirrors: the bytes of a record, for the picture of the {whose}");
    }
    const SHADER_READ: u32 = 0x40;
    crate::list::uses(list, ids_of, SHADER_READ);
    crate::list::uses(list, depth_of, SHADER_READ);
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    let constants = [now as u32, 0, thing, object, (things.len / u64::from(thing)) as u32, (objects.len / u64::from(object)) as u32, u32::from(stands.is_some()), side];
    let mut read = vec![(3, things.gpu()), (4, objects.gpu())];
    if let Some((_, [view, from, ways])) = &stands {
        read.extend([(0, view.gpu()), (1, from.gpu()), (2, ways.gpu())]);
    }
    crate::cardzones::own(list, "layer: mirrors, what they show");
    // SAFETY: slots of our heap; live resources, which the list keeps; an open list.
    unsafe {
        device.CreateShaderResourceView(&ids.texture, Some(&srv(DXGI_FORMAT_R8G8B8A8_UNORM, 0)), slot(cpu, pass.step, 0));
        device.CreateShaderResourceView(&depth.texture, Some(&srv(stencil, 1)), slot(cpu, pass.step, 1));
        if let Some((plane, _)) = &stands {
            device.CreateShaderResourceView(&depth.texture, Some(&srv(*plane, 0)), slot(cpu, pass.step, DEPTH_SLOT));
        }
        wait(&list7);
        t.bind(l, constants, Some((&pass.heap_of(table), table)), &read, &[]);
        l.SetPipelineState(&t.vote);
        l.Dispatch(8, 8, 1);
        wait(&list7);
        l.SetPipelineState(&t.settle);
        l.Dispatch(1, 1, 1);
        wait(&list7);
    }
    list.keep(&t.own);
    list.keep(&t.spare);
    list.keep(&ids.texture);
    list.keep(&depth.texture);
    list.hold_copy(&things.shadow);
    list.hold_copy(&objects.shadow);
    if let Some((_, found)) = &stands {
        for w in found {
            list.hold_copy(&w.shadow);
        }
    }
    state.after_foreign(list);
    true
}

/// What the log says of a mirror, by our buffer's head as the card left it in frame `at` and at the look before (`None`: no mirror in view).
fn case(head: Option<(&[u32; 20], &[u32; 20], u32)>) -> &'static str {
    let Some((h, before, at)) = head else { return "no mirror in view" };
    let mirror = h[0];
    if !looked(h, 0, at) {
        "a mirror in view, no room: its picture was not looked at"
    } else if !looked(h, 1, at) {
        "a mirror in view, no room: the camera's own picture was not looked at"
    } else if h[7] & 1 == 0 {
        "a mirror in view, no room: the camera is not indoors"
    } else if mirror == 0 {
        "a mirror in view, no room: too few things in its picture are in one"
    } else if h[10] == before[10] {
        "a mirror in view and its rooms found, but none of the title's probes picked"
    } else if h[11] == before[11] {
        "a mirror in view and its rooms found, but no light written"
    } else if h[14] == before[14] {
        "a mirror in view, its rooms found and light written, but none of the things it shows has its place"
    } else {
        "a mirror in view, its rooms found and light written"
    }
}
/// The mean light of the probes written since the head before (cd/m2, by the logarithm): what the title had given them, and ours.
fn levels(h: &[u32; 20], before: &[u32; 20]) -> Option<[f32; 2]> {
    let n = h[11].wrapping_sub(before[11]);
    (n != 0).then(|| [12, 13].map(|k| 2f32.powf(h[k].wrapping_sub(before[k]) as f32 / n as f32 / 16.0 - 20.0)))
}
/// Whether the picture of `side` (0 the mirror's, 1 the camera's) was looked at in the frames before `at`.
fn looked(h: &[u32; 20], side: usize, at: u32) -> bool {
    let when = h[side * 4 + 1];
    when != 0 && at.wrapping_sub(when) as i32 <= FRESH as i32
}
/// One picture in words.
fn picture(h: &[u32; 20], side: usize, at: u32) -> String {
    let [room, _, places, inside] = [0, 1, 2, 3].map(|k| h[side * 4 + k]);
    if !looked(h, side, at) {
        return "not looked at".to_owned();
    }
    format!("looked at, room {room:#x}, {} places in the commonest room and {} indoors of {} counted", places >> 16, inside >> 1, places & 0xffff)
}
/// The head read back a few times a minute, and the case last said.
struct Log {
    back: [Option<ID3D12Resource>; 2],
    /// The frame each was copied in, plus one.
    copied: [u64; 2],
    last: [u32; 20],
    /// The case last said, with the rooms.
    said: (&'static str, u32, u32),
}
static LOG: Mutex<Log> = Mutex::new(Log { back: [None, None], copied: [0; 2], last: [0; 20], said: ("", 0, 0) });
/// Frames between two looks for the log; by the next one the card has long done the last but one.
const LOG_EVERY: u64 = 120;
fn say(log: &mut Log, now: &'static str, h: &[u32; 20], at: u32, light: Option<[f32; 2]>) {
    let is = (now, h[0], h[4]);
    if log.said != is {
        log.said = is;
        tracing::info!(mirror = picture(h, 0, at), camera = picture(h, 1, at), places = format!("things' places found: {} by the mirror, {} by the camera", h[14], h[15]), picked = h[10], lit = h[11], lost = h[16], light = light.map(|[had, has]| format!("{has:.4} cd/m2 in place of the title's {had:.4}")), "mirrors: {now}");
    }
}
/// Behind this frame's picks: the head for the log.
fn told(list: &HostList, device: &ID3D12Device, own: &ID3D12Resource, list7: &ID3D12GraphicsCommandList7, now: u64) {
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let newest = log.copied[0].max(log.copied[1]);
    if newest != 0 && now.saturating_sub(newest - 1) < LOG_EVERY {
        return;
    }
    let k = usize::from(log.copied[0] > log.copied[1]);
    if log.back[k].is_none() {
        log.back[k] = worldcache::readback(device);
    }
    let Some(back) = log.back[k].clone() else { return };
    if log.copied[k] != 0 {
        let mut p = std::ptr::null_mut();
        // SAFETY: a readback buffer of 256 bytes; its copy was recorded at least two rounds ago.
        let head = unsafe {
            back.Map(0, None, Some(&mut p)).is_ok().then(|| {
                let h = p.cast::<[u32; 20]>().read_unaligned();
                back.Unmap(0, None);
                h
            })
        };
        if let Some(h) = head {
            let at = (log.copied[k] - 1) as u32;
            let said = case(Some((&h, &log.last, at)));
            let light = levels(&h, &log.last);
            log.last = h;
            say(&mut log, said, &h, at, light);
        }
    }
    log.copied[k] = now + 1;
    wait(list7);
    // SAFETY: an open list; live buffers with room, which the list keeps.
    unsafe { list.list().CopyBufferRegion(&back, 0, own, 0, 80) };
    wait(list7);
    list.keep(&back);
}
/// No mirror is in view (asked once a frame): the log says so once, and what was copied for it is of another time.
fn none_in_view() {
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    log.copied = [0; 2];
    let said = case(None);
    say(&mut log, said, &[0; 20], 0, None);
}

/// Whether a compute program of `hash` is one of those behind which something of ours goes while a mirror is in view.
pub(crate) fn after(hash: &str) -> bool {
    if hash != LAST && hash != FILTER && !GATHER.contains(&hash) {
        return false;
    }
    let there = in_view(crate::frame::current());
    if !there && GATHER.contains(&hash) {
        none_in_view();
    }
    there
}
/// Whether a compute program of `hash` has the camera's picture bound, while a mirror is in view and it is due.
pub(crate) fn pictures(hash: &str) -> bool {
    let now = crate::frame::current();
    hash == ACTIVATE && in_view(now) && due(&LOOKED[1], now, false)
}
/// That program was just dispatched: what the camera sees.
pub(crate) fn camera(list: &HostList, state: &mut State, views: &Views) {
    let now = crate::frame::current();
    if look(list, state, views, &CAMERAS, 1, now) {
        LOOKED[1].store(now + 1, Relaxed);
    }
}
pub(super) fn touches(hash: &str) -> bool {
    [ACTIVATE, ROOMS, LAST, FILTER].contains(&hash) || GATHER.contains(&hash)
}
/// Whether something of ours goes before it.
pub(crate) fn before(hash: &str) -> bool {
    hash == ROOMS && in_view(crate::frame::current())
}

/// The title has just dispatched `hash` with `args` (its arguments and where they lie).
pub(crate) fn dispatched(list: &HostList, state: &mut State, hash: &str, views: &Views, args: (&ID3D12Resource, u64)) {
    if hash == LAST || hash == FILTER { lit(list, state, views, args, hash == FILTER) } else { gathered(list, state, views, args) }
}

/// Which cells ask in frame `now`: in how many of its turns a cell is searched for once and which of these this is, and in how many
/// frames each has a turn and which these are.
fn turn(now: u32) -> [[u32; 2]; 2] {
    [[SEARCHED, now / TURNS % SEARCHED], [TURNS, now % TURNS]]
}

fn gathered(list: &HostList, state: &mut State, views: &Views, args: (&ID3D12Resource, u64)) {
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let (Some(pass), Some(t)) = (pass(device), passes(device)) else { return };
    let of = |at| copy(list, views, at);
    let (Some(items), Some(grid)) = (items(list, views), of(FRAME)) else { return missing("list of the probes or constants of the frame") };
    let (Some(marks), Some(too)) = (of(MARKS[0]), of(MARKS[1])) else { return missing("marks of the cells") };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let camera = camera_of(&grid);
    let portals = crate::portals::records_near_camera(camera, PORTALS_REACH, PORTALS);
    let bytes = portals.len() * crate::portals::RECORD_BYTES;
    let openings = if bytes > 0 {
        let Some((buffer, offset, _, data)) = list.scratch_view(bytes as u64) else { return missing("memory for the openings") };
        // SAFETY: `bytes` of mapped upload memory the list holds until its reset; a live buffer.
        unsafe {
            std::ptr::copy_nonoverlapping(portals.as_ptr().cast::<u8>(), data, bytes);
            Some(buffer.GetGPUVirtualAddress() + offset)
        }
    } else {
        None
    };
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    let now = crate::frame::current() as u32;
    let [turns, turn] = turn(now);
    let new = crate::frame::current().saturating_sub(CAME.load(Relaxed)) < NEW;
    let constants = [now, portals.len() as u32, turns[0], turns[1], turn[0], turn[1], u32::from(new), 0];
    crate::cardzones::own(list, "layer: mirrors, the probes about them");
    // SAFETY: slots of our heap; live resources, which the list keeps; an open list.
    unsafe {
        for (k, m) in [&marks, &too].into_iter().enumerate() {
            let desc = bytes_view(DXGI_FORMAT_R8_UINT, m.shadow.offset(m.address), CELLS as u32);
            device.CreateUnorderedAccessView(&m.shadow.buffer, None::<&ID3D12Resource>, Some(&desc), slot(cpu, pass.step, 2 + k as u32));
        }
        wait(&list7);
        let mut read = vec![(0, items.gpu()), (1, grid.gpu()), (2, args.0.GetGPUVirtualAddress() + args.1)];
        read.extend(openings.map(|at| (5, at)));
        // (Without the grid: the spare's zeros, which say that it holds nothing.)
        let seen = sky::grid(device, pass);
        t.bind(l, constants, Some((&pass.heap_of(table), table)), &read, &seen.map(|g| (7, g.GetGPUVirtualAddress())).into_iter().collect::<Vec<_>>());
        if let Some(g) = seen {
            list.keep(g);
        }
        l.SetPipelineState(&t.ask);
        l.Dispatch(FINEST / 64 / TURNS, 1, 1);
        wait(&list7);
        l.SetPipelineState(&t.pick);
        l.Dispatch(PROBES / 64, 1, 1);
        wait(&list7);
    }
    told(list, device, &t.own, &list7, crate::frame::current());
    list.keep(&t.own);
    list.keep(&t.spare);
    list.keep(args.0);
    for w in [&marks, &too] {
        w.shadow.gpu_writes(list, w.address, w.len);
    }
    for w in [&items, &grid, &marks, &too] {
        list.hold_copy(&w.shadow);
    }
    state.after_foreign(list);
}
/// The camera's place in the world, from the frame's constants in title memory.
fn camera_of(grid: &Words) -> Option<[f32; 3]> {
    let from = crate::pieces::readable(grid.address + 944, 12, crate::pieces::Reader::Constants);
    let mut b = [0u8; 12];
    crate::safecopy::copy_known(from as *const u8, b.as_mut_ptr(), 12).then_some(())?;
    let at = [0, 4, 8].map(|k| f32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]));
    at.iter().all(|v| v.is_finite()).then_some(at)
}

/// The title is about to give the probes their rooms.
pub(crate) fn rooms(list: &HostList, state: &mut State, views: &Views) {
    let Some(t) = crate::host::host().and_then(|h| passes(&h.device)) else { return };
    // (The program only reads them; they are what the title's materials write.)
    let (Some(counts), Some(nearest), Some(grid)) = (copy(list, views, COUNTS), copy(list, views, NEAREST), copy(list, views, FRAME)) else { return missing("rooms of the probes") };
    let Some(table) = copy(list, views, TABLE_NOW) else { return missing("table of the probes") };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    wait(&list7);
    t.bind(l, [crate::frame::current() as u32, 0, 0, 0, 0, 0, 0, 0], None, &[(0, table.gpu()), (1, grid.gpu())], &[(1, counts.gpu()), (2, nearest.gpu())]);
    // SAFETY: an open list; live pipelines, which are never dropped.
    unsafe {
        l.SetPipelineState(&t.number);
        l.Dispatch(PROBES / 64, 1, 1);
        l.SetPipelineState(&t.turned);
        l.Dispatch(TURNED / 64, 1, 1);
    }
    wait(&list7);
    list.keep(&t.own);
    list.keep(&t.spare);
    for w in [&counts, &nearest] {
        w.shadow.gpu_writes(list, w.address, w.len);
        list.hold_copy(&w.shadow);
    }
    list.hold_copy(&grid.shadow);
    list.hold_copy(&table.shadow);
    state.after_foreign(list);
}

/// Behind the title's filter (`filter`) or its last step: the light of the probes that have rooms, in what that step writes.
fn lit(list: &HostList, state: &mut State, views: &Views, args: (&ID3D12Resource, u64), filter: bool) {
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let (Some(pass), Some(t)) = (pass(device), passes(device)) else { return };
    let Some(grid) = copy(list, views, FRAME) else { return missing("constants of the frame") };
    // (Its own list: the probes it shaded are not those whose rays it sent in this frame.)
    let Some(items) = items(list, views) else { return missing("list of the probes shaded") };
    // (The filter has neither bound and needs neither.)
    let last = if filter { None } else { copy(list, views, EXPOSURE).zip(copy(list, views, EVEN)) };
    if !filter && last.is_none() {
        return missing("exposure of the frame, or light of the probes for surfaces");
    }
    // (Without one of these the rest is written, and shiny things have the title's light.)
    let pictures: &[ByWay] = if filter { &AT_FILTER } else { &AT_LAST };
    let by_way: Vec<_> = pictures.iter().map(|&(places, tile, into)| {
        let found = places.iter().filter_map(|p| view(views, p.0, p.1).and_then(texture_of)).find(|(_, t)| {
            // SAFETY: a live resource.
            let d = unsafe { t.texture.GetDesc() };
            let words = matches!(d.Format, DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_TYPELESS);
            words && d.Width >= u64::from(tile) * 128 && d.Height >= tile * 32 && d.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0
        });
        if found.is_none() {
            missing(&format!("picture of the probes' light by way of a kind known here, in tiles of {tile}"));
        }
        (found, into)
    }).collect();
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let l = &list.list();
    let (cpu, table) = pass.table_for(list, device);
    let constants = [crate::frame::current() as u32, 0, 0, 0, if filter { FILTER_GROUPS } else { LAST_GROUPS }, 0, u32::from(kept::on()), u32::from(filter)];
    // SAFETY: live buffers.
    let (asked, kept_light) = unsafe { (args.0.GetGPUVirtualAddress() + args.1, pass.sky_mean.GetGPUVirtualAddress()) };
    let mut read = vec![(0, items.gpu()), (1, grid.gpu()), (2, asked)];
    let mut written = vec![(3, kept_light)];
    if let Some((exposure, even)) = &last {
        read.push((6, exposure.gpu()));
        written.push((1, even.gpu()));
    }
    crate::cardzones::own(list, "layer: mirrors, the light of the probes");
    // SAFETY: a slot of our heap; live resources, which the list keeps; an open list.
    unsafe {
        for k in [4, DEPTH_SLOT + 1, DEPTH_SLOT + 2] {
            let picture = by_way.iter().find(|p| p.1 == k).and_then(|p| p.0.as_ref());
            device.CreateUnorderedAccessView(picture.map(|p| &p.1.texture), None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), slot(cpu, pass.step, k));
        }
        wait(&list7);
        t.bind(l, constants, Some((&pass.heap_of(table), table)), &read, &written);
        l.SetPipelineState(&t.fill);
        l.Dispatch(FILLED, 1, 1);
        wait(&list7);
    }
    list.keep(&t.own);
    list.keep(&t.spare);
    list.keep(&pass.sky_mean);
    for (_, picture) in by_way.iter().filter_map(|p| p.0.as_ref()) {
        list.keep(&picture.texture);
    }
    if let Some((exposure, even)) = &last {
        even.shadow.gpu_writes(list, even.address, even.len);
        list.hold_copy(&even.shadow);
        list.hold_copy(&exposure.shadow);
    }
    list.keep(args.0);
    list.hold_copy(&items.shadow);
    list.hold_copy(&grid.shadow);
    state.after_foreign(list);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenprobes::worldcache::tests::Card;

    #[test]
    fn it_is_off_unless_asked_for() {
        assert!(asked(Some("1")) && asked(Some(" 1 ")));
        for v in [None, Some(""), Some("0"), Some("on")] {
            assert!(!asked(v), "{v:?}");
        }
        assert!(!chosen() && !on() && !after(LAST) && !before(ROOMS) && !pictures(ACTIVATE), "and at rest with no mirror seen");
    }
    /// The set of switches on or off, full light or simple, and rays that cannot run: whose the probes are, frame by frame.
    #[test]
    fn it_works_wherever_our_rays_are_not_at_work() {
        // The rooms are lit by our rays in the frames of `full`; the answer for frame `now`.
        let works = |set: bool, can: bool, full: std::ops::Range<u64>, now: u64| {
            let last = if now < full.start || full.is_empty() { 0 } else { now.min(full.end - 1) + 1 };
            !aside(&AtomicU64::new(0), now, || crate::swrttitle::of_set(set, can).1 && title::used(last, now))
        };
        assert!(!works(true, true, 0..100, 50), "the set on, full light: our rays fill them");
        assert!(works(true, true, 0..0, 50), "the set on, simple light");
        assert!(works(false, true, 0..100, 50) && works(false, true, 0..0, 50), "the set off, either light");
        assert!(works(true, false, 0..100, 50) && works(true, false, 0..0, 50), "rays that cannot run");
        // Full light, then simple, then full again.
        assert!(!works(true, true, 0..100, 99) && works(true, true, 0..100, 110) && works(true, true, 200..300, 199) && !works(true, true, 200..300, 200));
    }
    /// It gives way at once and for all of the frame, and is back only in a frame without them.
    #[test]
    fn it_gives_way_for_the_whole_frame() {
        let last = AtomicU64::new(0);
        let steps = |now: u64, theirs: [bool; 4]| theirs.map(|t| aside(&last, now, || t));
        assert_eq!(steps(1, [false; 4]), [false; 4]);
        assert_eq!(steps(2, [false, true, false, false]), [false, true, true, true], "they start in the middle of it");
        assert_eq!(steps(3, [true, false, false, true]), [true; 4], "they end in the middle of it");
        assert_eq!(steps(4, [false; 4]), [false; 4]);
    }
    /// Just behind a load our rays may lack something and write nothing. They try again in the next frame, as without a mirror, and
    /// it stays out of their way in both.
    #[test]
    fn our_rays_try_again_in_the_next_frame() {
        let (last, first) = (AtomicU64::new(0), 1000);
        // What `draw.rs` asks before it lets them walk: nothing of what became of them before, and nothing of a mirror.
        let walk = |now: u64| crate::swrttitle::of_set(true, true).1 && title::used(first + 1, now);
        for now in [first, first + 1] {
            assert!(walk(now) && aside(&last, now, || walk(now)), "frame {now}");
        }
        for file in [include_str!("../swrtworld.rs"), include_str!("world.rs"), include_str!("title.rs")] {
            assert!(!file.contains("mirrorroom"));
        }
        let draw = include_str!("../draw/around.rs");
        let at = draw.find("screenprobes::world::gathered(").expect("their walk");
        let asked = draw[..at].rfind("if crate::swrttitle::on() && ").expect("asked for");
        assert!(include_str!("mirrorroom.rs").contains(concat!("|| crate::swrtworld::on() && ", "world::goes_on())")), "one question for both");
        assert_eq!(draw[asked..at].lines().next(), Some("if crate::swrttitle::on() && crate::screenprobes::world::goes_on() && crate::swrtworld::on() && p.stages.first().is_some_and(|s| crate::swrtworld::GATHER.contains(&s.shader.hash.as_str())) {"));
    }
    /// Each call that starts one of its passes asks first whether the frame's probes are our rays'; and not by a switch of theirs.
    #[test]
    fn no_pass_of_it_starts_beside_our_rays() {
        let draw = concat!(include_str!("../draw.rs"), include_str!("../draw/around.rs"), include_str!("../draw/native.rs"));
        let calls: Vec<_> = ["mirror(", "camera(", "rooms(", "dispatched("].iter().flat_map(|c| draw.match_indices(&format!("mirrorroom::{c}")).map(|m| m.0).collect::<Vec<_>>()).collect();
        assert_eq!(calls.len(), 5);
        for at in calls {
            let asked = draw[..at].rfind("mirrorroom::on()").expect("asked for");
            assert!(draw[asked..at].lines().count() <= 7, "{}", &draw[at..at + 40]);
        }
        assert!(!include_str!("mirrorroom.rs").contains(concat!("env::var(\"LARP_", "SWRT")));
    }
    /// The places it reads in what our light keeps are those of the shader that writes them.
    #[test]
    fn the_light_kept_lies_where_it_reads() {
        let kept = include_str!("../screenprobes_kept.hlsli");
        assert!(include_str!("../screenprobes_lamps.hlsli").contains("LAMP_AT = 256 + 64 * 64 * 16;"));
        for line in [
            "KEPT_AT = LAMP_AT + 96;",
            "KEPT_SLOTS = occ_cells * occ_cells * occ_cells * 6;",
            "KEPT_PROBES_AT = KEPT_AT + KEPT_SLOTS * 8;",
            "KEPT_PROBES = 4096;",
            "AIR_AT = KEPT_PROBES_AT + KEPT_PROBES * 8;",
            "AIR_CELLS = int3(32, 32, 16);",
            "KEPT_STATE = 2048;",
            "KEPT_HELD = KEPT_STATE;",
            "KEPT_CLOCK = KEPT_STATE + 52;",
            "KEPT_LIFE = 450;",
        ] {
            assert!(kept.contains(line), "{line}");
        }
        assert_eq!(SKY_BYTES, 65888 + kept::BYTES + street::BYTES + traced::BYTES);
        // Our own buffer ends where the shader's last part does.
        for line in ["ROWS_AT = 80, MOST = 128;", "VOTES = (NUMBERS + 64) * 4, VOTES_AT = ROWS_AT + MOST * 16,", "SEEN_AT = VOTES_AT + 2 * VOTES, ROOM_AT = SEEN_AT + 32 * 32 * 32 * 4, TURNED_AT = ROOM_AT + 32 * 32 * 32 * 8;", "SHADED = 256, TURNS = 64;"] {
            assert!(SOURCE.contains(line), "{line}");
        }
        assert_eq!(OWN, 80 + 128 * 16 + 2 * (4096 + 64) * 4 + 32 * 32 * 32 * (4 + 8) + 32768 / 64 * 8);
        assert_eq!((OWN, TURNED), (432_720, 512));
        assert!(SOURCE.contains("AIR_AT = 65888 + 64 * 64 * 64 * 6 * 8 + 4096 * 8;"));
    }

    /// Every place it takes from the title's tables, as the title's own programs name them (kind, bytes of an element).
    #[test]
    fn the_titles_programs_name_its_places_as_it_takes_them() {
        let named = |b: &Bound| [b.ids, b.depth, b.things, b.objects, b.view, b.from, b.ways].map(|p| (p.0, p.1, p.2));
        let of = |places: &[Place]| places.iter().map(|p| (p.0, p.1, p.2)).collect::<Vec<_>>();
        // PS_MIRROR_PBR_MATERIAL_STANDARD, then CS_ScreenProbes_ActivateProbes.
        assert_eq!(named(&MIRRORS), [(0, 125, Read), (0, 54, Read), (0, 42, Read), (0, 7, Read), (1, 1, Read), (1, 3, Constants), (0, 24, Read)]);
        assert_eq!(named(&CAMERAS), [(0, 95, Read), (0, 58, Read), (0, 49, Read), (0, 8, Read), (1, 1, Read), (0, 28, Read), (1, 1, Read)]);
        // CS_Primary_GatherVBuffer (both), CS_Primary_InsideGeometryCheck.
        assert_eq!(of(&[LIST, FRAME, MARKS[0], MARKS[1]]), [(1, 0, Read), (0, 20, Read), (0, 91, Written), (1, 8, Written)]);
        assert_eq!(of(&[COUNTS, NEAREST, FRAME, TABLE_NOW]), [(1, 3, Read), (1, 5, Read), (0, 20, Read), (1, 6, Written)]);
        // CS_Primary_SpatialFilter has the list and the constants as CS_Primary_PrefilterAndIntegrateIrradianceSH.
        assert_eq!(of(&[LIST, FRAME, EXPOSURE, EVEN]), [(1, 0, Read), (0, 20, Read), (0, 17, Read), (1, 1, Written)]);
        assert_eq!(AT_FILTER.map(|p| of(&p.0)), [[(1, 4, Written), (1, 5, Written)]]);
        assert_eq!(AT_LAST.map(|p| of(&p.0)), [[(1, 3, Written), (1, 4, Written)], [(1, 2, Written), (1, 5, Written)]]);
    }
    #[test]
    fn every_cell_has_its_turns() {
        // What is asked for lasts longer than the wait for the next turn.
        assert!(TURNS * 2 <= 8 && SOURCE.contains("static const uint MARK = 8;"));
        let (mut asked, mut searched) = (vec![0u32; 256], vec![0u32; 256]);
        for now in 1000..1000 + TURNS * SEARCHED {
            let [[turns, which], [frames, first]] = turn(now);
            for id in 0..256 / frames {
                asked[(id * frames + first) as usize] += 1;
                searched[(id * frames + first) as usize] += u32::from(id % turns == which);
            }
        }
        assert!(asked.iter().all(|&n| n == SEARCHED) && searched.iter().all(|&n| n == 1));
        assert_eq!(FINEST / 64 % TURNS, 0);
    }
    /// A buffer view of `n` elements of `stride` bytes at `address`, with no resource of the title's.
    fn placed(written: bool, address: u64, n: u32, stride: u32) -> View {
        let (mut resource, mut desc) = ([0u32; 14], [0u32; 16]);
        resource[0] = 1;
        // (An unordered view has no swizzle, and its count and stride come two words sooner.)
        if written {
            (desc[1], desc[4], desc[5]) = (1, n, stride);
        } else {
            (desc[1], desc[2], desc[6], desc[7]) = (1, 0x1688, n, stride);
        }
        (desc[10], desc[11]) = (address as u32, (address >> 32) as u32);
        View::Placed(written, resource, desc)
    }
    /// The mirror's table as its program lists it, on `base`: its view (288 bytes), the block of constants, the ways (2048).
    fn mirrors_table(base: u64) -> Vec<(&'static str, u8, u32, View)> {
        vec![("Ps", 1, 1, placed(false, base, 1, 288)), ("Ps", 1, 3, View::Constant(base + 4096, 256)), ("Ps", 0, 24, placed(false, base + 8192, 1, 2048))]
    }
    #[test]
    fn a_place_is_taken_only_as_its_kind() {
        let views = mirrors_table(1 << 20);
        let at = |p| range(&views, p);
        assert_eq!([MIRRORS.view, MIRRORS.from, MIRRORS.ways].map(at), [Some((1 << 20, 288)), Some(((1 << 20) + 4096, 256)), Some(((1 << 20) + 8192, 2048))]);
        // The same places as another kind, one too short, one not bound.
        assert_eq!([Place(1, 3, Read, 0xcc), Place(1, 1, Constants, 52), Place(1, 1, Written, 52), Place(1, 3, Constants, 300), Place(1, 2, Read, 0)].map(at), [None; 5]);
        let written = [("Cs", 1u8, 8u32, placed(true, 1 << 20, 4096, 4))];
        assert_eq!((range(&written, Place(1, 8, Written, 16384)), range(&written, Place(1, 8, Read, 4))), (Some((1 << 20, 16384)), None));
    }
    /// The same table through the layer's own copies, on a list: all three are found, with the title's bytes in them.
    #[test]
    #[ignore = "a host device; on the software one: LARP_WARP=1 cargo test --release -p larp-gpu --lib -- --ignored the_mirrors_own_table"]
    fn the_mirrors_own_table_gives_its_things_their_places() {
        let host = crate::host::host().expect("D3D12");
        let mut title = vec![0u64; 3 * 8192 / 8 + 8192];
        let base = (title.as_mut_ptr() as u64).next_multiple_of(65536);
        let first = ((base - title.as_ptr() as u64) / 8) as usize;
        for (at, v) in [(0usize, 11u64), (512, 22), (1024, 33)] {
            title[first + at] = v;
        }
        crate::shadow::register(0x5150, base, 3 * 4096);
        let list = host.new_list().expect("a list");
        let views = mirrors_table(base);
        let found = stands(&list, &views, &MIRRORS).map_err(str::to_owned).expect("all three");
        assert_eq!(found.each_ref().map(|w| (w.address - base, w.len)), [(0, 288), (4096, 256), (8192, 2048)]);
        // Without the constants, or with a buffer in their place, it says what is missing.
        for other in [None, Some(placed(false, base + 4096, 1, 256))] {
            let mut views = mirrors_table(base);
            views.remove(1);
            views.extend(other.map(|v| ("Ps", 1, 3, v)));
            assert_eq!(stands(&list, &views, &MIRRORS).err(), Some("place it is drawn from"));
        }
        list.close();
        list.release();
    }

    const EYE: [f32; 3] = [100.3, -200.2, 30.1];
    const ROOM: u32 = 0x101;
    const OTHER: u32 = 0x102;
    /// The word of the title's list for the finest cell whose middle is nearest to `p` from the camera, or a coarser level's.
    fn cell(level: u32, p: [f32; 3]) -> u32 {
        let c = p.map(|v| ((v + 16.0).floor()).clamp(0.0, 31.0) as u32);
        level << 29 | (c[2] + 32 * (c[1] + 32 * c[0]))
    }
    fn put(b: &mut [u8], at: usize, words: &[u32]) {
        for (k, w) in words.iter().enumerate() {
            b[at + k * 4..at + k * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
    }
    fn bytes_of(words: impl Iterator<Item = u32>) -> Vec<u8> {
        words.flat_map(u32::to_le_bytes).collect()
    }
    fn of(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
    }
    fn e5(c: [f32; 3]) -> u32 {
        let e = c.iter().fold(0f32, |a, v| a.max(*v)).max(1e-9).log2().floor() as i32 + 1;
        let s = 2f32.powi(9 - e);
        c.iter().enumerate().fold(((e + 15) as u32) << 27, |w, (k, v)| w | ((v * s).round() as u32).min(511) << (9 * k))
    }
    fn light(w: u32) -> [f32; 3] {
        [0, 9, 18].map(|s| (w >> s & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24))
    }

    /// The words of a picture of the probes' light in tiles of `tile`, left as it was written.
    fn texels(card: &Card, lit: &ID3D12Resource, tile: u32) -> Vec<u32> {
        let (w, h) = (tile * 128, tile * 32);
        let (pitch, bytes) = ((w * 4).next_multiple_of(256), u64::from((w * 4).next_multiple_of(256) * h));
        let whole = D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R32_UINT, Width: w, Height: h, Depth: 1, RowPitch: pitch } };
        let into = card.made(D3D12_HEAP_TYPE_DEFAULT, bytes, false, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; a texture and a buffer with room for it.
        unsafe {
            card.list.ResourceBarrier(&[crate::host::transition(lit, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(lit),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&into),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: whole },
            };
            card.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        card.run();
        card.read(&into, 0, bytes).chunks_exact(pitch as usize).flat_map(|row| row[..w as usize * 4].chunks_exact(4).map(|b| of(b, 0))).collect()
    }

    /// What the two pictures show, the mirror's first: the number of a third of their things (the rest are in none) and whether of
    /// indoors; how often they were looked at, how many frames ago; whether the title's turn is still the list's when it is used.
    struct Seen {
        numbers: [u32; 2],
        indoors: [bool; 2],
        looks: u32,
        /// The room an earlier mirror showed, a hundred frames before this one's first look.
        earlier: Option<u32>,
        frames: u32,
        /// The bytes of a thing's record and of an object's the pass is told; they are 48 and 32.
        sizes: [u32; 2],
        same_turn: bool,
        /// Both pictures' things have their places: the mirror's two metres off along -x, the camera's along +x.
        places: bool,
    }
    const NONE: u32 = 0;
    const HOME: Seen = Seen { numbers: [ROOM, ROOM], indoors: [true, true], looks: 1, earlier: None, frames: 3, sizes: [48, 32], same_turn: true, places: false };

    struct Told {
        head: Vec<u8>,
        counts: Vec<u8>,
        nearest: Vec<u8>,
        marks: Vec<u8>,
        /// By way, in tiles of 18, 10 and 6; and for surfaces.
        light: [Vec<u32>; 3],
        even: Vec<u8>,
    }
    const TILE: [usize; 3] = [18, 10, 6];
    impl Told {
        fn texel(&self, level: usize, tile: usize, x: usize, y: usize) -> u32 {
            let n = TILE[level];
            self.light[level][((tile >> 7) * n + y) * 128 * n + (tile & 127) * n + x]
        }
        /// Whether anything of a tile is ours.
        fn lit(&self, tile: usize) -> bool {
            let texels = (0..3).any(|k| [(0, 0), (3, 2), (TILE[k] - 1, TILE[k] - 1)].iter().any(|&(x, y)| self.texel(k, tile, x, y) != 0x7f));
            texels || self.even[tile * 56..][..56].iter().any(|b| *b != 0x3c)
        }
        /// What a surface of normal `n` gets from a probe as the title's mirror works it out from the 56 bytes, over pi and in cd/m2 (red,
        /// green, blue): `PS_MIRROR_PBR_MATERIAL_STANDARD` at 0x1070 to 0x1340 and 0x22e0.
        fn surface(&self, tile: usize, [x, y, z]: [f32; 3]) -> [f32; 3] {
            let half = |k: usize| {
                let w = u16::from_le_bytes([self.even[tile * 56 + k * 2], self.even[tile * 56 + k * 2 + 1]]);
                let (e, m) = (i32::from(w >> 10 & 31), f32::from(w & 1023));
                (if w >> 15 != 0 { -1.0 } else { 1.0 }) * if e == 0 { m * 2f32.powi(-24) } else { (1024.0 + m) * 2f32.powi(e - 25) }
            };
            let by = [0.8862275, 1.023328 * x, 1.023328 * y, 1.023328 * z, 0.8580852 * z * x, 0.4290426 * (x * x - y * y), 0.8580852 * z * y, 0.8580852 * x * y, 0.7431249 * z * z - 0.2477083];
            let red = [0, 3, 4, 8, 12, 15, 16, 20, 24];
            let green = [1, 7, 5, 9, 13, 19, 17, 21, 25];
            let blue = [2, 11, 6, 10, 14, 23, 18, 22, 26];
            [red, green, blue].map(|at| 8.0 * 0.3183099 * at.iter().zip(by).map(|(&k, b)| half(k) * b).sum::<f32>())
        }
    }
    /// The camera in a room, a wall at x = 2.3 with another room behind it, a window in the wall at y = -2.2 and the street behind that.
    /// `listed`: the title's probes whose rays go in one frame; `shaded`: those it shades in the next, in which it sends none
    /// and has given each its tile of `shaded` and `others`.
    fn ran(card: &Card, listed: &[[u32; 2]], shaded: &[[u32; 2]], others: &[[u32; 2]], seen_as: &Seen) -> Told {
        let t = Passes::new(&card.device).expect("the passes");
        let mut grid = vec![0u8; 0x740];
        put(&mut grid, 0x408, &[32, 32]);
        put(&mut grid, 0x410, &[0f32, 0.0, 0.0, 16.0].map(f32::to_bits));
        put(&mut grid, 0x46c, &[16f32.to_bits()]);
        put(&mut grid, 944, &EYE.map(f32::to_bits));
        put(&mut grid, 0x568, &[31]);
        // (Where the mirror's picture is drawn from, as its own block has it.)
        put(&mut grid, 0xc0, &EYE.map(|v| (-v).to_bits()));
        let mut later = grid.clone();
        put(&mut later, 0x568, &[if seen_as.same_turn { 31 } else { 32 }]);
        let lists = [listed, &[], shaded].map(|l| {
            let (mut list, mut args) = (vec![0u8; SHADED as usize * 8], vec![0u8; 16]);
            for (k, i) in l.iter().enumerate() {
                put(&mut list, k * 8, i);
            }
            put(&mut args, 0, &[l.len() as u32 * 8, 1, 1]);
            [card.buffer(&list), card.buffer(&args)]
        });
        let tables = [[listed, &[][..]], [shaded, others]].map(|of| {
            let mut table = vec![0xffu8; FINEST as usize * 4];
            for i in of.concat().iter().filter(|i| i[0] < FINEST) {
                put(&mut table, i[0] as usize * 4, &[i[1]]);
            }
            card.buffer(&table)
        });
        let asked = [FILTER_GROUPS, LAST_GROUPS].map(|groups| card.buffer(&bytes_of([shaded.len() as u32 * groups, 1, 1, 0].into_iter())));
        // The views of the pictures: the terms of a depth, and the ways across, up and ahead, the mirror's with its window.
        let rows = |ahead: f32| [[0.0, 0.0, ahead], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0f32]];
        let mut lens = vec![0u8; 64];
        put(&mut lens, 8, &[-0.05f32, -1.0].map(f32::to_bits));
        put(&mut lens, 16, rows(1.0).as_flattened().iter().map(|v| v.to_bits()).collect::<Vec<_>>().as_slice());
        let mut ways = vec![0u8; 0x2d4];
        for (k, row) in rows(-1.0).iter().enumerate() {
            put(&mut ways, 0x1b4 + k * 16, &row.map(f32::to_bits));
        }
        put(&mut ways, 0x2c4, &[0f32, 0.0, 64.0, 64.0].map(f32::to_bits));
        let [lens, ways] = [&lens, &ways].map(|b| card.buffer(b));
        let deep = card.texture(64, 64, DXGI_FORMAT_R32_FLOAT, 4, &0.025f32.to_le_bytes().repeat(64 * 64), false);
        // Things: one with the number of either picture, one of the other room, one of no object, one that is in no room.
        let (mut things, mut objects) = (vec![0u8; 5 * 48], vec![0u8; 9 * 32]);
        for (k, object) in [5u32, 8, 4000, 6, 2].into_iter().enumerate() {
            put(&mut things, k * 48 + 12, &[object << 16]);
        }
        for (object, room) in [(5, seen_as.numbers[0]), (6, seen_as.numbers[1]), (8, OTHER), (2, NONE)] {
            put(&mut objects, object * 32 + 8, &[room << 8 | 0x21]);
        }
        let pictures = [0u8, 3].map(|own| {
            let ids: Vec<u8> = (0..64 * 64u32)
                .flat_map(|k| match k {
                    0..10 => [9, 7, 1, 0],
                    _ if k % 3 == 0 => [9, 7, own, 0],
                    _ if k % 7 == 0 => [9, 7, 2, 0],
                    _ if k % 11 == 0 => [9, 7, 77, 3],
                    _ if k % 13 == 0 => [0, 0, 255, 255],
                    _ => [9, 7, 4, 0],
                })
                .collect();
            // (Bit 3 indoors; of a figure, who is marked in any case, nothing is counted.)
            let inside = seen_as.indoors[usize::from(own != 0)];
            let classes = bytes_of((0..64 * 64u32).flat_map(|k| [0, if k % 5 < 2 { 9 } else if inside { 8 } else { 0 }]));
            [card.texture(64, 64, DXGI_FORMAT_R8G8B8A8_UNORM, 4, &ids, false), card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &classes, false)]
        });
        // The window, as the title's four corners.
        let mut openings = vec![0u8; 64];
        for (k, c) in [[2.3f32, -3.2, -1.0], [2.3, -1.2, -1.0], [2.3, -1.2, 1.5], [2.3, -3.2, 1.5]].iter().enumerate() {
            put(&mut openings, k * 16, &[c[0] + EYE[0], c[1] + EYE[1], c[2] + EYE[2], 4.0].map(f32::to_bits));
        }
        // The grid: the wall solid but for the window.
        let mut seen = vec![0u8; 64 * 64 * 64 * 4 + 16];
        put(&mut seen, 64 * 64 * 64 * 4 + 12, &[1]);
        for y in -16..16 {
            for z in -8..8 {
                let c = [2.3 + EYE[0], y as f32 * 0.5 + EYE[1], z as f32 * 0.5 + EYE[2]].map(|v| (v / 0.5).floor() as i32);
                if !(-3.4..=-1.0).contains(&(y as f32 * 0.5)) {
                    let u = c.map(|v| (v & 63) as usize);
                    put(&mut seen, ((u[2] * 64 + u[1]) * 64 + u[0]) * 4, &[2]);
                }
            }
        }
        // What our light keeps: a mean of the rooms in view, and one place in the air with a light of its own from each side.
        let mut sky = vec![0u8; SKY_BYTES as usize];
        put(&mut sky, 2048 + 16, &[0.4f32, 0.2, 0.1, 1.0].map(f32::to_bits));
        put(&mut sky, 2100, &[8000f32.to_bits(), 3]);
        let k = [-1.5 + EYE[0], 0.5 + EYE[1], 0.5 + EYE[2]].map(|v: f32| (v / 0.5).floor() as i32);
        let u = [k[0] & 31, k[1] & 31, k[2] & 15].map(|v| v as usize);
        let at = 65888 + 64 * 64 * 64 * 48 + 4096 * 8 + ((u[2] * 32 + u[1]) * 32 + u[0]) * 32;
        let sides = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0].map(|v| e5([v, v, v]));
        put(&mut sky, at, &sides);
        put(&mut sky, at + 24, &[((k[0] >> 5) & 15 | ((k[1] >> 5) & 15) << 4 | ((k[2] >> 4) & 15) << 8) as u32 | 990 << 12]);
        let [grid, later, things, objects, openings] = [&grid, &later, &things, &objects, &openings].map(|b| card.buffer(b));
        let mut unit = vec![0u8; 16];
        put(&mut unit, 0, &[256f32, 1.0 / 256.0, 8.0, 0.125].map(f32::to_bits));
        let unit = card.buffer(&unit);
        let counts = card.buffer(&vec![0u8; TILES as usize * 4]);
        let nearest = card.buffer(&vec![0xffu8; TILES as usize * 4]);
        let (sky, seen) = (card.buffer(&sky), card.buffer(&seen));
        let marks = card.buffer(&vec![0u8; CELLS as usize]);
        let before = 0x7fu32;
        let lit = TILE.map(|n| card.texture(128 * n as u32, 32 * n as u32, DXGI_FORMAT_R32_UINT, 4, &before.to_le_bytes().repeat(128 * 32 * n * n), true));
        let even = card.buffer(&vec![0x3cu8; TILES as usize * 56]);
        let heaps = [0, 1].map(|_| card.pass.table(&card.device));
        let at = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let l = &card.list;
        // SAFETY: slots of our heap; live resources to the end of the runs; an open list.
        unsafe {
            for ((cpu, _), [ids, classes]) in heaps.iter().zip(&pictures) {
                card.device.CreateShaderResourceView(ids, Some(&srv(DXGI_FORMAT_R8G8B8A8_UNORM, 0)), slot(*cpu, card.pass.step, 0));
                card.device.CreateShaderResourceView(classes, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), slot(*cpu, card.pass.step, 1));
                for k in 2..4 {
                    card.device.CreateUnorderedAccessView(&marks, None::<&ID3D12Resource>, Some(&bytes_view(DXGI_FORMAT_R8_UINT, 0, CELLS as u32)), slot(*cpu, card.pass.step, k));
                }
                for (k, lit) in [4, DEPTH_SLOT + 1, DEPTH_SLOT + 2].into_iter().zip(&lit) {
                    card.device.CreateUnorderedAccessView(lit, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), slot(*cpu, card.pass.step, k));
                }
                card.device.CreateShaderResourceView(&deep, Some(&srv(DXGI_FORMAT_R32_FLOAT, 0)), slot(*cpu, card.pass.step, DEPTH_SLOT));
            }
            // (One frame for the search; the title's groups a probe for the light.)
            let per_probe = std::cell::Cell::new(1u32);
            let asks = std::cell::Cell::new(None::<([[u32; 2]; 2], bool)>);
            let step = |pipe: &ID3D12PipelineState, now: u32, side: usize, grid: &ID3D12Resource, [list, args]: [&ID3D12Resource; 2], known: bool, groups: [u32; 3]| {
                let [thing, object] = seen_as.sizes;
                let constants = [now, 1, thing, object, if at(list) == at(&lens) { 5 * 48 / thing } else { per_probe.get() }, if at(list) == at(&lens) { 9 * 32 / object } else { 0 }, u32::from(known), side as u32];
                let constants = asks.take().map_or(constants, |([turns, turn], new)| [now, 1, turns[0], turns[1], turn[0], turn[1], u32::from(new), 0]);
                let read = [(0, at(list)), (1, at(grid)), (2, at(args)), (3, at(&things)), (4, at(&objects)), (5, at(&openings)), (6, at(&unit))];
                let written = [(1, at(if *pipe == t.fill { &even } else { &counts })), (2, at(&nearest)), (3, at(&sky)), (7, at(&seen))];
                let table = heaps[side].1;
                t.bind(l, constants, Some((&card.pass.heap_of(table), table)), &read, &written);
                l.SetPipelineState(pipe);
                l.Dispatch(groups[0], groups[1], groups[2]);
                card.uav_barrier();
            };
            if let Some(room) = seen_as.earlier {
                let head = card.buffer(&bytes_of([room, 1, room, 1, room, 1, room, 1].into_iter()));
                l.CopyBufferRegion(&t.own, 0, &head, 0, 32);
                card.run();
            }
            for look in 0..seen_as.looks {
                for side in [0, 1] {
                    step(&t.vote, 100 + look, side, &grid, [&lens, &ways], seen_as.places, [8, 8, 1]);
                    step(&t.settle, 100 + look, side, &grid, [&lens, &ways], seen_as.places, [1, 1, 1]);
                }
            }
            let now = 99 + seen_as.looks + seen_as.frames;
            for (k, [list, args]) in lists[..2].iter().enumerate() {
                let now = now + k as u32;
                // (As a mirror comes into view, then as it stays: every cell has been searched for behind it.)
                for (new, frames) in [(true, TURNS), (false, TURNS * SEARCHED)] {
                    for frame in 0..frames {
                        asks.set(Some((turn(frame), new)));
                        step(&t.ask, now, 0, &grid, [list, args], true, [FINEST / 64 / TURNS, 1, 1]);
                    }
                }
                step(&t.pick, now, 0, &grid, [list, args], true, [PROBES / 64, 1, 1]);
                step(&t.number, now, 0, &later, [&tables[k], args], true, [PROBES / 64, 1, 1]);
                step(&t.turned, now, 0, &later, [&tables[k], args], true, [TURNED / 64, 1, 1]);
            }
            for (k, (behind, groups)) in [(1, FILTER_GROUPS), (0, LAST_GROUPS)].into_iter().enumerate() {
                per_probe.set(groups);
                step(&t.fill, now + 1, behind, &later, [&lists[2][0], &asked[k]], true, [FILLED, 1, 1]);
            }
        }
        card.run();
        Told {
            head: card.read(&t.own, 0, 80),
            counts: card.read(&counts, 0, TILES * 4),
            nearest: card.read(&nearest, 0, TILES * 4),
            marks: card.read(&marks, 0, CELLS),
            light: std::array::from_fn(|k| texels(card, &lit[k], TILE[k] as u32)),
            even: card.read(&even, 0, TILES * 56),
        }
    }

    /// Tiles of the probes: two in the room, one of them where the air's light is known; the other room's; the street's; one of a
    /// coarser level; one too far.
    const LISTED: [([f32; 3], u32, u32); 6] = [([-1.5, 0.5, 0.5], 0, 7), ([-2.5, -1.5, 0.5], 0, 300), ([3.5, 1.5, 0.5], 0, 9), ([3.5, -3.5, 0.5], 0, 4000), ([-1.5, 0.5, 0.5], 1, 11), ([-9.5, 0.5, 0.5], 0, 12)];
    fn listed() -> Vec<[u32; 2]> {
        LISTED.iter().map(|&(p, level, tile)| [cell(level, p), tile]).collect()
    }
    /// The same in the next frame: the title gives each another tile.
    fn moved() -> Vec<[u32; 2]> {
        listed().into_iter().map(|[cell, tile]| [cell, tile ^ 0x400]).collect()
    }

    fn only_the_rooms(card: &Card) {
        // (It shades one more, whose rays it never sent.)
        let shaded: Vec<[u32; 2]> = moved().into_iter().chain([[cell(0, [3.5, 2.5, 0.5]), 77]]).collect();
        let told = ran(card, &listed(), &shaded, &[], &HOME);
        for tile in 0..TILES as usize {
            let ours = tile == 7 || tile == 300;
            assert_eq!(of(&told.counts, tile * 4), if ours { 256 } else { 0 }, "tile {tile}");
            assert_eq!(of(&told.nearest, tile * 4), if ours { ROOM } else { u32::MAX }, "tile {tile}");
            assert_eq!(told.lit(tile), tile == 7 ^ 0x400 || tile == 300 ^ 0x400, "tile {tile}");
        }
        // The light: the mean of the rooms in view in the title's unit where no place in the air holds any, else that place's by its way.
        let near = |got: [f32; 3], want: [f32; 3], by: f32, what: &str| assert!((0..3).all(|k| (got[k] / want[k] - 1.0).abs() < by), "{what}: {got:?} for {want:?}");
        for (level, n) in TILE.into_iter().enumerate() {
            for (x, y) in [(0, 0), (n - 1, 2), (3, 2)] {
                near(light(told.texel(level, 300 ^ 0x400, x, y)), [0.045, 0.0225, 0.01125], 0.02, "the mean, by way");
            }
        }
        // (The corners look down, the middle up; the middle of an edge to a side. The border holds the map's other side.)
        for ((x, y), want) in [((1, 1), 6.0f32), ((9, 9), 5.0), ((16, 9), 1.0), ((1, 9), 2.0), ((9, 16), 3.0), ((9, 1), 4.0)] {
            near(light(told.texel(0, 7 ^ 0x400, x, y)).map(|v| v * 8.0 / 0.9), [want; 3], 0.25, "by way");
        }
        for (border, inside) in [((0, 4), (1, 13)), ((17, 4), (16, 13)), ((4, 0), (13, 1)), ((4, 17), (13, 16)), ((0, 0), (16, 16)), ((17, 0), (1, 16))] {
            assert_eq!(told.texel(0, 7 ^ 0x400, border.0, border.1), told.texel(0, 7 ^ 0x400, inside.0, inside.1), "{border:?}");
        }
        // A surface gets the same light from every side as it is, of any normal; else mostly that of the side it faces.
        for n in [[0.0, 0.0, 1.0], [0.6, -0.8, 0.0], [-0.48, 0.6, 0.64]] {
            near(told.surface(300 ^ 0x400, n), [0.36, 0.18, 0.09], 0.03, "the mean, on a surface");
        }
        for (n, side) in [([1.0f32, 0.0, 0.0], 1.0f32), ([-1.0, 0.0, 0.0], 2.0), ([0.0, 1.0, 0.0], 3.0), ([0.0, -1.0, 0.0], 4.0), ([0.0, 0.0, 1.0], 5.0), ([0.0, 0.0, -1.0], 6.0)] {
            // (Half of its light by the squares of the ways is the side's, the rest the four others'.)
            let others = 21.0 - side - if side as u32 % 2 == 1 { side + 1.0 } else { side - 1.0 };
            near(told.surface(7 ^ 0x400, n), [0.9 * (0.5 * side + 0.125 * others); 3], 0.05, "on a surface");
        }
        // The cells asked for: those of the room, none of the other's or the street's.
        let asked = |p: [f32; 3]| told.marks[cell(0, p) as usize];
        assert_eq!([asked([-1.5, 0.5, 0.5]), asked([0.5, 3.5, 0.5]), asked([3.5, 1.5, 0.5]), asked([3.5, -3.5, 0.5]), asked([-9.5, 0.5, 0.5])], [8, 8, 0, 0, 0]);
        assert!(told.marks[FINEST as usize..].iter().all(|m| *m == 0), "none of the coarser levels");
        // (Of the 4,096 places two in five are a figure's.)
        const HOME_INSIDE: u32 = 2457 << 1 | 1;
        assert_eq!([0, 12, 16, 28, 40, 44].map(|at| of(&told.head, at)), [ROOM, HOME_INSIDE, ROOM, HOME_INSIDE, 2, 2], "the head, for the log");
        assert_eq!([56, 60].map(|at| of(&told.head, at)), [0, 0], "no view, no places");
        // Whether the mirror's own picture is marked as of indoors does not matter where it shows the camera's room; nor does the room of an
        // earlier mirror, which one look at this one puts away.
        for seen in [Seen { indoors: [false, true], ..HOME }, Seen { earlier: Some(0x103), ..HOME }] {
            assert_eq!(of(&ran(card, &listed(), &moved(), &[], &seen).nearest, 7 * 4), ROOM);
        }
        // The camera not indoors, the two in rooms of different numbers, either in none, a mirror gone for longer than its room stands, none
        // looked at but an earlier one, a list of a frame before, records read as if of another size: neither the probes' rooms nor their
        // light is changed. (With the list of a frame before the light may be: that goes by the place, whose room is known.)
        let not = [
            Seen { indoors: [true, false], ..HOME },
            Seen { numbers: [ROOM, 0x103], ..HOME },
            Seen { numbers: [NONE, ROOM], ..HOME },
            Seen { numbers: [ROOM, NONE], ..HOME },
            Seen { numbers: [NONE, NONE], earlier: Some(ROOM), ..HOME },
            Seen { frames: FRESH as u32 + 1, ..HOME },
            Seen { looks: 0, earlier: Some(ROOM), ..HOME },
            Seen { same_turn: false, ..HOME },
            Seen { sizes: [16, 64], ..HOME },
            Seen { sizes: [48, 64], ..HOME },
            Seen { sizes: [16, 32], ..HOME },
        ];
        for (k, seen) in not.iter().enumerate() {
            let told = ran(card, &listed(), &moved(), &moved(), seen);
            assert!(told.counts.iter().all(|b| *b == 0) && told.nearest.iter().all(|b| *b == 0xff) && (!seen.same_turn || (0..TILES as usize).all(|tile| !told.lit(tile))), "case {k}");
            assert!(!seen.same_turn || told.marks.iter().all(|b| *b == 0), "case {k}: no cell asked for");
        }
        // A probe the title does not go through is lit when it is its cell's turn, in the tile it has by then; the one it had, now another
        // place's, is let be.
        let (here, there) = (cell(0, [-2.5, -0.5, 0.5]), cell(0, [3.5, -0.5, 0.5]));
        let turn = (0..FRESH as u32).find(|f| here % 64 == (101 + f) % 64);
        for (frames, lit) in [(Some(3), false), (turn, true)] {
            let Some(frames) = frames else { continue };
            let told = ran(card, &listed(), &[], &[[here, 500], [there, 300]], &Seen { frames, ..HOME });
            assert_eq!([500, 300].map(|tile| told.lit(tile)), [lit, false], "after {frames} frames");
        }
        assert!(turn.is_some_and(|f| f != 3), "the turn is among those tried: {turn:?} for cell {here}");
        // The mirror shows the things of another room than the camera's: each probe has the room of the things about it, and all are lit;
        // none in between, where nothing was seen, or where a wall is before it.
        let both = [cell(0, [1.5, 0.5, 0.5]), cell(0, [-1.5, 0.5, 0.5]), cell(0, [-1.5, 4.5, 0.5]), cell(0, [3.5, 0.5, 0.5])];
        let both: Vec<[u32; 2]> = both.into_iter().zip([20, 21, 22, 23]).map(|(c, tile)| [c, tile]).collect();
        let told = ran(card, &both, &both, &[], &Seen { numbers: [OTHER, ROOM], places: true, ..HOME });
        assert_eq!([20, 21, 22, 23].map(|tile| of(&told.nearest, tile * 4)), [ROOM, OTHER, u32::MAX, u32::MAX]);
        assert_eq!([20, 21, 22, 23].map(|tile| told.lit(tile)), [true, true, false, false]);
        assert!(of(&told.head, 56) > 500 && of(&told.head, 60) > 500, "both pictures' things have their places");
    }
    #[test]
    fn the_log_tells_the_cases_apart() {
        let head = |m: u32, c: u32, looked: u32, indoors: u32, picked: u32, lit: u32| {
            let mut h = [0u32; 20];
            [h[0], h[1], h[4], h[5], h[7], h[10], h[11], h[14]] = [m, 1000, c, looked, indoors, picked, lit, lit];
            h
        };
        let before = head(5, 5, 1000, 1, 10, 20);
        let of = |h: [u32; 20]| case(Some((&h, &before, 1010)));
        assert_eq!(case(None), "no mirror in view");
        for never in [0, 900] {
            assert!(of(head(5, 5, never, 1, 10, 20)).ends_with("the camera's own picture was not looked at"));
            assert_eq!(picture(&head(5, 5, never, 1, 10, 20), 1, 1010), "not looked at");
        }
        assert!(case(Some((&[0; 20], &before, 1010))).ends_with("its picture was not looked at"));
        let mut h = head(0x101, 0x101, 1004, 2000 << 1 | 1, 10, 20);
        h[6] = 3680 << 16 | 4000;
        assert_eq!(picture(&h, 1, 1010), "looked at, room 0x101, 3680 places in the commonest room and 2000 indoors of 4000 counted");
        assert!(of(head(5, 5, 1004, 0, 10, 20)).ends_with("not indoors"));
        assert!(of(head(0, 5, 996, 1, 10, 20)).contains("too few") && !of(head(5, 6, 996, 1, 12, 24)).contains("no room"));
        assert!(of(head(5, 5, 996, 1, 10, 20)).ends_with("none of the title's probes picked"));
        assert!(of(head(5, 5, 996, 1, 12, 20)).ends_with("no light written"));
        assert_eq!(of(head(5, 5, 996, 1, 12, 24)), "a mirror in view, its rooms found and light written");
        let mut nowhere = head(5, 5, 996, 1, 12, 24);
        nowhere[14] = before[14];
        assert!(of(nowhere).ends_with("none of the things it shows has its place"));
        // (Four probes more: the title gave them 64 cd/m2, we 2.)
        let mut lit = head(5, 5, 996, 1, 12, 24);
        [lit[12], lit[13]] = [4 * (26 * 16), 4 * (21 * 16)];
        assert_eq!((levels(&lit, &before), levels(&before, &before)), (Some([64.0, 2.0]), None));
    }
    /// Two rooms and a street.
    #[test]
    fn only_the_rooms_own_probes_change() {
        let _one = crate::softdevice::one();
        only_the_rooms(&Card::software());
    }
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_mirror"]
    fn the_cards_mirror_changes_only_the_rooms_probes() {
        only_the_rooms(&Card::new());
    }
}

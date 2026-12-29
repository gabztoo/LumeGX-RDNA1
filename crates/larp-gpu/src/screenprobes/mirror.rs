//! What a room's reflections show where the title's rays met nothing (`LARP_REFLECTIONS_PROBES`, `world_mirror` of `swrt_world.hlsli`).
//!
//! Without ray tracing every ray of the title's reflections misses, and its program for those brings the sky. Four passes of ours make
//! that bearable: what the mirror ray sees through an opening is looked for in the picture, a room's own diffuse light is put in place of
//! the sky, the rest is scaled, and all of it is held under the light around. None of them has a direction: a floor shows the light
//! that falls on it, not the wall or the lamp behind. Since then our rays fill the rooms' world probes, which hold the light by direction.
//! So one pass in place of those four asks the filled probes about the surface for the light along its mirror ray. What it needs is bound
//! where the title's program ran: a ray's word (the half way between the eye and the mirror ray, which the title has spread by how rough
//! the surface is), how deep its surface lies, the camera's rows and the exposure's record.
//!
//! - The probes' picture is over the record's third word and the reflections' over its first, as `CS_Primary_Shade` and `CS_RayMiss`
//!   write them: so the light is taken times third by first.
//! - A ray of a room's probe that leaves the tree level or downwards has no answer and is dark in its picture. `world_settle` marks
//!   those ([`open`]). There, and where probes are not filled or none is in view, a texel has what the passes before gave it.
use super::places::{Kind, Place};
use super::rays::{SHADED, wait};
use super::world::{ALL, CELLS, Lit};
use super::*;
use crate::draw::State;
use crate::resource::HostTexture;

const CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/world_mirror.dxil"));
/// `CS_RayMiss`'s: the rays' words, how deep their surfaces lie, the camera's rows; the exposure's record.
pub(super) const PLACES: [Place; 4] = [
    Place(1, 11, Kind::Read, 0, 0, "reflections' rays"),
    Place(1, 12, Kind::Read, 0, 0, "reflections' depths"),
    Place(1, 8, Kind::Constants, 0, 0x38, "camera's rows"),
    Place(0, 22, Kind::Constants, 0, 16, "exposure's record"),
];
static MISSING: places::Missing = places::Missing::new();
const PASS: &str = "reflections from rooms' probes";
const SO: &str = "they are scaled, filled and held as without LARP_REFLECTIONS_PROBES then";

/// What holds where `LARP_REFLECTIONS_PROBES` is not set.
const DEFAULT: bool = false;
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_REFLECTIONS_PROBES", DEFAULT);
        if on {
            tracing::info!("reflections from rooms' probes: on with LARP_SWRT_WORLD=1 (LARP_REFLECTIONS_PROBES=0: they are scaled, filled and held)");
        }
        on
    })
}

/// Root parameters: 0 constants, 1 table, then the buffers read (t0 to t3) and written (`WRITTEN`) of the shader's space 2.
const ROOT_READ: u32 = 2;
const WRITTEN: [u32; 3] = [0, 2, 4];
const ROOT_WRITTEN: u32 = ROOT_READ + 4;
/// The table: t4 to t9, then u8.
const PICTURES: u32 = 6;
/// The bytes of the marks: a bit a ray of each of 4,096 tiles.
const OPEN_BYTES: u64 = 4096 * 32;
/// The see-through surfaces' picture whose texels outdoors stay whole, and the stencil is there (`MIRROR_*`).
const WATER: u32 = 1;
const MARKS: u32 = 2;

struct Made {
    root: ID3D12RootSignature,
    pipe: ID3D12PipelineState,
    open: ID3D12Resource,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Made {}
// SAFETY: as above.
unsafe impl Sync for Made {}

/// What a frame gives the pass: buffers by address, pictures with how they are read, and what its constants say.
struct Asks<'a> {
    /// The camera's rows, the grid, the record, the probes' table; the light around, our names of the filled cells.
    read: [u64; 4],
    around: u64,
    own: u64,
    /// The cells the table has ([`places::entries`]).
    cells: u32,
    /// The probes' distances and light, the rays, the depths, the stencil, the diffuse light.
    pictures: [(Option<&'a ID3D12Resource>, D3D12_SHADER_RESOURCE_VIEW_DESC); 6],
    target: (&'a ID3D12Resource, DXGI_FORMAT),
    size: [u32; 2],
    flags: u32,
    scale: f32,
    hold: f32,
    fill: f32,
}

impl Made {
    fn new(device: &ID3D12Device) -> windows::core::Result<Made> {
        let range = |kind, count, register, from| D3D12_DESCRIPTOR_RANGE { RangeType: kind, NumDescriptors: count, BaseShaderRegister: register, RegisterSpace: 2, OffsetInDescriptorsFromTableStart: from };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, PICTURES, 4, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1, 8, PICTURES)];
        let ours = |kind, register| D3D12_ROOT_PARAMETER {
            ParameterType: kind,
            Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 2 } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        };
        let mut params = vec![
            crate::host::root_param_constants(0, CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() } },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        params.extend((0..4).map(|k| ours(D3D12_ROOT_PARAMETER_TYPE_SRV, k)));
        params.extend(WRITTEN.map(|k| ours(D3D12_ROOT_PARAMETER_TYPE_UAV, k)));
        let four = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_POINT,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxLOD: f32::MAX,
            RegisterSpace: 2,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), NumStaticSamplers: 1, pStaticSamplers: &four, ..Default::default() };
        // SAFETY: the description points at live parameters and their ranges; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (device.CreateRootSignature(0, bytes)?, bytes.to_vec())
        };
        Ok(Made { pipe: crate::pipeline::ours_compute(device, &root, &bytes, CODE)?, open: stateless(device, OPEN_BYTES)?, root })
    }

    /// # Safety
    /// An open list; `cpu` and `gpu` a table of `heap`, a step apart; everything asked for lives until the list has run.
    unsafe fn record(&self, device: &ID3D12Device, l: &ID3D12GraphicsCommandList, (heap, cpu, gpu, step): (&ID3D12DescriptorHeap, usize, u64, u32), asks: &Asks) {
        let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + (k * step) as usize };
        let mut c = [0u32; CONSTANTS as usize];
        (c[0], c[2], c[3], c[9], c[12]) = (asks.flags, asks.size[0], asks.size[1], asks.hold.to_bits(), INTERIOR_BITS);
        (c[places::C_ENTRIES as usize], c[26], c[27]) = (asks.cells, asks.scale.to_bits(), asks.fill.to_bits());
        // SAFETY: the caller's.
        unsafe {
            for (k, (picture, view)) in asks.pictures.iter().enumerate() {
                device.CreateShaderResourceView(*picture, Some(view), at(k as u32));
            }
            device.CreateUnorderedAccessView(asks.target.0, None::<&ID3D12Resource>, Some(&uav(asks.target.1)), at(PICTURES));
            l.SetDescriptorHeaps(&[Some(heap.clone())]);
            l.SetComputeRootSignature(&self.root);
            l.SetComputeRoot32BitConstants(0, CONSTANTS, c.as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu });
            for (k, a) in (ROOT_READ..).zip(asks.read) {
                l.SetComputeRootShaderResourceView(k, a);
            }
            for (k, a) in (ROOT_WRITTEN..).zip([asks.around, asks.own, self.open.GetGPUVirtualAddress()]) {
                l.SetComputeRootUnorderedAccessView(k, a);
            }
            l.SetPipelineState(&self.pipe);
            l.Dispatch(asks.size[0].div_ceil(8), asks.size[1].div_ceil(8), 1);
        }
    }
}
fn made(device: &ID3D12Device) -> Option<&'static Made> {
    static MADE: OnceLock<Option<Made>> = OnceLock::new();
    MADE.get_or_init(|| {
        if CODE.is_empty() {
            return None;
        }
        Made::new(device).map_err(|e| tracing::error!("{PASS}: its program could not be made ({e}); {SO}")).ok()
    })
    .as_ref()
}

/// The marks of the probes' rays that left the tree without an answer, for the pass that fills them; none where nobody asks.
pub(super) fn open(device: &ID3D12Device) -> Option<&'static ID3D12Resource> {
    on().then(|| made(device)).flatten().map(|m| &m.open)
}

/// The frame's constants (the probes' grid) as this frame's trace had them, the turn they name, and the frame.
static GRID: Mutex<Option<(Words, u32, u64)>> = Mutex::new(None);
pub(super) fn note(globals: &Words, turn: u32) {
    // (The card reads them as far as `world::PLACES` says, without a check of their end.)
    if on() && globals.len >= world::PLACES[1].4 {
        *GRID.lock().unwrap_or_else(|e| e.into_inner()) = Some((world::again(globals), turn, crate::frame::current()));
    }
}
/// The frame after the last this pass ran in.
static RAN: AtomicU64 = AtomicU64::new(0);
/// Whether this pass has the reflections, so that nobody looks for the mirror rays' ways out of the room.
pub(super) fn holds() -> bool {
    on() && recent(RAN.load(Relaxed), crate::frame::current())
}
fn recent(ran: u64, now: u64) -> bool {
    ran != 0 && now.saturating_sub(ran - 1) <= 2
}

/// The title's program for the reflections' rays that meet nothing was recorded into `list` with `views` and wrote `target`: the rooms'
/// light over it. `scale` and `hold` are what the passes before had, for the texels no probe answers; `water`: the picture is the
/// see-through surfaces', whose texels outdoors stay. False: nothing was done.
pub(crate) fn reflected(list: &HostList, state: &mut State, views: &Views, target: &Arc<HostTexture>, (scale, hold, water): (f32, f32, bool)) -> bool {
    if !on() || !crate::swrttitle::on() || !crate::swrtworld::on() || !world::goes_on() || simple::on() {
        return false;
    }
    let _light = crate::lighting::hold();
    let Some(host) = crate::host::host() else { return false };
    let device = &host.device;
    let (Some(pass), Some(t), Some(made)) = (pass(device), world::passes(device), made(device)) else { return false };
    let lacks = |what: &str| {
        MISSING.say(PASS, what, SO);
        false
    };
    // SAFETY: live resources.
    let of = |t: &Arc<HostTexture>| unsafe { t.texture.GetDesc() };
    let d = of(target);
    let format = match d.Format {
        DXGI_FORMAT_R11G11B10_FLOAT => DXGI_FORMAT_R11G11B10_FLOAT,
        DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        _ => return lacks("reflections in a format it knows"),
    };
    let picture = |k: usize| MISSING.or_say(places::picture_at(views, &PLACES[k]), &PLACES[k], PASS, SO);
    let words = |k: usize| MISSING.or_say(places::words_at(list, views, &PLACES[k]), &PLACES[k], PASS, SO);
    let (Some(rays), Some(deep), Some(camera), Some(record)) = (picture(0), picture(1), words(2), words(3)) else { return false };
    let same = |t: &Arc<HostTexture>| {
        let o = of(t);
        (o.Width, o.Height, o.DepthOrArraySize, o.SampleDesc.Count, o.Dimension) == (d.Width, d.Height, 1, 1, D3D12_RESOURCE_DIMENSION_TEXTURE2D)
    };
    let (Some(rays_as), Some(deep_as)) = (words_as(of(&rays).Format), depth_as(of(&deep).Format)) else { return lacks("rays and depths in a format it knows") };
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.DepthOrArraySize != 1 || !same(&rays) || !same(&deep) {
        return lacks("rays and depths of the reflections' size");
    }
    let now = crate::frame::current();
    // (This frame's alone, and the probes' set as well: a cut is known only when its frame is over, and those of the frame before may be of
    // another place.)
    let grid = GRID.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|g| g.2 == now).map(|g| (world::again(&g.0), g.1));
    let Some((grid, turn)) = grid else { return lacks("probes' grid of this frame") };
    let Some((Lit { cells, far, light }, 0)) = world::lit_of(turn) else { return lacks("probes' light in this frame") };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return false };
    let rooms = sky::rooms_marked();
    let resolved = resolved_light();
    let level = crate::ambient::level(device).filter(|_| hold > 0.0);
    let fill = if sky::night_reflections() && title::rooms_ours() { sky::refl_share() } else { 0.0 };
    for read in [Some(&rays), Some(&deep), rooms.as_ref().map(|r| &r.0), resolved.as_ref()].into_iter().flatten() {
        crate::list::reads_kept(list, read);
        list.keep(&read.texture);
    }
    let (cpu, table) = pass.table_for(list, device);
    let at = |r: &ID3D12Resource| {
        // SAFETY: a live buffer.
        unsafe { r.GetGPUVirtualAddress() }
    };
    let none = srv(DXGI_FORMAT_R32G32_UINT, 0);
    let asks = Asks {
        read: [camera.gpu(), grid.gpu(), record.gpu(), cells.gpu()],
        around: at(level.unwrap_or(&t.spare)),
        own: at(&t.own),
        cells: places::entries(&[(cells.len, 4)], CELLS),
        pictures: [
            (Some(&far.texture), srv(DXGI_FORMAT_R16_FLOAT, 0)),
            (Some(&light.texture), srv(DXGI_FORMAT_R32_UINT, 0)),
            (Some(&rays.texture), srv(rays_as, 0)),
            (Some(&deep.texture), srv(deep_as, 0)),
            (rooms.as_ref().map(|r| &r.0.texture), rooms.as_ref().map_or(none, |r| r.1)),
            (resolved.as_ref().map(|r| &r.texture), srv(DXGI_FORMAT_R32_UINT, 0)),
        ],
        target: (&target.texture, format),
        size: [d.Width as u32, d.Height],
        flags: if water { WATER } else { 0 } | if rooms.is_some() { MARKS } else { 0 },
        scale,
        hold: if level.is_some() { hold } else { 0.0 },
        fill,
    };
    // SAFETY: an open list; slots of our heap; live resources, which it keeps.
    unsafe {
        wait(&list7, ALL, ALL);
        crate::cardzones::own(list, "layer: reflections from rooms' probes");
        made.record(device, &list.list(), (&pass.heap_of(table), cpu, table, pass.step), &asks);
        wait(&list7, SHADED, ALL);
    }
    for b in [&made.open, &t.own, &t.spare, &target.texture, &far.texture, &light.texture] {
        list.keep(b);
    }
    if let Some(level) = level {
        list.keep(level);
    }
    for w in [&camera, &grid, &record, &cells] {
        list.hold_copy(&w.shadow);
    }
    RAN.store(now + 1, Relaxed);
    state.after_foreign(list);
    true
}
fn words_as(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    matches!(format, DXGI_FORMAT_R32_UINT | DXGI_FORMAT_R32_TYPELESS).then_some(DXGI_FORMAT_R32_UINT)
}
fn depth_as(format: DXGI_FORMAT) -> Option<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R16_TYPELESS => Some(DXGI_FORMAT_R16_FLOAT),
        f => depth_views(f).map(|v| v.0),
    }
}

#[cfg(test)]
mod tests {
    use super::super::bounce::tests::{SIDES, a_tree, by_night, house};
    use super::super::worldcache::tests::{Card, bytes32};
    use super::*;
    use crate::swrt::tree::tests as trees;
    use world::{ROOT_READ as W_READ, ROOT_TREE, ROOT_WRITTEN as W_WRITTEN};

    type V3 = [f32; 3];
    const EYE: V3 = [100.2, 200.3, 10.1];
    const W: u32 = 96;
    const H: u32 = 56;
    /// The exposure's record: c and k.
    const C: f32 = 0.05;
    const K: f32 = 8.0;
    /// The sky, the title's word for every ray that met nothing (over c), and the light the screen shows around.
    const SKY: f32 = 20.0;
    const AROUND: f32 = 0.6;
    fn sub(a: V3, b: V3) -> V3 {
        std::array::from_fn(|k| a[k] - b[k])
    }
    fn along(a: V3, d: V3, t: f32) -> V3 {
        std::array::from_fn(|k| a[k] + d[k] * t)
    }
    fn unit(a: V3) -> V3 {
        a.map(|v| v / trees::dot(a, a).sqrt())
    }
    fn e5(v: f32) -> u32 {
        if v <= 0.0 {
            return 0;
        }
        let e = (v.log2().floor() as i32 + 1 - 9 + 24).clamp(0, 31);
        let m = ((v * 2f32.powi(24 - e)).round() as u32).min(511);
        m | m << 9 | m << 18 | (e as u32) << 27
    }
    /// The middle of the way of a texel of sixteen by sixteen.
    fn way(i: usize) -> V3 {
        let [x, y] = [i & 15, i >> 4].map(|k| (k as f32 + 0.5) * 0.125 - 1.0);
        let d = 1.0 - x.abs() - y.abs();
        let r = 1.0 - d.abs();
        let turn = if r > 0.0 { std::f32::consts::FRAC_PI_4 * ((y.abs() - x.abs()) / r + 1.0) } else { 0.0 };
        let k = r * (2.0 - r * r).sqrt();
        [turn.cos().abs().copysign(x) * k, turn.sin().abs().copysign(y) * k, (1.0 - r * r).abs().copysign(d)]
    }
    fn half_way(n: V3) -> u32 {
        let s = n[0].abs() + n[1].abs() + n[2].abs();
        let mut p = [n[0] / s, n[1] / s];
        if n[2] < 0.0 {
            p = [(1.0 - p[1].abs()).copysign(p[0]), (1.0 - p[0].abs()).copysign(p[1])];
        }
        let v = p.map(|v| ((v * 0.5 + 0.5) * 4095.0).round() as u32);
        v[0] | v[1] << 12
    }

    /// The house of `bounce::tests`: a lit room, open to a dark one whose far wall is missing (a window from floor to ceiling), a closed
    /// room a hundred times as bright behind the lit one's wall, and two boxes, of which the second is a person here.
    struct Scene {
        parts: Vec<Vec<crate::swrt::tree::Triangle>>,
        day: bool,
    }
    impl Scene {
        fn new(day: bool) -> Scene {
            let mut parts = house();
            parts[1].retain(|t| !t.iter().all(|p| (p[1] - 9.0).abs() < 1e-4));
            Scene { parts, day }
        }
        /// What a ray meets: how far, which part, its face's own way out (to the ray).
        fn meets(&self, from: V3, d: V3) -> Option<(f32, usize, V3)> {
            let mut best: Option<(f32, usize, V3)> = None;
            for (k, part) in self.parts.iter().enumerate() {
                for t in part {
                    if let Some(far) = trees::meets(from, d, t).filter(|f| best.is_none_or(|b| *f < b.0)) {
                        let (u, v) = (sub(t[1], t[0]), sub(t[2], t[0]));
                        let n = unit([u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]);
                        best = Some((far, k, if trees::dot(n, d) > 0.0 { n.map(|v| -v) } else { n }));
                    }
                }
            }
            best
        }
        /// The light a ray brings; None where it leaves the house level or downwards, or by night at all.
        fn light(&self, from: V3, d: V3) -> Option<f32> {
            match self.meets(from, d) {
                None => (self.day && d[2] > 0.1).then_some(SKY),
                // (Each wall of its own light, so that a direction shows.)
                Some((_, k, n)) => {
                    let wall = [1.0, 2.0, 0.5, 3.0, 0.7][if n[2] != 0.0 { if n[2] < 0.0 { 3 } else { 4 } } else if n[0] != 0.0 { usize::from(n[0] > 0.0) } else { 2 }];
                    Some(wall * [1.0, 0.04, 100.0, 0.5, 0.5][k])
                }
            }
        }
    }

    /// The scene on the card with its probes filled by the programs of play.
    struct Bench<'a> {
        card: &'a Card,
        made: Made,
        grid: ID3D12Resource,
        table: ID3D12Resource,
        own: ID3D12Resource,
        nobodys: ID3D12Resource,
        far: ID3D12Resource,
        light: ID3D12Resource,
        around: ID3D12Resource,
    }
    fn middle(k: usize) -> V3 {
        let c = [k / 32, k / 4 % 8, k % 4].map(|v| v as f32);
        // (Off the house's middle, so that no probe's ray goes along the very rim of the window.)
        [1.5 * c[0] - 2.15, 1.5 * c[1] - 0.75, c[2] + 0.3]
    }
    impl<'a> Bench<'a> {
        fn new(card: &'a Card, play: bool, scene: &Scene, camera: V3, k: f32) -> Bench<'a> {
            let t = world::Passes::new(&card.device, world::tests::code(play)).expect("the programs");
            let made = Made::new(&card.device).expect("the program");
            let about = [EYE[0] + 0.25, EYE[1] - 0.25, EYE[2] + 0.125];
            let house: Vec<Vec<_>> = scene.parts.iter().map(|p| p.iter().map(|t| t.map(|p| sub(p, camera))).collect()).collect();
            let tree = by_night(a_tree(&house, EYE, about), if scene.day { 0.0 } else { 1.0 });
            let bytes = tree.len() as u32 * 4;
            let mut grid = vec![0u32; 0x734 / 4];
            let mut put = |at: usize, v: &[u32]| grid[at / 4..][..v.len()].copy_from_slice(v);
            put(944, &EYE.map(f32::to_bits));
            put(0x408, &[8, 4]);
            put(0x410, &[3.1 - camera[0], 4.5 - camera[1], 1.8 - camera[2], 6.0].map(f32::to_bits));
            put(0x46c, &[2.0f32.to_bits()]);
            put(0x72c, &[1]);
            let far = card.texture(2304, 36, DXGI_FORMAT_R16_FLOAT, 2, &[0u8; 2304 * 36 * 2], true);
            let [tree, grid] = [&tree, &grid].map(|w| card.buffer(&bytes32(w)));
            let (records, counts, told) = (card.buffer(&vec![0; 256 * 1536]), card.buffer(&[0; 1024]), card.buffer(&[0; 256]));
            let mut table = vec![0u32; 256];
            for half in 0..2u32 {
                let list: Vec<u32> = (0..128).flat_map(|n| [half * 128 + n; 2]).collect();
                let (list, args) = (card.buffer(&bytes32(&list)), card.buffer(&bytes32(&[1024, 1, 1, 0])));
                let (cpu, views) = card.pass.table(&card.device);
                let at = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
                // SAFETY: slots of the pass's heap; live resources; an open list.
                unsafe {
                    world::views_of(&card.device, &card.pass, cpu, [None, None], Some(&far), None);
                    let bound = [
                        (ROOT_TREE, at(&tree)), (W_READ, at(&list)), (W_READ + 1, at(&grid)), (W_READ + 2, at(&args)), (W_WRITTEN, at(&records)), (W_WRITTEN + 1, at(&counts)),
                        (W_WRITTEN + 2, at(&t.own)), (W_WRITTEN + 3, at(&told)), (W_WRITTEN + 4, at(&made.open)),
                    ];
                    t.bind(&card.list, (&card.pass.heap_of(views), views), &bound, (77, bytes | if scene.day { 2 } else { 0 }, 0, 256));
                    card.list.SetComputeRoot32BitConstant(world::ROOT_CONSTANTS, 1 << 31 | 128, world::C_LISTED);
                    for (pipe, groups) in [(&t.clear, 2), (&t.walk, 512), (&t.settle, 512)] {
                        card.list.SetPipelineState(pipe);
                        card.list.Dispatch(groups, 1, 1);
                        card.uav_barrier();
                    }
                }
                card.run();
                let rows: Vec<u32> = card.read(&t.own, 0, (48 + 128 * 3) * 4).chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
                for row in rows[48..].chunks_exact(3) {
                    table[row[0] as usize] = row[0] | if row[1] >= 128 { (row[2] & 0x1fff) << 17 } else { 0 };
                }
            }
            // The title's light for what the probes' rays met, over k; what left has none, or the sky's.
            let mut light = vec![0u32; 2304 * 36];
            for n in 0..256usize {
                let corner = [(n & 127) * 18, (n >> 7) * 18];
                let mut texel = |x: usize, y: usize, v: u32| light[(corner[1] + y) * 2304 + corner[0] + x] = v;
                for i in 0..256usize {
                    let (v, x, y) = (e5(scene.light(middle(n), way(i)).unwrap_or(0.0) / k), i & 15, i >> 4);
                    texel(1 + x, 1 + y, v);
                    let (side, end) = (x == 0 || x == 15, y == 0 || y == 15);
                    let (sx, sy) = (if x == 0 { 0 } else { 17 }, if y == 0 { 0 } else { 17 });
                    if side {
                        texel(sx, 16 - y, v);
                    }
                    if end {
                        texel(16 - x, sy, v);
                    }
                    if side && end {
                        texel(17 - sx, 17 - sy, v);
                    }
                }
            }
            // SAFETY: a plain query.
            let own = card.buffer(&vec![0; unsafe { t.own.GetDesc() }.Width as usize]);
            let nobodys = card.buffer(&vec![0; unsafe { t.own.GetDesc() }.Width as usize]);
            unsafe { card.list.CopyResource(&own, &t.own) };
            card.run();
            Bench {
                card, made, grid, own, nobodys, far,
                table: card.buffer(&bytes32(&table)),
                light: card.texture(2304, 36, DXGI_FORMAT_R32_UINT, 4, &bytes32(&light), false),
                around: card.buffer(&crate::ambient::level_of(|_| AROUND / C)),
            }
        }
        fn table(&self) -> Vec<u32> {
            self.card.read(&self.table, 0, 1024).chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect()
        }
        fn open(&self) -> Vec<u8> {
            self.card.read(&self.made.open, 0, 256 * 32)
        }
    }

    /// One picture of the reflections: its rays, depths, marks of rooms, and the constants.
    struct Picture {
        words: Vec<u32>,
        deep: Vec<f32>,
        marks: Vec<u32>,
        rows: Vec<u32>,
        /// Of each texel: where, its way out, its part, the mirror ray's way and its true light.
        truth: Vec<Option<(V3, V3, usize, V3, Option<f32>)>>,
    }
    /// The camera at `camera` looks along `ahead` (level but for its fall). `rough`: how far the half way strays.
    fn picture(scene: &Scene, camera: V3, ahead: V3, rough: f32) -> Picture {
        picture_of(scene, camera, ahead, rough, [W, H])
    }
    fn picture_of(scene: &Scene, camera: V3, ahead: V3, rough: f32, [wide_of, high_of]: [u32; 2]) -> Picture {
        let ahead = unit(ahead);
        let right = unit([ahead[1], -ahead[0], 0.0]);
        let up = [right[1] * ahead[2], -right[0] * ahead[2], right[0] * ahead[1] - right[1] * ahead[0]];
        let wide = 0.8f32;
        let high = wide * high_of as f32 / wide_of as f32;
        let mut rows = vec![0u32; 16];
        for k in 0..3 {
            rows[4 + k * 3..][..3].copy_from_slice(&[wide * right[k], high * up[k], ahead[k]].map(f32::to_bits));
        }
        let mut p = Picture { words: vec![], deep: vec![], marks: vec![], rows, truth: vec![] };
        for i in 0..wide_of * high_of {
            let [x, y] = [(i % wide_of) as f32 + 0.5, (i / wide_of) as f32 + 0.5];
            let px = [x / wide_of as f32 * 2.0 - 1.0, 1.0 - y / high_of as f32 * 2.0];
            let d: V3 = std::array::from_fn(|k| wide * right[k] * px[0] + high * up[k] * px[1] + ahead[k]);
            let Some((far, part, n)) = scene.meets(camera, unit(d)) else {
                p.words.push(0x2000_0000);
                p.deep.push(1e4);
                p.marks.extend([0, 0]);
                p.truth.push(None);
                continue;
            };
            let r = i.wrapping_mul(0x9e37_79b1);
            let stray: V3 = std::array::from_fn(|k| ((r >> (8 * k) & 255) as f32 / 127.5 - 1.0) * rough);
            let code = half_way(unit(along(n, stray, 1.0)));
            // (The way out as the word has it, by its twelve bits.)
            let o = [code & 0xfff, code >> 12].map(|v| v as f32 * (2.0 / 4095.0) - 1.0);
            let z = 1.0 - o[0].abs() - o[1].abs();
            let over = (-z).max(0.0);
            let h = unit([o[0] - over.copysign(o[0]), o[1] - over.copysign(o[1]), z]);
            let v = unit(d);
            let mirror = along(v, h, -2.0 * trees::dot(v, h));
            let at = along(camera, v, far);
            let deep = far * trees::dot(v, ahead);
            p.words.push(2 << 30 | code);
            p.deep.push(deep);
            p.marks.extend([0, if part == 4 { 0 } else { INTERIOR_BITS }]);
            p.truth.push(Some((at, n, part, mirror, scene.light(along(at, n, 1e-3), mirror))));
        }
        p
    }

    struct Told {
        own: bool,
        c: f32,
        k: f32,
        fill: f32,
        hold: f32,
        flags: u32,
        format: DXGI_FORMAT,
    }
    const TOLD: Told = Told { own: true, c: C, k: K, fill: 0.5, hold: 1.0, flags: MARKS, format: DXGI_FORMAT_R32G32B32A32_FLOAT };
    /// The pass over a picture: the light of each texel, over c.
    fn reflect(b: &Bench, p: &Picture, told: &Told) -> Vec<f32> {
        let kept = recorded(b, p, told, [W, H]);
        b.card.uav_barrier();
        // SAFETY: an open list; a live texture.
        unsafe { read(b.card, &kept[0], told.format) }
    }
    fn recorded(b: &Bench, p: &Picture, told: &Told, [wide_of, high_of]: [u32; 2]) -> Vec<ID3D12Resource> {
        let card = b.card;
        let texel = [SKY / told.c, SKY / told.c, SKY / told.c, 1.0].map(f32::to_bits);
        let small = told.format == DXGI_FORMAT_R11G11B10_FLOAT;
        let texels = if small { vec![0x1234_5678; (wide_of * high_of) as usize] } else { texel.repeat((wide_of * high_of) as usize) };
        let target = card.texture(wide_of, high_of, told.format, if small { 4 } else { 16 }, &bytes32(&texels), true);
        let rays = card.texture(wide_of, high_of, DXGI_FORMAT_R32_UINT, 4, &bytes32(&p.words), false);
        let deep = card.texture(wide_of, high_of, DXGI_FORMAT_R32_FLOAT, 4, &bytes32(&p.deep.iter().map(|v| v.to_bits()).collect::<Vec<_>>()), false);
        let marks = card.texture(wide_of, high_of, DXGI_FORMAT_R32G32_UINT, 8, &bytes32(&p.marks), false);
        let resolved = card.texture(wide_of, high_of, DXGI_FORMAT_R32_UINT, 4, &bytes32(&vec![e5(1.0 / told.c); (wide_of * high_of) as usize]), false);
        let rows = card.buffer(&bytes32(&p.rows));
        let record = card.buffer(&bytes32(&[told.c, 1.0 / told.c, told.k, 1.0 / told.k].map(f32::to_bits)));
        let (cpu, table) = card.pass.table(&card.device);
        let at = |r: &ID3D12Resource| unsafe { r.GetGPUVirtualAddress() };
        let asks = Asks {
            read: [at(&rows), at(&b.grid), at(&record), at(&b.table)],
            around: at(&b.around),
            own: at(if told.own { &b.own } else { &b.nobodys }),
            cells: 256,
            pictures: [
                (Some(&b.far), srv(DXGI_FORMAT_R16_FLOAT, 0)),
                (Some(&b.light), srv(DXGI_FORMAT_R32_UINT, 0)),
                (Some(&rays), srv(DXGI_FORMAT_R32_UINT, 0)),
                (Some(&deep), srv(DXGI_FORMAT_R32_FLOAT, 0)),
                (Some(&marks), srv(DXGI_FORMAT_R32G32_UINT, 0)),
                (Some(&resolved), srv(DXGI_FORMAT_R32_UINT, 0)),
            ],
            target: (&target, told.format),
            size: [wide_of, high_of],
            flags: told.flags,
            scale: 0.25,
            hold: told.hold,
            fill: told.fill,
        };
        // SAFETY: an open list; live resources.
        unsafe { b.made.record(&card.device, &card.list, (&card.pass.heap_of(table), cpu, table, card.pass.step), &asks) };
        vec![target, rays, deep, marks, resolved, rows, record]
    }
    /// The first channel of `target` (W by H), written on `card`'s open list.
    ///
    /// # Safety
    /// A live texture in the unordered access layout.
    unsafe fn read(card: &Card, target: &ID3D12Resource, format: DXGI_FORMAT) -> Vec<f32> {
        let row = (W * 16).next_multiple_of(256);
        let back = card.made(D3D12_HEAP_TYPE_READBACK, u64::from(row * H), false, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; live resources; mapped after the run.
        unsafe {
            card.list.ResourceBarrier(&[crate::host::transition(target, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let from = D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(target), Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 } };
            let into = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT { Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: W, Height: H, Depth: 1, RowPitch: row } } },
            };
            card.list.CopyTextureRegion(&into, 0, 0, 0, &from, None);
            card.run();
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).expect("mapped");
            let got = (0..W * H).map(|i| data.cast::<u8>().add((i / W * row + i % W * 16) as usize).cast::<f32>().read_unaligned()).collect();
            back.Unmap(0, None);
            got
        }
    }
    const LIT_ROOM: V3 = [1.0, 1.4, 1.6];

    /// The first open point: a scene of one brightness everywhere is as bright in the reflections as its diffuse light is, whatever the
    /// record says; so is the title's own turn from one picture to the other (`title_take`), and no other factor is.
    fn one_brightness(card: &Card, play: bool) {
        let scene = Scene::new(false);
        for (c, k) in [(C, 8.0f32), (3.0, 8.0), (0.7, 4.0)] {
            let mut b = Bench::new(card, play, &scene, LIT_ROOM, k);
            const L: f32 = 1.0;
            b.light = card.texture(2304, 36, DXGI_FORMAT_R32_UINT, 4, &bytes32(&vec![e5(L / k); 2304 * 36]), false);
            // SAFETY: an open list; a live buffer.
            unsafe { card.list.CopyBufferRegion(&b.made.open, 0, &b.nobodys, 0, OPEN_BYTES) };
            card.run();
            let p = picture(&scene, LIT_ROOM, [1.0, 0.0, -0.6], 0.0);
            let told = Told { c, k, fill: 1.0, hold: 0.0, ..TOLD };
            let (by_probes, by_diffuse) = (reflect(&b, &p, &told), reflect(&b, &p, &Told { own: false, ..told }));
            for (i, t) in p.truth.iter().enumerate().filter(|t| t.1.is_some_and(|t| t.2 != 4)) {
                let [a, d] = [by_probes[i], by_diffuse[i]].map(|v| v * c / L);
                assert!((a - 1.0).abs() < 0.01 && (d - 1.0).abs() < 0.01, "c {c}, k {k}, texel {i} {t:?}: by the probes {a}, by the diffuse light {d} of the true light");
            }
        }
    }

    /// The second open point: every ray of a room's probe that leaves the house by the window, level, up or down, is marked as without an
    /// answer, but for those up by day; and no other.
    fn what_leaves_is_marked(b: &Bench, scene: &Scene) {
        let (open, table) = (b.open(), b.table());
        let (mut rooms, mut kinds) = (0, [[0usize; 2]; 3]);
        for n in (0..256).filter(|n| table[*n] >> 17 != 0) {
            rooms += 1;
            for i in 0..256usize {
                let (d, marked) = (way(i), open[n * 32 + i / 8] >> (i % 8) & 1 != 0);
                let answer = scene.meets(middle(n), d).is_some();
                if d[2].abs() > 0.02 || answer {
                    let kind = if answer { 0 } else if d[2] > 0.1 { 1 } else { 2 };
                    kinds[kind][usize::from(marked)] += 1;
                }
            }
        }
        println!("day {}: {rooms} probes in rooms; rays [answered, marked]: met {:?}, left upwards {:?}, left level or down {:?}", scene.day, kinds[0], kinds[1], kinds[2]);
        assert!(rooms > 30 && kinds[2][1] > 100 && kinds[2][0] == 0 && kinds[0][1] == 0, "{kinds:?}");
        assert!(kinds[1][0] == 0 || scene.day);
    }

    /// Every case of a room: against the true light of the mirror ray, with the passes before beside it.
    fn a_house(card: &Card, play: bool) {
        // (Views from the lit room, then from the dark one towards its window.)
        let lit: &[(&str, V3, f32)] = &[("floor like a mirror", [1.0, 0.0, -0.7], 0.0), ("rough wall", [0.3, 1.0, 0.0], 0.25), ("doorway", [1.0, 0.6, -0.25], 0.02)];
        let dark: &[(&str, V3, f32)] = &[("wall by the window", [1.0, 0.5, 0.0], 0.02), ("floor by the window", [0.2, 1.0, -0.9], 0.02)];
        for (day, camera, views) in [(false, LIT_ROOM, lit), (true, LIT_ROOM, lit), (false, [3.6, 5.5, 1.5], dark), (true, [3.6, 5.5, 1.5], dark)] {
            let scene = Scene::new(day);
            let b = Bench::new(card, play, &scene, camera, K);
            what_leaves_is_marked(&b, &scene);
            for &(name, ahead, rough) in views {
                let p = picture(&scene, camera, ahead, rough);
                let (new, before) = (reflect(&b, &p, &TOLD), reflect(&b, &p, &Told { own: false, ..TOLD }));
                let mut off = [[0f32; 2]; 3];
                let mut of = [0usize; 3];
                for (i, t) in p.truth.iter().enumerate() {
                    let Some((at, _, part, mirror, truth)) = *t else {
                        assert_eq!(new[i], 0.0, "no ray: black");
                        continue;
                    };
                    let [n, o] = [new[i], before[i]].map(|v| v * C);
                    // Nothing of the bright room behind the wall, and no sky where none is.
                    let most = if day { SKY } else { 3.0 };
                    assert!(n.is_finite() && n <= most * 1.02, "{name}, texel {i} at {at:?}: {n}");
                    let Some(truth) = truth else {
                        of[2] += 1;
                        assert!(mirror[2] <= 0.1 || !day);
                        // (By the window: no sky but where it lies within a texel of the way, not black.)
                        assert!((n <= 3.05 || (day && mirror[2] > -0.15)) && n >= 0.02 * o, "{name}, texel {i} at {at:?}, by the window along {mirror:?}: {n}, before {o}");
                        continue;
                    };
                    let kind = usize::from(part == 4);
                    of[kind] += 1;
                    for (o, v) in off[kind].iter_mut().zip([o, n]) {
                        *o += (v.max(1e-4) / truth.max(1e-4)).log2().abs();
                    }
                }
                let mean = |k: usize| off[k].map(|v| v / of[k].max(1) as f32);
                println!("day {day}, {name}: {} texels {:.2} stops off before, {:.2} now; without a room's mark {}: {:.2}, {:.2}; {} by the window", of[0], mean(0)[0], mean(0)[1], of[1], mean(1)[0], mean(1)[1], of[2]);
                assert!(of[0] > 1000 && mean(0)[1] < 0.8 * mean(0)[0], "{name}");
                assert!(of[1] < 30 || mean(1)[1] < mean(1)[0], "{name}: people");
                // Another view between two frames changes nothing: no texel remembers.
                let other = picture(&scene, camera, [-1.0, 0.2, -0.3], 0.0);
                reflect(&b, &other, &TOLD);
                assert!(reflect(&b, &p, &TOLD) == new, "after a cut");
                // Water outdoors stays; what is a room's has the room's light.
                let water = reflect(&b, &p, &Told { flags: MARKS | WATER, ..TOLD });
                assert!(water.iter().zip(&new).zip(&p.truth).all(|((w, n), t)| t.as_ref().is_none_or(|t| w == if t.2 == 4 { &(SKY / C) } else { n }) || t.as_ref().is_some_and(|t| t.2 == 4)));
            }
        }
    }

    #[test]
    fn a_scene_of_one_brightness_is_that_in_the_reflections() {
        let _one = crate::softdevice::one();
        if CODE.is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        one_brightness(&Card::software(), false);
    }
    #[test]
    fn a_room_reflects_what_is_there() {
        let _one = crate::softdevice::one();
        if CODE.is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        a_house(&Card::software(), false);
    }
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored screenprobes::mirror"]
    fn the_same_on_the_card() {
        let card = Card::new();
        one_brightness(&card, true);
        a_house(&card, true);
        as_before(&card, true);
    }

    /// Where no probe is filled a texel has what the passes before gave it (but for the exits): their own hold says the same, over light
    /// that changes along the picture.
    fn as_before(card: &Card, play: bool) {
        let scene = Scene::new(false);
        let mut b = Bench::new(card, play, &scene, LIT_ROOM, K);
        let around = |x: u32| 0.02 + 0.004 * x as f32;
        b.around = card.buffer(&crate::ambient::level_of(around));
        let p = picture(&scene, LIT_ROOM, [1.0, 0.0, -0.7], 0.0);
        for fill in [0.0, 0.5] {
            let ours = reflect(&b, &p, &Told { own: false, fill, ..TOLD });
            let titles: Vec<f32> = p.truth.iter().map(|t| if fill > 0.0 && t.is_some_and(|t| t.2 != 4) { un_e5(e5(1.0 / C)) * fill } else { 0.25 * SKY / C }).collect();
            let level = card.input(&crate::ambient::level_of(around));
            let texels: Vec<u32> = titles.iter().flat_map(|v| [*v, *v, *v, 1.0].map(f32::to_bits)).collect();
            let target = card.texture(W, H, DXGI_FORMAT_R32G32B32A32_FLOAT, 16, &bytes32(&texels), true);
            // SAFETY: an open list; live resources; what it uses is kept until it has run.
            let held = unsafe {
                let _kept = crate::ambient::hold_recorded(&card.device, &card.list, &target, [W, H], &level);
                card.uav_barrier();
                read(card, &target, DXGI_FORMAT_R32G32B32A32_FLOAT)
            };
            for (i, (a, b)) in ours.iter().zip(&held).enumerate().filter(|(i, _)| p.truth[*i].is_some()) {
                assert!((a - b).abs() <= 2e-3 * b, "fill {fill}, texel {i}: {a}, by the hold {b}");
            }
        }
    }
    fn un_e5(w: u32) -> f32 {
        (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24)
    }
    #[test]
    fn a_room_not_yet_filled_is_as_before() {
        let _one = crate::softdevice::one();
        if CODE.is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        as_before(&Card::software(), false);
    }

    /// The card's time for a pass that has just been recorded and is still bound: the middle of nine runs of many (a card with little to do runs slowly).
    fn time(card: &Card, groups: [u32; 2], record: &dyn Fn() -> Box<dyn std::any::Any>) -> f64 {
        let mut took: Vec<f64> = (0..9)
            .map(|_| {
                let mut heap: Option<ID3D12QueryHeap> = None;
                let stamps = card.made(D3D12_HEAP_TYPE_READBACK, 16, false, D3D12_RESOURCE_STATE_COPY_DEST);
                // SAFETY: an open list, which is waited for; mapped after that.
                unsafe {
                    card.device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 }, &mut heap).expect("a query heap");
                    let heap = heap.expect("a query heap");
                    let _kept = record();
                    card.uav_barrier();
                    card.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0);
                    for _ in 0..1000 {
                        card.list.Dispatch(groups[0], groups[1], 1);
                        card.uav_barrier();
                    }
                    card.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                    card.list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &stamps, 0);
                    card.run();
                    let mut p = std::ptr::null_mut();
                    stamps.Map(0, None, Some(&mut p)).expect("mapped");
                    let s = p.cast::<[u64; 2]>().read_unaligned();
                    stamps.Unmap(0, None);
                    (s[1] - s[0]) as f64 / card.queue.GetTimestampFrequency().expect("its clock") as f64 * 1000.0 / 1000.0
                }
            })
            .collect();
        took.sort_by(f64::total_cmp);
        took[4]
    }
    #[test]
    #[ignore = "prints times alone; needs a D3D12 device and nothing else on it: --ignored --nocapture how_long_the_reflections_take"]
    fn how_long_the_reflections_take() {
        let card = Card::new();
        println!("on {}", std::env::var("COMPUTERNAME").map_or(String::new(), |_| card_name(&card)));
        let scene = Scene::new(true);
        let b = Bench::new(&card, true, &scene, LIT_ROOM, K);
        for size in [[640u32, 360u32], [960, 540]] {
            let groups = size.map(|v| v.div_ceil(8));
            let format = DXGI_FORMAT_R11G11B10_FLOAT;
            let target = || card.texture(size[0], size[1], format, 4, &bytes32(&vec![0x1234_5678; (size[0] * size[1]) as usize]), true);
            let level = card.input(&crate::ambient::level_of(|_| AROUND / C));
            // (The exits are looked for once a frame; the rest is once a picture.)
            let exits = time(&card, groups, &|| Box::new(lean::tests::exits_recorded(&card, size[0] * 2, size[1] * 2)));
            let fill = time(&card, groups, &|| { let t = target(); Box::new((sky::tests::fill_recorded(&card, &t, size), t)) });
            let scaled = time(&card, groups, &|| { let t = target(); Box::new((unsafe { crate::ambient::scale_recorded(&card.device, &card.list, &t, size) }, t)) });
            let held = time(&card, groups, &|| { let t = target(); Box::new((unsafe { crate::ambient::hold_recorded(&card.device, &card.list, &t, size, &level) }, t)) });
            println!("{size:?}: exits {exits:.4}, fill {fill:.4}, scaled {scaled:.4}, held {held:.4} ms; for two pictures {:.4}", exits + 2.0 * (fill + scaled + held));
            for (name, own, ahead) in [("lit room", true, [1.0f32, 0.0, -0.7]), ("doorway", true, [1.0, 0.6, -0.25]), ("nothing filled", false, [1.0, 0.0, -0.7])] {
                let p = picture_of(&scene, LIT_ROOM, ahead, 0.02, size);
                let new = time(&card, groups, &|| Box::new(recorded(&b, &p, &Told { own, format, ..TOLD }, size)));
                println!("{size:?}, {name}: one pass {new:.4} ms; for two pictures {:.4}", 2.0 * new);
            }
        }
    }
    fn card_name(card: &Card) -> String {
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory4};
        // SAFETY: plain queries.
        unsafe {
            let adapter: IDXGIAdapter1 = CreateDXGIFactory1::<IDXGIFactory4>().and_then(|f| f.EnumAdapterByLuid(card.device.GetAdapterLuid())).expect("its adapter");
            String::from_utf16_lossy(&adapter.GetDesc1().expect("its name").Description).trim_end_matches('\0').to_owned()
        }
    }
}

//! The rays of the screen probes as the picture the title's filter reads (`screenprobes_inject.hlsl`): the title's own step between the
//! two, for the few rays every probe has here (`crate::swrtevery`). The title's reads 128 places a probe, and what a ray hit besides.
//! What of it is not done: that the light is to be let go faster where a thing moves or a lamp changes at a ray's end, and the glint of
//! water below a ray (its flags stand as with nothing there). Then the title's filter itself runs, in place of ours.
use super::*;

/// `LARP_LIGHT_TITLE_FILTER=1`: the light of every probe's own rays goes through the title's own filter, not through ours as that of the trace
/// does. Off unless set: its bench has lost the device, and it is not known yet by whose fault.
pub(super) fn wanted() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::swrtevery::wanted() != 0 && std::env::var("LARP_LIGHT_TITLE_FILTER").is_ok_and(|v| v.trim() == "1");
        if crate::swrtevery::wanted() != 0 {
            tracing::info!(title = on, "screen probes: the filter over every probe's own rays (LARP_LIGHT_TITLE_FILTER=1: the title's, else ours)");
        }
        on
    })
}

/// What the title's filter reads of a frame, for us to write: its picture of the light and of how far the rays went, each with the layout the
/// title has it in, and the light from behind.
pub(super) struct Inputs {
    light: (Arc<crate::resource::HostTexture>, u32),
    far: (Arc<crate::resource::HostTexture>, u32),
    backs: Words,
}
/// The layout each of the title's pictures was in when it was about to be read here, by the picture itself.
static READ_IN: Mutex<Vec<(std::sync::Weak<crate::resource::HostTexture>, u32)>> = Mutex::new(Vec::new());
/// The layout `picture`, which the dispatch being recorded reads, is in. `here`: what this list itself says, which holds, and is none to go on
/// with where no shader reads it so. Else `now`, what the lists so far say; one that no shader reads it in is of a list not submitted yet,
/// and then the one it was read in before holds, if it ever was.
fn layout_of(picture: &Arc<crate::resource::HostTexture>, here: Option<u32>, now: Option<u32>) -> Option<u32> {
    if here.is_some() {
        return bodyshade::read_layout(here, None);
    }
    let mut seen = READ_IN.lock().unwrap_or_else(|e| e.into_inner());
    seen.retain(|s| s.0.strong_count() != 0);
    let had = seen.iter_mut().find(|s| std::ptr::eq(s.0.as_ptr(), Arc::as_ptr(picture)));
    let layout = bodyshade::read_layout(now, had.as_ref().map(|s| s.1))?;
    match had {
        Some(had) => had.1 = layout,
        None => seen.push((Arc::downgrade(picture), layout)),
    }
    Some(layout)
}
/// Whether two pieces of memory (address, bytes) share any.
fn overlap(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 < b.0 + b.1 && b.0 < a.0 + a.1
}
impl Inputs {
    /// Those of the filter's dispatch with `views`, or what about them is not as it is known to be.
    pub(super) fn of(list: &HostList, device: &ID3D12Device, views: &Views, probes: u64) -> Result<Inputs, &'static str> {
        step(device).ok_or("the step before it could not be made")?;
        let light = image(views, 1, 8).ok_or("no 32-bit picture of the light")?;
        let (_, far) = texture(views, 1, 6).ok_or("no picture of the lengths")?;
        // SAFETY: live resources.
        let (l, f) = unsafe { (light.texture.GetDesc(), far.texture.GetDesc()) };
        if !matches!(f.Format, DXGI_FORMAT_R16_FLOAT | DXGI_FORMAT_R16_TYPELESS) || f.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 == 0 {
            return Err("the lengths' picture is of another kind");
        }
        if [&l, &f].iter().any(|d| d.Width < 2048 || u64::from(d.Height) < probes.div_ceil(256) * 8) {
            return Err("a picture is too small for the probes");
        }
        let backs = words(views, 1, 5, false).filter(|w| w.len == probes * 4).ok_or("no light from behind of these probes")?;
        // (What it reads must not be what it writes: its outputs are filled before, and of the frame before nothing would be left.)
        let at = |entry: &u32| words(views, 1, *entry, false).map(|w| (w.address, w.len));
        let written: Vec<_> = [10, 11, 12].iter().filter_map(at).collect();
        if [0, 1, 2, 4, 5].iter().filter_map(at).any(|r| written.iter().any(|&w| overlap(r, w))) {
            return Err("a buffer it reads is one that it writes");
        }
        let is = |entry: &u32| texture(views, 1, *entry).map(|t| Arc::as_ptr(&t.1));
        let ours = [Arc::as_ptr(&light), Arc::as_ptr(&far)];
        if ours[0] == ours[1] || [7, 9, 13, 14].iter().filter_map(is).any(|t| ours.contains(&t)) {
            return Err("a picture we are to write is another of its own");
        }
        let layout = |t| layout_of(t, list.layout_here(t, 0), list.layout_now(t));
        let (Some(a), Some(b)) = (layout(&light), layout(&far)) else { return Err("a picture's layout is not known") };
        Ok(Inputs { light: (light, a), far: (far, b), backs })
    }
}

fn step(device: &ID3D12Device) -> Option<&'static Inject> {
    static MADE: std::sync::OnceLock<Option<Inject>> = std::sync::OnceLock::new();
    MADE.get_or_init(|| Inject::new(device).map_err(|e| tracing::error!(%e, "screen probes: the step before the title's filter could not be made: ours stays")).ok()).as_ref()
}

/// The step over `rays`, what `every_keep` left of `each` rays a probe, into what the title's filter reads. Our own bindings are gone behind it.
pub(super) fn record(list: &HostList, device: &ID3D12Device, list7: &ID3D12GraphicsCommandList7, to: &Inputs, t: &Trace, (probes, each, rays): (u64, u32, u64)) {
    let step = step(device).expect("made before its inputs were taken");
    crate::cardzones::own(list, "layer: screen probes, rays for the title's filter");
    let exposure = t.exposure.as_ref().and_then(|e| {
        // SAFETY: a live resource.
        score::float_view(unsafe { e.texture.GetDesc() }.Format).map(|f| (&e.texture, f))
    });
    let written = crate::barriers::LAYOUT_UNORDERED_ACCESS;
    for (texture, layout) in [&to.light, &to.far] {
        bodyshade::turned(list7, &texture.texture, *layout, written);
        list.keep(&texture.texture);
    }
    barrier(list7, D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING);
    let f = Frame { probes, each, rays, records: t.records.gpu(), scale: t.k_now.gpu(), exposure, backs: to.backs.gpu(), means: t.means.gpu(), light: &to.light.0.texture, far: &to.far.0.texture };
    step.record(device, &list.list(), &f);
    to.backs.shadow.gpu_writes(list, to.backs.address, to.backs.len);
    list.hold_copy(&to.backs.shadow);
    for (texture, layout) in [&to.light, &to.far] {
        bodyshade::turned(list7, &texture.texture, written, *layout);
    }
}

/// How a frame with every probe's own rays was filtered, told once each way.
pub(super) fn told(why: Result<(), &'static str>) {
    static SAID: Mutex<Vec<Result<(), &'static str>>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.contains(&why) {
        said.push(why);
        match why {
            Ok(()) => tracing::info!("screen probes: a frame's rays went through the title's own filter"),
            Err(why) => tracing::warn!(why, "screen probes: a frame's rays went through OUR filter, not the title's"),
        }
    }
}

pub(super) const SOURCE: &str = include_str!("../screenprobes_inject.hlsl");
const TABLES: u32 = 64;
const CONSTANTS: u32 = 4;
/// The exposure, the light's picture, the lengths'.
const TABLE: u32 = 3;

pub(super) struct Inject {
    root: ID3D12RootSignature,
    program: ID3D12PipelineState,
    views: ID3D12DescriptorHeap,
    step: u32,
    next: AtomicU64,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Inject {}
// SAFETY: as above.
unsafe impl Sync for Inject {}

/// What a frame's step reads and writes; the buffers by their addresses. The caller holds all of it for the list.
pub(super) struct Frame<'a> {
    pub probes: u64,
    /// The rays each has, of the 64 places of 8 bytes it has in `rays`.
    pub each: u32,
    pub rays: u64,
    pub records: u64,
    /// The title's unit of light, the first word of its exposure record.
    pub scale: u64,
    /// The title's exposure, a texel; without it the light from behind is the plain mean.
    pub exposure: Option<(&'a ID3D12Resource, DXGI_FORMAT)>,
    /// A word a probe: the light from behind.
    pub backs: u64,
    /// And the mean over its surface.
    pub means: u64,
    pub light: &'a ID3D12Resource,
    pub far: &'a ID3D12Resource,
}

impl Inject {
    pub(super) fn new(device: &ID3D12Device) -> windows::core::Result<Inject> {
        let range = |kind, register, count, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: count,
            BaseShaderRegister: register,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: at,
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 3, 1, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1, 2, 1)];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
            root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 2),
            root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 3),
        ];
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() };
        // SAFETY: the description points at live parameters and ranges; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (device.CreateRootSignature(0, bytes)?, bytes.to_vec())
        };
        let codes = crate::ours::codes(SOURCE, &[windows::core::s!("inject")], windows::core::s!("cs_5_1"))?;
        let program = crate::pipeline::ours_compute(device, &root, &bytes, &codes[0])?;
        // SAFETY: plain creations.
        let (views, step) = unsafe {
            (
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: TABLES * TABLE,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?,
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
            )
        };
        Ok(Inject { root, program, views, step, next: AtomicU64::new(0) })
    }

    /// Records the step into `l`; barriers before and after are the caller's.
    pub(super) fn record(&self, device: &ID3D12Device, l: &ID3D12GraphicsCommandList, f: &Frame) {
        let table = (self.next.fetch_add(1, Relaxed) % u64::from(TABLES)) as u32 * TABLE;
        let (across, down) = probe_groups(f.probes);
        let constants = [f.probes as u32, across, u32::from(f.exposure.is_some()), f.each];
        // SAFETY: slots of our heap; an open list; live buffers and textures, which the caller holds for it.
        unsafe {
            let cpu = self.views.GetCPUDescriptorHandleForHeapStart().ptr;
            let at = |k: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + ((table + k) * self.step) as usize };
            let exposure = f.exposure.map_or(DXGI_FORMAT_R32_FLOAT, |e| e.1);
            device.CreateShaderResourceView(f.exposure.map(|e| e.0), Some(&srv(exposure, 0)), at(0));
            device.CreateUnorderedAccessView(f.light, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R32_UINT)), at(1));
            device.CreateUnorderedAccessView(f.far, None::<&ID3D12Resource>, Some(&uav(DXGI_FORMAT_R16_FLOAT)), at(2));
            l.SetDescriptorHeaps(&[Some(self.views.clone())]);
            l.SetComputeRootSignature(&self.root);
            l.SetPipelineState(&self.program);
            l.SetComputeRoot32BitConstants(0, CONSTANTS, constants.as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.views.GetGPUDescriptorHandleForHeapStart().ptr + u64::from(table * self.step) });
            l.SetComputeRootShaderResourceView(2, f.rays);
            l.SetComputeRootShaderResourceView(3, f.records);
            l.SetComputeRootShaderResourceView(4, f.scale);
            l.SetComputeRootUnorderedAccessView(5, f.backs);
            l.SetComputeRootUnorderedAccessView(6, f.means);
            l.Dispatch(across, down, 1);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;

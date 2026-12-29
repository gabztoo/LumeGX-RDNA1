//! The picture while HelixSR's shaders are still being made ([`super::ahead`]).
//!
//! HelixSR compiles its shaders for each pair of sizes, 4 to 12 s with a cold driver cache. Where
//! the title asks for such a pair before they are there (another quality of the upscaler, a changed
//! resolution, a very quick load) its frame stood still for all of that. Until they are made the
//! title's colour is scaled to its output here, by one filtered read a pixel, with the frame's
//! jitter taken out: a coarser picture for some seconds, in a game that goes on.
//!
//! Colour and output are in the layouts the title hands them to its upscaler in; the root
//! signature, the pipeline and the heap of the two views are ours, and the title's next draw or
//! dispatch sets its own again, as after NGX. What cannot be done here (a format, the compiler) is
//! said once, and the title's frame waits for the shaders, as before all this.

use super::*;
use windows::Win32::Graphics::Direct3D12::*;

/// One read of the colour an output pixel. `at` is where the pixel's middle lies in the colour: a
/// colour pixel's middle holds what lies its jitter before it.
const SOURCE: &str = r"
cbuffer Constants : register(b0) { float2 step; float2 jitter; float2 texel; float2 last; uint2 size; };
Texture2D<float4> colour : register(t0);
RWTexture2D<float4> output : register(u0);
SamplerState linearClamp : register(s0);
[numthreads(8, 8, 1)]
void main(uint2 p : SV_DispatchThreadID)
{
    if (any(p >= size)) return;
    float2 at = clamp((float2(p) + 0.5) * step + jitter, 0.5, last);
    output[p] = max(colour.SampleLevel(linearClamp, at * texel, 0), 0.0);
}
";

/// The program's constants, in its order.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Constants {
    /// Colour pixels an output pixel.
    step: [f32; 2],
    jitter: [f32; 2],
    /// One over the colour texture's sides, which may be larger than what is rendered.
    texel: [f32; 2],
    /// The middle of the last pixel rendered.
    last: [f32; 2],
    size: [u32; 2],
}

const CONSTANTS: u32 = (size_of::<Constants>() / 4) as u32;

fn constants(render: [u32; 2], colour: [u32; 2], output: [u32; 2], jitter: [f32; 2]) -> Constants {
    let each = |f: &dyn Fn(usize) -> f32| [f(0), f(1)];
    Constants {
        step: each(&|i| render[i] as f32 / output[i].max(1) as f32),
        jitter: each(&|i| if jitter[i].is_finite() { jitter[i].clamp(-1.0, 1.0) } else { 0.0 }),
        texel: each(&|i| 1.0 / colour[i].max(1) as f32),
        last: each(&|i| render[i] as f32 - 0.5),
        size: output,
    }
}

/// Views in our heap, a ring of pairs: those of a list last until it has run.
const VIEWS: u32 = 64;

struct Pass {
    views: ID3D12DescriptorHeap,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| Pass::new(device).map_err(|e| given_up(&format!("its pass ({e})"))).ok()).as_ref()
}

fn given_up(why: &str) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Relaxed) {
        tracing::warn!("HelixSR: no picture of ours while its shaders are made, the title's frame waits for them: {why}");
    }
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        use windows::core::s;
        let range = |kind, at| D3D12_DESCRIPTOR_RANGE {
            RangeType: kind,
            NumDescriptors: 1,
            OffsetInDescriptorsFromTableStart: at,
            ..Default::default()
        };
        let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 1)];
        let params = [
            crate::host::root_param_constants(0, CONSTANTS),
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        let code = crate::host::compile(SOURCE, s!("main"), s!("cs_5_1"))?;
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the descriptions point at live parameters, ranges, sampler, code and root
        // signature through each call; the blob's bytes are used before it is dropped.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let pipeline = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            })?;
            let views = device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: VIEWS,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
            Ok(Pass { views, step: device.GetDescriptorHandleIncrementSize(kind), next: AtomicU32::new(0), root, pipeline })
        }
    }

    /// Scales the first `render` pixels of `colour` to `size` pixels of `output`, on the open list
    /// `list`: colour readable by compute, output writable. Both of formats [`plain`] passed.
    ///
    /// # Safety
    /// Both live until the list has run, and at most [`VIEWS`] / 2 such lists wait for the card.
    unsafe fn record(
        &self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList,
        colour: &ID3D12Resource,
        output: &ID3D12Resource,
        render: [u32; 2],
        size: [u32; 2],
        jitter: [f32; 2],
    ) {
        // SAFETY: by the contract; the views go into slots of our heap, the constants are of the
        // root signature's count, and heap, root signature and pipeline live with the process.
        unsafe {
            let (from, to) = (colour.GetDesc(), output.GetDesc());
            let slot = self.next.fetch_add(1, Relaxed) % (VIEWS / 2) * 2;
            let cpu = self.views.GetCPUDescriptorHandleForHeapStart().ptr;
            let cpu = |at: u32| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + ((slot + at) * self.step) as usize };
            let read = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: from.Format,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
            };
            let write = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: to.Format,
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV::default() },
            };
            device.CreateShaderResourceView(colour, Some(&read), cpu(0));
            crate::shows::wrote(cpu(0), Some(colour), "as the colour scaled while HelixSR's shaders are made");
            device.CreateUnorderedAccessView(output, None::<&ID3D12Resource>, Some(&write), cpu(1));
            crate::shows::wrote(cpu(1), Some(output), "as the output of the colour scaled while HelixSR's shaders are made");
            let constants = constants(render, [from.Width as u32, from.Height], size, jitter);
            list.SetDescriptorHeaps(&[Some(self.views.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pipeline);
            list.SetComputeRoot32BitConstants(0, CONSTANTS, (&raw const constants).cast(), 0);
            let table = self.views.GetGPUDescriptorHandleForHeapStart().ptr + u64::from(slot * self.step);
            list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: table });
            list.Dispatch(size[0].div_ceil(8), size[1].div_ceil(8), 1);
        }
    }
}

/// Whether `texture` is a plain 2D one of at least `size` that shaders read filtered, and store to
/// where it is `written`.
fn plain(device: &ID3D12Device, texture: &ID3D12Resource, size: [u32; 2], written: bool) -> bool {
    // SAFETY: a live resource, and a plain query into a struct of its size.
    let (desc, support) = unsafe {
        let desc = texture.GetDesc();
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: desc.Format, ..Default::default() };
        let asked = device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_SUPPORT, (&raw mut support).cast(), size_of_val(&support) as u32);
        (desc, asked.map(|()| support))
    };
    let of_kind = support.is_ok_and(|s| {
        if written {
            s.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
                && s.Support2.0 & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
        } else {
            s.Support1.0 & D3D12_FORMAT_SUPPORT1_SHADER_SAMPLE.0 != 0
        }
    });
    of_kind
        && desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.SampleDesc.Count == 1
        && desc.Width >= u64::from(size[0])
        && desc.Height >= size[1]
}

/// Records the title's colour scaled to its output into `list`, where its upscaler would stand.
/// `false`: it cannot be, and nothing was recorded.
pub(super) fn record(
    list: &crate::host::HostList,
    colour: *mut c_void,
    output: *mut c_void,
    render: [u32; 2],
    size: [u32; 2],
    jitter: [f32; 2],
) -> bool {
    let Some(host) = crate::host::host() else { return false };
    // SAFETY: host textures of the title's resources, alive through the call and until the list
    // has run, as NGX is handed them.
    let (Some(colour), Some(output)) =
        (unsafe { ID3D12Resource::from_raw_borrowed(&colour) }, unsafe { ID3D12Resource::from_raw_borrowed(&output) })
    else {
        return false;
    };
    if !plain(&host.device, colour, render, false) || !plain(&host.device, output, size, true) {
        given_up("the colour or the output is of a kind it does not take");
        return false;
    }
    let Some(pass) = pass(&host.device) else { return false };
    crate::cardzones::own(list, "layer: the colour scaled while HelixSR's shaders are made");
    // SAFETY: an open host list; the frames that wait for the card are far fewer than the views.
    unsafe { pass.record(&host.device, &list.list(), colour, output, render, size, jitter) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};

    #[test]
    fn a_jitter_that_is_no_number_moves_nothing() {
        let c = constants([960, 544], [1920, 1088], [1920, 1080], [f32::NAN, 0.25]);
        assert_eq!(c.jitter, [0.0, 0.25]);
        assert_eq!((c.step[0], c.last), (0.5, [959.5, 543.5]));
        assert_eq!(c.texel[0], 1.0 / 1920.0, "of the texture, not of what is rendered in it");
    }

    /// On the software adapter: a ramp across the 16 rendered columns of a wider colour comes out
    /// as the same ramp over twice as many, moved by the jitter, with nothing from beyond them.
    #[test]
    fn the_colour_fills_the_output() {
        let _one = crate::softdevice::one();
        const SIDE: u32 = 16;
        const OUT: u32 = 32;
        const PITCH: usize = 256;
        // SAFETY: plain calls of the system's D3D12 on its software adapter; buffers are mapped
        // for their whole length, and the fence is waited for before anything goes.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("the software adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            let device = device.expect("a device");
            let texture = |side: [u32; 2], flags, state| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: u64::from(side[0]),
                    Height: side[1],
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: DXGI_FORMAT_R32_FLOAT,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Flags: flags,
                    ..Default::default()
                };
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a texture");
                made.expect("a texture")
            };
            let buffer = |kind, state| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: (PITCH as u64) * u64::from(OUT),
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                };
                let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
                let mut made: Option<ID3D12Resource> = None;
                device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made).expect("a buffer");
                made.expect("a buffer")
            };
            // Half again as wide as what is rendered, with 1000 past it.
            let colour = texture([SIDE + 8, SIDE], D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
            let output = texture([OUT, OUT], D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let up = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let mut at = std::ptr::null_mut();
            up.Map(0, None, Some(&mut at)).expect("mapped");
            for y in 0..SIDE as usize {
                for x in 0..SIDE as usize + 8 {
                    let value = if x < SIDE as usize { x as f32 } else { 1000.0 };
                    at.cast::<u8>().add(y * PITCH + x * 4).cast::<f32>().write_unaligned(value);
                }
            }
            up.Unmap(0, None);
            let placed = |buffer: &ID3D12Resource, side: [u32; 2]| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R32_FLOAT,
                            Width: side[0],
                            Height: side[1],
                            Depth: 1,
                            RowPitch: PITCH as u32,
                        },
                    },
                },
            };
            let whole = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let turn = |texture: &ID3D12Resource, from, to| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(texture),
                        Subresource: 0,
                        StateBefore: from,
                        StateAfter: to,
                    }),
                },
            };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            assert!(plain(&device, &colour, [SIDE, SIDE], false) && plain(&device, &output, [OUT, OUT], true));
            assert!(!plain(&device, &colour, [OUT, OUT], false), "smaller than what is asked of it");
            list.CopyTextureRegion(&whole(&colour), 0, 0, 0, &placed(&up, [SIDE + 8, SIDE]), None);
            list.ResourceBarrier(&[turn(&colour, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE)]);
            let pass = Pass::new(&device).expect("the pass");
            pass.record(&device, &list, &colour, &output, [SIDE, SIDE], [OUT, OUT], [0.25, 0.0]);
            list.ResourceBarrier(&[turn(&output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyTextureRegion(&placed(&back, [OUT, OUT]), 0, 0, 0, &whole(&output), None);
            list.Close().expect("a good list");
            queue.ExecuteCommandLists(&[Some(list.cast().expect("a list"))]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
            queue.Signal(&fence, 1).expect("signalled");
            fence.SetEventOnCompletion(1, HANDLE::default()).expect("waited for");
            back.Map(0, None, Some(&mut at)).expect("mapped");
            for y in [0, OUT as usize - 1] {
                for x in 0..OUT as usize {
                    let is = at.cast::<u8>().add(y * PITCH + x * 4).cast::<f32>().read_unaligned();
                    // The pixel's middle in the colour, less the half to its first pixel's middle.
                    let should = ((x as f32 + 0.5) * 0.5 + 0.25 - 0.5).clamp(0.0, SIDE as f32 - 1.0);
                    assert!((is - should).abs() < 0.01, "{x},{y}: {is} for {should}");
                }
            }
            back.Unmap(0, None);
        }
    }
}

//! The sun's shadow cascades with one pipeline (`super::super::dynbias`): the states, and on Windows'
//! software device the depth they draw, against pipelines with the bias made in.

use super::super::dynbias::{Bound, DepthBias, KNOWN, probe};
use super::*;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter, IDXGIFactory4};
use windows::core::Interface;

impl GraphicsState {
    /// A sun's shadow cascade's, with `bias` or none.
    pub(in super::super) fn of_a_cascade(bias: Option<DepthBias>) -> GraphicsState {
        let mut state = GraphicsState { depth_format: DXGI_FORMAT_D16_UNORM, topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, ..Default::default() };
        state.rasterizer.CullMode = D3D12_CULL_MODE_NONE;
        if let Some(bias) = bias {
            bias.put(&mut state.rasterizer);
        }
        state
    }
}

#[test]
fn the_cascades_states_are_one_and_say_so() {
    let mut folded = GraphicsState::of_a_cascade(Some(KNOWN[0]));
    assert_eq!(folded.fold(), Some(KNOWN[0]));
    let own: Vec<String> = KNOWN.iter().map(|&b| GraphicsState::of_a_cascade(Some(b)).describe()).collect();
    assert_eq!(own.iter().collect::<std::collections::HashSet<_>>().len(), 16);
    assert_eq!(folded.unfolded_texts(&KNOWN), own);
    for bias in KNOWN {
        let mut state = GraphicsState::of_a_cascade(Some(bias));
        assert_eq!(state.fold(), Some(bias));
        assert_eq!(state.describe(), folded.describe());
        assert_eq!(state.unfolded(bias).describe(), GraphicsState::of_a_cascade(Some(bias)).describe());
    }
    // Its name is that of no pipeline with a bias made in, nor of the one without.
    let plain = GraphicsState::of_a_cascade(None);
    assert!(!own.contains(&folded.describe()) && plain.describe() != folded.describe());
    assert_eq!(folded.flags(), D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS);
    // What is made of it stays so.
    assert!(folded.patched(&[]).dynamic_bias && folded.for_records().dynamic_bias);
    // Every other bias of the title's stays in its pipeline.
    let left = |change: fn(&mut GraphicsState)| {
        let mut state = GraphicsState::of_a_cascade(Some(KNOWN[0]));
        change(&mut state);
        let text = state.describe();
        assert!(state.fold().is_none() && state.describe() == text && state.flags() == D3D12_PIPELINE_STATE_FLAG_NONE);
    };
    left(|s| s.rasterizer.DepthBias = 1);
    left(|s| s.rasterizer.DepthBiasClamp = 0.0);
    left(|s| s.rasterizer.SlopeScaledDepthBias = 0.0);
    left(|s| s.depth_format = DXGI_FORMAT_D32_FLOAT);
}

#[test]
fn a_list_is_told_the_bias_again_whenever_its_pipeline_or_its_bias_changes() {
    let [a, b] = [KNOWN[0], KNOWN[1]];
    let mut has = Bound::default();
    let mut turn = |pipeline, bias| has.turn(Bound::new(pipeline, bias));
    assert_eq!(turn(1, Some(a)), (true, Some(a)));
    assert_eq!(turn(1, Some(a)), (false, None));
    // The same object for another cascade.
    assert_eq!(turn(1, Some(b)), (false, Some(b)));
    assert_eq!(turn(1, Some(a)), (false, Some(a)));
    // Another pipeline in between puts its own bias in place.
    assert_eq!(turn(2, None), (true, None));
    assert_eq!(turn(1, Some(a)), (true, Some(a)));
    assert_eq!(turn(3, Some(a)), (true, Some(a)));
    // Forgotten, both are set.
    has = Bound::default();
    assert_eq!(has.turn(Bound::new(3, Some(a))), (true, Some(a)));
}

/// The form a pipeline is given to the host in.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Form {
    Description,
    /// (that of the pipelines with the depth bounds test, off here)
    Stream,
    Mesh,
}

const SIZE: u32 = 64;

/// Two slanted halves: the left one less steep than any clamp, the right one steeper than all.
const SOURCE: &str = "
float4 at(uint n) {
    float x = n % 3 == 1 ? 1 : 0, y = n % 3 == 2 ? 1 : 0;
    return n < 3 ? float4(-1 + 2 * x, -1 + 2 * y, 0.1 + 0.02 * x, 1) : float4(1 - 2 * x, 1 - 2 * y, 0.2 + 0.7 * x, 1);
}
float4 vs(uint n : SV_VertexID) : SV_Position { return at(n); }
struct Corner { float4 at : SV_Position; };
[outputtopology(\"triangle\")] [numthreads(1, 1, 1)]
void ms(out vertices Corner corners[6], out indices uint3 triangles[2]) {
    SetMeshOutputCounts(6, 2);
    for (uint n = 0; n < 6; n++) corners[n].at = at(n);
    triangles[0] = uint3(0, 1, 2); triangles[1] = uint3(3, 4, 5);
}
void ps() {}";

/// A program of [`SOURCE`], by the compiler the build uses.
fn program(target: &str, entry: &str) -> Vec<u8> {
    let kits = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut all: Vec<_> =
        std::fs::read_dir(kits).expect("a Windows Kit").flatten().map(|e| e.path().join(r"x64\dxc.exe")).filter(|p| p.exists()).collect();
    all.sort();
    let at = std::env::temp_dir().join(format!("larp-dynbias-{}", std::process::id()));
    let (from, to) = (at.with_extension("hlsl"), at.with_extension("dxil"));
    std::fs::write(&from, SOURCE).unwrap();
    let made = std::process::Command::new(all.last().expect("dxc")).args(["-T", target, "-E", entry, "-Fo"]).arg(&to).arg(&from).status();
    assert!(made.expect("dxc starts").success());
    let code = std::fs::read(&to).unwrap();
    let _ = (std::fs::remove_file(from), std::fs::remove_file(to));
    code
}

/// A pipeline of `device` with each of `roots`, of mesh programs or of vertex ones, that takes no root argument.
pub(crate) fn draws_for_test(device: &ID3D12Device, roots: &[ID3D12RootSignature], mesh: bool) -> Vec<ID3D12PipelineState> {
    let vs = crate::host::compile(vertex_source(), windows::core::s!("vs"), windows::core::s!("vs_5_0")).expect("a program");
    let (ms, ps) = if mesh { (program("ms_6_5", "ms"), program("ps_6_0", "ps")) } else { Default::default() };
    let of = |code: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() };
    let state = GraphicsState::of_a_cascade(None);
    let none = D3D12_SHADER_BYTECODE::default();
    let one = |root| match mesh {
        true => mesh_pipeline(device, root, of(&ms), of(&ps), &state, u32::MAX, false, "mesh"),
        // SAFETY: the description points at live data.
        false => unsafe { device.CreateGraphicsPipelineState(&state.host_desc(root, [of(&vs), none, none], u32::MAX)) },
    };
    roots.iter().map(|root| one(root).expect("a pipeline")).collect()
}

struct Bench {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    vs: Vec<u8>,
    ms: Vec<u8>,
    /// (The software device is lost at a mesh dispatch with no pixel stage, whatever its bias.)
    ps: Vec<u8>,
}

impl Bench {
    fn new() -> Bench {
        // SAFETY: plain creations on the software adapter.
        let device = unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(Default::default()).expect("a factory");
            let adapter: IDXGIAdapter = factory.EnumWarpAdapter().expect("WARP");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a device");
            device.expect("a device")
        };
        let (root, _) = root_signature(&device, &[], &[], false, D3D12_ROOT_SIGNATURE_FLAG_NONE).expect("a root signature");
        let vs = crate::host::compile(vertex_source(), windows::core::s!("vs"), windows::core::s!("vs_5_0")).expect("a program");
        Bench { device, root, vs, ms: program("ms_6_5", "ms"), ps: program("ps_6_0", "ps") }
    }

    fn pipeline(&self, state: &GraphicsState, form: Form) -> ID3D12PipelineState {
        let of = |code: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() };
        let none = D3D12_SHADER_BYTECODE::default();
        let desc = state.host_desc(&self.root, [of(&self.vs), none, none], u32::MAX);
        match form {
            // SAFETY: the description points at live data.
            Form::Description => unsafe {
                let first: ID3D12PipelineState = self.device.CreateGraphicsPipelineState(&desc).expect("a pipeline");
                // As a later start makes it: from its blob, which holds it to the same description.
                let blob = first.GetCachedBlob().expect("its blob");
                let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
                self.device
                    .CreateGraphicsPipelineState(&*with_cached(&desc, Some(bytes), |d, c| d.CachedPSO = c))
                    .expect("a pipeline from its blob")
            },
            Form::Stream => graphics_depth_bounds_pipeline(&self.device, &self.root, &desc, state.depth1(), "stream").expect("a pipeline"),
            Form::Mesh => mesh_pipeline(&self.device, &self.root, of(&self.ms), of(&self.ps), state, u32::MAX, false, "mesh").expect("a pipeline"),
        }
    }

    /// Draws with each of `steps` into a cleared depth of its own, in one list, which is told what
    /// [`Bound`] says: the depths, and how often a pipeline was set.
    fn depths(&self, steps: &[(&ID3D12PipelineState, Option<DepthBias>)], form: Form) -> (Vec<Vec<u16>>, usize) {
        let samples = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
        let resource = |kind, desc: &D3D12_RESOURCE_DESC, state| {
            let heap = D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: a plain creation.
            unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }.expect("a resource");
            made.expect("a resource")
        };
        const PITCH: u32 = 256;
        let slice = u64::from(PITCH * SIZE);
        let texture = resource(
            D3D12_HEAP_TYPE_DEFAULT,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: SIZE.into(),
                Height: SIZE,
                DepthOrArraySize: steps.len() as u16,
                MipLevels: 1,
                Format: DXGI_FORMAT_D16_UNORM,
                SampleDesc: samples,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_DEPTH_WRITE,
        );
        let back = resource(
            D3D12_HEAP_TYPE_READBACK,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: slice * steps.len() as u64,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: samples,
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let mut set = 0;
        // SAFETY: one list on one queue, waited for before anything it names goes.
        unsafe {
            let views: ID3D12DescriptorHeap = self
                .device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: steps.len() as u32, ..Default::default() })
                .unwrap();
            let step = self.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV) as usize;
            let alloc: ID3D12CommandAllocator = self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList = self.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).unwrap();
            let (list6, list9) = (list.cast::<ID3D12GraphicsCommandList6>().unwrap(), list.cast::<ID3D12GraphicsCommandList9>().ok());
            // (The layer's root signatures let programs index both heaps.)
            let heaps = [D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER].map(|kind| {
                let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: 1, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, ..Default::default() };
                Some(self.device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc).unwrap())
            });
            list.SetDescriptorHeaps(&heaps);
            list.SetGraphicsRootSignature(&self.root);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            list.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: SIZE as i32, bottom: SIZE as i32 }]);
            let mut has = Bound::default();
            for (k, &(pipeline, bias)) in steps.iter().enumerate() {
                let view = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: views.GetCPUDescriptorHandleForHeapStart().ptr + k * step };
                let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: DXGI_FORMAT_D16_UNORM,
                    ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
                    Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                        Texture2DArray: D3D12_TEX2D_ARRAY_DSV { MipSlice: 0, FirstArraySlice: k as u32, ArraySize: 1 },
                    },
                    ..Default::default()
                };
                self.device.CreateDepthStencilView(&texture, Some(&desc), view);
                list.OMSetRenderTargets(0, None, false, Some(&view));
                list.ClearDepthStencilView(view, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
                let (new, bias) = has.turn(Bound::new(pipeline.as_raw() as usize, bias));
                if new {
                    list.SetPipelineState(pipeline);
                    set += 1;
                }
                if let Some(bias) = bias {
                    bias.set(list9.as_ref());
                }
                match form {
                    Form::Mesh => list6.DispatchMesh(1, 1, 1),
                    _ => list.DrawInstanced(6, 1, 0, 0),
                }
            }
            list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(&texture),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_DEPTH_WRITE,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
                ..Default::default()
            }]);
            for k in 0..steps.len() {
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&back),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: k as u64 * slice,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R16_TYPELESS, Width: SIZE, Height: SIZE, Depth: 1, RowPitch: PITCH },
                        },
                    },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: k as u32 },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
            list.Close().expect("the list closes");
            let queue: ID3D12CommandQueue =
                self.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.Signal(&fence, 1).unwrap();
            // (no event: it returns when the fence has the value)
            fence.SetEventOnCompletion(1, Default::default()).unwrap();
            self.device.GetDeviceRemovedReason().expect("the device stands");
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).unwrap();
            let all = std::slice::from_raw_parts(at.cast::<u16>(), (slice as usize / 2) * steps.len());
            let rows = |of: &[u16]| of.chunks(PITCH as usize / 2).flat_map(|row| row[..SIZE as usize].to_vec()).collect();
            (all.chunks(slice as usize / 2).map(rows).collect(), set)
        }
    }
}

/// [`SOURCE`] up to the mesh program, which the older compiler does not know.
fn vertex_source() -> &'static str {
    SOURCE.split("struct Corner").next().unwrap()
}

/// Each of the sixteen (A), the next one (B), A again, one without a bias, and A once more: the same
/// depths with one pipeline and the bias set as with a pipeline for each, bit for bit, in each form
/// the layer makes pipelines in.
#[test]
fn a_bias_set_on_the_list_draws_as_one_made_in() {
    let _one = crate::softdevice::one();
    let bench = Bench::new();
    probe(&bench.device).expect("the software device has dynamic depth bias");
    for form in [Form::Description, Form::Stream, Form::Mesh] {
        let mut state = GraphicsState::of_a_cascade(Some(KNOWN[0]));
        state.fold();
        let shared = bench.pipeline(&state, form);
        let plain = bench.pipeline(&GraphicsState::of_a_cascade(None), form);
        let own = KNOWN.map(|bias| bench.pipeline(&GraphicsState::of_a_cascade(Some(bias)), form));
        for (k, a) in KNOWN.into_iter().enumerate() {
            let next = (k + 1) % KNOWN.len();
            let b = KNOWN[next];
            let (made_in, _) = bench.depths(&[(&own[k], None), (&own[next], None), (&own[k], None), (&plain, None), (&own[k], None)], form);
            let (set_on, times) =
                bench.depths(&[(&shared, Some(a)), (&shared, Some(b)), (&shared, Some(a)), (&plain, None), (&shared, Some(a))], form);
            assert!(made_in == set_on, "{form:?}: {a:?}, {b:?}");
            assert_eq!(times, 3, "the first three are one pipeline");
            // (The depths do tell a bias from none, and one from another but for the pair whose
            // clamps are a last bit apart.)
            assert!(made_in[0] != made_in[3] && made_in[3].iter().any(|&d| d != u16::MAX), "{form:?}: {a:?}");
            assert!(made_in[0] != made_in[1] || k == 3, "{form:?}: {a:?}, {b:?}");
        }
    }
}

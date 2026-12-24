//! One host pipeline for the sun's shadow cascades, whose depth bias is set at the bind.
//!
//! The title makes every pipeline that draws into the sun's shadow maps sixteen times: for four
//! cascades at each of its four shadow settings. Only the clamp and the slope of the depth bias
//! differ, 20,000 pipelines for 1,250. With D3D12's dynamic depth bias they are one: it is made
//! with no bias and [`FLAG`], and the title pipeline's own is set on the list after it
//! (`ID3D12GraphicsCommandList9::RSSetDepthBias`, `crate::draw`). So a changed shadow setting
//! has nothing to make.
//!
//! - Which are folded: [`DepthBias::folds`]. The title's others with a bias have no such twins.
//! - The shared one is described as what it is (`GraphicsState::describe` says so): its key, its
//!   name on disk and its object are never those of a pipeline with a bias made in.
//! - The lists shipped and kept on disk name pipelines by the title's own keys, with the bias in
//!   them. The shared one answers to all sixteen ([`KNOWN`], `Pending::keys`), and is written
//!   down by the first, so that the lists stay good for a host without this.
//! - Setting a pipeline puts its own bias back, and with one object for all a list may go from
//!   cascade to cascade without setting a pipeline: what a list has is [`Bound`], both together.
//! - Where the host cannot, or refuses the pipeline tried at the start ([`probe`]), each is made
//!   as before. One refused later is made with its bias in it (`super::Folded`).

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_D16_UNORM, DXGI_SAMPLE_DESC};

/// What the host is told of such a pipeline.
pub(super) const FLAG: D3D12_PIPELINE_STATE_FLAGS = D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS;

/// The clamp and the slope of a depth bias, as bits; its constant part is 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct DepthBias {
    clamp: u32,
    slope: u32,
}

/// The title's sixteen, in the order it creates them: four cascades at a setting. The key with the
/// first stands for the shared pipeline in the lists on disk, so the order is not to change. One
/// that is not among them is folded all the same, but the lists' lines with it are not found.
pub(super) const KNOWN: [DepthBias; 16] = {
    const fn of(clamp: u32, slope: u32) -> DepthBias {
        DepthBias { clamp, slope }
    }
    [
        of(0x3b1d_4952, 0x3fb9_999a),
        of(0x3aeb_edfa, 0x3fd5_70a3),
        of(0x3b1d_4952, 0x3fe8_0000),
        of(0x3b44_9ba7, 0x3fe8_0000),
        of(0x3b44_9ba6, 0x3fe8_0000),
        of(0x3b13_74bc, 0x4005_6666),
        of(0x3b44_9ba6, 0x4011_0000),
        of(0x3b75_c290, 0x4011_0000),
        of(0x3b03_126f, 0x3f9a_aaab),
        of(0x3ac4_9ba6, 0x3fb1_ddde),
        of(0x3b03_126f, 0x3fc1_5556),
        of(0x3b23_d70b, 0x3fc1_5556),
        of(0x3ac4_9ba6, 0x3f68_0000),
        of(0x3a93_74bc, 0x3f85_6666),
        of(0x3ac4_9ba6, 0x3f91_0000),
        of(0x3af5_c290, 0x3f91_0000),
    ]
};

impl DepthBias {
    /// The bias of `raster` with depth `format`, if a pipeline with it is folded: the sun's
    /// cascades alone are 16 bits deep with no constant bias, a clamp and a slope.
    pub(super) fn folds(raster: &D3D12_RASTERIZER_DESC, format: DXGI_FORMAT) -> Option<DepthBias> {
        let some = |v: f32| v.is_finite() && v != 0.0;
        let folds = format == DXGI_FORMAT_D16_UNORM
            && raster.DepthBias == 0
            && some(raster.DepthBiasClamp)
            && some(raster.SlopeScaledDepthBias);
        folds.then(|| DepthBias { clamp: raster.DepthBiasClamp.to_bits(), slope: raster.SlopeScaledDepthBias.to_bits() })
    }

    /// `raster` with this bias.
    pub(super) fn put(self, raster: &mut D3D12_RASTERIZER_DESC) {
        raster.DepthBias = 0;
        raster.DepthBiasClamp = f32::from_bits(self.clamp);
        raster.SlopeScaledDepthBias = f32::from_bits(self.slope);
    }

    /// Sets it on `list`, whose pipeline was made with [`FLAG`].
    #[inline]
    pub(crate) fn set(self, list: Option<&ID3D12GraphicsCommandList9>) {
        // (`probe` saw that the host's lists have it before a pipeline was made so)
        if let Some(list) = list {
            // SAFETY: an open list with such a pipeline set.
            unsafe { list.RSSetDepthBias(0.0, f32::from_bits(self.clamp), f32::from_bits(self.slope)) };
        }
    }
}

/// The pipeline a host list has, by its address (0: none that is known), and the depth bias set
/// after it. One value, so that whoever forgets the one forgets the other.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Bound {
    pipeline: usize,
    bias: Option<DepthBias>,
}

impl Bound {
    pub(crate) fn new(pipeline: usize, bias: Option<DepthBias>) -> Bound {
        Bound { pipeline, bias }
    }

    /// Notes that the list is to have `next`: whether its pipeline is to be set, and the bias to be
    /// set after that. (Setting a pipeline puts its own bias back.)
    #[inline]
    pub(crate) fn turn(&mut self, next: Bound) -> (bool, Option<DepthBias>) {
        let before = std::mem::replace(self, next);
        let pipeline = before.pipeline != next.pipeline;
        (pipeline, next.bias.filter(|_| pipeline || before.bias != next.bias))
    }
}

/// Whether the title's pipelines are folded on this host (`LARP_DYNAMIC_DEPTH_BIAS`,
/// `crate::caps::Features`).
pub(super) fn on() -> bool {
    // (Tests give the folded and the plain state themselves, and make no host device for it.)
    !cfg!(test) && crate::host::host().is_some_and(|h| h.features.dynamic_depth_bias.on)
}

thread_local! {
    static REFUSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The host refused a pipeline with [`FLAG`] on this thread.
pub(super) fn note_refused() {
    REFUSED.set(true);
}

/// Whether it did since the last ask.
pub(super) fn take_refused() -> bool {
    REFUSED.take()
}

/// Makes such a pipeline and sets a bias on a list with it, neither ever run: whether this host
/// does what it says it can.
pub(crate) fn probe(device: &ID3D12Device) -> windows::core::Result<()> {
    use windows::core::Interface;
    const SOURCE: &str = "float4 vs(uint n : SV_VertexID) : SV_Position { return float4(n & 1, n >> 1, 0.5, 1); }";
    let code = crate::host::compile(SOURCE, windows::core::s!("vs"), windows::core::s!("vs_5_0"))?;
    let (root, _) = super::host::root_signature(device, &[], &[], false, D3D12_ROOT_SIGNATURE_FLAG_NONE)?;
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        // SAFETY: a borrowed pointer the description never releases.
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        VS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D12_COMPARISON_FUNC_LESS,
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        DSVFormat: DXGI_FORMAT_D16_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: FLAG,
        ..Default::default()
    };
    // SAFETY: the description points at live data; the list is closed and let go, never run.
    unsafe {
        let pipeline: ID3D12PipelineState = device.CreateGraphicsPipelineState(&desc)?;
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, &pipeline)?;
        KNOWN[0].set(Some(&list.cast()?));
        list.Close()
    }
}

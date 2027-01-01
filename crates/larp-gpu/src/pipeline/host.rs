//! Host pipelines for title pipelines (decision 0007, step 3): the
//! title's graphics state with the translated shaders, under a root
//! signature of our own that the translated shaders' bindings define
//! (`larp_shader::emit`): per stage one block of root constants for the
//! user data, root views for the title's root views, static samplers for
//! the immediate samplers, and directly indexed heaps.

use std::ffi::{CStr, CString};
use std::sync::Arc;

use larp_shader::emit::{ROOT_CBV_SPACE, SAMPLER_SPACE, USER_DATA_SPACE};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::PCSTR;

use super::dynbias::DepthBias;
use super::{Shader, Translated};
use crate::host::host;

/// A stream's graphics state, owned (the title's stream lives only for the
/// creation call). Subobjects the stream leaves out keep D3D12's defaults.
pub(crate) struct GraphicsState {
    blend: D3D12_BLEND_DESC,
    sample_mask: u32,
    rasterizer: D3D12_RASTERIZER_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC,
    depth_bounds: bool,
    /// Input elements, their names pointing into `names`.
    inputs: Vec<D3D12_INPUT_ELEMENT_DESC>,
    names: Vec<CString>,
    strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    pub(crate) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    pub(crate) targets: D3D12_RT_FORMAT_ARRAY,
    depth_format: DXGI_FORMAT,
    samples: DXGI_SAMPLE_DESC,
    /// The depth bias is no part of it but set on the list ([`GraphicsState::fold`]).
    dynamic_bias: bool,
}

impl Default for GraphicsState {
    fn default() -> Self {
        let target = D3D12_RENDER_TARGET_BLEND_DESC {
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_ZERO,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_ZERO,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let keep = D3D12_DEPTH_STENCILOP_DESC {
            StencilFailOp: D3D12_STENCIL_OP_KEEP,
            StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
            StencilPassOp: D3D12_STENCIL_OP_KEEP,
            StencilFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        };
        GraphicsState {
            blend: D3D12_BLEND_DESC {
                RenderTarget: [target; 8],
                ..Default::default()
            },
            sample_mask: u32::MAX,
            rasterizer: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_BACK,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            depth: D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
                DepthFunc: D3D12_COMPARISON_FUNC_LESS,
                StencilReadMask: 0xff,
                StencilWriteMask: 0xff,
                FrontFace: keep,
                BackFace: keep,
                ..Default::default()
            },
            depth_bounds: false,
            inputs: Vec::new(),
            names: Vec::new(),
            strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_UNDEFINED,
            targets: D3D12_RT_FORMAT_ARRAY::default(),
            depth_format: DXGI_FORMAT_UNKNOWN,
            samples: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            dynamic_bias: false,
        }
    }
}

/// Whether `targets` are those of a scene draw that a frame without it does not miss for longer
/// than that ([`GraphicsState::draws_scene`]). What the title draws once and keeps (decoration
/// bakes, trails), light and reflection caches, sky, terrain, the mirrors, shadow maps, the
/// interface and the passes over the whole picture have others, and are waited for.
fn scene_targets(targets: &[DXGI_FORMAT], blended: bool) -> bool {
    const RGBA8: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;
    match targets {
        [DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, RGBA8, RGBA8, RGBA8, RGBA8 | DXGI_FORMAT_R16G16_FLOAT, RGBA8] => true,
        [DXGI_FORMAT_R16G16B16A16_FLOAT] => blended,
        [DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8_UNORM] => true,
        _ => false,
    }
}

/// Integer render target formats: D3D12 cannot blend into them.
fn integer_format(f: DXGI_FORMAT) -> bool {
    matches!(
        f,
        DXGI_FORMAT_R32G32B32A32_UINT
            | DXGI_FORMAT_R32G32B32A32_SINT
            | DXGI_FORMAT_R32G32B32_UINT
            | DXGI_FORMAT_R32G32B32_SINT
            | DXGI_FORMAT_R16G16B16A16_UINT
            | DXGI_FORMAT_R16G16B16A16_SINT
            | DXGI_FORMAT_R32G32_UINT
            | DXGI_FORMAT_R32G32_SINT
            | DXGI_FORMAT_R10G10B10A2_UINT
            | DXGI_FORMAT_R8G8B8A8_UINT
            | DXGI_FORMAT_R8G8B8A8_SINT
            | DXGI_FORMAT_R16G16_UINT
            | DXGI_FORMAT_R16G16_SINT
            | DXGI_FORMAT_R32_UINT
            | DXGI_FORMAT_R32_SINT
            | DXGI_FORMAT_R8G8_UINT
            | DXGI_FORMAT_R8G8_SINT
            | DXGI_FORMAT_R16_UINT
            | DXGI_FORMAT_R16_SINT
            | DXGI_FORMAT_R8_UINT
            | DXGI_FORMAT_R8_SINT
    )
}

/// The title's blend state as the host takes it: blending off on integer
/// render targets. The console ignores blending there, and titles leave it
/// on (the world sets it on an `R8_UINT` target), but D3D12 does not allow
/// it: vkd3d-proton refuses such a pipeline with `E_INVALIDARG` ("using
/// integer format is not supported"), and its draws are lost. With one
/// description for every target, each target gets its own copy so the
/// others keep theirs.
fn host_blend(blend: &D3D12_BLEND_DESC, targets: &D3D12_RT_FORMAT_ARRAY) -> D3D12_BLEND_DESC {
    let count = (targets.NumRenderTargets as usize).min(8);
    let per_target = blend.IndependentBlendEnable.as_bool();
    let blends = |i: usize| {
        blend.RenderTarget[if per_target { i } else { 0 }]
            .BlendEnable
            .as_bool()
    };
    if !(0..count).any(|i| integer_format(targets.RTFormats[i]) && blends(i)) {
        return *blend;
    }
    let mut host = *blend;
    if !per_target {
        host.IndependentBlendEnable = true.into();
        host.RenderTarget = [blend.RenderTarget[0]; 8];
    }
    for i in 0..count {
        if integer_format(targets.RTFormats[i]) {
            host.RenderTarget[i].BlendEnable = false.into();
        }
    }
    host
}

/// The mesh program of cables and power lines (`MSNC_VS_Cable`). The title asks for conservative
/// rasterization in a pipeline of it.
const CABLE_MESH: &str = "38ad582f523fd7cf";

fn cable_asked() -> crate::caps::Switch {
    static ASKED: std::sync::OnceLock<crate::caps::Switch> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| crate::caps::Switch::from_env_or("LARP_CABLE_CONSERVATIVE", crate::caps::Switch::Auto))
}

/// The switches that change a host description made here, as they are in effect: part of what the
/// list of made pipelines is good for (`super::madelist`). A new one that does belongs here, one
/// that does not stays out: the layer's own passes are in no list, and a replacement left out is
/// told by the replacements' digest.
pub(super) fn name_settings() -> String {
    name_settings_with(super::dynbias::on())
}

fn name_settings_with(cascades_share: bool) -> String {
    // (the translator's parts that are on: the global key does not have them)
    let parts: String = larp_shader::emit::parts::on().iter().map(|(switch, _)| format!("{switch}, ")).collect();
    parts + &format!(
        "constants first {}, unused stages denied {}, cables {:?}, records' barycentrics {}, records indexed {}, \
         unread outputs left out {}, shadow cascades' bias at the bind {cascades_share}",
        constants_first(true),
        deny_unused_stages(true),
        cable_asked(),
        records_barycentrics(),
        crate::meshrecords::indexed_on(),
        super::readoutputs::on()
    )
}

/// Whether the pipelines of mesh program `hash` are made without conservative rasterization: the
/// cables' on an RX 7000 card. Other projects saw such cards hang in their draws, and no more with
/// this one flag off; we have not seen it. `asked`, `LARP_CABLE_CONSERVATIVE`: `1` keeps what
/// the title asks for, `0` leaves it out on any card.
fn cable_flag_off(asked: crate::caps::Switch, hash: &str, card: Option<crate::amdgen::AmdGen>) -> bool {
    use crate::caps::Switch;
    let off = match asked {
        Switch::Auto => card == Some(crate::amdgen::AmdGen::Rdna3),
        Switch::On => false,
        Switch::Off => true,
    };
    off && hash.eq_ignore_ascii_case(CABLE_MESH)
}

// SAFETY: its pointers are those of `inputs` into the text of its own `names`; nothing changes a
// record that is shared.
unsafe impl Send for GraphicsState {}
// SAFETY: as above.
unsafe impl Sync for GraphicsState {}

/// The records of [`one_state`] by their content.
type States = std::collections::HashMap<Vec<u32>, std::sync::Arc<GraphicsState>>;
static STATES: std::sync::Mutex<Option<States>> = std::sync::Mutex::new(None);
/// How often [`one_state`] was asked.
static STATES_ASKED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The one record with `state`'s content, kept for the run. The title makes some 96,000 pipelines
/// of about 1,600 different states, and a record takes over 500 bytes.
pub(super) fn one_state(mut state: Box<GraphicsState>) -> std::sync::Arc<GraphicsState> {
    STATES_ASKED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let content = state.content();
    let mut states = STATES.lock().unwrap_or_else(|e| e.into_inner());
    states.get_or_insert_default().entry(content).or_insert_with(|| std::sync::Arc::from(state)).clone()
}

/// The records [`one_state`] keeps, and how often it was asked.
pub(super) fn states() -> (usize, u64) {
    let states = STATES.lock().unwrap_or_else(|e| e.into_inner());
    (states.as_ref().map_or(0, |s| s.len()), STATES_ASKED.load(std::sync::atomic::Ordering::Relaxed))
}

impl GraphicsState {
    /// All it holds, as numbers: equal for equal states only.
    fn content(&mut self) -> Vec<u32> {
        let mut all = Vec::with_capacity(160);
        self.each_field(|n| all.push(*n));
        // (Not among those fields: with its bias taken out a shadow cascade's state is as that of a
        // pipeline with none, but for this.)
        all.push(u32::from(self.dynamic_bias));
        for (e, name) in self.inputs.iter().zip(&self.names) {
            // Every field is named, so that a new one does not build before it is here.
            let D3D12_INPUT_ELEMENT_DESC {
                SemanticName: _,
                SemanticIndex,
                Format,
                InputSlot,
                AlignedByteOffset,
                InputSlotClass,
                InstanceDataStepRate,
            } = *e;
            let name = name.as_bytes();
            all.extend([SemanticIndex, Format.0 as u32, InputSlot, AlignedByteOffset, InputSlotClass.0 as u32]);
            all.extend([InstanceDataStepRate, name.len() as u32]);
            all.extend(name.iter().map(|&b| u32::from(b)));
        }
        all
    }

    /// Takes in one subobject of a stream: its type, then its data at +4
    /// (+8 for those holding pointers). Whether it took anything from it.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`.
    pub(crate) unsafe fn read(&mut self, kind: u32, at: *const u8) -> bool {
        // SAFETY: the caller passes a whole subobject.
        unsafe {
            let data = at.add(4);
            match kind {
                8 => self.blend = data.cast::<D3D12_BLEND_DESC>().read_unaligned(),
                9 => self.sample_mask = data.cast::<u32>().read_unaligned(),
                10 => self.rasterizer = data.cast::<D3D12_RASTERIZER_DESC>().read_unaligned(),
                11 => {
                    self.depth = data.cast::<D3D12_DEPTH_STENCIL_DESC>().read_unaligned();
                    self.depth_bounds = false;
                }
                21 => {
                    let d = data.cast::<D3D12_DEPTH_STENCIL_DESC1>().read_unaligned();
                    self.depth_bounds = d.DepthBoundsTestEnable.as_bool();
                    self.depth = D3D12_DEPTH_STENCIL_DESC {
                        DepthEnable: d.DepthEnable,
                        DepthWriteMask: d.DepthWriteMask,
                        DepthFunc: d.DepthFunc,
                        StencilEnable: d.StencilEnable,
                        StencilReadMask: d.StencilReadMask,
                        StencilWriteMask: d.StencilWriteMask,
                        FrontFace: d.FrontFace,
                        BackFace: d.BackFace,
                    };
                }
                12 => {
                    let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                    if layout.pInputElementDescs.is_null() {
                        return false;
                    }
                    let elements = std::slice::from_raw_parts(
                        layout.pInputElementDescs,
                        layout.NumElements as usize,
                    );
                    self.names = elements
                        .iter()
                        .map(|e| CStr::from_ptr(e.SemanticName.0.cast()).to_owned())
                        .collect();
                    self.inputs = elements
                        .iter()
                        .zip(&self.names)
                        .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
                            SemanticName: PCSTR(name.as_ptr().cast()),
                            Format: DXGI_FORMAT(
                                crate::resource::pc_format(e.Format.0 as u32) as i32
                            ),
                            ..*e
                        })
                        .collect();
                }
                13 => {
                    self.strip_cut =
                        D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(data.cast::<i32>().read_unaligned())
                }
                14 => {
                    self.topology =
                        D3D12_PRIMITIVE_TOPOLOGY_TYPE(data.cast::<i32>().read_unaligned())
                }
                15 => {
                    self.targets = data.cast::<D3D12_RT_FORMAT_ARRAY>().read_unaligned();
                    for f in &mut self.targets.RTFormats {
                        f.0 = crate::resource::target_format(crate::resource::pc_format(
                            f.0 as u32,
                        )) as i32;
                    }
                }
                16 => {
                    let f = data.cast::<u32>().read_unaligned();
                    self.depth_format = DXGI_FORMAT(crate::resource::pc_format(f) as i32);
                }
                17 => self.samples = data.cast::<DXGI_SAMPLE_DESC>().read_unaligned(),
                _ => return false,
            }
        }
        true
    }

    /// Everything the state holds, as text: part of a pipeline's name in
    /// its blob on disk and of the key a title pipeline has across runs.
    pub(crate) fn describe(&self) -> String {
        let (before, after) = self.describe_around();
        format!("{before}{:?}{after}", self.rasterizer)
    }

    /// [`GraphicsState::describe`] before and after the rasterizer's part.
    fn describe_around(&self) -> (String, String) {
        // Every field is named here, so that a new one does not build before it is in the text: the
        // text is part of the pipeline's name, and pipelines of one name are one object
        // (`super::live`) and one file. One left out would draw with another's state, unsaid. The
        // same goes for whatever the host is told beside this state (`super::blobs::name`).
        let GraphicsState {
            blend,
            sample_mask,
            rasterizer: _, // (the caller's)
            depth,
            depth_bounds,
            inputs,
            names,
            strip_cut,
            topology,
            targets,
            depth_format,
            samples,
            dynamic_bias,
        } = self;
        let inputs: Vec<String> = inputs
            .iter()
            .zip(names)
            .map(|(e, name)| {
                format!(
                    "{name:?} {} {} {} {} {} {}",
                    e.SemanticIndex, e.Format.0, e.InputSlot, e.AlignedByteOffset, e.InputSlotClass.0, e.InstanceDataStepRate
                )
            })
            .collect();
        let bounds = if *depth_bounds { " depth-bounds" } else { "" };
        let bias = if *dynamic_bias { " dynamic-depth-bias" } else { "" };
        let after = format!(
            " {depth:?}{bounds} {inputs:?} {} {} {targets:?} {} {samples:?}{bias}",
            strip_cut.0, topology.0, depth_format.0,
        );
        (format!("{blend:?} {sample_mask} "), after)
    }

    /// Whether the depth bias is set on the list ([`GraphicsState::fold`]).
    pub(super) fn dynamic_bias(&self) -> bool {
        self.dynamic_bias
    }

    /// Whether [`GraphicsState::fold`] takes something out of it.
    pub(super) fn folds(&self) -> bool {
        DepthBias::folds(&self.rasterizer, self.depth_format).is_some()
    }

    /// Takes the depth bias of a sun's shadow cascade out of it, to be set on the list: it is the
    /// state of the pipeline all of them share then (`super::dynbias`). `None`: left as it is.
    pub(super) fn fold(&mut self) -> Option<DepthBias> {
        let bias = DepthBias::folds(&self.rasterizer, self.depth_format)?;
        self.rasterizer.DepthBiasClamp = 0.0;
        self.rasterizer.SlopeScaledDepthBias = 0.0;
        self.dynamic_bias = true;
        Some(bias)
    }

    /// The title's own state that [`GraphicsState::fold`] made this and `bias` of.
    pub(super) fn unfolded(&self, bias: DepthBias) -> GraphicsState {
        let mut state = self.patched(&[]);
        bias.put(&mut state.rasterizer);
        state.dynamic_bias = false;
        state
    }

    /// [`GraphicsState::describe`] of [`GraphicsState::unfolded`] with each of `biases`.
    pub(super) fn unfolded_texts(&self, biases: &[DepthBias]) -> Vec<String> {
        let Some(&first) = biases.first() else { return Vec::new() };
        let mut state = self.unfolded(first);
        let (before, after) = state.describe_around();
        let text = |&bias: &DepthBias| {
            bias.put(&mut state.rasterizer);
            format!("{before}{:?}{after}", state.rasterizer)
        };
        biases.iter().map(text).collect()
    }

    /// The host description of a vertex pipeline with it (`gs`: a geometry stage of ours).
    fn host_desc(&self, root: &ID3D12RootSignature, [vs, ps, gs]: [D3D12_SHADER_BYTECODE; 3], sample_mask: u32) -> D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed pointer the description never releases.
            pRootSignature: unsafe { std::mem::transmute_copy(root) },
            VS: vs,
            PS: ps,
            GS: gs,
            BlendState: host_blend(&self.blend, &self.targets),
            SampleMask: sample_mask,
            RasterizerState: self.rasterizer,
            DepthStencilState: self.depth,
            InputLayout: D3D12_INPUT_LAYOUT_DESC {
                pInputElementDescs: self.inputs.as_ptr(),
                NumElements: self.inputs.len() as u32,
            },
            IBStripCutValue: self.strip_cut,
            // The console's rectangle and quad types draw as triangles on
            // the host (see `draw`).
            PrimitiveTopologyType: match self.topology.0 {
                RECTANGLES | QUADS => D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                _ => self.topology,
            },
            NumRenderTargets: self.targets.NumRenderTargets,
            RTVFormats: self.targets.RTFormats,
            DSVFormat: self.depth_format,
            SampleDesc: self.samples,
            Flags: self.flags(),
            ..Default::default()
        }
    }

    /// The flags the host makes a pipeline with it with.
    fn flags(&self) -> D3D12_PIPELINE_STATE_FLAGS {
        if self.dynamic_bias { super::dynbias::FLAG } else { D3D12_PIPELINE_STATE_FLAG_NONE }
    }

    /// The targets it draws to, as text: their formats and the depth
    /// format (`make::listed`'s choice of quad mask variants).
    pub(crate) fn target_set(&self) -> String {
        format!("{:?} {}", self.targets, self.depth_format.0)
    }

    #[cfg(test)]
    pub(super) fn of_the_gbuffer() -> GraphicsState {
        let mut state = GraphicsState { depth_format: DXGI_FORMAT_D32_FLOAT, ..Default::default() };
        state.depth.DepthEnable = true.into();
        state.targets.NumRenderTargets = 6;
        state.targets.RTFormats = [29, 28, 28, 28, 34, 28, 0, 0].map(DXGI_FORMAT);
        state
    }

    /// Blended draws with depth to targets of these formats.
    #[cfg(test)]
    pub(super) fn to_targets(formats: &[i32]) -> GraphicsState {
        let mut state = Self::of_the_gbuffer();
        state.targets = D3D12_RT_FORMAT_ARRAY { NumRenderTargets: formats.len() as u32, ..Default::default() };
        for (to, &f) in state.targets.RTFormats.iter_mut().zip(formats) {
            *to = DXGI_FORMAT(f);
        }
        state.blend.RenderTarget[0].BlendEnable = true.into();
        state
    }

    /// Each of its fields but the vertex input's, as a number, in a fixed order: `f` may change it.
    /// ([`GraphicsState::patched`] and the table for `tools/shipped_pipelines.py` count by it.)
    fn each_field(&mut self, mut f: impl FnMut(&mut u32)) {
        macro_rules! fields {
            ($($field:expr => $kind:ty),* $(,)?) => {
                $({
                    let mut n = $field as u32;
                    f(&mut n);
                    $field = n as $kind;
                })*
            };
        }
        let blend = &mut self.blend;
        fields!(blend.AlphaToCoverageEnable.0 => i32, blend.IndependentBlendEnable.0 => i32);
        for t in &mut blend.RenderTarget {
            fields!(
                t.BlendEnable.0 => i32, t.LogicOpEnable.0 => i32, t.SrcBlend.0 => i32, t.DestBlend.0 => i32,
                t.BlendOp.0 => i32, t.SrcBlendAlpha.0 => i32, t.DestBlendAlpha.0 => i32, t.BlendOpAlpha.0 => i32,
                t.LogicOp.0 => i32, t.RenderTargetWriteMask => u8,
            );
        }
        fields!(self.sample_mask => u32);
        let r = &mut self.rasterizer;
        fields!(r.FillMode.0 => i32, r.CullMode.0 => i32, r.FrontCounterClockwise.0 => i32, r.DepthBias => i32);
        for bias in [&mut r.DepthBiasClamp, &mut r.SlopeScaledDepthBias] {
            let mut n = bias.to_bits();
            f(&mut n);
            *bias = f32::from_bits(n);
        }
        fields!(
            r.DepthClipEnable.0 => i32, r.MultisampleEnable.0 => i32, r.AntialiasedLineEnable.0 => i32,
            r.ForcedSampleCount => u32, r.ConservativeRaster.0 => i32,
        );
        let d = &mut self.depth;
        fields!(
            d.DepthEnable.0 => i32, d.DepthWriteMask.0 => i32, d.DepthFunc.0 => i32, d.StencilEnable.0 => i32,
            d.StencilReadMask => u8, d.StencilWriteMask => u8,
        );
        for face in [&mut d.FrontFace, &mut d.BackFace] {
            fields!(
                face.StencilFailOp.0 => i32, face.StencilDepthFailOp.0 => i32, face.StencilPassOp.0 => i32,
                face.StencilFunc.0 => i32,
            );
        }
        let mut bounds = u32::from(self.depth_bounds);
        f(&mut bounds);
        self.depth_bounds = bounds != 0;
        fields!(self.strip_cut.0 => i32, self.topology.0 => i32);
        for format in &mut self.targets.RTFormats {
            fields!(format.0 => i32);
        }
        fields!(
            self.targets.NumRenderTargets => u32, self.depth_format.0 => i32, self.samples.Count => u32,
            self.samples.Quality => u32,
        );
    }

    /// Another state of the title's: this one with some fields changed, by their place
    /// ([`GraphicsState::each_field`]).
    pub(super) fn patched(&self, changes: &[(u8, u32)]) -> GraphicsState {
        let names = self.names.clone();
        let inputs = self.inputs.iter().zip(&names);
        let inputs = inputs.map(|(e, name)| D3D12_INPUT_ELEMENT_DESC { SemanticName: PCSTR(name.as_ptr().cast()), ..*e }).collect();
        let mut state = GraphicsState { names, inputs, ..*self };
        let mut at = 0u8;
        state.each_field(|n| {
            if let Some(&(_, to)) = changes.iter().find(|c| c.0 == at) {
                *n = to;
            }
            at += 1;
        });
        state
    }

    /// Its fields as [`GraphicsState::each_field`] counts them, then the vertex input.
    #[cfg(test)]
    pub(super) fn fields(&self) -> String {
        let mut fields = Vec::new();
        self.patched(&[]).each_field(|n| fields.push(n.to_string()));
        let of = |(e, name): (&D3D12_INPUT_ELEMENT_DESC, &CString)| {
            format!("{name:?}{}/{}/{}/{}", e.SemanticIndex, e.Format.0, e.InputSlot, e.AlignedByteOffset)
        };
        let input: String = self.inputs.iter().zip(&self.names).map(of).collect();
        format!("{};{}", fields.join(","), &blake3::hash(input.as_bytes()).to_hex()[..16])
    }

    /// This state without conservative rasterization, or `None` if it does not ask for it.
    fn without_conservative(&self) -> Option<GraphicsState> {
        (self.rasterizer.ConservativeRaster == D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON).then(|| {
            let mut state = self.patched(&[]);
            state.rasterizer.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_OFF;
            state
        })
    }

    /// Whether it draws to the scene's own targets, which every frame clears and draws again,
    /// with the scene's depth: the G-buffer, the alpha prepass, or blended over the lit scene
    /// (glass, particles).
    pub(super) fn draws_scene(&self) -> bool {
        let targets = &self.targets.RTFormats[..(self.targets.NumRenderTargets as usize).min(8)];
        let blended = self.blend.RenderTarget[0].BlendEnable.as_bool();
        self.depth.DepthEnable.as_bool() && self.depth_format != DXGI_FORMAT_UNKNOWN && scene_targets(targets, blended)
    }

    fn depth1(&self) -> D3D12_DEPTH_STENCIL_DESC1 {
        let d = &self.depth;
        D3D12_DEPTH_STENCIL_DESC1 {
            DepthEnable: d.DepthEnable,
            DepthWriteMask: d.DepthWriteMask,
            DepthFunc: d.DepthFunc,
            StencilEnable: d.StencilEnable,
            StencilReadMask: d.StencilReadMask,
            StencilWriteMask: d.StencilWriteMask,
            FrontFace: d.FrontFace,
            BackFace: d.BackFace,
            DepthBoundsTestEnable: self.depth_bounds.into(),
        }
    }

    /// The state of the draw that reads a mesh pipeline's records ([`MeshRecords`]): this
    /// one's, with no vertex input and a triangle list.
    fn for_records(&self) -> GraphicsState {
        GraphicsState {
            blend: self.blend,
            sample_mask: self.sample_mask,
            rasterizer: self.rasterizer,
            depth: self.depth,
            depth_bounds: self.depth_bounds,
            inputs: Vec::new(),
            names: Vec::new(),
            strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            targets: self.targets,
            depth_format: self.depth_format,
            samples: self.samples,
            dynamic_bias: self.dynamic_bias,
        }
    }

    /// The vertex buffer slots the input layout reads.
    fn slots(&self) -> u32 {
        self.inputs
            .iter()
            .fold(0, |m, e| m | 1 << e.InputSlot.min(31))
    }

    /// The input elements with their byte offsets worked out.
    fn elements(&self) -> Vec<Input> {
        let mut next = [0u32; 32];
        self.inputs
            .iter()
            .map(|e| {
                let slot = e.InputSlot.min(31) as usize;
                let format = e.Format.0 as u32;
                let offset = if e.AlignedByteOffset == D3D12_APPEND_ALIGNED_ELEMENT {
                    next[slot]
                } else {
                    e.AlignedByteOffset
                };
                let bytes = crate::resource::element(format).map_or(0, |(b, _)| b as u32);
                next[slot] = offset + bytes;
                Input {
                    slot: slot as u32,
                    offset,
                    format,
                    per_instance: e.InputSlotClass == D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA,
                }
            })
            .collect()
    }
}

/// One input element: vertex buffer slot, byte offset, format.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Input {
    pub(crate) slot: u32,
    pub(crate) offset: u32,
    pub(crate) format: u32,
    pub(crate) per_instance: bool,
}

/// The console's own primitive topology types.
const RECTANGLES: i32 = 19;
const QUADS: i32 = 32;

/// One stage of a host pipeline and where its bindings go.
pub(crate) struct Stage {
    pub(crate) shader: Arc<Shader>,
    /// The root parameter of its user data, and its size in dwords.
    pub(crate) user_data: Option<(u32, u32)>,
    /// Root parameters of its root views: (title root parameter, ours).
    pub(crate) root_cbvs: Vec<(u8, u32)>,
    pub(crate) root_srvs: Vec<(u8, u32)>,
    /// Root UAVs: one-view tables.
    pub(crate) root_uavs: Vec<(u8, u32)>,
    /// The program walks structures by the sites table
    /// (`larp_shader::emit::sites::listed`) and binds no host structure
    /// view: what `crate::rt::walks_bound` is told of at each bind.
    pub(crate) walks_listed: bool,
    /// Its replacement picks structures from the view heap
    /// (`crate::shader_replace::heap_structures`): each bind keeps what the
    /// heap's structure slots show (`crate::rt::heap_structures`).
    pub(crate) heap_structures: bool,
    /// The stage runs its program's quad mask variant (`Shader::quad_translated`).
    pub(crate) quad: bool,
    /// What a bind reads of the stage's program ([`Plan`]).
    pub(crate) plan: Plan,
}

/// What a bind of a stage reads of its program alone, laid out once when
/// the host pipeline is made (`crate::draw`'s `bind` and `table_lists`).
pub(crate) struct Plan {
    /// It reads its view tables through lists (`t<SLOT_TABLES>`).
    pub(crate) lists: bool,
    /// It reads title memory by address (`t<SLOT_MEMORY>`); it traces a
    /// host structure (a structure view's root SRV).
    pub(crate) memory: bool,
    pub(crate) structures: bool,
    /// The root SRV slots whose raw view's early bytes the shader adds
    /// (`USER_VIEW_BIAS`), one bit per slot.
    pub(crate) biased: [u64; 4],
    /// The user-data entry that holds structure view k's title address:
    /// (root parameter, dword).
    pub(crate) structure_user: [Option<(u8, u32)>; larp_shader::emit::sites::RTAS_VIEWS as usize],
    /// The used-resource entries read through tables.
    pub(crate) table_used: Vec<larp_shader::UsedResource>,
    /// The tables whose user-data dword the stage reads or whose entries it
    /// names, by root parameter in order.
    pub(crate) tables: Vec<TablePlan>,
    /// The tables' metadata a bind reads together, in three blocks of the plan's own that the
    /// tables' [`Span`]s index: the kinds of the entries they name; the bits of the entries
    /// named and taken as a slot alone; the entries and dwords halves move through.
    kinds: Box<[Option<larp_shader::ResourceType>]>,
    bits: Box<[u64]>,
    small: Box<[u32]>,
    /// Its user-data dwords as a bind writes them, in the program's order ([`UserWord`]).
    pub(crate) user: Vec<UserWord>,
    /// It is the title's exposure program (`crate::exposure::CALCULATE`), whose constants a bind
    /// looks at.
    pub(crate) exposure: bool,
}

/// A user-data dword of a stage, as a bind writes it (`crate::draw`'s `bind`), laid out once
/// from the program's user data ([`user_words`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UserWord {
    /// The early bytes of root SRV `slot`'s raw view (`USER_VIEW_BIAS`).
    Bias { index: u32, slot: u8 },
    /// The bytes behind root SRV `slot`'s address (`USER_VIEW_END`); `biased`: the program adds
    /// the view's early bytes (its [`UserWord::Bias`]).
    End { index: u32, slot: u8, biased: bool },
    /// A word of ours (`RootType::Other(kind)`).
    Host { index: u32, kind: u32, slot: u8, dword: u32 },
    /// A table's dword: its list's offset where the bind made one, else the title's value.
    Table { index: u32, slot: u8, dword: u32 },
    /// The title's value at the root parameter, of that kind, dword.
    Value { index: u32, slot: u8, root: larp_shader::RootType, dword: u32 },
}

/// [`Plan::user`] of a program's user data.
pub(crate) fn user_words(user_data: &[larp_shader::emit::UserData]) -> Vec<UserWord> {
    use larp_shader::RootType;
    use larp_shader::emit::UserData;
    user_data
        .iter()
        .map(|u| match u.root {
            RootType::Other(larp_shader::emit::USER_VIEW_BIAS) => UserWord::Bias { index: u.index, slot: u.slot },
            RootType::Other(larp_shader::emit::USER_VIEW_END) => {
                let bias = |b: &UserData| b.slot == u.slot && b.root == RootType::Other(larp_shader::emit::USER_VIEW_BIAS);
                UserWord::End { index: u.index, slot: u.slot, biased: user_data.iter().any(bias) }
            }
            RootType::Other(kind) => UserWord::Host { index: u.index, kind, slot: u.slot, dword: u.dword },
            RootType::Table => UserWord::Table { index: u.index, slot: u.slot, dword: u.dword },
            root => UserWord::Value { index: u.index, slot: u.slot, root, dword: u.dword },
        })
        .collect()
}

/// A run of one of a [`Plan`]'s blocks.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Span {
    at: u32,
    len: u32,
}

impl Span {
    fn range(self) -> std::ops::Range<usize> {
        self.at as usize..(self.at + self.len) as usize
    }
}

/// `items` put at the end of `block`: their run.
fn push_span<T: Copy>(block: &mut Vec<T>, items: &[T]) -> Span {
    let at = block.len() as u32;
    block.extend_from_slice(items);
    Span { at, len: items.len() as u32 }
}

/// One table of a [`Plan`]. Its metadata a bind reads with the others' lies in the plan's
/// blocks ([`Plan::named`], [`Plan::named_bits`], [`Plan::slot_bits`], [`Plan::halves`],
/// [`Plan::half_dwords`]); what it reads off the list path or with a root constant's pick
/// (`used`, `indexed`) is its own.
pub(crate) struct TablePlan {
    pub(crate) slot: u8,
    /// Its used-resource entries.
    pub(crate) used: Vec<larp_shader::UsedResource>,
    /// The kind the stage names entry k as (its first used-resource entry
    /// there), for k up to the highest entry it names.
    named: Span,
    /// The entries it names, a bit each (entry k: bit k % 64 of word
    /// k / 64): what a bind tests a list's owed entries against.
    named_bits: Span,
    /// The entries it names as unordered access views (it may write them), a bit each.
    write_bits: Span,
    /// The views it picks by a root constant (`root_indexed_views`).
    pub(crate) indexed: Vec<larp_shader::resource::RootIndexedView>,
    /// The entries the shader moves halves through (`half_views`), in order,
    /// each once; and their dwords as the shader gives them.
    halves: Span,
    half_dwords: Span,
    /// The entries whose dword the shader takes as a view's slot alone
    /// (`slot_views`), as bits (entry k is bit k % 64 of word k / 64);
    /// `every_slot`: every entry of the table. At the others a buffer
    /// view's bytes may be named by their place.
    slot_bits: Span,
    pub(crate) every_slot: bool,
    /// Laid out once: the entries a bind reads beside those it names are `halves` alone (no
    /// view picked by a root constant, none past the most a list holds); some entry's dword is
    /// taken as a slot alone (`slot_bits` not all clear).
    pub(crate) fixed_picks: bool,
    pub(crate) slot_alone: bool,
    /// The constant views in the table the shader reads (`constant_reads`):
    /// dword of the view, end of its reads at fixed offsets, reads at
    /// computed ones. Diagnostics builds.
    #[cfg(feature = "diagnostics")]
    pub(crate) constant_reads: Vec<(u32, u32, u32)>,
}

impl Plan {
    /// The plan of a program that reads entries `named` of the table at root parameter 0 through lists.
    #[cfg(test)]
    pub(crate) fn of_table(named: &[(u32, larp_shader::ResourceType)]) -> Plan {
        let used = named.iter().map(|&(k, kind)| larp_shader::UsedResource {
            kind,
            root: larp_shader::RootType::Table,
            table_offset_dwords: 8 * k,
            lower_bound: 0,
            stride: 0,
            dwords: 8,
            user_data: 0,
            slot: 0,
        });
        let shader = own_pixel(&[]);
        let empty = shader.translated.get().and_then(Option::as_ref).expect("translated");
        Plan::of(&Translated { code: super::kept::Code::fixed(Vec::new()), host: empty.host.clone(), used: used.collect(), ..*empty })
    }

    fn of(t: &Translated) -> Plan {
        use larp_shader::RootType;
        use larp_shader::emit::{SLOT_MEMORY, SLOT_TABLES, USER_VIEW_BIAS, sites};
        let host = &t.host;
        let mut biased = [0u64; 4];
        for u in host.user_data.iter().filter(|u| u.root == RootType::Other(USER_VIEW_BIAS)) {
            biased[usize::from(u.slot / 64)] |= 1 << (u.slot % 64);
        }
        let mut structure_user = [None; sites::RTAS_VIEWS as usize];
        for (k, user) in structure_user.iter_mut().enumerate() {
            *user = host
                .user_data
                .iter()
                .find(|u| u.root == RootType::Other(sites::USER_RTAS + k as u32))
                .map(|u| (u.slot, u.dword));
        }
        let table_used: Vec<_> = t.used.iter().filter(|u| u.root == RootType::Table).copied().collect();
        let mut slots: Vec<u8> = host
            .user_data
            .iter()
            .filter(|u| u.root == RootType::Table)
            .map(|u| u.slot)
            .chain(table_used.iter().map(|u| u.slot))
            .collect();
        slots.sort_unstable();
        slots.dedup();
        let (mut kinds, mut bits, mut small) = (Vec::new(), Vec::new(), Vec::new());
        let tables = slots
            .into_iter()
            .map(|slot| {
                let used: Vec<_> = table_used.iter().filter(|u| u.slot == slot).copied().collect();
                let mut named = Vec::new();
                for u in &used {
                    let k = (u.table_offset_dwords / 8) as usize;
                    if named.len() <= k {
                        named.resize(k + 1, None);
                    }
                    named[k].get_or_insert(u.kind);
                }
                let mut named_bits = vec![0u64; named.len().div_ceil(64)];
                for (k, _) in named.iter().enumerate().filter(|(_, kind)| kind.is_some()) {
                    named_bits[k / 64] |= 1 << (k % 64);
                }
                let mut write_bits = vec![0u64; named_bits.len()];
                for u in used.iter().filter(|u| u.kind == larp_shader::ResourceType::Uav) {
                    let k = (u.table_offset_dwords / 8) as usize;
                    write_bits[k / 64] |= 1 << (k % 64);
                }
                let half_dwords: Vec<u32> = host.half_views.iter().filter(|h| h.0 == slot).map(|h| h.1).collect();
                let mut halves: Vec<u32> = half_dwords.iter().map(|d| (d & !larp_shader::emit::BY_DWORDS) / 8).collect();
                halves.sort_unstable();
                halves.dedup();
                let indexed: Vec<_> = host.root_indexed_views.iter().filter(|v| v.table_slot == slot).copied().collect();
                let slot_bits = {
                    let mut bits = Vec::new();
                    for v in host.slot_views.iter().filter(|v| v.0 == slot && v.1 != larp_shader::emit::EVERY_ENTRY) {
                        let at = v.1 as usize / 64;
                        if bits.len() <= at {
                            bits.resize(at + 1, 0u64);
                        }
                        bits[at] |= 1 << (v.1 % 64);
                    }
                    bits
                };
                TablePlan {
                    slot,
                    used,
                    named: push_span(&mut kinds, &named),
                    named_bits: push_span(&mut bits, &named_bits),
                    write_bits: push_span(&mut bits, &write_bits),
                    fixed_picks: indexed.is_empty() && halves.last().is_none_or(|&k| k < crate::draw::LIST_MOST),
                    slot_alone: slot_bits.iter().any(|&w| w != 0),
                    indexed,
                    halves: push_span(&mut small, &halves),
                    half_dwords: push_span(&mut small, &half_dwords),
                    slot_bits: push_span(&mut bits, &slot_bits),
                    every_slot: host.slot_views.contains(&(slot, larp_shader::emit::EVERY_ENTRY)),
                    #[cfg(feature = "diagnostics")]
                    constant_reads: host
                        .constant_reads
                        .iter()
                        .filter(|r| r.0 == slot)
                        .map(|&(_, dword, end, computed)| (dword, end, computed))
                        .collect(),
                }
            })
            .collect();
        Plan {
            lists: host.root_srvs.contains(&SLOT_TABLES),
            memory: host.root_srvs.contains(&SLOT_MEMORY),
            structures: host.root_srvs.iter().any(|&s| sites::is_rtas_slot(s)),
            biased,
            structure_user,
            table_used,
            tables,
            kinds: kinds.into_boxed_slice(),
            bits: bits.into_boxed_slice(),
            small: small.into_boxed_slice(),
            user: user_words(&host.user_data),
            exposure: false,
        }
    }

    /// Table `t`'s kinds of the entries it names ([`TablePlan`]).
    pub(crate) fn named(&self, t: &TablePlan) -> &[Option<larp_shader::ResourceType>] {
        &self.kinds[t.named.range()]
    }

    /// Table `t`'s entries named, a bit each.
    pub(crate) fn named_bits(&self, t: &TablePlan) -> &[u64] {
        &self.bits[t.named_bits.range()]
    }

    /// Table `t`'s entries named as unordered access views, a bit each.
    pub(crate) fn write_bits(&self, t: &TablePlan) -> &[u64] {
        &self.bits[t.write_bits.range()]
    }

    /// Table `t`'s entries taken as a slot alone, a bit each.
    pub(crate) fn slot_bits(&self, t: &TablePlan) -> &[u64] {
        &self.bits[t.slot_bits.range()]
    }

    /// Table `t`'s entries halves move through, in order, each once.
    pub(crate) fn halves(&self, t: &TablePlan) -> &[u32] {
        &self.small[t.halves.range()]
    }

    /// Table `t`'s dwords halves move through, as the shader gives them.
    pub(crate) fn half_dwords(&self, t: &TablePlan) -> &[u32] {
        &self.small[t.half_dwords.range()]
    }

    /// Whether the shader adds the early bytes of root SRV `slot`'s raw view.
    pub(crate) fn biased(&self, slot: u8) -> bool {
        self.biased[usize::from(slot / 64)] & 1 << (slot % 64) != 0
    }
}

impl Stage {
    /// Whether a bind of the stage gives it nothing but the mesh records and their place
    /// (`crate::meshrecords`): no constant, view, table, sampler or structure of the title's, and no
    /// other word or view of ours.
    fn takes_records_alone(&self) -> bool {
        use larp_shader::emit::{SLOT_MESH_PLACE, SLOT_MESH_RECORDS};
        let plan = &self.plan;
        self.user_data.is_none()
            && self.root_cbvs.is_empty()
            && self.root_srvs.is_empty()
            && self.root_uavs.iter().all(|&(slot, _)| matches!(slot, SLOT_MESH_RECORDS | SLOT_MESH_PLACE))
            && !self.walks_listed
            && !self.heap_structures
            && !(plan.lists || plan.memory || plan.structures || plan.exposure)
            && plan.table_used.is_empty()
            && plan.tables.is_empty()
            && plan.user.is_empty()
    }

    pub(crate) fn translated(&self) -> &Translated {
        if self.quad { self.shader.quad_translated() } else { self.shader.translated() }
            .expect("host pipelines are made from translated shaders")
    }
}

pub(crate) struct HostPipeline {
    /// A compute pipeline (else graphics).
    pub(crate) compute: bool,
    /// A mesh pipeline (graphics without vertex input).
    pub(crate) mesh: bool,
    pub(crate) pso: ID3D12PipelineState,
    pub(crate) root: ID3D12RootSignature,
    /// Its hold on the two, which equal pipelines share (`super::live`).
    held: super::live::HeldPipeline,
    /// Vertex, then pixel stage, or the compute stage.
    pub(crate) stages: Vec<Stage>,
    /// Whether a bind of it may go the short way (`crate::draw`'s `builder`).
    pub(crate) short: std::sync::OnceLock<bool>,
    /// What a bind of it sends, laid out once (`crate::draw`'s `native`); none: it goes the long way.
    pub(crate) native: std::sync::OnceLock<Option<crate::draw::native::Layout>>,
    /// The vertex buffer slots it reads (bit per slot).
    pub(crate) slots: u32,
    pub(crate) inputs: Vec<Input>,
    /// Has the geometry stage that completes the console's rectangles
    /// (`larp_shader::emit::rect_list_gs`): its rectangle draws go out
    /// as the title gives them, three vertices a rectangle.
    pub(crate) rects: bool,
    /// Its shaders, for reports of slow submissions.
    pub(crate) name: &'static str,
    /// Its depth, stencil, cull and blend state in short, for the frame
    /// listing (empty for compute).
    #[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
    pub(crate) state: String,
    /// The title's sample count and sample mask for it (1 and all enabled for
    /// compute): what the quad sample mask is compared with
    /// (`crate::draw::State::quad_class`).
    pub(crate) samples: u32,
    pub(crate) sample_mask: u32,
    /// Its depth bias is set on the list after it, the title pipeline's own
    /// (`super::depth_bias`).
    pub(crate) dynamic_bias: bool,
    /// A quad mask variant (`super::quad_pipeline`) of a title pipeline with
    /// no pixel stage, which it was given (`super::quad_mask_stage`).
    pub(crate) quad_stage: bool,
    /// Shades a mirror's picture (`crate::screenprobes::mirrorroom`).
    pub(crate) mirror: bool,
    /// Its draws have a mark of their own for a lost card (`crate::indirect::skin_list_bound`).
    pub(crate) apart: bool,
    /// What the card's time spent in it goes under (`crate::cardzones::pipeline`): made at its
    /// first mark and kept for the run.
    pub(crate) card_name: std::sync::OnceLock<&'static str>,
    /// A mesh pipeline on a host without mesh shaders ([`MeshRecords`]): this pipeline draws the
    /// records (`mesh` true, our vertex shader and the title's pixel stage), the compute one
    /// writes them.
    pub(crate) records: Option<Box<MeshRecords>>,
}

/// A mesh pipeline run as records (`larp_shader::emit::mesh_records`): its mesh program as a
/// compute program whose groups each write a record of `record_bytes` into the records'
/// buffer (`crate::meshrecords`), then drawn as `corners` vertices an instance, one instance a
/// group, by the [`HostPipeline`] that holds it. The host's compute pipeline is one for all of
/// them with the same mesh code (`super::live`).
pub(crate) struct MeshRecords {
    pub(crate) cs: HostPipeline,
    pub(crate) record_bytes: u32,
    pub(crate) corners: u32,
    /// False with `LARP_SKINNED_RECORDS=compute` for a skinned mesh program: the compute pass
    /// runs, the draw of its records does not (`super::make::skinned_draw_skipped`).
    pub(crate) draw: bool,
    /// The compute pass also writes an index list (`larp_shader::emit::SLOT_MESH_INDICES`,
    /// `crate::meshrecords::indices`): bound for it, whatever the draw.
    pub(crate) writes_indices: bool,
    /// The draw reads that list: an indexed draw of `corners` indices a group, one instance
    /// (`larp_shader::emit::mesh_records_vs_indexed`); else `corners` vertices an instance, one
    /// instance a group.
    pub(crate) indexed: bool,
    /// Where the mesh says how many triangles its groups have, for a program that is known to have
    /// no more (`crate::pieces::fullest`).
    pub(crate) header: Option<super::fullest::Header>,
}

#[cfg(test)]
impl Stage {
    /// [`HostPipeline::for_test`]'s stage, of a program named by `code`.
    fn for_test(code: &[u8], root_uavs: &[(u8, u32)], constant: Option<u32>) -> Stage {
        let shader = own_pixel(code);
        let mut plan = Plan::of(shader.translated().unwrap());
        if constant.is_some() {
            plan.user = vec![UserWord::Value { index: 0, slot: 0, root: larp_shader::RootType::Constants, dword: 0 }];
        }
        Stage {
            shader,
            user_data: constant.map(|param| (param, 1)),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: root_uavs.to_vec(),
            walks_listed: false,
            heap_structures: false,
            quad: false,
            plan,
        }
    }
}

#[cfg(test)]
impl Stage {
    /// The stage of a program with the bindings of `host`: its root views at the parameters 0 and on, then its user data.
    pub(crate) fn of_host_for_test(host: larp_shader::emit::HostShader, stores: bool, stores_by_address: bool) -> Stage {
        let shader = own_pixel(b"a test's");
        let empty = shader.translated().unwrap();
        let translated = Translated { code: super::kept::Code::fixed(Vec::new()), host, used: Vec::new(), stores, stores_by_address, ..*empty };
        let plan = Plan::of(&translated);
        let host = &translated.host;
        let numbered = |slots: &[u8], first: usize| slots.iter().zip(first as u32..).map(|(&slot, param)| (slot, param)).collect::<Vec<_>>();
        let (srvs, uavs) = (numbered(&host.root_srvs, 0), numbered(&host.root_uavs, host.root_srvs.len()));
        let words = host.user_data.iter().map(|u| u.index + 1).max();
        Stage {
            user_data: words.map(|n| ((srvs.len() + uavs.len()) as u32, n)),
            root_cbvs: Vec::new(),
            root_srvs: srvs,
            root_uavs: uavs,
            walks_listed: false,
            heap_structures: false,
            quad: false,
            plan,
            shader: Arc::new(Shader {
                stage: "compute",
                hash: "a test's".to_owned(),
                container: super::kept::Container::new(&[]),
                name: std::sync::OnceLock::new(),
                translated: std::sync::OnceLock::from(Some(translated)),
                quad: std::sync::OnceLock::new(),
            }),
        }
    }

    /// The stage of a program that reads `used` of the title's tables, with the root views (slot, parameter) and the user
    /// data given: its parameter and dwords.
    pub(crate) fn of_tables_for_test(
        used: Vec<larp_shader::UsedResource>,
        root_srvs: Vec<(u8, u32)>,
        user_data: (Vec<larp_shader::emit::UserData>, u32, u32),
    ) -> Stage {
        let shader = own_pixel(b"a test's");
        let empty = shader.translated().unwrap();
        let host = larp_shader::emit::HostShader { root_srvs: root_srvs.iter().map(|v| v.0).collect(), user_data: user_data.0, ..empty.host.clone() };
        let translated = Translated { code: super::kept::Code::fixed(Vec::new()), host, used, ..*empty };
        Stage {
            user_data: (user_data.2 != 0).then_some((user_data.1, user_data.2)),
            root_cbvs: Vec::new(),
            root_srvs,
            root_uavs: Vec::new(),
            walks_listed: false,
            heap_structures: false,
            quad: false,
            plan: Plan::of(&translated),
            shader: Arc::new(Shader {
                stage: "pixel",
                hash: "a test's".to_owned(),
                container: super::kept::Container::new(&[]),
                name: std::sync::OnceLock::new(),
                translated: std::sync::OnceLock::from(Some(translated)),
                quad: std::sync::OnceLock::new(),
            }),
        }
    }

    /// The bindings of a program that has none.
    pub(crate) fn nothing_for_test() -> larp_shader::emit::HostShader {
        own_pixel(b"nothing").translated().unwrap().host.clone()
    }
}

#[test]
fn a_stage_that_takes_anything_of_the_titles_is_bound_in_full() {
    use larp_shader::emit::{SLOT_FAULTS, SLOT_MESH_INDICES, SLOT_MESH_PLACE, SLOT_MESH_RECORDS, SLOT_TABLES};
    let ours = || Stage::for_test(b"a stage", &[(SLOT_MESH_RECORDS, 0), (SLOT_MESH_PLACE, 1)], None);
    assert!(ours().takes_records_alone());
    assert!(!Stage::for_test(b"a stage", &[(SLOT_MESH_RECORDS, 0)], Some(1)).takes_records_alone(), "a constant");
    for slot in [0, SLOT_FAULTS, SLOT_MESH_INDICES] {
        let stage = Stage::for_test(b"a stage", &[(SLOT_MESH_RECORDS, 0), (slot, 1)], None);
        assert!(!stage.takes_records_alone(), "a root view written through, slot {slot}");
    }
    let table = |used: bool| {
        let mut plan = Plan::of(ours().translated());
        let entry = larp_shader::UsedResource {
            kind: larp_shader::ResourceType::Srv,
            root: larp_shader::RootType::Table,
            slot: 0,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 8,
            user_data: 0,
        };
        if used { plan.table_used = vec![entry] } else { plan.lists = true }
        plan
    };
    let changes: [(&str, fn(&mut Stage)); 8] = [
        ("constants", |s| s.root_cbvs = vec![(3, 2)]),
        ("a root view read", |s| s.root_srvs = vec![(3, 2)]),
        ("our table lists", |s| s.root_srvs = vec![(SLOT_TABLES, 2)]),
        ("structures", |s| s.walks_listed = true),
        ("structures of the heap", |s| s.heap_structures = true),
        ("title memory by address", |s| s.plan.memory = true),
        ("a structure view", |s| s.plan.structures = true),
        ("the exposure", |s| s.plan.exposure = true),
    ];
    for (what, change) in changes {
        let mut stage = ours();
        change(&mut stage);
        assert!(!stage.takes_records_alone(), "{what}");
    }
    for used in [false, true] {
        let stage = Stage { plan: table(used), ..ours() };
        assert!(!stage.takes_records_alone(), "a table");
    }
}

impl HostPipeline {
    /// Whether this draw of mesh records (`HostPipeline::records`) takes nothing of the title's but the
    /// pipeline itself: a depth-only one has our vertex shader alone, which reads the records.
    /// One with a pixel program that tests alpha reads the title's tables and is none.
    pub(crate) fn draws_records_alone(&self) -> bool {
        self.mesh && !self.compute && self.slots == 0 && self.stages.iter().all(Stage::takes_records_alone)
    }

    /// A pipeline of a test's own objects: its one stage takes the root views `root_uavs` (slot,
    /// parameter) and, with `constant`, one dword of the title's constants at root parameter 0, as
    /// parameter `constant`.
    #[cfg(test)]
    pub(crate) fn for_test(
        compute: bool,
        pso: &ID3D12PipelineState,
        root: &ID3D12RootSignature,
        root_uavs: &[(u8, u32)],
        constant: Option<u32>,
    ) -> HostPipeline {
        static MADE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let name = format!("a test's {}", MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let of = if compute { super::live::Of::Compute } else { super::live::Of::Draws };
        let held = super::live::pipeline(&name, of, root, || Ok(pso.clone())).unwrap();
        let stage = Stage::for_test(name.as_bytes(), root_uavs, constant);
        HostPipeline {
            compute,
            mesh: !compute,
            pso: held.0.clone(),
            root: held.1.clone(),
            held,
            stages: vec![stage],
            short: std::sync::OnceLock::new(),
            native: std::sync::OnceLock::new(),
            name: crate::listnames::kept(&name),
            slots: 0,
            inputs: Vec::new(),
            rects: false,
            state: String::new(),
            samples: 1,
            sample_mask: u32::MAX,
            dynamic_bias: false,
            quad_stage: false,
            mirror: false,
            apart: false,
            card_name: std::sync::OnceLock::new(),
            records: None,
        }
    }
}

/// A pixel program given as a DXIL container (`LARP_SKINNED_RECORDS=ps`), as a translated
/// shader that binds nothing; its quad mask variant is itself.
fn own_pixel(dxil: &[u8]) -> Arc<Shader> {
    let translated = || Translated {
        code: super::kept::Code::fixed(dxil.to_vec()),
        host: larp_shader::emit::HostShader {
            stage: larp_shader::HwStage::Ps,
            dxil: Vec::new(),
            user_data: Vec::new(),
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: Vec::new(),
            half_accesses: 0,
            lds_meetings: [0; 2],
            constant_reads: Vec::new(),
            slot_views: Vec::new(),
        },
        used: Vec::new(),
        stores: false,
        stores_by_address: false,
        stores_images: false,
        threads: None,
        replaced: false,
        records_keep: None,
    };
    let digest = larp_shader::emit::container_digest(dxil);
    Arc::new(Shader {
        stage: "pixel",
        // (not a program's hash: nothing is found by it)
        hash: format!("own-{:02x}{:02x}{:02x}{:02x}", digest[0], digest[1], digest[2], digest[3]),
        container: super::kept::Container::new(&[]),
        name: std::sync::OnceLock::new(),
        translated: std::sync::OnceLock::from(Some(translated())),
        quad: std::sync::OnceLock::from(Some(translated())),
    })
}

/// Logs a pipeline that gets no host pipeline, once per reason.
/// Whether mesh records are drawn with a pixel program that needs our barycentrics stage
/// (`larp_shader::emit::barycentrics_gs`): `LARP_RECORDS_BARYCENTRICS=0` (a test switch)
/// leaves those pipelines out, their draws dropped, as the host refused them for offline
/// translations that read the host's barycentrics. On an RX 5700 XT three runs lost the
/// device at such a draw (terrain's `43fc2af1f70920f1`, `d9fcb8a4425fc59b`; `b8df138593588098`).
fn records_barycentrics() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_RECORDS_BARYCENTRICS").is_ok_and(|v| v.trim() == "0"))
}

fn refuse(reason: &'static str, shaders: &[Arc<Shader>]) -> Option<HostPipeline> {
    static SEEN: std::sync::Mutex<Vec<&str>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&reason) {
        seen.push(reason);
        tracing::warn!(?shaders, "host pipeline: none for this pipeline, {reason}");
    }
    None
}

impl HostPipeline {
    /// The turn of its host object's first bind.
    #[inline]
    pub(crate) fn first_bind(&self) -> &super::live::FirstBind {
        self.held.first()
    }

    /// A host pipeline for vertex and pixel shaders with the graphics
    /// state `g`, or for one compute shader. With `quad`, the quad mask
    /// variant of the graphics one (`super::quad_pipeline`).
    pub(crate) fn new(shaders: &[Arc<Shader>], g: Option<&GraphicsState>, quad: bool) -> Option<HostPipeline> {
        // The host's own time in it (`super::make::host_time`): less the translations and the
        // host's creation calls this thread makes meanwhile.
        let began = std::time::Instant::now();
        let (translating, creating) = (super::translation_here_ns(), super::blobs::creation_here_us());
        // A mesh program translated as records (`super::mesh_records`): a compute pass writes
        // them, a draw of ours reads them.
        let made = if let Some(ms) = shaders.iter().find(|s| s.stage == "mesh")
            && ms.translated().is_some_and(|t| t.host.stage == larp_shader::HwStage::Cs)
        {
            Self::records(ms, shaders, g, quad)
        } else {
            Self::make(shaders, g, quad, false)
        };
        super::make::host_time(
            began.elapsed(),
            super::translation_here_ns().saturating_sub(translating),
            super::blobs::creation_here_us().saturating_sub(creating),
        );
        made
    }

    /// The draw pipeline of a mesh pipeline run as records, holding the compute pipeline that
    /// writes them ([`MeshRecords`]).
    fn records(
        ms: &Arc<Shader>,
        shaders: &[Arc<Shader>],
        g: Option<&GraphicsState>,
        quad: bool,
    ) -> Option<HostPipeline> {
        let Some(g) = g else {
            return refuse("graphics state not kept (plain description)", shaders);
        };
        if shaders.iter().any(|s| !matches!(s.stage, "mesh" | "pixel")) {
            return refuse("mesh records: a mesh pipeline with a stage other than mesh and pixel", shaders);
        }
        let layout_of = |keep| {
            larp_shader::emit::with_records_keep(keep, || larp_shader::emit::mesh_record_layout(&ms.container.bytes()))
                .inspect_err(|e| tracing::warn!(error = %e, ?shaders, "mesh records: no layout, the pipeline's draws are dropped"))
                .ok()
        };
        // `LARP_SKINNED_RECORDS=ps`: a pixel program of the tester's in place of the title's.
        let own_ps = super::make::skinned_own_pixel(shaders).map(own_pixel);
        let ps = if let Some(own) = own_ps.as_ref() {
            Some(own)
        } else if super::make::skinned_pixel_dropped(shaders) {
            None
        } else {
            shaders.iter().find(|s| s.stage == "pixel")
        };
        // The vertex shader takes the registers of the pixel stage the draw runs.
        let ps_code = match ps {
            Some(ps) => {
                let t = if quad { ps.quad_translated() } else { ps.translated() }?;
                Some((t, ps.code(t)?))
            }
            None => None,
        };
        let ps_dxil = ps_code.as_ref().map(|(_, code)| &code[..]);
        // The records may leave out what no pixel program was found to read (`super::readoutputs`):
        // if this one reads such an output, its mesh program stores them all.
        let keep = ms.translated()?.records_keep;
        let (ms, layout) = match (keep, layout_of(keep)?) {
            (None, layout) => {
                super::readoutputs::made(super::readoutputs::Made::NotListed);
                (ms.clone(), layout)
            }
            (Some(_), less) => {
                let whole = layout_of(None)?;
                if larp_shader::emit::records_read(&whole, ps_dxil).is_ok_and(|read| less.holds(read)) {
                    super::readoutputs::made(super::readoutputs::Made::Less(whole.planes() - less.planes()));
                    (ms.clone(), less)
                } else {
                    super::readoutputs::made(super::readoutputs::Made::ReadsMore);
                    tracing::debug!(?shaders, "mesh records: the pixel program reads an output that is left out; all are stored");
                    (ms.with_all_outputs()?, whole)
                }
            }
        };
        let ms = &ms;
        let writes_indices = ms.translated()?.host.root_uavs.contains(&larp_shader::emit::SLOT_MESH_INDICES);
        let indexed_vs = if writes_indices && crate::meshrecords::indexed_on() {
            match crate::shader_cache::records_vs(&layout, ps_dxil, crate::shader_cache::Form::RecordsVsIndexed) {
                Ok(vs) => Some(vs),
                Err(e) => {
                    tracing::debug!(error = %e, ?shaders, "mesh records: drawn plain, not indexed");
                    None
                }
            }
        } else {
            None
        };
        let indexed = indexed_vs.is_some();
        {
            // How many record pipelines are drawn indexed, and how many write no list or are
            // drawn plain: said at the first, then at every power of two.
            static MADE: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];
            use std::sync::atomic::Ordering::Relaxed;
            MADE[usize::from(writes_indices) + usize::from(indexed)].fetch_add(1, Relaxed);
            let all: u64 = MADE.iter().map(|m| m.load(Relaxed)).sum();
            if all.is_power_of_two() {
                tracing::info!(
                    indexed = MADE[2].load(Relaxed),
                    list_but_plain = MADE[1].load(Relaxed),
                    no_list = MADE[0].load(Relaxed),
                    "mesh records: pipelines drawn indexed (LARP_MESH_RECORDS_INDEXED), with a list drawn plain, with none"
                );
            }
        }
        let mut vs = match indexed_vs.map_or_else(|| crate::shader_cache::records_vs(&layout, ps_dxil, crate::shader_cache::Form::RecordsVs), Ok) {
            Ok(vs) => vs,
            Err(e) => {
                tracing::warn!(error = %e, ?shaders, "mesh records: no vertex shader, the pipeline's draws are dropped");
                return None;
            }
        };
        let code = super::kept::Code::fixed(std::mem::take(&mut vs.dxil));
        let vs = Arc::new(Shader {
            stage: "vertex",
            // (not a program's hash: nothing is found by it)
            hash: if indexed { format!("{}-records-indexed", ms.hash) } else { format!("{}-records", ms.hash) },
            container: super::kept::Container::new(&[]),
            name: std::sync::OnceLock::new(),
            translated: std::sync::OnceLock::from(Some(Translated {
                code,
                host: vs,
                used: Vec::new(),
                stores: false,
                stores_by_address: false,
                stores_images: false,
                threads: None,
                replaced: false,
                records_keep: None,
            })),
            quad: std::sync::OnceLock::new(),
        });
        let mut stages = vec![vs];
        stages.extend(ps.cloned());
        // Each half has a blob of its own: made for those alone, one is passed over and the other
        // still made where its blob is missing.
        let draw = Self::make(&stages, Some(&g.for_records()), quad, false);
        if draw.is_none() && !super::blobs::passed_over() {
            return None;
        }
        let cs = Self::make(std::slice::from_ref(ms), None, false, true)?;
        let mut draw = draw?;
        let translated = cs.stages[0].translated();
        let constants = translated.host.user_data.iter().filter(|u| u.root == larp_shader::RootType::Constants && u.dword == 0);
        let header = (!translated.replaced)
            .then(|| super::fullest::header(&ms.hash, &translated.used, constants.map(|u| u.slot)))
            .flatten();
        draw.mesh = true;
        draw.name = crate::listnames::kept(&format!("{shaders:?} as records"));
        draw.records = Some(Box::new(MeshRecords {
            cs,
            record_bytes: layout.record_bytes(),
            corners: layout.corners(),
            draw: !super::make::skinned_draw_skipped(shaders),
            writes_indices,
            indexed,
            header,
        }));
        tracing::debug!(?shaders, record_bytes = layout.record_bytes(), "mesh records: pipeline made");
        Some(draw)
    }

    /// [`HostPipeline::new`] of these shaders as they are; with `records_cs`, of a mesh program
    /// translated as records alone, as the compute pipeline it is then.
    fn make(
        shaders: &[Arc<Shader>],
        g: Option<&GraphicsState>,
        quad: bool,
        records_cs: bool,
    ) -> Option<HostPipeline> {
        let _zone = larp_tracy::zone!("host pipeline", "{shaders:?}");
        // For the report when the host device is removed: what this thread
        // has on disk from here on.
        super::blobs::label(format!("{shaders:?}"));
        let find = |stage| shaders.iter().find(|s| s.stage == stage);
        let compute = match shaders {
            [cs] if cs.stage == "compute" || records_cs => Some(cs),
            _ => None,
        };
        if compute.is_none()
            && shaders
                .iter()
                .any(|s| !matches!(s.stage, "vertex" | "pixel" | "mesh"))
        {
            return refuse(
                "only vertex, mesh, pixel and compute stages are translated",
                shaders,
            );
        }
        let mesh = find("mesh");
        if quad && compute.is_some() {
            return refuse("a quad mask variant of a compute pipeline", shaders);
        }
        // The variant's pixel stage where the pipeline has none.
        let quad_stage = match (quad, find("pixel"), mesh.or(find("vertex"))) {
            (true, None, Some(first)) => Some(super::quad_mask_stage(first)?),
            _ => None,
        };
        // Each stage, and whether it runs its program's quad mask variant.
        let stages = if let Some(cs) = compute {
            vec![(cs, D3D12_SHADER_VISIBILITY_ALL, false)]
        } else {
            let first = match (mesh, find("vertex")) {
                (Some(ms), _) => (ms, D3D12_SHADER_VISIBILITY_MESH, false),
                (None, Some(vs)) => (vs, D3D12_SHADER_VISIBILITY_VERTEX, false),
                (None, None) => return refuse("no vertex or mesh shader", shaders),
            };
            let mut stages = vec![first];
            stages.extend(find("pixel").map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, quad)));
            stages.extend(quad_stage.as_ref().map(|ps| (ps, D3D12_SHADER_VISIBILITY_PIXEL, false)));
            stages
        };
        if compute.is_none() && mesh.is_some() && !host()?.mesh_shaders() {
            return refuse("the host GPU has no mesh shaders (or no shader model 6.6)", shaders);
        }
        fn translation(s: &Shader, quad: bool) -> Option<&Translated> {
            if quad { s.quad_translated() } else { s.translated() }
        }
        for &(s, _, quad) in &stages {
            translation(s, quad)?;
        }
        let host = host()?;
        // The adapter does not change for the process: ask DXGI once, not
        // once per pipeline.
        static IS_AMD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let is_amd = *IS_AMD.get_or_init(|| host.is_amd());

        // The root signature the translated shaders' bindings define.
        let mut params: Vec<D3D12_ROOT_PARAMETER1> = Vec::new();
        // The ranges table parameters point at, alive until the root
        // signature is made.
        let mut ranges: Vec<Box<D3D12_DESCRIPTOR_RANGE1>> = Vec::new();
        let mut samplers = Vec::new();
        let mut bound = Vec::new();
        // On AMD, place every stage's user-data root constants ahead of all
        // root views so hot per-draw constants stay in the first user-data
        // SGPRs instead of spilling behind another stage's descriptors.
        let user_data = if constants_first(is_amd) {
            let wanted = stages
                .iter()
                .map(|&(shader, visibility, quad)| Some((translation(shader, quad)?.host.user_data_dwords(), visibility)))
                .collect::<Option<Vec<_>>>()?;
            hoist_user_data(&mut params, &wanted)
        } else {
            vec![None; stages.len()]
        };
        for (k, &(shader, visibility, quad)) in stages.iter().enumerate() {
            let translated = translation(shader, quad)?;
            let t = &translated.host;
            let mut stage = Stage {
                shader: shader.clone(),
                user_data: user_data[k],
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                // (without host ray queries its sites miss: no walk is kept)
                walks_listed: larp_shader::emit::host_ray_queries()
                    && !t.root_srvs.iter().any(|&s| larp_shader::emit::sites::is_rtas_slot(s))
                    && u64::from_str_radix(&shader.hash, 16).is_ok_and(larp_shader::emit::sites::listed),
                heap_structures: crate::shader_replace::heap_structures(&shader.hash),
                quad,
                plan: Plan { exposure: shader.hash == crate::exposure::CALCULATE, ..Plan::of(translated) },
            };
            let dwords = t.user_data_dwords();
            if dwords > 0 && stage.user_data.is_none() {
                stage.user_data = Some((params.len() as u32, dwords));
                params.push(user_data_param(dwords, visibility));
            }
            for (slots, kind, out) in [
                (
                    &t.root_cbvs,
                    D3D12_ROOT_PARAMETER_TYPE_CBV,
                    &mut stage.root_cbvs,
                ),
                (
                    &t.root_srvs,
                    D3D12_ROOT_PARAMETER_TYPE_SRV,
                    &mut stage.root_srvs,
                ),
                (
                    &t.root_uavs,
                    D3D12_ROOT_PARAMETER_TYPE_UAV,
                    &mut stage.root_uavs,
                ),
            ] {
                for &slot in slots {
                    let uav = kind == D3D12_ROOT_PARAMETER_TYPE_UAV;
                    // A one-view table: the title's root UAVs, a view of
                    // the buffer's host copy whose size bounds the shader's
                    // writes, and our table lists (`SLOT_TABLES`), which the
                    // view of the scratch chunk bounds. Everything else is a
                    // root descriptor: the title's root SRVs and constant
                    // views, at their bytes in the host copy
                    // (`crate::draw`), and ours (the tables of strides and
                    // of raw view shifts, the directory of title memory by
                    // address and its fault notes, ray tracing's).
                    let tabled = if uav {
                        !(slot == larp_shader::emit::SLOT_FAULTS
                            || slot == larp_shader::emit::SLOT_MESH_RECORDS
                            || slot == larp_shader::emit::SLOT_MESH_INDICES
                            || slot == larp_shader::emit::SLOT_MESH_PLACE
                            || slot == larp_shader::emit::sites::SLOT_RT_COUNTS
                            || crate::rt::is_positions_slot(slot))
                    } else {
                        kind == D3D12_ROOT_PARAMETER_TYPE_SRV && slot == larp_shader::emit::SLOT_TABLES
                    };
                    if tabled {
                        ranges.push(Box::new(D3D12_DESCRIPTOR_RANGE1 {
                            RangeType: if uav {
                                D3D12_DESCRIPTOR_RANGE_TYPE_UAV
                            } else {
                                D3D12_DESCRIPTOR_RANGE_TYPE_SRV
                            },
                            NumDescriptors: 1,
                            BaseShaderRegister: u32::from(slot),
                            RegisterSpace: ROOT_CBV_SPACE,
                            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE
                                | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
                            OffsetInDescriptorsFromTableStart: 0,
                        }));
                        let range: *const D3D12_DESCRIPTOR_RANGE1 = &**ranges.last()?;
                        out.push((slot, params.len() as u32));
                        params.push(D3D12_ROOT_PARAMETER1 {
                            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                                    NumDescriptorRanges: 1,
                                    pDescriptorRanges: range,
                                },
                            },
                            ShaderVisibility: visibility,
                        });
                        continue;
                    }
                    out.push((slot, params.len() as u32));
                    params.push(D3D12_ROOT_PARAMETER1 {
                        ParameterType: kind,
                        Anonymous: D3D12_ROOT_PARAMETER1_0 {
                            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                                ShaderRegister: u32::from(slot),
                                RegisterSpace: ROOT_CBV_SPACE,
                                Flags: ROOT_VIEW_FLAGS,
                            },
                        },
                        ShaderVisibility: visibility,
                    });
                }
            }
            for (n, s) in t.static_samplers.iter().enumerate() {
                samplers.push(D3D12_STATIC_SAMPLER_DESC {
                    Filter: D3D12_FILTER(s.filter as i32),
                    AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                    AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                    AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                    MipLODBias: s.mip_lod_bias,
                    MaxAnisotropy: s.max_anisotropy,
                    ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                    BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                    MinLOD: s.min_lod,
                    MaxLOD: s.max_lod,
                    ShaderRegister: n as u32,
                    RegisterSpace: SAMPLER_SPACE,
                    ShaderVisibility: visibility,
                });
            }
            bound.push(stage);
        }
        if is_amd {
            note_root_cost(&params);
        }
        let visible: Vec<D3D12_SHADER_VISIBILITY> = stages.iter().map(|&(_, v, _)| v).collect();
        let deny = if compute.is_some() || !deny_unused_stages(is_amd) {
            D3D12_ROOT_SIGNATURE_FLAG_NONE
        } else {
            denied_stages(&visible)
        };
        let (root, root_blob) = match root_signature(&host.device, &params, &samplers, compute.is_some(), deny) {
            Ok(root) => root,
            Err(e) => {
                super::blobs::note_lack(&e);
                tracing::warn!(error = %e, ?shaders, "host root signature: refused");
                return None;
            }
        };
        // Each stage's code, held until the pipeline is made (`super::kept`).
        let codes = stages
            .iter()
            .map(|&(s, _, quad)| s.code(translation(s, quad)?))
            .collect::<Option<Vec<Arc<Vec<u8>>>>>()?;
        let code = |i: usize| {
            codes.get(i).map_or(D3D12_SHADER_BYTECODE::default(), |code| D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            })
        };
        if let Some(cs) = compute {
            let of = if records_cs { super::live::Of::Records } else { super::live::Of::Compute };
            let make = |code: D3D12_SHADER_BYTECODE| {
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    // SAFETY: a borrowed pointer the description never releases.
                    pRootSignature: unsafe { std::mem::transmute_copy(&root) },
                    CS: code,
                    ..Default::default()
                };
                let name = super::blobs::name("compute", &root_blob, &[&code_bytes(&code)], "");
                super::live::pipeline(&name, of, &root, || {
                    super::blobs::pipeline(
                        &name,
                        "compute",
                        // SAFETY: the description points at live data; the cached
                        // blob outlives the call.
                        |cached| unsafe {
                            host.device.CreateComputePipelineState(&*with_cached(&desc, cached, |d, c| d.CachedPSO = c))
                        },
                    )
                })
            };
            // Ours for the title's texture packing, where the host refuses the title's (`crate::packbc`).
            let own = |refused: bool| {
                let code = crate::packbc::own(&cs.hash, &translation(cs, false)?.host, refused)?;
                Some(D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() })
            };
            // Before the host compiles it: a crash in the driver's compiler
            // leaves this line without the "made" line after it.
            tracing::trace!(?shaders, "host pipeline: creating");
            let mut made = make(own(false).unwrap_or_else(|| code(0)));
            if let Err(e) = &made
                && let Some(ours) = own(true)
            {
                tracing::warn!(error = %e, ?shaders, "host pipeline: refused, made with our own program for packing textures (LARP_PACK_OWN=0: not)");
                made = make(ours);
            }
            let held = match made {
                Ok(held) => held,
                // Its blob is on disk: not made now (`super::blobs::unless_on_disk`). By its code:
                // the draw's half may have been passed over before this one was refused.
                Err(e) if e.code() == windows::Win32::Foundation::E_ABORT && super::blobs::passed_over() => return None,
                Err(e) => {
                    tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                    host.log_messages();
                    return None;
                }
            };
            tracing::trace!(?shaders, "host pipeline: made");
            crate::host::name(&held.0, || format!("{shaders:?}"));
            // (Ours by the same program is made beside it, so while the title still loads.)
            if crate::swrttitle::on() && cs.hash == crate::swrttitle::SHADE {
                crate::screenprobes::title::make(&host.device, cs.clone(), &root, &root_blob);
            }
            return Some(HostPipeline {
                compute: true,
                mesh: false,
                pso: held.0.clone(),
                root: held.1.clone(),
                held,
                stages: bound,
                short: std::sync::OnceLock::new(),
                native: std::sync::OnceLock::new(),
                name: crate::listnames::kept(&format!("{shaders:?}")),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                state: String::new(),
                samples: 1,
                sample_mask: u32::MAX,
                dynamic_bias: false,
                quad_stage: false,
                mirror: false,
                apart: false,
                card_name: std::sync::OnceLock::new(),
                records: None,
            });
        }
        let Some(g) = g else {
            return refuse("graphics state not kept (plain description)", shaders);
        };
        let depth_bounds = if g.depth_bounds {
            if host.depth_bounds() {
                true
            } else {
                static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                if SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 4 {
                    tracing::warn!(
                        "depth bounds test: a pipeline enables it and the host GPU does not support it, its draws pass \
                         at every depth"
                    );
                }
                false
            }
        } else {
            false
        };
        // The cables on an RX 7000: made without conservative rasterization. The changed state is in
        // the blob's name too, so that a blob made with it is not taken.
        let asked = cable_asked();
        let changed = mesh
            .filter(|ms| cable_flag_off(asked, &ms.hash, host.caps.amd_generation))
            .and_then(|_| g.without_conservative());
        if changed.is_some() {
            tracing::info!(
                ?shaders,
                "host pipeline: the cables' mesh pipeline is made without conservative rasterization (LARP_CABLE_CONSERVATIVE=1 keeps it)"
            );
        }
        let g = changed.as_ref().unwrap_or(g);
        // The variant's sample mask: all enabled, the quad mask in its place.
        let sample_mask = if quad { u32::MAX } else { g.sample_mask };
        let state = if quad { format!("{} quad mask", g.describe()) } else { g.describe() };
        if mesh.is_some() {
            // "triangles": the stream names its topology (`mesh_pipeline`).
            let name = super::blobs::name(
                "mesh triangles",
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1))],
                &state,
            );
            // Before the host compiles it: a crash in the driver's compiler
            // leaves this line without the "made" line after it.
            tracing::trace!(?shaders, "host pipeline: creating");
            let made = super::live::pipeline(&name, super::live::Of::Draws, &root, || {
                mesh_pipeline(&host.device, &root, code(0), code(1), g, sample_mask, depth_bounds, &name)
            });
            let held = match made {
                Ok(held) => held,
                // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
                Err(_) if super::blobs::passed_over() => return None,
                Err(e) => {
                    if g.dynamic_bias {
                        super::dynbias::note_refused();
                    }
                    tracing::warn!(error = %e, ?shaders, "host mesh pipeline: refused");
                    host.log_messages();
                    return None;
                }
            };
            tracing::trace!(?shaders, "host mesh pipeline: made");
            crate::host::name(&held.0, || format!("{shaders:?}"));
            return Some(HostPipeline {
                compute: false,
                mesh: true,
                pso: held.0.clone(),
                root: held.1.clone(),
                held,
                stages: bound,
                short: std::sync::OnceLock::new(),
                native: std::sync::OnceLock::new(),
                name: crate::listnames::kept(&format!("{shaders:?}")),
                slots: 0,
                inputs: Vec::new(),
                rects: false,
                state: String::new(),
                samples: g.samples.Count.max(1),
                sample_mask: g.sample_mask,
                dynamic_bias: g.dynamic_bias,
                quad_stage: quad_stage.is_some(),
                mirror: false,
                apart: false,
                card_name: std::sync::OnceLock::new(),
                records: None,
            });
        }

        // A pipeline the title makes for rectangles gets a geometry stage
        // that completes each one from the three vertices the vertex
        // shader made. Without it (refused here or by the host) the draws
        // fall back on what `draw` does for rectangles.
        let mut rect_gs = None;
        let ps_code = codes.get(1).map(|code| &code[..]);
        // A pixel program that reads barycentrics or one vertex's value on a host without
        // barycentrics reads inputs of ours (`larp_shader::emit::barycentrics_gs`), which a
        // geometry stage of ours writes from the vertex shader's outputs. Without it the
        // pipeline links no stage that writes them, and the host refuses it.
        let bary_gs = match ps_code {
            Some(ps) if stages[0].0.hash.ends_with("-records")
                && g.topology == D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE
                && records_barycentrics()
                && larp_shader::emit::records_corner_weights(ps) => None,
            Some(ps) if !larp_shader::emit::host_barycentrics() && larp_shader::emit::needs_barycentrics_gs(ps) => {
                let vs = codes.first()?;
                let triangles = g.topology == D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE || g.topology.0 == QUADS;
                if !triangles {
                    return refuse("barycentrics stage: the pixel program reads barycentrics of points, lines or rectangles", shaders);
                }
                if stages[0].0.hash.ends_with("-records") && !records_barycentrics() {
                    return refuse("barycentrics stage: left out where mesh records are drawn (LARP_RECORDS_BARYCENTRICS=0)", shaders);
                }
                match larp_shader::emit::barycentrics_gs(vs, ps) {
                    Ok(gs) => Some(gs),
                    Err(e) => {
                        tracing::warn!(error = %e, ?shaders, "barycentrics stage: not made, the pipeline's draws are dropped");
                        return None;
                    }
                }
            }
            _ => None,
        };
        if g.topology.0 == RECTANGLES {
            let vs = codes.first()?;
            match larp_shader::emit::rect_list_gs(vs, ps_code) {
                Ok(gs) => rect_gs = Some(gs),
                Err(e) => tracing::warn!(error = %e, ?shaders, "rectangle geometry stage: not made, the draws fall back"),
            }
        }
        let gs = rect_gs.as_ref().or(bary_gs.as_ref()).map_or(D3D12_SHADER_BYTECODE::default(), |gs| D3D12_SHADER_BYTECODE {
            pShaderBytecode: gs.as_ptr().cast(),
            BytecodeLength: gs.len(),
        });
        let mut desc = g.host_desc(&root, [code(0), code(1), gs], sample_mask);
        // A pipeline with the geometry stage has a name of its own on
        // disk; the others keep theirs.
        let name = |gs: Option<&Vec<u8>>| match (gs, &bary_gs) {
            (Some(gs), _) => super::blobs::name(
                "graphics rectangles",
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1)), &gs[..]],
                &state,
            ),
            (None, Some(gs)) => super::blobs::name(
                "graphics barycentrics",
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1)), &gs[..]],
                &state,
            ),
            (None, None) => super::blobs::name(
                "graphics",
                &root_blob,
                &[&code_bytes(&code(0)), &code_bytes(&code(1))],
                &state,
            ),
        };
        let sky = bound.iter().any(|s| s.shader.hash == crate::lastchanges::SKY_PROGRAM);
        let create = |desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, name: &str| {
            if depth_bounds {
                return graphics_depth_bounds_pipeline(&host.device, &root, desc, g.depth1(), name);
            }
            super::blobs::pipeline(
                name,
                "graphics",
                |cached| {
                    let began = if sky { crate::host::now_us() } else { 0 };
                    // SAFETY: the description points at live data; the cached blob outlives the call.
                    let made = unsafe { host.device.CreateGraphicsPipelineState(&*with_cached(desc, cached, |d, c| d.CachedPSO = c)) };
                    if sky && made.is_ok() {
                        crate::lastchanges::SKY.note(began, cached.is_some());
                    }
                    made
                },
            )
        };
        let make = |desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, name: &str| {
            super::live::pipeline(name, super::live::Of::Draws, &root, || create(desc, name))
        };
        // Before the host compiles it: a crash in the driver's compiler
        // leaves this line without the "made" line after it.
        tracing::trace!(?shaders, "host pipeline: creating");
        let mut made = make(&desc, &name(rect_gs.as_ref()));
        if made.is_err() && super::blobs::passed_over() {
            // Its blob is on disk: not made now (`super::blobs::unless_on_disk`).
            return None;
        }
        // (For want of memory: the whole is asked for again, `super::make`.)
        if made.as_ref().is_err_and(|e| !crate::shortmem::for_want_of_memory(e)) && rect_gs.is_some() {
            // The host refused the geometry stage: once more without it.
            tracing::warn!(?shaders, "host pipeline: refused with the rectangle geometry stage, made again without it");
            host.log_messages();
            desc.GS = D3D12_SHADER_BYTECODE::default();
            rect_gs = None;
            made = make(&desc, &name(None));
        }
        let held = match made {
            Ok(held) => held,
            Err(e) => {
                if g.dynamic_bias {
                    super::dynbias::note_refused();
                }
                tracing::warn!(error = %e, ?shaders, "host pipeline: refused");
                host.log_messages();
                return None;
            }
        };
        tracing::trace!(?shaders, "host pipeline: made");
        crate::host::name(&held.0, || format!("{shaders:?}"));
        tracing::trace!(
            ?shaders,
            depth = ?g.depth,
            depth_bounds,
            dsv = g.depth_format.0,
            targets = ?&g.targets.RTFormats[..g.targets.NumRenderTargets.min(8) as usize],
            blend = ?g.blend.RenderTarget[0],
            cull = g.rasterizer.CullMode.0,
            "host pipeline: graphics state"
        );
        let apart = crate::indirect::skin_list_bound() && bound.iter().any(|s| s.shader.hash == crate::indirect::GLOW);
        let mirror = bound.iter().any(|s| crate::screenprobes::mirrorroom::shades(&s.shader.hash));
        Some(HostPipeline {
            compute: false,
            mesh: false,
            pso: held.0.clone(),
            root: held.1.clone(),
            held,
            stages: bound,
            short: std::sync::OnceLock::new(),
            native: std::sync::OnceLock::new(),
            name: crate::listnames::kept(&format!("{shaders:?}")),
            slots: g.slots(),
            inputs: g.elements(),
            rects: rect_gs.is_some(),
            samples: g.samples.Count.max(1),
            sample_mask: g.sample_mask,
            dynamic_bias: g.dynamic_bias,
            quad_stage: quad_stage.is_some(),
            mirror,
            apart,
            card_name: std::sync::OnceLock::new(),
            records: None,
            state: {
                let (d, r, b) = (&g.depth, &g.rasterizer, &g.blend.RenderTarget[0]);
                let face = |f: &D3D12_DEPTH_STENCILOP_DESC| {
                    format!(
                        "fail {} depth-fail {} pass {} func {}",
                        f.StencilFailOp.0, f.StencilDepthFailOp.0, f.StencilPassOp.0, f.StencilFunc.0
                    )
                };
                let bounds = if depth_bounds { " bounds true" } else { "" };
                format!(
                    "depth {} write {} func {}{bounds}; stencil {} read {:#x} write {:#x} front [{}] back [{}]; cull {} front-ccw {}; blend {} src {} dst {} op {} mask {:#x}",
                    d.DepthEnable.as_bool(),
                    d.DepthWriteMask.0,
                    d.DepthFunc.0,
                    d.StencilEnable.as_bool(),
                    d.StencilReadMask,
                    d.StencilWriteMask,
                    face(&d.FrontFace),
                    face(&d.BackFace),
                    r.CullMode.0,
                    r.FrontCounterClockwise.as_bool(),
                    b.BlendEnable.as_bool(),
                    b.SrcBlend.0,
                    b.DestBlend.0,
                    b.BlendOp.0,
                    b.RenderTargetWriteMask
                )
            },
        })
    }
}

/// The host's cached pipeline in `cached` (none: an empty one), as a
/// description or a stream gives it at creation (`pipeline::blobs`).
fn cached_pso(cached: Option<&[u8]>) -> D3D12_CACHED_PIPELINE_STATE {
    cached.map_or(D3D12_CACHED_PIPELINE_STATE::default(), |bytes| D3D12_CACHED_PIPELINE_STATE {
        pCachedBlob: bytes.as_ptr().cast(),
        CachedBlobSizeInBytes: bytes.len(),
    })
}

/// A copy of `desc` with `cached` set in it by `set` (`pipeline::blobs`).
/// Bit for bit, and never dropped: the description's root signature is a
/// borrowed pointer that neither copy releases.
fn with_cached<D>(
    desc: &D,
    cached: Option<&[u8]>,
    set: impl FnOnce(&mut D, D3D12_CACHED_PIPELINE_STATE),
) -> std::mem::ManuallyDrop<D> {
    // SAFETY: a plain description; the copy is never dropped (above).
    let mut copy = std::mem::ManuallyDrop::new(unsafe { std::ptr::read(desc) });
    set(&mut copy, cached_pso(cached));
    copy
}

/// A stream subobject: its type, then its description, pointer-aligned.
#[repr(C, align(8))]
struct Sub<T>(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, T);

/// The pipeline of `stream` with `flags`. They are a subobject of their own behind the others where
/// there are any: without them the stream is as it was before it could have some.
fn stream_pipeline<S>(
    device: &ID3D12Device,
    stream: S,
    flags: D3D12_PIPELINE_STATE_FLAGS,
    name: &str,
    kind: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    #[repr(C)]
    struct Flagged<S>(S, Sub<D3D12_PIPELINE_STATE_FLAGS>);
    if flags == D3D12_PIPELINE_STATE_FLAG_NONE {
        whole_stream_pipeline(device, stream, name, kind)
    } else {
        whole_stream_pipeline(device, Flagged(stream, Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, flags)), name, kind)
    }
}

fn whole_stream_pipeline<S>(device: &ID3D12Device, mut stream: S, name: &str, kind: &str) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    /// The stream with a cached pipeline after its subobjects
    /// (`pipeline::blobs`).
    #[repr(C)]
    struct Cached<S> {
        stream: std::mem::ManuallyDrop<S>,
        cached: Sub<D3D12_CACHED_PIPELINE_STATE>,
    }
    let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: size_of::<S>(),
        pPipelineStateSubobjectStream: (&raw mut stream).cast(),
    };
    let device = device.cast::<ID3D12Device2>()?;
    super::blobs::pipeline(
        name,
        kind,
        |cached| match cached {
            // SAFETY: the stream holds whole subobjects pointing at live data.
            None => unsafe { device.CreatePipelineState(&desc) },
            Some(_) => {
                let mut with = Cached {
                    // SAFETY: subobjects of plain data and borrowed
                    // pointers, copied bit for bit and never dropped.
                    stream: std::mem::ManuallyDrop::new(unsafe { std::ptr::read(&stream) }),
                    cached: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CACHED_PSO, cached_pso(cached)),
                };
                let desc = D3D12_PIPELINE_STATE_STREAM_DESC {
                    SizeInBytes: size_of::<Cached<S>>(),
                    pPipelineStateSubobjectStream: std::ptr::from_mut(&mut with).cast(),
                };
                // SAFETY: as above; the cached blob outlives the call.
                unsafe { device.CreatePipelineState(&desc) }
            }
        },
    )
}

/// A graphics pipeline enabling the depth bounds test: `D3D12_GRAPHICS_PIPELINE_STATE_DESC`
/// has no field for `DepthBoundsTestEnable`, so it is created and loaded as a
/// pipeline-state stream with `DEPTH_STENCIL1`.
fn graphics_depth_bounds_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    d: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    depth: D3D12_DEPTH_STENCIL_DESC1,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream {
        root: Sub<*mut std::ffi::c_void>,
        vs: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
        input: Sub<D3D12_INPUT_LAYOUT_DESC>,
        strip_cut: Sub<D3D12_INDEX_BUFFER_STRIP_CUT_VALUE>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
    }
    #[repr(C)]
    struct StreamGs {
        base: Stream,
        gs: Sub<D3D12_SHADER_BYTECODE>,
    }
    let targets = D3D12_RT_FORMAT_ARRAY {
        RTFormats: d.RTVFormats,
        NumRenderTargets: d.NumRenderTargets,
    };
    let base = Stream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        vs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, d.VS),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, d.PS),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, d.BlendState),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, d.SampleMask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, d.RasterizerState),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        input: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, d.InputLayout),
        strip_cut: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE, d.IBStripCutValue),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, d.PrimitiveTopologyType),
        targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, targets),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, d.DSVFormat),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, d.SampleDesc),
    };
    if d.GS.pShaderBytecode.is_null() {
        stream_pipeline(device, base, d.Flags, name, "graphics")
    } else {
        let stream = StreamGs {
            base,
            gs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, d.GS),
        };
        stream_pipeline(device, stream, d.Flags, name, "graphics")
    }
}

/// A mesh pipeline from the title's graphics state: the pipeline-state
/// stream form (no input layout).
///
/// The stream names a triangle topology, which D3D12 does not need for a
/// mesh shader but the debug layer wants to agree with the shader (1323).
/// The translation makes triangle mesh shaders only (`mesh_prologue`
/// refuses others).
fn mesh_pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    ms: D3D12_SHADER_BYTECODE,
    ps: D3D12_SHADER_BYTECODE,
    g: &GraphicsState,
    sample_mask: u32,
    depth_bounds: bool,
    name: &str,
) -> windows::core::Result<ID3D12PipelineState> {
    use windows::core::Interface;
    #[repr(C)]
    struct Stream<D> {
        root: Sub<*mut std::ffi::c_void>,
        ms: Sub<D3D12_SHADER_BYTECODE>,
        ps: Sub<D3D12_SHADER_BYTECODE>,
        blend: Sub<D3D12_BLEND_DESC>,
        mask: Sub<u32>,
        raster: Sub<D3D12_RASTERIZER_DESC>,
        depth: Sub<D>,
        targets: Sub<D3D12_RT_FORMAT_ARRAY>,
        dsv: Sub<DXGI_FORMAT>,
        samples: Sub<DXGI_SAMPLE_DESC>,
        topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    }
    let build = |depth: Sub<_>| {
        let stream = Stream {
            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host_blend(&g.blend, &g.targets)),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
            depth,
            targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
            dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline(device, stream, g.flags(), name, "mesh")
    };
    if depth_bounds {
        let stream = Stream {
            root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
            ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, ms),
            ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, ps),
            blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, host_blend(&g.blend, &g.targets)),
            mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, sample_mask),
            raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, g.rasterizer),
            depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, g.depth1()),
            targets: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, g.targets),
            dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, g.depth_format),
            samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, g.samples),
            topology: Sub(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
                D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            ),
        };
        stream_pipeline(device, stream, g.flags(), name, "mesh")
    } else {
        build(Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL, g.depth))
    }
}

/// The bytes of shader code (none for an absent stage).
fn code_bytes(code: &D3D12_SHADER_BYTECODE) -> Vec<u8> {
    if code.pShaderBytecode.is_null() {
        return Vec::new();
    }
    // SAFETY: a translation's own bytes, alive while its shader is.
    unsafe { std::slice::from_raw_parts(code.pShaderBytecode.cast::<u8>(), code.BytecodeLength) }.to_vec()
}

/// The flag of every non-tabled root view: its data may change while a list that has it set
/// runs. The title's views, the memory directory and the ray tracing levels are written by the
/// card or the processor beside running lists; so are the tables of strides and shifts
/// (`crate::descriptor::host`, one dword a slot as its view is written), which were promised
/// static while set.
const ROOT_VIEW_FLAGS: D3D12_ROOT_DESCRIPTOR_FLAGS = D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE;

fn user_data_param(dwords: u32, visibility: D3D12_SHADER_VISIBILITY) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: 0,
                RegisterSpace: USER_DATA_SPACE,
                Num32BitValues: dwords,
            },
        },
        ShaderVisibility: visibility,
    }
}

/// Pushes one user-data root constants parameter per stage of `stages`
/// (`(dwords, visibility)`, none where `dwords == 0`) onto `params`, before
/// any root view, and returns each stage's `(root index, dwords)`.
pub(crate) fn hoist_user_data(
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    stages: &[(u32, D3D12_SHADER_VISIBILITY)],
) -> Vec<Option<(u32, u32)>> {
    stages
        .iter()
        .map(|&(dwords, visibility)| {
            (dwords > 0).then(|| {
                let at = params.len() as u32;
                params.push(user_data_param(dwords, visibility));
                (at, dwords)
            })
        })
        .collect()
}

/// On AMD (`is_amd()`), place every stage's user-data root constants ahead of
/// any stage's root views. Temporary A/B kill-switch `LARP_ROOT_CONSTANTS_FIRST=0`
/// disables this for comparison; remove the env var once RX 9070 XT A/B confirms
/// the win. Never enabled when `!is_amd`.
fn constants_first(is_amd: bool) -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    is_amd && !*DISABLED.get_or_init(|| std::env::var_os("LARP_ROOT_CONSTANTS_FIRST").is_some_and(|v| v == "0"))
}

/// On AMD (`is_amd()`), set `D3D12_ROOT_SIGNATURE_FLAG_DENY_*_SHADER_ROOT_ACCESS`
/// for graphics stages absent from the pipeline. Temporary A/B kill-switch
/// `LARP_ROOT_DENY_UNUSED=0` disables this for comparison; remove the env var
/// once RX 9070 XT A/B confirms the win. Never enabled when `!is_amd`.
fn deny_unused_stages(is_amd: bool) -> bool {
    static DISABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    is_amd && !*DISABLED.get_or_init(|| std::env::var_os("LARP_ROOT_DENY_UNUSED").is_some_and(|v| v == "0"))
}

/// Root dwords one AMD graphics stage can take before the driver spills the
/// rest of its root arguments to memory: an estimate of the user-data SGPRs
/// left after the ones the driver keeps for itself (heap bases, spill table
/// pointer), not a documented limit. It only drives the debug note in
/// `note_root_cost`.
const ROOT_DWORD_BUDGET: u32 = 13;

/// `(total_dwords, max_stage_dwords)` across `params` using D3D12 root cost
/// rules (constants = `Num32BitValues`, descriptor table = 1, root view = 2).
pub(crate) fn root_cost(params: &[D3D12_ROOT_PARAMETER1]) -> (u32, u32) {
    let mut total = 0u32;
    let mut all = 0u32;
    let mut vs = 0u32;
    let mut ms = 0u32;
    let mut ps = 0u32;
    for p in params {
        // SAFETY: `ParameterType` selects the active union field.
        let cost = unsafe {
            match p.ParameterType {
                D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => p.Anonymous.Constants.Num32BitValues,
                D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => 1,
                _ => 2,
            }
        };
        total += cost;
        match p.ShaderVisibility {
            D3D12_SHADER_VISIBILITY_ALL => all += cost,
            D3D12_SHADER_VISIBILITY_VERTEX => vs += cost,
            D3D12_SHADER_VISIBILITY_MESH => ms += cost,
            D3D12_SHADER_VISIBILITY_PIXEL => ps += cost,
            // Translated pipelines give geometry, hull, domain and
            // amplification no root parameter of their own, so the
            // per-stage maximum leaves them out; they still count in `total`.
            _ => {}
        }
    }
    let most = all + vs.max(ms).max(ps);
    (total, most)
}

fn note_root_cost(params: &[D3D12_ROOT_PARAMETER1]) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static PIPELINES: AtomicU64 = AtomicU64::new(0);
    static OVER_BUDGET: AtomicU64 = AtomicU64::new(0);
    let n = PIPELINES.fetch_add(1, Ordering::Relaxed) + 1;
    let (total, most) = root_cost(params);
    if most > ROOT_DWORD_BUDGET {
        let over = OVER_BUDGET.fetch_add(1, Ordering::Relaxed) + 1;
        if over.is_power_of_two() {
            tracing::debug!(
                total_dwords = total,
                max_stage_dwords = most,
                budget = ROOT_DWORD_BUDGET,
                over_budget = over,
                pipelines = n,
                "amd root signature exceeds 13-dword user-data budget"
            );
        }
    }
}

/// The stages a graphics root signature denies root access to: those no
/// translated pipeline runs (hull, domain, amplification), plus any of vertex,
/// mesh, and pixel absent from `visible`. Geometry access is kept because
/// `rect_list_gs` may be attached after the root signature is created.
pub(crate) fn denied_stages(visible: &[D3D12_SHADER_VISIBILITY]) -> D3D12_ROOT_SIGNATURE_FLAGS {
    let mut deny = D3D12_ROOT_SIGNATURE_FLAG_DENY_HULL_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_DOMAIN_SHADER_ROOT_ACCESS
        | D3D12_ROOT_SIGNATURE_FLAG_DENY_AMPLIFICATION_SHADER_ROOT_ACCESS;
    for (stage, flag) in [
        (D3D12_SHADER_VISIBILITY_VERTEX, D3D12_ROOT_SIGNATURE_FLAG_DENY_VERTEX_SHADER_ROOT_ACCESS),
        (D3D12_SHADER_VISIBILITY_MESH, D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS),
        (D3D12_SHADER_VISIBILITY_PIXEL, D3D12_ROOT_SIGNATURE_FLAG_DENY_PIXEL_SHADER_ROOT_ACCESS),
    ] {
        if !visible.contains(&stage) {
            deny |= flag;
        }
    }
    deny
}

pub(super) fn root_signature(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER1],
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
    compute: bool,
    deny: D3D12_ROOT_SIGNATURE_FLAGS,
) -> windows::core::Result<(ID3D12RootSignature, Vec<u8>)> {
    let input = if compute {
        D3D12_ROOT_SIGNATURE_FLAG_NONE
    } else {
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT
    };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: input
                    | D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
                    | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED
                    | deny,
            },
        },
    };
    // SAFETY: the description points at live arrays; the blob is read in
    // full before it is released.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut error: Option<ID3DBlob> = None;
        if let Err(e) = D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut error)) {
            if let Some(error) = error {
                let text = std::slice::from_raw_parts(
                    error.GetBufferPointer().cast::<u8>(),
                    error.GetBufferSize(),
                );
                tracing::warn!("host root signature: not serialized: {}", String::from_utf8_lossy(text));
            }
            return Err(e);
        }
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        Ok((device.CreateRootSignature(0, bytes)?, bytes.to_vec()))
    }
}

#[cfg(test)]
mod cable_tests {
    use super::*;
    use crate::amdgen::AmdGen;
    use crate::caps::Switch;

    #[test]
    fn only_the_cables_and_only_on_rx_7000_unless_asked() {
        assert!(cable_flag_off(Switch::Auto, CABLE_MESH, Some(AmdGen::Rdna3)));
        assert!(!cable_flag_off(Switch::Auto, "06a8af4c912176a2", Some(AmdGen::Rdna3)));
        for card in [None, Some(AmdGen::Rdna1), Some(AmdGen::Rdna2), Some(AmdGen::Rdna4)] {
            assert!(!cable_flag_off(Switch::Auto, CABLE_MESH, card), "{card:?}");
            assert!(cable_flag_off(Switch::Off, CABLE_MESH, card), "{card:?}");
        }
        assert!(!cable_flag_off(Switch::Off, "06a8af4c912176a2", None));
        assert!(!cable_flag_off(Switch::On, CABLE_MESH, Some(AmdGen::Rdna3)));
    }

    /// That one field changes, and with it the state's text, which is in the blob's name.
    #[test]
    fn the_state_without_the_flag_has_a_name_of_its_own() {
        let mut state = GraphicsState::of_the_gbuffer();
        assert!(state.without_conservative().is_none());
        let plain = state.describe();
        state.rasterizer.ConservativeRaster = D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON;
        assert_ne!(state.describe(), plain);
        assert_eq!(state.without_conservative().expect("it asks for it").describe(), plain);
    }
}

#[cfg(test)]
mod user_word_tests {
    use super::{UserWord, user_words};
    use larp_shader::RootType;
    use larp_shader::emit::{USER_VIEW_BIAS, USER_VIEW_END, UserData};

    /// What a bind wrote at a user-data dword before the words were laid out: the program's
    /// entry looked at for its kind at each bind (`crate::draw`'s `bind`), with `made` the
    /// tables' list offsets of that bind.
    fn before(u: &UserData, made: &[(u8, u32)]) -> String {
        if u.root == RootType::Other(USER_VIEW_BIAS) {
            return format!("bias {}", u.slot);
        }
        if u.root == RootType::Other(USER_VIEW_END) {
            return format!("end {} {}", u.slot, u.slot == 3);
        }
        if let RootType::Other(kind) = u.root {
            return format!("host {kind} {} {}", u.slot, u.dword);
        }
        match made.iter().find(|m| m.0 == u.slot && u.root == RootType::Table) {
            Some(&(_, offset)) => format!("offset {offset}"),
            None => format!("value {} {:?} {}", u.slot, u.root, u.dword),
        }
    }

    /// The same from a laid-out word.
    fn after(w: UserWord, made: &[(u8, u32)]) -> (u32, String) {
        match w {
            UserWord::Bias { index, slot } => (index, format!("bias {slot}")),
            UserWord::End { index, slot, biased } => (index, format!("end {slot} {biased}")),
            UserWord::Host { index, kind, slot, dword } => (index, format!("host {kind} {slot} {dword}")),
            UserWord::Table { index, slot, dword } => match made.iter().find(|m| m.0 == slot) {
                Some(&(_, offset)) => (index, format!("offset {offset}")),
                None => (index, format!("value {slot} {:?} {dword}", RootType::Table)),
            },
            UserWord::Value { index, slot, root, dword } => (index, format!("value {slot} {root:?} {dword}")),
        }
    }

    #[test]
    fn laid_out_words_write_what_the_bind_wrote() {
        let data = [
            UserData { index: 0, slot: 3, root: RootType::Other(USER_VIEW_BIAS), dword: 0 },
            UserData { index: 1, slot: 4, root: RootType::Other(7), dword: 2 },
            UserData { index: 2, slot: 5, root: RootType::Table, dword: 0 },
            UserData { index: 3, slot: 6, root: RootType::Table, dword: 1 },
            UserData { index: 4, slot: 5, root: RootType::Constants, dword: 3 },
            UserData { index: 5, slot: 8, root: RootType::Descriptor, dword: 1 },
            UserData { index: 6, slot: 3, root: RootType::Other(USER_VIEW_END), dword: 0 },
            UserData { index: 7, slot: 4, root: RootType::Other(USER_VIEW_END), dword: 0 },
        ];
        let words = user_words(&data);
        assert_eq!(words.len(), data.len());
        // A list made for slot 5 (and one for slot 9 no word reads), none for slot 6: slot 5's
        // constants are the title's value, not the list's offset.
        for made in [vec![], vec![(5u8, 640u32), (9, 8)], vec![(6, 16)]] {
            for (u, &w) in data.iter().zip(&words) {
                assert_eq!(after(w, &made), (u.index, before(u, &made)), "{u:?} with {made:?}");
            }
        }
    }
}

#[cfg(test)]
mod plan_block_tests {
    use super::{Plan, Translated};
    use larp_shader::emit::{EVERY_ENTRY, HostShader, UserData};
    use larp_shader::{ResourceType, RootType, UsedResource};

    fn used(slot: u8, entry: u32, kind: ResourceType) -> UsedResource {
        UsedResource { kind, root: RootType::Table, table_offset_dwords: entry * 8, lower_bound: 0, stride: 0, dwords: 8, user_data: 0, slot }
    }

    /// Three tables (entries named, halves, slots alone, the whole table as slots) and one the
    /// stage reads only the dword of: each table's runs in the plan's blocks are its own.
    #[test]
    fn a_tables_metadata_in_the_plans_blocks_is_its_own() {
        let host = HostShader {
            stage: larp_shader::HwStage::Ps,
            dxil: Vec::new(),
            user_data: vec![UserData { index: 0, slot: 9, root: RootType::Table, dword: 0 }],
            samplers: Vec::new(),
            static_samplers: Vec::new(),
            root_cbvs: Vec::new(),
            root_srvs: Vec::new(),
            root_uavs: Vec::new(),
            root_indexed_views: Vec::new(),
            half_views: vec![(3, 16), (3, 8), (3, 16)],
            half_accesses: 0,
            lds_meetings: [0; 2],
            constant_reads: Vec::new(),
            slot_views: vec![(2, 70), (2, 1), (4, EVERY_ENTRY)],
        };
        let t = Translated {
            code: super::super::kept::Code::fixed(Vec::new()),
            host,
            used: vec![
                used(2, 0, ResourceType::Srv),
                used(2, 70, ResourceType::Uav),
                used(3, 2, ResourceType::Cbv),
                used(3, 2, ResourceType::Srv),
                used(4, 5, ResourceType::Srv),
            ],
            stores: false,
            stores_by_address: false,
            stores_images: false,
            threads: None,
            replaced: false,
            records_keep: None,
        };
        let plan = Plan::of(&t);
        let slots: Vec<u8> = plan.tables.iter().map(|t| t.slot).collect();
        assert_eq!(slots, [2, 3, 4, 9]);
        let [a, b, c, d] = &plan.tables[..] else { unreachable!() };
        // Slot 2: entries 0 and 70 named; 1 and 70 taken as slots alone.
        assert_eq!(plan.named(a).len(), 71);
        assert_eq!((plan.named(a)[0], plan.named(a)[70]), (Some(ResourceType::Srv), Some(ResourceType::Uav)));
        assert_eq!(plan.named_bits(a), [1, 1 << 6]);
        assert_eq!(plan.slot_bits(a), [1 << 1, 1 << 6]);
        assert!(a.slot_alone && !a.every_slot && a.fixed_picks && plan.halves(a).is_empty());
        // Slot 3: entry 2 named by its first kind; halves through entries 1 and 2, in order, once.
        assert_eq!(plan.named(b), [None, None, Some(ResourceType::Cbv)]);
        assert_eq!(plan.named_bits(b), [1 << 2]);
        assert_eq!(plan.halves(b), [1, 2]);
        assert_eq!(plan.half_dwords(b), [16, 8, 16]);
        assert!(plan.slot_bits(b).is_empty() && !b.slot_alone);
        // Slot 4: every entry a slot alone, no bits of its own.
        assert!(c.every_slot && !c.slot_alone && plan.slot_bits(c).is_empty());
        assert_eq!(plan.named_bits(c), [1 << 5]);
        // Slot 9: its dword alone.
        assert!(plan.named(d).is_empty() && plan.named_bits(d).is_empty() && plan.halves(d).is_empty());
    }
}

#[cfg(test)]
mod scene_target_tests {
    use super::*;

    #[test]
    fn only_the_scenes_own_targets_may_miss_a_draw() {
        let of = |formats: &[i32], blended| {
            let formats: Vec<DXGI_FORMAT> = formats.iter().map(|&f| DXGI_FORMAT(f)).collect();
            scene_targets(&formats, blended)
        };
        assert!(of(&[29, 28, 28, 28, 28, 28], false) && of(&[29, 28, 28, 28, 34, 28], false));
        assert!(of(&[10], true) && of(&[41, 61, 61], false));
        // Lit into the scene unblended (sky, water), terrain, mirrors, entity masks, a bake's
        // five, depth alone.
        for formats in [&[10][..], &[10, 42], &[26], &[28, 49], &[86, 56], &[29, 28, 28, 28, 28], &[28], &[]] {
            assert!(!of(formats, false), "{formats:?}");
        }
        assert!(!of(&[26], true) && !of(&[28], true));
    }

    #[test]
    fn a_draw_without_the_scenes_depth_is_waited_for() {
        let mut state = GraphicsState::default();
        state.targets.NumRenderTargets = 3;
        state.targets.RTFormats[..3].copy_from_slice(&[DXGI_FORMAT(41), DXGI_FORMAT(61), DXGI_FORMAT(61)]);
        state.depth.DepthEnable = true.into();
        assert!(!state.draws_scene(), "no depth format");
        state.depth_format = DXGI_FORMAT_D32_FLOAT;
        assert!(state.draws_scene());
        state.depth.DepthEnable = false.into();
        assert!(!state.draws_scene());
    }
}

#[cfg(test)]
mod name_tests {
    use super::*;

    /// A list of made pipelines from a start with the cascades' shared pipelines is not one for a
    /// start without them.
    #[test]
    fn the_cascades_shared_pipelines_are_in_the_lists_settings() {
        assert_ne!(name_settings_with(true), name_settings_with(false));
        assert_eq!(name_settings(), name_settings_with(super::super::dynbias::on()));
    }

    /// Pipelines of one name are one object: a change of any field is another name.
    #[test]
    fn every_field_of_the_state_is_in_its_text() {
        let state = GraphicsState::of_the_gbuffer();
        let (text, mut count) = (state.describe(), 0u8);
        state.patched(&[]).each_field(|_| count += 1);
        assert_eq!(state.patched(&[]).describe(), text);
        for field in 0..count {
            let mut now = Vec::new();
            state.patched(&[]).each_field(|n| now.push(*n));
            let changed = state.patched(&[(field, now[usize::from(field)] ^ 1)]);
            assert_ne!(changed.describe(), text, "field {field}");
        }
    }

    /// Equal states are one record; one that differs in any field or in the vertex input is another.
    #[test]
    fn equal_states_are_one_record() {
        use std::sync::Arc;
        let input = |name: &str, change: fn(&mut D3D12_INPUT_ELEMENT_DESC)| {
            let names = vec![CString::new(name).unwrap()];
            let mut input = D3D12_INPUT_ELEMENT_DESC { SemanticName: PCSTR(names[0].as_ptr().cast()), ..Default::default() };
            change(&mut input);
            GraphicsState { names, inputs: vec![input], ..GraphicsState::of_the_gbuffer() }
        };
        let one = |state| one_state(Box::new(state));
        let first = one(input("A", |_| {}));
        assert!(Arc::ptr_eq(&first, &one(input("A", |_| {}))));
        let mut fields = Vec::new();
        first.patched(&[]).each_field(|n| fields.push(*n));
        let others = (0..fields.len()).map(|at| first.patched(&[(at as u8, fields[at] ^ 1)])).chain([
            input("B", |_| {}),
            input("A", |e| e.SemanticIndex = 1),
            input("A", |e| e.Format.0 = 1),
            input("A", |e| e.InputSlot = 1),
            input("A", |e| e.AlignedByteOffset = 1),
            input("A", |e| e.InputSlotClass.0 = 1),
            input("A", |e| e.InstanceDataStepRate = 1),
            GraphicsState::of_the_gbuffer(),
            // Its depth bias set on the list, all else the same.
            GraphicsState { dynamic_bias: true, ..input("A", |_| {}) },
        ]);
        let mut all = vec![first.clone()];
        for state in others {
            let text = state.describe();
            let record = one(state);
            assert_eq!(record.describe(), text);
            assert!(all.iter().all(|r| !Arc::ptr_eq(r, &record)), "{text}");
            all.push(record);
        }
    }

    #[test]
    fn every_part_of_the_vertex_input_is_in_its_text() {
        let state = |change: fn(&mut D3D12_INPUT_ELEMENT_DESC), name: &str| {
            let names = vec![CString::new(name).unwrap()];
            let mut input = D3D12_INPUT_ELEMENT_DESC { SemanticName: PCSTR(names[0].as_ptr().cast()), ..Default::default() };
            change(&mut input);
            GraphicsState { names, inputs: vec![input], ..Default::default() }.describe()
        };
        let texts = [
            state(|_| {}, "A"),
            state(|_| {}, "B"),
            state(|e| e.SemanticIndex = 1, "A"),
            state(|e| e.Format.0 = 1, "A"),
            state(|e| e.InputSlot = 1, "A"),
            state(|e| e.AlignedByteOffset = 1, "A"),
            state(|e| e.InputSlotClass.0 = 1, "A"),
            state(|e| e.InstanceDataStepRate = 1, "A"),
        ];
        assert_eq!(texts.iter().collect::<std::collections::HashSet<_>>().len(), texts.len());
    }
}

#[cfg(test)]
#[path = "dynbias_tests.rs"]
mod dynbias_tests;
#[cfg(test)]
pub(crate) use dynbias_tests::draws_for_test;

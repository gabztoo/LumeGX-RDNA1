//! Title pipeline creation: parse the title's graphics,
//! compute or stream description, hash its programs, pack its fixed state
//! into the journal's key words and enqueue translation. No host pipeline
//! is made here; the result is a [`Template`] the title's pipeline object
//! carries, resolved to a host pipeline at first draw (`pso::resolve`).
//!
//! The description layouts are the D3D12 ones with the console head:
//! `{root, stages[5]}` for graphics, `{root, stage}` for compute, a stream of
//! subobjects (console numbering: amplification 23, mesh 24) aligned to 8
//! bytes with each payload at its own alignment. Fixed state follows the
//! standard layouts; a console-only difference shows up as a failed parse.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString, c_void};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCIL_DESC1,
    D3D12_DEPTH_STENCIL_DESC2, D3D12_FILL_MODE_WIREFRAME, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_INPUT_CLASSIFICATION,
    D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC, D3D12_RASTERIZER_DESC, D3D12_RT_FORMAT_ARRAY, D3D12_SHADER_BYTECODE,
    D3D12_STREAM_OUTPUT_DESC, D3D12_VIEW_INSTANCING_DESC,
};
use windows::core::PCSTR;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::key::{ComputeKey, GraphicsKey, Hash, VertexStage};

/// The program stages a title pipeline can carry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Vs,
    Ps,
    Ds,
    Hs,
    Gs,
    Amplification,
    Mesh,
    Compute,
}

/// One program to translate: the title's container as it was given.
#[derive(Debug, Clone, Copy)]
pub struct Program<'a> {
    pub stage: Stage,
    /// `blake3` of the container.
    pub hash: Hash,
    pub container: &'a [u8],
}

/// Takes programs for translation. Called on the title's thread at pipeline
/// creation, once per distinct program hash; it must only enqueue.
pub trait Translate: Sync {
    fn enqueue(&self, program: Program<'_>);
}

static TRANSLATE: OnceLock<&'static dyn Translate> = OnceLock::new();
static QUEUED: Mutex<Option<HashSet<Hash>>> = Mutex::new(None);

/// Says who translates (the shader lane, or a test). Only the first call counts.
pub fn use_translator(translate: &'static dyn Translate) {
    let _ = TRANSLATE.set(translate);
}

/// `blake3` of a container: the program's content hash.
pub fn program_hash(container: &[u8]) -> Hash {
    *blake3::hash(container).as_bytes()
}

/// Key capability bit (above the translator's 32 key bits): the host sets depth bias per draw
/// (`D3D12_OPTIONS16.DynamicDepthBiasSupported`), so pipelines differing only in it share one host pipeline built with
/// `D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS`, and the draw sets the title pipeline's values (R10b). Without it
/// the values are in the key.
pub const DYNAMIC_DEPTH_BIAS: u64 = 1 << 32;

/// The layer's key capability bits for a host.
pub fn caps_bits(caps: &crate::host::Caps) -> u64 {
    let _ = caps;
    DYNAMIC_DEPTH_BIAS
}

/// Packed depth-bias values of a pipeline: dynamic on a host with [`DYNAMIC_DEPTH_BIAS`], in the key elsewhere.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DepthBias {
    pub bias: i32,
    pub clamp: f32,
    pub slope: f32,
}

/// Key flag bits (`GraphicsKey::flags`).
pub mod flags {
    /// The sample mask is not all ones (its value is in the template).
    pub const SAMPLE_MASK: u32 = 1;
    /// The pipeline has a tessellation or geometry stage.
    pub const GEOMETRY_STAGES: u32 = 1 << 1;
    /// The pipeline has stream output.
    pub const STREAM_OUT: u32 = 1 << 2;
    /// The pipeline uses view instancing.
    pub const VIEW_INSTANCING: u32 = 1 << 3;
    /// The title's own pipeline flags sit from this bit up.
    pub const TITLE_SHIFT: u32 = 8;
}

/// The title's primitive-topology values, as its stream carries them (P1
/// 2.6): the D3D12 topology types 0..=4, and 19 for the console rect list.
pub mod topology {
    pub const UNDEFINED: u8 = 0;
    pub const POINT: u8 = 1;
    pub const LINE: u8 = 2;
    pub const TRIANGLE: u8 = 3;
    pub const PATCH: u8 = 4;
    pub const RECT_LIST: u8 = 19;

    /// The value the title's table (`dword_1461EDAAC`) gives for a primitive
    /// kind index: 7..=16 are the patch kinds (the control-point count is
    /// not in the value), 17 is the rect list, 18 is a patch, 19 and 20 are
    /// triangles; an index past 20 is a patch.
    pub const fn of_title_index(index: u8) -> u8 {
        match index {
            0 => UNDEFINED,
            1 => POINT,
            2 | 3 => LINE,
            4..=6 | 19 | 20 => TRIANGLE,
            17 => RECT_LIST,
            _ => PATCH,
        }
    }

    /// The host `D3D12_PRIMITIVE_TOPOLOGY_TYPE` for a key value: the rect
    /// list is drawn as triangles (its key value stays 19, so it is a
    /// different pipeline from a triangle list).
    pub const fn host_type(value: u8) -> i32 {
        match value {
            RECT_LIST => TRIANGLE as i32,
            v => v as i32,
        }
    }
}

/// Checks a topology value of a description and returns its key byte;
/// anything but the title's values is refused.
pub fn topology_key(value: i32) -> Result<u8, TemplateError> {
    match value {
        0..=4 | 19 => Ok(value as u8),
        other => Err(TemplateError::UnknownTopology(other)),
    }
}

/// One element of a title input layout (`D3D12_INPUT_ELEMENT_DESC`), owned.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct InputElement {
    pub name: String,
    pub index: u32,
    /// `DXGI_FORMAT`.
    pub format: i32,
    pub slot: u32,
    /// Byte offset in the slot's vertex, or `D3D12_APPEND_ALIGNED_ELEMENT`.
    pub offset: u32,
    /// `D3D12_INPUT_CLASSIFICATION`: per vertex 0, per instance 1.
    pub class: i32,
    pub step: u32,
}

/// A title input layout, kept for the host pipelines that use it: its elements and their D3D12 form, which points at
/// the owned names.
pub struct InputLayout {
    pub elements: Vec<InputElement>,
    _names: Vec<CString>,
    descs: Vec<D3D12_INPUT_ELEMENT_DESC>,
}

// SAFETY: the descriptions point only at the layout's own names, which never change or move (each `CString` owns its
// heap bytes) while the layout lives.
unsafe impl Send for InputLayout {}
// SAFETY: as above; nothing is written after creation.
unsafe impl Sync for InputLayout {}

impl InputLayout {
    fn new(elements: Vec<InputElement>) -> Self {
        let names: Vec<CString> = elements.iter().map(|e| CString::new(e.name.clone()).unwrap_or_default()).collect();
        let descs = elements
            .iter()
            .zip(&names)
            .map(|(e, n)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(n.as_ptr().cast()),
                SemanticIndex: e.index,
                Format: DXGI_FORMAT(e.format),
                InputSlot: e.slot,
                AlignedByteOffset: e.offset,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION(e.class),
                InstanceDataStepRate: e.step,
            })
            .collect();
        InputLayout { elements, _names: names, descs }
    }

    /// The D3D12 description; borrows the layout.
    pub fn desc(&self) -> D3D12_INPUT_LAYOUT_DESC {
        D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: self.descs.as_ptr(), NumElements: self.descs.len() as u32 }
    }

    /// Whether the layout gives input `name` (any case, as D3D12 matches semantics) with index `index`.
    pub fn gives(&self, name: &str, index: u32) -> bool {
        self.elements.iter().any(|e| e.index == index && e.name.eq_ignore_ascii_case(name))
    }
}

/// The input layouts pipelines named, by content hash (a key holds only the hash).
static INPUT_LAYOUTS: Mutex<Option<HashMap<Hash, Arc<InputLayout>>>> = Mutex::new(None);

/// The input layout of content hash `hash`, once a pipeline named it in this process.
pub fn input_layout(hash: &Hash) -> Option<Arc<InputLayout>> {
    INPUT_LAYOUTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(hash).cloned()
}

/// The content hash of `elements` (all zero for none), kept for [`input_layout`].
pub fn intern_input_layout(elements: Vec<InputElement>) -> Hash {
    if elements.is_empty() {
        return [0; 32];
    }
    let mut h = blake3::Hasher::new();
    h.update(b"lgx-input-layout");
    for e in &elements {
        h.update(&(e.name.len() as u32).to_le_bytes());
        h.update(e.name.to_ascii_uppercase().as_bytes());
        for w in [e.index, e.format as u32, e.slot, e.offset, e.class as u32, e.step] {
            h.update(&w.to_le_bytes());
        }
    }
    let hash = *h.finalize().as_bytes();
    let mut map = INPUT_LAYOUTS.lock().unwrap_or_else(|e| e.into_inner());
    map.get_or_insert_with(HashMap::new).entry(hash).or_insert_with(|| Arc::new(InputLayout::new(elements)));
    hash
}

/// The elements of a title input layout description (as `mesh_build_vertex_decl` 0x14086FA70 fills it: one 32-byte
/// `D3D12_INPUT_ELEMENT_DESC` per fetch attribute).
///
/// # Safety
/// `d` holds `NumElements` readable elements whose names are null or NUL-terminated strings, valid for the call.
unsafe fn input_elements(d: &D3D12_INPUT_LAYOUT_DESC) -> Result<Vec<InputElement>, TemplateError> {
    if d.NumElements == 0 {
        return Ok(Vec::new());
    }
    if d.pInputElementDescs.is_null() || d.NumElements > 32 {
        return Err(TemplateError::BadInputLayout);
    }
    // SAFETY: per the caller.
    let descs = unsafe { std::slice::from_raw_parts(d.pInputElementDescs, d.NumElements as usize) };
    descs
        .iter()
        .map(|e| {
            if e.SemanticName.is_null() {
                return Err(TemplateError::BadInputLayout);
            }
            // SAFETY: per the caller, a NUL-terminated name.
            let name = unsafe { CStr::from_ptr(e.SemanticName.0.cast()) }.to_string_lossy().into_owned();
            Ok(InputElement {
                name,
                index: e.SemanticIndex,
                format: e.Format.0,
                slot: e.InputSlot,
                offset: e.AlignedByteOffset,
                class: e.InputSlotClass.0,
                step: e.InstanceDataStepRate,
            })
        })
        .collect()
}

/// What a title graphics pipeline fixes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GraphicsTemplate {
    /// The vertex-side program; with an amplification stage the mesh hash is
    /// `blake3("lgx-as-ms", as, ms)`.
    pub vertex: VertexStage,
    /// All zero when the pipeline has no pixel program.
    pub ps: Hash,
    /// Tessellation and geometry programs (domain, hull, geometry).
    pub dhg: [Option<Hash>; 3],
    pub blend: [u32; 8],
    pub rasterizer: u32,
    pub depth_stencil: u32,
    pub rtv: [u8; 8],
    pub dsv: u8,
    pub samples: u8,
    pub quality: u8,
    pub topology: u8,
    pub strip_cut: u8,
    pub flags: u32,
    pub sample_mask: u32,
    pub depth_bias: DepthBias,
    /// Front and back stencil faces (in the key as a digest only), for building the host pipeline.
    pub stencil: [Face; 2],
    /// The title's input layout's content hash ([`input_layout`]), all zero for none.
    pub input: Hash,
}

impl GraphicsTemplate {
    /// The journal key, for the layer's ABI version and device capability bits.
    pub fn key(&self, abi: u32, caps: u64) -> GraphicsKey {
        GraphicsKey {
            abi,
            caps,
            vertex: self.vertex,
            ps: self.ps,
            blend: self.blend,
            rasterizer: self.rasterizer,
            depth_stencil: self.depth_stencil,
            rtv: self.rtv,
            dsv: self.dsv,
            samples: self.samples,
            quality: self.quality,
            topology: self.topology,
            strip_cut: self.strip_cut,
            flags: self.flags,
            bias: if caps & DYNAMIC_DEPTH_BIAS != 0 {
                [0; 3]
            } else {
                [self.depth_bias.bias as u32, self.depth_bias.slope.to_bits(), self.depth_bias.clamp.to_bits()]
            },
            input: self.input,
        }
    }
}

/// What a title compute pipeline fixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputeTemplate {
    pub cs: Hash,
}

impl ComputeTemplate {
    pub fn key(&self, abi: u32, caps: u64) -> ComputeKey {
        ComputeKey { abi, caps, cs: self.cs }
    }
}

/// Lives in a boxed pipeline object, so the size difference costs nothing.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum Template {
    Graphics(GraphicsTemplate),
    Compute(ComputeTemplate),
}

/// A description that cannot be a pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("no description")]
    NoDesc,
    #[error("stream subobject {0} is not known")]
    UnknownSubobject(u32),
    #[error("stream ends inside a subobject")]
    ShortStream,
    #[error("a program has a size but no address")]
    BadBytecode,
    #[error("primitive topology {0} is not one of the title's (0..=4, 19)")]
    UnknownTopology(i32),
    #[error("graphics pipeline with neither a vertex nor a mesh program")]
    NoVertexStage,
    #[error("an input layout without elements or names, or with more than 32")]
    BadInputLayout,
}

/// A parsed description: the template and the programs it names.
#[derive(Debug)]
pub struct Parsed<'a> {
    pub template: Template,
    pub programs: Vec<Program<'a>>,
}

impl Parsed<'_> {
    /// Enqueues each program not queued before, through the translator
    /// given to [`use_translator`] (none: nothing is queued).
    pub fn enqueue(&self) {
        let Some(translate) = TRANSLATE.get() else { return };
        let mut queued = QUEUED.lock().unwrap_or_else(|e| e.into_inner());
        let queued = queued.get_or_insert_with(HashSet::new);
        for program in &self.programs {
            if queued.insert(program.hash) {
                translate.enqueue(*program);
            }
        }
    }
}

const VS: usize = 0;
const PS: usize = 1;
const DS: usize = 2;
const HS: usize = 3;
const GS: usize = 4;
const AS: usize = 5;
const MS: usize = 6;
const CS: usize = 7;
const STAGES: [Stage; 8] =
    [Stage::Vs, Stage::Ps, Stage::Ds, Stage::Hs, Stage::Gs, Stage::Amplification, Stage::Mesh, Stage::Compute];

/// One face's stencil operations and masks, as the description gave them (the key keeps only a digest of them).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Face {
    pub fail: i32,
    pub depth_fail: i32,
    pub pass: i32,
    pub func: i32,
    pub read: u8,
    pub write: u8,
}

#[derive(Clone, Copy, Default)]
struct Ds {
    depth: bool,
    write: bool,
    func: i32,
    stencil: bool,
    bounds: bool,
    front: Face,
    back: Face,
}

/// What the description said, before packing.
struct Accum<'a> {
    code: [Option<&'a [u8]>; 8],
    blend: D3D12_BLEND_DESC,
    sample_mask: u32,
    raster: D3D12_RASTERIZER_DESC,
    ds: Ds,
    strip_cut: i32,
    topology: i32,
    rtv: D3D12_RT_FORMAT_ARRAY,
    dsv: DXGI_FORMAT,
    sample: DXGI_SAMPLE_DESC,
    flags: i32,
    view_instancing: bool,
    stream_out: bool,
    input: Vec<InputElement>,
}

impl Default for Accum<'_> {
    fn default() -> Self {
        Self {
            code: [None; 8],
            blend: D3D12_BLEND_DESC::default(),
            sample_mask: u32::MAX,
            // (D3D12's default clips.)
            raster: D3D12_RASTERIZER_DESC { DepthClipEnable: true.into(), ..Default::default() },
            ds: Ds::default(),
            strip_cut: 0,
            topology: 0,
            rtv: D3D12_RT_FORMAT_ARRAY::default(),
            dsv: DXGI_FORMAT(0),
            sample: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            flags: 0,
            view_instancing: false,
            stream_out: false,
            input: Vec::new(),
        }
    }
}

/// The bytes of a program; `None` for an empty one.
///
/// # Safety
/// A non-null address in `bc` points at `bc.BytecodeLength` readable bytes
/// that stay valid and unchanged for `'a`.
unsafe fn code<'a>(bc: &D3D12_SHADER_BYTECODE) -> Result<Option<&'a [u8]>, TemplateError> {
    if bc.BytecodeLength == 0 {
        return Ok(None);
    }
    if bc.pShaderBytecode.is_null() {
        return Err(TemplateError::BadBytecode);
    }
    // SAFETY: per the caller.
    Ok(Some(unsafe { std::slice::from_raw_parts(bc.pShaderBytecode.cast(), bc.BytecodeLength) }))
}

fn face(f: &windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_STENCILOP_DESC, read: u8, write: u8) -> Face {
    Face {
        fail: f.StencilFailOp.0,
        depth_fail: f.StencilDepthFailOp.0,
        pass: f.StencilPassOp.0,
        func: f.StencilFunc.0,
        read,
        write,
    }
}

fn ds_of(d: &D3D12_DEPTH_STENCIL_DESC) -> Ds {
    Ds {
        depth: d.DepthEnable.as_bool(),
        write: d.DepthWriteMask.0 != 0,
        func: d.DepthFunc.0,
        stencil: d.StencilEnable.as_bool(),
        bounds: false,
        front: face(&d.FrontFace, d.StencilReadMask, d.StencilWriteMask),
        back: face(&d.BackFace, d.StencilReadMask, d.StencilWriteMask),
    }
}

fn ds1_of(d: &D3D12_DEPTH_STENCIL_DESC1) -> Ds {
    Ds {
        depth: d.DepthEnable.as_bool(),
        write: d.DepthWriteMask.0 != 0,
        func: d.DepthFunc.0,
        stencil: d.StencilEnable.as_bool(),
        bounds: d.DepthBoundsTestEnable.as_bool(),
        front: face(&d.FrontFace, d.StencilReadMask, d.StencilWriteMask),
        back: face(&d.BackFace, d.StencilReadMask, d.StencilWriteMask),
    }
}

fn ds2_of(d: &D3D12_DEPTH_STENCIL_DESC2) -> Ds {
    let one = |f: &windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_STENCILOP_DESC1| Face {
        fail: f.StencilFailOp.0,
        depth_fail: f.StencilDepthFailOp.0,
        pass: f.StencilPassOp.0,
        func: f.StencilFunc.0,
        read: f.StencilReadMask,
        write: f.StencilWriteMask,
    };
    Ds {
        depth: d.DepthEnable.as_bool(),
        write: d.DepthWriteMask.0 != 0,
        func: d.DepthFunc.0,
        stencil: d.StencilEnable.as_bool(),
        bounds: d.DepthBoundsTestEnable.as_bool(),
        front: one(&d.FrontFace),
        back: one(&d.BackFace),
    }
}

/// Packs the blend state of each render target into one word (see the
/// layout in the code); render targets past `count` and unused fields are zero.
pub fn pack_blend(blend: &D3D12_BLEND_DESC, count: usize) -> [u32; 8] {
    let mut words = [0; 8];
    for (i, word) in words.iter_mut().enumerate().take(count.min(8)) {
        let rt = &blend.RenderTarget[if blend.IndependentBlendEnable.as_bool() { i } else { 0 }];
        let mut w = u32::from(rt.RenderTargetWriteMask & 15) << 28;
        if rt.LogicOpEnable.as_bool() {
            // bit 1; the logic operation where blend factors would sit.
            w |= 2 | ((rt.LogicOp.0 as u32 & 31) << 2);
        } else if rt.BlendEnable.as_bool() {
            // bit 0; factors 5 bits each, operations 3 bits.
            w |= 1
                | ((rt.SrcBlend.0 as u32 & 31) << 2)
                | ((rt.DestBlend.0 as u32 & 31) << 7)
                | ((rt.BlendOp.0 as u32 & 7) << 12)
                | ((rt.SrcBlendAlpha.0 as u32 & 31) << 15)
                | ((rt.DestBlendAlpha.0 as u32 & 31) << 20)
                | ((rt.BlendOpAlpha.0 as u32 & 7) << 25);
        }
        *word = w;
    }
    words
}

/// Packs the rasterizer state that stays in the key: solid (0), cull (2-3),
/// front-face winding (4), depth clip (5), multisample (6), antialiased
/// lines (7), conservative mode (8-9), forced sample count (10-14), alpha to
/// coverage (15). Depth bias values are dynamic and not packed.
pub fn pack_rasterizer(r: &D3D12_RASTERIZER_DESC, alpha_to_coverage: bool) -> u32 {
    // (No fill mode given is D3D12's default, solid.)
    u32::from(r.FillMode != D3D12_FILL_MODE_WIREFRAME)
        | (((r.CullMode.0 as u32).saturating_sub(1) & 3) << 2)
        | (u32::from(r.FrontCounterClockwise.as_bool()) << 4)
        | (u32::from(r.DepthClipEnable.as_bool()) << 5)
        | (u32::from(r.MultisampleEnable.as_bool()) << 6)
        | (u32::from(r.AntialiasedLineEnable.as_bool()) << 7)
        | ((r.ConservativeRaster.0 as u32 & 3) << 8)
        | ((r.ForcedSampleCount & 31) << 10)
        | (u32::from(alpha_to_coverage) << 15)
}

fn pack_ds(d: &Ds) -> u32 {
    let mut w = u32::from(d.depth)
        | (u32::from(d.write) << 1)
        | ((d.func.saturating_sub(1) as u32 & 7) << 2)
        | (u32::from(d.stencil) << 5)
        | (u32::from(d.bounds) << 6);
    if d.stencil {
        // Stencil operations and masks do not fit: a 25-bit digest of them.
        let mut bytes = Vec::with_capacity(28);
        for f in [&d.front, &d.back] {
            for v in [f.fail, f.depth_fail, f.pass, f.func] {
                bytes.push(v as u8);
            }
            bytes.extend([f.read, f.write]);
        }
        let digest = blake3::hash(&bytes);
        let top = u32::from_le_bytes([digest.as_bytes()[0], digest.as_bytes()[1], digest.as_bytes()[2], digest.as_bytes()[3]]);
        w |= (top >> 7) << 7;
    }
    w
}

fn mesh_hash(amplification: &Hash, mesh: &Hash) -> Hash {
    let mut h = blake3::Hasher::new();
    h.update(b"lgx-as-ms");
    h.update(amplification);
    h.update(mesh);
    *h.finalize().as_bytes()
}

impl<'a> Accum<'a> {
    fn finish(self) -> Result<Parsed<'a>, TemplateError> {
        let programs: Vec<Program<'a>> = self
            .code
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.map(|container| Program { stage: STAGES[i], hash: program_hash(container), container }))
            .collect();
        let hash_of = |slot: usize| programs.iter().find(|p| p.stage == STAGES[slot]).map(|p| p.hash);
        if let Some(cs) = hash_of(CS) {
            return Ok(Parsed { template: Template::Compute(ComputeTemplate { cs }), programs });
        }
        let vertex = match (hash_of(MS), hash_of(AS), hash_of(VS)) {
            (Some(ms), Some(a), _) => VertexStage::Ms(mesh_hash(&a, &ms)),
            (Some(ms), None, _) => VertexStage::Ms(ms),
            (None, _, Some(vs)) => VertexStage::Vs(vs),
            (None, _, None) => return Err(TemplateError::NoVertexStage),
        };
        let count = (self.rtv.NumRenderTargets as usize).min(8);
        let mut rtv = [0u8; 8];
        for (d, f) in rtv.iter_mut().zip(&self.rtv.RTFormats).take(count) {
            *d = f.0 as u8;
        }
        let dhg = [hash_of(DS), hash_of(HS), hash_of(GS)];
        let mut key_flags = (self.flags as u32) << flags::TITLE_SHIFT;
        if self.sample_mask != u32::MAX {
            key_flags |= flags::SAMPLE_MASK;
        }
        if dhg.iter().any(Option::is_some) {
            key_flags |= flags::GEOMETRY_STAGES;
        }
        if self.stream_out {
            key_flags |= flags::STREAM_OUT;
        }
        if self.view_instancing {
            key_flags |= flags::VIEW_INSTANCING;
        }
        let template = GraphicsTemplate {
            vertex,
            ps: hash_of(PS).unwrap_or([0; 32]),
            dhg,
            blend: pack_blend(&self.blend, count),
            rasterizer: pack_rasterizer(&self.raster, self.blend.AlphaToCoverageEnable.as_bool()),
            depth_stencil: pack_ds(&self.ds),
            rtv,
            dsv: self.dsv.0 as u8,
            samples: self.sample.Count.max(1) as u8,
            quality: self.sample.Quality.min(255) as u8,
            topology: topology_key(self.topology)?,
            strip_cut: self.strip_cut as u8,
            flags: key_flags,
            sample_mask: self.sample_mask,
            depth_bias: DepthBias {
                bias: self.raster.DepthBias,
                clamp: self.raster.DepthBiasClamp,
                slope: self.raster.SlopeScaledDepthBias,
            },
            stencil: [self.ds.front, self.ds.back],
            input: intern_input_layout(self.input),
        };
        Ok(Parsed { template: Template::Graphics(template), programs })
    }
}

/// Parses a console graphics description.
///
/// # Safety
/// `desc` is null or points at the title's description, whose programs and
/// arrays stay valid and unchanged for `'a`.
pub unsafe fn parse_graphics<'a>(desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC) -> Result<Parsed<'a>, TemplateError> {
    // SAFETY: per the caller.
    let d = unsafe { desc.as_ref() }.ok_or(TemplateError::NoDesc)?;
    let mut a = Accum::default();
    for (slot, bc) in [&d.VS, &d.PS, &d.DS, &d.HS, &d.GS].into_iter().enumerate() {
        // SAFETY: per the caller.
        a.code[slot] = unsafe { code(bc) }?;
    }
    a.stream_out = d.StreamOutput.NumEntries != 0 || d.StreamOutput.NumStrides != 0;
    a.blend = d.BlendState;
    a.sample_mask = d.SampleMask;
    a.raster = d.RasterizerState;
    a.ds = ds_of(&d.DepthStencilState);
    a.strip_cut = d.IBStripCutValue.0;
    a.topology = d.PrimitiveTopologyType.0;
    a.rtv.NumRenderTargets = d.NumRenderTargets;
    a.rtv.RTFormats = d.RTVFormats;
    a.dsv = d.DSVFormat;
    a.sample = d.SampleDesc;
    a.flags = d.Flags.0;
    // SAFETY: per the caller.
    a.input = unsafe { input_elements(&d.InputLayout) }?;
    a.finish()
}

/// Parses a console compute description.
///
/// # Safety
/// As [`parse_graphics`].
pub unsafe fn parse_compute<'a>(desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC) -> Result<Parsed<'a>, TemplateError> {
    // SAFETY: per the caller.
    let d = unsafe { desc.as_ref() }.ok_or(TemplateError::NoDesc)?;
    let mut a = Accum::default();
    // SAFETY: per the caller.
    a.code[CS] = unsafe { code(&d.CS) }?;
    a.finish()
}

const fn align_up(v: usize, to: usize) -> usize {
    v.next_multiple_of(to)
}

/// Reads the payload of the subobject whose type word is at `*at`, and
/// moves `*at` to the next subobject: the payload sits at its own
/// alignment after the type word, the next subobject on 8 bytes.
///
/// # Safety
/// `stream` points at `len` readable bytes.
unsafe fn payload<T: Copy>(stream: *const u8, len: usize, at: &mut usize) -> Result<T, TemplateError> {
    let start = align_up(*at + 4, align_of::<T>());
    let end = start + size_of::<T>();
    if end > len {
        return Err(TemplateError::ShortStream);
    }
    *at = align_up(end, 8);
    // SAFETY: bounds checked above; the payload may be unaligned in memory.
    Ok(unsafe { stream.add(start).cast::<T>().read_unaligned() })
}

/// Parses a stream of `len` bytes.
///
/// # Safety
/// `stream` is null or points at `len` readable bytes, and the programs it
/// names stay valid and unchanged for `'a`.
pub unsafe fn parse_stream<'a>(stream: *const c_void, len: usize) -> Result<Parsed<'a>, TemplateError> {
    if stream.is_null() {
        return Err(TemplateError::NoDesc);
    }
    let stream = stream.cast::<u8>();
    let mut a = Accum::default();
    let mut at = 0;
    while at + 4 <= len {
        // SAFETY: four bytes at `at` are inside the stream.
        let kind = unsafe { stream.add(at).cast::<u32>().read_unaligned() };
        macro_rules! read {
            ($t:ty) => {
                // SAFETY: the stream is `len` readable bytes.
                unsafe { payload::<$t>(stream, len, &mut at) }?
            };
        }
        match kind {
            0 => drop(read!(*const c_void)),
            1..=6 | 23 | 24 => {
                let slot = match kind {
                    1..=5 => kind as usize - 1,
                    6 => CS,
                    23 => AS,
                    _ => MS,
                };
                let bc = read!(D3D12_SHADER_BYTECODE);
                // SAFETY: per the caller.
                a.code[slot] = unsafe { code(&bc) }?;
            }
            7 => {
                let so = read!(D3D12_STREAM_OUTPUT_DESC);
                a.stream_out = so.NumEntries != 0 || so.NumStrides != 0;
            }
            8 => a.blend = read!(D3D12_BLEND_DESC),
            9 => a.sample_mask = read!(u32),
            10 => a.raster = read!(D3D12_RASTERIZER_DESC),
            11 => a.ds = ds_of(&read!(D3D12_DEPTH_STENCIL_DESC)),
            12 => {
                let layout = read!(D3D12_INPUT_LAYOUT_DESC);
                // SAFETY: per the caller, the layout the title's stream builder 0x14086F090 wrote.
                a.input = unsafe { input_elements(&layout) }?;
            }
            13 => a.strip_cut = read!(i32),
            14 => a.topology = read!(i32),
            15 => a.rtv = read!(D3D12_RT_FORMAT_ARRAY),
            16 => a.dsv = read!(DXGI_FORMAT),
            17 => a.sample = read!(DXGI_SAMPLE_DESC),
            18 => drop(read!(u32)),
            19 => drop(read!(windows::Win32::Graphics::Direct3D12::D3D12_CACHED_PIPELINE_STATE)),
            20 => a.flags = read!(i32),
            21 => a.ds = ds1_of(&read!(D3D12_DEPTH_STENCIL_DESC1)),
            22 => a.view_instancing = read!(D3D12_VIEW_INSTANCING_DESC).ViewInstanceCount != 0,
            25 => a.ds = ds2_of(&read!(D3D12_DEPTH_STENCIL_DESC2)),
            other => return Err(TemplateError::UnknownSubobject(other)),
        }
    }
    a.finish()
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::*;

    use super::*;

    fn blend_on() -> D3D12_BLEND_DESC {
        let mut b = D3D12_BLEND_DESC::default();
        b.RenderTarget[0].BlendEnable = true.into();
        b.RenderTarget[0].SrcBlend = D3D12_BLEND_SRC_ALPHA;
        b.RenderTarget[0].DestBlend = D3D12_BLEND_INV_SRC_ALPHA;
        b.RenderTarget[0].BlendOp = D3D12_BLEND_OP_ADD;
        b.RenderTarget[0].RenderTargetWriteMask = 15;
        b
    }

    #[test]
    fn topology_values_follow_the_title_table() {
        use topology::*;
        // P1 2.6: indices 0..=20.
        let want = [0, 1, 2, 2, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 4, 4, 4, 19, 4, 3, 3];
        for (i, w) in want.iter().enumerate() {
            assert_eq!(of_title_index(i as u8), *w, "index {i}");
        }
        assert_eq!(of_title_index(21), PATCH);
        assert_eq!(of_title_index(200), PATCH);
        // Every value the table gives is accepted, and maps to a host type.
        for v in want {
            assert_eq!(topology_key(i32::from(v)), Ok(v));
        }
        assert_eq!(host_type(POINT), D3D12_PRIMITIVE_TOPOLOGY_TYPE_POINT.0);
        assert_eq!(host_type(LINE), D3D12_PRIMITIVE_TOPOLOGY_TYPE_LINE.0);
        assert_eq!(host_type(TRIANGLE), D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE.0);
        assert_eq!(host_type(PATCH), D3D12_PRIMITIVE_TOPOLOGY_TYPE_PATCH.0);
        assert_eq!(host_type(RECT_LIST), D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE.0);
        // Anything else is refused with its value.
        for v in [5, 7, 16, 18, 20, 21, -1] {
            assert_eq!(topology_key(v), Err(TemplateError::UnknownTopology(v)));
        }
    }

    #[test]
    fn sample_quality_is_in_the_key() {
        // A vertex program (payload at +8), then the sample description at +24.
        let stream = |quality: u32| {
            let mut s = Vec::new();
            s.extend(1u32.to_le_bytes());
            s.extend(0u32.to_le_bytes());
            let code = b"quality vs";
            s.extend((code.as_ptr() as usize).to_le_bytes());
            s.extend(code.len().to_le_bytes());
            s.extend(17u32.to_le_bytes());
            s.extend(4u32.to_le_bytes());
            s.extend(quality.to_le_bytes());
            s
        };
        let key = |q: u32| {
            let s = stream(q);
            // SAFETY: the stream is live; the program is a static string.
            let Template::Graphics(t) = unsafe { parse_stream(s.as_ptr().cast(), s.len()) }.unwrap().template else { panic!() };
            assert_eq!((t.samples, u32::from(t.quality)), (4, q));
            t.key(1, 0)
        };
        assert_ne!(key(1), key(2));
        assert_eq!(key(3), key(3));
    }

    #[test]
    fn depth_bias_is_in_the_key_unless_the_host_sets_it() {
        let code = b"bias vs";
        let mut s = Vec::new();
        s.extend(1u32.to_le_bytes());
        s.extend(0u32.to_le_bytes());
        s.extend((code.as_ptr() as usize).to_le_bytes());
        s.extend(code.len().to_le_bytes());
        // SAFETY: the stream is live; the program is a static string.
        let Template::Graphics(a) = unsafe { parse_stream(s.as_ptr().cast(), s.len()) }.unwrap().template else { panic!() };
        let b = GraphicsTemplate { depth_bias: DepthBias { bias: 4096, clamp: 0.0, slope: 2.0 }, ..a };
        assert_ne!(a.key(1, 0), b.key(1, 0), "static bias: one host pipeline per value");
        assert_eq!(b.key(1, 0).bias, [4096, 2.0f32.to_bits(), 0]);
        assert_eq!(a.key(1, DYNAMIC_DEPTH_BIAS), b.key(1, DYNAMIC_DEPTH_BIAS), "dynamic bias: one host pipeline");
        assert_eq!(b.key(1, DYNAMIC_DEPTH_BIAS).bias, [0; 3]);
    }

    #[test]
    fn blend_words_follow_state_not_noise() {
        let mut off = blend_on();
        off.RenderTarget[0].BlendEnable = false.into();
        // Factors of a disabled blend do not count.
        let mut same = off;
        same.RenderTarget[0].SrcBlend = D3D12_BLEND_ONE;
        assert_eq!(pack_blend(&off, 1), pack_blend(&same, 1));
        assert_ne!(pack_blend(&off, 1), pack_blend(&blend_on(), 1));
        // Not independent: every target takes target 0.
        let words = pack_blend(&blend_on(), 3);
        assert_eq!(words[0], words[2]);
        assert_eq!(words[3], 0);
    }

    #[test]
    fn rasterizer_words_differ_by_cull_and_fill() {
        let mut r = D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_BACK, ..Default::default() };
        let base = pack_rasterizer(&r, false);
        r.CullMode = D3D12_CULL_MODE_NONE;
        assert_ne!(base, pack_rasterizer(&r, false));
        r.CullMode = D3D12_CULL_MODE_BACK;
        r.FillMode = D3D12_FILL_MODE_WIREFRAME;
        assert_ne!(base, pack_rasterizer(&r, false));
        r.FillMode = D3D12_FILL_MODE(0);
        assert_eq!(base, pack_rasterizer(&r, false), "none given");
        r.FillMode = D3D12_FILL_MODE_SOLID;
        r.DepthBias = 5; // dynamic: not in the word
        assert_eq!(base, pack_rasterizer(&r, false));
        assert_ne!(base, pack_rasterizer(&r, true));
    }

    #[test]
    fn stencil_detail_reaches_the_word() {
        let mut d = Ds { depth: true, write: true, func: 2, stencil: true, ..Ds::default() };
        let a = pack_ds(&d);
        d.front.pass = 3;
        assert_ne!(a, pack_ds(&d));
        d.stencil = false;
        assert_eq!(pack_ds(&d) >> 7, 0);
    }

    #[test]
    fn the_input_layout_is_kept_and_keyed() {
        // A vertex program, then subobject 12 (the title's stream builder 0x14086F090 always writes it): the layout's
        // payload sits at +8 (pointer alignment).
        let code = b"input layout vs";
        let stream = |layout: &D3D12_INPUT_LAYOUT_DESC| {
            let mut s = Vec::new();
            s.extend(1u32.to_le_bytes());
            s.extend(0u32.to_le_bytes());
            s.extend((code.as_ptr() as usize).to_le_bytes());
            s.extend(code.len().to_le_bytes());
            s.extend(12u32.to_le_bytes());
            s.extend(0u32.to_le_bytes());
            s.extend((layout.pInputElementDescs as usize).to_le_bytes());
            s.extend(layout.NumElements.to_le_bytes());
            s.extend(0u32.to_le_bytes());
            s
        };
        let parse = |layout: &D3D12_INPUT_LAYOUT_DESC| {
            let s = stream(layout);
            // SAFETY: the stream is live; the program and the layout outlive the call.
            unsafe { parse_stream(s.as_ptr().cast(), s.len()) }
        };
        let name = c"TEXCOORD";
        let el = |index: u32, offset: u32| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: index,
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: index,
            AlignedByteOffset: offset,
            InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        };
        let two = [el(0, 0), el(1, 8)];
        let moved = [el(0, 0), el(1, 4)];
        let of = |els: &[D3D12_INPUT_ELEMENT_DESC]| {
            let Template::Graphics(t) = parse(&D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: els.as_ptr(), NumElements: els.len() as u32 }).unwrap().template else { panic!() };
            t
        };
        let (a, b, none) = (of(&two), of(&moved), of(&[]));
        assert_eq!(none.input, [0; 32], "no elements: no layout");
        assert_ne!(a.input, [0; 32]);
        assert_ne!(a.key(1, 0), b.key(1, 0), "an offset is in the key");
        assert_ne!(a.key(1, 0), none.key(1, 0));
        let kept = input_layout(&a.input).expect("kept for the host pipeline");
        assert_eq!(kept.elements.len(), 2);
        assert_eq!((kept.elements[1].name.as_str(), kept.elements[1].index, kept.elements[1].offset), ("TEXCOORD", 1, 8));
        assert!(kept.gives("texcoord", 1) && !kept.gives("TEXCOORD", 2));
        assert_eq!(kept.desc().NumElements, 2);
        let nameless = [D3D12_INPUT_ELEMENT_DESC { SemanticName: PCSTR::null(), ..el(0, 0) }];
        let err = parse(&D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: nameless.as_ptr(), NumElements: 1 }).unwrap_err();
        assert_eq!(err, TemplateError::BadInputLayout);
    }

    #[test]
    fn stream_alignment_and_unknown_subobject() {
        // topology (u32 at +4), then a sample mask: two 8-byte subobjects.
        let mut bytes = Vec::new();
        bytes.extend(14u32.to_le_bytes());
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(9u32.to_le_bytes());
        bytes.extend(7u32.to_le_bytes());
        // SAFETY: the buffer is live.
        let err = unsafe { parse_stream(bytes.as_ptr().cast(), bytes.len()) }.unwrap_err();
        assert_eq!(err, TemplateError::NoVertexStage);
        bytes.extend(99u32.to_le_bytes());
        bytes.extend(0u32.to_le_bytes());
        // SAFETY: the buffer is live.
        let err = unsafe { parse_stream(bytes.as_ptr().cast(), bytes.len()) }.unwrap_err();
        assert_eq!(err, TemplateError::UnknownSubobject(99));
        // SAFETY: nothing is read.
        assert_eq!(unsafe { parse_stream(std::ptr::null(), 0) }.unwrap_err(), TemplateError::NoDesc);
    }
}

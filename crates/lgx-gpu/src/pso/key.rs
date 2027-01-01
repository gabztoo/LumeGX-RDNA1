//! Pipeline keys: what a title pipeline fixes, as content (program hashes and packed state words). Key the
//! translated-pipeline table (`super::table`).

/// A 256-bit program or key hash.
pub type Hash = [u8; 32];

/// Which vertex-side program a graphics key names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum VertexStage {
    Vs(Hash),
    Ms(Hash),
}

/// A whole graphics pipeline. State words are packed by the
/// pipeline builder; the journal only stores them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GraphicsKey {
    /// `ABI_VERSION` of the lgx ABI the programs were translated for.
    pub abi: u32,
    /// Device capability bits the translation and the pipeline depend on.
    pub caps: u64,
    pub vertex: VertexStage,
    /// Pixel program, all zero when the pipeline has none.
    pub ps: Hash,
    /// Packed blend state per render target.
    pub blend: [u32; 8],
    pub rasterizer: u32,
    pub depth_stencil: u32,
    /// Render target formats; 0 for unused slots.
    pub rtv: [u8; 8],
    pub dsv: u8,
    pub samples: u8,
    /// `SampleDesc.Quality`: the title's MSAA entries carry 1..4 (EQAA-style).
    pub quality: u8,
    pub topology: u8,
    /// Strip cut value kind when it is not dynamic.
    pub strip_cut: u8,
    pub flags: u32,
    /// Depth bias, slope-scaled bias and clamp (bits) when the host has no dynamic depth bias; zero when it has
    /// (the draw sets them, `template::DYNAMIC_DEPTH_BIAS`).
    pub bias: [u32; 3],
    /// The title's input layout ([`super::template::input_layout`]), all zero when the pipeline has none.
    pub input: Hash,
}

/// A compute pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ComputeKey {
    pub abi: u32,
    pub caps: u64,
    pub cs: Hash,
}

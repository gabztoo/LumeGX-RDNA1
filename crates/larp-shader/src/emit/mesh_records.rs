//! Mesh programs on a host without mesh shaders (D3D12 mesh shader tier 0: AMD RDNA 1, NVIDIA
//! before Turing). The console's mesh program is translated a second way
//! ([`super::translate_mesh_records`], `lower::with_mesh_records`): as a compute program with
//! the console's thread group whose outputs go into memory instead of to the rasterizer. Each
//! group writes one record of [`MeshRecordLayout::record_bytes`] at `group * record_bytes` of
//! the root UAV `u<`[`SLOT_MESH_RECORDS`]`>`:
//!
//! - dwords 0 and 1: reserved with fixed counts, otherwise the vertex and primitive counts the program declared
//!   (`SetMeshOutputCounts`), 2 and 3 unused;
//! - one dword per primitive: its three vertex indices, 10 bits each (a culled
//!   primitive has all three 0, no area);
//! - per primitive, one plane of `max_primitives` dwords per component its per-primitive
//!   outputs (`PSG1`) actually declare;
//! - per vertex, one plane of `max_vertices` dwords per component its outputs (`OSG1`)
//!   actually declare.
//!
//! Outputs are stored component-major ([`MeshRecordLayout::plane`]) so that neighbouring threads
//! write neighbouring dwords. Only declared components get a plane: a signature row of two
//! columns used to reserve four planes (and a gap between rows four more a row), so the record
//! spanned memory no store or load ever touched. That span is what the ring, a part's group
//! count and the caches see, so packing the planes dense shrinks all three without changing a
//! value written or read. The compute program and this vertex shader must agree on the packing:
//! both layouts are built from the same container signatures (`OSG1`, and `PSG1` through
//! `mesh_prims`), and a component's plane is its rank among the declared components in
//! `row * 4 + col` order, a function of that set alone.
//!
//! Two outputs the console exports as the halves of one dword share a plane ([`Half`]): the
//! record keeps the sixteen bits of each as the program exported them, and the vertex shader
//! makes the 32-bit float of them that the compute program made before (the same operation on
//! the same bits, so the same value). `LARP_MESH_RECORDS_HALVES=0` gives each its own plane.
//!
//! The host then draws `DrawInstanced(max_primitives * 3, groups, 0, 0)` with a vertex shader
//! of ours ([`mesh_records_vs`]) that reads the records through the same root UAV
//! `u<`[`SLOT_MESH_RECORDS`]`>` (the buffer stays in one state: a UAV barrier between the two
//! is all they need): the instance is the group, the vertex number names the
//! primitive and its corner. A corner of a primitive past the declared count, of a culled one,
//! or of one that names a vertex past the count, gets a NaN position before any of its values
//! are read, and the rasterizer drops the triangle. Its
//! outputs are the pixel shader's inputs, register for register, so the two link; per-primitive
//! values go out as flat (constant) ones. The triangles come in the order a mesh shader emits
//! them: group by group, primitive by primitive.

use super::HostShader;
use super::bitcode::{Attr, Bin, Cast, Term, V, pred};
use super::container::SigElement;
use super::shader::Shader;
use crate::ShaderError;
use crate::dxbc::{Container, FourCC};
use crate::native::{HwStage, MeshIo, StageIo};

/// The records' root UAV of the compute program and of the vertex shader: `u` of this number
/// in [`super::ROOT_CBV_SPACE`] (the title's root parameters are 0 to 63, and
/// 248 on are the translator's own).
pub const SLOT_MESH_RECORDS: u8 = 247;

/// The index list's root UAV of the compute program ([`MeshRecordLayout::indexable`]): three
/// 32-bit indices a primitive, group by group, each naming a vertex of the whole dispatch
/// (`group * max_vertices + vertex`), for an indexed draw ([`mesh_records_vs_indexed`]) that
/// shades each vertex once. A culled primitive (or one that names a vertex past the maxima) has
/// all three at the group's vertex 0: no area.
pub const SLOT_MESH_INDICES: u8 = 246;

/// Root UAV whose first dword is the byte offset of the dispatch's records in the records buffer.
/// Lets batched executions run without a root argument.
pub const SLOT_MESH_PLACE: u8 = 245;

/// `at` plus the records' place.
pub(crate) fn place_added(s: &mut Shader, block: usize, at: V) -> V {
    let handle = s.root_uav_handle(SLOT_MESH_PLACE);
    let (byte, undef, mask, align) = (s.m.i32(0), s.m.undef(s.t.i32), s.m.i8(1), s.m.i32(4));
    let loaded = s.op(block, "rawBufferLoad.f32", Attr::ReadOnly, s.t.res_ret, 139, &[handle, byte, undef, mask, align]);
    let f = s.m.extract(block, loaded, 0);
    let place = s.m.cast(block, Cast::Bitcast, f, s.t.i32);
    s.m.bin(block, Bin::Add, at, place)
}

/// Dwords of a record before the primitives' indices: the two counts and two unused.
const HEADER_DWORDS: u32 = 4;

/// Bits of a vertex index in a primitive's dword.
const INDEX_BITS: u32 = 10;

fn packed_corners() -> bool {
    static PACKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PACKED.get_or_init(|| std::env::var("LARP_MESH_COUNTS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("packed")))
}

/// Test three unsigned ten-bit indices against the same exclusive limit.
/// A power of two needs only a mask. Otherwise keep each field's high bit
/// for overflow. The low bits plus the bias cannot carry into the next field.
fn corner_limit(n: u32) -> Option<(u32, u32, u32)> {
    const FIELD: u32 = 1 << INDEX_BITS;
    const HIGH: u32 = FIELD / 2;
    const EACH: u32 = 1 + FIELD + FIELD * FIELD;
    if n == 0 || n > HIGH {
        return None;
    }
    if n.is_power_of_two() {
        return Some((0, 0, (FIELD - n) * EACH));
    }
    Some(((HIGH - 1) * EACH, (HIGH - n) * EACH, HIGH * EACH))
}

/// A quiet NaN: the position of a corner whose triangle is dropped.
const QNAN: u32 = 0x7FC0_0000;

/// Which half of its plane's dwords a component is, where two share a plane; `None` for one
/// with a plane of its own, a 32-bit value.
pub(crate) type Half = Option<bool>;

/// Whether 16-bit outputs share planes. On unless `LARP_MESH_RECORDS_HALVES=0`.
fn halves_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_HALVES.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_MESH_RECORDS_HALVES").is_ok_and(|v| v.trim() == "0"))
}

#[cfg(test)]
thread_local! {
    /// Tests: [`halves_on`] on this thread, in place of the switch.
    pub(crate) static TEST_HALVES: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Where a mesh program's group writes what it outputs ([`super::mesh_records`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeshRecordLayout {
    pub max_vertices: u32,
    pub max_primitives: u32,
    /// Declared components (`row * 4 + col`) of the per-vertex and per-primitive outputs, in
    /// order, each once: a component's plane is its place here. At least one vertex plane, so
    /// a program with no outputs still has the record its counts and indices need.
    vertex_components: Vec<u32>,
    prim_components: Vec<u32>,
    /// Per component of `vertex_components`: its plane, and which half of it.
    vertex_places: Vec<(u32, Half)>,
    /// The dwords in the record where the primitives' indices, their per-primitive outputs
    /// and the vertices start.
    indices_at: u32,
    prims_at: u32,
    vertices_at: u32,
    /// The whole record, a multiple of four.
    record_dwords: u32,
    /// The console's per-vertex and per-primitive output signatures.
    pub(crate) outputs: Vec<SigElement>,
    pub(crate) prims: Vec<SigElement>,
}

impl MeshRecordLayout {
    /// The fixed counts are the same in every lane. Keep their space but skip
    /// the store and load unless indexed or capped by the host output limit.
    pub(super) fn fixed_counts(&self) -> bool {
        use super::container::{MESH_OUTPUT_LIMIT, mesh_output_bytes};
        static FIXED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        (packed_corners() || *FIXED.get_or_init(|| std::env::var("LARP_MESH_COUNTS").is_ok_and(|v| v.trim().eq_ignore_ascii_case("fixed"))))
            && !super::lower::mesh_index_list()
            && mesh_output_bytes(&self.outputs, &self.prims, self.max_vertices, self.max_primitives) <= MESH_OUTPUT_LIMIT
    }

    /// The layout for these output signatures (rows as the console's container has them) and
    /// declared maxima, a plane for each component.
    #[cfg(test)]
    pub(crate) fn new(
        outputs: &[SigElement],
        prims: &[SigElement],
        max_vertices: u32,
        max_primitives: u32,
    ) -> Result<Self, &'static str> {
        Self::with_halves(outputs, prims, max_vertices, max_primitives, &[])
    }

    /// The layout for a mesh program's own outputs, its 16-bit ones two to a plane.
    pub(crate) fn of(ms: &MeshIo, io: &StageIo, outputs: &[SigElement], prims: &[SigElement]) -> Result<Self, &'static str> {
        let pairs = if halves_on() { super::lower::half_pairs(io, outputs) } else { Vec::new() };
        Self::with_halves(outputs, prims, ms.max_vertices, ms.max_primitives, &pairs)
    }

    /// The layout for these output signatures (rows as the console's container has them) and
    /// declared maxima, each pair of per-vertex components (low half, high half) in one plane.
    fn with_halves(
        outputs: &[SigElement],
        prims: &[SigElement],
        max_vertices: u32,
        max_primitives: u32,
        pairs: &[(u32, u32)],
    ) -> Result<Self, &'static str> {
        if outputs.iter().chain(prims).any(|e| e.row.is_none()) {
            return Err("mesh records: an output without a register");
        }
        if !(1..=256).contains(&max_vertices) || !(1..=256).contains(&max_primitives) {
            return Err("mesh records: vertex or primitive maxima past 256");
        }
        let rows = |els: &[SigElement]| els.iter().filter_map(|e| e.row).map(|r| r + 1).max().unwrap_or(0);
        let (vertex_rows, prim_rows) = (rows(outputs), rows(prims));
        if vertex_rows > 32 || prim_rows > 32 {
            return Err("mesh records: outputs past row 32");
        }
        let components = |els: &[SigElement]| {
            let mut cs: Vec<u32> = els
                .iter()
                .flat_map(|e| {
                    let row = e.row.expect("rows checked");
                    (0..e.cols).map(move |k| Self::component(row, e.col + k))
                })
                .collect();
            cs.sort_unstable();
            cs.dedup();
            cs
        };
        let mut vertex_components = components(outputs);
        if vertex_components.is_empty() {
            vertex_components.push(0);
        }
        let mut vertex_places: Vec<(u32, Half)> = Vec::with_capacity(vertex_components.len());
        let mut planes = 0;
        for (n, &c) in vertex_components.iter().enumerate() {
            let pair = pairs.iter().find_map(|&(low, high)| match c {
                c if c == low => Some((high, false)),
                c if c == high => Some((low, true)),
                _ => None,
            });
            let place = match pair {
                Some((other, high)) => match vertex_components[..n].iter().position(|&o| o == other) {
                    Some(o) => (vertex_places[o].0, Some(high)),
                    None => (planes, Some(high)),
                },
                None => (planes, None),
            };
            planes = planes.max(place.0 + 1);
            vertex_places.push(place);
        }
        let prim_components = components(prims);
        let indices_at = HEADER_DWORDS;
        let prims_at = indices_at + max_primitives;
        let vertices_at = prims_at + max_primitives * prim_components.len() as u32;
        let record_dwords =
            (vertices_at + max_vertices * planes).next_multiple_of(4);
        Ok(Self {
            max_vertices,
            max_primitives,
            vertex_components,
            prim_components,
            vertex_places,
            indices_at,
            prims_at,
            vertices_at,
            record_dwords,
            outputs: outputs.to_vec(),
            prims: prims.to_vec(),
        })
    }

    /// Bytes of one group's record (a multiple of 16).
    pub fn record_bytes(&self) -> u32 {
        self.record_dwords * 4
    }

    /// Vertices the vertex shader runs for one group (one instance): three per primitive.
    pub fn corners(&self) -> u32 {
        self.max_primitives * 3
    }

    /// The dword of the header that holds the vertex count (the primitive count follows).
    pub(crate) fn counts_at(&self) -> u32 {
        0
    }

    /// The dword of primitive 0's indices.
    pub(crate) fn indices_at(&self) -> u32 {
        self.indices_at
    }

    /// The plane of a declared component (`row * 4 + col`) of a per-vertex (`primitive`
    /// false) or per-primitive output, and which half of it: its rank among the declared
    /// components, less the planes shared before it. `None` for a component the signature does
    /// not declare.
    pub(crate) fn place_of(&self, primitive: bool, component: u32) -> Option<(u32, Half)> {
        let cs = if primitive { &self.prim_components } else { &self.vertex_components };
        let at = cs.binary_search(&component).ok()?;
        Some(if primitive { (at as u32, None) } else { self.vertex_places[at] })
    }

    /// Components, per vertex and per primitive, and the record's dwords before
    /// the dense packing (four a row): what a pipeline's log line weighs the packing by.
    pub fn components(&self) -> (u32, u32) {
        (self.vertex_components.len() as u32, self.prim_components.len() as u32)
    }

    /// Start and plane size of the per-vertex or per-primitive outputs: component `c` of item
    /// `i` is at `first + c * count + i`.
    pub(crate) fn plane(&self, primitive: bool) -> (u32, u32) {
        if primitive { (self.prims_at, self.max_primitives) } else { (self.vertices_at, self.max_vertices) }
    }

    pub(crate) fn component(row: u32, col: u8) -> u32 {
        row * 4 + u32::from(col)
    }

    /// Bits of a vertex index in a primitive's dword (three of them, from bit 0).
    pub(crate) fn index_bits() -> u32 {
        INDEX_BITS
    }

    /// Whether the compute program also writes an index list ([`SLOT_MESH_INDICES`]) for an
    /// indexed draw that shades each vertex once: with no per-primitive outputs (a vertex
    /// shared by two primitives cannot carry two of their values).
    pub fn indexable(&self) -> bool {
        self.prims.is_empty()
    }
}

/// The layout of the records the compute form of `container`'s mesh program writes
/// ([`super::translate_mesh_records`]): from its console signatures and declared maxima.
pub fn mesh_record_layout(container: &[u8]) -> Result<MeshRecordLayout, ShaderError> {
    mesh_record_layout_of(&Container::parse(container)?)
}

/// [`mesh_record_layout`] of a parsed container.
pub fn mesh_record_layout_of(c: &Container) -> Result<MeshRecordLayout, ShaderError> {
    let native = super::translated_program(c)?;
    let StageIo::Ms(ms) = &native.io else {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh records of a program that is no mesh program" });
    };
    let sig = |fourcc| -> Result<Vec<SigElement>, ShaderError> {
        match c.part(fourcc) {
            Some(part) => super::signature(part.data),
            None => Ok(Vec::new()),
        }
    };
    let outputs = sig(FourCC::OSG1)?;
    let prims = super::mesh_prims(sig(FourCC::PSG1)?);
    MeshRecordLayout::of(ms, &native.io, &outputs, &prims)
        .map_err(|what| ShaderError::Unsupported { offset: 0, what })
}

/// Where an output of the vertex shader takes its value from.
#[derive(Clone, Copy)]
enum Source {
    /// A per-vertex output of the mesh program: its first component, and how many.
    Vertex(u32, u8),
    /// A per-vertex output of the mesh program at a specific triangle corner (1 or 2),
    /// with the mesh output's starting column and width.
    VertexAt { first: u32, col: u8, cols: u8, corner: u8 },
    /// A per-primitive output: likewise in a primitive.
    Prim(u32, u8),
    Zero,
}

/// Whether the pixel input `want` reads the mesh output `have`.
fn same(want: &SigElement, have: &SigElement) -> bool {
    want.kind == have.kind && want.index == have.index && (want.kind != 0 || want.name.eq_ignore_ascii_case(&have.name))
}

/// The interpolation a vertex shader output of this kind and component type gets when no
/// pixel input names it (as `emit_program` declares a vertex shader's).
fn default_interp(kind: u8, comp: u8) -> u8 {
    match (kind, comp) {
        (3, _) => 4,
        (0 | 6 | 7, 9) => 2,
        (0, _) => 1,
        _ => 0,
    }
}

/// Parses `LARPV{1|2}_{attr}` into `(corner, attr)`.
fn parse_corner_vertex(name: &str) -> Option<(u8, &str)> {
    let rest = name.strip_prefix(super::bary::VERTEX_PREFIX)?;
    let (k, attr) = rest.split_once('_')?;
    let k = k.parse::<u8>().ok()?;
    ((k == 1 || k == 2) && !attr.is_empty()).then_some((k, attr))
}

/// The vertex shader's outputs and their sources: the pixel shader's inputs that a vertex
/// shader writes (attributes, the position, clip and cull distances) at their registers,
/// then the position and the distances the pixel shader does not read (the rasterizer
/// does) at rows after them.
fn outputs(layout: &MeshRecordLayout, ps_inputs: &[SigElement], corner_vertex: bool) -> Result<Vec<(SigElement, Source)>, ShaderError> {
    let place = |els: &[SigElement], e: &SigElement, primitive: bool| {
        els.iter().find(|h| same(e, h)).and_then(|h| {
            let component = MeshRecordLayout::component(h.row.expect("rows checked"), h.col);
            layout.place_of(primitive, component).map(|_| (component, h.col, h.cols))
        })
    };
    let source = |e: &SigElement| {
        if corner_vertex
            && e.kind == 0
            && let Some((corner, attr_name)) = parse_corner_vertex(&e.name)
        {
            let attr = SigElement { name: attr_name.into(), ..e.clone() };
            return if let Some((first, col, cols)) = place(&layout.outputs, &attr, false) {
                Source::VertexAt { first, col, cols, corner }
            } else if let Some((at, _, cols)) = place(&layout.prims, &attr, true) {
                Source::Prim(at, cols)
            } else {
                Source::Zero
            };
        }
        if let Some((at, _, cols)) = place(&layout.outputs, e, false) {
            Source::Vertex(at, cols)
        } else if let Some((at, _, cols)) = place(&layout.prims, e, true) {
            Source::Prim(at, cols)
        } else {
            Source::Zero
        }
    };
    let mut out: Vec<(SigElement, Source)> = Vec::new();
    for e in ps_inputs.iter().filter(|e| matches!(e.kind, 0 | 3 | 6 | 7)) {
        let src = source(e);
        let mut o = e.clone();
        o.usage = (1u8 << o.cols) - 1;
        o.half = false;
        if matches!(src, Source::Prim(..) | Source::VertexAt { .. })
            || (e.kind == 0 && parse_corner_vertex(&e.name).is_some())
        {
            o.interp = 1;
        }
        out.push((o, src));
    }
    let next_row = |out: &[(SigElement, Source)]| out.iter().filter_map(|(e, _)| e.row).map(|r| r + 1).max().unwrap_or(0);
    let wanted: Vec<&SigElement> = layout
        .outputs
        .iter()
        .filter(|h| matches!(h.kind, 3 | 6 | 7))
        .filter(|h| !out.iter().any(|(e, _)| e.kind == h.kind && e.index == h.index))
        .collect();
    for h in wanted {
        let row = next_row(&out);
        let mut o = h.clone();
        o.row = Some(row);
        o.col = 0;
        o.interp = default_interp(o.kind, o.comp);
        o.usage = (1u8 << o.cols) - 1;
        o.half = false;
        let component = MeshRecordLayout::component(h.row.expect("rows checked"), h.col);
        out.push((o, Source::Vertex(component, h.cols)));
    }
    if !out.iter().any(|(e, _)| e.kind == 3) {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh records: a mesh program without a position" });
    }
    if out.iter().any(|(e, _)| e.row.is_some_and(|r| r >= 32)) {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh records: vertex shader outputs past row 32" });
    }
    // A row holds one interpolation mode (DXIL); a flat value makes its row flat.
    let flat: Vec<u32> = out.iter().filter(|(e, _)| e.interp == 1).filter_map(|(e, _)| e.row).collect();
    for (e, _) in &mut out {
        if e.row.is_some_and(|r| flat.contains(&r)) {
            e.interp = 1;
        }
    }
    Ok(out)
}

/// Of an `ISG1` part: each element's name, index and read mask (absolute columns).
fn read_masks(part: &[u8]) -> Vec<(String, u32, u8)> {
    let u32_at = |at: usize| part.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let (Some(count), Some(base)) = (u32_at(0), u32_at(4)) else { return Vec::new() };
    (0..count as usize)
        .filter_map(|i| {
            let at = base as usize + 32 * i;
            let name_at = u32_at(at + 4)? as usize;
            let name = part.get(name_at..)?.split(|&b| b == 0).next()?;
            Some((String::from_utf8_lossy(name).into_owned(), u32_at(at + 8)?, *part.get(at + 25)?))
        })
        .collect()
}

/// The records vertex shader loads only the attribute components the pixel program reads.
/// On by default; `LARP_RECORDS_VS_BY_USE=0` loads every component.
fn vs_by_use() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_RECORDS_VS_BY_USE").map_or(true, |v| v.trim() != "0"))
}

/// Whether `records_vs` directly emits `LARPV1_*` / `LARPV2_*` corner attributes
/// (`LARP_RECORDS_CORNER_VERTEX=0` disables).
fn corner_vertex_on() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_CORNER_VERTEX.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !std::env::var("LARP_RECORDS_CORNER_VERTEX").is_ok_and(|v| v.trim() == "0"))
}

#[cfg(test)]
thread_local! {
    /// Tests: [`corner_vertex_on`] on this thread, in place of the switch.
    pub(crate) static TEST_CORNER_VERTEX: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// For non-indexed triangle-list records only (`LARP_RECORDS_CORNER_WEIGHTS=0`: none). A plain record vertex
/// knows its corner and all three vertex indices of its primitive, so it writes `LARPBARY` and
/// `LARPV1_*`/`LARPV2_*` directly (without a geometry shader), provided no `SV_PrimitiveID` /
/// `SV_SampleIndex` / `SV_Coverage` input is read.
pub fn records_corner_weights(ps: &[u8]) -> bool {
    static ENABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ENABLE.get_or_init(|| std::env::var("LARP_RECORDS_CORNER_WEIGHTS").map_or(true, |v| v.trim() != "0")) {
        return false;
    }
    let Ok(c) = Container::parse(ps) else { return false };
    let Some(part) = c.part(FourCC::ISG1) else { return false };
    let Ok(inputs) = super::signature(part.data) else { return false };
    let corner_vertex = corner_vertex_on();
    let has_own = inputs.iter().any(|e| {
        e.kind == 0
            && (e.name == super::bary::BARY_NAME
                || (corner_vertex && e.name.starts_with(super::bary::VERTEX_PREFIX)))
    });
    has_own
        && inputs.iter().all(|e| {
            if matches!(e.kind, 4 | 5 | 10) {
                return false;
            }
            if e.kind == 0 && e.name == super::bary::BARY_NAME {
                return e.comp == 9 && e.cols == 3 && e.col == 0 && e.row.is_some();
            }
            if e.kind == 0 && e.name.starts_with(super::bary::VERTEX_PREFIX) {
                return corner_vertex && e.row.is_some() && parse_corner_vertex(&e.name).is_some();
            }
            true
        })
}

/// The component at `place` as the pixel program takes it, a 32-bit float's bits as a float:
/// `load` reads its plane's dword, once for the two halves of one (`read`: planes read so far).
fn component_of(s: &mut Shader, b: usize, place: (u32, Half), read: &mut Vec<(u32, V)>, load: impl FnOnce(&mut Shader, u32) -> V) -> V {
    let (plane, half) = place;
    let Some(high) = half else { return load(s, plane) };
    let (i32t, f32t) = (s.t.i32, s.t.f32);
    let dword = match read.iter().find(|r| r.0 == plane) {
        Some(r) => r.1,
        None => {
            let f = load(s, plane);
            let i = s.m.cast(b, Cast::Bitcast, f, i32t);
            read.push((plane, i));
            i
        }
    };
    let bits = if high {
        let k16 = s.m.i32(16);
        s.m.bin(b, Bin::LShr, dword, k16)
    } else {
        dword
    };
    s.op(b, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[bits])
}

/// The vertex shader (`vs_6_6`) that draws the records of a mesh program with this layout,
/// linked to the translated pixel shader `ps` (its DXIL container), or to none.
pub fn mesh_records_vs(layout: &MeshRecordLayout, ps: Option<&[u8]>) -> Result<HostShader, ShaderError> {
    let ps_inputs = match ps {
        Some(bytes) => {
            let c = Container::parse(bytes)?;
            match c.part(FourCC::ISG1) {
                Some(part) => super::signature(part.data)?,
                None => Vec::new(),
            }
        }
        None => Vec::new(),
    };
    let weights = ps.is_some_and(records_corner_weights);
    // An attribute component the pixel program never reads is written as zero, not loaded.
    let read = match ps {
        Some(bytes) if vs_by_use() => match Container::parse(bytes)?.part(FourCC::ISG1) {
            Some(part) => read_masks(part.data),
            None => Vec::new(),
        },
        _ => Vec::new(),
    };
    records_vs(layout, &ps_inputs, &read, weights)
}

/// [`mesh_records_vs`] for a pixel program with these inputs, which reads what `read` says of
/// them ([`read_masks`]; all of one it does not name), and with the corner's own weights where
/// `weights` ([`records_corner_weights`]).
pub(crate) fn records_vs(layout: &MeshRecordLayout, ps_inputs: &[SigElement], read: &[(String, u32, u8)], weights: bool) -> Result<HostShader, ShaderError> {
    let corner_vertex = weights && corner_vertex_on();
    let outputs = outputs(layout, ps_inputs, corner_vertex)?;
    let read_of = |e: &SigElement| {
        let mut mask = read
            .iter()
            .find(|(n, i, _)| e.kind == 0 && n.eq_ignore_ascii_case(&e.name) && *i == e.index)
            .map_or(0xF, |&(_, _, m)| m >> e.col);
        if !corner_vertex && e.kind == 0 {
            for (n, i, m) in read {
                if *i == e.index
                    && let Some((_, attr)) = parse_corner_vertex(n)
                    && attr.eq_ignore_ascii_case(&e.name)
                {
                    mask |= m >> e.col;
                }
            }
        }
        mask
    };
    let mut s = Shader::new(false);
    let input = |name: &str, kind: u8, row: u32| SigElement {
        name: name.into(),
        index: 0,
        kind,
        comp: 5,
        interp: 0,
        row: Some(row),
        col: 0,
        cols: 1,
        usage: 1,
        half: false,
    };
    s.inputs = vec![input("SV_VertexID", 1, 0), input("SV_InstanceID", 2, 1)];
    s.outputs = outputs.iter().map(|(e, _)| e.clone()).collect();
    let (i32t, f32t, void) = (s.t.i32, s.t.f32, s.t.void);
    let (entry, check, live, culled) = (s.entry, s.m.new_block(), s.m.new_block(), s.m.new_block());
    let records = s.root_uav_handle(SLOT_MESH_RECORDS);
    s.flags |= super::shader::flags::UAVS_EVERY_STAGE;
    let (undef, align) = (s.m.undef(i32t), s.m.i32(4));
    // Loads `mask`'s dwords at byte `at`, as floats.
    let load = |s: &mut Shader, b: usize, at: V, mask: u8| {
        let m = s.m.i8(mask);
        s.op(b, "rawBufferLoad.f32", Attr::ReadOnly, s.t.res_ret, 139, &[records, at, undef, m, align])
    };
    let word = |s: &mut Shader, b: usize, loaded: V, k: u32| {
        let f = s.m.extract(b, loaded, k);
        s.m.cast(b, Cast::Bitcast, f, i32t)
    };
    let id = |s: &mut Shader, row: u32| {
        let args = [s.m.i32(row), s.m.i32(0), s.m.i8(0), undef];
        s.op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &args)
    };
    let (vertex, group) = (id(&mut s, 0), id(&mut s, 1));
    let bytes = s.m.i32(layout.record_bytes());
    let record = s.m.bin(entry, Bin::Mul, group, bytes);
    let record = place_added(&mut s, entry, record);
    let at_dword = |s: &mut Shader, b: usize, dword: V| {
        let four = s.m.i32(4);
        let off = s.m.bin(b, Bin::Mul, dword, four);
        s.m.bin(b, Bin::Add, record, off)
    };
    let (nv, np) = if layout.fixed_counts() {
        (s.m.i32(layout.max_vertices), s.m.i32(layout.max_primitives))
    } else {
        let counts_at = s.m.i32(layout.counts_at());
        let counts_at = at_dword(&mut s, entry, counts_at);
        let counts = load(&mut s, entry, counts_at, 0b11);
        let within = |s: &mut Shader, v: V, most: u32| {
            let most = s.m.i32(most);
            let below = s.m.cmp(entry, pred::IULT, v, most);
            s.m.select(entry, below, v, most)
        };
        let nv = word(&mut s, entry, counts, 0);
        let nv = within(&mut s, nv, layout.max_vertices);
        let np = word(&mut s, entry, counts, 1);
        let np = within(&mut s, np, layout.max_primitives);
        (nv, np)
    };
    let three = s.m.i32(3);
    let prim = s.m.bin(entry, Bin::UDiv, vertex, three);
    let corner = s.m.bin(entry, Bin::URem, vertex, three);
    let counted = s.m.cmp(entry, pred::IULT, prim, np);
    s.m.terminate(entry, Term::CondBr(counted, check, culled));

    // The primitive's indices: each must name a vertex the program counts.
    let indices_at = s.m.i32(layout.indices_at());
    let at = s.m.bin(check, Bin::Add, indices_at, prim);
    let at = at_dword(&mut s, check, at);
    let loaded = load(&mut s, check, at, 0b1);
    let packed = word(&mut s, check, loaded, 0);
    let mask = s.m.i32((1 << MeshRecordLayout::index_bits()) - 1);
    // A culled primitive (all three 0) has no area: dropped here, before its values are read.
    let none = s.m.i32(0);
    let mut ok = s.m.cmp(check, pred::NE, packed, none);
    let need_c1 = outputs.iter().any(|(_, src)| matches!(src, Source::VertexAt { corner: 1, .. }));
    let need_c2 = outputs.iter().any(|(_, src)| matches!(src, Source::VertexAt { corner: 2, .. }));
    let limit = (packed_corners() && layout.fixed_counts()).then(|| corner_limit(layout.max_vertices)).flatten();
    let (v, c1, c2) = if let Some((low, bias, flags)) = limit {
        let high = if bias == 0 {
            packed
        } else {
            let (low, bias) = (s.m.i32(low), s.m.i32(bias));
            let values = s.m.bin(check, Bin::And, packed, low);
            let biased = s.m.bin(check, Bin::Add, values, bias);
            s.m.bin(check, Bin::Or, packed, biased)
        };
        let flags = s.m.i32(flags);
        let outside = s.m.bin(check, Bin::And, high, flags);
        let inside = s.m.cmp(check, pred::EQ, outside, none);
        ok = s.m.bin(check, Bin::And, ok, inside);
        s.m.terminate(check, Term::CondBr(ok, live, culled));
        let bits = s.m.i32(INDEX_BITS);
        let by = s.m.bin(live, Bin::Mul, corner, bits);
        let shifted = s.m.bin(live, Bin::LShr, packed, by);
        let v = s.m.bin(live, Bin::And, shifted, mask);
        let extract = |s: &mut Shader, k: u32| {
            let by = s.m.i32(MeshRecordLayout::index_bits() * k);
            let sh = s.m.bin(live, Bin::LShr, packed, by);
            s.m.bin(live, Bin::And, sh, mask)
        };
        let c1 = need_c1.then(|| extract(&mut s, 1));
        let c2 = need_c2.then(|| extract(&mut s, 2));
        (v, c1, c2)
    } else {
        let mut corners = [packed; 3];
        for (k, c) in corners.iter_mut().enumerate() {
            let shifted = if k == 0 {
                packed
            } else {
                let by = s.m.i32(MeshRecordLayout::index_bits() * k as u32);
                s.m.bin(check, Bin::LShr, packed, by)
            };
            *c = s.m.bin(check, Bin::And, shifted, mask);
            let inside = s.m.cmp(check, pred::IULT, *c, nv);
            ok = s.m.bin(check, Bin::And, ok, inside);
        }
        s.m.terminate(check, Term::CondBr(ok, live, culled));
        let (one, two) = (s.m.i32(1), s.m.i32(2));
        let is1 = s.m.cmp(live, pred::EQ, corner, one);
        let is2 = s.m.cmp(live, pred::EQ, corner, two);
        let v01 = s.m.select(live, is1, corners[1], corners[0]);
        let v = s.m.select(live, is2, corners[2], v01);
        (v, need_c1.then_some(corners[1]), need_c2.then_some(corners[2]))
    };
    let base = |s: &mut Shader, index: V, primitive: bool| {
        let (first, count) = layout.plane(primitive);
        let first = s.m.i32(first);
        (s.m.bin(live, Bin::Add, first, index), count)
    };
    let vertex_base = base(&mut s, v, false);
    let vertex_base_1 = c1.map(|c| base(&mut s, c, false));
    let vertex_base_2 = c2.map(|c| base(&mut s, c, false));
    let prim_base = base(&mut s, prim, true);
    let fzero = s.m.f32(0);
    let izero = s.m.i32(0);
    let store = |s: &mut Shader, b: usize, id: usize, col: u8, comp: u8, value: V| {
        let (name, value) = if comp == 9 {
            ("storeOutput.f32", value)
        } else {
            let i = s.m.cast(b, Cast::Bitcast, value, i32t);
            ("storeOutput.i32", i)
        };
        let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), value];
        s.op(b, name, Attr::NoUnwind, void, 5, &args);
    };
    let mut halves = [Vec::new(), Vec::new(), Vec::new()];
    for (id, (e, src)) in outputs.iter().enumerate() {
        if weights && e.name == super::bary::BARY_NAME {
            let fone = s.m.f32(1.0f32.to_bits());
            for col in 0..3u8 {
                let k = s.m.i32(u32::from(col));
                let hit = s.m.cmp(live, pred::EQ, corner, k);
                let weight = s.m.select(live, hit, fone, fzero);
                store(&mut s, live, id, col, e.comp, weight);
            }
            continue;
        }
        let wanted = read_of(e);
        if let Source::VertexAt { first, col: h_col, cols: h_cols, corner: ck } = *src {
            let item_base = if ck == 1 { vertex_base_1 } else { vertex_base_2 };
            let h_idx = usize::from(ck);
            for col in 0..e.cols {
                let abs_col = e.col + col;
                let value = if wanted & (1 << col) != 0
                    && let Some(off) = abs_col.checked_sub(h_col).filter(|&off| off < h_cols)
                    && let Some((item, count)) = item_base
                {
                    let place = layout.place_of(false, first + u32::from(off)).expect("a declared output has a plane");
                    Some(component_of(&mut s, live, place, &mut halves[h_idx], |s, plane| {
                        let off_words = s.m.i32(plane * count);
                        let dword = s.m.bin(live, Bin::Add, item, off_words);
                        let at = at_dword(s, live, dword);
                        let l = load(s, live, at, 0b1);
                        s.m.extract(live, l, 0)
                    }))
                } else {
                    None
                };
                match value {
                    Some(f) => store(&mut s, live, id, col, e.comp, f),
                    None if e.comp == 9 => store(&mut s, live, id, col, 9, fzero),
                    None => {
                        let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), izero];
                        s.op(live, "storeOutput.i32", Attr::NoUnwind, void, 5, &args);
                    }
                }
            }
            continue;
        }
        let (from, first, cols) = match *src {
            Source::Vertex(first, cols) => (Some(vertex_base), first, cols),
            Source::Prim(first, cols) => (Some(prim_base), first, cols),
            Source::VertexAt { .. } | Source::Zero => (None, 0, 0),
        };
        let n = e.cols.min(cols);
        let loaded: Option<Vec<Option<V>>> = match from {
            Some((item, count)) if n > 0 => Some(
                (0..u32::from(n))
                    .map(|k| {
                        if wanted & (1 << k) == 0 {
                            return None;
                        }
                        let primitive = matches!(src, Source::Prim(..));
                        let place = layout.place_of(primitive, first + k).expect("a declared output has a plane");
                        Some(component_of(&mut s, live, place, &mut halves[0], |s, plane| {
                            let off = s.m.i32(plane * count);
                            let dword = s.m.bin(live, Bin::Add, item, off);
                            let at = at_dword(s, live, dword);
                            let l = load(s, live, at, 0b1);
                            s.m.extract(live, l, 0)
                        }))
                    })
                    .collect(),
            ),
            _ => None,
        };
        for col in 0..e.cols {
            match &loaded {
                Some(l) if col < n && l[usize::from(col)].is_some() => {
                    let f = l[usize::from(col)].expect("loaded");
                    store(&mut s, live, id, col, e.comp, f);
                }
                _ if e.comp == 9 => store(&mut s, live, id, col, 9, fzero),
                _ => {
                    let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), izero];
                    s.op(live, "storeOutput.i32", Attr::NoUnwind, void, 5, &args);
                }
            }
        }
    }
    s.m.terminate(live, Term::Ret);

    // A dropped triangle: NaN at every corner's position, zeros elsewhere.
    let nan = s.m.f32(QNAN);
    for (id, (e, _)) in outputs.iter().enumerate() {
        for col in 0..e.cols {
            if e.comp == 9 {
                let value = if e.kind == 3 { nan } else { fzero };
                store(&mut s, culled, id, col, 9, value);
            } else {
                let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), izero];
                s.op(culled, "storeOutput.i32", Attr::NoUnwind, void, 5, &args);
            }
        }
    }
    s.m.terminate(culled, Term::Ret);
    let _ = f32t;
    Ok(HostShader {
        stage: HwStage::Vs,
        dxil: s.finish(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: vec![SLOT_MESH_RECORDS, SLOT_MESH_PLACE],
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        lds_meetings: [0; 2],
    })
}

/// The vertex shader (`vs_6_6`) of an indexed draw of the records of a mesh program with this
/// layout ([`MeshRecordLayout::indexable`]), linked to the translated pixel shader `ps`: the
/// vertex id is `group * max_vertices + vertex` (the index list the compute program writes,
/// [`SLOT_MESH_INDICES`]), so the card shades each vertex of a group once and reuses it for
/// every primitive that names it, where [`mesh_records_vs`] shades three corners of every
/// primitive the program may declare. A vertex past the group's count gets a NaN position.
/// Refused for a layout with per-primitive outputs, and where the pixel shader reads the
/// primitive's id (here it counts primitives through the whole draw).
pub fn mesh_records_vs_indexed(layout: &MeshRecordLayout, ps: Option<&[u8]>) -> Result<HostShader, ShaderError> {
    if !layout.indexable() {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh records: per-primitive outputs, no indexed draw" });
    }
    let ps_inputs = match ps {
        Some(bytes) => {
            let c = Container::parse(bytes)?;
            match c.part(FourCC::ISG1) {
                Some(part) => super::signature(part.data)?,
                None => Vec::new(),
            }
        }
        None => Vec::new(),
    };
    if ps_inputs.iter().any(|e| {
        e.kind == 10
            || (e.kind == 0
                && (e.name == super::bary::BARY_NAME || e.name.starts_with(super::bary::VERTEX_PREFIX)))
    }) {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh records: the pixel shader reads the primitive id or corner inputs, no indexed draw" });
    }
    let outputs = outputs(layout, &ps_inputs, false)?;
    if outputs.iter().any(|(_, src)| matches!(src, Source::Prim(..))) {
        return Err(ShaderError::Unsupported { offset: 0, what: "mesh records: a per-primitive value, no indexed draw" });
    }
    let mut s = Shader::new(false);
    s.inputs = vec![SigElement {
        name: "SV_VertexID".into(),
        index: 0,
        kind: 1,
        comp: 5,
        interp: 0,
        row: Some(0),
        col: 0,
        cols: 1,
        usage: 1,
        half: false,
    }];
    s.outputs = outputs.iter().map(|(e, _)| e.clone()).collect();
    let (i32t, void) = (s.t.i32, s.t.void);
    let (entry, live, culled) = (s.entry, s.m.new_block(), s.m.new_block());
    let records = s.root_uav_handle(SLOT_MESH_RECORDS);
    s.flags |= super::shader::flags::UAVS_EVERY_STAGE;
    let (undef, align) = (s.m.undef(i32t), s.m.i32(4));
    let load = |s: &mut Shader, b: usize, at: V, mask: u8| {
        let m = s.m.i8(mask);
        s.op(b, "rawBufferLoad.f32", Attr::ReadOnly, s.t.res_ret, 139, &[records, at, undef, m, align])
    };
    let args = [s.m.i32(0), s.m.i32(0), s.m.i8(0), undef];
    let id = s.op(entry, "loadInput.i32", Attr::ReadNone, i32t, 4, &args);
    let per_group = s.m.i32(layout.max_vertices);
    let group = s.m.bin(entry, Bin::UDiv, id, per_group);
    let first = s.m.bin(entry, Bin::Mul, group, per_group);
    let v = s.m.bin(entry, Bin::Sub, id, first);
    let bytes = s.m.i32(layout.record_bytes());
    let record = s.m.bin(entry, Bin::Mul, group, bytes);
    let record = place_added(&mut s, entry, record);
    let four = s.m.i32(4);
    let counts_at = s.m.i32(layout.counts_at() * 4);
    let counts_at = s.m.bin(entry, Bin::Add, record, counts_at);
    let counts = load(&mut s, entry, counts_at, 0b1);
    let nv = s.m.extract(entry, counts, 0);
    let nv = s.m.cast(entry, Cast::Bitcast, nv, i32t);
    let counted = s.m.cmp(entry, pred::IULT, v, nv);
    let inside = s.m.cmp(entry, pred::IULT, v, per_group);
    let ok = s.m.bin(entry, Bin::And, counted, inside);
    s.m.terminate(entry, Term::CondBr(ok, live, culled));

    // The vertex's values.
    let (first_dword, count) = layout.plane(false);
    let first_dword = s.m.i32(first_dword);
    let vertex_dword = s.m.bin(live, Bin::Add, first_dword, v);
    let fzero = s.m.f32(0);
    let izero = s.m.i32(0);
    let store = |s: &mut Shader, b: usize, id: usize, col: u8, comp: u8, value: V| {
        let (name, value) = if comp == 9 {
            ("storeOutput.f32", value)
        } else {
            let i = s.m.cast(b, Cast::Bitcast, value, i32t);
            ("storeOutput.i32", i)
        };
        let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), value];
        s.op(b, name, Attr::NoUnwind, void, 5, &args);
    };
    let mut halves = Vec::new();
    for (id, (e, src)) in outputs.iter().enumerate() {
        let (first, cols) = match *src {
            Source::Vertex(first, cols) => (Some(first), cols),
            _ => (None, 0),
        };
        let n = e.cols.min(cols);
        let loaded: Option<Vec<V>> = match first {
            Some(first) if n > 0 => Some(
                (0..u32::from(n))
                    .map(|k| {
                        let place = layout.place_of(false, first + k).expect("a declared output has a plane");
                        component_of(&mut s, live, place, &mut halves, |s, plane| {
                            let plane = s.m.i32(plane * count);
                            let dword = s.m.bin(live, Bin::Add, vertex_dword, plane);
                            let off = s.m.bin(live, Bin::Mul, dword, four);
                            let at = s.m.bin(live, Bin::Add, record, off);
                            let l = load(s, live, at, 0b1);
                            s.m.extract(live, l, 0)
                        })
                    })
                    .collect(),
            ),
            _ => None,
        };
        for col in 0..e.cols {
            match &loaded {
                Some(l) if col < n => {
                    let f = l[usize::from(col)];
                    store(&mut s, live, id, col, e.comp, f);
                }
                _ if e.comp == 9 => store(&mut s, live, id, col, 9, fzero),
                _ => {
                    let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), izero];
                    s.op(live, "storeOutput.i32", Attr::NoUnwind, void, 5, &args);
                }
            }
        }
    }
    s.m.terminate(live, Term::Ret);

    // A vertex past the group's count: NaN position (no primitive names it but culled ones).
    let nan = s.m.f32(QNAN);
    for (id, (e, _)) in outputs.iter().enumerate() {
        for col in 0..e.cols {
            if e.comp == 9 {
                let value = if e.kind == 3 { nan } else { fzero };
                store(&mut s, culled, id, col, 9, value);
            } else {
                let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), izero];
                s.op(culled, "storeOutput.i32", Attr::NoUnwind, void, 5, &args);
            }
        }
    }
    s.m.terminate(culled, Term::Ret);
    Ok(HostShader {
        stage: HwStage::Vs,
        dxil: s.finish(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: vec![SLOT_MESH_RECORDS, SLOT_MESH_PLACE],
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        lds_meetings: [0; 2],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(name: &str, index: u32, kind: u8, comp: u8, row: u32, col: u8, cols: u8) -> SigElement {
        SigElement {
            name: name.into(),
            index,
            kind,
            comp,
            interp: default_interp(kind, comp),
            row: Some(row),
            col,
            cols,
            usage: (1u8 << cols) - 1,
            half: false,
        }
    }

    #[test]
    fn layout_places_counts_indices_primitives_and_vertices() {
        let out = vec![el("SV_Position", 0, 3, 9, 0, 0, 4), el("TEXCOORD", 0, 0, 9, 1, 0, 2)];
        let prims = vec![el("TEXCOORD", 1, 0, 5, 0, 0, 1)];
        let l = MeshRecordLayout::new(&out, &prims, 64, 32).unwrap();
        assert_eq!(l.indices_at(), 4);
        // Six declared vertex components (rows of four and two), one primitive component:
        // no planes for the two undeclared columns of the second row.
        assert_eq!(l.components(), (6, 1));
        assert_eq!(l.plane(true), (4 + 32, 32));
        assert_eq!(l.plane(false), (4 + 32 + 32, 64));
        assert_eq!(l.place_of(false, 5), Some((5, None)));
        assert_eq!(l.place_of(false, 6), None);
        assert_eq!(l.record_bytes() % 16, 0);
        assert_eq!(l.record_bytes(), (4 + 32 + 32 * 1 + 64 * 6) * 4);
        assert_eq!(l.corners(), 96);
    }

    #[test]
    fn sparse_and_aliased_components_pack_dense() {
        // A gap row, a two-column row, and a second name for component 0: planes only for
        // the components declared, in component order, the alias sharing component 0's.
        let out = vec![
            el("SV_Position", 0, 3, 9, 0, 0, 4),
            el("TEXCOORD", 0, 0, 9, 2, 1, 2),
            el("TEXCOORD", 1, 0, 9, 0, 0, 1),
        ];
        let l = MeshRecordLayout::new(&out, &[], 128, 128).unwrap();
        assert_eq!(l.components(), (6, 0));
        assert_eq!(l.place_of(false, 0), Some((0, None)));
        assert_eq!(l.place_of(false, 9), Some((4, None)));
        assert_eq!(l.place_of(false, 10), Some((5, None)));
        assert_eq!(l.place_of(false, 4), None);
        // Header, indices, six vertex planes; four a row would have been twelve planes.
        assert_eq!(l.record_bytes(), (4 + 128 + 128 * 6) * 4);
        // No outputs at all still leaves one vertex plane, as four a row left four dwords.
        let bare = MeshRecordLayout::new(&[], &[], 64, 64).unwrap();
        assert_eq!(bare.components(), (1, 0));
        assert_eq!(bare.record_bytes(), (4 + 64 + 64) * 4);
    }

    #[test]
    fn halves_of_one_dword_share_a_plane() {
        // A position, a row of three halves (two in one dword, one alone), and one of two
        // whose partner stands before it.
        let half = |e: SigElement| SigElement { half: true, ..e };
        let out = vec![
            el("SV_Position", 0, 3, 9, 0, 0, 4),
            half(el("TEXCOORD", 0, 0, 9, 1, 0, 3)),
            half(el("TEXCOORD", 1, 0, 9, 2, 0, 2)),
        ];
        let l = MeshRecordLayout::with_halves(&out, &[], 64, 64, &[(4, 5), (9, 8)]).unwrap();
        assert_eq!(l.place_of(false, 3), Some((3, None)));
        assert_eq!(l.place_of(false, 4), Some((4, Some(false))));
        assert_eq!(l.place_of(false, 5), Some((4, Some(true))));
        assert_eq!(l.place_of(false, 6), Some((5, None)));
        assert_eq!(l.place_of(false, 8), Some((6, Some(true))));
        assert_eq!(l.place_of(false, 9), Some((6, Some(false))));
        assert_eq!(l.components(), (9, 0));
        assert_eq!(l.record_bytes(), (4 + 64 + 64 * 7) * 4);
        let vs = mesh_records_vs(&l, None).unwrap();
        assert!(!vs.dxil.is_empty());
    }

    #[test]
    fn vertex_shader_takes_the_pixel_shaders_registers() {
        let out = vec![
            el("SV_Position", 0, 3, 9, 0, 0, 4),
            el("TEXCOORD", 0, 0, 9, 1, 0, 4),
            el("SV_ClipDistance", 0, 6, 9, 2, 0, 2),
        ];
        let prims = vec![el("TEXCOORD", 1, 0, 5, 0, 0, 1)];
        let l = MeshRecordLayout::new(&out, &prims, 64, 64).unwrap();
        let ps_in = vec![
            el("TEXCOORD", 0, 0, 9, 0, 0, 4),
            SigElement { interp: 1, ..el("TEXCOORD", 1, 0, 5, 1, 0, 1) },
            SigElement { interp: 1, ..el("TEXCOORD", 2, 0, 9, 1, 1, 2) },
            SigElement { interp: 1, ..el("SV_IsFrontFace", 0, 13, 5, 2, 0, 1) },
        ];
        let o = outputs(&l, &ps_in, false).unwrap();
        let names: Vec<(&str, u32, Option<u32>, u8)> =
            o.iter().map(|(e, _)| (e.name.as_str(), e.index, e.row, e.col)).collect();
        assert_eq!(
            names,
            [
                ("TEXCOORD", 0, Some(0), 0),
                ("TEXCOORD", 1, Some(1), 0),
                ("TEXCOORD", 2, Some(1), 1),
                ("SV_Position", 0, Some(2), 0),
                ("SV_ClipDistance", 0, Some(3), 0),
            ]
        );
        assert!(matches!(o[1].1, Source::Prim(0, 1)));
        assert!(matches!(o[2].1, Source::Zero));
        assert!(matches!(o[3].1, Source::Vertex(0, 4)));
        assert!(matches!(o[4].1, Source::Vertex(8, 2)));
    }

    #[test]
    fn indexed_vertex_shader_validates_and_refuses_per_primitive_values() {
        let out = vec![el("SV_Position", 0, 3, 9, 0, 0, 4), el("TEXCOORD", 0, 0, 9, 1, 0, 3)];
        let l = MeshRecordLayout::new(&out, &[], 64, 126).unwrap();
        assert!(l.indexable());
        let vs = mesh_records_vs_indexed(&l, None).unwrap();
        assert_eq!(vs.root_uavs, [SLOT_MESH_RECORDS, SLOT_MESH_PLACE]);
        #[cfg(windows)]
        if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
            let mut copy = vs.dxil.clone();
            v.validate(&mut copy).unwrap();
        }
        let prims = vec![el("TEXCOORD", 1, 0, 5, 0, 0, 1)];
        let with_prims = MeshRecordLayout::new(&out, &prims, 64, 126).unwrap();
        assert!(!with_prims.indexable());
        assert!(mesh_records_vs_indexed(&with_prims, None).is_err());
    }

    #[test]
    fn packed_corner_bounds_match_separate_checks() {
        assert!(corner_limit(0).is_none() && corner_limit(513).is_none());
        for n in [1, 3, 32, 63, 64, 127, 128, 192, 255, 256, 511, 512] {
            let (low, bias, flags) = corner_limit(n).unwrap();
            for k in 0..3 {
                for index in 0..1024 {
                    let mut corners = [n - 1; 3];
                    corners[k] = index;
                    let word = corners[0] | (corners[1] << 10) | (corners[2] << 20);
                    let high = word | ((word & low) + bias);
                    assert_eq!(high & flags == 0, index < n, "n={n}, corner={k}, index={index}");
                }
            }
        }
    }

    #[test]
    fn vertex_shader_validates() {
        let out = vec![el("SV_Position", 0, 3, 9, 0, 0, 4), el("TEXCOORD", 0, 0, 9, 1, 0, 3)];
        let l = MeshRecordLayout::new(&out, &[], 128, 128).unwrap();
        let vs = mesh_records_vs(&l, None).unwrap();
        assert_eq!(vs.root_uavs, [SLOT_MESH_RECORDS, SLOT_MESH_PLACE]);
        #[cfg(windows)]
        if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
            let mut copy = vs.dxil.clone();
            v.validate(&mut copy).unwrap();
        }
    }

    #[test]
    fn corner_vertex_inputs_validate_and_skip_primitive_id() {
        use super::super::bary::{BARY_NAME, vertex_copy_name};
        let half = |e: SigElement| SigElement { half: true, ..e };
        let out = vec![
            el("SV_Position", 0, 3, 9, 0, 0, 4),
            half(el("TEXCOORD", 0, 0, 9, 1, 0, 4)),
            el("TEXCOORD", 1, 0, 5, 2, 0, 1),
        ];
        let l = MeshRecordLayout::with_halves(&out, &[], 64, 64, &[(4, 5), (6, 7)]).unwrap();
        let ps_in = vec![
            el("TEXCOORD", 0, 0, 9, 0, 0, 4),
            SigElement { interp: 1, ..el("TEXCOORD", 1, 0, 5, 1, 0, 1) },
            SigElement { interp: 2, ..el(BARY_NAME, 0, 0, 9, 2, 0, 3) },
            SigElement { interp: 1, ..el(&vertex_copy_name(1, "TEXCOORD"), 0, 0, 9, 3, 0, 4) },
            SigElement { interp: 1, ..el(&vertex_copy_name(2, "TEXCOORD"), 1, 0, 5, 4, 0, 1) },
        ];
        let o = outputs(&l, &ps_in, true).unwrap();
        assert!(matches!(o[3].1, Source::VertexAt { corner: 1, col: 0, cols: 4, .. }));
        assert!(matches!(o[4].1, Source::VertexAt { corner: 2, col: 0, cols: 1, .. }));
        assert_eq!(o[3].0.interp, 1);
        assert_eq!(o[4].0.interp, 1);
        // When GS fallback is active (corner_vertex = false), LARPV* must not use VertexAt.
        let o_gs = outputs(&l, &ps_in, false).unwrap();
        assert!(matches!(o_gs[3].1, Source::Zero));
        assert!(matches!(o_gs[4].1, Source::Zero));

        let vs = records_vs(&l, &ps_in, &[], true).unwrap();
        assert_eq!(vs.root_uavs, [SLOT_MESH_RECORDS, SLOT_MESH_PLACE]);
        #[cfg(windows)]
        if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
            let mut copy = vs.dxil.clone();
            v.validate(&mut copy).unwrap();
        }

        // With a fake DXBC ISG1 container, test records_corner_weights directly.
        let make_isg1 = |els: &[SigElement]| -> Vec<u8> {
            let isg1 = super::super::container::signature(els, true);
            let total = 32 + 4 + 8 + isg1.len();
            let mut dxbc = Vec::with_capacity(total);
            dxbc.extend_from_slice(b"DXBC");
            dxbc.extend_from_slice(&[0u8; 16]);
            dxbc.extend_from_slice(&1u32.to_le_bytes());
            dxbc.extend_from_slice(&(total as u32).to_le_bytes());
            dxbc.extend_from_slice(&1u32.to_le_bytes());
            dxbc.extend_from_slice(&36u32.to_le_bytes());
            dxbc.extend_from_slice(b"ISG1");
            dxbc.extend_from_slice(&(isg1.len() as u32).to_le_bytes());
            dxbc.extend_from_slice(&isg1);
            dxbc
        };

        assert!(records_corner_weights(&make_isg1(&ps_in)));
        // LARPV1_* / LARPV2_* alone (without LARPBARY) also works without GS.
        let only_v = vec![
            el("TEXCOORD", 0, 0, 9, 0, 0, 4),
            SigElement { interp: 1, ..el(&vertex_copy_name(1, "TEXCOORD"), 0, 0, 9, 1, 0, 4) },
        ];
        assert!(records_corner_weights(&make_isg1(&only_v)));
        // SV_PrimitiveID (kind == 10) must NOT be handled without GS.
        let with_prim_id = vec![
            el("TEXCOORD", 0, 0, 9, 0, 0, 4),
            SigElement { interp: 1, ..el(&vertex_copy_name(1, "TEXCOORD"), 0, 0, 9, 1, 0, 4) },
            el("SV_PrimitiveID", 0, 10, 5, 2, 0, 1),
        ];
        assert!(!records_corner_weights(&make_isg1(&with_prim_id)));
        assert!(mesh_records_vs_indexed(&l, Some(&make_isg1(&only_v))).is_err());

        // Toggle switch off: LARPV1_* falls back to GS, and records_vs with weights=false
        // drops VertexAt outputs while preserving attribute reads needed by barycentrics_gs.
        TEST_CORNER_VERTEX.set(Some(false));
        assert!(!records_corner_weights(&make_isg1(&ps_in)));
        assert!(!records_corner_weights(&make_isg1(&only_v)));
        let gs_vs = records_vs(
            &l,
            &ps_in,
            &[("TEXCOORD".into(), 0, 0), (vertex_copy_name(1, "TEXCOORD"), 0, 0b11)],
            false,
        )
        .unwrap();
        #[cfg(windows)]
        if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
            let mut copy = gs_vs.dxil.clone();
            v.validate(&mut copy).unwrap();
        }
        assert!(!gs_vs.dxil.is_empty());
        TEST_CORNER_VERTEX.set(None);
    }
}

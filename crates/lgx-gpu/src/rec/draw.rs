//! Draws (V1 §3.5): at each draw the bound title pipeline becomes a card pipeline (programs translated by lgx-isa
//! into a carrier of the same interface, [`crate::pso::table`]), the title's targets become card image views
//! ([`crate::desc::views`]), and the draw is recorded inside a dynamic-rendering pass (load and store), its own or one
//! it shares with the draws around it ([`super::pass`]).
//!
//! User data: console user data dword i is push-constant dword i (28 for graphics); dword 1 is replaced by the 32-bit
//! address of the vertex fetch table (`lgx_isa::frame::VERTEX_TABLE_DWORD`): one card-native typed V# per console
//! vertex input (input layout element k for input k), written into title memory below 4 GiB ([`super::table_blocks`]:
//! the fetch takes a 32-bit table address).
//!
//! The viewport is flipped (negative height): the translated programs export the console's clip space (+Y up). I.

use std::sync::atomic::{AtomicU64, Ordering};

use ash::vk;
use larp_shader::native::StageIo;

use super::held::{Card, IndexPlace};
use super::pass::{Pass, Sent, merged};
use super::state::ListState;
use crate::counters::{Counter, bump};
use crate::desc::views::target;
use crate::obj::list::state;
use crate::obj::pso::template_of;
use crate::obj::{This, once};
use crate::pso::table::{GRAPHICS_WORDS, Made, Missing, Targets};
use crate::pso::{builder, door};
use crate::pso::spirv::{self, VertexTable};
use crate::pso::template::{GraphicsTemplate, Template};
use crate::tex::image::vk_format;

/// The console's rectangle list: 3 vertices a rectangle, drawn as 6 (two triangles) by the vertex program's rectangle
/// form (`lgx_isa::translate_rect_list`), which completes the fourth corner.
pub const RECT_LIST: u32 = 17;

/// Why a draw or dispatch is skipped when its program has no card pipeline (not admitted, or not translated).
pub(super) const NO_PIPELINE: &str = "no card pipeline (not on the list, or no translation)";
pub(super) const NOT_YET: &str = "a card pipeline still being made";

pub(super) fn no_pipeline(why: Missing) -> &'static str {
    match why {
        Missing::Never => NO_PIPELINE,
        Missing::NotYet => NOT_YET,
    }
}

/// Indexed rectangle lists: drawn as triangle lists (the first triangle of each rectangle only), counted.
pub static RECT_LISTS_INDEXED: AtomicU64 = AtomicU64::new(0);

/// Why a draw or dispatch whose root signature needs a table is skipped.
pub(super) const SPILL: &str = "no memory for a table of root arguments";

pub(super) fn skip(s: &mut ListState, why: &'static str) {
    s.queries.missed();
    s.skip = why;
    s.skips.count("draw", why);
    s.stats.skipped += 1;
    bump(Counter::DrawsSkipped);
}

/// Card topology of a title list topology.
fn topology(t: u32) -> vk::PrimitiveTopology {
    match t {
        1 => vk::PrimitiveTopology::POINT_LIST,
        2 => vk::PrimitiveTopology::LINE_LIST,
        3 => vk::PrimitiveTopology::LINE_STRIP,
        5 => vk::PrimitiveTopology::TRIANGLE_STRIP,
        _ => vk::PrimitiveTopology::TRIANGLE_LIST,
    }
}

/// The V# of one vertex input: `texel`, the driver's typed V# over the `range` bytes at the first element, given the
/// vertex buffer's `stride`. Typed buffer accesses can hang the card (`lgx_isa::typed`), so where the strided fetch is
/// not safe it is read unstrided (every vertex reads the first element), and where the element itself is misaligned or
/// has no card format it reads 0. `element`: its bytes.
fn vertex_vsharp(texel: [u32; 4], element: u32, range: u64, stride: u32) -> [u32; 4] {
    use lgx_isa::typed::{NO_RECORDS, safe_element};
    let with = |stride: u32| [texel[0], texel[1] & !(0x3fff << 16) | stride << 16, texel[2], texel[3]];
    if stride > 0 {
        // Records are vertices for a strided typed buffer. The descriptor's stride has 14 bits.
        let mut v = with(stride & 0x3fff);
        v[2] = (range / u64::from(stride)).max(1) as u32;
        if stride <= 0x3fff && safe_element(v, element, 0) {
            return v;
        }
        once!(warn, "lgx: a vertex input whose typed fetch could hang the card (element past its stride, or misaligned stride); read unstrided");
    }
    let v = with(0);
    if safe_element(v, element, 0) {
        return v;
    }
    once!(warn, "lgx: a vertex input whose typed fetch could hang the card (misaligned element, or no such format); it reads 0");
    NO_RECORDS
}

/// Writes the vertex fetch table for the VS's inputs; its 32-bit address. The layout element feeding each VS input:
/// matched by semantic name (case-blind) and index through the input's signature row, so the layout's order does not
/// matter; by position for a program without a signature. Also every element's byte offset, `APPEND_ALIGNED` resolved
/// over the whole layout in its order.
fn pair_inputs(rows: &[u8], sig: &[crate::pso::table::Semantic], elements: &[crate::pso::template::InputElement]) -> (Vec<Option<usize>>, Vec<u32>) {
    let mut next = [0u32; 32];
    let offsets = elements
        .iter()
        .map(|e| {
            let slot = e.slot as usize % 32;
            let at = if e.offset == u32::MAX { next[slot] } else { e.offset };
            next[slot] = at + crate::desc::create::bytes_of_pub(vk_format(e.format as u32)) as u32;
            at
        })
        .collect();
    let pairs = rows
        .iter()
        .enumerate()
        .map(|(k, &row)| {
            if sig.is_empty() {
                return (k < elements.len()).then_some(k);
            }
            let s = sig.iter().find(|s| s.row == u32::from(row))?;
            elements.iter().position(|e| e.index == s.index && e.name.eq_ignore_ascii_case(&s.name))
        })
        .collect();
    (pairs, offsets)
}

fn vertex_table(s: &ListState, vs: &larp_shader::native::NativeProgram, vs_hash: &crate::pso::key::Hash, input: &crate::pso::key::Hash) -> Option<u32> {
    let StageIo::Vs { inputs, .. } = &vs.io else { return Some(0) };
    if inputs.is_empty() {
        return Some(0);
    }
    let host = crate::host::vk()?;
    let layout = crate::pso::template::input_layout(input);
    let at = s.new_table()?;
    // An input without a buffer reads 0.
    let mut table = [crate::desc::create::bytes(lgx_isa::typed::NO_RECORDS); 32];
    let elements = layout.as_ref().map_or(&[][..], |l| &l.elements[..]);
    let rows: Vec<u8> = inputs.iter().map(|i| i.row).collect();
    let (pairs, offsets) = pair_inputs(&rows, &crate::pso::table::programs().inputs(vs_hash), elements);
    for (k, slot) in table.iter_mut().enumerate().take(inputs.len().min(32)) {
        let Some(n) = pairs[k] else {
            bump(Counter::VertexInputUnmatched);
            continue;
        };
        let e = &elements[n];
        let Some(vb) = s.vbs.get(e.slot as usize).filter(|v| v.va != 0) else { continue };
        let offset = offsets[n];
        let f = vk_format(e.format as u32);
        let range = u64::from(vb.size.saturating_sub(offset)).max(4);
        let Some(element) = crate::desc::create::buffer_element(f) else {
            once!(warn, format = e.format, "lgx: a vertex input of a format with no card buffer format; it reads 0");
            continue;
        };
        let texel = crate::desc::create::words(host.desc.texel(vb.va + u64::from(offset), range, f, false));
        *slot = crate::desc::create::bytes(vertex_vsharp(texel, element as u32, range, vb.stride));
    }
    // SAFETY: title memory served read-write; the table is this list's alone until its allocator's reset.
    unsafe { std::ptr::copy_nonoverlapping(table.as_ptr().cast::<u8>(), at as *mut u8, size_of_val(&table)) };
    Some(at as u32)
}

/// The vertex buffers' table for a program that reads them itself ([`crate::pso::spirv`]): the last one written, until
/// the title sets other buffers.
pub(super) fn buffer_table(s: &mut ListState) -> Option<u32> {
    if let Some(at) = s.held.table.filter(|_| s.held.lean || merged()) {
        return Some(at);
    }
    let at = s.new_table()?;
    let sharps = std::array::from_fn(|k| s.vbs.get(k).map_or([0; 4], buffer_vsharp));
    let bytes = std::array::from_fn(|k| s.vbs.get(k).filter(|v| v.va != 0).map_or(0, |v| v.size));
    // SAFETY: as in `vertex_table`; it fits, and its address is on 1 KiB.
    unsafe { (at as *mut VertexTable).write(VertexTable { sharps, bytes }) };
    s.held.table = Some(at as u32);
    Some(at as u32)
}

/// The table of what `p`'s root signature keeps in memory; 0 where it keeps nothing. `p`: a bind point of `s`;
/// `first`: the user word its words begin at.
pub(super) fn spill_table(s: &ListState, p: &super::state::BindPoint, first: u8) -> Option<u64> {
    if !p.spill.any() {
        return Some(0);
    }
    let n = usize::from(p.spill.words);
    // (At most 96 words and the two heaps'.)
    let mut words = [0u32; 98];
    words[..n].copy_from_slice(&p.user[usize::from(first)..][..n]);
    let mut len = n;
    for kind in (0..2).filter(|k| p.spill.heaps >> k & 1 != 0) {
        let start = s.heaps.iter().filter_map(|&h| crate::obj::descriptor_heap::span(h as This)).find(|s| s.0 == kind);
        words[len] = start.map_or(0, |s| s.1 as u32);
        len += 1;
    }
    let at = s.new_table()?;
    // SAFETY: as in `vertex_table`; at most 98 words in a table of 256.
    unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), at as *mut u32, len) };
    Some(at)
}

/// The console's descriptor of a vertex buffer: records of its stride, the last one counted if part of it is there
/// (what lies past the end is cut by the sizes beside it), or bytes without one.
fn buffer_vsharp(vb: &super::state::VertexBuffer) -> [u32; 4] {
    let mut v = super::state::vsharp(vb);
    if vb.va != 0 && vb.stride != 0 {
        v[2] = vb.size.div_ceil(vb.stride);
        v[3] = v[3] & !(3 << 28) | 1 << 28;
    }
    v
}

/// Sends the user data of a draw or dispatch the way its pipeline takes it; `table`: its vertex buffer table, or 0;
/// `spill`: its [`spill_table`].
pub(super) fn send(s: &mut ListState, host: &crate::host::Host, cb: vk::CommandBuffer, made: &Made, user: &[u32], table: u32, spill: u64) {
    if !made.spirv {
        // Push constants of a pipeline layout end the heaps' bindings.
        s.heaps_set = false;
        lgx_vk::submit::user_data(&host.dev.raw, cb, made.pipeline.layout, made.pipeline.push_stages, &user[..usize::from(made.push)]);
        s.stats.user_sends += 1;
        return;
    }
    let point = made.pipeline.bind_point;
    let mut words = push_words(point, user, table, spill);
    if made.stream.is_some() {
        words[..2].copy_from_slice(&[s.stream.reads as u32, (s.stream.reads >> 32) as u32]);
    }
    if point == vk::PipelineBindPoint::GRAPHICS && s.quad != u64::MAX && let Some(word) = door::quad_word() {
        words[word] = hidden_pixels(s.quad);
    }
    if made.by_threads {
        words[builder::THREADS_WORD..][..3].copy_from_slice(&s.threads.unwrap_or(builder::ALL));
    }
    s.send_words(&mut Card(host, cb), point, words);
}

// The four 16-bit fields are in window parity order. Only bit zero of
// each field addresses a sample in a single-sample target.
fn hidden_pixels(mask: u64) -> u32 {
    let h = !mask & 0x0001_0001_0001_0001;
    ((h | (h >> 15) | (h >> 30) | (h >> 45)) & 15) as u32
}

#[test]
fn one_sample_per_quad_pixel() {
    for hidden in 0..16u32 {
        let mut mask = 0u64;
        for i in 0..4 {
            mask |= u64::from(1 - ((hidden >> i) & 1)) << (16 * i);
        }
        assert_eq!(hidden_pixels(mask), hidden);
        assert_eq!(hidden_pixels(mask | 0xfffe_fffe_fffe_fffe), hidden);
    }
}

/// The last word of the pixel program's own, which translations take as a zero.
pub(crate) const ZERO_WORD: usize = spirv::PIXEL_WORDS + 31;

/// The push words of a draw or dispatch ([`crate::pso::spirv`]).
pub(super) fn push_words(point: vk::PipelineBindPoint, user: &[u32], table: u32, spill: u64) -> [u32; spirv::WORDS] {
    let mut words = [0u32; spirv::WORDS];
    words[..user.len()].copy_from_slice(user);
    if spill != 0 {
        words[..2].copy_from_slice(&[spill as u32, (spill >> 32) as u32]);
    }
    if point == vk::PipelineBindPoint::GRAPHICS {
        words.copy_within(..user.len(), spirv::PIXEL_WORDS);
        // (Programs read 30 words of theirs.)
        words[ZERO_WORD] = 0;
        if table != 0 {
            words[..3].copy_from_slice(&[table, 0, 0]);
        }
    }
    words
}

/// The bound targets' card images. D3D12 takes a target's descriptor when it is bound, so they hold until the title
/// binds again ([`super::calls::set_targets`]); with `LGX_MERGE_PASSES` or `LGX_LEAN_DRAWS` a draw looks nothing up
/// before that.
#[derive(Clone, Copy)]
pub struct Bound {
    of: ([usize; 8], u8, usize),
    formats: [vk::Format; 8],
    depth: vk::Format,
    /// The extent is `u32::MAX` across where there is no card target.
    pass: Pass,
    /// Some target the title bound has no card image.
    lacking: bool,
}

impl Bound {
    /// Those of `s`, kept in it if all are there.
    fn of(s: &mut ListState) -> Bound {
        let of = (s.rts, s.n_rt, s.dsv);
        if let Some(b) = s.bound.as_ref().filter(|b| (merged() || s.held.lean) && b.of == of) {
            return *b;
        }
        let mut b = Bound { of, formats: Default::default(), depth: vk::Format::UNDEFINED, pass: Pass::default(), lacking: false };
        let (mut extent, mut layers) = (vk::Extent2D { width: u32::MAX, height: u32::MAX }, u32::MAX);
        // (A pass reaches the area and the slices all its targets have.)
        let mut within = |t: &crate::desc::views::Target| {
            extent = vk::Extent2D { width: extent.width.min(t.extent.width), height: extent.height.min(t.extent.height) };
            layers = layers.min(t.layers);
        };
        b.pass.colours = usize::from(s.n_rt);
        for (i, &h) in s.rts.iter().take(usize::from(s.n_rt)).enumerate() {
            match target(h) {
                Some(t) => {
                    within(&t);
                    (b.formats[i], b.pass.colour[i]) = (t.format, t.view);
                }
                None => b.lacking |= h != 0,
            }
        }
        let depth = if s.dsv != 0 { target(s.dsv) } else { None };
        if let Some(t) = &depth {
            within(t);
            (b.depth, b.pass.depth, b.pass.stencil) = (t.format, t.view, lgx_vk::pipeline::has_stencil(t.format));
        }
        b.pass.extent = extent;
        b.pass.layers = if layers == u32::MAX { 1 } else { layers };
        super::starts::targets(s);
        let whole = !b.lacking && depth.is_some() == (s.dsv != 0);
        s.bound = whole.then_some(b);
        b
    }

    /// What picks the pipeline of a draw to them, beside the title's.
    fn targets(&self, topology: vk::PrimitiveTopology, rect: bool) -> Targets {
        Targets { colour: self.formats, n: self.pass.colours as u8, depth: self.depth, topology, rect, masked: false }
    }
}

/// The rendering area of a draw with no target: up to the far corner of the viewport and of the scissor, whichever is
/// nearer, held to the card's largest.
fn untargeted_area(s: &ListState, most: [u32; 2]) -> vk::Extent2D {
    let v = (s.n_viewports > 0).then(|| s.viewports[0]).unwrap_or_default();
    let mut far = [(v.TopLeftX + v.Width).ceil() as u32, (v.TopLeftY + v.Height).ceil() as u32];
    if s.n_scissors > 0 {
        let r = s.scissors[0];
        far = [far[0].min(r.right.max(0) as u32), far[1].min(r.bottom.max(0) as u32)];
    }
    vk::Extent2D { width: far[0].clamp(1, most[0]), height: far[1].clamp(1, most[1]) }
}

/// Counts uncommon draw state and whether the card received it. Quad masks
/// require a pixel program and a single-sample target.
fn count_rare(s: &mut ListState, t: &GraphicsTemplate, made: &Made, masked: bool) {
    let ((asked, edges), (got, got_edges)) = (crate::pso::table::asks_for(t), made.given);
    let rows = [
        // (Bounds of the whole range keep nothing out.)
        ("depth bounds", asked.depth_bounds && s.fixed.bounds != [0.0, 1.0], got.depth_bounds),
        ("a sample mask", asked.sample_mask.is_some(), got.sample_mask.is_some()),
        ("alpha to coverage", asked.alpha_to_coverage, got.alpha_to_coverage),
        ("edges only", edges, got_edges),
        ("a quad mask", s.quad != u64::MAX && (t.samples > 1 || hidden_pixels(s.quad) != 0), masked),
        ("viewports past the first", s.n_viewports.max(s.n_scissors) > 1, false),
    ];
    for (state, _, got) in rows.into_iter().filter(|r| r.1) {
        s.skips.count(if got { "drawn with" } else { "drawn without" }, state);
    }
}

/// Everything up to the draw call: the pass begun, the pipeline bound, state and user data sent. The command buffer
/// to draw on (end the pass after) and whether the draw is a rectangle list in its rectangle form (6 card vertices
/// per 3 console vertices), or `None` (skipped and counted). Shared with the indirect draws ([`super::indirect`]).
pub(super) fn prepare(s: &mut ListState, indexed: bool) -> Option<(vk::CommandBuffer, bool)> {
    prepare_as(s, indexed, false)
}

/// [`prepare`], for a mesh dispatch where `mesh`.
pub(super) fn prepare_as(s: &mut ListState, indexed: bool, mesh: bool) -> Option<(vk::CommandBuffer, bool)> {
    let Some(cb) = s.recording() else {
        skip(s, "no command buffer");
        return None;
    };
    let Some(host) = crate::host::vk() else {
        skip(s, "no card");
        return None;
    };
    // SAFETY: a packet copied from a live pipeline (the title keeps it alive while lists that bind it record).
    let Some((_, Template::Graphics(t), answers)) = (unsafe { template_of(&s.g.packet) }) else {
        skip(s, "no graphics pipeline bound");
        return None;
    };
    if matches!(t.vertex, crate::pso::key::VertexStage::Ms(_)) != mesh {
        skip(s, "a draw and a pipeline of different kinds (mesh, vertex)");
        return None;
    }
    let by_spirv = spirv::on();
    // The carriers' rectangle form takes the rectangle from the vertex index: non-indexed draws only.
    let rect = s.topology == RECT_LIST && (!indexed || by_spirv) && !mesh;
    if s.topology == RECT_LIST && !rect {
        RECT_LISTS_INDEXED.fetch_add(1, Ordering::Relaxed);
    }
    let bound = Bound::of(s);
    let mut pass = bound.pass;
    let extent = &mut pass.extent;
    if s.dsv == 0 && s.rts[..usize::from(s.n_rt)].iter().all(|&h| h == 0) {
        // The title bound none: a pass that only writes buffers from its pixels (the light proxies into the light
        // grid). It covers what the viewport and scissor let through.
        *extent = untargeted_area(s, host.dev.caps.max_area);
        bump(Counter::UntargetedDraws);
        once!(info, width = extent.width, height = extent.height, "lgx draw: a draw with no target bound runs for its pixel program's writes");
    }
    if extent.width == u32::MAX {
        bump(Counter::NoTarget);
        skip(s, "a draw without a card target");
        return None;
    }
    let (extent, layers) = (*extent, pass.layers);
    let class = if mesh { vk::PrimitiveTopology::TRIANGLE_LIST } else { crate::pso::table::topology_class(topology(s.topology)) };
    let mut targets = bound.targets(class, rect);
    targets.masked = s.quad != u64::MAX && t.samples == 1 && t.ps != [0; 32]
        && door::quad_word().is_some() && hidden_pixels(s.quad) != 0;
    let names = match t.vertex {
        crate::pso::key::VertexStage::Vs(h) | crate::pso::key::VertexStage::Ms(h) => [h, t.ps],
    };
    let made = match answers.get(&targets, || crate::pso::table::graphics(t, &targets)) {
        Ok(made) => {
            crate::tex::look::call(names, "");
            s.drawing_with = names;
            if targets.n == 1 && targets.depth == vk::Format::UNDEFINED && s.n_scissors > 0 {
                s.bars = crate::obj::present::bars::Bars::drawn(&t.ps, [extent.width, extent.height], &s.scissors[0]).or(s.bars);
            }
            made
        }
        Err(why) => {
            crate::tex::look::call(names, no_pipeline(why));
            skip(s, no_pipeline(why));
            return None;
        }
    };
    let vtable = match t.vertex {
        crate::pso::key::VertexStage::Ms(_) => 0,
        crate::pso::key::VertexStage::Vs(vs_hash) => {
            let at = if by_spirv {
                buffer_table(s)
            } else {
                // (Only this route reads the program's inputs here.)
                let Some(vs) = crate::pso::table::programs().get(&vs_hash) else {
                    skip(s, "a vertex program the layer has not read");
                    return None;
                };
                vertex_table(s, &vs, &vs_hash, &t.input)
            };
            let Some(at) = at else {
                skip(s, "no vertex table memory");
                return None;
            };
            at
        }
    };
    let d = &host.dev.raw;
    if bound.lacking {
        once!(info, "lgx draw: a draw with some targets lacking a card image; drawn without them");
    }
    let viewport = match s.viewports.first().filter(|_| s.n_viewports > 0) {
        Some(v) => [v.TopLeftX, v.TopLeftY + v.Height, v.Width, -v.Height, v.MinDepth, v.MaxDepth],
        None => [0.0, extent.height as f32, extent.width as f32, -(extent.height as f32), 0.0, 1.0],
    };
    let scissor = match s.scissors.first().filter(|_| s.n_scissors > 0) {
        Some(r) => {
            let (x, y) = (r.left.max(0), r.top.max(0));
            [x, y, (r.right - x).max(0), (r.bottom - y).max(0)]
        }
        None => [0, 0, extent.width as i32, extent.height as i32],
    };
    if targets.n >= 3 && targets.depth != vk::Format::UNDEFINED && extent.width >= 1024 && extent.height >= 600 {
        static SIZE: std::sync::Once = std::sync::Once::new();
        SIZE.call_once(|| {
            if crate::counters::batch_stats() {
                tracing::info!(?extent, ?viewport, colours = targets.n, "lgx: first large multi-target depth draw");
            }
        });
    }
    let sent = Sent { viewport: viewport.map(f32::to_bits), scissor, blend: s.fixed.blend.map(f32::to_bits), stencil: s.fixed.stencil };
    let mut user = [0u32; GRAPHICS_WORDS as usize];
    user.copy_from_slice(&s.g.user[..GRAPHICS_WORDS as usize]);
    if vtable != 0 && !by_spirv {
        user[lgx_isa::frame::VERTEX_TABLE_DWORD] = vtable;
    }
    made.fill_heaps(&s.heaps, &mut user);
    let Some(spill) = (if by_spirv { spill_table(s, &s.g, crate::obj::root::GFX_LIMIT) } else { Some(0) }) else {
        skip(s, SPILL);
        return None;
    };
    // (What a program reads from the table is not looked at.)
    if spill == 0 && !made.user_ok(&user) {
        skip(s, "a zero address in user data");
        return None;
    }
    super::ledger::note("draw", made, &user);
    if !super::tables::sound("draw", made, &user, &s.heaps) {
        skip(s, super::tables::NOT_A_TEXTURE);
        return None;
    }
    if crate::rec::trail::skipping("draws") {
        skip(s, "LGX_SKIP draws");
        return None;
    }
    let cb = match &made.stream {
        Some(half) => match super::stream::add(s, host, half, names, &user, spill) {
            Some(cb) => cb,
            None => {
                skip(s, "no room for what a mesh program writes");
                return None;
            }
        },
        None => cb,
    };
    s.enter(d, cb, &pass);
    if made.stores {
        // (A mesh program that ran as a compute program ahead of its draw has a barrier for all memory behind it.)
        s.stores_images(super::scope::VERTEX_WRITE | super::scope::PIXEL_WRITE);
    }
    s.count_from_here(d, cb);
    s.bind_pipeline(&mut Card(host, cb), made.pipeline.bind_point, crate::pso::native::bound(made.pipeline.raw));
    let form = (!mesh || made.stream.is_some()).then(|| if rect || mesh { vk::PrimitiveTopology::TRIANGLE_LIST } else { topology(s.topology) });
    s.send_drawing(d, cb, sent, form);
    if made.given.0.depth_bounds {
        let [min, max] = s.fixed.bounds.map(|z| z.clamp(0.0, 1.0));
        // SAFETY: a recording command buffer. (Every time: a pipeline without the test leaves the values undefined.)
        unsafe { d.cmd_set_depth_bounds(cb, min, max) };
    }
    if made.given.0.bias_at_draw {
        let b = t.depth_bias;
        // SAFETY: as above.
        unsafe { d.cmd_set_depth_bias(cb, b.bias as f32 * lgx_vk::pipeline::bias_unit(targets.depth), b.clamp, b.slope) };
    }
    count_rare(s, t, made, targets.masked);
    send(s, host, cb, made, &user, vtable, spill);
    super::trail::label(cb, "draw", &made.names);
    crate::rec::trail::note(cb, "draw", made.names, &user);
    super::freeze::draw(cb, s, t, &user, extent, layers);
    // (SPIR-V's rectangles are made of the console's three vertices each.)
    Some((cb, rect && !by_spirv))
}

/// Card index type of a title index buffer view's format (57: `R16_UINT`; 62, `R8_UINT`, has not been seen).
pub(super) fn index_type(format: u32) -> vk::IndexType {
    if format == 57 { vk::IndexType::UINT16 } else { vk::IndexType::UINT32 }
}

/// Counts the draw just recorded; its pass ends, or stays open for the next one ([`super::pass`]).
pub(super) fn finish(s: &mut ListState) {
    if super::program_time::on()
        && let Some(cb) = s.recording()
    {
        super::program_time::stamp(cb, "draw", s.drawing_with);
    }
    if super::trail::on()
        && let Some(cb) = s.recording()
    {
        super::trail::past(cb, "past a draw");
    }
    s.drawn();
    s.stats.draws += 1;
    s.work = true;
    bump(Counter::Draws);
}

/// `DispatchMesh`. The driver's limit is 65,535 groups a side and 2^22 in all; an empty one draws nothing.
pub(crate) extern "system" fn dispatch_mesh(this: This, x: u32, y: u32, z: u32) {
    let s = state(this);
    s.stats.calls += 1;
    let Some(host) = crate::host::vk() else {
        skip(s, "no card");
        return;
    };
    if x == 0 || y == 0 || z == 0 {
        return;
    }
    if [x, y, z].iter().any(|&n| n > 0xFFFF) || u64::from(x) * u64::from(y) * u64::from(z) > 1 << 22 {
        once!(warn, x, y, z, "lgx: a mesh dispatch past the card's limits");
        skip(s, "a mesh dispatch past the card's limits");
        return;
    }
    // The program has the group's number as one value (x); the console counts on through y and z.
    if y != 1 || z != 1 {
        once!(warn, x, y, z, "lgx: a mesh dispatch of more than one dimension");
        skip(s, "a mesh dispatch of more than one dimension");
        return;
    }
    if super::stream::on(host) {
        super::stream::run(s, crate::obj::list::allocator_of(this), super::stream::Ask::Groups(x));
        return;
    }
    let Some(mesh) = host.dev.mesh.as_ref() else { return };
    if let Some((cb, _)) = prepare_as(s, false, true) {
        // SAFETY: inside the pass `prepare_as` began, with a mesh pipeline bound.
        unsafe { mesh.cmd_draw_mesh_tasks(cb, x, 1, 1) };
        super::freeze::args(cb, "groups", &[x, 1, 1]);
        finish(s);
    }
}

/// 0x60 `DrawInstanced`.
pub(crate) extern "system" fn draw_instanced(this: This, vertices: u32, instances: u32, start_vertex: u32, start_instance: u32) {
    let s = state(this);
    s.stats.calls += 1;
    if let Some((cb, rect)) = prepare(s, false) {
        // A rectangle list: 6 card vertices per rectangle from the same first vertex (the program reads the console
        // index first + 3 x (n / 6) + k).
        let vertices = if rect { vertices / 3 * 6 } else { vertices };
        if let Some(host) = crate::host::vk() {
            // SAFETY: inside the pass `prepare` began.
            unsafe { host.dev.raw.cmd_draw(cb, vertices, instances, start_vertex, start_instance) };
            super::freeze::args(cb, "draw", &[vertices, instances, start_vertex, start_instance]);
        }
        finish(s);
    }
}

/// 0x68 `DrawIndexedInstanced`.
pub(crate) extern "system" fn draw_indexed(this: This, indices: u32, instances: u32, start_index: u32, base_vertex: i32, start_instance: u32) {
    let s = state(this);
    let Some(host) = crate::host::vk() else { return };
    s.stats.calls += 1;
    let look = |ib: super::state::IndexBuffer| {
        let ty = index_type(ib.format);
        let (buffer, offset, room) = host.memory.buffer_at(ib.va)?;
        // With the view's size: past it the console reads zeros, and so does the card.
        Some(IndexPlace { of: ib, buffer, offset, bytes: super::indirect::index_bytes(ib.va, ib.size, room, ty)?, ty })
    };
    let Some(place) = s.index_place(look) else {
        skip(s, "an indexed draw without an index buffer the card sees");
        return;
    };
    if let Some((cb, _)) = prepare(s, true) {
        s.bind_index(&mut Card(host, cb), place);
        // SAFETY: inside the pass `prepare` began, with the index buffer bound.
        unsafe { host.dev.raw.cmd_draw_indexed(cb, indices, instances, start_index, base_vertex, start_instance) };
        super::freeze::args(cb, "indexed", &[indices, instances, start_index, base_vertex as u32, start_instance]);
        finish(s);
    }
}

#[cfg(test)]
mod typed_fetch {
    use super::vertex_vsharp;
    use lgx_isa::typed::{NO_RECORDS, safe};

    // GFX12 buffer formats.
    const R16: u32 = 7;
    const R32: u32 = 22;
    const RG16: u32 = 23;
    const RGBA8: u32 = 42;
    const RG32: u32 = 50;
    const RGBA16: u32 = 57;
    const RGB32: u32 = 60;
    const RGBA32: u32 = 63;

    /// What the fetch of `format` at `base` with `stride` over 960 bytes goes through: its stride and records.
    fn fetch(base: u32, stride: u32, format: u32) -> Option<(u32, u32)> {
        let bytes = lgx_isa::typed::element_bytes(format).unwrap_or(4);
        let texel = [base, 0x45 | bytes << 16, 960 / bytes, 0xFAC | format << 12 | 1 << 28];
        let v = vertex_vsharp(texel, bytes, 960, stride);
        assert!(safe(v, 0), "whatever the table holds is safe");
        if v == NO_RECORDS {
            return None;
        }
        assert_eq!((v[0], v[1] & 0xFFFF, v[3]), (base, 0x45, texel[3]));
        Some((v[1] >> 16, v[2]))
    }

    #[test]
    fn hang_rule() {
        assert_eq!(fetch(0x1000, 32, RGB32), Some((32, 30)));
        assert_eq!(fetch(0x1004, 12, RGBA16), Some((12, 80)), "at most 4 bytes of alignment");
        assert_eq!(fetch(0x1000, 0, RGBA32), Some((0, 60)), "stride 0 is one element for all");
        assert_eq!(fetch(0x1000, 8, RGB32), Some((0, 80)), "element past the stride: unstrided");
        assert_eq!(fetch(0x1000, 14, R32), Some((0, 240)), "stride not 4-aligned: unstrided");
        assert_eq!(fetch(0x1002, 6, R16), Some((6, 160)), "a 16-bit element needs 2");
        assert_eq!(fetch(0x1002, 16, RG32), None, "base not 4-aligned, strided or not");
        assert_eq!(fetch(0x1002, 0, RG32), None);
        assert_eq!(fetch(0x1002, 8, RG16), None, "the whole element, not its channel");
        assert_eq!(fetch(0x1001, 5, RGBA8), None);
        assert_eq!(fetch(0x1000, 0x4004, RGBA32), Some((0, 60)), "a stride past the field's 14 bits");
        assert_eq!(fetch(0x1000, 16, 0), None, "no format");
    }
}

#[cfg(test)]
mod pairing {
    use crate::pso::table::{Semantic, signature};
    use crate::pso::template::InputElement;

    fn el(name: &str, format: i32, offset: u32) -> InputElement {
        InputElement { name: name.into(), index: 0, format, slot: 0, offset, class: 0, step: 0 }
    }

    /// VS_Bink: inputs POSITION row 0, TEXCOORD row 1, COLOR row 2; the title's layout lists POSITION @0 (R32G32B32
    /// float), COLOR @12 (R8G8B8A8 unorm), TEXCOORD @16 (R32G32 float). Paired by position, the colour input read
    /// the coordinates (the video's gradient).
    #[test]
    fn bink_layout_pairs_by_semantic() {
        let sig = [Semantic { row: 0, name: "POSITION".into(), index: 0 }, Semantic { row: 1, name: "TEXCOORD".into(), index: 0 }, Semantic { row: 2, name: "COLOR".into(), index: 0 }];
        let layout = [el("POSITION", 6, 0), el("color", 28, u32::MAX), el("TEXCOORD", 16, u32::MAX)];
        let (pairs, offsets) = super::pair_inputs(&[0, 1, 2], &sig, &layout);
        assert_eq!(pairs, [Some(0), Some(2), Some(1)]);
        assert_eq!(offsets, [0, 12, 16], "APPEND_ALIGNED over the whole layout in its order");
        let (by_position, _) = super::pair_inputs(&[0, 1, 2], &[], &layout);
        assert_eq!(by_position, [Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn isg1_rows_parse() {
        // Two elements; names after the table.
        let mut p = vec![2u8, 0, 0, 0, 8, 0, 0, 0];
        let names_at = 8 + 64;
        for (k, idx, reg) in [(0u32, 0u32, 0u32), (1, 3, 1)] {
            let name_off = names_at + k * 9;
            for w in [0, name_off, idx, 0, 3, reg] {
                p.extend_from_slice(&u32::to_le_bytes(w));
            }
            p.extend_from_slice(&[0x7, 0x7, 0, 0, 0, 0, 0, 0]);
        }
        p.extend_from_slice(b"POSITION\0TEXCOORD\0");
        let s = signature(&p);
        assert_eq!(s, [Semantic { row: 0, name: "POSITION".into(), index: 0 }, Semantic { row: 1, name: "TEXCOORD".into(), index: 3 }]);
    }
}

#[cfg(test)]
mod untargeted {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Direct3D12::*;

    use super::*;

    #[test]
    fn the_area_is_the_viewports_and_the_scissors() {
        let mut s = ListState::new(0);
        let area = |s: &ListState| {
            let e = untargeted_area(s, [16384, 16384]);
            [e.width, e.height]
        };
        assert_eq!(area(&s), [1, 1], "no viewport: nothing is drawn");
        s.viewports[0] = D3D12_VIEWPORT { TopLeftX: 8.0, TopLeftY: 0.0, Width: 100.5, Height: 64.0, MinDepth: 0.0, MaxDepth: 1.0 };
        s.n_viewports = 1;
        assert_eq!(area(&s), [109, 64]);
        s.scissors[0] = RECT { left: 0, top: 0, right: 40, bottom: 9000 };
        s.n_scissors = 1;
        assert_eq!(area(&s), [40, 64]);
        s.viewports[0].Height = 1e9;
        s.scissors[0].bottom = i32::MAX;
        assert_eq!(area(&s), [40, 16384]);
    }

    /// The title's own local light pipelines (a vertex program over a proxy shape, a pixel program that writes the light
    /// grid, no target, conservative raster) and a depth-only one: the card has a pipeline for each and the draw gets as
    /// far as its user data, which this test leaves empty.
    #[test]
    fn the_light_proxies_get_past_their_missing_targets() {
        if crate::host::vk().is_none() {
            return println!("skipped: no Vulkan card");
        }
        let code = |id| crate::rec::indirect::tests::container(id);
        let Some(ps) = code("5ad3a82b1c3cc63a") else { return println!("skipped: no pipeline cache") };
        crate::setup::install().unwrap();
        for (what, id) in [("point", "a67d0bcde30cead3"), ("spot", "7f4b62129572a14d"), ("capsule", "445209c4ba12b9b4")] {
            let vs = code(id).unwrap();
            let of = |c: &Vec<u8>| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
            for depth_only in [false, true] {
                let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC { VS: of(&vs), SampleMask: u32::MAX, PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, ..Default::default() };
                desc.RasterizerState = D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE_ON, ..Default::default() };
                desc.SampleDesc.Count = 1;
                if !depth_only {
                    desc.PS = of(&ps);
                }
                let mut pso: This = std::ptr::null();
                assert_eq!(crate::obj::pso::create_graphics(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);
                // SAFETY: the pipeline just made, alive to the end of the test.
                let packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
                // SAFETY: as above.
                let Some((_, Template::Graphics(t), _)) = (unsafe { template_of(&packet) }) else { panic!("no template") };
                let targets = Targets { depth: if depth_only { vk::Format::D16_UNORM } else { vk::Format::UNDEFINED }, ..crate::pso::table::template_targets(t) };
                let made = crate::pso::table::graphics(t, &targets);
                assert!(made.is_ok(), "{what}, depth only {depth_only}: no card pipeline");
                if depth_only {
                    continue;
                }
                let host = crate::host::vk().unwrap();
                let sub = lgx_vk::submit::Submitter::new(&host.dev).unwrap();
                let cmd = sub.begin().unwrap();
                let mut s = ListState::new(0);
                s.record_into(Some(cmd.cb));
                s.g.packet = packet;
                s.topology = 4;
                s.viewports[0] = D3D12_VIEWPORT { Width: 240.0, Height: 135.0, MaxDepth: 1.0, ..Default::default() };
                s.n_viewports = 1;
                assert!(prepare(&mut s, true).is_none());
                assert_eq!(s.skip, "a zero address in user data", "{what}");
                sub.submit_wait(cmd).unwrap();
            }
        }
    }
}

/// The title's own programs drawing to pixels, on the card.
#[cfg(test)]
mod pixels {
    use larp_shader::dxbc::{Container, FourCC};
    use lgx_vk::HostBuffer;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
    use windows::core::PCSTR;

    use super::*;
    use crate::tex::on_card::{Card, Texture, UNORDERED};

    const W: u32 = 32;
    const RGBA8: i32 = 28;

    fn pipeline(vs: &[u8], ps: &[u8], elements: &[D3D12_INPUT_ELEMENT_DESC]) -> crate::obj::pso::Packet {
        let of = |c: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC { VS: of(vs), PS: of(ps), SampleMask: u32::MAX, PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, NumRenderTargets: 1, ..Default::default() };
        desc.RasterizerState = D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() };
        desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 15;
        desc.RTVFormats[0] = DXGI_FORMAT(RGBA8);
        desc.SampleDesc.Count = 1;
        desc.InputLayout = D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: elements.as_ptr(), NumElements: elements.len() as u32 };
        let mut pso: This = std::ptr::null();
        assert_eq!(crate::obj::pso::create_graphics(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);
        // SAFETY: the pipeline just made, never freed.
        unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() }
    }

    /// A texture whose texels are all different, and what they are.
    fn source(card: &Card) -> (Texture, Vec<[u32; 4]>) {
        let host = card.host;
        let source = Texture::new(RGBA8, UNORDERED, [W, W], 1);
        let out = HostBuffer::new(&host.dev, 16, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let fill = "#version 460\nlayout(local_size_x = 1) in;\nlayout(set = 0, binding = 1, rgba8) uniform writeonly image2D u;\nvoid main() { uvec2 p = gl_GlobalInvocationID.xy; imageStore(u, ivec2(p), vec4(p.x * 8 + 1, p.y * 8 + 1, (p.x * 7 + p.y * 13) & 255, 255 - p.x) / 255.0); }\n";
        let stored = source.unordered_view(RGBA8, 0, 0);
        card.run(|cb| card.compute(cb, fill, vk::ImageView::null(), stored, &out, [W, W]));
        let want = card.texels(source.shader_view(RGBA8), false, [W, W]);
        assert_eq!(want[33].map(|x| (f32::from_bits(x) * 255.0).round()), [9.0, 9.0, 20.0, 254.0], "the source's own texels");
        (source, want)
    }

    /// The title's program pair for rectangles in pixels, as its menu draws them: position, colour and texture place
    /// out of one buffer, a world matrix and the screen's matrix behind the table, written by the title's own calls.
    /// Three draws of one list: with a table whose constant views are of nothing (they read zeros, so it draws nothing;
    /// read from address 0 instead, the card is lost), with one whose matrix covers a corner only, and with the right
    /// one. The target is the texture.
    #[test]
    fn a_rectangle_in_pixels_goes_through_the_matrices_of_its_own_table() {
        let Some(card) = Card::get() else { return };
        let code = |id| crate::rec::indirect::tests::container(id);
        let (Some(vs), Some(ps)) = (code("0602c2384acbb3b2"), code("a78d088fa55aa495")) else { return println!("skipped: no pipeline cache") };
        crate::setup::install().unwrap();
        let host = card.host;
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        let base = title.reserve_served(1 << 20, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        if spirv::on() {
            host.memory.show(base, 1 << 20).unwrap();
        }
        let (source, want) = source(&card);
        let texture = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(RGBA8),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: crate::obj::placed_view::DEFAULT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        let row = |k: usize| std::array::from_fn::<f32, 4, _>(|i| f32::from(u8::from(i == k)));
        let table = |k: u64| base + 0x4000 + k * 0x1000 + 0x1a0;
        for (k, across) in [(0u64, 4 * W), (1, W)] {
            let s = 2.0 / across as f32;
            let (world, view) = (base + 0x8000 + k * 0x1000, base + 0x8400 + k * 0x1000);
            // SAFETY: committed title memory of this test.
            unsafe {
                (world as *mut [[f32; 4]; 4]).write_volatile([row(0), row(1), row(2), row(3)]);
                ((view + 0x160) as *mut [[f32; 4]; 4]).write_volatile([[s, 0.0, 0.0, 0.0], [0.0, -s, 0.0, 0.0], [0.0, 0.0, -1.0, 0.0], [-1.0, 1.0, 0.0, 1.0]]);
                let matrix = crate::desc::create::buffer_view(world, 64, 0, 1, 64, false, DXGI_FORMAT(0), false);
                (table(k) as *mut [u8; 32]).write_volatile(crate::desc::create::v_slot(matrix));
            }
            crate::desc::create::create_srv(std::ptr::null(), source.this, &texture, table(k) + 0x20);
            crate::desc::create::create_cbv(std::ptr::null(), &D3D12_CONSTANT_BUFFER_VIEW_DESC { BufferLocation: view, SizeInBytes: 480 }, table(k) + 0x40);
        }
        crate::desc::create::create_srv(std::ptr::null(), source.this, &texture, base + 0x7020);
        for at in [0, 0x40] {
            crate::desc::create::create_cbv(std::ptr::null(), std::ptr::null(), base + 0x7000 + at);
        }
        #[repr(C)]
        struct Vertex([f32; 3], u32, [f32; 2]);
        let far = W as f32;
        // SAFETY: as above. (The corner nobody gives lies across from the second.)
        unsafe { ((base + 0x1010) as *mut [Vertex; 3]).write_volatile([Vertex([0.0, 0.0, 0.0], u32::MAX, [0.0, 0.0]), Vertex([0.0, far, 0.0], u32::MAX, [0.0, 1.0]), Vertex([far, far, 0.0], u32::MAX, [1.0, 1.0])]) };

        let container = Container::parse(&vs).unwrap();
        let sig = crate::pso::table::signature(container.part(FourCC(*b"ISG1")).unwrap().data);
        println!("inputs {:?}", sig.iter().map(|s| (&s.name, s.index)).collect::<Vec<_>>());
        let names: Vec<_> = sig.iter().map(|s| std::ffi::CString::new(s.name.as_str()).unwrap()).collect();
        for (what, offsets) in [("offsets given", [0, 12, 16]), ("offsets left to the layout", [u32::MAX; 3])] {
            let layout: Vec<_> = (0..3)
                .map(|i| D3D12_INPUT_ELEMENT_DESC { SemanticName: PCSTR(names[i].as_ptr().cast()), SemanticIndex: sig[i].index, Format: DXGI_FORMAT([6, RGBA8, 16][i]), AlignedByteOffset: offsets[i], ..Default::default() })
                .collect();
            let packet = pipeline(&vs, &ps, &layout);
            let dest = Texture::new(RGBA8, 1, [W, W], 1);
            let view = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(RGBA8), ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut slot = Box::new([0u64; 16]);
            let rtv = std::ptr::from_mut(&mut *slot) as usize;
            crate::desc::views::create_rtv(std::ptr::null(), dest.this, &view, rtv as u64);
            card.run(|cb| {
                assert!(target(rtv).unwrap().clear_colour(cb, [0.0; 4]));
                let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
                lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
                let mut s = ListState::new(0);
                s.record_into(Some(cb));
                s.g.packet = packet;
                s.topology = RECT_LIST;
                (s.rts[0], s.n_rt) = (rtv, 1);
                s.vbs[0] = crate::rec::state::VertexBuffer { va: base + 0x1010, size: 0xff0, stride: 24 };
                s.viewports[0] = D3D12_VIEWPORT { Width: W as f32, Height: W as f32, MaxDepth: 1.0, ..Default::default() };
                s.n_viewports = 1;
                for at in [base + 0x7000, table(0), table(1)] {
                    s.g.user[8] = at as u32;
                    let Some((cb, rect)) = prepare(&mut s, false) else { panic!("{what}: {}", s.skip) };
                    // SAFETY: inside the pass `prepare` began.
                    unsafe { host.dev.raw.cmd_draw(cb, if rect { 6 } else { 3 }, 1, 0, 0) };
                    finish(&mut s);
                }
                let merged = crate::rec::pass::merged();
                assert_eq!(s.stats.passes, if merged { 1 } else { 3 }, "draws on one target share a pass");
                // The title's barrier ends the pass; the last draw again, in another.
                crate::rec::barrier::record_groups(&mut s, &[]);
                let (cb, rect) = prepare(&mut s, false).unwrap();
                // SAFETY: as above.
                unsafe { host.dev.raw.cmd_draw(cb, if rect { 6 } else { 3 }, 1, 0, 0) };
                finish(&mut s);
                assert_eq!(s.stats.passes, if merged { 2 } else { 4 }, "a barrier ends it");
                s.outside();
                lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
            });
            let got = card.texels(dest.shader_view(RGBA8), false, [W, W]);
            for y in (0..W as usize).step_by(4) {
                println!("{}", (0..W as usize).step_by(4).map(|x| { let i = y * W as usize + x; if got[i] == want[i] { '=' } else if got[i] == [0; 4] { '.' } else { '#' } }).collect::<String>());
            }
            // (The texture is filtered: a step of 255 either way is right. The carriers get some texels wrong where the
            // rectangle's two triangles meet, not the same ones every time: open, and not looked at there.)
            let near = |i: usize| (0..4).all(|k| (f32::from_bits(got[i][k]) - f32::from_bits(want[i][k])).abs() < 1.5 / 255.0);
            let wrong = (0..want.len()).filter(|&i| !near(i) && (spirv::on() || (i % W as usize).abs_diff(i / W as usize) > 1)).count();
            println!("{what}: {wrong} of {} texels wrong", want.len());
            assert_eq!(wrong, 0, "{what}");
        }
    }

    /// A pixel program that copies a texture, over the whole target: from a triangle made of vertex numbers, and from
    /// vertices fetched from a buffer as triangles, through indices, and as a rectangle whose fourth corner nobody
    /// gives. The target is the texture each time, texel for texel and the right way up.
    #[test]
    fn a_title_texture_is_drawn_texel_for_texel() {
        let Some(card) = Card::get() else { return };
        let code = |id| crate::rec::indirect::tests::container(id);
        let (Some(whole), Some(fetched), Some(ps)) = (code("296d62427f26f69f"), code("620d8548dbce8898"), code("8653e7e2dc1e88dc")) else {
            return println!("skipped: no pipeline cache");
        };
        crate::setup::install().unwrap();
        let host = card.host;
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        let base = title.reserve_served(1 << 20, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        if spirv::on() {
            host.memory.show(base, 1 << 20).unwrap();
        }

        let (source, want) = source(&card);

        // The page: the table (texture, then constants at 0x40), the vertices at 0x1000, the indices at 0x2000.
        let texture = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(RGBA8),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: crate::obj::placed_view::DEFAULT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        let table = base + 0x4000;
        crate::desc::create::create_srv(std::ptr::null(), source.this, &texture, table);
        let constants = crate::desc::create::card_buffer(base + 0x3000, 256, 0, lgx_vk::desc::BufferKind::Storage).unwrap();
        let corners: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        // SAFETY: committed title memory of this test.
        unsafe {
            ((table + 0x40) as *mut [u8; 16]).write_volatile(constants);
            // Triangles, then the three corners of a rectangle.
            ((base + 0x1000) as *mut [[f32; 2]; 9]).write_volatile([0, 1, 2, 2, 1, 3, 0, 1, 2].map(|i: usize| corners[i]));
            ((base + 0x2000) as *mut [u16; 12]).write_volatile([9, 9, 9, 0, 1, 2, 2, 1, 5, 6, 7, 8]);
        }

        let inputs = |code: &[u8], element: &str| {
            let name = std::ffi::CString::new(element).unwrap();
            let layout = [D3D12_INPUT_ELEMENT_DESC { SemanticName: PCSTR(name.as_ptr().cast()), Format: DXGI_FORMAT(16), ..Default::default() }];
            pipeline(code, &ps, &layout)
        };
        let plain = pipeline(&whole, &ps, &[]);
        let container = Container::parse(&fetched).unwrap();
        let sig = crate::pso::table::signature(container.part(FourCC(*b"ISG1")).unwrap().data);
        assert_eq!(sig.len(), 1);
        let from_buffer = inputs(&fetched, &sig[0].name);
        let normal = [
            ("a triangle of vertex numbers", plain, 4, false, 3, 0),
            ("fetched triangles", from_buffer, 4, false, 6, 0),
            ("fetched triangles through indices", from_buffer, 4, true, 6, 3),
            ("a rectangle", from_buffer, RECT_LIST, false, 3, 6),
            ("a rectangle through indices", from_buffer, RECT_LIST, true, 3, 9),
        ];
        let masks = (0..15u64).filter(|_| door::quad_word().is_some()).map(|shown| {
            let mask = (0..4).fold(0, |m, i| m | (((shown >> i) & 1) << (16 * i)));
            (("quad coverage", plain, 4, false, 3, 0), mask)
        });
        for ((what, packet, topology, indexed, count, first), mask) in normal.into_iter().map(|draw| (draw, u64::MAX)).chain(masks) {
            if topology == RECT_LIST && indexed && !spirv::on() {
                continue; // (the carriers draw its first triangle only)
            }
            let dest = Texture::new(RGBA8, 1, [W, W], 1);
            let view = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(RGBA8), ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut slot = Box::new([0u64; 16]);
            let rtv = std::ptr::from_mut(&mut *slot) as usize;
            crate::desc::views::create_rtv(std::ptr::null(), dest.this, &view, rtv as u64);
            card.run(|cb| {
                assert!(target(rtv).unwrap().clear_colour(cb, [0.0; 4]));
                let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
                lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
                let mut s = ListState::new(0);
                s.record_into(Some(cb));
                s.g.packet = packet;
                s.quad = mask;
                s.g.user[..16].fill(table as u32);
                s.topology = topology;
                (s.rts[0], s.n_rt) = (rtv, 1);
                s.vbs[0] = crate::rec::state::VertexBuffer { va: base + 0x1000, size: 72, stride: 8 };
                s.viewports[0] = D3D12_VIEWPORT { Width: W as f32, Height: W as f32, MaxDepth: 1.0, ..Default::default() };
                s.n_viewports = 1;
                let Some((cb, rect)) = prepare(&mut s, indexed) else { panic!("{what}: {}", s.skip) };
                let count = if rect { count / 3 * 6 } else { count };
                // SAFETY: inside the pass `prepare` began.
                unsafe {
                    if indexed {
                        let (buffer, at, _) = host.memory.buffer_at(base + 0x2000).unwrap();
                        host.dev.raw.cmd_bind_index_buffer(cb, buffer, at, vk::IndexType::UINT16);
                        host.dev.raw.cmd_draw_indexed(cb, count, 1, first, 0, 0);
                    } else {
                        host.dev.raw.cmd_draw(cb, count, 1, first, 0);
                    }
                }
                finish(&mut s);
                s.outside();
                lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
            });
            let got = card.texels(dest.shader_view(RGBA8), false, [W, W]);
            let wrong: Vec<usize> = (0..want.len()).filter(|&i| {
                let field = (i & 1) + 2 * ((i / W as usize) & 1);
                let expected = if mask & (1 << (16 * field)) == 0 { [0; 4] } else { want[i] };
                got[i] != expected
            }).collect();
            let show = |i: usize| (i, got[i].map(|x| f32::from_bits(x) * 255.0), want[i].map(|x| f32::from_bits(x) * 255.0));
            println!("{what}: {} of {} texels wrong {:?}", wrong.len(), want.len(), wrong.first().map(|&i| show(i)));
            assert!(wrong.is_empty(), "{what}: {:?}", wrong.iter().take(4).map(|&i| show(i)).collect::<Vec<_>>());
        }
    }
    #[repr(C, align(8))]
    struct Part<T>(u32, T);

    #[repr(C)]
    struct MeshStream {
        mesh: Part<D3D12_SHADER_BYTECODE>,
        depth: Part<D3D12_DEPTH_STENCIL_DESC>,
        raster: Part<D3D12_RASTERIZER_DESC>,
        dsv: Part<DXGI_FORMAT>,
    }

    /// A depth-only mesh program of the title's: 8 meshlets, each a column of the target at a depth of its own. The
    /// group's number, the meshlet's record, its triangles and 16-bit indices, the packed positions behind their header
    /// and both matrices have to be right for every column to be.
    #[test]
    fn title_meshlets_are_drawn_where_they_belong() {
        const GROUPS: u32 = 8;
        const DEPTH: i32 = 40;
        let Some(card) = Card::get() else { return };
        let host = card.host;
        let Some(code) = crate::rec::indirect::tests::container("9337b9222bda011a") else { return println!("skipped: no pipeline cache") };
        if !spirv::on() {
            return println!("skipped: SPIR-V route only");
        }
        crate::setup::install().unwrap();
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        let base = title.reserve_served(1 << 20, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        host.memory.show(base, 1 << 20).unwrap();

        // Meshlets: their number, the words of all triangles, then from byte 12 a record of 16 bytes each (vertices - 1,
        // triangles - 1 from bit 7; first index, first triangle above it), the triangles (three 7-bit corners), the indices.
        let mut words = vec![0u32; 3 + 4 * GROUPS as usize];
        (words[0], words[1]) = (GROUPS, 2 * GROUPS);
        for i in 0..GROUPS {
            let at = 3 + 4 * i as usize;
            (words[at], words[at + 1]) = (3 | 1 << 7, (4 * i) | (2 * i) << 16);
        }
        words.extend((0..GROUPS).flat_map(|_| [1 << 7 | 2 << 14, 2 | 1 << 7 | 3 << 14]));
        // (the vertices lie backwards in their buffer: only the indices put them right)
        let last = 4 * GROUPS - 1;
        words.extend((0..2 * GROUPS).map(|k| (last - 2 * k) | (last - 2 * k - 1) << 16));
        // Vertices: a header (stride in words from bit 5, first vertex's word from bit 9; offset and scale of z, y, x at
        // 0x60 and 0x70), then 24 bits of y and z and 16 of x.
        let mut vertices = vec![0u32; 32];
        vertices[0] = 2 << 5 | 32 << 9;
        vertices[24..32].copy_from_slice(&[0.0f32, -1.0, -1.0, 0.0, 1.0 / 65536.0, 1.0, 2.0 / GROUPS as f32, 0.0].map(f32::to_bits));
        vertices[27] = 0; // the axes as they are
        for n in (0..=last).rev() {
            let (group, corner) = (n / 4, n % 4);
            let (x, y, z) = (group + (corner & 1), (corner >> 1) * 2, (group + 1) * 6144);
            vertices.extend([y & 0xff | z << 8, x << 16 | y >> 8]);
        }
        let row = |k: usize| std::array::from_fn::<f32, 4, _>(|i| f32::from(u8::from(i == k)));
        let table = base + 0x4000;
        // The optimized buffer path reads the plain view in the second half of a title slot.
        let slot = |at: u64, bytes: u64| crate::desc::create::v_slot(
            crate::desc::create::card_buffer(base + at, bytes, 0, lgx_vk::desc::BufferKind::Storage).unwrap(),
        );
        // SAFETY: committed title memory of this test.
        unsafe {
            std::ptr::copy_nonoverlapping(words.as_ptr(), (base + 0x1000) as *mut u32, words.len());
            std::ptr::copy_nonoverlapping(vertices.as_ptr(), (base + 0x2000) as *mut u32, vertices.len());
            ((base + 0x3000) as *mut [[f32; 4]; 4]).write_volatile([row(0), row(1), row(2), row(3)]);
            ((base + 0x3160) as *mut [[f32; 4]; 4]).write_volatile([row(0), row(1), row(2), row(3)]);
            ((table + 0x20) as *mut [u8; 32]).write_volatile(slot(0x1000, 0x1000));
            ((table + 0x40) as *mut [u8; 32]).write_volatile(slot(0x3000, 256));
            ((table + 0x60) as *mut [u8; 32]).write_volatile(slot(0x3000, 1024));
        }

        let indirect = crate::rec::pass::merged();
        let alloc = crate::rec::AllocState::new(0);
        if indirect {
            for v in vertices[32..].chunks_exact_mut(2) {
                v[0] = (v[0] & 255) | (2048 << 8);
            }
            // SAFETY: separate vertices and three single-record calls in the test allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(vertices.as_ptr(), (base + 0x5000) as *mut u32, vertices.len());
                ((base + 0x6000) as *mut [u32; 9]).write([GROUPS, 1, 1, GROUPS / 2, 1, 1, 1, 1, 1]);
            }
        }
        let stream = MeshStream {
            mesh: Part(24, D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() }),
            depth: Part(11, D3D12_DEPTH_STENCIL_DESC { DepthEnable: true.into(), DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL, DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS, ..Default::default() }),
            raster: Part(10, D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() }),
            dsv: Part(16, DXGI_FORMAT(DEPTH)),
        };
        let mut pso: This = std::ptr::null();
        let desc = crate::obj::pso::StreamDesc { size: size_of::<MeshStream>(), stream: (&raw const stream).cast() };
        assert_eq!(crate::obj::pso::create_stream(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);

        let mut dest = Texture::new(39, 2, [W, W], 1);
        let depth = dest.depth_view(DEPTH, 0).unwrap();
        card.run(|cb| assert!(depth.clear_depth(cb, 1, 0.0, 0)));
        let mut s = ListState::new(0);
        s.record_into(Some(crate::rec::open_host_list(0, &alloc).unwrap()));
        // SAFETY: the pipeline just made, never freed.
        s.g.packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
        s.g.user[..16].fill(table as u32);
        // (word 9: the table; 10, 11: the vertices; 12: the way the meshlet is found, 0 by the group's number)
        s.g.user[10..13].copy_from_slice(&[(base + 0x2000) as u32, 0, 0]);
        s.dsv = dest.slot();
        s.viewports[0] = D3D12_VIEWPORT { Width: W as f32, Height: W as f32, MaxDepth: 1.0, ..Default::default() };
        s.n_viewports = 1;
        // A title barrier after every third dispatch: batches in both halves, and in the first again.
        for _ in 0..3 {
            assert!(crate::rec::stream::run(&mut s, &alloc, crate::rec::stream::Ask::Groups(GROUPS)), "{}", s.skip);
            if indirect {
                s.g.user[10] = (base + 0x5000) as u32;
                crate::rec::indirect::tests::mesh_record(&mut s, &alloc, base + 0x600c);
                s.g.user[10] = (base + 0x2000) as u32;
                crate::rec::indirect::tests::mesh_record(&mut s, &alloc, base + 0x6018);
            }
            s.close_records();
        }
        assert_eq!((s.segs.len(), s.stream.turn, s.broken), (6, 3, false));
        let last = s.take_recording().unwrap();
        assert!(crate::rec::close_host_list(last));
        let lists: Vec<_> = s.segs.iter().map(|g| g.list).chain([last]).map(|cb| vk::CommandBufferSubmitInfo::default().command_buffer(cb)).collect();
        // SAFETY: closed command buffers of this test, sent once; the queue is waited for.
        unsafe {
            let q = host.dev.gfx.raw.lock().unwrap();
            host.dev.raw.queue_submit2(*q, &[vk::SubmitInfo2::default().command_buffer_infos(&lists)], vk::Fence::null()).unwrap();
            host.dev.raw.queue_wait_idle(*q).unwrap();
        }
        let got = card.texels(dest.shader_view(41), false, [W, W]);
        let rows: Vec<Vec<f32>> = got.chunks(W as usize).map(|r| r.iter().map(|t| f32::from_bits(t[0])).collect()).collect();
        let want: Vec<f32> = (0..W).map(|x| {
            if indirect && (W / GROUPS..W / 2).contains(&x) { 2048.0 / 65536.0 } else { (x / (W / GROUPS) + 1) as f32 * 6144.0 / 65536.0 }
        }).collect();
        println!("top {:?}\nmid {:?}\nwant {want:?}", rows[0], rows[16]);
        let wrong = rows.iter().flat_map(|r| r.iter().zip(&want)).filter(|(g, w)| (*g - *w).abs() > 1e-5).count();
        assert_eq!(wrong, 0, "of {}", W * W);
    }

    #[repr(C)]
    struct PairStream {
        mesh: Part<D3D12_SHADER_BYTECODE>,
        pixel: Part<D3D12_SHADER_BYTECODE>,
        depth: Part<D3D12_DEPTH_STENCIL_DESC>,
        raster: Part<D3D12_RASTERIZER_DESC>,
        dsv: Part<DXGI_FORMAT>,
        targets: Part<D3D12_RT_FORMAT_ARRAY>,
    }

    /// Mesh programs of the title's with their pixel programs, to five targets and depth, on tables of zeros: whether the
    /// draw ends. `LGX_PAIRS=<mesh>_<pixel>,..` (16 hex digits of each container's blake3). Records an empty pass unless
    /// `LGX_PAIRS_DRAW=<groups>` is set: a draw that does not end costs the card.
    #[test]
    #[ignore = "may cost the card"]
    fn title_mesh_and_pixel_pairs_end() {
        const DEPTH: i32 = 40;
        let Some(card) = Card::get() else { return };
        let host = card.host;
        let mesh = host.dev.mesh.as_ref().expect("mesh shaders");
        let groups: Option<u32> = std::env::var("LGX_PAIRS_DRAW").ok().map(|n| n.parse().unwrap());
        crate::setup::install().unwrap();
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        let base = title.reserve_served(1 << 20, crate::mem::Class::Graphics32, 0, 0, 0).unwrap();
        title.flush_remaps();
        host.memory.show(base, 1 << 20).unwrap();
        for pair in std::env::var("LGX_PAIRS").expect("LGX_PAIRS").split(',') {
            let (ms, ps) = pair.split_once('_').unwrap();
            let [ms, ps] = [ms, ps].map(|id| crate::rec::indirect::tests::container(id).expect("a container"));
            let code = |c: &Vec<u8>| D3D12_SHADER_BYTECODE { pShaderBytecode: c.as_ptr().cast(), BytecodeLength: c.len() };
            let mut formats = D3D12_RT_FORMAT_ARRAY { NumRenderTargets: 5, ..Default::default() };
            formats.RTFormats[..5].fill(DXGI_FORMAT(RGBA8));
            let stream = PairStream {
                mesh: Part(24, code(&ms)),
                pixel: Part(2, code(&ps)),
                depth: Part(11, D3D12_DEPTH_STENCIL_DESC { DepthEnable: true.into(), DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL, DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS, ..Default::default() }),
                raster: Part(10, D3D12_RASTERIZER_DESC { FillMode: D3D12_FILL_MODE_SOLID, CullMode: D3D12_CULL_MODE_NONE, DepthClipEnable: true.into(), ..Default::default() }),
                dsv: Part(16, DXGI_FORMAT(DEPTH)),
                targets: Part(15, formats),
            };
            let mut pso: This = std::ptr::null();
            let desc = crate::obj::pso::StreamDesc { size: size_of::<PairStream>(), stream: (&raw const stream).cast() };
            assert_eq!(crate::obj::pso::create_stream(std::ptr::null(), &desc, &crate::obj::IID_UNKNOWN, &mut pso), 0);
            let mut dest = Texture::new(39, 2, [W, W], 1);
            let depth = dest.depth_view(DEPTH, 0).unwrap();
            let colours: Vec<Texture> = (0..5).map(|_| Texture::new(RGBA8, 1, [W, W], 1)).collect();
            let mut slots: Vec<Box<[u64; 16]>> = (0..5).map(|_| Box::new([0u64; 16])).collect();
            let view = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(RGBA8), ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
            let rtvs: Vec<usize> = slots.iter_mut().map(|s| std::ptr::from_mut(&mut **s) as usize).collect();
            for (c, r) in colours.iter().zip(&rtvs) {
                crate::desc::views::create_rtv(std::ptr::null(), c.this, &view, *r as u64);
            }
            let from = std::time::Instant::now();
            card.run(|cb| {
                assert!(depth.clear_depth(cb, 1, 0.0, 0));
                rtvs.iter().for_each(|r| assert!(target(*r).unwrap().clear_colour(cb, [0.0; 4])));
                let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
                lgx_vk::submit::barrier(&host.dev.raw, cb, all.0, all.1, all.0, all.1);
                let mut s = ListState::new(0);
                s.record_into(Some(cb));
                // SAFETY: the pipeline just made, never freed.
                s.g.packet = unsafe { pso.cast::<u8>().add(0x10).cast::<crate::obj::pso::Packet>().read() };
                // (as the title gives them: four tables, a buffer's address in two words, the draw's own word, both heaps)
                let table = base as u32;
                s.g.user[8..17].copy_from_slice(&[table, table, table, table, (base >> 32) as u32, 0, 0x02f8_1bb0, table, table]);
                s.rts[..5].copy_from_slice(&rtvs);
                (s.n_rt, s.dsv) = (5, dest.slot());
                s.viewports[0] = D3D12_VIEWPORT { Width: W as f32, Height: W as f32, MaxDepth: 1.0, ..Default::default() };
                s.n_viewports = 1;
                let Some((cb, _)) = prepare_as(&mut s, false, true) else { panic!("{pair}: {}", s.skip) };
                if let Some(n) = groups {
                    // SAFETY: inside the pass `prepare_as` began, with a mesh pipeline bound.
                    unsafe { mesh.cmd_draw_mesh_tasks(cb, n, 1, 1) };
                }
                finish(&mut s);
                s.outside();
            });
            println!("{pair}: {} in {} ms", if groups.is_some() { "drawn, ended" } else { "recorded without its draw" }, from.elapsed().as_millis());
        }
    }
}

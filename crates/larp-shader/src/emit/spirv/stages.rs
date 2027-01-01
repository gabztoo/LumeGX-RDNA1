//! What the stages that draw take and give on a Vulkan card ([`super::super::vulkan`]).
//!
//! * **Between the stages** each component is a 32-bit float in the place the [`Link`](crate::emit::vulkan::Link) gives it.
//! * **Vertex attributes** are fetched by the program itself, as the console's are, by the pipeline's input layout
//!   ([`Element`]): user words 0 and 1 name a table of the vertex buffers' descriptors, 32 of them, and behind those each one's
//!   size in bytes. An element past its buffer's end, or without a buffer, reads zeros.
//! * **Barycentrics** are the card's own, of every interpolation mode, and so is one vertex's value of an attribute
//!   (`VK_AMD_shader_explicit_vertex_parameter`, which an RX 5000's driver has where it lacks the KHR extension): no geometry
//!   program.
//! * All else is a built-in. What D3D12 and Vulkan count differently is put right here: a vertex's and an instance's number
//!   without the draw's base, and the position's w in a pixel program, which Vulkan gives as its reciprocal.
//!
//! The views of `by_hash::ORDERED_VIEWS` are written in no order here: no extension for it is asked for.

use std::rc::Rc;

use super::*;
use crate::emit::bitcode::spirv::{Call, Id, Outside, Refused, Views, Writer, cap, class, op};
use crate::emit::vulkan::{self, Drawn, Output, Place};

/// An element of a pipeline's input layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub index: u32,
    /// `DXGI_FORMAT`.
    pub format: u32,
    pub slot: u32,
    /// Its byte in the slot's vertex, or [`BEHIND_THE_LAST`].
    pub offset: u32,
    /// It advances by instances, every `step` of them (0: never), and not by vertices.
    pub per_instance: bool,
    pub step: u32,
}

/// `D3D12_APPEND_ALIGNED_ELEMENT`: right behind the slot's element before it.
pub const BEHIND_THE_LAST: u32 = u32::MAX;

/// Vertex buffers in the table, and the byte their sizes begin at.
const BUFFERS: u32 = 32;
const SIZES: u32 = 16 * BUFFERS;

/// The console's buffer format with the same channels as `format`, and whether red and blue change places.
fn console_format(format: u32) -> Option<(u8, bool)> {
    let same = |f: u8| Some((f, false));
    match format {
        2 => same(77),
        3 => same(75),
        4 => same(76),
        6 => same(74),
        7 => same(72),
        8 => same(73),
        10 => same(71),
        11 => same(65),
        12 => same(69),
        13 => same(66),
        14 => same(70),
        16 => same(64),
        17 => same(62),
        18 => same(63),
        24 => same(50),
        25 => same(54),
        26 => same(36),
        28 => same(56),
        30 => same(60),
        31 => same(57),
        32 => same(61),
        34 => same(29),
        35 => same(23),
        36 => same(27),
        37 => same(24),
        38 => same(28),
        41 => same(22),
        42 => same(20),
        43 => same(21),
        49 => same(14),
        50 => same(18),
        51 => same(15),
        52 => same(19),
        54 => same(13),
        56 => same(7),
        57 => same(11),
        58 => same(8),
        59 => same(12),
        61 => same(1),
        62 => same(5),
        63 => same(2),
        64 => same(6),
        87 => Some((56, true)),
        _ => None,
    }
}

/// The bytes of an element of `format`, and of its widest channel (of a packed one, all of it).
fn size_of(format: u32) -> Option<(u32, u32)> {
    let (bits, _) = buffer_format(console_format(format)?.0)?;
    let whole = bits.iter().all(|b| b % 8 == 0);
    Some((bits.iter().sum::<u32>() / 8, if whole { bits[0] / 8 } else { 4 }))
}

/// Where element `n` of `layout` begins in its slot's vertex.
fn offset_of(layout: &[Element], n: usize) -> Option<u32> {
    let mut next = 0;
    for e in layout[..=n].iter().filter(|e| e.slot == layout[n].slot) {
        let (bytes, channel) = size_of(e.format)?;
        let at = if e.offset == BEHIND_THE_LAST { u32::next_multiple_of(next, channel) } else { e.offset };
        if std::ptr::eq(e, &layout[n]) {
            return Some(at);
        }
        next = at + bytes;
    }
    None
}

/// The vertex attributes fetched, by input element. (A name for it: a type with a comma in the lowering's field would be half
/// left out of the shader cache's key, `src_hash.rs`.)
pub(super) type Fetched = HashMap<usize, [V; 4]>;

/// Of [`vulkan::DRAW`]: which number.
const VERTEX: u32 = 0;
const INSTANCE: u32 = 1;
const FIRST_INSTANCE: u32 = 2;

impl Lower<'_> {
    /// A channel of a vertex attribute. Its element is fetched whole, once.
    pub(super) fn vk_attribute(&mut self, row: u8, channel: u8) -> Val {
        let Some((id, col)) = self.find_input(row, channel) else { return Val::Missing("a vertex input the signature lacks") };
        if let Some(all) = self.fetched.get(&id) {
            return Val::I32(all[usize::from(col)]);
        }
        let drawn = vulkan::drawn();
        let (name, index) = (&self.s.inputs[id].name, self.s.inputs[id].index);
        let found = drawn.fetch.iter().position(|e| e.index == index && e.name.eq_ignore_ascii_case(name));
        let here = std::mem::replace(&mut self.cur, self.s.entry);
        let all = match found {
            Some(n) => self.vk_fetch(&drawn.fetch, n),
            // (One the layout lacks reads zeros.)
            None => Ok([self.s.m.i32(0); 4]),
        };
        self.cur = here;
        match all {
            Ok(all) => {
                self.fetched.insert(id, all);
                Val::I32(all[usize::from(col)])
            }
            Err(why) => Val::Missing(why),
        }
    }

    fn vk_fetch(&mut self, layout: &[Element], n: usize) -> Result<[V; 4], Why> {
        const WHY: Why = "a vertex attribute of a format that is not known";
        let e = &layout[n];
        let ((format, swapped), (bytes, _)) = (console_format(e.format).ok_or(WHY)?, size_of(e.format).ok_or(WHY)?);
        let offset = offset_of(layout, n).ok_or(WHY)?;
        if e.slot >= BUFFERS {
            return Err("a vertex buffer past the 32nd");
        }
        let c = self.cur;
        let number = |l: &mut Self, which: u32| {
            let which = l.s.m.i32(which);
            l.s.op(c, "vkDraw", Attr::ReadNone, l.s.t.i32, vulkan::DRAW, &[which])
        };
        let index = match (e.per_instance, e.step) {
            (false, _) => number(self, VERTEX),
            (true, 0) => number(self, FIRST_INSTANCE),
            (true, 1) => number(self, INSTANCE),
            (true, step) => {
                let (at, first, step) = (number(self, INSTANCE), number(self, FIRST_INSTANCE), self.s.m.i32(step));
                let past = self.s.m.bin(c, Bin::Sub, at, first);
                let past = self.s.m.bin(c, Bin::UDiv, past, step);
                self.s.m.bin(c, Bin::Add, first, past)
            }
        };
        // The buffer: its address and stride, its records and its bytes.
        let (lo, hi, yes) = (vulkan::pushed(&mut self.s, 0), vulkan::pushed(&mut self.s, 1), self.s.m.bool(true));
        let table = self.join64(lo, hi);
        let table = vulkan::address(&mut self.s, c, table, yes, vulkan::FIXED);
        let (sharp, size) = (self.s.m.i32(16 * e.slot), self.s.m.i32(SIZES + 4 * e.slot));
        // (Formats of 32-bit whole numbers: three of them, and one.)
        let sharp = self.format_load(table, sharp, 72, 3)?;
        let size = self.format_load(table, size, 20, 1)?[0];
        let k = |l: &mut Self, v: u32| l.s.m.i32(v);
        let (sixteen, low, widest, offset, bytes) = (k(self, 16), k(self, 0xFFFF), k(self, 0x3FFF), k(self, offset), k(self, bytes));
        let hi = self.s.m.bin(c, Bin::And, sharp[1], low);
        let stride = self.s.m.bin(c, Bin::LShr, sharp[1], sixteen);
        let stride = self.s.m.bin(c, Bin::And, stride, widest);
        let byte = self.s.m.bin(c, Bin::Mul, index, stride);
        let byte = self.s.m.bin(c, Bin::Add, byte, offset);
        let end = self.s.m.bin(c, Bin::Add, byte, bytes);
        // (The first keeps the product of the second within 32 bits.)
        let counted = self.s.m.cmp(c, pred::IULT, index, sharp[2]);
        let ends = self.s.m.cmp(c, pred::IULE, end, size);
        let within = self.s.m.bin(c, Bin::And, counted, ends);
        // At address 0 there is no memory of the title's, and zeros are read.
        let zero = k(self, 0);
        let [lo, hi, byte] = [sharp[0], hi, byte].map(|x| self.s.m.select(c, within, x, zero));
        let (memory, past) = self.vk_memory(lo, hi);
        let at = self.s.m.bin(c, Bin::Add, byte, past);
        let all = self.format_load(memory, at, format, 4)?;
        Ok(if swapped { [all[2], all[1], all[0], all[3]] } else { [all[0], all[1], all[2], all[3]] })
    }
}

/// Built-in variables.
mod built {
    pub const POSITION: u32 = 0;
    pub const CLIP_DISTANCE: u32 = 3;
    pub const CULL_DISTANCE: u32 = 4;
    pub const PRIMITIVE: u32 = 7;
    pub const LAYER: u32 = 9;
    pub const VIEWPORT: u32 = 10;
    pub const FRAG_COORD: u32 = 15;
    pub const FRONT_FACING: u32 = 17;
    pub const SAMPLE: u32 = 18;
    pub const SAMPLE_MASK: u32 = 20;
    pub const FRAG_DEPTH: u32 = 22;
    pub const VERTEX_INDEX: u32 = 42;
    pub const INSTANCE_INDEX: u32 = 43;
    pub const BASE_VERTEX: u32 = 4424;
    pub const BASE_INSTANCE: u32 = 4425;
    pub const STENCIL: u32 = 5014;
}

/// Decorations.
mod is {
    pub const BUILT_IN: u32 = 11;
    pub const NO_PERSPECTIVE: u32 = 13;
    pub const FLAT: u32 = 14;
    pub const CENTROID: u32 = 16;
    pub const SAMPLE: u32 = 17;
    pub const LOCATION: u32 = 30;
    pub const COMPONENT: u32 = 31;
    pub const INDEX: u32 = 32;
    pub const EXPLICIT: u32 = 4999;
}

/// Execution modes.
mod mode {
    pub const DEPTH_REPLACING: u32 = 12;
    pub const DEPTH_GREATER: u32 = 14;
    pub const DEPTH_LESS: u32 = 15;
    pub const STENCIL_REPLACING: u32 = 5027;
}

const BY_VERTEX: &str = "SPV_AMD_shader_explicit_vertex_parameter";

/// The decorations of an interpolation mode of DXIL's; none for a mode it has not.
fn interpolation(mode: u8) -> Option<&'static [u32]> {
    Some(match mode {
        1 => &[is::FLAT],
        2 => &[],
        3 => &[is::CENTROID],
        4 => &[is::NO_PERSPECTIVE],
        5 => &[is::NO_PERSPECTIVE, is::CENTROID],
        6 => &[is::SAMPLE],
        7 => &[is::NO_PERSPECTIVE, is::SAMPLE],
        _ => return None,
    })
}

/// The built-in with the barycentrics of that mode.
fn barycentrics(mode: u8) -> Option<u32> {
    Some(match mode {
        2 => 4995,
        3 => 4996,
        6 => 4997,
        4 => 4992,
        5 => 4993,
        7 => 4994,
        _ => return None,
    })
}

/// The inputs and outputs of a vertex or pixel program, and its memory and descriptors ([`Views`]).
pub(in crate::emit) struct Stages {
    views: Views,
    pixel: bool,
    amd: bool,
    drawn: Rc<Drawn>,
    inputs: Vec<SigElement>,
    outputs: Vec<SigElement>,
    /// Places read vertex by vertex.
    apart: HashSet<u8>,
    /// Places read already, with their modes.
    modes: HashMap<u8, u8>,
    places: HashMap<Place, Id>,
    /// The vectors of a joined link's locations.
    joined: HashMap<u8, Id>,
    /// By storage class and number.
    built: HashMap<(u32, u32), Id>,
    targets: HashMap<u32, Id>,
    /// The colour targets written, a bit each.
    pub written: u8,
}

impl Stages {
    pub fn new(s: &Shader, views: Views, amd: bool) -> Self {
        let drawn = vulkan::drawn();
        let mut apart = HashSet::new();
        for args in s.m.calls_of(137) {
            if let (Some(id), Some(col)) = (s.m.int_value(args[0]), s.m.int_value(args[2]))
                && let Some(Some(place)) = input_at(&s.inputs[id as usize], col as u8).and_then(|k| drawn.link.input(k))
            {
                apart.insert(place.location);
            }
        }
        Stages {
            views,
            pixel: s.pixel,
            amd,
            drawn,
            inputs: s.inputs.clone(),
            outputs: s.outputs.clone(),
            apart,
            modes: HashMap::new(),
            places: HashMap::new(),
            joined: HashMap::new(),
            built: HashMap::new(),
            targets: HashMap::new(),
            written: 0,
        }
    }

    /// A built-in variable of type `ty`; the numbers a pixel program takes are of its triangle, `flat`.
    fn built(&mut self, w: &mut Writer, storage: u32, number: u32, ty: Id, flat: bool) -> Id {
        *self.built.entry((storage, number)).or_insert_with(|| {
            let var = w.new_variable(ty, storage, None);
            w.decorate(&[var, is::BUILT_IN, number]);
            if flat && self.pixel {
                w.decorate(&[var, is::FLAT]);
            }
            var
        })
    }

    /// A pointer to component `k` of the variable `var`, of type `of`.
    fn part(w: &mut Writer, storage: u32, var: Id, of: Id, k: u32) -> Id {
        let (ptr, k) = (w.global(op::TYPE_POINTER, 0, &[storage, of]), w.number(k));
        w.make(op::ACCESS_CHAIN, ptr, &[var, k])
    }

    /// Reads a whole number that is an input by itself.
    fn whole(&mut self, w: &mut Writer, number: u32) -> Id {
        let u = w.int(32);
        let var = self.built(w, class::INPUT, number, u, true);
        w.make(op::LOAD, u, &[var])
    }

    /// The distance at column `col` of element `id`, of all those of its kind: a variable with them all.
    fn distance(&mut self, w: &mut Writer, id: usize, col: u32) -> Id {
        let (all, storage) = if self.pixel { (&self.inputs, class::INPUT) } else { (&self.outputs, class::OUTPUT) };
        let e = &all[id];
        let (number, cap) = if e.kind == 6 { (built::CLIP_DISTANCE, cap::CLIP_DISTANCE) } else { (built::CULL_DISTANCE, cap::CULL_DISTANCE) };
        let count = |f: &dyn Fn(&SigElement) -> bool| all.iter().filter(|h| h.kind == e.kind && f(h)).map(|h| u32::from(h.cols)).sum::<u32>();
        let (before, all) = (count(&|h| h.index < e.index), count(&|_| true));
        w.capability(cap);
        let (f, all) = (w.float(32), w.number(all));
        let ty = w.global(op::TYPE_ARRAY, 0, &[f, all]);
        let var = self.built(w, storage, number, ty, false);
        Self::part(w, storage, var, f, before + col)
    }

    /// The variable of a place between the stages.
    fn place(&mut self, w: &mut Writer, place: Place, mode: u8) -> Result<Id, Refused> {
        if self.pixel && *self.modes.entry(place.location).or_insert(mode) != mode {
            return Err(Refused::None("values of one row interpolated two ways".into()));
        }
        if let Some(&var) = self.places.get(&place) {
            return Ok(var);
        }
        let f = w.float(32);
        let var = w.new_variable(f, if self.pixel { class::INPUT } else { class::OUTPUT }, None);
        w.decorate(&[var, is::LOCATION, u32::from(place.location)]);
        if place.component != 0 {
            w.decorate(&[var, is::COMPONENT, u32::from(place.component)]);
        }
        if self.pixel && self.apart.contains(&place.location) {
            w.decorate(&[var, is::EXPLICIT]);
        } else if self.pixel {
            let how = interpolation(mode).ok_or_else(|| Refused::None(format!("the interpolation mode {mode}")))?;
            for &d in how {
                if d == is::SAMPLE {
                    w.capability(cap::SAMPLE_RATE);
                }
                w.decorate(&[var, d]);
            }
        }
        self.places.insert(place, var);
        Ok(var)
    }

    /// Writes the 32-bit float `x` to a place of the link.
    fn hand_on(&mut self, w: &mut Writer, place: Place, x: Id) -> Result<(), Refused> {
        if !self.drawn.link.is_joined() {
            let var = self.place(w, place, 0)?;
            w.effect(op::STORE, &[var, x]);
            return Ok(());
        }
        let f = w.float(32);
        let var = *self.joined.entry(place.location).or_insert_with(|| {
            let four = w.vector(f, 4);
            let none = w.global(op::CONSTANT_NULL, four, &[]);
            let var = w.new_variable(four, class::OUTPUT, Some(none));
            w.decorate(&[var, is::LOCATION, u32::from(place.location)]);
            var
        });
        let to = Self::part(w, class::OUTPUT, var, f, u32::from(place.component));
        let x = match place.half {
            None => x,
            // (The other half may be there already.)
            Some(high) => {
                let (u, none) = (w.int(32), w.global(op::CONSTANT, f, &[0]));
                let bits = if high { w.halves(none, x) } else { w.halves(x, none) };
                let there = w.make(op::LOAD, f, &[to]);
                let (there, other) = (w.make(op::BITCAST, u, &[there]), w.number(if high { 0xFFFF } else { 0xFFFF_0000 }));
                let there = w.make(op::AND, u, &[there, other]);
                let all = w.make(op::OR, u, &[there, bits]);
                w.make(op::BITCAST, f, &[all])
            }
        };
        w.effect(op::STORE, &[to, x]);
        Ok(())
    }

    /// An attribute's value as its mode says, or at vertex `k`: the one that barycentric 0 (what the two others leave), I or J is
    /// the weight of. Which vertex of the draw each is the extension leaves open.
    fn attribute(&mut self, w: &mut Writer, call: &Call, id: usize, col: u8, k: Option<u32>) -> Result<(), Refused> {
        let (e, ty) = (&self.inputs[id], w.ty(call.ty)?);
        let mode = e.interp;
        let place = match input_at(e, col).and_then(|k| self.drawn.link.input(k)) {
            None => return Err(Refused::None("an input the link does not know".into())),
            // (Nothing feeds it.)
            Some(None) => {
                let zero = w.constant_of(call.ty, 0)?;
                w.write(op::COPY, ty, call.result, &[zero]);
                return Ok(());
            }
            Some(Some(place)) => place,
        };
        if k.is_none() && self.apart.contains(&place.location) {
            return Err(Refused::None(format!("a row read by vertex and also by the mode {mode}")));
        }
        let f = w.float(32);
        let var = self.place(w, place, mode)?;
        let whole = ty != f;
        let to = if whole { w.id() } else { call.result };
        if let Some(k) = k {
            self.by_vertex(w)?;
            let (set, k) = (w.import(BY_VERTEX), w.number(k));
            w.write(op::EXT_INST, f, to, &[set, 1, var, k]);
        } else {
            w.write(op::LOAD, f, to, &[var]);
        }
        if whole {
            w.write(op::BITCAST, ty, call.result, &[to]);
        }
        Ok(())
    }

    fn by_vertex(&self, w: &mut Writer) -> Result<(), Refused> {
        if !self.amd {
            return Err(Refused::None("barycentrics on a card that is not AMD's".into()));
        }
        w.extension(BY_VERTEX);
        Ok(())
    }

    fn input(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let (id, col) = element_of(w, call)?;
        let Some(e) = self.inputs.get(id) else { return Err(Refused::None("an input that is not declared".into())) };
        let (kind, mode) = (e.kind, e.interp);
        let (f, u, to) = (w.float(32), w.int(32), call.result);
        match (kind, self.pixel) {
            (0, true) => return self.attribute(w, call, id, col, None),
            // (The console's numbers are without the base.)
            (1 | 2, false) => {
                w.capability(cap::DRAW_PARAMETERS);
                let [at, first] = if kind == 1 { [built::VERTEX_INDEX, built::BASE_VERTEX] } else { [built::INSTANCE_INDEX, built::BASE_INSTANCE] };
                let (at, first) = (self.whole(w, at), self.whole(w, first));
                w.write(op::I_SUB, u, to, &[at, first]);
            }
            (3, true) => {
                let four = w.vector(f, 4);
                let var = self.built(w, class::INPUT, built::FRAG_COORD, four, false);
                let p = Self::part(w, class::INPUT, var, f, u32::from(col));
                if col == 3 {
                    let (x, one) = (w.make(op::LOAD, f, &[p]), w.global(op::CONSTANT, f, &[1f32.to_bits()]));
                    w.write(op::F_DIV, f, to, &[one, x]);
                } else {
                    w.write(op::LOAD, f, to, &[p]);
                }
            }
            (4 | 5 | 10, true) => {
                w.capability(cap::GEOMETRY);
                if kind == 5 {
                    // (MultiViewport)
                    w.capability(57);
                }
                let x = self.whole(w, match kind {
                    4 => built::LAYER,
                    5 => built::VIEWPORT,
                    _ => built::PRIMITIVE,
                });
                w.write(op::COPY, u, to, &[x]);
            }
            (6 | 7, true) => {
                let p = self.distance(w, id, u32::from(col));
                w.write(op::LOAD, f, to, &[p]);
            }
            (12, true) => {
                w.capability(cap::SAMPLE_RATE);
                let x = self.whole(w, built::SAMPLE);
                w.write(op::COPY, u, to, &[x]);
            }
            (13, true) => {
                let b = w.boolean();
                let var = self.built(w, class::INPUT, built::FRONT_FACING, b, true);
                let x = w.make(op::LOAD, b, &[var]);
                let (yes, no) = (w.number(u32::MAX), w.number(0));
                w.write(op::SELECT, u, to, &[x, yes, no]);
            }
            (14, true) => {
                let p = self.mask(w, class::INPUT);
                w.write(op::LOAD, u, to, &[p]);
            }
            // The weights of vertices 1 and 2; that of vertex 0 is what they leave.
            (28, true) if matches!(col, 1 | 2) => {
                self.by_vertex(w)?;
                let number = barycentrics(mode).ok_or_else(|| Refused::None(format!("barycentrics of the mode {mode}")))?;
                if matches!(mode, 6 | 7) {
                    w.capability(cap::SAMPLE_RATE);
                }
                let two = w.vector(f, 2);
                let var = self.built(w, class::INPUT, number, two, false);
                let p = Self::part(w, class::INPUT, var, f, u32::from(col) - 1);
                w.write(op::LOAD, f, to, &[p]);
            }
            _ => return Err(Refused::None(format!("an input of kind {kind}, column {col}"))),
        }
        Ok(())
    }

    /// The word of the sample mask.
    fn mask(&mut self, w: &mut Writer, storage: u32) -> Id {
        let (u, one) = (w.int(32), w.number(1));
        let ty = w.global(op::TYPE_ARRAY, 0, &[u, one]);
        let var = self.built(w, storage, built::SAMPLE_MASK, ty, storage == class::INPUT);
        Self::part(w, storage, var, u, 0)
    }

    fn output(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let (id, col) = element_of(w, call)?;
        let Some(e) = self.outputs.get(id) else { return Err(Refused::None("an output that is not declared".into())) };
        let (kind, comp) = (e.kind, e.comp);
        if w.module().is_undef(call.args[3]) {
            return Ok(());
        }
        let f = w.float(32);
        let (mut x, whole) = (w.value(call.args[3])?, w.module().type_of(call.args[3]));
        let whole = w.ty(whole)? != f;
        let p = match (kind, self.pixel) {
            (0, false) => {
                let at = input_at(e, col).ok_or_else(|| Refused::None("an output without a row".into()))?;
                // (No pixel program reads it.)
                let Some(place) = self.drawn.link.output(Output::Vertex(at)) else { return Ok(()) };
                if whole {
                    if place.half.is_some() {
                        return Err(Refused::None("a 16-bit whole number for the console's code".into()));
                    }
                    x = w.make(op::BITCAST, f, &[x]);
                }
                return self.hand_on(w, place, x);
            }
            (3, false) => {
                let four = w.vector(f, 4);
                let var = self.built(w, class::OUTPUT, built::POSITION, four, false);
                Self::part(w, class::OUTPUT, var, f, u32::from(col))
            }
            (6 | 7, false) => self.distance(w, id, u32::from(col)),
            (14, true) => self.mask(w, class::OUTPUT),
            (16, true) => match self.target(w, id, col)? {
                Some((p, ty)) => {
                    if comp == 4 {
                        x = w.make(op::BITCAST, ty, &[x]);
                    }
                    p
                }
                None => return Ok(()),
            },
            (17..=19, true) => {
                if !self.built.contains_key(&(class::OUTPUT, built::FRAG_DEPTH)) {
                    w.mode(&[mode::DEPTH_REPLACING]);
                    match kind {
                        18 => w.mode(&[mode::DEPTH_LESS]),
                        19 => w.mode(&[mode::DEPTH_GREATER]),
                        _ => {}
                    }
                }
                self.built(w, class::OUTPUT, built::FRAG_DEPTH, f, false)
            }
            (20, true) => {
                let u = w.int(32);
                if !self.built.contains_key(&(class::OUTPUT, built::STENCIL)) {
                    w.capability(cap::STENCIL_EXPORT);
                    w.extension("SPV_EXT_shader_stencil_export");
                    w.mode(&[mode::STENCIL_REPLACING]);
                }
                self.built(w, class::OUTPUT, built::STENCIL, u, false)
            }
            _ => return Err(Refused::None(format!("an output of kind {kind}"))),
        };
        w.effect(op::STORE, &[p, x]);
        Ok(())
    }

    /// Column `col` of the colour that element `id` is, and its type; none for a colour past the two sources of a blend.
    fn target(&mut self, w: &mut Writer, id: usize, col: u8) -> Result<Option<(Id, Id)>, Refused> {
        let e = &self.outputs[id];
        let n = e.row.filter(|&n| n < 8).ok_or_else(|| Refused::None("a colour without a target".into()))?;
        if col >= e.cols || self.drawn.two_sources && n > 1 {
            return Ok(None);
        }
        let of = match e.comp {
            9 => w.float(32),
            4 => w.global(op::TYPE_INT, 0, &[32, 1]),
            _ => w.int(32),
        };
        let cols = u32::from(e.cols);
        let (location, index) = if self.drawn.two_sources { (0, n) } else { (n, 0) };
        self.written |= 1 << location;
        let var = *self.targets.entry(n).or_insert_with(|| {
            let ty = if cols == 1 { of } else { w.vector(of, cols) };
            let var = w.new_variable(ty, class::OUTPUT, None);
            w.decorate(&[var, is::LOCATION, location]);
            if self.drawn.two_sources {
                w.decorate(&[var, is::INDEX, index]);
            }
            var
        });
        Ok(Some((if cols == 1 { var } else { Self::part(w, class::OUTPUT, var, of, u32::from(col)) }, of)))
    }
}

/// `row * 4 + column` of column `col` of `e`.
fn input_at(e: &SigElement, col: u8) -> Option<u8> {
    u8::try_from(e.row? * 4 + u32::from(e.col + col)).ok()
}

/// The element and column a `loadInput`, `storeOutput` or `attributeAtVertex` names.
fn element_of(w: &Writer, call: &Call) -> Result<(usize, u8), Refused> {
    let set = |k: usize| call.args.get(k).and_then(|&a| w.module().int_value(a));
    match (set(0), set(1), set(2)) {
        (Some(id), Some(0), Some(col)) => Ok((id as usize, col as u8)),
        _ => Err(Refused::None("an input or output by a computed number".into())),
    }
}

impl Outside for Stages {
    fn call(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        match call.number {
            4 => self.input(w, call),
            5 => self.output(w, call),
            137 => {
                let (id, col) = element_of(w, call)?;
                let k = w.module().int_value(call.args[3]).ok_or_else(|| Refused::None("a vertex by a computed number".into()))?;
                self.attribute(w, call, id, col, Some(k as u32 & 3))
            }
            vulkan::DRAW => {
                let number = match w.module().int_value(call.args[0]).unwrap_or(-1) as u32 {
                    VERTEX => built::VERTEX_INDEX,
                    INSTANCE => built::INSTANCE_INDEX,
                    _ => {
                        w.capability(cap::DRAW_PARAMETERS);
                        built::BASE_INSTANCE
                    }
                };
                let (u, x) = (w.int(32), self.whole(w, number));
                w.write(op::COPY, u, call.result, &[x]);
                Ok(())
            }
            _ => self.views.call(w, call),
        }
    }
}

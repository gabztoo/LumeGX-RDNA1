//! The vertex program that draws the records of a mesh program ([`super::stream`]), as SPIR-V.
//!
//! The draw has one instance a group and three vertices a primitive. A vertex reads the dword of its primitive's corners, the
//! same in all three, and with it what of the primitive's own values comes in the same load. Of a culled one (corners 0) nothing
//! else is read, and its triangle lies outside of every view. Else it takes the
//! vertex its corner names, in loads of up to four dwords, and hands on what the rasterizer takes and what the pixel program
//! reads by the [`Link`]. Push words 0 and 1 are the address the records begin at; `gl_InstanceIndex` counts from there.
//!
//! [`Edge`] is what both programs of this folder that stand between the stages take and give (`rect.rs` is the other).

use std::collections::BTreeMap;

use super::{Half, MeshRecordLayout};
use crate::emit::bitcode::spirv::{Call, Id, Options, Outside, Refused, Stage, Views, Writer};
use crate::emit::bitcode::{Attr, Bin, Cast, Module, Term, Ty, V, pred};
use crate::emit::container::SigElement;
use crate::emit::vulkan::{self, From, Link, Place, Refusal, Target};

/// Something a stage gives the next, or the rasterizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Position,
    /// So many distances.
    Clip(u32),
    Cull(u32),
    Layer,
    Viewport,
    /// The primitive's.
    Number,
    /// A 32-bit float.
    At(Place),
    /// The four of a location.
    Four(u8),
}

impl Slot {
    pub fn parts(self) -> u32 {
        match self {
            Slot::Position | Slot::Four(_) => 4,
            Slot::Clip(n) | Slot::Cull(n) => n,
            _ => 1,
        }
    }

    pub fn whole(self) -> bool {
        matches!(self, Slot::Layer | Slot::Viewport | Slot::Number)
    }
}

/// What the rasterizer takes of `all`, by slot: the components (`row * 4 + column`) in their order.
pub(super) fn rasterized(all: &[SigElement]) -> Vec<(Slot, Vec<u32>)> {
    let of = |kind: u8| {
        let mut them: Vec<&SigElement> = all.iter().filter(|e| e.kind == kind && e.row.is_some()).collect();
        them.sort_by_key(|e| e.index);
        them.iter().flat_map(|e| (0..e.cols).map(|k| MeshRecordLayout::component(e.row.unwrap_or(0), e.col + k))).collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for kind in [3, 6, 7, 4, 5] {
        let parts = of(kind);
        let n = parts.len() as u32;
        let slot = match kind {
            _ if n == 0 => continue,
            3 => Slot::Position,
            6 => Slot::Clip(n),
            7 => Slot::Cull(n),
            4 => Slot::Layer,
            _ => Slot::Viewport,
        };
        out.push((slot, parts));
    }
    out
}

// The calls [`Edge`] writes; their numbers are none of DXIL's.
/// A built-in number.
const BUILT_IN: u32 = 1101;
/// Of slot, part, vertex: a value the stage before gave.
const TAKE: u32 = 1102;
/// To slot, from part on: the values.
const GIVE: u32 = 1103;
/// A vertex is done; 1 behind it: the strip is, too.
const EMIT: u32 = 1104;
/// Two 32-bit floats as the halves of one.
const HALVES: u32 = 1105;

const VERTEX_INDEX: u32 = 42;
const INSTANCE_INDEX: u32 = 43;

/// A program between the stages being made.
pub(super) struct Made {
    pub m: Module,
    pub i32t: Ty,
    pub f32t: Ty,
    void: Ty,
}

impl Made {
    pub fn new() -> Self {
        let mut m = Module::default();
        let (void, i32t, f32t) = (m.void(), m.int(32), m.float());
        let main = m.func_ty(void, vec![]);
        m.ptr(main);
        m.function("main", main, None, true);
        Made { m, i32t, f32t, void }
    }

    fn ask(&mut self, b: usize, name: &str, ret: Ty, number: u32, args: &[V]) -> V {
        let f = self.m.existing_dx_op(name, ret, self.i32t, args).unwrap_or_else(|| {
            let params = std::iter::once(self.i32t).chain(args.iter().map(|&a| self.m.type_of(a))).collect();
            let ty = self.m.func_ty(ret, params);
            self.m.ptr(ty);
            let attr = if ret == self.void { Attr::NoUnwind } else { Attr::ReadOnly };
            self.m.function(&format!("dx.op.{name}"), ty, Some(attr), false)
        });
        let all = std::iter::once(self.m.i32(number)).chain(args.iter().copied()).collect();
        self.m.call(b, f, all)
    }

    pub fn built_in(&mut self, b: usize, which: u32) -> V {
        let which = self.m.i32(which);
        self.ask(b, "edgeBuiltIn", self.i32t, BUILT_IN, &[which])
    }

    pub fn take(&mut self, b: usize, slot: usize, whole: bool, part: u32, vertex: u32) -> V {
        let args = [self.m.i32(slot as u32), self.m.i32(part), self.m.i32(vertex)];
        let (name, ty) = if whole { ("edgeTake.i32", self.i32t) } else { ("edgeTake.f32", self.f32t) };
        self.ask(b, name, ty, TAKE, &args)
    }

    pub fn give(&mut self, b: usize, slot: usize, part: u32, values: &[V]) {
        let name = format!("edgeGive{}.{}", values.len(), if self.m.type_of(values[0]) == self.i32t { "i32" } else { "f32" });
        let mut args = vec![self.m.i32(slot as u32), self.m.i32(part)];
        args.extend_from_slice(values);
        self.ask(b, &name, self.void, GIVE, &args);
    }

    pub fn emit(&mut self, b: usize, last: bool) {
        let last = self.m.i32(u32::from(last));
        self.ask(b, "edgeEmit", self.void, EMIT, &[last]);
    }
}

/// Writes what [`Made`] asks for, memory by [`Views`].
pub(super) struct Edge {
    views: Option<Views>,
    slots: Vec<Slot>,
    /// What the stage before gives comes for three vertices.
    given: Vec<Id>,
    taken: Vec<Id>,
    built: BTreeMap<u32, Id>,
}

mod op {
    pub const TYPE_ARRAY: u32 = 28;
    pub const TYPE_POINTER: u32 = 32;
    pub const LOAD: u32 = 61;
    pub const STORE: u32 = 62;
    pub const ACCESS_CHAIN: u32 = 65;
    pub const COMPOSITE_CONSTRUCT: u32 = 80;
    pub const BITCAST: u32 = 124;
    pub const EMIT_VERTEX: u32 = 218;
    pub const END_PRIMITIVE: u32 = 219;
}

const INPUT: u32 = 1;
const OUTPUT: u32 = 3;

impl Edge {
    pub fn new(views: Option<Views>, slots: Vec<Slot>) -> Self {
        let none = vec![0; slots.len()];
        Edge { views, slots, given: none.clone(), taken: none, built: BTreeMap::new() }
    }

    /// The variable of slot `k` and the type of its parts.
    fn variable(&mut self, w: &mut Writer, k: usize, class: u32) -> (Id, Id) {
        let slot = self.slots[k];
        let of = if slot.whole() { w.int(32) } else { w.float(32) };
        let known = if class == INPUT { self.taken[k] } else { self.given[k] };
        if known != 0 {
            return (known, of);
        }
        let array = |w: &mut Writer, of: Id, n: u32| {
            let n = w.number(n);
            w.global(op::TYPE_ARRAY, 0, &[of, n])
        };
        let mut ty = match slot {
            Slot::Position | Slot::Four(_) => w.vector(of, 4),
            Slot::Clip(n) | Slot::Cull(n) => array(w, of, n),
            _ => of,
        };
        if class == INPUT {
            ty = array(w, ty, 3);
        }
        let var = w.new_variable(ty, class, None);
        // (Built in: 11. Its number, and what a card has to have for it.)
        let (built, needs) = match slot {
            Slot::Position => (0, None),
            Slot::Clip(_) => (3, Some(32)),
            Slot::Cull(_) => (4, Some(33)),
            Slot::Layer => (9, Some(69)),
            Slot::Viewport => (10, Some(70)),
            Slot::Number => (7, None),
            Slot::At(place) => {
                w.decorate(&[var, 30, place.location.into()]);
                if place.component != 0 {
                    w.decorate(&[var, 31, place.component.into()]);
                }
                (u32::MAX, None)
            }
            Slot::Four(location) => {
                w.decorate(&[var, 30, location.into()]);
                (u32::MAX, None)
            }
        };
        if built != u32::MAX {
            w.decorate(&[var, 11, built]);
        }
        needs.into_iter().for_each(|c| w.capability(c));
        if class == INPUT { self.taken[k] = var } else { self.given[k] = var }
        (var, of)
    }

    fn part(&self, w: &mut Writer, slot: Slot, part: u32) -> Option<Id> {
        matches!(slot, Slot::Position | Slot::Clip(_) | Slot::Cull(_) | Slot::Four(_)).then(|| w.number(part))
    }
}

impl Outside for Edge {
    fn call(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let number = |w: &Writer, k: usize| w.module().int_value(call.args[k]).expect("a number of ours") as u32;
        match call.number {
            BUILT_IN => {
                let (which, u) = (number(w, 0), w.int(32));
                let var = *self.built.entry(which).or_insert_with(|| {
                    let var = w.new_variable(u, INPUT, None);
                    w.decorate(&[var, 11, which]);
                    var
                });
                w.write(op::LOAD, u, call.result, &[var]);
            }
            TAKE => {
                let (k, part, vertex) = (number(w, 0) as usize, number(w, 1), number(w, 2));
                let (var, of) = self.variable(w, k, INPUT);
                let ptr = w.global(op::TYPE_POINTER, 0, &[INPUT, of]);
                let mut at = vec![var, w.number(vertex)];
                at.extend(self.part(w, self.slots[k], part));
                let p = w.make(op::ACCESS_CHAIN, ptr, &at);
                w.write(op::LOAD, of, call.result, &[p]);
            }
            GIVE => {
                let (k, part) = (number(w, 0) as usize, number(w, 1));
                let values = call.args[2..].iter().map(|&v| w.value(v)).collect::<Result<Vec<_>, _>>()?;
                let (var, of) = self.variable(w, k, OUTPUT);
                let (to, value) = match (self.slots[k], &values[..]) {
                    (Slot::Position, all) => {
                        let four = w.vector(of, 4);
                        (var, w.make(op::COMPOSITE_CONSTRUCT, four, all))
                    }
                    (slot, &[one]) => match self.part(w, slot, part) {
                        Some(part) => {
                            let ptr = w.global(op::TYPE_POINTER, 0, &[OUTPUT, of]);
                            (w.make(op::ACCESS_CHAIN, ptr, &[var, part]), one)
                        }
                        None => (var, one),
                    },
                    (slot, _) => return Err(Refused::None(format!("{} values for {slot:?}", values.len()))),
                };
                w.effect(op::STORE, &[to, value]);
            }
            HALVES => {
                let (low, high) = (w.value(call.args[0])?, w.value(call.args[1])?);
                let (f, word) = (w.float(32), w.halves(low, high));
                w.write(op::BITCAST, f, call.result, &[word]);
            }
            EMIT => {
                w.effect(op::EMIT_VERTEX, &[]);
                if number(w, 0) != 0 {
                    w.effect(op::END_PRIMITIVE, &[]);
                }
            }
            _ => match &mut self.views {
                Some(views) => views.call(w, call)?,
                None => return Err(Refused::Outside { name: call.name.to_owned(), number: call.number }),
            },
        }
        Ok(())
    }
}

/// The loads that bring the dwords `wanted` (in order): where each begins, and how many it brings, at most four.
fn loads(wanted: impl IntoIterator<Item = u32>) -> Vec<(u32, u32)> {
    let mut all: Vec<(u32, u32)> = Vec::new();
    for d in wanted {
        match all.last_mut() {
            Some((first, n)) if d < *first + 4 => *n = d - *first + 1,
            _ => all.push((d, 1)),
        }
    }
    all
}

/// The memory of a vertex or a primitive, and the dwords read of it.
struct Item {
    handle: V,
    dwords: BTreeMap<u32, V>,
}

impl Item {
    fn at(s: &mut Made, b: usize, address: V) -> Self {
        let args = [address, s.m.bool(true), s.m.i32(vulkan::FIXED)];
        Item { handle: s.ask(b, "vkAddress", s.i32t, vulkan::ADDRESS, &args), dwords: BTreeMap::new() }
    }

    fn load(&mut self, s: &mut Made, b: usize, (first, n): (u32, u32)) {
        let fields = [vec![s.f32t; 4], vec![s.i32t]].concat();
        let ret = s.m.named_struct("dx.types.ResRet.f32", fields);
        let args = [self.handle, s.m.i32(4 * first), s.m.undef(s.i32t), s.m.i8((1 << n) - 1), s.m.i32(4)];
        let all = s.ask(b, "rawBufferLoad.f32", ret, 139, &args);
        for k in 0..n {
            self.dwords.insert(first + k, s.m.extract(b, all, k));
        }
    }

    /// Dword `dword`, or the 32-bit float of one of its halves.
    fn value(&self, s: &mut Made, b: usize, (dword, half): (u32, Half)) -> V {
        let x = self.dwords[&dword];
        let Some(high) = half else { return x };
        let mut bits = s.m.cast(b, Cast::Bitcast, x, s.i32t);
        if high {
            let by = s.m.i32(16);
            bits = s.m.bin(b, Bin::LShr, bits, by);
        }
        s.ask(b, "legacyF16ToF32", s.f32t, 131, &[bits])
    }
}

impl Link {
    /// Of a mesh program's values for a vertex, those the pixel program reads: what its records keep
    /// (`emit::with_records_keep`), for the translation and the layout alike.
    pub fn kept(&self) -> u128 {
        self.fed().fold(0, |all, (from, _)| if let From::Vertex(c) = from { all | 1 << c } else { all })
    }
}

impl MeshRecordLayout {
    /// The vertex program that draws these records for the pixel program of `link`.
    pub fn stream_program(&self, link: &Link, target: &Target) -> Result<Vec<u32>, Refusal> {
        let mut s = Made::new();
        let slots = self.drawn(&mut s, link)?;
        let mut edge = Edge::new(Some(Views::new(&s.m, *target)), slots);
        s.m.spirv(&Options::new(Stage::Vertex), &mut edge).map_err(|e| Refusal::Vulkan(e.to_string()))
    }

    /// The program, and the slots it gives to.
    fn drawn(&self, s: &mut Made, link: &Link) -> Result<Vec<Slot>, Refusal> {
        // Each slot, and of what its parts are made: which half of the part it is, if it is no whole one, and where it lies: of a
        // primitive or not, the dword, which half.
        type Source = (Half, (bool, (u32, Half)));
        let mut all: Vec<(Slot, Vec<Vec<Source>>)> = Vec::new();
        let missing = || Refusal::Vulkan("the records leave out a value that is read".into());
        let lies = |primitive: bool, component: u32| {
            let (plane, half) = self.place_of(primitive, component).ok_or_else(missing)?;
            // (A primitive's corners come before its values.)
            Ok::<_, Refusal>((primitive, (plane + u32::from(primitive), half)))
        };
        for (primitive, elements) in [(false, &self.outputs), (true, &self.prims)] {
            for (slot, parts) in rasterized(elements) {
                all.push((slot, parts.into_iter().map(|c| lies(primitive, c).map(|l| vec![(None, l)])).collect::<Result<_, _>>()?));
            }
        }
        if !matches!(&all[..], [(Slot::Position, parts), ..] if parts.len() == 4) {
            return Err(Refusal::Vulkan("a mesh program without a position".into()));
        }
        let first = all.len();
        if link.is_joined() {
            all.extend((0..link.locations() as u8).map(|l| (Slot::Four(l), vec![Vec::new(); 4])));
        }
        for (from, place) in link.fed() {
            let source = match from {
                From::Vertex(c) => lies(false, c.into())?,
                From::Primitive(c) => lies(true, c.into())?,
            };
            if link.is_joined() {
                all[first + usize::from(place.location)].1[usize::from(place.component)].push((place.half, source));
            } else {
                all.push((Slot::At(place), vec![vec![(None, source)]]));
            }
        }
        let wanted = |of: bool| {
            let mut them: Vec<u32> = all.iter().flat_map(|a| &a.1).flatten().filter(|s| s.1.0 == of).map(|s| s.1.1.0).collect();
            them.sort_unstable();
            them.dedup();
            them
        };

        let (entry, live, culled, end) = (s.m.new_block(), s.m.new_block(), s.m.new_block(), s.m.new_block());
        let (i32t, i64t, b) = (s.i32t, s.m.int(64), entry);
        let (vertex, group) = (s.built_in(b, VERTEX_INDEX), s.built_in(b, INSTANCE_INDEX));
        let three = s.m.i32(3);
        let primitive = s.m.bin(b, Bin::UDiv, vertex, three);
        let before = s.m.bin(b, Bin::Mul, primitive, three);
        let corner = s.m.bin(b, Bin::Sub, vertex, before);
        let mut words = [0, 1].map(|k| {
            let k = s.m.i32(k);
            let word = s.ask(b, "vkPushed", i32t, vulkan::PUSHED, &[k]);
            s.m.cast(b, Cast::ZExt, word, i64t)
        });
        let by = s.m.int_const(i64t, 32);
        words[1] = s.m.bin(b, Bin::Shl, words[1], by);
        let half = s.m.bin(b, Bin::Or, words[0], words[1]);
        // (A half of the stream has no more than 256 MiB.)
        let bytes = s.m.i32(self.stream_bytes());
        let record = s.m.bin(b, Bin::Mul, group, bytes);
        let item = |s: &mut Made, b: usize, primitive: bool, index: V| {
            let (first, each) = self.stream_item(primitive);
            let (first, each) = (s.m.i32(4 * first), s.m.i32(4 * each));
            let at = s.m.bin(b, Bin::Mul, index, each);
            let at = s.m.bin(b, Bin::Add, at, record);
            let at = s.m.bin(b, Bin::Add, at, first);
            let at = s.m.cast(b, Cast::ZExt, at, i64t);
            let at = s.m.bin(b, Bin::Add, half, at);
            Item::at(s, b, at)
        };
        // The corners, and what of the primitive comes with them.
        let mut of_primitive = item(s, b, true, primitive);
        let mut runs = loads(std::iter::once(0).chain(wanted(true))).into_iter();
        of_primitive.load(s, b, runs.next().expect("the corners"));
        let corners = s.m.cast(b, Cast::Bitcast, of_primitive.dwords[&0], i32t);
        let zero = s.m.i32(0);
        let some = s.m.cmp(b, pred::NE, corners, zero);
        s.m.terminate(b, Term::CondBr(some, live, culled));

        let b = live;
        let (bits, mask) = (s.m.i32(Self::index_bits()), s.m.i32((1 << Self::index_bits()) - 1));
        let by = s.m.bin(b, Bin::Mul, corner, bits);
        let index = s.m.bin(b, Bin::LShr, corners, by);
        let index = s.m.bin(b, Bin::And, index, mask);
        let mut of_vertex = item(s, b, false, index);
        runs.for_each(|run| of_primitive.load(s, b, run));
        loads(wanted(false)).into_iter().for_each(|run| of_vertex.load(s, b, run));
        for (k, (slot, parts)) in all.iter().enumerate() {
            let item = |primitive: bool| if primitive { &of_primitive } else { &of_vertex };
            let mut values: Vec<V> = parts
                .iter()
                .map(|sources| match sources[..] {
                    [(None, (of, at))] => item(of).value(s, b, at),
                    // (The word is there as it is asked for.)
                    [(half, (of, (dword, lies))), ref more @ ..] if half == lies && more.iter().all(|m| m.0 == m.1.1.1 && (m.1.0, m.1.1.0) == (of, dword)) => item(of).dwords[&dword],
                    _ => {
                        let mut halves = [s.m.f32(0); 2];
                        for &(half, (of, at)) in sources {
                            halves[usize::from(half == Some(true))] = item(of).value(s, b, at);
                        }
                        if sources.is_empty() { halves[0] } else { s.ask(b, "edgeHalves", s.f32t, HALVES, &halves) }
                    }
                })
                .collect();
            if slot.whole() {
                values.iter_mut().for_each(|v| *v = s.m.cast(b, Cast::Bitcast, *v, i32t));
            }
            if *slot == Slot::Position {
                s.give(b, k, 0, &values);
            } else {
                values.iter().zip(0..).for_each(|(&v, part)| s.give(b, k, part, &[v]));
            }
        }
        s.m.terminate(live, Term::Br(end));

        // One point past the edge of every view for all three. What else would be read of it has no value.
        for (k, (slot, _)) in all.iter().enumerate() {
            match slot {
                Slot::Position => {
                    let (out, w) = (s.m.f32(2f32.to_bits()), s.m.f32(1f32.to_bits()));
                    s.give(culled, k, 0, &[out, out, out, w]);
                }
                slot if slot.whole() => s.give(culled, k, 0, &[zero]),
                _ => {}
            }
        }
        s.m.terminate(culled, Term::Br(end));
        s.m.terminate(end, Term::Ret);
        Ok(all.into_iter().map(|a| a.0).collect())
    }
}


#[cfg(test)]
#[path = "records_tests.rs"]
mod tests;

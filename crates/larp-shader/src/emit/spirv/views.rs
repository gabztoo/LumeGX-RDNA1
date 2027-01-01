//! Memory and descriptors in SPIR-V ([`Outside`]): what the calls of `lower::vulkan` and those on images and samplers become.
//!
//! * The title's memory: pointers of storage class PhysicalStorageBuffer, made of the address where each access is.
//! * Images, samplers and buffers with a format: arrays without an end in sets 0 to 2, binding 0, one variable for each kind of
//!   view. Set 1 is set 0 again, 16 bytes on, for a buffer in the second half of a slot.

use std::collections::HashSet;

use super::write::{class, op};
use super::*;
use crate::emit::vulkan::{ADDRESS, COHERENT, FIXED, LOAD_NARROW, PUSHED, REASONS, REFUSED, SINK, STORE_NARROW, Target, ZEROS};

mod sop {
    pub const TYPE_IMAGE: u32 = 25;
    pub const TYPE_SAMPLER: u32 = 26;
    pub const TYPE_SAMPLED_IMAGE: u32 = 27;
    pub const TYPE_RUNTIME_ARRAY: u32 = 29;
    pub const IMAGE_TEXEL_POINTER: u32 = 60;
    pub const SAMPLED_IMAGE: u32 = 86;
    pub const SAMPLE: u32 = 87;
    pub const SAMPLE_LOD: u32 = 88;
    pub const SAMPLE_DREF: u32 = 89;
    pub const SAMPLE_DREF_LOD: u32 = 90;
    pub const FETCH: u32 = 95;
    pub const GATHER: u32 = 96;
    pub const READ: u32 = 98;
    pub const WRITE: u32 = 99;
    pub const QUERY_SIZE_LOD: u32 = 103;
    pub const QUERY_SIZE: u32 = 104;
    pub const QUERY_LOD: u32 = 105;
    pub const QUERY_LEVELS: u32 = 106;
    pub const U_TO_POINTER: u32 = 120;
}

mod cap {
    pub const IMAGE_GATHER_EXTENDED: u32 = 25;
    pub const CUBE_ARRAY_STORED: u32 = 34;
    pub const MIN_LOD: u32 = 42;
    pub const SAMPLED_1D: u32 = 43;
    pub const STORED_1D: u32 = 44;
    pub const CUBE_ARRAY: u32 = 45;
    pub const SAMPLED_BUFFER: u32 = 46;
    pub const STORED_BUFFER: u32 = 47;
    pub const IMAGE_QUERY: u32 = 50;
    pub const READ_ANY_FORMAT: u32 = 55;
    pub const WRITE_ANY_FORMAT: u32 = 56;
    pub const STORAGE_16: u32 = 4433;
    pub const STORAGE_8: u32 = 4448;
    pub const INT64_IMAGE: u32 = 5016;
    pub const NON_UNIFORM: u32 = 5301;
    pub const ENDLESS_ARRAY: u32 = 5302;
    pub const NON_UNIFORM_SAMPLED: u32 = 5307;
    pub const NON_UNIFORM_STORED: u32 = 5309;
    pub const NON_UNIFORM_SAMPLED_BUFFER: u32 = 5311;
    pub const NON_UNIFORM_STORED_BUFFER: u32 = 5312;
}

/// Decorations.
mod is {
    pub const SPEC_ID: u32 = 1;
    pub const COHERENT: u32 = 23;
    pub const NON_WRITABLE: u32 = 24;
    pub const BINDING: u32 = 33;
    pub const SET: u32 = 34;
    pub const NON_UNIFORM: u32 = 5300;
}

const DEVICE: u32 = 1;

#[derive(Debug, Clone, Copy)]
enum Handle {
    /// The address to read from, and to write to (0: nothing writes through it).
    Memory { read: Id, write: Id, flags: u32 },
    /// Slot `index` of the views or of the samplers.
    Slot { index: Id, sampler: bool, apart: bool },
    View { index: Id, apart: bool, props: u32, of: u32 },
    Sampler { index: Id, apart: bool },
}

pub(crate) struct Views {
    target: Target,
    /// The handles something is written through.
    written: HashSet<V>,
    handles: FxHashMap<Id, Handle>,
    /// Structures of one member to point at, by its type and [`COHERENT`] or [`FIXED`].
    blocks: FxHashMap<(Id, u32), Id>,
    /// Arrays of views or samplers, by set, type, and whether what is written is seen by others.
    arrays: FxHashMap<(u32, Id, bool), Id>,
    push: Id,
    samplers: FxHashMap<u32, Id>,
}

/// An image type: SPIR-V's number of its dimensions, whether it is an array, and how many coordinates name a texel, a place to sample
/// (without the layer), and its size.
struct Kind {
    dim: u32,
    layers: bool,
    texel: usize,
    place: usize,
    size: usize,
}

const BUFFER: u32 = 5;

fn kind_of(kind: u32) -> Option<Kind> {
    let of = |dim, layers, texel, place, size| Some(Kind { dim, layers, texel, place, size });
    match kind {
        1 => of(0, false, 1, 1, 1),
        2 => of(1, false, 2, 2, 2),
        4 => of(2, false, 3, 3, 3),
        5 => of(3, false, 3, 3, 2),
        6 => of(0, true, 2, 1, 2),
        7 => of(1, true, 3, 2, 3),
        9 => of(3, true, 3, 3, 3),
        10 => of(BUFFER, false, 1, 1, 1),
        _ => None,
    }
}

/// In a view's kind: a buffer in the second half of its slot.
pub(crate) const SECOND_HALF: u32 = 0x1_0000;

impl Views {
    pub fn new(m: &Module, target: Target) -> Self {
        let mut written = HashSet::default();
        for inst in &m.insts {
            if let Op::Call(_, args) = &inst.op
                && let [number, handle, ..] = args[..]
                && matches!(m.int_value(number), Some(78 | 79 | 140 | 1005))
            {
                written.insert(handle);
            }
        }
        Views {
            target,
            written,
            handles: FxHashMap::default(),
            blocks: FxHashMap::default(),
            arrays: FxHashMap::default(),
            push: 0,
            samplers: FxHashMap::default(),
        }
    }

    fn handle(&self, w: &mut Writer, v: V) -> Result<Handle, Refused> {
        let id = w.value(v)?;
        self.handles.get(&id).copied().ok_or_else(|| Refused::None("a handle not made here".into()))
    }

    // ---- memory ----

    /// A pointer to a `ty` at byte `byte` past the address `from`.
    fn pointer(&mut self, w: &mut Writer, from: Id, byte: V, ty: Id, flags: u32) -> Result<Id, Refused> {
        w.physical();
        let u64t = w.int(64);
        let at = match w.module().int_value(byte) {
            Some(0) => from,
            Some(k) => {
                let k = w.global(op::CONSTANT, u64t, &[k as u32, 0]);
                w.make(op::I_ADD, u64t, &[from, k])
            }
            None => {
                let byte = w.value(byte)?;
                let wide = w.make(op::U_CONVERT, u64t, &[byte]);
                w.make(op::I_ADD, u64t, &[from, wide])
            }
        };
        let block = match self.blocks.get(&(ty, flags)) {
            Some(&b) => b,
            None => {
                let mut said = Vec::new();
                if flags & COHERENT != 0 {
                    said.push(is::COHERENT);
                }
                if flags & FIXED != 0 {
                    said.push(is::NON_WRITABLE);
                }
                let b = w.block(ty, &said);
                self.blocks.insert((ty, flags), b);
                b
            }
        };
        let to_block = w.global(op::TYPE_POINTER, 0, &[class::PHYSICAL, block]);
        let to_member = w.global(op::TYPE_POINTER, 0, &[class::PHYSICAL, ty]);
        let p = w.make(sop::U_TO_POINTER, to_block, &[at]);
        let zero = w.number(0);
        Ok(w.make(op::ACCESS_CHAIN, to_member, &[p, zero]))
    }

    fn address(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let m = w.module();
        let [at, good, flags] = *call.args else { return Err(Refused::None("an address".into())) };
        let known = m.int_value(good);
        let flags = m.int_value(flags).unwrap_or(0) as u32;
        let (at, good) = (w.value(at)?, w.value(good)?);
        let u64t = w.int(64);
        let or = |w: &mut Writer, to: u64| match known {
            Some(n) if n != 0 => at,
            _ => {
                let to = w.global(op::CONSTANT, u64t, &[to as u32, (to >> 32) as u32]);
                w.make(op::SELECT, u64t, &[good, at, to])
            }
        };
        let read = or(w, ZEROS);
        let write = if self.written.contains(&call.at) { or(w, SINK) } else { 0 };
        self.handles.insert(call.result, Handle::Memory { read, write, flags });
        Ok(())
    }

    /// `n` dwords of a raw load, as floats.
    fn load(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let Handle::Memory { read, flags, .. } = self.handle(w, call.args[0])? else {
            return Err(Refused::None("a raw load through a view".into()));
        };
        let mask = w.module().int_value(call.args[3]).unwrap_or(0) as u8;
        let (n, f) = (8 - mask.leading_zeros(), w.float(32));
        let ty = if n == 1 { f } else { w.vector(f, n) };
        let p = self.pointer(w, read, call.args[1], ty, flags)?;
        if n == 1 {
            let x = w.make(op::LOAD, ty, &[p, 2, 4]);
            self.whole(w, call.result, f, &[x]);
        } else {
            w.write(op::LOAD, ty, call.result, &[p, 2, 4]);
        }
        Ok(())
    }

    /// The four values `result` stands for, of which only `xs` are read.
    fn whole(&mut self, w: &mut Writer, result: Id, of: Id, xs: &[Id]) {
        let four = w.vector(of, 4);
        let all: Vec<Id> = (0..4).map(|k| *xs.get(k).unwrap_or(&xs[0])).collect();
        w.write(op::COMPOSITE_CONSTRUCT, four, result, &all);
    }

    fn store(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let Handle::Memory { write, flags, .. } = self.handle(w, call.args[0])? else {
            return Err(Refused::None("a raw store through a view".into()));
        };
        let mask = w.module().int_value(call.args[7]).unwrap_or(0) as u8;
        let (n, u) = (8 - mask.leading_zeros(), w.int(32));
        let ty = if n == 1 { u } else { w.vector(u, n) };
        let xs = call.args[3..3 + n as usize].iter().map(|&x| w.value(x)).collect::<Result<Vec<_>, _>>()?;
        let x = if n == 1 { xs[0] } else { w.make(op::COMPOSITE_CONSTRUCT, ty, &xs) };
        let p = self.pointer(w, write, call.args[1], ty, flags & COHERENT)?;
        w.effect(op::STORE, &[p, x, 2, 4]);
        Ok(())
    }

    fn narrow(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let store = call.number == STORE_NARROW;
        let Handle::Memory { read, write, flags } = self.handle(w, call.args[0])? else {
            return Err(Refused::None("a narrow access through a view".into()));
        };
        let bits = w.module().int_value(*call.args.last().expect("the width")).unwrap_or(0) as u32;
        w.capability(if bits == 8 { cap::STORAGE_8 } else { cap::STORAGE_16 });
        let ty = w.int(bits);
        let p = self.pointer(w, if store { write } else { read }, call.args[1], ty, flags)?;
        if store {
            let x = w.value(call.args[2])?;
            let x = w.make(op::U_CONVERT, ty, &[x]);
            w.effect(op::STORE, &[p, x, 2, bits / 8]);
        } else {
            let x = w.make(op::LOAD, ty, &[p, 2, bits / 8]);
            let u = w.int(32);
            w.write(op::U_CONVERT, u, call.result, &[x]);
        }
        Ok(())
    }

    fn atomic(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let swap = call.number == 79;
        let ty = w.ty(call.ty)?;
        // The handle, the operation, three coordinates, the value; or the handle, the coordinates, what is expected, the new value.
        let (at, code) = if swap { (&call.args[1..4], 0) } else { (&call.args[2..5], w.module().int_value(call.args[1]).unwrap_or(-1)) };
        let p = match self.handle(w, call.args[0])? {
            Handle::Memory { write, flags, .. } => self.pointer(w, write, at[0], ty, flags & COHERENT)?,
            view => {
                let (array, kind) = self.array(w, view)?;
                let to = self.coordinates(w, at, kind.texel)?;
                let ptr = w.global(op::TYPE_POINTER, 0, &[class::IMAGE, ty]);
                let zero = w.number(0);
                w.make(sop::IMAGE_TEXEL_POINTER, ptr, &[array, to, zero])
            }
        };
        let (device, none) = (w.number(DEVICE), w.number(0));
        if w.module().types[call.ty.0 as usize] == TypeDef::Int(64) {
            w.capability(super::write::cap::INT64_ATOMICS);
        }
        if swap {
            let (expected, new) = (w.value(call.args[4])?, w.value(call.args[5])?);
            w.write(op::ATOMIC_COMPARE_EXCHANGE, ty, call.result, &[p, device, none, none, new, expected]);
            return Ok(());
        }
        let op = match code {
            0 => op::ATOMIC_ADD,
            1 => op::ATOMIC_AND,
            2 => op::ATOMIC_OR,
            3 => op::ATOMIC_XOR,
            4 => op::ATOMIC_S_MIN,
            5 => op::ATOMIC_S_MAX,
            6 => op::ATOMIC_U_MIN,
            7 => op::ATOMIC_U_MAX,
            8 => op::ATOMIC_EXCHANGE,
            _ => return Err(Refused::None(format!("the atomic operation {code}"))),
        };
        let x = w.value(call.args[5])?;
        w.write(op, ty, call.result, &[p, device, none, x]);
        Ok(())
    }

    fn pushed(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let word = w.module().int_value(call.args[0]).unwrap_or(0) as u32;
        if word >= self.target.push_words {
            return Err(Refused::None(format!("push word {word}")));
        }
        let u = w.int(32);
        if self.push == 0 {
            let words = w.words(self.target.push_words);
            let block = w.block(words, &[]);
            self.push = w.new_variable(block, class::PUSH, None);
        }
        let ptr = w.global(op::TYPE_POINTER, 0, &[class::PUSH, u]);
        let (zero, word) = (w.number(0), w.number(word));
        let p = w.make(op::ACCESS_CHAIN, ptr, &[self.push, zero, word]);
        w.write(op::LOAD, u, call.result, &[p]);
        Ok(())
    }

    // ---- views and samplers ----

    /// The slot a `createHandleFromBinding` names: a sampler of the program's own. Every other binding is D3D12's.
    fn bound(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let m = w.module();
        let field = |k: usize| m.field(call.args[0], k).unwrap_or(u32::MAX);
        let (n, space, kind) = (field(0), field(2), field(3));
        if kind & 0xFF != 3 {
            let class = ["t", "u", "b"].get(kind as usize & 0xFF).unwrap_or(&"?");
            return Err(Refused::None(format!("the D3D12 binding {class}{n} of space {space}")));
        }
        let index = match self.samplers.get(&n) {
            Some(&id) => id,
            None => {
                let id = w.set_later(self.target.first_sampler + n);
                w.decorate(&[id, is::SPEC_ID, n]);
                self.samplers.insert(n, id);
                id
            }
        };
        self.handles.insert(call.result, Handle::Slot { index, sampler: true, apart: false });
        Ok(())
    }

    fn slot(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let m = w.module();
        let set = |k: usize| m.int_value(call.args[k]).is_some_and(|n| n != 0);
        let (sampler, apart) = (set(1), set(2) && m.int_value(call.args[0]).is_none());
        let index = w.value(call.args[0])?;
        self.handles.insert(call.result, Handle::Slot { index, sampler, apart });
        Ok(())
    }

    fn annotated(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let Handle::Slot { index, sampler, apart } = self.handle(w, call.args[0])? else {
            return Err(Refused::None("a handle said twice what it is".into()));
        };
        let field = |k: usize| w.module().field(call.args[1], k).unwrap_or(0);
        let handle = match sampler {
            true => Handle::Sampler { index, apart },
            false => Handle::View { index, apart, props: field(0), of: field(1) },
        };
        self.handles.insert(call.result, handle);
        Ok(())
    }

    /// A pointer to the element of an array of `ty` in `set`.
    fn element(&mut self, w: &mut Writer, set: u32, ty: Id, index: Id, apart: bool, seen: bool) -> Id {
        w.capability(cap::ENDLESS_ARRAY);
        let var = match self.arrays.get(&(set, ty, seen)) {
            Some(&v) => v,
            None => {
                let array = w.global(sop::TYPE_RUNTIME_ARRAY, 0, &[ty]);
                let v = w.new_variable(array, class::UNIFORM_CONSTANT, None);
                w.decorate(&[v, is::SET, set]);
                w.decorate(&[v, is::BINDING, 0]);
                if seen {
                    w.decorate(&[v, is::COHERENT]);
                }
                self.arrays.insert((set, ty, seen), v);
                v
            }
        };
        let ptr = w.global(op::TYPE_POINTER, 0, &[class::UNIFORM_CONSTANT, ty]);
        let index = if apart {
            w.capability(cap::NON_UNIFORM);
            let u = w.int(32);
            // (An id of its own: others may use the number as one of the wave's.)
            let own = w.make(op::COPY, u, &[index]);
            w.decorate(&[own, is::NON_UNIFORM]);
            own
        } else {
            index
        };
        let p = w.make(op::ACCESS_CHAIN, ptr, &[var, index]);
        if apart {
            w.decorate(&[p, is::NON_UNIFORM]);
        }
        p
    }

    fn image_type(&mut self, w: &mut Writer, props: u32, of: u32) -> Result<(Id, Kind), Refused> {
        let stored = props & 0x1000 != 0;
        let Some(kind) = kind_of(props & 0xFF) else {
            return Err(Refused::None(format!("a view of kind {:#x} by its slot", props & 0xFFFF)));
        };
        match (kind.dim, kind.layers, stored) {
            (0, _, false) => w.capability(cap::SAMPLED_1D),
            (0, _, true) => w.capability(cap::STORED_1D),
            (3, true, false) => w.capability(cap::CUBE_ARRAY),
            (3, true, true) => w.capability(cap::CUBE_ARRAY_STORED),
            (BUFFER, _, false) => w.capability(cap::SAMPLED_BUFFER),
            (BUFFER, _, true) => w.capability(cap::STORED_BUFFER),
            _ => {}
        }
        // (0x04 and 0x05 integers, 0x07 64-bit ones, 0x09 floats; one component: a word atomics are made on.)
        let (number, format) = match (of & 0xFF, of >> 8) {
            (7, _) => {
                w.capability(cap::INT64_IMAGE);
                w.extension("SPV_EXT_shader_image_int64");
                (w.int(64), 40)
            }
            (4 | 5, 1) if stored => (w.int(32), 33),
            (4 | 5, _) => (w.int(32), 0),
            _ => (w.float(32), 0),
        };
        let ty = w.global(sop::TYPE_IMAGE, 0, &[number, kind.dim, 2, u32::from(kind.layers), 0, 1 + u32::from(stored), format]);
        Ok((ty, kind))
    }

    /// A pointer to the image of a view.
    fn array(&mut self, w: &mut Writer, view: Handle) -> Result<(Id, Kind), Refused> {
        let Handle::View { index, apart, props, of } = view else { return Err(Refused::None("an image access to memory".into())) };
        let (ty, kind) = self.image_type(w, props, of)?;
        if apart {
            w.capability(match (kind.dim == BUFFER, props & 0x1000 != 0) {
                (false, false) => cap::NON_UNIFORM_SAMPLED,
                (false, true) => cap::NON_UNIFORM_STORED,
                (true, false) => cap::NON_UNIFORM_SAMPLED_BUFFER,
                (true, true) => cap::NON_UNIFORM_STORED_BUFFER,
            });
        }
        let set = u32::from(props & SECOND_HALF != 0);
        Ok((self.element(w, set, ty, index, apart, props & 0x4000 != 0), kind))
    }

    /// The image of a view, its type, its kind, whether it is one to write, and whether each lane has its own.
    fn image(&mut self, w: &mut Writer, v: V) -> Result<Image, Refused> {
        let view = self.handle(w, v)?;
        let Handle::View { apart, props, of, .. } = view else { return Err(Refused::None("an image access to memory".into())) };
        let (ty, _) = self.image_type(w, props, of)?;
        let (p, kind) = self.array(w, view)?;
        let id = w.make(op::LOAD, ty, &[p]);
        if apart {
            w.decorate(&[id, is::NON_UNIFORM]);
        }
        let whole = matches!(of & 0xFF, 4 | 5);
        Ok(Image { id, ty, kind, stored: props & 0x1000 != 0, apart, whole })
    }

    /// The first `n` of `args` as one operand.
    fn coordinates(&mut self, w: &mut Writer, args: &[V], n: usize) -> Result<Id, Refused> {
        let ty = w.ty(w.module().type_of(args[0]))?;
        let all = args[..n].iter().map(|&a| w.value(a)).collect::<Result<Vec<_>, _>>()?;
        if n == 1 {
            return Ok(all[0]);
        }
        let ty = w.vector(ty, n as u32);
        Ok(w.make(op::COMPOSITE_CONSTRUCT, ty, &all))
    }

    fn sampled(&mut self, w: &mut Writer, image: &Image, sampler: V) -> Result<Id, Refused> {
        let Handle::Sampler { index, apart } = self.handle(w, sampler)? else { return Err(Refused::None("a sample without a sampler".into())) };
        let ty = w.global(sop::TYPE_SAMPLER, 0, &[]);
        if apart {
            w.capability(cap::NON_UNIFORM_SAMPLED);
        }
        let p = self.element(w, 2, ty, index, apart, false);
        let s = w.make(op::LOAD, ty, &[p]);
        if apart {
            w.decorate(&[s, is::NON_UNIFORM]);
        }
        let both = w.global(sop::TYPE_SAMPLED_IMAGE, 0, &[image.ty]);
        let id = w.make(sop::SAMPLED_IMAGE, both, &[image.id, s]);
        if apart || image.apart {
            w.decorate(&[id, is::NON_UNIFORM]);
        }
        Ok(id)
    }

    fn sample(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let m = w.module();
        let a = call.args;
        let image = self.image(w, a[0])?;
        let both = self.sampled(w, &image, a[1])?;
        let place = image.kind.place;
        // (A level of detail is asked for without the layer.)
        let at = self.coordinates(w, &a[2..], place + usize::from(image.kind.layers && call.number != 81))?;
        let f = w.float(32);
        let four = w.vector(f, 4);
        if call.number == 81 {
            w.capability(cap::IMAGE_QUERY);
            let two = w.vector(f, 2);
            let lod = w.make(sop::QUERY_LOD, two, &[both, at]);
            let clamped = m.int_value(a[5]) != Some(0);
            w.write(op::COMPOSITE_EXTRACT, f, call.result, &[lod, u32::from(!clamped)]);
            return Ok(());
        }
        // Texel offsets, as many as there are axes: none (undefined, or zeros), numbers of the code, or computed.
        let gather = call.number == 73;
        let axes = if gather { 2 } else { place };
        let offsets = &a[6..6 + axes];
        let known: Option<Vec<i64>> = offsets.iter().map(|&o| if m.is_undef(o) { Some(0) } else { m.int_value(o) }).collect();
        let mut operands = [0, 0];
        match known {
            Some(k) if k.iter().all(|&k| k == 0) => {}
            Some(k) => {
                let all: Vec<Id> = k.iter().map(|&k| w.number(k as u32)).collect();
                let u = w.int(32);
                let two = if all.len() == 1 { all[0] } else {
                    let ty = w.vector(u, all.len() as u32);
                    w.global(op::CONSTANT_COMPOSITE, ty, &all)
                };
                operands = [8, two];
            }
            None if gather => {
                w.capability(cap::IMAGE_GATHER_EXTENDED);
                operands = [0x10, self.coordinates(w, offsets, axes)?];
            }
            None => return Err(Refused::None("a sample at an offset the code computes".into())),
        }
        let behind = 6 + if gather { 2 } else { 3 };
        // What goes behind the image's operands: before the offset, and after.
        let (mut mask, mut before, mut after) = (operands[0], Vec::new(), Vec::new());
        let least = |w: &mut Writer, v: V, mask: &mut u32, after: &mut Vec<Id>| -> Result<(), Refused> {
            if !m.is_undef(v) {
                w.capability(cap::MIN_LOD);
                *mask |= 0x80;
                after.push(w.value(v)?);
            }
            Ok(())
        };
        let mut dref = None;
        let op = match call.number {
            60 => {
                least(w, a[behind], &mut mask, &mut after)?;
                sop::SAMPLE
            }
            61 => {
                mask |= 1;
                before.push(w.value(a[behind])?);
                least(w, a[behind + 1], &mut mask, &mut after)?;
                sop::SAMPLE
            }
            62 => {
                mask |= 2;
                before.push(w.value(a[behind])?);
                sop::SAMPLE_LOD
            }
            63 => {
                mask |= 4;
                before.push(self.coordinates(w, &a[behind..], place)?);
                before.push(self.coordinates(w, &a[behind + 3..], place)?);
                least(w, a[behind + 6], &mut mask, &mut after)?;
                sop::SAMPLE_LOD
            }
            64 => {
                dref = Some(w.value(a[behind])?);
                least(w, a[behind + 1], &mut mask, &mut after)?;
                sop::SAMPLE_DREF
            }
            65 => {
                dref = Some(w.value(a[behind])?);
                mask |= 2;
                let t = m.type_of(a[behind]);
                before.push(w.constant_of(t, 0)?);
                sop::SAMPLE_DREF_LOD
            }
            _ => {
                let channel = m.int_value(a[behind]).ok_or_else(|| Refused::None("a gather of a computed channel".into()))?;
                dref = Some(w.number(channel as u32));
                sop::GATHER
            }
        };
        let mut all = vec![both, at];
        all.extend(dref);
        if mask != 0 {
            all.push(mask);
            all.extend(before);
            all.extend((operands[0] != 0).then_some(operands[1]));
            all.extend(after);
        }
        if matches!(call.number, 64 | 65) {
            let x = w.make(op, f, &all);
            self.whole(w, call.result, f, &[x]);
        } else {
            w.write(op, four, call.result, &all);
        }
        Ok(())
    }

    /// A texel, or an element of a buffer.
    fn texel(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let a = call.args;
        let image = self.image(w, a[0])?;
        let buffer = image.kind.dim == BUFFER;
        let at = self.coordinates(w, &a[if buffer { 1 } else { 2 }..], image.kind.texel)?;
        let number = if image.whole { w.int(32) } else { w.float(32) };
        let four = w.vector(number, 4);
        let (op, mut all) = (if image.stored { sop::READ } else { sop::FETCH }, vec![image.id, at]);
        if image.stored {
            w.capability(cap::READ_ANY_FORMAT);
        } else if !buffer {
            all.extend([2, w.value(a[1])?]);
        }
        w.write(op, four, call.result, &all);
        Ok(())
    }

    fn put_texel(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let a = call.args;
        let image = self.image(w, a[0])?;
        let at = self.coordinates(w, &a[1..], image.kind.texel)?;
        let from = if image.kind.dim == BUFFER { 3 } else { 4 };
        let x = self.coordinates(w, &a[from..], 4)?;
        w.capability(cap::WRITE_ANY_FORMAT);
        w.effect(sop::WRITE, &[image.id, at, x]);
        Ok(())
    }

    fn size(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        let image = self.image(w, call.args[0])?;
        w.capability(cap::IMAGE_QUERY);
        let u = w.int(32);
        let n = image.kind.size;
        let ty = if n == 1 { u } else { w.vector(u, n as u32) };
        let plain = image.stored || image.kind.dim == BUFFER;
        let size = if plain {
            w.make(sop::QUERY_SIZE, ty, &[image.id])
        } else {
            let level = w.value(call.args[1])?;
            w.make(sop::QUERY_SIZE_LOD, ty, &[image.id, level])
        };
        let one = w.number(1);
        let mut all = [one; 4];
        for (k, x) in all.iter_mut().enumerate().take(n) {
            *x = if n == 1 { size } else { w.make(op::COMPOSITE_EXTRACT, u, &[size, k as u32]) };
        }
        if !plain {
            all[3] = w.make(sop::QUERY_LEVELS, u, &[image.id]);
        }
        let four = w.vector(u, 4);
        w.write(op::COMPOSITE_CONSTRUCT, four, call.result, &all);
        Ok(())
    }
}

struct Image {
    id: Id,
    ty: Id,
    kind: Kind,
    stored: bool,
    apart: bool,
    /// Its numbers are whole.
    whole: bool,
}

impl Outside for Views {
    fn call(&mut self, w: &mut Writer, call: &Call) -> Result<(), Refused> {
        match call.number {
            PUSHED => self.pushed(w, call),
            ADDRESS => self.address(w, call),
            REFUSED => {
                let why = w.module().int_value(call.args[0]).unwrap_or(0) as usize;
                Err(Refused::None(REASONS[why].into()))
            }
            LOAD_NARROW | STORE_NARROW => self.narrow(w, call),
            139 => self.load(w, call),
            140 => self.store(w, call),
            78 | 79 => self.atomic(w, call),
            216 => self.annotated(w, call),
            217 => self.bound(w, call),
            218 => self.slot(w, call),
            60..=65 | 73 | 81 => self.sample(w, call),
            66 | 68 => self.texel(w, call),
            67 | 69 => self.put_texel(w, call),
            72 => self.size(w, call),
            _ => Nothing.call(w, call),
        }
    }
}

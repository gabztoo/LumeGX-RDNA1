//! Memory and descriptors of a program for a Vulkan target ([`super::super::vulkan`]), where the title's addresses
//! are good on the card as they are:
//!
//! * a load or a store by address goes to that address;
//! * a scalar load reads what the console's reads, so a descriptor's words are in its registers as they are there;
//! * a buffer is a base and a number of bytes ([`Buffer`]). What lies past its end reads 0 and is not written;
//! * an image, a sampler and a buffer with a format of its own are known by the slot their descriptor lies in.
//!
//! An address outside the title's memory would lose the card. It is looked at once, where the descriptor or the pointer
//! is read: a descriptor that names one has no records then, and a pointer is taken to a page of zeros.

use super::*;
use crate::emit::vulkan::{self, COHERENT, FIXED};

#[cfg(test)]
#[path = "memory_tests.rs"]
mod tests;

/// What this lowering of a program has made so far.
#[derive(Default)]
pub(super) struct State {
    /// Sums of an address and a small number, by their words: the address' words and the number.
    sums: HashMap<(V, V), (V, V, u32)>,
    /// Buffers by the block their words are read in and the words (of a slot: where they lie), with the stride.
    buffers: HashMap<(usize, [V; 4], Option<u32>), Buffer>,
    /// The handle a buffer's constants are read by, by the block, the base and the piece of the buffer.
    pieces: HashMap<(usize, V, V, u32), V>,
    /// Where the dwords lie that scalar loads took from tables and heaps of descriptors.
    slots: HashMap<Value, InSlot>,
    /// The immediate dominator of each block.
    idoms: Option<Vec<usize>>,
    /// Scalars that are each lane's own.
    own: Option<HashSet<Value>>,
    /// While a load asks for what others wrote.
    coherent: bool,
    /// Mesh with records: the address of the group's, those of the lane's own vertex and primitive in it, and the dwords of an
    /// export on their way there.
    record: Option<V>,
    items: [Option<V>; 2],
    kept: Vec<(u32, V)>,
}

/// A dword of a descriptor's slot, as a scalar load read it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct InSlot {
    /// The memory it was read from, and its byte there.
    handle: V,
    byte: u32,
    /// Its byte in the slot, of 32.
    at: u32,
}

/// A buffer by its descriptor's words, each made where the last of those is.
#[derive(Clone, Copy)]
struct Buffer {
    block: usize,
    /// The address of its first byte, good whatever the descriptor says: a page of zeros if that names no memory.
    base: V,
    /// 0 where the descriptor names no memory of the title's.
    bytes: V,
    /// What an element takes, by the descriptor; 0 if it has no stride.
    stride: V,
    /// So many bytes there are for sure where the base is not the page of zeros.
    sure: u32,
}

/// Where an access lies: its byte, and whether the buffer holds it: for each dword, or one answer for them all.
struct Place {
    byte: V,
    within: Vec<V>,
}

/// What the length of a constant buffer is a multiple of.
const PIECE: u32 = 256;

/// The largest number added to an address behind the look at it: the page of zeros goes on this far.
const BEHIND: i32 = 0x1FF0;

impl Lower<'_> {
    /// Whether the access at `site` is to the constants behind the program's own code.
    pub(super) fn vk_code(&self, site: Site) -> bool {
        self.scalar.get(&site).is_some_and(|a| a.param == CODE)
            || matches!(self.descriptors.get(&(site, false)), Some(Source::Built { address, .. }) if address.param == CODE)
    }

    /// A user-data dword as the console's register has it.
    pub(super) fn vk_user(&mut self, param: usize, dword: u32) -> Val {
        Val::I32(self.vk_user_at(u32::from(self.x.native.layout[param].user_data) + dword))
    }

    /// User-data dword `index`: a word pushed, or one of the table in memory that the first two name.
    fn vk_user_at(&mut self, index: u32) -> V {
        if index < 16 || !crate::spill::is_spilled(self.x.native) {
            return self.vk_pushed(index);
        }
        let here = std::mem::replace(&mut self.cur, self.s.entry);
        let (lo, hi) = (self.vk_pushed(0), self.vk_pushed(1));
        let high = self.s.m.i32(0xFF);
        let hi = self.s.m.bin(self.cur, Bin::And, hi, high);
        let table = self.vk_address(lo, hi, FIXED);
        let at = self.s.m.i32(4 * (index - 16));
        let word = self.vk_load(table, at, 1)[0];
        self.cur = here;
        word
    }

    fn vk_pushed(&mut self, index: u32) -> V {
        vulkan::pushed(&mut self.s, index)
    }

    /// A dword of the host's own ([`Lower::host_word`]).
    pub(super) fn vk_host_word(&mut self, root: RootType) -> V {
        use crate::emit::shader::{USER_BOX_THREADS, USER_GROUP_BASE, USER_QUAD_MASK};
        let t = vulkan::target().expect("a Vulkan target");
        match root {
            // (No dispatch is cut into parts.)
            RootType::Other(USER_GROUP_BASE) => self.s.m.i32(0),
            RootType::Other(USER_QUAD_MASK) => self.vk_pushed(t.quad_mask_word),
            RootType::Other(USER_BOX_THREADS) if t.threads_word.is_some() => self.vk_pushed(t.threads_word.unwrap()),
            RootType::Other(USER_BOX_THREADS) => vulkan::refused(&mut self.s, vulkan::NO_THREADS),
            _ => vulkan::refused(&mut self.s, vulkan::HOST_WORD),
        }
    }

    /// The handle of the memory from the address `lo`, `hi` on.
    fn vk_address(&mut self, lo: V, hi: V, flags: u32) -> V {
        let good = self.vk_good(lo, hi, flags & FIXED == 0);
        let at = self.join64(lo, hi);
        self.vk_address_of(at, Some(good), flags)
    }

    /// That from the address `at` on; `good`: whether the title has memory there (`None`: it is known to).
    fn vk_address_of(&mut self, at: V, good: Option<V>, flags: u32) -> V {
        let good = good.unwrap_or_else(|| self.s.m.bool(true));
        let coherent = if self.vk.coherent || self.s.coherent_views { COHERENT } else { 0 };
        vulkan::address(&mut self.s, self.cur, at, good, flags | coherent)
    }

    /// `n` dwords (at most four) from byte `byte` of `handle`.
    fn vk_load(&mut self, handle: V, byte: V, n: u32) -> Vec<V> {
        let (undef, mask, align) = (self.s.m.undef(self.s.t.i32), self.s.m.i8((1u8 << n) - 1), self.s.m.i32(4));
        let (c, ret) = (self.cur, self.s.t.res_ret);
        let r = self.s.op(c, "rawBufferLoad.f32", Attr::ReadOnly, ret, 139, &[handle, byte, undef, mask, align]);
        (0..n)
            .map(|k| {
                let x = self.s.m.extract(c, r, k);
                self.as_int(x)
            })
            .collect()
    }

    /// [`Lower::address_plus`], which remembers small numbers: the card's loads take one beside the address.
    pub(super) fn vk_address_plus(&mut self, lo: V, hi: V, off: i32) -> (V, V) {
        let c = self.cur;
        let i64t = self.s.m.int(64);
        let at = self.join64(lo, hi);
        let k = self.s.m.int_const(i64t, i64::from(off));
        let sum = self.s.m.bin(c, Bin::Add, at, k);
        let sum = self.split64(sum);
        if (1..=BEHIND).contains(&off) {
            self.vk.sums.insert(sum, (lo, hi, off as u32));
        }
        sum
    }

    /// [`Lower::memory`]: the handle of the title's memory at an address, and the byte in it.
    pub(super) fn vk_memory(&mut self, lo: V, hi: V) -> (V, V) {
        let (lo, hi, byte) = self.vk.sums.get(&(lo, hi)).copied().unwrap_or((lo, hi, 0));
        (self.vk_address(lo, hi, 0), self.s.m.i32(byte))
    }

    /// The loads of `f` see what other groups wrote, where `on`.
    pub(super) fn vk_coherent<R>(&mut self, on: bool, f: impl FnOnce(&mut Self) -> R) -> R {
        let before = std::mem::replace(&mut self.vk.coherent, on);
        let r = f(self);
        self.vk.coherent = before;
        r
    }

    /// Whether every way to IR block `b` goes through `a`.
    fn vk_above(&mut self, a: usize, mut b: usize) -> bool {
        let (p, rpo) = (self.x.p, &self.rpo);
        let idoms = self.vk.idoms.get_or_insert_with(|| {
            let order = crate::ir::reverse_postorder(&p.blocks);
            crate::ir::idoms(&p.blocks, &order, rpo)
        });
        loop {
            if a == b {
                return true;
            }
            match idoms.get(b) {
                Some(&up) if up != b && up < p.blocks.len() => b = up,
                _ => return false,
            }
        }
    }

    /// The IR block in which the last of `values` is made, and the block in which to go on from them: a place as early
    /// as can be, so that what is made there serves every later use.
    fn vk_after(&mut self, values: &[Value]) -> (usize, usize) {
        let mut at = None;
        for v in values {
            if let Some(&b) = self.def_block.get(v)
                && at.is_none_or(|a| self.vk_above(a, b))
            {
                at = Some(b);
            }
        }
        let here = (self.cur_ir, self.cur);
        match at {
            None if self.cur_ir == 0 => here,
            None => (0, self.s.entry),
            Some(b) if b == self.cur_ir => here,
            Some(b) => {
                let above = self.vk_above(b, self.cur_ir);
                self.tail[b].filter(|_| above).map_or(here, |tail| (b, tail))
            }
        }
    }

    /// Runs `f` where `values` are first all there, and gives that IR block too.
    fn vk_early<R>(&mut self, values: &[Value], f: impl FnOnce(&mut Self, usize) -> R) -> R {
        let (b, at) = self.vk_after(values);
        let here = std::mem::replace(&mut self.cur, at);
        let r = f(self, b);
        self.cur = here;
        r
    }

    /// Whether the title has memory at the address `lo`, `hi`: 0x40_0000_0000 and 256 GiB on, or 0x8000_0000 to 4 GiB.
    /// `lanes`: each lane has its own.
    fn vk_good(&mut self, lo: V, hi: V, lanes: bool) -> V {
        let c = self.cur;
        if self.s.m.int_value(hi) == Some(0) {
            let zero = self.s.m.i32(0);
            return self.s.m.cmp(c, pred::SLT, lo, zero);
        }
        if lanes {
            let (zero, one) = (self.s.m.i32(0), self.s.m.i32(1));
            let top = self.vk_bin_k(Bin::LShr, hi, 6);
            let large = self.s.m.cmp(c, pred::EQ, top, one);
            let low = self.s.m.cmp(c, pred::EQ, hi, zero);
            let upper = self.s.m.cmp(c, pred::SLT, lo, zero);
            let small = self.s.m.bin(c, Bin::And, low, upper);
            return self.s.m.bin(c, Bin::Or, large, small);
        }
        // By the highest bit that is set: bit 38, or bit 31; the numbers of zeros above those among the bits from 30 on.
        let i64t = self.s.m.int(64);
        let (at, k30) = (self.join64(lo, hi), self.s.m.int_const(i64t, 30));
        let high = self.s.m.bin(c, Bin::LShr, at, k30);
        let i32t = self.s.t.i32;
        let high = self.s.m.cast(c, Cast::Trunc, high, i32t);
        let zeros = self.s.op(c, "unaryBits.i32", Attr::ReadNone, i32t, 33, &[high]);
        let (good, k31, one, zero) = (self.s.m.i32(1 << 23 | 1 << 30), self.s.m.i32(31), self.s.m.i32(1), self.s.m.i32(0));
        let zeros = self.s.m.bin(c, Bin::And, zeros, k31);
        let bit = self.s.m.bin(c, Bin::LShr, good, zeros);
        let bit = self.s.m.bin(c, Bin::And, bit, one);
        self.s.m.cmp(c, pred::NE, bit, zero)
    }

    /// An operation in the current block, or its result where both numbers are known.
    fn vk_bin(&mut self, op: Bin, a: V, b: V) -> V {
        let (x, y) = (self.s.m.int_value(a).map(|x| x as u32), self.s.m.int_value(b).map(|x| x as u32));
        let known = match (op, x, y) {
            (Bin::Add, Some(x), Some(y)) => Some(x.wrapping_add(y)),
            (Bin::Mul, Some(x), Some(y)) => Some(x.wrapping_mul(y)),
            (Bin::And, Some(x), Some(y)) => Some(x & y),
            (Bin::LShr, Some(x), Some(y)) => Some(x >> y),
            (Bin::UDiv, Some(x), Some(y)) => Some(x / y),
            (Bin::Add | Bin::LShr, _, Some(0)) | (Bin::Mul | Bin::UDiv, _, Some(1)) => return a,
            (Bin::Add, Some(0), _) => return b,
            _ => None,
        };
        match known {
            Some(k) => self.s.m.i32(k),
            None => self.s.m.bin(self.cur, op, a, b),
        }
    }

    fn vk_bin_k(&mut self, op: Bin, a: V, k: u32) -> V {
        let k = self.s.m.i32(k);
        self.vk_bin(op, a, k)
    }

    /// The smaller (`least`) or the larger of two numbers.
    fn vk_least(&mut self, least: bool, a: V, k: V) -> V {
        if let (Some(x), Some(y)) = (self.s.m.int_value(a), self.s.m.int_value(k)) {
            let (x, y) = (x as u32, y as u32);
            return self.s.m.i32(if least { x.min(y) } else { x.max(y) });
        }
        let (c, i32t) = (self.cur, self.s.t.i32);
        self.s.op(c, "binary.i32", Attr::ReadNone, i32t, if least { 40 } else { 39 }, &[a, k])
    }

    fn vk_zeros(&mut self) -> V {
        let i64t = self.s.m.int(64);
        self.s.m.int_const(i64t, vulkan::ZEROS as i64)
    }

    /// The buffer of the descriptor whose words `inst` has in the scalars from `code` on; `stride`: what the program's own
    /// list of resources says its elements take, where it does.
    ///
    /// Word 2 counts elements or bytes, as the descriptor's kind of bounds says. A slot the layer writes has a second half
    /// that says the same buffer's bytes without a stride (`lgx_vk::desc::with_plain`): where the words were read from a
    /// slot, that half is read and nothing has to be worked out.
    fn vk_buffer_of(&mut self, inst: &Inst, code: u8, stride: Option<u32>, src: Option<&Source>) -> Result<Buffer, Why> {
        let mut words = Vec::with_capacity(4);
        for k in 0..4 {
            words.push(inst.read(Reg::S(code + k)).ok_or("a buffer's descriptor not in scalars")?);
        }
        let first = self.vk.slots.get(&words[0]).copied().filter(|f| f.at % 16 == 0);
        let slot = first.filter(|f| (1..3).all(|k| self.vk.slots.get(&words[k]) == Some(&InSlot { byte: f.byte + 4 * k as u32, at: f.at + 4 * k as u32, ..*f })));
        self.vk_early(&words, |l, block| {
            let c = l.cur;
            let mut w = [l.s.m.i32(0); 4];
            for (to, &v) in w.iter_mut().zip(&words) {
                *to = l.i32_of(v)?;
            }
            let key = match slot {
                Some(f) => [f.handle, l.s.m.i32(f.byte), w[1], w[1]],
                None => w,
            };
            if let Some(&b) = l.vk.buffers.get(&(block, key, stride)) {
                return Ok(b);
            }
            let each = match src {
                Some(Source::Built { bits, words, .. }) => {
                    (w[2], w[3]) = (l.s.m.i32(words[0]), l.s.m.i32(words[1]));
                    l.s.m.i32(bits >> 16 & 0x3FFF)
                }
                _ => {
                    let each = l.vk_bin_k(Bin::LShr, w[1], 16);
                    l.vk_bin_k(Bin::And, each, 0x3FFF)
                }
            };
            let (lo, hi, bytes) = match slot {
                Some(f) if f.at == 0 => {
                    let plain = l.s.m.i32(f.byte + 16);
                    let w = l.vk_load(f.handle, plain, 3);
                    (w[0], w[1], w[2])
                }
                // (The second half itself.)
                Some(_) => (w[0], w[1], w[2]),
                None => {
                    let hi = l.vk_bin_k(Bin::And, w[1], 0xFFFF);
                    let stride = stride.map_or(each, |n| l.s.m.i32(n));
                    let bytes = l.vk_bytes(w, hi, stride);
                    (w[0], hi, bytes)
                }
            };
            let good = l.vk_good(lo, hi, false);
            let (at, zeros, zero) = (l.join64(lo, hi), l.vk_zeros(), l.s.m.i32(0));
            let b = Buffer {
                block: c,
                base: l.s.m.select(c, good, at, zeros),
                bytes: l.s.m.select(c, good, bytes, zero),
                stride: each,
                sure: if slot.is_some() { 1 } else { l.s.m.int_value(bytes).unwrap_or(0) as u32 },
            };
            l.vk.buffers.insert((block, key, stride), b);
            Ok(b)
        })
    }

    /// The bytes of a buffer whose descriptor says `w` and whose elements take `stride`, no more than lie in the title's
    /// memory from its base on.
    fn vk_bytes(&mut self, w: [V; 4], hi: V, stride: V) -> V {
        let c = self.cur;
        let most = self.s.m.i32(u32::MAX);
        // Elements; no more bytes than 32 bits hold.
        let elements = match (self.s.m.int_value(w[2]), self.s.m.int_value(stride)) {
            (Some(n), Some(s)) => self.s.m.i32((n as u32).saturating_mul((s as u32).max(1))),
            (_, Some(0 | 1)) => w[2],
            (_, Some(s)) => {
                let fits = self.s.m.i32(u32::MAX / s as u32);
                let n = self.vk_least(true, w[2], fits);
                self.vk_bin(Bin::Mul, n, stride)
            }
            _ => {
                let one = self.s.m.i32(1);
                let s = self.vk_least(false, stride, one);
                let i64t = self.s.m.int(64);
                let (n, s) = (self.s.m.cast(c, Cast::ZExt, w[2], i64t), self.s.m.cast(c, Cast::ZExt, s, i64t));
                let all = self.s.m.bin(c, Bin::Mul, n, s);
                let (low, high) = self.split64(all);
                let zero = self.s.m.i32(0);
                let fits = self.s.m.cmp(c, pred::EQ, high, zero);
                self.s.m.select(c, fits, low, most)
            }
        };
        // How it is bounded (bits 28 and 29 of word 3): 0 and 1 by its elements, 2 not at all if it has any, 3 by its bytes.
        let by = self.vk_bin_k(Bin::LShr, w[3], 28);
        let by = self.vk_bin_k(Bin::And, by, 3);
        let zero = self.s.m.i32(0);
        let bytes = match self.s.m.int_value(by) {
            Some(3) => w[2],
            Some(0 | 1) => elements,
            _ => {
                let [is2, is3] = [2, 3].map(|k| {
                    let k = self.s.m.i32(k);
                    self.s.m.cmp(c, pred::EQ, by, k)
                });
                let none = self.s.m.cmp(c, pred::EQ, w[2], zero);
                let free = self.s.m.select(c, none, zero, most);
                let n = self.s.m.select(c, is2, free, elements);
                self.s.m.select(c, is3, w[2], n)
            }
        };
        if self.s.m.int_value(bytes).is_some_and(|n| n as u32 <= 0x1_0000) {
            return bytes;
        }
        // Both parts of the title's memory end 4 GiB past a multiple of them: in the last 4 GiB of each that is the end.
        let all = self.s.m.i32(u32::MAX);
        let rest = self.s.m.bin(c, Bin::Xor, w[0], all);
        let last = self.s.m.i32(0x7F);
        let low = self.s.m.cmp(c, pred::EQ, hi, zero);
        let high = self.s.m.cmp(c, pred::EQ, hi, last);
        let near = self.s.m.bin(c, Bin::Or, low, high);
        let rest = self.s.m.select(c, near, rest, most);
        self.vk_least(true, bytes, rest)
    }

    /// The dwords of a place that the buffer holds: `within` is true where its byte lies below the buffer's last
    /// `rest` bytes. (A buffer ends on a whole dword: one that begins within it is read.)
    fn vk_within(&mut self, b: &Buffer, byte: V, rest: u32) -> V {
        let c = self.cur;
        if let Some(k) = self.s.m.int_value(byte) {
            let Some(last) = (k as u32).checked_add(rest) else { return self.s.m.bool(false) };
            let last = self.s.m.i32(last);
            return self.s.m.cmp(c, pred::IUGT, b.bytes, last);
        }
        let end = if rest == 0 {
            b.bytes
        } else {
            let here = std::mem::replace(&mut self.cur, b.block);
            let k = self.s.m.i32(rest);
            let most = self.vk_least(false, b.bytes, k);
            let end = self.s.m.bin(b.block, Bin::Sub, most, k);
            self.cur = here;
            end
        };
        self.s.m.cmp(c, pred::IULT, byte, end)
    }

    /// The place of `size` bytes at `offset` of element `index` of `b`. An access to an element at an offset the code fixes is
    /// within the buffer where the element is; a load or store of dwords (`each`) is for each of them; any other is where
    /// its last byte is.
    fn vk_place(&mut self, b: &Buffer, index: Option<V>, stride: Option<u32>, offset: V, size: u32, each: bool) -> Place {
        let first = match (index, stride) {
            (Some(i), Some(n)) => {
                let first = self.vk_bin_k(Bin::Mul, i, n);
                if let Some(k) = self.s.m.int_value(offset)
                    && k as u32 + size <= n
                {
                    let here = std::mem::replace(&mut self.cur, b.block);
                    let elements = self.vk_bin_k(Bin::UDiv, b.bytes, n);
                    self.cur = here;
                    let within = self.s.m.cmp(self.cur, pred::IULT, i, elements);
                    return Place { byte: self.vk_bin(Bin::Add, first, offset), within: vec![within] };
                }
                Some(first)
            }
            (Some(i), None) => Some(self.vk_bin(Bin::Mul, i, b.stride)),
            _ => None,
        };
        let byte = first.map_or(offset, |f| self.vk_bin(Bin::Add, f, offset));
        let within = if each {
            (0..size / 4).map(|k| self.vk_within(b, byte, 4 * k)).collect()
        } else {
            vec![self.vk_within(b, byte, size.saturating_sub(4))]
        };
        Place { byte, within }
    }

    /// `n` dwords at byte `k` of `b`. `piece`: what the buffer's length is a multiple of, so that one look does for all
    /// dwords of a piece.
    fn vk_constants(&mut self, b: &Buffer, k: u32, n: u32, piece: u32) -> Vec<V> {
        let mut words = Vec::new();
        // (A buffer without a stride ends at any dword.)
        let alone = piece < 16;
        while words.len() < n as usize {
            let at = k.wrapping_add(4 * words.len() as u32);
            let from = if alone { at } else { at / piece * piece };
            let left = n - words.len() as u32;
            let many = if alone { left.min(4) } else { left.min(4).min((from.wrapping_add(piece).wrapping_sub(at)) / 4).max(1) };
            let base = b.base;
            // What is added to the base for good, so that the rest also lies on the page of zeros.
            let far = if at > BEHIND as u32 - 16 { at & !0xFF } else { 0 };
            let far = self.s.m.i32(far);
            let handle = match self.vk.pieces.get(&(self.cur, base, far, from)) {
                Some(&h) => h,
                None => {
                    let (c, zeros) = (self.cur, self.vk_zeros());
                    let to = if self.s.m.int_value(far) == Some(0) { base } else { self.vk_past(base, far) };
                    let to = if from < b.sure {
                        to
                    } else {
                        let k = self.s.m.i32(from);
                        let within = self.vk_within(b, k, 0);
                        self.s.m.select(c, within, to, zeros)
                    };
                    let h = self.vk_address_of(to, None, FIXED);
                    self.vk.pieces.insert((c, base, far, from), h);
                    h
                }
            };
            let far = self.s.m.int_value(far).unwrap_or(0) as u32;
            let byte = self.s.m.i32(at - far);
            let mut got = self.vk_load(handle, byte, many);
            if alone {
                for (j, x) in got.iter_mut().enumerate().skip(1) {
                    let at = self.s.m.i32(at);
                    let within = self.vk_within(b, at, 4 * j as u32);
                    let zero = self.s.m.i32(0);
                    *x = self.s.m.select(self.cur, within, *x, zero);
                }
            }
            words.extend(got);
        }
        words
    }

    /// `n` dwords at byte `at` of `b`, which the code computes, in rows of four. `rows`: a buffer of whole rows, read from
    /// the start of one.
    fn vk_constants_at(&mut self, b: &Buffer, at: V, n: u32, rows: bool) -> Vec<V> {
        let mut words = Vec::new();
        let (c, zero) = (self.cur, self.s.m.i32(0));
        for k in (0..n).step_by(4) {
            let byte = self.vk_bin_k(Bin::Add, at, 4 * k);
            // (Of the offset itself: the sum may pass its 32 bits.)
            let within = self.vk_within(b, at, 4 * k);
            let zeros = self.vk_zeros();
            let from = self.s.m.select(c, within, b.base, zeros);
            let past = self.s.m.select(c, within, byte, zero);
            let h = self.vk_address_of(from, None, FIXED);
            let mut got = self.vk_load(h, past, (n - k).min(4));
            if !rows {
                for (j, x) in got.iter_mut().enumerate().skip(1) {
                    let within = self.vk_within(b, at, 4 * (k + j as u32));
                    *x = self.s.m.select(c, within, *x, zero);
                }
            }
            words.extend(got);
        }
        words
    }

    /// The address `byte` bytes past `base`.
    fn vk_past(&mut self, base: V, byte: V) -> V {
        let i64t = self.s.m.int(64);
        let wide = self.s.m.cast(self.cur, Cast::ZExt, byte, i64t);
        self.s.m.bin(self.cur, Bin::Add, base, wide)
    }

    /// Scalar loads: from an address, and from a buffer.
    pub(super) fn vk_smem(&mut self, inst: &Inst, site: Site) -> Result<(), Why> {
        let Fields::Smem { data: Some(Operand::Scalar { code, .. }), base: Operand::Scalar { code: from, .. }, offset, soffset, cache } = inst.fields else {
            return Err("a scalar memory access");
        };
        let name = inst.name();
        let (buffer, count) = match (name.strip_prefix("s_load_dword"), name.strip_prefix("s_buffer_load_dword")) {
            (Some(rest), _) => (false, rest),
            (_, Some(rest)) => (true, rest),
            _ => return Err(name),
        };
        let count = match count {
            "" => 1u32,
            "x2" => 2,
            "x4" => 4,
            "x8" => 8,
            "x16" => 16,
            _ => return Err(name),
        };
        self.vk_coherent(cache.glc, |l| {
            if buffer {
                let src = l.descriptors.get(&(site, false)).copied();
                let constants = src.and_then(|s| l.used_kind(s)).is_some_and(|u| u.kind == ResourceType::Cbv);
                let stride = src.and_then(|s| l.vk_stride(s));
                let b = l.vk_buffer_of(inst, from, stride, src)?;
                let fixed = offset as u32 & !3;
                let so = match soffset {
                    Operand::Scalar { code: NULL, .. } => None,
                    _ => Some(l.operand(inst, &soffset)?),
                };
                let words = match so.map(|v| (v, l.s.m.int_value(v))) {
                    None => l.vk_constants(&b, fixed, count, if constants { PIECE } else { stride.unwrap_or(4) }),
                    Some((_, Some(k))) => {
                        l.vk_constants(&b, fixed.wrapping_add(k as u32 & !3), count, if constants { PIECE } else { stride.unwrap_or(4) })
                    }
                    Some((so, None)) => {
                        let so = l.vk_bin_k(Bin::And, so, !3);
                        let at = l.vk_bin_k(Bin::Add, so, fixed);
                        l.vk_constants_at(&b, at, count, constants)
                    }
                };
                for (j, x) in (0u8..).zip(words) {
                    l.write(inst, Reg::S(code + j), x, None);
                }
                return Ok(());
            }
            let word = |k: u8| inst.read(Reg::S(from + k)).ok_or("an address not in scalars");
            let mut values = vec![word(0)?, word(1)?];
            let more = match soffset {
                Operand::Scalar { code: NULL, .. } => None,
                Operand::Scalar { code, .. } => Some(inst.read(Reg::S(code)).ok_or("an unread operand")?),
                _ => return Err("a scalar load's offset"),
            };
            values.extend(more);
            let far = !(0..=BEHIND - 64).contains(&offset);
            let handle = l.vk_early(&values, |l, _| -> Result<V, Why> {
                let (lo, hi) = (l.i32_of(values[0])?, l.i32_of(values[1])?);
                let mut at = l.join64(lo, hi);
                let i64t = l.s.m.int(64);
                if let Some(v) = more {
                    let so = l.i32_of(v)?;
                    let so = l.s.m.cast(l.cur, Cast::ZExt, so, i64t);
                    at = l.s.m.bin(l.cur, Bin::Add, at, so);
                }
                if far {
                    let k = l.s.m.int_const(i64t, i64::from(offset));
                    at = l.s.m.bin(l.cur, Bin::Add, at, k);
                }
                let (lo, hi) = if more.is_some() || far { l.split64(at) } else { (lo, hi) };
                let good = l.vk_good(lo, hi, false);
                Ok(l.vk_address_of(at, Some(good), FIXED))
            })?;
            let root = l.scalar.get(&site).and_then(|a| l.x.native.layout.get(a.param)).map(|p| p.root);
            let slots = matches!(root, Some(RootType::Table | RootType::ResourceHeap));
            for k in (0..count).step_by(4) {
                let first = 4 * k + if far { 0 } else { offset as u32 };
                let byte = l.s.m.i32(first);
                for (j, x) in (0u32..).zip(l.vk_load(handle, byte, (count - k).min(4))) {
                    let to = Reg::S(code + (k + j) as u8);
                    if slots && let Some(w) = inst.writes.iter().find(|w| w.0 == to) {
                        // (Tables begin at a slot, and what is added to them in a register is a number of slots.)
                        let at = (offset as u32).wrapping_add(4 * (k + j)) % 32;
                        l.vk.slots.insert(w.1, InSlot { handle, byte: first + 4 * j, at });
                    }
                    l.write(inst, to, x, None);
                }
            }
            Ok(())
        })
    }

    /// The bytes an element of the buffer `src` takes, by the program's list of resources.
    fn vk_stride(&self, src: &Source) -> Option<u32> {
        self.used_kind(src).filter(|u| u.kind != ResourceType::Cbv && (u.stride == 1 || u.stride >= 4 && u.stride.is_multiple_of(4))).map(|u| u.stride)
    }

    /// Whether some of the scalars `inst` reads from `code` on are each lane's own: made of what a loop over the lanes'
    /// descriptors reads of the first of them, which here is the lane's ([`crate::resource::Waterfall`]).
    fn vk_own(&mut self, inst: &Inst, code: u8) -> bool {
        let x = self.x;
        let own = self.vk.own.get_or_insert_with(|| {
            let mut own: HashSet<Value> = x.res.waterfall.reads.iter().copied().collect();
            let mut before = 0;
            while own.len() != before && !own.is_empty() {
                before = own.len();
                for block in &x.p.blocks {
                    for phi in &block.phis {
                        if matches!(phi.reg, Reg::S(_)) && phi.args.iter().any(|a| own.contains(a)) {
                            own.insert(phi.value);
                        }
                    }
                    for i in &block.insts {
                        if i.reads.iter().any(|r| matches!(r.0, Reg::S(_)) && own.contains(&r.1)) {
                            own.extend(i.writes.iter().filter(|w| matches!(w.0, Reg::S(_))).map(|w| w.1));
                        }
                    }
                }
            }
            own
        });
        (0..4).any(|k| inst.read(Reg::S(code + k)).is_some_and(|v| own.contains(&v)))
    }

    /// Accesses to a buffer as bytes, and through a format the instruction names. `None`: one through the format of the
    /// buffer's own view, which goes by its slot.
    pub(super) fn vk_buffer(&mut self, inst: &Inst, b: usize, i: usize) -> Result<Option<()>, Why> {
        let Fields::Buffer { data, rsrc, addr, soffset, offset, offen, idxen, format, cache, .. } = &inst.fields else {
            unreachable!()
        };
        let name = inst.name();
        let store = name.starts_with("buffer_store_");
        let atomic = match name.strip_prefix("buffer_atomic_") {
            None => None,
            Some(op) => Some(match op {
                "add" | "sub" => 0,
                "and" => 1,
                "or" => 2,
                "xor" => 3,
                "smin" => 4,
                "smax" => 5,
                "umin" => 6,
                "umax" => 7,
                "swap" => 8,
                "cmpswap" => u32::MAX,
                _ => return Err(name),
            }),
        };
        let narrow = match name {
            "buffer_load_ubyte" | "buffer_store_byte" => Some((8, false)),
            "buffer_load_sbyte" => Some((8, true)),
            "buffer_load_ushort" | "buffer_store_short" => Some((16, false)),
            "buffer_load_sshort" => Some((16, true)),
            _ => None,
        };
        let count = match name.strip_prefix("buffer_load_").or(name.strip_prefix("buffer_store_")).or(name.strip_prefix("tbuffer_load_format_")) {
            _ if atomic.is_some() || narrow.is_some() => 1,
            Some("dword" | "x") => 1,
            Some("dwordx2" | "xy") => 2,
            Some("dwordx3" | "xyz") => 3,
            Some("dwordx4" | "xyzw") => 4,
            _ => return Ok(None),
        };
        let Operand::Scalar { code, .. } = *rsrc else { return Err("a buffer's descriptor not in scalars") };
        let Operand::Vector { reg: from, .. } = *addr else { return Err("a buffer address") };
        let stride = self.descriptors.get(&((b, i), false)).copied().and_then(|src| self.vk_stride(src));
        // (A constant buffer's elements are its rows.)
        let src = self.descriptors.get(&((b, i), false)).copied();
        let rows = src.and_then(|s| self.used_kind(s)).is_some_and(|u| u.kind == ResourceType::Cbv);
        let stride = stride.or(rows.then_some(16));
        let d = self.vk_buffer_of(inst, code, stride, src)?;
        let guard = self.guard(b, i)?;
        let word = |l: &mut Self, k: u8| -> Result<V, Why> {
            let v = inst.read(Reg::V(from + k)).ok_or("a buffer address")?;
            l.i32_of(v)
        };
        let index = if *idxen { Some(word(self, 0)?) } else { None };
        let mut off = self.s.m.i32(u32::from(*offset));
        if *offen {
            let o = word(self, u8::from(*idxen))?;
            off = self.vk_bin(Bin::Add, off, o);
        }
        if !matches!(soffset, Operand::Scalar { code: NULL, .. } | Operand::Const(128)) {
            let so = self.operand(inst, soffset)?;
            off = self.vk_bin(Bin::Add, off, so);
        }
        // Without a stride the element's number is its byte.
        let (index, off) = match (index, stride) {
            (Some(i), Some(1)) => (None, self.vk_bin(Bin::Add, i, off)),
            _ => (index, off),
        };
        let bits = format.map(|f| buffer_format(f).ok_or("a buffer format").map(|(bits, _)| bits.iter().sum::<u32>())).transpose()?;
        let size = match (narrow, bits) {
            (Some((bits, _)), _) => bits / 8,
            (_, Some(bits)) => bits / 8,
            _ => 4 * count,
        };
        let dwords = atomic.is_none() && narrow.is_none() && format.is_none();
        let place = self.vk_place(&d, index, stride, off, size, dwords);
        if store || atomic.is_some() {
            return self.vk_buffer_write(inst, data.as_ref(), &d, &place, guard, atomic, narrow, count, cache.glc).map(Some);
        }
        let Some(Operand::Vector { reg, .. }) = *data else { return Err("a buffer result") };
        let own = self.vk_own(inst, code);
        self.vk_coherent(cache.glc, |l| {
            let c = l.cur;
            let zero = l.s.m.i32(0);
            // One base for the wave: the byte goes beside it, and what is read of the first bytes for a place outside
            // is dropped. Else the page of zeros is read for that.
            let (h, byte) = if own {
                let zeros = l.vk_zeros();
                let from = l.vk_past(d.base, place.byte);
                let from = l.s.m.select(c, place.within[0], from, zeros);
                (l.vk_address_of(from, None, 0), zero)
            } else {
                let byte = l.s.m.select(c, place.within[0], place.byte, zero);
                (l.vk_address_of(d.base, None, 0), byte)
            };
            let held = |l: &mut Self, k: usize, x: V| match place.within.get(k).or(place.within.first()) {
                Some(_) if own && (k == 0 || place.within.len() == 1) => x,
                Some(&within) => l.s.m.select(c, within, x, zero),
                None => x,
            };
            let words = match (*format, narrow) {
                (Some(f), _) => {
                    let words = match size {
                        1 | 2 => vec![l.vk_load_narrow(h, byte, 8 * size, false)],
                        _ => l.vk_load(h, byte, size / 4),
                    };
                    let words: Vec<V> = words.into_iter().enumerate().map(|(k, x)| held(l, k, x)).collect();
                    l.vk_channels(&words, f, count)?
                }
                (_, Some((bits, signed))) => {
                    let x = l.vk_load_narrow(h, byte, bits, signed);
                    vec![held(l, 0, x)]
                }
                _ => l.vk_load(h, byte, count).into_iter().enumerate().map(|(k, x)| held(l, k, x)).collect(),
            };
            for (k, x) in (0u8..).zip(words) {
                l.write(inst, Reg::V(reg + k), x, guard);
            }
            Ok(Some(()))
        })
    }

    /// Stores `vals` from byte `byte` of `base` on.
    fn vk_store(&mut self, base: V, byte: V, vals: &[V]) {
        let (h, undef, void) = (self.vk_address_of(base, None, 0), self.s.m.undef(self.s.t.i32), self.s.t.void);
        let mut args = vec![h, byte, undef];
        args.extend(vals);
        args.resize(3 + 4, undef);
        args.extend([self.s.m.i8((1u8 << vals.len()) - 1), self.s.m.i32(4)]);
        self.s.op(self.cur, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &args);
    }

    #[allow(clippy::too_many_arguments)]
    fn vk_buffer_write(
        &mut self,
        inst: &Inst,
        data: Option<&Operand>,
        d: &Buffer,
        place: &Place,
        guard: Option<V>,
        atomic: Option<u32>,
        narrow: Option<(u32, bool)>,
        count: u32,
        returns: bool,
    ) -> Result<(), Why> {
        let data = data.ok_or("buffer store data")?;
        let n = if atomic == Some(u32::MAX) { 2 } else { count as u8 };
        let mut vals = self.vgprs(inst, data, n)?;
        if let [first, between @ .., last] = &place.within[..] {
            // All at once where the buffer holds the last dword, and so the others; one by one in a lane at its end.
            let c = self.cur;
            let on = self.s.m.bool(true);
            let past = self.s.m.bin(c, Bin::Xor, *last, on);
            let part = self.s.m.bin(c, Bin::And, *first, past);
            let [all, part] = [*last, part].map(|x| guard.map_or(x, |g| self.s.m.bin(c, Bin::And, g, x)));
            let gate = self.begin_guarded(Some(all));
            self.vk_store(d.base, place.byte, &vals);
            self.end_guarded(gate, &[]);
            let gate = self.begin_guarded(Some(part));
            self.vk_store(d.base, place.byte, &vals[..1]);
            for (k, &within) in (1..).zip(between) {
                let inner = self.begin_guarded(Some(within));
                let byte = self.vk_bin_k(Bin::Add, place.byte, 4 * k);
                self.vk_store(d.base, byte, &vals[k as usize..][..1]);
                self.end_guarded(inner, &[]);
            }
            self.end_guarded(gate, &[]);
            return Ok(());
        }
        let c = self.cur;
        let may = match guard {
            Some(g) => self.s.m.bin(c, Bin::And, g, place.within[0]),
            None => place.within[0],
        };
        if inst.name() == "buffer_atomic_sub" {
            let zero = self.s.m.i32(0);
            vals[0] = self.s.m.bin(c, Bin::Sub, zero, vals[0]);
        }
        let zero = self.s.m.i32(0);
        let mut result = None;
        let mut outside = zero;
        if let (Some(_), true, &Operand::Vector { reg, .. }) = (atomic, returns, data) {
            result = Some(reg);
            // A lane that does not run it keeps its register; one outside the buffer gets 0.
            if let (Some(g), Some(v)) = (guard, inst.read(Reg::V(reg))) {
                let old = self.i32_of(v)?;
                outside = self.s.m.select(c, g, zero, old);
            }
        }
        let gate = self.begin_guarded(Some(may));
        let (h, undef) = (self.vk_address_of(d.base, None, 0), self.s.m.undef(self.s.t.i32));
        let c = self.cur;
        let old = match (atomic, narrow) {
            (Some(op), _) => self.buffer_atomic(op, h, [place.byte, undef, undef], &vals),
            (None, Some((bits, _))) => {
                vulkan::store_narrow(&mut self.s, c, h, place.byte, vals[0], bits);
                zero
            }
            _ => {
                self.vk_store(d.base, place.byte, &vals);
                zero
            }
        };
        match result {
            Some(reg) => {
                let old = self.end_guarded(gate, &[(old, outside)])[0];
                self.write(inst, Reg::V(reg), old, None);
            }
            None => {
                self.end_guarded(gate, &[]);
            }
        }
        Ok(())
    }

    /// The number of the slot at the address `at` (its low dword) of a table or a heap.
    pub(super) fn vk_slot(&mut self, at: V, sampler: bool) -> V {
        let c = self.cur;
        let t = vulkan::target().expect("a Vulkan target");
        let pushed = t.samplers_word.filter(|_| sampler);
        let base = match pushed {
            Some(word) => self.vk_pushed(word),
            None => self.s.m.i32(t.resource_base),
        };
        let from = if pushed.is_none() && t.resource_base == 1 << 31 {
            // (The same as the difference, and one operation with the shift.)
            let low = self.s.m.i32(!t.resource_base);
            self.s.m.bin(c, Bin::And, at, low)
        } else {
            self.s.m.bin(c, Bin::Sub, at, base)
        };
        let shift = self.s.m.i32(if sampler { 4 } else { 5 });
        self.s.m.bin(c, Bin::LShr, from, shift)
    }

    /// Dword `k` of the address a global access goes to, but for the instruction's own offset.
    pub(super) fn vk_flat_word(&mut self, inst: &Inst, k: u8) -> Result<V, Why> {
        const WHY: Why = "a global address";
        let Fields::Flat { addr: Some(Operand::Vector { reg, .. }), saddr, .. } = inst.fields else { return Err(WHY) };
        let vector = |l: &mut Self, k: u8| inst.read(Reg::V(reg + k)).ok_or(WHY).and_then(|v| l.i32_of(v));
        let Some(Operand::Scalar { code, .. }) = saddr.filter(|s| !matches!(s, Operand::Scalar { code: NULL, .. })) else {
            return vector(self, k);
        };
        let scalar = |l: &mut Self, k: u8| inst.read(Reg::S(code + k)).ok_or(WHY).and_then(|v| l.i32_of(v));
        let (lo, hi, more) = (scalar(self, 0)?, scalar(self, 1)?, vector(self, 0)?);
        let base = self.join64(lo, hi);
        let i64t = self.s.m.int(64);
        let more = self.s.m.cast(self.cur, Cast::ZExt, more, i64t);
        let at = self.s.m.bin(self.cur, Bin::Add, base, more);
        let (lo, hi) = self.split64(at);
        Ok(if k == 0 { lo } else { hi })
    }

    /// Loads, stores and atomics by address.
    pub(super) fn vk_flat(&mut self, inst: &Inst, b: usize, i: usize) -> Result<(), Why> {
        let Fields::Flat { dst, offset, cache, lds, .. } = &inst.fields else { unreachable!() };
        let (bits, signed) = match inst.name() {
            "global_load_ubyte" => (8, false),
            "global_load_sbyte" => (8, true),
            "global_load_ushort" => (16, false),
            "global_load_sshort" => (16, true),
            _ => return self.vk_coherent(cache.glc, |l| l.memory_flat(inst, b, i)),
        };
        let Some(Operand::Vector { reg, .. }) = *dst else { return Err("a global load result") };
        if *lds {
            return Err("a global load to LDS");
        }
        let guard = self.guard(b, i)?;
        self.vk_coherent(cache.glc, |l| {
            let (lo, hi) = (l.vk_flat_word(inst, 0)?, l.vk_flat_word(inst, 1)?);
            let (lo, hi) = l.address_plus(lo, hi, i32::from(*offset));
            let (h, byte) = l.vk_memory(lo, hi);
            let x = l.vk_load_narrow(h, byte, bits, signed);
            l.write(inst, Reg::V(reg), x, guard);
            Ok(())
        })
    }

    /// The channels of a typed load from the dwords that hold it: [`Lower::format_load`]'s numbers, its normalized ones by
    /// two products and a sum ([`super::super::norm_parts`]), which give the same bits for every code.
    fn vk_channels(&mut self, words: &[V], format: u8, channels: u32) -> Result<Vec<V>, Why> {
        let (bits, numeric) = buffer_format(format).ok_or("a buffer format")?;
        let (c, f32t) = (self.cur, self.s.t.f32);
        let (mut out, mut at) = (Vec::new(), 0);
        for &w in bits.iter().take(channels as usize) {
            let word = words[(at / 32) as usize];
            let low = self.vk_bin_k(Bin::LShr, word, at % 32);
            at += w;
            let field = if at % 32 == 0 { low } else { self.vk_bin_k(Bin::And, low, ((1u64 << w) - 1) as u32) };
            let signed = if w == 32 || !matches!(numeric, Numeric::Snorm | Numeric::Sscaled | Numeric::Sint) {
                field
            } else {
                let (up, down) = (self.s.m.i32((32 - at % 32) % 32), self.s.m.i32(32 - w));
                let x = self.s.m.bin(c, Bin::Shl, word, up);
                self.s.m.bin(c, Bin::AShr, x, down)
            };
            out.push(match numeric {
                Numeric::Uint => field,
                Numeric::Sint => signed,
                Numeric::Float if w == 32 => field,
                Numeric::Float => {
                    let up = self.s.m.i32(half_shift(w));
                    let half = self.s.m.bin(c, Bin::Shl, field, up);
                    let x = self.s.op(c, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[half]);
                    self.as_int(x)
                }
                Numeric::Unorm | Numeric::Uscaled => {
                    let x = self.s.m.cast(c, Cast::UiToFp, field, f32t);
                    let x = if numeric == Numeric::Unorm { self.short_quotient(x, w) } else { x };
                    self.as_int(x)
                }
                Numeric::Snorm | Numeric::Sscaled => {
                    let x = self.s.m.cast(c, Cast::SiToFp, signed, f32t);
                    let x = if numeric == Numeric::Snorm {
                        // (The lowest code is -1.0, as the one above it.)
                        let (x, least) = (self.short_quotient(x, w - 1), self.s.m.f32((-1.0f32).to_bits()));
                        self.s.op(c, "binary.f32", Attr::ReadNone, f32t, 35, &[x, least])
                    } else {
                        x
                    };
                    self.as_int(x)
                }
            });
        }
        let one = if matches!(numeric, Numeric::Uint | Numeric::Sint) { 1 } else { 1.0f32.to_bits() };
        for k in out.len() as u32..channels {
            out.push(self.s.m.i32(if k == 3 { one } else { 0 }));
        }
        Ok(out)
    }

    fn vk_load_narrow(&mut self, h: V, byte: V, bits: u32, signed: bool) -> V {
        let c = self.cur;
        let x = vulkan::load_narrow(&mut self.s, c, h, byte, bits);
        if !signed {
            return x;
        }
        let up = self.s.m.i32(32 - bits);
        let x = self.s.m.bin(c, Bin::Shl, x, up);
        self.s.m.bin(c, Bin::AShr, x, up)
    }

    /// Whether the buffer of the access at hand has a format of whole numbers, and one of signed ones: its descriptor says it.
    pub(super) fn vk_integer_view(&mut self) -> Result<Option<(V, V)>, Why> {
        let (b, i) = self.cur_site;
        let inst: &Inst = &self.x.p.blocks[b].insts[i];
        let Fields::Buffer { rsrc: Operand::Scalar { code, .. }, .. } = inst.fields else { return Ok(None) };
        let word = self.i32_of(inst.read(Reg::S(code + 3)).ok_or("a buffer's descriptor not in scalars")?)?;
        // Bits 12 to 18; a bit for each format, a dword for 32 of them.
        let (mut whole, mut signed) = ([0u32; 4], [0u32; 4]);
        for f in 1..128u8 {
            let set = |to: &mut [u32; 4]| to[usize::from(f / 32)] |= 1 << (f % 32);
            match buffer_format(f) {
                Some((_, Numeric::Uint)) => set(&mut whole),
                Some((_, Numeric::Sint)) => {
                    set(&mut whole);
                    set(&mut signed);
                }
                _ => {}
            }
        }
        let c = self.cur;
        let [k12, k17, three, one, zero] = [12, 17, 3, 1, 0].map(|k| self.s.m.i32(k));
        let low = self.s.m.bin(c, Bin::LShr, word, k12);
        let low = {
            let mask = self.s.m.i32(31);
            self.s.m.bin(c, Bin::And, low, mask)
        };
        let high = self.s.m.bin(c, Bin::LShr, word, k17);
        let high = self.s.m.bin(c, Bin::And, high, three);
        let mut has = |set: [u32; 4]| {
            let mut dword = self.s.m.i32(set[0]);
            for (k, &w) in (0u32..).zip(&set).skip(1) {
                let (k, w) = (self.s.m.i32(k), self.s.m.i32(w));
                let is = self.s.m.cmp(c, pred::EQ, high, k);
                dword = self.s.m.select(c, is, w, dword);
            }
            let bit = self.s.m.bin(c, Bin::LShr, dword, low);
            let bit = self.s.m.bin(c, Bin::And, bit, one);
            self.s.m.cmp(c, pred::NE, bit, zero)
        };
        let whole = has(whole);
        Ok(Some((whole, has(signed))))
    }

    /// What a view by its slot is, with the half of the slot a buffer lies in.
    pub(super) fn vk_props(&self, src: &Source, sampler: bool, props: (u32, u32)) -> Result<(u32, u32), Why> {
        use crate::emit::bitcode::spirv::SECOND_HALF;
        if !vulkan::on() || sampler || props.0 & 0xFF != 10 {
            return Ok(props);
        }
        let mut half = None;
        for leaf in src.leaves() {
            let (Source::Loaded { load, first } | Source::Fetched { load, first }) = leaf else { continue };
            let Some(a) = self.scalar.get(load) else { continue };
            let second = a.offset.wrapping_add(4 * u32::from(*first)) & 16 != 0;
            if half.is_some_and(|h| h != second) {
                return Err("buffers of a format in either half of a slot");
            }
            half = Some(second);
        }
        Ok((props.0 | if half == Some(true) { SECOND_HALF } else { 0 }, props.1))
    }

    /// [`Lower::f16_bits`] by the card's own conversion, where the module says that it rounds to nearest even and keeps small
    /// halves ([`vulkan::Target::card_rounds`]): the console's instruction, in place of some fifty. Toward zero it is one less
    /// where that went up: the half before in the order of their bits, of infinity the largest.
    pub(super) fn vk_half_of(&mut self, f: V, rtz: bool) -> Option<V> {
        if !vulkan::target().is_some_and(|t| t.card_rounds()) {
            return None;
        }
        let (c, i32t, half, i16t) = (self.cur, self.s.t.i32, self.s.m.half(), self.s.m.int(16));
        let convert = |l: &mut Self, f: V| {
            let h = l.s.m.cast(c, Cast::FpTrunc, f, half);
            let h = l.s.m.cast(c, Cast::Bitcast, h, i16t);
            l.s.m.cast(c, Cast::ZExt, h, i32t)
        };
        if !rtz {
            return Some(convert(self, f));
        }
        let x = self.as_int(f);
        let (size, top, k16) = (self.s.m.i32(0x7FFF_FFFF), self.s.m.i32(0x8000), self.s.m.i32(16));
        let size = self.s.m.bin(c, Bin::And, x, size);
        let size = self.s.m.cast(c, Cast::Bitcast, size, self.s.t.f32);
        let h = convert(self, size);
        let back = self.s.op(c, "legacyF16ToF32", Attr::ReadNone, self.s.t.f32, 131, &[h]);
        let up = self.s.m.cmp(c, pred::OGT, back, size);
        let up = self.s.m.cast(c, Cast::ZExt, up, i32t);
        let h = self.s.m.bin(c, Bin::Sub, h, up);
        let sign = self.s.m.bin(c, Bin::LShr, x, k16);
        let sign = self.s.m.bin(c, Bin::And, sign, top);
        Some(self.s.m.bin(c, Bin::Or, h, sign))
    }

    /// Mesh with records: the address of vertex or primitive `index` of the group in its record. The lane's own is made once, in
    /// front of all. Two addresses are pushed: where the records begin, and where the number of the dispatch's first group lies
    /// (`mesh_records::stream`).
    fn vk_record_of(&mut self, primitive: bool, index: V) -> V {
        let own = self.flat == Some(index);
        if let Some(at) = self.vk.items[usize::from(primitive)].filter(|_| own) {
            return at;
        }
        let i64t = self.s.m.int(64);
        let here = std::mem::replace(&mut self.cur, self.s.entry);
        let Some(Ok(layout)) = &self.records else { unreachable!("records without a layout") };
        let (bytes, (first, each)) = (layout.stream_bytes(), layout.stream_item(primitive));
        let record = match self.vk.record {
            Some(at) => at,
            None => {
                let t = vulkan::target().expect("a Vulkan target");
                let Val::I32(group) = self.compute_id("groupId.i32", 94, 0) else { unreachable!() };
                let place = crate::emit::mesh_records::stream::pushed_address(&mut self.s, t.place_word);
                let place = self.vk_address_of(place, None, FIXED);
                let (zero, bytes) = (self.s.m.i32(0), self.s.m.i32(bytes));
                let before = self.vk_load(place, zero, 1)[0];
                let group = self.s.m.bin(self.cur, Bin::Add, before, group);
                let records = crate::emit::mesh_records::stream::pushed_address(&mut self.s, t.records_word);
                let past = self.s.m.bin(self.cur, Bin::Mul, group, bytes);
                let past = self.s.m.cast(self.cur, Cast::ZExt, past, i64t);
                let at = self.s.m.bin(self.cur, Bin::Add, records, past);
                self.vk.record = Some(at);
                at
            }
        };
        if !own {
            self.cur = here;
        }
        let (each, first) = (self.s.m.i32(4 * each), self.s.m.i32(4 * first));
        let past = self.s.m.bin(self.cur, Bin::Mul, index, each);
        let past = self.s.m.bin(self.cur, Bin::Add, past, first);
        let past = self.s.m.cast(self.cur, Cast::ZExt, past, i64t);
        let at = self.s.m.bin(self.cur, Bin::Add, record, past);
        self.cur = here;
        if own {
            self.vk.items[usize::from(primitive)] = Some(at);
        }
        at
    }

    /// Mesh with records: stores dwords of vertex or primitive `index`, neighbours together, as many as the card takes at once.
    pub(super) fn vk_record_store(&mut self, primitive: bool, index: V, mut dwords: Vec<(u32, V)>) {
        let at = self.vk_record_of(primitive, index);
        dwords.sort_by_key(|d| d.0);
        for side_by_side in dwords.chunk_by(|a, b| a.0 + 1 == b.0) {
            for some in side_by_side.chunks(4) {
                let (byte, values) = (self.s.m.i32(4 * some[0].0), some.iter().map(|d| d.1).collect::<Vec<_>>());
                self.vk_store(at, byte, &values);
            }
        }
    }

    /// Notes `x` for value `plane` of the vertex or primitive an export is for, until [`Self::vk_record_kept`].
    pub(super) fn vk_record_keep(&mut self, primitive: bool, plane: u32, x: V) {
        let dword = plane + u32::from(primitive);
        self.vk.kept.retain(|k| k.0 != dword);
        self.vk.kept.push((dword, x));
    }

    /// Stores what an export brought.
    pub(super) fn vk_record_kept(&mut self, primitive: bool) {
        let kept = std::mem::take(&mut self.vk.kept);
        if !kept.is_empty() {
            let index = self.mesh_thread();
            self.vk_record_store(primitive, index, kept);
        }
    }

    /// [`Lower::record_halves`]: both halves are one value more of the export's, and one alone is stored as it is.
    pub(super) fn vk_record_halves(&mut self, primitive: bool, plane: u32, halves: [Option<(V, bool)>; 2]) {
        let c = self.cur;
        let k16 = self.s.m.i32(16);
        match halves {
            [Some((low, false)), Some((high, true))] if low == high => self.vk_record_keep(primitive, plane, low),
            [Some((low, of_low)), Some((high, of_high))] => {
                let (below, above) = (self.s.m.i32(0xFFFF), self.s.m.i32(0xFFFF_0000));
                let low = if of_low { self.s.m.bin(c, Bin::LShr, low, k16) } else { self.s.m.bin(c, Bin::And, low, below) };
                let high = if of_high { self.s.m.bin(c, Bin::And, high, above) } else { self.s.m.bin(c, Bin::Shl, high, k16) };
                let both = self.s.m.bin(c, Bin::Or, low, high);
                self.vk_record_keep(primitive, plane, both);
            }
            _ => {
                let index = self.mesh_thread();
                let at = self.vk_record_of(primitive, index);
                let to = self.vk_address_of(at, None, 0);
                for (k, (x, high)) in (0..).zip(halves).filter_map(|(k, h)| Some((k, h?))) {
                    let x = if high { self.s.m.bin(c, Bin::LShr, x, k16) } else { x };
                    let byte = self.s.m.i32(4 * (plane + u32::from(primitive)) + 2 * k);
                    vulkan::store_narrow(&mut self.s, c, to, byte, x, 16);
                }
            }
        }
    }
}

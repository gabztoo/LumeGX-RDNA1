//! The card's own f32 to f16 conversions, used in place of the integer sequence
//! (`Lower::f16_bits`) once a small program has shown on the card that they give the
//! console's bits: to nearest even (`fptrunc`) and toward zero (`f32tof16`), for
//! subnormal halves, overflow, infinities, NaN payloads and both signs, and through a
//! narrow, widen and narrow again (which a compiler must not fold away).

use super::bitcode::{Attr, Bin, Cast, Term, V};
use super::shader::{Shader, flags};

/// How the card's conversion is used for one rounding mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardHalf {
    /// Not at all: the integer sequence.
    Off,
    /// For results of a normal half or larger; subnormal halves by integers (a card that
    /// flushes them).
    Normals,
    /// For every result.
    All,
    /// To nearest even: the card's conversion toward zero, rounded up by its remainder (a
    /// card whose round-to-nearest conversion is not the console's).
    Remainder,
    /// To nearest even: rounded by the card's adder first, so that its conversion is exact
    /// ([`Shader::half_by_adder`]). Only checked with this; a translation takes it by
    /// [`super::half_adder`].
    Adder,
}

impl Shader {
    /// The f32 with bits `x` (an `i32`) as half bits in the low 16 bits of an `i32`, by the
    /// card's conversion (`CardHalf::Normals`: results below the smallest normal half by
    /// integers). The magnitude is converted and the sign put back, so a negative zero or
    /// NaN keeps its sign whatever the driver does with it.
    pub(super) fn half_by_card(&mut self, block: usize, x: V, rtz: bool, how: CardHalf) -> V {
        let m = self.m.i32(0x7FFF_FFFF);
        let a = self.m.bin(block, Bin::And, x, m);
        let f = self.m.cast(block, Cast::Bitcast, a, self.t.f32);
        if !rtz && (how == CardHalf::Adder || how == CardHalf::Remainder && super::half_adder()) {
            return self.half_by_adder(block, x, a, f);
        }
        let mut bits = if !rtz && how == CardHalf::Remainder {
            self.half_by_remainder(block, a, f)
        } else if rtz {
            self.op(block, "legacyF32ToF16", Attr::ReadNone, self.t.i32, 130, &[f])
        } else {
            self.flags |= flags::NATIVE_LOW_PRECISION;
            let half = self.m.half();
            let i16t = self.m.int(16);
            let h = self.m.cast(block, Cast::FpTrunc, f, half);
            let h = self.m.cast(block, Cast::Bitcast, h, i16t);
            self.m.cast(block, Cast::ZExt, h, self.t.i32)
        };
        if how == CardHalf::Normals {
            let small = self.subnormal_half(block, a, rtz);
            let min_normal = self.m.i32(0x3880_0000);
            let below = self.m.cmp(block, super::bitcode::pred::IULT, a, min_normal);
            bits = self.m.select(block, below, small, bits);
        }
        let k16 = self.m.i32(16);
        let t = self.m.bin(block, Bin::LShr, x, k16);
        let m = self.m.i32(0x8000);
        let sign = self.m.bin(block, Bin::And, t, m);
        self.m.bin(block, Bin::Or, bits, sign)
    }

    /// The magnitude `a` (bits; `f` as a float) to nearest even: converted toward zero, then
    /// one up where the remainder is more than half the step to the next half, or exactly
    /// half and the half is odd. Every step is exact: the remainder and the step are
    /// differences of nearby floats, halving a step is a power of two. Results past the
    /// largest half are infinity; a NaN keeps the conversion's bits.
    fn half_by_remainder(&mut self, block: usize, a: V, f: V) -> V {
        use super::bitcode::pred;
        let (i32t, f32t) = (self.t.i32, self.t.f32);
        let hi = self.op(block, "legacyF32ToF16", Attr::ReadNone, i32t, 130, &[f]);
        let w = self.op(block, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[hi]);
        let rest = self.m.bin(block, Bin::Sub, f, w);
        let one = self.m.i32(1);
        let next = self.m.bin(block, Bin::Add, hi, one);
        let wn = self.op(block, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[next]);
        let step = self.m.bin(block, Bin::Sub, wn, w);
        let half = self.m.f32(0.5f32.to_bits());
        let mid = self.m.bin(block, Bin::Mul, step, half);
        let above = self.m.cmp(block, pred::OGT, rest, mid);
        let tie = self.m.cmp(block, pred::OEQ, rest, mid);
        let odd = self.m.bin(block, Bin::And, hi, one);
        let odd = self.m.cast(block, Cast::Trunc, odd, self.t.i1);
        let tie = self.m.bin(block, Bin::And, tie, odd);
        let up = self.m.bin(block, Bin::Or, above, tie);
        let up = self.m.cast(block, Cast::ZExt, up, i32t);
        let r = self.m.bin(block, Bin::Add, hi, up);
        // from 65520 up to infinity: infinity
        let (lo, top) = (self.m.i32(0x477F_F000), self.m.i32(0x7F80_0000));
        let past = self.m.cmp(block, pred::IUGE, a, lo);
        let finite = self.m.cmp(block, pred::IULE, a, top);
        let past = self.m.bin(block, Bin::And, past, finite);
        let inf = self.m.i32(0x7C00);
        self.m.select(block, past, inf, r)
    }

    /// `x` (bits; its magnitude `a`, and that as a float `f`) to nearest even in half the steps of
    /// [`Self::half_by_remainder`]: a power of two is added and taken away again whose last bit is
    /// the last bit of the half (of the least normal half for smaller ones), so the adder, which
    /// rounds to nearest even, leaves a value a half holds exactly. Up by 2^112 and down again
    /// makes 65536 and more infinity and changes nothing else. A NaN keeps its payload on the way.
    /// The sign goes back on before the conversion, which is then of a half's own value and keeps it
    /// (the check has a negative zero and NaN among its inputs).
    /// [`rounded_by_adder`] is the same in numbers, compared with [`reference`] for every input.
    fn half_by_adder(&mut self, block: usize, x: V, a: V, f: V) -> V {
        let (i32t, f32t) = (self.t.i32, self.t.f32);
        let mask = self.m.i32(0x7F80_0000);
        let e = self.m.bin(block, Bin::And, a, mask);
        let (lo, hi) = (self.m.i32(ADDER_EXPONENTS[0]), self.m.i32(ADDER_EXPONENTS[1]));
        let e = self.op(block, "binary.i32", Attr::ReadNone, i32t, 39, &[e, lo]);
        let e = self.op(block, "binary.i32", Attr::ReadNone, i32t, 40, &[e, hi]);
        let k = self.m.i32(13 << 23);
        let e = self.m.bin(block, Bin::Add, e, k);
        let big = self.m.cast(block, Cast::Bitcast, e, f32t);
        let r = self.m.bin(block, Bin::Add, f, big);
        let r = self.m.bin(block, Bin::Sub, r, big);
        let (up, down) = (self.m.f32(ADDER_SCALE[0]), self.m.f32(ADDER_SCALE[1]));
        let r = self.m.bin(block, Bin::Mul, r, up);
        let r = self.m.bin(block, Bin::Mul, r, down);
        let r = self.m.cast(block, Cast::Bitcast, r, i32t);
        let top = self.m.i32(0x8000_0000);
        let sign = self.m.bin(block, Bin::And, x, top);
        let r = self.m.bin(block, Bin::Or, r, sign);
        let r = self.m.cast(block, Cast::Bitcast, r, f32t);
        self.op(block, "legacyF32ToF16", Attr::ReadNone, i32t, 130, &[r])
    }

    /// The subnormal half (or zero) of the magnitude `a` (bits, below the smallest normal
    /// half), as the console rounds it: f32 subnormals read as zero.
    fn subnormal_half(&mut self, block: usize, a: V, rtz: bool) -> V {
        use super::bitcode::pred;
        let k = |s: &mut Self, v: u32| s.m.i32(v);
        let (k23, k31, k126, one, zero) = (k(self, 23), k(self, 31), k(self, 126), k(self, 1), k(self, 0));
        let e = self.m.bin(block, Bin::LShr, a, k23);
        let sh = self.m.bin(block, Bin::Sub, k126, e);
        let far = self.m.cmp(block, pred::IUGT, sh, k31);
        let sh = self.m.select(block, far, k31, sh);
        let frac = k(self, 0x7F_FFFF);
        let mant = self.m.bin(block, Bin::And, a, frac);
        let hidden = k(self, 0x80_0000);
        let mant = self.m.bin(block, Bin::Or, mant, hidden);
        let f32_sub = self.m.cmp(block, pred::EQ, e, zero);
        let mant = self.m.select(block, f32_sub, zero, mant);
        let q = self.m.bin(block, Bin::LShr, mant, sh);
        if rtz {
            return q;
        }
        let s1 = self.m.bin(block, Bin::Sub, sh, one);
        let half = self.m.bin(block, Bin::LShr, mant, s1);
        let half = self.m.bin(block, Bin::And, half, one);
        let below = self.m.bin(block, Bin::Shl, one, s1);
        let below = self.m.bin(block, Bin::Sub, below, one);
        let rest = self.m.bin(block, Bin::And, mant, below);
        let rest = self.m.cmp(block, pred::NE, rest, zero);
        let rest = self.m.cast(block, Cast::ZExt, rest, self.t.i32);
        let lsb = self.m.bin(block, Bin::And, q, one);
        let tie = self.m.bin(block, Bin::Or, rest, lsb);
        let up = self.m.bin(block, Bin::And, half, tie);
        self.m.bin(block, Bin::Add, q, up)
    }
}

/// The console's half (bits) of the f32 with bits `x`, as `Lower::f16_bits` computes it: f32
/// subnormals read as zero, overflow to infinity to nearest and to the largest half toward
/// zero, a NaN keeps the top of its payload, quieted.
pub fn reference(x: u32, rtz: bool) -> u16 {
    let sign = (x >> 16 & 0x8000) as u16;
    let a = x & 0x7FFF_FFFF;
    let r = if a > 0x7F80_0000 {
        0x7E00 | (a >> 13 & 0x3FF)
    } else if a == 0x7F80_0000 {
        0x7C00
    } else if a < 0x3880_0000 {
        let e = a >> 23;
        if e == 0 {
            0
        } else {
            let s = (126 - e).min(31);
            let mant = (a & 0x7F_FFFF) | 0x80_0000;
            let q = mant >> s;
            if rtz {
                q
            } else {
                let half = mant >> (s - 1) & 1;
                let rest = mant & ((1 << (s - 1)) - 1) != 0;
                q + (half & (u32::from(rest) | (q & 1)))
            }
        }
    } else {
        let rebased = a - 0x3800_0000;
        let n = if rtz { rebased >> 13 } else { (rebased + 0xFFF + (rebased >> 13 & 1)) >> 13 };
        if n >= 0x7C00 { if rtz { 0x7BFF } else { 0x7C00 } } else { n }
    };
    r as u16 | sign
}

/// The exponents (in place) the adder's power of two follows: those of the normal halves.
const ADDER_EXPONENTS: [u32; 2] = [113 << 23, 142 << 23];
/// 2^112 and 2^-112.
const ADDER_SCALE: [u32; 2] = [(127 + 112) << 23, (127 - 112) << 23];

/// `Shader::half_by_adder` in numbers: the f32 (bits) the magnitude `a` is before the conversion.
#[cfg(test)]
fn rounded_by_adder(a: u32) -> u32 {
    let big = f32::from_bits((a & 0x7F80_0000).clamp(ADDER_EXPONENTS[0], ADDER_EXPONENTS[1]) + (13 << 23));
    let r = std::hint::black_box(f32::from_bits(a) + big) - big;
    (std::hint::black_box(r * f32::from_bits(ADDER_SCALE[0])) * f32::from_bits(ADDER_SCALE[1])).to_bits()
}

/// A half's value as an f32 (exact; a NaN keeps its payload). Built from bits and exact
/// products only, so the calling thread's rounding mode (a title thread may change it)
/// cannot change it.
fn widen(h: u16) -> f32 {
    let sign = u32::from(h & 0x8000) << 16;
    let e = u32::from(h >> 10 & 0x1F);
    let m = u32::from(h & 0x3FF);
    match e {
        // m units of 2^-24: an exact product
        0 => f32::from_bits(sign | (m as f32 * f32::from_bits(0x3380_0000)).to_bits()),
        31 => f32::from_bits(sign | 0x7F80_0000 | m << 13),
        _ => f32::from_bits(sign | (e + 112) << 23 | m << 13),
    }
}

/// The inputs: the edges of every range the conversion treats on its own, both signs.
fn inputs() -> Vec<u32> {
    let mut v = vec![
        0x0000_0000, 0x0000_0001, 0x007F_FFFF, 0x0080_0000, 0x32FF_FFFF, 0x3300_0000, 0x3300_0001,
        0x337F_FFFF, 0x3380_0000, 0x33C0_0000, 0x33C0_0001, 0x387F_BFFF, 0x387F_C000, 0x387F_DFFF,
        0x387F_E000, 0x387F_FFFF, 0x3880_0000, 0x3880_1000, 0x3F80_0FFF, 0x3F80_1000, 0x3F80_1001,
        0x3F80_2000, 0x3F80_3000, 0x477F_DFFF, 0x477F_E000, 0x477F_EFFF, 0x477F_F000, 0x477F_FFFF,
        0x4780_0000, 0x7F7F_FFFF, 0x7F80_0000, 0x7F80_0001, 0x7F80_2001, 0x7FA0_2001, 0x7FC0_0000,
        0x7FC0_2000, 0x7FFF_FFFF,
    ];
    // every exponent of the half range and around it, at a tie and either side of it
    for e in 100u32..=145 {
        for m in [0x1000, 0x0FFF, 0x1001, 0x3000, 0x2FFF, 0x5_5555, 0x7F_F000] {
            v.push(e << 23 | m);
        }
    }
    let neg: Vec<u32> = v.iter().map(|x| x | 0x8000_0000).collect();
    v.extend(neg);
    v
}

/// The check program, with the card's conversions used as `how` says, and what each of its
/// threads must write: for input `i`, the two
/// conversions (nearest in the high half, toward zero in the low), then a round trip that
/// narrows, widens, triples and narrows again, in both modes, then the input's half halved
/// by native half math. One thread per input, its results at byte `16 * i` of the root UAV
/// `u0` in [`super::shader::ROOT_CBV_SPACE`].
pub fn program(how: CardHalf) -> (Vec<u8>, Vec<[u32; 3]>) {
    let xs = inputs();
    let expected = xs
        .iter()
        .map(|&x| {
            let pair = |f: &dyn Fn(bool) -> u16| u32::from(f(false)) << 16 | u32::from(f(true));
            let direct = pair(&|rtz| reference(x, rtz));
            let trip = pair(&|rtz| {
                let w = widen(reference(x, rtz)) * 3.0;
                reference(w.to_bits(), rtz)
            });
            // native half math: the input's half halved, subnormal results included
            let h = reference(x, false);
            let half_math = u32::from(reference((widen(h) * 0.5).to_bits(), false));
            [direct, trip, half_math]
        })
        .collect::<Vec<_>>();
    let halves: Vec<u32> = xs.iter().map(|&x| u32::from(reference(x, false))).collect();
    let mut s = Shader::new(false);
    s.threads = Some([1, 1, 1]);
    let c = s.entry;
    let consts: Vec<V> = xs.iter().map(|&x| s.m.i32(x)).collect();
    let ty = s.m.array(xs.len() as u32, s.t.i32);
    let data = s.m.aggregate(ty, &consts);
    let table = s.m.constant_global("inputs", data);
    let zero = s.m.i32(0);
    let i = s.op(c, "groupId.i32", Attr::ReadNone, s.t.i32, 94, &[zero]);
    let at = s.m.element(c, table, i);
    let x = s.m.load(c, at);
    let k16 = s.m.i32(16);
    let both = |s: &mut Shader, f: &dyn Fn(&mut Shader, bool) -> V| {
        let n = f(s, false);
        let z = f(s, true);
        let n = s.m.bin(c, Bin::Shl, n, k16);
        s.m.bin(c, Bin::Or, n, z)
    };
    let direct = both(&mut s, &|s, rtz| s.half_by_card(c, x, rtz, how));
    let trip = both(&mut s, &|s, rtz| {
        let h = s.half_by_card(c, x, rtz, how);
        let f32t = s.t.f32;
        let w = s.op(c, "legacyF16ToF32", Attr::ReadNone, f32t, 131, &[h]);
        let three = s.m.f32(3.0f32.to_bits());
        let w = s.m.bin(c, Bin::Mul, w, three);
        let w = s.m.cast(c, Cast::Bitcast, w, s.t.i32);
        s.half_by_card(c, w, rtz, how)
    });
    let consts: Vec<V> = halves.iter().map(|&h| s.m.i32(h)).collect();
    let data = s.m.aggregate(ty, &consts);
    let table = s.m.constant_global("halves", data);
    let at = s.m.element(c, table, i);
    let h = s.m.load(c, at);
    s.flags |= flags::NATIVE_LOW_PRECISION;
    let (half, i16t) = (s.m.half(), s.m.int(16));
    let h = s.m.cast(c, Cast::Trunc, h, i16t);
    let h = s.m.cast(c, Cast::Bitcast, h, half);
    let k = s.m.i32(0x3800);
    let k = s.m.cast(c, Cast::Trunc, k, i16t);
    let k = s.m.cast(c, Cast::Bitcast, k, half);
    let p = s.m.bin(c, Bin::Mul, h, k);
    let p = s.m.cast(c, Cast::Bitcast, p, i16t);
    let half_math = s.m.cast(c, Cast::ZExt, p, s.t.i32);
    let out = s.root_uav_handle(0);
    let k4 = s.m.i32(4);
    let byte = s.m.bin(c, Bin::Shl, i, k4);
    let undef = s.m.undef(s.t.i32);
    let mask = s.m.i8(7);
    let align = s.m.i32(4);
    let void = s.t.void;
    s.op(c, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &[out, byte, undef, direct, trip, half_math, undef, mask, align]);
    s.m.terminate(c, Term::Ret);
    (s.finish(), expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Known conversions (nearest, toward zero) at the edges of each range.
    #[test]
    fn the_reference_rounds_as_the_console() {
        for (x, n, z) in [
            (0x3300_0000u32, 0x0000u16, 0x0000u16),
            (0x3300_0001, 0x0001, 0x0000),
            (0x33C0_0000, 0x0002, 0x0001),
            (0x387F_E000, 0x0400, 0x03FF),
            (0x3F80_1000, 0x3C00, 0x3C00),
            (0x3F80_1001, 0x3C01, 0x3C00),
            (0x3F80_3000, 0x3C02, 0x3C01),
            (0x477F_F000, 0x7C00, 0x7BFF),
            (0x7F80_0000, 0x7C00, 0x7C00),
            (0x7FA0_2001, 0x7F01, 0x7F01),
            (0x8000_0001, 0x8000, 0x8000),
        ] {
            assert_eq!(reference(x, false), n, "{x:#x} nearest");
            assert_eq!(reference(x, true), z, "{x:#x} toward zero");
        }
    }

    /// The adder's rounding against the console's for all 2^31 magnitudes, NaN payloads included
    /// (the sign is taken off before either and put back after): what goes into the conversion is a half's own value,
    /// so it does not matter how the card's conversion rounds. Subnormal inputs also as a card
    /// that flushes them has them.
    #[test]
    fn the_adder_rounds_every_input_as_the_console() {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(16)) as u64;
        std::thread::scope(|s| {
            for t in 0..threads {
                s.spawn(move || {
                    for a in ((t << 31) / threads) as u32..(((t + 1) << 31) / threads) as u32 {
                        let half = reference(a, false);
                        let mut want = widen(half).to_bits();
                        if a > 0x7F80_0000 {
                            // (a NaN's payload goes through whole, quieted)
                            want = a | 0x40_0000;
                            assert_eq!(half, 0x7E00 | (want >> 13 & 0x3FF) as u16);
                        }
                        assert_eq!(rounded_by_adder(a), want, "{a:#x}");
                        if a < 0x80_0000 {
                            assert_eq!(rounded_by_adder(0), want, "{a:#x} flushed");
                        }
                    }
                });
            }
        });
    }

    /// The steps written into a program give what the numbers give, and its conversion the half.
    #[test]
    fn the_written_steps_are_the_numbers() {
        use super::super::bitcode::trace::End;
        for x in inputs() {
            let mut s = Shader::new(false);
            let c = s.entry;
            let zero = s.m.i32(0);
            let v = s.op(c, "groupId.i32", Attr::ReadNone, s.t.i32, 94, &[zero]);
            let h = s.half_by_card(c, v, false, CardHalf::Adder);
            let out = s.root_uav_handle(0);
            let (undef, mask, align, void) = (s.m.undef(s.t.i32), s.m.i8(1), s.m.i32(4), s.t.void);
            s.op(c, "rawBufferStore.i32", Attr::NoUnwind, void, 140, &[out, zero, undef, h, undef, undef, undef, mask, align]);
            s.m.terminate(c, Term::Ret);
            let seen = std::cell::Cell::new(None);
            let (_, end) = s.m.trace(1, 4, &|name, args| {
                let name = name.strip_prefix("dx.op.").unwrap_or(name);
                if name.starts_with("groupId") {
                    Some(u64::from(x))
                } else if name.starts_with("binary.i32") {
                    // (the greater of the two for the low bound; the lesser for the high one and the store's place)
                    Some(if args[1] as u32 == ADDER_EXPONENTS[0] { args[0].max(args[1]) } else { args[0].min(args[1]) })
                } else if name.starts_with("legacyF32ToF16") {
                    let f = *args.last().expect("its operand") as u32;
                    assert_eq!(f, rounded_by_adder(x & 0x7FFF_FFFF) | x & 0x8000_0000, "{x:#x}");
                    Some(u64::from(reference(f, true)))
                } else if name.starts_with("rawBufferStore") {
                    seen.set(Some(args[3] as u32));
                    None
                } else {
                    None
                }
            });
            assert_eq!(end, End::Returned);
            assert_eq!(seen.get(), Some(u32::from(reference(x, false))), "{x:#x}");
        }
    }

    #[test]
    fn the_check_program_builds() {
        for how in [CardHalf::Normals, CardHalf::Adder] {
            let (dxil, expected) = program(how);
            assert!(!dxil.is_empty());
            assert_eq!(expected.len(), inputs().len());
        }
    }
}

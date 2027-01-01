//! The two forms of the title's geometry that no card builds a tree from, and the program that turns them into ones it
//! does (`decode.comp`).
//!
//! **Packed triangles** (index format 53), in words: the header (0: how many blocks, 17 bits; 1: how many triangles;
//! 2 is not read), four words a block, a word a triangle, then 16-bit indices. A triangle has three corners of 7 bits and
//! its block in the top 11; a corner counts from its block's first index (word 1's low half, and bit 14 of word 0 above
//! it). A triangle past the triangles there are is 0, 0, 0. They become 16-bit indices, three a triangle.
//!
//! **Quantised positions** (vertex format 16), with a head of eight words in front of the vertices: an offset (three
//! floats), the order of the axes, a scale (three floats). A position is two words, 24, 24 and 16 bits. They become three
//! floats.

use std::sync::Arc;

use ash::vk;

/// `decode.comp`, compiled, and the FNV-1a of the source it was compiled from.
const SPIRV: &[u8] = include_bytes!("decode.spv");
#[cfg(test)]
const SOURCE: u64 = 0xC2A9_D471_0C8D_67A7;

pub const HEADER: usize = 3;
pub const RECORD: usize = 4;
/// Blocks a triangle can name.
const BLOCKS: u32 = 1 << 11;
/// Threads in a group, and the groups any card takes.
const GROUP: u32 = 64;
const MOST: u32 = 65535 * GROUP;

/// One thing to decode: where from and to, and how much.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decode {
    pub from: u64,
    pub to: u64,
    /// 0 triangles, 1 positions.
    kind: u32,
    /// Triangles, or vertices.
    count: u32,
    /// Triangles: whether the first and last corner change places. Positions: words from one to the next.
    arg: u32,
    /// Words there are at `from`.
    most: u32,
}

impl Decode {
    /// `count` packed triangles at `from`, `bytes` long ([`packed_bytes`]).
    pub fn triangles(from: u64, count: u32, swap: bool, bytes: u64) -> Option<Decode> {
        Decode { from, to: 0, kind: 0, count, arg: swap.into(), most: u32::try_from(bytes / 4).ok()? }.runs()
    }

    /// `count` positions, `stride` bytes apart, behind the head at `from`; all of it `bytes` long.
    pub fn positions(from: u64, count: u32, stride: u32, bytes: u64) -> Option<Decode> {
        Decode { from, to: 0, kind: 1, count, arg: stride / 4, most: u32::try_from(bytes / 4).ok()? }.runs()
    }

    fn runs(self) -> Option<Decode> {
        (self.threads() <= MOST).then_some(self)
    }

    fn threads(&self) -> u32 {
        if self.kind == 0 { self.count.div_ceil(2) } else { self.count }
    }

    /// The same, written to `to`.
    pub fn into(self, to: u64) -> Decode {
        Decode { to, ..self }
    }

    /// The bytes it writes: 12 for a pair of triangles, or for a vertex.
    pub fn bytes(&self) -> u64 {
        12 * u64::from(self.threads())
    }
}

/// How long the packed triangles are whose header is `header`, to the last index a block's corners reach, given the
/// blocks' records. `None` where there is nothing in them (the title has not loaded them yet).
pub fn packed_bytes(header: [u32; HEADER], records: impl Iterator<Item = [u32; RECORD]>) -> Option<u64> {
    let (blocks, triangles) = (u64::from(header[0] & 0x1FFFF), u64::from(header[1]));
    let last = records.map(|r| base(r[0], r[1])).max()?;
    // (A corner is at most 127 past its block's first index; whole words.)
    (triangles != 0).then(|| (4 * (HEADER as u64 + RECORD as u64 * blocks + triangles) + 2 * (u64::from(last) + 128)).next_multiple_of(4))
}

/// How many blocks' records follow a header, of those a triangle can name.
pub fn blocks(header: [u32; HEADER]) -> u32 {
    (header[0] & 0x1FFFF).min(BLOCKS)
}

/// A block's first index.
fn base(d0: u32, d1: u32) -> u32 {
    (d0 >> 14 & 1) << 16 | d1 & 0xFFFF
}

/// The program on the card.
pub struct Decoder {
    layout: vk::PipelineLayout,
    pipe: vk::Pipeline,
}

impl Decoder {
    /// `None` until the program is compiled.
    pub fn new(dev: &Arc<lgx_vk::Device>) -> Option<Decoder> {
        if SPIRV.is_empty() {
            tracing::error!("lgx trees: decode.comp is not compiled; trees of packed geometry are not built");
            return None;
        }
        Self::make(&dev.raw).map_err(|e| tracing::error!(error = %e, "lgx trees: no program to decode geometry")).ok()
    }

    fn make(d: &ash::Device) -> Result<Decoder, vk::Result> {
        let code: Vec<u32> = SPIRV.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let range = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).size(size_of::<Decode>() as u32)];
        // SAFETY: plain creation on a live device, once; the module is only needed while the pipeline is made.
        unsafe {
            let layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&range), None)?;
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
            let made = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None);
            d.destroy_shader_module(module, None);
            let pipe = made.map_err(|(_, e)| e)?[0];
            Ok(Decoder { layout, pipe })
        }
    }

    /// Records `all`. What they write must not meet; the barriers before and after are the caller's. Leaves a compute
    /// pipeline and push constants of its own bound.
    pub fn record(&self, d: &ash::Device, cb: vk::CommandBuffer, all: &[Decode]) {
        // SAFETY: a recording command buffer outside a pass; `Decode` is plain words without gaps.
        unsafe {
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, self.pipe);
            for one in all {
                let push = std::slice::from_raw_parts((&raw const *one).cast::<u8>(), size_of::<Decode>());
                d.cmd_push_constants(cb, self.layout, vk::ShaderStageFlags::COMPUTE, 0, push);
                d.cmd_dispatch(cb, one.threads().div_ceil(GROUP), 1, 1);
            }
        }
    }
}

/// The model of `decode.comp`: what the card is to write, and what the tests below hold it to.
#[cfg(test)]
mod model {
    use super::*;

    fn word(src: &[u32], at: u32) -> u32 {
        src.get(at as usize).copied().unwrap_or(0)
    }

    fn corners(src: &[u32], d: &Decode, t: u32) -> [u32; 3] {
        let (first, triangles) = (HEADER as u32 + RECORD as u32 * (src[0] & 0x1FFFF), src[1]);
        if t >= d.count || t >= triangles {
            return [0; 3];
        }
        let tri = word(src, first + t);
        let record = HEADER as u32 + RECORD as u32 * (tri >> 21);
        let base = base(word(src, record), word(src, record + 1));
        let mut at = [0, 7, 14].map(|shift| base + (tri >> shift & 0x7F));
        if d.arg != 0 {
            at.swap(0, 2);
        }
        at.map(|i| word(src, first + triangles + i / 2) >> (16 * (i & 1)) & 0xFFFF)
    }

    fn position(src: &[u32], d: &Decode, v: u32) -> [u32; 3] {
        let f = |k| f32::from_bits(word(src, k));
        let (d0, d1) = (word(src, 8 + d.arg * v), word(src, 9 + d.arg * v));
        let q = [d0 >> 8, (d1 & 0xFFFF) << 8 | d0 & 0xFF, d1 >> 16];
        let p: [f32; 3] = std::array::from_fn(|k| q[k] as f32 * f(4 + k as u32) + f(k as u32));
        match src[3] {
            0 => [p[2], p[1], p[0]],
            1 => [p[1], p[2], p[0]],
            _ => p,
        }
        .map(f32::to_bits)
    }

    pub fn run(src: &[u32], d: &Decode) -> Vec<u32> {
        let src = &src[..d.most as usize];
        (0..d.threads())
            .flat_map(|i| {
                if d.kind == 1 {
                    return position(src, d, i);
                }
                let (a, b) = (corners(src, d, 2 * i), corners(src, d, 2 * i + 1));
                [a[0] | a[1] << 16, a[2] | b[0] << 16, b[1] | b[2] << 16]
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two blocks, the second's indices past the first 65,536; three triangles.
    fn packed() -> Vec<u32> {
        let far = 1 << 16 | 4;
        let mut w = vec![2, 3, 0];
        w.extend([0, 2, 0, 0]);
        w.extend([1 << 14, 4, 0, 0]);
        let tri = |block: u32, c: [u32; 3]| block << 21 | c[2] << 14 | c[1] << 7 | c[0];
        w.extend([tri(0, [0, 1, 2]), tri(1, [3, 0, 127]), tri(0, [2, 1, 1])]);
        let first = w.len();
        w.resize(first + (far + 128) / 2, 0);
        let mut put = |i: usize, v: u32| w[first + i / 2] |= v << (16 * (i & 1));
        for (i, v) in [(2, 100), (3, 101), (4, 102), (far, 200), (far + 3, 203), (far + 127, 0xFFFF)] {
            put(i, v);
        }
        w
    }

    fn shorts(words: &[u32]) -> Vec<u32> {
        words.iter().flat_map(|w| [w & 0xFFFF, w >> 16]).collect()
    }

    #[test]
    fn packed_triangles_become_indices() {
        let w = packed();
        let records: Vec<[u32; RECORD]> = w[3..11].chunks_exact(4).map(|r| r.try_into().unwrap()).collect();
        let bytes = packed_bytes([w[0], w[1], w[2]], records.into_iter()).unwrap();
        assert_eq!(bytes, 4 * w.len() as u64, "to the last index a corner can reach");
        let d = Decode::triangles(0, 3, false, bytes).unwrap();
        assert_eq!(d.bytes(), 24, "whole pairs");
        assert_eq!(shorts(&model::run(&w, &d)), [100, 101, 102, 203, 200, 0xFFFF, 102, 101, 101, 0, 0, 0]);
        let swapped = Decode::triangles(0, 3, true, bytes).unwrap();
        assert_eq!(shorts(&model::run(&w, &swapped))[..6], [102, 101, 100, 0xFFFF, 200, 203]);
        // Asked for more than there are: the rest are nothing.
        let more = Decode::triangles(0, 5, false, bytes).unwrap();
        assert_eq!(shorts(&model::run(&w, &more))[9..], [0; 9]);
    }

    #[test]
    fn packed_triangles_not_loaded_are_not_read() {
        assert_eq!(packed_bytes([0; 3], std::iter::empty()), None);
        assert_eq!(packed_bytes([1, 0, 0], std::iter::once([0; 4])), None);
        assert!(Decode::triangles(0, u32::MAX, false, 64).is_none(), "more than one dispatch takes");
    }

    fn quantised(order: u32) -> Vec<u32> {
        let f = f32::to_bits;
        let mut w = vec![f(1.0), f(2.0), f(3.0), order, f(0.5), f(0.25), f(2.0), 0];
        // (24, 24 and 16 bits: 4, 0x010203, 5; then 0xFFFFFF, 0, 0xFFFF; a word between them.)
        w.extend([4 << 8 | 0x03, 5 << 16 | 0x0102, 77, 0xFFFF_FF00, 0xFFFF_0000, 77]);
        w
    }

    #[test]
    fn quantised_positions_become_floats() {
        let run = |order| {
            let w = quantised(order);
            let d = Decode::positions(0, 2, 12, 4 * w.len() as u64).unwrap();
            assert_eq!(d.bytes(), 24);
            model::run(&w, &d).into_iter().map(f32::from_bits).collect::<Vec<_>>()
        };
        let (x, y, z) = (3.0, 0x010203 as f32 * 0.25 + 2.0, 13.0);
        assert_eq!(run(2)[..3], [x, y, z]);
        assert_eq!(run(0)[..3], [z, y, x]);
        assert_eq!(run(1)[..3], [y, z, x]);
        assert_eq!(run(2)[3..], [0xFFFFFF as f32 * 0.5 + 1.0, 2.0, 65535.0 * 2.0 + 3.0]);
    }

    /// `decode.spv` was compiled from `decode.comp` as it is now.
    #[test]
    fn the_compiled_program_is_the_sources() {
        let src = include_str!("decode.comp").replace("\r\n", "\n");
        assert_eq!(lgx_vk::pipeline::fnv(&[src.as_bytes()]), SOURCE, "compile decode.comp (its head says how), then set SOURCE");
        assert_eq!(SPIRV.get(..4), Some(&0x0723_0203u32.to_le_bytes()[..]));
    }

    /// The card writes what the model does, and nothing past it. (Plain compute over our own buffers: harmless.)
    #[test]
    fn the_card_decodes_as_the_model() {
        let Some(dev) = lgx_vk::Device::shared() else {
            eprintln!("skipped: no Vulkan card");
            return;
        };
        let Some(decoder) = Decoder::new(&dev) else {
            eprintln!("skipped: decode.comp is not compiled");
            return;
        };
        let buffer = |words: usize| lgx_vk::HostBuffer::new(&dev, 4 * words as u64, vk::BufferUsageFlags::STORAGE_BUFFER, false).unwrap();
        let submitter = lgx_vk::submit::Submitter::new(&dev).unwrap();
        let (triangles, positions) = (packed(), quantised(1));
        let of = |w: &[u32]| 4 * w.len() as u64;
        for (words, one) in [
            (&triangles, Decode::triangles(0, 3, false, of(&triangles))),
            (&triangles, Decode::triangles(0, 5, true, of(&triangles))),
            (&positions, Decode::positions(0, 2, 12, of(&positions))),
        ] {
            let one = one.unwrap();
            let (src, dst) = (buffer(words.len()), buffer(64));
            // SAFETY: mapped bytes of new buffers, large enough.
            unsafe {
                src.ptr.cast::<u32>().copy_from_nonoverlapping(words.as_ptr(), words.len());
                dst.ptr.write_bytes(0xCD, 256);
            }
            let cmd = submitter.begin().unwrap();
            decoder.record(&dev.raw, cmd.cb, &[Decode { from: src.addr, to: dst.addr, ..one }]);
            submitter.submit_wait(cmd).unwrap();
            let mut want = model::run(words, &one);
            want.resize(64, 0xCDCD_CDCD);
            // SAFETY: the card is done with it.
            assert_eq!(unsafe { dst.ptr.cast::<[u32; 64]>().read() }[..], want[..]);
        }
    }
}

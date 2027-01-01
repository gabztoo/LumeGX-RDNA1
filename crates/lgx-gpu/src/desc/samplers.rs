//! Title samplers: the title's sampler calls write the card's own 16-byte S# into its slot
//! (`lgx_vk::desc::Descriptors::sampler`, card-native): the translated program loads it as it is.
//!
//! Slots (console device table): 0xb0 `CreateSampler(D3D12_SAMPLER_DESC*, handle)` (13 words) and 0x1e8
//! `CreateSamplerX(desc*, handle)` (27 words). The title makes its samplers through 0x1e8 only: 0x1412B9800 calls
//! `device + 488` with the description 0x1412B96B0 builds, for each live entry of its 128-entry sampler table
//! 0x1475B1EE8, into slot `i` of its one shader-visible sampler heap.
//!
//! The 27-word description, as the title fills it in 0x1412B96B0: w0 flags, w1 / w2 mag / min filter (0 point, 1
//! linear, 2 aniso point, 3 aniso linear), w3 mip filter (1 point, 2 linear), w4 Z filter, w5 reduction (0 blend, 1
//! minimum, 2 maximum), w6-w8 address modes (D3D12 numbering), w9 / w10 min / max LOD, w11 / w12 LOD bias (both
//! added), w13 anisotropy, w16 comparison function (1 = never for non-comparison filters), w17-w20 border colour. A
//! sampler is a comparison sampler when its description is one (reduction 0 with a function other than never).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use ash::vk;

use crate::obj::This;

/// A sampler as the console's sampler fields, before it becomes S# words.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Fields {
    /// 0 point, 1 linear, 2 aniso point, 3 aniso linear.
    pub mag: u32,
    pub min: u32,
    /// 0 none, 1 point, 2 linear.
    pub mip: u32,
    /// 0 none, 1 point, 2 linear.
    pub z: u32,
    /// 0 blend, 1 minimum, 2 maximum.
    pub reduction: u32,
    /// D3D12 address modes (1 wrap .. 5 mirror once).
    pub address: [u32; 3],
    pub min_lod: f32,
    pub max_lod: f32,
    pub bias: f32,
    pub anisotropy: u32,
    /// D3D12 comparison function (1 never .. 8 always), 0 for none.
    pub function: u32,
    /// Whether the host sampler is a comparison sampler.
    pub compare: bool,
    pub border: [f32; 4],
}

/// The fields of a D3D12 `D3D12_SAMPLER_DESC` (13 words, P): filter, address U/V/W, bias, anisotropy, comparison,
/// border, min / max LOD.
pub fn fields_of_d3d12(w: &[u32; 13]) -> Fields {
    let f = w[0];
    let aniso = f & 0x40 != 0;
    let xy = |linear: bool| if aniso { 3 } else { u32::from(linear) };
    let reduction = f >> 7 & 3;
    let fl = |i: usize| f32::from_bits(w[i]);
    Fields {
        mag: xy(f & 0x4 != 0),
        min: xy(f & 0x10 != 0),
        mip: if f & 0x1 != 0 || aniso { 2 } else { 1 },
        z: if f & 0x4 != 0 { 2 } else { 1 },
        reduction: match reduction {
            2 => 1,
            3 => 2,
            _ => 0,
        },
        address: [w[1], w[2], w[3]],
        min_lod: fl(11),
        max_lod: fl(12),
        bias: fl(4),
        anisotropy: w[5],
        function: if reduction == 1 { w[6] } else { 0 },
        compare: reduction == 1,
        border: [fl(7), fl(8), fl(9), fl(10)],
    }
}

/// The fields of the console's 27-word description (module doc).
pub fn fields_of_x(w: &[u32; 27]) -> Fields {
    let fl = |i: usize| f32::from_bits(w[i]);
    let reduction = w[5] & 3;
    let compare = reduction == 0 && w[16] > 1;
    Fields {
        mag: w[1] & 3,
        min: w[2] & 3,
        mip: w[3] & 3,
        z: w[4] & 3,
        reduction,
        address: [w[6], w[7], w[8]],
        min_lod: fl(9),
        max_lod: fl(10),
        bias: fl(11) + fl(12),
        anisotropy: w[13],
        function: if compare { w[16] } else { 0 },
        compare,
        border: [fl(17), fl(18), fl(19), fl(20)],
    }
}

/// Counts of the samplers made.
#[derive(Debug, Default, Clone, Copy)]
pub struct SamplerCounts {
    pub made: u64,
    pub hits: u64,
    pub refused: u64,
}

static MADE: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);

pub fn counts() -> SamplerCounts {
    SamplerCounts { made: MADE.load(Ordering::Relaxed), hits: HITS.load(Ordering::Relaxed), refused: REFUSED.load(Ordering::Relaxed) }
}

/// D3D12's address mode that reads the border colour.
const BORDER: u32 = 4;

fn address(m: u32) -> vk::SamplerAddressMode {
    match m {
        2 => vk::SamplerAddressMode::MIRRORED_REPEAT,
        3 => vk::SamplerAddressMode::CLAMP_TO_EDGE,
        BORDER => vk::SamplerAddressMode::CLAMP_TO_BORDER,
        5 => vk::SamplerAddressMode::MIRROR_CLAMP_TO_EDGE,
        _ => vk::SamplerAddressMode::REPEAT,
    }
}

fn filter(f: u32) -> vk::Filter {
    if f & 1 != 0 { vk::Filter::LINEAR } else { vk::Filter::NEAREST }
}

/// Every field of a sampler, to know an equal one by.
fn key(f: &Fields) -> [u32; 18] {
    let [r, g, b, a] = f.border.map(f32::to_bits);
    [
        f.mag, f.min, f.mip, f.z, f.reduction, f.address[0], f.address[1], f.address[2], f.min_lod.to_bits(), f.max_lod.to_bits(),
        f.bias.to_bits(), f.anisotropy, f.function, u32::from(f.compare), r, g, b, a,
    ]
}

/// The least and greatest level a sampler reads. One with no mip filter reads the first alone: a greatest level a
/// quarter above 0 rounds to level 0 and still tells magnified from minified, which one of 0 would not.
fn levels(f: &Fields) -> (f32, f32) {
    let low = f.min_lod.max(0.0);
    let high = f.max_lod.max(low).min(1000.0);
    let first = if low == 0.0 { 0.25 } else { low };
    (low, if f.mip == 0 { high.min(first) } else { high })
}

/// The card's S# of `f` (equal samplers are made once; the title has a table of 128, so the cache needs no limit).
pub fn card_ssharp(f: &Fields) -> Option<[u8; 16]> {
    static CACHE: OnceLock<Mutex<HashMap<[u32; 18], [u8; 16]>>> = OnceLock::new();
    let key = key(f);
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(w) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        HITS.fetch_add(1, Ordering::Relaxed);
        return Some(*w);
    }
    let host = crate::host::vk()?;
    let aniso = (f.mag >= 2 || f.min >= 2) && f.anisotropy > 1;
    let border = match f.border {
        [0.0, 0.0, 0.0, 1.0] => vk::BorderColor::FLOAT_OPAQUE_BLACK,
        [1.0, 1.0, 1.0, 1.0] => vk::BorderColor::FLOAT_OPAQUE_WHITE,
        [0.0, 0.0, 0.0, 0.0] => vk::BorderColor::FLOAT_TRANSPARENT_BLACK,
        _ => {
            if f.address.contains(&BORDER) {
                crate::obj::once!(warn, colour = ?f.border, "lgx: a sampler with a border colour the card has no fixed one for; it reads transparent black there");
            }
            vk::BorderColor::FLOAT_TRANSPARENT_BLACK
        }
    };
    let (min_lod, max_lod) = levels(f);
    let mut reduction = vk::SamplerReductionModeCreateInfo::default().reduction_mode(match f.reduction {
        1 => vk::SamplerReductionMode::MIN,
        2 => vk::SamplerReductionMode::MAX,
        _ => vk::SamplerReductionMode::WEIGHTED_AVERAGE,
    });
    let mut ci = vk::SamplerCreateInfo::default()
        .mag_filter(filter(f.mag))
        .min_filter(filter(f.min))
        .mipmap_mode(if f.mip == 2 { vk::SamplerMipmapMode::LINEAR } else { vk::SamplerMipmapMode::NEAREST })
        .address_mode_u(address(f.address[0]))
        .address_mode_v(address(f.address[1]))
        .address_mode_w(address(f.address[2]))
        .mip_lod_bias(f.bias.clamp(-16.0, 15.99))
        .anisotropy_enable(aniso)
        .max_anisotropy(f.anisotropy.clamp(1, 16) as f32)
        .compare_enable(f.compare)
        .compare_op(vk::CompareOp::from_raw(f.function.saturating_sub(1) as i32))
        .min_lod(min_lod)
        .max_lod(max_lod)
        .border_color(border);
    if f.reduction != 0 {
        ci = ci.push_next(&mut reduction);
    }
    match host.desc.sampler(&ci) {
        Ok(w) => {
            MADE.fetch_add(1, Ordering::Relaxed);
            cache.lock().unwrap_or_else(|e| e.into_inner()).insert(key, w);
            Some(w)
        }
        Err(e) => {
            REFUSED.fetch_add(1, Ordering::Relaxed);
            tracing::warn!("lgx: a sampler was not made: {e}");
            None
        }
    }
}

fn write_handle(handle: u64, words: [u8; 16]) {
    if handle == 0 {
        return;
    }
    // SAFETY: a title sampler handle is the address of a 16-byte slot of one of its sampler heaps.
    unsafe { (handle as *mut [u8; 16]).write_unaligned(words) };
    crate::mem::written(handle, 16);
}

fn answer(f: &Fields, handle: u64) {
    write_handle(handle, card_ssharp(f).unwrap_or([0; 16]));
}

/// Device `CreateSampler(desc, handle)` (0xb0).
pub(crate) extern "system" fn create_sampler(_: This, desc: *const [u32; 13], handle: u64) {
    // SAFETY: the title's description, read during the call.
    match unsafe { desc.as_ref() } {
        Some(w) => answer(&fields_of_d3d12(w), handle),
        None => write_handle(handle, [0; 16]),
    }
}

/// Device `CreateSamplerX(desc, handle)` (0x1e8).
pub(crate) extern "system" fn create_sampler_x(_: This, desc: *const [u32; 27], handle: u64) {
    // SAFETY: the title's description, read during the call.
    match unsafe { desc.as_ref() } {
        Some(w) => answer(&fields_of_x(w), handle),
        None => write_handle(handle, [0; 16]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samplers_of_two_borders_are_two() {
        // (Joined by exclusive or, red with alpha and green with blue, each of these was the same as a black one's.)
        let of = |border: [f32; 4]| key(&Fields { border, ..Default::default() });
        let turned = |x: f32, by: u32| f32::from_bits(x.to_bits().rotate_left(by));
        let black = of([0.0; 4]);
        assert_ne!(black, of([turned(1.0, 7), 0.0, 0.0, 1.0]));
        assert_ne!(black, of([0.0, turned(0.5, 13), 0.5, 0.0]));
        assert_eq!(black, of([0.0; 4]));
    }

    #[test]
    fn no_mip_filter_reads_the_first_level_alone() {
        let of = |mip, min_lod, max_lod| levels(&Fields { mip, min_lod, max_lod, ..Default::default() });
        assert_eq!(of(0, 0.0, 12.0), (0.0, 0.25));
        assert_eq!(of(0, 3.0, 12.0), (3.0, 3.0));
        assert_eq!(of(0, 0.0, 0.0), (0.0, 0.0), "the title's own limit stays");
        for mip in [1, 2] {
            assert_eq!(of(mip, 0.0, 12.0), (0.0, 12.0));
            assert_eq!(of(mip, -1.0, f32::MAX), (0.0, 1000.0));
            assert_eq!(of(mip, 5.0, 2.0), (5.0, 5.0));
        }
    }
}

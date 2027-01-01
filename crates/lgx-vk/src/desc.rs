//! Card-native descriptors: the driver's own descriptor words from `vkGetDescriptorEXT`, with the base set
//! to the title address, written by the title's view-creation calls. Plus the GFX10 → GFX12 buffer FORMAT table the
//! translator uses for raw console V#s.

use crate::mem::{PAGE, Placement, TitleMemory};
use crate::queues::Shared;
use crate::{Device, Error, Result};
use ash::vk;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// What the title's shader reads through a buffer descriptor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BufferKind {
    /// Raw / structured (storage).
    Storage,
    /// Constant buffer.
    Uniform,
}

/// An image as the driver would describe it; keys the T# template cache.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ImageDesc {
    pub view_type: vk::ImageViewType,
    pub format: vk::Format,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mips: u32,
    pub layers: u32,
    pub linear: bool,
    pub storage: bool,
    /// An alpha-only format (DXGI A8) read through a single-channel card format: colour reads 0, alpha the channel.
    pub alpha_only: bool,
}

impl ImageDesc {
    pub fn tex2d(format: vk::Format, width: u32, height: u32, mips: u32, linear: bool) -> ImageDesc {
        ImageDesc { view_type: vk::ImageViewType::TYPE_2D, format, width, height, depth: 1, mips, layers: 1, linear, storage: false, alpha_only: false }
    }
}

/// The view swizzle of `desc`: alpha-only formats read their one channel as alpha and 0 as colour.
pub fn components(desc: &ImageDesc) -> vk::ComponentMapping {
    if desc.alpha_only { ALPHA_ONLY } else { vk::ComponentMapping::default() }
}

/// DXGI A8 through R8: (0, 0, 0, R).
pub const ALPHA_ONLY: vk::ComponentMapping =
    vk::ComponentMapping { r: vk::ComponentSwizzle::ZERO, g: vk::ComponentSwizzle::ZERO, b: vk::ComponentSwizzle::ZERO, a: vk::ComponentSwizzle::R };

/// What the driver writes into the words of a buffer view of one kind beside the address and the size, learnt from its
/// answers to a few questions, so that the other views need no call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BufferWords {
    /// Word 1 above the address (the stride).
    high: u32,
    w3: u32,
    /// Bytes one record of word 2 stands for.
    record: u64,
    /// The sizes it is known for are multiples of this.
    step: u64,
}

/// The views the driver is asked about: (address, bytes). The first is what the rest is worked out from: its size is a
/// multiple of every element there is.
const CASES: [(u64, u64); 12] = [
    (0x45_1234_5600, 3072),
    (0x1_0000, 48),
    (0x40_0000_0030, 96),
    (0x7F_FFF0_0000, 48 << 10),
    (0x7FFF_1234_5670, LARGEST),
    (0x1_2345_6780, 1),
    (0x1_2345_6790, 2),
    (0x40_0000_0040, 4),
    (0x40_0000_0100, 7),
    (0x2_FFFF_FFF0, 20),
    (0x7F_0000_1000, 256),
    (0x10_0000_0000, 65536),
];
const LARGEST: u64 = 48 << 22;

impl BufferWords {
    /// Learns them from `ask` (the driver's words for so many bytes at an address), for sizes that are multiples of
    /// `step` and of an element. `None`: some answer is not what these words would be.
    pub fn learn(step: u64, ask: impl Fn(u64, u64) -> [u8; 16]) -> Option<BufferWords> {
        let ask = |(at, bytes): (u64, u64)| {
            let v = ask(at, bytes);
            [0, 1, 2, 3].map(|k| dword(&v, k))
        };
        let [_, w1, records, w3] = ask(CASES[0]);
        if records == 0 || !CASES[0].1.is_multiple_of(u64::from(records)) {
            return None;
        }
        let record = CASES[0].1 / u64::from(records);
        let words = BufferWords { high: w1 & !0xFFFF, w3, record, step: step.max(record) };
        CASES.iter().all(|&case| words.of(case.0, case.1).is_none_or(|w| w == ask(case))).then_some(words)
    }

    /// The words of a view of `bytes` at `at`; `None` where the driver was not asked about its like.
    pub fn of(&self, at: u64, bytes: u64) -> Option<[u32; 4]> {
        let known = at != 0 && at < 1 << 47 && (1..=LARGEST).contains(&bytes) && bytes.is_multiple_of(self.step);
        known.then(|| [at as u32, self.high | (at >> 32) as u32, (bytes / self.record) as u32, self.w3])
    }
}

/// Buffer formats have numbers below this.
const FORMATS: usize = 128;

type Learnt = OnceLock<Option<BufferWords>>;

/// The view's words, made here if the driver's are known (`learnt`, asked at the first view of the kind), else `ask`ed.
fn buffer_words(learnt: &Learnt, what: std::fmt::Arguments, step: u64, at: u64, bytes: u64, ask: impl Fn(u64, u64) -> [u8; 16]) -> [u8; 16] {
    let words = learnt.get_or_init(|| {
        let words = BufferWords::learn(step, &ask);
        if words.is_none() {
            tracing::warn!("lgx: the driver's words of {what} buffer views do not follow the rule; it is asked for each");
        }
        words
    });
    let Some(w) = words.and_then(|words| words.of(at, bytes)) else { return ask(at, bytes) };
    let mut out = [0; 16];
    for (b, w) in out.chunks_exact_mut(4).zip(w) {
        b.copy_from_slice(&w.to_le_bytes());
    }
    out
}

pub struct Descriptors {
    dev: Arc<Device>,
    /// By [`BufferKind`].
    plain: [Learnt; 2],
    /// By format, then read or stored.
    typed: Box<[[Learnt; 2]]>,
    images: Mutex<HashMap<ImageDesc, [u8; 32]>>,
    pitches: Mutex<HashMap<ImageDesc, u64>>,
}

/// Reads a little-endian dword.
pub fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap())
}

/// A buffer's 32-byte slot: its V# as it is, and behind it one of the same bytes without a stride, for programs that work
/// out byte offsets themselves (the translator's `lean_memory`). The card bounds a scalar load at word 2 times the stride,
/// so the two cannot be one where word 2 counts bytes. No view in, no view out: zeros read 0 in both halves.
pub fn with_plain(v: [u8; 16]) -> [u8; 32] {
    let (w1, count, w3) = (dword(&v, 1), dword(&v, 2), dword(&v, 3));
    let stride = w1 >> 16 & 0x3FFF;
    // (OOB_SELECT 3: word 2 counts bytes already, else elements.)
    let bytes = if w3 >> 28 & 3 == 3 { count } else { count.saturating_mul(stride.max(1)) };
    let mut s = [0; 32];
    s[..16].copy_from_slice(&v);
    if bytes != 0 {
        s[16..20].copy_from_slice(&v[..4]);
        s[20..24].copy_from_slice(&(w1 & !(0x3FFF << 16)).to_le_bytes());
        s[24..28].copy_from_slice(&bytes.to_le_bytes());
        s[28..].copy_from_slice(&(w3 | 3 << 28).to_le_bytes());
    }
    s
}

#[test]
fn the_plain_half_covers_the_same_bytes() {
    let slot = |w: [u32; 4]| {
        let v: Vec<u8> = w.iter().flat_map(|w| w.to_le_bytes()).collect();
        let s = with_plain(v.try_into().unwrap());
        std::array::from_fn::<u32, 8, _>(|i| dword(&s, i))
    };
    // Strided, counted in bytes; the driver's own; typed, counted in elements; empty; more than 32 bits hold.
    assert_eq!(slot([0x1000, 0x45 | 24 << 16, 240, 0x3002_4FAC]), [0x1000, 0x45 | 24 << 16, 240, 0x3002_4FAC, 0x1000, 0x45, 240, 0x3002_4FAC]);
    assert_eq!(slot([0x1000, 0x45, 64, 0x3002_4FAC])[4..], [0x1000, 0x45, 64, 0x3002_4FAC]);
    assert_eq!(slot([0x1000, 0x45 | 4 << 16, 10, 0x1002_4FAC])[4..], [0x1000, 0x45, 40, 0x3002_4FAC]);
    assert_eq!(slot([0; 4]), [0; 8]);
    assert_eq!(slot([0x1000, 0x45 | 4 << 16, 0, 0x1002_4FAC])[4..], [0; 4]);
    assert_eq!(slot([0, 4 << 16, 0x8000_0000, 1 << 28])[6], u32::MAX);
}

/// Sets an image descriptor's base: address >> 8 in word 0 and word 1 bits 7:0 (V `RESULTS-ui.txt`, gfx1201).
pub fn set_image_base(t: &mut [u8], addr: u64) {
    debug_assert_eq!(addr & 0xff, 0, "image base 256-byte aligned");
    let w1 = dword(t, 1);
    t[0..4].copy_from_slice(&((addr >> 8) as u32).to_le_bytes());
    t[4..8].copy_from_slice(&((w1 & !0xff) | ((addr >> 40) as u32 & 0xff)).to_le_bytes());
}

/// Takes BIG_PAGE (word 5 bit 31) out of a GFX10 image descriptor. The driver sets it where an image is whole blocks of
/// 64 KiB in card memory: the card then takes its pages for 64 KiB in one piece. A template is made over card memory, but
/// the title's bytes mostly lie in RAM, in pages of 4 KiB, where a card must not be told so (RADV took its use out for
/// that reason). An RX 5700 XT hangs in the first draw that reads such an image.
pub fn small_pages(t: &mut [u8], card: Option<crate::card::Generation>) {
    use crate::card::Generation as G;
    if matches!(card, Some(G::Gfx10_1 | G::Gfx10_3)) {
        t[23] &= 0x7f;
    }
}

/// Sets a 2D linear image descriptor's row pitch, in texels: word 4 bits 13:0 (the DEPTH field, pitch - 1 for a 1D or
/// 2D non-array image, a multiple of 256 bytes; the field from driver T#s of 3D images;
/// the pitch use, `tests/linear.rs`).
pub fn set_linear_pitch(t: &mut [u8], pitch: u32) {
    let w4 = dword(t, 4);
    t[16..20].copy_from_slice(&((w4 & !0x3FFF) | (pitch - 1) & 0x3FFF).to_le_bytes());
}

/// An image descriptor's base address.
pub fn image_base(t: &[u8]) -> u64 {
    ((dword(t, 0) as u64) | (((dword(t, 1) & 0xff) as u64) << 32)) << 8
}

impl Descriptors {
    pub fn new(dev: &Arc<Device>) -> Descriptors {
        let typed = (0..FORMATS).map(|_| Default::default()).collect();
        Descriptors { dev: dev.clone(), plain: Default::default(), typed, images: Mutex::new(HashMap::new()), pitches: Mutex::new(HashMap::new()) }
    }

    fn get(&self, info: &vk::DescriptorGetInfoEXT, out: &mut [u8]) {
        unsafe { self.dev.db.get_descriptor(info, out) };
    }

    /// A buffer V# over `[addr, addr + range)` (raw/structured or constant).
    pub fn buffer(&self, addr: u64, range: u64, kind: BufferKind) -> [u8; 16] {
        // (Whole words only: what the driver makes of other sizes is not known.)
        buffer_words(&self.plain[kind as usize], format_args!("{kind:?}"), 4, addr, range, |at, bytes| self.driver_buffer(at, bytes, kind))
    }

    /// The driver's own words of [`Self::buffer`].
    pub fn driver_buffer(&self, addr: u64, range: u64, kind: BufferKind) -> [u8; 16] {
        let ai = vk::DescriptorAddressInfoEXT::default().address(addr).range(range);
        let (ty, data) = match kind {
            BufferKind::Storage => (vk::DescriptorType::STORAGE_BUFFER, vk::DescriptorDataEXT { p_storage_buffer: &ai }),
            BufferKind::Uniform => (vk::DescriptorType::UNIFORM_BUFFER, vk::DescriptorDataEXT { p_uniform_buffer: &ai }),
        };
        let mut out = [0u8; 16];
        self.get(&vk::DescriptorGetInfoEXT::default().ty(ty).data(data), &mut out);
        out
    }

    /// A structured buffer V# (D3D StructuredBuffer, or a CBV read by idxen loads): `elements` of `stride` bytes.
    /// Stride in word 1 bits 16-29, NUM_RECORDS in elements and OOB_SELECT 1 (word 3 bits 28-29, index check only),
    /// so an index >= `elements` reads 0, scalar loads stay inside `stride * elements` bytes and raw offen loads read
    /// past the first element (OOB_SELECT 0 drops offen offsets >= stride) (card tests `tests/vsharp.rs`). The
    /// driver's own V# (stride 0, bytes, OOB_SELECT 3) does not bound idxen loads at all.
    pub fn structured(&self, addr: u64, stride: u32, elements: u32, kind: BufferKind) -> [u8; 16] {
        let mut v = self.buffer(addr, u64::from(stride) * u64::from(elements.max(1)), kind);
        let w1 = dword(&v, 1) & !(0x3FFF << 16) | (stride & 0x3FFF) << 16;
        let w3 = dword(&v, 3) & !(3 << 28) | 1 << 28;
        v[4..8].copy_from_slice(&w1.to_le_bytes());
        v[8..12].copy_from_slice(&elements.to_le_bytes());
        v[12..16].copy_from_slice(&w3.to_le_bytes());
        v
    }

    /// A structured or constant view for programs the driver compiles (the SPIR-V route). Where it cannot show that
    /// all lanes use the same descriptor it reads memory itself: from the address in words 0 and 1 (without the
    /// stride) plus the offset, or offset 0 unless the offset is below word 2 (its machine code). So word 2 counts
    /// bytes here, and OOB_SELECT is 3 (offsets against bytes) for the card's own raw loads. A constant view has no
    /// stride, which bounds scalar loads too; with one they are bounded `stride` times too far out.
    pub fn in_bytes(&self, addr: u64, stride: u32, bytes: u64, kind: BufferKind) -> [u8; 16] {
        let mut v = self.buffer(addr, bytes, kind);
        let w1 = dword(&v, 1) & !(0x3FFF << 16) | (stride & 0x3FFF) << 16;
        let w3 = dword(&v, 3) | 3 << 28;
        v[4..8].copy_from_slice(&w1.to_le_bytes());
        v[8..12].copy_from_slice(&(bytes.min(u64::from(u32::MAX)) as u32).to_le_bytes());
        v[12..16].copy_from_slice(&w3.to_le_bytes());
        v
    }

    /// A typed (texel) buffer V#: `format` per element, its records checked by index (OOB_SELECT 0 or 1: the only modes
    /// a typed access may use on GFX12, `lgx_isa::typed`).
    pub fn texel(&self, addr: u64, range: u64, format: vk::Format, storage: bool) -> [u8; 16] {
        let ask = |at, bytes| self.driver_texel(at, bytes, format, storage);
        match usize::try_from(format.as_raw()).ok().and_then(|f| self.typed.get(f)) {
            Some(learnt) => buffer_words(&learnt[usize::from(storage)], format_args!("{format:?}"), 1, addr, range, ask),
            None => ask(addr, range),
        }
    }

    /// The driver's own words of [`Self::texel`].
    pub fn driver_texel(&self, addr: u64, range: u64, format: vk::Format, storage: bool) -> [u8; 16] {
        let ai = vk::DescriptorAddressInfoEXT::default().address(addr).range(range).format(format);
        let (ty, data) = if storage {
            (vk::DescriptorType::STORAGE_TEXEL_BUFFER, vk::DescriptorDataEXT { p_storage_texel_buffer: &ai })
        } else {
            (vk::DescriptorType::UNIFORM_TEXEL_BUFFER, vk::DescriptorDataEXT { p_uniform_texel_buffer: &ai })
        };
        let mut out = [0u8; 16];
        self.get(&vk::DescriptorGetInfoEXT::default().ty(ty).data(data), &mut out);
        let w3 = dword(&out, 3);
        if w3 >> 28 & 3 > 1 {
            out[12..16].copy_from_slice(&(w3 & !(3 << 28) | 1 << 28).to_le_bytes());
        }
        out
    }

    /// The T# of an existing image view (a card image).
    pub fn image_of_view(&self, view: vk::ImageView, storage: bool) -> [u8; 32] {
        let ii = vk::DescriptorImageInfo::default().image_view(view).image_layout(vk::ImageLayout::GENERAL);
        let (ty, data) = if storage {
            (vk::DescriptorType::STORAGE_IMAGE, vk::DescriptorDataEXT { p_storage_image: &ii })
        } else {
            (vk::DescriptorType::SAMPLED_IMAGE, vk::DescriptorDataEXT { p_sampled_image: &ii })
        };
        let mut out = [0u8; 32];
        self.get(&vk::DescriptorGetInfoEXT::default().ty(ty).data(data), &mut out);
        out
    }

    /// A T# for an image of `desc` whose memory starts at `addr` (256-byte aligned): the driver's template for that
    /// image description (cached), base patched.
    pub fn image(&self, desc: &ImageDesc, addr: u64) -> Result<[u8; 32]> {
        let cached = self.images.lock().unwrap().get(desc).copied();
        let mut t = match cached {
            Some(t) => t,
            None => {
                let mut t = self.image_template(desc)?;
                small_pages(&mut t, self.dev.caps.card.generation);
                self.images.lock().unwrap().insert(*desc, t);
                t
            }
        };
        set_image_base(&mut t, addr);
        Ok(t)
    }

    /// The row pitch in bytes the driver gives mip 0 of a linear image of `desc` (cached): a T# from [`Self::image`]
    /// reads rows this far apart, so title memory can be read in place only where its pitch is the same.
    pub fn linear_row_pitch(&self, desc: &ImageDesc) -> Result<u64> {
        let key = ImageDesc { linear: true, ..*desc };
        if let Some(&p) = self.pitches.lock().unwrap().get(&key) {
            return Ok(p);
        }
        let d = &self.dev.raw;
        let usage = if desc.storage { vk::ImageUsageFlags::STORAGE } else { vk::ImageUsageFlags::SAMPLED };
        // SAFETY: a throwaway image, destroyed before return; no memory is bound (the layout query needs none).
        let pitch = unsafe {
            let img = d.create_image(
                &vk::ImageCreateInfo::default()
                    .image_type(vk::ImageType::TYPE_2D)
                    .format(desc.format)
                    .extent(vk::Extent3D { width: desc.width, height: desc.height, depth: 1 })
                    .mip_levels(1)
                    .array_layers(1)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(vk::ImageTiling::LINEAR)
                    .usage(usage)
                    .shared(),
                None,
            )?;
            let l = d.get_image_subresource_layout(img, vk::ImageSubresource { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, array_layer: 0 });
            d.destroy_image(img, None);
            l.row_pitch
        };
        self.pitches.lock().unwrap().insert(key, pitch);
        Ok(pitch)
    }

    fn image_template(&self, desc: &ImageDesc) -> Result<[u8; 32]> {
        let usage_storage = desc.storage && !desc.alpha_only;
        let desc = &ImageDesc { storage: usage_storage, ..*desc };
        let d = &self.dev.raw;
        let (ty, flags) = match desc.view_type {
            vk::ImageViewType::TYPE_1D | vk::ImageViewType::TYPE_1D_ARRAY => (vk::ImageType::TYPE_1D, vk::ImageCreateFlags::empty()),
            vk::ImageViewType::TYPE_3D => (vk::ImageType::TYPE_3D, vk::ImageCreateFlags::empty()),
            vk::ImageViewType::CUBE | vk::ImageViewType::CUBE_ARRAY => (vk::ImageType::TYPE_2D, vk::ImageCreateFlags::CUBE_COMPATIBLE),
            _ => (vk::ImageType::TYPE_2D, vk::ImageCreateFlags::empty()),
        };
        let usage = if desc.storage { vk::ImageUsageFlags::STORAGE } else { vk::ImageUsageFlags::SAMPLED };
        unsafe {
            let img = d.create_image(
                &vk::ImageCreateInfo::default()
                    .flags(flags)
                    .image_type(ty)
                    .format(desc.format)
                    .extent(vk::Extent3D { width: desc.width, height: desc.height, depth: desc.depth })
                    .mip_levels(desc.mips)
                    .array_layers(desc.layers)
                    .samples(vk::SampleCountFlags::TYPE_1)
                    .tiling(if desc.linear { vk::ImageTiling::LINEAR } else { vk::ImageTiling::OPTIMAL })
                    .usage(usage)
                    .shared(),
                None,
            )?;
            let req = d.get_image_memory_requirements(img);
            let mt = self.dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(Error::NoMemoryType)?;
            let mem = crate::ledger::allocate(d, &self.dev.mem_props, &vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(mt), crate::ledger::Owner::Other)?;
            d.bind_image_memory(img, mem, 0)?;
            let aspect = vk::ImageAspectFlags::COLOR;
            let view = d.create_image_view(
                &vk::ImageViewCreateInfo::default().image(img).view_type(desc.view_type).format(desc.format).components(components(desc)).subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: aspect,
                    base_mip_level: 0,
                    level_count: desc.mips,
                    base_array_layer: 0,
                    layer_count: desc.layers,
                }),
                None,
            )?;
            let t = self.image_of_view(view, desc.storage);
            d.destroy_image_view(view, None);
            d.destroy_image(img, None);
            crate::ledger::free(d, mem);
            Ok(t)
        }
    }

    /// An S#. The sampler object is released at once: the S# words are self-contained for the standard border
    /// colours (custom border colours are not offered).
    pub fn sampler(&self, ci: &vk::SamplerCreateInfo) -> Result<[u8; 16]> {
        let s = unsafe { self.dev.raw.create_sampler(ci, None)? };
        let mut out = [0u8; 16];
        self.get(&vk::DescriptorGetInfoEXT::default().ty(vk::DescriptorType::SAMPLER).data(vk::DescriptorDataEXT { p_sampler: &s }), &mut out);
        unsafe { self.dev.raw.destroy_sampler(s, None) };
        Ok(out)
    }

    /// The GFX12 buffer FORMAT the driver writes for `format` (word 3 bits 18:12).
    pub fn gfx12_format(&self, format: vk::Format) -> u32 {
        (dword(&self.driver_texel(0x40_0000_0000, 256, format, false), 3) >> 12) & 0x7f
    }
}

/// Vulkan format of each GFX10 buffer format number (numbering of `larp_shader::lgx::formats::format`); None where
/// Vulkan has no such format.
pub fn gfx10_vulkan(n: u32) -> Option<vk::Format> {
    use vk::Format as F;
    const R8: [F; 6] = [F::R8_UNORM, F::R8_SNORM, F::R8_USCALED, F::R8_SSCALED, F::R8_UINT, F::R8_SINT];
    const R16: [F; 7] = [F::R16_UNORM, F::R16_SNORM, F::R16_USCALED, F::R16_SSCALED, F::R16_UINT, F::R16_SINT, F::R16_SFLOAT];
    const RG8: [F; 6] = [F::R8G8_UNORM, F::R8G8_SNORM, F::R8G8_USCALED, F::R8G8_SSCALED, F::R8G8_UINT, F::R8G8_SINT];
    const R32: [F; 3] = [F::R32_UINT, F::R32_SINT, F::R32_SFLOAT];
    const RG16: [F; 7] = [F::R16G16_UNORM, F::R16G16_SNORM, F::R16G16_USCALED, F::R16G16_SSCALED, F::R16G16_UINT, F::R16G16_SINT, F::R16G16_SFLOAT];
    const A2: [F; 6] = [
        F::A2B10G10R10_UNORM_PACK32,
        F::A2B10G10R10_SNORM_PACK32,
        F::A2B10G10R10_USCALED_PACK32,
        F::A2B10G10R10_SSCALED_PACK32,
        F::A2B10G10R10_UINT_PACK32,
        F::A2B10G10R10_SINT_PACK32,
    ];
    const RGBA8: [F; 6] = [F::R8G8B8A8_UNORM, F::R8G8B8A8_SNORM, F::R8G8B8A8_USCALED, F::R8G8B8A8_SSCALED, F::R8G8B8A8_UINT, F::R8G8B8A8_SINT];
    const RG32: [F; 3] = [F::R32G32_UINT, F::R32G32_SINT, F::R32G32_SFLOAT];
    const RGBA16: [F; 7] = [
        F::R16G16B16A16_UNORM,
        F::R16G16B16A16_SNORM,
        F::R16G16B16A16_USCALED,
        F::R16G16B16A16_SSCALED,
        F::R16G16B16A16_UINT,
        F::R16G16B16A16_SINT,
        F::R16G16B16A16_SFLOAT,
    ];
    const RGB32: [F; 3] = [F::R32G32B32_UINT, F::R32G32B32_SINT, F::R32G32B32_SFLOAT];
    const RGBA32: [F; 3] = [F::R32G32B32A32_UINT, F::R32G32B32A32_SINT, F::R32G32B32A32_SFLOAT];
    let n = n as usize;
    Some(match n {
        1..=6 => R8[n - 1],
        7..=13 => R16[n - 7],
        14..=19 => RG8[n - 14],
        20..=22 => R32[n - 20],
        23..=29 => RG16[n - 23],
        36 => F::B10G11R11_UFLOAT_PACK32,
        50..=55 => A2[n - 50],
        56..=61 => RGBA8[n - 56],
        62..=64 => RG32[n - 62],
        65..=71 => RGBA16[n - 65],
        72..=74 => RGB32[n - 72],
        75..=77 => RGBA32[n - 75],
        _ => return None,
    })
}

/// GFX11/GFX12 numbering of a GFX10 buffer format, by the rule that GFX11 dropped the non-float 10_11_11 and 11_11_10
/// formats and the scaled 10_10_10_2 ones (checked against every entry Vulkan has). 0 (invalid) for the dropped ones.
pub fn gfx10_to_gfx12_rule(n: u32) -> u32 {
    match n {
        0..=29 => n,
        36 => 30,
        43 => 31,
        44 => 32,
        45 => 33,
        48 => 34,
        49 => 35,
        50..=77 => n - 14,
        _ => 0,
    }
}

/// Fixed GPU (and CPU) address of the format table: the same in every run, so translated code that embeds it can be
/// cached on disk.
pub const FORMAT_TABLE_VA: u64 = 0x7F_FFF0_0000;

/// The 128-entry table: GFX10 buffer format number → GFX12 number, at [`FORMAT_TABLE_VA`] (host RAM, identity).
pub struct FormatTable {
    pub values: [u32; 128],
    pub addr: u64,
}

impl FormatTable {
    /// The values: from the driver's own descriptors where Vulkan has the format, else by rule.
    pub fn values(desc: &Descriptors) -> [u32; 128] {
        let mut v = [0u32; 128];
        for (n, e) in v.iter_mut().enumerate() {
            *e = match gfx10_vulkan(n as u32) {
                Some(f) => match desc.gfx12_format(f) {
                    0 => gfx10_to_gfx12_rule(n as u32),
                    g => g,
                },
                None => gfx10_to_gfx12_rule(n as u32),
            };
        }
        v
    }

    /// Places the zero page the translator sends null reads to ([`lgx_isa::frame::ZERO_PAGE_VA`]): zeroed host RAM
    /// (stores through a null descriptor are dropped by the translator), the card's view at the same address (once per process).
    pub fn place_zero_page(mem: &TitleMemory) -> Result<()> {
        Self::place_ram(mem, lgx_isa::frame::ZERO_PAGE_VA, u64::from(lgx_isa::frame::ZERO_PAGE_LEN))
    }

    /// Zeroed host RAM at `at`, the card's view at the same address (64 KiB pages).
    pub fn place_ram(mem: &TitleMemory, at: u64, len: u64) -> Result<()> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let p = unsafe { VirtualAlloc(at as *const std::ffi::c_void, len as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        if p as u64 != at {
            return Err(Error::Mem(format!("VA {at:#x} not free")));
        }
        mem.reserve(at, len, Placement::Host)?;
        mem.commit(at, len)?;
        Ok(())
    }

    /// Places the table at [`FORMAT_TABLE_VA`] through `mem` (once per process).
    pub fn place(desc: &Descriptors, mem: &TitleMemory) -> Result<FormatTable> {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let values = Self::values(desc);
        let at = FORMAT_TABLE_VA;
        let p = unsafe { VirtualAlloc(at as *const std::ffi::c_void, PAGE as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        if p as u64 != at {
            return Err(Error::Mem(format!("format table VA {at:#x} not free")));
        }
        let table = FormatTable { values, addr: at };
        unsafe { table.write_to(p.cast()) };
        mem.reserve(at, PAGE, Placement::Host)?;
        mem.commit(at, PAGE)?;
        Ok(table)
    }

    /// Writes the table at `dst` (e.g. into title memory below 4 GiB when the translator wants a 32-bit address).
    ///
    /// # Safety
    /// `dst` must be valid for 512 bytes of writes.
    pub unsafe fn write_to(&self, dst: *mut u8) {
        unsafe { std::ptr::copy_nonoverlapping(self.values.as_ptr().cast::<u8>(), dst, 512) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A driver that writes elements of `element` bytes with word 3 `w3`.
    fn driver(element: u64, w3: u32) -> impl Fn(u64, u64) -> [u8; 16] {
        move |at, bytes| {
            let mut v = [0; 16];
            v[..8].copy_from_slice(&(at | (element & 0x3FFF) << 48).to_le_bytes());
            v[8..12].copy_from_slice(&((bytes / element) as u32).to_le_bytes());
            v[12..].copy_from_slice(&w3.to_le_bytes());
            v
        }
    }

    /// The words of a 1920 x 1088 video plane as the RX 5700 XT's driver made them (its size is whole 64 KiB).
    #[test]
    fn an_image_of_title_memory_is_not_in_big_pages() {
        use crate::card::Generation as G;
        let words = [0x4e20_7200u32, 0xc010_0000, 0x810f_c1df, 0x9000_0204, 0, 0x8040_0000, 0x400, 0];
        let given: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        for (card, word) in [(Some(G::Gfx10_1), 0x0040_0000), (Some(G::Gfx10_3), 0x0040_0000), (Some(G::Gfx12), words[5]), (None, words[5])] {
            let mut t = given.clone();
            small_pages(&mut t, card);
            assert_eq!(dword(&t, 5), word, "{card:?}");
            assert_eq!((&t[..20], &t[24..]), (&given[..20], &given[24..]));
        }
    }

    #[test]
    fn a_drivers_words_are_learnt_from_a_few_and_right_for_others() {
        for element in [1, 2, 4, 8, 12, 16] {
            let ask = driver(element, 0x1002_AFAC);
            let words = BufferWords::learn(1, &ask).unwrap();
            for (at, n) in [(0x12_3456_7890, 1), (0x7FFF_FFFF_0000, 12345), (0x40_0000_0000, 1 << 20)] {
                let w = words.of(at, n * element).unwrap();
                assert_eq!(w, [0, 1, 2, 3].map(|k| dword(&ask(at, n * element), k)), "{element} bytes, {n} at {at:#x}");
            }
            for (at, bytes) in [(0, 48), (1 << 47, 48), (0x1000, 0), (0x1000, LARGEST + 48)] {
                assert_eq!(words.of(at, bytes), None, "not asked about: {bytes} at {at:#x}");
            }
            assert_eq!(words.of(0x1000, 48 * element + 1).is_some(), element == 1);
        }
        assert_eq!(BufferWords::learn(4, driver(1, 7)).unwrap().of(0x1000, 6), None, "whole words only");
    }

    /// Where a driver does anything else its words are asked for: sizes rounded up, a bit that follows the address or the
    /// size, no such view.
    #[test]
    fn a_driver_with_another_rule_is_not_imitated() {
        let plain = driver(1, 0x3002_4FAC);
        let with = |k: usize, bit: u32, when: fn(u64, u64) -> bool| {
            let plain = &plain;
            move |at, bytes| {
                let mut v = plain(at, bytes);
                let w = dword(&v, k) | if when(at, bytes) { bit } else { 0 };
                v[4 * k..4 * k + 4].copy_from_slice(&w.to_le_bytes());
                v
            }
        };
        assert!(BufferWords::learn(1, |at, bytes: u64| plain(at, bytes.next_multiple_of(4))).is_none());
        assert!(BufferWords::learn(4, |at, bytes: u64| plain(at, bytes.next_multiple_of(4))).is_some(), "the same for whole words");
        assert!(BufferWords::learn(4, with(3, 1 << 25, |at, _| at >> 40 != 0)).is_none());
        assert!(BufferWords::learn(4, with(1, 1 << 30, |_, bytes| bytes >= 1 << 20)).is_none());
        assert!(BufferWords::learn(1, |_, _| [0; 16]).is_none());
    }
}

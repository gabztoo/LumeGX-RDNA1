//! Card images for title textures: every title texture is a card image in VRAM (optimal tiling), its
//! views made from it, so what the card writes (targets, storage) and what it samples agree. Texture bytes the title
//! writes from the CPU (in the console's swizzled layout at the texture's address) go up into the image: the console
//! layout is detiled on the CPU (`larp_formats::texture`) into a staging buffer, and the copy is recorded in the next
//! submission's prologue ([`record_uploads`]). Layouts the library does not know are
//! counted ([`Counter::UnsupportedSwizzle`]) and left unwritten.
//!
//! Images stay in the GENERAL layout for their life (one transition from UNDEFINED in the prologue that first sees
//! them): barriers are memory barriers only (`crate::rec::barrier`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;
use lgx_vk::queues::Shared;
use super::depth_draw;
use super::staging::Staging;
use super::view_formats;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

use crate::counters::{Counter, bump};
use crate::mem::target_pool;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The card format of a DXGI format (typeless as its first member; the console's 24-bit depth as 32-bit float depth:
/// the card has no D24).
/// DXGI_FORMAT_A8_UNORM: [`CARD_A8`] where the card draws to it ([`alpha_images`]), for a draw has to store its alpha there.
/// Else, and where a texture is read in place or written by programs, R8 read through the [`lgx_vk::desc::ALPHA_ONLY`]
/// swizzle.
pub const A8_UNORM: u32 = 65;
pub const CARD_A8: vk::Format = vk::Format::A8_UNORM_KHR;

/// Whether the card draws to, blends in, reads and copies images of one channel that is alpha.
pub fn alpha_images() -> bool {
    use vk::FormatFeatureFlags as Has;
    static CAN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    crate::host::vk().is_some_and(|host| {
        *CAN.get_or_init(|| {
            // SAFETY: a query of the device's own card.
            let has = unsafe { host.dev.instance.get_physical_device_format_properties(host.dev.pd, CARD_A8) }.optimal_tiling_features;
            let can = has.contains(Has::COLOR_ATTACHMENT_BLEND | Has::SAMPLED_IMAGE_FILTER_LINEAR | Has::TRANSFER_SRC | Has::TRANSFER_DST);
            tracing::info!(can, "lgx tex: targets of alpha alone store a draw's alpha");
            can
        })
    })
}

/// The card format a draw's target of title format `f` has.
pub fn target_format(f: u32) -> vk::Format {
    if f == A8_UNORM && alpha_images() { CARD_A8 } else { vk_format(f) }
}

pub fn vk_format(dxgi: u32) -> vk::Format {
    use vk::Format as F;
    match dxgi {
        1 | 2 => F::R32G32B32A32_SFLOAT,
        3 => F::R32G32B32A32_UINT,
        4 => F::R32G32B32A32_SINT,
        5 | 6 => F::R32G32B32_SFLOAT,
        7 => F::R32G32B32_UINT,
        8 => F::R32G32B32_SINT,
        9 | 10 => F::R16G16B16A16_SFLOAT,
        11 => F::R16G16B16A16_UNORM,
        12 => F::R16G16B16A16_UINT,
        13 => F::R16G16B16A16_SNORM,
        14 => F::R16G16B16A16_SINT,
        15 | 16 => F::R32G32_SFLOAT,
        17 => F::R32G32_UINT,
        18 => F::R32G32_SINT,
        19 | 20 | 21 | 22 => F::D32_SFLOAT_S8_UINT,
        23 | 24 => F::A2B10G10R10_UNORM_PACK32,
        25 => F::A2B10G10R10_UINT_PACK32,
        26 => F::B10G11R11_UFLOAT_PACK32,
        27 | 28 => F::R8G8B8A8_UNORM,
        29 => F::R8G8B8A8_SRGB,
        30 => F::R8G8B8A8_UINT,
        31 => F::R8G8B8A8_SNORM,
        32 => F::R8G8B8A8_SINT,
        33 | 34 => F::R16G16_SFLOAT,
        35 => F::R16G16_UNORM,
        36 => F::R16G16_UINT,
        37 => F::R16G16_SNORM,
        38 => F::R16G16_SINT,
        39 | 41 => F::R32_SFLOAT,
        40 => F::D32_SFLOAT,
        42 => F::R32_UINT,
        43 => F::R32_SINT,
        44 | 45 | 46 | 47 => F::D32_SFLOAT_S8_UINT,
        // The console's own 16-bit depth with stencil, which the card has: a program's 16-bit steps written to it are
        // exactly what a draw's depth is compared with.
        118 | 119 | 120 => F::D16_UNORM_S8_UINT,
        48 | 49 => F::R8G8_UNORM,
        50 => F::R8G8_UINT,
        51 => F::R8G8_SNORM,
        52 => F::R8G8_SINT,
        53 | 54 => F::R16_SFLOAT,
        55 => F::D16_UNORM,
        56 => F::R16_UNORM,
        57 => F::R16_UINT,
        58 => F::R16_SNORM,
        59 => F::R16_SINT,
        60 | 61 | 65 => F::R8_UNORM,
        62 => F::R8_UINT,
        63 => F::R8_SNORM,
        64 => F::R8_SINT,
        67 => F::E5B9G9R9_UFLOAT_PACK32,
        70 | 71 => F::BC1_RGBA_UNORM_BLOCK,
        72 => F::BC1_RGBA_SRGB_BLOCK,
        73 | 74 => F::BC2_UNORM_BLOCK,
        75 => F::BC2_SRGB_BLOCK,
        76 | 77 => F::BC3_UNORM_BLOCK,
        78 => F::BC3_SRGB_BLOCK,
        79 | 80 => F::BC4_UNORM_BLOCK,
        81 => F::BC4_SNORM_BLOCK,
        82 | 83 => F::BC5_UNORM_BLOCK,
        84 => F::BC5_SNORM_BLOCK,
        85 => F::R5G6B5_UNORM_PACK16,
        86 => F::A1R5G5B5_UNORM_PACK16,
        87 | 90 => F::B8G8R8A8_UNORM,
        88 | 92 => F::B8G8R8A8_UNORM,
        91 | 93 => F::B8G8R8A8_SRGB,
        94 | 95 => F::BC6H_UFLOAT_BLOCK,
        96 => F::BC6H_SFLOAT_BLOCK,
        97 | 98 => F::BC7_UNORM_BLOCK,
        99 => F::BC7_SRGB_BLOCK,
        115 => F::B4G4R4A4_UNORM_PACK16,
        _ => F::UNDEFINED,
    }
}

/// The card format of title texture `desc`. A depth texture that shaders read too is typeless in its description
/// (`tex_build_resource_desc` 0x140C4B030 turns 55 into 53, 40 into 39, 20 into 19): its depth flag tells it from a
/// colour texture of the same family. It is a depth image, for its depth views and its sampled views both.
pub fn image_format(desc: &D3D12_RESOURCE_DESC) -> vk::Format {
    match desc.Format.0 as u32 {
        39 | 41 if desc.Flags.0 & ALLOW_DEPTH_STENCIL != 0 => vk::Format::D32_SFLOAT,
        53 | 56 if desc.Flags.0 & ALLOW_DEPTH_STENCIL != 0 => vk::Format::D16_UNORM,
        // (The card stores to none of these from a program.)
        f if desc.Flags.0 & ALLOW_UNORDERED_ACCESS == 0 => target_format(f),
        f => vk_format(f),
    }
}

pub fn is_depth(f: vk::Format) -> bool {
    matches!(f, vk::Format::D32_SFLOAT | vk::Format::D32_SFLOAT_S8_UINT | vk::Format::D16_UNORM | vk::Format::D16_UNORM_S8_UINT)
}

fn aspect_of(f: vk::Format) -> vk::ImageAspectFlags {
    match f {
        vk::Format::D32_SFLOAT_S8_UINT | vk::Format::D16_UNORM_S8_UINT => vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL,
        vk::Format::D32_SFLOAT | vk::Format::D16_UNORM => vk::ImageAspectFlags::DEPTH,
        _ => vk::ImageAspectFlags::COLOR,
    }
}

const TEXTURE_1D: i32 = 2;
const TEXTURE_3D: i32 = 4;
const ALLOW_RENDER_TARGET: i32 = 1;
const ALLOW_DEPTH_STENCIL: i32 = 2;
const ALLOW_UNORDERED_ACCESS: i32 = 4;

/// What a view of a card image names.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ViewKey {
    pub format: vk::Format,
    pub view_type: vk::ImageViewType,
    pub mip: u32,
    pub mips: u32,
    pub layer: u32,
    pub layers: u32,
    /// Depth formats: the depth aspect only (a sampled depth view).
    pub depth_only: bool,
    /// The stencil plane, of a format that has one.
    pub stencil: bool,
}

/// D3D's stencil views (22, 47, 120) have the stencil in green, where the title's shaders read it; Vulkan's have it in
/// red (left there too).
const STENCIL_IN_GREEN: vk::ComponentMapping =
    vk::ComponentMapping { r: vk::ComponentSwizzle::R, g: vk::ComponentSwizzle::R, b: vk::ComponentSwizzle::ZERO, a: vk::ComponentSwizzle::ONE };

/// Where an image's memory is.
enum Seat {
    /// Its own place in card memory (`crate::mem::heap`).
    Own(crate::mem::heap::Place),
    /// In the memory of the title's render-target pool ([`target_pool`]), where another image overlaps it (true) or none
    /// does.
    Pool(Arc<target_pool::Pool>, bool),
}

/// A title texture's card image.
pub struct CardImage {
    pub image: vk::Image,
    /// Its memory. None yet for one of the title's render-target pool before its first use ([`target_pool`]).
    seat: OnceLock<Seat>,
    needs: vk::MemoryRequirements,
    /// There was no memory for it at its first use.
    refused: std::sync::atomic::AtomicBool,
    pub format: vk::Format,
    pub extent: vk::Extent3D,
    pub mips: u32,
    pub layers: u32,
    pub ty: vk::ImageType,
    pub desc: D3D12_RESOURCE_DESC,
    pub storage: bool,
    /// Made for views in the formats of its list alone ([`view_formats`]).
    listed: bool,
    /// Made for views in its own format alone, a float target ([`view_formats::short`]).
    short: bool,
    /// A depth image that cannot be copied into, so that the card keeps it compressed: such copies are drawn
    /// ([`depth_draw`]).
    pub kept: bool,
    /// Of a depth texture that programs also write ([`super::twins`]).
    pub twins: Option<super::twins::Twins>,
    views: Mutex<HashMap<ViewKey, vk::ImageView>>,
    /// The card's words of its views, sampled or (true) stored to, so that the driver is asked once for each.
    words: Mutex<HashMap<(ViewKey, bool), [u8; 32]>>,
    /// Made, not yet moved out of UNDEFINED by a prologue.
    fresh: std::sync::atomic::AtomicBool,
    /// Its title bytes changed since its last upload, and it waits in the dirty list.
    dirty: std::sync::atomic::AtomicBool,
    /// The bytes changed since its last upload, as offsets from its title address (`lo >= hi`: none).
    touched: Mutex<(u64, u64)>,
    /// Its views read its title bytes in place ([`linear_in_place`]): nothing to upload.
    in_place: std::sync::atomic::AtomicBool,
    /// The title locked it for reading ([`crate::rec::home`]); and its last lock was one.
    cpu_reads: std::sync::atomic::AtomicBool,
    read_lock: std::sync::atomic::AtomicBool,
    /// Where the title's CPU reads it, if it asked for an address ([`crate::rec::home::view`]).
    pub(crate) cpu_view: OnceLock<crate::rec::home::View>,
    /// Made for placed views and held for the run, maybe not tracked at its address: staged while its pages are
    /// readable.
    pub held: std::sync::atomic::AtomicBool,
    /// Bytes of its card memory: its T#s name addresses in `[T# base, T# base + card_bytes)`.
    pub card_bytes: u64,
}

// SAFETY: Vulkan handles; the view cache is locked.
unsafe impl Send for CardImage {}
// SAFETY: as above.
unsafe impl Sync for CardImage {}

/// Counts for the caption and the logs.
#[derive(Default)]
pub struct ImageCounts {
    pub made: AtomicU64,
    pub refused: AtomicU64,
    pub uploads: AtomicU64,
    pub upload_bytes: AtomicU64,
}

pub fn counts() -> &'static ImageCounts {
    static C: OnceLock<ImageCounts> = OnceLock::new();
    C.get_or_init(ImageCounts::default)
}

/// How a card image is made.
#[derive(Clone, Copy)]
struct Make {
    /// Its layout, zeros and uploads are this module's, not the stream's.
    legacy: bool,
    /// With the list of its view formats.
    listed: bool,
    /// Float targets for views in their own format alone.
    floats: bool,
    /// Depth images not to be copied into, where that can be.
    kept: bool,
    /// Without memory until the first use.
    late: bool,
}

impl Make {
    /// As the switches say.
    fn now(legacy: bool) -> Make {
        Make { legacy, listed: view_formats::on(), floats: view_formats::floats_on(), kept: depth_draw::on(), late: false }
    }
}

impl CardImage {
    /// A card image for title texture `desc`.
    pub fn new(desc: &D3D12_RESOURCE_DESC) -> Result<Arc<CardImage>, String> {
        Self::make(desc, Make::now(true))
    }

    /// As [`CardImage::new`], with the list of its view formats whatever the switch says.
    #[cfg(test)]
    pub fn listed(desc: &D3D12_RESOURCE_DESC) -> Result<Arc<CardImage>, String> {
        Self::make(desc, Make { listed: true, floats: false, ..Make::now(true) })
    }

    /// As [`CardImage::listed`], a float target for its own format alone.
    #[cfg(test)]
    pub fn of_floats(desc: &D3D12_RESOURCE_DESC) -> Result<Arc<CardImage>, String> {
        Self::make(desc, Make { listed: true, floats: true, ..Make::now(true) })
    }

    /// As [`CardImage::new`], with `LGX_DEPTH_KEPT` as `kept` whatever the switch says.
    pub fn depth(desc: &D3D12_RESOURCE_DESC, kept: bool) -> Result<Arc<CardImage>, String> {
        Self::make(desc, Make { kept, ..Make::now(true) })
    }

    /// A card image for a streamed texture (`crate::stream`): as [`CardImage::new`], but its first transition out
    /// of UNDEFINED and its uploads are the stream's own (`stream::record`), not this module's prologue lists.
    pub fn streamed(desc: &D3D12_RESOURCE_DESC) -> Result<Arc<CardImage>, String> {
        Self::make(desc, Make::now(false))
    }

    /// As [`CardImage::new`], without memory until its first use ([`CardImage::ready`]).
    pub fn late(desc: &D3D12_RESOURCE_DESC) -> Result<Arc<CardImage>, String> {
        Self::make(desc, Make { late: true, ..Make::now(true) })
    }

    fn make(desc: &D3D12_RESOURCE_DESC, how: Make) -> Result<Arc<CardImage>, String> {
        let legacy = how.legacy;
        let host = crate::host::vk().ok_or("no card")?;
        let d = &host.dev.raw;
        let format = image_format(desc);
        if format == vk::Format::UNDEFINED {
            counts().refused.fetch_add(1, Ordering::Relaxed);
            return Err(format!("format {} has no card format", desc.Format.0));
        }
        let ty = match desc.Dimension.0 {
            TEXTURE_1D => vk::ImageType::TYPE_1D,
            TEXTURE_3D => vk::ImageType::TYPE_3D,
            _ => vk::ImageType::TYPE_2D,
        };
        let depth = is_depth(format);
        let twins = if legacy && depth && desc.Flags.0 & ALLOW_UNORDERED_ACCESS != 0 { super::twins::Twins::new(desc, format) } else { None };
        let storage = desc.Flags.0 & ALLOW_UNORDERED_ACCESS != 0 && !depth && !is_block(format);
        let kept = how.kept
            && legacy
            && depth
            && ty == vk::ImageType::TYPE_2D
            && desc.Flags.0 & ALLOW_DEPTH_STENCIL != 0
            && desc.SampleDesc.Count <= 1
            && depth_draw::ready(host, format);
        let mut usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_SRC;
        if !kept {
            usage |= vk::ImageUsageFlags::TRANSFER_DST;
        }
        if desc.Flags.0 & ALLOW_RENDER_TARGET != 0 && !is_block(format) {
            usage |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
        }
        if desc.Flags.0 & ALLOW_DEPTH_STENCIL != 0 || depth {
            usage |= vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        }
        if storage {
            usage |= vk::ImageUsageFlags::STORAGE;
        }
        let layers = if ty == vk::ImageType::TYPE_3D { 1 } else { u32::from(desc.DepthOrArraySize.max(1)) };
        let extent = vk::Extent3D {
            width: (desc.Width as u32).max(1),
            height: if ty == vk::ImageType::TYPE_1D { 1 } else { desc.Height.max(1) },
            depth: if ty == vk::ImageType::TYPE_3D { u32::from(desc.DepthOrArraySize.max(1)) } else { 1 },
        };
        let full = 32 - extent.width.max(extent.height).max(extent.depth).leading_zeros();
        let mips = if desc.MipLevels == 0 { full } else { u32::from(desc.MipLevels).min(full) };
        // Views in the formats of its list ([`view_formats`]), or, without the switch, in any.
        // SAFETY: a query of the device's own card.
        let features = || unsafe { host.dev.instance.get_physical_device_format_properties(host.dev.pd, format) }.optimal_tiling_features;
        let short = how.floats && view_formats::short(desc, usage, features);
        let creation: Option<(vk::ImageCreateFlags, &'static [vk::Format])> = if short {
            Some((vk::ImageCreateFlags::empty(), &[]))
        } else if how.listed {
            let creation = view_formats::creation(format, usage, features());
            if creation.is_none() {
                crate::obj::once!(warn, ?format, ?usage, "lgx tex: an image the card cannot use so in its own format; made without a list of view formats");
            }
            creation
        } else {
            None
        };
        let listed = creation.is_some();
        let (mut flags, formats) = creation.unwrap_or_else(|| {
            let any = vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE;
            (if is_block(format) { any | vk::ImageCreateFlags::BLOCK_TEXEL_VIEW_COMPATIBLE } else { any }, &[])
        });
        if ty == vk::ImageType::TYPE_2D && layers >= 6 && extent.width == extent.height {
            flags |= vk::ImageCreateFlags::CUBE_COMPATIBLE;
        }
        if ty == vk::ImageType::TYPE_3D {
            flags |= vk::ImageCreateFlags::TYPE_2D_ARRAY_COMPATIBLE;
        }
        let samples = vk::SampleCountFlags::from_raw(desc.SampleDesc.Count.clamp(1, 8).next_power_of_two());
        if samples != vk::SampleCountFlags::TYPE_1 {
            crate::obj::once!(info, ?samples, ?format, ?extent, ?usage, flags = desc.Flags.0, "lgx tex: an image with several samples (the first)");
        }
        let mut list = vk::ImageFormatListCreateInfo::default().view_formats(formats);
        let mut ci = vk::ImageCreateInfo::default()
            .flags(flags)
            .image_type(ty)
            .format(format)
            .extent(extent)
            .mip_levels(mips)
            .array_layers(layers)
            .samples(samples)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .shared();
        if !formats.is_empty() {
            ci = ci.push_next(&mut list);
        }
        // SAFETY: a valid description; the image and memory are owned by the result.
        unsafe {
            let image = d.create_image(&ci, None).map_err(|e| e.to_string())?;
            let req = d.get_image_memory_requirements(image);
            let seat = OnceLock::new();
            if !how.late {
                let target = legacy && (depth || desc.Flags.0 & (ALLOW_RENDER_TARGET | ALLOW_DEPTH_STENCIL | ALLOW_UNORDERED_ACCESS) != 0);
                let Some(place) = crate::mem::heap::place(&host.dev, &req, target) else {
                    d.destroy_image(image, None);
                    counts().refused.fetch_add(1, Ordering::Relaxed);
                    return Err("no card or host memory for the image".into());
                };
                if let Err(e) = d.bind_image_memory(image, place.memory, place.offset) {
                    d.destroy_image(image, None);
                    crate::mem::heap::give(d, place);
                    return Err(e.to_string());
                }
                LIVE_IMAGES.fetch_add(1, Ordering::Relaxed);
                LIVE_IMAGE_BYTES.fetch_add(req.size, Ordering::Relaxed);
                if place.spilled {
                    crate::mem::heap::tell_spilled(&ci, req.size);
                }
                let _ = seat.set(Seat::Own(place));
            }
            counts().made.fetch_add(1, Ordering::Relaxed);
            // (Not what the card draws into: those are never the title's bytes.)
            if legacy && desc.Flags.0 & (ALLOW_RENDER_TARGET | ALLOW_DEPTH_STENCIL | ALLOW_UNORDERED_ACCESS) == 0 && let Some(console) = console_layout(desc) {
                console.planes.iter().for_each(|p| super::tilings::note(false, &p.layout.desc, p.layout.size));
            }
            crate::mem::report::start();
            let img = Arc::new(CardImage {
                image,
                seat,
                needs: req,
                refused: false.into(),
                format,
                extent,
                mips,
                layers,
                ty,
                desc: *desc,
                storage,
                listed,
                short,
                kept,
                twins,
                views: Mutex::default(),
                words: Mutex::default(),
                fresh: legacy.into(),
                dirty: false.into(),
                touched: Mutex::new(NONE_TOUCHED),
                in_place: false.into(),
                cpu_reads: false.into(),
                cpu_view: OnceLock::new(),
                read_lock: false.into(),
                held: false.into(),
                card_bytes: req.size,
            });
            if legacy && !how.late {
                lock(&uploads()).fresh.push(img.clone());
            }
            Ok(img)
        }
    }

    pub fn has_memory(&self) -> bool {
        self.seat.get().is_some()
    }

    /// Whether it has memory, which one of the title's render-target pool gets here: its first use. Before anything is
    /// made or recorded that names it.
    pub fn ready(self: &Arc<Self>) -> bool {
        self.has_memory() || (!self.refused.load(Ordering::Acquire) && target_pool::seat(self))
    }

    /// Gives it memory of its own. For [`target_pool`], under its lock.
    pub(crate) fn take_own(self: &Arc<Self>) -> bool {
        let Some(host) = crate::host::vk() else { return false };
        // (What is of the pool is drawn into or written by programs.)
        let place = crate::mem::heap::place(&host.dev, &self.needs, true);
        // SAFETY: memory of the image's own requirements, for an image that has none (its lock is held).
        let bound = place.is_some_and(|p| unsafe { host.dev.raw.bind_image_memory(self.image, p.memory, p.offset) }.is_ok());
        let Some(place) = place.filter(|_| bound) else {
            if let Some(p) = place {
                crate::mem::heap::give(&host.dev.raw, p);
            }
            self.refused();
            return false;
        };
        LIVE_IMAGES.fetch_add(1, Ordering::Relaxed);
        LIVE_IMAGE_BYTES.fetch_add(self.card_bytes, Ordering::Relaxed);
        self.seated(Seat::Own(place), true);
        true
    }

    /// Places it at `offset` in `pool`, where another image overlaps it (`shares`) or none does. For [`target_pool`],
    /// under its lock.
    pub(crate) fn sit(self: &Arc<Self>, pool: &Arc<target_pool::Pool>, offset: u64, shares: bool) {
        let Some(host) = crate::host::vk() else { return };
        // SAFETY: the place is as large and aligned as the image asks; it has no memory yet (its lock is held).
        if unsafe { host.dev.raw.bind_image_memory(self.image, pool.memory(), offset) }.is_err() {
            self.refused();
            return;
        }
        LIVE_IMAGES.fetch_add(1, Ordering::Relaxed);
        // (One that shares its memory comes into its layout when its life starts, not ahead of the next submission.)
        self.fresh.store(!shares, Ordering::Release);
        self.seated(Seat::Pool(pool.clone(), shares), !shares);
    }

    fn refused(&self) {
        self.refused.store(true, Ordering::Release);
        counts().refused.fetch_add(1, Ordering::Relaxed);
        crate::obj::once!(warn, bytes = self.card_bytes, "lgx: no memory for a texture of the render-target pool at its first use; its views read zero");
    }

    /// (The prologue hears of it first: once another thread sees the seat it may record with the image and submit.)
    fn seated(self: &Arc<Self>, seat: Seat, prologue: bool) {
        if prologue {
            lock(uploads()).fresh.push(self.clone());
        }
        let _ = self.seat.set(seat);
    }

    /// Whether another image overlaps it in memory: it holds what it is given only from a start of its life
    /// (`crate::rec::starts`) to the next start of the other.
    pub fn shares_memory(&self) -> bool {
        matches!(self.seat.get(), Some(Seat::Pool(_, true)))
    }

    #[cfg(test)]
    pub(crate) fn pool_memory(&self) -> Option<std::sync::Weak<target_pool::Pool>> {
        match self.seat.get() {
            Some(Seat::Pool(p, _)) => Some(Arc::downgrade(p)),
            _ => None,
        }
    }

    /// The card addresses of the pool it lies in, start and length.
    pub(crate) fn pool_span(&self) -> Option<(u64, u64)> {
        match self.seat.get() {
            Some(Seat::Pool(p, _)) => Some((p.base, p.size)),
            _ => None,
        }
    }

    /// Whether its views read its title bytes, not the image.
    pub fn is_read_in_place(&self) -> bool {
        self.in_place.load(Ordering::Acquire)
    }

    pub fn is_read_by_cpu(&self) -> bool {
        self.cpu_reads.load(Ordering::Acquire)
    }

    pub fn set_read_by_cpu(&self) {
        self.cpu_reads.store(true, Ordering::Release);
    }

    /// The title locks it, to read or not.
    pub fn locked(&self, to_read: bool) {
        self.read_lock.store(to_read, Ordering::Release);
        if to_read {
            self.set_read_by_cpu();
        }
    }

    /// Whether the lock being undone was one to read: nothing was written.
    pub fn was_locked_to_read(&self) -> bool {
        self.read_lock.load(Ordering::Acquire)
    }

    /// Whether its memory is the host's, the card's budget being spent.
    pub fn spilled(&self) -> bool {
        matches!(self.seat.get(), Some(Seat::Own(p)) if p.spilled)
    }

    pub fn aspect(&self) -> vk::ImageAspectFlags {
        aspect_of(self.format)
    }

    fn whole(&self) -> vk::ImageSubresourceRange {
        vk::ImageSubresourceRange { aspect_mask: self.aspect(), base_mip_level: 0, level_count: self.mips, base_array_layer: 0, layer_count: self.layers }
    }

    /// The default view type of the image.
    pub fn view_type(&self) -> vk::ImageViewType {
        match self.ty {
            vk::ImageType::TYPE_1D if self.layers > 1 => vk::ImageViewType::TYPE_1D_ARRAY,
            vk::ImageType::TYPE_1D => vk::ImageViewType::TYPE_1D,
            vk::ImageType::TYPE_3D => vk::ImageViewType::TYPE_3D,
            _ if self.layers > 1 => vk::ImageViewType::TYPE_2D_ARRAY,
            _ => vk::ImageViewType::TYPE_2D,
        }
    }

    /// Slices a view of type `view_type` can name at `mip`: a 3D texture's depth slices where a target view names them.
    pub fn slices(&self, view_type: vk::ImageViewType, mip: u32) -> u32 {
        let of_3d = self.ty == vk::ImageType::TYPE_3D && view_type != vk::ImageViewType::TYPE_3D;
        if of_3d { (self.extent.depth >> mip).max(1) } else { self.layers }
    }

    /// A view (made once per key).
    pub fn view(&self, k: ViewKey) -> Option<vk::ImageView> {
        if let Some(&v) = lock(&self.views).get(&k) {
            return Some(v);
        }
        let host = crate::host::vk()?;
        let mip = k.mip.min(self.mips - 1);
        let slices = self.slices(k.view_type, mip);
        let layer = k.layer.min(slices - 1);
        let mut aspect = self.aspect();
        if k.depth_only && aspect.contains(vk::ImageAspectFlags::DEPTH) {
            aspect = vk::ImageAspectFlags::DEPTH;
        }
        let stencil = k.stencil && self.aspect().contains(vk::ImageAspectFlags::STENCIL);
        if stencil {
            aspect = vk::ImageAspectFlags::STENCIL;
        }
        let format = if k.format == vk::Format::UNDEFINED || is_depth(self.format) || self.format == CARD_A8 { self.format } else { k.format };
        if self.short && format != self.format {
            view_formats::asked(&self.desc, self.format, format);
            return None;
        }
        if !view_formats::allows(self.format, format) {
            view_formats::outside(self.format, format, self.listed);
            if self.listed {
                return None;
            }
        }
        let range = vk::ImageSubresourceRange {
            aspect_mask: aspect,
            base_mip_level: mip,
            level_count: k.mips.clamp(1, self.mips - mip),
            base_array_layer: layer,
            layer_count: k.layers.clamp(1, slices - layer),
        };
        // A sampled view of an A8 texture: its one channel is alpha (the swizzle allows sampling only).
        let alpha_only = self.desc.Format.0 as u32 == A8_UNORM && k.depth_only && format == vk::Format::R8_UNORM;
        let usage = if alpha_only || stencil { vk::ImageUsageFlags::SAMPLED } else { self.view_usage(format, k.depth_only) };
        let components = if alpha_only {
            lgx_vk::desc::ALPHA_ONLY
        } else if stencil {
            STENCIL_IN_GREEN
        } else {
            vk::ComponentMapping::default()
        };
        let mut usage = vk::ImageViewUsageCreateInfo::default().usage(usage);
        let ci = vk::ImageViewCreateInfo::default().image(self.image).view_type(k.view_type).format(format).components(components).subresource_range(range).push_next(&mut usage);
        // SAFETY: a view of a live image owned by self.
        match unsafe { host.dev.raw.create_image_view(&ci, None) } {
            Ok(v) => {
                lock(&self.views).insert(k, v);
                Some(v)
            }
            Err(e) => {
                crate::obj::once!(warn, "lgx tex: an image view was not made: {e}");
                None
            }
        }
    }

    /// The card's words of the view `k` (T#), to sample or to store to; made and asked for once.
    pub fn words(&self, k: ViewKey, storage: bool) -> Option<[u8; 32]> {
        if let Some(&w) = lock(&self.words).get(&(k, storage)) {
            return Some(w);
        }
        let view = self.view(k)?;
        let w = crate::host::vk()?.desc.image_of_view(view, storage);
        lock(&self.words).insert((k, storage), w);
        Some(w)
    }

    #[cfg(test)]
    pub fn words_kept(&self) -> usize {
        lock(&self.words).len()
    }

    fn view_usage(&self, format: vk::Format, depth_only: bool) -> vk::ImageUsageFlags {
        let mut u = vk::ImageUsageFlags::SAMPLED;
        let f = self.desc.Flags.0;
        if is_depth(self.format) && !depth_only {
            u |= vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        } else if f & ALLOW_RENDER_TARGET != 0 && !is_block(format) && !is_depth(format) {
            u |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
        }
        if self.storage && !matches!(format, vk::Format::R8G8B8A8_SRGB | vk::Format::B8G8R8A8_SRGB | vk::Format::BC1_RGBA_SRGB_BLOCK) {
            u |= vk::ImageUsageFlags::STORAGE;
        }
        u
    }

    /// The default view of the whole image in `format` (UNDEFINED: its own).
    pub fn whole_view(&self, format: vk::Format, depth_only: bool) -> Option<vk::ImageView> {
        self.view(ViewKey { format, view_type: self.view_type(), mip: 0, mips: self.mips, layer: 0, layers: self.layers, depth_only, stencil: false })
    }

    /// Records zeros into a new image the card writes, with a barrier due after: its memory is another image's old
    /// one, and D3D12's starts as zeros. Programs read such images before their writer ran (its pipeline still being
    /// made, or not at all), and a grid of light lists full of
    /// anything costs seconds a frame. (Block-compressed images cannot be cleared; one whose bytes are not there yet
    /// is counted.)
    fn zero(&self, d: &ash::Device, cb: vk::CommandBuffer) -> bool {
        let depth = is_depth(self.format);
        if is_block(self.format) {
            UNFILLED.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        if self.kept {
            return self.zero_depth(d, cb);
        }
        let whole = [self.whole()];
        // SAFETY: a recording command buffer, outside a pass; the image is in GENERAL.
        unsafe {
            if depth {
                d.cmd_clear_depth_stencil_image(cb, self.image, vk::ImageLayout::GENERAL, &vk::ClearDepthStencilValue::default(), &whole);
            } else {
                d.cmd_clear_color_image(cb, self.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue::default(), &whole);
            }
        }
        true
    }

    /// The zeros of a depth image that cannot be cleared outside a pass: a pass that begins with them for each mip, of all
    /// its slices at once (AMD's driver has fast clears for nothing less).
    fn zero_depth(&self, d: &ash::Device, cb: vk::CommandBuffer) -> bool {
        let view_type = if self.layers > 1 { vk::ImageViewType::TYPE_2D_ARRAY } else { vk::ImageViewType::TYPE_2D };
        let mut done = false;
        for mip in 0..self.mips {
            let key = ViewKey { format: vk::Format::UNDEFINED, view_type, mip, mips: 1, layer: 0, layers: self.layers, depth_only: false, stencil: false };
            // (No view: said by `view`.)
            let Some(raw) = self.view(key) else { continue };
            let clear = crate::desc::views::Clear {
                view: crate::rec::pass::View { raw, image: self.image },
                extent: vk::Extent2D { width: (self.extent.width >> mip).max(1), height: (self.extent.height >> mip).max(1) },
                layers: self.layers,
                value: vk::ClearValue::default(),
                planes: self.aspect(),
                of: self.aspect(),
            };
            clear.alone(d, cb, None);
            done = true;
        }
        done
    }

    /// Whether a discard of the image has to leave zeros ([`discard_needs_zeros`]; always, without `LGX_DISCARD_NEED=1`).
    pub fn discard_zeroes(&self) -> bool {
        static NEED: OnceLock<bool> = OnceLock::new();
        !*NEED.get_or_init(|| larp_core::switch::on(DISCARD_NEED)) || discard_needs_zeros(self.desc.Format.0, self.mips, self.layers) && !self.over_half_the_picture()
    }

    /// Whether both sides are over half of the picture the title presents. Of the kinds of [`discard_needs_zeros`] with
    /// R11G11B10_FLOAT or RGBA16_FLOAT texels, only those of half the render size or less are read unwritten, and the
    /// title never renders larger than it presents.
    fn over_half_the_picture(&self) -> bool {
        let [w, h] = [&PICTURE[0], &PICTURE[1]].map(|p| p.load(Ordering::Relaxed));
        matches!(self.desc.Format.0, 10 | 26) && over_half([self.extent.width, self.extent.height], [w, h])
    }

    /// Records zeros into the part of a colour image the title said it no longer needs (a barrier that discards),
    /// with a barrier due before and after. On the console such a surface reads as cleared; here texels its next
    /// writer leaves out would show the last frame's.
    pub fn discard(&self, cb: vk::CommandBuffer, part: &super::twins::Part) -> bool {
        let Some(host) = crate::host::vk() else { return false };
        if is_block(self.format) || is_depth(self.format) || part.mips.is_empty() || part.layers.is_empty() || !part.planes.contains(&0) {
            return false;
        }
        let r = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: part.mips.start,
            level_count: part.mips.len() as u32,
            base_array_layer: part.layers.start,
            layer_count: part.layers.len() as u32,
        };
        // SAFETY: a recording command buffer, outside a pass; the image is in GENERAL.
        unsafe { host.dev.raw.cmd_clear_color_image(cb, self.image, vk::ImageLayout::GENERAL, &vk::ClearColorValue::default(), &[r]) };
        crate::rec::trail::note_other(cb, "discard (image)", ash::vk::Handle::as_raw(self.image), 0);
        true
    }
}

#[track_caller]
pub(crate) fn full_barrier(d: &ash::Device, cb: vk::CommandBuffer) {
    lgx_vk::submit::barrier(
        d,
        cb,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_WRITE,
        vk::PipelineStageFlags2::ALL_COMMANDS,
        vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
    );
}

/// `1`: discarded images are zeroed only where a program may read texels its writers left out.
const DISCARD_NEED: &str = "LGX_DISCARD_NEED";

/// The sides of the picture the title last presented; 0 before the first.
static PICTURE: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

/// The title presents a picture of these sides.
pub(crate) fn presents(width: u32, height: u32) {
    PICTURE[0].store(width, Ordering::Relaxed);
    PICTURE[1].store(height, Ordering::Relaxed);
}

/// Whether both `sides` are over half of `picture`'s, by more than a rounding up to 16 texels. `picture` 0: not known.
fn over_half(sides: [u32; 2], picture: [u32; 2]) -> bool {
    std::iter::zip(sides, picture).all(|(s, p)| p != 0 && s > p.div_ceil(2) + 16)
}

/// Whether programs read texels of such an image that nothing wrote since its discard. Four kinds of the title's
/// discards need zeros (half size R11G11B10_FLOAT, half size RGBA16_FLOAT with 4 mips, full size R8G8_UNORM). Sizes
/// are left out here, so that it holds at any resolution: about nine in ten need none. Formats not in that tally are
/// zeroed.
fn discard_needs_zeros(dxgi: i32, mips: u32, layers: u32) -> bool {
    match dxgi {
        26 | 49 => mips == 1,
        10 => (2..=5).contains(&mips),
        2 | 3 | 13 | 16 | 17 | 24 | 28 | 29 | 31 | 34 | 35 | 41 | 42 | 51 | 54 | 56 | 57 | 61 | 62 | 86 | 87 | 115 => !matches!(layers, 1 | 6),
        _ => true,
    }
}

fn is_block(f: vk::Format) -> bool {
    (vk::Format::BC1_RGB_UNORM_BLOCK.as_raw()..=vk::Format::BC7_SRGB_BLOCK.as_raw()).contains(&f.as_raw())
}

/// Card images alive and their card bytes (made, not yet let go).
pub static LIVE_IMAGES: AtomicU64 = AtomicU64::new(0);
pub static LIVE_IMAGE_BYTES: AtomicU64 = AtomicU64::new(0);

impl Drop for CardImage {
    fn drop(&mut self) {
        let views: Vec<_> = lock(&self.views).drain().map(|(_, v)| v).collect();
        let (image, seat) = (self.image, self.seat.take());
        if let Some(view) = self.cpu_view.take() {
            crate::mem::retire::retire(crate::mem::retire::Thing::Run(Box::new(move |_: &ash::Device| drop(view))));
        }
        if seat.is_some() {
            LIVE_IMAGES.fetch_sub(1, Ordering::Relaxed);
        }
        // Destroyed once the card is past the work submitted so far (the title keeps a resource alive until the
        // lists using it have run; our own sweeps drop only images no descriptor names).
        crate::mem::retire::retire(match seat {
            Some(Seat::Own(place)) => {
                LIVE_IMAGE_BYTES.fetch_sub(self.card_bytes, Ordering::Relaxed);
                crate::mem::retire::Thing::Image { image, place: Some(place), views, bytes: self.card_bytes }
            }
            Some(Seat::Pool(pool, _)) => crate::mem::retire::Thing::Run(Box::new(move |d: &ash::Device| {
                // SAFETY: the card is past every use of the image; the memory goes with the last image in it, after it.
                unsafe {
                    views.into_iter().for_each(|v| d.destroy_image_view(v, None));
                    d.destroy_image(image, None);
                }
                drop(pool);
            })),
            // (Never used.)
            None => crate::mem::retire::Thing::Image { image, place: None, views, bytes: 0 },
        });
    }
}

/// Staged uploads and images waiting for their first prologue.
#[derive(Default)]
pub struct Uploads {
    fresh: Vec<Arc<CardImage>>,
    /// Memory of the render-target pool to be zeroed, ahead of the first images in it.
    pools: Vec<Arc<target_pool::Pool>>,
    /// Images to detile and upload at the next prologue, with their title address and what first asked.
    dirty: Vec<(Arc<CardImage>, u64, Source)>,
    staged: Vec<(Arc<CardImage>, Staging, Vec<vk::BufferImageCopy>)>,
    /// Images the card untiles itself at the next prologue ([`super::untile`]), with their title address.
    tiled: Vec<(Arc<CardImage>, u64, Source)>,
    /// Counts the images put in `dirty`; the count when the last one a submission has to wait for came
    /// ([`Source::awaited`]); and the count the stager has dealt with.
    marked: u64,
    wanted: u64,
    done: u64,
}

impl Uploads {
    fn mark(&mut self, img: Arc<CardImage>, va: u64, src: Source) {
        self.dirty.push((img, va, src));
        self.marked += 1;
        if src.awaited() {
            self.wanted = self.marked;
        }
    }
}

// SAFETY: Vulkan handles and mapped host buffers, used under the lock.
unsafe impl Send for Uploads {}

fn uploads() -> &'static Mutex<Uploads> {
    static U: OnceLock<Mutex<Uploads>> = OnceLock::new();
    U.get_or_init(Mutex::default)
}

/// `pool` is new: the next prologue zeroes it.
pub(crate) fn zero_first(pool: Arc<target_pool::Pool>) {
    lock(uploads()).pools.push(pool);
}

/// What a recorded prologue uses. The images too: the title may have released one since, and let go here it would be
/// destroyed at the points submitted so far, with this prologue not among them.
#[derive(Default)]
pub struct Held {
    pub staging: Vec<Staging>,
    images: Vec<Arc<CardImage>>,
    pools: Vec<Arc<target_pool::Pool>>,
}

impl Held {
    pub fn is_empty(&self) -> bool {
        self.staging.is_empty() && self.images.is_empty() && self.pools.is_empty()
    }
}

/// Records the pending image work into a prologue: fresh images into GENERAL, staged copies, a barrier after. The
/// staging buffers and images to hold until the prologue completes.
pub fn record_uploads(d: &ash::Device, cb: vk::CommandBuffer) -> Option<Held> {
    let mut u = lock(uploads());
    if u.fresh.is_empty() && u.staged.is_empty() && u.tiled.is_empty() && u.pools.is_empty() {
        return None;
    }
    // Out of the lock before any image is let go: the last reference to an image the title released may be here.
    let (fresh, staged, tiled) = (std::mem::take(&mut u.fresh), std::mem::take(&mut u.staged), std::mem::take(&mut u.tiled));
    let pools = std::mem::take(&mut u.pools);
    drop(u);
    let (mut pieces, untiled, whole) = tiled_pieces(tiled);
    if !pools.is_empty() {
        pools.iter().for_each(|p| p.zero(d, cb));
        crate::rec::trail::note_other(cb, "zeros into the memory targets share (count)", pools.len() as u64, 0);
        full_barrier(d, cb);
    }
    if !fresh.is_empty() {
        crate::rec::trail::note_other(cb, "new images (count)", fresh.len() as u64, 0);
    }
    // All their layouts in one barrier call, then all the zeros.
    let new: Vec<_> = fresh.iter().filter(|img| img.fresh.swap(false, Ordering::AcqRel)).collect();
    lgx_vk::submit::new_images(d, cb, new.iter().map(|img| (img.image, img.aspect())));
    let filled: HashSet<_> =
        staged.iter().filter(|(img, _, regions)| regions.len() as u32 >= img.mips * img.layers).map(|s| s.0.image).chain(whole).collect();
    let mut zeroed = false;
    for img in new.into_iter().filter(|img| !filled.contains(&img.image)) {
        zeroed |= img.zero(d, cb);
    }
    let mut held = Held { images: fresh, pools, ..Default::default() };
    // Ahead of the copies: the zeros, and what earlier submissions still do with the images.
    if zeroed || !staged.is_empty() || !pieces.is_empty() {
        full_barrier(d, cb);
    }
    let mut copied = HashSet::new();
    for (img, buf, regions) in staged {
        // Two copies of one image land in their order.
        if !copied.insert(img.image) {
            full_barrier(d, cb);
            copied.clear();
            copied.insert(img.image);
        }
        // SAFETY: a recording command buffer; the buffer holds the regions; the image is in GENERAL.
        unsafe { d.cmd_copy_buffer_to_image(cb, buf.buffer, img.image, vk::ImageLayout::GENERAL, &regions) };
        crate::rec::trail::note_other(cb, "upload (image, regions)", ash::vk::Handle::as_raw(img.image), regions.len() as u64);
        held.staging.push(buf);
        held.images.push(img);
    }
    if let Some(untiler) = super::untile::untiler().filter(|_| !pieces.is_empty()) {
        // What the title's memory holds now is newer than anything staged.
        if !copied.is_empty() {
            full_barrier(d, cb);
        }
        super::untile::record(untiler, cb, untiled.len() as u64, &mut pieces);
        crate::rec::trail::note_other(cb, "untiled on the card (images, pieces)", untiled.len() as u64, pieces.len() as u64);
    }
    held.images.extend(untiled);
    full_barrier(d, cb);
    Some(held)
}

/// What the card is to untile of the images waiting for it: the pieces, the images they go to, and those of them that
/// are filled whole.
fn tiled_pieces(tiled: Vec<(Arc<CardImage>, u64, Source)>) -> (Vec<lgx_vk::untile::Piece>, Vec<Arc<CardImage>>, Vec<vk::Image>) {
    let (mut pieces, mut images, mut whole) = (Vec::new(), Vec::new(), Vec::new());
    for (img, va, src) in tiled {
        // Cleared before the card is told to read: a write announced from here on marks it again.
        img.dirty.store(false, Ordering::Release);
        let (lo, hi) = std::mem::replace(&mut *lock(&img.touched), NONE_TOUCHED);
        // Nothing can read an image held here alone; one the title let go may have another's bytes at its address.
        if Arc::strong_count(&img) == 1 || !stands_at(&img, va) {
            GONE.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let Some(console) = console_layout(&img.desc) else { continue };
        let layout = &console.planes[0].layout;
        let subs = touched_subresources(layout, img.mips, img.layers, lo, hi);
        let all = subs.len() as u32 >= img.mips * img.layers;
        let aspect = if is_depth(img.format) { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        let Some(of_image) = super::untile::pieces(layout, va, img.image, img.extent, aspect, &super::untile::runs(subs)) else {
            refused("not for the card's untiling", &img.desc);
            continue;
        };
        let bytes = of_image.iter().map(|p| p.place.bytes()).sum();
        let c = &BY_SOURCE[src as usize];
        c.staged.fetch_add(1, Ordering::Relaxed);
        c.bytes.fetch_add(bytes, Ordering::Relaxed);
        counts().uploads.fetch_add(1, Ordering::Relaxed);
        counts().upload_bytes.fetch_add(bytes, Ordering::Relaxed);
        pieces.extend(of_image);
        if all {
            whole.push(img.image);
        }
        images.push(img);
    }
    report_uploads();
    (pieces, images, whole)
}

/// Whether the card can untile `img` from its title bytes at `va` when the next prologue runs.
fn untiled_by_card(img: &CardImage, va: u64, console: &larp_formats::texture::Texture) -> bool {
    super::untile::on()
        && console.planes.len() == 1
        && super::untile::reads(&console.planes[0].layout)
        && crate::mem::title().permanent(va, console.size)
        && super::untile::untiler().is_some()
        && img.desc.SampleDesc.Count <= 1
}

/// Whether a linear texture is a plane of a video: one channel of a byte, and as high as pictures are (KB: Bink planes Y
/// R8 3840x2160 pitch 3840, cR/cB R8 1920x1080 pitch 2048, written by the CPU decoder). The title says when it has written
/// one ([`Source::Video`]), so it is copied to a card image once a picture: read where it is, in RAM, a small one took an
/// RX 5700 XT 0.5 ms a draw. (One that programs may write is no such plane: their writes nobody tells of.)
fn video_plane(desc: &D3D12_RESOURCE_DESC) -> bool {
    const R8_UNORM: i32 = 61;
    const UNORDERED: i32 = 0x4;
    desc.Flags.0 & UNORDERED == 0 && desc.Format.0 == R8_UNORM && desc.Width >= 256 && desc.Height >= 256 && !desc.Height.is_power_of_two()
}

/// A T# that reads a linear 2D title texture where it is, in title memory at `va` (card address = title address):
/// textures the title rewrites in place with no word of it (the glyph cache) are then current on the card with no
/// copy. Not for the planes of videos ([`video_plane`]). `None` (the caller copies into a card image) unless the texture is linear, one mip, one slice, 256-byte
/// aligned, on the card, with a console pitch the T# can carry (the driver's, or a multiple of 256 bytes).
pub fn linear_in_place(va: u64, desc: &D3D12_RESOURCE_DESC, view_format: u32, storage: bool) -> Option<[u8; 32]> {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    // Render and depth targets are drawn into card images: their views read those.
    if desc.Flags.0 & 0x3 != 0 || !storage && video_plane(desc) {
        return None;
    }
    let row_major = desc.Layout.0 == 1;
    if va == 0 || va & 0xFF != 0 || desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || desc.MipLevels > 1 || desc.DepthOrArraySize > 1 || desc.SampleDesc.Count > 1 {
        if row_major {
            in_place_note("row-major, but not one 2D mip at an aligned address", desc, va);
        }
        return None;
    }
    let console = console_layout(desc)?;
    let [plane] = console.planes.as_slice() else { return None };
    let l = &plane.layout;
    if plane.offset != 0 || l.block[1] != 1 || l.block[2] != 1 || l.desc.block != 1 || l.mips.len() != 1 {
        if row_major {
            in_place_note("row-major, but the layout library tiles it", desc, va);
        }
        return None; // tiled, or block-compressed
    }
    let pitch = u64::from(l.mips[0].pitch) * u64::from(l.desc.element_bytes);
    let host = crate::host::vk()?;
    // ReBAR has no separate placement. Check the entire linear footprint before exposing its address.
    let title = crate::mem::title();
    let visible = match title.resolve(va) {
        Some(None) => title.card_holds(va, console.size),
        Some(Some(_)) => true,
        None => false,
    };
    if !visible {
        in_place_note("linear, but not in card-visible title memory", desc, va);
        return None;
    }
    let format = vk_format(if view_format != 0 { view_format } else { desc.Format.0 as u32 });
    if format == vk::Format::UNDEFINED {
        in_place_note("linear, but no card format", desc, va);
        return None;
    }
    let alpha_only = !storage && (if view_format != 0 { view_format } else { desc.Format.0 as u32 }) == A8_UNORM;
    let id = lgx_vk::desc::ImageDesc { storage, alpha_only, ..lgx_vk::desc::ImageDesc::tex2d(format, desc.Width as u32, desc.Height, 1, true) };
    let mut t = host.desc.image(&id, va).ok()?;
    if host.desc.linear_row_pitch(&id).ok()? != pitch {
        // the T# carries the console's pitch (texels, a multiple of 256 bytes); an RDNA1 card's has no place for one
        if host.dev.caps.card.generation == Some(lgx_vk::card::Generation::Gfx10_1) {
            refused("linear with a pitch of its own", desc);
            return None;
        }
        if pitch % 256 != 0 {
            refused("linear pitch not a multiple of 256 bytes", desc);
            return None;
        }
        lgx_vk::desc::set_linear_pitch(&mut t, l.mips[0].pitch);
    }
    IN_PLACE.fetch_add(1, Ordering::Relaxed);
    // The title's texture there is current where it lies: its writes need no upload.
    if let Some(img) = at(va).filter(|i| i.desc.Width == desc.Width && i.desc.Height == desc.Height) {
        img.in_place.store(true, Ordering::Release);
    }
    in_place_note(&format!("read in place, pitch {pitch} bytes, view format {view_format}"), desc, va);
    Some(t)
}

/// The in-place path's decisions about linear textures: the first 32 distinct kinds logged.
fn in_place_note(what: &str, d: &D3D12_RESOURCE_DESC, va: u64) {
    static SEEN: Mutex<Option<HashSet<(String, u32, u64, u32)>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let set = seen.get_or_insert_with(HashSet::new);
    if set.len() < 32 && set.insert((what.to_owned(), d.Format.0 as u32, d.Width, d.Height)) {
        tracing::info!(what, format = d.Format.0, width = d.Width, height = d.Height, mips = d.MipLevels, va = format_args!("{va:#x}"), "lgx tex: linear texture");
    }
}

/// A title texture not brought to the card: counted, and the first 48 distinct kinds logged with why.
fn refused(why: &str, d: &D3D12_RESOURCE_DESC) {
    bump(Counter::UnsupportedSwizzle);
    static SEEN: Mutex<Option<HashSet<(String, u32, u32, u64, u32, u32, u16, u16)>>> = Mutex::new(None);
    let key = (why.to_owned(), d.Dimension.0 as u32, d.Format.0 as u32, d.Width, d.Height, d.Layout.0 as u32, d.MipLevels, d.DepthOrArraySize);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let set = seen.get_or_insert_with(HashSet::new);
    if set.len() < 48 && set.insert(key) {
        tracing::warn!(why, dim = d.Dimension.0, format = d.Format.0, width = d.Width, height = d.Height, layout = format_args!("{:#x}", d.Layout.0), mips = d.MipLevels, slices = d.DepthOrArraySize, flags = format_args!("{:#x}", d.Flags.0), "lgx tex: a title texture not on the card");
    }
}

/// Linear title textures read in place ([`linear_in_place`]).
pub static IN_PLACE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The console layout of a title texture, if the layout library has it.
pub fn console_layout(desc: &D3D12_RESOURCE_DESC) -> Option<larp_formats::texture::Texture> {
    super::size::texture(desc)
}

/// Bytes of an element (texel or block) of a title texture of one plane, and the texels along its side.
pub fn element(desc: &D3D12_RESOURCE_DESC) -> Option<(u32, u32)> {
    let console = console_layout(desc)?;
    let l = &console.planes.first()?.layout.desc;
    Some((l.element_bytes.max(1), l.block.max(1)))
}

/// Bytes of a texel of `format` (DXGI); none for formats of blocks.
pub fn texel_bytes(format: u32) -> Option<u32> {
    use windows::Win32::Graphics::{Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D, Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC}};
    let one = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 16, Height: 16, DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT(format as i32), SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, ..Default::default() };
    element(&one).filter(|e| e.1 == 1).map(|e| e.0)
}

/// Where an upload request came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The texture was made over title memory.
    Create,
    /// A placed view made a texture at an address where the title made none.
    View,
    /// The title unmapped a texture it wrote.
    Unmap,
    /// A kernel copy (a file read) wrote title memory.
    Wrote,
    /// A texture request (mips) landed.
    Landed,
    /// Streamed physical chunks were placed.
    Placed,
    /// A decoded video frame.
    Video,
}

impl Source {
    const ALL: [Source; 7] = [Source::Create, Source::View, Source::Unmap, Source::Wrote, Source::Landed, Source::Placed, Source::Video];

    fn name(self) -> &'static str {
        ["create", "view", "unmap", "wrote", "landed", "placed", "video"][self as usize]
    }

    /// Whether the title may use the bytes in the very next submission: it wrote them itself, or made the texture over
    /// them.
    fn awaited(self) -> bool {
        matches!(self, Source::Create | Source::View | Source::Unmap)
    }
}

/// Upload counts of one [`Source`]: requests, images newly marked dirty, images staged, bytes staged.
struct SourceCounts {
    asked: AtomicU64,
    marked: AtomicU64,
    staged: AtomicU64,
    bytes: AtomicU64,
}

static BY_SOURCE: [SourceCounts; 7] =
    [const { SourceCounts { asked: AtomicU64::new(0), marked: AtomicU64::new(0), staged: AtomicU64::new(0), bytes: AtomicU64::new(0) } }; 7];

/// Upload requests refused because the card writes the texture.
pub static CARD_WRITTEN: AtomicU64 = AtomicU64::new(0);
/// Upload requests for textures whose views read them in place.
pub static READ_IN_PLACE: AtomicU64 = AtomicU64::new(0);
/// Dirty images with nothing left to send by their prologue (an earlier staging read the bytes already).
pub static NOTHING_LEFT: AtomicU64 = AtomicU64::new(0);

const NONE_TOUCHED: (u64, u64) = (u64::MAX, 0);

/// Title texture `img` at `va` changed in `range` (absolute; `None`: all of it): it is detiled and uploaded at the
/// next prologue, only the subresources the change meets. False (counted) when its layout is not known or the card
/// writes it.
pub fn upload(img: &Arc<CardImage>, va: u64, src: Source, range: Option<std::ops::Range<u64>>) -> bool {
    BY_SOURCE[src as usize].asked.fetch_add(1, Ordering::Relaxed);
    let Some(console) = console_layout(&img.desc) else {
        refused("console layout unknown", &img.desc);
        return false;
    };
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET};
    // The card draws into these: their title bytes are not their contents, and an upload would undo its work.
    if img.desc.Flags.0 & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0) != 0 {
        CARD_WRITTEN.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    // So do programs into these, and nothing says when they first did: what lay at the address when the texture was
    // made is not its contents. What the title writes there afterwards is.
    if img.storage && matches!(src, Source::Create | Source::View) {
        CARD_WRITTEN.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    if !img.has_memory() && !target_pool::seat_alone(img) {
        return false;
    }
    // An upload runs ahead of a submission, whoever has the memory then. The title's processor has no business in these.
    if img.shares_memory() {
        CARD_WRITTEN.fetch_add(1, Ordering::Relaxed);
        crate::obj::once!(warn, va = format_args!("{va:#x}"), format = img.desc.Format.0, width = img.desc.Width, ?src, "lgx tex: bytes written to a texture that shares its memory are not sent up");
        return false;
    }
    if img.in_place.load(Ordering::Acquire) {
        READ_IN_PLACE.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let (lo, hi) = match range {
        Some(r) => (r.start.saturating_sub(va).min(console.size), r.end.saturating_sub(va).min(console.size)),
        None => (0, console.size),
    };
    if lo >= hi {
        return false;
    }
    {
        let mut t = lock(&img.touched);
        *t = (t.0.min(lo), t.1.max(hi));
    }
    if !img.dirty.swap(true, Ordering::AcqRel) {
        BY_SOURCE[src as usize].marked.fetch_add(1, Ordering::Relaxed);
        if untiled_by_card(img, va, &console) {
            lock(uploads()).tiled.push((img.clone(), va, src));
            return true;
        }
        lock(uploads()).mark(img.clone(), va, src);
        stager_wake();
    }
    true
}

/// Wakes the stager for [`Uploads::dirty`]; starts it the first time.
static WAKE: std::sync::Condvar = std::sync::Condvar::new();

fn stager_wake() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("lgx tex stager".into()).spawn(stager);
        if let Err(e) = spawned {
            tracing::error!(error = %e, "lgx tex: the stager thread did not start; textures will not go up");
        }
    });
    WAKE.notify_one();
}

/// The stager dealt with a batch.
static STAGED: std::sync::Condvar = std::sync::Condvar::new();

/// Longest a submission waits for the stager.
const PATIENCE: Duration = Duration::from_millis(20);

/// Submissions that waited for the stager, those that went on without it, and new block-compressed images whose
/// first prologue had no bytes for them.
pub static WAITED: AtomicU64 = AtomicU64::new(0);
pub static LATE: AtomicU64 = AtomicU64::new(0);
pub static UNFILLED: AtomicU64 = AtomicU64::new(0);

/// Ahead of a title submission: waits until the textures the title made or wrote before it are staged, so that its
/// prologue takes them. Not for long, and not for images the full ring put off: those need a submission to go on.
pub fn await_staged() {
    let mut u = lock(uploads());
    let wanted = u.wanted;
    if u.done >= wanted {
        return;
    }
    WAITED.fetch_add(1, Ordering::Relaxed);
    let until = Instant::now() + PATIENCE;
    while u.done < wanted {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            LATE.fetch_add(1, Ordering::Relaxed);
            crate::obj::once!(warn, "lgx tex: a submission went ahead of the uploads made before it (20 ms)");
            return;
        }
        u = STAGED.wait_timeout(u, left).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Detiles dirty images into the staging ring as they come, off the title's threads: a prologue only records the
/// copies already staged. When the ring is full the images wait for submissions to free it.
fn stager() {
    let mut u = lock(uploads());
    loop {
        while u.dirty.is_empty() {
            u = WAKE.wait(u).unwrap_or_else(|e| e.into_inner());
        }
        let dirty = std::mem::take(&mut u.dirty);
        let upto = u.marked;
        drop(u);
        let ready = stage_dirty(dirty);
        let none = ready.is_empty();
        u = lock(uploads());
        u.staged.extend(ready);
        u.done = u.done.max(upto);
        STAGED.notify_all();
        if none && !u.dirty.is_empty() {
            // the ring is full: let completed submissions free some of it
            drop(u);
            std::thread::sleep(Duration::from_millis(2));
            u = lock(uploads());
        }
    }
}

/// Whether a change anywhere sends the whole texture: its slices are not apart in memory.
fn sent_whole(layout: &larp_formats::texture::Layout, slices: u32) -> bool {
    layout.thick || layout.desc.samples > 1 || layout.mips.iter().any(|m| m.depth_pitch > 1) || slices > layout.slices.max(1)
}

/// Where a subresource's bytes lie (offsets from the texture's start), for one not [`sent_whole`].
fn bytes_of(layout: &larp_formats::texture::Layout, mip: u32, slice: u32) -> std::ops::Range<u64> {
    let m = &layout.mips[mip as usize];
    let bpe = u64::from(layout.desc.element_bytes.max(1));
    let (from, len) = if m.tail.is_some() { (0, layout.alignment.min(layout.slice_size)) } else { (m.offset, u64::from(m.pitch) * u64::from(m.rows) * bpe) };
    let base = u64::from(slice) * layout.slice_size;
    base + from..base + from + len
}

/// The `(mip, slice)` subresources of a texture in console `layout` whose bytes meet `[lo, hi)` (offsets from its
/// start). 3D, thick and multisampled layouts are sent whole.
fn touched_subresources(layout: &larp_formats::texture::Layout, mips: u32, slices: u32, lo: u64, hi: u64) -> Vec<(u32, u32)> {
    let mips = mips.min(layout.mips.len() as u32);
    let all = || (0..slices).flat_map(|s| (0..mips).map(move |m| (m, s))).collect();
    if sent_whole(layout, slices) {
        return all();
    }
    let mut out = Vec::new();
    for slice in 0..slices {
        for mip in 0..mips {
            let r = bytes_of(layout, mip, slice);
            if r.start < hi && lo < r.end {
                out.push((mip, slice));
            }
        }
    }
    out
}

/// What staging one dirty image gave.
enum Staged {
    /// Refused or unreadable (counted); dropped.
    No,
    Ready(Staging, Vec<vk::BufferImageCopy>),
    /// The ring is full: next prologue.
    Full,
}

/// Detiles the dirty images into the staging ring, in parallel; images the ring cannot hold now wait for the next
/// prologue. Each image is detiled once however many times it was announced since the last prologue.
fn stage_dirty(dirty: Vec<(Arc<CardImage>, u64, Source)>) -> Vec<(Arc<CardImage>, Staging, Vec<vk::BufferImageCopy>)> {
    if dirty.is_empty() {
        return Vec::new();
    }
    let dirty: Vec<_> = dirty
        .into_iter()
        // An image only this queue still holds is gone: nothing can read it, and it is not kept alive to be sent.
        .filter(|(img, ..)| {
            let alive = Arc::strong_count(img) > 1;
            if !alive {
                img.dirty.store(false, Ordering::Release);
                GONE.fetch_add(1, Ordering::Relaxed);
            }
            alive
        })
        .map(|(img, va, src)| {
            // cleared before reading the bytes: a write announced from here on marks it again
            img.dirty.store(false, Ordering::Release);
            let touched = std::mem::replace(&mut *lock(&img.touched), NONE_TOUCHED);
            (img, va, src, touched)
        })
        .collect();
    if dirty.is_empty() {
        return Vec::new();
    }
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8).min(dirty.len());
    let chunk = dirty.len().div_ceil(workers);
    let (ready, later): (Vec<_>, Vec<_>) = std::thread::scope(|sc| {
        let jobs: Vec<_> = dirty
            .chunks(chunk)
            .map(|part| {
                sc.spawn(move || {
                    let mut ready = Vec::new();
                    let mut later = Vec::new();
                    let mut bytes = Vec::new();
                    for &(ref img, va, src, touched) in part {
                        match stage(img, va, touched, &mut bytes) {
                            Staged::Ready(buf, regions) => {
                                let c = &BY_SOURCE[src as usize];
                                c.staged.fetch_add(1, Ordering::Relaxed);
                                c.bytes.fetch_add(buf.len, Ordering::Relaxed);
                                ready.push((img.clone(), buf, regions));
                            }
                            Staged::Full => later.push((img.clone(), va, src, touched)),
                            Staged::No => {}
                        }
                    }
                    (ready, later)
                })
            })
            .collect();
        jobs.into_iter().filter_map(|j| j.join().ok()).unzip()
    });
    let later: Vec<_> = later.into_iter().flatten().collect();
    if !later.is_empty() {
        DEFERRED.fetch_add(later.len() as u64, Ordering::Relaxed);
        let mut u = lock(uploads());
        for (img, va, src, (lo, hi)) in later {
            {
                let mut t = lock(&img.touched);
                *t = (t.0.min(lo), t.1.max(hi));
            }
            if !img.dirty.swap(true, Ordering::AcqRel) {
                // (Not awaited: only a submission makes room for it.)
                u.dirty.push((img, va, src));
                u.marked += 1;
            }
        }
    }
    report_uploads();
    ready.into_iter().flatten().collect()
}

/// The counts, every five seconds at most.
fn report_uploads() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    {
        let mut l = lock(&LAST);
        if l.is_none_or(|t| t.elapsed().as_secs() >= 5) {
            *l = Some(Instant::now());
            let c = counts();
            tracing::info!(
                uploads = c.uploads.load(Ordering::Relaxed),
                mib = c.upload_bytes.load(Ordering::Relaxed) >> 20,
                deferred = DEFERRED.load(Ordering::Relaxed),
                gone = GONE.load(Ordering::Relaxed),
                waited = WAITED.load(Ordering::Relaxed),
                late = LATE.load(Ordering::Relaxed),
                unfilled = UNFILLED.load(Ordering::Relaxed),
                own_buffers = super::staging::OWN.load(Ordering::Relaxed),
                card_written = CARD_WRITTEN.load(Ordering::Relaxed),
                nothing_left = NOTHING_LEFT.load(Ordering::Relaxed),
                read_in_place = READ_IN_PLACE.load(Ordering::Relaxed),
                by_card = super::untile::TEXTURES.load(Ordering::Relaxed),
                by_card_mib = super::untile::BYTES.load(Ordering::Relaxed) >> 20,
                by_card_dispatches = super::untile::PIECES.load(Ordering::Relaxed),
                "lgx tex: staging"
            );
            // per source: asked/marked/staged/MiB
            let by: Vec<String> = Source::ALL
                .iter()
                .map(|&s| {
                    let c = &BY_SOURCE[s as usize];
                    let l = |a: &AtomicU64| a.load(Ordering::Relaxed);
                    format!("{}={}/{}/{}/{}", s.name(), l(&c.asked), l(&c.marked), l(&c.staged), l(&c.bytes) >> 20)
                })
                .collect();
            tracing::info!(tilings = %super::tilings::said(), "lgx tex: textures by the console's tiling (count/MiB)");
            tracing::info!(sources = %by.join(" "), "lgx tex: uploads by source (asked/marked/staged/MiB)");
        }
    }
}

/// Dirty images whose texture or title pages were gone by the prologue.
pub static GONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Uploads put off to a later prologue because the staging ring was full.
pub static DEFERRED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Detiles the subresources of `img` that meet `touched` (offsets from `va`) from its console bytes at `va` into
/// staging. `tiled` is room for the console bytes, copied first: the title may let the pages go at any moment, which
/// only the system's own copy survives.
fn stage(img: &Arc<CardImage>, va: u64, (lo, hi): (u64, u64), tiled: &mut Vec<u8>) -> Staged {
    let Some(console) = console_layout(&img.desc) else { return Staged::No };
    if lo >= hi {
        NOTHING_LEFT.fetch_add(1, Ordering::Relaxed);
        return Staged::No;
    }
    // Staged after the write, at the prologue: the title may have released the texture or its pages since.
    if !stands_at(img, va) {
        GONE.fetch_add(1, Ordering::Relaxed);
        return Staged::No;
    }
    let Some(host) = crate::host::vk() else { return Staged::No };
    if crate::mem::title().resolve(va).is_none() {
        return Staged::No;
    }
    let layout = &console.planes[0].layout;
    let bytes = layout.desc.element_bytes.max(1);
    let mut regions = Vec::new();
    let mut total = 0u64;
    let mut subs = Vec::new();
    for (mip, slice) in touched_subresources(layout, img.mips, img.layers, lo, hi) {
        {
            let m = &layout.mips[mip as usize];
            // The layout's mip sizes are in elements (4x4 blocks for compressed formats); the copy wants texels.
            let dd = if img.ty == vk::ImageType::TYPE_3D { m.depth.max(1) } else { 1 };
            let (w, h) = (((img.desc.Width >> mip) as u32).max(1), (img.desc.Height >> mip).max(1));
            let pitch = u64::from(m.width.max(1)) * u64::from(bytes);
            let rows = u64::from(m.height.max(1));
            let len = pitch * rows * u64::from(dd);
            subs.push((mip, slice, total, pitch, rows, w, h, dd));
            // (a copy's offset is a multiple of its texel as well: 12 bytes)
            total = (total + len).next_multiple_of(if bytes % 3 == 0 { 48 } else { 16 });
        }
    }
    if total == 0 {
        return Staged::No;
    }
    let _ = &host;
    let size = console.size as usize;
    let read = if sent_whole(layout, img.layers) {
        0..size
    } else {
        subs.iter().map(|s| bytes_of(layout, s.0, s.1)).fold(size..0, |r, b| r.start.min(b.start as usize)..r.end.max((b.end as usize).min(size)))
    };
    let Some(buf) = Staging::in_ring(total).or_else(|| (total > super::staging::RING).then(|| Staging::new(total)).flatten()) else { return Staged::Full };
    if tiled.len() < size {
        tiled.resize(size, 0);
    }
    if read.start >= read.end || !crate::obj::resource::read_guarded(va + read.start as u64, &mut tiled[read]) {
        GONE.fetch_add(1, Ordering::Relaxed);
        return Staged::No;
    }
    let tiled = &tiled[..size];
    // SAFETY: the staging buffer holds `total`, and nothing else writes this slice of it.
    let linear = unsafe { std::slice::from_raw_parts_mut(buf.ptr, total as usize) };
    for &(mip, slice, at, pitch, rows, w, h, dd) in &subs {
        if let Err(e) = layout.detile(tiled, mip, slice, &mut linear[at as usize..], pitch as usize, (pitch * rows) as usize) {
            refused(&format!("detile: {e:?}"), &img.desc);
            return Staged::No;
        }
        let aspect = if is_depth(img.format) { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        regions.push(vk::BufferImageCopy {
            buffer_offset: buf.offset + at,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: mip, base_array_layer: slice, layer_count: 1 },
            image_offset: vk::Offset3D::default(),
            image_extent: vk::Extent3D { width: w, height: h, depth: dd },
        });
    }
    counts().uploads.fetch_add(1, Ordering::Relaxed);
    counts().upload_bytes.fetch_add(total, Ordering::Relaxed);
    Staged::Ready(buf, regions)
}

/// Whether `img` is still the title's texture at `va`.
fn stands_at(img: &Arc<CardImage>, va: u64) -> bool {
    img.held.load(Ordering::Acquire) || lock(ranges()).get(&va).is_some_and(|at| at.iter().any(|(_, w)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(img))))
}

/// Live textures by title address: `va -> (len, image)`, for writes announced by range and placed views.
///
/// The title makes textures over older ones at the same address: the newest stands for the address, and when it goes
/// the one before it does again.
fn ranges() -> &'static Mutex<BTreeMap<u64, At>> {
    static R: OnceLock<Mutex<BTreeMap<u64, At>>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

/// The textures at one address, oldest first.
type At = Vec<(u64, std::sync::Weak<CardImage>)>;

fn newest(at: &At) -> Option<&(u64, std::sync::Weak<CardImage>)> {
    at.iter().rev().find(|(_, w)| w.strong_count() > 0).or(at.last())
}

pub fn track(va: u64, len: u64, img: &Arc<CardImage>) {
    let mut r = lock(ranges());
    let at = r.entry(va).or_default();
    at.retain(|(_, w)| w.strong_count() > 0);
    at.push((len, Arc::downgrade(img)));
}

/// Images waiting to be staged, and staged copies waiting for a prologue.
pub fn queued() -> (usize, usize) {
    let u = lock(uploads());
    (u.dirty.len() + u.tiled.len(), u.staged.len())
}

/// Title addresses with a tracked texture, and how many of those textures are still alive.
pub fn tracked() -> (usize, usize) {
    let r = lock(ranges());
    (r.len(), r.values().filter(|a| a.iter().any(|(_, w)| w.strong_count() > 0)).count())
}

/// `img` no longer stands for `va`; others there stay.
pub fn untrack(va: u64, img: &CardImage) {
    let mut r = lock(ranges());
    let Some(at) = r.get_mut(&va) else { return };
    if let Some(k) = at.iter().rposition(|(_, w)| std::ptr::eq(w.as_ptr(), img)) {
        at.remove(k);
    }
    at.retain(|(_, w)| w.strong_count() > 0);
    if at.is_empty() {
        r.remove(&va);
    }
}

/// The live tracked textures the card writes (targets, depth, storage) that have had their first layout, by address.
pub fn card_written() -> Vec<(u64, Arc<CardImage>)> {
    const CARD_WRITES: i32 = 7;
    let r = lock(ranges());
    let all = r.iter().flat_map(|(&va, at)| at.iter().filter_map(move |(_, w)| w.upgrade().map(|i| (va, i))));
    all.filter(|(_, i)| i.desc.Flags.0 & CARD_WRITES != 0 && i.desc.SampleDesc.Count <= 1 && !i.fresh.load(Ordering::Acquire)).collect()
}

/// The live tracked texture (or the twin of one) that gave the card's words `w` for a view, with the view and whether it
/// is one to store to. The first call for some words looks at them all.
pub(crate) fn naming(w: &[u32; 8]) -> Option<(Arc<CardImage>, ViewKey, bool)> {
    static KNOWN: Mutex<BTreeMap<[u32; 8], (std::sync::Weak<CardImage>, ViewKey, bool)>> = Mutex::new(BTreeMap::new());
    if let Some((i, k, s)) = lock(&KNOWN).get(w)
        && let Some(i) = i.upgrade()
    {
        return Some((i, *k, *s));
    }
    let bytes: Vec<u8> = w.iter().flat_map(|w| w.to_le_bytes()).collect();
    let all: Vec<Arc<CardImage>> = lock(ranges()).values().flatten().filter_map(|(_, w)| w.upgrade()).collect();
    let twins = all.iter().filter_map(|i| i.twins.as_ref()).flat_map(|t| std::iter::once(&t.depth).chain(&t.stencil));
    let of = |i: &Arc<CardImage>| lock(&i.words).iter().find(|(_, v)| v[..] == bytes[..]).map(|(&(k, s), _)| (i.clone(), k, s));
    let found = all.iter().chain(twins).find_map(of).or_else(|| crate::stream::views::views().find(|t| t.made().and_then(of)))?;
    lock(&KNOWN).insert(*w, (Arc::downgrade(&found.0), found.1, found.2));
    Some(found)
}

/// The live texture at exactly `va`, if one.
pub fn at(va: u64) -> Option<Arc<CardImage>> {
    lock(ranges()).get(&va).and_then(newest).and_then(|(_, w)| w.upgrade())
}

/// The title wrote `[va, va + len)` (a file read, a kernel copy): textures there go up again. How many.
pub fn announce(va: u64, len: u64, src: Source) -> usize {
    let hit: Vec<_> = {
        let r = lock(ranges());
        r.range(..va + len).rev().filter_map(|(&s, at)| newest(at).map(|(l, w)| (s, *l, w))).take_while(|&(s, l, _)| s + l > va || s + (64 << 20) > va).filter(|&(s, l, _)| s + l > va).filter_map(|(s, _, w)| w.upgrade().map(|i| (s, i))).collect()
    };
    hit.iter().filter(|(s, i)| upload(i, *s, src, Some(va..va + len))).count()
}

/// A title texture's title address (where its console bytes live), if it has one.
pub fn address_of(resource: crate::obj::This) -> Option<u64> {
    let r = lock(ranges());
    let img = crate::obj::resource::image(resource)?;
    r.iter().find(|(_, at)| at.iter().any(|(_, w)| std::ptr::eq(w.as_ptr(), Arc::as_ptr(&img)))).map(|(&va, _)| va)
}

#[cfg(test)]
mod partial {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    fn layout(mips: u16, slices: u16) -> larp_formats::texture::Layout {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1024,
            Height: 1024,
            DepthOrArraySize: slices,
            MipLevels: mips,
            Format: DXGI_FORMAT_BC7_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT(0x105),
            ..Default::default()
        };
        super::console_layout(&desc).expect("layout").planes[0].layout.clone()
    }

    #[test]
    fn video_planes_are_told_by_their_shape() {
        let of = |format, width, height| super::video_plane(&D3D12_RESOURCE_DESC { Width: width, Height: height, Format: DXGI_FORMAT(format), ..Default::default() });
        assert!(of(61, 3840, 2160) && of(61, 1920, 1088) && of(61, 960, 544) && of(61, 640, 360));
        let written = D3D12_RESOURCE_DESC { Width: 1920, Height: 1080, Format: DXGI_FORMAT(61), Flags: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default() };
        assert!(!super::video_plane(&written));
        assert!(!of(61, 512, 512) && !of(65, 2048, 2048) && !of(28, 1280, 720) && !of(61, 64, 150));
    }

    /// A landing of mip 0's bytes sends mip 0 alone; one of the tail block sends the tail mips; all of it sends all.
    #[test]
    fn a_landing_sends_the_mips_it_meets() {
        let l = layout(11, 1);
        let m0 = &l.mips[0];
        let len0 = u64::from(m0.pitch) * u64::from(m0.rows) * u64::from(l.desc.element_bytes);
        assert_eq!(super::touched_subresources(&l, 11, 1, m0.offset, m0.offset + len0), vec![(0, 0)]);
        let tail: Vec<_> = (l.first_tail_mip..11).map(|m| (m, 0)).collect();
        assert!(!tail.is_empty());
        assert_eq!(super::touched_subresources(&l, 11, 1, 0, 16), tail);
        assert_eq!(super::touched_subresources(&l, 11, 1, 0, l.size).len(), 11);
        // every byte of the slice belongs to some mip
        let mut covered: Vec<(u32, u32)> = (0..l.slice_size).step_by(256).flat_map(|o| super::touched_subresources(&l, 11, 1, o, o + 1)).collect();
        covered.sort();
        covered.dedup();
        assert_eq!(covered.len(), 11);
    }

    /// An array: a change inside slice 1 sends slice 1 only.
    #[test]
    fn a_change_in_one_slice_sends_that_slice() {
        let l = layout(1, 4);
        let s = l.slice_size;
        assert_eq!(super::touched_subresources(&l, 1, 4, s + 8, s + 9), vec![(0, 1)]);
    }
}

#[cfg(test)]
mod bc_detile {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;

    /// The pitch the upload hands the detiler (elements x bytes) is accepted for every mip of a placed BC texture
    /// in 4 KiB tiles (layout 0x105, as the UI atlases are).
    #[test]
    fn placed_bc_mips_detile() {
        for (format, w, h, mips) in [(DXGI_FORMAT_BC1_UNORM, 512u64, 512u32, 8u16), (DXGI_FORMAT_BC7_UNORM, 1024, 2048, 12), (DXGI_FORMAT_BC3_UNORM, 1152, 1312, 1)] {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: w,
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: mips,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT(0x105),
                ..Default::default()
            };
            let t = super::console_layout(&desc).expect("layout");
            let l = &t.planes[0].layout;
            let tiled = vec![0u8; t.size as usize];
            for (k, m) in l.mips.iter().enumerate() {
                let pitch = m.width.max(1) as usize * l.desc.element_bytes as usize;
                let mut out = vec![0u8; pitch * m.height.max(1) as usize];
                let n = out.len();
                l.detile(&tiled, k as u32, 0, &mut out, pitch, n).unwrap_or_else(|e| panic!("{format:?} mip {k}: {e:?}"));
            }
        }
    }
}

#[cfg(test)]
mod discards {
    use super::{discard_needs_zeros, over_half};

    #[test]
    fn half_size_images_keep_their_zeros() {
        assert!(over_half([1920, 1080], [1920, 1080]) && over_half([2258, 1270], [3840, 2160]));
        assert!(!over_half([960, 540], [1920, 1080]) && !over_half([1136, 640], [2258, 1270]) && !over_half([1920, 1088], [3840, 2160]));
        assert!(!over_half([1920, 200], [1920, 1080]) && !over_half([1920, 1080], [0, 0]));
    }

    #[test]
    fn only_what_is_read_unwritten_is_zeroed() {
        // (format, mips, layers) the title reads before all of it is written.
        for (f, m, l) in [(26, 1, 1), (10, 4, 1), (49, 1, 1)] {
            assert!(discard_needs_zeros(f, m, l), "{f} {m} {l}");
        }
        for (f, m, l) in [(10, 1, 1), (24, 1, 1), (26, 6, 1), (42, 1, 6), (10, 7, 1), (49, 6, 1), (28, 12, 1)] {
            assert!(!discard_needs_zeros(f, m, l), "{f} {m} {l}");
        }
        // Not in the tally: a format, a count of layers.
        assert!(discard_needs_zeros(11, 1, 1) && discard_needs_zeros(24, 1, 4));
    }
}

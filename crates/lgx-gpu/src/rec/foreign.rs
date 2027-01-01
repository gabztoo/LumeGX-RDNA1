//! Work that another library records into a title list: an upscaler's, in place of the title's own ([`record`]). It gets
//! the list's command buffer outside a pass, behind a barrier for everything, and the card's images of the title's
//! textures, all in the GENERAL layout, in which it has to leave them. What it binds is its own, so the list's pipelines,
//! heaps and push words all go out again behind it.

use std::ffi::{CStr, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use ash::vk::{self, Handle};

use crate::obj::{This, list, resource};
use crate::tex::CardImage;

mod heal;
pub mod mvfg;
mod pass;
mod shared_exponent;

/// A title texture's card image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Texture {
    /// The raw `VkImage`.
    pub image: u64,
    /// The raw `VkFormat`.
    pub format: i32,
    pub extent: [u32; 2],
    /// Depth of a 3D texture, else slices.
    pub layers: u32,
    pub mips: u32,
    /// Sides of its space: 1, 2 or 3.
    pub sides: u32,
    pub depth: bool,
    pub stencil: bool,
}

pub(crate) fn texture(img: &CardImage) -> Texture {
    let (sides, layers) = match img.ty {
        vk::ImageType::TYPE_1D => (1, img.layers),
        vk::ImageType::TYPE_3D => (3, img.extent.depth),
        _ => (2, img.layers),
    };
    Texture {
        image: img.image.as_raw(),
        format: img.format.as_raw(),
        extent: [img.extent.width, img.extent.height],
        layers,
        mips: img.mips,
        sides,
        depth: img.aspect().contains(vk::ImageAspectFlags::DEPTH),
        stencil: img.aspect().contains(vk::ImageAspectFlags::STENCIL),
    }
}

/// The name of the function of Vulkan itself that the extension's function `name` became.
fn without_khr(name: &CStr) -> Option<std::ffi::CString> {
    std::ffi::CString::new(name.to_bytes().strip_suffix(b"KHR")?).ok()
}

/// `vkGetDeviceProcAddr` for another library. AMD's asks for functions by the names they had as extensions, which a device
/// that was made without those extensions has nothing for, and calls them unasked.
unsafe extern "system" fn proc_addr(device: vk::Device, name: *const c_char) -> vk::PFN_vkVoidFunction {
    let get = crate::host::vk_made()?.dev.instance.fp_v1_0().get_device_proc_addr;
    // SAFETY: the caller's device and name, as the function wants them.
    unsafe { get(device, name).or_else(|| get(device, without_khr(CStr::from_ptr(name))?.as_ptr())) }
}

/// The raw `VkDevice` and `VkPhysicalDevice`, both the Vulkan loader's, and where to ask for its functions.
pub fn device() -> Option<[usize; 3]> {
    let dev = &crate::host::vk_made()?.dev;
    Some([dev.raw.handle().as_raw() as usize, dev.pd.as_raw() as usize, proc_addr as *const () as usize])
}

/// The raw `VkInstance`, `VkPhysicalDevice` and `VkDevice`, all the Vulkan loader's.
pub fn handles() -> Option<[usize; 3]> {
    let dev = &crate::host::vk_made()?.dev;
    Some([dev.instance.handle().as_raw() as usize, dev.pd.as_raw() as usize, dev.raw.handle().as_raw() as usize])
}

/// Runs `f` while nothing of ours is handed to the card's first queue: a library that sets itself up may use it.
pub fn alone(f: &mut dyn FnMut()) {
    let queue = crate::host::vk_made().map(|h| h.dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner()));
    f();
    drop(queue);
}

type Images<const N: usize> = [Option<Arc<CardImage>>; N];

/// Runs `f` with the command buffer of the title list `title_list` and the images of `named` (title textures, or 0), of
/// which the one at `written` is stored to. An error: nothing was recorded.
pub fn record<const N: usize, T>(title_list: usize, named: &[usize; N], written: usize, f: impl FnOnce(*mut c_void, [Option<Texture>; N]) -> T) -> Result<T, &'static str> {
    around(title_list, named, written, |_, cb, images| f(cb.as_raw() as *mut c_void, images.each_ref().map(|i| i.as_deref().map(texture))))
}

/// A title texture's card image and a raw `VkImageView` of its first mip, of a depth texture the depth alone.
#[derive(Debug, Clone, Copy)]
pub struct Viewed {
    pub view: u64,
    pub texture: Texture,
}

/// As [`record`], for a library that takes views: `named` are the colour, the motion vectors, the depth and the output.
/// The first three are in the layout for sampling, which it has to leave them in. `healed`: it gets the colour without
/// texels that are no numbers.
pub fn record_viewed<T>(title_list: usize, named: &[usize; 4], healed: bool, f: impl FnOnce(*mut c_void, [Viewed; 4]) -> T) -> Result<T, &'static str> {
    around(title_list, named, 3, |host, cb, images| {
        let mut all = Vec::with_capacity(4);
        for img in images {
            all.push(img.clone().ok_or("a texture it needs has no image")?);
        }
        if healed {
            let (ours, work) = heal::heal(host, &all[0])?;
            work.record(host, cb);
            crate::tex::image::full_barrier(&host.dev.raw, cb);
            all[0] = ours;
        }
        let mut viewed = Vec::with_capacity(4);
        for img in &all {
            let key = crate::tex::image::ViewKey { format: vk::Format::UNDEFINED, view_type: vk::ImageViewType::TYPE_2D, mip: 0, mips: 1, layer: 0, layers: 1, depth_only: true, stencil: false };
            viewed.push(Viewed { view: img.view(key).ok_or("no view of a texture")?.as_raw(), texture: texture(img) });
        }
        let viewed: [Viewed; 4] = viewed.try_into().map_err(|_| "a texture is missing")?;
        let inputs = [viewed[0].texture, viewed[1].texture, viewed[2].texture];
        sampled(&host.dev.raw, cb, &inputs, true);
        let done = f(cb.as_raw() as *mut c_void, viewed);
        sampled(&host.dev.raw, cb, &inputs, false);
        Ok(done)
    })?
}

/// Takes `textures` from the GENERAL layout into the one for sampling (`on`), or back, for all that comes before and after.
pub fn sampled(d: &ash::Device, cb: vk::CommandBuffer, textures: &[Texture], on: bool) {
    let all = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    let (general, sampling) = ((vk::ImageLayout::GENERAL, all.0, all.1), (vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, all.0, all.1));
    let (from, to) = if on { (general, sampling) } else { (sampling, general) };
    for t in textures {
        let planes = [(t.depth, vk::ImageAspectFlags::DEPTH), (t.stencil, vk::ImageAspectFlags::STENCIL), (!t.depth && !t.stencil, vk::ImageAspectFlags::COLOR)];
        let aspect = planes.into_iter().filter(|p| p.0).fold(vk::ImageAspectFlags::empty(), |all, p| all | p.1);
        lgx_vk::submit::image_barrier(d, cb, vk::Image::from_raw(t.image), aspect, from, to);
    }
}

/// Runs `f` where the title list `title_list` stands, between full barriers, with the images of `named`. An output the card
/// cannot store to is one of ours there, and goes into the title's behind it.
fn around<const N: usize, T>(title_list: usize, named: &[usize; N], written: usize, f: impl FnOnce(&crate::host::Host, vk::CommandBuffer, &Images<N>) -> T) -> Result<T, &'static str> {
    let this = title_list as This;
    if !list::is_list(this) {
        return Err("the list is not one of ours");
    }
    let s = list::state(this);
    let images: Images<N> = named.map(|r| resource::image(r as This).filter(CardImage::ready));
    if images[written].as_ref().is_some_and(|i| !i.storage) {
        return Err("programs cannot write the output");
    }
    let host = crate::host::vk().ok_or("no host device")?;
    // An output the card cannot store to: the library gets one of ours, packed into the title's behind it.
    let packed = match &images[written] {
        Some(out) if shared_exponent::needed(host, out) => {
            let ours = shared_exponent::halves(out.extent)?;
            let pack = shared_exponent::pack(host, &ours, out)?;
            Some((ours, pack))
        }
        _ => None,
    };
    let cb = s.outside().ok_or("no command buffer")?;
    s.close_records();
    let d = &host.dev.raw;
    crate::tex::image::full_barrier(d, cb);
    let mut given = images.clone();
    if let Some((ours, _)) = &packed {
        given[written] = Some(ours.clone());
    }
    let done = f(host, cb, &given);
    crate::tex::image::full_barrier(d, cb);
    if let Some((_, pack)) = &packed {
        pack.record(host, cb);
        crate::tex::image::full_barrier(d, cb);
    }
    if let Some(dir) = kept() {
        keep(dir, host, cb, &images);
    }
    s.foreign_recorded();
    super::trail::note_other(cb, "an upscaler (colour, output)", named[0] as u64, named[written] as u64);
    s.stats.calls += 1;
    let more = u64::from(packed.is_some());
    s.stats.host_barriers += 2 + more;
    s.stats.host_calls += 2 + more;
    s.work = true;
    Ok(done)
}

/// Copies of `named` (the title's depth and motion vectors), made where the title list `title_list` stands: one of each, kept
/// until another size or format is asked for.
pub(crate) fn copies(title_list: usize, named: [usize; 2]) -> Result<[Arc<CardImage>; 2], &'static str> {
    static KEPT: [Mutex<Option<Arc<CardImage>>>; 2] = [const { Mutex::new(None) }; 2];
    let this = title_list as This;
    if !list::is_list(this) {
        return Err("the list is not one of ours");
    }
    let host = crate::host::vk().ok_or("no host device")?;
    let s = list::state(this);
    // (Another queue would not keep their order: a copy, its present, the next copy.)
    if s.kind != 0 {
        return Err("the upscaler runs on another queue");
    }
    let mut pairs = Vec::with_capacity(2);
    for (r, kept) in named.into_iter().zip(&KEPT) {
        let from = resource::image(r as This).filter(CardImage::ready).ok_or("a texture has no image")?;
        let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
        if kept.as_ref().is_none_or(|k| (k.extent, k.format) != (from.extent, from.format)) {
            if let Some(old) = kept.take() {
                later(Box::new(move || drop(old)));
            }
            *kept = Some(CardImage::depth(&from.desc, false).map_err(|_| "no memory for a copy")?);
        }
        pairs.push((from, kept.clone().ok_or("no copy")?));
    }
    let cb = s.outside().ok_or("no command buffer")?;
    s.close_records();
    let d = &host.dev.raw;
    crate::tex::image::full_barrier(d, cb);
    for (from, to) in &pairs {
        let depth = from.aspect().contains(vk::ImageAspectFlags::DEPTH);
        let aspect_mask = if depth { vk::ImageAspectFlags::DEPTH } else { vk::ImageAspectFlags::COLOR };
        let layers = vk::ImageSubresourceLayers { aspect_mask, mip_level: 0, base_array_layer: 0, layer_count: 1 };
        let region = vk::ImageCopy { src_subresource: layers, dst_subresource: layers, extent: vk::Extent3D { depth: 1, ..from.extent }, ..Default::default() };
        // SAFETY: a recording command buffer outside a pass; two images of one size and format in GENERAL, the title's as
        // long as its list, ours until the card is past every list that is open now.
        unsafe { d.cmd_copy_image(cb, from.image, vk::ImageLayout::GENERAL, to.image, vk::ImageLayout::GENERAL, &[region]) };
    }
    crate::tex::image::full_barrier(d, cb);
    s.stats.host_barriers += 2;
    s.stats.host_calls += 4;
    s.work = true;
    let mut ours = pairs.into_iter().map(|p| p.1);
    Ok([ours.next().ok_or("no copy")?, ours.next().ok_or("no copy")?])
}

/// `LGX_FSR_KEEP=<folder>`: the folder, at the 300th and the 2,000th call of a run.
fn kept() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let dir = DIR.get_or_init(|| std::env::var_os("LGX_FSR_KEEP").filter(|d| !d.is_empty()).map(PathBuf::from)).as_deref()?;
    matches!(CALLS.fetch_add(1, Ordering::Relaxed) + 1, 300 | 2000).then_some(dir)
}

/// Copies what the library was given and made (mip 0, slice 0) to buffers, behind a full barrier, and writes them into `dir`
/// once the card is done: `<call>-<place>-<width>x<height>-<VkFormat>.bin`.
fn keep(dir: &'static Path, host: &crate::host::Host, cb: vk::CommandBuffer, images: &[Option<Arc<CardImage>>]) {
    static KEPT: AtomicU32 = AtomicU32::new(0);
    let call = KEPT.fetch_add(1, Ordering::Relaxed);
    for (place, img) in images.iter().enumerate() {
        let Some(img) = img else { continue };
        let Some((bytes, aspect)) = crate::tex::look::texel(img.format) else {
            tracing::warn!(place, format = ?img.format, "lgx: an upscaler's texture in a format that is not kept");
            continue;
        };
        let len = u64::from(img.extent.width) * u64::from(img.extent.height) * bytes;
        let Ok(out) = lgx_vk::HostBuffer::new(&host.dev, len, vk::BufferUsageFlags::TRANSFER_DST, false) else { continue };
        let region = vk::BufferImageCopy {
            image_subresource: vk::ImageSubresourceLayers { aspect_mask: aspect, mip_level: 0, base_array_layer: 0, layer_count: 1 },
            image_extent: vk::Extent3D { depth: 1, ..img.extent },
            ..Default::default()
        };
        // SAFETY: a recording command buffer outside a pass; the image is in GENERAL and lives as long as the title's list; the
        // buffer holds the region and lives until the card is done.
        unsafe { host.dev.raw.cmd_copy_image_to_buffer(cb, img.image, vk::ImageLayout::GENERAL, out.buffer, &[region]) };
        let to = dir.join(format!("{call}-{place}-{}x{}-{}.bin", img.extent.width, img.extent.height, img.format.as_raw()));
        later(Box::new(move || {
            let out = &out;
            // SAFETY: the buffer is mapped, `len` bytes long, and written by now.
            let written = std::fs::write(&to, unsafe { std::slice::from_raw_parts(out.ptr, len as usize) });
            tracing::info!(file = %to.display(), ?written, "lgx: an upscaler's texture kept");
        }));
    }
    crate::tex::image::full_barrier(&host.dev.raw, cb);
}

impl super::ListState {
    /// Another library recorded into the command buffer, between two full barriers: nothing that was bound is known.
    fn foreign_recorded(&mut self) {
        self.all_in_order();
        self.drew_outside();
        self.c.resend();
        self.held.forget();
    }
}

/// What was last sent to [`lgx_vk::Device::makes`], beside the lists.
static BESIDE: Mutex<Option<(Arc<lgx_vk::submit::Timeline>, u64)>> = Mutex::new(None);

pub(crate) fn sent_beside(timeline: &Arc<lgx_vk::submit::Timeline>, point: u64) {
    *BESIDE.lock().unwrap_or_else(|e| e.into_inner()) = Some((timeline.clone(), point));
}

/// Runs `f` once the card is past every list opened so far, and what runs beside them: what those may use is let go there.
pub fn later(f: Box<dyn FnOnce() + Send>) {
    let beside = BESIDE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    behind(beside, f);
}

fn behind(beside: Option<(Arc<lgx_vk::submit::Timeline>, u64)>, f: Box<dyn FnOnce() + Send>) {
    crate::mem::retire::retire(crate::mem::retire::Thing::Run(Box::new(move |_| {
        // (Nearly always long done: it is sent with the frame's present. Else, and on a lost card, it is looked at again.)
        let waits = beside.as_ref().is_some_and(|(timeline, point)| {
            let at = timeline.completed();
            at < *point || at == lgx_vk::submit::LOST
        });
        if waits { behind(beside, f) } else { f() }
    })));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rec::ListState;

    #[test]
    fn nothing_bound_is_taken_for_known_behind_another_librarys_work() {
        let mut s = ListState::new(0);
        (s.g.applied, s.c.applied, s.heaps_set) = (7, 9, true);
        s.g.user[3] = 5;
        s.foreign_recorded();
        assert_eq!((s.g.applied, s.c.applied, s.heaps_set), (0, 0, false));
        assert_eq!(s.g.user[3], 5, "the title's own state stays");
    }

    #[test]
    fn a_list_that_is_not_ours_is_left_alone() {
        assert!(record(0, &[0usize; 2], 1, |_, _| ()).is_err());
        assert!(record_viewed(0, &[0usize; 4], true, |_, _| ()).is_err());
    }

    #[test]
    fn functions_of_extensions_are_found_by_what_they_became() {
        assert_eq!(without_khr(c"vkGetBufferMemoryRequirements2KHR").unwrap().as_c_str(), c"vkGetBufferMemoryRequirements2");
        assert!(without_khr(c"vkCmdWriteBufferMarkerAMD").is_none());
    }
}

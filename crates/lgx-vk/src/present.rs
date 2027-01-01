//! Present: a VK_KHR_win32_surface swapchain on an existing window (the title's).

use crate::submit::{SemOp, image_barrier};
use crate::{Device, Error, Result};
use ash::vk;
use std::sync::Arc;

/// Nanoseconds a present waits for an image.
const PATIENCE: u64 = 100_000_000;

/// HDR10 output: ten bits, BT.2020 primaries, the PQ curve.
const HDR10: vk::SurfaceFormatKHR = vk::SurfaceFormatKHR { format: vk::Format::A2B10G10R10_UNORM_PACK32, color_space: vk::ColorSpaceKHR::HDR10_ST2084_EXT };

/// Whether a swapchain on `hwnd` can be HDR10 now (the driver offers it while HDR is on for the window's screen).
///
/// # Safety
/// `hwnd` must be a live window of this process.
pub unsafe fn hdr10_offered(dev: &Device, hinstance: isize, hwnd: isize) -> bool {
    let ci = vk::Win32SurfaceCreateInfoKHR::default().hinstance(hinstance).hwnd(hwnd);
    // SAFETY: as the caller says; the surface is destroyed here and has no swapchain.
    unsafe {
        let Ok(surface) = dev.win32_surface.create_win32_surface(&ci, None) else { return false };
        let formats = dev.surface.get_physical_device_surface_formats(dev.pd, surface);
        dev.surface.destroy_surface(surface, None);
        formats.is_ok_and(|f| f.contains(&HDR10))
    }
}

pub struct Swapchain {
    dev: Arc<Device>,
    pub surface: vk::SurfaceKHR,
    pub raw: vk::SwapchainKHR,
    pub images: Vec<vk::Image>,
    pub views: Vec<vk::ImageView>,
    pub format: vk::SurfaceFormatKHR,
    pub extent: vk::Extent2D,
    pub vsync: bool,
    /// HDR10 is taken whenever the surface offers it.
    want_hdr: bool,
    /// One per acquire in flight (images + 1), used round robin.
    acquired: Vec<vk::Semaphore>,
    /// One per image: signalled by the submission that draws it, waited by the present.
    rendered: Vec<vk::Semaphore>,
    next: usize,
    /// Images beside the usual ones ([`Swapchain::hold_more`]).
    more: u32,
    /// The format taken first, where the surface offers it.
    like: Option<vk::Format>,
}

/// A picture in card memory, of a swapchain's format and size ([`Swapchain::picture`]), drawn now and shown later.
pub struct Picture {
    dev: Arc<Device>,
    pub image: vk::Image,
    memory: vk::DeviceMemory,
    pub view: vk::ImageView,
    pub format: vk::Format,
    pub extent: vk::Extent2D,
}

impl Picture {
    /// For the graphics queue and that of [`Device::shows`] both.
    pub fn new(dev: &Arc<Device>, format: vk::Format, extent: vk::Extent2D) -> Result<Picture> {
        let d = &dev.raw;
        let mut made = Picture { dev: dev.clone(), image: vk::Image::null(), memory: vk::DeviceMemory::null(), view: vk::ImageView::null(), format, extent };
        let families: Vec<u32> = std::iter::once(dev.gfx.family).chain(dev.shows.as_ref().map(|q| q.family)).collect();
        let mut usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::SAMPLED;
        if format == vk::Format::R8G8B8A8_UNORM {
            // (Programs write it too: every card's storage format.)
            usage |= vk::ImageUsageFlags::STORAGE;
        }
        let size = vk::Extent3D { width: extent.width, height: extent.height, depth: 1 };
        let mut ci = vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(format).extent(size).mip_levels(1).array_layers(1).samples(vk::SampleCountFlags::TYPE_1).usage(usage);
        if families.len() > 1 {
            ci = ci.sharing_mode(vk::SharingMode::CONCURRENT).queue_family_indices(&families);
        }
        // SAFETY: a live device; what was made before a failure goes with `made`.
        unsafe {
            made.image = d.create_image(&ci, None)?;
            let req = d.get_image_memory_requirements(made.image);
            let ty = dev.mem_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or(Error::NoMemoryType)?;
            let info = vk::MemoryAllocateInfo::default().allocation_size(req.size).memory_type_index(ty);
            made.memory = crate::ledger::allocate(d, &dev.mem_props, &info, crate::ledger::Owner::Images)?;
            d.bind_image_memory(made.image, made.memory, 0)?;
            let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
            made.view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(made.image).view_type(vk::ImageViewType::TYPE_2D).format(format).subresource_range(range), None)?;
        }
        Ok(made)
    }

    pub fn is(&self, format: vk::Format, extent: vk::Extent2D) -> bool {
        (self.format, self.extent) == (format, extent)
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: ours; whoever has it lets it go once the card is done with it.
        unsafe {
            self.dev.raw.destroy_image_view(self.view, None);
            self.dev.raw.destroy_image(self.image, None);
            if self.memory != vk::DeviceMemory::null() {
                crate::ledger::free(&self.dev.raw, self.memory);
            }
        }
    }
}

/// Shows [`Picture`]s on a swapchain from a thread of its own, one after another. Each takes its image of the swapchain only
/// when it is shown: Mesa's driver has no more than two out at a time on Windows, and they are shown in the order of its own
/// (`wsi_win32_acquire_next_image`). On [`Device::shows`] where the window takes pictures from it, so that none waits for the
/// title's next frame.
///
/// While there is one the swapchain is not used by others; it goes before the swapchain is made again.
pub struct Screen {
    dev: Arc<Device>,
    apart: bool,
    chain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    acquired: Vec<vk::Semaphore>,
    rendered: Vec<vk::Semaphore>,
    next: usize,
    extent: vk::Extent2D,
    pool: vk::CommandPool,
    cb: vk::CommandBuffer,
    done: vk::Fence,
    /// The image of the swapchain that is drawn and not shown yet.
    drawn: Option<u32>,
}

// SAFETY: Vulkan handles, used by the one thread that has it.
unsafe impl Send for Screen {}

impl Screen {
    /// Draws `picture` (GENERAL layout), made by the card once `made` has reached its value, for the next [`Screen::flip`].
    /// Ahead of its time: the card may have much else to do first. Each is flipped before the next is drawn.
    pub fn draw(&mut self, picture: &Picture, made: (vk::Semaphore, u64)) -> Result<()> {
        use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
        let d = &self.dev.raw;
        let queue = self.dev.shows.as_ref().filter(|_| self.apart).unwrap_or(&self.dev.gfx);
        let acquired = self.acquired[self.next % self.acquired.len()];
        // SAFETY: the live swapchain, which this thread alone uses, and objects of ours the card is done with.
        unsafe {
            let (index, _) = self.dev.swapchain.acquire_next_image(self.chain, PATIENCE, acquired, vk::Fence::null())?;
            self.next += 1;
            let (to, rendered) = (self.images[index as usize], self.rendered[index as usize]);
            d.begin_command_buffer(self.cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            let colour = vk::ImageAspectFlags::COLOR;
            image_barrier(d, self.cb, to, colour, (L::UNDEFINED, S::ALL_COMMANDS, A::NONE), (L::TRANSFER_DST_OPTIMAL, S::ALL_COMMANDS, A::TRANSFER_WRITE));
            let layers = vk::ImageSubresourceLayers { aspect_mask: colour, mip_level: 0, base_array_layer: 0, layer_count: 1 };
            let extent = vk::Extent3D { width: self.extent.width, height: self.extent.height, depth: 1 };
            let copy = vk::ImageCopy { src_subresource: layers, dst_subresource: layers, extent, ..Default::default() };
            d.cmd_copy_image(self.cb, picture.image, L::GENERAL, to, L::TRANSFER_DST_OPTIMAL, &[copy]);
            image_barrier(d, self.cb, to, colour, (L::TRANSFER_DST_OPTIMAL, S::ALL_COMMANDS, A::TRANSFER_WRITE), (L::PRESENT_SRC_KHR, S::ALL_COMMANDS, A::NONE));
            d.end_command_buffer(self.cb)?;
            let at = |sem| vk::SemaphoreSubmitInfo::default().semaphore(sem).stage_mask(S::ALL_COMMANDS);
            let (cbs, waits, signals) = ([vk::CommandBufferSubmitInfo::default().command_buffer(self.cb)], [at(acquired), at(made.0).value(made.1)], [at(rendered)]);
            let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbs).wait_semaphore_infos(&waits).signal_semaphore_infos(&signals);
            d.queue_submit2(*queue.raw.lock().unwrap_or_else(|e| e.into_inner()), &[submit], self.done)?;
            self.drawn = Some(index);
        }
        Ok(())
    }

    /// Shows what [`Screen::draw`] drew, now. Behind it the card is done with the picture. Ok(false): the swapchain is to be
    /// made again.
    pub fn flip(&mut self) -> Result<bool> {
        let Some(index) = self.drawn.take() else { return Ok(true) };
        let queue = self.dev.shows.as_ref().filter(|_| self.apart).unwrap_or(&self.dev.gfx);
        // SAFETY: as in `draw`, which took the image; the fence is that of its submission.
        unsafe {
            let shown = self.present(*queue.raw.lock().unwrap_or_else(|e| e.into_inner()), index);
            self.dev.raw.wait_for_fences(&[self.done], true, u64::MAX)?;
            self.dev.raw.reset_fences(&[self.done])?;
            shown
        }
    }

    /// # Safety
    /// `index` is drawn, and the queue held.
    unsafe fn present(&self, queue: vk::Queue, index: u32) -> Result<bool> {
        // SAFETY: as the caller says.
        unsafe { show(&self.dev, queue, self.chain, index, self.rendered[index as usize]) }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: ours; the card is done with the last picture shown.
        unsafe {
            self.dev.raw.destroy_fence(self.done, None);
            self.dev.raw.destroy_command_pool(self.pool, None);
        }
    }
}

/// Ok(false): suboptimal.
///
/// # Safety
/// An image of the live swapchain, acquired and drawn; the swapchain and the queue are held.
unsafe fn show(dev: &Device, queue: vk::Queue, chain: vk::SwapchainKHR, index: u32, rendered: vk::Semaphore) -> Result<bool> {
    let (waits, chains, idx) = ([rendered], [chain], [index]);
    let pi = vk::PresentInfoKHR::default().wait_semaphores(&waits).swapchains(&chains).image_indices(&idx);
    // SAFETY: as the caller says.
    unsafe { dev.swapchain.queue_present(queue, &pi) }.map(|suboptimal| !suboptimal).map_err(Into::into)
}

/// An image to draw this frame.
pub struct Backbuffer {
    pub index: u32,
    pub image: vk::Image,
    pub view: vk::ImageView,
    /// Wait on this before writing the image (pass to `Submitter::submit` as a wait).
    pub acquired: SemOp,
    /// Signal this when done (pass as a signal), then call [`Swapchain::present`].
    pub rendered: SemOp,
}

impl Swapchain {
    /// A swapchain on `hwnd` (of module `hinstance`).
    ///
    /// # Safety
    /// `hwnd` must be a live window of this process and outlive the swapchain.
    pub unsafe fn new(dev: &Arc<Device>, hinstance: isize, hwnd: isize, size: (u32, u32), vsync: bool) -> Result<Swapchain> {
        // SAFETY: as the caller says.
        unsafe { Self::with_hdr(dev, hinstance, hwnd, size, vsync, false) }
    }

    /// As [`Swapchain::new`]; with `want_hdr`, HDR10 where the surface offers it ([`Swapchain::hdr10`] says).
    ///
    /// # Safety
    /// As [`Swapchain::new`].
    pub unsafe fn with_hdr(dev: &Arc<Device>, hinstance: isize, hwnd: isize, size: (u32, u32), vsync: bool, want_hdr: bool) -> Result<Swapchain> {
        let ci = vk::Win32SurfaceCreateInfoKHR::default().hinstance(hinstance).hwnd(hwnd);
        let surface = unsafe { dev.win32_surface.create_win32_surface(&ci, None)? };
        if !unsafe { dev.surface.get_physical_device_surface_support(dev.pd, dev.gfx.family, surface)? } {
            unsafe { dev.surface.destroy_surface(surface, None) };
            return Err(Error::NoDevice("the graphics queue cannot present to this window".into()));
        }
        let mut s = Swapchain {
            dev: dev.clone(),
            surface,
            raw: vk::SwapchainKHR::null(),
            images: Vec::new(),
            views: Vec::new(),
            format: vk::SurfaceFormatKHR::default(),
            extent: vk::Extent2D::default(),
            vsync,
            want_hdr,
            acquired: Vec::new(),
            rendered: Vec::new(),
            next: 0,
            more: 0, like: None,
        };
        s.recreate(size)?;
        Ok(s)
    }

    /// Made again with `more` images beside the usual ones.
    pub fn hold_more(&mut self, more: u32, like: Option<vk::Format>, size: (u32, u32)) -> Result<()> {
        self.more = more;
        self.like = like;
        self.recreate(size)
    }

    /// (Re)builds the swapchain for a new window size.
    pub fn recreate(&mut self, size: (u32, u32)) -> Result<()> {
        let dev = self.dev.clone();
        let (si, sw) = (&dev.surface, &dev.swapchain);
        unsafe {
            dev.wait_idle();
            let caps = si.get_physical_device_surface_capabilities(dev.pd, self.surface)?;
            let formats = si.get_physical_device_surface_formats(dev.pd, self.surface)?;
            let modes = si.get_physical_device_surface_present_modes(dev.pd, self.surface)?;
            self.format = surface_format(&formats, self.want_hdr, self.like);
            self.extent = if caps.current_extent.width != u32::MAX {
                caps.current_extent
            } else {
                vk::Extent2D {
                    width: size.0.clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                    height: size.1.clamp(caps.min_image_extent.height, caps.max_image_extent.height),
                }
            };
            let mailbox = std::env::var("LGX_MAILBOX").is_ok_and(|v| v.trim() == "1");
            let mode = present_mode(&modes, self.vsync, mailbox);
            let count = image_count(mode, caps.min_image_count + self.more, caps.max_image_count);
            tracing::info!(?mode, vsync = self.vsync, ?modes, count, "lgx: selected Vulkan present mode");
            let old = self.raw;
            let ci = vk::SwapchainCreateInfoKHR::default()
                .surface(self.surface)
                .min_image_count(count)
                .image_format(self.format.format)
                .image_color_space(self.format.color_space)
                .image_extent(self.extent)
                .image_array_layers(1)
                .image_usage((vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::STORAGE) & caps.supported_usage_flags)
                .pre_transform(caps.current_transform)
                .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
                .present_mode(mode)
                .clipped(true)
                .old_swapchain(old);
            self.raw = match sw.create_swapchain(&ci, None) {
                Ok(raw) => raw,
                // (HDR10 offered and then refused: SDR from now on, which the planes are converted for.)
                Err(e) if self.format == HDR10 => {
                    tracing::warn!(error = %e, "lgx: no HDR10 swapchain; presenting SDR");
                    // (The failed call retired the old one: it cannot be handed over again.)
                    self.destroy_views();
                    sw.destroy_swapchain(old, None);
                    self.raw = vk::SwapchainKHR::null();
                    self.want_hdr = false;
                    return self.recreate(size);
                }
                Err(e) => return Err(e.into()),
            };
            self.destroy_views();
            if old != vk::SwapchainKHR::null() {
                sw.destroy_swapchain(old, None);
            }
            self.images = sw.get_swapchain_images(self.raw)?;
            let texel = if self.format.format == vk::Format::R16G16B16A16_SFLOAT { 8 } else { 4 };
            let bytes = self.images.len() as u64 * u64::from(self.extent.width) * u64::from(self.extent.height) * texel;
            crate::ledger::SWAPCHAIN_BYTES.store(bytes, std::sync::atomic::Ordering::Relaxed);
            for &img in &self.images {
                let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };
                self.views.push(dev.raw.create_image_view(
                    &vk::ImageViewCreateInfo::default().image(img).view_type(vk::ImageViewType::TYPE_2D).format(self.format.format).subresource_range(range),
                    None,
                )?);
            }
            for _ in 0..self.images.len() + 1 {
                self.acquired.push(dev.raw.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?);
            }
            for _ in 0..self.images.len() {
                self.rendered.push(dev.raw.create_semaphore(&vk::SemaphoreCreateInfo::default(), None)?);
            }
        }
        Ok(())
    }

    /// Whether the images are PQ values in BT.2020, not sRGB ones.
    pub fn hdr10(&self) -> bool {
        self.format.color_space == vk::ColorSpaceKHR::HDR10_ST2084_EXT
    }

    fn destroy_views(&mut self) {
        unsafe {
            for v in self.views.drain(..) {
                self.dev.raw.destroy_image_view(v, None);
            }
            for s in self.acquired.drain(..).chain(self.rendered.drain(..)) {
                self.dev.raw.destroy_semaphore(s, None);
            }
        }
    }

    /// The next image, waited for at most [`PATIENCE`] (Err(TIMEOUT)): other threads need what the caller holds.
    /// Err(ERROR_OUT_OF_DATE_KHR): call [`Swapchain::recreate`].
    pub fn acquire(&mut self) -> Result<Backbuffer> {
        let sem = self.acquired[self.next % self.acquired.len()];
        self.next += 1;
        let (index, _suboptimal) = unsafe { self.dev.swapchain.acquire_next_image(self.raw, PATIENCE, sem, vk::Fence::null())? };
        Ok(self.backbuffer(index, sem))
    }

    /// What shows pictures on it from another thread.
    pub fn screen(&self) -> Result<Screen> {
        let (dev, d) = (self.dev.clone(), &self.dev.raw);
        // SAFETY: plain calls and creation on the live device.
        unsafe {
            let takes = |family| dev.surface.get_physical_device_surface_support(dev.pd, family, self.surface).unwrap_or(false);
            let apart = dev.shows.as_ref().filter(|q| takes(q.family));
            let family = apart.unwrap_or(&dev.gfx).family;
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)?;
            let mut made = Screen {
                drawn: None,
                apart: apart.is_some(),
                chain: self.raw,
                images: self.images.clone(),
                acquired: self.acquired.clone(),
                rendered: self.rendered.clone(),
                next: self.next,
                extent: self.extent,
                pool,
                cb: vk::CommandBuffer::null(),
                done: vk::Fence::null(),
                dev: dev.clone(),
            };
            made.cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1))?[0];
            made.done = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
            tracing::info!(own_queue = made.apart, "lgx: pictures are shown from a thread of their own");
            Ok(made)
        }
    }

    /// A picture for [`Screen::show`], with nothing in it.
    pub fn picture(&self) -> Result<Picture> {
        Picture::new(&self.dev, self.format.format, self.extent)
    }

    /// Whether `picture` is as [`Swapchain::picture`] makes them now.
    pub fn takes(&self, picture: &Picture) -> bool {
        picture.is(self.format.format, self.extent)
    }

    fn backbuffer(&self, index: u32, sem: vk::Semaphore) -> Backbuffer {
        let i = index as usize;
        Backbuffer {
            index,
            image: self.images[i],
            view: self.views[i],
            acquired: SemOp { sem, value: 0, stages: vk::PipelineStageFlags2::ALL_COMMANDS },
            rendered: SemOp { sem: self.rendered[i], value: 0, stages: vk::PipelineStageFlags2::ALL_COMMANDS },
        }
    }

    /// Presents `bb` after its rendered semaphore. Ok(false): suboptimal, recreate soon.
    pub fn present(&self, bb: &Backbuffer) -> Result<bool> {
        let q = self.dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: an image of ours, acquired and drawn; the queue is held.
        unsafe { show(&self.dev, *q, self.raw, bb.index, bb.rendered.sem) }
    }

    /// Records the transition of a backbuffer, or a [`Picture`], from undefined to `layout` (the frame's writes follow).
    pub fn begin_image(&self, cb: vk::CommandBuffer, image: vk::Image, layout: vk::ImageLayout) {
        image_barrier(
            &self.dev.raw,
            cb,
            image,
            vk::ImageAspectFlags::COLOR,
            (vk::ImageLayout::UNDEFINED, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::NONE),
            (layout, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE),
        );
    }

    /// Records the transition of a backbuffer from `layout` to present.
    pub fn end_image(&self, cb: vk::CommandBuffer, bb: &Backbuffer, layout: vk::ImageLayout) {
        image_barrier(
            &self.dev.raw,
            cb,
            bb.image,
            vk::ImageAspectFlags::COLOR,
            (layout, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE),
            (vk::ImageLayout::PRESENT_SRC_KHR, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::NONE),
        );
    }
}

impl Drop for Swapchain {
    fn drop(&mut self) {
        self.dev.wait_idle();
        self.destroy_views();
        unsafe {
            self.dev.swapchain.destroy_swapchain(self.raw, None);
            self.dev.surface.destroy_surface(self.surface, None);
        }
    }
}

fn surface_format(formats: &[vk::SurfaceFormatKHR], hdr: bool, like: Option<vk::Format>) -> vk::SurfaceFormatKHR {
    let sdr = |f: &&vk::SurfaceFormatKHR| f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR;
    (hdr && formats.contains(&HDR10))
        .then_some(HDR10)
        .or_else(|| formats.iter().filter(sdr).copied().find(|f| Some(f.format) == like))
        .or_else(|| formats.iter().filter(sdr).copied().find(|f| f.format == vk::Format::B8G8R8A8_UNORM))
        .or_else(|| formats.iter().filter(sdr).copied().find(|f| f.format == vk::Format::R8G8B8A8_UNORM))
        .unwrap_or(formats[0])
}

#[test]
fn hdr10_is_taken_only_when_wanted_and_offered() {
    let srgb = |format| vk::SurfaceFormatKHR { format, color_space: vk::ColorSpaceKHR::SRGB_NONLINEAR };
    let sdr = [srgb(vk::Format::B8G8R8A8_UNORM), srgb(vk::Format::R8G8B8A8_UNORM)];
    let both = [sdr[0], sdr[1], HDR10];
    let rgba = Some(vk::Format::R8G8B8A8_UNORM);
    assert_eq!(surface_format(&both, true, rgba), HDR10);
    assert_eq!(surface_format(&both, false, None), sdr[0]);
    assert_eq!(surface_format(&sdr, true, None), sdr[0]);
    assert_eq!(surface_format(&sdr, false, rgba), sdr[1]);
}

/// With synchronized display and a slow compositor, allow replacing a pending image without tearing.
fn present_mode(modes: &[vk::PresentModeKHR], vsync: bool, mailbox: bool) -> vk::PresentModeKHR {
    use vk::PresentModeKHR as Mode;
    if !vsync && modes.contains(&Mode::IMMEDIATE) {
        Mode::IMMEDIATE
    } else if (!vsync || mailbox) && modes.contains(&Mode::MAILBOX) {
        Mode::MAILBOX
    } else {
        Mode::FIFO
    }
}

fn image_count(mode: vk::PresentModeKHR, min: u32, max: u32) -> u32 {
    let requested = min.saturating_add(1);
    let n = if mode == vk::PresentModeKHR::MAILBOX { requested.max(3) } else { requested };
    if max == 0 { n } else { n.min(max) }
}

#[test]
fn presentation_respects_tearing_and_supported_modes() {
    use vk::PresentModeKHR as Mode;
    let modes = [Mode::FIFO, Mode::MAILBOX, Mode::IMMEDIATE];
    assert_eq!(present_mode(&modes, true, false), Mode::FIFO);
    assert_eq!(present_mode(&modes, true, true), Mode::MAILBOX);
    assert_eq!(present_mode(&modes[..1], true, true), Mode::FIFO);
    assert_eq!(present_mode(&modes, false, true), Mode::IMMEDIATE);
    assert_eq!(present_mode(&modes[..2], false, false), Mode::MAILBOX);
    assert_eq!(present_mode(&modes[..1], false, false), Mode::FIFO);
    assert_eq!(image_count(Mode::MAILBOX, 1, 0), 3);
    assert_eq!(image_count(Mode::MAILBOX, 2, 2), 2);
    assert_eq!(image_count(Mode::FIFO, 2, 0), 3);
}

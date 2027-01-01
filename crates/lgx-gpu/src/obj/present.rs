//! The present side of the object model: the device's frame-interval methods (slots 78-81,
//! 0x270-0x288) over the pacing policy ([`crate::pacing`]). The slots and the title's calls are described there.

use super::{HRESULT, S_OK, This};
use crate::pacing::{StatEntry, pacing};

/// Device `SetFrameIntervalX(output, length_us, period, flags)` (0x270).
pub(crate) extern "system" fn set_frame_interval(_: This, _output: This, length_us: u32, period: u32, _flags: u32) -> HRESULT {
    pacing().set_interval(length_us, period);
    S_OK
}

/// Device `ScheduleFrameEventX(kind, offset_us, list, flags)` (0x278).
pub(crate) extern "system" fn schedule_frame_event(_: This, kind: u32, offset_us: u32, _list: *const u8, _flags: u32) -> HRESULT {
    pacing().schedule(kind, offset_us);
    S_OK
}

/// Device `WaitFrameEventX(kind, timeout_ms, list, flags, token*)` (0x280): an origin wait hands out a frame token,
/// a flip wait waits for the present of the token it is given.
pub(crate) extern "system" fn wait_frame_event(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    crate::pacing::wait(pacing(), kind, timeout_ms, flags, token)
}

/// Device `GetFrameStatisticsX(token, kinds, count*, entries*)` (0x288): `*count` entries in, written out.
pub(crate) extern "system" fn frame_statistics(_: This, token: u64, kinds: u32, count: *mut u32, out: *mut StatEntry) -> HRESULT {
    if count.is_null() || out.is_null() {
        return super::E_POINTER;
    }
    // SAFETY: checked non-null; the title passes how many entries its array holds, and the array.
    let entries = unsafe { std::slice::from_raw_parts_mut(out, count.read() as usize) };
    let n = pacing().statistics(token, kinds, entries);
    // SAFETY: as above.
    unsafe { count.write(n as u32) };
    S_OK
}

// PresentX (queue 0xf0, newer 0x100). The title's submit thread 0x142481E90 calls it once per frame, after the flip
// wait: one 72-byte plane per shown resource {token = the frame token, count 1, resources = &resource, source = rect
// from the command's width and height, placement = the constant at 0x146159CC0 (the whole output), colour space = the
// command's dword}, parameters 32 bytes with the dword at +24 = (byte 62 of the command == 0) (meaning U). PC and
// Series X give one plane, Series S two (KB).

/// A PresentX plane (72 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Plane {
    pub token: u64,
    pub count: u32,
    pub resources: *const This,
    pub source: *const [i32; 4],
    pub placement: *const [f32; 4],
    pub colour_space: u32,
    pub scale_filter: u32,
    pub extended_count: u32,
    pub extended: *const u32,
    pub flags: u32,
}

/// PresentX's parameters (32 bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct PresentParams {
    pub immediate_threshold_percent: f32,
    pub views: u32,
    pub extended_count: u32,
    pub extended: *const u32,
    pub flags: u32,
}

const _: () = assert!(size_of::<Plane>() == 72 && size_of::<PresentParams>() == 32);
const _: () = assert!(std::mem::offset_of!(Plane, colour_space) == 40 && std::mem::offset_of!(PresentParams, flags) == 24);

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;
use lgx_present::swap::Window;
use lgx_vk::present::Swapchain;
use lgx_vk::submit::Timeline;

use super::once;

pub mod between;
mod paced;
mod panels;
mod planes;

static AUTHORIZE_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn profile_waits() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_PRESENT_TIMES"))
}

pub fn overlay_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| larp_core::switch::on_or("LGX_OVERLAY", true))
}

/// Whether the planes after a present's first one are laid over it ([`planes`]).
fn planes_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| larp_core::switch::on("LGX_PLANES"))
}

/// Images of the swapchain beside the usual ones with frame generation: up to four are drawn at a time.
const MORE_IMAGES: u32 = 4;
/// How long a present waits for an image while others are still to be shown.
const IMAGE_PATIENCE: Duration = Duration::from_millis(100);

/// The presenter, made at the first present; `None` after it could not be made.
static PRESENTER: Mutex<Option<Option<Presenter>>> = Mutex::new(None);
static WINDOW: OnceLock<Window> = OnceLock::new();

/// A plane's `colour_space` when its values are PQ in BT.2020: DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020.
const PLANE_PQ: u32 = 12;

/// Whether a present will go out as HDR10: asked for (`LARP_HDR=1`), and offered for the title's window. The title is
/// told HDR is on only then. False before the window is known ([`use_window`]) and without a card.
pub fn hdr10_offered() -> bool {
    if !lgx_present::hdr::hdr_enabled() {
        return false;
    }
    let (Some(host), Some(Window::Title { hwnd })) = (crate::host::vk(), WINDOW.get().cloned()) else {
        once!(warn, "lgx: HDR asked about before the title's window or the card was there; answering SDR");
        return false;
    };
    // SAFETY: the process's own module handle; the title's window lives for the run.
    unsafe {
        let hinstance = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) as isize;
        lgx_vk::present::hdr10_offered(&host.dev, hinstance, hwnd as isize)
    }
}

/// The window the presenter opens its swapchain on (before the first present): the title's own window in a run.
/// Only the first call counts.
pub fn use_window(window: Window) {
    let _ = WINDOW.set(window);
}

/// The pacing's view of the presenter's timeline: point n is present n done on the card.
struct PresentPoints(Arc<Timeline>);

impl crate::pacing::Points for PresentPoints {
    fn reached(&self, point: u64, timeout: Duration) -> bool {
        self.0.completed() >= point || self.0.wait(point, timeout.as_nanos() as u64)
    }
}

/// A Vulkan swapchain on the title's window, the plane copied into it with a scaling blit.
pub struct Presenter {
    swap: Swapchain,
    panels: panels::Panels,
    /// Draws the planes over the first (made when there is one; none after it could not be).
    over: Option<Option<planes::Over>>,
    hwnd: isize,
    /// The window's size the swapchain was last made for.
    made_for: (u32, u32),
    pool: vk::CommandPool,
    /// Command buffers and the point after which each is free again.
    cbs: Vec<(vk::CommandBuffer, u64)>,
    timeline: Arc<Timeline>,
    next: u64,
    waits: [u64; 2],
    /// Shows the pictures in their time, with frame generation; none: each is shown as it is handed in.
    paced: Option<paced::Paced>,
    more: u32,
    between: between::Between,
}

// SAFETY: Vulkan handles, used under the presenter's lock.
unsafe impl Send for Presenter {}

fn client_size(hwnd: isize) -> (u32, u32) {
    let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: a live window of this process and a local rectangle.
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd as _, &mut r) };
    (((r.right - r.left).max(1)) as u32, ((r.bottom - r.top).max(1)) as u32)
}

/// Whether the swapchain is made anew as the window is `now` and it was made for `was`; not for a minimised one, which has no size.
fn resized(was: (u32, u32), now: (u32, u32)) -> bool {
    now != was && now.0 > 1 && now.1 > 1
}

fn make_presenter() -> Option<Presenter> {
    let host = crate::host::vk()?;
    let Some(Window::Title { hwnd }) = WINDOW.get().cloned() else {
        once!(warn, "lgx: no title window given; presents show nothing (the Vulkan presenter opens no window of its own)");
        return None;
    };
    let hwnd = hwnd as isize;
    // SAFETY: the process's own module handle.
    let hinstance = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null()) } as isize;
    let menu = larp_core::switch::on("LGX_MENU_PACING");
    let tearing = menu && larp_core::switch::on("LARP_TEARING");
    let vsync = (menu && larp_core::switch::on("LARP_NO_TEARING")) || !larp_core::switch::on_or("LGX_NO_VSYNC", tearing);
    // SAFETY: the title's window lives for the run.
    let swap = match unsafe { Swapchain::with_hdr(&host.dev, hinstance, hwnd, client_size(hwnd), vsync, lgx_present::hdr::hdr_enabled()) } {
        Ok(s) => s,
        Err(e) => {
            tracing::error!("lgx: no swapchain: {e}");
            return None;
        }
    };
    let d = &host.dev.raw;
    // SAFETY: a pool on the graphics family, owned by the presenter.
    let pool = unsafe {
        d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.gfx.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)
    }
    .ok()?;
    let timeline = Arc::new(Timeline::new(&host.dev, 0).ok()?);
    crate::mem::retire::lane(crate::mem::retire::PRESENT_LANE, timeline.sem);
    crate::pacing::pacing().use_points(Arc::new(PresentPoints(timeline.clone())));
    tracing::info!(width = swap.extent.width, height = swap.extent.height, format = ?swap.format.format,
        colour_space = ?swap.format.color_space, "lgx: Vulkan swapchain on the title's window");
    Some(Presenter { swap, panels: panels::Panels::default(), over: None, hwnd, made_for: client_size(hwnd), pool, cbs: Vec::new(), timeline, next: 0, waits: [0; 2], paced: None, more: 0, between: between::Between::default() })
}

impl Presenter {
    fn command_buffer(&mut self, d: &ash::Device, done: u64) -> Option<vk::CommandBuffer> {
        if let Some(i) = self.cbs.iter().position(|&(_, p)| p <= done) {
            let cb = self.cbs[i].0;
            self.cbs[i].1 = u64::MAX;
            return Some(cb);
        }
        // SAFETY: a command buffer of the presenter's pool.
        let cb = unsafe { d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(self.pool).command_buffer_count(1)) }.ok()?[0];
        self.cbs.push((cb, u64::MAX));
        Some(cb)
    }

    /// What draws planes on the swapchain's images as they are now.
    fn over(&mut self, dev: &Arc<lgx_vk::Device>) -> Option<&planes::Over> {
        let format = self.swap.format.format;
        if self.over.as_ref().is_some_and(|o| o.as_ref().is_some_and(|o| o.format != format)) {
            crate::sub::sender::all_sent();
            dev.wait_idle();
            self.over = None;
        }
        self.over
            .get_or_insert_with(|| {
                let made = planes::Over::new(dev, format);
                if let Err(e) = &made {
                    tracing::warn!(error = %e, "lgx: nothing to draw the planes of a present with; only the first is shown");
                }
                made.ok()
            })
            .as_ref()
    }

    fn acquire(&mut self) -> lgx_vk::Result<lgx_vk::present::Backbuffer> {
        if self.paced.is_some() { self.swap.acquire_beside(IMAGE_PATIENCE) } else { self.swap.acquire() }
    }

    /// The swapchain for the window as it is now, once nothing of the old one is still to be shown.
    fn recreate(&mut self) -> Result<(), String> {
        if let Some(paced) = &self.paced {
            paced.drain();
        }
        self.made_for = client_size(self.hwnd);
        self.swap.recreate(self.made_for).map_err(|e| e.to_string())
    }

    /// Frame generation goes on or off: the thread that shows the pictures in their time comes or goes, and the swapchain is
    /// made again with the images it needs. Without the thread it stays off, and is tried again at the next present.
    fn generation(&mut self, more: u32) -> Result<(), String> {
        if let Some(paced) = self.paced.take() {
            paced.drain();
        }
        if more != 0 {
            self.paced = paced::Paced::new(self.timeline.clone());
        }
        let on = self.paced.is_some();
        self.made_for = client_size(self.hwnd);
        let more = if on { more } else { 0 };
        self.swap.hold_more(more, self.made_for).map_err(|e| e.to_string())?;
        self.more = more;
        tracing::info!(on, "lgx: frame generation: the swapchain is made for it");
        Ok(())
    }

    /// Copies the first of `shown` (GENERAL, its rectangle or all of it) into the next swapchain image, lays the others
    /// over it and presents it; the point the present's copy reaches on the card.
    /// With `given`, pictures may also be made and shown between the last frame and this one.
    fn present(&mut self, shown: &[planes::Shown], given: Option<&between::Given>, now: Instant, apart: bool) -> Result<u64, String> {
        let ((image, rect, pq), later) = shown.split_first().ok_or("no plane")?;
        let host = crate::host::vk().ok_or("no card")?;
        let d = &host.dev.raw;
        let sample = profile_waits().then(Instant::now);
        let asked = between::asked();
        self.between.choose(asked.map(|(kind, _)| kind));
        let more = asked.map_or(0, |(_, n)| n.min(MORE_IMAGES));
        if more != self.more {
            self.generation(more)?;
        }
        // (A driver may go on with the old size, stretched, and say nothing: Alt+Enter changes it.)
        if self.paced.as_ref().is_some_and(paced::Paced::stale) || resized(self.made_for, client_size(self.hwnd)) {
            self.recreate()?;
        }
        let bb = match self.acquire() {
            Ok(bb) => bb,
            // (No image came free in time: this frame is not shown.)
            Err(e @ lgx_vk::Error::Vk(vk::Result::TIMEOUT | vk::Result::NOT_READY)) => return Err(e.to_string()),
            Err(_) => {
                self.recreate()?;
                self.acquire().map_err(|e| e.to_string())?
            }
        };
        let (step, mut moments, start) = if self.paced.is_some() {
            self.between.ready(image, rect.is_none_or(|r| whole(r, image.extent)) && !*pq && !self.swap.hdr10(), given, now)
        } else {
            (None, vec![1.0], 1.0)
        };
        let mut images = vec![bb];
        while images.len() < moments.len() {
            let Ok(next) = self.swap.acquire_beside(Duration::ZERO) else { break };
            images.push(next);
        }
        let generated = fit(&mut moments, images.len());
        let start = if generated == 0 && start > 0.0 { 1.0 } else { start };
        if let Some(t) = sample {
            self.waits[0] += t.elapsed().as_micros() as u64;
        }
        let done = self.timeline.completed();
        let cb = self.command_buffer(d, done).ok_or("no command buffer")?;
        let [l, t, r, b] = rect.unwrap_or([0, 0, image.extent.width as i32, image.extent.height as i32]);
        let src = [vk::Offset3D { x: l, y: t, z: 0 }, vk::Offset3D { x: r.max(l + 1), y: b.max(t + 1), z: 1 }];
        let dst = [vk::Offset3D::default(), vk::Offset3D { x: self.swap.extent.width as i32, y: self.swap.extent.height as i32, z: 1 }];
        let layers = vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
        let blit = vk::ImageBlit { src_subresource: layers, src_offsets: src, dst_subresource: layers, dst_offsets: dst };
        self.next += 1;
        let point = self.next;
        // SAFETY: a free command buffer of our pool, recorded and submitted here; the images live past the copy.
        unsafe {
            d.reset_command_buffer(cb, vk::CommandBufferResetFlags::empty()).map_err(|e| e.to_string())?;
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).map_err(|e| e.to_string())?;
            crate::rec::program_time::begins(cb);
            let made = match (step, given) {
                (Some(step), Some(given)) => {
                    self.between.record(d, cb, image, given, step, &moments[..generated], apart)
                }
                _ => Vec::new(),
            };
            let read = (vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::FRAGMENT_SHADER, vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::SHADER_SAMPLED_READ);
            lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, read.0, read.1);
            let extent = self.swap.extent;
            let hdr10 = self.swap.hdr10();
            // A first plane in the picture's own colour space is copied; one to be converted is drawn like the others.
            let convert = planes::way(*pq, hdr10) != planes::AS_IS && self.over(&host.dev).is_some();
            for (i, bb) in images.iter().enumerate() {
                let image = made.get(i).unwrap_or(image);
                self.swap.begin_image(cb, bb, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                if !convert {
                    d.cmd_blit_image(cb, image.image, vk::ImageLayout::GENERAL, bb.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[blit], vk::Filter::LINEAR);
                }
                let drawn_planes = if convert { shown } else { later };
                if !drawn_planes.is_empty() && let Some(over) = self.over(&host.dev) {
                    use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
                    let copied = (L::TRANSFER_DST_OPTIMAL, S::ALL_TRANSFER, A::TRANSFER_WRITE);
                    let drawn = (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE);
                    lgx_vk::submit::image_barrier(d, cb, bb.image, vk::ImageAspectFlags::COLOR, copied, drawn);
                    over.record(cb, bb.view, extent, drawn_planes, hdr10, lgx_present::hdr::paper_white(), convert);
                    lgx_vk::submit::image_barrier(d, cb, bb.image, vk::ImageAspectFlags::COLOR, drawn, copied);
                }
                if overlay_enabled() && (lgx_present::overlay::shown() || self.panels.active()) {
                    self.panels.record(&host.dev, cb, bb.image, self.swap.extent, self.swap.format.format, hdr10, self.hwnd as usize, done, point);
                }
                self.swap.end_image(cb, bb, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
            }
            crate::rec::trail::note_other(cb, "present blit (image)", ash::vk::Handle::as_raw(image.image), 0);
            d.end_command_buffer(cb).map_err(|e| e.to_string())?;
            let cbi = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
            let mut wi: Vec<_> = images.iter().map(|b| vk::SemaphoreSubmitInfo::default().semaphore(b.acquired.sem).stage_mask(b.acquired.stages)).collect();
            wi.extend(lgx_vk::mem::bound_wait());
            let all = vk::PipelineStageFlags2::ALL_COMMANDS;
            let mut si: Vec<_> = images.iter().map(|b| vk::SemaphoreSubmitInfo::default().semaphore(b.rendered.sem).stage_mask(all)).collect();
            si.push(vk::SemaphoreSubmitInfo::default().semaphore(self.timeline.sem).value(point).stage_mask(all));
            let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbi).wait_semaphore_infos(&wi).signal_semaphore_infos(&si);
            // (Ahead of the submission, as the queues do.)
            crate::mem::retire::submitted(crate::mem::retire::PRESENT_LANE, point);
            // The title's work is in front.
            crate::sub::sender::all_sent();
            let from = Instant::now();
            let q = host.dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner());
            d.queue_submit2(*q, &[submit], vk::Fence::null()).map_err(|e| e.to_string())?;
            drop(q);
            crate::rec::program_time::sent(from, crate::rec::program_time::PRESENT, &[cb], wi.len());
        }
        crate::pso::spirv::spent_budgets();
        crate::rec::trail::submitted(&host.dev, &[cb], self.timeline.sem, point);
        if let Some(e) = self.cbs.iter_mut().find(|(c, _)| *c == cb) {
            e.1 = point;
        }
        let sampled = sample.map(|_| Instant::now());
        let from = Instant::now();
        let shown = match &self.paced {
            Some(paced) => {
                if step.is_some_and(|s| s.shows()) {
                    self.between.extra(images.len() - 1);
                }
                paced.show(images.iter().map(|b| self.swap.ticket(b)).zip(moments).collect(), start, point);
                Ok(true)
            }
            None => self.swap.present(&images[0]),
        };
        crate::rec::program_time::sent(from, crate::rec::program_time::PRESENT + 1, &[], 0);
        match shown {
            Ok(true) => {}
            Ok(false) | Err(_) => {
                let _ = self.recreate();
            }
        }
        if point.is_multiple_of(600) {
            crate::mem::by_class::report();
            crate::mem::seat::check();
            crate::mem::proof::report(point);
        }
        if let Some(t) = sampled {
            self.waits[1] += t.elapsed().as_micros() as u64;
            if point.is_multiple_of(120) {
                let pacing_us = AUTHORIZE_US.swap(0, std::sync::atomic::Ordering::Relaxed);
                tracing::info!(pacing_us, acquire_us = self.waits[0], present_us = self.waits[1],
                    title_interval_us = pacing().interval_ns() / 1000, source = ?image.extent,
                    ?rect, output = ?self.swap.extent, "lgx: host waits over 120 presents");
                self.waits = [0; 2];
            }
        }
        Ok(point)
    }
}

/// Runs `f` on the presenter (made at the first call); `None` without one.
pub fn with_presenter<R>(f: impl FnOnce(&mut Presenter) -> R) -> Option<R> {
    let mut slot = PRESENTER.lock().unwrap_or_else(|e| e.into_inner());
    slot.get_or_insert_with(make_presenter).as_mut().map(f)
}

/// Ends the presenter: its swapchain goes (the run's end, the harness). A later present makes a new one.
pub fn shut() {
    let old = PRESENTER.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let (Some(Some(mut p)), Some(host)) = (old, crate::host::vk()) {
        // (What is still to be shown goes out, and its thread ends, before the swapchain does.)
        p.paced = None;
        crate::sub::sender::all_sent();
        host.dev.wait_idle();
        // SAFETY: the card is idle; the pool is ours.
        unsafe { host.dev.raw.destroy_command_pool(p.pool, None) };
    }
}

/// Keep the latest pictures that fit, and count those to generate. Only a moment of 1 uses the title's own.
fn fit(moments: &mut Vec<f32>, images: usize) -> usize {
    moments.drain(..moments.len() - images);
    moments.len() - usize::from(moments.last() == Some(&1.0))
}

/// Whether `part` is all of a picture of `extent`.
fn whole(part: [i32; 4], extent: vk::Extent3D) -> bool {
    part == [0, 0, extent.width as i32, extent.height as i32]
}

/// The planes to show: those whose resource is one of our textures with a card image, with their source rectangles.
fn shown(planes: &[Plane]) -> Vec<planes::Shown> {
    let all = planes.iter().filter_map(|p| {
        if p.count == 0 || p.resources.is_null() {
            return None;
        }
        // SAFETY: the title passes `count` resource pointers.
        let image = super::resource::image(unsafe { *p.resources })?;
        // SAFETY: a non-null source is the title's rectangle.
        Some((image, unsafe { p.source.as_ref() }.copied(), p.colour_space == PLANE_PQ))
    });
    let mut all: Vec<planes::Shown> = all.collect();
    if all.iter().any(|p| p.2) {
        once!(info, planes = ?all.iter().map(|p| (p.0.format, p.0.extent.width, p.0.extent.height, p.2)).collect::<Vec<_>>(),
            "lgx: the first HDR present: each plane's format, width, height and whether it is PQ");
        // With planes of both kinds the PQ one is taken to be the scene and the others the interface over it: under an
        // HDR output mode the title gives the interface first.
        all.sort_by_key(|p| !p.2);
    }
    all.truncate(if planes_enabled() { usize::MAX } else { 1 });
    all
}

/// Queue `PresentX(count, planes, params)` (0xf0, newer 0x100): authorised on the present grid on the title's thread,
/// then put into the queue's hold line like a submission: run now, or behind a held wait once that is served. Run,
/// the planes' card images are put into the swapchain and presented, then the pacing is told.
pub(crate) extern "system" fn present_x(this: This, count: u32, planes: *const Plane, _params: *const PresentParams) -> HRESULT {
    let planes = if planes.is_null() || count == 0 {
        &[][..]
    } else {
        // SAFETY: the title passes `count` planes.
        unsafe { std::slice::from_raw_parts(planes, count as usize) }
    };
    if planes.len() > 1 {
        once!(info, planes = planes.len(), composed = planes_enabled(), "lgx: PresentX with more than one plane");
    }
    let token = planes.first().map_or(0, |p| p.token);
    let before = profile_waits().then(Instant::now);
    pacing().authorize(token);
    if let Some(t) = before {
        AUTHORIZE_US.fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
    }
    let now = Instant::now();
    let apart = planes.len() > 1;
    let shown = shown(planes);
    if let Some((image, ..)) = shown.first() {
        crate::tex::image::presents(image.extent.width, image.extent.height);
    }
    let given = between::taken();
    let present: Box<dyn FnOnce() + Send> = Box::new(move || show(token, &shown, given.as_ref(), now, apart));
    match super::host() {
        Ok(host) => host.present(super::queue::host_index(this), present),
        Err(_) => present(),
    }
    S_OK
}

/// Runs a present in its turn: shows `planes`, then tells the pacing and the counters.
fn show(token: u64, planes: &[planes::Shown], given: Option<&between::Given>, now: Instant, apart: bool) {
    let point = match planes {
        [_, ..] => match with_presenter(|p| p.present(planes, given, now, apart)) {
            Some(Ok(point)) => Some(point),
            Some(Err(e)) => {
                once!(error, "lgx: a present failed: {e}");
                None
            }
            None => None,
        },
        [] => {
            once!(warn, "lgx: PresentX without a card image of ours; nothing shown");
            None
        }
    };
    crate::tex::look::present();
    crate::rec::freeze::present();
    let snapshot = crate::counters::present();
    if let Some(Window::Title { hwnd }) = WINDOW.get() {
        crate::caption::present(*hwnd, &snapshot);
    }
    pacing().presented(token, point);
}

#[cfg(test)]
mod tests {
    use super::{fit, resized};

    #[test]
    fn fewer_images_keep_the_last_moment_even_when_it_is_generated() {
        let mut whole = vec![0.25, 0.5, 0.75, 1.0];
        assert_eq!(fit(&mut whole, 2), 1);
        assert_eq!(whole, [0.75, 1.0]);
        assert_eq!(fit(&mut whole, 1), 0);
        assert_eq!(whole, [1.0]);
        let mut partial = vec![0.1, 0.4, 0.7];
        assert_eq!(fit(&mut partial, 1), 1);
        assert_eq!(partial, [0.7]);
    }

    #[test]
    fn a_window_of_another_size_gets_a_swapchain_of_it_and_a_minimised_one_none() {
        assert!(resized((1818, 993), (2560, 1440)));
        assert!(!resized((2560, 1440), (2560, 1440)));
        assert!(!resized((2560, 1440), (1, 1)));
    }
}

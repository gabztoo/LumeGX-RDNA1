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
use lgx_vk::present::{Backbuffer, Picture, Swapchain};
use lgx_vk::submit::Timeline;

use super::once;

pub(crate) mod bars;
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

/// How long a present waits while frames before it are still to be shown.
const ROOM_PATIENCE: Duration = Duration::from_millis(100);
/// The most pictures kept: of the frames that wait, the one shown and the one made.
const PICTURES: usize = 16;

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
    /// What they are kept in until then.
    pictures: Vec<Arc<Picture>>,
    between: between::Between,
    beside: Option<Beside>,
}

/// The queue on which pictures are made beside the title's work ([`lgx_vk::Device::makes`]).
struct Beside {
    pool: vk::CommandPool,
    /// As [`Presenter::cbs`], with the points of `timeline`.
    cbs: Vec<(vk::CommandBuffer, u64)>,
    timeline: Arc<Timeline>,
    /// What was last sent there: the point of its present.
    sent: u64,
    over: planes::Beside,
    /// Something could not be recorded or sent there: the title's queue makes the pictures from then on.
    refused: bool,
}

impl Beside {
    fn new(dev: &Arc<lgx_vk::Device>) -> Option<Beside> {
        let info = vk::CommandPoolCreateInfo::default().queue_family_index(dev.makes.as_ref()?.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
        let (timeline, over) = (Arc::new(Timeline::new(dev, 0).ok()?), planes::Beside::new(dev).ok()?);
        // (Last: nothing is left behind where one of the others cannot be made.)
        // SAFETY: a pool on that queue's family, owned by the presenter.
        let pool = unsafe { dev.raw.create_command_pool(&info, None) }.ok()?;
        Some(Beside { pool, cbs: Vec::new(), timeline, sent: 0, over, refused: false })
    }

    /// The point up to which all is done that the presents sent there.
    fn done(&self) -> u64 {
        let completed = self.timeline.completed();
        if completed >= self.sent { u64::MAX } else { completed }
    }
}

/// `LGX_MVFG_QUEUE=0`: the pictures between are made on the title's own queue.
fn beside_asked() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| larp_core::switch::on_or("LGX_MVFG_QUEUE", true))
}

/// A command buffer of `pool` that the card is done with at `done`.
fn free_buffer(d: &ash::Device, pool: vk::CommandPool, cbs: &mut Vec<(vk::CommandBuffer, u64)>, done: u64) -> Option<vk::CommandBuffer> {
    if let Some((cb, point)) = cbs.iter_mut().find(|(_, p)| *p <= done) {
        *point = u64::MAX;
        return Some(*cb);
    }
    // SAFETY: a command buffer of the presenter's pool.
    let cb = unsafe { d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)) }.ok()?[0];
    cbs.push((cb, u64::MAX));
    Some(cb)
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
    Some(Presenter { swap, panels: panels::Panels::default(), over: None, hwnd, made_for: client_size(hwnd), pool, cbs: Vec::new(), timeline, next: 0, waits: [0; 2], paced: None, pictures: Vec::new(), between: between::Between::default(), beside: if beside_asked() { Beside::new(&host.dev) } else { None } })
}

impl Presenter {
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

    /// The swapchain for the window as it is now, once nothing of the old one is still to be shown.
    fn recreate(&mut self) -> Result<(), String> {
        self.made_for = client_size(self.hwnd);
        self.remade(|swap, size| swap.recreate(size))
    }

    fn remade(&mut self, make: impl FnOnce(&mut Swapchain, (u32, u32)) -> lgx_vk::Result<()>) -> Result<(), String> {
        if let Some(paced) = &self.paced {
            paced.drain();
            paced.on(None);
        }
        make(&mut self.swap, self.made_for).map_err(|e| e.to_string())?;
        if let Some(paced) = &self.paced {
            paced.on(Some(self.swap.screen().map_err(|e| e.to_string())?));
        }
        Ok(())
    }

    /// Frame generation goes on or off: the thread that shows the pictures in their time comes or goes, and the swapchain is
    /// made again. Without the thread it stays off, and is tried again at the next present.
    fn generation(&mut self, on: bool) -> Result<(), String> {
        // (What it still has to show goes out as it ends.)
        self.paced = None;
        if on {
            self.paced = paced::Paced::new();
        }
        let on = self.paced.is_some();
        self.made_for = client_size(self.hwnd);
        self.remade(|swap, size| swap.hold_more(u32::from(on), Some(vk::Format::R8G8B8A8_UNORM).filter(|_| on && beside_asked()), size))?;
        if !on {
            // (The card is done with them: the swapchain was made again.)
            self.pictures.clear();
        }
        tracing::info!(on, "lgx: frame generation: the swapchain is made for it");
        Ok(())
    }

    /// An image of the swapchain to draw this present in.
    fn backbuffer(&mut self) -> Result<Backbuffer, String> {
        match self.swap.acquire() {
            Ok(bb) => Ok(bb),
            // (No image came free in time: this frame is not shown.)
            Err(e @ lgx_vk::Error::Vk(vk::Result::TIMEOUT | vk::Result::NOT_READY)) => Err(e.to_string()),
            Err(_) => {
                self.recreate()?;
                self.swap.acquire().map_err(|e| e.to_string())
            }
        }
    }

    /// `count` pictures that are shown, or that no present has yet.
    fn free_pictures(&mut self, count: usize) -> Result<Vec<Arc<Picture>>, String> {
        let swap = &self.swap;
        self.pictures.retain(|p| swap.takes(p) || Arc::strong_count(p) > 1);
        let mut free: Vec<_> = self.pictures.iter().filter(|p| Arc::strong_count(p) == 1 && swap.takes(p)).take(count).cloned().collect();
        while free.len() < count {
            if self.pictures.len() >= PICTURES {
                return Err("too many pictures are still to be shown".to_owned());
            }
            let made = Arc::new(swap.picture().map_err(|e| format!("no texture for a picture ({e})"))?);
            self.pictures.push(made.clone());
            free.push(made);
        }
        Ok(free)
    }

    /// Records the making of `pictures` from the frame just kept, for the other queue, with the panels over them.
    fn make_beside(&mut self, dev: &Arc<lgx_vk::Device>, pictures: &[Arc<Picture>], panels_done: u64, point: u64) -> Option<vk::CommandBuffer> {
        use vk::{AccessFlags2 as A, Handle, ImageLayout as L, PipelineStageFlags2 as S};
        let d = &dev.raw;
        let beside = self.beside.as_mut()?;
        let cb = free_buffer(d, beside.pool, &mut beside.cbs, beside.timeline.completed())?;
        lgx_vk::queues::own(beside.pool, cb);
        let outputs: Vec<_> = pictures.iter().map(|p| crate::rec::foreign::Viewed {
            view: p.view.as_raw(),
            texture: crate::rec::foreign::Texture { image: p.image.as_raw(), format: p.format.as_raw(), extent: [p.extent.width, p.extent.height], layers: 1, mips: 1, sides: 2, depth: false, stencil: false },
        }).collect();
        let (colour, any) = (vk::ImageAspectFlags::COLOR, A::MEMORY_READ | A::MEMORY_WRITE);
        let (kept, copied) = ((L::GENERAL, S::ALL_COMMANDS, any), (L::TRANSFER_DST_OPTIMAL, S::ALL_TRANSFER, A::TRANSFER_WRITE));
        // SAFETY: a free command buffer of our pool; the pictures were shown, and live until they are again.
        let recorded = unsafe {
            d.reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())
                .and_then(|()| d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)))
                .map_err(|e| e.to_string())
                .and_then(|()| {
                    for p in pictures {
                        lgx_vk::submit::image_barrier(d, cb, p.image, colour, (L::UNDEFINED, S::ALL_COMMANDS, A::NONE), kept);
                    }
                    self.between.make(cb, &outputs)?;
                    pictures.iter().for_each(|p| beside.over.record(cb, p));
                    if overlay_enabled() && (lgx_present::overlay::shown() || self.panels.active()) {
                        for p in pictures {
                            lgx_vk::submit::image_barrier(d, cb, p.image, colour, kept, copied);
                            self.panels.record(dev, cb, p.image, p.extent, p.format, false, self.hwnd as usize, panels_done, point);
                            lgx_vk::submit::image_barrier(d, cb, p.image, colour, copied, kept);
                        }
                    }
                    lgx_vk::submit::barrier(d, cb, S::ALL_COMMANDS, A::MEMORY_WRITE, S::ALL_COMMANDS, any);
                    d.end_command_buffer(cb).map_err(|e| e.to_string())
                })
        };
        let sent = recorded.is_ok();
        // (Not sent: free again at once.)
        beside.cbs.iter_mut().filter(|(c, _)| *c == cb).for_each(|(_, at)| *at = if sent { point } else { 0 });
        match recorded {
            Ok(()) => {
                once!(info, "lgx: frame generation: the pictures are made on a compute queue of their own");
                Some(cb)
            }
            Err(why) => {
                beside.refused = true;
                once!(warn, "lgx: frame generation: nothing made beside the title's work: {why}");
                None
            }
        }
    }

    /// Copies the first of `shown` (GENERAL, its rectangle or all of it) into the next swapchain image, lays the others
    /// over it and presents it; the point the present's copy reaches on the card.
    /// With `given`, pictures may also be made and shown between the last frame and this one.
    fn present(&mut self, shown: &[planes::Shown], given: Option<&between::Given>, (now, tick): (Instant, Option<Instant>), apart: bool) -> Result<u64, String> {
        let ((image, rect, pq), later) = shown.split_first().ok_or("no plane")?;
        let host = crate::host::vk().ok_or("no card")?;
        let d = &host.dev.raw;
        let sample = profile_waits().then(Instant::now);
        let asked = between::asked();
        self.between.choose(asked.map(|(kind, _)| kind));
        if asked.is_some() != self.paced.is_some() {
            self.generation(asked.is_some())?;
        }
        // (A driver may go on with the old size, stretched, and say nothing: Alt+Enter changes it.)
        if self.paced.as_ref().is_some_and(paced::Paced::stale) || resized(self.made_for, client_size(self.hwnd)) {
            self.recreate()?;
        }
        // (A frame that waits here for the screen could have begun later by it.)
        let held = Instant::now();
        if let Some(paced) = &self.paced {
            paced.room(ROOM_PATIENCE);
            crate::late::slept(held.elapsed());
        }
        let (step, moments, start, long) = if self.paced.is_some() {
            self.between.ready(image, rect.is_none_or(|r| whole(r, image.extent)) && !*pq && !self.swap.hdr10(), given, now)
        } else {
            (None, vec![1.0], 1.0, Duration::ZERO)
        };
        // Only a moment of 1 is the title's own picture.
        let generated = moments.len() - usize::from(moments.last() == Some(&1.0));
        // Drawn straight into the swapchain, or kept until their time.
        let bb = if self.paced.is_some() {
            None
        } else {
            let held = Instant::now();
            let bb = self.backbuffer()?;
            crate::late::slept(held.elapsed());
            Some(bb)
        };
        let pictures = if bb.is_none() { self.free_pictures(moments.len())? } else { Vec::new() };
        let drawn: Vec<(vk::Image, vk::ImageView)> = bb.iter().map(|b| (b.image, b.view)).chain(pictures.iter().map(|p| (p.image, p.view))).collect();
        if let Some(t) = sample {
            self.waits[0] += t.elapsed().as_micros() as u64;
        }
        let done = self.timeline.completed();
        let cb = free_buffer(d, self.pool, &mut self.cbs, done).ok_or("no command buffer")?;
        // The pictures between are made on the other queue, straight into what is shown: of one size, in
        // the format programs write.
        let like_shown = (image.extent.width, image.extent.height) == (self.swap.extent.width, self.swap.extent.height) && self.swap.format.format == vk::Format::R8G8B8A8_UNORM;
        let on_other = step.is_some() && planes::Beside::takes(later) && like_shown && self.between.runs_beside() && self.beside.as_ref().is_some_and(|b| !b.refused);
        if step.is_some() && !on_other && beside_asked() && self.between.runs_beside() {
            once!(info, picture = ?(image.format, image.extent), shown = ?(self.swap.format.format, self.swap.extent), queue = self.beside.is_some(),
                planes = ?later.iter().map(|p| (p.0.format, p.2)).collect::<Vec<_>>(), "lgx: frame generation: the pictures are made on the title's queue");
        }
        // (What the panels' texts were sent for.)
        let panels_done = done.min(self.beside.as_ref().map_or(u64::MAX, Beside::done));
        let (mut made, mut beside_cb, mut lost) = (Vec::new(), None, 0);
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
            match (step, given) {
                (Some(step), Some(given)) if on_other => {
                    if self.between.keep(d, cb, image, given, step, &moments[..generated], apart) {
                        let kept = self.beside.as_mut().unwrap().over.keep(cb, later);
                        beside_cb = kept.ok().and_then(|()| self.make_beside(&host.dev, &pictures[..generated], panels_done, point));
                    }
                }
                (Some(step), Some(given)) => made = self.between.record(d, cb, image, given, step, &moments[..generated], apart),
                _ => {}
            }
            let read = (vk::PipelineStageFlags2::ALL_TRANSFER | vk::PipelineStageFlags2::FRAGMENT_SHADER, vk::AccessFlags2::TRANSFER_READ | vk::AccessFlags2::SHADER_SAMPLED_READ);
            lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, read.0, read.1);
            let extent = self.swap.extent;
            let hdr10 = self.swap.hdr10();
            // A first plane in the picture's own colour space is copied; one to be converted is drawn like the others.
            let convert = planes::way(*pq, hdr10) != planes::AS_IS && self.over(&host.dev).is_some();
            for (i, &(to, view)) in drawn.iter().enumerate().skip(if beside_cb.is_some() { generated } else { 0 }) {
                let image = made.get(i).unwrap_or(image);
                self.swap.begin_image(cb, to, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                if !convert {
                    d.cmd_blit_image(cb, image.image, vk::ImageLayout::GENERAL, to, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[blit], vk::Filter::LINEAR);
                }
                let drawn_planes = if convert { shown } else { later };
                if !drawn_planes.is_empty() && let Some(over) = self.over(&host.dev) {
                    use vk::{AccessFlags2 as A, ImageLayout as L, PipelineStageFlags2 as S};
                    let copied = (L::TRANSFER_DST_OPTIMAL, S::ALL_TRANSFER, A::TRANSFER_WRITE);
                    let drawn = (L::COLOR_ATTACHMENT_OPTIMAL, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE);
                    lgx_vk::submit::image_barrier(d, cb, to, vk::ImageAspectFlags::COLOR, copied, drawn);
                    over.record(cb, view, extent, drawn_planes, hdr10, lgx_present::hdr::paper_white(), convert);
                    lgx_vk::submit::image_barrier(d, cb, to, vk::ImageAspectFlags::COLOR, drawn, copied);
                }
                if overlay_enabled() && (lgx_present::overlay::shown() || self.panels.active()) {
                    self.panels.record(&host.dev, cb, to, self.swap.extent, self.swap.format.format, hdr10, self.hwnd as usize, panels_done, point);
                }
                match &bb {
                    Some(bb) => self.swap.end_image(cb, bb, vk::ImageLayout::TRANSFER_DST_OPTIMAL),
                    None => {
                        let (all, write) = (vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE);
                        let (was, kept) = ((vk::ImageLayout::TRANSFER_DST_OPTIMAL, all, write), (vk::ImageLayout::GENERAL, all, vk::AccessFlags2::MEMORY_READ));
                        lgx_vk::submit::image_barrier(d, cb, to, vk::ImageAspectFlags::COLOR, was, kept);
                    }
                }
            }
            crate::rec::trail::note_other(cb, "present blit (image)", ash::vk::Handle::as_raw(image.image), 0);
            d.end_command_buffer(cb).map_err(|e| e.to_string())?;
            let cbi = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
            let mut wi: Vec<_> = bb.iter().map(|b| vk::SemaphoreSubmitInfo::default().semaphore(b.acquired.sem).stage_mask(b.acquired.stages)).collect();
            wi.extend(lgx_vk::mem::bound_wait());
            let all = vk::PipelineStageFlags2::ALL_COMMANDS;
            // What this present writes for the other queue may still be read there.
            wi.extend(self.beside.iter().filter(|b| b.sent > 0).map(|b| vk::SemaphoreSubmitInfo::default().semaphore(b.timeline.sem).value(b.sent).stage_mask(all)));
            let mut si: Vec<_> = bb.iter().map(|b| vk::SemaphoreSubmitInfo::default().semaphore(b.rendered.sem).stage_mask(all)).collect();
            si.push(vk::SemaphoreSubmitInfo::default().semaphore(self.timeline.sem).value(point).stage_mask(all));
            let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbi).wait_semaphore_infos(&wi).signal_semaphore_infos(&si);
            // (Ahead of the submission, as the queues do.)
            crate::mem::retire::submitted(crate::mem::retire::PRESENT_LANE, point);
            // The title's work is in front.
            crate::sub::sender::all_sent();
            let from = Instant::now();
            let q = host.dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner());
            let sent = d.queue_submit2(*q, &[submit], vk::Fence::null());
            drop(q);
            if let Err(e) = sent {
                // (Nothing of it ran: the buffers are free, and what the generator kept is not there.)
                self.cbs.iter_mut().filter(|(c, _)| *c == cb).for_each(|(_, at)| *at = 0);
                self.beside.iter_mut().flat_map(|b| &mut b.cbs).filter(|(c, _)| Some(*c) == beside_cb).for_each(|(_, at)| *at = 0);
                self.between.broken();
                return Err(e.to_string());
            }
            self.cbs.iter_mut().filter(|(c, _)| *c == cb).for_each(|(_, at)| *at = point);
            crate::rec::program_time::sent(from, crate::rec::program_time::PRESENT, &[cb], wi.len());
            if let (Some(cb), Some(beside), Some(queue)) = (beside_cb, &mut self.beside, &host.dev.makes) {
                let cbi = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
                let wi = [vk::SemaphoreSubmitInfo::default().semaphore(self.timeline.sem).value(point).stage_mask(all)];
                let si = [vk::SemaphoreSubmitInfo::default().semaphore(beside.timeline.sem).value(point).stage_mask(all)];
                let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbi).wait_semaphore_infos(&wi).signal_semaphore_infos(&si);
                let sent = d.queue_submit2(*queue.raw.lock().unwrap_or_else(|e| e.into_inner()), &[submit], vk::Fence::null());
                match sent {
                    Ok(()) => {
                        beside.sent = point;
                        crate::rec::foreign::sent_beside(&beside.timeline, point);
                    }
                    Err(e) => {
                        // (The title's own picture is there, and shown alone.)
                        beside.refused = true;
                        beside.cbs.iter_mut().filter(|(c, _)| *c == cb).for_each(|(_, at)| *at = 0);
                        lost = generated;
                        once!(warn, "lgx: frame generation: the other queue took nothing: {e}");
                    }
                }
            }
            if self.beside.as_ref().is_some_and(|b| b.refused) && on_other {
                self.between.broken();
            }
        }
        crate::pso::spirv::spent_budgets();
        crate::rec::trail::submitted(&host.dev, &[cb], self.timeline.sem, point);
        let sampled = sample.map(|_| Instant::now());
        let from = Instant::now();
        let shown = match &self.paced {
            Some(paced) => {
                if step.is_some_and(|s| s.shows()) {
                    self.between.extra(pictures.len() - 1);
                }
                paced.show(pictures.into_iter().zip(moments).skip(lost).collect(), (start, long), tick, match &self.beside {
                    Some(beside) if beside.sent == point => (beside.timeline.clone(), point),
                    _ => (self.timeline.clone(), point),
                });
                Ok(true)
            }
            None => self.swap.present(bb.as_ref().unwrap()),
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
        if let Some(beside) = &p.beside {
            lgx_vk::queues::forget(beside.pool);
            // SAFETY: as above; its queue was waited for too.
            unsafe { host.dev.raw.destroy_command_pool(beside.pool, None) };
        }
    }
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
    let (now, tick) = (Instant::now(), crate::late::tick());
    let apart = planes.len() > 1;
    let shown = shown(planes);
    if let Some((image, ..)) = shown.first() {
        crate::tex::image::presents(image.extent.width, image.extent.height);
    }
    let given = between::taken();
    let present: Box<dyn FnOnce() + Send> = Box::new(move || show(token, &shown, given.as_ref(), (now, tick), apart));
    match super::host() {
        Ok(host) => host.present(super::queue::host_index(this), present),
        Err(_) => present(),
    }
    S_OK
}

/// Runs a present in its turn: shows `planes`, then tells the pacing and the counters.
fn show(token: u64, planes: &[planes::Shown], given: Option<&between::Given>, when: (Instant, Option<Instant>), apart: bool) {
    let point = match planes {
        [_, ..] => match with_presenter(|p| p.present(planes, given, when, apart)) {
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
    use super::*;

    /// Makes nothing: where the pictures go is what is looked at.
    struct Blank;
    impl between::Generator for Blank {
        fn takes(&self, _: &crate::rec::foreign::Texture, _: &between::Told) -> bool {
            true
        }
        fn most(&self) -> usize {
            3
        }
        fn generate(&mut self, _: *mut std::ffi::c_void, _: &between::Textures, _: &between::Told, _: &[f32], _: bool) -> Result<(), String> {
            Ok(())
        }
        fn runs_beside(&self) -> bool {
            true
        }
        fn keep(&mut self, _: *mut std::ffi::c_void, _: &between::Textures, _: &between::Told, _: &[f32], _: bool) -> Result<(), String> {
            Ok(())
        }
        fn make(&mut self, cb: *mut std::ffi::c_void, _: &[crate::rec::foreign::Viewed]) -> Result<(), String> {
            if let Some(&(filled, count)) = BESIDE.get() {
                // SAFETY: the recording command buffer of the queue beside the title's, and a buffer that lives for the test.
                unsafe { fill(&crate::host::vk().unwrap().dev.raw, vk::Handle::from_raw(cb as u64), filled, count) };
            }
            Ok(())
        }
    }

    /// What the card fills on the queue the pictures are made on, and how often: their work, about 4 ms.
    static BESIDE: std::sync::OnceLock<(vk::Buffer, u32)> = std::sync::OnceLock::new();

    /// # Safety
    /// A recording command buffer and a live buffer.
    unsafe fn fill(d: &ash::Device, cb: vk::CommandBuffer, filled: vk::Buffer, n: u32) {
        let all = vk::PipelineStageFlags2::ALL_COMMANDS;
        for _ in 0..n {
            // SAFETY: as the caller says.
            unsafe { d.cmd_fill_buffer(cb, filled, 0, vk::WHOLE_SIZE, 7) };
            lgx_vk::submit::barrier(d, cb, all, vk::AccessFlags2::MEMORY_WRITE, all, vk::AccessFlags2::MEMORY_WRITE);
        }
    }

    /// 25 frames a second, with two pictures between each two, while the card has work of the title's nearly all the time:
    /// all of them are shown, and at even steps.
    #[test]
    #[ignore = "opens a window, needs a card with our driver (VK_DRIVER_FILES): with AMD's a picture waits for the title's work"]
    fn every_picture_is_shown_in_its_time_beside_a_busy_title() {
        let plan: fn(between::Kind) -> between::Planner = |_| Box::new(|_, anew| if anew { (vec![1.0], 1.0, Duration::ZERO) } else { (vec![1.0 / 3.0, 2.0 / 3.0, 1.0], 1.0 / 3.0, Duration::ZERO) });
        let (shown, generated, at) = beside_a_busy_title(plan, 75, |k| [5, 0, 8, 3, 10, 1, 6][k % 7], |_| 1.0);
        assert!(shown >= 174 && generated >= 116, "pictures are missing");
        assert!((11.0..16.0).contains(&at[1]) && at[2] < 20.0, "not at even steps");
    }

    /// A rate for a title that presents its frames very unevenly, and whose frames are not alike for the card
    /// either: as played in heavy places.
    #[test]
    #[ignore = "as the test before, and each in a process of its own"]
    fn a_rate_is_shown_evenly_of_an_uneven_title() {
        // (As `larp_gpu::fgrate` chooses them.)
        let plan: fn(between::Kind) -> between::Planner = |_| {
            let (mut mean, mut of) = (40.0f32, 4.0f32);
            Box::new(move |gap, anew| {
                mean += (gap.as_secs_f32() * 1e3 - mean) / of;
                of = (of + 0.5).min(24.0);
                if anew { (vec![1.0], 1.0, Duration::ZERO) } else { (vec![1.0 / 3.0, 2.0 / 3.0, 1.0], 1.0 / 3.0, Duration::from_secs_f32(mean / 1e3)) }
            })
        };
        let (_, _, at) = beside_a_busy_title(plan, 250, |k| [0, 22, 5, 30, 11, 0, 27, 3, 16, 8, 34][k % 11], |k| [1.0, 0.8, 1.15, 0.9, 1.1][k % 5]);
        assert!((12.3..14.3).contains(&at[1]) && at[0] > 7.5 && at[2] < 21.0, "not at even steps");
    }

    /// Runs the presenter for `frames` at 25 a second, each presented `off(k)` ms late and `heavy(k)` of the usual work for
    /// the card: how many pictures were shown, how many of them generated, and the ms between them at 5 %, half, 95 % and most.
    fn beside_a_busy_title(plan: fn(between::Kind) -> between::Planner, frames: u32, off: fn(usize) -> u64, heavy: fn(usize) -> f32) -> (usize, usize, [f32; 4]) {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows_sys::Win32::UI::WindowsAndMessaging::*;
        const FRAME: Duration = Duration::from_millis(40);
        let card = crate::tex::on_card::Card::get().expect("a card");
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        // SAFETY: a plain window of this thread, which outlives the presenter.
        let hwnd = unsafe { CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_POPUP | WS_VISIBLE, 100, 100, 1280, 720, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null()) };
        use_window(Window::Title { hwnd: hwnd as usize });
        between::offer(between::Offer {
            make: |_, _, _| Ok(Box::new(Blank)),
            asked: || Some((between::Kind::Mvfg, 3)),
            plan,
            extra: |_, _| (),
            gave_up: |_, why| panic!("{why}"),
        });
        let image = || {
            let sample = windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
            let desc = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: 1280, Height: 720, DepthOrArraySize: 1, MipLevels: 1, SampleDesc: sample,
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, ..Default::default() };
            crate::tex::CardImage::new(&desc).unwrap()
        };
        let (picture, interface, given) = (image(), image(), between::Given::of(image(), image()));
        card.run(|_| ());
        // The title's drawing: about 22 ms of filling.
        let dev = &crate::host::vk().unwrap().dev;
        let d = &dev.raw;
        // (Shared by both queues.)
        let filled = std::mem::ManuallyDrop::new(lgx_vk::HostBuffer::new(dev, 64 << 20, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap());
        // SAFETY: recording command buffers only, and a buffer that stays.
        let fills = |cb, n| unsafe { fill(d, cb, filled.buffer, n) };
        let from = Instant::now();
        card.run(|cb| fills(cb, 200));
        let count = (200.0 * 0.022 / from.elapsed().as_secs_f32()) as u32;
        BESIDE.get_or_init(|| (filled.buffer, count * 2 / 11));
        // SAFETY: a pool of our own on the graphics queue, its buffers sent once each.
        let work = unsafe {
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(dev.gfx.family), None).unwrap();
            let all = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(5)).unwrap();
            for (k, &cb) in all.iter().enumerate() {
                d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::SIMULTANEOUS_USE)).unwrap();
                fills(cb, (count as f32 * heavy(k)) as u32);
                d.end_command_buffer(cb).unwrap();
            }
            all
        };
        let begun = Instant::now();
        for frame in 0..frames {
            // SAFETY: as above, and messages of this thread's window.
            unsafe {
                let mut msg: MSG = std::mem::zeroed();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&msg);
                }
                d.queue_submit(*dev.gfx.raw.lock().unwrap(), &[vk::SubmitInfo::default().command_buffers(&work[frame as usize % 5..][..1])], vk::Fence::null()).unwrap();
            }
            with_presenter(|p| p.present(&[(picture.clone(), None, false), (interface.clone(), None, false)], Some(&given), (Instant::now(), None), true)).expect("a presenter").unwrap();
            // (As a title's frames come: now sooner, now later.)
            let off = Duration::from_millis(off(frame as usize));
            std::thread::sleep((begun + FRAME * (frame + 1) + off).saturating_duration_since(Instant::now()));
        }
        // (With the title's interface on a plane of its own too, where the card has the queue.)
        let beside = with_presenter(|p| (p.beside.is_some(), p.beside.as_ref().is_some_and(|b| b.sent > 60))).unwrap();
        println!("a queue for the pictures between: {}, used: {}", beside.0, beside.1);
        assert_eq!(beside.0, beside.1, "the pictures were made on the title's queue");
        shut();
        let shown = paced::SHOWN.lock().unwrap();
        // (The first frames find the generator still being made, and the rhythm.)
        let late: Vec<_> = shown.iter().filter(|(at, _)| *at > begun + FRAME * 15).collect();
        let mut gaps: Vec<f32> = late.windows(2).map(|w| (w[1].0 - w[0].0).as_secs_f32() * 1e3).collect();
        gaps.sort_by(f32::total_cmp);
        let at = |part: f32| gaps[((gaps.len() - 1) as f32 * part) as usize];
        println!("{} shown, {} of them generated; ms apart: {:.1} at 5 %, {:.1} half, {:.1} at 95 %, {:.1} most", late.len(), late.iter().filter(|s| s.1).count(), at(0.05), at(0.5), at(0.95), at(1.0));
        (late.len(), late.iter().filter(|s| s.1).count(), [at(0.05), at(0.5), at(0.95), at(1.0)])
    }

    #[test]
    fn a_window_of_another_size_gets_a_swapchain_of_it_and_a_minimised_one_none() {
        assert!(resized((1818, 993), (2560, 1440)));
        assert!(!resized((2560, 1440), (2560, 1440)));
        assert!(!resized((2560, 1440), (1, 1)));
    }
}

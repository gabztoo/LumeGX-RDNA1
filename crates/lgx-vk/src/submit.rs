//! Submission: command buffers recycled by a timeline semaphore, a prologue run before each submission
//! (split-view copies now, texture retiles later), and helpers for the recording lgx-gpu does.

use crate::queues::fit;
use crate::{Device, Result};
use ash::vk;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A timeline semaphore: the fence model in place of D3D12 fences.
pub struct Timeline {
    dev: Arc<Device>,
    pub sem: vk::Semaphore,
    next: AtomicU64,
}

/// What a timeline counts once the device is lost: the driver answers with no error, and every point seems passed.
pub const LOST: u64 = u64::MAX;

impl Timeline {
    pub fn new(dev: &Arc<Device>, initial: u64) -> Result<Timeline> {
        let mut t = vk::SemaphoreTypeCreateInfo::default().semaphore_type(vk::SemaphoreType::TIMELINE).initial_value(initial);
        let sem = unsafe { dev.raw.create_semaphore(&vk::SemaphoreCreateInfo::default().push_next(&mut t), None)? };
        Ok(Timeline { dev: dev.clone(), sem, next: AtomicU64::new(initial + 1) })
    }

    /// The next value to signal; values only grow.
    pub fn reserve(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed)
    }

    /// The last value reached; [`LOST`] with the device lost, whether the driver says so or counts on.
    pub fn completed(&self) -> u64 {
        match unsafe { self.dev.raw.get_semaphore_counter_value(self.sem) } {
            Err(vk::Result::ERROR_DEVICE_LOST) => LOST,
            r => r.unwrap_or(0),
        }
    }

    /// Waits until the timeline reaches `value`; false on timeout.
    pub fn wait(&self, value: u64, timeout_ns: u64) -> bool {
        let sems = [self.sem];
        let vals = [value];
        unsafe { self.dev.raw.wait_semaphores(&vk::SemaphoreWaitInfo::default().semaphores(&sems).values(&vals), timeout_ns).is_ok() }
    }

    /// CPU-side signal (the title signalling a fence from the CPU).
    pub fn signal(&self, value: u64) -> Result<()> {
        unsafe { self.dev.raw.signal_semaphore(&vk::SemaphoreSignalInfo::default().semaphore(self.sem).value(value))? };
        Ok(())
    }
}

impl Drop for Timeline {
    fn drop(&mut self) {
        unsafe { self.dev.raw.destroy_semaphore(self.sem, None) };
    }
}

/// Work recorded before every submission. Returns whether it recorded anything (an empty prologue is not submitted).
pub trait Prologue: Send + Sync {
    fn record(&self, dev: &Device, cb: vk::CommandBuffer) -> bool;
}

/// A command buffer being recorded; give it back through [`Submitter::submit`].
pub struct Cmd {
    pub cb: vk::CommandBuffer,
}

/// A wait or signal on another timeline (cross-queue or title fences).
#[derive(Clone, Copy)]
pub struct SemOp {
    pub sem: vk::Semaphore,
    pub value: u64,
    pub stages: vk::PipelineStageFlags2,
}

struct Pool {
    pool: vk::CommandPool,
    /// Buffers in flight with the timeline value that retires them.
    busy: Vec<(vk::CommandBuffer, u64)>,
    free: Vec<vk::CommandBuffer>,
}

/// One queue's submission path.
pub struct Submitter {
    dev: Arc<Device>,
    pub timeline: Timeline,
    pool: Mutex<Pool>,
    prologues: Mutex<Vec<Arc<dyn Prologue>>>,
}

impl Submitter {
    /// On the graphics+compute queue.
    pub fn new(dev: &Arc<Device>) -> Result<Submitter> {
        let pool = unsafe {
            dev.raw.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(dev.gfx.family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )?
        };
        Ok(Submitter {
            dev: dev.clone(),
            timeline: Timeline::new(dev, 0)?,
            pool: Mutex::new(Pool { pool, busy: Vec::new(), free: Vec::new() }),
            prologues: Mutex::new(Vec::new()),
        })
    }

    pub fn add_prologue(&self, p: Arc<dyn Prologue>) {
        self.prologues.lock().unwrap().push(p);
    }

    fn take(&self) -> Result<vk::CommandBuffer> {
        let done = self.timeline.completed();
        let mut p = self.pool.lock().unwrap();
        let Pool { busy, free, .. } = &mut *p;
        busy.retain(|&(cb, v)| {
            if v <= done {
                free.push(cb);
                false
            } else {
                true
            }
        });
        if let Some(cb) = p.free.pop() {
            unsafe { self.dev.raw.reset_command_buffer(cb, vk::CommandBufferResetFlags::empty())? };
            return Ok(cb);
        }
        let ai = vk::CommandBufferAllocateInfo::default().command_pool(p.pool).command_buffer_count(1);
        Ok(unsafe { self.dev.raw.allocate_command_buffers(&ai)?[0] })
    }

    /// A command buffer in the recording state.
    pub fn begin(&self) -> Result<Cmd> {
        let cb = self.take()?;
        unsafe {
            self.dev
                .raw
                .begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?
        };
        Ok(Cmd { cb })
    }

    /// Ends and submits `cmd`, preceded by the prologue's work when it has any. Returns the timeline value that
    /// signals completion.
    pub fn submit(&self, cmd: Cmd, waits: &[SemOp], signals: &[SemOp]) -> Result<u64> {
        let d = &self.dev.raw;
        unsafe { d.end_command_buffer(cmd.cb)? };
        let mut cbs = Vec::with_capacity(2);
        let prologues = self.prologues.lock().unwrap().clone();
        if !prologues.is_empty() {
            let pcb = self.take()?;
            unsafe {
                d.begin_command_buffer(pcb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
                let mut any = false;
                for p in &prologues {
                    any |= p.record(&self.dev, pcb);
                }
                if any {
                    barrier(d, pcb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
                }
                d.end_command_buffer(pcb)?;
                if any {
                    cbs.push(pcb);
                } else {
                    self.pool.lock().unwrap().free.push(pcb);
                }
            }
        }
        cbs.push(cmd.cb);
        let value = self.timeline.reserve();
        let cbi: Vec<_> = cbs.iter().map(|&cb| vk::CommandBufferSubmitInfo::default().command_buffer(cb)).collect();
        let mut wi: Vec<_> = waits.iter().map(|w| vk::SemaphoreSubmitInfo::default().semaphore(w.sem).value(w.value).stage_mask(w.stages)).collect();
        wi.extend(crate::mem::bound_wait());
        let mut si: Vec<_> = signals.iter().map(|s| vk::SemaphoreSubmitInfo::default().semaphore(s.sem).value(s.value).stage_mask(s.stages)).collect();
        si.push(vk::SemaphoreSubmitInfo::default().semaphore(self.timeline.sem).value(value).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS));
        let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbi).wait_semaphore_infos(&wi).signal_semaphore_infos(&si);
        {
            let q = self.dev.gfx.raw.lock().unwrap();
            unsafe { d.queue_submit2(*q, &[submit], vk::Fence::null())? };
        }
        let mut p = self.pool.lock().unwrap();
        p.busy.extend(cbs.iter().map(|&cb| (cb, value)));
        Ok(value)
    }

    /// Submits and waits (tests, one-shot uploads).
    pub fn submit_wait(&self, cmd: Cmd) -> Result<()> {
        let v = self.submit(cmd, &[], &[])?;
        if !self.timeline.wait(v, 10_000_000_000) {
            return Err(crate::Error::Vk(vk::Result::TIMEOUT));
        }
        Ok(())
    }
}

impl Drop for Submitter {
    fn drop(&mut self) {
        let last = self.timeline.next.load(Ordering::Relaxed) - 1;
        self.timeline.wait(last, 10_000_000_000);
        let p = self.pool.lock().unwrap();
        unsafe { self.dev.raw.destroy_command_pool(p.pool, None) };
    }
}

/// The way to label recorded work, with [`crate::device::LABELS`].
static LABELLER: std::sync::OnceLock<ash::ext::debug_utils::Device> = std::sync::OnceLock::new();

pub(crate) fn label_with(d: ash::ext::debug_utils::Device) {
    let _ = LABELLER.set(d);
}

/// Labels are regions with nothing in them, not single marks: AMD's crash analysis shows only regions.
pub static LABEL_REGIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Puts `text` in front of the next work in `cb`, for a profiler to show. Without labels `text` is not made.
pub fn label(cb: vk::CommandBuffer, text: impl FnOnce() -> String) {
    let Some(d) = LABELLER.get() else { return };
    let Ok(text) = std::ffi::CString::new(text()) else { return };
    // SAFETY: a recording command buffer; the driver copies the text.
    unsafe {
        let label = vk::DebugUtilsLabelEXT::default().label_name(&text);
        if LABEL_REGIONS.load(std::sync::atomic::Ordering::Relaxed) {
            d.cmd_begin_debug_utils_label(cb, &label);
            d.cmd_end_debug_utils_label(cb);
        } else {
            d.cmd_insert_debug_utils_label(cb, &label);
        }
    }
}

/// Labels a wait with the line of code that asked for it.
#[track_caller]
fn label_wait(cb: vk::CommandBuffer) {
    let from = std::panic::Location::caller();
    label(cb, || format!("wait {}:{}", from.file().rsplit(['/', '\\']).next().unwrap_or("?"), from.line()));
}

static PASSED: std::sync::OnceLock<fn(vk::CommandBuffer, &'static str)> = std::sync::OnceLock::new();

/// From here on `f` hears of every barrier just recorded (the trail marks how far the card comes).
pub fn on_barrier(f: fn(vk::CommandBuffer, &'static str)) {
    let _ = PASSED.set(f);
}

fn passed(cb: vk::CommandBuffer, what: &'static str) {
    if let Some(f) = PASSED.get() {
        f(cb, what);
    }
}

/// Barriers recorded: for all memory behind writes, for all memory behind reads alone, and for named memory. The first
/// kind empties the card's L2 cache on RDNA1 ([`barrier_on`]).
pub static BARRIERS: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

fn count(kind: usize) {
    BARRIERS[kind].fetch_add(1, Ordering::Relaxed);
}

const WRITES: vk::AccessFlags2 = vk::AccessFlags2::from_raw(
    vk::AccessFlags2::MEMORY_WRITE.as_raw()
        | vk::AccessFlags2::HOST_WRITE.as_raw()
        | vk::AccessFlags2::SHADER_WRITE.as_raw()
        | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE.as_raw()
        | vk::AccessFlags2::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw()
        | vk::AccessFlags2::TRANSFER_WRITE.as_raw(),
);

/// A global memory barrier.
#[track_caller]
pub fn barrier(d: &ash::Device, cb: vk::CommandBuffer, src: vk::PipelineStageFlags2, src_access: vk::AccessFlags2, dst: vk::PipelineStageFlags2, dst_access: vk::AccessFlags2) {
    label_wait(cb);
    let ((src, src_access), (dst, dst_access)) = (fit(cb, (src, src_access)), fit(cb, (dst, dst_access)));
    let mb = [vk::MemoryBarrier2::default().src_stage_mask(src).src_access_mask(src_access).dst_stage_mask(dst).dst_access_mask(dst_access)];
    unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&mb)) };
    let writes = src_access.intersects(WRITES);
    count(usize::from(!writes));
    if writes {
        sites::add();
    }
    passed(cb, "past a barrier");
}

/// Which code records the barriers for all memory behind writes, and why (`LGX_BARRIER_SITES=1`).
pub mod sites {
    use std::collections::BTreeMap;
    use std::fmt::Write;
    use std::panic::Location;
    use std::sync::{Mutex, OnceLock};

    type Counts = BTreeMap<(&'static str, u32), u64>;

    /// By file and line; a reason has no line.
    static COUNTS: Mutex<Counts> = Mutex::new(BTreeMap::new());

    fn on() -> bool {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| std::env::var("LGX_BARRIER_SITES").is_ok_and(|v| v.trim() == "1"))
    }

    fn note(at: (&'static str, u32)) {
        *COUNTS.lock().unwrap_or_else(|e| e.into_inner()).entry(at).or_default() += 1;
    }

    /// One more, by the caller.
    #[track_caller]
    pub(super) fn add() {
        if on() {
            let at = Location::caller();
            note((at.file(), at.line()));
        }
    }

    /// Why the next one names nothing.
    pub fn why(reason: &'static str) {
        if on() {
            note((reason, 0));
        }
    }

    /// The counts since the last time, the most first.
    fn text(counts: Counts) -> String {
        let mut all: Vec<_> = counts.into_iter().collect();
        all.sort_by_key(|c| std::cmp::Reverse(c.1));
        let mut out = String::new();
        for ((of, line), n) in all {
            let _ = match line {
                0 => write!(out, "[{of}] {n}; "),
                _ => write!(out, "{}:{line} {n}; ", of.rsplit(['/', '\\']).next().unwrap_or(of)),
            };
        }
        out
    }

    /// The same as text; `None` without the switch, or with nothing counted.
    pub fn take() -> Option<String> {
        let counts = std::mem::take(&mut *COUNTS.lock().unwrap_or_else(|e| e.into_inner()));
        (!counts.is_empty()).then(|| text(counts))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_most_come_first() {
            let counts = Counts::from([(("crates/a/src/pass.rs", 7), 3), (("behind everything", 0), 9), (("crates\\b\\src\\sub.rs", 2), 5)]);
            assert_eq!(text(counts), "[behind everything] 9; sub.rs:2 5; pass.rs:7 3; ");
        }
    }
}

/// An image that stays in GENERAL, its planes, and what of a barrier is about it.
#[derive(Debug, Clone, Copy)]
pub struct NamedImage {
    pub image: vk::Image,
    pub planes: vk::ImageAspectFlags,
    pub before: vk::AccessFlags2,
    pub after: vk::AccessFlags2,
}

/// A barrier for `buffers`, whole, and `images` alone. AMD's driver answers a barrier for all memory behind any write
/// by emptying the L2 cache on RDNA1, since some image it cannot see might need that; where the memory is named it knows
/// better. `MEMORY_*` and `HOST_*` say that memory is used past the L2 and empty it all the same: not to be used here.
#[track_caller]
pub fn barrier_on(d: &ash::Device, cb: vk::CommandBuffer, buffers: &[vk::Buffer], images: &[NamedImage], (src, src_access): (vk::PipelineStageFlags2, vk::AccessFlags2), (dst, dst_access): (vk::PipelineStageFlags2, vk::AccessFlags2)) {
    use vk::AccessFlags2 as A;
    debug_assert!(!(src_access | dst_access).intersects(A::MEMORY_READ | A::MEMORY_WRITE | A::HOST_READ | A::HOST_WRITE));
    label_wait(cb);
    let ((src, src_access), (dst, dst_access)) = (fit(cb, (src, src_access)), fit(cb, (dst, dst_access)));
    let buffers: Vec<_> = buffers
        .iter()
        .map(|&b| vk::BufferMemoryBarrier2::default().buffer(b).size(vk::WHOLE_SIZE).src_stage_mask(src).src_access_mask(src_access).dst_stage_mask(dst).dst_access_mask(dst_access))
        .collect();
    let general = vk::ImageLayout::GENERAL;
    let images: Vec<_> = images.iter().map(|i| of_image(i.image, i.planes, (general, src, fit(cb, (src, i.before)).1), (general, dst, fit(cb, (dst, i.after)).1))).collect();
    // SAFETY: a recording command buffer; the caller's buffers and images are live, the images in GENERAL.
    unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().buffer_memory_barriers(&buffers).image_memory_barriers(&images)) };
    count(2);
    passed(cb, "past a named barrier");
}

/// A command buffer of `pool` holding one full barrier, to be sent any number of times, also while an earlier sending
/// runs. A pipeline barrier's first scope takes in all work sent to the queue before it, whichever submission it came
/// in; between submissions with no barrier Vulkan orders nothing. The CPU sees it all too, once it knows the card is done.
pub fn full_wait(d: &ash::Device, pool: vk::CommandPool) -> Result<vk::CommandBuffer> {
    full_wait_as(d, pool, vk::CommandBufferUsageFlags::SIMULTANEOUS_USE)
}

/// As [`full_wait`], to be sent again only once the card is done with it.
pub fn full_wait_once(d: &ash::Device, pool: vk::CommandPool) -> Result<vk::CommandBuffer> {
    full_wait_as(d, pool, vk::CommandBufferUsageFlags::empty())
}

fn full_wait_as(d: &ash::Device, pool: vk::CommandPool, usage: vk::CommandBufferUsageFlags) -> Result<vk::CommandBuffer> {
    // SAFETY: a new command buffer of a live pool, recorded here by one thread.
    unsafe {
        let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1))?[0];
        d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(usage))?;
        barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
        d.end_command_buffer(cb)?;
        Ok(cb)
    }
}

/// An image layout transition over the whole colour image.
#[track_caller]
pub fn image_barrier(
    d: &ash::Device,
    cb: vk::CommandBuffer,
    image: vk::Image,
    aspect: vk::ImageAspectFlags,
    from: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
    to: (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
) {
    label_wait(cb);
    unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&[of_image(image, aspect, fit_image(cb, from), fit_image(cb, to))])) };
    passed(cb, "past an image barrier");
}

/// Takes new images into the GENERAL layout, for any use after, in one call; none for no images.
#[track_caller]
pub fn new_images(d: &ash::Device, cb: vk::CommandBuffer, images: impl IntoIterator<Item = (vk::Image, vk::ImageAspectFlags)>) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    let from = (vk::ImageLayout::UNDEFINED, S::ALL_COMMANDS, A::empty());
    let to = (vk::ImageLayout::GENERAL, S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
    let all: Vec<_> = images.into_iter().map(|(image, aspect)| of_image(image, aspect, from, to)).collect();
    if !all.is_empty() {
        label_wait(cb);
        unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&all)) };
    }
}

/// Takes parts of images whose memory held something else until now into the GENERAL layout, for any use after, in one
/// call. What they held is lost. Whatever used the memory before is waited for by a barrier ahead of this one, in a call
/// of its own: the driver may set up the new images' compression ahead of a wait in the same call.
#[track_caller]
pub fn parts_anew(d: &ash::Device, cb: vk::CommandBuffer, parts: &[(vk::Image, vk::ImageSubresourceRange)]) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    if parts.is_empty() {
        return;
    }
    let from = (vk::ImageLayout::UNDEFINED, S::ALL_COMMANDS, A::empty());
    // (Each use by name: `MEMORY_*` has the L2 emptied, see [`barrier_on`].)
    let any = A::SHADER_READ | A::SHADER_WRITE | A::TRANSFER_READ | A::TRANSFER_WRITE;
    let to = |planes: vk::ImageAspectFlags| {
        let target = if planes.contains(vk::ImageAspectFlags::COLOR) { A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE } else { A::DEPTH_STENCIL_ATTACHMENT_READ | A::DEPTH_STENCIL_ATTACHMENT_WRITE };
        (vk::ImageLayout::GENERAL, S::ALL_COMMANDS, any | target)
    };
    let all: Vec<_> = parts.iter().map(|&(image, range)| of_image(image, range.aspect_mask, from, fit_image(cb, to(range.aspect_mask))).subresource_range(range)).collect();
    label_wait(cb);
    unsafe { d.cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().image_memory_barriers(&all)) };
    passed(cb, "past the start of images in shared memory");
}

fn fit_image(cb: vk::CommandBuffer, (layout, stages, access): (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2)) -> (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2) {
    let (stages, access) = fit(cb, (stages, access));
    (layout, stages, access)
}

/// The barrier of all of `image`.
fn of_image(
    image: vk::Image,
    aspect: vk::ImageAspectFlags,
    (old, src, src_access): (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
    (new, dst, dst_access): (vk::ImageLayout, vk::PipelineStageFlags2, vk::AccessFlags2),
) -> vk::ImageMemoryBarrier2<'static> {
    let range = vk::ImageSubresourceRange { aspect_mask: aspect, base_mip_level: 0, level_count: vk::REMAINING_MIP_LEVELS, base_array_layer: 0, layer_count: vk::REMAINING_ARRAY_LAYERS };
    vk::ImageMemoryBarrier2::default()
        .image(image)
        .subresource_range(range)
        .old_layout(old)
        .new_layout(new)
        .src_stage_mask(src)
        .src_access_mask(src_access)
        .dst_stage_mask(dst)
        .dst_access_mask(dst_access)
}

/// Push constants = the title's user data dwords 0..n (V1 contracts: user data dword i is push-constant dword i).
pub fn user_data(d: &ash::Device, cb: vk::CommandBuffer, layout: vk::PipelineLayout, stages: vk::ShaderStageFlags, dwords: &[u32]) {
    let bytes: Vec<u8> = dwords.iter().flat_map(|v| v.to_le_bytes()).collect();
    unsafe { d.cmd_push_constants(cb, layout, stages, 0, &bytes) };
}

//! Queues, submission, fences, pacing and present.
//!
//! [`HostQueues`] is the object model's host ([`crate::obj::Host`]) over the Vulkan card: every title queue is a
//! host queue on the card's graphics queue, or a compute one on its compute queue ([`card_of`]), with a timeline semaphore of its own, whose values count its submissions
//! and signals, and the completion thread ([`completion`]) publishes a title fence word only once the card
//! has passed the point that signals it. Title queue operations run in order through the hold line ([`line`]), where
//! memory gates and fence waits are served or held; cross-queue waits are timeline waits carried by the queue's next
//! submission. What title memory needs (`lgx_vk::mem`) goes first in each submission (the prologue).

mod card_time;
mod completion;
mod line;
pub(crate) mod sender;
pub(crate) mod spent;

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use ash::vk;
use lgx_vk::submit::{SemOp, Timeline};

use crate::host::{Host, HostError};
use crate::obj::{self, FenceRef, This, list, once};
use crate::rec::gate::Mark;

pub use completion::Completion;
use line::{AllocRef, Op, Registered, Run, Seg, Tail};

/// Host queues one process can have: the graphics queue, the title's compute and copy queues.
pub const MAX_QUEUES: usize = 32;

/// Title list and queue types (`D3D12_COMMAND_LIST_TYPE`).
pub const DIRECT: u32 = 0;
pub const COMPUTE: u32 = 2;
pub const COPY: u32 = 3;

/// The kind of a host queue: the title's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueKind {
    Graphics,
    Compute,
    Copy,
    /// None of the title's: what is due ahead of its submissions, where those go to two queues of the card ([`front`]).
    Uploads,
}

/// The queue of the card ([`lgx_vk::Device::card_queue`]) that takes the title's lists of `kind`.
pub(crate) fn card_of(host: &Host, kind: u32) -> usize {
    usize::from(kind == COMPUTE && host.dev.compute.is_some())
}

/// Command buffers for the split-view copies in front of a queue's submissions, retired by point.
struct Prologues {
    pool: vk::CommandPool,
    /// Sent prologues and their points.
    busy: Vec<(vk::CommandBuffer, u64)>,
    free: Vec<vk::CommandBuffer>,
    /// The staging buffers and images of the prologue recorded and not yet sent.
    held: crate::tex::image::Held,
    /// Title memory is written in it.
    memory: bool,
    /// What the stream recorded in the prologue not yet sent (`LGX_STREAM`). Replaced unsent, it is dropped, which
    /// puts its ops back at the front of the stream's queue.
    stream: Option<crate::stream::record::Recorded<'static, crate::stream::image::StreamImage, crate::stream::stage::StreamUpload>>,
}

/// One host queue and the timeline its points go to.
pub struct HostQueue {
    pub kind: QueueKind,
    /// The queue of the card it runs on.
    card: usize,
    /// The last point handed to the card, or left to the sender, and of the queue in [`front`] the last the card's compute
    /// queue was put behind. Read and written in the order of the submissions ([`HostQueue::submit`]).
    sent: AtomicU64,
    seen: AtomicU64,
    /// Its index among the host queues: its lane for released card objects (`crate::mem::retire`).
    lane: usize,
    /// Reaches point `p` once the queue's `p`-th submission or signal is done.
    pub timeline: Timeline,
    /// The last point whose title words the completion thread has stored.
    landed: AtomicU64,
    /// The last point handed out and the hold line; the queue's submission lock.
    tail: Mutex<Tail>,
    prologues: Mutex<Prologues>,
    /// One full barrier, recorded once: what a title list that is only a full wait is sent as.
    full_wait: vk::CommandBuffer,
}

// SAFETY: Vulkan handles; the pool is used only under its lock.
unsafe impl Send for HostQueue {}
// SAFETY: as above.
unsafe impl Sync for HostQueue {}

impl HostQueue {
    fn new(host: &Host, kind: QueueKind, lane: usize) -> Result<Self, HostError> {
        let v = |e: lgx_vk::Error| HostError::Vulkan(e.to_string());
        let card = if kind == QueueKind::Compute { card_of(host, COMPUTE) } else { 0 };
        let timeline = Timeline::new(&host.dev, 0).map_err(v)?;
        crate::mem::retire::lane(lane, timeline.sem);
        // SAFETY: plain creation on a live device.
        let pool = unsafe {
            host.dev.raw.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.card_queue(card).family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                None,
            )
        }
        .map_err(|e| HostError::Vulkan(e.to_string()))?;
        let full_wait = lgx_vk::submit::full_wait(&host.dev.raw, pool).map_err(v)?;
        Ok(HostQueue { kind, card, sent: AtomicU64::new(0), seen: AtomicU64::new(0), lane, timeline, landed: AtomicU64::new(0), full_wait, tail: Mutex::new(Tail::default()), prologues: Mutex::new(Prologues { pool, busy: Vec::new(), free: Vec::new(), held: Default::default(), memory: false, stream: None }) })
    }

    /// Records what is due ahead of the next submission (title memory's zeros and copies, new images, uploads, the
    /// stream) into a command buffer of the queue's own; `None` where nothing is.
    fn prologue(&self, host: &Host) -> Option<vk::CommandBuffer> {
        let done = self.completed();
        let mut p = self.prologues.lock().unwrap_or_else(|e| e.into_inner());
        let Prologues { busy, free, pool, held, memory: writes, stream } = &mut *p;
        busy.retain(|(cb, v)| if *v <= done { free.push(*cb); false } else { true });
        let d = &host.dev.raw;
        crate::mem::retire::collect(d);
        crate::mem::heap::trim(d);
        if let Some(old) = host.memory.take_old() {
            crate::mem::retire::retire(crate::mem::retire::Thing::Run(Box::new(move |_| drop(old))));
        }
        // SAFETY: a command buffer of this pool, not in flight; recorded and ended here.
        unsafe {
            let cb = match free.pop() {
                Some(cb) => cb,
                None => d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(*pool).command_buffer_count(1)).ok()?[0],
            };
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)).ok()?;
            crate::rec::program_time::begins(cb);
            // (Title memory's own barriers are around it: `record_due`. With it go the chunks moved to card memory.)
            // (The sender begins every submission with a full barrier, and this command buffer is the first of its own.)
            let memory = host.memory.record_due(cb, sender::on(), &mut |cb| crate::mem::moved::record(d, cb));
            if memory {
                crate::rec::trail::note_other(cb, "title memory (zeros, block copies)", 0, 0);
            }
            let staged = crate::tex::image::record_uploads(d, cb);
            // The stream's ops and new placeholders, after the legacy uploads.
            let streamed = if crate::stream::enabled() { crate::stream::facade::record_prologue(d, cb) } else { None };
            let _ = d.end_command_buffer(cb);
            if !crate::stream::facade::sends(memory, staged.is_some(), streamed.is_some()) {
                free.push(cb);
                return None;
            }
            let mut held_now = staged.unwrap_or_default();
            // A recording not sent (replaced here) is dropped: its ops go back to the front of the queue.
            *stream = streamed.and_then(|s| {
                held_now.staging.extend(s.staging);
                s.recorded
            });
            (*held, *writes) = (held_now, memory);
            Some(cb)
        }
    }

    fn prologue_lock() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// No gate can hold this batch. Keep preparation and its first consumer together
    /// under the same lock as standalone uploads. Stream descriptors must still be
    /// published between submissions, before the title can sample them.
    fn submit_with_prologue(&self, host: &Host, tail: &mut Tail, batch: &mut Vec<vk::CommandBuffer>) -> u64 {
        if front().is_some() {
            self.send_prologue(host, tail);
            let point = tail.next();
            self.submit(host, tail, batch, point);
            return point;
        }
        let guard = Self::prologue_lock();
        if let Some(cb) = spent::time(spent::Part::Prologue, || self.prologue(host)) {
            let stream = self.prologues.lock().unwrap_or_else(|e| e.into_inner()).stream.is_some();
            let point = tail.next();
            if !stream {
                batch.insert(0, cb);
                self.submit(host, tail, batch, point);
                self.prologue_sent(cb, point);
                return point;
            }
            self.submit(host, tail, &[cb], point);
            self.prologue_sent(cb, point);
        }
        drop(guard);
        let point = tail.next();
        self.submit(host, tail, batch, point);
        point
    }

    /// Records the image and copy work due now and submits it, alone and at once: another queue's work may be the first
    /// to use an image whose layout and zeros this carries, and finds it in front (one card queue takes both). The
    /// waits the tail holds go with it, and hold what follows too. With two card queues it goes to a queue of its own on
    /// the graphics one ([`front`]), and [`HostQueue::submit`] puts the compute queue's next work behind it.
    fn send_prologue(&self, host: &Host, tail: &mut Tail) -> bool {
        let _one = Self::prologue_lock();
        if let Some(front) = front().filter(|f| !std::ptr::eq(*f, self)) {
            let Some(cb) = spent::time(spent::Part::Prologue, || front.prologue(host)) else { return false };
            // (Nobody holds this lock but behind the one above.)
            let mut tail = front.lock();
            tail.behind_compute = front.prologues.lock().unwrap_or_else(|e| e.into_inner()).memory;
            let point = tail.next();
            front.submit(host, &mut tail, &[cb], point);
            front.prologue_sent(cb, point);
            return true;
        }
        let Some(cb) = spent::time(spent::Part::Prologue, || self.prologue(host)) else { return false };
        let point = tail.next();
        self.submit(host, tail, &[cb], point);
        self.prologue_sent(cb, point);
        true
    }

    fn prologue_sent(&self, cb: vk::CommandBuffer, point: u64) {
        crate::mem::moved::sent(self.lane, point);
        let mut p = self.prologues.lock().unwrap_or_else(|e| e.into_inner());
        let held = std::mem::take(&mut p.held);
        let recorded = p.stream.take();
        p.busy.push((cb, point));
        drop(p);
        if let Some(recorded) = recorded {
            self.stream_sent(recorded, point);
        }
        // The staging slices go back to the ring once the card is past this submission, collected by any queue's
        // prologue: held here, they waited for this queue's next prologue, which a quiet queue may never run, and the
        // ring filled.
        if !held.is_empty() {
            crate::mem::retire::retire_on(self.lane, point, crate::mem::retire::Thing::Run(Box::new(move |_| drop(held))));
        }
    }

    /// The stream's recording was submitted at `point`: the shows of handles still on a
    /// placeholder are made now, the rest when the card is past the point (the next prologue's collect runs them), so
    /// work already submitted that samples a handle's old texture keeps a valid one. The textures and staging the
    /// ops hold are kept until then too.
    fn stream_sent(&self, recorded: crate::stream::record::Recorded<'static, crate::stream::image::StreamImage, crate::stream::stage::StreamUpload>, point: u64) {
        let (sent, shows) = recorded.submitted();
        let (first, rest) = crate::stream::views::views().first_shows(shows);
        spent::time(spent::Part::Shows, || crate::stream::views::make_shows(first));
        crate::mem::retire::retire_on(
            self.lane,
            point,
            crate::mem::retire::Thing::Run(Box::new(move |_| {
                crate::stream::views::make_shows(rest);
                drop(sent);
            })),
        );
    }

    /// The queue's lock: its tail.
    pub(crate) fn lock(&self) -> MutexGuard<'_, Tail> {
        self.tail.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Operations held behind a gate on this queue.
    pub fn held(&self) -> usize {
        self.lock().held.len()
    }

    /// The last point the card has passed.
    pub fn completed(&self) -> u64 {
        self.timeline.completed()
    }

    /// The waits the batch about to go carries: whether it goes behind another host queue on the same queue of the card, a
    /// barrier's work, and the points of the other queue. `work`: it has any; without, only the signal has to be in order.
    fn take_waits(&self, tail: &mut Tail, work: bool) -> (bool, Vec<(vk::Semaphore, u64)>) {
        let (mut behind, mut across) = (false, Vec::new());
        tail.waits.retain(|w| {
            let same = one_queue() && w.card == self.card;
            if same {
                behind |= work;
            } else {
                across.push((w.op.sem, w.op.value));
            }
            same && !work
        });
        if self.card == 1
            && work
            && let Some(front) = front()
        {
            // (New images, uploads and title memory's own changes, all that was due by now.)
            let sent = front.sent.load(Ordering::Acquire);
            if front.seen.swap(sent, Ordering::AcqRel) < sent {
                across.push((front.timeline.sem, sent));
                if front.completed() < sent {
                    crate::counters::bump(crate::counters::Counter::ComputeBehindUploads);
                }
            }
        }
        if std::mem::take(&mut tail.behind_compute)
            && let Some(all) = queues()
        {
            let at_work = all.opened().filter(|(_, q)| q.card == 1).map(|(_, q)| (q, q.sent.load(Ordering::Acquire)));
            across.extend(at_work.filter(|(q, sent)| q.completed() < *sent).map(|(q, sent)| (q.timeline.sem, sent)));
        }
        (behind, across)
    }

    /// Submits `cbs` (maybe none) on its queue of the card, carrying the waits the tail holds, signalling the
    /// queue's timeline at `point`. Under the queue's lock (points are signalled in order).
    pub(crate) fn submit(&self, host: &Host, tail: &mut Tail, cbs: &[vk::CommandBuffer], point: u64) {
        // One queue at a time from the remaps to the submission: a remap takes whole blocks away and puts them back,
        // and another queue's work must not be sent in between.
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (behind, mut across) = self.take_waits(tail, !cbs.is_empty());
        let before = self.sent.swap(point, Ordering::AcqRel);
        if self.lane == 0 && !cbs.is_empty() {
            crate::late::sent(before, point);
        }
        if sender::on() {
            // (A remap takes whole blocks away and puts them back: what was left before it goes to the driver first,
            // and nothing is left meanwhile, `ONE` being held.)
            if crate::mem::title().remaps_wait() {
                let from = std::time::Instant::now();
                sender::all_sent();
                let sent_us = from.elapsed().as_micros() as u64;
                crate::mem::title().flush_remaps();
                tracing::info!(queue = self.lane, point, sent_us, us = from.elapsed().as_micros() as u64, "lgx: the title's pages changed ahead of a submission");
            }
            // (Every wait is on a point another queue of ours left already. With no work there is nothing to hold or
            // to measure: only the signal, which comes behind all that was left before it.)
            let commands = if cbs.is_empty() {
                Vec::new()
            } else {
                let around = card_time::around(host, self.card).map_or([None; 2], |s| s.map(Some));
                behind.then_some(self.full_wait).iter().chain(&around[0]).chain(cbs).chain(&around[1]).copied().collect()
            };
            crate::mem::retire::submitted(self.lane, point);
            return sender::leave(host, sender::Piece { lane: self.lane, card: self.card, waits: across, commands, signal: (self.timeline.sem, point), barrier: self.full_wait, binds: Vec::new() });
        }
        let bound = spent::time(spent::Part::Pages, || {
            crate::mem::title().flush_remaps();
            host.memory.flush_binds()
        });
        if let Err(e) = bound {
            crate::mem::moved::binds_refused();
            once!(error, error = %e, "lgx: title pages not shown where they were asked to be; the card may be lost");
        }
        // The trail tells command buffers apart by submitting each alone, at a point of its own.
        let cbs = match cbs.split_last() {
            Some((last, before)) if crate::rec::trail::waits() => {
                before.iter().for_each(|cb| self.submit_alone(host, &mut across, *cb));
                std::slice::from_ref(last)
            }
            _ => cbs,
        };
        let [start, end] = card_time::around(host, self.card).map_or([None; 2], |s| s.map(Some));
        // (Every wait here is on a point another queue of ours has sent already: `wait_on`.)
        let behind = behind.then_some(self.full_wait);
        let last = (!cbs.is_empty() && crate::rec::named::kept_in_cache()).then_some(self.full_wait);
        let mut cbi = std::mem::take(&mut tail.scratch.commands);
        cbi.extend(start.iter().chain(&behind).chain(cbs).chain(&last).chain(&end).map(|&cb| vk::CommandBufferSubmitInfo::default().command_buffer(cb)));
        let mut wi = std::mem::take(&mut tail.scratch.waits);
        wi.extend(across.iter().map(across_info));
        // after the page binds queued so far (they do not wait on the CPU)
        let bind = tail.scratch.pending_bind(lgx_vk::mem::bound_wait());
        wi.extend(bind);
        let si = [vk::SemaphoreSubmitInfo::default().semaphore(self.timeline.sem).value(point).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbi).wait_semaphore_infos(&wi).signal_semaphore_infos(&si);
        // (Ahead of the submission: a thing let go on another thread from here on waits for it.)
        crate::mem::retire::submitted(self.lane, point);
        let q = host.dev.card_queue(self.card).raw.lock().unwrap_or_else(|e| e.into_inner());
        if crate::rec::freeze::kept(*q, cbs) {
            crate::rec::freeze::end();
        }
        let from = std::time::Instant::now();
        // SAFETY: recorded, ended command buffers and live semaphores; the queue is held.
        let sent = spent::time(spent::Part::Submit, || unsafe { host.dev.raw.queue_submit2(*q, &[submit], vk::Fence::null()) });
        crate::rec::program_time::sent(from, self.lane as u32, cbs, wi.len());
        if let Err(e) = sent {
            once!(error, error = %e, "lgx: queue submit failed; the card may be lost");
            if e == vk::Result::ERROR_DEVICE_LOST {
                lost(&host.dev);
            }
        } else if let Some(w) = bind {
            // ALL_COMMANDS covers subsequent submissions on this same queue too.
            // Only advance after success. A new sparse bind always gets its own wait.
            tail.scratch.bind = Some((w.semaphore, w.value));
        }
        drop(q);
        drop(one);
        if crate::counters::batch_stats() {
            use crate::counters::{Counter, add, bump};
            bump(Counter::QueueSubmits);
            add(Counter::QueueBuffers, cbi.len() as u64);
            add(Counter::QueueWaits, wi.len() as u64);
        }
        retain(&mut tail.scratch.commands, cbi);
        retain(&mut tail.scratch.waits, wi);
        crate::rec::trail::submitted(&host.dev, cbs, self.timeline.sem, point);
    }

    /// Sends `cb` as the title's own work goes; its point.
    #[cfg(test)]
    pub(crate) fn sent_alone(&self, host: &Host, cb: vk::CommandBuffer) -> u64 {
        let mut tail = self.tail.lock().unwrap();
        tail.point += 1;
        let point = tail.point;
        self.submit(host, &mut tail, &[cb], point);
        point
    }

    /// Submits one command buffer of several, the first with the waits `across`, and waits for it (the trail).
    fn submit_alone(&self, host: &Host, across: &mut Vec<(vk::Semaphore, u64)>, cb: vk::CommandBuffer) {
        static ALONE: OnceLock<Option<lgx_vk::submit::Timeline>> = OnceLock::new();
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let Some(line) = ALONE.get_or_init(|| lgx_vk::submit::Timeline::new(&host.dev, 0).ok()) else { return };
        let cbi = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
        let mut wi: Vec<_> = std::mem::take(across).iter().map(across_info).collect();
        wi.extend(lgx_vk::mem::bound_wait());
        // (points of the one timeline are signalled in order)
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let point = line.reserve();
        let si = [vk::SemaphoreSubmitInfo::default().semaphore(line.sem).value(point).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let submit = vk::SubmitInfo2::default().command_buffer_infos(&cbi).wait_semaphore_infos(&wi).signal_semaphore_infos(&si);
        let q = host.dev.card_queue(self.card).raw.lock().unwrap_or_else(|e| e.into_inner());
        if crate::rec::freeze::kept(*q, &[cb]) {
            crate::rec::freeze::end();
        }
        // SAFETY: a recorded, ended command buffer and live semaphores; the queue is held.
        if let Err(e) = spent::time(spent::Part::Submit, || unsafe { host.dev.raw.queue_submit2(*q, &[submit], vk::Fence::null()) }) {
            once!(error, error = %e, "lgx: queue submit failed; the card may be lost");
        }
        drop(q);
        drop(one);
        if crate::counters::batch_stats() {
            use crate::counters::{Counter, add, bump};
            bump(Counter::QueueSubmits);
            add(Counter::QueueBuffers, cbi.len() as u64);
            add(Counter::QueueWaits, wi.len() as u64);
        }
        crate::rec::trail::submitted(&host.dev, &[cb], line.sem, point);
    }

    /// The queue's next submission waits for `queue`'s timeline at `point`.
    pub(crate) fn wait_on(tail: &mut Tail, other: &HostQueue, point: u64) {
        tail.waits.push(line::Wait { op: SemOp { sem: other.timeline.sem, value: point, stages: vk::PipelineStageFlags2::ALL_COMMANDS }, card: other.card });
    }
}

fn across_info(&(sem, value): &(vk::Semaphore, u64)) -> vk::SemaphoreSubmitInfo<'static> {
    vk::SemaphoreSubmitInfo::default().semaphore(sem).value(value).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
}

/// The host queue of what is due ahead of the title's submissions (new images, uploads, title memory), where those go to
/// two queues of the card: only the graphics queue can do all of it. Its points are few and early, so that compute work
/// waits for them alone and not for the drawing they would else be sent with.
fn front() -> Option<&'static HostQueue> {
    queues()?.queue(FRONT).filter(|q| q.kind == QueueKind::Uploads)
}

/// Its index.
const FRONT: u32 = 1;

/// Whether all the title sends runs in the order it was sent in, on one queue of the card.
pub(crate) fn in_one_order() -> bool {
    one_queue() && crate::host::vk().is_none_or(|h| h.dev.compute.is_none())
}

/// `LGX_ONE_QUEUE`: the title's queues that share a queue of the card use that, so a queue that waits for another's submission,
/// which was sent before, starts with a full barrier in place of a semaphore wait. The driver leaves the card idle for
/// some 50 us at each of those.
pub(crate) fn one_queue() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LGX_ONE_QUEUE"))
}

/// Sends the stream's queued ops now, in a prologue of its own on the graphics queue (a standalone "send streamed
/// now" for a reader that waits for a show). Takes the queue's lock: the caller holds no queue lock, prologue or
/// recording. The waits the title left on the tail are put back after, so this submission waits for nothing the title
/// has yet to submit. False: no queues, or nothing to send.
pub(crate) fn send_stream_now() -> bool {
    let Some(qs) = queues() else { return false };
    let Some((_, q)) = qs.opened().find(|(_, q)| q.kind == QueueKind::Graphics) else { return false };
    let host = qs.host();
    let mut tail = q.lock();
    let waits = std::mem::take(&mut tail.waits);
    let sent = q.send_prologue(host, &mut tail);
    tail.waits = waits;
    sent
}

/// The process's host queues, for CPU fence signals' hold checks.
static QUEUES: OnceLock<&'static HostQueues> = OnceLock::new();

/// The process's host queues, once made.
pub fn queues() -> Option<&'static HostQueues> {
    QUEUES.get().copied()
}

/// Runs the held operations a CPU fence signal (or any other store the line cannot see) may have released.
pub fn recheck_all() {
    if let Some(q) = QUEUES.get() {
        q.recheck();
    }
}

/// A title fence signal still known by its host point, for later waits on it.
struct Published {
    fence: usize,
    value: u64,
    queue: u32,
    point: u64,
}

/// The R1 host behind the object model.
pub struct HostQueues {
    host: &'static Host,
    queues: [OnceLock<HostQueue>; MAX_QUEUES],
    count: AtomicU32,
    /// Serializes `open_queue` (rare).
    opening: Mutex<()>,
    /// The first title compute queue takes the host's own compute queue.
    compute_taken: AtomicBool,
    /// Signals not yet passed, for `wait`.
    published: Mutex<Vec<Published>>,
    /// Title writes registered at their submission's point, for memory gates.
    marks: Mutex<Vec<Registered>>,
    /// Queues with held operations.
    holding: AtomicU32,
    completion: Completion,
}

impl HostQueues {
    /// The host over `host`, for the process: queue 0 is the host's graphics queue, which every title DIRECT queue
    /// shares; the completion thread starts here.
    pub fn create(host: &'static Host) -> Result<&'static HostQueues, HostError> {
        let graphics = HostQueue::new(host, QueueKind::Graphics, 0)?;
        let completion = Completion::new();
        let queues = [const { OnceLock::new() }; MAX_QUEUES];
        let _ = queues[0].set(graphics);
        let mut count = 1;
        if host.dev.compute.is_some() {
            let _ = queues[FRONT as usize].set(HostQueue::new(host, QueueKind::Uploads, FRONT as usize)?);
            count = FRONT + 1;
        }
        let me: &'static HostQueues = Box::leak(Box::new(HostQueues {
            host,
            queues,
            count: AtomicU32::new(count),
            opening: Mutex::new(()),
            compute_taken: AtomicBool::new(false),
            published: Mutex::new(Vec::new()),
            marks: Mutex::new(Vec::new()),
            holding: AtomicU32::new(0),
            completion,
        }));
        let _ = QUEUES.set(me);
        me.completion.start(me).map_err(|e| HostError::Vulkan(format!("completion thread: {e}")))?;
        Ok(me)
    }

    /// Each opened host queue's last point handed out (what a retirement waits for).
    pub fn tails(&self) -> Vec<(u32, u64)> {
        self.opened().map(|(i, q)| (i, q.lock().point)).collect()
    }

    /// [`HostQueues::tails`] into `out` (cleared first), for callers that keep the buffer.
    pub fn tails_into(&self, out: &mut Vec<(u32, u64)>) {
        out.clear();
        out.extend(self.opened().map(|(i, q)| (i, q.lock().point)));
    }

    /// The host device.
    pub fn host(&self) -> &'static Host {
        self.host
    }

    /// Host queue `index`, once opened.
    pub fn queue(&self, index: u32) -> Option<&HostQueue> {
        self.queues.get(index as usize)?.get()
    }

    /// The opened host queues, in index order.
    pub(crate) fn opened(&self) -> impl Iterator<Item = (u32, &HostQueue)> {
        let n = self.count.load(Ordering::Acquire);
        (0..n).filter_map(|i| self.queue(i).map(|q| (i, q)))
    }

    fn open(&self, kind: QueueKind) -> Result<u32, String> {
        let _g = self.opening.lock().unwrap_or_else(|e| e.into_inner());
        let n = self.count.load(Ordering::Acquire);
        if n as usize == MAX_QUEUES {
            // Share the last queue of the kind rather than refuse the title.
            once!(warn, "lgx: {MAX_QUEUES} host queues made; further title queues share one");
            return self.opened().filter(|(_, q)| q.kind == kind).map(|(i, _)| i).last().ok_or_else(|| "no host queue".into());
        }
        self.compute_taken.fetch_or(kind == QueueKind::Compute, Ordering::AcqRel);
        let q = HostQueue::new(self.host, kind, n as usize).map_err(|e| e.to_string())?;
        let _ = self.queues[n as usize].set(q);
        self.count.store(n + 1, Ordering::Release);
        Ok(n)
    }

    /// Queue `queue` signals its fence at the next point, which publishes `fence` = `value` once passed; the fence word
    /// is registered as a write at that point, so memory gates on it are served like fence waits. Under the queue's
    /// lock.
    fn publish(&self, queue: u32, q: &HostQueue, tail: &mut Tail, fence: FenceRef, value: u64) -> Result<(), HostError> {
        let at = fence.object() as usize;
        // (A point of its own, also with nothing sent before it: it comes behind the work of the other queues sent to the
        // same queue of the card by now, which the queue's last point does not.)
        let point = tail.next();
        q.submit(self.host, tail, &[], point);
        let mark = Mark { va: fence.word(), value, wide: true, land: false };
        // (First: once another queue finds the signal, what it does behind it is told of behind this.)
        self.completion.push(queue, point, vec![completion::Action::Publish(fence, value)]);
        self.published.lock().unwrap_or_else(|e| e.into_inner()).push(Published { fence: at, value, queue, point });
        self.register(&[mark], queue, point);
        Ok(())
    }

    /// Queue `queue` waits for the host point of the title signal that reaches `value` (a host `Wait`), or for
    /// nothing when the word is there already. False when nobody has signalled the value yet: the queue holds until a
    /// queue signal or a CPU signal brings it. Under the queue's lock.
    fn fence_wait(&self, _queue: u32, _q: &HostQueue, tail: &mut Tail, fence: &FenceRef, value: u64) -> bool {
        if fence.value() >= value {
            return true;
        }
        let at = fence.object() as usize;
        let mut published = self.published.lock().unwrap_or_else(|e| e.into_inner());
        self.prune(&mut published);
        // Only signals the card has not passed: a passed one's value is in the word (or is being stored, and the
        // completion thread rechecks after it), and a passed entry may name a freed fence whose address was reused.
        let by = published
            .iter()
            .filter(|p| p.fence == at && p.value >= value && self.queue(p.queue).is_some_and(|q| q.completed() < p.point))
            .min_by_key(|p| p.value);
        match by.and_then(|p| self.queue(p.queue).map(|w| (w, p.point))) {
            Some((writer, point)) => {
                HostQueue::wait_on(tail, writer, point);
                true
            }
            None => false,
        }
    }

    /// Registers title writes made at `point` on `queue`, all of that point, for memory gates. Landings are queued here
    /// too, in one piece and before a gate can find any of them.
    fn register(&self, writes: &[Mark], queue: u32, point: u64) {
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        if marks.len() > 256 {
            marks.retain(|r| self.coming(r));
        }
        let land: Vec<_> = writes.iter().filter(|m| m.land).map(|&m| completion::Action::Land(m)).collect();
        if !land.is_empty() {
            crate::counters::add(crate::counters::Counter::Landings, land.len() as u64);
            self.completion.push(queue, point, land);
        }
        marks.extend(writes.iter().map(|&mark| Registered { mark, queue, point }));
    }

    /// Whether the word of `r` is not in memory yet: the card has not passed its point, or it is still to be stored.
    fn coming(&self, r: &Registered) -> bool {
        self.queue(r.queue).is_some_and(|w| {
            let done = w.completed();
            // (Of a lost card nothing comes any more.)
            done < r.point || r.mark.land && done != lgx_vk::submit::LOST && w.landed.load(Ordering::Acquire) < r.point
        })
    }

    /// Queues with operations held behind a gate.
    pub fn holding(&self) -> u32 {
        self.holding.load(Ordering::Acquire)
    }

    /// Whether the card passed `point` on `queue`, waiting up to `timeout`.
    pub fn wait_point(&self, queue: u32, point: u64, timeout: Duration) -> bool {
        let Some(q) = self.queue(queue) else { return true };
        if q.completed() >= point {
            return true;
        }
        q.timeline.wait(point, u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX))
    }

    /// Waits until the card is past all that was sent to any queue by now; whether it is.
    pub(crate) fn finished(&self, timeout: Duration) -> bool {
        self.opened().all(|(i, q)| self.wait_point(i, q.sent.load(Ordering::Acquire), timeout))
    }

    /// Forgets signals whose host point the card has passed (their value is in the title fence word).
    fn prune(&self, published: &mut Vec<Published>) {
        if published.len() > 64 {
            published.retain(|p| self.queue(p.queue).is_some_and(|q| q.completed() < p.point));
        }
    }
}

impl obj::Host for HostQueues {
    fn name(&self) -> &str {
        &self.host.caps.adapter_name
    }

    fn open_queue(&self, kind: u32) -> Result<u32, String> {
        match kind {
            DIRECT => Ok(0),
            COMPUTE => self.open(QueueKind::Compute),
            COPY => self.open(QueueKind::Copy),
            _ => Err(format!("title queue type {kind} has no host queue")),
        }
    }

    /// One `ExecuteCommandLists` and one `Signal` under the queue's lock, more when gates split the submission
    /// the allocators are marked with the point, the host lists go back to their pools (safe once
    /// submitted), the title writes are registered. Behind a standing hold, the whole submission waits in line.
    fn execute(&self, queue: u32, lists: &[This]) {
        let mut run = Run::default();
        for &l in lists {
            let Some(t) = list::take_for_submit(l) else { continue };
            if t.wait {
                run.segs.push_back(Seg::default());
            }
            run.segs.extend(t.segs.into_iter().map(|s| Seg { list: Some(s.list), gates: s.gates, marks: s.marks, ends: s.ends }));
            run.allocs.push(AllocRef::new(t.alloc));
            run.tracks.extend(t.track);
            run.open.extend(t.open);
        }
        if run.segs.is_empty() {
            return;
        }
        crate::tex::image::await_staged();
        crate::mem::ring::ahead();
        crate::mem::apart::ahead();
        self.submit_op(queue, Op::Run(run));
    }

    fn signal(&self, queue: u32, fence: FenceRef, value: u64) {
        self.submit_op(queue, Op::Signal(fence, value));
    }

    /// The host queue waits for the host point of the title signal that reaches `value`, in title order; a value
    /// nobody has signalled yet holds the queue.
    fn wait(&self, queue: u32, fence: FenceRef, value: u64) {
        self.submit_op(queue, Op::Wait(fence, value));
    }

    /// The present waits in the queue's line like a submission: behind a held `Wait` or gate it stays held.
    fn present(&self, queue: u32, present: Box<dyn FnOnce() + Send>) {
        self.submit_op(queue, Op::Present(present));
    }

    fn timestamp_frequency(&self, _queue: u32) -> Option<u64> {
        // VkPhysicalDeviceLimits::timestampPeriod is nanoseconds per tick.
        let h = self.host;
        // SAFETY: plain query.
        let period = unsafe { h.dev.instance.get_physical_device_properties(h.dev.pd) }.limits.timestamp_period;
        (period > 0.0).then(|| (1e9 / f64::from(period)) as u64)
    }

    fn device(&self) -> Option<&'static Host> {
        Some(self.host)
    }

    fn reached(&self, queue: u32, point: u64, timeout: Duration) -> bool {
        self.wait_point(queue, point, timeout)
    }
}

/// The run's host: the R1 host device made from the environment, behind the object model. What device creation
/// uses when nothing else was installed with [`obj::use_host`].
pub fn run_host() -> Result<&'static dyn obj::Host, String> {
    let host = Host::get_or_create().map_err(|e| e.to_string())?;
    let queues = HostQueues::create(host).map_err(|e| e.to_string())?;
    Ok(queues)
}

/// The card is lost: the driver's account of it, then the run ends as at a crash (`registry::on_failure`). Nothing the
/// title waits for would ever come.
pub(crate) fn lost(dev: &lgx_vk::Device) {
    report_fault(dev);
    crate::rec::trail::lost();
    if larp_core::switch::on("LGX_CRASH_LABELS") {
        // The driver writes its crash file for the analysis from this process.
        std::thread::sleep(std::time::Duration::from_secs(20));
    }
    if let Some(end) = lgx_gpu_common::registry::failure() {
        // (DXGI_ERROR_DEVICE_REMOVED)
        end("the Vulkan device was lost (see the log)", 0x887A_0005);
    }
}

/// The driver's account of a device loss (VK_EXT_device_fault), logged once.
pub(crate) fn report_fault(dev: &lgx_vk::Device) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    match dev.fault_report() {
        Some(lines) => {
            for l in lines {
                let near = l.split_whitespace().nth(2).and_then(|a| u64::from_str_radix(a.trim_start_matches("0x"), 16).ok());
                let class = near.map(|a| format!("{:?}", crate::mem::title().resolve(a)));
                tracing::error!(near_title = class.as_deref().unwrap_or("-"), "lgx: device lost: {l}");
                for change in near.filter(|_| l.starts_with("fault address")).into_iter().flat_map(|a| lgx_vk::mem::binds_near(a, 2 << 20, 24)) {
                    tracing::error!("lgx: device lost: page change {change}");
                }
            }
        }
        None => tracing::error!("lgx: device lost; the driver gives no fault report"),
    }
    for l in dev.last_programs().into_iter().flatten() {
        tracing::error!("lgx: device lost: {l}");
    }
}

/// Only the host descriptions are recycled. Vulkan consumes them before queue_submit2 returns.
/// Their pNext chains are empty. No command buffer or semaphore lifetime changes here.
#[derive(Default)]
pub(crate) struct SubmitScratch {
    bind: Option<(vk::Semaphore, u64)>,
    commands: Vec<vk::CommandBufferSubmitInfo<'static>>,
    waits: Vec<vk::SemaphoreSubmitInfo<'static>>,
}

fn retain<T>(slot: &mut Vec<T>, mut used: Vec<T>) {
    static ON: OnceLock<bool> = OnceLock::new();
    if used.capacity() <= 1024 && *ON.get_or_init(|| larp_core::switch::on("LGX_REUSE_SUBMITS")) {
        used.clear();
        *slot = used;
    }
}

#[test]
fn submit_scratch_starts_empty_and_releases_oversized_batches() {
    let mut slot = Vec::new();
    let commands = vec![vk::CommandBufferSubmitInfo::default(); 30];
    let capacity = commands.capacity();
    retain(&mut slot, commands);
    assert!(slot.is_empty());
    assert_eq!(slot.capacity(), if larp_core::switch::on("LGX_REUSE_SUBMITS") { capacity } else { 0 });
    let mut taken = std::mem::take(&mut slot);
    taken.resize(1025, vk::CommandBufferSubmitInfo::default());
    retain(&mut slot, taken);
    assert_eq!(slot.capacity(), 0);
}

impl SubmitScratch {
    /// `wait`, unless a submission of this queue has waited for it: those after it are behind that one.
    fn pending_bind(&self, wait: Option<vk::SemaphoreSubmitInfo<'static>>) -> Option<vk::SemaphoreSubmitInfo<'static>> {
        wait.filter(|w| self.bind != Some((w.semaphore, w.value)))
    }
}

#[test]
fn bind_wait_only_folds_after_success_on_this_queue() {
    use ash::vk::Handle;
    let mut q = SubmitScratch::default();
    let w = vk::SemaphoreSubmitInfo::default().semaphore(vk::Semaphore::from_raw(1)).value(7);
    assert!(q.pending_bind(None).is_none());
    for _ in 0..2 {
        assert!(q.pending_bind(Some(w)).is_some());
    }
    q.bind = Some((w.semaphore, w.value));
    assert!(q.pending_bind(Some(w)).is_none());
    assert!(q.pending_bind(Some(w.value(8))).is_some());
    assert!(q.pending_bind(Some(w.semaphore(vk::Semaphore::from_raw(2)))).is_some());
    assert!(SubmitScratch::default().pending_bind(Some(w)).is_some());
}

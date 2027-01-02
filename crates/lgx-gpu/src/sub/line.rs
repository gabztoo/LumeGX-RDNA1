//! The hold line: what a queue does, in title order, and what waits.
//!
//! Every title queue operation becomes an [`Op`] run under the host queue's lock. A gate in a submission is served
//! there: by a host `Wait` on the submission that writes its word (a registered [`Mark`]), at once if the word already
//! passes, or else the queue holds: the rest of the submission and every later operation on that queue wait in the
//! line, in order, until a check finds the gate served. A fence `Wait` on a value nobody has signalled yet holds the
//! same way. Checks run when another submission registers writes or signals a fence, when the completion thread
//! passes a point (and every millisecond while a queue holds: the title's CPU stores words too), and when a title fence is signalled from the CPU.
//!
//! A submission starts with what is due ahead of it (`HostQueue::send_prologue`: zeros and block copies of title
//! memory, new images, uploads). After a gate that opened by a word in memory it is asked for again: what the title's
//! CPU wrote before it stored the word belongs to the part behind the gate. A cross-queue wait is a timeline wait the
//! queue's next batch carries.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use ash::vk;
use lgx_vk::submit::SemOp;

use super::{HostQueue, HostQueues};
use crate::counters::{Counter, bump};
use crate::obj::{FenceRef, once};
use crate::rec::AllocState;
use crate::rec::gate::{Gate, Mark};

/// A hold older than this is diagnosed (once per process).
const LONG_HOLD: Duration = Duration::from_millis(100);
/// A hold older than this is stuck: what it waits for is said, once a hold.
const STUCK: Duration = Duration::from_secs(2);

/// A title allocator a submission used; the title keeps it alive while its lists run.
pub(crate) struct AllocRef(*const AllocState);
// SAFETY: the allocator's shared state is atomic; the title keeps it alive while lists recorded on it run.
unsafe impl Send for AllocRef {}
// SAFETY: as above.
unsafe impl Sync for AllocRef {}

impl AllocRef {
    pub(crate) fn new(a: &AllocState) -> AllocRef {
        AllocRef(a)
    }

    fn get(&self) -> &AllocState {
        // SAFETY: per the type's rule, alive while its lists run.
        unsafe { &*self.0 }
    }
}

/// One closed host list of a submission, the gates in front of it and the title writes behind it. No list: a title
/// list that is only a full wait, sent as the queue's barrier ([`HostQueue::full_wait`]).
#[derive(Default)]
pub(crate) struct Seg {
    pub list: Option<vk::CommandBuffer>,
    pub gates: Vec<Gate>,
    /// Registered at the point the list is sent with, so that a wait further on in the submission finds them.
    pub marks: Vec<Mark>,
    /// It ends at a title write another queue may wait for: what is sent with it ends here too.
    pub ends: bool,
}

/// One title submission: its host lists in order and the allocators to mark.
#[derive(Default)]
pub(crate) struct Run {
    pub segs: VecDeque<Seg>,
    pub allocs: Vec<AllocRef>,
    /// The prologue went in front (once, also when the run was held after it).
    pub upkept: bool,
    /// The CPU may have written since the last prologue: a gate held the run, or opened by a word in memory. Another
    /// prologue goes ahead of the next part.
    pub stale: bool,
    /// Kept lists in it, told the final point.
    pub tracks: Vec<std::sync::Arc<crate::rec::state::Track>>,
    /// Keeps what its lists may name; dropped with the run, once all of it was sent.
    pub open: Vec<crate::mem::retire::Recording>,
}

/// One title queue operation.
pub(crate) enum Op {
    Run(Run),
    Signal(FenceRef, u64),
    Wait(FenceRef, u64),
    /// A `PresentX`: the presenter's copy and present on the graphics queue, then the pacing told.
    Present(Box<dyn FnOnce() + Send>),
}

/// A queue's tail: the last point handed out and the held operations.
#[derive(Default)]
pub(crate) struct Tail {
    pub point: u64,
    pub held: VecDeque<Op>,
    /// Since when the front of the line has been waited for.
    pub since: Option<Instant>,
    /// Operations that ever entered the line, and those that have run since. In play the line may never be empty, so
    /// only these say that what stood in it at some time is through ([`Tail::in_line`]).
    pub entered: u64,
    pub left: u64,
    /// The operation last said to be stuck, by those that left before it.
    pub told: Option<u64>,
    /// Timeline waits the queue's next batch carries.
    pub waits: Vec<Wait>,
    /// The next batch changes title memory the card's compute queue may be using: it goes behind all that was sent there.
    pub behind_compute: bool,
    pub scratch: super::SubmitScratch,
    batch: Vec<vk::CommandBuffer>,
}

/// A wait for a point of another host queue, which runs on queue `card` of the card.
pub(crate) struct Wait {
    pub op: SemOp,
    pub card: usize,
}

impl Tail {
    /// The next point of the queue.
    pub(crate) fn next(&mut self) -> u64 {
        self.point += 1;
        self.point
    }

    /// The operations held now are through once `left` is this; `None` when none is held.
    pub(crate) fn in_line(&self) -> Option<u64> {
        (!self.held.is_empty()).then_some(self.entered)
    }
}

/// A registered title write: the queue and the point after which the word holds the value.
pub(crate) struct Registered {
    pub mark: Mark,
    pub queue: u32,
    pub point: u64,
}

impl HostQueues {
    /// Runs `op` on queue `me` in title order: behind a standing hold, or now. Then any holds the op released.
    pub(crate) fn submit_op(&self, me: u32, op: Op) {
        let Some(q) = self.queue(me) else { return };
        let wrote = {
            let mut tail = q.lock();
            if tail.held.is_empty() {
                match self.run_op(me, q, &mut tail, op) {
                    Ok(wrote) => wrote,
                    Err(op) => {
                        self.hold(&mut tail, op);
                        false
                    }
                }
            } else {
                tail.entered += 1;
                tail.held.push_back(op);
                false
            }
        };
        if wrote {
            self.recheck();
        }
    }

    fn hold(&self, tail: &mut Tail, op: Op) {
        if tail.held.is_empty() {
            tail.since = Some(Instant::now());
            tail.entered += 1;
            self.holding.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.completion.wake();
        }
        tail.held.push_front(op);
        bump(Counter::Holds);
    }

    /// Runs the held operations of every queue that can go on, until none can. Called by whoever may have released
    /// a gate.
    pub(crate) fn recheck(&self) {
        use std::sync::atomic::Ordering;
        if self.holding.load(Ordering::Acquire) == 0 {
            return;
        }
        loop {
            let mut moved = false;
            for (me, q) in self.opened() {
                let mut tail = q.lock();
                if tail.held.is_empty() {
                    continue;
                }
                let before = tail.left;
                while let Some(op) = tail.held.pop_front() {
                    match self.run_op(me, q, &mut tail, op) {
                        Ok(_) => (moved, tail.left) = (true, tail.left + 1),
                        Err(op) => {
                            tail.held.push_front(op);
                            break;
                        }
                    }
                }
                if tail.held.is_empty() {
                    if let Some(since) = tail.since.take() {
                        let waited = since.elapsed();
                        if waited > Duration::from_micros(500) {
                            bump(Counter::GateWaits);
                        }
                    }
                    self.holding.fetch_sub(1, Ordering::AcqRel);
                } else if tail.left != before {
                    tail.since = Some(Instant::now());
                } else if tail.since.is_some_and(|s| s.elapsed() > LONG_HOLD) {
                    once!(warn, queue = me, "lgx: a queue has been held on a memory gate for over 100 ms");
                    if tail.since.is_some_and(|s| s.elapsed() > STUCK) && tail.told != Some(tail.left) {
                        tail.told = Some(tail.left);
                        tracing::warn!(queue = me, "lgx: a queue is stuck: {}", self.waits_for(q, &tail));
                    }
                }
            }
            if !moved || self.holding.load(Ordering::Acquire) == 0 {
                return;
            }
        }
    }

    /// What the first held operation of `tail` waits for, who is known to bring it, and what stands behind it.
    fn waits_for(&self, q: &HostQueue, tail: &Tail) -> String {
        let done = |queue: u32| self.queue(queue).map_or(0, HostQueue::completed);
        let first = match tail.held.front() {
            Some(Op::Run(run)) => match run.segs.front().and_then(|s| s.gates.first()) {
                Some(g) => {
                    let marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
                    let by: Vec<_> = marks
                        .iter()
                        .filter(|r| r.mark.va == g.va)
                        .map(|r| format!("{:#x} by queue {} at {} (done {})", r.mark.value, r.queue, r.point, done(r.queue)))
                        .collect();
                    format!("word {:#x} {:?} {:#x}, holds {:x?}, wide {}, writes known [{}], parts left {}", g.va, g.cmp, g.value, g.read(), g.wide, by.join(", "), run.segs.len())
                }
                None => "a submission with no gate".into(),
            },
            Some(Op::Wait(fence, value)) => {
                let published = self.published.lock().unwrap_or_else(|e| e.into_inner());
                let at = fence.object() as usize;
                let by: Vec<_> = published
                    .iter()
                    .filter(|p| p.fence == at)
                    .map(|p| format!("{} by queue {} at {} (done {})", p.value, p.queue, p.point, done(p.queue)))
                    .collect();
                format!("fence {at:#x} to reach {value}, is at {}, signals known [{}]", fence.value(), by.join(", "))
            }
            Some(Op::Signal(..)) => "a signal".into(),
            Some(Op::Present(_)) => "a present".into(),
            None => "nothing".into(),
        };
        let behind: Vec<_> = tail
            .held
            .iter()
            .skip(1)
            .take(12)
            .map(|op| match op {
                Op::Run(r) => format!("run of {} writing {}", r.segs.len(), r.segs.iter().flat_map(|s| &s.marks).map(|m| format!("{:#x}={:#x}", m.va, m.value)).collect::<Vec<_>>().join(" ")),
                Op::Signal(f, v) => format!("signal {:#x}={v}", f.object() as usize),
                Op::Wait(f, v) => format!("wait {:#x}={v}", f.object() as usize),
                Op::Present(_) => "present".into(),
            })
            .collect();
        format!("{first}; the queue is at {} (done {}); behind it {}: {}", tail.point, q.completed(), tail.held.len() - 1, behind.join("; "))
    }

    /// Runs `op` on queue `me` under its lock; `Err` gives it back, partly done, when a gate holds it. `Ok(true)`
    /// when it registered writes (other queues' holds may go on).
    fn run_op(&self, me: u32, q: &HostQueue, tail: &mut Tail, op: Op) -> Result<bool, Op> {
        match op {
            Op::Run(run) => self.run(me, q, tail, run).map_err(Op::Run),
            Op::Signal(fence, value) => {
                if let Err(e) = self.publish(me, q, tail, fence, value) {
                    tracing::error!(queue = me, value, error = %e, "lgx: host Signal failed");
                }
                Ok(true)
            }
            Op::Wait(fence, value) => {
                if self.fence_wait(me, q, tail, &fence, value) { Ok(false) } else { Err(Op::Wait(fence, value)) }
            }
            Op::Present(present) => {
                // The presenter records on the graphics queue (queue 0): a present on another queue puts the graphics
                // queue behind that queue's work so far. (The presenter's own submission carries no waits of ours: where
                // the other queue is another one of the card, they go ahead of it.)
                if me != 0
                    && tail.point != 0
                    && let Some(g) = self.queue(0)
                {
                    let mut gt = g.lock();
                    HostQueue::wait_on(&mut gt, q, tail.point);
                    if q.card != g.card {
                        let point = gt.next();
                        g.submit(self.host(), &mut gt, &[], point);
                    }
                }
                // (Nor does it carry those the title asked of this queue since its last lists.)
                if me == 0 && !tail.waits.is_empty() {
                    let point = tail.next();
                    q.submit(self.host(), tail, &[], point);
                }
                present();
                Ok(false)
            }
        }
    }

    fn run(&self, me: u32, q: &HostQueue, tail: &mut Tail, mut run: Run) -> Result<bool, Run> {
        let host = self.host();
        let mut batch = std::mem::take(&mut tail.batch);
        static MERGE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let join = !run.upkept && *MERGE.get_or_init(|| larp_core::switch::on("LGX_JOIN_PROLOGUE"))
            && run.segs.iter().all(|seg| seg.gates.is_empty())
            && run.segs.iter().rev().skip(1).all(|seg| !seg.ends);
        if !run.upkept && !join {
            run.upkept = true;
            q.send_prologue(host, tail);
        }
        // The title writes of the lists in `batch`, and whether any were registered.
        let (mut marks, mut wrote) = (Vec::new(), false);
        let mut ended = false;
        while let Some(seg) = run.segs.front_mut() {
            if (ended || !seg.gates.is_empty()) && !batch.is_empty() {
                // The part before the gate gets a point of its own: it completes before the gate's writer starts on
                // another queue. So does a part that ends at a write: who waits for that goes behind it alone.
                let point = tail.next();
                q.submit(host, tail, &batch, point);
                batch.clear();
                wrote |= !marks.is_empty();
                self.register(&std::mem::take(&mut marks), me, point);
            }
            if !seg.gates.is_empty() {
                while let Some(gate) = seg.gates.first() {
                    match self.serve(me, q, tail, gate) {
                        Served::Card => {}
                        Served::Memory => run.stale = true,
                        Served::No => {
                            run.stale = true;
                            debug_assert!(batch.is_empty() && marks.is_empty());
                            super::retain(&mut tail.batch, batch);
                            return Err(run);
                        }
                    }
                    seg.gates.remove(0);
                }
                // (The word is read before what is due is, and the title writes them the other way round.)
                if std::mem::take(&mut run.stale) || crate::mem::moved::due() {
                    q.send_prologue(host, tail);
                }
            }
            if let Some(mut seg) = run.segs.pop_front() {
                marks.append(&mut seg.marks);
                ended = seg.ends;
                batch.push(seg.list.unwrap_or(q.full_wait));
            }
        }
        let point = if join {
            q.submit_with_prologue(host, tail, &mut batch)
        } else {
            let point = tail.next();
            q.submit(host, tail, &batch, point);
            point
        };
        super::retain(&mut tail.batch, batch);
        for a in &run.allocs {
            a.get().used(me, point);
        }
        for t in &run.tracks {
            t.sent(me, point);
        }
        if !marks.is_empty() {
            wrote = true;
            self.register(&marks, me, point);
        }
        Ok(wrote)
    }

    /// Serves `gate` for queue `me`: a host `Wait` on the point of a submission whose write passes it and which the
    /// card has not passed yet, also when the word already passes (the write landed while its submission still runs:
    /// the queue goes behind it, so nothing after the gate overlaps the writer's work, and the debug layer sees the two
    /// queues ordered); else nothing if the word passes. Only writes that are not in memory yet count ([`Self::coming`]):
    /// memory may have changed since the others.
    fn serve(&self, me: u32, _q: &HostQueue, tail: &mut Tail, gate: &Gate) -> Served {
        let writer = {
            let marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
            marks
                .iter()
                .filter(|r| r.mark.va == gate.va && gate.passes(written(gate, &r.mark)))
                .filter(|r| self.coming(r))
                .min_by_key(|r| r.point)
                .map(|r| (r.queue, r.point))
        };
        let Some((queue, point)) = writer else { return if gate.met() { Served::Memory } else { Served::No } };
        if queue != me
            && let Some(w) = self.queue(queue)
        {
            HostQueue::wait_on(tail, w, point);
        }
        Served::Card
    }
}

/// How a gate was served.
enum Served {
    /// The queue goes behind the submission that writes the word.
    Card,
    /// The word in memory passes.
    Memory,
    /// Not yet: the queue holds.
    No,
}

/// The word a gate sees once `mark` is written: a 32-bit write under a 64-bit gate keeps the high half in memory.
fn written(gate: &Gate, mark: &Mark) -> u64 {
    if gate.wide && !mark.wide {
        let hi = Gate { va: gate.va + 4, wide: false, ..*gate }.read().unwrap_or(0);
        hi << 32 | (mark.value & u64::from(u32::MAX))
    } else {
        mark.value
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::rec::gate::Cmp;
    use lgx_vk::HostBuffer;
    use lgx_vk::mem::{PAGE, Placement};

    /// One of these tests at a time: they share the graphics queue, and one of them holds it.
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// A list of the title's, as the queue takes it: what `f` records.
    fn list(host: &crate::host::Host, f: impl FnOnce(&ash::Device, vk::CommandBuffer)) -> vk::CommandBuffer {
        list_on(host, host.dev.gfx.family, f)
    }

    /// The same for a queue the title computes on.
    fn compute_list(host: &crate::host::Host, f: impl FnOnce(&ash::Device, vk::CommandBuffer)) -> vk::CommandBuffer {
        list_on(host, host.dev.card_queue(1).family, f)
    }

    fn list_on(host: &crate::host::Host, family: u32, f: impl FnOnce(&ash::Device, vk::CommandBuffer)) -> vk::CommandBuffer {
        let d = &host.dev.raw;
        // SAFETY: a pool of this test's, left to the process; the command buffer is recorded here and sent once.
        unsafe {
            let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family), None).unwrap();
            let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).unwrap()[0];
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()).unwrap();
            f(d, cb);
            d.end_command_buffer(cb).unwrap();
            cb
        }
    }

    /// A list that copies the page at title address `at` to `back`.
    fn page_read(host: &crate::host::Host, at: u64, back: &HostBuffer) -> vk::CommandBuffer {
        let (buffer, offset, _) = host.memory.buffer_at(at).unwrap();
        // SAFETY: a recording command buffer; `back` holds a page.
        list(host, |d, cb| unsafe { d.cmd_copy_buffer(cb, buffer, back.buffer, &[vk::BufferCopy { src_offset: offset, dst_offset: 0, size: PAGE }]) })
    }

    /// Runs `cb` as a submission of the title's on the graphics queue, and waits for it.
    fn run_list(queues: &HostQueues, cb: vk::CommandBuffer) {
        queues.submit_op(0, Op::Run(Run { segs: VecDeque::from([Seg { list: Some(cb), ..Seg::default() }]), ..Run::default() }));
        settle(queues);
    }

    /// Waits until the queue holds nothing back and the card is done with what it was sent.
    fn settle(queues: &HostQueues) {
        let asked = Instant::now();
        let point = loop {
            let tail = queues.queue(0).unwrap().lock();
            if tail.held.is_empty() {
                break tail.point;
            }
            drop(tail);
            assert!(asked.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        };
        assert!(queues.wait_point(0, point, Duration::from_secs(5)));
    }

    /// What one queue writes, another that waits for it reads: by the semaphore, or by the barrier of `LGX_ONE_QUEUE`.
    /// (The R9700's driver ends a submission before it starts the next, so there this passes with no wait as well.)
    #[test]
    fn a_queue_goes_behind_another() {
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        let host = queues.host();
        let other = queues.open(crate::sub::QueueKind::Compute).unwrap();
        const BYTES: u64 = 256 << 20;
        let filled = HostBuffer::new(&host.dev, BYTES, vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC, true).unwrap();
        let back = HostBuffer::new(&host.dev, PAGE, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        let run = |queue, cb| queues.submit_op(queue, Op::Run(Run { segs: VecDeque::from([Seg { list: Some(cb), ..Seg::default() }]), ..Run::default() }));
        let mut wrong = 0;
        for round in 1..=20u32 {
            // Both recorded ahead, and the first long, so that the card has it at work when the second arrives.
            // SAFETY: recording command buffers; live buffers of the sizes given.
            let fill = list(host, |d, cb| unsafe {
                for value in (round + 1..round + 20).chain([round]) {
                    // (None after the last: that is the queues' part.)
                    crate::tex::image::full_barrier(d, cb);
                    d.cmd_fill_buffer(cb, filled.buffer, 0, BYTES, value);
                }
            });
            // SAFETY: as above.
            let copy = compute_list(host, |d, cb| unsafe { d.cmd_copy_buffer(cb, filled.buffer, back.buffer, &[vk::BufferCopy { src_offset: BYTES - PAGE, dst_offset: 0, size: PAGE }]) });
            run(0, fill);
            let point = queues.queue(0).unwrap().lock().point;
            let q = queues.queue(other).unwrap();
            HostQueue::wait_on(&mut q.lock(), queues.queue(0).unwrap(), point);
            run(other, copy);
            let point = q.lock().point;
            assert!(queues.wait_point(other, point, Duration::from_secs(5)));
            // SAFETY: a page of words of ours; the card is done with it.
            let words = unsafe { std::slice::from_raw_parts(back.ptr.cast::<u32>(), PAGE as usize / 4) };
            wrong += u32::from(words.iter().any(|&w| w != round));
        }
        assert_eq!(wrong, 0, "rounds that read too early");
    }

    /// Card memory given back and taken again holds zeros for the title's next submission, sent the way the title's
    /// are. (The zeros went only into the prologue of the tests' own submitter, never into the game's.)
    #[test]
    fn card_memory_taken_again_is_zero() {
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        let host = queues.host();
        const AT: u64 = 0x7C_0000_0000;
        host.memory.reserve(AT, 16 * PAGE, Placement::Vram).unwrap();
        let back = HostBuffer::new(&host.dev, PAGE, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        // SAFETY: a page of words of ours; the card is done with it whenever this is asked.
        let words = || unsafe { std::slice::from_raw_parts(back.ptr.cast::<u32>(), PAGE as usize / 4) }.to_vec();
        for round in 0..2 {
            host.memory.commit(AT, PAGE).unwrap();
            let before = queues.queue(0).unwrap().lock().point;
            run_list(queues, page_read(host, AT, &back));
            if larp_core::switch::on("LGX_JOIN_PROLOGUE") {
                assert_eq!(queues.queue(0).unwrap().lock().point, before + 1, "zero and read share a submission");
            }
            assert!(words().iter().all(|&w| w == 0), "round {round}: {:#x}", words()[0]);
            let (buffer, offset, _) = host.memory.buffer_at(AT).unwrap();
            // SAFETY: a recording command buffer; the page is bound.
            run_list(queues, list(host, |d, cb| unsafe { d.cmd_fill_buffer(cb, buffer, offset, PAGE, 7) }));
            run_list(queues, page_read(host, AT, &back));
            assert!(words().iter().all(|&w| w == 7), "what the card writes stays");
            host.memory.decommit(AT, PAGE).unwrap();
        }
        host.memory.release(AT).unwrap();
    }

    /// A fence signal on a queue with nothing new to say still comes behind what the other queues sent before it: they
    /// share the card's one queue, and the title gives memory back by such signals. (A signal at the queue's last point
    /// was reached while the others' work still ran. With a compute queue of the card's own each queue's signals are its own
    /// alone, as D3D12 has it.)
    #[test]
    fn a_signal_comes_behind_all_sent_before_it() {
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        let host = queues.host();
        if host.dev.compute.is_some() {
            return println!("skipped: the card's compute queue is in use");
        }
        let other = queues.open(crate::sub::QueueKind::Compute).unwrap();
        const BYTES: u64 = 256 << 20;
        let filled = HostBuffer::new(&host.dev, BYTES, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
        let run = |queue, cb| queues.submit_op(queue, Op::Run(Run { segs: VecDeque::from([Seg { list: Some(cb), ..Seg::default() }]), ..Run::default() }));
        // SAFETY: a recording command buffer; a live buffer of that size.
        let fill = |times: u32| list(host, |d, cb| (0..times).for_each(|v| unsafe { d.cmd_fill_buffer(cb, filled.buffer, 0, BYTES, v) }));
        let fence = FenceRef::make(0).unwrap();
        let mut early = 0;
        for round in 1..=10 {
            run(other, fill(1));
            run(0, fill(40));
            let point = queues.queue(0).unwrap().lock().point;
            queues.submit_op(other, Op::Signal(FenceRef::new(fence.object()).unwrap(), round));
            let asked = Instant::now();
            while fence.value() < round {
                assert!(asked.elapsed() < Duration::from_secs(5), "the signal never came");
                std::hint::spin_loop();
            }
            early += u32::from(queues.queue(0).unwrap().completed() < point);
            settle(queues);
        }
        assert_eq!(early, 0, "rounds whose signal came while earlier work ran");
    }

    /// A page the card is shown other memory at, or that is taken away: a submission made before reads what was there,
    /// one made after what is. (With `LGX_SENDER` too, whose thread may still have the first; `LGX_SENDER_LATE` makes
    /// sure of that.)
    #[test]
    fn page_changes_keep_their_place_among_submissions() {
        use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        let host = queues.host();
        const AT: u64 = 0x7C_1000_0000;
        // SAFETY: pages of this test's at an address nothing else uses.
        let ram = unsafe { VirtualAlloc(Some(AT as *const _), 2 * PAGE as usize, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        assert_eq!(ram as u64, AT);
        // SAFETY: as above.
        unsafe { std::slice::from_raw_parts_mut(AT as *mut u32, 2 * PAGE as usize / 4) }.fill(103);
        host.memory.reserve(AT, 2 * PAGE, Placement::Host).unwrap();
        let slab = lgx_vk::card_store::make_slab(&host.dev).unwrap();
        // SAFETY: a recording command buffer; the slab is of more than a page.
        run_list(queues, list(host, |d, cb| unsafe { d.cmd_fill_buffer(cb, slab.buffer, 0, PAGE, 7) }));
        let back = [0; 4].map(|_| HostBuffer::new(&host.dev, PAGE, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap());
        let send = |cb| queues.submit_op(0, Op::Run(Run { segs: VecDeque::from([Seg { list: Some(cb), ..Seg::default() }]), ..Run::default() }));
        let mut wrong = Vec::new();
        for round in 0..20 {
            host.memory.commit(AT, 2 * PAGE).unwrap();
            let reads = [0, 0, PAGE, PAGE].iter().zip(&back).map(|(o, b)| page_read(host, AT + o, b)).collect::<Vec<_>>();
            send(reads[0]);
            host.memory.show_card(&[lgx_vk::mem::CardPages { at: AT, len: PAGE, memory: slab.memory, offset: 0 }]).unwrap();
            send(reads[1]);
            send(reads[2]);
            host.memory.decommit(AT + PAGE, PAGE).unwrap();
            send(reads[3]);
            settle(queues);
            // SAFETY: words of ours; the card is done with them.
            let got = back.each_ref().map(|b| unsafe { *b.ptr.cast::<u32>() });
            if got != [103, 7, 103, 0] {
                wrong.push((round, got));
            }
            host.memory.decommit(AT, PAGE).unwrap();
        }
        host.memory.release(AT).unwrap();
        lgx_vk::card_store::free_slab(&host.dev, slab);
        // SAFETY: the pages above; the card holds them no more.
        unsafe { VirtualFree(ram, 0, MEM_RELEASE) }.unwrap();
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    /// A submission that waits for a word it writes itself, further ahead, is not held: the word is known from the moment
    /// the part before the wait is sent. It is stored when that part is done, before anything told of the submission.
    #[test]
    fn a_submission_waits_for_its_own_word_on_the_card() {
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        static WORD: AtomicU64 = AtomicU64::new(0);
        let va = WORD.as_ptr() as u64;
        for value in 1..=20u64 {
            let marks = vec![Mark { va, value, wide: true, land: true }];
            let gates = vec![Gate { va, cmp: Cmp::GreaterEqual, value, wide: true }];
            queues.submit_op(0, Op::Run(Run { segs: VecDeque::from([Seg { marks, ..Seg::default() }, Seg { gates, ..Seg::default() }]), ..Run::default() }));
            assert!(queues.queue(0).unwrap().lock().held.is_empty(), "nothing to hold for");
        }
        settle(queues);
        let asked = Instant::now();
        while WORD.load(Ordering::Acquire) != 20 {
            assert!(asked.elapsed() < Duration::from_secs(5));
            std::thread::yield_now();
        }
    }

    /// What the title writes while its submission waits for a word, before it stores the word, is what the part behind
    /// the wait reads.
    #[test]
    fn writes_made_while_a_queue_holds_are_seen_behind_the_gate() {
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        let host = queues.host();
        let title = crate::mem::title();
        title.reserve_g().unwrap();
        let at = title.reserve_hot(PAGE).unwrap();
        assert_eq!(title.resolve(at), Some(Some(lgx_vk::mem::Placement::Host)));
        let write = |v: u32| {
            // SAFETY: title memory of this test's, served read-write.
            unsafe { (at as *mut u32).write_volatile(v) };
            crate::mem::written(at, 4);
        };
        let back = HostBuffer::new(&host.dev, PAGE, vk::BufferUsageFlags::TRANSFER_DST, false).unwrap();
        static WORD: AtomicU64 = AtomicU64::new(0);
        for value in 1..=3u32 {
            write(100 + value);
            let gate = Gate { va: WORD.as_ptr() as u64, cmp: Cmp::GreaterEqual, value: value.into(), wide: true };
            queues.submit_op(0, Op::Run(Run { segs: VecDeque::from([Seg { list: Some(page_read(host, at, &back)), gates: vec![gate], ..Seg::default() }]), ..Run::default() }));
            assert!(!queues.queue(0).unwrap().lock().held.is_empty(), "it waits");
            write(200 + value);
            WORD.store(value.into(), Ordering::Release);
            settle(queues);
            // SAFETY: the card is done with the buffer.
            assert_eq!(unsafe { back.ptr.cast::<u32>().read_volatile() }, 200 + value);
        }
        title.release_served(at).unwrap();
    }

    /// A queue behind a word the title's CPU stores goes on soon after the store, which nothing tells us of. (It waited
    /// for the completion thread's 100 ms tick, about once a frame.)
    #[test]
    fn a_word_the_cpu_stores_lets_the_queue_go_on() {
        if crate::obj::host().is_err() {
            return println!("skipped: no Vulkan card");
        }
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let queues = super::super::QUEUES.get().unwrap();
        static WORD: AtomicU64 = AtomicU64::new(0);
        let mut longest = Duration::ZERO;
        for value in 1..=6u64 {
            let gate = Gate { va: WORD.as_ptr() as u64, cmp: Cmp::GreaterEqual, value, wide: true };
            // (With nothing under way on the card, and the completion thread asleep.)
            std::thread::sleep(Duration::from_millis(10));
            queues.submit_op(0, Op::Run(Run { segs: VecDeque::from([Seg { list: None, gates: vec![gate], ..Seg::default() }]), ..Run::default() }));
            assert!(!queues.queue(0).unwrap().lock().held.is_empty(), "it waits");
            std::thread::sleep(Duration::from_millis(5));
            let q = queues.queue(0).unwrap();
            let said = queues.waits_for(q, &q.lock());
            assert!(said.contains(&format!("{:#x} GreaterEqual {value:#x}, holds Some({:x})", gate.va, value - 1)), "{said}");
            WORD.store(value, Ordering::Release);
            let stored = Instant::now();
            while !queues.queue(0).unwrap().lock().held.is_empty() {
                assert!(stored.elapsed() < Duration::from_secs(5));
                std::thread::yield_now();
            }
            longest = longest.max(stored.elapsed());
        }
        println!("longest from the store to the queue going on: {longest:?}");
        assert!(longest < Duration::from_millis(40), "{longest:?}");
    }
}

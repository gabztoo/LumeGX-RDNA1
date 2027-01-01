//! The completion thread: one thread, event-driven. Producers push `(queue, point, action)` under the
//! queue's lock (so each queue's points arrive in order); the thread waits on the queues' timeline semaphores at their
//! front points (`vkWaitSemaphores`, any, 1 ms slices while points are pending; 1 ms looks while a queue is held on a
//! word, which the title's CPU may store without telling us; a 100 ms tick otherwise), and applies
//! actions in point order once the card has passed their point: a title fence word is stored, then its address
//! waiters are woken, then its events set ([`FenceRef::reach`]).
//!
//! The thread is latency work: power throttling is off for it (an idle, windowless process otherwise has its
//! wakeups coalesced up to a timer tick: B-COMP p99 1-3.5 ms idle, ~150 us with throttling off) and its priority is raised.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use ash::vk;

use super::{HostQueues, MAX_QUEUES};
use crate::obj::{FenceRef, once};
use crate::rec::gate::Mark;

const TICK: Duration = Duration::from_millis(100);
/// A wait on the card while points are pending, between looks at the channel.
const SLICE_NS: u64 = 1_000_000;
/// Between looks at the words held queues wait for.
const HELD: Duration = Duration::from_millis(1);

pub(crate) enum Action {
    /// The title fence word reaches the value.
    Publish(FenceRef, u64),
    /// A title write the card could not make in place: stored here (a landing).
    Land(Mark),
}

/// All that is told of one point of a queue, or a part that stands by itself: it is taken off the channel in one piece.
struct Pending {
    queue: u32,
    point: u64,
    actions: Vec<Action>,
}

/// An auto-reset event, closed on drop.
pub struct Completion {
    /// (`None` only wakes the thread.)
    tx: Sender<Option<Pending>>,
    rx: Mutex<Option<Receiver<Option<Pending>>>>,
}

impl Completion {
    pub(super) fn new() -> Completion {
        let (tx, rx) = channel();
        Completion { tx, rx: Mutex::new(Some(rx)) }
    }

    pub(super) fn start(&self, queues: &'static HostQueues) -> std::io::Result<()> {
        let Some(rx) = self.rx.lock().unwrap_or_else(|e| e.into_inner()).take() else { return Ok(()) };
        std::thread::Builder::new().name("lgx-completion".into()).spawn(move || run(queues, rx))?;
        Ok(())
    }

    /// `actions` are due at `point`. Called before any other queue can find that point to wait for: what depends on them is
    /// then pushed behind them.
    pub(crate) fn push(&self, queue: u32, point: u64, actions: Vec<Action>) {
        if self.tx.send(Some(Pending { queue, point, actions })).is_err() {
            once!(error, "lgx: the completion thread is gone; fence words stop moving");
        }
    }

    /// A queue was held: the thread looks at what it waits for from now on.
    pub(crate) fn wake(&self) {
        let _ = self.tx.send(None);
    }
}

fn apply(action: Action) {
    match action {
        Action::Publish(fence, value) => fence.reach(value),
        Action::Land(m) => {
            // SAFETY: the title asked for this word to be written; it is the title's memory, mapped while it waits.
            unsafe {
                if m.wide {
                    (*(m.va as *const std::sync::atomic::AtomicU64)).store(m.value, std::sync::atomic::Ordering::Release);
                } else {
                    (*(m.va as *const std::sync::atomic::AtomicU32)).store(m.value as u32, std::sync::atomic::Ordering::Release);
                }
            }
            if crate::mem::fed(m.va) {
                crate::mem::written(m.va, if m.wide { 8 } else { 4 });
            }
        }
    }
}

/// The completion thread is latency work: no power throttling (EcoQoS coalesces an idle process's wakeups up to a
/// timer tick) and a raised priority.
pub(super) fn latency_thread() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE, THREAD_PRIORITY_HIGHEST,
        ThreadPowerThrottling,
    };
    let state = THREAD_POWER_THROTTLING_STATE {
        Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the current thread's pseudo handle and a local of the size given.
    unsafe {
        let me = GetCurrentThread();
        if SetThreadInformation(me, ThreadPowerThrottling, (&raw const state).cast(), size_of::<THREAD_POWER_THROTTLING_STATE>() as u32) == 0 {
            once!(warn, "lgx: the completion thread keeps power throttling");
        }
        SetThreadPriority(me, THREAD_PRIORITY_HIGHEST);
    }
}

/// The points every queue has passed, all at one moment: a queue that waited for another is never seen past its wait with
/// the other still ahead of what it waited for. (They only grow: none moved between two readings that are the same.) False
/// if the card is lost: no point tells anything then.
#[must_use]
fn passed(done: &mut [u64; MAX_QUEUES], completed: impl Fn(usize) -> Option<u64>) -> bool {
    loop {
        let mut moved = false;
        for (i, seen) in done.iter_mut().enumerate() {
            let now = completed(i).unwrap_or(0);
            if now == lgx_vk::submit::LOST {
                return false;
            }
            moved |= std::mem::replace(seen, now) != now;
        }
        if !moved {
            return true;
        }
    }
}

/// Takes those of `pending` whose points are `done`, in the order they came in, across queues: an operation is told of
/// only after those it waited for, so of two values for one word the later one is stored last, and a fence is raised
/// behind the words written before it.
fn ready(pending: &mut VecDeque<Pending>, done: &[u64; MAX_QUEUES], mut each: impl FnMut(Pending)) {
    for _ in 0..pending.len() {
        if let Some(p) = pending.pop_front() {
            if p.point <= done[p.queue as usize] { each(p) } else { pending.push_back(p) }
        }
    }
}

fn run(queues: &'static HostQueues, rx: Receiver<Option<Pending>>) {
    latency_thread();
    let mut pending = VecDeque::new();
    let mut done = [0; MAX_QUEUES];
    let mut sems = Vec::with_capacity(MAX_QUEUES);
    let mut vals = Vec::with_capacity(MAX_QUEUES);
    loop {
        pending.extend(std::iter::from_fn(|| rx.try_recv().ok()).flatten());
        // Of every queue, with points pending or not: at a loss all of them may be held behind one another with nothing
        // pending. (No call need fail: with all work "done" there is nothing left to wait for.)
        if let Some((queue, _)) = queues.opened().find(|(_, q)| q.completed() == lgx_vk::submit::LOST) {
            once!(error, queue, "lgx: the card is lost: a queue's timeline says so");
            crate::sub::lost(&queues.host().dev);
            pending.clear();
            std::thread::sleep(TICK);
            continue;
        }
        let mut landed = [0; MAX_QUEUES];
        if !pending.is_empty() {
            if !passed(&mut done, |i| queues.queue(i as u32).map(|q| q.completed())) {
                continue;
            }
            ready(&mut pending, &done, |p| {
                landed[p.queue as usize] = p.point;
                p.actions.into_iter().for_each(apply);
            });
        }
        sems.clear();
        vals.clear();
        for (i, q) in queues.opened() {
            if landed[i as usize] != 0 {
                q.landed.store(landed[i as usize], std::sync::atomic::Ordering::Release);
            }
            if let Some(next) = pending.iter().find(|p| p.queue == i) {
                sems.push(q.timeline.sem);
                vals.push(next.point);
            }
        }
        // Points passed and words stored may serve held gates.
        queues.recheck();
        if sems.is_empty() {
            match rx.recv_timeout(if queues.holding() > 0 { HELD } else { TICK }) {
                Ok(Some(p)) => pending.push_back(p),
                Ok(None) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            continue;
        }
        let info = vk::SemaphoreWaitInfo::default().flags(vk::SemaphoreWaitFlags::ANY).semaphores(&sems).values(&vals);
        // SAFETY: live timeline semaphores of the queues.
        match unsafe { queues.host().dev.raw.wait_semaphores(&info, SLICE_NS) } {
            Ok(()) | Err(vk::Result::TIMEOUT) => {}
            Err(e) => {
                once!(error, error = %e, "lgx: the completion wait failed (card lost?); polling at the tick");
                if e == vk::Result::ERROR_DEVICE_LOST {
                    crate::sub::lost(&queues.host().dev);
                }
                std::thread::sleep(TICK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(queue: u32, point: u64, value: u64) -> Pending {
        Pending { queue, point, actions: vec![Action::Land(Mark { va: 8, value, wide: true, land: true })] }
    }

    /// Of two queues that write one word, one behind the other, the later value is stored last, whatever their numbers;
    /// what is not done stays, in its order.
    #[test]
    fn words_are_stored_in_the_order_they_came_in() {
        let mut pending = VecDeque::from([word(1, 1, 5), word(0, 1, 6), word(1, 2, 7), word(0, 2, 8), word(0, 3, 9)]);
        let mut done = [0; MAX_QUEUES];
        (done[0], done[1]) = (2, 1);
        let mut stored = Vec::new();
        ready(&mut pending, &done, |p| stored.push((p.queue, p.point)));
        assert_eq!(stored, [(1, 1), (0, 1), (0, 2)]);
        assert_eq!(pending.iter().map(|p| (p.queue, p.point)).collect::<Vec<_>>(), [(1, 2), (0, 3)]);
    }

    /// Queue 1 waits for queue 0, and both pass while the points are read, behind the reading of 0: both are seen.
    #[test]
    fn the_points_of_all_queues_are_of_one_moment() {
        let reads = std::cell::Cell::new(0);
        let mut done = [0; MAX_QUEUES];
        assert!(passed(&mut done, |i| {
            reads.set(reads.get() + 1);
            (i < 2).then_some(u64::from(reads.get() > 1))
        }));
        assert_eq!(done[..2], [1, 1]);
        assert!(!passed(&mut done, |i| Some(if i == 1 { lgx_vk::submit::LOST } else { 1 })), "a lost card has passed nothing");
    }
}

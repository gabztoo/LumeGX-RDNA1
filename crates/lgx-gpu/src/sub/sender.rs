//! `LGX_SENDER`: the thread that hands submissions to the driver. The driver takes a few and then holds the caller until
//! the card begins one of them, for up to 2.5 ms: on the title's own thread that made its next lists late, and the card
//! ran dry. Here the queues only leave their work, in the order it is to run, and the thread sends all that lies there
//! with one call, a submission for each piece: while the driver holds it, more comes together for the next call.
//!
//! Each piece begins with a full barrier, and passes its queue's point when it is done. One that
//! only signals goes with the piece before it. (`LGX_SENDER_JOIN`: all in one submission, whose end passes the points.)
//!
//! Changes of the card's page table keep their place among the pieces, as if each had been sent when it was left: a piece
//! takes along those queued by then, which go to the driver behind the pieces before it, and one made at once (memory
//! given back) first has all that was left before it sent. Work left earlier may still read the pages as they were.
//!
//! With a compute queue of the card's own (`LGX_COMPUTE_QUEUE`) one thread still sends for both, in the order the work was
//! left: a call for each run of pieces of one queue. A piece that waits for the other queue begins a submission, which
//! carries the wait as a semaphore's; what it waits for was left, and so sent, before it.
//!
//! Whoever uses the card's queue directly for work that belongs behind the title's calls [`all_sent`] first.

use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

use ash::vk;

use super::spent;
use crate::host::Host;
use crate::obj::once;

/// One submission of a queue.
pub(super) struct Piece {
    pub lane: usize,
    /// The queue of the card it goes to ([`lgx_vk::Device::card_queue`]).
    pub card: usize,
    /// Points of the card's other queue it goes behind.
    pub waits: Vec<(vk::Semaphore, u64)>,
    pub commands: Vec<vk::CommandBuffer>,
    /// The queue's timeline and the point to signal.
    pub signal: (vk::Semaphore, u64),
    /// A command buffer that is a full barrier and may be sent any number of times.
    pub barrier: vk::CommandBuffer,
    /// Page changes made since the piece before: they go ahead of this one ([`leave`] puts them here).
    pub binds: Vec<(vk::Buffer, vk::SparseMemoryBind)>,
}

/// Tests: the sender waits this many microseconds before it sends (`LGX_SENDER_LATE`).
fn late() -> u64 {
    static LATE: OnceLock<u64> = OnceLock::new();
    *LATE.get_or_init(|| std::env::var("LGX_SENDER_LATE").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// Tests: every piece goes as a submission of its own, none joined (`LGX_SENDER_ALONE`).
fn alone() -> bool {
    static ALONE: OnceLock<bool> = OnceLock::new();
    *ALONE.get_or_init(|| larp_core::switch::on("LGX_SENDER_ALONE"))
}

/// `LGX_PAGES_BEHIND`: the card changes pages only once it is past all the work sent before, not beside it.
fn pages_behind() -> bool {
    static BEHIND: OnceLock<bool> = OnceLock::new();
    *BEHIND.get_or_init(|| larp_core::switch::on("LGX_PAGES_BEHIND"))
}

/// Tests: this many changes of unused pages ahead of every call (`LGX_BIND_STORM`).
fn storm() -> u32 {
    static STORM: OnceLock<u32> = OnceLock::new();
    *STORM.get_or_init(|| std::env::var("LGX_BIND_STORM").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// `LGX_SENDER_JOIN`: what is sent together is one submission, not one a piece.
fn join() -> bool {
    static JOIN: OnceLock<bool> = OnceLock::new();
    *JOIN.get_or_init(|| larp_core::switch::on("LGX_SENDER_JOIN"))
}

#[derive(Default)]
struct Line {
    waiting: Vec<Piece>,
    /// Pieces left here so far, and those the driver has.
    left: u64,
    sent: u64,
}

struct Sender {
    line: Mutex<Line>,
    /// Pieces were left; pieces were sent.
    came: Condvar,
    went: Condvar,
}

static SENDER: OnceLock<Option<&'static Sender>> = OnceLock::new();

fn sender() -> Option<&'static Sender> {
    *SENDER.get_or_init(|| {
        let host = crate::host::vk()?;
        // (A trail that waits and a kept submission look at each submission by itself.)
        if !super::one_queue() || !larp_core::switch::on("LGX_SENDER") || crate::rec::trail::waits() || crate::rec::freeze::on() {
            return None;
        }
        let s: &'static Sender = Box::leak(Box::new(Sender { line: Mutex::default(), came: Condvar::new(), went: Condvar::new() }));
        let made = std::thread::Builder::new().name("lgx-sender".into()).spawn(move || run(s, host));
        made.inspect_err(|e| tracing::error!(error = %e, "lgx: no thread to send from; the title's threads send")).ok()?;
        lgx_vk::mem::ahead_of_binds(all_sent);
        if crate::rec::trail::on() {
            lgx_vk::submit::on_barrier(crate::rec::trail::past);
        }
        Some(s)
    })
}

impl Sender {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Whether [`leave`] takes pieces.
pub(super) fn on() -> bool {
    sender().is_some()
}

/// Leaves `piece` to be sent behind those left before it. The caller holds the lock that orders the queues.
pub(super) fn leave(host: &Host, mut piece: Piece) {
    let Some(s) = sender() else { return };
    let mut line = s.line();
    // (With the line held: a bind made at once finds these either queued still or in the line.)
    piece.binds = host.memory.take_binds();
    line.waiting.push(piece);
    line.left += 1;
    drop(line);
    s.came.notify_one();
}

/// Returns once the driver has all that was left before the call.
pub(crate) fn all_sent() {
    let Some(Some(s)) = SENDER.get() else { return };
    let mut line = s.line();
    let left = line.left;
    while line.sent < left {
        line = s.went.wait(line).unwrap_or_else(|e| e.into_inner());
    }
}

fn run(s: &'static Sender, host: &'static Host) {
    super::completion::latency_thread();
    let mut pieces = Vec::new();
    let mut bound = [None; 2];
    let mut barriers = [0, 1].map(|card| Barriers::new(host, card).inspect_err(|e| tracing::warn!(error = %e, "lgx: no barriers of the sender's own")).ok());
    loop {
        let mut line = s.line();
        while line.waiting.is_empty() {
            line = s.came.wait(line).unwrap_or_else(|e| e.into_inner());
        }
        if late() > 0 {
            drop(line);
            std::thread::sleep(std::time::Duration::from_micros(late()));
            line = s.line();
        }
        std::mem::swap(&mut line.waiting, &mut pieces);
        drop(line);
        // (A piece with page changes begins a submission of its own: what comes before it may read the pages as they were.)
        pieces.chunk_by(|before, p| p.binds.is_empty() && p.card == before.card && !alone()).for_each(|together| {
            let card = together[0].card;
            send(host, together, &mut bound[card], barriers[card].as_mut());
        });
        s.line().sent += pieces.len() as u64;
        s.went.notify_all();
        pieces.clear();
    }
}

/// Barriers for the pieces of a submission, each in one place of one submission at a time. (The queues' own may be sent
/// any number of times, but losses of the card lay between two pieces of a submission that had one of them many times.)
struct Barriers {
    pool: vk::CommandPool,
    free: Vec<vk::CommandBuffer>,
    /// Those sent, with a point of their submission, oldest first.
    busy: std::collections::VecDeque<(Vec<vk::CommandBuffer>, vk::Semaphore, u64)>,
}

impl Barriers {
    fn new(host: &Host, card: usize) -> Result<Barriers, vk::Result> {
        // SAFETY: a pool on the family of the queue they go to, used by the sender's thread alone and left to the process.
        let pool = unsafe { host.dev.raw.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.card_queue(card).family), None)? };
        Ok(Barriers { pool, free: Vec::new(), busy: Default::default() })
    }

    /// Takes back those of submissions the card has completed.
    fn collect(&mut self, d: &ash::Device) {
        while let Some((_, sem, value)) = self.busy.front() {
            // SAFETY: a queue's timeline, which lives as long as the process.
            if unsafe { d.get_semaphore_counter_value(*sem) }.unwrap_or(0) < *value {
                return;
            }
            self.free.extend(self.busy.pop_front().into_iter().flat_map(|b| b.0));
        }
    }

    /// Puts one of its own in each place of `commands` that holds one of `shared`; those used.
    fn place(&mut self, d: &ash::Device, commands: &mut [vk::CommandBuffer], shared: impl Fn(vk::CommandBuffer) -> bool) -> Vec<vk::CommandBuffer> {
        let mut used = Vec::new();
        for cb in commands.iter_mut().filter(|cb| shared(**cb)) {
            match self.free.pop().map_or_else(|| lgx_vk::submit::full_wait_once(d, self.pool), Ok) {
                Ok(own) => {
                    used.push(own);
                    *cb = own;
                }
                Err(e) => {
                    once!(warn, error = %e, "lgx: no barrier of the sender's own; the queue's is sent");
                }
            }
        }
        used
    }
}

/// One submission of a call: the other queue's points it waits for, its command buffers, and the points it signals.
#[derive(Debug, Default, PartialEq)]
struct Batch {
    waits: Vec<(vk::Semaphore, u64)>,
    commands: Vec<vk::CommandBuffer>,
    signals: Vec<(vk::Semaphore, u64)>,
}

/// `pieces` as the submissions of one call, in order: each piece one, which signals its own point, so that the points
/// are passed as the card gets there. One without commands only signals, and does so with the submission before it, but
/// for one that waits for the card's other queue: neither its signal nor what follows may go ahead of that.
/// `join`: all of them in one submission instead, whose end passes all the points. Each piece begins with a full barrier
/// (submissions of a queue only start in order), the first too: what was sent with the call before may still run, and
/// the order must not depend on what happens to go together.
/// `ends`: each submission ends with a full barrier too, if it has commands ([`crate::rec::named::kept_in_cache`]). That
/// one holds for all that comes later in the queue, so the next submission of the call begins with none.
fn batches(pieces: &[Piece], join: bool, ends: bool) -> Vec<Batch> {
    let mut all: Vec<Batch> = Vec::with_capacity(pieces.len());
    for p in pieces {
        let behind = ends && !join && all.last().is_some_and(|b| !b.commands.is_empty());
        if all.is_empty() || !join && !p.commands.is_empty() || !p.waits.is_empty() {
            all.push(Batch::default());
        }
        let Some(b) = all.last_mut() else { continue };
        b.waits.extend_from_slice(&p.waits);
        if !p.commands.is_empty() {
            // (A piece that waits for another queue's begins with one of its own.)
            let own = if p.commands[0] == p.barrier { &p.commands[1..] } else { &p.commands[..] };
            if !behind {
                b.commands.push(p.barrier);
            }
            b.commands.extend_from_slice(own);
        }
        // (A semaphore once in a submission.)
        match b.signals.iter_mut().find(|s| s.0 == p.signal.0) {
            Some(s) => s.1 = p.signal.1,
            None => b.signals.push(p.signal),
        }
    }
    if let Some(p) = pieces.first().filter(|_| ends) {
        all.iter_mut().filter(|b| !b.commands.is_empty()).for_each(|b| b.commands.push(p.barrier));
    }
    all
}

/// Sends `pieces` with one call behind the page changes of the first. `bound`: the last page change a submission waited for; those after it are behind it too.
fn send(host: &Host, pieces: &[Piece], bound: &mut Option<(vk::Semaphore, u64)>, barriers: Option<&mut Barriers>) {
    let mut batches = batches(pieces, join(), crate::rec::named::kept_in_cache());
    if let Some(b) = barriers {
        b.collect(&host.dev.raw);
        let mut used = Vec::new();
        for batch in &mut batches {
            used.extend(b.place(&host.dev.raw, &mut batch.commands, |cb| pieces.iter().any(|p| p.barrier == cb)));
        }
        // (The last point: the card is past the whole call then.)
        if let Some(p) = pieces.last().filter(|_| !used.is_empty()) {
            b.busy.push_back((used, p.signal.0, p.signal.1));
        }
    }
    if storm() > 0
        && let Err(e) = host.memory.storm(storm())
    {
        once!(error, error = %e, "lgx: the storm's page changes were refused");
    }
    if let Err(e) = spent::time(spent::Part::Pages, || host.memory.send_binds(&pieces[0].binds)) {
        crate::mem::moved::binds_refused();
        once!(error, error = %e, "lgx: title pages not shown where they were asked to be; the card may be lost");
    }
    let order = lgx_vk::mem::no_page_changes();
    let bind = lgx_vk::mem::bound_wait().map(|w| (w.semaphore, w.value)).filter(|w| *bound != Some(*w));
    let all = vk::PipelineStageFlags2::ALL_COMMANDS;
    let of = |&(sem, value): &(vk::Semaphore, u64)| vk::SemaphoreSubmitInfo::default().semaphore(sem).value(value).stage_mask(all);
    // (The first alone waits for the pages: a wait holds what comes later in the queue too.)
    let infos: Vec<(Vec<_>, Vec<_>, Vec<_>)> = batches
        .iter()
        .enumerate()
        .map(|(k, b)| (bind.iter().filter(|_| k == 0).chain(&b.waits).map(of).collect(), b.commands.iter().map(|&cb| vk::CommandBufferSubmitInfo::default().command_buffer(cb)).collect(), b.signals.iter().map(of).collect()))
        .collect();
    let submits: Vec<_> = infos
        .iter()
        .map(|(wi, cbi, si)| vk::SubmitInfo2::default().command_buffer_infos(cbi).wait_semaphore_infos(wi).signal_semaphore_infos(si))
        .collect();
    let waited: usize = infos.iter().map(|i| i.0.len()).sum();
    let q = host.dev.card_queue(pieces[0].card).raw.lock().unwrap_or_else(|e| e.into_inner());
    let from = std::time::Instant::now();
    // SAFETY: recorded, ended command buffers and live semaphores; the queue is held.
    let sent = spent::time(spent::Part::Submit, || unsafe { host.dev.raw.queue_submit2(*q, &submits, vk::Fence::null()) });
    drop(q);
    // (The last point: each piece begins with a full barrier, so the card is past the others too.)
    if let Some(p) = pieces.last().filter(|_| sent.is_ok() && pages_behind()) {
        lgx_vk::mem::change_pages_behind(p.card, p.signal.0, p.signal.1);
    }
    drop(order);
    let commands: Vec<_> = batches.iter().flat_map(|b| &b.commands).copied().collect();
    crate::rec::program_time::sent(from, pieces[0].lane as u32, &commands, waited);
    if crate::rec::trail::on() {
        keep(from, pieces, bind, sent);
    }
    pieces.iter().for_each(|p| crate::rec::trail::submitted(&host.dev, &p.commands, p.signal.0, p.signal.1));
    if let Err(e) = sent {
        once!(error, error = %e, "lgx: queue submit failed; the card may be lost");
        if e == vk::Result::ERROR_DEVICE_LOST {
            super::lost(&host.dev);
        }
    } else if bind.is_some() {
        *bound = bind;
    }
    if crate::counters::batch_stats() {
        use crate::counters::{Counter, add, bump};
        bump(Counter::QueueSubmits);
        add(Counter::QueueBuffers, commands.len() as u64);
        add(Counter::QueueWaits, waited as u64);
    }
}

/// What was handed to the driver last, for the trail: when, the points, how many page changes went ahead and the value
/// waited for, and how long the call took.
static LAST: Mutex<std::collections::VecDeque<(std::time::Instant, String)>> = Mutex::new(std::collections::VecDeque::new());

fn keep(from: std::time::Instant, pieces: &[Piece], bind: Option<(vk::Semaphore, u64)>, sent: ash::prelude::VkResult<()>) {
    let points: Vec<String> = pieces.iter().map(|p| format!("{}:{}({})", p.lane, p.signal.1, p.commands.len())).collect();
    let text = format!("{} binds, wait {:?}, {sent:?} in {} us: {}", pieces[0].binds.len(), bind.map(|b| b.1), from.elapsed().as_micros(), points.join(" "));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.push_back((from, text));
    if last.len() > 24 {
        last.pop_front();
    }
}

/// The card is lost: says what was handed over last, and how far the page changes came.
pub(crate) fn said() {
    let Ok(last) = LAST.try_lock() else { return };
    if last.is_empty() {
        return;
    }
    tracing::error!(asked = ?lgx_vk::mem::bound_wait().map(|w| w.value), done = lgx_vk::mem::bound_done(), "lgx sender: page changes");
    for (from, text) in last.iter() {
        tracing::error!(ms_ago = from.elapsed().as_millis() as u64, "lgx sender: {text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk::Handle;

    /// Each place gets a barrier of its own, and one goes back to the free ones only behind its submission.
    #[test]
    fn a_barrier_is_in_one_place_at_a_time() {
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let d = &host.dev.raw;
        let mut b = Barriers::new(host, 0).unwrap();
        let (shared, work) = (vk::CommandBuffer::from_raw(100), vk::CommandBuffer::from_raw(1));
        let mut commands = [work, shared, work, shared, work, shared];
        let used = b.place(d, &mut commands, |cb| cb == shared);
        assert_eq!([commands[1], commands[3], commands[5]].as_slice(), used);
        assert!(!used.contains(&shared) && used[0] != used[1] && used[1] != used[2] && used[0] != used[2]);
        assert_eq!([commands[0], commands[2], commands[4]], [work; 3]);
        let t = lgx_vk::submit::Timeline::new(&host.dev, 0).unwrap();
        b.busy.push_back((used.clone(), t.sem, 1));
        b.collect(d);
        assert!(b.free.is_empty(), "taken back before the card was done");
        // SAFETY: a live timeline of this test.
        unsafe { d.signal_semaphore(&vk::SemaphoreSignalInfo::default().semaphore(t.sem).value(1)) }.unwrap();
        b.collect(d);
        assert_eq!(b.free, used);
    }

    fn pieces() -> Vec<Piece> {
        let piece = |lane: usize, commands: &[u64], point| Piece {
            lane,
            card: 0,
            waits: Vec::new(),
            commands: commands.iter().map(|&c| vk::CommandBuffer::from_raw(c)).collect(),
            signal: (vk::Semaphore::from_raw(lane as u64 + 1), point),
            barrier: vk::CommandBuffer::from_raw(100 + lane as u64),
            binds: Vec::new(),
        };
        // (The last but one waits for another queue: a barrier of its own first.)
        vec![piece(0, &[1, 2], 5), piece(0, &[], 6), piece(1, &[], 1), piece(1, &[3], 2), piece(1, &[101, 5], 3), piece(0, &[4], 7)]
    }

    fn batch(commands: &[u64], signals: &[(u64, u64)]) -> Batch {
        Batch { waits: Vec::new(), commands: commands.iter().map(|&c| vk::CommandBuffer::from_raw(c)).collect(), signals: signals.iter().map(|&(s, v)| (vk::Semaphore::from_raw(s), v)).collect() }
    }

    #[test]
    fn each_piece_is_a_submission_and_signals_go_with_the_one_before() {
        let want = [batch(&[100, 1, 2], &[(1, 6), (2, 1)]), batch(&[101, 3], &[(2, 2)]), batch(&[101, 5], &[(2, 3)]), batch(&[100, 4], &[(1, 7)])];
        assert_eq!(batches(&pieces(), false, false), want);
        // Where each ends with a barrier, only the first begins with one.
        let want = [batch(&[100, 1, 2, 100], &[(1, 6), (2, 1)]), batch(&[3, 100], &[(2, 2)]), batch(&[5, 100], &[(2, 3)]), batch(&[4, 100], &[(1, 7)])];
        assert_eq!(batches(&pieces(), false, true), want);
        // Behind a submission that only signals nothing is in order yet.
        assert_eq!(batches(&pieces()[1..4], false, true), [batch(&[], &[(1, 6), (2, 1)]), batch(&[101, 3, 100], &[(2, 2)])]);
        // Nothing before it in the call: a submission that only signals.
        assert_eq!(batches(&pieces()[1..2], false, true), [batch(&[], &[(1, 6)])]);
        assert_eq!(batches(&pieces()[1..4], false, false), [batch(&[], &[(1, 6), (2, 1)]), batch(&[101, 3], &[(2, 2)])]);
    }

    /// What waits for the card's other queue begins a submission of its own, also a signal alone: the one before does not
    /// wait, and is not told of late.
    #[test]
    fn a_wait_for_the_other_queue_begins_a_submission() {
        let mut all = pieces();
        let point = (vk::Semaphore::from_raw(9), 4);
        all[1].waits.push(point);
        all[3].waits.push(point);
        let waits = |mut b: Batch| {
            b.waits.push(point);
            b
        };
        let want = [
            batch(&[100, 1, 2], &[(1, 5)]),
            waits(batch(&[], &[(1, 6), (2, 1)])),
            waits(batch(&[101, 3], &[(2, 2)])),
            batch(&[101, 5], &[(2, 3)]),
            batch(&[100, 4], &[(1, 7)]),
        ];
        assert_eq!(batches(&all, false, false), want);
    }

    #[test]
    fn joined_pieces_are_one_submission() {
        assert_eq!(batches(&pieces(), true, false), [batch(&[100, 1, 2, 101, 3, 101, 5, 100, 4], &[(1, 7), (2, 3)])]);
        assert_eq!(batches(&pieces(), true, true), [batch(&[100, 1, 2, 101, 3, 101, 5, 100, 4, 100], &[(1, 7), (2, 3)])]);
    }
}

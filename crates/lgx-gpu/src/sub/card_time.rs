//! The time the card works (`LGX_CARD_TIME`, off by default): a time stamp before and after each submission, added up
//! into a counter as they come back. Submissions that overlap are counted once, so against the time of a frame it says
//! how much of it the card was busy, and how much it waited for us.

use std::sync::Mutex;

use ash::vk;

use crate::counters::{Counter, add};
use crate::host::Host;

pub const CARD_TIME: &str = "LGX_CARD_TIME";

/// Submissions measured at once; one more goes unmeasured.
const SLOTS: u32 = 1024;

struct Clock {
    stamps: vk::QueryPool,
    /// For each queue of the card, its pool and the command buffers that stamp the start and the end, by slot, recorded
    /// when a slot is first used there.
    of: Vec<(vk::CommandPool, Vec<Option<[vk::CommandBuffer; 2]>>)>,
    /// Submissions stamped, and those read back.
    sent: u64,
    read: u64,
    /// The latest end read.
    end: u64,
    /// Nanoseconds a tick.
    tick: f64,
    /// Nanoseconds not counted yet (the counter takes whole microseconds).
    left: f64,
}

impl Clock {
    fn new(host: &Host) -> Result<Clock, vk::Result> {
        let d = &host.dev.raw;
        // SAFETY: plain creations on a live device, kept to the end.
        unsafe {
            let stamps = d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP).query_count(2 * SLOTS), None)?;
            d.reset_query_pool(stamps, 0, 2 * SLOTS);
            let mut of = Vec::new();
            for q in std::iter::once(&host.dev.gfx).chain(&host.dev.compute) {
                of.push((d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(q.family), None)?, vec![None; SLOTS as usize]));
            }
            let tick = f64::from(host.dev.instance.get_physical_device_properties(host.dev.pd).limits.timestamp_period);
            Ok(Clock { stamps, of, sent: 0, read: 0, end: 0, tick, left: 0.0 })
        }
    }

    /// The command buffers of the next submission, which goes to queue `card` of the card.
    fn next(&mut self, d: &ash::Device, card: usize) -> Option<[vk::CommandBuffer; 2]> {
        let slot = (self.sent % u64::from(SLOTS)) as usize;
        let (pool, cbs) = self.of.get_mut(card)?;
        if cbs[slot].is_none() {
            // SAFETY: new command buffers of the clock's pool, which one thread at a time uses.
            unsafe {
                let new = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(*pool).command_buffer_count(2)).ok()?;
                for (k, stage) in [vk::PipelineStageFlags2::TOP_OF_PIPE, vk::PipelineStageFlags2::ALL_COMMANDS].into_iter().enumerate() {
                    d.begin_command_buffer(new[k], &vk::CommandBufferBeginInfo::default()).ok()?;
                    d.cmd_write_timestamp2(new[k], stage, self.stamps, (2 * slot + k) as u32);
                    d.end_command_buffer(new[k]).ok()?;
                }
                cbs[slot] = Some([new[0], new[1]]);
            }
        }
        self.sent += 1;
        cbs[slot]
    }

    /// Takes what the card has finished, in order.
    fn collect(&mut self, d: &ash::Device) {
        while self.read < self.sent {
            let first = 2 * (self.read % u64::from(SLOTS)) as u32;
            let mut at = [0u64; 2];
            // SAFETY: two stamps of the pool into two words; reset once both are there, before the slot is used again.
            unsafe {
                if d.get_query_pool_results(self.stamps, first, &mut at, vk::QueryResultFlags::TYPE_64).is_err() {
                    return;
                }
                d.reset_query_pool(self.stamps, first, 2);
            }
            self.read += 1;
            self.left += busy(&mut self.end, at) as f64 * self.tick;
        }
    }
}

/// The ticks of `[start, end]` after `latest`, which moves on.
fn busy(latest: &mut u64, [start, end]: [u64; 2]) -> u64 {
    let n = end.saturating_sub(start.max(*latest));
    *latest = end.max(*latest);
    n
}

/// The command buffers to put around the next submission, on queue `card` of the card, if it is to be measured. Called in the order of the
/// submissions, one at a time.
pub(super) fn around(host: &Host, card: usize) -> Option<[vk::CommandBuffer; 2]> {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| larp_core::switch::on(CARD_TIME)) {
        return None;
    }
    static CLOCK: Mutex<Option<Option<Clock>>> = Mutex::new(None);
    let mut clock = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    let clock = clock.get_or_insert_with(|| Clock::new(host).map_err(|e| tracing::warn!("lgx: the card's time is not measured: {e}")).ok()).as_mut()?;
    clock.collect(&host.dev.raw);
    let whole = (clock.left / 1000.0).floor();
    clock.left -= whole * 1000.0;
    add(Counter::CardUs, whole as u64);
    if clock.sent - clock.read == u64::from(SLOTS) {
        return None;
    }
    clock.next(&host.dev.raw, card)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_work_counts_once() {
        let mut latest = 0;
        let n: Vec<u64> = [[10, 20], [15, 25], [16, 18], [40, 41]].into_iter().map(|s| busy(&mut latest, s)).collect();
        assert_eq!((n, latest), (vec![10, 5, 0, 1], 41));
    }

    /// Fills of a known order take time on the card, and more than its slots of them go round.
    #[test]
    fn the_card_says_how_long_it_worked() {
        let Some(host) = crate::host::vk() else { return println!("skipped: no Vulkan card") };
        let mut clock = Clock::new(host).unwrap();
        let sub = lgx_vk::submit::Submitter::new(&host.dev).unwrap();
        let memory = lgx_vk::HostBuffer::new(&host.dev, 16 << 20, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
        for k in 0..SLOTS as usize + 8 {
            let cmd = sub.begin().unwrap();
            let [start, end] = clock.next(&host.dev.raw, 0).unwrap();
            // SAFETY: recording command buffers of this test and the clock's own, one submission at a time.
            unsafe { host.dev.raw.cmd_fill_buffer(cmd.cb, memory.buffer, 0, 16 << 20, k as u32) };
            let stamp = |cb: vk::CommandBuffer| {
                let cbs = [vk::CommandBufferSubmitInfo::default().command_buffer(cb)];
                let q = host.dev.gfx.raw.lock().unwrap();
                // SAFETY: as above; the queue is held.
                unsafe { host.dev.raw.queue_submit2(*q, &[vk::SubmitInfo2::default().command_buffer_infos(&cbs)], vk::Fence::null()) }.unwrap();
            };
            stamp(start);
            sub.submit_wait(cmd).unwrap();
            stamp(end);
            sub.submit_wait(sub.begin().unwrap()).unwrap();
            clock.collect(&host.dev.raw);
            assert_eq!(clock.read, clock.sent, "submission {k}");
        }
        let ms = clock.left / 1e6;
        assert!(ms > 0.5 && ms < 20_000.0, "{ms} ms for {} fills of 16 MiB", SLOTS + 8);
    }

    /// Isolate submission and LGX_CARD_TIME costs without title shaders or game data.
    /// Hold the useful command buffers fixed and vary only the grouping and stamps.
    #[test]
    #[ignore = "on-card timing experiment"]
    fn submission_cost() {
        let host = crate::host::vk().expect("Vulkan card");
        let dev = &host.dev;
        let d = &dev.raw;
        let line = lgx_vk::submit::Timeline::new(dev, 0).unwrap();
        let mut clock = Clock::new(host).unwrap();
        const N: usize = 224;
        let memory = lgx_vk::HostBuffer::new(dev, (4 * N) as u64, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap();
        // SAFETY: a private pool on the graphics family. Each buffer writes a separate word.
        let commands = unsafe {
            let info = vk::CommandBufferAllocateInfo::default().command_pool(clock.of[0].0).command_buffer_count(N as u32);
            let cmds = d.allocate_command_buffers(&info).unwrap();
            for (i, &cb) in cmds.iter().enumerate() {
                d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default()).unwrap();
                d.cmd_fill_buffer(cb, memory.buffer, (4 * i) as u64, 4, i as u32);
                d.end_command_buffer(cb).unwrap();
            }
            cmds
        };
        let q = dev.gfx.raw.lock().unwrap_or_else(|e| e.into_inner());
        let mut infos = Vec::with_capacity(N + 2);
        let mut samples = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let cases = [(10, false), (60, false), (60, true), (10, true)];
        for round in 0..104 {
            for i in 0..cases.len() {
                let index = (round + i) % cases.len();
                let (groups, timed) = cases[index];
                let start = std::time::Instant::now();
                for j in 0..groups {
                    let stamps = timed.then(|| clock.next(d, 0).unwrap());
                    let work = &commands[j * N / groups..(j + 1) * N / groups];
                    infos.clear();
                    let mut push = |cb| infos.push(vk::CommandBufferSubmitInfo::default().command_buffer(cb));
                    if let Some([a, _]) = stamps { push(a); }
                    work.iter().copied().for_each(&mut push);
                    if let Some([_, b]) = stamps { push(b); }
                    let signal = [vk::SemaphoreSubmitInfo::default().semaphore(line.sem).value(line.reserve()).stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
                    let submit = vk::SubmitInfo2::default().command_buffer_infos(&infos).signal_semaphore_infos(&signal);
                    // SAFETY: the queue is held. Each buffer executes once before the idle wait.
                    unsafe { d.queue_submit2(*q, &[submit], vk::Fence::null()).unwrap() };
                }
                let sent = start.elapsed().as_nanos();
                // SAFETY: this thread holds the queue until the test completes.
                unsafe { d.queue_wait_idle(*q).unwrap() };
                clock.collect(d);
                assert_eq!(clock.read, clock.sent);
                if round >= 4 {
                    samples[index].push((sent, start.elapsed().as_nanos()));
                }
            }
        }
        for ((groups, timed), mut times) in cases.into_iter().zip(samples) {
            times.sort_unstable();
            let cpu = times[50].0;
            times.sort_unstable_by_key(|t| t.1);
            println!("{groups} submits, timing {timed}, median CPU {cpu} ns, drained {} ns, p90 {} ns", times[50].1, times[90].1);
        }
        // SAFETY: all submissions drained, pool and queries are private to this test.
        unsafe {
            clock.of.iter().for_each(|(pool, _)| d.destroy_command_pool(*pool, None));
            d.destroy_query_pool(clock.stamps, None);
        }
    }
}

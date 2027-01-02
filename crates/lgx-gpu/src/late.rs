//! What "Shorter input delay" (`larp_gpu::latetick`) goes by, as seen here: when the title's submit thread begins a frame,
//! how long that frame's first work lay on the card's queue, how long its present was held, and how long the card had
//! nothing to do. It only looks: the ticks are held over there. Asked for by nobody, nothing is measured.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Who is told. Times are in microseconds.
pub struct Told {
    pub wanted: fn() -> bool,
    /// The submit thread begins a frame.
    pub begins: fn(),
    /// A present was held for the title's cap.
    pub slept: fn(u64),
    /// A frame's first work lay this long before the card came to it.
    pub line: fn(u64),
    /// The card stood idle.
    pub idle: fn(u64),
    /// The title presents: how long ago the game tick of that frame began, 0 where it is not known.
    pub age: fn() -> u64,
}

static TOLD: OnceLock<Told> = OnceLock::new();
/// The next work sent is a frame's first.
static FIRST: AtomicBool = AtomicBool::new(false);
/// The last point sent to the title's graphics queue.
static SENT: AtomicU64 = AtomicU64::new(0);
static WATCH: Mutex<Watch> = Mutex::new(Watch { ahead: VecDeque::new(), dry: None });
static MORE: Condvar = Condvar::new();

struct Watch {
    /// The points ahead of frames' first work, and when that was sent, oldest first.
    ahead: VecDeque<(u64, Instant)>,
    /// Since when the card has nothing to do.
    dry: Option<Instant>,
}

/// The longest one wait for the card: a lost one answers no more.
const MOST: Duration = Duration::from_secs(1);

pub fn tell(told: Told) {
    let _ = TOLD.set(told);
}

fn wanted() -> Option<&'static Told> {
    TOLD.get().filter(|t| (t.wanted)())
}

fn watch() -> std::sync::MutexGuard<'static, Watch> {
    WATCH.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn begins() {
    if let Some(told) = TOLD.get() {
        (told.begins)();
        FIRST.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn slept(by: Duration) {
    if let Some(told) = wanted() {
        (told.slept)(by.as_micros() as u64);
    }
}

/// When the game tick of the frame presented now began.
pub(crate) fn tick() -> Option<Instant> {
    let age = TOLD.get().map_or(0, |t| (t.age)());
    Instant::now().checked_sub(Duration::from_micros(age)).filter(|_| age != 0)
}

/// Work goes to the title's graphics queue at `point`, behind `before`.
pub(crate) fn sent(before: u64, point: u64) {
    let Some(told) = wanted() else { return };
    static THREAD: OnceLock<bool> = OnceLock::new();
    let runs = *THREAD.get_or_init(|| match std::thread::Builder::new().name("lgx late ticks".to_owned()).spawn(run) {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!(error = %e, "lgx: late ticks: no thread; the ticks are not held");
            false
        }
    });
    if !runs {
        return;
    }
    let now = Instant::now();
    let mut watch = watch();
    SENT.store(point, Ordering::Release);
    if FIRST.swap(false, Ordering::Relaxed) {
        watch.ahead.push_back((before, now));
    }
    if let Some(since) = watch.dry.take() {
        (told.idle)(now.saturating_duration_since(since).as_micros() as u64);
    }
    drop(watch);
    MORE.notify_one();
}

fn run() {
    loop {
        let Some(all) = crate::sub::queues() else { return };
        // (Both at once: what is sent from here on lies behind `last`, and so its line is not missed meanwhile.)
        let (ahead, last) = {
            let mut watch = watch();
            (watch.ahead.pop_front(), SENT.load(Ordering::Acquire))
        };
        // A frame's first work: the card comes to it when it is past what was sent before.
        if let Some((before, at)) = ahead {
            let passed = all.wait_point(0, before, MOST);
            if let Some(told) = wanted().filter(|_| passed) {
                (told.line)(at.elapsed().as_micros() as u64);
            }
            continue;
        }
        if !all.wait_point(0, last, MOST) {
            continue;
        }
        // (Work of the title's other queues is work too.)
        if !all.finished(MOST) {
            continue;
        }
        let mut watch = watch();
        if SENT.load(Ordering::Acquire) == last && watch.ahead.is_empty() {
            watch.dry.get_or_insert_with(Instant::now);
            drop(MORE.wait_while(watch, |w| w.ahead.is_empty() && SENT.load(Ordering::Acquire) == last).unwrap_or_else(|e| e.into_inner()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ash::vk;

    /// Microseconds told: frames begun, in line, idle; the last two summed.
    static SAID: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

    /// Work of 15 ms sent every 30 ms finds the card idle half of the time and is begun at once; sent two frames ahead it lies
    /// in line for both, and the card is never idle.
    #[test]
    #[ignore = "needs a card, and the process for itself"]
    fn the_line_and_the_idle_card_are_seen() {
        let _card = crate::tex::on_card::Card::get().expect("a card");
        let host = crate::host::vk().unwrap();
        if crate::sub::queues().is_none() {
            crate::sub::HostQueues::create(host).unwrap();
        }
        let (q, d) = (crate::sub::queues().unwrap(), &host.dev.raw);
        tell(Told {
            wanted: || true,
            begins: || _ = SAID[0].fetch_add(1, Ordering::Relaxed),
            slept: |_| (),
            line: |us| _ = SAID[1].fetch_add(us, Ordering::Relaxed),
            idle: |us| _ = SAID[2].fetch_add(us, Ordering::Relaxed),
            age: || 0,
        });
        let filled = std::mem::ManuallyDrop::new(lgx_vk::HostBuffer::new(&host.dev, 64 << 20, vk::BufferUsageFlags::TRANSFER_DST, true).unwrap());
        let recorded = |n: u32| {
            let all = vk::PipelineStageFlags2::ALL_COMMANDS;
            // SAFETY: a pool and a buffer that stay to the end, recorded here alone.
            unsafe {
                let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.gfx.family), None).unwrap();
                let cb = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)).unwrap()[0];
                d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::SIMULTANEOUS_USE)).unwrap();
                for _ in 0..n {
                    d.cmd_fill_buffer(cb, filled.buffer, 0, vk::WHOLE_SIZE, 7);
                    lgx_vk::submit::barrier(d, cb, all, vk::AccessFlags2::MEMORY_WRITE, all, vk::AccessFlags2::MEMORY_WRITE);
                }
                d.end_command_buffer(cb).unwrap();
                cb
            }
        };
        let frame = |cb| {
            begins();
            q.queue(0).unwrap().sent_alone(host, cb)
        };
        let trial = recorded(200);
        q.wait_point(0, frame(trial), MOST);
        let from = Instant::now();
        q.wait_point(0, frame(trial), MOST);
        let work = recorded((200.0 * 0.015 / from.elapsed().as_secs_f32()) as u32);
        let played = |ahead: usize| {
            let mut points = std::collections::VecDeque::new();
            let begun = Instant::now();
            (0..3).for_each(|_| points.push_back(frame(work)));
            while points.len() > ahead {
                q.wait_point(0, points.pop_front().unwrap(), MOST);
            }
            SAID.iter().for_each(|s| s.store(0, Ordering::Relaxed));
            let from = Instant::now();
            for k in 1..=60 {
                if ahead == 0 {
                    std::thread::sleep((from + Duration::from_millis(30) * k).saturating_duration_since(Instant::now()));
                }
                points.push_back(frame(work));
                while points.len() > ahead.max(1) {
                    q.wait_point(0, points.pop_front().unwrap(), MOST);
                }
            }
            let each = from.elapsed().as_secs_f32() * 1e3 / 60.0;
            points.drain(..).for_each(|p| _ = q.wait_point(0, p, MOST));
            std::thread::sleep(Duration::from_millis(20));
            let [n, line, idle] = [0, 1, 2].map(|k| SAID[k].load(Ordering::Relaxed) as f32);
            let all = (each, line / n / 1e3, idle / n / 1e3);
            println!("{ahead} ahead, after {:?}: a frame {:.1} ms, in line {:.1} ms, idle {:.1} ms", begun.elapsed(), all.0, all.1, all.2);
            all
        };
        let (each, line, idle) = played(0);
        assert!((29.0..32.0).contains(&each) && line < 1.0 && (11.0..18.0).contains(&idle), "sent when the card is idle");
        let (each, line, idle) = played(2);
        assert!((12.0..18.0).contains(&each) && (each * 1.5..each * 2.2).contains(&line) && idle < 1.0, "sent ahead");
    }
}

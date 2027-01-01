//! Shows pictures in their time, on a thread of its own: a generated one as soon as the card has made both, the title's own
//! half a frame behind it. The title's thread hands them over and goes on; it never waits for a picture to be shown, only
//! for a free image of the swapchain, as ever.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lgx_vk::present::Ticket;
use lgx_vk::submit::Timeline;

/// Frames further apart than this have no rhythm: a loading screen, a hitch.
const APART: Duration = Duration::from_millis(150);
/// The longest the title's own picture is held back.
const LONGEST: Duration = Duration::from_millis(40);
/// How long the card may take for a present's work before its pictures go out all the same.
const PATIENCE_NS: u64 = 2_000_000_000;
/// Shown pictures between two lines in the log.
const REPORT: usize = 2400;

/// How far the title's frames are apart on the card.
#[derive(Default)]
struct Rhythm {
    last: Option<Instant>,
    usual: Duration,
}

impl Rhythm {
    /// A frame was done at `at`: how long its own picture is held behind the generated one.
    fn done(&mut self, at: Instant) -> Duration {
        let gap = self.last.replace(at).map(|last| at.saturating_duration_since(last));
        self.usual = match gap {
            Some(gap) if gap <= APART && self.usual.is_zero() => gap,
            Some(gap) if gap <= APART => (self.usual * 3 + gap) / 4,
            _ => Duration::ZERO,
        };
        (self.usual / 2).min(LONGEST)
    }
}

/// One present's pictures, in the order they are shown, and the point at which the card has made them.
struct Frame {
    between: Option<Ticket>,
    own: Ticket,
    point: u64,
}

#[derive(Default)]
struct Line {
    frames: VecDeque<Frame>,
    /// Taken from the line, not shown yet.
    busy: bool,
    ends: bool,
}

struct Shared {
    line: Mutex<Line>,
    told: Condvar,
    /// The swapchain no longer fits its window.
    stale: AtomicBool,
    timeline: Arc<Timeline>,
}

impl Shared {
    fn line(&self) -> std::sync::MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn next(&self) -> Option<Frame> {
        let mut line = self.line();
        line.busy = false;
        self.told.notify_all();
        loop {
            if let Some(frame) = line.frames.pop_front() {
                line.busy = true;
                return Some(frame);
            }
            if line.ends {
                return None;
            }
            line = self.told.wait(line).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The card has made the next present's pictures too: what is held back is late.
    fn pressed(&self) -> bool {
        let next = self.line().frames.front().map(|f| f.point);
        next.is_some_and(|point| self.timeline.completed() >= point)
    }

    fn show(&self, ticket: &Ticket) {
        if !ticket.show().is_ok_and(|fits| fits) {
            self.stale.store(true, Ordering::Release);
        }
    }

    fn run(&self) {
        let (mut rhythm, mut told) = (Rhythm::default(), Gaps::default());
        while let Some(frame) = self.next() {
            self.timeline.wait(frame.point, PATIENCE_NS);
            let done = Instant::now();
            let held = rhythm.done(done);
            if let Some(between) = &frame.between {
                self.show(between);
                told.shown(Instant::now(), true);
                let until = done + held;
                while let Some(left) = until.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()) {
                    if self.pressed() {
                        told.late += 1;
                        break;
                    }
                    std::thread::sleep(left.min(Duration::from_millis(1)));
                }
            }
            self.show(&frame.own);
            told.shown(Instant::now(), false);
        }
    }
}

/// What the log says of how evenly the pictures come.
#[derive(Default)]
struct Gaps {
    last: Option<Instant>,
    ms: Vec<f32>,
    generated: u32,
    late: u32,
}

impl Gaps {
    fn shown(&mut self, at: Instant, generated: bool) {
        if let Some(last) = self.last.replace(at) {
            self.ms.push((at - last).as_secs_f32() * 1e3);
        }
        self.generated += u32::from(generated);
        if self.ms.len() >= REPORT {
            let seconds = self.ms.iter().sum::<f32>() / 1e3;
            self.ms.sort_by(f32::total_cmp);
            let at = |part: f32| format!("{:.1}", self.ms[((self.ms.len() - 1) as f32 * part) as usize]);
            tracing::info!(shown = self.ms.len(), generated = self.generated, a_second = format!("{:.1}", self.ms.len() as f32 / seconds.max(1e-3)),
                gap_ms_5 = at(0.05), gap_ms_half = at(0.5), gap_ms_95 = at(0.95), gap_ms_99 = at(0.99), late = self.late, "lgx: pictures shown with frame generation");
            *self = Gaps { last: self.last, ..Gaps::default() };
        }
    }
}

/// The thread, and what goes to it.
pub(super) struct Paced {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Paced {
    pub(super) fn new(timeline: Arc<Timeline>) -> Option<Paced> {
        let shared = Arc::new(Shared { line: Mutex::default(), told: Condvar::new(), stale: AtomicBool::new(false), timeline });
        let its = shared.clone();
        let thread = std::thread::Builder::new()
            .name("lgx shown pictures".to_owned())
            .spawn(move || {
                use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
                // (It sleeps nearly always, and a picture shown late is seen.)
                // SAFETY: a plain call on our own thread.
                unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                its.run();
            })
            .ok()?;
        Some(Paced { shared, thread: Some(thread) })
    }

    pub(super) fn show(&self, between: Option<Ticket>, own: Ticket, point: u64) {
        self.shared.line().frames.push_back(Frame { between, own, point });
        self.shared.told.notify_all();
    }

    /// Everything handed over is shown. Before the swapchain is made again or goes.
    pub(super) fn drain(&self) {
        let mut line = self.shared.line();
        while line.busy || !line.frames.is_empty() {
            line = self.shared.told.wait(line).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Whether the swapchain has to be made again, said once.
    pub(super) fn stale(&self) -> bool {
        self.shared.stale.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Paced {
    fn drop(&mut self) {
        self.shared.line().ends = true;
        self.shared.told.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_s_picture_is_held_half_a_frame() {
        let (mut r, start) = (Rhythm::default(), Instant::now());
        let ms = Duration::from_millis;
        assert_eq!(r.done(start), Duration::ZERO, "nothing is known of the first");
        assert_eq!(r.done(start + ms(24)), ms(12));
        assert_eq!(r.done(start + ms(48)), ms(12));
        // One slow frame moves it by a quarter of what it was late.
        assert_eq!(r.done(start + ms(48 + 40)), ms(14));
    }

    #[test]
    fn a_hitch_holds_nothing_back() {
        let (mut r, start) = (Rhythm::default(), Instant::now());
        let ms = Duration::from_millis;
        r.done(start);
        r.done(start + ms(20));
        assert_eq!(r.done(start + ms(520)), Duration::ZERO);
        assert_eq!(r.done(start + ms(540)), ms(10), "the rhythm behind it is found anew");
        let mut slow = Rhythm::default();
        slow.done(start);
        assert_eq!(slow.done(start + ms(140)), LONGEST);
    }
}

//! Shows a present's pictures in their time, on a thread of its own.
//! The title hands them over and goes on; it waits only where too many frames are still to be shown ([`Paced::room`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use ash::vk;
use lgx_vk::present::{Picture, Screen};
use lgx_vk::submit::Timeline;

/// Frames further apart than this have no rhythm: a loading screen, a hitch.
const APART: Duration = Duration::from_millis(150);
/// The longest a frame is taken to last.
const LONGEST: Duration = Duration::from_millis(80);
/// How long the card may take for a present's work before its pictures go out all the same.
const PATIENCE_NS: u64 = 2_000_000_000;
/// How much of what a picture is off its moment the next one makes up for.
const BACK: f32 = 0.15;
/// A picture this far off its moment begins the steps anew.
const OFF: f32 = 30e-3;
/// How long a picture is still held once the card has made the next frame's too.
const HELD: Duration = Duration::from_millis(8);
/// Frames handed over and not begun to be shown, at the most: the card still makes one or two.
const WAITING: usize = 2;
/// Shown pictures between two lines in the log.
const REPORT: usize = 2400;

/// How far the title's frames are apart on the card.
#[derive(Default)]
struct Rhythm {
    last: Option<Instant>,
    usual: Duration,
}

impl Rhythm {
    /// A frame was done at `at`: the usual time between frames.
    fn done(&mut self, at: Instant) -> Duration {
        let gap = self.last.replace(at).map(|last| at.saturating_duration_since(last));
        self.usual = match gap {
            Some(gap) if gap <= APART && self.usual.is_zero() => gap,
            Some(gap) if gap <= APART => (self.usual * 3 + gap) / 4,
            _ => Duration::ZERO,
        };
        self.usual.min(LONGEST)
    }
}

/// When the pictures are shown: at the even steps of their moments, which follow the card's own times only slowly. By each
/// frame's completion alone a picture came early or late by all that the title's frames differ.
#[derive(Default)]
struct Steps {
    /// The last picture's time and moment.
    last: Option<(Instant, f32)>,
}

impl Steps {
    /// The time for the picture at `moment` of a frame whose own time for it is `due`; `first` of that frame.
    fn next(&mut self, due: Instant, moment: f32, first: bool, usual: Duration) -> Instant {
        let at = match self.last {
            Some((at, was)) if !usual.is_zero() => {
                let even = at + usual.mul_f32((moment - was + if first { 1.0 } else { 0.0 }).max(0.0));
                // (Signed: later than the even step, or sooner.)
                let off = due.saturating_duration_since(even).as_secs_f32() - even.saturating_duration_since(due).as_secs_f32();
                if off.abs() > OFF {
                    due
                } else if off >= 0.0 {
                    even + Duration::from_secs_f32(off * BACK)
                } else {
                    even - Duration::from_secs_f32(-off * BACK)
                }
            }
            _ => due,
        };
        self.last = Some((at, moment));
        at
    }
}

/// One present's pictures, in the order they are shown, and the point at which the card has made them.
struct Frame {
    pictures: Vec<(Arc<Picture>, f32)>,
    start: f32,
    made: Made,
}

/// A value of a timeline, which the card reaches behind a frame's last picture.
pub(super) type Made = (Arc<Timeline>, u64);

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
    /// On the swapchain as it is now; none while it is made again, or where it could not be.
    screen: Mutex<Option<Screen>>,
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

    /// Since when the card has made the next present's pictures too, as far as was looked: `seen` keeps it.
    fn pressed(&self, seen: &mut Option<Instant>) -> Option<Instant> {
        if seen.is_none() {
            let next = self.line().frames.front().map(|f| f.made.clone());
            if next.is_some_and(|(timeline, point)| timeline.completed() >= point) {
                *seen = Some(Instant::now());
            }
        }
        *seen
    }

    fn show(&self, picture: &Picture, made: &Made) {
        let shown = match self.screen.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            Some(screen) => screen.show(picture, (made.0.sem, made.1)),
            None => Ok(false),
        };
        // (No image came free in time: this one is not shown.)
        if !matches!(shown, Ok(true) | Err(lgx_vk::Error::Vk(vk::Result::TIMEOUT | vk::Result::NOT_READY))) {
            self.stale.store(true, Ordering::Release);
        }
    }

    fn run(&self) {
        let (mut rhythm, mut steps, mut told) = (Rhythm::default(), Steps::default(), Gaps::default());
        // (When the card was done with the frame after the one shown: this thread may have been holding a picture then.)
        let mut seen = None;
        while let Some(frame) = self.next() {
            frame.made.0.wait(frame.made.1, PATIENCE_NS);
            let done = seen.take().unwrap_or_else(Instant::now);
            let usual = rhythm.done(done);
            for (i, (picture, moment, delay)) in order(frame.pictures, frame.start, usual).enumerate() {
                let until = steps.next(done + delay, moment, i == 0, usual);
                while let Some(left) = until.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()) {
                    if self.pressed(&mut seen).is_some_and(|at| at.elapsed() >= HELD) {
                        told.late += 1;
                        break;
                    }
                    std::thread::sleep(left.min(Duration::from_millis(1)));
                }
                self.show(&picture, &frame.made);
                told.shown(Instant::now(), moment < 1.0);
            }
        }
    }
}

/// The time of each picture from the card's completion of the frame.
fn order<T>(pictures: Vec<(T, f32)>, start: f32, usual: Duration) -> impl Iterator<Item = (T, f32, Duration)> {
    pictures.into_iter().map(move |(picture, moment)| (picture, moment, usual.mul_f32(moment - start)))
}

/// Every picture shown, for the test of the whole presenter.
#[cfg(test)]
pub(super) static SHOWN: Mutex<Vec<(Instant, bool)>> = Mutex::new(Vec::new());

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
        #[cfg(test)]
        SHOWN.lock().unwrap().push((at, generated));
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
    pub(super) fn new() -> Option<Paced> {
        let shared = Arc::new(Shared { line: Mutex::default(), told: Condvar::new(), stale: AtomicBool::new(false), screen: Mutex::new(None) });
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

    /// Shows on `screen` from now on. Behind [`Paced::drain`]; with `None` nothing of the swapchain is kept.
    pub(super) fn on(&self, screen: Option<Screen>) {
        *self.shared.screen.lock().unwrap_or_else(|e| e.into_inner()) = screen;
    }

    /// Waits until another frame may be handed over, at most `patience`.
    pub(super) fn room(&self, patience: Duration) {
        let line = self.shared.line();
        drop(self.shared.told.wait_timeout_while(line, patience, |line| line.frames.len() >= WAITING));
    }

    pub(super) fn show(&self, pictures: Vec<(Arc<Picture>, f32)>, start: f32, made: Made) {
        self.shared.line().frames.push_back(Frame { pictures, start, made });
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
    fn the_usual_time_follows_the_title() {
        let (mut r, start) = (Rhythm::default(), Instant::now());
        let ms = Duration::from_millis;
        assert_eq!(r.done(start), Duration::ZERO, "nothing is known of the first");
        assert_eq!(r.done(start + ms(24)), ms(24));
        assert_eq!(r.done(start + ms(48)), ms(24));
        // One slow frame moves it by a quarter of what it was late.
        assert_eq!(r.done(start + ms(48 + 40)), ms(28));
    }

    #[test]
    fn pictures_follow_their_moments() {
        let ms = Duration::from_millis;
        let delays = |moments: &[f32]| order(moments.iter().copied().enumerate().collect(), moments[0], ms(40)).map(|(i, _, d)| (i, d)).collect::<Vec<_>>();
        assert_eq!(delays(&[0.5, 1.0]), [(0, ms(0)), (1, ms(20))]);
        assert_eq!(delays(&[0.25, 0.5, 0.75, 1.0]), [(0, ms(0)), (1, ms(10)), (2, ms(20)), (3, ms(30))]);
        assert_eq!(delays(&[0.125, 0.625]), [(0, ms(0)), (1, ms(20))]);
        assert_eq!(delays(&[1.0]), [(0, ms(0))]);
    }

    #[test]
    fn uneven_counts_keep_even_times_across_frames() {
        let ms = Duration::from_millis;
        let a = order(vec![(0, 2.0 / 3.0)], 0.0, ms(30));
        let b = order(vec![(1, 1.0 / 3.0), (2, 1.0)], 0.0, ms(30));
        let times: Vec<_> = a.map(|(_, _, d)| d.as_millis()).chain(b.map(|(_, _, d)| (ms(30) + d).as_millis())).collect();
        assert_eq!(times, [20, 40, 60]);
    }

    /// Frames that come 24 and 40 ms apart by turns, with two pictures each: shown by their frames' times they would be 8 to
    /// 24 ms apart.
    #[test]
    fn steps_stay_even_where_frames_do_not() {
        let (mut rhythm, mut steps, start) = (Rhythm::default(), Steps::default(), Instant::now());
        let (mut done, mut times) = (start, Vec::new());
        for frame in 0..60 {
            let usual = rhythm.done(done);
            for (i, moment) in [0.5, 1.0].into_iter().enumerate() {
                times.push(steps.next(done + usual.mul_f32(moment), moment, i == 0, usual));
            }
            done += Duration::from_millis(if frame % 2 == 0 { 24 } else { 40 });
        }
        let gaps: Vec<_> = times[20..].windows(2).map(|w| (w[1] - w[0]).as_secs_f32() * 1e3).collect();
        assert!(gaps.iter().all(|g| (13.0..19.0).contains(g)), "{gaps:.1?}");
        // A hitch begins them anew, at its own time.
        let late = *times.last().unwrap() + Duration::from_millis(90);
        assert_eq!(steps.next(late, 0.5, true, Duration::from_millis(32)), late);
    }

    #[test]
    fn a_hitch_holds_nothing_back() {
        let (mut r, start) = (Rhythm::default(), Instant::now());
        let ms = Duration::from_millis;
        r.done(start);
        r.done(start + ms(20));
        assert_eq!(r.done(start + ms(520)), Duration::ZERO);
        assert_eq!(r.done(start + ms(540)), ms(20), "the rhythm behind it is found anew");
        let mut slow = Rhythm::default();
        slow.done(start);
        assert_eq!(slow.done(start + ms(140)), LONGEST);
    }
}

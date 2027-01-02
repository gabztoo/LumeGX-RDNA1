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
/// How much of what the steps are off the card's times each frame makes up for, and at most how much of a frame.
const BACK: f32 = 0.15;
const BACK_MOST: f32 = 0.06;
/// A picture this much behind its step counts as late in the log.
const LATE: Duration = Duration::from_millis(3);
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

/// Where each frame's pictures are reckoned from: even steps, which follow the card's own times only slowly. By each frame's
/// completion alone its pictures come now sooner, now later, by all that the title's frames differ. The steps stay behind the
/// card by a quarter of what its frames are off them, so that fewer are made too late for theirs; by more a turn feels late.
#[derive(Default)]
struct Steps {
    /// When the last frame was made, and where the next one's pictures are to start.
    last: Option<(Instant, Instant)>,
    /// How far a frame is made off the time it stands for, in the mean; seconds.
    off: f32,
}

impl Steps {
    /// For the frame made at `made`, which stands for `long` (zero: no rhythm is known).
    fn next(&mut self, made: Instant, long: Duration) -> Instant {
        let step = long.as_secs_f32();
        let most = (0.4 * step).clamp(0.014, 0.03);
        let after = |t: Instant, s: f32| if s < 0.0 { t - Duration::from_secs_f32(-s) } else { t + Duration::from_secs_f32(s) };
        let from = match self.last {
            Some((was, next)) if !long.is_zero() && made.saturating_duration_since(was) < long.mul_f32(2.2).min(APART) => {
                let took = made.saturating_duration_since(was).as_secs_f32();
                self.off += ((took - step).abs() - self.off) / 12.0;
                let short = made.saturating_duration_since(next).as_secs_f32() - next.saturating_duration_since(made).as_secs_f32();
                let behind = (0.25 * self.off).min(most);
                // (What is not made yet cannot be shown; and never far behind, whatever the title does.)
                after(next, (BACK * (short + behind)).clamp(-BACK_MOST * step, BACK_MOST * step)).clamp(made, after(made, 2.0 * most))
            }
            // A start, or a hitch: from here on anew.
            _ if long.is_zero() => made,
            _ => after(made, (0.25 * self.off).min(most)),
        };
        self.last = Some((made, from + long));
        from
    }
}

/// One present's pictures, in the order they are shown, and the point at which the card has made them.
struct Frame {
    pictures: Vec<(Arc<Picture>, f32)>,
    start: f32,
    /// The time its moments were chosen for. Steps by another mean of the title's frames are not even.
    long: Duration,
    made: Made,
    /// When the title presented it, and when the game tick it was made by began.
    since: Instant,
    tick: Option<Instant>,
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

    /// Keeps in `seen` when the card was done with the next present's pictures, as soon as that is seen.
    fn look(&self, seen: &mut Option<Instant>) {
        if seen.is_none() {
            let next = self.line().frames.front().map(|f| f.made.clone());
            if next.is_some_and(|(timeline, point)| timeline.completed() >= point) {
                *seen = Some(Instant::now());
            }
        }
    }

    /// Does `what` with the screen; whether that went well.
    fn on_screen(&self, what: impl FnOnce(&mut Screen) -> Result<bool, lgx_vk::Error>) -> bool {
        let shown = self.screen.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map_or(Ok(false), what);
        // (No image came free in time: this one is not shown.)
        if !matches!(shown, Ok(true) | Err(lgx_vk::Error::Vk(vk::Result::TIMEOUT | vk::Result::NOT_READY))) {
            self.stale.store(true, Ordering::Release);
        }
        shown.is_ok()
    }

    fn run(&self) {
        let (mut rhythm, mut steps, mut told) = (Rhythm::default(), Steps::default(), Gaps::default());
        // (When the card was done with the frame after the one shown: this thread may have been holding a picture then.)
        let mut seen = None;
        while let Some(frame) = self.next() {
            frame.made.0.wait(frame.made.1, PATIENCE_NS);
            let done = seen.take().unwrap_or_else(Instant::now);
            let usual = match rhythm.done(done) {
                known if known.is_zero() || frame.long.is_zero() => known,
                _ => frame.long.min(LONGEST),
            };
            told.frame(done);
            let from = steps.next(done, usual);
            for (picture, moment, delay) in order(frame.pictures, frame.start, usual) {
                let until = from + delay;
                // (At once: the copy waits for what the card has to do before it, and a picture drawn at its time came late.)
                let drawn = self.on_screen(|screen| screen.draw(&picture, (frame.made.0.sem, frame.made.1)).map(|()| true));
                while let Some(left) = until.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()) {
                    self.look(&mut seen);
                    std::thread::sleep(left.min(Duration::from_millis(1)));
                }
                told.late += u32::from(until.elapsed() > LATE);
                if !(self.on_screen(Screen::flip) && drawn) {
                    told.dropped += 1;
                    continue;
                }
                told.shown(Instant::now(), moment < 1.0);
                if moment >= 1.0 {
                    told.own.push(frame.since.elapsed().as_secs_f32() * 1e3);
                    told.input.extend(frame.tick.map(|t| t.elapsed().as_secs_f32() * 1e3));
                }
            }
        }
    }
}

/// The time of each picture from where its frame's are reckoned from.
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
    /// Not shown: no image of the swapchain came free in time, or it no longer fits its window.
    dropped: u32,
    /// The last frame the card made, and the ms between each two.
    made: Option<Instant>,
    frames: Vec<f32>,
    /// The ms from the title's presents to its own pictures on the screen.
    own: Vec<f32>,
    /// The same from the start of the game ticks that made them: how old the input in them is.
    input: Vec<f32>,
}

impl Gaps {
    fn frame(&mut self, done: Instant) {
        if let Some(last) = self.made.replace(done) {
            self.frames.push(done.saturating_duration_since(last).as_secs_f32() * 1e3);
        }
    }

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
            self.frames.sort_by(f32::total_cmp);
            self.own.sort_by(f32::total_cmp);
            self.input.sort_by(f32::total_cmp);
            let of = |ms: &[f32], part: f32| format!("{:.1}", ms.get((ms.len().saturating_sub(1) as f32 * part) as usize).copied().unwrap_or_default());
            let at = |part| of(&self.ms, part);
            let made = |part| of(&self.frames, part);
            tracing::info!(shown = self.ms.len(), generated = self.generated, a_second = format!("{:.1}", self.ms.len() as f32 / seconds.max(1e-3)),
                gap_ms_5 = at(0.05), gap_ms_half = at(0.5), gap_ms_95 = at(0.95), gap_ms_99 = at(0.99), late = self.late, dropped = self.dropped,
                made_ms_5 = made(0.05), made_ms_half = made(0.5), made_ms_95 = made(0.95), own_after_ms_half = of(&self.own, 0.5), own_after_ms_95 = of(&self.own, 0.95),
                input_ms_half = of(&self.input, 0.5), input_ms_95 = of(&self.input, 0.95), "lgx: pictures shown with frame generation");
            *self = Gaps { last: self.last, made: self.made, ..Gaps::default() };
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

    pub(super) fn show(&self, pictures: Vec<(Arc<Picture>, f32)>, (start, long): (f32, Duration), tick: Option<Instant>, made: Made) {
        self.shared.line().frames.push_back(Frame { pictures, start, long, made, since: Instant::now(), tick });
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

    /// Frames that are made 24 and 40 ms after one another by turns, with two pictures each: shown by their frames' times
    /// they would be 8 to 24 ms apart.
    #[test]
    fn steps_stay_even_where_frames_do_not() {
        let (ms, long) = (Duration::from_millis, Duration::from_millis(32));
        let (mut steps, mut made, mut times) = (Steps::default(), Instant::now(), Vec::new());
        for frame in 0..60 {
            let from = steps.next(made, long);
            assert!(from >= made && from < made + ms(20), "{frame}");
            times.extend([from + long / 2, from + long]);
            made += ms(if frame % 2 == 0 { 24 } else { 40 });
        }
        let gaps: Vec<_> = times[20..].windows(2).map(|w| (w[1] - w[0]).as_secs_f32() * 1e3).collect();
        assert!(gaps.iter().all(|g| (14.0..18.0).contains(g)), "{gaps:.1?}");
        // A hitch begins them anew at its own time, a little behind; without a rhythm there is nothing to hold.
        let late = made + ms(90);
        assert!((late..late + ms(6)).contains(&steps.next(late, long)));
        assert_eq!(steps.next(late + ms(500), Duration::ZERO), late + ms(500));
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

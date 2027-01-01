//! Which frames came late, and what the layer was at in them (`LARP_STUTTER`).
//!
//! The frame-rate line's averages hide a late frame, and its "over 50 ms" count takes every frame
//! of a slow scene. Here a frame is late against those around it: longer than one and a half times
//! the median of the [`SIDE`] before it and the [`SIDE`] after it, and by [`AT_LEAST_US`] or more
//! ([`late`]). Held against the frames before it alone, every frame of a scene heavier than the one
//! before was late until the median had followed: the first frames after a load, against the loading
//! screen's 16.7 ms, and those after a cut. A frame is therefore judged, and its row written,
//! [`SIDE`] frames after it.
//!
//! Beside each frame stands what the layer's counters gained between its present and the one before
//! ([`Work`]). They are times summed over threads that run beside each other, so they can pass the
//! frame's own and do not add up to it: a work that is high in the late frames and low in the rest
//! is a suspect, not a proof. A late frame with none of them raised was held by the title itself,
//! by the driver inside a call, or by the system.
//!
//! `1`: a line in the log every [`REPORT_FRAMES`] frames. A path: that line, and a row a frame in
//! that file (tab separated).
//!
//! The frame's time is that of the present call. Beside it, at the row's end, stands the time from
//! the picture before to this one as the card finished them (`card_done_ms`) and as they came to the
//! screen (`screen_ms`), empty where not known (`crate::shown`). The line gives the 95th percentile
//! of the change from one frame to the next of all three, over the same frames.
//!
//! The row's last two columns are the title's own, as they stand at the present: the number of its
//! frame (`title_frame`) and its game clock in ms (`game_ms`). The number goes up by one each time
//! the title advances that clock, so not in a pause. Empty in a game version whose places for them
//! are not known ([`title_counters_at`]).
//!
//! Behind them, `card_busy_ms`: what the graphics queue ran of the lists sent in that frame, each from
//! its start to its end (with `LARP_CARD_TIMES` only, else empty). Then a column for each switch that
//! takes turns (`larp_core::turns`): the number of its block, above 0 with it on, below with it off.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// What is counted, in the order of [`NAMES`].
#[derive(Clone, Copy)]
pub(crate) enum Work {
    /// A draw or dispatch waited for its pipeline.
    Pipelines,
    /// A submission waited for a written-down list another thread records (`crate::thin`).
    Lists,
    /// The layer waited for the card.
    Card,
    /// Submissions prepared.
    Submissions,
    /// Title memory copied for the card.
    Copies,
    /// Streamed textures' levels sent.
    Textures,
    /// The title's wait for a frame event (its pacing).
    Pacing,
    /// Of [`Work::Textures`], host textures made at the send.
    Making,
    /// Of [`Work::Textures`], the levels' copies written down, with [`Work::Making`] in it.
    Recording,
    /// Of [`Work::Textures`], the textures made their handles' and the slots showing them made again.
    Showing,
    /// Of [`Work::Making`], textures of handles that had an older one to show meanwhile: what could
    /// have waited for a later submission.
    Behind,
    /// Of the submissions and not in [`Work::Textures`]: the texture events' own drain, the slots
    /// whose hold ended, and those of released textures.
    Events,
    /// Streamed levels detiled into upload memory, on the threads that read them.
    Detiling,
    /// The title's render phases, on the threads that record them (`crate::phases`).
    Phases,
    /// Of [`Work::Phases`], the time the thread did not run: it waited for a processor, or for
    /// something inside the phase. Only phases that lost [`HELD_AT_LEAST_US`] or more; the times
    /// say how many did.
    Held,
    /// Of [`Work::Events`], the texture events' uploads: read where no thread had, and copied.
    Drain,
    /// Of [`Work::Events`], the slots the events queued made; the times are slots, as for the next two.
    Slots,
    /// Of [`Work::Events`], the slots made whose hold ended.
    Unheld,
    /// Of [`Work::Events`], released textures' slots made null and the textures let go.
    Released,
    /// Of [`Work::Slots`] and [`Work::Showing`], those that held what they were to show and were left
    /// (`LARP_SLOT_BOOKS`): the times only.
    Same,
}

/// What a phase must have lost to count under [`Work::Held`]: below it are the short waits of
/// every frame.
pub(crate) const HELD_AT_LEAST_US: u64 = 2_000;

const WORKS: usize = 20;
const NAMES: [&str; WORKS] = [
    "pipelines", "lists", "card", "submissions", "copies", "textures", "pacing", "making", "recording", "showing", "behind",
    "events", "detiling", "phases", "held", "drain", "slots", "unheld", "released", "same",
];

/// Microseconds, then times, by [`Work`], since the run began.
static US: [AtomicU64; WORKS] = [const { AtomicU64::new(0) }; WORKS];
static TIMES: [AtomicU64; WORKS] = [const { AtomicU64::new(0) }; WORKS];

/// The frames a frame is held against, on each side of it.
const SIDE: usize = 15;
/// What a late frame is longer than the median by, at least.
const AT_LEAST_US: u32 = 8_000;
const REPORT_FRAMES: usize = 600;
/// A longer time between presents is a load or a menu, no stutter.
const BREAK_US: u32 = 5_000_000;

fn asked() -> Option<&'static str> {
    static ASKED: OnceLock<Option<String>> = OnceLock::new();
    ASKED
        .get_or_init(|| std::env::var("LARP_STUTTER").ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty() && v != "0"))
        .as_deref()
}

/// Whether anything is counted: for the lines here, or for `crate::slowframes`.
#[inline]
pub(crate) fn on() -> bool {
    asked().is_some() || crate::slowframes::on()
}

/// Whether the line or the rows are written here, for what only they have (`crate::shown`).
#[inline]
pub(crate) fn rows() -> bool {
    asked().is_some()
}

/// Where the title keeps the number of its frame and its game clock in ms.
static TITLE: OnceLock<(usize, usize)> = OnceLock::new();

/// The title's frame number is the u32 at `frame` and its game clock the one at `clock_ms`, for the
/// rows of `LARP_STUTTER`. Whether they are read.
///
/// # Safety
/// Both are aligned and readable for the rest of the process.
pub unsafe fn title_counters_at(frame: usize, clock_ms: usize) -> bool {
    asked().is_some_and(|v| v != "1") && TITLE.set((frame, clock_ms)).is_ok()
}

fn title_counters() -> Option<(u32, u32)> {
    let &(frame, clock) = TITLE.get()?;
    // SAFETY: `title_counters_at`'s caller vouches for both.
    Some(unsafe { ((frame as *const u32).read_volatile(), (clock as *const u32).read_volatile()) })
}

/// Counts `us` microseconds of `work`.
pub(crate) fn add(work: Work, us: u64) {
    if on() {
        add_times(work, us, 1);
    }
}

fn add_times(work: Work, us: u64, times: u64) {
    US[work as usize].fetch_add(us, Relaxed);
    TIMES[work as usize].fetch_add(times, Relaxed);
}

/// Counts the time from here to the drop.
pub(crate) struct Timed(Work, Option<Instant>, u64);

pub(crate) fn time(work: Work) -> Timed {
    Timed(work, on().then(Instant::now), 1)
}

impl Timed {
    /// It is `times` of the work, not one.
    pub(crate) fn times(&mut self, times: usize) {
        self.2 = times as u64;
    }
}

impl Drop for Timed {
    fn drop(&mut self) {
        if let Some(began) = self.1 {
            add_times(self.0, began.elapsed().as_micros() as u64, self.2);
        }
    }
}

/// Whether a frame of `us` is late against the median of those before it.
fn late(us: u32, median: u32) -> bool {
    us > median + median / 2 && us - median >= AT_LEAST_US
}

/// A frame waiting for those after it.
struct Frame {
    /// When it was presented, since the run began.
    at: f64,
    us: u32,
    draws: u64,
    work: [u64; WORKS],
    counts: [u64; WORKS],
    /// With `crate::slowframes`.
    taken: crate::slowframes::Taken,
    /// Its picture (`crate::shown`).
    picture: Option<u64>,
    /// The title's frame number and game clock at its present.
    title: Option<(u32, u32)>,
    /// Its count ([`larp_core::turns::frame`]), and the blocks of the switches that take turns.
    number: u32,
    blocks: [i32; larp_core::turns::MOST],
}

/// The changes from one frame's time to the next's, of a clock beside the present call's.
#[derive(Default)]
struct Even {
    /// The last picture's time, and the time from the one before it with that frame's own.
    last: Option<f64>,
    step: Option<(u32, u32)>,
    /// The changes since the last line, of the present call and of this clock, over the same frames.
    changes: (Vec<u32>, Vec<u32>),
}

impl Even {
    /// The next frame, `call` after the one before by its present, had its picture at `at`: the
    /// time since the picture before. `skipped`: a frame without a picture's time is passed over,
    /// else the count begins anew behind it.
    fn frame(&mut self, call: u32, at: Option<f64>, skipped: bool) -> Option<u32> {
        let Some(at) = at else {
            if !skipped {
                *self = Even { changes: std::mem::take(&mut self.changes), ..Even::default() };
            }
            return None;
        };
        let step = self.last.replace(at).filter(|&last| at >= last).map(|last| (at - last) as u32);
        let now = step.map(|step| (call, step));
        if let (Some(a), Some(b)) = (std::mem::replace(&mut self.step, now), now) {
            self.changes.0.push(a.0.abs_diff(b.0));
            self.changes.1.push(a.1.abs_diff(b.1));
        }
        step
    }

    /// The 95th percentiles in ms (of the call, of this clock) and how many changes, since the last call.
    fn take(&mut self) -> Option<(f64, f64, usize)> {
        let (mut call, mut this) = std::mem::take(&mut self.changes);
        let count = this.len();
        let at = |v: &mut Vec<u32>| {
            v.sort_unstable();
            f64::from(v[((count - 1) as f64 * 0.95).round() as usize]) / 1e3
        };
        (count >= 20).then(|| (at(&mut call), at(&mut this), count))
    }
}

/// What the line says of the evenness: of the card's clock, and of the screen's.
fn even_text(card: Option<(f64, f64, usize)>, screen: Option<(f64, f64, usize)>) -> String {
    let Some((call, done, count)) = card else {
        return "no times of finished pictures (with frame generation see its own line)".to_owned();
    };
    let screen = screen.map_or_else(|| "on the screen not known".to_owned(), |s| format!("on the screen {:.1} ({} changes)", s.1, s.2));
    format!("change from one frame to the next, 95th percentile: present call {call:.1} ms, picture finished on the card {done:.1} ({count} changes), {screen}")
}

/// The median of the times around `frames[at]`, itself left out: up to [`SIDE`] on each side.
fn around(frames: &VecDeque<Frame>, at: usize) -> Option<u32> {
    let mut times: Vec<u32> = (at.saturating_sub(SIDE)..(at + SIDE + 1).min(frames.len())).filter(|&i| i != at).map(|i| frames[i].us).collect();
    let middle = times.len() / 2;
    (!times.is_empty()).then(|| *times.select_nth_unstable(middle).1)
}

/// `crate::slowframes`' line of `frames[at]` among those [`around`] it.
fn slow_line(frames: &VecDeque<Frame>, at: usize) -> String {
    let seen = |f: &'_ Frame| -> (u32, u64) { (f.us, f.draws) };
    let of = |i: usize| {
        let f = &frames[i];
        let (us, draws) = seen(f);
        crate::slowframes::Seen { us, draws, work: &f.work, taken: &f.taken }
    };
    let near: Vec<_> = (at.saturating_sub(SIDE)..(at + SIDE + 1).min(frames.len())).filter(|&i| i != at).map(of).collect();
    crate::slowframes::line(frames[at].at, &of(at), &near, &NAMES)
}

/// The frames of one window of presents, kept by the thread that presents.
pub(crate) struct Frames {
    /// The last frames, oldest first: those judged that a later one is held against ([`SIDE`] at
    /// most), then those not judged yet.
    kept: VecDeque<Frame>,
    judged: usize,
    last: [u64; WORKS],
    last_times: [u64; WORKS],
    drawn: u64,
    /// Since the last line: frames, late ones, the time late ones took past the median, the longest,
    /// and the works' microseconds in the late frames and in the others.
    frames: usize,
    lates: usize,
    over_us: u64,
    longest: u32,
    in_late: [u64; WORKS],
    in_rest: [u64; WORKS],
    began: Instant,
    rows: String,
    file: Option<std::fs::File>,
    /// The switches that take turns.
    turning: usize,
    /// With `crate::slowframes`: its sums at the last frame, and the lines said.
    slow: (crate::slowframes::Last, crate::slowframes::Lines),
    /// The frames' pictures, for the present to note them, and their evenness on the card's clock
    /// and on the screen.
    pub(crate) pictures: crate::shown::Pictures,
    done: Even,
    screen: Even,
}

impl Frames {
    pub(crate) fn new() -> Frames {
        let file = asked().filter(|v| *v != "1").and_then(|path| match std::fs::File::create(path) {
            Ok(file) => Some(file),
            Err(e) => {
                tracing::warn!(path, error = %e, "stutter: the file was not made, only the log's line is written");
                None
            }
        });
        let turning = larp_core::turns::names();
        let mut rows = String::new();
        if file.is_some() {
            rows.push_str("s\tms\tmedian_ms\tlate\tdraws");
            for name in NAMES {
                rows.push_str(&format!("\t{name}_ms\t{name}_n"));
            }
            rows.push_str("\tcard_done_ms\tscreen_ms\ttitle_frame\tgame_ms\tcard_busy_ms");
            turning.iter().for_each(|name| rows.extend(["\t", name]));
            rows.push('\n');
        }
        Frames {
            kept: VecDeque::with_capacity(2 * SIDE + 1),
            judged: 0,
            last: [0; WORKS],
            last_times: [0; WORKS],
            drawn: 0,
            frames: 0,
            lates: 0,
            over_us: 0,
            longest: 0,
            in_late: [0; WORKS],
            in_rest: [0; WORKS],
            began: Instant::now(),
            rows,
            file,
            turning: turning.len(),
            slow: Default::default(),
            pictures: crate::shown::Pictures::new(),
            done: Even::default(),
            screen: Even::default(),
        }
    }

    /// A frame was presented `us` after the one before.
    pub(crate) fn frame(&mut self, us: u32) {
        if !on() {
            return;
        }
        let now: [u64; WORKS] = std::array::from_fn(|i| US[i].load(Relaxed));
        let times: [u64; WORKS] = std::array::from_fn(|i| TIMES[i].load(Relaxed));
        let work: [u64; WORKS] = std::array::from_fn(|i| now[i] - self.last[i]);
        let counts: [u64; WORKS] = std::array::from_fn(|i| times[i] - self.last_times[i]);
        (self.last, self.last_times) = (now, times);
        let drawn = crate::draw::drawn();
        let draws = drawn.saturating_sub(self.drawn);
        self.drawn = drawn;
        let taken = if crate::slowframes::on() { self.slow.0.frame() } else { Default::default() };
        let picture = self.pictures.take();
        let title = title_counters();
        let (number, blocks) = (larp_core::turns::frame(), larp_core::turns::blocks());
        if us >= BREAK_US {
            // What is after a load says nothing of the frames before it.
            self.judge(0);
            if crate::slowframes::on() {
                self.kept.push_back(Frame { at: self.began.elapsed().as_secs_f64(), us, draws, work, counts, taken, picture, title, number, blocks });
                tracing::info!("{} (a stop of 5 s or more, against the frames before it alone)", slow_line(&self.kept, self.kept.len() - 1));
            }
            self.kept.clear();
            self.judged = 0;
            self.done.frame(0, None, false);
            self.screen.frame(0, None, false);
            return;
        }
        let at = self.began.elapsed().as_secs_f64();
        self.kept.push_back(Frame { at, us, draws, work, counts, taken, picture, title, number, blocks });
        if self.slow.1.may(at) && crate::slowframes::on() && us > crate::slowframes::limit_us() {
            crate::slowframes::not_due(at, slow_line(&self.kept, self.kept.len() - 1));
        }
        self.judge(SIDE);
    }

    /// Judges the frames that have `after` or more behind them.
    fn judge(&mut self, after: usize) {
        while self.judged + after < self.kept.len() {
            let median = around(&self.kept, self.judged);
            self.judge_one(self.judged, median);
            self.judged += 1;
            if self.judged > SIDE {
                self.kept.pop_front();
                self.judged -= 1;
            }
            if self.frames >= REPORT_FRAMES && asked().is_some() {
                self.report(median.unwrap_or(0));
            }
        }
    }

    fn judge_one(&mut self, at: usize, median: Option<u32>) {
        let Some(f) = self.kept.get(at) else { return };
        if crate::slowframes::on() && f.us > crate::slowframes::limit_us() {
            let waited = crate::slowframes::due(f.at);
            let (said, left) = self.slow.1.take(f.at);
            if let Some(left) = left {
                tracing::info!("slow frames: {left} more in the minute before, not told one by one");
            }
            if said && waited {
                tracing::info!("{}", slow_line(&self.kept, at));
            }
        }
        let is_late = median.is_some_and(|m| late(f.us, m));
        if let Some(median) = median {
            self.frames += 1;
            self.longest = self.longest.max(f.us);
            let into = if is_late {
                self.lates += 1;
                self.over_us += u64::from(f.us - median);
                &mut self.in_late
            } else {
                &mut self.in_rest
            };
            for (sum, w) in into.iter_mut().zip(f.work) {
                *sum += w;
            }
        }
        let times = f.picture.map(|n| self.pictures.times(n));
        let done = self.done.frame(f.us, times.and_then(|t| t.card), false);
        // (Of two pictures within one refresh only the second is shown.)
        let screen = self.screen.frame(f.us, times.and_then(|t| t.screen), times.is_some());
        if self.file.is_some() {
            use std::fmt::Write as _;
            let ms = |us: u64| us as f64 / 1e3;
            let _ = write!(
                self.rows,
                "{:.3}\t{:.2}\t{:.2}\t{}\t{}",
                f.at,
                ms(f.us.into()),
                ms(median.unwrap_or(0).into()),
                u8::from(is_late),
                f.draws
            );
            for (w, n) in f.work.iter().zip(f.counts) {
                let _ = write!(self.rows, "\t{:.2}\t{n}", ms(*w));
            }
            for us in [done, screen] {
                self.rows.push('\t');
                if let Some(us) = us {
                    let _ = write!(self.rows, "{:.2}", ms(us.into()));
                }
            }
            let _ = match f.title {
                Some((frame, clock)) => write!(self.rows, "\t{frame}\t{clock}"),
                None => write!(self.rows, "\t\t"),
            };
            self.rows.push('\t');
            if let Some(ms) = crate::cardzones::busy_ms(f.number) {
                let _ = write!(self.rows, "{ms:.3}");
            }
            for block in &f.blocks[..self.turning] {
                let _ = write!(self.rows, "\t{block}");
            }
            self.rows.push('\n');
            // The run's end drops nothing: what is not written by then is lost.
            if self.rows.len() >= 16 << 10 {
                self.flush();
            }
        }
    }

    fn report(&mut self, median: u32) {
        let rest = (self.frames - self.lates).max(1) as f64;
        let lates = self.lates.max(1) as f64;
        let mut works: Vec<(f64, String)> = (0..WORKS)
            .map(|i| {
                let (a, b) = (self.in_late[i] as f64 / 1e3 / lates, self.in_rest[i] as f64 / 1e3 / rest);
                (a - b, format!("{} {a:.1} against {b:.1}", NAMES[i]))
            })
            .collect();
        works.sort_by(|x, y| y.0.total_cmp(&x.0));
        let works: Vec<String> = works.into_iter().map(|w| w.1).collect();
        let even = even_text(self.done.take(), self.screen.take());
        tracing::info!(
            "stutter: {} of {} frames late (over 1.5 times the median of the {SIDE} on each side, {:.1} ms now, and by 8 ms or more), {:.1} ms past \
             it each, longest {:.1} ms; {even}; ms a late frame against the others: {}",
            self.lates,
            self.frames,
            f64::from(median) / 1e3,
            self.over_us as f64 / 1e3 / lates,
            f64::from(self.longest) / 1e3,
            works.join(", ")
        );
        (self.frames, self.lates, self.over_us, self.longest) = (0, 0, 0, 0);
        (self.in_late, self.in_rest) = ([0; WORKS], [0; WORKS]);
        self.flush();
    }

    fn flush(&mut self) {
        if let Some(file) = &mut self.file {
            let _ = file.write_all(self.rows.as_bytes());
        }
        self.rows.clear();
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        self.judge(0);
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_late_against_its_neighbours_only() {
        assert!(!late(50_000, 50_000), "a slow scene is no stutter");
        assert!(!late(20_000, 14_000), "under one and a half times");
        assert!(!late(12_000, 6_000), "twice the median, but by 6 ms");
        assert!(late(52_000, 34_000));
        assert!(late(17_000, 8_000));
    }

    #[test]
    fn both_clocks_changes_are_of_the_same_frames() {
        let mut e = Even::default();
        // The call comes 4 ms early and late in turns, the pictures every 25 ms.
        let mut at = 1e9;
        for k in 0..100u32 {
            at += 25_000.0;
            let step = e.frame(if k % 2 == 0 { 29_000 } else { 21_000 }, Some(at), false);
            assert_eq!(step, (k > 0).then_some(25_000));
        }
        assert_eq!(e.take(), Some((8.0, 0.0, 98)));
        assert_eq!(e.take(), None, "taken once");
        // A frame without a time: neither the step to it nor over it counts.
        for k in 0..60 {
            at += if k == 30 { 90_000.0 } else { 25_000.0 };
            e.frame(25_000, (k != 30).then_some(at), false);
        }
        assert_eq!(e.take(), Some((0.0, 0.0, 60 - 3)));
        // A picture never shown lies between two that were: the time over it is the screen's.
        let mut e = Even::default();
        assert_eq!(e.frame(16_000, Some(1_000.0), true), None);
        assert_eq!(e.frame(16_000, None, true), None);
        assert_eq!(e.frame(16_000, Some(34_000.0), true), Some(33_000));
    }

    #[test]
    fn the_line_says_what_is_not_known() {
        assert!(even_text(None, None).contains("frame generation"));
        let text = even_text(Some((4.0, 1.25, 598)), None);
        assert!(text.contains("present call 4.0 ms") && text.contains("card 1.2 (598") && text.contains("not known"), "{text}");
        assert!(even_text(Some((4.0, 1.0, 598)), Some((4.0, 16.7, 500))).ends_with("on the screen 16.7 (500 changes)"));
    }

    fn frames(times: impl IntoIterator<Item = u32>) -> VecDeque<Frame> {
        times.into_iter().map(|us| Frame { at: 0.0, us, draws: 0, work: [0; WORKS], counts: [0; WORKS], taken: Default::default(), picture: None, title: None, number: 0, blocks: Default::default() }).collect()
    }

    fn lates(kept: &VecDeque<Frame>) -> Vec<usize> {
        (0..kept.len()).filter(|&i| around(kept, i).is_some_and(|m| late(kept[i].us, m))).collect()
    }

    /// From a loading screen to play, and over a cut to a heavier scene: no frame is late for the
    /// scene it is in.
    #[test]
    fn a_heavier_scene_is_not_late_and_a_hitch_in_it_is() {
        let scenes = |hitch: Option<usize>| {
            let mut all: Vec<u32> = [16_700; 200].into_iter().chain([42_000; 200]).chain([58_000; 60]).collect();
            if let Some(at) = hitch {
                all[at] += 40_000;
            }
            frames(all)
        };
        assert_eq!(lates(&scenes(None)), Vec::<usize>::new());
        assert_eq!(lates(&scenes(Some(205))), vec![205], "soon after the load");
        assert_eq!(lates(&scenes(Some(330))), vec![330]);
        assert_eq!(lates(&frames([42_000])), Vec::<usize>::new(), "nothing to hold it against");
    }

    #[test]
    fn a_row_ends_with_the_titles_counters_or_nothing() {
        let path = std::env::temp_dir().join(format!("larp-stutter-{}.tsv", std::process::id()));
        let mut f = Frames::new();
        f.turning = 2;
        f.file = std::fs::File::create(&path).ok();
        f.rows.clear();
        f.kept = frames([30_000; 2]);
        f.kept[0].title = Some((4_000_000_000, 1234));
        f.kept[0].blocks[..2].copy_from_slice(&[7, -12]);
        f.judge(0);
        let rows: Vec<Vec<&str>> = f.rows.lines().map(|l| l.split('\t').collect()).collect();
        // s, ms, median_ms, late, draws; two a work; the card's and the screen's times; the title's two;
        // the card's part; two switches' turns.
        assert!(rows.len() == 2 && rows.iter().all(|r| r.len() == 5 + 2 * WORKS + 2 + 2 + 1 + 2), "{rows:?}");
        assert_eq!(rows[0][rows[0].len() - 5..], ["4000000000", "1234", "", "7", "-12"]);
        assert_eq!(rows[1][rows[1].len() - 5..], ["", "", "", "0", "0"]);
        drop(f);
        let _ = std::fs::remove_file(path);
    }

    /// Every frame is judged once, in order, [`SIDE`] frames later; the last ones at the end.
    #[test]
    fn frames_are_judged_once_each_as_those_after_them_come() {
        let mut f = Frames::new();
        for n in 1..=100usize {
            f.kept.push_back(Frame { at: 0.0, us: if n == 50 { 90_000 } else { 30_000 }, draws: 0, work: [1; WORKS], counts: [0; WORKS], taken: Default::default(), picture: None, title: None, number: 0, blocks: Default::default() });
            f.judge(SIDE);
            assert_eq!(f.frames, n.saturating_sub(SIDE));
            assert!(f.kept.len() <= 2 * SIDE + 1);
        }
        assert_eq!((f.lates, f.in_late[0], f.over_us), (1, 1, 60_000));
        f.judge(0);
        assert_eq!((f.frames, f.lates, f.in_rest[0]), (100, 1, 99));
    }
}

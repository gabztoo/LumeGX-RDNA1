//! The game's ticks begin as late as the card allows ("Shorter input delay" in the `F10` menu, off by default).
//!
//! Where the card bounds the frames, the title's threads work ahead of it: a finished frame stands in line until the card
//! comes to it, and the mouse and the keys in it grow old there. A cap a little under what the PC can do ends that
//! ([`crate::frame::real`]), but what it can do is another thing in every street. So this one has no number of its own. It
//! looks at each frame:
//!
//! - how long its first work lay on the card's queue before the card came to it ([`sent`]);
//! - how long its present was held for the title's cap ([`slept`]);
//! - how long the card had nothing to do ([`idle`]).
//!
//! The first two are time the frame could have begun later by; the third says one began too late. The next ticks then
//! begin at the pace the card itself keeps, moved by half of what is left over a reserve ([`Hold`]), before the
//! title reads its input. Where the processor bounds the frames the card stands idle, and nothing is held.
//!
//! [`Hold`] is pure: no clock is read and nothing sleeps in it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

/// Asked for (`late_start` in the settings).
static ASKED: AtomicBool = AtomicBool::new(false);
static HOLD: Mutex<Option<Hold>> = Mutex::new(None);
/// Of the frame the submit thread is in, microseconds: how long its present was held, and how long the card stood idle.
static SLEPT: AtomicU64 = AtomicU64::new(0);
static IDLE: AtomicU64 = AtomicU64::new(0);
/// How long the card took to come to the last frame's first work.
static LINE: AtomicU64 = AtomicU64::new(0);
/// The next list sent is a frame's first.
static FIRST: AtomicBool = AtomicBool::new(false);
/// The mean of what the ticks are held by, microseconds, for the panel.
static HELD: AtomicU32 = AtomicU32::new(0);

/// Turns it on or off, also while the title runs.
pub fn ask(on: bool) {
    if ASKED.swap(on, Relaxed) != on {
        *hold() = None;
        HELD.store(0, Relaxed);
        tracing::info!("the game's ticks begin as late as the card allows: {}", if on { "on" } else { "off" });
    }
}

pub(crate) fn wanted() -> bool {
    ASKED.load(Relaxed)
}

/// What the ticks are held by now, in the mean.
pub(crate) fn held() -> Option<Duration> {
    wanted().then(|| Duration::from_micros(u64::from(HELD.load(Relaxed))))
}

/// Under the option in the menu: why it does nothing, or by how much the frames begin later now.
pub fn status() -> String {
    use larp_core::i18n;
    if !wanted() {
        String::new()
    } else if crate::frame::real::set_to() != 0 {
        i18n::text("status.late_start_cap").to_owned()
    } else {
        i18n::format("status.late_start", &[&((HELD.load(Relaxed) + 500) / 1000)])
    }
}

fn hold() -> MutexGuard<'static, Option<Hold>> {
    HOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The update thread is about to run a game tick: holds it until its time.
pub fn tick_begins() {
    // (A cap of the player's own holds the ticks itself.)
    if !wanted() || crate::frame::real::set_to() != 0 {
        return;
    }
    let now = crate::inputage::now() as f64;
    let by = hold().get_or_insert_default().tick(now);
    if by >= 500.0 {
        std::thread::sleep(Duration::from_micros(by as u64));
    }
    let mean = f64::from(HELD.load(Relaxed));
    HELD.store((mean + (by - mean) / 16.0).round() as u32, Relaxed);
}

/// The submit thread begins a frame: the one before is done with.
pub(crate) fn submit_begins() {
    if !wanted() {
        return;
    }
    let (slept, idle) = (SLEPT.swap(0, Relaxed), IDLE.swap(0, Relaxed));
    let now = crate::inputage::now() as f64;
    let mut hold = hold();
    let hold = hold.get_or_insert_default();
    hold.frame(now, LINE.load(Relaxed) as f64, slept as f64, idle as f64);
    if let Some((held, line, idle, long)) = hold.said(now) {
        tracing::info!(
            "late ticks: held by {held:.1} ms in the mean; a frame's first work then lay {line:.1} ms before the card came to it, \
             the card idle {idle:.1} ms a frame, of {long:.1} ms"
        );
    }
    FIRST.store(true, Relaxed);
}

/// The submit thread held a present for `us`.
pub(crate) fn slept(us: u64) {
    SLEPT.fetch_add(us, Relaxed);
}

/// The card had nothing to do for `us`.
pub(crate) fn idle(us: u64) {
    IDLE.fetch_add(us, Relaxed);
}

/// Lists are about to go to the card's graphics queue, behind the signal `before` of `fence`: the first of a frame is waited
/// for, on a thread of its own.
#[cfg(windows)]
pub(crate) fn sent(fence: &windows::Win32::Graphics::Direct3D12::ID3D12Fence, before: u64) {
    if !FIRST.swap(false, Relaxed) || !wanted() {
        return;
    }
    let looked = crate::inputage::looked();
    // SAFETY: a plain query.
    if unsafe { fence.GetCompletedValue() } >= before {
        crate::inputage::began(looked, crate::inputage::now());
        LINE.store(0, Relaxed);
        return;
    }
    type Item = (windows::Win32::Graphics::Direct3D12::ID3D12Fence, u64, u64, u64);
    static TO: OnceLock<Option<Mutex<Sender<Item>>>> = OnceLock::new();
    let to = TO.get_or_init(|| {
        let (to, from) = channel::<Item>();
        let watch = move || {
            for (fence, before, at, looked) in from {
                // SAFETY: the clock's fence, which lives as long as the host; no event: the call returns when it is reached.
                if unsafe { fence.SetEventOnCompletion(before, windows::Win32::Foundation::HANDLE::default()) }.is_ok() {
                    let now = crate::inputage::now();
                    LINE.store(now.saturating_sub(at), Relaxed);
                    crate::inputage::began(looked, now);
                }
            }
        };
        match std::thread::Builder::new().name("larp-late-ticks".to_owned()).spawn(watch) {
            Ok(_) => Some(Mutex::new(to)),
            Err(e) => {
                tracing::warn!(error = %e, "late ticks: no thread; the ticks are not held");
                None
            }
        }
    });
    if let Some(to) = to {
        let _ = to.lock().unwrap_or_else(PoisonError::into_inner).send((fence.clone(), before, crate::inputage::now(), looked));
    }
}

/// A gap this long is a load or a pause.
const GONE: f64 = 250_000.0;
/// Frames looked at before the first hold.
const LEARN: u32 = 12;
/// The reserve goes by so many frames, the last ones.
const LAST: usize = 24;

/// So many ticks have begun by the time the submit thread is done with a frame: what they were moved by is still to show.
const ON_THE_WAY: usize = 3;

/// When the game's ticks begin. All in microseconds.
#[derive(Default)]
struct Hold {
    /// When the last tick began, as meant, and the last frame's submission; 0: none yet.
    tick: f64,
    frame: f64,
    /// How long the card takes for a frame.
    each: f64,
    /// What a frame could have begun later by (less than nothing: it began too late), in the mean, and how far off it the last
    /// ones lay.
    spare: f64,
    off: VecDeque<f64>,
    seen: u32,
    /// The next tick's step goes on by this much more, and by how much the last ones' did: of those [`ON_THE_WAY`] no frame has
    /// told yet.
    by: f64,
    did: VecDeque<f64>,
    /// For the log: since when, frames, and what they summed to.
    since: f64,
    sums: [f64; 5],
}

impl Hold {
    /// A frame's submission began `now`; of the one before: how long it lay before the card came to it, how long its present
    /// was held, and how long the card was idle.
    fn frame(&mut self, now: f64, line: f64, slept: f64, idle: f64) {
        let long = now - std::mem::replace(&mut self.frame, now);
        if long > GONE {
            *self = Hold { frame: now, since: self.since, sums: self.sums, ..Hold::default() };
            return;
        }
        // (Held for the title's cap, the card may well stand: then what was slept says it.)
        let idle = if slept > 500.0 { 0.0 } else { idle.min(long) };
        let spare = (line.min(2.0 * long) + slept.min(long)) - idle;
        let own = long - idle;
        if self.seen == 0 {
            (self.each, self.spare) = (own, spare);
        }
        self.seen = self.seen.saturating_add(1);
        // (A lone frame that took twice as long says little of the next.)
        let (own, share) = if self.seen > 4 { (own.clamp(0.6 * self.each, 1.5 * self.each), 0.2) } else { (own, 0.3) };
        self.each += (own - self.each) * share;
        self.spare += (spare - self.spare) * 0.5;
        if self.off.len() == LAST {
            self.off.pop_front();
        }
        self.off.push_back(spare - self.spare);
        // What stays in line evens out frames that take longer than others: as much as the last ones needed, but for the one that
        // needed most. (By how far they lay off in the mean a frame that was quicker counted as much as one that was slower.)
        let mut off: Vec<f64> = self.off.iter().copied().collect();
        off.sort_by(f64::total_cmp);
        let low = -off[(off.len() - 1) / 20];
        let reserve = (0.06 * self.each + low).max(4_000.0).min(0.4 * self.each.max(7_500.0));
        // (Less what the ticks since were moved by. Without that a step had to be a small one, or the same time was taken off again
        // and again until the card stood; and where the scene goes on changing, small steps never got there.)
        let over = self.spare - self.did.iter().sum::<f64>() - reserve;
        self.by = if over > 0.0 { (0.5 * over).min(0.09 * self.each) } else { (0.3 * over).max(-0.35 * self.each) };
        for (sum, of) in self.sums.iter_mut().zip([1.0, 0.0, line, idle, long]) {
            *sum += of;
        }
    }

    /// How long the tick that could begin `now` is held.
    fn tick(&mut self, now: f64) -> f64 {
        let due = self.tick + self.each + self.by;
        let known = self.seen >= LEARN && now - self.tick < GONE;
        let held = if known { (due - now).clamp(0.0, 1.3 * self.each) } else { 0.0 };
        self.tick = now + held;
        if self.did.len() == ON_THE_WAY {
            self.did.pop_front();
        }
        self.did.push_back(if held > 0.0 { self.by } else { 0.0 });
        self.sums[1] += held;
        held
    }

    /// Every half minute: held by, in line, idle and a frame's time, in the mean; milliseconds.
    fn said(&mut self, now: f64) -> Option<(f64, f64, f64, f64)> {
        if self.since == 0.0 {
            self.since = now;
        }
        if now - self.since < 30e6 || self.sums[0] < 30.0 {
            return None;
        }
        self.since = now;
        let [n, held, line, idle, long] = std::mem::take(&mut self.sums);
        let mean = |v: f64| v / n / 1e3;
        Some((mean(held), mean(line), mean(idle), mean(long)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame's work, ms: on the update, the render and the submit thread, and on the card.
    type Work = [f64; 4];

    /// Frames of the title's three threads and the card. A thread takes a frame when the next one has begun the one before;
    /// the render thread is done with a frame when the card is with the one before. Gives, per frame, its age at the card's
    /// end and when that was, in ms.
    fn played(work: &[Work], cap: f64, on: bool) -> Vec<(f64, f64)> {
        let mut hold = Hold::default();
        let (mut free, mut began) = ([1.0f64; 3], [0.0f64; 3]);
        let (mut card, mut before, mut flip) = (0.0f64, 0.0f64, 0.0f64);
        // What the submit thread knows of the frames, by when it is known.
        let mut told: std::collections::VecDeque<[f64; 4]> = Default::default();
        let mut out = Vec::new();
        for w in work {
            let mut tick = free[0];
            while told.front().is_some_and(|t| t[0] <= tick) {
                let [at, line, slept, idle] = told.pop_front().unwrap();
                hold.frame(at * 1e3, line * 1e3, slept * 1e3, idle * 1e3);
            }
            if on {
                tick += hold.tick(tick * 1e3) / 1e3;
            }
            let built = tick + w[0];
            let render = built.max(free[1]);
            free[0] = built.max(began[1]).max(render);
            began[1] = render;
            let posted = (render + w[1]).max(before);
            let submit = posted.max(free[2]);
            free[1] = posted.max(began[2]);
            began[2] = submit;
            // The first list goes 2 ms in, the last with the present.
            let first = submit + 2.0;
            let (line, idle) = ((card - first).max(0.0), (first - card).max(0.0));
            let ready = submit + w[2];
            let present = ready.max(flip + cap);
            flip = present;
            free[2] = present;
            before = card;
            card = (card.max(first) + w[3]).max(ready);
            told.push_back([present, line, present - ready, idle]);
            out.push((card - tick, card));
        }
        out
    }

    fn noise(n: usize, k: f64) -> f64 {
        let v = ((n as f64 * 12.9898 + k * 78.233).sin() * 43758.5453).fract().abs();
        2.0 * v - 1.0
    }

    /// Mean age and frame time over a part of the frames.
    fn of(out: &[(f64, f64)], from: usize, to: usize) -> (f64, f64) {
        let n = (to - from) as f64;
        (out[from..to].iter().map(|o| o.0).sum::<f64>() / n, (out[to - 1].1 - out[from].1) / (n - 1.0))
    }

    fn frames(n: usize, base: impl Fn(usize) -> Work, rough: f64) -> Vec<Work> {
        (0..n).map(|i| {
            let w = base(i);
            [0, 1, 2, 3].map(|k| w[k] * (1.0 + rough * noise(i, k as f64)))
        }).collect()
    }

    #[test]
    fn where_the_card_bounds_the_frames_they_are_newer_and_no_fewer() {
        for (card, rough) in [(33.0, 0.05), (45.0, 0.1), (52.0, 0.12), (65.0, 0.15), (52.0, 0.25)] {
            let work = frames(3000, |_| [18.0, 16.0, 14.0, card], rough);
            let (off, on) = (of(&played(&work, 16.7, false), 500, 3000), of(&played(&work, 16.7, true), 500, 3000));
            println!("card {card} ms, rough {rough}: age {:.0} -> {:.0} ms, a frame {:.2} -> {:.2} ms", off.0, on.0, off.1, on.1);
            assert!(on.0 < off.0 - 0.3 * card, "{card}: {off:?} {on:?}");
            assert!(on.1 < off.1 * 1.03, "{card}: {off:?} {on:?}");
        }
    }

    /// From a light street into a heavy one and back, again and again.
    #[test]
    fn it_goes_with_the_frame_rate() {
        for (each, rough) in [(200, 0.1), (60, 0.1), (20, 0.15)] {
            let work = frames(3000, |i| [18.0, 16.0, 14.0, if (i / each) % 2 == 0 { 38.0 } else { 66.0 }], rough);
            let (off, on) = (of(&played(&work, 16.7, false), 500, 3000), of(&played(&work, 16.7, true), 500, 3000));
            println!("another street every {each} frames: age {:.0} -> {:.0} ms, a frame {:.2} -> {:.2} ms", off.0, on.0, off.1, on.1);
            assert!(on.0 < off.0 - 8.0, "{each}: {off:?} {on:?}");
            assert!(on.1 < off.1 * 1.04, "{each}: {off:?} {on:?}");
        }
    }

    #[test]
    fn at_the_titles_cap_what_waits_for_the_present_goes() {
        let work = frames(3000, |_| [10.0, 9.0, 8.0, 20.0], 0.1);
        let (off, on) = (of(&played(&work, 33.3, false), 500, 3000), of(&played(&work, 33.3, true), 500, 3000));
        println!("at the cap: age {:.0} -> {:.0} ms, a frame {:.2} -> {:.2} ms", off.0, on.0, off.1, on.1);
        assert!(on.0 < off.0 - 15.0 && on.1 < off.1 * 1.02);
    }

    #[test]
    fn where_the_processor_bounds_them_nothing_is_held() {
        for slow in 0..3 {
            let work = frames(3000, |_| { let mut w = [15.0, 15.0, 15.0, 20.0]; w[slow] = 45.0; w }, 0.1);
            let (off, on) = (of(&played(&work, 16.7, false), 500, 3000), of(&played(&work, 16.7, true), 500, 3000));
            println!("thread {slow} slow: age {:.0} -> {:.0} ms, a frame {:.2} -> {:.2} ms", off.0, on.0, off.1, on.1);
            assert!(on.1 < off.1 * 1.02 && on.0 < off.0 + 2.0, "{slow}: {off:?} {on:?}");
        }
    }

    #[test]
    fn after_a_load_it_learns_anew() {
        let mut hold = Hold::default();
        for n in 1..40 {
            hold.frame(n as f64 * 50e3, 30e3, 0.0, 0.0);
            hold.tick(n as f64 * 50e3 - 10e3);
        }
        assert!(hold.tick(40.0 * 50e3 - 30e3) > 5e3);
        hold.frame(9e6, 30e3, 0.0, 0.0);
        assert_eq!(hold.tick(9.01e6), 0.0);
    }
}

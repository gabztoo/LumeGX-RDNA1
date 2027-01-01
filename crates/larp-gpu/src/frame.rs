//! Frame pacing: the title sets a frame interval and waits for each frame
//! to begin. Ours is a clock started by the first interval set, ticking
//! once per interval; the token is the frame number. Each event kind
//! (origin, vblank, flip) happens once per tick, so two waits for the same
//! kind never end on the same tick: the title polls the origin
//! with "token on time-out" (starting its next frame at once) and is paced
//! by a blocking wait for the flip before each present.
//!
//! shortcut: event offsets are ignored (every event is at the tick); tie
//! the clock to presentation if a title paces by them.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Dxgi::{DXGI_FRAME_STATISTICS, IDXGISwapChain3};

use crate::object::{HRESULT, S_FALSE, S_OK, This};

mod pace;
use pace::{Pace, Said, Screen};
pub mod real;

/// What a wait returns when its time is up first.
const TIMEOUT: HRESULT = S_FALSE;
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out (the title starts the
/// frame early).
const TOKEN_ON_TIMEOUT: u32 = 2;
const SIXTIETH: Duration = Duration::from_micros(16_667);

struct Clock {
    start: Instant,
    interval: Duration,
    /// The interval the title asked for, before its frame-rate cap ([`paced`]).
    asked: Duration,
    /// The tick number at `start` (ticks go on across interval changes).
    first: u64,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
/// The title's frame-rate cap (its settings' `video.frameRateLimit`), 0 while not known or none.
static RATE: AtomicU32 = AtomicU32::new(0);
static FRAME: AtomicU64 = AtomicU64::new(0);
/// The title's blocking waits by kind of event, for even pacing ([`even_pacing`]).
static PACER: Mutex<Option<Pacer>> = Mutex::new(None);
/// The flip event's kind: the title waits for it before each present.
const FLIP: u32 = 2;

/// The title's blocking waits end at least one interval apart, never sooner to catch up
/// (see [`wait`]). `LARP_EVEN_PACING=0` turns it off. (After Zelbrad/VIda-LARP 6426a77.)
fn even_pacing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_EVEN_PACING").map_or(true, |v| v.trim() != "0");
        if !on {
            tracing::info!("frame pacing: by the clock's ticks (a frame after a late one comes sooner than the cap, to catch up)");
        }
        on
    })
}

struct Pacer {
    waits: [Pace; 3],
    screen: Screen,
    /// When the last blocking flip wait began, and how long after such a one the card was done
    /// with the picture (`None`: not known).
    began: Option<Instant>,
    lag: Option<Duration>,
    /// Asked of the swap chain until it proves slow.
    asks: crate::shown::Asks,
    /// Since the last line: when that was, frames, those held over the cap, and for how long.
    line: Option<Instant>,
    frames: u32,
    held: (u32, Duration),
}

/// `LARP_FRAME_PACER=1`: the two rules of [`pace`] beside the cap. Off by default.
fn pacer_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = crate::fgcar::opt_in("LARP_FRAME_PACER", std::env::var_os("LARP_FRAME_PACER").as_deref()) && even_pacing();
        if on {
            tracing::info!("frame pacer: on (LARP_FRAME_PACER)");
        }
        on
    })
}

/// Generated pictures are spaced by who makes them: the pacer stands aside.
fn generating() -> bool {
    crate::dlssfg::running().is_some() || crate::xefg::presents() || crate::fsrfg::proxy() || crate::optiscaler::holds()
}

fn pacer<T>(ask: impl FnOnce(&mut Pacer) -> T) -> T {
    let mut pacer = PACER.lock().unwrap_or_else(|e| e.into_inner());
    ask(pacer.get_or_insert_with(|| Pacer {
        waits: Default::default(),
        screen: Screen::new(),
        began: None,
        lag: None,
        asks: Default::default(),
        line: None,
        frames: 0,
        held: (0, Duration::ZERO),
    }))
}

impl Pacer {
    /// When the blocking wait for `kind` that begins `now` may end, by the cap's `interval`.
    fn due(&mut self, kind: u32, now: Instant, interval: Duration, paced: bool) -> Instant {
        let wait = &mut self.waits[slot(kind)];
        if !paced {
            if kind == FLIP {
                (self.began, self.lag) = (None, None);
            }
            return wait.due(now, interval, None);
        }
        self.began = Some(now);
        let tied = self.screen.whole(interval).map_or(interval, |(_, whole)| whole);
        let end = wait.due(now, tied, Some(self.lag.unwrap_or(Duration::MAX)));
        self.frames += 1;
        if wait.held() {
            self.held = (self.held.0 + 1, self.held.1 + (end - now));
        }
        end
    }

    /// Every half minute what it did.
    fn line(&mut self, now: Instant, interval: Duration) {
        if now.saturating_duration_since(*self.line.get_or_insert(now)) < Duration::from_secs(30) {
            return;
        }
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        tracing::info!(
            "frame pacer: {} frames, {} held {:.1} ms on average; the card done {:.1} ms after a frame's wait began; {}; \
             {} pictures stood too long or too short, the phase moved {} times",
            self.frames,
            self.held.0,
            ms(self.held.1) / f64::from(self.held.0.max(1)),
            self.lag.map_or(0.0, ms),
            self.screen.whole(interval).map_or("not tied to the screen".to_owned(), |(n, whole)| format!(
                "tied to the screen, {n} refreshes a frame, {:.3} ms",
                ms(whole)
            )),
            self.screen.uneven,
            self.screen.moves,
        );
        (self.line, self.frames, self.held) = (Some(now), 0, (0, Duration::ZERO));
        (self.screen.uneven, self.screen.moves) = (0, 0);
    }
}

/// When the wait before the present being made began, for [`card_done`]; `None` without the pacer.
pub(crate) fn wait_began() -> Option<Instant> {
    if pacer_on() { pacer(|p| p.began) } else { None }
}

/// The card is done with the picture whose wait began at `began`.
pub(crate) fn card_done(began: Instant) {
    let lag = began.elapsed();
    pacer(|p| p.lag = Some(lag));
}

/// A picture of the title's own was presented by `chain`: what that says of the screen.
pub(crate) fn presented(chain: &IDXGISwapChain3) {
    crate::smallcasters::each_frame();
    if !pacer_on() {
        return;
    }
    // (By what the wait before it went by: the title's clock alone where the real frame cap does not hold.)
    let interval = if real::holds() { flip_interval() } else { clock_interval() };
    let now = Instant::now();
    pacer(|p| {
        p.line(now, interval);
        if p.asks.over || crate::tearing::presents() || generating() {
            p.screen.forget();
            return;
        }
        let mut said = DXGI_FRAME_STATISTICS::default();
        // (The call alone: not the lock, nor the line above.)
        let asked = Instant::now();
        // SAFETY: our swap chain and a local to write; the call waits for nothing.
        let told = unsafe { chain.GetFrameStatistics(&mut said) }.is_ok() && said.SyncQPCTime != 0;
        let took = asked.elapsed();
        if p.asks.asked(took, true).is_some() {
            tracing::info!("frame pacer: the swap chain is slow to say what is on the screen, so it is not asked again");
        }
        if !told {
            return;
        }
        let said = Said {
            picture: said.PresentCount,
            shown: said.PresentRefreshCount,
            refresh: said.SyncRefreshCount,
            at_us: said.SyncQPCTime as f64 / crate::shown::counter_ticks_a_us(),
        };
        let wait = &mut p.waits[slot(FLIP)];
        let each = p.screen.whole(interval).filter(|_| wait.steady()).map(|(each, _)| each);
        let later = p.screen.said(said, each);
        wait.later(later);
    });
}

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The interval for one the title asked for under a cap of `rate` frames a second: up to 60 the
/// cap's own frame, whatever was asked. The title asks wrongly in two cases. It counts in whole
/// refreshes of the display, so on the 60 Hz one it is given a cap of 40 comes out as one refresh,
/// 16.7 ms, while the least step of its game clock is 1/40 s. And after a change of the cap it asks
/// for the interval of the cap before, and stays there: each present carries the rate its frame
/// began with and the refreshes a frame as they are now (255: to be worked out), so the first one
/// after the change works them out from the old rate and keeps them (0x140cd746f, 0x14247ab10).
/// From 30 to 60 it stayed at 33.3 ms until another cap was picked.
fn paced(asked: Duration, rate: u32) -> Duration {
    match rate {
        0 | 1000.. => asked,
        1..=60 => Duration::from_micros(u64::from((1_000_000 + rate / 2) / rate)),
        r => asked.max(Duration::from_micros(1_000_000 / u64::from(r))),
    }
}

/// The same title setting and optional gameplay cap for the Vulkan presenter.
pub fn vulkan_interval(asked_ns: u64, present: bool) -> u64 {
    let title = paced(Duration::from_nanos(asked_ns), RATE.load(Ordering::Relaxed));
    let interval = if present && real::holds() { real::over(title) } else { title };
    interval.as_nanos() as u64
}

/// The title's frame-rate cap, as its settings are applied; a clock that runs takes it at once.
pub fn set_rate(rate: u32) {
    if RATE.swap(rate, Ordering::Relaxed) == rate {
        return;
    }
    let asked = clock().as_ref().map(|c| c.asked);
    if let Some(asked) = asked {
        restart(asked);
    }
}

/// The cap in frames a second, for the log (0: not told yet): the lower of the title's and [`real`]'s.
pub(crate) fn cap() -> u32 {
    real::lower(RATE.load(Ordering::Relaxed))
}

/// Starts the clock anew at the interval for `asked`, after the last tick handed out.
fn restart(asked: Duration) {
    let rate = RATE.load(Ordering::Relaxed);
    let interval = paced(asked, rate);
    tracing::info!(?interval, ?asked, cap = rate, "frame interval: asked by the title");
    let first = LAST.iter().map(|t| t.load(Ordering::Relaxed)).max().unwrap_or(0);
    *clock() = Some(Clock { start: Instant::now(), interval, asked, first });
}

/// Device method: a frame every `length` microseconds. The period is how
/// many intervals a frame may take to reach the display (pipeline depth),
/// not part of the rate.
pub(crate) extern "system" fn set_interval(
    _: This,
    _output: This,
    length: u32,
    _period: u32,
    _flags: u32,
) -> HRESULT {
    restart(match length {
        0 => SIXTIETH,
        us => Duration::from_micros(u64::from(us)),
    });
    S_OK
}

/// The clock's interval now (a sixtieth before the title set one).
fn clock_interval() -> Duration {
    clock().as_ref().map_or(SIXTIETH, |c| c.interval)
}

/// The interval between two presents: the clock's, or that of the real frame cap ([`real`]) where it is longer.
pub(crate) fn flip_interval() -> Duration {
    real::over(clock_interval())
}

/// Device method: events are scheduled at every tick.
pub(crate) extern "system" fn schedule(
    _: This,
    _kind: u32,
    _offset: u32,
    _list: *const u8,
    _flags: u32,
) -> HRESULT {
    S_OK
}

/// A frame begins in a test, which waits for none.
#[cfg(test)]
pub(crate) fn pass_for_test() {
    FRAME.fetch_add(1, Ordering::Relaxed);
}

/// Frames begun so far (frame waits that ended).
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Per event kind (origin, vblank, flip and later kinds): the last tick a
/// wait for it ended on.
static LAST: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn slot(kind: u32) -> usize {
    (kind as usize).min(LAST.len() - 1)
}

fn last(kind: u32) -> &'static AtomicU64 {
    &LAST[slot(kind)]
}

/// The next tick after now and after the last one a wait for `kind` ended
/// on (an event happens once per tick: a wait woken a little early must not
/// let the next one end on the same tick), and how long until it.
fn next_tick(kind: u32) -> (u64, Duration) {
    let mut clock = clock();
    let c = clock.get_or_insert_with(|| Clock {
        start: Instant::now(),
        interval: paced(SIXTIETH, RATE.load(Ordering::Relaxed)),
        asked: SIXTIETH,
        first: 0,
    });
    let elapsed = c.start.elapsed().as_nanos();
    let interval = c.interval.as_nanos().max(1);
    let tick =
        (c.first + (elapsed / interval + 1) as u64).max(last(kind).load(Ordering::Relaxed) + 1);
    let at = u128::from(tick - c.first) * interval;
    (
        tick,
        Duration::from_nanos(at.saturating_sub(elapsed) as u64),
    )
}

/// Device method: blocks until the next tick (or the time-out); an origin
/// wait then hands out the new frame's token. Other events keep the token
/// the title passes. Ticks are absolute (start plus whole intervals), so
/// lateness never accumulates.
pub(crate) extern "system" fn wait(
    _: This,
    kind: u32,
    timeout_ms: u32,
    _list: *const u8,
    flags: u32,
    token: *mut u64,
) -> HRESULT {
    larp_tracy::title_thread_name("title: waits for frame events");
    crate::threadpol::tag(crate::threadpol::Role::Submit);
    let _zones = crate::submitzones::enter(crate::submitzones::Place::FrameWait);
    let origin = kind == ORIGIN;
    let (mut tick, mut wait) = next_tick(kind);
    let mut limit = Duration::from_millis(u64::from(timeout_ms));
    // (Looked at once: a change of the cap meanwhile counts from the next wait.)
    let each = clock_interval();
    // A poll: its time is up before the clock's next tick can come.
    let _timed = crate::framewaits::call(if limit < each {
        crate::framewaits::Call::EventPoll
    } else {
        crate::framewaits::Call::EventWait
    });
    // A blocking wait for an event that has happened since the last wait
    // for it ended (a frame took longer than a tick) ends at once, on the
    // tick that passed: sleeping on to the next one cost 17 ms of every
    // 730 ms frame (one run: "2.0 frame waits sleeping 16.8 ms"). Polls (a
    // time-out shorter than a tick) answer as before.
    // (The title polls the origin and blocks on the flip before each present: that one paces it.)
    // (The real frame cap is held here too, whatever the pacing.)
    let capped = kind == FLIP && real::holds();
    let even = (even_pacing() || capped) && limit >= each;
    let mut due = None;
    if even {
        // Even pacing: this wait ends one interval after the last one, or at once if it is
        // late, but never sooner. On the grid a late frame was followed by one begun at once
        // to catch up (presents 14 ms apart after 45 ms ones at a 33 ms cap): over the
        // player's cap for that moment, and a judder with frame generation.
        let now = Instant::now();
        let interval = if capped { real::over(each) } else { each };
        let paced = kind == FLIP && pacer_on() && !generating();
        let mut end = pacer(|p| p.due(kind, now, interval, paced));
        if paced && end - now > limit {
            // (The title's own time-out goes before a hold.)
            // Keep the absolute deadline when the cap allows a longer wait.
            end = end.min(now + if capped { limit.max(interval) } else { limit });
        }
        due = Some(end);
        wait = end - now;
        if capped {
            // The title's time-out is for its own cap.
            limit = limit.max(wait);
            real::waited(wait, interval);
        }
    } else if limit >= wait
        && tick > last(kind).load(Ordering::Relaxed) + 1
    {
        tick -= 1;
        wait = Duration::ZERO;
    }
    crate::framewaits::slept(wait.min(limit).as_micros() as u64);
    if !origin {
        crate::inputage::slept(wait.min(limit).as_micros() as u64);
        crate::latetick::slept(wait.min(limit).as_micros() as u64);
    }
    crate::stutter::add(crate::stutter::Work::Pacing, wait.min(limit).as_micros() as u64);
    let hr = if wait > limit {
        std::thread::sleep(limit);
        TIMEOUT
    } else {
        std::thread::sleep(wait);
        last(kind).fetch_max(tick, Ordering::Relaxed);
        if let Some(due) = due {
            pacer(|p| p.waits[slot(kind)].ended(due, Instant::now()));
        }
        S_OK
    };
    #[cfg(feature = "diagnostics")]
    {
        use crate::copystat::{C, add};
        add(C::PaceWaits, 1);
        add(C::PaceUs, wait.min(limit).as_micros() as u64);
    }
    // A frame begun on a time-out takes no tick: its flip still does.
    if origin && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        // Tokens count frames (consecutive), not ticks.
        let frame = FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        crate::stall::frame_begins(frame);
        // The title's frame as it begins one: the origin event's new token.
        larp_tracy::frame_mark_named!("title frame (origin event)");
        crate::host::tick();
        #[cfg(not(feature = "diagnostics"))]
        crate::draw::heap_ahead();
        crate::firsttargets::frame();
        crate::stall::start();
        crate::reflex::submit_begin();
        crate::inputage::submit_begins();
        crate::latetick::submit_begins();
        if !token.is_null() {
            // SAFETY: checked non-null; the title passes its token.
            unsafe { token.write(frame) };
        }
    }
    #[cfg(feature = "diagnostics")]
    tracing::trace!(
        kind,
        timeout_ms,
        flags,
        hr,
        tick,
        wait_us = wait.as_micros() as u64,
        frame = current(),
        "frame wait: returned"
    );
    hr
}

/// Device method: no statistics are kept, so none are returned.
pub(crate) extern "system" fn statistics(
    _: This,
    _token: u64,
    _kinds: u32,
    count: *mut u32,
    _out: *mut u8,
) -> HRESULT {
    if !count.is_null() {
        // SAFETY: checked non-null.
        unsafe { count.write(0) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames that take the title `work` ms each: from one present to the next, ms.
    fn presents(work: &[u64]) -> Vec<f64> {
        let interval = Duration::from_micros(33_333);
        let mut now = Instant::now();
        let (mut pace, mut before) = (Pace::default(), now);
        let mut steps = Vec::new();
        for &work in work {
            now += Duration::from_millis(work);
            let due = pace.due(now, interval, None);
            // The sleep runs a little over.
            now = if due > now { due + Duration::from_micros(400) } else { now };
            pace.ended(due, now);
            steps.push((now - before).as_secs_f64() * 1e3);
            before = now;
        }
        steps.split_off(1)
    }

    #[test]
    fn a_late_frame_is_not_made_up_for_over_the_cap() {
        let steps = presents(&[20, 20, 20, 45, 20, 20, 230, 20, 10, 5, 36, 20, 20]);
        assert!(steps.iter().all(|&ms| ms > 32.9), "{steps:?}");
        assert!((steps[2] - 44.6).abs() < 0.5 && (steps[5] - 229.6).abs() < 0.5, "{steps:?}");
    }

    #[test]
    fn the_cap_is_met_and_the_sleeps_over_do_not_add_up() {
        let steps = presents(&[20; 301]);
        let mean = steps.iter().sum::<f64>() / steps.len() as f64;
        assert!((mean - 33.333).abs() < 0.01, "{mean}");
    }

    #[test]
    fn a_cap_the_display_cannot_divide_is_kept() {
        let sixtieth = Duration::from_micros(16_667);
        let two = Duration::from_micros(33_333);
        assert_eq!(paced(sixtieth, 40), Duration::from_micros(25_000));
        // What the title gets right itself stays as it asked.
        assert_eq!(paced(sixtieth, 60), sixtieth);
        assert_eq!(paced(two, 30), two);
        // No cap known, or none.
        assert_eq!(paced(sixtieth, 0), sixtieth);
        assert_eq!(paced(sixtieth, 1000), sixtieth);
    }

    /// What the title asked for after each pick in the F10 menu, as a run's log has it: the interval of the cap before.
    #[test]
    fn a_picked_cap_holds_though_the_title_asks_for_the_one_before() {
        let (one, two) = (Duration::from_micros(16_667), Duration::from_micros(33_333));
        for (rate, asked, interval) in [(60, two, one), (30, one, two), (40, two, Duration::from_micros(25_000)), (60, one, one)] {
            assert_eq!(paced(asked, rate), interval, "{rate}");
        }
    }
}

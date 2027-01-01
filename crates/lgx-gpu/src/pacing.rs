//! Frame pacing: the title's frame-interval methods (device slots 78-81, 0x270-0x288), the
//! present grid PresentX is held to, the flip wait released from host present completion, and the receiver of the
//! title's frame-trace pace wait (P-6).
//!
//! How the title calls them:
//! - 0x14247AB10 sets the interval: `device+0x270 SetFrameIntervalX(output 0, length_us, period, flags 0)` with the
//!   row of 0x1461ECE60 (16,667 / 33,333 us at 60 Hz), then `+0x278 ScheduleFrameEventX(kind 0, offset, list 0, 0)`.
//! - The submit thread 0x142481E90 begins a frame at a frame-token command: `+0x280 WaitFrameEventX(kind 0 origin,
//!   timeout 0, list 0, flags 2, &token)`, a poll that hands out the token; the token rides on every
//!   `ExecuteCommandListsX` (queue+0x118, flags 3) and on PresentX's planes. Its present command first waits
//!   `+0x280(kind 2 flip, timeout INFINITE, list 0, flags 0, &token)` on the token of an earlier frame (a ring of 16
//!   at 0x1475DE4A0; how many frames back: U, `xmmword_14A9438FC`), then calls PresentX (queue+0x100).
//! - The pace wait 0x1409EF0F0 (mode 2, through 0x1424845B0) waits `+0x280(kind 0, INFINITE, 0, flags 0, &token)`,
//!   a blocking origin wait; it marks `gfxFrameTrace_Mark(frame, 0x0b, qpc)` (0x140A1C290) before and 0x0c after.
//! - 0x1424826A0 reads `+0x288 GetFrameStatisticsX(token of four frames back, kinds 0x11100, &count (6), entries)`:
//!   56-byte entries, kind at +0, valid when the byte at +8 is 0, the QPC at +24.
//!
//! The policy: an origin poll hands out the next token at once; a blocking origin wait returns at the next tick of
//! the interval grid. PresentX is authorised on the title's thread at the next tick of the present grid, no catch-up
//! after a late frame ([`Pacing::authorize`]). A flip wait on token T returns once a present carrying T or a later
//! token was handed over and the card has passed the present of frame T - (frames in flight - 1) ([`Pacing::flip`]):
//! with two in flight the title records frame N+1 while the card draws N. An infinite flip wait gives up after
//! [`FLIP_MOST`] with a warning, so a present that never comes cannot hold the title forever.
//!
//! Switches: `lgx.frames_in_flight` (`LGX_FRAMES_IN_FLIGHT`, 1-3, default 2); `lgx.late_start` (`LGX_LATE_START`,
//! default off until it is tuned on a run's timings): the pace-wait receiver sleeps so the frame begins as late as
//! it can and still meet its present tick.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::obj::{E_INVALIDARG, E_POINTER, HRESULT, S_FALSE, S_OK, once};

/// `WaitFrameEventX` kinds.
pub const ORIGIN: u32 = 0;
pub const FLIP: u32 = 2;
/// The wait flag of a poll (the submit thread's origin wait: timeout 0, flags 2).
pub const POLL: u32 = 2;
pub const INFINITE: u32 = u32::MAX;
/// `GetFrameStatisticsX` kinds.
pub const STAT_ORIGIN: u32 = 0x1000;
pub const STAT_PRESENT: u32 = 0x10000;
/// `gfxFrameTrace_Mark`'s phase at the start of the pace wait (0x1409EF0F0).
pub const PACE_WAIT: u8 = 0x0b;
/// What a wait that timed out returns.
pub const TIMEOUT: HRESULT = S_FALSE;
/// The most an infinite flip wait waits.
pub const FLIP_MOST: Duration = Duration::from_secs(1);
/// Frames whose origin and present are remembered (the title looks back four).
const HISTORY: usize = 64;
/// How much earlier than the learned work a late start ends its sleep.
const LATE_MARGIN_NS: u64 = 1_000_000;

/// The clock the policy keeps time with; tests move one by hand.
pub trait Clock: Send + Sync {
    /// Nanoseconds from any fixed origin.
    fn now(&self) -> u64;
    /// Returns at `t` or after.
    fn sleep_until(&self, t: u64);
    /// What the title's QueryPerformanceCounter reads now.
    fn qpc(&self) -> u64;
}

/// The system's clock.
pub struct SystemClock {
    origin: Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock { origin: Instant::now() }
    }
}

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        self.origin.elapsed().as_nanos() as u64
    }

    fn sleep_until(&self, t: u64) {
        let now = self.now();
        if t > now {
            std::thread::sleep(Duration::from_nanos(t - now));
        }
    }

    fn qpc(&self) -> u64 {
        let mut v = 0i64;
        // SAFETY: a plain query into a local.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut v) };
        v as u64
    }
}

/// Where the card's progress through the presents is read: a present's point is passed once its work, and the
/// present itself, are done on the host graphics queue.
pub trait Points: Send + Sync {
    /// Whether the card passed `point`, waiting up to `timeout`.
    fn reached(&self, point: u64, timeout: Duration) -> bool;
}

/// One `GetFrameStatisticsX` entry (56 bytes; the title reads the kind, the status byte and the QPC).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatEntry {
    pub kind: u32,
    reserved_04: u32,
    /// 0: valid.
    pub status: u8,
    reserved_09: [u8; 7],
    pub token: u64,
    pub qpc: u64,
    reserved_20: [u64; 3],
}
const _: () = assert!(size_of::<StatEntry>() == 56 && std::mem::offset_of!(StatEntry, qpc) == 24);

#[derive(Debug, Clone, Copy)]
struct Frame {
    token: u64,
    origin_qpc: u64,
    present_qpc: u64,
    handed: bool,
    /// The host point of its present, once handed over with card work.
    point: Option<u64>,
}

#[derive(Default)]
struct State {
    interval_ns: u64,
    period: u32,
    event: (u32, u32),
    /// The last token handed out.
    token: u64,
    frames: VecDeque<Frame>,
    /// The highest token a present handed over.
    presented_through: u64,
    presents: u64,
    /// The interval grids: the last origin tick and the last present tick.
    origin_tick: Option<u64>,
    present_tick: Option<u64>,
    /// Pace-wait marks not yet matched with a present, and the work learned from mark to present.
    marks: VecDeque<u64>,
    work_ns: Option<u64>,
    closed: bool,
}

impl State {
    fn frame(&mut self, token: u64) -> Option<&mut Frame> {
        self.frames.iter_mut().rev().find(|f| f.token == token)
    }
}

/// The frame pacing policy.
pub struct Pacing {
    clock: Box<dyn Clock>,
    policy: OnceLock<fn(u64, bool) -> u64>,
    points: Mutex<Option<Arc<dyn Points>>>,
    state: Mutex<State>,
    changed: Condvar,
    frames_in_flight: u32,
    late_start: bool,
    flip_most: Duration,
}

impl Pacing {
    /// A policy on `clock` with `frames_in_flight` (1-3).
    pub fn new(clock: Box<dyn Clock>, frames_in_flight: u32) -> Pacing {
        Pacing {
            clock,
            policy: OnceLock::new(),
            points: Mutex::new(None),
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            frames_in_flight: frames_in_flight.clamp(1, 3),
            late_start: false,
            flip_most: FLIP_MOST,
        }
    }

    /// The process's: the system clock and the switches.
    fn from_env() -> Pacing {
        let frames = std::env::var("LGX_FRAMES_IN_FLIGHT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2);
        Pacing::new(Box::new(SystemClock::default()), frames).with_late_start(larp_core::switch::on("LGX_LATE_START"))
    }

    /// With the late start of the pace-wait receiver on or off.
    pub fn with_late_start(mut self, on: bool) -> Pacing {
        self.late_start = on;
        self
    }

    /// With another cap on infinite flip waits (tests).
    pub fn with_flip_most(mut self, most: Duration) -> Pacing {
        self.flip_most = most;
        self
    }

    /// Where present points are read from; the present side sets it when it makes its swap chain.
    pub fn use_points(&self, points: Arc<dyn Points>) {
        *self.points.lock().unwrap_or_else(|e| e.into_inner()) = Some(points);
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn frames_in_flight(&self) -> u32 {
        self.frames_in_flight
    }

    /// `SetFrameIntervalX`: a frame every `length_us`; `period` intervals a frame may take to reach the screen.
    pub fn set_interval(&self, length_us: u32, period: u32) {
        let mut st = self.state();
        st.interval_ns = u64::from(length_us) * 1000;
        st.period = period;
        tracing::info!(length_us, period, "lgx pacing: frame interval");
    }

    /// Read current settings at each wait. The title may keep asking for the previous rate after a menu change.
    pub fn use_intervals(&self, policy: fn(u64, bool) -> u64) {
        let _ = self.policy.set(policy);
    }

    fn interval(&self, asked: u64, present: bool) -> u64 {
        if asked == 0 { return 0; }
        self.policy.get().map_or(asked, |policy| policy(asked, present))
    }

    /// The interval in ns; 0 before the title sets one.
    pub fn interval_ns(&self) -> u64 {
        self.interval(self.state().interval_ns, false)
    }

    /// `ScheduleFrameEventX`: kept; every event is at the tick.
    pub fn schedule(&self, kind: u32, offset_us: u32) {
        self.state().event = (kind, offset_us);
    }

    /// An origin wait: a poll (timeout 0 or the poll flag) hands out the next token now; a blocking one at the next
    /// tick of the origin grid. `(TIMEOUT, 0)` when a finite timeout ends first.
    pub fn origin(&self, timeout_ms: u32, flags: u32) -> (HRESULT, u64) {
        let poll = timeout_ms == 0 || flags & POLL != 0;
        if !poll {
            let now = self.clock.now();
            let tick = {
                let mut st = self.state();
                let tick = match (st.origin_tick, self.interval(st.interval_ns, false)) {
                    (Some(last), i) if i > 0 && last + i > now => last + i,
                    _ => now,
                };
                if timeout_ms != INFINITE && tick > now + u64::from(timeout_ms) * 1_000_000 {
                    drop(st);
                    self.clock.sleep_until(now + u64::from(timeout_ms) * 1_000_000);
                    return (TIMEOUT, 0);
                }
                st.origin_tick = Some(tick);
                tick
            };
            self.clock.sleep_until(tick);
        }
        let qpc = self.clock.qpc();
        let mut st = self.state();
        st.token += 1;
        let token = st.token;
        if st.frames.len() == HISTORY {
            st.frames.pop_front();
        }
        st.frames.push_back(Frame { token, origin_qpc: qpc, present_qpc: 0, handed: false, point: None });
        if poll {
            st.origin_tick = Some(self.clock.now());
        }
        (S_OK, token)
    }

    /// Frames begun so far (the last token handed out).
    pub fn current(&self) -> u64 {
        self.state().token
    }

    /// Presents handed over so far.
    pub fn presents(&self) -> u64 {
        self.state().presents
    }

    /// PresentX on the title's thread, before its present is handed over: holds an early present to the next tick
    /// of the present grid (no catch-up after a late one). Returns the tick it was authorised at.
    pub fn authorize(&self, token: u64) -> u64 {
        let _ = token;
        let now = self.clock.now();
        let tick = {
            let mut st = self.state();
            if let Some(mark) = st.marks.pop_front() {
                let work = now.saturating_sub(mark);
                st.work_ns = Some(st.work_ns.map_or(work, |w| (w * 7 + work) / 8));
            }
            let tick = match (st.present_tick, self.interval(st.interval_ns, true)) {
                (Some(last), i) if i > 0 && last + i > now => last + i,
                _ => now,
            };
            st.present_tick = Some(tick);
            tick
        };
        crate::late::slept(Duration::from_nanos(tick.saturating_sub(now)));
        self.clock.sleep_until(tick);
        tick
    }

    /// The present carrying `token` was handed over to the screen; `point` is its host point when it had card work
    /// (none: nothing to wait for on the card). Releases the flip waits it ends and runs the present hook.
    pub fn presented(&self, token: u64, point: Option<u64>) {
        let qpc = self.clock.qpc();
        {
            let mut st = self.state();
            st.presents += 1;
            st.presented_through = st.presented_through.max(token);
            if let Some(f) = st.frame(token) {
                f.handed = true;
                f.point = point;
                f.present_qpc = qpc;
            }
        }
        self.changed.notify_all();
        if let Some(hook) = ON_PRESENT.get() {
            hook();
        }
    }

    /// A flip wait on `token`: returns once a present with `token` or a later one was handed over and the card
    /// passed the present of frame `token - (frames in flight - 1)`. A finite timeout ends it with [`TIMEOUT`]; an
    /// infinite one gives up after the cap with a warning and `S_OK`. Token 0 and tokens never handed out return at
    /// once.
    pub fn flip(&self, token: u64, timeout_ms: u32) -> HRESULT {
        let budget = if timeout_ms == INFINITE { self.flip_most } else { Duration::from_millis(u64::from(timeout_ms)) };
        let end = Instant::now() + budget;
        let gave_up = || {
            if timeout_ms == INFINITE {
                once!(warn, token, "lgx pacing: a flip wait gave up after its cap (no present came)");
                S_OK
            } else {
                TIMEOUT
            }
        };
        let back = u64::from(self.frames_in_flight - 1);
        let point = {
            let mut st = self.state();
            if token == 0 || token > st.token {
                return S_OK;
            }
            while st.presented_through < token && !st.closed {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return gave_up();
                }
                st = self.changed.wait_timeout(st, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            if st.closed {
                return S_OK;
            }
            let on_card = token.saturating_sub(back);
            st.frames.iter().rev().find(|f| f.token == on_card).and_then(|f| f.point)
        };
        let Some(point) = point else { return S_OK };
        let points = self.points.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(points) = points else { return S_OK };
        if points.reached(point, end.saturating_duration_since(Instant::now())) { S_OK } else { gave_up() }
    }

    /// Ends every flip wait now and every later one at once (the device is gone or the run ends).
    pub fn close(&self) {
        self.state().closed = true;
        self.changed.notify_all();
    }

    /// `GetFrameStatisticsX` for `token`: its origin and, once presented, its present, as `mask` asks; how many
    /// entries were written.
    pub fn statistics(&self, token: u64, mask: u32, out: &mut [StatEntry]) -> usize {
        let mut st = self.state();
        let Some(f) = st.frame(token).copied() else { return 0 };
        let mut n = 0;
        let mut push = |kind, qpc| {
            if n < out.len() {
                out[n] = StatEntry { kind, token, qpc, ..StatEntry::default() };
                n += 1;
            }
        };
        if mask & STAT_ORIGIN != 0 {
            push(STAT_ORIGIN, f.origin_qpc);
        }
        if mask & STAT_PRESENT != 0 && f.handed {
            push(STAT_PRESENT, f.present_qpc);
        }
        n
    }

    /// The P-6 receiver: the title's `gfxFrameTrace_Mark(frame, phase, value)`. At the pace wait's mark (phase
    /// 0x0b) the time is kept, to learn the work from frame start to present; with the late start on, the thread
    /// sleeps so that the frame begins as late as it can and still meet its present tick. Whether it acted.
    pub fn frame_trace_mark(&self, frame: u64, phase: u8) -> bool {
        if phase != PACE_WAIT || frame == u64::MAX {
            return false;
        }
        let now = self.clock.now();
        let target = {
            let mut st = self.state();
            if st.marks.len() == 4 {
                st.marks.pop_front();
            }
            let waiting = st.marks.len() as u64;
            let target = match (self.late_start, st.present_tick, st.work_ns, self.interval(st.interval_ns, true)) {
                (true, Some(last), Some(work), i) if i > 0 => {
                    (last + i * (waiting + 1)).saturating_sub(work + LATE_MARGIN_NS).min(now + i)
                }
                _ => now,
            };
            st.marks.push_back(target.max(now));
            target
        };
        if target > now {
            self.clock.sleep_until(target);
        }
        true
    }
}

static PACING: OnceLock<Pacing> = OnceLock::new();
static ON_PRESENT: OnceLock<fn()> = OnceLock::new();
static MARKS: AtomicU64 = AtomicU64::new(0);

/// The process's pacing policy.
pub fn pacing() -> &'static Pacing {
    PACING.get_or_init(Pacing::from_env)
}

/// Sets what runs after each present (the system layer's present statistics); the first call wins.
pub fn on_present(hook: fn()) {
    let _ = ON_PRESENT.set(hook);
}

/// Frames begun so far.
pub fn current() -> u64 {
    PACING.get().map_or(0, Pacing::current)
}

/// The P-6 hook's entry: a title patch at `gfxFrameTrace_Mark` (0x140A1C290) calls it before the title's own.
pub fn frame_trace_mark(frame: u64, phase: u8) -> bool {
    MARKS.fetch_add(1, Ordering::Relaxed);
    pacing().frame_trace_mark(frame, phase)
}

/// Device `WaitFrameEventX`'s work: `(hr, token written or none)`.
pub(crate) fn wait(p: &Pacing, kind: u32, timeout_ms: u32, flags: u32, token: *mut u64) -> HRESULT {
    if token.is_null() {
        return E_POINTER;
    }
    match kind {
        ORIGIN => {
            let (hr, t) = p.origin(timeout_ms, flags);
            if hr == S_OK {
                crate::late::begins();
                // SAFETY: checked non-null; the title passes its token slot.
                unsafe { token.write(t) };
            }
            hr
        }
        FLIP => {
            // SAFETY: as above.
            let t = unsafe { token.read() };
            p.flip(t, timeout_ms)
        }
        _ => {
            once!(warn, kind, "lgx pacing: a frame wait of an unknown kind");
            E_INVALIDARG
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(AtomicU64);
    impl Clock for Fixed {
        fn now(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
        fn sleep_until(&self, t: u64) {
            self.0.fetch_max(t, Ordering::SeqCst);
        }
        fn qpc(&self) -> u64 {
            self.now() / 100
        }
    }

    #[test]
    fn live_settings_correct_a_stale_title_interval_without_capping_origin_polls() {
        static RATE: AtomicU64 = AtomicU64::new(16_667_000);
        let p = Pacing::new(Box::new(Fixed(AtomicU64::new(0))), 2);
        p.use_intervals(|_, present| if present { RATE.load(Ordering::Relaxed) } else { 16_667_000 });
        assert_eq!(p.interval_ns(), 0);
        p.set_interval(33333, 3);
        assert_eq!(p.interval_ns(), 16_667_000);
        assert_eq!(p.authorize(1), 0);
        assert_eq!(p.authorize(2), 16_667_000);
        RATE.store(25_000_000, Ordering::Relaxed);
        assert_eq!(p.authorize(3), 41_667_000);
        assert_eq!(p.origin(0, POLL).0, S_OK);
        assert_eq!(p.clock.now(), 41_667_000);
    }

    #[test]
    fn poll_tokens_count_up_and_statistics_follow() {
        let p = Pacing::new(Box::new(Fixed(AtomicU64::new(500))), 2);
        let mut token = 0u64;
        assert_eq!(wait(&p, ORIGIN, 0, POLL, &mut token), S_OK);
        assert_eq!(token, 1);
        assert_eq!(wait(&p, ORIGIN, 0, POLL, &mut token), S_OK);
        assert_eq!(token, 2);
        assert_eq!(wait(&p, 7, 0, 0, &mut token), E_INVALIDARG);
        assert_eq!(wait(&p, ORIGIN, 0, 0, std::ptr::null_mut()), E_POINTER);
        let mut out = [StatEntry::default(); 6];
        assert_eq!(p.statistics(1, STAT_ORIGIN | STAT_PRESENT | 0x100, &mut out), 1);
        assert_eq!((out[0].kind, out[0].status, out[0].qpc), (STAT_ORIGIN, 0, 5));
        p.presented(1, None);
        assert_eq!(p.statistics(1, 0x11100, &mut out), 2);
        assert_eq!(out[1].kind, STAT_PRESENT);
        assert_eq!(p.statistics(99, 0x11100, &mut out), 0);
        // Token 0 and tokens never handed out end at once.
        assert_eq!(p.flip(0, INFINITE), S_OK);
        assert_eq!(p.flip(40, INFINITE), S_OK);
    }
}

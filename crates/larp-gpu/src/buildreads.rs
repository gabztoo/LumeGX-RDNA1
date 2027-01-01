//! `LARP_BUILD_READS` (on; 0: as before): how the calls of the title's own ray-structure builder (`crate::bvh`) read what
//! the title gives them, and what a frame's calls take.
//!
//! A call has up to 16 structures, and the layer looks at each before the builder does: 10 words of its description, 7 of
//! each of its geometries, and the head of each packed index buffer. Word by word, each through the system, that is some
//! thousand system calls in a usual frame and several in one where many structures are new, all on the one thread that records
//! the scene of rays. So each of these lists is read at once, and in place: the builder itself reads the
//! same descriptions in the same call. What cannot be read so is read as before, so the builder is given the same
//! either way. Nothing waits for another frame: the scene's list of things names a new structure in the frame it is built.
//!
//! Unset, nothing is timed. With the switch set to anything `play.log` has a line every ten seconds: per side, the time of a
//! frame's calls. `turns` changes sides every [`TURN`] frames, so that one run has both.
//!
//! `LARP_BUILD_BIND` (`crate::draw`'s `builder`: how the builder's dispatches are bound) set to anything has the same lines,
//! the sides then by it too.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Frames a side has in a row with `turns`.
const TURN: u64 = 60;
/// A frame's calls that take so many milliseconds or more are counted.
const LONG: [u64; 4] = [4, 8, 12, 16];
const EVERY: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Read whole, and not timed.
    Unset,
    /// As before; this and the others timed.
    Off,
    On,
    Turns,
}

fn asked(text: Option<&str>) -> Mode {
    match text.map(|t| t.trim().to_ascii_lowercase()).as_deref() {
        None | Some("") => Mode::Unset,
        Some("1" | "on" | "true" | "yes") => Mode::On,
        Some("turns") => Mode::Turns,
        Some(_) => Mode::Off,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = asked(std::env::var("LARP_BUILD_READS").ok().as_deref());
        if mode != Mode::Unset {
            tracing::info!(?mode, "the title's ray structures: how the builder's calls are read, timed (LARP_BUILD_READS)");
        }
        mode
    })
}

fn side(mode: Mode, frame: u64) -> bool {
    match mode {
        Mode::Off => false,
        Mode::Unset | Mode::On => true,
        Mode::Turns => frame / TURN % 2 == 1,
    }
}

/// Whether calls are timed: one of the two switches is set.
fn timed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    mode() != Mode::Unset || *ON.get_or_init(|| larp_core::switch::is_set(crate::draw::builder::SHORT.name()))
}

/// Whether a call made now reads whole lists in place.
pub(crate) fn whole() -> bool {
    side(mode(), crate::frame::current())
}

/// `n` records of `W` words from `at` on, read at once and in place; none if that fails (then: word by word).
pub(crate) fn records<const W: usize>(at: u64, n: usize) -> Option<Vec<[u64; W]>> {
    let mut all = vec![[0u64; W]; n];
    in_place(at, all.as_flattened_mut()).then_some(all)
}

/// Fills `into` from `at` on, with no lock and no call into the system; false if a page of it cannot be read so.
pub(crate) fn in_place<T: Copy>(at: u64, into: &mut [T]) -> bool {
    at >= 0x1_0000 && crate::safecopy::copy_known(at as *const u8, into.as_mut_ptr().cast(), size_of_val(into))
}

/// One side's frames since the last line.
#[derive(Clone, Copy, Default)]
struct Side {
    frames: u64,
    calls: u64,
    structures: u64,
    new: u64,
    ours: Duration,
    own: Duration,
    longest: Duration,
    long: [u64; LONG.len()],
}

#[derive(Default)]
struct Times {
    sides: [Side; 4],
    /// The frame under way: its number, its side, and its calls' time.
    now: Option<(u64, Way, Duration)>,
}

/// How a call goes: its lists read whole, its dispatches bound the short way.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Way {
    whole: bool,
    short: bool,
}

impl Way {
    const ALL: [Way; 4] =
        [Way { whole: false, short: false }, Way { whole: true, short: false }, Way { whole: false, short: true }, Way { whole: true, short: true }];

    fn side(self) -> usize {
        usize::from(self.whole) + 2 * usize::from(self.short)
    }
}

impl Times {
    fn call(&mut self, frame: u64, way: Way, structures: u64, new: u64, ours: Duration, own: Duration) {
        if self.now.is_none_or(|(f, ..)| f != frame) {
            self.end_frame();
        }
        let s = &mut self.sides[way.side()];
        (s.calls, s.structures, s.new) = (s.calls + 1, s.structures + structures, s.new + new);
        (s.ours, s.own) = (s.ours + ours, s.own + own);
        self.now.get_or_insert((frame, way, Duration::ZERO)).2 += ours + own;
    }

    fn end_frame(&mut self) {
        let Some((_, way, took)) = self.now.take() else { return };
        let s = &mut self.sides[way.side()];
        s.frames += 1;
        s.longest = s.longest.max(took);
        for (n, ms) in s.long.iter_mut().zip(LONG) {
            *n += u64::from(took >= Duration::from_millis(ms));
        }
    }

    fn line(way: Way, s: &Side) -> Option<String> {
        if s.frames == 0 {
            return None;
        }
        let ms = |d: Duration| d.as_secs_f64() * 1e3;
        let frames = s.frames as f64;
        Some(format!(
            "{}{}: {} frames, a frame {:.1} structures ({:.1} new) in {:.1} calls: {:.3} ms ours ({:.2} us a structure), {:.3} ms the \
             builder's, {:.3} in all; the longest frame {:.1} ms; frames of 4, 8, 12, 16 ms and more: {}, {}, {}, {}",
            if way.whole { "read whole" } else { "word by word" },
            if way.short { ", bound the short way" } else { "" },
            s.frames,
            s.structures as f64 / frames,
            s.new as f64 / frames,
            s.calls as f64 / frames,
            ms(s.ours) / frames,
            ms(s.ours) * 1e3 / s.structures.max(1) as f64,
            ms(s.own) / frames,
            ms(s.ours + s.own) / frames,
            ms(s.longest),
            s.long[0],
            s.long[1],
            s.long[2],
            s.long[3],
        ))
    }
}

/// A call to the builder, timed while a switch is set to anything ([`timed`]).
pub(crate) struct Call {
    from: Option<Instant>,
    short: bool,
    own: Duration,
}

impl Call {
    pub(crate) fn begin() -> Call {
        Call { from: timed().then(Instant::now), short: crate::draw::builder::SHORT.on(), own: Duration::ZERO }
    }

    /// The builder's own part.
    pub(crate) fn own(&mut self, run: impl FnOnce()) {
        let from = self.from.map(|_| Instant::now());
        run();
        self.own = from.map_or(Duration::ZERO, |at| at.elapsed());
    }

    /// `whole`: how it read; of its `structures`, `new` were not updates.
    pub(crate) fn end(self, frame: u64, whole: bool, structures: u32, new: u64) {
        let Some(from) = self.from else { return };
        let ours = from.elapsed().saturating_sub(self.own);
        static TIMES: Mutex<Option<(Instant, Times)>> = Mutex::new(None);
        let mut times = TIMES.lock().unwrap_or_else(|e| e.into_inner());
        let (since, t) = times.get_or_insert_with(|| (Instant::now(), Times::default()));
        // (Said between two frames, so that none is cut in two.)
        if t.now.is_some_and(|(f, ..)| f != frame) && since.elapsed() >= EVERY {
            t.end_frame();
            for way in Way::ALL {
                if let Some(line) = Times::line(way, &t.sides[way.side()]) {
                    tracing::info!("the title's ray structures, the builder's calls {line}");
                }
            }
            (*since, *t) = (Instant::now(), Times::default());
        }
        t.call(frame, Way { whole, short: self.short }, u64::from(structures), new, ours, self.own);
    }
}

/// Two pages, the second not readable: `bytes` lie so that the first `there` of them are before it.
#[cfg(test)]
pub(crate) fn before_a_gap(bytes: &[u8], there: usize) -> u64 {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    let room = there.next_multiple_of(0x1000);
    // SAFETY: new address space, its first pages committed and written inside them; never given back (a test's).
    unsafe {
        let base = VirtualAlloc(std::ptr::null(), room + 0x1000, MEM_RESERVE, PAGE_READWRITE).cast::<u8>();
        assert!(!base.is_null() && !VirtualAlloc(base.cast(), room, MEM_COMMIT, PAGE_READWRITE).is_null());
        let at = base.add(room - there);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at, there);
        at as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_unless_asked_otherwise_and_turns_change_sides() {
        assert_eq!(asked(None), Mode::Unset);
        assert_eq!(asked(Some("")), Mode::Unset);
        assert_eq!(asked(Some("0")), Mode::Off);
        assert_eq!(asked(Some(" 1 ")), Mode::On);
        assert_eq!(asked(Some("on")), Mode::On);
        assert_eq!(asked(Some("True")), Mode::On);
        assert_eq!(asked(Some("off")), Mode::Off);
        assert_eq!(asked(Some("turns")), Mode::Turns);
        assert!(side(Mode::Unset, 0) && side(Mode::Unset, TURN) && side(Mode::On, 0) && !side(Mode::Off, TURN));
        assert!(!side(Mode::Turns, TURN - 1) && side(Mode::Turns, TURN) && side(Mode::Turns, 2 * TURN - 1) && !side(Mode::Turns, 2 * TURN));
    }

    #[test]
    fn records_are_read_whole_or_not_at_all() {
        let words: Vec<u64> = (1..=20).collect();
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let whole = before_a_gap(&bytes, bytes.len());
        assert_eq!(records::<10>(whole, 2).unwrap().as_flattened(), words);
        assert!(records::<10>(before_a_gap(&bytes, bytes.len() - 8), 2).is_none());
        assert!(records::<10>(0, 2).is_none());
        assert!(records::<10>(whole, 0).unwrap().is_empty());
    }

    #[test]
    fn a_frame_is_the_sum_of_its_calls_on_its_side() {
        let ms = Duration::from_millis;
        let mut t = Times::default();
        let [plain, read, _, both] = Way::ALL;
        t.call(7, plain, 16, 1, ms(2), ms(3));
        t.call(7, plain, 4, 0, ms(2), ms(2));
        t.call(8, read, 16, 16, ms(1), ms(2));
        t.end_frame();
        assert_eq!(Way::ALL.map(Way::side), [0, 1, 2, 3]);
        let [before, whole, ..] = &t.sides;
        assert_eq!((before.frames, before.calls, before.structures, before.new), (1, 2, 20, 1));
        assert_eq!((before.ours, before.own, before.longest, before.long), (ms(4), ms(5), ms(9), [1, 1, 0, 0]));
        assert_eq!((whole.frames, whole.longest, whole.long), (1, ms(3), [0; 4]));
        let line = Times::line(read, whole).unwrap();
        assert!(line.starts_with("read whole: 1 frames, a frame 16.0 structures (16.0 new) in 1.0 calls: 1.000 ms ours"), "{line}");
        assert!(line.contains("2.000 ms the builder's, 3.000 in all; the longest frame 3.0 ms"), "{line}");
        assert!(Times::line(both, whole).unwrap().starts_with("read whole, bound the short way: 1 frames"));
        assert!(Times::line(read, &Side::default()).is_none());
    }
}

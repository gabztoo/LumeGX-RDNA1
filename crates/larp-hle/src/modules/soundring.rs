//! The ring between the title's mixer and Windows' sound, and what the playback device got of it.
//!
//! **What the title does** (0x141E95040, one thread of its own, time critical). Each round: where
//! the ring has room, one block of 256 samples (5.33 ms) is mixed by a worker, and this thread
//! waits for it; then it waits for Windows' event, which comes each 10 ms, and hands 480 samples
//! over. The ring has four blocks (0x141E7F580 makes it), of which three are filled with silence
//! at the start.
//!
//! The mixer may be behind until there is not enough in the ring for a turn of the device: that is
//! some blocks in a row that take longer than they last. And the thread that waits for the mix is the one that
//! serves Windows, so while one block takes more than a turn, the device goes without whatever lies in
//! the ring. So both are counted ([`Turns`]), from what the ring holds and not from the time alone.
//! (A longer ring was tried: it helps the first kind alone, and what was seen in play was the second,
//! by a lock of the title's, `LARP_TITLE_LOCK`.)

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The build the places are of (the start of the BLAKE3 of its executable).
const BUILD: &str = "b99f876b74d4a77f";
/// The pointer to the title's audio engine.
const ENGINE: usize = 0xA92_4088;
/// In the engine: the outputs. In those: the first one's ring, and the count of blocks.
const OUTPUTS: usize = 0x3_CED0;
const RING: usize = 0x530;
const BLOCKS: usize = 0xE10;

/// The most blocks a ring is taken to have (the game's own has four).
const MOST: u32 = 16;
/// Samples in a block, and bytes of one channel's block (32 bits a sample).
const SAMPLES: i64 = 256;
const BLOCK_BYTES: u32 = 1024;

static BASE: AtomicUsize = AtomicUsize::new(0);

/// # Safety
/// The title's executable of this hash is mapped at `base`, and stays so.
pub unsafe fn install(blake3_hex: &str, base: usize) {
    if blake3_hex.to_ascii_lowercase().starts_with(BUILD) {
        BASE.store(base, Relaxed);
    }
}

/// The ring as it stands: its blocks, and the bytes of a channel in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Ring {
    pub blocks: u32,
    filled: u32,
}

fn peek<const N: usize>(at: usize) -> Option<[u8; N]> {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    let (mut to, mut done) = ([0u8; N], 0);
    // SAFETY: the kernel copies at most `N` bytes into `to` and fails on what is not mapped.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, to.as_mut_ptr().cast(), N, &mut done) };
    (ok != 0 && done == N).then_some(to)
}

/// The ring, seen from a pass of the mixer (the thread that empties it waits for that pass);
/// `None` where the title has no output, or the build is not known.
pub(super) fn ring() -> Option<Ring> {
    let base = BASE.load(Relaxed);
    if base == 0 {
        return None;
    }
    let outputs = usize::from_le_bytes(peek(base + ENGINE)?).checked_add(OUTPUTS)?;
    let blocks = u32::from_le_bytes(peek(outputs + BLOCKS)?);
    // (A ring: at 12 the bytes of a channel, at 52 the channels, at 56 where theirs are.)
    let head: [u8; 64] = peek(outputs + RING)?;
    let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().unwrap());
    let places = usize::from_le_bytes(head[56..].try_into().unwrap());
    if !(2..=MOST).contains(&blocks) || word(52) == 0 || word(12) != blocks * BLOCK_BYTES {
        return None;
    }
    // (A channel: where it is read, where it is written, the bytes between, where it begins.)
    let filled = u32::from_le_bytes(peek(places.checked_add(8)?)?);
    (filled <= blocks * BLOCK_BYTES).then_some(Ring { blocks, filled })
}

/// The turns the playback device went without, worked out from what left the ring against the time.
///
/// What it is behind by goes up and down with each turn, and for good by a turn where one was
/// lost. So the least of it over [`SPAN`] is held against the least before.
#[derive(Default)]
pub(super) struct Turns {
    last: Option<(Instant, Ring)>,
    /// Samples a turn takes, once as many left the ring [`ALIKE`] times in a row.
    turn: i64,
    /// What left the ring last, and how often in a row.
    alike: (i64, u32),
    /// Samples due by the time and not taken, since the start.
    behind: f64,
    /// Of the span under way: its length, the least behind, the passes that left too little.
    span: Duration,
    least: f64,
    low: u64,
    /// The least behind of the span before, and its passes that left too little: a turn lost late in
    /// a span shows in the next.
    before: Option<f64>,
    low_before: u64,
}

const ALIKE: u32 = 8;
const SPAN: Duration = Duration::from_millis(100);
/// As the mixer's own count has it: longer is a mixer that stood.
const STOOD: Duration = Duration::from_secs(1);

/// What a span came to: turns lost (below 0: the span before had one too many), and how many of
/// them at the most for want of samples in the ring.
#[derive(Debug, Default, PartialEq)]
struct Lost {
    turns: i64,
    dry: u64,
}

impl Turns {
    fn begins(&mut self, now: Instant, ring: Ring) -> Lost {
        let last = self.last.replace((now, ring));
        let samples = |r: Ring| i64::from(r.filled / 4);
        // (The same in it as before: the block went elsewhere, and the ring is not in use, as while
        // the title has no output or changes it. A turn of the device never takes just a block.)
        let Some((was, had)) = last.filter(|&(was, had)| {
            had.blocks == ring.blocks
                && now.saturating_duration_since(was) < STOOD
                && samples(had) + SAMPLES >= samples(ring)
                && had.filled != ring.filled
        }) else {
            *self = Self { last: self.last, turn: self.turn, ..Self::default() };
            return Lost::default();
        };
        let waited = now.saturating_duration_since(was);
        let taken = samples(had) + SAMPLES - samples(ring);
        if taken > 0 {
            self.alike = (taken, if taken == self.alike.0 { self.alike.1 + 1 } else { 1 });
            if self.alike.1 == ALIKE {
                self.turn = taken;
            }
        }
        self.behind += waited.as_secs_f64() * 48_000.0 - taken as f64;
        // (The title hands a turn over only while more than that is there.)
        self.low += u64::from(taken == 0 && samples(had) + SAMPLES <= self.turn);
        self.least = if self.span.is_zero() { self.behind } else { self.least.min(self.behind) };
        self.span += waited;
        if self.span < SPAN || self.turn == 0 {
            return Lost::default();
        }
        let turns = self.before.map_or(0, |b| ((self.least - b) / self.turn as f64).round() as i64);
        // The device's clock is not this one: what is left of the difference is the new measure.
        let gone = (turns * self.turn) as f64;
        self.behind -= gone;
        self.before = Some(self.least - gone);
        self.span = Duration::ZERO;
        let low = std::mem::take(&mut self.low);
        let dry = (low + self.low_before).min(turns.max(0) as u64);
        self.low_before = (low + self.low_before - dry).min(low);
        Lost { turns, dry }
    }

    /// A pass of the mixer begins with the ring like this.
    pub(super) fn pass(&mut self, ring: Ring) {
        static SAID: AtomicU32 = AtomicU32::new(0);
        if SAID.swap(ring.blocks, Relaxed) != ring.blocks {
            tracing::info!("sound buffer: {} blocks, {:.1} ms", ring.blocks, f64::from(ring.blocks) * 16.0 / 3.0);
        }
        let lost = self.begins(Instant::now(), ring);
        LOST.fetch_add(lost.turns, Relaxed);
        DRY.fetch_add(lost.dry, Relaxed);
        LEAST.fetch_min(ring.filled, Relaxed);
    }
}

// Since the last [`take`]: turns lost, those of them the ring had too little for, and the least
// in it as a pass began, in bytes.
static LOST: AtomicI64 = AtomicI64::new(0);
static DRY: AtomicU64 = AtomicU64::new(0);
static LEAST: AtomicU32 = AtomicU32::new(u32::MAX);

/// What the log says of the playback device since the last call; nothing where the ring was not seen.
pub(super) fn take() -> String {
    static KNOWN: OnceLock<()> = OnceLock::new();
    let least = LEAST.swap(u32::MAX, Relaxed);
    if least == u32::MAX && KNOWN.get().is_none() {
        return String::new();
    }
    let _ = KNOWN.set(());
    // (One counted too many is taken back by the next span: it stays for the next line.)
    let lost = LOST.fetch_update(Relaxed, Relaxed, |n| Some(n.min(0))).unwrap_or(0).max(0) as u64;
    let dry = DRY.swap(0, Relaxed).min(lost);
    let least = if least == u32::MAX { "-".into() } else { format!("{:.1}", f64::from(least) / f64::from(BLOCK_BYTES)) };
    format!("; playback device: {lost} turns without sound, at most {dry} of them for want of blocks in the buffer, least in it {least}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The title's loop as read, in microseconds: the passes seen, and the turns lost while a block
    /// was mixed and for want of samples.
    fn title(blocks: u32, ms: u64, phase: f64, cost: impl Fn(u64) -> f64) -> (Vec<(u64, Ring)>, i64, i64) {
        let (mut t, mut filled, mut event) = (0.0, (blocks - 1) * BLOCK_BYTES, phase);
        let (mut waits, mut late, mut dry, mut budget, mut last) = (false, 0, 0, 0.0f64, 0.0);
        let mut passes = Vec::new();
        while t < ms as f64 * 1e3 {
            if filled <= (blocks - 1) * BLOCK_BYTES {
                passes.push((t as u64, Ring { blocks, filled }));
                t += cost(passes.len() as u64);
                filled += BLOCK_BYTES;
            }
            budget += 5333.0 - (t - last);
            last = t;
            while event <= t {
                late += i64::from(waits);
                waits = true;
                event += 10_000.0;
            }
            let until = t + budget.max(0.0);
            if !waits && event <= until {
                (t, waits) = (event, true);
                event += 10_000.0;
            } else if !waits {
                t = until;
            }
            if std::mem::take(&mut waits) {
                if filled > 480 * 4 {
                    filled -= 480 * 4;
                } else {
                    dry += 1;
                }
            }
            t += 300.0;
        }
        (passes, late, dry)
    }

    fn counted(passes: &[(u64, Ring)]) -> (i64, u64) {
        let (mut turns, start) = (Turns::default(), Instant::now());
        passes.iter().fold((0, 0), |(n, dry), &(at, ring)| {
            let lost = turns.begins(start + Duration::from_micros(at), ring);
            (n + lost.turns, dry + lost.dry)
        })
    }

    #[test]
    fn a_mixer_in_time_loses_no_turn_at_any_length() {
        for blocks in [4, 6, 8] {
            for phase in 0..10 {
                let (passes, late, dry) = title(blocks, 20_000, f64::from(phase) * 1e3, |_| 2_300.0);
                assert_eq!((late, dry), (0, 0));
                assert_eq!(counted(&passes), (0, 0), "{blocks} {phase}");
            }
        }
    }

    #[test]
    fn each_turn_lost_is_counted_whatever_the_length() {
        // Now and then one long block, or some slow ones in a row.
        for (one, row) in [(12e3, 1), (14e3, 1), (24e3, 1), (35e3, 1), (7e3, 10), (8e3, 6), (9.5e3, 6)] {
            for blocks in [4, 6, 8] {
                for phase in 0..10 {
                    let (passes, late, dry) = title(blocks, 10_000, f64::from(phase) * 1e3, |n| {
                        if n > 100 && n % 400 < row { one } else { 2_300.0 }
                    });
                    let (n, wanting) = counted(&passes);
                    let of = format!("{one} x {row}, {blocks} blocks, phase {phase}: {late} late, {dry} dry");
                    assert_eq!(n, late + dry, "{of}");
                    // (Never fewer than there were; one of the others may stand among them.)
                    assert!((dry as u64..=n as u64).contains(&wanting), "{of}: {wanting}");
                    if blocks == 8 && row == 1 {
                        assert_eq!(wanting, 0, "{of}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_ring_not_in_use_does_not_spoil_the_count() {
        let (passes, late, dry) = title(4, 10_000, 0.0, |n| if n == 900 { 35e3 } else { 2_300.0 });
        assert!(late >= 2 && dry == 0, "{late} {dry}");
        // Three seconds in which the ring stays as it is, then the title as it was.
        let still = (0..560).map(|n| (n * 5_333, Ring { blocks: 4, filled: 3 * BLOCK_BYTES }));
        let all: Vec<_> = still.chain(passes.iter().map(|&(at, r)| (at + 3_000_000, r))).collect();
        assert_eq!(counted(&all), (late, 0));
    }

    #[test]
    fn a_ring_made_anew_or_a_mixer_that_stood_is_no_lost_turn() {
        let (passes, ..) = title(4, 2_000, 0.0, |_| 2_300.0);
        let end = passes.last().unwrap().0;
        let again = passes.iter().map(|&(at, r)| (at + end + 3_000_000, r));
        let longer = title(6, 2_000, 0.0, |_| 2_300.0).0.into_iter().map(|(at, r)| (at + 2 * end + 3_000_300, r));
        let all: Vec<_> = passes.iter().copied().chain(again).chain(longer).collect();
        assert_eq!(counted(&all), (0, 0));
    }
}

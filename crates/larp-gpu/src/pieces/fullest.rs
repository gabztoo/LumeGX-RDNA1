//! How many triangles the fullest group of a mesh has, for the draws of mesh records
//! (`LARP_MESH_FULLEST`, on for RX 5000 alone; off, every group's full count is launched).
//!
//! A card without mesh shaders draws a mesh group's record with a fixed number of vertices an
//! instance: three for each triangle the program declares at most, 128 for the title's. Most of the
//! title's meshes have no group that full, and every vertex past a group's own costs the card the
//! same as one that is seen. The mesh itself says how full its groups are: its header buffer begins
//! with the number of groups and of all triangles, then 16 bytes a group, with the group's
//! triangles less one in bits 7 to 13 (so 127 says 128). The largest is noted where the header's
//! bytes go up to the card, and an execution launches three vertices for each of those.
//!
//! **Where the number is kept.** A header lies in a buffer of streamed memory, so in a piece
//! (`super`), whose address is a multiple of 256. A byte for each 256 bytes of a slot holds the
//! number for a piece that begins there: 1 to 128, else 0, not known. A draw finds the address in
//! the record of the title's view, which the bind has just read, and the byte by that, with no lock
//! and no look-up of the piece.
//!
//! **No live triangle may be left out,** so a number counts only for the bytes the card has when the
//! draw runs. Those change in these ways, which are all there are for a piece:
//! - *Made.* The number is read out of the very upload memory the card copies from, and is stored
//!   under the pieces' lock together with that copy. Before it the byte is 0.
//! - *Written again* by the title (a vertex copy's fill, [`super::filled`]; also what was owed for
//!   want of upload memory): 0 from before the new bytes are read, for the piece's life.
//! - *Written on the card* (a program's unordered access or a copy, [`super::gpu_written`]): the same.
//! - *Released,* whoever owns the space next: 0 at the release. The space goes to another piece
//!   only once the submissions started before have finished.
//!
//! The title may do any of these between recording a list and submitting it. So a list notes each
//! number it used and where ([`Used`]), and every submission of it, after it has taken the pieces'
//! copies that run ahead of it, sets those that changed since back to the full count
//! ([`OfList::settle`]). That costs next to nothing: the numbers that end are few and are written
//! down ([`ENDED`]), and a list compares only those that ended since its first with a small table of
//! bits of what it used. Where none ended that is one look. (A piece released after a list's
//! submission began keeps its bytes until the list has run.)
//!
//! A view that does not begin where its piece does would find another's number: a view of a piece
//! at another first element makes the piece's byte [`UNEVEN`] ([`viewed`]).
//!
//! Which programs take their count from the header, where the header's view is and what else has to
//! hold is known for each by its hash (`crate::pipeline::fullest`): any other launches the full count.
//! With copies packed into a group, it launches the number times the copies.
//!
//! `check` compares each number with the header, and looks on the card at the records themselves
//! ([`look`]): whether any triangle that would be seen lies past what is launched.
//!
//! **Turns** (`LARP_MESH_FULLEST=turns`): the numbers are kept and ended all the time, and each execution
//! asks at its gathering whether to use one ([`used_now`]). A batch may hold both kinds, as it always
//! did where some meshes have no number.

use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Mutex, OnceLock};

use super::{LARGE, RANGE, UNIT, holds};

pub(crate) mod look;

/// A piece some view begins inside of: its number is not used.
const UNEVEN: u8 = 255;
/// The most triangles seven bits say.
const MOST: u8 = 128;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Off,
    On,
    /// `check`: and each number is compared with the header at the draw, and the triangles
    /// launched and left out are counted on the card.
    Check,
}

/// On an RX 5000 by itself: no triangle was lost there in any group looked at, and the mesh draws are
/// shorter. Of other cards without mesh shaders nothing is measured.
static SWITCH: larp_core::turns::Switch = larp_core::turns::Switch::by("LARP_MESH_FULLEST", || {
    // (Tests make no host for this.)
    !cfg!(test) && on_by_itself(crate::host::host().and_then(|h| h.caps.amd_generation))
});

fn on_by_itself(generation: Option<crate::amdgen::AmdGen>) -> bool {
    generation == Some(crate::amdgen::AmdGen::Rdna1)
}

/// `ever`: whether [`SWITCH`] is on at any time, asked only where the word is not its own.
fn mode_by(value: Option<&str>, ever: impl FnOnce() -> bool) -> Mode {
    match value.map(str::trim) {
        Some("check") => Mode::Check,
        _ if ever() => Mode::On,
        _ => Mode::Off,
    }
}

/// Whether an execution gathered now uses its mesh's number, where [`mode`] is not off.
#[inline]
pub(crate) fn used_now() -> bool {
    #[cfg(test)]
    match FOR_TEST.load(Relaxed) {
        0 => {}
        4 => return SWITCH.on(),
        _ => return true,
    }
    mode() == Mode::Check || SWITCH.on()
}

/// Tests: what [`used_now`] says from here on, with [`FOR_TEST`] at 4.
#[cfg(test)]
pub(crate) fn turn_for_test(on: bool) {
    SWITCH.set(on);
}

pub(crate) fn mode() -> Mode {
    #[cfg(test)]
    match FOR_TEST.load(Relaxed) {
        1 => return Mode::Off,
        2 | 4 => return Mode::On,
        3 => return Mode::Check,
        _ => {}
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = mode_by(std::env::var("LARP_MESH_FULLEST").ok().as_deref(), || SWITCH.ever());
        if mode != Mode::Off && crate::pipeline::mesh_records_on() {
            tracing::info!(?mode, turns = mode == Mode::On && SWITCH.takes_turns(), "mesh records: a draw's vertices by the mesh's fullest group (LARP_MESH_FULLEST)");
        }
        mode
    })
}

/// Tests: [`mode`] from now on: 1 off, 2 on, 3 `check`, 4 on by turns ([`turn_for_test`]), else as the switch says.
#[cfg(test)]
pub(crate) static FOR_TEST: AtomicU8 = AtomicU8::new(0);

/// The bytes of a slot.
type Slot = Box<[AtomicU8]>;
const BYTES: usize = (LARGE / UNIT) as usize;

/// By slot, each made at its first number (a megabyte the system gives as it is touched, for 256 of
/// geometry), and kept: a byte is reached with no lock.
static SLOTS: [OnceLock<Slot>; 1 << 10] = [const { OnceLock::new() }; 1 << 10];

/// (Zeros the system gives, touched as they are used.)
fn unknowns() -> Slot {
    let zeros = Box::into_raw(vec![0u8; BYTES].into_boxed_slice());
    // SAFETY: an atomic byte is a byte, of the same size and alignment.
    unsafe { Box::from_raw(zeros as *mut [AtomicU8]) }
}

fn place(address: u64) -> Option<(usize, usize)> {
    if !holds(address, 1) || !address.is_multiple_of(UNIT) {
        return None;
    }
    let into = address - RANGE[0].load(Relaxed);
    Some(((into / LARGE) as usize, (into % LARGE / UNIT) as usize))
}

/// The byte of the piece that begins at `address`, if one of its slot ever had a number.
#[inline]
fn byte(address: u64) -> Option<&'static AtomicU8> {
    let (slot, at) = place(address)?;
    SLOTS.get(slot)?.get()?.get(at)
}

/// The groups and triangles of a mesh whose header buffer of `len` bytes begins with `first`, if it
/// can be one: triangles are a word each behind the groups. Turns away nearly every other buffer.
fn sized(first: [u8; 8], len: usize) -> Option<(usize, usize)> {
    let [groups, triangles] = [0, 4].map(|at| u32::from_le_bytes([first[at], first[at + 1], first[at + 2], first[at + 3]]) as usize);
    let groups = groups & 0x1_ffff;
    let fits = groups != 0
        && (groups..=groups * usize::from(MOST)).contains(&triangles)
        && len >= 12 + 16 * groups + 4 * triangles;
    fits.then_some((groups, triangles))
}

/// The most triangles of one of `groups`, if together they have `triangles`.
fn most_of(groups: &[u8], triangles: usize) -> Option<u8> {
    let (mut most, mut all) = (0, 0);
    for group in groups.as_chunks::<16>().0 {
        let count = (u32::from_le_bytes([group[0], group[1], group[2], group[3]]) >> 7 & 127) + 1;
        most = most.max(count);
        all += count as usize;
    }
    (all == triangles).then_some(most as u8)
}

/// The triangles of the fullest group of the mesh whose header buffer is the `len` bytes that `read`
/// reads from, and the header they were counted in: the first words, and the groups only where those
/// are a header's.
fn header_by(len: usize, mut read: impl FnMut(&mut [u8], usize) -> bool) -> Option<(u8, Vec<u8>)> {
    let mut first = [0; 8];
    if len < 28 || !read(&mut first, 0) {
        return None;
    }
    let (groups, triangles) = sized(first, len)?;
    let mut own = vec![0; 12 + 16 * groups];
    if !read(&mut own, 0) || own[..8] != first {
        return None;
    }
    Some((most_of(&own[12..], triangles)?, own))
}

/// Whether numbers are kept at all.
fn wanted() -> bool {
    mode() != Mode::Off && crate::pipeline::mesh_records_on()
}

/// The number of a piece whose bytes were just copied to `up`, upload memory of ours, from where
/// `read` reads. That memory is slow to read, so the header is read at its source; what was counted
/// is then written over the copy's, so that the card gets those very bytes whatever the title wrote
/// in between.
pub(super) fn fullest(up: &mut [u8], read: impl FnMut(&mut [u8], usize) -> bool) -> Option<u8> {
    if !wanted() {
        return None;
    }
    let (most, header) = header_by(up.len(), read)?;
    up[..header.len()].copy_from_slice(&header);
    Some(most)
}

/// The piece at `address`, just made, holds a mesh whose fullest group has `count` triangles. Under
/// the pieces' lock, with the copy of its bytes to the card.
pub(crate) fn known(address: u64, count: u8) {
    debug_assert!((1..=MOST).contains(&count));
    let Some((slot, at)) = place(address) else { return };
    let Some(slot) = SLOTS.get(slot) else { return };
    slot.get_or_init(unknowns)[at].store(count, Release);
    COUNTS[KNOWN].fetch_add(1, Relaxed);
}

/// The bytes of the piece at `address` are others from here on, or another's: under the pieces' lock,
/// before any new ones are on their way.
pub(super) fn unknown(address: u64) {
    end(address, 0);
}

/// The last numbers that ended, by the count of them at the time, and that count from 1. Written
/// under the pieces' lock.
static ENDED: [AtomicUsize; 256] = [const { AtomicUsize::new(0) }; 256];
static ENDS: AtomicU64 = AtomicU64::new(1);

/// The number of the piece at `address`, if it has one, is `now` from here on. Under the pieces' lock.
fn end(address: u64, now: u8) -> bool {
    let Some(b) = byte(address) else { return false };
    let was = b.load(Relaxed);
    if was == 0 || was == now {
        return false;
    }
    b.store(now, Release);
    let ends = ENDS.load(Relaxed);
    // (Release: who reads this place reads the count that came before it too, see `OfList::may_use`.)
    ENDED[ends as usize % ENDED.len()].store(std::ptr::from_ref(b) as usize, Release);
    ENDS.store(ends + 1, Release);
    true
}

/// The title makes a view of the buffer at `address` that begins `first` elements in.
#[inline]
pub(crate) fn viewed(address: u64, first: u64) {
    if first != 0 && byte(address).is_some_and(|b| b.load(Relaxed) != 0) {
        let _pieces = super::state();
        if end(address, UNEVEN) {
            COUNTS[INSIDE].fetch_add(1, Relaxed);
        }
    }
}

/// A number a draw uses: the fullest group's triangles, and the byte that says so.
#[derive(Clone, Copy)]
pub(crate) struct Number {
    byte: &'static AtomicU8,
    count: u8,
}

/// The number for the mesh whose header buffer begins at title address `address`.
#[inline]
pub(crate) fn number(address: u64) -> Option<Number> {
    let byte = byte(address)?;
    let count = byte.load(Acquire);
    (1..=MOST).contains(&count).then_some(Number { byte, count })
}

impl Number {
    /// The vertices to launch for a group of the mesh, or of up to 2^`copies` of it (7 at most), of
    /// `all` at most.
    #[inline]
    pub(crate) fn corners(self, copies: u32, all: u32) -> u32 {
        (3 * u32::from(self.count) << copies).min(all)
    }
}

/// A number a list used: the word in the list's upload memory that says an execution's vertices to
/// the card, and what it says without the number.
pub(crate) struct Used {
    pub(crate) number: Number,
    pub(crate) word: *mut u32,
    pub(crate) all: u32,
}
// SAFETY: the word is the list's own upload memory, touched by whoever records or submits the list.
unsafe impl Send for Used {}

/// The numbers a list used.
#[derive(Default)]
pub(crate) struct OfList {
    /// [`ENDS`] before its first look at a number (0: it took none).
    since: AtomicU64,
    used: Mutex<Vec<Used>>,
    /// A bit for each byte it used, by [`bit`].
    bits: [AtomicU64; 8],
}

/// Which bit of [`OfList::bits`] a byte has.
fn bit(byte: usize) -> (usize, u64) {
    let at = byte ^ byte >> 9;
    (at / 64 % 8, 1 << (at % 64))
}

impl OfList {
    /// [`number`], for an execution of this list.
    #[inline]
    pub(crate) fn number(&self, address: u64) -> Option<Number> {
        if self.since.load(Relaxed) == 0 {
            self.since.store(ENDS.load(Acquire), Relaxed);
        }
        number(address)
    }

    /// A batch of the list rests on `used`, which are moved out.
    pub(crate) fn add(&self, used: &mut Vec<Used>) {
        if used.is_empty() {
            return;
        }
        for u in used.iter() {
            let (word, bit) = bit(std::ptr::from_ref(u.number.byte) as usize);
            // (The one thread that records the list.)
            self.bits[word].store(self.bits[word].load(Relaxed) | bit, Relaxed);
        }
        self.used.lock().unwrap_or_else(|e| e.into_inner()).append(used);
    }

    /// The list's upload memory goes, or it is recorded anew.
    pub(crate) fn clear(&self) {
        if self.since.swap(0, Relaxed) != 0 {
            self.used.lock().unwrap_or_else(|e| e.into_inner()).clear();
            self.bits.iter().for_each(|b| b.store(0, Relaxed));
        }
    }

    /// Before the list goes to the card, with the pieces' copies that run ahead of it taken:
    /// executions whose number is no longer their mesh's launch the full count.
    pub(crate) fn settle(&self) {
        let since = self.since.load(Relaxed);
        if since == 0 {
            return;
        }
        let ends = ENDS.load(Acquire);
        if ends == since || !self.may_use(since, ends) {
            return;
        }
        COUNTS[WALKED].fetch_add(1, Relaxed);
        let changed = settle(&self.used.lock().unwrap_or_else(|e| e.into_inner()));
        COUNTS[CHANGED].fetch_add(changed, Relaxed);
    }

    /// Whether the list may have used one of the numbers that ended from `since` to `ends`.
    fn may_use(&self, since: u64, ends: u64) -> bool {
        let kept = ENDED.len() as u64;
        ends - since >= kept
            || (since..ends).any(|n| {
                let (word, bit) = bit(ENDED[n as usize % ENDED.len()].load(Relaxed));
                self.bits[word].load(Relaxed) & bit != 0
            })
            // (Written over while they were read: place n + 256 is written with the count at n + 256.)
            || {
                std::sync::atomic::fence(Acquire);
                ENDS.load(Relaxed) - since >= kept
            }
    }
}

/// Sets those of `used` whose number changed back to the full count: how many.
fn settle(used: &[Used]) -> u64 {
    let mut changed = 0;
    for u in used {
        if u.number.byte.load(Acquire) != u.number.count {
            // SAFETY: a mapped word the list holds until it is reset. (A run of the list the card still
            // is at may read either: both launch every live triangle of what it draws.)
            unsafe { u.word.write_volatile(u.all) };
            changed += 1;
        }
    }
    changed
}

/// Counts since the last line: numbers noted; pieces viewed from inside; executions with a number and
/// without; those set back at a submission; with `check`, headers another than their number; lists
/// whose numbers were gone through at a submission; executions in full because their table is not one
/// filled for the draw; with `check`, executions in full because their constant is none of the title's
/// ways, those by a list of groups, and those with copies.
static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];
const OTHER_WAY: usize = 8;
const BY_LIST: usize = 9;
const COPIES: usize = 10;
const WALKED: usize = 6;
const LASTING: usize = 7;
const KNOWN: usize = 0;
const INSIDE: usize = 1;
const WITH: usize = 2;
const WITHOUT: usize = 3;
const CHANGED: usize = 4;
const WRONG: usize = 5;
/// With `check`, on the card: triangles launched, and those left out.
static LAUNCHED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// With `check`, on the card: live triangles past what was launched (none may be), and groups looked at.
static LOOKED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// A batch had `with` executions with a number and `without`.
pub(crate) fn batch(with: usize, without: usize) {
    COUNTS[WITH].fetch_add(with as u64, Relaxed);
    COUNTS[WITHOUT].fetch_add(without as u64, Relaxed);
}

/// An execution is launched in full because its table is one of the title's lasting ones, or one
/// nothing described. (Expected of few, so counted one by one.)
#[cold]
pub(crate) fn lasting_table() {
    COUNTS[LASTING].fetch_add(1, Relaxed);
}

/// How an execution's program takes its groups, by its constant and the `copies` that says
/// (`crate::pipeline::fullest::copies`). Counted with `check` alone: they are many.
#[inline]
pub(crate) fn way(constant: u32, copies: Option<u32>) {
    if mode() == Mode::Check {
        let which = match copies {
            None => OTHER_WAY,
            Some(0) if constant >> 28 == 0 => return,
            Some(0) => BY_LIST,
            Some(_) => COPIES,
        };
        COUNTS[which].fetch_add(1, Relaxed);
    }
}

/// With `check`: what a list's clamps counted.
pub(crate) fn launched(with: u32, left_out: u32) {
    LAUNCHED[0].fetch_add(u64::from(with), Relaxed);
    LAUNCHED[1].fetch_add(u64::from(left_out), Relaxed);
}

/// With `check`: what a list's looks at its records found ([`look`]).
pub(crate) fn looked(lost: u32, groups: u32) {
    if lost != 0 {
        tracing::error!(
            lost,
            "mesh records: triangles that would be seen lie past what is launched (LARP_MESH_FULLEST=check)"
        );
    }
    LOOKED[0].fetch_add(u64::from(lost), Relaxed);
    LOOKED[1].fetch_add(u64::from(groups), Relaxed);
}

/// Tests: [`LOOKED`] since the last call.
#[cfg(test)]
pub(crate) fn looked_for_test() -> [u64; 2] {
    LOOKED.each_ref().map(|c| c.swap(0, Relaxed))
}

/// With `check`: the header at `address` as it is in the title's memory says the same as `number`.
pub(crate) fn check(address: u64, number: Number) {
    // (A piece gone since says nothing: the submission looks at the byte again.)
    let Some(at) = super::source(address, super::Reader::Header, true) else { return };
    let mut whole = true;
    let says = header_by(at.room(), |to, from| {
        whole = at.read_at(from, to);
        whole
    })
    .map(|(most, _)| most);
    if !whole {
        return;
    }
    if says != Some(number.count) && number.byte.load(Acquire) == number.count {
        if COUNTS[WRONG].fetch_add(1, Relaxed) < 16 {
            tracing::error!(
                address = format_args!("{address:#x}"),
                used = number.count,
                ?says,
                "mesh records: a mesh's fullest group is another than was noted (LARP_MESH_FULLEST=check)"
            );
        }
    }
}

/// Tests: the executions set back at submissions since the last call.
#[cfg(test)]
pub(crate) fn taken_for_test() -> u64 {
    COUNTS[CHANGED].swap(0, Relaxed)
}

/// The line of a window of `frames` frames.
pub(crate) fn window(frames: f64) {
    if !wanted() {
        return;
    }
    let [known, inside, with, without, changed, wrong, walked, lasting, other_way, by_list, copies] = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
    let frames = frames.max(1.0);
    tracing::info!(
        "mesh records: executions a frame drawn up to their mesh's fullest group {:.0}, in full {:.0} (of them {:.0} for a \
         table not filled for the draw); set back at the \
         submission {changed}, in {walked} lists looked through; meshes noted {known}, viewed from inside {inside} (LARP_MESH_FULLEST)",
        with as f64 / frames,
        without as f64 / frames,
        lasting as f64 / frames,
    );
    if mode() == Mode::Check {
        let [now, left] = LAUNCHED.each_ref().map(|c| c.swap(0, Relaxed) as f64);
        let [lost, groups] = LOOKED.each_ref().map(|c| c.swap(0, Relaxed));
        tracing::info!(
            "mesh records: triangles launched a frame {:.0}, left out {:.0} ({:.1} % of all); numbers that are not their \
             header's {wrong}; executions a frame by a list of groups {:.0}, with packed copies {:.0}, in full for another \
             constant {:.0}; groups looked at on the card {:.0} a frame, triangles lost {lost} (LARP_MESH_FULLEST=check)",
            now / frames,
            left / frames,
            100.0 * left / (now + left).max(1.0),
            by_list as f64 / frames,
            copies as f64 / frames,
            other_way as f64 / frames,
            groups as f64 / frames,
        );
    }
}

#[cfg(test)]
pub(crate) mod tests {
    /// ns a submission of a list that used `LARP_BENCH_ENTRIES` numbers (90): every number compared,
    /// none ended since its first, and 20 of other lists ended.
    #[test]
    #[ignore = "a bench: run alone"]
    fn benchmark_a_submission() {
        let entries = std::env::var("LARP_BENCH_ENTRIES").ok().and_then(|n| n.parse().ok()).unwrap_or(90usize);
        // (A byte a mesh, as far apart as pieces are, so that a look at each is a line of its own.)
        let bytes: &[AtomicU8] = Box::leak((0..1 << 22).map(|_| AtomicU8::new(9)).collect::<Box<[_]>>());
        let mut words = vec![27u32; entries];
        let at = words.as_mut_ptr();
        let place = |k: usize| k * 40_503 % bytes.len();
        let lists: Vec<OfList> = (0..55)
            .map(|l| {
                let list = OfList::default();
                // SAFETY: words of a vector that outlives the lists.
                let of = |k: usize| unsafe { Used { number: Number { byte: &bytes[place(l * entries + k)], count: 9 }, word: at.add(k), all: 384 } };
                list.add(&mut (0..entries).map(of).collect());
                list
            })
            .collect();
        let first = ENDS.load(Relaxed);
        let time = |what: &str, since: u64, all: bool| {
            lists.iter().for_each(|l| l.since.store(since, Relaxed));
            let mut took: Vec<u64> = (0..2000)
                .map(|_| {
                    let started = std::time::Instant::now();
                    for list in &lists {
                        if all { std::hint::black_box(settle(&list.used.lock().unwrap())); } else { list.settle() }
                    }
                    started.elapsed().as_nanos() as u64 / lists.len() as u64
                })
                .collect();
            took.sort_unstable();
            println!("{what}: {} ns a submission (10 %), {} (median), {entries} numbers a list", took[200], took[1000]);
        };
        time("every number compared", first, true);
        time("none ended", first, false);
        for k in 0..20 {
            ENDED[(first + k) as usize % ENDED.len()].store(std::ptr::from_ref(&bytes[place(55 * entries + k as usize)]) as usize, Release);
        }
        ENDS.store(first + 20, Release);
        time("20 others ended", first, false);
        std::hint::black_box(&words);
    }

    use super::*;

    /// A header buffer of groups with these triangles.
    pub(crate) fn header(groups: &[u32]) -> Vec<u8> {
        let all: u32 = groups.iter().sum();
        let mut words = vec![groups.len() as u32, all, 0];
        let mut first = 0;
        for &n in groups {
            assert!((1..=128).contains(&n));
            words.extend([63 | (n - 1) << 7 | (first >> 16) << 15, first << 16, 0, 0]);
            first += n;
        }
        words.extend((0..all).map(|n| n * 0x4081 & 0x1f_ffff));
        // (The vertices' numbers behind them.)
        words.extend(0..all);
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn fullest(bytes: &[u8]) -> Option<u8> {
        header_by(bytes.len(), |to, at| {
            to.copy_from_slice(&bytes[at..at + to.len()]);
            true
        })
        .map(|(most, header)| {
            assert_eq!(header, bytes[..header.len()], "what was counted");
            most
        })
    }

    pub(crate) fn random(seed: &mut u64) -> u32 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 16) as u32
    }

    #[test]
    fn the_fullest_group_is_read_and_128_is_stored_as_127() {
        assert_eq!(fullest(&header(&[128])), Some(128));
        assert_eq!(fullest(&header(&[1])), Some(1));
        assert_eq!(fullest(&header(&[3, 77, 76])), Some(77));
        let mut seed = 0x1234_5678_9abc_def1;
        for _ in 0..500 {
            let groups: Vec<u32> = (0..1 + random(&mut seed) % 90).map(|_| 1 + random(&mut seed) % 128).collect();
            let bytes = header(&groups);
            let most = *groups.iter().max().unwrap();
            assert_eq!(fullest(&bytes), Some(most as u8));
            // No group of it has more.
            let of = Number { byte: Box::leak(Box::new(AtomicU8::new(most as u8))), count: most as u8 };
            let corners = of.corners(0, 384);
            assert!(groups.iter().all(|&n| corners >= 3 * n) && corners <= 384);
            assert_eq!(corners, 3 * most);
            for copies in 1..8 {
                assert_eq!(of.corners(copies, 384), 3 * (most << copies).min(128));
            }
        }
    }

    #[test]
    fn what_is_no_header_has_no_number() {
        let good = header(&[5, 9, 2]);
        assert_eq!(fullest(&[]), None);
        assert_eq!(fullest(&good[..40]), None, "cut");
        // No groups at all.
        assert_eq!(fullest(&[0; 256]), None);
        // A group's count that does not add up; more triangles than groups can have.
        for at in [4, 13] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert_eq!(fullest(&bad), None, "byte {at}");
        }
        assert_eq!(fullest(&[1.0f32, 2.0, 3.0, 4.0].map(f32::to_le_bytes).concat().repeat(32)), None, "vertices");
    }

    #[test]
    fn the_switch() {
        for value in [None, Some("0"), Some("1"), Some("turns")] {
            assert_eq!([true, false].map(|ever| mode_by(value, || ever)), [Mode::On, Mode::Off], "the switch says");
        }
        assert_eq!(mode_by(Some(" check"), || unreachable!()), Mode::Check);
        use crate::amdgen::AmdGen;
        assert!(on_by_itself(Some(AmdGen::Rdna1)) && !on_by_itself(Some(AmdGen::Rdna2)) && !on_by_itself(None));
    }

    #[test]
    fn a_number_that_changed_gives_the_full_count_at_the_submission() {
        let byte: &AtomicU8 = Box::leak(Box::new(AtomicU8::new(40)));
        let number = Number { byte, count: 40 };
        let mut words = [120u32, 120];
        let used = |word: *mut u32| Used { number, word, all: 384 };
        let at = words.as_mut_ptr();
        // SAFETY: two words of an array that outlives them.
        let list = unsafe { [used(at), used(at.add(1))] };
        assert_eq!(settle(&list), 0);
        assert_eq!(words, [120, 120]);
        // Released, or the same place another mesh's.
        for now in [0, 41, 39, UNEVEN] {
            words = [120, 120];
            byte.store(now, Relaxed);
            assert_eq!(settle(&list), 2);
            assert_eq!(words, [384, 384], "{now}");
        }
        // Made again with the same fullest group: what was used holds.
        words = [120, 120];
        byte.store(40, Relaxed);
        assert_eq!(settle(&list), 0);
        assert_eq!(words, [120, 120]);
    }

    /// A list looks through what it used only where a number that ended since may be one of its own,
    /// and never misses one that is; `since` and `ends` as far apart as they can be.
    #[test]
    fn a_list_finds_every_number_of_its_own_that_ended() {
        let bytes: &[AtomicU8] = Box::leak((0..4096).map(|_| AtomicU8::new(9)).collect::<Box<[_]>>());
        let list = OfList::default();
        list.since.store(1, Relaxed);
        let mut words = [27u32; 90];
        let at = words.as_mut_ptr();
        // SAFETY: words of an array that outlives the list's use of them.
        let of = |k: usize| unsafe { Used { number: Number { byte: &bytes[k * 41], count: 9 }, word: at.add(k), all: 384 } };
        list.add(&mut (0..90).map(of).collect());
        let hits = |k: usize| {
            let (word, bit) = bit(std::ptr::from_ref(&bytes[k]) as usize);
            list.bits[word].load(Relaxed) & bit != 0
        };
        assert!((0..90).all(|k| hits(k * 41)));
        let others = (0..4096).filter(|k| k % 41 != 0).filter(|&k| hits(k)).count();
        assert!(others < 4096 / 4, "{others} of 4,006 others");
        // More ended than are kept: it looks.
        assert!(list.may_use(1, 1 + ENDED.len() as u64));
        list.clear();
        assert!(list.used.lock().unwrap().is_empty() && list.bits.iter().all(|b| b.load(Relaxed) == 0));
    }
}

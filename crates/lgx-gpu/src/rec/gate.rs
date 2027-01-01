//! Memory waits, bottom-of-pipe writes and list cuts.
//!
//! A title wait on a memory word cuts the command buffer (the card's own waits on memory are not offered by Vulkan): the list recorded so
//! far is closed and kept as a segment, a new host list is taken from the same allocator, and the wait becomes a gate
//! in front of the new one. A wait before any work in the host list is put in front of it without a cut. The gates
//! are served at submission ([`crate::sub`]): by a host queue `Wait` on the submission that writes the word, at once
//! if the word already holds the value, or by holding the queue until it does. After a cut every host binding of the
//! list is stale, so all of it is sent again ([`ListState::record_into`]).
//!
//! A title write (`write32`) is a `vkCmdUpdateBuffer` at the word's title address (after the list's earlier work)
//! plus a [`Mark`] registered at submission, so a gate on the word knows its writer. A word the card has no view of,
//! or one whose CPU pages are not the card's (a split view), is also stored by the completion thread once the
//! submission is done (a landing).
//! With named barriers (`LGX_NAMED_BARRIERS=2`) every such word is stored that way, and one that waits have named ends the
//! host list, so that a queue waiting for it goes behind the work before the write alone ([`end_at_write`]); not where the
//! title's queues are one queue of the card ([`crate::sub::in_one_order`]).
//!
//! Title slots, from the title's code (newer layout, which the title uses):
//! - `+0x250`, wait on a 64-bit word: 0x142484AD0 (graphics context) and 0x14248FF40 (a second context) end in
//!   `(*(vt + 592))(list, addr, 7, value, flags)` with flags 1 and 0; the value is the frame counter
//!   `dword_14A9437AC` (callers 0x140035D60, 0x14034F940), the address a record's +0x50 (0x144E39E60, 0x145207F10).
//!   Older slot 72 (0x240), A4's offset for it is right.
//! - `+0x248`, wait on a 32-bit word: no call site; served with the same argument shape.
//! - `+0x238`, write a 32-bit word: 0x144ED4670 (context flush) and 0x14248FFD0 call `(*(vt + 568))(list, addr,
//!   value, 0, 0)`. Older slot 69 (0x228).
//! - `+0x240` (older slot 70, 0x230), A4's 64-bit write: its callers (0x1406C6630, and 0x142482AE0 for a timestamp
//!   pool) pass value 0 and flags 1 into a per-index array: a timestamp ([`super::query::write64`]). Flags 0, a plain
//!   64-bit store, is [`write64`] (no such caller seen).
//!
//! The compare is `D3D12_COMPARISON_FUNC`: the title passes 7 for a counter wait, `GREATER_EQUAL`.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::state::ListState;
use super::{AllocState, open_host_list};
use crate::counters::{Counter, bump};
use crate::obj::list::{allocator_of, state};
use crate::obj::{This, once};

/// The compare of a gate (`D3D12_COMPARISON_FUNC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Never,
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}

impl Cmp {
    /// The title's compare word; 0 and anything unknown pass at once (logged once).
    pub fn of(word: u32) -> Cmp {
        match word {
            1 => Cmp::Never,
            2 => Cmp::Less,
            3 => Cmp::Equal,
            4 => Cmp::LessEqual,
            5 => Cmp::Greater,
            6 => Cmp::NotEqual,
            7 => Cmp::GreaterEqual,
            8 => Cmp::Always,
            _ => {
                once!(warn, word, "lgx: a memory wait with an unknown compare passes at once");
                Cmp::Always
            }
        }
    }

    /// Whether `now` (the word) against `value` (the title's reference) passes.
    pub fn passes(self, now: u64, value: u64) -> bool {
        match self {
            Cmp::Never => false,
            Cmp::Less => now < value,
            Cmp::Equal => now == value,
            Cmp::LessEqual => now <= value,
            Cmp::Greater => now > value,
            Cmp::NotEqual => now != value,
            Cmp::GreaterEqual => now >= value,
            Cmp::Always => true,
        }
    }
}

/// A wait on a title memory word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gate {
    /// The title address of the word.
    pub va: u64,
    pub cmp: Cmp,
    pub value: u64,
    /// A 64-bit word (else 32).
    pub wide: bool,
}

impl Gate {
    /// Whether `now` passes.
    pub fn passes(&self, now: u64) -> bool {
        let mask = if self.wide { u64::MAX } else { u64::from(u32::MAX) };
        self.cmp.passes(now & mask, self.value & mask)
    }

    /// The word as the CPU sees it now; `None` for a null address.
    pub fn read(&self) -> Option<u64> {
        if self.va == 0 {
            return None;
        }
        // SAFETY: the title's own word, which it asked the card to wait on: mapped while the title waits on it.
        // Read atomically, as the card or another thread may store it now.
        unsafe {
            Some(if self.wide {
                (*(self.va as *const AtomicU64)).load(Ordering::Acquire)
            } else {
                u64::from((*(self.va as *const AtomicU32)).load(Ordering::Acquire))
            })
        }
    }

    /// Whether the word passes now (a null address passes, logged once).
    pub fn met(&self) -> bool {
        match self.read() {
            Some(now) => self.passes(now),
            None => {
                once!(warn, "lgx: a memory wait on address 0 passes at once");
                true
            }
        }
    }
}

/// A title write to a memory word, recorded in a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub va: u64,
    pub value: u64,
    pub wide: bool,
    /// The completion thread stores the value, once its submission is done: no window holds the word, its CPU view does
    /// not see the card, or the card does not write it at all ([`late`]).
    pub land: bool,
}

/// A closed host list, the gates served before it runs and the title writes made once it has run.
#[derive(Clone)]
pub struct Segment {
    pub list: ash::vk::CommandBuffer,
    pub gates: Vec<Gate>,
    pub marks: Vec<Mark>,
    /// It ends at a write another queue may wait for: the submission is split behind it ([`end_at_write`]).
    pub ends: bool,
}

/// Cuts `s` before `gate`: the host list so far is closed and kept, a new one opens on `alloc` with the gate in
/// front, and the state is rebaselined. A wait before any work in the host list is put in front of it without a cut.
/// Whether a cut was made.
pub fn wait(s: &mut ListState, alloc: &AllocState, gate: Gate) -> bool {
    if !s.work || s.recording().is_none() {
        s.gates.push(gate);
        return false;
    }
    cut(s, alloc, gate);
    true
}

/// The cut itself (no check for work).
pub fn cut(s: &mut ListState, alloc: &AllocState, gate: Gate) {
    split(s, alloc, false);
    s.gates.push(gate);
}

/// Closes and keeps the host list so far, and opens a new one.
fn split(s: &mut ListState, alloc: &AllocState, ends: bool) {
    if let Some(old) = s.take_recording() {
        if super::close_host_list(old) {
            s.segs.push(Segment { list: old, gates: std::mem::take(&mut s.gates), marks: std::mem::take(&mut s.marks), ends });
        } else {
            s.broken = true;
        }
    }
    let new = open_host_list(s.kind, alloc);
    s.broken |= new.is_none() && alloc.records();
    s.record_into(new);
    // (Other lists may run between the two parts.)
    s.stream.turn = 0;
    s.work = false;
    s.stats.cuts += 1;
    bump(Counter::Cuts);
}

/// The 8-byte words the title's waits have named. It keeps words for the purpose and uses them every frame.
static WAITED: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

/// Whether a wait has named the word at `va`.
fn waited(va: u64) -> bool {
    WAITED.lock().unwrap_or_else(|e| e.into_inner()).contains(&(va & !7))
}

/// `mark`, stored when its submission is done, into a word that queues wait for. On the console such a queue goes on once
/// the work before the write has run, while the work after it runs too. So the host list ends here and is sent as a part
/// with a point of its own: the waiting queue goes behind that, and not behind what this list has further on. With nothing
/// recorded since a part that ended so, the write joins that part.
fn end_at_write(s: &mut ListState, alloc: &AllocState, mark: Mark) {
    if !s.work && s.gates.is_empty() && let Some(last) = s.segs.last_mut().filter(|l| l.ends) {
        last.marks.push(mark);
        return;
    }
    s.marks.push(mark);
    if s.recording().is_none() {
        s.work = true;
        return;
    }
    split(s, alloc, true);
}

fn gate_of(va: u64, cmp: u32, value: u64, wide: bool) -> Gate {
    Gate { va, cmp: Cmp::of(cmp), value, wide }
}

fn title_wait(this: This, gate: Gate) {
    if gate.va != 0 {
        WAITED.lock().unwrap_or_else(|e| e.into_inner()).insert(gate.va & !7);
    }
    let s = state(this);
    s.stats.calls += 1;
    s.stats.gates += 1;
    wait(s, allocator_of(this), gate);
}

/// +0x248 newer (older slot 71, 0x238): wait until the 32-bit word at `va` compares true with `value`.
pub(crate) extern "system" fn wait32(this: This, va: u64, cmp: u32, value: u32, _flags: u32) {
    title_wait(this, gate_of(va, cmp, u64::from(value), false));
}

/// +0x250 newer (older slot 72, 0x240): the 64-bit form; the title's counter waits.
pub(crate) extern "system" fn wait64(this: This, va: u64, cmp: u32, value: u64, _flags: u32) {
    title_wait(this, gate_of(va, cmp, value, true));
}

/// Whether the title's CPU sees the card's writes at `va`: the card writes the title's own pages (imported RAM, or
/// ReBAR memory both share), unless it was shown card memory there. `None`: the card has no view there.
fn cpu_sees(va: u64) -> Option<bool> {
    match crate::mem::title().resolve(va)? {
        None | Some(lgx_vk::mem::Placement::Host) => Some(!crate::mem::fed(va) && !super::device().is_some_and(|h| h.memory.on_card(va))),
        Some(_) => Some(false),
    }
}

/// Whether the card writes the word at `va` where the title's CPU reads it.
pub(super) fn in_place(va: u64) -> bool {
    #[cfg(test)]
    if super::pass::tests::stub().is_some() {
        return true;
    }
    cpu_sees(va) == Some(true)
}

/// Records a write of `words` at title address `va` once the list's earlier work is done: `fenced` between barriers of
/// its own, or behind those of [`ListState::outside_to_mark`].
pub(super) fn write_words(cb: ash::vk::CommandBuffer, va: u64, words: &[u32], fenced: bool) -> bool {
    use ash::vk;
    let (Some(d), Some((buf, off, room))) = (super::pass::card(), super::pass::card_buffer(va)) else { return false };
    if room < 4 * words.len() as u64 || !off.is_multiple_of(4) {
        return false;
    }
    if fenced {
        lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_COMMANDS, vk::AccessFlags2::MEMORY_WRITE, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE);
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    // SAFETY: a command buffer recorded by this thread; the range is inside the buffer.
    unsafe { d.cmd_update_buffer(cb, buf, off, &bytes) };
    if fenced {
        lgx_vk::submit::barrier(d, cb, vk::PipelineStageFlags2::ALL_TRANSFER, vk::AccessFlags2::TRANSFER_WRITE, vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST, vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE);
    }
    true
}

/// Whether title words are stored by the completion thread alone, when their submission is done. A word the card writes
/// stands behind all work before it and has to reach the CPU: the open pass ends, and a barrier for all memory empties the
/// card's L2 cache. No reader can tell the difference: a queue waits for the submission, not for the word
/// (`HostQueues::serve`), and that submission ends at the write ([`end_at_write`]); the title's CPU reads its words without a fence, at any later time. (Where the title's
/// barriers name memory each submission ends with the barrier that shows the CPU everything.)
fn late() -> bool {
    super::named::level() >= 2
}

/// A title write of `value` to `va` on list `this`.
fn title_write(this: This, va: u64, value: u64, wide: bool) {
    write_in(state(this), allocator_of(this), va, value, wide);
}

fn write_in(s: &mut ListState, alloc: &AllocState, va: u64, value: u64, wide: bool) {
    s.stats.calls += 1;
    if va == 0 {
        once!(warn, "lgx: a memory write to address 0 is dropped");
        return;
    }
    if late() && (in_place(va) || crate::mem::fed(va)) {
        s.stats.writes += 1;
        let mark = Mark { va, value, wide, land: true };
        // (On the card's one queue a waiting list comes behind all of this one, wherever it ends: a cut would gain nothing.)
        if waited(va) && !crate::sub::in_one_order() {
            return end_at_write(s, alloc, mark);
        }
        // (Work, so that a wait after it cuts the list: another queue may need this word before it brings that one.)
        s.work = true;
        s.marks.push(mark);
        return;
    }
    s.close_records();
    let words = [value as u32, (value >> 32) as u32];
    let words = if wide { &words[..] } else { &words[..1] };
    let narrow = s.drawing.narrow;
    let cb = if narrow { s.outside_to_mark(super::scope::Place::bytes(va, 4 * words.len() as u64, true)) } else { s.outside() };
    let land = match (cpu_sees(va), cb) {
        (Some(sees), Some(cb)) if write_words(cb, va, words, !narrow) => {
            s.stats.host_calls += 1;
            s.work = true;
            !sees
        }
        _ => true,
    };
    if land {
        once!(info, "lgx: a memory write the card cannot reach in place is stored at completion (landing)");
    }
    s.stats.writes += 1;
    s.marks.push(Mark { va, value, wide, land });
}

/// +0x240 newer (older slot 70, 0x230) with flags 0: write the 64-bit `value` at `va` once the list's earlier work is
/// done (entered through [`super::query::write64`]).
pub(crate) fn write64(this: This, va: u64, value: u64, _flush: u32) {
    title_write(this, va, value, true);
}

/// +0x238 newer (older slot 69, 0x228): write the 32-bit `value` at `va` once the list's earlier work is done.
pub(crate) extern "system" fn write32(this: This, va: u64, value: u32, _flush: u32, _flags: u32) {
    title_write(this, va, u64::from(value), false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_follow_d3d12() {
        assert!(Cmp::of(7).passes(5, 5) && Cmp::of(7).passes(6, 5) && !Cmp::of(7).passes(4, 5));
        assert!(Cmp::of(3).passes(2, 2) && !Cmp::of(3).passes(3, 2));
        assert!(!Cmp::of(1).passes(0, 0) && Cmp::of(8).passes(0, 1));
        assert_eq!(Cmp::of(0), Cmp::Always);
        assert_eq!(Cmp::of(42), Cmp::Always);
    }

    #[test]
    fn a_gate_reads_its_word() {
        let word = AtomicU64::new(0x1_0000_0003);
        let g = Gate { va: (&raw const word) as u64, cmp: Cmp::GreaterEqual, value: 3, wide: false };
        assert!(g.met(), "a 32-bit gate sees the low word");
        let wide = Gate { wide: true, value: 0x1_0000_0004, ..g };
        assert!(!wide.met());
        word.store(0x1_0000_0004, Ordering::Release);
        assert!(wide.met());
        assert!(Gate { va: 0, ..g }.met(), "a null address passes");
    }

    /// A title word costs the card nothing where the completion thread stores it: the pass stays open.
    #[test]
    fn a_late_word_records_nothing() {
        use super::super::{named, pass::tests::calls};
        let mut s = ListState::new(crate::sub::DIRECT);
        s.record_into(Some(ash::vk::Handle::from_raw(1)));
        let alloc = AllocState::new(crate::sub::DIRECT);
        let got = calls(|| named::at_level(2, || write_in(&mut s, &alloc, 0x1000, 7, true)));
        assert_eq!((got.len(), s.work), (0, true), "a wait after it cuts the list");
        assert_eq!(s.marks, [Mark { va: 0x1000, value: 7, wide: true, land: true }]);
    }

    /// A second word written with nothing between belongs to the part the first one ended; behind other work it does not.
    #[test]
    fn a_waited_word_joins_the_part_that_ended() {
        let alloc = AllocState::new(crate::sub::DIRECT);
        let mut s = ListState::new(crate::sub::DIRECT);
        let mark = |va| Mark { va, value: 1, wide: true, land: true };
        s.segs.push(Segment { list: ash::vk::Handle::from_raw(1), gates: Vec::new(), marks: vec![mark(8)], ends: true });
        end_at_write(&mut s, &alloc, mark(16));
        assert_eq!((s.segs[0].marks.len(), s.marks.len(), s.work), (2, 0, false));
        s.work = true;
        end_at_write(&mut s, &alloc, mark(24));
        assert_eq!((s.segs[0].marks.len(), s.marks.len()), (2, 1));
    }

    #[test]
    fn a_leading_wait_is_not_a_cut() {
        let alloc = AllocState::new(crate::sub::DIRECT);
        let mut s = ListState::new(crate::sub::DIRECT);
        let g = Gate { va: 8, cmp: Cmp::GreaterEqual, value: 1, wide: true };
        assert!(!wait(&mut s, &alloc, g), "no work recorded: a gate in front");
        s.work = true;
        // Without a host list there is nothing to cut: the gate goes in front too.
        assert!(!wait(&mut s, &alloc, g));
        assert_eq!((s.gates.len(), s.segs.len(), s.stats.cuts), (2, 0, 0));
    }
}

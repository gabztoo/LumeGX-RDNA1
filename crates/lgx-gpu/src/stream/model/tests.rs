//! Offline tests of the model.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Relaxed, SeqCst}};
use std::sync::{LazyLock, mpsc};
use std::time::Duration;

use super::super::handles::{handle_of, parts, shard_of};
use super::*;

#[derive(Debug, PartialEq, Eq)]
struct Tex(u64);

type Model = Streamed<Tex, u64>;

fn tex(n: u64) -> Option<Arc<Tex>> {
    Some(Arc::new(Tex(n)))
}

fn range(kind: Kind, first: u32, size: u64, n: u64) -> Range {
    Range { kind, texinfo: 0x1000 + n as usize * 0x40, class: 0, desc: [0; 14], first, size, levels: 4, slices: 1, shifted: false }
}

fn count(m: &Model, kind: Premise) -> u64 {
    m.premises()[kind as usize]
}

/// The reads still open, and the changes the handle holds.
fn open(m: &Model, handle: u64) -> Option<(u32, usize)> {
    let mut slots = locked(m.handles.shard(handle));
    slots.get(handle).ok().map(|r| (r.changes.iter().map(|c| c.open).sum(), r.changes.len()))
}

fn write(into: &Destination) {
    if let Destination::Buffer(h) = into {
        // SAFETY: the hold's bytes, which this request alone writes.
        unsafe { std::ptr::write_bytes(h.at(), 0x5A, h.len()) };
    }
}

/// A storage worker's part: write, land, and (when the bytes are handed out) stage every level as piece (level, 0).
fn land(m: &Model, into: Destination, ok: bool) {
    write(&into);
    if let Some(l) = m.landed(into, ok) {
        assert!(l.bytes().iter().all(|&b| b == 0x5A));
        let (from, to) = l.new;
        let name = l.texture.0;
        m.detiled(l, (from..to).map(|level| (level, 0)), Some(name));
    }
}

fn names(ops: &[Op<Tex, u64>]) -> Vec<String> {
    ops.iter()
        .map(|op| match op {
            Op::Upload { into, upload } => format!("U{}:{upload}", into.0),
            Op::Copy { from, into, range } => {
                let pieces: Vec<_> = range.levels.clone().flat_map(|level| (0..range.slices).map(move |slice| (level, slice))).collect();
                format!("C{}>{}{pieces:?}", from.0, into.0)
            }
            Op::Shows { first, texture, .. } => format!("S{}@{first}", texture.0),
        })
        .collect()
}

fn within<R: Send + 'static>(limit: Duration, f: impl FnOnce() -> R + Send + 'static) -> R {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(limit).expect("finished in time (no deadlock)")
}

#[test]
fn a_read_completes_its_change_when_its_bytes_land() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::Whole, 0, 3 << 12, 2), tex(1));
    let at = m.read_into(h, 0, 3 << 12) as usize;
    m.issued(h);
    assert_eq!(open(&m, h), Some((1, 1)));
    let pieces: Vec<Destination> = (0..3).map(|i| m.destination(at + (i << 12), 1 << 12)).collect();
    assert!(pieces.iter().all(|d| matches!(d, Destination::Buffer(_))));
    let mut pieces = pieces.into_iter();
    for d in pieces.by_ref().take(2) {
        land(&m, d, true);
        assert!(m.reads_pending(h), "a byte still to land");
    }
    land(&m, pieces.next().expect("the third piece"), true);
    assert!(!m.reads_pending(h));
    assert_eq!(open(&m, h), Some((0, 0)), "issued, landed and detiled: complete");
    assert_eq!(m.buffered(), 0);
    assert_eq!(names(&m.take()), ["U1:1", "S1@0"]);
    assert_eq!(m.shown(h), Some((0, Arc::new(Tex(1)))));
    m.release(h);
    assert_eq!(m.premises(), [0; 7]);
}

#[test]
fn an_unshown_handle_says_what_its_change_waits_on() {
    let m = Model::default();
    let why = |h| m.unshown_why(h);
    let none = m.hand_out(&range(Kind::Whole, 0, 1 << 16, 1), None);
    assert_eq!(why(none), Some(UnshownWhy::NoTexture));
    let h = m.hand_out(&range(Kind::Whole, 0, 2 << 16, 2), tex(1));
    assert_eq!(why(h), Some(UnshownWhy::NotIssued));
    let at = m.read_into(h, 0, 2 << 16) as usize;
    m.issued(h);
    assert_eq!(why(h), Some(UnshownWhy::NotLanded));
    land(&m, m.destination(at, 1 << 16), true);
    assert_eq!(why(h), Some(UnshownWhy::NotLanded), "a piece still to land");
    land(&m, m.destination(at + (1 << 16), 1 << 16), true);
    assert!(m.shown(h).is_some());
    assert_eq!(why(h), Some(UnshownWhy::Landed), "complete: the views' show is queued");
    m.release(h);
    m.release(none);
    assert_eq!(why(h), None, "released");
    assert!(matches!(m.unshown(&[h])[0], Unshown::Dead));
}

/// A release with reads pending: the buffer stays until its bytes land, then its change is gone and nothing is staged.
#[test]
fn a_buffer_of_a_released_handle_is_dropped_when_its_bytes_land() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::Whole, 0, 8192, 3), tex(1));
    let at = m.read_into(h, 0, 8192) as usize;
    let d = m.destination(at, 8192);
    m.release(h);
    assert_eq!(count(&m, Premise::Unlanded), 1, "released with a read still to land");
    assert_eq!(m.buffered(), 1, "kept until its bytes land");
    write(&d);
    assert!(m.landed(d, true).is_none(), "nothing to detile for a released handle");
    assert_eq!(m.buffered(), 0);
    assert!(m.take().is_empty());
}

#[test]
fn changes_complete_in_the_order_opened_and_keep_their_levels_by_a_card_copy() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::InPlace, 2, 1 << 16, 6), tex(1));
    let first = m.read_into(h, 0x4000, 0x1000) as usize;
    m.issued(h);
    m.set_levels(h, 1, tex(2));
    let grown = m.read_into(h, 0, 0x4000) as usize;
    m.issued(h);
    land(&m, m.destination(grown, 0x4000), true);
    assert_eq!(open(&m, h), Some((1, 2)), "the later change waits for the one before");
    assert_eq!(m.shown(h), None);
    land(&m, m.destination(first, 0x1000), true);
    assert_eq!(open(&m, h), Some((0, 0)));
    assert_eq!(m.shown(h), Some((1, Arc::new(Tex(2)))));
    m.set_levels(h, 3, tex(3));
    m.issued(h);
    m.set_levels(h, 3, tex(4));
    m.issued(h);
    assert_eq!(m.shown(h), Some((3, Arc::new(Tex(3)))), "a drop to the levels shown changes nothing");
    assert_eq!(m.premises(), [0; 7]);
}

/// Out-of-order landings, in-order completion, and the op FIFO: Upload < Copy < Shows across two changes.
#[test]
fn the_op_queue_is_in_open_order_whatever_order_the_bytes_land_in() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::InPlace, 2, 1 << 16, 6), tex(1));
    let first = m.read_into(h, 0x4000, 0x1000) as usize;
    m.issued(h);
    m.set_levels(h, 1, tex(2));
    let grown = m.read_into(h, 0, 0x4000) as usize;
    m.issued(h);
    land(&m, m.destination(grown, 0x4000), true);
    assert_eq!(names(&m.take()), ["U2:2"], "the later change's upload is queued as staged; nothing is shown yet");
    land(&m, m.destination(first, 0x1000), true);
    assert_eq!(names(&m.take()), ["U1:1", "S1@2", "C1>2[(2, 0), (3, 0)]", "S2@1"], "Shows of the first, then the copy of the kept levels and Shows of the second");
}

#[test]
fn three_changes_landing_last_first_complete_first_first() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::InPlace, 3, 1 << 16, 1), tex(1));
    let a = m.read_into(h, 0, 64) as usize;
    m.issued(h);
    m.set_levels(h, 2, tex(2));
    let b = m.read_into(h, 64, 64) as usize;
    m.issued(h);
    m.set_levels(h, 1, tex(3));
    let c = m.read_into(h, 128, 64) as usize;
    m.issued(h);
    for at in [c, b] {
        land(&m, m.destination(at, 64), true);
        assert_eq!(m.shown(h), None, "waits for the first change");
    }
    land(&m, m.destination(a, 64), true);
    assert_eq!(m.shown(h).map(|(f, t)| (f, t.0)), Some((1, 3)));
    let ops = names(&m.take());
    let shows: Vec<_> = ops.iter().filter(|o| o.starts_with('S')).cloned().collect();
    assert_eq!(shows, ["S1@3", "S2@2", "S3@1"], "shows in the order the changes were opened");
    let pos = |s: &str| ops.iter().position(|o| o == s).expect("queued");
    assert!(pos("S1@3") < pos("C1>2[(3, 0)]") && pos("C1>2[(3, 0)]") < pos("S2@2"));
}

#[test]
fn ops_given_back_go_ahead_of_those_queued_since_in_their_order() {
    let m = Model::default();
    assert!(!m.queued());
    let h = m.hand_out(&range(Kind::InPlace, 2, 1 << 16, 6), tex(1));
    let first = m.read_into(h, 0x4000, 0x1000) as usize;
    m.issued(h);
    land(&m, m.destination(first, 0x1000), true);
    assert!(m.queued());
    let taken = m.take();
    assert!(!m.queued());
    assert_eq!(names(&taken), ["U1:1", "S1@2"]);
    m.set_levels(h, 3, tex(2));
    m.issued(h);
    m.requeue(taken);
    assert!(m.queued());
    assert_eq!(names(&m.take()), ["U1:1", "S1@2", "C1>2[(3, 0)]", "S2@3"]);
    m.requeue(Vec::new());
    assert!(!m.queued());
}

fn after_a_change_with_no_texture(m: &Model, n: u64, between: u32) -> u64 {
    let h = m.hand_out(&range(Kind::InPlace, 2, 1 << 16, n), tex(1));
    let at = m.read_into(h, 0x4000, 0x1000) as usize;
    m.issued(h);
    land(m, m.destination(at, 0x1000), true);
    assert_eq!(names(&m.take()), ["U1:1", "S1@2"]);
    m.set_levels(h, between, None);
    let at = m.read_into(h, 0, 0x4000) as usize;
    m.issued(h);
    land(m, m.destination(at, 0x4000), true);
    assert!(m.take().is_empty(), "a change with no texture queues nothing");
    assert_eq!(m.shown(h), Some((2, Arc::new(Tex(1)))));
    h
}

#[test]
fn after_a_change_with_no_texture_only_the_levels_shown_are_copied() {
    let m = Model::default();
    let h = after_a_change_with_no_texture(&m, 11, 0);
    m.set_levels(h, 1, tex(3));
    m.issued(h);
    assert_eq!(names(&m.take()), ["C1>3[(2, 0), (3, 0)]", "S3@1"]);
    assert_eq!(count(&m, Premise::Place), 1, "level 1 kept, never held");
    let m = Model::default();
    let h = after_a_change_with_no_texture(&m, 12, 1);
    m.set_levels(h, 0, tex(3));
    let at = m.read_into(h, 0, 0x1000) as usize;
    m.issued(h);
    land(&m, m.destination(at, 0x1000), true);
    assert_eq!(names(&m.take()), ["U3:3", "C1>3[(2, 0), (3, 0)]", "S3@0"]);
    assert_eq!(count(&m, Premise::Place), 1, "level 1 kept, never held");
}

#[test]
fn reads_and_issues_go_to_the_oldest_change_not_issued() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::InPlace, 2, 1 << 16, 15), tex(1));
    let changes = |m: &Model| {
        let mut slots = locked(m.handles.shard(h));
        let r = slots.get(h).expect("its record");
        r.changes.iter().map(|c| (c.issued, c.open)).collect::<Vec<_>>()
    };
    m.set_levels(h, 1, tex(2));
    let first = m.read_into(h, 0x4000, 0x1000) as usize;
    m.issued(h);
    assert_eq!(changes(&m), [(true, 1), (false, 0)], "the hand-out's change read and issued first");
    let grown = m.read_into(h, 0, 0x4000) as usize;
    m.issued(h);
    assert_eq!(changes(&m), [(true, 1), (true, 1)]);
    land(&m, m.destination(grown, 0x4000), true);
    land(&m, m.destination(first, 0x1000), true);
    assert_eq!(names(&m.take()), ["U2:2", "U1:1", "S1@2", "C1>2[(2, 0), (3, 0)]", "S2@1"]);
    assert_eq!(m.premises(), [0; 7]);
}

#[test]
fn a_change_whose_buffer_was_not_staged_is_never_shown_and_the_handle_keeps_its_texture() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::InPlace, 2, 1 << 16, 6), tex(1));
    let first = m.read_into(h, 0x4000, 0x1000) as usize;
    m.issued(h);
    land(&m, m.destination(first, 0x1000), true);
    assert_eq!(names(&m.take()), ["U1:1", "S1@2"]);
    m.set_levels(h, 0, tex(2));
    let a = m.read_into(h, 0, 0x2000) as usize;
    let b = m.read_into(h, 0x2000, 0x2000) as usize;
    m.issued(h);
    land(&m, m.destination(a, 0x2000), true);
    let into = m.destination(b, 0x2000);
    write(&into);
    let landed = m.landed(into, true).expect("its bytes landed");
    m.unstaged(landed);
    assert_eq!(open(&m, h), Some((0, 0)), "the change is over");
    assert_eq!(names(&m.take()), ["U2:2"]);
    assert_eq!(m.shown(h), Some((2, Arc::new(Tex(1)))));
    m.set_levels(h, 3, tex(3));
    m.issued(h);
    assert_eq!(names(&m.take()), ["C1>3[(3, 0)]", "S3@3"]);
    assert_eq!(m.premises(), [0; 7], "a staging failure is no premise of the title's");
}

#[test]
fn a_failed_read_leaves_its_levels_out_and_the_change_goes_on() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::Whole, 0, 4096, 7), tex(1));
    let at = m.read_into(h, 0, 4096) as usize;
    m.issued(h);
    land(&m, m.destination(at, 4096), false);
    assert_eq!(count(&m, Premise::Unlanded), 1);
    assert_eq!(count(&m, Premise::Place), 1, "the levels it brings are in no read");
    assert_eq!(names(&m.take()), ["S1@0"]);
}

/// the hold dropped unrun ends the change's read; the model is told at its next call.
#[test]
fn a_request_dropped_unrun_fails_its_bytes_and_the_change_goes_on() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::Whole, 0, 4096, 19), tex(1));
    let at = m.read_into(h, 0, 4096) as usize;
    m.issued(h);
    let (ran, unrun) = (m.destination(at, 2048), m.destination(at + 2048, 2048));
    land(&m, ran, true);
    drop(unrun);
    assert_eq!(m.buffered(), 0, "the buffer ended, failed");
    assert!(!m.reads_pending(h), "the change went on without it");
    assert_eq!(open(&m, h), Some((0, 0)));
    assert_eq!(count(&m, Premise::Unlanded), 1);
    assert_eq!(count(&m, Premise::Place), 1, "its levels in no read");
    assert_eq!(names(&m.take()), ["S1@0"]);
}

#[test]
fn a_loaded_handle_shows_its_texture_at_once_and_never_changes() {
    let m = Model::default();
    let h = m.hand_out_loaded(&range(Kind::Loaded, 0, 4096, 8), tex(1), Some(9));
    assert_eq!(names(&m.take()), ["U1:9", "S1@0"]);
    assert_eq!(m.shown(h), Some((0, Arc::new(Tex(1)))));
    m.set_levels(h, 1, tex(2));
    m.read_into(h, 0, 16);
    m.issued(h);
    assert!(!m.reads_pending(h));
    assert_eq!(count(&m, Premise::OtherKind), 4);
    assert_eq!(m.hand_out(&range(Kind::Loaded, 0, 16, 9), None), HANDLE);
    assert_eq!(count(&m, Premise::OtherKind), 5);
    m.release(h);
    assert_eq!(m.shown(h), None);
    assert_eq!(count(&m, Premise::Stale), 1);
}

#[test]
fn a_whole_handles_level_set_never_changes() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::Whole, 0, 4096, 14), tex(1));
    m.set_levels(h, 1, tex(2));
    assert_eq!(count(&m, Premise::OtherKind), 1, "levels set on a whole handle");
    assert_eq!(open(&m, h), Some((0, 1)), "the hand-out's change alone");
}

/// A stale handle is refused at every call, counted, and moves nothing.
#[test]
fn a_stale_handle_is_refused_at_every_call() {
    let m = Model::default();
    let h = m.hand_out(&range(Kind::InPlace, 2, 4096, 1), tex(1));
    m.release(h);
    assert_eq!(count(&m, Premise::Stale), 0);
    m.release(h);
    m.set_levels(h, 1, tex(2));
    m.issued(h);
    assert!(!m.reads_pending(h));
    assert_eq!(m.shown(h), None);
    assert_eq!(m.kind(h), None);
    // A read into it registers a buffer with no change; its bytes are dropped on landing.
    let at = m.read_into(h, 0, 64) as usize;
    assert_eq!(count(&m, Premise::Stale), 7, "release, set_levels, issued, reads_pending, shown, kind, read_into");
    let d = m.destination(at, 64);
    write(&d);
    assert!(m.landed(d, true).is_none());
    assert_eq!(m.buffered(), 0);
    assert!(m.take().is_empty());
    assert_eq!(m.unshown_why(h), None);
    let (index, _) = parts(h).expect("a handle");
    assert_eq!(count(&m, Premise::Unknown), 0);
    assert!(!m.reads_pending(super::HANDLE | u64::from(index)), "generation 0 names no record");
    assert_eq!(count(&m, Premise::Unknown), 1);
    assert!(!m.reads_pending(0x1234), "not of a handle's shape");
    assert_eq!(count(&m, Premise::Unknown), 2);
    assert_eq!(handle_of(index, 0) & !HANDLE, u64::from(index));
}

#[test]
fn with_every_index_in_use_the_handle_names_no_record() {
    let m = Model::with_limit(2);
    let a = m.hand_out(&range(Kind::Whole, 0, 64, 1), None);
    let _b = m.hand_out(&range(Kind::Whole, 0, 64, 2), None);
    assert_eq!(m.hand_out(&range(Kind::Whole, 0, 64, 3), tex(3)), HANDLE);
    assert_eq!(count(&m, Premise::Unknown), 1);
    m.release(a);
    assert_ne!(m.hand_out(&range(Kind::Whole, 0, 64, 4), None), HANDLE);
}

// What the handles' lock lets go is dropped after it.
type Probed = Streamed<Probe, Upload>;
struct Probe(&'static Probed);
struct Upload(&'static Probed);

static PROBED: LazyLock<Probed> = LazyLock::new(Streamed::default);
static FULL: LazyLock<Probed> = LazyLock::new(|| Streamed::with_limit(0));
static TEXTURES: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static UPLOADS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

fn dropped(m: &Probed, counts: &[AtomicU64; 2]) {
    counts[usize::from(m.handles.any_locked())].fetch_add(1, SeqCst);
}

impl Drop for Probe {
    fn drop(&mut self) {
        dropped(self.0, &TEXTURES);
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        dropped(self.0, &UPLOADS);
    }
}

#[test]
fn what_the_handles_lock_lets_go_is_dropped_after_it() {
    let m: &'static Probed = &PROBED;
    let probe = || Some(Arc::new(Probe(m)));
    let h = m.hand_out_loaded(&range(Kind::Loaded, 0, 64, 1), probe(), None);
    drop(m.take());
    let stale = m.hand_out(&range(Kind::InPlace, 2, 64, 2), probe());
    m.issued(stale);
    drop(m.take());
    m.release(stale);
    m.set_levels(stale, 1, probe());
    m.release(h);
    let landed = |handle: u64| {
        let at = m.read_into(handle, 0, 64) as usize;
        m.landed(m.destination(at, 64), true).expect("every byte landed")
    };
    let gone = m.hand_out(&range(Kind::Whole, 0, 64, 3), probe());
    let l = landed(gone);
    m.release(gone);
    m.detiled(l, [], Some(Upload(m)));
    let other = m.hand_out(&range(Kind::Whole, 0, 64, 4), probe());
    let l = landed(other);
    locked(m.handles.shard(other)).get(other).expect("its record").changes[0].id = 99;
    m.detiled(l, [], Some(Upload(m)));
    m.release(other);
    let none = m.hand_out_loaded(&range(Kind::Loaded, 0, 64, 5), None, Some(Upload(m)));
    m.release(none);
    let full: &'static Probed = &FULL;
    let no_record = full.hand_out_loaded(&range(Kind::Loaded, 0, 64, 6), Some(Arc::new(Probe(full))), Some(Upload(full)));
    assert_eq!(no_record, HANDLE);
    assert_eq!(
        TEXTURES.each_ref().map(|c| c.load(SeqCst)),
        [6, 0],
        "the stale change's, both shown, both detiled late and the one with no record: none under the handles' lock"
    );
    assert_eq!(UPLOADS.each_ref().map(|c| c.load(SeqCst)), [4, 0], "every upload unused: none under the handles' lock");
}

#[test]
fn a_request_lands_while_the_handles_lock_is_held() {
    let m = Arc::new(Model::default());
    let h = m.hand_out(&range(Kind::Whole, 0, 8192, 5), None);
    let at = m.read_into(h, 0, 8192) as usize;
    let (held_tx, held_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let holder = {
        let m = m.clone();
        std::thread::spawn(move || {
            let _h = locked(m.handles.shard(h));
            held_tx.send(()).expect("the test waits");
            let _ = go_rx.recv_timeout(Duration::from_secs(30));
        })
    };
    held_rx.recv().expect("the holder has the lock");
    let into_buffer = {
        let m = m.clone();
        within(Duration::from_secs(10), move || {
            let d = m.destination(at, 4096);
            let into_buffer = matches!(d, Destination::Buffer(_));
            write(&d);
            assert!(m.landed(d, true).is_none());
            into_buffer
        })
    };
    go_tx.send(()).expect("the holder waits");
    holder.join().expect("the holder let go");
    assert!(into_buffer);
    assert_eq!(open(&m, h), Some((1, 1)), "half its bytes landed");
    land(&m, m.destination(at + 4096, 4096), true);
    m.issued(h);
    assert_eq!(open(&m, h), Some((0, 0)));
    m.release(h);
}

#[test]
fn holding_one_handle_shard_does_not_block_another_shard() {
    let m = Arc::new(Model::default());
    let a = m.hand_out(&range(Kind::Whole, 0, 4096, 1), tex(1));
    let b = m.hand_out(&range(Kind::Whole, 0, 4096, 2), tex(2));
    assert_ne!(shard_of(a), shard_of(b), "consecutive hand-outs land on distinct handle shards");
    let (held_tx, held_rx) = mpsc::channel();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let holder = {
        let m = m.clone();
        std::thread::spawn(move || {
            let _g = locked(m.handles.shard(a));
            held_tx.send(()).expect("the test waits");
            let _ = go_rx.recv_timeout(Duration::from_secs(30));
        })
    };
    held_rx.recv().expect("holder acquired shard a");
    {
        let m = m.clone();
        within(Duration::from_secs(5), move || {
            let at = m.read_into(b, 0, 4096) as usize;
            m.issued(b);
            assert!(m.reads_pending(b));
            land(&m, m.destination(at, 4096), true);
            assert!(!m.reads_pending(b));
            assert_eq!(m.shown(b), Some((0, Arc::new(Tex(2)))));
            m.release(b);
        });
    }
    go_tx.send(()).expect("holder waits");
    holder.join().expect("holder released");
    m.release(a);
    assert_eq!(m.handles.record_count(), 0);
}

fn next(rng: &mut u64) -> u64 {
    *rng ^= *rng << 13;
    *rng ^= *rng >> 7;
    *rng ^= *rng << 17;
    *rng
}

fn own_reads(m: &Model, thread: u64, textures: u64) -> (Vec<u64>, u64) {
    let mut rng = 0xA076_1D64_78BD_642Fu64 ^ (thread + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let (mut handles, mut early) = (Vec::new(), 0);
    for n in 0..textures {
        let lens: Vec<u64> = (0..1 + next(&mut rng) % 3).map(|_| 1 + next(&mut rng) % (24 << 10)).collect();
        let total: u64 = lens.iter().sum::<u64>() * 2;
        let in_place = n % 2 == 1;
        let (kind, first) = if in_place { (Kind::InPlace, 3) } else { (Kind::Whole, 0) };
        let name = thread << 32 | n << 1;
        let handle = m.hand_out(&range(kind, first, total, thread << 32 | n), tex(name));
        let mut requests = Vec::new();
        let register = |lens: &[u64], requests: &mut Vec<Destination>| {
            let mut offset = 0;
            for &len in lens {
                let at = m.read_into(handle, offset, len) as usize;
                for from in (0..len).step_by(4096) {
                    requests.push(m.destination(at + from as usize, 4096.min(len - from) as usize));
                }
                offset += len;
            }
        };
        register(&lens, &mut requests);
        if n % 4 == 0 {
            m.issued(handle);
        }
        if in_place {
            if n % 4 != 0 {
                m.issued(handle);
            }
            m.set_levels(handle, 2, tex(name | 1));
            register(&lens, &mut requests);
        }
        for i in (1..requests.len()).rev() {
            requests.swap(i, next(&mut rng) as usize % (i + 1));
        }
        let last = requests.pop().expect("a request");
        for d in requests {
            land(m, d, true);
        }
        if n % 8 == 7 {
            m.release(handle);
            early += 1;
            land(m, last, true);
        } else {
            land(m, last, true);
            if n % 4 != 0 || in_place {
                m.issued(handle);
            }
            assert!(!m.reads_pending(handle));
            assert_eq!(open(m, handle), Some((0, 0)), "handle {handle:#x}: complete once issued and landed");
            let (first, texture) = m.shown(handle).expect("a texture shown");
            assert_eq!((first, texture.0 & 1), if in_place { (2, 1) } else { (0, 0) });
            m.release(handle);
        }
        handles.push(handle);
    }
    (handles, early)
}

#[test]
fn eight_threads_register_land_and_complete_their_own_reads() {
    let (m, handles, early) = within(Duration::from_secs(120), || {
        let m = Model::default();
        let (handles, early) = std::thread::scope(|s| {
            let threads: Vec<_> = (0..8)
                .map(|t| {
                    s.spawn({
                        let m = &m;
                        move || own_reads(m, t, 64)
                    })
                })
                .collect();
            threads.into_iter().fold((Vec::new(), 0), |(mut all, early), t| {
                let (handles, e) = t.join().expect("a thread finished");
                all.extend(handles);
                (all, early + e)
            })
        });
        (m, handles, early)
    });
    assert_eq!(handles.len(), 8 * 64);
    assert_eq!(count(&m, Premise::Unlanded), early, "only the handles released early had reads to land");
    for kind in Premise::ALL.into_iter().filter(|&k| k != Premise::Unlanded) {
        assert_eq!(count(&m, kind), 0, "premise {}", kind.name());
    }
    assert_eq!(m.buffered(), 0, "every buffer registered was landed and dropped");
    let mut unique = handles.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), handles.len(), "an index comes back at a new generation: no value twice");
    assert_eq!(m.handles.record_count(), 0, "every handle released");
}

#[test]
fn storage_workers_land_a_streamed_load_and_leave_consistent_state() {
    let m = Model::default();
    let queue = Mutex::new(VecDeque::<Destination>::new());
    let stop = AtomicBool::new(false);
    let landed = AtomicU64::new(0);
    let mut handles = Vec::new();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| loop {
                let job = locked(&queue).pop_front();
                match job {
                    Some(d) => {
                        land(&m, d, true);
                        landed.fetch_add(1, Relaxed);
                    }
                    None if stop.load(SeqCst) => break,
                    None => std::thread::yield_now(),
                }
            });
        }
        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let mut requests = 0;
        for n in 0..96u64 {
            let len = 1 + next(&mut rng) % (24 << 10);
            let handle = m.hand_out(&range(Kind::Whole, 0, len, n), tex(2 * n));
            let at = m.read_into(handle, 0, len) as usize;
            for from in (0..len as usize).step_by(4096) {
                locked(&queue).push_back(m.destination(at + from, 4096.min(len as usize - from)));
                requests += 1;
            }
            m.issued(handle);
            handles.push(handle);
        }
        while landed.load(Relaxed) < requests {
            std::thread::yield_now();
        }
        stop.store(true, SeqCst);
    });
    for &h in &handles {
        assert_eq!(open(&m, h), Some((0, 0)), "handle {h:#x}: complete once its reads landed");
        m.release(h);
    }
    assert_eq!(m.premises(), [0; 7]);
    assert_eq!(m.buffered(), 0);
    let shows = m.take().iter().filter(|op| matches!(op, Op::Shows { .. })).count();
    assert_eq!(shows, 96, "one show per hand-out");
    assert_eq!(m.handles.record_count(), 0);
}

/// The staging cap splits a take; the remainder stays queued in order and goes next time; the first upload goes
/// whole even over the cap; the deferrals are counted.
#[test]
fn the_staging_cap_splits_a_take_and_the_remainder_goes_next_in_order() {
    use std::sync::atomic::Ordering::Relaxed;
    use super::super::recorder::{DEFERRED_OPS, DEFERRED_TAKES};
    let m = Model::default();
    let mut handles = Vec::new();
    // Three whole handles, each one upload of 40 bytes (the upload's id is its size) and a show.
    for n in 1..=3u64 {
        let h = m.hand_out(&range(Kind::Whole, 0, 4096, n), tex(n));
        let at = m.read_into(h, 0, 4096) as usize;
        m.issued(h);
        let d = m.destination(at, 4096);
        write(&d);
        let l = m.landed(d, true).expect("whole");
        m.detiled(l, (0..4).map(|level| (level, 0)), Some(40));
        handles.push(h);
    }
    let (takes, ops) = (DEFERRED_TAKES.load(Relaxed), DEFERRED_OPS.load(Relaxed));
    let first = m.take_within(100, |&b| b);
    assert_eq!(names(&first), ["U1:40", "S1@0", "U2:40", "S2@0"], "two uploads fit; the third waits, and its show behind it");
    assert!(m.queued(), "the remainder stays queued");
    assert!(DEFERRED_TAKES.load(Relaxed) > takes && DEFERRED_OPS.load(Relaxed) >= ops + 2);
    // A new change completes while the remainder waits: it queues behind it.
    let h4 = m.hand_out(&range(Kind::Whole, 0, 4096, 4), tex(4));
    let at = m.read_into(h4, 0, 4096) as usize;
    m.issued(h4);
    land(&m, m.destination(at, 4096), true);
    // Even over the cap: the first upload goes.
    let second = m.take_within(1, |&b| b);
    assert_eq!(names(&second), ["U3:40", "S3@0"], "over the cap, the first upload still goes whole; the next waits");
    assert_eq!(names(&m.take_within(u64::MAX, |&b| b)), ["U4:4", "S4@0"], "the late change queued behind the remainder");
    assert!(!m.queued());
    assert!(m.take_within(0, |&b| b).is_empty());
    for h in handles {
        m.release(h);
    }
    m.release(h4);
}

// ---- the kept store

const C: Content = Content { path: 7, index: 1 };

/// A model that keeps every texture; ones numbered 100 and up are not on the card yet.
fn keeping(cap: u64) -> Model {
    let m = Model::default();
    m.keep(Store::new(cap, |_| Some(1), |t: &Tex| t.0 < 100));
    m.kept_look(Some(Default::default()), Duration::ZERO);
    m
}

/// Hands out `r` named `C` with texture `n`, read whole and shown; its ops taken.
fn shown_named(m: &Model, r: &Range, n: u64) -> u64 {
    let h = m.hand_out(r, tex(n));
    m.named(h, C);
    let at = m.read_into(h, 0, r.size) as usize;
    m.issued(h);
    land(m, m.destination(at, r.size as usize), true);
    m.take();
    h
}

#[test]
fn off_by_default_a_texture_let_go_goes_and_nothing_is_found() {
    let m = Model::default();
    let r = range(Kind::Whole, 0, 4096, 1);
    let h = shown_named(&m, &r, 1);
    let weak = Arc::downgrade(&m.shown(h).expect("shown").1);
    m.release(h);
    assert!(weak.upgrade().is_none());
    assert!(m.hand_out_kept(&r, C).is_none() && m.kept_stats().is_none());
}

#[test]
fn a_released_whole_texture_is_kept_and_shown_again_with_no_read() {
    let m = keeping(10);
    let r = range(Kind::Whole, 1, 4096, 1);
    let h = shown_named(&m, &r, 1);
    m.release(h);
    assert!(m.hand_out_kept(&Range { first: 0, ..r }, C).is_none(), "levels it does not hold");
    let (again, t) = m.hand_out_kept(&r, C).expect("kept");
    assert_eq!(t.0, 1, "for the caller to show");
    drop(t);
    assert!(!m.wants_reads(again));
    m.issued(again);
    assert!(m.take().is_empty(), "the caller showed it: nothing to record");
    assert_eq!(m.shown(again), Some((1, Arc::new(Tex(1)))));
    m.release(again);
    assert_eq!(m.kept_stats().map(|s| (s.idle, s.from_idle)), Some((1, 1)));
    assert_eq!(m.premises(), [0; 7]);
}

#[test]
fn an_in_place_handle_that_drops_and_grows_again_gets_its_old_texture_back_with_no_copy() {
    let m = keeping(10);
    let h = shown_named(&m, &range(Kind::InPlace, 1, 4096, 1), 1);
    m.set_levels(h, 2, tex(2));
    m.issued(h);
    assert_eq!(names(&m.take()), ["C1>2[(2, 0), (3, 0)]", "S2@2"]);
    assert!(m.set_levels_kept(h, 1));
    assert!(!m.wants_reads(h));
    m.issued(h);
    assert_eq!(names(&m.take()), ["S1@1"]);
    assert!(m.set_levels_kept(h, 2), "and the smaller one too");
    m.issued(h);
    assert_eq!(names(&m.take()), ["S2@2"]);
    assert_eq!(m.target(h), Some(2));
    assert!(!m.set_levels_kept(h, 0), "never held");
}

#[test]
fn two_handles_of_one_content_share_its_texture_and_it_is_idle_after_both() {
    let m = keeping(10);
    let r = range(Kind::Whole, 0, 4096, 1);
    let a = shown_named(&m, &r, 1);
    let b = m.hand_out_kept(&r, C).expect("shared while shown").0;
    m.issued(b);
    m.release(a);
    assert_eq!(m.kept_stats().map(|s| s.idle), Some(0));
    assert_eq!(m.shown(b).map(|s| s.1.0), Some(1));
    m.release(b);
    assert_eq!(m.kept_stats().map(|s| s.idle), Some(1));
}

#[test]
fn a_found_change_never_issued_gives_its_texture_back_and_takes_no_bytes() {
    let m = keeping(10);
    let r = range(Kind::Whole, 0, 4096, 1);
    m.release(shown_named(&m, &r, 1));
    let h = m.hand_out_kept(&r, C).expect("kept").0;
    // A read made all the same: a shared texture is never written.
    let at = m.read_into(h, 0, 4096) as usize;
    let d = m.destination(at, 4096);
    write(&d);
    assert!(m.landed(d, true).is_none());
    assert!(m.take().is_empty());
    m.release(h);
    assert_eq!(m.kept_stats().map(|s| s.idle), Some(1));
}

#[test]
fn a_texture_not_whole_or_not_on_the_card_yet_is_not_found() {
    let m = keeping(10);
    let r = range(Kind::Whole, 0, 4096, 1);
    let h = shown_named(&m, &r, 100);
    assert!(m.hand_out_kept(&r, C).is_none(), "its writes are not sent");
    m.release(h);
    let other = Content { path: 7, index: 2 };
    let h = m.hand_out(&r, tex(2));
    m.named(h, other);
    let at = m.read_into(h, 0, 4096) as usize;
    m.issued(h);
    let d = m.destination(at, 4096);
    write(&d);
    let l = m.landed(d, true).expect("bytes");
    m.detiled(l, [(0, 0)], Some(2));
    assert!(m.shown(h).is_some(), "shown, with levels missing");
    m.release(h);
    assert!(m.hand_out_kept(&r, other).is_none());
}

#[test]
fn past_the_cap_the_texture_let_go_longest_ago_goes() {
    let m = keeping(1);
    let r = range(Kind::Whole, 0, 4096, 1);
    let h = shown_named(&m, &r, 1);
    let weak = Arc::downgrade(&m.shown(h).expect("shown").1);
    m.release(h);
    assert!(weak.upgrade().is_some());
    let next = shown_named(&m, &range(Kind::Whole, 1, 4096, 1), 2);
    m.release(next);
    assert!(weak.upgrade().is_none());
}

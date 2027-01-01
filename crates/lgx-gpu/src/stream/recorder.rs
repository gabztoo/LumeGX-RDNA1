//! The recorder plan: what one prologue does with the ops taken from the model's queue.
//! Pure: no Vulkan. The plan names ops by index into the taken ops (and textures by index into [`Plan::textures`]);
//! step 5 turns each step into card commands in the prologue's command buffer.
//!
//! Order, the same whatever the ops are:
//! 1. `Init`: every texture seen for the first time (`fresh`) gets its layout (UNDEFINED to GENERAL);
//! 2. every `Upload`, in queue order;
//! 3. every `Copy`, in queue order, with a `Barrier` before a copy only if its source was written in the current
//!    batch (an upload counts), or its destination was written or read in it;
//! 4. a `Barrier` if the last step was an upload or a copy;
//! 5. every `Shows`, in queue order.
//!
//! Why moving uploads ahead of copies keeps the FIFO's meaning: a change's uploads are queued before its completion
//! (its copy and show), a copy's source is the texture shown, which no later op writes (model.rs). A
//! `Shows` is planned after every upload and copy of the take, so after its own texture's. Images stay in GENERAL;
//! every barrier is a memory dependency (all commands, write to read or write), not an image transition.
//!
//! **Staging budget**: [`Streamed::take_within`](super::model::Streamed::take_within) takes a prefix of the queue
//! whose uploads stage at most [`STAGING_BUDGET`] bytes, and always the first upload whole, so a read larger than the
//! budget still goes; the rest stays queued at the front, in order, for the next prologue. Because it is a prefix of
//! the FIFO, no `Shows` or `Copy` is ever taken without the uploads before it.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::model::Op;

/// Staging bytes one prologue records at most (UE's default is 50 MB). While the
/// title loads a larger one may be passed instead: the title's loading burst is unbounded.
pub const STAGING_BUDGET: u64 = 64 << 20;

/// Takes that left ops queued because of the budget.
pub static DEFERRED_TAKES: AtomicU64 = AtomicU64::new(0);
/// Ops left queued by the budget, summed over takes.
pub static DEFERRED_OPS: AtomicU64 = AtomicU64::new(0);

pub(super) fn count_deferred(ops: usize) {
    DEFERRED_TAKES.fetch_add(1, Relaxed);
    DEFERRED_OPS.fetch_add(ops as u64, Relaxed);
}

/// How many of `ops`, from the front, one prologue takes: ops are taken in order until an upload would pass `budget`
/// staged bytes, unless no byte is staged yet (the first upload always goes). `bytes` is what an upload stages.
pub fn admit<'a, T: 'a, U: 'a>(ops: impl Iterator<Item = &'a Op<T, U>>, budget: u64, bytes: impl Fn(&U) -> u64) -> usize {
    let (mut used, mut taken) = (0u64, 0usize);
    for op in ops {
        if let Op::Upload { upload, .. } = op {
            let b = bytes(upload);
            if used > 0 && used.saturating_add(b) > budget {
                break;
            }
            used = used.saturating_add(b);
        }
        taken += 1;
    }
    taken
}

/// One step of a prologue's recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Give the layout to the textures of [`Plan::inited`].
    Init,
    /// Record the upload of op `i`.
    Upload(u32),
    /// A memory dependency from every write so far to every read and write after.
    Barrier,
    /// Record the copy of op `i`.
    Copy(u32),
    /// Op `i`'s show is made once the submission is sent.
    Shows(u32),
}

/// The order a take is recorded in.
#[derive(Debug)]
pub struct Plan<T> {
    pub steps: Vec<Step>,
    /// Indices into [`Plan::textures`] of the textures given their layout by [`Step::Init`], in first-seen order.
    pub inited: Vec<u32>,
    /// The distinct textures the ops name, in the order first named.
    pub textures: Vec<Arc<T>>,
}

#[derive(Default)]
struct PtrHasher(u64);

impl Hasher for PtrHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01B3);
        }
    }

    fn write_usize(&mut self, n: usize) {
        self.0 = (n as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// When a texture was last read or written: the batch (barrier-delimited run of steps) number, 0 for never.
#[derive(Clone, Copy, Default)]
struct Access {
    read: u32,
    written: u32,
}

/// Plans `ops`. `fresh(texture)` says whether the texture has no layout yet; asked once per texture.
pub fn plan<T, U>(ops: &[Op<T, U>], mut fresh: impl FnMut(&Arc<T>) -> bool) -> Plan<T> {
    let mut textures: Vec<Arc<T>> = Vec::with_capacity(ops.len());
    let mut access: Vec<Access> = Vec::with_capacity(ops.len());
    let mut index = HashMap::<*const T, u32, BuildHasherDefault<PtrHasher>>::with_capacity_and_hasher(ops.len(), Default::default());
    let mut inited = Vec::new();
    // Batch 1 is the first run of steps after the layouts; an upload is a write in it.
    let mut batch = 1u32;
    let mut name = |t: &Arc<T>, uploaded: bool| -> u32 {
        let i = *index.entry(Arc::as_ptr(t)).or_insert_with(|| {
            if fresh(t) {
                inited.push(textures.len() as u32);
            }
            textures.push(t.clone());
            access.push(Access::default());
            textures.len() as u32 - 1
        });
        if uploaded {
            access[i as usize].written = batch;
        }
        i
    };
    // The texture indices each copy names, in queue order.
    let mut copies: Vec<(u32, u32, u32)> = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::Upload { into, .. } => {
                name(into, true);
            }
            Op::Copy { from, into, .. } => {
                let (f, t) = (name(from, false), name(into, false));
                copies.push((i as u32, f, t));
            }
            Op::Shows { texture, .. } => {
                name(texture, false);
            }
        }
    }
    let mut steps = Vec::with_capacity(ops.len() + copies.len() + 2);
    if !inited.is_empty() {
        steps.push(Step::Init);
    }
    for (i, op) in ops.iter().enumerate() {
        if matches!(op, Op::Upload { .. }) {
            steps.push(Step::Upload(i as u32));
        }
    }
    for (i, from, into) in copies {
        let (f, t) = (access[from as usize], access[into as usize]);
        if f.written == batch || t.written == batch || t.read == batch {
            steps.push(Step::Barrier);
            batch += 1;
        }
        access[from as usize].read = batch;
        access[into as usize].written = batch;
        steps.push(Step::Copy(i));
    }
    if matches!(steps.last(), Some(Step::Upload(_) | Step::Copy(_))) {
        steps.push(Step::Barrier);
    }
    steps.extend(ops.iter().enumerate().filter(|(_, op)| matches!(op, Op::Shows { .. })).map(|(i, _)| Step::Shows(i as u32)));
    Plan { steps, inited, textures }
}

#[cfg(test)]
mod tests {
    use super::super::model::CopyRange;
    use super::*;

    type Ops = Vec<Op<u32, u64>>;

    fn t(n: u32) -> Arc<u32> {
        Arc::new(n)
    }

    /// An upload that stages `bytes`.
    fn up(into: &Arc<u32>, bytes: u64) -> Op<u32, u64> {
        Op::Upload { into: into.clone(), upload: bytes }
    }

    fn copy(from: &Arc<u32>, into: &Arc<u32>) -> Op<u32, u64> {
        Op::Copy { from: from.clone(), into: into.clone(), range: CopyRange { levels: 4..5, slices: 1 } }
    }

    fn shows(handle: u64, texture: &Arc<u32>) -> Op<u32, u64> {
        Op::Shows { handle, first: 0, texture: texture.clone() }
    }

    fn fresh_all(_: &Arc<u32>) -> bool {
        true
    }

    use Step::*;

    #[test]
    fn a_growth_uploads_then_copies_the_kept_levels_then_shows() {
        let (old, new) = (t(1), t(2));
        let ops: Ops = vec![up(&new, 1), up(&new, 1), copy(&old, &new), shows(7, &new)];
        let p = plan(&ops, |t| **t == 2);
        assert_eq!(p.textures.iter().map(|t| **t).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(p.inited, [0]);
        assert_eq!(p.steps, [Init, Upload(0), Upload(1), Barrier, Copy(2), Barrier, Shows(3)]);
    }

    #[test]
    fn a_drop_copies_alone_and_a_first_change_uploads_alone() {
        let (a, b) = (t(1), t(2));
        let p = plan(&[copy(&a, &b), shows(1, &b)], |_| false);
        assert_eq!(p.steps, [Copy(0), Barrier, Shows(1)]);
        let p = plan(&[up(&a, 1), shows(1, &a)], fresh_all);
        assert_eq!(p.steps, [Init, Upload(0), Barrier, Shows(1)]);
    }

    #[test]
    fn changes_completing_in_one_take_keep_their_order() {
        let (t1, t2, t3) = (t(1), t(2), t(3));
        let ops: Ops = vec![up(&t2, 1), up(&t1, 1), shows(5, &t1), copy(&t1, &t2), shows(5, &t2), copy(&t2, &t3), shows(5, &t3)];
        let p = plan(&ops, fresh_all);
        assert_eq!(p.textures.len(), 3);
        assert_eq!(p.inited, [0, 1, 2]);
        assert_eq!(p.steps, [Init, Upload(0), Upload(1), Barrier, Copy(3), Barrier, Copy(5), Barrier, Shows(2), Shows(4), Shows(6)]);
    }

    #[test]
    fn copies_of_other_textures_need_no_barrier_between_them() {
        let (a, b, c, d) = (t(1), t(2), t(3), t(4));
        let ops: Ops = vec![copy(&a, &b), copy(&c, &d), shows(1, &b), shows(2, &d)];
        assert_eq!(plan(&ops, |_| false).steps, [Copy(0), Copy(1), Barrier, Shows(2), Shows(3)]);
        let ops: Ops = vec![copy(&a, &b), copy(&c, &a)];
        assert_eq!(plan(&ops, |_| false).steps, [Copy(0), Barrier, Copy(1), Barrier]);
    }

    #[test]
    fn a_show_of_a_texture_never_written_still_gives_it_a_layout() {
        let a = t(1);
        let p = plan(&[shows(1, &a)], fresh_all);
        assert_eq!((p.steps.as_slice(), p.inited.as_slice()), (&[Init, Shows(0)][..], &[0][..]));
        assert!(plan::<u32, u64>(&[], fresh_all).steps.is_empty());
    }

    #[test]
    fn two_handles_interleaved_keep_their_order_in_every_phase() {
        let (a1, a2, b1, b2) = (t(1), t(2), t(3), t(4));
        // Handle A grows (a1 -> a2), handle B grows (b1 -> b2), their ops interleaved as the model queued them.
        let ops: Ops = vec![up(&a2, 1), up(&b2, 1), copy(&a1, &a2), shows(10, &a2), up(&b2, 1), copy(&b1, &b2), shows(20, &b2)];
        let p = plan(&ops, |t| **t == 2 || **t == 4);
        assert_eq!(p.inited, [0, 1], "a2 and b2 are new; a1 and b1 already have a layout");
        assert_eq!(p.steps, [Init, Upload(0), Upload(1), Upload(4), Barrier, Copy(2), Copy(5), Barrier, Shows(3), Shows(6)]);
        // Within each phase the queue's order stands: uploads 0,1,4; copies 2,5; shows 3,6.
        let at = |s: Step| p.steps.iter().position(|x| *x == s).expect("planned");
        assert!(at(Upload(4)) < at(Copy(2)) && at(Copy(5)) < at(Shows(3)));
    }

    #[test]
    fn a_shows_is_never_planned_before_its_textures_copies_and_uploads() {
        let (a, b, c) = (t(1), t(2), t(3));
        let ops: Ops = vec![shows(1, &b), up(&b, 1), copy(&a, &b), shows(2, &c), copy(&b, &c), up(&c, 1)];
        let p = plan(&ops, fresh_all);
        let first_show = p.steps.iter().position(|s| matches!(s, Shows(_))).expect("shows");
        assert!(p.steps[first_show..].iter().all(|s| matches!(s, Shows(_))), "every show after every upload, copy and barrier");
        assert!(matches!(p.steps[first_show - 1], Barrier), "a memory dependency before the republish");
        assert_eq!(p.steps[first_show..], [Shows(0), Shows(3)], "shows in queue order");
    }

    #[test]
    fn the_budget_cuts_the_prefix_and_the_first_upload_always_goes() {
        let (a, b, c) = (t(1), t(2), t(3));
        let ops: Ops = vec![up(&a, 40), shows(1, &a), up(&b, 40), up(&c, 40), shows(3, &c)];
        let n = |budget| admit(ops.iter(), budget, |&b| b);
        assert_eq!(n(100), 3, "40 + 40 fit, the third upload does not: its show waits behind it");
        assert_eq!(n(120), 5);
        assert_eq!(n(80), 3);
        assert_eq!(n(10), 2, "the first upload goes though it is over the budget; the next is cut");
        assert_eq!(n(0), 2);
        let big: Ops = vec![up(&a, 1 << 40), up(&b, 1)];
        assert_eq!(admit(big.iter(), 1, |&b| b), 1);
        // Ops before the first upload cost nothing and always go.
        let lead: Ops = vec![copy(&a, &b), shows(1, &b), up(&c, 5)];
        assert_eq!(admit(lead.iter(), 0, |&b| b), 3);
        assert_eq!(admit(Ops::new().iter(), 0, |&b| b), 0);
    }
}

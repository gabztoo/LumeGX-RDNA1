//! What the title's mip hand-outs are for, for the memory report: a new texture, a level change of one that still has a
//! handle, or one that had given its last handle back; and how many ask for levels that were handed out before in this
//! run (what a store of the textures let go could answer at best, with no read and no upload). With it, the title's
//! stream pool as its mip jobs leave it: used, budget, starved.
//!
//! Counts only: nothing here changes what the title or the stream does. Its lock is a leaf.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};

use super::{handles, locked};

/// What names a texture for the whole run: its mip file's path hash, and its index in that file.
pub type Content = (u32, u32);

/// One texture's hand-outs.
#[derive(Debug, Default)]
struct Texture {
    /// Bit `n`: levels from `n` on were handed out.
    seen: u32,
    /// Handles out now.
    live: u32,
    /// The first level of the last hand-out or level change.
    first: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Hand-outs of a texture never handed out before.
    pub new: u64,
    /// Hand-outs of a texture that still has a handle: to more levels, to fewer, to the same.
    pub finer: u64,
    pub coarser: u64,
    pub same: u64,
    /// Hand-outs of a texture that had no handle left.
    pub back: u64,
    /// Hand-outs of a texture with no name.
    pub unnamed: u64,
    /// Of the named ones, those from a first level handed out before; the bytes of the whole sets among them.
    pub seen: u64,
    pub seen_bytes: u64,
    /// Releases of a texture's last handle.
    pub gone: u64,
}

#[derive(Default)]
struct Churn {
    textures: HashMap<Content, Texture>,
    handles: HashMap<u64, Content>,
    counts: Counts,
}

impl Churn {
    fn hand_out(&mut self, content: Option<Content>, handle: u64, first: u32, whole_bytes: u64) {
        let Some(content) = content else {
            self.counts.unnamed += 1;
            return;
        };
        let known = self.textures.contains_key(&content);
        let t = self.textures.entry(content).or_default();
        let c = &mut self.counts;
        match (known, t.live > 0) {
            (false, _) => c.new += 1,
            (true, false) => c.back += 1,
            (true, true) if first < t.first => c.finer += 1,
            (true, true) if first > t.first => c.coarser += 1,
            (true, true) => c.same += 1,
        }
        let bit = 1u32 << first.min(31);
        if t.seen & bit != 0 {
            c.seen += 1;
            c.seen_bytes += whole_bytes;
        }
        t.seen |= bit;
        t.first = first;
        t.live += 1;
        self.handles.insert(handle, content);
    }

    /// An in-place handle's levels changed.
    fn set_levels(&mut self, handle: u64, first: u32) {
        if let Some(t) = self.handles.get(&handle).and_then(|c| self.textures.get_mut(c)) {
            t.seen |= 1 << first.min(31);
            t.first = first;
        }
    }

    fn release(&mut self, handle: u64) {
        if let Some(t) = self.handles.remove(&handle).and_then(|c| self.textures.get_mut(&c)) {
            t.live -= 1;
            self.counts.gone += u64::from(t.live == 0);
        }
    }
}

static CHURN: LazyLock<Mutex<Churn>> = LazyLock::new(Default::default);

/// The title's stream pool at its last mip job, and over the jobs since the last report: the most used, the jobs, and
/// those with the title's starved byte set.
static USED: AtomicU64 = AtomicU64::new(0);
static BUDGET: AtomicU64 = AtomicU64::new(0);
static USED_MOST: AtomicU64 = AtomicU64::new(0);
static SAMPLES: AtomicU64 = AtomicU64::new(0);
static STARVED: AtomicU64 = AtomicU64::new(0);
/// Whether any sample was taken (a report before the first says nothing of the pool).
static SAMPLED: AtomicBool = AtomicBool::new(false);

/// `handle` was handed out from level `first`; `whole_bytes` the size of a whole set, 0 for an in-place one.
pub fn handed_out(content: Option<Content>, handle: u64, first: u32, whole_bytes: u64) {
    if handles::parts(handle).is_some() {
        locked(&CHURN).hand_out(content, handle, first, whole_bytes);
    }
}

pub fn levels_set(handle: u64, first: u32) {
    locked(&CHURN).set_levels(handle, first);
}

pub fn released(handle: u64) {
    locked(&CHURN).release(handle);
}

/// The title's stream pool as a mip job's release leaves it.
pub fn pool(used: u64, budget: u64, starved: bool) {
    USED.store(used, Relaxed);
    BUDGET.store(budget, Relaxed);
    USED_MOST.fetch_max(used, Relaxed);
    SAMPLES.fetch_add(1, Relaxed);
    STARVED.fetch_add(u64::from(starved), Relaxed);
    SAMPLED.store(true, Relaxed);
}

/// The line of the memory report: the hand-outs' counts since the start, the pool's since the last line.
pub fn report() {
    let (c, textures) = {
        let g = locked(&CHURN);
        (g.counts, g.textures.len())
    };
    let mib = |b: u64| b >> 20;
    tracing::info!(
        new = c.new,
        finer = c.finer,
        coarser = c.coarser,
        same = c.same,
        back = c.back,
        unnamed = c.unnamed,
        seen = c.seen,
        seen_mib = mib(c.seen_bytes),
        gone = c.gone,
        textures,
        pool_sampled = SAMPLED.load(Relaxed),
        pool_used_mib = mib(USED.load(Relaxed)),
        pool_most_mib = mib(USED_MOST.swap(0, Relaxed)),
        pool_budget_mib = mib(BUDGET.load(Relaxed)),
        pool_releases = SAMPLES.swap(0, Relaxed),
        pool_starved = STARVED.swap(0, Relaxed),
        "lgx stream churn"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Option<Content> = Some((7, 1));

    #[test]
    fn a_level_change_is_told_from_a_texture_that_came_back() {
        let mut c = Churn::default();
        c.hand_out(A, 1, 3, 100);
        // The new handle is out before the old one goes, as the title's whole sets change.
        c.hand_out(A, 2, 2, 400);
        c.release(1);
        c.hand_out(A, 3, 3, 100);
        c.release(2);
        c.hand_out(A, 4, 3, 100);
        c.release(3);
        assert_eq!((c.counts.new, c.counts.finer, c.counts.coarser, c.counts.same, c.counts.back), (1, 1, 1, 1, 0));
        assert_eq!(c.counts.gone, 0);
        c.release(4);
        c.hand_out(A, 5, 2, 400);
        assert_eq!((c.counts.back, c.counts.gone), (1, 1));
    }

    #[test]
    fn levels_handed_out_before_are_counted_with_their_whole_bytes() {
        let mut c = Churn::default();
        c.hand_out(A, 1, 3, 100);
        c.hand_out(A, 2, 2, 400);
        assert_eq!((c.counts.seen, c.counts.seen_bytes), (0, 0));
        c.hand_out(A, 3, 3, 100);
        c.hand_out(A, 4, 2, 0);
        assert_eq!((c.counts.seen, c.counts.seen_bytes), (2, 100));
        // Another texture's levels are its own.
        c.hand_out(Some((7, 2)), 5, 3, 100);
        assert_eq!((c.counts.new, c.counts.seen), (2, 2));
    }

    #[test]
    fn an_in_place_change_moves_the_level_the_next_hand_out_is_told_from() {
        let mut c = Churn::default();
        c.hand_out(A, 1, 3, 0);
        c.set_levels(1, 1);
        c.hand_out(A, 2, 2, 0);
        assert_eq!((c.counts.finer, c.counts.coarser), (0, 1));
        c.hand_out(A, 3, 1, 0);
        assert_eq!(c.counts.seen, 1);
    }

    #[test]
    fn a_texture_with_no_name_and_a_handle_not_known_leave_the_rest_alone() {
        let mut c = Churn::default();
        c.hand_out(None, 1, 0, 100);
        c.set_levels(1, 2);
        c.release(1);
        assert_eq!(c.counts, Counts { unnamed: 1, ..Counts::default() });
    }
}

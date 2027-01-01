//! What finds no room in the card's part of the title's heap ([`super::by_class`]) and is a buffer of the title's buffer
//! maker: card memory of its own at the title's addresses, beside the title's RAM. (Card memory cannot be mapped at an
//! address of our choice once the title runs, so the processor keeps its RAM there.)
//!
//! The bytes go to the card when the title says that they are written: ahead of the submission after the buffer was made,
//! with all that was written until then; from there on at each end of a lock it may write under, and ahead of a submission
//! while such a lock is open. The title's RAM holds every byte of such a buffer, so it goes up whole. It goes up once more
//! at its first view, or the first copy, index range or indirect argument in it. What a draw's own tables name is not looked
//! up for this: reading them back for each draw and dispatch cost far more than the frame itself.
//!
//! Of a buffer the card writes too, by its bind flags ([`card_writes_by`]), all goes up once, ahead of the submission after
//! it was made, before anything on the card can have written there; then only the range each write lock was
//! for, when it ends. The title never reads those (no read lock in any log of the other layer); what it reads back is made
//! as RAM and is never here. Nothing is watched, compared, sent again on a schedule, or copied back.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, RwLock};

/// Whether the card writes a buffer of these bind flags: through views, or by copies (`larp_gpu::bufobj` leaves the same
/// ones out of its class).
pub fn card_writes_by(bind: u16) -> bool {
    bind & 0x80 != 0 || matches!(bind, 0x104 | 0x108)
}

struct Buffer {
    len: u64,
    /// A view, copy, index range or indirect argument named it.
    used: bool,
    /// Locks open that may write.
    open: u32,
    /// The card writes here too: after the first time only what a lock was for goes up.
    shared: bool,
}

#[derive(Default)]
struct Buffers {
    all: BTreeMap<u64, Buffer>,
    /// Those that go up ahead of the next submission, and those with a lock open that the card only reads.
    due: BTreeSet<u64>,
    open: BTreeSet<u64>,
}

impl Buffers {
    fn holding(&mut self, at: u64) -> Option<(u64, &mut Buffer)> {
        self.all.range_mut(..=at).next_back().filter(|(s, b)| at < **s + b.len).map(|(&s, b)| (s, b))
    }

    /// A buffer was made. (One over the memory of another is that one's, whose locks tell.)
    fn made(&mut self, at: u64, len: u64, shared: bool) {
        if len != 0 && self.holding(at).is_none() {
            self.all.insert(at, Buffer { len, used: false, open: 0, shared });
            self.due.insert(at);
        }
    }

    /// The card is to write in `[at, at + len)`: whether that is news.
    fn card_writes(&mut self, at: u64, len: u64) -> bool {
        let mut news = false;
        for (s, b) in self.all.range_mut(..at.saturating_add(len)).rev().take_while(|(s, b)| **s + b.len > at) {
            news |= !std::mem::replace(&mut b.shared, true);
            self.open.remove(s);
        }
        news
    }

    /// `[at, at + len)` is named: at the first time what was written without a lock goes up too. (Not where the card
    /// writes, which may have done so by now.)
    fn used(&mut self, at: u64, len: u64) {
        for (&s, b) in self.all.range_mut(..at.saturating_add(len)).rev().take_while(|(s, b)| **s + b.len > at) {
            if !std::mem::replace(&mut b.used, true) && !b.shared {
                self.due.insert(s);
            }
        }
    }

    fn freed(&mut self, at: u64, len: u64) {
        let gone: Vec<u64> = self.all.range(at..at + len.max(1)).map(|(&s, _)| s).collect();
        for s in gone {
            self.all.remove(&s);
            self.due.remove(&s);
            self.open.remove(&s);
        }
    }

    fn locked(&mut self, at: u64) {
        if let Some((s, b)) = self.holding(at) {
            b.open += 1;
            if !b.shared {
                self.open.insert(s);
            }
        }
    }

    /// A lock of `len` bytes at `at` that may write ends (seen opened or not): the buffer goes up whole; of one the
    /// card writes too, what the lock was for.
    fn unlocked(&mut self, at: u64, len: u64) -> Option<(u64, u64)> {
        let (s, b) = self.holding(at)?;
        b.open = b.open.saturating_sub(1);
        let up = if b.shared { (at, len.min(s + b.len - at)) } else { (s, b.len) };
        if b.open == 0 {
            self.open.remove(&s);
        }
        (up.1 > 0).then_some(up)
    }

    /// What goes up ahead of a submission.
    fn ahead(&mut self) -> Vec<(u64, u64)> {
        // (The first bytes go up whoever writes next: nothing on the card has written there yet.)
        let mut up = std::mem::take(&mut self.due);
        up.extend(&self.open);
        up.into_iter().filter_map(|at| self.all.get(&at).map(|b| (at, b.len))).collect()
    }
}

static ANY: AtomicBool = AtomicBool::new(false);
static ZONES: RwLock<Vec<(u64, u64)>> = RwLock::new(Vec::new());
static BUFFERS: Mutex<Buffers> = Mutex::new(Buffers { all: BTreeMap::new(), due: BTreeSet::new(), open: BTreeSet::new() });
/// Bytes sent since the start.
static SENT: AtomicU64 = AtomicU64::new(0);

fn buffers() -> MutexGuard<'static, Buffers> {
    BUFFERS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the card sees memory of its own at `at`, beside the title's RAM.
pub fn holds(at: u64) -> bool {
    ANY.load(Ordering::Acquire) && ZONES.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(s, n)| s <= at && at < s + n)
}

/// What the card keeps free beside a zone: the budget is the system's word for what it will not move to RAM.
const SPARE: u64 = 256 << 20;

/// Gives `[at, at + len)` of the title's heap, whole steps of it, card memory of its own. False if some of it was handed
/// out before (the card sees RAM there already); `None` if the card has no room for it anywhere.
pub(super) fn zone(at: u64, len: u64) -> Option<bool> {
    let host = crate::host::vk_made()?;
    if !super::title().untouched(at, len) {
        return Some(false);
    }
    let budget = host.dev.caps.rebar_type.and_then(|ty| {
        let heap = host.dev.mem_props.memory_types[ty as usize].heap_index as usize;
        host.dev.heap_budgets().get(heap).copied()
    });
    if budget.is_none_or(|(used, budget, _)| budget.saturating_sub(used) < len + SPARE) {
        crate::obj::once!(warn, mib = len >> 20, ?budget, "lgx heap: the card has no room beside its part of the title's heap");
        return None;
    }
    match host.memory.shadow(at, len) {
        Ok(_) => {
            ZONES.write().unwrap_or_else(|e| e.into_inner()).push((at, len));
            ANY.store(true, Ordering::Release);
            tracing::warn!(at = format_args!("{at:#x}"), mib = len >> 20, "lgx heap: the card's part of the title's heap is full; more card memory, written when the title says so (a larger LGX_CARD_HEAP_MIB needs no copy)");
            Some(true)
        }
        Err(e) => {
            tracing::error!(mib = len >> 20, "lgx heap: no more card memory for the title's heap: {e}");
            None
        }
    }
}

/// The bytes go up, all of them when this returns. Under the lock of the buffers, which the caller lets go only then: whoever
/// finds nothing left to send, submits work that uses these bytes or frees the memory comes behind them. (The copy takes
/// the lock of the card's mappings, and nobody who holds that one asks for this one.)
fn send(_: &MutexGuard<'static, Buffers>, (at, len): (u64, u64)) {
    if let Some(host) = crate::host::vk_made() {
        host.memory.store(at, len);
        // (Card memory is write-combined: out of this processor's buffers too.)
        std::sync::atomic::fence(Ordering::SeqCst);
        SENT.fetch_add(len, Ordering::Relaxed);
    }
}

/// The title made a buffer of `len` bytes at `at` whose bind flags are `bind`.
pub fn made(at: u64, len: u64, bind: u16) {
    if !holds(at) {
        return;
    }
    let shared = card_writes_by(bind);
    buffers().made(at, len, shared);
    if shared {
        // (One made over the memory of another.)
        card_writes(at, len);
    }
}

/// The card is told to write in `[at, at + len)`: a copy's destination, or a view to write through. One
/// whose bind flags say otherwise is a surprise: the log says so, and the card's bytes stand but
/// where the title locks them to write. (The other layer never saw it: no buffer left its class in play.)
pub(crate) fn card_writes(at: u64, len: u64) {
    if holds(at) && buffers().card_writes(at, len) {
        super::proof::void("the card writes a buffer whose bind flags say that it does not");
        tracing::error!(at = format_args!("{at:#x}"), len, "lgx heap: the card writes a buffer whose bind flags say that it does not; the title's RAM does not get those bytes, and only what the title locks there goes up from now on");
    }
}

/// A view was made of `[at, at + len)`, or a copy, index range or indirect argument of a list names it.
pub fn viewed(at: u64, len: u64) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    // (Most ranges lie elsewhere: only these take the lock of the buffers.)
    if !ZONES.read().unwrap_or_else(|e| e.into_inner()).iter().any(|&(s, n)| s < at.saturating_add(len) && at < s + n) {
        return;
    }
    buffers().used(at, len);
}

pub(super) fn freed(at: u64, len: u64) {
    if holds(at) {
        buffers().freed(at, len);
    }
}

/// The title has a lock's pointer; `reads`: it may only read there.
pub fn locked(at: u64, reads: bool) {
    if !reads && holds(at) {
        buffers().locked(at);
    }
}

/// The title is about to give a lock back.
pub fn unlocked(at: u64, len: u64, reads: bool) {
    if !reads && holds(at) {
        let mut all = buffers();
        let up = all.unlocked(at, len);
        up.into_iter().for_each(|r| send(&all, r));
    }
}

/// The layer wrote there itself.
pub(super) fn written(at: u64, len: u64) {
    if holds(at) {
        send(&buffers(), (at, len));
    }
}

/// Ahead of the title's submissions. Two at a time: the second waits for what the first one took to send.
pub(crate) fn ahead() {
    if ANY.load(Ordering::Acquire) {
        let mut all = buffers();
        let up = all.ahead();
        up.into_iter().for_each(|r| send(&all, r));
    }
}

/// Bytes of card memory made here, and bytes sent, for the log.
pub(super) fn totals() -> (u64, u64) {
    (ZONES.read().unwrap_or_else(|e| e.into_inner()).iter().map(|z| z.1).sum(), SENT.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_goes_up_when_made_at_its_first_use_at_each_unlock_and_while_locked() {
        let mut b = Buffers::default();
        b.made(0x2000, 0x100, false);
        b.made(0x2040, 0x10, false);
        assert_eq!(b.ahead(), [(0x2000, 0x100)], "whoever names it later, the one over it not apart");
        assert!(b.ahead().is_empty(), "once");
        b.used(0x3000, 0x100);
        assert!(b.ahead().is_empty(), "somebody else's");
        b.used(0x20F0, 0x10);
        assert_eq!(b.ahead(), [(0x2000, 0x100)], "what was written without a lock until its first use");
        b.used(0x2000, 0x10);
        assert!(b.ahead().is_empty(), "the first use alone");
        b.locked(0x2010);
        assert_eq!(b.ahead(), [(0x2000, 0x100)]);
        assert_eq!(b.unlocked(0x2010, 4), Some((0x2000, 0x100)));
        assert!(b.ahead().is_empty());
        b.locked(0x2000);
        b.freed(0x2000, 0x100);
        assert!(b.ahead().is_empty() && b.unlocked(0x2000, 4).is_none());
    }

    #[test]
    fn what_the_card_writes_goes_up_once_and_then_by_locks() {
        let mut b = Buffers::default();
        b.made(0x1000, 0x100, false);
        b.locked(0x1000);
        assert!(!b.card_writes(0x1100, 0x100));
        // A view to write through, before anything went up: the first bytes still do, and once.
        assert!(b.card_writes(0x10F0, 0x100) && !b.card_writes(0x1000, 4), "said once");
        assert_eq!(b.ahead(), [(0x1000, 0x100)]);
        assert!(b.ahead().is_empty(), "not again, though the lock is open");
        assert_eq!(b.unlocked(0x1010, 0x20), Some((0x1010, 0x20)), "what the lock was for");
        assert_eq!(b.unlocked(0x10F0, 0x100), Some((0x10F0, 0x10)));
        // One whose flags say so is no surprise.
        b.made(0x3000, 0x100, true);
        assert!(!b.card_writes(0x3000, 0x100));
        assert_eq!(b.ahead(), [(0x3000, 0x100)]);
        b.used(0x3000, 4);
        assert!(b.ahead().is_empty(), "the card may have written there before a view of it was made");
    }

    #[test]
    fn the_bind_flags_say_who_writes() {
        assert_eq!([0x8u16, 0x88, 0x104, 0x108, 0x100].map(card_writes_by), [false, true, true, true, false]);
    }
}

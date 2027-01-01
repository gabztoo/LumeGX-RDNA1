//! `LGX_SHARED_POOLS`: command pools shared by the title's allocators.
//!
//! The title makes hundreds of command allocators and uses them in turn. With a `VkCommandPool` for each, every pool comes
//! to hold as much memory as its fullest use ever took, and the driver takes that in large steps, on the card where the
//! CPU sees all of it. Here an allocator owns no pool: each of its command buffers holds a lease on a pool many share.
//!
//! - A pool is used by one allocator's open list at a time (`holder`). All that list has open comes from it, also two
//!   command buffers at once (a mesh stream's batch and the part behind it): Vulkan forbids two threads in a pool, not
//!   two recordings. Once all of them are closed the pool takes the next list, up to `most` command buffers.
//! - A closed command buffer keeps its lease until its allocator is reset, by when the card is past it on every queue. So
//!   a list executed again without a reset is still there.
//! - One left open when its allocator is reset or freed keeps its lease, and the pool, until its list is closed, opened
//!   anew or freed: nobody else gets into a pool somebody may still record in.
//! - A pool without leases is reset and free. The last one freed is taken first, so few are in turn; one that nobody
//!   needed for [`IDLE`] is destroyed, which gives its memory back.
//! - Allocators that were never reset have pools of their own: the lists the title records once and executes all along
//!   would each hold back a pool of others.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use ash::vk;

use crate::host::Host;

/// Command buffers of a pool at most, but for those a list has open at once.
const MOST: usize = 32;
/// A free pool nobody took for so long goes.
const IDLE: Duration = Duration::from_secs(5);
/// Free pools that stay however long they lie there.
const SPARE: usize = 4;

/// Alive now, with the switch or without: the title's allocators, the command pools of their lists, and the command
/// buffers in those, in use or not.
pub static ALLOCATORS: AtomicUsize = AtomicUsize::new(0);
pub static POOLS: AtomicUsize = AtomicUsize::new(0);
pub static BUFFERS: AtomicUsize = AtomicUsize::new(0);

/// Command buffers to a pool; `None`: each allocator has its own pool.
fn asked() -> Option<usize> {
    static ASKED: OnceLock<Option<usize>> = OnceLock::new();
    *ASKED.get_or_init(|| match std::env::var("LGX_SHARED_POOLS").ok().and_then(|v| v.trim().parse().ok()) {
        Some(n @ 2..) => Some(n),
        _ => larp_core::switch::on("LGX_SHARED_POOLS").then_some(MOST),
    })
}

pub fn on() -> bool {
    asked().is_some()
}

struct Shared<P, C> {
    raw: P,
    /// Its command buffers; the first `used` were handed out since its reset.
    buffers: Vec<C>,
    used: usize,
    /// Of those, the ones not given back, and the ones still open.
    leases: usize,
    open: usize,
    /// Whose list is open in it.
    holder: Option<u64>,
    /// For allocators that were never reset.
    first: bool,
    /// Empty and being reset, or free: no list is put here by [`Model::open`]'s search.
    free: bool,
}

/// Who has what, apart from the driver. An owner is one allocator between two of its resets.
struct Model<P, C> {
    pools: Vec<Option<Shared<P, C>>>,
    /// Pools that were reset, by when; the last is taken first.
    free: Vec<(usize, Instant)>,
    /// Open command buffers: the pool and the owner.
    open: HashMap<C, (usize, u64)>,
    /// The pool of each closed command buffer of an owner.
    closed: HashMap<u64, Vec<usize>>,
    most: usize,
}

impl<P: Copy, C: Copy + Eq + Hash> Model<P, C> {
    fn new(most: usize) -> Self {
        Model { pools: Vec::new(), free: Vec::new(), open: HashMap::new(), closed: HashMap::new(), most }
    }

    /// A command buffer for `owner`, open from now on. `first`: its allocator was never reset. The driver is asked for a
    /// pool or a command buffer only where none is left.
    fn open(&mut self, owner: u64, first: bool, make: impl FnOnce() -> Option<P>, more: impl FnOnce(P) -> Option<C>) -> Option<C> {
        let live = || self.pools.iter().enumerate().filter_map(|(k, p)| Some((k, p.as_ref()?)));
        let held = live().find(|(_, p)| p.holder == Some(owner)).map(|(k, _)| k);
        // (The fullest, so that pools fill one after another and come back in that order.)
        let shared = || live().filter(|(_, p)| !p.free && p.holder.is_none() && p.first == first && p.used < self.most).max_by_key(|(_, p)| p.used).map(|(k, _)| k);
        let slot = match held.or_else(shared) {
            Some(k) => k,
            None => match self.free.pop() {
                Some((k, _)) => k,
                None => {
                    let new = Shared { raw: make()?, buffers: Vec::new(), used: 0, leases: 0, open: 0, holder: None, first, free: true };
                    let k = self.pools.iter().position(Option::is_none).unwrap_or(self.pools.len());
                    if k == self.pools.len() {
                        self.pools.push(None);
                    }
                    self.pools[k] = Some(new);
                    k
                }
            },
        };
        let p = self.pools[slot].as_mut()?;
        if p.used == p.buffers.len() {
            match more(p.raw) {
                Some(c) => p.buffers.push(c),
                None => {
                    // (A pool nobody has leases on goes back to the free ones.)
                    if p.free {
                        self.free.push((slot, Instant::now()));
                    }
                    return None;
                }
            }
        }
        let c = p.buffers[p.used];
        (p.used, p.leases, p.open) = (p.used + 1, p.leases + 1, p.open + 1);
        if std::mem::take(&mut p.free) {
            p.first = first;
        }
        p.holder = Some(owner);
        self.open.insert(c, (slot, owner));
        self.closed.entry(owner).or_default();
        Some(c)
    }

    /// `c` takes no more: its pool may have the next list. The pool to reset, if this was its last lease (its owner gave
    /// the others back before).
    fn close(&mut self, c: C) -> Option<(usize, P)> {
        let (slot, owner) = self.open.remove(&c)?;
        let p = self.pools[slot].as_mut()?;
        p.open -= 1;
        if p.open == 0 {
            p.holder = None;
        }
        match self.closed.get_mut(&owner) {
            Some(of) => {
                of.push(slot);
                None
            }
            None => self.give(slot),
        }
    }

    fn give(&mut self, slot: usize) -> Option<(usize, P)> {
        let p = self.pools[slot].as_mut()?;
        p.leases -= 1;
        p.free = p.leases == 0;
        p.free.then_some((slot, p.raw))
    }

    /// `owner` ends: its closed command buffers are done with. The pools to reset.
    fn give_back(&mut self, owner: u64) -> Vec<(usize, P)> {
        self.closed.remove(&owner).unwrap_or_default().into_iter().filter_map(|slot| self.give(slot)).collect()
    }

    /// A pool [`Model::close`] or [`Model::give_back`] named was reset.
    fn reset(&mut self, slot: usize, now: Instant) {
        if let Some(p) = self.pools[slot].as_mut() {
            p.used = 0;
            self.free.push((slot, now));
        }
    }

    /// Takes the pool out, with the number of its command buffers.
    fn remove(&mut self, slot: usize) -> Option<(P, usize)> {
        self.pools[slot].take().map(|p| (p.raw, p.buffers.len()))
    }

    /// The pool that has been free the longest, if it was for [`IDLE`] and others are there: to destroy.
    fn idle(&mut self, now: Instant) -> Option<(P, usize)> {
        let &(slot, since) = self.free.first()?;
        if self.free.len() <= SPARE || now.saturating_duration_since(since) < IDLE {
            return None;
        }
        self.free.remove(0);
        self.remove(slot)
    }
}

type Pools = Model<vk::CommandPool, vk::CommandBuffer>;

/// By the queue of the card the lists go to ([`crate::sub::card_of`]): a pool is of one family.
static SHARED: LazyLock<[Mutex<Pools>; 2]> = LazyLock::new(|| [(); 2].map(|_| Mutex::new(Model::new(asked().unwrap_or(MOST)))));

fn shared(card: usize) -> MutexGuard<'static, Pools> {
    SHARED[card].lock().unwrap_or_else(|e| e.into_inner())
}

/// A name for an allocator until its next reset.
pub(super) fn owner() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A command pool for the title's lists that go to queue `card` of the card.
pub(super) fn make_pool(host: &Host, card: usize) -> Option<vk::CommandPool> {
    // SAFETY: plain creation on a live device.
    let made = unsafe { host.dev.raw.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(host.dev.card_queue(card).family), None) };
    let pool = made.map_err(|e| tracing::error!(error = %e, "lgx: vkCreateCommandPool")).ok()?;
    POOLS.fetch_add(1, Ordering::Relaxed);
    Some(pool)
}

/// Destroys a pool with its `buffers` command buffers.
///
/// # Safety
/// The card is done with them, nobody records in them or resets the pool.
pub(super) unsafe fn destroy_pool(host: &Host, pool: vk::CommandPool, buffers: usize) {
    lgx_vk::queues::forget(pool);
    // SAFETY: per the caller.
    unsafe { host.dev.raw.destroy_command_pool(pool, None) };
    POOLS.fetch_sub(1, Ordering::Relaxed);
    BUFFERS.fetch_sub(buffers, Ordering::Relaxed);
}

/// A new command buffer of `pool`, which is for queue `card` of the card.
///
/// # Safety
/// The calling thread alone uses the pool.
pub(super) unsafe fn make_buffer(host: &Host, card: usize, pool: vk::CommandPool) -> Option<vk::CommandBuffer> {
    // SAFETY: a live pool, per the caller this thread's.
    match unsafe { host.dev.raw.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1)) } {
        Ok(v) => {
            BUFFERS.fetch_add(1, Ordering::Relaxed);
            if card == 1 {
                lgx_vk::queues::own(pool, v[0]);
            }
            Some(v[0])
        }
        Err(e) => {
            tracing::error!(error = %e, "lgx: vkAllocateCommandBuffers");
            None
        }
    }
}

/// A command buffer for a list of `owner`'s that goes to queue `card` of the card, not begun.
pub(super) fn open(host: &Host, card: usize, owner: u64, first: bool) -> Option<vk::CommandBuffer> {
    // SAFETY: the pool is this owner's while it has a list open in it, and its list is recorded by this thread.
    shared(card).open(owner, first, || make_pool(host, card), |pool| unsafe { make_buffer(host, card, pool) })
}

/// Nothing is recorded into `cb` any more: it was ended, or its list let it go as it was. Nothing for one that is not
/// open or not of these pools.
pub(crate) fn close(cb: vk::CommandBuffer) {
    if on() {
        let card = usize::from(lgx_vk::queues::is_compute(cb));
        let empty = shared(card).close(cb);
        reset(card, empty);
    }
}

/// The closed lists of `owner`, for queue `card` of the card, are done with: the card is past them, and none is executed
/// again.
pub(super) fn give_back(card: usize, owner: u64) {
    let empty = shared(card).give_back(owner);
    reset(card, empty);
    let old = shared(card).idle(Instant::now());
    if let (Some((pool, buffers)), Some(host)) = (old, super::device()) {
        // SAFETY: a free pool, just taken out: no lease, no other thread.
        unsafe { destroy_pool(host, pool, buffers) };
    }
}

/// Resets pools without leases, which nobody finds until they are among the free ones again.
fn reset(card: usize, empty: impl IntoIterator<Item = (usize, vk::CommandPool)>) {
    for (slot, pool) in empty {
        let Some(host) = super::device() else { return };
        // SAFETY: no lease is left: the card is past its command buffers, and no list records into one.
        match unsafe { host.dev.raw.reset_command_pool(pool, vk::CommandPoolResetFlags::empty()) } {
            Ok(()) => shared(card).reset(slot, Instant::now()),
            Err(e) => {
                tracing::error!(error = %e, "lgx: vkResetCommandPool");
                let gone = shared(card).remove(slot);
                if let Some((pool, buffers)) = gone {
                    // SAFETY: as above.
                    unsafe { destroy_pool(host, pool, buffers) };
                }
            }
        }
    }
}

/// A command buffer its list may drop unfinished: dropped, it is let go as it is ([`close`]).
pub(super) struct Unfinished(pub vk::CommandBuffer);

impl Drop for Unfinished {
    fn drop(&mut self) {
        close(self.0);
    }
}

/// A line of the memory report.
pub fn report() {
    let [title_allocators, command_pools, command_buffers] = [&ALLOCATORS, &POOLS, &BUFFERS].map(|n| n.load(Ordering::Relaxed));
    let (free, open) = if on() {
        [0, 1].map(shared).iter().fold((0, 0), |(free, open), s| (free + s.free.len(), open + s.open.len()))
    } else {
        (0, 0)
    };
    tracing::info!(title_allocators, command_pools, command_buffers, shared = on(), pools_free = free, buffers_open = open, "lgx mem: command memory of the title's lists");
}

#[cfg(test)]
mod tests;

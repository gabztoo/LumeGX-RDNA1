//! Contents of title texture objects there was no upload memory for
//! ([`super::feed`]): a video plane, a texture the title filled under a lock.
//! The title says once that it wrote them, so the host copy kept what it had
//! until the next write, or for good. They are owed: read again from title
//! memory ahead of a later submission there is memory for, unless a later event
//! brought them up, a host copy or resolve wrote the texture since, or the title
//! let it go.
//!
//! Not a target's or an unordered access texture's: what the card drew into one
//! since is not known here, and must not be written over.

use std::sync::Weak;

use super::*;
use crate::resource::HostTexture;

pub(super) struct Owed {
    /// Which refusal it is of: a payment that began before a newer one of the
    /// same texture read older bytes, and does not count for it.
    ticket: u64,
    address: u64,
    /// The title's texture (its address: it is not read by it).
    resource: usize,
    host: Weak<HostTexture>,
    layout: larp_formats::texture::Layout,
    footprints: Arc<Footprints>,
    runs: Vec<(u64, u64)>,
    from: u32,
}

/// How many are in [`Queue::owed`] (asked at every submission).
static OWES: AtomicU64 = AtomicU64::new(0);

/// The most title memory read for them ahead of one submission.
const AT_ONCE: u64 = 16 << 20;
/// As `crate::mips` asks where the rule for refused memory would never.
const ANYWAY_MS: u64 = 2_000;

/// The texture objects whose contents have not gone up yet, for want of upload
/// memory.
pub(crate) fn owed() -> u64 {
    OWES.load(Relaxed)
}

impl Owed {
    pub(super) fn new(
        address: u64,
        resource: crate::object::This,
        host: &Arc<HostTexture>,
        layout: larp_formats::texture::Layout,
        footprints: Arc<Footprints>,
        runs: Vec<(u64, u64)>,
        from: u32,
    ) -> Owed {
        static TICKET: AtomicU64 = AtomicU64::new(0);
        let ticket = TICKET.fetch_add(1, Relaxed);
        Owed { ticket, address, resource: resource as usize, host: Arc::downgrade(host), layout, footprints, runs, from }
    }

    fn is_of(&self, host: &Arc<HostTexture>) -> bool {
        std::ptr::eq(self.host.as_ptr(), Arc::as_ptr(host))
    }
}

impl Queue {
    /// `host`'s levels from `from` on are queued with bytes read since: what was
    /// owed of them is not any more.
    pub(super) fn paid(&mut self, host: &Arc<HostTexture>, from: u32) {
        if !self.owed.is_empty() {
            self.owed.retain(|o| !(o.is_of(host) && o.from >= from));
            OWES.store(self.owed.len() as u64, Relaxed);
        }
    }
}

/// `new` found no upload memory. Of one texture the one with more levels stays.
pub(super) fn owe(mut new: Owed) {
    /// `D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET`, `_DEPTH_STENCIL`, `_UNORDERED_ACCESS`.
    const CARD_WRITES: u32 = 0x7;
    if new.host.upgrade().is_none_or(|h| h.flags() & CARD_WRITES != 0) {
        return;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::warn!("texture events: no upload memory for a texture the title wrote; it goes up with a later submission (said once)");
    });
    with_queue(|q| {
        if let Some(at) = q.owed.iter().position(|o| std::ptr::eq(o.host.as_ptr(), new.host.as_ptr())) {
            let old = q.owed.swap_remove(at);
            if old.from < new.from {
                new = Owed { ticket: new.ticket, ..old };
            }
        }
        q.owed.push(new);
        OWES.store(q.owed.len() as u64, Relaxed);
    });
}

/// The title's texture `resource` is gone, or its contents are the host's from
/// now on.
pub(crate) fn over(resource: crate::object::This) {
    if OWES.load(Relaxed) != 0 {
        with_queue(|q| {
            q.owed.retain(|o| o.resource != resource as usize);
            OWES.store(q.owed.len() as u64, Relaxed);
        });
    }
}

/// Queues what is owed for the submission about to start, as far as upload
/// memory may be asked for and is had.
pub(super) fn pay() {
    if OWES.load(Relaxed) == 0 {
        return;
    }
    static ASKED: AtomicU64 = AtomicU64::new(0);
    let now = crate::shortmem::now_ms();
    if !crate::shortmem::may_ask(crate::shortmem::Of::Pc, ARENA) && now < ASKED.load(Relaxed) + ANYWAY_MS {
        return;
    }
    ASKED.store(now, Relaxed);
    let (mut up, mut bytes) = (0u64, 0);
    while bytes < AT_ONCE {
        // (Taken out for its turn, but for its ticket: an event meanwhile finds
        // it, and takes it back.)
        let Some(owed) = with_queue(|q| q.owed.first().map(Owed::again)) else { break };
        bytes += owed.runs.iter().map(|r| r.1).sum::<u64>();
        match owed.goes_up() {
            Some(true) => up += 1,
            Some(false) => {}
            None => break,
        }
    }
    static UP: AtomicU64 = AtomicU64::new(0);
    let up = UP.fetch_add(up, Relaxed) + up;
    if up > 0 && OWES.load(Relaxed) == 0 {
        UP.store(0, Relaxed);
        tracing::info!("texture events: textures of the title's that had no upload memory: {up} went up late, none waits");
    }
}

impl Owed {
    fn again(&self) -> Owed {
        Owed {
            host: self.host.clone(),
            layout: self.layout.clone(),
            footprints: self.footprints.clone(),
            runs: self.runs.clone(),
            ..*self
        }
    }

    /// Takes it off the queue's list: whether it was there still.
    fn take(&self, q: &mut Queue) -> bool {
        let before = q.owed.len();
        q.owed.retain(|o| o.ticket != self.ticket);
        OWES.store(q.owed.len() as u64, Relaxed);
        q.owed.len() < before
    }

    /// Reads it from title memory and queues it; false if it is not wanted any
    /// more, none with no upload memory.
    fn goes_up(&self) -> Option<bool> {
        let live = self.host.upgrade().filter(|h| {
            with_objects(|o| o.fed.get(&self.resource).is_some_and(|f| std::ptr::eq(f.host.as_ptr(), Arc::as_ptr(h))))
        });
        let Some(host) = live else {
            with_queue(|q| self.take(q));
            return Some(false);
        };
        let f = &self.footprints;
        let (buffer, offset, data) = upload_then(f.total, |_| true, |_, cut| cut)?;
        let size = self.layout.size as usize;
        let (detiled, _) = with_runs(self.address, size, &self.runs, Reader::Object, |tiled| {
            crate::texture::detile_into(&self.layout, tiled, data, f.total, &f.parts)
        });
        if !detiled {
            add(NOT_DETILED, 1);
        }
        let queued = with_queue(|q| {
            let goes = self.take(q) && detiled;
            if goes {
                q.objects.push(ObjectUpload { host: host.clone(), buffer, copies: f.copies(offset) });
            }
            goes
        });
        if queued && !host.feed() {
            ANY_FED.store(true, Relaxed);
        }
        Some(queued)
    }
}

#[cfg(test)]
mod tests;

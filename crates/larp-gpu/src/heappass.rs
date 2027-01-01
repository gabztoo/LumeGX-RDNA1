//! How the once-a-frame pass over the view heap's buffer views
//! (`crate::draw`'s `heap_buffers`) hands its refreshes to the list.
//!
//! `old`: a list of the copies, a list of the asks, a map of the copies that
//! are not write-watched, and a lock of the list for every copy only held.
//! `new`: each copy's range as the pass keeps it, straight into the list under
//! one lock (`HostList::defer_heap`). The same copies and ranges either way,
//! every frame.
//!
//! `LARP_HEAP_PASS_BATCH=old|new` (default `new`). A diagnostics build always
//! takes `old`.
//!
//! Nearly all of those copies, some 6,000 in the world, are only held for the list (the card's
//! buffer is the layer's: nothing to refresh), and they are nearly the same ones every frame. With
//! `new` they stand in one set that lists share ([`HeldSet`]): a list holds the set, by one
//! count, and beside it the copies that came since the set was made. A copy no slot shows any
//! more leaves with the next set, [`LEFT_PASSES`] passes later at most; lists that hold the old one
//! keep it as they kept the copies themselves. `LARP_HEAP_HELD_ONCE=0`: each list holds each copy.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

fn now() -> &'static AtomicBool {
    static NEW: OnceLock<AtomicBool> = OnceLock::new();
    NEW.get_or_init(|| {
        AtomicBool::new(match std::env::var("LARP_HEAP_PASS_BATCH").unwrap_or_default().trim() {
            "" | "new" => true,
            "old" => false,
            other => {
                tracing::warn!("LARP_HEAP_PASS_BATCH={other} is neither old nor new; new is used");
                true
            }
        })
    })
}

#[cfg(not(feature = "diagnostics"))]
pub(crate) fn batched() -> bool {
    now().load(Relaxed)
}

/// Whether lists share one set of the copies they only hold.
#[cfg(not(feature = "diagnostics"))]
pub(crate) fn held_once() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::perf_flags::speed_on("LARP_HEAP_HELD_ONCE"))
}

/// The passes a set stays with a copy in it that no slot shows any more.
pub(crate) const LEFT_PASSES: u32 = 8;
/// The copies no slot shows, and those come since, that a set is made anew for at once.
pub(crate) const LEFT_MOST: usize = 256;
pub(crate) const CAME_MOST: usize = 256;

type Copy = std::sync::Arc<crate::shadow::Shadow>;

/// Host copies held by who holds the set. Never changed once made.
#[derive(Default)]
pub(crate) struct HeldSet {
    copies: crate::host::FastMap<usize, Copy>,
    /// Those of buffer objects the title writes, whose lock may be open ([`HeldSet::open`]).
    uploaded: Vec<Copy>,
}

impl HeldSet {
    #[cfg(not(feature = "diagnostics"))]
    pub(crate) fn of<'a>(room: usize, copies: impl Iterator<Item = &'a Copy>) -> HeldSet {
        let mut set = HeldSet::default();
        set.copies.reserve(room);
        for copy in copies {
            if copy.uploads() {
                set.uploaded.push(copy.clone());
            }
            set.copies.insert(std::sync::Arc::as_ptr(copy) as usize, copy.clone());
        }
        set
    }

    pub(crate) fn has(&self, copy: usize) -> bool {
        self.copies.contains_key(&copy)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = usize> {
        self.copies.keys().copied()
    }

    /// The buffer objects among them with a write lock open now.
    #[cfg(not(feature = "diagnostics"))]
    pub(crate) fn open(&self) -> impl Iterator<Item = &std::sync::Arc<crate::bufobj::Object>> {
        self.uploaded.iter().filter_map(|copy| copy.open_upload())
    }
}

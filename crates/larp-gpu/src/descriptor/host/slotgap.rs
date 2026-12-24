//! What a slot of a buffer view shows from the title's write over it to the next look, for tests of lost cards.
//!
//! A buffer view that shaders pick by an index is made at the heap pass, once a frame. One written over a live one after
//! that frame's pass is met by the lists recorded behind it before it is made. They read the old view there
//! ([`HostHeap::make_from`]), where a null view gave zeros: bytes of another layout then, of which a program may work out
//! an offset into a root view, and those have no bounds.
//!
//! - `LARP_SLOT_NULL_FIRST=1`: the slot is null until the look. Lists in flight that pick it read zeros for a frame.
//! - `LARP_SLOT_STALE=1`, a diagnostic that makes the fault worse on purpose: the look is held back until [`LOOK`] frames
//!   after the write, and from frame [`FILL`] on, when the lists from before the write have run, the slot shows a
//!   buffer of [`BYTES`] everywhere, with the old view's format, length, stride and shift. The title's own data stays
//!   as it is. A draw that reads the slot through a table makes it at once, as ever.
//! - Both: held back as long, but null: what the wait alone does, without the bytes.
//!
//! Either says once a second at most how many slots it met.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use super::*;

/// The frames after the write from which the filled buffer is shown, and at which the slot is looked at again.
pub(super) const FILL: u64 = 4;
pub(super) const LOOK: u64 = 8;
/// What the filled buffer holds: a NaN, and as an offset or an index as far out as a signed one gets.
const BYTES: u32 = 0x7FFF_FFFF;
/// How long the filled buffer is.
const SIZE: u64 = 16 << 20;

/// Slots written over a live view, of them made null, those that showed the filled buffer, those looked at after a wait.
static MET: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The switches, and the slots that wait for their look.
#[derive(Default)]
pub(super) struct Gap {
    pub(super) null_first: bool,
    pub(super) stale: bool,
    held: Mutex<HashMap<u32, Held>>,
}

struct Held {
    /// The frame of the first write.
    since: u64,
    /// The view the slot shows.
    old: View,
    filled: bool,
}

impl Gap {
    pub(super) fn from_env() -> Gap {
        let on = |name| std::env::var(name).is_ok_and(|v| v.trim() == "1");
        let gap = Gap { null_first: on("LARP_SLOT_NULL_FIRST"), stale: on("LARP_SLOT_STALE"), ..Gap::default() };
        if gap.null_first {
            tracing::info!("view slots: one written over a live buffer view is null until its look (LARP_SLOT_NULL_FIRST)");
        }
        if gap.stale {
            tracing::warn!(
                "view slots: a test that can lose the card: one written over a live buffer view is looked at {LOOK} frames \
                 late{} (LARP_SLOT_STALE)",
                if gap.null_first { "" } else { ", and shows bytes of 0x7fffffff meanwhile" }
            );
        }
        gap
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<u32, Held>> {
        self.held.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Slot `index`, which shows `old`, was written over with another buffer view: whether it is to be null until its look.
    pub(super) fn written_over(&self, index: u32, frame: u64, old: impl FnOnce() -> View) -> bool {
        if self.null_first || self.stale {
            MET[0].fetch_add(1, Relaxed);
            MET[1].fetch_add(u64::from(self.null_first), Relaxed);
        }
        if self.stale {
            self.held().entry(index).or_insert_with(|| Held { since: frame, old: old(), filled: false });
        }
        self.null_first
    }

    /// Slot `index` was made, freed or made null: it waits no more.
    pub(super) fn over(&self, index: u32) {
        if self.stale {
            self.held().remove(&index);
        }
    }

    pub(super) fn holds(&self, index: u32) -> bool {
        self.stale && self.held().contains_key(&index)
    }
}

impl HostHeap {
    /// Whether the look at slot `index` is held back (`LARP_SLOT_STALE`).
    pub(crate) fn look_waits(&self, index: u32) -> bool {
        self.gap.holds(index)
    }

    /// As the changed slots are asked for in `frame`: those whose wait is over, and the filled buffer where it is due.
    pub(super) fn gap_step(&self, frame: u64) -> Vec<u32> {
        let mut due = Vec::new();
        if self.gap.stale {
            let mut fill = Vec::new();
            self.gap.held().retain(|&index, held| {
                let age = frame.saturating_sub(held.since);
                if age >= LOOK {
                    due.push(index);
                } else if age >= FILL && !held.filled {
                    fill.push(index);
                }
                age < LOOK
            });
            MET[3].fetch_add(due.len() as u64, Relaxed);
            for index in fill {
                self.show_filled(index);
            }
        }
        if self.gap.stale || self.gap.null_first {
            say();
        }
        due
    }

    /// Slot `index`, still waiting and showing the old view, shows the filled buffer as that view would.
    fn show_filled(&self, index: u32) {
        let _stripe = self.made_locks[(index as usize) & (MADE_STRIPES - 1)].0.lock().unwrap_or_else(|e| e.into_inner());
        let old = match self.gap.held().get_mut(&index) {
            Some(held) if !held.filled => {
                held.filled = true;
                held.old.clone()
            }
            _ => return,
        };
        if !self.reads_buffer(index) || self.buffer_slot_waits(index) {
            return;
        }
        if let Some(buffer) = filled()
            && let Some(desc) = desc_like(&old)
            && let Some(host) = host()
        {
            // (`crate::byteviews` asks for an element's bytes.)
            crate::byteviews::srv(&host.device, buffer, &desc, element_size(&desc), self.cpu(index));
            self.keep(index, Some(buffer.clone().into()));
            MET[2].fetch_add(1, Relaxed);
        }
    }
}

/// The view of the filled buffer from its start, in the kind and length of `old` as [`buffer_srv_on`] makes it.
fn desc_like(old: &View) -> Option<D3D12_SHADER_RESOURCE_VIEW_DESC> {
    let words: &[u32; 10] = match old {
        View::Shader(_, Some(desc)) => desc,
        View::Placed(false, _, desc) => desc[..10].try_into().ok()?,
        _ => return None,
    };
    let mut desc = srv_desc(words);
    let element = element_size(&desc);
    // SAFETY: a buffer view's union member.
    let b = unsafe { desc.Anonymous.Buffer };
    let raw = b.StructureByteStride > 0 || b.Flags.0 & D3D12_BUFFER_SRV_FLAG_RAW.0 != 0;
    let count = u64::from(b.NumElements).min(SIZE / element.max(1));
    desc.Format = if raw { DXGI_FORMAT_R32_TYPELESS } else { typeless_as_float(desc.Format).unwrap_or(desc.Format) };
    desc.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
    desc.Anonymous.Buffer = D3D12_BUFFER_SRV {
        FirstElement: 0,
        // (With the bytes a raw view begins early by.)
        NumElements: if raw { (count * element / 4 + 3).min(SIZE / 4) as u32 } else { count as u32 },
        StructureByteStride: 0,
        Flags: if raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
    };
    // SAFETY: as above.
    let b = unsafe { desc.Anonymous.Buffer };
    buffer_view_ok(desc.Format, 0, b.NumElements, 0, raw, SIZE, |f| super::typed_buffer(f, false)).then_some(desc)
}

fn filled() -> Option<&'static ID3D12Resource> {
    static FILLED: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    FILLED
        .get_or_init(|| {
            let (buffer, data) = host()?.upload_buffer(crate::hostmem::Pool::Bind, SIZE)?;
            // SAFETY: the buffer's whole mapping, which nothing else knows yet.
            unsafe { std::slice::from_raw_parts_mut(data.cast::<u32>(), SIZE as usize / 4) }.fill(BYTES);
            Some(buffer)
        })
        .as_ref()
}

/// The counts, where they changed, once a second at most.
fn say() {
    static SAID: Mutex<Option<(std::time::Instant, [u64; 4])>> = Mutex::new(None);
    let now = [0, 1, 2, 3].map(|n: usize| MET[n].load(Relaxed));
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.map_or(now == [0; 4], |(at, was)| was == now || at.elapsed().as_secs() < 1) {
        return;
    }
    *said = Some((std::time::Instant::now(), now));
    let [met, null, filled, looked] = now;
    tracing::info!(
        "view slots: {met} writes over a live buffer view so far, {null} made null until the look, {filled} slots shown full \
         of 0x7fffffff, {looked} looked at late"
    );
}

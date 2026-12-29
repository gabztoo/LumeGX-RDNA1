//! Which of our passes' view tables ([`super::TABLE`]) a list may still read (`LARP_PROBE_TABLE_CHECK=1`; off by default).
//!
//! The tables are a ring of [`super::SLOTS`] written again some eight frames on, with no look at whether the card is done
//! with them. The number of the submission a table goes with is not known when it is written: its list is recorded then
//! and sent later, or never. So a table is held by its list, which lets go what it holds once it has run, and a table
//! still held is passed over. With all of them held a further heap is made; none is ever waited for, as the list that
//! holds one may not be sent before the one being recorded.
//!
//! The usual cost is a lock, one count read and a small allocation for the list's hold; that is more than a compare, so
//! it is off. A list the title keeps idle holds its tables until it is used again, so there are more heaps than one.

use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

use super::{Pass, SLOTS, TABLE};
use crate::host::HostList;

/// Heaps of [`SLOTS`] tables made at the most, the pass's own among them.
const HEAPS_MOST: usize = 32;

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_PROBE_TABLE_CHECK").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("screen probes: a view table is written again only once the card is done with it (LARP_PROBE_TABLE_CHECK)");
        }
        on
    })
}

/// The tables by who holds them, taken in turn.
#[derive(Default)]
struct Ring {
    held: Vec<Arc<()>>,
    next: usize,
}

impl Ring {
    fn grow(&mut self, by: usize) {
        self.next = self.held.len();
        self.held.extend((0..by).map(|_| Arc::new(())));
    }

    /// The next table no list holds, and the hold for the list that takes it; None: all are held.
    fn take(&mut self) -> Option<(usize, Arc<()>)> {
        let len = self.held.len();
        // (`get_mut` and not the count alone: it sees all that was done before the last hold went.)
        let at = (0..len).map(|k| (self.next + k) % len).find(|&i| Arc::get_mut(&mut self.held[i]).is_some())?;
        self.next = (at + 1) % len;
        Some((at, self.held[at].clone()))
    }
}

/// The ring, and the heaps beside the pass's own.
#[derive(Default)]
pub(super) struct Tables {
    ring: Mutex<Ring>,
    more: Mutex<Vec<ID3D12DescriptorHeap>>,
}

pub(super) fn heap(device: &ID3D12Device) -> windows::core::Result<ID3D12DescriptorHeap> {
    // SAFETY: a plain creation.
    unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: SLOTS * TABLE,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        })
    }
}

impl Pass {
    /// The next table's slots for `list`, each made a null view of its kind: where the CPU writes them, and the card's
    /// address for [`super::bind`].
    pub(super) fn table_for(&self, list: &HostList, device: &ID3D12Device) -> (usize, u64) {
        if !on() {
            return self.table(device);
        }
        let Some((at, hold)) = self.free_table(device) else { return self.table(device) };
        list.hold(Box::new(hold));
        let slots = SLOTS as usize;
        let (cpu, gpu) = match at / slots {
            0 => (self.cpu, self.gpu),
            n => {
                let more = self.tables.more.lock().unwrap_or_else(|e| e.into_inner());
                // SAFETY: plain queries of a live heap.
                unsafe { (more[n - 1].GetCPUDescriptorHandleForHeapStart().ptr, more[n - 1].GetGPUDescriptorHandleForHeapStart().ptr) }
            }
        };
        self.nulled(device, cpu, gpu, (at % slots) as u32)
    }

    fn free_table(&self, device: &ID3D12Device) -> Option<(usize, Arc<()>)> {
        let mut ring = self.tables.ring.lock().unwrap_or_else(|e| e.into_inner());
        if ring.held.is_empty() {
            ring.grow(SLOTS as usize);
        }
        if let Some(taken) = ring.take() {
            return Some(taken);
        }
        let heaps = ring.held.len() / SLOTS as usize;
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!("screen probes: every view table is still held by a list; a further heap of them is made (said once)"));
        let made = (heaps < HEAPS_MOST).then(|| heap(device).ok()).flatten();
        let Some(made) = made else {
            static NONE: std::sync::Once = std::sync::Once::new();
            NONE.call_once(|| tracing::warn!(heaps, "screen probes: no further heap of view tables; the oldest is written again unchecked (said once)"));
            return None;
        };
        self.tables.more.lock().unwrap_or_else(|e| e.into_inner()).push(made);
        ring.grow(SLOTS as usize);
        ring.take()
    }

    /// The heap the table at card address `table` lies in.
    pub(super) fn heap_of(&self, table: u64) -> ID3D12DescriptorHeap {
        let bytes = u64::from(SLOTS * TABLE * self.step);
        let within = |start: u64| (start..start + bytes).contains(&table);
        if within(self.gpu) {
            return self.views.clone();
        }
        let more = self.tables.more.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: a plain query of a live heap.
        more.iter().find(|h| within(unsafe { h.GetGPUDescriptorHandleForHeapStart() }.ptr)).unwrap_or(&self.views).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_table_is_taken_again_once_its_list_let_go() {
        let mut ring = Ring::default();
        assert!(ring.take().is_none());
        ring.grow(3);
        let mut lists: Vec<_> = (0..3).map(|k| ring.take().filter(|t| t.0 == k).expect("in turn").1).collect();
        assert!(ring.take().is_none(), "all are held");
        // The one in the middle has run.
        drop(lists.remove(1));
        let (at, hold) = ring.take().expect("one is free");
        assert_eq!(at, 1);
        assert!(ring.take().is_none());
        // More are made, and taken before the old ones.
        ring.grow(3);
        let (fresh, _fresh) = ring.take().expect("a new one");
        assert_eq!(fresh, 3);
        // One freed behind the place is found by going round.
        drop(hold);
        let _rest = [ring.take().unwrap(), ring.take().unwrap()];
        assert_eq!(ring.take().map(|t| t.0), Some(1));
    }

    /// With every table held a further heap is made, and a table is bound from the heap it is in.
    #[test]
    fn a_further_heap_is_made_and_found() {
        let _one = crate::softdevice::one();
        let card = crate::screenprobes::worldcache::tests::Card::software();
        let pass = &card.pass;
        let holds: Vec<_> = (0..=SLOTS).map(|_| pass.free_table(&card.device).expect("a table")).collect();
        assert_eq!(holds.last().map(|h| h.0), Some(SLOTS as usize));
        let more = pass.tables.more.lock().unwrap().clone();
        assert_eq!(more.len(), 1);
        // SAFETY: a plain query.
        let start = unsafe { more[0].GetGPUDescriptorHandleForHeapStart() }.ptr;
        assert_eq!(pass.heap_of(start), more[0]);
        assert_eq!(pass.heap_of(pass.gpu + u64::from(TABLE * pass.step)), pass.views);
    }
}

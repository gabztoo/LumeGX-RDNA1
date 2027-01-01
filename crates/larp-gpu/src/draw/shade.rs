//! A second dispatch of the program the title lights its irradiance cache's hits with, over hits of our own
//! (`crate::screenprobes`, `LARP_SWRT_LIGHT=title`): bound as the title's own dispatch of it was, but for a few entries of one of
//! its tables, which name views of ours. The title's is noted as it is recorded; ours is recorded later in the same list, while the
//! tables it was bound with still stand.
use super::*;

/// The root parameter of the program's own table, whose entries ours take the place of (the other is the title's global one).
const OWN_TABLE: u8 = 1;

/// The title's dispatch: its pipeline, roots and tables.
struct Noted {
    pipeline: usize,
    heaps: [usize; 2],
    compute: Vec<Root>,
    tables: Vec<(u64, Described)>,
}

#[derive(Default)]
pub(super) struct OnState {
    noted: Option<Noted>,
    /// While ours is bound: the entries of [`OWN_TABLE`], and the slots of our views for them.
    own: Vec<(u32, u32)>,
}

impl OnState {
    pub(super) fn clear(&mut self) {
        self.noted = None;
        self.own.clear();
    }

    /// Whether ours is bound: some words stand in the place of a list's.
    pub(super) fn any(&self) -> bool {
        !self.own.is_empty()
    }

    /// The words that stand in the place of the list's for the table at root parameter `slot`: none but while ours is bound.
    pub(super) fn words(&self, slot: u8, compute: bool) -> Vec<(u32, u32)> {
        if self.own.is_empty() || slot != OWN_TABLE || !compute { Vec::new() } else { self.own.clone() }
    }
}

/// A view of ours for an entry.
pub(crate) enum OwnView {
    Srv(ID3D12Resource, D3D12_SHADER_RESOURCE_VIEW_DESC),
    Uav(ID3D12Resource, D3D12_UNORDERED_ACCESS_VIEW_DESC),
}

/// Whether the title's program is taken as run where ours would be, with nothing dispatched: a test without the title.
#[cfg(test)]
static STAND_IN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(test)]
pub(crate) fn shade_stand_in() -> bool {
    STAND_IN.load(std::sync::atomic::Ordering::Relaxed)
}
#[cfg(test)]
pub(crate) fn set_shade_stand_in() {
    STAND_IN.store(true, std::sync::atomic::Ordering::Relaxed);
}

impl State {
    /// The title has just dispatched its cache's light.
    pub(super) fn shade_noted(&mut self) {
        let tables = self.table_slots[1].iter().map(|t| (t.table, t.described)).collect();
        self.shade.noted = Some(Noted { pipeline: self.pipeline, heaps: self.heaps, compute: self.compute.clone(), tables });
    }

    /// The pipeline of the title's dispatch of it in this list, if there was one.
    pub(crate) fn shade_pipeline(&self) -> Option<&'static HostPipeline> {
        crate::pipeline::host_pipeline(self.shade.noted.as_ref()?.pipeline as This)
    }

    /// Ours: `pso`, a pipeline of the same root signature and bindings, over `args` (one dispatch at its start, by `signature`), with
    /// `views` at entries of its own table. False, with nothing dispatched, if it could not be bound. The list then has a state
    /// of its own ([`State::after_foreign`]).
    pub(crate) fn shade_ours(
        &mut self,
        list: &HostList,
        pso: &ID3D12PipelineState,
        views: &[(u32, OwnView)],
        (signature, args): (&ID3D12CommandSignature, &ID3D12Resource),
    ) -> bool {
        #[cfg(test)]
        if shade_stand_in() {
            self.after_foreign(list);
            return true;
        }
        let Some(noted) = self.shade.noted.take() else { return false };
        let Some(p) = crate::pipeline::host_pipeline(noted.pipeline as This) else { return false };
        self.after_foreign(list);
        // What the title has bound now, back in place below.
        let now = (self.pipeline, self.heaps, std::mem::replace(&mut self.compute, noted.compute.clone()));
        (self.pipeline, self.heaps) = (noted.pipeline, noted.heaps);
        let tables: Vec<(u64, Described)> = self.table_slots[1].iter().map(|t| (t.table, t.described)).collect();
        self.tables_of(&noted.tables);
        let bound = self.shade_views(views) && self.bind(list, p, true);
        self.shade.own.clear();
        if bound {
            crate::cardzones::own(list, "layer: title light, shade");
            // SAFETY: an open list with everything set; `pso` has the root signature just bound (the caller made it so), and
            // the list keeps what it uses.
            unsafe {
                list.list().SetPipelineState(pso);
                list.list().ExecuteIndirect(signature, 1, args, 0, None, 0);
            }
            list.keep(pso);
        }
        (self.pipeline, self.heaps, self.compute) = now;
        self.tables_of(&tables);
        self.shade.noted = Some(noted);
        self.after_foreign(list);
        bound
    }

    /// Puts `tables` at the compute root parameters: their lists are looked up anew.
    fn tables_of(&mut self, tables: &[(u64, Described)]) {
        for (slot, &(table, described)) in self.table_slots[1].iter_mut().zip(tables) {
            if (slot.table, slot.described) != (table, described) {
                (slot.table, slot.described) = (table, described);
                (slot.built.made, slot.built.prior) = (false, false);
                slot.direct.refilled();
            }
        }
    }

    /// Slots of the bound view heap for `views`, held as the list's other dynamic ones.
    fn shade_views(&mut self, views: &[(u32, OwnView)]) -> bool {
        let Some(device) = crate::host::host().map(|h| &h.device) else { return false };
        let Some(heap) = (self.heaps[0] != 0).then(|| crate::descriptor::heap(self.heaps[0] as This)) else { return false };
        let Some(host) = heap.host() else { return false };
        let key = std::ptr::from_ref(heap) as usize;
        for (entry, view) in views {
            let Some(index) = self.single(key, host) else { return false };
            // SAFETY: a free slot of the heap; live resources, which the caller's list keeps.
            unsafe {
                match view {
                    OwnView::Srv(r, desc) => device.CreateShaderResourceView(r, Some(desc), host.cpu(index)),
                    OwnView::Uav(r, desc) => device.CreateUnorderedAccessView(r, None::<&ID3D12Resource>, Some(desc), host.cpu(index)),
                }
            }
            host.set_shift(index, 0);
            self.shade.own.push((*entry, index));
        }
        true
    }
}

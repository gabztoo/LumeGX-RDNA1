//! What the native recorder borrows of a title list (`larp_native::border`): its host list with the draw state, for one
//! draw at a time.
//!
//! The title's draw is a call of the list's table for each thing that changed, each with the list looked up and its state
//! locked. Here one lock holds for the whole draw, and what the draw needs goes to the same setters. The draw itself goes to
//! the host list by a way of its own (`crate::draw::native`); what that does not take, and everything with
//! `LARP_NATIVE_BIND=0`, goes the way of every other pass.

use larp_native::border::{Bytes, Host, Lists, Why, Work};
use larp_native::cut::Kind;
use larp_native::row::{Row, Table};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use crate::draw::native::{self, Ran};
use crate::draw::{IndexView, State, VertexView};
use crate::host::HostList;
use crate::object::This;

/// For the recorder's line in the log.
pub use crate::draw::native::line;

/// The title's lists, lent to a recorder.
pub struct Lent;

/// One of them, for as long as a draw takes.
pub struct Open<'a> {
    list: &'a HostList,
    state: &'a mut State,
}

impl Lists for Lent {
    type Host<'a> = Open<'a>;

    fn with(&mut self, list: u64, f: impl FnOnce(&mut Open<'_>)) {
        let thin = super::thin_of(list as This);
        if thin.pending() {
            crate::thin::at_once(list as This, thin);
        }
        super::with_state_lazy_at(list as This, super::SITE_DRAW, |list, state| f(&mut Open { list, state }));
    }

    fn leave(&mut self, list: u64) {
        super::with_state(list as This, |_, state| state.own_tables_gone());
    }
}

impl Open<'_> {
    /// Gathered mesh executions run before what is not one of them.
    fn end_batch(&mut self, why: crate::meshsteps::Ctr) {
        crate::meshsteps::reason(why);
        self.state.flush_mesh(self.list);
    }
}

fn phase(kind: Kind) -> crate::phases::Kind {
    match kind {
        Kind::Draw | Kind::DrawIndexed => crate::phases::Kind::Draw,
        Kind::Mesh => crate::phases::Kind::Mesh,
        Kind::Dispatch | Kind::DispatchIndirect => crate::phases::Kind::Dispatch,
        _ => crate::phases::Kind::Indirect,
    }
}

impl Host for Open<'_> {
    fn topology(&mut self, topology: u32) {
        self.state.set_topology(self.list, topology);
    }

    fn pipeline(&mut self, object: u64) {
        crate::pipeline::bound(object as This);
        self.state.set_pipeline(object as This);
    }

    fn quad_mask(&mut self, mask: u64) {
        self.state.set_quad_mask(mask);
    }

    fn index_buffer(&mut self, indices: Bytes) {
        // (None bound: the list keeps what it has.)
        if indices.address != 0 {
            self.state.set_index_buffer(Some(&IndexView::of(indices.address, indices.size, indices.stride_or_format)));
        }
    }

    fn vertex_buffers(&mut self, vertices: &[Bytes]) {
        let mut views = [VertexView::default(); 16];
        for (view, b) in views.iter_mut().zip(vertices) {
            *view = VertexView::of(b.address, b.size, b.stride_or_format);
        }
        self.state.set_vertex_buffers(0, &views[..vertices.len().min(16)]);
    }

    fn stencil_ref(&mut self, reference: u32) {
        self.state.set_stencil_ref(self.list, reference);
    }

    fn blend_factor(&mut self, factor: &[f32; 4]) {
        self.state.set_blend_factor(self.list, Some(factor));
    }

    fn targets(&mut self, handles: &[u64], depth: u64) {
        // (The same handles may show other views by now: they are read again, as at each call of the title's.)
        self.end_batch(crate::meshsteps::Ctr::R_TARGETS);
        self.state.set_targets(self.list, handles, depth);
    }

    fn depth_bounds(&mut self, from: f32, to: f32) {
        self.state.set_depth_bounds(self.list, from, to);
    }

    fn scissor(&mut self, [left, top, right, bottom]: [i32; 4]) {
        self.state.set_scissors(self.list, &[RECT { left, top, right, bottom }]);
    }

    fn viewport(&mut self, [x, y, width, height, from, to]: [f32; 6]) {
        let viewport = D3D12_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: width, Height: height, MinDepth: from, MaxDepth: to };
        self.state.set_viewports(self.list, &[viewport]);
    }

    fn table(&mut self, row: &mut Row, i: usize, compute: bool) {
        match row.tables[i] {
            (slot, Table::Own { layout }) if native::on() => self.state.fill_native(self.list, compute, slot.into(), row, i, layout),
            (slot, Table::Own { layout }) => self.state.set_own_words(self.list, compute, slot.into(), row, i, layout),
            (slot, Table::Brought(table)) => self.state.set_table(compute, slot.into(), table),
            (_, Table::None) => {}
        }
    }

    fn root_view(&mut self, slot: u8, address: u64, unordered: bool, compute: bool) {
        let size = crate::rootsize::bound(compute, unordered, slot.into(), address).unwrap_or(0);
        self.state.set_view(compute, slot.into(), address, size);
    }

    fn constants(&mut self, slot: u8, words: &[u32], compute: bool) {
        self.state.set_constants(compute, slot.into(), words, 0);
    }

    fn draw(&mut self, row: &mut Row, work: Work) -> Result<(), Why> {
        if let Some(ran) = self.state.record(self.list, row, work) {
            self.recorded(work, ran);
            return Ok(());
        }
        if self.state.own_table_in_heap(!work.kind().draws()) {
            return Err(Why::TableInHeap);
        }
        // (An execution counts as a draw, whatever it runs, as on the title's way.)
        if work.kind() != Kind::Dispatch {
            super::count_draw();
        }
        crate::phases::command(phase(work.kind()));
        match work {
            Work::Vertices { vertices, instances, first } => {
                self.end_batch(crate::meshsteps::Ctr::R_DRAW);
                self.state.draw(self.list, vertices, instances, first, 0);
            }
            Work::Indices { indices, instances, first, base } => {
                self.end_batch(crate::meshsteps::Ctr::R_DRAW);
                self.state.draw_indexed(self.list, indices, instances, first, base, 0);
            }
            Work::Groups(groups) => self.state.dispatch_mesh(self.list, groups),
            Work::Dispatch([x, y, z]) => {
                super::count_dispatch();
                self.end_batch(crate::meshsteps::Ctr::R_DISPATCH);
                self.state.dispatch(self.list, x, y, z, false);
            }
            Work::Arguments { signature, buffer, offset, kind } => {
                let ran = self.indirect(signature as This, buffer as This, offset);
                if kind.draws() {
                    self.state.queried(self.list, ran);
                }
                if !ran {
                    super::INDIRECT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
        Ok(())
    }
}

impl Open<'_> {
    /// The counts of a command that went its own way, as below for the others.
    fn recorded(&mut self, work: Work, ran: Ran) {
        let kind = work.kind();
        if kind != Kind::Dispatch {
            super::count_draw();
        } else {
            super::count_dispatch();
        }
        crate::phases::command(phase(kind));
        let ran = match ran {
            Ran::Nothing => return,
            ran => ran == Ran::Recorded,
        };
        if kind.draws() {
            self.state.queried(self.list, ran);
        }
        if !ran {
            if matches!(work, Work::Arguments { .. }) {
                super::INDIRECT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            } else {
                self.list.counts.dropped();
            }
        }
    }

    /// One command of `signature`, whose arguments the card reads. False: dropped, as on the title's way.
    fn indirect(&mut self, signature: This, buffer: This, offset: u64) -> bool {
        let Some((stride, [[kind, ..]])) = crate::signature::layout(signature) else { return false };
        let Some((start, _)) = crate::resource::buffer_bytes(buffer) else { return false };
        // (A signature of a dispatch alone has a number of its own.)
        let kind = if *kind == 105 { 2 } else { *kind };
        self.state.execute_indirect(self.list, (kind, stride, 1), start as u64 + offset, None)
    }
}

//! What the native recorder borrows of a title list (`larp_native::border`, `LARP_NATIVE`): the list's own calls, for one
//! draw or dispatch at a time.
//!
//! The recorder stands in for the title's draw functions, which ask the title's context what changed, fill descriptor
//! tables and call the list for each thing. The calls it makes are those of [`super::calls`], in the title's order, so what
//! follows from them is as with the title's own.
//!
//! **Tables.** A program reads a table by a 32-bit address: 32 bytes a slot, the descriptor as the layer wrote it. The
//! recorder has them as copies of the views' own records, in memory of its own the card does not see. They are written once
//! for each fill into memory the list's allocator holds until the card is past it ([`super::table_blocks`]), as the title
//! writes its own into its ring. The recorder's row keeps the place, so that a table that stands is bound again without a copy.

use larp_native::border::{Bytes, Host, Lists, Why, Work};
use larp_native::row::{ENTRIES, Row, Table};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::state::{IndexBuffer, VertexBuffer};
use super::{calls, dispatch, draw, indirect};
use crate::obj::list::{is_list, state};
use crate::obj::{This, once};

/// Bytes of a descriptor in a table.
const SLOT: u64 = 32;

/// The title's lists, lent to a recorder.
pub struct Lent;

/// One of them, for as long as a draw takes; and whether a table of the draw's found no memory.
pub struct Open(This, bool);

impl Lists for Lent {
    type Host<'a> = Open;

    fn roots(&self) -> bool {
        true
    }

    fn with(&mut self, list: u64, f: impl FnOnce(&mut Open)) {
        let list = list as usize as This;
        if is_list(list) {
            f(&mut Open(list, false));
        }
    }

    /// Nothing to do: what the recorder set is what the title would have, and its tables stay the list's to its end.
    fn leave(&mut self, _: u64) {}
}

/// Own table `i` of `row` where the card reads it, in so many bytes of `memory` if it is nowhere yet; `None` without them.
fn placed(row: &mut Row, i: usize, memory: impl FnOnce(u64) -> Option<u64>) -> Option<u64> {
    if let Some(at) = row.placed(i) {
        return Some(at);
    }
    let (entries, slots) = row.entries(i);
    let at = memory(SLOT * slots.min(ENTRIES) as u64)?;
    for entry in entries {
        // SAFETY: an entry lies below the table's number of slots, and the memory is the recording list's alone until its
        // allocator's reset.
        unsafe { ((at + SLOT * u64::from(entry.at)) as *mut [u64; 4]).write(*row.record(i, entry.at)) };
    }
    row.place(i, at);
    Some(at)
}

impl Host for Open {
    fn topology(&mut self, topology: u32) {
        calls::set_topology(self.0, topology);
    }

    fn pipeline(&mut self, object: u64) {
        calls::set_pipeline(self.0, object as usize as This);
    }

    fn root(&mut self, signature: u64, compute: bool) {
        let signature = signature as usize as This;
        if compute { calls::set_compute_root(self.0, signature) } else { calls::set_graphics_root(self.0, signature) }
    }

    fn quad_mask(&mut self, mask: u64) {
        calls::set_quad_mask(self.0, mask);
    }

    fn index_buffer(&mut self, b: Bytes) {
        calls::set_index_buffer(self.0, &IndexBuffer { va: b.address, size: b.size, format: b.stride_or_format });
    }

    fn vertex_buffers(&mut self, vertices: &[Bytes]) {
        let mut views = [VertexBuffer::default(); 16];
        for (view, b) in views.iter_mut().zip(vertices) {
            *view = VertexBuffer { va: b.address, size: b.size, stride: b.stride_or_format };
        }
        calls::set_vertex_buffers(self.0, 0, vertices.len().min(16) as u32, views.as_ptr());
    }

    fn stencil_ref(&mut self, reference: u32) {
        calls::set_stencil_ref(self.0, reference);
    }

    fn blend_factor(&mut self, factor: &[f32; 4]) {
        calls::set_blend_factor(self.0, factor);
    }

    fn targets(&mut self, handles: &[u64], depth: u64) {
        let handles: [usize; 8] = std::array::from_fn(|k| handles.get(k).map_or(0, |&h| h as usize));
        let n = handles.iter().take_while(|&&h| h != 0).count();
        calls::set_targets(self.0, n as u32, handles.as_ptr(), 0, &(depth as usize));
    }

    fn depth_bounds(&mut self, from: f32, to: f32) {
        calls::set_depth_bounds(self.0, from, to);
    }

    fn scissor(&mut self, [left, top, right, bottom]: [i32; 4]) {
        calls::set_scissors(self.0, 1, &RECT { left, top, right, bottom });
    }

    fn viewport(&mut self, [x, y, width, height, from, to]: [f32; 6]) {
        let viewport = D3D12_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: width, Height: height, MinDepth: from, MaxDepth: to };
        calls::set_viewports(self.0, 1, &viewport);
    }

    fn table(&mut self, row: &mut Row, i: usize, compute: bool) {
        let (slot, at) = match row.tables[i] {
            (_, Table::None) => return,
            (slot, Table::Brought(at)) => (slot, at),
            (slot, Table::Own { .. }) => {
                let at = placed(row, i, |len| state(self.0).new_bytes(len));
                let Some(at) = at else {
                    // (The draw is left out. The next one that takes the table fills it anew.)
                    once!(warn, "lgx native recorder: no memory for a descriptor table");
                    row.tables[i].1 = Table::None;
                    self.1 = true;
                    return;
                };
                (slot, at)
            }
        };
        if compute { calls::compute_table(self.0, slot.into(), at) } else { calls::graphics_table(self.0, slot.into(), at) }
    }

    fn root_view(&mut self, slot: u8, address: u64, _unordered: bool, compute: bool) {
        if compute { calls::compute_view(self.0, slot.into(), address) } else { calls::graphics_view(self.0, slot.into(), address) }
    }

    fn constants(&mut self, slot: u8, words: &[u32], compute: bool) {
        let (slot, n) = (slot.into(), words.len() as u32);
        if compute {
            calls::compute_constants(self.0, slot, n, words.as_ptr(), 0);
        } else {
            calls::graphics_constants(self.0, slot, n, words.as_ptr(), 0);
        }
    }

    /// (What the layer cannot draw it leaves out and counts, as on the title's way: that is no reason to give a draw back.)
    fn draw(&mut self, _: &mut Row, work: Work) -> Result<(), Why> {
        if self.1 {
            const WHY: &str = "no memory for a descriptor table";
            let s = state(self.0);
            match work {
                Work::Dispatch(_) => drop(dispatch::skip::<()>(s, WHY)),
                _ => draw::skip(s, WHY),
            }
            return Ok(());
        }
        match work {
            Work::Vertices { vertices, instances, first } => draw::draw_instanced(self.0, vertices, instances, first, 0),
            Work::Indices { indices, instances, first, base } => draw::draw_indexed(self.0, indices, instances, first, base, 0),
            Work::Groups(groups) => draw::dispatch_mesh(self.0, groups, 1, 1),
            Work::Dispatch([x, y, z]) => dispatch::dispatch_direct(self.0, x, y, z),
            Work::Arguments { signature, buffer, offset, .. } => {
                indirect::execute_indirect(self.0, signature as usize as This, 1, buffer as usize as This, offset, std::ptr::null(), 0);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_native::context::Class;

    #[test]
    fn a_table_is_written_once_for_each_fill() {
        // Memory of the test: the card is not asked.
        let memory = Box::leak(vec![[0u64; 4]; 80].into_boxed_slice()).as_mut_ptr() as u64;
        let mut asked = Vec::new();
        let mut placed = |row: &mut Row| {
            super::placed(row, 1, |len| {
                asked.push(len);
                Some(memory + (asked.len() as u64 - 1) * SLOT * 40)
            })
            .unwrap()
        };
        let mut row = Row::default();
        let read = |at: u64, k: u64| {
            // SAFETY: the memory above.
            unsafe { ((at + SLOT * k) as *const [u64; 4]).read() }
        };
        row.begin(1, 40);
        row.put(1, Class::View, 5, 0, [7; 4]);
        row.put(1, Class::Constant, 9, 39, [8; 4]);
        let at = placed(&mut row);
        assert_eq!((read(at, 0), read(at, 39)), ([7; 4], [8; 4]));
        assert_eq!(placed(&mut row), at);
        // Filled anew: another place, and what a list may still read is as it was.
        row.begin(1, 40);
        row.put(1, Class::View, 5, 0, [9; 4]);
        let second = placed(&mut row);
        assert_eq!((read(at, 0), read(second, 0)), ([7; 4], [9; 4]));
        assert_eq!(asked, [SLOT * 40; 2]);
    }
}

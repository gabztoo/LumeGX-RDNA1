//! What a list's command buffer holds of what its draws and dispatches sent, so that they send only what changed
//! (`LGX_LEAN_DRAWS`; without it everything but the pipeline is sent every time). A new command buffer holds nothing:
//! [`ListState::record_into`] is the one place that forgets.

use std::ops::Range;
use std::sync::OnceLock;

use ash::vk;

use super::state::{IndexBuffer, ListState};
use crate::host::Host;
use crate::pso::spirv::{self, WORDS};

pub const LEAN: &str = "LGX_LEAN_DRAWS";

fn lean() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(LEAN))
}

/// Where the card finds a title index buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexPlace {
    /// The title's view of it.
    pub of: IndexBuffer,
    pub buffer: vk::Buffer,
    pub offset: u64,
    pub bytes: u64,
    pub ty: vk::IndexType,
}

pub struct Held {
    pub(super) lean: bool,
    pub(super) partial: bool,
    /// The push words, valid while the heaps' bindings are ([`ListState::heaps_set`]: what ends those ends these).
    push: Option<(vk::PipelineBindPoint, [u32; WORDS])>,
    index: Option<IndexPlace>,
    /// The place of the title's index buffer. The title may free and map memory between its lists, so it is looked up
    /// again after every `IASetIndexBuffer` and in every command buffer.
    pub(super) place: Option<IndexPlace>,
    /// The address of the title's vertex buffers' table, until it sets others.
    pub(super) table: Option<u32>,
}

impl Default for Held {
    fn default() -> Held {
        static PARTIAL: OnceLock<bool> = OnceLock::new();
        let partial = *PARTIAL.get_or_init(|| larp_core::switch::on("LGX_PUSH_RANGE"));
        Held { lean: lean(), partial, push: None, index: None, place: None, table: None }
    }
}

impl Held {
    pub(super) fn forget(&mut self) {
        *self = Held { lean: self.lean, partial: self.partial, ..Default::default() };
    }
}

/// Where bindings go: a command buffer of the card's, or a test's stand-in for one.
pub(super) trait Commands {
    fn pipeline(&mut self, point: vk::PipelineBindPoint, pipeline: vk::Pipeline);
    /// The push words, with the heaps bound first unless `bound` says they are.
    fn push(&mut self, bound: &mut bool, words: &[u32; WORDS], range: Range<usize>);
    fn index(&mut self, place: &IndexPlace);
}

/// A recording command buffer of the calling thread.
pub(super) struct Card<'a>(pub &'a Host, pub vk::CommandBuffer);

impl Commands for Card<'_> {
    fn pipeline(&mut self, point: vk::PipelineBindPoint, pipeline: vk::Pipeline) {
        // SAFETY: a recording command buffer of this thread; the pipeline lives for the run.
        unsafe { self.0.dev.raw.cmd_bind_pipeline(self.1, point, pipeline) };
    }

    fn push(&mut self, bound: &mut bool, words: &[u32; WORDS], range: Range<usize>) {
        spirv::send_range(self.0, self.1, bound, &mut { *words }, range);
    }

    fn index(&mut self, p: &IndexPlace) {
        // SAFETY: as above; the buffer is title memory's card view.
        unsafe { self.0.dev.m5.cmd_bind_index_buffer2(self.1, p.buffer, p.offset, p.bytes, p.ty) };
    }
}

impl ListState {
    pub(super) fn bind_pipeline(&mut self, to: &mut impl Commands, point: vk::PipelineBindPoint, pipeline: vk::Pipeline) {
        let raw = vk::Handle::as_raw(pipeline) as usize;
        let applied = if point == vk::PipelineBindPoint::COMPUTE { &mut self.c.applied } else { &mut self.g.applied };
        if std::mem::replace(applied, raw) != raw {
            to.pipeline(point, pipeline);
            self.stats.pso_sets += 1;
        }
    }

    /// Keep one update per command. Only trim the ends while the previous push data is still live.
    pub(super) fn send_words(&mut self, to: &mut impl Commands, point: vk::PipelineBindPoint, words: [u32; WORDS]) {
        let mut range = 0..WORDS;
        if self.heaps_set && let Some((prev, old)) = &self.held.push && *prev == point {
            if self.held.partial {
                let Some(first) = old.iter().zip(&words).position(|(a, b)| a != b) else { return };
                let equal_tail = old.iter().zip(&words).rev().take_while(|(a, b)| a == b).count();
                range = first..WORDS - equal_tail;
            } else if self.held.lean && old == &words {
                return;
            }
        }
        self.batch.push_words += range.len() as u64;
        to.push(&mut self.heaps_set, &words, range);
        self.held.push = Some((point, words));
        self.stats.user_sends += 1;
    }

    /// Where the card finds the title's index buffer; `look` looks it up.
    pub(super) fn index_place(&mut self, look: impl FnOnce(IndexBuffer) -> Option<IndexPlace>) -> Option<IndexPlace> {
        let known = self.held.place.filter(|p| self.held.lean && p.of == self.ib);
        self.held.place = known.or_else(|| look(self.ib));
        self.held.place
    }

    /// Binds the index buffer of a draw. (Every bind of one in a list's command buffer goes through here.)
    pub(super) fn bind_index(&mut self, to: &mut impl Commands, place: IndexPlace) {
        super::ledger::range("indices", self.ib.va, u64::from(self.ib.size));
        if self.held.lean && self.held.index == Some(place) {
            return;
        }
        to.index(&place);
        self.held.index = Some(place);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obj::root::RootLayout;
    use crate::obj::{IID_UNKNOWN, This, list};
    use crate::rec::state::VertexBuffer;
    use crate::rec::{calls, draw};

    /// A stand-in command buffer: what the card would have bound, and how often it was sent something.
    #[derive(Default)]
    struct Stub {
        pipelines: [vk::Pipeline; 2],
        heaps: bool,
        push: Option<[u32; WORDS]>,
        index: Option<IndexPlace>,
        sent: usize,
    }

    impl Commands for Stub {
        fn pipeline(&mut self, point: vk::PipelineBindPoint, pipeline: vk::Pipeline) {
            self.pipelines[usize::from(point == vk::PipelineBindPoint::COMPUTE)] = pipeline;
            self.sent += 1;
        }
        fn push(&mut self, bound: &mut bool, words: &[u32; WORDS], range: Range<usize>) {
            self.heaps |= !std::mem::replace(bound, true);
            assert!(self.heaps, "words sent with no heaps bound");
            if self.push.is_none() {
                assert_eq!(range, 0..WORDS);
            }
            self.push.get_or_insert([0; WORDS])[range.clone()].copy_from_slice(&words[range]);
            self.sent += 1;
        }
        fn index(&mut self, place: &IndexPlace) {
            self.index = Some(*place);
            self.sent += 1;
        }
    }

    /// What the card would run a draw or dispatch with: its pipeline, words, vertex buffers and index buffer.
    type Run = (vk::Pipeline, [u32; WORDS], Option<([[u32; 4]; 32], [u32; 32])>, Option<IndexPlace>);

    fn work(s: &mut ListState, to: &mut Stub, pipeline: u64, compute: bool, indexed: bool) -> Run {
        let point = if compute { vk::PipelineBindPoint::COMPUTE } else { vk::PipelineBindPoint::GRAPHICS };
        let look = |ib: IndexBuffer| Some(IndexPlace { of: ib, buffer: vk::Handle::from_raw(ib.va >> 16), offset: ib.va & 0xFFFF, bytes: ib.size.into(), ty: draw::index_type(ib.format) });
        let place = indexed.then(|| s.index_place(look).unwrap());
        let table = if compute { 0 } else { draw::buffer_table(s).unwrap() };
        s.bind_pipeline(to, point, vk::Handle::from_raw(pipeline));
        let user = if compute { s.c.user[..16].to_vec() } else { s.g.user[..32].to_vec() };
        s.send_words(to, point, draw::push_words(point, &user, table, 0));
        if let Some(place) = place {
            s.bind_index(to, place);
        }
        let mut words = to.push.unwrap();
        let buffers = (!compute).then(|| {
            let at = std::mem::take(&mut words[0]) as usize;
            // SAFETY: the table just written, or kept: title memory of this process, below 4 GiB.
            let t = unsafe { (at as *const spirv::VertexTable).read() };
            (t.sharps, t.bytes)
        });
        (to.pipelines[usize::from(compute)], words, buffers, to.index.filter(|_| indexed))
    }

    /// Random state calls of the title on two lists, one that sends everything and one that leaves out what its
    /// command buffer holds: every draw and dispatch runs with the same.
    #[test]
    fn what_is_left_out_is_what_the_card_holds() {
        crate::mem::title().reserve_g().unwrap();
        let lists: [This; 2] = std::array::from_fn(|_| {
            let (mut allocator, mut list): (This, This) = (std::ptr::null(), std::ptr::null());
            assert_eq!(list::create_allocator(std::ptr::null(), 0, &IID_UNKNOWN, &mut allocator), 0);
            assert_eq!(list::create_list(std::ptr::null(), 0, 0, allocator, std::ptr::null(), &IID_UNKNOWN, &mut list), 0);
            list
        });
        let layout = RootLayout::from_words(&[4, 2, 1]);
        for (k, &l) in lists.iter().enumerate() {
            let s = list::state(l);
            s.held.lean = k == 1;
            s.held.partial = k == 1;
            s.set_root(true, 0x1000, &layout);
            s.set_root(false, 0x1000, &layout);
        }
        let mut stubs = [Stub::default(), Stub::default()];
        let mut seed = 1u64;
        let mut random = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        let (mut pipelines, mut runs) = ([1, 1], 0);
        for step in 0..20_000 {
            let (what, a, b) = (random(16), random(3), random(3));
            if what == 0 {
                pipelines[a as usize % 2] = 1 + b;
            }
            let run = |(&l, to): (&This, &mut Stub)| {
                match what {
                    1 => calls::set_vertex_buffers(l, a as u32, 1, &VertexBuffer { va: 0x10_0000 * b, size: 256, stride: 16 }),
                    2 => calls::set_index_buffer(l, &IndexBuffer { va: 0x20_0000 + 0x100 * a, size: 64, format: if b == 0 { 42 } else { 57 } }),
                    3 => calls::graphics_constant(l, 0, a as u32, b as u32),
                    4 => calls::graphics_view(l, 1, a),
                    5 => calls::compute_constant(l, 0, a as u32, b as u32),
                    // A capping pass: its own compute pipeline, and push constants, which end the heaps and the words.
                    6 if a == 0 => {
                        let s = list::state(l);
                        s.c.resend();
                        s.heaps_set = false;
                        (to.pipelines[1], to.heaps, to.push) = (vk::Pipeline::null(), false, None);
                    }
                    // A cut.
                    7 if a == 0 => {
                        list::state(l).record_into(None);
                        *to = Stub { sent: to.sent, ..Default::default() };
                    }
                    8..=12 => return Some(work(list::state(l), to, pipelines[0], false, what > 9)),
                    13..=15 => return Some(work(list::state(l), to, pipelines[1], true, false)),
                    _ => {}
                }
                None
            };
            let got: Vec<Option<Run>> = lists.iter().zip(&mut stubs).map(run).collect();
            assert_eq!(got[0], got[1], "step {step}");
            runs += usize::from(got[0].is_some());
        }
        let [all, lean] = stubs.map(|s| s.sent);
        assert!(runs > 5_000 && lean * 4 < all * 3, "{runs} runs, {all} sent, {lean} with the filters");
    }
}

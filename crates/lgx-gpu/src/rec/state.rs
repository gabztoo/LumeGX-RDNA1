//! A title list's recording state: every title state call is a store here, and the draw path sends
//! only what changed ([`super::held`]). Touched by the one thread that records the list (the console's rule and
//! D3D12's), so plain fields and no locks.

use std::ptr::NonNull;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::RECT;
use ash::vk;
use windows::Win32::Graphics::Direct3D12::D3D12_VIEWPORT;

use super::gate::{Gate, Mark, Segment};
use crate::obj::pso::Packet;
use crate::obj::root::{MAX_PARAMS, RootLayout, SPILLED, Spill};

/// User words per bind point.
pub const USER_WORDS: usize = 96;
/// Vertex buffer slots.
pub const VERTEX_BUFFERS: usize = 32;

/// One bind point's state: graphics or compute.
#[derive(Clone)]
pub struct BindPoint {
    /// The title pipeline's packet, copied at `SetPipelineState`.
    pub packet: Packet,
    /// The title root signature bound (identity only).
    pub root: usize,
    /// First user word per root parameter ([`SPILLED`] for none).
    pub bases: [u8; MAX_PARAMS],
    /// The title's user words.
    pub user: [u32; USER_WORDS],
    /// Root parameters written since the root signature was set.
    pub given: u64,
    /// The host pipeline applied in this host list (identity).
    pub applied: usize,
    /// What of the root signature goes to the programs in memory: its words follow the stage's own in `user`.
    pub spill: Spill,
}

impl Default for BindPoint {
    fn default() -> Self {
        BindPoint {
            packet: [0; 8],
            root: 0,
            bases: [SPILLED; MAX_PARAMS],
            user: [0; USER_WORDS],
            given: 0,
            applied: 0,
            spill: Spill::default(),
        }
    }
}

impl BindPoint {
    /// A root signature: its bases replace the old ones.
    pub fn set_root(&mut self, root: usize, bases: &[u8; MAX_PARAMS], spill: Spill) {
        if self.root != root {
            self.root = root;
            self.bases = *bases;
            self.given = 0;
            self.spill = spill;
        }
    }

    /// Stores `words` at root parameter `param` from word `offset`. Words past the user words are dropped.
    /// Returns whether they were stored.
    #[inline]
    pub fn write(&mut self, param: u32, offset: u32, words: &[u32]) -> bool {
        let Some(&base) = self.bases.get(param as usize) else { return false };
        if base == SPILLED {
            return false;
        }
        let at = usize::from(base) + offset as usize;
        let Some(dst) = self.user.get_mut(at..at + words.len()) else { return false };
        dst.copy_from_slice(words);
        self.given |= 1 << param;
        true
    }

    /// A 64-bit root value (a root view's address) at `param`.
    #[inline]
    pub fn write64(&mut self, param: u32, value: u64) -> bool {
        self.write(param, 0, &[value as u32, (value >> 32) as u32])
    }

    /// The pipeline is bound again at the next draw or dispatch (another one was bound in between).
    pub fn resend(&mut self) {
        self.applied = 0;
    }
}

/// `D3D12_INDEX_BUFFER_VIEW`, as the title passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexBuffer {
    pub va: u64,
    pub size: u32,
    pub format: u32,
}

/// `D3D12_VERTEX_BUFFER_VIEW`, as the title passes it.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VertexBuffer {
    pub va: u64,
    pub size: u32,
    pub stride: u32,
}

/// A vertex buffer as a buffer V# (raw buffer form, base, stride, bytes, `dst_sel` xyzw, 32-bit float data,
/// out-of-bounds by bytes; the translator's vertex fetch decides what it reads).
pub fn vsharp(vb: &VertexBuffer) -> [u32; 4] {
    const DST_SEL_XYZW: u32 = 4 | (5 << 3) | (6 << 6) | (7 << 9);
    const FORMAT_32_FLOAT: u32 = 22 << 12;
    const OOB_RAW: u32 = 3 << 28;
    if vb.va == 0 {
        return [0; 4];
    }
    [vb.va as u32, ((vb.va >> 32) as u32 & 0xffff) | ((vb.stride & 0x3fff) << 16), vb.size, DST_SEL_XYZW | FORMAT_32_FLOAT | OOB_RAW]
}

/// Fixed state set by its own calls (the rest is in the pipeline: blend, rasterizer, depth-stencil).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedState {
    pub blend: [f32; 4],
    pub stencil: u32,
    /// Depth bounds `[min, max]` (D3D12's defaults 0 and 1).
    pub bounds: [f32; 2],
}

impl Default for FixedState {
    fn default() -> Self {
        FixedState { blend: [1.0; 4], stencil: 0, bounds: [0.0, 1.0] }
    }
}

/// Counters of one list (plain: one thread).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ListStats {
    pub calls: u64,
    pub draws: u64,
    /// Render passes begun for draws ([`super::pass`]).
    pub passes: u64,
    /// Title dispatches recorded.
    pub dispatches: u64,
    /// Draws and dispatches skipped: no host pipeline, no host list or target.
    pub skipped: u64,
    /// Times the user words went to the card.
    pub user_sends: u64,
    /// Host `SetPipelineState` calls.
    pub pso_sets: u64,
    /// Host calls of the draw path, draws included.
    pub host_calls: u64,
    /// Title memory waits, the cuts they made, and title memory writes.
    pub gates: u64,
    pub cuts: u64,
    pub writes: u64,
    /// Title barrier calls, and the host barrier calls they made.
    pub barriers: u64,
    pub host_barriers: u64,
    /// Render-target and depth clears recorded.
    pub clears: u64,
    /// Query begins and ends, resolves, predication sets and timestamps recorded.
    pub queries: u64,
    pub resolves: u64,
    pub predications: u64,
    pub timestamps: u64,
    /// Indirect calls run, and those refused (no host form, arguments no window holds).
    pub indirect: u64,
    pub indirect_refused: u64,
    /// Indirect calls whose records were given to a capping pass (those run, and those refused after it).
    pub indirect_records: u64,
    /// Title copies recorded, those refused, and the console's copies in place (nothing to record).
    pub copies: u64,
    pub copies_refused: u64,
    pub copies_in_place: u64,
}

/// A title list's recording state.
pub struct ListState {
    /// The host list recorded into; none without a host device or between submission and the next `Reset`. Read by
    /// [`ListState::outside`] and [`ListState::recording`]: a pass may be open in it.
    host: Option<vk::CommandBuffer>,
    /// Keeps the card objects the list may name, from its opening until its submission is out.
    pub(crate) open: Option<crate::mem::retire::Recording>,
    /// The driver refused to begin or end a command buffer: part of the list is lost, and its `Close` says so.
    pub(crate) broken: bool,
    /// What the list records with: the title keeps it alive, and records no other list on it meanwhile.
    pub(crate) allocator: Option<NonNull<super::AllocState>>,
    pub(super) drawing: super::pass::Drawing,
    /// What the command buffer holds of what draws and dispatches sent.
    pub(super) held: super::held::Held,
    /// The bound targets as last looked up.
    pub(super) bound: Option<super::draw::Bound>,
    /// The programs of the draw last prepared.
    pub(super) drawing_with: [crate::pso::key::Hash; 2],
    /// Where the title's black bars are, by the scene's last composite in this list.
    pub(crate) bars: Option<crate::obj::present::bars::Bars>,
    pub kind: u32,
    pub g: BindPoint,
    pub c: BindPoint,
    /// Title descriptor heaps from `SetDescriptorHeaps` (identity).
    pub heaps: [usize; 2],
    /// The title's vertex buffer views (title addresses).
    pub vbs: [VertexBuffer; VERTEX_BUFFERS],
    pub ib: IndexBuffer,
    /// Title RTV handles, count, DSV handle (0 = none).
    pub rts: [usize; 8],
    pub n_rt: u8,
    pub dsv: usize,
    pub viewports: [D3D12_VIEWPORT; 16],
    pub n_viewports: u8,
    pub scissors: [RECT; 16],
    pub n_scissors: u8,
    /// The title's `D3D_PRIMITIVE_TOPOLOGY`.
    pub topology: u32,
    pub fixed: FixedState,
    /// The quad sample mask (+0x470 newer); all set by default. Not applied: draws are whole.
    pub quad: u64,
    /// The number of threads the next dispatch asks for, if it counts them.
    pub threads: Option<[u32; 3]>,
    /// The command buffer has the heaps bound, and the push words last sent. Push constants end both.
    pub heaps_set: bool,
    pub stats: ListStats,
    pub(crate) batch: BatchStats,
    /// Host lists closed at cuts, in order, each with the gates served before it.
    pub segs: Vec<Segment>,
    /// The gates in front of the host list recording now.
    pub gates: Vec<Gate>,
    /// Work (a draw, a dispatch, a write) was recorded into the host list recording now.
    pub work: bool,
    /// Title writes recorded since the last cut, registered when the part they are in is sent.
    pub marks: Vec<Mark>,
    /// The pass that caps the records of the indirect calls recorded now ([`super::capped`]).
    pub capped: super::capped::Capped,
    /// Mesh programs that run ahead of their draws ([`super::stream`]).
    pub stream: super::stream::Streams,
    /// A texture barrier was recorded (a layout change: the list is more than a wait).
    pub texture_barriers: bool,
    /// Images the title's CPU reads that the list has left in a state the card writes in ([`super::home::note`]).
    pub cpu_due: Vec<Arc<crate::tex::CardImage>>,
    /// Images its barriers name that no title object of the list keeps ([`super::named::loose`]): until its reset.
    pub names: Vec<Arc<crate::tex::CardImage>>,
    /// What the last submission took, kept for an execution of the closed list again without a reset.
    pub kept: Option<Kept>,
    /// Why the last draw or dispatch was skipped (set on the skip paths only; read by the frame dump).
    pub skip: &'static str,
    /// The skips not yet told to the run's count.
    pub(super) skips: super::skips::Skips,
    /// The title's occlusion queries ([`super::occlusion`]).
    pub(super) queries: super::occlusion::Queries,
    /// What it does with textures that share memory (`LGX_TARGET_POOL_CHECK`).
    pub(crate) lives: Vec<crate::mem::target_pool::check::Event>,
}

/// Where a kept recording last went: nowhere, into a submission not sent yet (held in the line), or sent, done once
/// the card passes a point of a host queue.
#[derive(Debug, Clone, Copy, Default)]
enum At {
    #[default]
    Idle,
    Pending,
    Sent(u32, u64),
}

/// Where a kept recording last went (a command buffer must not run twice at once).
#[derive(Debug, Default)]
pub struct Track(Mutex<TrackState>);

#[derive(Debug, Default)]
struct TrackState {
    at: At,
}

impl Track {
    fn state(&self) -> std::sync::MutexGuard<'_, TrackState> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Taken into a submission.
    pub fn taken(&self) {
        self.state().at = At::Pending;
    }

    /// Sent to host queue `queue`; done once the card passes `point`. Lists retired while it waited go to the pool.
    pub fn sent(&self, queue: u32, point: u64) {
        self.state().at = At::Sent(queue, point);
    }

    /// Whether no execution of it runs, waiting up to `timeout` for a sent one.
    pub fn idle(&self, timeout: Duration) -> bool {
        let at = self.state().at;
        match at {
            At::Idle => true,
            At::Pending => false,
            At::Sent(queue, point) => crate::obj::host().map_or(true, |h| h.reached(queue, point, timeout)),
        }
    }
}

/// A submitted list, kept until the title list's `Reset` (D3D12 and the console execute a closed list again as
/// recorded). Only kept for a recording that holds no scratch chunks, and valid while its allocator has not been
/// reset since (`generation`).
pub struct Kept {
    /// The submitted host lists; none for a wait ([`Kept::wait`]).
    pub segs: Vec<Segment>,
    pub generation: u64,
    pub track: Arc<Track>,
    /// The list holds global barriers at most (one host list, no gates, no work, no texture barrier): it is a full
    /// wait for earlier work, sent as the queue's own full barrier, not as a host list.
    pub wait: bool,
}

impl Kept {
    /// Forgotten: its command buffers belong to the allocator's pool, which reclaims them at its reset.
    pub fn retire(self, _kind: u32) {}
}

impl ListState {
    pub fn new(kind: u32) -> ListState {
        ListState {
            host: None,
            open: None,
            broken: false,
            allocator: None,
            drawing: Default::default(),
            held: Default::default(),
            bound: None,
            drawing_with: [[0; 32]; 2],
            bars: None,
            kind,
            g: BindPoint::default(),
            c: BindPoint::default(),
            heaps: [0; 2],
            vbs: [VertexBuffer::default(); VERTEX_BUFFERS],
            ib: IndexBuffer::default(),
            rts: [0; 8],
            n_rt: 0,
            dsv: 0,
            viewports: [D3D12_VIEWPORT::default(); 16],
            n_viewports: 0,
            scissors: [RECT::default(); 16],
            n_scissors: 0,
            topology: 0,
            fixed: FixedState::default(),
            quad: u64::MAX,
            threads: None,
            heaps_set: false,
            stats: ListStats::default(),
            batch: BatchStats::default(),
            segs: Vec::new(),
            gates: Vec::new(),
            work: false,
            marks: Vec::new(),
            cpu_due: Vec::new(),
            names: Vec::new(),
            capped: Default::default(),
            stream: Default::default(),
            texture_barriers: false,
            kept: None,
            skip: "",
            skips: Default::default(),
            queries: Default::default(),
            lives: Vec::new(),
        }
    }

    /// The list's command buffer, whether or not a pass is open in it: for a draw, or to see that there is one.
    pub fn recording(&self) -> Option<vk::CommandBuffer> {
        self.host
    }

    /// Records into `cb` from now on: a new command buffer, which holds nothing, or none.
    pub fn record_into(&mut self, cb: Option<vk::CommandBuffer>) {
        self.host = cb;
        self.rebaseline();
    }

    /// A fresh table for a draw or dispatch, the card's until the allocator's reset ([`super::table_blocks`]).
    pub(super) fn new_table(&self) -> Option<u64> {
        match self.allocator {
            // SAFETY: alive while this list records, and only this thread records on it.
            Some(a) => unsafe { a.as_ref().tables() }.table(),
            // (A test's list without an allocator: a block for the table, never given back.)
            None if cfg!(test) => super::table_blocks::Tables::default().table(),
            None => None,
        }
    }

    /// As [`ListState::new_table`], `len` bytes (at most [`super::table_blocks::MOST`]) on 64.
    pub(super) fn new_bytes(&self, len: u64) -> Option<u64> {
        match self.allocator {
            // SAFETY: as above.
            Some(a) => unsafe { a.as_ref().tables() }.bytes(len),
            None if cfg!(test) => super::table_blocks::Tables::default().bytes(len),
            None => None,
        }
    }

    /// The command buffer, no longer this list's, its pass ended.
    pub fn take_recording(&mut self) -> Option<vk::CommandBuffer> {
        let cb = self.outside();
        self.close_records();
        self.record_into(None);
        cb
    }

    /// What is written from here on may not be seen by the passes that run ahead of the work that asked for them: they
    /// take no more.
    pub fn close_records(&mut self) {
        self.capped.close();
        self.broken |= !self.stream.close();
    }

    /// Forgets what the command buffer holds, all of it: every binding goes out again at the next draw or dispatch. The
    /// title's own state stays.
    pub fn rebaseline(&mut self) {
        self.drawing = Default::default();
        self.held.forget();
        self.batch.last = None;
        self.skips.tell();
        self.heaps_set = false;
        self.capped = Default::default();
        self.g.resend();
        self.c.resend();
    }

    /// Title `Reset`: the state of a new list (D3D12 resets all state); the host list, resolver and counters stay.
    /// Segments of a list closed but never submitted go back to the pool, and so do the kept host lists of a submitted
    /// one (D3D12 lets a submitted list reset while it runs).
    pub fn reset(&mut self) {
        if let Some(k) = self.kept.take() {
            k.retire(self.kind);
        }
        self.segs.clear();
        let host = self.host.take();
        let stats = self.stats;
        *self = ListState::new(self.kind);
        self.host = host;
        self.stats = stats;
        self.batch.base = BatchStats::counts(&stats);
    }

    /// Root signature of `layout` at a bind point (`graphics` or compute).
    pub fn set_root(&mut self, graphics: bool, root: usize, layout: &RootLayout) {
        if graphics { self.g.set_root(root, &layout.gfx, layout.gfx_spill) } else { self.c.set_root(root, &layout.cs, layout.cs_spill) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_words_land_at_their_bases() {
        let layout = RootLayout::from_words(&[4, 2, 1]);
        let mut s = ListState::new(0);
        s.set_root(true, 0x1000, &layout);
        assert!(s.g.write(0, 1, &[7, 8]));
        assert!(s.g.write64(1, 0x1_2345_6789));
        assert!(s.g.write(2, 0, &[0xabcd]));
        assert!(!s.g.write(2, 90, &[1]), "past the user words");
        assert!(!s.g.write(5, 0, &[1]), "no such parameter");
        assert_eq!(&s.g.user[8..15], &[0, 7, 8, 0, 0x2345_6789, 1, 0xabcd]);
        assert_eq!(s.g.given, 0b111);
        // The same root signature again keeps the words; a reset clears them.
        s.set_root(true, 0x1000, &layout);
        assert_eq!(s.g.given, 0b111);
        s.reset();
        assert_eq!(s.g.user, [0; USER_WORDS]);
    }

    #[test]
    fn a_spill_all_root_stores_its_words_after_the_stages_own() {
        let all = RootLayout::with_flags(&[4], lgx_gpu_common::root::FORCE_MEMORY_BASED_ABI, 0);
        let mut s = ListState::new(0);
        s.set_root(true, 0x2000, &all);
        assert!(s.g.spill.all && !s.c.spill.any());
        assert!(s.g.write(0, 1, &[7]));
        assert_eq!((s.g.user[33], &s.g.user[..32]), (7, &[0; 32][..]));
        s.set_root(true, 0x3000, &RootLayout::from_words(&[4]));
        assert!(!s.g.spill.any());
    }

    #[test]
    fn a_new_command_buffer_holds_nothing() {
        let mut s = ListState::new(0);
        s.heaps_set = true;
        (s.g.applied, s.c.applied) = (6, 7);
        s.held.table = Some(8);
        s.g.user[3] = 9;
        s.record_into(None);
        assert!(!s.heaps_set && s.g.applied == 0 && s.c.applied == 0 && s.held.table.is_none());
        assert_eq!(s.g.user[3], 9, "the title's state stays");
    }

    #[test]
    fn vsharp_carries_base_stride_and_size() {
        let v = vsharp(&VertexBuffer { va: 0x0000_7fff_1234_5600, size: 4096, stride: 12 });
        assert_eq!(v[0], 0x1234_5600);
        assert_eq!(v[1], 0x7fff | (12 << 16));
        assert_eq!(v[2], 4096);
        assert_eq!(vsharp(&VertexBuffer::default()), [0; 4]);
    }
}

/// List-local diagnostics. Only closed lists publish, once, even if replayed.
/// Matching pipeline and user words is an upper bound. Dynamic state can still differ.
#[derive(Default)]
pub(crate) struct BatchStats {
    base: [u64; 3],
    pub push_words: u64,
    pub cap_passes: u64,
    pub cap_rows: u64,
    pub dispatch_commands: u64,
    mesh: u64,
    table_neighbors: u64,
    table_contiguous: u64,
    adjacent: u64,
    contiguous: u64,
    last: Option<([u64; 4], ash::vk::Buffer, u64)>,
}

impl BatchStats {
    fn counts(s: &ListStats) -> [u64; 3] {
        [s.pso_sets, s.user_sends, s.host_barriers]
    }

    pub fn mesh(&mut self, s: &ListStats, buffer: ash::vk::Buffer, at: u64, bytes: u64) {
        self.mesh += 1;
        let key = [s.draws, s.passes, s.pso_sets, s.user_sends];
        // An upper bound for moving per-draw words into a table. This does not
        // establish compatibility of dynamic state, queries, or shader inputs.
        if let Some((previous, buf, end)) = self.last && key[..3] == previous[..3] {
            let contiguous = u64::from(buf == buffer && at == end);
            self.table_neighbors += 1;
            self.table_contiguous += contiguous;
            if key[3] == previous[3] {
                self.adjacent += 1;
                self.contiguous += contiguous;
            }
        }
        self.last = Some(([s.draws + 1, s.passes, s.pso_sets, s.user_sends], buffer, at + bytes));
    }

    pub fn publish(&self, s: &ListStats) {
        use crate::counters::{Counter::*, add};
        let [p, u, b] = Self::counts(s);
        for (counter, value) in [
            (PipelineSets, p - self.base[0]), (UserSends, u - self.base[1]), (HostBarriers, b - self.base[2]),
            (PushWords, self.push_words), (CapPasses, self.cap_passes), (CapRows, self.cap_rows), (DispatchCommands, self.dispatch_commands),
            (MeshTableNeighbors, self.table_neighbors), (MeshTableContiguous, self.table_contiguous),
            (MeshCalls, self.mesh), (MeshAdjacent, self.adjacent), (MeshContiguous, self.contiguous),
        ] {
            if value != 0 {
                add(counter, value);
            }
        }
    }
}

#[test]
fn mesh_neighbors_require_the_same_pass_pipeline_words_and_consecutive_draws() {
    let mut list = ListState::new(0);
    for i in 0..7 {
        match i {
            2 => list.stats.passes += 1,
            3 => list.stats.pso_sets += 1,
            4 => list.stats.user_sends += 1,
            5 => list.stats.draws += 1,
            _ => {}
        }
        list.batch.mesh(&list.stats, ash::vk::Buffer::null(), if i == 6 { 256 } else { 32 * i }, 32);
        list.stats.draws += 1;
    }
    assert_eq!((list.batch.table_neighbors, list.batch.table_contiguous), (3, 2));
    list.rebaseline();
    assert!(list.batch.last.is_none());
    assert_eq!((list.batch.mesh, list.batch.adjacent, list.batch.contiguous), (7, 2, 1));
    list.reset();
    assert_eq!(list.batch.base, [1, 1, 0]);
    assert!(list.batch.last.is_none());
}

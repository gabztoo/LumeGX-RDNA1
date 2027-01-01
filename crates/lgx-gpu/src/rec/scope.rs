//! What a title barrier waits for on the card and what it holds back (`LGX_NARROW_BARRIERS`).
//!
//! Without the switch every title barrier is a full one. With it a barrier's sync and access before become the card
//! stages and writes it waits for, and those after the stages and accesses it holds back ([`uses`]): a compute program's
//! output is waited for without waiting for the pixels being drawn. Whatever is not in the table stays full.
//!
//! The title makes its barriers' values from 33 states of its own in two functions, 0x144E3A780 (sync) and
//! 0x144E3A820 (access), and ORs those of its global barriers together (0x140036550). All of them:
//!
//! | state | sync | access | here |
//! |---|---|---|---|
//! | 1 shader read | ALL_SHADING | SHADER_RESOURCE | reads in every shader stage |
//! | 2 other than pixel | COMPUTE, on a graphics list VERTEX too | SHADER_RESOURCE | reads there |
//! | 5 unordered | ALL_SHADING | UNORDERED_ACCESS | reads and writes in every shader stage |
//! | 6 indirect | EXECUTE_INDIRECT | INDIRECT_ARGUMENT | the card's fetch, and compute reads: [`super::capped`] copies the records first |
//! | 7 constants | ALL_SHADING | CONSTANT_BUFFER | reads in every shader stage |
//! | 8 indices | INDEX_INPUT | INDEX_BUFFER | the index fetch |
//! | 9 vertices | VERTEX_SHADING | VERTEX_BUFFER | reads in the vertex stages: programs fetch vertices by address |
//! | 10, 11 | ALL_SHADING, INDEX_INPUT | SHADER_RESOURCE with INDEX_BUFFER or VERTEX_BUFFER | both |
//! | 14, 29 target | RENDER_TARGET | RENDER_TARGET | the colour stage, reads and writes: a pass loads and stores |
//! | 15 to 18, 30 depth | DEPTH_STENCIL | DEPTH_STENCIL_WRITE or _READ | both depth stages, reads and writes: a pass that only tests stores too |
//! | 19 to 21 depth and shaders | ALL_SHADING, DEPTH_STENCIL or one of them | SHADER_RESOURCE, DEPTH_STENCIL_READ | both, also where the sync names the shaders alone |
//! | 24 to 27 copies | COPY | COPY_SOURCE or COPY_DEST | copies, reads and writes |
//! | 22, 28 nothing | NONE | NO_ACCESS | full: memory changes hands |
//! | 23, 32, 33 | PIXEL, RESOLVE | shading rate, resolves | full: the layer has neither |
//! | the rest | ALL | COMMON | full |

use ash::vk;
use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};

/// A set of the card's uses of memory.
pub type Uses = u32;

pub const INDIRECT: Uses = 1 << 0;
pub const INDEX: Uses = 1 << 1;
pub const VERTEX_READ: Uses = 1 << 2;
pub const VERTEX_WRITE: Uses = 1 << 3;
pub const PIXEL_READ: Uses = 1 << 4;
pub const PIXEL_WRITE: Uses = 1 << 5;
pub const COMPUTE_READ: Uses = 1 << 6;
pub const COMPUTE_WRITE: Uses = 1 << 7;
pub const COLOUR: Uses = 1 << 8;
pub const DEPTH: Uses = 1 << 9;
pub const COPY: Uses = 1 << 10;
/// Whatever has no name here.
const OTHER: Uses = 1 << 11;
pub const FULL: Uses = (1 << 12) - 1;

pub const READS: Uses = VERTEX_READ | PIXEL_READ | COMPUTE_READ;
const VERTEX: Uses = VERTEX_READ | VERTEX_WRITE;
const PIXEL: Uses = PIXEL_READ | PIXEL_WRITE;
const COMPUTE: Uses = COMPUTE_READ | COMPUTE_WRITE;
const SHADERS: Uses = VERTEX | PIXEL | COMPUTE;

/// Writes of programs, and uses as a target.
pub const STORES: Uses = VERTEX_WRITE | PIXEL_WRITE | COMPUTE_WRITE;
pub const TARGETS: Uses = COLOUR | DEPTH;

/// What a draw, and what a dispatch may use.
pub const DRAW: Uses = INDIRECT | INDEX | VERTEX | PIXEL | COLOUR | DEPTH;
pub const DISPATCH: Uses = INDIRECT | COMPUTE;

/// `D3D12_BARRIER_SYNC` bits.
const SYNC: [(u32, Uses); 9] = [
    (0x4, INDEX),
    (0x8, VERTEX),
    (0x10, PIXEL),
    (0x20, DEPTH),
    (0x40, COLOUR),
    (0x80, COMPUTE),
    (0x200, COPY),
    (0x800, INDIRECT),
    (0x1000, SHADERS),
];

/// `D3D12_BARRIER_ACCESS` bits: vertex and constant buffers are read by programs through addresses.
const ACCESS: [(u32, Uses); 11] = [
    (0x1, READS),
    (0x2, READS),
    (0x4, INDEX),
    (0x8, COLOUR),
    (0x10, SHADERS),
    (0x20, DEPTH),
    (0x40, DEPTH),
    (0x80, READS),
    (0x200, INDIRECT),
    (0x400, COPY),
    (0x800, COPY),
];

/// What the bits of `word` stand for; `None` for none, or one the table does not have.
fn of(table: &[(u32, Uses)], word: u32) -> Option<Uses> {
    let (known, all) = table.iter().filter(|(bit, _)| word & bit != 0).fold((0, 0), |(k, a), (bit, uses)| (k | bit, a | uses));
    (word != 0 && known == word).then_some(all)
}

/// The uses one side of a title barrier names by its `sync` and `access`, or [`FULL`].
pub fn uses(sync: u32, access: u32) -> Uses {
    let (Some(stages), Some(asked)) = (of(&SYNC, sync), of(&ACCESS, access)) else { return FULL };
    // The parts of the card with one use each count if either word names them. A shader stage has to be the sync's.
    let mut all = (stages | asked) & !SHADERS;
    match (stages & SHADERS, asked & SHADERS) {
        (0, 0) => {}
        (0, _) => return FULL,
        (stages, 0) => all |= stages & READS,
        (stages, asked) => all |= stages & asked,
    }
    if all & INDIRECT != 0 {
        all |= COMPUTE_READ;
    }
    all
}

/// `D3D12_BARRIER_ACCESS` RENDER_TARGET and DEPTH_STENCIL_WRITE, COPY_DEST.
const DRAWN: u32 = 0x8 | 0x20;
const COPIED: u32 = 0x400;

/// The images title barriers are about. Vulkan orders the writes of an image only by a barrier that names it or one for
/// all memory; what programs reach by address is named by the buffers over title memory ([`super::named`]).
///
/// The title names a texture in a texture barrier wherever its layout changes, in whichever list it was written:
/// UNORDERED_ACCESS is the one layout programs may write in, and only the title's state 5 has it (0x144DBFFB0); a
/// texture's change of state always makes a texture barrier (0x144DBF3C0, 0x144DC0070). So a global barrier is about
/// an image only where the layout may stay: `others`, the writes of images that nothing names.
#[derive(Debug, Clone, Default)]
pub struct Images {
    pub named: Vec<(vk::Image, vk::ImageAspectFlags)>,
    pub others: Uses,
}

impl Images {
    /// Any image may be meant.
    pub fn any() -> Images {
        Images { named: Vec::new(), others: FULL }
    }

    pub fn name(&mut self, image: vk::Image, planes: vk::ImageAspectFlags) {
        match self.named.iter_mut().find(|i| i.0 == image) {
            Some(i) => i.1 |= planes,
            None => self.named.push((image, planes)),
        }
    }

    pub fn take_in(&mut self, more: Images) {
        more.named.into_iter().for_each(|(image, planes)| self.name(image, planes));
        self.others |= more.others;
    }

    pub fn clear(&mut self) {
        self.named.clear();
        self.others = 0;
    }
}

/// The writes of images a global barrier behind this (sync, access) may be about ([`Images`]), whatever comes after it.
pub fn unnamed(before: (u32, u32)) -> Uses {
    let from = uses(before.0, before.1);
    if from == FULL {
        return FULL;
    }
    // (Programs' stores: whatever comes after. The layer does not know which images a program wrote, and a title may read
    // one behind a global barrier.)
    let mut all = from & STORES;
    // (Targets and copies: also ahead of other uses. That costs nothing while the layer knows what was drawn and copied.)
    if before.1 & DRAWN != 0 {
        all |= from & TARGETS;
    }
    if before.1 & COPIED != 0 {
        all |= COPY;
    }
    all
}

/// `uses` on a card whose mesh programs run as compute programs ([`super::stream`]): what is named for the vertex stages
/// holds for the compute stage too.
pub fn meshes_in_compute(uses: Uses) -> Uses {
    let read = if uses & VERTEX_READ != 0 { COMPUTE_READ } else { 0 };
    let write = if uses & VERTEX_WRITE != 0 { COMPUTE_WRITE } else { 0 };
    uses | read | write
}

/// The stage of each use, what it writes, and all it does.
const CARD: [(Uses, S, A, A); 11] = {
    const fn or(a: A, b: A) -> A {
        A::from_raw(a.as_raw() | b.as_raw())
    }
    const VERTEX_STAGES: S = S::PRE_RASTERIZATION_SHADERS;
    const DEPTH_STAGES: S = S::from_raw(S::EARLY_FRAGMENT_TESTS.as_raw() | S::LATE_FRAGMENT_TESTS.as_raw());
    const READ: A = or(A::SHADER_READ, A::UNIFORM_READ);
    const WRITE: A = A::SHADER_WRITE;
    [
        (INDIRECT, S::DRAW_INDIRECT, A::NONE, A::INDIRECT_COMMAND_READ),
        (INDEX, S::INDEX_INPUT, A::NONE, A::INDEX_READ),
        (VERTEX_READ, VERTEX_STAGES, A::NONE, READ),
        (VERTEX_WRITE, VERTEX_STAGES, WRITE, WRITE),
        (PIXEL_READ, S::FRAGMENT_SHADER, A::NONE, READ),
        (PIXEL_WRITE, S::FRAGMENT_SHADER, WRITE, WRITE),
        (COMPUTE_READ, S::COMPUTE_SHADER, A::NONE, READ),
        (COMPUTE_WRITE, S::COMPUTE_SHADER, WRITE, WRITE),
        (COLOUR, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_WRITE, or(A::COLOR_ATTACHMENT_READ, A::COLOR_ATTACHMENT_WRITE)),
        (DEPTH, DEPTH_STAGES, A::DEPTH_STENCIL_ATTACHMENT_WRITE, or(A::DEPTH_STENCIL_ATTACHMENT_READ, A::DEPTH_STENCIL_ATTACHMENT_WRITE)),
        (COPY, S::ALL_TRANSFER, A::TRANSFER_WRITE, or(A::TRANSFER_READ, A::TRANSFER_WRITE)),
    ]
};

/// The stages and writes to wait for `uses`.
pub fn source(uses: Uses) -> (S, A) {
    if uses & OTHER != 0 {
        return (S::ALL_COMMANDS, A::MEMORY_WRITE);
    }
    CARD.iter().filter(|c| uses & c.0 != 0).fold((S::NONE, A::NONE), |(s, a), c| (s | c.1, a | c.2))
}

/// The stages and accesses to hold `uses` back.
pub fn destination(uses: Uses) -> (S, A) {
    if uses & OTHER != 0 {
        return (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE);
    }
    CARD.iter().filter(|c| uses & c.0 != 0).fold((S::NONE, A::NONE), |(s, a), c| (s | c.1, a | c.3))
}

/// Whether all of `uses` has a name here.
pub fn known(uses: Uses) -> bool {
    uses & OTHER == 0
}

/// Whether a barrier to `uses` has the driver write back what was drawn: one between uses of targets alone may leave it in
/// the caches they have of their own.
pub fn leaves_targets(uses: Uses) -> bool {
    uses & (SHADERS | COPY | OTHER) != 0
}

/// Bytes of title memory, or an image, that a copy reads or writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// 0 for title memory.
    image: u64,
    /// Of the image, all it has.
    planes: vk::ImageAspectFlags,
    start: u64,
    end: u64,
    write: bool,
}

impl Place {
    pub fn bytes(va: u64, len: u64, write: bool) -> Place {
        Place { image: 0, planes: vk::ImageAspectFlags::empty(), start: va, end: va.saturating_add(len), write }
    }

    /// `image`, with all the `planes` it has.
    pub fn image(image: vk::Image, planes: vk::ImageAspectFlags, write: bool) -> Place {
        Place { image: ash::vk::Handle::as_raw(image), planes, start: 0, end: u64::MAX, write }
    }

    pub fn is_written(&self) -> bool {
        self.write
    }

    /// The image, unless it is title memory.
    pub fn of_image(&self) -> Option<(vk::Image, vk::ImageAspectFlags)> {
        (self.image != 0).then(|| (ash::vk::Handle::from_raw(self.image), self.planes))
    }

    /// Whether the later of the two has to wait for the other.
    fn meets(&self, other: &Place) -> bool {
        (self.write || other.write) && self.image == other.image && self.start < other.end && other.start < self.end
    }
}

/// What a command buffer's later work still has to wait for.
///
/// A title barrier is not recorded where the title calls it but ahead of the next work, so barriers in a row are one: of
/// everything they wait for, and holding back everything they hold back, which is more than they ask for one by one. A
/// part of a barrier is left out only where nothing can be behind it: a use that nothing recorded since the last full
/// barrier has, and that no barrier since has let go either (a later barrier may hang on it).
///
/// Copies of title memory and writes of title words come with no title barrier: the console makes them in order with all
/// other work, and the layer does too. A copy waits for the work before it once, and for another copy only where the two
/// share bytes; the work behind copies waits for them once, when it comes.
#[derive(Debug)]
pub struct Order {
    /// Uses recorded, or let go by a barrier, since the last full one.
    live: Uses,
    /// No title barrier yet: command buffers before this one may have done anything, and a wait held on the CPU tells the
    /// card nothing of their writes. The first is a full one.
    fresh: bool,
    owed: Option<(Uses, Uses)>,
    /// All work but copies is before the copies to come.
    settled: bool,
    /// There were copies or writes that all later work has to wait for.
    copied: bool,
    /// What copies touched since the last barrier among them, at most [`Order::PLACES`]; `anything` past those.
    touched: Vec<Place>,
    anything: bool,
}

impl Default for Order {
    fn default() -> Self {
        // (What copies of command buffers before touched is not known.)
        Order { live: FULL, fresh: true, owed: None, settled: false, copied: false, touched: Vec::new(), anything: true }
    }
}

impl Order {
    const PLACES: usize = 32;

    /// Command buffers before this one need no full barrier ahead of the first title barrier: each has paid what it owed
    /// when it ended, and the title's own barriers say what of theirs is still to be waited for, as they do in one list.
    /// What they did stays unknown ([`FULL`]), so that nothing the title asks for is left out.
    pub fn follows(&mut self) {
        self.fresh = false;
    }

    /// The barrier just recorded named memory, and these writes of images were not in it: a later barrier may be about them.
    pub fn still(&mut self, uses: Uses) {
        self.live |= uses;
    }

    /// A title barrier: what is recorded from here on that uses `after` waits for what was before that used `before`.
    pub fn barrier(&mut self, before: Uses, after: Uses) {
        let (before, after) = if self.fresh { (FULL, FULL) } else { (before, after) };
        self.fresh = false;
        self.show_copies();
        // A target handed over waits for the target writes before it too: the title has no barrier between passes on one
        // target, and other full ones used to order them.
        self.owe(before | after & (COLOUR | DEPTH), after);
    }

    /// The next copy is of an image that a copy wrote, and that no barrier since has named: it waits for copies.
    pub fn behind_copies(&mut self) {
        self.anything = true;
    }

    /// From here on what comes next waits for the copies.
    fn show_copies(&mut self) {
        if std::mem::take(&mut self.copied) {
            self.owe(COPY, FULL);
        }
    }

    fn owe(&mut self, before: Uses, after: Uses) {
        let (from, to) = self.owed.unwrap_or_default();
        // (Behind what is only let go by the barrier owed already, that one's own reach is enough.)
        if before & (self.live | to) != 0 {
            self.owed = Some((from | before & self.live, to | after));
        }
    }

    /// The barrier to record before other work that uses `next`, which is recorded then.
    pub fn before(&mut self, next: Uses) -> Option<(Uses, Uses)> {
        self.show_copies();
        let now = self.pay();
        self.live |= next;
        self.settled = false;
        // (Copies of the layer's own do not say what they touch.)
        self.anything |= next & COPY != 0;
        now
    }

    /// The barrier to record before a copy that touches `places`, which is recorded then. `in_order`: a copy with no
    /// title barriers of its own, in order with all other work.
    pub fn before_copy(&mut self, places: &[Place], in_order: bool) -> Option<(Uses, Uses)> {
        if in_order && !self.settled {
            self.owe(self.live, COPY);
        }
        if self.anything || places.iter().any(|p| self.touched.iter().any(|t| t.meets(p))) {
            self.owe(COPY, COPY);
        }
        let now = self.pay();
        self.copy(places);
        self.copied |= in_order;
        now
    }

    /// The barrier to record before a write of a title word, which is recorded then: behind everything, copies too,
    /// since the title takes the word for the sign that all that is done.
    pub fn before_mark(&mut self, place: Place) -> Option<(Uses, Uses)> {
        self.owe(if self.settled { COPY } else { self.live }, COPY);
        let now = self.pay();
        self.copy(&[place]);
        self.copied = true;
        now
    }

    fn copy(&mut self, places: &[Place]) {
        self.live |= COPY;
        if self.touched.len() + places.len() > Order::PLACES {
            self.anything = true;
        } else {
            self.touched.extend(places);
        }
    }

    /// What is owed, recorded now.
    fn pay(&mut self) -> Option<(Uses, Uses)> {
        let (from, to) = self.owed.take()?;
        let all = self.live & !from == 0;
        if to & COPY != 0 {
            self.settled |= all;
            if from & COPY != 0 || self.live & COPY == 0 {
                self.touched.clear();
                self.anything = false;
            }
        }
        self.live = if all && to == FULL { 0 } else { self.live | to };
        Some((from, to))
    }

    /// A full barrier was recorded, behind all work.
    pub fn passed(&mut self) {
        (self.live, self.fresh, self.owed) = (0, false, None);
        (self.settled, self.copied, self.anything) = (true, false, false);
        self.touched.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A global barrier may be about any image that was written in the uses before it.
    #[test]
    fn a_global_barrier_may_be_about_any_image_written_before() {
        let (unordered, read) = ((0x1000, 0x10), (0x1000, 0x80));
        assert_eq!((unnamed(unordered), unnamed(read)), (STORES, 0));
        assert_eq!(unnamed((0x1800, 0x210)), STORES, "of several states, put together");
        assert_eq!(unnamed((0x1, 0)), FULL, "behind what is not known");
        assert_eq!((unnamed((0x200, 0x400)), unnamed((0x200, 0x800))), (COPY, 0));
        assert_eq!((unnamed((0x40, 0x8)), unnamed((0x20, 0x20))), (COLOUR, DEPTH));
    }

    /// A mesh program that runs as a compute program waits for vertices as the vertex stages do.
    #[test]
    fn vertices_are_held_back_from_mesh_programs_in_compute() {
        let vertices = uses(0x8, 0x1);
        assert_eq!(vertices, VERTEX_READ);
        let (stages, reads) = destination(meshes_in_compute(vertices));
        assert!(stages.contains(S::COMPUTE_SHADER | S::PRE_RASTERIZATION_SHADERS) && reads.contains(A::SHADER_READ));
        assert_eq!(meshes_in_compute(COLOUR | PIXEL), COLOUR | PIXEL);
        assert_eq!(meshes_in_compute(FULL), FULL);
    }

    /// Every state of the title's (its number, sync and access as its two functions give them).
    #[test]
    fn every_state_of_the_title() {
        const NO_ACCESS: u32 = 0x8000_0000;
        let states = [
            ("0 common", 0x1, 0, FULL),
            ("1 shader read", 0x1000, 0x80, READS),
            ("2 other than pixel", 0x80, 0x80, COMPUTE_READ),
            ("2 other than pixel, graphics", 0x88, 0x80, COMPUTE_READ | VERTEX_READ),
            ("5 unordered", 0x1000, 0x10, SHADERS),
            ("6 indirect", 0x800, 0x200, INDIRECT | COMPUTE_READ),
            ("7 constants", 0x1000, 0x2, READS),
            ("8 indices", 0x4, 0x4, INDEX),
            ("9 vertices", 0x8, 0x1, VERTEX_READ),
            ("10 indices and shaders", 0x1004, 0x84, INDEX | READS),
            ("11 vertices and shaders", 0x1000, 0x81, READS),
            ("14, 29 target", 0x40, 0x8, COLOUR),
            ("15, 30 depth", 0x20, 0x20, DEPTH),
            ("16 depth read", 0x20, 0x40, DEPTH),
            ("19 depth and shaders", 0x1020, 0xC0, DEPTH | READS),
            ("20, 21 a plane tested and read", 0x1000, 0xC0, DEPTH | READS),
            ("22, 28 nothing", 0, NO_ACCESS, FULL),
            ("23 shading rate", 0x10, 0x1_0000, FULL),
            ("24, 26 copy source", 0x200, 0x800, COPY),
            ("25, 27 copy target", 0x200, 0x400, COPY),
            ("32 resolve source", 0x400, 0x2000, FULL),
            ("33 resolve target", 0x400, 0x1000, FULL),
        ];
        for (name, sync, access, want) in states {
            assert_eq!(uses(sync, access), want, "{name}");
        }
    }

    /// States ORed together, as the title's global barriers are, name at least what each names; words the table does not
    /// have, or that do not go together, are full.
    #[test]
    fn mixed_and_unknown_words() {
        let known = [(0x1000, 0x80), (0x80, 0x80), (0x1000, 0x10), (0x800, 0x200), (0x4, 0x4), (0x8, 0x1), (0x40, 0x8), (0x20, 0x20), (0x1000, 0xC0), (0x200, 0x400)];
        for (a, b) in known.iter().flat_map(|a| known.iter().map(move |b| (a, b))) {
            let (one, two, both) = (uses(a.0, a.1), uses(b.0, b.1), uses(a.0 | b.0, a.1 | b.1));
            assert_eq!(both & (one | two), one | two, "{a:x?} {b:x?}");
        }
        for bit in 0..32 {
            let bit = 1u32 << bit;
            if !SYNC.iter().any(|s| s.0 == bit) {
                assert_eq!(uses(bit, 0x80), FULL, "sync {bit:#x}");
                assert_eq!(uses(bit | 0x1000, 0x80), FULL, "sync {bit:#x} with a known one");
            }
            if !ACCESS.iter().any(|s| s.0 == bit) {
                assert_eq!(uses(0x1000, bit | 0x80), FULL, "access {bit:#x} with a known one");
            }
        }
        assert_eq!(uses(0x40, 0x80), FULL, "a program's read without a shader stage");
        assert_eq!(uses(0x1000, 0), FULL);
        assert_eq!(uses(0x80, 0x400), COMPUTE_READ | COPY, "both, where the words name two");
    }

    #[test]
    fn uses_as_stages() {
        assert_eq!(source(FULL), (S::ALL_COMMANDS, A::MEMORY_WRITE));
        assert_eq!(destination(FULL), (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE));
        assert_eq!(source(COMPUTE_READ), (S::COMPUTE_SHADER, A::NONE), "a write behind a read waits for the stage");
        assert_eq!(source(SHADERS), (S::PRE_RASTERIZATION_SHADERS | S::FRAGMENT_SHADER | S::COMPUTE_SHADER, A::SHADER_WRITE));
        assert_eq!(destination(INDIRECT | COMPUTE_READ), (S::DRAW_INDIRECT | S::COMPUTE_SHADER, A::INDIRECT_COMMAND_READ | A::SHADER_READ | A::UNIFORM_READ));
        assert_eq!(destination(DEPTH).0, S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS);
        // Every use but the nameless one has a row.
        assert_eq!(CARD.iter().fold(0, |all, c| all | c.0) | OTHER, FULL);
    }

    #[test]
    fn barriers_wait_for_the_next_work() {
        let mut o = Order::default();
        o.barrier(COMPUTE, READS);
        assert_eq!(o.before(DISPATCH), Some((FULL, FULL)), "the first of a command buffer");
        o.barrier(COLOUR, READS);
        assert_eq!(o.before(DISPATCH), None, "nothing was drawn since");
        o.barrier(COMPUTE, READS);
        o.barrier(PIXEL_READ, COPY);
        assert_eq!(o.before(DRAW), Some((COMPUTE, READS | COPY)), "the second hangs on the first");
        o.barrier(COPY, COLOUR);
        assert_eq!(o.before(DRAW), Some((COPY | COLOUR, COLOUR)), "copies were let go; target writes stay in order");
        o.barrier(FULL, FULL);
        assert_eq!(o.before(0).unwrap().1, FULL);
        o.barrier(FULL, FULL);
        assert_eq!(o.before(DISPATCH), None, "full behind a full one, with nothing between");
        o.barrier(FULL, FULL);
        assert_eq!(o.before(0), Some((DISPATCH, FULL)), "all there is to wait for");
        o.passed();
        o.barrier(COMPUTE, READS);
        assert_eq!(o.before(0), None);
    }

    #[test]
    fn copies_wait_where_they_meet() {
        let bytes = |at: u64, write| Place::bytes(0x1000 * at, 0x1000, write);
        let image = |n, write| Place::image(ash::vk::Handle::from_raw(n), vk::ImageAspectFlags::COLOR, write);
        let mut o = Order::default();
        assert_eq!(o.before_copy(&[image(1, false), image(2, true)], false), Some((COPY, COPY)), "copies of command buffers before");
        assert_eq!(o.before_copy(&[bytes(1, false), bytes(2, true)], true), Some((FULL, COPY)), "behind all work");
        assert_eq!(o.before_copy(&[bytes(1, false), bytes(3, true)], true), None, "both only read the first");
        assert_eq!(o.before_copy(&[bytes(2, false), bytes(4, true)], true), Some((COPY, COPY)), "what the first wrote");
        assert_eq!(o.before_copy(&[bytes(5, false), bytes(2, true)], true), Some((COPY, COPY)), "what the last read");
        assert_eq!(o.before_copy(&[image(1, false), image(2, true)], false), None, "images are no bytes, and those before are done");
        assert_eq!(o.before_copy(&[image(2, false), image(3, true)], false), Some((COPY, COPY)));
        assert_eq!(o.before(DISPATCH), Some((COPY, FULL)), "copies are in order with what comes next, once");
        assert_eq!(o.before(DISPATCH), None);
        o.passed();
        o.before(DISPATCH);
        assert_eq!(o.before_copy(&[bytes(1, false), bytes(2, true)], true), Some((DISPATCH, COPY)));
        assert_eq!(o.before_mark(bytes(9, true)), Some((COPY, COPY)), "a word waits for all, met or not");
        assert_eq!(o.before_mark(bytes(8, true)), Some((COPY, COPY)));
        o.barrier(COLOUR, READS);
        assert_eq!(o.before(0), Some((COPY, FULL)), "nothing was drawn, but there were writes");
        // More places than are kept are all places.
        o.passed();
        let news = (0..Order::PLACES as u64 / 2 + 2).filter(|i| o.before_copy(&[bytes(2 * i, false), bytes(2 * i + 1, true)], true).is_some()).count();
        assert_eq!(news, 1);
    }
}

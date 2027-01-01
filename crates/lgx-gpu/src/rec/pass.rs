//! The render pass a list has open, and the drawing state its command buffer holds (`LGX_MERGE_PASSES`).
//!
//! A draw opens a pass on its targets and leaves it open; the next draw on the same targets goes into it. Anything
//! that must be recorded outside a pass (a dispatch, a copy, a barrier, a clear, a write, the list's end) asks the
//! list for its command buffer with [`ListState::outside`], which ends the pass. A pass's targets are loaded and
//! stored, so where it ends changes nothing but its cost: the title has a barrier between a draw that writes a target
//! and work that reads it, and the barrier ends the pass.
//!
//! Without the switch every draw has a pass of its own.
//!
//! The list also keeps which kinds of work its command buffer has had since its last title barrier. With
//! `LGX_SCOPED_BARRIERS` a title barrier waits for those only, and is left out if there were none. What came before
//! the last barrier is behind that one, and what comes after is still everything, so nothing is taken from what the
//! title says of its barriers.
//!
//! With `LGX_FOLD_CLEARS` a clear of a whole view is not recorded at once: it waits ([`ListState::clear_later`]), and the
//! next pass that draws on just that view begins with it, as the view's load operation. One rule keeps the order: a
//! waiting clear is recorded before anything else is. All work comes through [`ListState::enter`] (draws) or
//! [`ListState::outside_for`] (the rest, a barrier and the list's end too), and both see to it first. The clear then has
//! no barriers of its own, so passes that share a target are put in order here ([`Written`]).
//!
//! With `LGX_NARROW_BARRIERS` title barriers wait only for what the title names, and are recorded by the same two ways in,
//! ahead of the work they hold back ([`super::scope`]).

use std::sync::{Arc, OnceLock};

use ash::vk;

use super::named;
use super::scope::{self, Order, Place, Uses};
use super::state::ListState;
use crate::counters::{Counter, bump};
use crate::desc::views::Clear;
use crate::tex::CardImage;

pub const MERGE: &str = "LGX_MERGE_PASSES";

pub fn merged() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(MERGE))
}

pub const SCOPED: &str = "LGX_SCOPED_BARRIERS";

pub fn scoped() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(SCOPED))
}

pub const FOLD: &str = "LGX_FOLD_CLEARS";

fn folded() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(FOLD))
}

pub const NARROW: &str = "LGX_NARROW_BARRIERS";

fn narrowed() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(NARROW)) || SAMPLE.load(std::sync::atomic::Ordering::Relaxed)
}

// Only fresh command buffers see a policy change. Never change a pending barrier.
static SAMPLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn barrier_window(elapsed: u64) -> bool {
    matches!(elapsed / 360, 1 | 2 | 4 | 7)
}

/// Two mirrored comparisons, enabled only for profiling. Resume the normal policy after both.
pub(crate) fn sample_barriers(present: u64) {
    static TRIGGER: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    static START: OnceLock<u64> = OnceLock::new();
    let Some(path) = TRIGGER.get_or_init(|| {
        if larp_core::switch::on(NARROW) { return None; }
        std::env::var_os("LGX_BARRIER_SAMPLE").filter(|v| !v.is_empty()).map(Into::into)
    }) else { return };
    if START.get().is_none() && (!present.is_multiple_of(20) || !path.is_file()) {
        return;
    }
    let start = *START.get_or_init(|| present);
    let elapsed = present.saturating_sub(start);
    if elapsed <= 8 * 360 && elapsed.is_multiple_of(360) {
        let narrow = barrier_window(elapsed);
        SAMPLE.store(narrow, std::sync::atomic::Ordering::Relaxed);
        tracing::info!(present, start, narrow, "lgx: barrier sample");
    }
}

#[test]
fn barrier_window_returns_to_baseline() {
    for (i, expected) in [false, true, true, false, true, false, false, true, false].into_iter().enumerate() {
        let at = i as u64 * 360;
        assert_eq!(barrier_window(at), expected);
        assert_eq!(barrier_window(at + 359), expected);
    }
    assert!(!barrier_window(u64::MAX));
}

/// The card's calls (in a test that asks for them, ones that only write themselves down).
pub(crate) fn card() -> Option<&'static ash::Device> {
    #[cfg(test)]
    if let Some(d) = tests::stub() {
        return Some(d);
    }
    crate::host::vk().map(|h| &h.dev.raw)
}

/// The card's buffer at title address `va`, the offset in it and the bytes from there on.
pub(super) fn card_buffer(va: u64) -> Option<(vk::Buffer, u64, u64)> {
    #[cfg(test)]
    if tests::stub().is_some() {
        return Some((vk::Buffer::null(), va, u64::MAX - va));
    }
    crate::host::vk()?.memory.buffer_at(va)
}

/// Kinds of work.
pub mod work {
    pub const DRAWS: u8 = 1;
    pub const DISPATCHES: u8 = 2;
    pub const COPIES: u8 = 4;
    /// Anything, also of the command buffers before.
    pub const ALL: u8 = u8::MAX;
}

/// What work of the kinds `kinds` may use.
fn uses_of(kinds: u8) -> Uses {
    if kinds & !(work::DRAWS | work::DISPATCHES | work::COPIES) != 0 {
        return scope::FULL;
    }
    let of = [(work::DRAWS, scope::DRAW), (work::DISPATCHES, scope::DISPATCH), (work::COPIES, scope::COPY)];
    of.iter().filter(|o| kinds & o.0 != 0).fold(0, |all, o| all | o.1)
}

/// What a barrier behind work of the kinds `since` waits for, and the writes it makes available; `None` behind none.
fn source(since: u8) -> Option<(vk::PipelineStageFlags2, vk::AccessFlags2)> {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    if since & !(work::DRAWS | work::DISPATCHES | work::COPIES) != 0 {
        return Some((S::ALL_COMMANDS, A::MEMORY_WRITE));
    }
    let of = [
        (work::DRAWS, S::ALL_GRAPHICS, A::SHADER_WRITE | A::COLOR_ATTACHMENT_WRITE | A::DEPTH_STENCIL_ATTACHMENT_WRITE),
        // (The records of indirect calls are read ahead of the programs.)
        (work::DISPATCHES, S::COMPUTE_SHADER | S::DRAW_INDIRECT, A::SHADER_WRITE),
        (work::COPIES, S::ALL_TRANSFER, A::TRANSFER_WRITE),
    ];
    let hit = of.iter().filter(|o| since & o.0 != 0);
    let all = hit.fold((S::NONE, A::NONE), |all, o| (all.0 | o.1, all.1 | o.2));
    (since != 0).then_some(all)
}

/// Orders target writes recorded so far before those to come (passes apart are not in order by themselves): those of
/// `images`, each with its planes, and of all others too unless barriers name memory ([`named`]).
pub fn attachments_in_order(d: &ash::Device, cb: vk::CommandBuffer, images: &[(vk::Image, vk::ImageAspectFlags)]) {
    use vk::{AccessFlags2 as A, PipelineStageFlags2 as S};
    let stages = S::COLOR_ATTACHMENT_OUTPUT | S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS;
    let writes = A::COLOR_ATTACHMENT_WRITE | A::DEPTH_STENCIL_ATTACHMENT_WRITE;
    let all = writes | A::COLOR_ATTACHMENT_READ | A::DEPTH_STENCIL_ATTACHMENT_READ;
    if named::level() == 0 || images.is_empty() {
        return lgx_vk::submit::barrier(d, cb, stages, writes, stages, all);
    }
    let images: Vec<_> = images.iter().map(|&i| named::image(i, writes, all)).collect();
    lgx_vk::submit::barrier_on(d, cb, &[], &images, (stages, writes), (stages, all));
}

/// A view of a target, and the image it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct View {
    pub raw: vk::ImageView,
    pub image: vk::Image,
}

/// A pass's targets and area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pass {
    /// The first `colours` are the pass's; null for one without a card image.
    pub colour: [View; 8],
    pub colours: usize,
    pub depth: View,
    pub stencil: bool,
    pub extent: vk::Extent2D,
    pub layers: u32,
}

impl Pass {
    /// The views there are, and whether each is the depth one.
    fn views(&self) -> impl Iterator<Item = (View, bool)> + '_ {
        let colours = self.colour[..self.colours].iter().map(|&v| (v, false));
        colours.chain(std::iter::once((self.depth, true))).filter(|(v, _)| v.raw != vk::ImageView::null())
    }

    /// Whether `c`, recorded just before the pass, may be its load operation: a clear of all the pass covers, of an
    /// image the pass has once, through the same view.
    fn begins_with(&self, c: &Clear) -> bool {
        let mut of = self.views().map(|(v, _)| v).filter(|v| v.image == c.view.image);
        of.next() == Some(c.view)
            && of.next().is_none()
            && (self.extent, self.layers) == (c.extent, c.layers)
            && (self.stencil || !c.planes.contains(vk::ImageAspectFlags::STENCIL))
    }
}

/// Images written as targets that no barrier has put in order with target writes to come.
#[derive(Debug)]
struct Written {
    /// With their planes.
    images: [(vk::Image, vk::ImageAspectFlags); Written::MOST],
    /// Past [`Written::MOST`]: any image may be one, but for those `settled`.
    n: usize,
    settled: Vec<(vk::Image, vk::ImageAspectFlags)>,
}

impl Written {
    const MOST: usize = 16;
    /// A new command buffer: what the ones before wrote is not known.
    const ANY: Written = Written { images: [(vk::Image::null(), vk::ImageAspectFlags::empty()); Written::MOST], n: Written::MOST + 1, settled: Vec::new() };

    /// All of them; `None` if any image may be one.
    fn all(&self) -> Option<&[(vk::Image, vk::ImageAspectFlags)]> {
        self.images.get(..self.n)
    }

    /// Whether one of `planes` of `image` is, or may be.
    fn has(&self, image: vk::Image, planes: vk::ImageAspectFlags) -> bool {
        match self.all() {
            Some(all) => all.iter().any(|i| i.0 == image && i.1.intersects(planes)),
            None => !self.settled.iter().any(|i| i.0 == image && i.1.contains(planes)),
        }
    }

    /// None is left.
    fn clear(&mut self) {
        self.n = 0;
        self.settled.clear();
    }

    /// `planes` of `image` are not any more; what of its others is not known stays so.
    fn settle(&mut self, image: vk::Image, planes: vk::ImageAspectFlags) {
        if self.all().is_some() {
            if let Some(i) = self.images[..self.n].iter().position(|i| i.0 == image) {
                self.images[i].1 &= !planes;
                if self.images[i].1.is_empty() {
                    self.n -= 1;
                    self.images[i] = self.images[self.n];
                }
            }
            return;
        }
        match self.settled.iter_mut().find(|i| i.0 == image) {
            Some(i) => i.1 |= planes,
            None => self.settled.push((image, planes)),
        }
    }

    fn add(&mut self, image: vk::Image, planes: vk::ImageAspectFlags) {
        if self.all().is_none() {
            self.settled.iter_mut().filter(|i| i.0 == image).for_each(|i| i.1 &= !planes);
            return self.settled.retain(|i| !i.1.is_empty());
        }
        if let Some(i) = self.images[..self.n].iter_mut().find(|i| i.0 == image) {
            i.1 |= planes;
            return;
        }
        if let Some(at) = self.images.get_mut(self.n) {
            *at = (image, planes);
        }
        self.n += 1;
    }
}

/// Drawing state that stays from draw to draw, as last sent (floats by their bits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sent {
    pub viewport: [u32; 6],
    pub scissor: [i32; 4],
    pub blend: [u32; 4],
    pub stencil: u32,
}

/// What a list's command buffer has open and set.
pub struct Drawing {
    /// [`work`] recorded since the last title barrier.
    since: u8,
    open: Option<Pass>,
    sent: Option<Sent>,
    topology: Option<vk::PrimitiveTopology>,
    /// Clears wait (`LGX_FOLD_CLEARS`).
    pub(super) fold: bool,
    /// Title barriers go to `order` (`LGX_NARROW_BARRIERS`), which is kept only then.
    pub(super) narrow: bool,
    order: Order,
    /// The clears waiting, each of an image of its own (at most [`WAITING`]).
    waiting: Vec<Clear>,
    /// Colour and depth images, where clears or barriers leave the order of passes to the list.
    written: [Written; 2],
    /// The same, of those that no barrier has had written back since ([`scope::leaves_targets`]): one has to name them.
    drew: [Written; 2],
    /// Copies of images, or work not known here, since a barrier waited for copies: the driver may have made them as draws,
    /// which it waits for only where the image is named, or all memory.
    copied_images: bool,
    /// Images written by copies that no barrier has shown to copies since: one that names memory does so only for those it
    /// names.
    copied: Written,
    /// A barrier named memory since the last one for all work: what that work wrote may lie in the card's L2 still.
    kept: bool,
    /// The images the title barriers owed are about.
    images: scope::Images,
    /// The stages of programs that store to images, run since a barrier for all memory showed it to all programs, and the
    /// uses such barriers have shown all of it to.
    stored: Uses,
    shown: Uses,
}

/// Every target a pass can have.
const WAITING: usize = 9;

impl Default for Drawing {
    fn default() -> Self {
        Drawing {
            since: work::ALL,
            open: None,
            sent: None,
            topology: None,
            fold: folded(),
            narrow: narrowed(),
            order: Order::default(),
            waiting: Vec::new(),
            written: [Written::ANY; 2],
            drew: [Written::ANY; 2],
            copied_images: true,
            copied: Written::ANY,
            // (The first barrier of a command buffer is for all work.)
            kept: false,
            images: scope::Images::default(),
            stored: scope::STORES,
            shown: 0,
        }
    }
}

/// `view` as the target of a pass that begins with `clears`, for its plane `plane`.
fn attachment(view: View, clears: &[Clear], plane: vk::ImageAspectFlags) -> vk::RenderingAttachmentInfo<'static> {
    let at = vk::RenderingAttachmentInfo::default().image_view(view.raw).image_layout(vk::ImageLayout::GENERAL).store_op(vk::AttachmentStoreOp::STORE);
    match clears.iter().find(|c| c.view == view && c.planes.contains(plane)) {
        Some(c) => at.load_op(vk::AttachmentLoadOp::CLEAR).clear_value(c.value),
        None => at.load_op(vk::AttachmentLoadOp::LOAD),
    }
}

/// Begins `pass` in `cb`; `clears` are of its views and of all it covers.
pub(crate) fn begin(d: &ash::Device, cb: vk::CommandBuffer, pass: &Pass, clears: &[Clear]) {
    use vk::ImageAspectFlags as A;
    let colour = pass.colour.map(|v| attachment(v, clears, A::COLOR));
    let (depth, stencil) = (attachment(pass.depth, clears, A::DEPTH), attachment(pass.depth, clears, A::STENCIL));
    let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: pass.extent };
    let mut info = vk::RenderingInfo::default().render_area(area).layer_count(pass.layers).color_attachments(&colour[..pass.colours]);
    if pass.depth.raw != vk::ImageView::null() {
        info = info.depth_attachment(&depth);
        if pass.stencil {
            info = info.stencil_attachment(&stencil);
        }
    }
    // SAFETY: a recording command buffer of this thread, outside a pass; the views live past the list's run.
    unsafe { d.cmd_begin_rendering(cb, &info) };
}

impl ListState {
    /// Has `pass` open in `cb`, the list's command buffer: the open one if it is the same, or a new one.
    pub(super) fn enter(&mut self, d: &ash::Device, cb: vk::CommandBuffer, pass: &Pass) {
        super::capped::now(self);
        self.drawing.since |= work::DRAWS;
        if self.drawing.open.as_ref() == Some(pass) && self.drawing.waiting.is_empty() {
            return;
        }
        self.end_pass();
        self.wait_before(cb, scope::DRAW);
        // The waiting clears of the pass's own views are its first act; the others come before it.
        let mut clears = std::mem::take(&mut self.drawing.waiting);
        clears.sort_by_key(|c| pass.begins_with(c));
        let first = clears.partition_point(|c| !pass.begins_with(c));
        for c in &clears[..first] {
            self.clear_now(d, cb, c);
        }
        self.targets_in_order(d, cb, pass);
        self.canary(cb, "a canary before a pass");
        if super::canary::on() {
            let v = if pass.colours > 0 { pass.colour[0] } else { pass.depth };
            super::trail::note_other(cb, "a pass begins (image, size)", vk::Handle::as_raw(v.image), u64::from(pass.extent.width) << 32 | u64::from(pass.extent.height));
        }
        begin(d, cb, pass, &clears[first..]);
        for _ in &clears[first..] {
            bump(Counter::ClearsFolded);
        }
        clears.clear();
        self.drawing.waiting = clears;
        self.drawing.open = Some(*pass);
        self.stats.passes += 1;
        bump(Counter::Passes);
    }

    /// Records what title barriers still ask for ahead of work that uses `next`. Outside a pass.
    fn wait_before(&mut self, cb: vk::CommandBuffer, next: Uses) {
        if self.drawing.narrow {
            let owed = self.drawing.order.before(next);
            self.wait(cb, owed, false);
        }
    }

    /// The images a barrier from `from` to `to` has to name to be one for named memory (`LGX_NAMED_BARRIERS=2`): those the
    /// title names in it and those drawn into. Or why it has to be one for all memory: it may be about images nothing
    /// names. (Behind reads alone that form costs no more.)
    fn nameable(&self, from: Uses, to: Uses, mut images: scope::Images, loose: Option<&[Arc<CardImage>]>) -> Result<Vec<(vk::Image, vk::ImageAspectFlags)>, &'static str> {
        if named::level() < 2 {
            return Err("the level");
        }
        if scope::source(from).1.is_empty() {
            return Err("behind reads alone");
        }
        let others = images.others;
        if self.unshown(to) {
            if others & self.drawing.stored != 0 {
                return Err("images written by programs, behind a global barrier");
            }
            if from & self.drawing.stored != 0 {
                let Some(loose) = loose else { return Err("images only views by address know") };
                loose.iter().for_each(|i| named::each(i, |image, planes| images.name(image, planes)));
            }
        }
        if others & scope::COPY != 0 && self.drawing.copied_images {
            return Err("images copied, or not known");
        }
        for (k, uses) in [scope::COLOUR, scope::DEPTH].into_iter().enumerate().filter(|(_, uses)| from & uses != 0) {
            match (self.drawing.drew[k].all(), self.drawing.written[k].all()) {
                (Some(drew), Some(written)) => drew.iter().chain(written).for_each(|&(image, planes)| images.name(image, planes)),
                _ if others & uses != 0 => return Err("targets not known"),
                // (Of command buffers before: the title's texture barriers name what they are about, and a pass puts its own
                // targets in order: [`ListState::targets_in_order`].)
                _ => {}
            }
        }
        Ok(images.named)
    }

    /// Whether programs stored to images, and what is among `to` (copies too) is not shown all of it yet.
    fn unshown(&self, to: Uses) -> bool {
        self.drawing.stored != 0 && to & !self.drawing.shown != 0
    }

    /// A program that stores to images was recorded, in the stages `stages`.
    pub(super) fn stores_images(&mut self, stages: Uses) {
        self.drawing.stored |= stages;
        self.drawing.shown = 0;
    }

    /// Writes of images that a barrier for named memory, just recorded, may have left out.
    fn left_out(&self) -> Uses {
        let mut left = if self.unshown(scope::FULL) { self.drawing.stored } else { 0 };
        if self.drawing.copied_images || self.drawing.copied.n != 0 {
            left |= scope::COPY;
        }
        for (drew, uses) in self.drawing.drew.iter().zip([scope::COLOUR, scope::DEPTH]) {
            if drew.n != 0 {
                left |= uses;
            }
        }
        left
    }

    /// Records a barrier between the uses `owed`, if there is one. `sign`: ahead of a word that tells the CPU that the work
    /// before is done; what that work wrote has to be out of the card's caches by then.
    fn wait(&mut self, cb: vk::CommandBuffer, owed: Option<(Uses, Uses)>, sign: bool) {
        let images = std::mem::take(&mut self.drawing.images);
        let (Some((from, to)), Some(d)) = (owed, card()) else { return };
        let ((stages, writes), (later, accesses)) = (scope::source(from), scope::destination(to));
        lgx_vk::submit::label(cb, || format!("owed {from:x} to {to:x}"));
        let ask = named::level() >= 2 && !sign && from & self.drawing.stored != 0 && self.unshown(to);
        let loose = if ask { named::all_loose() } else { Some(Vec::new()) };
        // (Only behind copies: the title may hand over one part of an image while a copy into another is not waited for.)
        let shown = if from & to & scope::COPY != 0 { images.named.clone() } else { Vec::new() };
        let images = if sign { Err("ahead of a word for the CPU") } else { self.nameable(from, to, images, loose.as_deref()) };
        if let Err(why) = images {
            lgx_vk::submit::sites::why(why);
        }
        let named = images.is_ok_and(|images| named::barrier(d, cb, &images, (stages, writes), (later, accesses)));
        if named {
            self.drawing.kept = true;
            for image in loose.into_iter().flatten() {
                if !self.names.iter().any(|n| Arc::ptr_eq(n, &image)) {
                    self.names.push(image);
                }
            }
        } else {
            lgx_vk::submit::barrier(d, cb, stages, writes, later, accesses);
            self.drawing.kept &= scope::known(from);
            if self.drawing.stored & !from == 0 {
                self.drawing.shown |= to;
                if !self.unshown(scope::FULL) {
                    (self.drawing.stored, self.drawing.shown) = (0, 0);
                }
            }
        }
        // (A barrier for named memory held for the targets that are known, all of them or none.)
        for (k, uses) in [scope::COLOUR, scope::DEPTH].into_iter().enumerate().filter(|(_, uses)| from & uses != 0) {
            let known = !named || self.drawing.drew[k].all().is_some() && self.drawing.written[k].all().is_some();
            if known && to & uses != 0 {
                self.drawing.written[k].clear();
            }
            if known && scope::leaves_targets(to) {
                self.drawing.drew[k].clear();
            }
        }
        if !named && scope::leaves_targets(to) {
            self.drawing.copied_images &= from & scope::COPY == 0;
        }
        if !named && from & to & scope::COPY != 0 {
            self.drawing.copied.clear();
        }
        shown.iter().for_each(|i| self.drawing.copied.settle(i.0, i.1));
        if named {
            let left = self.left_out() & from;
            self.drawing.order.still(left);
        }
        self.stats.host_barriers += 1;
        self.stats.host_calls += 1;
        bump(Counter::HostCalls);
    }

    /// A title barrier with `LGX_NARROW_BARRIERS`: recorded ahead of the next work.
    pub(super) fn barrier_later(&mut self, before: Uses, after: Uses, images: scope::Images) {
        if named::level() >= 2 {
            self.drawing.order.follows();
            self.drawing.images.take_in(images);
        }
        self.drawing.order.barrier(before, after);
        if before != scope::FULL && after != scope::FULL {
            bump(Counter::BarriersNarrowed);
        }
    }

    /// The layer did work of its own at a title barrier, and recorded a full barrier behind it.
    pub(super) fn all_in_order(&mut self) {
        self.drawing.since = work::ALL;
        self.drawing.order.passed();
        self.drawing.drew.iter_mut().for_each(Written::clear);
        (self.drawing.copied_images, self.drawing.kept) = (false, false);
        self.drawing.copied.clear();
        (self.drawing.stored, self.drawing.shown) = (0, 0);
        self.drawing.images.clear();
    }

    /// Keeps `c`, a clear of a whole view, until the next pass or other work.
    pub(super) fn clear_later(&mut self, c: Clear) {
        self.drawing.since |= work::DRAWS;
        let Some(cb) = self.end_pass() else { return };
        // (A second clear of an image is behind the first.)
        if self.drawing.waiting.len() == WAITING || self.drawing.waiting.iter().any(|w| w.view.image == c.view.image) {
            self.clear_waiting(cb);
        }
        self.drawing.waiting.push(c);
    }

    /// Records the clears that wait. Outside a pass.
    fn clear_waiting(&mut self, cb: vk::CommandBuffer) {
        if self.drawing.waiting.is_empty() {
            return;
        }
        let Some(d) = card() else { return };
        self.wait_before(cb, scope::DRAW);
        let mut clears = std::mem::take(&mut self.drawing.waiting);
        for c in clears.drain(..) {
            self.clear_now(d, cb, &c);
        }
        self.drawing.waiting = clears;
    }

    fn clear_now(&mut self, d: &ash::Device, cb: vk::CommandBuffer, c: &Clear) {
        self.targets_in_order(d, cb, &c.pass());
        c.alone(d, cb, None);
    }

    /// Before `pass` begins: puts it behind the passes that wrote its images, where no barrier has since.
    fn targets_in_order(&mut self, d: &ash::Device, cb: vk::CommandBuffer, pass: &Pass) {
        let planes_of = |depth| match depth {
            true if pass.stencil => vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL,
            true => vk::ImageAspectFlags::DEPTH,
            false => vk::ImageAspectFlags::COLOR,
        };
        let written = &mut self.drawing.written;
        if pass.views().any(|(v, depth)| written[usize::from(depth)].has(v.image, planes_of(depth))) {
            // (All that were written, not the pass's alone: none of them waits any more after it. Where that is not known,
            // the command buffers before having drawn too, the pass's own are named, and those alone wait no more.)
            let mut images = scope::Images::default();
            for w in written.iter() {
                w.all().unwrap_or_default().iter().for_each(|&(image, planes)| images.name(image, planes));
            }
            for (v, depth) in pass.views().filter(|&(v, depth)| written[usize::from(depth)].has(v.image, planes_of(depth))) {
                images.name(v.image, planes_of(depth));
            }
            attachments_in_order(d, cb, &images.named);
            self.stats.host_barriers += 1;
            let whole = named::level() == 0;
            for w in written.iter_mut() {
                if whole || w.all().is_some() {
                    w.clear();
                } else {
                    images.named.iter().for_each(|i| w.settle(i.0, i.1));
                }
            }
        }
        for (v, depth) in pass.views() {
            let planes = planes_of(depth);
            written[usize::from(depth)].add(v.image, planes);
            self.drawing.drew[usize::from(depth)].add(v.image, planes);
        }
    }

    /// The list's command buffer, outside any pass, for work of any kind.
    pub fn outside(&mut self) -> Option<vk::CommandBuffer> {
        self.outside_for(work::ALL)
    }

    /// The same for work of the kinds `kinds` (none for a title barrier). The clears that wait are recorded, and what
    /// title barriers still ask for ahead of such work.
    pub(super) fn outside_for(&mut self, kinds: u8) -> Option<vk::CommandBuffer> {
        let cb = self.outside_as(kinds)?;
        if kinds & work::DRAWS != 0 {
            self.drawing.drew = [Written::ANY; 2];
        }
        if kinds & work::COPIES != 0 {
            self.drawing.copied_images = true;
            self.drawing.copied = Written::ANY;
        }
        Some(cb)
    }

    /// The same for a capping pass, which copies no image.
    pub(super) fn outside_to_cap(&mut self) -> Option<vk::CommandBuffer> {
        self.outside_as(work::DISPATCHES | work::COPIES)
    }

    /// The same for `c`, a clear in a pass of its own.
    pub(super) fn outside_to_clear(&mut self, c: &Clear) -> Option<vk::CommandBuffer> {
        let cb = self.outside_as(work::DRAWS)?;
        self.drawing.drew[usize::from(!c.of.contains(vk::ImageAspectFlags::COLOR))].add(c.view.image, c.of);
        Some(cb)
    }

    fn outside_as(&mut self, kinds: u8) -> Option<vk::CommandBuffer> {
        super::capped::now(self);
        self.drawing.since |= kinds;
        let cb = self.end_pass()?;
        self.clear_waiting(cb);
        if kinds != 0 {
            self.wait_before(cb, uses_of(kinds));
        }
        Some(cb)
    }

    /// The same for a copy that touches `places`, with narrow barriers: the copy has none of its own
    /// ([`Order::before_copy`]).
    pub(super) fn outside_to_copy(&mut self, places: &[Place], in_order: bool) -> Option<vk::CommandBuffer> {
        self.drawing.since |= work::COPIES;
        let cb = self.end_pass()?;
        self.clear_waiting(cb);
        // (Behind another copy of the same image: the title has no barrier between the two. Below level 2 every barrier is for
        // all memory, and the order of the copies says it all.)
        let images = || places.iter().filter_map(|p| Some((p.of_image()?, p.is_written())));
        for ((image, planes), _) in images().filter(|_| named::level() >= 2) {
            // (In one barrier with what the title's just ahead ask for.)
            if self.drawing.copied.has(image, planes) {
                self.drawing.order.behind_copies();
            }
            self.drawing.images.name(image, planes);
        }
        let owed = self.drawing.order.before_copy(places, in_order);
        self.wait(cb, owed, false);
        for ((image, planes), written) in images() {
            self.drawing.copied_images = true;
            if written {
                self.drawing.copied.add(image, planes);
            }
        }
        Some(cb)
    }

    /// The same for a write of a title word ([`Order::before_mark`]).
    pub(super) fn outside_to_mark(&mut self, word: Place) -> Option<vk::CommandBuffer> {
        self.drawing.since |= work::COPIES;
        let cb = self.end_pass()?;
        self.clear_waiting(cb);
        let owed = self.drawing.order.before_mark(word);
        // (What a named barrier waited for is not owed any more, but the CPU does not see it yet.)
        let owed = if self.drawing.kept { Some((scope::FULL, scope::FULL)) } else { owed };
        self.wait(cb, owed, true);
        Some(cb)
    }

    /// What a title barrier recorded now waits for, everything recorded being behind it from here on. `None`: there is
    /// nothing to wait for. Asked for once the list is outside a pass ([`ListState::outside_for`]).
    pub(super) fn barrier_source(&mut self) -> Option<(vk::PipelineStageFlags2, vk::AccessFlags2)> {
        let since = std::mem::take(&mut self.drawing.since);
        self.drawing.written.iter_mut().for_each(Written::clear);
        source(if scoped() { since } else { work::ALL })
    }

    /// Whether a pass is open.
    pub(super) fn in_pass(&self) -> bool {
        self.drawing.open.is_some()
    }

    /// Another pipeline drew in the command buffer: what dynamic state it holds is not known.
    pub(super) fn lost_drawing_state(&mut self) {
        (self.drawing.sent, self.drawing.topology) = (None, None);
    }

    /// The layer drew something of its own in the command buffer, with descriptors of its own: the title's pipeline,
    /// drawing state and heaps go out again at the next draw.
    pub(super) fn drew_outside(&mut self) {
        self.g.resend();
        self.lost_drawing_state();
        self.heaps_set = false;
    }

    fn end_pass(&mut self) -> Option<vk::CommandBuffer> {
        let cb = self.recording()?;
        self.stop_counting();
        if self.drawing.open.take().is_some()
            && let Some(d) = card()
        {
            // SAFETY: the pass `enter` began in this command buffer.
            super::trail::past(cb, "at the end of a pass");
            unsafe { d.cmd_end_rendering(cb) };
            super::trail::past(cb, "past the end of a pass");
            self.canary(cb, "a canary behind the pass");
        }
        Some(cb)
    }

    /// After a draw: its pass stays open for the next, or ends without the switch.
    pub(super) fn drawn(&mut self) {
        if !merged() {
            self.end_pass();
        }
    }

    /// Sends the drawing state that is not as `now` in the command buffer.
    pub(super) fn send_drawing(&mut self, d: &ash::Device, cb: vk::CommandBuffer, now: Sent, topology: Option<vk::PrimitiveTopology>) {
        let last = self.drawing.sent.filter(|_| merged());
        let f = f32::from_bits;
        // SAFETY: a recording command buffer of this thread; every graphics pipeline leaves this state dynamic.
        unsafe {
            if last.is_none_or(|l| l.viewport != now.viewport) {
                let [x, y, width, height, min_depth, max_depth] = now.viewport.map(f);
                d.cmd_set_viewport(cb, 0, &[vk::Viewport { x, y, width, height, min_depth, max_depth }]);
            }
            if last.is_none_or(|l| l.scissor != now.scissor) {
                let [x, y, w, h] = now.scissor;
                d.cmd_set_scissor(cb, 0, &[vk::Rect2D { offset: vk::Offset2D { x, y }, extent: vk::Extent2D { width: w as u32, height: h as u32 } }]);
            }
            if last.is_none_or(|l| l.blend != now.blend) {
                d.cmd_set_blend_constants(cb, &now.blend.map(f));
            }
            if last.is_none_or(|l| l.stencil != now.stencil) {
                d.cmd_set_stencil_reference(cb, vk::StencilFaceFlags::FRONT_AND_BACK, now.stencil);
            }
            // (A mesh pipeline has no topology: it is not known after one.)
            if let Some(t) = topology.filter(|&t| !merged() || self.drawing.topology != Some(t)) {
                d.cmd_set_primitive_topology(cb, t);
            }
        }
        self.drawing.sent = Some(now);
        self.drawing.topology = topology;
    }
}

#[cfg(test)]
pub(in crate::rec) mod tests;

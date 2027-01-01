//! Card-free tests of the order things are recorded in: the list's own code runs against a card that writes down what it
//! is given ([`stub`]).

use std::cell::RefCell;
use std::ffi::{CStr, c_void};

use ash::vk::Handle as _;
use vk::{AccessFlags2 as A, ImageAspectFlags as P, PipelineStageFlags2 as S};

use super::*;
use crate::rec::barrier::{Buffer, Global, Group, Texture, record_groups};
use crate::rec::{clear, copy, gate};

/// What the card was given.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    /// The views of a pass (null for none) and which are cleared; the depth view, its depth and its stencil.
    Begin { colour: Vec<(u64, bool)>, depth: Option<(u64, bool, bool)> },
    End,
    Barrier { from: (S, A), to: (S, A) },
    /// One for named memory: its stages; what it does with buffers, if it names any, and with each image.
    Named { stages: (S, S), buffers: Option<(A, A)>, images: Vec<(u64, A, A)> },
    /// How many images got their layouts.
    Images(usize),
    /// A buffer copy between title addresses, from and to.
    Copied(u64, u64),
    /// A write of title words.
    Marked(u64),
    /// A count of query slot begun, ended.
    Counts(u32),
    Counted(u32),
    ResetQueries,
    /// Counts copied: first slot, how many, to where, and whether the card waits for them.
    Answers(u32, u32, u64, bool),
    /// Put in by the test.
    Work(usize),
}

thread_local! {
    static CALLS: RefCell<Option<Vec<Call>>> = const { RefCell::new(None) };
}

pub fn note(c: Call) {
    CALLS.with_borrow_mut(|l| l.as_mut().expect("inside `calls`").push(c));
}

/// What `f` gives the card, on this thread; barriers name memory only at the level a test asks for, whatever the run has.
pub fn calls(f: impl FnOnce()) -> Vec<Call> {
    CALLS.set(Some(Vec::new()));
    named::at_level(named::forced().unwrap_or(0), f);
    CALLS.take().unwrap()
}

/// The card inside [`calls`].
pub fn stub() -> Option<&'static ash::Device> {
    static CARD: OnceLock<ash::Device> = OnceLock::new();
    // SAFETY: the calls below have the signatures of their names; any other panics (ash's own).
    CALLS.with_borrow(Option::is_some).then(|| CARD.get_or_init(|| unsafe { ash::Device::load_with(call_of, vk::Device::from_raw(1)) }))
}

fn call_of(name: &CStr) -> *const c_void {
    match name.to_bytes() {
        b"vkCmdBeginRendering" => begin_rendering as *const c_void,
        b"vkCmdEndRendering" => end_rendering as *const c_void,
        b"vkCmdPipelineBarrier2" => pipeline_barrier as *const c_void,
        b"vkCmdCopyBuffer" => copy_buffer as *const c_void,
        b"vkCmdUpdateBuffer" => update_buffer as *const c_void,
        b"vkCreateQueryPool" => create_query_pool as *const c_void,
        b"vkCmdResetQueryPool" => reset_query_pool as *const c_void,
        b"vkCmdBeginQuery" => begin_query as *const c_void,
        b"vkCmdEndQuery" => end_query as *const c_void,
        b"vkCmdCopyQueryPoolResults" => copy_queries as *const c_void,
        _ => std::ptr::null(),
    }
}

unsafe extern "system" fn begin_rendering(_: vk::CommandBuffer, info: *const vk::RenderingInfo<'_>) {
    let cleared = |a: &vk::RenderingAttachmentInfo<'_>| a.load_op == vk::AttachmentLoadOp::CLEAR;
    // SAFETY: the caller's description, its attachments among them.
    let (colour, depth, stencil) = unsafe {
        let i = &*info;
        let colour = if i.color_attachment_count == 0 { &[][..] } else { std::slice::from_raw_parts(i.p_color_attachments, i.color_attachment_count as usize) };
        (colour, i.p_depth_attachment.as_ref(), i.p_stencil_attachment.as_ref())
    };
    note(Call::Begin { colour: colour.iter().map(|a| (a.image_view.as_raw(), cleared(a))).collect(), depth: depth.map(|a| (a.image_view.as_raw(), cleared(a), stencil.is_some_and(cleared))) });
}

unsafe extern "system" fn end_rendering(_: vk::CommandBuffer) {
    note(Call::End);
}

unsafe extern "system" fn pipeline_barrier(_: vk::CommandBuffer, info: *const vk::DependencyInfo<'_>) {
    /// # Safety
    /// `n` of them at `at`, for as long as the caller says; `at` may be null for none.
    unsafe fn all<'a, T>(at: *const T, n: u32) -> &'a [T] {
        // SAFETY: the caller's word.
        if n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(at, n as usize) } }
    }
    // SAFETY: the caller's barriers.
    let i = unsafe { &*info };
    // SAFETY: as above.
    let (images, buffers) = unsafe { (all(i.p_image_memory_barriers, i.image_memory_barrier_count), all(i.p_buffer_memory_barriers, i.buffer_memory_barrier_count)) };
    let new = images.iter().filter(|b| b.old_layout == vk::ImageLayout::UNDEFINED).count();
    if new != 0 {
        note(Call::Images(new));
    } else if let Some(stages) = images.first().map(|b| (b.src_stage_mask, b.dst_stage_mask)).or(buffers.first().map(|b| (b.src_stage_mask, b.dst_stage_mask))) {
        note(Call::Named {
            stages,
            buffers: buffers.first().map(|b| (b.src_access_mask, b.dst_access_mask)),
            images: images.iter().map(|b| (b.image.as_raw(), b.src_access_mask, b.dst_access_mask)).collect(),
        });
    }
    if i.memory_barrier_count != 0 {
        // SAFETY: as above.
        for b in unsafe { std::slice::from_raw_parts(i.p_memory_barriers, i.memory_barrier_count as usize) } {
            note(Call::Barrier { from: (b.src_stage_mask, b.src_access_mask), to: (b.dst_stage_mask, b.dst_access_mask) });
        }
    }
}

/// (`card_buffer` gives buffers that begin at address 0 here.)
unsafe extern "system" fn copy_buffer(_: vk::CommandBuffer, _: vk::Buffer, _: vk::Buffer, count: u32, regions: *const vk::BufferCopy) {
    // SAFETY: the caller's regions.
    for r in unsafe { std::slice::from_raw_parts(regions, count as usize) } {
        note(Call::Copied(r.src_offset, r.dst_offset));
    }
}

unsafe extern "system" fn update_buffer(_: vk::CommandBuffer, _: vk::Buffer, at: u64, _: u64, _: *const c_void) {
    note(Call::Marked(at));
}

unsafe extern "system" fn create_query_pool(_: vk::Device, _: *const c_void, _: *const c_void, out: *mut vk::QueryPool) -> vk::Result {
    // SAFETY: the caller's place for the answer.
    unsafe { *out = vk::QueryPool::from_raw(1) };
    vk::Result::SUCCESS
}

unsafe extern "system" fn reset_query_pool(_: vk::CommandBuffer, _: vk::QueryPool, _: u32, _: u32) {
    note(Call::ResetQueries);
}

unsafe extern "system" fn begin_query(_: vk::CommandBuffer, _: vk::QueryPool, slot: u32, _: vk::QueryControlFlags) {
    note(Call::Counts(slot));
}

unsafe extern "system" fn end_query(_: vk::CommandBuffer, _: vk::QueryPool, slot: u32) {
    note(Call::Counted(slot));
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn copy_queries(_: vk::CommandBuffer, _: vk::QueryPool, first: u32, n: u32, _: vk::Buffer, to: u64, _: u64, flags: vk::QueryResultFlags) {
    note(Call::Answers(first, n, to, flags.contains(vk::QueryResultFlags::WAIT)));
}

const SIZE: vk::Extent2D = vk::Extent2D { width: 64, height: 32 };

/// View `k` of image `image`.
fn view(image: u64, k: u64) -> View {
    View { raw: vk::ImageView::from_raw(image << 4 | k), image: vk::Image::from_raw(image) }
}

fn pass(colour: &[View], depth: View) -> Pass {
    let mut p = Pass { colours: colour.len(), depth, stencil: depth != View::default(), extent: SIZE, layers: 1, ..Default::default() };
    p.colour[..colour.len()].copy_from_slice(colour);
    p
}

fn clear_of(view: View, planes: P) -> Clear {
    let of = if planes.contains(P::COLOR) { P::COLOR } else { P::DEPTH | P::STENCIL };
    Clear { view, extent: SIZE, layers: 1, value: Default::default(), planes, of }
}

/// A list in the middle of its recording.
fn list() -> ListState {
    list_with(true, false)
}

fn list_with(fold: bool, narrow: bool) -> ListState {
    let mut s = ListState::new(0);
    s.record_into(Some(vk::CommandBuffer::from_raw(1)));
    (s.drawing.fold, s.drawing.narrow) = (fold, narrow);
    s
}

/// A draw, its pass left open.
fn draw(s: &mut ListState, p: &Pass) {
    s.enter(card().unwrap(), s.recording().unwrap(), p);
    note(Call::Work(0));
}

/// A draw a query may count.
fn counted_draw(s: &mut ListState, p: &Pass) {
    s.enter(card().unwrap(), s.recording().unwrap(), p);
    s.count_from_here(card().unwrap(), s.recording().unwrap());
    note(Call::Work(0));
}

/// The title's use: a query around everything, interrupted by one for each box. The boxes are counted, each inside the
/// one pass; the outer one, one over two passes and one with a draw left out are not.
#[test]
fn boxes_are_counted_apart() {
    let (a, b) = (pass(&[view(1, 0)], view(2, 0)), pass(&[view(3, 0)], view(2, 0)));
    let answers: crate::rec::occlusion::Answers = std::sync::Mutex::new(vec![None; 8]);
    let mut other = None;
    let got = calls(|| {
        let mut s = list();
        s.begin_query(9, 0);
        counted_draw(&mut s, &a);
        for k in 1..3 {
            s.begin_query(9, k);
            counted_draw(&mut s, &a);
            counted_draw(&mut s, &a);
            s.end_query(9, k, &answers);
        }
        counted_draw(&mut s, &a);
        s.begin_query(9, 3);
        counted_draw(&mut s, &a);
        counted_draw(&mut s, &b);
        counted_draw(&mut s, &b);
        s.end_query(9, 3, &answers);
        s.begin_query(9, 4);
        counted_draw(&mut s, &b);
        s.queries.missed();
        s.end_query(9, 4, &answers);
        s.end_query(9, 0, &answers);
        let all: Vec<_> = answers.lock().unwrap().clone();
        assert_eq!(all.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true, true, false, false, false, false, false]);
        assert!(s.resolve_queries(0x100, &all));
        other = Some(all);
    });
    let counts: Vec<_> = got.iter().filter(|c| matches!(c, Call::Counts(_) | Call::Counted(_) | Call::Answers(..) | Call::ResetQueries)).cloned().collect();
    use Call::*;
    assert_eq!(counts, [ResetQueries, Counts(0), Counted(0), Counts(1), Counted(1), Counts(2), Counted(2), Counts(3), Counted(3), Counts(4), Counted(4), Answers(1, 2, 0x108, true)]);
    // Never open over the end of a pass, nor begun outside one.
    let (mut inside, mut open) = (false, false);
    for c in &got {
        match c {
            Begin { .. } => inside = true,
            End => {
                assert!(!open, "{got:?}");
                inside = false;
            }
            Counts(_) => {
                assert!(inside && !open, "{got:?}");
                open = true;
            }
            Counted(_) => open = false,
            ResetQueries | Answers(..) => assert!(!inside),
            _ => {}
        }
    }
    // All are "seen" first, and the counts come behind that.
    let at = |f: fn(&Call) -> bool| got.iter().position(f).unwrap();
    let (seen, over) = (at(|c| matches!(c, Marked(0x100))), at(|c| matches!(c, Answers(..))));
    assert!(seen < over && barriers(&got[seen..over]) == 1 && barriers(&got[over..]) == 1);
    // Another list does not wait for them.
    let got = calls(|| assert!(list().resolve_queries(0x100, &other.take().unwrap())));
    assert!(got.contains(&Answers(1, 2, 0x108, false)));
}

/// A title barrier call of one full global barrier.
fn title_barrier(s: &mut ListState) {
    let all = Global { sync_before: 1, sync_after: 1, access_before: 0, access_after: 0 };
    record_groups(s, &[Group { ty: 0, count: 1, barriers: (&raw const all).cast() }]);
}

fn barriers(calls: &[Call]) -> usize {
    calls.iter().filter(|c| matches!(c, Call::Barrier { .. } | Call::Named { .. })).count()
}

fn begins(calls: &[Call]) -> usize {
    calls.iter().filter(|c| matches!(c, Call::Begin { .. })).count()
}

/// Where image view `v` is cleared: exactly once.
fn cleared_at(calls: &[Call], v: View) -> usize {
    let v = v.raw.as_raw();
    let mut at = calls.iter().enumerate().filter(|(_, c)| match c {
        Call::Begin { colour, depth } => colour.contains(&(v, true)) || depth.is_some_and(|d| d.0 == v && (d.1 || d.2)),
        _ => false,
    });
    let first = at.next().expect("a clear is recorded").0;
    assert!(at.next().is_none(), "once: {calls:?}");
    first
}

#[test]
fn a_barrier_waits_for_what_was_recorded() {
    assert_eq!(source(0), None);
    assert_eq!(source(work::ALL), Some((S::ALL_COMMANDS, A::MEMORY_WRITE)), "a new command buffer: what ran before it is not known");
    assert_eq!(source(work::DISPATCHES), Some((S::COMPUTE_SHADER | S::DRAW_INDIRECT, A::SHADER_WRITE)));
    let (stages, writes) = source(work::DRAWS | work::COPIES).unwrap();
    assert_eq!(stages, S::ALL_GRAPHICS | S::ALL_TRANSFER);
    assert!(writes.contains(A::COLOR_ATTACHMENT_WRITE | A::DEPTH_STENCIL_ATTACHMENT_WRITE | A::SHADER_WRITE | A::TRANSFER_WRITE));
}

/// The kinds follow the list: a barrier takes them, work brings them back, a new command buffer starts at all.
#[test]
fn a_list_knows_its_work_since_the_last_barrier() {
    let mut s = ListState::new(0);
    assert_eq!(s.drawing.since, work::ALL);
    assert!(s.barrier_source().is_some());
    assert_eq!(s.barrier_source().is_none(), scoped(), "nothing since the last one");
    s.outside_for(work::DISPATCHES);
    assert_eq!(s.drawing.since, work::DISPATCHES);
    s.outside();
    assert_eq!(s.drawing.since, work::ALL);
    s.barrier_source();
    s.record_into(None);
    assert_eq!(s.drawing.since, work::ALL);
}

#[test]
fn a_pass_begins_with_the_clears_of_its_targets() {
    let (a, b, z) = (view(1, 0), view(2, 0), view(3, 0));
    let got = calls(|| {
        let mut s = list();
        title_barrier(&mut s);
        s.clear_later(clear_of(a, P::COLOR));
        s.clear_later(clear_of(z, P::DEPTH));
        draw(&mut s, &pass(&[a, b], z));
        draw(&mut s, &pass(&[a, b], z));
        s.outside();
    });
    let begin = Call::Begin { colour: vec![(a.raw.as_raw(), true), (b.raw.as_raw(), false)], depth: Some((z.raw.as_raw(), true, false)) };
    assert_eq!(got[1..], [begin, Call::Work(0), Call::Work(0), Call::End], "one pass, no barrier but the title's");
}

/// Passes on one image with no title barrier between them are in order, a new command buffer's first one too.
#[test]
fn passes_on_one_target_are_in_order() {
    let (a, b, c) = (view(1, 0), view(2, 0), view(3, 0));
    let none = View::default();
    let got = calls(|| {
        let mut s = list();
        draw(&mut s, &pass(&[a], none));
        draw(&mut s, &pass(&[b], none));
        s.clear_later(clear_of(a, P::COLOR));
        draw(&mut s, &pass(&[c], none));
        title_barrier(&mut s);
        draw(&mut s, &pass(&[a], none));
    });
    let kinds: String = got.iter().map(|c| match c { Call::Begin { .. } => 'b', Call::End => 'e', Call::Barrier { .. } => '|', Call::Work(_) => 'w', _ => '?' }).collect();
    assert_eq!(kinds, "|bwebwe|bebwe|bw");
}

/// Every way on: whatever comes after a waiting clear finds it recorded.
#[test]
fn a_waiting_clear_is_recorded_before_anything_else() {
    let (a, b, z) = (view(1, 0), view(2, 0), view(3, 0));
    let none = View::default();
    let small = Pass { extent: vk::Extent2D { width: 32, height: 32 }, ..pass(&[a], none) };
    let sliced = Pass { layers: 2, ..pass(&[a], none) };
    type Next<'a> = (&'a str, &'a dyn Fn(&mut ListState));
    let ways: [Next<'_>; 16] = [
        ("a draw on something else", &|s| draw(s, &pass(&[b], none))),
        ("a draw that may read it, with no target", &|s| draw(s, &pass(&[], none))),
        ("a draw through another view (mip, slice, format)", &|s| draw(s, &pass(&[view(1, 1)], none))),
        ("a draw that has it twice", &|s| draw(s, &pass(&[a, view(1, 1)], none))),
        ("a draw on less of it", &|s| draw(s, &small)),
        ("a draw on other slices", &|s| draw(s, &sliced)),
        ("a dispatch, a capping pass", &|s| _ = s.outside_for(work::DISPATCHES)),
        ("a copy of textures", &|s| _ = s.outside_for(work::COPIES)),
        ("a copy of memory, a write, the list's end", &|s| _ = s.outside()),
        ("a cut, a submission", &|s| _ = s.take_recording()),
        ("a title barrier", &|s| _ = s.outside_for(0)),
        ("the same as the title makes it", &title_barrier),
        ("a second clear of it", &|s| s.clear_later(clear_of(a, P::COLOR))),
        ("one through another view", &|s| s.clear_later(clear_of(view(1, 1), P::COLOR))),
        ("a pass open again after it", &|s| draw(s, &pass(&[b], z))),
        ("more clears than wait", &|s| (10..19).for_each(|i| s.clear_later(clear_of(view(i, 0), P::COLOR)))),
    ];
    for (what, next) in ways {
        let mut left = 0;
        let got = calls(|| {
            let mut s = list();
            title_barrier(&mut s);
            draw(&mut s, &pass(&[b], z));
            s.clear_later(clear_of(a, P::COLOR));
            note(Call::Work(1));
            next(&mut s);
            left = s.drawing.waiting.iter().filter(|c| c.view == a).count();
            if let Some(i) = s.drawing.waiting.iter().position(|c| c.view == a) {
                s.drawing.waiting.remove(i);
            }
            note(Call::Work(2));
            s.outside();
        });
        let at = |w| got.iter().position(|c| *c == Call::Work(w)).unwrap();
        let clear = cleared_at(&got, a);
        assert!(at(1) < clear && clear < at(2), "{what}: {got:?}");
        // What the way itself records is behind it: the next draw, or the title's barrier.
        let next = got[at(1)..].iter().position(|c| matches!(c, Call::Work(0) | Call::Barrier { from: (S::ALL_COMMANDS, _), .. }));
        assert!(next.is_none_or(|n| clear < at(1) + n), "{what}: {got:?}");
        assert_eq!(left, usize::from(what == "a second clear of it"), "{what}: only the second one waits still");
    }
}

/// With narrow barriers a title barrier is recorded ahead of the next work, once, and at the list's end if none came.
#[test]
fn a_narrow_barrier_goes_ahead_of_the_next_work() {
    let barrier = |s: &mut ListState, before: (u32, u32), after: (u32, u32)| {
        let g = Global { sync_before: before.0, sync_after: after.0, access_before: before.1, access_after: after.1 };
        record_groups(s, &[Group { ty: 0, count: 1, barriers: (&raw const g).cast() }]);
    };
    let got = calls(|| {
        let mut s = list_with(false, true);
        title_barrier(&mut s);
        s.outside_for(work::DISPATCHES);
        note(Call::Work(1));
        barrier(&mut s, UNORDERED, READ);
        barrier(&mut s, TARGET, READ);
        barrier(&mut s, UNORDERED, INDIRECT);
        draw(&mut s, &pass(&[view(1, 0)], View::default()));
        barrier(&mut s, TARGET, FROM);
        s.take_recording();
    });
    let shaders = S::PRE_RASTERIZATION_SHADERS | S::FRAGMENT_SHADER | S::COMPUTE_SHADER;
    let reads = A::SHADER_READ | A::UNIFORM_READ;
    let want = [
        Call::Barrier { from: (S::ALL_COMMANDS, A::MEMORY_WRITE), to: (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE) },
        Call::Work(1),
        Call::Barrier { from: (S::COMPUTE_SHADER, A::SHADER_WRITE), to: (shaders | S::DRAW_INDIRECT, reads | A::INDIRECT_COMMAND_READ) },
        Call::Begin { colour: vec![(view(1, 0).raw.as_raw(), false)], depth: None },
        Call::Work(0),
        Call::End,
        Call::Barrier { from: (S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_WRITE), to: (S::ALL_TRANSFER, A::TRANSFER_READ | A::TRANSFER_WRITE) },
    ];
    assert_eq!(got, want);
}

/// A title barrier from `before` to `after`.
fn asks(s: &mut ListState, before: State, after: State) {
    let g = Global { sync_before: before.0, sync_after: after.0, access_before: before.1, access_after: after.1 };
    record_groups(s, &[Group { ty: 0, count: 1, barriers: (&raw const g).cast() }]);
}

/// A narrow list whose first barrier, the full one, is behind it, at `level`; what `f` has it record from there on.
fn past_the_first(level: u8, f: impl FnOnce(&mut ListState)) -> Vec<Call> {
    let got = named::at_level(level, || {
        calls(|| {
            let mut s = list_with(false, true);
            title_barrier(&mut s);
            s.outside_for(work::DISPATCHES);
            f(&mut s);
        })
    });
    assert!(matches!(got[0], Call::Barrier { from: (S::ALL_COMMANDS, _), .. }), "{got:?}");
    got[1..].to_vec()
}

const COLOUR_USE: A = A::from_raw(A::COLOR_ATTACHMENT_READ.as_raw() | A::COLOR_ATTACHMENT_WRITE.as_raw());

/// `LGX_NAMED_BARRIERS=2`: the title's barriers name memory, with the stages they had and nothing that empties the L2; the
/// one ahead of a word for the CPU is for all memory and all work.
#[test]
fn title_barriers_name_memory() {
    let run = |level| {
        past_the_first(level, |s| {
            asks(s, UNORDERED, READ);
            draw(s, &pass(&[view(1, 0)], View::default()));
            asks(s, TARGET, READ);
            s.outside_for(work::DISPATCHES);
            mark(s, 0x30_0000);
        })
    };
    let shaders = S::PRE_RASTERIZATION_SHADERS | S::FRAGMENT_SHADER | S::COMPUTE_SHADER;
    let reads = A::SHADER_READ | A::UNIFORM_READ;
    let want = [
        Call::Named { stages: (S::COMPUTE_SHADER, shaders), buffers: Some((A::SHADER_WRITE, reads)), images: vec![] },
        Call::Begin { colour: vec![(view(1, 0).raw.as_raw(), false)], depth: None },
        Call::Work(0),
        Call::End,
        Call::Named { stages: (S::COLOR_ATTACHMENT_OUTPUT, shaders), buffers: None, images: vec![(1, A::COLOR_ATTACHMENT_WRITE, A::SHADER_READ)] },
        Call::Barrier { from: (S::ALL_COMMANDS, A::MEMORY_WRITE), to: (S::ALL_COMMANDS, A::MEMORY_READ | A::MEMORY_WRITE) },
        Call::Marked(0x30_0000),
    ];
    assert_eq!(run(2), want);
    // Below that they are as they were.
    let plain = run(0);
    assert_eq!(run(1), plain);
    assert!(!plain.iter().any(|c| matches!(c, Call::Named { .. })));
    assert_eq!(barriers(&plain), 3);
}

/// Work the layer cannot name everything of is waited for with a barrier for all memory.
#[test]
fn what_is_not_known_is_not_named() {
    let last = |f: &dyn Fn(&mut ListState)| {
        let got = past_the_first(2, |s| {
            f(s);
            s.outside_for(work::DISPATCHES);
        });
        matches!(got.last(), Some(Call::Named { .. }))
    };
    let copy_to = |s: &mut ListState, place| {
        s.outside_to_copy(&[place], false);
        asks(s, INTO, READ);
    };
    assert!(last(&|s| copy_to(s, Place::bytes(0x1000, 0x100, true))));
    assert!(!last(&|s| copy_to(s, Place::image(vk::Image::from_raw(1), P::COLOR, true))), "the driver may copy images with draws");
    let drawn = |s: &mut ListState| {
        s.outside_for(work::DRAWS);
        asks(s, TARGET, READ);
    };
    assert!(!last(&drawn), "draws of the layer's own do not say into what");
    let read = |s: &mut ListState| {
        s.outside_for(work::DISPATCHES);
        asks(s, READ, INTO);
    };
    assert!(!last(&read), "behind reads alone");
}

/// A copy into an image is waited for by the next copy of it, whatever barriers came between that did not wait for copies,
/// though they name the image (the title may hand over another part of it), or that did not name it.
#[test]
fn a_copied_image_is_waited_for_until_a_barrier_shows_it_to_copies() {
    let names = |s: &mut ListState, before: State, after: State| {
        let g = Global { sync_before: before.0, sync_after: after.0, access_before: before.1, access_after: after.1 };
        let t = Texture { g, range: [1, P::COLOR.as_raw(), 0, 0, 0, 0], ..Default::default() };
        record_groups(s, &[Group { ty: 1, count: 1, barriers: (&raw const t).cast() }]);
    };
    let dispatch = |s: &mut ListState| _ = s.outside_for(work::DISPATCHES);
    let bytes = |s: &mut ListState| _ = s.outside_to_copy(&[Place::bytes(0x1000, 0x100, true)], true);
    let between: [&dyn Fn(&mut ListState); 6] = [
        &|_| {},
        &|s| names(s, READ, INTO),
        &|s| (names(s, READ, INTO), bytes(s)).1,
        &|s| (dispatch(s), names(s, UNORDERED, INTO), bytes(s)).2,
        &|s| (asks(s, INTO, READ), dispatch(s), bytes(s), dispatch(s)).3,
        &|s| (asks(s, INTO, READ), dispatch(s), asks(s, (1, 0), (1, 0)), bytes(s), dispatch(s)).4,
    ];
    for (k, between) in between.iter().enumerate() {
        for write in [false, true] {
            let got = past_the_first(2, |s| {
                let copy = |s: &mut ListState, write| _ = s.outside_to_copy(&[Place::image(vk::Image::from_raw(1), P::COLOR, write)], false);
                copy(s, true);
                note(Call::Work(1));
                between(s);
                copy(s, write);
                note(Call::Work(2));
            });
            let at = |n| got.iter().position(|c| *c == Call::Work(n)).unwrap();
            let of = |access| Access { of: 1, stage: S::ALL_TRANSFER, access };
            let next = of(if write { A::TRANSFER_WRITE } else { A::TRANSFER_READ });
            assert!(ordered(&of(A::TRANSFER_WRITE), &next, &got[at(1)..at(2)]), "case {k}, write {write}: {got:?}");
        }
    }
}

/// Images programs stored to are waited for by name, or, behind a global barrier, which may be about them, with all memory,
/// once for each use after it.
#[test]
fn stored_images_are_named_or_all_memory_is() {
    let store = |s: &mut ListState| {
        s.outside_for(work::DISPATCHES);
        s.stores_images(scope::COMPUTE_WRITE);
    };
    let got = past_the_first(2, |s| {
        store(s);
        asks(s, UNORDERED, READ);
        store(s);
        let t = Texture { g: Global { sync_before: UNORDERED.0, sync_after: READ.0, access_before: UNORDERED.1, access_after: READ.1 }, range: [7, P::COLOR.as_raw(), 0, 0, 0, 0], ..Default::default() };
        record_groups(s, &[Group { ty: 1, count: 1, barriers: (&raw const t).cast() }]);
        store(s);
        asks(s, UNORDERED, UNORDERED);
        s.outside_for(work::DISPATCHES);
        asks(s, UNORDERED, UNORDERED);
        s.outside_for(work::DISPATCHES);
    });
    let kinds: Vec<_> = got.iter().map(|c| match c {
        Call::Named { buffers: Some(_), images, .. } => images.iter().map(|i| i.0).collect(),
        Call::Barrier { from: (S::ALL_COMMANDS, _), .. } => panic!("more than was asked for: {got:?}"),
        Call::Barrier { .. } => vec![u64::MAX],
        c => panic!("{c:?}"),
    }).collect();
    assert_eq!(kinds, [vec![u64::MAX], vec![7], vec![u64::MAX], vec![]], "all memory; the texture named; all memory; seen by all programs since");
}

/// With the title's barriers naming memory the first one of a command buffer is what the title asks for, not a full one:
/// the command buffers before paid what they owed as they ended. (It may be about images they stored to: for all memory.)
/// A pass names its own targets.
#[test]
fn a_command_buffer_goes_on_where_the_one_before_ended() {
    let got = named::at_level(2, || {
        calls(|| {
            let mut s = list_with(false, true);
            asks(&mut s, UNORDERED, READ);
            draw(&mut s, &pass(&[view(1, 0)], view(5, 0)));
            draw(&mut s, &pass(&[view(2, 0)], view(5, 0)));
            copy::copy(&mut s, 0x10_0000, 0x20_0000, 0x100);
            s.take_recording();
        })
    });
    let shown: Vec<_> = got.iter().filter_map(|c| match c {
        Call::Named { images, .. } => Some(images.iter().map(|i| i.0).collect::<Vec<_>>()),
        Call::Barrier { from: (S::ALL_COMMANDS, _), .. } => panic!("more than was asked for: {got:?}"),
        Call::Barrier { .. } => Some(vec![u64::MAX]),
        _ => None,
    }).collect();
    assert_eq!(shown, [vec![u64::MAX], vec![1, 5], vec![2, 5], vec![], vec![]], "the title's, two passes', and before and behind the copy");
    let last = got.iter().rposition(|c| matches!(c, Call::Copied(..))).unwrap();
    assert!(matches!(got[last + 1..], [Call::Named { stages: (S::ALL_TRANSFER, S::ALL_COMMANDS), .. }]), "the copy is waited for before the end: {got:?}");
}

/// A barrier from targets to targets may leave what was drawn in caches of their own: the next one names it again.
#[test]
fn targets_are_named_until_they_are_written_back() {
    let got = past_the_first(2, |s| {
        draw(s, &pass(&[view(1, 0)], View::default()));
        asks(s, TARGET, TARGET);
        draw(s, &pass(&[view(2, 0)], View::default()));
        asks(s, TARGET, READ);
        s.outside_for(work::DISPATCHES);
    });
    let named: Vec<_> = got.iter().filter_map(|c| if let Call::Named { images, .. } = c { Some(images.clone()) } else { None }).collect();
    let to = |after| move |image| (image, A::COLOR_ATTACHMENT_WRITE, after);
    assert_eq!(named, [vec![to(COLOUR_USE)(1)], [1, 2].map(to(A::SHADER_READ)).to_vec()]);
}

/// From level 1 on the order of passes on one target names what was drawn, and no buffer.
#[test]
fn passes_in_a_row_name_their_targets() {
    let none = View::default();
    let got = named::at_level(1, || {
        calls(|| {
            let mut s = list();
            title_barrier(&mut s);
            for i in [1, 2, 1] {
                draw(&mut s, &pass(&[view(i, 0)], none));
            }
        })
    });
    let stages = S::COLOR_ATTACHMENT_OUTPUT | S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS;
    let images = [1, 2].map(|i| (i, A::COLOR_ATTACHMENT_WRITE, COLOUR_USE)).to_vec();
    assert_eq!(barriers(&got), 2);
    assert!(got.contains(&Call::Named { stages: (stages, stages), buffers: None, images }), "{got:?}");
}

/// New images get their layouts in one call, and none makes none.
#[test]
fn new_images_take_one_call() {
    let got = calls(|| {
        let images = |n: u64| (1..=n).map(|i| (vk::Image::from_raw(i), P::COLOR));
        lgx_vk::submit::new_images(card().unwrap(), vk::CommandBuffer::from_raw(1), images(5));
        lgx_vk::submit::new_images(card().unwrap(), vk::CommandBuffer::from_raw(1), images(0));
    });
    assert_eq!(got, [Call::Images(5)]);
}

/// Buffer copies in a row that share no bytes wait once and are waited for once; without the switch each has two
/// barriers of its own. The same for writes of words, which each wait.
#[test]
fn copies_apart_share_their_barriers() {
    let run = |narrow: bool| {
        calls(|| {
            let mut s = list_with(false, narrow);
            s.outside_for(work::DISPATCHES);
            note(Call::Work(0));
            for i in 0..3 {
                copy::copy(&mut s, 0x10_0000 + 0x100 * i, 0x20_0000 + 0x100 * i, 0x100);
            }
            for i in 0..3 {
                mark(&mut s, 0x30_0000 + 8 * i);
            }
            s.outside_for(work::DISPATCHES);
            note(Call::Work(1));
        })
    };
    let (fenced, narrow) = (run(false), run(true));
    assert_eq!((barriers(&fenced), barriers(&narrow)), (12, 5));
    let work = |c: &[Call]| c.iter().filter(|c| !matches!(c, Call::Barrier { .. })).cloned().collect::<Vec<_>>();
    assert_eq!(work(&fenced), work(&narrow));
    assert!(matches!(narrow[narrow.len() - 2], Call::Barrier { from: (S::ALL_TRANSFER, A::TRANSFER_WRITE), to: (S::ALL_COMMANDS, _) }));
}

/// A write of a title word, as `rec::gate` makes it.
fn mark(s: &mut ListState, va: u64) {
    let narrow = s.drawing.narrow;
    let cb = if narrow { s.outside_to_mark(Place::bytes(va, 4, true)) } else { s.outside() };
    assert!(gate::write_words(cb.unwrap(), va, &[1], !narrow));
}

/// Without the switch clears never wait; passes in a row on one target are put in order all the same.
#[test]
fn without_the_switch_passes_are_as_before() {
    let (a, none) = (view(1, 0), View::default());
    let got = calls(|| {
        let mut s = list();
        s.drawing.fold = false;
        draw(&mut s, &pass(&[a], none));
        draw(&mut s, &pass(&[a, view(2, 0)], none));
    });
    // (The first is for what the lists before this one drew.)
    assert_eq!((begins(&got), barriers(&got)), (2, 2));
}

/// States of the title's: sync and access.
type State = (u32, u32);
const TARGET: State = (0x40, 0x8);
const TESTED: State = (0x20, 0x20);
const READ: State = (0x1000, 0x80);
const UNORDERED: State = (0x1000, 0x10);
const INDIRECT: State = (0x800, 0x200);
const INDICES: State = (0x4, 0x4);
const VERTICES: State = (0x8, 0x1);
const FROM: State = (0x200, 0x800);
const INTO: State = (0x200, 0x400);

/// What one piece of work does with a texture or buffer.
#[derive(Debug, Clone, Copy)]
struct Access {
    of: u64,
    stage: S,
    access: A,
}

const WRITES: A = A::from_raw(A::SHADER_WRITE.as_raw() | A::COLOR_ATTACHMENT_WRITE.as_raw() | A::DEPTH_STENCIL_ATTACHMENT_WRITE.as_raw() | A::TRANSFER_WRITE.as_raw());
const READS: A = A::from_raw(
    A::SHADER_READ.as_raw() | A::INDIRECT_COMMAND_READ.as_raw() | A::INDEX_READ.as_raw() | A::COLOR_ATTACHMENT_READ.as_raw() | A::DEPTH_STENCIL_ATTACHMENT_READ.as_raw() | A::TRANSFER_READ.as_raw(),
);

/// The stages `ALL_GRAPHICS` stands for (`LGX_SCOPED_BARRIERS` names it).
const GRAPHICS: S = S::from_raw(
    S::DRAW_INDIRECT.as_raw() | S::INDEX_INPUT.as_raw() | S::VERTEX_ATTRIBUTE_INPUT.as_raw() | S::VERTEX_INPUT.as_raw() | S::PRE_RASTERIZATION_SHADERS.as_raw()
        | S::VERTEX_SHADER.as_raw() | S::TASK_SHADER_EXT.as_raw() | S::MESH_SHADER_EXT.as_raw() | S::FRAGMENT_SHADER.as_raw() | S::EARLY_FRAGMENT_TESTS.as_raw()
        | S::LATE_FRAGMENT_TESTS.as_raw() | S::COLOR_ATTACHMENT_OUTPUT.as_raw(),
);

/// A barrier side with its short forms written out.
fn spelled((s, a): (S, A)) -> (S, A) {
    let s = if s.contains(S::ALL_GRAPHICS) { s | GRAPHICS } else { s };
    let s = if s.contains(S::ALL_COMMANDS) { S::from_raw(u64::MAX) } else { s };
    let a = if a.contains(A::MEMORY_READ) { a | READS } else { a };
    (s, if a.contains(A::MEMORY_WRITE) { a | WRITES } else { a })
}

/// Whether the barriers in `between` put `y` behind `x`, and let it see what `x` wrote (Vulkan's rules: a chain of
/// barriers from the stage of `x` to that of `y`, one of them making the write available and one from there on making it
/// visible). One that names memory does the latter for a texture only if it names its image, and for the rest only if it
/// names buffers.
fn ordered(x: &Access, y: &Access, between: &[Call]) -> bool {
    let wrote = x.access & WRITES;
    let (mut reached, mut available, mut visible) = (x.stage, false, wrote.is_empty());
    for c in between {
        if let Call::Named { stages: (from, to), buffers, images } = c {
            let (from, to) = (spelled((*from, A::NONE)).0, spelled((*to, A::NONE)).0);
            if !from.intersects(reached) {
                continue;
            }
            reached |= to;
            let of = if x.of < BUFFERS.start { images.iter().find(|i| i.0 == x.of).map(|i| (i.1, i.2)) } else { *buffers };
            if let Some((before, after)) = of {
                available |= from.contains(x.stage) && before.contains(wrote);
                visible |= available && to.contains(y.stage) && after.contains(y.access);
            }
            continue;
        }
        let Call::Barrier { from, to } = c else { continue };
        let (from, to) = (spelled(*from), spelled(*to));
        if from.0.intersects(reached) {
            available |= from.0.contains(x.stage) && from.1.contains(wrote);
            reached |= to.0;
            visible |= available && to.0.contains(y.stage) && to.1.contains(y.access);
        }
    }
    reached.contains(y.stage) && visible
}

/// What a texture goes through, in order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Clear,
    Job(usize),
    Copy,
}

#[derive(Default)]
struct Job {
    uses: Vec<Access>,
    targets: Vec<u64>,
}

/// A title that records work at random, with the barriers its own states ask for and none besides.
struct Title {
    s: ListState,
    seed: u64,
    states: std::collections::BTreeMap<u64, State>,
    jobs: Vec<Job>,
    steps: Vec<(u64, Step)>,
}

const COLOURS: std::ops::Range<u64> = 1..5;
const DEPTHS: std::ops::Range<u64> = 5..7;
const BUFFERS: std::ops::Range<u64> = 101..105;
const WORD: u64 = 200;
/// Bytes of each buffer; buffer `n` lies at `n` times that.
const ROOM: u64 = 0x1_0000;

impl Title {
    /// Everything was written by copies of command buffers before.
    fn new(seed: u64, fold: bool, narrow: bool) -> Title {
        let states = COLOURS.chain(DEPTHS).chain(BUFFERS).map(|r| (r, INTO)).collect();
        Title { s: list_with(fold, narrow), seed: seed * 2 + 1, states, jobs: Vec::new(), steps: Vec::new() }
    }

    fn roll(&mut self, n: u64) -> u64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 20) % n
    }

    fn one(&mut self, of: std::ops::Range<u64>) -> u64 {
        of.start + self.roll(of.end - of.start)
    }

    /// `n` textures and buffers that are not in `but`.
    fn some(&mut self, n: u64, but: &[u64]) -> Vec<u64> {
        let mut got: Vec<u64> = Vec::new();
        for _ in 0..n {
            let r = if self.roll(2) == 0 { self.one(COLOURS) } else { self.one(BUFFERS) };
            if !but.contains(&r) && !got.contains(&r) {
                got.push(r);
            }
        }
        got
    }

    /// The title's barriers into the states `to`: one call or one each. A texture's change of state names it, as the
    /// title's do; any other is of a type at random.
    fn states(&mut self, to: &[(u64, State)]) {
        let mut all = Vec::new();
        for &(r, to) in to {
            let was = self.states.insert(r, to).unwrap();
            // (The layer keeps copies in order itself.)
            if was != to || to == UNORDERED || (to == INTO && !self.s.drawing.narrow) {
                all.push((r, Global { sync_before: was.0, sync_after: to.0, access_before: was.1, access_after: to.1 }));
            }
        }
        let each = if self.roll(2) == 0 { all.len().max(1) } else { 1 };
        for some in all.chunks(each) {
            let (mut globals, mut textures, mut buffers) = (Vec::new(), Vec::new(), Vec::new());
            for &(r, g) in some {
                let any = self.roll(2) == 0;
                if r < BUFFERS.start && (any || g.access_before != g.access_after) {
                    let planes = if DEPTHS.contains(&r) { P::DEPTH | P::STENCIL } else { P::COLOR };
                    textures.push(Texture { g, range: [r as u32, planes.as_raw(), 0, 0, 0, 0], ..Default::default() });
                } else if any || r < BUFFERS.start {
                    globals.push(g);
                } else {
                    buffers.push(Buffer { g, ..Default::default() });
                }
            }
            let groups = [(globals.len(), globals.as_ptr().cast::<u8>()), (textures.len(), textures.as_ptr().cast()), (buffers.len(), buffers.as_ptr().cast())];
            let groups = [0, 1, 2].map(|ty| Group { ty, count: groups[ty as usize].0 as u32, barriers: groups[ty as usize].1 });
            record_groups(&mut self.s, &groups);
        }
    }

    fn work(&mut self, uses: Vec<Access>, targets: Vec<u64>) {
        for a in uses.iter().filter(|a| a.of < BUFFERS.start && a.access.contains(A::SHADER_WRITE)) {
            self.s.stores_images(if a.stage == S::COMPUTE_SHADER { scope::COMPUTE_WRITE } else { scope::PIXEL_WRITE });
        }
        let n = self.jobs.len();
        self.steps.extend(uses.iter().map(|a| a.of).chain(targets.iter().copied()).map(|r| (r, Step::Job(n))));
        self.jobs.push(Job { uses, targets });
        note(Call::Work(n));
    }

    fn draw(&mut self) {
        let mut colours: Vec<u64> = (0..self.roll(3)).map(|_| self.one(COLOURS)).collect();
        colours.dedup();
        let depth = (self.roll(2) == 0).then(|| self.one(DEPTHS));
        let mut to: Vec<_> = colours.iter().map(|&c| (c, TARGET)).chain(depth.map(|d| (d, TESTED))).collect();
        let (mut uses, mut records) = (Vec::new(), None);
        for r in self.some(3, &colours) {
            let read = |stage, access| Access { of: r, stage, access };
            let (state, a) = match self.roll(if BUFFERS.contains(&r) { 5 } else { 2 }) {
                0 => (READ, read(S::FRAGMENT_SHADER, A::SHADER_READ)),
                1 => (UNORDERED, read(S::FRAGMENT_SHADER, A::SHADER_WRITE)),
                2 => (INDICES, read(S::INDEX_INPUT, A::INDEX_READ)),
                3 => (VERTICES, read(S::PRE_RASTERIZATION_SHADERS, A::SHADER_READ)),
                _ => {
                    // (The capping pass reads the records.)
                    to.push((r, INDIRECT));
                    records = Some(read(S::COMPUTE_SHADER, A::SHADER_READ));
                    continue;
                }
            };
            to.push((r, state));
            uses.push(a);
        }
        self.states(&to);
        if let Some(a) = records {
            self.s.outside_for(work::DISPATCHES | work::COPIES);
            self.work(vec![a], Vec::new());
        }
        let views: Vec<_> = colours.iter().map(|&c| view(c, 0)).collect();
        self.s.enter(card().unwrap(), self.s.recording().unwrap(), &pass(&views, depth.map_or(View::default(), |d| view(d, 0))));
        self.work(uses, colours.into_iter().chain(depth).collect());
    }

    fn clear(&mut self) {
        let (r, state, planes) = match self.roll(3) {
            0 => (self.one(DEPTHS), TESTED, P::DEPTH | P::STENCIL),
            _ => (self.one(COLOURS), TARGET, P::COLOR),
        };
        self.states(&[(r, state)]);
        self.steps.push((r, Step::Clear));
        assert!(clear::record(&mut self.s, Some(clear_of(view(r, 0), planes)), &[]));
    }

    fn dispatch(&mut self) {
        let into = self.some(1, &[]);
        let from = self.some(3, &into);
        let to: Vec<_> = into.iter().map(|&r| (r, UNORDERED)).chain(from.iter().map(|&r| (r, READ))).collect();
        self.states(&to);
        self.s.outside_for(work::DISPATCHES);
        let of = |r: &u64, access| Access { of: *r, stage: S::COMPUTE_SHADER, access };
        self.work(into.iter().map(|r| of(r, A::SHADER_READ | A::SHADER_WRITE)).chain(from.iter().map(|r| of(r, A::SHADER_READ))).collect(), Vec::new());
    }

    /// A copy into a texture, as `rec::texcopy` makes it.
    fn copy(&mut self) {
        let (into, from) = (self.one(COLOURS), self.one(BUFFERS));
        self.states(&[(into, INTO), (from, FROM)]);
        match self.s.drawing.narrow {
            true => self.s.outside_to_copy(&[Place::image(vk::Image::from_raw(into), P::COLOR, true), Place::bytes(from * ROOM, ROOM, false)], false),
            false => self.s.outside_for(work::COPIES),
        };
        let of = |of, access| Access { of, stage: S::ALL_TRANSFER, access };
        self.work(vec![of(into, A::TRANSFER_WRITE), of(from, A::TRANSFER_READ)], Vec::new());
    }

    /// Copies of buffers, which come without barriers of the title's.
    fn buffers(&mut self) {
        for _ in 0..=self.roll(3) {
            let (into, from) = (self.one(BUFFERS), self.one(BUFFERS));
            if into != from {
                self.steps.extend([from, into].map(|r| (r, Step::Copy)));
                copy::copy(&mut self.s, into * ROOM, from * ROOM, ROOM);
            }
        }
    }

    /// Records `n` pieces of work; what the card was given.
    fn play(&mut self, n: usize) -> Vec<Call> {
        calls(|| {
            for _ in 0..n {
                match self.roll(11) {
                    0..3 => self.draw(),
                    3..5 => self.clear(),
                    5..7 => self.dispatch(),
                    7 => self.copy(),
                    8..10 => self.buffers(),
                    _ => mark(&mut self.s, WORD * ROOM),
                }
            }
            self.s.take_recording();
        })
    }

    /// Whether `got` does what the title asked for in an order that holds on the card.
    fn check(&self, got: &[Call]) -> Result<(), String> {
        // What touches each texture and buffer comes in the title's order.
        let mut steps = Vec::new();
        let mut uses: Vec<(usize, Access)> = Vec::new();
        for (at, c) in got.iter().enumerate() {
            match c {
                Call::Begin { colour, depth } => {
                    let colours = colour.iter().map(|&(v, clear)| (v, clear, S::COLOR_ATTACHMENT_OUTPUT, A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE));
                    let depths = depth.iter().map(|&(v, z, s)| (v, z || s, S::EARLY_FRAGMENT_TESTS | S::LATE_FRAGMENT_TESTS, A::DEPTH_STENCIL_ATTACHMENT_READ | A::DEPTH_STENCIL_ATTACHMENT_WRITE));
                    for (v, clear, stage, access) in colours.chain(depths) {
                        uses.push((at, Access { of: v >> 4, stage, access }));
                        steps.extend(clear.then_some((v >> 4, Step::Clear)));
                    }
                }
                Call::Work(n) => {
                    let job = &self.jobs[*n];
                    uses.extend(job.uses.iter().map(|&a| (at, a)));
                    steps.extend(job.uses.iter().map(|a| a.of).chain(job.targets.iter().copied()).map(|r| (r, Step::Job(*n))));
                }
                Call::Copied(from, into) => {
                    for (at_va, access) in [(from, A::TRANSFER_READ), (into, A::TRANSFER_WRITE)] {
                        uses.push((at, Access { of: at_va / ROOM, stage: S::ALL_TRANSFER, access }));
                        steps.push((at_va / ROOM, Step::Copy));
                    }
                }
                Call::Marked(_) => uses.push((at, Access { of: WORD, stage: S::ALL_TRANSFER, access: A::TRANSFER_WRITE })),
                _ => {}
            }
        }
        for r in self.states.keys() {
            let of = |all: &[(u64, Step)]| all.iter().filter(|s| s.0 == *r).map(|s| s.1).collect::<Vec<_>>();
            if of(&steps) != of(&self.steps) {
                return Err(format!("{r}: {:?} for {:?}", of(&steps), of(&self.steps)));
            }
        }
        // The copies of the command buffers before are over too.
        let before = |of| Access { of, stage: S::ALL_TRANSFER, access: A::TRANSFER_WRITE };
        for (j, (at, y)) in uses.iter().enumerate() {
            if !ordered(&before(y.of), y, &got[..*at]) {
                return Err(format!("{y:?} at {at} is not behind the command buffers before"));
            }
            // (A word is the sign that all before it is done.)
            let meets = |x: &Access| y.of == WORD || (x.of == y.of && !((x.access | y.access) & WRITES).is_empty());
            for (from, x) in uses[..j].iter().filter(|(_, x)| meets(x)) {
                if !ordered(x, y, &got[*from..*at]) {
                    return Err(format!("{y:?} at {at} is not behind {x:?} at {from}: {:?}", &got[*from..=*at]));
                }
            }
        }
        Ok(())
    }
}

/// Random work in every mix of the switches: nothing the title may count on is lost, and there are fewer passes and
/// barriers for it. (Without either switch only the counts are taken: passes in a row on one target are in no order.)
#[test]
fn no_order_is_lost() {
    random_work(0);
}

/// The same where barriers name memory.
#[test]
fn no_order_is_lost_with_named_barriers() {
    let named = [1, 2].map(random_work);
    assert!(named[0] > 0 && named[1] > named[0], "more of them at level 2: {named:?}");
}

/// How many barriers named memory at `level`. (`LGX_TEST_SEEDS=<first>+<number>`: other lists than the usual 400.)
fn random_work(level: u8) -> usize {
    let asked = std::env::var("LGX_TEST_SEEDS").ok();
    let (first, lists) = asked.as_deref().and_then(|v| v.split_once('+')).map_or((0, 400), |(a, n)| (a.parse().unwrap(), n.parse::<usize>().unwrap()));
    let mut counts = Vec::new();
    let mut named = 0;
    for (fold, narrow) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut passes, mut full, mut all) = (0, 0, 0);
        for seed in first..first + lists as u64 {
            let mut t = Title::new(seed, fold, narrow);
            let got = named::at_level(level, || t.play(40));
            if fold || narrow {
                t.check(&got).unwrap_or_else(|e| panic!("seed {seed}, fold {fold}, narrow {narrow}: {e}"));
                let bare: Vec<_> = got.iter().filter(|c| !matches!(c, Call::Barrier { .. } | Call::Named { .. })).cloned().collect();
                assert!(t.check(&bare).is_err(), "the check sees missing barriers");
            }
            passes += begins(&got);
            all += barriers(&got);
            named += got.iter().filter(|c| matches!(c, Call::Named { .. })).count();
            full += got.iter().filter(|c| matches!(c, Call::Barrier { from: (S::ALL_COMMANDS, _), to: (S::ALL_COMMANDS, _) })).count();
        }
        println!("level {level}, fold {fold}, narrow {narrow}: {passes} passes, {all} barriers, {full} of them full");
        counts.push((passes, all, full));
    }
    assert!(counts[1].0 < counts[0].0 && counts[3].0 < counts[2].0, "folded clears save passes");
    assert!(counts[1].1 < counts[0].1, "and the barriers around them");
    assert!(counts[3].1 < counts[1].1, "narrow ones are fewer, being recorded when needed");
    // (With named barriers those ahead of the words are full too.)
    assert!(level == 2 || counts[3].2 <= lists, "and only the first of a list is full");
    named
}

/// Of a depth and stencil image in a new command buffer: a pass over its depth alone puts its depth in order, and what wrote
/// its stencil before is still not known.
#[test]
fn planes_of_one_target_are_put_in_order_apart() {
    use ash::vk::{Handle, ImageAspectFlags as P};
    let (image, other) = (ash::vk::Image::from_raw(7), ash::vk::Image::from_raw(8));
    let both = P::DEPTH | P::STENCIL;
    let mut w = Written::ANY;
    w.settle(image, P::DEPTH);
    assert!(!w.has(image, P::DEPTH) && w.has(image, P::STENCIL) && w.has(image, both) && w.has(other, P::DEPTH));
    w.settle(image, P::STENCIL);
    assert!(!w.has(image, both));
    w.add(image, P::STENCIL);
    assert!(!w.has(image, P::DEPTH) && w.has(image, P::STENCIL));
    // Where all are known: by plane too, and both of one image are one entry.
    w.clear();
    w.add(image, P::DEPTH);
    assert!(w.has(image, P::DEPTH) && !w.has(image, P::STENCIL));
    w.add(image, P::STENCIL);
    assert_eq!(w.all(), Some(&[(image, both)][..]));
}

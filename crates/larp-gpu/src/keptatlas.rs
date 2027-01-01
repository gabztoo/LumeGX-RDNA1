//! The sun cascades' depth texture kept from one frame to the next (`LARP_CASCADE_TURNS`, off
//! unless `1`): `apps/larp`'s `cascadeturns` leaves the drawing of a far cascade out in every
//! other frame, and its tile must still hold what the frame before drew.
//!
//! The title gives the texture back each frame: its last barrier takes it to UNDEFINED, its first
//! of the next frame out of it, and D3D12 keeps nothing across that. It is also a member of the
//! title's alias pool, whose memory others take meanwhile where the host copies share it. With
//! the switch on it shares its memory with nothing (`crate::poolheap`, some 13 MB) and rests in
//! the layout shaders read it in between two frames ([`Kept::barrier`]). With it off, nothing
//! here changes a barrier or a placement.
//!
//! Which texture it is, those passes say: the one they set as their depth target, each inside
//! [`drawing`] ([`written`]). Its shape alone does not: the title has a second one of half the size,
//! a third of 2048 at some settings, and the particles' shadows, a quarter to all of its size by
//! their setting. What anything else draws or clears in it is counted ([`others`]): over a tile that
//! was not drawn anew it would come to lie on what the frame before left. The title itself empties
//! the texture in a frame without sun shadows (indoors), in a pass that stands for all cascades'
//! ([`no_cascades`]): nothing is drawn or read there, and nothing kept past it.
//!
//! Which pass a call belongs to is known on the title's thread alone. Where lists are written down and
//! recorded by threads of ours (`crate::thin`), the texture is looked up at the title's call
//! ([`named`]), and the recording says nothing.
//!
//! [`ready`] says whether what a frame drew is there for the next: only once the texture was
//! given back twice since it was made, so that every first barrier recorded from then on was seen
//! to keep it. [`generation`] changes with each new texture.
//!
//! With the Series X's settings the texture is one of 2048x8192 and no member of the pool (the one of half its
//! size is). It has memory of its own, and the title never gives it back: no barrier takes it to
//! UNDEFINED or out of it, so none is to be changed and what is drawn stays. That is known by what
//! is seen, not by the setting: more than [`STEADY`] frames drew into it since the last such barrier
//! ([`Kept::is_ready`]). Should one come after all, what the texture held counts as lost, and the count
//! begins anew. The title asks unordered access for it there: a barrier that opens it to shaders' writes counts
//! among the [`others`].

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// The least width of a texture that may be it. (Narrower ones of the shape are the particles'
/// shadows at their lowest setting.)
const LEAST_WIDTH: u64 = 512;

/// DXGI_FORMAT_R16_TYPELESS.
const R16_TYPELESS: u32 = 53;

/// Frames that draw into a texture before it counts as one the title never gives back. A frame's
/// barriers are recorded before it is submitted, and the title is two frames ahead of that at most.
const STEADY: u32 = 4;

/// Whether the switch is on.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_CASCADE_TURNS").is_ok_and(|v| v.trim() == "1"))
}

/// Whether a texture of this format and size may be the cascades': one 16-bit depth texture of four
/// square tiles, one above the other. Each of these has its memory to itself.
pub(crate) fn is_atlas(format: u32, width: u64, height: u32, layers: u16, levels: u16, depth: bool) -> bool {
    depth && format == R16_TYPELESS && width >= LEAST_WIDTH && u64::from(height) == 4 * width && layers == 1 && levels == 1
}

/// The state of the texture's barriers.
pub(crate) struct Kept {
    /// The host texture seen last, and how often it was given back.
    texture: AtomicUsize,
    given_back: AtomicU32,
    /// Whether an entry that takes it from no layout was seen: the first one of a new texture
    /// begins there, whatever was recorded before it.
    begun: AtomicBool,
    generation: AtomicU32,
    /// The last frame whose cascades were drawn into it, and how many were since an entry from or to no
    /// layout was seen, of any part of it.
    drawn: AtomicU64,
    frames: AtomicU32,
}

/// What stands in place of one side of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// The entry is passed as it is.
    AsIs,
    /// It begins a frame's use: the texture is in its resting layout, not in none.
    FromRest,
    /// It ends one: the texture goes to its resting layout, not to none.
    ToRest,
}

impl Kept {
    const fn new() -> Self {
        Self {
            texture: AtomicUsize::new(0),
            given_back: AtomicU32::new(0),
            begun: AtomicBool::new(false),
            generation: AtomicU32::new(1),
            drawn: AtomicU64::new(0),
            frames: AtomicU32::new(0),
        }
    }

    /// The entry of host texture `texture` that comes from (`from_none`) or goes to (`to_none`)
    /// no layout. Lists written down are recorded by several threads (`crate::thin`): the last entry
    /// of a new texture's first frame can come here ahead of the first.
    pub(crate) fn barrier(&self, texture: usize, from_none: bool, to_none: bool) -> Entry {
        if self.texture.swap(texture, Ordering::AcqRel) != texture {
            self.anew();
        }
        if from_none || to_none {
            self.frames.store(0, Ordering::Release);
        }
        match (from_none, to_none) {
            (true, false) => {
                let begun = self.begun.swap(true, Ordering::AcqRel);
                if begun && self.given_back.load(Ordering::Acquire) > 0 {
                    Entry::FromRest
                } else {
                    self.lost();
                    Entry::AsIs
                }
            }
            (false, true) => {
                self.given_back.fetch_add(1, Ordering::AcqRel);
                Entry::ToRest
            }
            _ => Entry::AsIs,
        }
    }

    /// An entry ends what the texture or a part of it holds.
    pub(crate) fn lost(&self) {
        self.frames.store(0, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    /// A cascade is drawn into it in `frame`. (One still told of a frame before counts no frame.)
    fn drew(&self, frame: u64) {
        if self.drawn.fetch_max(frame, Ordering::AcqRel) < frame {
            self.frames.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// The texture goes: nothing of it is to be counted on.
    pub(crate) fn gone(&self) {
        self.texture.store(0, Ordering::Release);
        self.anew();
    }

    fn anew(&self) {
        self.given_back.store(0, Ordering::Release);
        self.begun.store(false, Ordering::Release);
        self.lost();
    }

    fn is_ready(&self) -> bool {
        self.given_back.load(Ordering::Acquire) >= 2 || self.frames.load(Ordering::Acquire) > STEADY
    }
}

pub(crate) static KEPT: Kept = Kept::new();

/// The title's texture the cascades' passes drew into last; 0 before the first.
static ATLAS: AtomicUsize = AtomicUsize::new(0);

/// Whether the title's texture `resource` is the one the cascades' passes draw into.
pub(crate) fn is_it(resource: crate::object::This) -> bool {
    !resource.is_null() && ATLAS.load(Ordering::Acquire) == resource as usize
}

/// The title's pool of targets is placed anew: no texture of before is there.
pub(crate) fn pool_gone() {
    ATLAS.store(0, Ordering::Release);
    KEPT.gone();
}

/// A barrier opens the texture to shaders' writes.
pub(crate) fn opened() {
    OTHERS.fetch_add(1, Ordering::AcqRel);
}

/// The title lets its texture `resource` go: another may get its address.
pub(crate) fn released(resource: crate::object::This) {
    if on() && ATLAS.compare_exchange(resource as usize, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        KEPT.gone();
    }
}

static PAUSED: AtomicBool = AtomicBool::new(false);

/// Has the far cascades drawn in turns from the next frame on (`turns`), or all of them in every
/// frame as the title does, to compare the two in one run (a step of `LARP_INPUT_SCRIPT`). The
/// texture keeps its contents either way. False, and nothing done, with the switch off.
pub fn set_turns(turns: bool) -> bool {
    if on() {
        PAUSED.store(!turns, Ordering::Release);
    }
    on()
}

/// Whether all cascades are drawn in every frame for now ([`set_turns`]).
pub fn paused() -> bool {
    PAUSED.load(Ordering::Acquire)
}

/// Whether the texture holds what the last frame that drew into it left.
pub fn ready() -> bool {
    on() && KEPT.is_ready()
}

/// Another number whenever what the texture held is lost.
pub fn generation() -> u32 {
    KEPT.generation.load(Ordering::Acquire)
}

/// The title's pass a thread is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pass {
    Other,
    Cascade,
    /// The one of a frame without sun shadows.
    NoCascades,
}

thread_local! {
    static PASS: std::cell::Cell<Pass> = const { std::cell::Cell::new(Pass::Other) };
}

/// Runs `pass`, the title's drawing of one cascade, on this thread.
pub fn drawing<T>(pass: impl FnOnce() -> T) -> T {
    inside(Pass::Cascade, pass)
}

/// Runs `pass`, the title's stand-in for the cascades in a frame without sun shadows.
pub fn no_cascades<T>(pass: impl FnOnce() -> T) -> T {
    inside(Pass::NoCascades, pass)
}

fn inside<T>(which: Pass, pass: impl FnOnce() -> T) -> T {
    let before = PASS.replace(which);
    let result = pass();
    PASS.set(before);
    result
}

static OTHERS: AtomicU32 = AtomicU32::new(0);

/// Texture `resource` is set as a depth target that is written, or cleared, by this thread. Nothing
/// where the thread records a call written down: [`named`] was told of it.
pub(crate) fn written(resource: crate::object::This) {
    if on() && !crate::thin::recording_here() && crate::resource::cascade_atlas(resource) {
        note(&ATLAS, &KEPT, &OTHERS, resource as usize, PASS.get(), crate::frame::current());
    }
}

/// The title calls for depth view `handle` as a target, or clears it, in a list that is written down.
pub(crate) fn named(handle: u64) {
    #[cfg(test)]
    NAMED.with_borrow_mut(|n| n.push((handle, PASS.get(), crate::thin::recording_here())));
    if !on() {
        return;
    }
    if let Some(view) = crate::descriptor::dsv_record(handle).filter(|v| writes(v.depth_desc().map(|d| d.Flags.0))) {
        written(view.resource);
    }
}

/// Whether a view with these flags (none: a view without a description) may be written through.
fn writes(flags: Option<i32>) -> bool {
    use windows::Win32::Graphics::Direct3D12::D3D12_DSV_FLAG_READ_ONLY_DEPTH;
    flags.is_none_or(|f| f & D3D12_DSV_FLAG_READ_ONLY_DEPTH.0 == 0)
}

#[cfg(test)]
thread_local! {
    /// What [`named`] was told on this thread: the view, the pass, and whether the thread was
    /// recording a call written down.
    static NAMED: std::cell::RefCell<Vec<(u64, Pass, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The views [`named`] was told of on this thread since the last look, and whether each was in a
/// cascade's pass.
#[cfg(test)]
pub(crate) fn told() -> Vec<(u64, bool)> {
    let named = NAMED.with_borrow_mut(std::mem::take);
    assert!(named.iter().all(|n| !n.2), "told by a recording");
    named.into_iter().map(|(view, pass, _)| (view, pass == Pass::Cascade)).collect()
}

/// Whether a cascade's pass was seen to draw into its texture.
pub fn known() -> bool {
    ATLAS.load(Ordering::Acquire) != 0
}

/// `texture` is written in `pass` of `frame`: a cascade's makes it the atlas.
fn note(atlas: &AtomicUsize, kept: &Kept, others: &AtomicU32, texture: usize, pass: Pass, frame: u64) {
    let it_is = atlas.load(Ordering::Acquire) == texture;
    match pass {
        Pass::Cascade => {
            if !it_is && atlas.swap(texture, Ordering::AcqRel) != texture {
                // (another one than before: nothing of it was kept)
                kept.gone();
            }
            kept.drew(frame);
        }
        // The texture stays and rests as before; what it held is lost.
        Pass::NoCascades if it_is => {
            kept.generation.fetch_add(1, Ordering::AcqRel);
        }
        Pass::Other if it_is => {
            others.fetch_add(1, Ordering::AcqRel);
        }
        _ => {}
    }
}

/// How often anything but the cascades' own passes and their stand-in wrote the texture.
pub fn others() -> u32 {
    OTHERS.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_atlas_is_told_from_the_small_one_of_its_shape() {
        assert!(is_atlas(53, 1280, 5120, 1, 1, true));
        assert!(is_atlas(53, 2048, 8192, 1, 1, true));
        // The particles' shadows, a quarter of it; a colour texture; another shape.
        assert!(!is_atlas(53, 320, 1280, 1, 1, true));
        assert!(!is_atlas(56, 1280, 5120, 1, 1, false));
        assert!(!is_atlas(53, 1280, 1280, 1, 1, true));
        assert!(!is_atlas(53, 1280, 5120, 4, 1, true));
    }

    #[test]
    fn it_rests_between_frames_and_is_ready_after_the_second() {
        let k = Kept::new();
        // The first frame of a new texture: nothing to keep, but it is left at rest.
        assert_eq!(k.barrier(7, true, false), Entry::AsIs);
        assert_eq!(k.barrier(7, false, false), Entry::AsIs);
        assert!(!k.is_ready());
        assert_eq!(k.barrier(7, false, true), Entry::ToRest);
        assert!(!k.is_ready(), "the next frame's first barrier may have been recorded already");
        assert_eq!(k.barrier(7, true, false), Entry::FromRest);
        assert_eq!(k.barrier(7, false, true), Entry::ToRest);
        assert!(k.is_ready());
        assert_eq!(k.barrier(7, true, false), Entry::FromRest);
    }

    /// The last entry of a new texture's first frame recorded ahead of the first: that first one still
    /// begins from no layout, as the texture never rested.
    #[test]
    fn a_new_texture_begins_from_no_layout_in_whatever_order_its_first_frame_is_recorded() {
        let k = Kept::new();
        for texture in [7, 8] {
            assert_eq!(k.barrier(texture, false, true), Entry::ToRest);
            assert_eq!(k.barrier(texture, true, false), Entry::AsIs);
            assert_eq!(k.barrier(texture, true, false), Entry::FromRest, "the next frame");
            assert_eq!(k.barrier(texture, false, true), Entry::ToRest);
            assert!(k.is_ready());
        }
        // The same address again, for another texture.
        k.gone();
        k.barrier(8, false, true);
        assert_eq!(k.barrier(8, true, false), Entry::AsIs);
    }

    /// Textures of the atlas's own shape and size that others write are not taken for it, and going
    /// over to another one starts anew at once.
    #[test]
    fn the_cascades_passes_say_which_texture_it_is() {
        let (atlas, k, others) = (AtomicUsize::new(0), Kept::new(), AtomicU32::new(0));
        let wrote = |texture, drawing| note(&atlas, &k, &others, texture, if drawing { Pass::Cascade } else { Pass::Other }, 1);
        // The particles' shadows, before any cascade was drawn.
        wrote(9, false);
        wrote(7, true);
        for _ in 0..3 {
            for cascade in 0..4 {
                wrote(7, true);
                wrote(9 + cascade, false);
            }
            assert_eq!(atlas.load(Ordering::Relaxed), 7);
            k.barrier(7, true, false);
            k.barrier(7, false, true);
        }
        assert!(k.is_ready());
        assert_eq!(others.load(Ordering::Relaxed), 0);
        wrote(7, false);
        assert_eq!(others.load(Ordering::Relaxed), 1);
        // The title goes over to its other atlas: not ready from that moment on.
        let before = k.generation.load(Ordering::Relaxed);
        wrote(8, true);
        assert!(!k.is_ready() && k.generation.load(Ordering::Relaxed) != before);
        wrote(7, false);
        assert_eq!(others.load(Ordering::Relaxed), 1);
    }

    /// A frame without sun shadows empties the atlas: what it held is lost, but that is no other's
    /// write, and the texture is ready for the next frame's drawing at once.
    #[test]
    fn a_frame_without_sun_shadows_loses_what_was_kept_and_is_no_alarm() {
        let (atlas, k, others) = (AtomicUsize::new(0), Kept::new(), AtomicU32::new(0));
        let wrote = |texture, pass| note(&atlas, &k, &others, texture, pass, 1);
        wrote(7, Pass::NoCascades);
        assert_eq!(k.generation.load(Ordering::Relaxed), 1, "no cascade was drawn yet: not known as the atlas");
        wrote(7, Pass::Cascade);
        for _ in 0..2 {
            k.barrier(7, true, false);
            k.barrier(7, false, true);
        }
        let before = k.generation.load(Ordering::Relaxed);
        wrote(9, Pass::NoCascades);
        assert_eq!(k.generation.load(Ordering::Relaxed), before, "another texture");
        wrote(7, Pass::NoCascades);
        assert_ne!(k.generation.load(Ordering::Relaxed), before);
        assert!(k.is_ready());
        assert_eq!((others.load(Ordering::Relaxed), atlas.load(Ordering::Relaxed)), (0, 7));
    }

    /// Series S settings: a member of the pool, given back each frame. However many frames drew into it, it is
    /// ready by what was seen of its barriers alone.
    #[test]
    fn a_texture_of_the_pool_is_ready_by_its_barriers() {
        let (atlas, k, others) = (AtomicUsize::new(0), Kept::new(), AtomicU32::new(0));
        for frame in 1..=2 {
            assert!(!k.is_ready());
            // (The first frame's begin comes before the texture is known by its drawing.)
            if frame > 1 {
                assert_eq!(k.barrier(7, true, false), Entry::AsIs);
            }
            (0..4).for_each(|_| note(&atlas, &k, &others, 70, Pass::Cascade, frame));
            assert_eq!(k.barrier(7, false, true), Entry::ToRest);
        }
        assert!(k.is_ready());
        assert_eq!(k.barrier(7, true, false), Entry::FromRest);
        // Taken out of no layout each frame and never given back: what was drawn is lost each time.
        k.gone();
        for frame in 3..30 {
            assert_eq!(k.barrier(7, true, false), Entry::AsIs);
            note(&atlas, &k, &others, 70, Pass::Cascade, frame);
            assert!(!k.is_ready(), "{frame}");
        }
    }

    /// Series X settings: outside the pool, with barriers between layouts alone, or none at all.
    #[test]
    fn a_texture_never_given_back_is_ready_after_some_frames() {
        for barriers in [true, false] {
            let (atlas, k, others) = (AtomicUsize::new(0), Kept::new(), AtomicU32::new(0));
            let draw = |frame: u64| {
                for _ in 0..4 {
                    note(&atlas, &k, &others, 70, Pass::Cascade, frame);
                }
                if barriers {
                    assert_eq!(k.barrier(7, false, false), Entry::AsIs);
                }
            };
            for frame in 1..=u64::from(STEADY) {
                draw(frame);
                draw(frame.saturating_sub(1).max(1));
                assert!(!k.is_ready(), "{frame}");
            }
            // (The first barrier of a new texture starts the count.)
            draw(10);
            draw(11);
            assert!(k.is_ready());
            let held = k.generation.load(Ordering::Relaxed);
            draw(12);
            note(&atlas, &k, &others, 70, Pass::NoCascades, 13);
            assert!(k.is_ready() && k.generation.load(Ordering::Relaxed) == held + 1, "emptied, and still kept");
            // Something ends what it holds after all, in a part or by a begin from no layout (as the first of a new
            // texture, recorded late): lost at once, and counted anew.
            k.lost();
            assert!(!k.is_ready() && k.generation.load(Ordering::Relaxed) == held + 2);
            (14..20).for_each(draw);
            assert!(k.is_ready());
            assert_eq!(k.barrier(7, true, false), Entry::AsIs);
            assert!(!k.is_ready() && k.generation.load(Ordering::Relaxed) > held + 2);
            (20..26).for_each(draw);
            assert!(k.is_ready());
            // Given back from now on: at rest between two frames, by the first rule.
            for _ in 0..2 {
                assert_eq!(k.barrier(7, false, true), Entry::ToRest);
            }
            assert!(k.is_ready());
            // Another texture begins anew.
            note(&atlas, &k, &others, 71, Pass::Cascade, 41);
            assert!(!k.is_ready());
        }
    }

    #[test]
    fn a_view_for_reading_alone_writes_nothing() {
        assert!(writes(None) && writes(Some(0)) && writes(Some(2)));
        assert!(!writes(Some(1)) && !writes(Some(3)));
    }

    #[test]
    fn a_thread_is_in_a_pass_only_inside_it() {
        assert_eq!(PASS.get(), Pass::Other);
        let seen = drawing(|| (PASS.get(), no_cascades(|| PASS.get()), PASS.get()));
        assert_eq!(seen, (Pass::Cascade, Pass::NoCascades, Pass::Cascade));
        assert_eq!(PASS.get(), Pass::Other);
    }

    #[test]
    fn a_new_texture_or_one_that_went_starts_over() {
        let k = Kept::new();
        for _ in 0..3 {
            k.barrier(7, true, false);
            k.barrier(7, false, true);
        }
        let before = k.generation.load(Ordering::Relaxed);
        assert!(k.is_ready());
        assert_eq!(k.barrier(8, true, false), Entry::AsIs);
        assert!(!k.is_ready());
        assert_ne!(k.generation.load(Ordering::Relaxed), before);
        for _ in 0..2 {
            k.barrier(8, false, true);
        }
        assert!(k.is_ready());
        k.gone();
        assert!(!k.is_ready());
        // The same address again, for another texture.
        assert_eq!(k.barrier(8, true, false), Entry::AsIs);
    }
}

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
//! Only the title's own passes over the cascades write it, each inside [`drawing`]. What anything
//! else draws or clears there is counted ([`others`]): over a tile that was not drawn anew it would
//! come to lie on what the frame before left.
//!
//! [`ready`] says whether what a frame drew is there for the next: only once the texture was
//! given back twice since it was made, so that every first barrier recorded from then on was seen
//! to keep it. [`generation`] changes with each new texture.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// The least width of the four-tile texture: a quarter of its size is another of the title's with
/// the same format and shape (the particles' shadows).
const LEAST_WIDTH: u64 = 512;

/// DXGI_FORMAT_R16_TYPELESS.
const R16_TYPELESS: u32 = 53;

/// Whether the switch is on.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_CASCADE_TURNS").is_ok_and(|v| v.trim() == "1"))
}

/// Whether a texture of this format and size is the cascades': one 16-bit depth texture of four
/// square tiles, one above the other.
pub(crate) fn is_atlas(format: u32, width: u64, height: u32, layers: u16, levels: u16, depth: bool) -> bool {
    depth && format == R16_TYPELESS && width >= LEAST_WIDTH && u64::from(height) == 4 * width && layers == 1 && levels == 1
}

/// The state of the texture's barriers.
pub(crate) struct Kept {
    /// The host texture seen last, and how often it was given back.
    texture: AtomicUsize,
    given_back: AtomicU32,
    generation: AtomicU32,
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
        Self { texture: AtomicUsize::new(0), given_back: AtomicU32::new(0), generation: AtomicU32::new(1) }
    }

    /// The entry of host texture `texture` that comes from (`from_none`) or goes to (`to_none`)
    /// no layout.
    pub(crate) fn barrier(&self, texture: usize, from_none: bool, to_none: bool) -> Entry {
        if self.texture.swap(texture, Ordering::AcqRel) != texture {
            self.given_back.store(0, Ordering::Release);
            self.generation.fetch_add(1, Ordering::AcqRel);
        }
        match (from_none, to_none) {
            (true, false) if self.given_back.load(Ordering::Acquire) > 0 => Entry::FromRest,
            (false, true) => {
                self.given_back.fetch_add(1, Ordering::AcqRel);
                Entry::ToRest
            }
            _ => Entry::AsIs,
        }
    }

    /// The texture goes: nothing of it is to be counted on.
    pub(crate) fn gone(&self) {
        self.texture.store(0, Ordering::Release);
        self.given_back.store(0, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    fn is_ready(&self) -> bool {
        self.given_back.load(Ordering::Acquire) >= 2
    }
}

pub(crate) static KEPT: Kept = Kept::new();

/// Whether the texture holds what the last frame that drew into it left.
pub fn ready() -> bool {
    on() && KEPT.is_ready()
}

/// Another number whenever what the texture held is lost.
pub fn generation() -> u32 {
    KEPT.generation.load(Ordering::Acquire)
}

thread_local! {
    static DRAWING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `pass`, the title's drawing of one cascade, on this thread.
pub fn drawing<T>(pass: impl FnOnce() -> T) -> T {
    let before = DRAWING.replace(true);
    let result = pass();
    DRAWING.set(before);
    result
}

static OTHERS: AtomicU32 = AtomicU32::new(0);

/// Texture `resource` is set as a depth target that is written, or cleared, by this thread.
pub(crate) fn written(resource: crate::object::This) {
    if on() && !DRAWING.get() && crate::resource::cascade_atlas(resource) {
        OTHERS.fetch_add(1, Ordering::AcqRel);
    }
}

/// How often anything but the cascades' own passes wrote the texture.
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

    #[test]
    fn a_thread_is_drawing_only_inside_the_pass() {
        assert!(!DRAWING.get());
        assert_eq!(drawing(|| (DRAWING.get(), drawing(|| DRAWING.get()), DRAWING.get())), (true, true, true));
        assert!(!DRAWING.get());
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

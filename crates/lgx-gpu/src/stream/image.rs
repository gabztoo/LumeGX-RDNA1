//! The streamed texture type `T` of the model: a card image placed in the block heap, made when first used, and the
//! state the recorder keeps of it.
//!
//! **Choice:** a thin [`StreamImage`] around the existing [`CardImage`] (made with `CardImage::streamed`), not a
//! parallel image type. `CardImage` already is the heap place, the image, its views and its retire-on-drop
//! (`mem::heap::place`, `mem::retire`); what a stream texture adds is only what the spec asks for: placement on first
//! use (a change pays card memory only when it is staged, made or recorded, `HT:349-354`), the title level its level
//! 0 is, and the recorder's three small states ([`TexState`]). The legacy dirty/upload lists of `CardImage` are not
//! used (`streamed` keeps it out of them).
//!
//! Images stay GENERAL for life (one transition from UNDEFINED, in the prologue that first records them).

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use ash::vk;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC;

use super::stage::Shape;
use crate::tex::image::CardImage;

/// Whether the recorder has put a texture's writes in a recording: [`TexState::left_out`].
const WRITTEN: u8 = 0;
/// A retile or copy into it was not recorded in the recording being made.
const RECORDED_UNWRITTEN: u8 = 1;
/// Said submitted with a write left out: never shown, kept or given.
const UNWRITTEN: u8 = 2;

/// The show of a texture, as the prologue moves it: a reader waits only while `Recorded`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    No = 0,
    Recorded = 1,
    Submitted = 2,
    Made = 3,
}

/// What the recorder knows of a texture.
#[derive(Default)]
pub struct TexState {
    inited: AtomicBool,
    unwritten: AtomicU8,
    shown: AtomicU8,
}

impl TexState {
    /// True once per texture: it has no layout yet and the recording gives it one.
    pub fn take_init(&self) -> bool {
        !self.inited.swap(true, Relaxed)
    }

    /// The recording was dropped unsubmitted: the layout was never given.
    pub fn forget_init(&self) {
        self.inited.store(false, Relaxed);
    }

    /// A write into it was left out of a recording (not yet said submitted) or of a submitted one.
    pub fn left_out(&self) -> bool {
        self.unwritten.load(Relaxed) != WRITTEN
    }

    /// Said submitted with a write left out.
    pub fn unwritten(&self) -> bool {
        self.unwritten.load(Relaxed) == UNWRITTEN
    }

    /// Marks it left out in the recording being made; true the first time.
    pub fn take_unwritten(&self) -> bool {
        self.unwritten.compare_exchange(WRITTEN, RECORDED_UNWRITTEN, Relaxed, Relaxed).is_ok()
    }

    pub fn mark_unwritten(&self) {
        self.unwritten.store(UNWRITTEN, Relaxed);
    }

    pub fn forget_unwritten(&self) {
        let _ = self.unwritten.compare_exchange(RECORDED_UNWRITTEN, WRITTEN, Relaxed, Relaxed);
    }

    pub fn shown(&self) -> Shown {
        match self.shown.load(Relaxed) {
            1 => Shown::Recorded,
            2 => Shown::Submitted,
            3 => Shown::Made,
            _ => Shown::No,
        }
    }

    /// `from` to `to`, if it is `from`.
    pub fn move_shown(&self, from: Shown, to: Shown) {
        let _ = self.shown.compare_exchange(from as u8, to as u8, Relaxed, Relaxed);
    }
}

/// A texture the recorder can handle.
pub trait Texture {
    fn state(&self) -> &TexState;
    /// For logs.
    fn id(&self) -> u64;
    /// The title level its level 0 is (readers address levels by title level).
    fn first(&self) -> u32 {
        0
    }
}

/// A streamed texture: levels `first..` of a title texture, on the card, placed when first used.
pub struct StreamImage {
    desc: D3D12_RESOURCE_DESC,
    first: u32,
    id: u64,
    placed: OnceLock<Option<Arc<CardImage>>>,
    state: TexState,
}

/// Images made, and ones the card refused (counted at placement).
pub static MADE: AtomicU64 = AtomicU64::new(0);
pub static REFUSED: AtomicU64 = AtomicU64::new(0);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

impl StreamImage {
    /// A texture of `desc` (already shifted to start at title level `first`, [`shifted_desc`]); no card memory yet.
    pub fn new(desc: D3D12_RESOURCE_DESC, first: u32) -> Arc<StreamImage> {
        Arc::new(StreamImage { desc, first, id: NEXT_ID.fetch_add(1, Relaxed), placed: OnceLock::new(), state: TexState::default() })
    }

    /// The title level its level 0 is.
    pub fn first(&self) -> u32 {
        self.first
    }

    pub fn desc(&self) -> &D3D12_RESOURCE_DESC {
        &self.desc
    }

    /// The card image, if it was made.
    pub fn made(&self) -> Option<&Arc<CardImage>> {
        self.placed.get()?.as_ref()
    }

    /// The card image, made now if it was not (the first use). `None`: the card has no memory or no format for it.
    pub fn card(&self) -> Option<&Arc<CardImage>> {
        self.placed
            .get_or_init(|| match CardImage::streamed(&self.desc) {
                Ok(img) => {
                    MADE.fetch_add(1, Relaxed);
                    Some(img)
                }
                Err(e) => {
                    REFUSED.fetch_add(1, Relaxed);
                    crate::obj::once!(warn, "lgx stream: a streamed image was not placed: {e}");
                    None
                }
            })
            .as_ref()
    }

    /// Whether the card image exists already (asking never makes it).
    pub fn is_placed(&self) -> bool {
        self.placed.get().is_some_and(Option::is_some)
    }

    /// Its card bytes, if the kept store may hold it: placed in card memory, with every write into it recorded.
    pub fn keep_bytes(&self) -> Option<u64> {
        let card = self.placed.get()?.as_ref()?;
        (!self.state.left_out() && !card.spilled()).then_some(card.card_bytes)
    }

    /// What the staging and copies need of the image; places it if need be.
    pub fn shape(&self) -> Option<Shape> {
        let c = self.card()?;
        Some(Shape { extent: c.extent, aspect: c.aspect(), three_d: c.ty == vk::ImageType::TYPE_3D, first: self.first })
    }

    /// Mip levels of the image (0 until placed).
    pub fn mips(&self) -> u32 {
        self.placed.get().and_then(Option::as_ref).map_or(0, |c| c.mips)
    }
}

impl Texture for StreamImage {
    fn state(&self) -> &TexState {
        &self.state
    }

    fn id(&self) -> u64 {
        self.id
    }

    fn first(&self) -> u32 {
        self.first
    }
}

const TEXTURE_3D: i32 = 4;
const TEXTURE_1D: i32 = 2;

/// `desc` of a title texture, as the card image of its levels from `first`: each size halved `first` times (to at
/// least 1), the chain that long shorter. The slices stay. An unset chain (0 levels: all) stays "all of what is
/// left".
pub fn shifted_desc(desc: &D3D12_RESOURCE_DESC, first: u32) -> D3D12_RESOURCE_DESC {
    let mut d = *desc;
    let three_d = desc.Dimension.0 == TEXTURE_3D;
    let one_d = desc.Dimension.0 == TEXTURE_1D;
    d.Width = (desc.Width >> first.min(63)).max(1);
    if !one_d {
        d.Height = (desc.Height >> first.min(31)).max(1);
    }
    if three_d {
        d.DepthOrArraySize = (desc.DepthOrArraySize >> first.min(15)).max(1);
    }
    if desc.MipLevels != 0 {
        d.MipLevels = (u32::from(desc.MipLevels).saturating_sub(first)).max(1) as u16;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    fn desc(w: u64, h: u32, slices: u16, mips: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: w,
            Height: h,
            DepthOrArraySize: slices,
            MipLevels: mips,
            Format: DXGI_FORMAT(98),
            ..Default::default()
        }
    }

    #[test]
    fn a_shifted_desc_halves_each_size_and_shortens_the_chain() {
        let d = shifted_desc(&desc(1024, 512, 4, 11), 3);
        assert_eq!((d.Width, d.Height, d.DepthOrArraySize, d.MipLevels), (128, 64, 4, 8));
        let d = shifted_desc(&desc(1024, 4, 1, 11), 5);
        assert_eq!((d.Width, d.Height, d.MipLevels), (32, 1, 6), "a size stops at 1");
        let d = shifted_desc(&desc(64, 64, 1, 7), 0);
        assert_eq!((d.Width, d.Height, d.MipLevels), (64, 64, 7), "from 0 it is the texture");
        let d = shifted_desc(&desc(64, 64, 1, 0), 2);
        assert_eq!((d.Width, d.MipLevels), (16, 0), "an unset chain stays unset");
        assert_eq!(shifted_desc(&desc(64, 64, 1, 3), 9).MipLevels, 1, "never an empty chain");
    }

    #[test]
    fn a_stream_image_is_not_placed_until_asked() {
        let t = StreamImage::new(desc(64, 64, 1, 7), 0);
        assert!(!t.is_placed());
        assert_eq!(t.first(), 0);
        assert_eq!(t.mips(), 0);
    }

    #[test]
    fn the_recorder_states_move_as_the_prologue_moves_them() {
        let s = TexState::default();
        assert!(s.take_init(), "the first recording gives the layout");
        assert!(!s.take_init());
        s.forget_init();
        assert!(s.take_init(), "a recording dropped unsubmitted forgot it");
        assert!(!s.left_out());
        assert!(s.take_unwritten());
        assert!(!s.take_unwritten(), "once per recording");
        assert!(s.left_out() && !s.unwritten());
        s.forget_unwritten();
        assert!(!s.left_out(), "forgotten when the recording is dropped");
        assert!(s.take_unwritten());
        s.mark_unwritten();
        assert!(s.left_out() && s.unwritten());
        s.forget_unwritten();
        assert!(s.unwritten(), "a submitted left-out write is not forgotten");
        s.move_shown(Shown::Recorded, Shown::Submitted);
        assert_eq!(s.shown(), Shown::No, "a move from another state does nothing");
        s.move_shown(Shown::No, Shown::Recorded);
        s.move_shown(Shown::Recorded, Shown::Submitted);
        s.move_shown(Shown::Submitted, Shown::Made);
        assert_eq!(s.shown(), Shown::Made);
    }
}

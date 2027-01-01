//! The title's depth at the picture's size (`postfx:CS_DepthUpscale`), left out while nothing reads it.
//!
//! Every frame the title writes it by a dispatch through the texture's colour twin, and takes it to a
//! depth target; the layer then copies the twin into it. In every frame captured so far nothing
//! draws against it or reads it before the title ends what it holds (127 captures: city, hotel, phone,
//! television; none of a scope, the photo mode or the open sea). The dispatch and the copy are 0.04 and
//! 0.07 ms on an RX 5700 XT.
//!
//! `LARP_DEPTH_UPSCALE_LEFT_OUT=1` (off): the dispatch is not recorded, and in place of the copy the
//! texture is cleared to the far end, so it is never left unwritten: what would be tested against it
//! is drawn as if nothing stood before it. The first command or barrier that names the texture for
//! anything but its end is a reader: it is said in the log, and from there on the title's own work is
//! done for the rest of the run. That one frame has the cleared depth.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

use crate::descriptor::View;
use crate::object::This;
use crate::resource::{HostTexture, Twin};

pub(crate) const PROGRAM: &str = "53bf43a0abccda0e";
/// `R32_TYPELESS`, the title's format for it.
const R32_TYPELESS: i32 = 39;

/// Something read it: it is made as the title asks.
static READ: AtomicBool = AtomicBool::new(false);
/// Left out, and of those cleared by the twin and not as a depth target, since the last window line.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

fn asked() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_DEPTH_UPSCALE_LEFT_OUT").is_ok_and(|v| matches!(v.trim(), "1" | "on")))
}

/// Whether a dispatch of program `hash` is one to leave out now.
pub(crate) fn leaves_out(hash: &str) -> bool {
    hash == PROGRAM && asked() && !READ.load(Relaxed)
}

/// The depth texture the dispatch with the views `views` writes, and its twin: of the one unordered
/// view it has, and only one that a clear of the whole texture makes good.
pub(crate) fn target(views: &[(&'static str, u8, u32, View)]) -> Option<(Arc<HostTexture>, Arc<Twin>)> {
    let mut written = views.iter().filter_map(|v| match v.3 {
        View::Unordered(r, ..) => Some(r),
        _ => None,
    });
    let (Some(resource), None) = (written.next(), written.next()) else { return None };
    if crate::resource::buffer_bytes(resource as This).is_some() {
        return None;
    }
    let (copy, twin) = crate::resource::host_side(resource as This)?;
    let twin = twin?;
    clears_whole(&copy, &twin).then_some((copy, twin))
}

/// Whether [`crate::host::HostList::clear_upscale`] writes all there is of the texture: one mip of one slice of
/// one plane, 32-bit floats.
pub(crate) fn clears_whole(copy: &HostTexture, twin: &Twin) -> bool {
    // SAFETY: a live texture.
    let of = unsafe { copy.texture.GetDesc() };
    copy.shape() == [1, 1, 1] && of.Format.0 == R32_TYPELESS && of.SampleDesc.Count == 1 && twin.plane.is_none() && twin.through.is_none()
}

/// A dispatch was left out.
pub(crate) fn left_out() {
    COUNTS[0].fetch_add(1, Relaxed);
}

/// The twin was cleared for one, not the depth texture.
pub(crate) fn filled() {
    COUNTS[1].fetch_add(1, Relaxed);
}

/// Something reads what was left out: no more of it.
#[cold]
pub(crate) fn read(how: std::fmt::Arguments<'_>) {
    if !READ.swap(true, Relaxed) {
        tracing::warn!("the depth at the picture's size is read ({how}): it is made from here on; one frame had it cleared (LARP_DEPTH_UPSCALE_LEFT_OUT)");
    }
}

/// The window's line, with the switch on.
pub(crate) fn window(frames: f64) {
    if !asked() {
        return;
    }
    let [left, filled] = [0, 1].map(|i| COUNTS[i].swap(0, Relaxed) as f64 / frames.max(1.0));
    tracing::info!(
        "work left out per frame: {left:.2} depths at the picture's size, {filled:.2} of them cleared through the twin (LARP_DEPTH_UPSCALE_LEFT_OUT=1{})",
        if READ.load(Relaxed) { "; something reads it: made again" } else { "" }
    );
}

#[cfg(test)]
pub(crate) fn read_for_test() -> bool {
    READ.swap(false, Relaxed)
}

#[cfg(test)]
mod tests;

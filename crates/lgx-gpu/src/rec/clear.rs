//! Render-target and depth clears: the title's RTV/DSV handle is a slot holding the layer's record
//! ([`crate::desc::views`]); the clear goes to the card image behind it, in a pass that clears as it loads or, with
//! rectangles, clears those alone; or it is counted where the target has no card image yet.
//!
//! Title slots (newer layout = older below 59): the title clears in one place, 0x1450A5EB0 (its target bind with
//! clears): `(*(vt + 416))(list, rtv, colour, 0, 0)` per cleared target, `ClearRenderTargetView` at +0x1a0, and
//! `(*(vt + 408))(list, dsv, flags, depth, stencil,...)`, `ClearDepthStencilView` at +0x198.
//! `ClearUnorderedAccessView{Uint,Float}` (+0x1a8, +0x1b0) have no call site in the title's list code: unwritten.
//! `DiscardResource` (+0x1b8) is a quiet no-op.

use ash::vk;
use windows::Win32::Foundation::RECT;

use crate::counters::{Counter, bump};
use crate::desc::views::{Clear, target};
use crate::obj::list::state;
use crate::obj::{This, once};
use crate::rec::ListState;

/// The title's rectangles; none (or no list of them) for the whole view.
fn rects<'a>(n: u32, r: *const RECT) -> &'a [RECT] {
    // SAFETY: a non-null list holds `n` rectangles, read during the call.
    if n == 0 || r.is_null() { &[] } else { unsafe { std::slice::from_raw_parts(r, n as usize) } }
}

/// What of a view of `extent` and `layers` slices `rects` cover, held to the view; `None` for all of it.
fn parts(rects: &[RECT], extent: vk::Extent2D, layers: u32) -> Option<Vec<vk::ClearRect>> {
    let (w, h) = (extent.width as i32, extent.height as i32);
    if rects.is_empty() || rects.iter().any(|r| r.left <= 0 && r.top <= 0 && r.right >= w && r.bottom >= h) {
        return None;
    }
    let cut = |r: &RECT| {
        let (x, y, right, bottom) = (r.left.max(0), r.top.max(0), r.right.min(w), r.bottom.min(h));
        let extent = (right > x && bottom > y).then(|| vk::Extent2D { width: (right - x) as u32, height: (bottom - y) as u32 })?;
        Some(vk::ClearRect { rect: vk::Rect2D { offset: vk::Offset2D { x, y }, extent }, base_array_layer: 0, layer_count: layers })
    };
    Some(rects.iter().filter_map(cut).collect())
}

/// Records `clear` of `rects`, or of the whole view without any; with `LGX_FOLD_CLEARS` one of a whole view waits for the
/// next pass. Whether it could.
pub(super) fn record(s: &mut ListState, clear: Option<Clear>, rects: &[RECT]) -> bool {
    let (Some(_), Some(c)) = (s.recording(), clear) else { return false };
    let parts = parts(rects, c.extent, c.layers);
    if s.drawing.fold && parts.is_none() && !c.planes.is_empty() {
        s.clear_later(c);
    } else if !s.outside_to_clear(&c).is_some_and(|cb| c.record(cb, parts.as_deref())) {
        return false;
    }
    s.stats.clears += 1;
    s.work = true;
    true
}

/// `+0x1a0` `ClearRenderTargetView(rtv, colour, n, rects)`.
pub(crate) extern "system" fn clear_rtv(this: This, rtv: usize, colour: *const [f32; 4], n: u32, r: *const RECT) {
    let s = state(this);
    s.stats.calls += 1;
    // SAFETY: a non-null colour is four floats.
    let colour = unsafe { colour.as_ref() }.copied().unwrap_or([0.0; 4]);
    let target = target(rtv);
    super::starts::used(s, target.as_ref().map(|t| &*t.image), "cleared");
    if !record(s, target.and_then(|t| t.colour_clear(colour)), rects(n, r)) {
        bump(Counter::NoTarget);
        once!(info, "lgx: a render-target clear without a card image is skipped");
    }
}

/// `+0x198` `ClearDepthStencilView(dsv, flags, depth, stencil, n, rects)`.
pub(crate) extern "system" fn clear_dsv(this: This, dsv: usize, flags: u32, depth: f32, stencil: u8, n: u32, r: *const RECT) {
    let s = state(this);
    s.stats.calls += 1;
    let target = target(dsv);
    super::starts::used(s, target.as_ref().map(|t| &*t.image), "cleared");
    if !record(s, target.and_then(|t| t.depth_clear(flags, depth, stencil)), rects(n, r)) {
        bump(Counter::NoTarget);
        once!(info, "lgx: a depth clear without a card image is skipped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rec::pass::Pass;
    use crate::tex::on_card::{Card, DEPTH, Texture};

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn rectangles_are_held_to_the_view() {
        let extent = vk::Extent2D { width: 32, height: 16 };
        let of = |r: &[RECT]| parts(r, extent, 3).map(|p| p.iter().map(|c| (c.rect.offset.x, c.rect.offset.y, c.rect.extent.width, c.rect.extent.height)).collect::<Vec<_>>());
        assert_eq!(of(&[]), None, "no rectangles: the whole view");
        assert_eq!(of(&[rect(0, 0, 32, 16)]), None);
        assert_eq!(of(&[rect(1, 1, 2, 2), rect(-4, -4, 99, 99)]), None, "one of them covers it");
        assert_eq!(of(&[rect(4, 2, 8, 10), rect(-4, 8, 8, 99)]), Some(vec![(4, 2, 4, 8), (0, 8, 8, 8)]));
        assert_eq!(of(&[rect(8, 2, 8, 10), rect(9, 9, 4, 12), rect(40, 0, 50, 8), rect(i32::MIN, 0, i32::MIN + 1, 8)]), Some(vec![]), "nothing is cleared, not everything");
        assert!(parts(&[rect(4, 2, 8, 10)], extent, 3).unwrap().iter().all(|c| (c.base_array_layer, c.layer_count) == (0, 3)));
        assert!(rects(0, &rect(0, 0, 1, 1)).is_empty() && rects(3, std::ptr::null()).is_empty());
    }

    /// A clear with rectangles leaves the rest of the target as it was, of colour and of depth.
    #[test]
    fn a_clear_of_rectangles_keeps_the_rest() {
        let Some(card) = Card::get() else { return };
        const W: u32 = 32;
        let colour = Texture::new(28, 1, [W, W], 1);
        let mut deep = Texture::new(39, DEPTH, [W, W], 1);
        let (c, d) = (colour.colour_view(28, 0), deep.depth_view(40, 0).unwrap());
        let some = [rect(4, 8, 12, 16), rect(24, -5, 99, 4)];
        card.run(|cb| {
            let mut s = ListState::new(0);
            s.record_into(Some(cb));
            assert!(record(&mut s, c.colour_clear([1.0, 0.0, 0.0, 1.0]), &[]) && record(&mut s, d.depth_clear(1, 0.25, 0), &[]));
            assert!(record(&mut s, c.colour_clear([0.0, 1.0, 0.0, 1.0]), &some) && record(&mut s, d.depth_clear(1, 0.75, 0), &some));
            assert!(record(&mut s, c.colour_clear([0.0; 4]), &[rect(40, 40, 50, 50)]), "outside the view: nothing");
            assert_eq!(s.stats.clears, 5);
            s.outside();
            crate::tex::image::full_barrier(&card.host.dev.raw, cb);
        });
        let (c, d) = (card.texels(colour.shader_view(28), false, [W, W]), card.texels(deep.shader_view(41), false, [W, W]));
        for i in 0..W * W {
            let (x, y) = (i % W, i / W);
            let hit = ((4..12).contains(&x) && (8..16).contains(&y)) || (x >= 24 && y < 4);
            let want = if hit { [0.0, 1.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0, 1.0] };
            assert_eq!(c[i as usize].map(f32::from_bits), want, "colour ({x}, {y})");
            assert_eq!(f32::from_bits(d[i as usize][0]), if hit { 0.75 } else { 0.25 }, "depth ({x}, {y})");
        }
    }

    /// Clears that waited are what the pass finds in its targets, and one of a target it does not have is made too.
    #[test]
    fn a_pass_begins_with_the_clears() {
        let Some(card) = Card::get() else { return };
        const W: u32 = 32;
        let (a, b) = (Texture::new(28, 1, [W, W], 1), Texture::new(28, 1, [W, W], 1));
        let mut deep = Texture::new(39, DEPTH, [W, W], 1);
        let (ca, cb_, d) = (a.colour_view(28, 0), b.colour_view(28, 0), deep.depth_view(40, 0).unwrap());
        card.run(|cb| {
            let mut s = ListState::new(0);
            s.record_into(Some(cb));
            s.drawing.fold = true;
            for v in [0.0, 1.0] {
                assert!(record(&mut s, ca.colour_clear([v, 0.0, 0.0, 1.0]), &[]) && record(&mut s, cb_.colour_clear([0.0, v, 0.0, 1.0]), &[]));
                assert!(record(&mut s, d.depth_clear(1, 0.5 * v, 0), &[]));
            }
            let mut pass = Pass { colours: 1, depth: d.view, extent: d.extent, layers: 1, ..Default::default() };
            pass.colour[0] = ca.view;
            s.enter(&card.host.dev.raw, cb, &pass);
            s.outside();
            assert_eq!((s.stats.clears, s.stats.passes), (6, 1));
            crate::tex::image::full_barrier(&card.host.dev.raw, cb);
        });
        for (view, want) in [(a.shader_view(28), [1.0, 0.0, 0.0, 1.0]), (b.shader_view(28), [0.0, 1.0, 0.0, 1.0])] {
            assert!(card.texels(view, false, [W, W]).iter().all(|t| t.map(f32::from_bits) == want));
        }
        assert!(card.texels(deep.shader_view(41), false, [W, W]).iter().all(|t| f32::from_bits(t[0]) == 0.5));
    }
}

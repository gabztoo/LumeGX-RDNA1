//! The icon of the layer's row in the title's pause menu
//! ([`crate::pauserow`]): the sun of the launcher's logo, in place of the
//! Settings row's icon the clone came with.
//!
//! After PengVIn's `pengvin_menu` (`apps/pengvin/src/pengvin_menu/icon.rs`,
//! GPL-3.0): a row has two image nodes, one shown while it is in focus and
//! one while it is not. `fwuiImage`'s update of its display object (its
//! vtable slot 31) is replaced for those two nodes of our row: the node is
//! updated as any node is, and its display object is given a vector shape
//! of ours, built with the title's own shape functions, black on the row in
//! focus and white on the others as the title's icons are. The icon itself
//! ([`sun`]) is this layer's.
//!
//! Build 1.0.2.1 only, as `pauserow`; without these hooks the row keeps the
//! Settings icon.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::pauserow::{hook_slot, read32, read64};

// ---- The title's images and shapes (build 1.0.2.1) ----

/// `fwuiImage`'s vtable and its `UpdateDisplayObject(node, display, dirty)` (slot 31).
pub(crate) const VT_IMAGE: usize = 0x0619_dba0;
const SLOT_IMAGE_UPDATE: usize = 31;
const IMAGE_UPDATE: usize = 0x022c_aa20;
/// What every node's update of its display object does first: `(node, display, dirty)`.
const NODE_UPDATE: usize = 0x0059_1980;
/// `(display) -> bool`: the display object is there to draw on.
const DISPLAY_IS_VALID: usize = 0x0530_d6f0;
/// The pointer to the heap shapes are made in; it allocates by its vtable (`+0x50`: `(heap, bytes, 0)`,
/// `+0x58`: `(heap, block, bytes)`).
const SHAPE_HEAP: usize = 0x0abc_c310;
const HEAP_ALLOCATE: usize = 0x50;
const HEAP_REALLOCATE: usize = 0x58;
/// A shape's vtable and its first function; a shape's fills are resized by `(fills, fills, count)`.
const VT_SHAPE: usize = 0x0663_ef50;
const SHAPE_FIRST: usize = 0x0018_23f0;
const RESIZE_FILLS: usize = 0x0025_ea80;
/// `(shape, fill, stroke)`, `(shape, x, y)`, `(shape, x, y)`, in twentieths of a pixel; `(display, shape)`.
const START_PATH: usize = 0x0059_a140;
const MOVE_TO: usize = 0x0059_adf0;
const LINE_TO: usize = 0x0059_8eb0;
const SET_SHAPE: usize = 0x0059_8d50;

const FUNCTIONS: [(usize, [u8; 8]); 8] = [
    (IMAGE_UPDATE, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]),
    (NODE_UPDATE, [0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x81]),
    (DISPLAY_IS_VALID, [0x56, 0x57, 0x48, 0x83, 0xec, 0x38, 0x48, 0x89]),
    (RESIZE_FILLS, [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48]),
    (START_PATH, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57]),
    (MOVE_TO, [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83]),
    (LINE_TO, [0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83]),
    (SET_SHAPE, [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x48]),
];

/// A node's size as laid out (width, height), and the byte of its flags that says its display is to be drawn
/// anew (bits 1 and 2).
const NODE_SIZE: usize = 0x118;
const NODE_FLAGS: usize = 0x14c;
/// A node's visibility, as the title's setter compares it.
pub(crate) const NODE_VISIBLE: usize = 0x154;
/// A shape: its reference count, what kind of data it holds, its fills, and its path bytes (pointer, size,
/// capacity) with the pointer to them.
const SHAPE_BYTES: usize = 0x80;
const SHAPE_REFERENCES: usize = 0x08;
const SHAPE_KIND: usize = 0x10;
const SHAPE_FILLS: usize = 0x18;
const SHAPE_PATH_AT: usize = 0x48;
const SHAPE_PATH: usize = 0x68;
const TWIPS: f32 = 20.0;

static BASE: AtomicUsize = AtomicUsize::new(0);
static IMAGE_SIZE: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static IMAGE_UPDATE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// Our row's image nodes (0 for none): the one shown while the row is not in focus, and the one shown while it
/// is; and the display object each was last drawn on.
static PLAIN: AtomicUsize = AtomicUsize::new(0);
static FOCUSED: AtomicUsize = AtomicUsize::new(0);
static DRAWN_PLAIN: AtomicUsize = AtomicUsize::new(0);
static DRAWN_FOCUSED: AtomicUsize = AtomicUsize::new(0);
static LOGGED: AtomicBool = AtomicBool::new(false);

// ---- The icon ----

/// The icon's box, and the sun in it: its centre and radius.
const BOX: f32 = 64.0;
const CENTRE: f32 = 32.0;
const RADIUS: f32 = 27.0;
/// The sun from the top: whole down to here, then its bands (each from, to), with the sky between them.
const WHOLE_TO: f32 = 34.0;
const BANDS: [(f32, f32); 2] = [(40.0, 47.0), (52.5, 58.0)];

/// Half the sun's width at height `y`.
fn half(y: f32) -> f32 {
    (RADIUS * RADIUS - (y - CENTRE) * (y - CENTRE)).max(0.0).sqrt()
}

/// The launcher's sun as one outline in the icon's box: the top of the disc, and below it the bands the sky
/// cuts it into. The title's shape takes one path, so the parts are joined down the middle by lines that are
/// gone over twice, there and back: they enclose nothing and are not seen.
fn sun() -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    // The top, from its left end over the top to its right end.
    let below = ((WHOLE_TO - CENTRE) / RADIUS).asin();
    const STEPS: usize = 14;
    for i in 0..=STEPS {
        let angle = std::f32::consts::PI + below - (std::f32::consts::PI + 2.0 * below) * i as f32 / STEPS as f32;
        out.push((CENTRE + RADIUS * angle.cos(), CENTRE - RADIUS * angle.sin()));
    }
    out.push((CENTRE, WHOLE_TO));
    // Down the right side of each band, and from the middle of its lower edge on to the next.
    for (i, &(from, to)) in BANDS.iter().enumerate() {
        let middle = (from + to) / 2.0;
        out.extend([(CENTRE, from), (CENTRE + half(from), from), (CENTRE + half(middle), middle), (CENTRE + half(to), to)]);
        if i + 1 < BANDS.len() {
            out.push((CENTRE, to));
        }
    }
    // Back up the left side of each, and by the same middle lines.
    for (i, &(from, to)) in BANDS.iter().enumerate().rev() {
        let middle = (from + to) / 2.0;
        if i + 1 < BANDS.len() {
            out.push((CENTRE, to));
        }
        out.extend([(CENTRE - half(to), to), (CENTRE - half(middle), middle), (CENTRE - half(from), from), (CENTRE, from)]);
    }
    out.push((CENTRE, WHOLE_TO));
    out
}

/// The area a closed outline encloses, with its sign.
#[cfg(test)]
fn area(outline: &[(f32, f32)]) -> f32 {
    let next = outline.iter().cycle().skip(1);
    outline.iter().zip(next).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum::<f32>() / 2.0
}

// ---- The shape ----

/// A function of the title's heap, which must be code of the image.
fn heap_function(heap: usize, slot: usize) -> Option<usize> {
    let (base, size) = (BASE.load(Ordering::Acquire), IMAGE_SIZE.load(Ordering::Acquire));
    let vtable = read64(heap).filter(|vtable| (base..base + size).contains(vtable))?;
    read64(vtable + slot).filter(|function| (base..base + size).contains(function))
}

/// The sun as a shape of the title's, filled with `colour` (ARGB), fitted in a box of `width` by `height`
/// pixels. 0 where it cannot be made.
///
/// # Safety
/// On the thread that owns the UI; the title's functions are those of build 1.0.2.1 (compared at install).
unsafe fn shape(base: usize, width: f32, height: f32, colour: u32) -> usize {
    let Some(heap) = read64(base + SHAPE_HEAP).filter(|&heap| heap >= 0x1_0000) else { return 0 };
    let (Some(allocate), Some(reallocate)) = (heap_function(heap, HEAP_ALLOCATE), heap_function(heap, HEAP_REALLOCATE)) else {
        return 0;
    };
    // SAFETY: the heap's own functions, found in its vtable inside the image; the shape is laid out as the
    // title lays one out (PengVIn's `icon.rs`), in memory just allocated for it, and filled by the title's own
    // shape functions.
    unsafe {
        let allocate: unsafe extern "C" fn(usize, usize, usize) -> usize = std::mem::transmute(allocate);
        let reallocate: unsafe extern "C" fn(usize, usize, usize) -> usize = std::mem::transmute(reallocate);
        let shape = allocate(heap, SHAPE_BYTES, 0);
        if shape < 0x1_0000 {
            return 0;
        }
        std::ptr::write_bytes(shape as *mut u8, 0, SHAPE_BYTES);
        (shape as *mut usize).write(base + VT_SHAPE);
        ((shape + SHAPE_REFERENCES) as *mut u32).write(1);
        ((shape + SHAPE_PATH_AT) as *mut usize).write(shape + SHAPE_PATH);

        // One fill, of the colour alone.
        let resize_fills: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(base + RESIZE_FILLS);
        resize_fills(shape + SHAPE_FILLS, shape + SHAPE_FILLS, 1);
        let fill = ((shape + SHAPE_FILLS) as *const usize).read();
        if fill >= 0x1_0000 {
            (fill as *mut u32).write(colour);
            ((fill + 8) as *mut usize).write(0);
        }

        let scale = (width / BOX).min(height / BOX);
        let (left, top) = ((width - BOX * scale) / 2.0, (height - BOX * scale) / 2.0);
        let at = |(x, y): (f32, f32)| ((left + x * scale) * TWIPS, (top + y * scale) * TWIPS);
        let start_path: unsafe extern "C" fn(usize, u32, u32) = std::mem::transmute(base + START_PATH);
        let move_to: unsafe extern "C" fn(usize, f32, f32) = std::mem::transmute(base + MOVE_TO);
        let line_to: unsafe extern "C" fn(usize, f32, f32) = std::mem::transmute(base + LINE_TO);
        let outline = sun();
        let first = at(outline[0]);
        start_path(shape, 1, 0);
        move_to(shape, first.0, first.1);
        for &point in &outline[1..] {
            let (x, y) = at(point);
            line_to(shape, x, y);
        }
        line_to(shape, first.0, first.1);

        // The path's end, as the title's own shapes have it: one more byte, and the kind of the data.
        let path = shape + SHAPE_PATH;
        let mut bytes = (path as *const usize).read();
        let len = ((path + 8) as *const usize).read();
        let capacity = ((path + 16) as *const usize).read();
        if capacity < len + 1 {
            let more = (len + 1 + ((len + 1) >> 2) + 3) & !3;
            bytes = if bytes != 0 { reallocate(heap, bytes, more) } else { allocate(heap, more, 0) };
            if bytes < 0x1_0000 {
                return 0;
            }
            (path as *mut usize).write(bytes);
            ((path + 16) as *mut usize).write(more);
        }
        ((path + 8) as *mut usize).write(len + 1);
        ((bytes + len) as *mut u8).write(6);
        ((shape + SHAPE_KIND) as *mut u32).write(5);
        shape
    }
}

/// `fwuiImage::UpdateDisplayObject`: our row's two images are updated as plain nodes and given our icon.
unsafe extern "C" fn image_updated(node: usize, display: usize, dirty: usize) {
    let focused = node == FOCUSED.load(Ordering::Acquire);
    if node == 0 || !(focused || node == PLAIN.load(Ordering::Acquire)) {
        // SAFETY: the function the slot held, stored before the slot was written.
        unsafe {
            let original: unsafe extern "C" fn(usize, usize, usize) =
                std::mem::transmute(IMAGE_UPDATE_ORIGINAL.load(Ordering::Acquire));
            original(node, display, dirty);
        }
        return;
    }
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's own update of a node and its check of a display object, on the node and the display
    // it called this with; then our shape on that display, by the title's own setter.
    unsafe {
        let node_update: unsafe extern "C" fn(usize, usize, usize) = std::mem::transmute(base + NODE_UPDATE);
        node_update(node, display, dirty);
        let is_valid: unsafe extern "C" fn(usize) -> u8 = std::mem::transmute(base + DISPLAY_IS_VALID);
        if display == 0 || is_valid(display) == 0 {
            return;
        }
        let drawn = if focused { &DRAWN_FOCUSED } else { &DRAWN_PLAIN };
        let anew = read32(node + NODE_FLAGS).is_some_and(|flags| (flags >> 8) & 6 != 0);
        if drawn.load(Ordering::Acquire) == display && !anew {
            return;
        }
        let [width, height] = ((node + NODE_SIZE) as *const [f32; 2]).read_unaligned();
        if !(width > 1.0 && height > 1.0) {
            return;
        }
        let shape = shape(base, width, height, if focused { 0xff00_0000 } else { 0xffff_ffff });
        if shape == 0 {
            return;
        }
        let set_shape: unsafe extern "C" fn(usize, usize) = std::mem::transmute(base + SET_SHAPE);
        set_shape(display, shape);
        drawn.store(display, Ordering::Release);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            tracing::info!(width, height, focused, "pause menu: our row has the layer's icon");
        }
    }
}

/// Our row's image nodes, in the order its tree has them with whether each is shown; none forgets them. The
/// row is cloned from one that is not in focus, so of two images the one shown is the one for a row out of
/// focus (PengVIn's rule).
pub(crate) fn set(images: &[(usize, bool)]) {
    let (plain, focused) = match images {
        _ if !READY.load(Ordering::Acquire) => (0, 0),
        [(a, false), (b, true), ..] => (*b, *a),
        [(a, _), (b, _), ..] => (*a, *b),
        [(a, _)] => (*a, 0),
        [] => (0, 0),
    };
    DRAWN_PLAIN.store(0, Ordering::Release);
    DRAWN_FOCUSED.store(0, Ordering::Release);
    PLAIN.store(plain, Ordering::Release);
    FOCUSED.store(focused, Ordering::Release);
}

/// Places the icon's hook when the image is build 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped, relocated title image of `size` bytes and no title thread runs yet. Every function's
/// first bytes and the vtable slots are compared inside the image first.
pub(crate) unsafe fn install(base: usize, size: usize) {
    let same = |rva: usize, bytes: &[u8]| {
        rva.saturating_add(bytes.len()) <= size
            // SAFETY: inside the mapped image, whose headers gave its size.
            && unsafe { std::slice::from_raw_parts((base + rva) as *const u8, bytes.len()) } == bytes
    };
    let holds = |at: usize, function: usize| {
        // SAFETY: inside the mapped image (checked first).
        at.saturating_add(8) <= size && unsafe { ((base + at) as *const usize).read_unaligned() } == base + function
    };
    let ours = FUNCTIONS.iter().all(|(rva, bytes)| same(*rva, bytes))
        && holds(VT_IMAGE + SLOT_IMAGE_UPDATE * 8, IMAGE_UPDATE)
        && holds(VT_SHAPE, SHAPE_FIRST)
        && SHAPE_HEAP + 8 <= size;
    if !ours {
        tracing::info!("pause menu: not build 1.0.2.1's images: our row keeps the Settings icon");
        return;
    }
    BASE.store(base, Ordering::Release);
    IMAGE_SIZE.store(size, Ordering::Release);
    // SAFETY: the caller's promise; the slot holds the function compared just above.
    if !unsafe {
        hook_slot(
            base + VT_IMAGE + SLOT_IMAGE_UPDATE * 8,
            base + IMAGE_UPDATE,
            image_updated as *const () as usize,
            &IMAGE_UPDATE_ORIGINAL,
        )
    } {
        tracing::warn!("pause menu: our row keeps the Settings icon (the image's update is not hooked)");
        return;
    }
    READY.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sun_is_in_its_box_and_closes_where_it_started() {
        let outline = sun();
        assert!(outline.len() > 20);
        for &(x, y) in &outline {
            assert!((0.0..=BOX).contains(&x) && (0.0..=BOX).contains(&y), "({x}, {y})");
            // On the disc, or inside it.
            assert!((x - CENTRE).hypot(y - CENTRE) <= RADIUS + 0.01, "({x}, {y})");
        }
        // The closing line is the lower edge of the top, from its middle to its left end.
        let (first, last) = (outline[0], outline[outline.len() - 1]);
        assert_eq!(last, (CENTRE, WHOLE_TO));
        assert!((first.1 - WHOLE_TO).abs() < 0.01 && (first.0 - (CENTRE - half(WHOLE_TO))).abs() < 0.01);
    }

    #[test]
    fn the_sun_is_its_top_and_its_bands_and_no_more() {
        // The lines that join the parts enclose nothing: the outline's area is the parts' own. A band is as
        // the outline has it, a six-sided figure with a point at the middle of each side.
        let band = |(from, to): (f32, f32)| {
            let middle = (from + to) / 2.0;
            area(&[
                (CENTRE - half(from), from),
                (CENTRE + half(from), from),
                (CENTRE + half(middle), middle),
                (CENTRE + half(to), to),
                (CENTRE - half(to), to),
                (CENTRE - half(middle), middle),
            ])
        };
        let outline = sun();
        let top = area(&outline[..15]);
        let whole = area(&outline);
        assert!(top > 0.0 && BANDS.iter().all(|&b| band(b) > 0.0), "every part is gone round the same way");
        assert!((whole - top - BANDS.iter().map(|&b| band(b)).sum::<f32>()).abs() < 0.5, "{whole} and {top}");
        // The sky between the parts is at least 5 of the box's 64: about two pixels at the menu's size.
        assert!(BANDS[0].0 - WHOLE_TO >= 5.0 && BANDS[1].0 - BANDS[0].1 >= 5.0);
    }

    #[test]
    fn of_two_images_the_one_shown_is_for_a_row_out_of_focus() {
        READY.store(true, Ordering::Release);
        set(&[(0x10, true), (0x20, false)]);
        assert_eq!((PLAIN.load(Ordering::Acquire), FOCUSED.load(Ordering::Acquire)), (0x10, 0x20));
        set(&[(0x10, false), (0x20, true)]);
        assert_eq!((PLAIN.load(Ordering::Acquire), FOCUSED.load(Ordering::Acquire)), (0x20, 0x10));
        set(&[(0x10, true)]);
        assert_eq!((PLAIN.load(Ordering::Acquire), FOCUSED.load(Ordering::Acquire)), (0x10, 0));
        set(&[]);
        assert_eq!((PLAIN.load(Ordering::Acquire), FOCUSED.load(Ordering::Acquire)), (0, 0));
        READY.store(false, Ordering::Release);
        set(&[(0x10, true), (0x20, false)]);
        assert_eq!((PLAIN.load(Ordering::Acquire), FOCUSED.load(Ordering::Acquire)), (0, 0));
    }
}

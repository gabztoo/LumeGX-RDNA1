//! Card tests: textures made in a noted pool, whose pages the tests say themselves.

use ash::vk;

use super::*;
use crate::tex::on_card::{Card, DEPTH, Texture, UNORDERED, depth_state};

const RENDER: i32 = 1;
const W: u32 = 512;
/// Address room for each member.
const ROOM: u64 = 64 << 20;
const WHOLE: [u32; 6] = [u32::MAX, 0, 0, 0, 0, 0];
const UNDEFINED: u32 = u32::MAX;
/// `D3D12_BARRIER_LAYOUT` of a target, unordered access, depth and a read by programs.
const TARGET: u32 = 2;
const STORED: u32 = 3;
const DEPTH_WRITE: u32 = 4;
const READ: u32 = 6;
const DISCARDED: u32 = 1;

static SHOWN: Mutex<Vec<(usize, [usize; 2])>> = Mutex::new(Vec::new());

fn shown(from: usize, to: usize, out: &mut Vec<(usize, [usize; 2])>) -> bool {
    out.extend(lock(&SHOWN).iter().filter(|p| (from..to).contains(&p.0)));
    true
}

/// A new pool at `base`: a member of each kind (format, flags), `pages` the first physical page under each (none: no
/// pages).
fn pool(base: u64, kinds: &[(i32, i32)], pages: &[Option<usize>]) -> Vec<Texture> {
    pages_from(shown);
    reserved(base, ROOM * kinds.len() as u64, 0x2040_2000, 0x23, 0x2404);
    let mut all = Vec::new();
    for (k, (&(format, flags), first)) in kinds.iter().zip(pages).enumerate() {
        let at = base + ROOM * k as u64;
        let t = Texture::at(at, format, flags, [W, W]);
        assert!(!there(at).has_memory(), "none before its first use");
        let len = crate::tex::size::one(&there(at).desc).expect("a size").size;
        if let Some(first) = first {
            lock(&SHOWN).extend((0..len.div_ceil(PAGE)).map(|p| ((at + p * PAGE) as usize, [base as usize, first + p as usize])));
        }
        all.push(t);
    }
    all
}

/// The image at `at`, without that being a use of it.
fn there(at: u64) -> Arc<CardImage> {
    crate::tex::image::at(at).expect("a texture there")
}

fn all_are(card: &Card, view: vk::ImageView, want: f32) -> bool {
    card.texels(view, false, [W, W]).iter().all(|t| (f32::from_bits(t[0]) - want).abs() < 0.005)
}

#[test]
fn a_target_has_memory_from_its_first_use_on() {
    let Some(card) = Card::get() else { return };
    const BASE: u64 = 0x40_0000_0000;
    // (No pages: nothing to share.)
    let t = pool(BASE, &[(28, RENDER), (28, UNORDERED), (53, DEPTH)], &[None; 3]);
    let view = t[0].shader_view(28);
    assert!(there(BASE).has_memory() && !there(BASE).shares_memory());
    assert!(!there(BASE + ROOM).has_memory() && !there(BASE + 2 * ROOM).has_memory(), "each at its own");
    assert!(all_are(&card, view, 0.0), "zeros, as any new image");
    card.run(|cb| t[1].barrier_with(cb, UNDEFINED, STORED, WHOLE, DISCARDED));
    assert!(there(BASE + ROOM).has_memory(), "a barrier is a use");
    // One nobody used goes without a trace.
    let unused = t.into_iter().nth(2).unwrap();
    unused.release();
    assert!(crate::tex::image::at(BASE + 2 * ROOM).is_none());
}

/// Two colour targets at one place, a third with pages of its own: what one holds is never seen by the other, in both
/// orders, and what a life is given stays for that life.
#[test]
fn two_targets_take_turns_in_one_place() {
    let Some(card) = Card::get() else { return };
    for (n, (format, flags)) in [(28, RENDER), (28, RENDER | UNORDERED), (10, RENDER), (26, RENDER | UNORDERED)].into_iter().enumerate() {
        let base = 0x41_0000_0000 + n as u64 * (4 * ROOM);
        let t = pool(base, &[(format, flags), (format, flags), (format, flags)], &[Some(0), Some(2), Some(1000)]);
        let views: Vec<_> = t.iter().map(|t| t.shader_view(format)).collect();
        let [a, b, c] = [0, 1, 2].map(|k| there(base + k * ROOM));
        assert!(a.shares_memory() && b.shares_memory() && !c.shares_memory(), "format {format}");
        assert_eq!(a.pool_span(), b.pool_span());
        assert!(a.pool_span().unwrap().1 < a.card_bytes + b.card_bytes, "they overlap");
        assert!(c.pool_span().is_none());
        // The sweep of released textures looks for descriptors by this.
        let (at, len) = a.pool_span().unwrap();
        for img in [&a, &b] {
            let named = lgx_vk::desc::image_base(&crate::desc::create::srv_slot(img, None));
            assert!((at..at + len).contains(&named), "{named:#x} in {at:#x}+{len:#x}");
        }
        assert!(all_are(&card, views[0], 0.0) && all_are(&card, views[1], 0.0), "zeros before any life");
        let targets: Vec<_> = t.iter().map(|t| t.colour_view(format, 0)).collect();
        card.run(|cb| assert!(targets[2].clear_colour(cb, [0.75; 4])));
        for (one, other) in [(0, 1), (1, 0), (0, 1)] {
            card.run(|cb| {
                t[other].barrier(cb, READ, UNDEFINED, WHOLE);
                t[one].barrier(cb, UNDEFINED, TARGET, WHOLE);
                assert!(targets[one].clear_colour(cb, [0.5; 4]));
                t[one].barrier(cb, TARGET, READ, WHOLE);
            });
            assert!(all_are(&card, views[one], 0.5), "format {format}: {one} holds what it was given");
            // The other starts, without a writer: zeros, whichever way it is to be used.
            for to in [READ, STORED] {
                card.run(|cb| {
                    t[one].barrier(cb, READ, UNDEFINED, WHOLE);
                    t[other].barrier_with(cb, UNDEFINED, to, WHOLE, DISCARDED);
                    t[other].barrier(cb, to, READ, WHOLE);
                });
                assert!(all_are(&card, views[other], 0.0), "format {format}: {other} after {one}, to layout {to}");
                card.run(|cb| {
                    t[other].barrier(cb, READ, TARGET, WHOLE);
                    assert!(targets[other].clear_colour(cb, [1.0; 4]));
                    t[other].barrier(cb, TARGET, READ, WHOLE);
                });
                assert!(all_are(&card, views[other], 1.0));
            }
        }
        assert!(all_are(&card, views[2], 0.75), "format {format}: the one apart is untouched");
    }
}

/// Depth (with its compression) and colour at one place, both ways round.
#[test]
fn depth_and_colour_take_turns() {
    let Some(card) = Card::get() else { return };
    for (n, (made, dsv, srv)) in [(53, 55, 56), (39, 40, 41), (19, 20, 21)].into_iter().enumerate() {
        let base = 0x42_0000_0000 + n as u64 * (2 * ROOM);
        let mut t = pool(base, &[(made, DEPTH), (28, RENDER)], &[Some(0), Some(0)]);
        let (deep, seen) = (t[0].shader_view(srv), t[1].shader_view(28));
        assert!(there(base).shares_memory() && there(base + ROOM).shares_memory(), "format {made}");
        let depth = t[0].depth_view(dsv, 0).unwrap();
        let colour = t[1].colour_view(28, 0);
        for round in 0..2 {
            card.run(|cb| {
                t[1].barrier(cb, READ, UNDEFINED, WHOLE);
                t[0].barrier(cb, UNDEFINED, DEPTH_WRITE, WHOLE);
                assert!(depth.clear_depth(cb, 3, 0.25, 0x55));
                card.draw(cb, &depth, &depth_state(&depth, vk::CompareOp::GREATER), 0.75, 0, [0, 0, W, W]);
                t[0].barrier(cb, DEPTH_WRITE, READ, WHOLE);
            });
            assert!(all_are(&card, deep, 0.75), "format {made}, round {round}: drawn");
            card.run(|cb| {
                t[0].barrier(cb, READ, UNDEFINED, WHOLE);
                t[1].barrier_with(cb, UNDEFINED, READ, WHOLE, DISCARDED);
            });
            assert!(all_are(&card, seen, 0.0), "format {made}, round {round}: colour after depth");
            card.run(|cb| {
                t[1].barrier(cb, READ, TARGET, WHOLE);
                assert!(colour.clear_colour(cb, [0.6; 4]));
                t[1].barrier(cb, TARGET, UNDEFINED, WHOLE);
                t[0].barrier_with(cb, UNDEFINED, DEPTH_WRITE, WHOLE, DISCARDED);
                t[0].barrier(cb, DEPTH_WRITE, READ, WHOLE);
            });
            assert!(all_are(&card, deep, 0.0), "format {made}, round {round}: depth after colour, zeroed by a pass");
        }
    }
}

/// The memory goes with the last texture in it.
#[test]
fn the_pool_lasts_as_long_as_its_textures() {
    let Some(card) = Card::get() else { return };
    const BASE: u64 = 0x43_0000_0000;
    let t = pool(BASE, &[(28, RENDER), (28, RENDER)], &[Some(0), Some(0)]);
    let view = t[1].shader_view(28);
    let weak = there(BASE).pool_memory().expect("in the pool");
    // (The prologue that zeroes it.)
    card.run(|_| ());
    let [a, b]: [Texture; 2] = t.try_into().ok().unwrap();
    let gone = || {
        crate::obj::resource::forget_released();
        crate::mem::retire::collect(&card.host.dev.raw);
        weak.strong_count() == 0
    };
    a.release();
    assert!(!gone());
    card.run(|cb| b.barrier_with(cb, UNDEFINED, READ, WHOLE, DISCARDED));
    assert!(all_are(&card, view, 0.0));
    b.release();
    assert!(gone());
}

#[test]
fn numbers_as_runs() {
    assert_eq!(runs([1, 2, 3, 7, 9, 10].into_iter()), "1-3,7,9-10");
    assert_eq!(runs(std::iter::empty()), "");
}

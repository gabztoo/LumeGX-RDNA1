//! The first frames after a cut, a skipped hour or a clock set on, against the light the same view settles to; and a place right above
//! another, which had the same mark in the light kept.

use super::rooms::{NIGHT, lamp_house};
use super::skips::{afresh, mean};
use super::*;

const DEEP: f32 = 0.000_01;
// (Not where the marks of the light kept are those of the origin again: 2,048 m on they are.)
const FAR_OFF: V3 = [2144.0, 32.0, 0.0];
fn street(lamp: f32) -> Scene {
    Scene { lamp: Some(([-1.0, 6.5, 4.5], lamp)), ..scene() }
}
fn moved(mut s: Scene, by: V3) -> Scene {
    for Solid(lo, hi, _) in &mut s.solids {
        (*lo, *hi) = (along(*lo, by, 1.0), along(*hi, by, 1.0));
    }
    for (at, _) in s.lamp.iter_mut().chain(&mut s.lamps) {
        *at = along(*at, by, 1.0);
    }
    s
}
fn ev(a: f32, b: f32) -> f32 {
    assert!(a.is_finite() && b.is_finite(), "{a}, {b}");
    (a.max(1e-6) / b.max(1e-6)).log2()
}

/// A scene at an hour and where it is seen from.
type View = (fn() -> Scene, f32, V3, f32);
const FRAMES: [usize; 9] = [1, 2, 3, 4, 5, 8, 15, 30, 60];
/// How a cut is told: a frame late by the picture; in its own frame; in its own, with a second look round in the next.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    Late,
    Early,
    Twice,
}

/// The simple light from the first frame with a picture on is within half a stop of what it settles to, and from the fifth within 0.3.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::cuts"]
fn the_first_frames_after_a_cut_have_their_light() {
    let far_street: fn() -> Scene = || moved(street(20.0), FAR_OFF);
    let night_street: fn() -> Scene = || street(20.0);
    let room: fn() -> Scene = || lamp_house(4.0);
    let dark_room: fn() -> Scene = || lamp_house(0.0);
    let eye = [3.2, 0.6, 1.6];
    let there = along(AWAY.0, FAR_OFF, 1.0);
    let cases: [(&str, View, View); 7] = [
        ("street to another street, night", (night_street, DEEP, AWAY.0, AWAY.1), (far_street, DEEP, there, AWAY.1)),
        ("room by day to a street by night", (dark_room, 1.0, eye, 90.0), (far_street, DEEP, there, AWAY.1)),
        ("the clock from day to night, same view", (night_street, 1.0, AWAY.0, AWAY.1), (night_street, DEEP, AWAY.0, AWAY.1)),
        ("the clock from night to day, same view", (night_street, DEEP, AWAY.0, AWAY.1), (night_street, 1.0, AWAY.0, AWAY.1)),
        ("street to a room with a lamp, night", (far_street, DEEP, there, AWAY.1), (room, NIGHT, eye, -90.0)),
        ("room by day to a room by night", (dark_room, 1.0, eye, 90.0), (room, NIGHT, eye, 90.0)),
        ("one view of a room to the other, night", (room, NIGHT, eye, 90.0), (room, NIGHT, eye, -90.0)),
    ];
    let mut b = Bench::of(Way::Simple, 1.0, scene());
    let mut bad = Vec::new();
    for (what, from, to) in cases {
        println!("  {what}; EV over the settled light at frames {FRAMES:?}");
        for told in [Told::Late, Told::Early, Told::Twice] {
            afresh(&mut b, from.1, from.0(), 0.0);
            let seen = b.look(from.2, from.3);
            (0..50).for_each(|_| b.go(&seen, false));
            (b.day, b.scene) = (to.1, to.0());
            b.haze = if b.scene.rooms.is_empty() { 0.004 } else { 0.0 };
            b.cube = cube(&b.card, to.1, b.scene.ground, false);
            let seen = b.look(to.2, to.3);
            let light: Vec<f32> = (0..220)
                .map(|i| {
                    b.bits = if i == 1 && told == Told::Twice { super::super::HY_AGAIN } else { 0 };
                    b.go(&seen, i == usize::from(told == Told::Late));
                    mean(&seen, &b.means)
                })
                .collect();
            b.bits = 0;
            let own = light[204..].iter().sum::<f32>() / 16.0;
            println!("    {told:?}: {} ({own:.4})", FRAMES.map(|i| format!("{:+.2}", ev(light[i - 1], own))).join(" "));
            if told == Told::Twice && (ev(light[1], own).abs() > 0.5 || light[4..].iter().any(|l| ev(*l, own).abs() > 0.3)) {
                bad.push(what);
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Straight up by 256 m, without a cut, a dark street has no more of the lit one below it than one whose places share no mark with it; both
/// lights. (Some it has for a second: the mean held for the outside. Printed too: 512 m up and 256 m on all three axes, where the light kept has
/// the same marks again.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::cuts"]
fn a_place_right_above_does_not_have_the_light_below() {
    let mut bad = Vec::new();
    for way in [Way::Simple, Way::Now] {
        let mut b = Bench::of(way, DEEP, scene());
        let mut plain = [0.0; 5];
        for by in [[96.0, 32.0, 176.0], [0.0, 0.0, 256.0], [0.0, 0.0, 512.0], [256.0; 3]] {
            let mut run = |below: f32| {
                afresh(&mut b, DEEP, street(below), 0.0);
                let seen = b.look(AWAY.0, AWAY.1);
                (0..50).for_each(|_| b.go(&seen, false));
                // (A lamp there too, so that what is off can be told from black: the hundredth of that below.)
                b.scene = moved(street(0.6), by);
                let seen = b.look(along(AWAY.0, by, 1.0), AWAY.1);
                [1, 1, 3, 15, 30].map(|more| (0..more).map(|_| (b.go(&seen, false), mean(&seen, &b.means)).1).last().expect("a frame"))
            };
            let (own, got) = (run(0.6), run(60.0));
            let off: [f32; 5] = std::array::from_fn(|k| ev(got[k], own[k]));
            println!("  {way:?}, {by:?}: EV over the street that had a dim one below, at frames 1, 2, 5, 20, 50: {off:+.2?} ({:.5})", own[4]);
            if by[2] == 176.0 {
                plain = off;
            }
            if by[2] == 256.0 && by[0] == 0.0 && (3..5).any(|k| (off[k] - plain[k]).abs() > 0.1) {
                bad.push(format!("{way:?}: {off:+.2?}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Out of a lit shop by night and a look back at it, with a bright room's level from before (4) and without: how far the light is off in the
/// shop, as the camera sees it, and outdoors. Prints, checks nothing.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::cuts"]
fn what_a_room_before_leaves_in_a_lit_shop() {
    let shop: fn() -> Scene = || Scene { lamp: Some(([3.0, 6.0, 2.4], 4.0)), ground: 0.0, ..super::normal::shop() };
    let mut b = Bench::of(Way::Simple, DEEP, shop());
    for room in [0.0f32, 0.4, 4.0] {
        afresh(&mut b, DEEP, shop(), room);
        for i in 0..=100 {
            let seen = b.look([2.6, 5.0 - 0.1 * i as f32, 1.6], -90.0);
            b.go(&seen, false);
        }
        let back = b.look([2.6, -5.0, 1.6], 90.0);
        let mut row = Vec::new();
        for i in 1..=120 {
            b.go(&back, false);
            if [1, 2, 5, 15, 30, 60, 120].contains(&i) {
                let of = |indoors: bool| {
                    let on: Vec<(usize, V3, V3)> = back.at.iter().enumerate().filter_map(|(k, a)| a.filter(|(p, _)| (p[1] > 0.3) == indoors).map(|(p, n)| (k, p, n))).step_by(7).collect();
                    assert!(on.len() >= 4, "{} probes", on.len());
                    let should: f32 = std::thread::scope(|s| {
                        let parts: Vec<_> = on.chunks(on.len().div_ceil(16)).map(|c| (c, &b.scene)).map(|(c, scene)| s.spawn(move || c.iter().map(|(_, p, n)| scene.truth(*p, *n, DEEP)).sum::<f32>())).collect();
                        parts.into_iter().map(|p| p.join().unwrap()).sum()
                    });
                    ev(on.iter().map(|o| b.means[o.0]).sum(), should)
                };
                row.push(format!("{i}: {:+.2} / {:+.2}", of(true), of(false)));
            }
        }
        println!("  a room of {room} before: in the shop / outdoors, EV over what it should be, frames after the turn: {}", row.join(", "));
    }
}

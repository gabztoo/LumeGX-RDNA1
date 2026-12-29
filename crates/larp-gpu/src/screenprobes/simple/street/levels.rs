//! The simple light on the street through the day's levels, under a clear sky and under clouds; and, with the normal light
//! too, which keeps its light the same way, lights that come and go: a flashing sign, a car's headlights, a lamp.

use super::*;

const PLACE_AT: [V3; 3] = [[-0.7, 0.0, 0.1], [4.0, -1.3, 0.1], [4.2, 2.8, 0.1]];

/// The street from full day to night, under a clear sky with a low sun and under clouds: at each of the places, in both
/// views, the light is the same share of what it should be at every level (within 1.2 times), with no dip or step where
/// the day's way gives over to the night's, and that share is 0.35 or more and 1 or less.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street"]
fn the_day_goes_without_a_step() {
    for overcast in [false, true] {
        let mut shares = Vec::new();
        for day in [1.0, 0.35, 0.12, 0.07, 0.02] {
            let mut b = Bench::of(Way::Simple, day, Scene { overcast, ..scene() });
            let truth = PLACE_AT.map(|p| b.scene.truth(p, [0.0, 0.0, 1.0], day));
            let (facing, away) = (b.look(FACING.0, FACING.1), b.look(AWAY.0, AWAY.1));
            let (f, a) = (b.stay(&facing, 60), b.stay(&away, 60));
            let share: [f32; 6] = std::array::from_fn(|i| if i < 3 { f[i] / truth[i] } else { a[i - 3] / truth[i - 3] });
            println!("{}, day {day}: should be {truth:.4?}; the share of it facing the sun and facing away {share:.2?}", if overcast { "clouds" } else { "clear" });
            shares.push(share);
        }
        for i in 0..6 {
            let of = shares.iter().map(|s| s[i]);
            let (least, most) = (of.clone().fold(f32::MAX, f32::min), of.fold(0.0, f32::max));
            assert!(least > 0.35 && most <= 1.0 && most / least < 1.2, "overcast {overcast}, {} ({i}): {least:.2} to {most:.2}", PLACES[i % 3]);
        }
    }
}

const NIGHT: f32 = 0.0005;
/// The street by night under its lamp, and another light if any.
fn street(more: Option<(V3, f32)>, lamp: f32) -> Scene {
    Scene { lamp: Some(([-1.0, 6.5, 4.5], lamp)), lamps: more.into_iter().collect(), ..scene() }
}
/// The time before which nothing kept is read (`KEPT_CLOCK` + 4): moves when a light was switched.
pub(super) fn dropped_at(b: &Bench) -> u32 {
    let w = b.card.read(&b.sky, 2048 + 56, 4);
    u32::from_le_bytes([w[0], w[1], w[2], w[3]])
}
/// `frames` frames of `pictures`, each for `each` of them, over again: how often a switch was found.
fn switches(b: &mut Bench, pictures: &[Seen], each: usize, frames: usize) -> u32 {
    let (mut last, mut n) = (dropped_at(b), 0);
    for i in 0..frames {
        b.go(&pictures[i / each % pictures.len()], false);
        let now = dropped_at(b);
        n += u32::from(now != last);
        last = now;
    }
    n
}

/// A sign that flashes for ten seconds drops what is kept off screen once at most, a car that comes up the street with
/// its headlights on and passes never; a street lamp that goes out does, once.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street"]
fn a_flashing_sign_and_headlights_are_no_switches() {
    no_switches(Way::Simple);
}
/// The same of the normal light.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street"]
fn a_flashing_sign_and_headlights_are_no_switches_to_the_normal_light() {
    no_switches(Way::Now);
}
fn no_switches(way: Way) {
    const LAMP: f32 = 20_000.0;
    let mut found = Vec::new();
    for (what, at, power) in [("a sign over the whole street", [-1.0, 0.0, 5.0], 60_000.0f32), ("a sign over the awning", [2.0, 3.4, 3.2], 8_000.0)] {
        for half in [8, 15, 40] {
            let mut b = Bench::of(way, NIGHT, street(None, LAMP));
            let off = b.look(FACING.0, FACING.1);
            b.stay(&off, 80);
            b.scene = street(Some((at, power)), LAMP);
            let on = b.look(FACING.0, FACING.1);
            let n = switches(&mut b, &[on, off], half, 300);
            println!("{what}, {half} frames on and {half} off: {n} switches in 300 frames");
            found.push((format!("{what}, {half}"), n, 0..=1));
        }
    }
    for power in [5_000.0, 40_000.0] {
        let mut b = Bench::of(way, NIGHT, street(None, LAMP));
        let before = b.look(FACING.0, FACING.1);
        b.stay(&before, 80);
        let car: Vec<Seen> = (0..24)
            .map(|i| {
                b.scene = street(Some(([-2.5, -55.0 + 3.0 * i as f32, 0.8], power)), LAMP);
                b.look(FACING.0, FACING.1)
            })
            .collect();
        let n = switches(&mut b, &car, 4, 96);
        let after = switches(&mut b, &[before], 1, 60);
        println!("headlights of {power}: {n} switches as they pass, {after} after");
        found.push((format!("headlights of {power}"), n + after, 0..=0));
    }
    let mut b = Bench::of(way, NIGHT, street(None, LAMP));
    let on = b.look(FACING.0, FACING.1);
    b.stay(&on, 80);
    b.scene = street(None, 0.0);
    let off = b.look(FACING.0, FACING.1);
    let n = switches(&mut b, &[off], 1, 60);
    println!("the street's lamp goes out: {n} switches");
    found.push(("the lamp".to_owned(), n, 1..=1));
    for (what, n, should) in found {
        assert!(should.contains(&n), "{what}: {n} switches found");
    }
}

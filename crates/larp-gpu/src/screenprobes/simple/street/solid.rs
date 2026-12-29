//! The simple light as a fall back one can rely on: the same few questions of rooms, of the street and of the doorway between them, by day, at
//! dusk and by night, with the light followed ray by ray beside each.

use super::looks::joined_house;
use super::rooms::{Box3, DARK_ROOM, LAMP, LIT_ROOM, NIGHT, WINDOW, day_house, far, lamp_house, mean_at};
use super::*;

const DUSK: f32 = 0.05;
/// The ground of the street before the house, in the open.
const ROAD: Box3 = ([1.0, 8.0, 0.0], [5.0, 11.0, 0.2], [0.0, 0.0, 1.0]);

/// The simple light, or with LARP_BENCH_WAY=now the traced one as in play without our rays.
fn way() -> Way {
    if std::env::var("LARP_BENCH_WAY").is_ok_and(|v| v.trim() == "now") || play::asked() { Way::Now } else { Way::Simple }
}
fn ev(a: f32, b: f32) -> f32 {
    (a.max(1e-9) / b.max(1e-9)).log2()
}
/// What a place should get, the mean over a few points of it.
fn should(s: &Scene, (lo, hi, n): Box3, day: f32) -> f32 {
    (0..4)
        .map(|i| {
            let f = [(i % 2) as f32 * 0.5 + 0.25, (i / 2) as f32 * 0.5 + 0.25];
            let p = if n[2] > 0.5 {
                [lo[0] + (hi[0] - lo[0]) * f[0], lo[1] + (hi[1] - lo[1]) * f[1], 0.1]
            } else {
                [0.5 * (lo[0] + hi[0]), lo[1] + (hi[1] - lo[1]) * f[0], lo[2] + (hi[2] - lo[2]) * f[1]]
            };
            s.truth(p, n, day) / 4.0
        })
        .sum()
}
/// Facing the window or the lamp, and away from it.
const ROOM_VIEWS: [(V3, f32); 2] = [([4.0, -3.4, 1.6], 90.0), ([4.0, 4.6, 1.6], -90.0)];
/// The dark room, and the street before the house, both ways.
const DARK_VIEWS: [(V3, f32); 2] = [([8.3, 4.6, 1.6], -90.0), ([8.3, -3.4, 1.6], 90.0)];
const ROAD_VIEWS: [(V3, f32); 2] = [([-3.0, 9.5, 1.7], 0.0), ([9.0, 9.5, 1.7], 180.0)];

fn dim_room(power: f32) -> Scene {
    let mut s = lamp_house(power);
    s.lamps = vec![([8.3, 3.0, 2.2], 60.0)];
    s
}
fn lit_road() -> Scene {
    let mut s = lamp_house(LAMP);
    s.lamps = vec![([3.0, 12.5, 4.5], 2000.0)];
    s
}

/// Each place by the hour, seen from two sides one after the other and again: how far from the light it should have, from which
/// view it is seen makes how much, and the greatest change of a still picture from frame to frame.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::solid"]
fn each_place_has_its_light_at_every_hour() {
    type Case = (&'static str, f32, fn() -> Scene, [Box3; 2], [(V3, f32); 2], f32);
    let road = [ROAD, ROAD];
    // (The last: how far from the truth, in stops, either way.)
    let cases: [Case; 12] = [
        ("a room with a window, day", 1.0, day_house, LIT_ROOM, ROOM_VIEWS, 1.0),
        ("the same at dusk", DUSK, day_house, LIT_ROOM, ROOM_VIEWS, 1.0),
        ("a lamp in it, dusk", DUSK, || lamp_house(LAMP), LIT_ROOM, ROOM_VIEWS, 1.0),
        ("a lamp in it, night", NIGHT, || lamp_house(LAMP), LIT_ROOM, ROOM_VIEWS, 1.0),
        ("a small lamp in it, night", NIGHT, || lamp_house(4.0), LIT_ROOM, ROOM_VIEWS, 1.0),
        ("a room without a window, a dim lamp, day", 1.0, || dim_room(LAMP), DARK_ROOM, DARK_VIEWS, 1.0),
        ("the same, night", NIGHT, || dim_room(LAMP), DARK_ROOM, DARK_VIEWS, 1.0),
        ("the road, day", 1.0, day_house, road, ROAD_VIEWS, 1.0),
        ("the road, day, clouds", 1.0, || Scene { overcast: true, ..day_house() }, road, ROAD_VIEWS, 1.0),
        ("the road, dusk", DUSK, day_house, road, ROAD_VIEWS, 1.0),
        ("the road, deep dusk, a lamp", 0.01, lit_road, road, ROAD_VIEWS, 1.0),
        ("the road, night, a lamp", NIGHT, lit_road, road, ROAD_VIEWS, 1.0),
    ];
    let mut faults = Vec::new();
    for (what, day, scene, boxes, views, most) in cases {
        // (LARP_BENCH_CASE: only those whose name holds one of these, a comma between them.)
        if std::env::var("LARP_BENCH_CASE").is_ok_and(|w| !w.split(',').any(|w| what.contains(w))) {
            continue;
        }
        let mut b = Bench::of(way(), day, scene());
        b.openings = vec![WINDOW];
        let true_ = boxes.map(|x| should(&b.scene, x, day));
        let seen = views.map(|(e, y)| b.look(e, y));
        let at = |s: &Seen, m: &[f32]| boxes.map(|x| mean_at(s, m, x));
        let round: Vec<[f32; 2]> = [0, 1, 0, 1].iter().map(|&v| b.stay_at(&seen[v], 60, at)).collect();
        let still: Vec<[f32; 2]> = (0..40).map(|_| (b.go(&seen[1], false), at(&seen[1], &b.means)).1).collect();
        let frame = still.windows(2).flat_map(|w| [0, 1].map(|i| ev(w[1][i], w[0][i]).abs())).fold(0.0, f32::max);
        let level = [2, 3].map(|v| [0, 1].map(|i| ev(round[v][i], true_[i])));
        let turn = [0, 1].map(|i| ev(round[2][i], round[3][i]).abs()).into_iter().fold(0.0, f32::max);
        let grown = [0, 1].map(|i| ev(round[3][i], round[1][i])).into_iter().fold(0.0, |a: f32, x| if x.abs() > a.abs() { x } else { a });
        println!("{what}: should be {true_:.4?}; stops from it, the first view and the second {level:+.2?}; between the views {turn:.2}; from look to look {grown:+.2}; a frame at most {frame:.4}");
        for (bad, why) in [(level.iter().flatten().any(|l| l.abs() > most), "level"), (turn > 0.3, "turn"), (grown.abs() > 0.2, "look to look"), (frame > 0.05, "a frame")] {
            if bad {
                faults.push(format!("{what}: {why}"));
            }
        }
    }
    assert!(faults.is_empty(), "{faults:?}");
}

/// Through the doorway between a lit room and a dark one and back, at a walk: the light of the two rooms does not step from frame to frame,
/// and each has at the end what it had when it was seen before.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::solid"]
fn a_doorway_makes_no_step() {
    let mut faults = Vec::new();
    for (what, day, scene) in [("day", 1.0, joined_house as fn() -> Scene), ("night", NIGHT, || {
        let mut s = joined_house();
        s.lamp = Some(([5.2, 4.5, 2.2], LAMP));
        s
    })] {
        let mut b = Bench::of(way(), day, scene());
        b.openings = vec![WINDOW];
        let (from, to) = ([3.0, -2.1, 1.6], [9.2, -2.1, 1.6]);
        for yaw in [90.0, 180.0, -90.0, 0.0] {
            let s = b.look(from, yaw);
            (0..30).for_each(|_| b.go(&s, false));
        }
        // What of the dark room is seen the whole way: the wall across from the doorway.
        let wall: Box3 = ([10.2, -2.9, 0.6], [10.4, -1.3, 1.7], [-1.0, 0.0, 0.0]);
        let true_ = should(&b.scene, wall, day);
        let mut walk = Vec::new();
        let mut dropped = vec![super::levels::dropped_at(&b)];
        let mut switches = Vec::new();
        for i in (0..=130).chain((0..130).rev()) {
            let s = b.look(along(from, std::array::from_fn(|k| to[k] - from[k]), i as f32 / 130.0), 0.0);
            b.go(&s, false);
            walk.push(mean_at(&s, &b.means, wall));
            dropped.push(super::levels::dropped_at(&b));
            if dropped[walk.len()] != dropped[walk.len() - 1] {
                switches.push(walk.len() - 1);
            }
        }
        let (at, step) = walk[8..].windows(2).map(|w| ev(w[1], w[0]).abs()).enumerate().fold((0, 0.0), |s, (i, v)| if v > s.1 { (i + 9, v) } else { s });
        let of = |i: usize| ev(walk[i], true_);
        let (least, most) = walk[8..].iter().fold((f32::MAX, 0.0f32), |s, l| (s.0.min(*l), s.1.max(*l)));
        println!("{what}: the far wall of the dark room should have {true_:.4}; from the start, in the doorway, there, in the doorway again, back: {:+.2} {:+.2} {:+.2} {:+.2} {:+.2} stops; between least and most {:.2}; a frame at most {step:.3}, the {at}th", of(8), of(67), of(130), of(193), of(260), ev(most, least));
        println!("  about it {:.4?}; a light seemed switched at {switches:?}", &walk[at.saturating_sub(4)..(at + 5).min(walk.len())]);
        if step > 0.15 {
            faults.push(format!("{what}: a step of {step:.2} stops"));
        }
        if ev(most, least) > 1.0 {
            faults.push(format!("{what}: {:.2} stops along the way", ev(most, least)));
        }
    }
    assert!(faults.is_empty(), "{faults:?}");
}

/// An hour in a room, looking one way, then round: its light is that of the first minute.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::solid"]
fn an_hour_is_as_a_minute() {
    let mut faults = Vec::new();
    for (what, day, scene) in [("day", 1.0, day_house as fn() -> Scene), ("night", NIGHT, || lamp_house(LAMP))] {
        let mut b = Bench::of(way(), day, scene());
        b.openings = vec![WINDOW];
        let seen = ROOM_VIEWS.map(|(e, y)| b.look(e, y));
        let at = |s: &Seen, m: &[f32]| LIT_ROOM.map(|x| mean_at(s, m, x));
        for v in [0, 1, 0] {
            b.stay_at(&seen[v], 60, at);
        }
        let first = [b.stay_at(&seen[1], 60, at), b.stay_at(&seen[0], 60, at)];
        // (Frames of three seconds: 1,200 are an hour.)
        b.ticks = 90.0;
        let long = b.stay_at(&seen[1], 1200, at);
        b.ticks = 1.0;
        let after = b.stay_at(&seen[0], 60, at);
        let off = [[0, 1].map(|i| ev(long[i], first[0][i])), [0, 1].map(|i| ev(after[i], first[1][i]))];
        println!("{what}: after an hour against the first minute, in the view kept and in the one it then turns to: {off:+.2?} stops");
        if off.iter().flatten().any(|o| o.abs() > 0.3) {
            faults.push(format!("{what}: {off:+.2?}"));
        }
    }
    assert!(faults.is_empty(), "{faults:?}");
}

/// The road's light by the hour, before a stay in the lit room beside it and after it: nothing of the room is left there.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::solid"]
fn a_room_left_leaves_nothing_in_the_street() {
    let mut faults = Vec::new();
    for (what, day) in [("day", 1.0), ("dusk", DUSK), ("night", NIGHT)] {
        let road = |b: &mut Bench, cut: bool| {
            let s = b.look(ROAD_VIEWS[0].0, ROAD_VIEWS[0].1);
            b.go(&s, false);
            b.go(&s, cut);
            let soon = mean_at(&s, &b.means, ROAD);
            [soon, b.stay_at(&s, 60, |s, m| [mean_at(s, m, ROAD)])[0]]
        };
        let mut b = Bench::of(way(), day, lit_road());
        b.openings = vec![WINDOW];
        // (Both ways along it first: what the camera has seen of the street decides how open it is.)
        for (e, y) in ROAD_VIEWS {
            let s = b.look(e, y);
            (0..60).for_each(|_| b.go(&s, false));
        }
        let before = road(&mut b, true)[1];
        for (e, y) in ROOM_VIEWS {
            let s = b.look(e, y);
            b.go(&s, false);
            (0..60).for_each(|_| b.go(&s, false));
        }
        let after = road(&mut b, true);
        println!("{what}: the road before {before:.4}, after the room at once {:+.2} stops from that, 2 s on {:+.2}", ev(after[0], before), ev(after[1], before));
        if far(after[0], before) > 1.6 || far(after[1], before) > 1.15 {
            faults.push(what);
        }
    }
    assert!(faults.is_empty(), "{faults:?}");
}

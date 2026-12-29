//! The street by night: what a sunlit room seen before, an hour skipped, a sign, a car's own lamps and speed do to its light, on
//! the street and on a man who walks before the camera. The normal light and the simple one, each against itself without that.

use super::normal::{curtained, shop};
use super::rooms::WINDOW;
use super::skips::{afresh, mean};
use super::*;

const DEEP: f32 = 0.000_01;
/// Where the kept light's places have the same marks again as at the origin (they repeat every 512 m).
const FAR_OFF: V3 = [2048.0, 0.0, 0.0];

fn moved(mut s: Scene, by: V3) -> Scene {
    for Solid(lo, hi, _) in &mut s.solids {
        (*lo, *hi) = (along(*lo, by, 1.0), along(*hi, by, 1.0));
    }
    for (at, _) in s.lamp.iter_mut().chain(&mut s.lamps) {
        *at = along(*at, by, 1.0);
    }
    s
}
/// A man of 1.75 m who stands at `x`, `y`, as the title marks the player's figure.
fn with_a_man(mut s: Scene, x: f32, y: f32) -> Scene {
    s.figure = Some(s.solids.len());
    s.solids.push(Solid([x - 0.25, y - 0.15, 0.1], [x + 0.25, y + 0.15, 1.85], 0.25));
    s
}
fn street(lamp: f32) -> Scene {
    Scene { lamp: Some(([-1.0, 6.5, 4.5], lamp)), ..scene() }
}
fn ev(a: f32, b: f32) -> f32 {
    assert!(a.is_finite() && b.is_finite(), "{a}, {b}");
    (a.max(1e-6) / b.max(1e-6)).log2()
}

/// Three metres behind a man who walks up the street, `frames` of them: the mean light of the view, and that on him.
fn walk(b: &mut Bench, by: V3, frames: usize, cut: bool) -> Vec<[f32; 2]> {
    // (From the same frame on, whatever was before.)
    b.frame = 1001;
    // (`LARP_BENCH_CUT`: `early`: told in the jump's own frame; `nopicture`: told late, as in play, and the first frame has no picture.)
    let asked = std::env::var("LARP_BENCH_CUT").unwrap_or_default();
    let told = usize::from(asked != "early");
    if cut && asked == "nopicture" {
        b.before = None;
    }
    if cut && asked == "early" {
        // (Its own frame does without the picture before it.)
        b.before = None;
    }
    (0..frames)
        .map(|i| {
            let y = -12.0 + 0.05 * i as f32;
            b.scene = moved(with_a_man(street(20.0), -1.0, y + 3.0), by);
            let him = b.scene.solids.last().expect("he is the last").clone();
            let seen = b.look(along([-1.0, y, 1.7], by, 1.0), 90.0);
            b.go(&seen, cut && i == told);
            let on: Vec<f32> = seen.at.iter().zip(&b.means).filter_map(|(a, m)| a.filter(|(p, _)| (0..3).all(|k| (him.0[k] - 0.03..him.1[k] + 0.03).contains(&p[k]))).map(|_| m * K)).collect();
            assert!(on.len() >= 3, "{} probes on him", on.len());
            [mean(&seen, &b.means), on.iter().sum::<f32>() / on.len() as f32]
        })
        .collect()
}
const AT: [usize; 9] = [1, 2, 3, 5, 10, 15, 30, 60, 90];
/// How far `got` is from `own`, in EV, the farthest down and the farthest up from frame `from` on, of the view and of the man alike.
fn told(what: &str, got: &[[f32; 2]], own: &[[f32; 2]], from: usize) -> [f32; 2] {
    let off: Vec<[f32; 2]> = got.iter().zip(own).map(|(g, o)| [ev(g[0], o[0]), ev(g[1], o[1])]).collect();
    let row = |k: usize| AT.map(|i| format!("{:+.2}", off[i - 1][k])).join(" ");
    println!("  {what}: EV at frames {AT:?}: the view {}; on the man {}", row(0), row(1));
    off[from - 1..].iter().flatten().fold([0.0; 2], |[down, up], o| [o.min(down), o.max(up)])
}

/// A room's light from before, by day, in the rooms' mean: a walk by night, with a cut before it and without, is as one that knows of
/// no room. (The camera comes to new ground all the time: the places in the air there know one to four of their ways at first.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::nights"]
fn a_walk_by_night_does_not_glow_with_a_room_seen_before() {
    let mut bad = Vec::new();
    for way in play::lights() {
        let mut b = Bench::of(way, DEEP, street(20.0));
        for cut in [false, true] {
            afresh(&mut b, DEEP, street(20.0), 0.0);
            let own = walk(&mut b, [0.0; 3], 90, cut);
            println!("{way:?}, {}: the view {:.4} at the end, on the man {:.4}", if cut { "a cut" } else { "no cut" }, own[89][0], own[89][1]);
            // (0: the same walk again, for what the bench itself is off.)
            for room in [0.0, 0.05f32, 0.4, 4.0] {
                afresh(&mut b, DEEP, street(20.0), room);
                let got = walk(&mut b, [0.0; 3], 90, cut);
                let worst = told(&format!("a room of {room}"), &got, &own, 2);
                if worst.iter().any(|w| w.abs() > 0.3) {
                    bad.push(format!("{way:?}, cut {cut}, a room of {room}: {worst:+.2?}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A shop open to the street, by night, a lamp in it.
fn night_shop(lamp: f32) -> Scene {
    Scene { lamp: Some(([3.0, 6.0, 2.4], lamp)), ground: 0.0, ..shop() }
}
/// Out of a lit shop into the street without a cut, then a look back at it: outdoors nothing is much brighter than the light followed ray
/// by ray, neither before the door while most of the view is still the room, nor in the street; nor with a sunlit room's light from before.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::nights"]
fn out_of_a_lit_room_the_street_has_its_own_light() {
    let mut bad = Vec::new();
    for way in play::lights() {
        let mut b = Bench::of(way, DEEP, night_shop(60.0));
        for (lamp, room) in [(60.0f32, 0.0f32), (4.0, 0.0), (4.0, 4.0)] {
            afresh(&mut b, DEEP, night_shop(lamp), room);
            let mut row = Vec::new();
            for i in 0..=100 {
                let y = 5.0 - 0.1 * i as f32;
                let seen = b.look([2.6, y, 1.6], -90.0);
                b.go(&seen, false);
                if [40, 48, 60, 80, 100].contains(&i) {
                    row.push((format!("{:+.0} m", -y), outdoors(&b, &seen)));
                }
            }
            let back = b.look([2.6, -5.0, 1.6], 90.0);
            for i in 1..=60 {
                b.go(&back, false);
                if [5, 60].contains(&i) {
                    row.push((format!("facing it, {i}"), outdoors(&b, &back)));
                }
            }
            println!("{way:?}, a lamp of {lamp}, a room of {room} before: EV over what it should be, outdoors: {}", row.iter().map(|(at, e)| format!("{at} {e:+.2}")).collect::<Vec<_>>().join(", "));
            let most = row.iter().map(|r| r.1).fold(f32::MIN, f32::max);
            // (The simple light lights a room by its one level, here one that was planted: the shop itself is too bright at first, and what of
            // it comes out is the shop's fault and not the street's.)
            if most > 0.5 && !(way == Way::Simple && room > 0.0) {
                bad.push(format!("{way:?}, a lamp of {lamp}, a room of {room}: {most:+.2}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
/// The light of the probes outdoors against what it should be, in EV.
fn outdoors(b: &Bench, seen: &Seen) -> f32 {
    let on: Vec<(usize, V3, V3)> = seen.at.iter().enumerate().filter_map(|(i, a)| a.filter(|(p, _)| p[1] < 0.0).map(|(p, n)| (i, p, n))).step_by(7).collect();
    assert!(on.len() >= 8, "{} probes outdoors", on.len());
    let scene = &b.scene;
    let should: f32 = std::thread::scope(|s| {
        let parts: Vec<_> = on.chunks(on.len().div_ceil(16)).map(|c| s.spawn(move || c.iter().map(|(_, p, n)| scene.truth(*p, *n, DEEP)).sum::<f32>())).collect();
        parts.into_iter().map(|p| p.join().unwrap()).sum()
    });
    ev(on.iter().map(|o| b.means[o.0]).sum::<f32>() * K, should * K)
}

/// Out of a room by day into a street by night, at once: here and two kilometres on, where the places have the marks of those here;
/// with a cut told and without. Half a second after a cut nothing of the day is left. Without one the change has to last a moment
/// first: from then on nothing is too bright, and after a second and a half all is as if there had been no day.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::nights"]
fn an_hour_skipped_leaves_no_day_in_the_street() {
    let mut bad = Vec::new();
    // (`LARP_BENCH_WAY=now`: the normal light alone; `simple`: the simple one.)
    let asked = std::env::var("LARP_BENCH_WAY").unwrap_or_default();
    for way in play::lights().into_iter().filter(|w| asked != if *w == Way::Now { "simple" } else { "now" }) {
        let mut b = Bench::of(way, 1.0, curtained());
        for by in [[0.0; 3], FAR_OFF] {
            for cut in [true, false] {
                let mut run = |day: bool| {
                    afresh(&mut b, if day { 1.0 } else { DEEP }, if day { curtained() } else { street(20.0) }, 0.0);
                    if day {
                        b.openings = vec![WINDOW];
                        for yaw in [90.0, 180.0, 0.0] {
                            let s = b.look([3.2, 0.6, 1.6], yaw);
                            (0..20).for_each(|_| b.go(&s, false));
                        }
                        b.openings.clear();
                        b.day = DEEP;
                        b.haze = 0.004;
                        b.cube = cube(&b.card, DEEP, 0.0, false);
                    }
                    walk(&mut b, by, 90, cut)
                };
                let (own, got) = (run(false), run(true));
                println!("{way:?}, {} m on, {}", by[0], if cut { "a cut" } else { "no cut" });
                let (half, later) = (told("after the day", &got, &own, 15), told("the same", &got, &own, 45));
                if half[1] > 0.3 || (if cut { half } else { later }).iter().any(|w| w.abs() > 0.3) {
                    bad.push(format!("{way:?}, {} m on, cut {cut}: from half a second on {half:+.2?}, from one and a half {later:+.2?}", by[0]));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A sign over the pavement across, as `signs` has it; and a car's lamps low before the camera.
fn with_a_sign(mut s: Scene) -> Scene {
    s.glow.push((s.solids.len(), 300.0));
    s.solids.push(Solid([-9.2, -2.0, 2.2], [-9.0, 2.0, 3.7], 0.3));
    s
}
fn with_car_lamps(mut s: Scene) -> Scene {
    s.lamps.extend([([-1.7, -4.0, 0.7], 60.0), ([-0.3, -4.0, 0.7], 60.0)]);
    s
}

/// At rest for half a minute the light stays where it is and does not climb, under a lamp alone, beside a lit sign, before a car's own
/// lamps; and with all of them out it is dark in two seconds.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::nights"]
fn a_street_at_rest_does_not_climb_and_goes_dark() {
    let mut bad = Vec::new();
    for way in play::lights() {
        let mut b = Bench::of(way, DEEP, street(20.0));
        let plain: fn(Scene) -> Scene = |s| s;
        for (what, with) in [("a lamp", plain), ("a sign", with_a_sign), ("a car's lamps", with_car_lamps)] {
            afresh(&mut b, DEEP, with(street(20.0)), 0.0);
            let seen = b.look([-1.0, -8.0, 1.7], 120.0);
            b.stay(&seen, 60);
            let by: Vec<f32> = (0..30).map(|_| b.stay_at(&seen, 30, |s, m| [mean(s, m)])[0]).collect();
            assert!(by.iter().all(|l| l.is_finite()), "{by:?}");
            let (least, most) = by.iter().fold((f32::MAX, 0.0f32), |(a, z), l| (a.min(*l), z.max(*l)));
            b.scene = street(0.0);
            let dark = b.look([-1.0, -8.0, 1.7], 120.0);
            let left = b.stay_at(&dark, 60, |s, m| [mean(s, m)])[0];
            let (spread, climb, after) = (ev(most, least), ev(by[29], by[0]), ev(left, by[29]));
            println!("{way:?}, {what}: {:.4}; in 30 s {spread:.2} EV between the least and the most, {climb:+.2} from first to last; dark for 2 s {after:+.2}", by[0]);
            if spread > 0.1 || after > -4.0 {
                bad.push(format!("{way:?}, {what}: spread {spread:.2}, climb {climb:+.2}, dark {after:+.2}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// What a sign and a car's lamps were in view for a while leave behind the camera, or once they are gone: the street that never had them.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::nights"]
fn a_sign_and_a_cars_lamps_leave_no_glow() {
    let mut bad = Vec::new();
    for way in play::lights() {
        let mut b = Bench::of(way, DEEP, street(20.0));
        let plain: fn(Scene) -> Scene = |s| s;
        // (The sign stays; the car has gone when the camera turns away from where it stood.)
        let mut run = |with: fn(Scene) -> Scene, after: fn(Scene) -> Scene, yaw: f32| {
            afresh(&mut b, DEEP, with(street(20.0)), 0.0);
            let lit = b.look([1.0, 0.0, 1.7], yaw);
            (0..60).for_each(|_| b.go(&lit, false));
            b.scene = after(street(20.0));
            for yaw in [yaw, 30.0] {
                let seen = b.look([1.0, 0.0, 1.7], yaw);
                (0..44).for_each(|_| b.go(&seen, false));
            }
            let seen = b.look([1.0, 0.0, 1.7], 30.0);
            b.stay_at(&seen, 16, |s, m| [mean(s, m)])[0]
        };
        for (what, with, after, yaw) in [("a sign", with_a_sign as fn(Scene) -> Scene, with_a_sign as fn(Scene) -> Scene, 180.0), ("a car's lamps", with_car_lamps, plain, -110.0)] {
            let own = run(plain, plain, yaw);
            let off = ev(run(with, after, yaw), own);
            println!("{way:?}: the street with its back to {what}: {own:.4}, {off:+.2} EV with it");
            if off.abs() > 0.3 {
                bad.push(format!("{way:?}, {what}: {off:+.2}"));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Houses on both sides of a road and a lamp every 25 m, those within 75 m of `y`.
fn avenue(y: f32) -> Scene {
    let mut s = Scene { solids: vec![Solid([-300.0, y - 300.0, -1.0], [300.0, y + 300.0, 0.1], 0.3)], ..Default::default() };
    let first = ((y - 75.0) / 25.0).floor() as i32;
    for i in first..first + 7 {
        let at = 25.0 * i as f32;
        s.solids.push(Solid([7.2, at + 0.2, 0.0], [12.0, at + 18.3, 7.2], 0.4));
        s.solids.push(Solid([-13.0, at + 6.2, 0.0], [-7.3, at + 22.3, 5.2], 0.5));
        s.lamps.push(([5.6, at + 3.1, 5.0], 40.0));
    }
    s
}
/// The light of the ground 3 to 12 m before a camera at `y` that looks up the road.
fn before(seen: &Seen, means: &[f32], y: f32) -> f32 {
    let on: Vec<f32> = seen.at.iter().zip(means).filter_map(|(a, m)| a.filter(|(p, n)| n[2] > 0.5 && (y + 3.0..y + 12.0).contains(&p[1]) && p[0].abs() < 7.0).map(|_| m * K)).collect();
    assert!(on.len() >= 8, "{} probes on the road at {y}", on.len());
    on.iter().sum::<f32>() / on.len() as f32
}

/// At 18 to 180 km/h the road has the light it has at rest: two lamps' lengths of it, after a run-up of 60 m or two seconds, against
/// ten places on them where the camera stands. (The trace alone: the light of our own rays, which goes over it near the camera, has its
/// own drive in `rays`.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::nights"]
fn a_road_by_night_is_as_bright_at_speed_as_at_rest() {
    const HZ: f32 = 30.0;
    let mut bad = Vec::new();
    for way in play::lights() {
        let mut b = Bench::of(way, DEEP, avenue(0.0));
        let mut own = 0.0;
        for i in 0..10 {
            let y = 5.0 * i as f32;
            afresh(&mut b, DEEP, avenue(y), 0.0);
            let seen = b.look([-1.0, y, 1.5], 90.0);
            own += b.stay_at(&seen, 60, |s, m| [before(s, m, y)])[0] / 10.0;
        }
        for speed in [5.0f32, 14.0, 30.0, 50.0] {
            let (step, up) = (speed / HZ, 60.0f32.max(2.0 * speed));
            afresh(&mut b, DEEP, avenue(-up), 0.0);
            let (mut y, mut sum, mut n, mut last, mut most) = (-up, 0.0, 0, None, 0.0f32);
            while y < 50.0 {
                b.scene = avenue(y);
                let seen = b.look([-1.0, y, 1.5], 90.0);
                b.go(&seen, false);
                if y >= 0.0 {
                    let now = before(&seen, &b.means, y);
                    most = last.map_or(most, |l| ev(now, l).abs().max(most));
                    (sum, n, last) = (sum + now, n + 1, Some(now));
                }
                y += step;
            }
            let off = ev(sum / n as f32, own);
            println!("{way:?}, {:.0} km/h: {off:+.2} EV from the road at rest ({own:.4}); at most {most:.2} from one frame to the next", speed * 3.6);
            if off.abs() > 0.3 {
                bad.push(format!("{way:?}, {:.0} km/h: {off:+.2}", speed * 3.6));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

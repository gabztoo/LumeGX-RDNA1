//! The simple light in a room with windows in two opposite walls, the camera looking from one to the other and back, over
//! and over: the light of the room, of the windows' surroundings and of what lies outside must not grow with the looks.

use super::rooms::WINDOW;
use super::*;

const FAR_WINDOW: [V3; 4] = [[2.3, -3.88, 1.0], [4.4, -3.88, 1.0], [4.4, -3.88, 2.3], [2.3, -3.88, 2.3]];
/// The curtain before the far window: strips without a gap, by turns of these two lights by day.
const STRIP: f32 = 0.07;
const CLOTH: [f32; 2] = [1100.0, 250.0];

/// The house with the other wall opened too; with `cloth` a patterned curtain before that window, lit through.
fn through_house(cloth: bool) -> Scene {
    let mut s = house();
    // (The wall away from the street, that of the first room and that of the second.)
    let wall = s.solids.iter().position(|w| w.1[1] == -3.88 && w.0[1] < -3.88 && w.1[0] > 9.0).expect("the wall");
    let Solid(lo, hi, rho) = s.solids[wall];
    s.solids[wall] = Solid(lo, [2.3, hi[1], hi[2]], rho);
    s.solids.push(Solid([4.4, lo[1], lo[2]], hi, rho));
    s.solids.push(Solid([2.3, lo[1], 0.0], [4.4, hi[1], 1.0], rho));
    s.solids.push(Solid([2.3, lo[1], 2.3], [4.4, hi[1], hi[2]], rho));
    s.solids.push(Solid([-20.0, -14.0, 0.0], [30.0, -13.2, 4.2], 0.5));
    if cloth {
        for i in 0..32 {
            let x = 2.2 + STRIP * i as f32;
            s.glow.push((s.solids.len(), CLOTH[i % 2]));
            s.solids.push(Solid([x, -3.76, 0.9], [x + STRIP, -3.73, 2.4], 0.4));
        }
    }
    s
}

/// The title's exposure (stops) for a picture of the scene's light: a grey card's for the middle three fifths, and the start
/// house's curve.
pub(super) fn asked_for(mut lights: Vec<f32>) -> f32 {
    lights.sort_by(f32::total_cmp);
    let mid = &lights[lights.len() / 5..lights.len() * 4 / 5];
    let ev = (0.18 / (mid.iter().sum::<f32>() / mid.len() as f32).max(1e-6)).log2();
    let curve = [(-14.0, 2.0), (-9.51, 2.0), (-6.62, 0.98), (0.08, -1.04), (4.16, -2.27)];
    let k = curve.windows(2).position(|w| ev < w[1].0).unwrap_or(3);
    let ((a, b), (c, d)) = (curve[k], curve[k + 1]);
    ev + b + (d - b) * ((ev - a) / (c - a)).clamp(0.0, 1.0)
}

/// What a frame of `seen` shows: the mean light of the probes in the room, that of those within half a metre of a window,
/// that of those outside, the room's level, and the exposure it asks for.
fn shown(b: &Bench, seen: &Seen) -> [f32; 5] {
    let (mut room, mut by, mut out) = ((0.0, 0.0f32), (0.0, 0.0f32), (0.0, 0.0f32));
    for (at, l) in seen.at.iter().zip(&b.means) {
        let Some((p, _)) = at else { continue };
        let q = along(*p, at.unwrap().1, 0.02);
        let inside = b.scene.rooms.iter().any(|(lo, hi)| (0..3).all(|k| (lo[k]..hi[k]).contains(&q[k])));
        let near = p[0] > 1.8 && p[0] < 4.9 && p[2] > 0.5 && p[2] < 2.8 && (p[1] > 4.4 || p[1] < -3.2);
        let to = if !inside { &mut out } else if near { &mut by } else { &mut room };
        *to = (to.0 + l, to.1 + 1.0);
    }
    let of = |v: (f32, f32)| v.0 / v.1.max(1.0) * K;
    let level = b.card.read(&b.sky, 2048 + 16, 16);
    let level: Vec<f32> = level.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let picture = seen.lit.iter().step_by(7).map(|&(own, rho, probe, _)| own + rho * b.means[probe as usize] * K).collect();
    [of(room), of(by), of(out), 0.2126 * level[0] + 0.7152 * level[1] + 0.0722 * level[2], asked_for(picture)]
}

/// Where the camera stands: it sees the patch of sun on the floor before the street's window.
const STAND: V3 = [3.3, -1.5, 1.6];
const TURN: u32 = 12;
const LOOKS: usize = 16;
/// `looks` times to and fro, `dwell` frames at each window: what each window's last frame shows, and the exposure the eye has
/// come to there (0.65 of the way a second, 30 frames a second).
fn to_and_fro(cloth: bool, looks: usize, dwell: u32) -> Vec<[[f32; 6]; 2]> {
    let mut b = Bench::of(Way::Simple, 1.0, through_house(cloth));
    b.openings = vec![WINDOW, FAR_WINDOW];
    let ways: Vec<Seen> = (0..=TURN).map(|i| b.look(STAND, 90.0 - 180.0 * i as f32 / TURN as f32)).collect();
    let mut all = Vec::new();
    // The street's window as it is before the other one was ever in view.
    b.stay_at(&ways[0], 89, |_, _| [0.0; 1]);
    b.go(&ways[0], false);
    let now = shown(&b, &ways[0]);
    let mut eye = now[4];
    let first = [now[0], now[1], now[2], now[3], now[4], eye];
    println!("curtain {cloth}, the street's window before the other was seen: {first:.1?}");
    all.push([first, first]);
    for _ in 0..looks {
        let mut both = [[0.0; 6]; 2];
        for (side, end) in [(1, TURN as usize), (0, 0)] {
            let turn: Vec<usize> = if side == 0 { (1..TURN as usize).rev().collect() } else { (1..TURN as usize).collect() };
            for (i, s) in turn.into_iter().map(|i| &ways[i]).chain(std::iter::repeat_n(&ways[end], dwell as usize)).enumerate() {
                b.go(s, false);
                let now = shown(&b, s);
                eye += (now[4] - eye) * 0.65 / 30.0;
                both[side] = [now[0], now[1], now[2], now[3], now[4], eye];
                if all.len() == 1 && side == 0 && [TURN as usize - 1, TURN as usize + 6].contains(&i) {
                    println!("curtain {cloth}, back at the street's window, frame {}: {:.1?}", i + 2 - TURN as usize, both[0]);
                }
            }
        }
        all.push(both);
    }
    println!("curtain {cloth}, the ways {}", told(&b));
    all
}

/// What [`shown`] gives with the light followed ray by ray in place of ours (every fourth probe), but for the level.
fn should_show(b: &Bench, seen: &Seen) -> [f32; 5] {
    let probes: Vec<usize> = (0..seen.at.len()).filter(|i| i % 4 == 0 && seen.at[*i].is_some()).collect();
    let (scene, at) = (&b.scene, &seen.at);
    let lights: Vec<(usize, f32)> = std::thread::scope(|s| {
        let parts: Vec<_> = probes.chunks(probes.len().div_ceil(8)).map(|c| s.spawn(move || c.iter().map(|&i| (i, at[i].map_or(0.0, |(p, n)| scene.truth(p, n, 1.0)))).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    });
    let mut means = vec![f32::NAN; seen.at.len()];
    lights.iter().for_each(|&(i, l)| means[i] = l);
    let (mut room, mut n) = (0.0, 0.0f32);
    for &(i, l) in &lights {
        let (p, m) = seen.at[i].unwrap();
        let q = along(p, m, 0.02);
        let near = p[0] > 1.8 && p[0] < 4.9 && p[2] > 0.5 && p[2] < 2.8 && (p[1] > 4.4 || p[1] < -3.2);
        if !near && b.scene.rooms.iter().any(|(lo, hi)| (0..3).all(|k| (lo[k]..hi[k]).contains(&q[k]))) {
            (room, n) = (room + l, n + 1.0);
        }
    }
    let picture = seen.lit.iter().filter(|t| t.1 == 0.0 || !means[t.2 as usize].is_nan()).step_by(3).map(|&(own, rho, probe, _)| own + if rho > 0.0 { rho * means[probe as usize] * K } else { 0.0 }).collect();
    [room / n.max(1.0) * K, 0.0, 0.0, 0.0, asked_for(picture)]
}

/// The two views as they should be.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street"]
fn the_true_light_of_the_two_views() {
    for cloth in [true, false] {
        let b = Bench::of(Way::Simple, 1.0, through_house(cloth));
        for (what, yaw) in [("to the street", 90.0), ("to the back", -90.0), ("to the side", 0.0)] {
            println!("curtain {cloth}, {what}: should be {:.1?}", should_show(&b, &b.look(STAND, yaw)));
        }
    }
}

/// With one level for a room (`LARP_SIMPLE_ROOM`; without it the light is only printed) that level is the same towards a lit
/// curtain and away from it, within 1.3 times from the second look on, and looks from window to window and back leave the light
/// where the first few brought it: within a fifth from the second look to the last (a tenth with the curtain), and the eye within a fifth of a stop.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street"]
fn looks_from_window_to_window_do_not_add_up() {
    let (mut grown, mut apart) = (Vec::new(), Vec::new());
    for cloth in [true, false] {
        let looks = to_and_fro(cloth, LOOKS, 30);
        for (i, l) in looks.iter().enumerate() {
            println!("curtain {cloth}, look {i:2}: to the street {:.1?}, to the back {:.1?}", l[0], l[1]);
        }
        for side in 0..2 {
            let (a, z) = (looks[2][side], looks[LOOKS][side]);
            grown.push((cloth, side, [z[0] / a[0], z[1] / a[1]], z[5] - a[5]));
        }
        apart.extend(looks[2..].iter().map(|l| (l[0][3] / l[1][3]).max(l[1][3] / l[0][3])));
    }
    println!("from the second look to the last: {grown:.2?}");
    println!("the level of one view against the other's: {apart:.2?}");
    if super::super::room::own().is_none() {
        return;
    }
    assert!(apart.iter().all(|v| *v < 1.3), "{apart:.2?}");
    for (cloth, side, by, eye) in grown {
        assert!(by.iter().all(|v| if cloth { (0.9..1.1).contains(v) } else { (0.8..1.2).contains(v) }) && eye.abs() < 0.2, "curtain {cloth}, side {side}: {by:.2?}, the eye {eye:.2}");
    }
}

/// The house with a doorway from the room with the window to the one without.
pub(super) fn joined_house() -> Scene {
    let mut s = house();
    let wall = s.solids.iter().position(|w| w.0[0] == 6.2 && w.1[0] < 6.4).expect("the wall between the rooms");
    let Solid(lo, hi, rho) = s.solids[wall];
    s.solids[wall] = Solid(lo, [hi[0], -2.6, hi[2]], rho);
    s.solids.push(Solid([lo[0], -1.6, lo[2]], hi, rho));
    s.solids.push(Solid([lo[0], -2.6, 2.1], [hi[0], -1.6, hi[2]], rho));
    s
}
/// The room's level, and what each way the camera faced holds of it: as seen, and without our own light brought back to the whole.
fn told(b: &Bench) -> String {
    let w = b.card.read(&b.sky, 2048 + 256, 8 * 48);
    let at = |i: usize| f32::from_le_bytes(w[i * 4..i * 4 + 4].try_into().unwrap());
    let level = b.card.read(&b.sky, 2048 + 20, 4);
    let of: Vec<String> = (0..8).map(|k| k * 12).map(|k| format!("{:.2}/{:.2}", at(k + 1), at(k + 7) * 4.0)).collect();
    format!("{:.2} of {}", f32::from_le_bytes(level.try_into().unwrap()), of.join(" "))
}
/// The mean light of the probes on what is seen of the room without a window.
fn in_the_dark_room(seen: &Seen, lights: impl Fn(usize) -> Option<f32>) -> f32 {
    let of = |i: usize| seen.at[i].filter(|(p, _)| p[0] > 6.4 && p[0] < 10.35 && p[1] < 5.1).and_then(|_| lights(i));
    let on: Vec<f32> = (0..seen.at.len()).filter_map(of).collect();
    on.iter().sum::<f32>() / on.len().max(1) as f32 * K
}

/// From a room with the sun in it, looked at all round, through the doorway into a dark one, at a walk: a second after the
/// camera stands there the dark room has no more than 1.5 times the light it has when a cut leads there. And the first frame that
/// looks a way not looked before does not have the last room's level: it is no brighter than those after it, by a tenth.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street"]
fn a_dark_room_walked_into_is_not_lit_by_the_last() {
    const FROM: V3 = [4.6, -2.1, 1.6];
    const TO: V3 = [7.7, -2.1, 1.6];
    // (1.4 m a second, 30 frames.)
    const STEPS: u32 = 66;
    let start = |b: &mut Bench| {
        for yaw in [90.0, 135.0, 180.0, -90.0, -45.0, 0.0] {
            let seen = b.look(FROM, yaw);
            (0..30).for_each(|_| b.go(&seen, false));
        }
    };
    let dark = |b: &Bench, seen: &Seen| in_the_dark_room(seen, |i| Some(b.means[i]));
    let mut b = Bench::of(Way::Simple, 1.0, joined_house());
    b.openings = vec![WINDOW];
    start(&mut b);
    let mut on_the_way = Vec::new();
    for i in 1..=STEPS {
        let seen = b.look(along(FROM, std::array::from_fn(|k| TO[k] - FROM[k]), i as f32 / STEPS as f32), 0.0);
        b.go(&seen, false);
        if i % 11 == 0 {
            on_the_way.push(dark(&b, &seen));
            println!("after {i} steps the ways {}", told(&b));
        }
    }
    let (ahead, aside) = (b.look(TO, 0.0), b.look(TO, 60.0));
    let mut stay = |b: &mut Bench, seen: &Seen| [30, 60, 90].map(|n| ((0..n).for_each(|_| b.go(seen, false)), dark(b, seen)).1);
    let there = stay(&mut b, &ahead);
    let level = |b: &Bench| f32::from_le_bytes(b.card.read(&b.sky, 2048 + 20, 4).try_into().unwrap()) * K;
    let first: Vec<[f32; 2]> = (0..8).map(|_| (b.go(&aside, false), [level(&b), dark(&b, &aside)]).1).collect();
    let walked = [there, stay(&mut b, &aside)];
    println!("the first frames that look aside (the level, the light) {first:.3?}, at last {:.3?}", [level(&b), walked[1][2]]);
    println!("there the ways {}", told(&b));
    let mut c = Bench::of(Way::Simple, 1.0, joined_house());
    c.openings = vec![WINDOW];
    start(&mut c);
    c.go(&ahead, false);
    c.go(&ahead, true);
    let cut = [stay(&mut c, &ahead), stay(&mut c, &aside)];
    let truth = [&ahead, &aside].map(|s| in_the_dark_room(s, |i| (i % 8 == 0).then(|| s.at[i].map_or(0.0, |(p, n)| b.scene.truth(p, n, 1.0)))));
    println!("walking in {on_the_way:.2?}; there, after 1, 3 and 6 s, ahead and aside {walked:.2?}; by a cut {cut:.2?}; should be {truth:.2?}");
    for (w, c) in walked.iter().zip(&cut) {
        assert!(w[0] < 1.5 * c[2], "{walked:.2?} against {cut:.2?}");
    }
    let after = |k: usize| first[1..].iter().map(|f| f[k]).fold(0.0, f32::max);
    assert!((0..2).all(|k| first[0][k] < 1.1 * after(k)), "one bright frame: {first:.3?}");
}

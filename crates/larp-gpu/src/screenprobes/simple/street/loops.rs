//! Our own light comes back in the picture it is taken from: whether it climbs at rest, over ten seconds of each frame's picture lit by
//! the frame before's probes, against light traced to its end (which has its bounces too), and how long it stays once the lamps are out.

use super::skips::afresh;
use super::*;

const DEEP: f32 = 0.000_01;
/// A street by night with a man and a car in it, every surface with `rho` of the light where that is not 0; its lamps' light.
fn street(rho: f32, lamp: f32) -> Scene {
    let mut s = scene();
    s.figure = Some(s.solids.len());
    s.solids.push(Solid([-1.6, -2.2, 0.1], [-1.1, -1.9, 1.85], 0.25));
    s.solids.push(Solid([0.4, -4.4, 0.4], [2.2, -0.2, 1.5], 0.5));
    if rho > 0.0 {
        s.solids.iter_mut().for_each(|b| b.2 = rho);
    }
    s.lamp = Some(([-1.0, 6.5, 4.5], lamp));
    s
}
/// Fronts on both sides of a road far off, lamps between them; the same.
fn far_town(rho: f32, lamp: f32) -> Scene {
    let mut s = Scene { solids: vec![Solid([-3000.0, -3000.0, -1.0], [3000.0, 3000.0, 0.1], 0.3)], ..Default::default() };
    for i in 0..8 {
        let at = 25.0 * i as f32;
        s.solids.push(Solid([7.2, at + 0.2, 0.0], [12.0, at + 18.3, 7.2], 0.4));
        s.solids.push(Solid([-13.0, at + 6.2, 0.0], [-7.3, at + 22.3, 5.2], 0.5));
        s.lamps.push(([3.6, at + 3.1, 5.0], lamp));
    }
    if rho > 0.0 {
        s.solids.iter_mut().for_each(|b| b.2 = rho);
    }
    s
}
fn ev(a: f32, b: f32) -> f32 {
    assert!(a.is_finite() && b.is_finite(), "{a}, {b}");
    ((a + 1e-4) / (b + 1e-4)).log2()
}
fn mean_of(b: &Bench, on: &[usize]) -> f32 {
    on.iter().map(|&i| b.means[i] * K).sum::<f32>() / on.len() as f32
}
/// What the probes named should have: the light that arrives, alike from every way, as their means are.
fn should(b: &Bench, seen: &Seen, on: &[usize]) -> f32 {
    let few: Vec<usize> = on.iter().copied().step_by(on.len().div_ceil(48)).collect();
    let (scene, at) = (&b.scene, &seen.at);
    let sum: f32 = std::thread::scope(|s| {
        let parts: Vec<_> = few.chunks(few.len().div_ceil(12)).map(|c| s.spawn(move || c.iter().map(|&i| at[i].map_or(0.0, |(p, n)| super::fars::arrives(scene, p, n, DEEP))).sum::<f32>())).collect();
        parts.into_iter().map(|p| p.join().unwrap()).sum()
    });
    sum / few.len() as f32
}

/// At rest the light is within 0.3 EV of what is due at frames 10, 60 and 300 and does not climb by over 0.1 EV from the second second to the tenth, and a second after the lamps are out it is within 0.3
/// EV of the night without them. (`LARP_BENCH_WAY`: `now` or `simple` alone.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::loops"]
fn our_own_light_does_not_climb() {
    let asked = std::env::var("LARP_BENCH_WAY").unwrap_or_default();
    let mut bad = Vec::new();
    for way in [Way::Simple, Way::Now].into_iter().filter(|w| asked != if *w == Way::Now { "simple" } else { "now" }) {
        let mut b = Bench::of(way, DEEP, scene());
        for (what, of, eye, yaw, far) in [("a street", street as fn(f32, f32) -> Scene, AWAY.0, AWAY.1, 0.0f32), ("a town 30 m off and more", far_town, [0.0, -30.0, 6.0], 90.0, 30.0)] {
            for rho in [0.0f32, 0.3, 0.8] {
                afresh(&mut b, DEEP, of(rho, 20.0), 0.0);
                b.haze = 0.0;
                let seen = b.look(eye, yaw);
                let on: Vec<usize> = (0..seen.at.len()).filter(|&i| seen.at[i].is_some_and(|(p, _)| { let v = along(p, eye, -1.0); let d = dot(v, v).sqrt(); d >= far && d < far + 60.0 })).collect();
                let due = should(&b, &seen, &on);
                // (`LARP_BENCH_ROUND=1`: after a look all round, so that few ways end on what no camera has seen.)
                if std::env::var("LARP_BENCH_ROUND").is_ok_and(|v| v == "1") {
                    for turn in [90.0, 180.0, 270.0] {
                        let s = b.look(eye, yaw + turn);
                        (0..25).for_each(|_| b.go(&s, false));
                    }
                }
                let by: Vec<f32> = (0..300).map(|_| { b.go(&seen, false); mean_of(&b, &on) }).collect();
                b.scene = of(rho, 0.0);
                let dark = b.look(eye, yaw);
                let night = should(&b, &dark, &on);
                let after: Vec<f32> = (0..90).map(|_| { b.go(&dark, false); mean_of(&b, &on) }).collect();
                let (climb, left) = (ev(by[299], by[59]), after[1..30].last().map_or(0.0, |l| ev(*l, night)));
                println!(
                    "  {way:?}, {what}, surfaces {}: should be {due:.4}; EV from that at frames 5, 10, 60, 150, 300: {}; from 60 to 300 {climb:+.2}; lamps out, over the night's {night:.4} at frames 5, 15, 30, 60, 90: {}",
                    if rho > 0.0 { format!("{rho}") } else { "as they are".into() },
                    [5, 10, 60, 150, 300].map(|i: usize| format!("{:+.2}", ev(by[i - 1], due))).join(" "),
                    [5, 15, 30, 60, 90].map(|i: usize| format!("{:+.2}", ev(after[i - 1], night))).join(" ")
                );
                let level = [9, 59, 299].map(|i| ev(by[i], due));
                if climb.abs() > 0.1 || left.abs() > 0.3 || level.iter().any(|l| l.abs() > 0.3) {
                    bad.push(format!("{way:?}, {what}, {rho}: at frames 10, 60, 300 {level:+.2?}, climbs {climb:+.2}, a second in the dark {left:+.2}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

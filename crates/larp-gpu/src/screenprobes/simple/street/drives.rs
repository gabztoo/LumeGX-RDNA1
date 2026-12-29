//! By night after the day, on foot and then at the wheel: the camera behind a man and a car, a cut told late, and then a stand. Whether the light
//! of the view, of the man and of the car climbs in motion and falls when it stands, against light traced to its end, second by second.

use super::skips::afresh;
use super::*;

const DEEP: f32 = 0.000_01;
const HZ: usize = 30;
/// Seconds on foot, at 12 m/s, at 20 m/s and standing; with `LARP_BENCH_QUICK=1` less of each.
fn parts() -> [(f32, usize); 4] {
    if std::env::var("LARP_BENCH_QUICK").is_ok_and(|v| v == "1") { [(1.5, 3), (12.0, 8), (20.0, 8), (0.0, 6)] } else { [(1.5, 5), (12.0, 20), (20.0, 20), (0.0, 10)] }
}
/// A road between houses with a lamp every 25 m, what of it is within 75 m of `y`; a man and a car before the camera there.
fn road(y: f32) -> Scene {
    let mut s = Scene { solids: vec![Solid([-300.0, y - 300.0, -1.0], [300.0, y + 300.0, 0.1], 0.3)], ..Default::default() };
    let first = ((y - 75.0) / 25.0).floor() as i32;
    for i in first..first + 7 {
        let at = 25.0 * i as f32;
        s.solids.push(Solid([7.2, at + 0.2, 0.0], [12.0, at + 18.3, 7.2], 0.4));
        s.solids.push(Solid([-13.0, at + 6.2, 0.0], [-7.3, at + 22.3, 5.2], 0.5));
        s.lamps.push(([5.6, at + 3.1, 5.0], 40.0));
    }
    s.figure = Some(s.solids.len());
    s.solids.push(Solid([-2.9, y + 3.6, 0.1], [-2.4, y + 3.9, 1.85], 0.25));
    s.car = Some(s.solids.len());
    s.solids.push(Solid([-1.6, y + 5.0, 0.4], [0.2, y + 9.4, 1.5], 0.4));
    s
}
fn ev(a: f32, b: f32) -> f32 {
    assert!(a.is_finite() && b.is_finite(), "{a}, {b}");
    ((a + 1e-3) / (b + 1e-3)).log2()
}
/// The probes of the road and the houses within 40 m, of the man, of the car.
fn groups(s: &Scene, seen: &Seen, eye: V3) -> [Vec<usize>; 3] {
    let on = |i: Option<usize>, p: V3| { let Solid(lo, hi, _) = &s.solids[i.expect("it is there")]; (0..3).all(|k| (lo[k] - 0.02..hi[k] + 0.02).contains(&p[k])) };
    let mut all: [Vec<usize>; 3] = Default::default();
    for (i, at) in seen.at.iter().enumerate() {
        let Some((p, _)) = at else { continue };
        let v = along(*p, eye, -1.0);
        let g = if on(s.figure, *p) { 1 } else if on(s.car, *p) { 2 } else if dot(v, v) < 1600.0 { 0 } else { continue };
        all[g].push(i);
    }
    all
}
fn due(s: &Scene, seen: &Seen, on: &[usize]) -> f32 {
    let few: Vec<usize> = on.iter().copied().step_by(on.len().div_ceil(24).max(1)).collect();
    let at = &seen.at;
    let sum: f32 = std::thread::scope(|t| {
        let parts: Vec<_> = few.chunks(few.len().div_ceil(8).max(1)).map(|c| t.spawn(move || c.iter().map(|&i| at[i].map_or(0.0, |(p, n)| super::fars::arrives(s, p, n, DEEP))).sum::<f32>())).collect();
        parts.into_iter().map(|p| p.join().unwrap()).sum()
    });
    sum / few.len().max(1) as f32
}

/// Six seconds at 12 m/s by night over the place a kilometre from where the day was seen, at which the marks of the light kept were once the same
/// again: with the day before it the light is that without, in each frame from the first second on. (With `LARP_PROBE_KEPT_NIGHT=0` the normal
/// light drops nothing at the skipped hour, and it shows the marks alone.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::drives"]
fn the_day_does_not_light_a_place_far_from_it() {
    let mut b = Bench::of(Way::Now, 1.0, road(0.0));
    let mut run = |day: bool| {
        afresh(&mut b, if day { 1.0 } else { DEEP }, road(0.0), 0.0);
        let at = |y: f32| -> V3 { [-1.0, y, 1.9] };
        let seen = b.look(at(0.0), 90.0);
        (0..45).for_each(|_| b.go(&seen, false));
        b.day = DEEP;
        b.cube = cube(&b.card, DEEP, 0.0, false);
        (0..6 * HZ)
            .map(|i| {
                let y = 985.0 + 12.0 * i as f32 / HZ as f32;
                b.scene = road(y);
                let seen = b.look(at(y), 90.0);
                b.go(&seen, i == 1);
                groups(&b.scene, &seen, at(y)).map(|on| on.iter().map(|&p| b.means[p] * K).sum::<f32>() / on.len().max(1) as f32)
            })
            .collect::<Vec<[f32; 3]>>()
    };
    let (own, got) = (run(false), run(true));
    let off: Vec<[f32; 3]> = got.iter().zip(&own).map(|(g, o)| std::array::from_fn(|k| ev(g[k], o[k]))).collect();
    let most: Vec<String> = off.chunks(HZ).map(|s| [0, 1, 2].map(|k| format!("{:+.2}", s.iter().map(|o| o[k]).fold(0.0f32, |m, o| if o.abs() > m.abs() { o } else { m }))).join(" ")).collect();
    println!("the most the day adds in each second, EV: the view, the man, the car: {}", most.join(" | "));
    assert!(off[HZ..].iter().flatten().all(|o| o.abs() < 0.1), "the day is there again");
}

/// (`LARP_BENCH_WAY`: `now` or `simple` alone. `LARP_BENCH_DAY=0`: no day before it.)
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::drives"]
fn a_drive_by_night_does_not_climb() {
    let asked = std::env::var("LARP_BENCH_WAY").unwrap_or_default();
    let mut bad = Vec::new();
    for way in [Way::Now, Way::Simple].into_iter().filter(|w| asked != if *w == Way::Now { "simple" } else { "now" }) {
        let mut b = Bench::of(way, 1.0, road(0.0));
        let day = std::env::var("LARP_BENCH_DAY").map_or(true, |v| v != "0");
        afresh(&mut b, if day { 1.0 } else { DEEP }, road(0.0), 0.0);
        let at = |y: f32| -> V3 { [-1.0, y, 1.9] };
        let seen = b.look(at(0.0), 90.0);
        (0..45).for_each(|_| b.go(&seen, false));
        b.day = DEEP;
        b.cube = cube(&b.card, DEEP, 0.0, false);
        // (Another street of the same kind: he wakes up elsewhere.)
        let (mut y, mut frame) = (975.0f32, 0);
        println!("{way:?}: each second the light over what is due, EV: the view, the man, the car");
        let mut rows: Vec<(usize, [f32; 3])> = Vec::new();
        for (part, (speed, seconds)) in parts().into_iter().enumerate() {
            let mut row = Vec::new();
            for _ in 0..seconds {
                // (Over the whole second, for the lamps go by; what is due at four places of it.)
                let (mut got, mut want, mut n) = ([0.0f32; 3], [0.0f32; 3], [0usize; 3]);
                for i in 0..HZ {
                    y += speed / HZ as f32;
                    b.scene = road(y);
                    let seen = b.look(at(y), 90.0);
                    b.go(&seen, frame == 1);
                    frame += 1;
                    if i % 8 == 7 {
                        for (g, on) in groups(&b.scene, &seen, at(y)).iter().enumerate().filter(|(_, on)| !on.is_empty()) {
                            got[g] += on.iter().map(|&p| b.means[p] * K).sum::<f32>() / on.len() as f32;
                            want[g] += due(&b.scene, &seen, on);
                            n[g] += 1;
                        }
                    }
                }
                let off: [f32; 3] = std::array::from_fn(|g| ev(got[g] / n[g].max(1) as f32, want[g] / n[g].max(1) as f32));
                rows.push((part, off));
                row.push(format!("{:+.2} {:+.2} {:+.2}", off[0], off[1], off[2]));
            }
            println!("  {}: {}", if speed > 0.0 { format!("{speed} m/s") } else { "standing".into() }, row.join(" | "));
            use std::io::Write as _;
            let _ = std::io::stdout().flush();
        }
        for g in 0..3 {
            let of = |part: usize| { let all: Vec<f32> = rows.iter().filter(|r| r.0 == part).map(|r| r.1[g]).collect(); let n = all.len() / 2; (all[..n].iter().sum::<f32>() / n as f32, all[n..].iter().sum::<f32>() / (all.len() - n) as f32) };
            for part in [1, 2] {
                let (first, last) = of(part);
                if last - first > 0.1 || last.abs() > 0.3 {
                    bad.push(format!("{way:?}, {}, {} m/s: {first:+.2} in the first half, {last:+.2} in the second", ["the view", "the man", "the car"][g], parts()[part].0));
                }
            }
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

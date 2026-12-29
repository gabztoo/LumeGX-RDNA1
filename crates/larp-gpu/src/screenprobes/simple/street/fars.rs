//! The light of what is far off, past the reach of our rays: a road, fronts and water seen from a bright street, a town from the air,
//! what lies under a bridge; by day, at dusk and by night, at rest and in flight. Each against light traced to the end.

use super::skips::afresh;
use super::*;

/// By day, at dusk (the street's light half in) and by night.
const HOURS: [(&str, f32); 3] = [("day", 1.0), ("dusk", 0.006), ("night", 0.000_01)];
/// What is told from black by night (a thirtieth of a lit street's light).
const BLACK: f32 = 0.002;
fn ev(a: f32, b: f32) -> f32 {
    assert!(a.is_finite() && b.is_finite(), "{a}, {b}");
    ((a + BLACK) / (b + BLACK)).log2()
}

/// Ground to the horizon, and a street along y with a lamp every 25 m from `from` to `to`.
fn town(from: f32, to: f32) -> Scene {
    let mut s = Scene { solids: vec![Solid([-3000.0, -3000.0, -1.0], [3000.0, 3000.0, 0.1], 0.3)], ground: 1200.0, ..Default::default() };
    for i in (from / 25.0).ceil() as i32..(to / 25.0).ceil() as i32 {
        let at = 25.0 * i as f32;
        s.solids.push(Solid([7.2, at + 0.2, 0.0], [12.0, at + 18.3, 7.2], 0.4));
        s.solids.push(Solid([-13.0, at + 6.2, 0.0], [-7.3, at + 22.3, 5.2], 0.5));
        s.lamps.push(([5.6, at + 3.1, 5.0], 40.0));
    }
    s
}
fn with(mut s: Scene, more: &[Solid]) -> Scene {
    s.solids.extend_from_slice(more);
    s
}
/// The light that comes to a surface, the same from every way (as the probes' means are), followed for five bounces more.
pub(super) fn arrives(s: &Scene, p: V3, n: V3, day: f32) -> f32 {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut draw = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32
    };
    let rays = 3000;
    let mut sum = 0.0;
    for _ in 0..rays {
        let (mut o, mut n, mut part) = (along(p, n, 0.01), n, 1.0);
        for bounce in 0..6 {
            let (z, a) = (2.0 * draw() - 1.0, draw() * std::f32::consts::TAU);
            let r = (1.0 - z * z).max(0.0).sqrt();
            let mut d = [r * a.cos(), r * a.sin(), z];
            if dot(d, n) < 0.0 {
                d = d.map(|v| -v);
            }
            if bounce > 0 {
                part *= 2.0 * dot(d, n);
            }
            let Some((t, m, rho, i)) = hit(&s.solids, o, d) else {
                sum += part * sky_at(d, day, s.ground, s.overcast);
                break;
            };
            let at = along(o, d, t);
            sum += part * (rho * s.direct(at, m, day) + s.glows(i));
            part *= rho;
            (o, n) = (along(at, m, 0.01), m);
        }
    }
    sum / rays as f32
}
/// The way asked for in LARP_BENCH_WAY (`simple`; else the normal light).
fn way() -> Way {
    if std::env::var("LARP_BENCH_WAY").is_ok_and(|v| v == "simple") { Way::Simple } else { Way::Now }
}
type Where = fn(V3, V3) -> bool;
fn chosen(seen: &Seen, on: Where) -> Vec<usize> {
    let all: Vec<usize> = (0..seen.at.len()).filter(|&i| seen.at[i].is_some_and(|(p, n)| on(p, n))).collect();
    assert!(all.len() >= 2, "{} probes there", all.len());
    all
}
fn given(b: &Bench, of: &[usize]) -> f32 {
    of.iter().map(|&i| b.means[i] * K).sum::<f32>() / of.len() as f32
}
/// The reference at up to sixteen of the probes, and what they were given.
fn against(b: &Bench, seen: &Seen, of: &[usize]) -> (f32, f32) {
    let few: Vec<usize> = of.iter().copied().step_by(of.len().div_ceil(16)).collect();
    let (s, day) = (&b.scene, b.day);
    let sum: f32 = std::thread::scope(|t| {
        let all: Vec<_> = few.iter().map(|&i| seen.at[i].expect("a surface")).map(|(p, n)| t.spawn(move || arrives(s, p, n, day))).collect();
        all.into_iter().map(|a| a.join().unwrap()).sum()
    });
    (given(b, &few), sum / few.len() as f32)
}

struct Case {
    what: &'static str,
    scene: Scene,
    eye: V3,
    down: f32,
    on: Where,
}
fn up(n: V3) -> bool {
    n[2] > 0.5
}
fn cases() -> Vec<Case> {
    let here = || town(-50.0, 40.0);
    let front = |y: f32, w: f32, h: f32| Solid([-w, y, 0.0], [w, y + 10.0, h], 0.4);
    let road: Where = |p, n| up(n) && p[0].abs() < 7.0 && (50.0..80.0).contains(&p[1]);
    let case = |what, scene, eye, down, on| Case { what, scene, eye, down, on };
    vec![
        case("dark ground 50 to 80 m from a bright street", here(), [-1.0, 0.0, 6.0], 4.0, road),
        case("a dark front at 200 m", with(here(), &[front(200.0, 30.0, 40.0)]), [-1.0, 0.0, 6.0], 0.0, |p, n| n[1] < -0.5 && p[1] > 150.0),
        case("a dark front at 1,000 m", with(here(), &[front(1000.0, 90.0, 120.0)]), [-1.0, 0.0, 6.0], 0.0, |p, n| n[1] < -0.5 && p[1] > 900.0),
        case("the same street 50 to 80 m on", town(-75.0, 200.0), [-1.0, 0.0, 6.0], 4.0, road),
        case("water 60 to 200 m from a bright street", { let mut s = here(); s.solids[0].1[1] = 40.0; s.solids.push(Solid([-3000.0, 40.0, -9.0], [3000.0, 3000.0, -1.0], 0.04)); s }, [-1.0, 0.0, 6.0], 4.0, |p, n| up(n) && (60.0..200.0).contains(&p[1])),
        case("under a bridge at 60 m", with(here(), &[Solid([-60.0, 55.0, 5.0], [60.0, 85.0, 6.2], 0.35)]), [-1.0, 0.0, 4.5], 3.0, |p, n| up(n) && p[2] < 1.0 && p[0].abs() < 20.0 && (57.0..83.0).contains(&p[1])),
        case("a street from 300 m up", town(-175.0, 175.0), [-1.0, 0.0, 300.0], 90.0, |p, n| up(n) && p[0].abs() < 7.0 && p[1].abs() < 120.0),
        case("a street from 60 m up", town(-100.0, 125.0), [-1.0, -20.0, 60.0], 60.0, |p, n| up(n) && p[0].abs() < 7.0 && p[1].abs() < 60.0),
        case("a street from 20 m up", town(-75.0, 100.0), [-1.0, -10.0, 20.0], 50.0, |p, n| up(n) && p[0].abs() < 7.0 && p[1].abs() < 40.0),
    ]
}

/// At rest what is far off has the light traced to the end, within 0.3 EV, and keeps it within 0.1.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::fars"]
fn what_is_far_off_has_its_own_light() {
    let mut bad = Vec::new();
    let mut b = Bench::of(way(), 1.0, scene());
    let only = std::env::var("LARP_BENCH_HOUR").unwrap_or_default();
    for (hour, day) in HOURS.into_iter().filter(|h| only.is_empty() || h.0 == only) {
        for c in cases() {
            afresh(&mut b, day, c.scene, 0.0);
            // (A clear night: what is far off is its own, not the haze before it.)
            b.haze = 0.0;
            let seen = b.look_down(c.eye, 90.0, c.down);
            let on = chosen(&seen, c.on);
            (0..40).for_each(|_| b.go(&seen, false));
            let by: Vec<f32> = (0..16).map(|_| { b.go(&seen, false); given(&b, &on) }).collect();
            let (least, most) = by.iter().fold((f32::MAX, 0.0f32), |(a, z), l| (a.min(*l), z.max(*l)));
            let (got, real) = against(&b, &seen, &on);
            let (off, moves) = (ev(got, real), ev(most, least));
            println!("  {hour}, {}: {got:.4} for {real:.4}: {off:+.2} EV; moves {moves:.2} ({} probes)", c.what, on.len());
            if off.abs() > 0.3 || moves > 0.1 {
                bad.push(format!("{hour}, {}: {off:+.2}, moves {moves:.2}", c.what));
            }
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

/// In flight and coming down the light of a stretch of the street is as at rest: no step over 0.1 EV from one frame to the next, and at the
/// end within 0.3 of the light traced to the end.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::fars"]
fn in_flight_the_ground_keeps_its_light() {
    const HZ: f32 = 30.0;
    let street = || town(-100.0, 175.0);
    // (From where, how fast each way, how far below the level, for how many frames; the stretch of road looked at.)
    let ways: [(&str, V3, V3, f32, u32, Where); 6] = [
        ("50 m/s at 60 m", [-1.0, -90.0, 60.0], [0.0, 50.0, 0.0], 45.0, 36, |p, n| up(n) && p[0].abs() < 7.0 && (20.0..50.0).contains(&p[1])),
        ("100 m/s at 40 m", [-1.0, -140.0, 40.0], [0.0, 100.0, 0.0], 25.0, 40, |p, n| up(n) && p[0].abs() < 7.0 && (20.0..50.0).contains(&p[1])),
        ("down at 40 m/s from 60 m", [-1.0, 0.0, 60.0], [0.0, 0.0, -40.0], 75.0, 36, |p, n| up(n) && p[0].abs() < 7.0 && (1.0..8.0).contains(&p[1])),
        ("the last 12 m down at 10 m/s", [-1.0, 0.0, 12.0], [0.0, 0.0, -10.0], 45.0, 26, |p, n| up(n) && p[0].abs() < 7.0 && (5.0..8.0).contains(&p[1])),
        ("30 m/s in the street", [-1.0, 0.0, 1.7], [0.0, 30.0, 0.0], 8.0, 32, |p, n| up(n) && p[0].abs() < 7.0 && (36.0..90.0).contains(&p[1])),
        ("1.5 m/s in the street", [-1.0, 20.0, 1.7], [0.0, 1.5, 0.0], 8.0, 60, |p, n| up(n) && p[0].abs() < 7.0 && (38.0..46.0).contains(&p[1])),
    ];
    let mut bad = Vec::new();
    let mut b = Bench::of(way(), 1.0, scene());
    let only = std::env::var("LARP_BENCH_HOUR").unwrap_or_default();
    for (hour, day) in HOURS.into_iter().filter(|h| only.is_empty() || h.0 == only) {
        for (what, from, by, down, frames, on) in ways {
            if std::env::var("LARP_BENCH_ONLY").is_ok_and(|v| !what.contains(&v)) {
                continue;
            }
            afresh(&mut b, day, street(), 0.0);
            b.haze = 0.0;
            let (mut last, mut worst, mut row, mut end) = (Vec::<(V3, f32)>::new(), (0.0f32, 0), Vec::new(), 0.0);
            let still = b.look_down(from, 90.0, down);
            (0..30).for_each(|_| b.go(&still, false));
            for i in 1..=frames {
                let seen = b.look_down(along(from, by, i as f32 / HZ), 90.0, down);
                b.go(&seen, false);
                let of = chosen(&seen, on);
                let now = given(&b, &of);
                // (Each probe against the nearest one of the frame before: the same ground, though the probes move over it.)
                let these: Vec<(V3, f32)> = of.iter().map(|&k| (seen.at[k].expect("a surface").0, b.means[k] * K)).collect();
                let (mut pair, mut n) = ([0.0; 2], 0);
                for (p, l) in &these {
                    let away = |q: &V3| { let v = along(*p, *q, -1.0); dot(v, v) };
                    if let Some(near) = last.iter().min_by(|a, c| away(&a.0).total_cmp(&away(&c.0))).filter(|a| away(&a.0) < 4.0) {
                        (pair, n) = ([pair[0] + l, pair[1] + near.1], n + 1);
                    }
                }
                if n >= 4 {
                    let step = ev(pair[0] / n as f32, pair[1] / n as f32).abs();
                    if step > worst.0 { worst = (step, i); }
                }
                last = these;
                if i % 6 == 0 { row.push(format!("{now:.3}")); }
                if i == frames {
                    let (got, real) = against(&b, &seen, &of);
                    end = ev(got, real);
                    row.push(format!("for {real:.3}"));
                }
            }
            println!("  {hour}, {what}: {}; at the end {end:+.2} EV, at most {:.2} in one frame (the {}th)", row.join(" "), worst.0, worst.1);
            if end.abs() > 0.3 || worst.0 > 0.1 {
                bad.push(format!("{hour}, {what}: {end:+.2}, a step of {:.2}", worst.0));
            }
        }
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}

/// What the trace takes with the light of the distance and without, on the street and from the air. Prints, checks nothing.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::fars"]
fn what_the_distance_costs() {
    let texts = [false, true].map(|far| source_with(true, false, &NOW.into_iter().chain(far.then_some(street::FAR_LIGHT)).collect::<Vec<_>>()));
    for (hour, day) in [HOURS[0], HOURS[2]] {
        for (what, eye, down) in [("in the street", [-1.0, 0.0, 1.7], 8.0), ("from 60 m up", [-1.0, -20.0, 60.0], 45.0)] {
            let mut b = Bench::of(Way::Now, day, town(-100.0, 125.0));
            let mut seen = b.look_down(eye, 90.0, down);
            (0..12).for_each(|_| b.go(&seen, false));
            seen.records = seen.records.repeat(4);
            (b.sets, b.repeat) = (4, 40);
            let mut traces = texts.each_ref().map(|t| Some(traced::Traced::new(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, t).expect("the trace")));
            b.passes.retain(|p| p.1 == TRACED);
            let mut took = [Vec::new(), Vec::new()];
            for round in 0..9 {
                for i in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    b.traced = traces[i].take();
                    b.go(&seen, false);
                    traces[i] = b.traced.take();
                    took[i].push(b.took);
                }
            }
            let [without, with] = took.map(|mut t| { t.sort_by(f64::total_cmp); t[4] });
            println!("  {hour}, {what}: {} probes, {without:.3} ms without, {with:.3} with", PROBES * 4);
        }
    }
}

/// The simple light whole (grid, light kept, air, probes) without the light of the distance and with it. Prints, checks nothing.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::fars"]
fn what_the_distance_costs_the_simple_light() {
    for (hour, day) in HOURS {
        for (what, eye, down) in [("in the street", [-1.0, 0.0, 1.7], 8.0), ("over it", [-1.0, 0.0, 6.0], 4.0), ("from 60 m up", [-1.0, -20.0, 60.0], 45.0)] {
            let mut both = [false, true].map(|far| {
                FAR.set(Some(far));
                let mut b = Bench::of(Way::Simple, day, town(-100.0, 125.0));
                let mut seen = b.look_down(eye, 90.0, down);
                (0..12).for_each(|_| b.go(&seen, false));
                seen.records = seen.records.repeat(4);
                (b.sets, b.repeat) = (4, 40);
                (b, seen, Vec::new())
            });
            FAR.set(None);
            for round in 0..9 {
                for i in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                    let (b, seen, took) = &mut both[i];
                    b.go(seen, false);
                    took.push(b.took);
                }
            }
            let [without, with] = both.map(|(_, _, mut t)| { t.sort_by(f64::total_cmp); t[4] });
            println!("  {hour}, {what}: {} probes, {without:.3} ms without, {with:.3} with", PROBES * 4);
        }
    }
}

/// With it the trace and the street's levels are other programs, and nothing else is; all of them compile.
#[test]
fn the_distance_changes_the_trace_alone() {
    let code = |text: &str, entry| crate::host::compile(text, entry, s!("cs_5_1")).unwrap_or_else(|e| panic!("{e}"));
    for more in [&[][..], &["STREET_LIGHT"], &["STREET_LIGHT", "CAR_SHADE", "OCC_OWN"]] {
        let of = |far: bool| source_with(true, false, &[&["WORLD_CACHE", "KEPT_LIGHT"][..], more, if far { &[street::FAR_LIGHT][..] } else { &[] }].concat());
        let (off, on) = (of(false), of(true));
        assert!(code(&off, s!("trace")) != code(&on, s!("trace")));
        for entry in [s!("filter"), s!("place"), s!("kept_air"), s!("sky_mean")] {
            assert!(code(&off, entry) == code(&on, entry), "a program that does not change changed");
        }
    }
}

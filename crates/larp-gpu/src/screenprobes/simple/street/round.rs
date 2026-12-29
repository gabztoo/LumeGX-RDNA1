//! Every probe's own rays the whole way as in play (`play.rs`), with nothing set by hand: whether our own fill of the world probes runs outdoors by
//! day and by night, from which frame on, and what light the street has by it; and whether what comes into view in a turn has its light at once.
//! With `LARP_SWRT_EVERY=16`.

use super::rooms::{LAMP, NIGHT, WINDOW, day_house, lamp_house};
use super::*;

fn ev(a: f32, b: f32) -> f32 {
    (a.max(1e-9) / b.max(1e-9)).log2()
}
/// A street with a lamp over it by night.
fn lamp_street() -> Scene {
    Scene { lamps: vec![([-1.0, 4.0, 4.5], 2000.0)], ..scene() }
}
/// What stands: places a probe can lie on, by half metre and the side they face, with the mean light of the probes there.
type Spot = [i32; 4];
fn spots(seen: &Seen, means: &[f32]) -> std::collections::BTreeMap<Spot, (f32, u32)> {
    let mut all = std::collections::BTreeMap::<Spot, (f32, u32)>::new();
    for (a, m) in seen.at.iter().zip(means) {
        let Some((p, n)) = a else { continue };
        let side = (0..3).max_by(|a, b| n[*a].abs().total_cmp(&n[*b].abs())).expect("three");
        let at = all.entry([(p[0] * 2.0).floor() as i32, (p[1] * 2.0).floor() as i32, (p[2] * 2.0).floor() as i32, side as i32 * 2 + i32::from(n[side] > 0.0)]).or_default();
        (at.0, at.1) = (at.0 + m, at.1 + 1);
    }
    all.values_mut().for_each(|v| v.0 /= v.1 as f32);
    all
}

/// From the first frame on, a cut to another place and an hour put on: world probes outdoors are filled by our own passes, by day as by night, and
/// answer rays. Beside each frame how far the ground's light is from what falls there.
#[test]
#[ignore = "needs a D3D12 device: LARP_SWRT_EVERY=16 cargo test --release -p larp-gpu --lib -- --ignored simple::street::round"]
fn outdoors_our_fill_runs() {
    if !play::asked() {
        eprintln!("without LARP_SWRT_EVERY; skipped");
        return;
    }
    let mut faults = Vec::new();
    for (what, days) in [("day", [1.0, 1.0]), ("night", [NIGHT, NIGHT]), ("day, then night", [1.0, NIGHT]), ("night, then day", [NIGHT, 1.0])] {
        let mut b = Bench::of(Way::Now, days[0], lamp_street());
        for (turn, day) in days.into_iter().enumerate() {
            if day != b.day {
                (b.day, b.cube) = (day, cube(&b.card, day, b.scene.ground, b.scene.overcast));
            }
            let (eye, yaw) = if turn == 0 { FACING } else { AWAY };
            let seen = b.look(eye, yaw);
            let ground: Vec<usize> = (0..PROBES as usize).filter(|&i| seen.at[i].is_some_and(|(p, n)| n[2] > 0.5 && dot(along(p, eye, -1.0), along(p, eye, -1.0)) < 144.0)).step_by(7).collect();
            let true_: Vec<f32> = ground.iter().map(|&i| seen.at[i].map(|(p, n)| b.scene.truth(p, n, day)).expect("there")).collect();
            let off = |m: &[f32]| ev(ground.iter().map(|&i| m[i]).sum::<f32>(), true_.iter().sum::<f32>());
            let mut said = Vec::new();
            let (mut first, mut answered) = (None, 0);
            for f in 0..60 {
                b.go(&seen, f == 1 || (f == 0 && turn == 0));
                let e = b.every.as_ref().expect("asked for");
                if e.filled[3] > 0 && first.is_none() {
                    first = Some(f);
                }
                answered = e.ends[1];
                if [0, 1, 2, 3, 4, 6, 9, 14, 20, 30, 45, 59].contains(&f) {
                    said.push(format!("{f}: {:?} {:?} {:+.2}", e.filled, e.ends, off(&b.means)));
                }
            }
            let last = off(&b.means);
            println!("{what}, {}: frame: [listed, walked, in rooms, outdoors, in walls] [met, by a world probe, by the picture, by none] stops from the truth\n  {}", ["from nothing", "after the cut"][turn], said.join("\n  "));
            for (bad, why) in [(first.is_none(), "no world probe is filled outdoors"), (answered == 0, "none answers a ray"), (last.abs() > 0.5, "level")] {
                if bad {
                    faults.push(format!("{what}, {turn}: {why}"));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{faults:?}");
}

/// A quarter turn in half a second, three seconds still, and back: every half metre of wall and floor has in the first frame it is seen the light
/// it has at rest. By how long it has been in view since, the mean of what it is off, and what nine in ten stay within.
#[test]
#[ignore = "needs a D3D12 device: LARP_SWRT_EVERY=16 cargo test --release -p larp-gpu --lib -- --ignored simple::street::round"]
fn a_turn_in_a_room_changes_no_light() {
    if !play::asked() {
        eprintln!("without LARP_SWRT_EVERY; skipped");
        return;
    }
    let mut faults = Vec::new();
    for (what, day, scene, eye, from) in [
        ("a room with a window, day", 1.0, day_house as fn() -> Scene, [3.2, 0.6, 1.6], 20.0),
        ("a lamp in it, night", NIGHT, || lamp_house(LAMP), [3.2, 0.6, 1.6], 20.0),
    ] {
        let mut b = Bench::of(Way::Now, day, scene());
        b.openings = vec![WINDOW];
        let to = from + 90.0;
        let ways: Vec<f32> = std::iter::repeat_n(from, 90)
            .chain((1..=15).map(|i| from + 6.0 * i as f32))
            .chain(std::iter::repeat_n(to, 90))
            .chain((1..=15).map(|i| to - 6.0 * i as f32))
            .chain(std::iter::repeat_n(from, 90))
            .collect();
        let mut looks = std::collections::BTreeMap::new();
        let mut frames = Vec::new();
        for (f, yaw) in ways.iter().enumerate() {
            let seen = looks.entry((yaw * 10.0) as i32).or_insert_with(|| b.look(eye, *yaw));
            b.go(seen, f == 0);
            let e = b.every.as_ref().expect("asked for");
            frames.push((spots(seen, &b.means), e.filled, e.ends));
        }
        // What each has at rest: the last second of each of the three.
        let mut rest = std::collections::BTreeMap::<Spot, (f32, u32)>::new();
        for f in (60..90).chain(165..195).chain(270..300) {
            for (k, v) in &frames[f].0 {
                let r = rest.entry(*k).or_default();
                (r.0, r.1) = (r.0 + v.0, r.1 + 1);
            }
        }
        let since = [0usize, 1, 3, 8, 16, 40, 90];
        let name = |k: usize| if k + 1 < since.len() { format!("{} to {}", since[k], since[k + 1] - 1) } else { format!("{} on", since[k]) };
        println!("{what}: frames in view, spots, mean stops off, mean size, nine in ten within");
        for (part, range) in [("from nothing", 0..90), ("the turn there", 90..195), ("the turn back", 195..300)] {
            let mut came = std::collections::BTreeMap::<Spot, (usize, usize)>::new();
            let mut off = vec![Vec::new(); since.len()];
            // (What was in view before the turn is not new: only what comes in.)
            let had: std::collections::BTreeSet<Spot> = if range.start == 0 { Default::default() } else { frames[range.start - 1].0.keys().copied().collect() };
            for f in range.clone() {
                for (k, v) in frames[f].0.iter().filter(|(k, v)| v.1 >= 2 && !had.contains(*k)) {
                    let c = came.entry(*k).or_insert((f, f));
                    if f - c.1 > 1 {
                        c.0 = f;
                    }
                    c.1 = f;
                    let Some(r) = rest.get(k).filter(|r| r.1 >= 20) else { continue };
                    let age = f - c.0;
                    off[since.iter().rposition(|s| *s <= age).expect("0")].push(ev(v.0, r.0 / r.1 as f32));
                }
            }
            for (k, mut o) in off.into_iter().enumerate().filter(|o| !o.1.is_empty()) {
                let n = o.len() as f32;
                let mean = o.iter().sum::<f32>() / n;
                let size = o.iter().map(|v| v.abs()).sum::<f32>() / n;
                o.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
                println!("  {part}, {}: {} {mean:+.3} {size:.3} {:.3}", name(k), o.len(), o[o.len() * 9 / 10].abs());
                if range.start != 0 && mean.abs() > 0.1 {
                    faults.push(format!("{what}, {part}, {}: {mean:+.2}", name(k)));
                }
            }
        }
        for f in [0, 1, 2, 3, 5, 10, 89, 90, 95, 100, 104, 106, 110, 120, 194, 200, 209, 299] {
            println!("  frame {f}: {:?} {:?}", frames[f].1, frames[f].2);
        }
    }
    assert!(faults.is_empty(), "{faults:?}");
}

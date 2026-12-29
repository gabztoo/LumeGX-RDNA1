//! Outside by day: the ground of streets, yards and covered ways, from the first frames after a load on, with the simple light and with the
//! traced one, against the light followed ray by ray. What is open is brighter, what has a roof stays dark, whatever the camera has seen of it.

use super::rooms::{Box3, mean_at};
use super::*;

const GROUND: Solid = Solid([-300.0, -300.0, -1.0], [300.0, 300.0, 0.1], 0.3);
fn between(walls: &[(V3, V3)]) -> Scene {
    Scene { solids: std::iter::once(GROUND).chain(walls.iter().map(|&(lo, hi)| Solid(lo, hi, 0.45))).collect(), ..Default::default() }
}
/// Houses along x on both sides, so far apart and so high.
pub(super) fn street(wide: f32, high: f32) -> Scene {
    between(&[([-60.0, 0.5 * wide, 0.0], [60.0, 0.5 * wide + 10.0, high]), ([-60.0, -0.5 * wide - 10.0, 0.0], [60.0, -0.5 * wide, high])])
}
fn yard() -> Scene {
    between(&[([-8.0, 7.0, 0.0], [8.0, 9.0, 10.0]), ([-8.0, -9.0, 0.0], [8.0, -7.0, 10.0]), ([7.0, -7.0, 0.0], [9.0, 7.0, 10.0]), ([-9.0, -7.0, 0.0], [-7.0, 7.0, 10.0])])
}
/// Crowns of 3 m every 5 m over the whole place, on trunks.
fn trees() -> Scene {
    let mut s = between(&[]);
    for i in -4..=4 {
        for j in -3..=3 {
            let (x, y) = (5.0 * i as f32 + 1.0, 5.0 * j as f32 + 1.0);
            s.solids.push(Solid([x - 1.5, y - 1.5, 4.0], [x + 1.5, y + 1.5, 6.0], 0.15));
            s.solids.push(Solid([x - 0.15, y - 0.15, 0.0], [x + 0.15, y + 0.15, 4.0], 0.2));
        }
    }
    s
}
/// A roof of 5 m along a house, the other side open to the street.
fn walkway() -> Scene {
    between(&[([-30.0, 2.5, 0.0], [30.0, 9.0, 8.0]), ([-30.0, -2.5, 3.0], [30.0, 2.5, 3.3])])
}
/// The same with a wall on both sides, open at its ends 15 m away.
fn passage() -> Scene {
    between(&[([-15.0, 2.0, 0.0], [15.0, 9.0, 8.0]), ([-15.0, -9.0, 0.0], [15.0, -2.0, 8.0]), ([-15.0, -2.0, 3.0], [15.0, 2.0, 3.3])])
}

/// Each place from a load on, looking one way, then the other and back; the traced light in play is only printed.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::daylight"]
fn the_ground_outside_has_its_daylight() {
    const EYE: V3 = [0.0, 0.0, 1.7];
    let ahead: Box3 = ([3.0, -1.5, 0.0], [8.0, 1.5, 0.2], [0.0, 0.0, 1.0]);
    let behind: Box3 = ([-8.0, -1.5, 0.0], [-3.0, 1.5, 0.2], [0.0, 0.0, 1.0]);
    let places: [(&str, fn() -> Scene, bool); 7] = [
        ("open land", || between(&[]), false),
        ("a wide street", || street(20.0, 9.0), false),
        ("a narrow street", || street(6.0, 9.0), false),
        ("a yard", yard, false),
        ("under trees", trees, false),
        ("a covered walk", walkway, true),
        ("a passage", passage, true),
    ];
    let mut faults = Vec::new();
    for (what, scene, roof) in places {
        for overcast in [false, true] {
            if std::env::var("LARP_BENCH_CASE").is_ok_and(|w| !w.split(',').any(|w| what.contains(w))) {
                continue;
            }
            for way in [Way::Simple, Way::Now] {
                let mut b = Bench::of(way, 1.0, Scene { overcast, ..scene() });
                let should = |b: &Bench, (lo, hi, n): Box3| -> f32 {
                    let at = |i: usize| [lo[0] + (hi[0] - lo[0]) * (0.125 + 0.25 * i as f32), if i % 2 == 0 { -0.7 } else { 0.7 }, 0.1];
                    (0..4).map(|i| b.scene.truth(at(i), n, 1.0) / 4.0).sum()
                };
                let true_ = [should(&b, ahead), should(&b, behind)];
                let (to, back) = (b.look(EYE, 0.0), b.look(EYE, 180.0));
                let share = |b: &Bench, s: &Seen, k: usize| (mean_at(s, &b.means, [ahead, behind][k]).max(1e-6) / true_[k]).log2();
                let mut rows = Vec::new();
                let mut run = |b: &mut Bench, s: &Seen, k: usize, frames: usize| {
                    let all: Vec<f32> = (0..frames).map(|i| (b.go(s, rows.is_empty() && i == 1), share(b, s, k)).1).collect();
                    let end = all[frames - 16..].iter().sum::<f32>() / 16.0;
                    rows.push([all[2], all[14], end]);
                };
                run(&mut b, &to, 0, 60);
                run(&mut b, &back, 1, 60);
                run(&mut b, &to, 0, 40);
                println!("{what}, {}, {way:?}: should be {true_:.2?}; stops from it, the 3rd frame, the 15th and settled, after a load {:+.2?}, turned round {:+.2?}, back {:+.2?}", if overcast { "clouds" } else { "clear" }, rows[0], rows[1], rows[2]);
                if way == Way::Simple {
                    let (least, most) = (if roof { -2.0 } else { -1.0 }, if roof { 0.7 } else { 0.35 });
                    let all: Vec<f32> = rows.iter().flatten().copied().collect();
                    if all.iter().any(|v| !(least..most).contains(v)) || (rows[0][2] - rows[2][2]).abs() > 0.3 {
                        faults.push(format!("{what}, overcast {overcast}: {rows:+.2?}"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

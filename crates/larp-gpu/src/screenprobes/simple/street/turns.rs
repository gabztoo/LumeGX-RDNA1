//! What a turn in a room brings into view, as the title's resolve and our history fill behind it (`histfill`) show it: with the
//! fill in rooms and without it, against the light each place settles to.

use super::normal::{VIEWS, curtained};
use super::rooms::{LAMP, NIGHT, lamp_house};
use super::*;

/// A tile of the picture as the resolve holds it: its place, the way it faces, its depth, its light and how long it has it.
#[derive(Clone, Copy)]
struct Held {
    p: V3,
    n: V3,
    z: f32,
    light: f32,
    count: u32,
}
/// The most of a history the title counts, and by how much a neighbour's must be longer for the fill (`histfill`).
const MOST: u32 = 15;
const GAP: u32 = 3;

/// The resolve over the frame before's tiles: a place it held goes on with its light, any other starts with its own.
fn resolved(before: &[Option<Held>], seen: &Seen, eye: V3, means: &[f32]) -> Vec<Option<Held>> {
    let from = |p: V3, q: V3| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt();
    seen.at
        .iter()
        .zip(means)
        .map(|(at, &now)| {
            let (p, n) = (*at)?;
            let z = from(p, eye);
            let old = before.iter().flatten().filter(|h| dot(h.n, n) > 0.9).map(|h| (from(h.p, p), h)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|o| o.0 < 0.03 * z);
            let (light, count) = old.map_or((now, 1), |(_, h)| {
                let count = (h.count + 1).min(MOST);
                (h.light + (now - h.light) / (count + 1) as f32, count)
            });
            Some(Held { p, n, z, light, count })
        })
        .collect()
}
/// The fill in a room: four times over, a tile with a clearly shorter history than one beside it at its depth takes theirs.
fn filled(held: &mut [Option<Held>]) {
    for _ in 0..4 {
        let was = held.to_vec();
        for (i, h) in held.iter_mut().enumerate() {
            let Some(h) = h else { continue };
            let (x, y) = ((i as u32 % ACROSS) as i32, (i as u32 / ACROSS) as i32);
            let beside: Vec<Held> = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)]
                .into_iter()
                .filter(|(a, b)| (0..ACROSS as i32).contains(&(x + a)) && (0..(PROBES / ACROSS) as i32).contains(&(y + b)))
                .filter_map(|(a, b)| was[((y + b) * ACROSS as i32 + x + a) as usize])
                .filter(|q| (q.z - h.z).abs() <= 0.08 * h.z)
                .collect();
            let best = beside.iter().map(|q| q.count).max().unwrap_or(0);
            if best >= h.count + GAP {
                let of: Vec<f32> = beside.iter().filter(|q| q.count + 1 >= best).map(|q| q.light).collect();
                (h.light, h.count) = (of.iter().sum::<f32>() / of.len() as f32, best);
            }
        }
    }
}

/// How far (stops) the picture's tiles are from what they settle to: the 95th of 100, and the mean.
fn off(held: &[Option<Held>], settled: &[f32]) -> (f32, f32) {
    let mut by: Vec<f32> = held.iter().zip(settled).filter_map(|(h, s)| h.filter(|_| *s > 0.0).map(|h| (h.light.max(1e-9) / s).log2().abs())).collect();
    by.sort_by(f32::total_cmp);
    (by[by.len() * 95 / 100], by.iter().sum::<f32>() / by.len() as f32)
}

/// A turn in a room looked round before (half a turn in 12 frames, and in 45): at its end and over the half second after it the picture
/// is no further from what it settles to without the fill than with it.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::turns"]
fn a_turn_in_a_room_needs_no_fill() {
    let mut all = Vec::new();
    for (what, day, scene) in [("by day, a sunlit curtain", 1.0, curtained as fn() -> Scene), ("by day, the sun on the floor", 1.0, house), ("by night, a lamp", NIGHT, || lamp_house(LAMP))] {
        for frames in [12, 45] {
            let mut b = Bench::of(Way::Simple, day, scene());
            for v in VIEWS {
                let seen = b.look(v.1, v.2);
                b.stay_at(&seen, 40, |_, _| [0.0; 1]);
            }
            for (from, to) in [(90.0, -90.0), (-90.0, 90.0f32)] {
                let at = [3.6, 0.6, 1.6];
                let start = b.look(at, from);
                let mut both = [vec![None; PROBES as usize], vec![None; PROBES as usize]];
                let mut frame = |b: &mut Bench, seen: &Seen| {
                    b.go(seen, false);
                    both = std::array::from_fn(|k| resolved(&both[k], seen, at, &b.means));
                    filled(&mut both[1]);
                    both.clone()
                };
                (0..40).for_each(|_| drop(frame(&mut b, &start)));
                for i in 1..frames {
                    let seen = b.look(at, from + (to - from) * i as f32 / frames as f32);
                    frame(&mut b, &seen);
                }
                let end = b.look(at, to);
                let shown: Vec<_> = (0..16).map(|_| frame(&mut b, &end)).collect();
                b.stay_at(&end, 60, |_, _| [0.0; 1]);
                let mut settled = vec![0.0; PROBES as usize];
                for _ in 0..16 {
                    b.go(&end, false);
                    settled.iter_mut().zip(&b.means).for_each(|(s, m)| *s += m / 16.0);
                }
                let at = |f: usize| [off(&shown[f][0], &settled), off(&shown[f][1], &settled)];
                let rows = [0, 5, 15].map(at);
                println!("{what}, {frames} frames to {to}: from what it settles to in stops (p95, mean), at the end, 5 and 15 frames later: without the fill {:.3?}, with it {:.3?}", rows.map(|r| r[0]), rows.map(|r| r[1]));
                all.push((format!("{what}, {frames} frames to {to}"), rows));
            }
        }
    }
    for (what, rows) in all {
        for [without, with] in rows {
            assert!(without.0 <= with.0 + 0.02 && without.1 <= with.1 + 0.01, "{what}: {without:.3?} without the fill, {with:.3?} with it");
        }
    }
}

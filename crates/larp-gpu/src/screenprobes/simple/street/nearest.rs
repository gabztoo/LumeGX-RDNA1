//! A ray's place on screen read at the pixel it lies in (`LARP_PROBE_PIXEL_NEAREST`) or, as it is, at the one up and to the left for half
//! of all places: both against the light followed ray by ray at the same probes, not against each other.
use super::normal::{VIEWS, curtained, should};
use super::rooms::WINDOW;
use super::*;

/// Whether two probes stand on one surface, or both on none.
pub(super) fn like(a: Option<(V3, V3)>, b: Option<(V3, V3)>) -> bool {
    match (a, b) {
        (Some((p, n)), Some((q, m))) => dot(n, m) > 0.9 && dot(n, along(q, p, -1.0)).abs() < 0.1,
        (None, None) => true,
        _ => false,
    }
}
/// The probes whose neighbours, a tile to each side, stand on another surface: where half a pixel can show most.
fn at_edges(seen: &Seen) -> Vec<bool> {
    (0..PROBES)
        .map(|i| {
            let (x, y) = (i % ACROSS, i / ACROSS);
            let sides = [(x > 0).then(|| i - 1), (x + 1 < ACROSS).then_some(i + 1), (y > 0).then(|| i - ACROSS), (i + ACROSS < PROBES).then_some(i + ACROSS)];
            sides.into_iter().flatten().any(|j| !like(seen.at[i as usize], seen.at[j as usize]))
        })
        .collect()
}

/// How far the probes of `of` are from the truth, in stops: on the mean, all of them by the root of their squares, and the worst tenth.
fn off(got: &[f32], due: &[f32], of: impl Fn(usize) -> bool) -> (f32, f32, f32, usize) {
    let mut e: Vec<f32> = (0..got.len()).filter(|&i| of(i) && due[i] > 1e-6).map(|i| (got[i].max(1e-6) / due[i]).log2()).collect();
    e.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    let n = e.len().max(1) as f32;
    (e.iter().sum::<f32>() / n, (e.iter().map(|v| v * v).sum::<f32>() / n).sqrt(), e.get(e.len() * 9 / 10).map_or(0.0, |v| v.abs()), e.len())
}

#[test]
#[ignore = "a comparison with the truth: cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_half_a_pixel_does"]
fn what_half_a_pixel_does() {
    type View = (&'static str, V3, f32);
    let street: [View; 2] = [("facing the sun", FACING.0, FACING.1), ("facing away", AWAY.0, AWAY.1)];
    let scenes: [(&str, f32, fn() -> Scene, Vec<[V3; 4]>, &[View]); 4] = [
        ("a room by day, a sunlit curtain", 1.0, curtained, vec![WINDOW], &VIEWS),
        ("a room by day, sun on the floor", 1.0, house, vec![WINDOW], &VIEWS),
        ("a street by day", 1.0, scene, vec![], &street),
        ("a street by night", 0.0005, scene, vec![], &street),
    ];
    let mut all = [Vec::new(), Vec::new()];
    for (what, day, scene, openings, views) in scenes {
        for &(view, eye, yaw) in views {
            let mut row = Vec::new();
            for nearest in [false, true] {
                NEAREST.set(nearest);
                let mut b = Bench::of(Way::Now, day, scene());
                b.openings = openings.clone();
                let seen = b.look(eye, yaw);
                let mut mean = vec![0.0; PROBES as usize];
                for i in 0..80 {
                    b.go(&seen, i == 0);
                    if i >= 64 {
                        mean.iter_mut().zip(&b.means).for_each(|(m, l)| *m += l / 16.0);
                    }
                }
                let (due, edge) = (should(&b.scene, &seen, day), at_edges(&seen));
                let (whole, edges) = (off(&mean, &due, |_| true), off(&mean, &due, |i| edge[i]));
                all[usize::from(nearest)].push((whole.1, edges.1));
                row.push(format!("{:+.3} on the mean, {:.3} all, {:.3} the worst tenth; at the {} by an edge {:+.3}, {:.3}, {:.3}", whole.0, whole.1, whole.2, edges.3, edges.0, edges.1, edges.2));
            }
            println!("{what}, {view}, stops off the truth\n    as it is: {}\n    nearest:  {}", row[0], row[1]);
        }
    }
    NEAREST.set(false);
    let mean = |v: &[(f32, f32)]| (v.iter().map(|e| e.0).sum::<f32>() / v.len() as f32, v.iter().map(|e| e.1).sum::<f32>() / v.len() as f32);
    let (is, nearest) = (mean(&all[0]), mean(&all[1]));
    println!("all views, stops off the truth: as it is {:.4} (edges {:.4}), nearest {:.4} (edges {:.4})", is.0, is.1, nearest.0, nearest.1);
    assert!(all.iter().flatten().all(|e| e.0.is_finite() && e.1.is_finite()));
}

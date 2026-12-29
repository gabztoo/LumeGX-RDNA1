//! Short films of the simple light in the benches' places, for the eye: raw frames of 960 x 536 grey pixels, one run with a switch and one without
//! laid side by side afterwards. Where LARP_BENCH_FILM names a folder.

use super::daylight::street;
use super::looks::joined_house;
use super::rooms::{LAMP, NIGHT, WINDOW, lamp_house};
use super::*;

/// A picture of `seen` with the probes' light between them as a resolve would have it: of those about a pixel, by nearness and side.
fn picture(means: &[f32], seen: &Seen) -> Vec<f32> {
    let (w, h) = ((W / 2) as usize, (H / 2) as usize);
    let (across, down) = (ACROSS as i32, (PROBES / ACROSS) as i32);
    let (lit, places, records) = (&*seen.lit, &seen.at, &seen.records);
    let row = |y: usize| -> Vec<f32> {
        (0..w)
            .map(|x| {
                let (own, rho, probe, z) = lit[y * w + x];
                if rho <= 0.0 {
                    return own / K;
                }
                let (fx, fy) = (x as f32 * 2.0 / TILE as f32 - 0.5, y as f32 * 2.0 / TILE as f32 - 0.5);
                let n = places[probe as usize].map(|a| a.1);
                let (mut sum, mut all) = (0.0, 0.0f32);
                for j in -1..=2 {
                    for i in -1..=2 {
                        let (px, py) = (fx.floor() as i32 + i, fy.floor() as i32 + j);
                        if px < 0 || py < 0 || px >= across || py >= down {
                            continue;
                        }
                        let k = (py * across + px) as usize;
                        let Some((_, m)) = places[k] else { continue };
                        let far = f32::from_bits(records[k * 3 + 1]);
                        let off = ((px as f32 - fx).powi(2) + (py as f32 - fy).powi(2)) * 0.8 + ((far - z) / (0.08 * z)).powi(2);
                        let part = (-off).exp() * if n.is_none_or(|n| dot(n, m) > 0.9) { 1.0 } else { 0.01 } + 1e-6;
                        sum += part * means[k];
                        all += part;
                    }
                }
                own / K + rho * if all > 0.0 { sum / all } else { means[probe as usize] }
            })
            .collect()
    };
    std::thread::scope(|s| {
        let row = &row;
        let parts: Vec<_> = (0..8).map(|t| s.spawn(move || (t * h / 8..(t + 1) * h / 8).flat_map(row).collect::<Vec<f32>>())).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
    })
}

/// `ways` one after the other, a frame each, into `name`; `exposed` as the first film of the pair (the light that is middle grey).
fn film(b: &mut Bench, name: &str, grey: f32, ways: impl Iterator<Item = (V3, f32)>) {
    let Ok(folder) = std::env::var("LARP_BENCH_FILM") else { return };
    let tone = |l: f32| {
        let x = 0.18 * l / grey * 1.6;
        ((x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8
    };
    // (With LARP_BENCH_TRUE one frame of this many with the light it should have, in a file of its own.)
    let every: Option<usize> = std::env::var("LARP_BENCH_TRUE").ok().and_then(|v| v.trim().parse().ok());
    let (mut out, mut real) = (Vec::new(), Vec::new());
    for (i, (eye, yaw)) in ways.enumerate() {
        let seen = b.look(eye, yaw);
        if every.is_some_and(|n| i % n == 0) {
            let (scene, day, at) = (&b.scene, b.day, &seen.at);
            let means: Vec<f32> = std::thread::scope(|s| {
                let parts: Vec<_> = at.chunks(at.len().div_ceil(16)).map(|c| s.spawn(move || c.iter().map(|a| a.map_or(0.0, |(p, n)| scene.truth(p, n, day))).collect::<Vec<_>>())).collect();
                parts.into_iter().flat_map(|p| p.join().unwrap()).collect()
            });
            real.extend(picture(&means, &seen).into_iter().map(tone));
        }
        b.go(&seen, false);
        out.extend(picture(&b.means, &seen).into_iter().map(tone));
    }
    std::fs::write(format!("{folder}/{name}.gray"), out).expect("the film");
    if !real.is_empty() {
        std::fs::write(format!("{folder}/{name}-true.gray"), real).expect("the true light");
    }
}

#[test]
#[ignore = "for the eye: LARP_BENCH_FILM=<folder> cargo test --release -p larp-gpu --lib -- --ignored simple::street::films"]
fn films_for_the_eye() {
    let turn = |name: &str, day: f32, scene: Scene, openings: Vec<[V3; 4]>, grey: f32, before: &[(V3, f32)], ways: Vec<(V3, f32)>| {
        if std::env::var("LARP_BENCH_CASE").is_ok_and(|w| !w.split(',').any(|w| name.contains(w))) {
            return;
        }
        let mut b = Bench::of(Way::Simple, day, scene);
        b.openings = openings;
        for &(e, y) in before {
            let s = b.look(e, y);
            (0..30).for_each(|_| b.go(&s, false));
        }
        film(&mut b, name, grey, ways.into_iter());
    };
    let walk = |from: V3, to: V3, yaw: f32, n: usize| (0..n).map(move |i| (along(from, along(to, from, -1.0), i as f32 / (n - 1) as f32), yaw));
    let round = |at: V3, from: f32, to: f32, n: usize| (0..n).map(move |i| (at, from + (to - from) * i as f32 / (n - 1) as f32));
    let (from, to) = ([3.0, -2.1, 1.6], [8.4, -2.1, 1.6]);
    let looks: Vec<(V3, f32)> = [90.0, 180.0, -90.0, 0.0].map(|y| (from, y)).to_vec();
    let door: Vec<_> = walk(from, to, 0.0, 110).chain(round(to, 0.0, 90.0, 40)).chain(round(to, 90.0, 180.0, 40)).chain(walk(to, from, 180.0, 60)).collect();
    turn("door-day", 1.0, joined_house(), vec![WINDOW], 0.25, &looks, door.clone());
    let mut lit = joined_house();
    lit.lamp = Some(([5.2, 4.5, 2.2], LAMP));
    turn("door-night", NIGHT, lit, vec![WINDOW], 0.15, &looks, door);
    let mid = [3.6, 0.6, 1.6];
    let to_and_fro: Vec<_> = (0..2).flat_map(|_| round(mid, 90.0, -90.0, 50).chain(std::iter::repeat_n((mid, -90.0), 20)).chain(round(mid, -90.0, 90.0, 50)).chain(std::iter::repeat_n((mid, 90.0), 20))).collect();
    turn("turn-lamp-night", NIGHT, lamp_house(LAMP), vec![WINDOW], 0.15, &[(mid, 90.0), (mid, 0.0), (mid, -90.0), (mid, 180.0)], to_and_fro);
    let at = [0.0, 0.0, 1.7];
    turn("street-day", 1.0, street(6.0, 9.0), vec![], 1.5, &[], walk(at, [3.0, 0.0, 1.7], 10.0, 60).chain(round([3.0, 0.0, 1.7], 10.0, 190.0, 80)).collect());
}

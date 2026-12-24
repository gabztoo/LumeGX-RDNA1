//! The simple light's level by night over a full turn of the camera in a street: of what is in view, and of the same
//! surfaces from one look to the next.

use super::*;

/// A street with lamps every now and then, one strong, longer than the air about the camera is kept for.
fn night_street() -> Scene {
    let mut solids = scene().solids;
    solids.extend([
        Solid([-14.0, 20.0, 0.0], [-9.2, 70.0, 6.0], 0.4),
        Solid([-14.0, -70.0, 0.0], [-9.2, -20.0, 6.0], 0.3),
        Solid([6.7, -70.0, 0.0], [12.0, -14.0, 7.2], 0.4),
        Solid([6.7, 14.0, 0.0], [12.0, 70.0, 7.2], 0.3),
    ]);
    Scene { solids, lamp: Some(([-1.0, 6.5, 4.5], 20.0)), lamps: vec![([-1.0, -24.0, 4.5], 6.0), ([4.0, 38.0, 4.5], 14.0)], ..Default::default() }
}

/// Twelve looks round from one place, each held for `frames`, after a first round; the light of each.
fn turned(b: &mut Bench, frames: usize) -> Vec<(Seen, Vec<f32>)> {
    let seen: Vec<Seen> = (0..12).map(|i| b.look([-1.0, 0.0, 1.7], 30.0 * i as f32)).collect();
    let mut out = Vec::new();
    for round in 0..2 {
        for s in &seen {
            for _ in 0..frames {
                b.go(s, false);
            }
            if round == 1 {
                out.push(b.means.clone());
            }
        }
    }
    seen.into_iter().zip(out).collect()
}
fn spread(v: &[f32]) -> f32 {
    v.iter().copied().fold(f32::MIN, f32::max) - v.iter().copied().fold(f32::MAX, f32::min)
}
/// By look the mean of the logarithms; and how much a surface (a metre of it) that is in three looks or more changes, the
/// median of those near and far.
fn swings(looks: &[(Seen, Vec<f32>)], factor: &[f32]) -> (Vec<f32>, [f32; 2]) {
    let eye = [-1.0f32, 0.0, 1.7];
    let log = |m: f32| (m * K).max(1e-6).log2();
    let mut cells: std::collections::HashMap<[i32; 4], (f32, Vec<(usize, f32)>)> = Default::default();
    let mut means = Vec::new();
    for (i, (s, m)) in looks.iter().enumerate() {
        let l: Vec<(V3, V3, f32)> = s.at.iter().zip(m).filter_map(|(a, m)| a.map(|(p, n)| (p, n, log(*m) + factor[i]))).collect();
        means.push(l.iter().map(|l| l.2).sum::<f32>() / l.len() as f32);
        for (p, n, l) in l {
            let side = (0..3).fold(0, |s, k| s * 3 + (n[k] * 1.4) as i32 + 1);
            let c = cells.entry([p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32, side]).or_default();
            c.0 = (0..2).map(|k| (p[k] - eye[k]).abs()).fold(0.0, f32::max);
            c.1.push((i, l));
        }
    }
    let of = |far: bool| {
        let mut s: Vec<f32> = cells
            .values()
            .filter(|c| (c.0 > 14.0) == far)
            .filter_map(|c| {
                let mut by = [(0.0f32, 0u32); 12];
                c.1.iter().for_each(|&(i, l)| by[i] = (by[i].0 + l, by[i].1 + 1));
                let by: Vec<f32> = by.iter().filter(|b| b.1 > 0).map(|b| b.0 / b.1 as f32).collect();
                (by.len() >= 3).then(|| spread(&by))
            })
            .collect();
        s.sort_by(f32::total_cmp);
        if s.is_empty() { f32::NAN } else { s[s.len() / 2] }
    };
    (means, [of(false), of(true)])
}

/// The light of the street by night over a full turn of the camera: how much a surface near by and one far off change.
fn turn_by_night(way: Way) -> [f32; 2] {
    let mut b = Bench::of(way, NIGHT, night_street());
    let looks = turned(&mut b, 16);
    let (means, same) = swings(&looks, &[0.0; 12]);
    println!("{way:?}: by look {:.3?}, {:.2} EV; the same surface near {:.2}, far {:.2} EV", means.iter().map(|m| m.exp2()).collect::<Vec<_>>(), spread(&means), same[0], same[1]);
    if way == Way::Steady {
        println!("  counted: {:.4?}", counted(&b));
    }
    let mut all: Vec<f32> = looks.iter().flat_map(|(s, m)| s.at.iter().zip(m).filter(|a| a.0.is_some()).map(|a| a.1 * K)).collect();
    all.sort_by(f32::total_cmp);
    println!("  darkest {:.4}, a hundredth {:.4}, middle {:.4}, the brightest hundredth {:.4}, brightest {:.4}", all[0], all[all.len() / 100], all[all.len() / 2], all[all.len() * 99 / 100], all[all.len() - 1]);
    same
}
/// Without it a surface far off goes with the view (0.6 EV); with it, it does not, and one near by is as steady as before.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn far_surfaces_go_with_the_view_without_it() {
    let same = turn_by_night(Way::Simple);
    assert!(same[0] < 0.12 && same[1] > 0.4, "{same:?}");
}
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn a_turn_by_night_leaves_each_surface_its_light() {
    let same = turn_by_night(Way::Steady);
    assert!(same[0] < 0.12 && same[1] < 0.2, "{same:?}");
}
const NIGHT: f32 = 0.000_01;

/// What the pass counted: outside and inside, before and after (how many; the middle, the darkest and brightest hundredth).
fn counted(b: &Bench) -> [Option<(u32, [f32; 3])>; 4] {
    let w = b.card.read(&b.sky, simple::steady::AT, 1024);
    let w: Vec<u32> = w.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    std::array::from_fn(|i| simple::steady::levels(&w[i * 64..i * 64 + 64]))
}

/// By full day outside the picture is the one without it, to the bit.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn the_day_outside_is_as_it_was() {
    let mut card = Some(Card::new());
    let mut words = Vec::new();
    for way in [Way::Simple, Way::Steady] {
        let mut b = Bench::on(card.take().unwrap(), way, 1.0, scene());
        let seen = b.look(AWAY.0, AWAY.1);
        (0..20).for_each(|_| b.go(&seen, false));
        words.push(b.words.clone());
        card = Some(b.card);
    }
    assert!(words[0].iter().any(|w| *w != 0) && words[0] == words[1]);
}

/// The house with the light of a lamp of `power`; its street's wall as it is, gone (a shop's open front), or shut but for a slit.
fn room(power: f32, front: &str) -> Scene {
    let mut s = house();
    match front {
        "open" => drop(s.solids.drain(7..11)),
        "slit" => s.solids.push(Solid([2.3, 4.9, 1.05], [4.4, 5.0, 2.3], 0.5)),
        _ => {}
    }
    Scene { lamp: (power > 0.0).then_some(([3.0, 1.0, 2.2], power)), ..s }
}
/// A room by day, a shop's open front, a common room and a dim one, is the one without it, to the bit.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn rooms_by_day_are_as_they_were() {
    let mut card = Some(Card::new());
    for front in ["open", "window", "slit"] {
        let mut words = Vec::new();
        for way in [Way::Simple, Way::Steady] {
            let mut b = Bench::on(card.take().unwrap(), way, 1.0, room(0.0, front));
            let seen = b.look([3.2, -3.0, 1.8], 90.0);
            (0..25).for_each(|i| b.go(&seen, i == 1));
            let inside: Vec<f32> = seen.at.iter().zip(&b.means).filter_map(|(a, m)| a.filter(|(p, _)| p[1] < 5.0).map(|_| m * K)).collect();
            println!("{front}, {way:?}: {:.2} in the room, {:.4} of the sky", inside.iter().sum::<f32>() / inside.len() as f32, inside.iter().sum::<f32>() / inside.len() as f32 / 1150.0);
            words.push(b.words.clone());
            card = Some(b.card);
        }
        assert!(words[0] == words[1], "{front}: another light");
    }
}
/// By night a bright shop is left alone, and only one no lamp-lit room comes near is held.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn only_a_blown_out_room_is_held_by_night() {
    let mut card = Some(Card::new());
    for (what, lamp) in [("a dim room", 0.4), ("a common room", 4.0), ("a bright shop", 80.0), ("a blown-out one", 1500.0)] {
        let mut b = Bench::on(card.take().unwrap(), Way::Steady, NIGHT, room(lamp, "window"));
        let seen = b.look([3.2, 0.0, 1.8], -90.0);
        (0..40).for_each(|_| b.go(&seen, false));
        let [_, _, before, after] = counted(&b);
        println!("{what}: before {before:.4?}, after {after:.4?}");
        let (before, after) = (before.unwrap().1, after.unwrap().1);
        assert!(if lamp < 1000.0 { before == after } else { after[2] < 5.5 && after[2] < before[2] });
        card = Some(b.card);
    }
}

/// From a dark alley to a lit street at a run: what is far off comes up little by little.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn a_walk_into_the_light_has_no_step() {
    let mut b = Bench::of(Way::Steady, NIGHT, night_street());
    let (mut far, mut place) = (Vec::new(), Vec::new());
    for i in 0..36 {
        let y = -56.0 + 1.6 * i as f32;
        let seen = b.look([-1.0, y, 1.7], 90.0);
        (0..if i == 0 { 30 } else { 8 }).for_each(|_| b.go(&seen, false));
        let l: Vec<f32> = seen.at.iter().zip(&b.means).filter_map(|(a, m)| a.filter(|(p, _)| p[1] - y > 15.0).map(|_| (m * K).max(1e-6).log2())).collect();
        far.push(l.iter().sum::<f32>() / l.len().max(1) as f32);
        place.push(f32::from_le_bytes(b.card.read(&b.sky, 2048 + 96 + 4, 4).try_into().unwrap()));
    }
    let step = far.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    println!("far off, every quarter of a second: {:.4?}; the most in one {step:.2} EV; the place {place:.4?}", far.iter().map(|f| f.exp2()).collect::<Vec<_>>());
    assert!(step < 0.3);
}

/// Along a wall the light goes over from the surface's own to the place's with no edge at 14 m.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn no_edge_where_the_air_ends() {
    let mut b = Bench::of(Way::Steady, NIGHT, night_street());
    let around = b.look([-1.0, 0.0, 1.7], 0.0);
    (0..60).for_each(|_| b.go(&around, false));
    let seen = b.look([-1.0, 0.0, 1.7], 100.0);
    (0..60).for_each(|_| b.go(&seen, false));
    let by: Vec<f32> = (4..24)
        .map(|d| {
            let l: Vec<f32> = seen.at.iter().zip(&b.means).filter_map(|(a, m)| a.filter(|(p, n)| n[2] > 0.5 && p[2] < 0.2 && p[1].floor() as i32 == d).map(|_| m * K)).collect();
            l.iter().sum::<f32>() / l.len() as f32
        })
        .collect();
    println!("the ground from 4 m on, by the metre: {by:.4?}");
    let step = by[6..].windows(2).filter(|w| w[0] > 0.0 && w[1] > 0.0).map(|w| (w[1] / w[0]).log2().abs()).fold(0.0, f32::max);
    println!("the most from one metre to the next past 10 m: {step:.2} EV");
    assert!(step < 0.6);
}

/// The light of a bright room the camera was in before reaches no street by night: it is as one the camera began in.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn the_room_before_is_not_in_the_street() {
    let mut s = night_street();
    // A lit room of its own a long way down the street.
    s.solids.extend([Solid([-8.0, 100.0, 0.0], [8.0, 100.2, 4.0], 0.6), Solid([-8.0, 110.0, 0.0], [8.0, 110.2, 4.0], 0.6), Solid([-8.2, 100.0, 0.0], [-8.0, 110.2, 4.0], 0.6), Solid([8.0, 100.0, 0.0], [8.2, 110.2, 4.0], 0.6), Solid([-8.2, 100.0, 4.0], [8.2, 110.2, 4.2], 0.6)]);
    s.rooms = vec![([-8.0, 100.2, 0.1], [8.0, 110.0, 4.0])];
    s.lamps.push(([0.0, 105.0, 3.0], 200.0));
    let mut card = Some(Card::new());
    let mut off = Vec::new();
    for way in [Way::Simple, Way::Steady] {
        let scene = Scene { solids: s.solids.clone(), rooms: s.rooms.clone(), lamp: s.lamp, lamps: s.lamps.clone(), ..Default::default() };
        let mut b = Bench::on(card.take().unwrap(), way, NIGHT, scene);
        b.haze = 0.0;
        let street = b.look([1.0, -55.0, 1.7], -90.0);
        let level = |b: &Bench, s: &Seen| {
            let l: Vec<f32> = s.at.iter().zip(&b.means).filter(|a| a.0.is_some()).map(|a| (a.1 * K).max(1e-6).log2()).collect();
            (l.iter().sum::<f32>() / l.len() as f32).exp2()
        };
        (0..40).for_each(|_| b.go(&street, false));
        let first = level(&b, &street);
        let inside = b.look([0.0, 101.0, 1.7], 90.0);
        (0..40).for_each(|_| b.go(&inside, false));
        let lit = level(&b, &inside);
        let after: Vec<f32> = (0..40).map(|i| (b.go(&street, i == 1), level(&b, &street)).1).collect();
        println!("{way:?}: the street {first:.4}, the room {lit:.4}, the street again {:.4?}", [0, 1, 2, 4, 9, 39].map(|i| after[i]));
        off.push((after[39] / first).log2().abs());
        card = Some(b.card);
    }
    assert!(off[1] < 0.5, "{off:?}");
}

/// After a cut to another street the far surfaces have that street's level at once: nothing of the place before, no way up
/// from black.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::held"]
fn a_cut_has_its_level_at_once() {
    let mut b = Bench::of(Way::Steady, NIGHT, night_street());
    let place = |b: &Bench| {
        let w = b.card.read(&b.sky, 2048 + 96, 16);
        std::array::from_fn::<f32, 4, _>(|k| f32::from_le_bytes(w[k * 4..k * 4 + 4].try_into().unwrap()))
    };
    let far = |s: &Seen, m: &[f32]| {
        let l: Vec<f32> = s.at.iter().zip(m).filter_map(|(a, m)| a.filter(|(p, _)| (p[1] + 55.0).abs() > 14.5).map(|_| m * K)).collect();
        l.iter().sum::<f32>() / l.len().max(1) as f32
    };
    let bright = b.look([-1.0, 5.0, 1.7], 90.0);
    (0..90).for_each(|_| b.go(&bright, false));
    let before = place(&b);
    let dark = b.look([1.0, -55.0, 1.7], -90.0);
    b.go(&dark, false);
    let mut after = Vec::new();
    for i in 0..90 {
        b.go(&dark, i == 0);
        if i < 8 || i == 89 {
            after.push((place(&b)[1], place(&b)[3], far(&dark, &b.means)));
        }
    }
    println!("the place's level before {:.4}; from the cut on, and settled (it, whether there is one, the far surfaces): {after:.4?}", before[1]);
    let settled = after[after.len() - 1].2;
    assert!(after[1..].iter().all(|a| (a.2 / settled).log2().abs() < 1.5), "it comes by and by");
}

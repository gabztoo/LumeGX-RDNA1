//! What an earlier hour leaves behind: a sunny room and then the night, by a skip of time or minutes later in the street.

use super::rooms::{NIGHT, lamp_house};
use super::*;

/// The mean light of the probes that see something (the scene's units).
pub(super) fn mean(seen: &Seen, means: &[f32]) -> f32 {
    let l: Vec<f32> = seen.at.iter().zip(means).filter(|a| a.0.is_some()).map(|a| a.1 * K).collect();
    l.iter().sum::<f32>() / l.len() as f32
}
/// The way asked for in LARP_BENCH_WAY (`now`: the normal light, else the simple).
fn way() -> Way {
    if std::env::var("LARP_BENCH_WAY").is_ok_and(|v| v == "now") || play::asked() { Way::Now } else { Way::Simple }
}
/// The card is taken (a folder other benches look for) once the programs are compiled.
struct Taken(Option<std::path::PathBuf>);
fn take() -> Taken {
    let lock = std::env::var_os("LARP_BENCH_LOCK").map(std::path::PathBuf::from);
    if let Some(l) = &lock {
        println!("  compiled; waiting for the card");
        while std::fs::create_dir(l).is_err() {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    println!("  taken");
    Taken(lock)
}
impl Drop for Taken {
    fn drop(&mut self) {
        if let Some(l) = &self.0 {
            let _ = std::fs::remove_dir(l);
        }
    }
}
/// The bench as it starts, with `held` as the level of a room seen before (0: none).
pub(super) fn afresh(b: &mut Bench, day: f32, scene: Scene, held: f32) {
    let mut words = vec![0u8; SKY_BYTES as usize];
    for k in 0..4 {
        words[2048 + 16 + k * 4..2048 + 20 + k * 4].copy_from_slice(&(if k < 3 { held } else { f32::from(held > 0.0) }).to_le_bytes());
    }
    b.sky = b.card.buffer(&words);
    b.occ = b.card.buffer(&vec![0u8; OCC_BYTES]);
    if let Some((store, ..)) = &mut b.store {
        *store = b.card.buffer(&vec![0u8; 163_840 * 64 + 512]);
    }
    if let Some(e) = &mut b.every {
        e.afresh();
    }
    (b.before, b.means) = (None, vec![0.0; PROBES as usize]);
    b.words = vec![0; PROBES as usize];
    // (The rays' places in their texels go by the frame: two runs that are compared begin at the same one.)
    b.frame = 1;
    b.day = day;
    b.scene = scene;
    b.haze = if b.scene.rooms.is_empty() { 0.004 } else { 0.0 };
    b.cube = cube(&b.card, day, b.scene.ground, false);
}
/// Whether the light's mend is asked for (`LARP_SIMPLE_FORGET`, `LARP_PROBE_KEPT_NIGHT`); without it these show the fault.
fn forgets() -> bool {
    if way() == Way::Simple { super::super::mended() } else { kept::nights() }.contains("SIMPLE_FORGET")
}
const AT: [usize; 6] = [2, 5, 15, 30, 60, 120];

/// The light of one look into the room by night, frame by frame, after a look round it by day or not.
fn after_the_day(b: &mut Bench, day: bool, cut: bool) -> Vec<f32> {
    afresh(b, if day { 1.0 } else { NIGHT }, lamp_house(if day { 0.0 } else { 4.0 }), 0.0);
    let eye = [3.2, 0.6, 1.6];
    for yaw in [90.0, 180.0, 0.0] {
        let s = b.look(eye, yaw);
        (0..20).for_each(|_| b.go(&s, false));
        println!("  {}, {yaw}: {:.4}", if day { "by day" } else { "by night" }, mean(&s, &b.means));
    }
    b.day = NIGHT;
    b.scene = lamp_house(4.0);
    b.cube = cube(&b.card, NIGHT, b.scene.ground, false);
    let s = b.look(eye, -90.0);
    b.go(&s, false);
    (1..=120)
        .map(|i| {
            b.go(&s, cut && i == 1);
            mean(&s, &b.means)
        })
        .collect()
}
/// Rested from noon to the night: the same look into the room, and one that never saw the day.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::skips"]
fn a_rest_until_the_night_leaves_no_day_in_the_room() {
    let mut b = Bench::of(way(), 1.0, lamp_house(0.0));
    let _taken = take();
    let own = after_the_day(&mut b, false, true);
    let row = |v: &[f32]| AT.map(|i| format!("{:.4} ({:+.2})", v[i - 1], (v[i - 1] / own[119]).log2())).join("  ");
    println!("{:?}: frames {AT:?} after the skip (EV over the settled night)\n only night {}", way(), row(&own));
    let after = after_the_day(&mut b, true, true);
    println!(" a cut {}", row(&after));
    if forgets() {
        assert!((after[59] / own[59]).log2() < 0.5, "two seconds after the skip the day is still there");
    }
}

/// The street by night, minutes after a room with the held level LARP_BENCH_ROOM (the scene's units).
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::skips"]
fn a_room_of_the_day_does_not_light_the_street_by_night() {
    let lamp = std::env::var("LARP_BENCH_LAMP").ok().and_then(|v| v.parse().ok()).unwrap_or(4.0f32);
    let mut own = [0.0f32; 2];
    let mut b = Bench::of(way(), 0.000_01, scene());
    let _taken = take();
    for room in [0.0f32, 0.05, 0.4] {
        let mut s = scene();
        s.lamp = Some(([-1.0, 6.5, 4.5], lamp));
        afresh(&mut b, 0.000_01, s, room);
        let got = [90.0, -90.0].map(|yaw| {
            let s = b.look([-1.0, 0.0, 1.7], yaw);
            (0..45).for_each(|_| b.go(&s, false));
            mean(&s, &b.means)
        });
        if room == 0.0 {
            own = got;
        }
        let ev = [0, 1].map(|i| (got[i] / own[i]).log2());
        println!("{:?}, lamp {lamp}, a room of {room}: two looks {got:.4?}, EV {ev:+.2?}", way());
        if forgets() {
            assert!(ev.iter().all(|e| e.abs() < 0.3), "the room of {room} lights the street: {ev:?}");
        }
    }
}

/// The mean light by channel of the probes in a box that face `m`.
fn colour_at(b: &Bench, seen: &Seen, (lo, hi, m): (V3, V3, V3)) -> V3 {
    let on: Vec<V3> = (0..seen.at.len())
        .filter(|&i| seen.at[i].is_some_and(|(p, n)| dot(n, m) > 0.5 && (0..3).all(|k| (lo[k]..hi[k]).contains(&p[k]))))
        .map(|i| b.colour(i).map(|l| l * K))
        .collect();
    assert!(on.len() >= 3, "{} probes at {lo:?}", on.len());
    std::array::from_fn(|c| on.iter().map(|l| l[c]).sum::<f32>() / on.len() as f32)
}
/// A bright yellow-green curtain before the window (`LARP_BENCH_GLOW`: how bright), another hour by LARP_BENCH_DAY.
fn green_curtain() -> Scene {
    let mut s = super::normal::curtained();
    if let Some(g) = std::env::var("LARP_BENCH_GLOW").ok().and_then(|v| v.parse().ok()) {
        s.glow[0].1 = g;
    }
    // (What lights the room besides, in view from the start: grey light, and a floor of wood.)
    let other = std::env::var("LARP_BENCH_OTHER").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0f32);
    s.lamp = (other > 0.0).then_some(([1.2, -2.6, 2.5], other));
    s.tints = vec![(s.glow[0].0, [0.95, 1.0, 0.3]), (0, [1.0, 0.75, 0.5])];
    s
}
/// The far wall of the room before the camera has seen the curtain, after it has, and once more.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::skips"]
fn a_wall_keeps_its_colour_when_the_camera_sees_the_curtain() {
    // The wall across the room and the side wall, facing away from the window.
    let walls: [(V3, V3, V3); 2] = [([0.5, -4.0, 0.3], [6.0, -3.7, 2.7], [0.0, 1.0, 0.0]), ([6.1, -3.0, 0.4], [6.3, 1.5, 2.6], [-1.0, 0.0, 0.0])];
    let day = std::env::var("LARP_BENCH_DAY").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0f32);
    let mut b = Bench::of(way(), day, green_curtain());
    let _taken = take();
    b.openings = vec![super::rooms::WINDOW];
    let row = |l: V3| format!("{:.3} (r/g {:.2}, b/g {:.2})", dot(l, [0.2126, 0.7152, 0.0722]), l[0] / l[1], l[2] / l[1]);
    let should = walls.map(|(lo, hi, n)| {
        let p: V3 = std::array::from_fn(|k| if n[k] > 0.5 { -3.88 } else if n[k] < -0.5 { 6.2 } else { 0.5 * (lo[k] + hi[k]) });
        std::array::from_fn::<f32, 3, _>(|c| {
            let mut s = green_curtain();
            for (i, t) in s.tints.clone() {
                s.solids[i].2 *= t[c];
                s.glow.iter_mut().filter(|g| g.0 == i).for_each(|g| g.1 *= t[c]);
            }
            s.truth(p, n, day) * K
        })
    });
    println!("{:?}, day {day}: should be: far wall {}, side wall {}", way(), row(should[0]), row(should[1]));
    let (away, at) = (b.look([3.2, 2.5, 1.6], -60.0), b.look([3.2, -2.5, 1.6], 90.0));
    for (what, seen, frames) in [("before", &away, 50), ("", &at, 30), ("after", &away, 10), ("after", &away, 60)] {
        (0..frames).for_each(|_| b.go(seen, false));
        if !what.is_empty() {
            println!("  {what}: far wall {}, side wall {}", row(colour_at(&b, seen, walls[0])), row(colour_at(&b, seen, walls[1])));
        }
    }
}

/// By night a cut from the street into the room with only its lamp in view, and one from there to its dark end; then a skip
/// from night to noon in a room with a window. Printed against each view's settled light, and what was dropped.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::skips"]
fn cuts_by_night_and_a_skip_to_the_day() {
    let mut b = Bench::of(way(), NIGHT, lamp_house(4.0));
    let _taken = take();
    let row = |what: &str, v: &[f32], own: f32| println!("  {what}: settled {own:.4}; EV at frames 1, 2, 3, 5, 10, 20, 40, 80: {}", [1, 2, 3, 5, 10, 20, 40, 80].map(|i: usize| format!("{:+.2}", (v[i - 1] / own).log2())).join(" "));
    // (Its lamp is at 5.2, 4.5, 2.2: seen close by; the far end sees it not.)
    let looks: [(&str, V3, f32); 3] = [("the street", [4.0, 11.5, 1.7], -20.0), ("only the lamp", [5.2, 3.4, 2.2], 90.0), ("the dark end", [3.2, 0.6, 1.6], -90.0)];
    let mut worst = 0.0f32;
    for (from, to) in [(0, 1), (0, 2), (1, 2), (2, 1), (1, 0), (2, 0)] {
        afresh(&mut b, NIGHT, lamp_house(4.0), 0.0);
        let [a, z] = [looks[from], looks[to]].map(|(_, e, y)| b.look(e, y));
        (0..50).for_each(|_| b.go(&a, false));
        let v: Vec<f32> = (0..80).map(|i| (b.go(&z, i == 1), mean(&z, &b.means)).1).collect();
        (0..120).for_each(|_| b.go(&z, false));
        let own = mean(&z, &b.means);
        row(&format!("{} to {}", looks[from].0, looks[to].0), &v, own);
        worst = v[1..].iter().fold(worst, |w, l| w.max((l / own).log2()));
    }
    println!("  brightest over its settled light, all cuts: {worst:+.2} EV");
    let eye = [3.2, 0.6, 1.6];
    let sunny = |b: &mut Bench, night: bool| {
        afresh(b, if night { NIGHT } else { 1.0 }, lamp_house(if night { 4.0 } else { 0.0 }), 0.0);
        b.openings = vec![super::rooms::WINDOW];
        for yaw in [90.0, 180.0, 0.0] {
            let s = b.look(eye, yaw);
            (0..20).for_each(|_| b.go(&s, false));
        }
        b.day = 1.0;
        b.scene = lamp_house(0.0);
        b.cube = cube(&b.card, 1.0, b.scene.ground, false);
        let s = b.look(eye, -90.0);
        b.go(&s, false);
        (0..80).map(|i| (b.go(&s, i == 0), mean(&s, &b.means)).1).collect::<Vec<f32>>()
    };
    let own = sunny(&mut b, false);
    let from_night = sunny(&mut b, true);
    let end = own[79];
    row("noon, seen by day before", &own, end);
    row("from the night to noon", &from_night, end);
    let dropped = u32::from_le_bytes(b.card.read(&b.sky, super::super::DROPPED, 4).try_into().unwrap());
    println!("  dropped {dropped} times");
    assert_eq!(dropped > 0, forgets(), "the count of what is dropped");
}

//! A sign that glows, outside: what it adds to the simple light about it, with it held (`LARP_SIMPLE_SIGNS`) and not.

use super::rooms::{LAMP, NIGHT, lamp_house};
use super::*;

/// The scene's units of a neon sign's tubes, as recorded.
const NEON: f32 = 300.0;
const DEEP_NIGHT: f32 = 0.000_01;

/// The street with one lamp, and over the pavement across it a sign of 4 m by 1.5 that glows with `glow` (0: dark).
fn street(glow: f32) -> Scene {
    let mut s = scene();
    s.lamp = Some(([-1.0, 6.5, 4.5], 20.0));
    s.glow.push((s.solids.len(), glow));
    s.solids.push(Solid([-9.2, -2.0, 2.2], [-9.0, 2.0, 3.7], 0.3));
    s
}
/// Towards the sign, and along the street away from it.
const TO_SIGN: (V3, f32) = ([1.0, 0.0, 1.7], 180.0);
const AWAY: (V3, f32) = ([1.0, 0.0, 1.7], 30.0);

/// The middle of a picture's light (the scene's units), as a logarithm; only that of rooms or of the outside where asked.
fn middle(b: &Bench, seen: &Seen, inside: Option<bool>) -> f32 {
    let indoors = |p: V3| b.scene.rooms.iter().any(|(lo, hi)| (0..3).all(|k| (lo[k] - 0.05..hi[k] + 0.05).contains(&p[k])));
    let mut l: Vec<f32> = seen.at.iter().zip(&b.means).filter_map(|(a, m)| a.filter(|(p, _)| inside.is_none_or(|i| indoors(*p) == i)).map(|_| (m * K).max(1e-6).log2())).collect();
    l.sort_by(f32::total_cmp);
    l[l.len() / 2]
}
fn after(b: &mut Bench, seen: &Seen, frames: u32) -> f32 {
    (0..frames).for_each(|_| b.go(seen, false));
    middle(b, seen, None)
}

/// By night: the street before the sign was in view, while it is, and after it left it; against a street whose sign is dark.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn a_sign_in_view_does_not_light_up_the_street() {
    let turn = |way: Way, glow: f32| {
        let mut b = Bench::of(way, DEEP_NIGHT, street(glow));
        let (away, to) = (b.look(AWAY.0, AWAY.1), b.look(TO_SIGN.0, TO_SIGN.1));
        let before = after(&mut b, &away, 60);
        let steps: Vec<f32> = (0..60).map(|_| after(&mut b, &to, 1)).collect();
        let step = steps[1..].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
        (before, *steps.last().unwrap(), after(&mut b, &away, 60), step)
    };
    for steady in [Way::Simple, Way::Steady] {
        let (dark, held) = (turn(steady, 0.0), turn(steady, NEON));
        println!("{steady:?} (EV of the scene's units; before, sign in view, after, greatest step a frame): sign dark {dark:.2?}, lit {held:.2?}");
        if steady == Way::Simple {
            let whole = turn(Way::Glowing, NEON);
            println!("  not held: {whole:.2?}");
            assert!(whole.1 - held.1 > 4.0, "the sign does nothing in this street");
            assert!(held.3 < whole.3, "a greater step with it");
        }
        assert!((held.1 - dark.1).abs() < 1.6 && (held.2 - dark.2).abs() < 0.3, "{steady:?}: the sign lights the street, or what is behind the camera");
    }
}

/// Lamps, and no sign: the street by night and at dusk has the light it had. A lamp of 200 has a pool of 10 under it.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn a_lamps_light_goes_on_as_it_did() {
    for (what, day, power) in [("night", DEEP_NIGHT, 5.0), ("night", DEEP_NIGHT, 20.0), ("night", DEEP_NIGHT, 60.0), ("night", DEEP_NIGHT, 200.0), ("dusk", 0.02, 20.0)] {
        let light = |way: Way| {
            let mut s = street(0.0);
            s.lamp = Some(([-1.0, 6.5, 4.5], power));
            let mut b = Bench::of(way, day, s);
            let (to, away) = (b.look(TO_SIGN.0, TO_SIGN.1), b.look([-1.0, -4.0, 1.7], 80.0));
            [after(&mut b, &to, 60), after(&mut b, &away, 60)]
        };
        let (held, whole) = (light(Way::Simple), light(Way::Glowing));
        println!("{what}, a lamp of {power}: held {held:.2?}, not {whole:.2?}");
        if power <= 20.0 {
            assert!((0..2).all(|i| (held[i] - whole[i]).abs() < 0.1), "{what}, {power}: {held:?} {whole:?}");
        }
    }
}

/// The sign by day, by dusk and by night: from one level of the day to the next the light held goes up by no more than the
/// light not held does (which rises a little where the day's way gives over to the night's).
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn a_sign_at_dusk_makes_no_step() {
    let mut last: Option<[f32; 2]> = None;
    for day in [1.0, 0.4, 0.15, 0.06, 0.025, 0.01, 0.004, 0.0016, 0.0006, 0.000_25, 0.000_1] {
        let light = [Way::Simple, Way::Glowing].map(|way| {
            let mut b = Bench::of(way, day, street(NEON));
            let to = b.look(TO_SIGN.0, TO_SIGN.1);
            after(&mut b, &to, 50)
        });
        println!("day {day}: held {:.2}, not {:.2}", light[0], light[1]);
        if day >= 0.15 {
            assert!((light[0] - light[1]).abs() < 0.02, "by day {light:?}");
        }
        assert!(light[0] < light[1] + 0.1, "{light:?}");
        assert!(last.is_none_or(|l| light[0] - l[0] < (light[1] - l[1]).max(0.0) + 0.1), "brighter as the day goes: {last:?} {light:?}");
        last = Some(light);
    }
}

/// By full day outside, the sign in view, the picture is the one without it, to the bit.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn the_day_is_as_it_was() {
    let words = [Way::Simple, Way::Glowing].map(|way| {
        let mut b = Bench::of(way, 1.0, street(NEON));
        let to = b.look(TO_SIGN.0, TO_SIGN.1);
        (0..20).for_each(|_| b.go(&to, false));
        b.words.clone()
    });
    assert!(words[0].iter().any(|w| *w != 0) && words[0] == words[1]);
}

/// A lamp-lit room by night: as it was, its glowing lamp in view.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn a_room_is_as_it_was() {
    for power in [4.0, LAMP] {
        let light = [Way::Simple, Way::Glowing].map(|way| {
            let mut b = Bench::of(way, NIGHT, lamp_house(power));
            let seen = b.look([4.0, -3.4, 1.6], 90.0);
            after(&mut b, &seen, 60);
            middle(&b, &seen, Some(true))
        });
        println!("a room, a lamp of {power}: held {:.3}, not {:.3}", light[0], light[1]);
        assert!((light[0] - light[1]).abs() < 0.08, "{light:?}");
    }
}

/// On foot from the street into a room with a sign in its window (`within`) or on the wall beside it: the light of the
/// room, of the street and the greatest step from one frame to the next.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn on_foot_into_a_shop_with_a_sign() {
    for within in [true, false] {
        let walk = |way: Way| {
            let mut s = lamp_house(4.0);
            s.glow.push((s.solids.len(), NEON));
            s.solids.push(if within { Solid([2.6, 4.9, 1.7], [4.1, 5.0, 2.2], 0.3) } else { Solid([4.7, 5.22, 1.4], [6.2, 5.35, 2.2], 0.3) });
            let mut b = Bench::of(way, DEEP_NIGHT, s);
            let (mut last, mut step, mut street, mut n) = (None::<f32>, 0.0f32, 0.0, 0);
            // (Through the wall under the window: from 5 m before it to the middle of the room, in 2 s.)
            for i in 0..=90 {
                let f = (i as f32 - 30.0).clamp(0.0, 60.0) / 60.0;
                let seen = b.look([3.3, 10.2 - 9.0 * f, 1.6], -90.0);
                let now = after(&mut b, &seen, 1);
                if i > 30 {
                    step = step.max(last.map_or(0.0, |l| (now - l).abs()));
                }
                if i == 30 {
                    (street, n) = (now, n + 1);
                }
                last = Some(now);
            }
            assert_eq!(n, 1);
            (street, last.unwrap(), step)
        };
        let (held, whole) = (walk(Way::Simple), walk(Way::Glowing));
        println!("a sign {}: (before it in the street, in the room, greatest step) held {held:.2?}, not {whole:.2?}", if within { "in the window" } else { "on the wall outside" });
        assert!(held.2 < whole.2 + 0.15, "a greater step with it: {held:?} {whole:?}");
    }
}

/// A fire on the ground: what glows is held, and the light it throws as a lamp of the title is there as before.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::signs"]
fn a_fires_own_light_is_there() {
    let light = |way: Way, fire: bool| {
        let mut s = street(0.0);
        if fire {
            s.lamps.push(([-4.0, 0.0, 1.0], 6.0));
            s.glow.push((s.solids.len(), 200.0));
            s.solids.push(Solid([-4.3, -0.3, 0.1], [-3.7, 0.3, 1.2], 0.3));
        }
        let mut b = Bench::of(way, DEEP_NIGHT, s);
        let to = b.look(TO_SIGN.0, TO_SIGN.1);
        after(&mut b, &to, 60)
    };
    let (none, held, whole) = (light(Way::Simple, false), light(Way::Simple, true), light(Way::Glowing, true));
    println!("no fire {none:.2}, a fire held {held:.2}, not {whole:.2}");
    assert!(held > none + 0.3 && held < whole);
}

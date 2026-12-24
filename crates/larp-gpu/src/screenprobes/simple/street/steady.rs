//! The normal light as it is traced now against the old way ([`Way::Before`]), on Windows' software device: a still camera's
//! light from frame to frame, the order of the lists, and more probes than they hold.

use super::rooms::{LAMP, NIGHT, WINDOW, lamp_house};
use super::*;

const LOOK: (V3, f32) = ([4.0, -3.4, 1.6], 90.0);

/// The house by day, the window its opening, or by night with a lamp.
fn room(way: Way, night: bool) -> Bench {
    let mut b = Bench::on(Card::software(), way, if night { NIGHT } else { 1.0 }, if night { lamp_house(LAMP) } else { house() });
    b.openings = vec![WINDOW];
    b
}
/// The same with the trace's `text`, where one is given.
fn with_text(mut b: Bench, text: &str) -> Bench {
    b.traced = Some(traced::Traced::new(&b.card.device, &b.card.pass.root, &b.card.pass.root_bytes, text).expect("the trace"));
    b
}
/// The trace's text with its lists read from the other end.
fn backwards() -> String {
    let text = source_with(true, false, &NOW);
    let line = "    uint nth = probe_of(gid);";
    assert_eq!(text.matches(line).count(), 1);
    text.replace(line, "    uint nth = sky.Load(LISTS_AT + TRACE_KIND * 4) - 1 - probe_of(gid);")
}

struct Run {
    /// Every frame's words of the probes' light.
    words: Vec<Vec<u32>>,
    /// The mean, the 95th of 100 and the greatest of its changes from frame to frame, and the 95th of 100 changes of the
    /// probe that changes the most (all as shares of the mean).
    level: f32,
    mean: [f32; 2],
    worst: f32,
}
fn still(mut b: Bench, frames: usize) -> Run {
    let seen = b.look(LOOK.0, LOOK.1);
    (0..60).for_each(|_| b.go(&seen, false));
    let runs: Vec<(Vec<u32>, Vec<f32>)> = (0..frames).map(|_| (b.go(&seen, false), b.words.clone(), b.means.clone())).map(|r| (r.1, r.2)).collect();
    let at: Vec<usize> = (0..PROBES as usize).filter(|i| seen.at[*i].is_some()).collect();
    let mean = |m: &[f32]| at.iter().map(|i| m[*i]).sum::<f32>() / at.len() as f32;
    let level = runs.iter().map(|r| mean(&r.1)).sum::<f32>() / frames as f32;
    let changes = |of: &dyn Fn(&[f32]) -> f32| {
        let mut c: Vec<f32> = runs.windows(2).map(|w| (of(&w[1].1) - of(&w[0].1)).abs() / level).collect();
        c.sort_by(f32::total_cmp);
        [c[c.len() * 95 / 100], c[c.len() - 1]]
    };
    let worst = at.iter().map(|&i| changes(&|m| m[i])[0]).fold(0.0, f32::max);
    Run { level, mean: changes(&mean), worst, words: runs.into_iter().map(|r| r.0).collect() }
}

/// A still room by day and by night for 300 frames: the light is no less steady than the old way's, on the mean and at the
/// place that changes the most, and as bright.
#[test]
#[ignore = "takes minutes: cargo test --release -p larp-gpu --lib -- --ignored --nocapture a_still_room_is_as_steady"]
fn a_still_room_is_as_steady_as_before() {
    let goes: usize = std::env::var("LARP_TEST_GOES").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for night in [false, true] {
        let mut all: Vec<(&str, Vec<Run>)> = vec![("before", vec![]), ("now", vec![]), ("now, the lists backwards", vec![])];
        for _ in 0..goes {
            for (what, runs) in &mut all {
                let b = match *what {
                    "before" => room(Way::Before, night),
                    "now" => room(Way::Now, night),
                    _ => with_text(room(Way::Now, night), &backwards()),
                };
                runs.push(still(b, 300));
                let r = runs.last().unwrap();
                println!("night {night}, {what}: the mean {:.5}, its change a frame p95 {:.4}, most {:.4}; the worst place's p95 {:.4}", r.level, r.mean[0], r.mean[1], r.worst);
            }
        }
        let first = &all[0].1[0];
        for (what, runs) in &all {
            for r in runs {
                let same = r.words.iter().zip(&first.words).take_while(|(a, b)| a == b).count();
                println!("night {night}, {what}: the first {same} of 300 frames are the first run's bit for bit");
            }
        }
        let of = |i: usize, f: &dyn Fn(&Run) -> f32| all[i].1.iter().map(f).sum::<f32>() / goes as f32;
        for i in [1, 2] {
            assert!((of(i, &|r| r.level) / of(0, &|r| r.level) - 1.0).abs() < 0.02, "another level");
            assert!(of(i, &|r| r.mean[0]) < 1.15 * of(0, &|r| r.mean[0]), "less steady on the mean");
            assert!(of(i, &|r| r.worst) < 1.15 * of(0, &|r| r.worst), "less steady at the worst place");
        }
    }
}

/// The room by day looked round in, then towards the floor in the sun and away from it: the light settles where the old
/// way's does. It is not the same from run to run in either (what is kept by place takes the light of whichever group
/// comes last), so on one processor alone, where the order is one, the two can be compared to the bit.
#[test]
#[ignore = "takes minutes: cargo test --release -p larp-gpu --lib -- --ignored --nocapture the_light_settles_where_it_did"]
fn the_light_settles_where_it_did() {
    let goes: usize = std::env::var("LARP_TEST_GOES").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let mut all = [Vec::new(), Vec::new()];
    for _ in 0..goes {
        for (way, all) in [Way::Before, Way::Now].into_iter().zip(&mut all) {
            let mut b = room(way, false);
            for v in normal::VIEWS {
                let seen = b.look(v.1, v.2);
                (0..30).for_each(|_| b.go(&seen, false));
            }
            let settled = [90.0, -90.0f32, 90.0].map(|yaw| {
                let seen = b.look([3.6, 0.6, 1.6], yaw);
                let mean = |b: &mut Bench| (b.go(&seen, false), b.means.iter().sum::<f32>() / PROBES as f32).1;
                (0..80).for_each(|_| b.go(&seen, false));
                (0..16).map(|_| mean(&mut b)).sum::<f32>() / 16.0
            });
            println!("{way:?}: settled {settled:.5?}");
            all.push(settled);
        }
    }
    let of = |i: usize, k: usize| all[i].iter().map(|s: &[f32; 3]| s[k]).sum::<f32>() / goes as f32;
    for k in 0..3 {
        let share = of(1, k) / of(0, k);
        println!("look {k}: {share:.4} of the old way's");
        assert!((share - 1.0).abs() < 0.03, "look {k}: {share:.4} of the old way's light");
    }
}

/// What a trace works from, kept from a bench after some frames.
struct State {
    sky: Vec<u8>,
    occ: Vec<u8>,
    store: Vec<u8>,
    words: Vec<u32>,
    means: Vec<f32>,
}
fn state(b: &mut Bench, seen: &Seen) -> State {
    (0..12).for_each(|_| b.go(seen, false));
    let store = &b.store.as_ref().expect("the store").0;
    State {
        sky: b.card.read(&b.sky, 0, SKY_BYTES),
        occ: b.card.read(&b.occ, 0, OCC_BYTES as u64),
        store: b.card.read(store, 0, 163_840 * 64 + 512),
        words: b.words.clone(),
        means: b.means.clone(),
    }
}
/// The light and the ray's length of every texel of every probe, traced from `s` by `b`, whose tiles have `sets` probes. Of
/// many a probe in 256 is placed, all through them: the software device gives up on a trace of seconds.
fn texels(b: &mut Bench, s: &State, sets: u32) -> Vec<u8> {
    let mut seen = b.look(LOOK.0, LOOK.1);
    seen.records = seen.records.repeat(sets as usize);
    if sets > 1 {
        seen.records.chunks_exact_mut(3).enumerate().filter(|(p, _)| p % 256 != 7).for_each(|(_, r)| r[1] = (-1.0f32).to_bits());
    }
    (b.sets, b.frame, b.words, b.means) = (sets, 13, s.words.clone(), s.means.clone());
    b.before = Some(seen.lit.clone());
    (b.sky, b.occ) = (b.card.buffer(&s.sky), b.card.buffer(&s.occ));
    b.store.as_mut().expect("the store").0 = b.card.buffer(&s.store);
    b.passes.retain(|p| p.1 == TRACED);
    b.texels = Some(Vec::new());
    b.go(&seen, false);
    let mut t = b.texels.take().expect("the texels");
    t.truncate((PROBES * sets * 512) as usize);
    t
}
/// What the trace leaves for the frames to come but the texels: the sky's buffer (without the trace's own part) and the
/// probes' light.
fn left(b: &Bench) -> (Vec<u8>, Vec<u32>) {
    (b.card.read(&b.sky, 0, SKY_BYTES - traced::BYTES), b.words.clone())
}
/// How many texels are not the same, and by how much their light is off at the most.
fn apart(a: &[u8], b: &[u8]) -> (usize, f32) {
    let light = |t: &[u8]| {
        let w = u32::from_le_bytes([t[0], t[1], t[2], t[3]]);
        (w >> 9 & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24)
    };
    assert_eq!(a.len(), b.len());
    let off: Vec<f32> = a.chunks_exact(8).zip(b.chunks_exact(8)).filter(|(a, b)| a != b).map(|(a, b)| (light(a) - light(b)).abs() / light(a).max(light(b)).max(1e-6)).collect();
    (off.len(), off.iter().copied().fold(0.0, f32::max))
}

/// The order of the lists, another each frame, changes nothing: read from their other end they give every ray the same
/// light, and leave the frames to come the same. So does the trace over all probes, taken where there are more than the
/// lists hold (a picture past 4K), and the old way.
#[test]
#[ignore = "takes minutes: cargo test --release -p larp-gpu --lib -- --ignored --nocapture the_lists_order_and_length"]
fn the_lists_order_and_length_do_not_matter() {
    let held = |n: u32| {
        let text = source_with(true, false, &NOW);
        let line = "static const uint LISTED = 131072;";
        assert_eq!(text.matches(line).count(), 1);
        text.replace(line, &format!("static const uint LISTED = {n};"))
    };
    for night in [false, true] {
        let mut b = room(Way::Now, night);
        let seen = b.look(LOOK.0, LOOK.1);
        let s = state(&mut b, &seen);
        let now = texels(&mut b, &s, 1);
        println!("night {night}: {} probes placed", seen.at.iter().flatten().count());
        for (what, text) in [("the lists backwards", Some(backwards())), ("more probes than the lists hold", Some(held(1024))), ("the old way", None)] {
            let mut other = match &text {
                Some(text) => with_text(room(Way::Now, night), text),
                None => room(Way::Before, night),
            };
            let off = apart(&now, &texels(&mut other, &s, 1));
            println!("night {night}, {what}: {off:?} texels are others");
            assert!(off.0 == 0 && left(&b) == left(&other), "{what}: another light");
        }
    }
}

/// 132,600 probes, more than the lists hold: each that is placed has its light, the old way's.
#[test]
#[ignore = "takes minutes: cargo test --release -p larp-gpu --lib -- --ignored --nocapture past_the_lists"]
fn past_the_lists_every_probe_is_traced() {
    let mut b = room(Way::Now, false);
    let seen = b.look(LOOK.0, LOOK.1);
    let s = state(&mut b, &seen);
    let (many, before) = (texels(&mut b, &s, 65), texels(&mut room(Way::Before, false), &s, 65));
    let lit: Vec<usize> = many.chunks_exact(512).enumerate().filter(|(_, p)| p.iter().any(|x| *x != 0)).map(|(p, _)| p).collect();
    println!("{} probes with light, the last {}; {:?} texels are others than the old way's", lit.len(), lit[lit.len() - 1], apart(&many, &before));
    assert!(lit.len() > 400 && lit[lit.len() - 1] > 131_072, "probes without light");
    assert!(many == before, "another light than the old way's");
}

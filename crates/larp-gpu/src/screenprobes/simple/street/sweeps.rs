//! The slots of the light kept: what is too old goes before their clock comes round, what is still read stays; and what each pass of the
//! simple light takes on the card, that sweep among them.

use super::rooms::{NIGHT, lamp_house};
use super::skips::afresh;
use super::*;

const DEEP: f32 = 0.000_01;
/// The first slot's byte in `sky`, how many there are, the clock's word (the shader's `KEPT_AT`, `KEPT_SLOTS`, `KEPT_CLOCK`).
fn slots() -> (usize, usize, usize) {
    let lamp: usize = super::super::text(true, false, false).split("static const uint LAMP_AT = ").nth(1).and_then(|t| t.split(';').next()).map(|t| t.split('+').map(|n| n.trim().trim_end_matches('u').split('*').map(|n| n.trim().parse::<usize>().expect("a number")).product::<usize>()).sum()).expect("LAMP_AT");
    (lamp + 96, 64 * 64 * 64 * 6, 2048 + 52)
}
const SWEEP: &str = "    kept_swept(gi);\n";

/// Every slot full, four ages by turns: seen now, just still read, just too old, almost round. In 1,536 frames the last two are gone from all
/// of them, and the others are as they were to the bit; also where the clock comes round (2,046 to 2,049 steps), and where the pass runs in
/// every other frame alone.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::sweeps"]
fn a_full_table_loses_what_is_too_old_and_no_more() {
    for (now, every) in [(5000, 1), (5000, 2), (2045, 1), (2046, 1), (2047, 1), (2048, 1), (2049, 1), (4093, 2), (4094, 1)] {
        println!("at step {now}, in one frame of {every}");
        swept(now, every);
    }
}
fn swept(now: u32, every: usize) {
    let (at, count, clock) = slots();
    let mut b = Bench::of(Way::Simple, DEEP, scene());
    // (The means' pass alone, which sweeps; and time all but stands.)
    let means = b.card.pso(&tried(super::super::mended().to_owned() + &super::super::text(true, false, false)), s!("kept_means"));
    b.passes = vec![(means, [1, 1, 1], true)];
    b.ticks = 0.0001;
    let mut sky = b.card.read(&b.sky, 0, SKY_BYTES);
    sky[clock..clock + 4].copy_from_slice(&((now - 1) as f32 * 8.0 + 1.0).to_le_bytes());
    sky[clock + 4..clock + 8].copy_from_slice(&0u32.to_le_bytes());
    let ages = [0u32, 450, 451, 2040];
    let word = |i: usize| ((now + 2047 - ages[i % 4]) % 2047 + 1) << 21 | (i as u32 & 0xfffff);
    for i in 0..count {
        sky[at + i * 8..at + i * 8 + 4].copy_from_slice(&(0x8000_0101u32 + i as u32 % 97).to_le_bytes());
        sky[at + i * 8 + 4..at + i * 8 + 8].copy_from_slice(&word(i).to_le_bytes());
    }
    let full = sky.clone();
    b.sky = b.card.buffer(&sky);
    let seen = b.look(AWAY.0, AWAY.1);
    let held = |b: &Bench| {
        let sky = b.card.read(&b.sky, 0, SKY_BYTES);
        let (mut lost, mut left, mut changed) = (0usize, 0usize, 0usize);
        for i in 0..count {
            let [was, is] = [&full, &sky].map(|s| &s[at + i * 8..at + i * 8 + 8]);
            let gone = is.iter().all(|b| *b == 0);
            if i % 4 < 2 { lost += usize::from(gone); changed += usize::from(!gone && was != is); } else { left += usize::from(!gone); }
        }
        (lost, left, changed)
    };
    for frames in [768, 768] {
        for _ in 0..frames {
            b.go(&seen, false);
            b.frame += every as u32 - 1;
        }
        let (lost, left, changed) = held(&b);
        println!("  of {count} slots, half of them live: live ones lost {lost}, changed {changed}; too old and still there {left}");
        assert_eq!((lost, changed), (0, 0), "live light is gone");
    }
    assert_eq!(held(&b).1, 0, "what is too old is still there after a whole sweep");
}

/// Each pass of the simple light on its own, at 1920 x 1072 with 8,160 probes: two seconds of the same first, then all of them there and back
/// twice. A row whose halves are over 5 % apart does not count. Prints, checks nothing.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::sweeps"]
fn what_each_pass_of_the_simple_light_takes() {
    let text = super::super::mended().to_owned() + super::super::glare::define(true) + &super::super::levels(super::super::room::left()) + &super::super::text(true, false, false);
    let still = { let t = text.replace("\r\n", "\n"); assert_eq!(t.matches(SWEEP).count(), 1); t.replace(SWEEP, "") };
    for (what, of, day, (eye, yaw)) in [("street, night", scene as fn() -> Scene, DEEP, AWAY), ("room with a lamp, night", || lamp_house(4.0), NIGHT, ([3.2, 0.6, 1.6], 90.0)), ("street, day", scene, 1.0, AWAY)] {
        let mut b = Bench::of(Way::Simple, day, of());
        let mut s = of();
        if day == DEEP { s.lamp = Some(([-1.0, 6.5, 4.5], 20.0)); }
        afresh(&mut b, day, s, 0.0);
        let mut seen = b.look(eye, yaw);
        (0..30).for_each(|_| b.go(&seen, false));
        seen.records = seen.records.repeat(4);
        b.sets = 4;
        let whole = b.passes.clone();
        let one = |t: &str, entry, groups| vec![(b.card.pso(t, entry), groups, true)];
        let kept = kept::Kept::groups((W, H), false);
        let g = |k: usize| [kept[k].0, kept[k].1, 1];
        let rows: Vec<(&str, Vec<_>)> = vec![
            ("all of it", whole),
            ("kept_find", one(&text, s!("kept_find"), g(0))),
            ("kept_means", one(&text, s!("kept_means"), g(1))),
            ("kept_means without the sweep", one(&still, s!("kept_means"), g(1))),
            ("kept_air", one(&text, s!("kept_air"), g(2))),
            ("simple_probes", one(&text, s!("simple_probes"), [PROBES * 4, 1, 1])),
        ];
        // (So many of each in a list that it runs for a quarter of a second or so.)
        let mut times = vec![0u32; rows.len()];
        for (i, (_, passes)) in rows.iter().enumerate() {
            (b.passes, b.repeat) = (passes.clone(), 50);
            b.go(&seen, false);
            times[i] = (250.0 / b.took.max(0.002)).clamp(50.0, 4000.0) as u32;
        }
        let begun = std::time::Instant::now();
        (b.passes, b.repeat) = (rows[0].1.clone(), times[0]);
        while begun.elapsed().as_secs_f32() < 2.0 {
            b.go(&seen, false);
        }
        let mut took = vec![Vec::new(); rows.len()];
        for round in 0..4 {
            for k in 0..rows.len() {
                let i = if round % 2 == 0 { k } else { rows.len() - 1 - k };
                (b.passes, b.repeat) = (rows[i].1.clone(), times[i]);
                b.go(&seen, false);
                took[i].push(b.took);
            }
        }
        println!("{what}, {} probes", PROBES * 4);
        for ((name, _), t) in rows.iter().zip(&took) {
            let (a, z) = ((t[0] + t[1]) / 2.0, (t[2] + t[3]) / 2.0);
            println!("  {name}: {a:.4} and {z:.4} ms{}", if (a / z - 1.0).abs() > 0.05 { ": the halves do not agree, it does not count" } else { "" });
        }
    }
}

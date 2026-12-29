//! Small work left out of the light's passes, each against the form it had, over the synthetic street: the same words to the bit, and
//! the card's time of both.

use super::*;

type Swaps = &'static [(&'static str, &'static str)];

/// The text with each swap made, each standing there once.
fn swapped(text: String, swaps: Swaps) -> String {
    let mut text = text.replace("\r\n", "\n");
    for (now, other) in swaps {
        assert_eq!(text.matches(now).count(), 1, "{now}");
        text = text.replace(now, other);
    }
    text
}
/// The street's passes as they were: every cell and group read by day too.
const READ_BY_DAY: Swaps = &[("    [branch] if (night) {\n        head = ", "    {\n        head = "), ("    [branch] if (night > 0) {\n        a = ", "    {\n        a = ")];

/// `run`'s milliseconds as it was and leaner (`true`), each so many times in turn after one of each that does not count.
fn by_turns(times: usize, mut run: impl FnMut(bool) -> f64) -> [Vec<f64>; 2] {
    run(false);
    run(true);
    let mut took = [Vec::new(), Vec::new()];
    for _ in 0..times {
        for lean in [false, true] {
            took[usize::from(lean)].push(run(lean));
        }
    }
    took.each_mut().map(|t| {
        t.sort_by(f64::total_cmp);
        std::mem::take(t)
    })
}
/// The middle of each side with its spread (the middle half's width), and whether the gain is more than that.
fn said(took: &[Vec<f64>; 2]) -> String {
    let of = |t: &[f64]| (t[t.len() / 2], t[t.len() * 3 / 4] - t[t.len() / 4]);
    let ((was, spread), (is, its)) = (of(&took[0]), of(&took[1]));
    let more = was - is > spread.max(its);
    format!("{was:.4} ms (spread {spread:.4}) as it was, {is:.4} ms (spread {its:.4}) leaner: {:+.4} ms, {}", is - was, if more { "a gain" } else { "NO gain past the spread" })
}

/// A bench that has stood in the street by night, and the sky's words it left.
fn stood(card: Card, sets: u32) -> (Bench, Seen, Vec<u8>) {
    let mut b = Bench::with(card, &text(true), true, NIGHT);
    let mut seen = b.look(FULL, STREET.0, STREET.1);
    b.stay(&seen, 6);
    let words = b.card.read(&b.sky, 0, SKY_BYTES);
    seen.records = seen.records.repeat(sets as usize);
    (b.sets, b.still) = (sets, true);
    (b, seen, words)
}

/// By night and by day, with the light held and not: the street's three passes leave the same words in the sky's buffer whether they read
/// the cells by day or not.
#[test]
fn the_streets_cells_unread_by_day_change_nothing() {
    let _one = crate::softdevice::one();
    let (mut b, seen, words) = stood(Card::software(), 1);
    let ways = [READ_BY_DAY, &[]].map(|swaps| {
        let text = swapped(text(true), swaps);
        super::super::STEPS.map(|(entry, groups)| (b.card.pso(&text, entry), [groups, 1, 1]))
    });
    let (means, frame) = (b.means.clone(), b.frame);
    for (sky, held) in [(NIGHT, false), (DAY, false), (DAY, true)] {
        b.cube = cube(&b.card, sky);
        b.bits = if held { HY_HOLD } else { 0 };
        let [was, is] = ways.each_ref().map(|passes| {
            (b.sky, b.passes) = (b.card.buffer(&words), passes.to_vec());
            (b.means, b.frame) = (means.clone(), frame);
            b.stay(&seen, 2);
            b.card.read(&b.sky, 0, SKY_BYTES)
        });
        let differ = |a: &[u8], b: &[u8]| a.chunks_exact(4).zip(b.chunks_exact(4)).filter(|(a, b)| a != b).count();
        println!("sky {sky}, held {held}: {} words written, {} differ", differ(&words, &was), differ(&was, &is));
        assert_eq!(differ(&was, &is), 0, "sky {sky}, held {held}: other words");
        assert_eq!(differ(&words, &was) > 1000, sky == NIGHT, "by night the cells and the levels are written");
        assert_eq!(differ(&words, &was) == 0, held, "by day the head alone is, unless the light is held");
    }
}

/// The card's time of the street's three passes, by day and by night.
#[test]
#[ignore = "a bench: LARP_ROOT_CHECK=0 cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_the_street_costs_by_day"]
fn what_the_street_costs_by_day() {
    let (mut b, seen, _) = stood(Card::new(), 1);
    let ways = [READ_BY_DAY, &[]].map(|swaps| {
        let text = swapped(text(true), swaps);
        super::super::STEPS.map(|(entry, groups)| (b.card.pso(&text, entry), [groups, 1, 1]))
    });
    b.repeat = 500;
    for sky in [DAY, NIGHT] {
        b.cube = cube(&b.card, sky);
        let took = by_turns(9, |lean| {
            b.passes = ways[usize::from(lean)].to_vec();
            b.stay(&seen, 1);
            b.took
        });
        println!("the street's passes, sky {sky}: {}", said(&took));
    }
}

/// `lamp_level` as it was: the rooms' sums made and added up whether anything is counted there or not.
const ROOMS_ALWAYS: Swaps = &[
    ("        if (inside && !of_rooms) continue;", "        if (inside && (hygiene & (1u << 27)) != 0) continue;"),
    ("    bool of_rooms = (hygiene & (1u << 27)) == 0;", "    const bool of_rooms = true;"),
];

/// The lamps' level and all that is kept beside it are the same words whether the rooms' sums are left out where the light by place serves
/// the rooms or not: with it and without, each probe's light capped and not, by night and at dusk. The probes' light and side are made
/// up: this street has neither a list of lamps nor a room.
#[test]
fn the_lamps_level_without_the_rooms_sums_is_the_same() {
    const MADE_UP: Swaps = &[
        ("[branch] if (lamp_term_on()) e = lamps_at(pos, n, inside, pixel);", "e = abs(n) + frac(abs(pos)) * (p % 7 == 0 ? 90 : 2);"),
        ("        bool inside = (st & stencil_bits) != 0;\n#ifdef KEPT_LIGHT", "        bool inside = (p & 3) == 1;\n#ifdef KEPT_LIGHT"),
    ];
    /// The two levels, their age, the openings' level and its sums, and the first of them.
    const FROM: usize = 256 + 64 * 64 * 16;
    const LEVELS: usize = 80;
    let _one = crate::softdevice::one();
    let (mut b, seen, mut words) = stood(Card::software(), 1);
    let ways = [ROOMS_ALWAYS, &[]].map(|swaps| {
        let defined = ["OCC_OWN", "OCC_START", "OCC_THIN", "OCC_NO_BODIES", "KEPT_LIGHT", "STREET_LIGHT", "LAMP_REST"];
        vec![(b.card.pso(&swapped(swapped(source_with(true, false, &defined), MADE_UP), swaps), s!("lamp_level")), [1, 1, 1])]
    });
    let before: [f32; 16] = [3.0, 2.0, 1.0, 0.3, 9.0, 7.0, 4.0, 0.4, 0.0, 1.0, 0.0, 0.0, 0.5, 0.4, 0.3, 1.0];
    for (i, v) in before.into_iter().enumerate() {
        words[FROM + i * 4..][..4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, n) in [90_000u32, 80_000, 70_000, 40].into_iter().enumerate() {
        words[FROM + 64 + i * 4..][..4].copy_from_slice(&n.to_le_bytes());
    }
    let (means, frame) = (b.means.clone(), b.frame);
    for (kept, cap, sky) in [true, false].into_iter().flat_map(|k| [true, false].map(|c| (k, c))).flat_map(|(k, c)| [NIGHT, 7.0].map(|s| (k, c, s))) {
        // (`on` sets the bits of the light by place and of the street.)
        (b.on, b.cube) = (kept, cube(&b.card, sky));
        b.bits = 1 << 16 | lampterm::HY_ALBEDO | if cap { HY_LAMP_OUTLIER } else { 0 };
        let [was, is] = ways.each_ref().map(|passes| {
            (b.sky, b.passes) = (b.card.buffer(&words), passes.clone());
            (b.means, b.frame) = (means.clone(), frame);
            b.stay(&seen, 2);
            b.card.read(&b.sky, 0, SKY_BYTES)
        });
        let of = |w: &[u8]| -> Vec<f32> { w[FROM..][..LEVELS - 16].chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect() };
        println!("kept {kept}, capped {cap}, sky {sky}: {:?}", of(&is));
        assert!(was == is, "kept {kept}, capped {cap}, sky {sky}: {:?} was {:?}", of(&is), of(&was));
        // At rest (the light by place, full night) neither is worked out; else the outside is, and the rooms only without that light.
        assert_eq!(of(&is)[..3] == before[..3], kept, "the rooms' level");
        assert_eq!(of(&is)[4..7] == before[4..7], kept && sky == NIGHT, "the outside's level");
    }
}

/// The card's time of the lamps' level at dusk, where the light by place serves the rooms.
#[test]
#[ignore = "a bench: LARP_ROOT_CHECK=0 cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_the_rooms_sums_cost"]
fn what_the_rooms_sums_cost() {
    let (mut b, seen, _) = stood(Card::new(), 4);
    let ways = [ROOMS_ALWAYS, &[]].map(|swaps| vec![(b.card.pso(&swapped(text(true), swaps), s!("lamp_level")), [1, 1, 1])]);
    b.cube = cube(&b.card, 7.0);
    b.repeat = 500;
    for cap in [true, false] {
        b.bits = 1 << 16 | lampterm::HY_ALBEDO | if cap { HY_LAMP_OUTLIER } else { 0 };
        let took = by_turns(9, |lean| {
            b.passes = ways[usize::from(lean)].clone();
            b.stay(&seen, 1);
            b.took
        });
        println!("the lamps' level, capped {cap}: {}", said(&took));
    }
}

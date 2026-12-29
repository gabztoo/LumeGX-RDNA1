//! The flat fill: one light for a place, from wherever it is seen, walked past, and by a door.

use super::*;

const DOOR: [V3; 4] = [[2.3, 5.07, 0.1], [4.4, 5.07, 0.1], [4.4, 5.07, 2.3], [2.3, 5.07, 2.3]];
/// The house with a door to the street in the window's place.
fn open_house() -> Bench {
    let mut s = house();
    s.solids.remove(9);
    let mut b = Bench::of(Way::Flat, 1.0, s);
    b.openings = vec![DOOR];
    b
}
/// The light words of the probes by what may decide them: their surface's normal and whether the title marks it as a room's.
type Words = std::collections::BTreeMap<(u32, bool), std::collections::BTreeSet<u32>>;

/// Each probe of `seen` into `words`; and those within a metre of `place` on the level ground about it into `about`.
fn told(b: &Bench, seen: &Seen, place: V3, words: &mut Words, about: &mut Vec<u32>) {
    for (i, at) in seen.at.iter().enumerate() {
        let Some((p, n)) = *at else { continue };
        let inside = b.scene.rooms.iter().any(|(lo, hi)| (0..3).all(|k| (lo[k]..hi[k]).contains(&(p[k] + 0.02 * n[k]))));
        words.entry((seen.records[i * 3 + 2], inside)).or_default().insert(b.words[i]);
        let off = along(p, place, -1.0);
        if n[2] > 0.9 && dot(off, off) < 1.0 {
            about.push(b.words[i]);
        }
    }
}
/// A camera `far` metres from `place` that way about it, a figure's height up, looking at it; none inside a solid.
fn from(b: &Bench, place: V3, far: f32, turn: f32) -> Option<Seen> {
    let (s, c) = turn.to_radians().sin_cos();
    let eye = [place[0] + far * c, place[1] + far * s, place[2] + 1.6];
    let solid = b.scene.solids.iter().any(|Solid(lo, hi, _)| (0..3).all(|k| (lo[k] - 0.1..hi[k] + 0.1).contains(&eye[k])));
    (!solid).then(|| b.look_down(eye, turn + 180.0, (1.6 / far).atan().to_degrees()))
}
fn one_light(name: &str, words: &Words) {
    for ((n, inside), l) in words {
        assert!(l.len() == 1, "{name}: normal {n:#x}, inside {inside}: {} lights, {:.3?}", l.len(), l.iter().take(6).map(|w| colour_of(*w)).collect::<Vec<_>>());
    }
}

/// The same places from 2 to 20 m away and from eight sides have the same light to the bit, in the first frame a camera sees them and
/// in later ones: in the open, under an awning, by a wall, in a room by its open door, by day and by night.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::flat"]
fn a_place_has_one_light_from_everywhere() {
    let night = |mut b: Bench| {
        b.cube = cube(&b.card, 0.000002, 0.0, false);
        b
    };
    let street = || Bench::new(Way::Flat, 1.0);
    let rows: [(&str, Bench, V3); 6] = [
        ("the open street", street(), [-1.0, 0.0, 0.1]),
        ("under the awning", street(), [4.2, 3.2, 0.1]),
        ("by the wall", street(), [6.0, -2.0, 0.1]),
        ("in a room by its door", open_house(), [3.3, 4.0, 0.1]),
        ("under the awning by night", night(street()), [4.2, 3.2, 0.1]),
        ("in the room by night", night(open_house()), [3.3, 4.0, 0.1]),
    ];
    for (name, mut b, place) in rows {
        let (mut words, mut about, mut views, mut near) = (Words::new(), Vec::new(), 0, 0);
        for far in [2.0, 6.0, 10.0, 14.0, 20.0] {
            for side in 0..8 {
                let Some(seen) = from(&b, place, far, 45.0 * side as f32 + 10.0) else { continue };
                let had = about.len();
                for _ in 0..3 {
                    b.go(&seen, false);
                    told(&b, &seen, place, &mut words, &mut about);
                }
                views += 1;
                near += usize::from(about.len() > had);
            }
        }
        about.sort_unstable();
        about.dedup();
        println!("{name}: seen in {near} of {views} views, {} light(s) {:.4?}", about.len(), about.iter().take(4).map(|w| colour_of(*w)[1] * K).collect::<Vec<_>>());
        assert!(near >= 6 && about.len() == 1 && colour_of(about[0])[1] > 0.0, "{name}");
        one_light(name, &words);
    }
}

/// Three hundred frames past the awning, a tenth of a metre each: no place's light takes a step.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::flat"]
fn a_walk_past_an_awning_moves_no_light() {
    let mut b = Bench::new(Way::Flat, 1.0);
    let (mut words, mut about, mut seen_in) = (Words::new(), Vec::new(), 0);
    for f in 0..300 {
        let y = -14.0 + 0.1 * f as f32;
        let seen = b.look([1.0, y, 1.7], 80.0 - 160.0 * f as f32 / 300.0);
        b.go(&seen, false);
        let had = about.len();
        told(&b, &seen, [4.2, 3.2, 0.1], &mut words, &mut about);
        seen_in += usize::from(about.len() > had);
    }
    about.sort_unstable();
    about.dedup();
    println!("the shade under the awning, seen in {seen_in} of 300 frames: {} light(s)", about.len());
    assert!(seen_in > 60 && about.len() == 1, "{about:x?}");
    one_light("the walk", &words);
}

/// Neither the light of the picture nor an opening the title draws has a part in it.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored simple::street::flat"]
fn the_picture_and_the_openings_have_no_part_in_it() {
    let mut b = open_house();
    let mut seen = b.look([3.0, -2.0, 1.7], 90.0);
    b.go(&seen, false);
    let at = b.words.clone();
    std::rc::Rc::get_mut(&mut seen.lit).map(|l| l.iter_mut().for_each(|l| l.0 *= 100.0));
    b.openings.clear();
    b.before = None;
    for _ in 0..4 {
        b.go(&seen, false);
        assert!(b.words == at);
    }
}

/// What it costs on this card.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored --nocapture simple::street::flat"]
fn what_it_costs() {
    for way in [Way::Flat, Way::Simple] {
        let mut b = Bench::new(way, 1.0);
        b.repeat = 20;
        let seen = b.look(FACING.0, FACING.1);
        let mut took: Vec<f64> = (0..12).map(|_| { b.go(&seen, false); b.took }).collect();
        took.sort_by(f64::total_cmp);
        println!("{way:?}: {:.3} ms a frame for {PROBES} probes", took[6]);
    }
}

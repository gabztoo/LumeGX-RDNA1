use super::*;
use crate::swrt::{tests as own, tree::tests::Chance};
use tree::Triangle;

/// A city of the title's as its hook has it: structures of plain memory, and both arrays.
pub(super) struct City {
    names: Vec<u64>,
    inputs: Vec<[u64; 3]>,
    shapes: Vec<Vec<Triangle>>,
    pub(super) arrays: [Vec<[u32; 16]>; ARRAYS],
    _held: Vec<Box<[u32; 14]>>,
}
const FIRST: u64 = 0x9_7000_0100;
/// A box of `half` metres with `cells` squared on each side, its corners moved a little so that no two triangles are one.
fn block(half: V, cells: usize, c: &mut Chance) -> Vec<Triangle> {
    let mut out = Vec::new();
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for side in [-1.0f32, 1.0] {
            let bumps: Vec<f32> = (0..(cells + 1) * (cells + 1)).map(|_| c.next(0.97, 1.0)).collect();
            let p = |i: usize, j: usize| -> V {
                let mut p = [0.0; 3];
                p[axis] = side * half[axis] * bumps[i * (cells + 1) + j];
                p[u] = half[u] * (2.0 * i as f32 / cells as f32 - 1.0);
                p[v] = half[v] * (2.0 * j as f32 / cells as f32 - 1.0);
                p
            };
            for i in 0..cells {
                for j in 0..cells {
                    out.extend([[p(i, j), p(i + 1, j), p(i + 1, j + 1)], [p(i, j), p(i + 1, j + 1), p(i, j + 1)]]);
                }
            }
        }
    }
    out
}
impl City {
    fn empty() -> City {
        City { names: Vec::new(), inputs: Vec::new(), shapes: Vec::new(), arrays: Default::default(), _held: Vec::new() }
    }
    fn add(&mut self, t: Vec<Triangle>) -> usize {
        let at = t.as_ptr() as u64;
        let d = Box::new([0, 0, 0, 0, 0, 6, 0, 3 * t.len() as u32, 0, 0, at as u32, (at >> 32) as u32, 12, 0]);
        self.inputs.push([1, 1, d.as_ptr() as u64]);
        self.names.push(FIRST + 0x100 * self.names.len() as u64);
        self.shapes.push(t);
        self._held.push(d);
        self.names.len() - 1
    }
    fn put(&mut self, far: bool, of: usize, at: V, turn: f32, mask: u32) {
        let (c, s) = (turn.cos(), turn.sin());
        let way = [c, -s, 0.0, at[0], s, c, 0.0, at[1], 0.0, 0.0, 1.0, at[2]];
        self.raw(far, self.names[of], way, mask);
    }
    fn raw(&mut self, far: bool, name: u64, way: Way, mask: u32) {
        let mut d: [u32; 16] = std::array::from_fn(|k| way.get(k).map_or(0, |v| v.to_bits()));
        (d[12], d[14], d[15]) = (mask << 24, name as u32, (name >> 32) as u32);
        self.arrays[usize::from(far)].push(d);
    }
    fn tell(&self, w: &mut Work, n: usize) {
        w.told(Told::Listed([self.names[n], 0], Raw::copied(self.inputs[n].as_ptr() as u64, false)));
        w.told(Told::Panes(self.names[n], vec![false]));
    }
    fn told(&self) -> Work {
        let mut w = work();
        (0..self.names.len()).for_each(|n| self.tell(&mut w, n));
        w
    }
    /// What stands so about a camera at `camera`, whose places are about it: those of the world, moved.
    fn seen(&self, camera: V) -> [Vec<[u32; 16]>; ARRAYS] {
        self.arrays.clone().map(|mut a| {
            for d in &mut a {
                for k in 0..3 {
                    d[4 * k + 3] = (f32::from_bits(d[4 * k + 3]) - camera[k]).to_bits();
                }
            }
            a
        })
    }
    /// The nearest thing a ray of `mask` meets, as the title goes: the near array, else the far one from the ball's edge on.
    fn meets(&self, camera: V, o: V, d: V, mask: u32) -> Option<f32> {
        let one = |far: usize, from: f32| {
            let mut best = f32::INFINITY;
            for i in self.arrays[far].iter().filter(|i| i[12] >> 24 & mask != 0) {
                let way: Way = std::array::from_fn(|k| f32::from_bits(i[k]));
                let (Some(n), Some(into)) = (self.names.iter().position(|&n| n == u64::from(i[14]) | u64::from(i[15]) << 32), tree::inverse(&way)) else { continue };
                let mut turn = into;
                [3, 7, 11].iter().for_each(|&k| turn[k] = 0.0);
                let (o, d) = (tree::carried(&into, o), tree::carried(&turn, d));
                for t in &self.shapes[n] {
                    if let Some(x) = tree::tests::meets(o, d, t).filter(|&x| x >= from && x < best) {
                        best = x;
                    }
                }
            }
            (best < f32::INFINITY).then_some(best)
        };
        let c: V = std::array::from_fn(|k| o[k] - camera[k]);
        let (b, inside) = ((0..3).map(|k| c[k] * d[k]).sum::<f32>(), BALL * BALL - (0..3).map(|k| c[k] * c[k]).sum::<f32>());
        one(0, 0.0).or_else(|| one(1, if inside > 0.0 { (b * b + inside).sqrt() - b } else { 0.0 }))
    }
}
fn work() -> Work {
    own::DRY.set(true);
    let mut w = Work::of_all();
    w.said = Some(Instant::now());
    w
}
fn round(w: &mut Work, arrays: &[Vec<[u32; 16]>; ARRAYS], camera: V) -> bool {
    *lock(&EYE) = Some((camera, Instant::now()));
    w.compared = Duration::ZERO;
    let third = [[0u32; 16]; 1];
    let at = |a: &[[u32; 16]]| (a.as_ptr() as u64, a.len() as u32);
    let tops = Tops { arrays: vec![at(&arrays[0]), at(&arrays[1]), at(&third)], held: None, cameras: [camera; 2], rooms: None };
    let whole = w.scene(&tops, Instant::now());
    lock(&PACKETS).clear();
    let s = w.whole.as_ref().expect("the whole");
    s.is_sound();
    for f in 0..ARRAYS {
        assert_eq!(s.counts.all[f] as usize, arrays[f].len());
        assert_eq!(s.counts.ours[f] + s.counts.out[f].iter().sum::<u32>(), s.counts.all[f], "each instance is in it, or said to be left out: {}", s.counts);
    }
    whole
}
/// Rounds until nothing waits any more.
fn settled(w: &mut Work, arrays: &[Vec<[u32; 16]>; ARRAYS], camera: V) -> usize {
    for n in 1..2000 {
        round(w, arrays, camera);
        let s = w.whole.as_ref().expect("the whole");
        if s.counts.of(Out::Waits) == 0 && s.asked.is_empty() && s.out == 0 {
            // (What went has its room again.)
            round(w, arrays, camera);
            return n;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let s = w.whole.as_ref().expect("the whole");
    let lacking: Vec<String> = w.known.iter().flatten().filter(|k| k.made.is_none()).map(|k| format!("[wanted {} of {}, size {}, tries {} {}, from {}, redo from {}, word {}]", k.wanted, w.round, k.size, k.tries, k.why, k.from, k.redo_from, k.panes.is_some())).collect();
    panic!("it never ends: {}; tight {}, {} asked, {} out, awaited {}, free {:?}; {lacking:?}", s.counts, s.tight, s.asked.len(), s.out, w.awaited, w.free.0);
}
/// What the tree on the card says of a ray, as `tree_beyond` goes on in it.
fn walked(camera: V, o: V, d: V, mask: u32) -> Option<f32> {
    own::written(|b| {
        let f = |at: usize| f32::from_bits(b[at]);
        let about: V = std::array::from_fn(|k| f(4 + k));
        let from: V = std::array::from_fn(|k| o[k] - about[k]);
        assert_eq!((f(3), f(7)), (FAR, FAR));
        tree::tests::walk_as(b, b[0], from, d, FAR, mask).or_else(|| {
            let h = ring::HEADER_AT as usize / 4;
            assert_eq!([f(h + 4), f(h + 5), f(h + 6)], about);
            let c: V = std::array::from_fn(|k| o[k] - camera[k]);
            let (along, inside) = ((0..3).map(|k| c[k] * d[k]).sum::<f32>(), f(h + 3).powi(2) - (0..3).map(|k| c[k] * c[k]).sum::<f32>());
            let start = if inside > 0.0 { (along * along + inside).sqrt() - along } else { 0.0 };
            if b[h] == 0 {
                return None;
            }
            tree::tests::walk_as(b, b[h], std::array::from_fn(|k| from[k] + d[k] * start), d, FAR, mask).map(|t| t + start)
        })
    })
}

/// A city block: a street of houses, small things in it, trees that only some rays meet, far houses in both arrays, and what is empty.
fn city() -> City {
    let mut c = Chance(11);
    let mut s = City::empty();
    let houses: Vec<usize> = (0..12).map(|_| { let half = [c.next(4.0, 14.0), c.next(4.0, 14.0), c.next(6.0, 30.0)]; let t = block(half, 6, &mut c); s.add(t) }).collect();
    let things: Vec<usize> = (0..12).map(|_| { let half = [c.next(0.2, 1.0), c.next(0.2, 1.0), c.next(0.3, 1.2)]; let t = block(half, 3, &mut c); s.add(t) }).collect();
    let masks = [0xDA, 0x58, 0x40, 0x80, 0x20, 0x04, 0x10];
    for i in 0..500usize {
        let (at, turn) = ([c.next(-300.0, 300.0), c.next(-300.0, 300.0), c.next(-2.0, 1.0)], c.next(0.0, 6.0));
        s.put(false, things[i % things.len()], at, turn, masks[i % masks.len()]);
    }
    for i in 0..120usize {
        let (a, r, turn) = (c.next(0.0, 6.28), c.next(26.0, 600.0), c.next(0.0, 6.0));
        let at = [r * a.cos(), r * a.sin(), 0.0];
        if r < 260.0 {
            s.put(false, houses[i % houses.len()], at, turn, 0xF0);
        }
        if r > 140.0 {
            s.put(true, houses[i % houses.len()], at, turn, 0xF0);
        }
    }
    for i in 0..60 {
        // (One that another has taken the place of.)
        s.raw(i % 3 == 0, 0x9_5FD5_ED00, [0.0; 12], 0x70);
    }
    s
}

/// All that the title's rays meet, near and far, ours meet at the same place, each kind by its mask: from the camera's place and from others.
#[test]
fn it_is_the_titles_scene() {
    let _alone = lock(&ALONE);
    let s = city();
    let mut w = s.told();
    let camera = [3.0, -2.0, 1.5];
    settled(&mut w, &s.seen(camera), camera);
    let counts = w.whole.as_ref().expect("the whole").counts.clone();
    assert_eq!(counts.of(Out::Empty), 60);
    let unmet = s.arrays.iter().flatten().filter(|i| i[12] >> 24 & MET == 0).count() as u32;
    assert_eq!(counts.out.iter().flatten().sum::<u32>(), 60 + unmet, "nothing else is left out: {counts}");
    let mut c = Chance(3);
    let (mut met, mut far) = (0, 0);
    for n in 0..4000 {
        let o: V = if n % 4 == 0 { camera } else { [c.next(-120.0, 120.0), c.next(-120.0, 120.0), c.next(0.0, 20.0)] };
        let (d, mask) = (c.way(), [0xDA, 0x58, 0x40][n % 3]);
        let (ours, theirs) = (walked(camera, o, d, mask), s.meets(camera, o, d, mask));
        assert_eq!(ours.is_some(), theirs.is_some(), "ray {n} from {o:?} along {d:?}: {ours:?}, {theirs:?}");
        if let (Some(a), Some(b)) = (ours, theirs) {
            assert!((a - b).abs() < 2e-3 + 2e-4 * b, "ray {n}: {a} and {b}");
            met += 1;
            far += usize::from(b > 100.0);
        }
    }
    assert!(met > 1200 && far > 100, "{met} {far}");
}

/// The same asked of the card's own walk, by the program the passes have it from.
#[test]
#[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored the_cards_walk_goes_through_all_of_it"]
fn the_cards_walk_goes_through_all_of_it() {
    let _alone = lock(&ALONE);
    let s = city();
    let mut w = s.told();
    let camera = [3.0, -2.0, 1.5];
    settled(&mut w, &s.seen(camera), camera);
    let (bytes, about) = own::written(|b| {
        let mut b = b.to_vec();
        b.resize(b.len().next_multiple_of(64) + 256, 0);
        (b.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>(), [f32::from_bits(b[4]), f32::from_bits(b[5]), f32::from_bits(b[6])])
    });
    let mut c = Chance(3);
    let rays: Vec<(V, V, u32)> = (0..40_000)
        .map(|n| (if n % 4 == 0 { camera } else { [c.next(-120.0, 120.0), c.next(-120.0, 120.0), c.next(0.0, 20.0)] }, c.way(), [0xDA, 0x58, 0x40][n % 3]))
        .collect();
    // (The test's frame has its eye at the world's middle, and with it the ball.)
    let asked: Vec<_> = rays.iter().map(|(o, d, mask)| (std::array::from_fn(|k| o[k] - about[k]), FAR, *d, 16 | mask << 8)).collect();
    let got = crate::screenprobes::walked_by_the_card(&bytes, &asked);
    let (mut met, mut wrong) = (0, 0);
    for ((o, d, mask), g) in rays.iter().zip(&got) {
        let own = walked([0.0; 3], *o, *d, *mask);
        met += u32::from(own.is_some());
        let same = own.map_or(g[0] == -1.0, |t| (g[0] - t).abs() < 5e-3 + 3e-4 * t);
        if !same {
            wrong += 1;
            if wrong < 6 {
                println!("from {o:?} along {d:?}, mask {mask:#x}: the card {}, the processor {own:?}", g[0]);
            }
        }
    }
    println!("{} rays, {met} of them met something, {wrong} other than the processor's", rays.len());
    assert!(met > 12_000 && wrong <= rays.len() as u32 / 4000);
}

/// The camera goes about: the tree stays as it is but for what is another, and stays the title's.
#[test]
fn only_what_is_another_is_made_anew() {
    let _alone = lock(&ALONE);
    let mut s = city();
    let mut w = s.told();
    let mut camera = [0.0, 0.0, 1.5];
    settled(&mut w, &s.seen(camera), camera);
    let made = |w: &mut Work| { let s = w.whole.as_mut().expect("the whole"); (std::mem::take(&mut s.parts_made), std::mem::take(&mut s.overs_made)) };
    made(&mut w);
    for _ in 0..30 {
        camera[0] += 0.7;
        camera[1] -= 0.3;
        round(&mut w, &s.seen(camera), camera);
    }
    assert_eq!(made(&mut w), (0, 0), "nothing but the camera moved");
    // (A small thing goes elsewhere: the square it leaves, and the one it comes to.)
    s.arrays[0][7][3] = 100.0f32.to_bits();
    round(&mut w, &s.seen(camera), camera);
    let (parts, overs) = made(&mut w);
    assert!((1..=2).contains(&parts) && overs == 1, "{parts} parts, {overs} trees over them");
    // (Past the place it is about, all of it is about another.)
    camera[0] += 60.0;
    camera[1] -= 20.0;
    round(&mut w, &s.seen(camera), camera);
    assert!(made(&mut w).0 > 50);
    let mut c = Chance(5);
    for n in 0..600 {
        let (o, d) = ([camera[0] + c.next(-40.0, 40.0), camera[1] + c.next(-40.0, 40.0), c.next(0.0, 9.0)], c.way());
        let (ours, theirs) = (walked(camera, o, d, 0xDA), s.meets(camera, o, d, 0xDA));
        assert!(ours.zip(theirs).map_or(ours.is_some() == theirs.is_some(), |(a, b)| (a - b).abs() < 2e-3 + 2e-4 * b), "ray {n}: {ours:?} {theirs:?}");
    }
}

/// What the title tells anew in every frame, with other triangles each time, stands in each of them, with a shape it had shortly before.
#[test]
fn what_is_told_again_and_again_stands_all_the_while() {
    let _alone = lock(&ALONE);
    let mut c = Chance(31);
    let mut s = City::empty();
    for i in 0..60 {
        let t = block([0.4, 0.4, 0.4], 4, &mut c);
        let n = s.add(t);
        s.put(false, n, [3.0 + 0.9 * (i % 10) as f32, 3.0 + 0.9 * (i / 10) as f32, 0.0], 0.0, 0x80);
    }
    let mut w = s.told();
    settled(&mut w, &s.arrays, [0.0; 3]);
    let mut built = 0;
    for r in 0..120 {
        for n in 0..60 {
            // (Each grows a little; a wall of the title's comes back the same.)
            if n % 3 != 0 {
                s.shapes[n].iter_mut().flatten().for_each(|p| p[2] *= 1.002);
            }
            s.tell(&mut w, n);
        }
        let was = w.built;
        round(&mut w, &s.arrays, [0.0; 3]);
        built += w.built - was;
        let counts = &w.whole.as_ref().expect("the whole").counts;
        assert_eq!(counts.ours[0], 60, "round {r}: {counts}");
    }
    assert!(built >= 40, "{built} built anew");
    (0..30).for_each(|_| { round(&mut w, &s.arrays, [0.0; 3]); });
    settled(&mut w, &s.arrays, [0.0; 3]);
    let high = |n: usize| (w.known[w.by_name[&s.names[n]]].as_ref().and_then(|k| k.bounds).expect("a box").hi[2], box_of(&Read::of(&s.shapes[n])).hi[2]);
    for n in 0..60 {
        let (a, b) = high(n);
        assert!((a - b).abs() < 0.1 * b, "{n}: {a} of {b}");
    }
}

/// What moves stands in the tree of a frame where that frame has it: a car at 15 m/s, somebody walking, a door that turns.
#[test]
fn what_moves_is_where_this_frame_has_it() {
    let _alone = lock(&ALONE);
    let mut c = Chance(33);
    let mut s = City::empty();
    let [car, man, door] = [[2.2, 0.9, 0.7], [0.25, 0.2, 0.9], [0.45, 0.02, 1.0]].map(|half| { let t = block(half, 3, &mut c); s.add(t) });
    let mut w = work();
    for (n, figure) in [(car, false), (man, true)] {
        w.told(Told::Listed([s.names[n], 0], Raw::copied(s.inputs[n].as_ptr() as u64, false).as_body(figure)));
        w.told(Told::Panes(s.names[n], vec![false]));
    }
    s.tell(&mut w, door);
    let at = |s: &mut City, k: usize| {
        let t = k as f32 / 60.0;
        s.arrays[0].clear();
        s.put(false, car, [-20.0 + 15.0 * t, 8.0, 0.7], 0.0, 0x60);
        s.put(false, man, [-2.0 + 1.4 * t, 5.0, 0.9], 0.0, 0x80);
        s.put(false, door, [3.0, 4.0, 1.0], 0.8 * t, 0xF0);
    };
    at(&mut s, 0);
    settled(&mut w, &s.arrays, [0.0; 3]);
    let mut worst = [0f32; 3];
    for k in 1..160 {
        let camera = [0.3 * k as f32 / 60.0, 0.0, 1.6];
        at(&mut s, k);
        round(&mut w, &s.seen(camera), camera);
        for (i, a) in s.arrays[0].iter().enumerate() {
            let way: Way = std::array::from_fn(|k| f32::from_bits(a[k]));
            // (The way back in the tree: where the thing's own middle comes to.)
            let name = u64::from(a[14]) | u64::from(a[15]) << 32;
            let root = w.known[w.by_name[&name]].as_ref().and_then(|k| k.made).expect("built").0;
            let off = own::written(|b| {
                let about: V = std::array::from_fn(|k| f32::from_bits(b[4 + k]));
                (0..=b.len() - 16).step_by(4).filter(|&n| b[n + 12] == root).map(|n| {
                    let into: Way = std::array::from_fn(|k| f32::from_bits(b[n + k]));
                    let mid = tree::carried(&into, std::array::from_fn(|k| way[4 * k + 3] - about[k]));
                    let edge = tree::carried(&into, std::array::from_fn(|k| way[4 * k] + way[4 * k + 3] - about[k]));
                    off(mid, [0.0; 3]).max(off(edge, [1.0, 0.0, 0.0]))
                }).fold(f32::INFINITY, f32::min)
            });
            worst[i] = worst[i].max(off);
        }
    }
    println!("the most a thing in the tree is off the one drawn: the car {:.3} cm, somebody {:.3} cm, the door {:.3} cm", worst[0] * 100.0, worst[1] * 100.0, worst[2] * 100.0);
    assert!(worst.iter().all(|w| *w < 0.003), "{worst:?}");
}

/// What is not built yet is a gap for those rays alone that would meet it.
#[test]
fn a_gap_has_the_things_own_mask() {
    let _alone = lock(&ALONE);
    let mut c = Chance(35);
    let mut s = City::empty();
    let n = [0x02u32, 0x40].map(|mask| { let t = block([0.5, 0.5, 0.5], 3, &mut c); let n = s.add(t); s.put(false, n, [if mask == 2 { 4.0 } else { -4.0 }, 0.0, 0.0], 0.0, mask); n });
    let wall = { let t = block([0.5, 9.0, 9.0], 3, &mut c); s.add(t) };
    s.put(false, wall, [12.0, 0.0, 0.0], 0.0, 0xFF);
    // (Read, and no word of its panes: it waits.)
    let mut w = work();
    s.tell(&mut w, wall);
    settled(&mut w, &s.arrays, [0.0; 3]);
    n.iter().for_each(|&n| w.told(Told::Listed([s.names[n], 0], Raw::copied(s.inputs[n].as_ptr() as u64, false))));
    round(&mut w, &s.arrays, [0.0; 3]);
    let masks: Vec<u8> = w.boxes.iter().map(|b| b.2).collect();
    assert!(masks.contains(&2) && masks.contains(&0x40) && !masks.contains(&tree::EVERY), "{masks:?}");
    assert!(walked([0.0; 3], [0.0; 3], [1.0, 0.0, 0.0], 0x58).is_some_and(|t| t > 11.0), "the rays that pass the thing pass its gap");
}

/// Somebody by the parts of their bones, forty-eight of them: where a raised arm is, and what it takes.
#[test]
fn people_stand_by_their_bones() {
    let _alone = lock(&ALONE);
    let mut c = Chance(37);
    let mut s = City::empty();
    let man = { let t = block([0.25, 0.2, 0.9], 3, &mut c); s.add(t) };
    let mut w = work();
    w.told(Told::Listed([s.names[man], 0], Raw::copied(s.inputs[man].as_ptr() as u64, false).as_body(true)));
    w.told(Told::Panes(s.names[man], vec![false]));
    for i in 0..48 {
        s.put(false, man, [-6.0 + 1.5 * (i % 8) as f32, 3.0 + 1.5 * (i / 8) as f32, 0.0], 0.0, 0x80);
    }
    settled(&mut w, &s.arrays, [0.0; 3]);
    let time = |w: &mut Work| {
        let mut ms: Vec<f32> = (0..200)
            .map(|k| {
                let camera = [0.01 * k as f32, 0.0, 0.0];
                let arrays = s.seen(camera);
                let from = Instant::now();
                round(w, &arrays, camera);
                from.elapsed().as_secs_f32() * 1e3
            })
            .collect();
        ms.sort_by(f32::total_cmp);
        ms[100]
    };
    let plain = time(&mut w);
    let part = |x: f32, z: f32, h: V| shape::Part { names: 0, bone: 0, b: Box3 { lo: [x - h[0], -h[1], z - h[2]], hi: [x + h[0], h[1], z + h[2]] } };
    // (Trunk, hips, head, and two pieces and an end to each arm and leg: fourteen. The last one is a hand, a metre over the head.)
    let mut parts = vec![part(0.0, 1.2, [0.2, 0.12, 0.25]), part(0.0, 0.9, [0.18, 0.12, 0.1]), part(0.0, 1.65, [0.1, 0.1, 0.14])];
    for side in [-1.0f32, 1.0] {
        parts.extend([part(side * 0.1, 0.65, [0.08, 0.08, 0.2]), part(side * 0.1, 0.25, [0.06, 0.06, 0.2]), part(side * 0.1, 0.04, [0.05, 0.12, 0.04])]);
        parts.extend([part(side * 0.28, 1.25, [0.05, 0.05, 0.16]), part(side * 0.28, 0.95, [0.04, 0.04, 0.14])]);
    }
    parts.push(part(0.3, 0.75, [0.05, 0.05, 0.07]));
    let one: Way = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let mut ways = vec![one; parts.len()];
    ways[13][11] = 1.35;
    let k = w.known[w.by_name[&s.names[man]]].as_mut().expect("known");
    (k.parts, k.posed_parts) = (parts, ways);
    let by_parts = time(&mut w);
    println!("48 people: a round of {plain:.3} ms as plain shapes, {by_parts:.3} by their parts: {:.3} more", by_parts - plain);
    assert_eq!(w.whole.as_ref().expect("the whole").people, [48, 0]);
    round(&mut w, &s.arrays, [0.0; 3]);
    let hand = walked([0.0; 3], [-6.0 + 0.3, 0.0, 2.1], [0.0, 1.0, 0.0], 0x80);
    assert!(hand.is_some_and(|t| (t - 2.95).abs() < 0.03), "{hand:?}");
    // (Bones that are none of theirs: the plain shape.)
    w.known[w.by_name[&s.names[man]]].as_mut().expect("known").posed_parts[0][3] = 40.0;
    round(&mut w, &s.arrays, [0.0; 3]);
    assert_eq!(w.whole.as_ref().expect("the whole").people, [0, 48]);
}

/// Past the room there is, the smallest and farthest have none; what is near is there, all of it, and the log says how many are not.
#[test]
fn what_is_near_always_has_room() {
    let _alone = lock(&ALONE);
    let mut c = Chance(21);
    let mut s = City::empty();
    let near: Vec<usize> = (0..6).map(|_| { let t = block([2.0, 2.0, 2.0], 20, &mut c); s.add(t) }).collect();
    for (i, &n) in near.iter().enumerate() {
        s.put(false, n, [6.0 * i as f32 - 15.0, 8.0, 0.0], 0.0, 0xDA);
    }
    let many = (pool_bytes() / (45 * 12 * 70 * 70)) as usize + 12;
    for i in 0..many {
        let t = block([6.0, 6.0, 9.0], 70, &mut c);
        let n = s.add(t);
        s.put(i % 2 == 0, n, [120.0 + 15.0 * i as f32, 0.0, 0.0], 0.0, 0xDA);
    }
    let mut w = s.told();
    settled(&mut w, &s.arrays, [0.0; 3]);
    let counts = w.whole.as_ref().expect("the whole").counts.clone();
    let none = counts.of(Out::NoRoom);
    assert!(none >= 1 && none < many as u32 / 2, "{counts}");
    assert!(near.iter().all(|&n| w.known[w.by_name[&s.names[n]]].as_ref().is_some_and(|k| k.made.is_some())), "what is near");
    assert!(counts.no_room_at > 400.0, "{} m", counts.no_room_at);
}

/// Finely made things, more than there is room for: those far off are drawn together, those near are as they were, and all of them are there.
#[test]
fn what_is_far_is_coarser_where_it_must_be() {
    let _alone = lock(&ALONE);
    let mut c = Chance(23);
    let mut s = City::empty();
    let many = (pool_bytes() / (45 * 12 * 90 * 90)) as usize + 4;
    for i in 0..many {
        let t = block([2.2, 2.2, 2.2], 90, &mut c);
        let n = s.add(t);
        s.put(false, n, [if i < 3 { 7.0 * i as f32 } else { 100.0 + 5.0 * i as f32 }, 9.0, 0.0], 0.0, 0xDA);
    }
    let mut w = s.told();
    settled(&mut w, &s.arrays, [0.0; 3]);
    let counts = w.whole.as_ref().expect("the whole").counts.clone();
    assert_eq!((counts.of(Out::NoRoom), counts.ours[0] as usize), (0, many), "{counts}");
    let of = |n: usize| w.known[w.by_name[&s.names[n]]].as_ref().and_then(|k| k.made).expect("it is there").2 as usize;
    assert!((0..3).all(|n| of(n) == s.shapes[n].len()), "what is near is as it was");
    assert!(of(many - 1) < s.shapes[many - 1].len() / 2, "{} of {}", of(many - 1), s.shapes[many - 1].len());
}

/// The title's cube, and a far tree's crossed cards: what is left of them.
#[test]
fn a_cube_and_a_crossed_tree() {
    let _alone = lock(&ALONE);
    let cube = Raw::cube().shape().expect("a cube").read().expect("read");
    let b = box_of(&cube);
    assert_eq!((cube.triangles.len(), b.lo, b.hi), (12, [-0.5; 3], [0.5; 3]));
    // (Its sides face outwards, all six.)
    for t in &cube.triangles {
        let e = |k: usize| -> V { std::array::from_fn(|x| t[k][x] - t[0][x]) };
        let (u, v) = (e(1), e(2));
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        assert!((0..3).map(|x| n[x] * (t[0][x] + t[1][x] + t[2][x])).sum::<f32>().abs() > 0.5);
    }
    // One card of twelve by twelve, four metres wide and six high.
    let p = |i: usize, k: usize| [4.0 * i as f32 / 12.0 - 2.0, 0.0, 6.0 * k as f32 / 12.0];
    let card: Vec<Triangle> = (0..12).flat_map(|i| (0..12).flat_map(move |k| [[p(i, k), p(i + 1, k), p(i + 1, k + 1)], [p(i, k), p(i + 1, k + 1), p(i, k + 1)]])).collect();
    let area = |t: &[Triangle]| -> f32 { t.iter().map(|t| ((t[1][0] - t[0][0]) * (t[2][2] - t[0][2]) - (t[1][2] - t[0][2]) * (t[2][0] - t[0][0])).abs() / 2.0).sum() };
    let mut c = City::empty();
    let n = c.add(card.clone());
    let mut raw = Raw::copied(c.inputs[n].as_ptr() as u64, true);
    raw.sways(true);
    let left = raw.shape().expect("a tree").read().expect("read");
    let part = area(&left.triangles) / area(&card);
    assert!((0.25..0.55).contains(&part) && left.triangles.len() < card.len(), "{part} of the card stops a ray");
}

/// A round over the title's city as the log of a drive has it: near 3,170 instances and far 1,370, of 1.8 million triangles; at rest, on foot, in a
/// car, with a few things that change, and after a cut.
#[test]
#[ignore = "a bench of the processor: cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_a_whole_city_takes"]
fn what_a_whole_city_takes() {
    let _alone = lock(&ALONE);
    let mut c = Chance(77);
    let mut s = City::empty();
    // (By distance: structures, instances, triangles of all structures, as "what stands still in the array" of a busy place.)
    for (far, from, to, structures, instances, triangles) in [
        (false, 0.0, 24.0, 230usize, 420usize, 480_000usize),
        (false, 24.0, 64.0, 220, 366, 520_000),
        (false, 64.0, 128.0, 164, 327, 365_000),
        (false, 128.0, 256.0, 49, 65, 218_000),
        (false, 60.0, 400.0, 14, 470, 8_000),
        (true, 128.0, 256.0, 49, 69, 68_000),
        (true, 256.0, 900.0, 29, 32, 395_000),
        (true, 128.0, 700.0, 14, 468, 8_000),
    ] {
        let of: Vec<usize> = (0..structures)
            .map(|_| {
                // (Most are small, a few have the most of it.)
                let share = c.next(0.05, 1.0).powi(3) * 3.7;
                let cells = ((triangles as f32 / structures as f32 * share / 12.0).sqrt().round() as usize).clamp(1, 150);
                let long = if from >= 128.0 { c.next(8.0, 40.0) } else { c.next(0.4, 12.0) };
                let t = block([long, c.next(0.3, 1.0) * long, c.next(0.3, 1.5) * long], cells, &mut c);
                s.add(t)
            })
            .collect();
        for i in 0..instances {
            let (a, r, turn) = (c.next(0.0, 6.283), c.next(from, to), c.next(0.0, 6.283));
            s.put(far, of[i % of.len()], [r * a.cos(), r * a.sin(), 0.0], turn, if triangles == 8_000 { 0x40 } else { 0xF0 });
        }
    }
    let dead = |s: &mut City, far: bool, n: usize| (0..n).for_each(|_| s.raw(far, 0x9_5FD5_ED00, [0.0; 12], 0x70));
    let left = [3170 - s.arrays[0].len(), 1370 - s.arrays[1].len()];
    dead(&mut s, false, left[0]);
    dead(&mut s, true, left[1]);
    let triangles: usize = s.shapes.iter().map(Vec::len).sum();
    println!("{} and {} instances, {} structures of {triangles} triangles; {} hands", s.arrays[0].len(), s.arrays[1].len(), s.names.len(), atonce::hands(true));
    let from = Instant::now();
    let mut w = s.told();
    println!("told in {:.0} ms", from.elapsed().as_secs_f32() * 1e3);
    let from = Instant::now();
    w.hurry = true;
    let mut near = 0;
    while !round(&mut w, &s.arrays, [0.0; 3]) {
        near += 1;
    }
    println!("what is near stands after {:.0} ms, {} rounds", from.elapsed().as_secs_f32() * 1e3, near + 1);
    w.hurry = false;
    let n = settled(&mut w, &s.arrays, [0.0; 3]);
    let laid: u64 = w.laid.values().map(|t| t.made.1.1).sum();
    let of = w.whole.as_ref().expect("the whole");
    println!("all of it after {:.0} ms, {n} rounds: {:.1} MB of structures, {:.1} bytes a triangle; {:.2} MB of parts; {}", from.elapsed().as_secs_f32() * 1e3, laid as f32 / 1048576.0, laid as f32 / triangles as f32, (PARTS - of.free.0.values().sum::<u64>()) as f32 / 1048576.0, of.counts);
    println!("in all {:.1} MB with the top level, and the light kept", (laid + TOP_BYTES + PARTS + kept_bytes()) as f32 / 1048576.0);
    // (Awake: a processor at rest is slower than one that has a game to run.)
    let mut time = |what: &str, w: &mut Work, step: V, change: usize| {
        let (mut camera, mut ms) = ([0.0f32; 3], Vec::new());
        for k in 0..240 {
            camera = std::array::from_fn(|x| camera[x] + step[x]);
            for n in 0..change {
                let i = (k * 37 + n * 101) % 420;
                s.arrays[0][i][3] = (f32::from_bits(s.arrays[0][i][3]) + 0.5).to_bits();
            }
            let arrays = s.seen(camera);
            let from = Instant::now();
            while from.elapsed() < Duration::from_millis(3) {
                std::hint::spin_loop();
            }
            let from = Instant::now();
            round(w, &arrays, camera);
            ms.push(from.elapsed().as_secs_f32() * 1e3);
        }
        ms.drain(..20);
        ms.sort_by(f32::total_cmp);
        println!("{what}: {:.2} ms a round, {:.2} at 95 of 100, {:.2} at most", ms[ms.len() / 2], ms[ms.len() * 95 / 100], ms[ms.len() - 1]);
    };
    time("at rest", &mut w, [0.0; 3], 0);
    time("on foot", &mut w, [0.05, 0.02, 0.0], 0);
    time("in a car, 30 m/s", &mut w, [1.0, 0.0, 0.0], 0);
    time("at rest, 8 things moved each round", &mut w, [0.0; 3], 8);
    time("in a car, 8 things moved each round", &mut w, [1.0, 0.0, 0.0], 8);
}

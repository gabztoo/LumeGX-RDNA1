//! A captured tree of a street (`LARP_BENCH_TREE`, the bytes of a tree's buffer) as the title would list it, for benches of our thread
//! alone, without a card: a cut into it, and a drive along rows of it. `LARP_SWRT_AT_ONCE=0` and `LARP_SWRT_GAPS=0` give the ways before.

use super::*;
use crate::pieces::source_tests::{place, range};
use tree::Triangle;

/// A structure's triangles, and an instance: which structure, its way from the world about the capture's camera, its room.
struct Street {
    structures: Vec<Vec<Triangle>>,
    instances: Vec<(usize, Way)>,
}
fn street() -> Option<Street> {
    let bytes = std::fs::read(std::env::var("LARP_BENCH_TREE").ok()?).ok()?;
    let words: Vec<u32> = bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    let f = |i: usize| f32::from_bits(words[i]);
    let (mut structures, mut instances, mut by_root) = (Vec::new(), Vec::new(), HashMap::new());
    let mut left = vec![(words[0], None::<usize>)];
    while let Some((w, of)) = left.pop() {
        let at = (w >> 3) as usize * 4;
        let p = |i: usize| -> V { [f(at + 3 * i), f(at + 3 * i + 1), f(at + 3 * i + 2)] };
        match (w & 7, of) {
            (5, _) => left.extend((0..4).map(|k| words[at + k]).filter(|&k| k != 0).map(|k| (k, of))),
            (6, _) => {
                let into: Way = std::array::from_fn(|k| f(at + k));
                let root = words[at + 12];
                let n = *by_root.entry(root).or_insert_with(|| {
                    structures.push(Vec::new());
                    left.push((root, Some(structures.len() - 1)));
                    structures.len() - 1
                });
                instances.extend(tree::inverse(&into).map(|way| (n, way)));
            }
            (4, Some(of)) => structures[of].extend([[p(0), p(1), p(2)], [p(3), p(2), p(1)]]),
            (n, Some(of)) => structures[of].extend((0..=n as usize).map(|i| [p(3 * i), p(3 * i + 1), p(3 * i + 2)])),
            _ => {}
        }
    }
    Some(Street { structures, instances })
}

/// The structures in memory as the title has them, and the names by which the array calls them.
struct Title {
    names: Vec<u64>,
    inputs: Vec<[u64; 3]>,
    _held: Vec<(Vec<u8>, Box<[u32; 14]>)>,
    triangles: usize,
}
impl Title {
    /// `copies` of all of them, each a hair another shape, so that none is known by an earlier one.
    fn new(s: &Street, copies: usize) -> Title {
        let mut t = Title { names: Vec::new(), inputs: Vec::new(), _held: Vec::new(), triangles: 0 };
        let mut at = range() + (1 << 24);
        for copy in 0..copies {
            for triangles in &s.structures {
                let mut b = Box3::NONE;
                triangles.iter().flatten().for_each(|&p| b.add(p));
                let grow = 1.0 + 1e-4 * copy as f32;
                let q = [16_777_215.0f32, 16_777_215.0, 65_535.0];
                let scale: V = std::array::from_fn(|k| ((b.hi[k] - b.lo[k]) / q[k]).max(1e-12));
                let mut m: Vec<u8> = b.lo.iter().map(|v| (v * grow).to_bits()).chain([2]).chain(scale.iter().map(|v| (v * grow).to_bits())).chain([0]).flat_map(u32::to_le_bytes).collect();
                for p in triangles.iter().flatten() {
                    let v: [u32; 3] = std::array::from_fn(|k| ((p[k] - b.lo[k]) / scale[k]).round().clamp(0.0, q[k]) as u32);
                    m.extend((v[0] << 8 | v[1] & 0xFF).to_le_bytes());
                    m.extend((v[1] >> 8 | v[2] << 16).to_le_bytes());
                }
                // (A place of its own for the header, one for the rest: the tests' pieces are asked for by their first byte.)
                place(at, 0, &m);
                let vb = at + 32;
                let corners = 3 * triangles.len() as u32;
                let desc = Box::new([0, 0, 0, 0, 0, 16, 0, corners, 0, 0, vb as u32, (vb >> 32) as u32, 8, 0]);
                t.inputs.push([1, 1, desc.as_ptr() as u64]);
                t.names.push(0x9_6000_0100 + 0x100 * t.names.len() as u64);
                t.triangles += triangles.len();
                at += (m.len() as u64).next_multiple_of(1 << 16) + (1 << 16);
                t._held.push((m, desc));
            }
        }
        t
    }
    fn tell(&self, w: &mut Work, n: usize, word: bool) {
        w.told(Told::Listed([self.names[n], 0], Raw::copied(self.inputs[n].as_ptr() as u64, false)));
        if word {
            w.told(Told::Panes(self.names[n], vec![false]));
        }
    }
    fn instance(&self, n: usize, way: &Way) -> [u32; 16] {
        let mut d: [u32; 16] = std::array::from_fn(|k| way.get(k).map_or(0, |v| v.to_bits()));
        (d[12], d[14], d[15]) = (0x5800_0000, self.names[n] as u32, (self.names[n] >> 32) as u32);
        d
    }
}

fn work() -> Work {
    work_with(0.0)
}
/// The same with a ring that reaches so far.
fn work_with(ring: f32) -> Work {
    tests::DRY.set(true);
    let mut w = Work::with(ring);
    w.said = Some(Instant::now());
    w.turns.titles = true;
    w
}
fn scene(w: &mut Work, array: &[[u32; 16]], camera: V) -> bool {
    *lock(&EYE) = Some((camera, Instant::now()));
    w.compared = Duration::ZERO;
    w.hurry = atonce::hurries();
    let tops = Tops { arrays: vec![(array.as_ptr() as u64, array.len() as u32)], held: None, cameras: [camera; 2], rooms: None };
    w.scene(&tops, Instant::now())
}

/// A cut into the street with word of the panes or none: how long until nothing near is missing, and until the rays run.
#[test]
#[ignore = "a bench of the processor: LARP_BENCH_TREE=<a tree's bytes> cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_a_cut_takes"]
fn what_a_cut_takes() {
    let _alone = lock(&ALONE);
    let s = street().expect("LARP_BENCH_TREE");
    let t = Title::new(&s, 8);
    println!("{} structures, {} instances, {} triangles; {} hands", s.structures.len(), s.instances.len(), t.triangles / 8, atonce::hands(true));
    let mut w = work();
    for (turn, word) in (0..10).map(|k| (k, k % 2 == 0)) {
        // (The last two go back to where the first were.)
        let first = turn % 8 * s.structures.len();
        let camera = [1000.0 * turn as f32, 0.0, 0.0];
        let array: Vec<[u32; 16]> = s.instances.iter().map(|(n, way)| t.instance(first + n, way)).collect();
        let from = Instant::now();
        atonce::told(true);
        w.hurry = atonce::hurries();
        for n in 0..s.structures.len() {
            t.tell(&mut w, first + n, word);
        }
        let heard = from.elapsed();
        let (mut rounds, mut runs, mut longest) = (0, None, Duration::ZERO);
        loop {
            let began = Instant::now();
            let whole = scene(&mut w, &array, camera);
            longest = longest.max(began.elapsed());
            rounds += 1;
            if runs.is_none() && w.stand.on {
                runs = Some(from.elapsed());
            }
            if whole || rounds > 400 {
                break;
            }
            if !w.hurry {
                std::thread::sleep(if w.stand.whole < HURRIES { EVERY_AT_FIRST } else { EVERY }.saturating_sub(began.elapsed()).max(Duration::from_millis(5)));
            }
        }
        println!(
            "cut {turn}, {} of the panes: heard in {:.1} ms; rays from {:.0} ms on; whole after {:.0} ms, {rounds} rounds, the longest {:.0} ms; {} in the tree; {:.1} MB taken, {:.1} of them by this place",
            if word { "word" } else { "no word" }, heard.as_secs_f32() * 1e3, runs.map_or(-1.0, |r| r.as_secs_f32() * 1e3), from.elapsed().as_secs_f32() * 1e3, longest.as_secs_f32() * 1e3,
            w.in_tree.len(), (pool_bytes() - w.free.0.values().sum::<u64>()) as f32 / 1048576.0, w.laid.iter().filter(|t| w.in_tree.contains(t.0)).map(|t| t.1.made.1.1).sum::<u64>() as f32 / 1048576.0,
        );
    }
    tests::DRY.set(false);
}

/// A drive at 30 m/s along the street laid in a row, 30 frames a second: a thing is listed when it is 40 m off, one in eight only at 3 m.
#[test]
#[ignore = "a bench of the processor: LARP_BENCH_TREE=<a tree's bytes> cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_a_drive_does"]
fn what_a_drive_does() {
    let _alone = lock(&ALONE);
    const LONG: f32 = 40.0;
    const ROWS: usize = 8;
    let speed = std::env::var("LARP_BENCH_SPEED").ok().and_then(|v| v.parse().ok()).unwrap_or(30.0f32);
    // (`LARP_BENCH_BURST=1`: all of a row in one frame, as a district is listed whose reading fell behind.)
    let burst = std::env::var_os("LARP_BENCH_BURST").is_some();
    let s = street().expect("LARP_BENCH_TREE");
    let t = Title::new(&s, ROWS);
    // The instances' boxes about the capture's camera, by structure.
    let boxes: Vec<Box3> = s.structures.iter().map(|t| t.iter().flatten().fold(Box3::NONE, |mut b, &p| (b.add(p), b).1)).collect();
    let mut told = vec![None::<Instant>; t.names.len()];
    let mut w = work();
    let (start, step) = (Instant::now(), Duration::from_nanos(33_333_333));
    let (mut frames, mut dark, mut gaps_in, mut late, mut longest) = (0u32, 0u32, 0u32, Vec::new(), Duration::ZERO);
    let mut open: HashMap<usize, Instant> = HashMap::new();
    let mut was_on = true;
    loop {
        let x = speed * start.elapsed().as_secs_f32();
        if x > LONG * (ROWS - 2) as f32 {
            break;
        }
        let camera = [x, 0.0, 0.0];
        let mut array = Vec::new();
        for row in 0..ROWS {
            for (k, (n, way)) in s.instances.iter().enumerate() {
                let mut way = *way;
                way[3] += LONG * row as f32 - x;
                let (name, d) = (row * s.structures.len() + n, boxes[*n].carried(&way).distance([0.0; 3]));
                if d > 60.0 {
                    continue;
                }
                if told[name].is_none() && (if burst { x > LONG * row as f32 - 15.0 } else { d < if k % 8 == 0 { 3.0 } else { 40.0 } }) {
                    told[name] = Some(Instant::now());
                    t.tell(&mut w, name, true);
                }
                if told[name].is_some() {
                    array.push(t.instance(name, &way));
                    if d < REACH && !open.contains_key(&name) {
                        open.insert(name, Instant::now());
                    }
                }
            }
        }
        let began = Instant::now();
        scene(&mut w, &array, camera);
        longest = longest.max(began.elapsed());
        if w.stand.on == was_on {
            println!("  at {x:.1} m the rays are {}: {} in the tree, {} boxes, {} in the array, without a box from {:.1} m", if w.stand.on { "on" } else { "off" }, w.in_tree.len(), w.boxes.len(), array.len(), w.boxless);
            was_on = !was_on;
        }
        // How long each thing within reach was missing.
        for (&name, at) in &open {
            if let Some(k) = w.by_name.get(&t.names[name]).and_then(|&i| w.known[i].as_ref())
                && (k.made.is_some() || k.clear)
                && told[name].is_some_and(|t| t.elapsed() < Duration::from_secs(3600))
            {
                late.push(at.elapsed().as_secs_f32() * 1e3);
                told[name] = Some(at.checked_sub(Duration::from_secs(7200)).unwrap_or(*at));
            }
        }
        open.retain(|&name, _| told[name].is_some_and(|t| t.elapsed() < Duration::from_secs(3600)));
        (frames, dark, gaps_in) = (frames + 1, dark + u32::from(!w.stand.on), gaps_in + u32::from(!w.boxes.is_empty()));
        // (The title's next frame, and our own rest between rounds, whichever is later.)
        let rest = if w.hurry || w.presses() { Duration::from_millis(5) } else { if w.stand.whole < HURRIES { EVERY_AT_FIRST } else { EVERY }.saturating_sub(began.elapsed()).max(Duration::from_millis(5)) };
        let next = step.saturating_sub(began.elapsed());
        std::thread::sleep(rest.max(next));
    }
    late.sort_by(f32::total_cmp);
    let at = |p: f32| late.get(((late.len() as f32 - 1.0) * p) as usize).copied().unwrap_or(0.0);
    let s = start.elapsed().as_secs_f32();
    println!(
        "{speed} m/s for {s:.0} s, {frames} rounds, the longest {:.0} ms: {} stops ({:.0} a minute), {:.0} % of the rounds without rays, {:.0} % with something missing in the tree; a thing within reach was missing for {:.0} ms at the median, {:.0} at 95 %, {:.0} at most ({} things)",
        longest.as_secs_f32() * 1e3, w.turns.stops, w.turns.stops as f32 * 60.0 / s, 100.0 * dark as f32 / frames as f32, 100.0 * gaps_in as f32 / frames as f32, at(0.5), at(0.95), at(1.0), late.len()
    );
    tests::DRY.set(false);
}

/// Where the time of a structure goes, summed over the street's, on one thread.
#[test]
#[ignore = "a bench of the processor: as the others"]
fn where_the_time_goes() {
    let s = street().expect("LARP_BENCH_TREE");
    let t = Title::new(&s, 1);
    let mut sizes: Vec<usize> = s.structures.iter().map(Vec::len).collect();
    sizes.sort_unstable_by(|a, b| b.cmp(a));
    println!("the largest: {:?}", &sizes[..8.min(sizes.len())]);
    for _ in 0..3 {
        let mut ms = [0.0f32; 5];
        let mut most = 0.0f32;
        for i in &t.inputs {
            let shape = Raw::copied(i.as_ptr() as u64, false).shape().unwrap_or_else(|e| panic!("{e:?}"));
            let from = Instant::now();
            let mut last = from;
            let mut lap = |k: usize| {
                ms[k] += last.elapsed().as_secs_f32() * 1e3;
                last = Instant::now();
            };
            let read = shape.read().expect("read");
            lap(0);
            std::hint::black_box(read.print());
            lap(1);
            let (kept, numbers) = (read.without(&[]), read.numbers(&[]));
            lap(2);
            let (kept, numbers) = trim::trimmed_of(kept, numbers, 1.0);
            lap(3);
            std::hint::black_box(tree::structure_of(&kept, &numbers, true));
            lap(4);
            most = most.max(from.elapsed().as_secs_f32() * 1e3);
        }
        println!("read {:.0} ms, print {:.0}, panes and numbers {:.0}, trim {:.0}, tree {:.0}; the longest structure {most:.0}", ms[0], ms[1], ms[2], ms[3], ms[4]);
    }
}

/// What a ring of coarse things farther off than the tree takes: reckoned from the captured street, whose things stand as
/// densely farther off; by the grid their corners are drawn to and the least of size over distance.
#[test]
#[ignore = "a bench of the processor: as the others"]
fn what_a_ring_takes() {
    let s = street().expect("LARP_BENCH_TREE");
    let boxes: Vec<Box3> = s.structures.iter().map(|t| t.iter().flatten().fold(Box3::NONE, |mut b, &p| (b.add(p), b).1)).collect();
    println!();
    for (cell, least) in [(0.25f32, 0.05f32), (0.5, 0.05), (0.5, 0.1), (1.0, 0.05), (1.0, 0.1)] {
        let made: Vec<(usize, usize, f32)> = s
            .structures
            .iter()
            .map(|t| {
                let from = Instant::now();
                let (t, of) = trim::drawn(t.clone(), vec![1; t.len()], cell);
                let words = tree::structure_of(&t, &of, true).map_or(0, |w| w.words.len() * 4);
                (t.len(), words, from.elapsed().as_secs_f32() * 1e3)
            })
            .collect();
        for reach in [32.0f32, 48.0, 64.0] {
            // A structure so wide is met within 24 m from so many places, and from so many more within the reach.
            let (mut n, mut places, mut sum, mut most) = (0.0f32, 0.0f32, (0.0f32, 0.0f32, 0.0f32), 0.0f32);
            let mut each = HashSet::new();
            for (of, way) in &s.instances {
                let b = boxes[*of].carried(way);
                let wide = b.longest() / 2.0;
                let to = reach.min(b.longest() / least);
                if to <= REACH {
                    continue;
                }
                let more = ((to + wide) / (REACH + wide)).powi(2);
                places += more;
                if each.insert(*of) {
                    let m = made[*of];
                    (n, sum, most) = (n + more, (sum.0 + more * m.0 as f32, sum.1 + more * m.1 as f32, sum.2 + more * m.2), most.max(m.2));
                }
            }
            println!("drawn to {cell} m, no smaller than {least} of its distance, to {reach} m: {n:.0} structures at {places:.0} places, {:.0} triangles, {:.1} MB, {:.0} ms on one hand, the longest {most:.1}", sum.0, sum.1 / 1048576.0, sum.2);
        }
    }
}

/// A busy street: the captured one at rest, 20 vehicles of 30,000 triangles and 40 people, all in motion within 24 m, and 4,500 more
/// instances far off, as the title's arrays have them. What a round of our thread takes when they come, and then in every frame.
#[test]
#[ignore = "a bench of the processor: as the others"]
fn what_a_busy_street_takes() {
    let _alone = lock(&ALONE);
    println!();
    for (awake, speed) in [(false, 0.0), (true, 0.0), (true, 1.5), (true, 15.0)] {
        a_busy_street(awake, speed);
    }
}
/// `awake`: the processor is kept busy between the rounds, as in play, or it slows down in its rest. The camera goes `speed` metres a second.
fn a_busy_street(awake: bool, speed: f32) {
    let mut s = street().expect("LARP_BENCH_TREE");
    let still = s.structures.len();
    let ball = |half: V, rows: usize| -> Vec<Triangle> {
        let p = |i: usize, k: usize| -> V {
            let (a, c) = (std::f32::consts::PI * i as f32 / rows as f32, 2.0 * std::f32::consts::PI * k as f32 / rows as f32);
            let bump = 1.0 + 0.03 * (9.0 * a).sin() * (7.0 * c).cos();
            [half[0] * a.sin() * c.cos() * bump, half[1] * a.sin() * c.sin() * bump, half[2] * a.cos()]
        };
        (0..rows).flat_map(|i| (0..rows).flat_map(move |k| [[p(i, k), p(i + 1, k), p(i + 1, k + 1)], [p(i, k), p(i + 1, k + 1), p(i, k + 1)]])).collect()
    };
    const CARS: usize = 20;
    const PEOPLE: usize = 40;
    s.structures.extend((0..CARS).map(|i| ball([2.3, 0.9 + 0.01 * i as f32, 0.7], 122)));
    s.structures.extend((0..PEOPLE).map(|i| ball([0.3, 0.2, 0.85 + 0.002 * i as f32], 40)));
    let t = Title::new(&s, 1);
    let mut w = work();
    (0..still).for_each(|n| t.tell(&mut w, n, true));
    let far: Vec<[u32; 16]> = (0..4500)
        .map(|i| {
            let (n, mut way) = s.instances[i % s.instances.len()];
            way[3] += 90.0 + 0.05 * i as f32;
            let mut d = t.instance(n, &way);
            if i % 3 != 0 {
                (d[14], d[15]) = (77, 0);
            }
            d
        })
        .collect();
    let (start, mut frames) = (Instant::now(), Vec::new());
    for frame in 0..260 {
        let began = Instant::now();
        if frame == 60 {
            for n in still..t.names.len() {
                w.told(Told::Listed([t.names[n], 0], Raw::copied(t.inputs[n].as_ptr() as u64, false).as_body(n >= still + CARS)));
                w.told(Told::Panes(t.names[n], Vec::new()));
            }
        }
        let time = start.elapsed().as_secs_f32();
        let x = speed * time;
        let mut array = far.clone();
        array.extend(s.instances.iter().map(|(n, way)| t.instance(*n, way)));
        for d in &mut array {
            d[3] = (f32::from_bits(d[3]) - x).to_bits();
        }
        if frame >= 60 {
            for i in 0..CARS + PEOPLE {
                let (a, r) = (i as f32 * 0.7 + time * if i < CARS { 0.5 } else { 0.1 }, 4.0 + 0.3 * i as f32);
                let (c, z) = (a.cos(), a.sin());
                array.push(t.instance(still + i, &[-z, -c, 0.0, r * c, c, -z, 0.0, r * z, 0.0, 0.0, 1.0, 0.0]));
            }
        }
        let made = Instant::now();
        scene(&mut w, &array, [x, 0.0, 0.0]);
        frames.push(made.elapsed().as_secs_f32() * 1e3);
        while awake && began.elapsed() < Duration::from_millis(33) {
            std::hint::spin_loop();
        }
        std::thread::sleep(Duration::from_millis(33).saturating_sub(began.elapsed()));
    }
    let of = |from: usize, to: usize| {
        let mut f = frames[from..to].to_vec();
        f.sort_by(f32::total_cmp);
        (f[f.len() / 2], f[f.len() * 95 / 100], f[f.len() - 1])
    };
    let size = |car: bool| w.known.iter().flatten().filter(|k| if car { k.shape.car } else { k.shape.figure }).map(|k| k.size).sum::<u64>() as f32 / 1048576.0;
    println!("{}, the camera at {speed} m/s: without them a round takes {:.2} ms at the median, {:.2} at 95 %; the {} rounds from when they come {:?} ms; with them {:.2} at the median, {:.2} at 95 %, {:.2} at most", if awake { "AWAKE" } else { "AT REST between rounds" }, of(20, 60).0, of(20, 60).1, 5, &frames[60..65], of(80, 260).0, of(80, 260).1, of(80, 260).2);
    println!("{} bodies, {} in the tree, {} gaps; vehicles {:.1} MB, people {:.2}", w.bodies, w.in_tree.len(), w.boxes.len(), size(true), size(false));
    tests::DRY.set(false);
}

/// A vehicle goes round among walls at rest while the camera walks: every ray meets what it meets in the world, the walls' tree is made again only
/// when the camera has come a metre, and without the vehicle nothing of it is left.
#[test]
fn what_moves_has_a_tree_beside_that_of_what_stands() {
    let _alone = lock(&ALONE);
    if !gaps() {
        return;
    }
    let flat = |h: f32| -> Vec<Triangle> { vec![[[0.0, -h, -h], [0.0, h, -h], [0.0, h, h]], [[0.0, -h, -h], [0.0, h, h], [0.0, -h, h]]] };
    let s = Street { structures: vec![flat(2.0), flat(3.0), flat(1.0)], instances: Vec::new() };
    let t = Title::new(&s, 1);
    let mut w = work();
    (0..2).for_each(|n| t.tell(&mut w, n, true));
    w.told(Told::Listed([t.names[2], 0], Raw::copied(t.inputs[2].as_ptr() as u64, false).as_body(false)));
    w.told(Told::Panes(t.names[2], Vec::new()));
    let mut chance = tree::tests::Chance(7);
    let (mut anew, mut was, mut met) = (0, None, 0);
    for frame in 0..80 {
        let camera = [100.0 + 0.05 * frame as f32, 50.0, 3.0];
        let mut stand: Vec<(usize, Way)> = (0..12).map(|k| (k % 2, { let (a, r) = (k as f32 * 0.6, 8.0 + (k % 3) as f32 * 3.0); let (c, z) = (a.cos(), a.sin()); [c, -z, 0.0, 100.0 + r * c, z, c, 0.0, 50.0 + r * z, 0.0, 0.0, 1.0, 3.0] })).collect();
        if frame < 60 {
            let a = 0.1 * frame as f32;
            stand.push((2, [a.cos(), -a.sin(), 0.0, 100.0 + 5.0 * a.cos(), a.sin(), a.cos(), 0.0, 50.0 + 5.0 * a.sin(), 0.0, 0.0, 1.0, 3.0]));
        }
        let array: Vec<[u32; 16]> = stand.iter().map(|(n, way)| { let mut way = *way; (0..3).for_each(|k| way[4 * k + 3] -= camera[k]); t.instance(*n, &way) }).collect();
        scene(&mut w, &array, camera);
        if frame < 8 {
            continue;
        }
        assert_eq!((w.boxes.len(), w.stand.on), (0, true), "frame {frame}");
        anew += u32::from(was.replace(w.still.about).is_some_and(|a| a != w.still.about));
        let world: Vec<Triangle> = stand.iter().flat_map(|(n, way)| s.structures[*n].iter().map(|t| t.map(|p| tree::carried(way, p)))).collect();
        tests::written(|b| {
            let about: V = std::array::from_fn(|k| f32::from_bits(b[4 + k]));
            for _ in 0..200 {
                let (from, way): (V, V) = (std::array::from_fn(|k| camera[k] + chance.next(-1.0, 1.0)), chance.way());
                let truth = world.iter().filter_map(|t| tree::tests::meets(from, way, t)).fold(f32::INFINITY, f32::min);
                let ours = tree::tests::walk(b, b[0], std::array::from_fn(|k| from[k] - about[k]), way, 40.0).unwrap_or(f32::INFINITY);
                assert!((ours - truth).abs() < 2e-3 || ours == truth, "frame {frame}: {ours} for {truth}");
                met += u32::from(ours < 40.0);
            }
        });
    }
    assert!((2..=4).contains(&anew) && met > 2000, "{anew} {met}");
    tests::DRY.set(false);
}

/// Walls that stand 26 to 60 metres off are met there, to a metre, by a ray that the tree lets go, wherever the camera has come to; what is small for
/// its distance, or moves, is not there; and as the camera goes on the ring's memory is what it was.
#[test]
fn what_stands_farther_off_is_met_too() {
    let _alone = lock(&ALONE);
    let flat = |h: f32| -> Vec<Triangle> {
        let p = |i: i32, k: i32| [0.0, h * (i as f32 / 5.0 - 1.0), h * (k as f32 / 5.0 - 1.0)];
        (0..10).flat_map(|i| (0..10).flat_map(move |k| [[p(i, k), p(i + 1, k), p(i + 1, k + 1)], [p(i, k), p(i + 1, k + 1), p(i, k + 1)]])).collect()
    };
    let s = Street { structures: (0..40).map(|k| flat(4.0 + 0.01 * k as f32)).chain([flat(0.8), flat(4.0)]).collect(), instances: Vec::new() };
    let t = Title::new(&s, 1);
    let mut w = work_with(64.0);
    (0..41).for_each(|n| t.tell(&mut w, n, true));
    w.told(Told::Listed([t.names[41], 0], Raw::copied(t.inputs[41].as_ptr() as u64, false).as_body(false)));
    w.told(Told::Panes(t.names[41], Vec::new()));
    // A street along x with a wall on either side every ten metres, across the way there at its end; a small thing and a vehicle 40 m to the side.
    let at = |x: f32, y: f32, turn: f32| -> Way { [turn.cos(), -turn.sin(), 0.0, x, turn.sin(), turn.cos(), 0.0, y, 0.0, 0.0, 1.0, 0.0] };
    let half = std::f32::consts::FRAC_PI_2;
    let mut stand: Vec<(usize, Way)> = (0..40).map(|k| (k, at(10.0 * (k / 2) as f32 - 60.0, if k % 2 == 0 { 30.0 } else { -30.0 }, half))).collect();
    stand.extend([(40, at(0.0, 45.0, half)), (41, at(20.0, 45.0, half))]);
    let mut chance = tree::tests::Chance(3);
    let mut met = 0;
    for frame in 0..160 {
        let camera = [0.5 * frame as f32, 0.0, 0.0];
        let array: Vec<[u32; 16]> = stand.iter().map(|(n, way)| { let mut way = *way; way[3] -= camera[0]; t.instance(*n, &way) }).collect();
        scene(&mut w, &array, camera);
        w.stand.on = true;
        w.ring();
        w.ring.is_sound();
        std::thread::sleep(Duration::from_millis(4));
        if frame < 20 {
            continue;
        }
        let known: Vec<Triangle> = stand[..40].iter().flat_map(|(n, way)| s.structures[*n].iter().map(|t| t.map(|p| tree::carried(way, p)))).collect();
        tests::written(|b| {
            let head = ring::HEADER_AT as usize / 4;
            let about: V = std::array::from_fn(|k| f32::from_bits(b[head + 4 + k]));
            assert!(b[head] != 0 && f32::from_bits(b[head + 7]) == 64.0);
            for _ in 0..60 {
                let way = chance.way();
                let ours = tree::tests::walk(b, b[head], std::array::from_fn(|k| camera[k] - about[k]), way, 50.0);
                let truth = known.iter().filter_map(|t| tree::tests::meets(camera, way, t)).fold(f32::INFINITY, f32::min);
                // (At its edges a wall may be a grid's cell smaller or larger.)
                let inner = truth < 48.0 && (camera[2] + way[2] * truth).abs() < 3.0;
                assert!(!inner || ours.is_some_and(|o| (o - truth).abs() < 1.6) || (((camera[0] + way[0] * truth) / 10.0).fract().abs() - 0.5).abs() < 0.25, "frame {frame}: {ours:?} for {truth}, {way:?}");
                met += u32::from(inner && ours.is_some());
            }
        });
        let (pieces, _, bytes, _) = w.ring.figures();
        assert!(pieces <= 40 && bytes < 1 << 20, "{pieces} {bytes}");
    }
    assert!(met > 200, "{met}");
    // (Nothing small, nothing that moves: only walls.)
    assert!(w.ring.figures().0 >= 8);
    tests::DRY.set(false);
}

/// How long until the ring stands after a cut into a city (the captured street and more of it 48 m to every side, which is more than there is in
/// one), what the cut's own frame has of it, and what it takes of a round later, at rest and at 15 m/s.
#[test]
#[ignore = "a bench of the processor: as the others"]
fn what_the_ring_costs() {
    let _alone = lock(&ALONE);
    let s = street().expect("LARP_BENCH_TREE");
    let n = s.structures.len();
    let tiles = [[0.0, 0.0], [48.0, 0.0], [-48.0, 0.0], [0.0, 48.0], [0.0, -48.0], [48.0, 48.0], [96.0, 0.0]];
    println!();
    for (reach, speed) in [(32.0f32, 0.0f32), (32.0, 15.0), (64.0, 0.0), (64.0, 15.0)] {
        let t = Title::new(&s, tiles.len());
        let mut w = work_with(reach);
        // (The buffer stands: its making is no part of a round.)
        tests::wrote(pool_bytes() - 64, &[0; 64]);
        let array_at = |x: f32| -> Vec<[u32; 16]> {
            let t = &t;
            let all = tiles.iter().enumerate().flat_map(|(k, to)| s.instances.iter().map(move |(of, way)| (k * n + of, *way, *to)));
            all.map(|(name, mut way, to)| { (way[3], way[7]) = (way[3] + to[0] - x, way[7] + to[1]); t.instance(name, &way) }).collect()
        };
        let array = array_at(0.0);
        let start = Instant::now();
        atonce::told(true);
        w.hurry = true;
        (0..t.names.len()).for_each(|n| t.tell(&mut w, n, true));
        // The cut's frame: rounds until the tree is whole, then the ring in what is left.
        let mut whole = false;
        while !whole && start.elapsed() < Duration::from_secs(2) {
            whole = scene(&mut w, &array, [0.0; 3]);
        }
        let (near, spare) = (start.elapsed(), atonce::spare());
        if let Some(spare) = spare {
            w.ring_at_once(spare);
        }
        let first = (start.elapsed(), w.ring.figures(), w.ring.whole());
        let (mut stood, mut each, mut longest) = (first.2.then(|| start.elapsed()), Vec::new(), (0.0f32, 0.0f32));
        let go = Instant::now();
        while go.elapsed() < Duration::from_secs(4) {
            let x = speed * go.elapsed().as_secs_f32();
            let array = array_at(x);
            let began = Instant::now();
            scene(&mut w, &array, [x, 0.0, 0.0]);
            let from = Instant::now();
            w.ring();
            let ms = from.elapsed().as_secs_f32() * 1e3;
            if ms > longest.0 {
                longest = (ms, go.elapsed().as_secs_f32() * 1e3);
            }
            each.push(ms);
            if stood.is_none() && w.ring.whole() {
                stood = Some(start.elapsed());
            }
            while began.elapsed() < Duration::from_millis(16) {
                std::hint::spin_loop();
            }
        }
        each.sort_by(f32::total_cmp);
        let ms = |t: Duration| t.as_secs_f32() * 1e3;
        let (pieces, triangles, bytes, waiting) = w.ring.figures();
        println!(
            "to {reach} m, {speed} m/s: the tree stands after {:.0} ms, {:?} left; the cut's frame goes on after {:.0} with {} structures of the ring and {} waiting; the ring stands after {:.0}; later {pieces} structures, {triangles} triangles, {:.1} MB, {waiting} waiting; a round takes {:.2} ms at the median, {:.2} at 95 %, {:.1} at most, {:.0} ms after the cut",
            ms(near), spare, ms(first.0), first.1.0, first.1.3, stood.map_or(-1.0, ms), bytes as f32 / 1048576.0, each[each.len() / 2], each[each.len() * 95 / 100], longest.0, longest.1,
        );
    }
    tests::DRY.set(false);
}

/// Along an empty road, one thing 400 m long, at 30 m/s: what a ray ahead knows never ends nearer than the reach less a metre.
#[test]
fn an_empty_road_does_not_end_the_reach() {
    let _alone = lock(&ALONE);
    let road: Vec<Triangle> = (0..40).flat_map(|i| { let (a, b) = (10.0 * i as f32 - 100.0, 10.0 * i as f32 - 90.0); [[[a, -4.0, 0.0], [b, -4.0, 0.0], [b, 4.0, 0.0]], [[a, -4.0, 0.0], [b, 4.0, 0.0], [a, 4.0, 0.0]]] }).collect();
    let s = Street { structures: vec![road], instances: Vec::new() };
    let t = Title::new(&s, 1);
    let mut w = work();
    t.tell(&mut w, 0, true);
    for frame in 0..100 {
        let camera = [frame as f32, 0.0, 1.5];
        let array = [t.instance(0, &[1.0, 0.0, 0.0, -camera[0], 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, -camera[2]])];
        scene(&mut w, &array, camera);
        if frame > 5 {
            let (about, whole) = tests::written(|b| (f32::from_bits(b[4]), f32::from_bits(b[tree::WHOLE])));
            assert!((camera[0] - about).abs() <= 1.0 && whole == REACH, "at {camera:?} it is about {about}, whole to {whole}");
        }
    }
    tests::DRY.set(false);
}

/// Of more things than its top level has room for the ring keeps the largest for their distance, and is not empty.
#[test]
fn more_than_there_is_room_for_leaves_the_largest() {
    let _alone = lock(&ALONE);
    let flat = |h: f32| -> Vec<Triangle> { vec![[[0.0, -h, -h], [0.0, h, -h], [0.0, h, h]], [[0.0, -h, -h], [0.0, h, h], [0.0, -h, h]]] };
    let s = Street { structures: vec![flat(2.0), flat(6.0)], instances: Vec::new() };
    let t = Title::new(&s, 1);
    let mut w = work_with(32.0);
    (0..2).for_each(|n| t.tell(&mut w, n, true));
    let array: Vec<[u32; 16]> = (0..900)
        .map(|i| {
            let (a, r) = (i as f32 * 0.7, 26.0 + (i % 5) as f32);
            t.instance(usize::from(i % 90 == 0), &[a.cos(), -a.sin(), 0.0, r * a.cos(), a.sin(), a.cos(), 0.0, r * a.sin(), 0.0, 0.0, 1.0, 0.0])
        })
        .collect();
    for _ in 0..30 {
        scene(&mut w, &array, [0.0; 3]);
        w.stand.on = true;
        w.ring();
        w.ring.is_sound();
        std::thread::sleep(Duration::from_millis(4));
    }
    let (root, count) = tests::written(|b| (b[ring::HEADER_AT as usize / 4], b[ring::HEADER_AT as usize / 4 + 2]));
    assert!(root != 0 && (300..=340).contains(&count), "{root} {count}");
    assert_eq!(w.ring.figures().0, 2);
    tests::DRY.set(false);
}

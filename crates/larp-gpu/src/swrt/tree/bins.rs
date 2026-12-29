//! The split over the occupied bins alone against the one that went through all of them: the same tree, and the processor's time of both.
use super::*;

/// The builder as it was.
struct AllBins<'a> {
    boxes: &'a [Box3],
    nodes: Vec<Two>,
    most: usize,
}
impl AllBins<'_> {
    /// The tree over `order` (items by number), which starts at `first` of the whole order.
    fn over(&mut self, order: &mut [u32], first: u32, depth: u32) -> u32 {
        let me = self.nodes.len() as u32;
        let mut b = Box3::NONE;
        let mut mids = Box3::NONE;
        for &i in order.iter() {
            let x = &self.boxes[i as usize];
            b.join(x);
            mids.add(std::array::from_fn(|k| x.mid(k)));
        }
        self.nodes.push(Two { b, a: first, n: order.len() as u32, leaf: true });
        if order.len() <= 1 {
            return me;
        }
        let bin = |x: &Box3, axis: usize| {
            let wide = mids.hi[axis] - mids.lo[axis];
            (((x.mid(axis) - mids.lo[axis]) / wide * BINS as f32) as usize).min(BINS - 1)
        };
        // The cheapest of the bins' borders: the areas by what they hold.
        let mut best: Option<(f32, usize, usize)> = None;
        if depth < DEEP {
            for axis in (0..3).filter(|&k| mids.hi[k] > mids.lo[k]) {
                let mut held = [(Box3::NONE, 0u32); BINS];
                for &i in order.iter() {
                    let x = &self.boxes[i as usize];
                    let h = &mut held[bin(x, axis)];
                    h.0.join(x);
                    h.1 += 1;
                }
                let mut right = [(0.0f32, 0u32); BINS];
                let (mut all, mut n) = (Box3::NONE, 0);
                for k in (1..BINS).rev() {
                    all.join(&held[k].0);
                    n += held[k].1;
                    right[k] = (all.area(), n);
                }
                (all, n) = (Box3::NONE, 0);
                for k in 0..BINS - 1 {
                    all.join(&held[k].0);
                    n += held[k].1;
                    if n == 0 || right[k + 1].1 == 0 {
                        continue;
                    }
                    let cost = all.area() * n as f32 + right[k + 1].0 * right[k + 1].1 as f32;
                    if best.is_none_or(|x| cost < x.0) {
                        best = Some((cost, axis, k));
                    }
                }
            }
        }
        // Few triangles close together stay one leaf: a node of boxes costs about as much as one of them.
        if order.len() <= self.most && best.is_none_or(|x| x.0 + b.area() >= b.area() * order.len() as f32) {
            return me;
        }
        let mut at = 0;
        if let Some((_, axis, border)) = best {
            for i in 0..order.len() {
                if bin(&self.boxes[order[i] as usize], axis) <= border {
                    order.swap(i, at);
                    at += 1;
                }
            }
        }
        if at == 0 || at == order.len() {
            // All in one place, or too deep: by halves of the longest side.
            at = order.len() / 2;
            let axis = (0..3).max_by(|&a, &c| (mids.hi[a] - mids.lo[a]).total_cmp(&(mids.hi[c] - mids.lo[c]))).unwrap_or(0);
            let boxes = self.boxes;
            order.select_nth_unstable_by(at, |&a, &c| boxes[a as usize].mid(axis).total_cmp(&boxes[c as usize].mid(axis)));
        }
        let (l, r) = order.split_at_mut(at);
        let left = self.over(l, first, depth + 1);
        let right = self.over(r, first + at as u32, depth + 1);
        let node = &mut self.nodes[me as usize];
        (node.a, node.n, node.leaf) = (left, right, false);
        me
    }
}

fn sorted_by_all(boxes: &[Box3], most: usize) -> (Vec<u32>, Vec<Two>) {
    let mut order: Vec<u32> = (0..boxes.len() as u32).collect();
    let mut s = AllBins { boxes, nodes: Vec::with_capacity(boxes.len()), most };
    s.over(&mut order, 0, 0);
    (order, s.nodes)
}

/// Numbers below 1, the same every time.
struct Draw(u32);
impl Draw {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1 << 24) as f32
    }
    fn at(&mut self, wide: f32) -> V {
        std::array::from_fn(|_| wide * (self.next() - 0.5))
    }
}
fn about(p: V, half: V) -> Box3 {
    Box3 { lo: std::array::from_fn(|k| p[k] - half[k]), hi: std::array::from_fn(|k| p[k] + half[k]) }
}

/// The two trees over `boxes`: nodes, order, and the words, links and root they fold to.
fn same(what: &str, boxes: &[Box3]) {
    for most in [1, LEAF] {
        let told = |(order, nodes): (Vec<u32>, Vec<Two>)| {
            let nodes_as: Vec<[u32; 9]> = nodes
                .iter()
                .map(|t| {
                    let c = |v: f32| v.to_bits();
                    [c(t.b.lo[0]), c(t.b.lo[1]), c(t.b.lo[2]), c(t.b.hi[0]), c(t.b.hi[1]), c(t.b.hi[2]), t.a, t.n, u32::from(t.leaf)]
                })
                .collect();
            let folded = folded(&nodes, &mut |out, first, n| {
                let at = out.len();
                out.extend_from_slice(&order[first as usize..(first + n) as usize]);
                out.resize(out.len().next_multiple_of(4), 0);
                ((at / 4) as u32) << 3 | n
            });
            (order, nodes_as, folded)
        };
        let (was, is) = (told(sorted_by_all(boxes, most)), told(sorted(boxes, most)));
        assert!(was.0 == is.0, "{what}, {} items, leaves of {most}: another order", boxes.len());
        assert!(was.1 == is.1, "{what}, {} items, leaves of {most}: other nodes", boxes.len());
        assert!(was.2 == is.2, "{what}, {} items, leaves of {most}: other words", boxes.len());
    }
}

#[test]
fn the_occupied_bins_alone_give_the_same_tree() {
    let mut d = Draw(2463534242);
    for n in (2..40).chain([63, 64, 65, 100, 257, 1000, 3000, 14_000]) {
        // (Few items often: most of the nodes of any tree.)
        for _ in 0..if n < 40 { 40 } else { 3 } {
            let mut of = |f: &mut dyn FnMut(&mut Draw, usize) -> Box3| -> Vec<Box3> { (0..n).map(|i| f(&mut d, i)).collect() };
            same("scattered", &of(&mut |d, _| about(d.at(10.0), d.at(1.0).map(f32::abs))));
            same("far from the middle", &of(&mut |d, _| about(d.at(0.5).map(|v| v + 4000.0), d.at(0.1).map(f32::abs))));
            same("flat", &of(&mut |d, _| about([d.next(), 2.0, d.next()], [d.next(), 0.0, d.next()])));
            same("points", &of(&mut |d, _| about(d.at(3.0), [0.0; 3])));
            same("a line", &of(&mut |d, _| about([d.next(), 0.0, 0.0], [0.01; 3])));
            same("one middle", &of(&mut |d, _| about([1.0, 2.0, 3.0], d.at(1.0).map(f32::abs))));
            same("one box", &of(&mut |_, _| about([1.0, 2.0, 3.0], [0.5; 3])));
            same("few middles", &of(&mut |d, _| about(d.at(4.0).map(f32::floor), d.at(1.0).map(f32::abs))));
            // (One far off, the others in one bin; and all in the first and the last.)
            same("one far off", &of(&mut |d, i| about(if i == n / 2 { [1000.0; 3] } else { d.at(1.0) }, [0.1; 3])));
            same("the first and the last bin", &of(&mut |d, _| about(d.at(2.0).map(|v| if v < 0.0 { 0.01 * v } else { 100.0 + 0.01 * v }), [0.1; 3])));
            same("a grid", &of(&mut |_, i| about([(i % 16) as f32, (i / 16 % 16) as f32, (i / 256) as f32], [0.5; 3])));
            same("the wrong way round", &of(&mut |d, _| about(d.at(5.0), d.at(1.0))));
            same("zeros of both signs", &of(&mut |d, i| about(if i % 2 == 0 { [0.0; 3] } else { [-0.0, d.next(), -0.0] }, [0.0; 3])));
            for odd in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN, f32::MAX, f32::MIN_POSITIVE] {
                same("odd numbers", &of(&mut |d, _| {
                    let mut b = about(d.at(10.0), d.at(1.0).map(f32::abs));
                    if d.next() < 0.3 {
                        let k = (d.next() * 3.0) as usize;
                        if d.next() < 0.5 { b.lo[k] = odd } else { b.hi[k] = odd }
                    }
                    b
                }));
                same("nothing but odd numbers", &of(&mut |_, _| Box3 { lo: [odd; 3], hi: [odd; 3] }));
            }
        }
    }
}

/// A bent sheet of `n` triangles, about as a wall or a chair's back is modelled, some places finer than others.
fn sheet(n: usize, d: &mut Draw) -> Vec<Triangle> {
    let wide = ((n / 2) as f32).sqrt().ceil() as usize;
    let p = |x: usize, y: usize| -> V {
        let (u, v) = ((x as f32 / wide as f32).powf(1.5), y as f32 / wide as f32);
        [2.0 * u, 1.5 * v, 0.2 * (6.0 * u).sin() * (4.0 * v).cos()]
    };
    let lie = d.at(20.0);
    let at = |x, y| -> V { std::array::from_fn(|k| p(x, y)[k] + lie[k]) };
    (0..n)
        .map(|i| {
            let (x, y) = (i / 2 % wide, i / 2 / wide);
            if i % 2 == 0 { [at(x, y), at(x + 1, y), at(x, y + 1)] } else { [at(x + 1, y + 1), at(x, y + 1), at(x + 1, y)] }
        })
        .collect()
}

/// The processor's time of the split both ways, in turns, and how much of a structure's whole building the gain is.
#[test]
#[ignore = "a bench of the processor: cargo test --release -p larp-gpu --lib -- --ignored --nocapture what_the_occupied_bins_save"]
fn what_the_occupied_bins_save() {
    let mut d = Draw(99);
    let mut all = [0.0f64; 3];
    let mut slower = Vec::new();
    for n in [12, 60, 300, 1200, 5000, 20000] {
        let triangles: Vec<Vec<Triangle>> = (0..(60000 / n).max(4)).map(|_| sheet(n, &mut d)).collect();
        let boxes: Vec<Vec<Box3>> = triangles.iter().map(|t| t.iter().map(|t| t.iter().fold(Box3::NONE, |mut b, &p| (b.add(p), b).1)).collect()).collect();
        let time = |f: &mut dyn FnMut(usize)| {
            let from = std::time::Instant::now();
            (0..triangles.len()).for_each(f);
            from.elapsed().as_secs_f64() * 1000.0
        };
        let mut took = [const { Vec::new() }; 3];
        for turn in 0..12 {
            let now = [
                time(&mut |i| drop(std::hint::black_box(sorted_by_all(&boxes[i], LEAF)))),
                time(&mut |i| drop(std::hint::black_box(sorted(&boxes[i], LEAF)))),
                time(&mut |i| drop(std::hint::black_box(structure_of(&triangles[i], &[], true)))),
            ];
            // (The first does not count.)
            if turn > 0 {
                took.iter_mut().zip(now).for_each(|(t, v)| t.push(v));
            }
        }
        let [was, is, whole] = took.map(|mut t| {
            t.sort_by(f64::total_cmp);
            (t[t.len() / 2], t[t.len() * 3 / 4] - t[t.len() / 4])
        });
        println!("{n} triangles, {} times: the split {:.3} ms (spread {:.3}) through all bins, {:.3} (spread {:.3}) through the occupied; the whole structure {:.3}: {:+.1} % of it", triangles.len(), was.0, was.1, is.0, is.1, whole.0, 100.0 * (is.0 - was.0) / (whole.0 + was.0 - is.0));
        // (Past what either side's own runs differ by.)
        if is.0 - was.0 > was.1.max(is.1) {
            slower.push(n);
        }
        all = [all[0] + was.0, all[1] + is.0, all[2] + whole.0];
    }
    let gain = 100.0 * (all[0] - all[1]) / (all[2] + all[0] - all[1]);
    println!("all sizes alike: {gain:.1} % of the building's time saved; {}", if slower.is_empty() { "not slower past the spread at any size: it goes in".into() } else { format!("SLOWER past the spread at {slower:?} triangles: it stays out") });
}

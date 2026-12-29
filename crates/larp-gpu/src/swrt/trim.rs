//! Fewer triangles for our own rays' tree ([`super`]): a finely made thing's corners are drawn together to a grid of [`CELL`].
//! What is made of larger triangles (walls, floors, doors) stays as it is, so gaps and thin walls keep their size.

use super::tree::{Triangle, V};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// For keys of a few whole numbers that nobody chooses against us: the usual one took most of the time of a structure's trim.
#[derive(Default)]
struct Quick(u64);
impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(4) {
            let v = b.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
            self.0 = (self.0.rotate_left(23) ^ v).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    fn write_usize(&mut self, _: usize) {}
}
type Quickly = BuildHasherDefault<Quick>;

/// The grid's cell (metres, in the world), and the length under which half of a thing's triangles must have their shortest edge.
pub(super) const CELL: f32 = 0.04;
/// Things of fewer triangles are left alone: nothing to win.
const FEW: usize = 64;

/// The median of the triangles' shortest edges.
fn grain(t: &[Triangle]) -> f32 {
    let edge = |a: V, b: V| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>();
    let mut all: Vec<f32> = t.iter().map(|t| edge(t[0], t[1]).min(edge(t[1], t[2])).min(edge(t[2], t[0]))).collect();
    let middle = all.len() / 2;
    all.select_nth_unstable_by(middle, f32::total_cmp).1.sqrt()
}

/// The triangles with their corners drawn together; `scale`: how large the thing stands in the world. Triangles that fall into
/// a line or onto another go.
#[cfg(test)]
fn trimmed(t: Vec<Triangle>, scale: f32) -> Vec<Triangle> {
    trimmed_of(t, Vec::new(), scale).0
}
/// The same with a byte for each triangle, or none for any, which stays with it.
pub(super) fn trimmed_of(t: Vec<Triangle>, of: Vec<u8>, scale: f32) -> (Vec<Triangle>, Vec<u8>) {
    let cell = CELL / scale.max(1e-3);
    if t.len() < FEW || grain(&t) >= cell {
        return (t, of);
    }
    drawn(t, of, cell)
}
/// The same whatever it is made of, for what is far off: to a grid of `cell`, in its own measure.
pub(super) fn drawn(t: Vec<Triangle>, of: Vec<u8>, cell: f32) -> (Vec<Triangle>, Vec<u8>) {
    // A corner goes to the middle of those in its cell.
    let mut cells: HashMap<[i32; 3], u32, Quickly> = HashMap::with_capacity_and_hasher(t.len() / 2, Quickly::default());
    let mut sums: Vec<([f64; 3], u32)> = Vec::new();
    let numbered: Vec<[u32; 3]> = t
        .iter()
        .map(|t| {
            t.map(|p| {
                let n = *cells.entry(p.map(|v| (v / cell).floor() as i32)).or_insert_with(|| {
                    sums.push(([0.0; 3], 0));
                    sums.len() as u32 - 1
                });
                let s = &mut sums[n as usize];
                (0..3).for_each(|k| s.0[k] += f64::from(p[k]));
                s.1 += 1;
                n
            })
        })
        .collect();
    let mut seen: HashSet<[u32; 3], Quickly> = HashSet::with_capacity_and_hasher(sums.len() * 2, Quickly::default());
    let mut kept = Vec::with_capacity(of.len());
    let out: Vec<Triangle> = numbered
        .into_iter()
        .enumerate()
        .filter(|(i, n)| {
            let mut s = *n;
            s.sort_unstable();
            let stays = s[0] != s[1] && s[1] != s[2] && seen.insert(s);
            if stays {
                kept.extend(of.get(*i));
            }
            stays
        })
        .map(|(_, n)| n.map(|n| std::array::from_fn(|k| (sums[n as usize].0[k] / f64::from(sums[n as usize].1)) as f32)))
        .collect();
    if out.is_empty() { (t, of) } else { (out, kept) }
}

#[cfg(test)]
mod tests {
    use super::super::tree::{structure, tests as trees};
    use super::*;

    /// A ball of so many rings.
    fn ball(radius: f32, rings: u32) -> Vec<Triangle> {
        let p = |i: u32, k: u32| -> V {
            let (a, b) = (std::f32::consts::PI * i as f32 / rings as f32, std::f32::consts::PI * (k % (2 * rings)) as f32 / rings as f32);
            [radius * a.sin() * b.cos(), radius * a.sin() * b.sin(), radius * a.cos()]
        };
        (0..rings).flat_map(|i| (0..2 * rings).flat_map(move |k| [[p(i, k), p(i + 1, k), p(i + 1, k + 1)], [p(i, k), p(i + 1, k + 1), p(i, k + 1)]])).collect()
    }

    #[test]
    fn a_fine_thing_keeps_its_form_in_fewer_triangles() {
        let t = ball(0.5, 100);
        let n = t.len();
        let small = trimmed(t, 1.0);
        assert!(small.len() * 3 < n, "{} of {n}", small.len());
        let w = structure(&small, true).expect("a tree");
        let mut c = trees::Chance(11);
        for _ in 0..2000 {
            // (Out of the middle: none gets out, and each ends within a cell of the ball.)
            let d = c.way();
            let at = trees::walk(&w.words, w.root, [0.0; 3], d.map(|v| v + 1e-7), 1e9).expect("no hole");
            assert!((at - 0.5).abs() < CELL, "{at}");
        }
        // The bytes go with the triangles: the upper half's and the lower's stay apart.
        let whole = ball(0.5, 100);
        let of: Vec<u8> = whole.iter().map(|t| u8::from(t.iter().all(|p| p[2] > 0.1))).collect();
        let (t, of) = trimmed_of(whole, of, 1.0);
        assert!(t.len() == of.len() && of.contains(&1) && of.contains(&0));
        assert!(t.iter().zip(&of).all(|(t, &o)| t.iter().all(|p| if o == 1 { p[2] > 0.05 } else { p[2] < 0.2 })));
        // Twice as large in the world: a cell of half the size in its own space.
        assert!(trimmed(ball(0.5, 100), 2.0).len() > small.len() * 2);
    }

    #[test]
    fn walls_stay_to_the_bit() {
        // A wall of plates 10 cm wide, 3 cm thick: each side stays where it is.
        let plate = |i: u32, z: f32| -> [Triangle; 2] {
            let (x, y) = ((i % 20) as f32 * 0.1, (i / 20) as f32 * 0.1);
            [[[x, y, z], [x + 0.1, y, z], [x + 0.1, y + 0.1, z]], [[x, y, z], [x + 0.1, y + 0.1, z], [x, y + 0.1, z]]]
        };
        let wall: Vec<Triangle> = (0..400).flat_map(|i| [plate(i, 0.0), plate(i, 0.03)]).flatten().collect();
        assert_eq!(trimmed(wall.clone(), 1.0), wall);
        let few = ball(0.01, 5)[..20].to_vec();
        assert_eq!(trimmed(few.clone(), 1.0), few);
        assert!(!trimmed(ball(0.005, 20), 1.0).is_empty(), "smaller than a cell: not nothing");
    }
}

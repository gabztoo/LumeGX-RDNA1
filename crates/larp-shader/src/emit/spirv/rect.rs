//! The geometry program of a rectangle list, as SPIR-V: three vertices a rectangle, three corners of one that lies along the
//! axes, drawn as a triangle list. It finds which of them is the corner between the other two (it shares x with one and y with
//! the other) and gives the two triangles of the whole rectangle, the fourth corner being `a + b - corner` in every value.
//! Three that are no such corners, or differ in w, stay the triangle they make.
//!
//! Both triangles begin with the first vertex, as that is the one a flat value is taken from. So nothing has to be known of how
//! the pixel program reads a value: what an integer's bits come to in the fourth corner, nobody sees.
//!
//! Why a geometry program, and not the records of `records.rs`: a rectangle's three vertices would have to be made by a compute
//! program ahead of the pass, with its counts placed, for two triangles. The stage is dear by the vertex, and these lists have
//! few. Drawing the vertex program without one, it would have to run three times for each vertex.

use super::records::{Edge, Made, Slot, rasterized};
use crate::dxbc::{Container, FourCC};
use crate::emit::bitcode::spirv::{Options, Stage};
use crate::emit::bitcode::{Bin, Term, V, pred};
use crate::emit::container::SigElement;
use crate::emit::vulkan::{Link, Refusal};

impl Link {
    /// The geometry program behind the vertex program of the container `vertex` as it is written for this link.
    pub fn rectangles(&self, vertex: &[u8]) -> Result<Vec<u32>, Refusal> {
        let c = Container::parse(vertex)?;
        let outputs = c.part(FourCC::OSG1).map_or(Ok(Vec::new()), |p| crate::emit::signature(p.data))?;
        rectangles(self, &outputs)
    }
}

pub(super) fn rectangles(link: &Link, outputs: &[SigElement]) -> Result<Vec<u32>, Refusal> {
    let mut slots: Vec<Slot> = rasterized(outputs).into_iter().map(|s| s.0).collect();
    if slots.first() != Some(&Slot::Position) {
        return Err(Refusal::Vulkan("a rectangle list without a position".into()));
    }
    if link.fed().any(|(_, place)| place.half.is_some()) {
        return Err(Refusal::Vulkan("halves of a rectangle".into()));
    }
    if link.is_joined() {
        // (The vertex program writes all of each.)
        slots.extend((0..link.locations() as u8).map(Slot::Four));
    } else {
        slots.extend(link.fed().map(|(_, place)| Slot::At(place)));
    }
    let mut s = Made::new();
    let b = s.m.new_block();
    // Each part of each slot, at the three vertices.
    let mut all: Vec<(usize, u32, [V; 3])> = Vec::new();
    for (k, slot) in slots.iter().enumerate() {
        for part in 0..slot.parts() {
            all.push((k, part, [0, 1, 2].map(|vertex| s.take(b, k, slot.whole(), part, vertex))));
        }
    }
    let [x, y, _, w] = [0, 1, 2, 3].map(|k| all[k].2);

    let same = |s: &mut Made, v: &[V; 3], i: usize, j: usize| s.m.cmp(b, pred::OEQ, v[i], v[j]);
    let both = |s: &mut Made, p: V, q: V| s.m.bin(b, Bin::And, p, q);
    let not = |s: &mut Made, p: V| {
        let on = s.m.bool(true);
        s.m.bin(b, Bin::Xor, p, on)
    };
    let zero = s.m.f32(0);
    let mut plain = s.m.cmp(b, pred::OGT, w[0], zero);
    for k in [1, 2] {
        let one_w = same(&mut s, &w, k, 0);
        plain = both(&mut s, plain, one_w);
    }
    let (same_x, same_y) = ([(0, 1), (1, 2), (2, 0)].map(|(i, j)| same(&mut s, &x, i, j)), [(0, 1), (1, 2), (2, 0)].map(|(i, j)| same(&mut s, &y, i, j)));
    for k in 0..3 {
        let together = both(&mut s, same_x[k], same_y[k]);
        let apart = not(&mut s, together);
        plain = both(&mut s, plain, apart);
    }
    // Whether vertex i is the corner, and none before it. Side k goes from vertex k to the next.
    let mut corner: Vec<V> = Vec::new();
    for i in 0..3 {
        let (out, back) = (i, (i + 2) % 3);
        let (one, other) = (both(&mut s, same_x[out], same_y[back]), both(&mut s, same_y[out], same_x[back]));
        let shares = s.m.bin(b, Bin::Or, one, other);
        let mut here = both(&mut s, shares, plain);
        for found in corner.clone() {
            let earlier = not(&mut s, found);
            here = both(&mut s, here, earlier);
        }
        corner.push(here);
    }

    // The six vertices. Corner first: (0, 1, 3), (0, 3, 2); second: (0, 1, 2), (0, 2, 3); third: (0, 1, 2), (0, 3, 1). None: the
    // fourth is the first once more, and the second triangle has no area.
    let given: Vec<(usize, u32, [V; 6])> = all
        .iter()
        .map(|&(k, part, [p0, p1, p2])| {
            let mut fourth = p0;
            if !slots[k].whole() {
                for (i, (a, c, at)) in [(p1, p2, p0), (p2, p0, p1), (p0, p1, p2)].into_iter().enumerate() {
                    let sum = s.m.bin(b, Bin::Add, a, c);
                    let opposite = s.m.bin(b, Bin::Sub, sum, at);
                    fourth = s.m.select(b, corner[i], opposite, fourth);
                }
            }
            let third = s.m.select(b, corner[0], fourth, p2);
            let fifth = s.m.select(b, corner[1], p2, fourth);
            let sixth = s.m.select(b, corner[0], p2, p1);
            let sixth = s.m.select(b, corner[1], fourth, sixth);
            (k, part, [p0, p1, third, p0, fifth, sixth])
        })
        .collect();
    // (A pixel program that asks for the number of its primitive has it from this stage, or not at all.)
    slots.push(Slot::Number);
    let number = s.built_in(b, PRIMITIVE_ID);
    for vertex in 0..6 {
        let position = [0, 1, 2, 3].map(|k| given[k].2[vertex]);
        s.give(b, 0, 0, &position);
        for (k, part, values) in &given[4..] {
            s.give(b, *k, *part, &[values[vertex]]);
        }
        s.give(b, slots.len() - 1, 0, &[number]);
        s.emit(b, vertex % 3 == 2);
    }
    s.m.terminate(b, Term::Ret);
    let words = s.m.spirv(&Options::new(Stage::Vertex), &mut Edge::new(None, slots)).map_err(|e| Refusal::Vulkan(e.to_string()))?;
    Ok(as_geometry(words))
}

const PRIMITIVE_ID: u32 = 7;

/// The writer knows no geometry stage: its entry point is made one here, with what it takes and gives.
fn as_geometry(mut words: Vec<u32>) -> Vec<u32> {
    const CAPABILITY: u32 = 2 << 16 | 17;
    const ENTRY_POINT: u32 = 15;
    const MODE: u32 = 16;
    const GEOMETRY: u32 = 2;
    let mut at = 5;
    while words[at] & 0xFFFF != ENTRY_POINT {
        at += (words[at] >> 16) as usize;
    }
    words[at + 1] = 3;
    let (main, end) = (words[at + 2], at + (words[at] >> 16) as usize);
    // Once for each triangle; triangles come; a strip goes, of six vertices at most.
    let modes = [&[0, 1][..], &[22], &[29], &[26, 6]].map(|m| [&[(m.len() as u32 + 2) << 16 | MODE, main], m].concat()).concat();
    words.splice(end..end, modes);
    words.splice(5..5, [CAPABILITY, GEOMETRY]);
    words
}

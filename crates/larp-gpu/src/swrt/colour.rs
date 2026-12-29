//! What colour a surface our rays meet has, and what light it gives itself (`LARP_SWRT_LIGHT=title`): one word a geometry, in the form
//! of the title's own record of a hit without its normal (`swrt_title.hlsli`), and a run of them for each structure, which goes to
//! the card with the top level.
//!
//! The title's rays ask the material's own program at every hit, a program a kind of material, about a thousand in all; those are left
//! out on cards without ray tracing. Here a geometry has one colour, made of what those programs read (named by the same hashes):
//! - its base picture's mean, times the tint its vertices choose from the material's table of tints, less the share that is metal
//!   (which has no colour of its own for light from all sides);
//! - with two layers, the mean of both by the share its vertices and the mask give the second; the ground's four, evenly, times the
//!   colour its vertices have;
//! - of a picture that is cut out (leaves), only what is there;
//! - with `LARP_SWRT_DIRT=1` the dirt that lies over it, as far as its vertices and the dirt's own picture say;
//! - how much light goes through it from behind (curtains, blinds, shades): what the tint's mask leaves, as the programs take it;
//! - what glows: strength (by night and by day), colour and exponents over the glow picture's mean. Bulbs that take their light from a
//!   lamp's record are left out: the lamp is in the lamps' list, and would count twice.
//!
//! Grey are kinds that would come out further off than a grey, and those with other names. Not in it: rain, decals, what an
//! instance changes for itself (its own row of tints, a sign that is switched off), and where on the surface a picture is light or
//! dark.

use super::shape::{COLOURED, Shape, read, read_all};
use crate::screenprobes::means::{Ask, Mean};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where the runs lie in the tree's buffer: behind the top level's nodes, in the bytes kept for both.
pub(super) const RUNS_BYTES: u64 = 128 << 10;
pub(super) const RUNS_AT: u64 = super::TOP_BYTES - RUNS_BYTES;
/// A geometry's number has eight bits in the tree, 0 for none.
const MOST: usize = 254;
/// Geometries looked at in a round of the thread.
pub(super) const LOOKS: usize = 96;

/// Where the title keeps what its materials are made of, as addresses (`larp_game::hooks::RtPaint` in the image).
#[derive(Clone, Copy, Debug)]
pub struct PaintAt {
    /// Where the address of the memory stands that material records name constants in by an offset.
    pub constants: usize,
    /// Where the address of the view heap's first slot stands.
    pub pictures: usize,
    /// The table of what its ray programs take of each kind of material: 48 bytes each; the count is the dword at +4, the address at +8.
    pub kinds: usize,
    /// All kinds by name: pairs of a hash and an offset; the count at +0, the address at +8. And where the address of what the offsets
    /// are from stands.
    pub names: usize,
    pub from: usize,
    /// The game clock: hour and minute at +0x10 and +0x14.
    pub clock: usize,
}

pub(super) type Record = [u32; super::MATERIAL as usize / 4];

// The words.

/// A colour as the title's record of a hit has it: five bits each of red, green and blue, none of them 0; bit 31: a surface.
pub(super) fn colour_word(c: [f32; 3]) -> u32 {
    let five = |v: f32| (v * 31.0).round().max(1.0).min(31.0) as u32;
    1 << 31 | five(c[2]) << 26 | five(c[1]) << 21 | five(c[0]) << 16
}
/// How much light goes through, as the record has it in its bits 3 to 5, from the mean of what does (`t`, of 1): the share, in sevenths,
/// that lets the nearest to it through in the title's program for hits (0, 0.084, 0.342, 0.684, 0.914), by ratio.
fn through_bits(t: f32) -> u32 {
    [0.042, 0.169, 0.484, 0.79].iter().filter(|&&from| t >= from).count() as u32 * 8
}
/// What stands for a surface nothing is known of: the mean of the title's own hits in and about a house by day.
pub(super) fn unknown() -> u32 {
    colour_word([0.2, 0.2, 0.15])
}
/// Bit 2 of a colour's word, which the title's record leaves empty: only the front of the surface stops the title's rays, so that one
/// that sees its back starts inside something (`title_from_within` in `swrt_title.hlsli`, which takes the bit out again).
const ONE_SIDED: u32 = 4;
/// By the material's record: bit 8 of its first word is for what stops rays on both sides (leaves, cloth), bit 9 for what stops none;
/// and what has bit 2 of the second is not counted.
fn one_sided(record: &Record) -> bool {
    record[0] & (1 << 8 | 1 << 9) == 0 && record[1] & 4 == 0
}
/// Light of so many cd/m2 as the same record has it: three half floats less their low bits, bit 0 set. The title keeps such light
/// divided by eight there.
pub(super) fn glow_word(c: [f32; 3]) -> u32 {
    let [r, g, b] = c.map(|v| u32::from(half(v.clamp(0.0, 65000.0) / 8.0)));
    r << 17 & 0xFFC0_0000 | g << 7 & 0x003F_F000 | b >> 3 & 0xFFC | 1
}
/// `v` (0 to 65504) as a half float, cut off.
fn half(v: f32) -> u16 {
    let b = v.to_bits();
    let e = (b >> 23) as i32 - 112;
    match e {
        ..-10 => 0,
        -10..=0 => ((b & 0x7F_FFFF | 0x80_0000) >> (14 - e)) as u16,
        1..=30 => (e as u16) << 10 | (b >> 13 & 0x3FF) as u16,
        _ => 0x7BFF,
    }
}
/// Whether the dirt on things is in their colour (`LARP_SWRT_DIRT=1`).
fn dirty() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_SWRT_DIRT").is_ok_and(|v| v.trim() == "1");
        if on {
            tracing::info!("software rays: the dirt on things is in the colour our rays meet (LARP_SWRT_DIRT=1)");
        }
        on
    })
}

/// The least light of its own, in cd/m2, for which a surface counts as a glowing one: the record holds a colour or a glow.
const GLOWS: f32 = 0.5;
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
fn luma(c: [f32; 3]) -> f32 {
    (0..3).map(|k| c[k] * LUMA[k]).sum()
}

/// How far the glow is that of the day (0: of the night), by the hour: the title's own curve of it.
fn day(hour: f32) -> f32 {
    const CURVE: [(f32, f32); 6] = [(5.5, 0.0), (5.97, 0.01), (7.17, 1.0), (15.83, 1.0), (17.85, 0.03), (18.4, 0.0)];
    CURVE.windows(2).find(|w| (w[0].0..w[1].0).contains(&hour)).map_or(0.0, |w| w[0].1 + (w[1].1 - w[0].1) * (hour - w[0].0) / (w[1].0 - w[0].0))
}

// The title's kinds of material.

/// A name in a kind of material: two hashes it goes by, what it is (0 a picture, 3 constants), its number, and its place in a block.
#[derive(Clone, Copy)]
struct Name {
    hashes: [u32; 2],
    kind: u8,
    number: u16,
    member: u16,
}
struct Kind {
    names: Vec<Name>,
    /// Where in a material's block of slots each picture's stands.
    places: Vec<u8>,
    /// Where in its block each member of the constants begins.
    members: Vec<u16>,
    /// It takes its light from a lamp's record.
    lamp: bool,
    /// One whose colour we would get wrong by more than a plain grey is: decals, and heaps of small things as one.
    grey: bool,
}
impl Kind {
    fn read(fx: u64) -> Option<Kind> {
        let about = read::<u64>(fx)?;
        let mut raw = vec![[0u32; 4]; usize::from(read::<u8>(about + 4)?)];
        let mut places = vec![0u8; usize::from(read::<u8>(about + 1)?)];
        if !read_all(read(about + 80)?, &mut raw) || !(places.is_empty() || read_all(read(about + 8)?, &mut places)) {
            return None;
        }
        let names: Vec<Name> = raw.iter().map(|r| Name { hashes: [r[0], r[1]], kind: r[3] as u8, number: r[2] as u16, member: (r[2] >> 16) as u16 }).collect();
        let table = read::<u64>(fx + 3208)?;
        let first = table + 24 * u64::from(read::<u16>(table)?) + 12;
        let most = names.iter().filter(|n| n.kind == 3).map(|n| n.member + 1).max().unwrap_or(0);
        let members = (0..u64::from(most)).map(|m| read::<u16>(first + 24 * m).unwrap_or(u16::MAX)).collect();
        let mut name = [0u8; 64];
        // (Read whole or not at all: near the end of what is readable it is taken for none of the lamps'.)
        let known = read::<u64>(fx + 0xD08).is_some_and(|at| read_all(at, &mut name));
        let name = name.split(|b| *b == 0).next().unwrap_or_default();
        let holds = |part: &[u8]| known && name.windows(part.len()).any(|w| w == part);
        let (lamp, grey) = (holds(b"_inst"), holds(b"decal") || known && name == b"prop_batch_dirt");
        Some(Kind { names, places, members, lamp, grey })
    }
    fn name(&self, hash: u32, kind: u8) -> Option<&Name> {
        self.names.iter().find(|n| n.kind == kind && n.hashes.contains(&hash))
    }
}

/// The kinds of material seen so far, by the number the material records call them.
#[derive(Default)]
pub(super) struct Kinds {
    places: HashMap<u32, u64>,
    seen: HashMap<u32, Option<Arc<Kind>>>,
    looked: Option<Instant>,
}
impl Kinds {
    fn of(&mut self, at: &PaintAt, id: u32) -> Option<Arc<Kind>> {
        if let Some(k) = self.seen.get(&id) {
            return k.clone();
        }
        if !self.places.contains_key(&id) {
            if self.looked.is_some_and(|l| l.elapsed() < Duration::from_secs(5)) {
                return None;
            }
            self.looked = Some(Instant::now());
            self.look(at);
        }
        let kind = Kind::read(*self.places.get(&id)?).map(Arc::new);
        self.seen.insert(id, kind.clone());
        kind
    }
    fn look(&mut self, at: &PaintAt) {
        /// Two that have an entry without the mark the others carry.
        const UNMARKED: [u32; 2] = [0xEEFA_3297, 0xC0CD_1376];
        let (kinds, count) = (read::<u64>(at.kinds as u64 + 8).unwrap_or(0), read::<u32>(at.kinds as u64 + 4).unwrap_or(0));
        let (names, n) = (read::<u64>(at.names as u64 + 8).unwrap_or(0), read::<u32>(at.names as u64).unwrap_or(0).min(1 << 14));
        let Some(from) = read::<u64>(at.from as u64).filter(|&f| f != 0) else { return };
        for [hash, offset] in (0..u64::from(n)).filter_map(|i| read::<[u32; 2]>(names + 8 * i)) {
            if hash == 0 || offset == 0 {
                continue;
            }
            let fx = from + u64::from(offset);
            let marked = read::<u8>(fx + 3324).is_some_and(|m| m != 0) || UNMARKED.contains(&hash);
            let Some(nth) = read::<u16>(fx + 3348).filter(|&k| marked && u32::from(k) < count) else { continue };
            if let Some(id) = read::<u32>(kinds + 48 * u64::from(nth) + 4) {
                self.places.entry(id).or_insert(fx);
            }
        }
    }
}

// A geometry's material.

/// The names of what a layer is made of: its picture, that of its metal (in red), the mask of its tint (in alpha), its tint's
/// strength, and the switch between the two tints a vertex names.
struct Of {
    base: u32,
    metal: u32,
    mask: u32,
    strength: u32,
    which: u32,
    /// What lets light through beside the mask.
    through: u32,
}
const ONE: Of = Of { base: 0xC8E8_C282, metal: 0xC6F4_6E79, mask: 0x739E_3D0D, strength: 0, which: 0, through: 0x8B85_82AC };
const TWO: [Of; 2] = [
    Of { base: 0x3463_94EA, metal: 0x2BB2_EDE8, mask: 0x3C4A_F3D4, strength: 0x52D8_A564, which: 0x8982_0FD3, through: 0x088A_E82A },
    Of { base: 0x7D4F_12E2, metal: 0x4D56_D7FE, mask: 0xFA04_46C7, strength: 0x6F07_EED1, which: 0x645C_507B, through: 0x50D8_095D },
];
/// The base pictures of the ground's four layers. Which of them a place shows goes by vertices, a mask and heights; evenly they come as
/// near to what the title's rays meet as with the vertices' shares.
const FOUR: [u32; 4] = [0xCE7B_968E, 0xD883_AA9E, 0x32B9_DF09, 0x3D10_F3B7];
const TINTS: u32 = 0x2C8D_7182;
const TINT_ROW: u32 = 0xFDD7_96CF;
const TINT_MASKED: u32 = 0x3819_99F3;
/// The dirt over one layer and over two: its picture, how much of it there is at most, whether it goes by height, whether it lies over as
/// a shade. And of both how strongly it covers, and the contrast of its heights.
const DIRT: [[u32; 4]; 2] = [[0x0DF4_7048, 0x3EEC_FE54, 0x3BA2_82D1, 0x4580_13DC], [0x7485_DAFB, 0x7E2A_D953, 0x3BA2_82D1, 0x3D3E_DE5F]];
const DIRT_COVERS: u32 = 0x3BB5_EB4C;
const DIRT_CONTRAST: u32 = 0x2A81_4C6C;
/// The base picture of a third layer.
const THIRD: u32 = 0x1BFE_A9D3;
/// The second layer's share: the mask's picture and its four weights, whether it is turned round, its sharpness, its most and least.
const SHARE: [u32; 6] = [0x38EB_CDB3, 0x59EB_15C5, 0xF208_E5EE, 0xCBC6_C5B3, 0xBA3B_95DB, 0x2926_5D05];
/// The glow: its picture, strength by night and by day (below 0: the same), colour, exponents, how far the base colours it.
const GLOW: [u32; 6] = [0x8E0D_63EE, 0x5EEB_ED48, 0x605D_899E, 0x7AB0_FD74, 0x5FCB_8723, 0xC0FE_E36D];

struct Layer {
    base: Ask,
    metal: Option<Ask>,
    mask: Option<Ask>,
    tint: Option<Ask>,
    /// Its vertices could not be read: which of the table's tints it has is not known.
    blind: bool,
    strength: f32,
    masked: f32,
    through: Option<Ask>,
}
struct Share {
    mask: Option<Ask>,
    weights: [f32; 4],
    turned: bool,
    sharp: f32,
    most: f32,
    least: f32,
    /// The vertices' own share of it.
    vertices: [f32; COLOURED],
}
/// The dirt over one layer or two.
struct Dirt {
    picture: Ask,
    /// How much of it each vertex looked at asks for, and the most there is; with a contrast that is a height for its picture to reach.
    vertices: [f32; COLOURED],
    most: f32,
    contrast: Option<f32>,
    /// How strongly it covers, and whether it darkens and lightens what is below it, not lies on it as a colour of its own.
    amount: f32,
    over: bool,
}
struct Glow {
    picture: Ask,
    night: f32,
    day: f32,
    by_base: f32,
}
struct Paint {
    layers: Vec<Layer>,
    share: Option<Share>,
    dirt: Option<Dirt>,
    glow: Option<Glow>,
    /// What the ground's vertices multiply it by.
    by: [f32; 3],
}

/// A layer that is its picture and no more.
fn bare(base: Ask) -> Layer {
    Layer { base, metal: None, mask: None, tint: None, blind: false, strength: 0.0, masked: 0.0, through: None }
}
/// A vertex's colour byte as light.
fn linear(byte: u8) -> f32 {
    let v = f32::from(byte) / 255.0;
    if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
fn sat(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
impl Share {
    fn of(&self, mask: [f32; 4]) -> f32 {
        let m: f32 = mask.iter().zip(self.weights).map(|(a, b)| a * b).sum();
        let m = if self.turned { 1.0 - m } else { m };
        let k = 1.0 / (self.sharp * self.sharp).max(1e-3);
        let one = |v: f32| {
            let w = sat(m * v + v);
            sat(sat(w / ((1.0 - k) * w + k).max(0.01)) * self.most + self.least)
        };
        self.vertices.iter().map(|&v| one(v)).sum::<f32>() / COLOURED as f32
    }
}

impl Dirt {
    /// `c` with the dirt on it, of a picture with the mean `d`, as the title's programs lay it.
    fn on(&self, c: [f32; 3], d: [f32; 4]) -> [f32; 3] {
        let much = |v: f32| sat(self.contrast.map_or(v * d[3] * self.most, |k| sat((v * d[3] - 1.0 + self.most) * k)) * self.amount);
        let much = self.vertices.iter().map(|&v| much(v)).sum::<f32>() / COLOURED as f32;
        let grey = luma(c);
        std::array::from_fn(|k| {
            let below = c[k] + (grey - c[k]) * much;
            let there = match (self.over, d[k] < 0.5) {
                (false, _) => d[k],
                (true, true) => 2.0 * d[k] * below,
                (true, false) => 1.0 - 2.0 * (1.0 - d[k]) * (1.0 - below),
            };
            sat(c[k] + (there - c[k]) * much)
        })
    }
}

/// What an ask gives; `without` where there is no such picture; `None`: it is still waited for.
fn mean(ask: Option<&Ask>, without: [f32; 4], of: &mut dyn FnMut(&Ask) -> Mean) -> Option<[f32; 4]> {
    match ask.map(of) {
        Some(Mean::Is(m)) => Some(m),
        Some(Mean::Waits) => None,
        Some(Mean::None) | None => Some(without),
    }
}
impl Layer {
    /// Its colour, and how much light goes through it; `None`: waited for. Without its picture it is as grey as what nothing is known of.
    fn colour(&self, of: &mut dyn FnMut(&Ask) -> Mean) -> Option<([f32; 3], f32)> {
        const GREY: [f32; 4] = [0.2, 0.2, 0.15, 1.0];
        const WHITE: [f32; 4] = [1.0; 4];
        // (All are asked for at once.)
        let base = mean(Some(&self.base), GREY, of);
        let metal = mean(self.metal.as_ref(), [0.0; 4], of);
        let mask = mean(self.mask.as_ref(), WHITE, of);
        let tint = self.tint.as_ref().map_or(Mean::None, &mut *of);
        let through = mean(self.through.as_ref(), [0.0; 4], of);
        let (base, metal, mask, through) = (base?, metal?, mask?, through?);
        let tint = match tint {
            Mean::Waits => return None,
            // (A table's first column is often white where its surfaces are dark.)
            Mean::Is(_) if self.blind => return Some(([GREY[0], GREY[1], GREY[2]], through[0])),
            Mean::Is(t) => t,
            Mean::None => WHITE,
        };
        let amount = self.strength * (1.0 - self.masked * (1.0 - sat(mask[3])));
        Some((std::array::from_fn(|k| sat(base[k] * (1.0 + (tint[k] - 1.0) * amount)) * (1.0 - sat(metal[0]))), through[0]))
    }
}
impl Paint {
    /// Its word by `day`, and whether it changes with that; `None`: something of it is still waited for.
    fn word(&self, day: f32, of: &mut dyn FnMut(&Ask) -> Mean) -> Option<(u32, bool)> {
        let each: Vec<_> = self.layers.iter().map(|l| l.colour(of)).collect();
        let share = self.share.as_ref().map(|s| mean(s.mask.as_ref(), [0.0; 4], of).map(|m| s.of(m)));
        let glow = self.glow.as_ref().map(|g| mean(Some(&g.picture), [0.0; 4], of));
        let dirt = self.dirt.as_ref().map(|d| (d, of(&d.picture)));
        let (first, thin) = (*each.first()?)?;
        let (colour, thin) = match (each.get(1), share) {
            (Some(second), Some(w)) => {
                let ((second, other), w) = ((*second)?, w?);
                (std::array::from_fn(|k| first[k] + (second[k] - first[k]) * w), thin + (other - thin) * w)
            }
            _ if each.len() == 4 => {
                let mut sum = [0.0; 3];
                for layer in &each {
                    let (c, _) = (*layer)?;
                    (0..3).for_each(|k| sum[k] += c[k] * self.by[k] / 4.0);
                }
                (sum, 0.0)
            }
            _ => (first, thin),
        };
        let colour = match dirt {
            Some((_, Mean::Waits)) => return None,
            Some((dirt, Mean::Is(d))) => dirt.on(colour, d),
            Some((_, Mean::None)) | None => colour,
        };
        let plain = colour_word(colour) | through_bits(thin);
        let Some(g) = self.glow.as_ref() else { return Some((plain, false)) };
        let picture = glow??;
        let strength = if g.day < 0.0 { g.night } else { g.night + (g.day - g.night) * day };
        let light: [f32; 3] = std::array::from_fn(|k| (strength * picture[k] * (1.0 + (first[k] - 1.0) * g.by_base)).max(0.0));
        let word = if luma(light) >= GLOWS { glow_word(light) } else { plain };
        Some((word, g.day >= 0.0 && g.day != g.night))
    }
}

impl Paint {
    /// For the log (`LARP_SWRT_LIGHT_LOG=1`): what the colour of geometry `nth` is made of, for light ones of two layers.
    fn told(&self, nth: usize, word: u32, of: &mut dyn FnMut(&Ask) -> Mean) {
        static LINES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let green = word >> 21 & 31;
        if self.layers.len() != 2 || word & 1 == 1 || green < 12 || LINES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 200 {
            return;
        }
        let share = self.share.as_ref().map(|s| (s.vertices.iter().sum::<f32>() / COLOURED as f32, s.mask.as_ref().map(&mut *of)));
        let layers: Vec<_> = self.layers.iter().map(|l| (of(&l.base), l.tint.as_ref().map(&mut *of), l.mask.as_ref().map(&mut *of), l.metal.as_ref().map(&mut *of), l.base.record[0])).collect();
        tracing::info!("software rays: a light surface, geometry {nth}, has the word {word:#x}: base, tint, mask, metal of its layers {layers:?}, share {share:?}");
    }
}

/// A look at one geometry's record, on our thread.
struct Look<'a> {
    kind: &'a Kind,
    /// The material's block of slots and its constants, as addresses.
    slots: u64,
    constants: u64,
    heap: u64,
    /// The least alpha at which its base picture is there; 0: it is all there.
    cut: f32,
}
impl Look<'_> {
    fn ask(&self, slot: u32, how: [u32; 7]) -> Option<Ask> {
        let slot = slot & 0xFF_FFFF;
        let handle = self.heap + 32 * u64::from(slot);
        // (The heap our pass has bound, and the slot's number in it.)
        let (_, index) = crate::descriptor::view_heap_of(handle)?;
        Some(Ask { slot: index, record: crate::descriptor::whole_record(handle), how })
    }
    /// How a base picture is asked for.
    fn whole(&self) -> [u32; 7] {
        if self.cut > 0.0 { [4, self.cut.to_bits(), 0, 0, 0, 0, 0] } else { [0; 7] }
    }
    fn picture(&self, hash: u32, how: [u32; 7]) -> Option<Ask> {
        let n = self.kind.name(hash, 0)?;
        let place = *self.kind.places.get(usize::from(n.number))?;
        self.ask(read::<u32>(self.slots + 4 * u64::from(place))?, how)
    }
    fn values<const N: usize>(&self, hash: u32) -> Option<[f32; N]> {
        // (The first block alone is the record's.)
        let n = self.kind.name(hash, 3).filter(|n| n.number == 0)?;
        let at = *self.kind.members.get(usize::from(n.member)).filter(|&&m| m < 0x1000)?;
        let mut v = [0f32; N];
        (read_all(self.constants + u64::from(at), &mut v) && v.iter().all(|x| x.is_finite())).then_some(v)
    }
    fn value(&self, hash: u32, without: f32) -> f32 {
        self.values::<1>(hash).map_or(without, |v| v[0])
    }
    fn layer(&self, of: &Of, vertices: Option<&[[[u8; 4]; COLOURED]; 2]>) -> Option<Layer> {
        let row = self.value(TINT_ROW, 0.0).clamp(0.0, 255.0) as u32;
        // (Which of the two a second layer's name says; a plain material has the first alone.)
        let second = of.which != 0 && self.value(of.which, 1.0) >= 1.1;
        let bytes: [u8; COLOURED] = std::array::from_fn(|k| vertices.map_or(0, |v| if second { v[1][k][3] } else { v[0][k][2] }));
        let four = |k: usize| u32::from_le_bytes(std::array::from_fn(|b| bytes[4 * k + b]));
        let masked = sat(self.value(TINT_MASKED, 0.0));
        let leaves = self.kind.name(of.mask, 0).is_none();
        Some(Layer {
            // (Leaves are the kind without a mask for a tint: they have something else for the metal, and of their picture only what is
            // there counts. With others the title's rays, which ask no mask, show what lies between as well.)
            base: self.picture(of.base, if leaves { self.whole() } else { [0; 7] })?,
            metal: if leaves { None } else { self.picture(of.metal, [0; 7]) },
            mask: self.picture(of.mask, [0; 7]),
            tint: self.picture(TINTS, [1, four(0), four(1), four(2), four(3), row + u32::from(second), 0]),
            blind: vertices.is_none(),
            strength: if of.strength == 0 { 1.0 } else { sat(self.value(of.strength, 1.0)) },
            masked,
            through: self.picture(of.mask, [3, masked.to_bits(), self.value(of.through, 0.0).to_bits(), 0, 0, 0, 0]),
        })
    }
    fn share(&self, vertices: Option<&[[[u8; 4]; COLOURED]; 2]>) -> Share {
        Share {
            mask: self.picture(SHARE[0], [0; 7]),
            weights: self.values(SHARE[1]).unwrap_or([0.0; 4]),
            turned: self.value(SHARE[2], 0.0) != 0.0,
            sharp: self.value(SHARE[3], 1.0),
            most: self.value(SHARE[4], 1.0).min(3.0),
            least: self.value(SHARE[5], 0.0),
            vertices: std::array::from_fn(|k| vertices.map_or(0.0, |v| f32::from(v[1][k][0]) / 255.0)),
        }
    }
    fn glow(&self) -> Option<Glow> {
        if self.kind.lamp {
            return None;
        }
        let night = self.value(GLOW[1], 0.0);
        let day = self.value(GLOW[2], -1.0);
        if night <= 0.0 && day <= 0.0 {
            return None;
        }
        let colour = self.values::<3>(GLOW[3]).unwrap_or([1.0; 3]).map(f32::to_bits);
        let power = self.values::<3>(GLOW[4]).unwrap_or([1.0; 3]).map(f32::to_bits);
        let picture = self.picture(GLOW[0], [2, colour[0], colour[1], colour[2], power[0], power[1], power[2]])?;
        Some(Glow { picture, night: night.max(0.0), day, by_base: sat(self.value(GLOW[5], 0.0)) })
    }
    /// The dirt over one layer (`nth` 0) or two (1). Left out where vertices do not say how much, of pictures that are cut out, and with a
    /// third layer, which is not in the colour below it either.
    fn dirt(&self, nth: usize, vertices: Option<&[[[u8; 4]; COLOURED]; 2]>) -> Option<Dirt> {
        self.dirt_of(nth, vertices, self.picture(DIRT[nth][0], [0; 7])?)
    }
    fn dirt_of(&self, nth: usize, vertices: Option<&[[[u8; 4]; COLOURED]; 2]>, picture: Ask) -> Option<Dirt> {
        let [_, most, high, over] = DIRT[nth];
        let vertices = vertices.filter(|_| self.cut <= 0.0 && self.kind.name(THIRD, 0).is_none())?;
        // (Vehicles have the picture without the rest: theirs is another dirt.)
        self.kind.name(most, 3)?;
        Some(Dirt {
            picture,
            vertices: vertices[0].map(|c| f32::from(c[3]) / 255.0),
            most: self.value(most, 1.0),
            contrast: (self.value(high, 0.0) != 0.0).then(|| self.value(DIRT_CONTRAST, 1.0)),
            amount: self.value(DIRT_COVERS, 1.0),
            over: self.value(over, 0.0) != 0.0,
        })
    }
    fn paint(&self, vertices: Option<&[[[u8; 4]; COLOURED]; 2]>) -> Option<Paint> {
        let glow = self.glow();
        if let Some(one) = self.layer(&ONE, vertices) {
            return Some(Paint { layers: vec![one], share: None, dirt: dirty().then(|| self.dirt(0, vertices)).flatten(), glow, by: [1.0; 3] });
        }
        let four: Vec<Layer> = FOUR.iter().map_while(|&f| self.picture(f, [0; 7])).map(bare).collect();
        if four.len() == 4 {
            let by = std::array::from_fn(|k| vertices.map_or(1.0, |v| v[0].iter().map(|c| linear(c[k])).sum::<f32>() / COLOURED as f32));
            return Some(Paint { layers: four, share: None, dirt: None, glow, by });
        }
        let layers: Vec<Layer> = TWO.iter().map_while(|of| self.layer(of, vertices)).collect();
        let share = (layers.len() == 2).then(|| self.share(vertices));
        let dirt = (dirty() && layers.len() == 2).then(|| self.dirt(1, vertices)).flatten();
        (!layers.is_empty()).then_some(Paint { layers, share, dirt, glow, by: [1.0; 3] })
    }
}

/// What the material record of geometry `nth` of `shape` says; none where it names no kind we can read.
fn painted(at: &PaintAt, kinds: &mut Kinds, record: &Record, shape: &Shape, nth: u32) -> Option<Paint> {
    /// The number of no kind, and which words of the record name the vertex buffer, the slots, the constants, and where the base picture is
    /// cut.
    const NO_KIND: u32 = 1023;
    const VERTICES: usize = 4;
    const SLOTS: usize = 16;
    const CONSTANTS: usize = 24;
    const CUT: usize = 21;
    let id = record[0] >> 22;
    if id == NO_KIND {
        return None;
    }
    let (memory, heap) = (read::<u64>(at.constants as u64)?, read::<u64>(at.pictures as u64)?);
    let kind = kinds.of(at, id).filter(|k| !k.grey)?;
    let look = Look { kind: &kind, slots: memory + u64::from(record[SLOTS]), constants: memory + u64::from(record[CONSTANTS]), heap, cut: Some(f32::from_bits(record[CUT])).filter(|c| (0.0..1.0).contains(c)).unwrap_or(0.0) };
    let named = crate::descriptor::view_of(&crate::descriptor::whole_record(heap + 32 * u64::from(record[VERTICES] & 0xFF_FFFF))).and_then(|v| crate::descriptor::host::buffer_range(&v));
    let vertices = shape.vertex_colours(nth, named.map(|(at, _)| at));
    // (One of a kind with other names stays grey: the picture its rays are let through by is no colour with many of them.)
    if record[SLOTS] == 0 { None } else { look.paint(vertices.as_ref()) }
}

/// The colours of a structure's geometries.
pub(super) struct Run {
    records: Vec<Record>,
    /// Each geometry's, once looked at.
    paints: Vec<Option<Option<Paint>>>,
    /// First that of the whole, then one a geometry.
    words: Vec<u32>,
    /// Something is still waited for; some of it goes by the hour; the day's share it was made for.
    open: bool,
    turns: bool,
    day: f32,
}
impl Run {
    pub(super) fn new(mut records: Vec<Record>) -> Run {
        records.truncate(MOST);
        let n = records.len();
        Run { records, paints: (0..n).map(|_| None).collect(), words: vec![unknown(); n + 1], open: true, turns: false, day: 0.0 }
    }
    pub(super) fn words(&self) -> &[u32] {
        &self.words
    }
    /// For the log: adds its geometries, those with a colour of their own, those that glow, those that wait, and the sum of the colours.
    pub(super) fn counted(&self, n: &mut [usize; 4], sum: &mut [f32; 3]) {
        for (p, &w) in self.paints.iter().zip(&self.words[1..]) {
            n[0] += 1;
            n[3] += usize::from(p.is_none());
            if !matches!(p, Some(Some(_))) {
                continue;
            }
            if w & 1 == 1 {
                n[2] += 1;
            } else {
                n[1] += 1;
                (0..3).for_each(|k| sum[k] += (w >> (16 + 5 * k) & 31) as f32 / 31.0);
            }
        }
    }
    /// Goes on with what is not known yet; `looks`: how many geometries may still be looked at in this round.
    pub(super) fn step(&mut self, at: &PaintAt, kinds: &mut Kinds, shape: &Shape, day: f32, looks: &mut usize) {
        let records = &self.records;
        let look = &mut |nth: usize| painted(at, kinds, &records[nth], shape, nth as u32);
        let corners = |nth: usize| shape.corners(nth as u32);
        step(&mut self.paints, &mut self.words, (&mut self.open, &mut self.turns, &mut self.day), day, looks, look, &corners, &mut crate::screenprobes::means::of);
        sided(&self.records, &mut self.words);
    }
}

/// Says of each geometry's colour whether its surface has one side. (What glows has no bit to spare.)
fn sided(records: &[Record], words: &mut [u32]) {
    for (w, _) in words[1..].iter_mut().zip(records).filter(|(w, r)| **w & 1 == 0 && one_sided(r)) {
        *w |= ONE_SIDED;
    }
}

#[allow(clippy::too_many_arguments)]
fn step(paints: &mut [Option<Option<Paint>>], words: &mut [u32], (open, turns, was): (&mut bool, &mut bool, &mut f32), day: f32, looks: &mut usize, look: &mut dyn FnMut(usize) -> Option<Paint>, corners: &dyn Fn(usize) -> u32, of: &mut dyn FnMut(&Ask) -> Mean) {
    if !*open && !(*turns && *was != day) {
        return;
    }
    (*open, *turns, *was) = (false, false, day);
    for (nth, slot) in paints.iter_mut().enumerate() {
        if slot.is_none() {
            if *looks == 0 {
                *open = true;
                continue;
            }
            *looks -= 1;
            *slot = Some(look(nth));
        }
        let Some(Some(paint)) = slot else { continue };
        match paint.word(day, of) {
            Some((word, by_hour)) => {
                // (Bit 2 is no part of the colour.)
                if words[nth + 1] & !4 == unknown() && crate::swrttitle::summed() {
                    paint.told(nth, word, of);
                }
                words[nth + 1] = word;
                *turns |= by_hour;
            }
            None => *open = true,
        }
    }
    // The whole: by triangles, those that glow left out unless all do.
    let mut sum = [0f32; 4];
    for (nth, w) in words[1..].iter().enumerate().filter(|(_, w)| **w & 1 == 0) {
        let n = corners(nth) as f32;
        for (k, s) in sum.iter_mut().enumerate() {
            *s += n * if k < 3 { (w >> (16 + 5 * k) & 31) as f32 / 31.0 } else { 1.0 };
        }
    }
    if sum[3] > 0.0 {
        words[0] = colour_word([sum[0] / sum[3], sum[1] / sum[3], sum[2] / sum[3]]);
    } else if let Some(&w) = words.get(1).filter(|w| **w & 1 == 1) {
        words[0] = w;
    }
}

impl Kinds {
    /// Those known by number, and those read.
    pub(super) fn told(&self) -> (usize, usize) {
        (self.places.len(), self.seen.values().flatten().count())
    }
}

/// The day's share by the title's clock, in steps, so that runs do not change every round.
pub(super) fn day_now(at: &PaintAt) -> f32 {
    let [h, m] = read::<[i32; 2]>(at.clock as u64 + 0x10).unwrap_or([12, 0]);
    (day(h as f32 + m as f32 / 60.0) * 32.0).round() / 32.0
}

/// The runs of a top level: the words, and where each structure's begins in the tree's buffer.
pub(super) struct Runs {
    pub(super) words: Vec<u32>,
    /// Where they lie, and the most bytes of them.
    place: (u64, u64),
    at: HashMap<usize, u32>,
}
impl Default for Runs {
    fn default() -> Runs {
        Runs::at(RUNS_AT, RUNS_BYTES)
    }
}
impl Runs {
    pub(super) fn at(at: u64, most: u64) -> Runs {
        Runs { words: Vec::new(), place: (at, most), at: HashMap::new() }
    }
    pub(super) fn has(&self, of: usize) -> bool {
        self.at.contains_key(&of)
    }
    /// Where the run of structure `of` begins; 0: it has none.
    pub(super) fn of(&self, of: usize) -> u32 {
        self.at.get(&of).copied().unwrap_or(0)
    }
    /// Puts structure `of`'s in, once; without room for it there is none (0).
    pub(super) fn put(&mut self, of: usize, words: &[u32]) -> u32 {
        let next = self.words.len();
        *self.at.entry(of).or_insert_with(|| {
            if words.is_empty() || (next + words.len()) as u64 * 4 > self.place.1 {
                return 0;
            }
            self.words.extend(words);
            self.place.0 as u32 + 4 * next as u32
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bit is a wall's, not a curtain's, a lamp's or that of a thing rays pass, and changes nothing else of the word.
    #[test]
    fn walls_have_one_side() {
        let of = |a: u32, b: u32| -> Record { std::array::from_fn(|k| [a, b].get(k).copied().unwrap_or(0)) };
        let wall = 0x47 << 22;
        let records = [of(wall, 0), of(wall | 1 << 8, 0), of(wall | 1 << 9, 0), of(wall, 4), of(wall, 0)];
        let was = [unknown(), unknown(), colour_word([0.5; 3]) | 2 << 3, unknown(), unknown(), glow_word([100.0; 3])];
        let mut words = was;
        sided(&records, &mut words);
        assert_eq!(words, [was[0], was[1] | ONE_SIDED, was[2], was[3], was[4], was[5]]);
        assert!(colour_word([1.0; 3]) & ONE_SIDED == 0 && through_bits(1.0) & ONE_SIDED == 0);
        sided(&records, &mut words);
        assert_eq!(words[1], was[1] | ONE_SIDED, "said again, it is the same");
    }

    fn pic(slot: u32) -> Ask {
        Ask { slot, record: [0; 4], how: [0; 7] }
    }
    fn layer(base: u32) -> Layer {
        Layer { base: pic(base), metal: None, mask: None, tint: None, blind: false, strength: 1.0, masked: 0.0, through: None }
    }
    fn plain(base: u32) -> Paint {
        Paint { layers: vec![layer(base)], share: None, dirt: None, glow: None, by: [1.0; 3] }
    }
    fn rgb(w: u32) -> [u32; 3] {
        [w >> 16 & 31, w >> 21 & 31, w >> 26 & 31]
    }
    /// The title's own reading of a glow (as its cache's program unpacks it), times its scale.
    fn glow(w: u32) -> [f32; 3] {
        let half = |h: u32| if h >> 10 == 0 { h as f32 * 2f32.powi(-24) } else { (1024 + (h & 1023)) as f32 * 2f32.powi((h >> 10) as i32 - 25) };
        [w >> 17 & 0x7FE0, w >> 7 & 0x7FE0, w << 3 & 0x7FE0].map(|h| half(h) * 8.0)
    }

    #[test]
    fn colour_words_are_the_titles() {
        assert_eq!(colour_word([1.0, 0.0, 0.5]), 1 << 31 | 16 << 26 | 1 << 21 | 31 << 16);
        assert_eq!(rgb(unknown()), [6, 6, 5]);
        for c in [[0.0; 3], [9.0; 3], [f32::NAN; 3]] {
            let w = colour_word(c);
            assert!(w & 0x8000_FFFF == 0x8000_0000 && w & 1 == 0, "{w:#x}");
        }
    }

    #[test]
    fn glow_words_keep_the_light() {
        for c in [[100.0, 20.0, 3.0], [0.5, 12000.0, 0.02], [65000.0, 1.0, 1.0]] {
            let w = glow_word(c);
            assert_eq!(w & 1, 1);
            for (g, c) in glow(w).iter().zip(c) {
                // (Five bits behind the point are kept.)
                assert!(*g <= c && *g > c * 0.96, "{g} for {c}");
            }
        }
        assert_eq!(glow_word([0.0; 3]), 1);
    }

    #[test]
    fn the_glow_follows_the_hour() {
        assert_eq!([0.0, 5.0, 12.0, 19.0, 23.9].map(day), [0.0, 0.0, 1.0, 0.0, 0.0]);
        assert!(day(6.5) > 0.3 && day(6.5) < 0.6);
    }

    #[test]
    fn a_colour_is_tinted_and_loses_its_metal() {
        let mut l = layer(1);
        (l.metal, l.tint, l.mask, l.masked) = (Some(pic(2)), Some(pic(3)), Some(pic(4)), 1.0);
        let mut of = |a: &Ask| Mean::Is(match a.slot {
            1 => [0.8, 0.8, 0.8, 1.0],
            2 => [0.5, 0.0, 0.0, 1.0],
            3 => [0.25, 0.5, 1.0, 1.0],
            _ => [0.0, 0.0, 0.0, 1.0],
        });
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        assert!(near(l.colour(&mut of).unwrap().0, [0.1, 0.2, 0.4]));
        // Where the mask says so the tint is left out.
        let mut bare = |a: &Ask| if a.slot == 4 { Mean::Is([0.0; 4]) } else { of(a) };
        assert!(near(l.colour(&mut bare).unwrap().0, [0.4; 3]));
        // A table whose column is not known leaves it grey; no table does not.
        l.blind = true;
        assert!(near(l.colour(&mut of).unwrap().0, [0.2, 0.2, 0.15]));
        // Missing pictures of the rest change nothing; one that waits holds the colour back.
        assert!(near(l.colour(&mut |a| if a.slot == 1 { Mean::Is([0.8; 4]) } else { Mean::None }).unwrap().0, [0.8; 3]));
        assert!(l.colour(&mut |a| if a.slot == 3 { Mean::Waits } else { Mean::None }).is_none());
    }

    #[test]
    fn light_goes_through_what_the_mask_leaves() {
        let through = |t: f32| {
            let l = Layer { through: Some(pic(4)), ..layer(1) };
            let p = Paint { layers: vec![l], share: None, dirt: None, glow: None, by: [1.0; 3] };
            let w = p.word(0.0, &mut |a| Mean::Is(if a.slot == 4 { [t, t, t, 1.0] } else { [0.5; 4] })).unwrap().0;
            assert_eq!((rgb(w), w & 0xFFC7), ([16; 3], 0));
            w >> 3 & 7
        };
        // A wall; a lampshade, a third of it closed; a print, half one and half two sevenths; blinds; a leaf.
        assert_eq!([0.0, 0.068, 0.212, 0.395, 0.914].map(through), [0, 1, 2, 2, 4]);
    }

    #[test]
    fn a_second_layer_counts_by_its_share() {
        let share = Share { mask: None, weights: [0.0; 4], turned: false, sharp: 1.0, most: 1.0, least: 0.0, vertices: std::array::from_fn(|k| if k < COLOURED / 4 { 1.0 } else { 0.0 }) };
        assert!((share.of([0.0; 4]) - 0.25).abs() < 1e-6);
        let p = Paint { layers: vec![layer(1), layer(2)], share: Some(share), dirt: None, glow: None, by: [1.0; 3] };
        let (w, by_hour) = p.word(0.0, &mut |a| Mean::Is(if a.slot == 1 { [1.0, 0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0, 1.0] })).unwrap();
        assert_eq!((rgb(w), by_hour), ([23, 8, 1], false));
    }

    #[test]
    fn dirt_darkens_what_lies_under_it() {
        let dirt = |over, contrast| Dirt { picture: pic(7), vertices: [0.5; COLOURED], most: 1.0, contrast, amount: 1.0, over };
        let near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        // A dark picture, there by a half, that its vertices ask for by a half: a quarter of it. As a shade 0.4 becomes 2 x 0.1 x 0.4.
        assert!(near(dirt(true, None).on([0.4; 3], [0.1, 0.1, 0.1, 0.5]), [0.4 + (0.08 - 0.4) * 0.25; 3]));
        assert!(near(dirt(false, None).on([0.4; 3], [0.1, 0.1, 0.1, 0.5]), [0.4 + (0.1 - 0.4) * 0.25; 3]));
        // A light one lightens; none of it changes nothing; by height it has to reach the most.
        assert!(dirt(true, None).on([0.4; 3], [0.9, 0.9, 0.9, 1.0])[0] > 0.4);
        assert_eq!(dirt(true, None).on([0.4, 0.2, 0.1], [0.1, 0.1, 0.1, 0.0]), [0.4, 0.2, 0.1]);
        assert!(near(dirt(false, Some(1.0)).on([0.4; 3], [0.0, 0.0, 0.0, 1.0]), [0.2; 3]));
        // In the word: waited for as the rest is, and left out where there is no such picture.
        let p = Paint { dirt: Some(dirt(false, None)), ..plain(1) };
        let word = |d: Mean| p.word(0.0, &mut |a| if a.slot == 7 { d } else { Mean::Is([1.0; 4]) });
        assert!(word(Mean::Waits).is_none());
        assert_eq!(rgb(word(Mean::None).unwrap().0), [31; 3]);
        assert_eq!(rgb(word(Mean::Is([0.0, 0.0, 0.0, 1.0])).unwrap().0), [16; 3]);
    }

    /// Which vertex byte, picture and constants the dirt takes, by the names the title's programs have for them.
    #[test]
    fn dirt_is_read_by_the_names_of_its_layers() {
        let name = |hash, kind, number, member| Name { hashes: [hash, 0], kind, number, member };
        for (nth, names) in DIRT.iter().enumerate() {
            let kind = |third: bool| {
                let mut n = vec![name(names[0], 0, 0, 0), name(names[1], 3, 0, 0), name(names[2], 3, 0, 1), name(names[3], 3, 0, 2), name(DIRT_COVERS, 3, 0, 3), name(DIRT_CONTRAST, 3, 0, 4)];
                n.extend(third.then(|| name(THIRD, 0, 0, 0)));
                Kind { names: n, places: vec![0], members: vec![0, 4, 8, 12, 16], lamp: false, grey: false }
            };
            let (slot, constants) = ([3u32], [0.5f32, 0.0, 1.0, 0.75, 2.0]);
            let mut colours = [[[255u8, 10, 20, 51]; COLOURED], [[0; 4]; COLOURED]];
            colours[0][0][3] = 255;
            let look = |kind| Look { kind, slots: slot.as_ptr() as u64, constants: constants.as_ptr() as u64, heap: 0, cut: 0.0 };
            let of = |look: &Look<'_>| look.dirt_of(nth, Some(&colours), pic(9));
            let k = kind(false);
            let d = of(&look(&k)).expect("dirt");
            assert_eq!((d.vertices[0], d.vertices[1], d.most, d.contrast, d.amount, d.over), (1.0, 0.2, 0.5, None, 0.75, true));
            let three = kind(true);
            assert!(of(&look(&three)).is_none(), "a third layer");
            assert!(of(&Look { cut: 0.3, ..look(&k) }).is_none(), "cut out");
            assert!(look(&k).dirt_of(nth, None, pic(9)).is_none(), "no vertices");
            let vehicle = Kind { names: vec![name(names[0], 0, 0, 0)], ..kind(false) };
            assert!(of(&look(&vehicle)).is_none(), "another dirt");
        }
    }

    #[test]
    fn the_ground_is_its_four_layers_times_its_vertices() {
        let p = Paint { layers: (1..5).map(|k| bare(pic(k))).collect(), share: None, dirt: None, glow: None, by: [1.0, 0.5, linear(255)] };
        let mut of = |a: &Ask| Mean::Is([if a.slot < 3 { 1.0 } else { 0.0 }; 4]);
        assert_eq!(rgb(p.word(0.0, &mut of).unwrap().0), [16, 8, 16]);
        assert!(p.word(0.0, &mut |a| if a.slot == 4 { Mean::Waits } else { of(a) }).is_none());
        assert!((linear(128) - 0.2159).abs() < 1e-3 && linear(0) == 0.0);
    }

    #[test]
    fn a_sign_glows_by_night_and_has_a_colour_by_day() {
        let p = Paint { glow: Some(Glow { picture: pic(9), night: 200.0, day: 0.0, by_base: 0.0 }), ..plain(1) };
        let mut of = |a: &Ask| Mean::Is(if a.slot == 9 { [0.5, 0.1, 0.0, 1.0] } else { [0.5; 4] });
        let (night, by_hour) = p.word(0.0, &mut of).unwrap();
        assert!(by_hour && night & 1 == 1 && (glow(night)[0] - 100.0).abs() < 4.0);
        let (day, _) = p.word(1.0, &mut of).unwrap();
        assert_eq!((day & 1, rgb(day)), (0, [16; 3]));
        // One strength for both: nothing goes by the hour.
        let p = Paint { glow: Some(Glow { picture: pic(9), night: 200.0, day: -1.0, by_base: 0.0 }), ..plain(1) };
        assert_eq!(p.word(1.0, &mut of), Some((night, false)));
    }

    #[test]
    fn a_run_fills_as_its_pictures_come() {
        let mut paints: Vec<Option<Option<Paint>>> = vec![None, None, None];
        let (mut words, mut open, mut turns, mut was) = (vec![unknown(); 4], true, false, 0.0);
        let mut looks = 2;
        let mut look = |nth: usize| (nth != 1).then(|| plain(nth as u32));
        let corners = |nth: usize| [3, 3, 9][nth];
        let mut run = |looks: &mut usize, words: &mut Vec<u32>, open: &mut bool, of: &mut dyn FnMut(&Ask) -> Mean| {
            step(&mut paints, words, (open, &mut turns, &mut was), 0.0, looks, &mut look, &corners, of);
        };
        run(&mut looks, &mut words, &mut open, &mut |_| Mean::Waits);
        assert!(open && looks == 0 && words[1..] == [unknown(); 3]);
        looks = 2;
        run(&mut looks, &mut words, &mut open, &mut |a| Mean::Is([a.slot as f32 / 2.0; 4]));
        // Black, one nothing is known of, white; the whole by triangles.
        assert!(!open && looks == 1);
        assert_eq!([rgb(words[1]), rgb(words[2]), rgb(words[3])], [[1; 3], [6, 6, 5], [31; 3]]);
        assert_eq!(rgb(words[0])[0], 20);
        run(&mut looks, &mut words, &mut open, &mut |_| panic!("nothing is asked again"));
    }

    #[test]
    fn runs_lie_behind_the_top_level_once_each() {
        let mut r = Runs::default();
        assert_eq!([r.put(7, &[1, 2]), r.put(8, &[3]), r.put(7, &[1, 2])], [RUNS_AT as u32, RUNS_AT as u32 + 8, RUNS_AT as u32]);
        assert_eq!(r.words, [1, 2, 3]);
        assert_eq!(r.put(9, &vec![0; RUNS_BYTES as usize / 4]), 0);
        // The largest top level there can be ends before them: a node of boxes for three instances at least is far more than it has.
        assert!(super::super::TOP_AT + super::super::MOST as u64 * (64 + 128) < RUNS_AT);
    }

    /// A kind of material, its record and its blocks as the title lays them out in memory, from the record to the asks.
    #[test]
    fn a_kind_is_read_as_the_title_lays_it_out() {
        let at = |v: &[u8]| v.as_ptr() as u64;
        let mut fx = vec![0u8; 3400];
        let mut about = vec![0u8; 88];
        let places = vec![2u8, 0];
        let mut table = vec![0u8; 12 + 24 * 4];
        let name = b"standard_emissive_layer_inst\0".iter().copied().chain([0; 64]).collect::<Vec<u8>>();
        let mut names = Vec::new();
        for (a, b, number, member, kind) in [(1u32, ONE.base, 0u16, 0u16, 0u32), (TINTS, 5, 1, 0, 0), (GLOW[1], 6, 0, 2, 3)] {
            names.extend([a.to_le_bytes(), b.to_le_bytes(), (u32::from(number) | u32::from(member) << 16).to_le_bytes(), kind.to_le_bytes()].concat());
        }
        // One block of constants: its members stand behind its own 24 bytes; the third begins at 0x18.
        table[..2].copy_from_slice(&1u16.to_le_bytes());
        table[24 + 12 + 24 * 2..][..2].copy_from_slice(&0x18u16.to_le_bytes());
        about[1] = 2;
        about[4] = 3;
        about[8..16].copy_from_slice(&at(&places).to_le_bytes());
        about[80..88].copy_from_slice(&at(&names).to_le_bytes());
        fx[..8].copy_from_slice(&at(&about).to_le_bytes());
        fx[3208..3216].copy_from_slice(&at(&table).to_le_bytes());
        fx[0xD08..0xD10].copy_from_slice(&at(&name).to_le_bytes());
        let kind = Kind::read(at(&fx)).expect("a kind");
        assert!(kind.lamp && !kind.grey && kind.places == places);
        assert_eq!(kind.name(ONE.base, 0).map(|n| n.number), Some(0));
        assert!(kind.name(ONE.base, 3).is_none());
        let mut constants = vec![0u8; 64];
        constants[0x18..0x1C].copy_from_slice(&2500f32.to_le_bytes());
        let look = Look { kind: &kind, slots: 0, constants: at(&constants), heap: 0, cut: 0.0 };
        assert_eq!(look.value(GLOW[1], 0.0), 2500.0);
        assert!(look.glow().is_none(), "a lamp's bulb does not glow for itself");
    }
}

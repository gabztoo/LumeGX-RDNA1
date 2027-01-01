//! The words of a table from the records the title's view objects name (`flat::source`), against the title's
//! fill and the flat pass of today, both with the fill in the time. The tables are those of the city's captured
//! frames, by their counts.
//! `LARP_WARP=1 cargo test --release -p larp-gpu --lib flatbench::source -- --ignored --test-threads=1 --nocapture`

use super::super::flat::{Of, source::{From, Line, layout_words}};
use super::*;

/// Tables filled in four captured frames of the city (36,961), by what a stage reads of each: how many; bytes of
/// the fed heap, constants there, views of resources, of placed textures, of placed buffers, constants elsewhere;
/// the mean place of the last entry, plus one.
#[rustfmt::skip]
const FILLS: &[(u32, [u32; 6], u32)] = &[
    (12893, [0, 1, 0, 0, 0, 0], 1),
    (5011, [3, 1, 0, 0, 0, 0], 9),
    (2591, [2, 1, 0, 0, 0, 0], 6),
    (1432, [1, 0, 0, 0, 0, 0], 2),
    (1176, [2, 0, 0, 0, 0, 0], 2),
    (998, [0, 1, 3, 0, 0, 0], 4),
    (817, [0, 1, 2, 0, 0, 0], 3),
    (705, [0, 0, 1, 0, 0, 0], 1),
    (698, [1, 1, 0, 0, 0, 0], 7),
    (522, [3, 1, 2, 0, 0, 0], 12),
    (464, [2, 1, 2, 0, 0, 0], 11),
    (448, [4, 2, 0, 0, 0, 0], 8),
    (432, [4, 3, 1, 0, 0, 0], 11),
    (423, [0, 0, 2, 0, 0, 0], 2),
    (396, [4, 1, 0, 0, 0, 0], 8),
    (347, [0, 0, 3, 0, 0, 0], 3),
    (344, [0, 1, 1, 0, 0, 0], 3),
    (304, [1, 3, 0, 0, 2, 0], 9),
    (264, [2, 0, 3, 0, 0, 0], 5),
    (264, [0, 1, 0, 1, 0, 0], 3),
    (240, [3, 0, 0, 0, 0, 0], 5),
    (222, [3, 1, 0, 0, 1, 0], 8),
    (218, [3, 1, 1, 0, 0, 0], 11),
    (174, [0, 1, 4, 0, 0, 0], 5),
    (173, [2, 1, 0, 1, 0, 0], 8),
    (160, [4, 4, 7, 1, 0, 1], 17),
    (154, [1, 0, 2, 0, 0, 0], 3),
    (130, [0, 1, 2, 0, 0, 1], 8),
    (128, [0, 0, 5, 0, 0, 0], 5),
    (128, [0, 1, 5, 0, 0, 0], 6),
    (126, [3, 1, 0, 1, 0, 0], 8),
    (116, [4, 5, 9, 1, 0, 2], 21),
    (106, [0, 2, 0, 0, 0, 0], 2),
    (102, [1, 1, 1, 0, 0, 0], 3),
    (98, [1, 2, 0, 0, 0, 0], 7),
    (88, [0, 1, 2, 0, 1, 0], 4),
    (84, [0, 0, 7, 3, 1, 1], 12),
    (84, [1, 0, 9, 2, 1, 1], 14),
    (80, [0, 0, 2, 0, 1, 0], 3),
    (77, [0, 0, 4, 0, 0, 0], 4),
    (74, [2, 2, 0, 1, 0, 0], 10),
    (72, [1, 0, 5, 0, 0, 0], 6),
    (72, [4, 3, 6, 3, 2, 2], 22),
    (72, [2, 4, 2, 0, 0, 0], 10),
    (71, [1, 2, 2, 0, 0, 1], 9),
    (68, [0, 2, 0, 0, 2, 0], 9),
    (64, [0, 0, 2, 0, 0, 1], 3),
    (64, [0, 0, 4, 0, 0, 1], 5),
    (64, [6, 2, 0, 0, 0, 0], 10),
    (64, [0, 0, 9, 0, 0, 0], 9),
    (61, [0, 1, 0, 0, 1, 0], 9),
    (60, [3, 2, 1, 2, 2, 1], 13),
    (60, [3, 2, 1, 0, 0, 0], 11),
    (56, [2, 4, 1, 0, 0, 0], 10),
    (48, [1, 0, 3, 0, 0, 0], 4),
    (48, [0, 0, 6, 0, 0, 1], 7),
    (47, [0, 1, 0, 0, 2, 1], 9),
    (44, [4, 3, 1, 2, 1, 0], 13),
    (44, [4, 3, 7, 3, 1, 2], 22),
    (42, [2, 2, 4, 0, 0, 0], 12),
    (40, [0, 0, 0, 0, 1, 0], 1),
    (40, [0, 1, 5, 0, 1, 0], 7),
    (40, [0, 0, 2, 1, 0, 0], 3),
    (36, [0, 2, 2, 0, 1, 0], 10),
    (36, [4, 3, 4, 2, 2, 3], 23),
    (36, [1, 4, 3, 0, 0, 0], 8),
    (34, [4, 2, 0, 1, 0, 0], 8),
    (32, [0, 0, 3, 0, 0, 1], 4),
    (32, [5, 2, 0, 0, 0, 0], 9),
    (32, [4, 3, 0, 0, 1, 0], 11),
    (32, [0, 2, 8, 0, 0, 0], 10),
    (32, [0, 1, 4, 0, 0, 1], 6),
    (32, [0, 2, 5, 0, 0, 0], 8),
    (28, [1, 0, 1, 0, 0, 0], 3),
    (28, [2, 0, 4, 2, 3, 1], 12),
    (28, [1, 4, 4, 1, 2, 2], 17),
    (26, [4, 2, 1, 2, 1, 2], 14),
    (26, [1, 2, 2, 0, 0, 0], 6),
    (24, [1, 1, 1, 0, 3, 0], 6),
    (24, [1, 2, 1, 0, 0, 0], 5),
    (24, [5, 3, 1, 2, 0, 1], 14),
    (24, [3, 1, 0, 1, 1, 0], 9),
    (24, [1, 1, 9, 0, 0, 0], 12),
    (24, [0, 0, 9, 0, 0, 1], 10),
    (24, [0, 0, 1, 0, 0, 1], 2),
    (24, [2, 3, 9, 0, 0, 0], 15),
    (24, [0, 0, 6, 0, 0, 0], 6),
    (24, [0, 0, 2, 2, 0, 0], 4),
    (24, [1, 2, 14, 0, 0, 0], 24),
    (24, [2, 3, 13, 1, 0, 0], 24),
    (22, [4, 3, 1, 2, 1, 1], 14),
    (22, [4, 3, 5, 2, 1, 3], 23),
    (20, [0, 2, 1, 0, 0, 0], 3),
    (20, [4, 3, 0, 1, 0, 0], 11),
    (20, [2, 1, 7, 0, 0, 1], 11),
    (20, [0, 1, 1, 1, 0, 0], 3),
    (18, [4, 1, 2, 0, 0, 0], 11),
    (18, [2, 2, 0, 0, 3, 0], 7),
    (16, [1, 1, 0, 0, 3, 0], 6),
    (16, [1, 0, 0, 0, 3, 0], 4),
    (16, [1, 0, 0, 0, 2, 0], 3),
    (16, [4, 3, 3, 0, 0, 0], 10),
    (16, [0, 0, 1, 0, 1, 0], 2),
    (16, [1, 1, 10, 0, 0, 0], 12),
    (16, [1, 1, 6, 0, 0, 0], 8),
    (16, [1, 0, 6, 0, 0, 0], 7),
    (16, [0, 1, 19, 0, 0, 1], 21),
    (16, [4, 0, 0, 0, 0, 0], 6),
    (16, [1, 1, 7, 0, 0, 0], 9),
    (16, [5, 4, 0, 0, 0, 0], 12),
    (16, [0, 1, 9, 0, 0, 0], 10),
    (16, [1, 0, 9, 0, 0, 0], 10),
    (16, [1, 1, 20, 0, 0, 0], 22),
    (16, [0, 1, 14, 0, 0, 1], 18),
    (16, [1, 1, 6, 0, 0, 1], 10),
    (16, [0, 0, 10, 0, 0, 1], 11),
    (16, [2, 1, 7, 0, 0, 0], 10),
    (16, [1, 0, 6, 0, 0, 1], 8),
    (16, [0, 0, 11, 0, 0, 0], 12),
    (16, [2, 3, 8, 0, 0, 0], 15),
    (16, [0, 2, 4, 0, 0, 0], 6),
    (16, [2, 4, 3, 0, 0, 0], 10),
    (16, [1, 2, 3, 1, 0, 0], 8),
    (16, [0, 0, 7, 0, 0, 0], 7),
    (16, [0, 1, 8, 0, 0, 0], 9),
    (16, [2, 3, 11, 1, 0, 0], 24),
    (16, [0, 2, 2, 0, 0, 0], 4),
    (16, [0, 0, 7, 0, 0, 1], 8),
    (16, [2, 2, 6, 1, 0, 1], 17),
    (16, [2, 2, 7, 1, 0, 1], 18),
    (16, [0, 0, 5, 1, 0, 1], 7),
    (16, [2, 3, 8, 0, 1, 0], 17),
    (16, [1, 0, 2, 0, 0, 1], 5),
    (16, [4, 4, 6, 0, 0, 1], 15),
    (16, [1, 4, 5, 1, 1, 2], 17),
    (16, [4, 3, 6, 3, 1, 2], 22),
    (16, [4, 5, 8, 1, 0, 2], 21),
    (16, [2, 3, 1, 0, 0, 0], 6),
    (14, [0, 1, 5, 0, 2, 0], 8),
    (14, [0, 1, 2, 0, 2, 0], 5),
    (14, [1, 2, 1, 0, 1, 0], 5),
    (14, [1, 2, 10, 0, 0, 0], 18),
    (14, [0, 1, 2, 0, 1, 1], 10),
    (12, [1, 3, 4, 0, 0, 0], 8),
    (12, [5, 4, 5, 2, 1, 3], 23),
    (12, [5, 4, 7, 3, 1, 3], 23),
    (12, [5, 4, 7, 3, 1, 2], 22),
    (12, [0, 2, 5, 1, 0, 0], 10),
    (10, [0, 1, 6, 0, 0, 0], 7),
    (10, [6, 2, 2, 0, 1, 0], 11),
    (10, [6, 2, 1, 1, 1, 0], 11),
    (10, [4, 1, 0, 1, 0, 0], 9),
    (9, [1, 0, 1, 0, 1, 0], 3),
    (8, [0, 1, 7, 0, 0, 0], 8),
    (8, [0, 0, 1, 0, 1, 0], 2),
    (8, [3, 1, 2, 0, 1, 0], 7),
    (8, [1, 2, 0, 5, 0, 0], 10),
    (8, [1, 2, 1, 3, 0, 1], 9),
    (8, [1, 1, 5, 1, 0, 0], 9),
    (8, [1, 2, 2, 3, 0, 1], 9),
    (8, [0, 0, 5, 0, 0, 1], 6),
    (8, [0, 1, 3, 1, 0, 1], 7),
    (8, [0, 0, 2, 7, 1, 0], 10),
    (8, [0, 1, 5, 1, 0, 0], 7),
    (8, [0, 0, 3, 0, 1, 0], 4),
    (8, [1, 0, 7, 0, 0, 0], 8),
    (8, [0, 2, 12, 0, 0, 0], 15),
    (8, [0, 1, 5, 0, 0, 1], 7),
    (8, [1, 2, 9, 1, 0, 0], 13),
    (8, [2, 1, 6, 0, 0, 0], 9),
    (8, [3, 1, 8, 0, 1, 0], 13),
    (8, [2, 2, 0, 0, 1, 0], 7),
    (8, [0, 0, 5, 3, 0, 1], 9),
    (8, [1, 1, 3, 0, 0, 1], 6),
    (8, [1, 1, 12, 4, 0, 1], 19),
    (8, [2, 2, 1, 0, 0, 0], 6),
    (8, [1, 1, 5, 0, 0, 1], 9),
    (8, [0, 0, 14, 0, 0, 0], 15),
    (8, [1, 1, 13, 0, 0, 0], 19),
    (8, [4, 3, 2, 0, 1, 0], 10),
    (8, [0, 1, 10, 0, 0, 0], 11),
    (8, [4, 4, 8, 0, 0, 0], 16),
    (8, [2, 3, 10, 0, 0, 0], 30),
    (8, [1, 1, 2, 0, 0, 0], 4),
    (8, [0, 0, 8, 0, 0, 0], 15),
    (8, [1, 1, 8, 0, 0, 0], 19),
    (8, [1, 0, 10, 0, 0, 1], 14),
    (8, [1, 2, 3, 0, 0, 0], 8),
    (8, [1, 0, 7, 0, 0, 1], 9),
    (8, [2, 2, 14, 1, 0, 0], 21),
    (8, [1, 1, 9, 1, 0, 1], 14),
    (8, [1, 2, 9, 4, 0, 0], 16),
    (8, [0, 0, 5, 2, 0, 0], 7),
    (8, [0, 0, 5, 1, 0, 0], 6),
    (8, [1, 2, 2, 4, 0, 0], 12),
    (8, [2, 2, 1, 1, 0, 0], 6),
    (8, [1, 2, 1, 1, 0, 0], 5),
    (8, [1, 2, 1, 1, 1, 0], 6),
    (8, [2, 2, 8, 1, 0, 1], 19),
    (8, [2, 2, 6, 1, 0, 0], 21),
    (8, [2, 2, 22, 2, 0, 0], 28),
    (8, [2, 1, 1, 0, 1, 0], 5),
    (8, [1, 1, 0, 1, 0, 0], 3),
    (8, [0, 1, 2, 4, 0, 0], 18),
    (8, [1, 3, 19, 2, 0, 0], 43),
    (8, [2, 2, 7, 2, 0, 1], 19),
    (8, [0, 0, 12, 4, 0, 1], 17),
    (8, [2, 3, 12, 1, 0, 0], 20),
    (8, [1, 1, 4, 2, 0, 0], 8),
    (8, [1, 1, 7, 1, 0, 0], 21),
    (8, [2, 3, 13, 0, 0, 0], 20),
    (8, [0, 0, 7, 1, 0, 1], 11),
    (8, [2, 2, 5, 1, 0, 1], 16),
    (8, [1, 1, 12, 0, 0, 1], 19),
    (8, [1, 1, 22, 4, 0, 1], 29),
    (8, [1, 1, 14, 1, 0, 0], 20),
    (8, [0, 0, 6, 1, 0, 0], 7),
    (8, [0, 0, 4, 1, 0, 0], 7),
    (8, [2, 2, 8, 0, 0, 0], 13),
    (8, [1, 0, 13, 0, 0, 1], 15),
    (8, [1, 1, 7, 0, 0, 1], 10),
    (8, [4, 2, 1, 0, 1, 0], 11),
    (8, [3, 2, 1, 2, 2, 2], 14),
    (8, [5, 3, 0, 0, 0, 0], 11),
    (8, [4, 3, 4, 2, 1, 3], 22),
    (8, [4, 3, 3, 2, 2, 2], 22),
    (8, [0, 2, 3, 0, 0, 0], 9),
    (6, [4, 3, 3, 2, 2, 3], 23),
    (6, [2, 1, 0, 0, 2, 0], 5),
    (6, [2, 2, 0, 2, 0, 0], 6),
    (4, [3, 0, 2, 0, 0, 0], 7),
    (4, [0, 2, 0, 0, 3, 0], 5),
    (4, [1, 0, 6, 1, 0, 0], 9),
    (4, [1, 0, 1, 1, 0, 0], 3),
    (4, [1, 0, 4, 0, 0, 0], 7),
    (4, [3, 0, 4, 0, 0, 0], 7),
    (4, [4, 3, 5, 3, 2, 2], 22),
    (4, [1, 0, 7, 1, 0, 0], 9),
    (4, [1, 0, 0, 0, 2, 0], 3),
    (4, [2, 0, 1, 0, 1, 0], 4),
    (4, [2, 1, 4, 0, 0, 0], 7),
    (4, [0, 1, 8, 2, 1, 1], 14),
    (4, [4, 3, 0, 1, 1, 0], 11),
    (4, [2, 3, 0, 1, 0, 0], 6),
    (4, [0, 3, 8, 0, 0, 0], 11),
    (2, [0, 0, 0, 0, 1, 0], 1),
    (2, [1, 1, 3, 0, 1, 0], 8),
    (2, [1, 3, 1, 0, 0, 0], 5),
    (2, [0, 1, 2, 1, 0, 0], 4),
    (2, [0, 3, 5, 1, 0, 0], 9),
    (2, [0, 3, 6, 0, 0, 0], 9),
    (2, [1, 0, 2, 0, 1, 0], 4),
    (2, [0, 2, 7, 1, 0, 0], 11),
    (2, [0, 1, 12, 0, 0, 0], 20),
    (2, [0, 3, 4, 0, 0, 0], 7),
    (2, [1, 2, 0, 1, 0, 0], 6),
];
/// Entries a layout names that no stage reads, of 100 tables: 5.4 entries a fill were counted, 3.3 of them read. Two
/// of three are bytes, as counted.
const UNREAD: u32 = 210;
/// Tables a list, and different views of 100 tables' (a list's lasting entries were 3.2 times its different ones).
const FILLED: usize = 186;
const POOL: u32 = 64;
const LISTS: usize = 24;
/// Records of the ring a thread fills its tables in.
const RING: u32 = 1 << 16;
/// Each kind of table with this many layouts and programs.
const VARIANTS: u32 = 4;
const LASTING: usize = 3 * 4096;
const FRESH: usize = 16384;

/// A layout and the program that reads it.
struct Shape {
    layout: Box<[u32]>,
    len: u32,
    /// By layout word: 0 bytes, 1 constant in the fed heap, 2 resource, 3 placed, 4 constant elsewhere, 5 null constant.
    kinds: Vec<u8>,
    /// By place: a list's own.
    own: Vec<bool>,
    plan: Plan,
}

fn shape(rng: &mut Rng, row: &(u32, [u32; 6], u32), own: u32) -> Shape {
    let [bytes, heap, resource, texture, buffer, elsewhere] = row.1;
    // (Kind, read.)
    let mut srv: Vec<(u8, bool)> = Vec::new();
    let mut cbv: Vec<(u8, bool)> = Vec::new();
    srv.extend((0..bytes).map(|_| (0, true)));
    srv.extend((0..resource).map(|_| (2, true)));
    srv.extend((0..texture + buffer).map(|_| (3, true)));
    cbv.extend((0..heap).map(|_| (1, true)));
    cbv.extend((0..elsewhere).map(|_| (if own == 0 { 1 } else { 4 }, true)));
    for _ in 0..rng.about(UNREAD) {
        srv.push((if rng.of(3) < 2 { 0 } else { 2 }, false));
    }
    for _ in 0..rng.about(own) {
        cbv.push((5, false));
    }
    let all: Vec<_> = srv.iter().chain(&cbv).copied().collect();
    let len = row.2.max(all.len() as u32);
    let mut places: Vec<u32> = (0..len).collect();
    for k in (1..len as usize).rev() {
        places.swap(k, rng.of(k as u32 + 1) as usize);
    }
    let mut layout = vec![0u32; 6 + all.len()];
    (layout[2], layout[3]) = (len | (srv.len() as u32) << 24, (cbv.len() as u32) << 24);
    let (mut named, mut owned) = (Vec::new(), vec![false; len as usize]);
    for (n, &(kind, read)) in all.iter().enumerate() {
        layout[6 + n] = places[n] << 16 | n as u32;
        owned[places[n] as usize] = kind >= 4;
        if read {
            named.push((places[n], if n < srv.len() { ResourceType::Srv } else { ResourceType::Cbv }));
        }
    }
    named.sort_unstable_by_key(|n| n.0);
    Shape { layout: layout.into(), len, kinds: all.iter().map(|a| a.0).collect(), own: owned, plan: Plan::of_table(&named) }
}

fn shapes(own: u32) -> Vec<Shape> {
    let mut rng = Rng(0x51ab_1e5e_ed00_0001);
    FILLS.iter().flat_map(|row| (0..VARIANTS).map(|_| shape(&mut rng, row, own)).collect::<Vec<_>>()).collect()
}

/// An object of the title's: its record's address at 0x18.
#[derive(Clone, Copy)]
#[repr(C, align(64))]
struct Object([u64; 8]);

/// A thread's view objects, their records and those records' lines: the lasting first, then the ones made for a table.
struct Source {
    objects: Vec<Object>,
    records: Vec<[u64; 4]>,
    lines: Vec<Line>,
    null: Box<Object>,
}

fn source() -> Source {
    let v = views();
    let mut records: Vec<[u64; 4]> = v.entries.iter().chain(&v.placed).chain(&v.every).copied().collect();
    records.resize(LASTING + FRESH, [0; 4]);
    let base = records.as_ptr() as u64;
    let objects = (0..records.len() as u64).map(|n| Object([0, 0, 0, base + n * 32, 0, 0, 0, 0])).collect();
    Source { objects, lines: vec![Line::default(); records.len()], records, null: Box::new(Object([0; 8])) }
}

/// One table: its shape and by layout word the object's number.
struct Fill<'a> {
    shape: &'a Shape,
    objects: Vec<u32>,
    /// The records made for it, with their numbers.
    fresh: Vec<(u32, [u64; 4])>,
    binds: u32,
}

fn fills<'a>(shapes: &'a [Shape], seed: u64, outside: u64, again: u32) -> Vec<Vec<Fill<'a>>> {
    let mut rng = Rng(seed | 1);
    let total: u32 = FILLS.iter().map(|f| f.0).sum();
    (0..LISTS)
        .map(|_| {
            let pool: Vec<u32> = (0..POOL).map(|_| rng.of(4096)).collect();
            let mut made = LASTING as u32;
            (0..FILLED)
                .map(|_| {
                    let mut at = rng.of(total);
                    let row = FILLS.iter().position(|f| at < f.0 || { at -= f.0; false }).unwrap();
                    let shape = &shapes[row * VARIANTS as usize + rng.of(VARIANTS) as usize];
                    let (mut objects, mut fresh) = (Vec::new(), Vec::new());
                    for &kind in &shape.kinds {
                        if kind == 2 || kind == 3 {
                            // (Of placed memory: one of three is asked about at every bind.)
                            let from = if kind == 2 { 0 } else if rng.of(3) == 0 { 8192 } else { 4096 };
                            objects.push(from + pool[rng.of(POOL) as usize]);
                            continue;
                        }
                        let fed = FED.0 + u64::from(rng.of(0x3f_0000)) * 256;
                        fresh.push((made, match kind {
                            0 => placed_buffer(false, true, fed, 256),
                            1 => constant(fed, 256),
                            4 => constant(outside + u64::from(rng.of(64)) * 256, 256),
                            _ => constant(0, 0),
                        }));
                        objects.push(made);
                        made += 1;
                    }
                    assert!(made as usize <= LASTING + FRESH);
                    Fill { shape, objects, fresh, binds: 1 + rng.about(again) }
                })
                .collect()
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Way {
    /// The table set, the state live, the counts.
    Around,
    /// The title's fill, then the flat pass.
    Today,
    /// The words from the objects' records; from the lines beside them.
    Record,
    Lined,
}
const WAYS: [Way; 4] = [Way::Around, Way::Today, Way::Record, Way::Lined];

/// What of the lasting views the processor has at hand when a list begins.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cold {
    Warm,
    /// Gone from the core's own caches.
    Core,
    /// In memory alone: the objects, records, lines, table entries and kept views.
    Memory,
}

fn flush(at: u64) {
    // SAFETY: an address of the bench's or of a table that lives as long as the process.
    unsafe { std::arch::x86_64::_mm_clflush(at as *const u8) };
}

struct Filler {
    way: Way,
    r: Recorder,
    /// By root slot: each entry's record.
    records: Vec<Vec<u64>>,
}

impl Filler {
    fn new(way: Way) -> Filler {
        Filler { way, r: Recorder::new(Form::Flat), records: vec![Vec::new(); SLOTS] }
    }

    /// One list: ns. `ring`: where the next table goes, in records from `start`.
    #[allow(clippy::too_many_arguments)]
    fn list(
        &mut self,
        b: &Bench,
        s: &mut Source,
        (start, ring): (u64, &mut u32),
        fills: &[Fill<'_>],
        (cold, walk): (Cold, &mut [u64]),
        mut out: Option<&mut Vec<(u32, usize)>>,
    ) -> u64 {
        let heap = b.heap;
        self.r.state.set_heaps(&[std::ptr::from_ref(heap).cast_mut().cast()]);
        let base = s.records.as_ptr() as u64;
        if cold != Cold::Warm {
            for w in walk.iter_mut().step_by(8) {
                *w = w.wrapping_add(1);
            }
        }
        if cold == Cold::Memory {
            for &n in fills.iter().flat_map(|f| &f.objects).filter(|&&n| (n as usize) < LASTING) {
                let n = n as usize;
                let r = crate::descriptor::staged_of(&s.records[n]).unwrap();
                stage::lines_for_test(&r).into_iter().filter(|&a| a != 0).for_each(|a| flush(a as u64));
                flush(&raw const s.objects[n] as u64);
                flush(&raw const s.records[n] as u64);
                flush(&raw const s.lines[n] as u64);
            }
            // SAFETY: a fence.
            unsafe { std::arch::x86_64::_mm_mfence() };
        }
        // What the title makes for the list's own draws, just before them: so with their lines.
        let moved = stage::moved();
        let first = self.r.state.live.begin();
        self.r.state.seen.begin(&self.r.list, first);
        let host = heap.host().unwrap();
        let heap_key = std::ptr::from_ref(heap) as usize;
        let of = Of { list: &self.r.list, host, heap, heap_key, table: start, first: 0, layout: 0 };
        let frame = stage::use_frame();
        // (Each way finds the lists' objects as the title has them bound: by slot.)
        let mut bound: Vec<Vec<u64>> = Vec::with_capacity(fills.len());
        for f in fills {
            for &(n, record) in &f.fresh {
                let n = n as usize;
                s.objects[n].0[3] = base + n as u64 * 32;
                s.records[n] = record;
                s.lines[n] = self.r.state.line_of(&mut false, &of, base + n as u64 * 32, frame, moved);
            }
            bound.push(f.objects.iter().map(|&n| &raw const s.objects[n as usize] as u64).collect());
        }
        let lines = s.lines.as_mut_ptr();
        let null = &raw const *s.null as u64;
        let (state, list) = (&mut *self.r.state, &self.r.list);
        let began = Instant::now();
        for (i, f) in fills.iter().enumerate() {
            let slot = i % SLOTS;
            let len = f.shape.len;
            if *ring + len > RING {
                *ring = 0;
            }
            let table = start + u64::from(*ring) * 32;
            *ring += len;
            let layout = f.shape.layout.as_ptr() as u64;
            let from = From { objects: &bound[i], base, lines, lined: self.way == Way::Lined };
            if self.way == Way::Today {
                for (word, _) in layout_words(layout) {
                    let object = from.objects[(word & 0x7FF) as usize];
                    let at = if object == 0 { null } else { from.record(word) };
                    // SAFETY: a record of the bench's to an entry of this thread's ring.
                    unsafe { ((table + (u64::from(word) >> 11 & 0x7FE0)) as *mut [u64; 4]).write(*(at as *const [u64; 4])) };
                }
            }
            tablefill::note(table, layout);
            state.set_table(false, slot as u32, table);
            for _ in 0..f.binds {
                let plan = &f.shape.plan;
                let got = match self.way {
                    Way::Around => Ok((state.ready_for_test(list, heap, table).0, 0)),
                    Way::Today => bind_one(state, list, heap, table, slot, plan, &[], Form::Flat),
                    Way::Record | Way::Lined => {
                        let (first, now) = state.ready_for_test(list, heap, table);
                        let table_plan = &plan.tables[0];
                        let reads = Reads { named: plan.named(table_plan), bits: plan.named_bits(table_plan), picks: &[] };
                        let of = Of { list, host, heap, heap_key, table, first, layout };
                        // (As the bind of today, which asks for the buffer's view first.)
                        state.arena_view_for_test(heap_key, host);
                        state.source_table(&of, slot, (&from, &mut self.records[slot]), (plan, table_plan), &reads, now)
                    }
                };
                let got = got.unwrap_or_else(|_| panic!("a table not bound"));
                std::hint::black_box(got);
                if let Some(out) = &mut out {
                    out.push(got);
                }
            }
        }
        began.elapsed().as_nanos() as u64
    }
}

fn source_bench() -> Bench {
    bench_of(RING * (THREADS as u32 + 1))
}

/// Both forms name what today's names, and leave the state's bits as it does.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn the_source_gives_todays_words() {
    let _one = crate::softdevice::one();
    let b = source_bench();
    let shapes = shapes(50);
    let mut walk = vec![0u64; 1 << 19];
    let mut s = source();
    let mut ring = 0;
    let (mut words, mut own) = (0, 0);
    for fills in fills(&shapes, 77, b.outside, 60) {
        let mut ways = [Way::Today, Way::Record, Way::Lined].map(Filler::new);
        let mut got: [Vec<(u32, usize)>; 3] = Default::default();
        for (w, got) in ways.iter_mut().zip(&mut got) {
            w.list(&b, &mut s, (b.start, &mut ring), &fills, (Cold::Memory, &mut walk), Some(got));
        }
        for other in [1, 2] {
            let mut at = 0;
            for f in &fills {
                for _ in 0..f.binds {
                    let (x, y) = (td::words_from(got[0][at].0, got[0][at].1), td::words_from(got[other][at].0, got[other][at].1));
                    assert_eq!(x.len(), y.len());
                    for (k, (x, y)) in x.iter().zip(y).enumerate() {
                        assert!(x == y || f.shape.own[k], "entry {k}: {x:#x} {y:#x}");
                        words += 1;
                        own += usize::from(f.shape.own[k]);
                    }
                    at += 1;
                }
            }
            assert_eq!(bits(&ways[0].r.state.seen), bits(&ways[other].r.state.seen));
        }
        ways.iter_mut().for_each(|w| w.r.end());
    }
    println!("{words} words the same, {own} of them a list's own");
    assert!(words > 10_000 && own > 100);
}

windows::core::link!("kernel32.dll" "system" fn GetCurrentProcess() -> isize);
windows::core::link!("kernel32.dll" "system" fn SetProcessAffinityMask(process: isize, mask: usize) -> i32);
windows::core::link!("kernel32.dll" "system" fn GetProcessAffinityMask(process: isize, own: *mut usize, system: *mut usize) -> i32);

/// ns a table with its fill and its binds, the ways in turns on each thread. The last case: 6 threads on the first
/// eight processors, four more threads at work there. `LARP_BENCH_ROUNDS`: rounds of the lists.
#[test]
#[ignore = "the software device: LARP_WARP=1; run alone"]
fn benchmark_source() {
    let _one = crate::softdevice::one();
    let b = source_bench();
    let rounds: usize = std::env::var("LARP_BENCH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    views();
    let (mut all, mut system) = (0usize, 0usize);
    // SAFETY: this process, the out pointers ours.
    assert!(unsafe { GetProcessAffinityMask(GetCurrentProcess(), &raw mut all, &raw mut system) } != 0);
    for (name, own, again) in [("no own entries", 0, 30), ("own entries, 0.5 a table", 50, 30), ("no own, bound 2.6 times", 0, 160)] {
        let shapes = shapes(own);
        for (threads, load) in [(1, 0), (THREADS, 0), (THREADS, 4)] {
            if load != 0 {
                // SAFETY: this process, eight of its processors.
                assert!(unsafe { SetProcessAffinityMask(GetCurrentProcess(), 0xFF) } != 0);
            }
            for cold in [Cold::Warm, Cold::Core, Cold::Memory] {
                let gate = std::sync::Barrier::new(threads);
                let done = std::sync::atomic::AtomicBool::new(false);
                let (b, gate, shapes, done) = (&b, &gate, &shapes, &done);
                let one = move |n: usize| {
                    let b: &Bench = b;
                    let lists = fills(shapes, 1000 + n as u64 * 7919, b.outside, again);
                    let mut s = source();
                    let mut walk = vec![0u64; 1 << 19];
                    let mut ways = WAYS.map(Filler::new);
                    let mut times: [Vec<f64>; 4] = Default::default();
                    let start = b.start + n as u64 * u64::from(RING) * 32;
                    let mut ring = 0;
                    gate.wait();
                    for round in 0..rounds {
                        for (l, list) in lists.iter().enumerate() {
                            for w in 0..4 {
                                let w = (w + l + round) % 4;
                                let ns = ways[w].list(b, &mut s, (start, &mut ring), list, (cold, &mut walk), None);
                                ways[w].r.end();
                                if round > 0 {
                                    times[w].push(ns as f64 / FILLED as f64);
                                }
                            }
                        }
                    }
                    times
                };
                let got: Vec<_> = std::thread::scope(|s| {
                    let busy: Vec<_> = (0..load)
                        .map(|_| {
                            s.spawn(move || {
                                let mut mine = vec![1u64; 1 << 20];
                                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                                    for w in mine.iter_mut().step_by(8) {
                                        *w = w.wrapping_mul(31).wrapping_add(7);
                                    }
                                    std::hint::black_box(&mine);
                                }
                            })
                        })
                        .collect();
                    let run: Vec<_> = (0..threads).map(|n| s.spawn(move || one(n))).collect();
                    let got = run.into_iter().map(|r| r.join()).collect::<Vec<_>>();
                    done.store(true, std::sync::atomic::Ordering::Relaxed);
                    busy.into_iter().for_each(|b| b.join().unwrap());
                    got.into_iter().map(|g| g.unwrap()).collect()
                });
                let middle = |f: usize| {
                    let mut all: Vec<f64> = got.iter().flat_map(|g: &[Vec<f64>; 4]| g[f].iter().copied()).collect();
                    all.sort_unstable_by(f64::total_cmp);
                    all[all.len() / 2]
                };
                let [around, today, record, lined] = [0, 1, 2, 3].map(middle);
                let less = |x: f64| 100.0 * (1.0 - x / today);
                println!(
                    "{name:26} {threads} thr{} {:6}: around {around:4.0}  today {today:5.0}  record {record:5.0} ({:4.1} % less)  lined {lined:5.0} ({:4.1} % less; {:4.1} % without what is around)",
                    if load != 0 { " of 8, loaded" } else { "" },
                    format!("{cold:?}"),
                    less(record),
                    less(lined),
                    100.0 * (1.0 - (lined - around) / (today - around)),
                );
            }
            if load != 0 {
                // SAFETY: as above, all of them again.
                assert!(unsafe { SetProcessAffinityMask(GetCurrentProcess(), all) } != 0);
            }
        }
    }
}

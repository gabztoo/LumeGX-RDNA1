//! Parts of the translator that name the programs they change, each behind a switch of its own,
//! on RDNA 1 (RX 5000) alone but for those with code of their own ([`Part::code`]), which are for every card ([`Part::holds_here`]): three are on there unless their switch is `0`, the others are tried
//! one by one and off unless it is `1` ([`List::usual`]).
//!
//! A switch that is part of the global key ([`crate::SWITCHES`]) makes every program again.
//! These name the programs they change ([`LISTS`], data beside the rules by hash), and the key
//! of a kept translation takes the part of its own program ([`super::by_hash::rules_for`]):
//! turning one on makes its programs again and no other, turning it off finds what was kept.
//! No program is in two lists (a test holds them to it), so whatever is on together, each
//! program has the form it has with its one part alone.

use super::by_hash;

/// What is done differently for a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Joins a branch's region shares with code outside it split, as
    /// [`super::structured_exits`], in the programs of car paint, mirrors and eyes that need
    /// more registers than the card has.
    CarExits = 1,
    /// The same in big programs that kill pixels ([`super::kill_splits`]).
    KillSplits = 2,
    /// Lanes past the loop limit leave by the loop's own exit ([`super::loop_exits`]), and
    /// what [`Part::AlikeReads`] does in the programs that then have no discard left.
    LoopExits = 3,
    /// First-lane reads of what every lane holds alike left out (`bitcode::lanes`).
    AlikeReads = 4,
    /// Loads of three dwords through a typed view of a fixed table place made one dword at a
    /// time ([`super::BY_DWORDS`]): the host needs no view that begins off an element of its
    /// buffer then, which it has no lawful way to make on a card without views by byte offset.
    BoxDwords = 5,
    /// The loops of the tiled light over a pixel's lights bounded by what the light volume and a light's
    /// record can hold, with no limit of ours beside the title's own tests ([`super::lightwalk`]).
    LightWalk = 6,
    /// [`Part::LightWalk`] for the other programs of the tiled light with the same loops, by a switch of their own.
    LightWalks = 7,
    /// The question whether a cell around a probe's place is empty asked by 8 reads side by side instead of a tree of
    /// branches ([`by_hash::ROOM_CELLS_CODE`]).
    RoomCells = 8,
    /// The light of the screen's probes summed for every second pixel a frame, in turn, and stored for both of the pair
    /// ([`by_hash::GATHER_HALF_CODE`]).
    GatherHalf = 9,
    /// The rays for the light of smoke, glass and leaves sent for every second cell of the grid it stands in, in turn
    /// ([`by_hash::GRID_HALF_CODE`]).
    GridHalf = 10,
    /// The light of small lamps kept in the light probes over a frame whose rays miss them ([`by_hash::LAMP_HOLD_CODE`]).
    LampHold = 11,
}

struct List {
    part: Part,
    switch: &'static str,
    /// Whether it is on where its switch is not set.
    usual: bool,
    /// Sorted.
    programs: &'static [u64],
}

const LISTS: [List; 11] = [
    List { part: Part::CarExits, switch: "LARP_CAR_EXITS", usual: false, programs: include!("by_hash/car_exits.rs") },
    List { part: Part::KillSplits, switch: "LARP_KILL_SPLITS", usual: true, programs: include!("by_hash/kill_splits.rs") },
    List { part: Part::LoopExits, switch: "LARP_LOOP_EXITS", usual: true, programs: include!("by_hash/loop_exits.rs") },
    List { part: Part::AlikeReads, switch: "LARP_ALIKE_READS", usual: true, programs: include!("by_hash/alike_reads.rs") },
    // cascadeshadows_classify:CS_ShadowTileClassify, which reads the boxes of the interiors.
    List { part: Part::BoxDwords, switch: "LARP_BOX_DWORDS", usual: false, programs: &[0x9991_e29f_eaa2_6e3e] },
    // TL_PS_NoDir_PBR_MATERIAL_TRANSLUCENCY, the draw one player's RX 5600 XT stopped at three times.
    List { part: Part::LightWalk, switch: "LARP_LIGHT_WALK", usual: false, programs: &[0x1702_071f_810b_ed34] },
    List { part: Part::LightWalks, switch: "LARP_LIGHT_WALKS", usual: false, programs: include!("by_hash/light_walks.rs") },
    // CS_ScreenProbes_ActivateRays: which rays the screen probes of the title's ray-traced light send.
    List { part: Part::RoomCells, switch: "LARP_ROOM_CELLS", usual: false, programs: &[by_hash::ROOM_CELLS] },
    // CS_FinalGather, both forms in use.
    List { part: Part::GatherHalf, switch: "LARP_GATHER_HALF", usual: false, programs: by_hash::GATHER_HALF },
    // CS_GatherAlphaVBuffer_WithFar, and CS_ShadeAlpha behind it.
    List { part: Part::GridHalf, switch: "LARP_GRID_HALF", usual: false, programs: by_hash::GRID_HALF },
    // CS_ScreenProbes_RadianceSpatialFilter.
    List { part: Part::LampHold, switch: "LARP_LAMP_HOLD", usual: false, programs: &[by_hash::LAMP_HOLD] },
];

/// The lists turned on beside the switches ([`turn_on`]), a bit each.
static TURNED_ON: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Turns on the list of `switch` as `1` does, before the first program is translated.
pub fn turn_on(switch: &str) {
    if let Some(k) = place_of(switch) {
        TURNED_ON.fetch_or(1 << k, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether each list is on by its switch or was turned on, in the order of [`LISTS`]; the card is asked at each use.
fn asked() -> [bool; LISTS.len()] {
    static ASKED: std::sync::OnceLock<[bool; LISTS.len()]> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        let turned = TURNED_ON.load(std::sync::atomic::Ordering::Relaxed);
        let var = |name: &str| std::env::var(name).ok();
        std::array::from_fn(|k| {
            let own = var(LISTS[k].switch);
            // (`LARP_LIGHT_HALF`: this and the light cache's half, `larp-gpu` `cachehalf`, unless its own switch says otherwise)
            let value = if LISTS[k].part == Part::GatherHalf { own.or_else(|| var("LARP_LIGHT_HALF")) } else { own };
            turned & 1 << k != 0 || is_on(LISTS[k].usual, value.as_deref())
        })
    })
}

/// A switch's value: `1` on, `0` off, anything else as it is without it.
fn is_on(usual: bool, value: Option<&str>) -> bool {
    match value.map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => usual,
    }
}

fn listed(asked: &[bool; LISTS.len()], h: u64) -> Option<Part> {
    LISTS.iter().zip(asked).find(|(l, on)| **on && l.programs.binary_search(&h).is_ok()).map(|(l, _)| l.part)
}

/// The part of the program of hash `h` ([`by_hash::hash`]) on this host.
pub fn part_of(h: u64) -> Option<Part> {
    listed(&asked(), h).filter(|p| p.holds_here())
}

/// The part of the program being translated on this thread.
pub(super) fn here() -> Option<Part> {
    #[cfg(test)]
    if let Some(part) = TEST_PART.get() {
        return part;
    }
    part_of(by_hash::current_hash())
}

impl Part {
    /// Whether this host's card is one it is for.
    fn holds_here(self) -> bool {
        self.code().is_some() || super::lower::host_rdna1()
    }

    /// The code it puts in place of the title's.
    pub(super) fn code(self) -> Option<&'static [by_hash::Code]> {
        match self {
            Part::RoomCells => Some(by_hash::ROOM_CELLS_CODE),
            Part::GatherHalf => Some(by_hash::GATHER_HALF_CODE),
            Part::GridHalf => Some(by_hash::GRID_HALF_CODE),
            Part::LampHold => Some(by_hash::LAMP_HOLD_CODE),
            _ => None,
        }
    }
}

/// The code of the parts that are on and have some.
pub(super) fn codes_on() -> impl Iterator<Item = &'static [by_hash::Code]> {
    #[cfg(test)]
    if let Some(part) = TEST_PART.get() {
        return part.and_then(Part::code).into_iter().collect::<Vec<_>>().into_iter();
    }
    LISTS.iter().zip(asked()).filter(|(_, on)| *on).filter_map(|(l, _)| l.part.code()).collect::<Vec<_>>().into_iter()
}

/// How many parts there are.
pub const COUNT: usize = LISTS.len();

impl Part {
    /// Its place among them, from 0.
    pub fn place(self) -> usize {
        LISTS.iter().position(|l| l.part == self).unwrap_or(0)
    }
}

/// The place of the part `switch` turns on.
pub fn place_of(switch: &str) -> Option<usize> {
    LISTS.iter().position(|l| l.switch == switch)
}

/// [`part_of`] of a container.
pub fn of_container(container: &[u8]) -> Option<Part> {
    part_of(by_hash::hash(&crate::Container::parse(container).ok()?))
}

/// The switches that are on and have a part on this host, with how many programs each lists.
pub fn on() -> Vec<(&'static str, usize)> {
    LISTS.iter().zip(asked()).filter(|(l, on)| *on && l.part.holds_here()).map(|(l, _)| (l.switch, l.programs.len())).collect()
}

/// Whether the part of `switch` is on for its programs on this host.
pub fn is_on_here(switch: &str) -> bool {
    on().iter().any(|(s, _)| *s == switch)
}

/// The switches that are set to `1` and do nothing on this host.
pub fn without_effect() -> Vec<&'static str> {
    LISTS.iter().filter(|l| !l.part.holds_here() && std::env::var(l.switch).is_ok_and(|v| v.trim() == "1")).map(|l| l.switch).collect()
}

#[cfg(test)]
thread_local! {
    /// Tests: [`here`] on this thread, in place of the switches, the lists and the card.
    pub(crate) static TEST_PART: std::cell::Cell<Option<Option<Part>>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_sorted_and_no_program_is_in_two() {
        let mut all = std::collections::HashSet::new();
        for l in &LISTS {
            assert!(l.programs.is_sorted_by(|a, b| a < b), "{}", l.switch);
            for h in l.programs {
                assert!(all.insert(h), "{h:016x} is in {} and in another list", l.switch);
            }
        }
    }

    /// Three are on where nothing is set and `0` takes each back; the others wait for a `1`.
    #[test]
    fn what_is_on_without_a_switch() {
        let usual: Vec<_> = LISTS.iter().filter(|l| is_on(l.usual, None)).map(|l| l.switch).collect();
        assert_eq!(usual, ["LARP_KILL_SPLITS", "LARP_LOOP_EXITS", "LARP_ALIKE_READS"]);
        for l in &LISTS {
            assert!(is_on(l.usual, Some(" 1 ")) && !is_on(l.usual, Some("0")));
            assert_eq!(is_on(l.usual, Some("")), l.usual);
        }
    }

    /// What is on together gives each program the part it has alone.
    #[test]
    fn a_program_has_one_part_whatever_is_on() {
        let alone = |k: usize| std::array::from_fn(|i| i == k);
        for (k, l) in LISTS.iter().enumerate() {
            for &h in l.programs {
                assert_eq!(listed(&[true; LISTS.len()], h), Some(l.part));
                assert_eq!(listed(&alone(k), h), Some(l.part));
                assert_eq!(listed(&[false; LISTS.len()], h), None);
            }
        }
    }

    /// The code of `Part::RoomCells`, walked instruction by instruction: it answers for every way the 8 cells can lie about the
    /// edges of the grid and be set, and goes on where the tree it stands for ends.
    #[test]
    fn the_eight_cells_side_by_side_answer_as_asked_one_by_one() {
        // each: x, y, z, across, up, level, flags, the answer, the end of the tree
        let names = [("s80", "s90", "s18", "s92", "s93", "s75", "s27", "v20", 0x2a068), ("s75", "s26", "s18", "s84", "s85", "s27", "s24", "v17", 0x50708)];
        for (rule, (x, y, z, d, h, c, f, out, end)) in by_hash::ROOM_CELLS_CODE.iter().zip(names) {
            assert!(rule.from + 4 * rule.words.len() <= rule.to);
            // (behind it the program's end, wherever the jump goes)
            let bytes: Vec<u8> = rule.words.iter().copied().chain(std::iter::repeat(0xBF81_0000)).take(rule.len / 4).flat_map(u32::to_le_bytes).collect();
            let text: Vec<(usize, String)> = crate::gfx10::decode(&bytes).unwrap().iter().map(|i| (i.offset, i.text(false))).filter(|t| t.0 < 4 * rule.words.len()).collect();
            let (across, up) = (3u32, 2u32);
            let edge = |n: u32| [0, n - 1, n, u32::MAX];
            for (n, at) in (0..64).map(|n| (n, [edge(across)[n & 3], edge(across)[n >> 2 & 3], edge(up)[n >> 4]])) {
                for empty in 0..2 * across * across * up {
                    let cell = |i: u32| if i == empty { 0xdfff_ffff } else { 0x2000_0000 | i };
                    let mut r: std::collections::HashMap<String, u32> = Default::default();
                    let level = (n % 2) as u32;
                    for (k, v) in [(x, at[0]), (y, at[1]), (z, at[2]), (d, across), (h, up), (c, level), (f, 5)] {
                        r.insert(k.into(), v);
                    }
                    let (mut scc, mut pc, mut gone) = (false, 0usize, None);
                    for (offset, line) in &text {
                        let (op, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
                        let o: Vec<&str> = rest.split(',').map(str::trim).collect();
                        let v = |k: usize| {
                            let t = o[k].trim_start_matches("lit(").trim_end_matches(')');
                            match t.strip_prefix("0x") {
                                Some(hex) => u32::from_str_radix(hex, 16).unwrap(),
                                None => t.parse().unwrap_or_else(|_| *r.get(t).unwrap_or(&0)),
                            }
                        };
                        let new = match op {
                            "s_mul_i32" => v(1).wrapping_mul(v(2)),
                            "s_add_i32" => v(1).wrapping_add(v(2)),
                            "s_or_b32" => v(1) | v(2),
                            "s_and_b32" | "v_and_b32" => v(1) & v(2),
                            "v_or3_b32" => v(1) | v(2) | v(3),
                            "s_cselect_b32" => v(if scc { 1 } else { 2 }),
                            "s_brev_b32" => v(1).reverse_bits(),
                            "v_mov_b32" | "v_readfirstlane_b32" => v(1),
                            "buffer_load_format_x" => cell(v(1)),
                            "s_cmp_le_u32" => {
                                scc = v(0) <= v(1);
                                continue;
                            }
                            "s_cmp_eq_u32" => {
                                scc = v(0) == v(1);
                                continue;
                            }
                            "s_getpc_b64" => {
                                pc = rule.from + offset + 4;
                                continue;
                            }
                            "s_add_u32" => {
                                pc += v(2) as usize;
                                continue;
                            }
                            "s_setpc_b64" => {
                                gone = Some(pc);
                                continue;
                            }
                            "s_load_dwordx4" | "s_waitcnt" | "s_addc_u32" => continue,
                            _ => panic!("{line}"),
                        };
                        r.insert(o[0].into(), new);
                    }
                    let asked = (0..8u32).any(|k| {
                        let [a, b, e] = [at[0].wrapping_add(k & 1), at[1].wrapping_add(k >> 1 & 1), at[2].wrapping_add(k >> 2)];
                        a < across && b < across && e < up && cell(((level * across + a) * across + b) * up + e) & 1 << 29 == 0
                    });
                    assert_eq!(r[out], if asked { 13 } else { 5 }, "{at:?}, the empty cell {empty}");
                    assert_eq!(gone, Some(end));
                }
            }
        }
    }

    /// Rule `k` of `Part::GatherHalf` as the decoder reads it: where each instruction is in the program, and its text.
    fn gather_text(k: usize) -> Vec<(usize, String)> {
        let rule = &by_hash::GATHER_HALF_CODE[k];
        assert!(rule.from + 4 * rule.words.len() <= rule.to);
        let bytes: Vec<u8> = rule.words.iter().copied().chain([0xBF81_0000; 4096]).flat_map(u32::to_le_bytes).collect();
        let all = crate::gfx10::decode(&bytes).unwrap();
        all.iter().filter(|i| i.offset < 4 * rule.words.len()).map(|i| (rule.from + i.offset, i.text(false).trim().to_owned())).collect()
    }

    /// What the scalar and vector instructions of `text` leave in the registers of one thread (`r`), up to the program's end.
    /// False: the group ended there.
    fn walk(text: &[(usize, String)], r: &mut std::collections::HashMap<String, u32>) -> bool {
        let mut scc = false;
        for (_, line) in text {
            let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
            let a: Vec<&str> = rest.split(", ").map(str::trim).collect();
            let v = |k: usize| a[k].parse::<u32>().unwrap_or_else(|_| *r.get(a[k]).unwrap_or_else(|| panic!("{line}: {} is not set", a[k])));
            let out = match name {
                "s_bitcmp1_b32" => {
                    scc = v(0) >> v(1) & 1 == 1;
                    continue;
                }
                "s_cbranch_scc1" if scc => return false,
                // (loads: the tile and the frame's number stand in `r`)
                "s_cbranch_scc1" | "s_waitcnt" | "buffer_load_format_x" | "s_buffer_load_dword" => continue,
                "s_lshr_b32" => v(1) >> v(2),
                "s_lshl_b32" => v(1) << v(2),
                "s_and_b32" | "v_and_b32" => v(1) & v(2),
                "s_mul_i32" => v(1).wrapping_mul(v(2)),
                "s_add_i32" | "v_add_nc_u32" => v(1).wrapping_add(v(2)),
                "v_lshl_add_u32" => (v(1) << v(2)).wrapping_add(v(3)),
                "v_lshlrev_b32" => v(2) << v(1),
                "v_add3_u32" => v(1).wrapping_add(v(2)).wrapping_add(v(3)),
                // the tile, not its place in the list
                "v_readfirstlane_b32" if a[1] == "v2" && r.contains_key("listed") => r["tile"],
                "v_readfirstlane_b32" | "v_mov_b32" => v(1),
                _ => panic!("{line}"),
            };
            if name == "v_mov_b32" {
                r.insert("listed".into(), out);
            }
            r.insert(a[0].to_owned(), out);
        }
        true
    }

    /// Of a tile's eight groups four end at once; the threads of the others take one of every two pixels, one over the other,
    /// and the other of each in the next frame. Both programs, and the place in the list of tiles is the title's.
    #[test]
    fn half_the_gathers_groups_take_every_second_pixel_in_turn() {
        // each: the frame's number, where x and y come out, what x is short of (the title adds the tile's after)
        for (k, frame, x, y) in [(0, "s79", "v3", "v1"), (3, "s95", "v23", "v1")] {
            let text = gather_text(k);
            assert!(text.iter().any(|l| l.1.starts_with(&format!("s_buffer_load_dword {frame}, ")) && l.1.ends_with("0x000028")), "{text:?}");
            for (tile, number) in [(5u32, 7u32), (0, 8), (3, 9)] {
                let place = [48 * tile, 16 * tile];
                let mut taken = std::collections::HashMap::new();
                for (group, thread) in (0..8u32).flat_map(|g| (0..32).map(move |t| (g, t))) {
                    let mut r: std::collections::HashMap<String, u32> = Default::default();
                    for (name, value) in [("s6", 8 * tile + group), ("v0", thread % 8), ("v1", thread / 8), ("v2", 100), ("tile", place[1] << 16 | place[0]), (frame, number)] {
                        r.insert(name.into(), value);
                    }
                    if k == 3 {
                        // the picture's size, from which this list's beginning comes: 100 x 52 pixels are 7 x 4 tiles
                        r.insert("v3".into(), 52);
                    }
                    let runs = walk(&text, &mut r);
                    assert_eq!(runs, group < 4, "group {group}");
                    if runs {
                        assert_eq!(r["listed"], tile + if k == 3 { 28 } else { 0 });
                        assert!(taken.insert((place[0] + r[x], r[y]), ()).is_none());
                    }
                }
                assert_eq!(taken.len(), 128);
                for (px, py) in (0..16).flat_map(|px| (0..16).map(move |py| (px + place[0], py + place[1]))) {
                    assert_eq!(taken.contains_key(&(px, py)), (px + py + number) % 2 == 0, "{px}, {py} in frame {number}");
                }
            }
        }
    }

    /// Where the pixel shows sky (depth 0) and the other of its pair does not, the other is taken; with both sky, light 0 goes to
    /// the picture the title writes it to, and the thread is done. The picture of half the size goes by columns alone.
    #[test]
    fn beside_the_sky_the_other_pixel_is_gathered() {
        for (k, own, float, base) in [(1, "v5", "v2", "s[76:77]"), (4, "v4", "v3", "s[92:93]")] {
            let text: Vec<String> = gather_text(k).into_iter().map(|l| l.1).collect();
            let at = |what: &str| text.iter().position(|l| l.starts_with(what)).unwrap_or_else(|| panic!("no {what} in {text:#?}"));
            let steps = [
                at(&format!("image_load {own}, v[0:1], s[8:15]")),
                at("v_mov_b32 v6, v0"),
                at("v_xor_b32 v7, 1, v1"),
                at("image_load v8, v[6:7], s[8:15]"),
                at(&format!("v_cmp_eq_f32 vcc_lo, 0, {own}")),
                at(&format!("v_cndmask_b32 {own}, {own}, v8, vcc_lo")),
                at("v_cndmask_b32 v1, v1, v7, vcc_lo"),
                at(&format!("v_cvt_f32_u32 {float}, v1")),
                at(&format!("s_load_dwordx8 s[8:15], {base}, 0x0001c0")),
                at(&format!("v_cmpx_eq_f32 exec_lo, 0, {own}")),
                at("s_cbranch_execz"),
                at("s_cmp_eq_u32 s1, 0"),
                at("image_store v[2:5], v[0:1], s[16:23]"),
                at("s_branch"),
                at("image_store v[2:5], v[0:1], s[8:15]"),
            ];
            assert!(steps.is_sorted(), "{text:#?}");
            // v2 to v5 are 0 at the stores: three set, the fourth the depth
            for v in ["v2", "v3", "v4", "v5"].iter().filter(|v| **v != own) {
                assert!(steps[10] < at(&format!("v_mov_b32 {v}, 0")), "{v}");
            }
        }
        for k in [2, 5] {
            assert_eq!(gather_text(k)[0].1, "v_mov_b32 v0, v0");
        }
    }

    /// Rule `k` of `Part::GridHalf` as the decoder reads it: where each instruction is in the program, and its text.
    fn grid_text(k: usize) -> Vec<(usize, String)> {
        let rule = &by_hash::GRID_HALF_CODE[k];
        assert!(rule.from + 4 * rule.words.len() <= rule.to && rule.to <= rule.len);
        // the pieces of one program jump to each other: each where it goes, the end of the program before the second
        let mut code = vec![0xBF80_0000u32; rule.len / 4];
        *code.last_mut().unwrap() = 0xBF81_0000;
        code[by_hash::GRID_HALF_CODE[1].from / 4 - 1] = 0xBF81_0000;
        for piece in by_hash::GRID_HALF_CODE.iter().filter(|r| r.fnv == rule.fnv) {
            code[piece.from / 4..][..piece.words.len()].copy_from_slice(piece.words);
        }
        let bytes: Vec<u8> = code.into_iter().flat_map(u32::to_le_bytes).collect();
        let all = crate::gfx10::decode(&bytes).unwrap();
        all.iter().filter(|i| (rule.from..rule.from + 4 * rule.words.len()).contains(&i.offset)).map(|i| (i.offset, i.text(false).trim().to_owned())).collect()
    }

    /// Of a list of any length each entry has one thread that sends its ray or one that marks it, never both or none; the next
    /// frame has them the other way round, but for the last of an odd list, whose ray goes every frame.
    #[test]
    fn of_two_listed_cells_one_has_the_ray_and_one_the_mark() {
        let first = grid_text(0);
        let thread = |count: u32, frame: u32, thread: u32| -> Option<(u32, Option<u32>)> {
            let mut r = std::collections::HashMap::from([("v0", thread), ("v1", count), ("s8", frame)]);
            let mut vcc = false;
            for (_, line) in &first {
                let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
                let a: Vec<&str> = rest.split(", ").map(str::trim).collect();
                let v = |k: usize| a[k].parse::<u32>().unwrap_or_else(|_| r[a[k]]);
                let out = match name {
                    "v_lshlrev_b32" => v(2) << v(1),
                    "s_and_b32" => v(1) & v(2),
                    "v_or_b32" => v(1) | v(2),
                    "v_xor_b32" => v(1) ^ v(2),
                    "v_cndmask_b32" => if vcc { v(2) } else { v(1) },
                    "v_cmpx_gt_u32" if a[2] == "v2" => break,
                    "v_cmpx_gt_u32" => {
                        if v(1) <= v(2) {
                            return None;
                        }
                        continue;
                    }
                    "v_cmp_le_u32" => {
                        vcc = v(1) <= v(2);
                        continue;
                    }
                    _ => continue,
                };
                r.insert(["v0", "v2", "v3", "s8"].into_iter().find(|x| *x == a[0]).unwrap(), out);
            }
            // the mark is for a lane whose other entry is in the list
            assert!(first.windows(3).any(|l| l[0].1 == "s_mov_b32 s9, exec_lo" && l[1].1 == "v_cmpx_gt_u32 exec_lo, v1, v2" && l[2].1.starts_with("s_branch")));
            Some((r["v0"], (count > r["v2"]).then_some(r["v2"])))
        };
        for count in 0..70u32 {
            let mut last = Vec::new();
            for frame in [6, 7] {
                let mut sent = vec![None; count as usize];
                for (ray, other) in (0..count.next_multiple_of(32)).filter_map(|t| thread(count, frame, t)) {
                    assert!(sent[ray as usize].replace(true).is_none());
                    if let Some(other) = other {
                        assert!(sent[other as usize].replace(false).is_none());
                    }
                }
                let sent: Vec<bool> = sent.into_iter().map(Option::unwrap).collect();
                assert_eq!(sent.iter().filter(|s| **s).count() as u32, count.div_ceil(2));
                if frame == 7 {
                    let odd = (count % 2) as usize;
                    assert!(sent.iter().zip(&last).rev().skip(odd).all(|(a, b)| a != b));
                }
                last = sent;
            }
        }
    }

    /// The jumps of the two pieces meet, the mark goes to the cell of the other entry, and a cell the title marks keeps its note.
    #[test]
    fn a_cell_without_a_ray_is_marked_and_noted() {
        let (first, mark, note) = (grid_text(0), grid_text(1), grid_text(2));
        let jump = |l: &(usize, String)| {
            let rule = by_hash::GRID_HALF_CODE[..2].iter().find(|r| (r.from..r.from + 4 * r.words.len()).contains(&l.0)).unwrap();
            let by = rule.words[(l.0 - rule.from) / 4] as u16 as i16;
            (l.0 as i64 + 4 + 4 * i64::from(by)) as usize
        };
        let there = first.iter().position(|l| l.1.starts_with("s_branch")).unwrap();
        assert_eq!(jump(&first[there]), mark[0].0);
        assert_eq!(jump(mark.last().unwrap()), first[there + 1].0);
        assert!(first[there + 1].1.starts_with("v_and_b32 v7, "), "{}", first[there + 1].1);
        let end = first.iter().find(|l| l.1.starts_with("s_cbranch_execz")).unwrap();
        assert_eq!(jump(end), mark[0].0 - 4);
        assert!(mark[mark.len() - 2].1.starts_with("s_mov_b32 exec_lo, s9"));
        for what in ["image_store v[6:9], v[9:11], s[24:31]", "buffer_store_format_xyzw v[7:10], v12, s[0:3]", "buffer_store_format_xyzw v[8:11], v13, s[0:3]", "v_mad_u32_u24 v12, v9, s17, v10", "v_mad_u32_u24 v12, v12, s18, v11", "v_mad_u32_u24 v12, v12, 3, 1", "v_add_nc_u32 v13, 1, v12", "s_load_dwordx8 s[24:31], s[6:7], 0x000160", "s_load_dwordx4 s[0:3], s[6:7], 0x0000c0"] {
            assert!(mark.iter().any(|l| l.1.starts_with(what)), "no {what} in {mark:#?}");
        }
        let words = by_hash::GRID_HALF_CODE[2].words;
        assert!(note[0].1.starts_with("v_mul_f32 v13, ") && note[0].1.ends_with("v8"), "{}", note[0].1);
        let by = f32::from_bits(words[1]);
        assert_eq!((-by).to_bits(), 0x3ca0_a0a1);
        assert_eq!((by * -0.25 * 255.0).round(), 1.0);
        assert_eq!(by_hash::GRID_HALF_CODE[1].words[6..12].iter().skip(1).step_by(2).copied().collect::<Vec<_>>(), [(-0.25f32).to_bits(), 0xfffe_03ff, 0x0fff_f800]);
    }
}

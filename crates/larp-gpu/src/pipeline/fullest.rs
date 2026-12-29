//! The title's mesh programs whose groups have as many triangles as the mesh's header says
//! (`crate::pieces::fullest`), and where each finds that header.
//!
//! Every program of the title's asks for its group's triangles with one message. For those listed the
//! number in it was followed back through the program's code on every path (branches, joins and
//! copies between registers), and is one of these and nothing else:
//! - 1, for a group the program culls whole;
//! - bits 7 to 13 of the first word of the group's 16 bytes in the header buffer, plus 1. That the
//!   group is one of the header's is followed too: the program compares its number with the header's
//!   count of groups, or takes the rest by that count.
//!
//! For some that holds only where the four top bits of the first root constant are 0. With the first
//! three the program packs copies of a one-group mesh into a group, with the fourth it takes the
//! group's number from a list the title's culling wrote: neither can be followed.
//!
//! In all of them the header's view is the raw buffer (a stride of 1) with the lowest register in the
//! table of root parameter 1. Not listed are programs with tessellation, a few whose number passes
//! through a register the walk does not follow, and any program not seen: they launch the full count.
//!
//! The list (`fullest.bin`): how many have no such condition, those, then those that have it; of each
//! the first 32 bits of its hash, in order. Made by `tools/mesh-fullest/fullest.py`, which does the
//! walk, from what the test `the_mesh_programs_as_text` writes.

use larp_shader::{ResourceType, RootType, UsedResource};

static PROGRAMS: &[u8] = include_bytes!("fullest.bin");

/// Where a mesh program finds what says its groups' triangles.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Header {
    /// The header's view: its table's root parameter and its place in the table, in bytes.
    pub(crate) table: u8,
    pub(crate) at: u32,
    /// The root parameter whose first constant's top four bits ([`TOP`]) have to be 0.
    pub(crate) zero: Option<u8>,
}

/// Where the top four bits of a constant begin.
pub(crate) const TOP: u32 = 28;

/// Whether the program whose hash begins with `hash` is listed, and with the condition.
fn listed(hash: u32) -> Option<bool> {
    let (words, _) = PROGRAMS.as_chunks::<4>();
    let (first, words) = words.split_first()?;
    let (plain, conditional) = words.split_at_checked(u32::from_le_bytes(*first) as usize)?;
    let has = |list: &[[u8; 4]]| list.binary_search_by_key(&hash, |w| u32::from_le_bytes(*w)).is_ok();
    if has(plain) { Some(false) } else { has(conditional).then_some(true) }
}

/// The header of the mesh program named by `hash` (hex), which reads `used` and takes the constants
/// of root parameters `constants`.
pub(crate) fn header(hash: &str, used: &[UsedResource], constants: impl IntoIterator<Item = u8>) -> Option<Header> {
    let conditional = listed(u32::from_str_radix(hash.get(..8)?, 16).ok()?)?;
    header_by(conditional, used, constants)
}

fn header_by(conditional: bool, used: &[UsedResource], constants: impl IntoIterator<Item = u8>) -> Option<Header> {
    const TABLE: u8 = 1;
    let view = used
        .iter()
        .filter(|u| u.kind == ResourceType::Srv && u.root == RootType::Table && u.slot == TABLE && u.stride == 1)
        .min_by_key(|u| u.lower_bound)?;
    let zero = if conditional {
        let mut slots = constants.into_iter();
        let slot = slots.next()?;
        // (The title's programs have one root parameter of constants.)
        if slots.any(|other| other != slot) {
            return None;
        }
        Some(slot)
    } else {
        None
    };
    Some(Header { table: TABLE, at: view.table_offset_dwords * 4, zero })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the mesh programs of `LARP_CHECK_CORPUS_FILE` (a `created-shaders.bin`) as text to the
    /// folder `LARP_FULLEST_OUT`, a file each by its hash, for `tools/mesh-fullest/fullest.py`.
    #[test]
    #[ignore = "a tool: needs LARP_CHECK_CORPUS_FILE and LARP_FULLEST_OUT"]
    fn the_mesh_programs_as_text() {
        use std::fmt::Write;
        let path = |name| std::path::PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("{name}")));
        let (from, to) = (path("LARP_CHECK_CORPUS_FILE"), path("LARP_FULLEST_OUT"));
        let bytes = std::fs::read(from).unwrap();
        let mut rest = bytes.strip_prefix(b"VICPSHD1").expect("a created-shaders.bin");
        let mut written = 0;
        while let Some((len, behind)) = rest.split_first_chunk::<4>() {
            let Some((container, behind)) = behind.split_at_checked(u32::from_le_bytes(*len) as usize) else { break };
            rest = behind;
            let Ok(programs) = crate::shader_cache::native_programs(container) else { continue };
            let Some(p) = programs.iter().find(|p| p.stage == larp_shader::HwStage::Ms) else { continue };
            let hash = &blake3::hash(container).to_hex()[..16];
            let mut text = String::new();
            for r in &p.layout {
                writeln!(text, "root {:?} user {} slot {}", r.root, r.user_data, r.slot).unwrap();
            }
            for u in &p.used {
                let UsedResource { kind, root, table_offset_dwords, lower_bound, stride, slot, .. } = u;
                writeln!(text, "used {kind:?} {root:?} at {table_offset_dwords} register {lower_bound} stride {stride} slot {slot}").unwrap();
            }
            for i in larp_shader::gfx10::decode(&p.code).unwrap() {
                writeln!(text, "{:06x}: {}", i.offset, i.text(p.wave64)).unwrap();
            }
            std::fs::write(to.join(format!("{hash}.txt")), text).unwrap();
            written += 1;
        }
        println!("{written} mesh programs");
        assert!(written > 0);
    }

    #[test]
    fn the_list_is_in_order_and_each_program_is_in_one_part() {
        let words: Vec<u32> = PROGRAMS.as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect();
        assert_eq!(PROGRAMS.len(), 4 * words.len());
        let (plain, copies) = words[1..].split_at(words[0] as usize);
        assert!(plain.len() > 2000 && copies.len() > 4000, "{} and {}", plain.len(), copies.len());
        for part in [plain, copies] {
            assert!(part.is_sorted_by(|a, b| a < b));
        }
        assert!(plain.iter().all(|h| copies.binary_search(h).is_err()));
        assert_eq!((listed(plain[7]), listed(copies[7])), (Some(false), Some(true)));
    }

    #[test]
    fn the_header_is_the_raw_buffer_with_the_lowest_register() {
        let view = |slot, lower_bound, at, stride| UsedResource {
            kind: ResourceType::Srv,
            root: RootType::Table,
            table_offset_dwords: at,
            lower_bound,
            stride,
            dwords: 4,
            user_data: 8 + slot,
            slot,
        };
        let used = [view(0, 26, 672, 1), view(1, 15, 0, 128), view(1, 270, 96, 1), view(1, 75, 40, 1), view(1, 7, 56, 4)];
        assert_eq!(header_by(false, &used, []), Some(Header { table: 1, at: 160, zero: None }));
        assert_eq!(header_by(true, &used, [4, 4]), Some(Header { table: 1, at: 160, zero: Some(4) }));
        // The constant is not there, or not known.
        assert_eq!(header_by(true, &used, []), None);
        assert_eq!(header_by(true, &used, [3, 4]), None);
        assert_eq!(header_by(false, &used[..2], []), None);
        assert_eq!(header("no hash", &used, [4]), None);
        assert_eq!(header("", &used, [4]), None);
    }
}

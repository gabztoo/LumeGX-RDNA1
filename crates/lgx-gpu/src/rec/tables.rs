//! The table check (`LGX_CHECK_TABLES`, for finding faults): before a draw or dispatch, the descriptors its programs
//! read as textures from their tables are looked at on the CPU. A buffer's descriptor there makes the card take the
//! buffer's address, shifted left by 8, for the texture's, and fault. Such work is named (program, place in the table,
//! the words, the heap slot that holds the same words) and skipped. Tables the card writes itself are not seen.
//!
//! Buffers are looked at too: each one a table or a root descriptor names must have memory on the card, whole. A scalar
//! load from title addresses with nothing bound loses the card. The check gives no memory: a buffer gets it where its
//! descriptor is written (`crate::mem::TitleMemory::back_buffer`), so one named here was missed there.

use std::sync::{Mutex, OnceLock};

use crate::obj::This;
use crate::pso::table::Made;

pub const CHECK_TABLES: &str = "LGX_CHECK_TABLES";
pub const NOT_A_TEXTURE: &str = "a table entry with no texture, or a buffer with no memory on the card (LGX_CHECK_TABLES)";

fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on(CHECK_TABLES))
}

/// What is wrong with `w` as a texture descriptor, if anything. Zeros are the null texture; the card's texture types
/// are 8-15 (word 3 bits 28-31), and a buffer's descriptor has 0 in bits 30-31.
fn wrong(w: &[u32; 8]) -> Option<&'static str> {
    if w[..4] == [0; 4] || w[3] >> 31 == 1 {
        return None;
    }
    Some(if w[3] >> 30 == 0 { "a buffer's descriptor" } else { "no descriptor" })
}

/// The first slots of the bound view heap that hold `w`'s first four words.
fn slots_with(w: &[u32; 8], heaps: &[usize; 2]) -> Vec<usize> {
    let Some((_, start, count)) = heaps.iter().filter_map(|&h| crate::obj::descriptor_heap::span(h as This)).find(|s| s.0 == 0) else {
        return Vec::new();
    };
    if !crate::mem::readable(start, start + 32 * u64::from(count)) {
        return Vec::new();
    }
    // SAFETY: committed, readable title memory of `count` 32-byte slots.
    let at = |k: usize| unsafe { ((start + 32 * k as u64) as *const [u32; 4]).read_volatile() };
    (0..count as usize).filter(|&k| at(k) == w[..4]).take(4).collect()
}

/// The addresses `w`, a buffer's descriptor, covers: (start, bytes). `None` for the null buffer and for anything else.
/// Word 2 counts records of the stride, but bytes where offsets are checked against it (bits 28-29 of word 3 are 3:
/// the structured views of programs the driver compiles, lgx-vk `Descriptors::in_bytes`).
pub(super) fn covers(w: &[u32; 4]) -> Option<(u64, u64)> {
    let at = u64::from(w[0]) | u64::from(w[1] & 0xFFFF) << 32;
    let stride = if w[3] >> 28 & 3 == 3 { 1 } else { u64::from(w[1] >> 16 & 0x3FFF) };
    let bytes = u64::from(w[2]) * stride.max(1);
    (at != 0 && bytes != 0 && w[3] >> 30 == 0).then_some((at, bytes))
}

/// Whether the buffers `made` reads are on the card; the first few that are not are named.
fn backed(what: &'static str, made: &Made, user: &[u32]) -> bool {
    let word = |d: u8| user.get(usize::from(d)).copied();
    let from_tables = made.buffers.iter().filter_map(|&(dword, offset)| {
        let at = u64::from(word(dword)?) + 4 * u64::from(offset);
        let w = crate::mem::peek::<4>(at)?;
        covers(&w).map(|(start, bytes)| (dword, offset, start, bytes))
    });
    // (a root descriptor is an address alone: its first page is looked at)
    let from_root = made.pointers.iter().filter(|p| p.1 == 2).filter_map(|&(dword, _)| {
        let at = u64::from(word(dword)?) | u64::from(word(dword + 1)?) << 32;
        (at != 0).then_some((dword, u32::MAX, at, 4))
    });
    let mut ok = true;
    for (dword, offset, start, bytes) in from_tables.chain(from_root) {
        let Some((gap, len)) = crate::mem::title().missing_on_card(start, bytes) else { continue };
        ok = false;
        static SAID: Mutex<Vec<([u8; 32], [u8; 32], u8, u32)>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let key = (made.names[0], made.names[1], dword, offset);
        if said.len() < 256 && !said.contains(&key) {
            said.push(key);
            let name = |k: usize| crate::pso::admit::name_of(&made.names[k]).unwrap_or_else(|| "-".into());
            tracing::warn!(what, program = %name(0), pixel = %name(1), dword, offset, buffer = format_args!("{start:#x}+{bytes:#x}"), missing = format_args!("{gap:#x}+{len:#x}"), named = crate::mem::title().named(start, bytes), page = ?crate::mem::page_state(gap), "lgx tables: a buffer has no memory on the card; skipped");
        }
    }
    ok
}

/// Whether every table texture of `made` is one and its buffers are on the card (always, with the switch off).
pub fn sound(what: &'static str, made: &Made, user: &[u32], heaps: &[usize; 2]) -> bool {
    if !on() {
        return true;
    }
    let mut ok = backed(what, made, user);
    for &(dword, offset, stored) in &made.images {
        let Some(&table) = user.get(usize::from(dword)) else { continue };
        let at = u64::from(table) + 4 * u64::from(offset);
        let words = crate::mem::peek::<8>(at);
        let why = match &words {
            Some(w) => wrong(w),
            None => Some("memory that is not there"),
        };
        let Some(why) = why else { continue };
        ok = false;
        static SAID: Mutex<Vec<([u8; 32], [u8; 32], u32)>> = Mutex::new(Vec::new());
        let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
        let key = (made.names[0], made.names[1], offset);
        if said.len() < 256 && !said.contains(&key) {
            said.push(key);
            let name = |k: usize| crate::pso::admit::name_of(&made.names[k]).unwrap_or_else(|| "-".into());
            let slots = words.as_ref().map(|w| slots_with(w, heaps)).unwrap_or_default();
            tracing::warn!(what, program = %name(0), pixel = %name(1), table = format_args!("{table:#x}"), dword, offset, stored, holds = why, words = format_args!("{:08x?}", words.unwrap_or_default()), ?slots, "lgx tables: a texture entry holds no texture; skipped");
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_covers_its_records() {
        // 0x3000 records of 64 bytes at 0x53_9640_0000
        assert_eq!(covers(&[0x9640_0000, 0x0040_0053, 0x3000, 0x1000_0FAC]), Some((0x53_9640_0000, 0xC_0000)));
        // raw: records are bytes
        assert_eq!(covers(&[0x9640_0000, 0x53, 256, 0x3000_0FAC]), Some((0x53_9640_0000, 256)));
        // 0xE1008 records of 4 bytes, counted in bytes: taken for records it reached 11 MB past its end, into pages
        // that hold no memory.
        assert_eq!(covers(&[0xF625_0000, 0x0004_0053, 0x38_4020, 0x3000_0FAC]), Some((0x53_F625_0000, 0x38_4020)));
        assert_eq!(covers(&[0; 4]), None);
        assert_eq!(covers(&[0x1234, 0x53, 256, 0x9000_0FAC]), None);
    }

    #[test]
    fn textures_nulls_and_buffers_are_told_apart() {
        assert_eq!(wrong(&[0; 8]), None);
        // a 2D texture (type 9)
        assert_eq!(wrong(&[0x1234, 0, 0, 0x9000_0FAC, 0, 0, 0, 0]), None);
        // a structured buffer at 0x53_6a29_1720, its bounds rule in bits 28-29
        assert_eq!(wrong(&[0x6A29_1720, 0x0010_0053, 64, 0x3000_0FAC, 0, 0, 0, 0]), Some("a buffer's descriptor"));
        assert_eq!(wrong(&[1, 0, 0, 0x4000_0000, 0, 0, 0, 0]), Some("no descriptor"));
    }
}

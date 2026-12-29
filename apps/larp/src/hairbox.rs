//! The sun's shadow on characters' hair with ray-traced sun shadows (`LARP_HAIR_SUN_SHADOWS=1`, off by default).
//!
//! **What the title does.** The sun's shadows are drawn by tiles of the screen. With ray-traced sun shadows at low, the
//! consoles' own setting, the hair's strands are drawn into the sun's cascades with everything else, and a tile with hair
//! goes to a program that reads them. With the setting above low the hair has a shadow map to itself, which holds nothing
//! else, and programs of its own that read that map (the rays bring what else stands in the sun). A tile goes to those only
//! inside a box the title puts round the hair, and it puts one only where the *lamps'* shadows are ray traced too. With the
//! sun's alone no tile counts as hair, and hair with the sun behind it glows through.
//!
//! **What is done.** The place that asks for the lamps' setting asks whether the hair's map is there. So the box comes and
//! goes with the map, which the title makes and lets go only while it makes its shadow textures anew: nothing here changes
//! from frame to frame. Where the title put the box before, it still does.
//!
//! **Not at low, and so not on a card without ray tracing** (which is held at low, `larp_hle` `settings`). There is no such
//! map there: the hair's programs would read the title's white stand-in, and hair in a building's shade would be lit as in
//! the sun.
//!
//! That the box hangs on the lamps' setting, and where, was found by Pipodi and VGLALALA (larp, larp-more-better);
//! PengVIn has it with ray-traced sun shadows alone. The test follows larp (<https://github.com/gamingwithhomie/larp>,
//! f3e2ea0cc) by gamingwithhomie, GPL-3.0-or-later.

use larp_game::hooks::HairBox;

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}

/// Places it in the image at `base` if `LARP_HAIR_SUN_SHADOWS=1`. Call before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !asked(std::env::var("LARP_HAIR_SUN_SHADOWS").ok().as_deref()) {
        return;
    }
    let Some(h) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.hair_box) else {
        tracing::warn!("hair in the sun: as the game has it: not known for this build (LARP_HAIR_SUN_SHADOWS)");
        return;
    };
    // SAFETY: the image is mapped at `base`, with these offsets inside it (the table is for this exact image), and no
    // title code runs yet.
    match unsafe { place(&h, base) } {
        Ok(()) => tracing::info!(
            "hair in the sun: shadowed as hair wherever its own shadow map is there, which is with ray-traced sun shadows \
             above low (LARP_HAIR_SUN_SHADOWS)"
        ),
        Err(e) => tracing::warn!("hair in the sun: as the game has it: {e} (LARP_HAIR_SUN_SHADOWS)"),
    }
}

/// # Safety
/// `h`'s block is mapped code at `base`, entered at its first byte alone, that no thread runs; its map's pointer is mapped.
unsafe fn place(h: &HairBox, base: usize) -> Result<(), String> {
    let at = base + h.block;
    // (The whole block, as the new instructions count on what stands behind them.)
    // SAFETY: mapped, by contract.
    if unsafe { std::slice::from_raw_parts(at as *const u8, h.code.len()) } != h.code {
        return Err("other code at the place".into());
    }
    let new = h.asks_for_the_map();
    // SAFETY: whole instructions for whole ones, by contract; `cl` is what the rest of the block takes.
    unsafe { larp_loader::patch(at, &h.code[..new.len()], &new) }.map_err(|e| e.to_string())
}

#[cfg(all(test, windows, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn VirtualAlloc(at: *mut c_void, len: usize, kind: u32, protect: u32) -> *mut c_void;
    }
    const RESERVE_AND_COMMIT: u32 = 0x3000;
    const READ_WRITE_EXECUTE: u32 = 0x40;
    /// The build the table has the block of.
    const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

    const CODE: usize = 0x100;
    const MAP: usize = 0x800;
    /// The three bytes, by where the block reads them.
    const LAMPS: [usize; 3] = [0x900, 0x901, 0x902];

    /// The title's block in a page of the test's, with its own bytes and map: `fn(flags) -> flags`. Never freed.
    fn page() -> (usize, HairBox) {
        let mut h = larp_game::hooks::hooks(BUILD).unwrap().hair_box.unwrap();
        // push rbp; mov rbp, rsp; sub rsp, 20h; mov [rbp-10h], ecx
        let before = [0x55, 0x48, 0x89, 0xE5, 0x48, 0x83, 0xEC, 0x20, 0x89, 0x4D, 0xF0];
        // mov eax, [rbp-10h]; xor ecx, ecx; (both ways:) and eax, not bit 28; or eax, ecx; leave; ret
        let after = [0x8B, 0x45, 0xF0, 0x31, 0xC9, 0x25, 0xFF, 0xFF, 0xFF, 0xEF, 0x09, 0xC8, 0xC9, 0xC3];
        (h.block, h.map) = (CODE + before.len(), MAP);
        // (Each instruction's address of its byte: where it lies in the block, where it ends, and which.)
        for (disp, end, byte) in [(2, 7, 0), (11, 15, 1), (17, 21, 2)] {
            let to = LAMPS[byte] as i32 - (h.block + end) as i32;
            h.code[disp..disp + 4].copy_from_slice(&to.to_le_bytes());
        }
        // SAFETY: a page of the test's own, written within it.
        let base = unsafe { VirtualAlloc(std::ptr::null_mut(), 0x1000, RESERVE_AND_COMMIT, READ_WRITE_EXECUTE) } as usize;
        assert_ne!(base, 0);
        let code = [&before[..], &h.code[..], &after[..]].concat();
        // SAFETY: as above.
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (base + CODE) as *mut u8, code.len()) };
        (base, h)
    }

    /// The hair has its box where its map is there or the lamps' shadows are ray traced, and nowhere else; its other flags
    /// stay. As the title has it, the map says nothing.
    #[test]
    fn the_box_goes_with_the_map() {
        let (base, h) = page();
        // SAFETY: the page's code and data, which no other thread uses.
        let run = |map: u64, lamps: u8, flags: u32| unsafe {
            ((base + MAP) as *mut u64).write_volatile(map);
            LAMPS.iter().for_each(|&l| ((base + l) as *mut u8).write_volatile(lamps));
            let block: extern "system" fn(u32) -> u32 = std::mem::transmute(base + CODE);
            block(flags)
        };
        let bit = |on: bool| u32::from(on) << 28;
        for placed in [false, true] {
            if placed {
                // SAFETY: as above.
                unsafe { place(&h, base) }.unwrap();
            }
            // (A pointer whose low half, or low byte, is 0 is one all the same.)
            for map in [0u64, 0x1_4000_0000, 0x7F00, u64::MAX] {
                for lamps in [0u8, 1] {
                    for flags in [0u32, 1 << 28, 0x0123_4567, u32::MAX] {
                        let on = lamps == 1 || placed && map != 0;
                        assert_eq!(run(map, lamps, flags), flags & !bit(true) | bit(on), "{placed} {map:#x} {lamps} {flags:#x}");
                    }
                }
            }
        }
        // Placed once: what stands there now is not the title's.
        // SAFETY: as above.
        assert!(unsafe { place(&h, base) }.is_err());
    }

    #[test]
    fn off_unless_asked() {
        assert!(asked(Some("1")) && asked(Some(" 1 ")));
        assert!(![None, Some(""), Some("0"), Some("on")].into_iter().any(asked));
    }
}

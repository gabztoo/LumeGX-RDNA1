//! The four calls behind `LARP_LAMP_MAPS` (`larp_gpu::lampmaps`): a lamp marked "moving" that
//! stands still is told to be an unmarked one where the title decides on its kept shadow map.
//! Nothing is written into the title's lights, so all else goes on seeing the mark.

use std::sync::OnceLock;

use larp_game::hooks::{LampMaps, SLOT_FLAGS_AT, SLOT_KEY_AT, SLOT_SIZE, SLOTS};
use larp_hle::lampmaps::{Entry, Lamp, Slots, begin, end, is_its_own, may_keep, pushed_down, room, stands_still, told};

/// The table and the image's address, once all four calls are ours.
static PLACED: OnceLock<(LampMaps, usize)> = OnceLock::new();
/// The same from the first call on: the hooks run the title's functions through it.
static TABLE: OnceLock<(LampMaps, usize)> = OnceLock::new();

/// The mark in the first word of a scene light's flags, and the bit of the second that voids it.
const MARK: u32 = 1 << 26;
const NO_MARK: u32 = 1;
/// Shadows of unmoving and of moving things, in the first word.
const UNMOVING: u32 = 0x80;
const MOVING: u32 = 0x100;
/// In a slot's flags: in use, with unmoving things, and one that shows its kept map alone.
const IN_USE: u32 = 1;
const WITH_UNMOVING: u32 = 2;
const MAP_ALONE: u32 = 0x400;
/// In a slot: the size meant for its lamp (u8), whatever size it got.
const SLOT_SIZE_CLASS_AT: usize = 0x254;
/// The state of a kept map that is new or that its lamp has left.
const TO_DRAW: u8 = 3;

fn is_marked(flags: [u32; 2]) -> bool {
    flags[0] & MARK != 0 && flags[1] & NO_MARK == 0
}

/// # Safety
/// `at` is readable, aligned memory of the title that this thread may read now.
unsafe fn read<T: Copy>(at: usize) -> T {
    unsafe { (at as *const T).read() }
}

/// # Safety
/// `light` is one of the title's scene lights.
unsafe fn lamp(m: &LampMaps, light: usize, flags: [u32; 2]) -> Lamp {
    unsafe {
        Lamp {
            key: read(light + m.light_key),
            figures: m.light_figures.map(|at| read(light + at)),
            unmoving: flags[0] & UNMOVING != 0,
            moving: flags[0] & MOVING != 0,
        }
    }
}

/// In place of the gather's question whether the lamp is marked. `light` comes from rbx.
extern "system" fn marked_in_gather(flags: u32, flags2: u32, light: usize) -> u8 {
    let flags = [flags, flags2];
    if !is_marked(flags) {
        return 0;
    }
    match PLACED.get() {
        // SAFETY: the update passes its scene light.
        Some((m, _)) => u8::from(!stands_still(&unsafe { lamp(m, light, flags) })),
        None => 1,
    }
}

/// In place of the question whether a lamp with a slot is marked, and so gets no kept map. `place`,
/// from r13, is the lamp's in the sorted list.
extern "system" fn marked_with_slot(flags: u32, flags2: u32, light: usize, place: usize) -> u8 {
    if !is_marked([flags, flags2]) {
        return 0;
    }
    match PLACED.get() {
        // SAFETY: as above; the update's own list, and its kept maps on its own thread.
        Some((m, base)) => u8::from(!unsafe { keeps(m, *base, read(light + m.light_key), place) }),
        None => 1,
    }
}

/// Whether the lamp of `key` at `place` in the sorted list may have a kept map: it has one of the
/// size meant for it, or there is room for one.
///
/// # Safety
/// `place` is one of the running update's, on its thread.
unsafe fn keeps(m: &LampMaps, base: usize, key: u64, place: usize) -> bool {
    if !told(key) {
        return false;
    }
    let (map, size): (i16, u8) = unsafe { (read(place + m.place_map), read(place + m.place_size)) };
    let (entries, sizes) = unsafe { entries(m, base) };
    may_keep(key, is_its_own(&entries, sizes, i32::from(map), key, size), room(&entries, sizes, size))
}

macro_rules! with_light {
    ($name:ident, $to:ident) => {
        /// The call with the scene light, which its caller has in rbx, as a third argument, and
        /// with r13 as a fourth.
        #[unsafe(naked)]
        extern "system" fn $name() {
            core::arch::naked_asm!("mov r8, rbx", "mov r9, r13", "jmp {to}", to = sym $to)
        }
    };
}
with_light!(gather_call, marked_in_gather);
with_light!(slot_call, marked_with_slot);

/// In place of the title's compare of a kept map's (or slot's) record with a lamp. It calls every
/// marked lamp changed without a look; one that stands still is compared through a copy without the
/// mark.
extern "system" fn changed(record: usize, light: usize) -> u8 {
    let (m, base) = TABLE.get().expect("set before the calls are replaced");
    // SAFETY: the function these calls named, with their arguments; `light` is a scene light.
    unsafe {
        let title: extern "system" fn(usize, usize) -> u8 = std::mem::transmute(base.wrapping_add(m.calls[1]));
        let flags = m.light_flags.map(|at| read(light + at));
        if PLACED.get().is_none() || !is_marked(flags) || !told(read(light + m.light_key)) {
            return title(record, light);
        }
        compared_without_mark(m, title, record, light)
    }
}

/// A scene light's place for the copy; the title reads lights with aligned loads.
#[repr(C, align(32))]
struct Copy1024([u8; 1024]);

/// # Safety
/// `light` is a scene light and `title` the title's compare.
unsafe fn compared_without_mark(m: &LampMaps, title: extern "system" fn(usize, usize) -> u8, record: usize, light: usize) -> u8 {
    let mut copy = Copy1024([0; 1024]);
    assert!(m.light_size <= copy.0.len());
    // SAFETY: the sizes above.
    unsafe { std::ptr::copy_nonoverlapping(light as *const u8, copy.0.as_mut_ptr(), m.light_size) };
    let at = m.light_flags[0];
    let flags = u32::from_le_bytes(copy.0[at..at + 4].try_into().unwrap()) & !MARK;
    copy.0[at..at + 4].copy_from_slice(&flags.to_le_bytes());
    title(record, copy.0.as_ptr() as usize)
}

/// The title's kept maps, and how many of them are large and middle ones.
///
/// # Safety
/// No update of the shadow manager runs on another thread.
unsafe fn entries(m: &LampMaps, base: usize) -> (Vec<Entry>, [u16; 2]) {
    let entries = (0..m.maps_kept).map(|i| {
        let at = base + m.maps + i * m.map_size;
        unsafe { Entry { key: read(at + m.map_key), unseen: read(at + m.map_unseen) } }
    });
    let [_, middle, large] = unsafe { read::<[u16; 3]>(base + m.sizes) };
    (entries.collect(), [large, middle])
}

/// # Safety
/// As [`entries`]; `slots` are the title's slots.
unsafe fn slots_now(m: &LampMaps, base: usize, slots: usize) -> Slots {
    let mut n = Slots::default();
    let (entries, sizes) = unsafe { entries(m, base) };
    for i in 0..SLOTS {
        let slot = slots + i * SLOT_SIZE;
        let flags: u32 = unsafe { read(slot + SLOT_FLAGS_AT) };
        if flags & IN_USE == 0 || flags & WITH_UNMOVING == 0 || flags & MAP_ALONE != 0 {
            continue;
        }
        let map: i16 = unsafe { read(slot + m.slot_map) };
        if map < 0 {
            n.without += 1;
        } else if unsafe { read::<u8>(base + m.maps + map as usize * m.map_size + m.map_state) } == TO_DRAW {
            n.changed += 1;
        } else {
            n.kept += 1;
        }
        if map >= 0 {
            let (key, size): (u64, u8) = unsafe { (read(slot + SLOT_KEY_AT), read(slot + SLOT_SIZE_CLASS_AT)) };
            n.smaller += u64::from(!told(key) && pushed_down(&entries, sizes, map as usize, size, told));
        }
    }
    n
}

/// The title's slots, set with [`PLACED`].
static SLOTS_AT: OnceLock<usize> = OnceLock::new();

/// Runs the shadow manager's `update`, with the counts before and after it.
pub fn around(update: extern "system" fn()) {
    let Some(((m, base), slots)) = PLACED.get().zip(SLOTS_AT.get()) else {
        return update();
    };
    begin();
    update();
    // SAFETY: the update runs on this thread alone, which writes what is read here.
    end(unsafe { slots_now(m, *base, *slots) });
}

/// Places the four calls in the image at `base` with `LARP_LAMP_MAPS`, if it is a build we have them
/// for; all are compared first. Call once the update's task is ours, before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let Some(wait) = larp_hle::lampmaps::wait() else {
        return;
    };
    const AS_BEFORE: &str = "as the title's, LARP_LAMP_MAPS does nothing";
    let hooks = larp_game::hooks::hooks(blake3_hex);
    let Some((m, t)) = hooks.and_then(|h| h.lamp_maps.zip(h.local_shadows)) else {
        tracing::warn!("lamps' kept shadow maps: {AS_BEFORE}: not known for this build");
        return;
    };
    // SAFETY: the image is mapped at `base`, with these offsets inside it (the table is for this
    // exact image).
    let bytes = |at: usize, len: usize| Some(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) }.to_vec());
    if !m.holds(bytes) {
        tracing::warn!("lamps' kept shadow maps: {AS_BEFORE}: other code at one of its places");
        return;
    }
    let _ = TABLE.set((m, base));
    let _ = SLOTS_AT.set(base + t.slots);
    for (site, hook) in [
        (m.marked[0], gather_call as *const () as usize),
        (m.marked[1], slot_call as *const () as usize),
        (m.changed[0], changed as *const () as usize),
        (m.changed[1], changed as *const () as usize),
    ] {
        // SAFETY: a direct call of this exact image, compared above; the hook takes what the
        // function takes; no title code runs yet.
        if let Err(e) = unsafe { larp_loader::call_site(base + site.rva, &site.bytes, hook) } {
            tracing::warn!("lamps' kept shadow maps: {AS_BEFORE}: the call at title+{:#x} not replaced: {e}", site.rva);
            return;
        }
    }
    let _ = PLACED.set((m, base));
    tracing::info!("lamps' kept shadow maps: also for lamps marked moving that stand still for {wait} updates (LARP_LAMP_MAPS)");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> LampMaps {
        let hash = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
        larp_game::hooks::hooks(hash).and_then(|h| h.lamp_maps).expect("the build's kept lamp maps")
    }

    #[repr(C, align(32))]
    struct Light([u32; 244]);

    fn light(m: &LampMaps, flags: u32) -> Light {
        let mut l = Light([0; 244]);
        for (i, at) in m.light_figures.iter().enumerate() {
            l.0[at / 4] = 100 + i as u32;
        }
        l.0[m.light_flags[0] / 4] = flags;
        l.0[m.light_key / 4] = 9;
        l
    }

    #[test]
    fn a_lamp_is_read_from_the_titles_light() {
        let m = table();
        let mut l = light(&m, MARK | UNMOVING);
        // SAFETY: a light of the title's size.
        let read = |l: &Light| unsafe { lamp(&m, l.0.as_ptr() as usize, [l.0[31], l.0[32]]) };
        let a = read(&l);
        assert_eq!((a.key, a.unmoving, a.moving), (9, true, false));
        assert_eq!(a.figures, std::array::from_fn(|i| 100 + i as u32));
        l.0[31] |= MOVING;
        assert!(read(&l).moving);
    }

    #[test]
    fn the_mark_as_the_title_reads_it() {
        assert!(is_marked([MARK, 0]) && is_marked([u32::MAX, 0xFFFF_FFFE]));
        assert!(!is_marked([MARK, 1]) && !is_marked([!MARK, 0]));
    }

    /// Stands in for the title's compare: aligned, no mark, the rest as it was.
    extern "system" fn compare(record: usize, light: usize) -> u8 {
        let l = unsafe { &*(light as *const Light) };
        assert_eq!(light % 32, 0);
        u8::from(record == 77 && l.0[31] == UNMOVING | MOVING && l.0[0] == 100 && l.0[243] == 5)
    }

    #[test]
    fn the_compare_sees_the_lamp_without_its_mark_and_the_lamp_keeps_it() {
        let m = table();
        let mut l = light(&m, MARK | UNMOVING | MOVING);
        l.0[243] = 5;
        // SAFETY: a light of the title's size.
        assert_eq!(unsafe { compared_without_mark(&m, compare, 77, l.0.as_ptr() as usize) }, 1);
        assert_eq!(l.0[31], MARK | UNMOVING | MOVING);
    }

    #[test]
    fn slots_and_kept_maps_are_read_from_the_titles_tables() {
        let mut m = table();
        // An image of kept maps, then the three counts, then the slots.
        let counts = 104 * m.map_size;
        let slots = counts + 16;
        let mut image = vec![0u64; (slots + SLOTS * SLOT_SIZE) / 8];
        let base = image.as_mut_ptr() as usize;
        (m.maps, m.sizes) = (0, counts);
        // SAFETY: inside the image, aligned.
        unsafe {
            // As the title's: 68 of the small size, 14 and 2.
            ((base + counts) as *mut [u16; 3]).write([68, 14, 2]);
            let (e, sizes) = entries(&m, base);
            assert_eq!((e.len(), sizes), (84, [2, 14]));
            ((base + m.map_size + m.map_key) as *mut u64).write(3);
            ((base + m.map_size + m.map_unseen) as *mut u16).write(4);
            let (e, _) = entries(&m, base);
            assert_eq!((e[1].key, e[1].unseen, e[0].key), (3, 4, 0));
            ((base + 5 * m.map_size + m.map_state) as *mut u8).write(TO_DRAW);
            for (i, (flags, map)) in
                [(0x7u32, -1i16), (0x7, 4), (0x7, 5), (0x5, -1), (0x6, -1), (0x403, 4)].into_iter().enumerate()
            {
                let slot = base + slots + i * SLOT_SIZE;
                ((slot + SLOT_FLAGS_AT) as *mut u32).write(flags);
                ((slot + m.slot_map) as *mut i16).write(map);
            }
            assert_eq!(slots_now(&m, base, base + slots), Slots { kept: 1, without: 1, changed: 1, smaller: 0 });
        }
    }

    /// The caller's rbx arrives as the third argument, and the first two as they were.
    #[test]
    fn the_light_comes_from_rbx_and_the_place_from_r13() {
        extern "system" fn sum(a: u32, b: u32, light: usize, place: usize) -> u8 {
            u8::from((a, b, light, place) == (3, 4, 0x55, 0x66))
        }
        with_light!(call, sum);
        /// Calls as the title does: the light in rbx, the place in r13, anything in r8 and r9.
        #[unsafe(naked)]
        extern "system" fn caller(a: u32, b: u32, light: usize) -> u8 {
            core::arch::naked_asm!(
                "push rbx", "push r13", "sub rsp, 40", "mov rbx, r8", "mov r13d, 0x66", "xor r8d, r8d", "xor r9d, r9d", "call {call}",
                "add rsp, 40", "pop r13", "pop rbx", "ret",
                call = sym call,
            )
        }
        assert_eq!((caller(3, 4, 0x55), caller(3, 4, 0x56)), (1, 0));
    }
}

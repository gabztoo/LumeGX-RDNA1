//! The places of the title's input mapper (build 1.0.2.1), and the check of every one of them
//! before the first is changed.

const PREFERRED: usize = 0x1_4000_0000;

/// A place and what is there in the build this was read in.
pub(super) struct Code {
    pub(super) rva: usize,
    pub(super) bytes: &'static [u8],
}

const fn code(va: usize, bytes: &'static [u8]) -> Code {
    Code { rva: va - PREFERRED, bytes }
}

/// `subscribe(device)`: the mapper listens to a device of the registry; nothing when it does.
pub(super) const SUBSCRIBE: Code = code(0x1_441c_9310, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80, 0xF9, 0x1F, 0x0F, 0x87]);
/// `event(mapper, event)`: a source's change, from a device to the mapper.
pub(super) const EVENT: Code = code(0x1_441c_94d0, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8D, 0x71, 0x08, 0x48]);
/// The keyboard device's update, slot 2 of its table ([`KEYBOARD_SLOT`]).
pub(super) const KEYBOARD_UPDATE: Code =
    code(0x1_4545_7890, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8, 0x29, 0x74, 0x24, 0x30, 0x48, 0x89, 0xCF]);
/// The title's allocation: `(alignment, bytes)`, and its release.
pub(super) const ALLOCATE: Code = code(0x1_44d9_c140, &[0x48, 0x89, 0xC8, 0x48, 0x89, 0xD1, 0x48, 0x89, 0xC2, 0xE9, 0x12, 0, 0, 0]);
pub(super) const RELEASE: Code = code(0x1_44d9_c130, &[0xE9, 0x1B, 0, 0, 0]);
/// `find(mask, entries, id)`: a definition of a table by its id, or null.
pub(super) const FIND: Code = code(0x1_4014_a7b0, &[0x56, 0x57, 0x85, 0xC9, 0x0F, 0x84, 0x96, 0, 0, 0]);
/// In the rebuild of one action: the call that collects its definitions, and the call that makes
/// its mappings of them, `(action, definitions)`.
pub(super) const COLLECT_CALL: Code = code(0x1_4140_5386, &[0xE8, 0x65, 0x07, 0, 0]);
pub(super) const MAKE_CALL: Code = code(0x1_4140_5391, &[0xE8, 0xDA, 0, 0, 0]);
pub(super) const MAKE: usize = 0x1_4140_5470 - PREFERRED;
/// In the input frame: the call after which the mapper is updated, and that call's target.
pub(super) const FRAME_CALL: Code = code(0x1_4223_3011, &[0xE8, 0xFA, 0xF1, 0xA4, 0xFF]);
pub(super) const FRAME_CALLED: usize = 0x1_41c8_2210 - PREFERRED;
/// The mapper's update calls the rebuild first.
const REBUILD_CALL: Code = code(0x1_441c_b8f1, &[0xE8, 0x7A, 0x99, 0x23, 0xFD]);
/// The clear of [`PROMPTS_CHANGED`], which names that byte.
const PROMPTS_CLEAR: Code = code(0x1_4223_2c80, &[0xC6, 0x05, 0xCA, 0x84, 0x94, 0x08, 0, 0xC3]);

/// The three ways to a mapping's icons, each with the mapping at +8 of what it is given.
pub(super) const ICONS_OF: [Code; 3] = [
    code(0x1_422d_9ce0, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28]),
    code(0x1_41b4_e450, &[0x56, 0x48, 0x83, 0xEC, 0x20]),
    code(0x1_422d_6f20, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40]),
];
/// `icon(source, positive, negative)`: the number of a source's icon, or -1.
pub(super) const ICON: Code = code(0x1_41b4_e7c0, &[0x41, 0x89, 0xC9, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF]);
/// `add_icon(source, positive, negative, icons)`: the same, added to a list.
pub(super) const ADD_ICON: Code = code(0x1_422d_7000, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28]);
/// `icons_of_text(this, names, length, icons, stick, flag)`: the icons of a prompt's text. With
/// `stick` 3 or 4 a whole stick's icon takes the first one's place, the right one's from
/// [`FIRST_RIGHT`]'s number on.
pub(super) const TEXT_ICONS: Code = code(0x1_41d8_7150, &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x48]);
/// In it, the comparison of the first icon's number with 21.
const FIRST_RIGHT: Code = code(0x1_41d8_722f, &[0x83, 0x3E, 0x15]);
const ICON_CALLS: [Code; 4] = [
    code(0x1_41b4_e61f, &[0xE8, 0x9C, 0x01, 0, 0]),
    code(0x1_41b4_e791, &[0xE8, 0x2A, 0, 0, 0]),
    code(0x1_422d_6fca, &[0xE8, 0x31, 0, 0, 0]),
    code(0x1_422d_6fe4, &[0xE8, 0x17, 0, 0, 0]),
];

/// The UI runtime's lookup of a class by its name (`larp_game::prompts::hook`).
const CLASS_LOOKUP: Code = code(0x1_458f_2b90, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60]);

/// The icon of each pad source from 0x3000 on, and of each half of a stick axis: the negative
/// one, then the positive one, from 0x3010 on.
const ICON_TABLE: usize = 0x1_4619_d170 - PREFERRED;
pub(super) const ICONS: [u32; 20] = [4, 7, 5, 6, 33, 31, 30, 32, 34, 35, 16, 36, 37, 25, 39, 38, 19, 18, 28, 27];
const HALF_TABLE: usize = 0x1_4619_d150 - PREFERRED;
pub(super) const HALVES: [u32; 8] = [14, 15, 12, 13, 23, 24, 21, 22];

/// Slot 2 of the keyboard device's table: a pointer to [`KEYBOARD_UPDATE`].
pub(super) const KEYBOARD_SLOT: usize = 0x1_465f_2110 - PREFERRED;

/// The mapper; its eight device slots, a byte each: 0xFF for a free one.
pub(super) const MAPPER: usize = 0x1_4ab7_7b90 - PREFERRED;
pub(super) const SLOTS: usize = 0x1_4ab7_a0e8 - PREFERRED;
pub(super) const SLOT_STRIDE: usize = 0x30;
/// The registry of 32 devices; the keyboard is device 0.
pub(super) const DEVICES: usize = 0x1_49ab_14c8 - PREFERRED;
/// The player's pad, as a device number, and whether a pad is connected (paired with a player).
pub(super) const PLAYERS_PAD: usize = 0x1_4ab7_b0e0 - PREFERRED;
pub(super) const PAD_CONNECTED: usize = 0x45C;
/// Set to 1: every action's mappings are made again at the mapper's next update.
pub(super) const REBUILD: usize = 0x1_4ab7_a318 - PREFERRED;
/// 1 in a frame whose mappings changed: the prompts on screen are filed again.
pub(super) const PROMPTS_CHANGED: usize = 0x1_4ab7_b151 - PREFERRED;
/// Pointers to the tables of mapping definitions, the first one there is.
pub(super) const TABLES: [usize; 2] = [0x1_4ab7_7cd0 - PREFERRED, 0x1_4ab7_7da0 - PREFERRED];
/// The plain definition: a button that is down while its source is, shared with other actions.
pub(super) const PLAIN_DEFINITION: u32 = 0x96D0_4DA8;
/// The hash of each action's name.
pub(super) const ACTIONS: usize = 0x1_4619_1240 - PREFERRED;
pub(super) const ACTION_COUNT: usize = 858;
const ATTACK: (usize, u32) = (0x33, 0x07CE_1E61);

/// The title's image, as the check reads it.
pub(super) trait Image {
    fn bytes(&self, rva: usize, len: usize) -> Vec<u8>;
    fn base(&self) -> usize;
}

fn words(image: &dyn Image, rva: usize, count: usize) -> Vec<u32> {
    image.bytes(rva, count * 4).chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect()
}

/// The first place that is not as it was read, by its address.
pub(super) fn differs(image: &dyn Image) -> Option<usize> {
    let codes = [
        SUBSCRIBE, EVENT, KEYBOARD_UPDATE, ALLOCATE, RELEASE, FIND, COLLECT_CALL, MAKE_CALL, FRAME_CALL, REBUILD_CALL, PROMPTS_CLEAR, ICON,
        ADD_ICON, TEXT_ICONS, FIRST_RIGHT, CLASS_LOOKUP,
    ];
    let code = codes.iter().chain(&ICONS_OF).chain(&ICON_CALLS).find(|c| image.bytes(c.rva, c.bytes.len()) != c.bytes);
    if let Some(code) = code {
        return Some(PREFERRED + code.rva);
    }
    if image.bytes(KEYBOARD_SLOT, 8) != (image.base() + KEYBOARD_UPDATE.rva).to_le_bytes() {
        return Some(PREFERRED + KEYBOARD_SLOT);
    }
    if words(image, ICON_TABLE, ICONS.len()) != ICONS {
        return Some(PREFERRED + ICON_TABLE);
    }
    if words(image, HALF_TABLE, HALVES.len()) != HALVES {
        return Some(PREFERRED + HALF_TABLE);
    }
    (words(image, ACTIONS + 4 * ATTACK.0, 1) != [ATTACK.1]).then_some(PREFERRED + ACTIONS)
}

/// The icon the title shows for a pad source counted as `flags` say (`plan::Record`).
pub(super) fn icon(source: u32, flags: u32) -> Option<u32> {
    let at = source.checked_sub(0x3000)? as usize;
    match at.checked_sub(0x10) {
        Some(axis) if axis < 4 && flags & 2 == 0 => HALVES.get(2 * axis + usize::from(flags & 1 == 0)).copied(),
        _ => ICONS.get(at).copied(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    struct Fake(BTreeMap<usize, u8>);

    impl Image for Fake {
        fn bytes(&self, rva: usize, len: usize) -> Vec<u8> {
            (rva..rva + len).map(|at| self.0.get(&at).copied().unwrap_or(0xCC)).collect()
        }
        fn base(&self) -> usize {
            0x2_0000_0000
        }
    }

    fn known() -> Fake {
        let mut image = Fake(BTreeMap::new());
        let mut put = |rva: usize, bytes: &[u8]| image.0.extend(bytes.iter().enumerate().map(|(i, &b)| (rva + i, b)));
        for c in [SUBSCRIBE, EVENT, KEYBOARD_UPDATE, ALLOCATE, RELEASE, FIND, COLLECT_CALL, MAKE_CALL, FRAME_CALL, REBUILD_CALL, PROMPTS_CLEAR, ICON, ADD_ICON, TEXT_ICONS, FIRST_RIGHT, CLASS_LOOKUP]
            .iter()
            .chain(&ICONS_OF)
            .chain(&ICON_CALLS)
        {
            put(c.rva, c.bytes);
        }
        put(KEYBOARD_SLOT, &(0x2_0000_0000 + KEYBOARD_UPDATE.rva).to_le_bytes());
        let le = |words: &[u32]| words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        put(ICON_TABLE, &le(&ICONS));
        put(HALF_TABLE, &le(&HALVES));
        put(ACTIONS + 4 * ATTACK.0, &le(&[ATTACK.1]));
        image
    }

    #[test]
    fn one_changed_byte_anywhere_is_found() {
        let image = known();
        assert_eq!(differs(&image), None);
        let places: Vec<usize> = image.0.keys().copied().collect();
        for at in places {
            let mut other = known();
            *other.0.get_mut(&at).unwrap() ^= 1;
            assert!(differs(&other).is_some(), "{at:#x}");
        }
    }

    #[test]
    fn the_calls_go_where_the_hooks_say() {
        let target = |c: &Code| (c.rva as i64 + 5 + i64::from(i32::from_le_bytes([c.bytes[1], c.bytes[2], c.bytes[3], c.bytes[4]]))) as usize;
        assert_eq!(target(&MAKE_CALL), MAKE);
        assert_eq!(target(&FRAME_CALL), FRAME_CALLED);
        assert_eq!(target(&ICON_CALLS[0]), ICON.rva);
        assert_eq!(target(&ICON_CALLS[1]), ICON.rva);
        assert_eq!(target(&ICON_CALLS[2]), ADD_ICON.rva);
        assert_eq!(target(&ICON_CALLS[3]), ADD_ICON.rva);
        let clears = PROMPTS_CLEAR.rva + 7 + 0x0894_84CA;
        assert_eq!(clears, PROMPTS_CHANGED);
    }

    #[test]
    fn a_stick_half_has_an_icon_of_its_own() {
        assert_eq!(icon(0x3006, 0), Some(30));
        assert_eq!(icon(0x3010, 1), Some(14));
        assert_eq!(icon(0x3010, 0), Some(15));
        assert_eq!(icon(0x3011, 1), Some(12));
        assert_eq!(icon(0x3010, 2), Some(19));
        assert_eq!(icon(0x3014, 0), None);
        assert_eq!(icon(0x57, 0), None);
    }
}

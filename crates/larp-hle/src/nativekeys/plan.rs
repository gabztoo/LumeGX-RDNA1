//! Which mappings of keys go beside the title's own for an action: from the pad sources the title
//! maps it to and the key file. An action fires from any of its mappings, the strongest value
//! winning, so that the keys need no order among the title's.

use super::file::{Key, KeyFile};

/// No second source in a record.
pub(crate) const NO_SOURCE: u32 = 0xF000;
const CLASS: u32 = 0xF000;
const PAD_CLASS: u32 = 0x3000;

/// A record's flags: which part of the source's value counts.
const POSITIVE: u32 = 0;
const NEGATIVE: u32 = 1;
const WHOLE: u32 = 2;
const TURNED: u32 = 3;
const PART: u32 = 3;
/// The mapping has no prompt icon.
const NO_ICON: u32 = 4;

/// A source in a mapping, as the title lays it out.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Record {
    pub(crate) source: u32,
    pub(crate) second: u32,
    pub(crate) flags: u32,
}

/// The records of one mapping: one, or a chord's.
pub(crate) type Records = Vec<Record>;

/// What is added beside entry `of` of the title's definitions of an action, or (`None`) for an
/// action it has none for: a mapping for each list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Added {
    pub(crate) of: Option<usize>,
    pub(crate) lists: Vec<Records>,
}

/// The flags of a key's record where the title's record of a pad source has `flags`: a key is 1
/// while down. `None` for a key of the half that record does not count.
fn key_flags(flags: u32, negative: bool, stands_for_pad: bool) -> Option<u32> {
    let part = match (flags & PART, negative) {
        (POSITIVE, false) => POSITIVE,
        (NEGATIVE, true) if stands_for_pad => POSITIVE,
        // A line of the action's own for a half: the key fires it.
        (NEGATIVE, false) if !stands_for_pad => POSITIVE,
        (WHOLE, false) | (TURNED, true) => WHOLE,
        (WHOLE, true) | (TURNED, false) => TURNED,
        _ => return None,
    };
    Some(part | flags & NO_ICON)
}

fn records_of(title: &[Record], keys: impl Fn(&Record) -> Option<Record>) -> Option<Records> {
    title.iter().map(keys).collect()
}

/// The mappings to add for the action `hash`, whose definitions by the title are `entries`: each
/// the lists of records of one entry.
pub(crate) fn plan(hash: u32, entries: &[Vec<Records>], file: &KeyFile) -> Vec<Added> {
    let own = file.action(hash);
    let mut added = Vec::new();
    let mut on_pad = false;
    for (at, lists) in entries.iter().enumerate() {
        let mut new: Vec<Records> = Vec::new();
        let mut add = |records: Option<Records>| {
            if let Some(records) = records
                && !new.contains(&records)
            {
                new.push(records);
            }
        };
        for title in lists {
            if title.is_empty() || title.iter().any(|r| r.source & CLASS != PAD_CLASS || r.second != NO_SOURCE) {
                continue;
            }
            on_pad = true;
            let record = |r: &Record, key: Key, stands| {
                Some(Record { source: key.source, second: NO_SOURCE, flags: key_flags(r.flags, key.negative, stands)? })
            };
            match own {
                // The key in place of each of the title's sources: a definition may read as many.
                Some(keys) => {
                    for &key in keys.iter().filter(|&&key| !KeyFile::is_look(Some(hash), 0, key)) {
                        add(records_of(title, |r| record(r, key, false)));
                    }
                }
                None => {
                    let of = |r: &Record| file.pad(r.source).iter().filter(|&&k| !KeyFile::is_look(None, r.source, k)).filter_map(|&k| record(r, k, true)).collect::<Vec<_>>();
                    if let [one] = title.as_slice() {
                        for key in of(one) {
                            add(Some(vec![key]));
                        }
                    } else {
                        // A chord: the first key of each of its buttons.
                        add(records_of(title, |r| of(r).first().copied()));
                    }
                }
            }
        }
        if !new.is_empty() {
            added.push(Added { of: Some(at), lists: new });
        }
    }
    if !on_pad
        && let Some(keys) = own.filter(|keys| !keys.is_empty())
    {
        let axis = keys.iter().any(|k| k.negative);
        let lists = keys
            .iter()
            .map(|k| {
                let flags = if k.negative { TURNED } else if axis { WHOLE } else { POSITIVE };
                vec![Record { source: k.source, second: NO_SOURCE, flags }]
            })
            .collect();
        added.push(Added { of: None, lists });
    }
    added
}

/// The keys a prompt may show for record `at` of a list of the title's: for each key cap the keys
/// that fire that side, first choice first; one cap, or an axis' two. The later records of a
/// chord with a line of its own have none: the first shows its key.
pub(crate) fn shown(hash: u32, list: &[Record], at: usize, file: &KeyFile) -> Vec<Vec<u32>> {
    let record = &list[at];
    let own = file.action(hash);
    if own.is_some() && at > 0 {
        return Vec::new();
    }
    let keys = own.map_or_else(|| file.pad_shown(record.source), Vec::as_slice);
    // A chord of the title's buttons has one key for each (`plan`).
    let most = if own.is_none() && list.len() > 1 { 1 } else { usize::MAX };
    let side = |negative: bool| {
        keys.iter()
            .filter(|k| k.negative == negative && key_flags(record.flags, k.negative, own.is_none()).is_some())
            .map(|k| k.source)
            .take(most)
            .collect::<Vec<_>>()
    };
    [side(true), side(false)].into_iter().filter(|keys| !keys.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nativekeys::file::hash;

    fn title(source: u32, flags: u32) -> Record {
        Record { source, second: NO_SOURCE, flags }
    }

    fn file(text: &str) -> KeyFile {
        let mut file = KeyFile::default();
        assert_eq!(file.read(text), Vec::<String>::new());
        file
    }

    const JUMP: u32 = 0x1111;

    fn one(source: u32, flags: u32, file: &KeyFile) -> Vec<(u32, u32)> {
        plan(JUMP, &[vec![vec![title(source, flags)]]], file)
            .into_iter()
            .flat_map(|a| a.lists)
            .map(|l| (l[0].source, l[0].flags))
            .collect()
    }

    #[test]
    fn an_action_without_a_line_takes_its_pad_buttons_keys() {
        let keys = file("PAD_RLEFT = Space, MouseMiddle");
        assert_eq!(one(0x3007, 0, &keys), [(0x20, 0), (0x1002, 0)]);
        assert_eq!(one(0x3007, 4, &keys), [(0x20, 4), (0x1002, 4)], "no icon stays so");
        assert_eq!(one(0x3006, 0, &keys), []);
    }

    #[test]
    fn a_line_of_its_own_takes_the_place_of_the_buttons_keys() {
        let keys = file("PAD_RLEFT = Space\n0x1111 = X, F");
        assert_eq!(one(0x3007, 0, &keys), [(0x58, 0), (0x46, 0)]);
        assert_eq!(one(0x3007, 0, &file("PAD_RLEFT = Space\n0x1111 = none")), []);
    }

    #[test]
    fn a_stick_and_its_halves_take_the_keys_of_their_side() {
        let keys = file("PAD_LX = -A, D");
        assert_eq!(one(0x3010, 0, &keys), [(0x44, 0)]);
        assert_eq!(one(0x3010, 1, &keys), [(0x41, 0)]);
        assert_eq!(one(0x3010, 2, &keys), [(0x41, 3), (0x44, 2)]);
        assert_eq!(one(0x3010, 3, &keys), [(0x41, 2), (0x44, 3)]);
        // With a line of its own a half has one side only.
        let own = file("PAD_LX = -A, D\n0x1111 = Num4");
        assert_eq!(one(0x3010, 1, &own), [(0x64, 0)]);
        assert_eq!(one(0x3010, 0, &own), [(0x64, 0)]);
    }

    #[test]
    fn a_chord_keeps_its_count_of_sources() {
        let entries = [vec![vec![title(0x3008, 0), title(0x300B, 0)]]];
        let pad = plan(JUMP, &entries, &file("PAD_L1 = Tab\nPAD_R1 = Q, G"));
        assert_eq!(pad, [Added { of: Some(0), lists: vec![vec![title(0x09, 0), title(0x51, 0)]] }]);
        let own = plan(JUMP, &entries, &file("PAD_L1 = Tab\n0x1111 = Z"));
        assert_eq!(own, [Added { of: Some(0), lists: vec![vec![title(0x5A, 0), title(0x5A, 0)]] }]);
        // A button without a key: no chord.
        assert_eq!(plan(JUMP, &entries, &file("PAD_L1 = Tab")), []);
    }

    #[test]
    fn each_of_the_titles_entries_gets_its_own() {
        let entries = [vec![vec![title(0x3002, 0)]], vec![vec![title(0x6000, 2)]], vec![vec![title(0x3011, 0)]]];
        let keys = file("PAD_LDOWN = Down\nPAD_LY = -W, S");
        let added = plan(JUMP, &entries, &keys);
        assert_eq!(added.iter().map(|a| a.of).collect::<Vec<_>>(), [Some(0), Some(2)]);
        assert_eq!(added[1].lists, [vec![title(0x53, 0)]]);
    }

    #[test]
    fn an_action_the_title_maps_nowhere_gets_its_line() {
        let keys = file("0x1111 = WheelDown\n0x2222 = -A, D");
        assert_eq!(plan(JUMP, &[], &keys), [Added { of: None, lists: vec![vec![title(0x1009, 0)]] }]);
        assert_eq!(plan(0x2222, &[], &keys)[0].lists, [vec![title(0x41, 3)], vec![title(0x44, 2)]]);
        assert_eq!(plan(0x3333, &[], &keys), []);
    }

    #[test]
    fn the_defaults_steer_with_a_and_d_and_drive_with_w_and_s() {
        let keys = crate::nativekeys::file::defaults();
        let sources = |name: &str, source: u32, flags: u32| {
            plan(hash(name), &[vec![vec![title(source, flags)]]], &keys)
                .into_iter()
                .flat_map(|a| a.lists)
                .map(|l| l[0].source)
                .collect::<Vec<_>>()
        };
        assert_eq!(sources("INPUT_VEH_CAR_ACCELERATE", 0x300C, 0), [0x57, 0x58]);
        assert_eq!(sources("INPUT_VEH_CAR_TURN_LR", 0x3010, 2), [0x41, 0x44]);
        assert_eq!(sources("INPUT_VEH_MOVE_UD", 0x3011, 2), [0xA0, 0xA2]);
        assert_eq!(sources("INPUT_ATTACK", 0x300C, 0), [0x1000, 0x58]);
        assert_eq!(sources("INPUT_LOOK_LR", 0x3012, 2), Vec::<u32>::new(), "the look keys push the pad's stick");
        assert_eq!(sources("INPUT_MOVE_UP_ONLY", 0x3011, 1), [0x57]);
    }

    #[test]
    fn a_look_line_of_the_players_gives_the_title_only_what_is_no_key() {
        let keys = file("PAD_RX = -Num4, Num6\nINPUT_LOOK_UD = -Num8, Num2, MouseY\nINPUT_VEH_GUN_LR = -Num4, Num6");
        let of = |name: &str, source| plan(hash(name), &[vec![vec![title(source, 2)]]], &keys).into_iter().flat_map(|a| a.lists).count();
        assert_eq!([of("INPUT_LOOK_LR", 0x3012), of("INPUT_LOOK_UD", 0x3013), of("INPUT_VEH_GUN_LR", 0x3012)], [0, 1, 2]);
        // They are shown all the same.
        assert_eq!(shown(hash("INPUT_LOOK_LR"), &[title(0x3012, 2)], 0, &keys), [[0x64], [0x66]]);
    }

    #[test]
    fn prompts_show_a_buttons_keys_and_an_axis_both_sides() {
        let keys = file("PAD_LX = -A, D\nPAD_L1 = Tab, G\n0x1111 = Z");
        assert_eq!(shown(1, &[title(0x3010, 2)], 0, &keys), [[0x41], [0x44]]);
        assert_eq!(shown(1, &[title(0x3010, 1)], 0, &keys), [[0x41]]);
        assert_eq!(shown(1, &[title(0x3008, 0)], 0, &keys), [[0x09, 0x47]]);
        let chord = [title(0x300B, 0), title(0x3008, 0)];
        assert_eq!(shown(1, &chord, 1, &keys), [[0x09]], "a chord has the first key of each button");
        assert_eq!(shown(JUMP, &chord, 0, &keys), [[0x5A]]);
        assert_eq!(shown(JUMP, &chord, 1, &keys), Vec::<Vec<u32>>::new());
    }
}

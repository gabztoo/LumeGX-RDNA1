//! Tests of a number's kind by one compare of its bits ([`super::lower::class`]) against the general
//! form and against the kinds themselves.

use std::cell::RefCell;

use super::bitcode::pred;
use super::bitcode::trace::End;
use super::lower::class::{MAGNITUDE, by_bits};
use super::{TEST_CLASS_SHORT, by_hash, path_tests, rules_for, translate};
use crate::dxbc::Container;

#[allow(clippy::duplicate_mod)]
#[path = "../../tests/page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
use page_boundary_input::boundary_container;

/// The masks the title has.
const MASKS: [u32; 4] = [0x003, 0x204, 0x207, 0x1F8];

/// The kind of `x`, as the console numbers them: signalling NaN, quiet NaN, -infinity, -normal,
/// -denormal, -0, +0, +denormal, +normal, +infinity.
fn kind(x: u32) -> u32 {
    let (negative, exponent, mantissa) = (x >> 31 != 0, x >> 23 & 0xFF, x & 0x7F_FFFF);
    let positive = match (exponent, mantissa) {
        (0xFF, 0) => 9,
        (0xFF, m) => return m >> 22,
        (0, 0) => 6,
        (0, _) => 7,
        _ => 8,
    };
    if negative { 11 - positive } else { positive }
}

fn general(x: u32, mask: u32) -> bool {
    mask >> kind(x) & 1 != 0
}

/// Every sign and exponent with mantissas at the edges, zero, both kinds of NaN and denormals among them.
pub(super) fn values() -> impl Iterator<Item = u32> {
    const MANTISSAS: [u32; 9] =
        [0, 1, 2, 0x12_3456, 0x3F_FFFF, 0x40_0000, 0x40_0001, 0x7F_FFFE, 0x7F_FFFF];
    (0..512u32).flat_map(|top| MANTISSAS.map(|m| top << 23 | m))
}

#[test]
fn the_kinds_are_numbered_as_the_console_has_them() {
    for (x, k) in [
        (0x7F80_0001, 0), (0xFFBF_FFFF, 0), (0x7FC0_0000, 1), (0xFFFF_FFFF, 1), (0xFF80_0000, 2), (0xBF80_0000, 3),
        (0x8000_0001, 4), (0x8000_0000, 5), (0, 6), (0x007F_FFFF, 7), (0x0080_0000, 8), (0x7F7F_FFFF, 8), (0x7F80_0000, 9),
    ] {
        assert_eq!(kind(x), k, "{x:#x}");
    }
}

/// One compare says what the ten kinds say, for each of the four masks.
#[test]
fn one_compare_says_what_the_ten_kinds_say() {
    for mask in MASKS {
        let (p, limit) = by_bits(mask).expect("one of the title's");
        for x in values() {
            let magnitude = x & MAGNITUDE;
            let got = match p {
                pred::EQ => magnitude == limit,
                pred::IUGT => magnitude > limit,
                pred::IUGE => magnitude >= limit,
                pred::IULT => magnitude < limit,
                p => panic!("not a compare of unsigned integers: {p}"),
            };
            assert_eq!(got, general(x, mask), "{x:#x} for {mask:#x}");
        }
    }
}

/// Any other mask, also one of the four with bits above the ten kinds, is left to the general form.
#[test]
fn other_masks_have_no_short_form() {
    for mask in (0..0x800).chain([0x1_0204, 0xFFFF_FFFF]) {
        assert_eq!(by_bits(mask).is_some(), MASKS.contains(&mask), "{mask:#x}");
    }
}

const V: u32 = 256;
const LITERAL: u32 = 255;

/// The title's instructions for a test of v0 with each of `masks`, plain, by its magnitude, negated and both:
/// bit `4 * mask + modifiers` of the result, to the address in s[2:3]. A mask of `None` is
/// v0 itself: not known when the program is translated.
fn tests_of(masks: &[Option<u32>]) -> Vec<u32> {
    let vop1 = |op: u32, dst: u32, src: u32| 0x7E00_0000 | dst << 17 | op << 9 | src;
    let mut code = vec![vop1(1, 3, 128)]; // v_mov_b32 v3, 0
    for (i, mask) in masks.iter().enumerate() {
        for (abs, neg) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            // v_cmp_class_f32 s6, v0, the mask
            let (src1, literal) = match *mask {
                Some(m @ 0..=64) => (128 + m, None),
                Some(m) => (LITERAL, Some(m)),
                None => (V, None),
            };
            code.extend([0xD488_0006 | abs << 8, V | src1 << 9 | neg << 29]);
            code.extend(literal);
            code.extend([
                0xD501_0004, // v_cndmask_b32 v4, 0, 1, s6
                128 | 129 << 9 | 6 << 18,
                0x1A << 25 | 4 << 17 | 4 << 9 | (128 + (4 * i as u32 + abs + 2 * neg)), // v_lshlrev_b32 v4, bit, v4
                0x1C << 25 | 3 << 17 | 4 << 9 | (V + 3),                                // v_or_b32 v3, v3, v4
            ]);
        }
    }
    code.extend([
        vop1(1, 1, 2),
        vop1(1, 2, 3),
        0xDC00_8000 | 0x1C << 18, // the store
        125 << 16 | 3 << 8 | 1,
        0xBF81_0000,
    ]);
    code
}

/// What the program `code` stores for each of [`values`], translated with the short form or without.
fn results(code: &[u32], short: bool) -> Vec<u32> {
    thread_local!(static STORED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) });
    let container = boundary_container(code, 16, 4 << 1, [32, 1, 1]);
    TEST_CLASS_SHORT.set(Some(short));
    let runs = path_tests::of_module(
        |m| {
            assert!(!m.calls("dx.op.isSpecialFloat.f32"));
            STORED.take();
            values()
                .map(|x| {
                    m.trace(1, 50, &|name, args| {
                        let name = name.strip_prefix("dx.op.").unwrap_or(name);
                        if name.starts_with("rawBufferStore") {
                            STORED.with_borrow_mut(|s| s.push(args[3] as u32));
                        }
                        if name.starts_with("unary.f32") {
                            // (the magnitude: the only such step here, and in the general form alone)
                            return Some(args[args.len() - 1] & u64::from(MAGNITUDE));
                        }
                        name.starts_with("threadId").then_some(u64::from(x))
                    })
                })
                .collect()
        },
        || drop(translate(&container).expect("translates")),
    );
    TEST_CLASS_SHORT.set(None);
    assert!(runs.len() == values().count() && runs.iter().all(|r| r.1 == End::Returned));
    STORED.take()
}

/// The console's instruction as it is translated, both ways, on every value with each mask and each of
/// the operand's modifiers.
#[test]
fn both_forms_give_the_consoles_answers() {
    let code = tests_of(&MASKS.map(Some));
    let (short, long) = (results(&code, true), results(&code, false));
    assert_eq!(short.len(), values().count());
    for ((x, short), long) in values().zip(short).zip(long) {
        let mut want = 0;
        for (i, mask) in MASKS.into_iter().enumerate() {
            for modifiers in 0..4u32 {
                let y = if modifiers & 1 != 0 { x & MAGNITUDE } else { x };
                let y = if modifiers & 2 != 0 { y ^ 0x8000_0000 } else { y };
                want |= u32::from(general(y, mask)) << (4 * i as u32 + modifiers);
            }
        }
        assert_eq!((short, long), (want, want), "{x:#x}");
    }
}

/// The switch changes the program with one of the four masks, and its key; one whose mask is another or
/// not known is the same byte for byte.
#[test]
fn only_the_four_masks_change_a_program() {
    let made = |masks: &[Option<u32>], short: bool| {
        let container = boundary_container(&tests_of(masks), 16, 4 << 1, [32, 1, 1]);
        TEST_CLASS_SHORT.set(Some(short));
        let r = (translate(&container).expect("translates").dxil, rules_for(&container));
        TEST_CLASS_SHORT.set(None);
        r
    };
    for mask in MASKS {
        let (short, long) = (made(&[Some(mask)], true), made(&[Some(mask)], false));
        assert_ne!(short.0, long.0, "{mask:#x}");
        assert!(short.0.len() < long.0.len(), "{mask:#x}");
        assert_ne!(short.1, long.1, "{mask:#x}: one key for both forms");
    }
    for mask in [Some(0x200), Some(0x3FF), Some(1), Some(0x1_0204), None] {
        assert_eq!(made(&[mask], true).0, made(&[mask], false).0, "{mask:x?}");
    }
}

/// `1` turns a shorter form on and `0` off, whatever is usual; anything else leaves it at that.
#[test]
fn a_switch_says_yes_or_no_or_nothing() {
    for usual in [false, true] {
        assert!(super::short_at(Some(" 1 "), usual) && !super::short_at(Some("0"), usual));
        assert!([None, Some(""), Some("yes")].iter().all(|v| super::short_at(*v, usual) == usual));
    }
}

/// The list is of the title's programs with such a test; another program keeps its key.
#[test]
fn the_list_holds_the_programs_with_a_test() {
    assert!(by_hash::class_test_listed(0xa25e_d0e3_d4d5_21ba));
    assert!(by_hash::class_test_listed(0x93cb_d0fb_e56c_13e3));
    assert!(!by_hash::class_test_listed(0));
    let plain = boundary_container(&tests_of(&[Some(0x204)]), 16, 4 << 1, [32, 1, 1]);
    assert!(!by_hash::class_test_listed(by_hash::hash(&Container::parse(&plain).expect("a container"))));
}

/// On where nothing is set, and `0` takes it back.
#[test]
fn it_is_on_without_its_switch() {
    assert!(super::short_at(None, super::CLASS_SHORT_USUAL) && !super::short_at(Some("0"), super::CLASS_SHORT_USUAL));
}

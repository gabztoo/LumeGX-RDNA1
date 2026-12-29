//! Signed bit fields by two shifts ([`super::lower::field`]) against the general form and the console's rule.

use super::lower::field::shifts;
use super::{TEST_FIELD_SHORT, path_tests, rules_for, translate};

#[allow(clippy::duplicate_mod)]
#[path = "../../tests/page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
use page_boundary_input::boundary_container;

/// The field as the console reads it: `width` bits of `x` from bit `off`, the last one repeated above; bits
/// past 31 are the sign.
fn field(x: u32, off: u32, width: u32) -> u32 {
    let mut r = 0;
    for bit in 0..32 {
        let from = if width == 0 { return 0 } else { off + bit.min(width - 1) };
        r |= (x >> from.min(31) & 1) << bit;
    }
    r
}

fn values() -> Vec<u32> {
    let mut x = 0x9E37_79B9u32;
    let mut all = vec![0, 1, 2, 0x7FFF_FFFF, 0x8000_0000, 0x8000_0001, 0xFFFF_FFFE, u32::MAX, 0x5555_5555, 0xAAAA_AAAA];
    all.extend((0..32).map(|b| 1 << b));
    all.extend((0..32).map(|b| !(1 << b)));
    all.extend((0..64).map(|_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    }));
    all
}

/// Every place and width, the scalar form's widths up to 127 too.
#[test]
fn two_shifts_read_every_field() {
    for off in 0..32 {
        for width in 0..128 {
            let Some((left, right)) = shifts(off, width) else {
                assert_eq!(width, 0);
                continue;
            };
            assert!(left < 32 && right < 32, "{off} {width}");
            for x in values() {
                let got = ((x << left) as i32 >> right) as u32;
                assert_eq!(got, field(x, off, width), "{x:#x}: {width} bits from {off}");
            }
        }
    }
    assert_eq!(shifts(32 + 5, 3), shifts(5, 3));
}

/// Fields of the input: `v_bfe_i32 v3, v0, off, width`, or the same of the group's number (s4) by
/// `s_bfe_i32`; stored to the address in s[2:3].
fn program(scalar: bool, off: u32, width: u32) -> Vec<u32> {
    let vop1 = |op: u32, dst: u32, src: u32| 0x7E00_0000 | dst << 17 | op << 9 | src;
    let mut code = if scalar {
        // s_bfe_i32 s6, s4, literal; v_mov_b32 v3, s6
        vec![0x9400_0000 | 6 << 16 | 255 << 8 | 4, width << 16 | off, vop1(1, 3, 6)]
    } else {
        vec![0xD549_0003, 256 | (128 + off) << 9 | (128 + width) << 18]
    };
    code.extend([vop1(1, 1, 2), vop1(1, 2, 3), 0xDC00_8000 | 0x1C << 18, 125 << 16 | 3 << 8 | 1, 0xBF81_0000]);
    code
}

/// What the program stores for each value, and its code's size and key.
fn results(scalar: bool, (off, width): (u32, u32), short: bool) -> (Vec<u32>, usize, [u8; 32]) {
    thread_local!(static STORED: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) });
    let container = boundary_container(&program(scalar, off, width), 16, 1 << 7 | 4 << 1, [32, 1, 1]);
    let mut size = 0;
    TEST_FIELD_SHORT.set(Some(short));
    path_tests::of_module(
        |m| {
            STORED.take();
            values()
                .into_iter()
                .map(|x| {
                    m.trace(1, 50, &|name, args| {
                        let name = name.strip_prefix("dx.op.").unwrap_or(name);
                        if name.starts_with("rawBufferStore") {
                            STORED.with_borrow_mut(|s| s.push(args[3] as u32));
                        }
                        // (The groups before this part of the dispatch, which the host adds to the group's number: none.)
                        if name.starts_with("cbufferLoad") {
                            return Some(0);
                        }
                        (name.starts_with("threadId") || name.starts_with("groupId")).then_some(u64::from(x))
                    })
                })
                .collect()
        },
        || size = translate(&container).expect("translates").dxil.len(),
    );
    let key = rules_for(&container);
    TEST_FIELD_SHORT.set(None);
    (STORED.take(), size, key)
}

/// The console's instructions as they are translated, both ways, with fields inside the word, up to its end and
/// past it, and with none.
#[test]
fn both_forms_read_the_consoles_fields() {
    for scalar in [false, true] {
        for at in [(0, 1), (0, 8), (0, 16), (5, 3), (10, 10), (16, 16), (24, 8), (20, 16), (31, 1), (31, 31), (3, 0)] {
            let (short, long) = (results(scalar, at, true), results(scalar, at, false));
            let want: Vec<u32> = values().into_iter().map(|x| field(x, at.0, at.1)).collect();
            assert_eq!(short.0, want, "scalar {scalar}, {at:?}, short");
            assert_eq!(long.0, want, "scalar {scalar}, {at:?}, general");
            assert!(short.1 <= long.1, "scalar {scalar}, {at:?}");
            assert_ne!(short.2, long.2, "scalar {scalar}, {at:?}: one key for both forms");
        }
    }
}

/// On where nothing is set, and `0` takes it back.
#[test]
fn it_is_on_without_its_switch() {
    assert!(super::short_at(None, super::FIELD_SHORT_USUAL) && !super::short_at(Some("0"), super::FIELD_SHORT_USUAL));
}

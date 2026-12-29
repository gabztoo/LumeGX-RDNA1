//! Maxima and minima with a constant other than 0 (`LARP_MAX_SHORT`, `Lower::max_min`): the host's own alone
//! against the form that puts two zeros in order, on hosts that treat zeros, NaNs and denormals in every
//! way the rules for DXIL's FMax and FMin leave open.

use std::cell::{Cell, RefCell};

use super::bitcode::trace::End;
use super::{TEST_MAX_SHORT, class_tests, path_tests, rules_for, translate};

#[allow(clippy::duplicate_mod)]
#[path = "../../tests/page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
use page_boundary_input::boundary_container;

/// Of both signs: zeros, denormals, the numbers around the constants below, the largest, infinities and NaNs.
fn values() -> impl Iterator<Item = u32> {
    class_tests::values().filter(|x| matches!(x >> 23 & 0xFF, 0 | 1 | 0x70..=0x72 | 0x7E..=0x80 | 0xFE | 0xFF))
}

const MAX: u32 = 0x10;
const MIN: u32 = 0x0F;

/// What a host's FMax (`max`) or FMin gives. Of `freedoms`, bit 0: of two zeros the second and not the first;
/// bit 1: a denormal result is flushed; bit 2: of two NaNs the second; bit 3: two zeros in the console's order.
fn host(freedoms: u32, max: bool, a: u32, b: u32) -> u32 {
    let flushed = |x: u32| if x & 0x7F80_0000 == 0 { x & 0x8000_0000 } else { x };
    let (x, y) = (f32::from_bits(flushed(a)), f32::from_bits(flushed(b)));
    let second = match (x.is_nan(), y.is_nan()) {
        (true, true) => freedoms & 4 != 0,
        (true, false) => true,
        (false, true) => false,
        _ if x == 0.0 && y == 0.0 && freedoms & 8 != 0 => (a >> 31 != 0) == max,
        _ if x == y => freedoms & 1 != 0,
        _ => (y > x) == max,
    };
    let r = if second { b } else { a };
    if freedoms & 2 != 0 { flushed(r) } else { r }
}

/// `v_max_f32` or `v_min_f32` (`op`) of the source `src0` (a literal behind it with `literal`) and v0, to the
/// address in s[2:3].
fn program(op: u32, src0: u32, literal: Option<u32>) -> Vec<u32> {
    let vop1 = |op: u32, dst: u32, src: u32| 0x7E00_0000 | dst << 17 | op << 9 | src;
    let mut code = vec![op << 25 | 3 << 17 | src0];
    code.extend(literal);
    code.extend([vop1(1, 1, 2), vop1(1, 2, 3), 0xDC00_8000 | 0x1C << 18, 125 << 16 | 3 << 8 | 1, 0xBF81_0000]);
    code
}

fn made(code: &[u32], short: bool) -> (Vec<u8>, [u8; 32]) {
    let container = boundary_container(code, 16, 4 << 1, [32, 1, 1]);
    TEST_MAX_SHORT.set(Some(short));
    let r = (translate(&container).expect("translates").dxil, rules_for(&container));
    TEST_MAX_SHORT.set(None);
    r
}

/// What the program stores for each of [`values`] on the host with `freedoms`.
fn results(code: &[u32], max: bool, freedoms: u32, short: bool) -> Vec<u32> {
    thread_local! {
        static STORED: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
        static HOST: Cell<(u32, bool)> = const { Cell::new((0, false)) };
    }
    let container = boundary_container(code, 16, 4 << 1, [32, 1, 1]);
    HOST.set((freedoms, max));
    TEST_MAX_SHORT.set(Some(short));
    let runs = path_tests::of_module(
        |m| {
            STORED.take();
            let (freedoms, max) = HOST.get();
            values()
                .map(|x| {
                    m.trace(1, 50, &|name, args| {
                        let name = name.strip_prefix("dx.op.").unwrap_or(name);
                        if name.starts_with("rawBufferStore") {
                            STORED.with_borrow_mut(|s| s.push(args[3] as u32));
                        }
                        if name.starts_with("binary.f32") {
                            return Some(u64::from(host(freedoms, max, args[0] as u32, args[1] as u32)));
                        }
                        name.starts_with("threadId").then_some(u64::from(x))
                    })
                })
                .collect()
        },
        || drop(translate(&container).expect("translates")),
    );
    TEST_MAX_SHORT.set(None);
    assert!(runs.len() == values().count() && runs.iter().all(|r| r.1 == End::Returned));
    STORED.take()
}

/// The same bits by both forms, whatever a host may do: for constants of either sign, denormals, infinities and
/// NaNs, against [`values`].
#[test]
fn a_constant_other_than_zero_needs_no_order_of_zeros() {
    for (op, max) in [(MAX, true), (MIN, false)] {
        for k in [0x3F80_0000u32, 0xBF80_0000, 0x38D1_B717, 1, 0x8000_0001, 0x007F_FFFF, 0x7F80_0000, 0xFF80_0000, 0x7FC0_0000, 0x7F80_0001] {
            let code = program(op, 255, Some(k));
            for freedoms in 0..16 {
                let (short, long) = (results(&code, max, freedoms, true), results(&code, max, freedoms, false));
                assert_eq!(short.len(), values().count());
                for ((x, short), long) in values().zip(short).zip(long) {
                    assert_eq!(short, long, "{k:#x} and {x:#x}, max {max}, host {freedoms:04b}");
                }
            }
        }
    }
}

/// For NVIDIA's and Intel's cards by name: not for AMD's, another maker's, or one that could not be read.
#[test]
fn it_is_for_the_two_makers_alone() {
    for vendor in [0x10DE, 0x8086] {
        assert!(super::max_short_for(Some(vendor)), "{vendor:04x}");
    }
    // (Windows' own software device, a graphics part of a phone, and no number at all)
    for vendor in [Some(0x1002), Some(0x1414), Some(0x5143), Some(0), None] {
        assert!(!super::max_short_for(vendor), "{vendor:x?}");
    }
}

/// The long form is what orders two zeros on a host that does not: a constant 0 keeps it, and so does a value
/// not known. A constant other than 0 gives a shorter program with a key of its own.
#[test]
fn a_zero_and_an_unknown_value_keep_the_order() {
    for (op, max) in [(MAX, true), (MIN, false)] {
        for code in [program(op, 128, None), program(op, 255, Some(0)), program(op, 255, Some(0x8000_0000)), program(op, 256, None)] {
            assert_eq!(made(&code, true).0, made(&code, false).0, "max {max}, {code:x?}");
        }
        let zeros = program(op, 128, None);
        for freedoms in 0..16 {
            let got = results(&zeros, max, freedoms, true);
            let at = |x: u32| got[values().position(|v| v == x).expect("one of them")];
            assert_eq!((at(0x8000_0000), at(0)), if max { (0, 0) } else { (0x8000_0000, 0) }, "max {max}, host {freedoms:04b}");
        }
        let one = program(op, 242, None);
        let (short, long) = (made(&one, true), made(&one, false));
        assert!(short.0.len() < long.0.len(), "max {max}");
        assert_ne!(short.1, long.1, "max {max}: one key for both forms");
    }
}

/// On where nothing is set, and `0` takes it back.
#[test]
fn it_is_on_without_its_switch() {
    assert!(super::short_at(None, super::MAX_SHORT_USUAL) && !super::short_at(Some("0"), super::MAX_SHORT_USUAL));
}

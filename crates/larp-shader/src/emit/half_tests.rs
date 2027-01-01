//! Where a 16-bit float result goes in its register: the word an SDWA instruction names, and what it leaves in the other.

use super::{path_tests, translate};

#[allow(clippy::duplicate_mod)]
#[path = "../../tests/page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
use page_boundary_input::boundary_container;

/// What `v_cvt_f16_f32 v3, v0` leaves in v3, which held `old`, for each input `xs`, with the SDWA fields `dst_sel` and `dst_unused`.
fn converted(xs: &'static [f32], old: u32, dst_sel: u32, dst_unused: u32) -> Vec<u32> {
    thread_local!(static STORED: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) });
    let vop1 = |op: u32, dst: u32, src: u32| 0x7E00_0000 | dst << 17 | op << 9 | src;
    let mut code = vec![vop1(1, 3, 255), old];
    code.extend([vop1(10, 3, 0xF9), 6 << 16 | dst_unused << 11 | dst_sel << 8]);
    // v3 stored to the address in s[2:3]
    code.extend([vop1(1, 1, 2), vop1(1, 2, 3), 0xDC00_8000 | 0x1C << 18, 125 << 16 | 3 << 8 | 1, 0xBF81_0000]);
    let container = boundary_container(&code, 16, 4 << 1, [32, 1, 1]);
    path_tests::of_module(
        |m| {
            STORED.take();
            let run = |x: &f32| {
                m.trace(1, 50, &|name, args| {
                    let name = name.strip_prefix("dx.op.").unwrap_or(name);
                    if name.starts_with("rawBufferStore") {
                        STORED.with_borrow_mut(|s| s.push(args[3] as u32));
                    }
                    name.starts_with("threadId").then_some(u64::from(x.to_bits()))
                })
            };
            xs.iter().map(run).collect()
        },
        || drop(translate(&container).expect("translates")),
    );
    STORED.take()
}

/// The word written, and the other: zero (pad), the sign of a low word above it (sext), or as it was (preserve).
#[test]
fn a_half_goes_where_its_instruction_says() {
    const X: &[f32] = &[-1.0, 1.0];
    const OLD: u32 = 0x1234_5678;
    let (word_0, word_1) = (4, 5);
    let (pad, sext, preserve) = (0, 1, 2);
    for (at, unused, want) in [
        (word_0, pad, [0x0000_BC00, 0x0000_3C00]),
        (word_0, sext, [0xFFFF_BC00, 0x0000_3C00]),
        (word_0, preserve, [0x1234_BC00, 0x1234_3C00]),
        (word_1, pad, [0xBC00_0000, 0x3C00_0000]),
        (word_1, sext, [0xBC00_0000, 0x3C00_0000]),
        (word_1, preserve, [0xBC00_5678, 0x3C00_5678]),
    ] {
        assert_eq!(converted(X, OLD, at, unused), want, "dst_sel {at}, dst_unused {unused}");
    }
}

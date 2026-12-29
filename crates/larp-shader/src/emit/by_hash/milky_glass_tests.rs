//! The scene behind milky glass made smaller and blurred ([`super::LEGACY_ZERO`]): an infinite texel drops out
//! where the title weights it by its legacy product. That is every texel of the two blurs, but only one of the four the
//! first step gathers: the others give no number on the console too.

use std::cell::RefCell;

use super::{LEGACY_ZERO, Lowering, TEST_LOWERING, lowering_of};
use crate::emit::bitcode::trace::End;
use crate::emit::{path_tests, translate};

#[allow(clippy::duplicate_mod)]
#[path = "../../../tests/page_boundaries/page_boundary_input.rs"]
mod page_boundary_input;
use page_boundary_input::boundary_container;

/// The step that makes the scene smaller, the blur across and the blur down.
const PASSES: [u64; 3] = [0x2da4_beb3_8650_9b77, 0x3d00_2bca_5106_9e01, 0xf753_697c_1c03_772b];

const V: u32 = 256;
fn vop1(op: u32, dst: u32, src: u32) -> u32 {
    0x7E00_0000 | dst << 17 | op << 9 | src
}
fn vop2(op: u32, dst: u32, src0: u32, v1: u32) -> u32 {
    op << 25 | dst << 17 | v1 << 9 | src0
}
const MOV: u32 = 1;
const RCP: u32 = 0x2A;
const CNDMASK: u32 = 1;
const ADD: u32 = 3;
const MUL_LEGACY: u32 = 7;
const AND: u32 = 0x1B;

/// What the blurs do to each of their texels, in the title's instructions, for two of them: each times 1 / (1 + itself),
/// the sum over the sum of the weights. (The first step does so with the first of its four texels only.)
/// Bit 0 of the input makes the first texel infinite (else 4), bit 1 the second (else 1).
fn two_texels() -> Vec<u32> {
    let mut code = vec![vop1(MOV, 12, 255), 0x7F80_0000]; // v12 = infinity
    for (bit, finite, texel) in [(1, 246, 5), (2, 242, 8)] {
        code.extend([
            vop2(AND, 4, 128 + bit, 0),
            0x7C00_0000 | 0xC5 << 17 | 4 << 9 | 128, // v_cmp_ne_u32 vcc, 0, v4
            vop2(CNDMASK, texel, finite, 12),        // the texel
            vop2(ADD, texel + 1, 242, texel),        // 1 + the texel
            vop1(RCP, texel + 1, V + texel + 1),     // its weight
            vop2(MUL_LEGACY, texel, V + texel, texel + 1),
        ]);
    }
    code.extend([
        vop2(ADD, 5, V + 5, 8),
        vop2(ADD, 9, V + 6, 9),
        vop1(RCP, 9, V + 9),
        vop2(MUL_LEGACY, 3, V + 5, 9),
        // the result, to the address in s[2:3]
        vop1(MOV, 1, 2),
        vop1(MOV, 2, 3),
        0xDC00_8000 | 0x1C << 18,
        125 << 16 | 3 << 8 | 1,
        0xBF81_0000,
    ]);
    code
}

/// The results of [`two_texels`] for its four inputs, translated with `lowering`.
fn results(lowering: Lowering) -> Vec<f32> {
    thread_local!(static STORED: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) });
    let container = boundary_container(&two_texels(), 16, 4 << 1, [32, 1, 1]);
    STORED.take();
    TEST_LOWERING.set(Some(lowering));
    let runs = path_tests::of_module(
        |m| {
            STORED.take();
            (0..4u64)
                .map(|x| {
                    m.trace(1, 50, &|name, args| {
                        if name.starts_with("rawBufferStore") {
                            STORED.with_borrow_mut(|s| s.push(f32::from_bits(args[3] as u32)));
                        }
                        name.starts_with("threadId").then_some(x)
                    })
                })
                .collect()
        },
        || drop(translate(&container).expect("translates")),
    );
    TEST_LOWERING.set(None);
    assert!(runs.len() == 4 && runs.iter().all(|r| r.1 == End::Returned));
    STORED.take()
}

/// By the rule each of the three passes has, an infinite texel weighted by the legacy product weighs nothing and
/// the other is the result; two of them give 0. Without the rule all three cases are no number. Finite texels give the same either way.
#[test]
fn an_infinite_texel_weighs_nothing_in_the_three_passes() {
    for pass in PASSES {
        assert!(LEGACY_ZERO.contains(&pass), "{pass:016x}");
        let lowering = lowering_of(pass);
        assert_eq!(lowering, Lowering { legacy_zero: true, ..Lowering::default() });
        let got = results(lowering);
        let blended = (4.0 * 0.2 + 1.0 * 0.5) / (0.2 + 0.5);
        assert_eq!(got.len(), 4);
        for (got, want) in got.iter().zip([blended, 1.0, 4.0, 0.0f32]) {
            assert!((got - want).abs() < 1e-5, "{pass:016x}: {got} for {want}");
        }
    }
    let plain = results(Lowering::default());
    assert_eq!(plain.len(), 4);
    assert!((plain[0] - 1.857_142_9).abs() < 1e-5 && plain[1..].iter().all(|r| r.is_nan()), "{plain:?}");
}

/// The blur's 13 taps, across and then down, over a square of texels: how many are no number after it.
fn no_numbers(texel: f32, product: fn(f32, f32) -> f32) -> usize {
    const SIDE: usize = 33;
    let mut at = vec![1.0f32; SIDE * SIDE];
    at[SIDE * (SIDE / 2) + SIDE / 2] = texel;
    for step in [1, SIDE] {
        let across = |k: usize| if step == 1 { (k % SIDE, k - k % SIDE) } else { (k / SIDE, k % SIDE) };
        at = (0..SIDE * SIDE)
            .map(|k| {
                let (place, base) = across(k);
                let (mut sum, mut weights) = (0.0, 0.0);
                for tap in -6i32..=6 {
                    let c = at[base + step * (place as i32 + tap).clamp(0, SIDE as i32 - 1) as usize];
                    let weight = 1.0 / (1.0 + c);
                    sum += product(c, weight);
                    weights += weight;
                }
                product(sum, 1.0 / weights)
            })
            .collect();
    }
    at.iter().filter(|c| c.is_nan()).count()
}

/// One infinite texel becomes a square of 13 by 13 by the plain product and none by the console's; one that is no
/// number already does so by both, so what the first step can keep from becoming one counts as well.
#[test]
fn one_bad_texel_becomes_a_square_of_thirteen() {
    let plain = |a: f32, b: f32| a * b;
    let console = |a: f32, b: f32| if a == 0.0 || b == 0.0 { 0.0 } else { a * b };
    assert_eq!(no_numbers(f32::INFINITY, plain), 169);
    assert_eq!(no_numbers(f32::INFINITY, console), 0);
    assert_eq!(no_numbers(f32::NAN, console), 169);
    assert_eq!(no_numbers(4.0, plain), 0);
}

/// The title's own three programs (`LARP_SHADER_CORPUS`, a private folder of containers) translate by the rule, to
/// something else than without it, and pass the DXIL validator, where there is one. `LARP_TEST_NEEDS_PROGRAMS=1`: no folder or no
/// validator is a failure.
#[test]
fn the_titles_three_programs_take_the_rule() {
    let needed = std::env::var("LARP_TEST_NEEDS_PROGRAMS").is_ok_and(|v| v.trim() == "1");
    let Some(dir) = std::env::var_os("LARP_SHADER_CORPUS") else {
        assert!(!needed, "LARP_SHADER_CORPUS names no folder");
        return eprintln!("LARP_SHADER_CORPUS names no folder: skipped");
    };
    for pass in PASSES {
        let file = std::path::Path::new(&dir).join(format!("{pass:016x}.bin"));
        let bytes = std::fs::read(file).expect("the program is in the folder");
        #[allow(unused_mut)]
        let mut by_rule = translate(&bytes).expect("translates");
        TEST_LOWERING.set(Some(Lowering::default()));
        let plain = translate(&bytes);
        TEST_LOWERING.set(None);
        assert_ne!(by_rule.dxil, plain.expect("translates").dxil, "{pass:016x}");
        #[cfg(windows)]
        {
            use crate::emit::validator::Validator;
            match Validator::load(Validator::default_path().as_deref()) {
                Ok(mut v) => v.validate(&mut by_rule.dxil).expect("DXIL validation"),
                Err(why) if needed => panic!("{pass:016x} not validated: {why}"),
                Err(why) => eprintln!("{pass:016x} not validated: {why}"),
            }
        }
    }
}

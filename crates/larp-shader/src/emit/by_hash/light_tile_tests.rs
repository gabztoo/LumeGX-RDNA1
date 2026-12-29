//! The light tiles' edges by the picture's true size ([`super::CODE`], ps_light_proxy_conservative): what the replaced
//! stretch computes, at every size the upscaler's settings give. The order of its loads is checked after Darner's test
//! (7ff8c26d by trustno1-coder, GPL-3.0-or-later).

use super::{code_identity, code_rules_of};
use std::collections::HashMap;

const KEY: (usize, u64) = (47232, 0xe7e7_54db_dba2_9163);

/// The render sizes of native, quality, balanced, performance and ultra performance for an output of 1080, 1440 and
/// 2160 lines (`larp-gpu`'s `dlss::render_size_at`).
const SIZES: [(u32, u32); 15] = [
    (1920, 1072), (1280, 720), (1120, 624), (960, 544), (640, 368),
    (2560, 1440), (1712, 960), (1488, 832), (1280, 720), (848, 480),
    (3840, 2160), (2560, 1440), (2224, 1248), (1920, 1088), (1280, 720),
];

/// The replaced stretch as instructions.
fn stretch() -> Vec<String> {
    let rules: Vec<_> = code_rules_of(KEY).collect();
    assert_eq!(rules.len(), 1);
    let r = rules[0];
    assert_eq!((r.from, r.to, r.every_host), (0, 4 * r.words.len(), true), "no word of the title's is left half");
    // (with an end behind it: the program goes on there)
    let code: Vec<u8> = r.words.iter().chain([&0xBF81_0000]).flat_map(|w| w.to_le_bytes()).collect();
    let mut text: Vec<String> = crate::gfx10::decode(&code).unwrap().iter().map(|i| i.text(true)).collect();
    assert_eq!(text.pop().as_deref(), Some("s_endpgm"));
    text
}

/// A tile's edges (left, right, top, bottom) as parts of the picture, computed instruction by instruction.
fn edges(text: &[String], tile: (u32, u32), size: (u32, u32)) -> [f32; 4] {
    // The place of the tile's pixel, and nothing else.
    let mut regs: HashMap<String, u32> =
        [("v2", tile.0), ("v3", tile.1)].map(|(r, at)| (r.to_owned(), (at as f32 + 0.5).to_bits())).into();
    for line in text {
        let (clamp, body) = line.strip_suffix(" clamp").map_or((false, line.as_str()), |l| (true, l));
        let Some((name, ops)) = body.split_once(' ') else { continue };
        let ops: Vec<&str> = ops.split(", ").collect();
        if line == "s_buffer_load_dwordx2 s[44:45], s[16:19], 0x000044" {
            regs.insert("s44".to_owned(), (size.0 as f32).to_bits());
            regs.insert("s45".to_owned(), (size.1 as f32).to_bits());
            continue;
        }
        let bits = |k: usize| -> u32 {
            let op = ops[k];
            match op.strip_prefix("lit(0x").and_then(|l| l.strip_suffix(')')) {
                Some(hex) => u32::from_str_radix(hex, 16).unwrap(),
                None => op.parse::<f32>().map_or_else(|_| *regs.get(op).unwrap_or_else(|| panic!("{line}: {op}")), f32::to_bits),
            }
        };
        let f = |k: usize| f32::from_bits(bits(k));
        let r = match name {
            "v_mov_b32" => bits(1),
            "v_cvt_u32_f32" => f(1) as u32,
            // The number of depth slices, which is no edge's: only its register is taken away.
            "v_cvt_f32_u32" if ops[1] == "s26" => 0x7FC0_0000,
            "v_cvt_f32_u32" => (bits(1) as f32).to_bits(),
            "v_add_f32" => (f(1) + f(2)).to_bits(),
            "v_rcp_iflag_f32" => (1.0 / f(1)).to_bits(),
            "v_mul_legacy_f32" => (f(1) * f(2)).to_bits(),
            // What memory gives: a register read after it has no value here.
            _ => {
                let gone = ops[0].strip_prefix("v[").and_then(|l| l.strip_suffix(']')?.split_once(':'));
                match gone {
                    Some((a, b)) => (a.parse::<u32>().unwrap()..=b.parse().unwrap()).for_each(|n| {
                        regs.remove(&format!("v{n}"));
                    }),
                    None => {
                        regs.remove(ops[0]);
                    }
                }
                continue;
            }
        };
        let r = if clamp { f32::from_bits(r).clamp(0.0, 1.0).to_bits() } else { r };
        regs.insert(ops[0].to_owned(), r);
    }
    ["v44", "v42", "v43", "v41"].map(|r| f32::from_bits(regs[r]))
}

/// The view's size is read while its buffer is still named, and a tile's four edges are made of it.
#[test]
fn the_views_size_is_read_before_its_buffers_name_goes() {
    let text = stretch();
    let at = |what: &str| text.iter().position(|t| t == what).unwrap_or_else(|| panic!("no {what} in {text:#?}"));
    let size = at("s_buffer_load_dwordx2 s[44:45], s[16:19], 0x000044");
    assert!(at("s_load_dwordx4 s[16:19], s[48:49], 0x000060") < size);
    assert!(size < at("s_buffer_load_dwordx4 s[16:19], s[16:19], 0x00001c"));
    let loaded = text.iter().rposition(|t| t == "s_waitcnt lgkmcnt(0)").unwrap();
    assert!(size < loaded && loaded < at("v_rcp_iflag_f32 v7, s44") && loaded < at("v_rcp_iflag_f32 v2, s45"));
    assert!(!text.iter().any(|t| t.ends_with(", s24") || t.ends_with(", s25")), "the count of tiles is no edge's");
}

/// The tiles, by number, whose span holds the place `at`.
fn holding(spans: &[(f64, f64)], at: f64) -> Vec<usize> {
    (0..spans.len()).filter(|&k| spans[k].0 <= at && at < spans[k].1).collect()
}

/// A light as small as a pixel, on every column and every row of each size: the tile it is drawn in finds it, and no
/// other tile takes it for its own. By the count of tiles, as the title had it, tiles miss lights in a strip of about
/// half a tile wherever a side is no multiple of 32, and nowhere else.
#[test]
fn a_light_is_in_the_tile_it_is_drawn_in_and_in_no_other() {
    let text = stretch();
    let mut hit = 0;
    for size in SIZES {
        let mut by_count_misses = false;
        for (axis, side) in [size.0, size.1].into_iter().enumerate() {
            let tiles = side.div_ceil(32);
            let ours: Vec<(f64, f64)> = (0..tiles)
                .map(|k| {
                    let e = edges(&text, if axis == 0 { (k, 0) } else { (0, k) }, size);
                    (f64::from(e[2 * axis]), f64::from(e[2 * axis + 1]))
                })
                .collect();
            let end = ours[ours.len() - 1].1;
            assert!(ours[0].0 == 0.0 && end <= 1.0 && end > 1.0 - 1e-6, "{size:?}: from edge to edge");
            let n = f64::from(tiles);
            let by_count: Vec<(f64, f64)> = (0..tiles).map(|k| (f64::from(k) / n, f64::from(k + 1) / n)).collect();
            let mut missed = vec![0; tiles as usize];
            for pixel in 0..side {
                let at = (f64::from(pixel) + 0.5) / f64::from(side);
                // The outline is placed by the true size: the light is drawn into this tile.
                let drawn = (pixel / 32) as usize;
                assert_eq!(holding(&ours, at), [drawn], "{size:?}, axis {axis}, pixel {pixel}");
                if holding(&by_count, at) != [drawn] {
                    missed[drawn] += 1;
                }
            }
            let worst = *missed.iter().max().unwrap();
            if side % 32 == 0 {
                assert_eq!(worst, 0, "{size:?}, axis {axis}");
            } else {
                assert!((14..=16).contains(&worst), "{size:?}, axis {axis}: {worst} of 32 pixels");
                by_count_misses = true;
            }
        }
        hit += u32::from(by_count_misses);
    }
    assert_eq!(hit, 11, "of the fifteen settings");
}

/// The title's own program (`LARP_SHADER_CORPUS`, a private folder of containers) is the one the rule is for, and its
/// translation passes the DXIL validator, where there is one. `LARP_TEST_NEEDS_PROGRAMS=1`: no folder or no validator
/// is a failure.
#[test]
fn the_rule_is_the_titles_programs() {
    let needed = std::env::var("LARP_TEST_NEEDS_PROGRAMS").is_ok_and(|v| v.trim() == "1");
    let Some(dir) = std::env::var_os("LARP_SHADER_CORPUS") else {
        assert!(!needed, "LARP_SHADER_CORPUS names no folder");
        return eprintln!("LARP_SHADER_CORPUS names no folder: skipped");
    };
    let bytes = std::fs::read(std::path::Path::new(&dir).join("5ad3a82b1c3cc63a.bin")).expect("the program is in the folder");
    assert_eq!(code_identity(&bytes), Some(KEY));
    #[allow(unused_mut)]
    let mut made = crate::emit::translate(&bytes).expect("translates");
    #[cfg(windows)]
    {
        use crate::emit::validator::Validator;
        match Validator::load(Validator::default_path().as_deref()) {
            Ok(mut v) => v.validate(&mut made.dxil).expect("DXIL validation"),
            Err(why) if needed => panic!("not validated: {why}"),
            Err(why) => eprintln!("not validated: {why}"),
        }
    }
    assert!(!made.dxil.is_empty());
}

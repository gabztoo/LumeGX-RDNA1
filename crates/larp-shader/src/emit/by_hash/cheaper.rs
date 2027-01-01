//! The cheaper forms of the title's own light ([`GATHER_HALF_CODE`], [`FOG_STEPS`], [`NEAR_RAYS_CODE`]) as code alone, for a
//! translator that is not this one. What this translator adds in its lowering stands behind the program's end here, and a
//! jump leads there and back.

use super::{FOG_STEPS, GATHER_HALF_CODE, NEAR_RAYS_CODE, code_key, put};

/// Which of them, each as its switch here says: `LARP_GATHER_HALF`, `LARP_FOG_STEPS` and `LARP_NEAR_RAYS`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cheaper {
    pub gather_half: bool,
    pub fog_steps: u32,
    pub near_rays: bool,
}

/// `s_branch` at byte `at` to byte `to`.
fn jump(at: usize, to: usize) -> u32 {
    let by = (to as i64 - at as i64 - 4) / 4;
    0xBF82_0000 | u32::from(i16::try_from(by).expect("a jump of 32K words") as u16)
}

/// The two words at `at` become a jump to `words` behind the end of `code` and back.
fn detour(code: &mut Vec<u8>, at: usize, words: &[u32]) {
    let there = code.len();
    let back = there + 4 * words.len();
    code[at..at + 4].copy_from_slice(&jump(at, there).to_le_bytes());
    code[at + 4..at + 8].copy_from_slice(&0xBF80_0000u32.to_le_bytes());
    for w in words.iter().copied().chain([jump(back, at + 8)]) {
        code.extend(w.to_le_bytes());
    }
}

/// Where a program stores the light of the pixel in v0 and v1: `image_store` to a picture of two dimensions, its address in
/// registers one after the other.
fn stores_of_the_pixel(code: &[u8]) -> Vec<(usize, [u32; 2])> {
    let word = |at: usize| u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
    let all = crate::gfx10::decode(code).unwrap_or_default();
    let stores = all.iter().filter(|i| i.text(false).trim().starts_with("image_store ")).map(|i| (i.offset, [word(i.offset), word(i.offset + 4)]));
    stores.filter(|(_, w)| w[0] >> 1 & 3 == 0 && w[1] & 0xff == 0).collect()
}

/// `code` (a program's GFX10 code as stored) in its cheaper form; false where none that is asked for is for it.
pub fn cheaper_light(code: &mut Vec<u8>, how: Cheaper) -> bool {
    let near = NEAR_RAYS_CODE.iter().filter(|_| how.near_rays);
    let rules = || GATHER_HALF_CODE.iter().filter(|_| how.gather_half).chain(near.clone());
    let march = || FOG_STEPS.iter().filter(|_| how.fog_steps != 0);
    if rules().all(|r| r.len != code.len()) && march().all(|e| e.len != code.len()) {
        return false;
    }
    let key = (code.len(), code_key(code));
    if let Some(e) = march().find(|e| (e.len, e.fnv) == key) {
        // The title's step, 0.1 at least, then longer by the share of the distance.
        let words = [e.title(), e.longer(how.fog_steps)].concat();
        detour(code, e.at, &words);
        return true;
    }
    let mut any = false;
    for rule in rules().filter(|r| (r.len, r.fnv) == key) {
        put(rule, code);
        any = true;
    }
    if GATHER_HALF_CODE.iter().any(|r| (r.len, r.fnv) == key) {
        // v_xor_b32 v1, 1, v1: the other of the pair, and back.
        const OTHER: u32 = 0x1D << 25 | 1 << 17 | 1 << 9 | 129;
        for (at, [a, b]) in stores_of_the_pixel(code) {
            detour(code, at, &[a, b, OTHER, a, b, OTHER]);
        }
    }
    any
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(code: &[u8], from: usize) -> Vec<(usize, String)> {
        let all = crate::gfx10::decode(code).unwrap();
        all.iter().filter(|i| i.offset >= from).map(|i| (i.offset, i.text(false).trim().to_owned())).collect()
    }

    fn there(code: &[u8], at: usize) -> usize {
        let w = u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
        assert_eq!(w >> 16, 0xBF82);
        (at as i64 + 4 + 4 * i64::from(w as u16 as i16)) as usize
    }

    /// The title's step comes first, so a step is never shorter than its 0.1, and the march goes on behind it.
    #[test]
    fn a_longer_step_goes_out_and_comes_back() {
        for e in FOG_STEPS {
            let mut code: Vec<u8> = std::iter::repeat_n(0xBF80_0000u32.to_le_bytes(), e.len / 4).flatten().collect();
            detour(&mut code, e.at, &[e.title(), e.longer(20)].concat());
            assert_eq!(there(&code, e.at), e.len);
            let text = texts(&code, e.len);
            assert!(text[0].1.starts_with("v_max_f32") && text[1].1.starts_with("v_fmamk_f32"), "{text:?}");
            assert_eq!(there(&code, text[2].0), e.at + 8);
        }
    }

    /// Each store of the pixel in v0 and v1 is made for the other of its pair too, and v1 is as it was.
    #[test]
    fn a_store_is_made_for_both_of_a_pair() {
        // image_store v[2:5], v[0:1], s[16:23]; image_store v[2:5], v[6:7], s[16:23]; s_endpgm
        let words = [0xF020_1F08, 0x0004_0200, 0xF020_1F08, 0x0004_0206, 0xBF81_0000];
        let mut code: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let found = stores_of_the_pixel(&code);
        assert_eq!(found, [(0, [words[0], words[1]])]);
        detour(&mut code, 0, &[words[0], words[1], 0x3A02_0281, words[0], words[1], 0x3A02_0281]);
        assert_eq!(there(&code, 0), 20);
        let text: Vec<String> = texts(&code, 20).into_iter().map(|t| t.1).collect();
        assert!(text[0].starts_with("image_store v[2:5], v[0:1]") && text[0] == text[2], "{text:?}");
        assert!(text[1].starts_with("v_xor_b32 v1, 1, v1") && text[1] == text[3], "{text:?}");
        assert_eq!(there(&code, 20 + 24), 8);
        assert_eq!(0x1D << 25 | 1 << 17 | 1 << 9 | 129u32, 0x3A02_0281);
    }

    /// In the title's own programs, where this PC has them: each rule stands for the title's compare of what is left of a ray's
    /// length with 0, and the jump behind it goes to where the lanes come back.
    #[test]
    fn a_ray_ends_where_the_title_ends_one_with_no_length_left() {
        let Some(cache) = std::env::var("LOCALAPPDATA").ok().and_then(|p| std::fs::read(std::path::Path::new(&p).join(r"larp\cache\pipelines\created-shaders.bin")).ok()) else { return };
        let mut rest = cache.strip_prefix(b"VICPSHD1").unwrap();
        let mut seen = std::collections::HashSet::new();
        while let Some((n, tail)) = rest.split_first_chunk::<4>() {
            let Some((c, next)) = tail.split_at_checked(u32::from_le_bytes(*n) as usize) else { break };
            rest = next;
            let Ok(c) = crate::Container::parse(c) else { continue };
            for p in c.parts.iter().filter_map(|p| crate::native::native_programs(p.data).ok()).flatten() {
                let title = p.patched_code();
                if !NEAR_RAYS_CODE.iter().any(|r| r.len == title.len()) {
                    continue;
                }
                let key = (title.len(), code_key(&title));
                let word = |code: &[u8], at: usize| u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
                let rules: Vec<_> = NEAR_RAYS_CODE.iter().filter(|r| (r.len, r.fnv) == key).collect();
                for r in &rules {
                    // v_cmpx_lt_f32 exec_lo, 0, vN; s_cbranch_execz; there s_mov_b32 exec_lo, sN
                    assert_eq!(word(&title, r.from) & 0xFFFE_01FF, 0x7C22_0080, "{:x}", r.from);
                    let jump = word(&title, r.to);
                    assert_eq!(jump >> 16, 0xBF88);
                    let back = word(&title, r.to + 4 + 4 * (jump & 0xFFFF) as usize);
                    assert!(back & 0xFFFF_FF00 == 0xBEFE_0300 && back & 0xFF < 106, "{back:x}");
                    seen.insert(r.from);
                }
                let mut code = title.clone();
                assert_eq!(cheaper_light(&mut code, Cheaper { near_rays: true, ..Default::default() }), !rules.is_empty());
                assert_eq!(code.chunks(4).zip(title.chunks(4)).filter(|(a, b)| a != b).count(), rules.len());
            }
        }
        println!("{} of {} walks found", seen.len(), NEAR_RAYS_CODE.len());
    }

    #[test]
    fn other_programs_stay_as_they_are() {
        let all = Cheaper { gather_half: true, fog_steps: 20, near_rays: true };
        for len in [64, FOG_STEPS[0].len, GATHER_HALF_CODE[0].len, NEAR_RAYS_CODE[0].len] {
            let mut code = vec![0u8; len];
            assert!(!cheaper_light(&mut code, all) && code == vec![0u8; len]);
        }
    }
}

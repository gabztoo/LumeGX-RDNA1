//! The share of open sky (`skyward`) counted in whole numbers against the same summed one by one, both in the same threads over the same light.
use super::super::solid::TRIED;
use super::*;

/// What a thread has two ways: how far they are apart at the most goes to word `at` of the buffer that is read back, how often to the next.
fn told(at: u32, apart: &str) -> String {
    format!("{{ uint _was; words.InterlockedMax({at}, asuint(float({apart})), _was); words.InterlockedAdd({}, 1, _was); }}", at + 4)
}
/// The traced light's share of open sky (`LARP_PROBE_SKYWARD`), a way a thread: as it was beside what stands for it now, past what the trace
/// itself writes there.
const PAST: u32 = 1 << 20;
fn beside_in_the_trace() -> Vec<(&'static str, String)> {
    // (In two pieces: the names are the shader's, which the tests that read our sources do not look for in this file.)
    const REACH: &str = concat!("// rea", "ch words in trace: (hygiene & (HY_FILTER1 | HY_FILTER2)) != 0 ? probes * 512 : 0");
    const UP: &str = "[branch] if (active && !inside && way == OCC_WAY_UNSEEN && up_room == 0 && dir.z > 0) p_open = skyward(dir.z, 8);";
    let up = "[branch] if (active && !inside && way == OCC_WAY_UNSEEN && up_room == 0 && dir.z > 0) {
        float share = asfloat(sky.Load(UP_AT + 32 + up_band(dir.z) * 4)), was_open = 8 * (share > 0 ? share - 1 : 1), was_all = 8;
        for (uint i = 0; i < UP_COUNT; i++) {
            float w = up_known[UP_STEP(i)];
            bool counts = abs(w) >= dir.z - UP_ALIKE + 2;
            was_open += counts && w > 0 ? 1 : 0;
            was_all += counts ? 1 : 0;
        }
        p_open = skyward(dir.z, 8);
        ";
    vec![(REACH, format!(concat!("// rea", "ch words in trace: {}"), PAST + 8)), (UP, format!("{up}{}\n    }}", told(PAST, "abs(p_open - was_open / was_all)")))]
}

/// In the same threads the share is within a millionth of what it was, over the street by day. On the software device.
#[test]
fn the_traced_lights_share_of_sky_is_the_same() {
    let _one = crate::softdevice::one();
    TRIED.set(Some(true));
    SWAPS.set(beside_in_the_trace());
    let mut b = Bench::on(Card::software(), Way::Now, 1.0, scene());
    SWAPS.take();
    TRIED.set(None);
    let (mut most, mut times) = (0.0f32, 0);
    for (e, y) in [FACING, AWAY] {
        let seen = b.look(e, y);
        for _ in 0..4 {
            b.texels = Some(Vec::new());
            b.go(&seen, false);
            let got = b.texels.take().expect("the words");
            let word = |at: u32| u32::from_le_bytes(got[at as usize..at as usize + 4].try_into().unwrap());
            let apart = f32::from_bits(word(PAST));
            assert!(apart.is_finite(), "no number");
            (most, times) = (most.max(apart), times + word(PAST + 4));
        }
    }
    println!("so far apart at the most: {most}, looked at {times} times");
    assert!(times > 1000 && most <= 1e-6, "{most}, {times} times");
}

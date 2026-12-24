//! The simple light held steady (`LARP_SIMPLE_STEADY=1`, off; `screenprobes_steady.hlsli`): surfaces too far for the air kept
//! about the camera take the level of the place it stands in, not of what it looks at, and by night light far over what
//! such places have is brought nearer to them, for each surface by itself, so that it is the same from every view. By full
//! day, and in rooms while there is daylight, the picture is as without it. `LARP_SIMPLE_STEADY_LOG=1` says the levels, with or without it.

use super::super::*;

fn asked(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim() == "1")
}
pub(in crate::screenprobes) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked(std::env::var("LARP_SIMPLE_STEADY").ok().as_deref()))
}
pub(in crate::screenprobes) fn log() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| asked(std::env::var("LARP_SIMPLE_STEADY_LOG").ok().as_deref()))
}

/// What stands before the pass's text and between it and the simple light's own; nothing where neither is asked for.
pub(super) fn text(on: bool, log: bool) -> [String; 2] {
    if !on && !log {
        return Default::default();
    }
    let define = |on: bool, name: &str| if on { format!("#define {name} 1\r\n") } else { String::new() };
    [define(on, "SIMPLE_STEADY") + &define(log, "SIMPLE_LEVELS"), format!("\r\n{}", include_str!("../../screenprobes_steady.hlsli"))]
}

/// The program of the place's level, a group once a frame before the probes; none where it is not wanted or was not made.
pub(in crate::screenprobes) fn pipe(device: &ID3D12Device, pass: &Pass) -> Option<&'static ID3D12PipelineState> {
    if !(on() || log()) {
        return None;
    }
    static PIPE: OnceLock<Option<ID3D12PipelineState>> = OnceLock::new();
    PIPE.get_or_init(|| {
        crate::ours::codes(&super::source(), &[windows::core::s!("simple_level")], windows::core::s!("cs_5_1"))
            .and_then(|c| crate::pipeline::ours_compute(device, &pass.root, &pass.root_bytes, &c[0]))
            .inspect(|_| tracing::info!(on = on(), log = log(), "screen probes: the simple light held steady (LARP_SIMPLE_STEADY)"))
            .map_err(|e| tracing::error!("screen probes: the place's level could not be made ({e}); far surfaces take the level of what is on screen"))
            .ok()
    })
    .as_ref()
}

/// The counts and the surfaces (the shader's `LEVELS_AT`), and where the place's light is.
pub(in crate::screenprobes) const AT: u64 = 4096;
const SURFACES: usize = 1024;
const SURFACE_WORDS: usize = 14;
/// What is copied back: from the kept levels (the shader's `KEPT_STATE`) to the end of the surfaces.
const FROM: u64 = 2048;
const BYTES: u64 = AT - FROM + 1024 + (SURFACES * SURFACE_WORDS) as u64 * 4;
const _: () = assert!(FROM + BYTES <= 256 + 64 * 64 * 16);

/// Traces from one read-back to the next, and copies on their way.
const EVERY: u64 = 150;
const COPIES: u64 = 2;

/// After the probes, with the log: every some seconds the counts copied back, and the copy before said.
pub(in crate::screenprobes) fn after(list: &HostList, device: &ID3D12Device, pass: &Pass, list7: &ID3D12GraphicsCommandList7) {
    static FRAME: AtomicU64 = AtomicU64::new(0);
    let frame = FRAME.fetch_add(1, Relaxed);
    if !log() || frame % EVERY != 0 {
        return;
    }
    static BACK: OnceLock<Option<ID3D12Resource>> = OnceLock::new();
    static LAST: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    let Some(back) = BACK.get_or_init(|| sky::readback(device, COPIES * BYTES).ok()).as_ref() else { return };
    let nth = frame / EVERY;
    let at = nth % COPIES * BYTES;
    if nth >= COPIES {
        let mut w = vec![0u32; BYTES as usize / 4];
        // SAFETY: our readback buffer, this part of it copied to `EVERY * COPIES` traces ago; `w` holds its bytes.
        unsafe {
            let mut data = std::ptr::null_mut();
            let range = D3D12_RANGE { Begin: at as usize, End: (at + BYTES) as usize };
            if back.Map(0, Some(&range), Some(&mut data)).is_ok() && !data.is_null() {
                std::ptr::copy_nonoverlapping(data.cast::<u8>().add(at as usize).cast::<u32>(), w.as_mut_ptr(), w.len());
                back.Unmap(0, Some(&D3D12_RANGE::default()));
            }
        }
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        for line in said(&w, &last) {
            tracing::info!("simple steady: {line}");
        }
        *last = w[LEVELS..LEVELS + 256].to_vec();
    }
    copied_back(list, pass, list7, back, at, FROM, BYTES);
}

/// Copies `bytes` of what the passes keep, from `from` on, to `at` in `back`, a buffer the processor reads.
pub(super) fn copied_back(list: &HostList, pass: &Pass, list7: &ID3D12GraphicsCommandList7, back: &ID3D12Resource, at: u64, from: u64, bytes: u64) {
    let to_copy = D3D12_GLOBAL_BARRIER { AccessAfter: D3D12_BARRIER_ACCESS_COPY_SOURCE, ..global(D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COPY) };
    let again = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COPY,
        SyncAfter: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        AccessBefore: D3D12_BARRIER_ACCESS_COPY_SOURCE,
        AccessAfter: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS | D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
    };
    let group = |g: &D3D12_GLOBAL_BARRIER| D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_GLOBAL, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: g } };
    // SAFETY: an open list; our live buffers, which it holds; groups that point at live barriers.
    unsafe {
        list7.Barrier(&[group(&to_copy)]);
        list.list().CopyBufferRegion(back, at, &pass.sky_mean, from, bytes);
        list7.Barrier(&[group(&again)]);
    }
    list.keep(back);
}

/// A count of levels: how many, the middle, the darkest and brightest hundredth.
pub(in crate::screenprobes) fn levels(bins: &[u32]) -> Option<(u32, [f32; 3])> {
    let n: u32 = bins.iter().sum();
    let at = |share: f32| {
        let mut left = (share * n as f32) as u32;
        let i = bins.iter().position(|&c| if left < c { true } else { left -= c; false }).unwrap_or(bins.len() - 1);
        ((i as f32 + 0.5) / 4.0 - 12.0).exp2()
    };
    (n > 0).then(|| (n, [at(0.5), at(0.01), at(0.99)]))
}

/// A surface seen from three twelfths of a turn or more: how much its light changes between them in EV, where it is (the
/// metre, by 1024, 1024 and 256; the side it faces), whether it was ever past 14 m, and its light in each.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::screenprobes) struct Surface {
    pub(in crate::screenprobes) ev: f32,
    at: [u32; 4],
    far: bool,
    light: Vec<(usize, f32)>,
}
/// Those surfaces, the one that changes the most first.
pub(in crate::screenprobes) fn changes(words: &[u32]) -> Vec<Surface> {
    let mut all: Vec<Surface> = words
        .chunks_exact(SURFACE_WORDS)
        .filter(|w| w[0] != 0)
        .filter_map(|w| {
            let light: Vec<(usize, f32)> =
                w[2..].iter().enumerate().filter(|(_, v)| **v >> 22 >= 8).map(|(k, v)| (k, (v & 0x3f_ffff) as f32 / (v >> 22) as f32 / 170.0 - 16.0)).collect();
            let (least, most) = light.iter().fold((f32::MAX, f32::MIN), |s, l| (s.0.min(l.1), s.1.max(l.1)));
            let key = w[0] - 1;
            (light.len() >= 3).then(|| Surface { ev: most - least, at: [key & 1023, key >> 10 & 1023, key >> 20 & 255, key >> 28], far: w[1] & 1 != 0, light })
        })
        .collect();
    all.sort_by(|a, b| b.ev.total_cmp(&a.ev));
    all
}

/// Where the counts are in what is copied back, and the levels kept.
const LEVELS: usize = (AT - FROM) as usize / 4;

/// The lines for the words copied back, `last` the counts of the copy before (they only grow).
fn said(w: &[u32], last: &[u32]) -> Vec<String> {
    let mut lines = Vec::new();
    let new: Vec<u32> = w[LEVELS..LEVELS + 256].iter().enumerate().map(|(i, c)| c.wrapping_sub(last.get(i).copied().unwrap_or(0))).collect();
    for (at, name) in [(0, "outside"), (128, "inside")] {
        if let (Some((n, b)), Some((_, a))) = (levels(&new[at..at + 64]), levels(&new[at + 64..at + 128])) {
            lines.push(format!("{name}: {n} probes; light before: middle {:.4}, darkest {:.4}, brightest {:.4}; after: {:.4}, {:.4}, {:.4}", b[0], b[1], b[2], a[0], a[1], a[2]));
        }
    }
    let all = changes(&w[LEVELS + 256..]);
    for far in [false, true] {
        let of: Vec<&Surface> = all.iter().filter(|s| s.far == far).collect();
        let name = if far { "beyond 14 m" } else { "within 14 m" };
        if let (Some(middle), Some(tenth)) = (of.get(of.len() / 2), of.get(of.len() / 10)) {
            lines.push(format!("the same surface over the turn, {name}: {} surfaces, the middle one {:.2} EV, a tenth over {:.2}", of.len(), middle.ev, tenth.ev));
            for s in &of[..of.len().min(3)] {
                let light: Vec<String> = s.light.iter().map(|(k, l)| format!("{}: {:.4}", *k as i32 * 30 - 165, l.exp2())).collect();
                lines.push(format!("  {:.2} EV at {:?}, by the way the camera looks {}", s.ev, s.at, light.join(", ")));
            }
        }
    }
    let kept = |i: usize| (0..4).map(|k| format!("{:.4}", f32::from_bits(w[i + k]))).collect::<Vec<_>>().join(" ");
    lines.push(format!("levels kept: outside {}; the last room {}; the place {}", kept(0), kept(4), kept(24)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_unless_asked_and_leaves_no_word_behind() {
        assert!(asked(Some(" 1 ")) && !asked(None) && !asked(Some("0")) && !asked(Some("")));
        assert_eq!(text(false, false), [String::new(), String::new()]);
        assert_eq!(simple::text(false, false, false), format!("{}\r\n{}", source(), simple::SOURCE));
    }

    #[test]
    fn its_programs_compile() {
        use windows::core::s;
        for (on, log) in [(true, false), (false, true), (true, true)] {
            for entry in [s!("simple_level"), s!("simple_probes")] {
                crate::host::compile(&simple::text(true, on, log), entry, s!("cs_5_1")).unwrap_or_else(|e| panic!("{on} {log}: {e}"));
            }
        }
        assert!(include_str!("../../screenprobes_steady.hlsli").contains("LEVELS_AT = 4096;"));
        assert!(include_str!("../../screenprobes_steady.hlsli").contains("PLACE_AT = KEPT_STATE + 96;"));
    }

    #[test]
    fn the_counts_are_read_as_written() {
        let mut bins = [0u32; 64];
        (bins[4 * 9], bins[4 * 12]) = (98, 2);
        let (n, [middle, _, most]) = levels(&bins).unwrap();
        assert!(n == 100 && (middle / 0.125).log2().abs() < 0.2 && (most / 1.0).log2().abs() < 0.2);
        // A surface seen in three parts of the turn, at 2^-3, 2^-3 and 2^-2; one seen in two.
        let word = |ev: f32| 10 << 22 | (((ev + 16.0) * 170.0) as u32 * 10);
        let mut w = [0u32; 2 * SURFACE_WORDS];
        (w[0], w[1], w[2], w[5], w[9]) = (1 + (7 | 9 << 10 | 3 << 20 | 4 << 28), 1, word(-3.0), word(-3.0), word(-2.0));
        (w[SURFACE_WORDS], w[SURFACE_WORDS + 2], w[SURFACE_WORDS + 3]) = (5, word(1.0), word(2.0));
        let c = changes(&w);
        assert!(c.len() == 1 && (c[0].ev - 1.0).abs() < 0.01 && c[0].at == [7, 9, 3, 4] && c[0].far && c[0].light.len() == 3);
    }
}

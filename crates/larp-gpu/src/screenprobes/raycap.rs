//! At most so many rays a screen probe, of the title's own (`LARP_PROBE_RAYS=48`; off by default). The title gives a probe 32 to 128: more where
//! the light is new, uneven or by the picture's edge. Behind its choice and before its first use of them the last of a probe's rays above
//! the number are marked as it marks those a probe has not (`raycap.hlsl`): neither walked nor shaded, and its filter divides by what is there.
//! For [`FRESH`] frames from a cut every probe keeps what it has.
//!
//! `LARP_PROBE_RAYS_FILE` names a file with the number that is looked at again in the run: 0 or 128, all.
use super::*;
use crate::draw::State;
use std::sync::atomic::AtomicU32;

/// `CS_ScreenProbes_EvaluateRayRequests`, with and without bins: the first that reads the rays.
const FIRST: [&str; 2] = ["cb6adcc6da2613ff", "aff1236477734c5c"];
/// Its places (slot, entry) of the probes and of the rays.
const PROBES: (u8, u32) = (1, 4);
const RAYS: (u8, u32) = (1, 13);
const PROBE_BYTES: u64 = 12;
const RAYS_BYTES: u64 = 128 * 4;
const ALL: u32 = 128;
const LEAST: u32 = 32;
const FRESH: u64 = 16;
const LOOK_EVERY: u64 = 30;
const SOURCE: &str = include_str!("../raycap.hlsl");

/// The number `text` asks for; what is no number is no limit.
fn asked(text: &str) -> u32 {
    match text.trim().parse::<u32>() {
        Ok(n) if n > 0 => n.clamp(LEAST, ALL),
        _ => ALL,
    }
}
fn file() -> Option<&'static std::path::Path> {
    static FILE: OnceLock<Option<std::path::PathBuf>> = OnceLock::new();
    FILE.get_or_init(|| std::env::var_os("LARP_PROBE_RAYS_FILE").map(Into::into)).as_deref()
}
/// Rays a probe keeps at most in this frame.
fn most(now: u64) -> u32 {
    static MOST: OnceLock<AtomicU32> = OnceLock::new();
    static LOOKED: AtomicU64 = AtomicU64::new(0);
    let most = MOST.get_or_init(|| {
        let n = std::env::var("LARP_PROBE_RAYS").map_or(ALL, |v| asked(&v));
        if n < ALL {
            tracing::info!(rays = n, "screen probes: a probe has at most so many of the title's rays (LARP_PROBE_RAYS)");
        }
        AtomicU32::new(n)
    });
    if let Some(file) = file()
        && now >= LOOKED.load(Relaxed) + LOOK_EVERY
    {
        LOOKED.store(now, Relaxed);
        if let Ok(text) = std::fs::read_to_string(file) {
            let n = asked(&text);
            if most.swap(n, Relaxed) != n {
                tracing::info!(frame = now, rays = n, "screen probes: the most rays a probe has, by the file");
            }
        }
    }
    most.load(Relaxed)
}
pub(super) fn touches(hash: &str) -> bool {
    FIRST.contains(&hash)
}
/// Whether the program of `hash` is the one it goes before, in a run where it was asked for.
pub(crate) fn before(hash: &str) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    FIRST.contains(&hash) && *ON.get_or_init(|| !fast() && (std::env::var_os("LARP_PROBE_RAYS").is_some() || file().is_some()))
}

struct Pass {
    root: ID3D12RootSignature,
    cap: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static MADE: OnceLock<Option<Pass>> = OnceLock::new();
    MADE.get_or_init(|| Pass::new(device).map_err(|e| tracing::error!("screen probes: the pass for fewer rays could not be made ({e}); every probe keeps its own")).ok()).as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let params = [crate::host::root_param_constants(0, 2), root_view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0), root_view(D3D12_ROOT_PARAMETER_TYPE_UAV, 0)];
        let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() };
        // SAFETY: the description points at live parameters; the blob's bytes are used before it is dropped.
        let (root, bytes): (ID3D12RootSignature, Vec<u8>) = unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
            (device.CreateRootSignature(0, bytes)?, bytes.to_vec())
        };
        let codes = crate::ours::codes(SOURCE, &[windows::core::s!("cap")], windows::core::s!("cs_5_1"))?;
        Ok(Pass { cap: crate::pipeline::ours_compute(device, &root, &bytes, &codes[0])?, root })
    }
    /// Records it for `count` probes at `probes`, whose rays are at `rays`.
    ///
    /// # Safety
    /// An open list; live buffers of [`PROBE_BYTES`] and [`RAYS_BYTES`] a probe, which the caller has made ready.
    unsafe fn record(&self, l: &ID3D12GraphicsCommandList, [count, most]: [u32; 2], probes: u64, rays: u64) {
        // SAFETY: the caller's.
        unsafe {
            l.SetComputeRootSignature(&self.root);
            l.SetPipelineState(&self.cap);
            l.SetComputeRoot32BitConstants(0, 2, [count, most].as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, probes);
            l.SetComputeRootUnorderedAccessView(2, rays);
            l.Dispatch(count, 1, 1);
        }
    }
}

/// How many probes the two views hold, if they are of one count.
fn count(probes: u64, rays: u64) -> Option<u32> {
    let n = probes / PROBE_BYTES;
    (n > 0 && n <= 65_535 && rays / RAYS_BYTES == n).then_some(n as u32)
}
fn wait(list7: &ID3D12GraphicsCommandList7) {
    let g = D3D12_GLOBAL_BARRIER { SyncBefore: D3D12_BARRIER_SYNC_ALL, SyncAfter: D3D12_BARRIER_SYNC_ALL, AccessBefore: D3D12_BARRIER_ACCESS_COMMON, AccessAfter: D3D12_BARRIER_ACCESS_COMMON };
    let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_GLOBAL, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &g } };
    // SAFETY: an open list; a group pointing at a live barrier.
    unsafe { list7.Barrier(&[group]) };
}
fn missing(what: &str) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Relaxed) < 8 {
        tracing::warn!("screen probes: every probe keeps its rays for now: {what}");
    }
}

/// The title is about to use the rays for the first time.
pub(crate) fn capped(list: &HostList, state: &mut State, views: &Views) {
    static CUT: AtomicU64 = AtomicU64::new(0);
    static RAN: AtomicU64 = AtomicU64::new(0);
    let now = crate::frame::current();
    let most = most(now);
    if cutword::now().is_some_and(|f| f.cut()) {
        CUT.store(now, Relaxed);
    }
    if most >= ALL || now < CUT.load(Relaxed) + FRESH {
        return;
    }
    let Some(pass) = crate::host::host().and_then(|h| pass(&h.device)) else { return };
    let (Some(probes), Some(rays)) = (words(views, PROBES.0, PROBES.1, false), words(views, RAYS.0, RAYS.1, true)) else { return missing("no list of them or of the rays") };
    let Some(count) = count(probes.len, rays.len) else { return missing(&format!("lists of {} and {} bytes are not of one count", probes.len, rays.len)) };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    crate::cardzones::own(list, "layer: probes' rays, at most so many");
    wait(&list7);
    // SAFETY: an open list; live buffers of `count` probes, which the list keeps.
    unsafe { pass.record(&list.list(), [count, most], probes.gpu(), rays.gpu()) };
    wait(&list7);
    rays.shadow.gpu_writes(list, rays.address, rays.len);
    list.hold_copy(&probes.shadow);
    list.hold_copy(&rays.shadow);
    state.after_foreign(list);
    if RAN.fetch_add(1, Relaxed) == 0 {
        tracing::info!(frame = now, count, most, "screen probes: the first frame with at most so many rays a probe");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use worldcache::tests::Card;

    #[test]
    fn a_number_is_taken_within_the_titles_own() {
        assert_eq!(["48", " 64\r\n", "1", "0", "128", "500", "all", ""].map(asked), [48, 64, 32, 128, 128, 128, 128, 128]);
        assert_eq!([(97_920, 4_177_920), (97_920, 4_177_408), (0, 0)].map(|(p, r)| count(p, r)), [Some(8160), None, None]);
    }
    /// The last of a probe's rays go and nothing else: no gap is left before one that stays.
    #[test]
    fn only_the_last_rays_go() {
        let _one = crate::softdevice::one();
        let card = Card::software();
        let pass = Pass::new(&card.device).expect("the pass");
        // How many rays each has, two sides, a probe at all; and what is to be left.
        let of = [(32, false, true, 32), (48, false, true, 48), (49, false, true, 48), (128, false, true, 48), (72, true, true, 72), (128, true, true, 128), (100, false, false, 100)];
        let probes: Vec<u32> = of.iter().flat_map(|p| [u32::from(p.1) << 26 | 5, if p.2 { 3f32 } else { -1.0 }.to_bits(), 0]).collect();
        // (Two sides: the back's eight at the end, a gap before them.)
        let has = |p: usize, ray: u32| if of[p].1 { ray < of[p].0 - 8 || ray >= 120 } else { ray < of[p].0 };
        let word = |p: usize, ray: u32| ray * 7 + p as u32 | u32::from(!has(p, ray)) << 31;
        let rays: Vec<u32> = (0..of.len()).flat_map(|p| (0..128).map(move |ray| word(p, ray))).collect();
        let bytes = |w: &[u32]| w.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>();
        let (at, to) = (card.buffer(&bytes(&probes)), card.buffer(&bytes(&rays)));
        // SAFETY: an open list; live buffers of so many probes.
        unsafe { pass.record(&card.list, [of.len() as u32, 48], at.GetGPUVirtualAddress(), to.GetGPUVirtualAddress()) };
        card.run();
        let left: Vec<u32> = card.read(&to, 0, rays.len() as u64 * 4).chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        for (p, probe) in of.iter().enumerate() {
            let now = &left[p * 128..][..128];
            assert_eq!(now.iter().filter(|w| *w >> 31 == 0).count(), probe.3 as usize, "probe {p}");
            for ray in 0..128 {
                let (was, is) = (word(p, ray), now[ray as usize]);
                assert_eq!(was & 0x7fff_ffff, is & 0x7fff_ffff);
                let goes = !probe.1 && probe.2 && ray >= 48;
                assert_eq!(is >> 31, if goes { 1 } else { was >> 31 }, "probe {p} ray {ray}");
            }
        }
    }
}

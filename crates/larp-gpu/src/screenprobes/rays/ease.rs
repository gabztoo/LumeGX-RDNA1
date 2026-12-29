//! From the light without our rays to that with them and back, in steps nobody sees. Both ways it is the light kept on surfaces
//! (`swrt_cache.hlsli`) that makes the change slow, so it costs two of its small passes for a few frames, no ray more:
//!
//! - **Before the rays run** the trace goes on for [`SEEDS`] frames as without them, and what it finds goes into the pieces of the
//!   surfaces. The rays then start from that light, and each piece goes over to its own light by its share, turn by turn.
//! - **When they have stopped** every probe on a surface has for [`FADES`] a falling share of what its pieces still hold.
//!
//! What moves has light of its own and no pieces, also with the places of `swrt_figure.hlsli`: it changes at once. So does all with `LARP_SWRT_CACHE=0`, and at a step of a pad
//! script, which is there to compare the two.

use super::*;
use std::time::{Duration, Instant};

/// The frames the pieces are filled for: by then a piece's share of new light is down to its usual quarter.
const SEEDS: u32 = 8;
const FADES: Duration = Duration::from_millis(1000);

/// What the passes of a frame do for our rays, asked before its trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::screenprobes) enum Step {
    /// The trace is as without them, and nothing follows it.
    Plain,
    /// The same, and what it found goes into the surfaces' pieces.
    Seed,
    /// The same, and so much of the light (in 255ths, never 0) is still what the pieces hold.
    Fade(u32),
    /// Both: the pieces take in what the trace found while so much of the light is still what they hold.
    Over(u32),
    /// They run.
    Rays,
}

#[derive(Default)]
pub(super) struct Ease {
    seeds: u32,
    /// Whether they ran in the last frame, and since when they do not.
    ran: bool,
    stopped: Option<Instant>,
}
pub(super) static EASE: Mutex<Ease> = Mutex::new(Ease { seeds: 0, ran: false, stopped: None });

impl Ease {
    /// The next frame's step: `runs` whether the rays could run in it, `kept` whether light is kept on surfaces.
    pub(super) fn next(&mut self, runs: bool, kept: bool, now: Instant) -> Step {
        if !kept {
            *self = Ease::default();
            return if runs { Step::Rays } else { Step::Plain };
        }
        if self.ran && !runs {
            (self.ran, self.seeds, self.stopped) = (false, 0, Some(now));
        }
        // (Asked for again meanwhile, they wait for its end: a frame of the trace's light between would be a step.)
        if let Some(since) = self.stopped {
            let left = 1.0 - now.duration_since(since).as_secs_f32() / FADES.as_secs_f32();
            if left > 0.0 {
                return Step::Fade((left * 255.0).ceil() as u32);
            }
            self.stopped = None;
        }
        if !runs {
            self.seeds = 0;
            return Step::Plain;
        }
        if self.seeds < SEEDS {
            self.seeds += 1;
            return Step::Seed;
        }
        self.ran = true;
        Step::Rays
    }
    /// The same for a frame whose rooms the title can light over our hits, which a cut may stop for a second (no tree of the new place
    /// yet). It starts in the first frame it can, and never with a step: in all frames without it (`soon`: it will come back) the
    /// pieces take in the trace's light, so they hold what was seen last, and go over to the title's one by one. When it stops, what
    /// they hold fades.
    pub(super) fn titles(&mut self, runs: bool, soon: bool, now: Instant) -> Step {
        if runs {
            *self = Ease { seeds: SEEDS, ran: true, stopped: None };
            return Step::Rays;
        }
        match self.next(false, true, now) {
            Step::Fade(left) if soon => Step::Over(left),
            Step::Plain if soon => Step::Seed,
            step => step,
        }
    }
}

/// The passes of [`Step::Seed`] and [`Step::Fade`], in the stead of the rays. Bindings as in [`record`], and as they were after it.
pub(super) fn eased(list: &HostList, pass: &Pass, rays: &Rays, list7: &ID3D12GraphicsCommandList7, (tree, bytes): (&ID3D12Resource, u64), (probes, before): (u64, u64), step: Step) {
    let l = &list.list();
    crate::cardzones::own(list, "layer: software rays, on and off");
    wait(list7, SHADED, SHADED);
    // SAFETY: an open list with our root signature and the trace's views bound; our live buffers and pipelines.
    unsafe {
        l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, tree.GetGPUVirtualAddress());
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::told_of(bytes), C_BYTES);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, crate::swrt::budget(), C_LAMPS);
        passes(l, &rays.cache, step, probes, &|| l.ExecuteIndirect(&pass.trace.dispatch, 1, &pass.trace.args, 0, None, 0), &|| wait(list7, SHADED, SHADED));
        l.SetComputeRootUnorderedAccessView(worldcache::P_TARGET, before);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_LAMPS);
        l.SetComputeRoot32BitConstant(P_CONSTANTS, 0, C_BYTES);
    }
}
/// `each`: a group for each of the rooms' probes in the trace's list.
///
/// # Safety
/// An open list with all that the programs read bound.
pub(super) unsafe fn passes(l: &ID3D12GraphicsCommandList, cache: &[ID3D12PipelineState], step: Step, probes: u64, each: &dyn Fn(), wait: &dyn Fn()) {
    // SAFETY: as the function's.
    unsafe {
        match step {
            Step::Seed => {
                l.SetPipelineState(&cache[2]);
                each();
                wait();
                l.SetPipelineState(&cache[3]);
                l.Dispatch(PIECES, 1, 1);
            }
            Step::Fade(left) | Step::Over(left) => {
                if step == Step::Over(left) {
                    l.SetPipelineState(&cache[2]);
                    each();
                    wait();
                    l.SetPipelineState(&cache[3]);
                    l.Dispatch(PIECES, 1, 1);
                    wait();
                }
                l.SetComputeRoot32BitConstant(P_G4, left << 8, G4_FILL);
                l.SetPipelineState(&cache[4]);
                let (x, y) = probe_groups(probes);
                l.Dispatch(x, y, 1);
                l.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
            }
            Step::Plain | Step::Rays => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rays_come_and_go_in_steps() {
        let mut e = Ease::default();
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        assert_eq!(e.next(false, true, t), Step::Plain, "nothing to fade: they never ran");
        for _ in 0..SEEDS {
            assert_eq!(e.next(true, true, t), Step::Seed);
        }
        assert_eq!(e.next(true, true, t), Step::Rays);
        // The first frame without them has all of the pieces' light, and it only falls; asked for meanwhile they wait.
        assert_eq!(e.next(false, true, at(100)), Step::Fade(255));
        let mut last = 255;
        for ms in (116..1100).step_by(16) {
            let Step::Fade(left) = e.next(ms > 600, true, at(ms)) else { panic!("at {ms} ms") };
            assert!(left > 0 && left <= last && last - left < 8, "{last} to {left}");
            last = left;
        }
        assert!(last < 8);
        assert_eq!(e.next(true, true, at(1100)), Step::Seed);
        // Stopped before they ran there is nothing to fade, and the next start fills anew.
        assert_eq!(e.next(false, true, at(1200)), Step::Plain);
        for _ in 0..SEEDS {
            assert_eq!(e.next(true, true, at(1300)), Step::Seed);
        }
        assert_eq!(e.next(true, true, at(1300)), Step::Rays);
        // With no light kept on surfaces: at once, both ways.
        assert_eq!([true, false, true].map(|r| Ease::default().next(r, false, t)), [Step::Rays, Step::Plain, Step::Rays]);
    }

    #[test]
    fn the_titles_light_goes_in_steps() {
        let mut e = Ease::default();
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        assert_eq!(e.titles(false, true, t), Step::Seed, "no tree yet: what the trace finds");
        assert_eq!(e.titles(true, true, t), Step::Rays, "in the first frame it can");
        // One frame without the title's own dispatch: our rays go on over the same pieces, and it takes them up again.
        assert_eq!(e.next(true, true, at(16)), Step::Rays);
        assert_eq!(e.titles(true, true, at(32)), Step::Rays);
        // A cut without a tree: from all of the pieces' light down to none, which take in the trace's meanwhile and go on with that.
        assert_eq!(e.titles(false, true, at(48)), Step::Over(255));
        let Step::Over(half) = e.titles(false, true, at(548)) else { panic!("half a second in") };
        assert!((120..=135).contains(&half));
        assert_eq!(e.titles(true, true, at(564)), Step::Rays, "back meanwhile");
        assert_eq!(e.titles(false, true, at(600)), Step::Over(255));
        assert_eq!(e.titles(false, true, at(1700)), Step::Seed);
        assert_eq!(e.titles(true, true, at(1716)), Step::Rays);
        // Gone for good (ended, or a script's word): they fade and nothing is done any more.
        assert_eq!(e.titles(false, false, at(1732)), Step::Fade(255));
        assert_eq!(e.titles(false, false, at(2800)), Step::Plain);
    }

    /// On the software device: what the trace found goes into a floor's piece, the first frame after the rays has the piece's light
    /// and the last nearly the trace's; and where no piece is, the trace's light is left alone.
    #[test]
    fn the_light_goes_over_to_the_traces() {
        if CACHE.iter().any(|c| c.is_empty()) {
            eprintln!("built without a dxc; skipped");
            return;
        }
        let _one = crate::softdevice::one();
        let card = super::super::super::worldcache::tests::Card::software();
        let bytes = |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() };
        let at = |buffer: &mut [u32], byte: usize, v: &[f32]| v.iter().enumerate().for_each(|(k, v)| buffer[byte / 4 + k] = v.to_bits());
        // One probe 2 m before the camera, on a floor inside.
        let mut camera = vec![0u32; 72];
        at(&mut camera, 8, &[0.1, 0.0]);
        at(&mut camera, 16, &[1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0]);
        at(&mut camera, 68, &[64.0, 64.0]);
        let mut globals = vec![0u32; 256];
        at(&mut globals, 944, &[100.1, 50.1, 3.1]);
        let mut sky = vec![0u32; SKY_BYTES as usize / 4];
        at(&mut sky, 2048 + 52, &[1000.0]);
        sky[(SKY_BYTES - 16 - traced::LISTED * 4) as usize / 4] = 1;
        let inside = 8u32;
        let stencil: Vec<u32> = (0..64 * 64).flat_map(|_| [0u32, inside]).collect();
        let stencil = card.texture(64, 64, DXGI_FORMAT_R32G32_UINT, 8, &bytes(&stencil), false);
        let tree = card.buffer(&vec![0u8; 6 << 20]);
        let buffers = [
            (P_CAMERA, card.buffer(&bytes(&camera))),
            (P_K_NOW, card.buffer(&bytes(&[1f32.to_bits(); 4]))),
            (P_RECORDS, card.buffer(&bytes(&[32 | 32 << 13, 2.0f32.to_bits(), 128 | 128 << 8 | 255 << 16]))),
            (P_GLOBALS, card.buffer(&bytes(&globals))),
            (P_SKY, card.buffer(&bytes(&sky))),
            (worldcache::P_TARGET, tree),
        ];
        // (The two of the six that ask for waves of 32 are not among these.)
        let made = |k: usize| crate::pipeline::ours_compute(&card.device, &card.pass.root, &card.pass.root_bytes, CACHE[k]).expect("the program");
        let cache = [2, 2, 2, 3, 4, 4].map(made);
        let (cpu, table) = card.pass.table(&card.device);
        let e5 = |v: f32| -> u32 { (v * 64.0) as u32 * (1 | 1 << 9 | 1 << 18) | 18 << 27 };
        let light = |w: u32| (w & 511) as f32 * 2f32.powi((w >> 27) as i32 - 24);
        const MET: f32 = 3.0;
        // A frame whose trace gave every ray the light `gives`: the first and the last ray's words after it.
        let frame = |step: Step, gives: f32| -> [(f32, f32); 2] {
            let words: Vec<u32> = (0..64).flat_map(|_| [e5(gives), MET.to_bits()]).collect();
            let target = card.buffer(&bytes(&words));
            // SAFETY: an open list; live buffers.
            unsafe {
                card.device.CreateShaderResourceView(&stencil, Some(&srv(DXGI_FORMAT_R32G32_UINT, 0)), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + card.pass.step as usize });
                let mut views: Vec<(u32, u64)> = buffers.iter().map(|b| (b.0, b.1.GetGPUVirtualAddress())).collect();
                views.push((P_WORDS, target.GetGPUVirtualAddress()));
                bind(&card.list, &card.pass, table, &views);
                let mut c = [0u32; CONSTANTS as usize];
                (c[C_LAMPS as usize], c[2], c[3], c[4], c[7], c[12], c[18]) = (1, 64, 64, 1, 1, inside, 1);
                c[C_BYTES as usize] = 6 << 20;
                card.list.SetComputeRoot32BitConstants(P_CONSTANTS, CONSTANTS, c.as_ptr().cast(), 0);
                card.list.SetComputeRoot32BitConstant(P_G4, 0, G4_FILL);
                passes(&card.list, &cache, step, 1, &|| card.list.Dispatch(1, 1, 1), &|| card.uav_barrier());
            }
            card.run();
            let b = card.read(&target, 0, 512);
            let word = |k: usize| u32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]);
            [0, 63].map(|i| (light(word(i * 8)), f32::from_bits(word(i * 8 + 4))))
        };
        let near = |got: [(f32, f32); 2], want: f32| assert!(got.iter().all(|g| (g.0 - want).abs() < 0.03 * want && g.1 == MET), "{got:?}, not {want}");
        near(frame(Step::Fade(255), 2.0), 2.0);
        for _ in 0..2 {
            near(frame(Step::Seed, 6.0), 6.0);
        }
        near(frame(Step::Fade(255), 2.0), 6.0);
        near(frame(Step::Fade(128), 2.0), 4.0);
        near(frame(Step::Fade(1), 2.0), 2.0);
        near(frame(Step::Plain, 2.0), 2.0);
        // Over: what is seen goes from the pieces' light to the trace's, and in the end the pieces hold that too.
        near(frame(Step::Fade(255), 2.0), 6.0);
        let mut last = 6.0;
        for left in (1..=255).rev().step_by(16) {
            let now = frame(Step::Over(left), 2.0)[0].0;
            assert!(now <= last * 1.01 && now > 1.9, "{left}: {last} to {now}");
            last = now;
        }
        near([(last, MET); 2], 2.0);
        assert!(frame(Step::Fade(255), 2.0)[0].0 < 2.2);
    }
}

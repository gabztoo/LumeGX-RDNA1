//! MVFG on the Vulkan layer: the same passes as [`super::Context::generate`] records, in the same order and with the same
//! constants, as a list ([`Plan::frame`]) that the layer's own generator records (`lgx_gpu::rec::foreign::mvfg`).
//!
//! The programs are `mvfg.hlsl` compiled ahead (`mvfg/compile.sh`), as no compiler for them comes with Windows. Not here
//! yet: the camera turned on with the mouse, and a view through a scope where the title does not say that it is one
//! ([`crate::fgscope`]).

use std::time::Instant;

use super::*;
use crate::dlssfg::View;
use crate::fsrfg::vulkan::Told;

/// The programs, by [`Work::pass`].
pub static PROGRAMS: [&[u8]; PLAYER + 1] = [
    include_bytes!("0.spv"),
    include_bytes!("1.spv"),
    include_bytes!("2.spv"),
    include_bytes!("3.spv"),
    include_bytes!("4.spv"),
    include_bytes!("5.spv"),
    include_bytes!("6.spv"),
    include_bytes!("7.spv"),
    include_bytes!("8.spv"),
    include_bytes!("9.spv"),
    include_bytes!("10.spv"),
    include_bytes!("11.spv"),
    include_bytes!("12.spv"),
];

/// One dispatch. Behind each the next waits for what it wrote.
#[derive(Clone, Copy)]
pub struct Work {
    pub pass: usize,
    /// The place of the output it goes with.
    pub picture: usize,
    pub constants: [u32; CONSTANTS as usize],
    pub groups: [u32; 2],
}

/// How large the textures and the buffer are that the passes share.
pub struct Sizes {
    /// The dilated motion's and the first level's first.
    pub levels: [[u32; 2]; LEVELS + 1],
    /// 32-bit words.
    pub keys: u32,
}

/// What it knows of the frame before.
struct Last {
    at: Instant,
    told: Told,
    base: Constants,
    view: Option<View>,
    camera: Option<[[f32; 4]; 4]>,
    way: Option<Before>,
}

/// The passes for pictures of one size, from inputs of one render size at most.
pub struct Plan {
    size: [u32; 2],
    render: [u32; 2],
    last: Option<Last>,
}

fn made_for(told: &Told, size: [u32; 2]) -> [u32; 2] {
    [0, 1].map(|i| told.render[i].clamp(1, size[i].max(1)))
}

impl Plan {
    pub fn new(size: [u32; 2], told: &Told) -> Plan {
        Plan { size, render: made_for(told, size), last: None }
    }

    pub fn sizes(&self) -> Sizes {
        let mut levels = [self.render; LEVELS + 1];
        for l in 1..levels.len() {
            levels[l] = levels[l - 1].map(|s| s.div_ceil(2));
        }
        Sizes { levels, keys: self.render[0] * self.render[1] + keys_more(self.render, self.size) }
    }

    pub fn takes(&self, size: [u32; 2], told: &Told) -> bool {
        self.size == size && (0..2).all(|i| told.render[i] <= self.render[i])
    }

    /// The passes for the pictures at `moments` between the frame before and this one. `anew`: there is none before, and the
    /// pictures are this frame's. `apart`: the title's interface is not in the picture. `bars`: the rows of its black bars.
    pub fn frame(&mut self, told: &Told, moments: &[f32], apart: bool, bars: u32, anew: bool) -> Vec<Work> {
        let now = Instant::now();
        let view = told.axes.and_then(|axes| View::by_axes(axes, told.planes, told.fov, self.size, told.depth_inverted)).filter(|_| camera_on());
        let same = |last: &Last| {
            now - last.at <= crate::fgpace::PAUSE && last.told.render == told.render
                && (last.told.depth_inverted, last.told.vectors_at_output) == (told.depth_inverted, told.vectors_at_output)
        };
        let last = self.last.take().filter(|last| !anew && !told.reset && same(last));
        let camera = view.as_ref().zip(last.as_ref().and_then(|l| l.view.as_ref())).map(|(now, then)| now.ways(then));
        let way = camera.and_then(|c| Way::new(&c[1]));
        let camera = camera.filter(|_| way.is_some());
        let (bent, before, curve) = way.as_ref().zip(last.as_ref().and_then(|l| l.way.as_ref()))
            .map_or(([[0.0; 4]; 4], way.map(|way| Before { way, bends: [[0.0; 4]; 4], faster: 1.0 }), false), |(way, before)| {
                let (bent, next, curve) = bend(way, before, told.planes, told.depth_inverted);
                (bent, Some(next), curve)
            });
        let older = last.as_ref().and_then(|l| l.camera);
        let flags = [
            (told.depth_inverted, F_DEPTH_INVERTED),
            (last.is_none(), F_SHOW_B),
            (apart, F_APART),
            (camera.is_some(), F_CAMERA),
            (camera.is_some() && older.is_some(), F_OLDER),
            (camera.is_some() && older.is_some() && curve, F_CURVE),
        ];
        let vectors = if told.vectors_at_output { self.size } else { told.render };
        let vscale = render_motion_scale(told.vectors_scale, told.render, vectors);
        let bars = bars.min(self.size[1] / 4);
        let own = Constants { rsz: told.render.map(|s| s.max(1)), vscale, vsz: vectors, jitter: told.jitter, bars: bars << 16, ..Default::default() };
        let of_a = last.as_ref().map_or(own, |l| l.base);
        let base = Constants {
            rsz_a: of_a.rsz,
            osz: self.size,
            vscale_a: of_a.vscale,
            t: 0.5,
            flags: flags.into_iter().filter(|f| f.0).fold(switches() | panes_and_road(), |all, f| all | f.1),
            near: told.planes[0],
            far: told.planes[1],
            vsz_a: of_a.vsz,
            jitter_a: of_a.jitter,
            // (Those of the picture before in the low half.)
            bars: of_a.bars >> 16 | bars << 16,
            camera: camera.map_or_else(Default::default, |c| packed(&c[1])),
            camera_older: older.map_or_else(Default::default, |c| packed(&c)),
            ..own
        };
        let flick = camera.is_some_and(|c| turned(&packed(&c[0]), told.render, told.planes, told.depth_inverted, 0.0));
        let works = if last.is_some() { self.between(&base, moments, camera, way.map(|w| (w, bent)), flick) } else { self.alone(&base, moments) };
        self.last = Some(Last { at: now, told: *told, base, view, camera: camera.map(|c| c[0]), way: before });
        works
    }

    /// Each picture is the frame's own.
    fn alone(&self, base: &Constants, moments: &[f32]) -> Vec<Work> {
        moments.iter().enumerate().map(|(k, &t)| work(RESOLVE, k, &Constants { t, ..*base }, self.size)).collect()
    }

    fn between(&self, base: &Constants, moments: &[f32], camera: Option<[[[f32; 4]; 4]; 2]>, way: Option<(Way, M4)>, flick: bool) -> Vec<Work> {
        let (size, render, a_render) = (self.size, base.rsz, base.rsz_a);
        let cells = size.map(|s| s.div_ceil(8));
        let levels = self.sizes().levels;
        let mut all = Vec::with_capacity(4 + moments.len() * (9 + 2 * LEVELS));
        if moments.is_empty() {
            return all;
        }
        all.push(work(PREP, 0, &Constants { camera: camera.map_or_else(Default::default, |c| packed(&c[0])), ..*base }, render));
        // (Blocks of 16.)
        all.push(work(STANDING, 0, base, size.map(|s| s.div_ceil(2))));
        all.push(work(TEXT, 0, base, size));
        all.push(work(LIGHT, 0, base, cells));
        let told = |m: Option<M4>| m.map_or_else(Default::default, |m| packed(&m.map(|r| r.map(|v| v as f32))));
        for (k, &t) in moments.iter().enumerate() {
            // The camera at the time generated: from A, and from B.
            let from_a = way.as_ref().map(|(way, bent)| way.at(t, bent));
            let from_b = camera.zip(from_a).map(|(c, m)| mul(&c[0].map(|r| r.map(f64::from)), &m));
            // (B's own moving texels need both ways.)
            let mut c = Constants { t, camera: told(from_a), camera_at: told(from_b), ..*base };
            let of_a = Constants { of_a: 1, camera: base.camera, camera_at: c.camera, ..c };
            all.push(work(CLEAR, k, &c, render));
            for pass in [KEYS, SCATTER] {
                all.push(work(pass, k, &c, render));
                if camera.is_some() {
                    all.push(work(pass, k, &of_a, a_render));
                }
            }
            all.extend((0..LEVELS).map(|l| work(DOWN, k, &Constants { level: l as u32, ..c }, levels[l + 1])));
            all.extend((0..LEVELS).rev().map(|l| work(UP, k, &Constants { level: l as u32, ..c }, levels[l])));
            // Back to each.
            (c.camera, c.camera_at) = (told(from_a.and_then(|m| inverse(&m))), told(from_b.and_then(|m| inverse(&m))));
            all.push(work(GAIN, k, &c, cells));
            all.push(work(RESOLVE, k, &c, size));
            all.push(work(REST, k, &c, size));
            if flick {
                all.push(work(PLAYER, k, &c, size));
            }
        }
        all
    }
}

fn work(pass: usize, picture: usize, c: &Constants, size: [u32; 2]) -> Work {
    // SAFETY: of the same size, without padding (asserted beside the type), and any bits are numbers.
    let constants = unsafe { std::mem::transmute::<Constants, [u32; CONSTANTS as usize]>(*c) };
    Work { pass, picture, constants, groups: size.map(|s| s.div_ceil(8)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told() -> Told {
        Told {
            render: [960, 540],
            vectors_scale: [960.0, 540.0],
            jitter: [0.25, -0.25],
            planes: [1000.0, 0.1],
            fov: 0.9,
            frame_ms: 25.0,
            reset: false,
            depth_inverted: true,
            vectors_jittered: false,
            vectors_at_output: false,
            axes: Some([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]]),
        }
    }

    const SIZE: [u32; 2] = [1920, 1080];

    fn passes(works: &[Work], picture: usize) -> Vec<usize> {
        works.iter().filter(|w| w.picture == picture).map(|w| w.pass).collect()
    }

    /// The flags' place among the constants.
    fn flags(w: &Work) -> u32 {
        w.constants[std::mem::offset_of!(Constants, flags) / 4]
    }

    #[test]
    fn the_first_frame_and_one_behind_a_cut_are_shown_as_they_are() {
        let mut plan = Plan::new(SIZE, &told());
        let first = plan.frame(&told(), &[0.5], true, 0, false);
        assert_eq!(passes(&first, 0), [RESOLVE]);
        assert_ne!(flags(&first[0]) & F_SHOW_B, 0);
        assert!(plan.frame(&told(), &[0.5], true, 0, false).len() > 1);
        assert_eq!(plan.frame(&told(), &[0.5], true, 0, true).len(), 1);
        assert_eq!(plan.frame(&Told { reset: true, ..told() }, &[0.5], true, 0, false).len(), 1);
    }

    #[test]
    fn what_goes_for_all_pictures_is_done_once() {
        let mut plan = Plan::new(SIZE, &told());
        assert!(plan.frame(&told(), &[], true, 0, false).is_empty());
        let works = plan.frame(&told(), &[0.25, 0.5, 0.75], true, 0, false);
        for pass in [PREP, STANDING, TEXT, LIGHT] {
            assert_eq!(works.iter().filter(|w| w.pass == pass).count(), 1);
        }
        for k in 1..3 {
            let of = passes(&works, k);
            assert_eq!(&of[..3], [CLEAR, KEYS, KEYS], "B's texels and A's");
            assert_eq!(&of[of.len() - 3..], [GAIN, RESOLVE, REST]);
            assert_eq!(of.len(), 1 + 4 + 2 * LEVELS + 3);
        }
        assert!(works.iter().all(|w| flags(w) & (F_CAMERA | F_APART) == F_CAMERA | F_APART && flags(w) & F_SHOW_B == 0));
    }

    #[test]
    fn each_picture_has_its_own_bars() {
        let of = |w: &Work| w.constants[std::mem::offset_of!(Constants, bars) / 4];
        let mut plan = Plan::new(SIZE, &told());
        assert_eq!(of(&plan.frame(&told(), &[0.5], true, 60, false)[0]), 60 << 16 | 60);
        for (bars, both) in [(138, 138 << 16 | 60), (138, 138 << 16 | 138), (0, 138), (0, 0)] {
            assert!(plan.frame(&told(), &[0.5], true, bars, false).iter().all(|w| of(w) == both));
        }
        plan.frame(&told(), &[], true, 9999, false);
        assert_eq!(of(&plan.frame(&told(), &[0.5], true, 0, false)[0]), 270, "a quarter at most");
    }

    #[test]
    fn another_render_size_begins_anew_and_a_greater_one_does_not_fit() {
        let mut plan = Plan::new(SIZE, &told());
        plan.frame(&told(), &[], true, 0, false);
        let smaller = Told { render: [800, 450], ..told() };
        assert!(plan.takes(SIZE, &smaller) && !plan.takes(SIZE, &Told { render: [1280, 720], ..told() }));
        assert_eq!(plan.frame(&smaller, &[0.5], true, 0, false).len(), 1);
    }

    /// The programs are of the shader as it is: `mvfg/compile.sh` writes them, and the source's hash beside them.
    #[test]
    fn the_programs_are_those_of_the_source() {
        let source = SOURCE.replace("\r\n", "\n");
        assert_eq!(blake3::hash(source.as_bytes()).to_hex().as_str(), include_str!("source.blake3").trim(), "run crates/larp-gpu/src/mvfg/compile.sh");
        assert!(PROGRAMS.iter().all(|p| p.len() % 4 == 0 && p[..4] == [3, 2, 0x23, 7]));
    }
}

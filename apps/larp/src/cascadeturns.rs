//! The sun's far shadow cascades drawn in turns (`LARP_CASCADE_TURNS=1`, off by default).
//!
//! The title draws all four cascades every frame. Here the nearest is drawn every frame, the
//! third in even frames, the second and the fourth in odd ones: the third alone costs about what
//! those two cost together, so the frames stay alike.
//!
//! **A cascade that is not drawn stays where it was.** The title places each cascade by one call
//! ([`placed`]) and makes everything else of that place: its matrices, what is culled for it, the
//! constants of every program that reads the shadows. So the place it had is given back there, and
//! all of them agree with the depth of the frame before, which `larp_gpu::keptatlas` keeps. The
//! light's axes are the frame's own, one set for all cascades. The sun turns by a small part of a
//! texel between two frames; where it turns by more, the cascade is drawn.
//!
//! **Drawing is always right, leaving out is not.** The place is chosen by the update, a frame
//! ahead of the drawing. The drawing thread leaves a cascade out only if the depth texture holds
//! what was drawn for that very place ([`Turns::left_out`]); it is drawn otherwise, for the
//! place it was given.
//!
//! Something else that writes the texture in a frame (the title has a pass of its own for hair,
//! not seen to draw there) would find last frame's drawing under it in a tile left out. The log
//! warns, and the next frame's cascades are all drawn, as long as it goes on.
//!
//! In a frame without sun shadows (indoors) the title empties the texture itself, in a pass that
//! stands for the cascades'. Nothing reads them there; the next frame that has them draws all four.
//!
//! What it costs in the picture: cars and people in the second to fourth cascade cast the shadow
//! of the frame before in every other frame, and a cascade's border follows the camera a frame
//! late.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use larp_game::cascades::Cascades;

const CASCADES: usize = 4;

type V3 = [f32; 3];
type Axes = [V3; 3];

/// Where a cascade lies: the sphere it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sphere {
    centre: V3,
    radius: f32,
}

/// How far the camera may take a cascade's place from the one it is held at, in its radii. What
/// lies past the held one's border is in the next cascade.
const MOVED: f32 = 0.25;
/// How much its radius may differ (the camera's zoom).
const GROWN: f32 = 0.02;
/// Where between two whole texels the held place is given to the title, which takes it down to
/// the whole one: far from both.
const INTO_TEXEL: f32 = 0.25;

/// Why a cascade was drawn in a frame it was to be left out in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Why {
    /// Nothing drawn yet to hold, or another depth texture.
    New,
    Moved,
    Zoomed,
    /// The sun's direction jumped.
    Turned,
    /// The title placed the cascade in another way last time.
    OtherWay,
}

const WHYS: usize = 5;

/// Why a frame's cascades were all drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
enum Whole {
    /// The depth texture is not known to keep what is drawn into it.
    NotKept,
    /// Something else wrote it.
    Written,
    /// It is a new one, or a frame without sun shadows emptied it.
    Emptied,
    /// None was held at its place, or none of those was in the texture for that place.
    Places,
}

#[derive(Clone, Copy, Debug)]
struct Held {
    radius: f32,
    /// The light's axes in the frame it was drawn in, and in the last one it was placed in.
    drawn_axes: Axes,
    axes: Axes,
    /// The frame of its place.
    placed: u64,
}

/// What the update chose for one frame.
#[derive(Clone, Copy, Debug, Default)]
struct Plan {
    /// Per cascade: the frame its place is from, 0 for none of ours.
    placed: [u64; CASCADES],
    /// The cascades that need not be drawn.
    held: u8,
    /// What the frame's first drawing thread made of it: the cascades left out.
    left_out: Option<u8>,
}

#[derive(Debug, Default)]
struct Turns {
    frame: u64,
    held: [Option<Held>; CASCADES],
    /// By the title's set of render state.
    plans: [Plan; 2],
    /// The depth texture and its width.
    texture: (usize, u16),
    /// Per cascade: the frame of the place its tile in the depth texture was drawn for.
    in_texture: [u64; CASCADES],
    generation: u32,
    /// Every cascade is drawn in every frame for now (`larp_gpu::keptatlas::set_turns`).
    paused: bool,
    /// How often others had written the texture, and what the last frame left out.
    others: u32,
    last_out: u8,
    counts: Counts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    frames: u64,
    held: u64,
    left_out: u64,
    whys: [u64; WHYS],
    /// Frames any cascade of which was to be drawn; none in a menu or without sun shadows.
    with_sun: u64,
    /// Those all of whose cascades were drawn.
    whole: u64,
    /// Those by why ([`Whole`]).
    wholes: [u64; 4],
    /// Frames with a cascade left out in which something else wrote the texture.
    written: u64,
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The largest difference between two sets of axes: about the angle between them.
fn turned(a: &Axes, b: &Axes) -> f32 {
    a.iter().flatten().zip(b.iter().flatten()).fold(0.0, |most, (x, y)| (x - y).abs().max(most))
}

/// Whether cascade `i` is drawn in frame `frame` anyway.
fn its_turn(i: usize, frame: u64) -> bool {
    match i {
        0 => true,
        2 => frame.is_multiple_of(2),
        _ => !frame.is_multiple_of(2),
    }
}

/// The frame's own view of the title's data for one cascade.
#[derive(Clone, Copy, Debug)]
struct Seen {
    /// The light's axes, and the title's record of the cascade's last place: axes and centre.
    axes: Axes,
    snapped: [V3; 4],
    /// The depth texture and its width; 0: the title places cascades in another way, nothing is
    /// held.
    texture: (usize, u16),
}

impl Turns {
    /// The update placed cascade `i` at `new`, for the drawing from set `slot`. Another place for
    /// it: the one it is held at.
    fn place(&mut self, i: usize, slot: usize, new: Sphere, seen: &Seen) -> Option<Sphere> {
        if i == 0 {
            self.frame += 1;
            self.counts.frames += 1;
            self.plans[slot] = Plan::default();
            if self.texture != seen.texture {
                self.texture = seen.texture;
                self.held = [None; CASCADES];
            }
        }
        let frame = self.frame;
        if seen.texture.1 == 0 {
            self.held[i] = None;
            return None;
        }
        if !self.paused && !its_turn(i, frame) {
            match self.hold(i, new, seen) {
                Ok(at) => {
                    let held = self.held[i].as_mut().expect("held");
                    held.axes = seen.axes;
                    self.plans[slot].placed[i] = held.placed;
                    self.plans[slot].held |= 1 << i;
                    self.counts.held += 1;
                    return Some(at);
                }
                Err(why) => self.counts.whys[why as usize] += 1,
            }
        }
        self.held[i] = Some(Held { radius: new.radius, drawn_axes: seen.axes, axes: seen.axes, placed: frame });
        self.plans[slot].placed[i] = frame;
        None
    }

    fn hold(&self, i: usize, new: Sphere, seen: &Seen) -> Result<Sphere, Why> {
        let held = self.held[i].as_ref().ok_or(Why::New)?;
        let [x, y, z, centre] = seen.snapped;
        // The title's record is of the place we know: taken to whole texels in those axes.
        let of = [held.axes[0], held.axes[1].map(|v| -v), held.axes[2].map(|v| -v)];
        if !(turned(&[x, y, z], &of) < 1e-4 && centre.iter().all(|v| v.is_finite())) {
            return Err(Why::OtherWay);
        }
        // By this angle a point at the cascade's border moves a quarter of a texel.
        if !(turned(&seen.axes, &held.drawn_axes) < 0.5 / f32::from(seen.texture.1)) {
            return Err(Why::Turned);
        }
        if !((new.radius - held.radius).abs() <= GROWN * held.radius) {
            return Err(Why::Zoomed);
        }
        let away = [0, 1, 2].map(|k| new.centre[k] - centre[k]);
        if ![x, y, z].iter().all(|&axis| dot(away, axis).abs() <= MOVED * held.radius) {
            return Err(Why::Moved);
        }
        let into = INTO_TEXEL * 2.0 * held.radius / f32::from(seen.texture.1);
        Ok(Sphere { centre: [0, 1, 2].map(|k| centre[k] + into * (x[k] + y[k])), radius: held.radius })
    }

    /// The cascades to leave out of the frame drawn from set `slot`, of those the title draws
    /// (`bits`). `kept`: the depth texture holds what was drawn into it; `generation`: which
    /// texture it is; `others`: how often others wrote it. The frame's first caller decides, for all its threads: what the title
    /// clears depends on it.
    fn left_out(&mut self, slot: usize, bits: u8, kept: bool, generation: u32, others: u32) -> u8 {
        if let Some(out) = self.plans[slot].left_out {
            return out;
        }
        let written = others != self.others;
        self.counts.written += u64::from(written && self.last_out != 0);
        let emptied = generation != self.generation;
        if !kept || written || emptied {
            (self.generation, self.others) = (generation, others);
            self.in_texture = [0; CASCADES];
        }
        let plan = self.plans[slot];
        let mut out = 0;
        for i in 0..CASCADES {
            let bit = 1 << i;
            if bits & bit == 0 {
                self.in_texture[i] = 0;
            } else if plan.held & bit != 0 && plan.placed[i] != 0 && self.in_texture[i] == plan.placed[i] {
                out |= bit;
            } else {
                self.in_texture[i] = plan.placed[i];
            }
        }
        self.counts.left_out += u64::from(out.count_ones());
        self.counts.with_sun += 1;
        if out == 0 {
            let why = match (kept, written, emptied) {
                (false, ..) => Whole::NotKept,
                (_, true, _) => Whole::Written,
                (.., true) => Whole::Emptied,
                _ => Whole::Places,
            };
            self.counts.whole += 1;
            self.counts.wholes[why as usize] += 1;
        }
        self.plans[slot].left_out = Some(out);
        self.last_out = out;
        out
    }
}

static TITLE: OnceLock<(Cascades, usize)> = OnceLock::new();
static TURNS: Mutex<Option<Turns>> = Mutex::new(None);
static DRAW: AtomicUsize = AtomicUsize::new(0);
static NO_CASCADES: AtomicUsize = AtomicUsize::new(0);

type Place = extern "system" fn(*mut [f32; 4], *mut [f32; 4], *mut [f32; 4], usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize) -> usize;

/// What the title has of cascade `i` now.
///
/// # Safety
/// On the title's update thread, inside its placing of the cascades.
unsafe fn seen(t: &Cascades, base: usize, i: usize) -> Seen {
    // SAFETY: the title's own data at the addresses of this build, by contract.
    unsafe {
        let row = |at: usize| {
            let v = (at as *const [f32; 4]).read();
            [v[0], v[1], v[2]]
        };
        let axes = [0, 16, 32].map(|k| row(base + t.axes + k));
        let snapped = [0, 16, 32, 48].map(|k| row(base + t.snapped + 64 * i + k));
        let other = matches!(((base + t.fitted) as *const u32).read(), 1 | 2)
            || ((base + t.mode) as *const u16).read() & t.mode_bits != 0;
        let target = ((base + t.targets) as *const usize).add(usize::from(((base + t.target) as *const u8).read())).read();
        let texture = if other || target == 0 { 0 } else { ((target + t.texture_at) as *const usize).read() };
        let width = if texture == 0 { 0 } else { ((texture + t.width_at) as *const u16).read() };
        Seen { axes, snapped, texture: (texture, width) }
    }
}

/// In place of the title's call that places a cascade.
#[allow(clippy::too_many_arguments)]
extern "system" fn placed(
    sphere: *mut [f32; 4], least: *mut [f32; 4], most: *mut [f32; 4], a4: usize, a5: usize, a6: usize, a7: usize, a8: usize,
    a9: usize, a10: usize, a11: usize, a12: usize, a13: usize, cascade: usize, a15: usize, a16: usize,
) -> usize {
    let Some((t, base)) = TITLE.get() else { return 0 };
    // SAFETY: the function the title's call names, with its arguments.
    let result = unsafe {
        let original: Place = std::mem::transmute(base + t.place);
        original(sphere, least, most, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, cascade, a15, a16)
    };
    let i = cascade as u32 as usize;
    if i >= CASCADES {
        return result;
    }
    // SAFETY: the title's update thread, in its loop over the cascades; the three are its locals.
    unsafe {
        let seen = seen(t, *base, i);
        let slot = usize::from(((base + t.slot) as *const u8).read() & 1);
        let [x, y, z, radius] = sphere.read_unaligned();
        let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        let turns = turns.get_or_insert_with(Turns::default);
        turns.paused = larp_gpu::keptatlas::paused();
        if let Some(at) = turns.place(i, slot, Sphere { centre: [x, y, z], radius }, &seen) {
            let [x, y, z] = at.centre;
            sphere.write_unaligned([x, y, z, at.radius]);
            least.write_unaligned([x - at.radius, y - at.radius, z - at.radius, 0.0]);
            most.write_unaligned([x + at.radius, y + at.radius, z + at.radius, 2.0 * at.radius]);
        }
        if i == 0 && (turns.counts.frames == 300 || turns.counts.frames.is_multiple_of(1800)) {
            said(&turns.counts, larp_gpu::keptatlas::known());
        }
    }
    result
}

fn said(c: &Counts, known: bool) {
    let of = |n: u64| n as f64 * 100.0 / c.with_sun.max(1) as f64;
    tracing::info!(
        "sun cascades in turns: {} frames, {} of them with sun shadows: {:.0} left out in 100 of these (150 at most), {:.1} % of them drawn whole; \
         drawn out of turn: new {}, moved {}, zoom {}, sun {}, placed otherwise {}; written by others {}; \
         frames drawn whole because the depth texture is not kept {}{}, others wrote it {}, it was new or emptied {}, no \
         cascade was held in it {}",
        c.frames,
        c.with_sun,
        of(c.left_out),
        of(c.whole),
        c.whys[0],
        c.whys[1],
        c.whys[2],
        c.whys[3],
        c.whys[4],
        c.written,
        c.wholes[Whole::NotKept as usize],
        if known { "" } else { " (no cascade was seen to be drawn into it)" },
        c.wholes[Whole::Written as usize],
        c.wholes[Whole::Emptied as usize],
        c.wholes[Whole::Places as usize],
    );
}

/// The title's drawing of one cascade: the bits of those left out are cleared before it looks.
extern "system" fn draws(phase: usize, cascade: usize, third: usize) -> usize {
    if let Some((t, base)) = TITLE.get() {
        // SAFETY: the phase the title draws and its render state, at this build's offsets. Every
        // thread that draws a cascade of the frame clears the same bits before it reads them.
        unsafe {
            let slot = usize::from(((base + t.slot) as *const u8).read() & 1) ^ 1;
            let bits = std::sync::atomic::AtomicU8::from_ptr((phase + t.drawn_bits) as *mut u8);
            let mut turns = TURNS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(turns) = turns.as_mut() {
                let before = turns.counts.written;
                let out = turns.left_out(
                    slot,
                    bits.load(Ordering::Acquire),
                    larp_gpu::keptatlas::ready(),
                    larp_gpu::keptatlas::generation(),
                    larp_gpu::keptatlas::others(),
                );
                let times = turns.counts.written;
                if times != before && times.is_power_of_two() {
                    tracing::warn!(
                        times,
                        "sun cascades in turns: something other than the cascades' passes wrote their depth texture in a frame that left one out: all are drawn in the next"
                    );
                }
                bits.fetch_and(!out, Ordering::AcqRel);
            }
        }
    }
    // SAFETY: stored before the detour could be reached; the title's own arguments.
    let original: extern "system" fn(usize, usize, usize) -> usize = unsafe { std::mem::transmute(DRAW.load(Ordering::Acquire)) };
    larp_gpu::keptatlas::drawing(|| original(phase, cascade, third))
}

/// The title's pass in place of the cascades' in a frame without sun shadows.
extern "system" fn draws_none(phase: usize, second: usize, third: usize) -> usize {
    // SAFETY: stored before the detour could be reached; the title's own arguments.
    let original: extern "system" fn(usize, usize, usize) -> usize =
        unsafe { std::mem::transmute(NO_CASCADES.load(Ordering::Acquire)) };
    larp_gpu::keptatlas::no_cascades(|| original(phase, second, third))
}

/// Puts the hooks in. Before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    if !larp_gpu::keptatlas::on() {
        return;
    }
    let Some(t) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.cascades) else {
        tracing::warn!("sun cascades in turns: not known for this build of the title; all are drawn every frame");
        return;
    };
    let (t, _) = TITLE.get_or_init(|| (*t, base));
    // The placing last: the others alone leave nothing out.
    // SAFETY: the table is for this exact image (its hash), mapped at `base`; the bytes are
    // compared before they are replaced, and no title code runs yet.
    let done = unsafe {
        let n = &t.no_cascades;
        larp_loader::detour(base + n.rva, n.entry, n.rip_relative, draws_none as *const () as usize, &NO_CASCADES)
            .and_then(|()| larp_loader::detour(base + t.draw.rva, t.draw.entry, t.draw.rip_relative, draws as *const () as usize, &DRAW))
            .and_then(|()| larp_loader::call_site(base + t.places.rva, &t.places.bytes, placed as *const () as usize))
    };
    match done {
        Ok(()) => tracing::info!("sun cascades: the far ones drawn in turns (LARP_CASCADE_TURNS=1)"),
        Err(e) => tracing::warn!("sun cascades in turns: a hook was not placed: {e}; all are drawn every frame"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: u16 = 1280;

    /// The title's side: it takes each place to whole texels from the one before, as it does.
    struct Title {
        turns: Turns,
        axes: Axes,
        snapped: [[V3; 4]; CASCADES],
        texture: (usize, u16),
        others: u32,
        frame: usize,
    }

    fn axes(angle: f32) -> Axes {
        let (s, c) = angle.sin_cos();
        // The light from above and aside; the first axis level.
        let z = [0.6 * c, 0.6 * s, 0.8];
        let x = [-s, c, 0.0];
        let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
        [x, y, z]
    }

    impl Title {
        fn new() -> Self {
            Self { turns: Turns::default(), axes: axes(0.3), snapped: [[[0.0; 3]; 4]; CASCADES], texture: (0x1000, WIDTH), others: 0, frame: 0 }
        }

        /// A frame: the cascades' centres as the camera has them, the places used, and those left out.
        fn frame(&mut self, spheres: [Sphere; CASCADES]) -> ([Sphere; CASCADES], u8) {
            let slot = self.frame & 1;
            self.frame += 1;
            let mut used = spheres;
            for i in 0..CASCADES {
                let seen = Seen { axes: self.axes, snapped: self.snapped[i], texture: self.texture };
                let s = self.turns.place(i, slot, spheres[i], &seen).unwrap_or(spheres[i]);
                let [mx, my, mz, m] = self.snapped[i];
                let d = [0, 1, 2].map(|k| s.centre[k] - m[k]);
                let t = 2.0 * s.radius / f32::from(WIDTH);
                let (a, b, c) = ((dot(d, mx) / t).floor() * t, (dot(d, my) / t).floor() * t, dot(d, mz));
                let centre = if mx == [0.0; 3] { s.centre } else { [0, 1, 2].map(|k| m[k] + a * mx[k] + b * my[k] + c * mz[k]) };
                self.snapped[i] = [self.axes[0], self.axes[1].map(|v| -v), self.axes[2].map(|v| -v), centre];
                used[i] = Sphere { centre, radius: s.radius };
            }
            let out = self.turns.left_out(slot, 0xF, true, 1, self.others);
            (used, out)
        }
    }

    const RADII: [f32; CASCADES] = [3.0, 8.0, 30.0, 150.0];

    /// The cascades of a camera at `at` that looks along `yaw`: each ahead of it by its radius.
    fn round(at: V3, yaw: f32) -> [Sphere; CASCADES] {
        RADII.map(|radius| Sphere { centre: [at[0] + radius * yaw.cos(), at[1] + radius * yaw.sin(), at[2]], radius })
    }

    const FAR: V3 = [-3210.5, 4870.25, 61.0];

    #[test]
    fn turns_share_the_far_cascades_out_evenly() {
        // The city's cost of each, ms: 0.17, 0.39, 0.78, 0.12.
        let cost = [0.17, 0.39, 0.78, 0.12];
        let of = |frame| (0..CASCADES).filter(|&i| its_turn(i, frame)).map(|i| cost[i]).sum::<f64>();
        let (even, odd): (f64, f64) = (of(2), of(3));
        assert!((even - odd).abs() < 0.3 && even < 1.0 && odd < 1.0, "{even} {odd}");
        for i in 0..CASCADES {
            assert!(its_turn(i, 8) || its_turn(i, 9));
        }
    }

    #[test]
    fn a_held_cascade_stays_at_the_place_it_was_drawn_for() {
        let mut t = Title::new();
        let mut drawn: [Option<Sphere>; CASCADES] = [None; CASCADES];
        let mut left_out = 0;
        for f in 0..400 {
            // A walk with a slow turn, and the sun moving with it.
            let s = f as f32;
            t.axes = axes(0.3 + s * 4e-5);
            let (used, out) = t.frame(round([FAR[0] + 0.05 * s, FAR[1] + 0.02 * s, FAR[2]], s * 0.004));
            for i in 0..CASCADES {
                if out & (1 << i) == 0 {
                    drawn[i] = Some(used[i]);
                    continue;
                }
                left_out += 1;
                let was = drawn[i].expect("drawn before");
                assert_eq!(was.radius, used[i].radius);
                let texel = 2.0 * was.radius / f32::from(WIDTH);
                for k in 0..3 {
                    assert!((was.centre[k] - used[i].centre[k]).abs() < (0.1 * texel).max(0.0021), "cascade {i} frame {f}: {was:?} {used:?}");
                }
            }
            assert_eq!(out & 1, 0, "the nearest is drawn every frame");
        }
        assert!(left_out >= 590, "{left_out}");
    }

    /// Frames of 200 all of whose cascades were drawn, and cascades drawn out of turn, at 30 fps.
    fn ride(speed: f32, turn: f32) -> (usize, u64) {
        let mut t = Title::new();
        let mut whole = 0;
        for f in 0..204 {
            let s = f as f32 / 30.0;
            let (_, out) = t.frame(round([FAR[0] + speed * s, FAR[1], FAR[2]], turn.to_radians() * s));
            whole += usize::from(f >= 4 && out == 0);
        }
        (whole, t.turns.counts.whys.iter().sum::<u64>() - t.turns.counts.whys[Why::New as usize])
    }

    #[test]
    fn a_fast_ride_with_a_turning_camera_draws_no_frame_whole() {
        // Metres and degrees a second.
        assert_eq!(ride(1.5, 60.0), (0, 0));
        assert_eq!(ride(40.0, 90.0), (0, 0));
        assert_eq!(ride(50.0, 0.0), (0, 0));
        // Very fast: the second cascade is drawn every frame, the far ones still take turns.
        let (whole, out_of_turn) = ride(80.0, 0.0);
        assert!(whole == 0 || whole <= 102, "{whole}");
        assert!((95..=105).contains(&out_of_turn), "{out_of_turn}");
    }

    #[test]
    fn a_cut_a_sun_that_jumps_and_a_zoom_draw_what_they_touch_once() {
        let mut t = Title::new();
        for _ in 0..6 {
            t.frame(round(FAR, 0.0));
        }
        assert_ne!(t.frame(round(FAR, 0.0)).1, 0);
        // A cut to another place.
        let there = [FAR[0] + 900.0, FAR[1], FAR[2]];
        assert_eq!(t.frame(round(there, 0.0)).1, 0);
        assert_ne!(t.frame(round(there, 0.0)).1, 0);
        // The clock set forward.
        t.axes = axes(0.9);
        assert_eq!(t.frame(round(there, 0.0)).1, 0);
        assert_ne!(t.frame(round(there, 0.0)).1, 0);
        // Another field of view.
        let zoomed = round(there, 0.0).map(|s| Sphere { radius: s.radius * 0.8, ..s });
        assert_eq!(t.frame(zoomed).1, 0);
        assert_ne!(t.frame(zoomed).1, 0);
    }

    /// Turned off and on within a run: all drawn from the next placing on, each where the camera has
    /// it, and turns again after, over what was drawn meanwhile.
    #[test]
    fn turns_can_be_paused_within_a_run() {
        let mut t = Title::new();
        for _ in 0..6 {
            t.frame(round(FAR, 0.0));
        }
        t.turns.paused = true;
        for f in 0..5 {
            let at = round([FAR[0] + 0.3 * f as f32, FAR[1], FAR[2]], 0.0);
            let (used, out) = t.frame(at);
            assert_eq!(out, 0, "{f}");
            for (u, a) in used.iter().zip(at) {
                assert!((u.centre[0] - a.centre[0]).abs() < 4.0 * a.radius / f32::from(WIDTH) + 0.01, "{u:?} {a:?}");
            }
        }
        t.turns.paused = false;
        // (each cascade left out stays where it was last drawn, by the pause or since)
        let there = round([FAR[0] + 1.5, FAR[1], FAR[2]], 0.0);
        let mut drawn = [None::<Sphere>; CASCADES];
        for f in 0..6 {
            let (used, out) = t.frame(there);
            assert_ne!(out, 0, "{f}");
            for i in 0..CASCADES {
                if out & (1 << i) == 0 {
                    drawn[i] = Some(used[i]);
                } else if let Some(was) = drawn[i] {
                    let close = (0.2 * was.radius / f32::from(WIDTH)).max(0.0021);
                    assert!((0..3).all(|k| (was.centre[k] - used[i].centre[k]).abs() < close), "{f} {i}: {was:?} {:?}", used[i]);
                }
            }
        }
    }

    #[test]
    fn nothing_is_left_out_unless_the_texture_holds_it() {
        let mut t = Title::new();
        for _ in 0..5 {
            t.frame(round(FAR, 0.0));
        }
        let place = |t: &mut Title, slot: usize| {
            for (i, &s) in round(FAR, 0.0).iter().enumerate() {
                let seen = Seen { axes: t.axes, snapped: t.snapped[i], texture: t.texture };
                t.turns.place(i, slot, s, &seen);
            }
        };
        // The texture is another one, or does not keep: all drawn, although held.
        place(&mut t, 1);
        assert_ne!(t.turns.plans[1].held, 0);
        assert_eq!(t.turns.left_out(1, 0xF, true, 2, 0), 0);
        place(&mut t, 0);
        assert_eq!(t.turns.left_out(0, 0xF, false, 2, 0), 0);
        // The title drew no cascade for a frame (no sun): what is held is not there.
        place(&mut t, 1);
        assert_eq!(t.turns.left_out(1, 0, true, 2, 0), 0);
        place(&mut t, 0);
        assert_eq!(t.turns.left_out(0, 0xF, true, 2, 0), 0);
        place(&mut t, 1);
        assert_ne!(t.turns.left_out(1, 0xF, true, 2, 0), 0);
    }

    #[test]
    fn what_others_write_has_the_next_frames_drawn_whole() {
        let mut t = Title::new();
        for _ in 0..5 {
            t.frame(round(FAR, 0.0));
        }
        assert_ne!(t.frame(round(FAR, 0.0)).1, 0);
        // Once, while a cascade was left out: said, one whole frame, then turns again.
        t.others += 1;
        assert_eq!(t.frame(round(FAR, 0.0)).1, 0);
        assert_eq!(t.turns.counts.written, 1);
        assert_ne!(t.frame(round(FAR, 0.0)).1, 0);
        // In every frame: whole as long as it goes on, said once.
        for _ in 0..6 {
            t.others += 3;
            assert_eq!(t.frame(round(FAR, 0.0)).1, 0);
        }
        assert_eq!(t.turns.counts.written, 2);
        assert_ne!(t.frame(round(FAR, 0.0)).1, 0);
        assert_eq!(t.turns.counts.wholes[Whole::Written as usize], 7);
        assert_eq!(t.turns.counts.with_sun, t.turns.counts.frames);
        assert_eq!(t.turns.counts.wholes.iter().sum::<u64>(), t.turns.counts.whole);
    }

    #[test]
    fn all_threads_of_a_frame_leave_the_same_out() {
        let mut t = Title::new();
        for _ in 0..5 {
            t.frame(round(FAR, 0.0));
        }
        let (_, out) = t.frame(round(FAR, 0.0));
        let slot = (t.frame - 1) & 1;
        for bits in [0xF, 0xF & !out] {
            assert_eq!(t.turns.left_out(slot, bits, true, 1, 0), out);
        }
    }

    #[test]
    fn another_texture_or_another_way_to_place_starts_over() {
        let mut t = Title::new();
        for _ in 0..5 {
            t.frame(round(FAR, 0.0));
        }
        t.texture = (0x2000, 2048);
        assert_eq!(t.frame(round(FAR, 0.0)).1, 0);
        t.texture = (0, 0);
        for _ in 0..4 {
            assert_eq!(t.frame(round(FAR, 0.0)).1, 0);
        }
        // The record of the last place is not in our axes: placed by a scene.
        let mut t = Title::new();
        for _ in 0..5 {
            t.frame(round(FAR, 0.0));
        }
        t.snapped = t.snapped.map(|m| [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], m[3]]);
        assert_eq!(t.frame(round(FAR, 0.0)).1, 0);
    }
}

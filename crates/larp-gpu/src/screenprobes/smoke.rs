//! Where the light of smoke, dust and cars' glass comes from our rooms' probes (`LARP_SMOKE_ROOMS`, `world_smoke` of
//! `swrt_world.hlsli`), so that its hold (`crate::ambient`, `Held::Particles`) can go there.
//!
//! The title lights them by a coarse volume before the camera. In a room it takes that light from its world probes with a room's
//! number (`CS_Alpha_Schedule` lists only the places without one for a ray); elsewhere from a ray, which without ray tracing finds
//! nothing and brings the sky. That sky lit dust in rooms as white specks and lay over rooms at night as a blue haze, so all of the
//! volume is held under twice the light of what the screen shows there. Since then our rays fill the rooms' world probes, and the hold
//! takes from a right light: dust before a dark wall is as dark as the wall. So a pass behind the title's light for that volume says
//! where every room's probe a place takes its light from is ours, and since how many frames; the hold goes there bit by bit, for
//! what the title keeps from the frames before may still be the sky. Everywhere else, and in every frame our rays are away, it stays.
use super::places::{CELLS_A_LEVEL, Kind, LEVELS_LEAST, Place};
use super::rays::{SHADED, wait};
use super::world::{ALL, ANEW, CELLS, Passes, ROOT_READ, ROOT_WRITTEN};
use super::*;
use crate::draw::State;

const CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/world_smoke.dxil"));
/// `CS_ShadeAlpha`: the light of the volume, before the title's filters.
pub(crate) const LIGHTS: &str = "b80cd30e37e3fa05";
/// The places of the volume there is room for (`SMOKE_MOST`).
const MOST: u32 = 32768;
pub(super) const PLACES: [Place; 3] = [
    Place(0, 20, Kind::Read, 0, 0x734, "frame's constants"),
    Place(0, 37, Kind::Read, 0, LEVELS_LEAST * CELLS_A_LEVEL * 4, "world probes' table"),
    Place(1, 7, Kind::Constants, 0, 0x38, "camera's rows"),
];
static MISSING: places::Missing = places::Missing::new();
const PASS: &str = "smoke in rooms";
const SO: &str = "its light is held as without LARP_SMOKE_ROOMS then";

/// What holds where `LARP_SMOKE_ROOMS` is not set.
const DEFAULT: bool = false;
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = larp_core::switch::on_or("LARP_SMOKE_ROOMS", DEFAULT);
        if on {
            tracing::info!("smoke in rooms: its light is not held where the title takes it from world probes our rays filled (LARP_SMOKE_ROOMS=0: held everywhere)");
        }
        on
    })
}

struct Made {
    pipe: ID3D12PipelineState,
    /// A word a place: the frame, and what [`Made::pipe`] found.
    marks: ID3D12Resource,
}
impl Made {
    fn new(device: &ID3D12Device, t: &Passes) -> windows::core::Result<Made> {
        Ok(Made { pipe: crate::pipeline::ours_compute(device, &t.root, &t.root_bytes, CODE)?, marks: stateless(device, u64::from(MOST) * 4)? })
    }
    /// The pass, with the title's buffers by address in the order of [`PLACES`]; `cells`: how many the table has.
    ///
    /// # Safety
    /// An open list; live buffers, and a table of the pass's heap.
    unsafe fn record(&self, t: &Passes, l: &ID3D12GraphicsCommandList, heap: (&ID3D12DescriptorHeap, u64), [grid, table, camera]: [u64; 3], (frame, anew, cells): (u32, u32, u32)) {
        // SAFETY: the caller's.
        unsafe {
            let views = [
                (ROOT_READ, camera),
                (ROOT_READ + 1, grid),
                (ROOT_READ + 3, table),
                (ROOT_WRITTEN, self.marks.GetGPUVirtualAddress()),
                (ROOT_WRITTEN + 2, t.own.GetGPUVirtualAddress()),
            ];
            t.bind(l, heap, &views, (frame, 0, anew, cells));
            l.SetPipelineState(&self.pipe);
            l.Dispatch(MOST / 64, 1, 1);
        }
    }
}
static MADE: OnceLock<Option<Made>> = OnceLock::new();
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Made {}
// SAFETY: as above.
unsafe impl Sync for Made {}

/// The title's light for the volume was recorded into `list` (`crate::ambient`).
pub(crate) fn lit(list: &HostList, state: &mut State, views: &Views) {
    if !on() || !crate::swrttitle::on() || !crate::swrtworld::on() || !world::goes_on() {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let device = &host.device;
    let (Some(pass), Some(t)) = (pass(device), world::passes(device)) else { return };
    let made = MADE.get_or_init(|| Made::new(device, t).map_err(|e| tracing::error!("{PASS}: its program could not be made ({e}); {SO}")).ok());
    let Some(made) = made.as_ref() else { return };
    let of = |k: usize| MISSING.or_say(places::words_at(list, views, &PLACES[k]), &PLACES[k], PASS, SO);
    let (Some(grid), Some(table), Some(camera)) = (of(0), of(1), of(2)) else { return };
    let Ok(list7) = list.list().cast::<ID3D12GraphicsCommandList7>() else { return };
    let (_, views) = pass.table_for(list, device);
    // SAFETY: an open list; live buffers, which it keeps below.
    unsafe {
        wait(&list7, ALL, ALL);
        crate::cardzones::own(list, "layer: smoke in rooms");
        let at = [grid.gpu(), table.gpu(), camera.gpu()];
        made.record(t, &list.list(), (&pass.heap_of(views), views), at, (crate::frame::current() as u32, ANEW.load(Relaxed) as u32, places::entries(&[(table.len, 4)], CELLS)));
        wait(&list7, SHADED, ALL);
    }
    for b in [&made.marks, &t.own, &t.spare] {
        list.keep(b);
    }
    for w in [&grid, &table, &camera] {
        list.hold_copy(&w.shadow);
    }
    state.after_foreign(list);
}

/// The marks for a volume of `places`, for its hold, which believes only those of the last frames.
pub(crate) fn marks(places: u32) -> Option<&'static ID3D12Resource> {
    if !on() || places > MOST {
        return None;
    }
    MADE.get()?.as_ref().map(|m| &m.marks)
}

#[cfg(test)]
mod tests {
    use super::super::worldcache::tests::Card;
    use super::*;
    use crate::screenprobes::worldcache::tests::bytes32;

    const SIZE: [u32; 3] = [32, 16, 64];
    /// Metres of the first slices, and the doublings a slice.
    const DEEP: [f32; 2] = [0.5, 0.0686];
    const EYE: [f32; 3] = [100.2, 200.3, 10.1];
    const FRAME: u32 = 5000;
    /// What the screen's surfaces about every place have, and the sky.
    const NEAR: f32 = 0.05;
    const SKY: f32 = 1.0;

    /// A cell of the probes' grid: its room (0: none), its true light, and whether our rays filled it (else it holds the sky).
    #[derive(Clone, Copy, PartialEq, Debug)]
    struct Cell(u32, f32, bool);
    /// Eight by eight by four cells of 1.5 x 1.5 x 1 m, the camera in the lit room, looking along y: that room to 4.5 m, behind it a dark
    /// one to the left, the street by night in the middle (a doorway between), and to the right a room whose probes nobody filled.
    fn cell(c: [i32; 3]) -> Option<Cell> {
        if (0..3).any(|k| c[k] < 0 || c[k] >= [8, 8, 4][k]) {
            return None;
        }
        Some(match (c[0], c[1]) {
            (_, 0..4) => Cell(7, 4.0, true),
            (0..3, _) => Cell(9, 0.01, true),
            (3..5, _) => Cell(0, 0.02, true),
            _ => Cell(12, 0.03, false),
        })
    }
    fn middle(c: [i32; 3]) -> [f32; 3] {
        [1.5 * c[0] as f32 - 2.25, 1.5 * c[1] as f32 - 0.75, c[2] as f32]
    }
    fn place(i: usize) -> [usize; 3] {
        let [w, h, _] = SIZE.map(|n| n as usize);
        [i % w, i / w % h, i / (w * h)]
    }
    fn about(i: usize) -> Vec<Cell> {
        let [x, y, z] = place(i).map(|k| k as f32 + 0.5);
        let d = DEEP[0] * ((DEEP[1] * z).exp2() - 1.0);
        let p = [d * (x / 16.0 - 1.0), d, d * 0.5 * (1.0 - y / 8.0)];
        let first = [(p[0] + 3.0) / 1.5 - 0.5, (p[1] + 1.5) / 1.5 - 0.5, p[2] + 0.5 - 0.5].map(|v| v.floor() as i32);
        if [(p[0] - 3.0).abs() / 6.0, (p[1] - 4.5).abs() / 6.0, (p[2] - 1.5).abs() / 2.0].iter().any(|v| *v > 1.0) {
            return vec![];
        }
        (0..8).filter_map(|k| cell([first[0] + (k >> 2), first[1] + (k >> 1 & 1), first[2] + (k & 1)])).collect()
    }
    /// The title's light there (rooms' probes alone where there is one), and the true one.
    fn light(i: usize) -> (f32, f32) {
        let all = about(i);
        let rooms: Vec<_> = all.iter().filter(|c| c.0 != 0).copied().collect();
        let of = if rooms.is_empty() { all } else { rooms };
        let mean = |f: &dyn Fn(&Cell) -> f32| of.iter().map(f).sum::<f32>() / of.len().max(1) as f32;
        if of.is_empty() { (SKY, NEAR) } else { (mean(&|c| if c.2 { c.1 } else { SKY }), mean(&|c| c.1)) }
    }
    /// Whether a room's probe is there, and whether all of those are filled.
    fn filled(i: usize) -> (bool, bool) {
        let rooms: Vec<_> = about(i).into_iter().filter(|c| c.0 != 0).collect();
        (!rooms.is_empty(), !rooms.is_empty() && rooms.iter().all(|c| c.2))
    }
    fn beside(i: usize) -> Vec<usize> {
        let [w, h, d] = SIZE.map(|n| n as usize);
        let [x, y, z] = place(i);
        let mut out = vec![];
        for (at, n, step) in [(x, w, 1), (y, h, w), (z, d, w * h)] {
            out.extend((at > 0).then(|| i - step));
            out.extend((at + 1 < n).then(|| i + step));
        }
        out
    }

    /// The marks and the hold together over a made house, by the programs of play: a lit room before a dark wall keeps its smoke's light, a
    /// dark one and a doorway have no more than their own; the street by night and a room that is not filled are held as before.
    fn the_volume(card: Card, play: bool) {
        let t = Passes::new(&card.device, world::tests::code(play)).expect("the programs");
        let made = Made::new(&card.device, &t).expect("the program");
        let mut grid = vec![0u32; 0x734 / 4];
        let mut put = |at: usize, v: &[u32]| grid[at / 4..][..v.len()].copy_from_slice(v);
        put(944, &EYE.map(f32::to_bits));
        put(0x3ec, &SIZE);
        put(0x3f8, &DEEP.map(f32::to_bits));
        put(0x408, &[8, 4]);
        put(0x410, &[3.0f32, 4.5, 1.5, 6.0].map(f32::to_bits));
        put(0x46c, &[2.0f32.to_bits()]);
        // (The grid has five levels, the table room for three: the fourth, which lies about all there is, is not asked for.)
        put(0x410 + 48, &[0.0f32, 0.0, 0.0, 1e4].map(f32::to_bits));
        put(0x46c + 48, &[1e4f32.to_bits()]);
        put(0x72c, &[5]);
        let mut camera = vec![0u32; 16];
        camera[4..7].copy_from_slice(&[1.0f32, 0.0, 0.0].map(f32::to_bits));
        camera[7..10].copy_from_slice(&[0.0f32, 0.0, 1.0].map(f32::to_bits));
        camera[10..13].copy_from_slice(&[0.0f32, 0.5, 0.0].map(f32::to_bits));
        let mut table = vec![u32::MAX; 256 * 5];
        table[256 * 3..].fill(7 << 17);
        let tags_at = 12480 + 128 * 16 + 128 * 256 * 12;
        // SAFETY: a plain query.
        let mut own = vec![0u32; (unsafe { t.own.GetDesc() }.Width / 4) as usize];
        for k in 0..256i32 {
            let c = [k / 32, k / 4 % 8, k % 4];
            let what = cell(c).unwrap();
            table[k as usize] = k as u32 | what.0 << 17;
            if what.2 {
                let m = middle(c);
                let n: [i32; 3] = std::array::from_fn(|a| ((m[a] + EYE[a]) / [1.5, 1.5, 1.0][a]).floor() as i32);
                let name = 1u32 << 31 | (n[0] as u32 & 1023) << 18 | (n[1] as u32 & 1023) << 8 | (n[2] as u32 & 255);
                let set = (tags_at + (name.wrapping_mul(0x9e37_79b1) >> 20 & 4095) as usize * 32) / 4;
                let k = (0..4).find(|k| own[set + k * 2] == 0).expect("a free place");
                (own[set + k * 2], own[set + k * 2 + 1]) = (name, 1);
            }
        }
        let filled_own = card.buffer(&bytes32(&own));
        let nobodys = card.buffer(&bytes32(&vec![0; own.len()]));
        let [grid, camera, table] = [&grid, &camera, &table].map(|w| card.buffer(&bytes32(w)));
        let level = card.input(&crate::ambient::level_of(|_| NEAR));
        let places = (SIZE[0] * SIZE[1] * SIZE[2]) as usize;
        let titles: Vec<f32> = (0..places).map(|i| light(i).0).collect();
        // A run of frames, then what the hold leaves of the title's light.
        let marks = |frames: std::ops::Range<u32>, own: &ID3D12Resource, anew: u32, cells: u32| {
            for frame in frames {
                // SAFETY: an open list; live buffers.
                unsafe {
                    card.list.CopyResource(&t.own, own);
                    card.uav_barrier();
                    let (_, views) = card.pass.table(&card.device);
                    made.record(&t, &card.list, (&card.pass.heap_of(views), views), [&grid, &table, &camera].map(|b| b.GetGPUVirtualAddress()), (frame, anew, cells));
                }
                card.run();
            }
        };
        const ROW: usize = 512;
        let texels: Vec<u32> = titles.iter().flat_map(|l| [*l, *l, *l, 1.0].map(f32::to_bits)).collect();
        assert_eq!(ROW, SIZE[0] as usize * 16);
        let up = card.input(&bytes32(&texels));
        let held = |frame: u32, on: bool| -> Vec<f32> {
            let bytes = places as u64 * 16;
            let back = card.made(D3D12_HEAP_TYPE_READBACK, bytes, false, D3D12_RESOURCE_STATE_COPY_DEST);
            // SAFETY: an open list; live buffers; what it uses is kept until it has run; mapped after that.
            unsafe {
                let _kept = crate::ambient::volume_held(&card.device, &card.list, [&up, &back, &level], (SIZE, ROW as u32), on.then_some((&made.marks, frame)));
                card.run();
                let mut p = std::ptr::null_mut();
                back.Map(0, None, Some(&mut p)).expect("mapped");
                let got = std::slice::from_raw_parts(p.cast::<f32>(), places * 4).iter().step_by(4).copied().collect();
                back.Unmap(0, None);
                got
            }
        };
        let near = |a: f32, b: f32| (a - b).abs() <= 2e-3 * b;
        let without = held(FRAME, false);
        assert!(titles.iter().zip(&without).all(|(t, w)| near(*w, t.min(2.0 * NEAR))), "the hold as it was");

        marks(FRAME..FRAME + 1, &filled_own, 0, 256 * 3);
        assert!(held(FRAME, true).iter().zip(&without).all(|(a, b)| *a <= b * 1.12), "one frame opens it by an eighth at most");
        marks(FRAME + 1..FRAME + 40, &filled_own, 0, 256 * 3);
        let now = FRAME + 39;
        let with = held(now, true);
        let words: Vec<u32> = card.read(&made.marks, 0, places as u64 * 4).chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
        let mut kinds = [0usize; 5];
        let mut off = [[0f32; 2]; 5];
        for i in 0..places {
            let (room, ours) = filled(i);
            assert_eq!((words[i] >> 6 & 1 != 0, words[i] & 63), (room, if ours { 32 } else { 0 }), "place {:?}, about it {:?}", place(i), about(i));
            let (titles, truth) = light(i);
            let free = ours && beside(i).into_iter().all(|k| filled(k) != (true, false));
            assert!(near(with[i], if free { titles } else { without[i] }), "place {:?}: {} of {titles}, held {}; free {free}", place(i), with[i], without[i]);
            let all = about(i);
            let kind = match (room, ours) {
                (true, true) if all.iter().any(|c| c.0 == 0) => 2,
                (true, true) => usize::from(all.iter().all(|c| c.0 == 9)),
                (true, false) => 4,
                (false, _) if !all.is_empty() => 3,
                _ => continue,
            };
            kinds[kind] += 1;
            for (o, got) in off[kind].iter_mut().zip([without[i], with[i]]) {
                *o += (got / truth).log2().abs();
            }
        }
        for (k, name) in ["lit room", "dark room", "doorway to the street", "street by night", "room not filled"].iter().enumerate() {
            println!("{name}: {} places, from the true light {:.2} stops held, {:.2} with it", kinds[k], off[k][0] / kinds[k] as f32, off[k][1] / kinds[k] as f32);
            assert!(kinds[k] > 50 && off[k][1] <= off[k][0] * 1.001, "{name}");
        }
        assert!(off[0][1] < 0.1 * off[0][0]);

        // Our rays away: in the third frame without a word the hold is whole, and as well where the probes are no longer ours.
        assert_eq!((held(now + 2, true) == with, held(now + 3, true) == without), (true, true));
        marks(now + 1..now + 5, &nobodys, 0, 256 * 3);
        assert!(held(now + 4, true) == without, "four frames after the light went");
        // A table without room for the level, and one of no length: no place is any probe's, so all is held.
        for cells in [255, 0] {
            marks(now + 5..now + 45, &filled_own, 0, cells);
            assert!(held(now + 44, true) == without, "a table of {cells} cells");
        }
        // A cut: from the start again, though every probe is filled.
        marks(now + 45..now + 90, &filled_own, 0, 256 * 3);
        assert!(held(now + 89, true) == with);
        marks(now + 90..now + 91, &filled_own, now + 90, 256 * 3);
        assert!(held(now + 90, true).iter().zip(&without).all(|(a, b)| *a <= b * 1.12), "after a cut");
    }

    #[test]
    fn smoke_has_the_light_of_filled_rooms_and_no_more() {
        let _one = crate::softdevice::one();
        if CODE.is_empty() {
            eprintln!("built without a dxc; skipped");
            return;
        }
        the_volume(Card::software(), false);
    }
    #[test]
    #[ignore = "needs a D3D12 device: cargo test --release -p larp-gpu --lib -- --ignored screenprobes::smoke"]
    fn the_same_on_the_card() {
        the_volume(Card::new(), true);
    }
    /// The volume's hold and the light it is of are of the title's own programs, and the marks fit it.
    #[test]
    fn the_marks_are_a_word_a_place() {
        assert!(SIZE.iter().product::<u32>() <= MOST);
        let text = include_str!("../swrt_world.hlsli");
        assert!(text.contains(&format!("SMOKE_MOST = {MOST};")) && text.contains("SMOKE_ROOM = 64, SMOKE_LONG = 32;"));
    }
}

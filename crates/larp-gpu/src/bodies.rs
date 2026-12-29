//! Where the title's vehicles and people stand this frame, and how large they are: read from its own pools of them as a list
//! of the frame is recorded, for the shade they throw (`crate::screenprobes::bodyshade`, `LARP_BODY_SHADE`).
//!
//! An entity of the title's names what it is drawn by. That object holds a copy of its matrix for the frame being drawn and
//! the number of the last frame that drew it; an entity's own matrix may be a frame ahead. The model has a box. All of it is
//! read as memory that may be gone (`crate::safecopy::copy_known`), and nothing is called or written.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// Where the title keeps them: offsets in its image, in an entity, in what draws it and in its model (`larp_game::hooks::Bodies` says what each is).
#[derive(Clone, Copy, Debug)]
pub struct Table {
    pub pools: [usize; 2],
    pub kinds: [u8; 2],
    pub frame: usize,
    pub kind: usize,
    pub model: usize,
    pub drawn_by: usize,
    pub matrix: usize,
    pub drawn_in: usize,
    pub index: usize,
    pub location: usize,
    pub box_of_model: usize,
    pub states: usize,
    pub live: usize,
}

static KNOWN: OnceLock<(Table, usize)> = OnceLock::new();

/// Where they are in the image at `base` (`apps/larp`, before the title runs).
pub fn known(table: Table, base: usize) {
    let _ = KNOWN.set((table, base));
}
pub(crate) fn are_known() -> bool {
    #[cfg(test)]
    if STANDING.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
        return true;
    }
    KNOWN.get().is_some()
}
/// Those of a test, in the stead of the title's.
#[cfg(test)]
static STANDING: Mutex<Option<Vec<Body>>> = Mutex::new(None);
#[cfg(test)]
pub(crate) fn stand_for_test(bodies: Vec<Body>) {
    *STANDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(bodies);
}

type V3 = [f32; 3];
pub(crate) fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn from(a: V3, b: V3) -> V3 {
    std::array::from_fn(|k| a[k] - b[k])
}

/// One of them: the middle of its box's foot in the world, its three ways, half its length and width, and its height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Body {
    pub person: bool,
    pub in_room: bool,
    pub at: V3,
    pub ahead: V3,
    pub right: V3,
    pub up: V3,
    pub half: [f32; 2],
    pub height: f32,
}
impl Body {
    /// Whether `p` is within its box, `more` metres wider on every side but the foot.
    fn holds(&self, p: V3, more: f32) -> bool {
        let v = from(p, self.at);
        let up = dot(v, self.up);
        dot(v, self.ahead).abs() < self.half[0] + more && dot(v, self.right).abs() < self.half[1] + more && up > 0.0 && up < self.height + more
    }
}

/// The most of them, the nearest first: a tile of the pass has a bit for each.
pub(crate) const MOST: usize = 32;
/// How far from the camera one still shades, in metres.
pub(crate) const FAR: f32 = 60.0;
/// How far an entity's own place may be from where it is drawn, in metres: it is a frame ahead at most.
const APART: f32 = 8.0;
/// The most slots of a pool looked at.
const SLOTS: usize = 4096;

/// What a look found, for the log.
#[derive(Default, Clone, Debug, PartialEq)]
pub(crate) struct Found {
    pub bodies: Vec<Body>,
    /// Vehicles and people near the camera, those drawn this frame, and those whose size or shape is none we take.
    pub near: [u32; 2],
    pub drawn: [u32; 2],
    pub odd: [u32; 2],
    /// People left out as they sit in a vehicle.
    pub seated: u32,
}

fn bytes<const N: usize>(at: usize) -> Option<[u8; N]> {
    let mut b = [0u8; N];
    (at > 0xffff && crate::safecopy::copy_known(at as *const u8, b.as_mut_ptr(), N)).then_some(b)
}
fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}
fn address(b: &[u8], at: usize) -> usize {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("eight bytes")) as usize
}
fn floats(b: &[u8], at: usize) -> V3 {
    std::array::from_fn(|k| f32::from_bits(word(b, at + 4 * k)))
}
/// A place as the title packs it: metres, and in the fourth word whole sectors of 32 m along x and y.
fn place(b: &[u8], at: usize) -> V3 {
    let (p, sectors) = (floats(b, at), word(b, at + 12));
    [p[0] + f32::from(sectors as i16) * 32.0, p[1] + f32::from((sectors >> 16) as i16) * 32.0, p[2]]
}
/// The three ways of a matrix (right, ahead, up), if they are at right angles and not scaled.
fn ways(b: &[u8], at: usize) -> Option<[V3; 3]> {
    let w: [V3; 3] = std::array::from_fn(|k| floats(b, at + 16 * k));
    let plain = (0..3).all(|k| (dot(w[k], w[k]) - 1.0).abs() < 0.02 && dot(w[k], w[(k + 1) % 3]).abs() < 0.02 && f32::from_bits(word(b, at + 16 * k + 12)).abs() < 0.02);
    plain.then_some(w)
}

/// Those within [`FAR`] metres of `eye` that the frame being recorded draws, the nearest first; `people` too, those that stand.
/// Two passes of a frame ask, on whichever threads record them: the first looks.
pub(crate) fn look(eye: V3, people: bool) -> Option<Arc<Found>> {
    static LAST: Mutex<Option<(u32, V3, Arc<Found>)>> = Mutex::new(None);
    #[cfg(test)]
    if let Some(bodies) = STANDING.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(Arc::new(Found { bodies, ..Default::default() }));
    }
    let (table, base) = KNOWN.get()?;
    let frame = word(&bytes::<4>(base + table.frame)?, 0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((of, at, found)) = last.as_ref()
        && (*of, *at) == (frame, eye)
    {
        return Some(found.clone());
    }
    let began = std::time::Instant::now();
    let found = Arc::new(look_at(table, *base, eye, people)?);
    counted(&found, began.elapsed());
    *last = Some((frame, eye, found.clone()));
    Some(found)
}

/// The looks since the last line of the log: how many, those with some near and none of them drawn, and their time, all and the longest.
static LOOKS: Mutex<(u32, u32, Duration, Duration)> = Mutex::new((0, 0, Duration::ZERO, Duration::ZERO));
fn counted(f: &Found, took: Duration) {
    let mut l = LOOKS.lock().unwrap_or_else(|e| e.into_inner());
    let lost = f.near != [0; 2] && f.drawn == [0; 2];
    *l = (l.0 + 1, l.1 + u32::from(lost), l.2 + took, l.3.max(took));
}
/// Of the looks since the last call; none if there was none.
pub(crate) fn line() -> Option<String> {
    let (looks, lost, all, longest) = std::mem::take(&mut *LOOKS.lock().unwrap_or_else(|e| e.into_inner()));
    (looks > 0).then(|| {
        format!(
            "{looks} looks at the title's vehicles and people, {:.0} us each, {:.0} us the longest; in {lost} some were near and none was drawn",
            all.as_secs_f64() * 1e6 / f64::from(looks),
            longest.as_secs_f64() * 1e6
        )
    })
}

fn look_at(t: &Table, base: usize, eye: V3, people: bool) -> Option<Found> {
    let frame = word(&bytes::<4>(base + t.frame)?, 0);
    let mut found = Found::default();
    for (kind, &pool) in t.pools.iter().enumerate().take(if people { 2 } else { 1 }) {
        let head_at = address(&bytes::<8>(base + pool)?, 0);
        let (Some(head), Some(states), Some(live)) = (bytes::<16>(head_at), bytes::<8>(head_at + t.states), bytes::<4>(head_at + t.live)) else { continue };
        let (states, live) = (address(&states, 0), word(&live, 0));
        let (first, stride, slots) = (address(&head, 0), word(&head, 8) as usize, word(&head, 12) as usize);
        if first == 0 || stride < 0x80 || stride > 0x10000 {
            continue;
        }
        // (An empty slot keeps what was in it. The title asks all these bits of a slot's word before it takes what is there.)
        let in_use = |i: usize| bytes::<4>(states + 4 * i).is_some_and(|w| word(&w, 0) & live == live);
        for at in (0..slots.min(SLOTS)).filter(|&i| in_use(i)).map(|i| first + i * stride) {
            let Some(e) = bytes::<0x80>(at) else { continue };
            if e[t.kind] != t.kinds[kind] || dot(from(place(&e, t.matrix + 0x30), eye), from(place(&e, t.matrix + 0x30), eye)) > (FAR + APART).powi(2) {
                continue;
            }
            found.near[kind] += 1;
            let Some(o) = bytes::<0xD0>(address(&e, t.drawn_by)) else { continue };
            if word(&o, t.drawn_in) != frame || word(&o, t.index) == u32::MAX {
                continue;
            }
            let (there, own) = (place(&o, t.matrix + 0x30), place(&e, t.matrix + 0x30));
            if dot(from(there, own), from(there, own)) > APART * APART {
                continue;
            }
            found.drawn[kind] += 1;
            let of_model = bytes::<0x20>(address(&e, t.model) + t.box_of_model);
            match ways(&o, t.matrix).zip(of_model).and_then(|(w, m)| body(kind == 1, w, there, floats(&m, 0), floats(&m, 0x10))) {
                Some(b) => found.bodies.push(Body { in_room: word(&o, t.location) as i16 >= 0, ..b }),
                None => found.odd[kind] += 1,
            }
        }
    }
    let vehicles: Vec<Body> = found.bodies.iter().filter(|b| !b.person).copied().collect();
    let before = found.bodies.len();
    found.bodies.retain(|b| !b.person || !vehicles.iter().any(|v| v.holds(std::array::from_fn(|k| b.at[k] + b.up[k] * b.height * 0.5), 0.6)));
    found.seated = (before - found.bodies.len()) as u32;
    let away = |b: &Body| dot(from(b.at, eye), from(b.at, eye));
    found.bodies.retain(|b| away(b) < FAR * FAR);
    found.bodies.sort_by(|a, b| away(a).total_cmp(&away(b)));
    found.bodies.truncate(MOST);
    Some(found)
}

/// The body of a model whose box is `lo` to `hi`; none where that is not one of a road vehicle or of someone upright.
fn body(person: bool, [right, ahead, up]: [V3; 3], at: V3, lo: V3, hi: V3) -> Option<Body> {
    let size = from(hi, lo);
    let taken = if person {
        // (Fallen or lying, no standing figure's shade fits.)
        (0.8..2.6).contains(&size[2]) && up[2] > 0.85
    } else {
        // (Wider than a lorry it is an aircraft or a ship; on its side it stands on no wheels.)
        (0.3..3.4).contains(&size[0]) && (1.0..20.0).contains(&size[1]) && (0.4..5.0).contains(&size[2]) && up[2] > 0.5
    };
    if !taken || !at.iter().chain(&lo).chain(&hi).all(|v| v.is_finite()) {
        return None;
    }
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, lo[2]];
    let at = std::array::from_fn(|k| at[k] + right[k] * mid[0] + ahead[k] * mid[1] + up[k] * mid[2]);
    let half = if person { [0.3, 0.3] } else { [size[1] / 2.0, size[0] / 2.0] };
    Some(Body { person, in_room: false, at, ahead, right, up, half, height: size[2] })
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Table = Table { pools: [0, 8], kinds: [2, 3], frame: 16, kind: 0x30, model: 0x20, drawn_by: 0x28, matrix: 0x40, drawn_in: 0x10, index: 0xC0, location: 0xA0, box_of_model: 0x30, states: 0x28, live: 0x30 };
    const FRAME: u32 = 77;

    /// Memory as the title's: `words` by address.
    struct Memory {
        image: Vec<u64>,
        pools: [Vec<u64>; 2],
        slots: [Vec<u8>; 2],
        states: [Vec<u32>; 2],
        held: Vec<Vec<u8>>,
    }
    const STRIDE: usize = 0x100;
    const LIVE: u32 = 0x8001_0000;
    impl Memory {
        fn new() -> Memory {
            let slots = [vec![0u8; STRIDE * 8], vec![0u8; STRIDE * 8]];
            let states = [vec![0u32; 50], vec![0u32; 50]];
            let pools: [Vec<u64>; 2] = std::array::from_fn(|k| vec![slots[k].as_ptr() as u64, STRIDE as u64 | 8 << 32, 0, 0, 0, states[k].as_ptr() as u64, u64::from(LIVE)]);
            let image = vec![pools[0].as_ptr() as u64, pools[1].as_ptr() as u64, u64::from(FRAME)];
            Memory { image, pools, slots, states, held: Vec::new() }
        }
        fn matrix(b: &mut [u8], at: usize, yaw: f32, up: V3, to: V3) {
            let (s, c) = yaw.sin_cos();
            let sectors = [0, 1].map(|k| (to[k] / 32.0).round() as i16);
            let rows = [[c, s, 0.0], [-s, c, 0.0], up, [to[0] - f32::from(sectors[0]) * 32.0, to[1] - f32::from(sectors[1]) * 32.0, to[2]]];
            for (i, row) in rows.iter().enumerate() {
                for (k, v) in row.iter().enumerate() {
                    b[at + i * 16 + k * 4..][..4].copy_from_slice(&v.to_le_bytes());
                }
            }
            b[at + 60..][..4].copy_from_slice(&(sectors[0] as u16 as u32 | u32::from(sectors[1] as u16) << 16).to_le_bytes());
        }
        /// One of them in `slot`, drawn at `to` in `frame` while the entity stands at `own`.
        #[allow(clippy::too_many_arguments)]
        fn put(&mut self, kind: usize, slot: usize, yaw: f32, up: V3, to: V3, own: V3, frame: u32, size: [V3; 2]) {
            let mut o = vec![0u8; 0x140];
            o[0x10..0x14].copy_from_slice(&frame.to_le_bytes());
            o[0xA0..0xA4].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
            Self::matrix(&mut o, 0x40, yaw, up, to);
            let mut m = vec![0u8; 0x60];
            for (i, v) in size.iter().enumerate() {
                for (k, v) in v.iter().enumerate() {
                    m[0x30 + i * 16 + k * 4..][..4].copy_from_slice(&v.to_le_bytes());
                }
            }
            let e = &mut self.slots[kind][slot * STRIDE..][..STRIDE];
            e[0x30] = [2, 3][kind];
            self.states[kind][slot] = LIVE | 7;
            e[0x20..0x28].copy_from_slice(&(m.as_ptr() as u64).to_le_bytes());
            e[0x28..0x30].copy_from_slice(&(o.as_ptr() as u64).to_le_bytes());
            Self::matrix(e, 0x40, yaw, up, own);
            self.held.extend([o, m]);
        }
        fn look(&self, eye: V3, people: bool) -> Found {
            assert_eq!(self.pools[0][0], self.slots[0].as_ptr() as u64);
            look_at(&T, self.image.as_ptr() as usize, eye, people).expect("a look")
        }
    }
    const CAR: [V3; 2] = [[-0.95, -2.4, -0.5], [0.95, 2.2, 0.95]];
    const MAN: [V3; 2] = [[-0.3, -0.25, -1.0], [0.3, 0.25, 0.85]];
    const UP: V3 = [0.0, 0.0, 1.0];

    #[test]
    fn a_vehicle_stands_where_it_is_drawn_with_its_models_box() {
        let mut m = Memory::new();
        let (at, ahead) = ([-1240.5, 2075.25, 30.0], [-1240.5, 2077.0, 30.0]);
        m.put(0, 3, std::f32::consts::FRAC_PI_2, UP, at, ahead, FRAME, CAR);
        let f = m.look([-1230.0, 2075.0, 32.0], false);
        assert_eq!((f.near, f.drawn, f.odd, f.bodies.len()), ([1, 0], [1, 0], [0, 0], 1));
        let b = f.bodies[0];
        // Turned a quarter, its way ahead is along -x; its box's middle lies 0.1 m behind.
        let near = |a: V3, b: V3| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(near(b.ahead, [-1.0, 0.0, 0.0]) && near(b.right, [0.0, 1.0, 0.0]) && near(b.at, [at[0] + 0.1, at[1], 29.5]), "{b:?}");
        assert!((b.half[0] - 2.3).abs() < 1e-4 && (b.half[1] - 0.95).abs() < 1e-4 && (b.height - 1.45).abs() < 1e-4 && !b.in_room && !b.person);
    }

    #[test]
    fn what_is_not_drawn_far_away_or_of_no_shape_we_take_is_left_out() {
        let mut m = Memory::new();
        let at = [10.0, 0.0, 0.0];
        m.put(0, 0, 0.0, UP, at, at, FRAME - 1, CAR);
        m.put(0, 1, 0.0, UP, at, [40.0, 0.0, 0.0], FRAME, CAR);
        m.put(0, 2, 0.0, UP, [100.0, 0.0, 0.0], [100.0, 0.0, 0.0], FRAME, CAR);
        // An aircraft, and no box at all.
        m.put(0, 4, 0.0, UP, at, at, FRAME, [[-7.0, -6.0, -1.0], [7.0, 6.0, 3.0]]);
        m.put(0, 5, 0.0, UP, at, at, FRAME, [[0.0; 3]; 2]);
        // A slot whose object is gone.
        m.put(0, 6, 0.0, UP, at, at, FRAME, CAR);
        m.slots[0][6 * STRIDE + 0x28..][..8].copy_from_slice(&0x7fff_0000_1000u64.to_le_bytes());
        // One slot given back, all in it as it was, and one with a part of the bits.
        m.put(0, 3, 0.0, UP, at, at, FRAME, CAR);
        m.put(0, 7, 0.0, UP, at, at, FRAME, CAR);
        (m.states[0][3], m.states[0][7]) = (7, 0x8000_0000);
        let f = m.look([0.0; 3], false);
        assert_eq!((f.bodies.len(), f.near, f.drawn, f.odd), (0, [5, 0], [2, 0], [2, 0]));
    }

    #[test]
    fn looks_that_find_some_near_and_none_drawn_are_counted() {
        let some = Found { near: [2, 0], drawn: [1, 0], ..Default::default() };
        for f in [&some, &Found { drawn: [0; 2], ..some.clone() }, &Found::default()] {
            counted(f, Duration::from_micros(30));
        }
        assert_eq!(line().as_deref(), Some("3 looks at the title's vehicles and people, 30 us each, 30 us the longest; in 1 some were near and none was drawn"));
        assert_eq!(line(), None);
    }

    #[test]
    fn people_shade_as_they_stand_and_not_in_a_vehicle_or_lying() {
        let mut m = Memory::new();
        let car = [5.0, 0.0, 0.5];
        m.put(0, 0, 0.0, UP, car, car, FRAME, CAR);
        for (slot, at, up) in [(0, [8.0, 0.0, 1.0], UP), (1, [5.3, 0.2, 0.9], UP), (2, [3.0, 4.0, 0.3], [0.0, 0.9, 0.1])] {
            m.put(1, slot, 0.0, up, at, at, FRAME, MAN);
        }
        assert_eq!(m.look([0.0; 3], false).bodies.len(), 1);
        let f = m.look([0.0; 3], true);
        assert_eq!((f.bodies.len(), f.seated, f.odd), (2, 1, [0, 1]));
        assert!(!f.bodies[0].person && f.bodies[1].person && f.bodies[1].at[2].abs() < 1e-4);
    }

    #[test]
    fn no_more_than_a_tile_has_bits_for_and_the_nearest() {
        let mut m = Memory::new();
        m.slots = [vec![0u8; STRIDE * 50], vec![0u8; STRIDE]];
        (m.pools[0][0], m.pools[0][1]) = (m.slots[0].as_ptr() as u64, STRIDE as u64 | 50 << 32);
        for i in 0..50 {
            let at = [55.0 - i as f32, 0.0, 0.0];
            m.put(0, i, 0.0, UP, at, at, FRAME, CAR);
        }
        let f = m.look([0.0; 3], false);
        assert!(f.bodies.len() == MOST && f.bodies[0].at[0] < 6.5 && f.bodies.windows(2).all(|w| w[0].at[0] <= w[1].at[0]));
    }
}

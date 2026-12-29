//! The three calls behind `LARP_RT_BOOKS` (`larp_gpu::rtbooks`): phase 78 is told that no
//! ray-tracing scene is there, and the update makes no list of light meshes for it. A fourth call is
//! `LARP_RT_BOOKS_NEAR=1`'s: the phase's walk is handed the near objects only. A fifth is `LARP_RT_BOOKS_HOLD=1`'s: where the phase frees
//! what its walk took no more, the records are held instead (`larp_gpu::rthold`).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use larp_game::hooks::RtBooks;
use larp_hle::rthold::{self, Copies, Frame};
use larp_hle::rtbooks::{Ball, Entry, Kept, Left, Reach, Rest, SMALL_BALL, WAKES, bands, bands_due, counted, left_out, light_meshes_left_out, near_counted, near_only, nearest, not_put_back, of_a_room, rested, rests, whole_counted};

/// The table and the image's address.
static PLACED: OnceLock<(RtBooks, usize)> = OnceLock::new();
/// The calls replaced so far: with fewer than all three each runs the title's function.
static CALLS: AtomicUsize = AtomicUsize::new(0);
/// Whether the walk's call is replaced too.
static WALK: AtomicBool = AtomicBool::new(false);
/// Whether the freeing's call is replaced too.
static FREES: AtomicBool = AtomicBool::new(false);

/// The title's function `rva`, which takes a set.
///
/// # Safety
/// `rva` is such a function of the image at `base`.
unsafe fn of_a_set(base: usize, rva: usize) -> extern "system" fn(usize) -> u8 {
    unsafe { std::mem::transmute(base.wrapping_add(rva)) }
}

/// The objects of the set at `set`.
///
/// # Safety
/// `set` is one of the title's sets, as its own calls pass them.
unsafe fn objects(b: &RtBooks, set: usize) -> u64 {
    b.objects.iter().map(|at| u64::from(unsafe { ((set + at) as *const u32).read_volatile() })).sum()
}

/// Whether the call for `set` leaves its work out, by `rule` for a set that holds objects or not.
fn leaves_out(b: &RtBooks, set: usize, rule: fn(bool) -> bool) -> bool {
    // SAFETY: the hooks' callers pass a set.
    CALLS.load(Ordering::Acquire) == 3 && rule(unsafe { objects(b, set) } != 0)
}

/// In place of phase 78's question whether `set` is there.
extern "system" fn asked(set: usize) -> u8 {
    let (b, base) = PLACED.get().expect("placed before the call is replaced");
    let out = leaves_out(b, set, left_out);
    // SAFETY: phase 78 asks, on its thread, with this frame's half emptied.
    if !out && FREES.load(Ordering::Acquire) && CALLS.load(Ordering::Acquire) == 3 && !walks(unsafe { chosen(b, *base) }) {
        return 0;
    }
    // SAFETY: phase 78 passes a set, with the material records locked.
    unsafe { is_there(b, *base, set, out) }
}

/// Whether the phase walks over the scene in such a frame.
fn walks(frame: Frame) -> bool {
    matches!(frame, Frame::Whole | Frame::Look)
}

/// What the run of phase 78 that asks does with its records (`larp_gpu::rthold`); at its first question also what a held frame writes.
///
/// # Safety
/// Phase 78 is at a question, on this thread, and has the material records locked.
unsafe fn chosen(b: &RtBooks, base: usize) -> Frame {
    if let Some(frame) = rthold::now() {
        return frame;
    }
    // SAFETY: the image's data, which the phase alone writes at this time.
    unsafe {
        let camera = ((base + b.near.camera) as *const [f32; 3]).read_volatile();
        let frame = rthold::at_question(camera, records(b, base, 1 - half(b, base)) == 0);
        if !walks(frame) {
            say_none(b, base, &mut COPIES.lock().unwrap_or_else(|e| e.into_inner()));
        }
        frame
    }
}

/// The half of the tables that is this frame's: 0 or 1.
///
/// # Safety
/// `base` is the image's.
unsafe fn half(b: &RtBooks, base: usize) -> usize {
    (unsafe { ((base + b.hold.half) as *const u32).read_volatile() } & 1) as usize
}
/// The records in a half of the first table.
///
/// # Safety
/// `base` is the image's.
unsafe fn records(b: &RtBooks, base: usize, half: usize) -> u32 {
    unsafe { ((base + b.hold.tables[0] + 16 * half + 4) as *const u32).read_volatile() }
}

/// Which material records of theirs walks wrote.
static COPIES: Mutex<Copies> = Mutex::new([rthold::NONE; 4]);

/// In a held frame: the material records that a walk left in this copy say "none", some of them a frame, so that nothing is read through
/// what stood there. (The first of the frame's own the title writes so itself, before it asks.)
///
/// # Safety
/// Phase 78 has the records locked.
unsafe fn say_none(b: &RtBooks, base: usize, copies: &mut Copies) {
    // SAFETY: the image's data, and records that lie in the copy, for a walk wrote them.
    unsafe {
        let table = ((base + b.materials) as *const usize).read_volatile();
        let used = usize::from(((base + b.materials_used) as *const u16).read_volatile());
        let stale = rthold::stale(copies, table, used);
        rthold::written_over(stale.len());
        write_none(table, b.material.0, stale.start, stale.end, b.material.1);
    }
}

/// In place of phase 78's call that frees what is left in the `other` half of its tables, its last with them.
extern "system" fn frees(other: u32, queue: u32) -> u64 {
    let (b, base) = PLACED.get().expect("placed before the call is replaced");
    // SAFETY: the phase's own call, on its thread.
    unsafe { freed(b, *base, rthold::over(), other, queue) }
}

/// The records are held in a frame that did not walk over the scene, else what is left is freed as ever. The caller reads no result.
///
/// # Safety
/// Phase 78 is at the call, with its arguments.
unsafe fn freed(b: &RtBooks, base: usize, frame: Option<Frame>, other: u32, queue: u32) -> u64 {
    // SAFETY: as the function's; this thread alone has the tables here.
    unsafe {
        if frame == Some(Frame::Held) {
            hold(b, base);
            return 0;
        }
        if rthold::asked() && frame.is_some_and(walks) {
            let table = ((base + b.materials) as *const usize).read_volatile();
            let used = usize::from(((base + b.materials_used) as *const u16).read_volatile());
            rthold::wrote(&mut COPIES.lock().unwrap_or_else(|e| e.into_inner()), table, used);
        }
        let title: extern "system" fn(u32, u32) -> u64 = std::mem::transmute(base.wrapping_add(b.hold.call));
        title(other, queue)
    }
}

/// Holds the records: the frame's half, which the phase has emptied, and the other, which has them all, change places in both tables, as
/// if a walk had met every object again. And the area of the build inputs of changing things is turned back: nothing was copied in this
/// frame, and the next walk is to copy from where the last one wrote, into the other half.
///
/// # Safety
/// Phase 78 is behind its walk and before the freeing, on this thread, and wrote no record in this frame.
unsafe fn hold(b: &RtBooks, base: usize) {
    unsafe {
        for table in b.hold.tables {
            let heads = [0, 16].map(|at| (base + table + at) as *mut [u64; 2]);
            let [a, z] = heads.map(|h| h.read_volatile());
            heads[0].write_volatile(z);
            heads[1].write_volatile(a);
        }
        let inputs = (base + b.hold.inputs) as *mut u32;
        inputs.write_volatile(1u32.wrapping_sub(inputs.read_volatile()));
    }
}

/// Whether only near objects are written down.
fn near() -> bool {
    CALLS.load(Ordering::Acquire) == 3 && WALK.load(Ordering::Acquire) && near_only()
}

/// In place of phase 78's walk over the objects of `set`.
extern "system" fn walk(set: usize) -> u64 {
    let (b, base) = PLACED.get().expect("placed before the call is replaced");
    // SAFETY: the function this call named, which takes a set.
    let title: extern "system" fn(usize) -> u64 = unsafe { std::mem::transmute(base.wrapping_add(b.near.call)) };
    // SAFETY: the phase passes a set it has just been told is there.
    if near()
        && let Some(result) = unsafe { walk_near(b, *base, set, rests(), |s| title(s)) }
    {
        return result;
    }
    if larp_hle::rtbooks::near_asked() {
        whole_counted();
    }
    title(set)
}

/// What the choice of near objects keeps of a set from frame to frame.
struct Chosen {
    set: usize,
    woken: u32,
    reach: Reach,
    last: Option<Instant>,
    was: Kept,
    /// The lists handed to the title in the place of its two. They stay where they are: nobody is to meet freed memory.
    lists: [Vec<Entry>; 2],
    all: Vec<Entry>,
    others: Vec<Entry>,
}
/// As many objects as a set of the title's can hold.
const MOST: usize = 8192;
/// The title has three sets; a walk over more than so many stays whole.
const SETS: usize = 4;
static CHOSEN: Mutex<Vec<Chosen>> = Mutex::new(Vec::new());

/// Whether the records rest in a frame (`larp_gpu::rtbooks::Rest`): one answer for all its sets, by what the frame before met.
struct Resting {
    rest: Rest,
    frame: Option<(u32, Instant)>,
    /// Something of a room was near in this frame.
    room: bool,
    now: bool,
    /// How often it has ended: each set opens its reach anew ([`Chosen::woken`]).
    woken: u32,
}
static RESTING: Mutex<Resting> = Mutex::new(Resting { rest: Rest::new(), frame: None, room: true, now: false, woken: 0 });
impl Resting {
    fn at(&mut self, frame: u32, now: Instant, asked: bool) -> (bool, u32) {
        if self.frame.is_none_or(|f| f.0 != frame) {
            let seconds = self.frame.replace((frame, now)).map_or(0.0, |f| (now - f.1).as_secs_f32());
            let was = self.now;
            self.now = self.rest.next(std::mem::take(&mut self.room), seconds) && asked;
            self.woken += u32::from(was && !self.now);
        }
        (self.now, self.woken)
    }
}

/// The title's walk over `set` with the objects within reach of both its lists, and one of each that has any (the counts are asked
/// for elsewhere): the set names shorter lists for so long. `rests`: it may be one of each alone ([`Rest`]). None, and nothing done, where its lists are not as expected.
///
/// # Safety
/// `set` is the title's set at whose walk phase 78 is, and `title` that walk.
unsafe fn walk_near(b: &RtBooks, base: usize, set: usize, rests: bool, title: impl Fn(usize) -> u64) -> Option<u64> {
    let n = &b.near;
    let began = Instant::now();
    let mut chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    let nth = match chosen.iter().position(|c| c.set == set) {
        Some(nth) => nth,
        None if chosen.len() < SETS => {
            chosen.push(Chosen {
                set,
                woken: 0,
                reach: Reach::new(),
                last: None,
                was: Kept::default(),
                lists: [(); 2].map(|()| Vec::with_capacity(MOST)),
                all: Vec::with_capacity(MOST),
                others: Vec::with_capacity(MOST),
            });
            chosen.len() - 1
        }
        None => return None,
    };
    let c = &mut chosen[nth];
    // SAFETY: the set's two counts and addresses, which the walk is about to read on this thread, and the image's camera.
    let (counts, lists, camera, frame) = unsafe {
        let frame: extern "system" fn() -> u32 = std::mem::transmute(base.wrapping_add(n.frame.rva));
        (
            b.objects.map(|at| ((set + at) as *const u32).read_volatile()),
            n.entries.map(|at| ((set + at) as *const usize).read_volatile()),
            ((base + n.camera) as *const [f32; 3]).read_volatile(),
            frame(),
        )
    };
    if counts.iter().zip(lists).any(|(&count, at)| count as usize > MOST || (count != 0 && at == 0)) {
        return None;
    }
    let seconds = c.last.replace(began).map_or(0.0, |l| (began - l).as_secs_f32());
    let (resting, woken) = RESTING.lock().unwrap_or_else(|e| e.into_inner()).at(frame, began, rests);
    if std::mem::replace(&mut c.woken, woken) != woken {
        c.reach.opens();
    }
    let reach = c.reach.next(camera, seconds);
    let (mut room, mut over, mut balls) = (false, 0, if bands_due() { Some(Vec::new()) } else { None });
    let mut handed = [0u32; 2];
    for k in 0..2 {
        c.all.clear();
        // SAFETY: the list's entries, `count` of them, as the walk reads them.
        c.all.extend((0..counts[k] as usize).map(|i| unsafe { ((lists[k] + i * 24) as *const Entry).read_volatile() }));
        let distance = |object: u64| {
            // SAFETY: an object of the title's list, on the thread and at the time at which the walk asks the same of it.
            let of_room = unsafe { of_a_room(((object as usize + n.object.location) as *const u32).read_volatile()) };
            // (While the records rest nothing is asked but whether a room comes near.)
            if resting && !of_room && balls.is_none() {
                return None;
            }
            // SAFETY: as above.
            let Some((away, radius)) = (unsafe { measured(&n.object, object as usize, camera, frame) }) else {
                over += 1;
                return None;
            };
            if let Some(balls) = &mut balls {
                balls.push(Ball { away, radius, room: of_room });
            }
            room |= of_room && !(away > reach.1.max(34.0) + WAKES);
            // (No size told is no small one.)
            if resting { None } else if radius > 0.0 && radius < SMALL_BALL { Some(f32::INFINITY) } else { Some(away) }
        };
        handed[k] = nearest(&c.all, reach, &c.was, distance, &mut c.lists[k], &mut c.others)? as u32;
    }
    c.was.clear();
    for k in 0..2 {
        c.was.extend(c.lists[k][..handed[k] as usize].iter().map(|e| e[0]));
    }
    RESTING.lock().unwrap_or_else(|e| e.into_inner()).room |= room;
    if resting {
        rested();
    }
    if let Some(balls) = balls {
        bands(set, &balls, over, handed, reach);
    }
    let ours = [0, 1].map(|k| if counts[k] == 0 { lists[k] } else { c.lists[k].as_ptr() as usize });
    let put = |from: [usize; 2], to: [usize; 2], were: [u32; 2], counts: [u32; 2]| {
        let mut all = true;
        for k in 0..2 {
            // SAFETY: the set's fields, dwords and addresses at their own alignment. Only what still stands there is replaced.
            unsafe {
                let (at, count) = (&*((set + n.entries[k]) as *const AtomicUsize), &*((set + b.objects[k]) as *const std::sync::atomic::AtomicU32));
                all &= at.compare_exchange(from[k], to[k], Ordering::AcqRel, Ordering::Relaxed).is_ok();
                all &= count.compare_exchange(were[k], counts[k], Ordering::AcqRel, Ordering::Relaxed).is_ok();
            }
        }
        all
    };
    put(lists, ours, counts, handed);
    let ready = Instant::now();
    let result = title(set);
    let walked = ready.elapsed();
    if !put(ours, lists, handed, counts) {
        not_put_back();
    }
    near_counted((counts[0] + counts[1]) as usize, (handed[0] + handed[1]) as usize, ready - began, walked);
    Some(result)
}

/// How far the ball of `object` begins from the camera, and its radius; None where the title's walk passes the object over, and asks nothing more
/// of it.
///
/// # Safety
/// `object` stands in the list of the set phase 78 is at, on its thread.
unsafe fn measured(o: &larp_game::hooks::RtObject, object: usize, camera: [f32; 3], frame: u32) -> Option<(f32, f32)> {
    #[repr(align(16))]
    struct Middle([f32; 4]);
    // SAFETY: the caller's; the walk reads the same in the same order.
    unsafe {
        if ((object + o.frame) as *const u32).read_volatile() != frame || ((object + o.index) as *const u32).read_volatile() == u32::MAX {
            return None;
        }
        let kind = u32::from(((object + o.kind) as *const u8).read_volatile());
        if kind <= 16 && o.hidden >> kind & 1 != 0 && ((object + o.shown) as *const u8).read_volatile() & 8 == 0 {
            return None;
        }
        let table = (object as *const usize).read_volatile();
        let ask: extern "system" fn(usize, *mut Middle) = std::mem::transmute(((table + o.middle) as *const usize).read_volatile());
        let mut middle = Middle([0.0; 4]);
        ask(object, &mut middle);
        let away = (0..3).map(|k| (camera[k] - middle.0[k]).powi(2)).sum::<f32>().sqrt();
        let radius = ((object + o.radius) as *const f32).read_volatile();
        Some((away - radius, radius))
    }
}

/// What phase 78 is told of `set`: the title's own answer, or 0 with the records left `out`.
///
/// # Safety
/// `set` is one of the title's sets, and phase 78 has the material records locked.
unsafe fn is_there(b: &RtBooks, base: usize, set: usize, out: bool) -> u8 {
    if !out {
        // SAFETY: the function this call named, with its argument.
        return unsafe { of_a_set(base, b.calls[0]) }(set);
    }
    // SAFETY: phase 78 has the material records locked here, and `set` is a set.
    unsafe {
        no_materials(b, base);
        let objects = objects(b, set);
        if objects != 0 {
            counted(Left::Scene, 1);
            counted(Left::Objects, objects);
        }
        if ((set + b.tree_pictures) as *const u8).read_volatile() == 1 {
            counted(Left::TreePictures, 1);
        }
    }
    0
}

/// In place of phase 78's call that writes down a set's batched geometry.
extern "system" fn batched(set: usize) -> u8 {
    let (b, base) = PLACED.get().expect("placed before the call is replaced");
    if rthold::now().is_some_and(|f| !walks(f)) {
        return 0;
    }
    // SAFETY: the table placed is the image's.
    if !leaves_out(b, set, left_out) {
        // SAFETY: the function this call named, with its argument; its caller reads no result.
        return unsafe { of_a_set(*base, b.calls[1]) }(set);
    }
    counted(Left::Batched, 1);
    0
}

/// In place of the update's call that lists a set's light meshes. A list that is not empty is the
/// title's to clear: its entries point at meshes.
extern "system" fn light_meshes(set: usize) -> u8 {
    let (b, base) = PLACED.get().expect("placed before the call is replaced");
    // SAFETY: the update passes a set.
    unsafe { list_light_meshes(b, *base, set, leaves_out(b, set, light_meshes_left_out) || near() || rthold::rests()) }
}

/// # Safety
/// `set` is one of the title's sets, and its list this thread's.
unsafe fn list_light_meshes(b: &RtBooks, base: usize, set: usize, out: bool) -> u8 {
    // SAFETY: `set` is a set, and its list is this thread's.
    if out && unsafe { ((set + b.listed) as *const u32).read_volatile() } == 0 {
        counted(Left::LightMeshes, 1);
        return 0;
    }
    if out {
        counted(Left::LightMeshesRan, 1);
    }
    // SAFETY: the function this call named, with its argument; its caller reads no result.
    let title = unsafe { of_a_set(base, b.calls[2]) };
    title(set)
}

/// Whether `table` is a copy of the material records not seen before. The title has two or three
/// and takes them in turn; more than `seen` holds are not followed.
fn first_sight(seen: &mut [usize; 4], table: usize) -> bool {
    match seen.iter().position(|&t| t == table || t == 0) {
        Some(i) if seen[i] == 0 => {
            seen[i] = table;
            true
        }
        _ => false,
    }
}

/// Writes `none` over the first dword of the records `used..room` of `size` bytes at `table`.
///
/// # Safety
/// `room` records at `table` are writable, and `size` is a multiple of 4.
unsafe fn write_none(table: usize, size: usize, used: usize, room: usize, none: u32) {
    for i in used..room {
        unsafe { ((table + i * size) as *mut u32).write_volatile(none) };
    }
}

/// Once for each copy of the material records: every record this frame has not written says "no
/// material", as the title's own does, so that nothing is read through what stood there.
///
/// # Safety
/// Phase 78 has the records locked.
unsafe fn no_materials(b: &RtBooks, base: usize) {
    static SEEN: Mutex<[usize; 4]> = Mutex::new([0; 4]);
    let table = unsafe { ((base + b.materials) as *const usize).read_volatile() };
    if table == 0 || !first_sight(&mut SEEN.lock().unwrap_or_else(|e| e.into_inner()), table) {
        return;
    }
    let used = usize::from(unsafe { ((base + b.materials_used) as *const u16).read_volatile() });
    let room: extern "system" fn() -> u32 = unsafe { std::mem::transmute(base.wrapping_add(b.materials_room.rva)) };
    let room = room() as usize;
    let (size, none) = b.material;
    unsafe { write_none(table, size, used, room, none) };
    tracing::info!("ray-tracing scene's records: {} of {room} material records of a copy say \"none\"", room.saturating_sub(used));
}

/// Places the three calls in the image at `base`, unless `LARP_RT_BOOKS=0` with no `LARP_RT_BOOKS_NEAR=1` (and the walk's), a build we have them for
/// and nothing that is known to read the records; all three compared first. Call after
/// `hooks::rt_scene_pass` and before the title runs.
pub fn install(blake3_hex: &str, base: usize) {
    let near = larp_hle::rtbooks::near_asked();
    if !larp_hle::rtbooks::asked() && !near && !rthold::asked() {
        return;
    }
    const AS_BEFORE: &str = "written as before, LARP_RT_BOOKS=1, LARP_RT_BOOKS_NEAR=1 and LARP_RT_BOOKS_HOLD=1 do nothing";
    if let Some(why) = larp_hle::rtbooks::asked_for() {
        tracing::warn!("ray-tracing scene's records: {AS_BEFORE}: {why}");
        return;
    }
    if !crate::hooks::rt_scene_pass_placed() {
        tracing::warn!("ray-tracing scene's records: {AS_BEFORE}: the pass over them could not be left out");
        return;
    }
    let Some(b) = larp_game::hooks::hooks(blake3_hex).and_then(|h| h.rt_books) else {
        tracing::warn!("ray-tracing scene's records: {AS_BEFORE}: not known for this build");
        return;
    };
    // SAFETY: the image is mapped at `base`, with these offsets inside it (the table is for this
    // exact image).
    let read = |at: usize, len: usize| Some(unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) }.to_vec());
    if !b.holds(read) {
        tracing::warn!("ray-tracing scene's records: {AS_BEFORE}: other code at one of its places");
        return;
    }
    let (b, base) = PLACED.get_or_init(|| (b, base));
    for (site, hook) in [
        (b.asks, asked as *const () as usize),
        (b.batched, batched as *const () as usize),
        (b.light_meshes, light_meshes as *const () as usize),
    ] {
        // SAFETY: a direct call of this exact image, compared above; the hook takes what the
        // function takes; no title code runs yet.
        if let Err(e) = unsafe { larp_loader::call_site(base + site.rva, &site.bytes, hook) } {
            tracing::warn!("ray-tracing scene's records: {AS_BEFORE}: the call at title+{:#x} not replaced: {e}", site.rva);
            return;
        }
        CALLS.fetch_add(1, Ordering::Release);
    }
    if near {
        // SAFETY: as above.
        let placed = b.near.holds(read) && unsafe { larp_loader::call_site(base + b.near.walk.rva, &b.near.walk.bytes, walk as *const () as usize) }.is_ok();
        WALK.store(placed, Ordering::Release);
        if !placed {
            tracing::warn!("ray-tracing scene's records: LARP_RT_BOOKS_NEAR=1 does nothing: the call at title+{:#x} is not as known", b.near.walk.rva);
        }
    }
    if rthold::asked() {
        // SAFETY: as above.
        let placed = b.hold.holds(read) && unsafe { larp_loader::call_site(base + b.hold.frees.rva, &b.hold.frees.bytes, frees as *const () as usize) }.is_ok();
        FREES.store(placed, Ordering::Release);
        if !placed {
            tracing::warn!("ray-tracing scene's records: LARP_RT_BOOKS_HOLD=1 does nothing: the call at title+{:#x} is not as known", b.hold.frees.rva);
        }
    }
    tracing::info!("ray-tracing scene's records: LARP_RT_BOOKS, LARP_RT_BOOKS_NEAR=1 or LARP_RT_BOOKS_HOLD=1 is on, decided once the graphics device is known");
}

/// Whether the records may be left out, or why not (`larp_gpu::speedset`).
pub fn state() -> Result<(), String> {
    if !larp_hle::rtbooks::asked() {
        return Err(larp_hle::speedset::unset_or_set("LARP_RT_BOOKS"));
    }
    if let Some(why) = larp_hle::rtbooks::may_be_read_by() {
        return Err(why.to_owned());
    }
    if CALLS.load(Ordering::Acquire) == 3 { Ok(()) } else { Err("not placed".to_owned()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_copy_of_the_records_is_filled_once() {
        let mut seen = [0; 4];
        let sights: Vec<bool> = [8, 16, 8, 24, 16, 32, 40, 40, 8].iter().map(|&t| first_sight(&mut seen, t)).collect();
        // A fifth copy is not followed.
        assert_eq!(sights, [true, true, false, true, false, true, false, false, false]);
    }

    #[test]
    fn only_the_first_dword_of_records_not_written_says_none() {
        let mut records = vec![7u32; 29 * 4];
        // SAFETY: four records of 116 bytes.
        unsafe { write_none(records.as_mut_ptr() as usize, 116, 1, 4, 0xFFC0_0000) };
        for (i, &w) in records.iter().enumerate() {
            assert_eq!(w, if i >= 29 && i % 29 == 0 { 0xFFC0_0000 } else { 7 }, "{i}");
        }
        // More written than there is room for: nothing.
        unsafe { write_none(records.as_mut_ptr() as usize, 116, 5, 4, 0) };
        assert!(records.iter().all(|&w| w != 0));
    }

    extern "system" fn there(_: usize) -> u8 {
        1
    }

    /// What the title is told while the choice is open or not all calls are replaced: what its own
    /// function says.
    #[test]
    fn until_all_calls_are_replaced_the_title_hears_its_own_answer() {
        let b = RtBooks { calls: [there as *const () as usize; 3], ..table() };
        PLACED.get_or_init(|| (b, 0));
        let set = vec![0u32; 1120 / 4];
        let at = set.as_ptr() as usize;
        for calls in 0..3 {
            CALLS.store(calls, Ordering::Release);
            assert_eq!([asked(at), batched(at), light_meshes(at)], [1; 3]);
        }
        // All replaced, no graphics device yet, an empty set: still its own answer.
        CALLS.store(3, Ordering::Release);
        assert_eq!([asked(at), batched(at), light_meshes(at)], [1; 3]);
    }

    extern "system" fn four() -> u32 {
        4
    }

    /// With the records left out, phase 78 hears that a set full of objects is absent, the material
    /// records it has not written say "none", and a list of light meshes is made only where an old
    /// one has to be cleared. Kept, all is the title's own.
    #[test]
    fn a_full_set_is_told_to_be_absent() {
        let mut records = vec![7u32; 29 * 4];
        // The image: the pointer to the records, then the word that counts those written.
        let image = [records.as_mut_ptr() as usize, 2];
        let base = image.as_ptr() as usize;
        let at = |f: usize| f.wrapping_sub(base);
        let mut b = RtBooks { calls: [at(there as *const () as usize); 3], materials: 0, materials_used: 8, ..table() };
        b.materials_room.rva = at(four as *const () as usize);
        let mut set = vec![0u32; 1120 / 4];
        set[b.objects[0] / 4] = 3000;
        let full = set.as_ptr() as usize;
        // SAFETY: a set and records of the title's shape, of this thread alone.
        unsafe {
            assert_eq!(is_there(&b, base, full, false), 1);
            assert!(records.iter().all(|&w| w == 7), "kept: nothing written");
            assert_eq!(is_there(&b, base, full, true), 0);
            assert_eq!(objects(&b, full), 3000);
            assert_eq!(list_light_meshes(&b, base, full, false), 1);
            assert_eq!(list_light_meshes(&b, base, full, true), 0);
        }
        assert_eq!([0, 29, 58, 87].map(|i| records[i]), [7, 7, 0xFFC0_0000, 0xFFC0_0000]);
        set[b.listed / 4] = 1;
        // SAFETY: as above.
        assert_eq!(unsafe { list_light_meshes(&b, base, set.as_ptr() as usize, true) }, 1);
    }

    /// An object as the walk reads it, with its table of functions.
    fn object(table: &[usize; 25], at: f32, radius: f32, frame: u32, index: u32, kind: u8, shown: u8) -> Vec<u64> {
        let mut o = vec![0u64; 0xB18 / 8];
        let p = o.as_mut_ptr().cast::<u8>();
        // SAFETY: inside the object.
        unsafe {
            p.cast::<usize>().write(table.as_ptr() as usize);
            p.add(0x10).cast::<u32>().write(frame);
            p.add(0xC0).cast::<u32>().write(index);
            p.add(0xC8).cast::<f32>().write(at);
            p.add(0xF0).cast::<f32>().write(radius);
            p.add(0x138).write(kind);
            p.add(0xB16).write(shown);
        }
        o
    }
    extern "system" fn middle(object: usize, out: *mut [f32; 4]) {
        // SAFETY: an object of [`object`], and room for four floats.
        unsafe { out.write([((object + 0xC8) as *const f32).read(), 0.0, 0.0, f32::NAN]) };
    }
    /// Those that walk, one at a time: what is kept of the sets is the process's.
    static ONE: Mutex<()> = Mutex::new(());
    extern "system" fn seven() -> u32 {
        7
    }

    /// The walk is handed the near objects of both of the title's lists (the second has the large things of the house the camera is in),
    /// one where none is near, and all others behind them; objects it passes over
    /// are not asked where they are; afterwards the set is as it was. A list it cannot take leaves the set alone.
    #[test]
    fn the_walk_sees_the_near_objects_and_the_set_is_put_back() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut functions = [0usize; 25];
        functions[0xC0 / 8] = middle as *const () as usize;
        let none = [0usize; 25];
        let objects = [
            object(&functions, 200.0, 1.0, 7, 1, 3, 0),
            object(&functions, 1010.0, 1.0, 7, 1, 3, 0),
            // (Large: it begins at 25 m.)
            object(&functions, 1100.0, 75.0, 7, 1, 20, 0),
            // Of another frame, without a number, and of a kind that is not shown: these have no functions to ask.
            object(&none, 1000.0, 1.0, 6, 1, 3, 0),
            object(&none, 1000.0, 1.0, 7, u32::MAX, 3, 0),
            object(&none, 1000.0, 1.0, 7, 1, 13, 0),
            object(&functions, 1000.0, 1.0, 7, 1, 13, 8),
        ];
        let entries: Vec<Entry> = objects.iter().enumerate().map(|(k, o)| [o.as_ptr() as u64, k as u64, 0]).collect();
        let house = [entries[0], entries[1], entries[2]];
        let away = [entries[0], entries[3]];
        let camera = [1000.0f32, 0.0, 0.0, 0.0];
        let base = camera.as_ptr() as usize;
        let mut b = table();
        b.near.camera = 0;
        b.near.frame.rva = (seven as *const () as usize).wrapping_sub(base);
        let mut set = vec![0u64; 1120 / 8];
        let at = set.as_mut_ptr() as usize;
        // SAFETY: a set of the title's shape, of this thread alone.
        let put = |at: usize, count: u32, list: &[Entry], k: usize| unsafe {
            ((at + b.objects[k]) as *mut u32).write_volatile(count);
            ((at + b.near.entries[k]) as *mut usize).write_volatile(list.as_ptr() as usize);
        };
        // SAFETY: as above.
        let seen = |at: usize, k: usize, all: usize| -> (u32, Vec<u64>) {
            unsafe {
                let list = ((at + b.near.entries[k]) as *const usize).read_volatile();
                (((at + b.objects[k]) as *const u32).read_volatile(), (0..all).map(|i| ((list + 24 * i) as *const Entry).read()[1]).collect())
            }
        };
        put(at, 7, &entries, 0);
        put(at, 3, &house, 1);
        let before = set.clone();
        let mut met = None;
        let met_at = std::cell::RefCell::new(&mut met);
        // SAFETY: as above.
        let result = unsafe {
            walk_near(&b, base, at, false, |s| {
                **met_at.borrow_mut() = Some([seen(s, 0, 7), seen(s, 1, 3)]);
                5
            })
        };
        assert_eq!(result, Some(5));
        assert_eq!(met, Some([(3, vec![1, 2, 6, 0, 3, 4, 5]), (2, vec![1, 2, 0])]));
        assert_eq!(set, before);
        // None of the second within reach: one stays, for those that ask only whether there are any.
        put(at, 2, &away, 1);
        let kept = std::cell::RefCell::new(None);
        // SAFETY: as above.
        unsafe { walk_near(&b, base, at, false, |s| kept.replace(Some(seen(s, 1, 2))).map_or(0, |_| 1)) };
        assert_eq!(kept.into_inner(), Some((1, vec![0, 3])));
        put(at, 3, &house, 1);
        // An empty entry, and a count beyond what a set holds.
        for (count, list) in [(3, vec![entries[1], [0; 3], entries[2]]), (MOST as u32 + 1, entries.clone())] {
            put(at, count, &list, 0);
            let before = set.clone();
            // SAFETY: as above.
            assert_eq!(unsafe { walk_near(&b, base, at, false, |_| panic!("walked")) }, None);
            assert_eq!(set, before);
        }
    }

    /// Several sets a frame, the house in one of them: each is handed what is near of its own by the same test, none is left out, and what
    /// was near stays so a little longer in its own set. A set more than there are is walked whole.
    #[test]
    fn every_set_is_measured_alike() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut functions = [0usize; 25];
        functions[0xC0 / 8] = middle as *const () as usize;
        let at = |x: f32| object(&functions, x, 1.0, 7, 1, 3, 0);
        let world = [at(1200.0), at(1020.0), at(1300.0), at(975.0)];
        let house = [at(1003.0), at(1033.0), at(996.0)];
        let away = [at(5000.0), at(6000.0)];
        let entries = |o: &[Vec<u64>]| -> Vec<Entry> { o.iter().enumerate().map(|(k, o)| [o.as_ptr() as u64, k as u64, 0]).collect() };
        let lists = [entries(&world), entries(&house), entries(&away), entries(&house), entries(&house)];
        let mut camera = [1000.0f32, 0.0, 0.0, 0.0];
        let base = camera.as_mut_ptr() as usize;
        let mut b = table();
        b.near.camera = 0;
        b.near.frame.rva = (seven as *const () as usize).wrapping_sub(base);
        let sets: Vec<Vec<u64>> = lists
            .iter()
            .map(|list| {
                let mut set = vec![0u64; 1120 / 8];
                let p = set.as_mut_ptr() as usize;
                // SAFETY: a set of the title's shape, of this thread alone.
                unsafe {
                    ((p + b.objects[0]) as *mut u32).write_volatile(list.len() as u32);
                    ((p + b.near.entries[0]) as *mut usize).write_volatile(list.as_ptr() as usize);
                }
                set
            })
            .collect();
        CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let near = |k: usize| {
            let seen = std::cell::RefCell::new(Vec::new());
            // SAFETY: as above.
            let walked = unsafe {
                walk_near(&b, base, sets[k].as_ptr() as usize, false, |s| {
                    let list = ((s + b.near.entries[0]) as *const usize).read_volatile();
                    let count = ((s + b.objects[0]) as *const u32).read_volatile() as usize;
                    *seen.borrow_mut() = (0..count).map(|i| ((list + 24 * i) as *const Entry).read()[1]).collect();
                    0
                })
            };
            walked.map(|_| seen.into_inner())
        };
        assert_eq!([near(0), near(1), near(2)], [Some(vec![1, 3]), Some(vec![0, 2]), Some(vec![0])]);
        // Two metres on: the third of the house comes near, and one of the world is still that by what it was.
        for (x, world, house) in [(1002.0f32, vec![1, 3], vec![0, 2]), (1006.0, vec![1, 3], vec![0, 1, 2])] {
            // SAFETY: the array the image is made of here.
            unsafe { (base as *mut f32).write_volatile(x) };
            for c in CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
                // (As if it had stood: the distances grow with the speed.)
                c.reach = Reach::new();
            }
            assert_eq!([near(0), near(1), near(2)], [Some(world), Some(house), Some(vec![0])], "at {x}");
        }
        assert!(near(3).is_some());
        assert_eq!(near(4), None, "whole");
        CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    extern "system" fn eight() -> u32 {
        8
    }

    /// While the records rest a set names one object of each list, and only those of rooms are asked where they are; one of them near
    /// wakes it with the next frame, in which the nearest come first. What is too small for the tree is not named beside others.
    #[test]
    fn a_room_that_comes_near_ends_the_rest() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut functions = [0usize; 25];
        functions[0xC0 / 8] = middle as *const () as usize;
        let none = [0usize; 25];
        let placed = |table: &[usize; 25], x: f32, radius: f32, frame: u32, location: u32| {
            let mut o = object(table, x, radius, frame, 1, 3, 0);
            // SAFETY: inside the object. (Its number, which stands apart, is left alone.)
            unsafe { o.as_mut_ptr().cast::<u8>().add(0xA0).cast::<u32>().write(location) };
            o
        };
        let camera = [1000.0f32, 0.0, 0.0, 0.0];
        let base = camera.as_ptr() as usize;
        let mut b = table();
        b.near.camera = 0;
        let walk = |b: &RtBooks, objects: &[Vec<u64>]| {
            let list: Vec<Entry> = objects.iter().enumerate().map(|(k, o)| [o.as_ptr() as u64, k as u64, 0]).collect();
            let mut set = vec![0u64; 1120 / 8];
            let p = set.as_mut_ptr() as usize;
            let seen = std::cell::RefCell::new(Vec::new());
            // SAFETY: a set of the title's shape, of this thread alone.
            unsafe {
                ((p + b.objects[0]) as *mut u32).write_volatile(list.len() as u32);
                ((p + b.near.entries[0]) as *mut usize).write_volatile(list.as_ptr() as usize);
                walk_near(b, base, p, true, |s| {
                    let at = ((s + b.near.entries[0]) as *const usize).read_volatile();
                    let count = ((s + b.objects[0]) as *const u32).read_volatile() as usize;
                    *seen.borrow_mut() = (0..count).map(|i| ((at + 24 * i) as *const Entry).read()[1]).collect();
                    0
                })
                .expect("walked");
            }
            seen.into_inner()
        };
        let set_to = |r: Resting| *RESTING.lock().unwrap_or_else(|e| e.into_inner()) = r;
        let room = || RESTING.lock().unwrap_or_else(|e| e.into_inner()).room;
        let afresh = || CHOSEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
        afresh();
        b.near.frame.rva = (seven as *const () as usize).wrapping_sub(base);
        // (What is outdoors has no functions here to ask.)
        set_to(Resting { rest: Rest::new(), frame: Some((7, Instant::now())), room: false, now: true, woken: 0 });
        assert_eq!(walk(&b, &[placed(&none, 1001.0, 1.0, 7, u32::MAX), placed(&functions, 1060.0, 1.0, 7, 5)]), [0]);
        assert!(!room(), "a room at 59 m");
        afresh();
        assert_eq!(walk(&b, &[placed(&none, 1001.0, 1.0, 7, u32::MAX), placed(&functions, 1040.0, 1.0, 7, 5)]), [0]);
        assert!(room(), "one at 39 m");
        afresh();
        b.near.frame.rva = (eight as *const () as usize).wrapping_sub(base);
        let there = [placed(&functions, 1021.0, 1.0, 8, u32::MAX), placed(&functions, 1002.0, 0.1, 8, 5), placed(&functions, 1009.0, 1.0, 8, 5)];
        assert_eq!(walk(&b, &there), [2], "awake: from the nearest on, and nothing for the small one");
        assert_eq!(walk(&b, &[placed(&functions, 1009.0, 1.0, 8, 5), placed(&functions, 1002.0, 0.0, 8, 5)]), [0, 1], "one without a size stays");
        {
            let r = RESTING.lock().unwrap_or_else(|e| e.into_inner());
            assert!(!r.now && r.woken == 1);
        }
        afresh();
        set_to(Resting { rest: Rest::new(), frame: None, room: true, now: false, woken: 0 });
    }

    /// The title's tables and its phase over them, as the pseudocode has them: groups of 16 records behind their 16 bytes of the hash,
    /// two halves with a head each, the walk that takes over what it finds in the other half, the freeing of what is left there, and the
    /// area of the build inputs of changing things.
    struct Phase {
        /// The image: heads of both tables (two each), the frame's half, the copy area's, the material records' address and their count.
        image: Box<[u64; 16]>,
        groups: Vec<Vec<u8>>,
        /// The two halves of the area, and what has been written into this frame's.
        area: Vec<Vec<u64>>,
        used: usize,
        made: Vec<u64>,
    }
    const GROUPS: usize = 8;
    const GROUP: usize = 1936;
    /// Where our record has the vertices' address and the count of inputs, whose address is behind it; its key comes first.
    const VERTICES: usize = 32;
    const COUNT: usize = 40;
    static FREED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    static HEADS: AtomicUsize = AtomicUsize::new(0);
    /// 0x1454933C0: what is left in the other half of both tables is freed, and that half is empty.
    extern "system" fn left(other: u32, _: u32) -> u64 {
        let heads = HEADS.load(Ordering::Relaxed);
        for table in 0..2 {
            // SAFETY: the heads and groups of the test's own image.
            unsafe {
                let head = (heads + 32 * table + 16 * other as usize) as *mut u32;
                let groups = head.add(2).cast::<usize>().read();
                for slot in 0..GROUPS * 16 {
                    let group = groups + slot / 16 * GROUP;
                    let mark = (group + slot % 16) as *mut u8;
                    if mark.read() & 0x80 == 0 {
                        FREED.lock().unwrap().push(((group + 16 + slot % 16 * 120 + VERTICES) as *const u64).read());
                    }
                    mark.write(0x80);
                }
                head.add(1).write(0);
            }
        }
        0
    }
    fn hash(key: u64) -> u64 {
        let h = 0xC4CE_B9FE_1A85_EC53u64.wrapping_mul({
            let m = 0xFF51_AFD7_ED55_8CCDu64.wrapping_mul(key ^ key >> 33);
            m ^ m >> 33
        });
        h ^ h >> 33
    }
    /// A thing of the scene: its key, where its vertices lie, and of one that changes how many inputs it has.
    type Thing = (u64, u64, u64);
    impl Phase {
        fn new() -> Phase {
            let mut p = Phase { image: Box::new([0; 16]), groups: (0..4).map(|_| vec![0x80; GROUPS * GROUP]).collect(), area: vec![vec![u64::MAX; 256]; 2], used: 0, made: Vec::new() };
            for (k, g) in p.groups.iter().enumerate() {
                (p.image[2 * k], p.image[2 * k + 1]) = (GROUPS as u64, g.as_ptr() as u64);
            }
            p
        }
        fn books(&self) -> (RtBooks, usize) {
            let base = self.image.as_ptr() as usize;
            HEADS.store(base, Ordering::Relaxed);
            let mut b = table();
            b.hold = larp_game::hooks::RtHold { call: (left as *const () as usize).wrapping_sub(base), tables: [0, 32], half: 64, inputs: 72, ..b.hold };
            (b.materials, b.materials_used) = (80, 88);
            (b, base)
        }
        fn half(&self) -> usize {
            self.image[8] as usize
        }
        /// Where `key` stands in a half, as the title looks it up; None: not there.
        fn find(&self, table: usize, half: usize, key: u64) -> Option<usize> {
            let groups = self.image[2 * (2 * table + half) + 1] as usize;
            let h = hash(key);
            let mut at = (h >> 7) as usize & 0x1FF_FFFF;
            loop {
                at &= GROUPS - 1;
                let group = groups + at * GROUP;
                // SAFETY: a group of the test's own.
                let marks = unsafe { (group as *const [u8; 16]).read() };
                for (k, m) in marks.iter().enumerate() {
                    let record = group + 16 + 120 * k;
                    if *m == h as u8 & 0x7F && unsafe { (record as *const u64).read() } == key {
                        return Some(record);
                    }
                }
                if marks.contains(&0x80) {
                    return None;
                }
                at += 1;
            }
        }
        fn put(&mut self, table: usize, half: usize, key: u64, words: [u64; 3]) {
            let groups = self.image[2 * (2 * table + half) + 1] as usize;
            let h = hash(key);
            let mut at = (h >> 7) as usize;
            loop {
                at &= GROUPS - 1;
                let group = groups + at * GROUP;
                // SAFETY: a group of the test's own.
                unsafe {
                    let marks = (group as *const [u8; 16]).read();
                    if let Some(k) = marks.iter().position(|m| *m == 0x80) {
                        ((group + k) as *mut u8).write(h as u8 & 0x7F);
                        let record = group + 16 + 120 * k;
                        (record as *mut u64).write(key);
                        ((record + VERTICES) as *mut [u64; 3]).write(words);
                        break;
                    }
                }
                at += 1;
            }
            self.image[2 * (2 * table + half)] += 1 << 32;
        }
        /// A run of the phase over `scene` (one in three of the second table), or none where the frame does not walk.
        fn run(&mut self, frame: Frame, scene: &[Thing]) {
            // (The update turns the half; the phase empties it and turns the area.)
            self.image[8] = 1 - self.image[8];
            let half = self.half();
            for table in 0..2 {
                self.groups_of(table, half).fill(0x80);
                self.image[2 * (2 * table + half)] &= 0xFFFF_FFFF;
            }
            self.image[9] = 1 - self.image[9];
            self.used = 0;
            if walks(frame) {
                for &(key, vertices, inputs) in scene {
                    self.meet((key % 3 == 0) as usize, half, key, vertices, inputs);
                }
            }
            let (b, base) = self.books();
            // SAFETY: the test's image is laid out as `b` says, and this thread's.
            unsafe { freed(&b, base, Some(frame), 1 - half as u32, 0) };
        }
        fn groups_of(&mut self, table: usize, half: usize) -> &mut [u8] {
            let at = self.image[2 * (2 * table + half) + 1] as usize;
            let g = self.groups.iter_mut().find(|g| g.as_ptr() as usize == at).expect("a half's groups");
            // (The marks alone are emptied.)
            for k in 1..GROUPS {
                g[k * GROUP..k * GROUP + 16].fill(0x80);
            }
            &mut g[..16]
        }
        /// 0x144EE1950 and 0x144EE12F0: the record of the other half is taken over where key and count agree (no address is compared), with
        /// the inputs copied from where they lie into this frame's half of the area, their number read from there; else one is made.
        fn meet(&mut self, table: usize, half: usize, key: u64, vertices: u64, inputs: u64) {
            let area = self.image[9] as usize;
            let mut words = [vertices, inputs, 0];
            let mut from: Vec<u64> = vec![key; inputs as usize];
            if let Some(old) = self.find(table, 1 - half, key).filter(|r| unsafe { ((r + COUNT) as *const u64).read() } == inputs) {
                // SAFETY: a record of the test's own, whose mark goes with it.
                unsafe {
                    words = ((old + VERTICES) as *const [u64; 3]).read();
                    let group = self.groups.iter().map(|g| g.as_ptr() as usize).find(|g| (*g..g + GROUPS * GROUP).contains(&old)).expect("its group");
                    let (nth, k) = ((old - group) / GROUP, ((old - group) % GROUP - 16) / 120);
                    ((group + nth * GROUP + k) as *mut u8).write(0xFE);
                    if inputs != 0 {
                        let source = words[2] as usize;
                        let into = self.area[area].as_ptr() as usize;
                        assert!(!(into..into + 256 * 8).contains(&source), "copied from the half that is written");
                        from = (0..=inputs as usize).map(|i| ((source + 8 * i) as *const u64).read()).collect();
                        assert_eq!(from.remove(0), inputs, "the number of inputs is chance");
                        assert!(from.iter().all(|&v| v == key));
                    }
                }
            } else {
                self.made.push(vertices);
            }
            if inputs != 0 {
                words[2] = self.area[area][self.used..].as_ptr() as u64;
                self.area[area][self.used] = inputs;
                self.area[area][self.used + 1..][..from.len()].copy_from_slice(&from);
                self.used += from.len() + 1;
            }
            self.put(table, half, key, words);
        }
        /// The vertices' addresses of the records the frame has, in order.
        fn has(&self, scene: &[Thing]) -> Vec<u64> {
            let mut all: Vec<u64> = scene.iter().filter_map(|t| self.find((t.0 % 3 == 0) as usize, self.half(), t.0)).map(|r| unsafe { ((r + VERTICES) as *const u64).read() }).collect();
            all.sort_unstable();
            all
        }
        fn count(&self) -> u32 {
            let (b, base) = self.books();
            // SAFETY: the test's image.
            unsafe { records(&b, base, half(&b, base)) }
        }
    }

    /// Held for one, two, three and more frames, then a walk: every record is found by the title's own look-up all the while, what changes
    /// is copied from the half that is not written, and each record is freed once, when its thing is gone.
    #[test]
    fn held_records_are_found_and_freed_once() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        FREED.lock().unwrap().clear();
        let mut scene: Vec<Thing> = (1..=60u64).map(|k| (k * 0x1_2345_6780 + k, 0x1000 * k, if k % 4 == 0 { 1 + k % 5 } else { 0 })).collect();
        let mut p = Phase::new();
        p.run(Frame::Whole, &scene);
        let mut gone = Vec::new();
        for (held, k) in [0, 1, 2, 3, 1, 4, 5, 7, 1, 1].into_iter().zip(100u64..) {
            for _ in 0..held {
                p.run(Frame::Held, &[]);
                assert_eq!(p.has(&scene), { let mut v: Vec<u64> = scene.iter().map(|t| t.1).collect(); v.sort_unstable(); v });
                let (b, base) = p.books();
                // SAFETY: the test's image.
                assert_eq!(unsafe { records(&b, base, 1 - half(&b, base)) }, 0, "and nothing in the other half");
            }
            assert_eq!(*FREED.lock().unwrap(), gone, "nothing is freed in a held frame");
            // One goes and one comes.
            gone.push(scene.remove(k as usize % 7).1);
            scene.push((k * 77, 0x1000 * k, k % 3));
            p.run(if held % 2 == 0 { Frame::Look } else { Frame::Whole }, &scene);
            assert_eq!(*FREED.lock().unwrap(), gone);
        }
        p.run(Frame::Whole, &[]);
        let mut all = FREED.lock().unwrap().clone();
        all.sort_unstable();
        p.made.sort_unstable();
        assert_eq!((all, p.count()), (p.made.clone(), 0), "each that was made is freed, and once");
    }

    /// Things go while the records are held: the look that follows drops them, the title frees each once, and the frames behind it are held
    /// with what is left, however many there are.
    #[test]
    fn a_look_drops_what_went_and_the_rest_goes_on() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let was: Vec<Thing> = (1..=9u64).map(|k| (k * 48, 0x1000 * k, k % 2 * 3)).collect();
        let now: Vec<Thing> = was.iter().copied().filter(|t| t.0 % 96 != 0).collect();
        let places = |s: &[Thing]| s.iter().map(|t| t.1).collect::<Vec<_>>();
        for held in 0..4 {
            FREED.lock().unwrap().clear();
            let mut p = Phase::new();
            p.run(Frame::Look, &was);
            (0..held).for_each(|_| p.run(Frame::Held, &[]));
            p.run(Frame::Look, &now);
            for _ in 0..5 {
                p.run(Frame::Held, &[]);
                assert_eq!(p.has(&was), places(&now));
            }
            let mut freed = FREED.lock().unwrap().clone();
            freed.sort_unstable();
            assert_eq!(freed, [0x2000, 0x4000, 0x6000, 0x8000], "after {held}");
        }
    }

    /// The records a walk left in a copy say "none" in the held frames behind it, but for the first ones, which the frame wrote itself.
    #[test]
    fn material_records_say_none_in_held_frames() {
        // (`books` says whose image the freeing is to take, for all tests.)
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = Phase::new();
        let mut records = vec![7u32; 29 * 6];
        (p.image[10], p.image[11]) = (records.as_mut_ptr() as u64, 2);
        let (b, base) = p.books();
        let mut copies = Copies::default();
        rthold::wrote(&mut copies, records.as_ptr() as usize, 5);
        // SAFETY: the test's image and records.
        unsafe { say_none(&b, base, &mut copies) };
        assert_eq!([0, 1, 2, 3, 4, 5].map(|i| records[29 * i]), [7, 7, 0xFFC0_0000, 0xFFC0_0000, 0xFFC0_0000, 7]);
        records.fill(7);
        // SAFETY: as above.
        unsafe { say_none(&b, base, &mut copies) };
        assert!(records.iter().all(|&w| w == 7), "once");
    }

    fn table() -> RtBooks {
        let hash = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
        larp_game::hooks::hooks(hash).and_then(|h| h.rt_books).expect("the build's scene records")
    }
}

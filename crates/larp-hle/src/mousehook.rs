//! Native 1:1 mouse camera for the title (build 1.0.2.1; RVAs from the
//! preferred base `0x140000000`): with Darner's mouse and keyboard
//! (`LARP_MNK=1`; `LARP_NATIVE_MOUSE=0` leaves the camera to the pad), or
//! with the built-in one (`gameinput::mouse`, `LARP_MOUSE_CAMERA=direct`,
//! default on when it is active; `LARP_MOUSE_CAMERA=stick` (or `0`/`off`)
//! restores the emulated right-stick camera).
//!
//! Ported from Darner (`crates/darner-hle/src/mousehook.rs`, GPL-3.0,
//! TrustNo1, git.gtahub.st/trustno1/Darner, release v2026.12.04.01): the look
//! hook, the pause/menu checks, the radial wheel check and the vehicle seat.
//! Left out: the world map cursor and drag, the menu hover, and the vehicle
//! camera auto-center bypass (the title's own behaviour stays).
//!
//! Hooks `look_pull` (`0x140e4e3d0`), the one consumer that fills the
//! `LookInputBlock` `(dHeading, dPitch)` radian deltas for both of the
//! title's look cameras. When it returns, the raw mouse motion since the last
//! call, times the sensitivity and the title's own zoom scale (`[block +
//! 0x30]`, `[block + 0x34]`), is added to the deltas `[block + 0x00]`
//! (heading) and `[block + 0x04]` (pitch). Every read of the title's data
//! waits for the hook's prologue to match that build's bytes.
//!
//! Which motion a call gets goes by the title's tick, not by when in it the call
//! comes ([`Turns`], `LARP_MOUSE_EVEN`).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use larp_loader::callhook::{self, Regs};

use crate::modules::gameinput::mnk;
use crate::modules::gameinput::mouse;
use crate::modules::gameinput::{positions, rawmouse};
use crate::mousepath::{Evenness, Look, Pace, Path};

const PREFERRED: usize = 0x1_4000_0000;
const LOOK_PULL: usize = 0x00e4_e3d0;
const LOOK_PULL_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];

const ENGINE_TIME_MS: usize = 0x0abb_ef40;
const UI_FRONTEND_ACTIVE: usize = 0x0984_8c01;
const USER_PAUSE: usize = 0x0abb_e2e0;
const MENU_PAUSE: usize = 0x0abb_e2e1;
const SYS_PAUSE: usize = 0x0744_6278;
/// The title's loading state: 0, or the kind of load its loading screen is up for.
const EXTRA_PAUSE: usize = 0x0745_3ed0;
const UI_MODAL_MGR: usize = 0x09e2_4df8;
const LOCAL_PLAYER: usize = 0x0ab5_6e38;
const UI_HUD_MGR: usize = 0x0999_abd8;
const HUD_STD_STATE_VFN: usize = 0x04df_8430;

const ENTITY_TYPE_VEHICLE: u8 = 2;
const ENTITY_TYPE_PED: u8 = 3;
const INVALID_HANDLE_IDX: u32 = 0x0001_ffff;
const MODEL_TYPE_MASK: u8 = 0x07;
const MODEL_TYPE_VEHICLE: u8 = 5;
const VEH_MODEL_TYPE_OFF: u64 = 0x1dc;
const VEH_TYPE_AIRCRAFT_MASK: u32 = 0x62;
const PED_COMP_STRIDE: usize = 0x0abb_eecc;
const PED_COMP_MAP: usize = 0x0abb_eed8;
const PED_COMP_POOLS: usize = 0x0abb_eee8;
const PED_COMP_VEH_ALT: usize = 0x46;
const PED_COMP_VEHICLE: usize = 0x47;
const PED_IN_VEHICLE_BIT: u32 = 0x20;
const PED_POOL: usize = 0x0abb_6918;
const ENTITY_POOL_PED: usize = 0x0abb_e7d8;
const GLOBAL_COMP_REGISTRY: usize = 0x0abb_f3b0;
const GLOBAL_COMP_REG_STRIDE: usize = 0x238;
const VEH_SEAT_COMP_SLOT_OFF: usize = 0x77;

const HUD_QUICK_SELECT: u32 = 0x2c79_0e9c; // joaat("hud_quick_select"): weapon / equipment / radio wheel
const HUD_PAUSE_MENU: u32 = 0x01c4_6ad2; // joaat("pause_menu")
const HUD_SHOP_MENU: u32 = 0x4ce0_2008; // joaat("shop_menu")
const HUD_CELLPHONE: u32 = 0xc44a_10d7; // joaat("cellphone")

/// Radians per mouse count at `sensitivity = 1.0` (Darner's default).
const DEFAULT_CAMERA_SENS: f32 = 0.0015;
/// The camera counts as live while the title asked for it this recently. Longer
/// than a hitch: motion of the mouse during one belongs to the look after it
/// (with 100 ms, a frame longer than that lost it).
const LIVE_US: u64 = 250_000;
/// With the mouse read as it comes ([`rawmouse::as_it_comes`]) the motion of a hitch is here before the look
/// after it, where it used to lie in Windows' queue: no longer without a look than this, and so few
/// of the title's ticks begun since, and the camera still counts as live.
const HITCH_US: u64 = 1_000_000;
const HITCH_TICKS: u32 = 2;
/// A second look camera that asks within this time gets the same motion.
const BLEND_US: u64 = 1_500;
/// Maximum age of the cached radial-wheel hint before falling back to a live HUD check.
const RADIAL_HINT_MAX_AGE_US: u64 = 50_000;

/// The image, once the look hook is in (0: not hooked).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The image, once its bytes are known to be build 1.0.2.1 (for the read-only checks).
static READ_BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
static LAST_LOGGED_SEAT: AtomicU8 = AtomicU8::new(0);
/// Cached radial-wheel flag refreshed on the 8 ms poll so `look_returned` avoids
/// walking the HUD table on the camera thread.
static RADIAL_WHEEL_CACHED: AtomicBool = AtomicBool::new(false);
static RADIAL_WHEEL_CACHED_US: AtomicU64 = AtomicU64::new(0);
/// The built-in mouse's motion not yet given to the camera.
static CAMERA: LazyLock<Turns> = LazyLock::new(Turns::default);
/// When the title last asked for the camera (µs since [`START`]; 0: never).
static LAST_LOOK_US: AtomicU64 = AtomicU64::new(0);
/// The title's ticks begun by then ([`crate::inputage::ticks`]).
static LAST_LOOK_TICK: AtomicU32 = AtomicU32::new(0);
/// The title asked for the camera since [`load_over`] last looked.
static LOOKED: AtomicBool = AtomicBool::new(false);
/// When the title's look last came back, and when last with a turn of its own, the pad's
/// (µs since [`START`]; 0: never).
static PAD_LOOK_US: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

pub(crate) fn now_us() -> u64 {
    START.elapsed().as_micros() as u64 + 1
}

/// `LARP_MOUSE_EVEN`: on; `0` gives each look all the motion there is, as up to 1.0.17.
fn even() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| larp_core::switch::on_or("LARP_MOUSE_EVEN", true));
    *ON
}

/// A mouse's motion on its way to the title's look cameras: the built-in mouse and keyboard and
/// Darner's have one each.
#[derive(Default)]
pub(crate) struct Turns(Mutex<Turning>);

#[derive(Default)]
struct Turning {
    path: Path,
    pace: Pace,
    evenness: Evenness,
    /// `(block, when, motion)` of the last hand-out, for the second camera.
    last: (usize, u64, [f64; 2]),
}

impl Turns {
    fn turning(&self) -> std::sync::MutexGuard<'_, Turning> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Motion of the mouse, as it comes.
    pub(crate) fn add(&self, dx: i32, dy: i32) {
        if (dx, dy) == (0, 0) {
            return;
        }
        // (Before the lock: a wait for it is not the mouse's time. The path keeps its reports in order.)
        let (now, came) = (now_us(), crate::inputage::mouse_came(rawmouse::waited()));
        self.turning().path.add(now, dx, dy, came);
    }

    /// Drops what no camera had yet, and says how much it was.
    pub(crate) fn clear(&self) -> [i32; 2] {
        crate::inputage::mouse_dropped();
        self.turning().path.clear()
    }

    /// The motion no look has had yet, left where it is.
    pub(crate) fn waiting(&self) -> [f64; 2] {
        self.turning().path.waiting()
    }

    /// All there is, for another use than the camera.
    pub(crate) fn all(&self) -> [f64; 2] {
        crate::inputage::mouse_dropped();
        let mut turning = self.turning();
        turning.path.ages();
        turning.path.take(now_us())
    }

    /// The motion for a look of the camera `block`, repeated for the second camera that asks within
    /// [`BLEND_US`]. `tick`: how long ago the title's tick began, where it is in one.
    pub(crate) fn look(&self, block: usize, tick: Option<u64>) -> [f64; 2] {
        let mut turning = self.turning();
        let Turning { path, pace, evenness, last } = &mut *turning;
        let now = now_us();
        if last.0 != 0 && block != last.0 && now.saturating_sub(last.1) < BLEND_US {
            return last.2;
        }
        let tick = tick.map(|into| now.saturating_sub(into));
        let moment = tick.filter(|_| even()).map_or(now, |tick| pace.moment(tick, now, path.apart()));
        let by = path.take(moment);
        if let Some(tick) = tick {
            evenness.frame(Look { tick, now, moment, clock_ms: engine_time_ms() }, by);
        }
        *last = (block, now, by);
        let ages = path.ages();
        drop(turning);
        // (Part of a report is motion too, whose age is told with the rest of it.)
        crate::inputage::mouse_taken(|now| ages.mean(now).or((by != [0.0; 2]).then_some(0)));
        by
    }

    fn line(&self) {
        // (Made up with the lock let go: a look may wait for it.)
        let taken = self.turning().evenness.taken();
        let text = taken.map(Evenness::text);
        if let Some(text) = text {
            tracing::info!("{text}; LARP_MOUSE_EVEN {}", if even() { "on" } else { "off" });
        }
    }
}

/// Now and then: how evenly the mouse turned the view.
pub(crate) fn say_evenness() {
    CAMERA.line();
    mnk::turns().line();
}

/// The title's clock; 0 without the hook.
fn engine_time_ms() -> u32 {
    match BASE.load(Ordering::Relaxed) {
        0 => 0,
        // SAFETY: `BASE` is set only for the known build; the RVA lies in its `.data`.
        base => unsafe { ((base + ENGINE_TIME_MS) as *const u32).read_unaligned() },
    }
}

fn parse_direct_camera(value: Option<&str>) -> bool {
    match value.map(|v| v.trim().to_ascii_lowercase()) {
        None => true,
        Some(v) if v.is_empty() => true,
        Some(v) => !matches!(v.as_str(), "0" | "off" | "false" | "no" | "stick" | "emulated"),
    }
}

/// Direct 1:1 mouse camera is on by default when mouse and keyboard are active,
/// unless opted out via `LARP_MOUSE_CAMERA=stick|0|off|false|emulated`.
static WANTED: LazyLock<bool> = LazyLock::new(|| {
    mouse::mnk_enabled() && parse_direct_camera(std::env::var("LARP_MOUSE_CAMERA").ok().as_deref())
});
/// Radians per count at `sensitivity = 1.0` (`LARP_MOUSE_CAMERA_SENS`).
static CAMERA_SENS: LazyLock<f32> = LazyLock::new(|| {
    std::env::var("LARP_MOUSE_CAMERA_SENS")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.00005..=0.05).contains(v))
        .unwrap_or(DEFAULT_CAMERA_SENS)
});

thread_local! {
    /// Calls of `look_pull` under way on this thread: `(real_ret, block)`.
    static LOOK_CALLS: RefCell<Vec<(u64, u64)>> = const { RefCell::new(Vec::new()) };
}

/// The player's vehicle seat, from the title's entity state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VehicleSeat {
    #[default]
    None,
    Driver,
    AircraftPilot,
    Passenger,
}

fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 3) == 0
}

fn ptr_ok_u16(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && (at & 1) == 0
}

/// The mapped image's size, from its headers.
fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers: `e_lfanew` at 0x3c, and the
    // 64-bit optional header's `SizeOfImage` at NT headers + 0x50.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes(base: usize, rva: usize, n: usize) -> Vec<u8> {
    if rva.saturating_add(n) > image_size(base) {
        return Vec::new();
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, n) }.to_vec()
}

/// Whether the direct 1:1 mouse camera hook is installed (`LARP_MOUSE_CAMERA=direct`).
pub fn active() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

/// Refreshes the cached radial-wheel state from the 8 ms input poll thread.
pub fn refresh_radial_wheel_cache() -> bool {
    let open = is_radial_wheel_active();
    RADIAL_WHEEL_CACHED.store(open, Ordering::Relaxed);
    RADIAL_WHEEL_CACHED_US.store(now_us(), Ordering::Release);
    open
}

fn cached_radial_wheel_active() -> bool {
    let last = RADIAL_WHEEL_CACHED_US.load(Ordering::Acquire);
    if last != 0 && now_us().saturating_sub(last) <= RADIAL_HINT_MAX_AGE_US {
        RADIAL_WHEEL_CACHED.load(Ordering::Relaxed)
    } else {
        is_radial_wheel_active()
    }
}

/// When the title last asked for its camera's turn, and when a pad last turned it.
pub(crate) fn looked() -> (u64, u64) {
    (PAD_LOOK_US[0].load(Ordering::Relaxed), PAD_LOOK_US[1].load(Ordering::Relaxed))
}

/// Notes a look of the title's before the mouse's share is added.
///
/// # Safety
/// `block` is the live `LookInputBlock` that was just filled.
unsafe fn note_look(block: u64) {
    positions::camera_asked();
    let now = now_us();
    PAD_LOOK_US[0].store(now, Ordering::Relaxed);
    // SAFETY: the caller's; heading and pitch lie at its start.
    let [h, p] = [0, 1].map(|n| unsafe { (block as *const f32).add(n).read_unaligned() });
    if h.abs().max(p.abs()) > 1e-6 {
        PAD_LOOK_US[1].store(now, Ordering::Relaxed);
    }
}

/// Raw mouse motion (counts), from `WM_INPUT` while the mouse is captured.
pub fn add_motion(dx: i32, dy: i32) {
    if BASE.load(Ordering::Relaxed) != 0 {
        CAMERA.add(dx, dy);
        larp_gpu::latecam::moved(dx, dy);
    }
}

/// The mouse's counts the camera has not been given yet, while it takes them (`larp_gpu::latecam`); `None` where it does
/// not: out of play, on the weapon wheel, while a cutscene's or a script's camera is shown, or with the mouse let go.
fn waiting_for_pictures() -> Option<[f64; 2]> {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || now_us().saturating_sub(looked().0) >= LIVE_US || cached_radial_wheel_active() {
        return None;
    }
    // SAFETY: `BASE` is set only for the known build.
    if unsafe { crate::vehicle::gameplay_camera(base) } != Some(true) {
        return None;
    }
    if mnk::enabled() {
        return (mnk::native_mouse_enabled() && mnk::mouse_captured()).then(mnk::waiting_motion);
    }
    if !*WANTED || !mouse::mouse_captured() || mouse::right_stick_mouse_active() {
        return None;
    }
    Some(waiting())
}

/// The motion the camera has not had yet.
pub fn waiting() -> [f64; 2] {
    CAMERA.waiting()
}

/// Drops motion not yet given to the camera (the mouse was let go).
pub fn clear_motion() {
    let [dx, dy] = CAMERA.clear();
    positions::camera_dropped(dx, dy);
}

/// Whether the camera, asked for `ago` microseconds before and `ticks` of the title's ticks (none
/// known: `None`), is live still. `thread`: a thread that does nothing else reads the mouse.
fn live_after(ago: u64, ticks: Option<u32>, thread: bool) -> bool {
    ago < LIVE_US || thread && ago < HITCH_US && ticks.is_some_and(|n| n <= HITCH_TICKS)
}

/// The title's ticks begun since the one with the number `then`; none where they are not counted.
fn ticks_since(then: u32) -> Option<u32> {
    Some(crate::inputage::ticks()).filter(|n| *n != 0).map(|n| n.wrapping_sub(then))
}

/// Whether the mouse turns the camera directly now: the hook is in, the
/// title asked for the camera lately, and no weapon / radio wheel is open.
/// Otherwise the mouse goes to the right stick.
pub fn camera_live() -> bool {
    if BASE.load(Ordering::Relaxed) == 0 || !*WANTED || mnk::enabled() || mouse::right_stick_mouse_active() {
        return false;
    }
    let last = LAST_LOOK_US.load(Ordering::Relaxed);
    let live = || live_after(now_us().saturating_sub(last), ticks_since(LAST_LOOK_TICK.load(Ordering::Relaxed)), rawmouse::as_it_comes());
    last != 0 && live() && !cached_radial_wheel_active()
}

/// The motion since the last hand-out; repeated for the second camera that
/// asks within [`BLEND_US`]. Motion gathered while the camera was not asked
/// for (menus, the map) is dropped, so the view does not jump afterwards.
fn take_motion(block: usize) -> [f64; 2] {
    let now = now_us();
    let last = LAST_LOOK_US.swap(now, Ordering::Relaxed);
    let ticks = ticks_since(LAST_LOOK_TICK.swap(crate::inputage::ticks(), Ordering::Relaxed));
    if last == 0 || !live_after(now.saturating_sub(last), ticks, rawmouse::as_it_comes()) {
        clear_motion();
    }
    CAMERA.look(block, crate::inputage::into_tick())
}

unsafe extern "C" fn look_entered(regs: *mut Regs) {
    // SAFETY: `callhook`'s saved volatile registers and stack return slot.
    let regs = unsafe { &mut *regs };
    let block = regs.rcx;
    if !ptr_ok(block) {
        return;
    }
    LOOKED.store(true, Ordering::Relaxed);
    crate::inputage::read(crate::inputage::Read::View);
    LOOK_CALLS.with(|c| c.borrow_mut().push((regs.ret, block)));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn look_returned(_rax: u64, slot: *mut u64) {
    let Some((ret, block)) = LOOK_CALLS.with(|c| c.borrow_mut().pop()) else {
        crate::hook_return_lost("the mouse look hook (mousehook)");
    };
    // SAFETY: `after_code`'s return-address slot on the stack.
    unsafe { *slot = ret };
    // SAFETY: the block `look_entered` checked, filled by the call that just returned.
    unsafe { note_look(block) };

    // Darner's mouse and keyboard (`mnk`) or the built-in one (`gameinput::mouse`):
    // only one of them takes the mouse at a time (the window's messages go to
    // Darner's while it is on).
    let darner = mnk::enabled();
    let [dx, dy] = if darner {
        if !mnk::native_mouse_enabled() || is_radial_wheel_active() {
            return;
        }
        mnk::take_mouse_motion(block as usize)
    } else {
        if !*WANTED {
            return;
        }
        if !mouse::mouse_captured() {
            clear_motion();
            LAST_LOOK_US.store(now_us(), Ordering::Relaxed);
            LAST_LOOK_TICK.store(crate::inputage::ticks(), Ordering::Relaxed);
            return;
        }
        if cached_radial_wheel_active() || mouse::right_stick_mouse_active() {
            clear_motion();
            return;
        }
        take_motion(block as usize)
    };
    if dx == 0.0 && dy == 0.0 {
        larp_gpu::latecam::looked(block as usize, [0.0; 2], None);
        return;
    }
    positions::camera_turned(dx, dy);
    let _ = std::panic::catch_unwind(|| {
        let base = BASE.load(Ordering::Relaxed);
        let (sens, invert_y) = if darner {
            (mnk::mouse_sensitivity(), mnk::mouse_invert_y())
        } else {
            (*CAMERA_SENS * mouse::camera_look_sensitivity(), mouse::look_invert_y())
        };
        // SAFETY: `block` is the live `LookInputBlock` whose callee just
        // filled `+0x00..+0x38`; `base + ENGINE_TIME_MS` lies inside mapped `.data`.
        unsafe {
            let zoom_x = (block as *const u8)
                .add(0x30)
                .cast::<f32>()
                .read_unaligned();
            let zoom_y = (block as *const u8)
                .add(0x34)
                .cast::<f32>()
                .read_unaligned();
            let sx = if zoom_x.is_finite() && (0.02..=2.0).contains(&zoom_x) {
                zoom_x
            } else {
                1.0
            };
            let sy = if zoom_y.is_finite() && (0.02..=2.0).contains(&zoom_y) {
                zoom_y
            } else {
                1.0
            };
            // Z up, right handed: the mouse right (+dx) turns clockwise
            // (-heading), the mouse up (-dy) raises the pitch.
            let dh = -(dx as f32) * sens * sx;
            let dp = if invert_y { dy as f32 } else { -(dy as f32) } * sens * sy;
            let each = [-sens * sx, if invert_y { sens * sy } else { -sens * sy }];
            larp_gpu::latecam::looked(block as usize, [dh, dp], Some(each));
            let heading_ptr = (block as *mut u8).cast::<f32>();
            let pitch_ptr = (block as *mut u8).add(0x04).cast::<f32>();
            let cur_h = heading_ptr.read_unaligned();
            let cur_p = pitch_ptr.read_unaligned();
            heading_ptr.write_unaligned(if cur_h.is_finite() { cur_h + dh } else { dh });
            pitch_ptr.write_unaligned(if cur_p.is_finite() { cur_p + dp } else { dp });
            // The block's "looked lately" fields, as a stick that moved.
            let now_ms = ((base + ENGINE_TIME_MS) as *const u32).read_unaligned();
            (block as *mut u8)
                .add(0x8c)
                .cast::<f32>()
                .write_unaligned(1.0);
            (block as *mut u8)
                .add(0x90)
                .cast::<u32>()
                .write_unaligned(now_ms);
            (block as *mut u8).add(0x94).write(1);
        }
    });
}

/// Whether the HUD component `hash` is shown, from the HUD manager's sorted
/// table (`count` entries at `entries`).
unsafe fn hud_comp_visible(base: usize, entries: u64, count: usize, hash: u32) -> bool {
    let (mut lo, mut hi) = (0usize, count);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + (mid * 16) as u64;
        // SAFETY: the caller checked `entries` points at a table of `count` entries.
        let entry_hash = unsafe { (entry as *const u32).read_unaligned() };
        match entry_hash.cmp(&hash) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                // SAFETY: each pointer is checked before it is read through.
                unsafe {
                    let comp = ((entry + 8) as *const u64).read_unaligned();
                    if !ptr_ok(comp) {
                        return false;
                    }
                    let vtbl = (comp as *const u64).read_unaligned();
                    if !ptr_ok(vtbl)
                        || ((vtbl + 0x28) as *const u64).read_unaligned()
                            != (base + HUD_STD_STATE_VFN) as u64
                    {
                        return false;
                    }
                    if ((comp + 0x3a) as *const u8).read() != 2
                        || ((comp + 0x38) as *const u16).read_unaligned() != 0
                    {
                        return false;
                    }
                    let vis = ((comp + 0x34) as *const u32).read_unaligned();
                    return (vis & 2) != 0 || (vis & 1) == 0;
                }
            }
        }
    }
    false
}

/// The HUD table, when it is there: `(entries, count)`.
unsafe fn hud_table(base: usize) -> Option<(u64, usize)> {
    // SAFETY: `base + UI_HUD_MGR` lies in the known build's `.data`; the
    // manager is checked before it is read through.
    unsafe {
        let mgr = ((base + UI_HUD_MGR) as *const u64).read_unaligned();
        if !ptr_ok(mgr) {
            return None;
        }
        let entries = ((mgr + 0x20) as *const u64).read_unaligned();
        let count = ((mgr + 0x28) as *const u16).read_unaligned() as usize;
        ((1..=4096).contains(&count) && ptr_ok(entries)).then_some((entries, count))
    }
}

/// Whether the title shows its weapon / equipment / radio wheel
/// (`hud_quick_select`), and no pause or shop menu.
pub fn is_radial_wheel_active() -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return false;
    }
    // SAFETY: `BASE` is set only for the known build; the RVAs lie in its `.data`.
    unsafe {
        if *((base + UI_FRONTEND_ACTIVE) as *const u8) != 0
            || *((base + USER_PAUSE) as *const u8) != 0
            || *((base + MENU_PAUSE) as *const u8) != 0
            || *((base + SYS_PAUSE) as *const u8) != 0
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
        {
            return false;
        }
        if let Some((entries, count)) = hud_table(base) {
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU)
                || hud_comp_visible(base, entries, count, HUD_SHOP_MENU)
            {
                return false;
            }
            return hud_comp_visible(base, entries, count, HUD_QUICK_SELECT);
        }
    }
    false
}

/// A screen of the title's that is worked from the vehicle's seat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SeatScreen {
    /// None, another build, or the HUD cannot be read.
    #[default]
    None,
    Phone,
    /// A shop's menu (a workshop's too).
    Shop,
}

/// The screen the title shows over the wheel, read from its HUD's components.
pub fn seat_screen() -> SeatScreen {
    let base = READ_BASE.load(Ordering::Acquire);
    if base == 0 {
        return SeatScreen::None;
    }
    // SAFETY: `READ_BASE` is set only for the known build.
    unsafe { seat_screen_in(base) }
}

/// # Safety
/// `base` is the known build's image, or a test's stand-in for it.
unsafe fn seat_screen_in(base: usize) -> SeatScreen {
    // SAFETY: the caller's promise; `hud_table` checks the table.
    unsafe {
        match hud_table(base) {
            Some((entries, count)) if hud_comp_visible(base, entries, count, HUD_SHOP_MENU) => SeatScreen::Shop,
            Some((entries, count)) if hud_comp_visible(base, entries, count, HUD_CELLPHONE) => SeatScreen::Phone,
            _ => SeatScreen::None,
        }
    }
}

/// Whether the title is on a pause menu, the map, a front-end or modal
/// screen, or before the world (no local player yet): the mouse is then
/// let go. Never true for another build.
pub fn is_menu_or_paused() -> bool {
    menu_or_paused_cause().is_some()
}

/// Whether the title is on a pause menu, the map or a front-end screen with
/// the world loaded (`larp_gpu::pager` lends streamed memory there).
fn in_menu() -> bool {
    menu_or_paused_cause().is_some_and(|cause| cause != "no_local_player")
}

/// Whether the world is in play after a load, for `larp_gpu::pipeline::notice`, which asks four
/// times a second: the title is not loading (its own state, [`EXTRA_PAUSE`]: 0, or the kind of
/// load), there is a local player, and the title has asked for the player's camera since. It does
/// not while it shows the world with its tips before the player stands in it. Without the
/// camera's hook the title's state alone decides.
fn load_over() -> bool {
    static ENTERED: AtomicBool = AtomicBool::new(false);
    let base = READ_BASE.load(Ordering::Acquire);
    if base == 0 {
        return true;
    }
    // SAFETY: `READ_BASE` is set only for the known build; the RVAs lie in its `.data`.
    let loading = unsafe {
        ((base + EXTRA_PAUSE) as *const u32).read_unaligned() != 0
            || ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0
    };
    let looked = LOOKED.swap(false, Ordering::Relaxed) || BASE.load(Ordering::Acquire) == 0;
    let was = ENTERED.load(Ordering::Relaxed);
    let is = entered(was, loading, looked);
    if is != was {
        ENTERED.store(is, Ordering::Relaxed);
        tracing::info!("the title {}", if is { "is in play: its load is over and the player's camera runs" } else { "loads" });
    }
    is
}

/// Whether the title's loading screen is up, by its own state ([`EXTRA_PAUSE`]): not in the main
/// menu.
pub(crate) fn loading() -> bool {
    let base = READ_BASE.load(Ordering::Acquire);
    // SAFETY: `READ_BASE` is set only for the known build; the RVA lies in its `.data`.
    base != 0 && unsafe { ((base + EXTRA_PAUSE) as *const u32).read_unaligned() } != 0
}

/// [`load_over`] after a look: `was`, at the one before.
fn entered(was: bool, loading: bool, looked: bool) -> bool {
    !loading && (was || looked)
}

/// Whether there is a player in a world, whatever menu is open.
pub(crate) fn in_world() -> bool {
    let base = READ_BASE.load(Ordering::Acquire);
    // SAFETY: `READ_BASE` is set only for the known build; the RVA lies in its `.data`.
    base != 0 && unsafe { ((base + LOCAL_PLAYER) as *const u64).read_unaligned() } != 0
}

/// The first check that makes [`is_menu_or_paused`] true, or `None`.
pub fn menu_or_paused_cause() -> Option<&'static str> {
    let base = READ_BASE.load(Ordering::Acquire);
    if base == 0 {
        return None;
    }
    // SAFETY: `READ_BASE` is set only for the known build; the RVAs lie in its `.data`.
    unsafe {
        if *((base + UI_FRONTEND_ACTIVE) as *const u8) != 0 {
            return Some("frontend");
        }
        if *((base + USER_PAUSE) as *const u8) != 0 {
            return Some("user_pause");
        }
        if *((base + MENU_PAUSE) as *const u8) != 0 {
            return Some("menu_pause");
        }
        if *((base + SYS_PAUSE) as *const u8) != 0 {
            return Some("sys_pause");
        }
        if ((base + LOCAL_PLAYER) as *const u64).read_unaligned() == 0 {
            return Some("no_local_player");
        }
        if let Some((entries, count)) = hud_table(base) {
            if hud_comp_visible(base, entries, count, HUD_PAUSE_MENU) {
                return Some("hud_pause_menu");
            }
            if hud_comp_visible(base, entries, count, HUD_SHOP_MENU) {
                return Some("hud_shop_menu");
            }
            if hud_comp_visible(base, entries, count, HUD_QUICK_SELECT) {
                return None;
            }
        }
        if ((base + EXTRA_PAUSE) as *const u32).read_unaligned() != 0 {
            return Some("extra_pause");
        }
        let modal_mgr = ((base + UI_MODAL_MGR) as *const u64).read_unaligned();
        if ptr_ok(modal_mgr) && ((modal_mgr + 0x14) as *const u32).read_unaligned() != 0 {
            return Some("modal");
        }
    }
    None
}

/// An entity's component from a `(stride, map, pools)` table.
unsafe fn ecs_slot_ptr(
    ent_idx: usize,
    stride: usize,
    map: u64,
    pools: u64,
    comp_id: usize,
) -> Option<u64> {
    if ent_idx == INVALID_HANDLE_IDX as usize
        || !(1..=512).contains(&stride)
        || comp_id >= stride
        || !ptr_ok_u16(map)
        || !ptr_ok(pools)
    {
        return None;
    }
    // SAFETY: `map` and `pools` were checked, and `comp_id < stride`.
    unsafe {
        let slot = (map as *const u16)
            .add(ent_idx * stride + comp_id)
            .read_unaligned();
        if slot == 0xffff {
            return None;
        }
        let pool_base = ((pools + (comp_id * 16) as u64) as *const u64).read_unaligned();
        let elem_size = ((pools + (comp_id * 16 + 8) as u64) as *const u64).read_unaligned();
        if !ptr_ok(pool_base) || !(1..=0x4_0000).contains(&elem_size) {
            return None;
        }
        let comp = pool_base.checked_add(u64::from(slot).checked_mul(elem_size)?)?;
        ptr_ok(comp).then_some(comp)
    }
}

unsafe fn ped_ecs_comp(base: usize, ped_handle: u32, comp_id: usize) -> Option<u64> {
    if (ped_handle & 0x003e_0000) != 0x0006_0000 {
        return None;
    }
    let ent_idx = (ped_handle & INVALID_HANDLE_IDX) as usize;
    // SAFETY: the table's three words lie in the known build's `.data`.
    unsafe {
        let stride = ((base + PED_COMP_STRIDE) as *const u32).read_unaligned() as usize;
        let map = ((base + PED_COMP_MAP) as *const u64).read_unaligned();
        let pools = ((base + PED_COMP_POOLS) as *const u64).read_unaligned();
        ecs_slot_ptr(ent_idx, stride, map, pools, comp_id)
    }
}

unsafe fn ped_from_pool_ref(base: usize, ped_ref: u32) -> Option<u64> {
    let idx = ped_ref & INVALID_HANDLE_IDX;
    if idx == INVALID_HANDLE_IDX {
        return None;
    }
    // SAFETY: the ped pool, checked word by word before it is read through.
    unsafe {
        let mut pool = ((base + PED_POOL) as *const u64).read_unaligned();
        if !ptr_ok(pool) {
            pool = ((base + ENTITY_POOL_PED) as *const u64).read_unaligned();
        }
        if !ptr_ok(pool) {
            return None;
        }
        let storage = (pool as *const u64).read_unaligned();
        let elem_size = u64::from(((pool + 0x08) as *const u32).read_unaligned());
        let flags_ptr = ((pool + 0x28) as *const u64).read_unaligned();
        let occ_mask = ((pool + 0x30) as *const u32).read_unaligned();
        if !ptr_ok(storage)
            || !ptr_ok(flags_ptr)
            || occ_mask == 0
            || !(1..=0x4_0000).contains(&elem_size)
        {
            return None;
        }
        let flag = ((flags_ptr + u64::from(idx) * 4) as *const u32).read_unaligned();
        if (flag & occ_mask) != occ_mask || (flag & 0x07fe_0000) != (ped_ref & 0xfffe_0000) {
            return None;
        }
        let ped = storage.checked_add(u64::from(idx).checked_mul(elem_size)?)?;
        (ptr_ok(ped) && ((ped + 0x30) as *const u8).read() == ENTITY_TYPE_PED).then_some(ped)
    }
}

unsafe fn vehicle_ped_is_in(base: usize, local_player: u64, ped_handle: u32) -> Option<u64> {
    if !ptr_ok(local_player) {
        return None;
    }
    // SAFETY: every pointer is checked before it is read through.
    unsafe {
        if ((local_player + 0x30) as *const u8).read() != ENTITY_TYPE_PED {
            return None;
        }
        if let Some(comp47) = ped_ecs_comp(base, ped_handle, PED_COMP_VEHICLE) {
            let flags = ((comp47 + 0x10) as *const u32).read_unaligned();
            let veh = ((comp47 + 0x898) as *const u64).read_unaligned();
            if (flags & PED_IN_VEHICLE_BIT) != 0
                && ptr_ok(veh)
                && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE
            {
                return Some(veh);
            }
        }
        if let Some(comp46) = ped_ecs_comp(base, ped_handle, PED_COMP_VEH_ALT)
            && (((comp46 + 0xdb2) as *const u8).read() & 1) != 0
        {
            let veh = ((comp46 + 0xda0) as *const u64).read_unaligned();
            if ptr_ok(veh) && ((veh + 0x30) as *const u8).read() == ENTITY_TYPE_VEHICLE {
                return Some(veh);
            }
        }
        None
    }
}

unsafe fn veh_seat_comp(base: usize, veh_handle: u32) -> Option<u64> {
    if (veh_handle & 0x003e_0000) != 0x0004_0000 {
        return None;
    }
    let ent_idx = (veh_handle & INVALID_HANDLE_IDX) as usize;
    if ent_idx == INVALID_HANDLE_IDX as usize {
        return None;
    }
    let type_idx = ((veh_handle >> 17) & 0x1f) as usize;
    // SAFETY: the component registry lies in the known build's `.data`.
    unsafe {
        let reg = base + GLOBAL_COMP_REGISTRY + type_idx * GLOBAL_COMP_REG_STRIDE;
        let stride = ((reg + 0x14) as *const u32).read_unaligned() as usize;
        let comp_slot = *((reg + VEH_SEAT_COMP_SLOT_OFF) as *const u8) as usize;
        if comp_slot == 0xff {
            return None;
        }
        let map = ((reg + 0x20) as *const u64).read_unaligned();
        let pools = ((reg + 0x30) as *const u64).read_unaligned();
        ecs_slot_ptr(ent_idx, stride, map, pools, comp_slot)
    }
}

unsafe fn is_ped_driver_of_vehicle(base: usize, veh: u64, local_player: u64) -> bool {
    // SAFETY: `veh` was checked by the caller; the seat manager is resolved and checked.
    unsafe {
        let veh_handle = ((veh + 0x9c) as *const u32).read_unaligned();
        let Some(seat_comp) = veh_seat_comp(base, veh_handle) else {
            return false;
        };
        let seat_mgr = seat_comp + 0x40;
        let driver_seat = *(seat_mgr as *const u8) as usize;
        if driver_seat > 0x0f {
            return false;
        }
        let ped_ref = ((seat_mgr + 0x44 + (driver_seat * 4) as u64) as *const u32).read_unaligned();
        ped_from_pool_ref(base, ped_ref) == Some(local_player)
    }
}

unsafe fn is_aircraft_vehicle(veh: u64) -> bool {
    let veh = veh & !0x0f;
    if !ptr_ok(veh) {
        return false;
    }
    // SAFETY: the vehicle's model info is checked before it is read.
    unsafe {
        let model_info = ((veh + 0x20) as *const u64).read_unaligned();
        if !ptr_ok(model_info)
            || (((model_info + 0x99) as *const u8).read() & MODEL_TYPE_MASK) != MODEL_TYPE_VEHICLE
        {
            return false;
        }
        let veh_type = ((model_info + VEH_MODEL_TYPE_OFF) as *const u32).read_unaligned();
        veh_type <= 6 && ((VEH_TYPE_AIRCRAFT_MASK >> veh_type) & 1) != 0
    }
}

unsafe fn vehicle_seat_for_player(base: usize, local_player: u64) -> VehicleSeat {
    if !ptr_ok(local_player) {
        return VehicleSeat::None;
    }
    // SAFETY: `local_player` is checked before its handle is read.
    unsafe {
        let ped_handle = ((local_player + 0x9c) as *const u32).read_unaligned();
        let Some(veh) = vehicle_ped_is_in(base, local_player, ped_handle) else {
            return VehicleSeat::None;
        };
        if is_ped_driver_of_vehicle(base, veh, local_player) {
            if is_aircraft_vehicle(veh) {
                VehicleSeat::AircraftPilot
            } else {
                VehicleSeat::Driver
            }
        } else {
            VehicleSeat::Passenger
        }
    }
}

/// The local player's vehicle seat (read-only, for the 8 ms input poll).
pub fn vehicle_seat() -> VehicleSeat {
    let base = READ_BASE.load(Ordering::Acquire);
    let seat = if base == 0 || is_menu_or_paused() {
        VehicleSeat::None
    } else {
        // SAFETY: `READ_BASE` is set only for the known build; `LOCAL_PLAYER` lies in its `.data`.
        unsafe {
            vehicle_seat_for_player(base, ((base + LOCAL_PLAYER) as *const u64).read_unaligned())
        }
    };
    let code = match seat {
        VehicleSeat::None => 0,
        VehicleSeat::Driver => 1,
        VehicleSeat::Passenger => 2,
        VehicleSeat::AircraftPilot => 3,
    };
    if LAST_LOGGED_SEAT.swap(code, Ordering::Relaxed) != code {
        tracing::info!(?seat, "mouse and keyboard: vehicle seat changed");
    }
    seat
}

/// Puts in the native mouse camera when mouse and keyboard is on and the
/// image is build 1.0.2.1 (its hook's prologue matches).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    // (also with mouse and keyboard off at the start: the F10 menu may turn it on; the hook
    // acts only while it is on, `look_returned`)
    let found = bytes(base, LOOK_PULL, LOOK_PULL_PROLOGUE.len());
    if found != LOOK_PULL_PROLOGUE {
        tracing::warn!(
            ?found,
            "mouse and keyboard: the title's look function differs (another build?): no mouse camera, no menu or seat checks"
        );
        return;
    }
    READ_BASE.store(base, Ordering::Release);
    larp_gpu::pager::set_menu_probe(in_menu);
    larp_gpu::pipeline::notice::set_load_probe(load_over);
    larp_gpu::firsttargets::set_loading_probe(loading);
    larp_gpu::pager::pressure::set_world_probe(in_world);
    if !mnk::native_mouse_allowed() {
        tracing::info!("mouse and keyboard: native mouse camera off (LARP_NATIVE_MOUSE=0)");
        return;
    }
    let stub = match callhook::after_stub(look_returned) {
        Ok(stub) => stub,
        Err(e) => {
            tracing::warn!(error = %e, "mouse and keyboard: no mouse camera (after_stub failed)");
            return;
        }
    };
    AFTER.store(stub, Ordering::Relaxed);
    larp_gpu::latecam::set_waiting(waiting_for_pictures);
    BASE.store(base, Ordering::Release);
    // SAFETY: the caller's promise; `hook_entry` checks the 8-byte prologue again.
    match unsafe { callhook::hook_entry(base + LOOK_PULL, &LOOK_PULL_PROLOGUE, look_entered) } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + LOOK_PULL),
            sens = mnk::mouse_sensitivity(),
            invert_y = mnk::mouse_invert_y(),
            "mouse and keyboard: native mouse camera hook installed (let go on menus; F6 toggles; [ and ] sensitivity)"
        ),
        Err(e) => {
            BASE.store(0, Ordering::Release);
            tracing::warn!(error = %e, "mouse and keyboard: mouse camera hook not placed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{entered, live_after, parse_direct_camera};

    #[test]
    fn a_hitch_keeps_its_motion_and_a_menu_does_not() {
        // A frame of 400 ms: the next tick asks at once.
        assert!(live_after(400_000, Some(1), true));
        // A menu or the map: the title ticked on and never asked.
        assert!(!live_after(400_000, Some(13), true));
        // A load, or a title whose ticks are not seen.
        assert!(!live_after(1_500_000, Some(1), true) && !live_after(400_000, None, true));
        // Without the thread, by the time alone.
        assert!(live_after(249_999, None, false) && !live_after(250_000, Some(1), false));
    }

    #[test]
    fn the_world_is_in_play_from_the_players_camera_to_the_next_load() {
        // (loading, looked) look by look: the loading screen, the world with its tips, play, a
        // cutscene without the player's camera, the next load, and what follows it.
        let looks = [(true, false), (true, true), (false, false), (false, true), (false, false), (true, true), (false, false)];
        let mut is = false;
        let seen = looks.map(|(loading, looked)| {
            is = entered(is, loading, looked);
            is
        });
        assert_eq!(seen, [false, false, false, true, true, false, false]);
    }

    #[test]
    fn the_phone_and_a_shop_menu_are_read_from_the_hud() {
        use super::*;
        let mut image = vec![0u8; UI_HUD_MGR + 16];
        let base = image.as_ptr() as usize;
        // SAFETY (here and below): the stand-in covers the manager's slot.
        assert_eq!(unsafe { seat_screen_in(base) }, SeatScreen::None, "no manager");

        // The components, sorted by hash, each hidden at first.
        let mut hashes = [HUD_PAUSE_MENU, HUD_QUICK_SELECT, HUD_SHOP_MENU, HUD_CELLPHONE];
        hashes.sort_unstable();
        let mut vtable = [0u64; 8];
        vtable[5] = (base + HUD_STD_STATE_VFN) as u64;
        let mut comps = [[0u64; 8]; 4];
        // `+0x34` visibility, `+0x3a` the state (2: ready).
        let set = |comp: &mut [u64; 8], state: u64, visible: u64| {
            comp[6] = visible << 32;
            comp[7] = state << 16;
        };
        for comp in &mut comps {
            comp[0] = vtable.as_ptr() as u64;
            set(comp, 2, 1);
        }
        let mut entries = [[0u64; 2]; 4];
        for (i, hash) in hashes.iter().enumerate() {
            entries[i] = [u64::from(*hash), comps[i].as_ptr() as u64];
        }
        let mut manager = [0u64; 6];
        manager[4] = entries.as_ptr() as u64;
        manager[5] = entries.len() as u64;
        image[UI_HUD_MGR..UI_HUD_MGR + 8].copy_from_slice(&(manager.as_ptr() as u64).to_ne_bytes());
        let at = |hash| hashes.iter().position(|&h| h == hash).unwrap();
        let screen = |comps: &[[u64; 8]; 4]| {
            std::hint::black_box((comps, &entries, &manager, &vtable, &image));
            unsafe { seat_screen_in(base) }
        };
        assert_eq!(screen(&comps), SeatScreen::None, "all hidden");
        set(&mut comps[at(HUD_QUICK_SELECT)], 2, 2);
        assert_eq!(screen(&comps), SeatScreen::None, "the radio wheel is no such screen");
        for (hash, shown) in [(HUD_CELLPHONE, SeatScreen::Phone), (HUD_SHOP_MENU, SeatScreen::Shop)] {
            set(&mut comps[at(hash)], 1, 2);
            assert_eq!(screen(&comps), SeatScreen::None, "not ready yet");
            set(&mut comps[at(hash)], 2, 2);
            assert_eq!(screen(&comps), shown);
            set(&mut comps[at(hash)], 2, 1);
            assert_eq!(screen(&comps), SeatScreen::None);
        }
    }

    #[test]
    fn direct_camera_defaults_on_with_stick_opt_out() {
        assert!(parse_direct_camera(None));
        assert!(parse_direct_camera(Some("")));
        assert!(parse_direct_camera(Some("direct")));
        assert!(parse_direct_camera(Some("1")));
        assert!(parse_direct_camera(Some("native")));
        assert!(!parse_direct_camera(Some("stick")));
        assert!(!parse_direct_camera(Some("emulated")));
        assert!(!parse_direct_camera(Some("0")));
        assert!(!parse_direct_camera(Some("off")));
        assert!(!parse_direct_camera(Some("false")));
        assert!(!parse_direct_camera(Some(" OFF ")));
    }
}

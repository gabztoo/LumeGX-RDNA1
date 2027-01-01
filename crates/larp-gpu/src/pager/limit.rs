//! A limit of its own for the streamed textures' detail (`LARP_TEXTURE_LIMIT`,
//! the `F10` menu's `texture_memory`); none unless one is asked for.
//!
//! The title has one budget for all it streams, and its ten category budgets
//! limit nothing by themselves: they say which textures are thinned once the
//! pool refuses something, not how much (its fit goes by the room of the whole
//! pool). But the title goes by that one budget for little else than texture
//! detail, the finer levels of a streamed texture: everything else asks this
//! layer's allocator. So the two can be held apart:
//! - **the budget the title reads** is the use of all that is no texture detail
//!   and the limit ([`visible`]). Its own check of a batch of levels then holds
//!   the detail to the limit. It is never under the use: the title weighs each
//!   texture of a batch against what is free, and with less than nothing free it
//!   refuses even a lower level;
//! - **a load** is held to a bound of its own (`Locked::load_cap`): the title's
//!   budget where none was lowered, else as in [`super::needed`].
//!
//! Over the limit, or with a level wanted that no longer fits, the title's fit has to run. It does
//! while a flag of the title is up, which the title raises for a refused pool. We raise it alone
//! ([`after`]): told that its pool is refused, the title would throw out objects of the world as
//! well. Once it has thinned anything it runs at every pass, flag or not, and brings what is free
//! less a reserve to nothing, by thinning or by giving levels back. The title lets that reserve
//! grow to its whole budget within one second of refusals, and has none without. We set it
//! ([`reserve`]) so that the fit
//! - thins to [`SPARE`] under the limit when it is over it or a level did not fit,
//! - gives levels back only with more than [`CLEAR`] past that free,
//! - and in between holds what each texture has.
//!
//! Without that last part the fit fills the limit to the brim, the next level wanted does not fit,
//! and so round and round with the camera still. The fit runs several times a frame while the
//! game loads, and what it thins leaves the title's count of the detail at once but its count of
//! the use only frames later: the budget is settled at every pass ([`after_reserve`]), or each one
//! would take the same amount again.
//!
//! **Loads go first.** What is free under the limit is the textures' even with the pool past what a
//! load may fill it to: with a limit over their share of a lowered budget they would take levels
//! while every load is refused, for minutes. So while loads are refused the limit counts as the
//! share at the most, and once one is that waited long ([`needed::Who::Late`]), as what leaves the
//! textures half of it ([`yields`]). It is back at what was asked for as it rises by itself:
//! after some seconds with no load refused, a step a second ([`ease`]).
//!
//! **Without a limit** the same can be had for a lowered budget (`LARP_POOL_TELL_LOADS`, off):
//! a frame in which only texture levels did not fit, or in which a load was lent for and the
//! textures are to make room ([`super::needed`]), has the fit run and is not told to the title as a
//! refused pool ([`detail_alone`]). Told so, the title unloads objects and stops asking for one class
//! of them after another, though every load came in; in the next frame that is not told it asks
//! for all of them again. A refused load is told as ever.
//!
//! Then nothing but the textures gives way, with the pool full all the time: levels given back until
//! nothing is free are pushed out by the next load and read again, over and over, many in one frame. So
//! the rule above goes for them too, with what the pool's budget leaves them in place of a limit
//! ([`Band`]): thinned to [`SPARE`] under it when a level does not fit, held between, and given back
//! only with [`SPARE`] and [`CLEAR`] free, once none was short for [`QUIET`], a few at a time. The
//! fit's flag stays up until then.
//!
//! In the title's streaming pause the limit rests: the title is held until what is around a point
//! is streamed, and it is not known to do without its textures there.
//!
//! **By the card's room** ([`Auto`], `auto`) there is no limit until the card is past its target for two
//! seconds with more detail in the pool than half the textures' share, which is what they keep
//! whatever the card holds: most of a full card is not theirs. Then it goes by the card's room, a step a second: down at once by what the card is
//! over, up slowly, and gone again once it has held nothing back for a minute. Memory a texture
//! gave back leaves the card only with its heap, some seconds later, so a cut is given time before
//! another. One that does not show on the card, less what else the title loaded meanwhile, is taken
//! back, and the next is a minute away, after another such twice as long, and so on: on a card
//! that is full whatever the textures give, they are left as they are. It is a choice, not the default.

use std::sync::MutexGuard;
use std::time::{Duration, Instant};

use super::*;

/// What `LARP_TEXTURE_LIMIT` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Asked {
    Off,
    /// This many bytes.
    Fixed(u64),
    /// The textures' share of a lowered pool budget: what the title's category budgets come to
    /// with it (738 MB at 2000).
    Share,
    /// By the card's room.
    Auto,
}

/// What `text` asks for; `None`: nothing it takes.
fn parse(text: &str) -> Option<Asked> {
    let v = text.trim().to_ascii_lowercase();
    Some(match v.as_str() {
        "" | "off" => Asked::Off,
        "auto" => Asked::Auto,
        "share" => Asked::Share,
        v => match v.strip_suffix("mb").unwrap_or(v).trim().parse::<u64>().ok()? {
            0 => Asked::Off,
            mb => Asked::Fixed(mb.clamp(LEAST_MB, 1 << 20) << 20),
        },
    })
}

/// The smallest limit, in MB.
const LEAST_MB: u64 = 64;

/// The menu's value for `auto` and the variable's for `share`: a limit in MB is more.
pub const AUTO_VALUE: f64 = 1.0;
const SHARE_VALUE: f64 = 2.0;

/// What the variable's `text` is as the menu's value: 0 off, [`AUTO_VALUE`], a number of MB.
pub fn value_of(text: &str) -> Option<f64> {
    parse(text).map(|asked| match asked {
        Asked::Off => 0.0,
        Asked::Auto => AUTO_VALUE,
        Asked::Share => SHARE_VALUE,
        Asked::Fixed(bytes) => (bytes >> 20) as f64,
    })
}

/// What is asked for, and whether it is still to be taken ([`take`]).
static ASKED: Mutex<(Asked, bool)> = Mutex::new((Asked::Off, true));

/// Asks for a limit, by the menu's value ([`value_of`]); at any time, taken within a second.
pub fn ask(value: f64) {
    let asked = match value {
        v if v == AUTO_VALUE => Asked::Auto,
        v if v == SHARE_VALUE => Asked::Share,
        v if v >= LEAST_MB as f64 => Asked::Fixed((v as u64) << 20),
        _ => Asked::Off,
    };
    let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if a.0 != asked {
        *a = (asked, true);
    }
}

/// The detail in the pool and the limit now in MB, for the menu; `None` with none asked for.
pub fn now() -> Option<(u64, Option<u64>)> {
    let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner()).0;
    let limit = LIMIT.load(Relaxed);
    (asked != Asked::Off && needed::counts_detail()).then(|| (needed::detail() >> 20, (limit != 0).then_some(limit >> 20)))
}

/// Where the title keeps what its fit goes by: addresses in its image.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    /// The flag that has the fit run (a byte).
    pub flag: usize,
    /// What the fit leaves free (eight bytes), written at each of its passes.
    pub reserve: usize,
}

static FIT: OnceLock<Fit> = OnceLock::new();

/// Called once before the title runs, where the title's own reckoning of the reserve is followed
/// by [`after_reserve`]: without it there is no limit.
pub fn install(fit: Fit) {
    let _ = FIT.set(fit);
}

/// The limit now, in bytes; 0: none.
static LIMIT: AtomicU64 = AtomicU64::new(0);
/// The sum of the title's category budgets as they stand.
static SHARE_OF: AtomicU64 = AtomicU64::new(0);
/// The title's own pool budget.
static NATIVE: AtomicU64 = AtomicU64::new(0);
/// We raised the title's flag ([`THINNING`]), and the title wanted levels that did not fit
/// ([`SHORT`], counted down by the frame).
static THINNING: AtomicU8 = AtomicU8::new(0);
static SHORT: AtomicU8 = AtomicU8::new(0);
/// Thinnings begun, and the least and the most detail seen, since they were last said.
static BEGUN: AtomicU64 = AtomicU64::new(0);
static LEAST: AtomicU64 = AtomicU64::new(u64::MAX);
static MOST: AtomicU64 = AtomicU64::new(0);

/// Past the limit by this much a thinning begins: less is the size of a few textures.
const OVER: u64 = 8 << 20;
/// What a thinning leaves free under the limit: the finest levels of a texture of 4096 by 4096 and
/// some more, for the nearer textures to take from the farther ones.
const SPARE: u64 = 32 << 20;
/// Free past that, thinned textures get levels back.
const CLEAR: u64 = 32 << 20;
/// The frames a level that did not fit is remembered: until the fit's next passes.
const SHORT_FRAMES: u8 = 3;
/// The most the fit is to free at a pass past the limit's own while loads are refused: the title
/// goes to the whole budget.
const FOR_LOADS: u64 = 128 << 20;

/// The budget the title reads with `used` in use, `detail` of it texture detail.
fn visible(used: u64, detail: u64, limit: u64, native: u64) -> u64 {
    let to = used.saturating_add(limit.saturating_sub(detail)).min(native) & !0xFFFF;
    to.max(used.saturating_add(0xFFFF) & !0xFFFF)
}

/// Whether the fit is to thin with the detail at `detail`.
fn thins(short: bool, detail: u64, limit: u64) -> bool {
    detail > limit + OVER || short && detail + SPARE > limit
}

/// What the title's fit is to leave free of the `room` the title finds under its budget. It then
/// thins or gives back by what is left of it, or by nothing (module comment). While loads are
/// refused at least the title's own `titles`, bounded.
/// It gives back no more than `give`.
fn reserve(titles: Option<u64>, room: u64, short: bool, detail: u64, limit: u64, give: u64) -> u64 {
    let free = limit as i64 - detail as i64;
    let (spare, clear) = (SPARE as i64, (SPARE + CLEAR) as i64);
    let by = if thins(short, detail, limit) || free > clear { (free - spare).min(give.min(1 << 40) as i64) } else { 0 };
    let ours = (room as i64 - by).max(0) as u64;
    ours.max(titles.map_or(0, |t| t.min(detail.saturating_sub(limit) + FOR_LOADS)))
}

/// How long no level was short before thinned textures get levels back in the band.
const QUIET: Duration = Duration::from_secs(2);
/// The most given back at once in the band: the finest level of a texture of 4096 by 4096 has to
/// fit, as the title's fit stops at the first that does not.
const GIVE_MOST: u64 = 32 << 20;
/// The frames what the band leaves the textures stands from a thinning on: what they let go is out
/// of the count of the detail at once, of the use only some frames later.
const BAND_FRAMES: u8 = 6;

/// The rule of a limit for textures that have none, while the title is not told of them
/// (`LARP_POOL_TELL_LOADS`; module comment).
struct Band {
    /// What the pool's budget leaves the textures, and the frames it stands for.
    limit: u64,
    frames: u8,
    /// When a level was short last, and when [`Band::give`] was last asked.
    short: Option<Instant>,
    asked: Option<Instant>,
    /// What may be given back now, and the detail as it was then.
    give: u64,
    detail: u64,
}

static BAND: Mutex<Band> = Mutex::new(Band::NONE);
/// What the band gave back since it was last said.
static GIVEN: AtomicU64 = AtomicU64::new(0);

fn band() -> MutexGuard<'static, Band> {
    BAND.lock().unwrap_or_else(|e| e.into_inner())
}

impl Band {
    const NONE: Band = Band { limit: 0, frames: 0, short: None, asked: None, give: 0, detail: 0 };

    /// What the textures may hold with `used` of `budget` in use and `detail` of it theirs: half of
    /// their `share` at the least, which is what they keep elsewhere ([`yields`]).
    fn limit(&mut self, short: bool, used: u64, budget: u64, detail: u64, share: u64) -> u64 {
        if self.frames == 0 {
            self.limit = (budget + detail).saturating_sub(used).max(share / 2);
            if thins(short, detail, self.limit) {
                self.frames = BAND_FRAMES;
            }
        }
        self.limit
    }

    /// A level was short less than [`QUIET`] before `now`.
    fn holds(&self, now: Instant) -> bool {
        self.short.is_some_and(|at| now.saturating_duration_since(at) < QUIET)
    }

    /// What they may be given back at `now`: as time goes by, half of what is free a second, less
    /// what they took of it.
    fn give(&mut self, now: Instant, detail: u64) -> u64 {
        let since = self.asked.replace(now).map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        let took = detail.saturating_sub(std::mem::replace(&mut self.detail, detail)).min(self.give);
        GIVEN.fetch_add(took, Relaxed);
        let comes = self.limit.saturating_sub(detail) as f64 / 2.0 * since.as_secs_f64();
        self.give = if self.holds(now) { 0 } else { (self.give - took + comes as u64).min(GIVE_MOST) };
        self.give
    }
}

/// What texture detail is held to: the limit, or with none what the pool's budget leaves it while the
/// title is not told of it.
fn bound(t: &Title) -> Option<u64> {
    active(t).or_else(|| {
        (tells_loads() && detail_alone(t)).then(|| {
            let short = SHORT.load(Relaxed) != 0;
            band().limit(short, t.used(), t.budget(), needed::detail(), needed::SHARE.load(Relaxed))
        })
    })
}

/// What the limit counts as at the most for refused loads (module comment); 0: as it is.
static YIELD: AtomicU64 = AtomicU64::new(0);
/// Loads were refused since the last [`ease`], and the seconds in a row none was.
static YIELDING: AtomicU8 = AtomicU8::new(0);
static YIELD_CALM: AtomicU64 = AtomicU64::new(0);
/// A load that may go past the others' bound was refused since the last [`before`].
static LONG_REFUSED: AtomicU8 = AtomicU8::new(0);

/// The limit, where there is one and it does not rest (module comment).
pub(super) fn active(t: &Title) -> Option<u64> {
    let limit = LIMIT.load(Relaxed);
    let most = match YIELD.load(Relaxed) {
        0 => limit,
        most => limit.min(most),
    };
    (limit != 0 && !t.streaming_pause()).then_some(most)
}

/// What the limit counts as at the most with loads refused, `long` where one of them waited long,
/// the textures' share being `share`. The fit frees [`FOR_LOADS`] under it.
fn yields(share: u64, long: bool) -> u64 {
    if long { (share / 2 + FOR_LOADS).min(share) } else { share }
}

/// Loads were refused in this frame: only down, as what comes in now and then must not have the
/// textures go up and down.
fn yield_to_loads(long: bool) {
    let share = needed::SHARE.load(Relaxed);
    if LOWERED.load(Relaxed) == 0 || share == 0 {
        return;
    }
    let to = yields(share, long);
    let _ = YIELD.fetch_update(Relaxed, Relaxed, |now| (now == 0 || now > to).then_some(to));
    YIELDING.store(1, Relaxed);
}

/// Once a second: with no load refused for [`RISE_SECONDS`] a step back to the limit asked for.
fn ease() {
    if YIELDING.swap(0, Relaxed) != 0 {
        YIELD_CALM.store(0, Relaxed);
    } else if YIELD_CALM.fetch_add(1, Relaxed) + 1 >= u64::from(RISE_SECONDS) {
        let limit = LIMIT.load(Relaxed);
        let step = |now: u64| (now != 0).then(|| if now + RISE < limit { now + RISE } else { 0 });
        let _ = YIELD.fetch_update(Relaxed, Relaxed, step);
    }
}

/// The budget the title reads is the limit's.
static SET: AtomicU8 = AtomicU8::new(0);

/// The arena is open and the budgets stand: `native` is the title's pool budget, `share` the sum
/// of its category budgets as they are now.
pub(super) fn start(native: u64, share: u64) {
    NATIVE.store(native, Relaxed);
    SHARE_OF.store(share, Relaxed);
    if let Some(value) = std::env::var("LARP_TEXTURE_LIMIT").ok().and_then(|v| value_of(&v)) {
        ask(value);
    }
    take();
}

/// The title's own pool budget and the share of its categories, as [`start`] took them.
pub(super) fn titles() -> (u64, u64) {
    (NATIVE.load(Relaxed), SHARE_OF.load(Relaxed))
}

/// Whether the textures have a limit of their own, or may get one by the card's room.
pub(super) fn limited() -> bool {
    LIMIT.load(Relaxed) != 0 || by_room()
}

/// Takes what was last asked for.
fn take() {
    let asked = {
        let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        if !std::mem::take(&mut a.1) {
            return;
        }
        a.0
    };
    let native = NATIVE.load(Relaxed);
    if asked != Asked::Off && (FIT.get().is_none() || !needed::counts_detail()) {
        tracing::warn!("streamed textures: no limit (LARP_TEXTURE_LIMIT): this build's texture fit is not known");
        return;
    }
    let share = SHARE_OF.load(Relaxed);
    let (limit, auto) = match asked {
        Asked::Off => (0, None),
        Asked::Fixed(bytes) => (bytes.min(native), None),
        Asked::Share => (share.min(native), None),
        Asked::Auto => (0, Some(Auto::new(share, native))),
    };
    BY_ROOM.store(auto.is_some().into(), Relaxed);
    *AUTO.lock().unwrap_or_else(|e| e.into_inner()) = auto;
    LIMIT.store(limit, Relaxed);
    YIELD.store(0, Relaxed);
    tracing::info!(
        limit_mb = limit >> 20,
        asked = ?asked,
        pool_mb = native >> 20,
        "streamed textures: the limit of their detail (LARP_TEXTURE_LIMIT; 0: none, or none yet)"
    );
}

impl Locked {
    /// The most a load may fill the pool to with a limit on texture detail.
    pub(super) fn load_cap(&self) -> u64 {
        load_cap(self)
    }

    /// `Locked::lend` with a limit on texture detail: whether `asked` bytes fit under the loads'
    /// bound. The budget is raised to hold them until the hand-out's end settles it. The title is
    /// told of a full pool where the load is let in only as it waited long
    /// ([`needed::only_late`]).
    pub(super) fn admit(&self, asked: u64) -> bool {
        let used = self.used();
        needed::hold_look(used);
        let Some(need) = used.checked_add(asked).filter(|&need| need <= self.load_cap()) else { return false };
        self.set_budget(self.budget().max(need.saturating_add(0xFFFF) & !0xFFFF));
        if needed::only_late(used, need) {
            self.starve();
        }
        true
    }

    /// `Locked::settle` as a limit rests or ends: once, the budget is what it is without one.
    pub(super) fn settle_without(&self) {
        if SET.load(Relaxed) != 0 {
            SET.store(0, Relaxed);
            let lowered = LOWERED.load(Relaxed);
            let to = if lowered == 0 { NATIVE.load(Relaxed) } else { lowered };
            self.set_budget(self.budget().max(to));
        }
    }

    /// `Locked::settle` with a limit on texture detail.
    pub(super) fn settle_limited(&self, limit: u64) {
        CEILING.store(0, Relaxed);
        PAUSE_SAID.store(0, Relaxed);
        SET.store(1, Relaxed);
        let to = visible(self.used(), needed::detail(), limit, NATIVE.load(Relaxed));
        if to != self.budget() {
            self.set_budget(to);
        }
    }
}

pub(super) fn load_cap(t: &Title) -> u64 {
    let lowered = needed::lowered();
    if lowered == 0 {
        return NATIVE.load(Relaxed);
    }
    let menu = if stream_loan_on() && in_menu() { menu_ceiling(lowered) } else { lowered };
    needed::cap(t.used()).unwrap_or(0).max(menu)
}

/// Loads were refused since the title's last check of its pool ([`before`]).
static LOADS_REFUSED: AtomicU8 = AtomicU8::new(0);

pub(super) fn loads_refused() {
    if (LIMIT.load(Relaxed) != 0 || LOWERED.load(Relaxed) != 0) && LOADS_REFUSED.load(Relaxed) == 0 {
        LOADS_REFUSED.store(1, std::sync::atomic::Ordering::Release);
    }
}

/// A load that waited long, or is a script's or the interface's, was refused.
pub(super) fn long_refused() {
    if LIMIT.load(Relaxed) != 0 {
        LONG_REFUSED.store(1, Relaxed);
    }
}

/// `LARP_POOL_TELL_LOADS`: with a lowered budget and no limit, the title is told of a refused pool
/// for loads alone. Off unless `1` or `on`.
fn tells_loads() -> bool {
    #[cfg(test)]
    {
        tests::TELLS_LOADS.get()
    }
    #[cfg(not(test))]
    {
        static ON: OnceLock<bool> = OnceLock::new();
        *ON.get_or_init(|| asked_on(std::env::var("LARP_POOL_TELL_LOADS").ok().as_deref()))
    }
}

fn asked_on(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("on"))
}

/// Whether a refused pool with no load refused is texture detail's alone: with a lowered budget, and
/// not while the title holds its game, which it does until all it waits for is in.
fn detail_alone(t: &Title) -> bool {
    LOWERED.load(Relaxed) != 0 && FIT.get().is_some() && needed::counts_detail() && !pressure::held(t)
}

/// Frames in which texture detail alone did not fit with no limit, told or not, since the pressure
/// line last took them.
static DETAIL_FRAMES: AtomicU32 = AtomicU32::new(0);
/// The same since the start.
static DETAIL_FRAMES_EVER: AtomicU64 = AtomicU64::new(0);

pub(super) fn detail_frames_ever() -> u64 {
    DETAIL_FRAMES_EVER.load(Relaxed)
}

/// Those frames since this was last asked, and whether the title is told of them.
pub(super) fn detail_frames() -> (u32, bool) {
    (DETAIL_FRAMES.swap(0, Relaxed), !tells_loads())
}

/// Before the title's check of a refused pool, once a frame on its thread. Where only texture
/// levels did not fit under the limit the title is not told: that is what the limit is for, and
/// it would throw out objects of the world for it. True: the title finds its pool refused.
pub fn before() -> bool {
    let Some(t) = TITLE.get() else { return false };
    let limited = active(t).is_some();
    let t = Locked::take();
    // The title's flag before our note of it: a load writes them the other way round
    // ([`Title::starve`]), so one whose flag is seen here is known, and the note of one that is
    // between the two stays for the next check.
    if !t.starved() {
        SHORT.store(SHORT.load(Relaxed).saturating_sub(1), Relaxed);
        return false;
    }
    let loads = LOADS_REFUSED.swap(0, std::sync::atomic::Ordering::AcqRel) != 0;
    if limited && !loads {
        t.unstarve();
        SHORT.store(SHORT_FRAMES, Relaxed);
        return false;
    }
    if !limited && !loads && detail_alone(&t) {
        DETAIL_FRAMES.fetch_add(1, Relaxed);
        DETAIL_FRAMES_EVER.fetch_add(1, Relaxed);
        if tells_loads() {
            t.unstarve();
            SHORT.store(SHORT_FRAMES, Relaxed);
            band().short = Some(Instant::now());
            return false;
        }
    }
    if limited {
        yield_to_loads(LONG_REFUSED.swap(0, Relaxed) != 0);
    }
    true
}

/// After that check, which takes the fit's flag down only as refusals it was told of end: the flag
/// is ours while it is not `told` of any.
pub fn after(told: bool) {
    let (Some(t), Some(fit)) = (TITLE.get(), FIT.get()) else { return };
    let ours = THINNING.load(Relaxed) != 0;
    let limit = bound(t);
    let limited = active(t).is_some();
    let held = {
        let mut band = band();
        band.frames = band.frames.saturating_sub(1);
        limit.is_some() && !limited && band.holds(Instant::now())
    };
    let detail = needed::detail();
    LEAST.fetch_min(detail, Relaxed);
    MOST.fetch_max(detail, Relaxed);
    if limit.is_none() && !ours {
        if SET.load(Relaxed) != 0 {
            Locked::take().settle();
        }
        return;
    }
    if told {
        // The title's own from here on.
        THINNING.store(0, Relaxed);
        return;
    }
    let thin = held || limit.is_some_and(|l| thins(SHORT.load(Relaxed) != 0, detail, l));
    if thin && !ours {
        BEGUN.fetch_add(1, Relaxed);
    }
    if thin || ours {
        // SAFETY: the title's flag, a byte in its image, which its thread, this one, writes too.
        unsafe { (fit.flag as *mut u8).write_volatile(u8::from(thin)) };
        THINNING.store(u8::from(thin), Relaxed);
    }
    if limited || SET.load(Relaxed) != 0 {
        // The use may have moved by levels alone, with no hand-out to settle the budget.
        Locked::take().settle();
    }
}

/// The title's fit has just worked out its reserve, on the thread and under the locks of the fit.
pub fn after_reserve() {
    let (Some(t), Some(fit)) = (TITLE.get(), FIT.get()) else { return };
    let Some(limit) = bound(t) else { return };
    // SAFETY: the title's flag, a byte in its image.
    let up = unsafe { (fit.flag as *const u8).read_volatile() } != 0;
    let theirs = up && THINNING.load(Relaxed) == 0;
    let limited = active(t).is_some();
    if theirs && !limited {
        // A load was refused, and the title was told: as it has it.
        return;
    }
    let (short, detail) = (SHORT.load(Relaxed) != 0, needed::detail());
    let give = if limited { u64::MAX } else { band().give(Instant::now(), detail) };
    // The title takes the pool's lock under the fit's too, for the levels it gets next.
    let t = Locked::take();
    t.settle();
    let room = t.budget().saturating_sub(t.used());
    let at = fit.reserve as *mut u64;
    // SAFETY: the title's figure, eight bytes on eight in its image, written by this thread only
    // while it holds the fit's lock.
    unsafe {
        let titles = theirs.then(|| at.read_volatile());
        at.write_volatile(reserve(titles, room, short, detail, limit, give));
    }
}

const MB: u64 = 1 << 20;

/// The limit by the card's room, a step a second.
#[derive(Debug)]
struct Auto {
    /// 0: none now.
    limit: u64,
    least: u64,
    most: u64,
    /// Seconds in a row the card was past its target, and with room to spare.
    over: u32,
    calm: u32,
    /// Seconds a cut still has to show, and what it is held against.
    settle: u32,
    cut: Option<Cut>,
    /// Cuts in a row that did not show, and seconds no further one is made for that.
    idle: u32,
    rest: u32,
    /// Seconds in a row the limit held nothing back and the card had room.
    loose: u32,
}

/// A cut that has yet to show.
#[derive(Debug)]
struct Cut {
    size: u64,
    /// Before it: the limit, the card's use, and what the pool held that is no detail.
    limit: u64,
    used: u64,
    others: u64,
}

/// Seconds past the target before a cut: a load passes it for a moment.
const OVER_SECONDS: u32 = 2;
/// The most of one cut.
const CUT: u64 = 256 * MB;
/// Seconds a cut is given to show on the card.
const SETTLE_SECONDS: u32 = 5;
/// A cut shows where the card's use fell by this part of it.
const SHOWS: u64 = 4;
/// Seconds without a further cut after one that did not show, twice as many after each more in a
/// row, up to this many times as many.
const REST_SECONDS: u32 = 60;
const REST_MOST: u32 = 32;
/// Room under the target past which the limit rises, once it stood for so many seconds, by a step
/// a second. (Loads leave as much of the room, [`super::needed`].)
const RISE_ROOM: u64 = 256 * MB;
const RISE_SECONDS: u32 = 5;
const RISE: u64 = 32 * MB;
/// Seconds of a limit that holds nothing back, with that room, before it goes.
const LOOSE_SECONDS: u32 = 60;

impl Auto {
    /// None yet; down to half of `share` at the least, which is what the textures keep of it
    /// elsewhere ([`yields`]), up to `native`.
    fn new(share: u64, native: u64) -> Auto {
        Auto { limit: 0, least: share / 2, most: native, over: 0, calm: 0, settle: 0, cut: None, idle: 0, rest: 0, loose: 0 }
    }

    /// A second with `used` of the card in use, aimed to stay under `target`, and `detail` in the
    /// pool beside `others`: the limit from now on, 0 for none.
    fn step(&mut self, used: u64, target: u64, detail: u64, others: u64) -> u64 {
        self.rest = self.rest.saturating_sub(1);
        self.over = if used > target { self.over + 1 } else { 0 };
        self.calm = if used + RISE_ROOM < target { self.calm + 1 } else { 0 };
        if self.settle > 0 {
            self.settle -= 1;
            if self.settle > 0 {
                return self.limit;
            }
        }
        if let Some(cut) = self.cut.take() {
            // (What was loaded meanwhile took the room the cut made: that is what it is for.)
            if used + cut.size / SHOWS <= cut.used + others.saturating_sub(cut.others) {
                self.idle = 0;
            } else {
                self.limit = cut.limit;
                self.rest = REST_SECONDS * (1 << self.idle).min(REST_MOST);
                self.idle = (self.idle + 1).min(REST_MOST.ilog2());
                return self.limit;
            }
        }
        if self.over >= OVER_SECONDS && self.rest == 0 {
            // From what is there: a limit over it holds nothing back.
            let from = if self.limit == 0 { detail } else { self.limit.min(detail) };
            let to = from.saturating_sub((used - target).min(CUT)).max(self.least.min(from)) & !0xFFFF;
            if to < from {
                (self.settle, self.cut) = (SETTLE_SECONDS, Some(Cut { size: from - to, limit: self.limit, used, others }));
                self.limit = to;
            }
        } else if self.limit != 0 && self.calm >= RISE_SECONDS {
            // Free past what a thinning leaves and a step: it holds nothing back.
            if detail + SPARE + CLEAR + RISE > self.limit {
                self.limit = (self.limit + RISE).min(self.most);
                self.loose = 0;
            } else {
                self.loose += 1;
            }
        } else {
            self.loose = 0;
        }
        if self.loose >= LOOSE_SECONDS {
            (self.limit, self.loose) = (0, 0);
        }
        self.limit
    }
}

static AUTO: Mutex<Option<Auto>> = Mutex::new(None);
/// Whether there is one.
static BY_ROOM: AtomicU8 = AtomicU8::new(0);

/// Whether the limit goes by the card's room (`auto`). It rises only with more room under the target than
/// loads leave with `LARP_POOL_LINES`, so the two are not had together ([`needed::lines`]).
pub(super) fn by_room() -> bool {
    BY_ROOM.load(Relaxed) != 0
}

#[cfg(test)]
pub(super) fn set_by_room(on: bool) {
    BY_ROOM.store(on.into(), Relaxed);
}

/// Seconds since the figures were last said.
static SINCE: AtomicU64 = AtomicU64::new(0);

/// Once a second, out of the title's locks, with the card's use and target: the limit by itself, and
/// the line it is judged by, every ten seconds with a limit and every minute without.
pub(crate) fn second(card: Option<(u64, u64)>) {
    let Some(t) = TITLE.get().filter(|_| ARENA[1].load(Relaxed) != 0) else { return };
    take();
    if !t.streaming_pause() {
        ease();
    }
    needed::second(card);
    grown::second(t, card);
    let detail = needed::detail();
    if let (Some((used, target)), Some(auto)) = (card, AUTO.lock().unwrap_or_else(|e| e.into_inner()).as_mut()) {
        // Neither while it rests: the card fills for the place the title waits for.
        if !t.streaming_pause() && !in_menu() {
            let limit = auto.step(used, target, detail, t.used().saturating_sub(detail));
            let was = LIMIT.swap(limit, Relaxed);
            if (was == 0) != (limit == 0) {
                tracing::info!(
                    limit_mb = limit >> 20,
                    detail_mb = detail >> 20,
                    card_mb = used >> 20,
                    target_mb = target >> 20,
                    "streamed textures: {}",
                    if limit != 0 { "the card is past its target: their detail is limited from here" } else { "the card has room: no limit any more" }
                );
            }
        }
    }
    let limit = LIMIT.load(Relaxed);
    let every = if limit != 0 { 10 } else { 60 };
    if SINCE.fetch_add(1, Relaxed) + 1 < every || !needed::counts_detail() {
        return;
    }
    SINCE.store(0, Relaxed);
    let (least, most) = (LEAST.swap(u64::MAX, Relaxed).min(detail), MOST.swap(0, Relaxed).max(detail));
    let (card_mb, target_mb) = card.map_or((0, 0), |(used, target)| (used >> 20, target >> 20));
    tracing::info!(
        limit_mb = limit >> 20,
        for_loads_mb = YIELD.load(Relaxed) >> 20,
        detail_mb = detail >> 20,
        least_mb = least >> 20,
        most_mb = most >> 20,
        thinnings = BEGUN.swap(0, Relaxed),
        given_mb = GIVEN.swap(0, Relaxed) >> 20,
        pool_mb = t.used() >> 20,
        budget_mb = t.budget() >> 20,
        card_mb,
        target_mb,
        "streamed textures: detail in the pool (limit 0: none; for_loads: what it counts as at the most as loads were refused, 0: as it is; the least and the most since the last such line; given: levels given back a few at a time, with LARP_POOL_TELL_LOADS)"
    );
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::{MIB, T_PAUSE, T_STARVED, title_of_statics};
    use super::*;

    static T_FLAG: AtomicU8 = AtomicU8::new(0);
    static T_RESERVE: AtomicU64 = AtomicU64::new(0);

    thread_local! {
        pub(super) static TELLS_LOADS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[test]
    fn telling_loads_alone_is_off_unless_asked_for() {
        for (v, on) in [(None, false), (Some(""), false), (Some("0"), false), (Some(" 1 "), true), (Some("ON"), true)] {
            assert_eq!(asked_on(v), on, "{v:?}");
        }
    }

    /// The title's ladder over a refused pool, as its check and its unloading go by it: a class of
    /// objects less is asked for at each step, and all are again in the first frame without a refusal.
    #[derive(Default)]
    struct Ladder {
        was: bool,
        left_out: u32,
        /// The most classes left out, frames told, and times all of them came back.
        most: u32,
        told: u32,
        back: u32,
        thinned: u32,
    }

    impl Ladder {
        fn frame(&mut self) {
            super::super::before_pressure_check();
            let told = before();
            // The title's check: it takes the flag down, and its fit's flag goes with the refusals.
            let refused = T_STARVED.swap(0, Relaxed) != 0;
            assert_eq!(told, refused);
            if refused {
                self.left_out = (self.left_out + 1).min(7);
                T_FLAG.store(1, Relaxed);
            } else if self.was {
                self.back += 1;
                self.left_out = 0;
                T_FLAG.store(0, Relaxed);
            }
            self.was = refused;
            after(told);
            self.most = self.most.max(self.left_out);
            self.told += u32::from(refused);
            self.thinned += u32::from(T_FLAG.load(Relaxed) != 0);
        }
    }

    /// A fast drive with the pool at its lowered budget: in most frames loads come in by a loan while
    /// the textures hold more than half their share, or a texture level does not fit. No load is
    /// ever refused. Told of each such frame the title drops classes of objects and asks for them
    /// again, over and over; told of loads alone it never does, and the textures are thinned
    /// all the same.
    #[test]
    fn a_drive_in_which_every_load_comes_in_drops_no_objects() {
        let drive = |loads_alone: bool| {
            const LOW: u64 = 3000 * MIB;
            let _serial = limited(0, LOW, LOW, 700 * MIB);
            needed::tests::forget();
            crate::cardmem::set_room(Some(0));
            TELLS_LOADS.set(loads_alone);
            let mut title = Ladder::default();
            for n in 0..600u32 {
                if n % 10 < 7 {
                    assert!(needed::tests::try_load(100 + n, 2, MIB), "frame {n}: lent for");
                } else if n % 10 == 7 {
                    // The title's own reservation of a texture level.
                    T_STARVED.store(1, Relaxed);
                }
                title.frame();
                // What was passed goes, as fast as the new comes.
                let t = Locked::take();
                t.set_used(LOW);
                t.settle();
            }
            title
        };
        let all = drive(false);
        assert_eq!((all.told, all.most, all.back, all.thinned), (480, 7, 60, 480));
        assert_eq!(detail_frames().0, 480, "counted as such");
        let loads = drive(true);
        assert_eq!((loads.told, loads.most, loads.back, loads.thinned), (0, 0, 0, 600), "the fit's flag stays up from the first");
    }

    /// A load that is refused is told as ever, also beside texture levels that do not fit, and so is
    /// everything while the title holds its game; with the title's own budget nothing is changed.
    #[test]
    fn a_refused_load_is_told_whatever_else_did_not_fit() {
        const LOW: u64 = 3000 * MIB;
        let _serial = limited(0, LOW, LOW, 0);
        needed::tests::forget();
        crate::cardmem::set_room(Some(0));
        TELLS_LOADS.set(true);
        let detail = || T_STARVED.store(1, Relaxed);
        assert!(!needed::tests::try_load(1, 2, 4 * MIB));
        detail();
        assert!(before() && Locked::take().starved());
        after(true);
        // Left out as nothing changed, the load is still refused.
        assert!(!needed::tests::try_load(1, 2, 4 * MIB));
        assert!(before());
        after(true);
        detail();
        assert!(!before() && !Locked::take().starved());
        after(false);
        assert_eq!(T_FLAG.load(Relaxed), 1);
        assert!(!before());
        after(false);
        assert_eq!(T_FLAG.load(Relaxed), 1, "up as long as nothing is given back");
        band().short = Instant::now().checked_sub(QUIET);
        SHORT.store(0, Relaxed);
        assert!(!before());
        after(false);
        assert_eq!(T_FLAG.load(Relaxed), 0);
        for by_pause in [true, false] {
            pressure::tests::hold(by_pause, true);
            detail();
            assert!(before());
            after(true);
            pressure::tests::hold(by_pause, false);
            T_STARVED.store(0, Relaxed);
        }
        LOWERED.store(0, Relaxed);
        detail();
        assert!(before());
    }

    /// The band by its parts: what it leaves the textures stands while a thinning shows in the use,
    /// nothing goes back before it was quiet, and then by the time that went by.
    #[test]
    fn the_band_holds_and_gives_back_slowly() {
        let (mut b, now) = (Band::NONE, Instant::now());
        let after = |ms| now + Duration::from_millis(ms);
        assert_eq!(b.limit(false, 2900 * MIB, 3000 * MIB, 700 * MIB, 0), 800 * MIB);
        assert_eq!(b.limit(true, 2990 * MIB, 3000 * MIB, 700 * MIB, 0), 710 * MIB);
        // Thinned to 32 MB under it, and not again for the use that lags.
        let by = |short, detail, give| 3000 * MIB as i64 - reserve(None, 3000 * MIB, short, detail, 710 * MIB, give) as i64;
        assert_eq!(by(true, 700 * MIB, 0), -22 * MIB as i64);
        assert_eq!(b.limit(true, 2990 * MIB, 3000 * MIB, 678 * MIB, 0), 710 * MIB);
        assert_eq!(by(true, 678 * MIB, 0), 0);
        assert_eq!(by(false, 650 * MIB, u64::MAX), 0, "held up to 64 MB");
        assert_eq!(by(false, 640 * MIB, 4 * MIB), 4 * MIB as i64);
        assert_eq!(Band { ..Band::NONE }.limit(true, 3200 * MIB, 3000 * MIB, 400 * MIB, 738 * MIB), 369 * MIB, "half their share is theirs");
        b.short = Some(now);
        assert_eq!(b.give(now, 610 * MIB), 0);
        assert_eq!(b.give(after(1999), 610 * MIB), 0);
        assert!(b.holds(after(1999)) && !b.holds(after(2000)));
        // 100 MB free: 50 a second.
        assert_eq!(b.give(after(2199), 610 * MIB), 10 * MIB);
        assert_eq!(b.give(after(2199), 614 * MIB), 6 * MIB, "less what was taken");
        assert_eq!(b.give(after(9000), 614 * MIB), GIVE_MOST);
        b.short = Some(after(9001));
        assert_eq!(b.give(after(9002), 614 * MIB), 0);
    }

    /// What a drive on a full pool made in the model: frames short of a level, levels put back and
    /// their bytes, of these such as had been read within the last 512 MB, and by the frame the 95th
    /// percentile and the most of them.
    #[derive(Debug)]
    struct Driven {
        short: usize,
        thinnings: usize,
        levels: usize,
        mb: u64,
        again_mb: u64,
        p95: usize,
        most: usize,
        detail_mb: u64,
    }

    /// Seventy seconds of a drive at 30 frames a second in the model of the title's fit: 3000 MB of
    /// pool, models that come and go, and textures whose order turns with the way driven. `band`: by
    /// the rule here, else with the fit's flag up in each frame in which a level was short.
    fn driven(band: bool, turn: u64, others: u64) -> Driven {
        const LOW: u64 = 3000 * MIB;
        const N: usize = 600;
        /// The world's first filling is none of it.
        const FIRST: u64 = 300;
        let (mut m, mut b, start) = (Model::new(N as u64, 0), Band::NONE, Instant::now());
        m.used += others * MIB;
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let (mut models, mut world) = (Vec::<(u64, u64)>::new(), 0u64);
        let (mut up, mut short) = (0u64, 0u8);
        let (mut sent, mut read) = (0u64, vec![[None::<u64>; 4]; N]);
        let mut of = Driven { short: 0, thinnings: 0, levels: 0, mb: 0, again_mb: 0, p95: 0, most: 0, detail_mb: 0 };
        let (mut by_frame, mut sent_first) = (Vec::new(), 0);
        for frame in 0..2100 + FIRST {
            m.used -= m.leaving.iter().filter(|l| l.0 == frame).map(|l| l.1).sum::<u64>();
            m.leaving.retain(|l| l.0 > frame);
            // The nearest are the first: the way driven brings others there.
            if turn != 0 && frame % turn == 0 {
                m.textures.rotate_left(1);
                read.rotate_left(1);
                m.caps.rotate_left(1);
            }
            // Models: some 90 MB a second in, as much out some seconds later, more and less in turns.
            let wave = if frame / 90 % 2 == 0 { 9 } else { 4 };
            let mut refused = false;
            for _ in 0..next(wave) {
                let size = (1 + next(16)) * MIB / 8;
                // (Lent for where it does not fit, and the textures are to make room if they have some.)
                refused |= m.used + size > LOW && m.detail() > 369 * MIB;
                m.used += size;
                world += size;
                models.push((frame + 60 + next(240), size));
            }
            for gone in models.iter().filter(|l| l.0 == frame) {
                m.used -= gone.1;
                world -= gone.1;
            }
            models.retain(|l| l.0 > frame);
            m.budget = LOW.max(m.used);
            let now = start + Duration::from_millis(frame * 33);
            let was = (short, up);
            if band && short > 0 || up > 0 || m.thinned() {
                let reserve = if band {
                    let limit = b.limit(short > 0, m.used, m.budget, m.detail(), 738 * MIB);
                    let give = b.give(now, m.detail());
                    reserve(None, m.budget - m.used, short > 0, m.detail(), limit, give)
                } else {
                    // The title's own grows to its whole budget within a second of its flag.
                    m.budget * up.saturating_sub(1).min(30) / 30
                };
                m.fit(reserve);
            }
            let before: Vec<u32> = m.textures.iter().map(|t| t.1).collect();
            refused |= m.batch(frame);
            let mut levels = 0;
            for i in 0..N {
                let (full, off) = m.textures[i];
                for level in off..before[i] {
                    let bytes = Model::size((full, level)) - Model::size((full, level + 1));
                    let again = read[i][level as usize].is_some_and(|at| sent - at < 512 * MIB);
                    sent += bytes;
                    read[i][level as usize] = Some(sent);
                    levels += 1;
                    of.again_mb += if again { bytes } else { 0 };
                }
            }
            b.frames = b.frames.saturating_sub(1);
            if frame == FIRST {
                (of, sent_first, by_frame) = (Driven { short: 0, thinnings: 0, levels: 0, mb: 0, again_mb: 0, p95: 0, most: 0, detail_mb: 0 }, sent, Vec::new());
                levels = 0;
            }
            if refused {
                b.short = Some(now);
                of.short += 1;
            }
            short = if refused { SHORT_FRAMES } else { short.saturating_sub(1) };
            up = if band { u64::from(b.holds(now)) } else if refused { up + 1 } else { 0 };
            of.thinnings += usize::from(up > 0 && was.1 == 0);
            by_frame.push(levels);
            of.levels += levels;
            of.detail_mb += m.detail() / MIB;
        }
        assert!(world < LOW);
        (of.mb, of.again_mb, of.detail_mb) = ((sent - sent_first) / MIB, of.again_mb / MIB, of.detail_mb / 2100);
        by_frame.sort_unstable();
        (of.p95, of.most) = (by_frame[by_frame.len() * 95 / 100], by_frame[by_frame.len() - 1]);
        of
    }

    /// With the title not told, a drive on a full pool: in the band fewer levels go out and come back,
    /// fewer in one frame. (The model makes more of it than the game: it is held to the direction.)
    #[test]
    fn in_the_band_levels_do_not_go_round() {
        for others in [300, 500, 700] {
            for turn in [0, 30, 10, 4] {
                let (was, is) = (driven(false, turn, others), driven(true, turn, others));
                println!("{others} a texture nearer every {turn} frames:\n  as it was {was:?}\n  the band  {is:?}");
                assert!(is.levels * 10 < was.levels && is.mb * 10 < was.mb && is.again_mb * 5 < was.again_mb);
                assert!(is.p95 * 10 < was.p95 && is.most * 2 < was.most && is.thinnings * 5 < was.thinnings);
                assert!(is.short < was.short && is.detail_mb > was.detail_mb, "and no detail is lost for it");
            }
        }
    }

    /// No limit, as every other test has it.
    pub(in super::super) fn clear() {
        *band() = Band::NONE;
        for a in [&LIMIT, &BEGUN, &YIELD, &YIELD_CALM, &GIVEN] {
            a.store(0, Relaxed);
        }
        TELLS_LOADS.set(false);
        DETAIL_FRAMES.store(0, Relaxed);
        for a in [&THINNING, &SHORT, &LOADS_REFUSED, &LONG_REFUSED, &YIELDING, &SET, &T_FLAG] {
            a.store(0, Relaxed);
        }
        NATIVE.store(3977 * MIB, Relaxed);
        SHARE_OF.store(1446 * MIB, Relaxed);
        *ASKED.lock().unwrap_or_else(|e| e.into_inner()) = (Asked::Off, false);
        *AUTO.lock().unwrap_or_else(|e| e.into_inner()) = None;
        install(Fit { flag: T_FLAG.as_ptr() as usize, reserve: T_RESERVE.as_ptr() as usize });
    }

    fn limited(limit: u64, used: u64, lowered: u64, detail: u64) -> std::sync::MutexGuard<'static, ()> {
        let serial = title_of_statics(used, lowered.max(1));
        LOWERED.store(lowered, Relaxed);
        needed::SHARE.store(738 * MIB, Relaxed);
        needed::tests::set_detail(detail);
        LIMIT.store(limit, Relaxed);
        serial
    }

    #[test]
    fn the_switch_is_off_unless_asked_for() {
        for (v, to, value) in [
            ("", Asked::Off, 0.0),
            ("  ", Asked::Off, 0.0),
            ("0", Asked::Off, 0.0),
            ("off", Asked::Off, 0.0),
            ("800", Asked::Fixed(800 * MIB), 800.0),
            ("800 MB", Asked::Fixed(800 * MIB), 800.0),
            ("8", Asked::Fixed(64 * MIB), 64.0),
            (" Auto ", Asked::Auto, AUTO_VALUE),
            ("share", Asked::Share, SHARE_VALUE),
        ] {
            assert_eq!((parse(v), value_of(v)), (Some(to), Some(value)), "{v:?}");
        }
        assert_eq!(value_of("much"), None);
    }

    /// The menu's choice while the title runs: taken at the next second, and with none again the
    /// budget and the title's flag are as they were.
    #[test]
    fn a_choice_in_play_comes_and_goes() {
        let limited = |to: f64| {
            ask(to);
            take();
            after(before());
            (Locked::take().budget(), T_FLAG.load(Relaxed), LIMIT.load(Relaxed))
        };
        for (lowered, without) in [(3000 * MIB, 3000 * MIB), (0, 3977 * MIB)] {
            let _serial = super::tests::limited(0, 2000 * MIB, lowered, 720 * MIB);
            Locked::take().set_budget(without);
            assert_eq!(limited(700.0), (2000 * MIB, 1, 700 * MIB));
            assert_eq!(limited(800.0), (2080 * MIB, 0, 800 * MIB));
            limited(700.0);
            assert_eq!(limited(0.0), (without, 0, 0));
            // By the card's room: none yet.
            assert_eq!(limited(AUTO_VALUE), (without, 0, 0));
            assert_eq!(limited(0.0), (without, 0, 0));
        }
    }

    /// With none asked for, a card far past its target for minutes changes nothing: the title reads
    /// its lowered budget, its flags are its own, and a load that waited goes past the budget.
    #[test]
    fn with_none_asked_for_nothing_acts_on_a_full_card() {
        let _serial = limited(0, 1300 * MIB, 2500 * MIB, 700 * MIB);
        *ASKED.lock().unwrap() = (parse("").unwrap(), true);
        take();
        assert_eq!(now(), None);
        Locked::take().set_budget(2500 * MIB);
        T_RESERVE.store(77, Relaxed);
        for _ in 0..180 {
            second(Some((6000 * MIB, 5500 * MIB)));
            assert!(!before());
            after(false);
            after_reserve();
        }
        assert_eq!((LIMIT.load(Relaxed), SET.load(Relaxed), T_FLAG.load(Relaxed)), (0, 0, 0));
        assert_eq!((Locked::take().budget(), T_RESERVE.load(Relaxed)), (2500 * MIB, 77));
        // A refused pool is told to the title, whether a load's or a texture's.
        Locked::take().starve();
        assert!(before());
        after(true);
        assert_eq!((T_FLAG.load(Relaxed), YIELD.load(Relaxed)), (0, 0));
    }

    /// Whatever the use, the detail and the limit: the budget the title reads is never under the
    /// use, leaves the detail what is under the limit and no more, and stays in the title's own.
    #[test]
    fn the_budget_the_title_reads_is_never_under_the_use() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let native = 3977 * MIB;
        for _ in 0..200_000 {
            let used = next(4200 * MIB);
            let (detail, limit) = (next(used + 1), next(2000 * MIB));
            let v = visible(used, detail, limit, native);
            assert!(v >= used && v & 0xFFFF == 0);
            assert!(v - used <= limit.saturating_sub(detail) + 0xFFFF);
            assert!(v <= native || v - used <= 0xFFFF);
        }
    }

    #[test]
    fn detail_and_loads_are_held_apart() {
        // 1300 MB of other things and 700 of detail in the title's own pool, 800 allowed.
        let _serial = limited(800 * MIB, 2000 * MIB, 0, 700 * MIB);
        let t = Locked::take();
        t.settle();
        assert_eq!(t.budget(), 2100 * MIB);
        // A load does not ask for the textures' room, and does not take it.
        assert!(t.lend(500 * MIB));
        t.set_used(2500 * MIB);
        t.settle();
        assert_eq!(t.budget(), 2600 * MIB);
        assert!(!t.lend(1478 * MIB), "past the title's own");
        assert!(stays_refused(&t, 1478 * MIB) && !stays_refused(&t, 1477 * MIB));
        // A limit lowered under what is there leaves the budget at the use.
        LIMIT.store(600 * MIB, Relaxed);
        t.settle();
        assert_eq!(t.budget(), 2500 * MIB);
    }

    #[test]
    fn with_a_lowered_budget_loads_keep_their_bound_and_the_pause_its_rules() {
        let _serial = limited(738 * MIB, 2000 * MIB, 2000 * MIB, 738 * MIB);
        crate::cardmem::set_room(Some(0));
        let t = Locked::take();
        t.settle();
        assert!(!t.lend(MIB), "asked for by nobody we lend to");
        needed::LOADING.set(Some(needed::Who::Script));
        assert!(t.lend(500 * MIB));
        needed::LOADING.set(None);
        t.settle();
        assert_eq!(t.budget(), 2000 * MIB);
        T_PAUSE.store(STREAMING_PAUSE, Relaxed);
        assert_eq!(active(&t), None);
        // The pause finds the budget it has without a limit, and is left at the limit's.
        for (lowered, to) in [(2200 * MIB, 2200 * MIB), (0, 3977 * MIB)] {
            LOWERED.store(lowered, Relaxed);
            T_PAUSE.store(0, Relaxed);
            t.settle();
            assert_eq!(t.budget(), 2000 * MIB);
            T_PAUSE.store(STREAMING_PAUSE, Relaxed);
            crate::cardmem::set_room(Some(4096 * MIB));
            t.settle();
            assert_eq!(t.budget(), to);
        }
        T_PAUSE.store(0, Relaxed);
    }

    /// With a limit a load refused for long has the bound it has without one, a retry without the
    /// lock knows it, and the title is told.
    #[test]
    fn a_late_load_has_its_bound_with_a_limit_too() {
        let _serial = limited(186 * MIB, 2000 * MIB, 2000 * MIB, 300 * MIB);
        crate::cardmem::set_room(Some(0));
        let t = Locked::take();
        t.settle();
        for (who, most) in [
            (needed::Who::Other, 2000 * MIB),
            (needed::Who::Late, 2256 * MIB),
            (needed::Who::Screen, 2384 * MIB),
            (needed::Who::Script, 3977 * MIB),
        ] {
            needed::LOADING.set(Some(who));
            assert_eq!(t.load_cap(), most, "{who:?}");
            let fits = most - 2000 * MIB;
            assert!(stays_refused(&t, fits + 1) && !t.lend(fits + 1));
            assert!(!t.starved());
            if fits != 0 {
                assert!(!stays_refused(&t, fits) && t.lend(fits));
                assert_eq!(t.starved(), who == needed::Who::Late);
                t.unstarve();
            }
            t.settle();
            assert_eq!(t.budget(), 2000 * MIB);
        }
        // Told as of a refused load, not as of a level that did not fit.
        needed::LOADING.set(Some(needed::Who::Late));
        assert!(t.lend(MIB));
        needed::LOADING.set(None);
        drop(t);
        assert!(before());
    }

    /// The title's flag: raised for the limit alone, let be while loads are refused, and the title
    /// not told of levels that did not fit.
    #[test]
    fn only_a_refused_load_is_told_to_the_title() {
        let _serial = limited(700 * MIB, 2000 * MIB, 0, 700 * MIB);
        let frame = || {
            let loads = before();
            let told = Locked::take().starved();
            Locked::take().unstarve();
            after(loads);
            (told, T_FLAG.load(Relaxed))
        };
        assert_eq!(frame(), (false, 0));
        // Over the limit: the flag, until the detail is back at it.
        needed::tests::set_detail(720 * MIB);
        assert_eq!(frame(), (false, 1));
        // However often the fit runs before the next frame, it asks for the same end.
        for detail in [720, 690, 668] {
            needed::tests::set_detail(detail * MIB);
            T_RESERVE.store(3000 * MIB, Relaxed);
            after_reserve();
            let t = Locked::take();
            let by = (t.budget() - t.used()) as i64 - T_RESERVE.load(Relaxed) as i64;
            assert_eq!(by, if detail == 720 { -52 << 20 } else { 0 }, "{detail}");
        }
        assert_eq!(frame(), (false, 0));
        needed::tests::set_detail(705 * MIB);
        assert_eq!(frame(), (false, 0), "a few textures over begin nothing");
        assert_eq!(BEGUN.load(Relaxed), 1);
        // The title's own refusal of a batch of levels.
        needed::tests::set_detail(690 * MIB);
        // SAFETY: the test's byte in the title's place.
        unsafe { (title().starved as *mut u8).write_volatile(1) };
        assert_eq!(frame(), (false, 1), "thinned for the nearer ones, no word of it to the title");
        for _ in 0..SHORT_FRAMES {
            frame();
        }
        assert_eq!(frame().1, 0);
        needed::tests::set_detail(700 * MIB);
        // A refused load: told, and the flag is the title's.
        title().starve();
        T_FLAG.store(1, Relaxed);
        assert_eq!(frame(), (true, 1));
        T_RESERVE.store(3000 * MIB, Relaxed);
        after_reserve();
        assert_eq!(T_RESERVE.load(Relaxed), FOR_LOADS, "bounded");
        needed::tests::set_detail(500 * MIB);
        after_reserve();
        assert_eq!(T_RESERVE.load(Relaxed), FOR_LOADS, "what is free counts for it");
        needed::tests::set_detail(700 * MIB);
        // Between a load's note and the title's flag: our flag stays ours, and the load is told of
        // at the next check.
        needed::tests::set_detail(720 * MIB);
        frame();
        loads_refused();
        assert_eq!((frame(), THINNING.load(Relaxed)), ((false, 1), 1));
        title().starve();
        assert_eq!(frame(), (true, 1));
    }

    #[test]
    fn without_a_limit_the_title_is_left_alone() {
        let _serial = limited(0, 2000 * MIB, 0, 700 * MIB);
        title().starve();
        T_FLAG.store(1, Relaxed);
        T_RESERVE.store(5, Relaxed);
        after(before());
        after_reserve();
        assert!(Locked::take().starved());
        assert_eq!((T_FLAG.load(Relaxed), T_RESERVE.load(Relaxed)), (1, 5));
    }

    /// The rules as they first were, which a run showed to go round and round: half a minute with
    /// the camera still between the limit and 32 MB under it, five to ten thinnings every ten
    /// seconds, and down to 376 MB of 638 as the game loaded. For the model to be held to.
    fn first_reserve(thinning: bool, short: bool, detail: u64, limit: u64) -> u64 {
        if thinning { detail.saturating_sub(limit) + if short { 32 * MIB } else { 0 } } else { 0 }
    }

    /// A model of the title's fit and its batch of levels, as its code has them.
    /// - The fit works from what each texture holds: what they hold and what is free less the
    ///   reserve is what they may, the last in its order losing levels first.
    /// - The batch then gives levels back and takes new ones, each while it fits under the budget;
    ///   it stops at the first that does not. A level given back leaves the count of the detail at
    ///   once and the use three frames later. The use counts blocks of 64 KiB, the detail pages.
    struct Model {
        /// Each texture's size at its finest level, and the levels off it now; a level is a quarter.
        textures: Vec<(u64, u32)>,
        caps: Vec<u32>,
        /// Textures that come and go with who walks and drives by, no matter for the fit.
        passing: Vec<(u64, bool, bool)>,
        used: u64,
        budget: u64,
        leaving: Vec<(u64, u64)>,
    }

    impl Model {
        fn new(n: u64, passing: u64) -> Model {
            let textures: Vec<_> = (0..n).map(|i| (((1 + i * 7 % 11) * 512 << 10) + (i * 13 % 16) * 4096, 3)).collect();
            Model {
                caps: vec![0; textures.len()],
                used: 1300 * MIB + textures.iter().map(|&t| Self::blocks(Self::size(t))).sum::<u64>(),
                textures,
                passing: (0..passing).map(|i| ((1 + i % 3) * MIB, false, false)).collect(),
                budget: 0,
                leaving: Vec::new(),
            }
        }
        fn size((full, off): (u64, u32)) -> u64 {
            full >> (2 * off)
        }
        fn blocks(n: u64) -> u64 {
            n.next_multiple_of(0x10000)
        }
        fn detail(&self) -> u64 {
            self.textures.iter().map(|&t| Self::size(t)).sum::<u64>()
                + self.passing.iter().filter(|p| p.1).map(|p| p.0).sum::<u64>()
        }
        fn settle(&mut self, limit: u64) {
            self.budget = visible(self.used, self.detail(), limit, 3977 * MIB);
        }
        fn thinned(&self) -> bool {
            self.caps.iter().any(|&c| c != 0)
        }
        fn fit(&mut self, reserve: u64) {
            let held: u64 = self.textures.iter().map(|&t| Self::size(t)).sum();
            let most = held as i64 + self.budget as i64 - self.used as i64 - reserve as i64;
            let mut sum: i64 = self.textures.iter().map(|t| t.0 as i64).sum();
            self.caps.fill(0);
            for off in 1..=3 {
                for i in (0..self.textures.len()).rev() {
                    if sum <= most {
                        return;
                    }
                    let full = self.textures[i].0;
                    sum -= (Self::size((full, off - 1)) - Self::size((full, off))) as i64;
                    self.caps[i] = off;
                }
            }
        }
        /// Whether a level did not fit.
        fn batch(&mut self, frame: u64) -> bool {
            for i in 0..self.textures.len() {
                let (full, off) = self.textures[i];
                if self.caps[i] > off {
                    let gone = Self::blocks(full >> (2 * off)) - Self::blocks(full >> (2 * self.caps[i]));
                    self.leaving.push((frame + 3, gone));
                    self.textures[i].1 = self.caps[i];
                }
            }
            for p in &mut self.passing {
                if p.1 && !p.2 {
                    p.1 = false;
                    self.leaving.push((frame + 3, p.0));
                }
            }
            let mut moved = 0;
            for i in 0..self.passing.len() {
                let p = self.passing[i];
                if p.2 && !p.1 {
                    if self.used + p.0 > self.budget {
                        return true;
                    }
                    self.used += p.0;
                    self.passing[i].1 = true;
                }
            }
            for i in 0..self.textures.len() {
                let (full, off) = self.textures[i];
                if self.caps[i] < off && moved < 40 {
                    let more = Self::blocks(full >> (2 * self.caps[i])) - Self::blocks(full >> (2 * off));
                    if self.used + more > self.budget {
                        return true;
                    }
                    self.used += more;
                    self.textures[i].1 = self.caps[i];
                    moved += 1;
                }
            }
            false
        }
    }

    /// What a frame of the model left: the detail, and whether a thinning began.
    type Seen = Vec<(u64, bool)>;

    /// The model by the rules here or as they first were, at 30 frames a second: ten seconds of
    /// loading, with eight passes of the fit a frame, then one, which is what the least detail of
    /// that run comes to. `loads`: refused all along.
    fn play(first: bool, loads: bool, passing: u64, frames: u64, limit: impl Fn(u64) -> u64) -> Seen {
        let mut m = Model::new(600, passing);
        let (mut thinning, mut short, mut told) = (false, 0u32, 0u64);
        (0..frames)
            .map(|frame| {
                let limit = limit(frame);
                m.used -= m.leaving.iter().filter(|l| l.0 == frame).map(|l| l.1).sum::<u64>();
                m.leaving.retain(|l| l.0 > frame);
                if passing != 0 {
                    // One comes and another goes, all the time.
                    let i = (frame / 4 % passing) as usize;
                    m.passing[i].2 = frame / 4 / passing % 2 == 0;
                }
                m.settle(limit);
                let mut refused = false;
                for _ in 0..if frame < 300 { 8 } else { 1 } {
                    if thinning || loads || m.thinned() {
                        let reserve = if first {
                            first_reserve(thinning, short > 0, m.detail(), limit)
                        } else {
                            m.settle(limit);
                            // The title's own is at its whole budget after a second.
                            let titles = loads.then(|| m.budget * told.min(30) / 30);
                            reserve(titles, m.budget - m.used, short > 0, m.detail(), limit, u64::MAX)
                        };
                        m.fit(reserve);
                    }
                    refused |= m.batch(frame);
                }
                short = match (refused, first) {
                    (true, true) => 30,
                    (true, false) => u32::from(SHORT_FRAMES),
                    _ => short.saturating_sub(1),
                };
                let was = thinning;
                thinning = if first {
                    short > 0 || m.detail() > limit + if was { 0 } else { OVER }
                } else {
                    thins(short > 0, m.detail(), limit)
                };
                told += u64::from(loads);
                (m.detail(), thinning && !was)
            })
            .collect()
    }

    /// The least and the most detail in MB, and the thinnings begun.
    fn sum(seen: &[(u64, bool)]) -> (u64, u64, usize) {
        let mb = seen.iter().map(|s| s.0 / MIB);
        (mb.clone().min().unwrap(), mb.max().unwrap(), seen.iter().filter(|s| s.1).count())
    }

    /// The model does what the run did, by the rules of then.
    #[test]
    fn the_model_goes_round_by_the_first_rules_as_the_game_did() {
        let seen = play(true, false, 12, 1800, |_| 638 * MIB);
        let load = sum(&seen[60..300]);
        assert!(load.0 < 450, "far under as it loads: {load:?}");
        for ten in seen[600..].chunks(300) {
            let (least, most, begun) = sum(ten);
            assert!((590..=610).contains(&least) && (634..=638).contains(&most) && (3..=12).contains(&begun), "{:?}", sum(ten));
        }
    }

    #[test]
    fn with_a_still_camera_nothing_is_thinned() {
        for passing in [0, 12] {
            let seen = play(false, false, passing, 1800, |_| 638 * MIB);
            // As it loads too: no further under the limit than what is held.
            let (least, most, _) = sum(&seen[60..300]);
            assert!(least >= 638 - 64 && most <= 638, "{passing}: {:?}", sum(&seen[60..300]));
            let (least, most, begun) = sum(&seen[300..]);
            assert_eq!(begun, 0, "{passing}: {least} to {most} MB");
            assert!(least >= 638 - 64 && most <= 638, "{passing}: {least} to {most} MB");
        }
    }

    /// A limit that falls and rises: the detail follows, down within a second.
    #[test]
    fn the_models_detail_follows_the_limit() {
        let seen = play(false, false, 12, 1800, |f| if (600..1200).contains(&f) { 500 * MIB } else { 800 * MIB });
        assert!(seen[630].0 <= 500 * MIB);
        for (range, limit) in [(300..600, 800), (640..1200, 500), (1300..1800, 800)] {
            let (least, most, _) = sum(&seen[range.clone()]);
            assert!(most <= limit && least >= limit - 64, "{range:?}: {least} to {most} MB");
        }
        assert!(sum(&seen[640..]).2 <= 1);
    }

    /// Loads refused without end: the bounded part under the limit and no further.
    #[test]
    fn refused_loads_take_no_more_than_their_part() {
        let seen = play(false, true, 12, 900, |_| 800 * MIB);
        let (least, most, _) = sum(&seen[120..]);
        assert!(least >= 800 - FOR_LOADS / MIB - 40 && most <= 800, "{least} to {most} MB");
    }

    /// The title's fit with a limit of `limit`, a frame at a time, by the rules here: `used` in the
    /// pool of 2000 MB, `detail` of it texture detail, of which 1400 MB are wanted.
    struct Fitted {
        detail: u64,
    }

    impl Fitted {
        fn new(detail: u64) -> Fitted {
            needed::SHARE.store(747 * MIB, Relaxed);
            needed::tests::forget();
            crate::cardmem::set_room(Some(0));
            Locked::take().settle();
            Fitted { detail }
        }
        /// One frame, the load `id` of 4 MB tried in it; whether that came in.
        fn frame(&mut self, id: Option<u32>) -> bool {
            let came = id.is_some_and(|id| needed::tests::try_load(id, 6, 4 * MIB));
            let told = before();
            Locked::take().unstarve();
            if told {
                // The title's own: its flag, and in the end its whole budget to be left free.
                T_FLAG.store(1, Relaxed);
                T_RESERVE.store(3977 * MIB, Relaxed);
            } else if THINNING.load(Relaxed) == 0 {
                T_FLAG.store(0, Relaxed);
            }
            after(told);
            after_reserve();
            let t = Locked::take();
            let by = (t.budget() - t.used()) as i64 - T_RESERVE.load(Relaxed) as i64;
            let to = (self.detail as i64 + by).clamp(0, WANTED as i64) as u64;
            t.set_used(t.used() - self.detail + to);
            self.detail = to;
            needed::tests::set_detail(to);
            t.settle();
            came
        }
    }

    /// A limit set by hand over the textures' share, with the pool past what any load but a
    /// script's may fill it to: a load that waits gets in, the textures giving way for it.
    #[test]
    fn a_load_gets_in_whatever_limit_was_set_by_hand() {
        for (limit, used, detail) in
            [(1500, 2342, 986), (1000, 2342, 986), (1500, 2153, 826), (1500, 2342, 700), (800, 2342, 700)]
        {
            let _serial = limited(limit * MIB, used * MIB, 2000 * MIB, detail * MIB);
            let mut f = Fitted::new(detail * MIB);
            assert!(!f.frame(Some(1001)));
            needed::tests::age(1001, std::time::Duration::from_secs(1));
            let came = (0..60).position(|_| f.frame(Some(1001)));
            assert!(came.is_some(), "{limit} {used} {detail}: detail {} used {}", f.detail / MIB, title().used() / MIB);
            assert!(f.detail >= (747 / 2 - 1) * MIB, "half their share is left: {}", f.detail / MIB);
        }
    }

    /// While loads wait the detail goes down once and stays; with none refused the limit set by
    /// hand is back, in steps; and with the title's own budget it is never touched.
    #[test]
    fn a_limit_set_by_hand_yields_once_and_comes_back() {
        let _serial = limited(1500 * MIB, 2342 * MIB, 2000 * MIB, 986 * MIB);
        let mut f = Fitted::new(986 * MIB);
        // More than ever fits: refused all along.
        let (mut last, mut ups) = (f.detail, 0);
        for n in 0..600u32 {
            f.frame(Some(1001 + n % 200));
            if n % 200 == 0 {
                needed::tests::age(1001, std::time::Duration::from_secs(1));
            }
            if n % 30 == 29 {
                ease();
            }
            ups += usize::from(f.detail > last);
            last = f.detail;
            let t = Locked::take();
            // The world takes what the textures give.
            let rest = t.used() - f.detail;
            t.set_used(rest.max(2342 * MIB - f.detail) + f.detail);
            t.settle();
        }
        assert_eq!(ups, 0);
        assert!(f.detail <= (747 / 2 + 1) * MIB, "{}", f.detail / MIB);
        // The loads are in or gone.
        needed::tests::forget();
        let limits: Vec<_> = (0..60)
            .map(|_| {
                for _ in 0..30 {
                    f.frame(None);
                }
                ease();
                active(title()).unwrap()
            })
            .collect();
        assert!(limits[..RISE_SECONDS as usize - 1].iter().all(|&l| l == limits[0] && l < 747 * MIB));
        assert!(limits.windows(2).all(|w| w[1] >= w[0] && (w[1] - w[0] <= RISE)));
        assert_eq!(limits[59], 1500 * MIB);
        // A limit under the share is no other for it, and a pool that was not lowered has no share.
        LIMIT.store(300 * MIB, Relaxed);
        yield_to_loads(true);
        assert_eq!(active(title()), Some(300 * MIB));
        LIMIT.store(1500 * MIB, Relaxed);
        YIELD.store(0, Relaxed);
        LOWERED.store(0, Relaxed);
        yield_to_loads(true);
        assert_eq!(active(title()), Some(1500 * MIB));
    }

    /// What a card of 6 GB with its automatic budget does while the title loads without end.
    #[derive(Debug)]
    struct SixGb {
        /// The seconds the limit came and the first load was refused at.
        limited: Option<usize>,
        refused: Option<usize>,
        /// The detail as that load was refused, and the most the pool and the card came to.
        detail_then: u64,
        pool: u64,
        card: u64,
    }

    const SIX_TARGET: u64 = 5250 * MIB;

    /// `others`: on the card beside the pool; `free`: in the textures' heaps. Loads of 4 MB, ten a
    /// second, what was refused as late ones in the next. The detail wanted is 700 MB and does not
    /// go under 300, the least players' logs show; the pool is taken to be on the card whole.
    fn six_gb(others: u64, free: u64) -> SixGb {
        six_gb_with(others, free, |_, _| ())
    }

    /// `look`: called with the second and the load before each load.
    fn six_gb_with(others: u64, free: u64, look: impl Fn(usize, usize)) -> SixGb {
        let lowered = super::super::auto_budget_mb(6144, crate::console::Console::SeriesS).0 * MIB;
        let titles = [1029, 96, 100, 80, 100, 16, 8, 16, 1, 0].map(|mb: u64| mb * MIB);
        let share: u64 = super::super::category_budgets(titles, lowered, 3977 * MIB).iter().sum();
        let _serial = limited(0, 0, lowered, 0);
        needed::SHARE.store(share, Relaxed);
        let mut auto = Auto::new(share, 3977 * MIB);
        let (mut rest, mut waiting) = (900 * MIB, 0);
        let mut details = vec![700 * MIB; 4];
        let mut of = SixGb { limited: None, refused: None, detail_then: 0, pool: 0, card: 0 };
        for s in 0..300 {
            let limit = LIMIT.load(Relaxed);
            details.push(if limit == 0 { 700 * MIB } else { limit.clamp(300 * MIB, 700 * MIB) });
            // On the card, and in the pool, some seconds after the title let it go.
            let detail = details[details.len() - 4];
            needed::tests::set_detail(detail);
            let t = Locked::take();
            t.set_used(rest + detail);
            crate::cardmem::set_card(others + t.used(), SIX_TARGET, free);
            t.settle();
            let late = std::mem::take(&mut waiting);
            for n in 0..late + 10 {
                look(s, n);
                needed::LOADING.set(Some(if n < late { needed::Who::Late } else { needed::Who::Other }));
                needed::IN_HEAPS.set(free != 0);
                if t.used() + 4 * MIB <= t.budget() && active(&t).is_none() || t.lend(4 * MIB) {
                    t.set_used(t.used() + 4 * MIB);
                    rest += 4 * MIB;
                } else {
                    waiting = (waiting + 1).min(100);
                    if of.refused.is_none() {
                        (of.refused, of.detail_then) = (Some(s), detail);
                    }
                }
                t.settle();
            }
            needed::LOADING.set(None);
            needed::IN_HEAPS.set(false);
            let card = others + t.used();
            (of.pool, of.card) = (of.pool.max(t.used()), of.card.max(card));
            LIMIT.store(auto.step(card, SIX_TARGET, detail, rest), Relaxed);
            if LIMIT.load(Relaxed) != 0 && of.limited.is_none() {
                of.limited = Some(s);
            }
        }
        LIMIT.store(0, Relaxed);
        of
    }

    /// On a card of 6 GB that is past its target before the pool is full, the detail is cut before
    /// a load is refused. Where the pool is full first, a load is refused with no limit yet, and
    /// the title's own thinning is what answers. What loads take past the budget is bounded, and
    /// the free space of the heaps does not come on top of it.
    #[test]
    fn on_a_card_of_6_gb_detail_goes_before_loads_are_refused() {
        // Past the target by so much with 2000 MB in the pool, as players' cards were.
        for over in [100, 600, 1100] {
            for free in [0, 400, 2000] {
                let of = six_gb(SIX_TARGET + over * MIB - 2000 * MIB, free * MIB);
                assert!(of.limited.unwrap() < of.refused.unwrap(), "{over} {free}: {of:?}");
                assert!(of.detail_then < 700 * MIB, "{over} {free}: {of:?}");
                // (To a load of 4 MB: the detail left is no multiple of it.)
                let full = |most: u64, is: u64| is <= most && is + 4 * MIB > most;
                assert!(full(2756 * MIB, of.pool), "{over} {free}: {of:?}");
                assert!(full((over + 756) * MIB, of.card - SIX_TARGET), "{over} {free}: {of:?}");
            }
        }
        // At its target with the budget full: past it by what late loads take, once.
        for free in [0, 2000] {
            let of = six_gb(SIX_TARGET - 2500 * MIB, free * MIB);
            assert!(of.card <= SIX_TARGET + 256 * MIB, "{free}: {of:?}");
        }
        // The pool full with 200 MB of the card left.
        let of = six_gb(SIX_TARGET - 2700 * MIB, 0);
        assert!(of.limited.is_none_or(|s| s > of.refused.unwrap()), "{of:?}");
        assert!(of.card <= SIX_TARGET + 56 * MIB, "{of:?}");
    }

    /// With `LARP_POOL_LINES` the same order on such a card, and no more of the pool and the card where it is full.
    #[test]
    fn the_pools_lines_change_nothing_on_a_full_card_of_6_gb() {
        let on_and_off = |others: u64, free: u64| {
            [false, true].map(|on| {
                needed::tests::LINES.set(on);
                let of = six_gb(others, free);
                needed::tests::LINES.set(false);
                of
            })
        };
        for over in [100, 600, 1100] {
            for free in [0, 400, 2000] {
                let [off, on] = on_and_off(SIX_TARGET + over * MIB - 2000 * MIB, free * MIB);
                assert!(on.limited.unwrap() < on.refused.unwrap(), "{over} {free}: {on:?}");
                assert_eq!((on.pool, on.card), (off.pool, off.card), "{over} {free}");
            }
        }
        // With room for some of it loads come in for longer, and the card still ends under its target and what late ones take.
        let [off, on] = on_and_off(SIX_TARGET - 2700 * MIB, 0);
        assert!(on.refused >= off.refused && on.card <= off.card.max(SIX_TARGET + 56 * MIB), "{off:?} {on:?}");
    }

    /// Other tests make things on the card this runs on, whose looks are none of the card of 6 GB.
    #[test]
    fn a_look_at_the_real_card_is_none_of_a_made_up_ones() {
        let others = SIX_TARGET + 600 * MIB - 2000 * MIB;
        let same = |a: SixGb, b: SixGb| assert_eq!(format!("{a:?}"), format!("{b:?}"));
        same(six_gb(others, 2000 * MIB), six_gb_with(others, 2000 * MIB, |_, _| crate::cardmem::real_look(28 << 30)));
    }

    /// In play a look can show room that is gone at the next one (another program let go of memory and took
    /// it again). What fits is loaded, and the detail is still cut before a load is refused.
    #[test]
    fn room_for_one_look_does_not_turn_the_order() {
        for over in [100, 600, 1100] {
            for free in [0, 400, 2000] {
                for at in (0..60).flat_map(|s| [(s, 0), (s, 7)]) {
                    let others = SIX_TARGET + over * MIB - 2000 * MIB;
                    let of = six_gb_with(others, free * MIB, |s, n| {
                        if (s, n) == at {
                            crate::cardmem::set_room(Some(28 << 30));
                        }
                    });
                    assert!(of.limited.unwrap() < of.refused.unwrap(), "{over} {free} {at:?}: {of:?}");
                    assert!(of.detail_then < 700 * MIB, "{over} {free} {at:?}: {of:?}");
                }
            }
        }
    }

    /// The automatic limit with a card whose use follows the detail some seconds late.
    fn drive(auto: &mut Auto, target: u64, others: impl Fn(u64) -> u64, follows: u64, seconds: u64) -> Vec<(u64, u64)> {
        let held = |limit: u64| if limit == 0 { WANTED } else { limit.min(WANTED) };
        let mut past = vec![held(auto.limit); 4];
        (0..seconds)
            .map(|s| {
                let detail = held(auto.limit);
                past.push(detail);
                let card = others(s) + past[past.len() - 4] * follows / 100;
                (auto.step(card, target, detail, 0), card)
            })
            .collect()
    }

    /// What the scene of those tests wants.
    const WANTED: u64 = 1400 * MIB;

    fn turns(limits: &[(u64, u64)]) -> usize {
        let mut last = 0i64;
        let mut n = 0;
        for w in limits.windows(2) {
            let d = (w[1].0 as i64 - w[0].0 as i64).signum();
            if d != 0 {
                n += usize::from(last != 0 && d != last);
                last = d;
            }
        }
        n
    }

    #[test]
    fn the_automatic_limit_falls_quickly_rises_slowly_and_settles() {
        let (native, share, target) = (3977 * MIB, 1446 * MIB, 6594 * MIB);
        // 400 MB too much on the card: gone within twenty seconds, and then it stands.
        let mut a = Auto::new(share, native);
        let run = drive(&mut a, target, |_| 5594 * MIB, 100, 300);
        assert!(run[20..].iter().all(|r| r.1 <= target), "{:?}", &run[..25]);
        assert!(turns(&run[3..]) <= 1, "{}", turns(&run[3..]));
        assert!(run[299].0 >= 600 * MIB, "no lower than it had to: {} MB", run[299].0 / MIB);
        // The rest of the card gives 500 MB back at one point: up again, a step a second, and with
        // nothing held back for a minute no limit.
        let mut a = Auto::new(share, native);
        let run = drive(&mut a, target, |s| if s < 60 { 5594 * MIB } else { 4594 * MIB }, 100, 300);
        let gone = 60 + run[60..].iter().position(|r| r.0 == 0).expect("no limit in the end");
        assert!(run[gone..].iter().all(|r| r.0 == 0));
        assert!(run[3..gone].windows(2).all(|w| w[1].0 <= w[0].0 + RISE) && turns(&run[3..gone]) <= 1);
        assert!(run[gone - 1].0 >= WANTED && gone > 60 + LOOSE_SECONDS as usize);
        // A card with room never has one.
        let mut a = Auto::new(share, native);
        assert!(drive(&mut a, target, |_| 3000 * MIB, 100, 100).iter().all(|r| r.0 == 0));
        // One second past the target is a load, no reason.
        let mut a = Auto::new(share, native);
        let run = drive(&mut a, target, |s| if s % 5 == 0 { 5400 * MIB } else { 4900 * MIB }, 100, 60);
        assert!(run.iter().all(|r| r.0 == 0));
    }

    /// A cut that does not show on the card is taken back, and the next ones are ever further apart.
    #[test]
    fn a_cut_that_does_not_show_is_taken_back() {
        let mut a = Auto::new(1446 * MIB, 3977 * MIB);
        let run = drive(&mut a, 6594 * MIB, |_| 6900 * MIB, 0, 3000);
        let cuts: Vec<_> = (1..run.len()).filter(|&s| run[s].0 != 0 && run[s - 1].0 == 0).collect();
        let limited = run.iter().filter(|r| r.0 != 0).count();
        assert!(cuts.windows(3).all(|w| w[2] - w[1] >= w[1] - w[0]) && cuts.len() <= 7, "{cuts:?}");
        assert!(limited <= cuts.len() * SETTLE_SECONDS as usize, "{limited} s with a limit");
        assert!(run.iter().all(|r| r.0 == 0 || r.0 >= WANTED - CUT - 0xFFFF), "none on top of another");
        assert_eq!(run[2999].0, 0);
    }

    /// A card of 6 GB as players had it: 52 MB past its target for good, whatever the 450 MB of
    /// detail in the pool, which are under half their share, give back. Nothing is cut.
    #[test]
    fn a_full_card_is_no_reason_where_the_detail_is_little() {
        let mut a = Auto::new(922 * MIB, 3977 * MIB);
        assert!((0..600).all(|_| a.step(5067 * MIB, 5015 * MIB, 450 * MIB, 1500 * MIB) == 0));
        // More of it is cut to that and no further, and stays cut as loads take the room.
        let (mut detail, mut others) = (700 * MIB, 1500 * MIB);
        for _ in 0..600 {
            let limit = a.step(5600 * MIB, 5015 * MIB, detail, others);
            if limit != 0 && limit < detail {
                others += detail - limit;
                detail = limit;
            }
            assert!(limit == 0 || limit >= 461 * MIB - 0xFFFF);
        }
        assert!(detail < 462 * MIB, "{}", detail / MIB);
    }
}

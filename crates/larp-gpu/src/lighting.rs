//! Which of our two lights the screen probes have where the host has no ray queries (`crate::screenprobes`): the normal
//! one, their trace with the lighting set, or the simple one (`LARP_SCREEN_PROBES_LIGHT=simple`, the `F10` menu's
//! `lighting`). Which switches go with a choice of the player's is in `crate::twolights`; that takes a restart. Between these
//! two the light can also change while the title runs.
//!
//! Each light has its own text, programs and kept light ([`PerLight`]), as a run with that light alone would make them.
//! Both are made at the start, the one asked for first ([`prepare`]), and a choice made before the other is ready waits for
//! it, the light before drawn meanwhile. So a switch compiles nothing and no frame waits for it. So it does for the light's
//! buffers, where they are not made at the start (`LARP_LIGHT_BUFFERS`, `crate::screenprobes`). The title records a frame
//! on several threads: whatever records for the probes keeps to one light from its first question to its last ([`hold`]).

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Light {
    Normal = 0,
    Simple = 1,
}

impl Light {
    pub(crate) const ALL: [Light; 2] = [Light::Normal, Light::Simple];

    pub(crate) fn other(self) -> Light {
        if self == Light::Normal { Light::Simple } else { Light::Normal }
    }

    fn of(number: u8) -> Light {
        if number == Light::Simple as u8 { Light::Simple } else { Light::Normal }
    }

    /// For a value of the variable: only its name, or its number in the menu, asks for the simple one.
    pub(crate) fn for_value(value: Option<&str>) -> Light {
        if value.is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "simple" | "1")) { Light::Simple } else { Light::Normal }
    }
}

/// What decides which light is drawn. A light is `made` once its programs are; until any pass is `used`, nothing is drawn
/// with either and a choice counts at once.
struct Choice {
    asked: AtomicU8,
    drawn: AtomicU8,
    used: AtomicBool,
    made: [AtomicU8; 2],
}

/// Neither asked nor drawn yet: the variable decides.
const UNSET: u8 = 255;
const MADE: u8 = 1;
const FAILED: u8 = 2;
/// Its programs are, its buffers not yet.
const BARE: u8 = 3;
/// Its programs are, its buffers could not be: tried again when it is asked for again, and by itself after a while ([`again`]).
const NO_ROOM: u8 = 4;

/// What an ask or a light made comes to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Came {
    /// The light asked for is drawn, as before.
    Same,
    /// It is from now on.
    Changed,
    /// It has to be made first.
    ToMake,
    /// Its buffers have to be.
    ToFill,
    /// It could not be made; the other stays.
    Failed,
}

impl Choice {
    const fn new() -> Choice {
        Choice { asked: AtomicU8::new(UNSET), drawn: AtomicU8::new(UNSET), used: AtomicBool::new(false), made: [const { AtomicU8::new(0) }; 2] }
    }

    fn drawn(&self) -> Light {
        match self.drawn.load(Relaxed) {
            UNSET => {
                let light = Light::for_value(std::env::var("LARP_SCREEN_PROBES_LIGHT").ok().as_deref());
                // (A choice made meanwhile stays.)
                let _ = self.drawn.compare_exchange(UNSET, light as u8, Relaxed, Relaxed);
                Light::of(self.drawn.load(Relaxed))
            }
            n => Light::of(n),
        }
    }

    fn asked(&self) -> Light {
        match self.asked.load(Relaxed) {
            UNSET => self.drawn(),
            n => Light::of(n),
        }
    }

    /// `light` is asked for; `there`: whether its buffers are, for the picture as it is now.
    fn ask(&self, light: Light, there: bool) -> Came {
        self.asked.store(light as u8, Relaxed);
        let made = &self.made[light as usize];
        match made.load(Relaxed) {
            MADE if !there => made.store(BARE, Relaxed),
            NO_ROOM => made.store(if there { MADE } else { BARE }, Relaxed),
            _ => {}
        }
        self.settle()
    }

    /// The light asked for drawn, if it can be. One caller at a time.
    fn settle(&self) -> Came {
        let asked = self.asked();
        if asked == self.drawn() {
            return Came::Same;
        }
        match self.made[asked as usize].load(Relaxed) {
            _ if !self.used.load(Relaxed) => {}
            MADE => {}
            FAILED | NO_ROOM => return Came::Failed,
            BARE => return Came::ToFill,
            _ => return Came::ToMake,
        }
        self.drawn.store(asked as u8, Relaxed);
        Came::Changed
    }
}

static CHOICE: Choice = Choice::new();
/// Taken while the light drawn is decided.
static TURN: Mutex<()> = Mutex::new(());

thread_local! {
    static HELD: Cell<Option<Light>> = const { Cell::new(None) };
}

/// The light this thread records for: the one it holds, else the one drawn.
pub(crate) fn now() -> Light {
    HELD.get().unwrap_or_else(|| CHOICE.drawn())
}

/// Whether the simple light is drawn and no other asked for: false from the moment the normal one is asked for,
/// ahead of the first frame with it.
pub(crate) fn simple_for_now() -> bool {
    CHOICE.asked() == Light::Simple && CHOICE.drawn() == Light::Simple
}

/// Keeps this thread to a light until dropped.
pub(crate) struct Hold(Option<Light>);

impl Drop for Hold {
    fn drop(&mut self) {
        HELD.set(self.0);
    }
}

/// The light of [`now`] held by this thread, whatever is chosen meanwhile.
#[must_use]
pub(crate) fn hold() -> Hold {
    hold_to(now())
}

#[must_use]
pub(crate) fn hold_to(light: Light) -> Hold {
    Hold(HELD.replace(Some(light)))
}

/// A value for each light, made at its first use with that light held.
pub(crate) struct PerLight<T>([OnceLock<T>; 2]);

impl<T> PerLight<T> {
    pub(crate) const fn new() -> PerLight<T> {
        PerLight([const { OnceLock::new() }; 2])
    }

    pub(crate) fn get_or_init(&self, make: impl FnOnce() -> T) -> &T {
        let light = now();
        self.0[light as usize].get_or_init(|| {
            let _held = hold_to(light);
            make()
        })
    }

    /// Either light's, if one was made.
    pub(crate) fn any(&self) -> Option<&T> {
        self.0.iter().find_map(OnceLock::get)
    }
}

/// A pass of the light held is in use (`crate::screenprobes`): from now on a light is drawn only once it is made.
pub(crate) fn used() {
    CHOICE.used.store(true, Relaxed);
}

/// Asks for `light` from now on: at once where its programs are made, else as soon as they are.
pub fn ask(light: Light) {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    settled(CHOICE.ask(light, crate::screenprobes::buffers_there(light)));
}

/// How the light asked for stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Standing {
    /// It is drawn.
    Drawn,
    /// The simple one is not: a variable set by hand keeps the title's own rays.
    RayTracing,
    /// Neither is: the title's own programs or none run in their place (`LARP_SCREEN_PROBES`, `LARP_SCREEN_PROBES_TRACE`).
    LeftOut,
    /// Its programs are being compiled; the other is drawn until then.
    Making,
    /// Its programs could not be made; the other stays.
    Failed,
    /// There was no card memory for its buffers; the other stays, and it is tried again.
    NoRoom,
}

/// How `asked` stands where the game's own rays light the picture.
fn with_its_rays(asked: Light) -> Standing {
    if asked == Light::Normal { Standing::Drawn } else { Standing::RayTracing }
}

pub fn standing() -> Standing {
    if larp_shader::emit::host_ray_queries() || larp_shader::emit::lowered_walks() {
        // The game's own ray light, which is the default one.
        return with_its_rays(CHOICE.asked());
    }
    if !crate::screenprobes::lights() {
        return Standing::LeftOut;
    }
    let asked = CHOICE.asked();
    if asked == CHOICE.drawn() {
        Standing::Drawn
    } else {
        match CHOICE.made[asked as usize].load(Relaxed) {
            FAILED => Standing::Failed,
            NO_ROOM => Standing::NoRoom,
            _ => Standing::Making,
        }
    }
}

/// The light a picture has now, for the performance panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Drawn {
    /// The game's own, its rays traced by the card.
    RaysOfCard,
    /// The game's own, its trace programs run as ordinary ones.
    RaysOfShaders,
    /// The flat fill.
    Simple,
    /// Our own full light: where the game's rays cannot run in shaders, or by variables set by hand.
    Ours,
    /// None of them ([`Standing::LeftOut`]).
    LeftOut,
}

fn drawn_of(card: bool, shaders: bool, lights: bool, light: impl FnOnce() -> Light) -> Drawn {
    match (card, shaders, lights) {
        (true, ..) => Drawn::RaysOfCard,
        (_, true, _) => Drawn::RaysOfShaders,
        (.., false) => Drawn::LeftOut,
        _ if light() == Light::Simple => Drawn::Simple,
        _ => Drawn::Ours,
    }
}

pub(crate) fn drawn() -> Drawn {
    drawn_of(larp_shader::emit::host_ray_queries(), larp_shader::emit::lowered_walks(), crate::screenprobes::lights(), || CHOICE.drawn())
}

/// How it stands, as a line for the settings menu; empty where the choice is drawn.
pub fn status() -> String {
    let key = match standing() {
        Standing::Drawn => return String::new(),
        Standing::RayTracing => "status.light_ray_tracing",
        Standing::LeftOut => "status.light_left_out",
        Standing::Making => "status.light_making",
        Standing::Failed => "status.light_failed",
        Standing::NoRoom => "status.light_no_room",
    };
    larp_core::i18n::text(key).to_owned()
}

/// The notice in play counts the light waited for as one being compiled.
static NOTICED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
pub(crate) fn made(light: Light) -> bool {
    CHOICE.made[light as usize].load(Relaxed) == MADE
}

/// Follows what was decided; the turn is taken.
fn settled(came: Came) {
    if matches!(came, Came::ToMake | Came::ToFill) {
        if !NOTICED.swap(true, Relaxed) {
            crate::pipeline::notice::needed();
        }
        if came == Came::ToFill {
            REFUSALS.store(0, Relaxed);
            fill_aside(CHOICE.asked());
            return;
        }
        // Being made already, where the start makes both.
        if !PREPARING.swap(true, Relaxed) {
            let spawned = std::thread::Builder::new().name("larp-lighting".into()).spawn(make_both);
            if let Err(e) = spawned {
                PREPARING.store(false, Relaxed);
                tracing::warn!(error = %e, "lighting: no thread to make the other light; it stays as it is");
            }
        }
        return;
    }
    if NOTICED.swap(false, Relaxed) {
        crate::pipeline::notice::no_longer_needed();
    }
    match came {
        Came::Changed if CHOICE.used.load(Relaxed) => tracing::info!(light = ?CHOICE.drawn(), "lighting: changed while the game runs"),
        Came::Failed if CHOICE.made[CHOICE.asked() as usize].load(Relaxed) == NO_ROOM => {
            let before = REFUSALS.load(Relaxed).saturating_sub(1);
            if crate::screenprobes::tells(before) {
                tracing::warn!(asked = ?CHOICE.asked(), again_in_s = AGAIN.as_secs(), failed_before = before, "lighting: no card memory for the buffers of the light asked for; the other stays, and it is tried again; said the first time and every tenth");
            }
        }
        Came::Failed => tracing::warn!(asked = ?CHOICE.asked(), "lighting: the programs of the light asked for could not be made; the other stays"),
        _ => {}
    }
}

static PREPARING: AtomicBool = AtomicBool::new(false);
static FILLING: AtomicBool = AtomicBool::new(false);

/// [`fill`] on a thread of its own, unless one is at it.
fn fill_aside(light: Light) {
    if FILLING.swap(true, Relaxed) {
        return;
    }
    let spawned = std::thread::Builder::new().name("larp-light-buffers".into()).spawn(move || fill(light));
    if let Err(e) = spawned {
        FILLING.store(false, Relaxed);
        tracing::warn!(error = %e, "lighting: no thread to make the other light's buffers; it stays as it is");
    }
}

/// How long after a failure a light's buffers are tried again.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(60);
/// When they could not be made last.
static REFUSED: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// How often in a row since the light was asked for.
static REFUSALS: AtomicU32 = AtomicU32::new(0);

/// The light asked for whose buffers found no room is tried again once the last try is [`AGAIN`] ago, the other drawn
/// meanwhile. Asked at each trace: two reads where nothing waits.
pub(crate) fn again() {
    let asked = CHOICE.asked();
    if CHOICE.made[asked as usize].load(Relaxed) != NO_ROOM || asked == CHOICE.drawn() {
        return;
    }
    if due(&mut REFUSED.lock().unwrap_or_else(|e| e.into_inner()), std::time::Instant::now()) {
        fill_aside(asked);
    }
}

/// Whether a try is due at `now`; the wait begins anew with it.
fn due(last: &mut Option<std::time::Instant>, now: std::time::Instant) -> bool {
    let due = last.is_some_and(|l| now.saturating_duration_since(l) >= AGAIN);
    if due {
        *last = Some(now);
    }
    due
}

/// Makes `light`'s buffers, the light before drawn meanwhile.
fn fill(light: Light) {
    let made = crate::screenprobes::buffers_made();
    *REFUSED.lock().unwrap_or_else(|e| e.into_inner()) = (!made).then(std::time::Instant::now);
    if made { REFUSALS.store(0, Relaxed) } else { REFUSALS.fetch_add(1, Relaxed); }
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    FILLING.store(false, Relaxed);
    CHOICE.made[light as usize].store(if made { MADE } else { NO_ROOM }, Relaxed);
    settled(CHOICE.settle());
}

/// For measuring (`LARP_LIGHT_TURNS=<seconds>`, 5 or more): the other light is asked for, as by the menu, every so many
/// seconds of traces. Asked at each trace.
pub(crate) fn turns() {
    static EVERY: OnceLock<Option<std::time::Duration>> = OnceLock::new();
    static SINCE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let every = EVERY.get_or_init(|| {
        let s = std::env::var("LARP_LIGHT_TURNS").ok()?.trim().parse::<u64>().ok().filter(|s| *s >= 5)?;
        tracing::info!(seconds = s, "lighting: the other light is asked for every so often, for measuring (LARP_LIGHT_TURNS)");
        Some(std::time::Duration::from_secs(s))
    });
    let Some(every) = every else { return };
    let mut since = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    if since.get_or_insert_with(std::time::Instant::now).elapsed() >= *every {
        *since = Some(std::time::Instant::now());
        drop(since);
        let light = CHOICE.drawn().other();
        tracing::info!(frame = crate::queue::presented(), ?light, "lighting: asked for (LARP_LIGHT_TURNS)");
        ask(light);
    }
}

/// Makes both lights' programs, the one drawn first (`crate::ours::warm`, at the start). Whether it made any.
pub(crate) fn prepare() -> bool {
    if PREPARING.swap(true, Relaxed) {
        return false;
    }
    make_both();
    true
}

fn make_both() {
    let first = CHOICE.drawn();
    for light in [first, first.other()] {
        // (The flat fill is for small cards: the other light is made only when it is asked for.)
        if light != first && CHOICE.asked() == first && crate::screenprobes::flat_fill() {
            PREPARING.store(false, Relaxed);
            return;
        }
        if light != first {
            tracing::info!(?light, "lighting: the other light's programs made too, for the F10 menu's choice (its parts are named below; it is not drawn)");
        }
        let made = crate::screenprobes::make(light);
        let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let state = if !made { FAILED } else if crate::screenprobes::buffers_there(light) { MADE } else { BARE };
        CHOICE.made[light as usize].store(state, Relaxed);
        settled(CHOICE.settle());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_name_or_number_asks_for_the_simple_light() {
        for v in ["simple", " Simple ", "1"] {
            assert_eq!(Light::for_value(Some(v)), Light::Simple);
        }
        for v in [None, Some("0"), Some("normal"), Some("trace")] {
            assert_eq!(Light::for_value(v), Light::Normal);
        }
    }

    #[test]
    fn with_the_games_own_rays_the_default_light_is_drawn() {
        assert_eq!((with_its_rays(Light::Normal), with_its_rays(Light::Simple)), (Standing::Drawn, Standing::RayTracing));
    }

    #[test]
    fn the_light_drawn_is_the_games_own_wherever_its_rays_run() {
        let unasked = || -> Light { unreachable!() };
        assert_eq!(drawn_of(true, false, true, unasked), Drawn::RaysOfCard);
        assert_eq!(drawn_of(false, true, true, unasked), Drawn::RaysOfShaders);
        assert_eq!(drawn_of(false, false, false, unasked), Drawn::LeftOut);
        assert_eq!(drawn_of(false, false, true, || Light::Simple), Drawn::Simple);
        assert_eq!(drawn_of(false, false, true, || Light::Normal), Drawn::Ours);
    }

    fn asked(c: &Choice, light: Light) -> Came {
        c.asked.store(light as u8, Relaxed);
        c.settle()
    }

    /// Before any pass is used a choice counts at once; after it, only once its programs are made, and one that could not
    /// be made leaves the other drawn.
    #[test]
    fn a_light_is_drawn_only_once_it_is_made() {
        let c = Choice::new();
        c.drawn.store(Light::Normal as u8, Relaxed);
        assert_eq!((asked(&c, Light::Simple), c.drawn()), (Came::Changed, Light::Simple));
        c.used.store(true, Relaxed);
        c.made[Light::Simple as usize].store(MADE, Relaxed);
        assert_eq!((asked(&c, Light::Normal), c.drawn()), (Came::ToMake, Light::Simple));
        c.made[Light::Normal as usize].store(MADE, Relaxed);
        assert_eq!((c.settle(), c.drawn()), (Came::Changed, Light::Normal));
        assert_eq!((asked(&c, Light::Simple), asked(&c, Light::Simple)), (Came::Changed, Came::Same));
        c.made[Light::Normal as usize].store(FAILED, Relaxed);
        assert_eq!((asked(&c, Light::Normal), c.drawn()), (Came::Failed, Light::Simple));
        // Back to what is drawn while the other is still to come.
        assert_eq!(asked(&c, Light::Simple), Came::Same);
    }

    /// Buffers that are not there are made before the light is drawn; where they cannot be, the light before stays, and the
    /// choice confirmed tries again. A larger picture asks for them again.
    #[test]
    fn a_light_waits_for_its_buffers_and_the_other_stays_without_them() {
        let c = Choice::new();
        c.drawn.store(Light::Simple as u8, Relaxed);
        c.used.store(true, Relaxed);
        c.made.iter().for_each(|m| m.store(MADE, Relaxed));
        let state = |c: &Choice| c.made[Light::Normal as usize].load(Relaxed);
        assert_eq!((c.ask(Light::Normal, false), c.drawn(), state(&c)), (Came::ToFill, Light::Simple, BARE));
        c.made[Light::Normal as usize].store(NO_ROOM, Relaxed);
        assert_eq!((c.settle(), c.drawn()), (Came::Failed, Light::Simple));
        assert_eq!(c.ask(Light::Simple, true), Came::Same);
        assert_eq!((c.ask(Light::Normal, false), c.drawn()), (Came::ToFill, Light::Simple), "a new choice");
        c.made[Light::Normal as usize].store(NO_ROOM, Relaxed);
        assert_eq!((c.ask(Light::Normal, false), c.drawn()), (Came::ToFill, Light::Simple), "the same one confirmed");
        c.made[Light::Normal as usize].store(MADE, Relaxed);
        assert_eq!((c.settle(), c.drawn()), (Came::Changed, Light::Normal));
        // The simple light has none of its own.
        assert_eq!((c.ask(Light::Simple, true), c.drawn()), (Came::Changed, Light::Simple));
        assert_eq!((c.ask(Light::Normal, true), c.drawn()), (Came::Changed, Light::Normal));
    }

    /// A try that failed is followed by another after a minute, not at each trace; with none failed there is none.
    #[test]
    fn a_light_without_room_is_tried_once_a_minute() {
        let start = std::time::Instant::now();
        let mut last = Some(start);
        let tries = (0..60 * 180).filter(|frame| due(&mut last, start + std::time::Duration::from_millis(frame * 1000 / 60))).count();
        assert_eq!(tries, 2, "three minutes at 60 frames a second");
        assert!(!due(&mut None, start + AGAIN * 5));
    }

    /// What is held stays for its thread, one in another, and the one before comes back; each light has its own value.
    #[test]
    fn a_thread_keeps_to_the_light_it_holds() {
        let each: PerLight<Light> = PerLight::new();
        {
            let _a = hold_to(Light::Simple);
            assert_eq!(*each.get_or_init(now), Light::Simple);
            {
                let _b = hold_to(Light::Normal);
                assert_eq!(*each.get_or_init(now), Light::Normal);
                let _c = hold();
                assert_eq!(now(), Light::Normal);
            }
            assert_eq!(now(), Light::Simple);
            assert_eq!(*each.get_or_init(|| unreachable!()), Light::Simple);
        }
        assert!(HELD.get().is_none());
    }
}
